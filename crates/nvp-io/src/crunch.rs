#![allow(clippy::chunks_exact_to_as_chunks)]
//! JPEG crunch: re-encoding a picture as JPEG again and again, the look of a "deep-fried" picture.
//!
//! CPU only, deterministic (the same encoder and decoder every time, no randomness), applied to
//! the colour of 8-bit sRGB pixels; transparency is kept as it is (JPEG has none).

use crate::IoError;

/// Most passes one crunch makes.
pub const MAX_PASSES: u32 = 50;
/// Lowest JPEG quality used.
pub const MIN_QUALITY: u8 = 1;

/// Settings of a deep fry made from one strength number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeepFry {
    /// Colour saturation factor applied before crunching (1 = unchanged).
    pub saturation: f32,
    /// Contrast factor around mid grey (1 = unchanged).
    pub contrast: f32,
    /// JPEG quality of every pass.
    pub quality: u8,
    /// Number of JPEG round trips.
    pub passes: u32,
}

impl DeepFry {
    /// The preset for a strength of 1 (mild) to 10 (burnt). 0 changes nothing.
    pub fn from_strength(strength: u32) -> Option<DeepFry> {
        if strength == 0 {
            return None;
        }
        let s = strength.min(10);
        Some(DeepFry {
            saturation: 1.0 + 0.18 * s as f32,
            contrast: 1.0 + 0.06 * s as f32,
            quality: (45u32.saturating_sub(4 * s)).max(5) as u8,
            passes: 1 + s,
        })
    }
}

/// Runs the JPEG round trip `passes` times on the colour of `rgba` (straight alpha, 8 bits).
pub fn jpeg_crunch(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    quality: u8,
    passes: u32,
) -> Result<(), IoError> {
    use image::ImageEncoder;
    let n = (width as usize) * (height as usize);
    if width == 0 || height == 0 || rgba.len() != n * 4 {
        return Err(IoError::BadSize);
    }
    let quality = quality.clamp(MIN_QUALITY, 100);
    let mut rgb: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    for _ in 0..passes.min(MAX_PASSES) {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
            .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .map_err(|e| IoError::Corrupt(e.to_string()))?;
        let back = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .map_err(|e| IoError::Corrupt(e.to_string()))?
            .to_rgb8();
        if back.width() != width || back.height() != height {
            return Err(IoError::BadSize);
        }
        rgb = back.into_raw();
    }
    for (p, c) in rgba.chunks_exact_mut(4).zip(rgb.chunks_exact(3)) {
        p[..3].copy_from_slice(c);
    }
    Ok(())
}

/// Boosts saturation and contrast of the colour of `rgba` (8-bit sRGB, straight alpha).
fn boost(rgba: &mut [u8], saturation: f32, contrast: f32) {
    for p in rgba.chunks_exact_mut(4) {
        let luma = 0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]);
        for c in &mut p[..3] {
            let v = luma + (f32::from(*c) - luma) * saturation;
            let v = (v - 127.5) * contrast + 127.5;
            *c = v.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// The deep-fry preset on 8-bit sRGB pixels: boost, then crunch.
pub fn deep_fry(rgba: &mut [u8], width: u32, height: u32, strength: u32) -> Result<(), IoError> {
    let Some(p) = DeepFry::from_strength(strength) else {
        return Ok(());
    };
    boost(rgba, p.saturation, p.contrast);
    jpeg_crunch(rgba, width, height, p.quality, p.passes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[
                    (x * 255 / w) as u8,
                    (y * 255 / h) as u8,
                    ((x ^ y) * 7) as u8,
                    200,
                ]);
            }
        }
        v
    }

    #[test]
    fn crunching_is_deterministic_and_changes_the_colour_not_the_alpha() {
        let src = gradient(48, 40);
        let (mut a, mut b) = (src.clone(), src.clone());
        jpeg_crunch(&mut a, 48, 40, 10, 5).unwrap();
        jpeg_crunch(&mut b, 48, 40, 10, 5).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, src);
        assert!(a.chunks_exact(4).all(|p| p[3] == 200));
    }

    #[test]
    fn more_passes_and_lower_quality_lose_more() {
        let src = gradient(64, 64);
        let err = |q: u8, n: u32| {
            let mut a = src.clone();
            jpeg_crunch(&mut a, 64, 64, q, n).unwrap();
            a.chunks_exact(4)
                .zip(src.chunks_exact(4))
                .map(|(p, s)| {
                    (0..3)
                        .map(|c| u64::from((i32::from(p[c]) - i32::from(s[c])).unsigned_abs()))
                        .sum::<u64>()
                })
                .sum::<u64>()
        };
        assert!(err(5, 1) > err(90, 1));
        assert_eq!(err(50, 0), 0);
    }

    #[test]
    fn hostile_sizes_are_refused_and_zero_strength_changes_nothing() {
        let mut v = vec![0u8; 16];
        assert!(jpeg_crunch(&mut v, 0, 4, 50, 1).is_err());
        assert!(jpeg_crunch(&mut v, 3, 3, 50, 1).is_err());
        assert!(jpeg_crunch(&mut v, 2, 2, 0, 9999).is_ok());
        let src = gradient(8, 8);
        let mut a = src.clone();
        deep_fry(&mut a, 8, 8, 0).unwrap();
        assert_eq!(a, src);
        deep_fry(&mut a, 8, 8, 99).unwrap();
        assert_ne!(a, src);
        assert!(
            DeepFry::from_strength(1).unwrap().passes < DeepFry::from_strength(10).unwrap().passes
        );
    }
}
