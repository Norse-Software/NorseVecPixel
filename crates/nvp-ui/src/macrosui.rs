//! Macros and batch processing in the program: recording what you do, the macro library, the
//! Macros, Resize and Batch windows, and the document-wide operations (flatten, resize, flip)
//! that macros are made of. The work itself is in `macrorun` and `batch`.

use crate::theme::FieldExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use nvp_core::{Batch, Filter, LayerId, LayerTarget, Macro, MacroStep, ResizeTo};

use crate::app::{FileAction, FolderTarget, Ui};
use crate::batch::{self, Format};
use crate::macrorun;
use crate::theme::Named;

/// A layer added while recording whose settings are read when the next step comes (or when
/// recording stops), so that changes made with its sliders are part of the macro.
struct Pending {
    id: LayerId,
    adjustment: bool,
}

/// A recording in progress.
#[derive(Default)]
pub struct Recording {
    steps: Vec<MacroStep>,
    pending: Option<Pending>,
    /// Layers that were added and deleted again before they could be recorded.
    lost: usize,
}

/// The values of the Resize window.
#[derive(Clone, Copy, PartialEq)]
pub struct ResizeDraft {
    pub mode: usize,
    pub a: u32,
    pub b: u32,
    pub percent: f32,
    pub how: nvp_core::Resampler,
}

impl Default for ResizeDraft {
    fn default() -> Self {
        Self {
            mode: 0,
            a: 1600,
            b: 1200,
            percent: 50.0,
            how: nvp_core::Resampler::Auto,
        }
    }
}

const RESIZE_MODES: [&str; 5] = ["Longer side", "Width", "Height", "Percent", "Exact size"];

impl ResizeDraft {
    fn to(self) -> ResizeTo {
        match self.mode {
            0 => ResizeTo::LongSide(self.a),
            1 => ResizeTo::Width(self.a),
            2 => ResizeTo::Height(self.a),
            3 => ResizeTo::Percent(self.percent),
            _ => ResizeTo::Exact(self.a, self.b),
        }
    }
}

/// The Batch window's settings and the run in progress.
pub struct BatchUi {
    pub open: bool,
    pub input: String,
    pub output: String,
    /// Name of the macro to run on every picture (`None` = only convert).
    pub macro_name: Option<String>,
    pub format: Format,
    pub quality: u8,
    pub suffix: String,
    pub overwrite: bool,
    pub run: Option<Arc<batch::Shared>>,
    pub started_with: usize,
}

impl Default for BatchUi {
    fn default() -> Self {
        Self {
            open: false,
            input: String::new(),
            output: String::new(),
            macro_name: None,
            format: Format::Jpeg,
            quality: 90,
            suffix: "_edited".into(),
            overwrite: false,
            run: None,
            started_with: 0,
        }
    }
}

/// Everything about macros that the `Ui` keeps.
#[derive(Default)]
pub struct State {
    pub open: bool,
    pub recording: Option<Recording>,
    /// The last recording, waiting to be named and saved.
    pub draft: Option<Macro>,
    pub name: String,
    /// The saved macros (file, macro); `None` until first needed.
    library: Option<Vec<(PathBuf, Macro)>>,
    /// The macro being exported through the file dialog.
    pub exporting: Option<usize>,
    pub resize_open: bool,
    pub resize: ResizeDraft,
    pub batch: BatchUi,
}

/// `~/.config/norsevecpixel/macros` (or under `$XDG_CONFIG_HOME`).
fn macro_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel").join("macros"))
}

/// A file name made from a macro's name: letters and digits, the rest dashes.
fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() { "macro".into() } else { s }
}

impl Ui {
    /// The saved macros, read from the folder the first time.
    pub fn macro_library(&mut self) -> &[(PathBuf, Macro)] {
        if self.macros.library.is_none() {
            let mut found = Vec::new();
            if let Some(dir) = macro_dir()
                && let Ok(entries) = std::fs::read_dir(dir)
            {
                for e in entries.flatten() {
                    let p = e.path();
                    let is_macro = p
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case(nvp_io::macrofile::EXTENSION));
                    if is_macro && let Ok(mut m) = nvp_io::macrofile::load(&p) {
                        if m.name.is_empty() {
                            m.name = p
                                .file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default();
                        }
                        found.push((p, m));
                    }
                }
            }
            found.sort_by_key(|(_, m)| m.name.to_lowercase());
            self.macros.library = Some(found);
        }
        self.macros.library.as_deref().unwrap_or(&[])
    }

    fn reload_macros(&mut self) {
        self.macros.library = None;
        self.macro_library();
    }

    /// Saves `m` in the library (a macro with the same name is replaced).
    pub fn save_macro(&mut self, m: &Macro) -> Result<PathBuf, String> {
        let dir = macro_dir().ok_or("no folder for macros")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let existing = self
            .macro_library()
            .iter()
            .find(|(_, x)| x.name.eq_ignore_ascii_case(&m.name))
            .map(|(p, _)| p.clone());
        let path = existing.unwrap_or_else(|| {
            let base = slug(&m.name);
            let mut n = 1;
            loop {
                let tail = if n == 1 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                let p = dir.join(format!("{base}{tail}.{}", nvp_io::macrofile::EXTENSION));
                if !p.exists() {
                    break p;
                }
                n += 1;
            }
        });
        nvp_io::macrofile::save(&path, m).map_err(|e| e.to_string())?;
        self.reload_macros();
        Ok(path)
    }

    // ---- recording -------------------------------------------------------------------------

    pub fn start_recording(&mut self) {
        if !self.has_document {
            self.message = Some("Open a document first, then record".into());
            return;
        }
        self.macros.recording = Some(Recording::default());
        self.macros.draft = None;
        self.macros.open = true;
        self.message = Some("Recording: what you do to the picture is noted".into());
    }

    pub fn is_recording(&self) -> bool {
        self.macros.recording.is_some()
    }

    pub fn stop_recording(&mut self) {
        self.finish_pending_recording();
        let Some(rec) = self.macros.recording.take() else {
            return;
        };
        if rec.steps.is_empty() {
            self.message = Some("Nothing was recorded".into());
            return;
        }
        let mut note = format!("Recorded {} step(s)", rec.steps.len());
        if rec.lost > 0 {
            note.push_str(&format!(" ({} deleted layer(s) left out)", rec.lost));
        }
        self.message = Some(note);
        self.macros.name = "My macro".into();
        self.macros.draft = Some(Macro {
            name: String::new(),
            steps: rec.steps,
        });
    }

    /// Reads the settings of the adjustment or filter layer added last into the macro.
    fn finish_pending_recording(&mut self) {
        let Some(rec) = self.macros.recording.as_mut() else {
            return;
        };
        let Some(p) = rec.pending.take() else { return };
        if p.adjustment {
            match self.doc.adjustment(p.id) {
                Some(a) => rec.steps.push(MacroStep::Adjust {
                    kind: a.kind().to_string(),
                    params: a.params(),
                }),
                None => rec.lost += 1,
            }
        } else {
            match self.doc.filter(p.id) {
                Some(f) => rec.steps.push(MacroStep::LiveFilter {
                    kind: f.kind().to_string(),
                    params: f.params(),
                }),
                None => rec.lost += 1,
            }
        }
    }

    /// An adjustment or live filter layer was just added: remember it for the recording.
    pub fn note_new_effect_layer(&mut self, id: LayerId, adjustment: bool) {
        self.finish_pending_recording();
        if let Some(rec) = self.macros.recording.as_mut() {
            rec.pending = Some(Pending { id, adjustment });
        }
    }

    /// A filter was applied for good to `layer`.
    pub fn note_applied_filter(&mut self, layer: LayerId, filter: &Filter) {
        if self.macros.recording.is_none() {
            return;
        }
        self.finish_pending_recording();
        let target = match (macrorun::top_target(&self.doc), self.doc.layer(layer)) {
            (Some(top), _) if top == layer => LayerTarget::Top,
            (_, Some(l)) => LayerTarget::Named(l.name.clone()),
            _ => LayerTarget::Top,
        };
        if let Some(rec) = self.macros.recording.as_mut() {
            rec.steps.push(MacroStep::ApplyFilter {
                target,
                kind: filter.kind().to_string(),
                params: filter.params(),
            });
        }
    }

    // ---- running steps ---------------------------------------------------------------------

    /// Runs `steps` on the open document as ONE undo step. With `record`, they are also noted
    /// when a recording is going on. Returns whether it worked (a message says why if not).
    pub fn run_macro_steps(
        &mut self,
        label: &'static str,
        steps: &[MacroStep],
        record: bool,
    ) -> bool {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return false;
        }
        self.settle();
        if record {
            self.finish_pending_recording();
        }
        match macrorun::run_steps(&mut self.doc, steps) {
            Ok(cmds) => {
                if !cmds.is_empty() {
                    self.history.record(Box::new(Batch::applied(label, cmds)));
                }
                if self.selected.is_some_and(|l| self.doc.layer(l).is_none()) {
                    self.selected = self.doc.roots().last().copied();
                }
                self.extra_selected.retain(|l| self.doc.layer(*l).is_some());
                self.forget_document_caches();
                if record && let Some(rec) = self.macros.recording.as_mut() {
                    rec.steps.extend(steps.iter().cloned());
                }
                true
            }
            Err(e) => {
                self.message = Some(format!("The macro stopped at {e}"));
                false
            }
        }
    }

    /// Plays a saved or recorded macro on the open document (one undo step).
    pub fn play_macro(&mut self, m: &Macro) {
        if self.is_recording() {
            self.message = Some("Stop recording before playing a macro".into());
            return;
        }
        if self.run_macro_steps("Macro", &m.steps, false) {
            let name = if m.name.is_empty() { "Macro" } else { &m.name };
            self.message = Some(format!("{name}: {} step(s) done", m.steps.len()));
        }
    }

    pub fn flatten_image(&mut self) {
        self.run_macro_steps("Flatten", &[MacroStep::Flatten], true);
    }

    pub fn flip_image(&mut self, horizontal: bool) {
        self.run_macro_steps("Flip image", &[MacroStep::Flip { horizontal }], true);
    }

    pub fn resize_image(&mut self, to: ResizeTo, how: nvp_core::Resampler) {
        if self.run_macro_steps("Resize image", &[MacroStep::Resize(to, how)], true) {
            let (w, h) = self.doc.canvas_size();
            self.message = Some(format!(
                "The picture is now {w} x {h} px (layers flattened)"
            ));
        }
    }

    // ---- file dialogs ----------------------------------------------------------------------

    pub fn import_macro(&mut self, path: &std::path::Path) -> Result<String, String> {
        let mut m = nvp_io::macrofile::load(path).map_err(|e| e.to_string())?;
        if m.name.is_empty() {
            m.name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Imported macro".into());
        }
        self.save_macro(&m)?;
        Ok(format!("Macro \"{}\" added", m.name))
    }

    pub fn export_macro(&mut self, path: &std::path::Path) -> Result<String, String> {
        let ix = self.macros.exporting.take().ok_or("no macro was chosen")?;
        let m = self
            .macro_library()
            .get(ix)
            .map(|(_, m)| m.clone())
            .ok_or("that macro is gone")?;
        nvp_io::macrofile::save(path, &m).map_err(|e| e.to_string())?;
        Ok(format!("Macro \"{}\" written", m.name))
    }

    // ---- batch -----------------------------------------------------------------------------

    pub fn start_batch(&mut self) {
        let (input, output, no_output, macro_name) = {
            let b = &self.macros.batch;
            (
                PathBuf::from(b.input.trim()),
                PathBuf::from(b.output.trim()),
                b.output.trim().is_empty(),
                b.macro_name.clone(),
            )
        };
        if !input.is_dir() {
            self.message = Some("Choose a folder with pictures first".into());
            return;
        }
        if no_output {
            self.message = Some("Choose a folder for the results".into());
            return;
        }
        if input == output {
            self.message = Some("The results need another folder than the originals".into());
            return;
        }
        let steps = match &macro_name {
            Some(name) => self
                .macro_library()
                .iter()
                .find(|(_, m)| &m.name == name)
                .map(|(_, m)| m.steps.clone())
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let b = &self.macros.batch;
        let job = batch::Job {
            input,
            output,
            steps,
            format: b.format,
            jpeg_quality: b.quality,
            suffix: b.suffix.clone(),
            overwrite: b.overwrite,
        };
        let shared = Arc::new(batch::Shared::default());
        let worker = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("batch".into())
            .spawn(move || batch::run(&job, &worker));
        match spawned {
            Ok(_) => self.macros.batch.run = Some(shared),
            Err(e) => self.message = Some(format!("The batch could not start: {e}")),
        }
    }

    /// Whether a batch is running (the window keeps repainting).
    pub fn batch_running(&self) -> bool {
        self.macros
            .batch
            .run
            .as_ref()
            .is_some_and(|r| !r.finished.load(Ordering::SeqCst))
    }
}

/// A short text for a list of steps.
fn steps_text(steps: &[MacroStep]) -> String {
    steps
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, s.describe()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Macros window.
pub fn macros_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.macros.open {
        return;
    }
    let mut open = true;
    let (mut record, mut stop, mut save, mut discard) = (false, false, false, false);
    let (mut play, mut delete, mut export, mut import) = (None, None, None, false);
    crate::dialogshell::floating(ctx, "Macros", "Macros")
        .default_width(400.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Macros", None, true) {
                open = false;
            }
            ui.weak("Record what you do to a picture, then play it on another one.");
            ui.horizontal(|ui| {
                if app.is_recording() {
                    stop = ui.button("Stop recording").clicked();
                    ui.colored_label(crate::theme::tokens().danger, "Recording...");
                } else {
                    record = ui.button("Record").clicked();
                }
                if ui.button("Import...").clicked() {
                    import = true;
                }
            });
            if app.is_recording() {
                ui.weak(
                    "Noted: adjustment and filter layers, filters applied to a layer, \
                     Flatten, Resize Image and Flip Image (Document menu).",
                );
            }
            if let Some(d) = &app.macros.draft {
                ui.separator();
                ui.strong("Just recorded");
                ui.label(steps_text(&d.steps));
                ui.horizontal(|ui| {
                    ui.add_field(
                        egui::TextEdit::singleline(&mut app.macros.name)
                            .desired_width(200.0)
                            .hint_text("name"),
                    )
                    .named("name");
                    save = ui.button("Save").clicked();
                    discard = ui.button("Discard").clicked();
                });
            }
            ui.separator();
            ui.strong("Saved macros");
            let entries: Vec<Macro> = app.macro_library().iter().map(|(_, m)| m.clone()).collect();
            if entries.is_empty() {
                ui.weak("No saved macros yet.");
            }
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for (i, m) in entries.iter().enumerate() {
                        egui::CollapsingHeader::new(format!(
                            "{} ({} steps)",
                            m.name,
                            m.steps.len()
                        ))
                        .id_salt(("macro", i))
                        .show(ui, |ui| {
                            ui.label(steps_text(&m.steps));
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        app.has_document && !app.is_recording(),
                                        egui::Button::new("Play"),
                                    )
                                    .on_hover_text(
                                        "Run these steps on the open picture; Undo takes them back",
                                    )
                                    .clicked()
                                {
                                    play = Some(i);
                                }
                                if ui.button("Export...").clicked() {
                                    export = Some(i);
                                }
                                if ui.button("Delete").clicked() {
                                    delete = Some(i);
                                }
                            });
                        });
                    }
                });
        });
    if record {
        app.start_recording();
    }
    if stop {
        app.stop_recording();
    }
    if save && let Some(mut d) = app.macros.draft.take() {
        d.name = app.macros.name.trim().to_string();
        if d.name.is_empty() {
            d.name = "Macro".into();
        }
        match app.save_macro(&d) {
            Ok(_) => app.message = Some(format!("Macro \"{}\" saved", d.name)),
            Err(e) => {
                app.message = Some(format!("The macro could not be saved: {e}"));
                app.macros.draft = Some(d);
            }
        }
    }
    if discard {
        app.macros.draft = None;
    }
    if import {
        app.ask_for_path(FileAction::ImportMacro);
    }
    let pick = |app: &mut Ui, i: usize| app.macro_library().get(i).cloned();
    if let Some(i) = play
        && let Some((_, m)) = pick(app, i)
    {
        app.play_macro(&m);
    }
    if let Some(i) = export {
        app.macros.exporting = Some(i);
        app.ask_for_path(FileAction::ExportMacro);
    }
    if let Some(i) = delete
        && let Some((path, m)) = pick(app, i)
    {
        match std::fs::remove_file(&path) {
            Ok(()) => app.message = Some(format!("Macro \"{}\" deleted", m.name)),
            Err(e) => app.message = Some(format!("Could not delete it: {e}")),
        }
        app.macros.library = None;
    }
    app.macros.open = open;
}

/// The Resize Image window.
pub fn resize_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.macros.resize_open {
        return;
    }
    let mut open = true;
    let mut apply = false;
    let (w, h) = app.doc.canvas_size();
    crate::dialogshell::window(ctx, "Resize Image", "Resize Image").show(ctx, |ui| {
        if crate::dialogshell::title_row(ui, "Resize Image", None, true) {
            open = false;
        }
        let d = &mut app.macros.resize;
        ui.label(format!("Now {w} x {h} px"));
        egui::ComboBox::from_id_salt("resize_mode")
            .selected_text(RESIZE_MODES[d.mode.min(4)])
            .show_ui(ui, |ui| {
                for (i, name) in RESIZE_MODES.iter().enumerate() {
                    ui.selectable_value(&mut d.mode, i, *name);
                }
            })
            .named("Resize by");
        ui.horizontal(|ui| match d.mode {
            3 => {
                ui.add_field(
                    egui::DragValue::new(&mut d.percent)
                        .range(1.0..=1000.0)
                        .suffix(" %"),
                )
                .named("Percent");
            }
            4 => {
                ui.add_field(
                    egui::DragValue::new(&mut d.a)
                        .range(1..=16384)
                        .suffix(" px"),
                )
                .named("Width");
                ui.label("x");
                ui.add_field(
                    egui::DragValue::new(&mut d.b)
                        .range(1..=16384)
                        .suffix(" px"),
                )
                .named("Height");
            }
            _ => {
                ui.add_field(
                    egui::DragValue::new(&mut d.a)
                        .range(1..=16384)
                        .suffix(" px"),
                )
                .named("Size");
            }
        });
        egui::ComboBox::from_id_salt("resize_filter")
            .selected_text(d.how.label())
            .show_ui(ui, |ui| {
                for r in nvp_core::Resampler::ALL {
                    ui.selectable_value(&mut d.how, r, r.label());
                }
            })
            .named("Resampling");
        ui.weak(match d.how {
            nvp_core::Resampler::Auto => "Averages when shrinking, smooth when enlarging.",
            nvp_core::Resampler::Nearest => "Hard pixels: for pixel art and screenshots.",
            nvp_core::Resampler::Bilinear => "Smooth, a little soft.",
            nvp_core::Resampler::Bicubic => "Sharper than bilinear.",
            nvp_core::Resampler::Lanczos => "The sharpest; best for photos made much smaller.",
        });
        let (nw, nh) = d.to().size_for(w, h);
        ui.label(format!("Result: {nw} x {nh} px"));
        ui.weak("All layers are flattened into one picture first. Undo takes it back.");
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                apply = ui
                    .add(crate::dialogshell::primary_button("Resize"))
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
    if apply {
        let to = app.macros.resize.to();
        let how = app.macros.resize.how;
        app.resize_image(to, how);
        open = false;
    }
    app.macros.resize_open = open;
}

/// The Batch Process window.
pub fn batch_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.macros.batch.open {
        return;
    }
    let mut open = true;
    let (mut browse_in, mut browse_out, mut start, mut cancel) = (false, false, false, false);
    let names: Vec<String> = app
        .macro_library()
        .iter()
        .map(|(_, m)| m.name.clone())
        .collect();
    let running = app.batch_running();
    crate::dialogshell::floating(ctx, "Batch Process", "Batch Process")
        .default_width(440.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Batch Process", None, true) {
                open = false;
            }
            ui.weak(
                "Every picture in a folder goes through a macro and is saved in another folder.",
            );
            let b = &mut app.macros.batch;
            ui.add_enabled_ui(!running, |ui| {
                egui::Grid::new("batch_grid").num_columns(2).show(ui, |ui| {
                    ui.label("Pictures from");
                    ui.horizontal(|ui| {
                        ui.add_field(egui::TextEdit::singleline(&mut b.input).desired_width(260.0))
                            .named("Pictures from");
                        browse_in = ui.button("Browse...").clicked();
                    });
                    ui.end_row();
                    ui.label("Save results in");
                    ui.horizontal(|ui| {
                        ui.add_field(
                            egui::TextEdit::singleline(&mut b.output).desired_width(260.0),
                        )
                        .named("Save results in");
                        browse_out = ui.button("Browse...").clicked();
                    });
                    ui.end_row();
                    ui.label("Macro");
                    egui::ComboBox::from_id_salt("batch_macro")
                        .selected_text(
                            b.macro_name
                                .clone()
                                .unwrap_or_else(|| "None (only convert)".into()),
                        )
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut b.macro_name, None, "None (only convert)");
                            for n in &names {
                                ui.selectable_value(&mut b.macro_name, Some(n.clone()), n);
                            }
                        })
                        .named("Macro");
                    ui.end_row();
                    ui.label("Format");
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("batch_format")
                            .selected_text(b.format.label())
                            .show_ui(ui, |ui| {
                                for f in Format::ALL {
                                    ui.selectable_value(&mut b.format, f, f.label());
                                }
                            })
                            .named("Format");
                        if b.format == Format::Jpeg {
                            ui.add(
                                crate::slider::Slider::new(&mut b.quality, 1..=100).text("quality"),
                            );
                        }
                    });
                    ui.end_row();
                    ui.label("Add to file names");
                    ui.add_field(egui::TextEdit::singleline(&mut b.suffix).desired_width(120.0))
                        .named("Add to file names");
                    ui.end_row();
                });
                ui.checkbox(&mut b.overwrite, "Replace files that are already there");
            });
            // A line above the status only when there is one (the footer draws its own).
            if b.run.is_some() || !b.input.trim().is_empty() {
                ui.separator();
            }
            let count = if b.input.trim().is_empty() {
                0
            } else {
                batch::pictures_in(std::path::Path::new(b.input.trim())).len()
            };
            match &b.run {
                Some(run) => {
                    let total = run.total.load(Ordering::SeqCst);
                    let done = run.done.load(Ordering::SeqCst);
                    let fraction = if total == 0 {
                        0.0
                    } else {
                        done as f32 / total as f32
                    };
                    ui.add(egui::ProgressBar::new(fraction).text(format!("{done} of {total}")));
                    if run.finished.load(Ordering::SeqCst) {
                        let written = run.written.load(Ordering::SeqCst);
                        let skipped = run.skipped.load(Ordering::SeqCst);
                        let cancelled = run.cancel.load(Ordering::SeqCst);
                        ui.label(format!(
                            "{}{written} written, {skipped} skipped",
                            if cancelled { "Cancelled. " } else { "Done. " }
                        ));
                        if let Ok(f) = run.failures.lock()
                            && !f.is_empty()
                        {
                            ui.colored_label(
                                crate::theme::tokens().warning,
                                format!("{} picture(s) could not be processed:", f.len()),
                            );
                            egui::ScrollArea::vertical()
                                .max_height(140.0)
                                .show(ui, |ui| {
                                    for line in f.iter() {
                                        ui.label(line);
                                    }
                                });
                        }
                    }
                }
                None => {
                    if !b.input.trim().is_empty() {
                        ui.label(format!("{count} picture(s) found"));
                    }
                }
            }
            let finished = b
                .run
                .as_ref()
                .is_some_and(|run| run.finished.load(Ordering::SeqCst));
            let job = b.run.is_some() && !finished;
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    if !running {
                        start = ui
                            .add_enabled(count > 0, crate::dialogshell::primary_button("Start"))
                            .on_hover_text(
                                "Reads PNG, JPEG, WebP and TIFF files (not the ones in folders below)",
                            )
                            .clicked();
                    }
                    if job {
                        cancel = ui
                            .add(crate::dialogshell::secondary_button("Cancel"))
                            .clicked();
                    }
                },
            );
        });
    if running {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if browse_in {
        app.folder_target = Some(FolderTarget::BatchInput);
        app.ask_for_path(FileAction::PickFolder);
    }
    if browse_out {
        app.folder_target = Some(FolderTarget::BatchOutput);
        app.ask_for_path(FileAction::PickFolder);
    }
    if cancel && let Some(run) = &app.macros.batch.run {
        run.cancel.store(true, Ordering::SeqCst);
    }
    if start {
        app.macros.batch.run = None;
        app.start_batch();
    }
    app.macros.batch.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::Adjustment;

    #[test]
    fn recording_notes_the_final_settings_and_playing_is_one_undo_step() {
        let mut ui = Ui::demo();
        ui.start_recording();
        ui.add_adjustment("brightness_contrast");
        let layer = ui.selected.unwrap();
        // The slider is moved after the layer was added: the macro must hold the final value.
        let mut a = ui.doc.adjustment(layer).cloned().unwrap();
        if let Adjustment::BrightnessContrast { brightness, .. } = &mut a {
            *brightness = 0.25;
        }
        ui.exec(nvp_core::SetAdjustment::new(layer, a));
        ui.flip_image(true);
        ui.stop_recording();
        let m = ui.macros.draft.clone().unwrap();
        assert_eq!(m.steps.len(), 2, "{:?}", m.steps);
        match &m.steps[0] {
            MacroStep::Adjust { kind, params } => {
                assert_eq!(kind, "brightness_contrast");
                assert!((params[0] - 0.25).abs() < 1e-6, "{params:?}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(m.steps[1], MacroStep::Flip { horizontal: true });

        // Play it on a different document: one undo step brings the old picture back.
        let mut other = Ui::demo();
        other.macros.recording = None;
        let layers_before = other.doc.walk().len();
        other.play_macro(&m);
        assert_eq!(other.doc.walk().len(), layers_before + 1);
        other.undo();
        assert_eq!(other.doc.walk().len(), layers_before);
    }

    #[test]
    fn an_adjustment_on_one_layer_goes_in_a_group_with_it_and_changes_nothing_else() {
        let mut ui = Ui::demo();
        let red = ui
            .doc
            .walk()
            .into_iter()
            .find(|&id| ui.doc.layer(id).is_some_and(|l| l.name.starts_with("Red")))
            .expect("the demo has a Red layer");
        ui.select_only(red);
        let (blend, opacity) = {
            let l = ui.doc.layer(red).unwrap();
            (l.blend, l.opacity)
        };
        let layers = ui.doc.walk().len();
        let before = nvp_raster::composite_document(&ui.doc);
        ui.add_adjustment("brightness_contrast");
        // A group (for the layer), the layer and the adjustment.
        assert_eq!(ui.doc.walk().len(), layers + 2);
        let adj = ui.selected.unwrap();
        let group = ui.doc.layer(adj).unwrap().parent.expect("inside a group");
        assert_eq!(ui.doc.layer(red).unwrap().parent, Some(group));
        let g = ui.doc.layer(group).unwrap();
        assert_eq!((g.blend, g.opacity), (blend, opacity));
        assert_eq!(ui.doc.layer(red).unwrap().opacity, 1.0);
        // The default adjustment changes nothing, so the picture is the same as before.
        let after = nvp_raster::composite_document(&ui.doc);
        assert_eq!(before.len(), after.len());
        let worst = before
            .iter()
            .zip(&after)
            .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
            .fold(0.0f32, f32::max);
        assert!(worst < 0.01, "the picture changed by {worst}");
        // A second adjustment goes into the same group, not a new one.
        ui.select_only(red);
        ui.add_adjustment("exposure");
        assert_eq!(ui.doc.walk().len(), layers + 3);
        // One undo step takes the second one away; two more take everything back.
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers + 2);
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
        assert_eq!(ui.doc.layer(red).unwrap().opacity, opacity);
    }

    #[test]
    fn file_names_come_from_macro_names() {
        assert_eq!(slug("Web photo!"), "web-photo");
        assert_eq!(slug("  "), "macro");
        assert_eq!(slug("A  B--C 2"), "a-b-c-2");
    }
}
