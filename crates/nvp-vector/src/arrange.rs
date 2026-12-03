//! Where objects go when they are arranged along a path or spread inside a shape (Vector >
//! Arrange Along Path). Pure geometry: the caller measures its objects, asks for slots here and
//! moves the objects itself.
//!
//! - `Polyline` is a flattened outline with its arc length worked out once, so a point at any
//!   distance along it is a binary search away.
//! - `along` spreads `count` objects evenly over the whole length, or puts them a fixed
//!   distance apart (optionally cycling through the objects until the path is full).
//!   `along_sized` also knows how long each object is along the path, so it can leave equal
//!   GAPS between the objects' edges (large and small objects then neither overlap nor leave
//!   holes), use part of the path only, ramp the size from the start to the end and keep
//!   objects upright.
//! - `FillArea` is a closed area made of one or more outlines (a compound shape with holes, a
//!   group of shapes, a traced selection); `FillArea::spread` places objects with bounding
//!   circles of their own sizes inside it with Mitchell's best-candidate method followed by a
//!   few rounds of relaxation that push circles that are too close apart, optionally a pass
//!   that removes the remaining overlaps, and keeps them wholly inside or only their middles.
//!   `fill` is the same for points. Everything is seeded and bounded, so the same input always
//!   gives the same points.

use std::collections::{HashMap, HashSet};

use crate::geometry::Flat;

type P = (f32, f32);

/// The most slots one arrangement may make.
pub const MAX_SLOTS: usize = 20_000;
/// Coordinates beyond this are refused.
const LIMIT: f32 = 1.0e7;
/// Candidates tried for each point of a fill.
const CANDIDATES: usize = 16;
/// Relaxation rounds of a fill.
const RELAX: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrangeError {
    /// Nothing to arrange.
    NoObjects,
    /// The path has no length (or no usable points).
    NoPath,
    /// The shape to fill has no inside.
    NoArea,
    /// A number is not finite or out of range.
    BadNumber,
    /// More than `MAX_SLOTS` places.
    TooMany,
}

impl std::fmt::Display for ArrangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ArrangeError::NoObjects => "there is nothing to arrange",
            ArrangeError::NoPath => "the path has no length",
            ArrangeError::NoArea => "the shape has no inside to fill (it must be closed)",
            ArrangeError::BadNumber => "a number is out of range",
            ArrangeError::TooMany => "that would make more than 20 000 places",
        })
    }
}

fn finite(p: P) -> bool {
    p.0.is_finite() && p.1.is_finite() && p.0.abs() <= LIMIT && p.1.abs() <= LIMIT
}

fn dist(a: P, b: P) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

// ------------------------------------------------------------------------------- polyline

/// A flattened outline with its arc length.
#[derive(Clone, Debug, PartialEq)]
pub struct Polyline {
    points: Vec<P>,
    /// `cum[i]` = length from the first point to point `i`; a closed line has one more entry,
    /// the whole length back to the first point.
    cum: Vec<f32>,
    closed: bool,
}

impl Polyline {
    /// The line through `points` (`closed` joins the last to the first). Non-finite points and
    /// repeated points are dropped. `None` when what is left has no length.
    pub fn new(points: &[P], closed: bool) -> Option<Self> {
        let mut pts: Vec<P> = Vec::with_capacity(points.len());
        for &p in points {
            if !finite(p) {
                continue;
            }
            if pts.last().is_some_and(|&q| dist(p, q) <= 1.0e-6) {
                continue;
            }
            pts.push(p);
        }
        if closed && pts.len() > 1 && dist(pts[0], pts[pts.len() - 1]) <= 1.0e-6 {
            pts.pop();
        }
        if pts.len() < 2 {
            return None;
        }
        let mut cum = Vec::with_capacity(pts.len() + 1);
        let mut s = 0.0f32;
        cum.push(0.0);
        for w in pts.windows(2) {
            s += dist(w[0], w[1]);
            cum.push(s);
        }
        if closed {
            s += dist(pts[pts.len() - 1], pts[0]);
            cum.push(s);
        }
        if !s.is_finite() || s <= 1.0e-4 {
            return None;
        }
        Some(Self {
            points: pts,
            cum,
            closed,
        })
    }

    /// The longest subpath of a flattened shape.
    pub fn longest(flat: &Flat) -> Option<Self> {
        flat.iter()
            .filter_map(|(closed, pts)| Self::new(pts, *closed))
            .max_by(|a, b| a.length().total_cmp(&b.length()))
    }

    pub fn length(&self) -> f32 {
        self.cum[self.cum.len() - 1]
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn points(&self) -> &[P] {
        &self.points
    }

    /// The same line walked the other way.
    pub fn reversed(&self) -> Self {
        let mut pts = self.points.clone();
        if self.closed {
            // Keep the start point where it was, only the direction turns.
            pts[1..].reverse();
        } else {
            pts.reverse();
        }
        Self::new(&pts, self.closed).unwrap_or_else(|| self.clone())
    }

    /// The point at distance `s` along the line and the direction of travel there, in degrees
    /// (0 = to the right, 90 = down on screen). `s` wraps round a closed line and is clamped on
    /// an open one.
    pub fn at(&self, s: f32) -> (P, f32) {
        let total = self.length();
        let s = if !s.is_finite() {
            0.0
        } else if self.closed {
            s.rem_euclid(total)
        } else {
            s.clamp(0.0, total)
        };
        let segs = self.cum.len() - 1;
        // The segment i with cum[i] <= s <= cum[i + 1].
        let i = match self.cum.partition_point(|&c| c <= s) {
            0 => 0,
            k => (k - 1).min(segs - 1),
        };
        let n = self.points.len();
        let (a, b) = (self.points[i], self.points[(i + 1) % n]);
        let l = self.cum[i + 1] - self.cum[i];
        let t = if l > 1.0e-9 {
            ((s - self.cum[i]) / l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let angle = (b.1 - a.1).atan2(b.0 - a.0).to_degrees();
        ((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t), angle)
    }
}

// ---------------------------------------------------------------------------- along a path

/// How the places along a path are spaced.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spacing {
    /// Exactly the objects there are, spread over the whole range (an open range gets one at
    /// each end).
    Even,
    /// This many pixels from the middle of one object to the middle of the next.
    Fixed(f32),
    /// Exactly the objects there are, with equal gaps between their EDGES (their extents along
    /// the path), so large and small objects neither overlap nor leave holes.
    EvenGap,
    /// This many pixels between the edge of one object and the edge of the next (may be
    /// negative: the objects then overlap by that much).
    Gap(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlongOptions {
    pub spacing: Spacing,
    /// Where the first object goes, as a fraction of the length (0..1).
    pub start: f32,
    /// How much of the path is used from `start` on, as a fraction of its length (0..1; 1 =
    /// all of it). On a closed path a part may run past the start point; on an open path it
    /// stops at the end.
    pub length: f32,
    /// Walk the path the other way.
    pub reverse: bool,
    /// Turn every object to the direction of the path.
    pub follow: bool,
    /// With `follow`: an object that would stand upside down (turned more than 90 degrees
    /// either way) is turned half round, so all of them stay readable.
    pub upright: bool,
    /// Degrees added to every object's turn.
    pub angle: f32,
    /// With fixed or gap spacing: go round the objects again until the range is full.
    pub repeat: bool,
    /// Size factor at the start and at the end of the range, changing evenly in between
    /// (1 = unchanged). Returned per slot as `Slot::scale`; gap spacing takes it into account.
    pub scale_start: f32,
    pub scale_end: f32,
}

impl Default for AlongOptions {
    fn default() -> Self {
        Self {
            spacing: Spacing::Even,
            start: 0.0,
            length: 1.0,
            reverse: false,
            follow: true,
            upright: false,
            angle: 0.0,
            repeat: false,
            scale_start: 1.0,
            scale_end: 1.0,
        }
    }
}

/// One place: which object goes there (an index into the caller's list), the point, the turn
/// to add (degrees) and the size factor of the place (1 unless the options ask for a ramp).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub item: usize,
    pub at: P,
    pub angle: f32,
    pub scale: f32,
}

/// The places and the distance between neighbours (for sizing objects to fit).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub slots: Vec<Slot>,
    pub step: f32,
}

/// Places for `count` objects along `path` (all objects treated as points). With
/// `Spacing::Fixed` and no `repeat`, objects that do not fit get no slot (the slots are for the
/// first ones).
pub fn along(path: &Polyline, count: usize, opts: &AlongOptions) -> Result<Layout, ArrangeError> {
    if count == 0 {
        return Err(ArrangeError::NoObjects);
    }
    if count > MAX_SLOTS {
        return Err(ArrangeError::TooMany);
    }
    along_sized(path, &vec![0.0; count], opts)
}

/// A turn in degrees folded into -180..180.
fn fold_degrees(a: f32) -> f32 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

/// Places for objects whose extents along the path (in pixels, at size factor 1) are
/// `extents`; the extents only matter for the gap spacings.
pub fn along_sized(
    path: &Polyline,
    extents: &[f32],
    opts: &AlongOptions,
) -> Result<Layout, ArrangeError> {
    let count = extents.len();
    if count == 0 {
        return Err(ArrangeError::NoObjects);
    }
    if count > MAX_SLOTS {
        return Err(ArrangeError::TooMany);
    }
    let factor_ok = |f: f32| f.is_finite() && f > 0.0 && f <= 1.0e4;
    if !(opts.start.is_finite()
        && opts.length.is_finite()
        && opts.length >= 0.0
        && opts.angle.is_finite()
        && opts.angle.abs() <= 36_000.0
        && factor_ok(opts.scale_start)
        && factor_ok(opts.scale_end)
        && extents
            .iter()
            .all(|e| e.is_finite() && *e >= 0.0 && *e <= LIMIT))
    {
        return Err(ArrangeError::BadNumber);
    }
    let path = if opts.reverse {
        path.reversed()
    } else {
        path.clone()
    };
    let total = path.length();
    let start = opts.start.clamp(0.0, 1.0);
    let length = opts.length.min(1.0);
    // `full`: the whole loop of a closed path; otherwise a range of length `span` that is
    // walked like an open line (on a closed path it may run past the start point).
    let (full, span) = if path.closed {
        if length >= 1.0 - 1.0e-6 {
            (true, total)
        } else {
            (false, length * total)
        }
    } else {
        (false, length.min(1.0 - start).max(0.0) * total)
    };
    let a = start * total;
    let ramp = |s: f32| {
        let t = if span > 1.0e-9 {
            ((s - a) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        opts.scale_start + (opts.scale_end - opts.scale_start) * t
    };
    // (distance along, item) for every slot.
    let (places, step): (Vec<(f32, usize)>, f32) = match opts.spacing {
        Spacing::Even => {
            if full {
                let step = total / count as f32;
                ((0..count).map(|i| (a + step * i as f32, i)).collect(), step)
            } else if count == 1 {
                (vec![(a, 0)], span)
            } else {
                let step = span / (count - 1) as f32;
                (
                    (0..count).map(|i| (a + step * i as f32, i)).collect(),
                    step.max(0.0),
                )
            }
        }
        Spacing::Fixed(d) => {
            if !(0.01..=LIMIT).contains(&d) {
                return Err(ArrangeError::BadNumber);
            }
            // Places that fit: on a full loop the last must not land on the first.
            let fits = if full {
                ((total / d) - 1.0e-4).ceil().max(1.0)
            } else {
                (span / d + 1.0e-4).floor() + 1.0
            };
            if fits > MAX_SLOTS as f32 {
                return Err(ArrangeError::TooMany);
            }
            let fits = fits as usize;
            let n = if opts.repeat { fits } else { fits.min(count) };
            ((0..n).map(|i| (a + d * i as f32, i % count)).collect(), d)
        }
        Spacing::EvenGap => {
            let n = count;
            let even_at = |i: usize| {
                if full {
                    a + total * i as f32 / n as f32
                } else if n > 1 {
                    a + span * i as f32 / (n - 1) as f32
                } else {
                    a
                }
            };
            let mut pos: Vec<f32> = (0..n).map(even_at).collect();
            // Two rounds: the extents depend on the size ramp, which depends on the place.
            for _ in 0..2 {
                let e: Vec<f32> = (0..n).map(|i| extents[i] * ramp(pos[i])).collect();
                let sum: f32 = e.iter().sum();
                let g = if full {
                    (total - sum) / n as f32
                } else if n > 1 {
                    (span - (sum - e[0] / 2.0 - e[n - 1] / 2.0)) / (n - 1) as f32
                } else {
                    0.0
                };
                for i in 1..n {
                    pos[i] = pos[i - 1] + (e[i - 1] + e[i]) / 2.0 + g;
                }
            }
            let step = if full {
                total / n as f32
            } else if n > 1 {
                span / (n - 1) as f32
            } else {
                span
            };
            (pos.into_iter().zip(0..n).collect(), step)
        }
        Spacing::Gap(g) => {
            if !(g.is_finite() && g.abs() <= LIMIT) {
                return Err(ArrangeError::BadNumber);
            }
            let first_half = extents[0] * ramp(a) / 2.0;
            let mut places: Vec<(f32, usize)> = Vec::new();
            let mut s = a;
            let mut k = 0usize;
            loop {
                if !opts.repeat && k >= count {
                    break;
                }
                let item = k % count;
                let e = extents[item] * ramp(s);
                if k > 0 {
                    let past = if full {
                        s + e / 2.0 + g > a + total - first_half + 1.0e-4
                    } else {
                        s > a + span + 1.0e-4
                    };
                    if past {
                        break;
                    }
                }
                places.push((s, item));
                if places.len() > MAX_SLOTS {
                    return Err(ArrangeError::TooMany);
                }
                k += 1;
                let next = extents[k % count];
                let guess = s + e / 2.0 + g + next * ramp(s) / 2.0;
                let adv = e / 2.0 + g + next * ramp(guess) / 2.0;
                if adv < 0.01 {
                    if opts.repeat {
                        // Nothing moves on: the range would never fill up.
                        return Err(ArrangeError::BadNumber);
                    }
                    s += 0.01;
                } else {
                    s += adv;
                }
            }
            let step = if places.len() > 1 {
                (places[places.len() - 1].0 - places[0].0) / (places.len() - 1) as f32
            } else {
                span
            };
            (places, step)
        }
    };
    let slots = places
        .into_iter()
        .map(|(s, item)| {
            let (at, dir) = path.at(s);
            let mut turn = if opts.follow { fold_degrees(dir) } else { 0.0 };
            if opts.follow && opts.upright {
                if turn > 90.0 {
                    turn -= 180.0;
                } else if turn < -90.0 {
                    turn += 180.0;
                }
            }
            Slot {
                item,
                at,
                angle: turn + opts.angle,
                scale: ramp(s),
            }
        })
        .collect();
    Ok(Layout { slots, step })
}

// ------------------------------------------------------------------------- inside a shape

/// A small seeded random number generator (SplitMix64): the same seed gives the same numbers on
/// every machine.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x5DEE_CE66_D1CE_4E5B)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in 0..1.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A whole number below `n` (`n` > 0).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// The numbers `0..n` in a seeded random order.
pub fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut rng = Rng::new(seed);
    for i in (1..n).rev() {
        let j = rng.below(i + 1);
        v.swap(i, j);
    }
    v
}

/// Horizontal strips of the area's outline index (for the inside test).
const STRIPS: usize = 256;
/// Cells per side of the outline index for distances.
const EDGE_GRID: usize = 64;
/// Cells per side of the coarse grid used to measure the area and draw random points.
const AREA_GRID: usize = 96;
/// Rounds of the no-overlap pass.
const NO_OVERLAP_ROUNDS: usize = 40;

/// One outline with its fill rule.
struct Part {
    segs: Vec<(P, P)>,
    even_odd: bool,
    /// Segment indices per horizontal strip.
    strips: Vec<Vec<u32>>,
}

/// What `FillArea::spread` keeps objects away from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillEdge {
    /// Every object (its bounding circle) stays wholly inside, `margin` away from the outline.
    Inside,
    /// Only the middles stay inside (and `margin` away): objects may stick out over the edge.
    Overhang,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillOptions {
    pub seed: u64,
    pub edge: FillEdge,
    /// Pixels kept free along the outline (0..).
    pub margin: f32,
    /// Pixels between neighbouring objects' circles; `None` = worked out so the objects fill the
    /// whole area.
    pub gap: Option<f32>,
    /// `true`: every object keeps room for its own circle, so large and small ones neither
    /// overlap nor leave holes. `false`: the middles are spread evenly as if every object had
    /// the average size.
    pub by_size: bool,
    /// Afterwards push apart circles that still overlap (up to 40 rounds).
    pub no_overlap: bool,
    /// `true` (default): the biggest objects are placed first (they need the most room, the
    /// small ones fit in between). `false`: objects are placed in the order given, so the first
    /// ones get the best spots.
    pub largest_first: bool,
}

impl Default for FillOptions {
    fn default() -> Self {
        Self {
            seed: 1,
            edge: FillEdge::Inside,
            margin: 0.0,
            gap: None,
            by_size: true,
            no_overlap: false,
            largest_first: true,
        }
    }
}

/// Where the objects of a fill went.
#[derive(Clone, Debug, PartialEq)]
pub struct FillResult {
    /// One middle per radius given, in the same order.
    pub points: Vec<P>,
    /// The typical distance between neighbouring middles.
    pub spacing: f32,
    /// The gap between neighbouring circles that was aimed at (negative = the objects are too
    /// large for the area and overlap).
    pub gap: f32,
    /// Pairs of circles that still overlap at the end.
    pub overlaps: usize,
}

impl FillResult {
    /// The objects are too large (or too many) for the area.
    pub fn crowded(&self) -> bool {
        self.gap < 0.0
    }
}

/// A filled area made of one or more outlines, each with its own fill rule (holes stay empty).
/// A point is inside when it is inside ANY of them, so a group of shapes or a traced selection
/// with several islands works as one area. Built once; the inside test and the distance to the
/// outline use small indexes, so outlines with many thousand segments stay quick.
pub struct FillArea {
    parts: Vec<Part>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    strip_h: f32,
    /// (part, segment) per cell of the distance index.
    edge_cells: Vec<Vec<(u32, u32)>>,
    ecw: f32,
    ech: f32,
    perimeter: f32,
    /// Cells of the coarse grid whose middle is inside.
    cells: Vec<(usize, usize)>,
    cw: f32,
    ch: f32,
    size: f32,
}

impl FillArea {
    /// The area of `regions` (every subpath counts as closed; `bool` = even-odd rule).
    pub fn new(regions: &[(Flat, bool)]) -> Result<Self, ArrangeError> {
        let mut parts = Vec::new();
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (flat, even_odd) in regions {
            let mut segs = Vec::new();
            for (_, pts) in flat {
                let pts: Vec<P> = pts.iter().copied().filter(|&p| finite(p)).collect();
                if pts.len() < 3 {
                    continue;
                }
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    if dist(a, b) > 0.0 {
                        segs.push((a, b));
                    }
                    x0 = x0.min(a.0);
                    y0 = y0.min(a.1);
                    x1 = x1.max(a.0);
                    y1 = y1.max(a.1);
                }
            }
            if segs.len() >= 3 {
                parts.push(Part {
                    segs,
                    even_odd: *even_odd,
                    strips: Vec::new(),
                });
            }
        }
        if parts.is_empty() || x1 <= x0 || y1 <= y0 {
            return Err(ArrangeError::NoArea);
        }
        let strip_h = (y1 - y0) / STRIPS as f32;
        let strip = |y: f32| (((y - y0) / strip_h).floor().max(0.0) as usize).min(STRIPS - 1);
        let (ecw, ech) = ((x1 - x0) / EDGE_GRID as f32, (y1 - y0) / EDGE_GRID as f32);
        let ecell = |p: P| {
            (
                (((p.0 - x0) / ecw).floor().max(0.0) as usize).min(EDGE_GRID - 1),
                (((p.1 - y0) / ech).floor().max(0.0) as usize).min(EDGE_GRID - 1),
            )
        };
        let mut edge_cells: Vec<Vec<(u32, u32)>> = vec![Vec::new(); EDGE_GRID * EDGE_GRID];
        let mut perimeter = 0.0f32;
        for (pi, part) in parts.iter_mut().enumerate() {
            part.strips = vec![Vec::new(); STRIPS];
            for (si, &(a, b)) in part.segs.iter().enumerate() {
                perimeter += dist(a, b);
                for cell in &mut part.strips[strip(a.1.min(b.1))..=strip(a.1.max(b.1))] {
                    cell.push(si as u32);
                }
                let entry = (pi as u32, si as u32);
                let (c0, c1) = (ecell(a), ecell(b));
                let (cx0, cx1) = (c0.0.min(c1.0), c0.0.max(c1.0));
                let (cy0, cy1) = (c0.1.min(c1.1), c0.1.max(c1.1));
                if (cx1 - cx0 + 1) * (cy1 - cy0 + 1) <= 16 {
                    for cy in cy0..=cy1 {
                        for cx in cx0..=cx1 {
                            edge_cells[cy * EDGE_GRID + cx].push(entry);
                        }
                    }
                } else {
                    // A long slanted segment: the cells along it and their neighbours (the
                    // nearest point of the segment to any query lies in one of them).
                    let step = ecw.min(ech) * 0.5;
                    let n = ((dist(a, b) / step).ceil() as usize).clamp(1, 4 * EDGE_GRID);
                    let mut seen = HashSet::new();
                    for i in 0..=n {
                        let t = i as f32 / n as f32;
                        let (cx, cy) = ecell((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                        for dy in -1i32..=1 {
                            for dx in -1i32..=1 {
                                let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                                if (0..EDGE_GRID as i32).contains(&x)
                                    && (0..EDGE_GRID as i32).contains(&y)
                                    && seen.insert((x, y))
                                {
                                    edge_cells[y as usize * EDGE_GRID + x as usize].push(entry);
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut area = Self {
            parts,
            x0,
            y0,
            x1,
            y1,
            strip_h,
            edge_cells,
            ecw,
            ech,
            perimeter,
            cells: Vec::new(),
            cw: (x1 - x0) / AREA_GRID as f32,
            ch: (y1 - y0) / AREA_GRID as f32,
            size: 0.0,
        };
        let mut cells = Vec::new();
        for gy in 0..AREA_GRID {
            for gx in 0..AREA_GRID {
                if area.contains(area.cell_middle(gx, gy)) {
                    cells.push((gx, gy));
                }
            }
        }
        if cells.is_empty() {
            return Err(ArrangeError::NoArea);
        }
        area.size = cells.len() as f32 * area.cw * area.ch;
        area.cells = cells;
        Ok(area)
    }

    fn cell_middle(&self, gx: usize, gy: usize) -> P {
        (
            self.x0 + (gx as f32 + 0.5) * self.cw,
            self.y0 + (gy as f32 + 0.5) * self.ch,
        )
    }

    /// The area in square pixels (estimated on a 96 x 96 grid).
    pub fn size(&self) -> f32 {
        self.size
    }

    /// The length of all outlines.
    pub fn perimeter(&self) -> f32 {
        self.perimeter
    }

    /// Whether `p` is inside.
    pub fn contains(&self, p: P) -> bool {
        if !finite(p) || p.1 < self.y0 || p.1 > self.y1 || p.0 < self.x0 || p.0 > self.x1 {
            return false;
        }
        let k = (((p.1 - self.y0) / self.strip_h).floor().max(0.0) as usize).min(STRIPS - 1);
        self.parts.iter().any(|part| {
            let mut w = 0i32;
            for &si in &part.strips[k] {
                let (a, b) = part.segs[si as usize];
                if (a.1 <= p.1) != (b.1 <= p.1) {
                    let t = (p.1 - a.1) / (b.1 - a.1);
                    if a.0 + t * (b.0 - a.0) > p.0 {
                        w += if b.1 > a.1 { 1 } else { -1 };
                    }
                }
            }
            if part.even_odd { w % 2 != 0 } else { w != 0 }
        })
    }

    /// Distance to the nearest outline (of any part) and the nearest outline point.
    pub fn edge(&self, p: P) -> (f32, P) {
        fn closest(p: P, (a, b): (P, P)) -> (f32, P) {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0);
            let q = (a.0 + dx * t, a.1 + dy * t);
            (dist(p, q), q)
        }
        let mut best = (f32::MAX, p);
        let inside_box =
            finite(p) && p.0 >= self.x0 && p.0 <= self.x1 && p.1 >= self.y0 && p.1 <= self.y1;
        if !inside_box {
            for part in &self.parts {
                for &s in &part.segs {
                    let c = closest(p, s);
                    if c.0 < best.0 {
                        best = c;
                    }
                }
            }
            return best;
        }
        let g = EDGE_GRID as i32;
        let cx = (((p.0 - self.x0) / self.ecw).floor() as i32).clamp(0, g - 1);
        let cy = (((p.1 - self.y0) / self.ech).floor() as i32).clamp(0, g - 1);
        let m = self.ecw.min(self.ech);
        for r in 0..g {
            if r >= 1 && best.0 <= (r - 1) as f32 * m {
                break;
            }
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs() != r && dy.abs() != r {
                        continue;
                    }
                    let (x, y) = (cx + dx, cy + dy);
                    if !(0..g).contains(&x) || !(0..g).contains(&y) {
                        continue;
                    }
                    for &(pi, si) in &self.edge_cells[(y * g + x) as usize] {
                        let c = closest(p, self.parts[pi as usize].segs[si as usize]);
                        if c.0 < best.0 {
                            best = c;
                        }
                    }
                }
            }
        }
        best
    }

    /// Room left for objects once `margin` is kept free along the outline.
    fn room(&self, margin: f32) -> f32 {
        (self.size - self.perimeter * margin.max(0.0)).max(self.size * 0.05)
    }

    /// How many objects with circles of radius `radius` fit with `gap` pixels between them.
    pub fn capacity(&self, radius: f32, gap: f32, margin: f32) -> Result<usize, ArrangeError> {
        if !(radius.is_finite() && gap.is_finite() && margin.is_finite()) {
            return Err(ArrangeError::BadNumber);
        }
        let half = radius.max(0.0) + gap / 2.0;
        if half <= 1.0e-3 {
            return Err(ArrangeError::TooMany);
        }
        // Circles of radius `half` packed at the density of the spread (pi / 4).
        let n = (self.room(margin) / (4.0 * half * half)).floor().max(1.0);
        if n > MAX_SLOTS as f32 {
            return Err(ArrangeError::TooMany);
        }
        Ok(n as usize)
    }

    /// The typical distance between middles when `count` objects fill the area evenly.
    pub fn spacing_for(&self, count: usize, margin: f32) -> f32 {
        (self.room(margin) / count.max(1) as f32).sqrt()
    }

    fn random_point(&self, rng: &mut Rng) -> P {
        let fallback = {
            let (gx, gy) = self.cells[rng.below(self.cells.len())];
            self.cell_middle(gx, gy)
        };
        for _ in 0..8 {
            let (gx, gy) = self.cells[rng.below(self.cells.len())];
            let p = (
                self.x0 + (gx as f32 + rng.unit()) * self.cw,
                self.y0 + (gy as f32 + rng.unit()) * self.ch,
            );
            if self.contains(p) {
                return p;
            }
        }
        fallback
    }

    /// Spreads objects with bounding circles of `radii` inside the area: Mitchell's best
    /// candidate (each object, largest first, takes the one of 16 random candidates with the
    /// most room between its circle and those already placed and the outline), then rounds of
    /// relaxation that push circles apart to the wanted gap and away from the outline, and with
    /// `no_overlap` a final pass that only separates circles that still overlap. Moves that
    /// would leave the area are not made. Seeded: the same input gives the same points.
    pub fn spread(&self, radii: &[f32], opts: &FillOptions) -> Result<FillResult, ArrangeError> {
        let n = radii.len();
        if n == 0 {
            return Err(ArrangeError::NoObjects);
        }
        if n > MAX_SLOTS {
            return Err(ArrangeError::TooMany);
        }
        if !radii
            .iter()
            .all(|r| r.is_finite() && *r >= 0.0 && *r <= LIMIT)
            || !(opts.margin.is_finite() && (0.0..=LIMIT).contains(&opts.margin))
            || opts
                .gap
                .is_some_and(|g| !(g.is_finite() && g.abs() <= LIMIT))
        {
            return Err(ArrangeError::BadNumber);
        }
        let mean = radii.iter().sum::<f32>() / n as f32;
        let work: Vec<f32> = if opts.by_size {
            radii.to_vec()
        } else {
            vec![mean; n]
        };
        let margin = opts.margin;
        let gap = opts
            .gap
            .unwrap_or_else(|| auto_gap(&work, self.room(margin)));
        let need = |r: f32| match opts.edge {
            FillEdge::Inside => r + margin,
            FillEdge::Overhang => margin,
        };
        let rmax = work.iter().fold(0.0f32, |m, &r| m.max(r));
        let extent = (self.x1 - self.x0).max(self.y1 - self.y0);
        let h = (2.0 * rmax + gap).max(extent * 1.0e-4).max(1.0e-3);
        // Largest first: they need the most room, the small ones fit in between.
        let mut order: Vec<usize> = (0..n).collect();
        if opts.largest_first {
            order.sort_by(|&a, &b| work[b].total_cmp(&work[a]));
        }
        let mut rng = Rng::new(opts.seed);
        let reach = ((extent / h).ceil() as i32 + 2).clamp(2, 100_000);
        let mut grid = Grid::new(h, reach);
        let mut pts: Vec<P> = vec![(0.0, 0.0); n];
        let mut placed_r: Vec<f32> = vec![0.0; n];
        for (k, &i) in order.iter().enumerate() {
            let ri = work[i];
            let mut best: Option<(f32, P)> = None;
            for _ in 0..CANDIDATES {
                let c = self.random_point(&mut rng);
                let near = if k == 0 {
                    f32::MAX
                } else {
                    grid.clearance(c, ri, rmax, &pts, &placed_r)
                };
                let score = near.min(2.0 * (self.edge(c).0 - need(ri)));
                if best.is_none_or(|(b, _)| score > b) {
                    best = Some((score, c));
                }
            }
            let p = best.map_or_else(|| self.random_point(&mut rng), |b| b.1);
            pts[i] = p;
            placed_r[i] = ri;
            grid.insert(p, i);
        }
        // Relaxation: circles closer than the gap push each other apart, the outline pushes
        // circles nearer than their need (plus half the gap) inwards. All moves of a round are
        // worked out first, then made, so the order of the objects does not matter.
        for _ in 0..RELAX {
            let mut grid = Grid::new(h, 2);
            for (i, &p) in pts.iter().enumerate() {
                grid.insert(p, i);
            }
            pts = (0..n)
                .map(|i| {
                    let p = pts[i];
                    let (mut dx, mut dy) = (0.0f32, 0.0f32);
                    for j in grid.around(p) {
                        if j == i {
                            continue;
                        }
                        let q = pts[j];
                        let d = dist(p, q);
                        let target = work[i] + work[j] + gap;
                        if d < target {
                            let (ux, uy) = apart(p, q, d, i);
                            let push = (target - d) * 0.25;
                            dx += ux * push;
                            dy += uy * push;
                        }
                    }
                    let want = need(work[i]) + gap * 0.5;
                    let (de, q) = self.edge(p);
                    if de < want && de > 1.0e-6 {
                        let push = (want - de) * 0.25;
                        dx += (p.0 - q.0) / de * push;
                        dy += (p.1 - q.1) / de * push;
                    }
                    let m = (p.0 + dx, p.1 + dy);
                    if self.contains(m) { m } else { p }
                })
                .collect();
        }
        let rmax_true = radii.iter().fold(0.0f32, |m, &r| m.max(r));
        let true_need = |r: f32| match opts.edge {
            FillEdge::Inside => r + margin,
            FillEdge::Overhang => margin,
        };
        if opts.no_overlap && rmax_true > 0.0 {
            let h2 = (2.0 * rmax_true).max(1.0e-3);
            for _ in 0..NO_OVERLAP_ROUNDS {
                let mut grid = Grid::new(h2, 2);
                for (i, &p) in pts.iter().enumerate() {
                    grid.insert(p, i);
                }
                let mut any = false;
                let next: Vec<P> = (0..n)
                    .map(|i| {
                        let p = pts[i];
                        let (mut dx, mut dy) = (0.0f32, 0.0f32);
                        for j in grid.around(p) {
                            if j == i {
                                continue;
                            }
                            let q = pts[j];
                            let d = dist(p, q);
                            let target = radii[i] + radii[j];
                            if d < target {
                                any = true;
                                let (ux, uy) = apart(p, q, d, i);
                                let push = (target - d) * 0.4;
                                dx += ux * push;
                                dy += uy * push;
                            }
                        }
                        if dx == 0.0 && dy == 0.0 {
                            return p;
                        }
                        let (de, q) = self.edge(p);
                        let want = true_need(radii[i]);
                        if opts.edge == FillEdge::Inside && de < want && de > 1.0e-6 {
                            let push = (want - de) * 0.5;
                            dx += (p.0 - q.0) / de * push;
                            dy += (p.1 - q.1) / de * push;
                        }
                        let m = (p.0 + dx, p.1 + dy);
                        let ok = self.contains(m)
                            && (opts.edge == FillEdge::Overhang
                                || self.edge(m).0 >= want.min(de) - 1.0e-3);
                        if ok { m } else { p }
                    })
                    .collect();
                pts = next;
                if !any {
                    break;
                }
            }
        }
        let overlaps = if rmax_true > 0.0 {
            count_overlaps(&pts, radii, rmax_true)
        } else {
            0
        };
        Ok(FillResult {
            points: pts,
            spacing: (2.0 * mean + gap).max(0.0),
            gap,
            overlaps,
        })
    }
}

/// The unit direction from `q` to `p`; two points on top of each other are split by their
/// order.
fn apart(p: P, q: P, d: f32, i: usize) -> P {
    if d > 1.0e-6 {
        ((p.0 - q.0) / d, (p.1 - q.1) / d)
    } else {
        let a = (i as f32 * 2.399_963).sin_cos();
        (a.0, a.1)
    }
}

/// The gap between circles of `radii` at which they cover `room` at a density of pi / 4:
/// pi * sum (r + g/2)^2 = pi/4 * room, solved for g. For points this is sqrt(room / n), the
/// distance of an even spread.
fn auto_gap(radii: &[f32], room: f32) -> f32 {
    let n = radii.len().max(1) as f32;
    let s1: f32 = radii.iter().sum();
    let s2: f32 = radii.iter().map(|r| r * r).sum();
    // n/4 g^2 + s1 g + (s2 - room/4) = 0
    let disc = s1 * s1 - n * (s2 - room / 4.0);
    if disc < 0.0 {
        -2.0 * s1 / n
    } else {
        (disc.sqrt() - s1) * 2.0 / n
    }
}

/// Pairs of circles that overlap by more than a hair.
fn count_overlaps(pts: &[P], radii: &[f32], rmax: f32) -> usize {
    let mut grid = Grid::new((2.0 * rmax).max(1.0e-3), 2);
    for (i, &p) in pts.iter().enumerate() {
        grid.insert(p, i);
    }
    let mut n = 0;
    for (i, &p) in pts.iter().enumerate() {
        for j in grid.around(p) {
            if j > i {
                let lim = (radii[i] + radii[j]) * (1.0 - 1.0e-3) - 1.0e-4;
                if dist(p, pts[j]) < lim {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Grid cells with the points in them, for finding near neighbours.
struct Grid {
    h: f32,
    cells: HashMap<(i32, i32), Vec<usize>>,
    reach: i32,
}

impl Grid {
    fn new(h: f32, reach: i32) -> Self {
        Self {
            h,
            cells: HashMap::new(),
            reach,
        }
    }

    fn cell(&self, p: P) -> (i32, i32) {
        (
            (p.0 / self.h).floor().clamp(-1.0e9, 1.0e9) as i32,
            (p.1 / self.h).floor().clamp(-1.0e9, 1.0e9) as i32,
        )
    }

    fn insert(&mut self, p: P, i: usize) {
        let c = self.cell(p);
        self.cells.entry(c).or_default().push(i);
    }

    /// The room between a circle of radius `r` at `p` and the nearest placed circle
    /// (`f32::MAX` when there is none in reach). `rmax` is the largest placed radius.
    fn clearance(&self, p: P, r: f32, rmax: f32, pts: &[P], radii: &[f32]) -> f32 {
        let (cx, cy) = self.cell(p);
        let mut best = f32::MAX;
        for ring in 0..=self.reach {
            if ring >= 1 && (ring - 1) as f32 * self.h - r - rmax >= best {
                break;
            }
            for dy in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs() != ring && dy.abs() != ring {
                        continue;
                    }
                    if let Some(list) = self.cells.get(&(cx + dx, cy + dy)) {
                        for &j in list {
                            best = best.min(dist(p, pts[j]) - r - radii[j]);
                        }
                    }
                }
            }
        }
        best
    }

    /// Indices of the points within one cell of `p`'s cell.
    fn around(&self, p: P) -> impl Iterator<Item = usize> + '_ {
        let (cx, cy) = self.cell(p);
        (-1..=1).flat_map(move |dy| {
            (-1..=1).flat_map(move |dx| {
                self.cells
                    .get(&(cx + dx, cy + dy))
                    .into_iter()
                    .flatten()
                    .copied()
            })
        })
    }
}

/// `count` well spread points inside the filled area of `flat` (every subpath counts as closed;
/// `even_odd` picks the fill rule, so holes stay empty), and the typical distance between
/// neighbours. Points keep about half that distance from the outline where there is room.
pub fn fill(
    flat: &Flat,
    even_odd: bool,
    count: usize,
    opts: &FillOptions,
) -> Result<(Vec<P>, f32), ArrangeError> {
    if count == 0 {
        return Err(ArrangeError::NoObjects);
    }
    if count > MAX_SLOTS {
        return Err(ArrangeError::TooMany);
    }
    let area = FillArea::new(&[(flat.clone(), even_odd)])?;
    let r = area.spread(&vec![0.0; count], opts)?;
    if !(r.spacing.is_finite() && r.spacing > 0.0) {
        return Err(ArrangeError::NoArea);
    }
    Ok((r.points, r.spacing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{flatten, star};

    fn circle(r: f32, n: usize) -> Vec<P> {
        (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                (r * a.cos(), r * a.sin())
            })
            .collect()
    }

    fn near(a: P, b: P, tol: f32) -> bool {
        dist(a, b) <= tol
    }

    #[test]
    fn even_spacing_on_a_circle_is_even_and_follows_the_tangent() {
        let line = Polyline::new(&circle(100.0, 360), true).expect("line");
        let lay = along(&line, 8, &AlongOptions::default()).expect("slots");
        assert_eq!(lay.slots.len(), 8);
        for w in lay.slots.windows(2) {
            let d = dist(w[0].at, w[1].at);
            // Chord of 45 degrees on a radius-100 circle.
            assert!((d - 76.54).abs() < 0.5, "{d}");
        }
        assert!((lay.step - line.length() / 8.0).abs() < 1e-3);
        // At (100, 0) going round a y-down circle the tangent points down (90 degrees).
        assert!(near(lay.slots[0].at, (100.0, 0.0), 0.01));
        assert!(
            (lay.slots[0].angle - 90.0).abs() < 1.0,
            "{}",
            lay.slots[0].angle
        );
        for (i, s) in lay.slots.iter().enumerate() {
            assert_eq!(s.item, i);
        }
    }

    #[test]
    fn an_open_path_gets_an_object_at_each_end_and_a_closed_one_does_not_repeat_the_start() {
        let line = Polyline::new(&[(0.0, 0.0), (100.0, 0.0)], false).expect("line");
        let lay = along(&line, 5, &AlongOptions::default()).expect("slots");
        let xs: Vec<f32> = lay.slots.iter().map(|s| s.at.0).collect();
        assert_eq!(xs, vec![0.0, 25.0, 50.0, 75.0, 100.0]);
        let square = Polyline::new(
            &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)],
            true,
        )
        .expect("square");
        let lay = along(&square, 4, &AlongOptions::default()).expect("slots");
        let at: Vec<P> = lay.slots.iter().map(|s| s.at).collect();
        assert_eq!(
            at,
            vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
        );
        // One object on an open path sits at the start.
        let lay = along(&line, 1, &AlongOptions::default()).expect("one");
        assert_eq!(lay.slots[0].at, (0.0, 0.0));
    }

    #[test]
    fn the_start_offset_and_the_direction_move_the_places() {
        let square = Polyline::new(
            &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)],
            true,
        )
        .expect("square");
        let opts = AlongOptions {
            start: 0.125,
            ..AlongOptions::default()
        };
        let lay = along(&square, 4, &opts).expect("slots");
        assert!(near(lay.slots[0].at, (50.0, 0.0), 1e-3));
        assert!(near(lay.slots[1].at, (100.0, 50.0), 1e-3));
        let opts = AlongOptions {
            reverse: true,
            follow: true,
            ..AlongOptions::default()
        };
        let lay = along(&square, 4, &opts).expect("slots");
        assert!(near(lay.slots[0].at, (0.0, 0.0), 1e-3));
        assert!(near(lay.slots[1].at, (0.0, 100.0), 1e-3), "{:?}", lay.slots);
        assert!((lay.slots[0].angle - 90.0).abs() < 1e-3, "walks down first");
        let open = Polyline::new(&[(0.0, 0.0), (100.0, 0.0)], false).expect("line");
        let opts = AlongOptions {
            start: 0.5,
            ..AlongOptions::default()
        };
        let lay = along(&open, 3, &opts).expect("slots");
        let xs: Vec<f32> = lay.slots.iter().map(|s| s.at.0).collect();
        assert_eq!(xs, vec![50.0, 75.0, 100.0]);
    }

    #[test]
    fn rotation_follows_the_path_plus_the_offset_or_only_the_offset() {
        let line = Polyline::new(&[(0.0, 0.0), (0.0, 100.0)], false).expect("line");
        let opts = AlongOptions {
            angle: 10.0,
            ..AlongOptions::default()
        };
        let lay = along(&line, 2, &opts).expect("slots");
        assert!((lay.slots[0].angle - 100.0).abs() < 1e-3);
        let opts = AlongOptions {
            follow: false,
            angle: 10.0,
            ..AlongOptions::default()
        };
        let lay = along(&line, 2, &opts).expect("slots");
        assert!((lay.slots[1].angle - 10.0).abs() < 1e-3);
    }

    #[test]
    fn fixed_spacing_places_what_fits_or_cycles_the_objects() {
        let line = Polyline::new(&[(0.0, 0.0), (100.0, 0.0)], false).expect("line");
        let opts = AlongOptions {
            spacing: Spacing::Fixed(30.0),
            ..AlongOptions::default()
        };
        let lay = along(&line, 10, &opts).expect("slots");
        let xs: Vec<f32> = lay.slots.iter().map(|s| s.at.0.round()).collect();
        assert_eq!(xs, vec![0.0, 30.0, 60.0, 90.0], "four fit");
        let lay = along(&line, 2, &opts).expect("slots");
        assert_eq!(lay.slots.len(), 2, "only the objects there are");
        let opts = AlongOptions {
            spacing: Spacing::Fixed(25.0),
            repeat: true,
            ..AlongOptions::default()
        };
        let lay = along(&line, 2, &opts).expect("slots");
        let items: Vec<usize> = lay.slots.iter().map(|s| s.item).collect();
        assert_eq!(items, vec![0, 1, 0, 1, 0]);
        // A closed path never puts the last one on top of the first.
        let square = Polyline::new(
            &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)],
            true,
        )
        .expect("square");
        let opts = AlongOptions {
            spacing: Spacing::Fixed(100.0),
            repeat: true,
            ..AlongOptions::default()
        };
        assert_eq!(along(&square, 1, &opts).expect("slots").slots.len(), 4);
    }

    #[test]
    fn a_star_gets_its_objects_on_the_outline() {
        let data = nvp_core::VectorData {
            paths: vec![star(0.0, 0.0, 100.0, 40.0, 5, 0.0)],
            ..Default::default()
        };
        let line = Polyline::longest(&flatten(&data)).expect("line");
        assert!(line.closed());
        let lay = along(&line, 50, &AlongOptions::default()).expect("slots");
        assert_eq!(lay.slots.len(), 50);
        for s in &lay.slots {
            let r = s.at.0.hypot(s.at.1);
            assert!((39.0..=100.5).contains(&r), "{r}");
        }
    }

    #[test]
    fn degenerate_input_is_refused_or_harmless() {
        assert!(Polyline::new(&[], false).is_none());
        assert!(Polyline::new(&[(5.0, 5.0)], true).is_none());
        assert!(Polyline::new(&[(5.0, 5.0), (5.0, 5.0)], false).is_none());
        assert!(Polyline::new(&[(f32::NAN, 0.0), (1.0, 1.0)], false).is_none());
        let line = Polyline::new(&[(0.0, 0.0), (10.0, 0.0)], false).expect("line");
        assert_eq!(
            along(&line, 0, &AlongOptions::default()).unwrap_err(),
            ArrangeError::NoObjects
        );
        let bad = AlongOptions {
            spacing: Spacing::Fixed(0.0),
            ..AlongOptions::default()
        };
        assert_eq!(along(&line, 3, &bad).unwrap_err(), ArrangeError::BadNumber);
        let bad = AlongOptions {
            spacing: Spacing::Fixed(0.01),
            repeat: true,
            ..AlongOptions::default()
        };
        let long = Polyline::new(&[(0.0, 0.0), (1.0e6, 0.0)], false).expect("line");
        assert_eq!(along(&long, 3, &bad).unwrap_err(), ArrangeError::TooMany);
        let nan = AlongOptions {
            start: f32::NAN,
            ..AlongOptions::default()
        };
        assert_eq!(along(&line, 3, &nan).unwrap_err(), ArrangeError::BadNumber);
        // A single object, NaN distances: finite answers.
        let (p, a) = line.at(f32::NAN);
        assert!(p.0.is_finite() && a.is_finite());
        let flat: Flat = vec![(true, vec![(0.0, 0.0), (10.0, 0.0)])];
        assert_eq!(
            fill(
                &flat,
                false,
                3,
                &FillOptions {
                    seed: 1,
                    ..FillOptions::default()
                }
            )
            .unwrap_err(),
            ArrangeError::NoArea
        );
        assert_eq!(
            fill(
                &Vec::new(),
                false,
                3,
                &FillOptions {
                    seed: 1,
                    ..FillOptions::default()
                }
            )
            .unwrap_err(),
            ArrangeError::NoArea
        );
    }

    #[test]
    fn random_input_never_panics_and_gives_finite_places() {
        let mut rng = Rng::new(9);
        for i in 0..300 {
            let n = rng.below(6);
            let pts: Vec<P> = (0..n)
                .map(|_| (rng.unit() * 200.0 - 100.0, rng.unit() * 200.0 - 100.0))
                .collect();
            let Some(line) = Polyline::new(&pts, i % 2 == 0) else {
                continue;
            };
            let opts = AlongOptions {
                spacing: if i % 3 == 0 {
                    Spacing::Fixed(rng.unit() * 50.0)
                } else {
                    Spacing::Even
                },
                start: rng.unit() * 2.0 - 0.5,
                reverse: i % 5 == 0,
                follow: true,
                angle: rng.unit() * 720.0 - 360.0,
                repeat: i % 7 == 0,
                ..AlongOptions::default()
            };
            if let Ok(lay) = along(&line, 1 + rng.below(40), &opts) {
                for s in lay.slots {
                    assert!(s.at.0.is_finite() && s.at.1.is_finite() && s.angle.is_finite());
                }
            }
            let flat: Flat = vec![(true, pts.clone())];
            if let Ok((ps, sp)) = fill(
                &flat,
                i % 2 == 0,
                1 + rng.below(30),
                &FillOptions {
                    seed: i as u64,
                    ..FillOptions::default()
                },
            ) {
                assert!(sp.is_finite());
                assert!(ps.iter().all(|p| p.0.is_finite() && p.1.is_finite()));
            }
        }
    }

    #[test]
    fn fill_spreads_points_inside_without_crowding_and_is_repeatable() {
        let flat: Flat = vec![(true, circle(200.0, 128))];
        let (a, spacing) = fill(
            &flat,
            false,
            300,
            &FillOptions {
                seed: 7,
                ..FillOptions::default()
            },
        )
        .expect("fill");
        assert_eq!(a.len(), 300);
        let area = FillArea::new(&[(flat.clone(), false)]).expect("area");
        assert!(a.iter().all(|&p| area.contains(p)));
        let mut min = f32::MAX;
        for i in 0..a.len() {
            for j in i + 1..a.len() {
                min = min.min(dist(a[i], a[j]));
            }
        }
        assert!(
            min > spacing * 0.45,
            "closest pair {min} vs spacing {spacing}"
        );
        let (b, _) = fill(
            &flat,
            false,
            300,
            &FillOptions {
                seed: 7,
                ..FillOptions::default()
            },
        )
        .expect("fill");
        assert_eq!(a, b, "same seed, same points");
        let (c, _) = fill(
            &flat,
            false,
            300,
            &FillOptions {
                seed: 8,
                ..FillOptions::default()
            },
        )
        .expect("fill");
        assert_ne!(a, c, "another seed, other points");
    }

    #[test]
    fn fill_keeps_holes_empty() {
        // A ring: outer circle and an inner one (even-odd, and non-zero with the inner one
        // turning the other way).
        let outer = circle(200.0, 128);
        let mut inner = circle(100.0, 128);
        let flat: Flat = vec![(true, outer.clone()), (true, inner.clone())];
        let (pts, _) = fill(
            &flat,
            true,
            200,
            &FillOptions {
                seed: 3,
                ..FillOptions::default()
            },
        )
        .expect("fill");
        assert!(
            pts.iter()
                .all(|p| p.0.hypot(p.1) > 100.0 && p.0.hypot(p.1) < 200.0)
        );
        inner.reverse();
        let flat: Flat = vec![(true, outer), (true, inner)];
        let (pts, _) = fill(
            &flat,
            false,
            200,
            &FillOptions {
                seed: 3,
                ..FillOptions::default()
            },
        )
        .expect("fill");
        assert!(pts.iter().all(|p| p.0.hypot(p.1) > 100.0));
    }

    #[test]
    fn fill_of_fourteen_hundred_points_is_quick() {
        let data = nvp_core::VectorData {
            paths: vec![star(1920.0, 1080.0, 900.0, 380.0, 5, 0.0)],
            ..Default::default()
        };
        let t = std::time::Instant::now();
        let (pts, _) = fill(
            &flatten(&data),
            false,
            1400,
            &FillOptions {
                seed: 1,
                ..FillOptions::default()
            },
        )
        .expect("fill");
        assert_eq!(pts.len(), 1400);
        // Generous: debug builds on a busy machine. Release takes a few milliseconds.
        assert!(t.elapsed().as_secs_f32() < 10.0, "{:?}", t.elapsed());
    }

    #[test]
    fn gap_spacing_leaves_equal_room_between_the_objects_edges() {
        let line = Polyline::new(&[(0.0, 0.0), (100.0, 0.0)], false).expect("line");
        let opts = AlongOptions {
            spacing: Spacing::EvenGap,
            ..AlongOptions::default()
        };
        let lay = along_sized(&line, &[10.0, 30.0, 10.0], &opts).expect("slots");
        let xs: Vec<f32> = lay.slots.iter().map(|s| s.at.0).collect();
        // Edges: 0..5, 35..65, 95..100: gaps of 30 between them.
        assert_eq!(xs, vec![0.0, 50.0, 100.0]);
        // A fixed gap, repeated: centres 15 apart for 10 px objects with 5 px between them.
        let opts = AlongOptions {
            spacing: Spacing::Gap(5.0),
            repeat: true,
            ..AlongOptions::default()
        };
        let lay = along_sized(&line, &[10.0, 10.0], &opts).expect("slots");
        assert_eq!(lay.slots.len(), 7);
        assert!((lay.slots[6].at.0 - 90.0).abs() < 1e-3);
        // Mixed sizes: neighbours keep exactly the gap.
        let opts = AlongOptions {
            spacing: Spacing::Gap(2.0),
            repeat: true,
            ..AlongOptions::default()
        };
        let sizes = [4.0, 20.0, 9.0];
        let lay = along_sized(&line, &sizes, &opts).expect("slots");
        for w in lay.slots.windows(2) {
            let room = w[1].at.0 - w[0].at.0 - (sizes[w[0].item] + sizes[w[1].item]) / 2.0;
            assert!((room - 2.0).abs() < 1e-3, "{room}");
        }
        // A closed path: the last object keeps its gap to the first one too.
        let ring = Polyline::new(&circle(100.0, 720), true).expect("ring");
        let opts = AlongOptions {
            spacing: Spacing::Gap(10.0),
            repeat: true,
            ..AlongOptions::default()
        };
        let lay = along_sized(&ring, &[20.0, 40.0], &opts).expect("slots");
        let used: f32 = lay.slots.iter().map(|s| [20.0, 40.0][s.item] + 10.0).sum();
        assert!(used <= ring.length() + 0.5, "{used} > {}", ring.length());
        assert!(lay.slots.len() > 4);
        // Zero-size objects with no gap never fill up: refused instead of looping.
        let opts = AlongOptions {
            spacing: Spacing::Gap(0.0),
            repeat: true,
            ..AlongOptions::default()
        };
        assert_eq!(
            along_sized(&line, &[0.0], &opts).unwrap_err(),
            ArrangeError::BadNumber
        );
    }

    #[test]
    fn part_of_the_path_size_ramp_and_upright_objects() {
        let square = Polyline::new(
            &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)],
            true,
        )
        .expect("square");
        let opts = AlongOptions {
            length: 0.5,
            ..AlongOptions::default()
        };
        let lay = along(&square, 3, &opts).expect("slots");
        let at: Vec<P> = lay.slots.iter().map(|s| s.at).collect();
        assert_eq!(at, vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
        // Past the start point of a closed path.
        let opts = AlongOptions {
            start: 0.75,
            length: 0.5,
            ..AlongOptions::default()
        };
        let lay = along(&square, 3, &opts).expect("slots");
        assert!(near(lay.slots[1].at, (0.0, 0.0), 1e-3), "{:?}", lay.slots);
        assert!(near(lay.slots[2].at, (100.0, 0.0), 1e-3));
        // Size from 1 to 3 along an open line.
        let line = Polyline::new(&[(0.0, 0.0), (100.0, 0.0)], false).expect("line");
        let opts = AlongOptions {
            scale_start: 1.0,
            scale_end: 3.0,
            ..AlongOptions::default()
        };
        let lay = along(&line, 3, &opts).expect("slots");
        let sc: Vec<f32> = lay.slots.iter().map(|s| s.scale).collect();
        assert_eq!(sc, vec![1.0, 2.0, 3.0]);
        // A line walked to the left would turn objects upside down; upright turns them back.
        let back = Polyline::new(&[(100.0, 0.0), (0.0, 0.0)], false).expect("line");
        let lay = along(&back, 2, &AlongOptions::default()).expect("slots");
        assert!((lay.slots[0].angle.abs() - 180.0).abs() < 1e-3);
        let opts = AlongOptions {
            upright: true,
            ..AlongOptions::default()
        };
        let lay = along(&back, 2, &opts).expect("slots");
        assert!(lay.slots[0].angle.abs() < 1e-3, "{}", lay.slots[0].angle);
        let ring = Polyline::new(&circle(100.0, 360), true).expect("ring");
        let lay = along(&ring, 36, &opts).expect("slots");
        assert!(lay.slots.iter().all(|s| s.angle.abs() <= 90.0 + 1e-3));
        // Hostile numbers.
        for bad in [
            AlongOptions {
                length: f32::NAN,
                ..AlongOptions::default()
            },
            AlongOptions {
                length: -1.0,
                ..AlongOptions::default()
            },
            AlongOptions {
                scale_end: 0.0,
                ..AlongOptions::default()
            },
            AlongOptions {
                scale_start: f32::INFINITY,
                ..AlongOptions::default()
            },
            AlongOptions {
                spacing: Spacing::Gap(f32::NAN),
                ..AlongOptions::default()
            },
        ] {
            assert_eq!(
                along(&line, 3, &bad).unwrap_err(),
                ArrangeError::BadNumber,
                "{bad:?}"
            );
        }
        assert_eq!(
            along_sized(&line, &[f32::NAN], &AlongOptions::default()).unwrap_err(),
            ArrangeError::BadNumber
        );
    }

    fn shifted(pts: &[P], dx: f32, dy: f32) -> Vec<P> {
        pts.iter().map(|p| (p.0 + dx, p.1 + dy)).collect()
    }

    #[test]
    fn an_area_of_several_parts_is_filled_in_all_of_them() {
        // Two discs far apart (a group of two shapes).
        let regions = vec![
            (vec![(true, circle(50.0, 64))], false),
            (vec![(true, shifted(&circle(50.0, 64), 300.0, 0.0))], true),
        ];
        let area = FillArea::new(&regions).expect("area");
        assert!(area.contains((0.0, 0.0)) && area.contains((300.0, 0.0)));
        assert!(!area.contains((150.0, 0.0)));
        let r = area
            .spread(&[0.0; 40], &FillOptions::default())
            .expect("spread");
        let left = r.points.iter().filter(|p| p.0 < 150.0).count();
        assert!((15..=25).contains(&left), "{left} of 40 on the left");
        assert!(r.points.iter().all(|&p| area.contains(p)));
        // The distance index agrees with a plain search.
        let mut rng = Rng::new(5);
        for _ in 0..200 {
            let p = (rng.unit() * 500.0 - 100.0, rng.unit() * 200.0 - 100.0);
            let fast = area.edge(p).0;
            let slow = area
                .parts
                .iter()
                .flat_map(|part| part.segs.iter())
                .map(|&(a, b)| {
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy))
                        .clamp(0.0, 1.0);
                    dist(p, (a.0 + dx * t, a.1 + dy * t))
                })
                .fold(f32::MAX, f32::min);
            assert!((fast - slow).abs() < 1e-3, "{p:?}: {fast} vs {slow}");
        }
    }

    /// The largest pairwise overlap of circles, as a fraction of the sum of their radii.
    fn worst_overlap(pts: &[P], radii: &[f32]) -> f32 {
        let mut worst = 0.0f32;
        for i in 0..pts.len() {
            for j in i + 1..pts.len() {
                let s = radii[i] + radii[j];
                if s > 0.0 {
                    worst = worst.max((s - dist(pts[i], pts[j])) / s);
                }
            }
        }
        worst
    }

    #[test]
    fn the_placement_order_follows_the_list_when_largest_first_is_off() {
        let regions = vec![(vec![(true, circle(300.0, 256))], false)];
        let area = FillArea::new(&regions).expect("area");
        let radii: Vec<f32> = (0..40)
            .map(|i| if i % 8 == 0 { 30.0 } else { 8.0 })
            .collect();
        let on = FillOptions::default();
        let off = FillOptions {
            largest_first: false,
            ..on
        };
        let a = area.spread(&radii, &on).expect("spread");
        let b = area.spread(&radii, &off).expect("spread");
        let again = area.spread(&radii, &off).expect("spread");
        assert_eq!(b.points, again.points, "seeded, so repeatable");
        assert_ne!(a.points, b.points, "the order changes the layout");
        assert_eq!(b.points.len(), radii.len());
        for (p, rad) in b.points.iter().zip(&radii) {
            assert!(p.0.hypot(p.1) + rad <= 301.0, "{p:?} r {rad}");
        }
        // Reversing the list changes who is placed first, so the layout differs again.
        let rev: Vec<f32> = radii.iter().rev().copied().collect();
        let c = area.spread(&rev, &off).expect("spread");
        let back: Vec<P> = c.points.iter().rev().copied().collect();
        assert_ne!(b.points, back);
    }

    #[test]
    fn objects_of_mixed_sizes_get_room_for_their_own_size_and_stay_inside() {
        let regions = vec![(vec![(true, circle(300.0, 256))], false)];
        let area = FillArea::new(&regions).expect("area");
        // A few big ones and many small ones.
        let radii: Vec<f32> = (0..120)
            .map(|i| if i % 10 == 0 { 30.0 } else { 8.0 })
            .collect();
        let opts = FillOptions {
            no_overlap: true,
            ..FillOptions::default()
        };
        let r = area.spread(&radii, &opts).expect("spread");
        assert!(!r.crowded(), "room enough: gap {}", r.gap);
        assert_eq!(r.overlaps, 0, "no circles overlap");
        assert!(worst_overlap(&r.points, &radii) <= 1e-3);
        // Every circle wholly inside (within a pixel: the outline is a polygon).
        for (p, rad) in r.points.iter().zip(&radii) {
            assert!(p.0.hypot(p.1) + rad <= 301.0, "{p:?} r {rad}");
        }
        // Spread by the middles alone (the old way): big ones overlap their neighbours more.
        let even = FillOptions {
            by_size: false,
            ..FillOptions::default()
        };
        let e = area.spread(&radii, &even).expect("spread");
        assert!(
            worst_overlap(&e.points, &radii) > worst_overlap(&r.points, &radii),
            "sizes matter"
        );
        // Allowing overhang lets middles come closer to the outline.
        let over = FillOptions {
            edge: FillEdge::Overhang,
            ..FillOptions::default()
        };
        let o = area.spread(&radii, &over).expect("spread");
        let far = |pts: &[P]| pts.iter().map(|p| p.0.hypot(p.1)).fold(0.0f32, f32::max);
        assert!(
            far(&o.points) > far(&r.points),
            "overhang reaches further out"
        );
        // A margin keeps the circles that far from the outline.
        let margin = FillOptions {
            margin: 25.0,
            ..FillOptions::default()
        };
        let m = area.spread(&radii, &margin).expect("spread");
        for (p, rad) in m.points.iter().zip(&radii) {
            assert!(p.0.hypot(p.1) + rad <= 300.0 - 25.0 + 6.0, "{p:?} r {rad}");
        }
        // Same seed, same result.
        assert_eq!(area.spread(&radii, &opts).expect("again"), r);
    }

    #[test]
    fn the_automatic_gap_fills_the_area_and_capacity_matches_it() {
        let regions = vec![(vec![(true, circle(200.0, 256))], false)];
        let area = FillArea::new(&regions).expect("area");
        let a = std::f32::consts::PI * 200.0 * 200.0;
        assert!((area.size() - a).abs() / a < 0.02, "{}", area.size());
        assert!((area.perimeter() - std::f32::consts::TAU * 200.0).abs() < 2.0);
        // Points: the gap is the even spacing sqrt(A / n).
        let r = area
            .spread(&[0.0; 100], &FillOptions::default())
            .expect("spread");
        assert!((r.gap - area.spacing_for(100, 0.0)).abs() < 1e-2);
        // Circles: as many as the capacity says fit at that gap.
        let n = area.capacity(10.0, 4.0, 0.0).expect("capacity");
        let r = area
            .spread(&vec![10.0; n], &FillOptions::default())
            .expect("spread");
        assert!((r.gap - 4.0).abs() < 1.0, "{}", r.gap);
        // Far too many big ones: crowded.
        let r = area
            .spread(&[80.0; 50], &FillOptions::default())
            .expect("spread");
        assert!(r.crowded());
        assert!(area.capacity(0.0, 0.0, 0.0).is_err());
        assert!(area.capacity(f32::NAN, 1.0, 0.0).is_err());
        assert!(area.capacity(0.01, 0.01, 0.0).is_err(), "too many");
        // Hostile radii and margins are refused.
        let bad = [
            area.spread(&[f32::NAN], &FillOptions::default()),
            area.spread(&[-1.0], &FillOptions::default()),
            area.spread(
                &[1.0],
                &FillOptions {
                    margin: f32::INFINITY,
                    ..FillOptions::default()
                },
            ),
            area.spread(
                &[1.0],
                &FillOptions {
                    gap: Some(f32::NAN),
                    ..FillOptions::default()
                },
            ),
        ];
        assert!(
            bad.iter()
                .all(|r| r.as_ref().unwrap_err() == &ArrangeError::BadNumber)
        );
        assert_eq!(
            area.spread(&[], &FillOptions::default()).unwrap_err(),
            ArrangeError::NoObjects
        );
    }

    #[test]
    fn a_traced_outline_with_many_segments_fills_quickly() {
        // 20 000 segments, a ring with a hole (even-odd), like a traced selection.
        let outer = circle(800.0, 12_000);
        let inner = circle(300.0, 8_000);
        let regions = vec![(vec![(true, outer), (true, inner)], true)];
        let t = std::time::Instant::now();
        let area = FillArea::new(&regions).expect("area");
        let radii: Vec<f32> = (0..1500).map(|i| 6.0 + (i % 4) as f32 * 3.0).collect();
        let r = area
            .spread(
                &radii,
                &FillOptions {
                    no_overlap: true,
                    ..FillOptions::default()
                },
            )
            .expect("spread");
        let took = t.elapsed();
        assert!(
            r.points
                .iter()
                .all(|p| p.0.hypot(p.1) > 300.0 && p.0.hypot(p.1) < 800.0)
        );
        eprintln!("1500 objects in a 20 000 segment ring: {took:?}");
        // Generous: debug builds on a busy machine.
        assert!(took.as_secs_f32() < 20.0, "{took:?}");
    }

    #[test]
    fn shuffles_are_seeded_permutations() {
        let a = shuffled(50, 4);
        let mut sorted = a.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
        assert_eq!(a, shuffled(50, 4));
        assert_ne!(a, shuffled(50, 5));
        assert!(shuffled(0, 1).is_empty());
    }
}
