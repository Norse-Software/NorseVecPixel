//! Selection tools, second set: refine edge, border, colour range, select by tone, selection
//! from a layer / its mask / a shape, a shape from the selection, and quick mask mode.
//! (`selecting.rs` has the first set.)

use nvp_core::{LayerId, SelectOp};
use nvp_raster::{HueBand, RangeTarget, RefineParams, Tone};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const MODES: &[&str] = &["replace", "add", "subtract", "intersect"];
const MODE_DOC: &str = "How it meets the present selection. Default replace.";
const TARGETS: &[&str] = &[
    "sample",
    "reds",
    "yellows",
    "greens",
    "cyans",
    "blues",
    "magentas",
    "shadows",
    "midtones",
    "highlights",
];
const TONES: &[&str] = &["shadows", "midtones", "highlights"];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "selection_move",
        group: Group::Edit,
        summary: "Move the selection outline (not the pixels) by whole pixels.",
        help: "Positive dx moves right, positive dy moves down. What leaves the canvas is cut \
               off; moving everything off the canvas is refused. Needs a selection. One undo \
               step.",
        params: &[
            Param::req(
                "dx",
                Ty::Int {
                    min: -1_000_000,
                    max: 1_000_000,
                },
                "Pixels to move right (negative = left).",
            ),
            Param::req(
                "dy",
                Ty::Int {
                    min: -1_000_000,
                    max: 1_000_000,
                },
                "Pixels to move down (negative = up).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_move,
    },
    Spec {
        name: "selection_transform",
        group: Group::Edit,
        summary: "Scale, turn and move the selection outline (not the pixels).",
        help: "Either give x, y, width, height and/or rotation (whatever is left out stays as \
               the selection's box now is: its top-left corner and size; rotation 0), or give \
               matrix = [a, b, c, d, tx, ty] (an affine map from old to new pixel positions, \
               like layer transforms). The box is scaled to width x height, put at x, y and \
               turned clockwise about its middle. The 8-bit values are resampled bilinearly, so \
               a whole-pixel move is exact. Needs a selection. One undo step.",
        params: &[
            Param::opt(
                "x",
                Ty::Num {
                    min: -1.0e6,
                    max: 1.0e6,
                },
                "Left edge of the new box in pixels.",
            ),
            Param::opt(
                "y",
                Ty::Num {
                    min: -1.0e6,
                    max: 1.0e6,
                },
                "Top edge of the new box in pixels.",
            ),
            Param::opt(
                "width",
                Ty::Num {
                    min: 0.01,
                    max: 1.0e6,
                },
                "New width of the box in pixels.",
            ),
            Param::opt(
                "height",
                Ty::Num {
                    min: 0.01,
                    max: 1.0e6,
                },
                "New height of the box in pixels.",
            ),
            Param::opt(
                "rotation",
                Ty::Num {
                    min: -360.0,
                    max: 360.0,
                },
                "Degrees clockwise about the middle of the new box.",
            ),
            Param::opt(
                "matrix",
                Ty::Numbers,
                "Six numbers a, b, c, d, tx, ty instead of the box values above.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_transform,
    },
    Spec {
        name: "selection_refine",
        group: Group::Edit,
        summary: "Refine the edge of the selection: smooth, feather, contrast, shift.",
        help: "Applied in that order. smooth rounds corners and removes specks and pinholes \
               (radius in pixels), feather blurs the edge, contrast (0 to 1) steepens a soft \
               edge up to a hard one, shift moves it (positive grows, negative shrinks). Needs a \
               selection and at least one setting.",
        params: &[
            Param::opt(
                "smooth",
                Ty::Int { min: 0, max: 100 },
                "Smooth radius in pixels.",
            ),
            Param::opt(
                "feather",
                Ty::Int { min: 0, max: 250 },
                "Feather radius in pixels.",
            ),
            Param::opt(
                "contrast",
                Ty::Num { min: 0.0, max: 1.0 },
                "0 leaves the edge alone, 1 makes it hard.",
            ),
            Param::opt(
                "shift",
                Ty::Int {
                    min: -250,
                    max: 250,
                },
                "Pixels to move the edge: positive grows, negative shrinks.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_refine,
    },
    Spec {
        name: "selection_select_and_mask",
        group: Group::Edit,
        summary: "Select and Mask: refine the selection's edge against the picture, then send \
                  the result to the selection, a layer mask, a new layer or a new document.",
        help: "radius (pixels) is the band around the selection's edge that is looked at; inside \
               it every pixel gets the amount of selection its colour says (a guided-filter \
               matte fitted on the clearly selected and unselected pixels around it). smart \
               narrows the band on hard image edges. quality high (instead of the default fast) \
               then solves the closed-form matte over the band (Levin, Lischinski and Weiss): \
               finer hair and fur, but seconds instead of a fraction of one on big bands. Then smooth, feather, contrast and shift as \
               in selection_refine. decontaminate (with amount 0 to 1) takes the background's \
               colour out of edge pixels; it only changes new_layer, new_layer_with_mask, \
               new_document and new_document_with_mask outputs. sample_all true (default) looks \
               at the whole picture, false only at the layer. layer is the target of layer_mask and \
               the source of new layers (default: the selected layer). Needs a selection. One \
               undo step (new_document opens a new tab instead). Returns the layer made or \
               masked.",
        params: &[
            Param::opt(
                "radius",
                Ty::Num {
                    min: 0.0,
                    max: 250.0,
                },
                "Edge band radius in pixels. Default 0 (no image-aware step).",
            ),
            Param::opt("smart", Ty::Bool, "Smart radius. Default false."),
            Param::opt(
                "quality",
                Ty::Enum(&nvp_raster::matting::MatteQuality::CODES),
                "fast (guided filter, default) or high (closed-form matting over the band).",
            ),
            Param::opt(
                "smooth",
                Ty::Int { min: 0, max: 100 },
                "Smooth radius in pixels.",
            ),
            Param::opt(
                "feather",
                Ty::Int { min: 0, max: 250 },
                "Feather radius in pixels.",
            ),
            Param::opt(
                "contrast",
                Ty::Num { min: 0.0, max: 1.0 },
                "0 leaves the edge alone, 1 makes it hard.",
            ),
            Param::opt(
                "shift",
                Ty::Int {
                    min: -250,
                    max: 250,
                },
                "Pixels to move the edge: positive grows, negative shrinks.",
            ),
            Param::opt(
                "decontaminate",
                Ty::Bool,
                "Take the background colour out of the edge (new pixels only). Default false.",
            ),
            Param::opt(
                "amount",
                Ty::Num { min: 0.0, max: 1.0 },
                "How much to decontaminate. Default 1.",
            ),
            Param::opt(
                "output",
                Ty::Enum(&crate::selmask::Output::CODES),
                "Where the result goes. Default selection.",
            ),
            Param::opt(
                "sample_all",
                Ty::Bool,
                "Look at the whole picture (true, default) or at the layer alone.",
            ),
            Param::opt(
                "layer",
                Ty::Layer,
                "Target of layer_mask and source of new layers. Default the selected layer.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_select_and_mask,
    },
    Spec {
        name: "selection_border",
        group: Group::Edit,
        summary: "Replace the selection by a ring along its edge.",
        help: "The ring is centred on the old edge and is about width pixels wide. Needs a \
               selection.",
        params: &[Param::req(
            "width",
            Ty::Int { min: 1, max: 250 },
            "Ring width in pixels.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_border,
    },
    Spec {
        name: "selection_colour_range",
        group: Group::Edit,
        summary: "Select by colour: a sampled colour, a hue family or a brightness range.",
        help: "target sample uses color (or the colour found at x, y of the picture); reds to \
               magentas pick a hue family; shadows, midtones and highlights pick by brightness. \
               fuzziness (0 to 200) makes the match looser; the selection is soft near the limit \
               and follows the pixels' opacity. It looks at the picture as it is shown, or at one \
               layer alone when layer is given.",
        params: &[
            Param::req("target", Ty::Enum(TARGETS), "What to look for."),
            Param::opt("color", Ty::Color, "The colour for target sample."),
            Param::opt(
                "x",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas x to take the colour from (target sample, instead of color).",
            ),
            Param::opt(
                "y",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas y to take the colour from.",
            ),
            Param::opt("fuzziness", Ty::Int { min: 0, max: 200 }, "Default 40."),
            Param::opt("layer", Ty::Layer, "Look at this layer alone."),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_colour_range,
    },
    Spec {
        name: "selection_by_tone",
        group: Group::Edit,
        summary: "Select the shadows, midtones or highlights of the picture.",
        help: "By the brightness of what is shown. fuzziness (0 to 200) widens the soft edges \
               of the range.",
        params: &[
            Param::req("tone", Ty::Enum(TONES), "Which brightness range."),
            Param::opt("fuzziness", Ty::Int { min: 0, max: 200 }, "Default 40."),
            Param::opt("layer", Ty::Layer, "Look at this layer alone."),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_by_tone,
    },
    Spec {
        name: "selection_from_layer",
        group: Group::Edit,
        summary: "Select what a layer covers (its opacity as it looks on the page).",
        help: "Works on any layer; a mask, transform and opacity of the layer count. Partly \
               transparent pixels are partly selected.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_from_layer,
    },
    Spec {
        name: "selection_from_layer_mask",
        group: Group::Edit,
        summary: "Make a layer's mask the selection (white = selected).",
        help: "The layer must have a mask and must not be moved or scaled.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer with a mask."),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_from_layer_mask,
    },
    Spec {
        name: "selection_from_shape",
        group: Group::Edit,
        summary: "Select the area inside a shape layer's outline.",
        help: "The fill rule of the shape decides what is inside; the stroke and the fill colour \
               do not matter. Open paths count as closed.",
        params: &[
            Param::req("layer", Ty::Layer, "A shape layer."),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_from_shape,
    },
    Spec {
        name: "shape_from_selection",
        group: Group::Edit,
        summary: "Trace the edge of the selection into a new vector shape layer.",
        help: "The edge is found where the selection passes one half, simplified, and fitted with \
               curves (smooth, default true) or kept as straight corners. tolerance is how far, in \
               pixels, the shape may stray from the edge (default 0.75). Holes and islands become \
               part of the same shape (even-odd). Returns the new layer's id.",
        params: &[
            Param::opt(
                "smooth",
                Ty::Bool,
                "Fit curves (default true) or use corners.",
            ),
            Param::opt(
                "tolerance",
                Ty::Num {
                    min: 0.1,
                    max: 50.0,
                },
                "Largest distance from the edge in pixels, default 0.75.",
            ),
            Param::opt(
                "name",
                Ty::Str,
                "Layer name, default \"Shape from selection\".",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_from_selection,
    },
    Spec {
        name: "quick_mask",
        group: Group::Edit,
        summary: "Start or end quick mask mode (the selection as a paintable red overlay).",
        help: "While on, quick_mask_stroke paints into the mask. Turning it off makes what was \
               painted the selection, as one undo step. Switching documents ends the mode by \
               itself.",
        params: &[Param::req("on", Ty::Bool, "true to start, false to end.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: quick_mask,
    },
    Spec {
        name: "quick_mask_stroke",
        group: Group::Edit,
        summary: "Paint a line into the quick mask: add to the selection or take away.",
        help: "Needs quick mask mode (quick_mask on). points is x0, y0, x1, y1, ... in canvas \
               pixels (one point makes a dab). size is the brush diameter. A stroke that ends \
               back near its start also fills (or clears) its inside while fill_loops is on \
               (quick_mask_options). Each call is one stroke; turning quick mask off makes \
               all of them one undo step.",
        params: &[
            Param::req(
                "points",
                Ty::Numbers,
                "Positions x0, y0, x1, y1, ... in canvas pixels.",
            ),
            Param::opt(
                "size",
                Ty::Num {
                    min: 1.0,
                    max: 2000.0,
                },
                "Brush diameter in pixels, default 20.",
            ),
            Param::opt(
                "hardness",
                Ty::Num { min: 0.0, max: 1.0 },
                "Edge hardness, default 0.8.",
            ),
            Param::opt(
                "subtract",
                Ty::Bool,
                "Take away from the selection instead of adding (default false).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: quick_mask_stroke,
    },
];

fn mode(a: &Args) -> SelectOp {
    match a.text("mode") {
        Some("add") => SelectOp::Add,
        Some("subtract") => SelectOp::Subtract,
        Some("intersect") => SelectOp::Intersect,
        _ => SelectOp::Replace,
    }
}

fn selection_move(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let dx = a.int("dx").unwrap_or(0) as i32;
    let dy = a.int("dy").unwrap_or(0) as i32;
    run(ui, |ui| ui.move_selection(dx, dy))
}

fn selection_transform(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if let Some(m) = a.numbers("matrix") {
        if ["x", "y", "width", "height", "rotation"]
            .iter()
            .any(|n| a.has(n))
        {
            return Err(ApiError::new(
                "give either matrix or x/y/width/height/rotation, not both",
            ));
        }
        let m: Vec<f32> = m.iter().map(|&v| v as f32).collect();
        return run(ui, |ui| ui.transform_selection_matrix(&m));
    }
    let cur = ui
        .selection_box()
        .ok_or_else(|| ApiError::new("there is no selection to transform"))?;
    let num = |n: &str, d: f32| a.num(n).map_or(d, |v| v as f32);
    let p = crate::selmove::Params {
        x: num("x", cur.x),
        y: num("y", cur.y),
        w: num("width", cur.w),
        h: num("height", cur.h),
        rot: num("rotation", 0.0),
    };
    run(ui, |ui| ui.transform_selection_to(p))
}

fn selection_json(ui: &Ui) -> serde_json::Value {
    match ui.doc.selection().and_then(|s| s.bounds()) {
        Some((x0, y0, x1, y1)) => json!([x0, y0, x1 - x0, y1 - y0]),
        None => serde_json::Value::Null,
    }
}

fn done(ui: &Ui) -> Result<Out, ApiError> {
    Ok(Out::json(
        json!({"ok": true, "selection": selection_json(ui)}),
    ))
}

/// Runs a `Ui` method as one agent step; its text error is the API error.
fn run(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> Result<(), String>) -> Result<Out, ApiError> {
    let mut result = Ok(());
    ui.api_run(|ui| result = f(ui))?;
    result.map_err(ApiError::new)?;
    done(ui)
}

fn optional_layer(ui: &Ui, a: &Args) -> Result<Option<LayerId>, ApiError> {
    if a.has("layer") {
        Ok(Some(a.layer(ui, "layer")?))
    } else {
        Ok(None)
    }
}

fn selection_refine(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let p = RefineParams {
        smooth: a.int("smooth").unwrap_or(0) as u32,
        feather: a.int("feather").unwrap_or(0) as u32,
        contrast: a.num("contrast").unwrap_or(0.0) as f32,
        shift: a.int("shift").unwrap_or(0) as i32,
    };
    run(ui, |ui| ui.refine_edge(&p))
}

fn selection_select_and_mask(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    use crate::selmask::Output;
    let p = nvp_raster::matting::MatteParams {
        radius: a.num("radius").unwrap_or(0.0) as f32,
        smart: a.flag("smart").unwrap_or(false),
        refine: RefineParams {
            smooth: a.int("smooth").unwrap_or(0) as u32,
            feather: a.int("feather").unwrap_or(0) as u32,
            contrast: a.num("contrast").unwrap_or(0.0) as f32,
            shift: a.int("shift").unwrap_or(0) as i32,
        },
        decontaminate: a.flag("decontaminate").unwrap_or(false),
        amount: a.num("amount").unwrap_or(1.0) as f32,
        quality: nvp_raster::matting::MatteQuality::from_code(a.text("quality").unwrap_or("fast"))
            .ok_or_else(|| ApiError::new("unknown quality: use fast or high"))?,
    };
    let output = Output::from_code(a.text("output").unwrap_or("selection"))
        .ok_or_else(|| ApiError::new("unknown output"))?;
    let layer = match optional_layer(ui, a)? {
        Some(id) => Some(id),
        None => ui.selected.filter(|id| ui.doc.layer(*id).is_some()),
    };
    let sample_all = a.flag("sample_all").unwrap_or(true);
    if matches!(output, Output::NewDocument | Output::NewDocumentWithMask) {
        // A new tab, not a step of this document's history.
        let made = ui
            .select_and_mask(&p, output, layer, sample_all)
            .map_err(ApiError::new)?;
        return Ok(Out::json(json!({
            "ok": true,
            "document": "new tab",
            "layer": made.map(|id| id.0),
        })));
    }
    let mut made = None;
    let mut result = Ok(());
    ui.api_run(
        |ui| match ui.select_and_mask(&p, output, layer, sample_all) {
            Ok(m) => made = m,
            Err(e) => result = Err(e),
        },
    )?;
    result.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "selection": selection_json(ui),
        "layer": made.map(|id| id.0),
    })))
}

fn selection_border(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let w = a.int("width").unwrap_or(1) as u32;
    run(ui, |ui| ui.border_selection(w))
}

fn selection_colour_range(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = optional_layer(ui, a)?;
    let target = match a.text("target").unwrap_or("sample") {
        "sample" => {
            let c = if let Some(c) = a.color("color") {
                [c[0], c[1], c[2]]
            } else if a.has("x") && a.has("y") {
                let (x, y) = (
                    a.int("x").unwrap_or(0) as u32,
                    a.int("y").unwrap_or(0) as u32,
                );
                ui.colour_at(x, y, layer).ok_or_else(|| {
                    ApiError::new("x, y lie outside the canvas or on a transparent pixel")
                })?
            } else {
                return Err(ApiError::new(
                    "target sample needs color, or x and y to take the colour from",
                ));
            };
            RangeTarget::Sampled(c)
        }
        "reds" => RangeTarget::Hue(HueBand::Reds),
        "yellows" => RangeTarget::Hue(HueBand::Yellows),
        "greens" => RangeTarget::Hue(HueBand::Greens),
        "cyans" => RangeTarget::Hue(HueBand::Cyans),
        "blues" => RangeTarget::Hue(HueBand::Blues),
        "magentas" => RangeTarget::Hue(HueBand::Magentas),
        "shadows" => RangeTarget::Tone(Tone::Shadows),
        "midtones" => RangeTarget::Tone(Tone::Midtones),
        _ => RangeTarget::Tone(Tone::Highlights),
    };
    let fuzz = a.int("fuzziness").unwrap_or(40) as u32;
    let op = mode(a);
    run(ui, |ui| ui.select_range(target, fuzz, layer, op))
}

fn selection_by_tone(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = optional_layer(ui, a)?;
    let tone = match a.text("tone") {
        Some("midtones") => Tone::Midtones,
        Some("highlights") => Tone::Highlights,
        _ => Tone::Shadows,
    };
    let fuzz = a.int("fuzziness").unwrap_or(40) as u32;
    let op = mode(a);
    run(ui, |ui| {
        ui.select_range(RangeTarget::Tone(tone), fuzz, layer, op)
    })
}

fn selection_from_layer(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let op = mode(a);
    run(ui, |ui| ui.selection_from_layer(id, op))
}

fn selection_from_layer_mask(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let op = mode(a);
    run(ui, |ui| ui.selection_from_layer_mask(id, op))
}

fn selection_from_shape(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let op = mode(a);
    run(ui, |ui| ui.selection_from_shape(id, op))
}

fn shape_from_selection(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let smooth = a.flag("smooth").unwrap_or(true);
    let tol = a.num("tolerance").unwrap_or(0.75) as f32;
    let data = ui
        .shape_data_from_selection(smooth, tol)
        .map_err(ApiError::new)?;
    let name = a.text("name").unwrap_or("Shape from selection").to_string();
    let (cmd, id) = ui.api_new_shape(&name, None, data).map_err(ApiError::new)?;
    ui.api_record(Box::new(cmd));
    ui.select_only(id);
    Ok(Out::json(json!({"ok": true, "layer": id.0})))
}

fn quick_mask(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let on = a.flag("on").unwrap_or(false);
    if on {
        ui.begin_quick_mask().map_err(ApiError::new)?;
        Ok(Out::json(json!({"ok": true, "quick_mask": true})))
    } else {
        ui.api_run(|ui| ui.end_quick_mask())?;
        Ok(Out::json(
            json!({"ok": true, "quick_mask": false, "selection": selection_json(ui)}),
        ))
    }
}

fn quick_mask_stroke(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if !ui.in_quick_mask() {
        return Err(ApiError::new(
            "quick mask mode is off: call quick_mask with on: true first",
        ));
    }
    let nums = a.numbers("points").unwrap_or_default();
    if nums.is_empty() || !nums.len().is_multiple_of(2) || nums.len() > 4000 {
        return Err(ApiError::new(
            "points needs x, y pairs: 1 to 2000 positions",
        ));
    }
    if nums.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
        return Err(ApiError::new("the coordinates must be ordinary numbers"));
    }
    let mut brush = ui.brush;
    brush.radius = (a.num("size").unwrap_or(20.0) as f32 / 2.0).max(0.5);
    brush.hardness = a.num("hardness").unwrap_or(0.8) as f32;
    brush.opacity = 1.0;
    brush.flow = 1.0;
    let value = if a.flag("subtract").unwrap_or(false) {
        0
    } else {
        255
    };
    for p in nums.chunks(2) {
        ui.quick_mask_dab(&brush, value, p[0] as f32, p[1] as f32);
    }
    ui.quick_mask_stroke_end();
    Ok(Out::ok("painted"))
}
