//! The row of recently used documents (with a small picture of each) that the start screen and
//! the empty workspace show, so work can go on with one click.

use egui::{Color32, RichText, Sense, Vec2};

use crate::app::{Request, Ui};

/// How many documents the row shows at most.
pub const SHOWN: usize = 8;
const CARD: Vec2 = Vec2::new(148.0, 104.0);

/// The cards: most recent first. A click opens the document. Returns after drawing.
pub fn recent_row(ui: &mut egui::Ui, app: &mut Ui) {
    let paths: Vec<std::path::PathBuf> = app.recent.paths().iter().take(SHOWN).cloned().collect();
    if paths.is_empty() {
        // Nothing yet: one quiet row instead of an empty band.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 48.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new("Recent documents").strong().size(15.0));
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Documents you open or save show up here.")
                        .color(crate::theme::tokens().text_faint),
                );
                ui.add_space(8.0);
                if ui
                    .button("Open…")
                    .on_hover_text("Browse for a file")
                    .clicked()
                {
                    app.request(Request::Open);
                }
            },
        );
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Recent documents").strong().size(15.0));
        if ui
            .add(egui::Button::new("See more…").frame(false))
            .on_hover_text("Browse for a file")
            .clicked()
        {
            app.request(Request::Open);
        }
    });
    ui.add_space(4.0);
    let ctx = ui.ctx().clone();
    let thumbs = app
        .recent_thumbs
        .get_or_insert_with(|| crate::thumbs::Thumbs::new(&ctx));
    let mut open = None;
    egui::ScrollArea::horizontal()
        .id_salt("recent_row")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for path in &paths {
                    let exists = path.exists();
                    let name = path
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    ui.vertical(|ui| {
                        let (rect, response) = ui.allocate_exact_size(CARD, Sense::click());
                        let fill = if response.hovered() && exists {
                            ui.visuals().widgets.hovered.bg_fill
                        } else {
                            crate::theme::tokens().raised
                        };
                        ui.painter().rect_filled(rect, 6.0, fill);
                        if crate::thumbs::previewable(path) && exists {
                            if let Some((tex, _)) = thumbs.get(&ctx, path) {
                                let inner = rect.shrink(6.0);
                                let size = tex.size_vec2();
                                let scale = (inner.width() / size.x).min(inner.height() / size.y);
                                let shown =
                                    egui::Rect::from_center_size(inner.center(), size * scale);
                                ui.painter().image(
                                    tex.id(),
                                    shown,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    Color32::WHITE,
                                );
                                ui.painter().rect_stroke(
                                    shown,
                                    0.0,
                                    egui::Stroke::new(1.0, crate::theme::tokens().pearl),
                                    egui::StrokeKind::Outside,
                                );
                            } else {
                                // Still being made, or the file has no picture.
                                let label = if thumbs.failed(path) {
                                    "no picture"
                                } else {
                                    "..."
                                };
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    label,
                                    egui::FontId::proportional(12.0),
                                    crate::theme::tokens().text_faint,
                                );
                            }
                        } else {
                            let label = if exists { "no picture" } else { "not found" };
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                label,
                                egui::FontId::proportional(12.0),
                                crate::theme::tokens().text_faint,
                            );
                        }
                        ui.add_sized(
                            [CARD.x, 18.0],
                            egui::Label::new(RichText::new(name).size(12.5)).truncate(),
                        );
                        let response = response.on_hover_text(path.display().to_string());
                        if response.clicked() && exists {
                            open = Some(path.clone());
                        }
                    });
                }
            });
        });
    if let Some(p) = open {
        app.request(Request::OpenPath(p));
    }
}

/// The program's icon, `size` points square.
pub fn logo(ui: &mut egui::Ui, size: f32) {
    ui.add(crate::icons::app_icon(size));
}

/// The icon with the "Norse Vecpixel" wordmark beside it, `size` points high.
pub fn logo_with_name(ui: &mut egui::Ui, size: f32) {
    ui.horizontal(|ui| {
        ui.add(crate::icons::app_icon(size));
        ui.add_space(size * 0.15);
        ui.add(crate::icons::wordmark(size * 0.55));
    });
}
