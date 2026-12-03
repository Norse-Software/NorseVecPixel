//! On-canvas handles of a gradient fill layer (Move tool): two round handles show where the
//! gradient starts and ends; dragging one changes the fill live, and letting go records one
//! undo step. The geometry is in plain functions so it can be tested.

use egui::{Color32, Stroke};
use nvp_core::fill::{gradient_handles, gradient_reach};
use nvp_core::{FillData, GradientShape};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;

/// How close (screen points) the pointer must be to grab a handle.
const GRAB: f32 = 11.0;

/// The scale (percent) that makes the reach `len`; the inverse of `gradient_reach`.
fn scale_for(shape: GradientShape, len: f32, size: (f32, f32), dir: (f32, f32)) -> f32 {
    let unit = gradient_reach(shape, 1.0, size, dir).max(1e-3);
    (len / unit * 100.0).clamp(10.0, 1000.0)
}

/// The two handles of a gradient fill on a canvas of `size`, as canvas points; `None` for fills
/// that are not gradients.
pub fn handle_points(fill: &FillData, size: (f32, f32)) -> Option<[(f32, f32); 2]> {
    gradient_handles(fill, size)
}

/// The fill with handle `which` (0 = first, 1 = second) dragged to canvas point `to`, or `None`
/// when that would make no sense (not a gradient, a handle on top of the other one).
pub fn drag_handle(
    fill: &FillData,
    which: usize,
    to: (f32, f32),
    size: (f32, f32),
) -> Option<FillData> {
    let [a, b] = handle_points(fill, size)?;
    let FillData::Gradient {
        shape,
        angle,
        scale,
        center,
        ..
    } = fill
    else {
        return None;
    };
    let unit = |p: (f32, f32)| {
        [
            (p.0 / size.0).clamp(0.0, 1.0),
            (p.1 / size.1).clamp(0.0, 1.0),
        ]
    };
    let mut out = fill.clone();
    let FillData::Gradient {
        angle: new_angle,
        scale: new_scale,
        center: new_center,
        ..
    } = &mut out
    else {
        return None;
    };
    if *shape == GradientShape::Linear {
        // Both ends are handles: the dragged one moves, the other stays, the middle follows.
        let (p0, p1) = if which == 0 { (to, b) } else { (a, to) };
        let v = ((p1.0 - p0.0) / 2.0, (p1.1 - p0.1) / 2.0);
        let len = v.0.hypot(v.1);
        if len < 0.5 {
            return None;
        }
        *new_angle = v.1.atan2(v.0).to_degrees();
        let (sin, cos) = new_angle.to_radians().sin_cos();
        *new_scale = scale_for(*shape, len, size, (cos, sin));
        *new_center = unit(((p0.0 + p1.0) / 2.0, (p0.1 + p1.1) / 2.0));
    } else if which == 0 {
        // The first handle is the centre: everything else stays.
        *new_center = unit(to);
        *new_angle = *angle;
        *new_scale = *scale;
        let _ = center;
    } else {
        let c = (center[0] * size.0, center[1] * size.1);
        let v = (to.0 - c.0, to.1 - c.1);
        let len = v.0.hypot(v.1);
        if len < 0.5 {
            return None;
        }
        *new_angle = v.1.atan2(v.0).to_degrees();
        if *shape != GradientShape::Angle {
            let (sin, cos) = new_angle.to_radians().sin_cos();
            *new_scale = scale_for(*shape, len, size, (cos, sin));
        }
    }
    Some(out.sanitized())
}

fn canvas_size(app: &Ui) -> (f32, f32) {
    let (w, h) = app.doc.canvas_size();
    (w as f32, h as f32)
}

/// Handles the pointer for a selected gradient fill layer with the Move tool. Returns true while
/// a handle is being dragged (the Move tool must then leave the pointer alone).
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    use egui::PointerButton::Primary;
    if app.tool != Tool::Move {
        app.fill_grad_drag = None;
        return false;
    }
    if let Some((id, which)) = app.fill_grad_drag {
        let size = canvas_size(app);
        if let (Some(pos), Some(fill)) = (
            ui.input(|i| i.pointer.interact_pos()),
            app.doc.fill(id).cloned(),
        ) && let Some(new) = drag_handle(&fill, which, xf.to_doc(pos), size)
            && new != fill
        {
            if app.fill_edit.as_ref().is_none_or(|(e, _)| *e != id) {
                app.fill_edit = Some((id, fill));
            }
            let _ = app.doc.set_fill(id, new);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            app.fill_grad_drag = None;
            app.finish_fill_edit();
        }
        return true;
    }
    let Some(id) = app.fill_target() else {
        return false;
    };
    if !response.drag_started_by(Primary) {
        return false;
    }
    let (Some(press), Some(fill)) = (
        ui.input(|i| i.pointer.press_origin()),
        app.doc.fill(id).cloned(),
    ) else {
        return false;
    };
    let Some(points) = handle_points(&fill, canvas_size(app)) else {
        return false;
    };
    for (which, p) in points.iter().enumerate() {
        if xf.to_screen_pos(*p).distance(press) <= GRAB {
            app.fill_grad_drag = Some((id, which));
            return true;
        }
    }
    false
}

/// Draws the handles of the selected gradient fill layer (Move tool).
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if app.tool != Tool::Move {
        return;
    }
    let Some(id) = app.fill_target() else {
        return;
    };
    let Some(points) = app
        .doc
        .fill(id)
        .and_then(|f| handle_points(f, canvas_size(app)))
    else {
        return;
    };
    let [a, b] = points.map(|p| xf.to_screen_pos(p));
    painter.line_segment([a, b], Stroke::new(1.0, Color32::WHITE));
    painter.line_segment([a, b], Stroke::new(1.0, Color32::BLACK));
    for c in [a, b] {
        painter.circle_filled(c, 6.0, Color32::WHITE);
        painter.circle_stroke(
            c,
            6.0,
            Stroke::new(2.0, Color32::from_rgb(0xC0, 0x40, 0xC0)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(shape: GradientShape, angle: f32, scale: f32) -> FillData {
        let mut g = FillData::gradient([0.0; 3], [1.0; 3]);
        if let FillData::Gradient {
            shape: s,
            angle: a,
            scale: k,
            center,
            ..
        } = &mut g
        {
            *s = shape;
            *a = angle;
            *k = scale;
            *center = [0.4, 0.6];
        }
        g
    }

    #[test]
    fn dragging_a_handle_to_a_place_puts_it_there() {
        let size = (200.0, 120.0);
        for shape in GradientShape::ALL {
            let g = gradient(shape, 30.0, 80.0);
            let [a, b] = handle_points(&g, size).unwrap();
            // Drag the end handle somewhere else and read the handles back.
            let to = (150.0, 90.0);
            let moved = drag_handle(&g, 1, to, size).unwrap();
            let [a2, b2] = handle_points(&moved, size).unwrap();
            if shape == GradientShape::Angle {
                // The conic gradient only turns: the handle ends up in the pointer's direction.
                let c = (a2.0, a2.1);
                let want = (to.1 - c.1).atan2(to.0 - c.0);
                let got = (b2.1 - c.1).atan2(b2.0 - c.0);
                assert!((want - got).abs() < 1e-3, "angle handle turns");
            } else {
                assert!(
                    (b2.0 - to.0).abs() < 0.5 && (b2.1 - to.1).abs() < 0.5,
                    "{shape:?}: the end handle follows the pointer: {b2:?}"
                );
            }
            if shape == GradientShape::Linear {
                assert!(
                    (a2.0 - a.0).abs() < 0.5 && (a2.1 - a.1).abs() < 0.5,
                    "start stays"
                );
            }
            // And the first handle.
            let moved = drag_handle(&g, 0, (60.0, 50.0), size).unwrap();
            let [a3, b3] = handle_points(&moved, size).unwrap();
            assert!(
                (a3.0 - 60.0).abs() < 0.5 && (a3.1 - 50.0).abs() < 0.5,
                "{shape:?}"
            );
            if shape == GradientShape::Linear {
                assert!(
                    (b3.0 - b.0).abs() < 0.5 && (b3.1 - b.1).abs() < 0.5,
                    "end stays"
                );
            } else {
                // The centre moved; the direction and reach did not change.
                assert!(((b3.0 - a3.0) - (b.0 - a.0)).abs() < 0.5, "{shape:?}");
            }
        }
    }

    #[test]
    fn useless_drags_and_other_fills_change_nothing() {
        let size = (100.0, 100.0);
        let g = gradient(GradientShape::Radial, 0.0, 100.0);
        let [c, _] = handle_points(&g, size).unwrap();
        assert!(
            drag_handle(&g, 1, c, size).is_none(),
            "an end on the centre"
        );
        assert!(handle_points(&FillData::solid([0.0; 3]), size).is_none());
        assert!(drag_handle(&FillData::solid([0.0; 3]), 0, (1.0, 1.0), size).is_none());
        // Far away: the scale stops at its limit instead of growing without bound.
        let far = drag_handle(&g, 1, (1.0e6, 0.0), size).unwrap();
        assert!(matches!(far, FillData::Gradient { scale, .. } if scale <= 1000.0));
    }
}
