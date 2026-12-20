//! Plugins in the program: the list window, the plugin folder, the plugin filters in
//! Pixel > Filters and the window for a filter's settings. The host and its sandbox are in the
//! `nvp-plugin` crate; a plugin only ever gets the pixels of one layer and some numbers.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use nvp_core::{LayerId, StrokeRecorder, TiledMask};
use nvp_plugin::{Limits, ParamKind, Plugin, PluginError, PluginHost, Status, load_folder};

use crate::app::{FileAction, FolderTarget, Ui};

/// The most pixels sent to a plugin in one call.
const MAX_PIXELS: u64 = 64_000_000;

/// The plugin folder when none is chosen.
pub fn default_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel").join("plugins"))
}

/// The settings window of one plugin filter.
struct FilterDialog {
    plugin: Arc<Plugin>,
    /// The id of the filter (or of the command when `command` is set).
    filter: String,
    values: Vec<f32>,
    command: bool,
}

/// A plugin command in the background and what is needed to use its answer.
struct CommandJob {
    rx: Receiver<Result<Vec<u8>, PluginError>>,
    revision: u64,
    name: String,
    /// The plugin's interface version and the command groups its calls may use.
    abi: i32,
    groups: u32,
}

/// A plugin call in the background, and what is needed to put its answer in the document.
struct Job {
    rx: Receiver<Result<Vec<u8>, PluginError>>,
    layer: LayerId,
    /// The part of the layer that was sent: x0, y0, x1, y1.
    rect: (u32, u32, u32, u32),
    /// The document as it was when the call started; if it changed the answer is not used.
    revision: u64,
    selection: Option<TiledMask>,
    name: String,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    host: Option<PluginHost>,
    list: Vec<Arc<Plugin>>,
    loaded: bool,
    /// Why the runtime could not start, if so.
    problem: Option<String>,
    dialog: Option<FilterDialog>,
    job: Option<Job>,
    command_job: Option<CommandJob>,
}

impl State {
    /// Reads the plugins the first time they are needed.
    pub fn ensure_loaded(&mut self, dir: Option<&Path>) {
        if !self.loaded {
            self.load_from(dir);
        }
    }

    /// Reads the plugin folder (again).
    pub fn load_from(&mut self, dir: Option<&Path>) {
        self.loaded = true;
        if self.host.is_none() {
            match PluginHost::new() {
                Ok(h) => self.host = Some(h),
                Err(e) => {
                    self.problem = Some(e);
                    return;
                }
            }
        }
        self.problem = None;
        let dir = dir.map(Path::to_path_buf).or_else(default_dir);
        self.list = match (&self.host, dir) {
            (Some(host), Some(dir)) => load_folder(host, &dir),
            _ => Vec::new(),
        };
        crate::aiplugin::register(&self.list);
    }

    /// The plugins read last.
    pub fn plugins(&self) -> &[Arc<Plugin>] {
        &self.list
    }
}

/// What a plugin's file format is wanted for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatUse {
    Import,
    Export,
}

/// File extensions the program reads or writes itself; plugins cannot take these over.
const BUILT_IN: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "tif", "tiff", "svg", "svgz", "nvp", "psd", "ora", "kra", "xcf",
    "pdf", "gif", "jxl",
];

/// The biggest file given to an import plugin.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
}

impl Ui {
    /// The file extensions plugins add for reading or writing (never the built-in ones).
    pub(crate) fn plugin_extensions(&mut self, usage: FormatUse) -> Vec<String> {
        self.plugins
            .ensure_loaded(self.settings.plugin_dir.as_deref());
        let mut out: Vec<String> = Vec::new();
        for p in self.plugins.plugins().iter().filter(|p| p.is_ready()) {
            for f in p.manifest.iter().flat_map(|m| &m.formats) {
                let wanted = match usage {
                    FormatUse::Import => f.import,
                    FormatUse::Export => f.export,
                };
                if wanted {
                    for e in &f.extensions {
                        if !BUILT_IN.contains(&e.as_str()) && !out.contains(e) {
                            out.push(e.clone());
                        }
                    }
                }
            }
        }
        out
    }

    /// The plugin and format that handle `path` (by its extension), if any.
    fn plugin_format_for(
        &mut self,
        path: &Path,
        usage: FormatUse,
    ) -> Option<(Arc<Plugin>, String)> {
        let ext = extension_of(path)?;
        if BUILT_IN.contains(&ext.as_str()) {
            return None;
        }
        self.plugins
            .ensure_loaded(self.settings.plugin_dir.as_deref());
        self.plugins
            .plugins()
            .iter()
            .filter(|p| p.is_ready())
            .find_map(|p| {
                let f = p.manifest.as_ref()?.formats.iter().find(|f| {
                    f.extensions.contains(&ext)
                        && match usage {
                            FormatUse::Import => f.import,
                            FormatUse::Export => f.export,
                        }
                })?;
                Some((Arc::clone(p), f.id.clone()))
            })
    }

    /// Whether a plugin reads files with the extension of `path`.
    pub(crate) fn has_plugin_reader(&mut self, path: &Path) -> bool {
        self.plugin_format_for(path, FormatUse::Import).is_some()
    }

    /// Reads `path` with a plugin when one handles its extension: `None` when none does.
    pub(crate) fn import_with_plugin(
        &mut self,
        path: &Path,
    ) -> Option<Result<nvp_io::Rgba8Image, String>> {
        let (plugin, format) = self.plugin_format_for(path, FormatUse::Import)?;
        let read = || -> Result<nvp_io::Rgba8Image, String> {
            let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
            if len > MAX_FILE_BYTES {
                return Err("the file is too big".into());
            }
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let img = plugin
                .run_import(&format, &bytes, &Limits::for_import())
                .map_err(|e| e.to_string())?;
            Ok(nvp_io::Rgba8Image {
                width: img.width,
                height: img.height,
                data: img.rgba,
                source_profile: None,
            })
        };
        Some(crate::guardio::read("import.plugin", path, read))
    }

    /// Writes the document's picture to `path` with a plugin when one handles its extension.
    pub(crate) fn export_with_plugin(&mut self, path: &Path) -> Option<Result<String, String>> {
        let (plugin, format) = self.plugin_format_for(path, FormatUse::Export)?;
        let (w, h) = self.doc.canvas_size();
        let pixels = nvp_raster::composite_document(&self.doc);
        let mut rgba = Vec::with_capacity(pixels.len() * 4);
        for p in &pixels {
            rgba.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
        }
        let write = || -> Result<String, String> {
            let bytes = plugin
                .run_export(&format, &rgba, w, h, &[], &Limits::default())
                .map_err(|e| e.to_string())?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let tmp = path.with_file_name(format!(".part-{name}"));
            std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                e.to_string()
            })?;
            Ok(format!(
                "Exported {} with the plugin format ({} KB)",
                path.display(),
                bytes.len().div_ceil(1024)
            ))
        };
        Some(write())
    }
}

/// Plugin filters at the end of the Filters menu.
pub fn filter_menu(ui: &mut egui::Ui, app: &mut Ui) {
    app.plugins
        .ensure_loaded(app.settings.plugin_dir.as_deref());
    ui.separator();
    let mut any = false;
    let mut chosen: Option<(Arc<Plugin>, String)> = None;
    for plugin in app.plugins.plugins() {
        let (true, Some(m)) = (plugin.is_ready(), &plugin.manifest) else {
            continue;
        };
        for f in &m.filters {
            any = true;
            let label = format!("{}…", f.name);
            let r = ui.button(label).on_hover_text(if f.description.is_empty() {
                format!("Plugin: {}", m.name)
            } else {
                format!("{} (plugin {})", f.description, m.name)
            });
            if r.clicked() {
                chosen = Some((Arc::clone(plugin), f.id.clone()));
                ui.close();
            }
        }
    }
    if !any {
        ui.add_enabled(
            false,
            egui::Button::new("No plugin filters (see Window > Plugins)"),
        );
    }
    if let Some((plugin, filter)) = chosen {
        let values = plugin
            .manifest
            .as_ref()
            .and_then(|m| m.filters.iter().find(|f| f.id == filter))
            .map(|f| f.params.iter().map(|p| p.default_value()).collect())
            .unwrap_or_default();
        app.plugins.dialog = Some(FilterDialog {
            plugin,
            filter,
            values,
            command: false,
        });
    }
}

/// The Plugins menu: the commands of every plugin that has some, a submenu per plugin.
pub fn plugins_menu(ui: &mut egui::Ui, app: &mut Ui) {
    app.plugins
        .ensure_loaded(app.settings.plugin_dir.as_deref());
    let mut chosen: Option<(Arc<Plugin>, String)> = None;
    let mut any = false;
    for plugin in app.plugins.plugins() {
        let (true, Some(m)) = (plugin.is_ready(), &plugin.manifest) else {
            continue;
        };
        if m.commands.is_empty() {
            continue;
        }
        any = true;
        ui.menu_button(&m.name, |ui| {
            for c in &m.commands {
                let r = ui.add_enabled(app.has_document, egui::Button::new(format!("{}…", c.name)));
                let r = if c.description.is_empty() {
                    r
                } else {
                    r.on_hover_text(&c.description)
                };
                if r.clicked() {
                    chosen = Some((Arc::clone(plugin), c.id.clone()));
                    ui.close();
                }
            }
        });
    }
    if !any {
        ui.add_enabled(false, egui::Button::new("No plugin commands"));
    }
    ui.separator();
    if ui.button("Scripts…").clicked() {
        app.scripts.open = true;
        ui.close();
    }
    if ui.button("Manage Plugins…").clicked() {
        app.plugins.open = true;
        ui.close();
    }
    if let Some((plugin, id)) = chosen {
        let params: Vec<f32> = plugin
            .manifest
            .as_ref()
            .and_then(|m| m.commands.iter().find(|c| c.id == id))
            .map(|c| c.params.iter().map(|p| p.default_value()).collect())
            .unwrap_or_default();
        if params.is_empty() {
            // Nothing to ask: run it.
            app.start_plugin_command(plugin, id, Vec::new());
        } else {
            app.plugins.dialog = Some(FilterDialog {
                plugin,
                filter: id,
                values: params,
                command: true,
            });
        }
    }
}

impl Ui {
    /// Runs the plugin filter of the open settings window on the selected pixel layer.
    fn start_plugin_filter(&mut self) {
        if self.plugins.job.is_some() {
            self.message = Some("A plugin is still working".into());
            return;
        }
        let Some(d) = self.plugins.dialog.take() else {
            return;
        };
        let Some(layer) = self.editable_pixel_layer() else {
            self.message = Some("Select a visible, unlocked pixel layer first".into());
            self.plugins.dialog = Some(d);
            return;
        };
        self.ensure_not_text(layer);
        if self.doc.selection().is_some() && !self.ensure_canvas_aligned(layer) {
            self.plugins.dialog = Some(d);
            return;
        }
        let selection = if self.doc.effective_transform(layer).is_identity() {
            self.doc.selection().cloned()
        } else {
            None
        };
        let Some(img) = self.doc.pixels(layer) else {
            return;
        };
        let Some((x0, y0, x1, y1)) = img.content_bounds() else {
            self.message = Some("The layer is empty".into());
            self.plugins.dialog = Some(d);
            return;
        };
        let (w, h) = (x1 - x0, y1 - y0);
        if u64::from(w) * u64::from(h) > MAX_PIXELS {
            self.message = Some("The layer is too big for a plugin".into());
            self.plugins.dialog = Some(d);
            return;
        }
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                data.extend_from_slice(&img.pixel(x, y));
            }
        }
        let name = d
            .plugin
            .manifest
            .as_ref()
            .and_then(|m| m.filters.iter().find(|f| f.id == d.filter))
            .map_or("Plugin filter".to_string(), |f| f.name.clone());
        let (plugin, filter, values) = (Arc::clone(&d.plugin), d.filter.clone(), d.values.clone());
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("plugin".into())
            .spawn(move || {
                let _ =
                    tx.send(plugin.run_filter(&filter, &data, w, h, &values, &Limits::default()));
            });
        match spawned {
            Ok(_) => {
                self.plugins.job = Some(Job {
                    rx,
                    layer,
                    rect: (x0, y0, x1, y1),
                    revision: self.doc.revision(),
                    selection,
                    name,
                });
                self.message = Some("The plugin is working...".into());
            }
            Err(e) => self.message = Some(format!("The plugin could not start: {e}")),
        }
    }

    /// True while a plugin works in the background.
    pub(crate) fn plugin_busy(&self) -> bool {
        self.plugins.command_job.is_some() || self.plugins.job.is_some()
    }

    /// Runs a plugin's menu command on a thread.
    pub(crate) fn start_plugin_command(
        &mut self,
        plugin: Arc<Plugin>,
        id: String,
        values: Vec<f32>,
    ) {
        if self.plugins.command_job.is_some() || self.plugins.job.is_some() {
            self.message = Some("A plugin is still working".into());
            return;
        }
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        self.finish_text(true);
        let names: Vec<String> = plugin
            .manifest
            .as_ref()
            .and_then(|m| m.commands.iter().find(|c| c.id == id))
            .map(|c| c.params.iter().map(|p| p.id.clone()).collect())
            .unwrap_or_default();
        let params: Vec<(String, f32)> = names.into_iter().zip(values).collect();
        let summary = self.doc_summary();
        let abi = plugin.abi;
        let reads: Vec<String> = plugin
            .manifest
            .as_ref()
            .and_then(|m| m.commands.iter().find(|c| c.id == id))
            .map(|c| c.reads.clone())
            .unwrap_or_default();
        let groups = plugin
            .manifest
            .as_ref()
            .map_or(crate::api::Group::Read.bit(), |m| self.plugin_groups(m));
        let input = if abi >= 2 {
            let extra = match self.plugin_reads(&reads) {
                Ok(e) => e,
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            nvp_plugin::command_input_with(&id, &summary, &params, abi, extra)
        } else {
            nvp_plugin::command_input(&id, &summary, &params)
        };
        let name = plugin
            .manifest
            .as_ref()
            .and_then(|m| m.commands.iter().find(|c| c.id == id))
            .map_or("Plugin command".to_string(), |c| c.name.clone());
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("plugin-command".into())
            .spawn(move || {
                let _ = tx.send(plugin.run_command(&id, input.as_bytes(), &Limits::default()));
            });
        match spawned {
            Ok(_) => {
                self.plugins.command_job = Some(CommandJob {
                    rx,
                    revision: self.doc.revision(),
                    name,
                    abi,
                    groups,
                });
                self.message = Some("The plugin is working...".into());
            }
            Err(e) => self.message = Some(format!("The plugin could not start: {e}")),
        }
    }

    /// Takes in a command's answer when it has come; true while it is still working.
    pub(crate) fn poll_plugin_command(&mut self) -> bool {
        let Some(job) = &self.plugins.command_job else {
            return false;
        };
        let Ok(result) = job.rx.try_recv() else {
            return true;
        };
        let Some(job) = self.plugins.command_job.take() else {
            return false;
        };
        let bytes = match result {
            Ok(b) => b,
            Err(e) => {
                self.message = Some(format!("{}: {e}", job.name));
                return false;
            }
        };
        if self.doc.revision() != job.revision {
            self.message = Some(format!(
                "The document changed while \"{}\" was working, so its answer was not used",
                job.name
            ));
            return false;
        }
        self.message = Some(match nvp_plugin::parse_reply(&bytes) {
            Ok(reply) => match self.apply_plugin_answer(&reply, job.abi, job.groups) {
                Ok(m) => format!("{}: {m}", job.name),
                Err(e) => format!("{} was not applied ({e})", job.name),
            },
            Err(e) => format!("{}: {e}", job.name),
        });
        false
    }

    /// Takes in the plugin's answer when it has come; true while it is still working.
    pub(crate) fn poll_plugin(&mut self) -> bool {
        let Some(job) = &self.plugins.job else {
            return false;
        };
        let Ok(result) = job.rx.try_recv() else {
            return true;
        };
        let Some(job) = self.plugins.job.take() else {
            return false;
        };
        let out = match result {
            Ok(o) => o,
            Err(e) => {
                self.message = Some(format!("{}: {e}", job.name));
                return false;
            }
        };
        if self.doc.revision() != job.revision {
            self.message = Some(format!(
                "The picture changed while \"{}\" was working, so its result was not used",
                job.name
            ));
            return false;
        }
        let (x0, y0, x1, y1) = job.rect;
        let w = x1 - x0;
        let mut rec = StrokeRecorder::new(job.layer);
        if let Some(img) = self.doc.pixels_mut(job.layer) {
            for y in y0..y1 {
                for x in x0..x1 {
                    let weight = job.selection.as_ref().map_or(255, |s| s.get(x, y));
                    if weight == 0 {
                        continue;
                    }
                    let i = (((y - y0) * w + (x - x0)) * 4) as usize;
                    let new = [out[i], out[i + 1], out[i + 2], out[i + 3]];
                    let old = img.pixel(x, y);
                    let mixed = if weight == 255 {
                        new
                    } else {
                        let k = f32::from(weight) / 255.0;
                        std::array::from_fn(|c| {
                            (f32::from(old[c]) + (f32::from(new[c]) - f32::from(old[c])) * k)
                                .round() as u8
                        })
                    };
                    if mixed == old || (mixed[3] == 0 && old[3] == 0) {
                        continue;
                    }
                    rec.touch(img, (x / nvp_core::TILE_SIZE, y / nvp_core::TILE_SIZE));
                    img.set_pixel(x, y, mixed);
                }
            }
        }
        match self.doc.pixels(job.layer).and_then(|img| rec.finish(img)) {
            Some(cmd) => {
                self.history.record(Box::new(cmd.labelled("Plugin filter")));
                self.message = Some(format!("{} done", job.name));
            }
            None => self.message = Some(format!("{} changed no pixels", job.name)),
        }
        false
    }
}

/// The plugin list and the settings window of a filter.
pub fn windows(ctx: &egui::Context, app: &mut Ui) {
    crate::aiplugin::set_approved(&app.settings.plugin_hosts);
    let working = app.poll_plugin() | app.poll_plugin_command();
    if working {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    list_window(ctx, app);
    dialog_window(ctx, app);
}

fn list_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.plugins.open {
        return;
    }
    let mut open = true;
    let (mut reload, mut browse, mut make) = (false, false, false);
    let mut hosts_now = app.settings.plugin_hosts.clone();
    let mut perms_now = app.settings.plugin_perms.clone();
    let dir = app
        .settings
        .plugin_dir
        .clone()
        .or_else(default_dir)
        .unwrap_or_default();
    crate::dialogshell::floating(ctx, "Plugins", "Plugins")
        .default_width(460.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Plugins", None, true) {
                open = false;
            }
            ui.weak("A plugin is a folder with manifest.json and a .wasm file. It runs in a sandbox and only gets the pixels and settings of the action you start.");
            ui.horizontal(|ui| {
                ui.label("Folder");
                ui.add(egui::Label::new(dir.display().to_string()).truncate());
            });
            ui.horizontal(|ui| {
                reload = ui.button("Reload plugins").clicked();
                browse = ui.button("Choose folder...").clicked();
                if !dir.is_dir() {
                    make = ui.button("Create the folder").clicked();
                }
            });
            if let Some(p) = &app.plugins.problem {
                ui.colored_label(crate::theme::tokens().warning, p);
            }
            ui.separator();
            if app.plugins.plugins().is_empty() {
                ui.weak("No plugins found in the folder.");
            }
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for p in app.plugins.plugins() {
                    let folder = p
                        .dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    match (&p.manifest, &p.status) {
                        (Some(m), Status::Ready) => {
                            ui.label(egui::RichText::new(format!("{} {}", m.name, m.version)).strong());
                            if !m.description.is_empty() {
                                ui.weak(&m.description);
                            }
                            let formats: Vec<String> = m
                                .formats
                                .iter()
                                .map(|f| format!("{} (.{})", f.name, f.extensions.join(", .")))
                                .collect();
                            if !formats.is_empty() {
                                ui.weak(format!("File formats: {}", formats.join("; ")));
                            }
                            for ai in &m.ai_providers {
                                ui.weak(format!(
                                    "AI service: {} ({})",
                                    ai.name,
                                    ai.actions.join(", ")
                                ));
                            }
                            let wanted: Vec<&String> =
                                m.ai_providers.iter().flat_map(|a| &a.hosts).collect();
                            if !wanted.is_empty() {
                                ui.label("Allowed to contact:");
                                let mine = hosts_now.entry(m.id.clone()).or_default();
                                let mut seen: Vec<&String> = Vec::new();
                                for h in wanted {
                                    if seen.contains(&h) {
                                        continue;
                                    }
                                    seen.push(h);
                                    let mut on = mine.contains(h);
                                    if ui.checkbox(&mut on, h.as_str()).changed() {
                                        if on {
                                            mine.push(h.clone());
                                        } else {
                                            mine.retain(|x| x != h);
                                        }
                                    }
                                }
                                ui.weak("Your pictures, prompts and key go only to servers ticked here, and only after you confirm each request.");
                            }
                            if !m.permissions.is_empty() {
                                ui.label("Its commands may:");
                                let mine = perms_now.entry(m.id.clone()).or_default();
                                for key in &m.permissions {
                                    let Some(g) = crate::api::Group::ALL
                                        .into_iter()
                                        .find(|g| g.key() == key)
                                    else {
                                        continue;
                                    };
                                    let mut on = mine.contains(key);
                                    if ui
                                        .checkbox(&mut on, g.label())
                                        .on_hover_text("The plugin's commands may run the program's commands of this group (the same commands agents use)")
                                        .changed()
                                    {
                                        if on {
                                            mine.push(key.clone());
                                        } else {
                                            mine.retain(|x| x != key);
                                        }
                                    }
                                }
                                ui.weak("Nothing is allowed until you tick it. Looking at the document is always allowed.");
                            }
                            ui.weak(format!(
                                "{} filter(s), {} command(s){}",
                                m.filters.len(),
                                m.commands.len(),
                                if m.author.is_empty() {
                                    String::new()
                                } else {
                                    format!(", by {}", m.author)
                                }
                            ));
                        }
                        (m, Status::Failed(why)) => {
                            let name = m.as_ref().map_or(folder, |m| m.name.clone());
                            ui.label(egui::RichText::new(name).strong());
                            ui.colored_label(crate::theme::tokens().warning, why);
                        }
                        _ => {}
                    }
                    ui.separator();
                }
            });
        });
    hosts_now.retain(|_, v| !v.is_empty());
    perms_now.retain(|_, v| !v.is_empty());
    if hosts_now != app.settings.plugin_hosts || perms_now != app.settings.plugin_perms {
        app.settings.plugin_hosts = hosts_now;
        app.settings.plugin_perms = perms_now;
        app.settings.save(app.settings_file.as_deref());
    }
    if make {
        match std::fs::create_dir_all(&dir) {
            Ok(()) => app.message = Some(format!("Created {}", dir.display())),
            Err(e) => app.message = Some(format!("Could not create the folder: {e}")),
        }
    }
    if browse {
        app.folder_target = Some(FolderTarget::Plugins);
        app.ask_for_path(FileAction::PickFolder);
    }
    if reload {
        let d = app.settings.plugin_dir.clone();
        app.plugins.load_from(d.as_deref());
        app.message = Some(format!(
            "{} plugin folder(s) read",
            app.plugins.plugins().len()
        ));
    }
    app.plugins.open = open;
}

fn dialog_window(ctx: &egui::Context, app: &mut Ui) {
    let Some(d) = app.plugins.dialog.as_mut() else {
        return;
    };
    let found = d.plugin.manifest.as_ref().and_then(|m| {
        if d.command {
            m.commands
                .iter()
                .find(|c| c.id == d.filter)
                .map(|c| (c.name.clone(), c.description.clone(), c.params.clone()))
        } else {
            m.filters
                .iter()
                .find(|f| f.id == d.filter)
                .map(|f| (f.name.clone(), f.description.clone(), f.params.clone()))
        }
    });
    let Some((title, description, decl_params)) = found else {
        app.plugins.dialog = None;
        return;
    };
    let busy = app.plugins.job.is_some() || app.plugins.command_job.is_some();
    let (mut run, mut cancel) = (false, false);
    crate::dialogshell::floating(ctx, &title, &title)
        .resizable(false)
        .show(ctx, |ui| {
            cancel |= crate::dialogshell::title_row(ui, &title, None, true);
            if !description.is_empty() {
                ui.weak(&description);
            }
            for (p, v) in decl_params.iter().zip(d.values.iter_mut()) {
                match &p.kind {
                    ParamKind::Float { min, max, .. } => {
                        ui.add(crate::slider::Slider::new(v, *min..=*max).text(&p.label));
                    }
                    ParamKind::Int { min, max, .. } => {
                        let mut n = *v as i32;
                        ui.add(crate::slider::Slider::new(&mut n, *min..=*max).text(&p.label));
                        *v = n as f32;
                    }
                    ParamKind::On { .. } => {
                        let mut on = *v >= 0.5;
                        ui.checkbox(&mut on, &p.label);
                        *v = f32::from(u8::from(on));
                    }
                    ParamKind::Choice { options, .. } => {
                        let mut i = (*v as usize).min(options.len() - 1);
                        egui::ComboBox::from_label(&p.label)
                            .selected_text(&options[i])
                            .show_ui(ui, |ui| {
                                for (n, o) in options.iter().enumerate() {
                                    ui.selectable_value(&mut i, n, o);
                                }
                            });
                        *v = i as f32;
                    }
                }
            }
            ui.weak(if d.command {
                "Changes the document as one step; Undo takes it back."
            } else {
                "Works on the selected pixel layer (and the selection). Undo takes it back."
            });
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    run = ui
                        .add_enabled(!busy, crate::dialogshell::primary_button("Apply"))
                        .clicked();
                    cancel |= ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked();
                },
            );
        });
    if cancel {
        app.plugins.dialog = None;
    } else if run {
        let command = app
            .plugins
            .dialog
            .as_ref()
            .filter(|d| d.command)
            .map(|d| (Arc::clone(&d.plugin), d.filter.clone(), d.values.clone()));
        match command {
            Some((plugin, id, values)) => {
                app.plugins.dialog = None;
                app.start_plugin_command(plugin, id, values);
            }
            None => app.start_plugin_filter(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin that inverts red, green and blue.
    const WAT: &str = r#"
    (module
      (memory (export "memory") 1)
      (global $heap (mut i32) (i32.const 1024))
      (func (export "nvp_abi_version") (result i32) i32.const 1)
      (func (export "nvp_alloc") (param $len i32) (result i32)
        (local $p i32) (local $end i32)
        global.get $heap local.set $p
        local.get $p local.get $len i32.add local.set $end
        (block $done
          (loop $grow
            local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
            i32.const 1 memory.grow i32.const -1 i32.eq
            (if (then i32.const 0 return))
            br $grow))
        local.get $end global.set $heap
        local.get $p)
      (func (export "nvp_filter") (param i32 i32 i32 i32 i32 i32) (result i32)
        (local $i i32) (local $n i32) (local $q i32)
        local.get 2 local.get 3 i32.mul local.set $n
        (block $end
          (loop $next
            local.get $i local.get $n i32.ge_u br_if $end
            local.get 1 local.get $i i32.const 2 i32.shl i32.add local.set $q
            local.get $q local.get $q i32.load8_u i32.const 255 i32.xor i32.store8
            local.get $q i32.const 1 i32.add local.get $q i32.const 1 i32.add i32.load8_u i32.const 255 i32.xor i32.store8
            local.get $q i32.const 2 i32.add local.get $q i32.const 2 i32.add i32.load8_u i32.const 255 i32.xor i32.store8
            local.get $i i32.const 1 i32.add local.set $i
            br $next))
        i32.const 0))"#;

    const MANIFEST: &str = r#"{"format": "norsevecpixel-plugin", "manifest_version": 1,
        "id": "invert", "name": "Invert Colours", "version": "1.0", "wasm": "p.wasm",
        "filters": [{"id": "invert", "name": "Invert"}]}"#;

    fn wait(ui: &mut Ui) {
        for _ in 0..600 {
            if !ui.poll_plugin() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the plugin never answered");
    }

    #[test]
    fn a_plugin_filter_runs_on_the_layer_inside_the_selection_and_undoes() {
        let root = std::env::temp_dir().join(format!("nvp-ui-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("invert");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), MANIFEST).unwrap();
        std::fs::write(dir.join("p.wasm"), wat::parse_str(WAT).unwrap()).unwrap();

        let mut ui = Ui::demo();
        ui.settings.plugin_dir = Some(root.clone());
        ui.plugins.load_from(Some(&root));
        assert_eq!(ui.plugins.plugins().len(), 1);
        let plugin = Arc::clone(&ui.plugins.plugins()[0]);
        assert!(plugin.is_ready(), "{:?}", plugin.status);

        let id = ui
            .doc
            .add_layer(None, "Photo", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 40, 40, [200, 100, 50, 255]);
        ui.select_only(id);
        let (cw, ch) = ui.doc.canvas_size();
        // Only the left half of the square is selected.
        ui.doc
            .set_selection(Some(TiledMask::rect(cw, ch, 10, 10, 30, 50)));
        ui.plugins.dialog = Some(FilterDialog {
            plugin: Arc::clone(&plugin),
            filter: "invert".into(),
            values: vec![],
            command: false,
        });
        ui.start_plugin_filter();
        assert!(ui.plugins.job.is_some(), "{:?}", ui.message);
        wait(&mut ui);
        let px = |ui: &Ui, x, y| ui.doc.pixels(id).unwrap().pixel(x, y);
        assert_eq!(px(&ui, 15, 15), [55, 155, 205, 255], "inside the selection");
        assert_eq!(
            px(&ui, 45, 15),
            [200, 100, 50, 255],
            "outside it nothing changed"
        );
        ui.undo();
        assert_eq!(px(&ui, 15, 15), [200, 100, 50, 255]);

        // A layer that changed while the plugin worked is not overwritten.
        ui.doc.set_selection(None);
        ui.plugins.dialog = Some(FilterDialog {
            plugin,
            filter: "invert".into(),
            values: vec![],
            command: false,
        });
        ui.start_plugin_filter();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .set_pixel(0, 0, [1, 2, 3, 255]);
        wait(&mut ui);
        assert_eq!(px(&ui, 15, 15), [200, 100, 50, 255]);
        assert!(
            ui.message
                .clone()
                .unwrap_or_default()
                .contains("changed while")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Writes the test plugin to the folder named in `NVP_PLUGIN_OUT`, to look at it in the
    /// program: `NVP_PLUGIN_OUT=/some/dir cargo test -p nvp-ui write_a_plugin -- --ignored`.
    #[test]
    #[ignore]
    fn write_a_plugin_for_looking_at() {
        let Some(root) = std::env::var_os("NVP_PLUGIN_OUT") else {
            return;
        };
        let dir = std::path::PathBuf::from(root).join("invert");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), MANIFEST).unwrap();
        std::fs::write(dir.join("p.wasm"), wat::parse_str(WAT).unwrap()).unwrap();
        command_plugin(&std::path::PathBuf::from(
            std::env::var_os("NVP_PLUGIN_OUT").unwrap(),
        ));
    }

    /// A plugin whose command always answers with the same operations (made of handles only, so
    /// it needs no layer numbers): a red square on a new layer called "From plugin".
    fn command_plugin(root: &std::path::Path) -> PathBuf {
        let reply = r#"{"message":"Made a square","ops":[{"op":"add_layer","name":"From plugin","as":"a"},{"op":"fill_rect","layer":"a","x":10,"y":10,"w":20,"h":20,"color":[255,0,0,255]}]}"#;
        let escaped = reply.replace('"', "\\\"");
        let wat = format!(
            r#"(module
              (memory (export "memory") 1)
              (data (i32.const 2048) "{escaped}")
              (global $heap (mut i32) (i32.const 8192))
              (func (export "nvp_abi_version") (result i32) i32.const 1)
              (func (export "nvp_alloc") (param $len i32) (result i32)
                (local $p i32) (local $end i32)
                global.get $heap local.set $p
                local.get $p local.get $len i32.add local.set $end
                (block $done
                  (loop $grow
                    local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
                    i32.const 1 memory.grow i32.const -1 i32.eq
                    (if (then i32.const 0 return))
                    br $grow))
                local.get $end global.set $heap
                local.get $p)
              (func (export "nvp_command") (param i32 i32 i32) (result i64)
                i64.const {len} i64.const 32 i64.shl i64.const 2048 i64.or))"#,
            len = reply.len()
        );
        let dir = root.join("squares");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"format": "norsevecpixel-plugin", "manifest_version": 1, "id": "squares",
                "name": "Squares", "version": "1", "wasm": "p.wasm",
                "commands": [{"id": "square", "name": "Red square"}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("p.wasm"), wat::parse_str(wat).unwrap()).unwrap();
        dir
    }

    #[test]
    fn a_plugin_command_makes_changes_that_undo_as_one_step() {
        let root = std::env::temp_dir().join(format!("nvp-ui-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        command_plugin(&root);
        let mut ui = Ui::demo();
        ui.plugins.load_from(Some(&root));
        let plugin = Arc::clone(&ui.plugins.plugins()[0]);
        assert!(plugin.is_ready(), "{:?}", plugin.status);
        let layers = ui.doc.walk().len();
        ui.start_plugin_command(plugin, "square".into(), vec![]);
        assert!(ui.plugins.command_job.is_some(), "{:?}", ui.message);
        for _ in 0..600 {
            if !ui.poll_plugin_command() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(ui.doc.walk().len(), layers + 1, "{:?}", ui.message);
        let made = ui.selected.unwrap();
        assert_eq!(ui.doc.layer(made).unwrap().name, "From plugin");
        assert_eq!(ui.doc.pixels(made).unwrap().pixel(15, 15), [255, 0, 0, 255]);
        assert!(
            ui.message
                .clone()
                .unwrap_or_default()
                .contains("Made a square")
        );
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A format plugin: reading any file gives a 2 x 2 picture; writing gives the pixels back.
    fn format_plugin(root: &std::path::Path, extensions: &str) -> PathBuf {
        let wat = r#"(module
          (memory (export "memory") 1)
          (data (i32.const 2048) "\02\00\00\00\02\00\00\00\ff\00\00\ff\00\ff\00\ff\00\00\ff\ff\ff\ff\ff\ff")
          (global $heap (mut i32) (i32.const 8192))
          (func (export "nvp_abi_version") (result i32) i32.const 1)
          (func (export "nvp_alloc") (param $len i32) (result i32)
            (local $p i32) (local $end i32)
            global.get $heap local.set $p
            local.get $p local.get $len i32.add local.set $end
            (block $done
              (loop $grow
                local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
                i32.const 1 memory.grow i32.const -1 i32.eq
                (if (then i32.const 0 return))
                br $grow))
            local.get $end global.set $heap
            local.get $p)
          (func (export "nvp_import") (param i32 i32 i32) (result i64)
            i64.const 24 i64.const 32 i64.shl i64.const 2048 i64.or)
          (func (export "nvp_export") (param $index i32) (param $ptr i32) (param $w i32) (param $h i32) (param i32 i32) (result i64)
            local.get $w local.get $h i32.mul i32.const 2 i32.shl i64.extend_i32_u i64.const 32 i64.shl
            local.get $ptr i64.extend_i32_u i64.or))"#;
        let dir = root.join("xyz");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"format": "norsevecpixel-plugin", "manifest_version": 1, "id": "xyz",
                "name": "XYZ", "version": "1", "wasm": "p.wasm",
                "formats": [{{"id": "xyz", "name": "XYZ picture", "extensions": {extensions},
                              "import": true, "export": true}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("p.wasm"), wat::parse_str(wat).unwrap()).unwrap();
        dir
    }

    #[test]
    fn a_format_plugin_opens_places_and_exports_files_by_their_extension() {
        let root = std::env::temp_dir().join(format!("nvp-ui-fmt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // The plugin also claims "png", which the program keeps for itself.
        format_plugin(&root, r#"["xyz", "PNG"]"#);
        let mut ui = Ui::demo();
        ui.settings.plugin_dir = Some(root.clone());
        ui.plugins.load_from(Some(&root));
        assert_eq!(
            ui.plugin_extensions(FormatUse::Import),
            ["xyz"],
            "built-in extensions are not taken over"
        );
        let file = root.join("art.xyz");
        std::fs::write(&file, b"whatever").unwrap();
        // Open: a new document from the plugin's picture.
        ui.open_any(&file).unwrap();
        assert_eq!(ui.doc.canvas_size(), (2, 2));
        let bg = ui.doc.walk()[0];
        assert_eq!(ui.doc.pixels(bg).unwrap().pixel(0, 0), [255, 0, 0, 255]);
        // Place: a layer in a document.
        let layers = ui.doc.walk().len();
        ui.place_file(&file).unwrap();
        assert_eq!(ui.doc.walk().len(), layers + 1);
        // Export: the file holds the document's pixels as the plugin wrote them.
        let out = root.join("copy.xyz");
        let done = ui
            .export_with_plugin(&out)
            .expect("the plugin handles .xyz");
        assert!(done.is_ok(), "{done:?}");
        assert_eq!(std::fs::metadata(&out).unwrap().len(), 2 * 2 * 4);
        // Other extensions are not the plugin's.
        assert!(ui.export_with_plugin(&root.join("a.png")).is_none());
        assert!(ui.import_with_plugin(&root.join("a.jpg")).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
