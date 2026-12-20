//! Memes (`memeui.rs`): templates, making a meme, captions, caption styles, the fit of a text
//! frame, saving a template. Format: docs/MEMES.md.

use serde_json::{Value, json};

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

/// The ids of `nvp_core::meme::CaptionStyle::ALL` (a test keeps the two equal).
const STYLE_IDS: &[&str] = &[
    "classic",
    "condensed",
    "headline",
    "bar",
    "subtitle",
    "comic",
    "plain",
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "meme_templates",
        group: Group::Read,
        summary: "List the meme templates and caption styles.",
        help: "Answers templates (id, name, tags, size, style, source: layout, shipped or file; \
               boxes = caption boxes in Tab order with id, role and placeholder; slots = picture \
               slots with id) and styles (id, name). Built-in templates are layouts only: \
               picture frames and caption boxes, no pictures. The open document's own caption \
               boxes are in open (null when it is no meme).",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: meme_templates,
    },
    Spec {
        name: "meme_make",
        group: Group::Edit,
        summary: "Make a new meme from a template, with captions and pictures.",
        help: "Opens a new document (a new tab) made from the template: picture frames for the \
               pictures and fixed text frames for the captions, whose text shrinks to fit the \
               box. captions are given in the template's Tab order (see meme_templates; fewer \
               captions leave the rest empty). pictures are files (PNG, JPEG, WebP, TIFF ...) \
               that fill the picture slots in order; reading them needs the files group and \
               allowed folders. style restyles every caption. Answers the caption boxes and \
               slots with their layer ids. Everything stays editable; save with file_save, \
               export with file_export.",
        params: &[
            Param::req(
                "template",
                Ty::Str,
                "Template id or name (see meme_templates), e.g. top-and-bottom.",
            ),
            Param::opt(
                "captions",
                Ty::Strings,
                "Caption texts in Tab order; a line break is \\n.",
            ),
            Param::opt(
                "pictures",
                Ty::Strings,
                "Absolute paths of pictures for the slots, in order.",
            ),
            Param::opt("style", Ty::Enum(STYLE_IDS), "Caption style for every box."),
        ],
        needs_doc: false,
        changes_doc: true,
        destructive: false,
        handler: meme_make,
    },
    Spec {
        name: "meme_caption_set",
        group: Group::Edit,
        summary: "Set the words of a caption box of the open meme.",
        help: "box is the caption box id from meme_templates (open.boxes) or its layer id. The \
               look is kept and the text fits the box. One undo step. Answers the drawn size \
               (the size the fit chose).",
        params: &[
            Param::req("box", Ty::Str, "Caption box id (or layer id)."),
            Param::req("text", Ty::Str, "The words; a line break is \\n."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_caption_set,
    },
    Spec {
        name: "meme_style_set",
        group: Group::Edit,
        summary: "Put a caption style on the caption boxes of the open meme.",
        help: "Styles: classic (heavy caps font, white with a black outline that follows the \
               size), bar (dark text on a light bar, left aligned), subtitle (bold white, thin \
               outline), comic, plain. Changes font, colour, outline, alignment and fit and \
               keeps the words. boxes limits it to some boxes (default all). One undo step.",
        params: &[
            Param::req("style", Ty::Enum(STYLE_IDS), "The caption style."),
            Param::opt("boxes", Ty::Strings, "Caption box ids (default: all)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_style_set,
    },
    Spec {
        name: "meme_fit",
        group: Group::Edit,
        summary: "Make a text frame fit its text (shrink to fit), or stop it.",
        help: "The text of a fixed frame is drawn at the largest size between min and max at \
               which it shows whole, has at most max_lines lines (0 = any) and breaks no word \
               (unless min cannot avoid it). outline_ratio makes the outline that share of the \
               drawn size (0.08 = classic caption). The stored size is not changed. off: true \
               removes the fit. Works on any text layer with a fixed frame, meme or not. One \
               undo step; answers the drawn size.",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer with a fixed frame."),
            Param::opt(
                "min",
                Ty::Num {
                    min: 2.0,
                    max: 2000.0,
                },
                "Smallest size in px (default 12).",
            ),
            Param::opt(
                "max",
                Ty::Num {
                    min: 2.0,
                    max: 2000.0,
                },
                "Largest size in px (default 160).",
            ),
            Param::opt(
                "max_lines",
                Ty::Int { min: 0, max: 1000 },
                "Most lines (0 = any; default 0).",
            ),
            Param::opt(
                "outline_ratio",
                Ty::Num { min: 0.0, max: 0.5 },
                "Outline width as a share of the drawn size (default: outline unchanged).",
            ),
            Param::opt("off", Ty::Bool, "true removes the fit."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_fit,
    },
    Spec {
        name: "meme_template_save",
        group: Group::Files,
        summary: "Save the open document as a meme template of the person's own.",
        help: "Fixed text frames become caption boxes (reading order: top to bottom, then left \
               to right) and picture frames become picture slots. Written to the person's \
               template folder as <id>.nvp (id made from the name), or to path when given \
               (must end in .nvp and lie in an allowed folder). Answers the path and the \
               manifest. Pictures in the frames are saved with the template.",
        params: &[
            Param::req("name", Ty::Str, "Template name (letters or digits needed)."),
            Param::opt(
                "path",
                Ty::Str,
                "Absolute .nvp path (default: the template folder).",
            ),
            Param::opt("overwrite", Ty::Bool, "Replace an existing file at path."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: meme_template_save,
    },
];

fn manifest_json(m: &nvp_core::MemeManifest) -> Value {
    json!({
        "id": m.id,
        "name": m.name,
        "tags": m.tags,
        "size": [m.size.0, m.size.1],
        "style": m.style,
        "boxes": m.boxes.iter().map(|b| json!({
            "id": b.id, "layer": b.layer.0, "role": b.role.id(), "placeholder": b.placeholder
        })).collect::<Vec<_>>(),
        "slots": m.slots.iter().map(|s| json!({"id": s.id, "layer": s.layer.0})).collect::<Vec<_>>(),
    })
}

fn open_json(ui: &Ui) -> Value {
    if !ui.has_document || ui.doc.meme().is_none() {
        return Value::Null;
    }
    json!({
        "boxes": ui.doc.meme_boxes().iter().map(|b| json!({
            "id": b.id,
            "layer": b.layer.0,
            "text": ui.doc.text(b.layer).map(|t| t.text.clone()),
            "size": drawn_size(ui, b.layer),
        })).collect::<Vec<_>>(),
        "slots": ui.doc.meme_slots().iter().map(|s| json!({
            "id": s.id,
            "layer": s.layer.0,
            "filled": ui.doc.imageframe(s.layer).is_some_and(|f| f.picture.is_some()),
        })).collect::<Vec<_>>(),
    })
}

/// The size the text of layer `id` is drawn at (its fit, else its own size).
fn drawn_size(ui: &Ui, id: nvp_core::LayerId) -> Option<f64> {
    let (frame, data) = ui.doc.text_part(id)?;
    let shown = ui.doc.rendered_text(id, &data);
    let size = ui
        .fonts
        .get()
        .and_then(|lib| nvp_text::fitted_size(lib, &shown, &frame))
        .unwrap_or(shown.size);
    Some((f64::from(size) * 100.0).round() / 100.0)
}

fn meme_templates(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<Value> = ui
        .meme_templates()
        .iter()
        .map(|t| {
            let mut v = manifest_json(&t.manifest);
            v["source"] = json!(match t.source {
                crate::memeui::Source::Layout(_) => "layout",
                crate::memeui::Source::Shipped(_) => "shipped",
                crate::memeui::Source::Animated(_) => "shipped",
                crate::memeui::Source::File(_) => "file",
            });
            v
        })
        .collect();
    let styles: Vec<Value> = nvp_core::CaptionStyle::ALL
        .iter()
        .map(|s| json!({"id": s.id, "name": s.name}))
        .collect();
    Ok(Out::json(
        json!({"templates": list, "styles": styles, "open": open_json(ui)}),
    ))
}

fn read_picture(ui: &Ui, raw: &str) -> Result<nvp_io::Rgba8Image, ApiError> {
    let path = check_path(ui, raw, true)?;
    let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if len > 256 << 20 {
        return Err(ApiError::new(format!("{} is too large", path.display())));
    }
    let bytes = std::fs::read(&path).map_err(|e| ApiError::new(e.to_string()))?;
    let img = nvp_io::decode_image_bytes(&bytes, 100_000_000).map_err(|e| {
        ApiError::new(format!(
            "{} cannot be read as a picture: {e}",
            path.display()
        ))
    })?;
    Ok(img.fit_within(ui.gpu_max_side.max(8192)).0)
}

fn meme_make(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let template = a.text("template").unwrap_or("");
    let captions: Vec<String> = a
        .strings("captions")
        .unwrap_or_default()
        .into_iter()
        .map(str::to_string)
        .collect();
    for c in &captions {
        if c.chars().count() > nvp_core::MAX_TEXT_CHARS {
            return Err(ApiError::new("a caption is far too long"));
        }
    }
    let paths: Vec<String> = a
        .strings("pictures")
        .unwrap_or_default()
        .into_iter()
        .map(str::to_string)
        .collect();
    if !paths.is_empty() && ui.settings.agents_groups & Group::Files.bit() == 0 {
        return Err(ApiError::new(
            "reading pictures needs the group \"files\", which is switched off; make the meme \
             without pictures and fill the frames later",
        ));
    }
    // Read every picture first, so a bad path changes nothing.
    let mut pictures = Vec::new();
    for p in &paths {
        pictures.push(read_picture(ui, p)?);
    }
    // Check the template before a tab is opened.
    let t = ui.meme_template_document(template).map_err(ApiError::new)?;
    let (nb, ns) = (t.meme_boxes().len(), t.meme_slots().len());
    if pictures.len() > ns {
        return Err(ApiError::new(format!(
            "the template has {ns} picture slot(s), {} pictures were given",
            pictures.len()
        )));
    }
    if captions.len() > nb {
        return Err(ApiError::new(format!(
            "the template has {nb} caption box(es), {} captions were given",
            captions.len()
        )));
    }
    ui.meme_new(template).map_err(ApiError::new)?;
    // The new document starts typing in its first box: end that, the agent sets the words.
    ui.finish_text(true);
    let boxes = ui.doc.meme_boxes();
    let slots = ui.doc.meme_slots();
    let mut failed = None;
    ui.api_run(|ui| {
        let before = ui.history.len();
        if let Some(s) = a.text("style")
            && let Err(e) = ui.meme_set_style(s, &[])
        {
            failed = Some(e);
        }
        for (b, text) in boxes.iter().zip(&captions) {
            if let Err(e) = ui.meme_set_caption(&b.id, text) {
                failed = Some(e);
            }
        }
        for (s, img) in slots.iter().zip(pictures) {
            ui.fill_image_frame(s.layer, img);
        }
        ui.fold_steps(before, "Make meme");
    })
    .or_else(|e| {
        // Nothing to record (no captions, no pictures) is fine: the meme is made.
        if captions.is_empty() && paths.is_empty() && a.text("style").is_none() {
            Ok(())
        } else {
            Err(e)
        }
    })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    // The document was just made: it counts as unsaved work only from here.
    Ok(Out::json(json!({
        "ok": true,
        "template": ui.doc.meme().map(|m| m.id.clone()),
        "open": open_json(ui),
    })))
}

fn meme_caption_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.text("box").unwrap_or("");
    let text = a.text("text").unwrap_or("");
    if text.chars().count() > nvp_core::MAX_TEXT_CHARS {
        return Err(ApiError::new("the caption is far too long"));
    }
    ui.meme_box(id).map_err(ApiError::new)?;
    let mut layer = None;
    let mut failed = None;
    ui.api_run(|ui| match ui.meme_set_caption(id, text) {
        Ok(l) => layer = Some(l),
        Err(e) => failed = Some(e),
    })
    .or_else(|e| if failed.is_none() { Ok(()) } else { Err(e) })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    Ok(Out::json(json!({
        "ok": true,
        "layer": layer.map(|l| l.0),
        "size": layer.and_then(|l| drawn_size(ui, l)),
    })))
}

fn meme_style_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let style = a.text("style").unwrap_or("");
    let boxes: Vec<String> = a
        .strings("boxes")
        .unwrap_or_default()
        .into_iter()
        .map(str::to_string)
        .collect();
    for b in &boxes {
        ui.meme_box(b).map_err(ApiError::new)?;
    }
    if ui.doc.meme_boxes().is_empty() {
        return Err(ApiError::new(
            "the open document is no meme (it has no caption boxes): make one with meme_make",
        ));
    }
    let mut result = Err(String::new());
    ui.api_run(|ui| result = ui.meme_set_style(style, &boxes))?;
    let n = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "changed": n})))
}

fn meme_fit(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    let (frame, data) = ui
        .doc
        .text_part(id)
        .ok_or_else(|| ApiError::new(format!("layer {} is not a text layer", id.0)))?;
    let fit = if a.flag("off").unwrap_or(false) {
        if frame.fit.is_none() {
            return Err(ApiError::new("the text has no fit to remove"));
        }
        None
    } else {
        let base = frame.fit.unwrap_or_default();
        let min = a.num("min").map_or(base.min_size, |v| v as f32);
        let max = a.num("max").map_or(base.max_size, |v| v as f32);
        if min > max {
            return Err(ApiError::new("min must not be larger than max"));
        }
        Some(nvp_core::TextFit {
            min_size: min,
            max_size: max,
            max_lines: a
                .int("max_lines")
                .map_or(base.max_lines, |v| v.clamp(0, 1000) as u32),
            outline_ratio: a
                .num("outline_ratio")
                .map(|v| v as f32)
                .or(base.outline_ratio),
        })
    };
    let _ = data;
    let mut failed = None;
    ui.api_run(|ui| {
        if let Err(e) = ui.meme_fit(id, fit) {
            failed = Some(e);
        }
    })
    .or_else(|e| if failed.is_some() { Ok(()) } else { Err(e) })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    Ok(Out::json(
        json!({"ok": true, "size": drawn_size(ui, id), "fit": fit.is_some()}),
    ))
}

fn meme_template_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    let path = match a.text("path") {
        Some(p) => {
            if !p.ends_with(".nvp") {
                return Err(ApiError::new("a template path must end in .nvp"));
            }
            let path = check_path(ui, p, false)?;
            if path.exists() && !a.flag("overwrite").unwrap_or(false) {
                return Err(ApiError::new(format!(
                    "{} exists; pass overwrite: true to replace it",
                    path.display()
                )));
            }
            Some(path)
        }
        None => None,
    };
    let written = match path {
        Some(p) => {
            ui.finish_text(true);
            let clean = nvp_core::meme::clean_text(name, nvp_core::meme::MAX_MEME_NAME);
            let m = crate::memeui::manifest_of(&ui.doc, &clean).ok_or_else(|| {
                ApiError::new(
                    "the document has no fixed text frame and no picture frame to make boxes of \
                     (or the name has no letters or digits)",
                )
            })?;
            if nvp_core::meme::clean_id(&clean).is_empty() {
                return Err(ApiError::new(
                    "give the template a name with letters or digits",
                ));
            }
            nvp_io::memetemplate::save_template(&p, &ui.doc, &m)
                .map_err(|e| ApiError::new(e.to_string()))?;
            ui.doc.set_meme(Some(m));
            p
        }
        None => ui.meme_save_template(name).map_err(ApiError::new)?,
    };
    Ok(Out::json(json!({
        "ok": true,
        "path": written.display().to_string(),
        "template": ui.doc.meme().map(manifest_json),
    })))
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

    fn ui() -> Ui {
        let mut ui = Ui::new();
        super::super::host::test_link(&mut ui);
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        let _ = ui.fonts.set(lib);
        ui
    }

    #[test]
    fn the_style_enum_lists_every_core_style_in_order() {
        let core: Vec<&str> = nvp_core::meme::CaptionStyle::ALL
            .iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(core, super::STYLE_IDS);
    }

    #[test]
    fn every_meme_command_works_by_name() {
        let mut ui = ui();
        let list = call(&mut ui, "meme_templates", json!({})).unwrap();
        assert!(list["templates"].as_array().unwrap().len() >= 5);
        assert_eq!(list["open"], Value::Null);
        assert_eq!(list["styles"][0]["id"], "classic");
        let made = call(
            &mut ui,
            "meme_make",
            json!({"template": "top-and-bottom", "captions": ["WHEN THE BUILD", "IS GREEN"]}),
        )
        .unwrap();
        let boxes = made["open"]["boxes"].as_array().unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0]["text"], "WHEN THE BUILD");
        let size = boxes[0]["size"].as_f64().unwrap();
        assert!(size > 14.0 && size <= 140.0, "{size}");
        // One undo step made the captions.
        let steps = ui.history.len();
        // A longer caption is drawn smaller.
        let set = call(
            &mut ui,
            "meme_caption_set",
            json!({"box": "top", "text": "WHEN THE BUILD IS GREEN ON THE FIRST TRY AFTER A LONG WEEK"}),
        )
        .unwrap();
        assert!(set["size"].as_f64().unwrap() < size);
        assert_eq!(ui.history.len(), steps + 1);
        call(&mut ui, "meme_style_set", json!({"style": "bar"})).unwrap();
        assert_eq!(ui.history.len(), steps + 2);
        let top = boxes[0]["layer"].as_u64().unwrap();
        let fit = call(
            &mut ui,
            "meme_fit",
            json!({"layer": top.to_string(), "max": 30, "min": 10}),
        )
        .unwrap();
        assert!(fit["size"].as_f64().unwrap() <= 30.0);
        let off = call(
            &mut ui,
            "meme_fit",
            json!({"layer": top.to_string(), "off": true}),
        )
        .unwrap();
        assert_eq!(off["fit"], false);
        // Undo goes back step by step.
        call(&mut ui, "history_undo", json!({})).unwrap();
        assert!(
            ui.doc
                .frame(nvp_core::LayerId(top as u32))
                .unwrap()
                .fit
                .is_some()
        );
        // Saving a template and finding it again.
        let dir = std::env::temp_dir().join(format!("nvp-meme-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        ui.meme.dir_override = Some(dir.clone());
        let saved = call(
            &mut ui,
            "meme_template_save",
            json!({"name": "My Bar Meme"}),
        )
        .unwrap();
        assert!(saved["path"].as_str().unwrap().ends_with("my-bar-meme.nvp"));
        let list = call(&mut ui, "meme_templates", json!({})).unwrap();
        assert!(
            list["templates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == "my-bar-meme" && t["source"] == "file")
        );
        let again = call(&mut ui, "meme_make", json!({"template": "my-bar-meme"})).unwrap();
        assert_eq!(again["open"]["boxes"].as_array().unwrap().len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn meme_commands_refuse_bad_arguments_with_reasons() {
        let mut ui = ui();
        for (name, args, want) in [
            (
                "meme_make",
                json!({"template": "no-such"}),
                "no meme template",
            ),
            (
                "meme_make",
                json!({"template": "top-and-bottom", "captions": ["a", "b", "c"]}),
                "2 caption box",
            ),
            (
                "meme_make",
                json!({"template": "top-and-bottom", "pictures": ["relative.png"]}),
                "",
            ),
        ] {
            let e = call(&mut ui, name, args).unwrap_err();
            assert!(e.contains(want), "{name}: {e}");
        }
        call(&mut ui, "doc_new", json!({"width": 100, "height": 100})).unwrap();
        let e = call(
            &mut ui,
            "meme_caption_set",
            json!({"box": "top", "text": "x"}),
        )
        .unwrap_err();
        assert!(e.contains("no meme"), "{e}");
        let e = call(&mut ui, "meme_style_set", json!({"style": "classic"})).unwrap_err();
        assert!(e.contains("no meme"), "{e}");
        let t = call(&mut ui, "text_add", json!({"text": "hello"})).unwrap();
        let e = call(
            &mut ui,
            "meme_fit",
            json!({"layer": t["layer"].as_u64().unwrap().to_string()}),
        )
        .unwrap_err();
        assert!(e.contains("fixed frame"), "{e}");
        call(&mut ui, "meme_make", json!({"template": "two-rows"})).unwrap();
        let e = call(
            &mut ui,
            "meme_caption_set",
            json!({"box": "nope", "text": "x"}),
        )
        .unwrap_err();
        assert!(e.contains("upper"), "{e}");
        let e = call(&mut ui, "meme_template_save", json!({"name": "!!!"})).unwrap_err();
        assert!(!e.is_empty());
        let e = call(
            &mut ui,
            "meme_template_save",
            json!({"name": "x", "path": "/tmp/x.png"}),
        )
        .unwrap_err();
        assert!(e.contains(".nvp"), "{e}");
    }
}
