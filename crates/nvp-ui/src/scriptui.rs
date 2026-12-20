//! Scripts in the program: the Scripts window (an editor, Run, Stop and the output), the folder
//! of saved scripts (`~/.config/norsevecpixel/scripts/`) and running a script a slice per frame
//! so the window keeps drawing. The language itself is in `crate::script`; every command a
//! script calls goes through the registry with the groups the person allowed for scripts.
//!
//! A run is ONE undo step ("Script: <name>"). A run that fails or is stopped is taken back
//! completely unless the person switched "Undo everything when it fails" off.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::api::Group;
use crate::app::Ui;
use crate::script::{self, Limits, Outcome, Run, Script};

/// How long a script runs in one frame of the window.
const SLICE: Duration = Duration::from_millis(12);
/// Lines kept in the output.
const MAX_LOG: usize = 2000;
/// The most saved scripts listed.
const MAX_SAVED: usize = 500;
/// The groups scripts start with in the window: looking, changing the document, the view.
pub const DEFAULT_GROUPS: u32 = Group::Read.bit() | Group::Edit.bit() | Group::View.bit();

/// A script running in the window.
pub struct Running {
    pub run: Run,
    label: String,
    rollback: bool,
}

pub struct State {
    pub open: bool,
    /// The text in the editor.
    pub text: String,
    /// The name it is saved under.
    pub name: String,
    pub log: Vec<String>,
    pub running: Option<Running>,
    /// The command groups scripts run from the window may use.
    pub groups: u32,
    /// Undo everything a run did when it fails or is stopped.
    pub rollback: bool,
    /// Another folder (tests); without one, tests use no folder at all.
    pub dir_override: Option<PathBuf>,
    /// The saved scripts, read when the window opens or a script is saved.
    saved: Vec<String>,
    saved_read: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            text: EXAMPLE.to_string(),
            name: "Example".into(),
            log: Vec::new(),
            running: None,
            groups: DEFAULT_GROUPS,
            rollback: true,
            dir_override: None,
            saved: Vec::new(),
            saved_read: false,
        }
    }
}

/// The script the editor starts with.
pub const EXAMPLE: &str = r##"[
  {"name": "doc_describe", "as": "doc"},
  {"for": "i", "from": 0, "to": 4, "do": [
    {"name": "shape_add", "args": {
      "kind": "star", "name": "Star ${i + 1}",
      "rect": ["=40 + i * 90", 40, 70, 70],
      "fill": "=hex(255, 60 + i * 40, 40)"}}
  ]},
  {"print": "Made 5 stars on ${doc.width} x ${doc.height}"}
]
"##;

impl State {
    /// True while a script runs (agents' calls wait meanwhile).
    pub fn holds_tx(&self) -> bool {
        self.running.is_some()
    }

    fn say(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
        if self.log.len() > MAX_LOG {
            let cut = self.log.len() - MAX_LOG;
            self.log.drain(..cut);
        }
    }

    /// The folder of saved scripts.
    pub fn dir(&self) -> Option<PathBuf> {
        if let Some(d) = &self.dir_override {
            return Some(d.clone());
        }
        if cfg!(test) {
            return None;
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("norsevecpixel").join("scripts"))
    }

    /// The names of the saved scripts (file names without `.json`), sorted.
    pub fn saved(&mut self) -> &[String] {
        if !self.saved_read {
            self.saved_read = true;
            self.saved = self.dir().map(|d| list(&d)).unwrap_or_default();
        }
        &self.saved
    }

    pub(crate) fn forget_saved(&mut self) {
        self.saved_read = false;
    }
}

/// A file name for a script name: letters, digits, `-` and `_` (others become `-`), at most
/// 60, never empty, never a path.
pub fn slug(name: &str) -> Option<String> {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(60)
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// The saved scripts in `dir`: regular files `<slug>.json` (links are skipped), sorted.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".json")?;
            (slug(stem).as_deref() == Some(stem)).then(|| stem.to_string())
        })
        .collect();
    out.sort();
    out.truncate(MAX_SAVED);
    out
}

/// Reads a saved script's text.
pub fn load(dir: &Path, name: &str) -> Result<String, String> {
    let slug = slug(name).ok_or("a script needs a name")?;
    let path = dir.join(format!("{slug}.json"));
    let meta =
        std::fs::symlink_metadata(&path).map_err(|_| format!("there is no script {name}"))?;
    if !meta.is_file() {
        return Err(format!("{slug}.json is not a plain file"));
    }
    if meta.len() > script::MAX_SCRIPT_BYTES as u64 {
        return Err(format!("{slug}.json is too big for a script"));
    }
    std::fs::read_to_string(&path).map_err(|e| e.to_string())
}

/// Saves a script (its text is checked first). Gives the file name.
pub fn save(dir: &Path, name: &str, text: &str) -> Result<String, String> {
    let slug = slug(name).ok_or("a script needs a name")?;
    Script::parse(text)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{slug}.json"));
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(format!("{slug}.json is not a plain file"));
    }
    nvp_core::atomicfile::write_bytes(&path, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(format!("{slug}.json"))
}

/// Runs a script's calls through the registry with a fixed set of groups, keeping the output.
pub(crate) struct UiHost<'a> {
    pub ui: &'a mut Ui,
    pub groups: u32,
    pub printed: Vec<String>,
    /// Errors of calls (also those caught with "try"), for the output.
    pub failures: Vec<String>,
}

impl script::Host for UiHost<'_> {
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        match self.ui.api_dispatch_as(name, args, self.groups, "script") {
            Ok(out) => Ok(out.value),
            Err(e) => {
                if self.failures.len() < 200 {
                    self.failures.push(format!("{name}: {}", e.0));
                }
                Err(e.0)
            }
        }
    }

    fn print(&mut self, line: &str) {
        if self.printed.len() < MAX_LOG {
            self.printed.push(line.to_string());
        }
    }
}

impl Ui {
    /// Reads, checks and starts the script in `text`. It runs a slice per frame from
    /// `script_tick`; tests call `script_finish`.
    pub fn script_start(&mut self, text: &str) -> Result<(), String> {
        if self.scripts.running.is_some() {
            return Err("a script is already running".into());
        }
        if self.api.tx.is_some() {
            return Err("an agent's transaction is open; try again when it has finished".into());
        }
        let parsed = Script::parse(text)?;
        parsed.check_commands(|c| crate::api::find(c).is_some())?;
        self.settle();
        let name = if parsed.name.is_empty() {
            self.scripts.name.clone()
        } else {
            parsed.name.clone()
        };
        let label = format!(
            "Script: {}",
            if name.is_empty() { "untitled" } else { &name }
        );
        self.api_begin_tx(&label).map_err(|e| e.0)?;
        let limits = Limits {
            time: Duration::from_secs(600),
            ..Limits::default()
        };
        self.scripts.log.clear();
        self.scripts.say(format!("Running {label}"));
        self.scripts.running = Some(Running {
            run: Run::new(&parsed, limits),
            label,
            rollback: self.scripts.rollback,
        });
        Ok(())
    }

    /// Runs the script for one slice. True while it still runs.
    pub fn script_tick(&mut self) -> bool {
        self.script_slice(Some(SLICE))
    }

    /// Runs the script to its end (tests, and the Run button for tiny scripts).
    pub fn script_finish(&mut self) {
        while self.script_slice(None) {}
    }

    /// Asks the running script to stop at its next step.
    pub fn script_stop(&mut self) {
        if let Some(r) = &self.scripts.running {
            r.run
                .stopper()
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn script_slice(&mut self, slice: Option<Duration>) -> bool {
        let Some(mut running) = self.scripts.running.take() else {
            return false;
        };
        let groups = self.scripts.groups;
        let mut host = UiHost {
            ui: &mut *self,
            groups,
            printed: Vec::new(),
            failures: Vec::new(),
        };
        let outcome = running.run.resume(&mut host, slice).cloned();
        let (printed, failures) = (host.printed, host.failures);
        for line in printed {
            self.scripts.say(line);
        }
        for f in failures {
            self.scripts.say(format!("Failed: {f}"));
        }
        let Some(outcome) = outcome else {
            self.scripts.running = Some(running);
            return true;
        };
        let calls = running.run.calls;
        match &outcome {
            Outcome::Done => {
                self.script_commit(&running.label);
                self.scripts.say(format!(
                    "Done: {calls} command(s), {} step(s)",
                    running.run.steps()
                ));
                self.message = Some(format!("{} done", running.label));
            }
            Outcome::Failed(_) | Outcome::Stopped if running.rollback => {
                self.api_abort_tx("the script did not finish");
                self.scripts.say(match &outcome {
                    Outcome::Failed(w) => format!("Stopped: {w}. Everything it did was undone."),
                    _ => "Stopped. Everything it did was undone.".to_string(),
                });
                self.message = Some(format!("{} did not finish", running.label));
            }
            Outcome::Failed(why) => {
                self.script_commit(&running.label);
                self.scripts
                    .say(format!("Stopped: {why}. What it did so far was kept."));
                self.message = Some(format!("{} did not finish", running.label));
            }
            Outcome::Stopped => {
                self.script_commit(&running.label);
                self.scripts
                    .say("Stopped. What it did so far was kept.".to_string());
            }
        }
        self.forget_document_caches();
        false
    }

    /// Ends the script's transaction as ONE undo step named after the script.
    fn script_commit(&mut self, label: &str) {
        if let Some(tx) = self.api.tx.take()
            && !tx.cmds.is_empty()
        {
            self.history
                .record(Box::new(nvp_core::Batch::applied(label, tx.cmds)));
        }
    }
}

/// The Scripts window and, while a script runs, the window that holds the program until it
/// ends.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if app.scripts.running.is_some() {
        if app.script_tick() {
            ctx.request_repaint();
        }
        running_window(ctx, app);
    }
    if !app.scripts.open {
        return;
    }
    let mut open = true;
    let mut run = false;
    let mut save_now = false;
    let mut load_name: Option<String> = None;
    let dir = app.scripts.dir();
    crate::dialogshell::floating(ctx, "Scripts", "Scripts")
        .default_width(560.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Scripts", None, true) {
                open = false;
            }
            ui.weak("A script is JSON: commands of the program (the same as Help > Agent commands) with variables, loops and conditions. It can only do what these commands do, with the permissions below.");
            ui.horizontal(|ui| {
                ui.label("Name");
                crate::theme::label_as(
                    ui.add(egui::TextEdit::singleline(&mut app.scripts.name).desired_width(200.0)),
                    "Script name",
                );
                let saved = app.scripts.saved().to_vec();
                let combo = egui::ComboBox::from_id_salt("script_open")
                    .selected_text("Open saved...")
                    .show_ui(ui, |ui| {
                        if saved.is_empty() {
                            ui.weak("No saved scripts");
                        }
                        for s in saved {
                            if ui.selectable_label(false, &s).clicked() {
                                load_name = Some(s);
                            }
                        }
                    });
                crate::theme::label_as(combo.response, "Open a saved script");
                save_now = ui
                    .add_enabled(dir.is_some(), egui::Button::new("Save"))
                    .on_hover_text("Saves the script in the scripts folder")
                    .clicked();
            });
            egui::ScrollArea::vertical()
                .id_salt("script_text")
                .max_height(300.0)
                .show(ui, |ui| {
                    crate::theme::label_as(
                        ui.add(
                            egui::TextEdit::multiline(&mut app.scripts.text)
                                .code_editor()
                                .desired_rows(14)
                                .desired_width(f32::INFINITY),
                        ),
                        "Script text",
                    );
                });
            ui.horizontal_wrapped(|ui| {
                ui.label("Allowed:");
                for g in [Group::Edit, Group::View, Group::Files, Group::Ai] {
                    let mut on = app.scripts.groups & g.bit() != 0;
                    if ui
                        .checkbox(&mut on, g.label())
                        .on_hover_text("Commands of this group may be used by scripts run here")
                        .changed()
                    {
                        if on {
                            app.scripts.groups |= g.bit();
                        } else {
                            app.scripts.groups &= !g.bit();
                        }
                    }
                }
            });
            ui.checkbox(
                &mut app.scripts.rollback,
                "Undo everything when it fails or is stopped",
            );
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("script_log")
                .max_height(140.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if app.scripts.log.is_empty() {
                        ui.weak("The output of a run shows here.");
                    }
                    for line in &app.scripts.log {
                        ui.label(egui::RichText::new(line).monospace());
                    }
                });
            crate::dialogshell::footer(
                ui,
                |ui| {
                    ui.weak(match &dir {
                        Some(d) => format!("Saved in {}", d.display()),
                        None => "No folder for saved scripts".into(),
                    })
                },
                |ui| {
                    run = ui.add(crate::dialogshell::primary_button("Run")).clicked();
                    if ui.add(crate::dialogshell::secondary_button("Check")).clicked() {
                        let text = app.scripts.text.clone();
                        let r = Script::parse(&text).and_then(|s| {
                            s.check_commands(|c| crate::api::find(c).is_some())?;
                            Ok(s.statements)
                        });
                        app.scripts.say(match r {
                            Ok(n) => format!("The script is fine ({n} statements)"),
                            Err(e) => format!("Not run: {e}"),
                        });
                    }
                },
            );
        });
    if let (Some(name), Some(d)) = (load_name, &dir) {
        match load(d, &name) {
            Ok(text) => {
                app.scripts.text = text;
                app.scripts.name = name;
            }
            Err(e) => app.scripts.say(e),
        }
    }
    if save_now && let Some(d) = &dir {
        let (name, text) = (app.scripts.name.clone(), app.scripts.text.clone());
        let r = save(d, &name, &text);
        app.scripts.forget_saved();
        app.scripts.say(match r {
            Ok(f) => format!("Saved {f}"),
            Err(e) => format!("Not saved: {e}"),
        });
    }
    if run {
        let text = app.scripts.text.clone();
        if let Err(e) = app.script_start(&text) {
            app.scripts.say(format!("Not run: {e}"));
        } else if app.script_tick() {
            ctx.request_repaint();
        }
    }
    if crate::dialogshell::escape_pressed(ctx) && app.scripts.running.is_none() {
        open = false;
    }
    app.scripts.open = open;
}

/// While a script runs: a modal window with its progress and Stop, so nothing else changes
/// the document meanwhile.
pub fn running_window(ctx: &egui::Context, app: &mut Ui) {
    let Some(r) = &app.scripts.running else {
        return;
    };
    let (label, calls, steps) = (r.label.clone(), r.run.calls, r.run.steps());
    let mut stop = false;
    crate::dialogshell::modal(ctx, "script_running").show(ctx, |ui| {
        ui.set_width(360.0);
        crate::dialogshell::title_row(ui, &label, Some("Running"), false);
        ui.label(format!("{calls} command(s), {steps} step(s) so far"));
        ui.add(egui::Spinner::new());
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                stop = ui
                    .add(crate::dialogshell::secondary_button("Stop"))
                    .clicked();
            },
        );
    });
    if stop {
        app.script_stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ui() -> Ui {
        let mut ui = Ui::demo();
        ui.scripts.groups = DEFAULT_GROUPS;
        ui
    }

    #[test]
    fn a_script_run_from_the_window_is_one_undo_step() {
        let mut ui = ui();
        let before = ui.doc.walk().len();
        let steps = ui.history.len();
        ui.script_start(EXAMPLE).unwrap();
        ui.script_finish();
        assert!(ui.scripts.running.is_none());
        assert_eq!(ui.doc.walk().len(), before + 5, "{:?}", ui.scripts.log);
        assert_eq!(ui.history.len(), steps + 1, "one step");
        assert!(ui.history.labels().last().unwrap().starts_with("Script:"));
        assert!(
            ui.scripts.log.iter().any(|l| l.starts_with("Made 5 stars")),
            "{:?}",
            ui.scripts.log
        );
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before);
    }

    #[test]
    fn a_failing_or_stopped_script_is_taken_back_whole() {
        let mut ui = ui();
        let before = ui.doc.walk().len();
        let steps = ui.history.len();
        let text = json!([
            {"name": "layer_add_pixel", "args": {"name": "A"}},
            {"name": "layer_add_pixel", "args": {"name": "B"}},
            {"fail": "on purpose"}
        ])
        .to_string();
        ui.script_start(&text).unwrap();
        ui.script_finish();
        assert_eq!(ui.doc.walk().len(), before, "undone");
        assert_eq!(ui.history.len(), steps);
        assert!(ui.api.tx.is_none());
        assert!(ui.scripts.log.iter().any(|l| l.contains("on purpose")));
        // Kept when the person asked so.
        ui.scripts.rollback = false;
        ui.script_start(&text).unwrap();
        ui.script_finish();
        assert_eq!(ui.doc.walk().len(), before + 2);
        assert_eq!(ui.history.len(), steps + 1);
        ui.undo();
        // Stop: an endless loop is stopped between two steps and taken back.
        ui.scripts.rollback = true;
        let endless = json!([
            {"name": "layer_add_pixel", "args": {"name": "C"}},
            {"while": "true", "do": [{"let": {"x": 1}}]}
        ])
        .to_string();
        ui.script_start(&endless).unwrap();
        assert!(ui.script_tick(), "still running after a slice");
        assert!(ui.scripts.holds_tx());
        ui.script_stop();
        assert!(!ui.script_tick());
        assert_eq!(ui.doc.walk().len(), before);
        assert!(ui.scripts.log.iter().any(|l| l.contains("Stopped")));
    }

    #[test]
    fn scripts_only_use_the_groups_they_were_allowed() {
        let mut ui = ui();
        ui.scripts.groups = Group::Read.bit();
        let text = json!([{"name": "layer_add_pixel"}]).to_string();
        ui.script_start(&text).unwrap();
        ui.script_finish();
        assert!(
            ui.scripts.log.iter().any(|l| l.contains("was not allowed")),
            "{:?}",
            ui.scripts.log
        );
        // Unknown commands and refused ones are found before anything runs or at once.
        assert!(ui.script_start(r#"[{"name": "no_such_command"}]"#).is_err());
        ui.scripts.groups = DEFAULT_GROUPS;
        ui.script_start(r#"[{"name": "tx_begin"}]"#).unwrap();
        ui.script_finish();
        assert!(
            ui.scripts.log.iter().any(|l| l.contains("cannot be used")),
            "{:?}",
            ui.scripts.log
        );
    }

    #[test]
    fn saved_scripts_are_plain_files_in_their_folder() {
        let dir = std::env::temp_dir().join(format!("nvp-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(save(&dir, "My stars!", EXAMPLE).unwrap(), "my-stars.json");
        assert!(
            save(&dir, "../x", EXAMPLE).is_ok_and(|f| f == "x.json"),
            "no paths"
        );
        assert!(save(&dir, "  ", EXAMPLE).is_err());
        assert!(save(&dir, "bad", "not json").is_err(), "checked first");
        assert_eq!(list(&dir), vec!["my-stars".to_string(), "x".to_string()]);
        assert_eq!(load(&dir, "my-stars").unwrap(), EXAMPLE);
        assert!(load(&dir, "missing").is_err());
        std::fs::write(dir.join("Not A Slug.json"), "[]").unwrap();
        assert_eq!(list(&dir).len(), 2, "odd names are not listed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
