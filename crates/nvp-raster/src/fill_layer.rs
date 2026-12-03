//! The picture of a fill layer (CPU reference; `filter.wgsl` kinds 18..22 do the same sums on
//! the GPU). Working values (see `crate::space`), straight alpha, one pixel per canvas pixel.

use crate::space::SpaceExt;
use nvp_core::BlendSpace;
use nvp_core::fill::{FillData, GradientShape, PatternSource, gradient_at};
use nvp_core::filter::noise_unit;

use crate::filter::{between_in, pattern_value};
use crate::par::par_map;

type Px = [f32; 4];

/// Where a gradient is at canvas point (x, y): 0..=1.
#[allow(clippy::too_many_arguments)]
pub fn gradient_t(
    shape: GradientShape,
    angle: f32,
    scale: f32,
    center: [f32; 2],
    reverse: bool,
    (w, h): (f32, f32),
    (x, y): (f32, f32),
    seed: u32,
    roughness: f32,
) -> f32 {
    let (sin, cos) = angle.to_radians().sin_cos();
    let (cx, cy) = (center[0] * w, center[1] * h);
    let (dx, dy) = (x - cx, y - cy);
    let k = scale / 100.0;
    let linear = || {
        let half = ((cos.abs() * w + sin.abs() * h) / 2.0 * k).max(1e-3);
        0.5 + (dx * cos + dy * sin) / (2.0 * half)
    };
    let t = match shape {
        GradientShape::Linear => linear(),
        GradientShape::Reflected => (2.0 * linear() - 1.0).abs(),
        GradientShape::Radial => {
            let r = (w.hypot(h) / 2.0 * k).max(1e-3);
            dx.hypot(dy) / r
        }
        GradientShape::Diamond => {
            let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            ((u.abs() + v.abs()) / ((w + h) / 2.0 * k).max(1e-3)).abs()
        }
        // Round the centre, clockwise on the screen (y points down), from `angle`.
        GradientShape::Angle => {
            ((dy.atan2(dx) - angle.to_radians()) / std::f32::consts::TAU).rem_euclid(1.0)
        }
        GradientShape::Noise => noise_t(
            (dx * cos + dy * sin, -dx * sin + dy * cos),
            w.min(h),
            k,
            seed,
            roughness,
        ),
    }
    .clamp(0.0, 1.0);
    if reverse { 1.0 - t } else { t }
}

/// Smooth value noise at the lattice point (`px`, `py`): the four corner values come from the
/// shared integer hash and are mixed with a smoothstep fade.
fn value_noise(px: f32, py: f32, salt: u32, seed: u32) -> f32 {
    let (fx, fy) = (px.floor(), py.floor());
    let (ax, ay) = (px - fx, py - fy);
    // Integer lattice coordinates wrap like the shader's `u32(i32(..))`.
    let (ix, iy) = (fx as i32 as u32, fy as i32 as u32);
    let v = |dx: u32, dy: u32| noise_unit(ix.wrapping_add(dx), iy.wrapping_add(dy), salt, seed);
    let fade = |t: f32| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (fade(ax), fade(ay));
    let top = v(0, 0) + (v(1, 0) - v(0, 0)) * sx;
    let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * sx;
    top + (bottom - top) * sy
}

/// The position on a noise gradient: four octaves of value noise (each twice as fine as the
/// one before and `roughness` times as strong), `short` the shorter canvas side, `k` the scale
/// as a factor. The first octave's features are a quarter of the short side times `k` wide.
fn noise_t((u, v): (f32, f32), short: f32, k: f32, seed: u32, roughness: f32) -> f32 {
    let cell = (short * 0.25 * k).max(2.0);
    let (mut sum, mut norm, mut amp, mut freq) = (0.0f32, 0.0f32, 1.0f32, 1.0 / cell);
    for octave in 0..4u32 {
        sum += amp * value_noise(u * freq, v * freq, octave, seed);
        norm += amp;
        amp *= roughness;
        freq *= 2.0;
    }
    // Value noise piles up around the middle; stretch it so the whole gradient is used.
    ((sum / norm - 0.5) * 1.5 + 0.5).clamp(0.0, 1.0)
}

/// The picture of `fill` for a canvas of `w` x `h` pixels, in linear light.
pub fn fill_pixels(fill: &FillData, w: u32, h: u32) -> Vec<Px> {
    fill_pixels_in(fill, w, h, BlendSpace::Linear)
}

/// `fill_pixels` in the working values of `sp`.
pub fn fill_pixels_in(fill: &FillData, w: u32, h: u32, sp: BlendSpace) -> Vec<Px> {
    let (wu, hu) = (w as usize, h as usize);
    match fill {
        FillData::Solid { color, alpha } => {
            let c = color.map(|v| sp.dec(v));
            vec![[c[0], c[1], c[2], *alpha]; wu * hu]
        }
        FillData::Gradient {
            shape,
            angle,
            scale,
            center,
            reverse,
            stops,
            seed,
            roughness,
        } => par_map(wu, hu, |x, y| {
            let t = gradient_t(
                *shape,
                *angle,
                *scale,
                *center,
                *reverse,
                (w as f32, h as f32),
                (x as f32 + 0.5, y as f32 + 0.5),
                *seed,
                *roughness,
            );
            sp.of_linear(gradient_at(stops, t))
        }),
        FillData::Pattern {
            source,
            scale,
            angle,
            offset,
        } => {
            let (sin, cos) = angle.to_radians().sin_cos();
            match source {
                PatternSource::Builtin { kind, a, b } => par_map(wu, hu, |x, y| {
                    let v = pattern_value(
                        *kind,
                        *scale,
                        cos,
                        sin,
                        x as f32 + 0.5 - offset[0],
                        y as f32 + 0.5 - offset[1],
                    );
                    let c = between_in(*a, *b, v, sp);
                    [c[0], c[1], c[2], 1.0]
                }),
                PatternSource::Image(img) => {
                    let (iw, ih) = (img.width as i64, img.height as i64);
                    let texel = |i: i64, j: i64| -> Px {
                        let (i, j) = (i.rem_euclid(iw) as usize, j.rem_euclid(ih) as usize);
                        let o = (j * iw as usize + i) * 4;
                        let p = sp.px8([
                            img.rgba[o],
                            img.rgba[o + 1],
                            img.rgba[o + 2],
                            img.rgba[o + 3],
                        ]);
                        [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
                    };
                    par_map(wu, hu, |x, y| {
                        let (qx, qy) = (x as f32 + 0.5 - offset[0], y as f32 + 0.5 - offset[1]);
                        let u = (qx * cos + qy * sin) / scale - 0.5;
                        let v = (-qx * sin + qy * cos) / scale - 0.5;
                        let (fu, fv) = (u.floor(), v.floor());
                        let (a, b) = (u - fu, v - fv);
                        let (i, j) = (fu as i64, fv as i64);
                        let (p00, p10, p01, p11) = (
                            texel(i, j),
                            texel(i + 1, j),
                            texel(i, j + 1),
                            texel(i + 1, j + 1),
                        );
                        let mut o = [0.0f32; 4];
                        for c in 0..4 {
                            let top = p00[c] + (p10[c] - p00[c]) * a;
                            let bottom = p01[c] + (p11[c] - p01[c]) * a;
                            o[c] = top + (bottom - top) * b;
                        }
                        if o[3] > 0.0 {
                            [o[0] / o[3], o[1] / o[3], o[2] / o[3], o[3]]
                        } else {
                            [0.0; 4]
                        }
                    })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::fill::{PatternImage, Stop};

    #[test]
    fn a_solid_fill_is_one_colour_and_a_gradient_runs_along_its_angle() {
        let s = fill_pixels(&FillData::solid([1.0, 0.0, 0.0]), 4, 3);
        assert!(s.iter().all(|p| *p == [1.0, 0.0, 0.0, 1.0]));
        let mut g = FillData::gradient([0.0; 3], [1.0; 3]);
        if let FillData::Gradient { angle, .. } = &mut g {
            *angle = 0.0;
        }
        let out = fill_pixels(&g, 100, 10);
        assert!(
            out[0][0] < 0.01 && out[99][0] > 0.98,
            "{} {}",
            out[0][0],
            out[99][0]
        );
        assert!(out[40][0] < out[60][0], "left to right");
        assert_eq!(out[0], out[9 * 100], "same colour down a column");
    }

    #[test]
    fn radial_reflected_and_diamond_gradients_are_symmetric_about_the_centre() {
        for shape in [
            GradientShape::Radial,
            GradientShape::Reflected,
            GradientShape::Diamond,
        ] {
            let mut g = FillData::gradient([0.0; 3], [1.0; 3]);
            if let FillData::Gradient {
                shape: s, angle, ..
            } = &mut g
            {
                *s = shape;
                *angle = 0.0;
            }
            let out = fill_pixels(&g, 41, 41);
            let at = |x: usize, y: usize| out[y * 41 + x][0];
            assert!(at(20, 20) < 0.05, "{shape:?}: dark in the middle");
            assert!((at(10, 20) - at(30, 20)).abs() < 1e-4, "{shape:?}");
            assert!(at(0, 20) > at(10, 20), "{shape:?}: brighter outwards");
        }
    }

    #[test]
    fn reversing_swaps_the_ends_and_stops_with_alpha_make_it_see_through() {
        let g = FillData::Gradient {
            shape: GradientShape::Linear,
            angle: 0.0,
            scale: 100.0,
            center: [0.5; 2],
            reverse: true,
            seed: 1,
            roughness: 0.5,
            stops: vec![
                Stop {
                    pos: 0.0,
                    color: [1.0; 3],
                    alpha: 0.0,
                },
                Stop {
                    pos: 1.0,
                    color: [1.0; 3],
                    alpha: 1.0,
                },
            ],
        };
        let out = fill_pixels(&g, 50, 2);
        assert!(out[0][3] > 0.95 && out[49][3] < 0.05);
    }

    #[test]
    fn an_image_pattern_repeats_with_its_period() {
        // 2 x 1 picture: red then blue.
        let img = PatternImage::new("rb", 2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let out = fill_pixels(&FillData::image_pattern(img), 8, 2);
        assert_eq!(out[0], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(out[1], [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(out[2], out[0], "repeats every two pixels");
        assert_eq!(out[8], out[0], "same on the next row");
        // Enlarged 4x it makes blocks of 4.
        let img = PatternImage::new("rb", 2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let mut f = FillData::image_pattern(img);
        if let FillData::Pattern { scale, .. } = &mut f {
            *scale = 4.0;
        }
        let out = fill_pixels(&f, 16, 1);
        assert!(
            out[2][0] > out[2][2],
            "red in the middle of the first block"
        );
        assert!(out[6][2] > out[6][0], "blue in the middle of the next");
        assert!(
            (out[0][0] - out[8][0]).abs() < 1e-5,
            "one repeat is two texels = 8 pixels"
        );
    }

    #[test]
    fn built_in_patterns_use_both_colours() {
        let f = FillData::pattern(0, [0.0; 3], [1.0; 3]);
        let out = fill_pixels(&f, 40, 4);
        let lo = out.iter().map(|p| p[0]).fold(1.0f32, f32::min);
        let hi = out.iter().map(|p| p[0]).fold(0.0f32, f32::max);
        assert!(lo < 0.05 && hi > 0.95);
    }

    fn shaped(shape: GradientShape) -> FillData {
        let mut g = FillData::gradient([0.0; 3], [1.0; 3]);
        if let FillData::Gradient {
            shape: s, angle, ..
        } = &mut g
        {
            *s = shape;
            *angle = 0.0;
        }
        g
    }

    #[test]
    fn an_angle_gradient_goes_once_round_the_centre_clockwise_from_the_angle() {
        let out = fill_pixels(&shaped(GradientShape::Angle), 41, 41);
        let at = |x: usize, y: usize| out[y * 41 + x][0];
        // Starts to the right of the centre (dark), a quarter turn is straight down, half is left.
        assert!(at(40, 20) < 0.02, "right: {}", at(40, 20));
        assert!(at(20, 40) < at(0, 20), "down comes before left");
        assert!(at(0, 20) < at(20, 0), "left comes before up");
        // (Stops are mixed as displayed, so three quarters of the way is 0.52 as light.)
        assert!(at(20, 0) > 0.45, "up: {}", at(20, 0));
        // The same colour along a ray, whatever the distance.
        assert!((at(30, 30) - at(40, 40)).abs() < 0.02);
        // Turning the start by 90 degrees moves the dark side from the right to the bottom.
        let mut g = shaped(GradientShape::Angle);
        if let FillData::Gradient { angle, .. } = &mut g {
            *angle = 90.0;
        }
        let turned = fill_pixels(&g, 41, 41);
        assert!(turned[40 * 41 + 20][0] < 0.02, "bottom is the start now");
    }

    #[test]
    fn a_noise_gradient_is_repeatable_smooth_and_depends_on_seed_and_roughness() {
        let make = |seed: u32, roughness: f32| {
            let mut g = shaped(GradientShape::Noise);
            if let FillData::Gradient {
                seed: s,
                roughness: r,
                ..
            } = &mut g
            {
                *s = seed;
                *r = roughness;
            }
            fill_pixels(&g, 96, 64)
        };
        let a = make(1, 0.5);
        assert_eq!(a, make(1, 0.5), "same settings, same picture");
        assert_ne!(a, make(2, 0.5), "another seed");
        let lo = a.iter().map(|p| p[0]).fold(1.0f32, f32::min);
        let hi = a.iter().map(|p| p[0]).fold(0.0f32, f32::max);
        assert!(lo < 0.1 && hi > 0.5, "uses much of the gradient: {lo} {hi}");
        // Neighbouring pixels differ little; more roughness means more fine detail.
        let jitter = |v: &[Px]| -> f32 {
            (0..96 * 64 - 1)
                .filter(|i| i % 96 != 95)
                .map(|i| (v[i][0] - v[i + 1][0]).abs())
                .sum::<f32>()
                / (96.0 * 64.0)
        };
        let smooth = make(5, 0.0);
        let rough = make(5, 1.0);
        assert!(jitter(&smooth) < 0.05, "{}", jitter(&smooth));
        assert!(jitter(&rough) > jitter(&smooth) * 1.5);
    }
}
