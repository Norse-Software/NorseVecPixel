//! The document as a whole: its size and depth, flattening, flipping, artboards, guides,
//! snapshots, and turning special layers into plain ones. These are the program's own
//! operations, run through `Ui::api_run`.

use nvp_core::{ConvertDepth, Depth, LayerId, Resampler, ResizeTo};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::crop::CropBox;

const LAYER: Param = Param::req("layer", Ty::Layer, "The layer.");

pub static SPECS: &[Spec] = &[
    Spec {
        name: "doc_crop",
        group: Group::Edit,
        summary: "Crop the canvas to a rectangle (or make it bigger).",
        help: "The rectangle is in canvas pixels and may reach outside the canvas to add empty \
               space. Layers are cut to the new canvas; text and shapes stay editable.",
        params: &[Param::req(
            "rect",
            Ty::Rect,
            "Rectangle [x, y, width, height] in canvas pixels.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: doc_crop,
    },
    Spec {
        name: "doc_resize",
        group: Group::Edit,
        summary: "Resize the whole picture (all layers are flattened into one).",
        help: "Give one of: width, height, long_side, percent, or width and height together \
               (exact). Resampling is how pixels are mixed. This flattens the document; undo \
               brings the layers back.",
        params: &[
            Param::opt("width", Ty::Int { min: 1, max: 16384 }, "New width."),
            Param::opt("height", Ty::Int { min: 1, max: 16384 }, "New height."),
            Param::opt(
                "long_side",
                Ty::Int { min: 1, max: 16384 },
                "New length of the longer side.",
            ),
            Param::opt(
                "percent",
                Ty::Num {
                    min: 1.0,
                    max: 1000.0,
                },
                "Scale in percent.",
            ),
            Param::opt(
                "resampling",
                Ty::Enum(&["auto", "nearest", "bilinear", "bicubic", "lanczos"]),
                "Default auto.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: doc_resize,
    },
    Spec {
        name: "doc_flatten",
        group: Group::Edit,
        summary: "Flatten all visible layers into one pixel layer.",
        help: "Undo brings the layers back.",
        params: &[],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: doc_flatten,
    },
    Spec {
        name: "doc_flip",
        group: Group::Edit,
        summary: "Mirror the whole picture.",
        help: "",
        params: &[Param::req(
            "horizontal",
            Ty::Bool,
            "true = left-right, false = top-bottom.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_flip,
    },
    Spec {
        name: "doc_set_depth",
        group: Group::Edit,
        summary: "Change the bits per channel of the document: 8, 16 or 32 (float).",
        help: "Going up loses nothing; going down rounds (32-bit values above white are lost).",
        params: &[Param::req(
            "bits",
            Ty::Int { min: 8, max: 32 },
            "8, 16 or 32.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_set_depth,
    },
    Spec {
        name: "layer_rasterise",
        group: Group::Edit,
        summary: "Turn a text, shape, table or picture-frame layer into plain pixels.",
        help: "The layer can no longer be edited as text or shape (undo brings it back).",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_rasterise,
    },
    Spec {
        name: "layer_text_to_shape",
        group: Group::Edit,
        summary: "Turn a text layer into editable curves (a shape layer).",
        help: "",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_text_to_shape,
    },
    Spec {
        name: "artboard_list",
        group: Group::Read,
        summary: "The artboards (pages) of the document.",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: artboard_list,
    },
    Spec {
        name: "artboard_add",
        group: Group::Edit,
        summary: "Add an artboard (page).",
        help: "Without x and y it goes to the right of the others. The canvas grows to hold it.",
        params: &[
            Param::req("width", Ty::Int { min: 1, max: 30000 }, "Width in pixels."),
            Param::req(
                "height",
                Ty::Int { min: 1, max: 30000 },
                "Height in pixels.",
            ),
            Param::opt(
                "x",
                Ty::Int {
                    min: -30000,
                    max: 30000,
                },
                "Left edge on the canvas, in pixels.",
            ),
            Param::opt(
                "y",
                Ty::Int {
                    min: -30000,
                    max: 30000,
                },
                "Top edge on the canvas, in pixels.",
            ),
            Param::opt("name", Ty::Str, "Default Artboard n."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: artboard_add,
    },
    Spec {
        name: "artboard_set",
        group: Group::Edit,
        summary: "Move, resize or rename an artboard.",
        help: "index is the number from artboard_list. With move_content the layers inside it \
               move along.",
        params: &[
            Param::req(
                "index",
                Ty::Int { min: 0, max: 1000 },
                "Position in artboard_list, starting at 0.",
            ),
            Param::opt(
                "x",
                Ty::Int {
                    min: -30000,
                    max: 30000,
                },
                "Left edge on the canvas, in pixels.",
            ),
            Param::opt(
                "y",
                Ty::Int {
                    min: -30000,
                    max: 30000,
                },
                "Top edge on the canvas, in pixels.",
            ),
            Param::opt("width", Ty::Int { min: 1, max: 30000 }, "Width in pixels."),
            Param::opt(
                "height",
                Ty::Int { min: 1, max: 30000 },
                "Height in pixels.",
            ),
            Param::opt("name", Ty::Str, "Name shown in the Pages panel."),
            Param::opt("move_content", Ty::Bool, "Default true."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: artboard_set,
    },
    Spec {
        name: "artboard_delete",
        group: Group::Edit,
        summary: "Delete an artboard (its layers stay).",
        help: "",
        params: &[Param::req(
            "index",
            Ty::Int { min: 0, max: 1000 },
            "Position in artboard_list, starting at 0.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: artboard_delete,
    },
    Spec {
        name: "guide_add",
        group: Group::Edit,
        summary: "Add a guide line.",
        help: "Guides help the person line things up; they do not print.",
        params: &[
            Param::req(
                "horizontal",
                Ty::Bool,
                "true = a horizontal line at y = position.",
            ),
            Param::req(
                "position",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: guide_add,
    },
    Spec {
        name: "guide_clear",
        group: Group::Edit,
        summary: "Remove all guides.",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: guide_clear,
    },
    Spec {
        name: "snapshot_list",
        group: Group::Read,
        summary: "The snapshots saved in the document.",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: snapshot_list,
    },
    Spec {
        name: "snapshot_add",
        group: Group::Edit,
        summary: "Save a snapshot of the document as it is now (so you can come back to it).",
        help: "Snapshots are kept in the file. Returns its id.",
        params: &[Param::opt("name", Ty::Str, "Default \"Snapshot\".")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: snapshot_add,
    },
    Spec {
        name: "snapshot_restore",
        group: Group::Edit,
        summary: "Bring a snapshot back (one undo step).",
        help: "",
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
        handler: snapshot_restore,
    },
];

fn sized(rect: [f64; 4]) -> Result<CropBox, ApiError> {
    let [x, y, w, h] = rect;
    if w < 1.0 || h < 1.0 || w > 30_000.0 || h > 30_000.0 || x.abs() > 1e6 || y.abs() > 1e6 {
        return Err(ApiError::new(
            "the rectangle must be 1 to 30000 pixels wide and high",
        ));
    }
    Ok(CropBox {
        x0: x.round() as i32,
        y0: y.round() as i32,
        x1: (x + w).round() as i32,
        y1: (y + h).round() as i32,
    })
}

fn doc_crop(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let b = sized(a.rect("rect").unwrap_or([0.0; 4]))?;
    ui.api_run(|ui| ui.crop_canvas(b))?;
    let (w, h) = ui.doc.canvas_size();
    Ok(Out::json(json!({"ok": true, "canvas": [w, h]})))
}

fn doc_resize(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let to = match (
        a.int("width"),
        a.int("height"),
        a.int("long_side"),
        a.num("percent"),
    ) {
        (Some(w), Some(h), None, None) => ResizeTo::Exact(w as u32, h as u32),
        (Some(w), None, None, None) => ResizeTo::Width(w as u32),
        (None, Some(h), None, None) => ResizeTo::Height(h as u32),
        (None, None, Some(l), None) => ResizeTo::LongSide(l as u32),
        (None, None, None, Some(p)) => ResizeTo::Percent(p as f32),
        _ => {
            return Err(ApiError::new(
                "give width and/or height, or long_side, or percent (one way of saying the size)",
            ));
        }
    };
    let how = match a.text("resampling").unwrap_or("auto") {
        "nearest" => Resampler::Nearest,
        "bilinear" => Resampler::Bilinear,
        "bicubic" => Resampler::Bicubic,
        "lanczos" => Resampler::Lanczos,
        _ => Resampler::Auto,
    };
    ui.api_run(|ui| ui.resize_image(to, how))?;
    let (w, h) = ui.doc.canvas_size();
    Ok(Out::json(json!({"ok": true, "canvas": [w, h]})))
}

fn doc_flatten(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    ui.api_run(Ui::flatten_image)?;
    Ok(Out::ok("flattened"))
}

fn doc_flip(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let h = a.flag("horizontal").unwrap_or(true);
    ui.api_run(|ui| ui.flip_image(h))?;
    Ok(Out::ok("flipped"))
}

fn doc_set_depth(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let depth = match a.int("bits").unwrap_or(8) {
        8 => Depth::U8,
        16 => Depth::U16,
        32 => Depth::F32,
        other => {
            return Err(ApiError::new(format!(
                "{other} bits is not offered: use 8, 16 or 32"
            )));
        }
    };
    if ui.doc.depth() == depth {
        return Err(ApiError::new("the document has that depth already"));
    }
    ui.api_apply(Box::new(ConvertDepth::to(depth)))?;
    Ok(Out::ok("converted"))
}

fn layer_rasterise(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let done = if ui.doc.text(id).is_some() {
        let mut ok = false;
        ui.api_run(|ui| ok = ui.rasterise_text(id))?;
        ok
    } else if ui.doc.vector(id).is_some() {
        let mut ok = false;
        ui.api_run(|ui| ok = ui.rasterise_vector(id))?;
        ok
    } else if ui.doc.table(id).is_some() {
        let mut ok = false;
        ui.api_run(|ui| ok = ui.rasterise_table(id))?;
        ok
    } else if ui.doc.imageframe(id).is_some() {
        let mut ok = false;
        ui.api_run(|ui| ok = ui.rasterise_image_frame(id))?;
        ok
    } else {
        return Err(ApiError::new(format!(
            "layer {} is plain pixels already (only text, shape, table and picture-frame layers are rasterised)",
            id.0
        )));
    };
    if !done {
        return Err(ApiError::new("the layer could not be rasterised"));
    }
    Ok(Out::ok("rasterised"))
}

fn layer_text_to_shape(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id: LayerId = a.layer(ui, "layer")?;
    if ui.doc.text(id).is_none() {
        return Err(ApiError::new(format!("layer {} is not a text layer", id.0)));
    }
    let mut ok = false;
    ui.api_run(|ui| ok = ui.text_to_shape(id))?;
    if !ok {
        return Err(ApiError::new("the text could not be turned into shapes"));
    }
    Ok(Out::ok("converted"))
}

fn artboard_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .doc
        .artboards()
        .iter()
        .enumerate()
        .map(|(i, a)| json!({"index": i, "name": a.name, "x": a.x, "y": a.y, "width": a.width, "height": a.height}))
        .collect();
    Ok(Out::json(
        json!({"artboards": list, "note": "no artboards means the whole canvas is the one page"}),
    ))
}

fn artboard_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (w, h) = (
        a.int("width").unwrap_or(1) as u32,
        a.int("height").unwrap_or(1) as u32,
    );
    if ui.doc.artboards().len() >= nvp_core::artboards::MAX_ARTBOARDS {
        return Err(ApiError::new(
            "the document has the most artboards it can have",
        ));
    }
    ui.api_run(|ui| {
        if a.has("x") || a.has("y") {
            ui.add_artboard_at((
                a.int("x").unwrap_or(0) as i32,
                a.int("y").unwrap_or(0) as i32,
                w,
                h,
            ));
        } else {
            ui.add_artboard(w, h);
        }
    })?;
    let index = ui.doc.artboards().len().saturating_sub(1);
    if let Some(name) = a.text("name") {
        ui.api_run(|ui| ui.rename_artboard(index, name))?;
    }
    Ok(Out::json(json!({"ok": true, "index": index})))
}

fn artboard_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let index = a.int("index").unwrap_or(0) as usize;
    let cur = ui.doc.artboards().get(index).cloned().ok_or_else(|| {
        ApiError::new(format!(
            "there is no artboard {index}; artboard_list shows them"
        ))
    })?;
    let frame = (
        a.int("x").map_or(cur.x, |v| v as i32),
        a.int("y").map_or(cur.y, |v| v as i32),
        a.int("width").map_or(cur.width, |v| v as u32),
        a.int("height").map_or(cur.height, |v| v as u32),
    );
    let with = a.flag("move_content").unwrap_or(true);
    ui.api_run(|ui| ui.set_artboard_frame(index, frame, with))?;
    if let Some(name) = a.text("name") {
        ui.api_run(|ui| ui.rename_artboard(index, name))?;
    }
    Ok(Out::ok("changed"))
}

fn artboard_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let index = a.int("index").unwrap_or(0) as usize;
    if index >= ui.doc.artboards().len() {
        return Err(ApiError::new(format!(
            "there is no artboard {index}; artboard_list shows them"
        )));
    }
    ui.api_run(|ui| ui.delete_artboard(index))?;
    Ok(Out::ok("deleted"))
}

fn guide_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (h, p) = (
        a.flag("horizontal").unwrap_or(true),
        a.num("position").unwrap_or(0.0) as f32,
    );
    if ui.doc.guides().len() >= nvp_core::guides::MAX_GUIDES {
        return Err(ApiError::new(
            "the document has the most guides it can have",
        ));
    }
    ui.api_run(|ui| ui.add_guide(h, p))?;
    Ok(Out::ok("added"))
}

fn guide_clear(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    ui.api_run(Ui::clear_guides)?;
    Ok(Out::ok("cleared"))
}

fn snapshot_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .doc
        .snapshots()
        .iter()
        .map(|s| json!({"id": s.id, "name": s.name}))
        .collect();
    Ok(Out::json(json!({"snapshots": list})))
}

fn snapshot_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("Snapshot").to_string();
    let before = ui.doc.snapshots().len();
    // The program answers with a message either way; the count below tells which.
    let _ = ui.api_run(|ui| ui.take_snapshot(&name));
    ui.message = None;
    // A snapshot is not an undo step, but it is a change of the document.
    let id = ui.doc.snapshots().last().map(|s| s.id);
    if ui.doc.snapshots().len() == before {
        return Err(ApiError::new("the snapshot was not made"));
    }
    Ok(Out::json(json!({"ok": true, "id": id})))
}

fn snapshot_restore(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    if !ui.doc.snapshots().iter().any(|s| s.id == id) {
        return Err(ApiError::new(format!(
            "there is no snapshot {id}; snapshot_list shows them"
        )));
    }
    ui.api_run(|ui| ui.restore_snapshot(id))?;
    Ok(Out::ok("restored"))
}
