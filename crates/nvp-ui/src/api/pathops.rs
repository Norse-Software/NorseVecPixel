//! Path operations of the Vector menu: Expand Appearance, Simplify presets, Offset Path with
//! bevel joins and one-sided offsets of open paths, and Average Nodes. (Expand Stroke is
//! `shape_path_op op=expand_stroke`, Create/Release Compound are `shape_combine` /
//! `shape_release_compound`, Convert to Curves is `layer_text_to_shape`.)

use nvp_core::SetVector;
use nvp_core::SubPath;
use nvp_vector::{AverageAxis, NodeRef, PathOp, SimplifyPreset};
use serde_json::json;

use super::nodes::node_list;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::pathopsui::JoinChoice;

const LAYER: Param = Param::req("layer", Ty::Layer, "A shape layer.");

const NODES: Param = Param::opt(
    "nodes",
    Ty::Numbers,
    "Which nodes: pairs of path index and node index (path, node, path, node ...), counted \
     from 0. With `path` given, plain node indices of that path instead. The paths of these \
     nodes are used; with none given, all paths of the shape.",
);

const PATH: Param = Param::opt(
    "path",
    Ty::Int { min: 0, max: 4095 },
    "Makes `nodes` a list of node indices inside this path.",
);

const EXPAND: &[Param] = &[LAYER];

const SIMPLIFY: &[Param] = &[
    LAYER,
    Param::opt(
        "preset",
        Ty::Enum(&["light", "medium", "strong"]),
        "light: 0.5 px, keeps turns over 20 degrees. medium (default when nothing else is \
         given): 2 px, 25 degrees. strong: 6 px, 45 degrees.",
    ),
    Param::opt(
        "tolerance",
        Ty::Num {
            min: 0.01,
            max: 10_000.0,
        },
        "The most the path may move, in pixels. Overrides the preset's value.",
    ),
    Param::opt(
        "corner_angle",
        Ty::Num {
            min: 0.0,
            max: 180.0,
        },
        "Nodes where the path turns by more than this many degrees stay corners. Overrides the \
         preset's value.",
    ),
    NODES,
    PATH,
];

const OFFSET: &[Param] = &[
    LAYER,
    Param::req(
        "distance",
        Ty::Num {
            min: -100_000.0,
            max: 100_000.0,
        },
        "How far, in pixels. With side=outline: outwards, negative inwards. With side=one_side: \
         positive is on the left of the direction of travel as seen on screen, negative on the \
         right.",
    ),
    Param::opt(
        "join_style",
        Ty::Enum(&["round", "miter", "bevel"]),
        "How corners are joined (default round). bevel cuts every outer corner flat.",
    ),
    Param::opt(
        "miter_limit",
        Ty::Num {
            min: 1.0,
            max: 100.0,
        },
        "miter joins: longest point, in distances (default 4).",
    ),
    Param::opt(
        "side",
        Ty::Enum(&["outline", "one_side"]),
        "outline (default): the ordinary offset (a closed outline round an open path). \
         one_side: a copy of each OPEN path moved sideways; the original stays, closed paths \
         are skipped.",
    ),
    NODES,
    PATH,
];

const AVERAGE: &[Param] = &[
    LAYER,
    Param::opt(
        "axis",
        Ty::Enum(&["both", "horizontal", "vertical"]),
        "both (default): all the nodes go to their mean point. horizontal: they end up on one \
         horizontal line (same y). vertical: on one vertical line (same x).",
    ),
    Param::req(
        "nodes",
        Ty::Numbers,
        "Two or more nodes: pairs of path index and node index, or plain indices with `path`.",
    ),
    PATH,
];

const COORD: Ty = Ty::Num {
    min: -1.0e6,
    max: 1.0e6,
};

const KNIFE: &[Param] = &[
    Param::req("x0", COORD, "Start of the line, canvas x."),
    Param::req("y0", COORD, "Start of the line, canvas y."),
    Param::req("x1", COORD, "End of the line, canvas x."),
    Param::req("y1", COORD, "End of the line, canvas y."),
    Param::opt(
        "layers",
        Ty::Layers,
        "Shape layers to cut; all visible unlocked shapes when omitted.",
    ),
];

const SCISSORS: &[Param] = &[
    LAYER,
    Param::req("x", COORD, "Where to cut, canvas x."),
    Param::req("y", COORD, "Where to cut, canvas y."),
    Param::opt(
        "tolerance",
        Ty::Num {
            min: 0.01,
            max: 1000.0,
        },
        "How far from the outline the point may be, in pixels (default 8).",
    ),
];

const BLEND: &[Param] = &[
    Param::req("from", Ty::Layer, "The start shape."),
    Param::req("to", Ty::Layer, "The end shape."),
    Param::opt(
        "steps",
        Ty::Int { min: 1, max: 200 },
        "How many shapes to make between them (default 5).",
    ),
    Param::opt(
        "points",
        Ty::Int { min: 8, max: 400 },
        "Points both outlines are resampled to when their node counts differ (default 64).",
    ),
];

const REPEAT: &[Param] = &[
    LAYER,
    Param::req(
        "mode",
        Ty::Enum(&["linear", "radial", "grid", "path"]),
        "linear, radial, grid, or path (along the outline of path_layer).",
    ),
    Param::opt(
        "count",
        Ty::Int { min: 2, max: 400 },
        "Copies in all (linear, radial, path; default 5).",
    ),
    Param::opt(
        "dx",
        COORD,
        "Step or spacing in x (linear, grid; default 40).",
    ),
    Param::opt(
        "dy",
        COORD,
        "Step or spacing in y (linear, grid; default 0).",
    ),
    Param::opt(
        "angle",
        Ty::Num {
            min: -360.0,
            max: 360.0,
        },
        "Degrees each copy is turned more (linear), or added to the direction (path).",
    ),
    Param::opt(
        "scale",
        Ty::Num {
            min: 0.01,
            max: 100.0,
        },
        "Size factor from one copy to the next (linear, default 1).",
    ),
    Param::opt("centre_x", COORD, "Middle of a radial repeat, x."),
    Param::opt("centre_y", COORD, "Middle of a radial repeat, y."),
    Param::opt(
        "sweep",
        Ty::Num {
            min: -360.0,
            max: 360.0,
        },
        "Degrees the radial copies cover (default 360).",
    ),
    Param::opt(
        "turn",
        Ty::Bool,
        "Turn radial copies with the circle (default true).",
    ),
    Param::opt(
        "cols",
        Ty::Int { min: 1, max: 400 },
        "Grid columns (default 3).",
    ),
    Param::opt(
        "rows",
        Ty::Int { min: 1, max: 400 },
        "Grid rows (default 3).",
    ),
    Param::opt(
        "path_layer",
        Ty::Layer,
        "The shape whose outline the copies follow (mode path).",
    ),
    Param::opt(
        "follow",
        Ty::Bool,
        "Turn copies to follow the path (default true).",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "shape_knife",
        group: Group::Edit,
        summary: "Cut shapes along a straight line into separate shapes (the Knife tool).",
        help: "The line goes from (x0, y0) to (x1, y1) in canvas pixels and must go all the way \
               across a shape (enter and leave it). Filled shapes are cut as areas, curves stay \
               curves, holes stay with their piece; shapes with only an outline are cut at the \
               crossings. Cuts the given `layers`, or every visible unlocked shape when none are \
               given. Each cut shape is replaced by its pieces. Returns how many shapes were \
               cut and the ids of all the layers that were made. One undo step.",
        params: KNIFE,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_knife,
    },
    Spec {
        name: "shape_scissors",
        group: Group::Edit,
        summary: "Split a shape's path at a point of its outline (the Scissors tool).",
        help: "Finds the point of the outline of `layer` nearest to (x, y), canvas pixels, within \
               `tolerance` pixels. A closed path is opened there; an open path becomes two \
               shapes. Other paths of the shape stay together in one more shape. Returns the ids \
               of the shapes made. One undo step.",
        params: SCISSORS,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_scissors,
    },
    Spec {
        name: "shape_blend",
        group: Group::Edit,
        summary: "Make shapes in between two shapes, with the colours mixed.",
        help: "`from` is the start, `to` the end; they must share a parent and both be closed or \
               both open paths (the first path of each is used). With the same number of nodes \
               the nodes are blended one by one (corners and curves stay exact); otherwise both \
               outlines are resampled to `points` points. The two shapes and the `steps` shapes \
               between them end up in a group named Blend (the two ends are re-made, so their \
               layer ids change). Returns the layer ids from start to end. One undo step.",
        params: BLEND,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_blend,
    },
    Spec {
        name: "shape_repeat",
        group: Group::Edit,
        summary: "Make copies of a shape along a line, round a centre, on a grid or along a path.",
        help: "The copies become a group named Repeat that replaces the shape (the shape is the \
               first copy). mode linear: `count` copies, each `dx`,`dy` further, turned `angle` \
               degrees and scaled by `scale` more. radial: `count` copies round (centre_x, \
               centre_y) over `sweep` degrees (default centre: one shape-size below the shape), \
               turned with the circle unless turn=false. grid: `cols` x `rows` copies `dx`,`dy` \
               apart. path: `count` copies spread along the outline of `path_layer` (another \
               shape in the same parent, left as it is), following it unless follow=false. At \
               most 400 copies. Returns the layer ids. One undo step.",
        params: REPEAT,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_repeat,
    },
    Spec {
        name: "shape_expand_appearance",
        group: Group::Edit,
        summary: "Turn every fill and outline of a shape into a filled shape of its own.",
        help: "The main fill, the main outline and each visible Appearance entry become separate \
               filled shapes, stacked in the same order and put in a group named \"<name> \
               (expanded)\" when there are several. Outlines are expanded centred (alignment, \
               arrowheads and brushes follow expand_stroke). Entry opacity is folded into the \
               colour. Needs an outline or an extra entry. Returns the new layer ids bottom \
               first and the group. One undo step.",
        params: EXPAND,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_expand_appearance,
    },
    Spec {
        name: "shape_simplify",
        group: Group::Edit,
        summary: "Fewer nodes with a Light / Medium / Strong preset or your own numbers.",
        help: "Keeps the path within the tolerance and keeps sharp corners (the corner angle). \
               Returns the node counts before and after. Fails when nothing could be saved. One \
               undo step.",
        params: SIMPLIFY,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_simplify,
    },
    Spec {
        name: "shape_offset",
        group: Group::Edit,
        summary: "Offset the paths of a shape: round, sharp or bevelled corners, or one side only.",
        help: "side=outline is the ordinary offset (also used by shape_path_op op=offset). \
               side=one_side adds a sideways copy of each open path and keeps the original. \
               Returns how many paths were made. One undo step.",
        params: OFFSET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_offset,
    },
    Spec {
        name: "shape_average_nodes",
        group: Group::Edit,
        summary: "Move nodes to their mean position (both axes, or one) without joining them.",
        help: "Handles move with their nodes. Needs two or more nodes. One undo step.",
        params: AVERAGE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_average_nodes,
    },
];

/// Reads the shape, lets `f` change its paths, checks it and puts it back as one undo step.
fn edit_paths(
    ui: &mut Ui,
    a: &Args,
    label: &'static str,
    f: impl FnOnce(&mut Vec<SubPath>, &[NodeRef]) -> Result<usize, ApiError>,
) -> Result<(usize, usize, usize), ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = ui
        .doc
        .vector(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not a shape layer", id.0)))?;
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    let sel = if a.numbers("nodes").is_some() {
        node_list(a)?
    } else {
        Vec::new()
    };
    for &(p, n) in &sel {
        if !data.paths.get(p).is_some_and(|path| n < path.nodes.len()) {
            return Err(ApiError::new(format!(
                "there is no node {n} in path {p}: the shape has {} paths",
                data.paths.len()
            )));
        }
    }
    let before = data.node_count();
    let changed = f(&mut data.paths, &sel)?;
    if data.paths.is_empty() {
        return Err(ApiError::new(
            "that would leave the shape without any path: delete the layer instead",
        ));
    }
    let (new, img, t) = ui.prepare_shape(id, &data).map_err(ApiError::new)?;
    let after = new.node_count();
    ui.api_apply(Box::new(SetVector::edit(id, label, new, img, t)))?;
    Ok((before, after, changed))
}

fn shape_expand_appearance(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut result = Err(String::new());
    ui.api_run(|ui| {
        result = ui.expand_appearance(id);
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    })?;
    let made = result.map_err(ApiError::new)?;
    let group = made
        .first()
        .and_then(|&m| ui.doc.layer(m))
        .and_then(|l| l.parent)
        .filter(|_| made.len() > 1)
        .map(|g| g.0);
    Ok(Out::json(json!({
        "layers": made.iter().map(|i| i.0).collect::<Vec<_>>(),
        "group": group,
    })))
}

fn shape_simplify(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let preset = match a.text("preset") {
        Some(p) => SimplifyPreset::from_id(p)
            .ok_or_else(|| ApiError::new("preset must be light, medium or strong"))?,
        None => SimplifyPreset::Medium,
    };
    let tolerance = a.num("tolerance").map_or(preset.tolerance(), |v| v as f32);
    let corner = a
        .num("corner_angle")
        .map_or(preset.corner_degrees(), |v| v as f32);
    let (before, after, _) = edit_paths(ui, a, "Simplify path", |paths, sel| {
        nvp_vector::apply_op(
            paths,
            &PathOp::SimplifyWith {
                tolerance,
                corner_degrees: corner,
            },
            sel,
        )
        .map_err(ApiError::new)
    })?;
    Ok(Out::json(json!({
        "ok": true, "nodes_before": before, "nodes_after": after,
        "tolerance": tolerance, "corner_angle": corner,
    })))
}

fn shape_offset(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let distance = a
        .num("distance")
        .ok_or_else(|| ApiError::new("offset needs `distance`"))? as f32;
    let join = match a.text("join_style") {
        Some(j) => JoinChoice::from_id(j)
            .ok_or_else(|| ApiError::new("join_style must be round, miter or bevel"))?,
        None => JoinChoice::Round,
    }
    .join(a.num("miter_limit").unwrap_or(4.0) as f32);
    let op = if a.text("side") == Some("one_side") {
        PathOp::OffsetSide { distance, join }
    } else {
        PathOp::Offset { distance, join }
    };
    let (_, after, changed) = edit_paths(ui, a, "Offset path", |paths, sel| {
        nvp_vector::apply_op(paths, &op, sel).map_err(ApiError::new)
    })?;
    Ok(Out::json(
        json!({"ok": true, "changed": changed, "nodes": after}),
    ))
}

fn shape_average_nodes(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let axis = match a.text("axis") {
        Some(x) => AverageAxis::from_id(x)
            .ok_or_else(|| ApiError::new("axis must be both, horizontal or vertical"))?,
        None => AverageAxis::Both,
    };
    let (_, after, changed) = edit_paths(ui, a, "Average nodes", |paths, sel| {
        nvp_vector::apply_op(paths, &PathOp::Average(axis), sel).map_err(ApiError::new)
    })?;
    Ok(Out::json(
        json!({"ok": true, "changed": changed, "nodes": after}),
    ))
}

fn ids_json(ids: &[nvp_core::LayerId]) -> Vec<u32> {
    ids.iter().map(|i| i.0).collect()
}

fn shape_knife(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let n = |k: &str| a.num(k).unwrap_or(0.0) as f32;
    let (x0, y0, x1, y1) = (n("x0"), n("y0"), n("x1"), n("y1"));
    let only = if a.has("layers") {
        Some(a.layers(ui, "layers")?)
    } else {
        None
    };
    let before = ui.doc.walk();
    let saved = ui.selection();
    let saved_active = ui.selected;
    if let Some(ids) = &only {
        ui.select_layers(ids, false);
    } else {
        ui.select_layers(&[], false);
        ui.selected = None;
    }
    let mut result = Err(String::new());
    let run = ui.api_run(|ui| {
        result = ui.knife_cut((x0, y0), (x1, y1));
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    });
    // Put the person's selection back, unless the layers it held are gone.
    let still: Vec<nvp_core::LayerId> = saved
        .into_iter()
        .filter(|i| ui.doc.layer(*i).is_some())
        .collect();
    if !still.is_empty() {
        ui.select_layers(&still, false);
        if let Some(a) = saved_active.filter(|a| still.contains(a)) {
            ui.selected = Some(a);
        }
    }
    run?;
    let cut = result.map_err(ApiError::new)?;
    let made: Vec<u32> = ui
        .doc
        .walk()
        .into_iter()
        .filter(|i| !before.contains(i))
        .map(|i| i.0)
        .collect();
    Ok(Out::json(json!({"ok": true, "cut": cut, "layers": made})))
}

fn shape_scissors(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.vector(id).is_none() {
        return Err(ApiError::new(format!(
            "layer {} is not a shape layer",
            id.0
        )));
    }
    let (x, y) = (
        a.num("x").unwrap_or(0.0) as f32,
        a.num("y").unwrap_or(0.0) as f32,
    );
    let tol = a.num("tolerance").unwrap_or(8.0) as f32;
    let hit = ui.scissor_hit((x, y), tol, Some(id)).ok_or_else(|| {
        ApiError::new(format!(
            "no outline of layer {} within {tol} px of ({x}, {y}); the layer may be hidden or locked",
            id.0
        ))
    })?;
    let mut result = Err(String::new());
    ui.api_run(|ui| {
        result = ui.scissors_cut(&hit);
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    })?;
    let made = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "layers": ids_json(&made)})))
}

fn shape_blend(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let from = a.layer(ui, "from")?;
    let to = a.layer(ui, "to")?;
    let steps = a.int("steps").unwrap_or(5) as usize;
    let points = a.int("points").unwrap_or(64) as usize;
    if from == to {
        return Err(ApiError::new("`from` and `to` must be different shapes"));
    }
    let mut result = Err(String::new());
    ui.api_run(|ui| {
        result = ui.blend_shapes(&[from, to], steps, points);
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    })?;
    let made = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "layers": ids_json(&made)})))
}

fn shape_repeat(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    use crate::pathops2ui::{RepeatMode, RepeatParams};
    let id = a.layer(ui, "layer")?;
    let mode = RepeatMode::from_id(a.text("mode").unwrap_or(""))
        .ok_or_else(|| ApiError::new("mode must be linear, radial, grid or path"))?;
    let d = RepeatParams::default();
    let centre = match (a.num("centre_x"), a.num("centre_y")) {
        (Some(x), Some(y)) => Some((x as f32, y as f32)),
        (None, None) => None,
        _ => return Err(ApiError::new("give both centre_x and centre_y, or neither")),
    };
    let params = RepeatParams {
        mode,
        count: a.int("count").map_or(d.count, |v| v as usize),
        dx: a.num("dx").map_or(d.dx, |v| v as f32),
        dy: a.num("dy").map_or(d.dy, |v| v as f32),
        angle: a.num("angle").map_or(d.angle, |v| v as f32),
        scale: a.num("scale").map_or(d.scale, |v| v as f32),
        centre,
        sweep: a.num("sweep").map_or(d.sweep, |v| v as f32),
        turn: a.flag("turn").unwrap_or(d.turn),
        cols: a.int("cols").map_or(d.cols, |v| v as usize),
        rows: a.int("rows").map_or(d.rows, |v| v as usize),
        follow: a.flag("follow").unwrap_or(d.follow),
    };
    let path = if a.has("path_layer") {
        Some(a.layer(ui, "path_layer")?)
    } else {
        None
    };
    let mut result = Err(String::new());
    ui.api_run(|ui| {
        result = ui.repeat_shape(id, &params, path);
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    })?;
    let made = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "layers": ids_json(&made)})))
}
