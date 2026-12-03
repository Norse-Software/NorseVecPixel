//! Node-level path editing: join, break, delete nodes without losing the shape, change node
//! kinds, simplify, smooth, reverse, offset, expand a stroke, and align / distribute nodes.
//!
//! Everything works on plain `SubPath` lists and never panics on degenerate input (empty paths,
//! repeated points, NaN, out-of-range indices): an operation that cannot be done says so by
//! returning `false`, `None` or an `Err`.

use std::f32::consts::PI;

use nvp_core::{LineCap, LineJoin, Node, StrokeStyle, SubPath, VectorData};
use tiny_skia as sk;

use crate::edit::{add, dot, fit_curve, fit_one, len, mul, norm, sub};

type P = (f32, f32);

/// A node of a shape: (path index, node index).
pub type NodeRef = (usize, usize);

/// Samples per curved segment when a path is turned into straight pieces.
const STEPS: usize = 16;
/// Limits so a hostile call cannot make an operation run away.
const MAX_OUT_NODES: usize = 20_000;
const MAX_FLAT: usize = 200_000;
const MAX_SUBPATHS_OUT: usize = 4096;

fn pos(n: &Node) -> P {
    (n.x, n.y)
}

fn finite(p: P) -> bool {
    p.0.is_finite() && p.1.is_finite()
}

fn path_is_sane(p: &SubPath) -> bool {
    p.nodes
        .iter()
        .all(|n| finite(pos(n)) && n.h_in.is_none_or(finite) && n.h_out.is_none_or(finite))
}

fn eval(a: &Node, b: &Node, t: f32) -> P {
    let (pa, pb) = (pos(a), pos(b));
    let c1 = a.h_out.unwrap_or(pa);
    let c2 = b.h_in.unwrap_or(pb);
    let u = 1.0 - t;
    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        w0 * pa.0 + w1 * c1.0 + w2 * c2.0 + w3 * pb.0,
        w0 * pa.1 + w1 * c1.1 + w2 * c2.1 + w3 * pb.1,
    )
}

fn is_straight(a: &Node, b: &Node) -> bool {
    a.h_out.is_none() && b.h_in.is_none()
}

/// The path as points. `at[i]` is the index in the returned list of node `i`; for a closed path
/// `at` has one more entry (node 0 again, at the end of the loop) and the last point repeats the
/// first.
fn flatten_indexed(path: &SubPath, steps: usize) -> (Vec<P>, Vec<usize>) {
    let n = path.nodes.len();
    let mut pts = Vec::new();
    let mut at = Vec::new();
    if n == 0 {
        return (pts, at);
    }
    pts.push(pos(&path.nodes[0]));
    at.push(0);
    let segs = if path.closed { n } else { n - 1 };
    for i in 0..segs {
        let (a, b) = (&path.nodes[i], &path.nodes[(i + 1) % n]);
        if is_straight(a, b) {
            pts.push(pos(b));
        } else {
            for k in 1..=steps {
                pts.push(eval(a, b, k as f32 / steps as f32));
            }
        }
        at.push(pts.len() - 1);
    }
    (pts, at)
}

fn signed_area(pts: &[P]) -> f32 {
    let mut s = 0.0;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        s += a.0 * b.1 - b.0 * a.1;
    }
    s / 2.0
}

// ------------------------------------------------------------------------- reverse

/// Turns the path round: the first node becomes the last and the handles swap sides.
/// Segments whose stroke is hidden stay hidden (the flag moves to the node the segment now
/// leaves from).
pub fn reverse_path(path: &mut SubPath) {
    let n = path.nodes.len();
    if !path.closed {
        path.nodes = nvp_core::reverse_nodes(&path.nodes);
        return;
    }
    let old: Vec<bool> = path.nodes.iter().map(|n| n.hide_edge).collect();
    path.nodes.reverse();
    for n in &mut path.nodes {
        std::mem::swap(&mut n.h_in, &mut n.h_out);
    }
    if n > 1 {
        // Keep the first node first: only the direction changes.
        path.nodes.rotate_right(1);
        // New node j is old node (n - j) % n; new segment j runs back along old segment
        // (n - 1 - j).
        for (j, node) in path.nodes.iter_mut().enumerate() {
            node.hide_edge = old[(n - 1 - j) % n];
        }
    }
}

// --------------------------------------------------------------------------- join

fn is_end(path: &SubPath, i: usize) -> bool {
    !path.closed && !path.nodes.is_empty() && (i == 0 || i + 1 == path.nodes.len())
}

/// Joins two open path ends: `a` and `b` are `(path, node)` pairs naming end nodes. When both
/// are ends of the same path it is closed. With `average` the two end nodes become one node at
/// their middle; otherwise a straight segment joins them. The joined path takes the place of the
/// lower-numbered one. Returns whether anything was joined.
pub fn join_paths(paths: &mut Vec<SubPath>, a: NodeRef, b: NodeRef, average: bool) -> bool {
    let (Some(pa), Some(pb)) = (paths.get(a.0), paths.get(b.0)) else {
        return false;
    };
    if !is_end(pa, a.1) || !is_end(pb, b.1) || !path_is_sane(pa) || !path_is_sane(pb) {
        return false;
    }
    if a.0 == b.0 {
        let p = &mut paths[a.0];
        if p.nodes.len() < 3 || a.1 == b.1 {
            return false;
        }
        p.closed = true;
        let (first, last) = (p.nodes[0], p.nodes[p.nodes.len() - 1]);
        // The new closing segment shows its line.
        let last_i = p.nodes.len() - 1;
        p.nodes[last_i].hide_edge = false;
        if average {
            let m = ((first.x + last.x) / 2.0, (first.y + last.y) / 2.0);
            let (df, dl) = ((m.0 - first.x, m.1 - first.y), (m.0 - last.x, m.1 - last.y));
            let merged = Node {
                x: m.0,
                y: m.1,
                h_in: last.h_in.map(|h| (h.0 + dl.0, h.1 + dl.1)),
                h_out: first.h_out.map(|h| (h.0 + df.0, h.1 + df.1)),
                hide_edge: first.hide_edge,
            };
            p.nodes.pop();
            p.nodes[0] = merged;
        }
        return true;
    }
    let mut left = pa.clone();
    let mut right = pb.clone();
    // The joining end of `left` must be last, that of `right` first.
    if a.1 == 0 && left.nodes.len() > 1 {
        reverse_path(&mut left);
    }
    if b.1 != 0 && right.nodes.len() > 1 {
        reverse_path(&mut right);
    }
    if left.nodes.len() + right.nodes.len() > MAX_OUT_NODES {
        return false;
    }
    if average {
        let (l, r) = (left.nodes[left.nodes.len() - 1], right.nodes[0]);
        let m = ((l.x + r.x) / 2.0, (l.y + r.y) / 2.0);
        let (dl, dr) = ((m.0 - l.x, m.1 - l.y), (m.0 - r.x, m.1 - r.y));
        let merged = Node {
            x: m.0,
            y: m.1,
            h_in: l.h_in.map(|h| (h.0 + dl.0, h.1 + dl.1)),
            h_out: r.h_out.map(|h| (h.0 + dr.0, h.1 + dr.1)),
            hide_edge: r.hide_edge,
        };
        left.nodes.pop();
        left.nodes.push(merged);
        left.nodes.extend_from_slice(&right.nodes[1..]);
    } else {
        // The joining segment shows its line.
        if let Some(l) = left.nodes.last_mut() {
            l.hide_edge = false;
        }
        left.nodes.extend_from_slice(&right.nodes);
    }
    let (keep, drop) = (a.0.min(b.0), a.0.max(b.0));
    paths[keep] = left;
    paths.remove(drop);
    true
}

// -------------------------------------------------------------------------- break

/// Breaks a path at node `i`. An open path becomes two open paths that both have a node at the
/// break (the nodes are separate copies); a closed path becomes one open path that starts and
/// ends at that node. Returns `None` when nothing can be broken (an end of an open path, a
/// path of fewer than two nodes, or a bad index).
pub fn break_at(path: &SubPath, i: usize) -> Option<Vec<SubPath>> {
    let n = path.nodes.len();
    if n < 2 || i >= n {
        return None;
    }
    if path.closed {
        let mut nodes: Vec<Node> = (0..n).map(|k| path.nodes[(i + k) % n]).collect();
        let mut end = nodes[0];
        end.h_out = None;
        end.hide_edge = false;
        nodes[0].h_in = None;
        nodes.push(end);
        // The copy at the end keeps the incoming handle of the original node.
        let last = nodes.len() - 1;
        nodes[last].h_in = path.nodes[i].h_in;
        Some(vec![SubPath {
            nodes,
            closed: false,
        }])
    } else {
        if i == 0 || i + 1 == n {
            return None;
        }
        let mut a = path.nodes[..=i].to_vec();
        let mut b = path.nodes[i..].to_vec();
        a[i].h_out = None;
        a[i].hide_edge = false;
        b[0].h_in = None;
        Some(vec![
            SubPath {
                nodes: a,
                closed: false,
            },
            SubPath {
                nodes: b,
                closed: false,
            },
        ])
    }
}

// ------------------------------------------------------------------------- delete

/// The handles that replace a run `seq = [A, removed..., B]` of nodes: a single cubic that
/// follows the old curve as closely as it can, with the tangents at A and B kept.
fn refit(seq: &[Node]) -> (Option<P>, Option<P>) {
    if seq.len() < 2 {
        return (None, None);
    }
    if seq.iter().all(|n| n.h_in.is_none() && n.h_out.is_none()) {
        return (None, None);
    }
    let mut pts = vec![pos(&seq[0])];
    for w in seq.windows(2) {
        if is_straight(&w[0], &w[1]) {
            pts.push(pos(&w[1]));
        } else {
            for k in 1..=STEPS {
                pts.push(eval(&w[0], &w[1], k as f32 / STEPS as f32));
            }
        }
    }
    let a = seq[0];
    let b = seq[seq.len() - 1];
    let m = pts.len();
    let t1 = norm(sub(a.h_out.unwrap_or(pts[1.min(m - 1)]), pos(&a)));
    let t2 = norm(sub(b.h_in.unwrap_or(pts[m.saturating_sub(2)]), pos(&b)));
    if len(t1) < 0.5 || len(t2) < 0.5 {
        return (None, None);
    }
    let c = fit_one(&pts, t1, t2);
    if finite(c[1]) && finite(c[2]) {
        (Some(c[1]), Some(c[2]))
    } else {
        (None, None)
    }
}

/// Deletes the nodes in `indices`, re-fitting the curve across each gap so the shape stays as
/// close as it can (a gap between straight segments stays a straight segment). Returns `false`
/// when fewer than two nodes are left, which means the whole path should go.
pub fn delete_nodes(path: &mut SubPath, indices: &[usize]) -> bool {
    let n = path.nodes.len();
    let mut gone = vec![false; n];
    for &i in indices {
        if i < n {
            gone[i] = true;
        }
    }
    if !gone.iter().any(|&g| g) {
        return n >= 2;
    }
    let kept: Vec<usize> = (0..n).filter(|&i| !gone[i]).collect();
    if kept.len() < 2 {
        return false;
    }
    let mut out: Vec<Node> = kept.iter().map(|&i| path.nodes[i]).collect();
    let pairs = if path.closed {
        kept.len()
    } else {
        kept.len() - 1
    };
    for k in 0..pairs {
        let (ia, ib) = (kept[k], kept[(k + 1) % kept.len()]);
        let steps_between = (ib + n - ia) % n;
        if steps_between == 1 {
            continue;
        }
        let seq: Vec<Node> = (0..=steps_between)
            .map(|s| path.nodes[(ia + s) % n])
            .collect();
        let (h_out, h_in) = refit(&seq);
        out[k].h_out = h_out;
        // The merged segment shows no line only when none of the old ones did.
        out[k].hide_edge = seq[..seq.len() - 1].iter().all(|n| n.hide_edge);
        let kb = (k + 1) % kept.len();
        out[kb].h_in = h_in;
    }
    if !path.closed {
        // Handles that pointed into removed ends are meaningless now.
        if kept[0] > 0 {
            out[0].h_in = None;
        }
        let last = out.len() - 1;
        if kept[kept.len() - 1] + 1 < n {
            out[last].h_out = None;
        }
        out[last].hide_edge = false;
    }
    path.nodes = out;
    true
}

// ---------------------------------------------------------------- node kinds, smooth

/// What a node's handles look like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// No handles: a sharp corner.
    Corner,
    /// Handles in one line, each keeping its own length.
    Smooth,
    /// Handles in one line and of equal length.
    Symmetric,
}

fn neighbours(path: &SubPath, i: usize) -> Option<(P, P)> {
    let n = path.nodes.len();
    if n < 2 || i >= n {
        return None;
    }
    let prev = if i > 0 {
        pos(&path.nodes[i - 1])
    } else if path.closed {
        pos(&path.nodes[n - 1])
    } else {
        return None;
    };
    let next = if i + 1 < n {
        pos(&path.nodes[i + 1])
    } else if path.closed {
        pos(&path.nodes[0])
    } else {
        return None;
    };
    Some((prev, next))
}

/// Fresh smooth handles along the line between the neighbours, a third of the distance to each.
fn fresh_smooth(path: &mut SubPath, i: usize) -> bool {
    let Some((prev, next)) = neighbours(path, i) else {
        return false;
    };
    let p = pos(&path.nodes[i]);
    let d = norm(sub(next, prev));
    if len(d) < 0.5 || !finite(p) {
        return false;
    }
    let li = len(sub(p, prev)) / 3.0;
    let lo = len(sub(next, p)) / 3.0;
    let n = &mut path.nodes[i];
    n.h_in = Some(sub(p, mul(d, li)));
    n.h_out = Some(add(p, mul(d, lo)));
    true
}

/// Changes the kind of node `i`. Smooth and symmetric need two neighbours (the ends of an open
/// path cannot be changed to them). Returns whether the node changed.
pub fn set_node_kind(path: &mut SubPath, i: usize, kind: NodeKind) -> bool {
    if i >= path.nodes.len() {
        return false;
    }
    let before = path.nodes[i];
    match kind {
        NodeKind::Corner => {
            path.nodes[i].h_in = None;
            path.nodes[i].h_out = None;
        }
        NodeKind::Smooth | NodeKind::Symmetric => {
            let Some((prev, next)) = neighbours(path, i) else {
                return false;
            };
            let p = pos(&path.nodes[i]);
            let iv = path.nodes[i]
                .h_in
                .map(|h| sub(h, p))
                .filter(|v| len(*v) > 1e-4);
            let ov = path.nodes[i]
                .h_out
                .map(|h| sub(h, p))
                .filter(|v| len(*v) > 1e-4);
            let (d, li, lo) = match (iv, ov) {
                (None, None) => {
                    if !fresh_smooth(path, i) {
                        return false;
                    }
                    if kind == NodeKind::Symmetric {
                        symmetric(&mut path.nodes[i]);
                    }
                    return path.nodes[i] != before;
                }
                (Some(iv), None) => (mul(norm(iv), -1.0), len(iv), len(sub(next, p)) / 3.0),
                (None, Some(ov)) => (norm(ov), len(sub(p, prev)) / 3.0, len(ov)),
                (Some(iv), Some(ov)) => {
                    let mut d = norm(sub(norm(ov), norm(iv)));
                    if len(d) < 0.5 {
                        d = norm(sub(next, prev));
                    }
                    (d, len(iv), len(ov))
                }
            };
            if len(d) < 0.5 {
                return false;
            }
            let (li, lo) = if kind == NodeKind::Symmetric {
                let m = (li + lo) / 2.0;
                (m, m)
            } else {
                (li, lo)
            };
            path.nodes[i].h_in = Some(sub(p, mul(d, li)));
            path.nodes[i].h_out = Some(add(p, mul(d, lo)));
        }
    }
    path.nodes[i] != before
}

fn symmetric(n: &mut Node) {
    if let (Some(i), Some(o)) = (n.h_in, n.h_out) {
        let p = (n.x, n.y);
        let m = (len(sub(i, p)) + len(sub(o, p))) / 2.0;
        let d = norm(sub(o, i));
        n.h_in = Some(sub(p, mul(d, m)));
        n.h_out = Some(add(p, mul(d, m)));
    }
}

/// Gives the listed nodes (all inner nodes when `indices` is empty) fresh smooth handles that
/// follow the line between their neighbours, which evens out a lumpy curve. Returns how many
/// nodes changed.
pub fn smooth_handles(path: &mut SubPath, indices: &[usize]) -> usize {
    let all: Vec<usize>;
    let list: &[usize] = if indices.is_empty() {
        all = (0..path.nodes.len()).collect();
        &all
    } else {
        indices
    };
    let mut done = 0;
    for &i in list {
        let before = path.nodes.get(i).copied();
        if fresh_smooth(path, i) && path.nodes.get(i).copied() != before {
            done += 1;
        }
    }
    done
}

// ---------------------------------------------------------------- fitting flagged points

/// Turns a list of points into a path with curves. A point with the flag set is a corner where
/// the path may turn sharply; the pieces between corners are fitted separately. For a closed
/// path the list must not repeat its first point at the end.
fn fit_flagged(pts: &[(P, bool)], closed: bool, tol: f32) -> SubPath {
    let m = pts.len();
    if m == 0 {
        return SubPath {
            nodes: Vec::new(),
            closed,
        };
    }
    let flags: Vec<usize> = (0..m).filter(|&i| pts[i].1).collect();
    let mut out: Vec<Node> = Vec::new();
    let push_piece = |piece: &[P], out: &mut Vec<Node>| {
        let nodes = piece_nodes(piece, tol);
        if let Some((first, rest)) = nodes.split_first() {
            match out.last_mut() {
                Some(l) => l.h_out = first.h_out,
                None => out.push(*first),
            }
            out.extend_from_slice(rest);
        }
    };
    if closed {
        if flags.is_empty() {
            let mut piece: Vec<P> = pts.iter().map(|p| p.0).collect();
            piece.push(pts[0].0);
            push_piece(&piece, &mut out);
        } else {
            for k in 0..flags.len() {
                let (a, b) = (flags[k], flags[(k + 1) % flags.len()]);
                let count = (b + m - a) % m;
                let count = if count == 0 { m } else { count };
                let piece: Vec<P> = (0..=count).map(|s| pts[(a + s) % m].0).collect();
                push_piece(&piece, &mut out);
            }
        }
        // The loop ends where it started: merge the two copies of the start.
        if out.len() > 1 {
            let last = out.pop();
            if let (Some(last), Some(first)) = (last, out.first_mut()) {
                first.h_in = last.h_in;
            }
        }
    } else {
        let mut cuts = vec![0];
        cuts.extend(flags.iter().copied().filter(|&i| i > 0 && i + 1 < m));
        cuts.push(m - 1);
        for w in cuts.windows(2) {
            let piece: Vec<P> = pts[w[0]..=w[1]].iter().map(|p| p.0).collect();
            push_piece(&piece, &mut out);
        }
    }
    SubPath { nodes: out, closed }
}

/// Nodes for one piece of a line: two corners when the piece is straight, else curves.
fn piece_nodes(piece: &[P], tol: f32) -> Vec<Node> {
    let (Some(&a), Some(&b)) = (piece.first(), piece.last()) else {
        return Vec::new();
    };
    if piece.len() <= 2 {
        return piece.iter().map(|p| Node::corner(p.0, p.1)).collect();
    }
    let chord = sub(b, a);
    let cl = len(chord);
    if cl > 1e-4 {
        let nrm = (-chord.1 / cl, chord.0 / cl);
        let flat = piece
            .iter()
            .all(|&p| dot(sub(p, a), nrm).abs() <= tol * 0.5);
        if flat {
            return vec![Node::corner(a.0, a.1), Node::corner(b.0, b.1)];
        }
    }
    fit_curve(piece, tol)
}

// ------------------------------------------------------------------------ simplify

/// The angle between the directions in and out of node `i`, in radians (0 = straight on).
fn turn_at(path: &SubPath, i: usize) -> f32 {
    let n = path.nodes.len();
    let node = &path.nodes[i];
    let p = pos(node);
    let from = match node.h_in {
        Some(h) if len(sub(p, h)) > 1e-4 => h,
        _ => {
            if i > 0 {
                pos(&path.nodes[i - 1])
            } else if path.closed {
                pos(&path.nodes[n - 1])
            } else {
                return PI;
            }
        }
    };
    let to = match node.h_out {
        Some(h) if len(sub(h, p)) > 1e-4 => h,
        _ => {
            if i + 1 < n {
                pos(&path.nodes[i + 1])
            } else if path.closed {
                pos(&path.nodes[0])
            } else {
                return PI;
            }
        }
    };
    let (d0, d1) = (norm(sub(p, from)), norm(sub(to, p)));
    if len(d0) < 0.5 || len(d1) < 0.5 {
        return 0.0;
    }
    dot(d0, d1).clamp(-1.0, 1.0).acos()
}

/// Removes nodes from a path while keeping it within `tolerance` of where it was. Sharp corners
/// stay; smooth stretches are fitted again with fewer curves. The original is returned
/// unchanged when no node could be saved.
pub fn simplify_path(path: &SubPath, tolerance: f32) -> SubPath {
    simplify_path_with(path, tolerance, DEFAULT_CORNER_DEGREES)
}

/// The corner angle (degrees of turn) above which `simplify_path` keeps a node.
pub const DEFAULT_CORNER_DEGREES: f32 = 25.0;

/// Named strengths for Simplify: how far the path may move (pixels) and which corners stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimplifyPreset {
    Light,
    Medium,
    Strong,
}

impl SimplifyPreset {
    pub const ALL: [SimplifyPreset; 3] = [Self::Light, Self::Medium, Self::Strong];

    pub fn id(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Medium => "medium",
            Self::Strong => "strong",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Medium => "Medium",
            Self::Strong => "Strong",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    /// The tolerance in pixels.
    pub fn tolerance(self) -> f32 {
        match self {
            Self::Light => 0.5,
            Self::Medium => 2.0,
            Self::Strong => 6.0,
        }
    }

    /// The default corner angle in degrees: stronger presets also round off gentler corners.
    pub fn corner_degrees(self) -> f32 {
        match self {
            Self::Light => 20.0,
            Self::Medium => DEFAULT_CORNER_DEGREES,
            Self::Strong => 45.0,
        }
    }
}

/// `simplify_path` with a chosen corner angle: a node where the path turns by more than
/// `corner_degrees` (0..=180) is kept as a corner.
pub fn simplify_path_with(path: &SubPath, tolerance: f32, corner_degrees: f32) -> SubPath {
    let corner = if corner_degrees.is_finite() {
        corner_degrees.clamp(0.0, 180.0)
    } else {
        DEFAULT_CORNER_DEGREES
    };
    let n = path.nodes.len();
    let tol = if tolerance.is_finite() {
        tolerance.clamp(0.01, 10_000.0)
    } else {
        1.0
    };
    if n < 3 || !path_is_sane(path) {
        return path.clone();
    }
    let (mut pts, at) = flatten_indexed(path, STEPS);
    if path.closed {
        pts.pop(); // the repeat of the start
    }
    if pts.len() > MAX_FLAT {
        return path.clone();
    }
    let mut flagged: Vec<(P, bool)> = pts.iter().map(|&p| (p, false)).collect();
    for i in 0..n {
        if turn_at(path, i) > corner.to_radians() {
            flagged[at[i]].1 = true;
        }
    }
    let result = fit_flagged(&flagged, path.closed, tol);
    if result.nodes.len() < n && path_is_sane(&result) && result.nodes.len() >= 2 {
        result
    } else {
        path.clone()
    }
}

// -------------------------------------------------------------------------- offset

/// How the corners of an offset outline are joined.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OffsetJoin {
    Round,
    /// Sharp corners, cut off (bevelled) when the point would reach further than this many
    /// times the distance.
    Miter(f32),
    /// Corners are always cut off flat (two points per corner).
    Bevel,
}

fn rot(v: P, a: f32) -> P {
    let (s, c) = a.sin_cos();
    (v.0 * c - v.1 * s, v.0 * s + v.1 * c)
}

/// The right-hand normal of a direction.
fn right_normal(t: P) -> P {
    (t.1, -t.0)
}

fn dedup(pts: &mut Vec<P>, closed: bool) {
    pts.dedup_by(|a, b| len(sub(*a, *b)) < 1e-4);
    if closed {
        while pts.len() > 1 && len(sub(pts[0], pts[pts.len() - 1])) < 1e-4 {
            pts.pop();
        }
    }
}

/// One side of an outline: every point of the polyline moved by `e` along its right-hand
/// normal, with joins at the corners. The flag marks points where the line may turn sharply.
fn offset_side(pts: &[P], e: f32, closed: bool, join: OffsetJoin) -> Vec<(P, bool)> {
    let m = pts.len();
    let mut out: Vec<(P, bool)> = Vec::new();
    if m < 2 {
        return out;
    }
    let edge_count = if closed { m } else { m - 1 };
    let dir: Vec<P> = (0..edge_count)
        .map(|i| norm(sub(pts[(i + 1) % m], pts[i])))
        .collect();
    let elen: Vec<f32> = (0..edge_count)
        .map(|i| len(sub(pts[(i + 1) % m], pts[i])))
        .collect();
    let first_vertex = if closed { 0 } else { 1 };
    let end_vertex = if closed { m } else { m - 1 };
    if !closed {
        out.push((add(pts[0], mul(right_normal(dir[0]), e)), true));
    }
    for (v, &p) in pts.iter().enumerate().take(end_vertex).skip(first_vertex) {
        let (ei, eo) = if closed {
            ((v + m - 1) % m, v)
        } else {
            (v - 1, v)
        };
        let (t0, t1) = (dir[ei], dir[eo]);
        let (n0, n1) = (right_normal(t0), right_normal(t1));
        let cross = t0.0 * t1.1 - t0.1 * t1.0;
        let d = dot(t0, t1);
        let turn = cross.atan2(d);
        let miter_point = |p: P| add(p, mul(add(n0, n1), e / (1.0 + d)));
        if turn.abs() < 0.35 {
            out.push((miter_point(p), false));
        } else if cross * e > 0.0 {
            // Outside of the turn.
            match join {
                OffsetJoin::Round => {
                    let steps = (turn.abs() / (PI / 12.0)).ceil().max(1.0) as usize;
                    for k in 0..=steps {
                        let a = turn * k as f32 / steps as f32;
                        out.push((add(p, mul(rot(n0, a), e)), k == 0 || k == steps));
                    }
                }
                OffsetJoin::Bevel => {
                    out.push((add(p, mul(n0, e)), true));
                    out.push((add(p, mul(n1, e)), true));
                }
                OffsetJoin::Miter(limit) => {
                    let ratio = 1.0 / (turn.abs() / 2.0).cos().max(1e-6);
                    if ratio <= limit.max(1.0) && (1.0 + d) > 1e-6 {
                        out.push((miter_point(p), true));
                    } else {
                        out.push((add(p, mul(n0, e)), true));
                        out.push((add(p, mul(n1, e)), true));
                    }
                }
            }
        } else {
            // Inside of the turn: the offset lines cross, if the edges are long enough.
            let reach = e.abs() * (turn.abs() / 2.0).tan();
            if reach.is_finite() && elen[ei] >= reach && elen[eo] >= reach && (1.0 + d) > 1e-6 {
                out.push((miter_point(p), true));
            } else {
                out.push((add(p, mul(n0, e)), true));
                out.push((add(p, mul(n1, e)), true));
            }
        }
    }
    if !closed {
        out.push((
            add(pts[m - 1], mul(right_normal(dir[edge_count - 1]), e)),
            true,
        ));
    }
    out
}

/// Distance from `p` to the closed polyline `pts`.
fn dist_to_outline(pts: &[P], p: P) -> f32 {
    let n = pts.len();
    let mut best = f32::MAX;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let ab = sub(b, a);
        let l2 = dot(ab, ab).max(1e-12);
        let t = (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0);
        best = best.min(len(sub(p, add(a, mul(ab, t)))));
    }
    best
}

fn cap_points(centre: P, n_start: P, w: f32) -> Vec<(P, bool)> {
    let steps = 12;
    (1..steps)
        .map(|k| {
            (
                add(centre, mul(rot(n_start, PI * k as f32 / steps as f32), w)),
                false,
            )
        })
        .collect()
}

/// The outline `distance` away from a path. A closed path gives one closed path, bigger for a
/// positive distance and smaller for a negative one (an inward offset that would collapse the
/// shape gives nothing). An open path gives a closed outline round it, `|distance|` away on
/// both sides, with round ends for a round join. Curves are flattened, moved and fitted again,
/// so the result is a close match rather than an exact offset. Very large inward offsets of
/// shapes with tight corners can leave small loops.
pub fn offset_path(path: &SubPath, distance: f32, join: OffsetJoin) -> Vec<SubPath> {
    if !distance.is_finite() || !path_is_sane(path) || path.nodes.is_empty() {
        return Vec::new();
    }
    let distance = distance.clamp(-100_000.0, 100_000.0);
    if distance.abs() < 1e-4 {
        return vec![path.clone()];
    }
    let (mut pts, _) = flatten_indexed(path, STEPS * 2);
    if pts.len() > MAX_FLAT {
        return Vec::new();
    }
    if path.closed {
        pts.pop();
    }
    dedup(&mut pts, path.closed);
    if pts.len() < 2 {
        return Vec::new();
    }
    let tol = (distance.abs() * 0.01).max(0.05);
    if path.closed {
        let area = signed_area(&pts);
        if area.abs() < 1e-6 {
            return Vec::new();
        }
        let e = if area > 0.0 { distance } else { -distance };
        let side = offset_side(&pts, e, true, join);
        if side.len() < 2 || side.len() > MAX_FLAT {
            return Vec::new();
        }
        if distance < 0.0 {
            // An inward offset keeps every point at least `|distance|` from the old outline; if
            // not, the shape has collapsed (or turned inside out) and there is no result.
            let plain: Vec<P> = side.iter().map(|s| s.0).collect();
            if signed_area(&plain) * area <= 0.0 {
                return Vec::new();
            }
            if plain.len() * pts.len() <= 4_000_000 {
                let least = distance.abs() * 0.9 - tol;
                if plain.iter().any(|&q| dist_to_outline(&pts, q) < least) {
                    return Vec::new();
                }
            }
        }
        let result = fit_flagged(&side, true, tol);
        if result.nodes.len() >= 2 && path_is_sane(&result) {
            return vec![result];
        }
        Vec::new()
    } else {
        let w = distance.abs();
        let mut rev = pts.clone();
        rev.reverse();
        let mut outline = offset_side(&pts, w, false, join);
        let end = pts[pts.len() - 1];
        let t_end = norm(sub(end, pts[pts.len() - 2]));
        if matches!(join, OffsetJoin::Round) {
            outline.extend(cap_points(end, right_normal(t_end), w));
        }
        outline.extend(offset_side(&rev, w, false, join));
        if matches!(join, OffsetJoin::Round) {
            let t_start = norm(sub(pts[0], pts[1]));
            outline.extend(cap_points(pts[0], right_normal(t_start), w));
        }
        if outline.len() < 3 || outline.len() > MAX_FLAT {
            return Vec::new();
        }
        let result = fit_flagged(&outline, true, tol);
        if result.nodes.len() >= 3 && path_is_sane(&result) {
            vec![result]
        } else {
            Vec::new()
        }
    }
}

/// One side of an OPEN path: a copy of the line moved `distance` sideways, without closing it
/// into an outline. A positive distance is on the left of the direction of travel as seen on the
/// screen (y pointing down), a negative one on the right. Closed paths are not handled (use
/// `offset_path`); nothing is returned for them or when the result cannot be made.
pub fn offset_open_side(path: &SubPath, distance: f32, join: OffsetJoin) -> Vec<SubPath> {
    if path.closed || !distance.is_finite() || !path_is_sane(path) || path.nodes.len() < 2 {
        return Vec::new();
    }
    let distance = distance.clamp(-100_000.0, 100_000.0);
    if distance.abs() < 1e-4 {
        return vec![path.clone()];
    }
    let (mut pts, _) = flatten_indexed(path, STEPS * 2);
    if pts.len() > MAX_FLAT {
        return Vec::new();
    }
    dedup(&mut pts, false);
    if pts.len() < 2 {
        return Vec::new();
    }
    let side = offset_side(&pts, distance, false, join);
    if side.len() < 2 || side.len() > MAX_FLAT {
        return Vec::new();
    }
    let tol = (distance.abs() * 0.01).max(0.05);
    let result = fit_flagged(&side, false, tol);
    if result.nodes.len() >= 2 && path_is_sane(&result) {
        vec![result]
    } else {
        Vec::new()
    }
}

/// Which coordinates `average_nodes` makes equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AverageAxis {
    /// Every selected node goes to the mean point.
    Both,
    /// The nodes end up on one horizontal line (same y, mean of the y values).
    Horizontal,
    /// The nodes end up on one vertical line (same x, mean of the x values).
    Vertical,
}

impl AverageAxis {
    pub fn id(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Both, Self::Horizontal, Self::Vertical]
            .into_iter()
            .find(|a| a.id() == id)
    }
}

/// Moves two or more nodes (with their handles) to the mean of their positions on the chosen
/// axes. Nodes stay separate; use `join_paths` with `average` to merge two ends.
pub fn average_nodes(paths: &mut [SubPath], sel: &[NodeRef], axis: AverageAxis) -> bool {
    let sel = valid_sel(paths, sel);
    if sel.len() < 2 {
        return false;
    }
    let pts: Vec<P> = sel.iter().map(|&(p, n)| pos(&paths[p].nodes[n])).collect();
    if !pts.iter().all(|&p| finite(p)) {
        return false;
    }
    let k = pts.len() as f32;
    let mean = (
        pts.iter().map(|p| p.0).sum::<f32>() / k,
        pts.iter().map(|p| p.1).sum::<f32>() / k,
    );
    for (i, &r) in sel.iter().enumerate() {
        let (x, y) = pts[i];
        let dx = if axis == AverageAxis::Horizontal {
            0.0
        } else {
            mean.0 - x
        };
        let dy = if axis == AverageAxis::Vertical {
            0.0
        } else {
            mean.1 - y
        };
        move_nodes(paths, &[r], dx, dy);
    }
    true
}

// ------------------------------------------------------------------- expand stroke

fn skia_to_paths(path: &sk::Path) -> Vec<SubPath> {
    let mut out: Vec<SubPath> = Vec::new();
    let mut cur: Option<SubPath> = None;
    let point = |p: sk::Point| (p.x, p.y);
    let finish = |cur: &mut Option<SubPath>, out: &mut Vec<SubPath>, close: bool| {
        if let Some(mut p) = cur.take() {
            if close {
                p.closed = true;
                if p.nodes.len() > 1 {
                    let (f, l) = (p.nodes[0], p.nodes[p.nodes.len() - 1]);
                    if len(sub(pos(&f), pos(&l))) < 1e-3 {
                        p.nodes[0].h_in = l.h_in;
                        p.nodes.pop();
                    }
                }
            }
            if p.nodes.len() >= 2 {
                out.push(p);
            }
        }
    };
    for seg in path.segments() {
        match seg {
            sk::PathSegment::MoveTo(p) => {
                finish(&mut cur, &mut out, false);
                let p = point(p);
                cur = Some(SubPath {
                    nodes: vec![Node::corner(p.0, p.1)],
                    closed: false,
                });
            }
            sk::PathSegment::LineTo(p) => {
                if let Some(c) = cur.as_mut() {
                    let p = point(p);
                    c.nodes.push(Node::corner(p.0, p.1));
                }
            }
            sk::PathSegment::QuadTo(q, p) => {
                if let Some(c) = cur.as_mut() {
                    let (q, p) = (point(q), point(p));
                    if let Some(last) = c.nodes.last_mut() {
                        let a = pos(last);
                        last.h_out = Some(add(a, mul(sub(q, a), 2.0 / 3.0)));
                    }
                    c.nodes.push(Node {
                        x: p.0,
                        y: p.1,
                        h_in: Some(add(p, mul(sub(q, p), 2.0 / 3.0))),
                        h_out: None,
                        hide_edge: false,
                    });
                }
            }
            sk::PathSegment::CubicTo(c1, c2, p) => {
                if let Some(c) = cur.as_mut() {
                    let (c1, c2, p) = (point(c1), point(c2), point(p));
                    if let Some(last) = c.nodes.last_mut() {
                        last.h_out = Some(c1);
                    }
                    c.nodes.push(Node {
                        x: p.0,
                        y: p.1,
                        h_in: Some(c2),
                        h_out: None,
                        hide_edge: false,
                    });
                }
            }
            sk::PathSegment::Close => finish(&mut cur, &mut out, true),
        }
        if out.len() > MAX_SUBPATHS_OUT {
            break;
        }
    }
    finish(&mut cur, &mut out, false);
    out
}

/// The outline of a stroke as closed paths to be filled with the non-zero rule: the same shape
/// the stroke is drawn as (width, caps, joins, dashes; a path brush gives its polygons). Returns
/// nothing for a zero width or a path that cannot be stroked.
pub fn expand_stroke(paths: &[SubPath], style: &StrokeStyle) -> Vec<SubPath> {
    if !(style.width.is_finite() && style.width > 0.0) {
        return Vec::new();
    }
    let paths: Vec<SubPath> = paths
        .iter()
        .filter(|p| !p.nodes.is_empty() && path_is_sane(p))
        .cloned()
        .collect();
    if paths.is_empty() {
        return Vec::new();
    }
    if nvp_core::strokeopts::needs_plan_on(&paths, style) {
        // Brush, width profile, arrowheads and hidden edges. An alignment would need the fill outline, which
        // is not known here: the line is expanded centred.
        let mut centred = style.clone();
        centred.opts.align = nvp_core::StrokeAlign::Centre;
        let plan = nvp_core::strokeopts::plan(&paths, &centred);
        let to_paths = |polys: &[Vec<(f32, f32)>]| -> Vec<SubPath> {
            polys
                .iter()
                .filter(|poly| poly.len() >= 3 && poly.iter().all(|&p| finite(p)))
                .map(|poly| SubPath {
                    nodes: poly.iter().map(|p| Node::corner(p.0, p.1)).collect(),
                    closed: true,
                })
                .collect()
        };
        let mut out = match &plan.body {
            nvp_core::strokeopts::Body::Polygons(polys) => to_paths(polys),
            nvp_core::strokeopts::Body::Plain(body) => expand_plain(body, &centred, plan.width),
        };
        out.extend(to_paths(&plan.arrows));
        return out;
    }
    expand_plain(&paths, style, style.width)
}

/// The outline of an ordinary line of width `width` along `paths`.
fn expand_plain(paths: &[SubPath], style: &StrokeStyle, width: f32) -> Vec<SubPath> {
    let paths = paths.to_vec();
    let data = VectorData {
        paths,
        ..VectorData::default()
    };
    let Some(path) = crate::render::skia_path(&data, (0.0, 0.0)) else {
        return Vec::new();
    };
    let stroke = sk::Stroke {
        width: width.min(100_000.0),
        miter_limit: if style.miter_limit.is_finite() {
            style.miter_limit.clamp(1.0, 100.0)
        } else {
            4.0
        },
        line_cap: match style.cap {
            LineCap::Butt => sk::LineCap::Butt,
            LineCap::Round => sk::LineCap::Round,
            LineCap::Square => sk::LineCap::Square,
        },
        line_join: match style.join {
            LineJoin::Miter => sk::LineJoin::Miter,
            LineJoin::Round => sk::LineJoin::Round,
            LineJoin::Bevel => sk::LineJoin::Bevel,
        },
        dash: if style.dash.is_empty() {
            None
        } else {
            let mut d: Vec<f32> = style
                .dash
                .iter()
                .map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 })
                .collect();
            if d.len() % 2 == 1 {
                d.extend(d.clone());
            }
            sk::StrokeDash::new(d, 0.0)
        },
    };
    let path = match &stroke.dash {
        Some(d) => match path.dash(d, 4.0) {
            Some(p) => p,
            None => return Vec::new(),
        },
        None => path,
    };
    match path.stroke(&stroke, 4.0) {
        Some(outline) => skia_to_paths(&outline),
        None => Vec::new(),
    }
}

// --------------------------------------------------------- selections of nodes

/// Moves the listed nodes together with their handles.
pub fn move_nodes(paths: &mut [SubPath], sel: &[NodeRef], dx: f32, dy: f32) {
    if !dx.is_finite() || !dy.is_finite() {
        return;
    }
    for &(pi, ni) in sel {
        if let Some(n) = paths.get_mut(pi).and_then(|p| p.nodes.get_mut(ni)) {
            n.x += dx;
            n.y += dy;
            n.h_in = n.h_in.map(|h| (h.0 + dx, h.1 + dy));
            n.h_out = n.h_out.map(|h| (h.0 + dx, h.1 + dy));
        }
    }
}

/// Where to line the nodes up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
    Top,
    Middle,
    Bottom,
}

fn valid_sel(paths: &[SubPath], sel: &[NodeRef]) -> Vec<NodeRef> {
    let mut v: Vec<NodeRef> = sel
        .iter()
        .copied()
        .filter(|&(p, n)| paths.get(p).is_some_and(|p| n < p.nodes.len()))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Lines up two or more nodes on the edge or middle of the box around them (handles go along).
pub fn align_nodes(paths: &mut [SubPath], sel: &[NodeRef], how: Align) -> bool {
    let sel = valid_sel(paths, sel);
    if sel.len() < 2 {
        return false;
    }
    let pts: Vec<P> = sel.iter().map(|&(p, n)| pos(&paths[p].nodes[n])).collect();
    if !pts.iter().all(|&p| finite(p)) {
        return false;
    }
    let (x0, x1) = pts
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
    let (y0, y1) = pts
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
    for (k, &r) in sel.iter().enumerate() {
        let (x, y) = pts[k];
        let (dx, dy) = match how {
            Align::Left => (x0 - x, 0.0),
            Align::Centre => ((x0 + x1) / 2.0 - x, 0.0),
            Align::Right => (x1 - x, 0.0),
            Align::Top => (0.0, y0 - y),
            Align::Middle => (0.0, (y0 + y1) / 2.0 - y),
            Align::Bottom => (0.0, y1 - y),
        };
        move_nodes(paths, &[r], dx, dy);
    }
    true
}

/// Spaces three or more nodes evenly between the outermost two along one axis.
pub fn distribute_nodes(paths: &mut [SubPath], sel: &[NodeRef], horizontal: bool) -> bool {
    let sel = valid_sel(paths, sel);
    if sel.len() < 3 {
        return false;
    }
    let key = |paths: &[SubPath], r: NodeRef| {
        let n = &paths[r.0].nodes[r.1];
        if horizontal { n.x } else { n.y }
    };
    let mut order = sel;
    if !order.iter().all(|&r| key(paths, r).is_finite()) {
        return false;
    }
    order.sort_by(|&a, &b| key(paths, a).total_cmp(&key(paths, b)));
    let (lo, hi) = (key(paths, order[0]), key(paths, order[order.len() - 1]));
    let step = (hi - lo) / (order.len() - 1) as f32;
    for (k, &r) in order.iter().enumerate() {
        let want = lo + step * k as f32;
        let d = want - key(paths, r);
        if horizontal {
            move_nodes(paths, &[r], d, 0.0);
        } else {
            move_nodes(paths, &[r], 0.0, d);
        }
    }
    true
}

// ----------------------------------------------------------------- one entry point

/// An operation on the paths of a shape, shared by the Node tool and the agent commands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathOp {
    /// Join two selected end nodes (or close a path whose two ends are selected).
    Join { average: bool },
    /// Break paths at the selected nodes.
    Break,
    /// Delete the selected nodes and keep the shape.
    DeleteNodes,
    /// Change the selected nodes' kind.
    Kind(NodeKind),
    /// Fresh smooth handles on the selected nodes (all nodes when none is selected).
    SmoothHandles,
    /// Fewer nodes within the tolerance, for the paths of the selected nodes (all paths when
    /// none is selected).
    Simplify { tolerance: f32 },
    /// Like `Simplify`, with the angle above which a corner is kept.
    SimplifyWith { tolerance: f32, corner_degrees: f32 },
    /// Turn the paths of the selected nodes (all paths when none) round.
    Reverse,
    /// Offset the paths of the selected nodes (all paths when none).
    Offset { distance: f32, join: OffsetJoin },
    /// A copy of each open path among the chosen paths, moved sideways (the original stays);
    /// closed paths are skipped.
    OffsetSide { distance: f32, join: OffsetJoin },
    /// Move the selected nodes (two or more) to their mean position.
    Average(AverageAxis),
    /// Hide (or show again) the stroke of every segment between two selected neighbouring
    /// nodes. The path, its fill and its nodes stay as they are.
    EdgeStroke { hidden: bool },
}

/// The segments `(path, segment)` that lie between two selected neighbouring nodes.
pub fn selected_segments(paths: &[SubPath], sel: &[NodeRef]) -> Vec<NodeRef> {
    let mut out = Vec::new();
    for (pi, p) in paths.iter().enumerate() {
        let n = p.nodes.len();
        let picked = |i: usize| sel.contains(&(pi, i));
        for s in 0..p.segment_count() {
            if picked(s) && picked((s + 1) % n) {
                out.push((pi, s));
            }
        }
    }
    out
}

/// Hides or shows the stroke of the segments between selected neighbouring nodes. Returns how
/// many segments changed.
pub fn set_edges_hidden(paths: &mut [SubPath], sel: &[NodeRef], hidden: bool) -> usize {
    let mut done = 0;
    for (pi, s) in selected_segments(paths, sel) {
        if paths[pi].edge_hidden(s) != hidden {
            paths[pi].set_edge_hidden(s, hidden);
            done += 1;
        }
    }
    done
}

/// Runs `op` on `paths` with the selected nodes `sel`. Returns how many nodes or paths were
/// changed, or why nothing was done.
pub fn apply_op(
    paths: &mut Vec<SubPath>,
    op: &PathOp,
    sel: &[NodeRef],
) -> Result<usize, &'static str> {
    let sel = valid_sel(paths, sel);
    let touched_paths = |paths: &[SubPath]| -> Vec<usize> {
        if sel.is_empty() {
            (0..paths.len()).collect()
        } else {
            let mut v: Vec<usize> = sel.iter().map(|r| r.0).collect();
            v.dedup();
            v
        }
    };
    match *op {
        PathOp::Join { average } => {
            if sel.len() != 2 {
                return Err("select exactly two end nodes of open paths to join");
            }
            if join_paths(paths, sel[0], sel[1], average) {
                Ok(1)
            } else {
                Err("the two nodes are not ends of open paths that can be joined")
            }
        }
        PathOp::Break => {
            if sel.is_empty() {
                return Err("select the nodes to break at");
            }
            let mut done = 0;
            for &(pi, ni) in sel.iter().rev() {
                if let Some(parts) = break_at(&paths[pi], ni) {
                    paths.splice(pi..=pi, parts);
                    done += 1;
                }
            }
            if done == 0 {
                Err("nothing to break: the ends of an open path cannot be broken")
            } else {
                Ok(done)
            }
        }
        PathOp::DeleteNodes => {
            if sel.is_empty() {
                return Err("select the nodes to delete");
            }
            let mut by_path: Vec<(usize, Vec<usize>)> = Vec::new();
            for &(pi, ni) in &sel {
                match by_path.last_mut() {
                    Some((p, v)) if *p == pi => v.push(ni),
                    _ => by_path.push((pi, vec![ni])),
                }
            }
            let mut done = 0;
            for (pi, nodes) in by_path.into_iter().rev() {
                done += nodes.len();
                if !delete_nodes(&mut paths[pi], &nodes) {
                    paths.remove(pi);
                }
            }
            Ok(done)
        }
        PathOp::Kind(kind) => {
            if sel.is_empty() {
                return Err("select the nodes to change");
            }
            let done = sel
                .iter()
                .filter(|&&(pi, ni)| set_node_kind(&mut paths[pi], ni, kind))
                .count();
            if done == 0 {
                Err("no node changed (the ends of an open path cannot be made smooth)")
            } else {
                Ok(done)
            }
        }
        PathOp::SmoothHandles => {
            let mut done = 0;
            if sel.is_empty() {
                for p in paths.iter_mut() {
                    done += smooth_handles(p, &[]);
                }
            } else {
                for &(pi, ni) in &sel {
                    done += smooth_handles(&mut paths[pi], &[ni]);
                }
            }
            if done == 0 {
                Err("no node could be smoothed")
            } else {
                Ok(done)
            }
        }
        PathOp::Simplify { .. } | PathOp::SimplifyWith { .. } => {
            let (tolerance, corner) = match *op {
                PathOp::SimplifyWith {
                    tolerance,
                    corner_degrees,
                } => (tolerance, corner_degrees),
                PathOp::Simplify { tolerance } => (tolerance, DEFAULT_CORNER_DEGREES),
                _ => (1.0, DEFAULT_CORNER_DEGREES),
            };
            let mut done = 0;
            for pi in touched_paths(paths) {
                let new = simplify_path_with(&paths[pi], tolerance, corner);
                if new.nodes.len() < paths[pi].nodes.len() {
                    done += paths[pi].nodes.len() - new.nodes.len();
                    paths[pi] = new;
                }
            }
            if done == 0 {
                Err("the path is already as simple as that tolerance allows")
            } else {
                Ok(done)
            }
        }
        PathOp::Reverse => {
            let list = touched_paths(paths);
            for &pi in &list {
                reverse_path(&mut paths[pi]);
            }
            Ok(list.len())
        }
        PathOp::EdgeStroke { hidden } => {
            if selected_segments(paths, &sel).is_empty() {
                return Err("select two neighbouring nodes of a path");
            }
            Ok(set_edges_hidden(paths, &sel, hidden))
        }
        PathOp::Average(axis) => {
            if average_nodes(paths, &sel, axis) {
                Ok(sel.len())
            } else {
                Err("select two or more nodes to average")
            }
        }
        PathOp::OffsetSide { distance, join } => {
            let list = touched_paths(paths);
            let mut added = Vec::new();
            for pi in list {
                added.extend(offset_open_side(&paths[pi], distance, join));
            }
            if added.is_empty() {
                Err("no open path could be offset (closed paths use the ordinary offset)")
            } else {
                let n = added.len();
                paths.extend(added);
                Ok(n)
            }
        }
        PathOp::Offset { distance, join } => {
            let list = touched_paths(paths);
            let mut done = 0;
            for pi in list.into_iter().rev() {
                let result = offset_path(&paths[pi], distance, join);
                if result.is_empty() {
                    continue;
                }
                done += 1;
                paths.splice(pi..=pi, result);
            }
            if done == 0 {
                Err("the offset gave nothing (the distance is too big for the shape?)")
            } else {
                Ok(done)
            }
        }
    }
}

#[cfg(test)]
mod tests;
