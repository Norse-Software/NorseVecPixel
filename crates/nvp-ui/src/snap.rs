//! Snapping: while a tool drags something, the position is pulled onto nearby lines (guides,
//! the grid, the page edges and centre, the edges and centres of other layers) when it comes
//! within a few screen pixels of one. Holding Alt turns snapping off for that drag.
//!
//! The maths here is plain numbers (`Targets`), the part that looks at the document is `Ui`.

use nvp_core::{LayerId, LayerKind, Rect};

use crate::app::Ui;

/// How close, in screen pixels, a position must be to a line to snap to it.
pub const TOLERANCE_PX: f32 = 6.0;

/// Lines the tools can snap to, in canvas pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Targets {
    /// Vertical lines (their x positions).
    pub xs: Vec<f32>,
    /// Horizontal lines (their y positions).
    pub ys: Vec<f32>,
    /// Distance between the fine grid lines, when snapping to the grid.
    pub grid: Option<f32>,
    /// The neighbouring boxes for equal spacing (only while the Move tool drags layers).
    pub spacing: Option<Spacing>,
}

/// The lines a drag snapped to, so they can be shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
    /// Equal gaps a drag snapped to, drawn as measure lines.
    pub gaps: Vec<Measure>,
}

impl Hits {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty() && self.ys.is_empty() && self.gaps.is_empty()
    }
}

/// The line in `lines` nearest to `v`, if it is within `tol`.
fn nearest(v: f32, lines: &[f32], tol: f32) -> Option<f32> {
    lines
        .iter()
        .copied()
        .filter(|l| (l - v).abs() <= tol)
        .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
}

/// The grid line (a multiple of `step`) nearest to `v`, if it is within `tol`.
fn nearest_grid(v: f32, step: f32, tol: f32) -> Option<f32> {
    if !(step.is_finite() && step > 0.0) {
        return None;
    }
    let line = (v / step).round() * step;
    ((line - v).abs() <= tol).then_some(line)
}

impl Targets {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty() && self.ys.is_empty() && self.grid.is_none()
    }

    fn snap_axis(&self, v: f32, lines: &[f32], tol: f32) -> Option<f32> {
        let line = nearest(v, lines, tol);
        let grid = self.grid.and_then(|g| nearest_grid(v, g, tol));
        match (line, grid) {
            // A real line beats the grid unless the grid is clearly closer.
            (Some(l), Some(g)) => Some(if (g - v).abs() + 0.5 < (l - v).abs() {
                g
            } else {
                l
            }),
            (l, g) => l.or(g),
        }
    }

    /// Where x `v` would land, if a vertical line is near.
    pub fn snap_x(&self, v: f32, tol: f32) -> Option<f32> {
        self.snap_axis(v, &self.xs, tol)
    }

    pub fn snap_y(&self, v: f32, tol: f32) -> Option<f32> {
        self.snap_axis(v, &self.ys, tol)
    }

    /// A point pulled onto the nearest lines, each axis on its own, and the lines it used.
    pub fn snap_point(&self, p: (f32, f32), tol: f32) -> ((f32, f32), Hits) {
        let mut hits = Hits::default();
        let x = self.snap_x(p.0, tol).inspect(|&x| hits.xs.push(x));
        let y = self.snap_y(p.1, tol).inspect(|&y| hits.ys.push(y));
        ((x.unwrap_or(p.0), y.unwrap_or(p.1)), hits)
    }

    /// How far a span with edges `lo`, its middle and `hi` must move so that one of the three
    /// lies on a line, and that line. The closest of the three wins.
    fn span_offset(&self, lo: f32, hi: f32, tol: f32, x_axis: bool) -> Option<(f32, f32)> {
        let mut best: Option<(f32, f32)> = None;
        for edge in [lo, (lo + hi) / 2.0, hi] {
            let target = if x_axis {
                self.snap_x(edge, tol)
            } else {
                self.snap_y(edge, tol)
            };
            if let Some(t) = target
                && best.is_none_or(|(o, _)| (t - edge).abs() < o.abs())
            {
                best = Some((t - edge, t));
            }
        }
        best
    }

    /// A box pulled onto the nearest lines: the offset to move it by, and the lines used.
    pub fn snap_box(&self, b: Rect, tol: f32) -> ((f32, f32), Hits) {
        let mut hits = Hits::default();
        let dx = self.span_offset(b.x0, b.x1, tol, true).map(|(o, t)| {
            hits.xs.push(t);
            o
        });
        let dy = self.span_offset(b.y0, b.y1, tol, false).map(|(o, t)| {
            hits.ys.push(t);
            o
        });
        ((dx.unwrap_or(0.0), dy.unwrap_or(0.0)), hits)
    }

    /// Like `snap_box`, but on each axis an equal gap to the neighbours (`spacing`) wins over
    /// a line when it is nearer. The y axis is worked out with the x result applied, so the
    /// neighbours of the final place are measured.
    pub fn snap_box_spaced(&self, b: Rect, tol: f32) -> ((f32, f32), Hits) {
        let ((lx, ly), lines) = self.snap_box(b, tol);
        let Some(sp) = &self.spacing else {
            return ((lx, ly), lines);
        };
        // An equal gap is taken when it is nearer than the line, or lands on the same place
        // (then both are shown). The flag says whether the line is kept.
        let pick = |s: Option<SpacingSnap>, line: Option<f32>| match (s, line) {
            (Some(s), Some(l)) if (s.offset - l).abs() < 1e-3 => (Some(s), true),
            (Some(s), Some(l)) if s.offset.abs() < l.abs() => (Some(s), false),
            (Some(_), Some(_)) => (None, true),
            (s, l) => (s, l.is_some()),
        };
        let line_x = (!lines.xs.is_empty()).then_some(lx);
        let line_y = (!lines.ys.is_empty()).then_some(ly);
        let (sx, keep_x) = pick(sp.snap(shifted(b, 0.0, ly), tol, true), line_x);
        let dx = sx.as_ref().map_or(lx, |s| s.offset);
        let (sy, keep_y) = pick(sp.snap(shifted(b, dx, 0.0), tol, false), line_y);
        let dy = sy.as_ref().map_or(ly, |s| s.offset);
        let end = shifted(b, dx, dy);
        let mut hits = Hits::default();
        if keep_x {
            hits.xs = lines.xs;
        }
        if keep_y {
            hits.ys = lines.ys;
        }
        for s in sx.iter().chain(sy.iter()) {
            hits.gaps.extend(s.measures(end));
        }
        ((dx, dy), hits)
    }
}

fn shifted(b: Rect, dx: f32, dy: f32) -> Rect {
    Rect {
        x0: b.x0 + dx,
        y0: b.y0 + dy,
        x1: b.x1 + dx,
        y1: b.y1 + dy,
    }
}

/// Most neighbouring boxes looked at for equal spacing; beyond this the ones nearest to the
/// dragged box are kept, so a drag over a huge document stays quick.
pub const MAX_SPACING_BOXES: usize = 1500;
/// How many boxes are tried, per box, when looking for its next neighbour along an axis.
const MAX_PAIR_SCAN: usize = 64;
/// Gaps smaller than this (canvas pixels) between two neighbours are not offered as a spacing
/// to repeat: touching boxes are not a row with a gap.
const MIN_GAP: f32 = 0.5;

/// The boxes of the neighbouring objects and the gaps between neighbours that already exist,
/// made once when a drag starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spacing {
    boxes: Vec<Rect>,
    /// Pairs (left, right) of boxes next to each other along x that overlap in y.
    pairs_x: Vec<(usize, usize)>,
    /// Pairs (above, below) along y that overlap in x.
    pairs_y: Vec<(usize, usize)>,
}

/// A measure line: the gap from `from` to `to` along x (or along y when `along_x` is false),
/// drawn at `at` on the other axis. Canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measure {
    pub along_x: bool,
    pub from: f32,
    pub to: f32,
    pub at: f32,
}

impl Measure {
    pub fn length(&self) -> f32 {
        self.to - self.from
    }
}

/// What an equal-spacing snap lined the box up with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SpacingKind {
    /// Halfway between `l` (before) and `r` (after): the same gap on both sides.
    Between { l: Rect, r: Rect },
    /// After `l` with the gap from `a` to `b`.
    After { l: Rect, a: Rect, b: Rect },
    /// Before `r` with the gap from `a` to `b`.
    Before { r: Rect, a: Rect, b: Rect },
}

/// An equal-spacing snap on one axis: how far to move, and what it lines up with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacingSnap {
    pub offset: f32,
    along_x: bool,
    kind: SpacingKind,
}

fn lo(r: &Rect, x: bool) -> f32 {
    if x { r.x0 } else { r.y0 }
}

fn hi(r: &Rect, x: bool) -> f32 {
    if x { r.x1 } else { r.y1 }
}

fn mid(r: &Rect, x: bool) -> f32 {
    (lo(r, x) + hi(r, x)) / 2.0
}

/// Whether two boxes overlap on the axis across `x` (on y for x, on x for y).
fn cross_overlap(a: &Rect, b: &Rect, x: bool) -> bool {
    lo(a, !x) < hi(b, !x) && lo(b, !x) < hi(a, !x)
}

/// A box with finite, sane numbers in the right order.
fn usable(r: &Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1]
        .iter()
        .all(|v| v.is_finite() && v.abs() < 1e7)
        && r.x0 <= r.x1
        && r.y0 <= r.y1
}

impl SpacingSnap {
    /// The measure lines to show with the box at its snapped place `m`.
    pub fn measures(&self, m: Rect) -> Vec<Measure> {
        let x = self.along_x;
        let gap = |p: &Rect, q: &Rect| {
            let (c0, c1) = (lo(p, !x).max(lo(q, !x)), hi(p, !x).min(hi(q, !x)));
            let at = if c0 <= c1 {
                (c0 + c1) / 2.0
            } else {
                (mid(p, !x) + mid(q, !x)) / 2.0
            };
            Measure {
                along_x: x,
                from: hi(p, x),
                to: lo(q, x),
                at,
            }
        };
        match self.kind {
            SpacingKind::Between { l, r } => vec![gap(&l, &m), gap(&m, &r)],
            SpacingKind::After { l, a, b } => vec![gap(&a, &b), gap(&l, &m)],
            SpacingKind::Before { r, a, b } => vec![gap(&m, &r), gap(&a, &b)],
        }
    }
}

impl Spacing {
    /// The neighbours `boxes` (unusable ones, with numbers that are not finite or huge, are
    /// dropped). More than `MAX_SPACING_BOXES`: the ones nearest to `near` are kept.
    pub fn new(boxes: impl IntoIterator<Item = Rect>, near: Rect) -> Self {
        let mut boxes: Vec<Rect> = boxes.into_iter().filter(usable).collect();
        if boxes.len() > MAX_SPACING_BOXES {
            let (cx, cy) = near.center();
            let d = |r: &Rect| {
                let (x, y) = r.center();
                let d = (x - cx).abs() + (y - cy).abs();
                if d.is_finite() { d } else { f32::MAX }
            };
            boxes.select_nth_unstable_by(MAX_SPACING_BOXES, |a, b| d(a).total_cmp(&d(b)));
            boxes.truncate(MAX_SPACING_BOXES);
        }
        let pairs_x = Self::pairs(&boxes, true);
        let pairs_y = Self::pairs(&boxes, false);
        Spacing {
            boxes,
            pairs_x,
            pairs_y,
        }
    }

    /// How many boxes are looked at.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    /// For each box, its nearest neighbour after it along the axis that overlaps it on the
    /// other axis. At most `MAX_PAIR_SCAN` boxes are tried for each.
    fn pairs(boxes: &[Rect], x: bool) -> Vec<(usize, usize)> {
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        order.sort_by(|&a, &b| lo(&boxes[a], x).total_cmp(&lo(&boxes[b], x)));
        let starts: Vec<f32> = order.iter().map(|&i| lo(&boxes[i], x)).collect();
        let mut out = Vec::new();
        for (i, a) in boxes.iter().enumerate() {
            let first = starts.partition_point(|&s| s < hi(a, x) + MIN_GAP);
            if let Some(&j) = order[first..]
                .iter()
                .take(MAX_PAIR_SCAN)
                .find(|&&j| cross_overlap(a, &boxes[j], x))
            {
                out.push((i, j));
            }
        }
        out
    }

    /// The equal-spacing snap of box `m` on one axis (`x`, else y) within `tol`, if any. Only
    /// neighbours that overlap `m` on the other axis count.
    pub fn snap(&self, m: Rect, tol: f32, x: bool) -> Option<SpacingSnap> {
        if !(tol.is_finite() && tol >= 0.0) || !usable(&m) {
            return None;
        }
        let w = hi(&m, x) - lo(&m, x);
        let (m_lo, m_mid) = (lo(&m, x), mid(&m, x));
        let mut before: Option<&Rect> = None;
        let mut after: Option<&Rect> = None;
        for b in self.boxes.iter().filter(|b| cross_overlap(b, &m, x)) {
            if hi(b, x) <= m_lo + tol && mid(b, x) < m_mid {
                if before.is_none_or(|p| hi(b, x) > hi(p, x)) {
                    before = Some(b);
                }
            } else if lo(b, x) >= hi(&m, x) - tol
                && mid(b, x) > m_mid
                && after.is_none_or(|p| lo(b, x) < lo(p, x))
            {
                after = Some(b);
            }
        }
        let mut best: Option<(f32, SpacingKind)> = None;
        let mut offer = |target: f32, kind: SpacingKind| {
            let off = target - m_lo;
            if off.is_finite() && off.abs() <= tol && best.is_none_or(|(o, _)| off.abs() < o.abs())
            {
                best = Some((off, kind));
            }
        };
        if let (Some(l), Some(r)) = (before, after)
            && lo(r, x) - hi(l, x) >= w
        {
            offer(
                (hi(l, x) + lo(r, x) - w) / 2.0,
                SpacingKind::Between { l: *l, r: *r },
            );
        }
        let pairs = if x { &self.pairs_x } else { &self.pairs_y };
        for &(ia, ib) in pairs {
            let (a, b) = (&self.boxes[ia], &self.boxes[ib]);
            if !(cross_overlap(a, &m, x) && cross_overlap(b, &m, x)) {
                continue;
            }
            let g = lo(b, x) - hi(a, x);
            // A row before the box, ending at (or before) its neighbour before it.
            if let Some(l) = before
                && hi(b, x) <= hi(l, x)
            {
                offer(
                    hi(l, x) + g,
                    SpacingKind::After {
                        l: *l,
                        a: *a,
                        b: *b,
                    },
                );
            }
            // A row after the box, starting at (or after) its neighbour after it.
            if let Some(r) = after
                && lo(a, x) >= lo(r, x)
            {
                offer(
                    lo(r, x) - g - w,
                    SpacingKind::Before {
                        r: *r,
                        a: *a,
                        b: *b,
                    },
                );
            }
        }
        best.map(|(offset, kind)| SpacingSnap {
            offset,
            along_x: x,
            kind,
        })
    }
}

impl Ui {
    /// The layers in `ids` and everything below them in the layer tree.
    fn with_descendants(&self, ids: &[LayerId]) -> Vec<LayerId> {
        let mut out = Vec::new();
        let mut stack: Vec<LayerId> = ids.to_vec();
        while let Some(id) = stack.pop() {
            if out.contains(&id) {
                continue;
            }
            out.push(id);
            if let Some(l) = self.doc.layer(id) {
                stack.extend(l.children.iter().copied());
            }
        }
        out
    }

    /// The canvas boxes of the visible layers that can be snapped to, without the layers in
    /// `exclude` and what is inside them (groups, adjustment and filter layers have no box of
    /// their own here).
    fn snap_layer_boxes(&self, exclude: &[LayerId]) -> Vec<Rect> {
        let skip = self.with_descendants(exclude);
        self.doc
            .walk()
            .into_iter()
            .filter(|id| !skip.contains(id))
            .filter(|&id| {
                self.doc.layer(id).is_some_and(|l| {
                    l.visible
                        && !matches!(
                            l.kind,
                            LayerKind::Group | LayerKind::Adjustment | LayerKind::LiveFilter
                        )
                })
            })
            .filter_map(|id| self.canvas_bounds(id))
            .collect()
    }

    /// The neighbours for equal spacing while `moving` (the box of the layers in `exclude`) is
    /// dragged, or None when that kind of snapping is off. With artboards only the objects
    /// on the artboard under the middle of the box count (or, off every artboard, the objects
    /// off every artboard).
    pub fn build_spacing(&self, exclude: &[LayerId], moving: Rect) -> Option<Spacing> {
        let snap = &self.settings.aids.snap;
        if !(snap.on && snap.to_spacing) {
            return None;
        }
        let boxes = self.snap_layer_boxes(exclude);
        let boxes: Vec<Rect> = if self.has_artboards() {
            let pages: Vec<Rect> = self.pages().iter().map(|a| a.rect()).collect();
            let board = |r: &Rect| {
                let (x, y) = r.center();
                pages
                    .iter()
                    .position(|p| x >= p.x0 && x <= p.x1 && y >= p.y0 && y <= p.y1)
            };
            let home = board(&moving);
            boxes.into_iter().filter(|b| board(b) == home).collect()
        } else {
            boxes
        };
        Some(Spacing::new(boxes, moving))
    }

    /// The lines to snap to right now, without the layers in `exclude` (and what is inside
    /// them): what is being dragged must not snap to itself.
    pub fn build_snap_targets(&self, exclude: &[LayerId]) -> Targets {
        let aids = &self.settings.aids;
        let snap = &aids.snap;
        let mut t = Targets::default();
        if !snap.on {
            return t;
        }
        if snap.to_guides && aids.guides {
            for g in self.doc.guides() {
                if g.horizontal {
                    t.ys.push(g.pos);
                } else {
                    t.xs.push(g.pos);
                }
            }
        }
        if snap.to_canvas {
            // The edges and middle of every page: the artboards, or the whole canvas.
            for (i, a) in self.pages().iter().enumerate() {
                if self.snap_skip_artboard == Some(i) && self.has_artboards() {
                    continue;
                }
                let r = a.rect();
                t.xs.extend([r.x0, (r.x0 + r.x1) / 2.0, r.x1]);
                t.ys.extend([r.y0, (r.y0 + r.y1) / 2.0, r.y1]);
                // The margins of a page.
                if a.margins != [0; 4] {
                    let m = a.live_area_for(self.doc.is_left_page(i));
                    t.xs.extend([m.x0, m.x1]);
                    t.ys.extend([m.y0, m.y1]);
                }
            }
        }
        if snap.to_layers {
            for b in self.snap_layer_boxes(exclude) {
                t.xs.extend([b.x0, (b.x0 + b.x1) / 2.0, b.x1]);
                t.ys.extend([b.y0, (b.y0 + b.y1) / 2.0, b.y1]);
            }
        }
        if snap.to_grid && aids.grid {
            t.grid = Some(aids.grid_size as f32 / aids.grid_subdiv.max(1) as f32);
        }
        for v in [&mut t.xs, &mut t.ys] {
            v.sort_by(f32::total_cmp);
            v.dedup();
        }
        t
    }

    /// Like `build_snap_targets`, but kept until the document changes (for tools that ask on
    /// every pointer movement).
    pub fn snap_targets(&mut self, exclude: &[LayerId]) -> Targets {
        let revision = self.doc.revision();
        if let Some((r, ex, t)) = &self.snap_cache
            && *r == revision
            && ex == exclude
        {
            return t.clone();
        }
        let t = self.build_snap_targets(exclude);
        self.snap_cache = Some((revision, exclude.to_vec(), t.clone()));
        t
    }

    /// A canvas point pulled onto the nearest snap lines. `zoom` turns the screen tolerance
    /// into canvas pixels; `off` (Alt held) skips snapping. The lines used are remembered in
    /// `snap_hits` so they get drawn.
    pub fn snap_point(
        &mut self,
        p: (f32, f32),
        exclude: &[LayerId],
        zoom: f32,
        off: bool,
    ) -> (f32, f32) {
        if off || !self.settings.aids.snap.on {
            return p;
        }
        let targets = self.snap_targets(exclude);
        let (mut p, hits) = targets.snap_point(p, TOLERANCE_PX / zoom.max(1e-3));
        // A point that did not land on a line goes to the nearest whole pixel (per axis).
        if self.settings.aids.snap.pixels {
            let r = crate::viewaids::round_point(p);
            if hits.xs.is_empty() {
                p.0 = r.0;
            }
            if hits.ys.is_empty() {
                p.1 = r.1;
            }
        }
        self.snap_hits.xs.extend(hits.xs);
        self.snap_hits.ys.extend(hits.ys);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Targets {
        Targets {
            xs: vec![0.0, 100.0, 250.0],
            ys: vec![0.0, 80.0],
            grid: None,
            spacing: None,
        }
    }

    #[test]
    fn a_point_snaps_to_the_nearest_line_within_the_tolerance_on_each_axis() {
        let ((x, y), hits) = t().snap_point((103.0, 200.0), 6.0);
        assert_eq!((x, y), (100.0, 200.0), "x snapped, y too far from any line");
        assert_eq!(hits.xs, vec![100.0]);
        assert!(hits.ys.is_empty());
        let ((x, y), hits) = t().snap_point((97.0, 84.0), 6.0);
        assert_eq!((x, y), (100.0, 80.0));
        assert_eq!((hits.xs.len(), hits.ys.len()), (1, 1));
        // Just outside the tolerance: unchanged.
        let ((x, _), hits) = t().snap_point((107.0, 40.0), 6.0);
        assert_eq!(x, 107.0);
        assert!(hits.is_empty());
        // Of two lines in reach, the nearer one.
        let two = Targets {
            xs: vec![100.0, 105.0],
            ..Targets::default()
        };
        assert_eq!(two.snap_x(103.5, 6.0), Some(105.0));
        assert_eq!(two.snap_x(101.0, 6.0), Some(100.0));
    }

    #[test]
    fn the_grid_snaps_to_multiples_and_a_real_line_wins_unless_the_grid_is_clearly_nearer() {
        let g = Targets {
            xs: vec![103.0],
            grid: Some(16.0),
            ..Targets::default()
        };
        assert_eq!(g.snap_x(33.0, 4.0), Some(32.0), "the grid alone");
        assert_eq!(
            g.snap_x(40.0, 4.0),
            None,
            "8 away from the nearest multiple"
        );
        // Near both: the line at 103 against the multiple 96 or 112.
        assert_eq!(g.snap_x(104.0, 6.0), Some(103.0));
        // The multiple 112 is much nearer than the line 103 to 111.5.
        assert_eq!(g.snap_x(111.5, 10.0), Some(112.0));
        // A bad grid step does nothing (and cannot divide by zero).
        let bad = Targets {
            grid: Some(0.0),
            ..Targets::default()
        };
        assert_eq!(bad.snap_x(5.0, 6.0), None);
        let nan = Targets {
            grid: Some(f32::NAN),
            ..Targets::default()
        };
        assert_eq!(nan.snap_y(5.0, 6.0), None);
    }

    #[test]
    fn a_box_snaps_by_its_edge_or_its_middle_whichever_is_closest() {
        let b = |x0, x1, y0, y1| Rect { x0, y0, x1, y1 };
        // Left edge 3 px past the line at 100: moves back by 3.
        let ((dx, dy), hits) = t().snap_box(b(103.0, 150.0, 300.0, 340.0), 6.0);
        assert_eq!((dx, dy), (-3.0, 0.0));
        assert_eq!(hits.xs, vec![100.0]);
        // Right edge near 250.
        let ((dx, _), _) = t().snap_box(b(180.0, 247.0, 300.0, 340.0), 6.0);
        assert_eq!(dx, 3.0);
        // The middle (175) is 2 from nothing, edges far: the middle of 150..350 is 250.
        let ((dx, _), hits) = t().snap_box(b(150.0, 350.0, 300.0, 340.0), 6.0);
        assert_eq!(dx, 0.0);
        assert_eq!(hits.xs, vec![250.0]);
        // Both axes at once, and nothing in reach.
        let ((dx, dy), hits) = t().snap_box(b(102.0, 140.0, 78.0, 120.0), 6.0);
        assert_eq!((dx, dy), (-2.0, 2.0));
        assert_eq!((hits.xs.len(), hits.ys.len()), (1, 1));
        let ((dx, dy), hits) = t().snap_box(b(120.0, 140.0, 120.0, 150.0), 6.0);
        assert_eq!((dx, dy), (0.0, 0.0));
        assert!(hits.is_empty());
    }

    #[test]
    fn nothing_snaps_when_there_are_no_targets() {
        let none = Targets::default();
        assert!(none.is_empty());
        let (p, hits) = none.snap_point((12.3, 45.6), 6.0);
        assert_eq!(p, (12.3, 45.6));
        assert!(hits.is_empty());
    }

    fn r(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    #[test]
    fn a_box_between_two_neighbours_snaps_to_the_same_gap_on_both_sides() {
        let sp = Spacing::new(
            [r(0.0, 0.0, 100.0, 50.0), r(300.0, 0.0, 400.0, 50.0)],
            r(0.0, 0.0, 1.0, 1.0),
        );
        // 60 wide: equal gaps of 70 put it at 170. It is at 166.
        let s = sp
            .snap(r(166.0, 10.0, 226.0, 40.0), 6.0, true)
            .expect("snaps");
        assert_eq!(s.offset, 4.0);
        let m = s.measures(r(170.0, 10.0, 230.0, 40.0));
        assert_eq!(m.len(), 2);
        assert!(m.iter().all(|g| g.length() == 70.0 && g.along_x));
        assert_eq!(
            (m[0].from, m[0].to, m[1].from, m[1].to),
            (100.0, 170.0, 230.0, 300.0)
        );
        assert_eq!(m[0].at, 25.0, "drawn in the middle of the shared height");
        // Too far away, or the tolerance is zero.
        assert!(sp.snap(r(150.0, 10.0, 210.0, 40.0), 6.0, true).is_none());
        assert!(sp.snap(r(169.0, 10.0, 229.0, 40.0), 0.0, true).is_none());
        // A neighbour that does not overlap on the other axis does not count.
        let off = Spacing::new(
            [r(0.0, 0.0, 100.0, 50.0), r(300.0, 100.0, 400.0, 150.0)],
            r(0.0, 0.0, 1.0, 1.0),
        );
        assert!(off.snap(r(166.0, 10.0, 226.0, 40.0), 6.0, true).is_none());
        // Vertically the same way.
        let v = Spacing::new(
            [r(0.0, 0.0, 50.0, 100.0), r(0.0, 300.0, 50.0, 400.0)],
            r(0.0, 0.0, 1.0, 1.0),
        );
        let s = v
            .snap(r(10.0, 172.0, 40.0, 232.0), 6.0, false)
            .expect("snaps");
        assert_eq!(s.offset, -2.0);
        assert!(
            s.measures(r(10.0, 170.0, 40.0, 230.0))
                .iter()
                .all(|g| !g.along_x)
        );
        // No room for the box between them: nothing.
        let tight = Spacing::new(
            [r(0.0, 0.0, 100.0, 50.0), r(130.0, 0.0, 200.0, 50.0)],
            r(0.0, 0.0, 1.0, 1.0),
        );
        assert!(tight.snap(r(95.0, 10.0, 145.0, 40.0), 6.0, true).is_none());
    }

    #[test]
    fn a_box_after_or_before_a_row_repeats_the_gap_of_the_row() {
        // A row: 0..50, 80..130 (gap 30). A box of 50 after it belongs at 160; it is at 163.
        let sp = Spacing::new(
            [r(0.0, 0.0, 50.0, 40.0), r(80.0, 0.0, 130.0, 40.0)],
            r(0.0, 0.0, 1.0, 1.0),
        );
        let s = sp
            .snap(r(163.0, 5.0, 213.0, 35.0), 6.0, true)
            .expect("after the row");
        assert_eq!(s.offset, -3.0);
        let m = s.measures(r(160.0, 5.0, 210.0, 35.0));
        assert_eq!((m[0].from, m[0].to), (50.0, 80.0), "the gap of the row");
        assert_eq!((m[1].from, m[1].to), (130.0, 160.0), "the new gap");
        // Before the row: a box of 40 belongs at 0 - 30 - 40 = -70.
        let s = sp
            .snap(r(-68.0, 5.0, -28.0, 35.0), 6.0, true)
            .expect("before the row");
        assert_eq!(s.offset, -2.0);
        // A row lower down (no overlap in y with the box) is not repeated.
        let low = Spacing::new(
            [
                r(0.0, 200.0, 50.0, 240.0),
                r(80.0, 200.0, 130.0, 240.0),
                r(100.0, 0.0, 130.0, 40.0),
            ],
            r(0.0, 0.0, 1.0, 1.0),
        );
        assert!(low.snap(r(163.0, 5.0, 213.0, 35.0), 6.0, true).is_none());
        // Of an equal gap between neighbours and a repeated gap, the nearer place wins.
        let both = Spacing::new(
            [
                r(0.0, 0.0, 50.0, 40.0),
                r(80.0, 0.0, 130.0, 40.0),
                r(250.0, 0.0, 300.0, 40.0),
            ],
            r(0.0, 0.0, 1.0, 1.0),
        );
        // Between 130 and 250 a 50 wide box is at 165 with equal gaps; the row says 160.
        let s = both
            .snap(r(164.0, 5.0, 214.0, 35.0), 6.0, true)
            .expect("snaps");
        assert_eq!(
            s.offset, 1.0,
            "equal gaps at 165 are nearer than the row's 160"
        );
        let s = both
            .snap(r(161.0, 5.0, 211.0, 35.0), 6.0, true)
            .expect("snaps");
        assert_eq!(s.offset, -1.0, "the row's 160 is nearer");
    }

    #[test]
    fn overlapping_and_hostile_boxes_never_panic_or_give_nonsense() {
        let near = r(0.0, 0.0, 1.0, 1.0);
        // Boxes that overlap each other make no gap to repeat.
        let sp = Spacing::new([r(0.0, 0.0, 100.0, 50.0), r(60.0, 0.0, 160.0, 50.0)], near);
        assert!(sp.pairs_x.is_empty());
        // A box lying over the dragged one is neither before nor after it.
        let over = Spacing::new(
            [r(0.0, 0.0, 1000.0, 1000.0), r(-200.0, 0.0, -100.0, 50.0)],
            near,
        );
        assert!(over.snap(r(10.0, 10.0, 60.0, 40.0), 6.0, true).is_none());
        // Numbers that are not finite or absurdly large are left out.
        let bad = [
            r(f32::NAN, 0.0, 10.0, 10.0),
            r(0.0, 0.0, f32::INFINITY, 10.0),
            r(1e30, 0.0, 2e30, 10.0),
            r(50.0, 0.0, 10.0, 10.0),
            r(0.0, 0.0, 100.0, 50.0),
            r(300.0, 0.0, 400.0, 50.0),
        ];
        let sp = Spacing::new(bad, near);
        assert_eq!(sp.len(), 2);
        let m = r(166.0, 10.0, 226.0, 40.0);
        assert!(sp.snap(m, f32::NAN, true).is_none());
        assert!(sp.snap(m, -1.0, true).is_none());
        assert!(sp.snap(m, f32::INFINITY, true).is_none());
        assert!(sp.snap(r(f32::NAN, 0.0, 1.0, 1.0), 6.0, true).is_none());
        assert!(
            sp.snap(r(0.0, 0.0, f32::INFINITY, 1.0), 6.0, false)
                .is_none()
        );
        assert!(Spacing::new([], near).snap(m, 6.0, true).is_none());
        // Zero-size boxes and a zero-size dragged box.
        let z = Spacing::new(
            [
                r(10.0, 10.0, 10.0, 10.0),
                r(0.0, 0.0, 100.0, 50.0),
                r(300.0, 0.0, 400.0, 50.0),
            ],
            near,
        );
        let _ = z.snap(r(200.0, 20.0, 200.0, 20.0), 6.0, true);
        let _ = z.snap(r(200.0, 20.0, 200.0, 20.0), 6.0, false);
    }

    #[test]
    fn many_neighbours_are_capped_and_stay_quick() {
        let boxes: Vec<Rect> = (0..20_000)
            .map(|i| {
                let (x, y) = ((i % 200) as f32 * 30.0, (i / 200) as f32 * 30.0);
                r(x, y, x + 20.0, y + 20.0)
            })
            .collect();
        let start = std::time::Instant::now();
        // Dragged just right of the grid (its columns end at 5990).
        let sp = Spacing::new(boxes, r(6000.0, 1500.0, 6020.0, 1520.0));
        assert_eq!(sp.len(), MAX_SPACING_BOXES, "the nearest ones are kept");
        assert!(sp.pairs_x.len() <= MAX_SPACING_BOXES && sp.pairs_y.len() <= MAX_SPACING_BOXES);
        for i in 0..2000 {
            let x = 5990.0 + (i % 20) as f32;
            let _ = sp.snap(r(x, 1500.0, x + 20.0, 1520.0), 6.0, i % 2 == 0);
        }
        // The grid's rows have gaps of 10: a box after the last column repeats it at 6000.
        let s = sp
            .snap(r(6002.0, 1500.0, 6022.0, 1520.0), 6.0, true)
            .expect("snaps");
        assert_eq!(s.offset, -2.0);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn spaced_box_snapping_weighs_gaps_against_lines() {
        let mut t = Targets {
            xs: vec![171.0],
            spacing: Some(Spacing::new(
                [r(0.0, 0.0, 100.0, 50.0), r(300.0, 0.0, 400.0, 50.0)],
                r(0.0, 0.0, 1.0, 1.0),
            )),
            ..Targets::default()
        };
        // The equal gap (at 170, 2 away) is nearer than the line at 171 (left edge 168: 3 away).
        let ((dx, dy), hits) = t.snap_box_spaced(r(168.0, 10.0, 228.0, 40.0), 6.0);
        assert_eq!((dx, dy), (2.0, 0.0));
        assert!(hits.xs.is_empty(), "the line lost");
        assert_eq!(hits.gaps.len(), 2);
        // The line is nearer: the line wins, no gaps shown.
        let ((dx, _), hits) = t.snap_box_spaced(r(172.0, 10.0, 232.0, 40.0), 6.0);
        assert_eq!(dx, -1.0);
        assert_eq!(hits.xs, vec![171.0]);
        assert!(hits.gaps.is_empty());
        // Both land on the same place: both are shown.
        t.xs = vec![170.0];
        let ((dx, _), hits) = t.snap_box_spaced(r(168.0, 10.0, 228.0, 40.0), 6.0);
        assert_eq!(dx, 2.0);
        assert_eq!((hits.xs.len(), hits.gaps.len()), (1, 2));
        // Without spacing it is exactly `snap_box`.
        t.spacing = None;
        assert_eq!(
            t.snap_box_spaced(r(168.0, 10.0, 228.0, 40.0), 6.0),
            t.snap_box(r(168.0, 10.0, 228.0, 40.0), 6.0)
        );
    }

    #[test]
    fn spacing_neighbours_follow_the_switch_visibility_exclusion_and_artboards() {
        let mut ui = Ui::new();
        let add = |ui: &mut Ui, name: &str, x0: f32, x1: f32| {
            ui.selected = None;
            ui.add_shape(name, vec![nvp_vector::rectangle(x0, 100.0, x1, 160.0)]);
            ui.selected.expect("shape")
        };
        let a = add(&mut ui, "a", 100.0, 200.0);
        let b = add(&mut ui, "b", 400.0, 500.0);
        let m = add(&mut ui, "m", 266.0, 326.0);
        let moving = ui.canvas_bounds(m).expect("box");
        let sp = ui.build_spacing(&[m], moving).expect("on by default");
        assert_eq!(sp.len(), 2, "the dragged layer is left out");
        let s = sp.snap(moving, 6.0, true).expect("between a and b");
        assert_eq!(s.offset, 4.0);
        // A hidden neighbour does not count.
        ui.exec(nvp_core::SetVisible::new(b, false));
        assert_eq!(ui.build_spacing(&[m], moving).expect("on").len(), 1);
        ui.exec(nvp_core::SetVisible::new(b, true));
        // Off with its own switch and with the master switch.
        ui.settings.aids.snap.to_spacing = false;
        assert!(ui.build_spacing(&[m], moving).is_none());
        ui.settings.aids.snap.to_spacing = true;
        ui.settings.aids.snap.on = false;
        assert!(ui.build_spacing(&[m], moving).is_none());
        ui.settings.aids.snap.on = true;
        // With artboards only the neighbours on the artboard of the dragged box count.
        ui.doc.set_artboards(vec![
            nvp_core::Artboard::new("left", 0, 0, 350, 400),
            nvp_core::Artboard::new("right", 350, 0, 400, 400),
        ]);
        let sp = ui.build_spacing(&[m], moving).expect("on");
        assert_eq!(sp.len(), 1, "b is on the other artboard");
        let _ = a;
    }

    fn ui_with_two_shapes() -> (Ui, LayerId, LayerId) {
        let mut ui = Ui::new();
        ui.add_shape("a", vec![nvp_vector::rectangle(100.0, 100.0, 200.0, 160.0)]);
        let a = ui.selected.expect("a");
        ui.selected = None;
        ui.add_shape("b", vec![nvp_vector::rectangle(300.0, 250.0, 380.0, 330.0)]);
        let b = ui.selected.expect("b");
        (ui, a, b)
    }

    #[test]
    fn targets_come_from_guides_the_page_and_other_visible_layers_only() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.doc.set_guides(vec![
            nvp_core::Guide::vertical(777.0),
            nvp_core::Guide::horizontal(55.0),
        ]);
        let (w, h) = ui.doc.canvas_size();
        let t = ui.build_snap_targets(&[b]);
        for x in [777.0, 0.0, w as f32 / 2.0, w as f32, 100.0, 150.0, 200.0] {
            assert!(t.xs.contains(&x), "x {x} missing from {:?}", t.xs);
        }
        for y in [55.0, 0.0, h as f32 / 2.0, 100.0, 130.0, 160.0] {
            assert!(t.ys.contains(&y), "y {y} missing from {:?}", t.ys);
        }
        assert!(
            !t.xs.contains(&300.0) && !t.xs.contains(&380.0),
            "the dragged layer is left out"
        );
        assert!(t.grid.is_none(), "the grid is off");

        // A hidden layer is not a target.
        ui.exec(nvp_core::SetVisible::new(a, false));
        let t = ui.build_snap_targets(&[b]);
        assert!(!t.xs.contains(&100.0));
        // The master switch and each kind of target can be turned off.
        ui.settings.aids.snap.to_guides = false;
        ui.settings.aids.snap.to_canvas = false;
        let t = ui.build_snap_targets(&[]);
        assert!(!t.xs.contains(&777.0) && !t.xs.contains(&0.0));
        assert!(t.xs.contains(&300.0), "layers are still targets");
        ui.settings.aids.snap.on = false;
        assert!(ui.build_snap_targets(&[]).is_empty());
        // Hidden guides are not snapped to either; the grid only counts while it is shown.
        ui.settings.aids.snap = crate::settings::SnapSettings::default();
        ui.settings.aids.guides = false;
        assert!(!ui.build_snap_targets(&[]).xs.contains(&777.0));
        ui.settings.aids.grid = true;
        ui.settings.aids.grid_size = 40;
        ui.settings.aids.grid_subdiv = 4;
        assert_eq!(ui.build_snap_targets(&[]).grid, Some(10.0));
        ui.settings.aids.snap.to_grid = false;
        assert_eq!(ui.build_snap_targets(&[]).grid, None);
    }

    #[test]
    fn a_group_excludes_its_children_and_snap_point_uses_the_zoom_for_the_tolerance() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.select_layers(&[a, b], false);
        ui.group_selection();
        let g = ui.selected.expect("group");
        let t = ui.build_snap_targets(&[g]);
        assert!(
            !t.xs.contains(&100.0) && !t.xs.contains(&380.0),
            "children of the group are left out"
        );

        // At zoom 1 the tolerance is 6 canvas pixels, at zoom 4 it is 1.5.
        let p = ui.snap_point((203.0, 500.0), &[], 1.0, false);
        assert_eq!(p.0, 200.0, "the edge of the first shape");
        assert!(ui.snap_hits.xs.contains(&200.0));
        ui.snap_hits = Hits::default();
        let p = ui.snap_point((203.0, 500.0), &[], 4.0, false);
        assert_eq!(p.0, 203.0, "too far when zoomed in");
        // Alt held, or snapping off: untouched.
        let p = ui.snap_point((201.0, 500.0), &[], 1.0, true);
        assert_eq!(p, (201.0, 500.0));
        ui.settings.aids.snap.on = false;
        assert_eq!(
            ui.snap_point((201.0, 500.0), &[], 1.0, false),
            (201.0, 500.0)
        );
    }
}
