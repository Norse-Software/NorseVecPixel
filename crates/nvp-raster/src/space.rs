//! The working space of a composite (see `nvp_core::BlendSpace`).
//!
//! The compositor, filters and fill layers work on "working values": linear light in a
//! `Linear` document, sRGB-encoded values in an `Srgb` one. Everything that turns stored pixels
//! or typed colours into working values, or working values into displayed ones (the filters and
//! adjustments that look at displayed brightness), goes through these few functions, so the two
//! spaces differ in nothing else. Mirrored by the `encoded` flags of the GPU shaders.
//!
//! The public composite functions still hand out LINEAR light (`to_linear`), whatever the space.

use nvp_color::{linear_to_srgb, rgba8_to_linear, rgba16_to_linear, srgb_to_linear};
use nvp_core::{BlendSpace, TiledImage};

/// Conversions between working values and displayed / stored ones.
pub trait SpaceExt: Copy {
    /// Working value -> displayed (sRGB-encoded) value, clamped to 0..=1.
    fn enc(self, v: f32) -> f32;
    /// Displayed (sRGB-encoded) value -> working value.
    fn dec(self, v: f32) -> f32;
    /// An 8-bit stored pixel (sRGB colour, straight alpha) as working values.
    fn px8(self, p: [u8; 4]) -> [f32; 4];
    /// A 16-bit stored pixel as working values.
    fn px16(self, p: [u16; 4]) -> [f32; 4];
    /// A pixel in true linear light (a float tile, `pixel_f32`) as working values.
    fn of_linear(self, p: [f32; 4]) -> [f32; 4];
    /// A working pixel (straight alpha) as linear light.
    fn to_linear(self, p: [f32; 4]) -> [f32; 4];
    /// Pixel (x, y) of `img` as working values (any depth).
    fn pixel(self, img: &TiledImage, x: u32, y: u32) -> [f32; 4];
}

impl SpaceExt for BlendSpace {
    #[inline]
    fn enc(self, v: f32) -> f32 {
        match self {
            BlendSpace::Linear => linear_to_srgb(v),
            BlendSpace::Srgb => v.clamp(0.0, 1.0),
        }
    }

    #[inline]
    fn dec(self, v: f32) -> f32 {
        match self {
            BlendSpace::Linear => srgb_to_linear(v),
            BlendSpace::Srgb => v,
        }
    }

    #[inline]
    fn px8(self, p: [u8; 4]) -> [f32; 4] {
        match self {
            BlendSpace::Linear => rgba8_to_linear(p),
            BlendSpace::Srgb => p.map(|v| f32::from(v) / 255.0),
        }
    }

    #[inline]
    fn px16(self, p: [u16; 4]) -> [f32; 4] {
        match self {
            BlendSpace::Linear => rgba16_to_linear(p),
            BlendSpace::Srgb => p.map(|v| f32::from(v) / 65535.0),
        }
    }

    #[inline]
    fn of_linear(self, p: [f32; 4]) -> [f32; 4] {
        match self {
            BlendSpace::Linear => p,
            BlendSpace::Srgb => [
                linear_to_srgb(p[0]),
                linear_to_srgb(p[1]),
                linear_to_srgb(p[2]),
                p[3],
            ],
        }
    }

    #[inline]
    fn to_linear(self, p: [f32; 4]) -> [f32; 4] {
        match self {
            BlendSpace::Linear => p,
            BlendSpace::Srgb => [
                srgb_to_linear(p[0]),
                srgb_to_linear(p[1]),
                srgb_to_linear(p[2]),
                p[3],
            ],
        }
    }

    #[inline]
    fn pixel(self, img: &TiledImage, x: u32, y: u32) -> [f32; 4] {
        match (self, img.depth()) {
            (_, nvp_core::Depth::U8) => self.px8(img.pixel(x, y)),
            (BlendSpace::Srgb, nvp_core::Depth::U16) => self.px16(img.pixel16(x, y)),
            _ => self.of_linear(img.pixel_f32(x, y)),
        }
    }
}

/// Turns a composite in working values into linear light, in place.
pub fn to_linear_all(space: BlendSpace, px: &mut [[f32; 4]]) {
    if space == BlendSpace::Srgb {
        crate::par::par_chunks(px, 4096, |_, chunk| {
            for p in chunk {
                *p = space.to_linear(*p);
            }
        });
    }
}

/// Turns linear-light pixels into working values, in place.
pub fn from_linear_all(space: BlendSpace, px: &mut [[f32; 4]]) {
    if space == BlendSpace::Srgb {
        crate::par::par_chunks(px, 4096, |_, chunk| {
            for p in chunk {
                *p = space.of_linear(*p);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_space_is_the_old_conversion_and_srgb_is_the_stored_value() {
        let p = [10u8, 128, 250, 200];
        assert_eq!(BlendSpace::Linear.px8(p), rgba8_to_linear(p));
        assert_eq!(BlendSpace::Srgb.px8(p), p.map(|v| f32::from(v) / 255.0));
        for v in [0.0f32, 0.2, 0.5, 1.0] {
            assert_eq!(BlendSpace::Srgb.dec(v), v);
            assert_eq!(BlendSpace::Linear.dec(v), srgb_to_linear(v));
            let back = BlendSpace::Srgb.of_linear(BlendSpace::Srgb.to_linear([v, v, v, 1.0]));
            assert!((back[0] - v).abs() < 1e-6);
        }
        assert_eq!(BlendSpace::Srgb.enc(1.5), 1.0);
    }
}
