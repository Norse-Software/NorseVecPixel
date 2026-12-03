//! The interface: workspaces (saved panel layouts), the help pages and keyboard shortcut sets.
//! Workspaces live in the program's own configuration folder and are addressed by name only,
//! never by path. Shortcut files follow the allowed-folder rules of `files.rs`.

use serde_json::json;

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const NAME: Param = Param::req(
    "name",
    Ty::Str,
    "Name of the workspace, as workspace_list shows it (case and punctuation do not matter).",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "workspace_list",
        group: Group::Read,
        summary: "List the saved workspaces (panel layouts) and the one in use.",
        help: "A workspace stores the panel arrangement, the side of the tool column and of the \
               panels and the tools of each persona. Names are what the person typed.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: workspace_list,
    },
    Spec {
        name: "workspace_save",
        group: Group::Settings,
        summary: "Save the current panel layout as a workspace.",
        help: "A workspace with the same name (ignoring case and punctuation) is replaced. The \
               name needs a letter or digit and is cut to 40 characters. At most 50 workspaces.",
        params: &[NAME],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: workspace_save,
    },
    Spec {
        name: "workspace_load",
        group: Group::Settings,
        summary: "Switch to a saved workspace.",
        help: "Changes the panels, the sides of the tool column and panels and the tools of \
               each persona. The panels move on the next frame.",
        params: &[NAME],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: workspace_load,
    },
    Spec {
        name: "workspace_delete",
        group: Group::Settings,
        summary: "Delete a saved workspace.",
        help: "Only the saved layout is removed; the arrangement on screen stays.",
        params: &[NAME],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: workspace_delete,
    },
    Spec {
        name: "workspace_reset",
        group: Group::Settings,
        summary: "Return to the standard panel layout, tool sides and tool lists.",
        help: "The same as Window > Workspaces > Reset to Default. Saved workspaces are kept.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: workspace_reset,
    },
    Spec {
        name: "help_search",
        group: Group::Read,
        summary: "Search the built-in help pages, or read one page.",
        help: "With `query`, returns the topics that contain every word (topic id, title and a \
               snippet), titles first. With `topic`, returns the text of that page (markdown). \
               Without either, lists all topics.",
        params: &[
            Param::opt("query", Ty::Str, "Words to look for."),
            Param::opt(
                "topic",
                Ty::Str,
                "A topic id from a previous search or listing.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: help_search,
    },
    Spec {
        name: "shortcuts_export",
        group: Group::Files,
        summary: "Write the keyboard shortcut set to a text file.",
        help: "Only the keys that differ from the standard are written. The path must lie \
               inside an allowed folder (file_folders).",
        params: &[
            Param::req(
                "path",
                Ty::Str,
                "Absolute path of the file to write, inside an allowed folder.",
            ),
            Param::opt(
                "overwrite",
                Ty::Bool,
                "Replace the file if it exists. Default false.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: shortcuts_export,
    },
    Spec {
        name: "shortcuts_import",
        group: Group::Settings,
        summary: "Replace all keyboard shortcuts with the set in a text file.",
        help: "The file is the kind shortcuts_export or the Keyboard Shortcuts window writes. \
               A file that is not a shortcut set is refused. Every shortcut changes, so the \
               person's own keys are lost unless they were exported first.",
        params: &[Param::req(
            "path",
            Ty::Str,
            "Absolute path of the file, inside an allowed folder.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: shortcuts_import,
    },
];

fn workspace_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let names: Vec<String> = ui.workspace_list().into_iter().map(|w| w.name).collect();
    Ok(Out::json(json!({
        "workspaces": names,
        "current": ui.workspaces.current,
    })))
}

fn workspace_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = ui
        .workspace_save(a.text("name").unwrap_or(""))
        .map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "name": name})))
}

fn workspace_load(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = ui
        .workspace_load(a.text("name").unwrap_or(""))
        .map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "name": name})))
}

fn workspace_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.workspace_delete(a.text("name").unwrap_or(""))
        .map_err(ApiError::new)?;
    Ok(Out::ok("deleted"))
}

fn workspace_reset(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    ui.workspace_reset();
    Ok(Out::ok("standard arrangement restored"))
}

fn help_search(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if let Some(id) = a.text("topic") {
        let t = crate::helpui::find(id).ok_or_else(|| {
            let ids: Vec<&str> = crate::helpui::topics().iter().map(|t| t.id).collect();
            ApiError::new(format!("no topic {id}; the topics are {}", ids.join(", ")))
        })?;
        return Ok(Out::json(json!({
            "topic": t.id,
            "title": t.title,
            "markdown": t.body,
        })));
    }
    let hits: Vec<serde_json::Value> = match a.text("query").filter(|q| !q.trim().is_empty()) {
        Some(q) => crate::helpui::search(q)
            .into_iter()
            .take(10)
            .map(|h| json!({"topic": h.id, "title": h.title, "snippet": h.snippet}))
            .collect(),
        None => crate::helpui::topics()
            .iter()
            .map(|t| json!({"topic": t.id, "title": t.title}))
            .collect(),
    };
    Ok(Out::json(json!({"results": hits})))
}

fn shortcuts_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    let msg = ui.export_shortcuts(&path).map_err(ApiError::new)?;
    Ok(Out::ok(&msg))
}

fn shortcuts_import(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), true)?;
    let msg = ui.import_shortcuts(&path).map_err(ApiError::new)?;
    Ok(Out::ok(&msg))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::api::host::test_link;
    use crate::app::Ui;

    fn ui(name: &str) -> (Ui, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("nvp-api-iface-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ui = Ui::demo();
        test_link(&mut ui);
        ui.workspaces.dir = Some(dir.join("workspaces"));
        ui.dock_bytes = crate::layout::serialize(&crate::layout::default_dock());
        (ui, dir)
    }

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    #[test]
    fn workspaces_can_be_saved_listed_loaded_and_deleted_by_name() {
        let (mut ui, dir) = ui("ws");
        let r = call(&mut ui, "workspace_save", json!({"name": "Review"})).unwrap();
        assert_eq!(r["name"], "Review");
        call(&mut ui, "workspace_save", json!({"name": "Paint"})).unwrap();
        let r = call(&mut ui, "workspace_list", json!({})).unwrap();
        assert_eq!(r["workspaces"], json!(["Paint", "Review"]));
        assert_eq!(r["current"], "Paint");
        ui.settings.tools_right = true;
        call(&mut ui, "workspace_load", json!({"name": "review"})).unwrap();
        assert!(!ui.settings.tools_right, "the saved side came back");
        assert!(ui.dock_restore.is_some());
        let e = call(&mut ui, "workspace_load", json!({"name": "Nope"})).unwrap_err();
        assert!(e.contains("no workspace"), "{e}");
        call(&mut ui, "workspace_reset", json!({})).unwrap();
        assert_eq!(ui.panel_request, Some(crate::layout::PanelRequest::Reset));
        call(&mut ui, "workspace_delete", json!({"name": "Paint"})).unwrap();
        let r = call(&mut ui, "workspace_list", json!({})).unwrap();
        assert_eq!(r["workspaces"], json!(["Review"]));
        // A name cannot reach outside the folder.
        let r = call(&mut ui, "workspace_save", json!({"name": "../../x"})).unwrap();
        assert_eq!(r["name"], "../../x");
        assert!(dir.join("workspaces").join("x.txt").exists());
        assert!(!dir.join("x.txt").exists());
        assert!(call(&mut ui, "workspace_save", json!({"name": "///"})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn help_search_finds_pages_and_returns_their_text() {
        let (mut ui, dir) = ui("help");
        let r = call(&mut ui, "help_search", json!({"query": "clipping mask"})).unwrap();
        let first = &r["results"][0];
        assert_eq!(first["topic"], "layers-and-masks");
        assert!(first["snippet"].as_str().unwrap().len() > 20);
        let r = call(&mut ui, "help_search", json!({"topic": "shortcuts"})).unwrap();
        assert!(r["markdown"].as_str().unwrap().contains("Ctrl+K"));
        let all = call(&mut ui, "help_search", json!({})).unwrap();
        assert!(all["results"].as_array().unwrap().len() >= 15);
        let e = call(&mut ui, "help_search", json!({"topic": "zzz"})).unwrap_err();
        assert!(e.contains("the topics are"), "{e}");
        let none = call(&mut ui, "help_search", json!({"query": "qqqzzz"})).unwrap();
        assert!(none["results"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_shortcut_set_goes_out_and_comes_back_inside_the_allowed_folder() {
        let (mut ui, dir) = ui("keys");
        ui.settings.agents_dirs = vec![dir.clone()];
        ui.keymap.set(
            crate::keymap::Action::Save,
            Some(crate::keymap::Shortcut::ctrl_shift(egui::Key::F)),
        );
        let file = dir.join("keys.txt");
        let path = file.to_string_lossy().to_string();
        call(&mut ui, "shortcuts_export", json!({"path": path})).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Save=Ctrl+Shift+F"), "{text}");
        assert!(
            call(&mut ui, "shortcuts_export", json!({"path": path})).is_err(),
            "no overwrite without the flag"
        );
        call(
            &mut ui,
            "shortcuts_export",
            json!({"path": path, "overwrite": true}),
        )
        .unwrap();
        ui.keymap = crate::keymap::Keymap::default();
        call(&mut ui, "shortcuts_import", json!({"path": path})).unwrap();
        assert_eq!(
            ui.keymap.get(crate::keymap::Action::Save),
            Some(crate::keymap::Shortcut::ctrl_shift(egui::Key::F))
        );
        // Not a shortcut file: refused, keys untouched.
        let other = dir.join("notes.txt");
        std::fs::write(&other, "buy milk\nand eggs\n").unwrap();
        let e = call(
            &mut ui,
            "shortcuts_import",
            json!({"path": other.to_string_lossy()}),
        )
        .unwrap_err();
        assert!(e.contains("not a shortcut set"), "{e}");
        assert_eq!(
            ui.keymap.get(crate::keymap::Action::Save),
            Some(crate::keymap::Shortcut::ctrl_shift(egui::Key::F))
        );
        // Outside the allowed folders: refused.
        let e = call(
            &mut ui,
            "shortcuts_export",
            json!({"path": "/tmp/nvp-out.txt"}),
        )
        .unwrap_err();
        assert!(e.contains("outside"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
