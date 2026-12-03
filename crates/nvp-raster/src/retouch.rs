//! Retouch brushes: dodge, burn, sponge, smudge, blur, sharpen, red-eye and colour replace. Each dab changes the pixels
//! under the brush by an amount given by the brush's coverage, opacity and flow, the tool's
//! strength and the selection. Like the clone tool the work is done on the sRGB-encoded values
//! of 8-bit and 16-bit images; blur, sharpen and smudge use the true linear values of a
//! 32-bit float image; the tone tools (dodge, burn, sponge) work on a float image in an
//! encoding that continues above white, so highlights over 1.0 are kept, not clipped. Every dab reads the picture as it was before the dab.

use nvp_core::{Depth, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

use crate::brush::Brush;
use crate::clone::{quantise, read, write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetouchTool {
    /// Lightens, most in the chosen tonal range.
    Dodge,
    /// Darkens, most in the chosen tonal range.
    Burn,
    /// Makes colours stronger (`saturate`) or weaker, brightness is kept.
    Sponge,
    /// Drags colour along the stroke.
    Smudge,
    /// Softens detail.
    Blur,
    /// Raises local contrast.
    Sharpen,
    /// Takes the red out of pupils: where red clearly dominates, red is pulled towards the
    /// mean of green and blue, and the pupil can be darkened.
    RedEye,
    /// Shifts hue, saturation and lightness of the pixels near the colour under the start of
    /// the stroke.
    ColourReplace,
}

impl RetouchTool {
    pub const ALL: [RetouchTool; 8] = [
        RetouchTool::Dodge,
        RetouchTool::Burn,
        RetouchTool::Sponge,
        RetouchTool::Smudge,
        RetouchTool::Blur,
        RetouchTool::Sharpen,
        RetouchTool::RedEye,
        RetouchTool::ColourReplace,
    ];
}

/// Which brightnesses dodge and burn work on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Range {
    Shadows,
    #[default]
    Midtones,
    Highlights,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Shadows, Range::Midtones, Range::Highlights];

    pub fn label(self) -> &'static str {
        match self {
            Range::Shadows => "Shadows",
            Range::Midtones => "Midtones",
            Range::Highlights => "Highlights",
        }
    }

    /// How much of the effect a pixel of this (encoded) brightness gets, 0..=1.
    pub fn weight(self, lum: f32) -> f32 {
        let l = lum.clamp(0.0, 1.0);
        match self {
            Range::Shadows => (1.0 - l / 0.67).clamp(0.0, 1.0),
            Range::Highlights => ((l - 0.33) / 0.67).clamp(0.0, 1.0),
            Range::Midtones => (1.0 - (2.0 * l - 1.0).abs()).clamp(0.0, 1.0),
        }
    }
}

/// What a retouch stroke does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Retouch {
    pub tool: RetouchTool,
    /// Exposure / flow / pressure of the tool, 0..=1.
    pub strength: f32,
    /// Dodge and burn only.
    pub range: Range,
    /// Sponge only: add colour (true) or remove it.
    pub saturate: bool,
    /// Red-eye only: the least red (encoded 0..1) a pixel must have to count as red eye.
    pub red_min: f32,
    /// Red-eye only: how much the pupil is darkened as well, 0..=1.
    pub darken: f32,
    /// Colour replace only: how far a colour may be from the sampled one (0..=1 of the
    /// distance between black and white) and still be changed.
    pub tolerance: f32,
    /// Colour replace only: hue shift in degrees (-180..=180), saturation and lightness
    /// shifts (-1..=1).
    pub hue: f32,
    pub saturation: f32,
    pub lightness: f32,
}

impl Default for Retouch {
    fn default() -> Self {
        Self {
            tool: RetouchTool::Dodge,
            strength: 0.5,
            range: Range::Midtones,
            saturate: true,
            red_min: 0.25,
            darken: 0.3,
            tolerance: 0.25,
            hue: 60.0,
            saturation: 0.0,
            lightness: 0.0,
        }
    }
}

/// What a smudge stroke carries from dab to dab (premultiplied colour and alpha). Make a new
/// one for every stroke.
#[derive(Clone, Debug, Default)]
pub struct Carry {
    colour: Option<[f32; 4]>,
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Colour channels in the 0..1 encoded domain the tone tools work in.
fn to_tone(depth: Depth, c: [f32; 3]) -> [f32; 3] {
    match depth {
        Depth::F32 => c.map(nvp_color::linear_to_srgb),
        _ => c.map(|v| v.clamp(0.0, 1.0)),
    }
}

fn from_tone(depth: Depth, c: [f32; 3]) -> [f32; 3] {
    match depth {
        Depth::F32 => c.map(nvp_color::srgb_to_linear),
        _ => c,
    }
}

/// Linear light to the tone domain without clipping at white: up to 1 it is the sRGB
/// encoding, above 1 it continues in a straight line of slope 1, so a bright HDR value keeps
/// its place and `float_from_tone` brings it back exactly.
fn float_to_tone(v: f32) -> f32 {
    if v > 1.0 {
        v
    } else {
        nvp_color::linear_to_srgb(v.max(0.0))
    }
}

fn float_from_tone(e: f32) -> f32 {
    if e > 1.0 {
        e
    } else {
        nvp_color::srgb_to_linear(e.max(0.0))
    }
}

/// The result of dodge / burn / sponge for one pixel, `amount` = coverage times strength.
/// On a 32-bit float image values above white stay above white: burn and sponge scale them,
/// dodge leaves them alone (they cannot get lighter than they are by "filling towards 1").
pub fn tone_pixel(r: &Retouch, depth: Depth, rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let float = depth == Depth::F32;
    let c = if float {
        rgb.map(float_to_tone)
    } else {
        to_tone(depth, rgb)
    };
    let out = match r.tool {
        RetouchTool::Dodge => {
            let t = amount * r.range.weight(luma(c));
            c.map(|v| v + (1.0 - v).max(0.0) * t)
        }
        RetouchTool::Burn => {
            let t = amount * r.range.weight(luma(c));
            c.map(|v| v * (1.0 - t))
        }
        RetouchTool::Sponge => {
            let l = luma(c);
            let k = if r.saturate {
                1.0 + amount
            } else {
                1.0 - amount
            };
            if float {
                c.map(|v| (l + (v - l) * k).max(0.0))
            } else {
                c.map(|v| (l + (v - l) * k).clamp(0.0, 1.0))
            }
        }
        _ => c,
    };
    if float {
        out.map(float_from_tone)
    } else {
        from_tone(depth, out)
    }
}

/// Whether a pixel (encoded 0..1) looks like red eye: red clearly above green and blue.
pub fn is_red_eye(rgb: [f32; 3], red_min: f32) -> bool {
    rgb[0] > 1.4 * rgb[1].max(rgb[2]) && rgb[0] > red_min
}

/// Red-eye correction of one pixel (encoded values): where `is_red_eye`, red moves by `amount`
/// (0..=1) towards the mean of green and blue, which is itself lowered by `darken`; green and
/// blue are darkened a little as well so a dark pupil does not turn grey-blue. Other pixels are
/// returned unchanged.
pub fn red_eye_pixel(rgb: [f32; 3], red_min: f32, darken: f32, amount: f32) -> [f32; 3] {
    if !is_red_eye(rgb, red_min) {
        return rgb;
    }
    let amount = amount.clamp(0.0, 1.0);
    let darken = darken.clamp(0.0, 1.0);
    let target = (rgb[1] + rgb[2]) / 2.0 * (1.0 - darken);
    let k = 1.0 - darken * amount * 0.5;
    [rgb[0] + (target - rgb[0]) * amount, rgb[1] * k, rgb[2] * k]
}

/// Encoded RGB (0..1) to hue in degrees (0..360), saturation and lightness (HSL).
pub fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if d <= 1e-9 {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-9);
    let h = if mx == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    [h * 60.0, s.clamp(0.0, 1.0), l]
}

/// The inverse of `rgb_to_hsl`.
pub fn hsl_to_rgb(hsl: [f32; 3]) -> [f32; 3] {
    let h = hsl[0].rem_euclid(360.0) / 60.0;
    let (s, l) = (hsl[1].clamp(0.0, 1.0), hsl[2].clamp(0.0, 1.0));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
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

/// How strongly a colour counts as the sampled one: 1 at the colour itself, falling smoothly
/// to 0 at `tolerance` (a fraction of the black-to-white distance), measured on encoded RGB.
pub fn colour_match(rgb: [f32; 3], target: [f32; 3], tolerance: f32) -> f32 {
    let d = ((rgb[0] - target[0]).powi(2)
        + (rgb[1] - target[1]).powi(2)
        + (rgb[2] - target[2]).powi(2))
    .sqrt()
        / 3.0f32.sqrt();
    if tolerance <= 0.0 {
        return if d <= 0.0 { 1.0 } else { 0.0 };
    }
    let t = (1.0 - d / tolerance).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Colour replace for one pixel (encoded values): the hue, saturation and lightness shifts of
/// `r` are applied in proportion to `colour_match` and `amount`.
pub fn replace_colour_pixel(r: &Retouch, rgb: [f32; 3], target: [f32; 3], amount: f32) -> [f32; 3] {
    let w = colour_match(rgb, target, r.tolerance) * amount.clamp(0.0, 1.0);
    if w <= 0.0 {
        return rgb;
    }
    let [h, s, l] = rgb_to_hsl(rgb);
    let shifted = hsl_to_rgb([
        h + r.hue,
        (s + r.saturation).clamp(0.0, 1.0),
        (l + r.lightness).clamp(0.0, 1.0),
    ]);
    std::array::from_fn(|i| rgb[i] + (shifted[i] - rgb[i]) * w)
}

/// Premultiplied pixel.
fn premul(p: [f32; 4]) -> [f32; 4] {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

fn unpremul(p: [f32; 4]) -> [f32; 4] {
    if p[3] <= 0.0 {
        [0.0; 4]
    } else {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
    }
}

/// The 3 x 3 weighted mean (1 2 1 kernel) around a pixel, premultiplied; edges repeat.
fn neighbourhood(img: &TiledImage, x: i64, y: i64) -> [f32; 4] {
    let (w, h) = (i64::from(img.width()), i64::from(img.height()));
    let mut sum = [0.0f32; 4];
    let mut total = 0.0;
    for dy in -1..=1i64 {
        for dx in -1..=1i64 {
            let weight = ((2 - dx.abs()) * (2 - dy.abs())) as f32;
            let p = premul(read(
                img,
                (x + dx).clamp(0, w - 1) as u32,
                (y + dy).clamp(0, h - 1) as u32,
            ));
            for c in 0..4 {
                sum[c] += p[c] * weight;
            }
            total += weight;
        }
    }
    sum.map(|v| v / total)
}

/// Stamps one retouch dab centred on (`cx`, `cy`). `carry` is only used by the smudge tool.
#[allow(clippy::too_many_arguments)]
pub fn retouch_dab(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    selection: Option<&TiledMask>,
    settings: &Retouch,
    carry: &mut Carry,
    cx: f32,
    cy: f32,
) {
    let strength = settings.strength.clamp(0.0, 1.0);
    let r = brush.radius.max(0.5);
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    let x0 = ((cx - r - 1.0).floor() as i64).max(0);
    let y0 = ((cy - r - 1.0).floor() as i64).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i64).min(w);
    let y1 = ((cy + r + 1.0).ceil() as i64).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let depth = image.depth();
    let smudge = settings.tool == RetouchTool::Smudge;
    // Colour replace: the colour under the middle of the first dab is the one to change.
    if settings.tool == RetouchTool::ColourReplace && carry.colour.is_none() {
        let sx = cx.floor().clamp(0.0, (w - 1) as f32);
        let sy = cy.floor().clamp(0.0, (h - 1) as f32);
        let p = read(image, sx as u32, sy as u32);
        if p[3] > 0.0 {
            let t = to_tone(depth, [p[0], p[1], p[2]]);
            carry.colour = Some([t[0], t[1], t[2], p[3]]);
        }
    }
    let mut writes: Vec<(u32, u32, [f32; 4])> = Vec::new();
    // Smudge: what the dab picked up (coverage-weighted premultiplied sum and weight).
    let mut picked = ([0.0f32; 4], 0.0f32);
    for y in y0..y1 {
        for x in x0..x1 {
            let coverage = brush.coverage_at(None, x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            if coverage <= 0.0 {
                continue;
            }
            let mut cover = coverage * brush.opacity * brush.flow;
            if let Some(m) = selection {
                cover *= f32::from(m.get(x as u32, y as u32)) / 255.0;
            }
            let here = read(image, x as u32, y as u32);
            if smudge {
                let pm = premul(here);
                for (sum, v) in picked.0.iter_mut().zip(pm) {
                    *sum += v * coverage;
                }
                picked.1 += coverage;
            }
            let amount = cover * strength;
            if amount <= 0.0 {
                continue;
            }
            let out = match settings.tool {
                RetouchTool::Dodge | RetouchTool::Burn | RetouchTool::Sponge => {
                    if here[3] <= 0.0 {
                        continue;
                    }
                    let rgb = tone_pixel(settings, depth, [here[0], here[1], here[2]], amount);
                    [rgb[0], rgb[1], rgb[2], here[3]]
                }
                RetouchTool::RedEye => {
                    if here[3] <= 0.0 {
                        continue;
                    }
                    let t = to_tone(depth, [here[0], here[1], here[2]]);
                    let o = red_eye_pixel(t, settings.red_min, settings.darken, amount);
                    let rgb = from_tone(depth, o);
                    [rgb[0], rgb[1], rgb[2], here[3]]
                }
                RetouchTool::ColourReplace => {
                    let Some(target) = carry.colour else { continue };
                    if here[3] <= 0.0 {
                        continue;
                    }
                    let t = to_tone(depth, [here[0], here[1], here[2]]);
                    let o = replace_colour_pixel(
                        settings,
                        t,
                        [target[0], target[1], target[2]],
                        amount,
                    );
                    let rgb = from_tone(depth, o);
                    [rgb[0], rgb[1], rgb[2], here[3]]
                }
                RetouchTool::Smudge => {
                    let Some(c) = carry.colour else { continue };
                    let pm = premul(here);
                    unpremul(std::array::from_fn(|i| {
                        pm[i] * (1.0 - amount) + c[i] * amount
                    }))
                }
                RetouchTool::Blur => {
                    let n = neighbourhood(image, x, y);
                    let pm = premul(here);
                    unpremul(std::array::from_fn(|i| {
                        pm[i] * (1.0 - amount) + n[i] * amount
                    }))
                }
                RetouchTool::Sharpen => {
                    if here[3] <= 0.0 {
                        continue;
                    }
                    let n = unpremul(neighbourhood(image, x, y));
                    let n = if n[3] > 0.0 { n } else { here };
                    let k = amount * 2.0;
                    let mut o = here;
                    for c in 0..3 {
                        let v = here[c] + (here[c] - n[c]) * k;
                        o[c] = if depth == Depth::F32 {
                            v.max(0.0)
                        } else {
                            v.clamp(0.0, 1.0)
                        };
                    }
                    o
                }
            };
            if quantise(depth, out) != quantise(depth, here) {
                writes.push((x as u32, y as u32, out));
            }
        }
    }
    if smudge && picked.1 > 0.0 {
        let mean = picked.0.map(|v| v / picked.1);
        carry.colour = Some(match carry.colour {
            // The carried colour fades into what the dab met: a stronger tool carries further.
            Some(c) => {
                let keep = strength * 0.9;
                std::array::from_fn(|i| c[i] * keep + mean[i] * (1.0 - keep))
            }
            None => mean,
        });
    }
    for (x, y, px) in writes {
        rec.touch(image, (x / TILE_SIZE, y / TILE_SIZE));
        write(image, x, y, px);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerId;

    fn hard(radius: f32) -> Brush {
        Brush {
            radius,
            hardness: 1.0,
            opacity: 1.0,
            ..Brush::default()
        }
    }

    fn flat(grey: u8) -> TiledImage {
        let mut img = TiledImage::new(60, 40);
        img.fill_rect(0, 0, 60, 40, [grey, grey, grey, 255]);
        img
    }

    fn dab(img: &mut TiledImage, s: &Retouch, sel: Option<&TiledMask>, at: (f32, f32)) {
        let mut rec = StrokeRecorder::new(LayerId(1));
        let mut carry = Carry::default();
        retouch_dab(img, &mut rec, &hard(8.0), sel, s, &mut carry, at.0, at.1);
    }

    fn with(tool: RetouchTool, range: Range) -> Retouch {
        Retouch {
            tool,
            strength: 0.6,
            range,
            saturate: true,
            ..Retouch::default()
        }
    }

    #[test]
    fn dodge_brightens_and_burn_darkens_the_chosen_range() {
        for (grey, range) in [
            (30u8, Range::Shadows),
            (128, Range::Midtones),
            (225, Range::Highlights),
        ] {
            let mut d = flat(grey);
            dab(&mut d, &with(RetouchTool::Dodge, range), None, (30.0, 20.0));
            assert!(d.pixel(30, 20)[0] > grey, "dodge {range:?}");
            let mut b = flat(grey);
            dab(&mut b, &with(RetouchTool::Burn, range), None, (30.0, 20.0));
            assert!(b.pixel(30, 20)[0] < grey, "burn {range:?}");
            assert_eq!(b.pixel(5, 5)[0], grey, "outside the dab");
        }
        // The range matters: dodging the highlights does not move a dark pixel.
        let mut dark = flat(30);
        let s = with(RetouchTool::Dodge, Range::Highlights);
        dab(&mut dark, &s, None, (30.0, 20.0));
        assert_eq!(dark.pixel(30, 20)[0], 30);
        let mut mid = flat(220);
        let s = with(RetouchTool::Burn, Range::Shadows);
        dab(&mut mid, &s, None, (30.0, 20.0));
        assert_eq!(mid.pixel(30, 20)[0], 220);
    }

    #[test]
    fn sponge_changes_saturation_but_keeps_brightness() {
        let mut img = TiledImage::new(60, 40);
        img.fill_rect(0, 0, 60, 40, [180, 120, 90, 255]);
        let sat = |p: [u8; 4]| i32::from(p[0]) - i32::from(p[2]);
        let lum = |p: [u8; 4]| {
            0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
        };
        let before = img.pixel(30, 20);
        let mut more = img.clone();
        let s = with(RetouchTool::Sponge, Range::Midtones);
        dab(&mut more, &s, None, (30.0, 20.0));
        assert!(sat(more.pixel(30, 20)) > sat(before));
        assert!((lum(more.pixel(30, 20)) - lum(before)).abs() < 2.0);
        let mut less = img.clone();
        let mut s = with(RetouchTool::Sponge, Range::Midtones);
        s.saturate = false;
        dab(&mut less, &s, None, (30.0, 20.0));
        assert!(sat(less.pixel(30, 20)) < sat(before));
        assert!((lum(less.pixel(30, 20)) - lum(before)).abs() < 2.0);
    }

    #[test]
    fn red_eye_pulls_red_towards_the_other_channels() {
        let px = [0.8, 0.2, 0.2];
        let out = red_eye_pixel(px, 0.25, 0.3, 1.0);
        assert!(out[0] < 0.3, "red reduced: {out:?}");
        assert!(out[1] <= px[1] && out[2] <= px[2], "darkened");
        // Not red eye: skin tone, grey, dark red below the minimum.
        for keep in [[0.8, 0.6, 0.5], [0.5, 0.5, 0.5], [0.2, 0.05, 0.05]] {
            assert_eq!(red_eye_pixel(keep, 0.25, 0.3, 1.0), keep, "{keep:?}");
        }
        assert_eq!(red_eye_pixel(px, 0.25, 0.3, 0.0), px);
        let half = red_eye_pixel(px, 0.25, 0.0, 0.5);
        assert!(half[0] < px[0] && half[0] > 0.2);
        // Only the red pixels of a dab change.
        let mut img = flat(130);
        img.fill_rect(25, 15, 10, 10, [200, 40, 40, 255]);
        let s = Retouch {
            tool: RetouchTool::RedEye,
            strength: 1.0,
            ..Retouch::default()
        };
        dab(&mut img, &s, None, (30.0, 20.0));
        assert!(img.pixel(30, 20)[0] < 120, "pupil lost its red");
        assert_eq!(img.pixel(15, 20), [130, 130, 130, 255], "grey untouched");
    }

    #[test]
    fn hsl_round_trips_and_colour_match_falls_off() {
        for c in [
            [0.2, 0.5, 0.9],
            [0.9, 0.1, 0.1],
            [0.3, 0.3, 0.3],
            [1.0, 1.0, 0.0],
        ] {
            let back = hsl_to_rgb(rgb_to_hsl(c));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-5, "{c:?} {back:?}");
            }
        }
        assert!((rgb_to_hsl([1.0, 0.0, 0.0])[0]).abs() < 1e-4);
        assert!((rgb_to_hsl([0.0, 1.0, 0.0])[0] - 120.0).abs() < 1e-3);
        assert!((rgb_to_hsl([0.0, 0.0, 1.0])[0] - 240.0).abs() < 1e-3);
        let t = [0.5, 0.5, 0.5];
        assert_eq!(colour_match(t, t, 0.2), 1.0);
        assert_eq!(colour_match([0.9, 0.9, 0.9], t, 0.2), 0.0);
        let near = colour_match([0.55, 0.5, 0.5], t, 0.2);
        assert!(near > 0.0 && near < 1.0);
    }

    #[test]
    fn colour_replace_shifts_only_colours_near_the_sample() {
        let mut img = TiledImage::new(60, 40);
        img.fill_rect(0, 0, 60, 40, [40, 40, 40, 255]);
        img.fill_rect(20, 10, 20, 20, [220, 40, 40, 255]); // a red square
        img.fill_rect(34, 24, 4, 4, [40, 40, 220, 255]); // a blue patch inside it
        let s = Retouch {
            tool: RetouchTool::ColourReplace,
            strength: 1.0,
            tolerance: 0.25,
            hue: 120.0,
            ..Retouch::default()
        };
        let mut rec = StrokeRecorder::new(LayerId(1));
        let mut carry = Carry::default();
        // Started on the red square: red turns green; the grey and the blue patch stay.
        retouch_dab(
            &mut img,
            &mut rec,
            &hard(14.0),
            None,
            &s,
            &mut carry,
            28.0,
            18.0,
        );
        let p = img.pixel(28, 18);
        assert!(p[1] > p[0] && p[1] > 150, "red became green: {p:?}");
        assert_eq!(img.pixel(5, 5), [40, 40, 40, 255]);
        assert_eq!(img.pixel(35, 25), [40, 40, 220, 255], "other colours stay");
        // A stroke starting on nothing changes nothing.
        let mut empty = TiledImage::new(20, 20);
        let mut rec = StrokeRecorder::new(LayerId(1));
        retouch_dab(
            &mut empty,
            &mut rec,
            &hard(6.0),
            None,
            &s,
            &mut Carry::default(),
            10.0,
            10.0,
        );
        assert!(rec.finish(&empty).is_none());
    }

    fn checker() -> TiledImage {
        let mut img = TiledImage::new(60, 40);
        for y in 0..40 {
            for x in 0..60 {
                let v = if (x + y) % 2 == 0 { 100 } else { 160 };
                img.set_pixel(x, y, [v, v, v, 255]);
            }
        }
        img
    }

    fn contrast(img: &TiledImage) -> i32 {
        (i32::from(img.pixel(30, 20)[0]) - i32::from(img.pixel(31, 20)[0])).abs()
    }

    #[test]
    fn blur_lowers_and_sharpen_raises_local_contrast() {
        let base = contrast(&checker());
        let mut b = checker();
        dab(
            &mut b,
            &with(RetouchTool::Blur, Range::Midtones),
            None,
            (30.0, 20.0),
        );
        assert!(contrast(&b) < base);
        let mut s = checker();
        dab(
            &mut s,
            &with(RetouchTool::Sharpen, Range::Midtones),
            None,
            (30.0, 20.0),
        );
        assert!(contrast(&s) > base);
        let mut far = checker();
        dab(
            &mut far,
            &with(RetouchTool::Blur, Range::Midtones),
            None,
            (5.0, 5.0),
        );
        assert_eq!(contrast(&far), base, "far from the dab");
    }

    #[test]
    fn smudge_drags_colour_along_the_stroke() {
        let mut img = TiledImage::new(80, 20);
        img.fill_rect(0, 0, 80, 20, [0, 0, 255, 255]);
        img.fill_rect(0, 0, 30, 20, [255, 0, 0, 255]);
        let mut rec = StrokeRecorder::new(LayerId(1));
        let mut carry = Carry::default();
        let s = Retouch {
            tool: RetouchTool::Smudge,
            strength: 0.8,
            ..Retouch::default()
        };
        let before = img.clone();
        for step in 0..12 {
            let x = 20.0 + step as f32 * 3.0;
            retouch_dab(
                &mut img,
                &mut rec,
                &hard(6.0),
                None,
                &s,
                &mut carry,
                x,
                10.0,
            );
        }
        // Red was pulled into the blue half, blue far away is untouched.
        assert!(img.pixel(40, 10)[0] > 40, "{:?}", img.pixel(40, 10));
        assert_eq!(img.pixel(75, 10), before.pixel(75, 10));
        assert!(rec.finish(&img).is_some());
    }

    #[test]
    fn zero_strength_changes_nothing() {
        for tool in RetouchTool::ALL {
            let mut img = checker();
            let before = img.clone();
            let mut rec = StrokeRecorder::new(LayerId(1));
            let s = Retouch {
                tool,
                strength: 0.0,
                ..Retouch::default()
            };
            let mut carry = Carry::default();
            for x in [20.0, 25.0, 30.0] {
                retouch_dab(
                    &mut img,
                    &mut rec,
                    &hard(8.0),
                    None,
                    &s,
                    &mut carry,
                    x,
                    20.0,
                );
            }
            assert_eq!(img.pixel(30, 20), before.pixel(30, 20), "{tool:?}");
            assert!(rec.finish(&img).is_none(), "{tool:?} records nothing");
        }
    }

    #[test]
    fn the_selection_limits_every_tool() {
        let sel = TiledMask::rect(60, 40, 0, 0, 30, 40);
        for tool in RetouchTool::ALL {
            let mut img = checker();
            let before = img.clone();
            let s = Retouch {
                tool,
                strength: 1.0,
                ..Retouch::default()
            };
            let mut rec = StrokeRecorder::new(LayerId(1));
            let mut carry = Carry::default();
            for x in [24.0, 30.0, 36.0] {
                let b = hard(8.0);
                retouch_dab(&mut img, &mut rec, &b, Some(&sel), &s, &mut carry, x, 20.0);
            }
            for y in 0..40 {
                for x in 30..60 {
                    assert_eq!(img.pixel(x, y), before.pixel(x, y), "{tool:?} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn sixteen_bit_and_float_images_work_and_transparent_pixels_stay() {
        for depth in [Depth::U16, Depth::F32] {
            let mut img = TiledImage::new(60, 40);
            img.set_depth(depth);
            for y in 0..40 {
                for x in 0..60 {
                    match depth {
                        Depth::U16 => img.set_pixel16(x, y, [30000, 30000, 30000, 65535]),
                        _ => img.set_pixel_f32(x, y, [0.2, 0.2, 0.2, 1.0]),
                    }
                }
            }
            img.set_pixel(1, 1, [0, 0, 0, 0]);
            let before = img.pixel_f32(30, 20);
            let s = with(RetouchTool::Dodge, Range::Midtones);
            dab(&mut img, &s, None, (30.0, 20.0));
            assert!(img.pixel_f32(30, 20)[0] > before[0], "{depth:?}");
            dab(&mut img, &s, None, (1.0, 1.0));
            assert_eq!(img.pixel(1, 1), [0, 0, 0, 0]);
        }
    }

    #[test]
    fn float_images_keep_values_above_white_when_toning() {
        let mut img = TiledImage::new(60, 40);
        img.set_depth(Depth::F32);
        for y in 0..40 {
            for x in 0..60 {
                img.set_pixel_f32(x, y, [3.0, 2.0, 1.5, 1.0]);
            }
        }
        for tool in [RetouchTool::Dodge, RetouchTool::Burn, RetouchTool::Sponge] {
            let mut s = with(tool, Range::Highlights);
            s.strength = 0.5;
            let mut copy = img.clone();
            dab(&mut copy, &s, None, (30.0, 20.0));
            let p = copy.pixel_f32(30, 20);
            match tool {
                RetouchTool::Dodge => {
                    assert_eq!(&p[..3], &[3.0, 2.0, 1.5], "dodge leaves HDR alone")
                }
                RetouchTool::Burn => {
                    assert!(p[0] < 3.0 && p[0] > 1.0, "burn scales, no clipping: {p:?}");
                }
                _ => assert!(p[0] > 1.0 && p[1] > 1.0, "sponge keeps HDR: {p:?}"),
            }
        }
        // The 8-bit path is unchanged: the tone domain stays 0..1.
        let out = tone_pixel(
            &with(RetouchTool::Dodge, Range::Midtones),
            Depth::U8,
            [0.5; 3],
            1.0,
        );
        assert!(out[0] <= 1.0);
    }
}
