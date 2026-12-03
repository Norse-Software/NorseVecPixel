//! Straight lines with Shift: after a stroke with the Brush, Eraser or Pencil, Shift+click draws
//! a straight line from where that stroke ended to the click (Shift+Ctrl keeps its angle to
//! 15 degree steps). With the brush tools the line is the start of an ordinary stroke (one undo
//! step, and a drag after the Shift+click goes on from there); with the Pencil it is a straight
//! vector path. While Shift is held the line to come is shown from the last end to the pointer.

use nvp_core::LayerId;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;

/// What kind of stroke left the end point: a line only joins a stroke of the same kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    /// Brush or Eraser on a layer's pixels.
    Paint,
    /// Brush or Eraser on a layer mask.
    Mask,
    /// The Pencil (a vector path).
    Pencil,
}

/// Where the last stroke ended, in document (canvas) coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineFrom {
    pub kind: LineKind,
    /// The layer painted on (None for the Pencil, which makes a new shape each time).
    pub layer: Option<LayerId>,
    pub at: (f32, f32),
}

/// The angle step of Shift+Ctrl, in degrees.
pub const ANGLE_STEP: f32 = 15.0;

/// `to`, turned about `from` to the nearest multiple of 15 degrees (the length is kept).
pub fn constrain(from: (f32, f32), to: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = dx.hypot(dy);
    if len <= f32::EPSILON || !len.is_finite() {
        return to;
    }
    let step = ANGLE_STEP.to_radians();
    let a = (dy.atan2(dx) / step).round() * step;
    (from.0 + len * a.cos(), from.1 + len * a.sin())
}

/// The point a Shift+click at `to` really goes to: constrained when Ctrl is held too.
pub fn target(from: (f32, f32), to: (f32, f32), mods: egui::Modifiers) -> (f32, f32) {
    if mods.command || mods.ctrl {
        constrain(from, to)
    } else {
        to
    }
}

/// The start of a line for a stroke of `kind` on `layer` that starts now: the last end point,
/// when Shift is held and the last stroke was of the same kind on the same layer.
pub fn start(
    app: &Ui,
    kind: LineKind,
    layer: Option<LayerId>,
    mods: egui::Modifiers,
) -> Option<(f32, f32)> {
    if !mods.shift {
        return None;
    }
    app.line_from
        .filter(|l| l.kind == kind && l.layer == layer)
        .map(|l| l.at)
        .filter(|p| p.0.is_finite() && p.1.is_finite())
}

/// Notes where a stroke of `kind` on `layer` is now (its last point).
pub fn note(app: &mut Ui, kind: LineKind, layer: Option<LayerId>, at: (f32, f32)) {
    if at.0.is_finite() && at.1.is_finite() {
        app.line_from = Some(LineFrom { kind, layer, at });
    }
}

/// The kind of line the current tool and target would draw, if any.
fn current(app: &Ui) -> Option<(LineKind, Option<LayerId>)> {
    match app.tool {
        Tool::Brush | Tool::Eraser => {
            if app.quick_mask.is_some() {
                None
            } else if let Some(layer) = app.editable_mask_layer() {
                Some((LineKind::Mask, Some(layer)))
            } else {
                app.editable_pixel_layer()
                    .map(|layer| (LineKind::Paint, Some(layer)))
            }
        }
        Tool::Pencil => Some((LineKind::Pencil, None)),
        _ => None,
    }
}

/// Shows the line a Shift+click would draw, from the last end to the pointer.
pub fn draw(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf) {
    let (mods, hover) = ui.input(|i| (i.modifiers, i.pointer.hover_pos()));
    let Some(hover) = hover.filter(|p| painter.clip_rect().contains(*p)) else {
        return;
    };
    if ui.input(|i| i.pointer.any_down()) {
        return;
    }
    let Some((kind, layer)) = current(app) else {
        return;
    };
    let Some(from) = start(app, kind, layer, mods) else {
        return;
    };
    let to = target(from, xf.to_doc(hover), mods);
    let (a, b) = (xf.to_screen(from.0, from.1), xf.to_screen(to.0, to.1));
    painter.line_segment(
        [a, b],
        egui::Stroke::new(3.0, egui::Color32::from_black_alpha(140)),
    );
    painter.line_segment([a, b], egui::Stroke::new(1.0, egui::Color32::WHITE));
    painter.circle_stroke(a, 3.0, egui::Stroke::new(1.0, egui::Color32::WHITE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constrain_turns_to_fifteen_degree_steps_and_keeps_the_length() {
        let from = (10.0, 10.0);
        let to = constrain(from, (110.0, 14.0));
        assert!(
            (to.1 - 10.0).abs() < 1e-3,
            "near horizontal snaps flat: {to:?}"
        );
        assert!((to.0 - 10.0 - 100.08).abs() < 0.01, "length kept: {to:?}");
        let to = constrain(from, (10.0 + 100.0, 10.0 + 120.0));
        let angle = (to.1 - 10.0).atan2(to.0 - 10.0).to_degrees();
        assert!(
            (angle - 45.0).abs() < 1e-3,
            "50 degrees snaps to 45: {angle}"
        );
        let to = constrain(from, (12.0, 200.0));
        assert!(
            (to.0 - 10.0).abs() < 1e-3,
            "near vertical snaps straight down"
        );
        assert_eq!(constrain(from, from), from);
    }
}
