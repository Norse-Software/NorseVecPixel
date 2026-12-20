//! CPU reference for live filters. Slow and simple on purpose: the GPU shaders are tested
//! against it. Images are linear RGB with straight alpha, one `[f32; 4]` per pixel.
//!
//! Rules both renderers follow: blurs work on premultiplied colour (so transparent areas do
//! not darken edges), sample positions outside the image are clamped to the nearest edge pixel,
//! and the order of accumulation is fixed (increasing offset).

// The loops below walk the four channels of two or three pixels side by side; indexing is
// clearer than zipping iterators there.
#![allow(clippy::needless_range_loop)]

use crate::par::{par_chunks, par_map};
use crate::space::SpaceExt;
use nvp_color::{linear_to_srgb, srgb_to_linear};
use nvp_core::filter::{gaussian_kernel, noise_unit};
use nvp_core::{BlendSpace, Filter};

type Px = [f32; 4];

pub fn premultiply(p: Px) -> Px {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

pub fn unpremultiply(p: Px) -> Px {
    if p[3] > 0.0 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
    } else {
        [0.0; 4]
    }
}

/// Applies `filter` to the pixels of `img` for good, limited to `region` (a selection, with
/// soft edges) when given. The tiles it changes are noted in `rec` for undo. Colour is mixed
/// in on premultiplied colour, like a live filter layer, so blurred edges change alpha.
pub fn filter_pixels(
    img: &mut nvp_core::TiledImage,
    rec: &mut nvp_core::StrokeRecorder,
    filter: &Filter,
    region: Option<&nvp_core::TiledMask>,
) {
    filter_pixels_in(img, rec, filter, region, BlendSpace::Linear);
}

/// `filter_pixels` in the working space `sp` of the document the layer is in, so a filter
/// applied for good looks like the same live filter layer.
pub fn filter_pixels_in(
    img: &mut nvp_core::TiledImage,
    rec: &mut nvp_core::StrokeRecorder,
    filter: &Filter,
    region: Option<&nvp_core::TiledMask>,
    sp: BlendSpace,
) {
    if filter.is_identity() {
        return;
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    // 16-bit and float images are read and written at full precision; 8-bit ones as before.
    let deep = img.depth() != nvp_core::Depth::U8;
    let mut src = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            src.push(sp.pixel(img, x as u32, y as u32));
        }
    }
    let filtered = apply_filter_in(filter, &src, w, h, img.is_float(), sp);
    for y in 0..h {
        for x in 0..w {
            let weight = region.map_or(1.0, |m| f32::from(m.get(x as u32, y as u32)) / 255.0);
            if weight <= 0.0 {
                continue;
            }
            let i = y * w + x;
            let (a, b) = (premultiply(src[i]), premultiply(filtered[i]));
            let mixed = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * weight);
            // Back to linear light, which the writers below take.
            let mixed = if sp.is_encoded() {
                premultiply(sp.to_linear(unpremultiply(mixed)))
            } else {
                mixed
            };
            if deep {
                let new = unpremultiply(mixed);
                let old = img.pixel_f32(x as u32, y as u32);
                if new == old || (new[3] <= 0.0 && old[3] <= 0.0) {
                    continue;
                }
                rec.touch(
                    img,
                    (
                        x as u32 / nvp_core::TILE_SIZE,
                        y as u32 / nvp_core::TILE_SIZE,
                    ),
                );
                img.set_pixel_f32(x as u32, y as u32, new);
                continue;
            }
            let new = nvp_color::linear_to_rgba8(unpremultiply(mixed));
            let old = img.pixel(x as u32, y as u32);
            // A fully transparent pixel is the same whatever its colour channels hold.
            if new == old || (new[3] == 0 && old[3] == 0) {
                continue;
            }
            rec.touch(
                img,
                (
                    x as u32 / nvp_core::TILE_SIZE,
                    y as u32 / nvp_core::TILE_SIZE,
                ),
            );
            img.set_pixel(x as u32, y as u32, new);
        }
    }
}

/// Filters `src` (`w` x `h`) and returns the filtered image, before opacity and mask, as in an
/// ordinary (8- or 16-bit) document.
pub fn apply_filter(filter: &Filter, src: &[Px], w: usize, h: usize) -> Vec<Px> {
    apply_filter_hdr(filter, src, w, h, false)
}

/// `apply_filter`; `hdr` is true in a 32-bit float document, where filters that make light (the
/// lens flare) may go past white.
pub fn apply_filter_hdr(filter: &Filter, src: &[Px], w: usize, h: usize, hdr: bool) -> Vec<Px> {
    apply_filter_in(filter, src, w, h, hdr, BlendSpace::Linear)
}

/// `apply_filter_hdr` on working values of `sp` (see `crate::space`): in an sRGB-blended
/// document the pixels and the colours of the settings are sRGB-encoded values, blurs and
/// effects mix those, and filters that work on displayed values see the same numbers as in a
/// linear one.
pub fn apply_filter_in(
    filter: &Filter,
    src: &[Px],
    w: usize,
    h: usize,
    hdr: bool,
    sp: BlendSpace,
) -> Vec<Px> {
    assert_eq!(src.len(), w * h, "image size does not match");
    if filter.is_identity() {
        return src.to_vec();
    }
    match *filter {
        Filter::GaussianBlur { radius } => gaussian(src, w, h, radius),
        Filter::MotionBlur { length, angle } => motion(src, w, h, length, angle),
        Filter::UnsharpMask { radius, amount } => {
            let blurred = gaussian(src, w, h, radius);
            src.iter()
                .zip(&blurred)
                .map(|(s, b)| {
                    let mut out = *s;
                    for c in 0..3 {
                        let (e, be) = (sp.enc(s[c]), sp.enc(b[c]));
                        out[c] = sp.dec((e + amount * (e - be)).clamp(0.0, 1.0));
                    }
                    out
                })
                .collect()
        }
        Filter::AddNoise {
            amount,
            monochrome,
            seed,
        } => {
            let mut out = src.to_vec();
            par_chunks(&mut out, w, |first, chunk| {
                for (j, px) in chunk.iter_mut().enumerate() {
                    let i = first + j;
                    let (x, y) = ((i % w) as u32, (i / w) as u32);
                    for c in 0..3 {
                        let salt = if monochrome { 0 } else { c as u32 };
                        let n = noise_unit(x, y, salt, seed) * 2.0 - 1.0;
                        let e = sp.enc(px[c]) + amount * 0.5 * n;
                        px[c] = sp.dec(e.clamp(0.0, 1.0));
                    }
                }
            });
            out
        }
        Filter::Pixelate { size } => pixelate(src, w, h, size.max(1) as usize),
        Filter::Median { radius } => median(src, w, h, radius as isize),
        Filter::DustScratches { radius, threshold } => {
            dust_scratches(src, w, h, radius as isize, threshold)
        }
        Filter::OilPaint { radius } => oil_paint(src, w, h, radius as isize),
        Filter::Cutout {
            levels,
            simplicity,
            fidelity,
        } => crate::cutout::cutout_in(src, w, h, levels, simplicity, fidelity, sp),
        Filter::LensFlare(ref f) => crate::flare::lens_flare_in(f, src, w, h, hdr, sp),
        Filter::Fx(ref fx) => crate::fxlib::apply_fx(fx, src, w, h, sp),
        Filter::LumaToAlpha => src
            .iter()
            .map(|s| {
                let y = 0.2126 * sp.enc(s[0]) + 0.7152 * sp.enc(s[1]) + 0.0722 * sp.enc(s[2]);
                [s[0], s[1], s[2], s[3] * y]
            })
            .collect(),
        Filter::StickerOutline(ref s) => crate::sticker::sticker_in(src, w, h, s, sp),
        Filter::ColourTransform { from, to } => {
            let m = nvp_core::scene::convert_matrix(from, to);
            src.iter()
                .map(|s| {
                    if sp == BlendSpace::Srgb {
                        let d = [s[0], s[1], s[2]].map(|v| srgb_to_linear(v.clamp(0.0, 1.0)));
                        let c = nvp_core::scene::apply(&m, d);
                        [
                            linear_to_srgb(c[0]),
                            linear_to_srgb(c[1]),
                            linear_to_srgb(c[2]),
                            s[3],
                        ]
                    } else {
                        let c = nvp_core::scene::apply(&m, [s[0], s[1], s[2]]);
                        [c[0], c[1], c[2], s[3]]
                    }
                })
                .collect()
        }
        Filter::LocalContrast {
            radius,
            amount,
            edges,
        } => crate::local_tone::local_tone_in(src, w, h, radius, amount, Some(edges), false, sp),
        Filter::Clarity { radius, amount } => {
            crate::local_tone::local_tone_in(src, w, h, radius, amount, None, true, sp)
        }
        Filter::Dehaze {
            strength,
            patch,
            auto_light,
            light,
        } => crate::dehaze::dehaze_in(
            src,
            w,
            h,
            strength,
            patch as usize,
            (!auto_light).then_some(light),
            sp,
        ),
        Filter::LensBlur { radius } => lens_blur(src, w, h, radius.floor() as isize),
        Filter::Bloom {
            threshold,
            radius,
            intensity,
        } => bloom(src, w, h, threshold, radius, intensity, sp),
        Filter::OuterGlow {
            color,
            opacity,
            size,
            spread,
        } => outer_glow(src, w, h, color, opacity, size, spread, 0, 0, sp),
        Filter::DropShadow {
            color,
            opacity,
            size,
            spread,
            dx,
            dy,
        } => outer_glow(
            src,
            w,
            h,
            color,
            opacity,
            size,
            spread,
            whole(dx),
            whole(dy),
            sp,
        ),
        Filter::InnerShade {
            color,
            opacity,
            size,
            choke,
            dx,
            dy,
        } => inner_shade(
            src,
            w,
            h,
            color,
            opacity,
            size,
            choke,
            whole(dx),
            whole(dy),
            sp,
        ),
        Filter::ColorOverlay { color, opacity } => {
            let lin = color.map(|v| sp.dec(v));
            src.iter()
                .map(|s| {
                    if s[3] <= 0.0 {
                        return *s;
                    }
                    [
                        s[0] + (lin[0] - s[0]) * opacity,
                        s[1] + (lin[1] - s[1]) * opacity,
                        s[2] + (lin[2] - s[2]) * opacity,
                        s[3],
                    ]
                })
                .collect()
        }
        Filter::GradientOverlay {
            from,
            to,
            opacity,
            angle,
            bounds,
        } => gradient_overlay(src, w, h, from, to, opacity, angle, bounds, sp),
        Filter::PatternOverlay {
            kind,
            scale,
            angle,
            opacity,
            color_a,
            color_b,
        } => pattern_overlay(src, w, h, kind, scale, angle, opacity, color_a, color_b, sp),
        Filter::Satin {
            color,
            opacity,
            size,
            spread,
            dx,
            dy,
        } => satin(
            src,
            w,
            h,
            color,
            opacity,
            size,
            spread,
            whole(dx),
            whole(dy),
            sp,
        ),
        Filter::Bevel {
            highlight,
            shadow,
            highlight_opacity,
            shadow_opacity,
            size,
            depth,
            dx,
            dy,
        } => bevel(
            src,
            w,
            h,
            [highlight, shadow],
            [highlight_opacity, shadow_opacity],
            size,
            depth,
            whole(dx),
            whole(dy),
            sp,
        ),
        Filter::Stroke {
            color,
            opacity,
            width,
            position,
        } => stroke(
            src,
            w,
            h,
            color,
            opacity,
            width.floor() as isize,
            position,
            sp,
        ),
        Filter::HighPass { radius } => high_pass(src, w, h, radius, sp),
        Filter::Emboss { angle, depth } => emboss(src, w, h, angle, depth, sp),
        Filter::Ripple {
            amplitude,
            wavelength,
            phase,
            axis,
        } => ripple(src, w, h, amplitude, wavelength, phase, axis),
        Filter::Twirl {
            angle,
            extent,
            cx,
            cy,
        } => twirl(src, w, h, angle, extent, cx, cy),
        Filter::Spherize {
            amount,
            extent,
            cx,
            cy,
        } => spherize(src, w, h, amount, extent, cx, cy),
        Filter::Vignette {
            amount,
            radius,
            softness,
        } => {
            let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
            let half_diag = ((w * w + h * h) as f32).sqrt() / 2.0;
            let edge1 = radius + softness.max(1e-3);
            let mut out = src.to_vec();
            par_chunks(&mut out, w, |first, chunk| {
                for (j, px) in chunk.iter_mut().enumerate() {
                    let i = first + j;
                    let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                    let d = (x - cx).hypot(y - cy) / half_diag;
                    let t = ((d - radius) / (edge1 - radius)).clamp(0.0, 1.0);
                    let t = t * t * (3.0 - 2.0 * t);
                    let factor = (1.0 + amount * t).max(0.0);
                    for c in px.iter_mut().take(3) {
                        *c = (*c * factor).clamp(0.0, 1.0);
                    }
                }
            });
            out
        }
    }
}

/// The picture minus its Gaussian blur plus mid grey, on displayed values; alpha is kept and
/// fully transparent pixels stay as they are.
fn high_pass(src: &[Px], w: usize, h: usize, radius: f32, sp: BlendSpace) -> Vec<Px> {
    let blurred = gaussian(src, w, h, radius);
    src.iter()
        .zip(&blurred)
        .map(|(s, b)| {
            if s[3] <= 0.0 {
                return *s;
            }
            let mut out = *s;
            for c in 0..3 {
                let d = sp.enc(s[c]) - sp.enc(b[c]) + 0.5;
                out[c] = sp.dec(d.clamp(0.0, 1.0));
            }
            out
        })
        .collect()
}

/// Displayed brightness times alpha: what the relief is made of. Transparent pixels give 0
/// whatever their colour.
fn relief_height(p: Px, sp: BlendSpace) -> f32 {
    let e = [p[0], p[1], p[2]].map(|v| sp.enc(v));
    (0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]) * p[3]
}

/// Sobel slope of the brightness, taken along `angle` degrees, as mid grey plus `depth` times
/// the slope per pixel. Edges are clamped. Alpha is kept.
fn emboss(src: &[Px], w: usize, h: usize, angle: f32, depth: f32, sp: BlendSpace) -> Vec<Px> {
    let height: Vec<f32> = src.iter().map(|p| relief_height(*p, sp)).collect();
    let (sn, cs) = angle.to_radians().sin_cos();
    par_map(w, h, |x, y| {
        let s = src[y * w + x];
        if s[3] <= 0.0 {
            return s;
        }
        let at = |dx: isize, dy: isize| {
            height[clamp_index(y as isize + dy, h) * w + clamp_index(x as isize + dx, w)]
        };
        let gx =
            (at(1, -1) + 2.0 * at(1, 0) + at(1, 1)) - (at(-1, -1) + 2.0 * at(-1, 0) + at(-1, 1));
        let gy =
            (at(-1, 1) + 2.0 * at(0, 1) + at(1, 1)) - (at(-1, -1) + 2.0 * at(0, -1) + at(1, -1));
        let v = (0.5 + depth * (gx * cs + gy * sn) / 8.0).clamp(0.0, 1.0);
        let g = sp.dec(v);
        [g, g, g, s[3]]
    })
}

/// Bilinear sample of a premultiplied picture at the point (`fx`, `fy`) (pixel centres at
/// half-integers), taps clamped to the picture; the same sums as the shader.
pub(crate) fn bilinear(pm: &[Px], w: usize, h: usize, fx: f32, fy: f32) -> Px {
    let (u, v) = (fx - 0.5, fy - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (tx, ty) = (u - x0, v - y0);
    let (xa, ya) = (x0 as isize, y0 as isize);
    let tap = |dx: isize, dy: isize| pm[clamp_index(ya + dy, h) * w + clamp_index(xa + dx, w)];
    let (p00, p10, p01, p11) = (tap(0, 0), tap(1, 0), tap(0, 1), tap(1, 1));
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * tx;
        let bottom = p01[c] + (p11[c] - p01[c]) * tx;
        out[c] = top + (bottom - top) * ty;
    }
    out
}

/// Takes every pixel from the place `where_from(x + 0.5, y + 0.5)` names (`None` = unchanged).
fn distort(
    src: &[Px],
    w: usize,
    h: usize,
    where_from: impl Fn(f32, f32) -> Option<(f32, f32)> + Sync,
) -> Vec<Px> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    par_map(w, h, |x, y| {
        match where_from(x as f32 + 0.5, y as f32 + 0.5) {
            Some((fx, fy)) => unpremultiply(bilinear(&premult, w, h, fx, fy)),
            None => src[y * w + x],
        }
    })
}

fn ripple(
    src: &[Px],
    w: usize,
    h: usize,
    amplitude: f32,
    wavelength: f32,
    phase: f32,
    axis: u32,
) -> Vec<Px> {
    let len = wavelength.max(1.0);
    let ph = phase / 360.0;
    // The angle is wrapped to one turn before the sine so that far-away pixels keep their
    // precision (the shader does the same).
    let wave = |v: f32| {
        let t = v / len + ph;
        ((t - t.floor()) * std::f32::consts::TAU).sin()
    };
    distort(src, w, h, |x, y| {
        let dx = if axis == 2 { 0.0 } else { amplitude * wave(y) };
        let dy = if axis == 1 { 0.0 } else { amplitude * wave(x) };
        Some((x + dx, y + dy))
    })
}

fn twirl(src: &[Px], w: usize, h: usize, angle: f32, extent: f32, cx: f32, cy: f32) -> Vec<Px> {
    let (ox, oy) = (cx * w as f32, cy * h as f32);
    let reach = (extent * w.min(h) as f32 / 2.0).max(1.0);
    let a = angle.to_radians();
    distort(src, w, h, |x, y| {
        let (dx, dy) = (x - ox, y - oy);
        let r = dx.hypot(dy);
        if r >= reach {
            return None;
        }
        let t = 1.0 - r / reach;
        let (sn, cs) = (a * t * t).sin_cos();
        Some((ox + dx * cs - dy * sn, oy + dx * sn + dy * cs))
    })
}

fn spherize(src: &[Px], w: usize, h: usize, amount: f32, extent: f32, cx: f32, cy: f32) -> Vec<Px> {
    let (ox, oy) = (cx * w as f32, cy * h as f32);
    let reach = (extent * w.min(h) as f32 / 2.0).max(1.0);
    let e = amount.exp();
    distort(src, w, h, |x, y| {
        let (dx, dy) = (x - ox, y - oy);
        let r = dx.hypot(dy) / reach;
        if r >= 1.0 || r <= 0.0 {
            return None;
        }
        // The source radius is r^e: for e > 1 it is nearer the centre (a bulge).
        let k = r.powf(e) / r;
        Some((ox + dx * k, oy + dy * k))
    })
}

pub(crate) fn clamp_index(i: isize, len: usize) -> usize {
    i.clamp(0, len as isize - 1) as usize
}

/// Separable Gaussian blur on premultiplied colour: horizontal pass, then vertical.
pub(crate) fn gaussian(src: &[Px], w: usize, h: usize, sigma: f32) -> Vec<Px> {
    let kernel = gaussian_kernel(sigma);
    let r = (kernel.len() / 2) as isize;
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();

    let tmp: Vec<Px> = par_map(w, h, |x, y| {
        let mut acc = [0.0f32; 4];
        for (k, wt) in kernel.iter().enumerate() {
            let sx = clamp_index(x as isize + k as isize - r, w);
            let p = premult[y * w + sx];
            for c in 0..4 {
                acc[c] += wt * p[c];
            }
        }
        acc
    });
    par_map(w, h, |x, y| {
        let mut acc = [0.0f32; 4];
        for (k, wt) in kernel.iter().enumerate() {
            let sy = clamp_index(y as isize + k as isize - r, h);
            let p = tmp[sy * w + x];
            for c in 0..4 {
                acc[c] += wt * p[c];
            }
        }
        unpremultiply(acc)
    })
}

/// Average of the `2 * floor(length / 2) + 1` pixels one step apart along a line at `angle`
/// degrees, centred on each pixel.
fn motion(src: &[Px], w: usize, h: usize, length: f32, angle: f32) -> Vec<Px> {
    let half = (length / 2.0).floor() as isize;
    let n = (2 * half + 1) as usize;
    let (dy, dx) = angle.to_radians().sin_cos();
    // Whole-pixel offsets, computed once: the GPU uses the same formula.
    let offsets: Vec<(isize, isize)> = (-half..=half)
        .map(|t| {
            let t = t as f32;
            (
                (t * dx + 0.5).floor() as isize,
                (t * dy + 0.5).floor() as isize,
            )
        })
        .collect();
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    par_map(w, h, |x, y| {
        let mut acc = [0.0f32; 4];
        for &(ox, oy) in &offsets {
            let p = premult[clamp_index(y as isize + oy, h) * w + clamp_index(x as isize + ox, w)];
            for c in 0..4 {
                acc[c] += p[c];
            }
        }
        unpremultiply(acc.map(|v| v / n as f32))
    })
}

/// Each `size` x `size` block becomes its average (premultiplied) colour: mean along rows,
/// then along columns.
/// Per-channel median of the window around each pixel (premultiplied, edges clamped). The GPU
/// picks exactly the same element of the sorted window, so the two agree bit for bit.
fn median(src: &[Px], w: usize, h: usize, radius: isize) -> Vec<Px> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    par_map(w, h, |x, y| window_median(&premult, w, h, x, y, radius))
}

/// The per-channel median of the `(2 * radius + 1)`-square window around (x, y) of a
/// premultiplied picture (edges clamped), still premultiplied.
fn window_median_premult(
    premult: &[Px],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    radius: isize,
) -> Px {
    let n = ((2 * radius + 1) * (2 * radius + 1)) as usize;
    let mut window = Vec::with_capacity(n);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            window.push(
                premult[clamp_index(y as isize + dy, h) * w + clamp_index(x as isize + dx, w)],
            );
        }
    }
    let mut m = [0.0f32; 4];
    for c in 0..4 {
        let mut v: Vec<f32> = window.iter().map(|p| p[c]).collect();
        v.sort_by(f32::total_cmp);
        m[c] = v[n / 2];
    }
    m
}

/// The window median as a straight-alpha pixel.
fn window_median(premult: &[Px], w: usize, h: usize, x: usize, y: usize, radius: isize) -> Px {
    let m = window_median_premult(premult, w, h, x, y, radius);
    // Medians of different pixels can add up to more colour than alpha.
    let a = m[3];
    if a > 0.0 {
        [
            (m[0] / a).min(1.0),
            (m[1] / a).min(1.0),
            (m[2] / a).min(1.0),
            a,
        ]
    } else {
        [0.0; 4]
    }
}

/// Dust and Scratches: the window median replaces a pixel only where some premultiplied channel
/// (colour or alpha, linear light) differs from the median by more than `threshold`; every other
/// pixel is returned exactly as it was.
fn dust_scratches(src: &[Px], w: usize, h: usize, radius: isize, threshold: f32) -> Vec<Px> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    par_map(w, h, |x, y| {
        let mp = window_median_premult(&premult, w, h, x, y, radius);
        let own = premult[y * w + x];
        let far = (0..4).any(|c| (own[c] - mp[c]).abs() > threshold);
        if far {
            window_median(&premult, w, h, x, y, radius)
        } else {
            src[y * w + x]
        }
    })
}

/// Oil Paint (Kuwahara): four quadrants of `(radius + 1)` pixels square meet in the pixel (top
/// left, top right, bottom left, bottom right, in this order); the pixel takes the mean
/// (premultiplied, linear) of the quadrant whose brightness varies least. Quadrants within 1e-5 of each other in variance count as tied: the first wins.
fn oil_paint(src: &[Px], w: usize, h: usize, radius: isize) -> Vec<Px> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    par_map(w, h, |x, y| {
        unpremultiply(kuwahara_premult_at(&premult, w, h, x, y, radius))
    })
}

/// The Kuwahara mean at (x, y) of a premultiplied picture (edges clamped), still
/// premultiplied: see `oil_paint`. Also used by the Cutout filter.
pub(crate) fn kuwahara_premult_at(
    premult: &[Px],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    radius: isize,
) -> Px {
    let luma = |p: &Px| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let mut best_var = f32::MAX;
    let mut best = [0.0f32; 4];
    for q in 0..4 {
        let (xs, ys) = (
            if q % 2 == 0 { -radius } else { 0 },
            if q < 2 { -radius } else { 0 },
        );
        let mut acc = [0.0f32; 4];
        let (mut s1, mut s2) = (0.0f32, 0.0f32);
        for dy in ys..=ys + radius {
            for dx in xs..=xs + radius {
                let p =
                    premult[clamp_index(y as isize + dy, h) * w + clamp_index(x as isize + dx, w)];
                for c in 0..4 {
                    acc[c] += p[c];
                }
                let l = luma(&p);
                s1 += l;
                s2 += l * l;
            }
        }
        let n = ((radius + 1) * (radius + 1)) as f32;
        let mean = s1 / n;
        let var = s2 / n - mean * mean;
        // The small margin keeps rounding noise from deciding between equally quiet quadrants.
        if var < best_var - 1e-5 {
            best_var = var;
            best = acc.map(|v| v / n);
        }
    }
    best
}

/// Mean over a disc (premultiplied, edges clamped): rows top to bottom, left to right, every
/// sample within `radius * radius + radius` of the centre.
fn lens_blur(src: &[Px], w: usize, h: usize, radius: isize) -> Vec<Px> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    let limit = radius * radius + radius;
    par_map(w, h, |x, y| {
        let mut acc = [0.0f32; 4];
        let mut count = 0.0f32;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy > limit {
                    continue;
                }
                let p =
                    premult[clamp_index(y as isize + dy, h) * w + clamp_index(x as isize + dx, w)];
                for c in 0..4 {
                    acc[c] += p[c];
                }
                count += 1.0;
            }
        }
        unpremultiply(acc.map(|v| v / count))
    })
}

/// The glowing part of a pixel: its colour scaled by how far its displayed brightness is above
/// `threshold`.
fn bloom_knee(p: Px, threshold: f32, sp: BlendSpace) -> Px {
    let e = [p[0], p[1], p[2]].map(|v| sp.enc(v));
    let lum = 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2];
    let k = ((lum - threshold) / (1.0 - threshold).max(0.001)).clamp(0.0, 1.0);
    [p[0] * k, p[1] * k, p[2] * k, p[3]]
}

/// A glow behind the picture: the alpha is blurred, made denser by the spread, and coloured; the
/// picture lies over it. (The GPU does the same sums in the same order.)
/// Whole pixels from an offset (half rounds up, the same in WGSL as `floor(v + 0.5)`).
fn whole(v: f32) -> isize {
    (v + 0.5).floor() as isize
}

/// The blurred alpha at (x - dx, y - dy), the position clamped into the picture first.
fn shifted_alpha(
    blurred: &[Px],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    dx: isize,
    dy: isize,
) -> f32 {
    let sx = clamp_index(x as isize - dx, w);
    let sy = clamp_index(y as isize - dy, h);
    blurred[sy * w + sx][3]
}

#[allow(clippy::too_many_arguments)]
fn outer_glow(
    src: &[Px],
    w: usize,
    h: usize,
    color: [f32; 3],
    opacity: f32,
    size: f32,
    spread: f32,
    dx: isize,
    dy: isize,
    sp: BlendSpace,
) -> Vec<Px> {
    let blurred = gaussian(src, w, h, size);
    let lin = color.map(|v| sp.dec(v));
    let gain = 1.0 + 4.0 * spread;
    src.iter()
        .enumerate()
        .map(|(i, s)| {
            let b = shifted_alpha(&blurred, w, h, i % w, i / w, dx, dy);
            let ga = (b * gain).min(1.0) * opacity;
            let under = [lin[0] * ga, lin[1] * ga, lin[2] * ga, ga];
            let over = premultiply(*s);
            let k = 1.0 - s[3];
            unpremultiply([
                over[0] + under[0] * k,
                over[1] + under[1] * k,
                over[2] + under[2] * k,
                over[3] + under[3] * k,
            ])
        })
        .collect()
}

/// Colours the inside of the shape along its edges: where the (shifted, blurred) alpha is low
/// the shade is strong. Alpha is not changed.
#[allow(clippy::too_many_arguments)]
fn inner_shade(
    src: &[Px],
    w: usize,
    h: usize,
    color: [f32; 3],
    opacity: f32,
    size: f32,
    choke: f32,
    dx: isize,
    dy: isize,
    sp: BlendSpace,
) -> Vec<Px> {
    let blurred = gaussian(src, w, h, size);
    let lin = color.map(|v| sp.dec(v));
    let gain = 1.0 + 4.0 * choke;
    src.iter()
        .enumerate()
        .map(|(i, s)| {
            if s[3] <= 0.0 {
                return *s;
            }
            let b = shifted_alpha(&blurred, w, h, i % w, i / w, dx, dy);
            let k = ((1.0 - b) * gain).clamp(0.0, 1.0) * opacity;
            [
                s[0] + (lin[0] - s[0]) * k,
                s[1] + (lin[1] - s[1]) * k,
                s[2] + (lin[2] - s[2]) * k,
                s[3],
            ]
        })
        .collect()
}

/// Mixes `colour` (linear) into the colour of a pixel that has something in it.
fn mix_in(px: Px, colour: [f32; 3], k: f32) -> Px {
    [
        px[0] + (colour[0] - px[0]) * k,
        px[1] + (colour[1] - px[1]) * k,
        px[2] + (colour[2] - px[2]) * k,
        px[3],
    ]
}

/// Colour between two displayed (sRGB) colours, as working values of `sp`.
pub(crate) fn between_in(a: [f32; 3], b: [f32; 3], t: f32, sp: BlendSpace) -> [f32; 3] {
    std::array::from_fn(|c| sp.dec(a[c] + (b[c] - a[c]) * t))
}

#[allow(clippy::too_many_arguments)]
fn gradient_overlay(
    src: &[Px],
    w: usize,
    h: usize,
    from: [f32; 3],
    to: [f32; 3],
    opacity: f32,
    angle: f32,
    bounds: [f32; 4],
    sp: BlendSpace,
) -> Vec<Px> {
    let [mut x0, mut y0, mut x1, mut y1] = bounds;
    if x1 <= x0 || y1 <= y0 {
        (x0, y0, x1, y1) = (0.0, 0.0, w as f32, h as f32);
    }
    let (bw, bh) = (x1 - x0, y1 - y0);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (sin, cos) = angle.to_radians().sin_cos();
    let half = ((cos.abs() * bw + sin.abs() * bh) / 2.0).max(1e-3);
    par_map(w, h, |x, y| {
        let s = src[y * w + x];
        if s[3] <= 0.0 {
            return s;
        }
        let d = (x as f32 + 0.5 - cx) * cos + (y as f32 + 0.5 - cy) * sin;
        let t = (0.5 + d / (2.0 * half)).clamp(0.0, 1.0);
        mix_in(s, between_in(from, to, t, sp), opacity)
    })
}

/// How much of colour B a built-in pattern has at canvas point (x, y), 0..=1, with edges one
/// pixel wide so that both renderers agree.
pub fn pattern_value(kind: u32, scale: f32, cos: f32, sin: f32, x: f32, y: f32) -> f32 {
    let u = (x * cos + y * sin) / scale;
    let v = (-x * sin + y * cos) / scale;
    let fract = |t: f32| t - t.floor();
    let stripe = |t: f32| {
        let tri = (2.0 * fract(t) - 1.0).abs();
        (0.5 + (tri - 0.5) * scale / 2.0).clamp(0.0, 1.0)
    };
    match kind {
        0 => stripe(u),
        1 => {
            let (a, b) = (stripe(u), stripe(v));
            a + b - 2.0 * a * b
        }
        2 => {
            let d = (fract(u) - 0.5).hypot(fract(v) - 0.5) * scale;
            (0.5 + (0.3 * scale - d)).clamp(0.0, 1.0)
        }
        _ => {
            let (fu, fv) = (fract(u), fract(v));
            let dmin = fu.min(1.0 - fu).min(fv).min(1.0 - fv) * scale;
            (1.5 - dmin).clamp(0.0, 1.0)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pattern_overlay(
    src: &[Px],
    w: usize,
    h: usize,
    kind: u32,
    scale: f32,
    angle: f32,
    opacity: f32,
    a: [f32; 3],
    b: [f32; 3],
    sp: BlendSpace,
) -> Vec<Px> {
    let (sin, cos) = angle.to_radians().sin_cos();
    let scale = scale.max(2.0);
    par_map(w, h, |x, y| {
        let s = src[y * w + x];
        if s[3] <= 0.0 {
            return s;
        }
        let t = pattern_value(kind, scale, cos, sin, x as f32 + 0.5, y as f32 + 0.5);
        mix_in(s, between_in(a, b, t, sp), opacity)
    })
}

#[allow(clippy::too_many_arguments)]
fn satin(
    src: &[Px],
    w: usize,
    h: usize,
    color: [f32; 3],
    opacity: f32,
    size: f32,
    spread: f32,
    dx: isize,
    dy: isize,
    sp: BlendSpace,
) -> Vec<Px> {
    let blurred = gaussian(src, w, h, size);
    let lin = color.map(|v| sp.dec(v));
    let gain = 1.0 + 4.0 * spread;
    src.iter()
        .enumerate()
        .map(|(i, s)| {
            if s[3] <= 0.0 {
                return *s;
            }
            let (x, y) = (i % w, i / w);
            let d = (shifted_alpha(&blurred, w, h, x, y, dx, dy)
                - shifted_alpha(&blurred, w, h, x, y, -dx, -dy))
            .abs();
            mix_in(*s, lin, (d * gain).clamp(0.0, 1.0) * opacity)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn bevel(
    src: &[Px],
    w: usize,
    h: usize,
    colours: [[f32; 3]; 2],
    opacities: [f32; 2],
    size: f32,
    depth: f32,
    dx: isize,
    dy: isize,
    sp: BlendSpace,
) -> Vec<Px> {
    let blurred = gaussian(src, w, h, size);
    let hi = colours[0].map(|v| sp.dec(v));
    let sh = colours[1].map(|v| sp.dec(v));
    src.iter()
        .enumerate()
        .map(|(i, s)| {
            if s[3] <= 0.0 {
                return *s;
            }
            let (x, y) = (i % w, i / w);
            // Rising towards the light is a lit edge, falling away from it a shaded one.
            let slope = (shifted_alpha(&blurred, w, h, x, y, -dx, -dy)
                - shifted_alpha(&blurred, w, h, x, y, dx, dy))
                * depth;
            let lit = slope.clamp(0.0, 1.0) * opacities[0];
            let dark = (-slope).clamp(0.0, 1.0) * opacities[1];
            mix_in(mix_in(*s, hi, lit), sh, dark)
        })
        .collect()
}

/// The largest and smallest alpha within a disc of `radius` (like the lens blur's disc), edges
/// clamped.
fn alpha_range(src: &[Px], w: usize, h: usize, radius: isize) -> Vec<(f32, f32)> {
    let limit = radius * radius + radius;
    par_map(w, h, |x, y| {
        let (mut lo, mut hi) = (1.0f32, 0.0f32);
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy > limit {
                    continue;
                }
                let a =
                    src[clamp_index(y as isize + dy, h) * w + clamp_index(x as isize + dx, w)][3];
                lo = lo.min(a);
                hi = hi.max(a);
            }
        }
        (lo, hi)
    })
}

/// An outline following the alpha: the outside part lies behind the picture (alpha of the
/// nearest solid area within the width), the inside part on top (how close the edge is).
#[allow(clippy::too_many_arguments)]
fn stroke(
    src: &[Px],
    w: usize,
    h: usize,
    color: [f32; 3],
    opacity: f32,
    width: isize,
    position: u32,
    sp: BlendSpace,
) -> Vec<Px> {
    let lin = color.map(|v| sp.dec(v));
    let (r_out, r_in) = match position {
        0 => (width, 0),
        1 => (0, width),
        _ => (width / 2, width / 2),
    };
    let outer = (r_out > 0).then(|| alpha_range(src, w, h, r_out));
    let inner = (r_in > 0).then(|| alpha_range(src, w, h, r_in));
    src.iter()
        .enumerate()
        .map(|(i, s)| {
            let mut px = *s;
            // Inside: on top of the picture, only where something is.
            if let Some(range) = &inner
                && px[3] > 0.0
            {
                let k = (1.0 - range[i].0) * opacity;
                for c in 0..3 {
                    px[c] += (lin[c] - px[c]) * k;
                }
            }
            // Outside: behind the picture.
            if let Some(range) = &outer {
                let ga = range[i].1 * opacity;
                let under = [lin[0] * ga, lin[1] * ga, lin[2] * ga, ga];
                let over = premultiply(px);
                let k = 1.0 - px[3];
                px = unpremultiply([
                    over[0] + under[0] * k,
                    over[1] + under[1] * k,
                    over[2] + under[2] * k,
                    over[3] + under[3] * k,
                ]);
            }
            px
        })
        .collect()
}

fn bloom(
    src: &[Px],
    w: usize,
    h: usize,
    threshold: f32,
    radius: f32,
    intensity: f32,
    sp: BlendSpace,
) -> Vec<Px> {
    let bright: Vec<Px> = src.iter().map(|p| bloom_knee(*p, threshold, sp)).collect();
    let glow = gaussian(&bright, w, h, radius);
    src.iter()
        .zip(&glow)
        .map(|(s, g)| {
            let g = premultiply(*g);
            [
                (s[0] + g[0] * intensity).clamp(0.0, 1.0),
                (s[1] + g[1] * intensity).clamp(0.0, 1.0),
                (s[2] + g[2] * intensity).clamp(0.0, 1.0),
                s[3],
            ]
        })
        .collect()
}

fn pixelate(src: &[Px], w: usize, h: usize, size: usize) -> Vec<Px> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    let tmp: Vec<Px> = par_map(w, h, |x, y| {
        let x0 = x / size * size;
        let x1 = (x0 + size).min(w);
        let mut acc = [0.0f32; 4];
        for sx in x0..x1 {
            for c in 0..4 {
                acc[c] += premult[y * w + sx][c];
            }
        }
        acc.map(|v| v / (x1 - x0) as f32)
    });
    par_map(w, h, |x, y| {
        let y0 = y / size * size;
        let y1 = (y0 + size).min(h);
        let mut acc = [0.0f32; 4];
        for sy in y0..y1 {
            for c in 0..4 {
                acc[c] += tmp[sy * w + x][c];
            }
        }
        unpremultiply(acc.map(|v| v / (y1 - y0) as f32))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use nvp_color::{linear_to_srgb, srgb_to_linear};

    fn ramp(w: usize, h: usize) -> Vec<Px> {
        (0..w * h)
            .map(|i| {
                let v = ((i % w) as f32 / (w - 1) as f32).powf(2.2);
                [v, v * 0.5, 1.0 - v, 1.0]
            })
            .collect()
    }

    #[test]
    fn high_pass_and_emboss_turn_flat_areas_to_mid_grey_and_keep_edges() {
        let (w, h) = (24, 16);
        let flat = vec![[0.2, 0.5, 0.7, 1.0]; w * h];
        let grey = srgb_to_linear(0.5);
        for f in [
            Filter::HighPass { radius: 3.0 },
            Filter::Emboss {
                angle: 40.0,
                depth: 2.0,
            },
        ] {
            let out = apply_filter(&f, &flat, w, h);
            for px in &out {
                assert!(
                    px[..3].iter().all(|c| (c - grey).abs() < 1e-3) && px[3] == 1.0,
                    "{f:?}: {px:?}"
                );
            }
        }
        // A step edge: the high pass is lighter on the bright side, darker on the dark side.
        let mut step = vec![[0.05, 0.05, 0.05, 1.0]; w * h];
        for y in 0..h {
            for x in w / 2..w {
                step[y * w + x] = [0.8, 0.8, 0.8, 1.0];
            }
        }
        let out = apply_filter(&Filter::HighPass { radius: 2.0 }, &step, w, h);
        assert!(out[8 * w + w / 2][0] > grey && out[8 * w + w / 2 - 1][0] < grey);
        // Emboss lights one side of the edge and shades the other; the angle flips them.
        let right = apply_filter(
            &Filter::Emboss {
                angle: 0.0,
                depth: 1.0,
            },
            &step,
            w,
            h,
        );
        let left = apply_filter(
            &Filter::Emboss {
                angle: 180.0,
                depth: 1.0,
            },
            &step,
            w,
            h,
        );
        assert!(right[8 * w + w / 2][0] > grey && left[8 * w + w / 2][0] < grey);
        // Transparent pixels stay as they are.
        let mut hole = flat.clone();
        hole[5 * w + 5] = [0.0; 4];
        let out = apply_filter(&Filter::HighPass { radius: 2.0 }, &hole, w, h);
        assert_eq!(out[5 * w + 5], [0.0; 4]);
    }

    #[test]
    fn distortions_leave_what_they_should_and_move_the_rest() {
        let (w, h) = (40, 40);
        let src = ramp(w, h);
        // Twirl and spherize change nothing outside their circle.
        let twirl = Filter::Twirl {
            angle: 200.0,
            extent: 0.5,
            cx: 0.5,
            cy: 0.5,
        };
        let sph = Filter::Spherize {
            amount: 0.9,
            extent: 0.5,
            cx: 0.5,
            cy: 0.5,
        };
        for f in [twirl, sph] {
            let out = apply_filter(&f, &src, w, h);
            assert_eq!(out[0], src[0]);
            assert_eq!(out[w - 1], src[w - 1]);
            assert_eq!(out[39 * w + 20], src[39 * w + 20]);
            assert!(
                (0..w * h).any(|i| out[i] != src[i]),
                "{f:?} changes something"
            );
        }
        // A ripple on rows moves pixels sideways only: the column position of a row shifts, but
        // the colours still come from the same row of this ramp, which varies only with x.
        let r = Filter::Ripple {
            amplitude: 5.0,
            wavelength: 20.0,
            phase: 0.0,
            axis: 1,
        };
        let out = apply_filter(&r, &src, w, h);
        let moved = (0..w * h)
            .filter(|&i| (out[i][0] - src[i][0]).abs() > 1e-3)
            .count();
        assert!(moved > w * h / 4, "{moved}");
        assert!(out[20 * w + 10][0] != src[20 * w + 10][0]);
        // A spherize with the pinch/bulge both ways differs.
        let pinch = apply_filter(
            &Filter::Spherize {
                amount: -0.9,
                extent: 0.5,
                cx: 0.5,
                cy: 0.5,
            },
            &src,
            w,
            h,
        );
        let bulge = apply_filter(&sph, &src, w, h);
        assert_ne!(pinch[20 * w + 14], bulge[20 * w + 14]);
        // The centre of a bulge is magnified: the pixel left of the centre reads nearer to it.
        assert!(bulge[20 * w + 14][0] > src[20 * w + 14][0]);
    }

    #[test]
    fn applying_a_filter_to_deep_and_float_images_keeps_their_precision() {
        use nvp_core::{Depth, LayerId, StrokeRecorder, TiledImage};
        let blur = Filter::GaussianBlur { radius: 2.0 };
        for depth in [Depth::U16, Depth::F32] {
            let mut img = TiledImage::new(24, 24);
            img.set_depth(depth);
            for y in 0..24 {
                for x in 0..24 {
                    // A bright dot far above white on float, a faint 16-bit step on U16.
                    let v = if (x, y) == (12, 12) { 40.0 } else { 0.0 };
                    match depth {
                        Depth::F32 => img.set_pixel_f32(x, y, [v, v, v, 1.0]),
                        _ => img.set_pixel16(
                            x,
                            y,
                            [if v > 0.0 { 40000 } else { 100 }, 100, 100, 65535],
                        ),
                    }
                }
            }
            let mut rec = StrokeRecorder::new(LayerId(1));
            filter_pixels(&mut img, &mut rec, &blur, None);
            assert!(rec.finish(&img).is_some(), "{depth:?}");
            let (c, n) = (img.pixel_f32(12, 12), img.pixel_f32(13, 12));
            assert!(c[0] < img.pixel_f32(0, 0)[0] + 40.0, "spread out");
            assert!(n[0] > 0.0 && n[0] < c[0], "{depth:?}: neighbours got some");
            if depth == Depth::F32 {
                assert!(c[0] > 1.5, "above white survives the blur: {}", c[0]);
            } else {
                // Not rounded to 8-bit steps: some pixel has a non-zero low byte.
                let lows = (0..24u32).any(|x| img.pixel16(x, 12)[0] & 0xFF != 0);
                assert!(lows, "16-bit detail kept");
            }
        }
    }

    fn flat(w: usize, h: usize, px: Px) -> Vec<Px> {
        vec![px; w * h]
    }

    fn close(a: Px, b: Px, tol: f32) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= tol)
    }

    fn glow(opacity: f32, size: f32, spread: f32) -> Filter {
        Filter::OuterGlow {
            color: [1.0, 1.0, 0.0],
            opacity,
            size,
            spread,
        }
    }

    #[test]
    fn gradients_patterns_satin_and_bevel_behave() {
        let (w, h) = (60, 40);
        let img: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if (10..50).contains(&x) && (8..32).contains(&y) {
                    [0.5, 0.5, 0.5, 1.0]
                } else {
                    [0.0; 4]
                }
            })
            .collect();
        // Gradient across the whole canvas: black on the left, white on the right, only on the shape.
        let g = Filter::GradientOverlay {
            from: [0.0; 3],
            to: [1.0; 3],
            opacity: 1.0,
            angle: 0.0,
            bounds: [0.0; 4],
        };
        let out = apply_filter(&g, &img, w, h);
        assert!(out[20 * w + 11][0] < out[20 * w + 48][0]);
        assert_eq!(out[0], img[0], "nothing outside the shape");
        // With bounds around the shape the ends reach black and white.
        let g2 = Filter::GradientOverlay {
            from: [0.0; 3],
            to: [1.0; 3],
            opacity: 1.0,
            angle: 0.0,
            bounds: [10.0, 8.0, 50.0, 32.0],
        };
        let out = apply_filter(&g2, &img, w, h);
        assert!(out[20 * w + 10][0] < 0.01 && out[20 * w + 49][0] > 0.9);
        // Stripes give two different colours, a zero opacity does nothing.
        let p = Filter::PatternOverlay {
            kind: 0,
            scale: 8.0,
            angle: 0.0,
            opacity: 1.0,
            color_a: [0.0; 3],
            color_b: [1.0; 3],
        };
        let out = apply_filter(&p, &img, w, h);
        let row: Vec<f32> = (12..28).map(|x| out[20 * w + x][0]).collect();
        let (lo, hi) = row
            .iter()
            .fold((1.0f32, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(lo < 0.05 && hi > 0.9, "both stripe colours show: {lo} {hi}");
        // Satin shades the inside; the middle of a big flat shape stays nearly unshaded.
        let satin = Filter::Satin {
            color: [0.0; 3],
            opacity: 1.0,
            size: 2.0,
            spread: 0.5,
            dx: 4.0,
            dy: 0.0,
        };
        let out = apply_filter(&satin, &img, w, h);
        assert!(out[20 * w + 12][0] < 0.5, "shaded near the edge");
        assert!(
            (out[20 * w + 30][0] - 0.5).abs() < 0.01,
            "untouched in the middle"
        );
        // Bevel: light on the edge facing the light, shadow on the opposite one.
        let bevel = Filter::Bevel {
            highlight: [1.0; 3],
            shadow: [0.0; 3],
            highlight_opacity: 1.0,
            shadow_opacity: 1.0,
            size: 2.0,
            depth: 2.0,
            dx: 3.0,
            dy: 0.0,
        };
        let out = apply_filter(&bevel, &img, w, h);
        assert!(out[20 * w + 10][0] > 0.5, "lit on the left edge");
        assert!(out[20 * w + 49][0] < 0.5, "shaded on the right edge");
        assert!((out[20 * w + 30][0] - 0.5).abs() < 1e-4, "flat middle");
    }

    #[test]
    fn shadows_inner_shades_overlays_and_strokes_follow_the_shape() {
        let (w, h) = (41, 41);
        let mut img = flat(w, h, [0.0; 4]);
        for y in 15..26 {
            for x in 15..26 {
                img[y * w + x] = [0.1, 0.2, 0.9, 1.0];
            }
        }
        // Drop shadow: shifted down-right, behind the shape, nothing on the far side.
        let shadow = Filter::DropShadow {
            color: [0.0, 0.0, 0.0],
            opacity: 1.0,
            size: 1.5,
            spread: 0.0,
            dx: 6.0,
            dy: 6.0,
        };
        let out = apply_filter(&shadow, &img, w, h);
        assert!(close(out[20 * w + 20], [0.1, 0.2, 0.9, 1.0], 1e-6));
        assert!(out[29 * w + 29][3] > 0.5, "shadow below-right");
        assert!(out[12 * w + 12][3] < 1e-3, "none above-left");
        // Inner shade: the edge is darker than the middle, outside is untouched, alpha kept.
        let inner = Filter::InnerShade {
            color: [0.0, 0.0, 0.0],
            opacity: 1.0,
            size: 2.0,
            choke: 0.0,
            dx: 0.0,
            dy: 0.0,
        };
        let out = apply_filter(&inner, &img, w, h);
        assert!(
            out[20 * w + 15][2] < out[20 * w + 20][2],
            "edge darker than the middle"
        );
        assert_eq!(out[0], img[0]);
        assert_eq!(out[20 * w + 15][3], 1.0);
        // Colour overlay mixes the colour in where there is something.
        let over = Filter::ColorOverlay {
            color: [1.0, 0.0, 0.0],
            opacity: 1.0,
        };
        let out = apply_filter(&over, &img, w, h);
        assert!(close(out[20 * w + 20], [1.0, 0.0, 0.0, 1.0], 1e-5));
        assert_eq!(out[0], img[0]);
        // Stroke: outside adds a ring behind, inside paints the rim, centre does both.
        let ring = |position| Filter::Stroke {
            color: [1.0, 1.0, 1.0],
            opacity: 1.0,
            width: 3.0,
            position,
        };
        let outside = apply_filter(&ring(0), &img, w, h);
        assert!(outside[20 * w + 13][3] > 0.99, "ring just outside");
        assert!(outside[20 * w + 10][3] < 1e-6, "not beyond the width");
        assert!(
            close(outside[20 * w + 20], img[20 * w + 20], 1e-6),
            "inside untouched"
        );
        let inside = apply_filter(&ring(1), &img, w, h);
        assert!(inside[20 * w + 16][0] > 0.9, "rim painted");
        assert!(
            close(inside[20 * w + 20], img[20 * w + 20], 1e-6),
            "middle untouched"
        );
        assert!(inside[20 * w + 13][3] == 0.0, "nothing outside");
        let centre = apply_filter(&ring(2), &img, w, h);
        assert!(centre[20 * w + 14][3] > 0.99 && centre[20 * w + 15][0] > 0.9);
        // Zero opacity or width do nothing.
        for f in [
            Filter::ColorOverlay {
                color: [1.0; 3],
                opacity: 0.0,
            },
            Filter::Stroke {
                color: [1.0; 3],
                opacity: 1.0,
                width: 0.0,
                position: 0,
            },
        ] {
            assert_eq!(apply_filter(&f, &img, w, h), img);
        }
    }

    #[test]
    fn an_outer_glow_lies_behind_the_shape_and_fades_with_distance() {
        let (w, h) = (41, 41);
        let mut img = flat(w, h, [0.0; 4]);
        for y in 18..23 {
            for x in 18..23 {
                img[y * w + x] = [0.1, 0.2, 0.9, 1.0];
            }
        }
        let out = apply_filter(&glow(1.0, 3.0, 0.0), &img, w, h);
        // The shape itself is untouched.
        assert!(close(out[20 * w + 20], [0.1, 0.2, 0.9, 1.0], 1e-6));
        // Next to it there is yellow glow, weaker further away, and nothing far away.
        let near = out[20 * w + 23];
        let far = out[20 * w + 27];
        assert!(near[3] > far[3] && far[3] > 0.0, "{near:?} {far:?}");
        assert!(close(
            [near[0], near[1], near[2], 0.0],
            [1.0, 1.0, 0.0, 0.0],
            1e-4
        ));
        assert!(out[0][3] < 1e-4);
        // More spread makes it denser; zero opacity or size does nothing.
        let denser = apply_filter(&glow(1.0, 3.0, 1.0), &img, w, h);
        assert!(denser[20 * w + 27][3] > far[3]);
        assert_eq!(apply_filter(&glow(0.0, 3.0, 0.5), &img, w, h), img);
        assert_eq!(apply_filter(&glow(1.0, 0.0, 0.5), &img, w, h), img);
    }

    #[test]
    fn blur_keeps_flat_images_flat_and_spreads_a_dot_symmetrically() {
        let (w, h) = (31, 31);
        let flat_img = flat(w, h, [0.2, 0.5, 0.8, 1.0]);
        let blurred = apply_filter(&Filter::GaussianBlur { radius: 2.5 }, &flat_img, w, h);
        assert!(
            blurred
                .iter()
                .all(|p| close(*p, [0.2, 0.5, 0.8, 1.0], 1e-5)),
            "edge clamping keeps flat flat"
        );

        let mut dot = flat(w, h, [0.0, 0.0, 0.0, 1.0]);
        dot[15 * w + 15] = [1.0, 1.0, 1.0, 1.0];
        let b = apply_filter(&Filter::GaussianBlur { radius: 2.0 }, &dot, w, h);
        let at = |x: usize, y: usize| b[y * w + x][0];
        assert!((at(13, 15) - at(17, 15)).abs() < 1e-6 && (at(15, 13) - at(15, 17)).abs() < 1e-6);
        assert!(at(15, 15) > at(14, 15) && at(14, 15) > at(12, 15));
        let total: f32 = b.iter().map(|p| p[0]).sum();
        assert!((total - 1.0).abs() < 1e-4, "light is conserved: {total}");
    }

    #[test]
    fn blur_treats_transparency_correctly() {
        // Left half opaque red, right half transparent: the blurred edge must stay RED with
        // partial alpha, not turn dark.
        let (w, h) = (40, 5);
        let img: Vec<Px> = (0..w * h)
            .map(|i| {
                if i % w < 20 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0; 4]
                }
            })
            .collect();
        let b = apply_filter(&Filter::GaussianBlur { radius: 3.0 }, &img, w, h);
        let edge = b[2 * w + 20];
        assert!(edge[3] > 0.2 && edge[3] < 0.8, "partial alpha: {edge:?}");
        assert!(
            close([edge[0], edge[1], edge[2], 0.0], [1.0, 0.0, 0.0, 0.0], 1e-4),
            "colour stays red: {edge:?}"
        );
    }

    #[test]
    fn zero_radius_and_zero_length_do_nothing() {
        let img: Vec<Px> = (0..20).map(|i| [i as f32 / 20.0, 0.3, 0.6, 0.9]).collect();
        assert_eq!(
            apply_filter(&Filter::GaussianBlur { radius: 0.0 }, &img, 5, 4),
            img
        );
        assert_eq!(
            apply_filter(
                &Filter::MotionBlur {
                    length: 0.0,
                    angle: 33.0
                },
                &img,
                5,
                4
            ),
            img
        );
        assert_eq!(apply_filter(&Filter::Pixelate { size: 1 }, &img, 5, 4), img);
        assert!(
            apply_filter(
                &Filter::AddNoise {
                    amount: 0.0,
                    monochrome: true,
                    seed: 5
                },
                &img,
                5,
                4
            )
            .iter()
            .zip(&img)
            .all(|(a, b)| close(*a, *b, 1e-5))
        );
        assert!(
            apply_filter(
                &Filter::Vignette {
                    amount: 0.0,
                    radius: 0.5,
                    softness: 0.5
                },
                &img,
                5,
                4
            )
            .iter()
            .zip(&img)
            .all(|(a, b)| close(*a, *b, 1e-6))
        );
    }

    #[test]
    fn motion_blur_only_smears_along_its_direction() {
        let (w, h) = (41, 41);
        let mut dot = flat(w, h, [0.0, 0.0, 0.0, 1.0]);
        dot[20 * w + 20] = [1.0, 1.0, 1.0, 1.0];
        let horizontal = apply_filter(
            &Filter::MotionBlur {
                length: 9.0,
                angle: 0.0,
            },
            &dot,
            w,
            h,
        );
        let row: f32 = (0..w).map(|x| horizontal[20 * w + x][0]).sum();
        assert!((row - 1.0).abs() < 1e-4, "all light stays on the row");
        assert!(horizontal[20 * w + 16][0] > 0.05 && horizontal[20 * w + 24][0] > 0.05);
        assert_eq!(
            horizontal[19 * w + 20][0],
            0.0,
            "nothing leaks to other rows"
        );
        let vertical = apply_filter(
            &Filter::MotionBlur {
                length: 9.0,
                angle: 90.0,
            },
            &dot,
            w,
            h,
        );
        assert!(vertical[16 * w + 20][0] > 0.05 && vertical[20 * w + 16][0] < 1e-6);
    }

    #[test]
    fn unsharp_mask_leaves_flat_areas_and_exaggerates_edges() {
        let (w, h) = (30, 3);
        let flat_img = flat(w, h, [0.3, 0.3, 0.3, 1.0]);
        let s = apply_filter(
            &Filter::UnsharpMask {
                radius: 2.0,
                amount: 2.0,
            },
            &flat_img,
            w,
            h,
        );
        assert!(s.iter().all(|p| close(*p, [0.3, 0.3, 0.3, 1.0], 1e-4)));

        let edge: Vec<Px> = (0..w * h)
            .map(|i| {
                if i % w < 15 {
                    [0.2, 0.2, 0.2, 1.0]
                } else {
                    [0.6, 0.6, 0.6, 1.0]
                }
            })
            .collect();
        let s = apply_filter(
            &Filter::UnsharpMask {
                radius: 2.0,
                amount: 1.5,
            },
            &edge,
            w,
            h,
        );
        assert!(
            s[w + 15][0] > 0.6,
            "brighter than the bright side next to the edge: {}",
            s[w + 15][0]
        );
        assert!(
            s[w + 14][0] < 0.2,
            "darker than the dark side next to the edge: {}",
            s[w + 14][0]
        );
        assert_eq!(s[w + 15][3], 1.0, "alpha is untouched");
    }

    #[test]
    fn noise_is_deterministic_seeded_and_keeps_the_average() {
        let (w, h) = (64, 64);
        let grey = flat(
            w,
            h,
            [srgb_to_linear(0.5); 3]
                .iter()
                .copied()
                .chain([1.0])
                .collect::<Vec<_>>()
                .try_into()
                .unwrap(),
        );
        let f = Filter::AddNoise {
            amount: 0.4,
            monochrome: true,
            seed: 3,
        };
        let a = apply_filter(&f, &grey, w, h);
        assert_eq!(a, apply_filter(&f, &grey, w, h), "same input, same output");
        let b = apply_filter(
            &Filter::AddNoise {
                amount: 0.4,
                monochrome: true,
                seed: 4,
            },
            &grey,
            w,
            h,
        );
        assert_ne!(a, b, "another seed gives other noise");
        assert!(
            a.iter().all(|p| p[0] == p[1] && p[1] == p[2]),
            "monochrome noise is grey"
        );
        let colour = apply_filter(
            &Filter::AddNoise {
                amount: 0.4,
                monochrome: false,
                seed: 3,
            },
            &grey,
            w,
            h,
        );
        assert!(
            colour.iter().any(|p| p[0] != p[1]),
            "colour noise differs per channel"
        );
        let mean: f32 = a.iter().map(|p| linear_to_srgb(p[0])).sum::<f32>() / (w * h) as f32;
        assert!((mean - 0.5).abs() < 0.01, "mean stays at mid grey: {mean}");
        let spread = a
            .iter()
            .map(|p| linear_to_srgb(p[0]))
            .fold((1.0f32, 0.0f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
        assert!(
            spread.0 < 0.33 && spread.1 > 0.67,
            "amount 0.4 swings about +-0.2: {spread:?}"
        );
    }

    #[test]
    fn pixelate_makes_uniform_blocks_with_the_average_colour() {
        let (w, h) = (10, 7); // blocks of 4 leave partial blocks at the right and bottom
        let img: Vec<Px> = (0..w * h)
            .map(|i| [(i % w) as f32 / 10.0, (i / w) as f32 / 10.0, 0.0, 1.0])
            .collect();
        let p = apply_filter(&Filter::Pixelate { size: 4 }, &img, w, h);
        for by in (0..h).step_by(4) {
            for bx in (0..w).step_by(4) {
                let first = p[by * w + bx];
                for y in by..(by + 4).min(h) {
                    for x in bx..(bx + 4).min(w) {
                        assert_eq!(p[y * w + x], first, "block ({bx},{by}) is uniform");
                    }
                }
            }
        }
        // First block: x in 0..4 -> mean 0.15, y in 0..4 -> mean 0.15.
        assert!(close(p[0], [0.15, 0.15, 0.0, 1.0], 1e-5), "{:?}", p[0]);
        // The partial block at the right edge (x 8..10) averages only the pixels it has.
        assert!((p[8][0] - 0.85).abs() < 1e-5, "{:?}", p[8]);
    }

    #[test]
    fn vignette_darkens_corners_not_the_centre_and_can_lighten() {
        let (w, h) = (41, 41);
        let img = flat(w, h, [0.5, 0.5, 0.5, 1.0]);
        let dark = apply_filter(
            &Filter::Vignette {
                amount: -0.8,
                radius: 0.3,
                softness: 0.7,
            },
            &img,
            w,
            h,
        );
        assert_eq!(dark[20 * w + 20], [0.5, 0.5, 0.5, 1.0], "centre untouched");
        assert!(dark[0][0] < 0.2, "corner is dark: {}", dark[0][0]);
        assert!(
            dark[0] == dark[w - 1] && dark[0] == dark[(h - 1) * w] && dark[0] == dark[w * h - 1],
            "four-fold symmetric"
        );
        let light = apply_filter(
            &Filter::Vignette {
                amount: 0.8,
                radius: 0.3,
                softness: 0.7,
            },
            &img,
            w,
            h,
        );
        assert!(light[0][0] > 0.8 && light[0][0] <= 1.0);
        assert_eq!(dark[0][3], 1.0);
    }

    #[test]
    fn median_removes_specks_but_keeps_edges() {
        let (w, h) = (21, 21);
        let mut img = flat(w, h, [0.1, 0.1, 0.1, 1.0]);
        for y in 0..h {
            for x in 11..w {
                img[y * w + x] = [0.8, 0.8, 0.8, 1.0];
            }
        }
        img[5 * w + 4] = [1.0, 0.0, 0.0, 1.0]; // a speck in the dark half
        let out = apply_filter(&Filter::Median { radius: 1 }, &img, w, h);
        assert!(
            close(out[5 * w + 4], [0.1, 0.1, 0.1, 1.0], 1e-6),
            "speck gone"
        );
        assert!(
            close(out[10 * w + 10], [0.1, 0.1, 0.1, 1.0], 1e-6),
            "edge stays sharp"
        );
        assert!(close(out[10 * w + 11], [0.8, 0.8, 0.8, 1.0], 1e-6));
        // Colours never exceed their alpha, even where medians come from different pixels.
        let mut edge = flat(w, h, [0.0; 4]);
        edge[10 * w + 10] = [1.0, 0.0, 0.0, 0.5];
        edge[10 * w + 11] = [0.0, 1.0, 0.0, 0.5];
        edge[10 * w + 9] = [0.0, 0.0, 1.0, 0.5];
        for p in apply_filter(&Filter::Median { radius: 1 }, &edge, w, h) {
            assert!(p[..3].iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn dust_and_scratches_only_touch_pixels_far_from_the_median() {
        let (w, h) = (15, 15);
        let mut img = flat(w, h, [0.2, 0.2, 0.2, 1.0]);
        img[7 * w + 7] = [0.9, 0.9, 0.9, 1.0]; // dust
        img[3 * w + 3] = [0.25, 0.2, 0.2, 1.0]; // a faint change, below the threshold
        let f = Filter::DustScratches {
            radius: 1,
            threshold: 0.1,
        };
        let out = apply_filter(&f, &img, w, h);
        assert!(
            close(out[7 * w + 7], [0.2, 0.2, 0.2, 1.0], 1e-6),
            "dust gone"
        );
        assert_eq!(
            out[3 * w + 3],
            img[3 * w + 3],
            "faint pixel untouched bit for bit"
        );
        // With threshold 1 nothing is replaced.
        let none = apply_filter(
            &Filter::DustScratches {
                radius: 1,
                threshold: 1.0,
            },
            &img,
            w,
            h,
        );
        assert_eq!(none, img);
        // Radius 0 is the identity.
        assert!(
            Filter::DustScratches {
                radius: 0,
                threshold: 0.0
            }
            .is_identity()
        );
    }

    #[test]
    fn oil_paint_keeps_a_hard_edge_and_flattens_noise() {
        let (w, h) = (24, 24);
        let mut img = flat(w, h, [0.1, 0.1, 0.1, 1.0]);
        for y in 0..h {
            for x in 12..w {
                img[y * w + x] = [0.8, 0.8, 0.8, 1.0];
            }
        }
        let out = apply_filter(&Filter::OilPaint { radius: 3 }, &img, w, h);
        // Next to the edge each side keeps its own colour (the quiet quadrant wins).
        assert!(close(out[12 * w + 11], [0.1, 0.1, 0.1, 1.0], 1e-5));
        assert!(close(out[12 * w + 12], [0.8, 0.8, 0.8, 1.0], 1e-5));
        // Noise inside a flat area is averaged: the result varies less than the input.
        let mut noisy = flat(w, h, [0.4, 0.4, 0.4, 1.0]);
        for (i, p) in noisy.iter_mut().enumerate() {
            let v = 0.4 + 0.1 * (((i * 7919) % 13) as f32 / 13.0 - 0.5);
            *p = [v, v, v, 1.0];
        }
        let spread = |im: &[Px]| {
            let inside = (4..w - 4).flat_map(|x| (4..h - 4).map(move |y| im[y * w + x][0]));
            let (lo, hi) = inside.fold((1.0f32, 0.0f32), |a, v| (a.0.min(v), a.1.max(v)));
            hi - lo
        };
        let sm = apply_filter(&Filter::OilPaint { radius: 3 }, &noisy, w, h);
        assert!(
            spread(&sm) < spread(&noisy) * 0.95,
            "{} vs {}",
            spread(&sm),
            spread(&noisy)
        );
    }

    #[test]
    fn lens_blur_spreads_a_dot_into_an_even_disc() {
        let (w, h) = (41, 41);
        let mut dot = flat(w, h, [0.0, 0.0, 0.0, 1.0]);
        dot[20 * w + 20] = [1.0, 1.0, 1.0, 1.0];
        let out = apply_filter(&Filter::LensBlur { radius: 5.0 }, &dot, w, h);
        let lit: Vec<f32> = out.iter().map(|p| p[0]).filter(|v| *v > 1e-6).collect();
        assert!(
            lit.len() > 60 && lit.len() < 100,
            "a disc, not a square: {}",
            lit.len()
        );
        assert!(
            lit.iter().all(|v| (v - lit[0]).abs() < 1e-6),
            "flat inside the disc"
        );
        let total: f32 = out.iter().map(|p| p[0]).sum();
        assert!((total - 1.0).abs() < 1e-4, "no light gained or lost");
    }

    #[test]
    fn bloom_only_adds_light_around_bright_areas() {
        let (w, h) = (41, 41);
        let mut img = flat(w, h, [0.01, 0.01, 0.01, 1.0]);
        for y in 18..23 {
            for x in 18..23 {
                img[y * w + x] = [1.0, 1.0, 1.0, 1.0];
            }
        }
        let f = Filter::Bloom {
            threshold: 0.6,
            radius: 4.0,
            intensity: 1.0,
        };
        let out = apply_filter(&f, &img, w, h);
        assert!(
            out[20 * w + 14][0] > 0.05,
            "a glow next to the bright square"
        );
        assert!(out[0][0] < 0.011, "nothing far away");
        assert_eq!(out[20 * w + 20][0], 1.0, "the square stays white");
        // A threshold above everything lights nothing.
        let none = apply_filter(
            &Filter::Bloom {
                threshold: 1.0,
                radius: 4.0,
                intensity: 3.0,
            },
            &img,
            w,
            h,
        );
        assert!(
            none.iter()
                .zip(&img)
                .all(|(a, b)| a[0] <= b[0] + 1e-5 || b[0] >= 1.0)
        );
    }
}
