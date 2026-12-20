//! The Pro timeline for agents: ready-made animations (`anim_apply`), named eases, copy and
//! paste of keys, auto-orient and motion-path tangents, shape keys (path morph), trim paths and
//! repeaters, animated masks, track mattes and text animators.

use serde_json::json;

use nvp_core::anim::{EASE_IDS, Prop, ShapeTarget, Time};
use nvp_core::textanim::{SelShape, SelUnits, TextAnimator};
use nvp_core::{LayerId, MatteMode, Repeater, Trim};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::animui::AnimPreset;
use crate::app::Ui;

const SHAPES: [&str; 5] = ["square", "ramp_up", "ramp_down", "triangle", "smooth"];
const UNITS: [&str; 3] = ["characters", "words", "lines"];
const MATTES: [&str; 5] = ["none", "alpha", "alpha_inverted", "luma", "luma_inverted"];
const MASKS: [&str; 3] = ["rectangle", "ellipse", "none"];
const TARGETS: [&str; 2] = ["path", "mask_path"];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "anim_apply",
        group: Group::Edit,
        summary: "Put a ready-made animation on layers, starting at the playhead (one undo step).",
        help: "preset: glide_in, pop_in, fade_out (any layer), bounce_in (drops in from above \
               and bounces), spring_pop (scale springs past full size and settles), draw_on \
               (a shape's outline draws itself: trim end 0 to 1), typewriter (a text's letters \
               appear one by one, through a text animator), text_rise (letters rise and fade \
               in one after the other). seconds is how long it takes (default 0.8). Layers \
               default to the selection. Answers the layers animated.",
        params: &[
            Param::req("preset", Ty::Enum(&AnimPreset::IDS), "The animation."),
            Param::opt(
                "layers",
                Ty::Layers,
                "Layers to animate (default: the selection).",
            ),
            Param::opt(
                "seconds",
                Ty::Num {
                    min: 0.05,
                    max: 600.0,
                },
                "How long the animation takes.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_apply,
    },
    Spec {
        name: "anim_ease_set",
        group: Group::Edit,
        summary: "Give keys a named ease from the library (one undo step).",
        help: "ease is one of the library: linear, hold, easy_ease, ease_in, ease_out, \
               ease_in_out, sine/quad/cubic/quart/expo/circ variants (sine_in, quad_out, \
               cubic_in_out ...), anticipate, overshoot, anticipate_overshoot, back_in, \
               back_out, spring, spring_soft, elastic, bounce_in, bounce_out, bounce_in_out. \
               The segments next to the keys at the given frames (default: every key of the \
               property) take the ease.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, "The property (as anim_set)."),
            Param::req("ease", Ty::Enum(&EASE_IDS), "The ease."),
            Param::opt("frames", Ty::Numbers, "Frames of the keys (default: all)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_ease_set,
    },
    Spec {
        name: "anim_keys_copy",
        group: Group::Read,
        summary: "Copy keys of a property (for anim_keys_paste).",
        help: "Copies the keys at frames (default: all keys of the property). Times are kept \
               relative to the first copied key. Changes nothing.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, "The property (as anim_set)."),
            Param::opt("frames", Ty::Numbers, "Frames of the keys (default: all)."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_keys_copy,
    },
    Spec {
        name: "anim_keys_paste",
        group: Group::Edit,
        summary: "Paste copied keys on layers from a frame on (one undo step).",
        help: "The first copied key lands on frame (default: the playhead). Layers default to \
               the selection; properties a layer does not have are skipped. Answers the number \
               of keys put.",
        params: &[
            Param::opt(
                "layers",
                Ty::Layers,
                "Layers to paste onto (default: the selection).",
            ),
            Param::opt(
                "frame",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Frame of the first key.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_keys_paste,
    },
    Spec {
        name: "anim_orient",
        group: Group::Edit,
        summary: "Turn a layer along its motion path (auto-orient), or stop (one undo step).",
        help: "The layer's rotation is added to the direction its position moves in at every \
               moment. Needs an animated position to have an effect.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("on", Ty::Bool, "Orient along the path."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_orient,
    },
    Spec {
        name: "anim_key_tangent",
        group: Group::Edit,
        summary: "Bend the motion path at a position key (spatial bezier handles).",
        help: "tan_in and tan_out are the handles as x, y offsets from the key in the layer's \
               parent space: the path arrives along tan_in and leaves along tan_out. [0, 0] \
               makes the path straight there. One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req(
                "frame",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Frame of the position key.",
            ),
            Param::opt("tan_in", Ty::Numbers, "x, y of the arriving handle."),
            Param::opt("tan_out", Ty::Numbers, "x, y of the leaving handle."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_key_tangent,
    },
    Spec {
        name: "anim_shape_key",
        group: Group::Edit,
        summary: "Key a shape's outline (or an animated mask's shape) at the playhead.",
        help: "target path keys the outline of a shape layer, mask_path the shape of the \
               layer's animated mask (layer_mask_shape). Between keys the outline morphs: \
               outlines with the same nodes blend node by node, others are given matching \
               nodes first. Change the outline (shape_path_set, the Node tool) at another \
               frame: the change becomes a key there. One undo step; answers the number of \
               shape keys.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::opt("target", Ty::Enum(&TARGETS), "path (default) or mask_path."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_shape_key,
    },
    Spec {
        name: "shape_trim",
        group: Group::Edit,
        summary: "Trim a shape's outline to a part of its length (trim paths).",
        help: "start and end are fractions 0..1 of the length of each path of the outline; \
               offset turns the part round the path (in whole lengths). start 0 and end 1 is \
               the whole outline. Animate shape/trim_start, shape/trim_end and \
               shape/trim_offset with anim_set (draw-on: trim_end from 0 to 1). Only the \
               outline is trimmed, not the fill. One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "A shape layer with an outline."),
            Param::opt("start", Ty::Num { min: 0.0, max: 1.0 }, "Start fraction."),
            Param::opt("end", Ty::Num { min: 0.0, max: 1.0 }, "End fraction."),
            Param::opt(
                "offset",
                Ty::Num {
                    min: -100.0,
                    max: 100.0,
                },
                "Offset in lengths.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_trim,
    },
    Spec {
        name: "shape_repeater",
        group: Group::Edit,
        summary: "Repeat a shape: copies, each moved, turned and scaled from the one before.",
        help: "copies counts the shape itself (1 = no copies; fractions fade nothing, they \
               round). offset_x, offset_y in pixels, rotation in degrees and scale as a factor \
               are applied per copy about the shape's middle. remove: true takes the repeater \
               away. Animate shape/repeat_copies, shape/repeat_offset, shape/repeat_rotation \
               and shape/repeat_scale with anim_set. One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "A shape layer."),
            Param::opt(
                "copies",
                Ty::Num {
                    min: 1.0,
                    max: 500.0,
                },
                "Number of copies.",
            ),
            Param::opt(
                "offset_x",
                Ty::Num {
                    min: -100_000.0,
                    max: 100_000.0,
                },
                "Move per copy.",
            ),
            Param::opt(
                "offset_y",
                Ty::Num {
                    min: -100_000.0,
                    max: 100_000.0,
                },
                "Move per copy.",
            ),
            Param::opt(
                "rotation",
                Ty::Num {
                    min: -3600.0,
                    max: 3600.0,
                },
                "Turn per copy.",
            ),
            Param::opt(
                "scale",
                Ty::Num {
                    min: 0.01,
                    max: 100.0,
                },
                "Scale per copy.",
            ),
            Param::opt("remove", Ty::Bool, "Take the repeater away."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_repeater,
    },
    Spec {
        name: "layer_mask_shape",
        group: Group::Edit,
        summary: "Give a layer an animated mask (a shape you can key), or take it away.",
        help: "shape rectangle or ellipse covers the layer's content (the canvas for layers \
               without pixels); none removes the animated mask. expansion (pixels, negative \
               shrinks), feather (pixels), opacity (0..1) and invert shape the mask. Animate \
               mask/expansion, mask/feather and mask/opacity with anim_set and the shape with \
               anim_shape_key target mask_path. Replaces the layer's mask. One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::opt(
                "shape",
                Ty::Enum(&MASKS),
                "rectangle (default), ellipse or none.",
            ),
            Param::opt(
                "expansion",
                Ty::Num {
                    min: -500.0,
                    max: 500.0,
                },
                "Grow or shrink.",
            ),
            Param::opt(
                "feather",
                Ty::Num {
                    min: 0.0,
                    max: 500.0,
                },
                "Softness.",
            ),
            Param::opt(
                "opacity",
                Ty::Num { min: 0.0, max: 1.0 },
                "How strongly it hides.",
            ),
            Param::opt("invert", Ty::Bool, "Hide the inside instead."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_mask_shape,
    },
    Spec {
        name: "layer_matte",
        group: Group::Edit,
        summary: "Use the layer directly above as a track matte (alpha or luma, or inverted).",
        help: "alpha shows the layer where the layer above has pixels, luma where it is \
               bright; the inverted modes the opposite; none turns it off. The matte layer is \
               used up (not drawn on its own). One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer that is matted."),
            Param::req("mode", Ty::Enum(&MATTES), "The matte."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_matte,
    },
    Spec {
        name: "text_animator_add",
        group: Group::Edit,
        summary: "Add a text animator: letters in a range are moved, scaled, turned, faded, \
                  tinted, spaced or blurred.",
        help: "The range selector picks units (characters, words or lines) between start and \
               end (fractions 0..1 of the text) moved by offset; shape says how fully each is \
               picked (square: inside or not; ramp_up, ramp_down, triangle, smooth: gradually). \
               What picked units get: position (x, y pixels), scale (factor), rotation \
               (degrees), opacity (0..1), colour (mixed in by its alpha), tracking (pixels \
               added after each), blur (pixels). Animate text/animator/N/<setting> with \
               anim_set (N from 0). One undo step; answers the animator's number.",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer."),
            Param::opt("shape", Ty::Enum(&SHAPES), "Range shape (default square)."),
            Param::opt(
                "units",
                Ty::Enum(&UNITS),
                "What one unit is (default characters).",
            ),
            Param::opt(
                "start",
                Ty::Num {
                    min: -10.0,
                    max: 10.0,
                },
                "Range start.",
            ),
            Param::opt(
                "end",
                Ty::Num {
                    min: -10.0,
                    max: 10.0,
                },
                "Range end.",
            ),
            Param::opt(
                "offset",
                Ty::Num {
                    min: -10.0,
                    max: 10.0,
                },
                "Range offset.",
            ),
            Param::opt("position", Ty::Numbers, "x, y move of picked units."),
            Param::opt(
                "scale",
                Ty::Num {
                    min: 0.0,
                    max: 100.0,
                },
                "Scale of picked units.",
            ),
            Param::opt(
                "rotation",
                Ty::Num {
                    min: -3600.0,
                    max: 3600.0,
                },
                "Turn of picked units.",
            ),
            Param::opt(
                "opacity",
                Ty::Num { min: 0.0, max: 1.0 },
                "Opacity of picked units.",
            ),
            Param::opt("colour", Ty::Color, "Tint (its alpha is the strength)."),
            Param::opt(
                "tracking",
                Ty::Num {
                    min: -1000.0,
                    max: 1000.0,
                },
                "Extra space.",
            ),
            Param::opt(
                "blur",
                Ty::Num {
                    min: 0.0,
                    max: 200.0,
                },
                "Blur in pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_animator_add,
    },
    Spec {
        name: "text_animator_remove",
        group: Group::Edit,
        summary: "Remove a text animator (and its keys).",
        help: "index counts from 0 in the order they were added. One undo step.",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer."),
            Param::req("index", Ty::Int { min: 0, max: 7 }, "Which animator."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_animator_remove,
    },
];

fn err(e: String) -> ApiError {
    ApiError::new(e)
}

fn layers_or_selection(ui: &mut Ui, a: &Args) -> Result<Vec<LayerId>, ApiError> {
    if a.has("layers") {
        a.layers(ui, "layers")
    } else {
        Ok(ui.selection())
    }
}

fn prop_of(ui: &Ui, a: &Args, layer: LayerId) -> Result<Prop, ApiError> {
    let word = a.text("prop").unwrap_or_default();
    let p =
        Prop::parse(word).ok_or_else(|| ApiError::new(format!("there is no property {word:?}")))?;
    if ui.doc.anim().track(layer, p).is_none() {
        return Err(ApiError::new(format!(
            "{} is not animated on this layer",
            p.id()
        )));
    }
    Ok(p)
}

/// The keys of a property at `frames` (all when absent).
fn keys_of(
    ui: &Ui,
    a: &Args,
    layer: LayerId,
    p: Prop,
) -> Result<Vec<(LayerId, Prop, Time)>, ApiError> {
    let tr = ui
        .doc
        .anim()
        .track(layer, p)
        .cloned()
        .unwrap_or_else(|| unreachable_track(layer, p));
    let fps = ui.doc.anim().setup.fps;
    let keys: Vec<_> = match a.numbers("frames") {
        Some(fr) => fr
            .iter()
            .filter(|f| f.is_finite() && **f >= 0.0)
            .map(|f| fps.frame_time(*f as i64))
            .filter(|t| tr.key_at(*t).is_some())
            .map(|t| (layer, p, t))
            .collect(),
        None => tr.keys.iter().map(|k| (layer, p, k.t)).collect(),
    };
    if keys.is_empty() {
        return Err(ApiError::new("no key of the property is at those frames"));
    }
    Ok(keys)
}

fn unreachable_track(layer: LayerId, p: Prop) -> nvp_core::anim::Track {
    nvp_core::anim::Track::new(layer, p)
}

fn anim_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let word = a.text("preset").unwrap_or_default();
    let preset =
        AnimPreset::parse(word).ok_or_else(|| ApiError::new(format!("no preset {word:?}")))?;
    let layers = layers_or_selection(ui, a)?;
    let seconds = a.num("seconds").unwrap_or(0.8);
    let mut done = Vec::new();
    let mut fail = None;
    ui.api_run(|ui| match ui.anim_apply_preset(&layers, preset, seconds) {
        Ok(l) => done = l,
        Err(e) => fail = Some(e),
    })?;
    if let Some(e) = fail {
        return Err(err(e));
    }
    Ok(Out::json(json!({
        "ok": true,
        "preset": preset.id(),
        "layers": done.iter().map(|l| l.0).collect::<Vec<_>>(),
    })))
}

/// Runs `f` with the timeline's key selection set to `keys`, then puts the old one back.
fn with_keys<R>(ui: &mut Ui, keys: Vec<(LayerId, Prop, Time)>, f: impl FnOnce(&mut Ui) -> R) -> R {
    let old = std::mem::replace(&mut ui.anim.keys_sel, keys);
    let r = f(ui);
    ui.anim.keys_sel = old;
    r
}

fn anim_ease_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_of(ui, a, layer)?;
    let keys = keys_of(ui, a, layer, p)?;
    let ease = a.text("ease").unwrap_or("linear").to_string();
    let mut res = Ok(0);
    ui.api_run(|ui| res = with_keys(ui, keys, |ui| ui.anim_apply_ease_id(&ease)))?;
    let n = res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "keys": n, "ease": ease})))
}

fn anim_keys_copy(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_of(ui, a, layer)?;
    let keys = keys_of(ui, a, layer, p)?;
    let n = with_keys(ui, keys, |ui| ui.anim_copy_keys());
    Ok(Out::json(json!({"ok": true, "copied": n})))
}

fn anim_keys_paste(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layers = layers_or_selection(ui, a)?;
    if let Some(f) = a.int("frame") {
        ui.anim_go_to_frame(f);
    }
    let mut res = Ok(0);
    ui.api_run(|ui| res = ui.anim_paste_keys(&layers))?;
    let n = res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "pasted": n})))
}

fn anim_orient(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let on = a.flag("on").unwrap_or(true);
    let mut res = Ok(());
    ui.api_run(|ui| res = ui.anim_set_orient(layer, on))?;
    res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "orient": on})))
}

fn pair(a: &Args, name: &str) -> Result<Option<[f64; 2]>, ApiError> {
    match a.numbers(name) {
        None => Ok(None),
        Some(v) if v.len() == 2 => Ok(Some([v[0], v[1]])),
        Some(_) => Err(ApiError::new(format!("{name} takes two numbers (x, y)"))),
    }
}

fn anim_key_tangent(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let t = ui
        .doc
        .anim()
        .setup
        .fps
        .frame_time(a.int("frame").unwrap_or(0));
    let (ti, to) = (pair(a, "tan_in")?, pair(a, "tan_out")?);
    if ti.is_none() && to.is_none() {
        return Err(ApiError::new("give tan_in, tan_out or both"));
    }
    let mut res = Ok(());
    ui.api_run(|ui| res = ui.anim_set_tangents(layer, t, ti, to))?;
    res.map_err(err)?;
    Ok(Out::json(json!({"ok": true})))
}

fn anim_shape_key(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let target =
        ShapeTarget::parse(a.text("target").unwrap_or("path")).unwrap_or(ShapeTarget::Path);
    let mut res = Ok(0);
    ui.api_run(|ui| res = ui.anim_shape_key(layer, target))?;
    let n = res.map_err(err)?;
    Ok(Out::json(
        json!({"ok": true, "keys": n, "target": target.id()}),
    ))
}

fn shape_trim(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let old = ui
        .doc
        .vector(layer)
        .and_then(|v| v.stroke.as_ref())
        .and_then(|s| s.opts.trim)
        .unwrap_or_default();
    let trim = Trim {
        start: a.num("start").map_or(old.start, |v| v as f32),
        end: a.num("end").map_or(old.end, |v| v as f32),
        offset: a.num("offset").map_or(old.offset, |v| v as f32),
    };
    let mut res = Ok(());
    ui.api_run(|ui| res = ui.set_trim(layer, Some(trim)))?;
    res.map_err(err)?;
    Ok(Out::json(
        json!({"ok": true, "start": trim.start, "end": trim.end, "offset": trim.offset}),
    ))
}

fn shape_repeater(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let mut res = Ok(());
    if a.flag("remove") == Some(true) {
        ui.api_run(|ui| res = ui.set_repeater(layer, None))?;
        res.map_err(err)?;
        return Ok(Out::json(json!({"ok": true, "repeater": null})));
    }
    let old = ui
        .doc
        .vector(layer)
        .and_then(|v| v.repeater)
        .unwrap_or_default();
    let rep = Repeater {
        copies: a.num("copies").map_or(old.copies, |v| v as f32),
        offset: (
            a.num("offset_x").map_or(old.offset.0, |v| v as f32),
            a.num("offset_y").map_or(old.offset.1, |v| v as f32),
        ),
        rotation: a.num("rotation").map_or(old.rotation, |v| v as f32),
        scale: a.num("scale").map_or(old.scale, |v| v as f32),
    };
    ui.api_run(|ui| res = ui.set_repeater(layer, Some(rep)))?;
    res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "copies": rep.count()})))
}

fn layer_mask_shape(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let shape = a.text("shape").unwrap_or("rectangle").to_string();
    let mut res = Ok(());
    if shape == "none" {
        ui.api_run(|ui| res = ui.set_mask_shape(layer, None))?;
        res.map_err(err)?;
        return Ok(Out::json(json!({"ok": true, "mask": null})));
    }
    let old = ui
        .doc
        .layer(layer)
        .and_then(|l| l.mask_shape.as_deref().cloned());
    let mut m = match old {
        Some(m) if !a.has("shape") => m,
        _ => ui.default_mask_shape(layer, shape == "ellipse"),
    };
    {
        if let Some(v) = a.num("expansion") {
            m.expansion = v as f32;
        }
        if let Some(v) = a.num("feather") {
            m.feather = v as f32;
        }
        if let Some(v) = a.num("opacity") {
            m.opacity = v as f32;
        }
        if let Some(v) = a.flag("invert") {
            m.invert = v;
        }
    }
    ui.api_run(|ui| res = ui.set_mask_shape(layer, Some(m)))?;
    res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "mask": shape})))
}

fn layer_matte(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let word = a.text("mode").unwrap_or("none");
    let mode = if word == "none" {
        None
    } else {
        Some(MatteMode::parse(word).ok_or_else(|| ApiError::new(format!("no matte {word:?}")))?)
    };
    let mut res = Ok(());
    ui.api_run(|ui| res = ui.set_matte(layer, mode))?;
    res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "matte": word})))
}

fn text_animator_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let mut an = TextAnimator::default();
    if let Some(s) = a.text("shape") {
        an.shape = SelShape::parse(s).unwrap_or_default();
    }
    if let Some(s) = a.text("units") {
        an.units = SelUnits::parse(s).unwrap_or_default();
    }
    let set = |v: Option<f64>, to: &mut f32| {
        if let Some(v) = v {
            *to = v as f32;
        }
    };
    set(a.num("start"), &mut an.start);
    set(a.num("end"), &mut an.end);
    set(a.num("offset"), &mut an.offset);
    set(a.num("scale"), &mut an.scale);
    set(a.num("rotation"), &mut an.rotation);
    set(a.num("opacity"), &mut an.opacity);
    set(a.num("tracking"), &mut an.tracking);
    set(a.num("blur"), &mut an.blur);
    if let Some(p) = pair(a, "position")? {
        an.position = [p[0] as f32, p[1] as f32];
    }
    if let Some(c) = a.color("colour") {
        an.colour = c.map(|v| f32::from(v) / 255.0);
    }
    let mut res = Ok(());
    ui.api_run(|ui| res = ui.add_text_animator(layer, an))?;
    res.map_err(err)?;
    let n = ui.doc.text(layer).map_or(0, |t| t.animators.len());
    Ok(Out::json(json!({"ok": true, "index": n.saturating_sub(1)})))
}

fn text_animator_remove(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let i = a.int("index").unwrap_or(0) as usize;
    let Some(t) = ui.doc.text(layer) else {
        return Err(ApiError::new("this is not a text layer"));
    };
    if i >= t.animators.len() {
        return Err(ApiError::new(format!(
            "the text has {} animator(s)",
            t.animators.len()
        )));
    }
    let _ = t;
    let mut res = Ok(());
    ui.api_run(|ui| res = ui.remove_text_animator(layer, i))?;
    res.map_err(err)?;
    Ok(Out::json(json!({"ok": true})))
}

#[cfg(test)]
#[path = "animpro_tests.rs"]
mod tests;
