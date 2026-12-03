//! Retouch brushes for agents: dodge, burn, sponge, smudge, blur, sharpen, red-eye and colour
//! replace along a path.

use nvp_core::StrokeRecorder;
use nvp_raster::{Carry, Retouch, RetouchRange, RetouchTool};

use super::content::plain_pixel_layer;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    PATCH,
    Spec {
        name: "paint_retouch",
        group: Group::Edit,
        summary: "Retouch a pixel layer along a path with dodge, burn, sponge, smudge, blur, sharpen, red_eye or colour_replace.",
        help: "The points are canvas pixels: [x0, y0, x1, y1, ...], at most 2000 points; the brush \
           is stamped along the path like paint_stroke. dodge lightens and burn darkens, most in \
           the chosen range (shadows, midtones or highlights); sponge makes colours stronger \
           (saturate true, the default) or weaker without changing brightness; smudge drags \
           colour along the path; blur softens; sharpen raises local contrast. red_eye pulls red out of \
           pixels where red clearly dominates (paint over the pupils; red_min, darken). \
           colour_replace changes the colour found under the FIRST point of the path into \
           another (tolerance, hue, saturation, lightness) wherever the brush passes. strength is how \
           much each dab does (0 changes nothing). Limited to the pixel selection. The layer \
           must be a plain, unlocked pixel layer that has not been moved or rotated.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req(
                "tool",
                Ty::Enum(&[
                    "dodge",
                    "burn",
                    "sponge",
                    "smudge",
                    "blur",
                    "sharpen",
                    "red_eye",
                    "colour_replace",
                ]),
                "Which retouch brush.",
            ),
            Param::req("points", Ty::Numbers, "x, y pairs in canvas pixels."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 0.5,
                    max: 2000.0,
                },
                "Brush diameter in pixels, default 24.",
            ),
            Param::opt(
                "hardness",
                Ty::Num { min: 0.0, max: 1.0 },
                "0 soft edge, 1 hard; default 0.5.",
            ),
            Param::opt(
                "strength",
                Ty::Num { min: 0.0, max: 1.0 },
                "Exposure / flow / strength of the tool, default 0.5.",
            ),
            Param::opt(
                "range",
                Ty::Enum(&["shadows", "midtones", "highlights"]),
                "dodge and burn: which brightnesses are changed most; default midtones.",
            ),
            Param::opt(
                "saturate",
                Ty::Bool,
                "sponge: true adds colour (default), false removes it.",
            ),
            Param::opt(
                "red_min",
                Ty::Num { min: 0.0, max: 1.0 },
                "red_eye: the least red (0 to 1) a pixel must have to be treated, default 0.25.",
            ),
            Param::opt(
                "darken",
                Ty::Num { min: 0.0, max: 1.0 },
                "red_eye: how much the pupil is darkened as well, default 0.3.",
            ),
            Param::opt(
                "tolerance",
                Ty::Num { min: 0.0, max: 1.0 },
                "colour_replace: how far from the sampled colour a pixel may be and still change (0 to 1 of the black-to-white distance), default 0.25.",
            ),
            Param::opt(
                "hue",
                Ty::Num {
                    min: -180.0,
                    max: 180.0,
                },
                "colour_replace: hue shift in degrees, default 60.",
            ),
            Param::opt(
                "saturation",
                Ty::Num {
                    min: -1.0,
                    max: 1.0,
                },
                "colour_replace: saturation shift, default 0.",
            ),
            Param::opt(
                "lightness",
                Ty::Num {
                    min: -1.0,
                    max: 1.0,
                },
                "colour_replace: lightness shift, default 0.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_retouch,
    },
];

fn paint_retouch(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    plain_pixel_layer(ui, id)?;
    let pts = a.numbers("points").unwrap_or_default();
    if pts.len() < 2 || !pts.len().is_multiple_of(2) || pts.len() > 4000 {
        return Err(ApiError::new("\"points\" is x, y pairs: 1 to 2000 points"));
    }
    let tool = match a.text("tool").unwrap_or("dodge") {
        "burn" => RetouchTool::Burn,
        "sponge" => RetouchTool::Sponge,
        "smudge" => RetouchTool::Smudge,
        "blur" => RetouchTool::Blur,
        "sharpen" => RetouchTool::Sharpen,
        "red_eye" => RetouchTool::RedEye,
        "colour_replace" => RetouchTool::ColourReplace,
        _ => RetouchTool::Dodge,
    };
    let range = match a.text("range").unwrap_or("midtones") {
        "shadows" => RetouchRange::Shadows,
        "highlights" => RetouchRange::Highlights,
        _ => RetouchRange::Midtones,
    };
    let settings = Retouch {
        tool,
        strength: a.num("strength").unwrap_or(0.5) as f32,
        range,
        saturate: a.flag("saturate").unwrap_or(true),
        red_min: a.num("red_min").unwrap_or(0.25) as f32,
        darken: a.num("darken").unwrap_or(0.3) as f32,
        tolerance: a.num("tolerance").unwrap_or(0.25) as f32,
        hue: a.num("hue").unwrap_or(60.0) as f32,
        saturation: a.num("saturation").unwrap_or(0.0) as f32,
        lightness: a.num("lightness").unwrap_or(0.0) as f32,
    };
    let brush = nvp_raster::Brush {
        radius: (a.num("size").unwrap_or(24.0) as f32 / 2.0).max(0.25),
        hardness: a.num("hardness").unwrap_or(0.5) as f32,
        ..nvp_raster::Brush::default()
    };
    let mut rec = StrokeRecorder::new(id);
    let mut path = nvp_raster::StrokePath::new();
    let mut carry = Carry::default();
    if let Some((img, sel)) = ui.doc.pixels_and_selection(id) {
        // The path is walked from point to point like a mouse stroke.
        for p in pts.chunks(2) {
            path.walk(&brush, p[0] as f32, p[1] as f32, |x, y| {
                nvp_raster::retouch_dab(img, &mut rec, &brush, sel, &settings, &mut carry, x, y);
            });
        }
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => ui.api_record(Box::new(cmd.labelled("Retouch stroke"))),
        None => {
            return Err(ApiError::new(
                "the stroke changed nothing (strength 0, nothing to change there, or outside the layer or the selection?)",
            ));
        }
    }
    Ok(Out::ok("retouched"))
}

const PATCH: Spec = Spec {
    name: "paint_patch",
    group: Group::Edit,
    summary: "Patch the current pixel selection from a clean area (the Patch tool).",
    help: "The pixel selection is the patch. dx and dy are how far it is dragged, in canvas pixels. \
           mode source (the default): the selection marks the flaw and the pixels dx, dy away \
           are copied into it. mode destination: the selection holds clean pixels and they are \
           copied to where it lands (the selection moved by dx, dy). heal true (the default) \
           matches the colour and tone of the copy to the surroundings of the repaired area and \
           keeps the texture of the clean pixels; false copies them as they are. strength is how \
           much of the result replaces what is there. The layer must be a plain, unlocked pixel \
           layer that has not been moved or rotated. One undo step.",
    params: &[
        Param::req("layer", Ty::Layer, "The layer."),
        Param::req(
            "dx",
            Ty::Int {
                min: -30000,
                max: 30000,
            },
            "Horizontal drag in canvas pixels.",
        ),
        Param::req(
            "dy",
            Ty::Int {
                min: -30000,
                max: 30000,
            },
            "Vertical drag in canvas pixels.",
        ),
        Param::opt(
            "mode",
            Ty::Enum(&["source", "destination"]),
            "source: the selection is the flaw; destination: the selection is the clean area. Default source.",
        ),
        Param::opt(
            "heal",
            Ty::Bool,
            "Match colour and tone to the surroundings, default true.",
        ),
        Param::opt(
            "strength",
            Ty::Num { min: 0.0, max: 1.0 },
            "How much of the result replaces what is there, default 1.",
        ),
    ],
    needs_doc: true,
    changes_doc: true,
    destructive: false,
    handler: paint_patch,
};

fn paint_patch(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    plain_pixel_layer(ui, id)?;
    let delta = (
        a.int("dx").unwrap_or(0) as i32,
        a.int("dy").unwrap_or(0) as i32,
    );
    ui.patch.mode = match a.text("mode").unwrap_or("source") {
        "destination" => crate::patchui::PatchMode::Destination,
        _ => crate::patchui::PatchMode::Source,
    };
    ui.patch.heal = a.flag("heal").unwrap_or(true);
    ui.patch.strength = a.num("strength").unwrap_or(1.0) as f32;
    let mut changed = false;
    ui.api_run(|ui| changed = ui.apply_patch(id, delta))?;
    if !changed {
        return Err(ApiError::new(
            "the patch changed nothing (no selection, no movement, or the source is outside the picture)",
        ));
    }
    Ok(Out::ok("patched"))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::api::host::test_link;
    use crate::app::Ui;

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    #[test]
    fn patch_works_by_name_and_undoes_in_one_step() {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        call(&mut ui, "doc_new", json!({"width": 120, "height": 80})).unwrap();
        let r = call(&mut ui, "layer_add_pixel", json!({"name": "Skin"})).unwrap();
        let id = r["layer"].as_u64().unwrap().to_string();
        let fill = |ui: &mut Ui, rect: [u32; 4], color: &str| {
            call(
                ui,
                "paint_fill_rect",
                json!({"layer": id, "rect": rect, "color": color}),
            )
            .unwrap();
        };
        fill(&mut ui, [0, 0, 120, 80], "#c08060");
        fill(&mut ui, [20, 20, 10, 10], "#400000");
        fill(&mut ui, [70, 20, 30, 30], "#c08060");
        // No selection: refused.
        let e = call(
            &mut ui,
            "paint_patch",
            json!({"layer": id, "dx": 50, "dy": 0}),
        )
        .unwrap_err();
        assert!(e.contains("selection"), "{e}");
        call(&mut ui, "selection_rect", json!({"rect": [15, 15, 20, 20]})).unwrap();
        let steps = ui.history.len();
        call(
            &mut ui,
            "paint_patch",
            json!({"layer": id, "dx": 55, "dy": 0, "heal": false}),
        )
        .unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        let px = call(&mut ui, "pixel_sample", json!({"x": 25, "y": 25})).unwrap();
        assert_eq!(px["hex"], "#c08060ff", "{px}");
        ui.undo();
        let px = call(&mut ui, "pixel_sample", json!({"x": 25, "y": 25})).unwrap();
        assert_eq!(px["hex"], "#400000ff", "{px}");
        // Destination mode with healing runs too; a zero drag is refused.
        call(
            &mut ui,
            "paint_patch",
            json!({"layer": id, "dx": 0, "dy": 40, "mode": "destination"}),
        )
        .unwrap();
        let e = call(
            &mut ui,
            "paint_patch",
            json!({"layer": id, "dx": 0, "dy": 0}),
        )
        .unwrap_err();
        assert!(!e.is_empty());
    }
}
