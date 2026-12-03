//! Copy, cut and paste of layers. The copy stays inside the program (never the system
//! clipboard or the file other windows share), so an agent cannot read or leak the person's
//! clipboard and the person's clipboard is not overwritten.

use nvp_core::RemoveLayer;
use serde_json::json;

use super::selecting::with_selection;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_copy",
        group: Group::Edit,
        summary: "Copy layers (with their children, masks and settings) into the program's layer clipboard.",
        help: "The copy lives in memory and can be pasted with layer_paste, also into another \
               open document (doc_switch first). With cut: true the originals are deleted \
               afterwards (one undo step).",
        params: &[
            Param::req("layers", Ty::Layers, "The layers to copy."),
            Param::opt("cut", Ty::Bool, "Delete the originals after copying."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_copy,
    },
    Spec {
        name: "layer_paste",
        group: Group::Edit,
        summary: "Paste the copied layers on top of the document or of a group.",
        help: "Pasting into the document the layers were copied from moves each paste 24 px \
               down and right so it does not hide behind the original. Returns the new layers.",
        params: &[Param::opt(
            "parent",
            Ty::Layer,
            "A group to paste into (default the top level).",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_paste,
    },
];

fn layer_copy(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    if ids.is_empty() {
        return Err(ApiError::new("give at least one layer to copy"));
    }
    let n = ui.copy_layers_in_memory(&ids);
    if n == 0 {
        return Err(ApiError::new("there was nothing to copy"));
    }
    if a.flag("cut").unwrap_or(false) {
        for id in ids {
            // A layer inside another copied layer is already gone with it.
            if ui.doc.layer(id).is_some() {
                ui.api_apply(Box::new(RemoveLayer::new(id)))?;
            }
        }
        ui.selected = ui.selected.filter(|s| ui.doc.layer(*s).is_some());
    }
    Ok(Out::json(json!({"ok": true, "copied": n})))
}

fn layer_paste(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let parent = if a.has("parent") {
        let p = a.layer(ui, "parent")?;
        if !ui.doc.layer(p).is_some_and(|l| l.kind.is_container()) {
            return Err(ApiError::new(format!("layer {} is not a group", p.0)));
        }
        Some(p)
    } else {
        None
    };
    if ui.layer_clip.is_none() {
        return Err(ApiError::new(
            "nothing has been copied: use layer_copy first",
        ));
    }
    let before = ui.doc.walk();
    // The paste goes into the selected group; borrow the selection for it.
    let ids: Vec<_> = parent.into_iter().collect();
    let mut ok = false;
    let result = if ids.is_empty() {
        // A selected group would catch the paste: paste at the top level.
        with_selection(ui, &[], |ui| {
            ui.selected = None;
            ui.api_run(|ui| ok = ui.paste_layers_from_memory())
        })
    } else {
        with_selection(ui, &ids, |ui| {
            ui.api_run(|ui| ok = ui.paste_layers_from_memory())
        })
    };
    result?;
    if !ok {
        return Err(ApiError::new("nothing has been copied"));
    }
    let new: Vec<u32> = ui
        .doc
        .walk()
        .into_iter()
        .filter(|id| !before.contains(id))
        .map(|id| id.0)
        .collect();
    Ok(Out::json(json!({"ok": true, "layers": new})))
}
