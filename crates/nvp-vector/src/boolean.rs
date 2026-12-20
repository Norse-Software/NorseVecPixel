//! Boolean operations on shapes (union, subtract, intersect, exclude) that keep curves as curves,
//! done by `flo_curves`.
//!
//! The library treats every input as even-odd and expects a shape not to overlap itself, so each
//! shape is first cleaned up according to its own fill rule. Straight segments are handed over
//! with control points at one third and two thirds of the line: degenerate control points on the
//! end points make it return nothing.

use std::panic::{AssertUnwindSafe, catch_unwind};

use flo_curves::Coord2;
use flo_curves::bezier::path::{
    SimpleBezierPath, path_add, path_intersect, path_remove_interior_points,
    path_remove_overlapped_points, path_sub,
};
use nvp_core::{FillRule, Node, SubPath, VectorData};

const ACCURACY: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolOp {
    /// Everything in `a` or `b`.
    Union,
    /// What is in `a` but not in `b`.
    Subtract,
    /// What is in both.
    Intersect,
    /// What is in exactly one of them.
    Exclude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolError {
    /// One of the shapes has no area to work with.
    NothingToCombine,
    /// The operation left nothing (for example two shapes that do not touch, intersected).
    EmptyResult,
    /// The library failed on this input.
    Failed,
}

impl std::fmt::Display for BoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            BoolError::NothingToCombine => "one of the shapes has no area",
            BoolError::EmptyResult => "nothing is left after the operation",
            BoolError::Failed => "the shapes could not be combined",
        })
    }
}

fn to_flo(sp: &SubPath) -> Option<SimpleBezierPath> {
    let n = sp.nodes.len();
    if n < 3
        && !sp
            .nodes
            .iter()
            .any(|p| p.h_in.is_some() || p.h_out.is_some())
    {
        return None; // a line has no area
    }
    if n < 2 {
        return None;
    }
    let c = |x: f32, y: f32| Coord2(f64::from(x), f64::from(y));
    let first = &sp.nodes[0];
    let mut segs = Vec::with_capacity(n);
    // An open path is filled as if a straight line closed it.
    let count = if sp.closed { n } else { n - 1 };
    let mut segment = |a: &Node, b: &Node| {
        let third = |t: f32| (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        let c1 = a.h_out.unwrap_or_else(|| third(1.0 / 3.0));
        let c2 = b.h_in.unwrap_or_else(|| third(2.0 / 3.0));
        segs.push((c(c1.0, c1.1), c(c2.0, c2.1), c(b.x, b.y)));
    };
    for i in 0..count {
        segment(&sp.nodes[i], &sp.nodes[(i + 1) % n]);
    }
    if !sp.closed {
        segment(&sp.nodes[n - 1], first);
    }
    Some((c(first.x, first.y), segs))
}

/// Is `p` on the line from `a` to `b`, between them?
fn on_segment(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-12 {
        return false;
    }
    let t = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2;
    let (px, py) = (a.0 + t * dx, a.1 + t * dy);
    (-1e-6..=1.0 + 1e-6).contains(&t) && (p.0 - px).hypot(p.1 - py) < 1e-3
}

fn from_flo(path: &SimpleBezierPath) -> SubPath {
    let xy = |c: &Coord2| (c.0, c.1);
    let f = |c: &Coord2| (c.0 as f32, c.1 as f32);
    let mut nodes = vec![Node::corner(path.0.0 as f32, path.0.1 as f32)];
    let mut start = xy(&path.0);
    for (c1, c2, end) in &path.1 {
        let straight = on_segment(start, xy(end), xy(c1)) && on_segment(start, xy(end), xy(c2));
        let last = nodes.len() - 1;
        if !straight {
            nodes[last].h_out = Some(f(c1));
        }
        nodes.push(Node {
            x: end.0 as f32,
            y: end.1 as f32,
            h_in: (!straight).then(|| f(c2)),
            h_out: None,
            hide_edge: false,
        });
        start = xy(end);
    }
    // The last node closes onto the first: merge them.
    if nodes.len() > 1 {
        let (a, b) = (nodes[0], nodes[nodes.len() - 1]);
        if (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3 {
            nodes[0].h_in = b.h_in;
            nodes.pop();
        }
    }
    SubPath {
        nodes,
        closed: true,
    }
}

/// Which way a closed path runs (positive = clockwise on screen), from its flattened outline.
fn winding_sign(sp: &SubPath) -> f64 {
    let one = VectorData {
        paths: vec![sp.clone()],
        ..VectorData::default()
    };
    let area: f64 = crate::flatten(&one)
        .iter()
        .map(|(_, pts)| {
            (0..pts.len())
                .map(|i| {
                    let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
                    f64::from(p.0) * f64::from(q.1) - f64::from(q.0) * f64::from(p.1)
                })
                .sum::<f64>()
        })
        .sum();
    area
}

/// The shape's outline as clean, non-overlapping closed paths for the library.
///
/// Even-odd shapes only need their overlaps resolved. For non-zero shapes the library's own
/// "remove interior points" fills everything inside the outer edge, which would close holes, so
/// the paths are split by direction instead: the union of the paths that run like the biggest
/// one, minus the union of those that run the other way (the holes). That is exact for ordinary
/// holes; an island inside a hole inside a shape is not restored.
fn prepare(data: &VectorData) -> Vec<SimpleBezierPath> {
    match data.fill_rule {
        FillRule::EvenOdd => {
            let paths: Vec<SimpleBezierPath> = data.paths.iter().filter_map(to_flo).collect();
            path_remove_overlapped_points(&paths, ACCURACY)
        }
        FillRule::NonZero => {
            let closed: Vec<(&SubPath, f64)> = data
                .paths
                .iter()
                .filter(|p| to_flo(p).is_some())
                .map(|p| (p, winding_sign(p)))
                .collect();
            let main = closed
                .iter()
                .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                .map_or(1.0, |c| c.1.signum());
            let group = |same: bool| -> Vec<SimpleBezierPath> {
                let v: Vec<SimpleBezierPath> = closed
                    .iter()
                    .filter(|c| (c.1.signum() == main) == same)
                    .filter_map(|c| to_flo(c.0))
                    .collect();
                path_remove_interior_points(&v, ACCURACY)
            };
            let (outer, holes) = (group(true), group(false));
            if holes.is_empty() || outer.is_empty() {
                outer
            } else {
                path_sub(&outer, &holes, ACCURACY)
            }
        }
    }
}

/// Combines the areas of `a` and `b`. The result is meant to be filled with the even-odd rule
/// (holes are separate paths); only the paths are returned, the look is up to the caller.
pub fn combine(a: &VectorData, b: &VectorData, op: BoolOp) -> Result<Vec<SubPath>, BoolError> {
    // The library has been seen to panic on odd input; a failed operation must not end the program.
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (pa, pb) = (prepare(a), prepare(b));
        if pa.is_empty() || pb.is_empty() {
            return Err(BoolError::NothingToCombine);
        }
        let out: Vec<SimpleBezierPath> = match op {
            BoolOp::Union => path_add(&pa, &pb, ACCURACY),
            BoolOp::Subtract => path_sub(&pa, &pb, ACCURACY),
            BoolOp::Intersect => path_intersect(&pa, &pb, ACCURACY),
            BoolOp::Exclude => {
                let x: Vec<SimpleBezierPath> = path_sub(&pa, &pb, ACCURACY);
                let y: Vec<SimpleBezierPath> = path_sub(&pb, &pa, ACCURACY);
                path_add(&x, &y, ACCURACY)
            }
        };
        Ok(out.iter().map(from_flo).collect::<Vec<_>>())
    }))
    .map_err(|_| BoolError::Failed)??;
    let paths: Vec<SubPath> = result.into_iter().filter(|p| p.nodes.len() >= 2).collect();
    if paths.is_empty() {
        Err(BoolError::EmptyResult)
    } else {
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{contains, distance_to_outline, ellipse, polygon, rectangle, star};

    fn shape(paths: Vec<SubPath>, rule: FillRule) -> VectorData {
        VectorData {
            paths,
            fill: None,
            stroke: None,
            fill_rule: rule,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }
    }

    fn result_shape(paths: Vec<SubPath>) -> VectorData {
        shape(paths, FillRule::EvenOdd)
    }

    /// Every sample point away from the inputs' outlines agrees with the boolean expression.
    fn wrong_points(a: &VectorData, b: &VectorData, op: BoolOp) -> usize {
        let out = result_shape(combine(a, b, op).unwrap_or_default());
        let mut wrong = 0;
        let mut y = 0.5f32;
        while y < 220.0 {
            let mut x = 0.5f32;
            while x < 220.0 {
                let p = (x + 0.37, y + 0.21);
                let near =
                    |d: &VectorData| distance_to_outline(d, p).is_some_and(|(d, ..)| d < 0.6);
                if !(near(a) || near(b)) {
                    let (ia, ib) = (contains(a, p), contains(b, p));
                    let want = match op {
                        BoolOp::Union => ia || ib,
                        BoolOp::Subtract => ia && !ib,
                        BoolOp::Intersect => ia && ib,
                        BoolOp::Exclude => ia != ib,
                    };
                    wrong += usize::from(want != contains(&out, p));
                }
                x += 3.0;
            }
            y += 3.0;
        }
        wrong
    }

    const OPS: [BoolOp; 4] = [
        BoolOp::Union,
        BoolOp::Subtract,
        BoolOp::Intersect,
        BoolOp::Exclude,
    ];

    #[test]
    fn every_pair_of_shape_kinds_gives_the_right_area() {
        let nz = |p| shape(vec![p], FillRule::NonZero);
        let kinds = vec![
            nz(rectangle(60.0, 60.0, 130.0, 120.0)),
            nz(ellipse(100.0, 90.0, 45.0, 30.0)),
            nz(crate::rounded_rectangle(70.0, 50.0, 140.0, 130.0, 12.0)),
            nz(star(95.0, 95.0, 50.0, 22.0, 5, 10.0)),
            nz(polygon(110.0, 100.0, 45.0, 3, 20.0)),
        ];
        for a in &kinds {
            for b in &kinds {
                let mut b = b.clone();
                for n in b.paths.iter_mut().flat_map(|p| p.nodes.iter_mut()) {
                    n.x += 25.0;
                    n.y += 10.0;
                    for h in [&mut n.h_in, &mut n.h_out].into_iter().flatten() {
                        h.0 += 25.0;
                        h.1 += 10.0;
                    }
                }
                for op in OPS {
                    assert_eq!(wrong_points(a, &b, op), 0, "{op:?}");
                }
            }
        }
    }

    #[test]
    fn curves_stay_curves_and_straight_edges_stay_straight() {
        let circle = shape(vec![ellipse(100.0, 100.0, 40.0, 40.0)], FillRule::NonZero);
        let square = shape(
            vec![rectangle(100.0, 60.0, 180.0, 140.0)],
            FillRule::NonZero,
        );
        let union = combine(&circle, &square, BoolOp::Union).expect("union");
        let nodes: Vec<&Node> = union.iter().flat_map(|p| &p.nodes).collect();
        assert!(
            nodes.iter().any(|n| n.h_in.is_some() || n.h_out.is_some()),
            "curves kept"
        );
        assert!(
            nodes.len() < 20,
            "not flattened into many tiny lines: {}",
            nodes.len()
        );
        // Two squares: the result has only corners, no handles.
        let a = shape(vec![rectangle(0.0, 0.0, 100.0, 100.0)], FillRule::NonZero);
        let b = shape(vec![rectangle(50.0, 50.0, 150.0, 150.0)], FillRule::NonZero);
        let u = combine(&a, &b, BoolOp::Union).expect("union");
        assert!(
            u.iter()
                .flat_map(|p| &p.nodes)
                .all(|n| n.h_in.is_none() && n.h_out.is_none())
        );
        assert_eq!(u[0].nodes.len(), 8);
    }

    #[test]
    fn shapes_with_holes_and_overlapping_even_odd_inputs() {
        // A ring (non-zero: outer clockwise, inner counter-clockwise) minus a bar across it.
        let mut hole = ellipse(100.0, 100.0, 30.0, 30.0);
        hole.nodes.reverse();
        for n in &mut hole.nodes {
            std::mem::swap(&mut n.h_in, &mut n.h_out);
        }
        let ring = shape(
            vec![ellipse(100.0, 100.0, 60.0, 60.0), hole],
            FillRule::NonZero,
        );
        let bar = shape(vec![rectangle(20.0, 90.0, 180.0, 110.0)], FillRule::NonZero);
        for op in OPS {
            assert_eq!(wrong_points(&ring, &bar, op), 0, "ring {op:?}");
        }
        // Even-odd input whose two paths overlap: the overlap is a hole.
        let eo = shape(
            vec![
                rectangle(30.0, 30.0, 120.0, 120.0),
                rectangle(70.0, 70.0, 170.0, 170.0),
            ],
            FillRule::EvenOdd,
        );
        let other = shape(vec![ellipse(120.0, 120.0, 40.0, 40.0)], FillRule::NonZero);
        for op in OPS {
            assert_eq!(wrong_points(&eo, &other, op), 0, "even-odd {op:?}");
        }
    }

    #[test]
    fn hard_cases_do_not_fail_or_panic() {
        let a = shape(vec![rectangle(50.0, 50.0, 150.0, 150.0)], FillRule::NonZero);
        // Identical, sharing an edge, contained, touching at a corner, far apart.
        let cases = [
            shape(vec![rectangle(50.0, 50.0, 150.0, 150.0)], FillRule::NonZero),
            shape(
                vec![rectangle(150.0, 50.0, 200.0, 150.0)],
                FillRule::NonZero,
            ),
            shape(vec![rectangle(70.0, 70.0, 130.0, 130.0)], FillRule::NonZero),
            shape(
                vec![rectangle(150.0, 150.0, 200.0, 200.0)],
                FillRule::NonZero,
            ),
            shape(
                vec![rectangle(300.0, 300.0, 350.0, 350.0)],
                FillRule::NonZero,
            ),
            shape(vec![ellipse(150.0, 100.0, 50.0, 50.0)], FillRule::NonZero), // tangent
        ];
        for b in &cases {
            for op in OPS {
                match combine(&a, b, op) {
                    Ok(_) | Err(BoolError::EmptyResult) => {}
                    Err(e) => panic!("{op:?} failed with {e:?}"),
                }
                assert_eq!(wrong_points(&a, b, op), 0, "{op:?}");
            }
        }
        // Nothing to intersect / subtract away.
        let far = &cases[4];
        assert_eq!(
            combine(&a, far, BoolOp::Intersect),
            Err(BoolError::EmptyResult)
        );
        assert_eq!(
            combine(&a, &a, BoolOp::Subtract),
            Err(BoolError::EmptyResult)
        );
        // Shapes without area (a line, no nodes) are refused cleanly.
        let line = shape(vec![crate::line(0.0, 0.0, 100.0, 100.0)], FillRule::NonZero);
        assert_eq!(
            combine(&a, &line, BoolOp::Union),
            Err(BoolError::NothingToCombine)
        );
        assert_eq!(
            combine(&a, &shape(vec![], FillRule::NonZero), BoolOp::Union),
            Err(BoolError::NothingToCombine)
        );
    }

    #[test]
    fn chains_of_operations_stay_correct() {
        let mut acc = shape(vec![rectangle(40.0, 40.0, 100.0, 100.0)], FillRule::NonZero);
        let parts = [
            ellipse(100.0, 100.0, 35.0, 35.0),
            rectangle(90.0, 50.0, 170.0, 80.0),
            ellipse(60.0, 120.0, 25.0, 25.0),
        ];
        for p in parts {
            let b = shape(vec![p], FillRule::NonZero);
            assert_eq!(wrong_points(&acc, &b, BoolOp::Union), 0);
            acc = result_shape(combine(&acc, &b, BoolOp::Union).expect("union"));
        }
        let cut = shape(vec![ellipse(95.0, 85.0, 20.0, 20.0)], FillRule::NonZero);
        assert_eq!(wrong_points(&acc, &cut, BoolOp::Subtract), 0);
    }
}
