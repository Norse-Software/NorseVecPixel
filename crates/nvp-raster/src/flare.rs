//! CPU reference of the Lens Flare filter (`nvp_core::flare`): the light of every element of the
//! flare is summed at each pixel centre and laid onto the picture. `filter.wgsl` case 29 does the
//! same sums on the GPU; keep the two in step.

use crate::par::par_chunks;
use nvp_core::filter::noise_unit;
use nvp_core::flare::{FlareElement, FlareKind, LensFlare};

type Px = [f32; 4];

/// `smoothstep` with the edges in either order; a zero-width step is a hard step at `e0`.
pub fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    if e0 == e1 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The light (linear RGB) of one element at canvas point `q`.
pub fn element_light(e: &FlareElement, q: (f32, f32)) -> [f32; 3] {
    let (dx, dy) = (q.0 - e.centre[0], q.1 - e.centre[1]);
    let r = dx.hypot(dy);
    let big_r = e.radius.max(1e-3);
    let [x0, x1, x2, x3] = e.extra;
    let grey = |g: f32| e.colour.map(|c| c * g);
    match e.kind {
        FlareKind::Glow => {
            let reach = x1 * big_r;
            if r >= reach {
                return [0.0; 3];
            }
            let u = r / big_r;
            let g = (1.0 + u * u).powf(-x0) * (1.0 - smooth(0.6 * reach, reach, r));
            grey(g)
        }
        FlareKind::Ring => {
            let width = x0.max(1e-3);
            std::array::from_fn(|c| {
                let rc = big_r * (1.0 + x1 * (1.0 - c as f32));
                let t = (r - rc) / width;
                if t.abs() > 4.0 {
                    0.0
                } else {
                    e.colour[c] * (-t * t).exp()
                }
            })
        }
        FlareKind::Ghost => {
            let stretch = x2.max(1.0);
            let (lx, ly) = (dx / stretch, dy);
            let lr = lx.hypot(ly);
            let blades = x0 as i32;
            let rp = if blades >= 3 {
                let n = blades as f32;
                let sector = std::f32::consts::TAU / n;
                let th = ly.atan2(lx) - x1;
                let t = th - sector * (th / sector).floor() - sector / 2.0;
                lr * t.cos() / (std::f32::consts::PI / n).cos()
            } else {
                lr
            };
            let soft = e.soft.clamp(0.0, 1.0);
            std::array::from_fn(|c| {
                let rc = big_r * (1.0 + x3 * (1.0 - c as f32));
                let u = rp / rc.max(1e-3);
                if u >= 1.0 {
                    return 0.0;
                }
                let edge = 1.0 - smooth(1.0 - soft, 1.0, u);
                e.colour[c] * edge * (0.18 + 0.82 * u * u * u)
            })
        }
        FlareKind::Streak => {
            let (s, co) = x0.sin_cos();
            let along = dx * co + dy * s;
            let across = -dx * s + dy * co;
            let len = x1.max(1e-3);
            let a = along.abs() / len;
            if a > 12.0 {
                return [0.0; 3];
            }
            let th = x2.max(1e-3) * (1.0 + 0.6 * a);
            let v = across / th;
            if v.abs() > 4.0 {
                return [0.0; 3];
            }
            grey((-v * v).exp() * (-a).exp() * x2.max(1e-3) / th)
        }
        FlareKind::Rays => {
            let lines = (x0 as i32).clamp(0, 12);
            let len = x2.max(1e-3);
            let thick = x3.max(1e-3);
            let seed = e.soft as u32;
            let mut g = 0.0;
            for k in 0..lines {
                let phi = x1 + k as f32 * std::f32::consts::PI / lines as f32;
                let (s, co) = phi.sin_cos();
                let along = dx * co + dy * s;
                let across = -dx * s + dy * co;
                // Each half of the line (each ray) has its own length.
                let half = u32::from(along < 0.0);
                let l = len * (0.55 + 0.9 * noise_unit(k as u32, half, 23, seed));
                let a = along.abs() / l;
                if a > 12.0 {
                    continue;
                }
                // Softer and wider further out, fading fast: a hot spike near the core.
                let th = thick * (1.0 + 0.6 * a);
                let v = across / th;
                if v.abs() > 4.0 {
                    continue;
                }
                g += (-v * v).exp() * (-2.0 * a).exp() / (1.0 + 2.0 * a) * thick / th;
            }
            grey(g)
        }
    }
}

/// The light of all `elements` at canvas point `q`.
pub fn flare_light(elements: &[FlareElement], q: (f32, f32)) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    for e in elements {
        let l = element_light(e, q);
        for c in 0..3 {
            sum[c] += l[c];
        }
    }
    sum
}

/// Lays `light` onto the straight-alpha pixel `px`: screen in linear light (never past white),
/// or, in a float document (`hdr`), added. Alpha grows by the strongest channel of the light.
pub fn light_over(px: Px, light: [f32; 3], hdr: bool) -> Px {
    let a = px[3].clamp(0.0, 1.0);
    let pm = [px[0] * a, px[1] * a, px[2] * a];
    let mut out = [0.0f32; 4];
    if hdr {
        let l = light.map(|v| v.max(0.0));
        let la = l[0].max(l[1]).max(l[2]).min(1.0);
        out[3] = a + la * (1.0 - a);
        for c in 0..3 {
            out[c] = pm[c] + l[c];
        }
    } else {
        let l = light.map(|v| v.clamp(0.0, 1.0));
        let la = l[0].max(l[1]).max(l[2]);
        out[3] = a + la - la * a;
        for c in 0..3 {
            let d = pm[c].clamp(0.0, 1.0);
            out[c] = l[c] + d - l[c] * d;
        }
    }
    crate::filter::unpremultiply(out)
}

/// The Lens Flare filter on `src` (`w` x `h`, the canvas).
pub fn lens_flare(f: &LensFlare, src: &[Px], w: usize, h: usize, hdr: bool) -> Vec<Px> {
    lens_flare_with(f, src, w, h, hdr, false)
}

fn lens_flare_with(
    f: &LensFlare,
    src: &[Px],
    w: usize,
    h: usize,
    hdr: bool,
    encode: bool,
) -> Vec<Px> {
    let elements = f.elements((w as f32, h as f32));
    let mut out = src.to_vec();
    if elements.is_empty() || w == 0 {
        return out;
    }
    par_chunks(&mut out, w, |first, chunk| {
        for (j, px) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let q = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let mut light = flare_light(&elements, q);
            if light.iter().any(|v| *v > 0.0) {
                if encode {
                    light = light.map(|v| nvp_color::linear_to_srgb(v.clamp(0.0, 1.0)));
                }
                *px = light_over(*px, light, hdr);
            }
        }
    });
    out
}

/// `lens_flare` in the working values of blend space `sp` (see `crate::space`): the light is
/// computed in linear light; on encoded values it is encoded first and screened there, so a
/// flare over black looks the same in both spaces.
pub fn lens_flare_in(
    f: &LensFlare,
    src: &[Px],
    w: usize,
    h: usize,
    hdr: bool,
    sp: nvp_core::BlendSpace,
) -> Vec<Px> {
    lens_flare_with(f, src, w, h, hdr, sp.is_encoded() && !hdr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::flare::{FLARE_STYLES, MAX_FLARE_GHOSTS};

    fn flat(w: usize, h: usize, v: Px) -> Vec<Px> {
        vec![v; w * h]
    }

    fn all_styles() -> impl Iterator<Item = LensFlare> {
        (0..FLARE_STYLES.len() as u32).map(LensFlare::preset)
    }

    #[test]
    fn a_flare_over_black_looks_the_same_in_both_blend_spaces() {
        use nvp_core::BlendSpace;
        let (w, h) = (48, 32);
        let src = flat(w, h, [0.0, 0.0, 0.0, 1.0]);
        for f in all_styles() {
            let lin = lens_flare_in(&f, &src, w, h, false, BlendSpace::Linear);
            let enc = lens_flare_in(&f, &src, w, h, false, BlendSpace::Srgb);
            for (l, e) in lin.iter().zip(&enc) {
                for c in 0..3 {
                    let shown = nvp_color::srgb_to_linear(e[c]);
                    assert!((shown - l[c]).abs() < 1e-4, "{f:?}: {} vs {}", shown, l[c]);
                }
            }
        }
    }

    #[test]
    fn a_flare_only_adds_light_and_never_passes_white_in_ordinary_documents() {
        let (w, h) = (64, 48);
        let src: Vec<Px> = (0..w * h)
            .map(|i| {
                let t = (i % w) as f32 / w as f32;
                [t, 0.3 * t, 1.0 - t, 1.0]
            })
            .collect();
        for f in all_styles() {
            let out = lens_flare(&f, &src, w, h, false);
            let mut gained = 0.0;
            for (s, o) in src.iter().zip(&out) {
                for c in 0..4 {
                    assert!(o[c].is_finite());
                    assert!(o[c] >= s[c] - 1e-5, "{f:?} darkened a pixel");
                    assert!(o[c] <= 1.0 + 1e-5, "{f:?} passed white");
                }
                gained += o[0] - s[0];
            }
            assert!(gained > 1.0, "{f:?} gives light");
        }
    }

    #[test]
    fn the_light_is_never_negative_and_grows_with_the_intensity() {
        let size = (300.0, 200.0);
        for f in all_styles() {
            let weak = LensFlare {
                intensity: 0.5,
                ..f
            };
            let strong = LensFlare {
                intensity: 1.0,
                ..f
            };
            let (ew, es) = (weak.elements(size), strong.elements(size));
            for y in (0..200).step_by(7) {
                for x in (0..300).step_by(7) {
                    let q = (x as f32 + 0.5, y as f32 + 0.5);
                    let (a, b) = (flare_light(&ew, q), flare_light(&es, q));
                    for c in 0..3 {
                        assert!(a[c] >= 0.0 && b[c] >= 0.0);
                        // The light is linear in the intensity.
                        assert!((b[c] - 2.0 * a[c]).abs() <= 1e-4 * b[c].max(1.0));
                    }
                }
            }
        }
    }

    #[test]
    fn a_round_flare_at_the_middle_is_symmetric() {
        // Round aperture, no streak, light at the centre: everything is radial.
        let (w, h) = (41, 41);
        let f = LensFlare {
            x: 0.5,
            y: 0.5,
            blades: 0,
            streak: 0.0,
            ..LensFlare::preset(3)
        };
        let out = lens_flare(&f, &flat(w, h, [0.1, 0.1, 0.1, 1.0]), w, h, false);
        let at = |x: usize, y: usize| out[y * w + x];
        for y in 0..h {
            for x in 0..w {
                for (mx, my) in [(w - 1 - x, y), (x, h - 1 - y), (y, x)] {
                    for c in 0..3 {
                        assert!(
                            (at(x, y)[c] - at(mx, my)[c]).abs() < 1e-4,
                            "({x},{y}) vs ({mx},{my})"
                        );
                    }
                }
            }
        }
        // Rays point along the turned blade directions: with 8 blades and no turn the light
        // on the horizontal through the light is far stronger than between two rays.
        let f = LensFlare {
            x: 0.5,
            y: 0.5,
            rotation: 0.0,
            streak: 0.0,
            ghosts: 0,
            ..LensFlare::preset(2)
        };
        let mut e = f.elements((400.0, 400.0));
        e.retain(|e| e.kind == nvp_core::FlareKind::Rays);
        assert!(!e.is_empty());
        let along = flare_light(&e, (200.0 + 60.0, 200.0));
        let between = flare_light(&e, (200.0 + 60.0 * 0.924, 200.0 + 60.0 * 0.383));
        assert!(along[1] > 3.0 * between[1], "{along:?} vs {between:?}");
    }

    #[test]
    fn the_same_settings_give_the_same_picture() {
        let (w, h) = (50, 30);
        let src = flat(w, h, [0.2, 0.4, 0.6, 1.0]);
        let f = LensFlare::preset(4);
        assert_eq!(
            lens_flare(&f, &src, w, h, false),
            lens_flare(&f, &src, w, h, false)
        );
        let other = LensFlare { seed: 12345, ..f };
        assert_ne!(
            lens_flare(&f, &src, w, h, false),
            lens_flare(&other, &src, w, h, false)
        );
    }

    #[test]
    fn a_light_off_the_canvas_still_throws_ghosts_and_a_streak_onto_it() {
        let (w, h) = (80, 60);
        let src = flat(w, h, [0.0, 0.0, 0.0, 1.0]);
        let f = LensFlare {
            x: -0.4,
            y: 0.5,
            ghosts: MAX_FLARE_GHOSTS,
            streak: 2.0,
            ..LensFlare::preset(0)
        };
        let out = lens_flare(&f, &src, w, h, false);
        assert!(out.iter().all(|p| p.iter().all(|v| v.is_finite())));
        let lit = out.iter().filter(|p| p[0] > 0.01).count();
        assert!(lit > w * h / 10, "{lit} pixels lit");
    }

    #[test]
    fn hostile_settings_and_empty_or_transparent_layers_are_fine() {
        // Nothing at all.
        assert!(lens_flare(&LensFlare::preset(0), &[], 0, 0, false).is_empty());
        // A transparent layer gets the light as colour with alpha.
        let (w, h) = (40, 40);
        let f = LensFlare {
            x: 0.5,
            y: 0.5,
            ..LensFlare::preset(0)
        };
        let out = lens_flare(&f, &flat(w, h, [0.0; 4]), w, h, false);
        let centre = out[20 * w + 20];
        assert!(centre[3] > 0.99, "the core is opaque light: {centre:?}");
        assert!(out.iter().all(|p| p[3] >= 0.0 && p[3] <= 1.0));
        let corner = out[0];
        assert!(corner[3] < centre[3]);
        // Hostile numbers through the filter's own clean-up.
        // Both the current count and the 17 numbers of a flare saved before the ring settings.
        let counts = [
            nvp_core::flare::FLARE_PARAMS,
            nvp_core::flare::FLARE_PARAMS_WITHOUT_RING,
        ];
        for (v, n) in [f32::NAN, f32::INFINITY, -f32::INFINITY, 1e30, -1e30]
            .into_iter()
            .flat_map(|v| counts.map(|n| (v, n)))
        {
            let Some(nvp_core::Filter::LensFlare(f)) =
                nvp_core::Filter::from_params("lens_flare", &vec![v; n])
            else {
                panic!("cleaned up");
            };
            let out = lens_flare(&f, &flat(16, 9, [0.5; 4]), 16, 9, false);
            assert!(out.iter().all(|p| p.iter().all(|c| c.is_finite())));
            let out = lens_flare(&f, &flat(16, 9, [0.5; 4]), 16, 9, true);
            assert!(out.iter().all(|p| p.iter().all(|c| c.is_finite())));
        }
        // Zero intensity changes nothing.
        let off = LensFlare {
            intensity: 0.0,
            ..LensFlare::preset(0)
        };
        let src = flat(8, 8, [0.3, 0.2, 0.1, 0.5]);
        assert_eq!(lens_flare(&off, &src, 8, 8, false), src);
    }

    #[test]
    fn ring_strength_zero_leaves_no_ring_pixels_and_the_size_moves_the_ring() {
        // Rainbow halo, nothing but its rings and a little glow far out: compare the light on a
        // circle at the ring's radius with and without the ring.
        let (w, h) = (400usize, 400usize);
        let halo = LensFlare {
            x: 0.5,
            y: 0.5,
            ghosts: 0,
            blades: 0,
            streak: 0.0,
            ..LensFlare::preset(5)
        };
        let size = (w as f32, h as f32);
        let ring_of = |f: &LensFlare| {
            f.elements(size)
                .into_iter()
                .find(|e| e.kind == nvp_core::FlareKind::Ring)
        };
        let r = ring_of(&halo).expect("the halo has a ring").radius;
        let off = LensFlare { ring: 0.0, ..halo };
        assert!(ring_of(&off).is_none());
        let src = flat(w, h, [0.0, 0.0, 0.0, 1.0]);
        let with = lens_flare(&halo, &src, w, h, false);
        let without = lens_flare(&off, &src, w, h, false);
        // Only rings differ: ring 0 is the halo minus exactly the ring light.
        let (e_on, e_off) = (halo.elements(size), off.elements(size));
        let rings: Vec<_> = e_on
            .iter()
            .filter(|e| e.kind == nvp_core::FlareKind::Ring)
            .copied()
            .collect();
        let kept: Vec<_> = e_on
            .iter()
            .filter(|e| e.kind != nvp_core::FlareKind::Ring)
            .copied()
            .collect();
        assert_eq!(kept, e_off);
        for i in (0..w * h).step_by(97) {
            let q = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let (all, rest, ring) = (
                flare_light(&e_on, q),
                flare_light(&e_off, q),
                flare_light(&rings, q),
            );
            for c in 0..3 {
                assert!((all[c] - rest[c] - ring[c]).abs() <= 1e-5 * all[c].max(1.0));
            }
        }
        // On the ring the ring light is clearly there; with ring 0 that spot is darker.
        let at = |img: &[Px], x: f32, y: f32| img[y as usize * w + x as usize][1];
        let (cx, cy) = (200.0, 200.0);
        assert!(at(&with, cx + r, cy) > at(&without, cx + r, cy) + 0.01);
        // Half the size: the ring light moves to half the radius.
        let small = LensFlare {
            ring_size: 0.5,
            ..halo
        };
        let rs = ring_of(&small).unwrap().radius;
        assert!((rs - r * 0.5).abs() < 1e-3 * r);
        let shrunk = lens_flare(&small, &src, w, h, false);
        assert!(at(&shrunk, cx + rs, cy) > at(&without, cx + rs, cy) + 0.01);
        assert!(at(&shrunk, cx + r, cy) < at(&with, cx + r, cy) - 0.01);
    }

    #[test]
    fn in_float_documents_the_light_is_added_and_may_pass_white() {
        let (w, h) = (40, 40);
        let src = flat(w, h, [2.0, 1.5, 0.25, 1.0]);
        let f = LensFlare {
            x: 0.5,
            y: 0.5,
            intensity: 2.0,
            ..LensFlare::preset(0)
        };
        let e = f.elements((w as f32, h as f32));
        let out = lens_flare(&f, &src, w, h, true);
        for (i, (s, o)) in src.iter().zip(&out).enumerate() {
            let q = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let l = flare_light(&e, q);
            for c in 0..3 {
                assert!((o[c] - (s[c] + l[c])).abs() < 1e-4, "added: {o:?}");
            }
        }
        assert!(out[20 * w + 20][0] > 3.0, "the core is brighter than white");
        // In an ordinary document the same backdrop (clipped to white by then) stays at white.
        let ord = lens_flare(&f, &flat(w, h, [1.0, 0.5, 0.25, 1.0]), w, h, false);
        assert!(ord.iter().all(|p| p[0] <= 1.0 + 1e-6));
    }

    #[test]
    fn screen_and_add_agree_on_black_and_alpha_is_a_valid_union() {
        let l = [0.3, 0.6, 0.1];
        let black = [0.0, 0.0, 0.0, 1.0];
        let a = light_over(black, l, false);
        let b = light_over(black, l, true);
        for c in 0..3 {
            assert!((a[c] - l[c]).abs() < 1e-6 && (b[c] - l[c]).abs() < 1e-6);
        }
        let half = light_over([1.0, 0.0, 0.0, 0.5], [0.0, 0.0, 0.8], false);
        assert!((half[3] - (0.5 + 0.8 * 0.5)).abs() < 1e-6);
        // Premultiplied colour never exceeds alpha in the screen case.
        for c in 0..3 {
            assert!(half[c] * half[3] <= half[3] + 1e-6);
        }
    }

    /// Writes every style over a dusky test picture as PPM files into `NVP_FLARE_DUMP` (a
    /// folder), to look at: `NVP_FLARE_DUMP=dir cargo test -p nvp-raster flare_pictures -- --ignored`.
    #[test]
    #[ignore]
    fn flare_pictures() {
        use std::io::Write;
        let Ok(dir) = std::env::var("NVP_FLARE_DUMP") else {
            return;
        };
        let (w, h) = (960usize, 600usize);
        // An evening sky over dark hills, in linear light.
        let src: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                let hill = 0.62 + 0.08 * (x * 7.0).sin() + 0.05 * (x * 17.0 + 1.0).sin();
                if y > hill {
                    [0.01, 0.012, 0.015, 1.0]
                } else {
                    let t = y / hill;
                    [0.04 + 0.25 * t * t, 0.05 + 0.1 * t, 0.16 - 0.08 * t, 1.0]
                }
            })
            .collect();
        for s in 0..FLARE_STYLES.len() as u32 {
            let f = LensFlare::preset(s);
            let out = lens_flare(&f, &src, w, h, false);
            let mut file = std::fs::File::create(format!("{dir}/flare-{s}.ppm")).unwrap();
            writeln!(file, "P6 {w} {h} 255").unwrap();
            let bytes: Vec<u8> = out
                .iter()
                .flat_map(|p| {
                    (0..3)
                        .map(|c| (nvp_core::srgb_encode(p[c].clamp(0.0, 1.0)) * 255.0 + 0.5) as u8)
                })
                .collect();
            file.write_all(&bytes).unwrap();
        }
    }
}
