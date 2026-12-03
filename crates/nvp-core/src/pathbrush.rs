//! Path brushes: strokes that are not a line of even width. A *tapered* stroke swells from
//! nothing and shrinks back to nothing along the path; a *stamp* stroke repeats a small shape
//! along the path (dots, stars, arrows ...), turned along the path if you like.
//!
//! The geometry is made here as plain polygons, to be filled with the non-zero rule, so the
//! renderer (`nvp-vector`) and the SVG writer (`nvp-io`) draw exactly the same thing.

use crate::vector::{LineCap, Node, SubPath};

/// The most stamps one stroke may place (a very long path gets wider spacing instead).
pub const MAX_STAMPS: usize = 4000;
/// How far, in pixels, neighbouring pieces of a tapered stroke overlap.
const OVERLAP: f32 = 0.75;
/// The most polygons the geometry of one stroke may consist of.
const MAX_POLYGONS: usize = 20_000;

/// The shapes a stamp stroke can repeat. Each is drawn upright, pointing right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampShape {
    Circle,
    Square,
    Diamond,
    Triangle,
    Star,
    Arrow,
    Leaf,
    Heart,
}

impl StampShape {
    pub const ALL: [StampShape; 8] = [
        StampShape::Circle,
        StampShape::Square,
        StampShape::Diamond,
        StampShape::Triangle,
        StampShape::Star,
        StampShape::Arrow,
        StampShape::Leaf,
        StampShape::Heart,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StampShape::Circle => "Dots",
            StampShape::Square => "Squares",
            StampShape::Diamond => "Diamonds",
            StampShape::Triangle => "Triangles",
            StampShape::Star => "Stars",
            StampShape::Arrow => "Arrows",
            StampShape::Leaf => "Leaves",
            StampShape::Heart => "Hearts",
        }
    }

    /// The outline in a unit box (-0.5..0.5), pointing along +x, y down.
    fn outline(self) -> Vec<(f32, f32)> {
        use std::f32::consts::{PI, TAU};
        match self {
            StampShape::Circle => (0..20)
                .map(|i| {
                    let a = i as f32 / 20.0 * TAU;
                    (0.5 * a.cos(), 0.5 * a.sin())
                })
                .collect(),
            StampShape::Square => vec![(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)],
            StampShape::Diamond => vec![(0.5, 0.0), (0.0, 0.5), (-0.5, 0.0), (0.0, -0.5)],
            StampShape::Triangle => vec![(0.5, 0.0), (-0.5, 0.5), (-0.5, -0.5)],
            StampShape::Star => (0..10)
                .map(|i| {
                    let a = i as f32 / 10.0 * TAU;
                    let r = if i % 2 == 0 { 0.5 } else { 0.2 };
                    (r * a.cos(), r * a.sin())
                })
                .collect(),
            StampShape::Arrow => vec![
                (0.5, 0.0),
                (0.0, 0.5),
                (0.0, 0.2),
                (-0.5, 0.2),
                (-0.5, -0.2),
                (0.0, -0.2),
                (0.0, -0.5),
            ],
            StampShape::Leaf => {
                let n = 12;
                let side = |sign: f32| {
                    (0..=n).map(move |i| {
                        let t = i as f32 / n as f32;
                        (-0.5 + t, sign * 0.3 * (PI * t).sin())
                    })
                };
                let upper: Vec<_> = side(-1.0).collect();
                let lower: Vec<_> = side(1.0).collect();
                upper
                    .into_iter()
                    .chain(lower.into_iter().rev().skip(1))
                    .collect()
            }
            StampShape::Heart => (0..24)
                .map(|i| {
                    let t = i as f32 / 24.0 * TAU;
                    let x = 16.0 * t.sin().powi(3);
                    let y = 13.0 * t.cos()
                        - 5.0 * (2.0 * t).cos()
                        - 2.0 * (3.0 * t).cos()
                        - (4.0 * t).cos();
                    // Upright on screen (the tip points down), scaled into the unit box.
                    (x / 34.0, -(y - 2.0) / 34.0)
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PathBrush {
    /// The width follows the path: from nothing up to full over the first `start` of the length
    /// (0..=0.5), and back to nothing over the last `end`. Closed paths keep a constant width.
    Tapered { start: f32, end: f32 },
    /// A shape repeated along the path.
    Stamp {
        shape: StampShape,
        /// Distance between stamps, in stroke widths.
        spacing: f32,
        /// Turn each stamp to follow the path.
        follow: bool,
        /// How much the sizes vary, 0..=1.
        size_jitter: f32,
        /// How far stamps stray sideways, in stroke widths, 0..=1.
        offset_jitter: f32,
        /// Different seeds give different scatter.
        seed: u32,
    },
}

impl PathBrush {
    /// A tapered brush with both ends coming to a point.
    pub fn tapered() -> Self {
        PathBrush::Tapered {
            start: 0.3,
            end: 0.3,
        }
    }

    /// A stamp brush with sensible settings.
    pub fn stamp(shape: StampShape) -> Self {
        PathBrush::Stamp {
            shape,
            spacing: 1.4,
            follow: true,
            size_jitter: 0.0,
            offset_jitter: 0.0,
            seed: 1,
        }
    }

    /// Brings every number into its range.
    pub fn sanitize(&mut self) {
        let tame = |v: f32, lo: f32, hi: f32, default: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                default
            }
        };
        match self {
            PathBrush::Tapered { start, end } => {
                *start = tame(*start, 0.0, 0.5, 0.3);
                *end = tame(*end, 0.0, 0.5, 0.3);
            }
            PathBrush::Stamp {
                spacing,
                size_jitter,
                offset_jitter,
                ..
            } => {
                *spacing = tame(*spacing, 0.05, 20.0, 1.4);
                *size_jitter = tame(*size_jitter, 0.0, 1.0, 0.0);
                *offset_jitter = tame(*offset_jitter, 0.0, 1.0, 0.0);
            }
        }
    }
}

pub(crate) type P = (f32, f32);

/// Points along a subpath as straight pieces (curves split finely enough for the stroke width).
fn flatten(path: &SubPath) -> Vec<P> {
    let mut out: Vec<P> = Vec::new();
    let Some(first) = path.nodes.first() else {
        return out;
    };
    out.push((first.x, first.y));
    let segment = |a: &Node, b: &Node, out: &mut Vec<P>| {
        if a.h_out.is_none() && b.h_in.is_none() {
            out.push((b.x, b.y));
            return;
        }
        let c1 = a.h_out.unwrap_or((a.x, a.y));
        let c2 = b.h_in.unwrap_or((b.x, b.y));
        let len = dist((a.x, a.y), c1) + dist(c1, c2) + dist(c2, (b.x, b.y));
        let steps = (len / 3.0).ceil().clamp(8.0, 128.0) as usize;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            out.push((
                w0 * a.x + w1 * c1.0 + w2 * c2.0 + w3 * b.x,
                w0 * a.y + w1 * c1.1 + w2 * c2.1 + w3 * b.y,
            ));
        }
    };
    for w in path.nodes.windows(2) {
        segment(&w[0], &w[1], &mut out);
    }
    if path.closed && path.nodes.len() > 1 {
        segment(&path.nodes[path.nodes.len() - 1], &path.nodes[0], &mut out);
    }
    // Repeated points make directions meaningless.
    let mut clean: Vec<P> = Vec::with_capacity(out.len());
    for p in out {
        if clean.last().is_none_or(|&q| dist(p, q) > 1e-3) {
            clean.push(p);
        }
    }
    if path.closed && clean.len() > 1 && dist(clean[0], clean[clean.len() - 1]) <= 1e-3 {
        clean.pop();
    }
    clean
}

pub(crate) fn dist(a: P, b: P) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn area(poly: &[P]) -> f32 {
    (0..poly.len())
        .map(|i| {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            p.0 * q.1 - q.0 * p.1
        })
        .sum::<f32>()
        / 2.0
}

/// A polygon turned to run the positive way round (so that overlapping ones add up under the
/// non-zero rule); `None` if it has no area.
pub(crate) fn oriented(mut poly: Vec<P>) -> Option<Vec<P>> {
    if poly.len() < 3 || poly.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return None;
    }
    let a = area(&poly);
    if a.abs() < 1e-6 {
        return None;
    }
    if a < 0.0 {
        poly.reverse();
    }
    Some(poly)
}

pub(crate) fn circle(c: P, r: f32) -> Vec<P> {
    let n = (r * 0.9).ceil().clamp(8.0, 48.0) as usize;
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            (c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

pub(crate) fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// A number in -1..=1 that depends only on the seed and the index (so a stroke always looks the
/// same).
fn noise(seed: u32, index: u32, channel: u32) -> f32 {
    let mut z = (u64::from(seed) << 40) ^ (u64::from(index) << 8) ^ u64::from(channel);
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// Splits long pieces of a path into short ones, so the width can change along them.
fn resample(points: &[P], closed: bool, max_len: f32) -> Vec<P> {
    let n = points.len();
    if n < 2 {
        return points.to_vec();
    }
    let segs = if closed { n } else { n - 1 };
    let total: f32 = (0..segs)
        .map(|i| dist(points[i], points[(i + 1) % n]))
        .sum();
    // At most about 4000 pieces however long the path is.
    let max_len = max_len.max(total / 4000.0).max(1e-3);
    let mut out = Vec::with_capacity(n);
    for i in 0..segs {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let pieces = (dist(a, b) / max_len).ceil().max(1.0) as usize;
        for k in 0..pieces {
            let t = k as f32 / pieces as f32;
            out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
    }
    if !closed {
        out.push(points[n - 1]);
    }
    out
}

fn tapered(
    points: &[P],
    closed: bool,
    width: f32,
    cap: LineCap,
    start: f32,
    end: f32,
) -> Vec<Vec<P>> {
    varied(points, closed, false, width, cap, |t| {
        let up = if start > 0.0 { smooth(t / start) } else { 1.0 };
        let down = if end > 0.0 {
            smooth((1.0 - t) / end)
        } else {
            1.0
        };
        up.min(down)
    })
}

/// A stroke whose width is `width * factor(t)`, `t` being the share of the path's length (0..=1)
/// travelled so far. Closed paths keep the full width unless `vary_closed` (then `factor` must
/// give the same width at 0 and at 1).
fn varied(
    points: &[P],
    closed: bool,
    vary_closed: bool,
    width: f32,
    cap: LineCap,
    factor: impl Fn(f32) -> f32,
) -> Vec<Vec<P>> {
    let resampled = resample(points, closed, (width / 8.0).clamp(1.0, 4.0));
    let points = &resampled[..];
    let n = points.len();
    let mut out = Vec::new();
    if n < 2 {
        if let Some(&p) = points.first()
            && cap == LineCap::Round
            && !closed
        {
            out.extend(oriented(circle(p, width / 2.0)));
        }
        return out;
    }
    let mut at = vec![0.0f32];
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        at.push(at[i] + dist(points[i], points[(i + 1) % n]));
    }
    let total = at[segs].max(1e-6);
    let w_at = |i: usize| -> f32 {
        if closed && !vary_closed {
            return width;
        }
        width * factor((at[i] / total).clamp(0.0, 1.0)).max(0.0)
    };
    for i in 0..segs {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let len = dist(a, b);
        if len < 1e-6 {
            continue;
        }
        let (nx, ny) = (-(b.1 - a.1) / len, (b.0 - a.0) / len);
        let wa = w_at(i) / 2.0;
        let wb = if closed && !vary_closed {
            wa
        } else {
            w_at(i + 1) / 2.0
        };
        // Each piece reaches a little into its neighbours: pieces that only touch would leave
        // faint seams where the anti-aliased edges meet.
        let (dx, dy) = ((b.0 - a.0) / len * OVERLAP, (b.1 - a.1) / len * OVERLAP);
        let (a, b) = ((a.0 - dx, a.1 - dy), (b.0 + dx, b.1 + dy));
        out.extend(oriented(vec![
            (a.0 + nx * wa, a.1 + ny * wa),
            (b.0 + nx * wb, b.1 + ny * wb),
            (b.0 - nx * wb, b.1 - ny * wb),
            (a.0 - nx * wa, a.1 - ny * wa),
        ]));
    }
    // Round joins where the path turns, and round ends.
    let turn_at = |i: usize| -> f32 {
        let (p, q, r) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        let (d1, d2) = ((q.0 - p.0, q.1 - p.1), (r.0 - q.0, r.1 - q.1));
        let cross = d1.0 * d2.1 - d1.1 * d2.0;
        let dot = d1.0 * d2.0 + d1.1 * d2.1;
        cross.atan2(dot).abs()
    };
    let range = if closed { 0..n } else { 1..n - 1 };
    for i in range {
        let w = w_at(i);
        // A round join wherever the outer edges would otherwise leave a visible gap.
        if w > 0.25 && turn_at(i) * w / 2.0 > 0.4 {
            out.extend(oriented(circle(points[i], w / 2.0)));
        }
    }
    if !closed && cap == LineCap::Round {
        for (i, p) in [(0, points[0]), (n - 1, points[n - 1])] {
            let w = w_at(i);
            if w > 0.25 {
                out.extend(oriented(circle(p, w / 2.0)));
            }
        }
    }
    out
}

fn stamped(points: &[P], closed: bool, width: f32, brush: &PathBrush) -> Vec<Vec<P>> {
    let PathBrush::Stamp {
        shape,
        spacing,
        follow,
        size_jitter,
        offset_jitter,
        seed,
    } = *brush
    else {
        return Vec::new();
    };
    let n = points.len();
    if n == 0 {
        return Vec::new();
    }
    let mut at = vec![0.0f32];
    let segs = if closed { n } else { n.saturating_sub(1) };
    for i in 0..segs {
        at.push(at[i] + dist(points[i], points[(i + 1) % n]));
    }
    let total = at[segs];
    let mut step = (spacing * width.max(0.5)).max(0.05);
    if total / step > MAX_STAMPS as f32 {
        step = total / MAX_STAMPS as f32;
    }
    let count = if closed {
        (total / step).floor().max(1.0) as usize
    } else {
        (total / step).floor() as usize + 1
    };
    let outline = shape.outline();
    let mut out = Vec::new();
    let mut seg = 0usize;
    for k in 0..count.min(MAX_STAMPS) {
        let s = (k as f32 * step).min(total);
        while seg + 1 < segs && at[seg + 1] < s {
            seg += 1;
        }
        // Position and direction at distance s.
        let (centre, dir) = if segs == 0 {
            (points[0], (1.0, 0.0))
        } else {
            let (a, b) = (points[seg], points[(seg + 1) % n]);
            let len = dist(a, b).max(1e-6);
            let t = ((s - at[seg]) / len).clamp(0.0, 1.0);
            (
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t),
                ((b.0 - a.0) / len, (b.1 - a.1) / len),
            )
        };
        let k32 = k as u32;
        let size = (width * (1.0 + size_jitter * 0.6 * noise(seed, k32, 1))).max(width * 0.1);
        let side = offset_jitter * width * noise(seed, k32, 2);
        let angle = if follow {
            dir.1.atan2(dir.0)
        } else if offset_jitter > 0.0 {
            noise(seed, k32, 3) * std::f32::consts::PI
        } else {
            0.0
        };
        let (sin, cos) = angle.sin_cos();
        let (nx, ny) = (-dir.1, dir.0);
        let origin = (centre.0 + nx * side, centre.1 + ny * side);
        let poly = outline
            .iter()
            .map(|&(x, y)| {
                let (x, y) = (x * size, y * size);
                (origin.0 + x * cos - y * sin, origin.1 + x * sin + y * cos)
            })
            .collect();
        out.extend(oriented(poly));
    }
    out
}

/// The polygons that make up the stroke of `paths` drawn with `brush` at full width `width`.
/// Fill them all together with the non-zero rule.
pub fn polygons(
    paths: &[SubPath],
    width: f32,
    cap: LineCap,
    brush: &PathBrush,
) -> Vec<Vec<(f32, f32)>> {
    let mut brush = brush.clone();
    brush.sanitize();
    let width = if width.is_finite() {
        width.clamp(0.0, 2000.0)
    } else {
        0.0
    };
    if width <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for path in paths {
        let points = flatten(path);
        let polys = match &brush {
            PathBrush::Tapered { start, end } => {
                tapered(&points, path.closed, width, cap, *start, *end)
            }
            PathBrush::Stamp { .. } => stamped(&points, path.closed, width, &brush),
        };
        out.extend(polys);
        if out.len() > MAX_POLYGONS {
            out.truncate(MAX_POLYGONS);
            break;
        }
    }
    out
}

/// The polygons of a stroke whose width follows `profile` along each path (a closed path/// a loop wraps round, see `WidthProfile::factor_closed`). Fill them with the non-zero rule.
pub fn profile_polygons(
    paths: &[SubPath],
    width: f32,
    cap: LineCap,
    profile: &crate::strokeopts::WidthProfile,
) -> Vec<Vec<(f32, f32)>> {
    let width = if width.is_finite() {
        width.clamp(0.0, 4000.0)
    } else {
        0.0
    };
    if width <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for path in paths {
        let points = flatten(path);
        let closed = path.closed;
        out.extend(varied(&points, closed, true, width, cap, |t| {
            if closed {
                profile.factor_closed(t)
            } else {
                profile.factor(t)
            }
        }));
        if out.len() > MAX_POLYGONS {
            out.truncate(MAX_POLYGONS);
            break;
        }
    }
    out
}

/// How far a brush stroke can reach beyond the path, in canvas pixels (for sizing the picture).
pub fn reach(width: f32, brush: &PathBrush) -> f32 {
    match brush {
        PathBrush::Tapered { .. } => width / 2.0,
        PathBrush::Stamp {
            size_jitter,
            offset_jitter,
            ..
        } => {
            width
                * (0.5 * (1.0 + 0.6 * size_jitter.clamp(0.0, 1.0)) * 1.5
                    + offset_jitter.clamp(0.0, 1.0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(x0: f32, y0: f32, x1: f32, y1: f32) -> SubPath {
        SubPath {
            nodes: vec![Node::corner(x0, y0), Node::corner(x1, y1)],
            closed: false,
        }
    }

    /// The full width of the stroke at canvas x: the extent of the polygons' vertical span there,
    /// found by sampling with an even-odd/non-zero point test.
    fn thickness_at(polys: &[Vec<P>], x: f32) -> f32 {
        let inside = |px: f32, py: f32| {
            polys.iter().any(|poly| {
                let mut c = false;
                let n = poly.len();
                for i in 0..n {
                    let (a, b) = (poly[i], poly[(i + 1) % n]);
                    if (a.1 > py) != (b.1 > py) && px < (b.0 - a.0) * (py - a.1) / (b.1 - a.1) + a.0
                    {
                        c = !c;
                    }
                }
                c
            })
        };
        let mut covered = 0.0;
        let mut y = -40.0;
        while y < 40.0 {
            if inside(x, y) {
                covered += 0.05;
            }
            y += 0.05;
        }
        covered
    }

    #[test]
    fn a_tapered_stroke_is_thin_at_the_ends_and_full_in_the_middle() {
        let polys = polygons(
            &[line(0.0, 0.0, 100.0, 0.0)],
            20.0,
            LineCap::Butt,
            &PathBrush::Tapered {
                start: 0.3,
                end: 0.3,
            },
        );
        assert!(!polys.is_empty());
        let (near_start, quarter, middle, near_end) = (
            thickness_at(&polys, 1.0),
            thickness_at(&polys, 15.0),
            thickness_at(&polys, 50.0),
            thickness_at(&polys, 99.0),
        );
        assert!(near_start < 2.0, "pointed start: {near_start}");
        assert!(near_end < 2.0, "pointed end: {near_end}");
        assert!((middle - 20.0).abs() < 0.3, "full width: {middle}");
        assert!(
            quarter > near_start && quarter < middle,
            "swells in between: {quarter}"
        );
        // Only the start tapers when end is 0 (a butt end keeps full width).
        let polys = polygons(
            &[line(0.0, 0.0, 100.0, 0.0)],
            20.0,
            LineCap::Butt,
            &PathBrush::Tapered {
                start: 0.5,
                end: 0.0,
            },
        );
        assert!(thickness_at(&polys, 1.0) < 2.0);
        assert!((thickness_at(&polys, 99.0) - 20.0).abs() < 0.5);
    }

    #[test]
    fn corners_and_curves_get_round_joins_and_closed_paths_keep_their_width() {
        let corner = SubPath {
            nodes: vec![
                Node::corner(0.0, 0.0),
                Node::corner(50.0, 0.0),
                Node::corner(50.0, 50.0),
            ],
            closed: false,
        };
        let b = PathBrush::Tapered {
            start: 0.0,
            end: 0.0,
        };
        let polys = polygons(&[corner], 10.0, LineCap::Butt, &b);
        // Round pieces at the corner: polygons about the size of a circle of radius 5.
        let disc = |r: f32| std::f32::consts::PI * r * r;
        let round_at = |polys: &[Vec<P>], r: f32| -> Vec<P> {
            polys
                .iter()
                .filter(|p| (area(p) - disc(r)).abs() < disc(r) * 0.15)
                .map(|p| {
                    let n = p.len() as f32;
                    p.iter()
                        .fold((0.0, 0.0), |a, q| (a.0 + q.0 / n, a.1 + q.1 / n))
                })
                .collect()
        };
        let joins = round_at(&polys, 5.0);
        assert_eq!(joins.len(), 1, "one round join at the one corner");
        assert!((joins[0].0 - 50.0).abs() < 0.2 && joins[0].1.abs() < 0.2);
        // Straight stretches get no joins however finely they are cut up.
        assert!(polys.len() > 5);
        // A closed square keeps full width all the way round, with a join at each corner.
        let sq = SubPath {
            nodes: vec![
                Node::corner(0.0, 0.0),
                Node::corner(40.0, 0.0),
                Node::corner(40.0, 40.0),
                Node::corner(0.0, 40.0),
            ],
            closed: true,
        };
        let polys = polygons(&[sq], 8.0, LineCap::Butt, &PathBrush::tapered());
        assert_eq!(round_at(&polys, 4.0).len(), 4);
        assert!(polys.iter().all(|p| area(p) > 0.0), "all run the same way");
        // A curve is split into many pieces.
        let curve = SubPath {
            nodes: vec![
                Node {
                    x: 0.0,
                    y: 0.0,
                    h_in: None,
                    h_out: Some((30.0, 60.0)),
                    hide_edge: false,
                },
                Node {
                    x: 100.0,
                    y: 0.0,
                    h_in: Some((70.0, 60.0)),
                    h_out: None,
                    hide_edge: false,
                },
            ],
            closed: false,
        };
        assert!(polygons(&[curve], 6.0, LineCap::Round, &b).len() > 20);
    }

    #[test]
    fn stamps_sit_at_the_spacing_along_the_path_and_follow_it() {
        let b = PathBrush::Stamp {
            shape: StampShape::Arrow,
            spacing: 2.0,
            follow: true,
            size_jitter: 0.0,
            offset_jitter: 0.0,
            seed: 1,
        };
        // Width 10, spacing 2 widths = every 20 px along 100 px: 6 stamps (0, 20 ... 100).
        let polys = polygons(&[line(0.0, 0.0, 100.0, 0.0)], 10.0, LineCap::Butt, &b);
        assert_eq!(polys.len(), 6);
        let centre = |p: &Vec<P>| {
            let (x, y) = p.iter().fold((0.0, 0.0), |a, q| (a.0 + q.0, a.1 + q.1));
            (x / p.len() as f32, y / p.len() as f32)
        };
        let xs: Vec<f32> = polys.iter().map(|p| centre(p).0).collect();
        for (i, x) in xs.iter().enumerate() {
            assert!((x - 20.0 * i as f32).abs() < 4.0, "stamp {i} at {x}");
        }
        // Going straight up, the arrows point up: the tip (smallest y) is where the path ends.
        let up = polygons(&[line(0.0, 0.0, 0.0, -100.0)], 10.0, LineCap::Butt, &b);
        let tip_y = up[0].iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let tail_y = up[0].iter().map(|p| p.1).fold(f32::MIN, f32::max);
        assert!(
            tip_y < -4.0 && tail_y < 6.0,
            "the first arrow points up: {tip_y} {tail_y}"
        );
        // Not following keeps them upright (pointing right) whatever the direction.
        let fixed = PathBrush::Stamp {
            shape: StampShape::Arrow,
            spacing: 2.0,
            follow: false,
            size_jitter: 0.0,
            offset_jitter: 0.0,
            seed: 1,
        };
        let side = polygons(&[line(0.0, 0.0, 0.0, -100.0)], 10.0, LineCap::Butt, &fixed);
        let x_max = side[0].iter().map(|p| p.0).fold(f32::MIN, f32::max);
        assert!((x_max - 5.0).abs() < 0.1, "tip points right: {x_max}");
    }

    #[test]
    fn scatter_is_repeatable_varies_with_the_seed_and_stays_within_bounds() {
        let mk = |seed| PathBrush::Stamp {
            shape: StampShape::Star,
            spacing: 1.5,
            follow: false,
            size_jitter: 1.0,
            offset_jitter: 1.0,
            seed,
        };
        let path = [line(0.0, 0.0, 300.0, 0.0)];
        let a = polygons(&path, 12.0, LineCap::Butt, &mk(7));
        let b = polygons(&path, 12.0, LineCap::Butt, &mk(7));
        let c = polygons(&path, 12.0, LineCap::Butt, &mk(8));
        assert_eq!(a, b, "same seed, same picture");
        assert_ne!(a, c, "another seed scatters differently");
        let reach_px = reach(12.0, &mk(7));
        for p in a.iter().flatten() {
            assert!(
                p.1.abs() <= reach_px + 0.01,
                "{p:?} beyond the reach {reach_px}"
            );
        }
        let sizes: Vec<f32> = a
            .iter()
            .map(|poly| {
                poly.iter().map(|p| p.0).fold(f32::MIN, f32::max)
                    - poly.iter().map(|p| p.0).fold(f32::MAX, f32::min)
            })
            .collect();
        let (lo, hi) = sizes
            .iter()
            .fold((f32::MAX, f32::MIN), |m, s| (m.0.min(*s), m.1.max(*s)));
        assert!(hi > lo * 1.2, "sizes vary: {lo} .. {hi}");
    }

    #[test]
    fn hostile_numbers_and_huge_strokes_stay_small() {
        let path = [line(0.0, 0.0, 1.0e6, 0.0)];
        // A million pixels with a tiny spacing would be a million stamps.
        let b = PathBrush::Stamp {
            shape: StampShape::Circle,
            spacing: 0.0,
            follow: true,
            size_jitter: f32::NAN,
            offset_jitter: -3.0,
            seed: 0,
        };
        let polys = polygons(&path, 1.0, LineCap::Butt, &b);
        assert!(polys.len() <= MAX_STAMPS, "{}", polys.len());
        // Zero, negative or non-finite widths draw nothing; NaN points are skipped.
        for w in [0.0, -5.0, f32::NAN] {
            assert!(polygons(&path, w, LineCap::Butt, &PathBrush::tapered()).is_empty());
        }
        let nan = SubPath {
            nodes: vec![Node::corner(f32::NAN, 0.0), Node::corner(10.0, 0.0)],
            closed: false,
        };
        let _ = polygons(&[nan], 5.0, LineCap::Round, &PathBrush::tapered());
        // A single point makes a dot only with round caps; empty paths make nothing.
        let dot = SubPath {
            nodes: vec![Node::corner(5.0, 5.0)],
            closed: false,
        };
        assert_eq!(
            polygons(
                std::slice::from_ref(&dot),
                6.0,
                LineCap::Round,
                &PathBrush::tapered()
            )
            .len(),
            1
        );
        assert!(polygons(&[dot], 6.0, LineCap::Butt, &PathBrush::tapered()).is_empty());
        assert!(polygons(&[], 6.0, LineCap::Butt, &PathBrush::tapered()).is_empty());
        // Sanitising puts every number back in range.
        let mut t = PathBrush::Tapered {
            start: 9.0,
            end: f32::NAN,
        };
        t.sanitize();
        assert_eq!(
            t,
            PathBrush::Tapered {
                start: 0.5,
                end: 0.3
            }
        );
        let mut s = PathBrush::stamp(StampShape::Heart);
        if let PathBrush::Stamp { spacing, .. } = &mut s {
            *spacing = 1.0e9;
        }
        s.sanitize();
        assert!(matches!(s, PathBrush::Stamp { spacing, .. } if spacing == 20.0));
    }

    #[test]
    fn every_stamp_shape_is_a_usable_outline_that_fits_the_unit_box() {
        for shape in StampShape::ALL {
            let o = shape.outline();
            assert!(o.len() >= 3, "{shape:?}");
            assert!(area(&o).abs() > 0.02, "{shape:?} has area");
            for (x, y) in &o {
                assert!(
                    x.abs() <= 0.56 && y.abs() <= 0.56,
                    "{shape:?} point ({x},{y})"
                );
            }
            assert!(!shape.label().is_empty());
        }
    }
}
