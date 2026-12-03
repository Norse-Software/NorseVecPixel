//! Colour handling. Internal computation is done in linear f32; storage and display
//! convert at the edges. Documents are sRGB; ICC profiles (module `icc`) are applied when
//! pictures come in and go out.

pub mod icc;
pub use nvp_core::lab;
pub mod view;

use std::sync::OnceLock;

/// sRGB-encoded value (0..=1) to linear light.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light to sRGB-encoded value; the input is clamped to 0..=1.
pub fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

pub fn srgb8_to_linear(v: u8) -> f32 {
    table()[v as usize]
}

/// RGBA8 (sRGB colour, straight alpha) to linear f32 RGBA (straight alpha).
pub fn rgba8_to_linear(px: [u8; 4]) -> [f32; 4] {
    [
        srgb8_to_linear(px[0]),
        srgb8_to_linear(px[1]),
        srgb8_to_linear(px[2]),
        px[3] as f32 / 255.0,
    ]
}

/// Linear f32 RGBA (straight alpha) to RGBA8 (sRGB colour, straight alpha).
pub fn linear_to_rgba8(px: [f32; 4]) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        q(linear_to_srgb(px[0])),
        q(linear_to_srgb(px[1])),
        q(linear_to_srgb(px[2])),
        q(px[3]),
    ]
}

fn table16() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=65535u32)
            .map(|i| srgb_to_linear(i as f32 / 65535.0))
            .collect()
    })
}

/// A 16-bit sRGB-encoded value to linear light.
pub fn srgb16_to_linear(v: u16) -> f32 {
    table16()[v as usize]
}

/// RGBA16 (sRGB colour, straight alpha) to linear f32 RGBA (straight alpha).
pub fn rgba16_to_linear(px: [u16; 4]) -> [f32; 4] {
    [
        srgb16_to_linear(px[0]),
        srgb16_to_linear(px[1]),
        srgb16_to_linear(px[2]),
        f32::from(px[3]) / 65535.0,
    ]
}

/// Linear f32 RGBA (straight alpha) to RGBA16 (sRGB colour, straight alpha).
pub fn linear_to_rgba16(px: [f32; 4]) -> [u16; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    [
        q(linear_to_srgb(px[0])),
        q(linear_to_srgb(px[1])),
        q(linear_to_srgb(px[2])),
        q(px[3]),
    ]
}

/// 8-bit to 16-bit by repeating the byte (0 -> 0, 255 -> 65535, exactly `v * 257`).
pub fn expand8(v: u8) -> u16 {
    u16::from(v) * 257
}

/// 16-bit to 8-bit with rounding.
pub fn reduce16(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}

/// The average of linear RGBA pixels (straight alpha), weighted by alpha so transparent pixels
/// do not pull the colour towards black. The alpha of the result is the plain average alpha.
/// `None` for no pixels.
pub fn average_linear(pixels: impl IntoIterator<Item = [f32; 4]>) -> Option<[f32; 4]> {
    let (mut rgb, mut alpha, mut n) = ([0.0f64; 3], 0.0f64, 0u64);
    for p in pixels {
        let a = f64::from(p[3].clamp(0.0, 1.0));
        for (sum, c) in rgb.iter_mut().zip(p) {
            *sum += f64::from(c) * a;
        }
        alpha += a;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let color = |sum: f64| {
        if alpha > 0.0 {
            (sum / alpha) as f32
        } else {
            0.0
        }
    };
    Some([
        color(rgb[0]),
        color(rgb[1]),
        color(rgb[2]),
        (alpha / n as f64) as f32,
    ])
}

/// The average of RGBA8 pixels (sRGB colour, straight alpha), averaged in linear light.
pub fn average_rgba8(pixels: impl IntoIterator<Item = [u8; 4]>) -> Option<[u8; 4]> {
    average_linear(pixels.into_iter().map(rgba8_to_linear)).map(linear_to_rgba8)
}

/// `average_linear` in a document's blend space: an sRGB-blended document averages the
/// sRGB-encoded values (what other programs' colour pickers do), a linear one averages linear
/// light exactly as `average_linear`. Pixels in and the result are linear light either way.
pub fn average_in(
    pixels: impl IntoIterator<Item = [f32; 4]>,
    space: nvp_core::BlendSpace,
) -> Option<[f32; 4]> {
    if !space.is_encoded() {
        return average_linear(pixels);
    }
    let enc = |p: [f32; 4]| {
        [
            linear_to_srgb(p[0]),
            linear_to_srgb(p[1]),
            linear_to_srgb(p[2]),
            p[3],
        ]
    };
    average_linear(pixels.into_iter().map(enc)).map(|p| {
        [
            srgb_to_linear(p[0]),
            srgb_to_linear(p[1]),
            srgb_to_linear(p[2]),
            p[3],
        ]
    })
}

/// `average_rgba8` in a document's blend space (see `average_in`); an sRGB-blended document
/// averages the stored codes directly.
pub fn average_rgba8_in(
    pixels: impl IntoIterator<Item = [u8; 4]>,
    space: nvp_core::BlendSpace,
) -> Option<[u8; 4]> {
    if !space.is_encoded() {
        return average_rgba8(pixels);
    }
    let code = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    average_linear(pixels.into_iter().map(|p| p.map(|v| f32::from(v) / 255.0))).map(|p| p.map(code))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sixteen_bit_conversions_are_exact_where_they_should_be() {
        for v in 0..=255u8 {
            assert_eq!(reduce16(expand8(v)), v);
            let (a, b) = (srgb8_to_linear(v), srgb16_to_linear(expand8(v)));
            assert!((a - b).abs() < 1e-6, "{v}: {a} {b}");
        }
        assert_eq!(expand8(255), 65535);
        assert_eq!(linear_to_rgba16([0.0, 1.0, 0.0, 1.0]), [0, 65535, 0, 65535]);
        let px = [0.2f32, 0.5, 0.9, 0.4];
        let back = rgba16_to_linear(linear_to_rgba16(px));
        for c in 0..4 {
            assert!((px[c] - back[c]).abs() < 2e-4, "{c}");
        }
    }

    use super::*;

    #[test]
    fn endpoints_and_midpoint() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        // sRGB 0.5 is about 0.214 in linear light.
        assert!((srgb_to_linear(0.5) - 0.2140).abs() < 1e-3);
    }

    #[test]
    fn every_8bit_value_roundtrips() {
        for v in 0..=255u8 {
            let px = [v, v, v, v];
            assert_eq!(linear_to_rgba8(rgba8_to_linear(px)), px);
        }
    }

    #[test]
    fn averages_are_taken_in_linear_light_and_weighted_by_alpha() {
        // Black and white average to linear 0.5, which is sRGB 188 (not 128).
        let mid = average_rgba8([[0, 0, 0, 255], [255, 255, 255, 255]]).unwrap();
        assert_eq!(mid, [188, 188, 188, 255]);
        // A transparent pixel does not darken the colour; it only lowers the alpha.
        let faded = average_rgba8([[200, 100, 50, 255], [0, 0, 0, 0]]).unwrap();
        assert_eq!(&faded[..3], &[200, 100, 50]);
        assert_eq!(faded[3], 128);
        // Fully transparent: no colour to speak of, alpha 0. Empty: nothing.
        assert_eq!(average_rgba8([[9, 9, 9, 0]]).unwrap()[3], 0);
        assert!(average_rgba8(std::iter::empty()).is_none());
        // One pixel is returned unchanged.
        assert_eq!(average_rgba8([[12, 34, 56, 78]]).unwrap(), [12, 34, 56, 78]);
    }

    #[test]
    fn an_srgb_blended_document_averages_encoded_values() {
        use nvp_core::BlendSpace;
        let bw = [[0u8, 0, 0, 255], [255, 255, 255, 255]];
        assert_eq!(
            average_rgba8_in(bw, BlendSpace::Linear),
            Some([188, 188, 188, 255])
        );
        assert_eq!(
            average_rgba8_in(bw, BlendSpace::Srgb),
            Some([128, 128, 128, 255])
        );
        let lin = bw.map(rgba8_to_linear);
        assert_eq!(average_in(lin, BlendSpace::Linear), average_linear(lin));
        let mid = average_in(lin, BlendSpace::Srgb)
            .map(linear_to_rgba8)
            .unwrap();
        // Half way between codes 127 and 128 (float rounding decides which).
        assert!((127..=128).contains(&mid[0]) && mid[3] == 255, "{mid:?}");
        // Alpha weighting is the same in both spaces.
        let faded = average_rgba8_in([[200, 100, 50, 255], [0, 0, 0, 0]], BlendSpace::Srgb);
        assert_eq!(faded, Some([200, 100, 50, 128]));
        assert!(average_rgba8_in(std::iter::empty(), BlendSpace::Srgb).is_none());
    }
}
