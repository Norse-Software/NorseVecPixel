//! Text layers: adding and changing text, and listing the fonts.

use nvp_core::text::TextAlign;
use nvp_core::{
    AddTextLayer, Command, FrameData, LayerId, SetText, TextData, TiledImage, Transform,
};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LOOK: [Param; 18] = [
    Param::opt(
        "font",
        Ty::Str,
        "A font family name from font_list (default sans-serif).",
    ),
    Param::opt(
        "size",
        Ty::Num {
            min: 1.0,
            max: 2000.0,
        },
        "Font size in pixels.",
    ),
    Param::opt("color", Ty::Color, "Text colour, default black."),
    Param::opt("bold", Ty::Bool, "Bold face."),
    Param::opt("italic", Ty::Bool, "Italic face."),
    Param::opt(
        "align",
        Ty::Enum(&["left", "center", "right"]),
        "Alignment inside the box.",
    ),
    Param::opt(
        "width",
        Ty::Num {
            min: 1.0,
            max: 100_000.0,
        },
        "Wrap lines at this width in pixels (default: only at line breaks).",
    ),
    Param::opt(
        "line_spacing",
        Ty::Num { min: 0.3, max: 5.0 },
        "Multiple of the normal line height.",
    ),
    Param::opt(
        "letter_spacing",
        Ty::Num {
            min: -50.0,
            max: 200.0,
        },
        "Extra space after each letter in pixels.",
    ),
    Param::opt(
        "outline",
        Ty::Bool,
        "Draw an outline round the letters (new text has none).",
    ),
    Param::opt(
        "outline_width",
        Ty::Num {
            min: 0.5,
            max: 200.0,
        },
        "Outline width in pixels (turns the outline on).",
    ),
    Param::opt(
        "outline_color",
        Ty::Color,
        "Outline colour (turns the outline on), default white.",
    ),
    Param::opt(
        "shadow",
        Ty::Bool,
        "Draw a shadow behind the letters (new text has none).",
    ),
    Param::opt(
        "shadow_angle",
        Ty::Num {
            min: -360.0,
            max: 720.0,
        },
        "Direction the shadow falls in degrees: 0 right, 90 down, 180 left, 270 up \
         (turns the shadow on).",
    ),
    Param::opt(
        "shadow_distance",
        Ty::Num {
            min: 0.0,
            max: 500.0,
        },
        "How far the shadow is moved from the letters, in pixels (turns the shadow on).",
    ),
    Param::opt(
        "shadow_blur",
        Ty::Num {
            min: 0.0,
            max: 200.0,
        },
        "Blur radius of the shadow in pixels (turns the shadow on).",
    ),
    Param::opt(
        "shadow_opacity",
        Ty::Num { min: 0.0, max: 1.0 },
        "Shadow opacity from 0 to 1 (the alpha of its colour; turns the shadow on).",
    ),
    Param::opt(
        "shadow_color",
        Ty::Color,
        "Shadow colour (turns the shadow on); its alpha is the opacity unless \
         shadow_opacity is given.",
    ),
];

macro_rules! cat {
    ($first:expr $(, $rest:expr)*) => {{
        const FIRST: &[Param] = &$first;
        const N: usize = FIRST.len() $(+ $rest.len())*;
        const OUT: [Param; N] = {
            let mut out = [FIRST[0]; N];
            let mut i = 0;
            let mut k = 0;
            while k < FIRST.len() {
                out[i] = FIRST[k];
                i += 1;
                k += 1;
            }
            $(
                let mut k = 0;
                while k < $rest.len() {
                    out[i] = $rest[k];
                    i += 1;
                    k += 1;
                }
            )*
            out
        };
        &OUT as &[Param]
    }};
}

const TEXT_ADD: &[Param] = cat!(
    [
        Param::req("text", Ty::Str, "The text; \\n makes a new line."),
        Param::opt(
            "x",
            Ty::Num {
                min: -1e6,
                max: 1e6
            },
            "Canvas x of the top-left corner of the text, default 0."
        ),
        Param::opt(
            "y",
            Ty::Num {
                min: -1e6,
                max: 1e6
            },
            "Canvas y, default 0."
        ),
        Param::opt(
            "name",
            Ty::Str,
            "Layer name, default the start of the text."
        ),
        Param::opt("parent", Ty::Layer, "A group to put it in.")
    ],
    LOOK
);
const TEXT_SET: &[Param] = cat!(
    [
        Param::req("layer", Ty::Layer, "A text layer."),
        Param::opt("text", Ty::Str, "New text.")
    ],
    LOOK
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "font_list",
        group: Group::Read,
        summary: "The fonts installed on this computer.",
        help: "Use a name as \"font\" in text_add and text_set. Filter with search.",
        params: &[Param::opt(
            "search",
            Ty::Str,
            "Only names containing this (any case).",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: font_list,
    },
    Spec {
        name: "text_add",
        group: Group::Edit,
        summary: "Add a text layer.",
        help: "The text stays editable (text_set) and sharp at any zoom. Returns its id and \
               its bounds, so you can place other things next to it.",
        params: TEXT_ADD,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_add,
    },
    Spec {
        name: "text_set",
        group: Group::Edit,
        summary: "Change the text or the look of a text layer.",
        help: "Only the settings you give change.",
        params: TEXT_SET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_set,
    },
];

fn font_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let lib = ui
        .fonts
        .get()
        .ok_or_else(|| ApiError::new("the fonts are still being loaded: try again in a moment"))?;
    let search = a.text("search").map(str::to_lowercase);
    let names: Vec<&String> = lib
        .families()
        .iter()
        .filter(|f| {
            search
                .as_ref()
                .is_none_or(|s| f.to_lowercase().contains(s.as_str()))
        })
        .take(300)
        .collect();
    Ok(Out::json(json!({"fonts": names, "count": names.len()})))
}

/// Puts the settings given onto `data`.
fn apply_look(ui: &Ui, data: &mut TextData, a: &Args) -> Result<(), ApiError> {
    if let Some(f) = a.text("font") {
        if let Some(lib) = ui.fonts.get()
            && !lib.has_family(f)
        {
            return Err(ApiError::new(format!(
                "there is no font \"{f}\"; font_list shows the installed ones"
            )));
        }
        data.family = f.to_string();
    }
    if let Some(v) = a.num("size") {
        data.size = v as f32;
    }
    if let Some(c) = a.color("color") {
        data.color = c;
    }
    if let Some(v) = a.flag("bold") {
        data.bold = v;
    }
    if let Some(v) = a.flag("italic") {
        data.italic = v;
    }
    if let Some(al) = a.text("align") {
        data.align = match al {
            "center" => TextAlign::Center,
            "right" => TextAlign::Right,
            _ => TextAlign::Left,
        };
    }
    if let Some(v) = a.num("width") {
        data.box_width = Some(v as f32);
    }
    if let Some(v) = a.num("line_spacing") {
        data.line_spacing = v as f32;
    }
    if let Some(v) = a.num("letter_spacing") {
        data.letter_spacing = v as f32;
    }
    apply_effects(data, a);
    Ok(())
}

/// The outline and shadow settings given. A setting of an effect turns it on; `outline` /
/// `shadow` false turns it off. The shadow keeps its stored offset unless the angle or the
/// distance is given.
fn apply_effects(data: &mut TextData, a: &Args) {
    let outline_set = ["outline_width", "outline_color"].iter().any(|n| a.has(n));
    if a.flag("outline") == Some(false) {
        data.outline = None;
    } else if a.flag("outline") == Some(true) || outline_set {
        let o = data.outline.get_or_insert(nvp_core::TextOutline {
            width: (data.size / 12.0).max(2.0).round(),
            color: [255, 255, 255, 255],
        });
        if let Some(w) = a.num("outline_width") {
            o.width = w as f32;
        }
        if let Some(c) = a.color("outline_color") {
            o.color = c;
        }
    }
    let shadow_set = [
        "shadow_angle",
        "shadow_distance",
        "shadow_blur",
        "shadow_opacity",
        "shadow_color",
    ]
    .iter()
    .any(|n| a.has(n));
    if a.flag("shadow") == Some(false) {
        data.shadow = None;
    } else if a.flag("shadow") == Some(true) || shadow_set {
        let d = (data.size / 14.0).max(2.0).round();
        let s = data.shadow.get_or_insert(nvp_core::TextShadow {
            dx: d,
            dy: d,
            blur: d,
            color: [0, 0, 0, 170],
        });
        if a.has("shadow_angle") || a.has("shadow_distance") {
            let (angle, dist) = crate::anglewheel::polar(s.dx, s.dy, 45.0);
            let angle = a.num("shadow_angle").map_or(angle, |v| v as f32);
            let dist = a.num("shadow_distance").map_or(dist, |v| v as f32);
            (s.dx, s.dy) = crate::anglewheel::offset(angle, dist);
        }
        if let Some(v) = a.num("shadow_blur") {
            s.blur = v as f32;
        }
        if let Some(c) = a.color("shadow_color") {
            s.color = c;
        }
        if let Some(v) = a.num("shadow_opacity") {
            s.color[3] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

fn picture(ui: &Ui, data: &TextData, frame: &FrameData) -> Result<TiledImage, ApiError> {
    let lib = ui
        .fonts
        .get()
        .ok_or_else(|| ApiError::new("the fonts are still being loaded: try again in a moment"))?;
    let r = nvp_text::render_in(lib, &data.resolved(ui.doc.styles()), Some(frame))
        .map_err(|e| ApiError::new(format!("the text cannot be drawn: {e}")))?;
    let mut img = TiledImage::new(r.width, r.height);
    img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
    Ok(img)
}

fn check_text(t: &str) -> Result<(), ApiError> {
    if t.chars().count() > nvp_core::text::MAX_TEXT_CHARS {
        return Err(ApiError::new(format!(
            "the text is longer than {} characters",
            nvp_core::text::MAX_TEXT_CHARS
        )));
    }
    Ok(())
}

fn text_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let text = a.text("text").unwrap_or("");
    check_text(text)?;
    let mut data = TextData {
        text: text.to_string(),
        ..ui.text_defaults.clone()
    };
    data.origin = (0.0, 0.0);
    data.color = [0, 0, 0, 255];
    // New text is plain unless effects are asked for.
    data.outline = None;
    data.shadow = None;
    apply_look(ui, &mut data, a)?;
    data.sanitize();
    let frame = FrameData::default();
    let img = picture(ui, &data, &frame)?;
    let pad = nvp_text::padding(&data) as f32;
    let (x, y) = (
        a.num("x").unwrap_or(0.0) as f32,
        a.num("y").unwrap_or(0.0) as f32,
    );
    let parent = if a.has("parent") {
        let g = a.layer(ui, "parent")?;
        if !ui.doc.layer(g).is_some_and(|l| l.kind.is_container()) {
            return Err(ApiError::new(format!("layer {} is not a group", g.0)));
        }
        Some(g)
    } else {
        None
    };
    // Without a name of its own the layer is named after its words and follows them.
    let name = a.text("name").map(str::trim).filter(|n| !n.is_empty());
    let cmd = AddTextLayer::new(name.unwrap_or("Text"), parent, data, img);
    let cmd = if name.is_some() {
        cmd
    } else {
        cmd.named_from_text()
    };
    let mut cmd = cmd.frame(frame).at(Transform::translate(x - pad, y - pad));
    cmd.apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let id = cmd.id();
    ui.api_record(Box::new(cmd));
    if let Some(id) = id {
        ui.select_only(id);
    }
    Ok(Out::json(json!({
        "ok": true,
        "layer": id.map(|i| i.0),
        "bounds": id.and_then(|i| ui.doc.canvas_bounds(i)).map(|b| json!([b.x0.round(), b.y0.round(), (b.x1 - b.x0).round(), (b.y1 - b.y0).round()])),
    })))
}

pub(super) fn text_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id: LayerId = a.layer(ui, "layer")?;
    let (frame, mut data) = ui
        .doc
        .text_part(id)
        .ok_or_else(|| ApiError::new(format!("layer {} is not a text layer", id.0)))?;
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    if let Some(t) = a.text("text") {
        check_text(t)?;
        data.replace_range(0..data.text.len(), t);
    }
    let old_pad = nvp_text::padding(&data) as f32;
    apply_look(ui, &mut data, a)?;
    data.sanitize();
    if ui.doc.chain_of(id).len() > 1 {
        // A linked frame: the story is drawn through every frame of the chain.
        ui.api_run(|ui| ui.apply_text_data(id, data, "Edit text"))?;
        return Ok(Out::json(
            json!({"ok": true, "bounds": ui.doc.canvas_bounds(id).map(|b| json!([b.x0.round(), b.y0.round(), (b.x1 - b.x0).round(), (b.y1 - b.y0).round()]))}),
        ));
    }
    let img = picture(ui, &data, &frame)?;
    // Keep the letters where they are when the room for outline and shadow changes.
    let delta = old_pad - nvp_text::padding(&data) as f32;
    let transform = Transform::translate(delta, delta).then(
        ui.doc
            .layer(id)
            .map_or(Transform::IDENTITY, |l| l.transform),
    );
    ui.api_apply(Box::new(SetText::edit(id, data, img, transform)))?;
    Ok(Out::json(
        json!({"ok": true, "bounds": ui.doc.canvas_bounds(id).map(|b| json!([b.x0.round(), b.y0.round(), (b.x1 - b.x0).round(), (b.y1 - b.y0).round()]))}),
    ))
}
