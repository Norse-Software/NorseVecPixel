//! Text on a path and text in a shape.

use nvp_core::{LayerId, PathAlign, PathSide};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::textpathui::PathOptions;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "text_attach_path",
        group: Group::Edit,
        summary: "Run a text layer along the outline of a shape layer.",
        help: "The letters follow the shape's longest line; a path that is too short for the \
               text hides the letters that do not fit (text_describe-style overflow is \
               reported as overflow: true). The text keeps a copy of the outline and follows \
               the shape when it is moved or edited. The text layer is placed to fit the \
               shape, so a rotation or scale of the text layer itself is dropped. Giving the \
               command again for a text that already runs along a path changes its settings. \
               Needs an unlocked text layer that is not linked to other frames.",
        params: &[
            Param::req("layer", Ty::Layer, "The text layer."),
            Param::req("shape", Ty::Layer, "The shape layer to run along."),
            Param::opt(
                "offset",
                Ty::Num {
                    min: -1.0,
                    max: 2.0,
                },
                "Where along the path the text sits, as a fraction of its length (0 = the \
                 beginning, 0.5 = the middle).",
            ),
            Param::opt(
                "side",
                Ty::Enum(&["above", "below"]),
                "above: the letters stand on the path; below: they hang under it.",
            ),
            Param::opt(
                "align",
                Ty::Enum(&["start", "centre", "end"]),
                "What the offset refers to: the start, the middle or the end of the text.",
            ),
            Param::opt(
                "spacing",
                Ty::Num {
                    min: -50.0,
                    max: 500.0,
                },
                "Extra space after every letter, in pixels.",
            ),
            Param::opt("flip", Ty::Bool, "Run along the path backwards."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_attach_path,
    },
    Spec {
        name: "text_detach_path",
        group: Group::Edit,
        summary: "Let a text that runs along a path go straight again.",
        help: "The text keeps its place on the page. One undo step.",
        params: &[Param::req("layer", Ty::Layer, "The text layer.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_detach_path,
    },
    Spec {
        name: "text_fit_shape",
        group: Group::Edit,
        summary: "Pour a text layer into the inside of a closed shape.",
        help: "The text frame takes the box of the shape and the lines are laid out in the \
               space inside its outline; what does not fit is not shown (overflow: true). The \
               text keeps a copy of the outline and follows the shape when it is moved or \
               edited. Use release: true to let the text fill its whole frame again.",
        params: &[
            Param::req("layer", Ty::Layer, "The text layer."),
            Param::opt(
                "shape",
                Ty::Layer,
                "The shape layer to pour the text into (needed unless release is true).",
            ),
            Param::opt(
                "release",
                Ty::Bool,
                "true: stop using a shape and fill the frame again.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_fit_shape,
    },
];

fn overflow(ui: &Ui, id: LayerId) -> bool {
    let Some((frame, data)) = ui.doc.text_part(id) else {
        return false;
    };
    let Some(lib) = ui.fonts.get() else {
        return false;
    };
    nvp_text::render_in(lib, &ui.doc.rendered_text(id, &data), Some(&frame))
        .map(|r| r.overflow)
        .unwrap_or(false)
}

fn report(ui: &Ui, id: LayerId) -> Out {
    Out::json(json!({
        "ok": true,
        "layer": id.0,
        "overflow": overflow(ui, id),
        "bounds": ui.doc.canvas_bounds(id).map(|b| json!([b.x0.round(), b.y0.round(), (b.x1 - b.x0).round(), (b.y1 - b.y0).round()])),
    }))
}

/// Runs one of the text-path methods as an agent step; its error text becomes the error.
fn run(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> Result<(), String>) -> Result<(), ApiError> {
    let mut result = Ok(());
    ui.api_run(|ui| result = f(ui))?;
    result.map_err(ApiError::new)
}

fn text_layer(ui: &Ui, a: &Args, key: &str) -> Result<LayerId, ApiError> {
    let id = a.layer(ui, key)?;
    if ui.doc.text(id).is_none() {
        return Err(ApiError::new(format!("layer {} is not a text layer", id.0)));
    }
    Ok(id)
}

fn text_attach_path(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = text_layer(ui, a, "layer")?;
    let shape = a.layer(ui, "shape")?;
    let opts = PathOptions {
        start: a.num("offset").map(|v| v as f32),
        side: a.text("side").map(|s| match s {
            "below" => PathSide::Below,
            _ => PathSide::Above,
        }),
        align: a.text("align").map(|s| match s {
            "centre" => PathAlign::Centre,
            "end" => PathAlign::End,
            _ => PathAlign::Start,
        }),
        spacing: a.num("spacing").map(|v| v as f32),
        flip: a.flag("flip"),
    };
    run(ui, |ui| ui.attach_text_path(id, shape, opts))?;
    Ok(report(ui, id))
}

fn text_detach_path(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = text_layer(ui, a, "layer")?;
    run(ui, |ui| ui.detach_text_path(id))?;
    Ok(report(ui, id))
}

fn text_fit_shape(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = text_layer(ui, a, "layer")?;
    if a.flag("release") == Some(true) {
        run(ui, |ui| ui.release_text_shape(id))?;
    } else {
        if !a.has("shape") {
            return Err(ApiError::new(
                "give a shape layer to pour the text into, or release: true",
            ));
        }
        let shape = a.layer(ui, "shape")?;
        run(ui, |ui| ui.fit_text_to_shape(id, shape))?;
    }
    Ok(report(ui, id))
}
