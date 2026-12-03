//! Brush strokes and the brush engine: paint_stroke with everything the engine can do
//! (stabiliser, symmetry, wet edges, texture, dual tip, mixer), the brush library, the live
//! brush, and the canvas symmetry setting.

use std::sync::Arc;

use nvp_core::StrokeRecorder;
use nvp_raster::{
    BrushStyle, BrushTexture, DualBrush, DualMode, StabMode, SymMode, Symmetry, TextureMode,
    TexturePattern,
};
use serde_json::{Value, json};

use super::content::plain_pixel_layer;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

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

const UNIT: Ty = Ty::Num { min: 0.0, max: 1.0 };

/// The engine settings shared by paint_stroke and brush_set.
const ENGINE: [Param; 22] = [
    Param::opt(
        "spacing",
        Ty::Num {
            min: 0.01,
            max: 3.0,
        },
        "Distance between dabs as a fraction of the diameter (default 0.15).",
    ),
    Param::opt(
        "stabiliser",
        Ty::Enum(&["off", "rope", "smooth"]),
        "Smooth the path: rope ignores wobbles within a string length, smooth eases towards each point. The stroke catches up with the last point at the end.",
    ),
    Param::opt(
        "stabiliser_strength",
        UNIT,
        "0..1; for rope 1 = an 80 pixel string, for smooth 1 = very slow easing.",
    ),
    Param::opt(
        "wet_edges",
        UNIT,
        "0..1: the middle of the stroke thins and its rim darkens, like watercolour (opacity becomes a ceiling).",
    ),
    Param::opt(
        "texture",
        Ty::Str,
        "Brush texture: \"none\", \"paper\", \"canvas\" or \"pattern:<name>\" from the pattern library.",
    ),
    Param::opt(
        "texture_mode",
        Ty::Enum(&["multiply", "subtract", "height"]),
        "How the texture changes the paint (default multiply).",
    ),
    Param::opt(
        "texture_depth",
        UNIT,
        "How strongly the texture shows, 0..1.",
    ),
    Param::opt(
        "texture_scale",
        Ty::Num {
            min: 0.1,
            max: 10.0,
        },
        "One texture pixel covers this many layer pixels.",
    ),
    Param::opt(
        "texture_rotation",
        Ty::Num {
            min: -360.0,
            max: 360.0,
        },
        "Turn of the texture in degrees.",
    ),
    Param::opt(
        "texture_invert",
        Ty::Bool,
        "Swap light and dark of the texture.",
    ),
    Param::opt(
        "texture_each_dab",
        Ty::Bool,
        "true: every dab is textured (overlaps fill in the grain); false: the whole stroke once.",
    ),
    Param::opt(
        "dual",
        Ty::Enum(&["off", "multiply", "subtract", "overlay"]),
        "A second tip along the stroke combined with the main one.",
    ),
    Param::opt(
        "dual_size",
        Ty::Num {
            min: 0.05,
            max: 2.0,
        },
        "Second tip's diameter as a fraction of the brush's.",
    ),
    Param::opt(
        "dual_spacing",
        Ty::Num {
            min: 0.05,
            max: 3.0,
        },
        "Second tip's spacing in its own diameters.",
    ),
    Param::opt(
        "dual_scatter",
        Ty::Num { min: 0.0, max: 4.0 },
        "Second tip's random sideways shift in its own diameters.",
    ),
    Param::opt(
        "dual_hardness",
        UNIT,
        "Second tip's edge, 0 soft to 1 hard.",
    ),
    Param::opt(
        "dual_tip",
        Ty::Enum(&["round", "brush"]),
        "Second tip's shape: round, or the same picture as the brush.",
    ),
    Param::opt(
        "mixer",
        Ty::Bool,
        "Mixer brush: picks up and mixes the colour already on the layer.",
    ),
    Param::opt(
        "mixer_wet",
        UNIT,
        "How much canvas paint is picked up per dab.",
    ),
    Param::opt(
        "mixer_load",
        UNIT,
        "How much paint the brush holds (1 never runs dry).",
    ),
    Param::opt(
        "mixer_mix",
        UNIT,
        "Share of picked-up paint in what is laid down.",
    ),
    Param::opt(
        "mixer_clean",
        Ty::Bool,
        "Start every stroke with a clean brush (default true).",
    ),
];

const SYMMETRY: [Param; 6] = [
    Param::opt(
        "symmetry",
        Ty::Enum(&["off", "vertical", "horizontal", "both", "radial"]),
        "Repeat every dab mirrored or turned around a centre (default off). One undo step.",
    ),
    Param::opt(
        "symmetry_axes",
        Ty::Int { min: 2, max: 16 },
        "radial: number of copies.",
    ),
    Param::opt(
        "symmetry_mirror",
        Ty::Bool,
        "radial: mirror every copy too.",
    ),
    Param::opt(
        "symmetry_center_x",
        Ty::Num {
            min: -1e6,
            max: 1e6,
        },
        "Canvas x of the centre (default the middle).",
    ),
    Param::opt(
        "symmetry_center_y",
        Ty::Num {
            min: -1e6,
            max: 1e6,
        },
        "Canvas y of the centre (default the middle).",
    ),
    Param::opt(
        "symmetry_angle",
        Ty::Num {
            min: -360.0,
            max: 360.0,
        },
        "Turn of the axes in degrees.",
    ),
];

const STROKE: [Param; 10] = [
    Param::req("layer", Ty::Layer, "The layer."),
    Param::req("points", Ty::Numbers, "x, y pairs in canvas pixels."),
    Param::opt(
        "color",
        Ty::Color,
        "Default black (or the live colour with use_brush).",
    ),
    Param::opt(
        "size",
        Ty::Num {
            min: 0.5,
            max: 2000.0,
        },
        "Brush diameter in pixels, default 24.",
    ),
    Param::opt("hardness", UNIT, "0 soft edge, 1 hard; default 0.8."),
    Param::opt("opacity", UNIT, "Default 1."),
    Param::opt(
        "flow",
        Ty::Num {
            min: 0.01,
            max: 1.0,
        },
        "Paint per dab, default 1.",
    ),
    Param::opt("erase", Ty::Bool, "Remove paint instead of adding."),
    Param::opt(
        "pixel_perfect",
        Ty::Bool,
        "Pixel art: paint on whole pixels only, one dab per pixel, and leave out the inner corner of an L-shaped turn. Use a hard brush of size 1. Default false (or the live setting with use_brush).",
    ),
    Param::opt(
        "use_brush",
        Ty::Bool,
        "Start from the live brush (its size, shape, tip and engine settings and colour); the other parameters change it for this stroke only.",
    ),
];

const LOOKS: [Param; 5] = [
    Param::opt(
        "size",
        Ty::Num {
            min: 1.0,
            max: 2000.0,
        },
        "Diameter in pixels.",
    ),
    Param::opt("hardness", UNIT, "0 soft edge, 1 hard."),
    Param::opt(
        "opacity",
        Ty::Num {
            min: 0.01,
            max: 1.0,
        },
        "Opacity.",
    ),
    Param::opt(
        "flow",
        Ty::Num {
            min: 0.01,
            max: 1.0,
        },
        "Paint per dab.",
    ),
    Param::opt("color", Ty::Color, "The painting colour (#rrggbb)."),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "paint_stroke",
        group: Group::Edit,
        summary: "Paint a brush stroke along a path on a pixel layer.",
        help: "The points are canvas pixels: [x0, y0, x1, y1, ...], at most 2000 points; the \
               brush is stamped along the path. Limited to the pixel selection. The layer must \
               be a plain, unlocked pixel layer that has not been moved or rotated; a layer whose \
               pixels stop short of the canvas edge grows to it. With \
               erase the stroke removes paint. The brush engine settings (stabiliser, \
               symmetry, wet edges, texture, dual tip, mixer) work as in the Brush tool; all \
               symmetry copies are part of the one undo step.",
        params: cat!(STROKE, ENGINE, SYMMETRY),
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_stroke,
    },
    Spec {
        name: "brush_list",
        group: Group::Read,
        summary: "List the brushes of the library (built-in and the person's own).",
        help: "Each with its name, category, whether it is built in, and which engine parts it \
               uses (stabiliser, wet_edges, texture, dual, mixer). Pick one with brush_select.",
        params: &[Param::opt("category", Ty::Str, "Only this category.")],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: brush_list,
    },
    Spec {
        name: "brush_select",
        group: Group::View,
        summary: "Make a library brush the live brush (the colour stays).",
        help: "The name from brush_list. The live brush is what the Brush tool paints with and \
               what paint_stroke uses with use_brush.",
        params: &[Param::req("name", Ty::Str, "Brush name.")],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: brush_select,
    },
    Spec {
        name: "brush_describe",
        group: Group::Read,
        summary: "Describe the live brush: size, shape, layout and engine settings.",
        help: "Includes the canvas symmetry setting (which is not part of the brush).",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: brush_describe,
    },
    Spec {
        name: "brush_set",
        group: Group::View,
        summary: "Change the live brush (size, shape and engine settings).",
        help: "Only the given settings change. The library brush it came from is not changed \
               (the person can save it from the Brush dialog).",
        params: cat!(LOOKS, ENGINE),
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: brush_set,
    },
    Spec {
        name: "symmetry_set",
        group: Group::View,
        summary: "Turn symmetry painting on or off for the Brush, Eraser, Clone and Heal tools.",
        help: "A canvas setting, not part of a brush. The guide lines are drawn on the canvas \
               while it is on. paint_stroke has its own symmetry parameters.",
        params: &SYMMETRY,
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: symmetry_set,
    },
];

fn texture_named(ui: &mut Ui, name: &str) -> Result<Option<TexturePattern>, ApiError> {
    let t = match name {
        "none" | "" => return Ok(None),
        "paper" => crate::brushlib::paper_texture(),
        "canvas" => crate::brushlib::canvas_texture(),
        other => {
            let Some(want) = other.strip_prefix("pattern:") else {
                return Err(ApiError::new(
                    "texture is \"none\", \"paper\", \"canvas\" or \"pattern:<name>\"",
                ));
            };
            ui.patterns.ensure_loaded();
            let item = ui
                .patterns
                .items
                .iter()
                .find(|i| i.image.name == want)
                .ok_or_else(|| {
                    let names: Vec<_> = ui
                        .patterns
                        .items
                        .iter()
                        .map(|i| i.image.name.clone())
                        .collect();
                    ApiError::new(format!(
                        "no pattern called {want}; there are: {}",
                        names.join(", ")
                    ))
                })?;
            let img = &item.image;
            return TexturePattern::from_rgba(img.name.clone(), img.width, img.height, &img.rgba)
                .map(Some)
                .ok_or_else(|| ApiError::new("that pattern cannot be used as a texture"));
        }
    };
    Ok(TexturePattern::new(t.name, t.width, t.height, t.data))
}

/// Applies the engine parameters in `a` to `style`.
fn apply_engine(ui: &mut Ui, a: &Args, style: &mut BrushStyle) -> Result<(), ApiError> {
    let f = |n: &str| a.num(n).map(|v| v as f32);
    if let Some(v) = f("spacing") {
        style.spacing = v;
    }
    if let Some(m) = a.text("stabiliser") {
        style.stabiliser.mode = StabMode::from_code(m).unwrap_or_default();
        if style.stabiliser.mode != StabMode::Off && style.stabiliser.strength <= 0.0 {
            style.stabiliser.strength = 0.5;
        }
    }
    if let Some(v) = f("stabiliser_strength") {
        style.stabiliser.strength = v;
    }
    style.stabiliser = style.stabiliser.sanitized();
    if let Some(v) = f("wet_edges") {
        style.wet_edges = v.clamp(0.0, 1.0);
    }
    if let Some(name) = a.text("texture") {
        match texture_named(ui, name)? {
            None => style.texture = None,
            Some(p) => match &mut style.texture {
                Some(t) => t.pattern = Arc::new(p),
                None => style.texture = Some(BrushTexture::new(Arc::new(p))),
            },
        }
    }
    let texture_keys = [
        "texture_mode",
        "texture_depth",
        "texture_scale",
        "texture_rotation",
        "texture_invert",
        "texture_each_dab",
    ];
    if let Some(t) = &mut style.texture {
        if let Some(m) = a.text("texture_mode") {
            t.mode = TextureMode::from_code(m).unwrap_or_default();
        }
        if let Some(v) = f("texture_depth") {
            t.depth = v;
        }
        if let Some(v) = f("texture_scale") {
            t.scale = v;
        }
        if let Some(v) = f("texture_rotation") {
            t.rotation = v;
        }
        if let Some(v) = a.flag("texture_invert") {
            t.invert = v;
        }
        if let Some(v) = a.flag("texture_each_dab") {
            t.each_dab = v;
        }
        *t = t.clone().sanitized();
    } else if texture_keys.iter().any(|k| a.has(k)) {
        return Err(ApiError::new(
            "the brush has no texture: give texture (\"paper\", \"canvas\" or \"pattern:<name>\") as well",
        ));
    }
    if let Some(m) = a.text("dual") {
        style.dual = DualMode::from_code(m).map(|mode| DualBrush {
            mode,
            ..style.dual.clone().unwrap_or_default()
        });
    }
    let dual_keys = [
        "dual_size",
        "dual_spacing",
        "dual_scatter",
        "dual_hardness",
        "dual_tip",
    ];
    let main_tip = style.tip.clone();
    if let Some(d) = &mut style.dual {
        if let Some(v) = f("dual_size") {
            d.size = v;
        }
        if let Some(v) = f("dual_spacing") {
            d.spacing = v;
        }
        if let Some(v) = f("dual_scatter") {
            d.scatter = v;
        }
        if let Some(v) = f("dual_hardness") {
            d.hardness = v;
        }
        match a.text("dual_tip") {
            Some("round") => d.tip = None,
            Some("brush") => d.tip = main_tip,
            _ => {}
        }
        *d = d.clone().sanitized();
    } else if dual_keys.iter().any(|k| a.has(k)) {
        return Err(ApiError::new(
            "the dual tip is off: give dual (multiply, subtract or overlay) as well",
        ));
    }
    if let Some(on) = a.flag("mixer") {
        style.mixer = on.then(|| style.mixer.unwrap_or_default());
    }
    let mixer_keys = ["mixer_wet", "mixer_load", "mixer_mix", "mixer_clean"];
    if let Some(m) = &mut style.mixer {
        if let Some(v) = f("mixer_wet") {
            m.wet = v;
        }
        if let Some(v) = f("mixer_load") {
            m.load = v;
        }
        if let Some(v) = f("mixer_mix") {
            m.mix = v;
        }
        if let Some(v) = a.flag("mixer_clean") {
            m.clean = v;
        }
        *m = m.sanitized();
    } else if mixer_keys.iter().any(|k| a.has(k)) {
        return Err(ApiError::new("the mixer is off: give mixer: true as well"));
    }
    Ok(())
}

/// The symmetry asked for in `a` (off when not given), centre in canvas pixels.
fn symmetry_from(ui: &Ui, a: &Args, base: Symmetry) -> Symmetry {
    let mut s = base;
    if let Some(m) = a.text("symmetry") {
        s.mode = SymMode::from_code(m).unwrap_or_default();
    }
    if let Some(n) = a.int("symmetry_axes") {
        s.axes = n.clamp(2, 16) as u32;
    }
    if let Some(v) = a.flag("symmetry_mirror") {
        s.mirror = v;
    }
    let (w, h) = ui.doc.canvas_size();
    s.centre = (
        a.num("symmetry_center_x").map_or(s.centre.0, |v| v as f32),
        a.num("symmetry_center_y").map_or(s.centre.1, |v| v as f32),
    );
    if !(a.has("symmetry_center_x") || a.has("symmetry_center_y")) && s.centre == (0.0, 0.0) {
        s.centre = (w as f32 / 2.0, h as f32 / 2.0);
    }
    if let Some(v) = a.num("symmetry_angle") {
        s.angle = v as f32;
    }
    s.sanitized()
}

fn paint_stroke(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    plain_pixel_layer(ui, id)?;
    let pts = a.numbers("points").unwrap_or_default();
    if pts.len() < 2 || !pts.len().is_multiple_of(2) || pts.len() > 4000 {
        return Err(ApiError::new("\"points\" is x, y pairs: 1 to 2000 points"));
    }
    let live = a.flag("use_brush").unwrap_or(false);
    let (mut brush, mut style) = if live {
        (ui.brush, ui.brush_style.clone())
    } else {
        (
            nvp_raster::Brush {
                radius: 12.0,
                color: [0, 0, 0],
                ..nvp_raster::Brush::default()
            },
            BrushStyle::default(),
        )
    };
    let c = a
        .color("color")
        .unwrap_or([brush.color[0], brush.color[1], brush.color[2], 255]);
    brush.color = [c[0], c[1], c[2]];
    if let Some(v) = a.num("size") {
        brush.radius = (v as f32 / 2.0).max(0.25);
    }
    if let Some(v) = a.num("hardness") {
        brush.hardness = v as f32;
    }
    brush.opacity =
        a.num("opacity").map_or(brush.opacity, |v| v as f32) * (f32::from(c[3]) / 255.0);
    if let Some(v) = a.num("flow") {
        brush.flow = v as f32;
    }
    brush.erase = a.flag("erase").unwrap_or(false);
    apply_engine(ui, a, &mut style)?;
    let sym = symmetry_from(ui, a, Symmetry::default());
    // A layer whose pixels stop short of the canvas edge gets room first, as in the Brush
    // tool (the layer is not moved, so nothing shifts: room is only added right and below).
    let mut room = nvp_core::ExtendLayer::for_canvas(&ui.doc, id);
    if let Some(cmd) = room.as_mut() {
        use nvp_core::Command as _;
        if cmd.apply(&mut ui.doc).is_err() {
            room = None;
        }
    }
    let mut rec = StrokeRecorder::new(id);
    let mut path = nvp_raster::StrokePath::with_style(style);
    path.set_pixel_perfect(a.flag("pixel_perfect").unwrap_or(live && ui.pixel_perfect));
    if sym.active() {
        path.set_copies(nvp_raster::symmetry::copies_in_layer(
            &sym.copies(),
            ui.doc.effective_transform(id),
        ));
    }
    if live {
        path.set_mixer_state(ui.mixer_carry);
    }
    if let Some((img, sel)) = ui.doc.pixels_and_selection(id) {
        for p in pts.chunks(2) {
            path.add_point(img, &mut rec, &brush, sel, p[0] as f32, p[1] as f32);
        }
        path.end(img, &mut rec, &brush, sel);
    }
    if live && path.style().mixer.is_some() {
        ui.mixer_carry = path.mixer_state();
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => {
            let stroke: Box<dyn nvp_core::Command> = Box::new(cmd.labelled("Brush stroke"));
            match room {
                Some(room) => ui.api_record(Box::new(nvp_core::Batch::applied(
                    "Brush stroke",
                    vec![Box::new(room), stroke],
                ))),
                None => ui.api_record(stroke),
            }
        }
        None => {
            if let Some(mut room) = room {
                use nvp_core::Command as _;
                let _ = room.revert(&mut ui.doc);
            }
            return Err(ApiError::new(
                "the stroke changed nothing (outside the layer or the selection?)",
            ));
        }
    }
    Ok(Out::ok("painted"))
}

fn features(style: &BrushStyle) -> Vec<&'static str> {
    let mut f = Vec::new();
    if style.stabiliser.active() {
        f.push("stabiliser");
    }
    if style.wet_edges > 0.0 {
        f.push("wet_edges");
    }
    if style.texture.is_some() {
        f.push("texture");
    }
    if style.dual.is_some() {
        f.push("dual");
    }
    if style.mixer.is_some() {
        f.push("mixer");
    }
    f
}

fn brush_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let want = a.text("category");
    let list: Vec<Value> = ui
        .brush_lib
        .all()
        .into_iter()
        .filter(|(_, p)| want.is_none_or(|c| c == p.category))
        .map(|(r, p)| {
            let style = crate::brushlib::style_of(p);
            json!({
                "name": p.name,
                "category": p.category,
                "builtin": matches!(r, crate::brushlib::BrushRef::Builtin(_)),
                "size": p.settings.size,
                "features": features(&style),
            })
        })
        .collect();
    Ok(Out::json(json!({ "brushes": list })))
}

fn brush_select(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let want = a.text("name").unwrap_or("");
    let found = ui
        .brush_lib
        .all()
        .into_iter()
        .find(|(_, p)| p.name == want)
        .map(|(r, _)| r)
        .ok_or_else(|| ApiError::new(format!("no brush called {want} (see brush_list)")))?;
    ui.select_brush(found);
    brush_describe(ui, a)
}

fn brush_describe(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let b = &ui.brush;
    let s = &ui.brush_style;
    let sym = ui.symmetry_now();
    Ok(Out::json(json!({
        "name": ui.brush_origin.as_ref().and_then(|r| ui.brush_lib.get(r)).map(|p| p.name.clone()),
        "modified": ui.brush_modified(),
        "size": b.radius * 2.0,
        "hardness": b.hardness,
        "opacity": b.opacity,
        "flow": b.flow,
        "roundness": b.roundness,
        "angle": b.angle,
        "color": format!("#{:02x}{:02x}{:02x}", b.color[0], b.color[1], b.color[2]),
        "spacing": s.spacing,
        "tip": if s.tip.is_some() { "picture" } else { "round" },
        "stabiliser": s.stabiliser.mode.code(),
        "stabiliser_strength": s.stabiliser.strength,
        "wet_edges": s.wet_edges,
        "texture": s.texture.as_ref().map(|t| json!({
            "name": t.pattern.name, "mode": t.mode.code(), "depth": t.depth, "scale": t.scale,
            "rotation": t.rotation, "invert": t.invert, "each_dab": t.each_dab,
        })),
        "dual": s.dual.as_ref().map(|d| json!({
            "mode": d.mode.code(), "size": d.size, "spacing": d.spacing, "scatter": d.scatter,
            "hardness": d.hardness, "tip": if d.tip.is_some() { "picture" } else { "round" },
        })),
        "mixer": s.mixer.map(|m| json!({"wet": m.wet, "load": m.load, "mix": m.mix, "clean": m.clean})),
        "symmetry": symmetry_json(&sym),
    })))
}

fn symmetry_json(s: &Symmetry) -> Value {
    json!({
        "mode": s.mode.code(),
        "axes": s.axes,
        "mirror": s.mirror,
        "center": [s.centre.0, s.centre.1],
        "angle": s.angle,
    })
}

fn brush_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let mut style = ui.brush_style.clone();
    apply_engine(ui, a, &mut style)?;
    if let Some(v) = a.num("size") {
        ui.brush.radius = (v as f32 / 2.0).max(0.5);
    }
    if let Some(v) = a.num("hardness") {
        ui.brush.hardness = v as f32;
    }
    if let Some(v) = a.num("opacity") {
        ui.brush.opacity = v as f32;
    }
    if let Some(v) = a.num("flow") {
        ui.brush.flow = v as f32;
    }
    if let Some(c) = a.color("color") {
        ui.brush.color = [c[0], c[1], c[2]];
    }
    if style.mixer != ui.brush_style.mixer {
        ui.mixer_carry = None;
    }
    ui.brush_style = style;
    brush_describe(ui, a)
}

fn symmetry_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let base = ui.symmetry_now();
    let s = symmetry_from(ui, a, base);
    ui.symmetry = s;
    if a.has("symmetry_center_x") || a.has("symmetry_center_y") {
        ui.set_symmetry_centre(Some(s.centre));
    }
    Ok(Out::json(
        json!({ "ok": true, "symmetry": symmetry_json(&ui.symmetry_now()) }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::host::test_link;

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    fn fresh_doc() -> Ui {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        call(&mut ui, "doc_new", json!({"width": 240, "height": 120})).unwrap();
        ui
    }

    fn layer(ui: &mut Ui) -> u64 {
        let out = call(ui, "layer_add_pixel", json!({"name": "Paint"})).unwrap();
        out["layer"].as_u64().unwrap()
    }

    #[test]
    fn paint_stroke_uses_every_engine_part_by_name() {
        let mut ui = fresh_doc();
        let id = layer(&mut ui);
        let pts = json!([40, 60, 120, 70, 200, 60]);
        for extra in [
            json!({"stabiliser": "rope", "stabiliser_strength": 0.3}),
            json!({"symmetry": "radial", "symmetry_axes": 5, "symmetry_mirror": true}),
            json!({"wet_edges": 0.8, "size": 30, "hardness": 0.1}),
            json!({"texture": "paper", "texture_mode": "height", "texture_depth": 0.7, "texture_each_dab": false}),
            json!({"dual": "multiply", "dual_size": 0.4, "dual_scatter": 1.5}),
            json!({"mixer": true, "mixer_wet": 0.4, "mixer_mix": 0.6, "color": "#ff0000"}),
        ] {
            let mut args = json!({"layer": id, "points": pts, "size": 20});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            let before = ui.history.len();
            call(&mut ui, "paint_stroke", args.clone()).unwrap_or_else(|e| panic!("{args}: {e}"));
            assert_eq!(ui.history.len(), before + 1, "one undo step: {args}");
        }
        // Symmetry really copies: a vertical mirror paints the other side too.
        let id2 = layer(&mut ui);
        let (w, _) = ui.doc.canvas_size();
        call(
            &mut ui,
            "paint_stroke",
            json!({"layer": id2, "points": [20, 50, 30, 50], "size": 10, "hardness": 1, "symmetry": "vertical"}),
        )
        .unwrap();
        let img = ui.doc.pixels(nvp_core::LayerId(id2 as u32)).unwrap();
        assert!(img.pixel(25, 50)[3] > 0 && img.pixel(w - 26, 50)[3] > 0);
        // Settings that need a part that is off are refused with a helpful message.
        let e = call(
            &mut ui,
            "paint_stroke",
            json!({"layer": id, "points": [1, 1], "texture_depth": 0.5}),
        )
        .unwrap_err();
        assert!(e.contains("texture"), "{e}");
        let e = call(
            &mut ui,
            "paint_stroke",
            json!({"layer": id, "points": [1, 1], "texture": "pattern:nope"}),
        )
        .unwrap_err();
        assert!(e.contains("no pattern"), "{e}");
    }

    #[test]
    fn the_brush_library_and_live_brush_can_be_driven_by_name() {
        let mut ui = fresh_doc();
        let list = call(&mut ui, "brush_list", json!({})).unwrap();
        let names: Vec<&str> = list["brushes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["name"].as_str().unwrap())
            .collect();
        for want in ["Watercolour", "Mixer Round", "Dual Bristle", "Charcoal"] {
            assert!(names.contains(&want), "{want}");
        }
        let d = call(&mut ui, "brush_select", json!({"name": "Watercolour"})).unwrap();
        assert!(d["wet_edges"].as_f64().unwrap() > 0.0);
        let d = call(
            &mut ui,
            "brush_set",
            json!({"size": 50, "dual": "overlay", "mixer": true, "stabiliser": "smooth"}),
        )
        .unwrap();
        assert_eq!(d["size"].as_f64().unwrap(), 50.0);
        assert_eq!(d["dual"]["mode"], "overlay");
        assert_eq!(d["stabiliser"], "smooth");
        assert!(d["modified"].as_bool().unwrap());
        let d = call(&mut ui, "brush_describe", json!({})).unwrap();
        assert!(d["mixer"].is_object());
        assert!(call(&mut ui, "brush_select", json!({"name": "Nope"})).is_err());
        // The live brush paints through paint_stroke with use_brush.
        let id = layer(&mut ui);
        call(
            &mut ui,
            "paint_stroke",
            json!({"layer": id, "points": [30, 30, 90, 40], "use_brush": true}),
        )
        .unwrap();
        let s = call(
            &mut ui,
            "symmetry_set",
            json!({"symmetry": "radial", "symmetry_axes": 6, "symmetry_center_x": 10, "symmetry_center_y": 20}),
        )
        .unwrap();
        assert_eq!(s["symmetry"]["axes"], 6);
        assert_eq!(ui.symmetry_now().centre, (10.0, 20.0));
        assert_eq!(ui.symmetry.mode, SymMode::Radial);
    }
}
