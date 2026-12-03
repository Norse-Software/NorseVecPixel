//! CIE Lab for agents: read the Lab/LCh values of a colour, make a colour from Lab, measure
//! Delta E, and set the paint colour from Lab. (The Lab channel VIEW is `view_channel`; the Lab
//! document mode is `doc_set_colour`; the Lab adjustment is `adjustment_add` kind lab_tone.)

use nvp_color::lab::{GamutMap, White, lab_to_lch, lab_to_rgb, lch_to_lab, rgb_to_lab};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::colorui::ColorTarget;

const GAMUT: Param = Param::opt(
    "gamut",
    Ty::Enum(&["reduce_chroma", "clip"]),
    "What to do with a Lab colour sRGB cannot show: reduce_chroma (default) keeps lightness \
     and hue and lowers the chroma, clip cuts each channel.",
);

const fn lab_num(name: &'static str, doc: &'static str, min: f64, max: f64) -> Param {
    Param::opt(name, Ty::Num { min, max }, doc)
}

pub static SPECS: &[Spec] = &[
    Spec {
        name: "colour_to_lab",
        group: Group::Read,
        summary: "The CIE Lab and LCh values of a colour.",
        help: "Lab is D65 (the sRGB white); lab_d50 is the same colour adapted to D50 (Bradford), \
               as ICC profiles use. L is 0 to 100, a and b about -128 to 127, LCh hue in \
               degrees. Does not touch the document.",
        params: &[Param::req(
            "color",
            Ty::Color,
            "The colour, \"#rrggbb\" (alpha is ignored).",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: colour_to_lab,
    },
    Spec {
        name: "colour_from_lab",
        group: Group::Read,
        summary: "The sRGB colour for a Lab (or LCh) value, and whether it was inside sRGB.",
        help: "Give l, a and b, or l, c (chroma) and h (hue in degrees). in_gamut is false when \
               sRGB cannot show the Lab colour; the returned colour is then mapped as gamut says. \
               Does not touch the document.",
        params: &[
            lab_num("l", "Lightness L, 0 to 100.", -50.0, 150.0),
            lab_num(
                "a",
                "Green (negative) to red (positive), about -128 to 127.",
                -300.0,
                300.0,
            ),
            lab_num(
                "b",
                "Blue (negative) to yellow (positive), about -128 to 127.",
                -300.0,
                300.0,
            ),
            lab_num(
                "c",
                "LCh chroma (used with h instead of a and b).",
                0.0,
                400.0,
            ),
            lab_num(
                "h",
                "LCh hue angle in degrees (used with c instead of a and b).",
                -360.0,
                720.0,
            ),
            GAMUT,
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: colour_from_lab,
    },
    Spec {
        name: "colour_delta_e",
        group: Group::Read,
        summary: "The colour difference (Delta E) between two colours.",
        help: "Returns CIE76 (the distance in Lab) and CIEDE2000, both measured in D65 Lab. \
               Under about 1 for CIEDE2000 a difference is not noticeable. Does not touch the \
               document.",
        params: &[
            Param::req("color_a", Ty::Color, "The first colour, \"#rrggbb\"."),
            Param::req("color_b", Ty::Color, "The second colour, \"#rrggbb\"."),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: colour_delta_e,
    },
    Spec {
        name: "colour_set_lab",
        group: Group::Edit,
        summary: "Set the fill or stroke colour from a Lab (or LCh) value.",
        help: "The same as picking the colour in the Colour panel: the selected shapes change \
               (one undo step), or, with no shape selected, the colour the next shape and the \
               brush use. Give l, a, b or l, c, h. Returns the colour that was set and whether \
               the Lab value was inside sRGB.",
        params: &[
            lab_num("l", "Lightness L, 0 to 100.", -50.0, 150.0),
            lab_num("a", "Green to red, about -128 to 127.", -300.0, 300.0),
            lab_num("b", "Blue to yellow, about -128 to 127.", -300.0, 300.0),
            lab_num("c", "LCh chroma (with h instead of a and b).", 0.0, 400.0),
            lab_num(
                "h",
                "LCh hue in degrees (with c instead of a and b).",
                -360.0,
                720.0,
            ),
            GAMUT,
            Param::opt(
                "target",
                Ty::Enum(&["fill", "stroke"]),
                "Which colour to set (default fill).",
            ),
        ],
        needs_doc: false,
        changes_doc: true,
        destructive: false,
        handler: colour_set_lab,
    },
];

fn hex(rgb: [f64; 3]) -> String {
    let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", q(rgb[0]), q(rgb[1]), q(rgb[2]))
}

fn rgb_f(c: [u8; 4]) -> [f64; 3] {
    [c[0], c[1], c[2]].map(|v| f64::from(v) / 255.0)
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn colour_to_lab(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let c = a
        .color("color")
        .ok_or_else(|| ApiError::new("color is required"))?;
    let rgb = rgb_f(c);
    let lab = rgb_to_lab(rgb, White::D65);
    let lch = lab_to_lch(lab);
    let d50 = rgb_to_lab(rgb, White::D50);
    Ok(Out::json(json!({
        "lab": lab.map(round3),
        "lch": lch.map(round3),
        "lab_d50": d50.map(round3),
    })))
}

/// The Lab triple from l/a/b or l/c/h arguments.
fn lab_args(a: &Args) -> Result<[f64; 3], ApiError> {
    let l = a
        .num("l")
        .ok_or_else(|| ApiError::new("l (lightness) is required"))?;
    match (a.num("a"), a.num("b"), a.num("c"), a.num("h")) {
        (Some(x), Some(y), None, None) => Ok([l, x, y]),
        (None, None, Some(c), Some(h)) => Ok(lch_to_lab([l, c, h])),
        _ => Err(ApiError::new(
            "give either a and b, or c and h (not a mix, not one alone)",
        )),
    }
}

fn gamut(a: &Args) -> GamutMap {
    if a.text("gamut") == Some("clip") {
        GamutMap::Clip
    } else {
        GamutMap::ReduceChroma
    }
}

fn colour_from_lab(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let lab = lab_args(a)?;
    let r = lab_to_rgb(lab, White::D65, gamut(a));
    Ok(Out::json(json!({
        "color": hex(r.rgb),
        "in_gamut": r.in_gamut,
        "lab": lab.map(round3),
    })))
}

fn colour_delta_e(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ca = a
        .color("color_a")
        .ok_or_else(|| ApiError::new("color_a is required"))?;
    let cb = a
        .color("color_b")
        .ok_or_else(|| ApiError::new("color_b is required"))?;
    let (d76, d00) = crate::labui::delta([ca[0], ca[1], ca[2]], [cb[0], cb[1], cb[2]]);
    Ok(Out::json(json!({
        "delta_e_2000": round3(d00),
        "delta_e_76": round3(d76),
        "verdict": crate::labui::describe_delta(d00),
    })))
}

fn colour_set_lab(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let lab = lab_args(a)?;
    let r = lab_to_rgb(lab, White::D65, gamut(a));
    let rgb = crate::labui::rgb_of(lab, gamut(a)).0;
    let target = if a.text("target") == Some("stroke") {
        ColorTarget::Stroke
    } else {
        ColorTarget::Fill
    };
    let old = ui.panel_colour(target);
    ui.api_run(|ui| {
        ui.set_panel_colour(target, [rgb[0], rgb[1], rgb[2], old[3]]);
        ui.finish_panel_colour(rgb);
    })?;
    Ok(Out::json(json!({
        "color": hex(r.rgb),
        "in_gamut": r.in_gamut,
    })))
}
