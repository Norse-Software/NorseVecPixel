//! The Appearance panel's extra fills and strokes, and the viewing aids of V9, by name.

use nvp_core::{LayerKind, SetVector};
use serde_json::json;

use super::value::parse_color;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::appearanceui::{Op, apply_op};

const APPEARANCE: &[Param] = &[
    Param::req("layer", Ty::Layer, "A shape layer."),
    Param::req(
        "action",
        Ty::Enum(&[
            "list",
            "add_fill",
            "add_stroke",
            "set",
            "remove",
            "move_up",
            "move_down",
            "clear",
        ]),
        "list: show the entries. add_fill / add_stroke: put a new entry on top (colour, width and \
         the other settings below apply to it). set / remove / move_up / move_down: act on the \
         entry numbered \"index\". clear: remove all extra entries.",
    ),
    Param::opt(
        "index",
        Ty::Int { min: 0, max: 15 },
        "The entry's number, counted from 0 at the bottom (the first extra entry, which is drawn \
         right over the shape's own fill and stroke).",
    ),
    Param::opt(
        "color",
        Ty::Str,
        "A colour like #ff8800 (set, add_fill, add_stroke).",
    ),
    Param::opt(
        "width",
        Ty::Num {
            min: 0.0,
            max: 2000.0,
        },
        "Line width of a stroke entry in pixels.",
    ),
    Param::opt(
        "opacity",
        Ty::Num { min: 0.0, max: 1.0 },
        "Opacity of the entry, 0 to 1.",
    ),
    Param::opt("visible", Ty::Bool, "Show or hide the entry."),
    Param::opt(
        "align",
        Ty::Enum(&["centre", "inside", "outside"]),
        "Where a stroke entry lies in relation to the outline.",
    ),
];

const VIEW: &[Param] = &[
    Param::opt(
        "outline",
        Ty::Bool,
        "Outline mode: shapes are drawn as 1 pixel lines of their paths, with no fills.",
    ),
    Param::opt(
        "pixel_preview",
        Ty::Bool,
        "Pixel preview: shapes and text are shown as the pixels they export to, never the sharp \
         enlarged render.",
    ),
    Param::opt(
        "isolate",
        Ty::Layer,
        "Isolate a group: every other layer is dimmed and cannot be picked. Use \"none\" via \
         isolate_exit instead to leave.",
    ),
    Param::opt("isolate_exit", Ty::Bool, "true leaves isolation mode."),
    Param::opt(
        "snap_pixels",
        Ty::Bool,
        "Round the positions of new nodes, shape corners and moves to whole pixels.",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "shape_appearance",
        group: Group::Edit,
        summary: "List, add, change, reorder and remove the extra fills and strokes of a shape.",
        help: "A shape always has its own fill and stroke (shape_set). The Appearance panel can \
               add more of each, drawn over them in order, each with its own colour, opacity, \
               visibility and (strokes) width and alignment. Boolean and pathfinder results keep \
               at most the extra entries of the one shape whose look they take. One undo step. Returns the entries.",
        params: APPEARANCE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_appearance,
    },
    Spec {
        name: "view_vector_aids",
        group: Group::View,
        summary: "Outline mode, pixel preview, isolation mode and pixel snapping for shapes.",
        help: "Viewing aids only: none of them changes the document or can be undone. Only the \
               settings you give change. Returns the current state.",
        params: VIEW,
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: view_vector_aids,
    },
];

fn entries(ui: &Ui, id: nvp_core::LayerId) -> serde_json::Value {
    let list: Vec<_> = ui
        .doc
        .vector(id)
        .map(|d| {
            d.extras
                .iter()
                .enumerate()
                .map(|(i, e)| match &e.kind {
                    nvp_core::ExtraKind::Fill(_) => json!({
                        "index": i, "kind": "fill", "opacity": e.opacity, "visible": e.visible,
                    }),
                    nvp_core::ExtraKind::Stroke(s) => json!({
                        "index": i, "kind": "stroke", "opacity": e.opacity,
                        "visible": e.visible, "width": s.width,
                        "align": s.opts.align.label().to_lowercase(),
                    }),
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "entries": list })
}

fn colour(a: &Args) -> Result<Option<[u8; 4]>, ApiError> {
    a.text("color")
        .map(|t| {
            parse_color(t).ok_or_else(|| ApiError::new("\"color\" must be a colour like #ff8800"))
        })
        .transpose()
}

fn shape_appearance(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let data = ui
        .doc
        .vector(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not a shape layer", id.0)))?;
    let action = a.text("action").unwrap_or("list");
    if action == "list" {
        return Ok(Out::json(entries(ui, id)));
    }
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    let col = colour(a)?;
    let idx = a.int("index").map(|v| v as usize);
    let need_index = || {
        idx.filter(|i| *i < data.extras.len())
            .ok_or_else(|| ApiError::new("\"index\" must name an existing entry (see \"list\")"))
    };
    let mut d = data.clone();
    match action {
        "add_fill" => {
            d = apply_op(&d, &Op::AddFill(col.unwrap_or([0, 0, 0, 255])));
        }
        "add_stroke" => {
            let w = a.num("width").unwrap_or(2.0) as f32;
            d = apply_op(&d, &Op::AddStroke(col.unwrap_or([0, 0, 0, 255]), w));
        }
        "set" | "remove" | "move_up" | "move_down" => {
            let i = need_index()?;
            d = match action {
                "remove" => apply_op(&d, &Op::Remove(i)),
                "move_up" => apply_op(&d, &Op::Up(i)),
                "move_down" => apply_op(&d, &Op::Down(i)),
                _ => d,
            };
            if action == "set" {
                if let Some(c) = col {
                    d = apply_op(&d, &Op::Colour(i, c));
                }
                if let Some(w) = a.num("width") {
                    d = apply_op(&d, &Op::Width(i, w as f32));
                }
                if let Some(v) = a.flag("visible") {
                    d = apply_op(&d, &Op::Visible(i, v));
                }
                if let Some(o) = a.num("opacity") {
                    d = apply_op(&d, &Op::Opacity(i, o as f32));
                }
                if let Some(al) = a.text("align") {
                    let al = match al {
                        "inside" => nvp_core::StrokeAlign::Inside,
                        "outside" => nvp_core::StrokeAlign::Outside,
                        _ => nvp_core::StrokeAlign::Centre,
                    };
                    d = apply_op(&d, &Op::Align(i, al));
                }
            }
        }
        "clear" => d = apply_op(&d, &Op::Clear),
        other => return Err(ApiError::new(format!("unknown action {other}"))),
    }
    // A new entry may carry the optional settings too.
    if matches!(action, "add_fill" | "add_stroke") {
        let i = d.extras.len().saturating_sub(1);
        if d.extras.len() > data.extras.len() {
            if let Some(v) = a.flag("visible") {
                d = apply_op(&d, &Op::Visible(i, v));
            }
            if let Some(o) = a.num("opacity") {
                d = apply_op(&d, &Op::Opacity(i, o as f32));
            }
            if let Some(al) = a.text("align") {
                let al = match al {
                    "inside" => nvp_core::StrokeAlign::Inside,
                    "outside" => nvp_core::StrokeAlign::Outside,
                    _ => nvp_core::StrokeAlign::Centre,
                };
                d = apply_op(&d, &Op::Align(i, al));
            }
        } else {
            return Err(ApiError::new("a shape can have at most 16 extra entries"));
        }
    }
    if d != data {
        let (data, img, t) = ui.prepare_shape(id, &d).map_err(ApiError::new)?;
        ui.api_apply(Box::new(SetVector::edit(
            id,
            "Edit appearance",
            data,
            img,
            t,
        )))?;
    }
    Ok(Out::json(entries(ui, id)))
}

fn view_vector_aids(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if let Some(v) = a.flag("outline") {
        ui.set_outline_view(v);
    }
    if let Some(v) = a.flag("pixel_preview") {
        ui.set_pixel_preview(v);
    }
    if a.flag("isolate_exit") == Some(true) {
        ui.exit_isolation();
    }
    if a.has("isolate") {
        let id = a.layer(ui, "isolate")?;
        if !ui.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Group) {
            return Err(ApiError::new(format!("layer {} is not a group", id.0)));
        }
        ui.enter_isolation(id);
    }
    if let Some(v) = a.flag("snap_pixels") {
        ui.settings.aids.snap.pixels = v;
    }
    Ok(Out::json(json!({
        "outline": ui.outline_view(),
        "pixel_preview": ui.pixel_preview(),
        "isolated": ui.isolated().map(|g| g.0),
        "snap_pixels": ui.settings.aids.snap.pixels,
    })))
}
