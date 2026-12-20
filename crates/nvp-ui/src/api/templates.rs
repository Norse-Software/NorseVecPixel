//! Animation templates (`animtemplates.rs`) and Lottie files (`nvp_io::lottie`).
//! Format: docs/TEMPLATES.md.

use serde_json::{Value, json};

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::animtemplates::{ParamValue, Source, current_value, parse_value};
use crate::app::Ui;
use nvp_core::template::ParamKind;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "template_list",
        group: Group::Read,
        summary: "List the animation templates and the open template's settings.",
        help: "Answers templates (id, name, description, category, tags, size, length in \
               seconds, source builtin or file, and params = the settings with id, label, kind \
               text/picture/colour/number/duration/toggle, default, min, max and their target \
               layers). category narrows the list to titles, lower-thirds, transitions, \
               logo-reveals, social, slideshows or other; search keeps templates whose name, \
               description or tags contain the words. open describes the open document's own \
               template settings with their current values (null when it is no template).",
        params: &[
            Param::opt("category", Ty::Str, "Only this category (its id)."),
            Param::opt(
                "search",
                Ty::Str,
                "Words to look for in names, descriptions and tags.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: template_list,
    },
    Spec {
        name: "template_apply",
        group: Group::Edit,
        summary: "Make a new animated document from a template, with settings filled in.",
        help: "Opens a new document (a new tab) made from the template (see template_list) and \
               fills in the settings first. values are 'id=value' strings: text as it is, \
               colours #RRGGBB or #RRGGBBAA, numbers and lengths in seconds as numbers, \
               toggles on/off; a picture setting takes an absolute file path (the files group \
               and allowed folders are needed). Answers the settings with their values. Export \
               with render_queue_add, video_export or file_export.",
        params: &[
            Param::req(
                "template",
                Ty::Str,
                "Template id or name, e.g. clean-title.",
            ),
            Param::opt(
                "values",
                Ty::Strings,
                "Settings as 'id=value', e.g. title=Hello.",
            ),
        ],
        needs_doc: false,
        changes_doc: true,
        destructive: false,
        handler: template_apply,
    },
    Spec {
        name: "template_set_param",
        group: Group::Edit,
        summary: "Change one setting of the open template document.",
        help: "param is a setting id (or label) of the open document's template (template_list \
               open.params). value as in template_apply. A length retimes every key of the \
               timeline. One undo step.",
        params: &[
            Param::req("param", Ty::Str, "Setting id or label."),
            Param::req(
                "value",
                Ty::Str,
                "The new value (a file path for a picture).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: template_set_param,
    },
    Spec {
        name: "template_save",
        group: Group::Files,
        summary: "Save the open document as an animation template.",
        help: "Writes a template (.nvp with a template.json manifest). A document without a \
               template manifest gets one: its texts, picture frames and the length become \
               settings. Without path the template goes into the person's templates folder and \
               shows in the gallery. Answers the file and the manifest.",
        params: &[
            Param::opt("name", Ty::Str, "Name of the template (also its id)."),
            Param::opt(
                "path",
                Ty::Str,
                "Absolute path of a .nvp file to write instead.",
            ),
            Param::opt("overwrite", Ty::Bool, "Replace an existing file at path."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: template_save,
    },
    Spec {
        name: "lottie_export",
        group: Group::Files,
        summary: "Write the document's animation as a Lottie JSON file.",
        help: "Writes shape layers (paths, rectangles of paths, fills, strokes with dashes, \
               solid and gradient paints, trim paths, repeaters), groups (as precompositions), \
               transforms with their keys and eases, opacity, masks, track mattes, solid fill \
               layers, pictures (embedded PNG) and text (as shapes). Anything else is left out \
               with a note (see docs/TEMPLATES.md). Answers the notes.",
        params: &[
            Param::req("path", Ty::Str, "Absolute path of the .json file."),
            Param::opt("overwrite", Ty::Bool, "Replace an existing file."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: lottie_export,
    },
    Spec {
        name: "lottie_import",
        group: Group::Files,
        summary: "Open a Lottie JSON animation as a new document.",
        help: "Reads the supported subset (see lottie_export and docs/TEMPLATES.md) into a new \
               document (a new tab) with editable shapes and keys. Answers the layer count, \
               the length and notes about what was left out.",
        params: &[Param::req(
            "path",
            Ty::Str,
            "Absolute path of the .json file.",
        )],
        needs_doc: false,
        changes_doc: true,
        destructive: false,
        handler: lottie_import,
    },
];

fn value_json(v: Option<ParamValue>) -> Value {
    match v {
        Some(ParamValue::Text(t)) => json!(t),
        Some(ParamValue::Colour(c)) => json!(nvp_io::animtemplate::colour_hex(c)),
        Some(ParamValue::Number(x)) => json!(x),
        Some(ParamValue::Bool(b)) => json!(b),
        _ => Value::Null,
    }
}

fn open_json(ui: &Ui) -> Value {
    let Some(m) = ui.doc.template().filter(|_| ui.has_document) else {
        return Value::Null;
    };
    let params: Vec<Value> = m
        .params
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "label": p.label,
                "kind": p.kind.id(),
                "value": value_json(current_value(&ui.doc, p)),
            })
        })
        .collect();
    json!({"id": m.id, "name": m.name, "params": params})
}

fn template_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let category = a.text("category").map(str::trim).filter(|c| !c.is_empty());
    if let Some(c) = category
        && nvp_core::template::Category::from_id(c).is_none()
    {
        return Err(ApiError::new(format!(
            "unknown category '{c}': use titles, lower-thirds, transitions, logo-reveals, \
             social, slideshows or other"
        )));
    }
    let words = a.text("search").unwrap_or("").to_lowercase();
    let mut list = Vec::new();
    for t in ui.template_list() {
        let m = &t.manifest;
        if category.is_some_and(|c| m.category.id() != c) {
            continue;
        }
        let hay = format!("{} {} {}", m.name, m.description, m.tags.join(" ")).to_lowercase();
        if !words.split_whitespace().all(|w| hay.contains(w)) {
            continue;
        }
        let mut v = nvp_io::animtemplate::manifest_value(m);
        v["source"] = json!(match &t.source {
            Source::Builtin(_) => "builtin",
            Source::File(_) => "file",
        });
        if t.seconds > 0.0 {
            v["seconds"] = json!(t.seconds);
        }
        list.push(v);
    }
    Ok(Out::json(json!({"templates": list, "open": open_json(ui)})))
}

/// The value of setting `kind` from an agent's text (pictures are files).
fn read_value(ui: &Ui, kind: ParamKind, raw: &str) -> Result<ParamValue, ApiError> {
    if kind == ParamKind::Picture {
        let path = check_path(ui, raw.trim(), true)?;
        let img = crate::animtemplates::read_picture_file(&path, ui.gpu_max_side.max(8192))
            .map_err(ApiError::new)?;
        return Ok(ParamValue::Picture(img));
    }
    parse_value(kind, raw).map_err(ApiError::new)
}

fn template_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.text("template").unwrap_or("").trim().to_string();
    let info = ui
        .template_find(&id)
        .ok_or_else(|| ApiError::new(format!("there is no template '{id}': see template_list")))?;
    let mut values = Vec::new();
    for pair in a.strings("values").unwrap_or_default() {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| ApiError::new(format!("'{pair}' is not 'id=value'")))?;
        let p = info
            .manifest
            .param(k.trim())
            .ok_or_else(|| ApiError::new(format!("the template has no setting '{}'", k.trim())))?;
        values.push((p.id.clone(), read_value(ui, p.kind, v)?));
    }
    ui.template_apply(&info.manifest.id, &values)
        .map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "open": open_json(ui)})))
}

fn template_set_param(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let pid = a.text("param").unwrap_or("").trim().to_string();
    let p = ui
        .doc
        .template()
        .and_then(|m| m.param(&pid))
        .cloned()
        .ok_or_else(|| {
            ApiError::new(format!(
                "the open document has no template setting '{pid}' (see template_list open)"
            ))
        })?;
    let v = read_value(ui, p.kind, a.text("value").unwrap_or(""))?;
    let mut failed = None;
    ui.api_run(|ui| {
        if let Err(e) = ui.template_set_param(&p.id, &v) {
            failed = Some(e);
        }
    })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    Ok(Out::json(json!({
        "ok": true,
        "param": p.id,
        "value": value_json(current_value(&ui.doc, &p)),
    })))
}

fn template_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    let path = match a.text("path") {
        Some(raw) => {
            let p = check_path(ui, raw, false)?;
            if p.extension().and_then(|e| e.to_str()) != Some("nvp") {
                return Err(ApiError::new("a template file ends in .nvp"));
            }
            if p.exists() && !a.flag("overwrite").unwrap_or(false) {
                return Err(ApiError::new(format!(
                    "{} exists: pass overwrite: true to replace it",
                    p.display()
                )));
            }
            Some(p)
        }
        None => None,
    };
    let written = ui
        .template_save(name, path.as_deref())
        .map_err(ApiError::new)?;
    let manifest = ui
        .doc
        .template()
        .map(nvp_io::animtemplate::manifest_value)
        .unwrap_or(Value::Null);
    Ok(Out::json(json!({
        "ok": true,
        "path": written.display().to_string(),
        "manifest": manifest,
    })))
}

fn lottie_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), false)?;
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return Err(ApiError::new("a Lottie file ends in .json"));
    }
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists: pass overwrite: true to replace it",
            path.display()
        )));
    }
    let notes = nvp_io::lottie::write(&path, &ui.doc, ui.fonts.get())
        .map_err(|e| ApiError::new(e.to_string()))?;
    Ok(Out::json(json!({
        "ok": true,
        "path": path.display().to_string(),
        "notes": notes,
    })))
}

fn lottie_import(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), true)?;
    let imp = nvp_io::lottie::import_file(&path).map_err(|e| ApiError::new(e.to_string()))?;
    let notes = imp.notes.clone();
    let doc = crate::animtemplates::finish_lottie(imp, &ui.fonts);
    let layers = doc.walk().len();
    let secs = doc.anim().setup.duration.0 as f64 / nvp_core::anim::FLICKS as f64;
    ui.create_document(doc);
    ui.ensure_sharp_painter();
    ui.anim.time = nvp_core::anim::Time::ZERO;
    Ok(Out::json(json!({
        "ok": true,
        "layers": layers,
        "seconds": secs,
        "keys": ui.doc.anim().key_count(),
        "notes": notes,
    })))
}
