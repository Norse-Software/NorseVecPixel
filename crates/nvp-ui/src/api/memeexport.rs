//! Meme sharing commands: exporting for a chat or sticker target, copying to the clipboard,
//! batches of captions, and the deep-fry look.

use serde_json::{Value, json};

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::memeshare::{self, ShareTarget};

pub static SPECS: &[Spec] = &[
    Spec {
        name: "meme_targets",
        group: Group::Read,
        summary: "List the share targets of meme_export and meme_batch with their size and byte limits.",
        help: "Each target has an id, a label, the file format, the size rule, the byte limit (if \
               any), whether transparency is kept, a note, and `confirmed`: false means the \
               figures are defaults that are not taken from the service's own rules, so check \
               them before relying on them. WhatsApp wants a lossy WebP: the program writes a \
               palette-quantised PNG of the right size and byte limit for it (no lossy WebP \
               encoder is built in).",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: meme_targets,
    },
    Spec {
        name: "meme_export",
        group: Group::Files,
        summary: "Export the document for a chat, social or sticker target.",
        help: "target picks a preset (meme_targets lists them): the picture is resized by the \
               target's rule and, when the target has a byte limit, the highest JPEG quality or \
               the most palette colours that stays under it is searched. Give path (absolute, \
               inside an allowed folder; the extension is added when missing). Agents never \
               touch the system clipboard: Edit > Copy Meme is for the person. deep_fry 1..10 deep-fries the exported picture first (the document is not \
               changed). Returns the size, the setting the search chose, whether the limit is \
               met and notes.",
        params: &[
            Param::req("target", Ty::Enum(memeshare::IDS), "Share target id."),
            Param::req(
                "path",
                Ty::Str,
                "Absolute file path to write (extension added or checked against the target).",
            ),
            Param::opt(
                "deep_fry",
                Ty::Int { min: 0, max: 10 },
                "Deep fry strength 0..10 (repeated JPEG re-encode with boosted colour). Default 0.",
            ),
            Param::opt(
                "overwrite",
                Ty::Bool,
                "Replace a file that exists. Default false.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: meme_export,
    },
    Spec {
        name: "meme_batch",
        group: Group::Files,
        summary: "Export many memes: one file per row of captions, each set into the document's text layers.",
        help: "layers lists the text layers to fill, in order. rows is a list of texts, one per \
               meme: each is a JSON array of strings (one per layer, e.g. [\"top\",\"bottom\"]) \
               or a plain text for a single layer. For every row the texts are set, the document \
               is exported for target into folder as <prefix>-001.<ext>, <prefix>-002 ..., and \
               the document is put back as it was (no undo steps are left). Not allowed inside \
               an open transaction. Works headless.",
        params: &[
            Param::req("target", Ty::Enum(memeshare::IDS), "Share target id."),
            Param::req(
                "folder",
                Ty::Str,
                "Absolute folder inside an allowed folder; it must exist.",
            ),
            Param::req("layers", Ty::Layers, "The text layers to fill, in order."),
            Param::req(
                "rows",
                Ty::Strings,
                "One entry per meme: a JSON array of texts or a plain text (at most 500 rows).",
            ),
            Param::opt("prefix", Ty::Str, "File name start, default \"meme\"."),
            Param::opt(
                "deep_fry",
                Ty::Int { min: 0, max: 10 },
                "Deep fry strength 0..10. Default 0.",
            ),
            Param::opt(
                "overwrite",
                Ty::Bool,
                "Replace files that exist. Default false.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: meme_batch,
    },
    Spec {
        name: "meme_deep_fry",
        group: Group::Edit,
        summary: "Deep-fry a pixel layer: boosted colour and repeated JPEG re-encoding.",
        help: "layer defaults to the selected layer (a visible, unlocked pixel layer). strength \
               1..10 (1 mild, 10 burnt). The pixels change for good as one undo step; the \
               result is deterministic. 16- and 32-bit layers are reduced to 8 bits of colour.",
        params: &[
            Param::opt(
                "layer",
                Ty::Layer,
                "Layer id or name; default the selected layer.",
            ),
            Param::req("strength", Ty::Int { min: 1, max: 10 }, "Strength 1..10."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: meme_deep_fry,
    },
];

fn describe(t: &ShareTarget) -> Value {
    json!({
        "id": t.id,
        "label": t.label,
        "format": crate::exportsize::extension(t.format),
        "size_rule": format!("{:?}", t.size),
        "byte_limit": t.limit,
        "keeps_transparency": t.alpha,
        "confirmed": t.confirmed,
        "note": t.note,
    })
}

fn meme_targets(_ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    Ok(Out::json(
        json!({"targets": memeshare::TARGETS.iter().map(describe).collect::<Vec<_>>()}),
    ))
}

fn target_of(a: &Args) -> Result<&'static ShareTarget, ApiError> {
    let id = a.text("target").unwrap_or("");
    memeshare::target(id)
        .ok_or_else(|| ApiError::new(format!("unknown target {id}: see meme_targets")))
}

fn result_json(t: &ShareTarget, s: &memeshare::Shared) -> Value {
    json!({
        "target": t.id,
        "width": s.width,
        "height": s.height,
        "bytes": s.bytes.len(),
        "setting": s.setting,
        "fits": s.fits,
        "format": s.ext,
        "notes": s.notes,
    })
}

fn render_target(ui: &mut Ui, t: &ShareTarget, fry: u32) -> Result<memeshare::Shared, ApiError> {
    ui.finish_pending_edits();
    let (w, h) = ui.doc.canvas_size();
    let pixels = nvp_raster::composite_document(&ui.doc);
    memeshare::render(t, pixels, w, h, ui.doc.blend_space(), fry).map_err(ApiError::new)
}

fn meme_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let t = target_of(a)?;
    let fry = a.int("deep_fry").unwrap_or(0).clamp(0, 10) as u32;
    let Some(raw) = a.text("path") else {
        return Err(ApiError::new("give a path to write"));
    };
    let mut p = std::path::PathBuf::from(raw);
    let want = crate::exportsize::extension(t.format);
    match p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
    {
        None => {
            p.set_extension(want);
        }
        Some(e) if e == want || (want == "jpg" && e == "jpeg") => {}
        Some(e) => {
            return Err(ApiError::new(format!(
                "the target {} writes .{want} files, not .{e}",
                t.id
            )));
        }
    }
    let path = check_path(ui, &p.to_string_lossy(), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    let shared = render_target(ui, t, fry)?;
    nvp_core::atomicfile::write_bytes(&path, &shared.bytes)
        .map_err(|e| ApiError::new(format!("{}: {e}", path.display())))?;
    let mut v = result_json(t, &shared);
    v["path"] = json!(path.display().to_string());
    Ok(Out::json(v))
}

fn meme_batch(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if ui.api.tx.is_some() {
        return Err(ApiError::new(
            "meme_batch cannot run inside an open transaction: tx_commit or tx_abort it first",
        ));
    }
    let t = target_of(a)?;
    let fry = a.int("deep_fry").unwrap_or(0).clamp(0, 10) as u32;
    let overwrite = a.flag("overwrite").unwrap_or(false);
    let folder = check_path(ui, a.text("folder").unwrap_or(""), true)?;
    if !folder.is_dir() {
        return Err(ApiError::new(format!(
            "{} is not a folder",
            folder.display()
        )));
    }
    let layers = a.layers(ui, "layers")?;
    if layers.is_empty() {
        return Err(ApiError::new(
            "layers is empty: name the text layers to fill",
        ));
    }
    for id in &layers {
        if ui.doc.text_part(*id).is_none() {
            return Err(ApiError::new(format!("layer {} is not a text layer", id.0)));
        }
    }
    let rows = a.strings("rows").unwrap_or_default();
    if rows.is_empty() {
        return Err(ApiError::new("rows is empty"));
    }
    let mut table: Vec<Vec<String>> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let list: Vec<String> = match serde_json::from_str::<Value>(r) {
            Ok(Value::Array(items)) => items
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    ApiError::new(format!("row {}: the array must hold only texts", i + 1))
                })?,
            _ => vec![(*r).to_owned()],
        };
        if list.len() > layers.len() {
            return Err(ApiError::new(format!(
                "row {} has {} texts but only {} layers are named",
                i + 1,
                list.len(),
                layers.len()
            )));
        }
        table.push(list);
    }
    let prefix: String = a
        .text("prefix")
        .unwrap_or("meme")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let want = crate::exportsize::extension(t.format);
    let names: Vec<std::path::PathBuf> = (1..=table.len())
        .map(|n| folder.join(format!("{prefix}-{n:03}.{want}")))
        .collect();
    if !overwrite && let Some(f) = names.iter().find(|f| f.exists()) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace files",
            f.display()
        )));
    }
    ui.finish_pending_edits();
    let spec = super::find("text_set").ok_or_else(|| ApiError::new("text_set is missing"))?;
    let mut written = Vec::new();
    let mut failure: Option<ApiError> = None;
    for (row, file) in table.iter().zip(&names) {
        let before = ui.history.len();
        let result = (|| -> Result<(), ApiError> {
            for (text, id) in row.iter().zip(&layers) {
                let args = super::value::validate(spec, json!({"layer": id.0, "text": text}))?;
                super::text::text_set(ui, &args)?;
            }
            let shared = render_target(ui, t, fry)?;
            nvp_core::atomicfile::write_bytes(file, &shared.bytes)
                .map_err(|e| ApiError::new(format!("{}: {e}", file.display())))?;
            written.push(json!({
                "path": file.display().to_string(),
                "bytes": shared.bytes.len(),
                "fits": shared.fits,
                "setting": shared.setting,
            }));
            Ok(())
        })();
        // Put the document back as it was, whatever happened.
        let made = ui.history.len().saturating_sub(before);
        for mut c in ui.history.take_last(made).into_iter().rev() {
            let _ = c.revert(&mut ui.doc);
        }
        if let Err(e) = result {
            failure = Some(e);
            break;
        }
    }
    if let Some(e) = failure {
        return Err(ApiError::new(format!(
            "{} (stopped after {} of {} files; the document is as it was)",
            e.0,
            written.len(),
            table.len()
        )));
    }
    Ok(Out::json(json!({"ok": true, "files": written})))
}

fn meme_deep_fry(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if a.has("layer") {
        let id = a.layer(ui, "layer")?;
        ui.select_only(id);
    }
    let strength = a.int("strength").unwrap_or(1).clamp(1, 10) as u32;
    ui.api_run(|ui| {
        if let Err(e) = ui.deep_fry_layer(strength) {
            ui.message = Some(e);
        }
    })?;
    Ok(Out::json(json!({"ok": true, "strength": strength})))
}
