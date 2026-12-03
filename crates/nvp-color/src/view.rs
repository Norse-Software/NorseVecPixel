//! What the screen shows for a picture: greyscale, a print or paper profile simulated (soft
//! proof) with a warning for colours the device cannot print, and the monitor's own profile.
//! All of it is folded into one 3D look-up table (sRGB-encoded colour in, colour for the screen
//! out) that the presenter applies to every pixel.

use moxcms::{ColorProfile, DataColorSpace, Layout, RenderingIntent, TransformOptions};
use nvp_core::Intent;

use crate::icc::{ColorError, guarded};
use crate::lab::{White, rgb_to_lab};
use crate::{linear_to_srgb, srgb_to_linear};

/// One Lab channel of an sRGB-encoded colour as a grey level: L is L/100, a and b are
/// (value + 128) / 255 clamped (so 0 sits at about half grey).
fn lab_channel(rgb: [f32; 3], channel: u8) -> f32 {
    let lab = rgb_to_lab(rgb.map(f64::from), White::D65);
    let v = match channel {
        3 => lab[0] / 100.0,
        4 => (lab[1] + 128.0) / 255.0,
        _ => (lab[2] + 128.0) / 255.0,
    };
    v.clamp(0.0, 1.0) as f32
}

/// What to simulate.
#[derive(Clone, Copy, Debug)]
pub struct ViewSetup<'a> {
    /// Show the picture as grey (luminance in linear light).
    pub gray: bool,
    /// Show only one channel as grey: 0 red, 1 green, 2 blue, 3 Lab L, 4 Lab a, 5 Lab b
    /// (before everything else). Lab uses D65; a and b are shown from -128 to 127.
    pub channel: Option<u8>,
    /// An ICC profile of a device to simulate (CMYK, RGB or grey) and how colours map into it.
    pub simulate: Option<(&'a [u8], Intent)>,
    /// The monitor's ICC profile (RGB); `None` = the screen is taken as sRGB.
    pub monitor: Option<&'a [u8]>,
    /// Mark colours the simulated device cannot reproduce.
    pub gamut_warning: bool,
}

/// A 3D table: `data[r + n * (g + n * b)]` is the screen colour (RGB sRGB-encoded, alpha = 1 for
/// a colour outside the simulated device's gamut, else 0) for the input (r, g, b) / (n - 1).
#[derive(Clone, Debug, PartialEq)]
pub struct Lut3D {
    pub n: u32,
    pub data: Vec<[f32; 4]>,
}

impl Lut3D {
    /// The colour for an sRGB-encoded input, by trilinear interpolation (for tests and CPU use).
    pub fn sample(&self, rgb: [f32; 3]) -> [f32; 4] {
        let n = self.n as usize;
        let pos = rgb.map(|v| v.clamp(0.0, 1.0) * (n - 1) as f32);
        let lo = pos.map(|p| (p.floor() as usize).min(n - 2));
        let f = [
            pos[0] - lo[0] as f32,
            pos[1] - lo[1] as f32,
            pos[2] - lo[2] as f32,
        ];
        let at = |r: usize, g: usize, b: usize| self.data[r + n * (g + n * b)];
        let mut out = [0.0f32; 4];
        for db in 0..2 {
            for dg in 0..2 {
                for dr in 0..2 {
                    let w = (if dr == 1 { f[0] } else { 1.0 - f[0] })
                        * (if dg == 1 { f[1] } else { 1.0 - f[1] })
                        * (if db == 1 { f[2] } else { 1.0 - f[2] });
                    let v = at(lo[0] + dr, lo[1] + dg, lo[2] + db);
                    for c in 0..4 {
                        out[c] += w * v[c];
                    }
                }
            }
        }
        out
    }
}

fn intent_of(i: Intent) -> RenderingIntent {
    match i {
        Intent::Perceptual => RenderingIntent::Perceptual,
        Intent::Relative => RenderingIntent::RelativeColorimetric,
        Intent::Saturation => RenderingIntent::Saturation,
        Intent::Absolute => RenderingIntent::AbsoluteColorimetric,
    }
}

fn layout_of(space: DataColorSpace) -> Option<(Layout, usize)> {
    match space {
        DataColorSpace::Rgb => Some((Layout::Rgb, 3)),
        DataColorSpace::Cmyk => Some((Layout::Cmyka, 4)),
        DataColorSpace::Gray => Some((Layout::Gray, 1)),
        _ => None,
    }
}

fn read(icc: &[u8]) -> Result<ColorProfile, ColorError> {
    guarded("reading the profile", || {
        ColorProfile::new_from_slice(icc).map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })
}

#[allow(clippy::too_many_arguments)]
/// Runs `from` -> `to` over `src` (interleaved samples) and returns the result.
fn convert(
    from: &ColorProfile,
    from_layout: Layout,
    to: &ColorProfile,
    to_layout: Layout,
    to_channels: usize,
    intent: RenderingIntent,
    src: &[f32],
    pixels: usize,
) -> Result<Vec<f32>, ColorError> {
    // A profile that has no table for the chosen intent is used with its default (perceptual)
    // table instead of failing.
    let build = |intent: RenderingIntent| {
        let options = TransformOptions {
            rendering_intent: intent,
            ..Default::default()
        };
        guarded("building the colour transform", || {
            from.create_transform_f32(from_layout, to, to_layout, options)
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })
    };
    let t = build(intent).or_else(|_| build(RenderingIntent::Perceptual))?;
    let mut out = vec![0.0f32; pixels * to_channels];
    guarded("converting colours", || {
        t.transform(src, &mut out)
            .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    Ok(out)
}

/// A profile of a grey-only device with gamma 2.2: a stand-in for tests and demonstrations (no
/// colour can be reproduced by it, so every coloured pixel is outside its gamut).
pub fn grey_device_profile() -> Vec<u8> {
    ColorProfile::new_gray_with_gamma(2.2)
        .encode()
        .unwrap_or_default()
}

/// Converts samples of a grey or CMYK device profile to sRGB-encoded RGB (three values per
/// pixel, 0..=1) with the profile's own table and relative colorimetric intent. `samples` holds
/// one value per pixel for a grey profile or four (C, M, Y, K ink amounts, 1 = full ink) for a
/// CMYK profile. Used for pictures that come in with a device profile (CMYK files).
pub fn device_to_srgb(icc: &[u8], samples: &[f32], pixels: usize) -> Result<Vec<f32>, ColorError> {
    let device = read(icc)?;
    let (layout, channels) = layout_of(device.color_space)
        .filter(|(_, n)| *n != 3)
        .ok_or_else(|| {
            ColorError::Unsupported("only grey and CMYK device profiles are converted".into())
        })?;
    if samples.len() != pixels * channels {
        return Err(ColorError::Unsupported("wrong number of samples".into()));
    }
    let srgb = ColorProfile::new_srgb();
    let out = convert(
        &device,
        layout,
        &srgb,
        Layout::Rgb,
        3,
        RenderingIntent::RelativeColorimetric,
        samples,
        pixels,
    )?;
    Ok(out.into_iter().map(|v| v.clamp(0.0, 1.0)).collect())
}

/// Converts linear RGB pixels (straight alpha is ignored: flatten first) to CMYK values 0..=1
/// with a CMYK ICC profile, four per pixel (C, M, Y, K).
pub fn encode_cmyk(
    pixels: &[[f32; 4]],
    icc: &[u8],
    intent: Intent,
) -> Result<Vec<f32>, ColorError> {
    let device = read(icc)?;
    if device.color_space != DataColorSpace::Cmyk {
        return Err(ColorError::Unsupported("that is not a CMYK profile".into()));
    }
    let srgb = ColorProfile::new_srgb();
    let mut out = Vec::with_capacity(pixels.len() * 4);
    // In chunks, to keep the memory of the conversion small on big pictures.
    for chunk in pixels.chunks(1 << 20) {
        let src: Vec<f32> = chunk
            .iter()
            .flat_map(|p| {
                [
                    linear_to_srgb(p[0]),
                    linear_to_srgb(p[1]),
                    linear_to_srgb(p[2]),
                ]
            })
            .collect();
        let dst = convert(
            &srgb,
            Layout::Rgb,
            &device,
            Layout::Cmyka,
            4,
            intent_of(intent),
            &src,
            chunk.len(),
        )?;
        out.extend(dst.iter().map(|v| v.clamp(0.0, 1.0)));
    }
    Ok(out)
}

/// sRGB-encoded colours to CMYK ink amounts through a CMYK profile, worked out once on a grid
/// (`CMYK_TABLE_SIDE` points per side) and read by trilinear interpolation, so pictures of any
/// size convert without building a colour transform per call. Single colours that must be exact
/// use `encode_cmyk`.
#[derive(Clone, Debug)]
pub struct CmykTable {
    lut: Lut3D,
}

/// Grid points per side of `CmykTable`.
pub const CMYK_TABLE_SIDE: u32 = 33;

impl CmykTable {
    /// The table for `icc` (must be a CMYK profile) and `intent`.
    pub fn new(icc: &[u8], intent: Intent) -> Result<Self, ColorError> {
        let device = read(icc)?;
        if device.color_space != DataColorSpace::Cmyk {
            return Err(ColorError::Unsupported("that is not a CMYK profile".into()));
        }
        let n = CMYK_TABLE_SIDE;
        let count = (n * n * n) as usize;
        let mut input = Vec::with_capacity(count * 3);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    input.extend([r, g, b].map(|v| v as f32 / (n - 1) as f32));
                }
            }
        }
        let srgb = ColorProfile::new_srgb();
        let out = convert(
            &srgb,
            Layout::Rgb,
            &device,
            Layout::Cmyka,
            4,
            intent_of(intent),
            &input,
            count,
        )?;
        let data = out
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2], c[3]].map(|v| v.clamp(0.0, 1.0)))
            .collect();
        Ok(Self {
            lut: Lut3D { n, data },
        })
    }

    /// Ink amounts (C, M, Y, K, 0..=1) for an sRGB-encoded colour (0..=1).
    pub fn convert(&self, rgb: [f32; 3]) -> [f32; 4] {
        self.lut.sample(rgb).map(|v| v.clamp(0.0, 1.0))
    }

    /// Ink amounts as bytes for RGB8 pixels (three bytes in, four out per pixel).
    pub fn convert_rgb8(&self, rgb: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(rgb.len() / 3 * 4);
        for p in rgb.as_chunks::<3>().0 {
            let c = self.convert([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0));
            out.extend(c.map(|v| (v * 255.0).round() as u8));
        }
        out
    }
}

/// How far (in sRGB-encoded units) a colour may move through the device and back before it
/// counts as outside its gamut.
const GAMUT_TOLERANCE: f32 = 0.03;

/// Builds the table, or `None` when the setup changes nothing. Fails when a profile cannot be
/// read or is of a kind that cannot be used.
pub fn build_view_lut(setup: &ViewSetup<'_>, n: u32) -> Result<Option<Lut3D>, ColorError> {
    if !setup.gray && setup.channel.is_none() && setup.simulate.is_none() && setup.monitor.is_none()
    {
        return Ok(None);
    }
    let n = n.clamp(2, 65);
    let count = (n * n * n) as usize;
    let mut input = Vec::with_capacity(count * 3);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                input.extend([r, g, b].map(|v| v as f32 / (n - 1) as f32));
            }
        }
    }
    let mut shown = input.clone();
    if let Some(c) = setup.channel {
        for px in shown.as_chunks_mut::<3>().0 {
            let v = if c <= 2 {
                px[usize::from(c)]
            } else {
                lab_channel(*px, c)
            };
            px.fill(v);
        }
    }
    if setup.gray {
        for px in shown.as_chunks_mut::<3>().0 {
            let lin = 0.2126 * srgb_to_linear(px[0])
                + 0.7152 * srgb_to_linear(px[1])
                + 0.0722 * srgb_to_linear(px[2]);
            let e = linear_to_srgb(lin);
            px.fill(e);
        }
    }
    let srgb = ColorProfile::new_srgb();
    let monitor = setup.monitor.map(read).transpose()?;
    if let Some(m) = &monitor
        && m.color_space != DataColorSpace::Rgb
    {
        return Err(ColorError::Unsupported(
            "a monitor profile must be an RGB profile".into(),
        ));
    }
    let mut flags = vec![0.0f32; count];
    if let Some((icc, intent)) = setup.simulate {
        let device = read(icc)?;
        let (layout, channels) = layout_of(device.color_space).ok_or_else(|| {
            ColorError::Unsupported(format!(
                "{:?} profiles cannot be simulated",
                device.color_space
            ))
        })?;
        let ri = intent_of(intent);
        let dev = convert(
            &srgb,
            Layout::Rgb,
            &device,
            layout,
            channels,
            ri,
            &shown,
            count,
        )?;
        // Back to sRGB for the gamut test, and to the screen's own space for showing.
        let back = convert(
            &device,
            layout,
            &srgb,
            Layout::Rgb,
            3,
            RenderingIntent::RelativeColorimetric,
            &dev,
            count,
        )?;
        if setup.gamut_warning {
            for (i, flag) in flags.iter_mut().enumerate() {
                let moved = (0..3)
                    .map(|c| (back[i * 3 + c] - shown[i * 3 + c]).abs())
                    .fold(0.0f32, f32::max);
                *flag = f32::from(moved > GAMUT_TOLERANCE);
            }
        }
        shown = match &monitor {
            Some(m) => convert(
                &device,
                layout,
                m,
                Layout::Rgb,
                3,
                RenderingIntent::RelativeColorimetric,
                &dev,
                count,
            )?,
            None => back,
        };
    } else if let Some(m) = &monitor {
        shown = convert(
            &srgb,
            Layout::Rgb,
            m,
            Layout::Rgb,
            3,
            RenderingIntent::RelativeColorimetric,
            &shown,
            count,
        )?;
    }
    let data = (0..count)
        .map(|i| {
            [
                shown[i * 3].clamp(0.0, 1.0),
                shown[i * 3 + 1].clamp(0.0, 1.0),
                shown[i * 3 + 2].clamp(0.0, 1.0),
                flags[i],
            ]
        })
        .collect();
    Ok(Some(Lut3D { n, data }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAIVE_CMYK: &[u8] = include_bytes!("../tests/fixtures/naive-cmyk.icc");

    fn setup(gray: bool, simulate: Option<(&[u8], Intent)>, gamut: bool) -> ViewSetup<'_> {
        ViewSetup {
            gray,
            channel: None,
            simulate,
            monitor: None,
            gamut_warning: gamut,
        }
    }

    #[test]
    fn looking_at_one_channel_shows_it_as_grey() {
        for (c, probe, want) in [
            (0u8, [1.0, 0.0, 0.5], 1.0),
            (1, [1.0, 0.25, 0.5], 0.25),
            (2, [0.0, 0.0, 1.0], 1.0),
        ] {
            let mut s = setup(false, None, false);
            s.channel = Some(c);
            let lut = build_view_lut(&s, 17).unwrap().expect("a table");
            let out = lut.sample(probe);
            for v in &out[..3] {
                assert!((v - want).abs() < 0.02, "channel {c}: {out:?}");
            }
        }
    }

    #[test]
    fn looking_at_a_lab_channel_shows_it_as_grey() {
        // L of white 1, of black 0; a of pure red is high, of green low; b of blue is low.
        for (c, probe, want) in [
            (3u8, [1.0, 1.0, 1.0], 1.0),
            (3, [0.0, 0.0, 0.0], 0.0),
            (3, [1.0, 0.0, 0.0], 0.532408),
            (4, [1.0, 0.0, 0.0], (80.0925 + 128.0) / 255.0),
            (4, [0.0, 1.0, 0.0], (-86.1827 + 128.0) / 255.0),
            (5, [0.0, 0.0, 1.0], (-107.8602 + 128.0) / 255.0),
            (5, [0.5, 0.5, 0.5], 128.0 / 255.0),
        ] {
            let mut s = setup(false, None, false);
            s.channel = Some(c);
            let lut = build_view_lut(&s, 33).unwrap().expect("a table");
            let out = lut.sample(probe);
            for v in &out[..3] {
                assert!(
                    (v - want).abs() < 0.02,
                    "channel {c} {probe:?}: {out:?} want {want}"
                );
            }
        }
    }

    #[test]
    fn nothing_to_simulate_means_no_table() {
        assert_eq!(build_view_lut(&setup(false, None, true), 9).unwrap(), None);
    }

    #[test]
    fn grey_shows_the_luminance_of_every_colour() {
        let lut = build_view_lut(&setup(true, None, false), 17)
            .unwrap()
            .unwrap();
        let red = lut.sample([1.0, 0.0, 0.0]);
        let lum = 0.2126f32;
        let want = linear_to_srgb(lum);
        for c in 0..3 {
            assert!((red[c] - want).abs() < 2e-3, "{red:?} vs {want}");
        }
        let white = lut.sample([1.0, 1.0, 1.0]);
        assert!(white[..3].iter().all(|v| (v - 1.0).abs() < 1e-3));
        let mid = lut.sample([0.5, 0.5, 0.5]);
        assert!((mid[0] - 0.5).abs() < 2e-3, "{mid:?}");
    }

    #[test]
    fn a_print_profile_that_covers_srgb_changes_little_and_flags_nothing() {
        let s = setup(false, Some((NAIVE_CMYK, Intent::Relative)), true);
        let lut = build_view_lut(&s, 17).unwrap().unwrap();
        for rgb in [
            [0.8, 0.4, 0.2],
            [0.5, 0.5, 0.5],
            [0.3, 0.6, 0.5],
            [1.0, 1.0, 1.0],
        ] {
            let out = lut.sample(rgb);
            for c in 0..3 {
                assert!((out[c] - rgb[c]).abs() < 0.03, "{rgb:?} -> {out:?}");
            }
            assert_eq!(out[3], 0.0, "{rgb:?} is inside this device's gamut");
        }
    }

    #[test]
    fn a_grey_device_cannot_print_colour_and_the_warning_marks_it() {
        // A grey-only device profile, made by the same library.
        let grey_icc = ColorProfile::new_gray_with_gamma(2.2).encode().unwrap();
        let lut = build_view_lut(&setup(false, Some((&grey_icc, Intent::Relative)), true), 17)
            .unwrap()
            .unwrap();
        let red = lut.sample([1.0, 0.0, 0.0]);
        assert_eq!(red[3], 1.0, "saturated red is out of a grey device's gamut");
        assert!(
            (red[0] - red[1]).abs() < 0.02,
            "the proof shows it grey: {red:?}"
        );
        let grey = lut.sample([0.5, 0.5, 0.5]);
        assert_eq!(grey[3], 0.0, "grey is inside");
        // Without the warning nothing is marked.
        let quiet = build_view_lut(&setup(false, Some((&grey_icc, Intent::Relative)), false), 9)
            .unwrap()
            .unwrap();
        assert!(quiet.data.iter().all(|p| p[3] == 0.0));
    }

    #[test]
    fn device_samples_become_srgb() {
        // CMYK: pure cyan ink gives no red; no ink gives white; full black ink gives black.
        let inks = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let rgb = device_to_srgb(NAIVE_CMYK, &inks, 3).unwrap();
        assert!(rgb[0] < 0.1 && rgb[1] > 0.9 && rgb[2] > 0.9, "{rgb:?}");
        assert!(rgb[3..6].iter().all(|v| *v > 0.95));
        assert!(rgb[6..9].iter().all(|v| *v < 0.05));
        // Grey: darker samples give darker colours, with equal channels.
        let grey = grey_device_profile();
        let rgb = device_to_srgb(&grey, &[0.2, 0.8], 2).unwrap();
        assert!(rgb[0] < rgb[3]);
        assert!((rgb[0] - rgb[1]).abs() < 0.01 && (rgb[4] - rgb[5]).abs() < 0.01);
        // Wrong sample counts, RGB profiles and damaged data are errors.
        assert!(device_to_srgb(&grey, &[0.2, 0.8], 3).is_err());
        assert!(device_to_srgb(b"junk", &[0.2], 1).is_err());
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        assert!(device_to_srgb(&srgb, &[0.2, 0.2, 0.2], 1).is_err());
    }

    #[test]
    fn rgb_becomes_cmyk_values_of_the_ink_model() {
        // White paper takes no ink, black takes all of it in K, a mid orange takes M, Y and some K.
        let px = [
            [1.0, 1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 1.0],
            [
                srgb_to_linear(0.8),
                srgb_to_linear(0.4),
                srgb_to_linear(0.2),
                1.0,
            ],
        ];
        let c = encode_cmyk(&px, NAIVE_CMYK, Intent::Perceptual).unwrap();
        assert!(c[..4].iter().all(|v| *v < 0.02), "{:?}", &c[..4]);
        assert!(c[7] > 0.97, "black is K: {:?}", &c[4..8]);
        let o = &c[8..12];
        assert!(
            o[0] < 0.03
                && (o[1] - 0.5).abs() < 0.03
                && (o[2] - 0.75).abs() < 0.03
                && (o[3] - 0.2).abs() < 0.03,
            "{o:?}"
        );
        // Not a CMYK profile.
        let grey_icc = ColorProfile::new_gray_with_gamma(2.2).encode().unwrap();
        assert!(encode_cmyk(&px, &grey_icc, Intent::Perceptual).is_err());
        assert!(encode_cmyk(&px, b"junk", Intent::Perceptual).is_err());
    }

    #[test]
    fn damaged_or_unusable_profiles_are_errors_not_panics() {
        assert!(
            build_view_lut(
                &setup(false, Some((b"not a profile", Intent::Perceptual)), false),
                5
            )
            .is_err()
        );
        let mut bad = NAIVE_CMYK.to_vec();
        bad.truncate(200);
        assert!(build_view_lut(&setup(false, Some((&bad, Intent::Perceptual)), false), 5).is_err());
        // A CMYK profile is no monitor profile.
        let s = ViewSetup {
            gray: false,
            channel: None,
            simulate: None,
            monitor: Some(NAIVE_CMYK),
            gamut_warning: false,
        };
        assert!(matches!(
            build_view_lut(&s, 5),
            Err(ColorError::Unsupported(_))
        ));
    }
}
