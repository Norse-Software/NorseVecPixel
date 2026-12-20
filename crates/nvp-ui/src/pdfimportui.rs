//! Opening and placing PDF files (and `.ai` files saved with PDF compatibility).
//!
//! `nvp_io::pdf_import` reads the pages as the same item tree the SVG import makes; this module
//! turns it into a document (one artboard per page, the pages' groups built by the SVG builder)
//! or places it into the open one, and asks which pages to take when a file has more than one
//! ("Import PDF" window: all pages, or one page, and the resolution).
//!
//! Open: [`Ui::open_pdf`] (agent API, headless, tests: waits) and [`Ui::open_pdf_in_background`]
//! (the window: read on a worker thread like every other File > Open, `Ui::poll_open` applies
//! it). Place: the placement worker (`placement.rs`) reads with the options in
//! `PlaceTarget::pdf`, which [`Ui::pdf_next`] sets.

use std::path::{Path, PathBuf};

use nvp_core::{Command, Document, LayerKind};
use nvp_io::pdf_import::{PageChoice, PdfDrawing, PdfOptions};

use crate::app::{Loaded, OpenJob, Ui};
use crate::guardio;

/// A vector document the PDF importer reads (`nvp_io::pdf_import` looks at the content): a
/// PDF or `.ai` file, EPS or PostScript, or a DXF drawing, by its extension.
pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["pdf", "ai", "eps", "epsf", "ps", "dxf"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

/// What the "Import PDF" window asks.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfAsk {
    pub path: PathBuf,
    pub count: usize,
    /// Take every page (else `page`).
    pub all: bool,
    /// The page to take, from 1.
    pub page: usize,
    pub dpi: f32,
    /// Place into the open document (else open as a new one).
    pub place: bool,
}

impl PdfAsk {
    pub fn options(&self) -> PdfOptions {
        PdfOptions {
            pages: if self.all {
                PageChoice::All
            } else {
                PageChoice::One(self.page.clamp(1, self.count.max(1)) - 1)
            },
            dpi: self.dpi,
        }
    }
}

/// Reads a PDF for File > Open without touching the program (any thread).
pub(crate) fn load_pdf(path: &Path, opts: &PdfOptions) -> Result<Loaded, String> {
    guardio::read_pdf(path, opts)
        .map(|d| Loaded::Pdf(Box::new(d)))
        .map_err(String::from)
}

impl Ui {
    /// Opens a PDF as a new document and waits (agent API, headless runs, tests).
    pub fn open_pdf(&mut self, path: &Path, opts: PdfOptions) -> Result<String, String> {
        if self.known_problem_blocks(path) {
            return Err(
                "This file crashed the program before; waiting for your choice in the window"
                    .into(),
            );
        }
        let loaded = load_pdf(path, &opts)?;
        self.apply_loaded(path, loaded)
    }

    /// File > Open of a PDF in the window: asks which pages when the file has several, then
    /// reads it on a worker thread.
    pub(crate) fn open_or_ask_pdf(&mut self, path: &Path, place: bool) -> Result<String, String> {
        let count = guardio::pdf_page_count(path)?;
        if count > 1 {
            self.pdf_ask = Some(PdfAsk {
                path: path.to_path_buf(),
                count,
                all: true,
                page: 1,
                dpi: nvp_io::pdf_import::DEFAULT_DPI,
                place,
            });
            return Ok(format!(
                "{} has {count} pages: choose which to import",
                path.display()
            ));
        }
        let opts = PdfOptions::default();
        self.go_pdf(path, opts, place)
    }

    /// Opens or places with the chosen options.
    pub(crate) fn go_pdf(
        &mut self,
        path: &Path,
        opts: PdfOptions,
        place: bool,
    ) -> Result<String, String> {
        if place {
            self.pdf_next = opts;
            self.message = None;
            self.place_files(vec![path.to_path_buf()], false, false);
            // The job took its options with it (`PlaceTarget`); later files read as usual.
            self.pdf_next = PdfOptions::default();
            return Ok(self
                .message
                .take()
                .unwrap_or_else(|| format!("Placing {}...", path.display())));
        }
        self.open_pdf_in_background(path, opts)
    }

    /// Reads a PDF on a worker thread when isolation is on (else waits), like other opens.
    pub fn open_pdf_in_background(
        &mut self,
        path: &Path,
        opts: PdfOptions,
    ) -> Result<String, String> {
        if !crate::isolate::enabled()
            || guardio::is_known_problem(path)
            || self.problem_ok.is_some()
        {
            return self.open_pdf(path, opts);
        }
        if let Some(job) = &self.opening {
            return Err(format!(
                "still opening {}; wait until it is open",
                job.path.display()
            ));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let p = path.to_path_buf();
        std::thread::Builder::new()
            .name("open".into())
            .spawn(move || {
                let _ = tx.send(load_pdf(&p, &opts));
            })
            .map_err(|e| e.to_string())?;
        self.opening = Some(OpenJob {
            path: path.to_path_buf(),
            rx,
        });
        Ok(format!("Opening {}...", path.display()))
    }

    /// Replaces the document with the pages of a PDF: one artboard per page, the page's content
    /// as editable layers (built like an SVG drawing).
    pub(crate) fn open_pdf_drawing(&mut self, found: PdfDrawing) {
        let PdfDrawing {
            shapes,
            pages,
            page_count,
            dpi,
            title,
        } = found;
        let mut doc = Document::new(shapes.size.0, shapes.size.1, f64::from(dpi));
        if pages.len() > 1 {
            doc.set_artboards(
                pages
                    .iter()
                    .map(|p| {
                        nvp_core::Artboard::new(
                            p.name.clone(),
                            p.x as i32,
                            p.y as i32,
                            p.width,
                            p.height,
                        )
                    })
                    .collect(),
            );
        }
        if let Some(t) = title {
            doc.set_info(nvp_core::DocInfo {
                title: t,
                author: String::new(),
                ..Default::default()
            });
        }
        self.replace_document(doc, None);
        let mut notes = Vec::new();
        match self.build_svg(shapes, None, crate::svgimport::Place::HERE) {
            Ok(built) => {
                notes = built.notes;
                // A page group stays unselected, so a click picks the shape under it.
                self.selected = None;
            }
            Err(e) => notes.push(format!("The PDF could not be built: {e}")),
        }
        if page_count > pages.len() && pages.len() == 1 {
            notes.insert(
                0,
                format!("{} of {page_count} pages was imported.", pages[0].name),
            );
        }
        self.history = nvp_core::History::new();
        self.saved_revision = 0;
        self.import_notes = notes;
    }

    /// Places a PDF read for a canvas of `fit` pixels as ONE group named after the file (its
    /// pages inside), scaled down to fit and centred, as one undo step.
    pub(crate) fn place_pdf_found(
        &mut self,
        path: &Path,
        name: &str,
        found: PdfDrawing,
    ) -> Result<String, String> {
        let (cw, ch) = self.doc.canvas_size();
        let k = nvp_io::svg_shapes::fit_scale(found.shapes.size, (cw, ch));
        let place = crate::svgimport::Place::centred(found.shapes.size, k, (cw, ch));
        let mut group = nvp_core::AddLayer::new(None, name, LayerKind::Group);
        group.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let gid = group.id().ok_or("no group was made")?;
        let mut done: Vec<Box<dyn nvp_core::Command>> = vec![Box::new(group)];
        match self.build_svg(found.shapes, Some(gid), place) {
            Ok(built) => {
                done.extend(built.done);
                self.history
                    .record(Box::new(nvp_core::Batch::applied("Place PDF", done)));
                self.selected = Some(gid);
                if !built.notes.is_empty() {
                    self.import_notes = built.notes;
                }
                Ok(format!("Placed {}", path.display()))
            }
            Err(e) => {
                for c in done.iter_mut().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                Err(e)
            }
        }
    }
}

/// The "Import PDF" window: all pages or one, and the resolution.
pub fn ask_window(ctx: &egui::Context, app: &mut Ui) {
    use crate::theme::Named;
    let Some(mut ask) = app.pdf_ask.take() else {
        return;
    };
    let (mut go, mut cancel) = (false, false);
    crate::dialogshell::window(ctx, "Import PDF", "pdf_import_ask").show(ctx, |ui| {
        let name = ask
            .path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let sub = format!("{name} has {} pages", ask.count);
        if crate::dialogshell::title_row(ui, "Import PDF", Some(&sub), true) {
            cancel = true;
        }
        ui.radio_value(&mut ask.all, true, "All pages (one artboard each)")
            .named("All pages");
        ui.horizontal(|ui| {
            ui.radio_value(&mut ask.all, false, "One page:")
                .named("One page");
            let r = ui
                .add_enabled(
                    !ask.all,
                    egui::DragValue::new(&mut ask.page)
                        .range(1..=ask.count.max(1))
                        .speed(0.2),
                )
                .named("Page number");
            if r.changed() {
                ask.all = false;
            }
        });
        if ask.all && ask.count > nvp_io::pdf_import::MAX_PAGES {
            ui.weak(format!(
                "Only the first {} pages are imported at once.",
                nvp_io::pdf_import::MAX_PAGES
            ));
        }
        ui.horizontal(|ui| {
            ui.label("Resolution");
            ui.add(
                egui::DragValue::new(&mut ask.dpi)
                    .range(nvp_io::pdf_import::MIN_DPI..=nvp_io::pdf_import::MAX_DPI)
                    .speed(1.0)
                    .suffix(" ppi"),
            )
            .named("Resolution");
        });
        ui.weak("Shapes and text stay sharp at any size; pictures keep their own pixels.");
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                go = ui
                    .add(crate::dialogshell::primary_button(if ask.place {
                        "Place"
                    } else {
                        "Open"
                    }))
                    .clicked();
                cancel |= ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked();
            },
        );
    });
    if go {
        let opts = ask.options();
        let r = app.go_pdf(&ask.path, opts, ask.place);
        app.message = Some(match r {
            Ok(m) => m,
            Err(e) => format!("Open failed: {e}"),
        });
    } else if !cancel {
        app.pdf_ask = Some(ask);
    }
}
