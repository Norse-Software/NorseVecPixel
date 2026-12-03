//! Turning the view by hand, like turning a sheet of paper while drawing: hold R (or
//! Shift+Space) and drag on the canvas with the mouse or pen; the view turns about the middle
//! of the canvas, smoothly, following the pointer round. Letting go of the key returns to the
//! active tool, and nothing is drawn while the gesture lasts.
//!
//! R is also the Quick Selection tool's key. A short press of R (no drag) still picks the tool:
//! the tool is picked when the key is let go, and only when the view was not turned. Shift (with
//! R) or Ctrl turns in 15 degree steps. The status bar shows the angle; a click on it turns the
//! view back to 0 (as does Reset Canvas Rotation, Ctrl+Up by default).

use egui::{Key, Pos2, Rect, Vec2};

use crate::app::Ui;
use crate::keymap::{Action, Shortcut};

/// The step of a snapped turn, in degrees.
pub const SNAP_DEGREES: f32 = 15.0;

/// Pointer positions closer to the middle than this (points) give no angle: a tiny circle
/// round the pivot would spin the view wildly.
const DEAD_RADIUS: f32 = 6.0;

/// The key that holds the gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpinKey {
    R,
    ShiftSpace,
}

/// A gesture in progress.
#[derive(Clone, Debug)]
pub struct Spin {
    pub key: SpinKey,
    /// The action a short press of the key does (picking a tool), run when the key is let go
    /// without the view having been turned.
    pub deferred: Option<Action>,
    /// The view was turned during this gesture.
    pub turned: bool,
    /// The pointer of the frame before, while a button is held.
    last: Option<Pos2>,
    /// The view's rotation when the current drag began (radians).
    base: f32,
    /// How far the pointer went round since then (radians, not wrapped).
    raw: f32,
}

/// Whether a binding is the gesture's key, so that its action waits for the key to be let go.
pub(crate) fn holds(shortcut: Shortcut) -> bool {
    shortcut == Shortcut::key(Key::R)
}

/// Starts a gesture held by `key` (the key was just pressed). Returns true when the key press
/// belongs to the gesture (a repeat of the key while it is held counts too); false when no
/// gesture can start, and the key does what it always does.
pub(crate) fn begin(
    ctx: &egui::Context,
    ui: &mut Ui,
    key: SpinKey,
    deferred: Option<Action>,
) -> bool {
    if ui.view_spin.is_some() {
        return true;
    }
    // Not without a page, not while text is typed on the canvas, and not in the middle of a
    // stroke or a drag (the tool would never see the end of it).
    if !ui.has_document
        || ui.text_session.is_some()
        || ctx.input(|i| i.pointer.any_down())
        || ui.stylus.down
    {
        return false;
    }
    ui.view_spin = Some(Spin {
        key,
        deferred,
        turned: false,
        last: None,
        base: ui.view.rotation,
        raw: 0.0,
    });
    true
}

/// The keys of the gesture that no binding took: R when nothing is bound to it, and
/// Shift+Space. Called from `app::shortcuts` after the bindings, not while typing.
pub(crate) fn keys(ctx: &egui::Context, ui: &mut Ui) {
    if !ui.has_document {
        ui.view_spin = None;
        return;
    }
    if ui.text_session.is_some() {
        return;
    }
    if ctx.input(|i| i.modifiers.shift && i.key_down(Key::Space))
        && begin(ctx, ui, SpinKey::ShiftSpace, None)
    {
        // A focused button must not take the space as a click.
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::Space));
    }
    if ctx.input(|i| i.key_pressed(Key::R) && i.modifiers.is_none())
        && begin(ctx, ui, SpinKey::R, None)
    {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::R));
    }
}

/// The view turned by `raw` radians from `base` about the middle of the canvas: the new
/// rotation and the new pan (the page centre relative to the canvas middle), from the current
/// `rotation` and `pan`. With `snap` the result is a whole number of `SNAP_DEGREES`.
pub(crate) fn spun(rotation: f32, pan: Vec2, base: f32, raw: f32, snap: bool) -> (f32, Vec2) {
    let mut target = base + raw;
    if snap {
        let step = SNAP_DEGREES.to_radians();
        target = (target / step).round() * step;
    }
    let target = target.rem_euclid(std::f32::consts::TAU);
    let d = target - rotation;
    let (s, c) = d.sin_cos();
    (
        target,
        Vec2::new(c * pan.x - s * pan.y, s * pan.x + c * pan.y),
    )
}

/// The difference of two angles, wrapped to -pi..pi.
fn wrapped(d: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    (d + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI
}

/// The pointer while the gesture lasts: turns the view and keeps every press from the tools.
/// Returns true while the gesture owns the pointer (the tools see nothing then). `free` is the
/// part of the canvas the view works in; the view turns about its middle.
pub(crate) fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, free: Rect) -> bool {
    let Some(mut spin) = app.view_spin.take() else {
        return false;
    };
    let (down, pos, shift, ctrl, key_down) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.latest_pos(),
            i.modifiers.shift,
            i.modifiers.command,
            match spin.key {
                SpinKey::R => i.key_down(Key::R),
                SpinKey::ShiftSpace => i.key_down(Key::Space),
            },
        )
    });
    let down = down || app.stylus.down;
    let pivot = free.center();
    match (down, pos) {
        (true, Some(p)) if (p - pivot).length() >= DEAD_RADIUS => {
            if let Some(last) = spin.last {
                let a0 = (last - pivot).angle();
                let a1 = (p - pivot).angle();
                spin.raw += wrapped(a1 - a0);
                let snap = ctrl || (spin.key == SpinKey::R && shift);
                let (rotation, pan) =
                    spun(app.view.rotation, app.view.pan, spin.base, spin.raw, snap);
                if rotation != app.view.rotation {
                    spin.turned = true;
                    app.view.rotation = rotation;
                    app.view.pan = pan;
                    app.view.fitted = None;
                }
            }
            spin.last = Some(p);
        }
        (true, _) => {}
        (false, _) => {
            // Between drags: the next drag starts from the view as it is.
            spin.last = None;
            spin.base = app.view.rotation;
            spin.raw = 0.0;
        }
    }
    // A pen's points of this frame must never become dabs.
    app.stylus.trail.clear();
    if response.hovered() || down {
        ui.ctx().set_cursor_icon(if down {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    }
    if key_down || down {
        app.view_spin = Some(spin);
    } else if !spin.turned
        && let Some(action) = spin.deferred
    {
        // A short press: the key does what it is bound to (picks its tool).
        app.run_action(action);
    }
    true
}

/// The angle shown in the status bar: -180 < a <= 180, whole degrees.
pub(crate) fn angle_label(rotation: f32) -> String {
    let mut d = rotation.to_degrees().rem_euclid(360.0);
    if d > 180.0 {
        d -= 360.0;
    }
    let d = d.round();
    format!("{}°", if d == 0.0 { 0.0 } else { d })
}
