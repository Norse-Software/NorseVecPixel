//! The two ends of the menu bar row: the logo (app icon + wordmark, a button that opens About)
//! at the start, and at the end the open document's name, its save state and the Autosave
//! switch.

use egui::{Align, Layout, RichText, Sense, Vec2};

use crate::app::{FileAction, Request, Ui};
use crate::docsave::{NEEDS_FILE, SaveStatus};
use crate::icons::Icon;
use crate::keymap::Action;
use crate::theme;

/// Height of the wordmark in the menu bar.
const WORDMARK_H: f32 = 15.0;
/// Side of the app icon in the menu bar.
const ICON: f32 = 20.0;

/// The logo at the start of the menu bar: one button, opens Help > About.
pub fn logo(ui: &mut egui::Ui, app: &mut Ui) {
    let t = theme::tokens();
    let word = Vec2::new(WORDMARK_H * crate::icons::WORDMARK_ASPECT, WORDMARK_H);
    let size = Vec2::new(6.0 + ICON + 6.0 + word.x + 6.0, ICON + 4.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = theme::named(response, "About Norse Vecpixel");
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, theme::RADIUS as f32, t.hover);
        }
        let icon = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 6.0, rect.center().y - ICON / 2.0),
            Vec2::splat(ICON),
        );
        crate::icons::app_icon(ICON).paint_at(ui, icon);
        let mark = egui::Rect::from_min_size(
            egui::pos2(icon.right() + 6.0, rect.center().y - word.y / 2.0),
            word,
        );
        crate::icons::wordmark(WORDMARK_H).paint_at(ui, mark);
    }
    if response.on_hover_text("About Norse Vecpixel").clicked() {
        app.about_open = true;
    }
}

/// Open, Save As and Save as three small icon buttons in the corner (drawn right to left, so
/// the order on screen is open, save as, save).
fn file_buttons(ui: &mut egui::Ui, app: &mut Ui) {
    let t = theme::tokens();
    let has = app.has_document;
    let button = |ui: &mut egui::Ui, icon: Icon, name: &str, tip: String, enabled: bool| {
        let b =
            egui::Button::image(icon.image(16.0, if enabled { t.text } else { t.text_disabled }))
                .min_size(egui::vec2(26.0, 22.0))
                .frame_when_inactive(false);
        let r = ui.add_enabled(enabled, b);
        let r = theme::named(r, name);
        r.on_hover_text(tip.clone())
            .on_disabled_hover_text(tip)
            .clicked()
    };
    if button(
        ui,
        Icon::Save,
        "Save",
        format!("Save{}", app.keymap.hint(Action::Save)),
        has,
    ) {
        app.save();
    }
    if button(
        ui,
        Icon::SaveAs,
        "Save As",
        format!("Save As…{}", app.keymap.hint(Action::SaveAs)),
        has,
    ) {
        app.ask_for_path(FileAction::Save);
    }
    if button(
        ui,
        Icon::FolderOpen,
        "Open",
        format!("Open…{}", app.keymap.hint(Action::Open)),
        true,
    ) {
        app.request(Request::Open);
    }
}

/// The end of the menu bar: "name.nvp · Saved 12:34   Autosave [switch]". Laid out right to left
/// so the switch always has its place and the name is cut first.
pub fn document_state(ui: &mut egui::Ui, app: &mut Ui) {
    let t = theme::tokens();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_space(4.0);
        file_buttons(ui, app);
        ui.add_space(6.0);
        if !app.has_document {
            return;
        }
        let eligible = app.autosave_eligible();
        let mut on = app.doc_autosave.on;
        let switch = ui
            .add_enabled_ui(eligible, |ui| theme::toggle_switch(ui, &mut on))
            .inner;
        let switch = theme::label_as(switch, "Autosave");
        let label = ui.add_enabled(
            eligible,
            egui::Label::new(RichText::new("Autosave").color(if eligible {
                t.text
            } else {
                t.text_disabled
            }))
            .sense(Sense::click())
            .selectable(false),
        );
        if label.clicked() {
            on = !on;
        }
        let tip = if eligible {
            "Save this document to its file by itself, a few seconds after each change"
        } else {
            NEEDS_FILE
        };
        // One hover-only area over the switch and its word, in an enabled state: egui's tooltip
        // for a DISABLED widget depends on the pointer test of a widget that senses nothing, and
        // it did not show. A hover sense never blocks the clicks beneath it.
        let both = switch.rect.union(label.rect);
        let hover = ui.interact(both, ui.id().with("autosave_hover"), Sense::hover());
        hover.on_hover_text(tip);
        if on != app.doc_autosave.on
            && let Err(e) = app.set_doc_autosave(on)
        {
            app.message = Some(e);
        }
        ui.add_space(10.0);
        let (name, state) = app.doc_state_text();
        let failed = matches!(app.doc_autosave.status, SaveStatus::Failed(_));
        let small = egui::FontId::proportional(theme::TEXT_SMALL + 1.0);
        if !state.is_empty() {
            let colour = if failed { t.danger } else { t.text_dim };
            let r = ui.add(
                egui::Label::new(RichText::new(&state).font(small.clone()).color(colour))
                    .truncate(),
            );
            let w = r.rect.width();
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::new("top_doc_state_shown"), (state.clone(), w))
            });
            if failed {
                r.on_hover_text(state.clone());
            }
            ui.label(
                RichText::new("·")
                    .font(small.clone())
                    .color(t.text_disabled),
            );
        }
        let dirty = if app.is_dirty() { " *" } else { "" };
        let text = format!("{name}{dirty}");
        let full = |s: &str| {
            ui.painter()
                .layout_no_wrap(s.to_string(), small.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        };
        let (name_full, state_full) = (full(&text), full(&state));
        let shown = ui.add(
            egui::Label::new(RichText::new(text).font(small.clone()).color(t.text)).truncate(),
        );
        // What the whole row would take with the name and state not cut (the floating top bar
        // folds its other parts to give it that).
        let used = ui.min_rect().width();
        let state_cut = if state.is_empty() {
            0.0
        } else {
            (state_full - state_shown_width(ui, &state)).max(0.0)
        };
        let need = used + (name_full - shown.rect.width()).max(0.0) + state_cut;
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(DOC_STATE_NEED), need));
        #[cfg(test)]
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                egui::Id::new("test_doc_name"),
                (name_full, shown.rect.width()),
            )
        });
    });
}

const DOC_STATE_NEED: &str = "top_doc_state_need";

/// The width the document state at the end of the top bar needed in the last frame to show the
/// whole name and state (`None` before it was drawn with a document).
pub fn doc_state_need(ctx: &egui::Context) -> Option<f32> {
    ctx.data(|d| d.get_temp(egui::Id::new(DOC_STATE_NEED)))
}

/// The width the state label ("Saved 12:34") was drawn at this frame.
fn state_shown_width(ui: &egui::Ui, state: &str) -> f32 {
    ui.data(|d| d.get_temp::<(String, f32)>(egui::Id::new("top_doc_state_shown")))
        .filter(|(s, _)| s == state)
        .map_or(0.0, |(_, w)| w)
}

/// Width of the command search field in the floating top bar.
pub const SEARCH_WIDTH: f32 = 220.0;

/// The "Search commands  Ctrl+K" field of the floating top bar. It is a button that looks like
/// a field: a click opens the command palette (the same as its shortcut), which does the
/// searching. `compact` draws only the magnifier (a short row); otherwise the field is `width`
/// points wide.
pub fn command_search(ui: &mut egui::Ui, app: &mut Ui, compact: bool, width: f32) {
    let t = theme::tokens();
    let key = app
        .keymap
        .get(Action::CommandPalette)
        .map(|s| s.label())
        .unwrap_or_default();
    let tip = if key.is_empty() {
        "Find any command by name".to_string()
    } else {
        format!("Find any command by name ({key})")
    };
    if compact {
        let b = egui::Button::image(Icon::Magnifier.image(16.0, t.text_dim))
            .min_size(Vec2::splat(theme::CONTROL))
            .frame_when_inactive(false);
        let r = theme::named(ui.add(b), "Search commands");
        if r.on_hover_text(tip).clicked() {
            app.open_palette();
        }
        return;
    }
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, theme::CONTROL), Sense::click());
    let response = theme::named(response, "Search commands");
    if ui.is_rect_visible(rect) {
        let edge = if response.hovered() {
            t.field_edge_hover
        } else {
            t.field_edge
        };
        let p = ui.painter();
        p.rect(
            rect,
            theme::RADIUS as f32,
            t.input,
            egui::Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
        let icon = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 16.0, rect.center().y),
            Vec2::splat(16.0),
        );
        Icon::Magnifier.image(16.0, t.text_dim).paint_at(ui, icon);
        let font = egui::FontId::proportional(theme::TEXT_BODY);
        let mut x_end = rect.right() - 6.0;
        if !key.is_empty() {
            let chip_font = egui::FontId::proportional(theme::TEXT_CAPTION);
            let g = p.layout_no_wrap(key.clone(), chip_font, t.text_dim);
            let chip = egui::Rect::from_min_size(
                egui::pos2(
                    rect.right() - 6.0 - g.size().x - 10.0,
                    rect.center().y - 9.0,
                ),
                Vec2::new(g.size().x + 10.0, 18.0),
            );
            p.rect_filled(chip, 4.0, t.raised);
            p.galley(
                egui::pos2(chip.left() + 5.0, chip.center().y - g.size().y / 2.0),
                g,
                t.text_dim,
            );
            x_end = chip.left() - 6.0;
        }
        let mut job =
            egui::text::LayoutJob::simple_singleline("Search commands".into(), font, t.text_faint);
        job.wrap = egui::text::TextWrapping {
            max_width: (x_end - icon.right() - 8.0).max(10.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let g = p.layout_job(job);
        p.galley(
            egui::pos2(icon.right() + 8.0, rect.center().y - g.size().y / 2.0),
            g,
            t.text_faint,
        );
    }
    if response.on_hover_text(tip).clicked() {
        app.open_palette();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::Document;

    /// Draws the menu bar once and returns what AccessKit says about the Autosave switch:
    /// (enabled, on).
    fn switch_state(app: &mut Ui) -> Option<(bool, bool)> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            crate::menus::menu_bar(ui, app);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update?;
        update.nodes.iter().find_map(|(_, node)| {
            (node.label() == Some("Autosave") && node.role() == egui::accesskit::Role::CheckBox)
                .then(|| {
                    (
                        !node.is_disabled(),
                        node.toggled() == Some(egui::accesskit::Toggled::True),
                    )
                })
        })
    }

    #[test]
    fn the_switch_is_disabled_until_the_first_save_and_usable_after() {
        let mut app = Ui::new();
        app.create_document(Document::new(20, 20, 72.0));
        assert_eq!(switch_state(&mut app), Some((false, false)));
        let dir = std::env::temp_dir().join(format!("nvp-topbar-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        app.settings_file = Some(dir.join("settings.txt"));
        app.save_nvp(dir.join("a.nvp")).unwrap();
        assert_eq!(switch_state(&mut app), Some((true, false)));
        app.set_doc_autosave(true).unwrap();
        assert_eq!(switch_state(&mut app), Some((true, true)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Hovering the disabled switch (no file yet) shows the tooltip that says what to do.
    #[test]
    fn the_disabled_switch_explains_itself_on_hover() {
        let mut app = Ui::new();
        app.create_document(Document::new(20, 20, 72.0));
        let ctx = egui::Context::default();
        ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let run = |ctx: &egui::Context, app: &mut Ui, t: f64, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| crate::menus::menu_bar(ui, app));
            out.textures_delta.clear();
            out
        };
        ctx.enable_accesskit();
        let out = run(&ctx, &mut app, 0.0, vec![]);
        let bounds = out
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                (n.label() == Some("Autosave"))
                    .then(|| n.bounds())
                    .flatten()
            })
            .expect("switch");
        let at = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        let mut seen = false;
        for i in 1..8 {
            let ev = if i == 1 {
                vec![egui::Event::PointerMoved(at)]
            } else {
                vec![]
            };
            run(&ctx, &mut app, f64::from(i) * 0.3, ev);
            seen |= ctx.memory(|m| m.layer_ids().any(|l| l.order == egui::Order::Tooltip));
        }
        assert!(seen, "no tooltip over the disabled Autosave switch");
    }

    /// The command search field is named and a click on it (or on its compact form) opens the
    /// command palette.
    #[test]
    fn the_command_search_opens_the_palette() {
        for compact in [false, true] {
            let mut app = Ui::new();
            let mut rig = crate::colourfield_tests::Rig::new();
            let mut draw = |u: &mut egui::Ui| command_search(u, &mut app, compact, SEARCH_WIDTH);
            rig.frame(vec![], &mut draw);
            rig.frame(vec![], &mut draw);
            let field = rig.find("Search commands");
            rig.click(field.center(), &mut draw);
            drop(draw);
            assert!(
                app.cmd_palette.open,
                "compact {compact}: palette not opened"
            );
        }
    }

    #[test]
    fn the_logo_and_the_switch_have_names() {
        let mut app = Ui::new();
        app.create_document(Document::new(20, 20, 72.0));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::menus::menu_bar(ui, &mut app);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("accesskit");
        let labels: Vec<String> = update
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().map(|l| l.to_string()))
            .collect();
        for want in [
            "About Norse Vecpixel",
            "Autosave",
            "Open",
            "Save",
            "Save As",
        ] {
            assert!(labels.iter().any(|l| l == want), "{want}: {labels:?}");
        }
    }

    /// At 1280 points (and narrower) the logo, every menu and the switch all fit on the row and
    /// do not overlap: the document name is what gives way.
    #[test]
    fn the_row_fits_a_small_window() {
        for width in [1280.0, 1000.0] {
            let mut app = Ui::new();
            app.create_document(Document::new(20, 20, 72.0));
            app.current_path = Some(std::path::PathBuf::from(
                "/tmp/a-very-long-file-name-that-would-push-everything-out-of-the-way.nvp",
            ));
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 720.0),
                )),
                ..Default::default()
            };
            let mut found = None;
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| crate::menus::menu_bar(ui, &mut app));
                out.textures_delta.clear();
                found = out.platform_output.accesskit_update;
            }
            let update = found.expect("accesskit");
            let bounds = |label: &str| {
                update.nodes.iter().find_map(|(_, n)| {
                    (n.label() == Some(label) || n.value() == Some(label))
                        .then(|| n.bounds())
                        .flatten()
                })
            };
            let switch = bounds("Autosave").expect("switch");
            let help = bounds("Help").expect("Help menu");
            let logo = bounds("About Norse Vecpixel").expect("logo");
            assert!(switch.x1 <= f64::from(width) + 0.5, "{width}: {switch:?}");
            assert!(
                help.x1 < switch.x0,
                "{width}: Help {help:?} switch {switch:?}"
            );
            assert!(logo.x1 <= bounds("File").expect("File").x0 + 0.5);
        }
    }
}
