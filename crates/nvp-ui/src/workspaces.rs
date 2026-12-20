//! Workspaces: named arrangements of the program. A workspace holds the panel layout (the dock,
//! in the same CBOR form as `layout.cbor`, written as base64 text), the side of the tool column
//! and of the panels, and the tools each persona shows.
//!
//! Each is a small text file `~/.config/norsevecpixel/workspaces/<slug>.txt`. The slug is made
//! from the name (letters and digits, other runs become one `-`), so a name can never be a path.

use crate::theme::FieldExt as _;
use std::path::{Path, PathBuf};

use crate::app::Ui;
use crate::persona::{Persona, Tool};
use crate::theme::Named;

/// Longest name, in characters.
pub const MAX_NAME: usize = 40;
/// Most workspaces kept.
pub const MAX_WORKSPACES: usize = 50;
/// Largest workspace file read.
const MAX_FILE: u64 = 512 * 1024;

/// A saved arrangement.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub name: String,
    /// The dock as CBOR; `None` keeps the panels as they are.
    pub dock: Option<Vec<u8>>,
    pub tools_right: bool,
    pub panels_left: bool,
    pub toolbars: [Option<Vec<Tool>>; Persona::COUNT],
}

/// The file name stem for `name`: lower case letters and digits, runs of anything else become one
/// `-`, at most `MAX_NAME` characters. Empty when the name has no letter or digit.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars() {
        if c.is_alphanumeric() && c.is_ascii() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            dash = true;
        }
        if out.len() >= MAX_NAME {
            break;
        }
    }
    out
}

/// The name as kept: trimmed, no control characters, cut to `MAX_NAME`. `None` if nothing usable.
pub fn clean_name(name: &str) -> Option<String> {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME)
        .collect();
    (!slug(&n).is_empty()).then_some(n)
}

impl Workspace {
    pub fn to_text(&self) -> String {
        let mut s = String::from("# Norse Vecpixel workspace\n");
        s.push_str(&format!("name={}\n", self.name));
        s.push_str(&format!(
            "tools_right={}\npanels_left={}\n",
            u8::from(self.tools_right),
            u8::from(self.panels_left)
        ));
        for p in Persona::ALL {
            if let Some(list) = &self.toolbars[p.index()] {
                let names: Vec<String> = list.iter().map(|t| t.id()).collect();
                s.push_str(&format!(
                    "tools_{}={}\n",
                    p.label().to_lowercase(),
                    names.join(",")
                ));
            }
        }
        if let Some(d) = &self.dock {
            s.push_str(&format!("dock={}\n", nvp_core::base64::encode(d)));
        }
        s
    }

    /// Reads a file; `None` when it has no usable name. Unknown lines are ignored and a dock
    /// that is not a layout is dropped (the rest of the workspace still works).
    pub fn parse(text: &str) -> Option<Self> {
        let mut ws = Workspace {
            name: String::new(),
            dock: None,
            tools_right: false,
            panels_left: false,
            toolbars: Default::default(),
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "name" => ws.name = clean_name(v)?,
                "tools_right" => ws.tools_right = v == "1",
                "panels_left" => ws.panels_left = v == "1",
                "dock" => {
                    ws.dock = nvp_core::base64::decode(v)
                        .filter(|b| crate::layout::from_bytes(b).is_some());
                }
                k if k.starts_with("tools_") => {
                    let persona = Persona::ALL
                        .into_iter()
                        .find(|p| format!("tools_{}", p.label().to_lowercase()) == k);
                    if let Some(p) = persona {
                        let mut list: Vec<Tool> = Vec::new();
                        for t in v.split(',').filter_map(|n| Tool::from_id(n.trim())) {
                            if !list.contains(&t) {
                                list.push(t);
                            }
                        }
                        if !list.is_empty() {
                            ws.toolbars[p.index()] = Some(list);
                        }
                    }
                }
                _ => {}
            }
        }
        (!ws.name.is_empty()).then_some(ws)
    }
}

/// `~/.config/norsevecpixel/workspaces` next to the layout file.
pub fn default_dir() -> Option<PathBuf> {
    crate::layout::default_file().map(|f| f.with_file_name("workspaces"))
}

/// Every workspace in `dir`, by name.
pub fn list(dir: &Path) -> Vec<Workspace> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Workspace> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .filter(|e| {
            e.metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE)
        })
        .filter_map(|e| {
            let ws = Workspace::parse(&std::fs::read_to_string(e.path()).ok()?)?;
            // The file must be called what its name says, else it is not ours.
            (e.path().file_stem()?.to_str()? == slug(&ws.name)).then_some(ws)
        })
        .collect();
    out.sort_by_key(|w| w.name.to_lowercase());
    out.truncate(MAX_WORKSPACES);
    out
}

/// The workspace called `name` (compared by slug).
pub fn load(dir: &Path, name: &str) -> Option<Workspace> {
    let s = slug(name);
    if s.is_empty() {
        return None;
    }
    list(dir).into_iter().find(|w| slug(&w.name) == s)
}

/// Writes (or replaces) a workspace. Returns its slug.
pub fn save(dir: &Path, ws: &Workspace) -> Result<String, String> {
    let s = slug(&ws.name);
    if s.is_empty() {
        return Err("the name needs a letter or a digit".into());
    }
    let existing = list(dir);
    if existing.len() >= MAX_WORKSPACES && !existing.iter().any(|w| slug(&w.name) == s) {
        return Err(format!(
            "at most {MAX_WORKSPACES} workspaces; delete one first"
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make the folder: {e}"))?;
    let path = dir.join(format!("{s}.txt"));
    let tmp = dir.join(format!("{s}.txt.tmp"));
    std::fs::write(&tmp, ws.to_text()).map_err(|e| format!("cannot write: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot write: {e}"))?;
    Ok(s)
}

/// Deletes the workspace called `name`; false if there was none.
pub fn delete(dir: &Path, name: &str) -> bool {
    let s = slug(name);
    if s.is_empty() || load(dir, name).is_none() {
        return false;
    }
    std::fs::remove_file(dir.join(format!("{s}.txt"))).is_ok()
}

/// The state of the workspace windows and the places they work with.
#[derive(Default)]
pub struct WorkspaceState {
    /// The folder; `None` in tests and when there is no config folder.
    pub dir: Option<PathBuf>,
    /// The manager window is open.
    pub open: bool,
    /// Asked to open the manager with the name box focused.
    pub save_open: bool,
    /// The text of the name box.
    pub name: String,
    /// The workspace being renamed and the new name typed so far.
    pub renaming: Option<(String, String)>,
    /// The last workspace applied (shown in the menu with a mark).
    pub current: Option<String>,
    focus_name: bool,
}

impl Ui {
    fn workspace_dir(&self) -> Result<PathBuf, String> {
        self.workspaces
            .dir
            .clone()
            .ok_or_else(|| "there is no folder for workspaces".to_string())
    }

    /// The saved workspaces, by name.
    pub fn workspace_list(&self) -> Vec<Workspace> {
        self.workspaces.dir.as_deref().map(list).unwrap_or_default()
    }

    /// The arrangement as it is now.
    pub fn current_workspace(&self, name: &str) -> Workspace {
        Workspace {
            name: name.to_string(),
            dock: self.dock_bytes.clone(),
            tools_right: self.settings.tools_right,
            panels_left: self.settings.panels_left,
            toolbars: self.settings.toolbars.clone(),
        }
    }

    /// Saves the current arrangement under `name`; returns the name as kept.
    pub fn workspace_save(&mut self, name: &str) -> Result<String, String> {
        let name = clean_name(name).ok_or("the name needs a letter or a digit")?;
        let dir = self.workspace_dir()?;
        save(&dir, &self.current_workspace(&name))?;
        self.workspaces.current = Some(name.clone());
        Ok(name)
    }

    /// Switches to the workspace called `name`. The panels change on the next frame.
    pub fn workspace_load(&mut self, name: &str) -> Result<String, String> {
        let dir = self.workspace_dir()?;
        let ws = load(&dir, name).ok_or_else(|| format!("no workspace called {name}"))?;
        let mut s = self.settings.clone();
        s.tools_right = ws.tools_right;
        s.panels_left = ws.panels_left;
        s.toolbars = ws.toolbars.clone();
        self.set_preferences(s);
        if let Some(d) = ws.dock {
            self.dock_restore = Some(d);
        }
        // The tool must still be one the persona shows.
        if !self.persona_offers(self.persona, self.tool)
            && let Some(first) = self.persona_tools(self.persona).first().copied()
        {
            self.tool = first;
        }
        self.workspaces.current = Some(ws.name.clone());
        Ok(ws.name)
    }

    pub fn workspace_delete(&mut self, name: &str) -> Result<(), String> {
        let dir = self.workspace_dir()?;
        if !delete(&dir, name) {
            return Err(format!("no workspace called {name}"));
        }
        if self
            .workspaces
            .current
            .as_deref()
            .is_some_and(|c| slug(c) == slug(name))
        {
            self.workspaces.current = None;
        }
        Ok(())
    }

    pub fn workspace_rename(&mut self, from: &str, to: &str) -> Result<String, String> {
        let dir = self.workspace_dir()?;
        let to = clean_name(to).ok_or("the new name needs a letter or a digit")?;
        let mut ws = load(&dir, from).ok_or_else(|| format!("no workspace called {from}"))?;
        if slug(from) != slug(&to) && load(&dir, &to).is_some() {
            return Err(format!("a workspace called {to} exists"));
        }
        let old = ws.name.clone();
        ws.name = to.clone();
        save(&dir, &ws)?;
        if slug(&old) != slug(&to) {
            delete(&dir, &old);
        }
        if self.workspaces.current.as_deref() == Some(old.as_str()) {
            self.workspaces.current = Some(to.clone());
        }
        Ok(to)
    }

    /// The standard arrangement: default panels, tool column and panels on their usual sides,
    /// standard tools for every persona.
    pub fn workspace_reset(&mut self) {
        let mut s = self.settings.clone();
        s.tools_right = false;
        s.panels_left = false;
        s.toolbars = Default::default();
        self.set_preferences(s);
        self.panel_request = Some(crate::layout::PanelRequest::Reset);
        self.workspaces.current = None;
        if !self.persona_offers(self.persona, self.tool)
            && let Some(first) = self.persona_tools(self.persona).first().copied()
        {
            self.tool = first;
        }
    }
}

/// The Workspaces window: save the current layout, switch, rename, delete.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if app.workspaces.save_open {
        app.workspaces.save_open = false;
        app.workspaces.open = true;
        app.workspaces.focus_name = true;
    }
    if !app.workspaces.open {
        return;
    }
    let mut open = true;
    let mut action: Option<Act> = None;
    crate::dialogshell::floating(ctx, "Workspaces", "Workspaces")
        .default_width(380.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Workspaces", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                ui.label("Name");
                let r = ui
                    .add_field(
                        egui::TextEdit::singleline(&mut app.workspaces.name)
                            .desired_width(180.0)
                            .char_limit(MAX_NAME),
                    )
                    .named("Workspace name");
                if app.workspaces.focus_name {
                    r.request_focus();
                    app.workspaces.focus_name = false;
                }
                let ok = clean_name(&app.workspaces.name).is_some();
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let clicked = ui
                    .add_enabled(ok, egui::Button::new("Save Current Layout"))
                    .clicked();
                if clicked || (enter && ok) {
                    action = Some(Act::Save(app.workspaces.name.clone()));
                }
            });
            ui.separator();
            let all = app.workspace_list();
            if all.is_empty() {
                ui.weak("No saved workspaces yet");
            }
            for ws in &all {
                let renaming = app
                    .workspaces
                    .renaming
                    .as_ref()
                    .filter(|(from, _)| slug(from) == slug(&ws.name))
                    .map(|(_, to)| to.clone());
                ui.horizontal(|ui| {
                    if let Some(mut to) = renaming {
                        let r = ui
                            .add_field(egui::TextEdit::singleline(&mut to).desired_width(160.0))
                            .named("New workspace name");
                        app.workspaces.renaming = Some((ws.name.clone(), to.clone()));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("OK").clicked() || enter {
                            action = Some(Act::Rename(ws.name.clone(), to));
                        }
                        if ui.button("Cancel").clicked() {
                            app.workspaces.renaming = None;
                        }
                    } else {
                        let current = app
                            .workspaces
                            .current
                            .as_deref()
                            .is_some_and(|c| slug(c) == slug(&ws.name));
                        if ui.selectable_label(current, &ws.name).clicked() {
                            action = Some(Act::Load(ws.name.clone()));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Delete").clicked() {
                                action = Some(Act::Delete(ws.name.clone()));
                            }
                            if ui.button("Rename").clicked() {
                                app.workspaces.renaming = Some((ws.name.clone(), ws.name.clone()));
                            }
                        });
                    }
                });
            }
            ui.separator();
            if ui.button("Reset to Default").clicked() {
                action = Some(Act::Reset);
            }
            ui.weak("A workspace remembers the panels, the sides of the tool column and panels, and the tools of each persona.");
        });
    if !open {
        app.workspaces.open = false;
    }
    let result = match action {
        Some(Act::Save(n)) => app
            .workspace_save(&n)
            .map(|n| format!("Saved workspace {n}")),
        Some(Act::Load(n)) => app.workspace_load(&n).map(|n| format!("Workspace {n}")),
        Some(Act::Delete(n)) => app
            .workspace_delete(&n)
            .map(|()| format!("Deleted workspace {n}")),
        Some(Act::Rename(from, to)) => {
            app.workspaces.renaming = None;
            app.workspace_rename(&from, &to)
                .map(|n| format!("Renamed to {n}"))
        }
        Some(Act::Reset) => {
            app.workspace_reset();
            Ok("Standard arrangement restored".to_string())
        }
        None => return,
    };
    app.message = Some(match result {
        Ok(m) | Err(m) => m,
    });
}

enum Act {
    Save(String),
    Load(String),
    Delete(String),
    Rename(String, String),
    Reset,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvp-ws-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn app(name: &str) -> (Ui, PathBuf) {
        let dir = temp(name);
        let mut ui = Ui::demo();
        ui.workspaces.dir = Some(dir.clone());
        ui.dock_bytes = crate::layout::serialize(&crate::layout::default_dock());
        (ui, dir)
    }

    /// A workspace saved while Export was a persona still loads: its Export tool line is
    /// skipped, the other personas keep their tools.
    #[test]
    fn a_workspace_with_the_old_export_persona_loads() {
        let ws = Workspace::parse(
            "name=Old\ntools_export=Move,Slice,Hand\ntools_pixel=Brush,Slice\npersona=Export\n",
        )
        .expect("loads");
        assert_eq!(ws.name, "Old");
        assert_eq!(
            ws.toolbars[Persona::Pixel.index()],
            Some(vec![Tool::Brush, Tool::Slice])
        );
        assert_eq!(ws.toolbars[Persona::Vector.index()], None);
        assert!(!ws.to_text().contains("export"), "{}", ws.to_text());
    }

    #[test]
    fn names_become_safe_slugs() {
        assert_eq!(slug("My Layout 2"), "my-layout-2");
        assert_eq!(slug("  ../../etc/passwd "), "etc-passwd");
        assert_eq!(slug("a/b\\c"), "a-b-c");
        assert_eq!(slug("???"), "");
        assert_eq!(slug("Æøå"), "");
        assert!(slug(&"x".repeat(200)).len() <= MAX_NAME);
        assert_eq!(clean_name("  Hello\u{7}  "), Some("Hello".into()));
        assert_eq!(clean_name("..."), None);
        assert!(clean_name(&"y".repeat(200)).unwrap().chars().count() <= MAX_NAME);
        // A path-like name stays inside the folder.
        let dir = temp("slug");
        let ws = Workspace {
            name: "../../evil".into(),
            dock: None,
            tools_right: false,
            panels_left: false,
            toolbars: Default::default(),
        };
        let s = save(&dir, &ws).unwrap();
        assert_eq!(s, "evil");
        assert!(dir.join("evil.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_workspace_round_trips_through_its_file() {
        let (mut ui, dir) = app("round");
        let mut s = ui.settings.clone();
        s.tools_right = true;
        s.panels_left = true;
        s.toolbars[Persona::Pixel.index()] = Some(vec![Tool::Brush, Tool::Eraser]);
        ui.set_preferences(s);
        assert_eq!(ui.workspace_save("Painting").unwrap(), "Painting");
        let found = ui.workspace_list();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Painting");
        assert!(found[0].tools_right && found[0].panels_left);
        assert_eq!(
            found[0].toolbars[Persona::Pixel.index()],
            Some(vec![Tool::Brush, Tool::Eraser])
        );
        assert_eq!(found[0].dock, ui.dock_bytes);
        let text = std::fs::read_to_string(dir.join("painting.txt")).unwrap();
        assert_eq!(Workspace::parse(&text).as_ref(), Some(&found[0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_applies_sides_tools_and_panels_and_reset_undoes_it() {
        let (mut ui, dir) = app("switch");
        let mut s = ui.settings.clone();
        s.tools_right = true;
        s.toolbars[Persona::Vector.index()] = Some(vec![Tool::Pen, Tool::Shape]);
        ui.set_preferences(s);
        ui.workspace_save("Vector work").unwrap();
        ui.workspace_reset();
        assert!(!ui.settings.tools_right);
        assert!(ui.settings.toolbars.iter().all(Option::is_none));
        assert_eq!(ui.panel_request, Some(crate::layout::PanelRequest::Reset));
        ui.panel_request = None;
        // Load it again by a differently written name.
        ui.workspace_load("vector-WORK").unwrap();
        assert!(ui.settings.tools_right);
        assert_eq!(
            ui.settings.toolbars[Persona::Vector.index()],
            Some(vec![Tool::Pen, Tool::Shape])
        );
        assert!(
            ui.dock_restore.is_some(),
            "the panels are put back next frame"
        );
        assert!(ui.workspace_load("nothing").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_and_delete_keep_the_folder_tidy() {
        let (mut ui, dir) = app("rename");
        ui.workspace_save("One").unwrap();
        ui.workspace_save("Two").unwrap();
        assert_eq!(ui.workspace_rename("one", "Uno").unwrap(), "Uno");
        let names: Vec<String> = ui.workspace_list().into_iter().map(|w| w.name).collect();
        assert_eq!(names, vec!["Two", "Uno"]);
        assert!(!dir.join("one.txt").exists());
        assert!(ui.workspace_rename("Uno", "two").is_err(), "name taken");
        assert!(ui.workspace_rename("Uno", "!!!").is_err());
        ui.workspace_delete("Uno").unwrap();
        assert!(ui.workspace_delete("Uno").is_err());
        assert_eq!(ui.workspace_list().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_and_foreign_files_are_ignored() {
        let (mut ui, dir) = app("damaged");
        ui.workspace_save("Good").unwrap();
        std::fs::write(dir.join("bad.txt"), b"\xff\xfe nonsense").unwrap();
        std::fs::write(dir.join("empty.txt"), b"").unwrap();
        // A file whose name does not match its slug is not ours.
        std::fs::write(dir.join("other.txt"), "name=Different\n").unwrap();
        // A broken dock is dropped but the rest of the workspace is kept.
        std::fs::write(
            dir.join("half.txt"),
            "name=Half\ndock=AAAA\ntools_right=1\n",
        )
        .unwrap();
        let names: Vec<String> = ui.workspace_list().into_iter().map(|w| w.name).collect();
        assert_eq!(names, vec!["Good", "Half"]);
        let half = load(&dir, "half").unwrap();
        assert!(half.dock.is_none() && half.tools_right);
        assert!(ui.workspace_save("   ").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_folder_nothing_is_written() {
        let mut ui = Ui::demo();
        assert!(ui.workspaces.dir.is_none());
        assert!(ui.workspace_save("X").is_err());
        assert!(ui.workspace_list().is_empty());
    }

    #[test]
    fn the_window_saves_switches_and_names_its_controls() {
        let (mut ui, dir) = app("window");
        ui.workspace_save("Alpha").unwrap();
        ui.workspaces.save_open = true;
        ui.workspaces.name = "Beta".into();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut missing = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    ..Default::default()
                },
                |u| window(&u.ctx().clone(), &mut ui),
            );
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                missing.clear();
                for (_, node) in &update.nodes {
                    if matches!(
                        node.role(),
                        egui::accesskit::Role::Button
                            | egui::accesskit::Role::TextInput
                            | egui::accesskit::Role::CheckBox
                    ) && node.label().is_none_or(|l| l.trim().is_empty())
                        && node.value().is_none_or(|v| v.is_empty())
                    {
                        missing.push(format!("{:?}", node.role()));
                    }
                }
            }
        }
        assert!(ui.workspaces.open);
        assert!(missing.is_empty(), "unnamed: {missing:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
