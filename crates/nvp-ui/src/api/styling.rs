//! Adjustments, filters (live layers and applied for good) and layer effects. All three are
//! "a kind plus named settings": the settings of a kind are listed by `adjustment_kinds` and
//! `filter_kinds`, so an agent never has to know the order of numbers inside the program.

use nvp_core::{
    AddAdjustmentLayer, AddFilterLayer, Adjustment, Filter, LayerEffects, LayerKind, SetAdjustment,
    SetEffects, SetFilter, StrokeRecorder,
};
use serde_json::{Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

/// One setting of a kind, in the order of `params()`: what it is called and how it is stored.
#[derive(Clone, Copy)]
enum Slot {
    /// One number.
    N(&'static str),
    /// A colour: three numbers 0..1.
    C(&'static str),
    /// A switch stored as 0 or 1.
    B(&'static str),
    /// A rectangle given as x, y, width, height and stored as x0, y0, x1, y1.
    R(&'static str),
}

use Slot::{B, C, N, R};

impl Slot {
    fn name(self) -> &'static str {
        match self {
            N(n) | C(n) | B(n) | R(n) => n,
        }
    }

    fn width(self) -> usize {
        match self {
            N(_) | B(_) => 1,
            C(_) => 3,
            R(_) => 4,
        }
    }
}

const ADJUSTMENTS: &[(&str, &[Slot])] = &[
    ("brightness_contrast", &[N("brightness"), N("contrast")]),
    ("exposure", &[N("stops"), N("offset"), N("gamma")]),
    (
        "levels",
        &[
            N("in_black"),
            N("in_white"),
            N("gamma"),
            N("out_black"),
            N("out_white"),
        ],
    ),
    (
        "hue_saturation",
        &[N("hue"), N("saturation"), N("lightness")],
    ),
    ("black_and_white", &[N("red"), N("green"), N("blue")]),
    ("invert", &[]),
    ("threshold", &[N("level")]),
    ("posterize", &[N("levels")]),
    // The curves are special: see `curves_from`.
    ("curves", &[]),
    (
        "color_balance",
        &[
            N("shadows_red"),
            N("shadows_green"),
            N("shadows_blue"),
            N("midtones_red"),
            N("midtones_green"),
            N("midtones_blue"),
            N("highlights_red"),
            N("highlights_green"),
            N("highlights_blue"),
            B("preserve_luminosity"),
        ],
    ),
    ("vibrance", &[N("vibrance"), N("saturation")]),
    // The gradient map and selective colour are special: see `SPECIAL`.
    ("gradient_map", &[]),
    (
        "channel_mixer",
        &[
            N("red_from_red"),
            N("red_from_green"),
            N("red_from_blue"),
            N("green_from_red"),
            N("green_from_green"),
            N("green_from_blue"),
            N("blue_from_red"),
            N("blue_from_green"),
            N("blue_from_blue"),
            N("constant_red"),
            N("constant_green"),
            N("constant_blue"),
            B("monochrome"),
        ],
    ),
    (
        "photo_filter",
        &[C("color"), N("density"), B("preserve_luminosity")],
    ),
    ("selective_colour", &[]),
    (
        "lab_tone",
        &[
            N("lab_l_gain"),
            N("lab_a_shift"),
            N("lab_b_shift"),
            N("lab_chroma"),
        ],
    ),
    (
        "shadows_highlights",
        &[N("shadows"), N("highlights"), N("tonal_width")],
    ),
    // The look-up table is special too: see `lut_adjustment`.
    ("lut3d", &[]),
];

/// Adjustments whose settings are lists, not single numbers: the kind and the parameters that
/// belong to it.
const SPECIAL: &[(&str, &[&str])] = &[
    (
        "curves",
        &["curve_master", "curve_red", "curve_green", "curve_blue"],
    ),
    ("gradient_map", &["gradient_stops"]),
    ("lut3d", &["lut_path", "intensity"]),
    (
        "selective_colour",
        &["selective_ranges", "selective_relative"],
    ),
];

const FILTERS: &[(&str, &[Slot])] = &[
    ("gaussian_blur", &[N("radius")]),
    ("motion_blur", &[N("length"), N("angle")]),
    ("unsharp_mask", &[N("radius"), N("amount")]),
    ("add_noise", &[N("amount"), B("monochrome"), N("seed")]),
    ("pixelate", &[N("size")]),
    ("vignette", &[N("amount"), N("radius"), N("softness")]),
    ("median", &[N("radius")]),
    ("lens_blur", &[N("radius")]),
    ("bloom", &[N("threshold"), N("radius"), N("intensity")]),
    (
        "outer_glow",
        &[C("color"), N("opacity"), N("size"), N("spread")],
    ),
    (
        "drop_shadow",
        &[
            C("color"),
            N("opacity"),
            N("size"),
            N("spread"),
            N("dx"),
            N("dy"),
        ],
    ),
    (
        "inner_shade",
        &[
            C("color"),
            N("opacity"),
            N("size"),
            N("choke"),
            N("dx"),
            N("dy"),
        ],
    ),
    ("color_overlay", &[C("color"), N("opacity")]),
    (
        "stroke",
        &[C("color"), N("opacity"), N("width"), N("position")],
    ),
    (
        "gradient_overlay",
        &[C("from"), C("to"), N("opacity"), N("angle"), R("bounds")],
    ),
    (
        "pattern_overlay",
        &[
            N("pattern"),
            N("scale"),
            N("angle"),
            N("opacity"),
            C("color_a"),
            C("color_b"),
        ],
    ),
    (
        "satin",
        &[
            C("color"),
            N("opacity"),
            N("size"),
            N("spread"),
            N("dx"),
            N("dy"),
        ],
    ),
    (
        "bevel",
        &[
            C("highlight"),
            C("shadow"),
            N("highlight_opacity"),
            N("shadow_opacity"),
            N("size"),
            N("depth"),
            N("dx"),
            N("dy"),
        ],
    ),
    ("high_pass", &[N("radius")]),
    ("emboss", &[N("angle"), N("depth")]),
    (
        "ripple",
        &[N("amplitude"), N("wavelength"), N("phase"), N("axis")],
    ),
    (
        "twirl",
        &[N("angle"), N("extent"), N("center_x"), N("center_y")],
    ),
    (
        "spherize",
        &[N("amount"), N("extent"), N("center_x"), N("center_y")],
    ),
    ("dust_scratches", &[N("radius"), N("threshold")]),
    ("oil_paint", &[N("radius")]),
    ("local_contrast", &[N("radius"), N("amount"), N("edges")]),
    ("clarity", &[N("radius"), N("amount")]),
    (
        "dehaze",
        &[N("strength"), N("patch"), B("auto_light"), C("light")],
    ),
    (
        "cutout",
        &[N("levels"), N("edge_simplicity"), N("edge_fidelity")],
    ),
    (
        "lens_flare",
        &[
            N("style"),
            N("center_x"),
            N("center_y"),
            N("intensity"),
            N("size"),
            C("color"),
            N("ghosts"),
            N("spread"),
            N("blades"),
            N("rotation"),
            N("streak"),
            N("streak_angle"),
            N("dispersion"),
            N("seed"),
            N("falloff"),
            N("ring"),
            N("ring_size"),
        ],
    ),
    ("luma_to_alpha", &[]),
    // Scene colour: 0 = sRGB linear, 1 = ACEScg (AP1), 2 = Rec. 2020 linear.
    ("colour_transform", &[N("from_space"), N("to_space")]),
    (
        "sticker_outline",
        &[
            C("color"),
            N("opacity"),
            N("width"),
            C("color2"),
            N("opacity2"),
            N("width2"),
            N("corners"),
        ],
    ),
];

const EFFECT_KEYS: &[&str] = &[
    "color_overlay",
    "gradient_overlay",
    "pattern_overlay",
    "satin",
    "inner_glow",
    "inner_shadow",
    "bevel",
    "stroke",
    "outer_glow",
    "drop_shadow",
];

const fn num(name: &'static str, doc: &'static str) -> Param {
    Param::opt(
        name,
        Ty::Num {
            min: -100_000.0,
            max: 100_000.0,
        },
        doc,
    )
}

const fn colour(name: &'static str, doc: &'static str) -> Param {
    Param::opt(name, Ty::Color, doc)
}

pub(super) const TARGET: Param = Param::opt(
    "target",
    Ty::Layer,
    "The layer (or group) it should affect: it is put in a group with that layer so only it \
     changes. Without it the new layer goes on top and affects everything below.",
);

pub(super) const USE_SELECTION: Param = Param::opt(
    "use_selection",
    Ty::Bool,
    "Default true: a pixel selection becomes the new layer's mask and is dropped, in the same \
     undo step (as in the program). false keeps the selection and adds no mask.",
);

const ADJ_KIND: Param = Param::req(
    "kind",
    Ty::Enum(&nvp_core::adjust::KINDS),
    "The adjustment.",
);
const FILTER_KIND: Param = Param::req(
    "filter",
    Ty::Enum(&nvp_core::filter::KINDS),
    "The filter. filter_kinds lists the settings of each.",
);

/// The settings an adjustment tool accepts (each belongs to some kinds: see adjustment_kinds).
macro_rules! adj_settings {
    () => {
        [
            num("brightness", "brightness_contrast: -1 to 1."),
            num("contrast", "brightness_contrast: -1 to 1."),
            num("stops", "exposure: -5 to 5 (each stop doubles the light)."),
            num("offset", "exposure: -0.5 to 0.5."),
            num("gamma", "exposure 0.1-4, levels 0.1-10; 1 = none."),
            num("in_black", "levels: 0 to 1."),
            num("in_white", "levels: 0 to 1."),
            num("out_black", "levels: 0 to 1."),
            num("out_white", "levels: 0 to 1."),
            num("hue", "hue_saturation: -180 to 180 degrees."),
            num("saturation", "hue_saturation and vibrance: -1 to 1."),
            num("lightness", "hue_saturation: -1 to 1."),
            num("red", "black_and_white: how much red goes into the grey, 0 to 2."),
            num("green", "black_and_white: 0 to 2."),
            num("blue", "black_and_white: 0 to 2."),
            num("level", "threshold: 0 to 1."),
            num("levels", "posterize: tones per channel, 2 to 255."),
            num("vibrance", "vibrance: -1 to 1."),
            num("shadows_red", "color_balance: -1 to 1 (negative = cyan)."),
            num("shadows_green", "color_balance: -1 to 1 (negative = magenta)."),
            num("shadows_blue", "color_balance: -1 to 1 (negative = yellow)."),
            num("midtones_red", "color_balance: -1 to 1."),
            num("midtones_green", "color_balance: -1 to 1."),
            num("midtones_blue", "color_balance: -1 to 1."),
            num("highlights_red", "color_balance: -1 to 1."),
            num("highlights_green", "color_balance: -1 to 1."),
            num("highlights_blue", "color_balance: -1 to 1."),
            Param::opt("preserve_luminosity", Ty::Bool, "color_balance: keep the brightness."),
            Param::opt("curve_master", Ty::Strings, "curves: control points as \"input,output\" texts, 0 to 1, e.g. [\"0,0\", \"0.5,0.62\", \"1,1\"]."),
            Param::opt("curve_red", Ty::Strings, "curves: the red channel's points."),
            Param::opt("curve_green", Ty::Strings, "curves: the green channel's points."),
            Param::opt("curve_blue", Ty::Strings, "curves: the blue channel's points."),
            Param::opt("gradient_stops", Ty::Strings, "gradient_map: 2 to 8 colour stops as \"position,#rrggbb\" texts, position 0 to 1 (dark to light), e.g. [\"0,#1a0033\", \"0.6,#ff6a00\", \"1,#fff2cc\"]."),
            Param::opt("selective_ranges", Ty::Strings, "selective_colour: changes of ink as \"range,cyan,magenta,yellow,black\" texts, each -1 to 1; ranges are reds, yellows, greens, cyans, blues, magentas, whites, neutrals, blacks, e.g. [\"reds,-0.3,0,0.2,0\"]. Ranges not given keep their value."),
            Param::opt("lut_path", Ty::Str, "lut3d: absolute path of a .cube file (3D table, at most 65 entries per side) inside an allowed folder (file_folders). Required when adding; a new path replaces the table."),
            num("intensity", "lut3d: how much of the look is mixed in, 0 to 1 (default 1)."),
            Param::opt("selective_relative", Ty::Bool, "selective_colour: true = a change is a share of the ink there is (default), false = it is added."),
            num("red_from_red", "channel_mixer: how much of the input red goes into the output red, -2 to 2 (the other eight mixing values are named the same way: green_from_blue ...)."),
            num("red_from_green", "channel_mixer: -2 to 2."),
            num("red_from_blue", "channel_mixer: -2 to 2."),
            num("green_from_red", "channel_mixer: -2 to 2."),
            num("green_from_green", "channel_mixer: -2 to 2."),
            num("green_from_blue", "channel_mixer: -2 to 2."),
            num("blue_from_red", "channel_mixer: -2 to 2."),
            num("blue_from_green", "channel_mixer: -2 to 2."),
            num("blue_from_blue", "channel_mixer: -2 to 2."),
            num("constant_red", "channel_mixer: added to the output red, -1 to 1."),
            num("constant_green", "channel_mixer: -1 to 1."),
            num("constant_blue", "channel_mixer: -1 to 1."),
            Param::opt("monochrome", Ty::Bool, "channel_mixer: one grey made from the red output row."),
            colour("color", "photo_filter: the colour of the lens, e.g. \"#ec8a00\"."),
            num("density", "photo_filter: 0 to 1."),
            num("lab_l_gain", "lab_tone: -1 to 1, scales the CIE lightness L* (L * (1 + gain))."),
            num("lab_a_shift", "lab_tone: -1 to 1, moves a (green to red) by up to 64 units."),
            num("lab_b_shift", "lab_tone: -1 to 1, moves b (blue to yellow) by up to 64 units."),
            num("lab_chroma", "lab_tone: -1 to 1, scales a and b together (1 + chroma); colours outside sRGB are clipped."),
            num("shadows", "shadows_highlights: -1 to 1 (positive brightens the shadows)."),
            num("highlights", "shadows_highlights: -1 to 1 (negative darkens the highlights)."),
            num("tonal_width", "shadows_highlights: 0.05 to 1, how far into the tones each reaches."),
        ]
    };
}

/// The settings a filter or effect accepts (each belongs to some kinds: see filter_kinds).
macro_rules! filter_settings {
    () => {
        [
            num("radius", "gaussian_blur 0-100, local_contrast and clarity 0.5-100, unsharp_mask 0.1-50, median 0-4, dust_scratches 0-4, oil_paint 0-6, lens_blur 0-16, bloom (spread) 0-50, vignette 0-1.5, high_pass 0.1-100."),
            num("length", "motion_blur: 0 to 200 pixels."),
            num("angle", "motion_blur, gradient_overlay, pattern_overlay, emboss (-360 to 360), twirl (-720 to 720): degrees."),
            num("amount", "unsharp_mask 0-5, local_contrast and clarity -1 to 3, add_noise 0-1, vignette -1 to 1, spherize -1 to 1 (negative pinches)."),
            Param::opt("monochrome", Ty::Bool, "add_noise: grey noise."),
            num("seed", "add_noise, lens_flare: 0 to 1000000 (lens_flare: places, sizes and colours of the ghosts)."),
            num("size", "pixelate: block size 1-64; glows, shadows, satin, bevel: blur size 0-100 pixels; lens_flare: 0.1-5, size of the core, glow, rings and ghosts (1 = a glow of about 4 % of the canvas diagonal)."),
            num("softness", "vignette: 0 to 1.5."),
            num("threshold", "bloom: 0 to 1; dust_scratches: 0 to 1 (a pixel is replaced only when it differs from the window median by more than this)."),
            num("intensity", "bloom: 0 to 3; lens_flare: brightness 0 to 4."),
            colour("color", "outer_glow, drop_shadow, inner_shade, color_overlay, stroke, satin; lens_flare: the colour of the light; sticker_outline: the colour of the inner ring."),
            num("opacity", "styles: 0 to 1; sticker_outline: of the inner ring."),
            num("spread", "outer_glow, drop_shadow, satin: 0 to 1; lens_flare: how far the ghosts spread along the line through the middle of the picture, 0 to 2."),
            num("choke", "inner_shade: 0 to 1."),
            num("dx", "drop_shadow, inner_shade, satin, bevel: offset in pixels, -200 to 200."),
            num("dy", "the same, downwards."),
            num("width", "stroke: 0 to 16 pixels; sticker_outline: width of the inner ring, 0 to 256 pixels (the ring is laid behind the picture, round the pixels whose alpha is at least one half)."),
            colour("color2", "sticker_outline: colour of the outer ring (the cut line), laid beneath the inner ring."),
            num("opacity2", "sticker_outline: opacity of the outer ring, 0 to 1 (0 = no outer ring)."),
            num("width2", "sticker_outline: how far the outer ring reaches beyond the inner ring, 0 to 256 pixels."),
            num("corners", "sticker_outline: 0 round corners (an offset of the shape), 1 hard, square corners."),
            num("position", "stroke: 0 outside, 1 inside, 2 centred."),
            colour("from", "gradient_overlay: first colour."),
            colour("to", "gradient_overlay: last colour."),
            Param::opt("bounds", Ty::Rect, "gradient_overlay: the area the gradient spans; default the layer's own."),
            num("pattern", "pattern_overlay: 0 stripes, 1 checks, 2 dots, 3 grid."),
            num("scale", "pattern_overlay: repeat length in pixels, 2 to 200."),
            colour("color_a", "pattern_overlay: first colour."),
            colour("color_b", "pattern_overlay: second colour."),
            colour("highlight", "bevel: light colour."),
            colour("shadow", "bevel: shade colour."),
            num("highlight_opacity", "bevel: 0 to 1."),
            num("shadow_opacity", "bevel: 0 to 1."),
            num("depth", "bevel, emboss: 0 to 5."),
            num("amplitude", "ripple: how far pixels are shifted, 0 to 100 pixels."),
            num("wavelength", "ripple: length of one wave in pixels, 4 to 500."),
            num("phase", "ripple: where the wave starts, -360 to 360 degrees."),
            num("axis", "ripple: 0 both ways, 1 sideways, 2 up and down."),
            num("extent", "twirl, spherize: size of the affected circle as a fraction of half the shorter canvas side, 0.05 to 1.5."),
            num("center_x", "twirl, spherize: the circle's centre as a fraction of the canvas width, 0 to 1; lens_flare: the light, -1 to 2 (it may lie off the canvas)."),
            num("center_y", "twirl, spherize, lens_flare: the same, of the height."),
            num("edges", "local_contrast: how much the brightness may differ before a neighbour stops counting in the blur (0.02 to 1, small = strong halo protection)."),
            num("strength", "dehaze: how much haze to take out, 0 to 1."),
            num("patch", "dehaze: radius of the dark-channel window in pixels, 1 to 15."),
            Param::opt("auto_light", Ty::Bool, "dehaze: estimate the atmospheric light from the haziest pixels (default true); false uses light."),
            colour("light", "dehaze: the atmospheric light colour when auto_light is false, e.g. \"#e6e6e6\"."),
            num("levels", "cutout: number of brightness bands (paper colours), 2 to 8."),
            num("edge_simplicity", "cutout: 0 to 10; larger = smoother, simpler region outlines and fewer small pieces (smoothing blur 1.5 x this, region disc radius 1 + this)."),
            num("edge_fidelity", "cutout: 1 to 3; larger = region edges follow the original picture more closely."),
            num("style", "lens_flare: 0 classic, 1 anamorphic streak, 2 star burst, 3 soft sun, 4 ghost chain, 5 rainbow halo. A new flare, or a changed style, starts from that style's own settings (the light stays where it is); other settings given override them."),
            num("ghosts", "lens_flare: number of ghosts (aperture-shaped reflections on the line from the light through the middle), 0 to 16."),
            num("blades", "lens_flare: aperture blades, 0 = round or 3 to 12; ghosts take this shape and rays come from the blades (an odd number gives twice as many rays)."),
            num("rotation", "lens_flare: turn of the aperture (ghosts and rays), -180 to 180 degrees."),
            num("streak", "lens_flare: streak length as a fraction of the canvas width, 0 to 2 (0 = none)."),
            num("streak_angle", "lens_flare: direction of the streak, -180 to 180 degrees (0 = horizontal)."),
            num("dispersion", "lens_flare: colour fringes of rings and ghosts, 0 to 1."),
            num("falloff", "lens_flare: how quickly the main glow fades, 0.5 to 4 (larger = tighter)."),
            num("ring", "lens_flare: strength of the halo ring round the light, 0 to 4 (0 = no ring, 1 = the style's own ring; the classic style starts at 0.5)."),
            num("ring_size", "lens_flare: scale of the halo ring's radius, 0.2 to 4 (1 = the style's own ring)."),
            num("from_space", "colour_transform: the linear space the values are in: 0 sRGB linear, 1 ACEScg (AP1), 2 Rec. 2020 linear."),
            num("to_space", "colour_transform: the linear space they are carried into (0, 1 or 2 as from_space)."),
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

const ADJ_ADD: &[Param] = cat!(
    [
        ADJ_KIND,
        TARGET,
        Param::opt("name", Ty::Str, "Layer name."),
        USE_SELECTION
    ],
    adj_settings!()
);
const ADJ_SET: &[Param] = cat!(
    [Param::req("layer", Ty::Layer, "The adjustment layer.")],
    adj_settings!()
);
const FILTER_ADD: &[Param] = cat!(
    [
        FILTER_KIND,
        TARGET,
        Param::opt("name", Ty::Str, "Layer name."),
        USE_SELECTION
    ],
    filter_settings!()
);
const FILTER_SET: &[Param] = cat!(
    [Param::req("layer", Ty::Layer, "The filter layer.")],
    filter_settings!()
);
const FILTER_APPLY: &[Param] = cat!(
    [
        Param::req("layer", Ty::Layer, "A plain pixel layer."),
        FILTER_KIND
    ],
    filter_settings!()
);
const EFFECT_SET: &[Param] = cat!(
    [
        Param::req("layer", Ty::Layer, "The layer."),
        Param::req("effect", Ty::Enum(EFFECT_KEYS), "Which effect."),
        Param::opt(
            "enabled",
            Ty::Bool,
            "false removes the effect; default true."
        )
    ],
    filter_settings!()
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "adjustment_kinds",
        group: Group::Read,
        summary: "List the adjustments with their settings, defaults and what they do.",
        help: "Use the setting names with adjustment_add and adjustment_set. Values outside the \
               range are brought into it.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: adjustment_kinds,
    },
    Spec {
        name: "filter_kinds",
        group: Group::Read,
        summary: "List the filters (also the layer styles) with their settings and defaults.",
        help: "Use the setting names with filter_add, filter_set, filter_apply and \
               layer_set_effect.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: filter_kinds,
    },
    Spec {
        name: "adjustment_add",
        group: Group::Edit,
        summary: "Add a live adjustment layer (brightness, curves, hue ...).",
        help: "It changes what is below it and can be edited later with adjustment_set. Give \
               only the settings that belong to the kind (adjustment_kinds). With a pixel \
               selection the selection becomes its mask and is dropped (use_selection: false \
               keeps it). Returns its id and whether it got a mask.",
        params: ADJ_ADD,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: adjustment_add,
    },
    Spec {
        name: "adjustment_set",
        group: Group::Edit,
        summary: "Change the settings of an adjustment layer.",
        help: "Only the settings you give change.",
        params: ADJ_SET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: adjustment_set,
    },
    Spec {
        name: "filter_add",
        group: Group::Edit,
        summary: "Add a live filter layer (blur, noise, glow, shadow ...).",
        help: "It filters what is below it and can be edited later with filter_set. Give only \
               the settings that belong to the filter (filter_kinds). With a pixel selection \
               the selection becomes its mask and is dropped (use_selection: false keeps it). \
               Returns its id and whether it got a mask.",
        params: FILTER_ADD,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: filter_add,
    },
    Spec {
        name: "filter_set",
        group: Group::Edit,
        summary: "Change the settings of a filter layer.",
        help: "Only the settings you give change.",
        params: FILTER_SET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: filter_set,
    },
    Spec {
        name: "filter_apply",
        group: Group::Edit,
        summary: "Apply a filter to a pixel layer for good (limited to the pixel selection).",
        help: "Changes the layer's pixels; undo with history_undo. The layer must be a plain \
               pixel layer that has not been moved, scaled or rotated.",
        params: FILTER_APPLY,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: filter_apply,
    },
    Spec {
        name: "layer_set_effect",
        group: Group::Edit,
        summary: "Turn a layer style on, change it or turn it off (shadow, stroke, glow, bevel ...).",
        help: "Layer styles follow the layer's shape and are applied in this order: \
               color_overlay, gradient_overlay, pattern_overlay, satin, inner_glow, inner_shadow, \
               bevel, stroke, outer_glow, drop_shadow. Give the effect and only the settings that \
               belong to it (others are refused); only the settings you give change, the rest \
               keep their value or the effect's default. Settings per effect: \
               outer_glow: color, opacity, size (blur, 0-100 px), spread. \
               drop_shadow: color, opacity, size, spread, dx, dy (offset px, -200..200). \
               inner_shadow and inner_glow: color, opacity, size, choke, dx, dy. \
               color_overlay: color, opacity. \
               gradient_overlay: from, to, opacity, angle (0 = left to right), bounds. \
               pattern_overlay: pattern (0 stripes, 1 checks, 2 dots, 3 grid), scale, angle, \
               opacity, color_a, color_b. \
               satin: color, opacity, size, spread, dx, dy. \
               bevel: highlight, shadow, highlight_opacity, shadow_opacity, size, depth, dx, dy. \
               stroke: color, opacity, width (0-16 px), position (0 outside, 1 inside, 2 centred). \
               The table below describes each setting for all filters and effects together; read \
               only the part about your effect (for example \"radius\" is not an effect \
               setting). enabled=false removes the effect.",
        params: EFFECT_SET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_effect,
    },
];

fn names_of(slots: &[Slot]) -> Vec<&'static str> {
    slots.iter().map(|s| s.name()).collect()
}

/// Puts the settings the agent gave into the list of numbers, after checking that every one
/// belongs to the kind.
fn apply_settings(
    kind: &str,
    slots: &[Slot],
    all: &[&'static str],
    args: &Args,
    base: &mut [f32],
) -> Result<(), ApiError> {
    for name in all {
        if args.has(name) && !slots.iter().any(|s| s.name() == *name) {
            return Err(ApiError::new(format!(
                "{kind} has no setting \"{name}\"; its settings are: {}",
                if slots.is_empty() {
                    "none".to_string()
                } else {
                    names_of(slots).join(", ")
                }
            )));
        }
    }
    let mut i = 0;
    for s in slots {
        match *s {
            N(n) => {
                if let Some(v) = args.num(n) {
                    base[i] = v as f32;
                }
            }
            B(n) => {
                if let Some(v) = args.flag(n) {
                    base[i] = f32::from(u8::from(v));
                }
            }
            C(n) => {
                if let Some(c) = args.color(n) {
                    for k in 0..3 {
                        base[i + k] = f32::from(c[k]) / 255.0;
                    }
                }
            }
            R(n) => {
                if let Some([x, y, w, h]) = args.rect(n) {
                    base[i..i + 4].copy_from_slice(&[
                        x as f32,
                        y as f32,
                        (x + w) as f32,
                        (y + h) as f32,
                    ]);
                }
            }
        }
        i += s.width();
    }
    Ok(())
}

fn all_filter_names() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = FILTERS
        .iter()
        .flat_map(|(_, s)| s.iter().map(|s| s.name()))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

fn all_adjust_names() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = ADJUSTMENTS
        .iter()
        .flat_map(|(_, s)| s.iter().map(|s| s.name()))
        .collect();
    v.extend(SPECIAL.iter().flat_map(|(_, names)| names.iter().copied()));
    v.sort_unstable();
    v.dedup();
    v
}

fn filter_slots(kind: &str) -> Result<&'static [Slot], ApiError> {
    if nvp_core::FxKind::parse(kind).is_some() {
        return Err(ApiError::new(format!(
            "{kind} is a library effect: use effect_add and effect_set (effect_list lists its \
             settings)"
        )));
    }
    FILTERS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, s)| *s)
        .ok_or_else(|| ApiError::new(format!("unknown filter {kind}; filter_kinds lists them")))
}

/// A filter of `kind` from the settings given, starting from `base` (or the kind's defaults).
fn build_filter(kind: &str, args: &Args, base: Option<Filter>) -> Result<Filter, ApiError> {
    let slots = filter_slots(kind)?;
    let start = base
        .or_else(|| Filter::default_for(kind))
        .ok_or_else(|| ApiError::new(format!("unknown filter {kind}")))?;
    // A lens flare's style is a starting look: a new flare or a changed style starts from that
    // style's settings, keeping the light where it is.
    let start = match start {
        Filter::LensFlare(f) => match args.num("style") {
            Some(v) if v.is_finite() => {
                let style = (v
                    .round()
                    .clamp(0.0, (nvp_core::flare::FLARE_STYLES.len() - 1) as f64))
                    as u32;
                if base.is_none() || style != f.style {
                    let keep = if base.is_some() {
                        f
                    } else {
                        nvp_core::LensFlare::preset(style)
                    };
                    Filter::LensFlare(nvp_core::LensFlare {
                        x: keep.x,
                        y: keep.y,
                        ..nvp_core::LensFlare::preset(style)
                    })
                } else {
                    start
                }
            }
            _ => start,
        },
        other => other,
    };
    let mut p = start.params();
    apply_settings(kind, slots, &all_filter_names(), args, &mut p)?;
    Filter::from_params(kind, &p)
        .ok_or_else(|| ApiError::new(format!("{kind}: the settings do not fit")))
}

fn describe_kind(label: &str, kind: &str, slots: &[Slot], defaults: &[f32]) -> Value {
    let mut i = 0;
    let mut settings = Vec::new();
    for s in slots {
        let w = s.width();
        let d = &defaults[i.min(defaults.len())..(i + w).min(defaults.len())];
        let value = match s {
            C(_) if d.len() == 3 => json!(format!(
                "#{:02x}{:02x}{:02x}",
                (d[0] * 255.0).round() as u8,
                (d[1] * 255.0).round() as u8,
                (d[2] * 255.0).round() as u8
            )),
            R(_) => json!("the layer's own area"),
            B(_) => json!(d.first().is_some_and(|v| *v > 0.5)),
            _ => json!(d.first()),
        };
        settings.push(json!({"name": s.name(), "default": value}));
        i += w;
    }
    json!({"kind": kind, "label": label, "settings": settings})
}

fn adjustment_kinds(_: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let kinds: Vec<Value> = ADJUSTMENTS
        .iter()
        .map(|(kind, slots)| {
            let d = Adjustment::default_for(kind)
                .map(|a| a.params())
                .unwrap_or_default();
            let mut v = describe_kind(Adjustment::label_of(kind), kind, slots, &d);
            if *kind == "curves" {
                v["settings"] = json!([
                    {"name": "curve_master", "default": ["0,0", "1,1"]},
                    {"name": "curve_red", "default": ["0,0", "1,1"]},
                    {"name": "curve_green", "default": ["0,0", "1,1"]},
                    {"name": "curve_blue", "default": ["0,0", "1,1"]},
                ]);
            }
            if *kind == "gradient_map" {
                v["settings"] = json!([
                    {"name": "gradient_stops", "default": ["0,#000000", "1,#ffffff"]},
                ]);
            }
            if *kind == "lut3d" {
                v["settings"] = json!([
                    {"name": "lut_path", "default": null},
                    {"name": "intensity", "default": 1.0},
                ]);
            }
            if *kind == "selective_colour" {
                v["settings"] = json!([
                    {"name": "selective_ranges", "default": []},
                    {"name": "selective_relative", "default": true},
                ]);
            }
            v
        })
        .collect();
    Ok(Out::json(json!({"adjustments": kinds})))
}

fn filter_kinds(_: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let kinds: Vec<Value> = FILTERS
        .iter()
        .map(|(kind, slots)| {
            let d = Filter::default_for(kind)
                .map(|f| f.params())
                .unwrap_or_default();
            describe_kind(Filter::label_of(kind), kind, slots, &d)
        })
        .collect();
    Ok(Out::json(json!({"filters": kinds})))
}

/// Curves from "x,y" texts; `None` keeps what the base had.
fn curve_from(texts: Vec<&str>) -> Result<nvp_core::adjust::Curve, ApiError> {
    let mut pts = Vec::new();
    for t in texts {
        let (x, y) = t
            .split_once(',')
            .and_then(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?)))
            .ok_or_else(|| {
                ApiError::new(format!(
                    "\"{t}\" is not a point: write \"input,output\" with numbers from 0 to 1"
                ))
            })?;
        pts.push((x, y));
    }
    Ok(nvp_core::adjust::clean_curve(&pts))
}

/// Gradient map stops from "position,#rrggbb" texts.
fn stops_from(texts: &[&str]) -> Result<Vec<nvp_core::adjust::MapStop>, ApiError> {
    let mut stops = Vec::new();
    for t in texts {
        let bad = || {
            ApiError::new(format!(
                "\"{t}\" is not a stop: write \"position,#rrggbb\" with the position from 0 to 1"
            ))
        };
        let (pos, color) = t.split_once(',').ok_or_else(bad)?;
        let pos = pos.trim().parse::<f32>().map_err(|_| bad())?;
        let c = super::value::parse_color(color).ok_or_else(bad)?;
        if !pos.is_finite() {
            return Err(bad());
        }
        stops.push(nvp_core::adjust::MapStop {
            pos,
            color: [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0),
        });
    }
    if stops.len() < 2 || stops.len() > nvp_core::adjust::MAX_MAP_STOPS {
        return Err(ApiError::new(format!(
            "a gradient map needs 2 to {} stops, not {}",
            nvp_core::adjust::MAX_MAP_STOPS,
            stops.len()
        )));
    }
    Ok(nvp_core::adjust::clean_stops(&stops))
}

/// One selective colour range from "range,cyan,magenta,yellow,black".
fn range_from(text: &str) -> Result<(usize, [f32; 4]), ApiError> {
    let bad = || {
        ApiError::new(format!(
            "\"{text}\" is not a range: write \"reds,-0.3,0,0.2,0\" (range, then cyan, magenta, yellow, black from -1 to 1); ranges: {}",
            nvp_core::adjust::RANGE_NAMES
                .iter()
                .map(|n| n.to_lowercase())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    };
    let mut parts = text.split(',').map(str::trim);
    let name = parts.next().ok_or_else(bad)?.to_lowercase();
    let i = nvp_core::adjust::RANGE_NAMES
        .iter()
        .position(|n| n.to_lowercase() == name)
        .ok_or_else(bad)?;
    let mut v = [0.0f32; 4];
    for slot in &mut v {
        *slot = parts
            .next()
            .and_then(|p| p.parse::<f32>().ok())
            .filter(|x| x.is_finite())
            .ok_or_else(bad)?;
    }
    if parts.next().is_some() {
        return Err(bad());
    }
    Ok((i, v))
}

fn build_adjustment(
    kind: &str,
    args: &Args,
    base: Option<Adjustment>,
) -> Result<Adjustment, ApiError> {
    let slots = ADJUSTMENTS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, s)| *s)
        .ok_or_else(|| {
            ApiError::new(format!(
                "unknown adjustment {kind}; adjustment_kinds lists them"
            ))
        })?;
    let start = base
        .or_else(|| Adjustment::default_for(kind))
        .ok_or_else(|| ApiError::new(format!("unknown adjustment {kind}")))?;
    if let Some((_, own)) = SPECIAL.iter().find(|(k, _)| *k == kind) {
        for name in all_adjust_names() {
            if args.has(name) && !own.contains(&name) {
                return Err(ApiError::new(format!(
                    "{kind} has no setting \"{name}\"; its settings are: {}",
                    own.join(", ")
                )));
            }
        }
    }
    if let Adjustment::GradientMap { stops } = start {
        let stops = match args.strings("gradient_stops") {
            Some(t) => stops_from(&t)?,
            None => stops,
        };
        return Ok(Adjustment::GradientMap { stops });
    }
    if let Adjustment::SelectiveColour {
        mut ranges,
        mut relative,
    } = start
    {
        if let Some(t) = args.strings("selective_ranges") {
            for text in t {
                let (i, v) = range_from(text)?;
                ranges[i] = v;
            }
        }
        if let Some(r) = args.flag("selective_relative") {
            relative = r;
        }
        let mut p: Vec<f32> = ranges.iter().flatten().copied().collect();
        p.push(f32::from(u8::from(relative)));
        return Adjustment::from_params(kind, &p)
            .ok_or_else(|| ApiError::new(format!("{kind}: the settings do not fit")));
    }
    if kind == "curves" {
        let Adjustment::Curves {
            mut master,
            mut red,
            mut green,
            mut blue,
        } = start
        else {
            return Err(ApiError::new("that is not a curves layer"));
        };
        for (name, curve) in [
            ("curve_master", &mut master),
            ("curve_red", &mut red),
            ("curve_green", &mut green),
            ("curve_blue", &mut blue),
        ] {
            if let Some(t) = args.strings(name) {
                *curve = curve_from(t)?;
            }
        }
        return Ok(Adjustment::Curves {
            master,
            red,
            green,
            blue,
        });
    }
    let mut p = start.params();
    apply_settings(kind, slots, &all_adjust_names(), args, &mut p)?;
    Adjustment::from_params(kind, &p)
        .ok_or_else(|| ApiError::new(format!("{kind}: the settings do not fit")))
}

pub(super) fn point_at(ui: &mut Ui, args: &Args) -> Result<(), ApiError> {
    if args.has("target") {
        let t = args.layer(ui, "target")?;
        ui.selected = Some(t);
    } else {
        ui.selected = None;
    }
    ui.extra_selected.clear();
    ui.extra_for = ui.selected;
    Ok(())
}

/// A look-up table adjustment from `lut_path` and `intensity`, starting from `base`.
fn lut_adjustment(ui: &Ui, a: &Args, base: Option<Adjustment>) -> Result<Adjustment, ApiError> {
    for name in all_adjust_names() {
        if a.has(name) && !["lut_path", "intensity"].contains(&name) {
            return Err(ApiError::new(format!(
                "lut3d has no setting \"{name}\"; its settings are: lut_path, intensity"
            )));
        }
    }
    let (mut lut, mut intensity) = match base {
        Some(Adjustment::Lut3D { lut, intensity }) => (Some(lut), intensity),
        _ => (None, 1.0),
    };
    if let Some(raw) = a.text("lut_path") {
        let path = super::files::check_path(ui, raw, true)?;
        let table = nvp_io::cube::read_cube(&path).map_err(|e| ApiError::new(e.to_string()))?;
        lut = Some(std::sync::Arc::new(table));
    }
    if let Some(v) = a.num("intensity") {
        intensity = (v as f32).clamp(0.0, 1.0);
    }
    let lut = lut.ok_or_else(|| {
        ApiError::new("lut3d needs \"lut_path\": the absolute path of a .cube file")
    })?;
    Ok(Adjustment::Lut3D { lut, intensity })
}

fn adjustment_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let kind = a.text("kind").unwrap_or("brightness_contrast");
    let adj = if kind == "lut3d" {
        lut_adjustment(ui, a, None)?
    } else {
        build_adjustment(kind, a, None)?
    };
    point_at(ui, a)?;
    let name = a.text("name").map_or_else(
        || match &adj {
            Adjustment::Lut3D { lut, .. } if !lut.title.is_empty() => lut.title.clone(),
            _ => Adjustment::label_of(kind).to_string(),
        },
        str::to_string,
    );
    let new = ui
        .add_effect_layer_as(
            "New adjustment layer",
            move |parent| Box::new(AddAdjustmentLayer::new(parent, name, adj)),
            true,
            a.flag("use_selection").unwrap_or(true),
        )
        .ok_or_else(|| {
            ApiError::new(
                ui.message
                    .clone()
                    .unwrap_or_else(|| "could not add the layer".into()),
            )
        })?;
    let masked = ui.doc.mask(new).is_some();
    Ok(Out::json(
        json!({"ok": true, "layer": new.0, "masked": masked}),
    ))
}

fn adjustment_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let current = ui
        .doc
        .adjustment(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not an adjustment layer", id.0)))?;
    let kind = current.kind();
    let adj = if kind == "lut3d" {
        lut_adjustment(ui, a, Some(current))?
    } else {
        build_adjustment(kind, a, Some(current))?
    };
    ui.api_apply(Box::new(SetAdjustment::new(id, adj)))?;
    Ok(Out::ok("changed"))
}

fn filter_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let kind = a.text("filter").unwrap_or("gaussian_blur");
    let filter = build_filter(kind, a, None)?;
    if filter.is_cpu_only() {
        return Err(ApiError::new(format!(
            "{kind} cannot be a live filter layer; use filter_apply on a pixel layer"
        )));
    }
    point_at(ui, a)?;
    let name = a
        .text("name")
        .map_or_else(|| Filter::label_of(kind).to_string(), str::to_string);
    let new = ui
        .add_effect_layer_as(
            "New filter layer",
            move |parent| Box::new(AddFilterLayer::new(parent, name, filter)),
            true,
            a.flag("use_selection").unwrap_or(true),
        )
        .ok_or_else(|| {
            ApiError::new(
                ui.message
                    .clone()
                    .unwrap_or_else(|| "could not add the layer".into()),
            )
        })?;
    let masked = ui.doc.mask(new).is_some();
    Ok(Out::json(
        json!({"ok": true, "layer": new.0, "masked": masked}),
    ))
}

fn filter_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let current = *ui
        .doc
        .filter(id)
        .ok_or_else(|| ApiError::new(format!("layer {} is not a filter layer", id.0)))?;
    let filter = build_filter(current.kind(), a, Some(current))?;
    ui.api_apply(Box::new(SetFilter::new(id, filter)))?;
    Ok(Out::ok("changed"))
}

fn filter_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let filter = build_filter(a.text("filter").unwrap_or("gaussian_blur"), a, None)?;
    if filter.is_identity() {
        return Err(ApiError::new("these settings change nothing"));
    }
    let plain = ui
        .doc
        .layer(id)
        .is_some_and(|l| l.kind == LayerKind::Pixel && !l.locked)
        && ui.doc.text(id).is_none()
        && ui.doc.vector(id).is_none()
        && ui.doc.table(id).is_none()
        && ui.doc.imageframe(id).is_none();
    if !plain {
        return Err(ApiError::new(format!(
            "layer {} must be an unlocked plain pixel layer (use filter_add for a live filter)",
            id.0
        )));
    }
    if !ui.doc.effective_transform(id).is_identity() {
        return Err(ApiError::new(
            "the layer has been moved, scaled or rotated: apply its transform first",
        ));
    }
    let selection = ui.doc.selection().cloned();
    let mut rec = StrokeRecorder::new(id);
    let space = ui.doc.blend_space();
    if let Some(img) = ui.doc.pixels_mut(id) {
        nvp_raster::filter::filter_pixels_in(img, &mut rec, &filter, selection.as_ref(), space);
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => ui.api_record(Box::new(cmd.labelled("Filter"))),
        None => return Err(ApiError::new("the filter changed no pixels")),
    }
    Ok(Out::ok("applied"))
}

fn layer_set_effect(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let key = a.text("effect").unwrap_or("drop_shadow");
    let mut effects: LayerEffects = ui.doc.effects(id).copied().unwrap_or_default();
    if a.flag("enabled") == Some(false) {
        effects.set_slot(key, None);
    } else {
        let current = effects
            .slot(key)
            .or_else(|| LayerEffects::standard(key))
            .ok_or_else(|| ApiError::new(format!("unknown effect {key}")))?;
        let filter = build_filter(current.kind(), a, Some(current))?;
        if !effects.set_slot(key, Some(filter)) {
            return Err(ApiError::new(format!("{key}: the settings do not fit")));
        }
    }
    let new = effects.cleaned();
    ui.api_apply(Box::new(SetEffects::new(id, Some(new))))?;
    Ok(Out::json(
        json!({"ok": true, "effects": EFFECT_KEYS.iter().filter(|k| new.slot(k).is_some()).collect::<Vec<_>>()}),
    ))
}

fn hex3(c: &[f32]) -> String {
    let e = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", e(c[0]), e(c[1]), e(c[2]))
}

/// The settings of a kind by name, in the form the setters take (colours as #rrggbb, switches
/// as true/false, rectangles as [x, y, width, height]).
fn settings_json(slots: &[Slot], p: &[f32]) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    let mut i = 0;
    for s in slots {
        let w = s.width();
        if i + w > p.len() {
            break;
        }
        let v = &p[i..i + w];
        let value = match s {
            N(_) => json!(v[0]),
            B(_) => json!(v[0] > 0.5),
            C(_) => json!(hex3(v)),
            R(_) => json!([v[0], v[1], v[2] - v[0], v[3] - v[1]]),
        };
        m.insert(s.name().to_string(), value);
        i += w;
    }
    m
}

/// An adjustment as `{kind, settings...}` with the names `adjustment_set` takes.
pub(super) fn adjustment_json(a: &Adjustment) -> Value {
    let kind = a.kind();
    let slots = ADJUSTMENTS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or(&[][..], |(_, s)| *s);
    let mut m = settings_json(slots, &a.params());
    let curve = |c: &nvp_core::adjust::Curve| -> Vec<String> {
        c.iter().map(|(x, y)| format!("{x},{y}")).collect()
    };
    match a {
        Adjustment::Curves {
            master,
            red,
            green,
            blue,
        } => {
            m.insert("curve_master".into(), json!(curve(master)));
            m.insert("curve_red".into(), json!(curve(red)));
            m.insert("curve_green".into(), json!(curve(green)));
            m.insert("curve_blue".into(), json!(curve(blue)));
        }
        Adjustment::GradientMap { stops } => {
            let s: Vec<String> = stops
                .iter()
                .map(|s| format!("{},{}", s.pos, hex3(&s.color)))
                .collect();
            m.insert("gradient_stops".into(), json!(s));
        }
        Adjustment::SelectiveColour { ranges, relative } => {
            let r: Vec<String> = ranges
                .iter()
                .enumerate()
                .filter(|(_, v)| v.iter().any(|x| *x != 0.0))
                .map(|(i, v)| {
                    format!(
                        "{},{},{},{},{}",
                        nvp_core::adjust::RANGE_NAMES[i].to_lowercase(),
                        v[0],
                        v[1],
                        v[2],
                        v[3]
                    )
                })
                .collect();
            m.insert("selective_ranges".into(), json!(r));
            m.insert("selective_relative".into(), json!(relative));
        }
        Adjustment::Lut3D { intensity, .. } => {
            m.insert("intensity".into(), json!(intensity));
        }
        _ => {}
    }
    m.insert("kind".into(), json!(kind));
    Value::Object(m)
}

/// A live filter (or effect) as `{kind, settings...}` with the names `filter_set` takes.
pub(super) fn filter_json(f: &Filter) -> Value {
    if let Filter::Fx(fx) = f {
        return super::fxlibrary::fx_json(fx);
    }
    let kind = f.kind();
    let mut m = filter_slots(kind)
        .map(|s| settings_json(s, &f.params()))
        .unwrap_or_default();
    m.insert("kind".into(), json!(kind));
    Value::Object(m)
}

/// Every layer effect that is on, by its slot key, with its settings.
pub(super) fn effects_json(e: &LayerEffects) -> Value {
    let mut m = serde_json::Map::new();
    for k in EFFECT_KEYS {
        if let Some(f) = e.slot(k) {
            m.insert((*k).to_string(), filter_json(&f));
        }
    }
    Value::Object(m)
}

#[cfg(test)]
pub(super) fn tables_are_consistent() {
    // Every kind in the program has a table and the numbers line up with `params()`.
    // Library effects have their own table (nvp_core::fxlib) and commands (effect_*).
    for kind in nvp_core::filter::KINDS
        .iter()
        .filter(|k| nvp_core::FxKind::parse(k).is_none())
    {
        let slots = filter_slots(kind).expect("a table for every filter kind");
        let d = Filter::default_for(kind).expect("default").params();
        assert_eq!(
            slots.iter().map(|s| s.width()).sum::<usize>(),
            d.len(),
            "{kind}"
        );
    }
    for kind in nvp_core::adjust::KINDS {
        let (_, slots) = ADJUSTMENTS
            .iter()
            .find(|(k, _)| *k == kind)
            .expect("adjustment table");
        if !SPECIAL.iter().any(|(k, _)| *k == kind) {
            let d = Adjustment::default_for(kind).expect("default").params();
            assert_eq!(
                slots.iter().map(|s| s.width()).sum::<usize>(),
                d.len(),
                "{kind}"
            );
        }
    }
    // Every name in a table is offered as a parameter of the tools.
    let filter_params: Vec<&str> = FILTER_ADD.iter().map(|p| p.name).collect();
    for n in all_filter_names() {
        assert!(
            filter_params.contains(&n),
            "filter setting {n} is not a parameter"
        );
    }
    let adj_params: Vec<&str> = ADJ_ADD.iter().map(|p| p.name).collect();
    for n in all_adjust_names() {
        assert!(
            adj_params.contains(&n),
            "adjustment setting {n} is not a parameter"
        );
    }
    assert_eq!(EFFECT_KEYS.len(), nvp_core::EFFECT_SLOTS.len());
    for (k, _) in nvp_core::EFFECT_SLOTS {
        assert!(EFFECT_KEYS.contains(&k), "{k}");
    }
}
