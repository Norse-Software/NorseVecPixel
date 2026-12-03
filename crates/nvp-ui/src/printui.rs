//! Printing: the document is written as a PDF (see `pdfui`) and handed to the system's print
//! system (CUPS) with `lp`. The Print window chooses printer, copies, pages, paper and scaling.
//! Nothing here talks to a printer itself.

use crate::theme::FieldExt as _;
use std::sync::mpsc::{Receiver, channel};

use crate::app::Ui;
use crate::theme::Named;

/// Paper sizes offered besides "the printer's own".
pub const PAPERS: [(&str, &str); 6] = [
    ("Printer default", ""),
    ("A4", "A4"),
    ("A3", "A3"),
    ("A5", "A5"),
    ("Letter", "Letter"),
    ("Legal", "Legal"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Automatic,
    Portrait,
    Landscape,
}

impl Orientation {
    fn label(self) -> &'static str {
        match self {
            Orientation::Automatic => "Automatic",
            Orientation::Portrait => "Portrait",
            Orientation::Landscape => "Landscape",
        }
    }
}

/// What the user chose.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub printer: String,
    pub copies: u32,
    /// Empty = all pages; else "1-3,5".
    pub pages: String,
    pub paper: usize,
    pub orientation: Orientation,
    pub fit: bool,
    pub mono: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            printer: String::new(),
            copies: 1,
            pages: String::new(),
            paper: 0,
            orientation: Orientation::Automatic,
            fit: true,
            mono: false,
        }
    }
}

/// The page ranges in the form CUPS wants (`1-3,5`), or why they are not understood.
pub fn clean_ranges(text: &str) -> Result<String, String> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return Ok(String::new());
    }
    let mut parts = Vec::new();
    for part in text.split(',') {
        let bad = || format!("\"{part}\" is not a page or a range like 2-4");
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a, b),
            None => (part, part),
        };
        let (a, b): (u32, u32) = (a.parse().map_err(|_| bad())?, b.parse().map_err(|_| bad())?);
        if a == 0 || b < a {
            return Err(bad());
        }
        parts.push(if a == b {
            a.to_string()
        } else {
            format!("{a}-{b}")
        });
        if parts.len() > 50 {
            return Err("too many page ranges".into());
        }
    }
    Ok(parts.join(","))
}

/// The arguments for `lp` (the file name is last, after `--`).
pub fn lp_args(s: &Settings, title: &str, file: &str) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = Vec::new();
    if !s.printer.is_empty() {
        a.push("-d".into());
        a.push(s.printer.clone());
    }
    a.push("-n".into());
    a.push(s.copies.clamp(1, 99).to_string());
    let ranges = clean_ranges(&s.pages)?;
    if !ranges.is_empty() {
        a.push("-P".into());
        a.push(ranges);
    }
    if let Some((_, media)) = PAPERS.get(s.paper)
        && !media.is_empty()
    {
        a.push("-o".into());
        a.push(format!("media={media}"));
    }
    match s.orientation {
        Orientation::Automatic => {}
        Orientation::Portrait => {
            a.push("-o".into());
            a.push("orientation-requested=3".into());
        }
        Orientation::Landscape => {
            a.push("-o".into());
            a.push("orientation-requested=4".into());
        }
    }
    if s.fit {
        a.push("-o".into());
        a.push("fit-to-page".into());
    }
    if s.mono {
        a.push("-o".into());
        a.push("print-color-mode=monochrome".into());
    }
    let title: String = title.chars().filter(|c| !c.is_control()).take(80).collect();
    if !title.is_empty() {
        a.push("-t".into());
        a.push(title);
    }
    a.push("--".into());
    a.push(file.into());
    Ok(a)
}

/// Printer names from `lpstat -e` (one per line) and the default from `lpstat -d`.
pub fn parse_printers(list: &str, default_line: &str) -> (Vec<String>, Option<String>) {
    let printers: Vec<String> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let default = default_line
        .split_once(':')
        .map(|(_, name)| name.trim().to_string())
        .filter(|n| !n.is_empty() && printers.contains(n));
    (printers, default)
}

/// A print job as it is handed over.
type JobResult = Result<String, String>;
/// The printers the system lists and its default.
type Printers = (Vec<String>, Option<String>);

/// The window's state.
#[derive(Default)]
pub struct State {
    pub open: bool,
    pub settings: Settings,
    printers: Option<Printers>,
    printers_rx: Option<Receiver<Result<Printers, String>>>,
    job_rx: Option<Receiver<JobResult>>,
    /// Why the printers could not be listed.
    printers_error: Option<String>,
}

fn run_text(program: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Ui {
    /// Opens the Print window and asks the system for its printers.
    pub fn open_print(&mut self) {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        self.finish_text(true);
        let p = &mut self.print;
        p.open = true;
        if p.printers.is_none() && p.printers_rx.is_none() {
            let (tx, rx) = channel();
            p.printers_rx = Some(rx);
            let spawned = std::thread::Builder::new()
                .name("lpstat".into())
                .spawn(move || {
                    let list = run_text("lpstat", &["-e"]);
                    let def = run_text("lpstat", &["-d"]).unwrap_or_default();
                    let _ = tx.send(list.map(|l| parse_printers(&l, &def)));
                });
            if spawned.is_err() {
                p.printers_rx = None;
                p.printers_error = Some("Could not ask the system for printers".into());
            }
        }
    }

    /// Takes in answers from the background work; true while something is still going on.
    fn poll_print(&mut self) -> bool {
        let p = &mut self.print;
        if let Some(rx) = &p.printers_rx
            && let Ok(answer) = rx.try_recv()
        {
            p.printers_rx = None;
            match answer {
                Ok((list, default)) => {
                    if p.settings.printer.is_empty() || !list.contains(&p.settings.printer) {
                        p.settings.printer = default
                            .clone()
                            .or_else(|| list.first().cloned())
                            .unwrap_or_default();
                    }
                    if list.is_empty() {
                        p.printers_error = Some("The system lists no printers".into());
                    }
                    p.printers = Some((list, default));
                }
                Err(e) => p.printers_error = Some(e),
            }
        }
        let mut message = None;
        if let Some(rx) = &p.job_rx
            && let Ok(result) = rx.try_recv()
        {
            p.job_rx = None;
            message = Some(match result {
                Ok(m) => m,
                Err(e) => format!("Printing failed: {e}"),
            });
        }
        let busy = p.printers_rx.is_some() || p.job_rx.is_some();
        if let Some(m) = message {
            self.message = Some(m);
        }
        busy
    }

    /// Writes the PDF and sends it to the printer in the background.
    fn send_to_printer(&mut self) {
        let settings = self.print.settings.clone();
        let title = if self.doc.info().title.is_empty() {
            self.current_path
                .as_deref()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Norse Vecpixel".into())
        } else {
            self.doc.info().title.clone()
        };
        let Some(fonts) = self.fonts.get() else {
            self.message = Some("The fonts are still loading; try again in a moment".into());
            return;
        };
        let (scratch, file) = match print_file() {
            Ok(f) => f,
            Err(e) => {
                self.message = Some(format!("Printing failed: {e}"));
                return;
            }
        };
        let options = nvp_pdf::PdfOptions {
            title: title.clone(),
            ..nvp_pdf::PdfOptions::default()
        };
        if let Err(e) = nvp_pdf::write_pdf(&file, &self.doc, fonts, &options) {
            self.message = Some(format!("Printing failed: {e}"));
            return;
        }
        let args = match lp_args(&settings, &title, &file.display().to_string()) {
            Ok(a) => a,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let (tx, rx) = channel();
        self.print.job_rx = Some(rx);
        let spawned = std::thread::Builder::new()
            .name("lp".into())
            .spawn(move || {
                let result = std::process::Command::new("lp")
                    .args(&args)
                    .output()
                    .map_err(|e| format!("could not run lp: {e}"))
                    .and_then(|out| {
                        if out.status.success() {
                            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
                        } else {
                            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                        }
                    });
                // lp has copied the file into its queue by now (or failed): the private folder
                // and the file in it go away here.
                drop(scratch);
                let _ = tx.send(result);
            });
        if spawned.is_err() {
            self.print.job_rx = None;
            self.message = Some("Printing could not start".into());
        } else {
            self.message = Some("Sending to the printer...".into());
        }
    }
}

/// Where the PDF for the printer is written: a fresh private folder (mode 0700, a new name that
/// nobody can have made first) that is removed with everything in it when the `Scratch` is
/// dropped, also when the job could not start.
fn print_file() -> std::io::Result<(nvp_guard::child::Scratch, std::path::PathBuf)> {
    let scratch = nvp_guard::child::Scratch::new("norsevecpixel-print")?;
    let file = scratch.path().join("print.pdf");
    Ok((scratch, file))
}

/// The Print window.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.print.open {
        return;
    }
    let busy = app.poll_print();
    let pages = app.pages().len();
    let mut open = true;
    let mut print = false;
    crate::dialogshell::window(ctx, "Print", "print_window").show(ctx, |ui| {
        if crate::dialogshell::title_row(ui, "Print", None, true) {
            open = false;
        }
        let p = &mut app.print;
        let printers = p.printers.clone().map(|x| x.0).unwrap_or_default();
        egui::Grid::new("print_grid").num_columns(2).show(ui, |ui| {
            ui.label("Printer");
            if printers.is_empty() {
                ui.weak(
                    p.printers_error
                        .clone()
                        .unwrap_or_else(|| "Looking for printers...".into()),
                );
            } else {
                egui::ComboBox::from_id_salt("print_printer")
                    .selected_text(p.settings.printer.clone())
                    .show_ui(ui, |ui| {
                        for name in &printers {
                            ui.selectable_value(&mut p.settings.printer, name.clone(), name);
                        }
                    });
            }
            ui.end_row();
            ui.label("Copies");
            ui.add_field(egui::DragValue::new(&mut p.settings.copies).range(1..=99))
                .named("Copies");
            ui.end_row();
            ui.label("Pages");
            ui.horizontal(|ui| {
                ui.add_field(
                    egui::TextEdit::singleline(&mut p.settings.pages)
                        .desired_width(120.0)
                        .hint_text("all"),
                )
                .named("all");
                ui.weak(format!("of {pages}  (like 1-3,5)"));
            });
            ui.end_row();
            ui.label("Paper");
            egui::ComboBox::from_id_salt("print_paper")
                .selected_text(PAPERS[p.settings.paper.min(PAPERS.len() - 1)].0)
                .show_ui(ui, |ui| {
                    for (i, (name, _)) in PAPERS.iter().enumerate() {
                        ui.selectable_value(&mut p.settings.paper, i, *name);
                    }
                });
            ui.end_row();
            ui.label("Orientation");
            egui::ComboBox::from_id_salt("print_orientation")
                .selected_text(p.settings.orientation.label())
                .show_ui(ui, |ui| {
                    for o in [
                        Orientation::Automatic,
                        Orientation::Portrait,
                        Orientation::Landscape,
                    ] {
                        ui.selectable_value(&mut p.settings.orientation, o, o.label());
                    }
                });
            ui.end_row();
        });
        ui.checkbox(&mut p.settings.fit, "Scale to fit the paper");
        ui.checkbox(&mut p.settings.mono, "Black and white");
        let range_problem = clean_ranges(&p.settings.pages).err();
        if let Some(why) = &range_problem {
            ui.colored_label(crate::theme::tokens().warning, why);
        }
        ui.weak("The document is sent as a PDF through the system's print service (CUPS).");
        let ready = !p.settings.printer.is_empty() && range_problem.is_none() && !busy;
        crate::dialogshell::footer(
            ui,
            |ui| {
                if busy {
                    ui.spinner();
                }
            },
            |ui| {
                print = ui
                    .add_enabled(ready, crate::dialogshell::primary_button("Print"))
                    .clicked();
                if ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked()
                {
                    open = false;
                }
            },
        );
    });
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
    if print {
        app.send_to_printer();
        open = false;
    }
    app.print.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_print_file_lies_in_a_private_new_folder_that_goes_away() {
        use std::os::unix::fs::PermissionsExt;
        // Something someone else could have made at the old, guessable place.
        let old =
            std::env::temp_dir().join(format!("norsevecpixel-print-{}.pdf", std::process::id()));
        let (scratch, file) = print_file().unwrap();
        assert_ne!(file, old);
        let dir = file.parent().unwrap().to_path_buf();
        assert_eq!(dir, scratch.path());
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(!file.exists(), "nothing written yet");
        drop(scratch);
        assert!(!dir.exists(), "the folder is removed with the job");
    }

    #[test]
    fn page_ranges_are_cleaned_or_refused() {
        assert_eq!(clean_ranges(""), Ok(String::new()));
        assert_eq!(clean_ranges(" 1 - 3 , 5 ,7-7"), Ok("1-3,5,7".into()));
        assert!(clean_ranges("0").is_err());
        assert!(clean_ranges("4-2").is_err());
        assert!(clean_ranges("a").is_err());
        assert!(clean_ranges("1,,2").is_err());
        assert!(clean_ranges("1-").is_err());
    }

    #[test]
    fn lp_gets_the_chosen_options_and_the_file_comes_last() {
        let s = Settings {
            printer: "My_Printer".into(),
            copies: 3,
            pages: "2-4".into(),
            paper: 1,
            orientation: Orientation::Landscape,
            fit: true,
            mono: true,
        };
        let a = lp_args(&s, "Poster", "/tmp/x.pdf").unwrap();
        let joined = a.join(" ");
        assert!(joined.contains("-d My_Printer"));
        assert!(joined.contains("-n 3"));
        assert!(joined.contains("-P 2-4"));
        assert!(joined.contains("media=A4"));
        assert!(joined.contains("orientation-requested=4"));
        assert!(joined.contains("fit-to-page"));
        assert!(joined.contains("print-color-mode=monochrome"));
        assert!(joined.contains("-t Poster"));
        assert_eq!(&a[a.len() - 2..], ["--", "/tmp/x.pdf"]);
        let plain = lp_args(&Settings::default(), "", "f.pdf")
            .unwrap()
            .join(" ");
        assert!(!plain.contains("-P") && !plain.contains("media="));
        let bad = Settings {
            pages: "9-1".into(),
            ..Settings::default()
        };
        assert!(lp_args(&bad, "", "f.pdf").is_err());
        // A file name that looks like an option cannot become one.
        let a = lp_args(&Settings::default(), "", "-evil.pdf").unwrap();
        assert_eq!(&a[a.len() - 2..], ["--", "-evil.pdf"]);
    }

    #[test]
    fn printers_are_read_from_lpstat() {
        let (list, def) = parse_printers("A_Printer\nB\n\n", "system default destination: B\n");
        assert_eq!(list, ["A_Printer", "B"]);
        assert_eq!(def.as_deref(), Some("B"));
        let (list, def) = parse_printers("", "no system default destination");
        assert!(list.is_empty() && def.is_none());
    }
}
