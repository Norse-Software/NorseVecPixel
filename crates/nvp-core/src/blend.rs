//! Blend modes and the CPU reference implementation. The GPU shaders (nvp-gpu) are tested
//! against this. Formulas follow the W3C Compositing and Blending Level 1 specification
//! (an open specification).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
    Erase,
}

impl BlendMode {
    /// Every mode, in discriminant order. The GPU shader switches on the same numbering.
    pub const ALL: [BlendMode; 25] = [
        BlendMode::Normal,
        BlendMode::Darken,
        BlendMode::Multiply,
        BlendMode::ColorBurn,
        BlendMode::LinearBurn,
        BlendMode::Lighten,
        BlendMode::Screen,
        BlendMode::ColorDodge,
        BlendMode::LinearDodge,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Subtract,
        BlendMode::Divide,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::Erase,
    ];

    /// Number used by the GPU shader (`blend.wgsl`).
    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Darken => "Darken",
            BlendMode::Multiply => "Multiply",
            BlendMode::ColorBurn => "Color Burn",
            BlendMode::LinearBurn => "Linear Burn",
            BlendMode::Lighten => "Lighten",
            BlendMode::Screen => "Screen",
            BlendMode::ColorDodge => "Color Dodge",
            BlendMode::LinearDodge => "Linear Dodge",
            BlendMode::Overlay => "Overlay",
            BlendMode::SoftLight => "Soft Light",
            BlendMode::HardLight => "Hard Light",
            BlendMode::VividLight => "Vivid Light",
            BlendMode::LinearLight => "Linear Light",
            BlendMode::PinLight => "Pin Light",
            BlendMode::HardMix => "Hard Mix",
            BlendMode::Difference => "Difference",
            BlendMode::Exclusion => "Exclusion",
            BlendMode::Subtract => "Subtract",
            BlendMode::Divide => "Divide",
            BlendMode::Hue => "Hue",
            BlendMode::Saturation => "Saturation",
            BlendMode::Color => "Color",
            BlendMode::Luminosity => "Luminosity",
            BlendMode::Erase => "Erase",
        }
    }

    /// Separable modes blend each channel on its own; the others need the whole colour.
    pub fn is_separable(self) -> bool {
        !matches!(
            self,
            BlendMode::Hue
                | BlendMode::Saturation
                | BlendMode::Color
                | BlendMode::Luminosity
                | BlendMode::Erase
        )
    }
}

/// Blends one channel (0..=1, non-premultiplied). `cb` is the backdrop, `cs` the source.
/// Returns `None` for modes that are not separable.
pub fn blend_channel(mode: BlendMode, cb: f32, cs: f32) -> Option<f32> {
    use BlendMode::*;
    let v = match mode {
        Normal => cs,
        Darken => cb.min(cs),
        Multiply => cb * cs,
        ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        LinearBurn => (cb + cs - 1.0).max(0.0),
        Lighten => cb.max(cs),
        Screen => cb + cs - cb * cs,
        ColorDodge => {
            if cb <= 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        LinearDodge => (cb + cs).min(1.0),
        Overlay => return blend_channel(HardLight, cs, cb),
        HardLight => {
            if cs <= 0.5 {
                cb * 2.0 * cs
            } else {
                let s = 2.0 * cs - 1.0;
                cb + s - cb * s
            }
        }
        SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 {
                    ((16.0 * cb - 12.0) * cb + 4.0) * cb
                } else {
                    cb.sqrt()
                };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        VividLight => {
            if cs <= 0.5 {
                return blend_channel(ColorBurn, cb, 2.0 * cs);
            }
            return blend_channel(ColorDodge, cb, 2.0 * cs - 1.0);
        }
        LinearLight => (cb + 2.0 * cs - 1.0).clamp(0.0, 1.0),
        PinLight => {
            if cs <= 0.5 {
                cb.min(2.0 * cs)
            } else {
                cb.max(2.0 * cs - 1.0)
            }
        }
        HardMix => {
            if cb + cs >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        Difference => (cb - cs).abs(),
        Exclusion => cb + cs - 2.0 * cb * cs,
        Subtract => (cb - cs).max(0.0),
        Divide => {
            if cs <= 0.0 {
                1.0
            } else {
                (cb / cs).min(1.0)
            }
        }
        Hue | Saturation | Color | Luminosity | Erase => return None,
    };
    // Modes whose result stays inside 0..=1 for inputs inside 0..=1 are left alone, so a
    // floating-point (HDR) picture keeps values above 1 through them; the others are clamped.
    Some(match mode {
        Normal | Darken | Multiply | Lighten | Difference | Subtract => v,
        _ => v.clamp(0.0, 1.0),
    })
}

type Rgb = [f32; 3];

fn lum(c: Rgb) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: Rgb) -> Rgb {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        out = out.map(|v| l + (v - l) * l / (l - n));
    }
    if x > 1.0 {
        out = out.map(|v| l + (v - l) * (1.0 - l) / (x - l));
    }
    out
}

fn set_lum(c: Rgb, l: f32) -> Rgb {
    let d = l - lum(c);
    clip_color(c.map(|v| v + d))
}

fn sat(c: Rgb) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: Rgb, s: f32) -> Rgb {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let [imin, imid, imax] = idx;
    let mut out = [0.0; 3];
    if c[imax] > c[imin] {
        out[imid] = (c[imid] - c[imin]) * s / (c[imax] - c[imin]);
        out[imax] = s;
    }
    out
}

/// Blends a whole colour (the `B(cb, cs)` function of the specification), any mode but `Erase`.
pub fn blend_rgb(mode: BlendMode, cb: Rgb, cs: Rgb) -> Rgb {
    match mode {
        BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        BlendMode::Color => set_lum(cs, lum(cb)),
        BlendMode::Luminosity => set_lum(cb, lum(cs)),
        _ => std::array::from_fn(|i| blend_channel(mode, cb[i], cs[i]).unwrap_or(cs[i])),
    }
}

/// Composites one source pixel over one backdrop pixel. Both are linear RGB with straight
/// (non-premultiplied) alpha; `opacity` is the layer opacity (0..=1).
pub fn blend_pixel(mode: BlendMode, backdrop: [f32; 4], src: [f32; 4], opacity: f32) -> [f32; 4] {
    let ab = backdrop[3];
    let a_s = src[3] * opacity;
    let cb = [backdrop[0], backdrop[1], backdrop[2]];
    if mode == BlendMode::Erase {
        return [cb[0], cb[1], cb[2], ab * (1.0 - a_s)];
    }
    let cs = [src[0], src[1], src[2]];
    let b = blend_rgb(mode, cb, cs);
    let ar = a_s + ab * (1.0 - a_s);
    if ar <= 0.0 {
        return [0.0; 4];
    }
    let c = |i: usize| ((1.0 - a_s) * ab * cb[i] + a_s * ((1.0 - ab) * cs[i] + ab * b[i])) / ar;
    [c(0), c(1), c(2), ar]
}

/// Like `blend_pixel`, but the source only shows where the backdrop has something and the
/// result keeps the backdrop's alpha (Porter-Duff "source atop"): what a clipped layer does.
pub fn blend_pixel_atop(
    mode: BlendMode,
    backdrop: [f32; 4],
    src: [f32; 4],
    opacity: f32,
) -> [f32; 4] {
    let ab = backdrop[3];
    if mode == BlendMode::Erase || ab <= 0.0 {
        return if mode == BlendMode::Erase {
            blend_pixel(mode, backdrop, src, opacity)
        } else {
            [0.0; 4]
        };
    }
    let a_s = src[3] * opacity;
    let cb = [backdrop[0], backdrop[1], backdrop[2]];
    let cs = [src[0], src[1], src[2]];
    let b = blend_rgb(mode, cb, cs);
    let c = |i: usize| (1.0 - a_s) * cb[i] + a_s * b[i];
    [c(0), c(1), c(2), ab]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_is_in_discriminant_order() {
        for (i, m) in BlendMode::ALL.iter().enumerate() {
            assert_eq!(m.index() as usize, i, "{m:?}");
        }
    }

    #[test]
    fn atop_keeps_the_backdrop_alpha_and_shows_nothing_over_nothing() {
        let base = [0.2, 0.4, 0.6, 0.5];
        let red = [1.0, 0.0, 0.0, 1.0];
        assert_eq!(
            blend_pixel_atop(BlendMode::Normal, base, red, 1.0),
            [1.0, 0.0, 0.0, 0.5]
        );
        assert_eq!(
            blend_pixel_atop(BlendMode::Normal, [0.0; 4], red, 1.0),
            [0.0; 4]
        );
        // With opacity 0.5 the colour is halfway and alpha is still the base's.
        let half = blend_pixel_atop(BlendMode::Normal, base, red, 0.5);
        assert!((half[0] - 0.6).abs() < 1e-6 && half[3] == 0.5);
    }

    #[test]
    fn known_values() {
        assert_eq!(blend_channel(BlendMode::Multiply, 0.5, 0.5), Some(0.25));
        assert_eq!(blend_channel(BlendMode::Screen, 0.5, 0.5), Some(0.75));
        assert_eq!(blend_channel(BlendMode::Difference, 0.2, 0.8), Some(0.6));
        assert_eq!(blend_channel(BlendMode::Normal, 0.3, 0.9), Some(0.9));
    }

    #[test]
    fn overlay_is_swapped_hard_light() {
        for cb in [0.0, 0.1, 0.4, 0.5, 0.9, 1.0] {
            for cs in [0.0, 0.3, 0.5, 0.7, 1.0] {
                assert_eq!(
                    blend_channel(BlendMode::Overlay, cb, cs),
                    blend_channel(BlendMode::HardLight, cs, cb)
                );
            }
        }
    }

    #[test]
    fn all_separable_modes_stay_in_range_and_nonseparable_return_none() {
        let modes = BlendMode::ALL;
        let steps = [0.0f32, 0.01, 0.25, 0.5, 0.75, 0.99, 1.0];
        for m in modes {
            for &cb in &steps {
                for &cs in &steps {
                    let r = blend_channel(m, cb, cs);
                    assert_eq!(r.is_some(), m.is_separable(), "{m:?}");
                    if let Some(v) = r {
                        assert!((0.0..=1.0).contains(&v) && v.is_finite(), "{m:?} {cb} {cs}");
                    }
                }
            }
        }
    }

    #[test]
    fn pixel_blend_basics() {
        let red = [1.0, 0.0, 0.0, 1.0];
        let blue = [0.0, 0.0, 1.0, 1.0];
        // Opaque normal blend replaces the backdrop.
        assert_eq!(blend_pixel(BlendMode::Normal, blue, red, 1.0), red);
        // Half opacity mixes evenly.
        let mix = blend_pixel(BlendMode::Normal, blue, red, 0.5);
        assert!((mix[0] - 0.5).abs() < 1e-6 && (mix[2] - 0.5).abs() < 1e-6 && mix[3] == 1.0);
        // Over a transparent backdrop the source colour is kept, alpha scaled by opacity.
        let over_nothing = blend_pixel(BlendMode::Multiply, [0.0; 4], red, 0.5);
        assert_eq!(over_nothing, [1.0, 0.0, 0.0, 0.5]);
        // Erase removes alpha only.
        let erased = blend_pixel(BlendMode::Erase, blue, red, 0.25);
        assert_eq!(erased, [0.0, 0.0, 1.0, 0.75]);
    }

    #[test]
    fn non_separable_modes_keep_expected_properties() {
        let cb = [0.2, 0.5, 0.8];
        let cs = [0.9, 0.1, 0.4];
        // Luminosity takes the luminosity of the source, Color keeps the backdrop's.
        let l = blend_rgb(BlendMode::Luminosity, cb, cs);
        assert!((lum(l) - lum(cs)).abs() < 1e-5);
        let c = blend_rgb(BlendMode::Color, cb, cs);
        assert!((lum(c) - lum(cb)).abs() < 1e-5);
        // A grey source has no hue/saturation to give.
        let g = blend_rgb(BlendMode::Saturation, cb, [0.5; 3]);
        assert!(sat(g) < 1e-5);
        for m in [
            BlendMode::Hue,
            BlendMode::Saturation,
            BlendMode::Color,
            BlendMode::Luminosity,
        ] {
            let r = blend_rgb(m, cb, cs);
            assert!(
                r.iter().all(|v| (-1e-5..=1.0 + 1e-5).contains(v)),
                "{m:?} {r:?}"
            );
        }
    }
}
