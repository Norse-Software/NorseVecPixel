//! The font size control: a slider and one combo field that holds the number (typed or dragged)
//! and the drop-down of the standard sizes. Used in the Text tool's options bar and in the Text window.

use crate::app::Ui;
use crate::slider::Slider;
use crate::theme::Named;

/// The sizes offered in the drop-down, in pixels.
pub const STANDARD_SIZES: [f32; 24] = [
    6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 32.0, 36.0, 48.0,
    60.0, 72.0, 96.0, 120.0, 144.0, 192.0, 240.0, 288.0,
];
/// The smallest and largest size that can be typed.
pub const MIN_SIZE: f32 = 4.0;
pub const MAX_SIZE: f32 = 2000.0;
/// Where the slider's track starts and ends (smaller and larger sizes are typed or picked).
/// The track is logarithmic, so equal distances are equal factors: 12 px sits near the left,
/// 100 px about in the middle, and large headings up to 1000 px are still on the track.
pub const TRACK_MIN: f32 = 6.0;
pub const TRACK_MAX: f32 = 1000.0;

/// How the size slider maps a size to a place on its track.
#[cfg(test)]
pub fn track_mapping() -> crate::slider::Mapping {
    crate::slider::Mapping::new(f64::from(TRACK_MIN), f64::from(TRACK_MAX), true, None)
}

/// The size control for `size`; `name` is its name for screen readers. Returns whether the size
/// changed this frame. A slider, then ONE combo field: the number (drag it or type) and the
/// chevron of the standard sizes inside the same frame. The list opens at the current size.
pub fn size_control(ui: &mut egui::Ui, size: &mut f32, name: &str) -> bool {
    let before = *size;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        changed |= ui
            .add(
                Slider::new(size, TRACK_MIN..=TRACK_MAX)
                    .logarithmic(true)
                    .field_range(f64::from(MIN_SIZE)..=f64::from(MAX_SIZE))
                    .max_decimals(1)
                    .show_value(false)
                    .width(110.0),
            )
            .named(name)
            .changed();
        let list = egui::Id::new(("font-size-list-opened", name));
        crate::theme::combo_field(ui, |ui| {
            let mut v = *size;
            let r = ui
                .add(
                    egui::DragValue::new(&mut v)
                        .range(MIN_SIZE..=MAX_SIZE)
                        .speed(0.25)
                        .max_decimals(1)
                        .suffix(" px"),
                )
                .named(&format!("{name} value"));
            if r.changed() {
                *size = v;
                changed = true;
            }
            let pick = egui::ComboBox::from_id_salt(("font-size-list", name))
                .selected_text("")
                .width(18.0)
                .height(320.0)
                .show_ui(ui, |ui| {
                    // The first frame of an open list scrolls the current size into view.
                    let first = !ui.data(|d| d.get_temp::<bool>(list).unwrap_or(false));
                    ui.data_mut(|d| d.insert_temp(list, true));
                    let mut picked = None;
                    for s in STANDARD_SIZES {
                        let current = (*size - s).abs() < 0.05;
                        let r = ui.selectable_label(current, format!("{s} px"));
                        if current && first {
                            r.scroll_to_me(Some(egui::Align::Center));
                        }
                        if r.clicked() {
                            picked = Some(s);
                        }
                    }
                    picked
                });
            if pick.inner.is_none() {
                ui.data_mut(|d| d.remove_temp::<bool>(list));
            }
            pick.response
                .clone()
                .named(&format!("{name}: standard sizes"))
                .on_hover_text("Standard sizes");
            if let Some(Some(s)) = pick.inner {
                *size = s;
                changed = true;
            }
        });
    });
    *size = clamp_size(*size);
    changed || *size != before
}

/// A size kept inside the range a text can have.
pub fn clamp_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(MIN_SIZE, MAX_SIZE)
    } else {
        MIN_SIZE
    }
}

impl Ui {
    /// The size the Text tool's options bar shows: of the selected text (or the text at the
    /// caret's start) while text is being edited, else the size the next new text gets.
    pub fn shown_text_size(&self) -> f32 {
        match &self.text_session {
            Some(s) => {
                let resolved = s.data.resolved(self.doc.styles());
                match self.text_selection_range() {
                    Some(r) => resolved.style_at(r.start).size.unwrap_or(resolved.size),
                    None => resolved.size,
                }
            }
            None => self.text_defaults.size,
        }
    }

    /// Sets the font size from the options bar: the selected text (or all of it) while text is
    /// being edited, else the size of the next new text.
    pub fn set_text_size(&mut self, size: f32) {
        let size = clamp_size(size);
        let range = self.text_selection_range();
        match self.text_session.as_mut() {
            Some(s) => {
                match range {
                    Some(r) => s.data.apply_style(
                        r,
                        &nvp_core::SpanStyle {
                            size: Some(size),
                            ..Default::default()
                        },
                    ),
                    None => s.data.size = size,
                }
                self.update_text(false);
            }
            None => self.text_defaults.size = size,
        }
    }

    /// The selected byte range of the text being edited, if anything is selected.
    fn text_selection_range(&self) -> Option<std::ops::Range<usize>> {
        let s = self.text_session.as_ref()?;
        let lib = self.fonts.get()?;
        let mut d = s.data.resolved(self.doc.styles());
        d.sanitize();
        let r = nvp_text::text_layout_in(lib, &d, Some(&s.frame))?.range(s.sel);
        (!r.is_empty()).then_some(r)
    }
}

/// The Text tool's part of the options bar: the font size, up front.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Size");
    let mut size = app.shown_text_size();
    if size_control(ui, &mut size, "Font size") {
        app.set_text_size(size);
    }
    if app.text_session.is_none() {
        crate::theme::caption(ui, "for new text");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

    fn frame(ctx: &Context, events: Vec<Event>, size: &mut f32, combo: &mut Rect) -> bool {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 700.0))),
            events,
            ..Default::default()
        };
        let mut changed = false;
        let mut out = ctx.run_ui(raw, |ui| {
            changed = size_control(ui, size, "Font size");
            // The combo button is the last widget of the row.
            *combo = ui.min_rect();
        });
        out.textures_delta.clear();
        changed
    }

    fn click(at: Pos2) -> Vec<Vec<Event>> {
        let b = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![vec![Event::PointerMoved(at)], vec![b(true)], vec![b(false)]]
    }

    #[test]
    fn picking_a_standard_size_from_the_list_sets_the_size() {
        let ctx = Context::default();
        crate::theme::apply(&ctx, crate::theme::Mode::Dark);
        let mut size = 13.0f32;
        let mut row = Rect::NOTHING;
        frame(&ctx, vec![], &mut size, &mut row);
        // The drop-down button sits at the right end of the row.
        let button = egui::pos2(row.right() - 10.0, row.center().y);
        for e in click(button) {
            frame(&ctx, e, &mut size, &mut row);
        }
        frame(&ctx, vec![], &mut size, &mut row);
        // The list opens below the button; find the 16 px row (in view without scrolling) by
        // asking the popup for its text.
        let mut target = None;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 700.0))),
            ..Default::default()
        };
        ctx.enable_accesskit();
        let out = ctx.run_ui(raw, |ui| {
            size_control(ui, &mut size, "Font size");
        });
        if let Some(update) = out.platform_output.accesskit_update {
            for (_, node) in &update.nodes {
                let text = node.label().or(node.value()).unwrap_or_default();
                if text == "16 px"
                    && let Some(b) = node.bounds()
                {
                    let ppp = ctx.pixels_per_point() as f64;
                    target = Some(egui::pos2(
                        ((b.x0 + b.x1) / 2.0 / ppp) as f32,
                        ((b.y0 + b.y1) / 2.0 / ppp) as f32,
                    ));
                }
            }
        }
        let target = target.expect("the list shows 16 px");
        let mut changed = false;
        for e in click(target) {
            changed |= frame(&ctx, e, &mut size, &mut row);
        }
        assert_eq!(size, 16.0);
        assert!(changed);
    }

    #[test]
    fn the_size_track_gives_common_sizes_room_and_reaches_big_headings() {
        let m = track_mapping();
        // Not half the track on tiny type: 12 px in the first fifth, 100 px near the middle,
        // 400 px well right of the middle, the end at 1000 px.
        assert!(m.place(12.0) < 0.2, "12 px at {}", m.place(12.0));
        assert!(
            (0.45..0.65).contains(&m.place(100.0)),
            "100 px at {}",
            m.place(100.0)
        );
        assert!(m.place(400.0) > 0.7 && m.place(400.0) < 0.95);
        assert!((m.value(1.0) - 1000.0).abs() < 1e-6);
        const { assert!(TRACK_MIN >= 6.0 && TRACK_MAX >= 800.0) };
        // The field still takes the whole range a text can have.
        const { assert!(MIN_SIZE <= TRACK_MIN && MAX_SIZE >= 2000.0) };
    }

    #[test]
    fn a_small_typed_size_below_the_track_is_kept() {
        let ctx = Context::default();
        let mut row = Rect::NOTHING;
        let mut size = 4.5f32;
        frame(&ctx, vec![], &mut size, &mut row);
        assert_eq!(size, 4.5, "below the track's start but a valid size");
    }

    #[test]
    fn sizes_are_kept_in_range_and_large_typed_sizes_survive() {
        let ctx = Context::default();
        let mut row = Rect::NOTHING;
        let mut size = 900.0f32;
        frame(&ctx, vec![], &mut size, &mut row);
        assert_eq!(size, 900.0, "past the track's end but a valid size");
        let mut size = 9000.0f32;
        frame(&ctx, vec![], &mut size, &mut row);
        assert_eq!(size, MAX_SIZE);
        let mut size = f32::NAN;
        frame(&ctx, vec![], &mut size, &mut row);
        assert_eq!(size, MIN_SIZE);
        assert!(STANDARD_SIZES.windows(2).all(|w| w[0] < w[1]));
        assert!(
            STANDARD_SIZES
                .iter()
                .all(|s| (MIN_SIZE..=MAX_SIZE).contains(s))
        );
    }

    #[test]
    fn the_options_bar_sets_the_size_of_the_next_new_text() {
        let mut app = Ui::demo();
        app.text_session = None;
        app.set_text_size(48.0);
        assert_eq!(app.shown_text_size(), 48.0);
        app.set_text_size(1.0e9);
        assert_eq!(app.shown_text_size(), MAX_SIZE);
    }
}
