//! A round direction control: a dial with a hand that points where something falls (a text
//! shadow), set by pressing or dragging on the dial, plus a degree field beside it.
//!
//! Angles are in degrees, 0 = to the right, growing clockwise on screen (90 = down), so the
//! hand points the way an offset of (cos a, sin a) goes on the canvas (y grows downwards).

use egui::{Sense, Stroke, Ui, vec2};

use crate::theme::{FieldExt as _, Named, tokens};

/// Diameter of the dial, in points.
pub const DIAL: f32 = 40.0;

/// An offset (`dx`, `dy`) as an angle in degrees (0..360, see the module comment) and a length.
/// A zero offset has the angle `keep` (the direction cannot be read from it).
pub fn polar(dx: f32, dy: f32, keep: f32) -> (f32, f32) {
    let len = dx.hypot(dy);
    if !len.is_finite() || len < 1e-6 {
        return (normalise(keep), 0.0);
    }
    (normalise(dy.atan2(dx).to_degrees()), len)
}

/// The offset of length `len` in the direction `degrees`. Lengths below zero or not finite give
/// no offset; the result is rounded to 1/1000 px so a round trip does not drift.
pub fn offset(degrees: f32, len: f32) -> (f32, f32) {
    if !len.is_finite() || len <= 0.0 {
        return (0.0, 0.0);
    }
    let a = normalise(degrees).to_radians();
    let r = |v: f32| (v * 1000.0).round() / 1000.0;
    (r(len * a.cos()) + 0.0, r(len * a.sin()) + 0.0)
}

/// `degrees` brought into 0..360 (NaN gives 0).
pub fn normalise(degrees: f32) -> f32 {
    if !degrees.is_finite() {
        return 0.0;
    }
    let d = degrees.rem_euclid(360.0);
    if d >= 359.9995 { 0.0 } else { d }
}

/// The dial and its degree field for `degrees`; `name` is its name for screen readers (the
/// field is "`name` value"). Returns whether the angle changed. Shift while dragging snaps to
/// steps of 15 degrees; arrow keys turn by 1 degree (15 with Shift) while the dial has focus.
pub fn angle_wheel(ui: &mut Ui, degrees: &mut f32, name: &str) -> bool {
    let before = normalise(*degrees);
    let mut value = before;
    ui.horizontal(|ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(DIAL, DIAL), Sense::click_and_drag());
        let centre = rect.center();
        if let Some(p) = response.interact_pointer_pos()
            && (response.is_pointer_button_down_on() || response.clicked())
        {
            let d = p - centre;
            if d.length() > 2.0 {
                let mut a = normalise(d.y.atan2(d.x).to_degrees());
                if ui.input(|i| i.modifiers.shift) {
                    a = normalise((a / 15.0).round() * 15.0);
                }
                value = a;
            }
            response.request_focus();
        }
        if response.has_focus() {
            ui.input(|i| {
                for e in &i.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = e
                    {
                        let k = if modifiers.shift { 15.0 } else { 1.0 };
                        match key {
                            egui::Key::ArrowRight | egui::Key::ArrowDown => value += k,
                            egui::Key::ArrowLeft | egui::Key::ArrowUp => value -= k,
                            _ => {}
                        }
                    }
                }
            });
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
        }
        ui.input(|i| {
            use egui::accesskit::{Action, ActionData};
            value += i.num_accesskit_action_requests(response.id, Action::Increment) as f32;
            value -= i.num_accesskit_action_requests(response.id, Action::Decrement) as f32;
            for req in i.accesskit_action_requests(response.id, Action::SetValue) {
                if let Some(ActionData::NumericValue(v)) = req.data {
                    value = v as f32;
                }
            }
        });
        value = normalise(value);

        if ui.is_rect_visible(rect) {
            let t = tokens();
            let painter = ui.painter();
            let r = DIAL / 2.0 - 1.0;
            painter.circle(
                centre,
                r,
                t.input,
                Stroke::new(
                    1.0,
                    if response.hovered() {
                        t.field_edge_hover
                    } else {
                        t.field_edge
                    },
                ),
            );
            // Ticks every 45 degrees.
            for k in 0..8 {
                let a = (k as f32 * 45.0).to_radians();
                let dir = vec2(a.cos(), a.sin());
                painter.line_segment(
                    [centre + dir * (r - 3.0), centre + dir * (r - 1.0)],
                    Stroke::new(1.0, t.text_faint),
                );
            }
            let a = value.to_radians();
            let tip = centre + vec2(a.cos(), a.sin()) * (r - 4.0);
            painter.line_segment([centre, tip], Stroke::new(2.0, t.accent));
            painter.circle_filled(tip, 3.0, t.accent);
            painter.circle_filled(centre, 2.0, t.text_dim);
            crate::focusring::set_shape(ui.ctx(), response.id, rect, DIAL / 2.0);
        }
        let response = response
            .on_hover_cursor(egui::CursorIcon::Crosshair)
            .on_hover_text(
                "Direction: drag on the dial (Shift: 15 degree steps). 0 = right, 90 = down",
            );
        let shown = f64::from(value);
        response.widget_info(|| egui::WidgetInfo::slider(true, shown, name));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            use egui::accesskit::Action;
            node.set_min_numeric_value(0.0);
            node.set_max_numeric_value(360.0);
            node.set_numeric_value_step(1.0);
            node.add_action(Action::SetValue);
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
        });
        let _ = response.named(name);

        let mut field = value;
        if ui
            .add_field(
                egui::DragValue::new(&mut field)
                    .range(-360.0..=720.0)
                    .speed(1.0)
                    .max_decimals(1)
                    .suffix(" deg"),
            )
            .named(&format!("{name} value"))
            .changed()
        {
            value = normalise(field);
        }
    });
    *degrees = value;
    (value - before).abs() > 1e-4
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    #[test]
    fn offsets_and_directions_go_both_ways() {
        for (dx, dy) in [
            (10.0, 0.0),
            (0.0, 10.0),
            (-3.0, 4.0),
            (38.0, 35.0),
            (-7.5, -7.5),
        ] {
            let (a, l) = polar(dx, dy, 0.0);
            assert!((0.0..360.0).contains(&a));
            let (x, y) = offset(a, l);
            assert!(
                (x - dx).abs() < 0.002 && (y - dy).abs() < 0.002,
                "{dx},{dy}"
            );
        }
        assert_eq!(polar(10.0, 0.0, 0.0).0, 0.0, "right");
        assert!((polar(0.0, 10.0, 0.0).0 - 90.0).abs() < 1e-4, "down");
        assert!((polar(-10.0, 0.0, 0.0).0 - 180.0).abs() < 1e-4, "left");
        assert!((polar(0.0, -10.0, 0.0).0 - 270.0).abs() < 1e-4, "up");
        // No offset keeps the direction it had.
        assert_eq!(polar(0.0, 0.0, 135.0), (135.0, 0.0));
        assert_eq!(offset(45.0, 0.0), (0.0, 0.0));
        assert_eq!(offset(45.0, f32::NAN), (0.0, 0.0));
        assert_eq!(normalise(-90.0), 270.0);
        assert_eq!(normalise(720.0), 0.0);
        assert_eq!(normalise(f32::NAN), 0.0);
    }

    fn frame(ctx: &Context, events: Vec<Event>, deg: &mut f32) -> (bool, Rect) {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
            events,
            ..Default::default()
        };
        let mut changed = false;
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(raw, |ui| {
            changed = angle_wheel(ui, deg, "Shadow angle");
            rect = ui.min_rect();
        });
        out.textures_delta.clear();
        (changed, rect)
    }

    #[test]
    fn pressing_on_the_dial_points_the_hand_there() {
        let ctx = Context::default();
        crate::theme::apply(&ctx, crate::theme::Mode::Dark);
        let mut deg = 0.0f32;
        let (_, rect) = frame(&ctx, vec![], &mut deg);
        // The dial is the first thing in the row.
        let centre = egui::pos2(rect.left() + DIAL / 2.0, rect.top() + DIAL / 2.0);
        let below = centre + vec2(0.0, 12.0);
        let b = |pressed| Event::PointerButton {
            pos: below,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, vec![Event::PointerMoved(below)], &mut deg);
        let (changed, _) = frame(&ctx, vec![b(true)], &mut deg);
        assert!(changed);
        assert!((deg - 90.0).abs() < 0.5, "pressed below the middle: {deg}");
        // Dragging round to the left follows.
        let left = centre + vec2(-15.0, 0.0);
        frame(&ctx, vec![Event::PointerMoved(left)], &mut deg);
        frame(&ctx, vec![b(false)], &mut deg);
        assert!((deg - 180.0).abs() < 0.5, "dragged to the left: {deg}");
    }

    #[test]
    fn the_dial_and_its_field_have_names() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut deg = 30.0f32;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            angle_wheel(ui, &mut deg, "Shadow angle");
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("accesskit");
        let labels: Vec<String> = update
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().map(str::to_string))
            .collect();
        assert!(labels.iter().any(|l| l == "Shadow angle"), "{labels:?}");
        assert!(
            labels.iter().any(|l| l == "Shadow angle value"),
            "{labels:?}"
        );
    }
}
