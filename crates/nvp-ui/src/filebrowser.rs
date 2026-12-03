//! A file chooser drawn inside the program. It needs no extra libraries or desktop portals, so
//! it behaves the same in an AppImage on every system.

use crate::theme::FieldExt as _;
use std::path::{Path, PathBuf};

use egui::Key;

use crate::icons::Icon;

/// Height of a row in the file list, and the side of its preview square.
const ROW_HEIGHT: f32 = 64.0;
const THUMB: f32 = 56.0;
/// Width of the big preview next to the list.
const PREVIEW: f32 = 260.0;

/// Draws a preview inside `slot`, keeping its proportions.
fn paint_fitted(ui: &egui::Ui, tex: &egui::TextureHandle, slot: egui::Rect) {
    let [w, h] = tex.size();
    let scale = (slot.width() / w as f32).min(slot.height() / h as f32);
    let rect = egui::Rect::from_center_size(slot.center(), egui::vec2(w as f32, h as f32) * scale);
    ui.painter().image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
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
}

/// What the user did with the dialog this frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Open,
    Chosen(PathBuf),
    Cancelled,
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
        entries.push(Entry { name, is_dir });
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

/// Shortcuts shown on the left: only folders that exist.
pub fn places() -> Vec<(String, PathBuf)> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut out = Vec::new();
    if let Some(home) = &home {
        out.push(("Home".to_string(), home.clone()));
        for name in ["Desktop", "Documents", "Pictures", "Downloads"] {
            let p = home.join(name);
            if p.is_dir() {
                out.push((name.to_string(), p));
            }
        }
    }
    out.push(("Computer".to_string(), PathBuf::from("/")));
    out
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
    /// The folder picked with one click in the list (two clicks open it).
    picked_dir: Option<String>,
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
            picked_dir: None,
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
                self.dir_text = self.dir.display().to_string();
                self.entries = entries;
                self.picked_dir = None;
                self.error = None;
                self.confirm_overwrite = false;
            }
            Err(e) => self.error = Some(format!("Cannot open {}: {e}", dir.display())),
        }
    }

    fn up(&mut self) {
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            self.go_to(parent);
        }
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
        let mut open_file: Option<String> = None;

        let title = self.title;
        crate::dialogshell::window(ctx, title, title)
            .resizable(true)
            .default_size([
                960.0_f32.min(ctx.content_rect().width() - 24.0),
                420.0_f32.min(ctx.content_rect().height() - 24.0),
            ])
            .max_width(ctx.content_rect().width() - 12.0)
            .constrain(true)
            .show(ctx, |ui| {
                if crate::dialogshell::title_row(ui, title, None, true) {
                    outcome = Outcome::Cancelled;
                }
                ui.horizontal(|ui| {
                    if ui.button("Up").on_hover_text("Parent folder").clicked() {
                        self.up();
                    }
                    let edit = ui.add_field(
                        egui::TextEdit::singleline(&mut self.dir_text)
                            .desired_width(ui.available_width() - 90.0),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        navigate = Some(PathBuf::from(self.dir_text.trim()));
                    }
                    if ui.checkbox(&mut self.show_hidden, "Hidden").changed() {
                        navigate = Some(self.dir.clone());
                    }
                });
                ui.separator();
                // A fixed-height row: separators in a free-height row would stretch the window.
                ui.allocate_ui(egui::vec2(ui.available_width(), 330.0), |ui| {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(110.0);
                            for (label, path) in &self.places {
                                if ui.selectable_label(&self.dir == path, label).clicked() {
                                    navigate = Some(path.clone());
                                }
                            }
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            // Leave room for the preview column, or the window would grow
                            // by its width on every frame.
                            ui.set_width((ui.available_width() - PREVIEW - 24.0).max(150.0));
                            egui::ScrollArea::vertical()
                                .max_height(320.0)
                                .auto_shrink([false, false])
                                .show_rows(ui, ROW_HEIGHT, self.entries.len(), |ui, rows| {
                                    let thumbs = self
                                        .thumbs
                                        .get_or_insert_with(|| crate::thumbs::Thumbs::new(ctx));
                                    for entry in &self.entries[rows] {
                                        let label = entry.name.clone();
                                        let selected = if entry.is_dir {
                                            self.picked_dir.as_deref() == Some(entry.name.as_str())
                                        } else {
                                            self.name == entry.name
                                        };
                                        let path = self.dir.join(&entry.name);
                                        let r = ui
                                            .horizontal(|ui| {
                                                // Only rows on screen ask for a preview.
                                                let (slot, _) = ui.allocate_exact_size(
                                                    egui::vec2(THUMB, THUMB),
                                                    egui::Sense::hover(),
                                                );
                                                if entry.is_dir {
                                                    Icon::Folder
                                                        .image(
                                                            28.0,
                                                            egui::Color32::from_rgb(
                                                                0xE6, 0xB8, 0x4E,
                                                            ),
                                                        )
                                                        .paint_at(ui, slot.shrink(4.0));
                                                } else if crate::thumbs::previewable(&path) {
                                                    if let Some((tex, _)) = thumbs.get(ctx, &path) {
                                                        paint_fitted(ui, &tex, slot);
                                                    } else {
                                                        Icon::Picture
                                                            .image(
                                                                26.0,
                                                                crate::theme::tokens()
                                                                    .text_disabled,
                                                            )
                                                            .paint_at(ui, slot.shrink(5.0));
                                                    }
                                                } else {
                                                    Icon::File
                                                        .image(
                                                            36.0,
                                                            crate::theme::tokens().text_dim,
                                                        )
                                                        .paint_at(ui, slot.shrink(10.0));
                                                }
                                                // The name sits at the left, vertically centred.
                                                let (rect, response) = ui.allocate_exact_size(
                                                    egui::vec2(ui.available_width(), THUMB),
                                                    egui::Sense::click(),
                                                );
                                                let background = if selected {
                                                    Some(ui.visuals().selection.bg_fill)
                                                } else if response.hovered() {
                                                    Some(ui.visuals().widgets.hovered.bg_fill)
                                                } else {
                                                    None
                                                };
                                                if let Some(c) = background {
                                                    ui.painter().rect_filled(rect, 4.0, c);
                                                }
                                                ui.painter().text(
                                                    egui::pos2(rect.left() + 10.0, rect.center().y),
                                                    egui::Align2::LEFT_CENTER,
                                                    &label,
                                                    egui::FontId::proportional(15.0),
                                                    background.map_or(
                                                        crate::theme::tokens().text,
                                                        crate::theme::text_on,
                                                    ),
                                                );
                                                response
                                            })
                                            .inner;
                                        if entry.is_dir {
                                            // One click picks a folder, two go into it.
                                            if r.clicked() {
                                                self.picked_dir = Some(entry.name.clone());
                                            }
                                            if r.double_clicked() {
                                                navigate = Some(self.dir.join(&entry.name));
                                            }
                                        } else {
                                            if r.clicked() {
                                                self.name = entry.name.clone();
                                                self.confirm_overwrite = false;
                                            }
                                            if r.double_clicked() {
                                                open_file = Some(entry.name.clone());
                                            }
                                        }
                                    }
                                    if self.entries.is_empty() {
                                        ui.weak("Nothing to show here");
                                    }
                                });
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.set_width(PREVIEW);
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
                                    let (slot, _) = ui.allocate_exact_size(
                                        egui::vec2(PREVIEW, PREVIEW),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        slot,
                                        2.0,
                                        crate::theme::tokens().well,
                                    );
                                    paint_fitted(ui, &tex, slot);
                                    ui.weak(format!("{w} x {h} px"));
                                }
                                None => {
                                    let failed =
                                        self.thumbs.as_ref().is_some_and(|t| t.failed(path));
                                    ui.weak(if failed {
                                        "No preview for this file"
                                    } else {
                                        "Loading preview..."
                                    });
                                }
                            }
                        });
                    });
                });
                if self.confirm_overwrite {
                    ui.colored_label(
                        crate::theme::tokens().warning,
                        "A file with this name exists. Press Replace to overwrite it.",
                    );
                }
                if let Some(e) = &self.error {
                    ui.colored_label(crate::theme::tokens().danger, e);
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
                        ui.label(if folder_mode { "Folder" } else { "Name" });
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
                        };
                        if edit.changed() {
                            self.confirm_overwrite = false;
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
        if let Some(dir) = navigate {
            self.go_to(dir);
        }
        if let Some(name) = open_file {
            self.name = name;
            choose = true;
        }
        if choose
            && outcome == Outcome::Open
            && let Some(path) = self.try_choose()
        {
            outcome = Outcome::Chosen(path);
        }
        outcome
    }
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
}
