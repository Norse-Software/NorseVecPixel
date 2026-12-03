//! One focus ring for the keyboard.
//!
//! egui draws a focused control with its "active" look, the same look as a control under a
//! pressed mouse button, so every click used to flash the accent. The style now draws pressed
//! controls in the neutral selection only (`theme::apply`), and this module paints ONE ring
//! round the focused control at the end of the frame: 2 pt of accent (2.5 pt in high contrast)
//! 2 pt away from the control, and only while the keyboard is being used to move between
//! controls (Tab or an arrow key was pressed; a pointer press hides it again), like the
//! "focus-visible" rule of web pages.
//!
//! A text field being typed in shows its own accent edge instead (`theme::field`), so no ring
//! is drawn round it. Controls that are not rectangles say where their ring goes with
//! `set_shape` (the round slider thumb, the pill of a switch).

use egui::{Context, CornerRadius, Event, Id, Key, Rect, Stroke, StrokeKind};

/// Space between a control and its ring.
pub const GAP: f32 = 2.0;
/// Width of the ring (the high-contrast look uses `WIDTH_HIGH_CONTRAST`).
pub const WIDTH: f32 = 2.0;
pub const WIDTH_HIGH_CONTRAST: f32 = 2.5;

fn flag_id() -> Id {
    Id::new("focus_ring_keyboard")
}

fn shape_id(id: Id) -> Id {
    Id::new(("focus_ring_shape", id))
}

fn skip_id(id: Id) -> Id {
    Id::new(("focus_ring_skip", id))
}

/// No ring for `id` this frame: a surface that owns the keys (the canvas while text is typed
/// on it) shows its caret, not a ring round the whole surface.
pub fn skip(ctx: &Context, id: Id) {
    // The pass number is read first: the context is locked while `data_mut` runs.
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(skip_id(id), pass));
}

/// Whether the ring shows: the keyboard moved the focus since the last pointer press.
pub fn visible(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(flag_id()).unwrap_or(false))
}

/// Reads this frame's input: Tab and the arrow keys show the ring, a pointer press hides it.
/// Called once at the start of every frame.
pub fn begin_frame(ctx: &Context) {
    let mut on = visible(ctx);
    ctx.input(|i| {
        for e in &i.events {
            match e {
                Event::Key {
                    key:
                        Key::Tab | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight,
                    pressed: true,
                    ..
                } => on = true,
                Event::PointerButton { pressed: true, .. } | Event::Touch { .. } => on = false,
                _ => {}
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(flag_id(), on));
}

/// A key that egui also uses to move the keyboard focus (Tab, the arrows) was taken by a
/// shortcut this frame (Tab shows or hides the panels): the focus stays where it was and no ring
/// shows for it. Must run before any control of the frame is drawn (egui moves the focus to the
/// next control that asks for it while the frame is laid out).
pub fn cancel_key_move(ctx: &Context) {
    ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    ctx.data_mut(|d| d.insert_temp(flag_id(), false));
}

/// For a control whose ring is not round its whole rectangle: the ring goes round `rect` with
/// corners of `radius` (both without the gap) while `id` has the focus.
pub fn set_shape(ctx: &Context, id: Id, rect: Rect, radius: f32) {
    ctx.data_mut(|d| d.insert_temp(shape_id(id), (rect, radius)));
}

/// Where the ring of the focused control goes this frame, if one shows: (layer, ring
/// rectangle including the gap, corner radius, clip rectangle).
pub fn ring(ctx: &Context) -> Option<(egui::LayerId, Rect, f32, Rect)> {
    if !visible(ctx) {
        return None;
    }
    let id = ctx.memory(|m| m.focused())?;
    if ctx.data(|d| d.get_temp::<u64>(skip_id(id))) == Some(ctx.cumulative_pass_nr()) {
        return None;
    }
    // A text field shows that it takes the typing with its own edge.
    if egui::TextEdit::load_state(ctx, id).is_some() {
        return None;
    }
    let widget = ctx.read_response(id)?;
    if !widget.interact_rect.is_positive() {
        return None;
    }
    let (rect, radius) = ctx
        .data(|d| d.get_temp::<(Rect, f32)>(shape_id(id)))
        .unwrap_or((widget.rect, f32::from(crate::theme::RADIUS)));
    Some((
        widget.layer_id,
        rect.expand(GAP),
        radius + GAP,
        widget.interact_rect.expand(GAP + WIDTH_HIGH_CONTRAST + 1.0),
    ))
}

/// Paints the ring round the focused control. Called once at the end of every frame.
pub fn paint(ctx: &Context) {
    let Some((layer, rect, radius, clip)) = ring(ctx) else {
        return;
    };
    let t = crate::theme::tokens();
    let width = if crate::theme::mode() == crate::theme::Mode::HighContrast {
        WIDTH_HIGH_CONTRAST
    } else {
        WIDTH
    };
    ctx.layer_painter(layer).with_clip_rect(clip).rect_stroke(
        rect,
        CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
        Stroke::new(width, t.focus),
        StrokeKind::Outside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, PointerButton, RawInput, pos2, vec2};

    fn key(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// Two buttons and a text field; returns the ring after the frame with `events`.
    fn frame(ctx: &Context, events: Vec<Event>) -> Option<(egui::LayerId, Rect, f32, Rect)> {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
            events,
            ..Default::default()
        };
        let mut ring_now = None;
        let mut text = String::from("Layer 1");
        let mut out = ctx.run_ui(raw, |ui| {
            begin_frame(ui.ctx());
            let _ = ui.button("First");
            let _ = ui.button("Second");
            ui.add(egui::TextEdit::singleline(&mut text).id(Id::new("field")));
            ring_now = ring(ui.ctx());
        });
        out.textures_delta.clear();
        ring_now
    }

    #[test]
    fn the_ring_shows_for_keyboard_focus_only() {
        let ctx = Context::default();
        frame(&ctx, vec![]);
        // Tab moves the focus to the first button: a ring.
        frame(&ctx, vec![key(Key::Tab)]);
        let r = frame(&ctx, vec![]);
        assert!(r.is_some(), "a ring after Tab");
        let (_, rect, radius, _) = r.unwrap();
        assert_eq!(radius, f32::from(crate::theme::RADIUS) + GAP);
        assert!(rect.width() > 20.0);
        // A click somewhere hides it, even though a control may still have the focus.
        let at = pos2(300.0, 250.0);
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, vec![Event::PointerMoved(at), press(true)]);
        frame(&ctx, vec![press(false)]);
        assert!(frame(&ctx, vec![]).is_none(), "no ring after a mouse press");
        assert!(!visible(&ctx));
    }

    #[test]
    fn a_text_field_being_typed_in_gets_no_ring() {
        let ctx = Context::default();
        frame(&ctx, vec![]);
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, vec![key(Key::ArrowLeft)]);
        assert!(visible(&ctx));
        assert!(frame(&ctx, vec![]).is_none());
    }

    #[test]
    fn a_control_can_say_where_its_ring_goes() {
        let ctx = Context::default();
        let id = Id::new("knob");
        let raw = || RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
            events: vec![key(Key::ArrowRight)],
            ..Default::default()
        };
        let mut got = None;
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw(), |ui| {
                begin_frame(ui.ctx());
                let (rect, r) = ui.allocate_exact_size(vec2(100.0, 20.0), egui::Sense::click());
                let r = ui.interact(rect, id, r.sense);
                r.request_focus();
                set_shape(
                    ui.ctx(),
                    id,
                    Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
                    8.0,
                );
                got = ring(ui.ctx());
            });
            out.textures_delta.clear();
        }
        let (_, rect, radius, _) = got.expect("a ring");
        assert_eq!(rect.width(), 16.0 + 2.0 * GAP);
        assert_eq!(radius, 8.0 + GAP);
    }
}
