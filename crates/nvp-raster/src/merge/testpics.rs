//! Synthetic pictures for the tests of the merges (no real photographs).

use super::Img;

fn hash(x: i64, y: i64, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h & 0xFFFF) as f32 / 65535.0
}

fn value_noise(x: f32, y: f32, cell: f32, seed: u64) -> f32 {
    let (fx, fy) = (x / cell, y / cell);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (tx, ty) = (s(tx), s(ty));
    let g = |dx: i64, dy: i64| hash(x0 as i64 + dx, y0 as i64 + dy, seed);
    let a = g(0, 0) * (1.0 - tx) + g(1, 0) * tx;
    let b = g(0, 1) * (1.0 - tx) + g(1, 1) * tx;
    a * (1.0 - ty) + b * ty
}

/// The scene at world position (x, y): textured at several scales, colourful, values 0.05..0.95.
pub fn scene_at(x: f32, y: f32, seed: u64) -> [f32; 4] {
    let n = |cell: f32, k: u64| value_noise(x, y, cell, seed + k);
    let base = 0.5 * n(48.0, 0) + 0.3 * n(16.0, 1) + 0.2 * n(5.0, 2);
    let r = (0.05 + 0.9 * (0.6 * base + 0.4 * n(24.0, 3))).clamp(0.0, 1.0);
    let g = (0.05 + 0.9 * (0.6 * base + 0.4 * n(24.0, 4))).clamp(0.0, 1.0);
    let b = (0.05 + 0.9 * (0.6 * base + 0.4 * n(24.0, 5))).clamp(0.0, 1.0);
    [r, g, b, 1.0]
}

/// A textured picture (linear light colours in 0.05..0.95).
pub fn scene(w: usize, h: usize, seed: u64) -> Img {
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            px.push(scene_at(x as f32, y as f32, seed));
        }
    }
    Img { w, h, px }
}

/// The picture moved by (dx, dy) whole pixels: content at (x, y) ends up at (x + dx, y + dy).
/// Pixels that come from outside are transparent.
pub fn shifted(img: &Img, dx: i64, dy: i64) -> Img {
    let mut out = Img::empty(img.w, img.h);
    for y in 0..img.h as i64 {
        for x in 0..img.w as i64 {
            let (sx, sy) = (x - dx, y - dy);
            if sx >= 0 && sy >= 0 && sx < img.w as i64 && sy < img.h as i64 {
                out.px[(y as usize) * img.w + x as usize] =
                    img.px[(sy as usize) * img.w + sx as usize];
            }
        }
    }
    out
}

/// `scene` with fine per-pixel detail added (what a blur takes away).
pub fn detailed(w: usize, h: usize, seed: u64) -> Img {
    let mut s = scene(w, h, seed);
    for (i, p) in s.px.iter_mut().enumerate() {
        let n = hash((i % w) as i64, (i / w) as i64, seed + 77) - 0.5;
        for c in 0..3 {
            p[c] = (p[c] + 0.35 * n).clamp(0.0, 1.0);
        }
    }
    s
}
