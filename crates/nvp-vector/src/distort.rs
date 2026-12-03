//! Bending shapes through any point function (Free Transform's Distort, Perspective and Warp
//! modes): every node keeps its place in the path, each segment between two nodes is sampled
//! along its length, the samples are moved by the function and the segment is fitted again
//! with as few Bezier curves as the tolerance allows (`flo_curves::bezier::distort_curve`).
//!
//! Smooth nodes stay smooth (their two handles are lined up again after the fit, keeping their
//! lengths); corner nodes stay corners. A straight segment stays straight when the caller says
//! the function keeps lines straight (a projective map does). Should the fitting fail or
//! panic, the segment's control points are moved instead (close, never broken).

use std::panic::{AssertUnwindSafe, catch_unwind};

use flo_curves::Coord2;
use flo_curves::bezier::{BezierCurve, BezierCurveFactory, Curve, distort_curve};
use nvp_core::{MAX_NODES, Node, Paint, SubPath, Transform, VectorData};

/// How a distortion is carried out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistortOpts {
    /// Largest distance (shape units) the fitted curves may stray from the moved samples.
    pub tolerance: f64,
    /// The function maps straight lines to straight lines (perspective): straight segments are
    /// kept straight and only their ends are moved.
    pub straight_lines: bool,
    /// Fit again (exact within `tolerance`). Off = only move nodes and handles (fast, for a
    /// live preview).
    pub refit: bool,
}

impl Default for DistortOpts {
    fn default() -> Self {
        Self {
            tolerance: 0.25,
            straight_lines: false,
            refit: true,
        }
    }
}

type Map<'a> = &'a dyn Fn((f64, f64)) -> (f64, f64);
/// One cubic piece: first control point, second control point, end.
type Piece = ((f32, f32), (f32, f32), (f32, f32));

fn mapped(f: Map, p: (f32, f32)) -> (f32, f32) {
    let (x, y) = f((f64::from(p.0), f64::from(p.1)));
    if x.is_finite() && y.is_finite() {
        (x as f32, y as f32)
    } else {
        p
    }
}

/// The segment from `a` to `b` moved by `f`: the curves (first control point, second control
/// point, end) that replace it.
fn segment(f: Map, a: &Node, b: &Node, opts: DistortOpts) -> Vec<Piece> {
    let straight = a.h_out.is_none() && b.h_in.is_none();
    let end = mapped(f, (b.x, b.y));
    if straight && opts.straight_lines {
        return vec![(mapped(f, (a.x, a.y)), end, end)];
    }
    let third = |t: f32| (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    let c1 = a.h_out.unwrap_or_else(|| third(1.0 / 3.0));
    let c2 = b.h_in.unwrap_or_else(|| third(2.0 / 3.0));
    let direct = vec![(mapped(f, c1), mapped(f, c2), end)];
    if !opts.refit {
        return direct;
    }
    let c = |p: (f32, f32)| Coord2(f64::from(p.0), f64::from(p.1));
    let curve = Curve::from_points(c((a.x, a.y)), (c(c1), c(c2)), c((b.x, b.y)));
    let len = (a.x - c1.0).hypot(a.y - c1.1)
        + (c1.0 - c2.0).hypot(c1.1 - c2.1)
        + (c2.0 - b.x).hypot(c2.1 - b.y);
    if len < 1e-3 {
        return direct;
    }
    let step = f64::from(len / 24.0).clamp(0.25, 8.0);
    let tol = opts.tolerance.max(0.01);
    let fitted = catch_unwind(AssertUnwindSafe(|| {
        distort_curve::<_, _, Curve<Coord2>>(
            &curve,
            |p: Coord2, _t| {
                let (x, y) = f((p.0, p.1));
                Coord2(x, y)
            },
            step,
            tol,
        )
    }));
    let Ok(Some(curves)) = fitted else {
        return direct;
    };
    let finite = |p: &Coord2| p.0.is_finite() && p.1.is_finite();
    if curves.is_empty()
        || curves.iter().any(|k| {
            let (p, q) = k.control_points();
            !finite(&p) || !finite(&q) || !finite(&k.end_point())
        })
    {
        return direct;
    }
    let g = |p: Coord2| (p.0 as f32, p.1 as f32);
    let n = curves.len();
    curves
        .into_iter()
        .enumerate()
        .map(|(i, k)| {
            let (p, q) = k.control_points();
            // The last piece ends exactly on the moved node.
            let e = if i + 1 == n { end } else { g(k.end_point()) };
            (g(p), g(q), e)
        })
        .collect()
}

/// Whether node `n` is smooth: two handles pointing in opposite directions.
fn is_smooth(n: &Node) -> bool {
    let (Some(i), Some(o)) = (n.h_in, n.h_out) else {
        return false;
    };
    let (ix, iy) = (i.0 - n.x, i.1 - n.y);
    let (ox, oy) = (o.0 - n.x, o.1 - n.y);
    let (li, lo) = (ix.hypot(iy), ox.hypot(oy));
    if li < 1e-4 || lo < 1e-4 {
        return false;
    }
    // cos of the angle between in and out: about -1 when they are in a line.
    (ix * ox + iy * oy) / (li * lo) < -0.995
}

/// Lines the two handles of `n` up again (keeping their lengths).
fn smooth(n: &mut Node) {
    let (Some(i), Some(o)) = (n.h_in, n.h_out) else {
        return;
    };
    let (ix, iy) = (i.0 - n.x, i.1 - n.y);
    let (ox, oy) = (o.0 - n.x, o.1 - n.y);
    let (li, lo) = (ix.hypot(iy), ox.hypot(oy));
    if li < 1e-6 || lo < 1e-6 {
        return;
    }
    let (dx, dy) = (ox / lo - ix / li, oy / lo - iy / li);
    let d = dx.hypot(dy);
    if d < 1e-6 {
        return;
    }
    let (dx, dy) = (dx / d, dy / d);
    n.h_out = Some((n.x + dx * lo, n.y + dy * lo));
    n.h_in = Some((n.x - dx * li, n.y - dy * li));
}

fn distort_one(sp: &SubPath, f: Map, opts: DistortOpts) -> SubPath {
    let n = sp.nodes.len();
    if n == 0 {
        return sp.clone();
    }
    let first = sp.nodes[0];
    let mut nodes = vec![Node {
        x: 0.0,
        y: 0.0,
        h_in: None,
        h_out: None,
        hide_edge: false,
    }];
    let p0 = mapped(f, (first.x, first.y));
    nodes[0].x = p0.0;
    nodes[0].y = p0.1;
    // Where each original node landed in `nodes`, and whether it was smooth.
    let mut originals = vec![(0usize, is_smooth(&first))];
    if !sp.closed
        && let Some(h) = first.h_in
    {
        nodes[0].h_in = Some(mapped(f, h));
    }
    let count = if sp.closed { n } else { n - 1 };
    for i in 0..count {
        let (a, b) = (&sp.nodes[i], &sp.nodes[(i + 1) % n]);
        let pieces = segment(f, a, b, opts);
        let straight = a.h_out.is_none() && b.h_in.is_none() && opts.straight_lines;
        for (c1, c2, end) in pieces {
            let last = nodes.len() - 1;
            nodes[last].hide_edge = a.hide_edge;
            if !straight {
                nodes[last].h_out = Some(c1);
            }
            nodes.push(Node {
                x: end.0,
                y: end.1,
                h_in: (!straight).then_some(c2),
                h_out: None,
                hide_edge: false,
            });
        }
        originals.push((nodes.len() - 1, is_smooth(b)));
    }
    if sp.closed && nodes.len() > 1 {
        // The last node is the first one again.
        if let Some(last) = nodes.pop() {
            nodes[0].h_in = last.h_in;
        }
        originals.pop();
    } else if let Some(h) = sp.nodes[n - 1].h_out {
        let last = nodes.len() - 1;
        nodes[last].h_out = Some(mapped(f, h));
    }
    for (k, was_smooth) in originals {
        if was_smooth && let Some(node) = nodes.get_mut(k) {
            smooth(node);
        }
    }
    SubPath {
        nodes,
        closed: sp.closed,
    }
}

/// `paths` moved through `f` (shape space to shape space).
pub fn distort_paths(paths: &[SubPath], f: Map, opts: DistortOpts) -> Vec<SubPath> {
    let out: Vec<SubPath> = paths.iter().map(|p| distort_one(p, f, opts)).collect();
    let nodes: usize = out.iter().map(|p| p.nodes.len()).sum();
    if opts.refit && nodes > MAX_NODES {
        // Too many pieces: move the control points only.
        return distort_paths(
            paths,
            f,
            DistortOpts {
                refit: false,
                ..opts
            },
        );
    }
    out
}

/// The affine map that is closest to `f` around point `c` (`h` = the step of the estimate).
pub fn local_affine(f: Map, c: (f64, f64), h: f64) -> Option<Transform> {
    let h = h.max(1e-3);
    let p = |x: f64, y: f64| f((x, y));
    let (px1, px0) = (p(c.0 + h, c.1), p(c.0 - h, c.1));
    let (py1, py0) = (p(c.0, c.1 + h), p(c.0, c.1 - h));
    let a = (px1.0 - px0.0) / (2.0 * h);
    let b = (px1.1 - px0.1) / (2.0 * h);
    let cc = (py1.0 - py0.0) / (2.0 * h);
    let d = (py1.1 - py0.1) / (2.0 * h);
    let at = f(c);
    let t = Transform {
        a: a as f32,
        b: b as f32,
        c: cc as f32,
        d: d as f32,
        tx: (at.0 - a * c.0 - cc * c.1) as f32,
        ty: (at.1 - b * c.0 - d * c.1) as f32,
    };
    (t.params().iter().all(|v| v.is_finite()) && t.inverse().is_some()).then_some(t)
}

/// A whole shape moved through `f`: the paths are bent; gradients have their points moved;
/// line widths, dashes and patterns follow the best affine fit of `f` around the shape's
/// middle (they cannot bend).
pub fn distort_data(data: &VectorData, f: Map, opts: DistortOpts) -> VectorData {
    let Some(b) = crate::bounds(data) else {
        return data.clone();
    };
    let c = (
        f64::from((b.x0 + b.x1) / 2.0),
        f64::from((b.y0 + b.y1) / 2.0),
    );
    let h = f64::from((b.x1 - b.x0).max(b.y1 - b.y0)) / 20.0;
    let mut out = match local_affine(f, c, h.max(0.5)) {
        Some(t) => data.transformed(t),
        None => data.clone(),
    };
    out.paths = distort_paths(&data.paths, f, opts);
    let fix = |orig: &Paint, now: &mut Paint| match (orig, now) {
        (
            Paint::Linear { from, to, .. },
            Paint::Linear {
                from: f2, to: t2, ..
            },
        ) => {
            *f2 = mapped(f, *from);
            *t2 = mapped(f, *to);
        }
        (Paint::Radial { center, .. }, Paint::Radial { center: c2, .. }) => {
            *c2 = mapped(f, *center);
        }
        _ => {}
    };
    if let (Some(o), Some(n)) = (&data.fill, &mut out.fill) {
        fix(o, n);
    }
    if let (Some(o), Some(n)) = (&data.stroke, &mut out.stroke) {
        fix(&o.paint, &mut n.paint);
    }
    for (o, n) in data.extras.iter().zip(out.extras.iter_mut()) {
        match (&o.kind, &mut n.kind) {
            (nvp_core::ExtraKind::Fill(a), nvp_core::ExtraKind::Fill(b)) => fix(a, b),
            (nvp_core::ExtraKind::Stroke(a), nvp_core::ExtraKind::Stroke(b)) => {
                fix(&a.paint, &mut b.paint)
            }
            _ => {}
        }
    }
    out.origin = data.origin;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Vec<SubPath> {
        vec![crate::rectangle(0.0, 0.0, 100.0, 50.0)]
    }

    #[test]
    fn an_affine_map_moves_nodes_exactly_and_keeps_lines_straight() {
        let f = |p: (f64, f64)| (p.0 * 2.0 + 5.0, p.1 + 0.5 * p.0);
        let out = distort_paths(
            &rect(),
            &f,
            DistortOpts {
                straight_lines: true,
                ..DistortOpts::default()
            },
        );
        assert_eq!(out[0].nodes.len(), 4);
        assert!(
            out[0]
                .nodes
                .iter()
                .all(|n| n.h_in.is_none() && n.h_out.is_none())
        );
        assert_eq!((out[0].nodes[1].x, out[0].nodes[1].y), (205.0, 50.0));
    }

    #[test]
    fn a_bend_turns_straight_sides_into_curves_that_follow_the_function() {
        // Arch the top: y moves up by a parabola of x.
        let f = |p: (f64, f64)| (p.0, p.1 - 20.0 * (1.0 - ((p.0 - 50.0) / 50.0).powi(2)));
        let opts = DistortOpts::default();
        let out = distort_paths(&rect(), &f, opts);
        let data = VectorData {
            paths: out.clone(),
            ..VectorData::default()
        };
        // Every sample of the bent outline is near the function applied to the original.
        let flat = crate::flatten(&data);
        let mut worst = 0.0f32;
        for (_, pts) in &flat {
            for &(x, y) in pts {
                // Point on the top edge? Then it must be on the arch.
                if y < 1.0 && (5.0..95.0).contains(&x) {
                    let want = -20.0 * (1.0 - ((x - 50.0) / 50.0).powi(2));
                    worst = worst.max((y - want).abs());
                }
            }
        }
        assert!(worst < 1.0, "{worst}");
        // The corners are still where the function sends them.
        assert!(out[0].nodes.iter().any(|n| n.x == 0.0 && n.y == 0.0));
        // The middle of the top rose by about 20.
        let b = crate::bounds(&data).unwrap();
        assert!((b.y0 + 20.0).abs() < 0.6, "{b:?}");
    }

    #[test]
    fn smooth_nodes_stay_smooth() {
        let circle = vec![crate::ellipse(0.0, 0.0, 100.0, 100.0)];
        let f = |p: (f64, f64)| (p.0 + 0.002 * p.1 * p.1, p.1 * 1.3);
        let out = distort_paths(&circle, &f, DistortOpts::default());
        let smooth_nodes = out[0].nodes.iter().filter(|n| is_smooth(n)).count();
        // The four original nodes at least (the fit adds smooth joins too).
        assert!(
            smooth_nodes >= 4,
            "{smooth_nodes} of {}",
            out[0].nodes.len()
        );
        assert!(out[0].closed);
    }

    #[test]
    fn a_bad_function_falls_back_instead_of_breaking() {
        let f = |p: (f64, f64)| if p.0 > 50.0 { (f64::NAN, p.1) } else { p };
        let out = distort_paths(&rect(), &f, DistortOpts::default());
        assert_eq!(out.len(), 1);
        assert!(
            out[0]
                .nodes
                .iter()
                .all(|n| n.x.is_finite() && n.y.is_finite())
        );
    }

    #[test]
    fn gradients_and_widths_follow_the_shape() {
        let mut data = VectorData {
            paths: rect(),
            fill: Some(Paint::Linear {
                from: (0.0, 0.0),
                to: (100.0, 0.0),
                stops: Vec::new(),
                spread: Default::default(),
            }),
            ..VectorData::default()
        };
        data.stroke = Some(nvp_core::StrokeStyle::solid([0, 0, 0, 255], 4.0));
        let f = |p: (f64, f64)| (p.0 * 2.0, p.1 * 2.0);
        let out = distort_data(&data, &f, DistortOpts::default());
        let Some(Paint::Linear { to, .. }) = out.fill else {
            panic!("gradient kept");
        };
        assert_eq!(to, (200.0, 0.0));
        assert!((out.stroke.unwrap().width - 8.0).abs() < 1e-3);
    }
}
