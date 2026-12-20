//! Path morph: a track whose keys are whole shapes (lists of paths), for the outline of a shape
//! layer or the path of a layer's animated mask.
//!
//! Between two keys the paths are blended node by node when they match (the same number of
//! paths, each with the same number of nodes and both open or both closed). Otherwise both
//! sides are made to match first: a missing path becomes a point at the middle of its partner,
//! the path with fewer nodes gets more by splitting its longest segments in the middle (the
//! outline does not change), and a closed path is turned (which node comes first) so that the
//! nodes travel the shortest total way. The progress between keys follows the same easing as
//! a number track (Bezier speed and influence, steps or an analytic shape).

use std::sync::Arc;

use super::curve::{Ease, EaseShape, Interp, Key};
use super::time::Time;
use crate::LayerId;
use crate::vector::{Node, SubPath};

/// Most keys on one shape track.
pub const MAX_SHAPE_KEYS: usize = 2000;
/// Most nodes in one key's shape (all paths together).
pub const MAX_SHAPE_NODES: usize = 20_000;

/// What a shape track animates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShapeTarget {
    /// The paths of a shape layer.
    Path,
    /// The paths of a layer's animated mask (`Layer::mask_shape`).
    Mask,
}

impl ShapeTarget {
    pub fn id(self) -> &'static str {
        match self {
            ShapeTarget::Path => "path",
            ShapeTarget::Mask => "mask_path",
        }
    }

    pub fn parse(s: &str) -> Option<ShapeTarget> {
        match s.trim() {
            "path" | "shape" | "shape/path" => Some(ShapeTarget::Path),
            "mask_path" | "mask" | "mask/path" => Some(ShapeTarget::Mask),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShapeTarget::Path => "Path",
            ShapeTarget::Mask => "Mask Path",
        }
    }
}

/// One key of a shape track.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeKey {
    pub t: Time,
    pub paths: Arc<Vec<SubPath>>,
    pub inn: Interp,
    pub out: Interp,
    pub ease_in: Ease,
    pub ease_out: Ease,
    pub steps: u16,
    pub shape: EaseShape,
}

impl ShapeKey {
    pub fn new(t: Time, paths: Vec<SubPath>) -> ShapeKey {
        ShapeKey {
            t,
            paths: Arc::new(paths),
            inn: Interp::Linear,
            out: Interp::Linear,
            ease_in: Ease::default(),
            ease_out: Ease::default(),
            steps: 0,
            shape: EaseShape::None,
        }
    }

    /// The timing part as a number key of value `v` (to reuse the easing of number tracks).
    fn as_key(&self, v: f64) -> Key {
        let mut k = Key::new(self.t, [v, 0.0, 0.0, 0.0]);
        k.inn = self.inn;
        k.out = self.out;
        k.ease_in = self.ease_in;
        k.ease_out = self.ease_out;
        k.steps = self.steps;
        k.shape = self.shape;
        k
    }

    /// Copies the timing (interpolation, eases, steps, shape) of a number key.
    pub fn set_timing(&mut self, k: &Key) {
        self.inn = k.inn;
        self.out = k.out;
        self.ease_in = k.ease_in;
        self.ease_out = k.ease_out;
        self.steps = k.steps;
        self.shape = k.shape;
    }

    /// The timing as a number key at its time (value 0).
    pub fn timing(&self) -> Key {
        self.as_key(0.0)
    }
}

/// A track of shapes.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeTrack {
    pub layer: LayerId,
    pub target: ShapeTarget,
    /// Sorted by time, never two at the same time.
    pub keys: Vec<ShapeKey>,
    pub enabled: bool,
}

fn fin(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-1.0e6, 1.0e6)
    } else {
        0.0
    }
}

fn clean_paths(paths: &[SubPath]) -> Vec<SubPath> {
    let mut left = MAX_SHAPE_NODES;
    let mut out = Vec::new();
    for p in paths.iter().take(crate::vector::MAX_SUBPATHS) {
        if left == 0 {
            break;
        }
        let nodes: Vec<Node> = p
            .nodes
            .iter()
            .take(left)
            .map(|n| Node {
                x: fin(n.x),
                y: fin(n.y),
                h_in: n.h_in.map(|(x, y)| (fin(x), fin(y))),
                h_out: n.h_out.map(|(x, y)| (fin(x), fin(y))),
                hide_edge: false,
            })
            .collect();
        left -= nodes.len();
        if !nodes.is_empty() {
            out.push(SubPath {
                nodes,
                closed: p.closed,
            });
        }
    }
    out
}

impl ShapeTrack {
    pub fn new(layer: LayerId, target: ShapeTarget) -> ShapeTrack {
        ShapeTrack {
            layer,
            target,
            keys: Vec::new(),
            enabled: true,
        }
    }

    pub fn key_at(&self, t: Time) -> Option<usize> {
        self.keys.binary_search_by(|k| k.t.cmp(&t)).ok()
    }

    /// Sets a key (replacing the shape of a key already at that time, keeping its easing).
    pub fn put(&mut self, t: Time, paths: Vec<SubPath>) -> usize {
        let paths = clean_paths(&paths);
        let t = t.clamped();
        match self.keys.binary_search_by(|k| k.t.cmp(&t)) {
            Ok(i) => {
                self.keys[i].paths = Arc::new(paths);
                i
            }
            Err(i) => {
                if self.keys.len() < MAX_SHAPE_KEYS {
                    self.keys.insert(i, ShapeKey::new(t, paths));
                }
                i.min(self.keys.len().saturating_sub(1))
            }
        }
    }

    /// The track made safe: sorted unique keys, finite coordinates, caps.
    pub fn cleaned(mut self) -> ShapeTrack {
        for k in &mut self.keys {
            k.t = k.t.clamped();
            k.paths = Arc::new(clean_paths(&k.paths));
            k.ease_in = k.ease_in.cleaned();
            k.ease_out = k.ease_out.cleaned();
            k.steps = k.steps.min(1000);
            k.shape = k.shape.cleaned();
        }
        self.keys.sort_by_key(|k| k.t);
        self.keys.dedup_by_key(|k| k.t);
        self.keys.truncate(MAX_SHAPE_KEYS);
        self
    }

    /// The shape at `t` written into `out` (cleared first). False for a track without keys.
    pub fn eval_into(&self, t: Time, out: &mut Vec<SubPath>) -> bool {
        out.clear();
        let Some(first) = self.keys.first() else {
            return false;
        };
        if self.keys.len() == 1 || t <= first.t {
            out.extend(first.paths.iter().cloned());
            return true;
        }
        let last = &self.keys[self.keys.len() - 1];
        if t >= last.t {
            out.extend(last.paths.iter().cloned());
            return true;
        }
        let i = self.keys.partition_point(|k| k.t <= t) - 1;
        let (a, b) = (&self.keys[i], &self.keys[i + 1]);
        // The progress from the easing of an equivalent 0 -> 1 number track.
        let keys = [a.as_key(0.0), b.as_key(1.0)];
        let p = super::curve::evaluate(&keys, t, 1, false).map_or(0.0, |v| v[0]);
        blend_into(&a.paths, &b.paths, p as f32, out);
        true
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_p(a: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    (lerp(a.0, b.0, t), lerp(a.1, b.1, t))
}

fn handle_in(n: &Node) -> (f32, f32) {
    n.h_in.unwrap_or((n.x, n.y))
}

fn handle_out(n: &Node) -> (f32, f32) {
    n.h_out.unwrap_or((n.x, n.y))
}

/// Blends two nodes.
fn blend_node(a: &Node, b: &Node, t: f32) -> Node {
    let (x, y) = lerp_p((a.x, a.y), (b.x, b.y), t);
    Node {
        x,
        y,
        h_in: (a.h_in.is_some() || b.h_in.is_some()).then(|| lerp_p(handle_in(a), handle_in(b), t)),
        h_out: (a.h_out.is_some() || b.h_out.is_some())
            .then(|| lerp_p(handle_out(a), handle_out(b), t)),
        hide_edge: if t < 0.5 { a.hide_edge } else { b.hide_edge },
    }
}

/// Whether two shapes can be blended node by node as they are.
pub fn compatible(a: &[SubPath], b: &[SubPath]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(p, q)| p.nodes.len() == q.nodes.len() && p.closed == q.closed)
}

/// The shape `t` of the way (0..=1, may pass the ends a little) from `a` to `b`, into `out`.
pub fn blend_into(a: &[SubPath], b: &[SubPath], t: f32, out: &mut Vec<SubPath>) {
    out.clear();
    if t <= 0.0 && compatible(a, b) || a.is_empty() && b.is_empty() {
        out.extend(a.iter().cloned());
        return;
    }
    let n = a.len().max(b.len());
    for i in 0..n {
        let (pa, pb) = match (a.get(i), b.get(i)) {
            (Some(p), Some(q)) => (p.clone(), q.clone()),
            (Some(p), None) => (p.clone(), point_of(p)),
            (None, Some(q)) => (point_of(q), q.clone()),
            (None, None) => continue,
        };
        let (pa, pb) = matched(pa, pb);
        let closed = if t < 0.5 { pa.closed } else { pb.closed };
        out.push(SubPath {
            nodes: pa
                .nodes
                .iter()
                .zip(&pb.nodes)
                .map(|(x, y)| blend_node(x, y, t))
                .collect(),
            closed,
        });
    }
}

/// A path shrunk to the middle of `p` (as many nodes as `p`, all at that point).
fn point_of(p: &SubPath) -> SubPath {
    let n = p.nodes.len().max(1) as f32;
    let (sx, sy) = p
        .nodes
        .iter()
        .fold((0.0, 0.0), |(x, y), q| (x + q.x, y + q.y));
    let c = Node::corner(sx / n, sy / n);
    SubPath {
        nodes: vec![c; p.nodes.len().max(1)],
        closed: p.closed,
    }
}

/// Two paths with the same number of nodes (the outlines unchanged), the closed one turned to
/// fit.
fn matched(mut a: SubPath, mut b: SubPath) -> (SubPath, SubPath) {
    let n = a.nodes.len().max(b.nodes.len()).max(1);
    grow_to(&mut a, n);
    grow_to(&mut b, n);
    if a.closed && b.closed && n <= 256 {
        turn_to_fit(&a, &mut b);
    }
    (a, b)
}

fn seg_points(a: &Node, b: &Node) -> [(f32, f32); 4] {
    [(a.x, a.y), handle_out(a), handle_in(b), (b.x, b.y)]
}

fn seg_rough_len(a: &Node, b: &Node) -> f32 {
    let p = seg_points(a, b);
    let d = |u: (f32, f32), v: (f32, f32)| (u.0 - v.0).hypot(u.1 - v.1);
    d(p[0], p[1]) + d(p[1], p[2]) + d(p[2], p[3])
}

/// Adds nodes to `p` until it has `n`, each time splitting its longest segment in the middle.
fn grow_to(p: &mut SubPath, n: usize) {
    if p.nodes.is_empty() {
        p.nodes.push(Node::corner(0.0, 0.0));
    }
    while p.nodes.len() < n {
        let m = p.nodes.len();
        let segs = if p.closed { m } else { m - 1 };
        if segs == 0 {
            let last = p.nodes[m - 1];
            p.nodes.push(Node::corner(last.x, last.y));
            continue;
        }
        let (mut best, mut len) = (0, -1.0f32);
        for i in 0..segs {
            let l = seg_rough_len(&p.nodes[i], &p.nodes[(i + 1) % m]);
            if l > len {
                best = i;
                len = l;
            }
        }
        let j = (best + 1) % m;
        let (a, b) = (p.nodes[best], p.nodes[j]);
        let [p0, c1, c2, p3] = seg_points(&a, &b);
        let curved = a.h_out.is_some() || b.h_in.is_some();
        let q0 = lerp_p(p0, c1, 0.5);
        let q1 = lerp_p(c1, c2, 0.5);
        let q2 = lerp_p(c2, p3, 0.5);
        let r0 = lerp_p(q0, q1, 0.5);
        let r1 = lerp_p(q1, q2, 0.5);
        let mid = lerp_p(r0, r1, 0.5);
        let new = Node {
            x: mid.0,
            y: mid.1,
            h_in: curved.then_some(r0),
            h_out: curved.then_some(r1),
            hide_edge: a.hide_edge,
        };
        if curved {
            p.nodes[best].h_out = Some(q0);
            p.nodes[j].h_in = Some(q2);
        }
        p.nodes.insert(best + 1, new);
    }
}

/// Turns the nodes of closed path `b` (which node comes first) so they lie closest to `a`'s.
fn turn_to_fit(a: &SubPath, b: &mut SubPath) {
    let n = b.nodes.len();
    if n < 2 {
        return;
    }
    let cost = |shift: usize| -> f32 {
        (0..n)
            .map(|i| {
                let (p, q) = (&a.nodes[i], &b.nodes[(i + shift) % n]);
                (p.x - q.x).powi(2) + (p.y - q.y).powi(2)
            })
            .sum()
    };
    let best = (0..n)
        .min_by(|&x, &y| cost(x).total_cmp(&cost(y)))
        .unwrap_or(0);
    if best != 0 {
        b.nodes.rotate_left(best);
    }
}
