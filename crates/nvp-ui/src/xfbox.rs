//! The transform box: pure geometry shared by the Move tool (`mover.rs`), Transform Selection
//! (`selmove.rs`) and Free Transform (`freexf.rs`).
//!
//! A box is a rectangle `rect` in its own space (a layer's pixel grid, a group's space or the
//! canvas) and a map `m` from that space to the canvas. The eight handles sit on the corners
//! and the middles of the sides of the mapped rectangle. Every drag is worked out from the
//! state at the start of the drag (`m0`, the grab point), so the result never depends on how
//! many frames the drag took.
//!
//! Gestures (`drag`): inside = move (whole pixels); a corner or side handle = scale about the
//! opposite side (corners keep the proportions, Shift stretches freely; Alt scales about the
//! pivot); Ctrl + a side handle = skew along that side (Alt: about the pivot); the rotation
//! knob (a circle on a short stalk above the middle of the top side, in the frame's own turned
//! axes) or a press just outside a corner = rotate about the pivot (Shift: the angle in 15
//! degree steps, Shift+Ctrl: 45 degree steps). While the pointer rests where a press would turn
//! the box, a curved turn cursor is drawn instead of the system arrow, and while turning a small
//! label next to the pointer shows the angle (`RotateHint`).

use egui::{Color32, Pos2, Stroke, Vec2};
use nvp_core::{Rect, Transform};

/// A point (canvas pixels or box space).
pub type Pt = (f32, f32);

/// What a drag changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handle {
    Move,
    /// Scale from the opposite side or corner. `hx`/`hy` are -1 (left/top), 0 (not this
    /// axis) or 1 (right/bottom).
    Scale {
        hx: i8,
        hy: i8,
    },
    Rotate,
    /// Ctrl + a side handle: slant the box along that side (exactly one of `hx`, `hy` is 0).
    Skew {
        hx: i8,
        hy: i8,
    },
    /// The point the box turns (and, with Alt, scales) about.
    Pivot,
    /// Distort: a corner (both `hx` and `hy` non-zero) moves on its own; a side moves its two
    /// corners together. Ctrl + a corner in the free frame, or any handle in Distort mode.
    Distort {
        hx: i8,
        hy: i8,
    },
    /// Perspective: a corner slides along one side and the other corner of that side slides
    /// the opposite way (a symmetric trapezoid). Ctrl+Alt+Shift + a corner in the free frame,
    /// or a corner in Perspective mode.
    Perspective {
        hx: i8,
        hy: i8,
    },
    /// Warp mode: one point of the mesh (row-major index).
    MeshPoint(usize),
}

/// The eight handles in drawing order: top-left, top, top-right, right, bottom-right, bottom,
/// bottom-left, left.
pub const HANDLES: [(i8, i8); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

/// How close (screen points) a press must be to a handle to grab it.
pub const HANDLE_RADIUS: f32 = 7.0;
/// How far outside a corner (screen points) a press still turns the box.
pub const ROTATE_REACH: f32 = 26.0;
/// Length of the stalk of the rotation knob (screen points), from the middle of the top side.
pub const KNOB_STALK: f32 = 24.0;
/// Radius of the rotation knob (screen points).
pub const KNOB_RADIUS: f32 = 5.0;
/// How close (screen points) to the knob's centre a press grabs it.
pub const KNOB_GRAB: f32 = KNOB_RADIUS + 4.0;

/// The modifier keys a drag looks at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

fn mid(a: Pt, b: Pt) -> Pt {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// The four corners of `rect` mapped by `m`: top-left, top-right, bottom-right, bottom-left.
pub fn corners(rect: Rect, m: Transform) -> [Pt; 4] {
    rect.corners().map(|c| m.apply(c))
}

/// Where the eight handles are, from the four corners (order of `HANDLES`).
pub fn handle_points(c: [Pt; 4]) -> [((i8, i8), Pt); 8] {
    [
        ((-1, -1), c[0]),
        ((0, -1), mid(c[0], c[1])),
        ((1, -1), c[1]),
        ((1, 0), mid(c[1], c[2])),
        ((1, 1), c[2]),
        ((0, 1), mid(c[2], c[3])),
        ((-1, 1), c[3]),
        ((-1, 0), mid(c[3], c[0])),
    ]
}

/// A point of `rect` by its place on the 3x3 reference grid (-1, 0, 1 per axis).
pub fn anchor_point(rect: Rect, ix: i8, iy: i8) -> Pt {
    (
        rect.x0 + (f32::from(ix) + 1.0) / 2.0 * rect.width(),
        rect.y0 + (f32::from(iy) + 1.0) / 2.0 * rect.height(),
    )
}

/// The reference-grid place of `p` (box space), if it is one of the nine points.
pub fn anchor_of(rect: Rect, p: Pt) -> Option<(i8, i8)> {
    let tol_x = rect.width().abs() * 1e-3 + 1e-3;
    let tol_y = rect.height().abs() * 1e-3 + 1e-3;
    for iy in -1..=1 {
        for ix in -1..=1 {
            let a = anchor_point(rect, ix, iy);
            if (a.0 - p.0).abs() <= tol_x && (a.1 - p.1).abs() <= tol_y {
                return Some((ix, iy));
            }
        }
    }
    None
}

/// Whether canvas point `p` lies inside the box.
pub fn inside(rect: Rect, m: Transform, p: Pt) -> bool {
    let Some(inv) = m.inverse() else {
        return false;
    };
    let (x, y) = inv.apply(p);
    x >= rect.x0 && x <= rect.x1 && y >= rect.y0 && y <= rect.y1
}

/// How a hit test sees the screen: canvas point -> screen point and back. Every distance of
/// a hit test is measured in screen points, whatever the zoom or the view's turn.
pub trait View {
    fn screen(&self, p: Pt) -> Pos2;
    fn canvas(&self, p: Pos2) -> Pt;
}

impl View for crate::canvas::Xf {
    fn screen(&self, p: Pt) -> Pos2 {
        self.to_screen(p.0, p.1)
    }
    fn canvas(&self, p: Pos2) -> Pt {
        self.to_doc(p)
    }
}

/// Which handle a press at screen position `pos` grabs, if any. With `ctrl` a side handle
/// skews instead of scaling.
pub fn hit(rect: Rect, m: Transform, pos: Pos2, view: &impl View, ctrl: bool) -> Option<Handle> {
    hit_frame(
        rect,
        m,
        pos,
        view,
        Mods {
            ctrl,
            ..Mods::default()
        },
        false,
    )
}

/// Like `hit`, for Free Transform: also Ctrl + a corner = distort and Ctrl+Alt+Shift + a
/// corner = perspective.
pub fn hit_mods(
    rect: Rect,
    m: Transform,
    pos: Pos2,
    view: &impl View,
    mods: Mods,
) -> Option<Handle> {
    hit_frame(rect, m, pos, view, mods, true)
}

/// The rotation knob of a frame with SCREEN corners `c` (top-left, top-right, bottom-right,
/// bottom-left of the box's own axes): the foot of its stalk (the middle of the top side) and
/// the knob's centre, `KNOB_STALK` points out of the top side, square to it. A mirrored or
/// turned frame carries its knob along; a frame with no width points the knob away from the
/// bottom side.
pub fn knob(c: [Pos2; 4]) -> (Pos2, Pos2) {
    let top = c[0] + (c[1] - c[0]) * 0.5;
    let bottom = c[3] + (c[2] - c[3]) * 0.5;
    let along = c[1] - c[0];
    let away = top - bottom;
    let mut n = egui::vec2(along.y, -along.x);
    if n.length() < 1e-3 {
        n = away;
    } else if n.dot(away) < 0.0 {
        n = -n;
    }
    let n = if n.length() > 1e-3 {
        n.normalized()
    } else {
        egui::vec2(0.0, -1.0)
    };
    (top, top + n * KNOB_STALK)
}

fn nearest_handle(c: [Pt; 4], dist: &impl Fn(Pt) -> f32) -> Option<(i8, i8)> {
    handle_points(c)
        .into_iter()
        .filter(|(_, q)| dist(*q) <= HANDLE_RADIUS + 2.0)
        .min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))
        .map(|(h, _)| h)
}

fn hit_frame(
    rect: Rect,
    m: Transform,
    pos: Pos2,
    view: &impl View,
    mods: Mods,
    deform: bool,
) -> Option<Handle> {
    let dist = |q: Pt| view.screen(q).distance(pos);
    let c = corners(rect, m);
    if let Some((hx, hy)) = nearest_handle(c, &dist) {
        let side = (hx == 0) != (hy == 0);
        return Some(if mods.ctrl && side {
            Handle::Skew { hx, hy }
        } else if deform && mods.ctrl && !side && mods.alt && mods.shift {
            Handle::Perspective { hx, hy }
        } else if deform && mods.ctrl && !side && !mods.alt {
            Handle::Distort { hx, hy }
        } else {
            Handle::Scale { hx, hy }
        });
    }
    // The knob comes after the handles, so the top-middle square always scales.
    if knob(c.map(|q| view.screen(q))).1.distance(pos) <= KNOB_GRAB {
        return Some(Handle::Rotate);
    }
    if !inside(rect, m, view.canvas(pos)) && c.iter().any(|q| dist(*q) <= ROTATE_REACH) {
        return Some(Handle::Rotate);
    }
    None
}

/// Scaling along one axis of the box: (anchor, factor). `h` is -1, 0 or 1 (which side is
/// dragged), `lo..hi` the box along this axis, `grab` and `now` the pointer at the start and
/// now (box space). The anchor is the opposite side, or `about` when given (Alt).
pub fn scale_axis(h: i8, lo: f32, hi: f32, grab: f32, now: f32, about: Option<f32>) -> (f32, f32) {
    let anchor = match (h, about) {
        (0, _) => return ((lo + hi) / 2.0, 1.0),
        (_, Some(a)) => a,
        (-1, None) => hi,
        _ => lo,
    };
    let span = grab - anchor;
    if span.abs() < 1e-3 {
        return (anchor, 1.0);
    }
    let k = (now - anchor) / span;
    // Never collapse the box; flipping through the anchor is allowed.
    (
        anchor,
        if k.abs() < 0.01 {
            0.01_f32.copysign(k)
        } else {
            k
        },
    )
}

/// The pointer position, moved so that the handle (`hx`, `hy`) being dragged (a corner or a
/// side of the box `content`, which `eff` maps to the canvas) lands on a nearby snap line: the canvas corners, edges and middle lines, guides, other
/// layers. Only for a box that is not turned, skewed or mirrored. A corner that keeps the
/// proportions snaps on the axis that decides the scale (the one that grew more).
/// Returns the new pointer position and the vertical and horizontal lines used.
#[allow(clippy::too_many_arguments)]
pub fn snap_scale_at(
    targets: &crate::snap::Targets,
    e: Transform,
    c: Rect,
    (hx, hy): (i8, i8),
    grab: (f32, f32),
    at: (f32, f32),
    tol: f32,
    free: bool,
) -> ((f32, f32), Option<f32>, Option<f32>) {
    if e.b.abs() > 1e-4 || e.c.abs() > 1e-4 || e.a <= 0.0 || e.d <= 0.0 {
        return (at, None, None);
    }
    // Per axis: the anchor (the opposite side), the handle and the grab, on the canvas.
    let axis = |h: i8, lo: f32, hi: f32, x: bool| -> Option<(f32, f32)> {
        if h == 0 {
            return None;
        }
        let (a, hh) = if h < 0 { (hi, lo) } else { (lo, hi) };
        let (a, hh) = if x {
            (e.apply((a, 0.0)).0, e.apply((hh, 0.0)).0)
        } else {
            (e.apply((0.0, a)).1, e.apply((0.0, hh)).1)
        };
        Some((a, hh))
    };
    let ax = axis(hx, c.x0, c.x1, true);
    let ay = axis(hy, c.y0, c.y1, false);
    // The scale each axis would get from the pointer now.
    let k = |a: Option<(f32, f32)>, g: f32, p: f32| -> Option<f32> {
        let (anchor, _) = a?;
        ((g - anchor).abs() > 1e-3).then(|| (p - anchor) / (g - anchor))
    };
    let (kx, ky) = (k(ax, grab.0, at.0), k(ay, grab.1, at.1));
    let both_locked = !free && kx.is_some() && ky.is_some();
    let snap_x = !both_locked || kx.map(f32::abs) >= ky.map(f32::abs);
    let snap_y = !both_locked || !snap_x;
    let mut out = at;
    let mut hit_x = None;
    let mut hit_y = None;
    // Moves the pointer along one axis so the handle lands on the line nearest to it.
    let fit = |a: Option<(f32, f32)>,
               g: f32,
               kk: Option<f32>,
               line: &dyn Fn(f32) -> Option<f32>|
     -> Option<(f32, f32)> {
        let ((anchor, handle), kk) = (a?, kk?);
        let now = anchor + kk * (handle - anchor);
        let l = line(now)?;
        let span = handle - anchor;
        if span.abs() < 1e-3 {
            return None;
        }
        let want = (l - anchor) / span;
        Some((anchor + want * (g - anchor), l))
    };
    if snap_x && let Some((p, l)) = fit(ax, grab.0, kx, &|v| targets.snap_x(v, tol)) {
        out.0 = p;
        hit_x = Some(l);
    }
    if snap_y && let Some((p, l)) = fit(ay, grab.1, ky, &|v| targets.snap_y(v, tol)) {
        out.1 = p;
        hit_y = Some(l);
    }
    (out, hit_x, hit_y)
}

/// The box-space scaling for dragging handle (`hx`, `hy`) from `g` to `q` (box space).
/// Corners keep the proportions unless Shift is held; with Alt the box scales about `pivot`.
pub fn scale_local(rect: Rect, hx: i8, hy: i8, g: Pt, q: Pt, mods: Mods, pivot: Pt) -> Transform {
    let about = mods.alt.then_some(pivot);
    let (ax, mut sx) = scale_axis(hx, rect.x0, rect.x1, g.0, q.0, about.map(|p| p.0));
    let (ay, mut sy) = scale_axis(hy, rect.y0, rect.y1, g.1, q.1, about.map(|p| p.1));
    if !mods.shift && hx != 0 && hy != 0 {
        let m = sx.abs().max(sy.abs());
        sx = m.copysign(sx);
        sy = m.copysign(sy);
    }
    Transform::scale_about(sx, sy, (ax, ay))
}

/// The box-space slant for dragging side handle (`hx`, `hy`) from `g` to `q` (box space). The
/// opposite side stays put, or the pivot's line when `about` is given (Alt).
pub fn skew_local(rect: Rect, hx: i8, hy: i8, g: Pt, q: Pt, about: Option<Pt>) -> Transform {
    if hy != 0 && hx == 0 {
        // Top or bottom side: slide along x in proportion to the distance from the anchor line.
        let ay = about.map_or(if hy < 0 { rect.y1 } else { rect.y0 }, |p| p.1);
        let span = g.1 - ay;
        if span.abs() < 1e-3 {
            return Transform::IDENTITY;
        }
        let k = (q.0 - g.0) / span;
        Transform {
            a: 1.0,
            b: 0.0,
            c: k,
            d: 1.0,
            tx: -k * ay,
            ty: 0.0,
        }
    } else if hx != 0 && hy == 0 {
        let ax = about.map_or(if hx < 0 { rect.x1 } else { rect.x0 }, |p| p.0);
        let span = g.0 - ax;
        if span.abs() < 1e-3 {
            return Transform::IDENTITY;
        }
        let k = (q.1 - g.1) / span;
        Transform {
            a: 1.0,
            b: k,
            c: 0.0,
            d: 1.0,
            tx: 0.0,
            ty: -k * ax,
        }
    } else {
        Transform::IDENTITY
    }
}

/// Degrees the pointer turned about `pivot` going from `grab` to `now` (canvas points),
/// clockwise on screen.
pub fn turn_degrees(pivot: Pt, grab: Pt, now: Pt) -> f32 {
    let a0 = (grab.1 - pivot.1).atan2(grab.0 - pivot.0);
    let a1 = (now.1 - pivot.1).atan2(now.0 - pivot.0);
    (a1 - a0).to_degrees()
}

/// The step a turn snaps to: Shift = 15 degrees, Shift+Ctrl = 45 degrees, otherwise none.
pub fn turn_step(mods: Mods) -> Option<f32> {
    match (mods.shift, mods.ctrl) {
        (true, true) => Some(45.0),
        (true, false) => Some(15.0),
        _ => None,
    }
}

/// A turn of `delta` degrees of something already turned `start` degrees, snapped (by the
/// modifiers, `turn_step`) so that the RESULT lands on a whole step: a box at 7 degrees turned
/// with Shift goes to 15, 30 ... and not to 22, 37.
pub fn snap_turn(start: f32, delta: f32, mods: Mods) -> f32 {
    match turn_step(mods) {
        Some(step) => ((start + delta) / step).round() * step - start,
        None => delta,
    }
}

/// An angle as the label next to the pointer shows it: -180 < a <= 180, one decimal, no "-0.0".
pub fn angle_label(degrees: f32) -> String {
    let mut a = degrees.rem_euclid(360.0);
    if a > 180.0 {
        a -= 360.0;
    }
    let a = (a * 10.0).round() / 10.0;
    let a = if a == 0.0 || a == -180.0 { a.abs() } else { a };
    format!("{a:.1}°")
}

/// The new box -> canvas map after dragging `handle` from canvas point `grab` to `now`.
/// `m0` is the map at the start of the drag and `pivot` the pivot in box space. `None` when
/// the box has collapsed.
pub fn drag(
    handle: Handle,
    rect: Rect,
    m0: Transform,
    pivot: Pt,
    grab: Pt,
    now: Pt,
    mods: Mods,
) -> Option<Transform> {
    let inv = m0.inverse()?;
    Some(match handle {
        Handle::Move => {
            let (dx, dy) = ((now.0 - grab.0).round(), (now.1 - grab.1).round());
            m0.then(Transform::translate(dx, dy))
        }
        Handle::Rotate => {
            let pc = m0.apply(pivot);
            let delta = snap_turn(m0.rotation_degrees(), turn_degrees(pc, grab, now), mods);
            m0.then(Transform::rotate_about(delta, pc))
        }
        Handle::Scale { hx, hy } => {
            scale_local(rect, hx, hy, inv.apply(grab), inv.apply(now), mods, pivot).then(m0)
        }
        Handle::Skew { hx, hy } => skew_local(
            rect,
            hx,
            hy,
            inv.apply(grab),
            inv.apply(now),
            mods.alt.then_some(pivot),
        )
        .then(m0),
        Handle::Pivot
        | Handle::Distort { .. }
        | Handle::Perspective { .. }
        | Handle::MeshPoint(_) => m0,
    })
}

// ------------------------------------------------------------- four free corners (quads)

/// The corner index (top-left 0, top-right 1, bottom-right 2, bottom-left 3) of a handle.
pub fn corner_index(hx: i8, hy: i8) -> Option<usize> {
    match (hx, hy) {
        (-1, -1) => Some(0),
        (1, -1) => Some(1),
        (1, 1) => Some(2),
        (-1, 1) => Some(3),
        _ => None,
    }
}

/// The two corners of a side handle.
fn side_corners(hx: i8, hy: i8) -> Option<(usize, usize)> {
    match (hx, hy) {
        (0, -1) => Some((0, 1)),
        (1, 0) => Some((1, 2)),
        (0, 1) => Some((2, 3)),
        (-1, 0) => Some((3, 0)),
        _ => None,
    }
}

fn cross(a: Pt, b: Pt, c: Pt) -> f32 {
    (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0)
}

/// Whether the four corners make a convex quadrilateral of some size (the rule of a
/// perspective warp, `nvp_core::Warp::is_valid`).
pub fn convex(c: [Pt; 4]) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let k = cross(c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
        if !k.is_finite() || k.abs() < 1e-3 {
            return false;
        }
        if sign == 0.0 {
            sign = k.signum();
        } else if k.signum() != sign {
            return false;
        }
    }
    true
}

/// Whether `p` lies inside the convex quadrilateral `c`.
pub fn inside_quad(c: [Pt; 4], p: Pt) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let (a, b) = (c[i], c[(i + 1) % 4]);
        let k = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
        if k.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = k.signum();
        } else if k.signum() != sign {
            return false;
        }
    }
    true
}

/// Which handle of the free quadrilateral `c` a press at `p` grabs: corners and sides distort
/// (a corner is a perspective handle in Perspective mode unless Ctrl is held), inside moves
/// the whole quadrilateral.
pub fn quad_hit(
    c: [Pt; 4],
    p: Pt,
    dist: impl Fn(Pt) -> f32,
    perspective: bool,
    mods: Mods,
) -> Option<Handle> {
    if let Some((hx, hy)) = nearest_handle(c, &dist) {
        let corner = hx != 0 && hy != 0;
        return Some(if corner && perspective && !mods.ctrl {
            Handle::Perspective { hx, hy }
        } else {
            Handle::Distort { hx, hy }
        });
    }
    inside_quad(c, p).then_some(Handle::Move)
}

/// The corners after dragging `handle` from `grab` to `now` (canvas points), from the corners
/// `c0` at the start of the drag.
pub fn quad_drag(handle: Handle, c0: [Pt; 4], grab: Pt, now: Pt) -> [Pt; 4] {
    let d = (now.0 - grab.0, now.1 - grab.1);
    let add = |p: Pt| (p.0 + d.0, p.1 + d.1);
    let mut c = c0;
    match handle {
        Handle::Move => {
            let d = (d.0.round(), d.1.round());
            c = c0.map(|p| (p.0 + d.0, p.1 + d.1));
        }
        Handle::Distort { hx, hy } => {
            if let Some(i) = corner_index(hx, hy) {
                c[i] = add(c0[i]);
            } else if let Some((i, j)) = side_corners(hx, hy) {
                c[i] = add(c0[i]);
                c[j] = add(c0[j]);
            }
        }
        Handle::Perspective { hx, hy } => {
            let Some(i) = corner_index(hx, hy) else {
                return c0;
            };
            // The corner on the same top/bottom side, and on the same left/right side.
            let across = [1, 0, 3, 2][i];
            let down = [3, 2, 1, 0][i];
            let unit = |a: Pt, b: Pt| {
                let (x, y) = (b.0 - a.0, b.1 - a.1);
                let l = x.hypot(y).max(1e-6);
                (x / l, y / l)
            };
            let e = unit(c0[i], c0[across]);
            let f = unit(c0[i], c0[down]);
            let (pe, pf) = (d.0 * e.0 + d.1 * e.1, d.0 * f.0 + d.1 * f.1);
            let (dir, other, k) = if pe.abs() >= pf.abs() {
                (e, across, pe)
            } else {
                (f, down, pf)
            };
            c[i] = (c0[i].0 + dir.0 * k, c0[i].1 + dir.1 * k);
            c[other] = (c0[other].0 - dir.0 * k, c0[other].1 - dir.1 * k);
        }
        _ => {}
    }
    c
}

/// The projective map from the corners of `rect` to the corners `c` (row-major 3x3).
pub fn homography(rect: Rect, c: [Pt; 4]) -> Option<[f64; 9]> {
    let from = rect.corners().map(|p| [f64::from(p.0), f64::from(p.1)]);
    let to = c.map(|p| [f64::from(p.0), f64::from(p.1)]);
    nvp_core::warp::quad_homography(from, to)
}

/// Point `p` through the projective map `h`.
pub fn apply_h(h: &[f64; 9], p: (f64, f64)) -> (f64, f64) {
    let w = h[6] * p.0 + h[7] * p.1 + h[8];
    if w.abs() < 1e-12 {
        return (f64::NAN, f64::NAN);
    }
    (
        (h[0] * p.0 + h[1] * p.1 + h[2]) / w,
        (h[3] * p.0 + h[4] * p.1 + h[5]) / w,
    )
}

// ----------------------------------------------------------------- numbers of a transform

/// A box -> canvas map in numbers: where the pivot lands (`x`, `y`), the size of the box on
/// the canvas (`w`, `h`; negative `h` = mirrored), the turn and the horizontal slant
/// (degrees, clockwise).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub rot: f32,
    pub skew: f32,
}

/// The numbers of map `m` for box `rect` with the pivot `pivot` (box space). The linear part
/// is split as rotate(rot) * slant(skew) * scale(sx, sy).
pub fn parts(m: Transform, rect: Rect, pivot: Pt) -> Parts {
    let sx = m.a.hypot(m.b);
    let rot = m.b.atan2(m.a);
    let (s, c) = rot.sin_cos();
    // The y axis in the turned frame.
    let vx = c * m.c + s * m.d;
    let vy = -s * m.c + c * m.d;
    let skew = if vy.abs() > 1e-9 {
        (vx / vy).atan().to_degrees()
    } else {
        0.0
    };
    let (x, y) = m.apply(pivot);
    Parts {
        x,
        y,
        w: sx * rect.width(),
        h: vy * rect.height(),
        rot: rot.to_degrees(),
        skew,
    }
}

/// The map whose numbers are `p` (the inverse of `parts`). `None` for a zero size or a slant
/// of 89 degrees or more.
pub fn from_parts(p: Parts, rect: Rect, pivot: Pt) -> Option<Transform> {
    let (rw, rh) = (rect.width(), rect.height());
    if rw.abs() < 1e-6 || rh.abs() < 1e-6 || p.skew.abs() >= 89.0 {
        return None;
    }
    let (sx, sy) = (p.w / rw, p.h / rh);
    if sx.abs() < 1e-6
        || sy.abs() < 1e-6
        || ![p.x, p.y, p.w, p.h, p.rot, p.skew]
            .iter()
            .all(|v| v.is_finite())
    {
        return None;
    }
    let t = p.skew.to_radians().tan();
    let (s, c) = p.rot.to_radians().sin_cos();
    let (a, b) = (c * sx, s * sx);
    let (vx, vy) = (t * sy, sy);
    let (cc, d) = (c * vx - s * vy, s * vx + c * vy);
    let lin = Transform {
        a,
        b,
        c: cc,
        d,
        tx: 0.0,
        ty: 0.0,
    };
    let at = lin.apply(pivot);
    Some(Transform {
        tx: p.x - at.0,
        ty: p.y - at.1,
        ..lin
    })
}

// --------------------------------------------------------------- Transform Selection box

/// The five numbers of Transform Selection: an axis-aligned box turned about its middle.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Params {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub rot: f32,
}

/// Moving `handle` of the box `start` to the point `l` (in the box's unrotated frame). The
/// opposite edge stays where it is in the picture, also when the box is turned.
pub fn scale_by_handle(start: Params, handle: (i8, i8), l: Pt, keep_ratio: bool) -> Params {
    let (hx, hy) = (f32::from(handle.0), f32::from(handle.1));
    let c0 = (start.x + start.w / 2.0, start.y + start.h / 2.0);
    let mut w = start.w;
    let mut h = start.h;
    if handle.0 != 0 {
        w = ((l.0 - (c0.0 - hx * start.w / 2.0)) * hx).max(1.0);
    }
    if handle.1 != 0 {
        h = ((l.1 - (c0.1 - hy * start.h / 2.0)) * hy).max(1.0);
    }
    if keep_ratio && handle.0 != 0 && handle.1 != 0 {
        let k = (w / start.w).max(h / start.h);
        w = start.w * k;
        h = start.h * k;
    } else if keep_ratio && handle.0 != 0 {
        h = start.h * w / start.w;
    } else if keep_ratio && handle.1 != 0 {
        w = start.w * h / start.h;
    }
    // New middle in the unrotated frame: the anchor edge stays, the moved edge follows.
    let cx = c0.0 + hx * (w - start.w) / 2.0;
    let cy = c0.1 + hy * (h - start.h) / 2.0;
    // Back to the picture: the old middle is the turning point.
    let (cx, cy) = Transform::rotate_about(start.rot, c0).apply((cx, cy));
    Params {
        x: cx - w / 2.0,
        y: cy - h / 2.0,
        w,
        h,
        rot: start.rot,
    }
}

// --------------------------------------------------------------------------------- drawing

/// The box blue of the Move tool and Free Transform.
pub const ACCENT: Color32 = Color32::from_rgb(0x4C, 0x9A, 0xFF);

/// Draws the outline through four screen corners and, with `handles`, the eight handles.
pub fn draw_frame(painter: &egui::Painter, c: [Pos2; 4], handles: bool, width: f32) {
    painter.add(egui::Shape::closed_line(
        c.to_vec(),
        Stroke::new(width, ACCENT),
    ));
    if !handles {
        return;
    }
    let pts = handle_points(c.map(|p| (p.x, p.y)));
    for (_, p) in pts {
        let r = egui::Rect::from_center_size(Pos2::new(p.0, p.1), egui::vec2(9.0, 9.0));
        painter.rect_filled(r, 1.0, Color32::WHITE);
        painter.rect_stroke(r, 1.0, Stroke::new(1.0, ACCENT), egui::StrokeKind::Middle);
    }
}

/// Draws the rotation knob of a frame with screen corners `c` (see `knob`): a stalk from the
/// middle of the top side and a round knob at its end, in the frame's colours.
pub fn draw_knob(painter: &egui::Painter, c: [Pos2; 4]) {
    let (foot, at) = knob(c);
    painter.line_segment([foot, at], Stroke::new(1.5, ACCENT));
    painter.circle(at, KNOB_RADIUS, Color32::WHITE, Stroke::new(1.5, ACCENT));
}

/// What the turn cursor shows this frame: where the pointer is, the direction from the frame's
/// middle to it (the cursor's arc bulges that way) and, while turning, the frame's angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotateHint {
    pub at: Pos2,
    pub out: Vec2,
    pub angle: Option<f32>,
}

impl RotateHint {
    /// A hint at screen position `at` for a frame with screen corners `c`.
    pub fn new(at: Pos2, c: [Pos2; 4], angle: Option<f32>) -> RotateHint {
        let middle = Pos2::new(
            (c[0].x + c[1].x + c[2].x + c[3].x) / 4.0,
            (c[0].y + c[1].y + c[2].y + c[3].y) / 4.0,
        );
        RotateHint {
            at,
            out: at - middle,
            angle,
        }
    }
}

/// Draws the turn cursor (a short arc with an arrow head at each end, bulging away from the
/// frame, black under white so it shows on any picture, like a system cursor) and, while
/// turning, the angle in a small label next to the pointer. The system cursor is hidden by
/// whoever set the hint.
pub fn draw_rotate_hint(painter: &egui::Painter, hint: Option<RotateHint>) {
    let Some(h) = hint else {
        return;
    };
    for stroke in [
        Stroke::new(3.5, Color32::from_black_alpha(200)),
        Stroke::new(1.5, Color32::WHITE),
    ] {
        for line in rotate_cursor_lines(h.at, h.out) {
            painter.add(egui::Shape::line(line, stroke));
        }
    }
    if let Some(angle) = h.angle {
        let t = crate::theme::tokens();
        let galley =
            painter.layout_no_wrap(angle_label(angle), egui::FontId::proportional(12.0), t.text);
        let corner = h.at + egui::vec2(16.0, 14.0);
        let rect = egui::Rect::from_min_size(corner, galley.size() + egui::vec2(10.0, 4.0));
        painter.rect(
            rect,
            4.0,
            t.panel,
            Stroke::new(1.0, t.hairline),
            egui::StrokeKind::Inside,
        );
        painter.galley(corner + egui::vec2(5.0, 2.0), galley, t.text);
    }
}

/// The lines of the turn cursor at screen point `at`: an arc of about 110 degrees whose middle
/// lies just beyond `at` in direction `out`, and an arrow head at each end along the arc.
pub fn rotate_cursor_lines(at: Pos2, out: Vec2) -> [Vec<Pos2>; 3] {
    let u = if out.length() > 1e-3 {
        out.normalized()
    } else {
        egui::vec2(0.0, -1.0)
    };
    let (radius, half) = (9.0_f32, 55.0_f32.to_radians());
    let centre = at - u * 5.0;
    let mid = u.y.atan2(u.x);
    let point = |a: f32| centre + egui::vec2(a.cos(), a.sin()) * radius;
    let arc: Vec<Pos2> = (0..=12)
        .map(|i| point(mid - half + 2.0 * half * i as f32 / 12.0))
        .collect();
    // `sign` = the way the arc runs at that end, so the head points out of the arc.
    let head = |a: f32, sign: f32| {
        let tip = point(a);
        let tangent = egui::vec2(-a.sin(), a.cos()) * sign;
        let normal = egui::vec2(a.cos(), a.sin());
        vec![
            tip + normal * 3.5 - tangent * 4.0,
            tip,
            tip - normal * 3.5 - tangent * 4.0,
        ]
    };
    [arc, head(mid - half, -1.0), head(mid + half, 1.0)]
}

/// Draws the pivot: a small circle with a cross.
pub fn draw_pivot(painter: &egui::Painter, at: Pos2) {
    let dark = Stroke::new(3.0, Color32::from_black_alpha(160));
    let light = Stroke::new(1.5, Color32::WHITE);
    for s in [dark, light] {
        painter.circle_stroke(at, 5.0, s);
        painter.line_segment([at - egui::vec2(9.0, 0.0), at + egui::vec2(9.0, 0.0)], s);
        painter.line_segment([at - egui::vec2(0.0, 9.0), at + egui::vec2(0.0, 9.0)], s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rect = Rect {
        x0: 10.0,
        y0: 10.0,
        x1: 50.0,
        y1: 30.0,
    };

    fn close(a: Pt, b: Pt) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    /// A view at 100 % with the page at the screen's corner.
    struct Id;
    impl View for Id {
        fn screen(&self, p: Pt) -> Pos2 {
            Pos2::new(p.0, p.1)
        }
        fn canvas(&self, p: Pos2) -> Pt {
            (p.x, p.y)
        }
    }

    /// A zoomed (`z`) and turned (`deg`) view: screen = rotate(deg) * z * canvas + (300, 200).
    struct Zoomed {
        z: f32,
        deg: f32,
    }
    impl View for Zoomed {
        fn screen(&self, p: Pt) -> Pos2 {
            let (s, c) = self.deg.to_radians().sin_cos();
            let (x, y) = (p.0 * self.z, p.1 * self.z);
            Pos2::new(c * x - s * y + 300.0, s * x + c * y + 200.0)
        }
        fn canvas(&self, p: Pos2) -> Pt {
            let (s, c) = self.deg.to_radians().sin_cos();
            let (x, y) = (p.x - 300.0, p.y - 200.0);
            ((c * x + s * y) / self.z, (-s * x + c * y) / self.z)
        }
    }

    #[test]
    fn handles_are_hit_by_screen_distance_and_ctrl_turns_sides_into_skew() {
        let m = Transform::IDENTITY;
        assert_eq!(
            hit(R, m, egui::pos2(50.0, 20.0), &Id, false),
            Some(Handle::Scale { hx: 1, hy: 0 })
        );
        assert_eq!(
            hit(R, m, egui::pos2(50.0, 20.0), &Id, true),
            Some(Handle::Skew { hx: 1, hy: 0 })
        );
        // A corner stays a scale handle with Ctrl.
        assert_eq!(
            hit(R, m, egui::pos2(10.0, 10.0), &Id, true),
            Some(Handle::Scale { hx: -1, hy: -1 })
        );
        // Outside near a corner: rotate. Far away or inside: nothing.
        assert_eq!(
            hit(R, m, egui::pos2(65.0, 40.0), &Id, false),
            Some(Handle::Rotate)
        );
        assert_eq!(hit(R, m, egui::pos2(200.0, 200.0), &Id, false), None);
        assert_eq!(hit(R, m, egui::pos2(30.0, 20.0), &Id, false), None);
    }

    #[test]
    fn alt_scales_about_the_pivot_instead_of_the_opposite_side() {
        let centre = R.center();
        // Right side dragged 10 px out (50 -> 60) with Alt: about the middle (30), so the left
        // side moves 10 px out too.
        let mods = Mods {
            alt: true,
            ..Mods::default()
        };
        let m = drag(
            Handle::Scale { hx: 1, hy: 0 },
            R,
            Transform::IDENTITY,
            centre,
            (50.0, 20.0),
            (60.0, 20.0),
            mods,
        )
        .unwrap();
        assert!(close(m.apply((10.0, 10.0)), (0.0, 10.0)));
        assert!(close(m.apply((50.0, 30.0)), (60.0, 30.0)));
        // Without Alt the left side stays.
        let m = drag(
            Handle::Scale { hx: 1, hy: 0 },
            R,
            Transform::IDENTITY,
            centre,
            (50.0, 20.0),
            (60.0, 20.0),
            Mods::default(),
        )
        .unwrap();
        assert!(close(m.apply((10.0, 10.0)), (10.0, 10.0)));
    }

    #[test]
    fn a_skew_slides_the_dragged_side_and_keeps_the_opposite_one() {
        // Bottom side dragged 20 px to the right: the top stays, the bottom moves.
        let m = drag(
            Handle::Skew { hx: 0, hy: 1 },
            R,
            Transform::IDENTITY,
            R.center(),
            (30.0, 30.0),
            (50.0, 31.0),
            Mods::default(),
        )
        .unwrap();
        assert!(close(m.apply((10.0, 10.0)), (10.0, 10.0)));
        assert!(close(m.apply((10.0, 30.0)), (30.0, 30.0)));
        let p = parts(m, R, R.center());
        // 20 px over 20 px of height: 45 degrees.
        assert!((p.skew - 45.0).abs() < 1e-3, "{p:?}");
        // Right side dragged down with Alt: about the middle line.
        let m = drag(
            Handle::Skew { hx: 1, hy: 0 },
            R,
            Transform::IDENTITY,
            R.center(),
            (50.0, 20.0),
            (50.0, 30.0),
            Mods {
                alt: true,
                ..Mods::default()
            },
        )
        .unwrap();
        assert!(close(m.apply((30.0, 20.0)), (30.0, 20.0)));
        assert!(close(m.apply((50.0, 20.0)), (50.0, 30.0)));
        assert!(close(m.apply((10.0, 20.0)), (10.0, 10.0)));
    }

    #[test]
    fn rotation_turns_about_the_pivot_and_snaps_with_shift() {
        let pivot = (10.0, 10.0);
        let m = drag(
            Handle::Rotate,
            R,
            Transform::IDENTITY,
            pivot,
            (40.0, 10.0),
            (10.0, 40.0),
            Mods::default(),
        )
        .unwrap();
        assert!((m.rotation_degrees() - 90.0).abs() < 1e-3);
        assert!(close(m.apply(pivot), pivot));
        let d = turn_degrees((0.0, 0.0), (10.0, 0.0), (10.0, 2.0));
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert_eq!(snap_turn(0.0, d, shift), 15.0);
    }

    #[test]
    fn numbers_round_trip_through_parts() {
        let pivot = anchor_point(R, 1, -1);
        for (w, h, rot, skew) in [
            (40.0, 20.0, 0.0, 0.0),
            (80.0, -10.0, 30.0, 12.0),
            (5.0, 300.0, -170.0, -60.0),
        ] {
            let p = Parts {
                x: 100.0,
                y: -7.0,
                w,
                h,
                rot,
                skew,
            };
            let m = from_parts(p, R, pivot).unwrap();
            let back = parts(m, R, pivot);
            for (a, b) in [
                (p.x, back.x),
                (p.y, back.y),
                (p.w, back.w),
                (p.h, back.h),
                (p.rot, back.rot),
                (p.skew, back.skew),
            ] {
                assert!((a - b).abs() < 1e-2, "{p:?} -> {back:?}");
            }
            assert!(close(m.apply(pivot), (100.0, -7.0)));
        }
        assert!(
            from_parts(
                Parts {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 1.0,
                    rot: 0.0,
                    skew: 0.0
                },
                R,
                (0.0, 0.0)
            )
            .is_none()
        );
        // The identity gives the box itself.
        let p = parts(Transform::IDENTITY, R, R.center());
        assert_eq!((p.w, p.h, p.rot, p.skew), (40.0, 20.0, 0.0, 0.0));
        assert_eq!((p.x, p.y), (30.0, 20.0));
    }

    #[test]
    fn ctrl_corner_distorts_and_ctrl_alt_shift_corner_is_perspective() {
        let m = Transform::IDENTITY;
        let at = egui::pos2(10.0, 10.0);
        let mods = |ctrl, alt, shift| Mods { shift, alt, ctrl };
        assert_eq!(
            hit_mods(R, m, at, &Id, mods(true, false, false)),
            Some(Handle::Distort { hx: -1, hy: -1 })
        );
        assert_eq!(
            hit_mods(R, m, at, &Id, mods(true, true, true)),
            Some(Handle::Perspective { hx: -1, hy: -1 })
        );
        assert_eq!(
            hit_mods(R, m, at, &Id, mods(false, false, false)),
            Some(Handle::Scale { hx: -1, hy: -1 })
        );
        // The old entry point keeps corners as scale handles with Ctrl (the Move tool).
        assert_eq!(
            hit(R, m, at, &Id, true),
            Some(Handle::Scale { hx: -1, hy: -1 })
        );
    }

    #[test]
    fn quads_distort_corners_sides_and_perspective_pairs() {
        let c0 = corners(R, Transform::IDENTITY);
        let c = quad_drag(
            Handle::Distort { hx: 1, hy: 1 },
            c0,
            (50.0, 30.0),
            (60.0, 35.0),
        );
        assert!(close(c[2], (60.0, 35.0)) && close(c[0], c0[0]) && close(c[1], c0[1]));
        let c = quad_drag(
            Handle::Distort { hx: 0, hy: 1 },
            c0,
            (30.0, 30.0),
            (35.0, 30.0),
        );
        assert!(close(c[2], (55.0, 30.0)) && close(c[3], (15.0, 30.0)));
        // Perspective: the bottom-right corner dragged right, the bottom-left goes left.
        let c = quad_drag(
            Handle::Perspective { hx: 1, hy: 1 },
            c0,
            (50.0, 30.0),
            (58.0, 31.0),
        );
        assert!(
            close(c[2], (58.0, 30.0)) && close(c[3], (2.0, 30.0)),
            "{c:?}"
        );
        assert!(convex(c));
        // A corner pulled across the opposite side makes a bad quad.
        let bad = quad_drag(
            Handle::Distort { hx: 1, hy: 1 },
            c0,
            (50.0, 30.0),
            (5.0, 5.0),
        );
        assert!(!convex(bad));
        assert!(inside_quad(c0, (30.0, 20.0)) && !inside_quad(c0, (0.0, 0.0)));
        // The homography sends the box corners to the quad's corners.
        let h = homography(R, c).unwrap();
        let p = apply_h(&h, (50.0, 30.0));
        assert!((p.0 - 58.0).abs() < 1e-3 && (p.1 - 30.0).abs() < 1e-3);
        let dist = |p: Pt| move |q: Pt| (p.0 - q.0).hypot(p.1 - q.1);
        assert_eq!(
            quad_hit(c0, (50.0, 30.0), dist((50.0, 30.0)), true, Mods::default()),
            Some(Handle::Perspective { hx: 1, hy: 1 })
        );
        assert_eq!(
            quad_hit(c0, (30.0, 20.0), dist((30.0, 20.0)), false, Mods::default()),
            Some(Handle::Move)
        );
    }

    #[test]
    fn the_reference_grid_names_nine_points() {
        assert_eq!(anchor_point(R, -1, -1), (10.0, 10.0));
        assert_eq!(anchor_point(R, 0, 0), (30.0, 20.0));
        assert_eq!(anchor_point(R, 1, 1), (50.0, 30.0));
        assert_eq!(anchor_of(R, (50.0, 10.0)), Some((1, -1)));
        assert_eq!(anchor_of(R, (33.0, 20.0)), None);
    }

    fn screen_corners(m: Transform, view: &impl View) -> [Pos2; 4] {
        corners(R, m).map(|q| view.screen(q))
    }

    #[test]
    fn the_knob_sits_above_the_top_middle_in_the_frames_own_axes() {
        let (foot, at) = knob(screen_corners(Transform::IDENTITY, &Id));
        assert_eq!(foot, egui::pos2(30.0, 10.0));
        assert!((at - egui::pos2(30.0, 10.0 - KNOB_STALK)).length() < 1e-3);
        // A quarter turn clockwise about the middle: the top side is now on the right, so the
        // knob points right.
        let turned = Transform::rotate_about(90.0, R.center());
        let (foot, at) = knob(screen_corners(turned, &Id));
        assert!((foot - egui::pos2(40.0, 20.0)).length() < 1e-3, "{foot:?}");
        assert!(
            (at - egui::pos2(40.0 + KNOB_STALK, 20.0)).length() < 1e-3,
            "{at:?}"
        );
        // Mirrored upside down: the box's top side is at the bottom of the screen.
        let flipped = Transform::scale_about(1.0, -1.0, R.center());
        let (foot, at) = knob(screen_corners(flipped, &Id));
        assert!((foot - egui::pos2(30.0, 30.0)).length() < 1e-3);
        assert!((at - egui::pos2(30.0, 30.0 + KNOB_STALK)).length() < 1e-3);
        // A frame with no width still has a knob, away from the bottom side.
        let c = [
            egui::pos2(5.0, 5.0),
            egui::pos2(5.0, 5.0),
            egui::pos2(5.0, 25.0),
            egui::pos2(5.0, 25.0),
        ];
        let (_, at) = knob(c);
        assert!((at - egui::pos2(5.0, 5.0 - KNOB_STALK)).length() < 1e-3);
        // The stalk is always KNOB_STALK screen points, whatever the zoom and the view's turn.
        let view = Zoomed { z: 4.0, deg: 30.0 };
        let (foot, at) = knob(screen_corners(turned, &view));
        assert!((foot.distance(at) - KNOB_STALK).abs() < 1e-3);
    }

    #[test]
    fn the_knob_turns_and_the_top_middle_square_still_scales() {
        let m = Transform::IDENTITY;
        let knob_at = knob(screen_corners(m, &Id)).1;
        for ctrl in [false, true] {
            assert_eq!(hit(R, m, knob_at, &Id, ctrl), Some(Handle::Rotate));
            assert_eq!(
                hit(R, m, knob_at + egui::vec2(KNOB_GRAB - 0.5, 0.0), &Id, ctrl),
                Some(Handle::Rotate)
            );
        }
        let mods = Mods {
            ctrl: true,
            alt: true,
            shift: true,
        };
        assert_eq!(hit_mods(R, m, knob_at, &Id, mods), Some(Handle::Rotate));
        // The square in the middle of the top side scales (Ctrl: skews), never turns.
        let top = egui::pos2(30.0, 10.0);
        assert_eq!(
            hit(R, m, top, &Id, false),
            Some(Handle::Scale { hx: 0, hy: -1 })
        );
        assert_eq!(
            hit(R, m, top - egui::vec2(0.0, 8.0), &Id, false),
            Some(Handle::Scale { hx: 0, hy: -1 })
        );
        assert_eq!(
            hit(R, m, top, &Id, true),
            Some(Handle::Skew { hx: 0, hy: -1 })
        );
        // Well beyond the knob: nothing.
        assert_eq!(hit(R, m, egui::pos2(30.0, -60.0), &Id, false), None);
    }

    #[test]
    fn hit_zones_follow_a_turned_frame_and_a_zoomed_turned_view() {
        let m = Transform::rotate_about(90.0, R.center());
        // Knob to the right, top-middle handle on the right side of the screen box.
        assert_eq!(
            hit(R, m, egui::pos2(40.0 + KNOB_STALK, 20.0), &Id, false),
            Some(Handle::Rotate)
        );
        assert_eq!(
            hit(R, m, egui::pos2(40.0, 20.0), &Id, false),
            Some(Handle::Scale { hx: 0, hy: -1 })
        );
        // At 400 % in a view turned 30 degrees every reach is still in screen points.
        let view = Zoomed { z: 4.0, deg: 30.0 };
        let c = screen_corners(m, &view);
        let knob_at = knob(c).1;
        assert_eq!(hit(R, m, knob_at, &view, false), Some(Handle::Rotate));
        let mid = Pos2::new(
            (c[0].x + c[1].x + c[2].x + c[3].x) / 4.0,
            (c[0].y + c[1].y + c[2].y + c[3].y) / 4.0,
        );
        for corner in c {
            let out = (corner - mid).normalized();
            // A few points outside the corner (past the handle): turn.
            let near = corner + out * (HANDLE_RADIUS + 8.0);
            assert_eq!(hit(R, m, near, &view, false), Some(Handle::Rotate));
            // On the corner itself: scale.
            assert!(matches!(
                hit(R, m, corner, &view, false),
                Some(Handle::Scale { .. })
            ));
            // Far away: nothing.
            assert_eq!(hit(R, m, corner + out * 60.0, &view, false), None);
        }
    }

    #[test]
    fn shift_snaps_the_resulting_angle_to_15_and_shift_ctrl_to_45_degrees() {
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let both = Mods {
            shift: true,
            ctrl: true,
            ..Mods::default()
        };
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(turn_step(Mods::default()), None);
        assert_eq!(turn_step(ctrl), None);
        assert_eq!(turn_step(shift), Some(15.0));
        assert_eq!(turn_step(both), Some(45.0));
        assert_eq!(snap_turn(7.0, 10.0, Mods::default()), 10.0);
        assert_eq!(snap_turn(7.0, 10.0, ctrl), 10.0);
        assert_eq!(snap_turn(7.0, 10.0, shift), 8.0);
        assert_eq!(snap_turn(7.0, 10.0, both), -7.0);
        assert_eq!(snap_turn(7.0, 30.0, both), 38.0);
        // Through `drag`: a box already at 10 degrees lands on whole steps.
        let pivot = R.center();
        let m0 = Transform::rotate_about(10.0, pivot);
        let pc = m0.apply(pivot);
        let grab = (pc.0 + 40.0, pc.1);
        let turned = |deg: f32, mods: Mods| {
            let (s, c) = deg.to_radians().sin_cos();
            let now = (pc.0 + 40.0 * c, pc.1 + 40.0 * s);
            drag(Handle::Rotate, R, m0, pivot, grab, now, mods)
                .unwrap()
                .rotation_degrees()
        };
        assert!((turned(23.0, Mods::default()) - 33.0).abs() < 1e-3);
        assert!((turned(23.0, shift) - 30.0).abs() < 1e-3);
        assert!((turned(23.0, both) - 45.0).abs() < 1e-3);
        assert!((turned(-31.0, both) - 0.0).abs() < 1e-3);
    }

    #[test]
    fn the_angle_label_reads_like_the_options_bar() {
        assert_eq!(angle_label(37.5), "37.5\u{b0}");
        assert_eq!(angle_label(-12.34), "-12.3\u{b0}");
        assert_eq!(angle_label(-0.01), "0.0\u{b0}");
        assert_eq!(angle_label(190.0), "-170.0\u{b0}");
        assert_eq!(angle_label(180.0), "180.0\u{b0}");
        assert_eq!(angle_label(-180.0), "180.0\u{b0}");
        assert_eq!(angle_label(359.96), "0.0\u{b0}");
        assert_eq!(angle_label(720.0 + 45.0), "45.0\u{b0}");
    }

    #[test]
    fn the_turn_cursor_bulges_away_from_the_frame_and_has_two_heads() {
        let at = egui::pos2(100.0, 100.0);
        for out in [
            egui::vec2(1.0, 1.0),
            egui::vec2(-3.0, 0.5),
            egui::vec2(0.0, 0.0),
        ] {
            let [arc, a, b] = rotate_cursor_lines(at, out);
            assert_eq!(arc.len(), 13);
            assert_eq!((a.len(), b.len()), (3, 3));
            for p in arc.iter().chain(&a).chain(&b) {
                assert!(p.distance(at) < 20.0, "{p:?}");
            }
            let u = if out.length() > 0.0 {
                out.normalized()
            } else {
                egui::vec2(0.0, -1.0)
            };
            // The middle of the arc lies beyond the pointer, its ends behind it.
            assert!((arc[6] - at).dot(u) > 2.0);
            assert!((arc[0] - at).dot(u) < (arc[6] - at).dot(u));
            // The heads end on the arc's ends.
            assert_eq!(a[1], arc[0]);
            assert!(b[1].distance(arc[12]) < 1e-3);
        }
    }
}
