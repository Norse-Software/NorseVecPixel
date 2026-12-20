//! Publishing setup: text styles, linked text frames, facing pages and export presets/slices.

use nvp_core::{ExportPreset, OutFormat, ParaFormat, SetFacing, SetStyles, SpanStyle, TextAlign};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "style_list",
        group: Group::Read,
        summary: "List the character and paragraph styles of the document.",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: style_list,
    },
    Spec {
        name: "style_add",
        group: Group::Edit,
        summary: "Add a character or paragraph style.",
        help: "Only the settings you give are part of the style; the rest comes from the \
               style it is based on or from the text. Paragraph styles may also set align, \
               indents, spacing and line spacing. Returns the style id for style_apply.",
        params: &[
            Param::req("kind", Ty::Enum(&["paragraph", "character"]), "Style kind."),
            Param::req("name", Ty::Str, "Name (made unique if taken)."),
            Param::opt(
                "based_on",
                Ty::Int {
                    min: 0,
                    max: 100000,
                },
                "Style id to build on.",
            ),
            Param::opt("font", Ty::Str, "Font family."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 1.0,
                    max: 2000.0,
                },
                "Size in pixels.",
            ),
            Param::opt("bold", Ty::Bool, "Bold."),
            Param::opt("italic", Ty::Bool, "Italic."),
            Param::opt("underline", Ty::Bool, "Underline."),
            Param::opt("color", Ty::Color, "Text colour."),
            Param::opt(
                "align",
                Ty::Enum(&["left", "center", "right"]),
                "Paragraph alignment.",
            ),
            Param::opt(
                "left_indent",
                Ty::Num {
                    min: 0.0,
                    max: 2000.0,
                },
                "Paragraph indent.",
            ),
            Param::opt(
                "first_indent",
                Ty::Num {
                    min: -2000.0,
                    max: 2000.0,
                },
                "First line indent.",
            ),
            Param::opt(
                "space_before",
                Ty::Num {
                    min: 0.0,
                    max: 2000.0,
                },
                "Space before.",
            ),
            Param::opt(
                "space_after",
                Ty::Num {
                    min: 0.0,
                    max: 2000.0,
                },
                "Space after.",
            ),
            Param::opt(
                "line_spacing",
                Ty::Num {
                    min: 0.3,
                    max: 10.0,
                },
                "Line spacing factor.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: style_add,
    },
    Spec {
        name: "style_apply",
        group: Group::Edit,
        summary: "Apply a style to the whole text of a text layer.",
        help: "A paragraph style sets every paragraph; a character style every letter.",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer."),
            Param::req(
                "style",
                Ty::Int {
                    min: 0,
                    max: 100000,
                },
                "Style id from style_list.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: style_apply,
    },
    Spec {
        name: "style_delete",
        group: Group::Edit,
        summary: "Delete a style; text that used it keeps its text but loses the style.",
        help: "",
        params: &[Param::req(
            "style",
            Ty::Int {
                min: 0,
                max: 100000,
            },
            "Style id.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: style_delete,
    },
    Spec {
        name: "text_link",
        group: Group::Edit,
        summary: "Make the text of a frame flow on into an empty fixed frame.",
        help: "Both must be text frames; the target must be empty and not linked yet.",
        params: &[
            Param::req("from", Ty::Layer, "The frame whose text overflows."),
            Param::req("to", Ty::Layer, "The empty frame to continue in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_link,
    },
    Spec {
        name: "text_link_new",
        group: Group::Edit,
        summary: "Make a new frame that the text of a frame flows on into.",
        help: "",
        params: &[
            Param::req("from", Ty::Layer, "The frame whose text overflows."),
            Param::req(
                "rect",
                Ty::Rect,
                "Rectangle [x, y, width, height] of the new frame.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_link_new,
    },
    Spec {
        name: "text_unlink",
        group: Group::Edit,
        summary: "Cut the chain after a frame: the later frames get a story of their own.",
        help: "",
        params: &[Param::req(
            "frame",
            Ty::Layer,
            "The frame after which to cut.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_unlink,
    },
    Spec {
        name: "doc_set_facing",
        group: Group::Edit,
        summary: "Turn facing pages (left and right pages, inside margins) on or off.",
        help: "",
        params: &[Param::req("on", Ty::Bool, "True for facing pages.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_set_facing,
    },
    Spec {
        name: "export_setup_get",
        group: Group::Read,
        summary: "Read the export presets, slices and what is exported by default.",
        help: "Presets and slices are exported by the Export panel (export_run); file_export writes one \
               file directly.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: export_setup_get,
    },
    Spec {
        name: "export_preset_add",
        group: Group::Edit,
        summary: "Add an export preset (format, scale, quality, file name suffix).",
        help: "Returns the preset id. Use export_use to say what is exported with it.",
        params: &[
            Param::req("name", Ty::Str, "Preset name."),
            Param::req(
                "format",
                Ty::Enum(&["png", "jpeg", "webp", "tiff", "svg", "pdf"]),
                "File format.",
            ),
            Param::opt(
                "scale",
                Ty::Num {
                    min: 0.05,
                    max: 16.0,
                },
                "Size factor, default 1.",
            ),
            Param::opt("quality", Ty::Int { min: 1, max: 100 }, "JPEG quality."),
            Param::opt("suffix", Ty::Str, "Added to file names, like @2x."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: export_preset_add,
    },
    Spec {
        name: "export_slice_add",
        group: Group::Edit,
        summary: "Add an export slice (a named rectangle that becomes its own file).",
        help: "Returns the slice id.",
        params: &[
            Param::req("name", Ty::Str, "Slice name."),
            Param::req("rect", Ty::Rect, "Rectangle [x, y, width, height]."),
            Param::opt(
                "presets",
                Ty::Numbers,
                "Preset ids; default the first page preset.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: export_slice_add,
    },
    Spec {
        name: "export_remove",
        group: Group::Edit,
        summary: "Remove an export preset or slice.",
        help: "",
        params: &[
            Param::req("what", Ty::Enum(&["preset", "slice"]), "Which kind."),
            Param::req(
                "id",
                Ty::Int {
                    min: 0,
                    max: 100000,
                },
                "Its id.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: export_remove,
    },
    Spec {
        name: "export_use",
        group: Group::Edit,
        summary: "Choose which presets export the whole picture, every page or selected layers.",
        help: "",
        params: &[
            Param::req(
                "target",
                Ty::Enum(&["whole", "pages", "layers"]),
                "What is exported.",
            ),
            Param::req("presets", Ty::Numbers, "Preset ids (empty list = nothing)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: export_use,
    },
];

fn style_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let s = ui.doc.styles();
    let paras: Vec<_> = s
        .paras
        .iter()
        .map(|p| json!({"id": p.id, "name": p.name, "based_on": p.based_on}))
        .collect();
    let chars: Vec<_> = s
        .chars
        .iter()
        .map(|p| json!({"id": p.id, "name": p.name, "based_on": p.based_on}))
        .collect();
    Ok(Out::json(
        json!({"paragraph_styles": paras, "character_styles": chars}),
    ))
}

fn style_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let look = SpanStyle {
        bold: a.flag("bold"),
        italic: a.flag("italic"),
        underline: a.flag("underline"),
        color: a.color("color"),
        size: a.num("size").map(|v| v as f32),
        family: a.text("font").map(str::to_string),
        ..SpanStyle::default()
    };
    let based = a.int("based_on").map(|v| v as u32);
    let name = a.text("name").unwrap_or("Style").to_string();
    let mut sheet = ui.doc.styles().clone();
    let id = if a.text("kind") == Some("character") {
        sheet.add_char(&name, look, based)
    } else {
        let format = ParaFormat {
            align: a.text("align").map(|t| match t {
                "center" => TextAlign::Center,
                "right" => TextAlign::Right,
                _ => TextAlign::Left,
            }),
            left_indent: a.num("left_indent").map(|v| v as f32),
            first_indent: a.num("first_indent").map(|v| v as f32),
            space_before: a.num("space_before").map(|v| v as f32),
            space_after: a.num("space_after").map(|v| v as f32),
            line_spacing: a.num("line_spacing").map(|v| v as f32),
            ..ParaFormat::default()
        };
        sheet.add_para(&name, format, look, based)
    }
    .ok_or_else(|| ApiError::new("the document has too many styles"))?;
    ui.api_apply(Box::new(SetStyles::new(sheet)))?;
    Ok(Out::json(json!({"style": id})))
}

fn style_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.text(id).is_none() {
        return Err(ApiError::new("that layer is not a text layer"));
    }
    let style = a.int("style").unwrap_or(0) as u32;
    let s = ui.doc.styles();
    if s.char_style(style).is_none() && s.para_style(style).is_none() {
        return Err(ApiError::new(format!(
            "no style {style}; style_list shows them"
        )));
    }
    ui.select_only(id);
    ui.api_run(|ui| ui.apply_style(style))?;
    Ok(Out::ok("applied"))
}

fn style_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let style = a.int("style").unwrap_or(0) as u32;
    let s = ui.doc.styles();
    if s.char_style(style).is_none() && s.para_style(style).is_none() {
        return Err(ApiError::new(format!(
            "no style {style}; style_list shows them"
        )));
    }
    ui.api_run(|ui| ui.delete_style(style))?;
    Ok(Out::ok("deleted"))
}

fn frame_layer(ui: &Ui, a: &Args, name: &str) -> Result<nvp_core::LayerId, ApiError> {
    let id = a.layer(ui, name)?;
    if ui.doc.frame(id).is_none() {
        return Err(ApiError::new(format!("{name} is not a text frame")));
    }
    Ok(id)
}

fn text_link(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let from = frame_layer(ui, a, "from")?;
    let to = frame_layer(ui, a, "to")?;
    ui.api_run(|ui| ui.link_frames(from, to))?;
    Ok(Out::ok("linked"))
}

fn text_link_new(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let from = frame_layer(ui, a, "from")?;
    let r = a
        .rect("rect")
        .ok_or_else(|| ApiError::new("rect is required"))?;
    if r[2] < 1.0 || r[3] < 1.0 {
        return Err(ApiError::new("the frame needs a width and height"));
    }
    let before = ui.doc.walk();
    ui.api_run(|ui| {
        ui.link_new_frame(from, (r[0] as f32, r[1] as f32), (r[2] as f32, r[3] as f32))
    })?;
    let new = ui.doc.walk().into_iter().find(|i| !before.contains(i));
    Ok(Out::json(json!({"layer": new.map(|i| i.0)})))
}

fn text_unlink(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = frame_layer(ui, a, "frame")?;
    ui.api_run(|ui| ui.unlink_next_frame(f))?;
    Ok(Out::ok("unlinked"))
}

fn doc_set_facing(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let on = a.flag("on").unwrap_or(false);
    ui.api_apply(Box::new(SetFacing::new(on)))?;
    Ok(Out::ok("changed"))
}

fn export_setup_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let s = ui.doc.export_setup();
    let presets: Vec<_> = s
        .presets
        .iter()
        .map(|p| {
            json!({"id": p.id, "name": p.name, "format": p.format.label(), "scale": p.scale,
                   "quality": p.jpeg_quality, "suffix": p.suffix})
        })
        .collect();
    let slices: Vec<_> = s
        .slices
        .iter()
        .map(|x| {
            json!({"id": x.id, "name": x.name, "rect": [x.x, x.y, x.width, x.height],
                   "presets": x.presets})
        })
        .collect();
    Ok(Out::json(json!({
        "presets": presets, "slices": slices,
        "whole": s.whole, "pages": s.pages, "layers": s.layers,
        "template": s.template,
    })))
}

fn export_preset_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let format = match a.text("format").unwrap_or("png") {
        "jpeg" => OutFormat::Jpeg,
        "webp" => OutFormat::WebP,
        "tiff" => OutFormat::Tiff,
        "svg" => OutFormat::Svg,
        "pdf" => OutFormat::Pdf,
        _ => OutFormat::Png,
    };
    let mut p = ExportPreset::new(
        0,
        a.text("name").unwrap_or("Preset"),
        format,
        a.num("scale").unwrap_or(1.0) as f32,
        a.text("suffix").unwrap_or(""),
    );
    if let Some(q) = a.int("quality") {
        p.jpeg_quality = q as u8;
    }
    let mut setup = ui.export_edit();
    let id = setup
        .add_preset(p)
        .ok_or_else(|| ApiError::new("too many presets"))?;
    ui.api_run(|ui| ui.export_set(setup, false))?;
    Ok(Out::json(json!({"preset": id})))
}

fn export_slice_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let r = a
        .rect("rect")
        .ok_or_else(|| ApiError::new("rect is required"))?;
    if r[2] < 1.0 || r[3] < 1.0 {
        return Err(ApiError::new("the slice needs a width and height"));
    }
    let mut setup = ui.export_edit();
    let id = setup
        .add_slice(
            a.text("name").unwrap_or("Slice"),
            r[0] as i32,
            r[1] as i32,
            r[2] as u32,
            r[3] as u32,
        )
        .ok_or_else(|| ApiError::new("too many slices"))?;
    if let Some(list) = a.numbers("presets")
        && let Some(s) = setup.slices.iter_mut().find(|s| s.id == id)
    {
        s.presets = list.iter().map(|v| *v as u32).collect();
    }
    ui.api_run(|ui| ui.export_set(setup, false))?;
    Ok(Out::json(json!({"slice": id})))
}

fn export_remove(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    let mut setup = ui.export_edit();
    if a.text("what") == Some("slice") {
        if setup.slice(id).is_none() {
            return Err(ApiError::new(format!("no slice {id}")));
        }
        setup.slices.retain(|s| s.id != id);
    } else {
        if setup.preset(id).is_none() {
            return Err(ApiError::new(format!("no preset {id}")));
        }
        setup.remove_preset(id);
    }
    ui.api_run(|ui| ui.export_set(setup, false))?;
    Ok(Out::ok("removed"))
}

fn export_use(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let list: Vec<u32> = a
        .numbers("presets")
        .unwrap_or_default()
        .iter()
        .map(|v| *v as u32)
        .collect();
    let mut setup = ui.export_edit();
    if let Some(bad) = list.iter().find(|i| setup.preset(**i).is_none()) {
        return Err(ApiError::new(format!(
            "no preset {bad}; export_setup_get shows them"
        )));
    }
    match a.text("target") {
        Some("pages") => setup.pages = list,
        Some("layers") => setup.layers = list,
        _ => setup.whole = list,
    }
    ui.api_run(|ui| ui.export_set(setup, false))?;
    Ok(Out::ok("changed"))
}
