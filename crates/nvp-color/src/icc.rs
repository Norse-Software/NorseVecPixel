//! ICC colour management (moxcms, a pure-Rust implementation).
//!
//! Policy: documents are always in sRGB. Pictures that carry another profile (Display P3,
//! Adobe RGB, a camera profile ...) are converted to sRGB when they come in, and on export the
//! picture can be converted to another profile and that profile is embedded in the file, so
//! other programs show the same colours.
//!
//! ICC data comes from files and is untrusted: every call that parses or applies a profile is
//! guarded so a damaged profile is an error, never a crash.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use moxcms::{
    ColorProfile, DataColorSpace, Layout, ProfileText, Transform8BitExecutor,
    Transform16BitExecutor, TransformF32Executor, TransformOptions,
};

use crate::{linear_to_rgba8, linear_to_rgba16, linear_to_srgb};

#[derive(Debug)]
pub enum ColorError {
    /// The profile is damaged or cannot be read.
    BadProfile(String),
    /// The profile is valid, but not one we can use for RGB pictures (for example CMYK).
    Unsupported(String),
}

impl fmt::Display for ColorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ColorError::BadProfile(why) => write!(f, "the colour profile is damaged: {why}"),
            ColorError::Unsupported(why) => write!(f, "unsupported colour profile: {why}"),
        }
    }
}

impl std::error::Error for ColorError {}

pub(crate) fn guarded<T>(
    what: &str,
    f: impl FnOnce() -> Result<T, ColorError>,
) -> Result<T, ColorError> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(ColorError::BadProfile(format!(
            "{what} crashed on this profile"
        )))
    })
}

/// What kind of device a profile describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileKind {
    Rgb,
    Cmyk,
    Gray,
    Other,
}

/// Reads a profile (any kind) and says what it is: its name and kind. Errors for damaged files.
pub fn describe_profile(icc: &[u8]) -> Result<(String, ProfileKind), ColorError> {
    let profile = guarded("reading the profile", || {
        ColorProfile::new_from_slice(icc).map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    let kind = match profile.color_space {
        DataColorSpace::Rgb => ProfileKind::Rgb,
        DataColorSpace::Cmyk => ProfileKind::Cmyk,
        DataColorSpace::Gray => ProfileKind::Gray,
        _ => ProfileKind::Other,
    };
    let name = profile
        .description
        .as_ref()
        .and_then(text_of)
        .unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
    let name = if name.trim().is_empty() {
        "Profile".to_string()
    } else {
        name
    };
    Ok((name, kind))
}

/// Profiles we can convert to and embed in exported files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Profile {
    #[default]
    Srgb,
    DisplayP3,
    AdobeRgb,
}

impl Profile {
    pub const ALL: [Profile; 3] = [Profile::Srgb, Profile::DisplayP3, Profile::AdobeRgb];

    pub fn label(self) -> &'static str {
        match self {
            Profile::Srgb => "sRGB",
            Profile::DisplayP3 => "Display P3",
            Profile::AdobeRgb => "Adobe RGB (1998)",
        }
    }

    fn color_profile(self) -> ColorProfile {
        match self {
            Profile::Srgb => ColorProfile::new_srgb(),
            Profile::DisplayP3 => ColorProfile::new_display_p3(),
            Profile::AdobeRgb => ColorProfile::new_adobe_rgb(),
        }
    }

    /// The profile as an ICC file's bytes, for embedding in exported pictures.
    pub fn icc_bytes(self) -> Result<Vec<u8>, ColorError> {
        guarded("encoding the profile", || {
            self.color_profile()
                .encode()
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })
    }
}

/// A profile read from a file, ready to convert pictures from it into sRGB.
pub struct SourceProfile {
    profile: ColorProfile,
    name: String,
}

fn text_of(t: &ProfileText) -> Option<String> {
    let s = match t {
        ProfileText::PlainString(s) => s.clone(),
        ProfileText::Localizable(v) => v.first()?.value.clone(),
        ProfileText::Description(d) => d.ascii_string.clone(),
    };
    let s = s.trim_matches(char::from(0)).trim().to_string();
    (!s.is_empty()).then_some(s)
}

impl SourceProfile {
    /// Parses ICC data (the contents of an `.icc` file or a picture's embedded profile).
    pub fn parse(icc: &[u8]) -> Result<Self, ColorError> {
        guarded("reading the profile", || {
            let profile = ColorProfile::new_from_slice(icc)
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))?;
            if profile.color_space != DataColorSpace::Rgb {
                return Err(ColorError::Unsupported(format!(
                    "{:?} profiles cannot be used for RGB pictures",
                    profile.color_space
                )));
            }
            let name = profile
                .description
                .as_ref()
                .and_then(text_of)
                .unwrap_or_else(|| "an unnamed profile".to_string());
            Ok(Self { profile, name })
        })
    }

    /// The profile's own description, such as "Display P3".
    pub fn name(&self) -> &str {
        &self.name
    }

    fn transform_to_srgb(&self) -> Result<Arc<Transform8BitExecutor>, ColorError> {
        guarded("building the colour transform", || {
            self.profile
                .create_transform_8bit(
                    Layout::Rgba,
                    &ColorProfile::new_srgb(),
                    Layout::Rgba,
                    TransformOptions::default(),
                )
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })
    }

    /// Like `convert_to_srgb` for RGBA16 pixels (every channel keeps its 16 bits).
    pub fn convert_to_srgb16(&self, rgba: &mut [u16]) -> Result<bool, ColorError> {
        if self.is_srgb() {
            return Ok(false);
        }
        let t: Arc<Transform16BitExecutor> = guarded("building the colour transform", || {
            self.profile
                .create_transform_16bit(
                    Layout::Rgba,
                    &ColorProfile::new_srgb(),
                    Layout::Rgba,
                    TransformOptions::default(),
                )
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })?;
        let source = rgba.to_vec();
        guarded("converting colours", || {
            t.transform(&source, rgba)
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })?;
        Ok(true)
    }

    /// Whether converting from this profile to sRGB changes nothing visible (an sRGB profile
    /// under any name). Decided by trying a spread of colours, not by looking at the name.
    pub fn is_srgb(&self) -> bool {
        let Ok(t) = self.transform_to_srgb() else {
            return false;
        };
        let mut probe = Vec::new();
        for r in [0u8, 64, 128, 255] {
            for g in [0u8, 90, 200, 255] {
                for b in [0u8, 40, 160, 255] {
                    probe.extend_from_slice(&[r, g, b, 255]);
                }
            }
        }
        let mut out = vec![0u8; probe.len()];
        if guarded("testing the profile", || {
            t.transform(&probe, &mut out)
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })
        .is_err()
        {
            return false;
        }
        probe.iter().zip(&out).all(|(a, b)| a.abs_diff(*b) <= 1)
    }

    /// Converts RGBA8 pixels (straight alpha, colour encoded in this profile) to sRGB, in place.
    /// Returns `false` when nothing had to be done (the profile already is sRGB).
    pub fn convert_to_srgb(&self, rgba: &mut [u8]) -> Result<bool, ColorError> {
        if self.is_srgb() {
            return Ok(false);
        }
        let t = self.transform_to_srgb()?;
        let source = rgba.to_vec();
        guarded("converting colours", || {
            t.transform(&source, rgba)
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })?;
        Ok(true)
    }
}

/// Pixels per conversion step, to keep memory use bounded on large pictures.
const CHUNK: usize = 1 << 20;

/// Encodes linear-light sRGB pixels (straight alpha) as RGBA8 in `target`. For `Profile::Srgb`
/// this is the plain sRGB encoding; for other profiles the colours are converted, so that
/// embedding `target`'s ICC profile makes them display correctly. Colours outside the target's
/// gamut are clipped.
pub fn encode_linear(pixels: &[[f32; 4]], target: Profile) -> Result<Vec<u8>, ColorError> {
    if target == Profile::Srgb {
        return Ok(pixels.iter().flat_map(|p| linear_to_rgba8(*p)).collect());
    }
    encode_with(pixels, &target.color_profile())
}

/// Like `encode_linear`, for a profile read from an ICC file (`icc` is the file's contents).
/// The profile must be an RGB profile.
pub fn encode_linear_icc(pixels: &[[f32; 4]], icc: &[u8]) -> Result<Vec<u8>, ColorError> {
    let profile = guarded("reading the profile", || {
        ColorProfile::new_from_slice(icc).map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    if profile.color_space != DataColorSpace::Rgb {
        return Err(ColorError::Unsupported(format!(
            "{:?} profiles cannot be used for RGB pictures",
            profile.color_space
        )));
    }
    encode_with(pixels, &profile)
}

/// Checks that an ICC file can be used as an export target and returns its description.
pub fn check_target_profile(icc: &[u8]) -> Result<String, ColorError> {
    let name = SourceProfile::parse(icc)?.name().to_string();
    // Try it on a few colours: some profiles parse but cannot be converted to.
    let probe = [
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0, 1.0],
        [0.8, 0.2, 0.1, 0.5],
    ];
    let out = encode_linear_icc(&probe, icc)?;
    if out.len() != probe.len() * 4 {
        return Err(ColorError::BadProfile("the conversion failed".into()));
    }
    Ok(name)
}

/// Like `encode_linear` with 16 bits per channel.
pub fn encode_linear16(pixels: &[[f32; 4]], target: Profile) -> Result<Vec<u16>, ColorError> {
    if target == Profile::Srgb {
        return Ok(pixels.iter().flat_map(|p| linear_to_rgba16(*p)).collect());
    }
    encode_with16(pixels, &target.color_profile())
}

/// Like `encode_linear_icc` with 16 bits per channel.
pub fn encode_linear_icc16(pixels: &[[f32; 4]], icc: &[u8]) -> Result<Vec<u16>, ColorError> {
    let profile = guarded("reading the profile", || {
        ColorProfile::new_from_slice(icc).map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    if profile.color_space != DataColorSpace::Rgb {
        return Err(ColorError::Unsupported(format!(
            "{:?} profiles cannot be used for RGB pictures",
            profile.color_space
        )));
    }
    encode_with16(pixels, &profile)
}

fn encode_with16(pixels: &[[f32; 4]], target: &ColorProfile) -> Result<Vec<u16>, ColorError> {
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for chunk in pixels.chunks(CHUNK) {
        let dst = convert_chunk(chunk, target)?;
        out.extend(
            dst.iter()
                .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16),
        );
    }
    Ok(out)
}

/// One chunk of linear pixels through the transform sRGB -> `target`, as encoded floats 0..1.
fn convert_chunk(chunk: &[[f32; 4]], target: &ColorProfile) -> Result<Vec<f32>, ColorError> {
    let transform: Arc<TransformF32Executor> = guarded("building the colour transform", || {
        ColorProfile::new_srgb()
            .create_transform_f32(
                Layout::Rgba,
                target,
                Layout::Rgba,
                TransformOptions::default(),
            )
            .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    let src: Vec<f32> = chunk
        .iter()
        .flat_map(|p| {
            [
                linear_to_srgb(p[0]),
                linear_to_srgb(p[1]),
                linear_to_srgb(p[2]),
                p[3],
            ]
        })
        .collect();
    let mut dst = vec![0.0f32; src.len()];
    guarded("converting colours", || {
        transform
            .transform(&src, &mut dst)
            .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    Ok(dst)
}

fn encode_with(pixels: &[[f32; 4]], target: &ColorProfile) -> Result<Vec<u8>, ColorError> {
    let mut out = Vec::with_capacity(pixels.len() * 4);
    let transform: Arc<TransformF32Executor> = guarded("building the colour transform", || {
        ColorProfile::new_srgb()
            .create_transform_f32(
                Layout::Rgba,
                target,
                Layout::Rgba,
                TransformOptions::default(),
            )
            .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
    })?;
    for chunk in pixels.chunks(CHUNK) {
        let src: Vec<f32> = chunk
            .iter()
            .flat_map(|p| {
                [
                    linear_to_srgb(p[0]),
                    linear_to_srgb(p[1]),
                    linear_to_srgb(p[2]),
                    p[3],
                ]
            })
            .collect();
        let mut dst = vec![0.0f32; src.len()];
        guarded("converting colours", || {
            transform
                .transform(&src, &mut dst)
                .map_err(|e| ColorError::BadProfile(format!("{e:?}")))
        })?;
        out.extend(
            dst.iter()
                .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rgba8_to_linear;

    fn close(a: [u8; 3], b: [f32; 3], tolerance: f32) -> bool {
        a.iter()
            .zip(&b)
            .all(|(x, y)| (f32::from(*x) - y).abs() <= tolerance)
    }

    #[test]
    fn builtin_profiles_round_trip_through_their_own_icc_files() {
        for p in Profile::ALL {
            let icc = p.icc_bytes().expect("encode");
            let parsed = SourceProfile::parse(&icc).expect("parse back");
            assert!(!parsed.name().is_empty());
            assert_eq!(parsed.is_srgb(), p == Profile::Srgb, "{}", p.label());
        }
        let p3 =
            SourceProfile::parse(&Profile::DisplayP3.icc_bytes().expect("encode")).expect("parse");
        assert!(p3.name().contains("P3"), "{}", p3.name());
    }

    #[test]
    fn srgb_pictures_are_left_alone() {
        let icc = Profile::Srgb.icc_bytes().expect("encode");
        let sp = SourceProfile::parse(&icc).expect("parse");
        let mut px = vec![200, 100, 50, 255, 1, 2, 3, 77];
        let before = px.clone();
        assert!(!sp.convert_to_srgb(&mut px).expect("convert"));
        assert_eq!(px, before);
    }

    #[test]
    fn display_p3_and_adobe_rgb_pictures_convert_to_the_right_srgb_values() {
        // Reference values computed independently from the standard primaries (D65) and
        // transfer curves, not with this library: P3 and Adobe RGB codes for the same colours
        // as sRGB (200,100,50) and (30,160,90).
        let cases: [(Profile, [f32; 3], [f32; 3]); 4] = [
            (
                Profile::DisplayP3,
                [187.1, 105.4, 62.0],
                [200.0, 100.0, 50.0],
            ),
            (Profile::DisplayP3, [76.4, 157.7, 96.7], [30.0, 160.0, 90.0]),
            (Profile::AdobeRgb, [177.2, 99.9, 56.1], [200.0, 100.0, 50.0]),
            (Profile::AdobeRgb, [93.2, 158.5, 94.4], [30.0, 160.0, 90.0]),
        ];
        for (profile, coded, expected_srgb) in cases {
            let sp = SourceProfile::parse(&profile.icc_bytes().expect("encode")).expect("parse");
            let mut px = [
                coded[0].round() as u8,
                coded[1].round() as u8,
                coded[2].round() as u8,
                255,
            ];
            assert!(sp.convert_to_srgb(&mut px).expect("convert"));
            assert!(
                close([px[0], px[1], px[2]], expected_srgb, 3.0),
                "{} {coded:?} -> {px:?}, expected about {expected_srgb:?}",
                profile.label()
            );
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn neutral_greys_stay_neutral_and_alpha_is_untouched() {
        let sp =
            SourceProfile::parse(&Profile::DisplayP3.icc_bytes().expect("encode")).expect("parse");
        let mut px = vec![128, 128, 128, 255, 40, 40, 40, 0, 220, 220, 220, 91];
        sp.convert_to_srgb(&mut px).expect("convert");
        for chunk in px.chunks(4) {
            assert!(
                chunk[0].abs_diff(chunk[1]) <= 1 && chunk[1].abs_diff(chunk[2]) <= 1,
                "{chunk:?}"
            );
        }
        assert_eq!((px[3], px[7], px[11]), (255, 0, 91), "alpha passes through");
    }

    #[test]
    fn encoding_for_export_matches_the_reference_and_round_trips() {
        // sRGB (200,100,50) as linear light, encoded for Display P3 / Adobe RGB.
        let lin = [rgba8_to_linear([200, 100, 50, 255])];
        let p3 = encode_linear(&lin, Profile::DisplayP3).expect("encode");
        assert!(
            close([p3[0], p3[1], p3[2]], [187.1, 105.4, 62.0], 3.0),
            "{p3:?}"
        );
        let wide = encode_linear(&lin, Profile::AdobeRgb).expect("encode");
        assert!(
            close([wide[0], wide[1], wide[2]], [177.2, 99.9, 56.1], 3.0),
            "{wide:?}"
        );
        assert_eq!(p3[3], 255);
        let plain = encode_linear(&lin, Profile::Srgb).expect("encode");
        assert_eq!(plain, vec![200, 100, 50, 255]);

        // Out and back in again: the picture survives (in-gamut colours within a code or two).
        let back_in =
            SourceProfile::parse(&Profile::DisplayP3.icc_bytes().expect("encode")).expect("parse");
        let mut px = p3.clone();
        back_in.convert_to_srgb(&mut px).expect("convert");
        assert!(
            close([px[0], px[1], px[2]], [200.0, 100.0, 50.0], 2.0),
            "{px:?}"
        );
    }

    #[test]
    fn colours_outside_the_target_gamut_are_clipped_not_wrapped() {
        // Pure sRGB green is outside Adobe RGB's... actually inside; but a P3 → sRGB check of
        // the reverse direction is the interesting one: saturated P3 green cannot be sRGB.
        let sp =
            SourceProfile::parse(&Profile::DisplayP3.icc_bytes().expect("encode")).expect("parse");
        let mut px = [0u8, 255, 0, 255];
        sp.convert_to_srgb(&mut px).expect("convert");
        assert_eq!(px, [0, 255, 0, 255], "clipped to the sRGB gamut edge");
    }

    #[test]
    fn big_pictures_convert_in_chunks_without_changing_the_result() {
        let n = CHUNK + 1234;
        let pixels: Vec<[f32; 4]> = (0..n)
            .map(|i| rgba8_to_linear([(i % 251) as u8, (i % 241) as u8, (i % 239) as u8, 255]))
            .collect();
        let all = encode_linear(&pixels, Profile::DisplayP3).expect("encode");
        let first = encode_linear(&pixels[..1000], Profile::DisplayP3).expect("encode");
        assert_eq!(all.len(), n * 4);
        assert_eq!(&all[..4000], &first[..], "chunk borders do not matter");
    }

    #[test]
    fn damaged_profiles_are_errors_not_panics() {
        assert!(SourceProfile::parse(&[]).is_err());
        assert!(
            SourceProfile::parse(
                b"definitely not an ICC profile, but long enough to have a header...."
            )
            .is_err()
        );
        let good = Profile::AdobeRgb.icc_bytes().expect("encode");
        for n in (0..good.len()).step_by(7) {
            let _ = SourceProfile::parse(&good[..n]);
        }
        for i in (0..good.len()).step_by(3) {
            let mut copy = good.clone();
            copy[i] ^= 0xFF;
            if let Ok(sp) = SourceProfile::parse(&copy) {
                let mut px = [10u8, 20, 30, 255];
                let _ = sp.convert_to_srgb(&mut px);
            }
        }
    }
}
