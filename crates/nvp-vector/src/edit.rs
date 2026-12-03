//! Editing operations on paths: smoothing a freehand line into curves, and rounding corners.

use nvp_core::{Node, SubPath};

type P = (f32, f32);

pub(crate) fn add(a: P, b: P) -> P {
    (a.0 + b.0, a.1 + b.1)
}
pub(crate) fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}
pub(crate) fn mul(a: P, k: f32) -> P {
    (a.0 * k, a.1 * k)
}
pub(crate) fn dot(a: P, b: P) -> f32 {
    a.0 * b.0 + a.1 * b.1
}
pub(crate) fn len(a: P) -> f32 {
    dot(a, a).sqrt()
}
pub(crate) fn norm(a: P) -> P {
    let l = len(a);
    if l < 1e-9 {
        (0.0, 0.0)
    } else {
        mul(a, 1.0 / l)
    }
}

// ------------------------------------------------------------------ variable-width lines

/// The outline of a line whose width changes along it: `half[i]` is half the width at
/// `points[i]`. The outline goes down one side, round the end, back up the other side and round
/// the start, and ends where it began, so it can be fitted and filled like any closed shape.
pub fn variable_width_outline(points: &[P], half: &[f32]) -> Vec<P> {
    let n = points.len().min(half.len());
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        // A dot: a circle.
        return (0..=24)
            .map(|k| {
                let a = k as f32 / 24.0 * std::f32::consts::TAU;
                (
                    points[0].0 + half[0] * a.cos(),
                    points[0].1 + half[0] * a.sin(),
                )
            })
            .collect();
    }
    // Tangents from points a little way along, so a jittery hand does not make the sides ragged.
    let reach = 3usize;
    let tangent = |i: usize| {
        let (a, b) = (i.saturating_sub(reach), (i + reach).min(n - 1));
        norm(sub(points[b], points[a]))
    };
    let left = |i: usize| {
        let t = tangent(i);
        let nrm = (-t.1, t.0);
        add(points[i], mul(nrm, half[i]))
    };
    let right = |i: usize| {
        let t = tangent(i);
        let nrm = (t.1, -t.0);
        add(points[i], mul(nrm, half[i]))
    };
    const CAP: usize = 8;
    let cap = |centre: P, from: P, to: P, r: f32, outward: P, out: &mut Vec<P>| {
        // A half circle from `from` to `to` around `centre`, on the side `outward` points to.
        let a0 = (from.1 - centre.1).atan2(from.0 - centre.0);
        let a1 = (to.1 - centre.1).atan2(to.0 - centre.0);
        let mut d = (a1 - a0).rem_euclid(std::f32::consts::TAU);
        let mid = |sweep: f32| {
            let a = a0 + sweep / 2.0;
            a.cos() * outward.0 + a.sin() * outward.1
        };
        if mid(d) < mid(d - std::f32::consts::TAU) {
            d -= std::f32::consts::TAU;
        }
        for k in 1..CAP {
            let a = a0 + d * k as f32 / CAP as f32;
            out.push((centre.0 + r * a.cos(), centre.1 + r * a.sin()));
        }
    };
    let mut out = Vec::with_capacity(2 * n + 2 * CAP);
    for i in 0..n {
        out.push(left(i));
    }
    // End cap: from the left side round the end to the right side.
    cap(
        points[n - 1],
        left(n - 1),
        right(n - 1),
        half[n - 1],
        tangent(n - 1),
        &mut out,
    );
    for i in (0..n).rev() {
        out.push(right(i));
    }
    let back = mul(tangent(0), -1.0);
    cap(points[0], right(0), left(0), half[0], back, &mut out);
    out.push(out[0]);
    out
}

// ----------------------------------------------------------------------- curve fitting

/// Fits cubic Bezier curves through a freehand line (Schneider's algorithm). `tolerance` is the
/// largest distance, in the line's own units, the curves may stray from the points.
pub fn fit_curve(points: &[P], tolerance: f32) -> Vec<Node> {
    // Drop repeated points: they make the tangents meaningless.
    let mut pts: Vec<P> = Vec::with_capacity(points.len());
    for &p in points {
        if pts.last().is_none_or(|&q| len(sub(p, q)) > 1e-3) {
            pts.push(p);
        }
    }
    match pts.len() {
        0 => return Vec::new(),
        1 => return vec![Node::corner(pts[0].0, pts[0].1)],
        2 => return pts.iter().map(|p| Node::corner(p.0, p.1)).collect(),
        _ => {}
    }
    let tol = tolerance.max(0.01);
    let t1 = norm(sub(pts[1], pts[0]));
    let t2 = norm(sub(pts[pts.len() - 2], pts[pts.len() - 1]));
    let mut segments: Vec<[P; 4]> = Vec::new();
    fit_cubic(&pts, t1, t2, tol * tol, &mut segments, 0);
    let mut nodes = vec![Node::corner(pts[0].0, pts[0].1)];
    for s in segments {
        if let Some(last) = nodes.last_mut() {
            last.h_out = Some(s[1]);
        }
        nodes.push(Node {
            x: s[3].0,
            y: s[3].1,
            h_in: Some(s[2]),
            h_out: None,
            hide_edge: false,
        });
    }
    nodes
}

/// A freehand line with its small wobbles averaged out: every point becomes the average of the
/// points within `radius` of it along the line (nearer ones count more). The window shrinks
/// towards the ends so the first and last points stay where they are. Curve fitting alone does
/// not remove a wobble smaller than its tolerance: it follows the first two points' direction
/// and splits wherever the wobble makes the error too large.
pub fn smooth_points(points: &[P], radius: f32) -> Vec<P> {
    let n = points.len();
    if n < 3 || !radius.is_finite() || radius <= 0.0 {
        return points.to_vec();
    }
    let mut along = vec![0.0f32; n];
    for i in 1..n {
        along[i] = along[i - 1] + len(sub(points[i], points[i - 1]));
    }
    let total = along[n - 1];
    let (mut lo, mut hi) = (0usize, 0usize);
    (0..n)
        .map(|i| {
            let s = along[i];
            let r = radius.min(s).min(total - s);
            if r <= 1e-6 {
                return points[i];
            }
            while along[lo] < s - r {
                lo += 1;
            }
            while hi + 1 < n && along[hi + 1] <= s + r {
                hi += 1;
            }
            let (mut acc, mut w) = ((0.0, 0.0), 0.0);
            for j in lo..=hi.max(i) {
                let k = 1.0 - (along[j] - s).abs() / (r * 1.0001);
                if k > 0.0 {
                    acc = add(acc, mul(points[j], k));
                    w += k;
                }
            }
            if w > 0.0 {
                mul(acc, 1.0 / w)
            } else {
                points[i]
            }
        })
        .collect()
}

/// A freehand line made smooth: points about `step` apart along curves fitted through `points`
/// averaged over twice `tolerance` (see `smooth_points`), each with the fraction (0..=1) of the
/// way along the original line it stands for (to carry pressure or width over). The first and
/// last points are the line's own ends.
pub fn smooth_polyline(points: &[P], tolerance: f32, step: f32) -> Vec<(P, f32)> {
    // Average over twice the tolerance first (that is what takes the wobble out), then fit
    // closely, so the curves follow the averaged line instead of bending anywhere within the
    // tolerance.
    let nodes = fit_curve(&smooth_points(points, 2.0 * tolerance), 0.5 * tolerance);
    let step = if step.is_finite() && step > 1e-3 {
        step
    } else {
        1.0
    };
    let mut out: Vec<P> = Vec::new();
    for pair in nodes.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let c = [
            (a.x, a.y),
            a.h_out.unwrap_or((a.x, a.y)),
            b.h_in.unwrap_or((b.x, b.y)),
            (b.x, b.y),
        ];
        // The control polygon is never shorter than the curve.
        let reach = len(sub(c[1], c[0])) + len(sub(c[2], c[1])) + len(sub(c[3], c[2]));
        let n = ((reach / step).ceil() as usize).clamp(1, 4096);
        if out.is_empty() {
            out.push(c[0]);
        }
        for k in 1..=n {
            out.push(bezier(&c, k as f32 / n as f32));
        }
    }
    if out.is_empty() {
        return nodes.iter().map(|n| ((n.x, n.y), 0.0)).collect();
    }
    let mut along = vec![0.0f32; out.len()];
    for i in 1..out.len() {
        along[i] = along[i - 1] + len(sub(out[i], out[i - 1]));
    }
    let total = along.last().copied().unwrap_or(0.0).max(1e-6);
    out.into_iter()
        .zip(along)
        .map(|(p, d)| (p, (d / total).clamp(0.0, 1.0)))
        .collect()
}

fn bezier(c: &[P; 4], t: f32) -> P {
    let u = 1.0 - t;
    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        w0 * c[0].0 + w1 * c[1].0 + w2 * c[2].0 + w3 * c[3].0,
        w0 * c[0].1 + w1 * c[1].1 + w2 * c[2].1 + w3 * c[3].1,
    )
}

fn bezier_d1(c: &[P; 4], t: f32) -> P {
    let u = 1.0 - t;
    let q = [sub(c[1], c[0]), sub(c[2], c[1]), sub(c[3], c[2])];
    (
        3.0 * (u * u * q[0].0 + 2.0 * u * t * q[1].0 + t * t * q[2].0),
        3.0 * (u * u * q[0].1 + 2.0 * u * t * q[1].1 + t * t * q[2].1),
    )
}

fn bezier_d2(c: &[P; 4], t: f32) -> P {
    let u = 1.0 - t;
    let q = [
        add(sub(c[2], mul(c[1], 2.0)), c[0]),
        add(sub(c[3], mul(c[2], 2.0)), c[1]),
    ];
    (
        6.0 * (u * q[0].0 + t * q[1].0),
        6.0 * (u * q[0].1 + t * q[1].1),
    )
}

fn chord_parameters(pts: &[P]) -> Vec<f32> {
    let mut u = vec![0.0];
    for i in 1..pts.len() {
        u.push(u[i - 1] + len(sub(pts[i], pts[i - 1])));
    }
    let total = u[u.len() - 1].max(1e-9);
    u.iter().map(|v| v / total).collect()
}

fn generate(pts: &[P], u: &[f32], t1: P, t2: P) -> [P; 4] {
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &p) in pts.iter().enumerate() {
        let t = u[i];
        let s = 1.0 - t;
        let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
        let a1 = mul(t1, b1);
        let a2 = mul(t2, b2);
        c00 += dot(a1, a1);
        c01 += dot(a1, a2);
        c11 += dot(a2, a2);
        let tmp = sub(p, add(mul(first, b0 + b1), mul(last, b2 + b3)));
        x0 += dot(a1, tmp);
        x1 += dot(a2, tmp);
    }
    let det = c00 * c11 - c01 * c01;
    let seg = len(sub(last, first));
    let eps = 1e-6 * seg;
    let (mut alpha1, mut alpha2) = if det.abs() > 1e-12 {
        ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det)
    } else {
        (0.0, 0.0)
    };
    if alpha1 < eps || alpha2 < eps {
        alpha1 = seg / 3.0;
        alpha2 = seg / 3.0;
    }
    [
        first,
        add(first, mul(t1, alpha1)),
        add(last, mul(t2, alpha2)),
        last,
    ]
}

fn reparameterize(c: &[P; 4], pts: &[P], u: &[f32]) -> Vec<f32> {
    pts.iter()
        .zip(u)
        .map(|(&p, &t)| {
            let d = sub(bezier(c, t), p);
            let d1 = bezier_d1(c, t);
            let d2 = bezier_d2(c, t);
            let num = dot(d, d1);
            let den = dot(d1, d1) + dot(d, d2);
            if den.abs() < 1e-12 {
                t
            } else {
                (t - num / den).clamp(0.0, 1.0)
            }
        })
        .collect()
}

fn max_error(c: &[P; 4], pts: &[P], u: &[f32]) -> (f32, usize) {
    let mut worst = (0.0, pts.len() / 2);
    for i in 1..pts.len() - 1 {
        let d = sub(bezier(c, u[i]), pts[i]);
        let e = dot(d, d);
        if e >= worst.0 {
            worst = (e, i);
        }
    }
    worst
}

/// One cubic through `pts` with the given end tangents (unit vectors pointing along the curve
/// at its start and, reversed, at its end), however far it strays: used to re-fit a run of
/// nodes that was removed.
pub(crate) fn fit_one(pts: &[P], t1: P, t2: P) -> [P; 4] {
    if pts.len() < 2 {
        let p = pts.first().copied().unwrap_or((0.0, 0.0));
        return [p, p, p, p];
    }
    let mut u = chord_parameters(pts);
    let mut c = generate(pts, &u, t1, t2);
    for _ in 0..4 {
        u = reparameterize(&c, pts, &u);
        c = generate(pts, &u, t1, t2);
    }
    c
}

fn fit_cubic(pts: &[P], t1: P, t2: P, err2: f32, out: &mut Vec<[P; 4]>, depth: u32) {
    if pts.len() == 2 {
        let d = len(sub(pts[1], pts[0])) / 3.0;
        out.push([
            pts[0],
            add(pts[0], mul(t1, d)),
            add(pts[1], mul(t2, d)),
            pts[1],
        ]);
        return;
    }
    let mut u = chord_parameters(pts);
    let mut c = generate(pts, &u, t1, t2);
    let (mut err, mut split) = max_error(&c, pts, &u);
    if err < err2 {
        out.push(c);
        return;
    }
    if err < err2 * 16.0 {
        for _ in 0..4 {
            u = reparameterize(&c, pts, &u);
            c = generate(pts, &u, t1, t2);
            (err, split) = max_error(&c, pts, &u);
            if err < err2 {
                out.push(c);
                return;
            }
        }
    }
    let split = split.clamp(1, pts.len() - 2);
    if depth > 24 {
        out.push(c);
        return;
    }
    let centre = norm(sub(pts[split - 1], pts[split + 1]));
    fit_cubic(&pts[..=split], t1, centre, err2, out, depth + 1);
    fit_cubic(&pts[split..], mul(centre, -1.0), t2, err2, out, depth + 1);
}

// --------------------------------------------------------------------- corner rounding

/// Rounds the corner at node `index` with a circular arc of `radius`. Both segments next to the
/// node must be straight and it must not be an end of an open path. The arc is kept short enough
/// to leave half of each neighbouring segment for the corners next to it. Returns whether
/// anything changed. The node is replaced by two nodes (so later indices shift by one).
pub fn round_corner(path: &mut SubPath, index: usize, radius: f32) -> bool {
    let n = path.nodes.len();
    if n < 3 || index >= n || radius <= 0.0 {
        return false;
    }
    let (prev_i, next_i) = if path.closed {
        ((index + n - 1) % n, (index + 1) % n)
    } else if index == 0 || index + 1 == n {
        return false;
    } else {
        (index - 1, index + 1)
    };
    let (a, c, b) = (path.nodes[prev_i], path.nodes[index], path.nodes[next_i]);
    if c.h_in.is_some() || c.h_out.is_some() || a.h_out.is_some() || b.h_in.is_some() {
        return false;
    }
    let (to_a, to_b) = (sub((a.x, a.y), (c.x, c.y)), sub((b.x, b.y), (c.x, c.y)));
    let (d1, d2) = (len(to_a), len(to_b));
    if d1 < 1e-3 || d2 < 1e-3 {
        return false;
    }
    let (u, v) = (mul(to_a, 1.0 / d1), mul(to_b, 1.0 / d2));
    let cos = dot(u, v).clamp(-1.0, 1.0);
    let theta = cos.acos(); // angle between the two edges at the corner
    if !(0.02..=std::f32::consts::PI - 0.02).contains(&theta) {
        return false;
    }
    let half_tan = (theta / 2.0).tan();
    let tangent = (radius / half_tan).min(d1 / 2.0).min(d2 / 2.0);
    let r = tangent * half_tan;
    let sweep = std::f32::consts::PI - theta;
    let handle = 4.0 / 3.0 * (sweep / 4.0).tan() * r;
    let p1 = add((c.x, c.y), mul(u, tangent));
    let p2 = add((c.x, c.y), mul(v, tangent));
    let n1 = Node {
        x: p1.0,
        y: p1.1,
        h_in: None,
        h_out: Some(sub(p1, mul(u, handle))),
        // The arc shows no line only when both edges of the corner show none.
        hide_edge: a.hide_edge && c.hide_edge,
    };
    let n2 = Node {
        x: p2.0,
        y: p2.1,
        h_in: Some(sub(p2, mul(v, handle))),
        h_out: None,
        hide_edge: c.hide_edge,
    };
    path.nodes.splice(index..=index, [n1, n2]);
    true
}

/// Rounds every straight corner of the path. Returns how many were rounded.
pub fn round_all_corners(path: &mut SubPath, radius: f32) -> usize {
    let mut done = 0;
    let mut i = 0;
    while i < path.nodes.len() {
        if round_corner(path, i, radius) {
            done += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    done
}

#[cfg(test)]
mod width_tests {
    use super::*;

    #[test]
    fn a_line_of_changing_width_gets_a_closed_outline_that_is_thin_where_the_pen_was_light() {
        let pts: Vec<P> = (0..=20).map(|i| (i as f32 * 5.0, 0.0)).collect();
        let half: Vec<f32> = (0..=20).map(|i| 1.0 + (i as f32 / 20.0) * 9.0).collect();
        let o = variable_width_outline(&pts, &half);
        assert_eq!(o.first(), o.last(), "closed");
        // At x = 0 the outline is about 1 away from the line, at x = 100 about 10 away.
        let near = |x: f32| {
            o.iter()
                .filter(|p| (p.0 - x).abs() < 2.5)
                .map(|p| p.1.abs())
                .fold(0.0f32, f32::max)
        };
        assert!(
            near(10.0) < 3.5 && near(90.0) > 8.0,
            "{} {}",
            near(10.0),
            near(90.0)
        );
        // The end cap bulges beyond the last point.
        assert!(o.iter().any(|p| p.0 > 100.0 + 5.0));
        assert!(variable_width_outline(&[], &[]).is_empty());
        assert!(variable_width_outline(&[(3.0, 3.0)], &[2.0]).len() > 8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dist_to_curve(nodes: &[Node], p: P) -> f32 {
        let mut best = f32::MAX;
        for w in nodes.windows(2) {
            let c = [
                (w[0].x, w[0].y),
                w[0].h_out.unwrap_or((w[0].x, w[0].y)),
                w[1].h_in.unwrap_or((w[1].x, w[1].y)),
                (w[1].x, w[1].y),
            ];
            for i in 0..=200 {
                best = best.min(len(sub(bezier(&c, i as f32 / 200.0), p)));
            }
        }
        best
    }

    #[test]
    fn a_noisy_arc_becomes_few_nodes_within_tolerance() {
        let pts: Vec<P> = (0..=100)
            .map(|i| {
                let a = i as f32 / 100.0 * std::f32::consts::PI;
                (100.0 * a.cos(), 100.0 * a.sin())
            })
            .collect();
        let nodes = fit_curve(&pts, 1.0);
        assert!(nodes.len() <= 6, "{} nodes", nodes.len());
        assert!(nodes.len() >= 2);
        for p in &pts {
            assert!(dist_to_curve(&nodes, *p) < 1.2, "{p:?}");
        }
        assert_eq!((nodes[0].x, nodes[0].y), pts[0]);
    }

    #[test]
    fn a_straight_line_and_tiny_inputs_are_safe() {
        let line: Vec<P> = (0..50).map(|i| (i as f32, 2.0 * i as f32)).collect();
        assert_eq!(fit_curve(&line, 0.5).len(), 2);
        assert!(fit_curve(&[], 1.0).is_empty());
        assert_eq!(fit_curve(&[(1.0, 1.0), (1.0, 1.0)], 1.0).len(), 1);
        assert_eq!(fit_curve(&[(0.0, 0.0), (5.0, 5.0)], 1.0).len(), 2);
        // A sharp turn is kept as a corner within tolerance.
        let v: Vec<P> = (0..20)
            .map(|i| (i as f32, 0.0))
            .chain((1..20).map(|i| (19.0, i as f32)))
            .collect();
        let nodes = fit_curve(&v, 0.5);
        for p in &v {
            assert!(dist_to_curve(&nodes, *p) < 0.8);
        }
    }

    fn square() -> SubPath {
        SubPath {
            nodes: vec![
                Node::corner(0.0, 0.0),
                Node::corner(100.0, 0.0),
                Node::corner(100.0, 100.0),
                Node::corner(0.0, 100.0),
            ],
            closed: true,
        }
    }

    #[test]
    fn rounding_a_square_corner_gives_a_circular_arc() {
        let mut p = square();
        assert!(round_corner(&mut p, 1, 20.0));
        assert_eq!(p.nodes.len(), 5);
        let (n1, n2) = (p.nodes[1], p.nodes[2]);
        assert!((n1.x - 80.0).abs() < 1e-3 && n1.y.abs() < 1e-3);
        assert!((n2.x - 100.0).abs() < 1e-3 && (n2.y - 20.0).abs() < 1e-3);
        // The curve between them stays on the circle of radius 20 around (80, 20).
        let c = [
            (n1.x, n1.y),
            n1.h_out.expect("handle"),
            n2.h_in.expect("handle"),
            (n2.x, n2.y),
        ];
        for i in 0..=20 {
            let q = bezier(&c, i as f32 / 20.0);
            let d = len(sub(q, (80.0, 20.0)));
            assert!((d - 20.0).abs() < 0.2, "{d}");
        }
    }

    #[test]
    fn rounding_is_limited_and_refused_where_it_makes_no_sense() {
        let mut p = square();
        // Huge radius: limited to half of each edge (50), so neighbours still fit.
        assert!(round_corner(&mut p, 1, 1000.0));
        assert!((p.nodes[1].x - 50.0).abs() < 1e-3);
        // An already curved corner, an open path end and a zero radius are left alone.
        assert!(!round_corner(&mut p, 1, 5.0));
        let mut open = square();
        open.closed = false;
        assert!(!round_corner(&mut open, 0, 5.0));
        assert!(!round_corner(&mut open, 3, 5.0));
        assert!(round_corner(&mut open, 1, 5.0));
        assert!(!round_corner(&mut square(), 0, 0.0));
        let mut all = square();
        assert_eq!(round_all_corners(&mut all, 10.0), 4);
        assert_eq!(all.nodes.len(), 8);
    }
}

#[cfg(test)]
mod smooth_tests {
    use super::*;

    #[test]
    fn a_wobbly_line_comes_out_straight_and_keeps_its_ends() {
        // A line along x with a wobble of +-0.8 every few points.
        let pts: Vec<P> = (0..=200)
            .map(|i| {
                let x = i as f32;
                (x, 50.0 + 0.8 * ((i * 7 % 5) as f32 - 2.0) / 2.0)
            })
            .collect();
        let out = smooth_polyline(&pts, 3.0, 1.0);
        assert!(out.len() > 150, "about one point per unit: {}", out.len());
        let (a, b) = (out[0], out[out.len() - 1]);
        assert_eq!(a.0, pts[0]);
        assert!((b.0.0 - 200.0).abs() < 1e-3 && (b.1 - 1.0).abs() < 1e-6);
        assert_eq!(a.1, 0.0);
        assert!(out.windows(2).all(|w| w[1].1 >= w[0].1), "fractions grow");
        let wobble = out
            .iter()
            .map(|(p, _)| (p.1 - 50.0).abs())
            .fold(0.0f32, f32::max);
        assert!(wobble < 0.8, "smoother than the hand: {wobble}");
        let averaged = smooth_points(&pts, 3.0);
        assert_eq!(averaged.len(), pts.len());
        assert_eq!(
            (averaged[0], averaged[200]),
            (pts[0], pts[200]),
            "ends stay"
        );
        let left = averaged[10..190]
            .iter()
            .map(|p| (p.1 - 50.0).abs())
            .fold(0.0f32, f32::max);
        assert!(
            left < 0.3,
            "the average takes most of the wobble out: {left}"
        );
    }

    #[test]
    fn odd_input_gives_odd_but_safe_output() {
        assert!(smooth_polyline(&[], 1.0, 1.0).is_empty());
        assert_eq!(smooth_polyline(&[(1.0, 2.0)], 1.0, 1.0).len(), 1);
        let two = smooth_polyline(&[(0.0, 0.0), (10.0, 0.0)], 1.0, f32::NAN);
        assert_eq!(two.first().map(|p| p.0), Some((0.0, 0.0)));
        assert_eq!(two.last().map(|p| p.0), Some((10.0, 0.0)));
    }
}
