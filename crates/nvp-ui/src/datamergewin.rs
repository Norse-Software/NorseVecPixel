//! The data merge window.

use crate::app::{FileAction, FolderTarget, Ui};
use crate::datamergeui::MergeFormat;
use crate::theme::{FieldExt, Named};

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.merge.open {
        return;
    }
    let (mut close, mut choose, mut clear, mut preview, mut export, mut folder) =
        (false, false, false, false, false, false);
    crate::dialogshell::floating(ctx, "Data Merge", "Data Merge").show(ctx, |ui| {
        if crate::dialogshell::title_row(
            ui,
            "Data Merge",
            Some("Fill {Column} placeholders from a table"),
            true,
        ) {
            close = true;
        }
        ui.horizontal(|ui| {
            ui.label("Data");
            let name = app
                .merge
                .source
                .as_ref()
                .map_or("(none)".to_string(), |s| s.name.clone());
            ui.label(name);
            choose = ui
                .button("Choose data file...")
                .named("Choose data file")
                .clicked();
            clear = ui
                .add_enabled(app.merge.source.is_some(), egui::Button::new("Clear"))
                .named("Clear data")
                .clicked();
        });
        let Some(src) = app.merge.source.clone() else {
            ui.weak("Choose a CSV, TSV or JSON file. The first row (or the keys) name the columns.");
            ui.weak(
                "Put {Column} in text. Name a picture frame {Column} to fill it from a picture path.",
            );
            ui.horizontal(|ui| {
                close |= ui
                    .add(crate::dialogshell::secondary_button("Close"))
                    .clicked();
            });
            return;
        };
        ui.label(format!(
            "{} record{}; columns: {}",
            src.records.len(),
            if src.records.len() == 1 { "" } else { "s" },
            src.columns.join(", ")
        ));
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Record");
            let mut shown = app.merge.record as i64 + 1;
            if ui
                .add_field(
                    egui::DragValue::new(&mut shown).range(1..=src.records.len().max(1) as i64),
                )
                .named("Record")
                .changed()
            {
                app.merge.record =
                    (shown.max(1) as usize - 1).min(src.records.len().saturating_sub(1));
            }
            preview = ui
                .add_enabled(
                    !src.records.is_empty(),
                    egui::Button::new("Preview in a new tab"),
                )
                .named("Preview record")
                .clicked();
        });
        ui.separator();
        let ex = &mut app.merge.export;
        ui.horizontal(|ui| {
            ui.label("Format");
            ui.selectable_value(&mut ex.format, MergeFormat::Pdf, "PDF");
            ui.selectable_value(&mut ex.format, MergeFormat::Png, "PNG");
        });
        if ex.format == MergeFormat::Pdf {
            ui.checkbox(&mut ex.single_pdf, "One multi-page PDF for all records");
        } else {
            ex.single_pdf = false;
        }
        ui.horizontal(|ui| {
            ui.label("Records");
            let (mut a, mut b) = (ex.first.max(1) as i64, ex.last as i64);
            ui.add_field(egui::DragValue::new(&mut a).range(1..=src.records.len().max(1) as i64))
                .named("First record");
            ui.label("to");
            ui.add_field(
                egui::DragValue::new(&mut b)
                    .range(0..=src.records.len() as i64)
                    .custom_formatter(|v, _| {
                        if v == 0.0 {
                            "last".to_string()
                        } else {
                            format!("{v}")
                        }
                    }),
            )
            .named("Last record");
            ex.first = a.max(1) as usize;
            ex.last = b.max(0) as usize;
        });
        if !ex.single_pdf {
            ui.horizontal(|ui| {
                ui.label("File names");
                ui.add_field(egui::TextEdit::singleline(&mut ex.template).desired_width(200.0))
                    .named("File name template");
            });
            ui.weak("{n} is the record number; {Column} a value from the data.");
        }
        ui.checkbox(&mut ex.overwrite, "Replace files that exist");
        ui.horizontal(|ui| {
            ui.label("Folder");
            ui.label(if ex.target.as_os_str().is_empty() {
                "(none chosen)".to_string()
            } else {
                ex.target.display().to_string()
            });
            folder = ui.button("Choose...").named("Choose merge folder").clicked();
        });
        if let Some(s) = &app.merge.status {
            ui.label(s.clone());
        }
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                export = ui
                    .add_enabled(
                        !app.merge.export.target.as_os_str().is_empty(),
                        crate::dialogshell::primary_button("Export"),
                    )
                    .clicked();
                close |= ui
                    .add(crate::dialogshell::secondary_button("Close"))
                    .clicked();
            },
        );
    });
    if choose {
        app.ask_for_path(FileAction::LoadData);
    }
    if clear {
        app.data_merge_clear();
    }
    if folder {
        app.folder_target = Some(FolderTarget::MergeOut);
        app.ask_for_path(FileAction::PickFolder);
    }
    if preview {
        let rec = app.merge.record;
        app.merge.status = Some(match app.data_merge_preview(rec) {
            Ok(m) | Err(m) => m,
        });
    }
    if export {
        let req = app.merge.export.clone();
        let allow = Ui::merge_allow_any();
        app.merge.status = Some(match app.data_merge_export(&req, &allow) {
            Ok(r) => {
                let mut m = format!(
                    "Wrote {} file{} for {} record{} in {} ms",
                    r.files.len(),
                    if r.files.len() == 1 { "" } else { "s" },
                    r.records,
                    if r.records == 1 { "" } else { "s" },
                    r.millis
                );
                for n in r.notes {
                    m.push_str(" \u{b7} ");
                    m.push_str(&n);
                }
                m
            }
            Err(e) => format!("Not exported: {e}"),
        });
    }
    if close {
        app.merge.open = false;
    }
}
