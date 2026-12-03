//! Lining layers up, flipping, guides one by one, snapshot housekeeping and turning the view.

use nvp_core::guides::MAX_GUIDES;
use serde_json::json;

use super::selecting::with_selection;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::{TransformOp, Ui};
use crate::canvas::ViewCmd;
use crate::selection::Align;

const HOW: &[&str] = &[
    "align_left",
    "align_center",
    "align_right",
    "align_top",
    "align_middle",
    "align_bottom",
    "distribute_horizontally",
    "distribute_vertically",
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_arrange",
        group: Group::Edit,
        summary: "Align layers to each other, or spread them out evenly.",
        help: "Align moves every given layer (locked ones stay) to the left, centre, right, top, \
               middle or bottom edge of the box around all of them; a single layer aligns to its \
               artboard or the canvas. Distribute needs three or more layers and makes the gaps \
               between them equal. Layers are moved with their transform, so shapes stay sharp.",
        params: &[
            Param::req("layers", Ty::Layers, "The layers to arrange."),
            Param::req("how", Ty::Enum(HOW), "What to do."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_arrange,
    },
    Spec {
        name: "layer_transform_op",
        group: Group::Edit,
        summary: "Flip a layer or take its transform away.",
        help: "flip_horizontal and flip_vertical mirror the layer about the centre of its \
               content; reset puts the layer back to its own position and size. Rotation and \
               scaling are layer_transform.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req(
                "op",
                Ty::Enum(&["flip_horizontal", "flip_vertical", "reset"]),
                "What to do.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_transform_op,
    },
    Spec {
        name: "guide_list",
        group: Group::Read,
        summary: "List the guide lines.",
        help: "index is the number guide_move and guide_delete use.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: guide_list,
    },
    Spec {
        name: "guide_move",
        group: Group::Edit,
        summary: "Move one guide line.",
        help: "",
        params: &[
            Param::req(
                "index",
                Ty::Int {
                    min: 0,
                    max: MAX_GUIDES as i64,
                },
                "Position in guide_list, starting at 0.",
            ),
            Param::req(
                "position",
                Ty::Num {
                    min: -1_000_000.0,
                    max: 1_000_000.0,
                },
                "New place in canvas pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: guide_move,
    },
    Spec {
        name: "guide_delete",
        group: Group::Edit,
        summary: "Remove one guide line.",
        help: "The guides after it move up one place in guide_list.",
        params: &[Param::req(
            "index",
            Ty::Int {
                min: 0,
                max: MAX_GUIDES as i64,
            },
            "Position in guide_list, starting at 0.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: guide_delete,
    },
    Spec {
        name: "snapshot_rename",
        group: Group::Edit,
        summary: "Give a snapshot another name.",
        help: "Snapshots are not undo steps; the name changes at once.",
        params: &[
            Param::req(
                "id",
                Ty::Int {
                    min: 0,
                    max: 100_000,
                },
                "From snapshot_list.",
            ),
            Param::req("name", Ty::Str, "The new name."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: snapshot_rename,
    },
    Spec {
        name: "snapshot_delete",
        group: Group::Edit,
        summary: "Delete a snapshot.",
        help: "This cannot be undone: the snapshot (a whole copy of the document) is gone.",
        params: &[Param::req(
            "id",
            Ty::Int {
                min: 0,
                max: 100_000,
            },
            "From snapshot_list.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: snapshot_delete,
    },
    Spec {
        name: "view_rotate",
        group: Group::View,
        summary: "Turn the view (the page on the screen, not the document).",
        help: "degrees is the angle clockwise from upright; 0 puts the page upright again. Rulers \
               hide while the view is turned.",
        params: &[Param::req(
            "degrees",
            Ty::Num {
                min: -360.0,
                max: 360.0,
            },
            "Angle of the view, clockwise.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_rotate,
    },
];

fn layer_arrange(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    if ids.is_empty() {
        return Err(ApiError::new("give at least one layer"));
    }
    let how = a.text("how").unwrap_or("align_left");
    with_selection(ui, &ids, |ui| {
        ui.api_run(|ui| match how {
            "align_left" => ui.align_selection(Align::Left),
            "align_center" => ui.align_selection(Align::HCenter),
            "align_right" => ui.align_selection(Align::Right),
            "align_top" => ui.align_selection(Align::Top),
            "align_middle" => ui.align_selection(Align::VCenter),
            "align_bottom" => ui.align_selection(Align::Bottom),
            "distribute_horizontally" => ui.distribute_selection(true),
            _ => ui.distribute_selection(false),
        })
    })?;
    Ok(Out::ok("arranged"))
}

fn layer_transform_op(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let op = match a.text("op") {
        Some("flip_horizontal") => TransformOp::FlipHorizontal,
        Some("flip_vertical") => TransformOp::FlipVertical,
        _ => TransformOp::Reset,
    };
    with_selection(ui, &[id], |ui| ui.api_run(|ui| ui.transform_op(op)))?;
    Ok(Out::ok("done"))
}

fn guide_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let guides: Vec<_> = ui
        .doc
        .guides()
        .iter()
        .enumerate()
        .map(|(i, g)| json!({"index": i, "horizontal": g.horizontal, "position": g.pos}))
        .collect();
    Ok(Out::json(json!({"guides": guides})))
}

fn guide_at(ui: &Ui, a: &Args) -> Result<usize, ApiError> {
    let i = a.int("index").unwrap_or(0) as usize;
    if i >= ui.doc.guides().len() {
        return Err(ApiError::new(format!(
            "there is no guide {i}; guide_list shows {} guide(s)",
            ui.doc.guides().len()
        )));
    }
    Ok(i)
}

fn guide_move(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = guide_at(ui, a)?;
    let pos = a.num("position").unwrap_or(0.0) as f32;
    let mut guides = ui.doc.guides().to_vec();
    guides[i].pos = pos;
    ui.api_run(|ui| ui.set_guides("Move guide", guides))?;
    Ok(Out::ok("moved"))
}

fn guide_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = guide_at(ui, a)?;
    let mut guides = ui.doc.guides().to_vec();
    guides.remove(i);
    ui.api_run(|ui| ui.set_guides("Delete guide", guides))?;
    Ok(Out::ok("deleted"))
}

fn snapshot_id(ui: &Ui, a: &Args) -> Result<u32, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    if !ui.doc.snapshots().iter().any(|s| s.id == id) {
        return Err(ApiError::new(format!(
            "there is no snapshot {id}; snapshot_list shows them"
        )));
    }
    Ok(id)
}

fn snapshot_rename(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = snapshot_id(ui, a)?;
    let name = a.text("name").unwrap_or("").trim();
    if name.is_empty() || name.chars().any(char::is_control) || name.chars().count() > 200 {
        return Err(ApiError::new(
            "a name is 1 to 200 characters without control characters",
        ));
    }
    ui.doc.rename_snapshot(id, name);
    Ok(Out::ok("renamed"))
}

fn snapshot_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = snapshot_id(ui, a)?;
    ui.doc.remove_snapshot(id);
    Ok(Out::ok("deleted"))
}

fn view_rotate(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let deg = a.num("degrees").unwrap_or(0.0) as f32;
    ui.view.pending = Some(if deg == 0.0 {
        ViewCmd::ResetRotation
    } else {
        ViewCmd::RotateBy(deg.to_radians() - ui.view.rotation)
    });
    Ok(Out::ok("turned"))
}
