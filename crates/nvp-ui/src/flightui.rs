//! Document preflight (a list of findings you can click to select the layer) and the package
//! (the document with its fonts and linked files in one folder or zip, with a report).

use std::path::{Path, PathBuf};

use nvp_pdf::{DocIssue, Severity};

use crate::app::{FileAction, FolderTarget, Ui};
use crate::theme::Named;

/// The state of the preflight and package windows.
#[derive(Default)]
pub struct FlightState {
    pub preflight_open: bool,
    pub package_open: bool,
    pub package_dir: Option<PathBuf>,
    pub package_zip: bool,
    pub status: Option<String>,
    /// The last findings, with what they were worked out for (revision, data records, options,
    /// whether the fonts were loaded).
    cache: Option<(u64, usize, nvp_pdf::PdfOptions, bool, Vec<DocIssue>)>,
}

/// A package before it is written: the files in it and the report.
pub struct Package {
    pub entries: Vec<(String, Vec<u8>)>,
    pub report: String,
    /// Fonts that were copied and fonts that were left out (with the reason).
    pub fonts_copied: usize,
    pub fonts_left_out: Vec<String>,
}

/// Most linked files (merge pictures) a package collects, and the most bytes of them.
const MAX_LINKED_FILES: usize = 5000;
const MAX_LINKED_BYTES: u64 = 1024 * 1024 * 1024;

impl Ui {
    /// The preflight findings for the document, the PDF setup and the loaded data; worked out
    /// again only when something they depend on changed.
    pub fn document_issues(&mut self) -> Vec<DocIssue> {
        let rev = self.doc.revision();
        let records = self
            .merge
            .source
            .as_ref()
            .map_or(0, |s| s.records.len() + 1);
        let loaded = self.fonts.get().is_some();
        if let Some((r, n, o, l, issues)) = &self.flight.cache
            && *r == rev
            && *n == records
            && *o == self.pdf_options
            && *l == loaded
        {
            return issues.clone();
        }
        self.ensure_sharp_painter();
        let issues = nvp_pdf::document_preflight(
            &self.doc,
            self.fonts.get(),
            &self.pdf_options,
            self.merge.source.as_deref(),
        );
        self.flight.cache = Some((
            rev,
            records,
            self.pdf_options.clone(),
            loaded,
            issues.clone(),
        ));
        issues
    }

    /// Selects what a finding is about and shows its page.
    pub fn select_issue(&mut self, issue: &DocIssue) {
        if let Some(id) = issue.layer.filter(|&id| self.doc.layer(id).is_some()) {
            self.select_only(id);
        }
        if let Some(p) = issue.page
            && !self.doc.artboards().is_empty()
        {
            self.zoom_to_artboard(p as usize - 1);
        }
    }

    /// Collects the document, the fonts whose licence lets them be copied, and the files the
    /// data merge reads, and writes the report. Nothing is written yet.
    pub fn package_build(&mut self) -> Result<Package, String> {
        self.finish_pending_edits();
        self.finish_symbol_edit();
        let lib = self
            .fonts
            .get()
            .ok_or("The fonts are still loading; try again in a moment")?;
        let name = nvp_core::clean_name(
            &self
                .current_path
                .as_deref()
                .and_then(Path::file_stem)
                .map_or_else(
                    || "Document".to_string(),
                    |s| s.to_string_lossy().into_owned(),
                ),
            "Document",
        );
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        let mut report = String::new();
        report.push_str(&format!("Package of {name}\n"));
        report.push_str(&format!(
            "Made with Norse Vecpixel {}\n\n",
            env!("CARGO_PKG_VERSION")
        ));

        let bytes = nvp_io::nvp::to_bytes_with(&self.doc, &[]).map_err(|e| e.to_string())?;
        report.push_str(&format!("Document: {name}.nvp ({} bytes)\n", bytes.len()));
        entries.push((format!("{name}.nvp"), bytes));

        // Fonts.
        let fonts = nvp_pdf::used_fonts(&self.doc, lib);
        let mut copied = 0;
        let mut left_out = Vec::new();
        report.push_str("\nFonts used by the text:\n");
        if fonts.is_empty() {
            report.push_str("  none\n");
        }
        let mut used_names: Vec<String> = Vec::new();
        for f in &fonts {
            if f.licence.may_copy() {
                let mut file = format!("{}.{}", nvp_core::clean_name(&f.name, "Font"), f.extension);
                let mut n = 2;
                while used_names.contains(&file.to_lowercase()) {
                    file = format!(
                        "{} {n}.{}",
                        nvp_core::clean_name(&f.name, "Font"),
                        f.extension
                    );
                    n += 1;
                }
                used_names.push(file.to_lowercase());
                report.push_str(&format!(
                    "  copied   {} -> Fonts/{file} ({})\n",
                    f.name,
                    f.licence.label()
                ));
                entries.push((format!("Fonts/{file}"), f.bytes.clone()));
                copied += 1;
            } else {
                report.push_str(&format!(
                    "  NOT copied   {} ({}): install this font from its source\n",
                    f.name,
                    f.licence.label()
                ));
                left_out.push(format!("{} ({})", f.name, f.licence.label()));
            }
        }
        let missing: Vec<String> = self.fonts_missing();
        for m in &missing {
            report.push_str(&format!(
                "  MISSING   {m}: not installed on this computer\n"
            ));
        }

        // Linked files: the data file and the pictures it names.
        report.push_str("\nLinked files:\n");
        report.push_str("  Pictures placed in the document are stored inside the .nvp file.\n");
        let mut linked = 0usize;
        let mut total: u64 = 0;
        if let (Some(src), Some(path)) = (self.merge.source.clone(), self.merge.path.clone()) {
            let data_name = path
                .file_name()
                .map_or_else(|| "data".to_string(), |n| n.to_string_lossy().into_owned());
            match std::fs::read(&path) {
                Ok(b) => {
                    total += b.len() as u64;
                    report.push_str(&format!("  data source: Links/{data_name}\n"));
                    entries.push((
                        format!("Links/{}", nvp_core::clean_name(&data_name, "data")),
                        b,
                    ));
                    linked += 1;
                }
                Err(e) => report.push_str(&format!(
                    "  data source {data_name} could not be read: {e}\n"
                )),
            }
            let base = path.parent().map(Path::to_path_buf);
            let columns: Vec<String> = self
                .doc
                .walk()
                .into_iter()
                .filter(|&id| self.doc.imageframe(id).is_some())
                .filter_map(|id| {
                    let n = self.doc.layer(id)?.name.clone();
                    let ph = nvp_core::placeholders(n.trim());
                    (ph.len() == 1).then(|| ph[0].1.clone())
                })
                .collect();
            let allow = Self::merge_allow_any();
            let mut seen: Vec<PathBuf> = Vec::new();
            let mut skipped = 0usize;
            for col in &columns {
                for rec in 0..src.records.len() {
                    let Some(v) = src.value(rec, col).map(str::trim).filter(|v| !v.is_empty())
                    else {
                        continue;
                    };
                    let mut p = PathBuf::from(v);
                    if p.is_relative() {
                        let Some(b) = &base else { continue };
                        p = b.join(p);
                    }
                    let Ok(p) = allow(&p) else {
                        skipped += 1;
                        continue;
                    };
                    if seen.contains(&p) {
                        continue;
                    }
                    let size = std::fs::metadata(&p).map_or(0, |m| m.len());
                    if linked >= MAX_LINKED_FILES || total + size > MAX_LINKED_BYTES {
                        skipped += 1;
                        continue;
                    }
                    let Ok(b) = std::fs::read(&p) else {
                        skipped += 1;
                        continue;
                    };
                    total += size;
                    let fname = nvp_core::clean_name(
                        &p.file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                        "picture",
                    );
                    let mut entry = format!("Links/{fname}");
                    let mut n = 2;
                    while entries.iter().any(|(e, _)| e.eq_ignore_ascii_case(&entry)) {
                        entry = format!("Links/{n}-{fname}");
                        n += 1;
                    }
                    entries.push((entry, b));
                    seen.push(p);
                    linked += 1;
                }
            }
            report.push_str(&format!("  merge pictures collected: {}\n", seen.len()));
            if skipped > 0 {
                report.push_str(&format!(
                    "  {skipped} picture file{} could not be collected (missing, unreadable or over the limit)\n",
                    if skipped == 1 { "" } else { "s" }
                ));
            }
            report.push_str(
                "  Picture paths in the data are relative to the data file's folder; keep the Links folder together with the data file.\n",
            );
        } else {
            report.push_str("  no data merge is set up\n");
        }

        // What preflight says.
        let issues = self.document_issues();
        report.push_str("\nPreflight:\n");
        if issues.is_empty() {
            report.push_str("  no findings\n");
        }
        for i in &issues {
            report.push_str(&format!(
                "  {} [{}] {}\n",
                match i.severity {
                    Severity::Error => "ERROR  ",
                    Severity::Warning => "warning",
                },
                i.kind.label(),
                i.text
            ));
        }
        report.push_str(&format!(
            "\nSummary: {} font{} copied, {} left out, {} linked file{}, {} finding{}\n",
            copied,
            if copied == 1 { "" } else { "s" },
            left_out.len(),
            linked,
            if linked == 1 { "" } else { "s" },
            issues.len(),
            if issues.len() == 1 { "" } else { "s" }
        ));
        entries.push(("Package report.txt".into(), report.clone().into_bytes()));
        Ok(Package {
            entries,
            report,
            fonts_copied: copied,
            fonts_left_out: left_out,
        })
    }

    /// Writes the package into `dir`: as a folder (`<dir>/<name> Package/...`) or one zip
    /// file (`<dir>/<name> Package.zip`). Returns the path written.
    pub fn package_write(&mut self, dir: &Path, zip: bool) -> Result<(PathBuf, Package), String> {
        let pkg = self.package_build()?;
        let name = nvp_core::clean_name(
            &self
                .current_path
                .as_deref()
                .and_then(Path::file_stem)
                .map_or_else(
                    || "Document".to_string(),
                    |s| s.to_string_lossy().into_owned(),
                ),
            "Document",
        );
        let target = if zip {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot make the folder: {e}"))?;
            let p = dir.join(format!("{name} Package.zip"));
            nvp_io::package::write_zip(&p, &pkg.entries)?;
            p
        } else {
            let p = dir.join(format!("{name} Package"));
            nvp_io::package::write_folder(&p, &pkg.entries)?;
            p
        };
        Ok((target, pkg))
    }
}

/// The preflight and package windows.
pub fn windows(ctx: &egui::Context, app: &mut Ui) {
    if app.flight.preflight_open {
        preflight_window(ctx, app);
    }
    if app.flight.package_open {
        package_window(ctx, app);
    }
}

fn preflight_window(ctx: &egui::Context, app: &mut Ui) {
    let mut close = false;
    let issues = app.document_issues();
    let mut pick: Option<DocIssue> = None;
    crate::dialogshell::floating(ctx, "Preflight", "Preflight").show(ctx, |ui| {
        if crate::dialogshell::title_row(
            ui,
            "Preflight",
            Some("What to check before the file goes out"),
            true,
        ) {
            close = true;
        }
        let errors = issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count();
        let warnings = issues.len() - errors;
        ui.label(if issues.is_empty() {
            "No findings.".to_string()
        } else {
            format!(
                "{errors} error{}, {warnings} warning{}. Click a finding to select it.",
                if errors == 1 { "" } else { "s" },
                if warnings == 1 { "" } else { "s" }
            )
        });
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (n, i) in issues.iter().enumerate() {
                    let mark = if i.severity == Severity::Error {
                        "Error"
                    } else {
                        "Warning"
                    };
                    let page = i.page.map_or(String::new(), |p| format!(" (page {p})"));
                    let text = format!("{mark}: {}{page}", i.text);
                    let r = ui
                        .add(egui::Button::new(text.clone()).wrap().frame(false))
                        .named(&format!("Finding {}: {}", n + 1, i.text));
                    if r.clicked() {
                        pick = Some(i.clone());
                    }
                }
            });
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                close |= ui
                    .add(crate::dialogshell::secondary_button("Close"))
                    .clicked();
            },
        );
    });
    if let Some(i) = pick {
        app.select_issue(&i);
    }
    if close {
        app.flight.preflight_open = false;
    }
}

fn package_window(ctx: &egui::Context, app: &mut Ui) {
    let (mut close, mut browse, mut make) = (false, false, false);
    crate::dialogshell::floating(ctx, "Package", "Package").show(ctx, |ui| {
        if crate::dialogshell::title_row(
            ui,
            "Package",
            Some("The document, its fonts and linked files together"),
            true,
        ) {
            close = true;
        }
        ui.label("Fonts are copied only when their licence allows it; the others are listed in the report.");
        ui.horizontal(|ui| {
            ui.label("Folder");
            let shown = app
                .flight
                .package_dir
                .as_ref()
                .map_or("(none chosen)".to_string(), |p| p.display().to_string());
            ui.label(shown);
            browse = ui.button("Choose...").named("Choose package folder").clicked();
        });
        ui.checkbox(&mut app.flight.package_zip, "One zip file instead of a folder");
        if let Some(s) = &app.flight.status {
            ui.label(s);
        }
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                make = ui
                    .add_enabled(
                        app.flight.package_dir.is_some(),
                        crate::dialogshell::primary_button("Make package"),
                    )
                    .clicked();
                close |= ui
                    .add(crate::dialogshell::secondary_button("Close"))
                    .clicked();
            },
        );
    });
    if browse {
        app.folder_target = Some(FolderTarget::Package);
        app.ask_for_path(FileAction::PickFolder);
    }
    if make && let Some(dir) = app.flight.package_dir.clone() {
        let zip = app.flight.package_zip;
        app.flight.status = Some(match app.package_write(&dir, zip) {
            Ok((p, pkg)) => format!(
                "Written {} ({} font{} copied, {} left out)",
                p.display(),
                pkg.fonts_copied,
                if pkg.fonts_copied == 1 { "" } else { "s" },
                pkg.fonts_left_out.len()
            ),
            Err(e) => format!("Not written: {e}"),
        });
    }
    if close {
        app.flight.package_open = false;
    }
}
