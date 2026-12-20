//! The quick-start tiles of the empty workspace: New document, Make a meme, Open and Open
//! example, and three meme layouts as small cards. They only call what the menus and the New
//! Document dialog already do. Every tile is a keyboard-focusable, named control.

use crate::app::{Request, Ui};

/// Size of a tile.
pub const TILE: egui::Vec2 = egui::vec2(150.0, 64.0);

/// The meme layouts offered as small cards (ids of `memeui::LAYOUTS`).
pub const MEME_CARDS: [&str; 3] = ["top-and-bottom", "caption-bar", "two-rows"];

/// One tile: a title and a line of help. Returns its response (named for screen readers).
fn tile(ui: &mut egui::Ui, title: &str, sub: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(TILE, egui::Sense::click());
    let t = crate::theme::tokens();
    if ui.is_rect_visible(rect) {
        let fill = if response.is_pointer_button_down_on() {
            t.selection
        } else if response.hovered() || response.has_focus() {
            t.hover
        } else {
            t.raised
        };
        let radius = egui::CornerRadius::same(crate::theme::RADIUS_CARD);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0, t.pearl),
            egui::StrokeKind::Inside,
        );
        let inner = rect.shrink2(egui::vec2(12.0, 10.0));
        painter.text(
            inner.left_top(),
            egui::Align2::LEFT_TOP,
            title,
            egui::FontId::proportional(crate::theme::TEXT_TITLE),
            t.text,
        );
        painter.text(
            inner.left_bottom(),
            egui::Align2::LEFT_BOTTOM,
            sub,
            egui::FontId::proportional(crate::theme::TEXT_SMALL),
            t.text_dim,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{title}: {sub}"))
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Draws the tiles and the meme cards; does what a click asks.
pub fn quick_start(ui: &mut egui::Ui, app: &mut Ui) {
    // Tab from outside the welcome (nothing chosen yet, or the menu bar's logo, which egui
    // reaches first) goes to the first tile: the tiles are what the keyboard is for here.
    let area = ui.clip_rect();
    let tab_in = ui.input(|i| i.key_pressed(egui::Key::Tab) && !i.modifiers.shift)
        && ui.ctx().memory(|m| m.focused()).is_none_or(|f| {
            ui.ctx()
                .read_response(f)
                .is_none_or(|r| !area.contains_rect(r.rect))
        });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
        // Centred when the four tiles fit one row (the row is a left-to-right layout).
        let row = 4.0 * TILE.x + 3.0 * 10.0;
        ui.add_space(((ui.available_width() - row) / 2.0).max(0.0));
        let first = tile(ui, "New document", "Pick a size");
        if tab_in {
            first.request_focus();
        }
        if first.clicked() {
            app.request(Request::New);
        }
        if tile(ui, "Make a meme", "Layout, words, picture").clicked() {
            app.open_new_meme_dialog();
        }
        if tile(ui, "Open", "A file from disk").clicked() {
            app.request(Request::Open);
        }
        let example = tile(ui, "Open example", "A finished animation");
        egui::Popup::menu(&example).show(|ui| {
            for (id, title, _) in crate::effectexamples::EXAMPLES {
                let r = ui.button(title);
                let r = crate::theme::named(r, &format!("Open example {title}"));
                if r.clicked() {
                    if let Err(e) = app.open_example(id) {
                        app.message = Some(e);
                    }
                    ui.close();
                }
            }
        });
    });
    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        ui.add_space(((ui.available_width() - 540.0) / 2.0).max(0.0));
        ui.weak("Start a meme:");
        for id in MEME_CARDS {
            let Some(l) = crate::memeui::LAYOUTS.iter().find(|l| l.id == id) else {
                continue;
            };
            let r = ui
                .button(l.name)
                .on_hover_text("Make a meme with this layout");
            let r = crate::theme::named(r, &format!("New meme: {}", l.name));
            if r.clicked()
                && let Err(e) = app.meme_new(id)
            {
                app.message = Some(e);
            }
        }
    });
}

impl Ui {
    /// Opens the New Document dialog on its Meme category.
    pub fn open_new_meme_dialog(&mut self) {
        self.new_confirmed = true;
        let cat = crate::newdoc::MEME_CATEGORY;
        // The size shown beside the gallery is the picked layout's, not the dialog's default.
        let mut settings = crate::newdoc::NewDocSettings::default();
        if let Some(p) = crate::newdoc::CATEGORIES
            .iter()
            .filter(|c| c.name == cat)
            .flat_map(|c| c.presets.iter())
            .find(|p| p.name == "Top and bottom")
        {
            settings.apply_preset(p.width, p.height, p.unit, p.dpi);
        }
        self.new_dialog = Some(crate::newdoc::NewDocDialog {
            settings,
            category: cat.into(),
            scroll_to: Some(cat.into()),
            pinned: true,
            picked: Some((cat.into(), "Top and bottom".into())),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;

    #[test]
    fn the_cards_are_real_layouts() {
        for id in MEME_CARDS {
            assert!(crate::memeui::LAYOUTS.iter().any(|l| l.id == id), "{id}");
        }
    }

    /// The named buttons of the empty workspace at `size`, with the area the cards leave free
    /// (None = docked: the whole canvas), as (name, bounds).
    fn welcome_buttons(
        size: (f32, f32),
        free: Option<egui::Rect>,
    ) -> (Vec<(String, egui::Rect)>, egui::Rect) {
        let mut app = Ui::demo();
        app.start_empty();
        app.canvas_free = free;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
        let mut found = Vec::new();
        let mut canvas = screen;
        for i in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(f64::from(i) * 0.05),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        canvas = ui.max_rect();
                        crate::canvas::show(ui, &mut app);
                    });
            });
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                found.clear();
                for (_, n) in &update.nodes {
                    if n.role() == Role::Button
                        && let (Some(l), Some(b)) = (n.label(), n.bounds())
                    {
                        let r = egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        );
                        found.push((l.to_string(), r));
                    }
                }
            }
        }
        (found, free.unwrap_or(canvas))
    }

    #[test]
    fn the_welcome_tiles_are_named_and_stay_inside_the_free_canvas_at_two_sizes() {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let docked = None;
            // The floating layout leaves the middle: cards cover the sides and the bottom.
            let floating = Some(egui::Rect::from_min_max(
                egui::pos2(70.0, 60.0),
                egui::pos2(size.0 - 300.0, size.1 - 70.0),
            ));
            for free in [docked, floating] {
                let (buttons, area) = welcome_buttons(size, free);
                for want in [
                    "New document: Pick a size",
                    "Make a meme: Layout, words, picture",
                    "Open: A file from disk",
                    "Open example: A finished animation",
                    "New meme: Top and bottom",
                ] {
                    let Some((_, r)) = buttons.iter().find(|(n, _)| n == want) else {
                        panic!("no button {want:?} at {size:?} {free:?}: {buttons:?}");
                    };
                    assert!(
                        area.expand(1.0).contains_rect(*r),
                        "{want} at {r:?} leaves the free canvas {area:?} at {size:?}"
                    );
                }
                // The four tiles stand apart.
                let tiles: Vec<egui::Rect> = buttons
                    .iter()
                    .filter(|(n, _)| {
                        ["New document:", "Make a meme:", "Open:", "Open example:"]
                            .iter()
                            .any(|p| n.starts_with(p))
                    })
                    .map(|b| b.1)
                    .collect();
                assert_eq!(tiles.len(), 4);
                for (i, a) in tiles.iter().enumerate() {
                    for b in &tiles[i + 1..] {
                        assert!(!a.intersects(*b), "{a:?} overlaps {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_meme_tile_opens_the_new_document_dialog_on_the_meme_category() {
        let mut app = Ui::demo();
        app.start_empty();
        app.open_new_meme_dialog();
        let d = app.new_dialog.as_ref().unwrap();
        assert_eq!(d.category, crate::newdoc::MEME_CATEGORY);
        assert_eq!(d.scroll_to.as_deref(), Some(crate::newdoc::MEME_CATEGORY));
    }

    #[test]
    fn the_layout_cards_and_examples_make_documents_from_an_empty_workspace() {
        let mut app = Ui::demo();
        app.start_empty();
        app.meme_new(MEME_CARDS[1]).unwrap();
        assert!(app.has_document);
        assert!(!app.doc.meme_boxes().is_empty());
        let mut app = Ui::demo();
        app.start_empty();
        for (id, _, _) in crate::effectexamples::EXAMPLES {
            app.open_example(id).unwrap();
            assert!(app.has_document);
        }
    }
}
