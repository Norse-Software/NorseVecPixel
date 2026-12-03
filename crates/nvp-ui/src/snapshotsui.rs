//! Snapshots window: take a named copy of the document, bring one back (one undo step), rename
//! or delete them. They are saved in the `.nvp`.

use crate::theme::FieldExt as _;
use nvp_core::RestoreSnapshot;

use crate::app::Ui;
use crate::theme::Named;

/// "2026-10-07 14:05" (UTC) for a time in seconds since 1970, or "" when unknown.
fn when(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let (days, rest) = (secs / 86_400, secs % 86_400);
    format!(
        "{} {:02}:{:02}",
        nvp_core::civil_date(days as i64),
        rest / 3600,
        (rest % 3600) / 60
    )
}

impl Ui {
    /// Takes a snapshot of the document as it is now.
    pub fn take_snapshot(&mut self, name: &str) {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        // Whatever is half done (text being typed, a drag) is part of the picture first.
        self.finish_pending_edits();
        match self.doc.add_snapshot(name) {
            Some(id) => {
                self.snapshot_thumb_request = Some(id);
                let n = self
                    .doc
                    .snapshots()
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                self.message = Some(format!("Snapshot \"{n}\" taken"));
            }
            None => {
                self.message = Some(format!(
                    "A document keeps at most {} snapshots; delete one first",
                    nvp_core::MAX_SNAPSHOTS
                ));
            }
        }
    }

    /// Brings snapshot `id` back, as one undo step.
    pub fn restore_snapshot(&mut self, id: u32) {
        self.finish_pending_edits();
        self.exec(RestoreSnapshot::new(id));
        // Layers that were not in the snapshot are gone.
        if self.selected.is_some_and(|l| self.doc.layer(l).is_none()) {
            self.selected = self.doc.roots().first().copied();
        }
        self.extra_selected.retain(|l| self.doc.layer(*l).is_some());
        self.artboard_sel = None;
        self.symbol_sel = None;
        self.symbol_edit = None;
        self.forget_document_caches();
    }

    /// Ends a text being typed and other half-done edits.
    pub(crate) fn finish_pending_edits(&mut self) {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        if !self.vector_edit.is_empty() {
            self.commit_vector_edit("Edit shape");
        }
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.snapshots_open {
        return;
    }
    let mut open = true;
    let (mut take, mut restore, mut delete, mut rename) = (false, None, None, None);
    crate::dialogshell::floating(ctx, "Snapshots", "Snapshots")
        .default_width(380.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Snapshots", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                let r = ui
                    .add_field(
                        egui::TextEdit::singleline(&mut app.snapshot_name)
                            .desired_width(220.0)
                            .hint_text("name (optional)"),
                    )
                    .named("name (optional)");
                take = ui.button("Take snapshot").clicked()
                    || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            ui.weak(
                "A snapshot is a copy of the whole document. Restoring one is a step you can undo.",
            );
            ui.separator();
            if app.doc.snapshots().is_empty() {
                ui.weak("No snapshots yet.");
            }
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for s in app.doc.snapshots().iter().rev() {
                        ui.horizontal(|ui| {
                            // Its picture, 56 points at most, or an empty frame.
                            if let Some(t) = &s.thumb {
                                let tex = app.snapshot_textures.entry(s.id).or_insert_with(|| {
                                    ui.ctx().load_texture(
                                        format!("snapshot:{}", s.id),
                                        egui::ColorImage::from_rgba_unmultiplied(
                                            [t.width as usize, t.height as usize],
                                            &t.rgba,
                                        ),
                                        egui::TextureOptions::LINEAR,
                                    )
                                });
                                let k = 56.0 / t.width.max(t.height) as f32;
                                let size = egui::vec2(t.width as f32 * k, t.height as f32 * k);
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(56.0, 56.0),
                                    egui::Sense::hover(),
                                );
                                let at = egui::Rect::from_center_size(rect.center(), size);
                                ui.painter().image(
                                    tex.id(),
                                    at,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                                ui.painter().rect_stroke(
                                    at,
                                    0.0,
                                    egui::Stroke::new(1.0, crate::theme::tokens().pearl),
                                    egui::StrokeKind::Outside,
                                );
                            } else {
                                ui.allocate_exact_size(
                                    egui::vec2(56.0, 56.0),
                                    egui::Sense::hover(),
                                );
                            }
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    if app.snapshot_rename.as_ref().is_some_and(|r| r.0 == s.id) {
                                        let mut done = false;
                                        if let Some((_, text)) = app.snapshot_rename.as_mut() {
                                            let r = ui.add_field(
                                                egui::TextEdit::singleline(text)
                                                    .desired_width(180.0),
                                            );
                                            r.request_focus();
                                            done = r.lost_focus();
                                        }
                                        if done {
                                            rename = app.snapshot_rename.take();
                                        }
                                    } else {
                                        ui.label(&s.name);
                                        ui.weak(when(s.taken));
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui.small_button("Restore").clicked() {
                                        restore = Some(s.id);
                                    }
                                    if ui.small_button("Rename").clicked() {
                                        app.snapshot_rename = Some((s.id, s.name.clone()));
                                    }
                                    if ui.small_button("Delete").clicked() {
                                        delete = Some(s.id);
                                    }
                                });
                            });
                        });
                    }
                });
        });
    if take {
        let name = std::mem::take(&mut app.snapshot_name);
        app.take_snapshot(&name);
    }
    if let Some(id) = restore {
        app.restore_snapshot(id);
    }
    if let Some(id) = delete {
        app.doc.remove_snapshot(id);
    }
    if let Some((id, name)) = rename {
        app.doc.rename_snapshot(id, &name);
    }
    app.snapshots_open = open;
}
