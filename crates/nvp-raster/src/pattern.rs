//! The repeating tile behind a pattern paint of a shape. A renderer draws the tile with a
//! "repeat" shader (tiny-skia), a tiling pattern (PDF) or a `<pattern>` (SVG) and places it
//! with `tile_matrix`.

use crate::filter::pattern_value;
use nvp_core::fill::PatternSource;
use nvp_core::vector::PatternPaint;

/// Longest side of a built-in pattern's tile in pixels.
pub const MAX_TILE: u32 = 512;

/// One repeat of a pattern as sRGB RGBA8 with STRAIGHT alpha.
pub struct Tile {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Shape units per tile pixel.
    pub unit: f32,
}

/// The tile of `p` (already sanitised). A built-in pattern is drawn at a resolution of at
/// least 32 pixels per repeat so that its soft edges stay soft; a picture is used as it is.
pub fn tile(p: &PatternPaint) -> Tile {
    match &p.source {
        PatternSource::Builtin { kind, a, b } => {
            let k = (32.0 / p.scale).ceil().max(1.0);
            let side = ((p.scale * k).round() as u32).clamp(2, MAX_TILE);
            let mut rgba = Vec::with_capacity((side * side * 4) as usize);
            for y in 0..side {
                for x in 0..side {
                    let v =
                        pattern_value(*kind, side as f32, 1.0, 0.0, x as f32 + 0.5, y as f32 + 0.5);
                    for c in 0..3 {
                        let e = a[c] + (b[c] - a[c]) * v;
                        rgba.push((e * 255.0).round().clamp(0.0, 255.0) as u8);
                    }
                    rgba.push(255);
                }
            }
            Tile {
                width: side,
                height: side,
                rgba,
                unit: p.scale / side as f32,
            }
        }
        PatternSource::Image(img) => Tile {
            width: img.width,
            height: img.height,
            rgba: (*img.rgba).clone(),
            unit: p.scale,
        },
    }
}

/// The matrix `[a, b, c, d, e, f]` that places the tile (pixels) in shape space: scaled to its
/// size, turned by the pattern's angle, moved by its offset.
pub fn tile_matrix(p: &PatternPaint, unit: f32) -> [f32; 6] {
    let (s, c) = p.angle.to_radians().sin_cos();
    [
        c * unit,
        s * unit,
        -s * unit,
        c * unit,
        p.offset.0,
        p.offset.1,
    ]
}

/// The tile with premultiplied alpha, as a renderer that blends in premultiplied space wants.
pub fn premultiplied(t: &Tile) -> Vec<u8> {
    let mut out = t.rgba.clone();
    for px in out.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        for v in &mut px[..3] {
            *v = ((u32::from(*v) * a + 127) / 255) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_builtin_tile_has_both_colours_and_wraps_without_a_jump() {
        let p = PatternPaint::builtin(0, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 16.0);
        let t = tile(&p);
        assert_eq!(t.width, 32);
        assert!((t.unit - 0.5).abs() < 1e-6);
        let px = |x: usize, y: usize| t.rgba[(y * 32 + x) * 4..][..3].to_vec();
        assert!((0..32).any(|x| px(x, 0)[0] > 200));
        assert!((0..32).any(|x| px(x, 0)[2] > 200));
        // The last and first columns are neighbours in the repeat: no jump between them.
        let (a, b) = (px(31, 5), px(0, 5));
        let jump = (0..3)
            .map(|c| (i32::from(a[c]) - i32::from(b[c])).abs())
            .max()
            .unwrap();
        assert!(jump < 60, "jump {jump}");
    }

    #[test]
    fn a_picture_tile_is_the_picture_and_the_matrix_turns_and_moves_it() {
        let img =
            nvp_core::fill::PatternImage::new("x", 2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128])
                .unwrap();
        let mut p = PatternPaint::image(img, 3.0);
        p.angle = 90.0;
        p.offset = (5.0, 7.0);
        let t = tile(&p);
        assert_eq!((t.width, t.height, t.unit), (2, 1, 3.0));
        let m = tile_matrix(&p, t.unit);
        assert!(m[0].abs() < 1e-5 && (m[1] - 3.0).abs() < 1e-5);
        assert_eq!((m[4], m[5]), (5.0, 7.0));
        let pm = premultiplied(&t);
        assert_eq!(&pm[4..8], &[0, 0, 128, 128]);
    }
}
