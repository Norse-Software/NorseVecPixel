//! More whole-object commands: ungroup, apply a mask or transform, combine shapes, warp, text
//! wrap, document information and colour mode.

use nvp_core::{
    ColorMode, ColorSetup, DocInfo, Intent, LayerKind, SetColour, SetInfo, SetWarp, SetWrap,
    TextWrap, Warp, WarpKind,
};
use nvp_vector::BoolOp;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::vectorui::CombineOp;

const LAYER: Param = Param::req("layer", Ty::Layer, "The layer.");

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_ungroup",
        group: Group::Edit,
        summary: "Dissolve a group; its layers stay where they are.",
        help: "Refused for a group with its own opacity, blend mode or mask (the picture would \
               change).",
        params: &[Param::req("layer", Ty::Layer, "The group.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_ungroup,
    },
    Spec {
        name: "mask_apply",
        group: Group::Edit,
        summary: "Bake a layer's mask into its pixels.",
        help: "Pixel layers only. Undo brings the mask back.",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: mask_apply,
    },
    Spec {
        name: "layer_apply_transform",
        group: Group::Edit,
        summary: "Bake a pixel layer's move, scale and rotation into its pixels.",
        help: "Resamples with the default resampling (settings_set). Shapes and text do not \
               need this: they are redrawn sharp.",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: layer_apply_transform,
    },
    Spec {
        name: "shape_combine",
        group: Group::Edit,
        summary: "Combine shapes: add, subtract, intersect, exclude or compound.",
        help: "Needs two or more filled shapes with one parent. The lowest shape is kept and \
               the others are merged into it; subtract removes the upper shapes from the \
               lowest. Returns the kept layer.",
        params: &[
            Param::req("layers", Ty::Layers, "The shapes."),
            Param::req(
                "op",
                Ty::Enum(&["add", "subtract", "intersect", "exclude", "compound"]),
                "How to combine.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_combine,
    },
    Spec {
        name: "warp_start",
        group: Group::Edit,
        summary: "Start a perspective or mesh warp over a pixel layer's or smart object's content.",
        help: "Non-destructive until warp_apply. The layer must be a pixel layer or a smart \
               object. A layer mask bends with the picture (warp_apply folds it into the pixels). A smart object keeps the warp as a setting (warp_apply \
               needs layer_rasterise first). Then change it with warp_set.",
        params: &[
            LAYER,
            Param::req("kind", Ty::Enum(&["perspective", "mesh"]), "Warp type."),
            Param::opt("columns", Ty::Int { min: 2, max: 8 }, "Mesh points across."),
            Param::opt("rows", Ty::Int { min: 2, max: 8 }, "Mesh points down."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: warp_start,
    },
    Spec {
        name: "warp_set",
        group: Group::Edit,
        summary: "Set the points of a warp.",
        help: "points is a flat list x1, y1, x2, y2 ...: four corners (top-left, top-right, \
               bottom-right, bottom-left) for perspective, or columns*rows points row by row \
               for a mesh. Coordinates are in the layer's own pixels; warp_start shows the \
               content area via layer_describe bounds. A perspective must stay convex.",
        params: &[
            LAYER,
            Param::req("points", Ty::Numbers, "Flat list of x, y pairs."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: warp_set,
    },
    Spec {
        name: "warp_apply",
        group: Group::Edit,
        summary: "Make the warp permanent (the pixels are resampled).",
        help: "",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: warp_apply,
    },
    Spec {
        name: "warp_reset",
        group: Group::Edit,
        summary: "Take the warp off the layer.",
        help: "",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: warp_reset,
    },
    Spec {
        name: "layer_text_wrap",
        group: Group::Edit,
        summary: "Make text flow around a layer, or stop doing so.",
        help: "margin is the free space kept around the layer's box; omit it or give a \
               negative number to switch wrapping off.",
        params: &[
            LAYER,
            Param::opt(
                "margin",
                Ty::Num {
                    min: -1.0,
                    max: 500.0,
                },
                "Space around the layer; negative = off.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_text_wrap,
    },
    Spec {
        name: "doc_set_info",
        group: Group::Edit,
        summary: "Set the document's title and author (used by {title} and {author} fields).",
        help: "",
        params: &[
            Param::opt("title", Ty::Str, "Title."),
            Param::opt("author", Ty::Str, "Author."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_set_info,
    },
    Spec {
        name: "doc_set_colour",
        group: Group::Edit,
        summary: "Set the output colour mode and proofing flags.",
        help: "mode rgb, gray, lab or cmyk decides what exports and the view show; the pixels \
               stay RGB. cmyk needs a CMYK profile: give cmyk_profile (an .icc file inside an \
               allowed folder) once, later calls keep it. proof_profile sets the device to \
               simulate (and turns proofing on). proof and gamut_warning only matter when a \
               proof profile is set. blend sets the space layers are mixed in: srgb (like \
               browsers, SVG/PDF viewers and most editors: 50 % black over white = code 128; \
               the default of new 8/16-bit documents) or linear (linear light; older documents). \
               32-bit float documents always blend linear. doc_get reads the setup back.",
        params: &[
            Param::opt(
                "mode",
                Ty::Enum(&["rgb", "gray", "lab", "cmyk"]),
                "Output mode.",
            ),
            Param::opt(
                "cmyk_profile",
                Ty::Str,
                "Absolute path of a CMYK .icc profile inside an allowed folder; makes the \
                 document CMYK.",
            ),
            Param::opt(
                "proof_profile",
                Ty::Str,
                "Absolute path of an RGB, CMYK or grey .icc profile to simulate on screen.",
            ),
            Param::opt("proof", Ty::Bool, "Show the proof device."),
            Param::opt(
                "gamut_warning",
                Ty::Bool,
                "Mark colours the device cannot print.",
            ),
            Param::opt(
                "intent",
                Ty::Enum(&["perceptual", "relative", "saturation", "absolute"]),
                "Rendering intent.",
            ),
            Param::opt(
                "blend",
                Ty::Enum(&["srgb", "linear"]),
                "Blend colours in sRGB-encoded values or in linear light.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_set_colour,
    },
];

fn plain_selected(ui: &mut Ui, a: &Args) -> Result<nvp_core::LayerId, ApiError> {
    let id = a.layer(ui, "layer")?;
    ui.select_only(id);
    Ok(id)
}

fn layer_ungroup(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = plain_selected(ui, a)?;
    if ui.doc.layer(id).is_none_or(|l| l.kind != LayerKind::Group) {
        return Err(ApiError::new("that layer is not a group"));
    }
    ui.api_run(|ui| ui.ungroup_selection())?;
    if ui.doc.layer(id).is_some() {
        return Err(ApiError::new("the group was not dissolved"));
    }
    Ok(Out::ok("ungrouped"))
}

fn mask_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    plain_selected(ui, a)?;
    ui.api_run(|ui| ui.apply_mask())?;
    Ok(Out::ok("applied"))
}

fn layer_apply_transform(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = plain_selected(ui, a)?;
    if ui.doc.layer(id).is_some_and(|l| l.transform.is_identity()) {
        return Err(ApiError::new("the layer has no transform to apply"));
    }
    ui.api_run(|ui| ui.apply_transform())?;
    Ok(Out::ok("applied"))
}

fn shape_combine(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    if ids.len() < 2 {
        return Err(ApiError::new("give at least two shapes"));
    }
    ui.select_layers(&ids, false);
    let op = match a.text("op").unwrap_or("") {
        "subtract" => CombineOp::Bool(BoolOp::Subtract),
        "intersect" => CombineOp::Bool(BoolOp::Intersect),
        "exclude" => CombineOp::Bool(BoolOp::Exclude),
        "compound" => CombineOp::Compound,
        _ => CombineOp::Bool(BoolOp::Union),
    };
    ui.api_run(|ui| ui.combine_shapes(op))?;
    Ok(Out::json(json!({"layer": ui.selected.map(|i| i.0)})))
}

fn warp_start(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = plain_selected(ui, a)?;
    let l = ui
        .doc
        .layer(id)
        .ok_or_else(|| ApiError::new("no such layer"))?;
    if !matches!(l.kind, LayerKind::Pixel | LayerKind::Embedded) {
        return Err(ApiError::new(
            "only pixel layers and smart objects can be warped",
        ));
    }
    let mesh = a.text("kind") == Some("mesh");
    if mesh {
        ui.mesh_size = (
            a.int("columns").unwrap_or(3) as u32,
            a.int("rows").unwrap_or(3) as u32,
        );
    }
    ui.message = None;
    ui.api_run(|ui| ui.start_warp(id, mesh))?;
    let warp = ui
        .doc
        .warp(id)
        .ok_or_else(|| ApiError::new("the layer is empty, there is nothing to warp"))?;
    Ok(Out::json(
        json!({"ok": true, "source": warp.src, "points": warp_points(warp)}),
    ))
}

pub(super) fn warp_points(w: &Warp) -> Vec<f32> {
    match &w.kind {
        WarpKind::Perspective { corners } => corners.iter().flatten().copied().collect(),
        WarpKind::Mesh { points, .. } => points.iter().flatten().copied().collect(),
        WarpKind::Triangles { posed, .. } => posed.iter().flatten().copied().collect(),
    }
}

fn warp_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut warp = ui
        .doc
        .warp(id)
        .cloned()
        .ok_or_else(|| ApiError::new("this layer has no warp; warp_start first"))?;
    let nums = a.numbers("points").unwrap_or_default();
    if nums.iter().any(|v| !v.is_finite() || v.abs() > 1.0e6) {
        return Err(ApiError::new("the points must be finite numbers"));
    }
    let pts: Vec<[f32; 2]> = nums.chunks(2).map(|c| [c[0] as f32, c[1] as f32]).collect();
    match &mut warp.kind {
        WarpKind::Perspective { corners } => {
            if nums.len() != 8 {
                return Err(ApiError::new("a perspective needs 4 points (8 numbers)"));
            }
            corners.copy_from_slice(&pts);
        }
        WarpKind::Mesh { cols, rows, points } => {
            let n = (*cols * *rows) as usize;
            if nums.len() != n * 2 {
                return Err(ApiError::new(format!(
                    "this mesh has {n} points ({} numbers)",
                    n * 2
                )));
            }
            *points = pts;
        }
        WarpKind::Triangles { .. } => {
            return Err(ApiError::new(
                "this layer is bent by puppet pins: move them with puppet_pin_move",
            ));
        }
    }
    if !warp.is_valid() {
        return Err(ApiError::new(
            "that shape is not allowed (a perspective must be a convex quadrilateral)",
        ));
    }
    ui.api_apply(Box::new(SetWarp::new(id, Some(warp))))?;
    Ok(Out::ok("set"))
}

fn warp_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.warp(id).is_none() {
        return Err(ApiError::new("this layer has no warp"));
    }
    let mut done = false;
    ui.api_run(|ui| done = ui.apply_warp(id))?;
    if !done {
        return Err(ApiError::new(
            ui.message
                .take()
                .unwrap_or_else(|| "the warp could not be applied".into()),
        ));
    }
    Ok(Out::ok("applied"))
}

fn warp_reset(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.warp(id).is_none() {
        return Err(ApiError::new("this layer has no warp"));
    }
    ui.api_run(|ui| ui.reset_warp(id))?;
    Ok(Out::ok("reset"))
}

fn layer_text_wrap(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let wrap = a
        .num("margin")
        .filter(|m| *m >= 0.0)
        .map(|m| TextWrap { margin: m as f32 });
    ui.api_apply(Box::new(SetWrap::new(id, wrap)))?;
    Ok(Out::ok("changed"))
}

fn doc_set_info(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let mut info: DocInfo = ui.doc.info().clone();
    if let Some(t) = a.text("title") {
        info.title = t.to_string();
    }
    if let Some(t) = a.text("author") {
        info.author = t.to_string();
    }
    info.sanitize();
    ui.api_apply(Box::new(SetInfo::new(info)))?;
    Ok(Out::ok("changed"))
}

fn doc_set_colour(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    use crate::modeui::ProfileFor;
    let profiles = [
        ("cmyk_profile", ProfileFor::Cmyk),
        ("proof_profile", ProfileFor::Proof),
    ];
    let given: Vec<_> = profiles
        .into_iter()
        .filter_map(|(k, f)| a.text(k).map(|p| (p.to_string(), f)))
        .collect();
    if !given.is_empty() {
        let mut paths = Vec::new();
        for (p, f) in &given {
            paths.push((super::files::check_path(ui, p, true)?, *f));
        }
        let mut failed = None;
        ui.api_run(|ui| {
            for (path, f) in paths {
                ui.profile_for = Some(f);
                if let Err(e) = ui.colour_profile_chosen(&path) {
                    failed = Some(e);
                    break;
                }
            }
        })?;
        if let Some(e) = failed {
            return Err(ApiError::new(e));
        }
    }
    let mut c: ColorSetup = ui.doc.colour().clone();
    if a.text("mode") == Some("cmyk") {
        if c.cmyk.is_none() {
            return Err(ApiError::new(
                "cmyk needs a CMYK profile: give cmyk_profile (an .icc file)",
            ));
        }
        c.mode = ColorMode::Cmyk;
    }
    match a.text("mode") {
        Some("gray") => c.mode = ColorMode::Gray,
        Some("rgb") => c.mode = ColorMode::Rgb,
        Some("lab") => c.mode = ColorMode::Lab,
        _ => {}
    }
    if let Some(v) = a.flag("proof") {
        c.proof_on = v;
    }
    if let Some(v) = a.flag("gamut_warning") {
        c.gamut_warning = v;
    }
    if let Some(i) = a.text("intent") {
        c.intent = match i {
            "relative" => Intent::Relative,
            "saturation" => Intent::Saturation,
            "absolute" => Intent::Absolute,
            _ => Intent::Perceptual,
        };
    }
    if let Some(b) = a.text("blend").and_then(nvp_core::BlendSpace::from_code) {
        if b != c.blend && ui.doc.is_float() {
            return Err(ApiError::new(
                "a 32-bit float document always blends in linear light",
            ));
        }
        c.blend = b;
    }
    if c != *ui.doc.colour() {
        ui.api_apply(Box::new(SetColour::new(c)))?;
    } else if given.is_empty() {
        return Err(ApiError::new(
            "nothing changes: give mode, a profile, proof, gamut_warning, intent or blend",
        ));
    }
    Ok(Out::ok("changed"))
}
