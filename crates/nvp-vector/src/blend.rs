//! Blend between two shapes: `steps` shapes in between whose outline and colours move from the
//! first shape to the second.
//!
//! The first path of each shape is used. When both paths have the same number of nodes and the
//! same openness, the nodes (and their handles) are blended one by one, after trying every
//! starting node and both directions of the second path and keeping the pairing with the least
//! total movement: corners and curves stay exact. Otherwise both outlines are resampled to the
//! same number of points at equal distances along them (arc length), paired the same way, blended
//! as points and fitted with curves again. Colours of solid fills and outlines are mixed; other
//! paints (gradients, patterns) switch over halfway.

use nvp_core::{Node, Paint, StrokeStyle, SubPath, VectorData};

use crate::edit::fit_curve;
use crate::geometry::flatten;

type P = (f32, f32);

/// The most shapes a blend may make between the two ends.
pub const MAX_STEPS: usize = 200;
/// The most points an outline is resampled to.
pub const MAX_POINTS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendError {
    /// A shape has no path with two or more nodes.
    NoPath,
    /// One path is open and the other closed.
    OpenAndClosed,
    /// Steps or points are out of range.
    Range,
}

impl std::fmt::Display for BlendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            BlendError::NoPath => "both shapes need a path with at least two nodes",
            BlendError::OpenAndClosed => {
                "blend two closed paths or two open paths, not one of each"
            }
            BlendError::Range => "steps must be 1 to 200 and points 8 to 400",
        })
    }
}

/// Two outlines paired up and ready to blend.
pub enum Pairing {
    Nodes {
        a: Vec<Node>,
        b: Vec<Node>,
        closed: bool,
    },
    Points {
        a: Vec<P>,
        b: Vec<P>,
        closed: bool,
    },
}

fn dist2(p: P, q: P) -> f32 {
    (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)
}

fn reversed(nodes: &[Node]) -> Vec<Node> {
    nodes
        .iter()
        .rev()
        .map(|n| Node {
            x: n.x,
            y: n.y,
            h_in: n.h_out,
            h_out: n.h_in,
            hide_edge: false,
        })
        .collect()
}

/// `n` points at equal distances along the path. A closed path gives `n` points all round (the
/// first is not repeated), an open one `n` points from end to end.
pub fn resample(path: &SubPath, n: usize) -> Vec<P> {
    let one = VectorData {
        paths: vec![path.clone()],
        ..VectorData::default()
    };
    let flat = flatten(&one);
    let Some((_, pts)) = flat.into_iter().next() else {
        return Vec::new();
    };
    if pts.len() < 2 || n == 0 {
        return vec![pts.first().copied().unwrap_or((0.0, 0.0)); n];
    }
    let mut cum = vec![0.0f32];
    for w in pts.windows(2) {
        cum.push(cum[cum.len() - 1] + dist2(w[0], w[1]).sqrt());
    }
    let total = cum[cum.len() - 1];
    if total <= 1.0e-6 {
        return vec![pts[0]; n];
    }
    let mut out = Vec::with_capacity(n);
    let mut seg = 0usize;
    for i in 0..n {
        let s = if path.closed {
            total * i as f32 / n as f32
        } else if n > 1 {
            total * i as f32 / (n - 1) as f32
        } else {
            0.0
        };
        while seg + 2 < cum.len() && cum[seg + 1] < s {
            seg += 1;
        }
        let span = cum[seg + 1] - cum[seg];
        let t = if span > 1.0e-9 {
            ((s - cum[seg]) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        out.push((
            pts[seg].0 + (pts[seg + 1].0 - pts[seg].0) * t,
            pts[seg].1 + (pts[seg + 1].1 - pts[seg].1) * t,
        ));
    }
    out
}

/// The rotation (and direction) of `b` that moves its points the least to reach `a`'s.
fn best_alignment<T>(
    a: &[P],
    b: &[T],
    rev_b: &[T],
    pos: impl Fn(&T) -> P,
    closed: bool,
) -> (bool, usize) {
    let n = a.len();
    let mut best = (f32::MAX, false, 0usize);
    for (flip, list) in [(false, b), (true, rev_b)] {
        let shifts = if closed { n } else { 1 };
        for k in 0..shifts {
            let cost: f32 = (0..n).map(|i| dist2(a[i], pos(&list[(i + k) % n]))).sum();
            if cost < best.0 {
                best = (cost, flip, k);
            }
        }
    }
    (best.1, best.2)
}

/// Pairs the first path of each shape.
pub fn pair(a: &VectorData, b: &VectorData, points: usize) -> Result<Pairing, BlendError> {
    if !(8..=MAX_POINTS).contains(&points) {
        return Err(BlendError::Range);
    }
    let usable = |d: &VectorData| d.paths.iter().find(|p| p.nodes.len() >= 2).cloned();
    let (pa, pb) = (
        usable(a).ok_or(BlendError::NoPath)?,
        usable(b).ok_or(BlendError::NoPath)?,
    );
    if pa.closed != pb.closed {
        return Err(BlendError::OpenAndClosed);
    }
    let closed = pa.closed;
    if pa.nodes.len() == pb.nodes.len() {
        let apos: Vec<P> = pa.nodes.iter().map(|n| (n.x, n.y)).collect();
        let rev = reversed(&pb.nodes);
        let (flip, k) = best_alignment(&apos, &pb.nodes, &rev, |n| (n.x, n.y), closed);
        let list = if flip { &rev } else { &pb.nodes };
        let n = list.len();
        let bn: Vec<Node> = (0..n).map(|i| list[(i + k) % n]).collect();
        return Ok(Pairing::Nodes {
            a: pa.nodes,
            b: bn,
            closed,
        });
    }
    let ra = resample(&pa, points);
    let rb = resample(&pb, points);
    if ra.len() != points || rb.len() != points {
        return Err(BlendError::NoPath);
    }
    let rev: Vec<P> = rb.iter().rev().copied().collect();
    let (flip, k) = best_alignment(&ra, &rb, &rev, |p| *p, closed);
    let list = if flip { &rev } else { &rb };
    let bp: Vec<P> = (0..points).map(|i| list[(i + k) % points]).collect();
    Ok(Pairing::Points {
        a: ra,
        b: bp,
        closed,
    })
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_handle(a: Option<P>, b: Option<P>, na: P, nb: P, t: f32, at: P) -> Option<P> {
    // A node without a handle blends as if the handle lay on the node.
    if a.is_none() && b.is_none() {
        return None;
    }
    let (ha, hb) = (a.unwrap_or(na), b.unwrap_or(nb));
    let h = (lerp(ha.0, hb.0, t), lerp(ha.1, hb.1, t));
    ((h.0 - at.0).abs() + (h.1 - at.1).abs() > 1.0e-4).then_some(h)
}

impl Pairing {
    /// The path `t` (0 = first shape, 1 = second) of the way.
    pub fn at(&self, t: f32) -> SubPath {
        match self {
            Pairing::Nodes { a, b, closed } => SubPath {
                nodes: a
                    .iter()
                    .zip(b)
                    .map(|(p, q)| {
                        let at = (lerp(p.x, q.x, t), lerp(p.y, q.y, t));
                        let (np, nq) = ((p.x, p.y), (q.x, q.y));
                        Node {
                            x: at.0,
                            y: at.1,
                            h_in: lerp_handle(p.h_in, q.h_in, np, nq, t, at),
                            h_out: lerp_handle(p.h_out, q.h_out, np, nq, t, at),
                            hide_edge: false,
                        }
                    })
                    .collect(),
                closed: *closed,
            },
            Pairing::Points { a, b, closed } => {
                let mut pts: Vec<P> = a
                    .iter()
                    .zip(b)
                    .map(|(p, q)| (lerp(p.0, q.0, t), lerp(p.1, q.1, t)))
                    .collect();
                if *closed && let Some(&first) = pts.first() {
                    pts.push(first);
                }
                let mut nodes = fit_curve(&pts, 0.35);
                if *closed && nodes.len() > 2 {
                    let last = nodes.pop();
                    if let (Some(last), Some(first)) = (last, nodes.first_mut()) {
                        first.h_in = last.h_in;
                    }
                }
                SubPath {
                    nodes,
                    closed: *closed,
                }
            }
        }
    }
}

fn mix_u8(a: u8, b: u8, t: f32) -> u8 {
    lerp(f32::from(a), f32::from(b), t)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// A paint `t` of the way from `a` to `b`: solid colours are mixed, anything else switches over
/// at one half.
pub fn lerp_paint(a: &Option<Paint>, b: &Option<Paint>, t: f32) -> Option<Paint> {
    match (a, b) {
        (Some(Paint::Solid(x)), Some(Paint::Solid(y))) => {
            Some(Paint::Solid(std::array::from_fn(|i| mix_u8(x[i], y[i], t))))
        }
        _ => {
            if t < 0.5 {
                a.clone()
            } else {
                b.clone()
            }
        }
    }
}

fn lerp_stroke(a: &Option<StrokeStyle>, b: &Option<StrokeStyle>, t: f32) -> Option<StrokeStyle> {
    match (a, b) {
        (Some(x), Some(y)) => {
            let mut s = if t < 0.5 { x.clone() } else { y.clone() };
            s.width = lerp(x.width, y.width, t);
            if let Some(p) = lerp_paint(&Some(x.paint.clone()), &Some(y.paint.clone()), t) {
                s.paint = p;
            }
            Some(s)
        }
        _ => {
            if t < 0.5 {
                a.clone()
            } else {
                b.clone()
            }
        }
    }
}

/// The `steps` shapes between `a` and `b` (not including them), in order from `a` to `b`. Their
/// look is mixed from the two; the fill rule comes from `a`.
pub fn blend_shapes(
    a: &VectorData,
    b: &VectorData,
    steps: usize,
    points: usize,
) -> Result<Vec<VectorData>, BlendError> {
    if !(1..=MAX_STEPS).contains(&steps) {
        return Err(BlendError::Range);
    }
    let pairing = pair(a, b, points)?;
    let mut out = Vec::with_capacity(steps);
    for i in 1..=steps {
        let t = i as f32 / (steps + 1) as f32;
        let mut d = a.clone();
        d.paths = vec![pairing.at(t)];
        d.fill = lerp_paint(&a.fill, &b.fill, t);
        d.stroke = lerp_stroke(&a.stroke, &b.stroke, t);
        d.extras = Vec::new();
        d.global_fill = None;
        d.global_stroke = None;
        d.sanitize();
        out.push(d);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bounds, ellipse, rectangle, star};

    fn shape(p: SubPath, c: [u8; 4]) -> VectorData {
        VectorData {
            paths: vec![p],
            fill: Some(Paint::Solid(c)),
            ..VectorData::default()
        }
    }

    #[test]
    fn same_node_counts_blend_node_by_node_and_keep_corners() {
        let a = shape(rectangle(0.0, 0.0, 100.0, 100.0), [255, 0, 0, 255]);
        let b = shape(rectangle(200.0, 0.0, 300.0, 100.0), [0, 0, 255, 255]);
        let mid = blend_shapes(&a, &b, 3, 64).expect("blend");
        assert_eq!(mid.len(), 3);
        let bx = bounds(&mid[1]).expect("bounds");
        assert!((bx.x0 - 100.0).abs() < 1e-3 && (bx.x1 - 200.0).abs() < 1e-3);
        assert_eq!(mid[1].paths[0].nodes.len(), 4, "corners kept");
        assert_eq!(mid[1].fill, Some(Paint::Solid([128, 0, 128, 255])));
        // A rotated start node and a reversed direction pair up by nearness.
        let mut r = rectangle(200.0, 0.0, 300.0, 100.0);
        r.nodes.rotate_left(2);
        r.nodes.reverse();
        let b2 = shape(r, [0, 0, 255, 255]);
        let mid = blend_shapes(&a, &b2, 1, 64).expect("blend");
        let bx = bounds(&mid[0]).expect("bounds");
        assert!((bx.x0 - 100.0).abs() < 1e-3 && (bx.x1 - 200.0).abs() < 1e-3);
        assert!((bx.y1 - bx.y0 - 100.0).abs() < 1e-3, "not twisted: {bx:?}");
    }

    #[test]
    fn different_node_counts_are_resampled_and_the_ends_match() {
        let a = shape(ellipse(50.0, 50.0, 40.0, 40.0), [0, 0, 0, 255]);
        let b = shape(star(250.0, 50.0, 50.0, 20.0, 5, 0.0), [255, 255, 255, 255]);
        let mid = blend_shapes(&a, &b, 4, 96).expect("blend");
        assert_eq!(mid.len(), 4);
        let mut prev = 50.0;
        for m in &mid {
            let c = bounds(m).expect("bounds");
            let cx = (c.x0 + c.x1) / 2.0;
            assert!(cx > prev, "moves towards the second shape");
            prev = cx;
            assert!(m.paths[0].closed);
        }
        let pairing = pair(&a, &b, 96).expect("pair");
        let width = |p: SubPath| {
            let r = bounds(&shape(p, [0; 4])).expect("bounds");
            r.x1 - r.x0
        };
        assert!(
            (width(pairing.at(0.0)) - 80.0).abs() < 1.0,
            "t=0 is the first"
        );
        assert!(
            (width(pairing.at(1.0)) - 95.1).abs() < 4.0,
            "t=1 is the second"
        );
    }

    #[test]
    fn refuses_open_with_closed_and_bad_numbers() {
        let a = shape(rectangle(0.0, 0.0, 10.0, 10.0), [0; 4]);
        let mut open = a.clone();
        open.paths[0].closed = false;
        assert_eq!(
            blend_shapes(&a, &open, 2, 64).unwrap_err(),
            BlendError::OpenAndClosed
        );
        assert_eq!(blend_shapes(&a, &a, 0, 64).unwrap_err(), BlendError::Range);
        assert_eq!(blend_shapes(&a, &a, 2, 3).unwrap_err(), BlendError::Range);
        let empty = VectorData::default();
        assert_eq!(
            blend_shapes(&a, &empty, 2, 64).unwrap_err(),
            BlendError::NoPath
        );
    }

    #[test]
    fn random_shape_pairs_blend_to_valid_sanitised_shapes() {
        let mut seed = 3u64;
        let mut rnd = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) as f32) / (u32::MAX >> 1) as f32
        };
        for round in 0..120usize {
            let mut mk = |k: usize| match k % 4 {
                0 => rectangle(
                    rnd() * 50.0,
                    rnd() * 50.0,
                    60.0 + rnd() * 90.0,
                    60.0 + rnd() * 90.0,
                ),
                1 => ellipse(
                    80.0 + rnd() * 40.0,
                    80.0 + rnd() * 40.0,
                    5.0 + rnd() * 40.0,
                    5.0 + rnd() * 40.0,
                ),
                2 => star(
                    100.0,
                    100.0,
                    40.0 + rnd() * 30.0,
                    10.0 + rnd() * 20.0,
                    3 + (rnd() * 6.0) as u32,
                    rnd() * 70.0,
                ),
                _ => crate::polygon(
                    100.0,
                    100.0,
                    20.0 + rnd() * 50.0,
                    3 + (rnd() * 7.0) as u32,
                    rnd() * 90.0,
                ),
            };
            let a = shape(mk(round), [10, 20, 30, 255]);
            let b = shape(mk(round / 4 + 1), [200, 100, 50, 128]);
            let steps = 1 + (round % 6);
            let out = blend_shapes(&a, &b, steps, 48).expect("blend");
            assert_eq!(out.len(), steps);
            for d in &out {
                let mut clean = d.clone();
                clean.sanitize();
                assert_eq!(&clean.paths, &d.paths);
                assert!(d.paths[0].nodes.len() >= 2);
                assert!(
                    d.paths[0]
                        .nodes
                        .iter()
                        .all(|n| n.x.is_finite() && n.y.is_finite())
                );
            }
        }
    }
}
