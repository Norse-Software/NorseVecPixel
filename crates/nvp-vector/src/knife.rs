//! The Knife and the Scissors: cutting shapes along a straight line, and splitting a path at one
//! point.
//!
//! * `cut_shape` (Knife): a FILLED shape is cut into the pieces on either side of the line. The
//!   area is intersected with the two half planes of the line with `boolean::combine`, so curves
//!   stay curves, and the result is split into islands with their holes. An UNFILLED shape (only
//!   an outline) is cut at the exact places where the line crosses its paths (a Bezier/line
//!   intersection refined by bisection, then de Casteljau splits), and each piece becomes a shape.
//! * `scissor_shape` (Scissors): the path is split at a point of its outline (`distance_to_outline`
//!   gives the segment and the position on it, the Bezier is split by de Casteljau). A closed path
//!   is opened there, an open path becomes two.
//!
//! Everything works on `VectorData` in one coordinate space and returns new shapes with the look
//! of the original; the caller decides how they become layers.

use nvp_core::{FillRule, Node, SubPath, VectorData};

use crate::boolean::{BoolError, BoolOp, combine};
use crate::geometry::{contains, flatten};

type P = (f32, f32);

/// Why nothing was cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutError {
    /// The line does not go across the shape (it must enter and leave it).
    NoCrossing,
    /// The point is at the very end of an open path: there is nothing to split.
    AtEnd,
    /// The shape has no path to cut.
    Empty,
    /// The geometry library failed on this shape.
    Failed,
}

impl std::fmt::Display for CutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CutError::NoCrossing => "the line does not go across the shape",
            CutError::AtEnd => "that is the end of an open path: click further along it",
            CutError::Empty => "the shape has no path",
            CutError::Failed => "the shape could not be cut",
        })
    }
}

const STEPS: usize = 24;
const EPS: f32 = 1.0e-4;

fn lerp(a: P, b: P, t: f32) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn cross(a: P, b: P) -> f32 {
    a.0 * b.1 - a.1 * b.0
}

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}

/// The point at `t` (0..=1) on the segment from node `a` to node `b`.
fn point_at(a: &Node, b: &Node, t: f32) -> P {
    if a.h_out.is_none() && b.h_in.is_none() {
        return lerp((a.x, a.y), (b.x, b.y), t);
    }
    let (p0, p3) = ((a.x, a.y), (b.x, b.y));
    let p1 = a.h_out.unwrap_or(p0);
    let p2 = b.h_in.unwrap_or(p3);
    let u = 1.0 - t;
    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        w0 * p0.0 + w1 * p1.0 + w2 * p2.0 + w3 * p3.0,
        w0 * p0.1 + w1 * p1.1 + w2 * p2.1 + w3 * p3.1,
    )
}

/// The point at `t` (0..=1) on segment `seg` of `path` (the segment from node `seg` to the next).
pub fn point_on(path: &SubPath, seg: usize, t: f32) -> Option<P> {
    let n = path.nodes.len();
    (seg < segment_count(path)).then(|| point_at(&path.nodes[seg], &path.nodes[(seg + 1) % n], t))
}

fn segment_count(path: &SubPath) -> usize {
    let n = path.nodes.len();
    if path.closed { n } else { n.saturating_sub(1) }
}

/// Splits the segment `a`-`b` at `t` by de Casteljau. `a` and `b` get their new handles and the
/// new node in between is returned.
fn split_segment(a: &mut Node, b: &mut Node, t: f32) -> Node {
    // Both halves keep the stroke visibility of the segment.
    let hide_edge = a.hide_edge;
    if a.h_out.is_none() && b.h_in.is_none() {
        let s = lerp((a.x, a.y), (b.x, b.y), t);
        return Node {
            hide_edge,
            ..Node::corner(s.0, s.1)
        };
    }
    let (p0, p3) = ((a.x, a.y), (b.x, b.y));
    let p1 = a.h_out.unwrap_or(p0);
    let p2 = b.h_in.unwrap_or(p3);
    let (q0, q1, q2) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
    let (r0, r1) = (lerp(q0, q1, t), lerp(q1, q2, t));
    let s = lerp(r0, r1, t);
    let handle = |h: P, node: P| ((h.0 - node.0).abs() + (h.1 - node.1).abs() > EPS).then_some(h);
    a.h_out = handle(q0, p0);
    b.h_in = handle(q2, p3);
    Node {
        x: s.0,
        y: s.1,
        h_in: handle(r0, s),
        h_out: handle(r1, s),
        hide_edge,
    }
}

/// Where the segment `a`-`b` of the cutting line crosses `path`: `(segment, t, u)` with `t` the
/// position on the path's segment and `u` the position on the line (0..=1).
pub fn line_crossings(path: &SubPath, a: P, b: P) -> Vec<(usize, f32, f32)> {
    let mut out = Vec::new();
    let d2 = sub(b, a);
    let len2 = d2.0 * d2.0 + d2.1 * d2.1;
    if len2 < 1.0e-12 || path.nodes.len() < 2 {
        return out;
    }
    let n = path.nodes.len();
    for si in 0..segment_count(path) {
        let (na, nb) = (&path.nodes[si], &path.nodes[(si + 1) % n]);
        let steps = if na.h_out.is_none() && nb.h_in.is_none() {
            1
        } else {
            STEPS
        };
        for k in 0..steps {
            let (t0, t1) = (k as f32 / steps as f32, (k + 1) as f32 / steps as f32);
            let (p, q) = (point_at(na, nb, t0), point_at(na, nb, t1));
            let d1 = sub(q, p);
            let denom = cross(d1, d2);
            if denom.abs() < 1.0e-12 {
                continue;
            }
            let ap = sub(a, p);
            let s = cross(ap, d2) / denom;
            let u = cross(ap, d1) / denom;
            if !(0.0..1.0).contains(&s) || !(-1.0e-5..=1.0 + 1.0e-5).contains(&u) {
                continue;
            }
            let mut t = t0 + (t1 - t0) * s;
            if steps > 1 {
                // The chord is only close to the curve: find the exact crossing.
                let side = |t: f32| cross(sub(point_at(na, nb, t), a), d2);
                let (mut lo, mut hi) = (t0, t1);
                let slo = side(lo);
                if slo.abs() < 1.0e-5 {
                    // Exactly on a node (a circle cut through its extreme points, say).
                    t = lo;
                } else {
                    if (slo > 0.0) == (side(hi) > 0.0) && side(hi).abs() > 1.0e-5 {
                        continue;
                    }
                    for _ in 0..30 {
                        let mid = 0.5 * (lo + hi);
                        if (side(mid) > 0.0) == (slo > 0.0) {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    t = 0.5 * (lo + hi);
                }
            }
            let hit = point_at(na, nb, t);
            let u = ((hit.0 - a.0) * d2.0 + (hit.1 - a.1) * d2.1) / len2;
            if (-1.0e-5..=1.0 + 1.0e-5).contains(&u) {
                out.push((si, t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)));
            }
        }
    }
    out.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)));
    out.dedup_by(|x, y| x.0 == y.0 && (x.1 - y.1).abs() < EPS);
    out
}

/// Puts a node on each cut `(segment, t)` (sorted, `t` in 0..1) and returns the new path with
/// the indices of the cut nodes. A cut at `t` = 0 uses the existing node.
fn insert_cuts(path: &SubPath, cuts: &[(usize, f32)]) -> (SubPath, Vec<usize>) {
    let n = path.nodes.len();
    let mut nodes = path.nodes.clone();
    let mut out: Vec<Node> = Vec::with_capacity(n + cuts.len());
    let mut idxs = Vec::new();
    for i in 0..segment_count(path) {
        let j = (i + 1) % n;
        let mut cur = nodes[i];
        let mut end = nodes[j];
        let mut done = 0.0f32;
        for &(_, t) in cuts.iter().filter(|c| c.0 == i) {
            if t < EPS {
                idxs.push(out.len());
                continue;
            }
            let local = ((t - done) / (1.0 - done)).clamp(0.0, 1.0);
            let s = split_segment(&mut cur, &mut end, local);
            out.push(cur);
            idxs.push(out.len());
            cur = s;
            done = t;
        }
        out.push(cur);
        nodes[j].h_in = end.h_in;
    }
    if path.closed {
        if let Some(first) = out.first_mut() {
            first.h_in = nodes[0].h_in;
        }
    } else {
        out.push(nodes[n - 1]);
    }
    (
        SubPath {
            nodes: out,
            closed: path.closed,
        },
        idxs,
    )
}

/// The open pieces a path falls into when it is cut at the nodes `cuts` (indices into `path`).
fn pieces_between(path: &SubPath, cuts: &[usize]) -> Vec<SubPath> {
    let n = path.nodes.len();
    let mut cuts: Vec<usize> = cuts.to_vec();
    cuts.sort_unstable();
    cuts.dedup();
    let piece = |from: usize, to: usize| {
        // Nodes from..=to, going round when the path is closed.
        let mut nodes = Vec::new();
        let mut k = from;
        loop {
            nodes.push(path.nodes[k % n]);
            if k == to {
                break;
            }
            k += 1;
        }
        if let Some(first) = nodes.first_mut() {
            first.h_in = None;
        }
        if let Some(last) = nodes.last_mut() {
            last.h_out = None;
            last.hide_edge = false;
        }
        SubPath {
            nodes,
            closed: false,
        }
    };
    let mut out = Vec::new();
    if path.closed {
        if cuts.is_empty() {
            return out;
        }
        for (i, &c) in cuts.iter().enumerate() {
            let next = cuts[(i + 1) % cuts.len()];
            let to = if next > c { next } else { next + n };
            out.push(piece(c, to));
        }
    } else {
        cuts.retain(|&c| c > 0 && c < n - 1);
        if cuts.is_empty() {
            return out;
        }
        let mut from = 0;
        for &c in &cuts {
            out.push(piece(from, c));
            from = c;
        }
        out.push(piece(from, n - 1));
    }
    out.retain(|p| p.nodes.len() >= 2);
    out
}

/// Cuts `path` at the crossings with the line `a`-`b`. `None` when the line does not cross it
/// (or crosses only at the very ends of an open path).
pub fn cut_path_by_line(path: &SubPath, a: P, b: P) -> Option<Vec<SubPath>> {
    let hits = line_crossings(path, a, b);
    if hits.is_empty() {
        return None;
    }
    let cuts: Vec<(usize, f32)> = hits.iter().map(|h| (h.0, h.1)).collect();
    let (with_nodes, idxs) = insert_cuts(path, &cuts);
    let pieces = pieces_between(&with_nodes, &idxs);
    (pieces.len() > 1 || (path.closed && !pieces.is_empty())).then_some(pieces)
}

/// Splits `path` at position `t` of its segment `seg`. A closed path comes back as one open path
/// that starts and ends at the point, an open path as two.
pub fn split_path_at(path: &SubPath, seg: usize, t: f32) -> Result<Vec<SubPath>, CutError> {
    if path.nodes.len() < 2 || seg >= segment_count(path) {
        return Err(CutError::Empty);
    }
    let n = path.nodes.len();
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    // A cut within a hair of the end of a segment is a cut at the next node.
    let (seg, t) = if t > 1.0 - EPS {
        ((seg + 1) % n, 0.0)
    } else {
        (seg, t)
    };
    let (with_node, idxs) = insert_cuts(path, &[(seg, t)]);
    let pieces = pieces_between(&with_node, &idxs);
    if pieces.is_empty() {
        Err(CutError::AtEnd)
    } else {
        Ok(pieces)
    }
}

// ------------------------------------------------------------------------------------ shapes

fn polygon_path(points: [P; 4]) -> SubPath {
    SubPath {
        nodes: points.iter().map(|p| Node::corner(p.0, p.1)).collect(),
        closed: true,
    }
}

/// The two half planes of the line through `a` and `b`, as big quadrilaterals that cover `data`.
fn half_planes(data: &VectorData, a: P, b: P) -> Option<[VectorData; 2]> {
    let bb = crate::geometry::bounds(data)?;
    let d = sub(b, a);
    let len = d.0.hypot(d.1);
    if len < 1.0e-4 {
        return None;
    }
    let (dx, dy) = (d.0 / len, d.1 / len);
    let reach = (bb.x1 - bb.x0).max(bb.y1 - bb.y0)
        + (a.0 - bb.x0).abs().max((a.0 - bb.x1).abs())
        + (a.1 - bb.y0).abs().max((a.1 - bb.y1).abs())
        + len
        + 10.0;
    let big = reach * 2.0;
    let (nx, ny) = (-dy, dx);
    let corner =
        |along: f32, side: f32| (a.0 + dx * along + nx * side, a.1 + dy * along + ny * side);
    let half = |sign: f32| VectorData {
        paths: vec![polygon_path([
            corner(-big, 0.0),
            corner(big, 0.0),
            corner(big, sign * big),
            corner(-big, sign * big),
        ])],
        ..VectorData::default()
    };
    Some([half(1.0), half(-1.0)])
}

/// Groups outlines into islands with their holes: a path inside an odd number of others is a
/// hole of the smallest island that contains it.
pub fn split_islands(paths: Vec<SubPath>) -> Vec<Vec<SubPath>> {
    let singles: Vec<VectorData> = paths
        .iter()
        .map(|p| VectorData {
            paths: vec![p.clone()],
            fill_rule: FillRule::EvenOdd,
            ..VectorData::default()
        })
        .collect();
    let area = |d: &VectorData| -> f32 {
        flatten(d)
            .iter()
            .map(|(_, pts)| {
                (0..pts.len())
                    .map(|i| {
                        let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
                        p.0 * q.1 - q.0 * p.1
                    })
                    .sum::<f32>()
                    .abs()
                    / 2.0
            })
            .sum()
    };
    let areas: Vec<f32> = singles.iter().map(area).collect();
    let probe = |d: &VectorData| flatten(d).first().and_then(|f| f.1.first().copied());
    let depth: Vec<usize> = (0..paths.len())
        .map(|i| {
            let Some(p) = probe(&singles[i]) else {
                return 0;
            };
            (0..paths.len())
                .filter(|&j| j != i && areas[j] > areas[i] && contains(&singles[j], p))
                .count()
        })
        .collect();
    let mut islands: Vec<(usize, Vec<SubPath>)> = (0..paths.len())
        .filter(|&i| depth[i].is_multiple_of(2))
        .map(|i| (i, vec![paths[i].clone()]))
        .collect();
    for i in (0..paths.len()).filter(|&i| depth[i] % 2 == 1) {
        let Some(p) = probe(&singles[i]) else {
            continue;
        };
        let owner = islands
            .iter()
            .filter(|(j, _)| contains(&singles[*j], p) && areas[*j] > areas[i])
            .min_by(|a, b| areas[a.0].total_cmp(&areas[b.0]))
            .map(|(j, _)| *j);
        if let Some(o) = owner
            && let Some(entry) = islands.iter_mut().find(|(j, _)| *j == o)
        {
            entry.1.push(paths[i].clone());
        }
    }
    islands.into_iter().map(|(_, v)| v).collect()
}

fn piece_of(data: &VectorData, paths: Vec<SubPath>, rule: FillRule) -> VectorData {
    let mut d = data.clone();
    d.paths = paths;
    d.fill_rule = rule;
    d
}

/// Cuts a shape along the straight line `a`-`b` (Knife). Returns the pieces, at least two, as
/// shapes with the look of the original. A filled shape is cut as an area (the line is taken as
/// infinite once it has gone across the shape); a shape without fill is cut at the crossings of
/// its paths.
pub fn cut_shape(data: &VectorData, a: P, b: P) -> Result<Vec<VectorData>, CutError> {
    if data.paths.is_empty() {
        return Err(CutError::Empty);
    }
    if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) {
        return Err(CutError::Failed);
    }
    let filled = data.fill.is_some() || data.stroke.is_none();
    if filled {
        match cut_area(data, a, b) {
            Ok(v) => return Ok(v),
            Err(CutError::Empty) => {} // no area at all (a line): cut the outline instead
            Err(e) => return Err(e),
        }
    }
    cut_outline(data, a, b)
}

fn cut_area(data: &VectorData, a: P, b: P) -> Result<Vec<VectorData>, CutError> {
    let crossings: usize = data
        .paths
        .iter()
        .filter(|p| p.closed)
        .map(|p| line_crossings(p, a, b).len())
        .sum();
    if crossings < 2 {
        return Err(CutError::NoCrossing);
    }
    let Some(halves) = half_planes(data, a, b) else {
        return Err(CutError::Failed);
    };
    let mut pieces = Vec::new();
    for half in &halves {
        match combine(data, half, BoolOp::Intersect) {
            Ok(paths) => {
                for island in split_islands(paths) {
                    pieces.push(piece_of(data, island, FillRule::EvenOdd));
                }
            }
            Err(BoolError::EmptyResult) => return Err(CutError::NoCrossing),
            Err(BoolError::NothingToCombine) => return Err(CutError::Empty),
            Err(BoolError::Failed) => return Err(CutError::Failed),
        }
    }
    if pieces.len() < 2 {
        return Err(CutError::NoCrossing);
    }
    Ok(pieces)
}

fn cut_outline(data: &VectorData, a: P, b: P) -> Result<Vec<VectorData>, CutError> {
    let mut pieces = Vec::new();
    let mut cut_any = false;
    for path in &data.paths {
        match cut_path_by_line(path, a, b) {
            Some(parts) => {
                cut_any = true;
                for p in parts {
                    pieces.push(piece_of(data, vec![p], data.fill_rule));
                }
            }
            None => pieces.push(piece_of(data, vec![path.clone()], data.fill_rule)),
        }
    }
    if !cut_any {
        return Err(CutError::NoCrossing);
    }
    Ok(pieces)
}

/// Splits the path `path` of a shape at position `t` of its segment `seg` (Scissors). The pieces
/// of that path come back as shapes of their own; the other paths of the shape, if any, stay
/// together as one more shape (last).
pub fn scissor_shape(
    data: &VectorData,
    path: usize,
    seg: usize,
    t: f32,
) -> Result<Vec<VectorData>, CutError> {
    let sp = data.paths.get(path).ok_or(CutError::Empty)?;
    let parts = split_path_at(sp, seg, t)?;
    let mut out: Vec<VectorData> = parts
        .into_iter()
        .map(|p| piece_of(data, vec![p], data.fill_rule))
        .collect();
    let rest: Vec<SubPath> = data
        .paths
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != path)
        .map(|(_, p)| p.clone())
        .collect();
    if !rest.is_empty() {
        out.push(piece_of(data, rest, data.fill_rule));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{distance_to_outline, ellipse, rectangle, star};

    fn shape(p: SubPath) -> VectorData {
        VectorData {
            paths: vec![p],
            ..VectorData::default()
        }
    }

    fn union_contains(pieces: &[VectorData], p: P) -> usize {
        pieces.iter().filter(|d| contains(d, p)).count()
    }

    #[test]
    fn a_line_across_a_rectangle_makes_two_halves() {
        let r = shape(rectangle(0.0, 0.0, 100.0, 60.0));
        let pieces = cut_shape(&r, (50.0, -10.0), (50.0, 80.0)).expect("cut");
        assert_eq!(pieces.len(), 2);
        assert_eq!(union_contains(&pieces, (20.0, 30.0)), 1);
        assert_eq!(union_contains(&pieces, (80.0, 30.0)), 1);
        assert_eq!(union_contains(&pieces, (150.0, 30.0)), 0);
        // Each half is the right size.
        for d in &pieces {
            let b = crate::bounds(d).expect("bounds");
            assert!(((b.x1 - b.x0) - 50.0).abs() < 0.1, "{b:?}");
        }
    }

    #[test]
    fn a_line_that_misses_or_only_dips_in_cuts_nothing() {
        let r = shape(rectangle(0.0, 0.0, 100.0, 60.0));
        assert_eq!(
            cut_shape(&r, (200.0, -10.0), (200.0, 80.0)).unwrap_err(),
            CutError::NoCrossing
        );
        // Ends inside the shape: enters but does not leave.
        assert_eq!(
            cut_shape(&r, (50.0, -10.0), (50.0, 30.0)).unwrap_err(),
            CutError::NoCrossing
        );
    }

    #[test]
    fn a_concave_shape_gives_more_than_two_pieces_and_holes_stay_with_their_island() {
        // A ring (outer circle with a hole), cut through the middle: two C-shaped halves.
        let mut ring = shape(ellipse(100.0, 100.0, 60.0, 60.0));
        ring.paths.push(ellipse(100.0, 100.0, 30.0, 30.0));
        ring.fill_rule = FillRule::EvenOdd;
        let pieces = cut_shape(&ring, (100.0, 0.0), (100.0, 200.0)).expect("cut");
        assert_eq!(pieces.len(), 2);
        assert_eq!(union_contains(&pieces, (60.0, 100.0)), 1);
        assert_eq!(
            union_contains(&pieces, (100.0, 100.0)),
            0,
            "the hole stays empty"
        );
        // A U shape cut across both arms: three pieces.
        let u = shape(SubPath {
            nodes: [
                (0.0, 0.0),
                (30.0, 0.0),
                (30.0, 70.0),
                (70.0, 70.0),
                (70.0, 0.0),
                (100.0, 0.0),
                (100.0, 100.0),
                (0.0, 100.0),
            ]
            .iter()
            .map(|p| Node::corner(p.0, p.1))
            .collect(),
            closed: true,
        });
        let pieces = cut_shape(&u, (-10.0, 40.0), (110.0, 40.0)).expect("cut");
        assert_eq!(pieces.len(), 3);
    }

    #[test]
    fn curves_stay_curves_when_cut() {
        let c = shape(ellipse(100.0, 100.0, 50.0, 50.0));
        let pieces = cut_shape(&c, (0.0, 100.0), (200.0, 100.0)).expect("cut");
        assert_eq!(pieces.len(), 2);
        for d in &pieces {
            assert!(d.node_count() < 12);
            assert!(
                d.paths[0]
                    .nodes
                    .iter()
                    .any(|n| n.h_in.is_some() || n.h_out.is_some())
            );
        }
    }

    #[test]
    fn an_outline_only_shape_is_cut_at_the_crossings() {
        let mut line = shape(SubPath {
            nodes: vec![Node::corner(0.0, 0.0), Node::corner(100.0, 0.0)],
            closed: false,
        });
        line.fill = None;
        line.stroke = Some(nvp_core::StrokeStyle::solid([0, 0, 0, 255], 2.0));
        let pieces = cut_shape(&line, (40.0, -10.0), (40.0, 10.0)).expect("cut");
        assert_eq!(pieces.len(), 2);
        let ends: Vec<f32> = pieces
            .iter()
            .map(|d| d.paths[0].nodes.last().expect("node").x)
            .collect();
        assert!(ends.iter().any(|x| (x - 40.0).abs() < 1e-3), "{ends:?}");
        // A closed unfilled circle cut by a line: two arcs.
        let mut circle = shape(ellipse(50.0, 50.0, 30.0, 30.0));
        circle.fill = None;
        circle.stroke = Some(nvp_core::StrokeStyle::solid([0, 0, 0, 255], 2.0));
        let pieces = cut_shape(&circle, (0.0, 50.0), (100.0, 50.0)).expect("cut");
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|d| !d.paths[0].closed));
        // The curve is cut exactly: the ends lie on the circle and on the line.
        for d in &pieces {
            for n in [d.paths[0].nodes.first(), d.paths[0].nodes.last()]
                .into_iter()
                .flatten()
            {
                assert!((n.y - 50.0).abs() < 1e-2, "{n:?}");
                assert!(((n.x - 50.0).hypot(n.y - 50.0) - 30.0).abs() < 1e-2);
            }
        }
    }

    #[test]
    fn scissors_open_a_closed_path_and_split_an_open_one() {
        let r = shape(rectangle(0.0, 0.0, 100.0, 60.0));
        let (d, pi, si, t) = distance_to_outline(&r, (50.0, 0.0)).expect("hit");
        assert!(d < 1e-3);
        let pieces = scissor_shape(&r, pi, si, t).expect("split");
        assert_eq!(pieces.len(), 1);
        assert!(!pieces[0].paths[0].closed);
        assert_eq!(
            pieces[0].paths[0].nodes.len(),
            6,
            "4 corners + 2 ends of the cut"
        );
        let line = SubPath {
            nodes: vec![Node::corner(0.0, 0.0), Node::corner(100.0, 0.0)],
            closed: false,
        };
        let line = shape(line);
        let pieces = scissor_shape(&line, 0, 0, 0.25).expect("split");
        assert_eq!(pieces.len(), 2);
        assert!((pieces[0].paths[0].nodes[1].x - 25.0).abs() < 1e-4);
        assert_eq!(
            scissor_shape(&line, 0, 0, 0.0).unwrap_err(),
            CutError::AtEnd
        );
        // A curve is split by de Casteljau: both halves lie on the original curve.
        let c = shape(ellipse(0.0, 0.0, 40.0, 40.0));
        let parts = scissor_shape(&c, 0, 0, 0.5).expect("split");
        for n in &parts[0].paths[0].nodes {
            assert!((n.x.hypot(n.y) - 40.0).abs() < 0.3, "{n:?}");
        }
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f32) / (u32::MAX >> 1) as f32
        }
        fn range(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * self.next()
        }
    }

    #[test]
    fn random_lines_through_random_shapes_never_panic_and_keep_the_area() {
        let mut rng = Rng(7);
        let mut cut = 0;
        for round in 0..300 {
            let (cx, cy) = (rng.range(60.0, 160.0), rng.range(60.0, 160.0));
            let p = match round % 4 {
                0 => rectangle(cx - 40.0, cy - 30.0, cx + 40.0, cy + 30.0),
                1 => ellipse(cx, cy, rng.range(15.0, 50.0), rng.range(15.0, 50.0)),
                2 => star(cx, cy, 50.0, rng.range(15.0, 35.0), 5, rng.range(0.0, 72.0)),
                _ => crate::polygon(cx, cy, 45.0, 3 + (round % 5) as u32, rng.range(0.0, 90.0)),
            };
            let mut d = shape(p);
            if round % 7 == 0 {
                d.paths.push(ellipse(cx, cy, 8.0, 8.0));
                d.fill_rule = FillRule::EvenOdd;
            }
            let a = (rng.range(-20.0, 240.0), rng.range(-20.0, 240.0));
            let b = (rng.range(-20.0, 240.0), rng.range(-20.0, 240.0));
            let Ok(pieces) = cut_shape(&d, a, b) else {
                continue;
            };
            cut += 1;
            assert!(pieces.len() >= 2);
            for piece in &pieces {
                let mut clean = piece.clone();
                clean.sanitize();
                assert_eq!(&clean.paths, &piece.paths, "valid and sanitised");
                assert!(piece.paths.iter().all(|p| p.closed && p.nodes.len() >= 2));
            }
            // Points away from the outline and the line belong to exactly the pieces that
            // the original contains.
            let dl = sub(b, a);
            let len = dl.0.hypot(dl.1);
            let mut y = 0.7f32;
            while y < 240.0 {
                let mut x = 0.3f32;
                while x < 240.0 {
                    let q = (x, y);
                    let away = distance_to_outline(&d, q).is_none_or(|v| v.0 > 1.0);
                    let off_line = (cross(sub(q, a), dl) / len).abs() > 1.0;
                    if away && off_line {
                        let n = union_contains(&pieces, q);
                        assert_eq!(n, usize::from(contains(&d, q)), "round {round} at {q:?}");
                    }
                    x += 5.0;
                }
                y += 5.0;
            }
        }
        assert!(cut > 60, "enough lines went across: {cut}");
    }

    #[test]
    fn random_scissor_points_give_valid_paths() {
        let mut rng = Rng(11);
        for round in 0..200 {
            let mut d = shape(match round % 3 {
                0 => star(100.0, 100.0, 60.0, 25.0, 6, 0.0),
                1 => ellipse(100.0, 100.0, 60.0, 30.0),
                _ => rectangle(40.0, 40.0, 160.0, 140.0),
            });
            if round % 5 == 0 {
                d.paths[0].closed = false;
            }
            let p = (rng.range(30.0, 170.0), rng.range(30.0, 170.0));
            let Some((_, pi, si, t)) = distance_to_outline(&d, p) else {
                continue;
            };
            if let Ok(pieces) = scissor_shape(&d, pi, si, t) {
                for piece in &pieces {
                    let mut clean = piece.clone();
                    clean.sanitize();
                    assert_eq!(&clean.paths, &piece.paths);
                    assert!(piece.paths.iter().all(|p| p.nodes.len() >= 2 && !p.closed));
                }
            }
        }
    }
}
