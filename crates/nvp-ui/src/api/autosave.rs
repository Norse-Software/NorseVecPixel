//! The Autosave switch of the menu bar (`docsave.rs`): saving the open document to its own file a
//! few seconds after each change. Not the crash-recovery copies (`settings_set
//! autosave_minutes`).

use serde_json::json;

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "autosave_get",
        group: Group::Read,
        summary: "Whether the open document is autosaved to its own file, and the last result.",
        help: "Answers enabled (the menu bar's Autosave switch), eligible (the document has a \
               .nvp file of its own; only then can autosave be on), path, dirty, status (idle, \
               saving, saved or failed), saved_at (HH:MM of the last save in this session) and \
               error (the reason of a failed autosave).",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: autosave_get,
    },
    Spec {
        name: "autosave_set",
        group: Group::Files,
        summary: "Turn autosave of the open document to its own .nvp file on or off.",
        help: "The same as the Autosave switch at the right end of the menu bar. When on, the \
               document is saved to its file (as file_save does, no dialog, no undo step) about \
               5 seconds after the last change, never during a stroke, drag or text being \
               typed. Needs a .nvp file: a new document, or one opened from a PNG or PSD, must \
               be saved once with file_save and a path first; that file must lie in an allowed \
               folder. The choice is remembered for the file. Off is always allowed.",
        params: &[Param::req(
            "enabled",
            Ty::Bool,
            "true turns autosave on, false turns it off.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: autosave_set,
    },
];

fn autosave_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    use crate::docsave::SaveStatus;
    let a = &ui.doc_autosave;
    let (status, error) = match &a.status {
        SaveStatus::Idle => ("idle", None),
        SaveStatus::Saving => ("saving", None),
        SaveStatus::Saved(_) => ("saved", None),
        SaveStatus::Failed(e) => ("failed", Some(e.clone())),
    };
    Ok(Out::json(json!({
        "enabled": a.on,
        "eligible": ui.autosave_eligible(),
        "path": ui.current_path.as_ref().map(|p| p.display().to_string()),
        "dirty": ui.is_dirty(),
        "status": status,
        "saved_at": a.last_saved,
        "error": error,
    })))
}

fn autosave_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let on = a.flag("enabled").unwrap_or(false);
    if on {
        if !ui.autosave_eligible() {
            return Err(ApiError::new(
                "this document has no .nvp file yet, so there is nowhere to autosave to: save \
                 it once with file_save and a path ending in .nvp (inside an allowed folder, see \
                 file_folders), then call autosave_set again",
            ));
        }
        // Autosave writes to the file again and again: it must be one agents may write.
        let path = ui
            .current_path
            .clone()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        check_path(ui, &path, false)?;
    }
    ui.set_doc_autosave(on).map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "enabled": on})))
}

#[cfg(test)]
mod tests {
    use crate::app::Ui;
    use serde_json::{Value, json};

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch_wait(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    #[test]
    fn autosave_set_refuses_without_a_file_and_works_after_a_save() {
        let mut ui = Ui::new();
        super::super::host::test_link(&mut ui);
        ui.create_document(nvp_core::Document::new(20, 20, 72.0));
        let err = call(&mut ui, "autosave_set", json!({"enabled": true})).unwrap_err();
        assert!(err.contains("file_save"), "{err}");
        let got = call(&mut ui, "autosave_get", json!({})).unwrap();
        assert_eq!(got["enabled"], false);
        assert_eq!(got["eligible"], false);
        let root = std::env::temp_dir().join(format!("nvp-api-autosave-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        ui.settings_file = Some(root.join("settings.txt"));
        // A file outside the folders agents may write to is refused.
        ui.save_nvp(root.join("doc.nvp")).unwrap();
        ui.settings.agents_dirs = vec![root.join("elsewhere")];
        assert!(call(&mut ui, "autosave_set", json!({"enabled": true})).is_err());
        ui.settings.agents_dirs = vec![root.clone()];
        call(&mut ui, "autosave_set", json!({"enabled": true})).unwrap();
        let got = call(&mut ui, "autosave_get", json!({})).unwrap();
        assert_eq!(got["enabled"], true);
        assert_eq!(got["eligible"], true);
        assert_eq!(got["status"], "idle");
        assert!(got["saved_at"].is_string(), "{got}");
        call(&mut ui, "autosave_set", json!({"enabled": false})).unwrap();
        assert!(!ui.doc_autosave.on);
        let _ = std::fs::remove_dir_all(root);
    }
}
