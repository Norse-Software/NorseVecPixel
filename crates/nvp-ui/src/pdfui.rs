//! Export to PDF: the options window (colour, standard, output profile, preflight) and the export
//! itself (see the `nvp-pdf` crate), plus layer links.

use crate::theme::FieldExt as _;
use std::path::Path;

use nvp_core::{LayerId, SetLink};
use nvp_pdf::{Issue, PdfColour, PdfStandard, Severity};

use crate::app::{FileAction, Ui};
use crate::modeui::ProfileFor;
use crate::theme::Named;

impl Ui {
    /// Writes every page as a PDF; the message says what was done and what was written differently
    /// from how it looks.
    pub fn export_pdf(&mut self, path: &Path) -> Result<String, String> {
        self.ensure_sharp_painter();
        let Some(fonts) = self.fonts.get() else {
            return Err("The fonts are still loading; try again in a moment".into());
        };
        // Text being typed must be part of the document first.
        let (doc, options) = (&self.doc, &self.pdf_options);
        let report = crate::guardio::write("export.pdf", path, || {
            nvp_pdf::write_pdf(path, doc, fonts, options)
        })?;
        let mut msg = format!(
            "Exported {} page{} to {}",
            report.pages,
            if report.pages == 1 { "" } else { "s" },
            path.display()
        );
        for n in &report.notes {
            msg.push_str(" · ");
            msg.push_str(n);
        }
        Ok(msg)
    }

    /// Fills in an empty PDF title and author from the document (or the file name) before the
    /// options are shown.
    pub(crate) fn prepare_pdf_options(&mut self, path: &Path) {
        if self.pdf_options.title.is_empty() {
            self.pdf_options.title = self.doc.info().title.clone();
        }
        if self.pdf_options.author.is_empty() {
            self.pdf_options.author = self.doc.info().author.clone();
        }
        if self.pdf_options.title.is_empty() {
            self.pdf_options.title = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
    }

    /// What stands in the way of exporting with the current PDF options (see `nvp_pdf::preflight`).
    pub fn pdf_preflight(&self) -> Result<Vec<Issue>, String> {
        let fonts = self
            .fonts
            .get()
            .ok_or("The fonts are still loading; try again in a moment")?;
        Ok(nvp_pdf::preflight(&self.doc, fonts, &self.pdf_options))
    }

    /// The preflight for the window, worked out again only when the document or the options
    /// changed.
    pub(crate) fn pdf_check_now(&mut self) -> Vec<Issue> {
        let rev = self.doc.revision();
        if let Some((r, o, issues)) = &self.pdf_check
            && *r == rev
            && *o == self.pdf_options
        {
            return issues.clone();
        }
        let issues = match self.pdf_preflight() {
            Ok(i) => i,
            Err(e) => vec![Issue {
                severity: Severity::Error,
                text: e,
            }],
        };
        self.pdf_check = Some((rev, self.pdf_options.clone(), issues.clone()));
        issues
    }

    /// Gives a layer a link for PDF export (a web address or `page:N`; empty removes it). One undo
    /// step; nothing happens when the link stays the same.
    pub fn set_layer_link(&mut self, id: LayerId, text: &str) -> Result<(), String> {
        let clean = nvp_core::clean_link(text)?;
        let layer = self.doc.layer(id).ok_or("no such layer")?;
        if layer.link == clean {
            return Ok(());
        }
        self.exec_box(Box::new(SetLink::new(id, clean)));
        Ok(())
    }
}

/// The options window that opens after the file name was chosen (File > Export PDF).
pub fn dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(path) = app.pdf_dialog.clone() else {
        return;
    };
    let pages = app.pages();
    let issues = app.pdf_check_now();
    let blocked = issues.iter().any(|i| i.severity == Severity::Error);
    let (mut ok, mut cancel, mut pick_profile) = (false, false, false);
    crate::dialogshell::window(ctx, "Export PDF", "export_pdf_window").show(ctx, |ui| {
        if crate::dialogshell::title_row(ui, "Export PDF", Some(&pages_line(pages.len())), true) {
            cancel = true;
        }
        egui::Grid::new("pdf_options")
            .num_columns(2)
            .show(ui, |ui| {
                title_rows(ui, app);
                advanced_rows(ui, app, &mut pick_profile);
            });
        ui.add_space(4.0);
        ui.strong("Preflight");
        preflight_list(ui, app, &issues);
        crate::dialogshell::footer(
            ui,
            |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("Saves to {}", path.display()))
                            .size(crate::theme::TEXT_SMALL)
                            .color(crate::theme::tokens().text_dim),
                    )
                    .truncate(),
                );
            },
            |ui| {
                ok = ui
                    .add_enabled(!blocked, crate::dialogshell::primary_button("Export"))
                    .clicked();
                cancel |= ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked();
            },
        );
    });
    if crate::dialogshell::escape_pressed(ctx) {
        cancel = true;
    }
    if pick_profile {
        app.choose_profile_for(ProfileFor::PdfOutput);
    }
    if ok {
        app.pdf_dialog = None;
        app.finish_text(true);
        app.pending_file = Some((FileAction::ExportPdf, path));
    } else if cancel {
        app.pdf_dialog = None;
    }
}

/// "3 pages: text and shapes stay sharp, ..."
pub(crate) fn pages_line(n: usize) -> String {
    format!(
        "{n} page{}: text and shapes stay sharp, layers that blend with what is below them are flattened.",
        if n == 1 { "" } else { "s" }
    )
}

/// The Title and Author rows (inside a two-column grid).
pub(crate) fn title_rows(ui: &mut egui::Ui, app: &mut Ui) {
    let o = &mut app.pdf_options;
    ui.label("Title");
    ui.text_edit_singleline(&mut o.title).named("Title");
    ui.end_row();
    ui.label("Author");
    ui.text_edit_singleline(&mut o.author).named("Author");
    ui.end_row();
}

/// The technical rows: standard, colour, output profile, picture resolution and compression,
/// bleed, marks, bookmarks (inside a two-column grid). `pick_profile` is set when "Choose
/// file..." was pressed.
pub(crate) fn advanced_rows(ui: &mut egui::Ui, app: &mut Ui, pick_profile: &mut bool) {
    let doc_profile = app.doc.colour().cmyk.as_ref().map(|p| p.name.clone());
    let o = &mut app.pdf_options;
    ui.label("Standard");
    egui::ComboBox::from_id_salt("pdf_standard")
        .selected_text(o.standard.label())
        .show_ui(ui, |ui| {
            for s in PdfStandard::ALL {
                ui.selectable_value(&mut o.standard, s, s.label());
            }
        })
        .named("Standard");
    ui.end_row();
    ui.label("Colour");
    egui::ComboBox::from_id_salt("pdf_colour")
        .selected_text(o.colour.label())
        .show_ui(ui, |ui| {
            for c in PdfColour::ALL {
                ui.selectable_value(&mut o.colour, c, c.label());
            }
        })
        .named("Colour");
    ui.end_row();
    ui.label("Output profile");
    ui.horizontal(|ui| {
        let shown = match (&o.output_profile, &doc_profile) {
            (Some(p), _) => p.name.clone(),
            (None, Some(d)) => format!("{d} (document)"),
            (None, None) => "none".into(),
        };
        ui.label(shown);
        if ui.button("Choose file…").clicked() {
            *pick_profile = true;
        }
        if o.output_profile.is_some() && ui.button("Use the document's").clicked() {
            o.output_profile = None;
        }
    });
    ui.end_row();
    ui.label("Flattened pictures");
    ui.horizontal(|ui| {
        let mut own = o.raster_dpi.is_none();
        if ui.checkbox(&mut own, "document resolution").changed() {
            o.raster_dpi = if own { None } else { Some(150.0) };
        }
        if let Some(d) = &mut o.raster_dpi {
            ui.add_field(egui::DragValue::new(d).range(36.0..=600.0).suffix(" dpi"))
                .named("Flattened picture resolution");
        }
    });
    ui.end_row();
    ui.label("Pictures");
    ui.horizontal(|ui| {
        let mut lossless = o.jpeg_quality.is_none();
        if ui.checkbox(&mut lossless, "lossless").changed() {
            o.jpeg_quality = if lossless { None } else { Some(85) };
        }
        if let Some(q) = &mut o.jpeg_quality {
            let mut v = u32::from(*q);
            ui.add(crate::slider::Slider::new(&mut v, 1..=100).text("JPEG quality"));
            *q = v as u8;
        }
    });
    ui.end_row();
    ui.label("Bleed");
    ui.checkbox(&mut o.bleed, "include each page's bleed");
    ui.end_row();
    ui.label("Marks");
    ui.checkbox(&mut o.crop_marks, "crop marks");
    ui.end_row();
    ui.label("Bookmarks");
    ui.checkbox(&mut o.bookmarks, "one per page");
    ui.end_row();
    ui.label("Printer sheets");
    ui.horizontal(|ui| {
        let current = o.impose.map(|i| i.kind);
        egui::ComboBox::from_id_salt("pdf_impose")
            .selected_text(current.map_or("One page per sheet", |k| k.label()))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current.is_none(), "One page per sheet")
                    .clicked()
                {
                    o.impose = None;
                }
                for k in nvp_core::ImposeKind::ALL {
                    if ui.selectable_label(current == Some(k), k.label()).clicked() {
                        let keep = o.impose.unwrap_or_default();
                        o.impose = Some(nvp_core::Imposition { kind: k, ..keep });
                    }
                }
            })
            .named("Printer sheets");
        if let Some(imp) = &mut o.impose {
            ui.add_field(
                egui::DragValue::new(&mut imp.gap)
                    .range(0.0..=200.0)
                    .suffix(" pt"),
            )
            .named("Gap between pages");
            ui.checkbox(&mut imp.fold_marks, "fold marks");
        }
    });
    ui.end_row();
}

/// The preflight findings as a short scrolling list.
pub(crate) fn preflight_list(ui: &mut egui::Ui, app: &Ui, issues: &[Issue]) {
    if issues.is_empty() {
        ui.weak("Nothing to report.");
    }
    egui::ScrollArea::vertical()
        .id_salt("pdf_preflight")
        .max_height(140.0)
        .show(ui, |ui| {
            for i in issues {
                let (mark, colour) = match i.severity {
                    Severity::Error => ("Error", ui.visuals().error_fg_color),
                    Severity::Warning => ("Note", ui.visuals().warn_fg_color),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(colour, mark);
                    ui.label(&i.text);
                });
            }
        });
    if app.pdf_options.standard != PdfStandard::None {
        ui.weak(
            "The file follows the standard's rules as far as this program checks them; it has not been certified by a validator.",
        );
    }
}

/// The link row of the Transform panel: a text box for the selected layer's PDF link.
pub fn link_row(ui: &mut egui::Ui, app: &mut Ui, id: LayerId) {
    let key = egui::Id::new(("pdf_link", id.0));
    let stored = app.doc.link(id).unwrap_or_default().to_string();
    let mut text: String = ui
        .data(|d| d.get_temp(key))
        .unwrap_or_else(|| stored.clone());
    ui.horizontal(|ui| {
        ui.label("Link");
        let r = ui
            .add_field(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("https://… or page:2")
                    .desired_width(150.0),
            )
            .named("Link")
            .on_hover_text(
                "Where a click on this layer leads in an exported PDF: a web address or page:N",
            );
        if r.lost_focus() {
            match app.set_layer_link(id, &text) {
                Ok(()) => {
                    ui.data_mut(|d| d.remove::<String>(key));
                }
                Err(e) => app.message = Some(e),
            }
        } else if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(key, text.clone()));
        } else {
            ui.data_mut(|d| d.remove::<String>(key));
        }
    });
}
