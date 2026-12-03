//! Adjustment layers: colour corrections that act on everything below them.
//!
//! This is the CPU reference (the answer key the GPU shader in `nvp-gpu` is tested against).
//! Corrections work on colours the way people expect from photo editors: on the display
//! (sRGB-encoded) values, except `Exposure`, which works in linear light like a camera.
//! Alpha is never touched.

use std::f32::consts::PI;
use std::sync::Arc;

use crate::lut3d::Lut3d;

/// sRGB encoding helpers (kept here so `nvp-core` needs no dependency).
fn enc(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn dec(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Adjustment {
    /// Both -1..=1.
    BrightnessContrast {
        brightness: f32,
        contrast: f32,
    },
    /// `stops` -5..=5 (each stop doubles the light), `offset` -0.5..=0.5, `gamma` 0.1..=4 (1 = none).
    Exposure {
        stops: f32,
        offset: f32,
        gamma: f32,
    },
    /// Black/white points and output range 0..=1, `gamma` 0.1..=10 (1 = none; above 1 brightens).
    Levels {
        in_black: f32,
        in_white: f32,
        gamma: f32,
        out_black: f32,
        out_white: f32,
    },
    /// `hue` in degrees -180..=180, the others -1..=1.
    HueSaturation {
        hue: f32,
        saturation: f32,
        lightness: f32,
    },
    /// How much of each channel goes into the grey, 0..=2.
    BlackAndWhite {
        red: f32,
        green: f32,
        blue: f32,
    },
    Invert,
    /// Pixels brighter than `level` (0..=1) become white, the rest black.
    Threshold {
        level: f32,
    },
    /// Number of tones per channel, 2..=255.
    Posterize {
        levels: u32,
    },
    /// Tone curves on the sRGB-encoded values: `master` first, then one curve per channel.
    /// Each curve is control points `(input, output)` in 0..=1, sorted by input.
    Curves {
        master: Curve,
        red: Curve,
        green: Curve,
        blue: Curve,
    },
    /// Shifts colours separately in the shadows, midtones and highlights. Each triple is
    /// (cyan-red, magenta-green, yellow-blue) in -1..=1; positive means towards red, green, blue.
    /// With `preserve_luminosity` the brightness of every pixel is kept.
    ColorBalance {
        shadows: [f32; 3],
        midtones: [f32; 3],
        highlights: [f32; 3],
        preserve_luminosity: bool,
    },
    /// `vibrance` -1..=1 changes the saturation of dull colours more than of colours that are
    /// already vivid (so skin tones and strong colours do not blow out); `saturation` -1..=1
    /// changes all colours equally.
    Vibrance {
        vibrance: f32,
        saturation: f32,
    },
    /// Replaces every colour by a colour from a gradient picked by the pixel's brightness
    /// (Rec. 709 luminance of the displayed values): `stops` are 2..=`MAX_MAP_STOPS` colour
    /// stops sorted by position.
    GradientMap {
        stops: Vec<MapStop>,
    },
    /// Every output channel is a mix of the three input channels plus a constant:
    /// `matrix[out][in]` -2..=2 and `constant[out]` -1..=1. With `monochrome` the first row
    /// (and constant) makes one grey that goes into all three channels.
    ChannelMixer {
        matrix: [[f32; 3]; 3],
        constant: [f32; 3],
        monochrome: bool,
    },
    /// A tinted lens in front of the picture: the colour is multiplied in by `density` 0..=1.
    /// With `preserve_luminosity` the brightness of every pixel is kept.
    PhotoFilter {
        color: [f32; 3],
        density: f32,
        preserve_luminosity: bool,
    },
    /// Changes the ink (cyan, magenta, yellow, black, each -1..=1) of nine colour ranges, in
    /// the order of `RANGE_NAMES`. With `relative` a change is a share of the ink there is,
    /// otherwise it is added.
    SelectiveColour {
        ranges: [[f32; 4]; 9],
        relative: bool,
    },
    /// Lifts or darkens the shadows and the highlights separately: `shadows` and `highlights`
    /// -1..=1 (positive brightens), `width` 0.05..=1 is how far into the tones each reaches.
    ShadowsHighlights {
        shadows: f32,
        highlights: f32,
        width: f32,
    },
    /// A 3D look-up table (a `.cube` look) sampled on the displayed values; `intensity` 0..=1
    /// mixes between the picture (0) and the full look (1). The table itself is not among the
    /// `params()` (it is stored beside them), and `from_params` gives an identity cube of the
    /// saved size.
    Lut3D {
        lut: Arc<Lut3d>,
        intensity: f32,
    },
    /// Tone and colour in CIE Lab (D65): `l_gain` -1..=1 scales the lightness L* (`L * (1 + g)`),
    /// `chroma` -1..=1 scales a and b together (`1 + c`), then `a_shift` and `b_shift` -1..=1
    /// add up to 64 units to a and b. Results outside sRGB are clipped per channel.
    LabTone {
        l_gain: f32,
        a_shift: f32,
        b_shift: f32,
        chroma: f32,
    },
}

/// One colour stop of a gradient map: `pos` 0..=1 and an sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapStop {
    pub pos: f32,
    pub color: [f32; 3],
}

/// Most stops a gradient map may have.
pub const MAX_MAP_STOPS: usize = 8;

/// The colour ranges of a selective colour adjustment, in order.
pub const RANGE_NAMES: [&str; 9] = [
    "Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas", "Whites", "Neutrals", "Blacks",
];

/// A map from black to white: the default and a safe fallback.
pub fn default_map() -> Vec<MapStop> {
    vec![
        MapStop {
            pos: 0.0,
            color: [0.0; 3],
        },
        MapStop {
            pos: 1.0,
            color: [1.0; 3],
        },
    ]
}

/// Brings stops into a usable state: finite, in range, sorted by position, 2..=`MAX_MAP_STOPS`.
pub fn clean_stops(stops: &[MapStop]) -> Vec<MapStop> {
    let mut v: Vec<MapStop> = stops
        .iter()
        .take(MAX_MAP_STOPS)
        .map(|s| MapStop {
            pos: finite(s.pos, 0.0, 1.0, 0.0),
            color: s.color.map(|c| finite(c, 0.0, 1.0, 0.0)),
        })
        .collect();
    v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if v.len() < 2 {
        return default_map();
    }
    v
}

/// The colour of a (sorted) gradient at `t` 0..=1. The GPU shader does exactly this.
pub fn map_color(stops: &[MapStop], t: f32) -> [f32; 3] {
    let n = stops.len();
    if n == 0 {
        return [t; 3];
    }
    if t <= stops[0].pos {
        return stops[0].color;
    }
    if t >= stops[n - 1].pos {
        return stops[n - 1].color;
    }
    let mut k = 0;
    while k + 2 < n && t >= stops[k + 1].pos {
        k += 1;
    }
    let (a, b) = (stops[k], stops[k + 1]);
    let f = ((t - a.pos) / (b.pos - a.pos).max(1e-6)).clamp(0.0, 1.0);
    [0, 1, 2].map(|c| a.color[c] + (b.color[c] - a.color[c]) * f)
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The tone Shadows / Highlights sorts a colour by: halfway between its luma and its brightest
/// channel. Luma alone put saturated bright colours (#ff44eb: luma 0.47, red at 255) in the
/// midtones, so Highlights never reached them; greys keep their luma (all three agree).
/// `adjust.wgsl` case 15 must match.
pub fn sh_tone(c: [f32; 3]) -> f32 {
    0.5 * (luma(c) + c[0].max(c[1]).max(c[2]))
}

/// How far `a_shift` and `b_shift` of 1 move a and b.
const LAB_SHIFT: f32 = 64.0;

/// The Lab tone adjustment for one pixel of DISPLAY (sRGB-encoded) values; returns display values.
/// Written in `f32` with the same steps as `adjust.wgsl` (case 17).
fn lab_tone(e: [f32; 3], l_gain: f32, a_shift: f32, b_shift: f32, chroma: f32) -> [f32; 3] {
    use crate::lab::{EPS, KAPPA, SRGB_TO_XYZ, White, XYZ_TO_SRGB};
    let m = |t: &[[f64; 3]; 3], v: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|i| {
            t[i][0] as f32 * v[0] + t[i][1] as f32 * v[1] + t[i][2] as f32 * v[2]
        })
    };
    let (eps, kappa) = (EPS as f32, KAPPA as f32);
    let white = White::D65.xyz().map(|v| v as f32);
    let f = |t: f32| {
        if t > eps {
            t.cbrt()
        } else {
            (kappa * t + 16.0) / 116.0
        }
    };
    let f_inv = |t: f32| {
        let t3 = t * t * t;
        if t3 > eps {
            t3
        } else {
            (116.0 * t - 16.0) / kappa
        }
    };
    let xyz = m(&SRGB_TO_XYZ, e.map(dec));
    let (fx, fy, fz) = (
        f(xyz[0] / white[0]),
        f(xyz[1] / white[1]),
        f(xyz[2] / white[2]),
    );
    let l = 116.0 * fy - 16.0;
    let (a, b) = (500.0 * (fx - fy), 200.0 * (fy - fz));
    let l = (l * (1.0 + l_gain)).clamp(0.0, 100.0);
    let scale = 1.0 + chroma;
    let a = a * scale + a_shift * LAB_SHIFT;
    let b = b * scale + b_shift * LAB_SHIFT;
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let xyz = [
        white[0] * f_inv(fx),
        white[1] * f_inv(fy),
        white[2] * f_inv(fz),
    ];
    m(&XYZ_TO_SRGB, xyz).map(|v| enc(v.clamp(0.0, 1.0)))
}

/// Moves `v` towards white (`a` > 0) or black (`a` < 0) by `a * w / 2` of the way.
fn tone_shift(v: f32, a: f32, w: f32) -> f32 {
    if a >= 0.0 {
        v + (1.0 - v) * a * w * 0.5
    } else {
        v + v * a * w * 0.5
    }
}

/// Weights (0..=1) of the nine selective-colour ranges for a colour: six hues weighted by a
/// triangle of 60 degrees and by chroma, whites (light in every channel), neutrals (little
/// chroma, mid lightness) and blacks (dark in every channel).
pub fn range_weights(e: [f32; 3]) -> [f32; 9] {
    let mx = e[0].max(e[1]).max(e[2]);
    let mn = e[0].min(e[1]).min(e[2]);
    let chroma = mx - mn;
    let hue = rgb_to_hsl(e).0 * 360.0;
    let mut w = [0.0f32; 9];
    for (i, slot) in w.iter_mut().enumerate().take(6) {
        let d = (hue - 60.0 * i as f32).abs();
        let d = d.min(360.0 - d);
        *slot = (1.0 - d / 60.0).max(0.0) * chroma;
    }
    w[6] = ((mn - 0.5) * 2.0).clamp(0.0, 1.0);
    w[7] = (1.0 - chroma) * (1.0 - (mx + mn - 1.0).abs());
    w[8] = ((0.5 - mx) * 2.0).clamp(0.0, 1.0);
    w
}

/// Control points of a tone curve.
pub type Curve = Vec<(f32, f32)>;

/// Most control points one curve may have.
pub const MAX_CURVE_POINTS: usize = 16;
/// Entries in the lookup table a curve adjustment is baked into (for the CPU and the GPU).
pub const LUT_SIZE: usize = 256;

/// The straight line from corner to corner: a curve that changes nothing.
pub fn identity_curve() -> Curve {
    vec![(0.0, 0.0), (1.0, 1.0)]
}

/// Brings control points into a usable state: finite, inside the unit square, sorted by input
/// with no two (almost) at the same input, at most `MAX_CURVE_POINTS`. An empty result becomes
/// the identity.
pub fn clean_curve(points: &[(f32, f32)]) -> Curve {
    let mut pts: Curve = points
        .iter()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .map(|(x, y)| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
        .collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|b, a| b.0 - a.0 < 1e-3);
    pts.truncate(MAX_CURVE_POINTS);
    if pts.is_empty() {
        return identity_curve();
    }
    pts
}

/// The curve's output at `x`: a monotone cubic through the points (no overshoot between them),
/// flat before the first and after the last. `points` must be clean (see `clean_curve`).
pub fn eval_curve(points: &[(f32, f32)], x: f32) -> f32 {
    let n = points.len();
    if n == 0 {
        return x.clamp(0.0, 1.0);
    }
    if n == 1 || x <= points[0].0 {
        return points[0].1.clamp(0.0, 1.0);
    }
    if x >= points[n - 1].0 {
        return points[n - 1].1.clamp(0.0, 1.0);
    }
    // Secant slopes and Fritsch-Carlson tangents.
    let d: Vec<f32> = points
        .windows(2)
        .map(|w| (w[1].1 - w[0].1) / (w[1].0 - w[0].0).max(1e-6))
        .collect();
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for k in 1..n - 1 {
        m[k] = if d[k - 1] * d[k] <= 0.0 {
            0.0
        } else {
            (d[k - 1] + d[k]) / 2.0
        };
    }
    for k in 0..n - 1 {
        if d[k] == 0.0 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
        } else {
            let (a, b) = (m[k] / d[k], m[k + 1] / d[k]);
            let sq = a * a + b * b;
            if sq > 9.0 {
                let t = 3.0 / sq.sqrt();
                m[k] = t * a * d[k];
                m[k + 1] = t * b * d[k];
            }
        }
    }
    let k = points.windows(2).position(|w| x < w[1].0).unwrap_or(n - 2);
    let (p0, p1) = (points[k], points[k + 1]);
    let h = (p1.0 - p0.0).max(1e-6);
    let t = (x - p0.0) / h;
    let (t2, t3) = (t * t, t * t * t);
    let v = (2.0 * t3 - 3.0 * t2 + 1.0) * p0.1
        + (t3 - 2.0 * t2 + t) * h * m[k]
        + (-2.0 * t3 + 3.0 * t2) * p1.1
        + (t3 - t2) * h * m[k + 1];
    v.clamp(0.0, 1.0)
}

/// Reads a lookup-table channel (0..=2) at `v` in 0..=1, interpolating between entries. The
/// GPU shader does exactly this.
pub fn sample_lut(lut: &[[f32; 4]], channel: usize, v: f32) -> f32 {
    let pos = v.clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32;
    let i = (pos.floor() as usize).min(LUT_SIZE - 2);
    let f = pos - i as f32;
    lut[i][channel] + (lut[i + 1][channel] - lut[i][channel]) * f
}

/// Names used in files and menus, in menu order.
pub const KINDS: [&str; 18] = [
    "brightness_contrast",
    "exposure",
    "levels",
    "hue_saturation",
    "black_and_white",
    "invert",
    "threshold",
    "posterize",
    "curves",
    "color_balance",
    "vibrance",
    "gradient_map",
    "channel_mixer",
    "photo_filter",
    "selective_colour",
    "shadows_highlights",
    "lut3d",
    "lab_tone",
];

fn finite(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

impl Adjustment {
    /// The name used in saved files.
    pub fn kind(&self) -> &'static str {
        match self {
            Adjustment::BrightnessContrast { .. } => KINDS[0],
            Adjustment::Exposure { .. } => KINDS[1],
            Adjustment::Levels { .. } => KINDS[2],
            Adjustment::HueSaturation { .. } => KINDS[3],
            Adjustment::BlackAndWhite { .. } => KINDS[4],
            Adjustment::Invert => KINDS[5],
            Adjustment::Threshold { .. } => KINDS[6],
            Adjustment::Posterize { .. } => KINDS[7],
            Adjustment::Curves { .. } => KINDS[8],
            Adjustment::ColorBalance { .. } => KINDS[9],
            Adjustment::Vibrance { .. } => KINDS[10],
            Adjustment::GradientMap { .. } => KINDS[11],
            Adjustment::ChannelMixer { .. } => KINDS[12],
            Adjustment::PhotoFilter { .. } => KINDS[13],
            Adjustment::SelectiveColour { .. } => KINDS[14],
            Adjustment::ShadowsHighlights { .. } => KINDS[15],
            Adjustment::Lut3D { .. } => KINDS[16],
            Adjustment::LabTone { .. } => KINDS[17],
        }
    }

    /// Human name for menus and the layer list.
    pub fn label(&self) -> &'static str {
        Self::label_of(self.kind())
    }

    pub fn label_of(kind: &str) -> &'static str {
        match kind {
            "brightness_contrast" => "Brightness / Contrast",
            "exposure" => "Exposure",
            "levels" => "Levels",
            "hue_saturation" => "Hue / Saturation",
            "black_and_white" => "Black & White",
            "invert" => "Invert",
            "threshold" => "Threshold",
            "posterize" => "Posterize",
            "curves" => "Curves",
            "color_balance" => "Color Balance",
            "vibrance" => "Vibrance",
            "gradient_map" => "Gradient Map",
            "channel_mixer" => "Channel Mixer",
            "photo_filter" => "Photo Filter",
            "selective_colour" => "Selective Colour",
            "shadows_highlights" => "Shadows / Highlights",
            "lut3d" => "Look-up Table (.cube)",
            "lab_tone" => "Lab Tone",
            _ => "Adjustment",
        }
    }

    /// A neutral starting point for `kind` (changes little or nothing).
    pub fn default_for(kind: &str) -> Option<Self> {
        Some(match kind {
            "lut3d" => Adjustment::Lut3D {
                lut: Arc::new(Lut3d::identity(2)),
                intensity: 1.0,
            },
            "brightness_contrast" => Adjustment::BrightnessContrast {
                brightness: 0.0,
                contrast: 0.0,
            },
            "exposure" => Adjustment::Exposure {
                stops: 0.0,
                offset: 0.0,
                gamma: 1.0,
            },
            "levels" => Adjustment::Levels {
                in_black: 0.0,
                in_white: 1.0,
                gamma: 1.0,
                out_black: 0.0,
                out_white: 1.0,
            },
            "hue_saturation" => Adjustment::HueSaturation {
                hue: 0.0,
                saturation: 0.0,
                lightness: 0.0,
            },
            "black_and_white" => Adjustment::BlackAndWhite {
                red: 0.299,
                green: 0.587,
                blue: 0.114,
            },
            "invert" => Adjustment::Invert,
            "threshold" => Adjustment::Threshold { level: 0.5 },
            "posterize" => Adjustment::Posterize { levels: 4 },
            "vibrance" => Adjustment::Vibrance {
                vibrance: 0.0,
                saturation: 0.0,
            },
            "gradient_map" => Adjustment::GradientMap {
                stops: default_map(),
            },
            "channel_mixer" => Adjustment::ChannelMixer {
                matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                constant: [0.0; 3],
                monochrome: false,
            },
            "photo_filter" => Adjustment::PhotoFilter {
                color: [0.925, 0.541, 0.0],
                density: 0.0,
                preserve_luminosity: true,
            },
            "selective_colour" => Adjustment::SelectiveColour {
                ranges: [[0.0; 4]; 9],
                relative: true,
            },
            "lab_tone" => Adjustment::LabTone {
                l_gain: 0.0,
                a_shift: 0.0,
                b_shift: 0.0,
                chroma: 0.0,
            },
            "shadows_highlights" => Adjustment::ShadowsHighlights {
                shadows: 0.0,
                highlights: 0.0,
                width: 0.5,
            },
            "color_balance" => Adjustment::ColorBalance {
                shadows: [0.0; 3],
                midtones: [0.0; 3],
                highlights: [0.0; 3],
                preserve_luminosity: true,
            },
            "curves" => Adjustment::Curves {
                master: identity_curve(),
                red: identity_curve(),
                green: identity_curve(),
                blue: identity_curve(),
            },
            _ => return None,
        })
    }

    /// The numbers of this adjustment, for saving. `from_params` is the inverse.
    pub fn params(&self) -> Vec<f32> {
        if let Adjustment::Curves {
            master,
            red,
            green,
            blue,
        } = self
        {
            // For each curve: the point count, then input/output pairs.
            let mut out = Vec::new();
            for curve in [master, red, green, blue] {
                out.push(curve.len() as f32);
                out.extend(curve.iter().flat_map(|&(x, y)| [x, y]));
            }
            return out;
        }
        match *self {
            Adjustment::BrightnessContrast {
                brightness,
                contrast,
            } => vec![brightness, contrast],
            Adjustment::Exposure {
                stops,
                offset,
                gamma,
            } => vec![stops, offset, gamma],
            Adjustment::Levels {
                in_black,
                in_white,
                gamma,
                out_black,
                out_white,
            } => {
                vec![in_black, in_white, gamma, out_black, out_white]
            }
            Adjustment::HueSaturation {
                hue,
                saturation,
                lightness,
            } => vec![hue, saturation, lightness],
            Adjustment::BlackAndWhite { red, green, blue } => vec![red, green, blue],
            Adjustment::Invert => vec![],
            Adjustment::Threshold { level } => vec![level],
            Adjustment::Posterize { levels } => vec![levels as f32],
            Adjustment::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            } => {
                let mut v = Vec::with_capacity(10);
                v.extend(shadows);
                v.extend(midtones);
                v.extend(highlights);
                v.push(f32::from(u8::from(preserve_luminosity)));
                v
            }
            Adjustment::Vibrance {
                vibrance,
                saturation,
            } => vec![vibrance, saturation],
            Adjustment::GradientMap { ref stops } => {
                let mut v = vec![stops.len() as f32];
                v.extend(
                    stops
                        .iter()
                        .flat_map(|s| [s.pos, s.color[0], s.color[1], s.color[2]]),
                );
                v
            }
            Adjustment::ChannelMixer {
                matrix,
                constant,
                monochrome,
            } => {
                let mut v: Vec<f32> = matrix.iter().flatten().copied().collect();
                v.extend(constant);
                v.push(f32::from(u8::from(monochrome)));
                v
            }
            Adjustment::PhotoFilter {
                color,
                density,
                preserve_luminosity,
            } => vec![
                color[0],
                color[1],
                color[2],
                density,
                f32::from(u8::from(preserve_luminosity)),
            ],
            Adjustment::SelectiveColour { ranges, relative } => {
                let mut v: Vec<f32> = ranges.iter().flatten().copied().collect();
                v.push(f32::from(u8::from(relative)));
                v
            }
            Adjustment::ShadowsHighlights {
                shadows,
                highlights,
                width,
            } => vec![shadows, highlights, width],
            Adjustment::LabTone {
                l_gain,
                a_shift,
                b_shift,
                chroma,
            } => vec![l_gain, a_shift, b_shift, chroma],
            Adjustment::Lut3D { ref lut, intensity } => {
                let mut v = vec![lut.size as f32, intensity];
                v.extend(lut.domain_min);
                v.extend(lut.domain_max);
                v
            }
            Adjustment::Curves { .. } => Vec::new(), // handled above
        }
    }

    /// Rebuilds an adjustment from saved numbers. Values are brought into range, so a file with
    /// odd numbers can never produce something the renderer cannot handle. `None` for an unknown
    /// kind or the wrong number of values.
    pub fn from_params(kind: &str, p: &[f32]) -> Option<Self> {
        let n = |i: usize, lo: f32, hi: f32, d: f32| p.get(i).map_or(d, |v| finite(*v, lo, hi, d));
        let expect = |count: usize| (p.len() == count).then_some(());
        Some(match kind {
            "brightness_contrast" => {
                expect(2)?;
                Adjustment::BrightnessContrast {
                    brightness: n(0, -1.0, 1.0, 0.0),
                    contrast: n(1, -1.0, 1.0, 0.0),
                }
            }
            "exposure" => {
                expect(3)?;
                Adjustment::Exposure {
                    stops: n(0, -5.0, 5.0, 0.0),
                    offset: n(1, -0.5, 0.5, 0.0),
                    gamma: n(2, 0.1, 4.0, 1.0),
                }
            }
            "levels" => {
                expect(5)?;
                Adjustment::Levels {
                    in_black: n(0, 0.0, 1.0, 0.0),
                    in_white: n(1, 0.0, 1.0, 1.0),
                    gamma: n(2, 0.1, 10.0, 1.0),
                    out_black: n(3, 0.0, 1.0, 0.0),
                    out_white: n(4, 0.0, 1.0, 1.0),
                }
            }
            "hue_saturation" => {
                expect(3)?;
                Adjustment::HueSaturation {
                    hue: n(0, -180.0, 180.0, 0.0),
                    saturation: n(1, -1.0, 1.0, 0.0),
                    lightness: n(2, -1.0, 1.0, 0.0),
                }
            }
            "black_and_white" => {
                expect(3)?;
                Adjustment::BlackAndWhite {
                    red: n(0, 0.0, 2.0, 0.299),
                    green: n(1, 0.0, 2.0, 0.587),
                    blue: n(2, 0.0, 2.0, 0.114),
                }
            }
            "invert" => {
                expect(0)?;
                Adjustment::Invert
            }
            "threshold" => {
                expect(1)?;
                Adjustment::Threshold {
                    level: n(0, 0.0, 1.0, 0.5),
                }
            }
            "posterize" => {
                expect(1)?;
                Adjustment::Posterize {
                    levels: n(0, 2.0, 255.0, 4.0).round() as u32,
                }
            }
            "vibrance" => {
                expect(2)?;
                Adjustment::Vibrance {
                    vibrance: n(0, -1.0, 1.0, 0.0),
                    saturation: n(1, -1.0, 1.0, 0.0),
                }
            }
            "gradient_map" => {
                let count = *p.first()?;
                if !count.is_finite() || count < 2.0 || count > MAX_MAP_STOPS as f32 {
                    return None;
                }
                let count = count as usize;
                expect(1 + count * 4)?;
                let stops: Vec<MapStop> = (0..count)
                    .map(|k| MapStop {
                        pos: n(1 + k * 4, 0.0, 1.0, 0.0),
                        color: [0, 1, 2].map(|c| n(2 + k * 4 + c, 0.0, 1.0, 0.0)),
                    })
                    .collect();
                Adjustment::GradientMap {
                    stops: clean_stops(&stops),
                }
            }
            "channel_mixer" => {
                expect(13)?;
                Adjustment::ChannelMixer {
                    matrix: [0, 1, 2].map(|r| [0, 1, 2].map(|c| n(r * 3 + c, -2.0, 2.0, 0.0))),
                    constant: [0, 1, 2].map(|c| n(9 + c, -1.0, 1.0, 0.0)),
                    monochrome: p[12] >= 0.5,
                }
            }
            "photo_filter" => {
                expect(5)?;
                Adjustment::PhotoFilter {
                    color: [0, 1, 2].map(|c| n(c, 0.0, 1.0, 1.0)),
                    density: n(3, 0.0, 1.0, 0.0),
                    preserve_luminosity: p[4] >= 0.5,
                }
            }
            "selective_colour" => {
                expect(37)?;
                Adjustment::SelectiveColour {
                    ranges: std::array::from_fn(|r| {
                        std::array::from_fn(|c| n(r * 4 + c, -1.0, 1.0, 0.0))
                    }),
                    relative: p[36] >= 0.5,
                }
            }
            "lut3d" => {
                expect(8)?;
                let size = n(0, 2.0, crate::lut3d::MAX_LUT_SIZE as f32, 2.0).round() as usize;
                let mut lut = Lut3d::identity(size);
                let lo = [0, 1, 2].map(|k| n(2 + k, -1e3, 1e3, 0.0));
                let hi = [0, 1, 2].map(|k| n(5 + k, -1e3, 1e3, 1.0));
                if (0..3).all(|k| lo[k] < hi[k]) {
                    lut.domain_min = lo;
                    lut.domain_max = hi;
                }
                Adjustment::Lut3D {
                    lut: Arc::new(lut),
                    intensity: n(1, 0.0, 1.0, 1.0),
                }
            }
            "lab_tone" => {
                expect(4)?;
                Adjustment::LabTone {
                    l_gain: n(0, -1.0, 1.0, 0.0),
                    a_shift: n(1, -1.0, 1.0, 0.0),
                    b_shift: n(2, -1.0, 1.0, 0.0),
                    chroma: n(3, -1.0, 1.0, 0.0),
                }
            }
            "shadows_highlights" => {
                expect(3)?;
                Adjustment::ShadowsHighlights {
                    shadows: n(0, -1.0, 1.0, 0.0),
                    highlights: n(1, -1.0, 1.0, 0.0),
                    width: n(2, 0.05, 1.0, 0.5),
                }
            }
            "color_balance" => {
                expect(10)?;
                let t = |i: usize| [0, 1, 2].map(|k| n(i + k, -1.0, 1.0, 0.0));
                Adjustment::ColorBalance {
                    shadows: t(0),
                    midtones: t(3),
                    highlights: t(6),
                    preserve_luminosity: p[9] >= 0.5,
                }
            }
            "curves" => {
                let mut at = 0;
                let mut curves = Vec::new();
                for _ in 0..4 {
                    let count = *p.get(at)?;
                    if !count.is_finite() || count < 0.0 || count > MAX_CURVE_POINTS as f32 {
                        return None;
                    }
                    let count = count as usize;
                    let body = p.get(at + 1..at + 1 + count * 2)?;
                    let pts: Vec<(f32, f32)> = body.chunks(2).map(|c| (c[0], c[1])).collect();
                    curves.push(clean_curve(&pts));
                    at += 1 + count * 2;
                }
                if at != p.len() {
                    return None;
                }
                let mut it = curves.into_iter();
                Adjustment::Curves {
                    master: it.next()?,
                    red: it.next()?,
                    green: it.next()?,
                    blue: it.next()?,
                }
            }
            _ => return None,
        })
    }

    /// For curves: the baked lookup table, `LUT_SIZE` entries of (red, green, blue, unused),
    /// each the master curve followed by the channel's curve. `None` for other adjustments.
    pub fn lut(&self) -> Option<Vec<[f32; 4]>> {
        let Adjustment::Curves {
            master,
            red,
            green,
            blue,
        } = self
        else {
            return None;
        };
        Some(
            (0..LUT_SIZE)
                .map(|i| {
                    let m = eval_curve(master, i as f32 / (LUT_SIZE - 1) as f32);
                    [
                        eval_curve(red, m),
                        eval_curve(green, m),
                        eval_curve(blue, m),
                        0.0,
                    ]
                })
                .collect(),
        )
    }

    /// The corrected colour for one pixel. Input and output are linear RGB, 0..=1.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.apply_with(self.lut().as_deref(), rgb)
    }

    /// Like `apply`, with the lookup table (`lut()`) made once by the caller; per-pixel loops
    /// use this so a curve is not recomputed for every pixel.
    pub fn apply_with(&self, lut: Option<&[[f32; 4]]>, rgb: [f32; 3]) -> [f32; 3] {
        self.apply_range(lut, rgb, false)
    }

    /// Like `apply_with`; with `hdr` (a floating-point document) an exposure change may take
    /// values above white instead of clipping them there. The other corrections work on
    /// display values and still clip.
    pub fn apply_range(&self, lut: Option<&[[f32; 4]]>, rgb: [f32; 3], hdr: bool) -> [f32; 3] {
        if let (Adjustment::Curves { .. }, Some(lut)) = (self, lut) {
            let e = rgb.map(enc);
            return [0, 1, 2].map(|c| dec(sample_lut(lut, c, e[c])));
        }
        match *self {
            Adjustment::Exposure {
                stops,
                offset,
                gamma,
            } => rgb.map(|c| {
                let lin = c * 2f32.powf(stops) + offset;
                let lin = if hdr {
                    lin.max(0.0)
                } else {
                    lin.clamp(0.0, 1.0)
                };
                lin.powf(1.0 / gamma.max(0.01))
            }),
            _ => {
                let e = rgb.map(enc);
                self.apply_encoded(e).map(dec)
            }
        }
    }

    /// The correction itself, on sRGB-encoded values.
    fn apply_encoded(&self, e: [f32; 3]) -> [f32; 3] {
        match *self {
            Adjustment::BrightnessContrast {
                brightness,
                contrast,
            } => {
                let k = (((contrast + 1.0) * PI / 4.0).tan()).clamp(0.0, 1000.0);
                e.map(|v| ((v - 0.5) * k + 0.5 + brightness).clamp(0.0, 1.0))
            }
            Adjustment::Levels {
                in_black,
                in_white,
                gamma,
                out_black,
                out_white,
            } => {
                let span = (in_white - in_black).max(1e-4);
                e.map(|v| {
                    let t = ((v - in_black) / span)
                        .clamp(0.0, 1.0)
                        .powf(1.0 / gamma.max(0.01));
                    (out_black + t * (out_white - out_black)).clamp(0.0, 1.0)
                })
            }
            Adjustment::HueSaturation {
                hue,
                saturation,
                lightness,
            } => {
                let (h, s, l) = rgb_to_hsl(e);
                let h = (h + hue / 360.0).rem_euclid(1.0);
                let s = (s * (1.0 + saturation)).clamp(0.0, 1.0);
                let l = if lightness >= 0.0 {
                    l + (1.0 - l) * lightness
                } else {
                    l * (1.0 + lightness)
                };
                hsl_to_rgb(h, s, l.clamp(0.0, 1.0))
            }
            Adjustment::BlackAndWhite { red, green, blue } => {
                let g = (e[0] * red + e[1] * green + e[2] * blue).clamp(0.0, 1.0);
                [g, g, g]
            }
            Adjustment::Invert => e.map(|v| 1.0 - v),
            Adjustment::Threshold { level } => {
                let l = 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2];
                let v = if l >= level { 1.0 } else { 0.0 };
                [v, v, v]
            }
            Adjustment::Posterize { levels } => {
                let n = (levels.max(2) - 1) as f32;
                e.map(|v| (((v * n + 0.5).floor()) / n).clamp(0.0, 1.0))
            }
            Adjustment::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            } => {
                let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                let l = lum(e);
                let ws = ((0.5 - l) / 0.5).clamp(0.0, 1.0);
                let wh = ((l - 0.5) / 0.5).clamp(0.0, 1.0);
                let wm = 1.0 - ws - wh;
                let mut out = [0, 1, 2].map(|c| {
                    let shift = ws * shadows[c] + wm * midtones[c] + wh * highlights[c];
                    (e[c] + shift * 0.5).clamp(0.0, 1.0)
                });
                if preserve_luminosity {
                    let d = l - lum(out);
                    out = out.map(|v| (v + d).clamp(0.0, 1.0));
                }
                out
            }
            Adjustment::Vibrance {
                vibrance,
                saturation,
            } => {
                let lum = 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2];
                let sat = e[0].max(e[1]).max(e[2]) - e[0].min(e[1]).min(e[2]);
                let factor = ((1.0 + vibrance * (1.0 - sat)) * (1.0 + saturation)).max(0.0);
                e.map(|v| (lum + (v - lum) * factor).clamp(0.0, 1.0))
            }
            Adjustment::GradientMap { ref stops } => map_color(stops, luma(e).clamp(0.0, 1.0)),
            Adjustment::ChannelMixer {
                matrix,
                constant,
                monochrome,
            } => {
                let row = |r: usize| {
                    (e[0] * matrix[r][0] + e[1] * matrix[r][1] + e[2] * matrix[r][2] + constant[r])
                        .clamp(0.0, 1.0)
                };
                if monochrome {
                    [row(0); 3]
                } else {
                    [row(0), row(1), row(2)]
                }
            }
            Adjustment::PhotoFilter {
                color,
                density,
                preserve_luminosity,
            } => {
                let mut out = [0, 1, 2].map(|c| e[c] + (e[c] * color[c] - e[c]) * density);
                if preserve_luminosity {
                    let d = luma(e) - luma(out);
                    out = out.map(|v| v + d);
                }
                out.map(|v| v.clamp(0.0, 1.0))
            }
            Adjustment::SelectiveColour { ranges, relative } => {
                let w = range_weights(e);
                let dk: f32 = (0..9).map(|i| w[i] * ranges[i][3]).sum();
                [0, 1, 2].map(|c| {
                    let d: f32 = (0..9).map(|i| w[i] * ranges[i][c]).sum();
                    let ink = 1.0 - e[c];
                    let ink = (ink + d * if relative { ink } else { 1.0 }).clamp(0.0, 1.0);
                    let v = 1.0 - ink;
                    (v - dk * if relative { v } else { 1.0 }).clamp(0.0, 1.0)
                })
            }
            Adjustment::ShadowsHighlights {
                shadows,
                highlights,
                width,
            } => {
                let l = sh_tone(e);
                let wd = width.max(0.05);
                let ts = (1.0 - l / wd).clamp(0.0, 1.0);
                let ws = ts * ts * (3.0 - 2.0 * ts);
                let th = ((l - (1.0 - wd)) / wd).clamp(0.0, 1.0);
                let wh = th * th * (3.0 - 2.0 * th);
                e.map(|v| tone_shift(tone_shift(v, shadows, ws), highlights, wh).clamp(0.0, 1.0))
            }
            Adjustment::LabTone {
                l_gain,
                a_shift,
                b_shift,
                chroma,
            } => lab_tone(e, l_gain, a_shift, b_shift, chroma),
            Adjustment::Lut3D { ref lut, intensity } => {
                let looked = lut.sample(e);
                [0, 1, 2].map(|c| (e[c] + (looked[c] - e[c]) * intensity).clamp(0.0, 1.0))
            }
            Adjustment::Exposure { .. } | Adjustment::Curves { .. } => e, // handled by `apply_with`
        }
    }
}

pub fn rgb_to_hsl(c: [f32; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0], c[1], c[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s.clamp(0.0, 1.0), l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(1.0) * 6.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= tol)
    }

    fn all_default() -> Vec<Adjustment> {
        KINDS
            .iter()
            .map(|k| Adjustment::default_for(k).expect("kind"))
            .collect()
    }

    #[test]
    fn neutral_settings_leave_colours_alone() {
        let samples = [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.2, 0.5, 0.8],
            [0.9, 0.1, 0.4],
        ];
        for adj in all_default() {
            // Invert, threshold, posterize and black & white change colours by design.
            if matches!(
                adj,
                Adjustment::Invert
                    | Adjustment::Threshold { .. }
                    | Adjustment::Posterize { .. }
                    | Adjustment::BlackAndWhite { .. }
                    | Adjustment::GradientMap { .. }
            ) {
                continue;
            }
            for s in samples {
                assert!(
                    close(adj.apply(s), s, 2e-3),
                    "{} changed {s:?} to {:?}",
                    adj.label(),
                    adj.apply(s)
                );
            }
        }
    }

    #[test]
    fn a_look_up_table_adjustment_uses_the_cube_and_the_intensity() {
        // A cube that turns every colour into its inverse (on the displayed values).
        let n = 4;
        let mut lut = Lut3d::identity(n);
        lut.data.iter_mut().for_each(|v| *v = 1.0 - *v);
        let full = Adjustment::Lut3D {
            lut: Arc::new(lut.clone()),
            intensity: 1.0,
        };
        let c = [dec(0.2), dec(0.5), dec(0.9)];
        assert!(close(full.apply(c).map(enc), [0.8, 0.5, 0.1], 3e-3));
        let half = Adjustment::Lut3D {
            lut: Arc::new(lut.clone()),
            intensity: 0.5,
        };
        assert!(close(half.apply(c).map(enc), [0.5, 0.5, 0.5], 3e-3));
        let none = Adjustment::Lut3D {
            lut: Arc::new(lut),
            intensity: 0.0,
        };
        assert!(close(none.apply(c), c, 2e-3));
        // Params: size, intensity, domain; from_params gives an identity cube of that size.
        let p = full.params();
        assert_eq!(p.len(), 8);
        let Some(Adjustment::Lut3D { lut, intensity }) = Adjustment::from_params("lut3d", &p)
        else {
            panic!("lut3d did not parse");
        };
        assert_eq!((lut.size, intensity), (n, 1.0));
        assert!(lut.is_identity());
        assert!(Adjustment::from_params("lut3d", &[1.0]).is_none());
    }

    #[test]
    fn brightness_contrast_behave_as_expected() {
        let mid = [dec(0.5); 3];
        let brighter = Adjustment::BrightnessContrast {
            brightness: 0.2,
            contrast: 0.0,
        }
        .apply(mid);
        assert!(close(brighter.map(enc), [0.7; 3], 2e-3));
        // More contrast pushes darks darker and lights lighter, and leaves mid-grey alone.
        let c = Adjustment::BrightnessContrast {
            brightness: 0.0,
            contrast: 0.5,
        };
        assert!(c.apply([dec(0.3); 3])[0] < dec(0.3));
        assert!(c.apply([dec(0.7); 3])[0] > dec(0.7));
        assert!(close(c.apply(mid), mid, 2e-3));
        // Full negative contrast flattens everything to mid-grey.
        let flat = Adjustment::BrightnessContrast {
            brightness: 0.0,
            contrast: -1.0,
        }
        .apply([dec(0.9); 3]);
        assert!(close(flat.map(enc), [0.5; 3], 2e-3));
    }

    #[test]
    fn exposure_works_in_linear_light() {
        let one_stop = Adjustment::Exposure {
            stops: 1.0,
            offset: 0.0,
            gamma: 1.0,
        };
        assert!(
            close(one_stop.apply([0.1, 0.2, 0.3]), [0.2, 0.4, 0.6], 1e-5),
            "a stop doubles linear light"
        );
        assert!(
            close(one_stop.apply([0.8, 0.8, 0.8]), [1.0; 3], 1e-5),
            "clipped at white"
        );
        let down = Adjustment::Exposure {
            stops: -1.0,
            offset: 0.0,
            gamma: 1.0,
        };
        assert!(close(down.apply([0.5; 3]), [0.25; 3], 1e-5));
    }

    #[test]
    fn levels_remap_the_range_and_gamma_moves_the_midtones() {
        let l = Adjustment::Levels {
            in_black: 0.2,
            in_white: 0.8,
            gamma: 1.0,
            out_black: 0.0,
            out_white: 1.0,
        };
        assert!(
            close(l.apply([dec(0.2); 3]).map(enc), [0.0; 3], 2e-3),
            "input black becomes black"
        );
        assert!(close(l.apply([dec(0.8); 3]).map(enc), [1.0; 3], 2e-3));
        assert!(close(l.apply([dec(0.5); 3]).map(enc), [0.5; 3], 2e-3));
        let bright = Adjustment::Levels {
            in_black: 0.0,
            in_white: 1.0,
            gamma: 2.0,
            out_black: 0.0,
            out_white: 1.0,
        };
        assert!(
            bright.apply([dec(0.5); 3]).map(enc)[0] > 0.6,
            "gamma above 1 brightens the midtones"
        );
        let inverted_range = Adjustment::Levels {
            in_black: 0.0,
            in_white: 1.0,
            gamma: 1.0,
            out_black: 1.0,
            out_white: 0.0,
        };
        assert!(close(
            inverted_range.apply([dec(0.25); 3]).map(enc),
            [0.75; 3],
            2e-3
        ));
    }

    #[test]
    fn hue_saturation_lightness() {
        // Rotating pure red by 120 degrees gives pure green; by 240 gives blue.
        let red = [1.0, 0.0, 0.0];
        let green = Adjustment::HueSaturation {
            hue: 120.0,
            saturation: 0.0,
            lightness: 0.0,
        }
        .apply(red);
        assert!(close(green, [0.0, 1.0, 0.0], 2e-3), "{green:?}");
        let blue = Adjustment::HueSaturation {
            hue: -120.0,
            saturation: 0.0,
            lightness: 0.0,
        }
        .apply(red);
        assert!(close(blue, [0.0, 0.0, 1.0], 2e-3), "{blue:?}");
        // Minus 100 % saturation gives grey; greys are not given colour by adding saturation.
        let grey = Adjustment::HueSaturation {
            hue: 0.0,
            saturation: -1.0,
            lightness: 0.0,
        }
        .apply([0.8, 0.3, 0.2]);
        assert!(grey[0].abs_diff_eq(grey[1]) && grey[1].abs_diff_eq(grey[2]));
        let still = Adjustment::HueSaturation {
            hue: 40.0,
            saturation: 1.0,
            lightness: 0.0,
        }
        .apply([dec(0.5); 3]);
        assert!(close(still, [dec(0.5); 3], 2e-3));
        // Lightness +100 % is white, -100 % is black.
        assert!(close(
            Adjustment::HueSaturation {
                hue: 0.0,
                saturation: 0.0,
                lightness: 1.0
            }
            .apply([0.3; 3]),
            [1.0; 3],
            1e-3
        ));
        assert!(close(
            Adjustment::HueSaturation {
                hue: 0.0,
                saturation: 0.0,
                lightness: -1.0
            }
            .apply([0.3; 3]),
            [0.0; 3],
            1e-3
        ));
    }

    trait ApproxEq {
        fn abs_diff_eq(self, other: Self) -> bool;
    }
    impl ApproxEq for f32 {
        fn abs_diff_eq(self, other: f32) -> bool {
            (self - other).abs() < 2e-3
        }
    }

    #[test]
    fn black_and_white_invert_threshold_posterize() {
        let bw = Adjustment::BlackAndWhite {
            red: 1.0,
            green: 0.0,
            blue: 0.0,
        }
        .apply([dec(0.6), dec(0.1), dec(0.9)]);
        assert!(
            close(bw.map(enc), [0.6; 3], 2e-3),
            "only the red channel counts"
        );

        let inv = Adjustment::Invert.apply([dec(0.2), dec(0.5), dec(1.0)]);
        assert!(close(inv.map(enc), [0.8, 0.5, 0.0], 2e-3));
        let twice = Adjustment::Invert.apply(inv);
        assert!(
            close(twice, [dec(0.2), dec(0.5), dec(1.0)], 2e-3),
            "invert is its own inverse"
        );

        let t = Adjustment::Threshold { level: 0.5 };
        assert_eq!(t.apply([dec(0.4); 3]), [0.0; 3]);
        assert_eq!(t.apply([dec(0.6); 3]), [1.0; 3]);

        let p = Adjustment::Posterize { levels: 2 };
        assert_eq!(
            p.apply([dec(0.4), dec(0.6), dec(0.5)]),
            [0.0, 1.0, 1.0],
            "two tones: 0 and 1 (0.5 rounds up)"
        );
        let p4 = Adjustment::Posterize { levels: 4 }
            .apply([dec(0.34); 3])
            .map(enc);
        assert!(close(p4, [1.0 / 3.0; 3], 2e-3), "{p4:?}");
    }

    #[test]
    fn params_round_trip_and_hostile_values_are_tamed() {
        for adj in all_default() {
            let back = Adjustment::from_params(adj.kind(), &adj.params()).expect("round trip");
            assert_eq!(back, adj);
        }
        assert!(Adjustment::from_params("nonsense", &[]).is_none());
        assert!(
            Adjustment::from_params("levels", &[0.1, 0.9]).is_none(),
            "wrong count"
        );
        // Out-of-range and non-finite numbers are brought into range, never passed on.
        let a = Adjustment::from_params("exposure", &[100.0, f32::NAN, -5.0]).expect("tamed");
        assert_eq!(
            a,
            Adjustment::Exposure {
                stops: 5.0,
                offset: 0.0,
                gamma: 0.1
            }
        );
        let p = Adjustment::from_params("posterize", &[1e9]).expect("tamed");
        assert_eq!(p, Adjustment::Posterize { levels: 255 });
        for adj in [a, p] {
            let out = adj.apply([0.3, 0.6, 0.9]);
            assert!(out.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn every_adjustment_keeps_values_in_range_over_a_grid() {
        let extremes = [
            Adjustment::BrightnessContrast {
                brightness: 1.0,
                contrast: 1.0,
            },
            Adjustment::BrightnessContrast {
                brightness: -1.0,
                contrast: -1.0,
            },
            Adjustment::Exposure {
                stops: 5.0,
                offset: 0.5,
                gamma: 0.1,
            },
            Adjustment::Exposure {
                stops: -5.0,
                offset: -0.5,
                gamma: 4.0,
            },
            Adjustment::Levels {
                in_black: 0.9,
                in_white: 0.1,
                gamma: 10.0,
                out_black: 0.0,
                out_white: 1.0,
            },
            Adjustment::HueSaturation {
                hue: 180.0,
                saturation: 1.0,
                lightness: 1.0,
            },
        ];
        for adj in extremes.iter().chain(&all_default()) {
            for r in [0.0, 0.01, 0.5, 1.0] {
                for g in [0.0, 0.3, 1.0] {
                    for b in [0.0, 0.7, 1.0] {
                        let out = adj.apply([r, g, b]);
                        assert!(
                            out.iter()
                                .all(|v| v.is_finite() && (-1e-4..=1.0001).contains(v)),
                            "{adj:?} {out:?}"
                        );
                    }
                }
            }
        }
    }

    fn s_curve() -> Adjustment {
        Adjustment::Curves {
            master: vec![(0.0, 0.0), (0.25, 0.15), (0.75, 0.85), (1.0, 1.0)],
            red: vec![(0.0, 0.1), (1.0, 1.0)],
            green: identity_curve(),
            blue: vec![(0.0, 0.0), (0.5, 0.7), (1.0, 0.9)],
        }
    }

    #[test]
    fn curves_pass_through_their_points_and_never_overshoot() {
        let pts = [(0.0, 0.0), (0.2, 0.6), (0.5, 0.62), (0.8, 0.1), (1.0, 1.0)];
        for &(x, y) in &pts {
            assert!((eval_curve(&pts, x) - y).abs() < 1e-5, "at {x}");
        }
        // Monotone cubic: between neighbouring points the value stays between their outputs.
        for w in pts.windows(2) {
            let (lo, hi) = (w[0].1.min(w[1].1), w[0].1.max(w[1].1));
            for k in 0..=20 {
                let x = w[0].0 + (w[1].0 - w[0].0) * k as f32 / 20.0;
                let v = eval_curve(&pts, x);
                assert!(
                    v >= lo - 1e-5 && v <= hi + 1e-5,
                    "{v} outside {lo}..{hi} at {x}"
                );
            }
        }
        // Flat outside the first and last point.
        assert_eq!(eval_curve(&[(0.3, 0.4), (0.6, 0.9)], 0.0), 0.4);
        assert_eq!(eval_curve(&[(0.3, 0.4), (0.6, 0.9)], 1.0), 0.9);
    }

    #[test]
    fn curve_adjustment_applies_master_then_channel_curves() {
        let adj = s_curve();
        // Mid grey: the master curve is symmetric, so 0.5 stays; red lifted, blue pulled up.
        let mid = dec(0.5);
        let out = adj.apply([mid; 3]).map(enc);
        assert!((out[1] - 0.5).abs() < 2e-3, "green is identity: {}", out[1]);
        assert!(out[0] > 0.5 + 0.03, "red is lifted: {}", out[0]);
        assert!(out[2] > 0.5 + 0.1, "blue is lifted: {}", out[2]);
        // An identity curve changes nothing.
        let neutral = Adjustment::default_for("curves").expect("kind");
        let c = [0.1, 0.4, 0.9];
        assert!(close(neutral.apply(c), c, 2e-3));
        // A flat curve at 1 makes everything white.
        let white = Adjustment::Curves {
            master: vec![(0.0, 1.0), (1.0, 1.0)],
            red: identity_curve(),
            green: identity_curve(),
            blue: identity_curve(),
        };
        assert!(close(white.apply([0.2, 0.3, 0.4]), [1.0; 3], 1e-4));
    }

    #[test]
    fn curve_params_round_trip_and_hostile_ones_are_rejected_or_tamed() {
        let adj = s_curve();
        let back = Adjustment::from_params("curves", &adj.params()).expect("round trip");
        assert_eq!(back, adj);
        // Truncated, trailing junk, absurd counts, negative counts.
        let p = adj.params();
        assert!(Adjustment::from_params("curves", &p[..p.len() - 1]).is_none());
        let mut extra = p.clone();
        extra.push(0.0);
        assert!(Adjustment::from_params("curves", &extra).is_none());
        assert!(Adjustment::from_params("curves", &[1e9, 0.0, 0.0]).is_none());
        assert!(Adjustment::from_params("curves", &[-1.0]).is_none());
        assert!(Adjustment::from_params("curves", &[f32::NAN]).is_none());
        // Unsorted, out-of-range and non-finite points are cleaned up; empty becomes identity.
        let messy = [3.0, 1.0, 5.0, 0.5, 0.0, f32::INFINITY, 0.5, 0.0, 0.0, 0.0];
        let a = Adjustment::from_params("curves", &messy).expect("tamed");
        let Adjustment::Curves { master, red, .. } = &a else {
            panic!("not curves")
        };
        assert_eq!(master, &vec![(0.5, 0.0), (1.0, 1.0)]);
        assert_eq!(red, &identity_curve());
        assert!(a.apply([0.3, 0.6, 0.9]).iter().all(|v| v.is_finite()));
    }

    fn balance(s: [f32; 3], m: [f32; 3], h: [f32; 3], keep: bool) -> Adjustment {
        Adjustment::ColorBalance {
            shadows: s,
            midtones: m,
            highlights: h,
            preserve_luminosity: keep,
        }
    }

    #[test]
    fn color_balance_moves_each_tone_range_towards_the_chosen_colour() {
        let none = [0.0; 3];
        // Red in the shadows only: a dark pixel gets redder, a bright one is untouched.
        let adj = balance([0.8, 0.0, 0.0], none, none, false);
        let dark = adj.apply([dec(0.1); 3]).map(enc);
        let bright = adj.apply([dec(0.9); 3]).map(enc);
        assert!(
            dark[0] > 0.1 + 0.2 && (dark[1] - 0.1).abs() < 2e-3,
            "{dark:?}"
        );
        assert!(bright.iter().all(|v| (v - 0.9).abs() < 2e-3), "{bright:?}");
        // Blue in the highlights only.
        let adj = balance(none, none, [0.0, 0.0, 0.8], false);
        let bright = adj.apply([dec(0.9); 3]).map(enc);
        let dark = adj.apply([dec(0.1); 3]).map(enc);
        assert!(
            bright[2] > bright[0] && bright[2] > 0.95 - 1e-3,
            "{bright:?}"
        );
        assert!(dark.iter().all(|v| (v - 0.1).abs() < 2e-3), "{dark:?}");
        // Midtones act most on mid grey.
        let adj = balance(none, [0.0, 0.6, 0.0], none, false);
        let mid = adj.apply([dec(0.5); 3]).map(enc);
        assert!((mid[1] - 0.8).abs() < 2e-3, "{mid:?}");
    }

    #[test]
    fn color_balance_can_keep_the_brightness() {
        let adj = balance([0.0; 3], [0.7, -0.4, -0.7], [0.0; 3], true);
        let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for g in [0.3f32, 0.5, 0.6] {
            let input = [dec(g * 0.8), dec(g), dec(g * 1.1)];
            let before = lum(input.map(enc));
            let out = adj.apply(input).map(enc);
            assert!(
                (lum(out) - before).abs() < 0.01,
                "{g}: {before} -> {}",
                lum(out)
            );
        }
    }

    #[test]
    fn color_balance_params_round_trip_and_are_tamed() {
        let adj = balance([0.1, -0.2, 0.3], [0.4, 0.5, -0.6], [-0.7, 0.8, 0.9], false);
        assert_eq!(
            Adjustment::from_params("color_balance", &adj.params()),
            Some(adj)
        );
        assert!(Adjustment::from_params("color_balance", &[0.0; 9]).is_none());
        let wild = [9.0, f32::NAN, -9.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let Some(Adjustment::ColorBalance {
            shadows,
            preserve_luminosity,
            ..
        }) = Adjustment::from_params("color_balance", &wild)
        else {
            panic!("expected colour balance");
        };
        assert_eq!(shadows, [1.0, 0.0, -1.0]);
        assert!(preserve_luminosity);
    }

    #[test]
    fn vibrance_lifts_dull_colours_more_than_vivid_ones() {
        let adj = Adjustment::Vibrance {
            vibrance: 0.8,
            saturation: 0.0,
        };
        let spread = |c: [f32; 3]| {
            c.iter().cloned().fold(0.0f32, f32::max) - c.iter().cloned().fold(1.0f32, f32::min)
        };
        let dull = [dec(0.5), dec(0.45), dec(0.4)];
        let vivid = [dec(0.9), dec(0.2), dec(0.1)];
        let (d_in, d_out) = (spread(dull.map(enc)), spread(adj.apply(dull).map(enc)));
        let (v_in, v_out) = (spread(vivid.map(enc)), spread(adj.apply(vivid).map(enc)));
        assert!(
            d_out / d_in > 1.5,
            "dull colours gain a lot: {}",
            d_out / d_in
        );
        assert!(v_out / v_in < d_out / d_in, "vivid colours gain less");
        // Greys never get a tint, and saturation -1 makes everything grey.
        let g = adj.apply([dec(0.5); 3]).map(enc);
        assert!(g.iter().all(|v| (v - 0.5).abs() < 2e-3));
        let off = Adjustment::Vibrance {
            vibrance: 0.0,
            saturation: -1.0,
        };
        let o = off.apply(vivid).map(enc);
        assert!((o[0] - o[1]).abs() < 2e-3 && (o[1] - o[2]).abs() < 2e-3);
    }

    fn stop(pos: f32, color: [f32; 3]) -> MapStop {
        MapStop { pos, color }
    }

    #[test]
    fn gradient_map_follows_the_brightness() {
        let m = Adjustment::GradientMap {
            stops: vec![
                stop(0.0, [0.0, 0.0, 0.5]),
                stop(0.5, [1.0, 0.0, 0.0]),
                stop(1.0, [1.0, 1.0, 0.0]),
            ],
        };
        assert!(close(m.apply([0.0; 3]).map(enc), [0.0, 0.0, 0.5], 2e-3));
        assert!(close(m.apply([1.0; 3]).map(enc), [1.0, 1.0, 0.0], 2e-3));
        assert!(close(
            m.apply([dec(0.5); 3]).map(enc),
            [1.0, 0.0, 0.0],
            2e-3
        ));
        // A quarter of the way: halfway between the first two stops.
        assert!(close(
            m.apply([dec(0.25); 3]).map(enc),
            [0.5, 0.0, 0.25],
            2e-3
        ));
        // A black-to-white map of a grey is that grey; colour goes by luminance only.
        let bw = Adjustment::default_for("gradient_map").unwrap();
        assert!(close(bw.apply([dec(0.3); 3]).map(enc), [0.3; 3], 2e-3));
        let c = bw.apply([1.0, 0.0, 0.0]).map(enc);
        assert!(close(c, [0.2126; 3], 2e-3), "{c:?}");
    }

    #[test]
    fn gradient_map_params_reject_hostile_counts_and_sort_stops() {
        for bad in [
            vec![],
            vec![1.0, 0.0, 0.0, 0.0, 0.0],
            vec![9.0; 37],
            vec![f32::NAN; 9],
            vec![2.0, 0.0, 0.0, 0.0, 0.0],
            vec![-3.0; 9],
        ] {
            assert!(
                Adjustment::from_params("gradient_map", &bad).is_none(),
                "{bad:?}"
            );
        }
        let a = Adjustment::from_params(
            "gradient_map",
            &[2.0, 0.9, 1.0, 0.0, 0.0, 0.1, f32::NAN, 9.0, -1.0],
        )
        .expect("tamed");
        let Adjustment::GradientMap { stops } = a else {
            panic!()
        };
        assert_eq!(stops[0].pos, 0.1);
        assert_eq!(stops[0].color, [0.0, 1.0, 0.0]);
        assert_eq!(stops[1].pos, 0.9);
    }

    #[test]
    fn channel_mixer_swaps_channels_and_goes_monochrome() {
        let swap = Adjustment::ChannelMixer {
            matrix: [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
            constant: [0.0; 3],
            monochrome: false,
        };
        let out = swap.apply([dec(0.9), dec(0.5), dec(0.1)]).map(enc);
        assert!(close(out, [0.1, 0.5, 0.9], 2e-3), "{out:?}");
        let mono = Adjustment::ChannelMixer {
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            constant: [0.1, 0.0, 0.0],
            monochrome: true,
        };
        let out = mono.apply([dec(0.5), dec(0.2), dec(0.9)]).map(enc);
        assert!(close(out, [0.6; 3], 2e-3), "{out:?}");
        let lifted = Adjustment::ChannelMixer {
            matrix: [[0.0; 3]; 3],
            constant: [0.25, 0.5, 1.0],
            monochrome: false,
        };
        assert!(close(
            lifted.apply([0.3; 3]).map(enc),
            [0.25, 0.5, 1.0],
            2e-3
        ));
    }

    #[test]
    fn photo_filter_tints_and_can_keep_the_brightness() {
        let warm = |preserve| Adjustment::PhotoFilter {
            color: [1.0, 0.5, 0.0],
            density: 1.0,
            preserve_luminosity: preserve,
        };
        let c = [dec(0.6); 3];
        let plain = warm(false).apply(c).map(enc);
        assert!(close(plain, [0.6, 0.3, 0.0], 2e-3), "{plain:?}");
        let kept = warm(true).apply(c).map(enc);
        let lum = |v: [f32; 3]| 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
        assert!((lum(kept) - 0.6).abs() < 5e-3, "{kept:?}");
        assert!(kept[0] > kept[2], "still warm");
        let off = Adjustment::PhotoFilter {
            color: [1.0, 0.5, 0.0],
            density: 0.0,
            preserve_luminosity: false,
        };
        assert!(close(off.apply(c), c, 1e-4));
    }

    #[test]
    fn selective_colour_changes_only_its_range() {
        let mut ranges = [[0.0f32; 4]; 9];
        ranges[0] = [-1.0, 0.0, 0.0, 0.0]; // reds: remove all cyan
        let adj = Adjustment::SelectiveColour {
            ranges,
            relative: true,
        };
        // A red colour with some cyan ink loses it: red goes to full.
        let red = adj.apply([dec(0.8), dec(0.2), dec(0.2)]).map(enc);
        assert!(red[0] > 0.9 && (red[1] - 0.2).abs() < 2e-3, "{red:?}");
        // A pure blue has no weight in the red range.
        let blue = [dec(0.1), dec(0.2), dec(0.9)];
        assert!(close(adj.apply(blue), blue, 1e-3));
        // Greys have no hue weight either.
        assert!(close(adj.apply([dec(0.4); 3]), [dec(0.4); 3], 1e-3));
        // Blacks darken with black ink.
        let mut r = [[0.0f32; 4]; 9];
        r[8] = [0.0, 0.0, 0.0, 1.0];
        let k = Adjustment::SelectiveColour {
            ranges: r,
            relative: false,
        };
        let dark = k.apply([dec(0.2); 3]).map(enc);
        assert!(dark[0] < 0.05, "{dark:?}");
        // The weights of a hue sum to its chroma (two neighbouring triangles).
        let w = range_weights([0.9, 0.5, 0.1]);
        assert!((w[0] + w[1] - 0.8).abs() < 1e-3, "{w:?}");
    }

    #[test]
    fn shadows_highlights_lift_and_recover_the_ends_of_the_range() {
        let adj = Adjustment::ShadowsHighlights {
            shadows: 1.0,
            highlights: -1.0,
            width: 0.5,
        };
        let dark = adj.apply([dec(0.1); 3]).map(enc)[0];
        let mid = adj.apply([dec(0.5); 3]).map(enc)[0];
        let light = adj.apply([dec(0.9); 3]).map(enc)[0];
        assert!(dark > 0.1 + 0.2, "shadows lifted: {dark}");
        assert!((mid - 0.5).abs() < 2e-3, "midtones untouched: {mid}");
        assert!(light < 0.9 - 0.2, "highlights pulled down: {light}");
    }

    #[test]
    fn highlights_reach_saturated_bright_colours_at_the_default_width() {
        // A tester's neon pink #ff44eb: luma 0.47, so a luma-only tone left it untouched.
        let adj = Adjustment::ShadowsHighlights {
            shadows: 0.0,
            highlights: -1.0,
            width: 0.5,
        };
        let pink = [1.0, 0x44 as f32 / 255.0, 0xeb as f32 / 255.0];
        let out = adj.apply_encoded(pink);
        assert!(out[0] < 0.85, "the bright red channel comes down: {out:?}");
        assert!(out[2] < pink[2] - 0.1, "{out:?}");
        // Saturated but dark stays alone; greys sort by their luma as before.
        let navy = [0.0, 0.0, 0.3];
        let out = adj.apply_encoded(navy);
        assert!((out[2] - 0.3).abs() < 1e-4, "{out:?}");
        for g in [0.2f32, 0.5] {
            let out = adj.apply_encoded([g; 3]);
            assert!((out[0] - g).abs() < 1e-4, "grey {g}: {out:?}");
        }
        assert!((sh_tone([0.4; 3]) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn lab_tone_does_what_it_says_in_lab() {
        use crate::lab::{White, rgb_to_lab};
        let lab_of = |e: [f32; 3]| rgb_to_lab(e.map(f64::from), White::D65);
        let neutral = Adjustment::default_for("lab_tone").unwrap();
        for e in [[0.2, 0.5, 0.8], [0.9, 0.1, 0.4], [0.0, 0.0, 0.0], [1.0; 3]] {
            let out = neutral.apply_encoded(e);
            for c in 0..3 {
                assert!((out[c] - e[c]).abs() < 2e-3, "{e:?} -> {out:?}");
            }
        }
        let e = [0.4, 0.5, 0.6];
        let before = lab_of(e);
        let gain = Adjustment::LabTone {
            l_gain: 0.3,
            a_shift: 0.0,
            b_shift: 0.0,
            chroma: 0.0,
        };
        let after = lab_of(gain.apply_encoded(e));
        assert!(
            (after[0] - before[0] * 1.3).abs() < 0.3,
            "{before:?} {after:?}"
        );
        assert!((after[1] - before[1]).abs() < 0.5 && (after[2] - before[2]).abs() < 0.5);
        // No chroma at all gives a grey.
        let grey = Adjustment::LabTone {
            l_gain: 0.0,
            a_shift: 0.0,
            b_shift: 0.0,
            chroma: -1.0,
        }
        .apply_encoded([0.8, 0.3, 0.2]);
        assert!((grey[0] - grey[1]).abs() < 2e-3 && (grey[1] - grey[2]).abs() < 2e-3);
        // A positive b shift makes the colour more yellow.
        let yellow = Adjustment::LabTone {
            l_gain: 0.0,
            a_shift: 0.0,
            b_shift: 0.5,
            chroma: 0.0,
        };
        let moved = lab_of(yellow.apply_encoded([0.5, 0.5, 0.5]));
        assert!(
            (moved[2] - 32.0).abs() < 1.0 && moved[1].abs() < 1.0,
            "{moved:?}"
        );
    }

    #[test]
    fn new_adjustment_params_are_tamed() {
        let wild = Adjustment::from_params("channel_mixer", &[99.0; 13]).expect("tamed");
        assert_eq!(wild.params()[0], 2.0);
        assert_eq!(wild.params()[9], 1.0);
        assert!(Adjustment::from_params("channel_mixer", &[0.0; 12]).is_none());
        assert!(Adjustment::from_params("selective_colour", &[0.0; 36]).is_none());
        assert!(Adjustment::from_params("photo_filter", &[f32::NAN; 5]).is_some());
        let sh = Adjustment::from_params("shadows_highlights", &[5.0, -5.0, 0.0]).unwrap();
        assert_eq!(sh.params(), vec![1.0, -1.0, 0.05]);
    }
}
