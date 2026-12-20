//! Character rigs: puppet pins that bend a layer's picture, and bones.
//!
//! PUPPET. A puppet (`Layer::puppet`) is a triangle mesh laid over the visible part of a pixel
//! layer (`Puppet::build`: a grid of square cells, a cell kept when any of its pixels shows, two
//! triangles per cell) plus pins. A pin has a rest point on the picture and a place it is
//! pulled to (`PuppetPin::pos`, animatable as `Prop::PinPos`). The mesh follows the pins by the
//! rigid moving-least-squares deformation of Schaefer, McPhail and Warren ("Image deformation
//! using moving least squares", 2006): every mesh point gets the rotation and move that best
//! carries the nearby pins' rest points onto their places, so the picture bends without shearing.
//! A pin's stiffness weighs it, a pin's radius (0 = everywhere) limits how far it reaches.
//! The bent mesh is written as a triangle warp (`WarpKind::Triangles`), which every renderer
//! already draws; the layer's pixels never change.
//!
//! BONES. A bone is a group layer with a `Bone` record: its own space has the joint at (0, 0)
//! and the bone along +x for `length` pixels. Forward kinematics is the ordinary group
//! transform (turning a bone turns everything inside it, child bones too). A bone whose parent
//! is a bone may have two-bone inverse kinematics (`Ik`): the pair is turned so that its tip
//! reaches a target (solved by the law of cosines). A pin may follow a bone, and a puppet may be
//! skinned to bones (`Skin`): each mesh point follows up to four bones by weights made from the
//! distance to each bone (linear blend skinning).
//!
//! `Document::resolve_rigs` applies all of it; `anim::pose` calls it last, and editors call it
//! after changes. It writes only what changes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::{LayerId, LayerKind};
use crate::transform::Transform;
use crate::warp::{Warp, WarpKind};

/// Most pins on one puppet.
pub const MAX_PINS: usize = 1000;
/// Most bones a skin follows.
pub const MAX_SKIN_BONES: usize = 64;
/// Smallest and largest mesh cell (pixels).
pub const MIN_CELL: u32 = 2;
pub const MAX_CELL: u32 = 512;
/// Most triangles a puppet mesh has (finer meshes get larger cells).
pub const MAX_PUPPET_TRIANGLES: usize = 40_000;
/// Longest bone (pixels).
pub const MAX_BONE_LENGTH: f32 = 100_000.0;
const LIMIT: f32 = 1_000_000.0;

fn fin(v: f32, or: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-LIMIT, LIMIT)
    } else {
        or
    }
}

/// One puppet pin (coordinates in the layer's own pixel grid).
#[derive(Clone, Debug, PartialEq)]
pub struct PuppetPin {
    /// Stable id (animation tracks refer to it), unique in the puppet.
    pub id: u16,
    /// Where the pin sits on the picture at rest.
    pub rest: [f32; 2],
    /// Where it is pulled to now (ignored while it follows a bone).
    pub pos: [f32; 2],
    /// Weight of the pin against the others, 0.05..=20 (1 = normal).
    pub stiffness: f32,
    /// How far the pin reaches, pixels; 0 = the whole mesh.
    pub radius: f32,
    /// The bone the pin follows, and that bone's place on the canvas when the pin was bound.
    pub bone: Option<(LayerId, Transform)>,
}

impl PuppetPin {
    pub fn new(id: u16, at: [f32; 2]) -> Self {
        PuppetPin {
            id,
            rest: at,
            pos: at,
            stiffness: 1.0,
            radius: 0.0,
            bone: None,
        }
    }

    fn cleaned(mut self) -> Self {
        self.rest = self.rest.map(|v| fin(v, 0.0));
        self.pos = [
            fin(self.pos[0], self.rest[0]),
            fin(self.pos[1], self.rest[1]),
        ];
        self.stiffness = if self.stiffness.is_finite() {
            self.stiffness.clamp(0.05, 20.0)
        } else {
            1.0
        };
        self.radius = if self.radius.is_finite() {
            self.radius.clamp(0.0, LIMIT)
        } else {
            0.0
        };
        if let Some((_, t)) = &mut self.bone
            && t.inverse().is_none()
        {
            self.bone = None;
        }
        self
    }
}

/// Skinning of the mesh to bones.
#[derive(Clone, Debug, PartialEq)]
pub struct Skin {
    pub bones: Vec<LayerId>,
    /// Each bone's place on the canvas when the skin was made.
    pub bind: Vec<Transform>,
    /// Per mesh point: up to four (bone index, weight), weights summing to 1.
    pub weights: Vec<[(u16, f32); 4]>,
}

/// A cell that remembers the last key a puppet was solved for (not part of equality).
#[derive(Debug, Default)]
pub struct SolveKey(AtomicU64);

impl Clone for SolveKey {
    fn clone(&self) -> Self {
        SolveKey(AtomicU64::new(self.0.load(Ordering::Relaxed)))
    }
}

impl PartialEq for SolveKey {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// A puppet: the mesh and its pins.
#[derive(Clone, Debug, PartialEq)]
pub struct Puppet {
    /// The part of the layer's pixels the mesh covers: x, y, width, height.
    pub src: [i32; 4],
    /// Side of a mesh cell, pixels.
    pub cell: u32,
    /// Mesh points at rest (layer pixels).
    pub rest: Arc<Vec<[f32; 2]>>,
    pub tris: Arc<Vec<[u32; 3]>>,
    pub pins: Vec<PuppetPin>,
    pub skin: Option<Skin>,
    /// The layer's place on the canvas when bones were bound (pins or skin).
    pub bind_layer: Transform,
    pub(crate) solved: SolveKey,
}

impl Puppet {
    /// A mesh over the part of `src` where `alpha(x, y)` (layer pixels) shows, cells of `cell`
    /// pixels. `None` when nothing shows.
    pub fn build(src: [i32; 4], cell: u32, alpha: impl Fn(i32, i32) -> u8) -> Option<Puppet> {
        let [x0, y0, w, h] = src;
        if w < 1 || h < 1 {
            return None;
        }
        // Make the cell large enough to stay under the triangle cap.
        let mut cell = cell.clamp(MIN_CELL, MAX_CELL);
        loop {
            let cols = (w as u64).div_ceil(cell as u64);
            let rows = (h as u64).div_ceil(cell as u64);
            if cols * rows * 2 <= MAX_PUPPET_TRIANGLES as u64 || cell >= MAX_CELL {
                break;
            }
            cell = (cell * 2).min(MAX_CELL);
        }
        let cols = (w as u32).div_ceil(cell);
        let rows = (h as u32).div_ceil(cell);
        let stride = (cell / 4).max(1) as i32;
        let mut keep = vec![false; (cols * rows) as usize];
        for j in 0..rows {
            for i in 0..cols {
                let cx0 = x0 + (i * cell) as i32;
                let cy0 = y0 + (j * cell) as i32;
                let cx1 = (cx0 + cell as i32).min(x0 + w);
                let cy1 = (cy0 + cell as i32).min(y0 + h);
                let mut any = false;
                let mut y = cy0;
                'cell: while y < cy1 {
                    let mut x = cx0;
                    while x < cx1 {
                        if alpha(x, y) > 8 {
                            any = true;
                            break 'cell;
                        }
                        x += stride;
                    }
                    y += stride;
                }
                // Also look at the last row and column of the cell (thin edges).
                if !any {
                    for x in cx0..cx1 {
                        if alpha(x, cy1 - 1) > 8 {
                            any = true;
                            break;
                        }
                    }
                    for y in cy0..cy1 {
                        if !any && alpha(cx1 - 1, y) > 8 {
                            any = true;
                        }
                    }
                }
                keep[(j * cols + i) as usize] = any;
            }
        }
        let mut index = vec![u32::MAX; ((cols + 1) * (rows + 1)) as usize];
        let mut rest = Vec::new();
        let mut tris = Vec::new();
        let mut point = |gi: u32, gj: u32, rest: &mut Vec<[f32; 2]>| -> u32 {
            let k = (gj * (cols + 1) + gi) as usize;
            if index[k] == u32::MAX {
                index[k] = rest.len() as u32;
                rest.push([
                    (x0 as f32 + (gi * cell) as f32).min((x0 + w) as f32),
                    (y0 as f32 + (gj * cell) as f32).min((y0 + h) as f32),
                ]);
            }
            index[k]
        };
        for j in 0..rows {
            for i in 0..cols {
                if !keep[(j * cols + i) as usize] {
                    continue;
                }
                let a = point(i, j, &mut rest);
                let b = point(i + 1, j, &mut rest);
                let c = point(i + 1, j + 1, &mut rest);
                let d = point(i, j + 1, &mut rest);
                // Alternate the diagonal so that the mesh bends the same way in every direction.
                if (i + j) % 2 == 0 {
                    tris.push([a, b, c]);
                    tris.push([a, c, d]);
                } else {
                    tris.push([a, b, d]);
                    tris.push([b, c, d]);
                }
            }
        }
        if tris.is_empty() {
            return None;
        }
        Some(Puppet {
            src,
            cell,
            rest: Arc::new(rest),
            tris: Arc::new(tris),
            pins: Vec::new(),
            skin: None,
            bind_layer: Transform::IDENTITY,
            solved: SolveKey::default(),
        })
    }

    /// The puppet made safe: mesh indices in range, finite points, caps on pins and skin.
    pub fn sanitize(&mut self) -> bool {
        let [_, _, w, h] = self.src;
        if w < 1 || h < 1 || self.rest.is_empty() || self.tris.is_empty() {
            return false;
        }
        if self.rest.len() > crate::warp::MAX_TRIANGLE_POINTS
            || self.tris.len() > MAX_PUPPET_TRIANGLES
            || self
                .rest
                .iter()
                .flatten()
                .any(|v| !v.is_finite() || v.abs() > LIMIT)
            || self
                .tris
                .iter()
                .flatten()
                .any(|&i| i as usize >= self.rest.len())
        {
            return false;
        }
        self.cell = self.cell.clamp(MIN_CELL, MAX_CELL);
        self.pins.truncate(MAX_PINS);
        self.pins = std::mem::take(&mut self.pins)
            .into_iter()
            .map(PuppetPin::cleaned)
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        self.pins.retain(|p| seen.insert(p.id));
        if self.bind_layer.inverse().is_none() {
            self.bind_layer = Transform::IDENTITY;
        }
        if let Some(s) = &self.skin {
            let n = self.rest.len();
            let ok = !s.bones.is_empty()
                && s.bones.len() <= MAX_SKIN_BONES
                && s.bind.len() == s.bones.len()
                && s.weights.len() == n
                && s.bind.iter().all(|t| t.inverse().is_some())
                && s.weights.iter().flatten().all(|&(b, w)| {
                    (b as usize) < s.bones.len() && w.is_finite() && (0.0..=1.0).contains(&w)
                });
            if !ok {
                self.skin = None;
            }
        }
        true
    }

    /// The next free pin id.
    pub fn next_pin_id(&self) -> Option<u16> {
        if self.pins.len() >= MAX_PINS {
            return None;
        }
        (0..=u16::MAX).find(|i| self.pins.iter().all(|p| p.id != *i))
    }

    pub fn pin(&self, id: u16) -> Option<&PuppetPin> {
        self.pins.iter().find(|p| p.id == id)
    }

    pub fn pin_mut(&mut self, id: u16) -> Option<&mut PuppetPin> {
        self.pins.iter_mut().find(|p| p.id == id)
    }

    /// The mesh point nearest to `p` and its distance.
    pub fn nearest_point(&self, p: [f32; 2]) -> Option<(usize, f32)> {
        self.rest
            .iter()
            .enumerate()
            .map(|(i, q)| (i, (q[0] - p[0]).hypot(q[1] - p[1])))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Whether `p` (layer pixels) lies on the mesh at rest.
    pub fn covers(&self, p: [f32; 2]) -> bool {
        self.tris.iter().any(|t| {
            let [a, b, c] = t.map(|i| self.rest[i as usize]);
            in_triangle(p, a, b, c)
        })
    }
}

fn in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let e =
        |u: [f32; 2], v: [f32; 2]| (v[0] - u[0]) * (p[1] - u[1]) - (v[1] - u[1]) * (p[0] - u[0]);
    let (d0, d1, d2) = (e(a, b), e(b, c), e(c, a));
    (d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0) || (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0)
}

/// Rigid moving-least-squares deformation of `points` by pins that carry `from[i]` to `to[i]`
/// with weights `strength[i]` and reaches `radius[i]` (0 = everywhere). Writes `out`.
///
/// Weights are `strength / |from - v|^2`; with a radius they also fade as `exp(-(d/r)^2)` and
/// where every pin has a radius the result is mixed towards the point at rest by the strongest
/// fade (so a point beyond every pin's reach stays where it is).
pub fn mls_rigid(
    points: &[[f32; 2]],
    from: &[[f32; 2]],
    to: &[[f32; 2]],
    strength: &[f32],
    radius: &[f32],
    out: &mut Vec<[f32; 2]>,
) {
    out.clear();
    let n = from
        .len()
        .min(to.len())
        .min(strength.len())
        .min(radius.len());
    if n == 0 {
        out.extend_from_slice(points);
        return;
    }
    if n == 1 {
        let (dx, dy) = (to[0][0] - from[0][0], to[0][1] - from[0][1]);
        for &v in points {
            let f = falloff(v, from[0], radius[0]);
            out.push([v[0] + dx * f, v[1] + dy * f]);
        }
        return;
    }
    let all_local = radius[..n].iter().all(|&r| r > 0.0);
    for &v in points {
        let (vx, vy) = (v[0] as f64, v[1] as f64);
        let mut ws = 0.0f64;
        let (mut px, mut py, mut qx, mut qy) = (0.0f64, 0.0, 0.0, 0.0);
        let mut snap = None;
        let mut reach = 0.0f64;
        for i in 0..n {
            let (fx, fy) = (from[i][0] as f64, from[i][1] as f64);
            let d2 = (fx - vx).powi(2) + (fy - vy).powi(2);
            if d2 < 1e-10 {
                snap = Some(i);
                break;
            }
            let mut w = strength[i] as f64 / d2;
            if radius[i] > 0.0 {
                let f = (-d2 / (radius[i] as f64).powi(2)).exp();
                w *= f + 1e-9;
                reach = reach.max(f);
            } else {
                reach = 1.0;
            }
            ws += w;
            px += w * fx;
            py += w * fy;
            qx += w * to[i][0] as f64;
            qy += w * to[i][1] as f64;
        }
        if let Some(i) = snap {
            out.push(to[i]);
            continue;
        }
        if ws <= 0.0 || !ws.is_finite() {
            out.push(v);
            continue;
        }
        let (px, py, qx, qy) = (px / ws, py / ws, qx / ws, qy / ws);
        // Sums of the rotation fit: mu1 = sum w (q^ . p^), mu2 = sum w (q^ x p^).
        let (mut a, mut b) = (0.0f64, 0.0f64);
        for i in 0..n {
            let (fx, fy) = (from[i][0] as f64, from[i][1] as f64);
            let d2 = (fx - vx).powi(2) + (fy - vy).powi(2);
            let mut w = strength[i] as f64 / d2;
            if radius[i] > 0.0 {
                w *= (-d2 / (radius[i] as f64).powi(2)).exp() + 1e-9;
            }
            let (hx, hy) = (fx - px, fy - py);
            let (gx, gy) = (to[i][0] as f64 - qx, to[i][1] as f64 - qy);
            a += w * (gx * hx + gy * hy);
            b += w * (gy * hx - gx * hy);
        }
        let len = a.hypot(b);
        let (c, s) = if len > 1e-12 {
            (a / len, b / len)
        } else {
            (1.0, 0.0)
        };
        let (dx, dy) = (vx - px, vy - py);
        let mut r = [qx + c * dx - s * dy, qy + s * dx + c * dy];
        if all_local {
            r[0] = vx + (r[0] - vx) * reach;
            r[1] = vy + (r[1] - vy) * reach;
        }
        out.push([r[0] as f32, r[1] as f32]);
    }
}

fn falloff(v: [f32; 2], p: [f32; 2], r: f32) -> f32 {
    if r <= 0.0 {
        return 1.0;
    }
    let d2 = (v[0] - p[0]).powi(2) + (v[1] - p[1]).powi(2);
    (-d2 / (r * r)).exp()
}

/// A bone: a group layer whose own space has the joint at (0, 0) and the bone along +x.
#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    pub length: f32,
    pub ik: Option<Ik>,
}

/// Two-bone inverse kinematics on a bone whose parent is a bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ik {
    /// Where the tip should be, on the canvas.
    pub target: [f32; 2],
    /// Which way the middle joint bends (true = clockwise on screen).
    pub bend: bool,
    pub enabled: bool,
}

impl Bone {
    pub fn new(length: f32) -> Self {
        Bone { length, ik: None }.cleaned()
    }

    pub fn cleaned(mut self) -> Self {
        self.length = if self.length.is_finite() {
            self.length.clamp(0.0, MAX_BONE_LENGTH)
        } else {
            0.0
        };
        if let Some(ik) = &mut self.ik {
            ik.target = ik.target.map(|v| fin(v, 0.0));
        }
        self
    }
}

/// The world map of a bone, and its head and tip on the canvas.
fn bone_ends(doc: &Document, id: LayerId) -> Option<(Transform, [f32; 2], [f32; 2])> {
    let b = doc.layer(id)?.bone.as_deref()?;
    let e = doc.effective_transform(id);
    let h = e.apply((0.0, 0.0));
    let t = e.apply((b.length, 0.0));
    Some((e, [h.0, h.1], [t.0, t.1]))
}

/// Turns layer `id` about its own (0, 0) by `deg` degrees on the canvas; true when it changed.
fn turn_bone(doc: &mut Document, id: LayerId, deg: f32) -> bool {
    if !deg.is_finite() || deg.abs() < 1e-4 {
        return false;
    }
    let Some(l) = doc.layer(id) else {
        return false;
    };
    // A mirrored parent turns the other way on the canvas.
    let parent = l
        .parent
        .map_or(Transform::IDENTITY, |p| doc.effective_transform(p));
    let deg = if parent.determinant() < 0.0 {
        -deg
    } else {
        deg
    };
    let t = l.transform;
    let pivot = t.apply((0.0, 0.0));
    let nt = t.then(Transform::rotate_about(deg, pivot));
    if let Some(l) = doc.layer_mut(id) {
        l.transform = nt;
    }
    true
}

fn wrap_deg(d: f32) -> f32 {
    let mut d = d % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    d
}

/// Solves the two-bone IK of bone `end` (with its parent bone); true when anything turned.
fn solve_ik(doc: &mut Document, end: LayerId, ik: Ik) -> bool {
    let Some(upper) = doc.layer(end).and_then(|l| l.parent) else {
        return false;
    };
    if doc.layer(upper).and_then(|l| l.bone.as_ref()).is_none() {
        return false;
    }
    let (Some((_, ha, _)), Some((_, hb, tb))) = (bone_ends(doc, upper), bone_ends(doc, end)) else {
        return false;
    };
    let d = |p: [f32; 2], q: [f32; 2]| (q[0] - p[0]).hypot(q[1] - p[1]);
    let (l1, l2) = (d(ha, hb), d(hb, tb));
    if l1 < 1e-3 || l2 < 1e-3 {
        return false;
    }
    let t = ik.target;
    let dist = d(ha, t)
        .clamp((l1 - l2).abs() + 1e-3, l1 + l2 - 1e-3)
        .max(1e-3);
    let base = (t[1] - ha[1]).atan2(t[0] - ha[0]);
    let cos_a = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let alpha = cos_a.acos();
    let ang_a = base + if ik.bend { alpha } else { -alpha };
    let cur_a = (hb[1] - ha[1]).atan2(hb[0] - ha[0]);
    let mut changed = turn_bone(doc, upper, wrap_deg((ang_a - cur_a).to_degrees()));
    let Some((_, hb, tb)) = bone_ends(doc, end) else {
        return changed;
    };
    let ang_b = (t[1] - hb[1]).atan2(t[0] - hb[0]);
    let cur_b = (tb[1] - hb[1]).atan2(tb[0] - hb[0]);
    changed |= turn_bone(doc, end, wrap_deg((ang_b - cur_b).to_degrees()));
    changed
}

/// Weights of mesh point `p` (canvas) to bones given by their head and tip: inverse squared
/// distance to each bone segment, the four strongest kept and summed to 1.
pub fn auto_weights(p: [f32; 2], bones: &[([f32; 2], [f32; 2])]) -> [(u16, f32); 4] {
    let mut all: Vec<(u16, f32)> = bones
        .iter()
        .enumerate()
        .map(|(i, (h, t))| {
            let (vx, vy) = (t[0] - h[0], t[1] - h[1]);
            let l2 = vx * vx + vy * vy;
            let u = if l2 > 1e-9 {
                (((p[0] - h[0]) * vx + (p[1] - h[1]) * vy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (cx, cy) = (h[0] + vx * u, h[1] + vy * u);
            let d2 = (p[0] - cx).powi(2) + (p[1] - cy).powi(2);
            (i as u16, 1.0 / (d2 + 1.0).powi(2))
        })
        .collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out = [(0u16, 0.0f32); 4];
    let sum: f32 = all.iter().take(4).map(|x| x.1).sum();
    for (k, w) in all.iter().take(4).enumerate() {
        out[k] = (w.0, if sum > 0.0 { w.1 / sum } else { 0.0 });
    }
    if sum <= 0.0 && !bones.is_empty() {
        out[0] = (0, 1.0);
    }
    out
}

impl Document {
    /// The puppet of a layer.
    pub fn puppet(&self, id: LayerId) -> Option<&Puppet> {
        self.layer(id)?.puppet.as_deref()
    }

    /// The bone record of a layer.
    pub fn bone(&self, id: LayerId) -> Option<&Bone> {
        self.layer(id)?.bone.as_deref()
    }

    /// Whether a bone is turned by inverse kinematics (the end bone of an IK pair or its parent).
    pub fn ik_driven(&self, id: LayerId) -> bool {
        let on = |b: LayerId| {
            self.layer(b)
                .and_then(|l| l.bone.as_ref())
                .and_then(|b| b.ik)
                .is_some_and(|i| i.enabled)
        };
        if on(id) {
            return true;
        }
        self.layer(id)
            .is_some_and(|l| l.bone.is_some() && l.children.iter().any(|&c| on(c)))
    }

    /// Whether any layer has a puppet or a bone with IK.
    pub fn has_rigs(&self) -> bool {
        self.layer_slots().iter().flatten().any(|l| {
            l.puppet.is_some()
                || l.bone
                    .as_ref()
                    .is_some_and(|b| b.ik.is_some_and(|i| i.enabled))
        })
    }

    /// Sets or removes (`None`) the puppet of a pixel layer and shows it at once; returns the
    /// old one. A layer with another warp cannot have a puppet.
    pub fn set_puppet(
        &mut self,
        id: LayerId,
        puppet: Option<Puppet>,
    ) -> Result<Option<Arc<Puppet>>, DocError> {
        let layer = self.layer(id).ok_or(DocError::NoSuchLayer(id))?;
        let puppet = match puppet {
            Some(mut p) => {
                if layer.kind != LayerKind::Pixel {
                    return Err(DocError::Invalid(
                        "only a pixel, shape or text layer can have puppet pins".into(),
                    ));
                }
                if layer.warp.as_ref().is_some_and(|w| !w.is_triangles()) {
                    return Err(DocError::Invalid(
                        "the layer already has a warp; apply or reset it first".into(),
                    ));
                }
                if layer.space.as_ref().is_some_and(|s| !s.is_plain()) {
                    return Err(DocError::Invalid(
                        "a 3D or motion-blurred layer cannot have puppet pins".into(),
                    ));
                }
                if !p.sanitize() {
                    return Err(DocError::Invalid("that puppet cannot be used".into()));
                }
                Some(Arc::new(p))
            }
            None => None,
        };
        let removing = puppet.is_none();
        let l = self.layer_mut(id).ok_or(DocError::NoSuchLayer(id))?;
        let old = std::mem::replace(&mut l.puppet, puppet);
        if removing && l.warp.as_ref().is_some_and(|w| w.is_triangles()) {
            l.warp = None;
        }
        self.solve_puppet(id, true);
        Ok(old)
    }

    /// Sets or removes the bone record of a group; returns the old one.
    pub fn set_bone(&mut self, id: LayerId, bone: Option<Bone>) -> Result<Option<Bone>, DocError> {
        let layer = self.layer(id).ok_or(DocError::NoSuchLayer(id))?;
        if bone.is_some() && layer.kind != LayerKind::Group {
            return Err(DocError::Invalid("only a group can be a bone".into()));
        }
        let l = self.layer_mut(id).ok_or(DocError::NoSuchLayer(id))?;
        let old = std::mem::replace(&mut l.bone, bone.map(|b| Box::new(b.cleaned())));
        self.resolve_rigs();
        Ok(old.map(|b| *b))
    }

    /// Applies inverse kinematics and bends every puppet to its pins and bones. Writes only
    /// what changes; returns how many layers changed.
    pub fn resolve_rigs(&mut self) -> usize {
        let mut n = 0;
        let iks: Vec<(LayerId, Ik)> = self
            .walk()
            .into_iter()
            .filter_map(|id| {
                let ik = self.layer(id)?.bone.as_ref()?.ik?;
                ik.enabled.then_some((id, ik))
            })
            .collect();
        for (id, ik) in iks {
            if solve_ik(self, id, ik) {
                n += 1;
            }
        }
        let puppets: Vec<LayerId> = self
            .layer_slots()
            .iter()
            .flatten()
            .filter(|l| l.puppet.is_some())
            .map(|l| l.id)
            .collect();
        for id in puppets {
            if self.solve_puppet(id, false) {
                n += 1;
            }
        }
        n
    }

    /// Where the pins of a puppet are pulled to now (bone-bound pins follow their bone).
    pub fn pin_targets(&self, id: LayerId) -> Vec<[f32; 2]> {
        let Some(p) = self.puppet(id) else {
            return Vec::new();
        };
        let now = self.effective_transform(id);
        let inv_now = now.inverse().unwrap_or(Transform::IDENTITY);
        p.pins
            .iter()
            .map(|pin| match pin.bone {
                Some((b, bind)) if self.layer(b).is_some() => {
                    let world = p.bind_layer.apply((pin.rest[0], pin.rest[1]));
                    let local = bind.inverse().unwrap_or(Transform::IDENTITY).apply(world);
                    let w = self.effective_transform(b).apply(local);
                    let q = inv_now.apply(w);
                    [q.0, q.1]
                }
                _ => pin.pos,
            })
            .collect()
    }

    /// Bends one puppet; true when its picture changed. `force` skips the "nothing moved" check.
    fn solve_puppet(&mut self, id: LayerId, force: bool) -> bool {
        let Some(p) = self.layer(id).and_then(|l| l.puppet.clone()) else {
            return false;
        };
        let targets = self.pin_targets(id);
        // The key of what the bend depends on: pin places, and the bones of a skin.
        let mut key: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |v: u32| {
            key ^= u64::from(v);
            key = key.wrapping_mul(0x0000_0100_0000_01b3);
        };
        for t in &targets {
            mix(t[0].to_bits());
            mix(t[1].to_bits());
        }
        let bones_now: Vec<Transform> = p
            .skin
            .as_ref()
            .map(|s| {
                s.bones
                    .iter()
                    .map(|&b| self.effective_transform(b))
                    .collect()
            })
            .unwrap_or_default();
        for t in &bones_now {
            for v in t.params() {
                mix(v.to_bits());
            }
        }
        if p.skin.is_some() {
            for v in self.effective_transform(id).params() {
                mix(v.to_bits());
            }
        }
        let has_warp = self
            .layer(id)
            .and_then(|l| l.warp.as_ref())
            .is_some_and(|w| w.is_triangles());
        if !force && has_warp && p.solved.0.load(Ordering::Relaxed) == key {
            return false;
        }
        let posed = bend(&p, &targets, &bones_now, self.effective_transform(id));
        p.solved.0.store(key, Ordering::Relaxed);
        let changed = match self.layer(id).and_then(|l| l.warp.as_ref()) {
            Some(Warp {
                kind: WarpKind::Triangles { posed: old, .. },
                ..
            }) => *old != posed,
            _ => true,
        };
        if !changed {
            return false;
        }
        let warp = Warp {
            src: p.src,
            kind: WarpKind::Triangles {
                rest: p.rest.clone(),
                posed,
                tris: p.tris.clone(),
            },
        };
        if let Some(l) = self.layer_mut(id) {
            l.warp = Some(warp);
        }
        true
    }
}

/// The mesh of puppet `p` bent: skin first (when it has one), then the free pins.
pub fn bend(
    p: &Puppet,
    targets: &[[f32; 2]],
    bones_now: &[Transform],
    layer_now: Transform,
) -> Vec<[f32; 2]> {
    let rest = p.rest.as_slice();
    let mut base: Vec<[f32; 2]> = rest.to_vec();
    let skinned = match &p.skin {
        Some(s) if bones_now.len() == s.bones.len() => {
            let inv_now = layer_now.inverse().unwrap_or(Transform::IDENTITY);
            // A bone where it was bound moves nothing (exactly: no rounding through the
            // inverse), so a mesh at its bind pose stays exactly at rest.
            let maps: Vec<Option<Transform>> = s
                .bind
                .iter()
                .zip(bones_now)
                .map(|(b, n)| (b != n).then(|| b.inverse().unwrap_or(Transform::IDENTITY).then(*n)))
                .collect();
            let same_layer = layer_now == p.bind_layer;
            for (k, v) in base.iter_mut().enumerate() {
                if same_layer
                    && s.weights[k]
                        .iter()
                        .all(|&(bi, wt)| wt <= 0.0 || maps[bi as usize].is_none())
                {
                    continue;
                }
                let w = p.bind_layer.apply((v[0], v[1]));
                let (mut x, mut y) = (0.0f32, 0.0f32);
                for &(bi, wt) in &s.weights[k] {
                    if wt <= 0.0 {
                        continue;
                    }
                    let q = maps[bi as usize].map_or(w, |m| m.apply(w));
                    x += wt * q.0;
                    y += wt * q.1;
                }
                let q = inv_now.apply((x, y));
                *v = [q.0, q.1];
            }
            true
        }
        _ => false,
    };
    // Pins: with a skin, only the free pins add their pull on top of it.
    let mut from = Vec::with_capacity(p.pins.len());
    let mut to = Vec::with_capacity(p.pins.len());
    let mut st = Vec::with_capacity(p.pins.len());
    let mut rad = Vec::with_capacity(p.pins.len());
    for (pin, t) in p.pins.iter().zip(targets) {
        if skinned && pin.bone.is_some() {
            continue;
        }
        from.push(pin.rest);
        to.push(*t);
        st.push(pin.stiffness);
        rad.push(pin.radius);
    }
    if from.is_empty() {
        return base;
    }
    let mut out = Vec::with_capacity(rest.len());
    mls_rigid(rest, &from, &to, &st, &rad, &mut out);
    if skinned {
        for (o, (b, r)) in out.iter_mut().zip(base.iter().zip(rest)) {
            *o = [b[0] + o[0] - r[0], b[1] + o[1] - r[1]];
        }
    }
    out
}

/// Sets or removes a layer's puppet. One undo step.
pub struct SetPuppet {
    layer: LayerId,
    new: Option<Option<Puppet>>,
    old: Option<Option<Arc<Puppet>>>,
    label: String,
}

impl SetPuppet {
    pub fn new(layer: LayerId, puppet: Option<Puppet>, label: impl Into<String>) -> Self {
        SetPuppet {
            layer,
            new: Some(puppet),
            old: None,
            label: label.into(),
        }
    }
}

impl Command for SetPuppet {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = match self.new.take() {
            Some(n) => n,
            None => return Err(DocError::Invalid("already applied".into())),
        };
        let keep = new.clone();
        match doc.set_puppet(self.layer, new) {
            Ok(old) => {
                self.old = Some(old);
                self.new = Some(keep);
                Ok(())
            }
            Err(e) => {
                self.new = Some(keep);
                Err(e)
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_puppet(self.layer, old.map(|a| (*a).clone()))?;
        }
        Ok(())
    }
}

/// Sets or removes a group's bone record. One undo step.
pub struct SetBone {
    layer: LayerId,
    new: Option<Bone>,
    old: Option<Option<Bone>>,
}

impl SetBone {
    pub fn new(layer: LayerId, bone: Option<Bone>) -> Self {
        SetBone {
            layer,
            new: bone,
            old: None,
        }
    }
}

impl Command for SetBone {
    fn label(&self) -> &str {
        "Change bone"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_bone(self.layer, self.new.clone())?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_bone(self.layer, old)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "rig_tests.rs"]
mod tests;
