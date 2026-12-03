//! Editing the nodes of a shape: join, break, delete, change kind, smooth, simplify, reverse,
//! offset, expand a stroke, align and distribute.

use nvp_core::SetVector;
use nvp_core::vector::{FillRule, VectorData};
use nvp_vector::{Align, NodeKind, NodeRef, OffsetJoin, PathOp};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const OPS: &[&str] = &[
    "join",
    "break",
    "delete_nodes",
    "corner",
    "smooth",
    "symmetric",
    "simplify",
    "reverse",
    "offset",
    "expand_stroke",
    "align",
    "distribute",
    "hide_edges",
    "show_edges",
];

const HOW: &[&str] = &[
    "left",
    "centre",
    "right",
    "top",
    "middle",
    "bottom",
    "horizontal",
    "vertical",
];

const PARAMS: &[Param] = &[
    Param::req("layer", Ty::Layer, "A shape layer."),
    Param::req(
        "op",
        Ty::Enum(OPS),
        "join: join two end nodes of open paths (or close a path whose two ends are given). \
         break: open paths at the nodes. delete_nodes: remove nodes and keep the shape. \
         corner / symmetric: change the kind of the nodes. smooth: give the nodes (all when none \
         are given) smooth handles. simplify: fewer nodes within tolerance. reverse: turn paths \
         round. offset: an outline distance away. expand_stroke: turn the outline into a filled \
         shape. align (how: left|centre|right|top|middle|bottom) and distribute (how: \
         horizontal|vertical) move nodes. hide_edges / show_edges: hide or show the stroke of \
         every segment between two given neighbouring nodes (fill and nodes stay).",
    ),
    Param::opt(
        "nodes",
        Ty::Numbers,
        "Which nodes: pairs of path index and node index (path, node, path, node ...), counted \
         from 0. With `path` given, plain node indices of that path instead. Needed by join, \
         break, delete_nodes, corner, symmetric, align, distribute; simplify, reverse and offset \
         use the paths of these nodes (all paths when none are given).",
    ),
    Param::opt(
        "path",
        Ty::Int { min: 0, max: 4095 },
        "Makes `nodes` a list of node indices inside this path.",
    ),
    Param::opt(
        "average",
        Ty::Bool,
        "join: put the joined node in the middle of the two ends (default false: a straight \
         segment joins them).",
    ),
    Param::opt(
        "tolerance",
        Ty::Num {
            min: 0.01,
            max: 10_000.0,
        },
        "simplify: the most the path may move, in pixels (default 1).",
    ),
    Param::opt(
        "distance",
        Ty::Num {
            min: -1_000_000.0,
            max: 1_000_000.0,
        },
        "offset: how far out (negative = in) in pixels.",
    ),
    Param::opt(
        "join_style",
        Ty::Enum(&["round", "miter"]),
        "offset: how corners are joined (default round).",
    ),
    Param::opt(
        "miter_limit",
        Ty::Num {
            min: 1.0,
            max: 100.0,
        },
        "offset with miter joins: longest point, in distances (default 4).",
    ),
    Param::opt(
        "how",
        Ty::Enum(HOW),
        "align and distribute: the edge, middle or direction.",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "shape_path_op",
        group: Group::Edit,
        summary: "Edit the nodes of a shape: join, break, delete, smooth, simplify, offset ...",
        help: "Works on the paths of a shape layer and keeps it sharp and editable. Node numbers \
           start at 0. Returns how many nodes or paths changed and the new counts. Join, break \
           and delete_nodes change how many paths and nodes there are, so count again before \
           the next call. expand_stroke needs an outline and replaces the fill with the \
           outline's colour (a shape with both loses its old fill). Everything is one undo step.",
        params: PARAMS,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_path_op,
    },
    Spec {
        name: "shape_segment_stroke",
        group: Group::Edit,
        summary: "Hide or show the stroke on single segments of a shape's path",
        help: "Segment k of a path runs from node k to node k + 1 (the last segment of a closed \
               path runs from the last node back to node 0); layer_get lists the paths and their \
               hidden_segments. A hidden segment draws no outline in the picture, SVG and PDF \
               while the path stays one closed shape with its fill and nodes; the visible parts \
               end with the stroke's cap. Moving nodes keeps the setting; simplify, offset and \
               boolean operations make new paths and show every segment again. Returns the \
               hidden segments of the path afterwards. One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "A shape layer."),
            Param::req(
                "path",
                Ty::Int { min: 0, max: 4095 },
                "The path, counted from 0.",
            ),
            Param::req(
                "segments",
                Ty::Numbers,
                "The segment numbers of that path, counted from 0.",
            ),
            Param::req(
                "hidden",
                Ty::Bool,
                "true hides the stroke on these segments, false shows it again.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_segment_stroke,
    },
];

fn shape_segment_stroke(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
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
    let pi = a.int("path").unwrap_or(0).max(0) as usize;
    let hidden = a.flag("hidden").unwrap_or(true);
    let Some(path) = data.paths.get_mut(pi) else {
        return Err(ApiError::new(format!(
            "there is no path {pi}: the shape has {} paths",
            data.paths.len()
        )));
    };
    let count = path.segment_count();
    let segs = a.numbers("segments").unwrap_or_default();
    if segs.is_empty() {
        return Err(ApiError::new("give at least one segment number"));
    }
    for v in segs {
        let ok = v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v < count as f64;
        if !ok {
            return Err(ApiError::new(format!(
                "{v} is not a segment of path {pi}: it has {count} segments, counted from 0"
            )));
        }
        path.set_edge_hidden(v as usize, hidden);
    }
    let now: Vec<usize> = (0..count).filter(|&s| path.edge_hidden(s)).collect();
    let (new, img, t) = ui.prepare_shape(id, &data).map_err(ApiError::new)?;
    let label = if hidden {
        "Hide stroke on segment"
    } else {
        "Show stroke on segment"
    };
    ui.api_apply(Box::new(SetVector::edit(id, label, new, img, t)))?;
    Ok(Out::json(
        json!({"ok": true, "path": pi, "hidden_segments": now}),
    ))
}

pub(super) fn node_list(a: &Args) -> Result<Vec<NodeRef>, ApiError> {
    let Some(list) = a.numbers("nodes") else {
        return Ok(Vec::new());
    };
    let as_index = |v: f64| -> Result<usize, ApiError> {
        if v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v < 1.0e6 {
            Ok(v as usize)
        } else {
            Err(ApiError::new(format!(
                "{v} is not a node index: use whole numbers from 0"
            )))
        }
    };
    if let Some(path) = a.int("path") {
        let path = path.max(0) as usize;
        return list
            .into_iter()
            .map(|v| as_index(v).map(|n| (path, n)))
            .collect();
    }
    if list.len() % 2 != 0 {
        return Err(ApiError::new(
            "nodes must be pairs of path index and node index, or give `path` and a plain list",
        ));
    }
    list.chunks(2)
        .map(|c| Ok((as_index(c[0])?, as_index(c[1])?)))
        .collect()
}

fn shape_path_op(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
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
    let op = a.text("op").unwrap_or("");
    let sel = node_list(a)?;
    for &(p, n) in &sel {
        let ok = data.paths.get(p).is_some_and(|path| n < path.nodes.len());
        if !ok {
            return Err(ApiError::new(format!(
                "there is no node {n} in path {p}: the shape has {} paths",
                data.paths.len()
            )));
        }
    }
    let changed = match op {
        "expand_stroke" => expand(&mut data)?,
        "align" | "distribute" => {
            let how = a.text("how").unwrap_or("");
            let done = if op == "align" {
                let how = match how {
                    "left" => Align::Left,
                    "centre" => Align::Centre,
                    "right" => Align::Right,
                    "top" => Align::Top,
                    "middle" => Align::Middle,
                    "bottom" => Align::Bottom,
                    _ => {
                        return Err(ApiError::new(
                            "align needs how: left, centre, right, top, middle or bottom",
                        ));
                    }
                };
                nvp_vector::align_nodes(&mut data.paths, &sel, how)
            } else {
                match how {
                    "horizontal" | "vertical" => {
                        nvp_vector::distribute_nodes(&mut data.paths, &sel, how == "horizontal")
                    }
                    _ => {
                        return Err(ApiError::new(
                            "distribute needs how: horizontal or vertical",
                        ));
                    }
                }
            };
            if !done {
                return Err(ApiError::new(if op == "align" {
                    "align needs at least two nodes in `nodes`"
                } else {
                    "distribute needs at least three nodes in `nodes`"
                }));
            }
            sel.len()
        }
        _ => {
            let path_op = match op {
                "join" => PathOp::Join {
                    average: a.flag("average").unwrap_or(false),
                },
                "break" => PathOp::Break,
                "delete_nodes" => PathOp::DeleteNodes,
                "corner" => PathOp::Kind(NodeKind::Corner),
                "symmetric" => PathOp::Kind(NodeKind::Symmetric),
                "smooth" => PathOp::SmoothHandles,
                "simplify" => PathOp::Simplify {
                    tolerance: a.num("tolerance").unwrap_or(1.0) as f32,
                },
                "reverse" => PathOp::Reverse,
                "hide_edges" => PathOp::EdgeStroke { hidden: true },
                "show_edges" => PathOp::EdgeStroke { hidden: false },
                "offset" => {
                    let distance = a
                        .num("distance")
                        .ok_or_else(|| ApiError::new("offset needs `distance`"))?
                        as f32;
                    let join = match a.text("join_style") {
                        Some("miter") => {
                            OffsetJoin::Miter(a.num("miter_limit").unwrap_or(4.0) as f32)
                        }
                        _ => OffsetJoin::Round,
                    };
                    PathOp::Offset { distance, join }
                }
                other => return Err(ApiError::new(format!("unknown op {other}"))),
            };
            nvp_vector::apply_op(&mut data.paths, &path_op, &sel).map_err(ApiError::new)?
        }
    };
    if data.paths.is_empty() {
        return Err(ApiError::new(
            "that would leave the shape without any path: delete the layer instead",
        ));
    }
    let (new, img, t) = ui.prepare_shape(id, &data).map_err(ApiError::new)?;
    let nodes = new.node_count();
    let paths = new.paths.len();
    ui.api_apply(Box::new(SetVector::edit(id, "Edit nodes", new, img, t)))?;
    Ok(Out::json(
        json!({"ok": true, "changed": changed, "paths": paths, "nodes": nodes}),
    ))
}

/// Replaces the outline by a filled shape of the same look.
fn expand(data: &mut VectorData) -> Result<usize, ApiError> {
    let Some(stroke) = data.stroke.clone() else {
        return Err(ApiError::new(
            "the shape has no outline to expand: give it a stroke with shape_set first",
        ));
    };
    let outlines = nvp_vector::expand_stroke(&data.paths, &stroke);
    if outlines.is_empty() {
        return Err(ApiError::new(
            "the outline cannot be expanded (zero width or no path)",
        ));
    }
    let n = outlines.len();
    data.paths = outlines;
    data.fill = Some(stroke.paint);
    data.stroke = None;
    data.fill_rule = FillRule::NonZero;
    Ok(n)
}
