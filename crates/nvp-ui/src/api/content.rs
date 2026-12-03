//! Fill layers and patterns, masks, blend ranges, moving and transforming layers, placing a
//! picture, and painting (strokes and flood fills).

use nvp_core::fill::{MAX_STOPS, Stop};
use nvp_core::{
    AddFillLayer, Batch, BlendIf, Command, FillData, GradientShape, LayerId, LayerKind, LayerMask,
    PatternSource, PlaceImage, SetBlendIf, SetFill, SetMask, SetMaskEnabled, SetTransform,
    StrokeRecorder, Transform,
};
use serde_json::json;

use super::value::parse_color;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LAYER: Param = Param::req("layer", Ty::Layer, "The layer.");

macro_rules! fill_settings {
    () => {
        [
            Param::opt("color", Ty::Color, "solid: the colour (an alpha part like #rrggbb80 sets the alpha)."),
            Param::opt("alpha", Ty::Num { min: 0.0, max: 1.0 }, "solid: opacity of the colour."),
            Param::opt("shape", Ty::Enum(&["linear", "radial", "reflected", "diamond", "angle", "noise"]), "gradient: the shape. angle runs once round the centre like a colour wheel, starting at the angle (scale has no effect); noise uses smooth random noise as the position on the gradient (seed, roughness, scale = feature size, angle turns it, the centre moves it)."),
            Param::opt("angle", Ty::Num { min: -360.0, max: 360.0 }, "gradient and pattern: degrees; 0 = left to right."),
            Param::opt("scale", Ty::Num { min: 0.05, max: 1000.0 }, "gradient: reach in percent (10-1000, 100 = default); pattern: repeat length in pixels for stripes/checks/dots/grid (2-200), enlargement for a picture (0.05-16)."),
            Param::opt("center_x", Ty::Num { min: 0.0, max: 1.0 }, "gradient: centre as a fraction of the canvas width."),
            Param::opt("center_y", Ty::Num { min: 0.0, max: 1.0 }, "gradient: centre as a fraction of the canvas height."),
            Param::opt("reverse", Ty::Bool, "gradient: swap the ends."),
            Param::opt("seed", Ty::Int { min: 0, max: 1_000_000 }, "gradient shape noise: the random seed."),
            Param::opt("roughness", Ty::Num { min: 0.0, max: 1.0 }, "gradient shape noise: 0 = smooth blobs, 1 = lots of fine detail."),
            Param::opt("preset", Ty::Str, "gradient: the name of a gradient preset (gradient_preset_list) whose colour stops are used; stops given as well win."),
            Param::opt("stops", Ty::Strings, "gradient: colour stops as \"position:#rrggbb\" or \"position:#rrggbbaa\" texts, 2 to 8, position 0 to 1, e.g. [\"0:#ff0000\", \"1:#0000ff\"]."),
            Param::opt("pattern", Ty::Str, "pattern: stripes, checks, dots or grid, or the name of a picture in the pattern library (pattern_list)."),
            Param::opt("color_a", Ty::Color, "pattern (not a picture): first colour."),
            Param::opt("color_b", Ty::Color, "pattern (not a picture): second colour."),
            Param::opt("offset_x", Ty::Num { min: -1_000_000.0, max: 100_000.0 }, "pattern: move it, pixels."),
            Param::opt("offset_y", Ty::Num { min: -1_000_000.0, max: 100_000.0 }, "pattern: move it, pixels."),
        ]
    };
}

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

const FILL_ADD: &[Param] = cat!(
    [
        Param::req(
            "kind",
            Ty::Enum(&["solid", "gradient", "pattern"]),
            "What it fills with."
        ),
        Param::opt("name", Ty::Str, "Layer name."),
        Param::opt("parent", Ty::Layer, "A group to put it in.")
    ],
    fill_settings!()
);
const FILL_SET: &[Param] = cat!(
    [
        LAYER,
        Param::opt(
            "kind",
            Ty::Enum(&["solid", "gradient", "pattern"]),
            "Change to another kind (the other settings start from their defaults)."
        )
    ],
    fill_settings!()
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "gradient_preset_list",
        group: Group::Read,
        summary: "The gradient presets: built-in ones and the person's own.",
        help: "Use a name as the \"preset\" of layer_add_fill or fill_set (kind gradient). Each \
               preset lists its colour stops as \"position:#rrggbbaa\" texts, the same form \
               the \"stops\" setting takes.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: gradient_preset_list,
    },
    Spec {
        name: "gradient_preset_save",
        group: Group::Settings,
        summary: "Save colour stops as a gradient preset in the person's preset library.",
        help: "Writes the presets file in the program's config folder, so it needs the settings \
               permission. A preset with the same name of the person's own is replaced; the \
               names of built-in presets cannot be used.",
        params: &[
            Param::req(
                "name",
                Ty::Str,
                "The preset's name (40 characters at most).",
            ),
            Param::req(
                "stops",
                Ty::Strings,
                "2 to 8 colour stops as \"position:#rrggbb\" or \"position:#rrggbbaa\" texts.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: gradient_preset_save,
    },
    Spec {
        name: "gradient_preset_delete",
        group: Group::Settings,
        summary: "Delete one of the person's own gradient presets.",
        help: "Built-in presets cannot be deleted.",
        params: &[Param::req("name", Ty::Str, "The preset's name.")],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: gradient_preset_delete,
    },
    Spec {
        name: "pattern_list",
        group: Group::Read,
        summary: "The patterns that can fill a layer: built-in ones and the pattern library.",
        help: "Use a name as the \"pattern\" of layer_add_fill or fill_set.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: pattern_list,
    },
    Spec {
        name: "layer_add_fill",
        group: Group::Edit,
        summary: "Add a fill layer: a solid colour, a gradient or a pattern covering the page.",
        help: "A fill layer has no pixels: it is drawn from its settings, always sharp. It can \
               have a mask, opacity and blend mode like any layer. Returns its id.",
        params: FILL_ADD,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_add_fill,
    },
    Spec {
        name: "fill_set",
        group: Group::Edit,
        summary: "Change what a fill layer fills with.",
        help: "Only the settings you give change (unless you change the kind).",
        params: FILL_SET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: fill_set,
    },
    Spec {
        name: "mask_add",
        group: Group::Edit,
        summary: "Give a layer a layer mask (replacing one it has).",
        help: "reveal_all shows everything, hide_all hides everything (then paint white into \
               it with mask_fill_rect), from_selection shows the selected pixels.",
        params: &[
            LAYER,
            Param::req(
                "mode",
                Ty::Enum(&["reveal_all", "hide_all", "from_selection"]),
                "The start.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: mask_add,
    },
    Spec {
        name: "mask_remove",
        group: Group::Edit,
        summary: "Delete a layer's mask.",
        help: "",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: mask_remove,
    },
    Spec {
        name: "mask_set_enabled",
        group: Group::Edit,
        summary: "Switch a layer's mask on or off without deleting it.",
        help: "",
        params: &[
            LAYER,
            Param::req("enabled", Ty::Bool, "true = the mask works."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: mask_set_enabled,
    },
    Spec {
        name: "mask_invert",
        group: Group::Edit,
        summary: "Invert a layer's mask.",
        help: "",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: mask_invert,
    },
    Spec {
        name: "mask_fill_rect",
        group: Group::Edit,
        summary: "Paint a rectangle of a layer's mask with one value.",
        help: "255 shows the layer, 0 hides it, in between is partly. The rectangle is in \
               canvas pixels.",
        params: &[
            LAYER,
            Param::req("rect", Ty::Rect, ""),
            Param::req(
                "value",
                Ty::Int { min: 0, max: 255 },
                "255 = visible, 0 = hidden.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: mask_fill_rect,
    },
    Spec {
        name: "layer_set_blend_if",
        group: Group::Edit,
        summary: "Blend ranges: hide the layer where it or what is below is too bright or dark.",
        help: "Each range is four numbers on a 0 to 255 scale of brightness: the layer fades in \
               between the first two and out between the last two. [0,0,255,255] lets \
               everything through. Use reset to remove both.",
        params: &[
            LAYER,
            Param::opt(
                "this_layer",
                Ty::Numbers,
                "Four numbers for the layer's own brightness.",
            ),
            Param::opt(
                "layer_below",
                Ty::Numbers,
                "Four numbers for what is below.",
            ),
            Param::opt("reset", Ty::Bool, "true removes the blend ranges."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_blend_if,
    },
    Spec {
        name: "layer_transform",
        group: Group::Edit,
        summary: "Move, scale and rotate a layer (non-destructive; shapes are re-drawn sharp).",
        help: "Applied on top of the layer's present position: first scale and rotate about the \
               centre of its content (or the pivot), then move. Returns the new bounds.",
        params: &[
            LAYER,
            Param::opt(
                "move_x",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Pixels to the right.",
            ),
            Param::opt(
                "move_y",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Pixels down.",
            ),
            Param::opt(
                "scale_x",
                Ty::Num {
                    min: 0.001,
                    max: 1000.0,
                },
                "Factor, 1 = same.",
            ),
            Param::opt(
                "scale_y",
                Ty::Num {
                    min: 0.001,
                    max: 1000.0,
                },
                "Factor; default = scale_x.",
            ),
            Param::opt(
                "rotate",
                Ty::Num {
                    min: -3600.0,
                    max: 3600.0,
                },
                "Degrees clockwise.",
            ),
            Param::opt(
                "pivot_x",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas x of the pivot.",
            ),
            Param::opt(
                "pivot_y",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas y of the pivot.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_transform,
    },
    Spec {
        name: "layer_move_to",
        group: Group::Edit,
        summary: "Move a layer so that the top-left corner of its content is at a point.",
        help: "Canvas pixels. Returns the new bounds.",
        params: &[
            LAYER,
            Param::req(
                "x",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas x.",
            ),
            Param::req(
                "y",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas y.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_move_to,
    },
    Spec {
        name: "layer_add_picture",
        group: Group::Edit,
        summary: "Add a layer with a picture given as PNG or JPEG data (base64).",
        help: "For files on disk use the file commands. The picture is placed centred, or with \
               its top-left corner at x, y. At most 40 megapixels. Returns its id.",
        params: &[
            Param::req("data", Ty::Str, "The picture file as base64 text."),
            Param::opt("name", Ty::Str, "Layer name."),
            Param::opt(
                "x",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas x of the top-left corner.",
            ),
            Param::opt(
                "y",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas y of the top-left corner.",
            ),
            Param::opt("parent", Ty::Layer, "A group to put it in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_add_picture,
    },
    Spec {
        name: "paint_flood",
        group: Group::Edit,
        summary: "Fill an area of similar colour with a colour (the paint bucket).",
        help: "Starts at x, y of the layer's own pixels and spreads to similar pixels. \
               tolerance is the biggest difference per channel, 0 to 255.",
        params: &[
            LAYER,
            Param::req(
                "x",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas x.",
            ),
            Param::req(
                "y",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas y.",
            ),
            Param::req("color", Ty::Color, "The fill colour."),
            Param::opt("tolerance", Ty::Int { min: 0, max: 255 }, "Default 32."),
            Param::opt(
                "contiguous",
                Ty::Bool,
                "Only connected pixels (default true).",
            ),
            Param::opt("opacity", Ty::Num { min: 0.0, max: 1.0 }, "Default 1."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_flood,
    },
];

fn pattern_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    ui.patterns.ensure_loaded();
    let library: Vec<_> = ui
        .patterns
        .items
        .iter()
        .map(|i| {
            json!({"name": i.image.name, "size": [i.image.width, i.image.height], "yours": i.file.is_some()})
        })
        .collect();
    Ok(Out::json(json!({
        "built_in_rules": ["stripes", "checks", "dots", "grid"],
        "library": library,
    })))
}

pub(super) fn stop_text(s: &Stop) -> String {
    let e = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "{:.3}:#{:02x}{:02x}{:02x}{:02x}",
        s.pos,
        e(s.color[0]),
        e(s.color[1]),
        e(s.color[2]),
        e(s.alpha)
    )
}

fn gradient_preset_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .gradient_presets
        .all()
        .into_iter()
        .map(|(p, yours)| {
            json!({
                "name": p.name,
                "yours": yours,
                "stops": p.stops.iter().map(stop_text).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Out::json(json!({"presets": list})))
}

fn gradient_preset_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    let stops = parse_stops(&a.strings("stops").unwrap_or_default())?;
    ui.gradient_presets
        .save(name, stops)
        .map_err(ApiError::new)?;
    Ok(Out::ok("saved"))
}

fn gradient_preset_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    match ui.gradient_presets.remove(name) {
        Ok(true) => Ok(Out::ok("deleted")),
        Ok(false) => Err(ApiError::new(format!(
            "no preset of yours called \"{name}\" (built-in presets cannot be deleted)"
        ))),
        Err(e) => Err(ApiError::new(e)),
    }
}

fn parse_stops(texts: &[&str]) -> Result<Vec<Stop>, ApiError> {
    if texts.len() < 2 || texts.len() > MAX_STOPS {
        return Err(ApiError::new(format!(
            "a gradient needs 2 to {MAX_STOPS} stops"
        )));
    }
    texts
        .iter()
        .map(|t| {
            let (pos, col) = t.split_once(':').ok_or_else(|| {
                ApiError::new(format!(
                    "\"{t}\" is not a stop: write \"position:#rrggbb\", e.g. \"0.5:#ff8800\""
                ))
            })?;
            let pos: f32 = pos
                .trim()
                .parse()
                .map_err(|_| ApiError::new(format!("\"{pos}\" is not a position from 0 to 1")))?;
            let c = parse_color(col)
                .ok_or_else(|| ApiError::new(format!("\"{col}\" is not a colour like #ff8800")))?;
            Ok(Stop {
                pos,
                color: [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                ],
                alpha: f32::from(c[3]) / 255.0,
            })
        })
        .collect()
}

fn rgb(c: [u8; 4]) -> [f32; 3] {
    [
        f32::from(c[0]) / 255.0,
        f32::from(c[1]) / 255.0,
        f32::from(c[2]) / 255.0,
    ]
}

const BUILTIN: [&str; 4] = ["stripes", "checks", "dots", "grid"];

/// A fill from the settings given, starting from `base` when its kind is the same.
fn build_fill(ui: &mut Ui, a: &Args, base: Option<FillData>) -> Result<FillData, ApiError> {
    let kind = a.text("kind").unwrap_or(match &base {
        Some(FillData::Gradient { .. }) => "gradient",
        Some(FillData::Pattern { .. }) => "pattern",
        _ => "solid",
    });
    let same = |b: &Option<FillData>| match (kind, b) {
        ("solid", Some(FillData::Solid { .. }))
        | ("gradient", Some(FillData::Gradient { .. }))
        | ("pattern", Some(FillData::Pattern { .. })) => b.clone(),
        _ => None,
    };
    let base = same(&base);
    // Settings of the other kinds are mistakes worth telling about.
    let wrong = |names: &[&str]| -> Result<(), ApiError> {
        for n in names {
            if a.has(n) {
                return Err(ApiError::new(format!(
                    "a {kind} fill has no setting \"{n}\""
                )));
            }
        }
        Ok(())
    };
    match kind {
        "solid" => {
            wrong(&[
                "shape",
                "scale",
                "center_x",
                "center_y",
                "reverse",
                "stops",
                "pattern",
                "color_a",
                "color_b",
                "offset_x",
                "offset_y",
                "angle",
                "seed",
                "roughness",
                "preset",
            ])?;
            let (mut color, mut alpha) = match base {
                Some(FillData::Solid { color, alpha }) => (color, alpha),
                _ => ([0.5; 3], 1.0),
            };
            if let Some(c) = a.color("color") {
                color = rgb(c);
                if c[3] != 255 {
                    alpha = f32::from(c[3]) / 255.0;
                }
            }
            if let Some(v) = a.num("alpha") {
                alpha = v as f32;
            }
            Ok(FillData::Solid { color, alpha })
        }
        "gradient" => {
            wrong(&[
                "color", "alpha", "pattern", "color_a", "color_b", "offset_x", "offset_y",
            ])?;
            let FillData::Gradient {
                mut shape,
                mut angle,
                mut scale,
                mut center,
                mut reverse,
                mut stops,
                mut seed,
                mut roughness,
            } = base.unwrap_or_else(|| FillData::gradient([0.1, 0.1, 0.5], [0.95, 0.6, 0.2]))
            else {
                return Err(ApiError::new("not a gradient"));
            };
            if let Some(s) = a.text("shape") {
                shape = GradientShape::ALL
                    .iter()
                    .copied()
                    .find(|g| g.label().eq_ignore_ascii_case(s))
                    .unwrap_or(shape);
            }
            if let Some(v) = a.num("angle") {
                angle = v as f32;
            }
            if let Some(v) = a.num("scale") {
                scale = v as f32;
            }
            if let Some(v) = a.num("center_x") {
                center[0] = v as f32;
            }
            if let Some(v) = a.num("center_y") {
                center[1] = v as f32;
            }
            if let Some(v) = a.flag("reverse") {
                reverse = v;
            }
            if let Some(v) = a.int("seed") {
                seed = v.clamp(0, 1_000_000) as u32;
            }
            if let Some(v) = a.num("roughness") {
                roughness = v as f32;
            }
            if let Some(name) = a.text("preset") {
                stops = ui
                    .gradient_presets
                    .find(name)
                    .ok_or_else(|| {
                        ApiError::new(format!(
                            "no gradient preset \"{name}\"; gradient_preset_list shows them"
                        ))
                    })?
                    .stops
                    .clone();
            }
            if let Some(t) = a.strings("stops") {
                stops = parse_stops(&t)?;
            }
            Ok(FillData::Gradient {
                shape,
                angle,
                scale,
                center,
                reverse,
                stops,
                seed,
                roughness,
            })
        }
        _ => {
            wrong(&[
                "color",
                "alpha",
                "shape",
                "center_x",
                "center_y",
                "reverse",
                "stops",
                "seed",
                "roughness",
                "preset",
            ])?;
            let (mut source, mut scale, mut angle, mut offset) = match base {
                Some(FillData::Pattern {
                    source,
                    scale,
                    angle,
                    offset,
                }) => (source, scale, angle, offset),
                _ => (
                    PatternSource::Builtin {
                        kind: 1,
                        a: [0.2; 3],
                        b: [0.9; 3],
                    },
                    16.0,
                    0.0,
                    [0.0; 2],
                ),
            };
            if let Some(name) = a.text("pattern") {
                let lower = name.to_ascii_lowercase();
                if let Some(k) = BUILTIN.iter().position(|b| *b == lower) {
                    let (ca, cb) = match &source {
                        PatternSource::Builtin { a, b, .. } => (*a, *b),
                        PatternSource::Image(_) => ([0.2; 3], [0.9; 3]),
                    };
                    source = PatternSource::Builtin {
                        kind: k as u32,
                        a: ca,
                        b: cb,
                    };
                    scale = scale.clamp(2.0, 200.0);
                } else {
                    ui.patterns.ensure_loaded();
                    let found = ui
                        .patterns
                        .items
                        .iter()
                        .find(|i| i.image.name.eq_ignore_ascii_case(name))
                        .ok_or_else(|| {
                            ApiError::new(format!(
                                "there is no pattern \"{name}\"; pattern_list shows them"
                            ))
                        })?;
                    source = PatternSource::Image(found.image.clone());
                    if !a.has("scale") {
                        scale = 1.0;
                    }
                }
            }
            if let PatternSource::Builtin { a: ca, b: cb, .. } = &mut source {
                if let Some(c) = a.color("color_a") {
                    *ca = rgb(c);
                }
                if let Some(c) = a.color("color_b") {
                    *cb = rgb(c);
                }
            } else {
                wrong(&["color_a", "color_b"])?;
            }
            if let Some(v) = a.num("scale") {
                scale = v as f32;
            }
            if let Some(v) = a.num("angle") {
                angle = v as f32;
            }
            if let Some(v) = a.num("offset_x") {
                offset[0] = v as f32;
            }
            if let Some(v) = a.num("offset_y") {
                offset[1] = v as f32;
            }
            Ok(FillData::Pattern {
                source,
                scale,
                angle,
                offset,
            })
        }
    }
}

fn layer_add_fill(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let fill = build_fill(ui, a, None)?;
    let parent = if a.has("parent") {
        let g = a.layer(ui, "parent")?;
        if !ui.doc.layer(g).is_some_and(|l| l.kind.is_container()) {
            return Err(ApiError::new(format!("layer {} is not a group", g.0)));
        }
        Some(g)
    } else {
        None
    };
    let name = a.text("name").unwrap_or(fill.label()).to_string();
    let mut cmd = AddFillLayer::new(parent, name, fill);
    cmd.apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let id = cmd.result();
    ui.api_record(Box::new(cmd));
    if let Some(id) = id {
        ui.select_only(id);
    }
    Ok(Out::json(json!({"ok": true, "layer": id.map(|i| i.0)})))
}

fn fill_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let current = ui
        .doc
        .fill(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not a fill layer", id.0)))?;
    let fill = build_fill(ui, a, Some(current))?;
    ui.api_apply(Box::new(SetFill::new(id, fill)))?;
    Ok(Out::ok("changed"))
}

/// Layers that can have a mask, and not a locked one.
fn maskable(ui: &Ui, id: LayerId) -> Result<(), ApiError> {
    let l = ui
        .doc
        .layer(id)
        .ok_or_else(|| ApiError::new("no such layer"))?;
    if l.locked {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    if matches!(
        l.kind,
        LayerKind::Vector | LayerKind::Text | LayerKind::Pattern | LayerKind::Mask
    ) {
        return Err(ApiError::new(format!("layer {} cannot have a mask", id.0)));
    }
    Ok(())
}

fn mask_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    maskable(ui, id)?;
    let (w, h) = ui.doc.canvas_size();
    let mask = match a.text("mode").unwrap_or("reveal_all") {
        "hide_all" => LayerMask::hide_all(w, h),
        "from_selection" => match ui.doc.selection() {
            Some(s) => LayerMask::from_selection(s),
            None => {
                return Err(ApiError::new(
                    "there is no pixel selection: make one with selection_rect first",
                ));
            }
        },
        _ => LayerMask::reveal_all(w, h),
    };
    ui.api_apply(Box::new(SetMask::new("Add mask", id, Some(mask))))?;
    Ok(Out::ok("mask added"))
}

fn mask_remove(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    maskable(ui, id)?;
    if ui.doc.mask(id).is_none() {
        return Err(ApiError::new(format!("layer {} has no mask", id.0)));
    }
    ui.api_apply(Box::new(SetMask::new("Delete mask", id, None)))?;
    Ok(Out::ok("mask removed"))
}

fn mask_set_enabled(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.mask(id).is_none() {
        return Err(ApiError::new(format!("layer {} has no mask", id.0)));
    }
    ui.api_apply(Box::new(SetMaskEnabled::new(
        id,
        a.flag("enabled").unwrap_or(true),
    )))?;
    Ok(Out::ok("done"))
}

fn mask_invert(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    maskable(ui, id)?;
    let mut mask = ui
        .doc
        .mask(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} has no mask", id.0)))?;
    mask.invert();
    ui.api_apply(Box::new(SetMask::new("Invert mask", id, Some(mask))))?;
    Ok(Out::ok("inverted"))
}

fn mask_fill_rect(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    maskable(ui, id)?;
    let mut mask = ui.doc.mask(id).cloned().ok_or_else(|| {
        ApiError::new(format!("layer {} has no mask: add one with mask_add", id.0))
    })?;
    let [rx, ry, rw, rh] = a.rect("rect").unwrap_or([0.0; 4]);
    let value = a.int("value").unwrap_or(255) as u8;
    let (mw, mh) = (i64::from(mask.width()), i64::from(mask.height()));
    let (x0, y0) = (
        (rx.floor() as i64).clamp(0, mw),
        (ry.floor() as i64).clamp(0, mh),
    );
    let (x1, y1) = (
        ((rx + rw).ceil() as i64).clamp(0, mw),
        ((ry + rh).ceil() as i64).clamp(0, mh),
    );
    if x1 <= x0 || y1 <= y0 {
        return Err(ApiError::new("the rectangle is outside the mask"));
    }
    let ts = i64::from(nvp_core::TILE_SIZE);
    for y in y0..y1 {
        for x in x0..x1 {
            if mask.value(x as u32, y as u32) != value {
                let tile = mask.tile_for_edit(((x / ts) as u32, (y / ts) as u32));
                tile[((y % ts) * ts + x % ts) as usize] = value;
            }
        }
    }
    ui.api_apply(Box::new(SetMask::new("Paint mask", id, Some(mask))))?;
    Ok(Out::ok("painted"))
}

fn four(v: Vec<f64>, what: &str) -> Result<[f32; 4], ApiError> {
    if v.len() != 4 {
        return Err(ApiError::new(format!("{what} needs exactly four numbers")));
    }
    Ok([v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32])
}

fn layer_set_blend_if(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let value = if a.flag("reset") == Some(true) {
        None
    } else {
        let mut b = ui
            .doc
            .layer(id)
            .and_then(|l| l.blend_if)
            .unwrap_or_default();
        if let Some(v) = a.numbers("this_layer") {
            b.this = four(v, "this_layer")?;
        }
        if let Some(v) = a.numbers("layer_below") {
            b.under = four(v, "layer_below")?;
        }
        let b: BlendIf = b.cleaned();
        (!b.is_open()).then_some(b)
    };
    ui.api_apply(Box::new(SetBlendIf::new(id, value)))?;
    Ok(Out::ok("done"))
}

fn bounds_json(ui: &Ui, id: LayerId) -> serde_json::Value {
    ui.doc
        .canvas_bounds(id)
        .map_or(serde_json::Value::Null, |b| {
            json!([
                b.x0.round(),
                b.y0.round(),
                (b.x1 - b.x0).round(),
                (b.y1 - b.y0).round()
            ])
        })
}

/// Sets a layer's transform (shapes are baked sharp), as an agent command.
fn set_layer_transform(ui: &mut Ui, id: LayerId, now: Transform) -> Result<(), ApiError> {
    match ui.transform_command(id, now) {
        Some(cmd) => ui.api_apply(cmd),
        None => ui.api_apply(Box::new(SetTransform::new(id, now))),
    }
}

fn movable(ui: &Ui, id: LayerId) -> Result<(), ApiError> {
    let l = ui
        .doc
        .layer(id)
        .ok_or_else(|| ApiError::new("no such layer"))?;
    if l.locked {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    if matches!(
        l.kind,
        LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill
    ) {
        return Err(ApiError::new(format!(
            "layer {} cannot be moved: it acts on the whole page",
            id.0
        )));
    }
    Ok(())
}

fn layer_transform(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    movable(ui, id)?;
    let b = ui
        .doc
        .canvas_bounds(id)
        .ok_or_else(|| ApiError::new(format!("layer {} has no content to transform", id.0)))?;
    let pivot = (
        a.num("pivot_x").map_or((b.x0 + b.x1) / 2.0, |v| v as f32),
        a.num("pivot_y").map_or((b.y0 + b.y1) / 2.0, |v| v as f32),
    );
    let sx = a.num("scale_x").unwrap_or(1.0) as f32;
    let sy = a.num("scale_y").map_or(sx, |v| v as f32);
    let mut delta = Transform::scale_about(sx, sy, pivot);
    if let Some(deg) = a.num("rotate") {
        delta = delta.then(Transform::rotate_about(deg as f32, pivot));
    }
    delta = delta.then(Transform::translate(
        a.num("move_x").unwrap_or(0.0) as f32,
        a.num("move_y").unwrap_or(0.0) as f32,
    ));
    let current = ui
        .doc
        .layer(id)
        .map_or(Transform::IDENTITY, |l| l.transform);
    set_layer_transform(ui, id, current.then(delta))?;
    Ok(Out::json(
        json!({"ok": true, "bounds": bounds_json(ui, id)}),
    ))
}

fn layer_move_to(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    movable(ui, id)?;
    let b = ui
        .doc
        .canvas_bounds(id)
        .ok_or_else(|| ApiError::new(format!("layer {} has no content to move", id.0)))?;
    let (dx, dy) = (
        a.num("x").unwrap_or(0.0) as f32 - b.x0,
        a.num("y").unwrap_or(0.0) as f32 - b.y0,
    );
    let current = ui
        .doc
        .layer(id)
        .map_or(Transform::IDENTITY, |l| l.transform);
    set_layer_transform(ui, id, current.then(Transform::translate(dx, dy)))?;
    Ok(Out::json(
        json!({"ok": true, "bounds": bounds_json(ui, id)}),
    ))
}

fn layer_add_picture(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let text = a.text("data").unwrap_or("");
    let bytes = nvp_core::base64::decode(text.trim())
        .ok_or_else(|| ApiError::new("\"data\" is not valid base64"))?;
    let img = nvp_io::decode_image_bytes(&bytes, 40_000_000)
        .map_err(|e| ApiError::new(format!("the picture cannot be read: {e}")))?;
    let (img, reduced) = img.fit_within(ui.gpu_max_side.max(8192));
    let parent = if a.has("parent") {
        Some(a.layer(ui, "parent")?)
    } else {
        None
    };
    let name = a.text("name").unwrap_or("Picture").to_string();
    let mut place = PlaceImage::new(name, parent, (img.width, img.height), img.data);
    place
        .apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let id = place.id();
    let mut done: Vec<Box<dyn Command>> = vec![Box::new(place)];
    if let Some(id) = id
        && (a.has("x") || a.has("y"))
        && let Some(b) = ui.doc.canvas_bounds(id)
    {
        let (dx, dy) = (
            a.num("x").map_or(0.0, |v| v as f32 - b.x0),
            a.num("y").map_or(0.0, |v| v as f32 - b.y0),
        );
        let current = ui
            .doc
            .layer(id)
            .map_or(Transform::IDENTITY, |l| l.transform);
        let mut t = SetTransform::new(id, current.then(Transform::translate(dx, dy)));
        if t.apply(&mut ui.doc).is_ok() {
            done.push(Box::new(t));
        }
    }
    ui.api_record(Box::new(Batch::applied("Add picture", done)));
    if let Some(id) = id {
        ui.select_only(id);
    }
    Ok(Out::json(
        json!({"ok": true, "layer": id.map(|i| i.0), "reduced": reduced, "bounds": id.map(|i| bounds_json(ui, i))}),
    ))
}

pub(super) fn plain_pixel_layer(ui: &Ui, id: LayerId) -> Result<(), ApiError> {
    let plain = ui.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Pixel)
        && ui.doc.text(id).is_none()
        && ui.doc.vector(id).is_none()
        && ui.doc.table(id).is_none()
        && ui.doc.imageframe(id).is_none();
    if !plain {
        return Err(ApiError::new(format!(
            "layer {} is not a plain pixel layer (text, shapes, tables, picture frames, groups and adjustments have their own commands)",
            id.0
        )));
    }
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    if !ui.doc.effective_transform(id).is_identity() {
        return Err(ApiError::new(format!(
            "layer {} has been moved, scaled or rotated: layer_transform it back or apply the transform first",
            id.0
        )));
    }
    Ok(())
}

fn paint_flood(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    plain_pixel_layer(ui, id)?;
    let (x, y) = (
        a.int("x").unwrap_or(0) as u32,
        a.int("y").unwrap_or(0) as u32,
    );
    let c = a.color("color").unwrap_or([0, 0, 0, 255]);
    let (w, h) = ui.doc.canvas_size();
    if x >= w || y >= h {
        return Err(ApiError::new(format!(
            "the canvas is {w} x {h}: that point is outside it"
        )));
    }
    let mut region = {
        let img = ui
            .doc
            .pixels(id)
            .ok_or_else(|| ApiError::new("no pixels"))?;
        nvp_raster::magic_wand(
            img,
            x,
            y,
            a.int("tolerance").unwrap_or(32) as u8,
            a.flag("contiguous").unwrap_or(true),
        )
    };
    if let Some(sel) = ui.doc.selection() {
        region.combine(sel, nvp_core::SelectOp::Intersect);
    }
    let mut rec = StrokeRecorder::new(id);
    let opacity = a.num("opacity").unwrap_or(1.0) as f32 * (f32::from(c[3]) / 255.0);
    if let Some(img) = ui.doc.pixels_mut(id) {
        nvp_raster::fill_mask(img, &mut rec, &region, [c[0], c[1], c[2]], opacity, false);
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => ui.api_record(Box::new(cmd.labelled("Fill"))),
        None => return Err(ApiError::new("nothing was filled")),
    }
    Ok(Out::ok("filled"))
}
