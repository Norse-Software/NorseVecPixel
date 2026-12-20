//! A file chooser drawn inside the program. It needs no extra libraries or desktop portals, so
//! it behaves the same in an AppImage on every system.
//!
//! The look is "Aurora": a grid of tiles (glass folders whose front runs from the accent into
//! the look's second hue, picture files as thumbnails) with a gradient ring round the chosen tile,
//! a column of places at the left and the path above. A list view (rows with size or item count
//! and a large preview of the chosen picture) is one click away. Only the tiles or rows on screen
//! are drawn, so folders with many thousands of entries stay quick.

use crate::theme::{FieldExt as _, Named as _};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use egui::{Color32, Key};

use crate::icons::Icon;
use crate::theme;

/// A tile of the grid, the gap between tiles and the corner radius of a tile.
const TILE_W: f32 = 88.0;
const TILE_H: f32 = 124.0;
const TILE_GAP: f32 = 4.0;
const TILE_RADIUS: f32 = 12.0;
/// The folder on a tile, and the box a picture's thumbnail is fitted into.
const TILE_ICON: f32 = 60.0;
const TILE_THUMB: egui::Vec2 = egui::vec2(72.0, 54.0);
/// The name under a tile and the line under it.
const TILE_NAME: f32 = 12.5;
const TILE_SUB: f32 = theme::TEXT_CAPTION;
/// A row of the list view and its icon.
const ROW_H: f32 = 33.0;
const ROW_ICON: f32 = 24.0;
/// Width of the large preview next to the list view.
const PREVIEW: f32 = 200.0;
/// The places column, its rows and their pitch.
const PLACES_W: f32 = 140.0;
const PLACE_ROW: f32 = 26.0;
/// The ring round the chosen tile.
const RING: f32 = 2.0;
/// A folder with more entries than this says "10000+ items" (counting stops there).
const MAX_COUNT: usize = 10_000;
/// The view the next dialog opens in: the last one chosen in this run (grid at first).
static LIST_VIEW: AtomicBool = AtomicBool::new(false);

/// Draws a preview inside `slot`, keeping its proportions, with rounded corners and the pearl
/// edge; returns where it landed.
fn paint_fitted(
    ui: &egui::Ui,
    tex: &egui::TextureHandle,
    slot: egui::Rect,
    radius: f32,
) -> egui::Rect {
    let [w, h] = tex.size();
    let scale = (slot.width() / w.max(1) as f32).min(slot.height() / h.max(1) as f32);
    let rect = egui::Rect::from_center_size(slot.center(), egui::vec2(w as f32, h as f32) * scale);
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    egui::Image::from_texture(tex)
        .corner_radius(r)
        .paint_at(ui, rect);
    ui.painter().rect_stroke(
        rect,
        r,
        egui::Stroke::new(1.0, theme::tokens().pearl),
        egui::StrokeKind::Inside,
    );
    rect
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Open,
    Save,
    /// Choose a folder: only folders are listed, and the current (or the picked) one is returned.
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    /// The file's size in bytes (0 for folders).
    pub size: u64,
}

/// What the user did with the dialog this frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Open,
    Chosen(PathBuf),
    Cancelled,
}

/// How the entries are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Tiles with large folders and thumbnails.
    Grid,
    /// Rows with a size or item count, and a large preview beside them.
    List,
}

/// Lists a directory: folders first, then files whose extension is in `extensions`
/// (case-insensitive; an empty list shows all files). Hidden entries are skipped unless asked for.
pub fn list_dir(dir: &Path, extensions: &[&str], show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        // `metadata` follows symlinks, so a link to a folder counts as a folder.
        let Ok(meta) = std::fs::metadata(item.path()) else {
            continue;
        };
        let is_dir = meta.is_dir();
        if !is_dir && !extensions.is_empty() {
            let ok = Path::new(&name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)));
            if !ok {
                continue;
            }
        }
        let size = if is_dir { 0 } else { meta.len() };
        entries.push(Entry { name, is_dir, size });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// The full path for what the user typed. Absolute input is used as it is, anything else is
/// relative to `dir`. With `default_ext`, a name without extension gets one (saving).
pub fn resolve(dir: &Path, typed: &str, default_ext: Option<&str>) -> Option<PathBuf> {
    let typed = typed.trim();
    if typed.is_empty() || typed.ends_with('/') {
        return None;
    }
    let mut path = if Path::new(typed).is_absolute() {
        PathBuf::from(typed)
    } else {
        dir.join(typed)
    };
    if path.extension().is_none()
        && let Some(ext) = default_ext
    {
        path.set_extension(ext);
    }
    Some(path)
}

/// The folder as the path field shows it: the home folder written as `~`.
pub fn shown_path(dir: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && home.as_os_str().len() > 1
        && let Ok(rest) = dir.strip_prefix(home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rest.display())
        };
    }
    dir.display().to_string()
}

/// The folder typed into the path field: `~` and `~/...` mean the home folder.
pub fn typed_path(text: &str, home: Option<&Path>) -> PathBuf {
    let text = text.trim();
    match (text, home) {
        ("~", Some(home)) => home.to_path_buf(),
        (t, Some(home)) if t.starts_with("~/") => home.join(&t[2..]),
        (t, _) => PathBuf::from(t),
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
}

/// What a folder tile says under its name.
pub fn count_text(count: Option<usize>) -> String {
    match count {
        None => "No access".to_string(),
        Some(0) => "Empty".to_string(),
        Some(1) => "1 item".to_string(),
        Some(n) if n >= MAX_COUNT => format!("{MAX_COUNT}+ items"),
        Some(n) => format!("{n} items"),
    }
}

/// Counts the entries of a folder (hidden ones only when asked), up to `MAX_COUNT`; `None` when
/// it cannot be read.
fn count_entries(dir: &Path, show_hidden: bool) -> Option<usize> {
    let mut n = 0;
    for item in std::fs::read_dir(dir).ok()?.flatten() {
        if !show_hidden && item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        n += 1;
        if n >= MAX_COUNT {
            break;
        }
    }
    Some(n)
}

/// The entry counts of folder tiles, worked out on a thread for the tiles on screen only (a
/// folder on a slow disk never stalls the window).
struct ItemCounts {
    jobs: mpsc::Sender<(PathBuf, bool)>,
    done: mpsc::Receiver<(PathBuf, bool, Option<usize>)>,
    known: HashMap<(PathBuf, bool), Option<Option<usize>>>,
}

impl ItemCounts {
    fn new(ctx: &egui::Context) -> Self {
        let (jobs, rx) = mpsc::channel::<(PathBuf, bool)>();
        let (tx, done) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = nvp_raster::lower_thread_priority();
            while let Ok((dir, hidden)) = rx.recv() {
                let n = count_entries(&dir, hidden);
                if tx.send((dir, hidden, n)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self {
            jobs,
            done,
            known: HashMap::new(),
        }
    }

    /// The count of `dir` once it is known; the first call starts the work.
    fn get(&mut self, dir: &Path, hidden: bool) -> Option<Option<usize>> {
        while let Ok((d, h, n)) = self.done.try_recv() {
            self.known.insert((d, h), Some(n));
        }
        let key = (dir.to_path_buf(), hidden);
        if let Some(v) = self.known.get(&key) {
            return *v;
        }
        if self.known.len() > 20_000 {
            self.known.clear();
        }
        self.known.insert(key.clone(), None);
        let _ = self.jobs.send(key);
        None
    }
}

/// Shortcuts shown on the left: only folders that exist.
pub fn places() -> Vec<(String, PathBuf)> {
    let home = home_dir();
    let mut out = Vec::new();
    if let Some(home) = &home {
        out.push(("Home".to_string(), home.clone()));
        for name in ["Desktop", "Pictures", "Documents", "Downloads"] {
            let p = home.join(name);
            if p.is_dir() {
                out.push((name.to_string(), p));
            }
        }
    }
    out.push(("Computer".to_string(), PathBuf::from("/")));
    out
}

/// What one tile or row asked for this frame.
#[derive(Default)]
struct Clicks {
    picked: Option<usize>,
    opened: Option<usize>,
}

pub struct FileBrowser {
    mode: Mode,
    title: &'static str,
    extensions: Vec<String>,
    default_ext: Option<&'static str>,
    dir: PathBuf,
    dir_text: String,
    name: String,
    show_hidden: bool,
    entries: Vec<Entry>,
    error: Option<String>,
    /// Saving over an existing file needs a second click.
    confirm_overwrite: bool,
    places: Vec<(String, PathBuf)>,
    /// Picture previews, started on first use because they need the egui context.
    thumbs: Option<crate::thumbs::Thumbs>,
    /// Entry counts of folder tiles, started on first use like the previews.
    counts: Option<ItemCounts>,
    /// The folder picked with one click (two clicks open it).
    picked_dir: Option<String>,
    /// The name box holds the name of a file picked in the folder shown (a click or the
    /// arrows), not a name the person typed or the dialog started with: it is cleared when
    /// the folder changes, so another folder never shows the stale name of a file that is not
    /// there (a name typed in the box is kept, for saving it elsewhere).
    name_picked: bool,
    view: View,
    /// The entry the keyboard moved to: scrolled into view on the next frame.
    scroll_to: Option<usize>,
    /// Tiles per row in the last frame (the step of Up and Down in the grid).
    columns: usize,
}

impl FileBrowser {
    pub fn new(
        mode: Mode,
        title: &'static str,
        extensions: &[&str],
        default_ext: Option<&'static str>,
        start_dir: PathBuf,
        name: String,
    ) -> Self {
        let mut b = Self {
            mode,
            title,
            extensions: extensions.iter().map(|e| (*e).to_string()).collect(),
            default_ext,
            dir: start_dir.clone(),
            dir_text: String::new(),
            name,
            show_hidden: false,
            entries: Vec::new(),
            error: None,
            confirm_overwrite: false,
            places: places(),
            thumbs: None,
            counts: None,
            picked_dir: None,
            name_picked: false,
            view: if LIST_VIEW.load(Ordering::Relaxed) {
                View::List
            } else {
                View::Grid
            },
            scroll_to: None,
            columns: 1,
        };
        b.go_to(start_dir);
        b
    }

    #[cfg(test)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Changes folder. If it cannot be read, stays where it was and says why.
    pub fn go_to(&mut self, dir: PathBuf) {
        match list_dir(
            &dir,
            &self
                .extensions
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            self.show_hidden,
        ) {
            Ok(mut entries) => {
                if self.mode == Mode::Folder {
                    entries.retain(|e| e.is_dir);
                }
                self.dir = dir.canonicalize().unwrap_or(dir);
                self.dir_text = shown_path(&self.dir, home_dir().as_deref());
                self.entries = entries;
                self.picked_dir = None;
                self.error = None;
                self.confirm_overwrite = false;
                self.scroll_to = None;
                if self.name_picked {
                    self.name.clear();
                    self.name_picked = false;
                }
            }
            Err(e) => self.error = Some(format!("Cannot open {}: {e}", dir.display())),
        }
    }

    fn up(&mut self) {
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            self.go_to(parent);
        }
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        LIST_VIEW.store(view == View::List, Ordering::Relaxed);
    }

    /// Whether `entry` is the chosen one: the picked folder, or (with no folder picked) the
    /// file whose name is in the name box.
    fn is_selected(&self, entry: &Entry) -> bool {
        if entry.is_dir {
            self.picked_dir.as_deref() == Some(entry.name.as_str())
        } else {
            self.picked_dir.is_none() && self.name == entry.name
        }
    }

    fn selected_index(&self) -> Option<usize> {
        self.entries.iter().position(|e| self.is_selected(e))
    }

    /// One click on an entry: a folder is picked, a file's name goes into the name box.
    fn pick(&mut self, index: usize) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        if entry.is_dir {
            self.picked_dir = Some(entry.name.clone());
        } else {
            self.name = entry.name.clone();
            self.name_picked = true;
            self.picked_dir = None;
            self.confirm_overwrite = false;
        }
    }

    /// The keyboard (when no text field has it): arrows move the choice, Enter opens the chosen
    /// folder or file, Backspace goes to the parent folder. Returns the entry to open.
    fn keys(&mut self, ctx: &egui::Context) -> Option<usize> {
        if ctx.text_edit_focused() {
            return None;
        }
        let n = self.entries.len();
        let step = if self.view == View::Grid {
            self.columns.max(1)
        } else {
            1
        };
        let now = self.selected_index();
        let mut to = None;
        let mut open = false;
        let mut up = false;
        ctx.input_mut(|i| {
            let m = egui::Modifiers::NONE;
            if i.consume_key(egui::Modifiers::ALT, Key::ArrowUp) || i.consume_key(m, Key::Backspace)
            {
                up = true;
            }
            if n == 0 {
                return;
            }
            let at = |d: isize| -> usize {
                now.map_or(0, |c| (c as isize + d).clamp(0, n as isize - 1) as usize)
            };
            if i.consume_key(m, Key::ArrowRight) {
                to = Some(at(1));
            }
            if i.consume_key(m, Key::ArrowLeft) {
                to = Some(at(-1));
            }
            if i.consume_key(m, Key::ArrowDown) {
                to = Some(at(step as isize));
            }
            if i.consume_key(m, Key::ArrowUp) {
                to = Some(at(-(step as isize)));
            }
            if i.consume_key(m, Key::Home) {
                to = Some(0);
            }
            if i.consume_key(m, Key::End) {
                to = Some(n - 1);
            }
            if now.is_some() && i.consume_key(m, Key::Enter) {
                open = true;
            }
        });
        if up {
            self.up();
            return None;
        }
        if let Some(to) = to {
            self.pick(to);
            self.scroll_to = Some(to);
        }
        if open { now } else { None }
    }

    /// Decides what the typed name means: a path to return, or an error shown in the dialog.
    /// Returns `None` when the user must first confirm replacing a file.
    fn try_choose(&mut self) -> Option<PathBuf> {
        if self.mode == Mode::Folder {
            return Some(
                self.picked_dir
                    .as_ref()
                    .map_or_else(|| self.dir.clone(), |d| self.dir.join(d)),
            );
        }
        // A name that is an existing folder means "go there", whatever the dialog is for.
        if let Some(raw) = resolve(&self.dir, &self.name, None)
            && raw.is_dir()
        {
            self.name.clear();
            self.go_to(raw);
            return None;
        }
        let Some(path) = resolve(&self.dir, &self.name, self.default_ext) else {
            self.error = Some("Type a file name".into());
            return None;
        };
        match self.mode {
            Mode::Open => {
                if path.is_file() {
                    Some(path)
                } else {
                    self.error = Some(format!("{} is not a file", path.display()));
                    None
                }
            }
            Mode::Folder => None,
            Mode::Save => {
                if path.exists() && !self.confirm_overwrite {
                    self.confirm_overwrite = true;
                    return None;
                }
                if path.parent().is_some_and(|p| !p.is_dir()) {
                    self.error = Some("That folder does not exist".into());
                    return None;
                }
                Some(path)
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        let mut outcome = Outcome::Open;
        let mut navigate: Option<PathBuf> = None;
        let mut choose = false;
        let mut clicks = Clicks::default();

        let title = self.title;
        let screen = ctx.content_rect();
        crate::dialogshell::window(ctx, title, title)
            .resizable(true)
            .default_size([
                780.0_f32.min(screen.width() - 24.0),
                560.0_f32.min(screen.height() - 24.0),
            ])
            .max_width(screen.width() - 12.0)
            .max_height(screen.height() - 12.0)
            .constrain(true)
            .show(ctx, |ui| {
                if crate::dialogshell::title_row(ui, title, None, true) {
                    outcome = Outcome::Cancelled;
                }
                if let Some(to) = self.toolbar(ui) {
                    navigate = Some(to);
                }
                let (rule, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 1.0),
                    egui::Sense::hover(),
                );
                ui.painter()
                    .rect_filled(rule, 0.0, theme::tokens().hairline);
                // What the messages and the footer below the body take.
                let lines = usize::from(self.confirm_overwrite) + usize::from(self.error.is_some());
                let below = 2.0 * theme::SPACE_LG
                    + 1.0
                    + crate::dialogshell::FOOTER_HEIGHT
                    + 22.0 * lines as f32
                    + 2.0 * ui.spacing().item_spacing.y;
                let body_h = (ui.available_height() - below).max(150.0);
                let body_w = ui.available_width();
                ui.allocate_ui(egui::vec2(body_w, body_h), |ui| {
                    ui.set_min_size(egui::vec2(body_w, body_h));
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::SPACE_MD;
                        if let Some(to) = self.places_column(ui, body_h) {
                            navigate = Some(to);
                        }
                        let (rule, _) =
                            ui.allocate_exact_size(egui::vec2(1.0, body_h), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rule, 0.0, theme::tokens().hairline);
                        clicks = match self.view {
                            View::Grid => self.grid(ui, ctx, body_h),
                            View::List => self.list(ui, ctx, body_h),
                        };
                    });
                });
                if self.confirm_overwrite {
                    ui.colored_label(
                        theme::tokens().warning,
                        "A file with this name exists. Press Replace to overwrite it.",
                    );
                }
                if let Some(e) = &self.error {
                    ui.colored_label(theme::tokens().danger, e);
                }
                let ok_label = match (self.mode, self.confirm_overwrite) {
                    (Mode::Open, _) => "Open",
                    (Mode::Folder, _) => "Choose",
                    (Mode::Save, false) => "Save",
                    (Mode::Save, true) => "Replace",
                };
                let (entered, (ok, cancel)) = crate::dialogshell::footer(
                    ui,
                    |ui| {
                        let folder_mode = self.mode == Mode::Folder;
                        let label = if folder_mode { "Folder" } else { "Name" };
                        ui.label(egui::RichText::new(label).color(theme::tokens().text_dim));
                        let mut shown = if folder_mode {
                            self.picked_dir
                                .as_ref()
                                .map_or_else(|| self.dir.clone(), |d| self.dir.join(d))
                                .display()
                                .to_string()
                        } else {
                            String::new()
                        };
                        let edit = if folder_mode {
                            ui.add_field_enabled(
                                false,
                                egui::TextEdit::singleline(&mut shown)
                                    .desired_width((ui.available_width() - 60.0).max(80.0)),
                            )
                        } else {
                            ui.add_field(
                                egui::TextEdit::singleline(&mut self.name)
                                    .desired_width((ui.available_width() - 60.0).max(80.0)),
                            )
                        }
                        .named(label);
                        if edit.changed() {
                            self.confirm_overwrite = false;
                            self.picked_dir = None;
                            self.name_picked = false;
                        }
                        edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    },
                    |ui| {
                        let ok = ui
                            .add(crate::dialogshell::primary_button(ok_label))
                            .clicked();
                        let cancel = ui
                            .add(crate::dialogshell::secondary_button("Cancel"))
                            .clicked();
                        (ok, cancel)
                    },
                );
                if entered || ok {
                    choose = true;
                }
                if cancel {
                    outcome = Outcome::Cancelled;
                }
            });

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            outcome = Outcome::Cancelled;
        }
        if let Some(i) = self.keys(ctx) {
            clicks.opened = Some(i);
        }
        if let Some(i) = clicks.picked {
            self.pick(i);
        }
        if let Some(i) = clicks.opened
            && let Some(entry) = self.entries.get(i).cloned()
        {
            if entry.is_dir {
                navigate = Some(self.dir.join(&entry.name));
            } else {
                self.name = entry.name;
                self.picked_dir = None;
                choose = true;
            }
        }
        if let Some(dir) = navigate {
            self.go_to(dir);
        }
        if choose
            && outcome == Outcome::Open
            && let Some(path) = self.try_choose()
        {
            outcome = Outcome::Chosen(path);
        }
        outcome
    }

    /// Up, the path, the view switch and the Hidden switch. Returns a folder to go to.
    fn toolbar(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        let t = theme::tokens();
        let mut go = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::SPACE_MD;
            if up_button(ui).clicked() {
                self.up();
            }
            // Room for the view switch and the Hidden switch at the right.
            let right = 132.0 + 100.0;
            let edit = ui
                .add_field(
                    egui::TextEdit::singleline(&mut self.dir_text)
                        .desired_width((ui.available_width() - right).max(120.0)),
                )
                .named("Folder path");
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                go = Some(typed_path(&self.dir_text, home_dir().as_deref()));
            }
            let mut view = self.view;
            crate::menus::segmented_track(ui, |ui| {
                for (v, label) in [(View::Grid, "Grid"), (View::List, "List")] {
                    let r = ui
                        .add(crate::menus::segment(label, view == v, 52.0))
                        .on_hover_text(match v {
                            View::Grid => "Show folders and pictures as tiles",
                            View::List => "Show a list with sizes and a large preview",
                        });
                    if r.clicked() {
                        view = v;
                    }
                }
            });
            if view != self.view {
                self.set_view(view);
            }
            let mut hidden = self.show_hidden;
            let r = theme::label_as(theme::toggle_switch(ui, &mut hidden), "Show hidden files");
            let label = ui.add(
                egui::Label::new(egui::RichText::new("Hidden").color(t.text_dim))
                    .sense(egui::Sense::click())
                    .selectable(false),
            );
            if label.clicked() {
                hidden = !hidden;
            }
            if (r.changed() || label.clicked()) && hidden != self.show_hidden {
                self.show_hidden = hidden;
                go = Some(self.dir.clone());
            }
        });
        ui.add_space(theme::SPACE_MD);
        go
    }

    /// The places at the left: a caption, then one row per place (the folder in use is the
    /// chosen row). Returns a place to go to.
    fn places_column(&mut self, ui: &mut egui::Ui, height: f32) -> Option<PathBuf> {
        let t = theme::tokens();
        let mut go = None;
        ui.allocate_ui_with_layout(
            egui::vec2(PLACES_W, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(PLACES_W);
                egui::ScrollArea::vertical()
                    .id_salt("filebrowser-places")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(theme::SPACE_SM);
                        ui.horizontal(|ui| {
                            ui.add_space(theme::SPACE_MD);
                            ui.label(
                                egui::RichText::new("PLACES")
                                    .font(crate::uifont::medium(ui.ctx(), 10.5))
                                    .color(t.text_faint),
                            );
                        });
                        ui.add_space(theme::SPACE_XS);
                        for (label, path) in &self.places {
                            let chosen = &self.dir == path;
                            let (rect, r) = ui.allocate_exact_size(
                                egui::vec2(PLACES_W - theme::SPACE_SM, PLACE_ROW),
                                egui::Sense::click(),
                            );
                            let p = ui.painter();
                            if chosen {
                                p.rect(
                                    rect,
                                    f32::from(theme::RADIUS),
                                    t.selection,
                                    egui::Stroke::new(line_width(), t.pearl),
                                    egui::StrokeKind::Inside,
                                );
                                let mark = egui::Rect::from_min_size(
                                    egui::pos2(rect.left(), rect.center().y - 7.0),
                                    egui::vec2(3.0, 14.0),
                                );
                                p.rect_filled(mark, 1.5, t.accent);
                            } else if r.hovered() {
                                p.rect_filled(rect, f32::from(theme::RADIUS), t.hover);
                            }
                            let icon = egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 10.0, rect.center().y - 8.0),
                                egui::vec2(16.0, 16.0),
                            );
                            crate::aurora::folder(16.0).paint_at(ui, icon);
                            let font = if chosen {
                                crate::uifont::medium(ui.ctx(), theme::TEXT_LABEL)
                            } else {
                                egui::FontId::proportional(theme::TEXT_LABEL)
                            };
                            ui.painter().text(
                                egui::pos2(rect.left() + 34.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                label,
                                font,
                                if chosen { t.text } else { t.text_dim },
                            );
                            crate::focusring::set_shape(
                                ui.ctx(),
                                r.id,
                                rect,
                                f32::from(theme::RADIUS),
                            );
                            r.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    true,
                                    chosen,
                                    label,
                                )
                            });
                            if r.on_hover_text(path.display().to_string()).clicked() {
                                go = Some(path.clone());
                            }
                        }
                    });
            },
        );
        go
    }

    /// The tiles: rows of `TILE_W` x `TILE_H`, only the rows in view are drawn.
    fn grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, height: f32) -> Clicks {
        let width = ui.available_width();
        let pitch_x = TILE_W + TILE_GAP;
        let pitch_y = TILE_H + TILE_GAP;
        // Leave room for the scroll bar.
        let cols = (((width - 12.0 + TILE_GAP) / pitch_x).floor() as usize).max(1);
        self.columns = cols;
        let rows = self.entries.len().div_ceil(cols);
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("filebrowser-grid", &self.dir))
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(i) = self.scroll_to.take() {
            area = area.vertical_scroll_offset(self.offset_for(ui, i / cols, pitch_y, height));
        }
        let mut clicks = Clicks::default();
        let out = area.show_viewport(ui, |ui, viewport| {
            ui.set_width((width - 12.0).max(0.0));
            ui.set_height((rows as f32 * pitch_y - TILE_GAP).max(0.0));
            if self.entries.is_empty() {
                empty_note(ui);
                return;
            }
            let origin = ui.max_rect().min;
            let first = (viewport.min.y / pitch_y).floor().max(0.0) as usize;
            let last = ((viewport.max.y / pitch_y).ceil() as usize + 1).min(rows);
            let thumbs = self
                .thumbs
                .get_or_insert_with(|| crate::thumbs::Thumbs::new(ctx));
            let counts = self.counts.get_or_insert_with(|| ItemCounts::new(ctx));
            for row in first..last {
                for col in 0..cols {
                    let i = row * cols + col;
                    let Some(entry) = self.entries.get(i) else {
                        break;
                    };
                    let rect = egui::Rect::from_min_size(
                        origin + egui::vec2(col as f32 * pitch_x, row as f32 * pitch_y),
                        egui::vec2(TILE_W, TILE_H),
                    );
                    let selected = if entry.is_dir {
                        self.picked_dir.as_deref() == Some(entry.name.as_str())
                    } else {
                        self.picked_dir.is_none() && self.name == entry.name
                    };
                    let path = self.dir.join(&entry.name);
                    let sub = if entry.is_dir {
                        counts
                            .get(&path, self.show_hidden)
                            .map_or_else(|| "...".to_string(), count_text)
                    } else {
                        crate::exportsize::human_size(entry.size)
                    };
                    let r = tile(ui, ctx, thumbs, entry, &path, rect, selected, &sub);
                    if r.clicked() {
                        clicks.picked = Some(i);
                    }
                    if r.double_clicked() {
                        clicks.opened = Some(i);
                    }
                }
            }
        });
        self.remember_view(ui, out.state.offset.y, out.inner_rect.height());
        clicks
    }

    /// The rows of the list view and the preview of the chosen picture beside them.
    fn list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, height: f32) -> Clicks {
        let t = theme::tokens();
        let width = (ui.available_width() - PREVIEW - 2.0 * theme::SPACE_MD - 1.0).max(160.0);
        self.columns = 1;
        let mut clicks = Clicks::default();
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                let pitch = ROW_H + 2.0;
                let mut area = egui::ScrollArea::vertical()
                    .id_salt(("filebrowser-list", &self.dir))
                    .max_height(height)
                    .auto_shrink([false, false]);
                if let Some(i) = self.scroll_to.take() {
                    area = area.vertical_scroll_offset(self.offset_for(ui, i, pitch, height));
                }
                let out = area.show_viewport(ui, |ui, viewport| {
                    let w = (ui.available_width() - 12.0).max(0.0);
                    ui.set_width(w);
                    ui.set_height((self.entries.len() as f32 * pitch - 2.0).max(0.0));
                    if self.entries.is_empty() {
                        empty_note(ui);
                        return;
                    }
                    let origin = ui.max_rect().min;
                    let first = (viewport.min.y / pitch).floor().max(0.0) as usize;
                    let last =
                        ((viewport.max.y / pitch).ceil() as usize + 1).min(self.entries.len());
                    let thumbs = self
                        .thumbs
                        .get_or_insert_with(|| crate::thumbs::Thumbs::new(ctx));
                    let counts = self.counts.get_or_insert_with(|| ItemCounts::new(ctx));
                    for i in first..last {
                        let entry = &self.entries[i];
                        let rect = egui::Rect::from_min_size(
                            origin + egui::vec2(0.0, i as f32 * pitch),
                            egui::vec2(w, ROW_H),
                        );
                        let selected = if entry.is_dir {
                            self.picked_dir.as_deref() == Some(entry.name.as_str())
                        } else {
                            self.picked_dir.is_none() && self.name == entry.name
                        };
                        let path = self.dir.join(&entry.name);
                        let meta = if entry.is_dir {
                            counts
                                .get(&path, self.show_hidden)
                                .map_or_else(String::new, count_text)
                        } else {
                            crate::exportsize::human_size(entry.size)
                        };
                        let r = row(ui, ctx, thumbs, entry, &path, rect, selected, &meta);
                        if r.clicked() {
                            clicks.picked = Some(i);
                        }
                        if r.double_clicked() {
                            clicks.opened = Some(i);
                        }
                    }
                });
                self.remember_view(ui, out.state.offset.y, out.inner_rect.height());
            },
        );
        let (rule, _) = ui.allocate_exact_size(egui::vec2(1.0, height), egui::Sense::hover());
        ui.painter().rect_filled(rule, 0.0, t.hairline);
        ui.vertical(|ui| {
            ui.set_width(PREVIEW);
            self.preview(ui, ctx);
        });
        clicks
    }

    /// Where the scroll area must stand so that row `row` (of `pitch`) is in view, given where
    /// it stood in the last frame.
    fn offset_for(&self, ui: &egui::Ui, row: usize, pitch: f32, height: f32) -> f32 {
        let (now, seen) = ui
            .ctx()
            .data(|d| d.get_temp::<(f32, f32)>(egui::Id::new("filebrowser-view")))
            .unwrap_or((0.0, height));
        let top = row as f32 * pitch;
        if top < now {
            top
        } else if top + pitch > now + seen {
            top + pitch - seen
        } else {
            now
        }
    }

    fn remember_view(&self, ui: &egui::Ui, offset: f32, seen: f32) {
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new("filebrowser-view"), (offset, seen)));
    }

    /// The large preview of the list view.
    fn preview(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let t = theme::tokens();
        let picked = (!self.name.is_empty()).then(|| self.dir.join(&self.name));
        let shown = picked.as_ref().filter(|p| crate::thumbs::previewable(p));
        let Some(path) = shown else {
            ui.weak("Select a picture to see a preview");
            return;
        };
        let found = self
            .thumbs
            .get_or_insert_with(|| crate::thumbs::Thumbs::new(ctx))
            .get(ctx, path);
        match found {
            Some((tex, (w, h))) => {
                let (slot, _) = ui
                    .allocate_exact_size(egui::vec2(PREVIEW, PREVIEW * 0.8), egui::Sense::hover());
                ui.painter()
                    .rect_filled(slot, f32::from(theme::RADIUS_CARD), t.well);
                paint_fitted(ui, &tex, slot.shrink(8.0), 6.0);
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(name)
                            .font(crate::uifont::medium(ui.ctx(), theme::TEXT_LABEL))
                            .color(t.text),
                    )
                    .truncate(),
                );
                ui.label(egui::RichText::new(format!("{w} x {h} px")).color(t.text_dim));
                if let Ok(meta) = std::fs::metadata(path) {
                    let ext = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_uppercase())
                        .unwrap_or_default();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} \u{b7} {ext}",
                            crate::exportsize::human_size(meta.len())
                        ))
                        .color(t.text_dim),
                    );
                }
            }
            None => {
                let failed = self.thumbs.as_ref().is_some_and(|t| t.failed(path));
                ui.weak(if failed {
                    "No preview for this file"
                } else {
                    "Loading preview..."
                });
            }
        }
    }
}

/// The width of the pearl edge round a chosen row: 2 in high contrast, where lines are strong.
fn line_width() -> f32 {
    if theme::mode() == theme::Mode::HighContrast {
        2.0
    } else {
        1.0
    }
}

/// "Nothing to show here", at the top of an empty folder.
fn empty_note(ui: &egui::Ui) {
    let top = ui.max_rect().left_top();
    ui.painter().text(
        top + egui::vec2(theme::SPACE_MD, theme::SPACE_XL),
        egui::Align2::LEFT_TOP,
        "Nothing to show here",
        egui::FontId::proportional(theme::TEXT_BODY),
        theme::tokens().text_faint,
    );
}

/// The square button that goes to the parent folder: raised with a pearl edge and an up arrow.
fn up_button(ui: &mut egui::Ui) -> egui::Response {
    let t = theme::tokens();
    let (rect, r) = ui.allocate_exact_size(
        egui::vec2(theme::CONTROL, theme::CONTROL),
        egui::Sense::click(),
    );
    let hc = theme::mode() == theme::Mode::HighContrast;
    let p = ui.painter();
    p.rect(
        rect,
        f32::from(theme::RADIUS),
        if r.hovered() { t.hover } else { t.raised },
        egui::Stroke::new(if hc { 2.0 } else { 1.0 }, t.pearl),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let stroke = egui::Stroke::new(1.7, t.text);
    p.line_segment(
        [c + egui::vec2(0.0, 5.5), c + egui::vec2(0.0, -5.5)],
        stroke,
    );
    p.line_segment(
        [c + egui::vec2(-4.5, -1.0), c + egui::vec2(0.0, -5.5)],
        stroke,
    );
    p.line_segment(
        [c + egui::vec2(4.5, -1.0), c + egui::vec2(0.0, -5.5)],
        stroke,
    );
    crate::focusring::set_shape(ui.ctx(), r.id, rect, f32::from(theme::RADIUS));
    theme::named(r, "Parent folder").on_hover_text("Parent folder (Backspace)")
}

/// The name of an entry fitted into `width`: one line, cut with an ellipsis when too long.
fn fitted_name(
    ui: &egui::Ui,
    name: &str,
    font: egui::FontId,
    colour: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font, colour);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.ctx().fonts_mut(|f| f.layout_job(job))
}

/// The background of a tile or row: the hover fill, or the selection fill (with the gradient
/// ring on a tile, the accent mark on a row).
fn paint_back(
    ui: &egui::Ui,
    rect: egui::Rect,
    radius: f32,
    selected: bool,
    hovered: bool,
    ring: bool,
) {
    let t = theme::tokens();
    let p = ui.painter();
    if selected {
        if ring {
            p.rect_filled(rect.shrink(1.0), radius, t.selection);
            let (a, b) = crate::aurora::ring_colours(&t, theme::mode());
            crate::aurora::paint_gradient_ring(p, rect, radius + 1.0, RING, a, b);
        } else {
            p.rect(
                rect,
                radius,
                t.selection,
                egui::Stroke::new(line_width(), t.pearl),
                egui::StrokeKind::Inside,
            );
            let mark = egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.center().y - 7.0),
                egui::vec2(3.0, 14.0),
            );
            p.rect_filled(mark, 1.5, t.accent);
        }
    } else if hovered {
        p.rect_filled(rect, radius, t.hover);
    }
}

/// The picture of an entry inside `slot`: the folder, the thumbnail of a picture (a quiet
/// picture icon while it loads), or a file icon.
fn paint_entry_icon(
    ui: &egui::Ui,
    ctx: &egui::Context,
    thumbs: &mut crate::thumbs::Thumbs,
    entry: &Entry,
    path: &Path,
    slot: egui::Rect,
    folder: f32,
) {
    let t = theme::tokens();
    if entry.is_dir {
        let r = egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(folder));
        crate::aurora::folder(folder).paint_at(ui, r);
    } else if crate::thumbs::previewable(path) {
        if let Some((tex, _)) = thumbs.get(ctx, path) {
            paint_fitted(ui, &tex, slot, (slot.height() * 0.12).max(2.0));
        } else {
            let s = slot.height() * 0.66;
            Icon::Picture.image(s, t.text_disabled).paint_at(
                ui,
                egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(s)),
            );
        }
    } else {
        let s = slot.height() * 0.8;
        Icon::File.image(s, t.text_dim).paint_at(
            ui,
            egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(s)),
        );
    }
}

/// One tile of the grid. The whole tile takes the clicks; it is named for screen readers, and a
/// name too long for it is cut with an ellipsis and shown whole under the pointer.
#[allow(clippy::too_many_arguments)]
fn tile(
    ui: &egui::Ui,
    ctx: &egui::Context,
    thumbs: &mut crate::thumbs::Thumbs,
    entry: &Entry,
    path: &Path,
    rect: egui::Rect,
    selected: bool,
    sub: &str,
) -> egui::Response {
    let t = theme::tokens();
    let r = ui.interact(
        rect,
        ui.id().with(("fb-tile", &entry.name)),
        egui::Sense::click(),
    );
    paint_back(ui, rect, TILE_RADIUS, selected, r.hovered(), true);
    let slot = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 10.0 + TILE_ICON / 2.0),
        if entry.is_dir {
            egui::Vec2::splat(TILE_ICON)
        } else {
            TILE_THUMB
        },
    );
    paint_entry_icon(ui, ctx, thumbs, entry, path, slot, TILE_ICON);
    let font = if selected {
        crate::uifont::medium(ctx, TILE_NAME)
    } else {
        egui::FontId::proportional(TILE_NAME)
    };
    let galley = fitted_name(ui, &entry.name, font, t.text, TILE_W - 10.0);
    let elided = galley.elided;
    let name_at = egui::pos2(
        rect.center().x - galley.size().x / 2.0,
        rect.top() + 86.0 - galley.size().y / 2.0,
    );
    ui.painter().galley(name_at, galley, t.text);
    ui.painter().text(
        egui::pos2(rect.center().x, rect.top() + 103.0),
        egui::Align2::CENTER_CENTER,
        sub,
        egui::FontId::proportional(TILE_SUB),
        t.text_faint,
    );
    crate::focusring::set_shape(ctx, r.id, rect, TILE_RADIUS);
    entry_info(&r, entry, selected);
    if elided {
        r.on_hover_text(&entry.name)
    } else {
        r
    }
}

/// One row of the list view: icon, name and the size or item count at the right.
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &egui::Ui,
    ctx: &egui::Context,
    thumbs: &mut crate::thumbs::Thumbs,
    entry: &Entry,
    path: &Path,
    rect: egui::Rect,
    selected: bool,
    meta: &str,
) -> egui::Response {
    let t = theme::tokens();
    let r = ui.interact(
        rect,
        ui.id().with(("fb-row", &entry.name)),
        egui::Sense::click(),
    );
    paint_back(
        ui,
        rect,
        f32::from(theme::RADIUS),
        selected,
        r.hovered(),
        false,
    );
    let slot = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 12.0, rect.center().y - ROW_ICON / 2.0),
        egui::Vec2::splat(ROW_ICON),
    );
    let thumb_slot = if entry.is_dir {
        slot
    } else {
        egui::Rect::from_center_size(slot.center(), egui::vec2(ROW_ICON, ROW_ICON * 0.76))
    };
    paint_entry_icon(ui, ctx, thumbs, entry, path, thumb_slot, ROW_ICON);
    let meta_galley = ui.ctx().fonts_mut(|f| {
        f.layout_no_wrap(
            meta.to_string(),
            egui::FontId::proportional(theme::TEXT_SMALL),
            t.text_faint,
        )
    });
    let meta_w = meta_galley.size().x;
    ui.painter().galley(
        egui::pos2(
            rect.right() - 10.0 - meta_w,
            rect.center().y - meta_galley.size().y / 2.0,
        ),
        meta_galley,
        t.text_faint,
    );
    let font = if selected {
        crate::uifont::medium(ctx, theme::TEXT_LABEL)
    } else {
        egui::FontId::proportional(theme::TEXT_LABEL)
    };
    let left = slot.right() + 12.0;
    let galley = fitted_name(
        ui,
        &entry.name,
        font,
        t.text,
        (rect.right() - 24.0 - meta_w - left).max(20.0),
    );
    let elided = galley.elided;
    ui.painter().galley(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley,
        t.text,
    );
    crate::focusring::set_shape(ctx, r.id, rect, f32::from(theme::RADIUS));
    entry_info(&r, entry, selected);
    if elided {
        r.on_hover_text(&entry.name)
    } else {
        r
    }
}

/// What a screen reader says about a tile or row: "Folder Holiday 2026" or the file's name,
/// and whether it is chosen.
fn entry_info(r: &egui::Response, entry: &Entry, selected: bool) {
    let label = if entry.is_dir {
        format!("Folder {}", entry.name)
    } else {
        entry.name.clone()
    };
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &label)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nvp-browser-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create");
        dir
    }

    #[test]
    fn listing_sorts_folders_first_filters_extensions_and_hides_dotfiles() {
        let dir = scratch("list");
        for f in ["b.png", "A.JPG", "notes.txt", "c.nvp", ".hidden.png"] {
            std::fs::write(dir.join(f), b"x").expect("write");
        }
        std::fs::create_dir(dir.join("zeta")).expect("mkdir");
        std::fs::create_dir(dir.join("Alpha")).expect("mkdir");
        std::fs::create_dir(dir.join(".cache")).expect("mkdir");

        let names = |e: Vec<Entry>| e.into_iter().map(|e| e.name).collect::<Vec<_>>();
        let shown = names(list_dir(&dir, &["png", "jpg"], false).expect("list"));
        assert_eq!(shown, ["Alpha", "zeta", "A.JPG", "b.png"]);

        let with_hidden = names(list_dir(&dir, &["png", "jpg"], true).expect("list"));
        assert_eq!(
            with_hidden,
            [".cache", "Alpha", "zeta", ".hidden.png", "A.JPG", "b.png"]
        );

        let all = names(list_dir(&dir, &[], false).expect("list"));
        assert!(all.contains(&"notes.txt".to_string()));
        assert!(list_dir(&dir.join("missing"), &[], false).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resolving_typed_names() {
        let dir = Path::new("/home/me/pics");
        assert_eq!(resolve(dir, "a.png", None), Some(dir.join("a.png")));
        assert_eq!(resolve(dir, "  a.png  ", None), Some(dir.join("a.png")));
        assert_eq!(
            resolve(dir, "/tmp/x.nvp", Some("nvp")),
            Some(PathBuf::from("/tmp/x.nvp"))
        );
        assert_eq!(
            resolve(dir, "draft", Some("nvp")),
            Some(dir.join("draft.nvp"))
        );
        assert_eq!(
            resolve(dir, "draft.v2", Some("nvp")),
            Some(dir.join("draft.v2"))
        );
        assert_eq!(resolve(dir, "draft", None), Some(dir.join("draft")));
        assert_eq!(resolve(dir, "", None), None);
        assert_eq!(resolve(dir, "sub/", None), None);
    }

    #[test]
    fn open_mode_requires_an_existing_file() {
        let dir = scratch("open");
        std::fs::write(dir.join("a.png"), b"x").expect("write");
        let mut b = FileBrowser::new(
            Mode::Open,
            "Open",
            &["png"],
            None,
            dir.clone(),
            "a.png".into(),
        );
        assert_eq!(b.try_choose(), Some(b.dir().join("a.png")));
        b.name = "missing.png".into();
        assert_eq!(b.try_choose(), None);
        assert!(b.error.as_deref().unwrap_or("").contains("not a file"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_mode_asks_before_replacing_and_adds_the_extension() {
        let dir = scratch("save");
        std::fs::write(dir.join("old.nvp"), b"x").expect("write");
        let mut b = FileBrowser::new(
            Mode::Save,
            "Save",
            &["nvp"],
            Some("nvp"),
            dir.clone(),
            "fresh".into(),
        );
        assert_eq!(
            b.try_choose(),
            Some(b.dir().join("fresh.nvp")),
            "new file: no question"
        );

        b.name = "old.nvp".into();
        assert_eq!(b.try_choose(), None, "first press only asks");
        assert!(b.confirm_overwrite);
        assert_eq!(
            b.try_choose(),
            Some(b.dir().join("old.nvp")),
            "second press replaces"
        );

        // Changing the name resets the question.
        b.confirm_overwrite = true;
        b.go_to(dir.clone());
        assert!(!b.confirm_overwrite);

        // Typing a folder name enters it instead of saving.
        std::fs::create_dir(dir.join("sub")).expect("mkdir");
        b.name = "sub".into();
        assert_eq!(b.try_choose(), None);
        assert!(b.dir().ends_with("sub"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unreadable_folders_keep_the_dialog_where_it_was() {
        let dir = scratch("nav");
        let mut b = FileBrowser::new(Mode::Open, "Open", &[], None, dir.clone(), String::new());
        let before = b.dir().to_path_buf();
        b.go_to(dir.join("does-not-exist"));
        assert_eq!(b.dir(), before);
        assert!(b.error.is_some());
        b.up();
        assert_eq!(Some(b.dir()), before.parent());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_folder_mode_lists_only_folders_and_returns_the_current_or_picked_one() {
        let dir = std::env::temp_dir().join(format!("nvp-fb-folder-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("fonts")).expect("mkdir");
        std::fs::create_dir_all(dir.join("brushes")).expect("mkdir");
        std::fs::write(dir.join("a.txt"), b"x").expect("write");
        let mut b = FileBrowser::new(
            Mode::Folder,
            "Folder",
            &[],
            None,
            dir.clone(),
            String::new(),
        );
        assert!(
            b.entries.iter().all(|e| e.is_dir),
            "no files: {:?}",
            b.entries
        );
        assert_eq!(b.entries.len(), 2);
        assert_eq!(
            b.try_choose(),
            Some(b.dir().to_path_buf()),
            "the current folder"
        );
        b.picked_dir = Some("fonts".into());
        assert_eq!(b.try_choose(), Some(b.dir().join("fonts")), "a picked one");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_path_field_writes_home_as_a_tilde_and_reads_it_back() {
        let home = Path::new("/srv/people/someone");
        assert_eq!(
            shown_path(Path::new("/srv/people/someone/Pictures"), Some(home)),
            "~/Pictures"
        );
        assert_eq!(shown_path(home, Some(home)), "~");
        assert_eq!(
            shown_path(Path::new("/srv/people/someone2/x"), Some(home)),
            "/srv/people/someone2/x"
        );
        assert_eq!(shown_path(Path::new("/srv"), Some(home)), "/srv");
        assert_eq!(shown_path(Path::new("/srv"), Some(Path::new("/"))), "/srv");
        assert_eq!(shown_path(Path::new("/srv"), None), "/srv");
        assert_eq!(typed_path("~/Pictures", Some(home)), home.join("Pictures"));
        assert_eq!(typed_path(" ~ ", Some(home)), home);
        assert_eq!(typed_path("/srv", Some(home)), PathBuf::from("/srv"));
        assert_eq!(typed_path("~/x", None), PathBuf::from("~/x"));
        // What is shown leads back to the same folder.
        let dir = home.join("a b/c");
        assert_eq!(typed_path(&shown_path(&dir, Some(home)), Some(home)), dir);
    }

    #[test]
    fn folder_tiles_count_their_entries() {
        let dir = scratch("count");
        assert_eq!(count_entries(&dir, false), Some(0));
        for f in ["a", "b", ".c"] {
            std::fs::write(dir.join(f), b"x").expect("write");
        }
        assert_eq!(count_entries(&dir, false), Some(2));
        assert_eq!(count_entries(&dir, true), Some(3));
        assert_eq!(count_entries(&dir.join("missing"), false), None);
        assert_eq!(count_text(Some(0)), "Empty");
        assert_eq!(count_text(Some(1)), "1 item");
        assert_eq!(count_text(Some(14)), "14 items");
        assert_eq!(count_text(Some(MAX_COUNT)), "10000+ items");
        assert_eq!(count_text(None), "No access");
        let listed = list_dir(&dir, &[], false).expect("list");
        assert!(listed.iter().all(|e| e.size == 1), "{listed:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    type Node = (
        egui::accesskit::Role,
        String,
        Option<egui::accesskit::Rect>,
        bool,
    );

    /// One frame of the dialog on a `size` screen with AccessKit on: the outcome and the
    /// AccessKit nodes (role, label, bounds, selected).
    struct Frame {
        outcome: Outcome,
        nodes: Vec<Node>,
    }

    fn frame(
        ctx: &egui::Context,
        b: &mut FileBrowser,
        size: (f32, f32),
        events: Vec<egui::Event>,
    ) -> Frame {
        frame_after(ctx, b, size, events, 1.0)
    }

    /// `frame` `seconds` after the one before (frames are a second apart unless asked, so
    /// clicks of different steps never count as one double or triple click).
    fn frame_after(
        ctx: &egui::Context,
        b: &mut FileBrowser,
        size: (f32, f32),
        events: Vec<egui::Event>,
        seconds: f64,
    ) -> Frame {
        let raw = egui::RawInput {
            time: Some(ctx.input(|i| i.time) + seconds),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size.0, size.1),
            )),
            events,
            ..Default::default()
        };
        let mut outcome = Outcome::Open;
        let mut out = ctx.run_ui(raw, |ui| outcome = b.show(ui.ctx()));
        out.textures_delta.clear();
        let nodes = out
            .platform_output
            .accesskit_update
            .map(|u| {
                u.nodes
                    .iter()
                    .map(|(_, n)| {
                        (
                            n.role(),
                            n.label().unwrap_or_default().to_string(),
                            n.bounds(),
                            n.toggled() == Some(egui::accesskit::Toggled::True),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        Frame { outcome, nodes }
    }

    fn key(k: Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    /// A press and release at `p` (one click; two in two frames make a double click).
    fn click_at(p: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(p), button(true), button(false)]
    }

    fn centre_of(f: &Frame, label: &str) -> egui::Pos2 {
        let r = f
            .nodes
            .iter()
            .find(|n| n.1 == label)
            .and_then(|n| n.2)
            .unwrap_or_else(|| panic!("{label} is on screen"));
        egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
    }

    /// A folder of many pictures: only the tiles on screen are made, each is named, the window
    /// and its buttons stay inside a 1024 x 700 screen, and a long name keeps its whole name for
    /// the screen reader.
    #[test]
    fn thousands_of_entries_draw_only_the_visible_tiles_in_a_low_window() {
        let dir = scratch("many");
        std::fs::create_dir(dir.join("Holiday 2026")).expect("mkdir");
        let long = "a picture with a name far too long for one tile of the grid.png";
        std::fs::write(dir.join(long), b"x").expect("write");
        for i in 0..5000 {
            std::fs::write(dir.join(format!("shot-{i:05}.png")), b"").expect("write");
        }
        let started = std::time::Instant::now();
        let mut b = FileBrowser::new(
            Mode::Open,
            "Open",
            &["png"],
            None,
            dir.clone(),
            String::new(),
        );
        b.set_view(View::Grid);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let size = (1024.0, 700.0);
        let mut f = frame(&ctx, &mut b, size, vec![]);
        for _ in 0..2 {
            f = frame(&ctx, &mut b, size, vec![]);
        }
        let tiles = f
            .nodes
            .iter()
            .filter(|n| n.1.starts_with("shot-") || n.1.starts_with("Folder ") || n.1 == long)
            .count();
        assert!((6..200).contains(&tiles), "only the tiles in view: {tiles}");
        assert!(f.nodes.iter().any(|n| n.1 == "Folder Holiday 2026"));
        assert!(f.nodes.iter().any(|n| n.1 == long), "the whole long name");
        for label in ["Open", "Cancel", "Parent folder", "Folder path", "Name"] {
            let node = f
                .nodes
                .iter()
                .find(|n| n.1 == label)
                .unwrap_or_else(|| panic!("{label} is there"));
            let r = node.2.expect("bounds");
            assert!(
                r.x0 >= 0.0 && r.x1 <= 1024.0 && r.y0 >= 0.0 && r.y1 <= 700.0,
                "{label} at {r:?}"
            );
        }
        // Every control of the dialog has a name.
        for (role, label, _, _) in &f.nodes {
            if matches!(
                role,
                egui::accesskit::Role::Button
                    | egui::accesskit::Role::CheckBox
                    | egui::accesskit::Role::TextInput
            ) {
                assert!(!label.trim().is_empty(), "an unnamed {role:?}");
            }
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "{:?}",
            started.elapsed()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Clicks pick, a double click on a folder opens it, a double click on a file chooses it,
    /// and the keyboard moves the choice through the grid.
    #[test]
    fn clicks_and_keys_pick_open_and_choose() {
        let dir = scratch("keys");
        std::fs::create_dir(dir.join("inner")).expect("mkdir");
        for f in ["a.png", "b.png", "c.png"] {
            std::fs::write(dir.join(f), b"").expect("write");
        }
        let mut b = FileBrowser::new(
            Mode::Open,
            "Open",
            &["png"],
            None,
            dir.clone(),
            String::new(),
        );
        b.set_view(View::Grid);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let size = (1024.0, 700.0);
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        // One click on a file puts its name in the box and marks the tile.
        frame(&ctx, &mut b, size, click_at(centre_of(&f, "b.png")));
        let f = frame(&ctx, &mut b, size, vec![]);
        assert_eq!(b.name, "b.png");
        assert!(
            f.nodes.iter().any(|n| n.1 == "b.png" && n.3),
            "b.png is chosen"
        );
        // Right moves to the next file, Left back, Home to the folder.
        frame(&ctx, &mut b, size, key(Key::ArrowRight));
        assert_eq!(b.name, "c.png");
        frame(&ctx, &mut b, size, key(Key::ArrowLeft));
        assert_eq!(b.name, "b.png");
        frame(&ctx, &mut b, size, key(Key::Home));
        assert_eq!(b.picked_dir.as_deref(), Some("inner"));
        // Enter goes into the chosen folder, Backspace comes back.
        frame(&ctx, &mut b, size, key(Key::Enter));
        assert!(b.dir().ends_with("inner"), "{:?}", b.dir());
        frame(&ctx, &mut b, size, key(Key::Backspace));
        assert_eq!(b.dir(), dir.canonicalize().expect("canonical"));
        // A double click on a folder opens it; on a file it chooses the file.
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        let p = centre_of(&f, "Folder inner");
        frame(&ctx, &mut b, size, click_at(p));
        frame_after(&ctx, &mut b, size, click_at(p), 0.1);
        assert!(b.dir().ends_with("inner"), "{:?}", b.dir());
        b.up();
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        let p = centre_of(&f, "a.png");
        frame(&ctx, &mut b, size, click_at(p));
        let chosen = frame_after(&ctx, &mut b, size, click_at(p), 0.1).outcome;
        assert_eq!(chosen, Outcome::Chosen(b.dir().join("a.png")));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The list view keeps working as before: rows named, a click picks, only the rows in view
    /// are made, the keyboard scrolls the chosen row into view; switching keeps the choice.
    #[test]
    fn the_list_view_shows_rows_and_keeps_the_choice() {
        let dir = scratch("listview");
        for i in 0..400 {
            std::fs::write(dir.join(format!("f{i:03}.png")), b"").expect("write");
        }
        let mut b = FileBrowser::new(
            Mode::Save,
            "Save",
            &["png"],
            Some("png"),
            dir.clone(),
            "f001.png".into(),
        );
        b.set_view(View::List);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let size = (1280.0, 720.0);
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        let rows = f
            .nodes
            .iter()
            .filter(|n| n.1.starts_with('f') && n.1.ends_with(".png"))
            .count();
        assert!((3..60).contains(&rows), "only rows in view: {rows}");
        assert!(f.nodes.iter().any(|n| n.1 == "f001.png" && n.3));
        frame(&ctx, &mut b, size, key(Key::ArrowDown));
        assert_eq!(b.name, "f002.png");
        frame(&ctx, &mut b, size, key(Key::End));
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        assert_eq!(b.name, "f399.png");
        assert!(
            f.nodes.iter().any(|n| n.1 == "f399.png"),
            "scrolled to the end"
        );
        b.set_view(View::Grid);
        assert_eq!(b.name, "f399.png");
        std::fs::remove_dir_all(&dir).ok();
    }
    /// Saving: a name picked by clicking a file in one folder does not follow to the parent
    /// folder (Backspace), where that file is not; a name the person typed stays, so it can be
    /// saved in another folder; the name the dialog started with stays too.
    #[test]
    fn a_picked_file_name_is_cleared_when_the_folder_changes_but_a_typed_one_stays() {
        let dir = scratch("savename");
        let inner = dir.join("inner");
        std::fs::create_dir(&inner).expect("mkdir");
        std::fs::write(inner.join("old.png"), b"").expect("write");
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let size = (1280.0, 720.0);
        let mut b = FileBrowser::new(
            Mode::Save,
            "Save",
            &["png"],
            Some("png"),
            inner.clone(),
            "Untitled.png".into(),
        );
        b.set_view(View::Grid);
        frame(&ctx, &mut b, size, vec![]);
        // The starting name stays when the folder changes.
        frame(&ctx, &mut b, size, key(Key::Backspace));
        assert_eq!(b.dir(), dir.canonicalize().expect("canonical"));
        assert_eq!(b.name, "Untitled.png", "the starting name is kept");
        b.go_to(inner.clone());
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        // A click on a file puts its name in the box; Backspace goes up and clears it.
        frame(&ctx, &mut b, size, click_at(centre_of(&f, "old.png")));
        assert_eq!(b.name, "old.png");
        frame(&ctx, &mut b, size, key(Key::Backspace));
        assert_eq!(b.dir(), dir.canonicalize().expect("canonical"));
        assert_eq!(b.name, "", "the picked name of the other folder is gone");
        // A typed name (typed over a picked one) stays when the folder changes.
        b.go_to(inner.clone());
        frame(&ctx, &mut b, size, vec![]);
        let f = frame(&ctx, &mut b, size, vec![]);
        frame(&ctx, &mut b, size, click_at(centre_of(&f, "old.png")));
        assert_eq!(b.name, "old.png");
        let f = frame(&ctx, &mut b, size, vec![]);
        frame(&ctx, &mut b, size, click_at(centre_of(&f, "Name")));
        let mut typing = key(Key::End);
        typing.push(egui::Event::Text("x".into()));
        frame(&ctx, &mut b, size, typing);
        assert_eq!(b.name, "old.pngx");
        // The parent folder button does the same as Backspace.
        b.up();
        assert_eq!(b.name, "old.pngx", "a typed name stays");
        std::fs::remove_dir_all(&dir).ok();
    }
}
