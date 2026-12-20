//! CPU reference of the effects library (`nvp_core::fxlib`). Slow and plain on purpose: the
//! GPU cases from 32 on in `filter.wgsl` are tested against it. Images are working values with
//! straight alpha (`crate::space`); positions are canvas points (pixel centres at
//! half-integers). The conventions are in the module comment of `nvp_core::fxlib`.

#![allow(clippy::needless_range_loop)]

use crate::filter::{bilinear, clamp_index, gaussian, pattern_value, premultiply, unpremultiply};
use crate::par::par_map;
use crate::space::SpaceExt;
use nvp_core::BlendSpace;
use nvp_core::filter::noise_unit;
use nvp_core::fxlib::{Fx, FxKind, fractal, half_extent, reveal, value_noise};
use nvp_core::particles::{Particle, simulate};

type Px = [f32; 4];

const TAU: f32 = std::f32::consts::TAU;

/// Displayed brightness (Rec. 709 weights on sRGB values) of a working pixel.
fn luma(p: Px, sp: BlendSpace) -> f32 {
    0.2126 * sp.enc(p[0]) + 0.7152 * sp.enc(p[1]) + 0.0722 * sp.enc(p[2])
}

/// A displayed (sRGB) colour as working values.
fn work(c: [f32; 3], sp: BlendSpace) -> [f32; 3] {
    c.map(|v| sp.dec(v))
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// `top` (working colour, alpha) laid over the straight pixel `p`.
fn over(top: [f32; 3], a: f32, p: Px) -> Px {
    let a = a.clamp(0.0, 1.0);
    let b = premultiply(p);
    unpremultiply([
        top[0] * a + b[0] * (1.0 - a),
        top[1] * a + b[1] * (1.0 - a),
        top[2] * a + b[2] * (1.0 - a),
        a + b[3] * (1.0 - a),
    ])
}

/// `p` with its alpha times `k`.
fn faded(p: Px, k: f32) -> Px {
    if k >= 1.0 {
        p
    } else if k <= 0.0 || p[3] <= 0.0 {
        [0.0; 4]
    } else {
        [p[0], p[1], p[2], p[3] * k]
    }
}

/// Bilinear sample of a premultiplied picture where taps outside it are transparent (pictures
/// that move in from outside).
fn bilinear_zero(pm: &[Px], w: usize, h: usize, fx: f32, fy: f32) -> Px {
    let (u, v) = (fx - 0.5, fy - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (tx, ty) = (u - x0, v - y0);
    let (xa, ya) = (x0 as i64, y0 as i64);
    let tap = |dx: i64, dy: i64| {
        let (x, y) = (xa + dx, ya + dy);
        if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
            [0.0; 4]
        } else {
            pm[y as usize * w + x as usize]
        }
    };
    let (p00, p10, p01, p11) = (tap(0, 0), tap(1, 0), tap(0, 1), tap(1, 1));
    std::array::from_fn(|c| {
        let top = p00[c] + (p10[c] - p00[c]) * tx;
        let bottom = p01[c] + (p11[c] - p01[c]) * tx;
        top + (bottom - top) * ty
    })
}

/// Map value of the clouds used by the brightness wipe and displace.
fn clouds(qx: f32, qy: f32, scale: f32, ev: f32, octaves: u32, seed: u32) -> f32 {
    fractal(qx / scale, qy / scale, ev, octaves, 0.5, 0, seed)
}

/// The colour of a pixel as hue (degrees), saturation and lightness (displayed values).
pub fn hsl(c: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (c[0], c[1], c[2]);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if d < 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let h = if mx == r {
        let v = (g - b) / d;
        60.0 * (v - 6.0 * (v / 6.0).floor())
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    [h, s.min(1.0), l]
}

/// Applies a library effect to `src` (`w` x `h`, the canvas), before opacity and mask.
pub fn apply_fx(fx: &Fx, src: &[Px], w: usize, h: usize, sp: BlendSpace) -> Vec<Px> {
    let (wf, hf) = (w as f32, h as f32);
    let g = |id: &str| fx.get(id);
    let p = g("progress");
    let at = |x: usize, y: usize| (x as f32 + 0.5, y as f32 + 0.5);
    let pm = || -> Vec<Px> { src.iter().map(|p| premultiply(*p)).collect() };
    match fx.kind {
        FxKind::Dissolve => {
            let (style, size, soft, seed) = (
                g("style") as u32,
                g("size"),
                g("softness"),
                g("seed") as u32,
            );
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let n = match style {
                    0 => noise_unit(qx.floor() as i32 as u32, qy.floor() as i32 as u32, 7, seed),
                    1 => noise_unit(
                        (qx / size).floor() as i32 as u32,
                        (qy / size).floor() as i32 as u32,
                        7,
                        seed,
                    ),
                    _ => value_noise(qx / size, qy / size, 7, seed),
                };
                faded(src[y * w + x], reveal(p, n, soft))
            })
        }
        FxKind::LinearWipe => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let e = half_extent(wf, hf, cs, sn);
            let feather = g("feather") / (2.0 * e);
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let u = (qx - wf / 2.0) * cs + (qy - hf / 2.0) * sn;
                faded(src[y * w + x], reveal(p, (u + e) / (2.0 * e), feather))
            })
        }
        FxKind::ShapeWipe => {
            let (cx, cy) = (g("center_x") * wf, g("center_y") * hf);
            let shape = g("shape") as u32;
            let m = move |dx: f32, dy: f32| match shape {
                1 => dx.abs().max(dy.abs()),
                2 => dx.abs() + dy.abs(),
                _ => (dx * dx + dy * dy).sqrt(),
            };
            let reach = m(-cx, -cy)
                .max(m(wf - cx, -cy))
                .max(m(-cx, hf - cy))
                .max(m(wf - cx, hf - cy))
                .max(1.0);
            let feather = g("feather") / reach;
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                faded(
                    src[y * w + x],
                    reveal(p, m(qx - cx, qy - cy) / reach, feather),
                )
            })
        }
        FxKind::ClockWipe => {
            let (cx, cy) = (g("center_x") * wf, g("center_y") * hf);
            let start = g("start_angle").to_radians();
            let (feather, reverse) = (g("feather") / 360.0, g("reverse") >= 0.5);
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let turn = ((qy - cy).atan2(qx - cx) - start) / TAU;
                let mut v = turn - turn.floor();
                if reverse {
                    v = 1.0 - v;
                }
                faded(src[y * w + x], reveal(p, v, feather))
            })
        }
        FxKind::Slide => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let d = (cs.abs() * wf + sn.abs() * hf) * g("distance") / 100.0 * (1.0 - p);
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                unpremultiply(bilinear_zero(&pm, w, h, qx + d * cs, qy + d * sn))
            })
        }
        FxKind::ZoomIn => {
            let (cx, cy) = (g("center_x") * wf, g("center_y") * hf);
            let s = g("start_scale") + (1.0 - g("start_scale")) * p;
            let fade = if g("fade") >= 0.5 { p } else { 1.0 };
            if s.abs() < 1e-4 {
                return vec![[0.0; 4]; w * h];
            }
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let v = bilinear_zero(&pm, w, h, cx + (qx - cx) / s, cy + (qy - cy) / s);
                faded(unpremultiply(v), fade)
            })
        }
        FxKind::BlurDissolve => {
            let sigma = (1.0 - p) * g("radius");
            let blurred = if sigma > 0.0 {
                gaussian(src, w, h, sigma)
            } else {
                src.to_vec()
            };
            blurred.into_iter().map(|v| faded(v, p)).collect()
        }
        FxKind::LumaWipe => {
            let source = g("source") as u32;
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let e = half_extent(wf, hf, cs, sn);
            let half_diag = (wf * wf + hf * hf).sqrt() / 2.0;
            let (soft, invert, scale, seed) = (
                g("softness"),
                g("invert") >= 0.5,
                g("scale"),
                g("seed") as u32,
            );
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let s = src[y * w + x];
                let mut v = match source {
                    0 => luma(s, sp),
                    1 => ((qx - wf / 2.0) * cs + (qy - hf / 2.0) * sn + e) / (2.0 * e),
                    2 => ((qx - wf / 2.0).hypot(qy - hf / 2.0) / half_diag).min(1.0),
                    _ => clouds(qx, qy, scale, 0.0, 4, seed),
                };
                if invert {
                    v = 1.0 - v;
                }
                faded(s, reveal(p, v, soft))
            })
        }
        FxKind::FoldAway => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let e = half_extent(wf, hf, cs, sn);
            let line = -e + 2.0 * e * p;
            let (shade, back, amount) = (g("shade"), fx.colour("back"), g("back_opacity"));
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let u = (qx - wf / 2.0) * cs + (qy - hf / 2.0) * sn;
                if u >= line {
                    return [0.0; 4];
                }
                let flat = pm[y * w + x];
                let k = 2.0 * (line - u);
                let flap = bilinear_zero(&pm, w, h, qx + k * cs, qy + k * sn);
                if flap[3] <= 0.0 {
                    return unpremultiply(flat);
                }
                let f = unpremultiply(flap);
                let shown = [sp.enc(f[0]), sp.enc(f[1]), sp.enc(f[2])];
                let lit = 1.0 - shade * 0.6 * (1.0 - ((line - u) / (0.3 * e)).clamp(0.0, 1.0));
                let c = mix3(shown, back, amount).map(|v| sp.dec((v * lit).clamp(0.0, 1.0)));
                let a = flap[3];
                unpremultiply([
                    c[0] * a + flat[0] * (1.0 - a),
                    c[1] * a + flat[1] * (1.0 - a),
                    c[2] * a + flat[2] * (1.0 - a),
                    a + flat[3] * (1.0 - a),
                ])
            })
        }
        FxKind::Ramp => {
            let (sx, sy) = (g("start_x") * wf, g("start_y") * hf);
            let (ex, ey) = (g("end_x") * wf, g("end_y") * hf);
            let radial = g("shape") as u32 == 1;
            let (a, b, op) = (
                fx.colour("start_color"),
                fx.colour("end_color"),
                g("opacity"),
            );
            let (dx, dy) = (ex - sx, ey - sy);
            let len2 = (dx * dx + dy * dy).max(1e-6);
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let t = if radial {
                    (qx - sx).hypot(qy - sy) / len2.sqrt().max(1e-3)
                } else {
                    ((qx - sx) * dx + (qy - sy) * dy) / len2
                };
                over(work(mix3(a, b, t.clamp(0.0, 1.0)), sp), op, src[y * w + x])
            })
        }
        FxKind::FourColour => {
            let pts: [(f32, f32, [f32; 3]); 4] = std::array::from_fn(|i| {
                let n = i + 1;
                (
                    g(&format!("x{n}")) * wf,
                    g(&format!("y{n}")) * hf,
                    fx.colour(&format!("color{n}")),
                )
            });
            let (blend, op) = (g("blend"), g("opacity"));
            let diag = (wf * wf + hf * hf).sqrt().max(1.0);
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let mut acc = [0.0f32; 3];
                let mut sum = 0.0f32;
                for (px, py, c) in pts {
                    let d = ((qx - px).hypot(qy - py) / diag).max(1e-6);
                    let wt = 1.0 / (d.powf(blend) + 1e-6);
                    for i in 0..3 {
                        acc[i] += wt * c[i];
                    }
                    sum += wt;
                }
                over(work(acc.map(|v| v / sum), sp), op, src[y * w + x])
            })
        }
        FxKind::Checkerboard => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let (size, ox, oy) = (g("size"), g("offset_x"), g("offset_y"));
            let (a, b, op) = (fx.colour("color_a"), fx.colour("color_b"), g("opacity"));
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let v = pattern_value(1, 2.0 * size, cs, sn, qx - ox, qy - oy);
                over(work(mix3(a, b, v), sp), op, src[y * w + x])
            })
        }
        FxKind::Grid => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let (size, lw, ox, oy) = (g("size"), g("width"), g("offset_x"), g("offset_y"));
            let (lc, la) = (work(fx.colour("line_color"), sp), g("line_opacity"));
            let (bc, ba) = (work(fx.colour("background"), sp), g("background_opacity"));
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let (px, py) = (qx - ox, qy - oy);
                let (u, v) = (px * cs + py * sn, -px * sn + py * cs);
                let dist = |t: f32| {
                    let f = t / size + 0.5;
                    (f - f.floor() - 0.5).abs() * size
                };
                let cov = if lw > 0.0 {
                    (lw / 2.0 + 0.5 - dist(u))
                        .clamp(0.0, 1.0)
                        .max((lw / 2.0 + 0.5 - dist(v)).clamp(0.0, 1.0))
                } else {
                    0.0
                };
                let l = cov * la;
                let gl_a = l + ba * (1.0 - l);
                if gl_a <= 0.0 {
                    return src[y * w + x];
                }
                let c: [f32; 3] =
                    std::array::from_fn(|i| (lc[i] * l + bc[i] * ba * (1.0 - l)) / gl_a);
                over(c, gl_a, src[y * w + x])
            })
        }
        FxKind::FractalNoise => {
            let ev = g("evolution") + g("speed") * g("clock");
            let (scale, oct, rough) = (g("scale"), g("detail") as u32, g("roughness"));
            let (contrast, bright, style, seed) = (
                g("contrast"),
                g("brightness"),
                g("style") as u32,
                g("seed") as u32,
            );
            let (a, b, op) = (fx.colour("color_a"), fx.colour("color_b"), g("opacity"));
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let v = fractal(qx / scale, qy / scale, ev, oct, rough, style, seed);
                let v = ((v - 0.5) * contrast + 0.5 + bright).clamp(0.0, 1.0);
                over(work(mix3(a, b, v), sp), op, src[y * w + x])
            })
        }
        FxKind::Cells => {
            let ev = g("evolution") + g("speed") * g("clock");
            let (scale, style, seed) = (g("scale"), g("style") as u32, g("seed") as u32);
            let (a, b, op) = (fx.colour("color_a"), fx.colour("color_b"), g("opacity"));
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let v = cells(qx / scale, qy / scale, ev, style, scale, seed);
                over(work(mix3(a, b, v), sp), op, src[y * w + x])
            })
        }
        FxKind::Rays => {
            let stripes = g("style") as u32 == 1;
            let (cx, cy) = (g("center_x") * wf, g("center_y") * hf);
            let (count, width, soft) = (g("count"), g("width"), g("softness").max(1e-3));
            let turn = (g("rotation") + g("speed") * g("clock")) / 360.0;
            let (sn, cs) = g("rotation").to_radians().sin_cos();
            let period = 2.0 * half_extent(wf, hf, cs, sn) / count;
            let roll = g("speed") * g("clock") / 360.0;
            let (c, op) = (work(fx.colour("color"), sp), g("opacity"));
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let f = if stripes {
                    let u = qx * cs + qy * sn;
                    u / period - roll
                } else {
                    ((qy - cy).atan2(qx - cx) / TAU - turn) * count
                };
                let f = f - f.floor();
                let dist = (2.0 * f - 1.0).abs();
                let k = ((width - dist) / soft + 0.5).clamp(0.0, 1.0);
                over(c, k * op, src[y * w + x])
            })
        }
        FxKind::ChromaKey => {
            let key = fx.colour("key");
            let (tol, soft, spill) = (g("tolerance"), g("softness").max(1e-4), g("spill"));
            let (kb, kr) = cbcr(key);
            let main = if key[0] >= key[1] && key[0] >= key[2] {
                0
            } else if key[1] >= key[2] {
                1
            } else {
                2
            };
            src.iter()
                .map(|&s| {
                    if s[3] <= 0.0 {
                        return s;
                    }
                    let mut e = [sp.enc(s[0]), sp.enc(s[1]), sp.enc(s[2])];
                    let (cb, cr) = cbcr(e);
                    let d = (cb - kb).hypot(cr - kr);
                    let k = ((d - tol) / soft).clamp(0.0, 1.0);
                    let (o1, o2) = ((main + 1) % 3, (main + 2) % 3);
                    let m = (e[o1] + e[o2]) / 2.0;
                    e[main] -= spill * (e[main] - m).max(0.0);
                    [sp.dec(e[0]), sp.dec(e[1]), sp.dec(e[2]), s[3] * k]
                })
                .collect()
        }
        FxKind::LumaKey => {
            let (thr, soft, dark) = (g("threshold"), g("softness").max(1e-4), g("keep") >= 0.5);
            src.iter()
                .map(|&s| {
                    let l = luma(s, sp);
                    let k = if dark {
                        (thr - l) / soft + 0.5
                    } else {
                        (l - thr) / soft + 0.5
                    };
                    faded(s, k.clamp(0.0, 1.0))
                })
                .collect()
        }
        FxKind::ColourRangeKey => {
            let key = hsl(fx.colour("color"));
            let (ht, st, lt) = (
                g("hue").max(1e-4),
                g("saturation").max(1e-4),
                g("lightness").max(1e-4),
            );
            let (soft, invert) = (g("softness").max(1e-4), g("invert") >= 0.5);
            src.iter()
                .map(|&s| {
                    let c = hsl([sp.enc(s[0]), sp.enc(s[1]), sp.enc(s[2])]);
                    let mut dh = (c[0] - key[0]).abs();
                    dh = dh.min(360.0 - dh);
                    if c[1] < 1e-4 || key[1] < 1e-4 {
                        dh = 0.0;
                    }
                    let m = (dh / ht)
                        .max((c[1] - key[1]).abs() / st)
                        .max((c[2] - key[2]).abs() / lt);
                    let mut k = ((m - 1.0) / soft).clamp(0.0, 1.0);
                    if invert {
                        k = 1.0 - k;
                    }
                    faded(s, k)
                })
                .collect()
        }
        FxKind::MatteChoke => {
            let blurred = gaussian(src, w, h, g("softness"));
            let choke = g("choke");
            let (c, wd) = (0.5 + 0.45 * choke, 1.0 - 0.9 * choke.abs());
            src.iter()
                .zip(&blurred)
                .map(|(&s, &b)| {
                    let a = ((b[3] - c) / wd + 0.5).clamp(0.0, 1.0);
                    if a <= 0.0 {
                        return [0.0; 4];
                    }
                    let rgb = if s[3] > 0.0 { s } else { b };
                    [rgb[0], rgb[1], rgb[2], a]
                })
                .collect()
        }
        FxKind::Displace => {
            let (ax, ay) = (g("amount_x"), g("amount_y"));
            let from_picture = g("source") as u32 == 0;
            let ev = g("evolution") + g("speed") * g("clock");
            let (scale, seed) = (g("scale"), g("seed") as u32);
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let m = if from_picture {
                    luma(src[y * w + x], sp)
                } else {
                    clouds(qx, qy, scale, ev, 3, seed)
                };
                let k = 2.0 * m - 1.0;
                unpremultiply(bilinear(&pm, w, h, qx + k * ax, qy + k * ay))
            })
        }
        FxKind::WaveWarp => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let (amp, len) = (g("amplitude"), g("wavelength").max(1.0));
            let ph = g("phase") / 360.0 - g("speed") * g("clock");
            let shape = g("shape") as u32;
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let f = (qx * cs + qy * sn) / len + ph;
                let f = f - f.floor();
                let wv = wave(f, shape);
                unpremultiply(bilinear(&pm, w, h, qx - sn * amp * wv, qy + cs * amp * wv))
            })
        }
        FxKind::RgbSplit => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let amount = g("amount");
            let radial = g("mode") as u32 == 1;
            let (cx, cy) = (g("center_x") * wf, g("center_y") * hf);
            let half_diag = ((wf * wf + hf * hf).sqrt() / 2.0).max(1.0);
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let (ox, oy) = if radial {
                    (
                        (qx - cx) / half_diag * amount,
                        (qy - cy) / half_diag * amount,
                    )
                } else {
                    (cs * amount, sn * amount)
                };
                let r = bilinear(&pm, w, h, qx + ox, qy + oy);
                let gg = pm[y * w + x];
                let b = bilinear(&pm, w, h, qx - ox, qy - oy);
                unpremultiply([r[0], gg[1], b[2], r[3].max(gg[3]).max(b[3])])
            })
        }
        FxKind::Scanlines => {
            let (spacing, thick, dark) = (g("spacing"), g("thickness"), g("darkness"));
            let (curve, vig, flick) = (g("curvature"), g("vignette"), g("flicker"));
            let roll = g("roll") * g("clock");
            let frame = (g("clock") * 24.0).floor() as i32 as u32;
            let fl = 1.0 - flick * 0.3 * noise_unit(frame, 0, 31, 0);
            let (hw, hh) = (wf / 2.0, hf / 2.0);
            let pm = pm();
            par_map(w, h, |x, y| {
                let (qx, qy) = at(x, y);
                let (nx, ny) = ((qx - hw) / hw, (qy - hh) / hh);
                let r2 = nx * nx + ny * ny;
                let k = 1.0 + curve * 0.25 * r2;
                let (sx, sy) = (hw + nx * k * hw, hh + ny * k * hh);
                let s = unpremultiply(bilinear_zero(&pm, w, h, sx, sy));
                if s[3] <= 0.0 {
                    return [0.0; 4];
                }
                let f = (sy + roll) / spacing;
                let f = f - f.floor();
                let wl = (((2.0 * f - 1.0).abs() - 1.0 + thick) * 5.0).clamp(0.0, 1.0);
                let factor = (1.0 - dark * wl) * (1.0 - vig * (r2 * 0.5).clamp(0.0, 1.0)) * fl;
                [
                    sp.dec((sp.enc(s[0]) * factor).clamp(0.0, 1.0)),
                    sp.dec((sp.enc(s[1]) * factor).clamp(0.0, 1.0)),
                    sp.dec((sp.enc(s[2]) * factor).clamp(0.0, 1.0)),
                    s[3],
                ]
            })
        }
        FxKind::Halftone => {
            let (sn, cs) = g("angle").to_radians().sin_cos();
            let size = g("size");
            let (lines, picture) = (g("style") as u32 == 1, g("colours") as u32 == 1);
            let (ink, paper) = (fx.colour("ink"), fx.colour("paper"));
            par_map(w, h, |x, y| {
                let s = src[y * w + x];
                if s[3] <= 0.0 {
                    return s;
                }
                let (qx, qy) = at(x, y);
                let (u, v) = (qx * cs + qy * sn, -qx * sn + qy * cs);
                let (uc, vc) = (
                    ((u / size).floor() + 0.5) * size,
                    ((v / size).floor() + 0.5) * size,
                );
                let (px, py) = (uc * cs - vc * sn, uc * sn + vc * cs);
                let cell = src
                    [clamp_index(py.floor() as isize, h) * w + clamp_index(px.floor() as isize, w)];
                let l = luma(cell, sp);
                let cov = if lines {
                    ((1.0 - l) * size / 2.0 - (v - vc).abs() + 0.5).clamp(0.0, 1.0)
                } else {
                    let r = (1.0 - l).max(0.0).sqrt() * size * std::f32::consts::FRAC_1_SQRT_2;
                    (r - (u - uc).hypot(v - vc) + 0.5).clamp(0.0, 1.0)
                };
                let dot = if picture {
                    [sp.enc(cell[0]), sp.enc(cell[1]), sp.enc(cell[2])]
                } else {
                    ink
                };
                let c = work(mix3(paper, dot, cov), sp);
                [c[0], c[1], c[2], s[3]]
            })
        }
        FxKind::Particles => {
            let mut list = Vec::new();
            simulate(fx, (wf, hf), &mut list);
            particles(&list, src, w, h, sp)
        }
    }
}

/// Blue-difference and red-difference chroma of a displayed colour (BT.601 weights).
fn cbcr(c: [f32; 3]) -> (f32, f32) {
    let y = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    ((c[2] - y) * 0.564, (c[0] - y) * 0.713)
}

/// One period (`f` 0..1) of a wave warp: smooth, zigzag or steps.
fn wave(f: f32, shape: u32) -> f32 {
    match shape {
        1 => {
            let g = f + 0.25;
            2.0 * (2.0 * (g - g.floor()) - 1.0).abs() - 1.0
        }
        2 => (4.0 * (f * TAU).sin()).clamp(-1.0, 1.0),
        _ => (f * TAU).sin(),
    }
}

/// The value of the cells pattern at cell-space point (`x`, `y`): feature points wander round
/// the middle of their cell (at most 0.4 away), F1 and F2 are the two nearest.
pub fn cells(x: f32, y: f32, ev: f32, style: u32, scale: f32, seed: u32) -> f32 {
    let (cx, cy) = (x.floor() as i32, y.floor() as i32);
    let (mut f1, mut f2) = (1e9f32, 1e9f32);
    let mut id = (0u32, 0u32);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (ix, iy) = ((cx + dx) as u32, (cy + dy) as u32);
            let h1 = noise_unit(ix, iy, 21, seed);
            let h2 = noise_unit(ix, iy, 22, seed);
            let h3 = noise_unit(ix, iy, 23, seed);
            let phi = h3 * TAU + ev;
            let px = (cx + dx) as f32 + 0.5 + 0.4 * (phi + h1 * TAU).cos();
            let py = (cy + dy) as f32 + 0.5 + 0.4 * (phi + h2 * TAU).sin();
            let d = (x - px).hypot(y - py);
            if d < f1 {
                f2 = f1;
                f1 = d;
                id = (ix, iy);
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    match style {
        1 => 1.0 - ((f2 - f1) * scale / 2.0).clamp(0.0, 1.0),
        2 => noise_unit(id.0, id.1, 24, seed),
        _ => f1.clamp(0.0, 1.0),
    }
}

/// The particles laid over `src` in their order (oldest first), each premultiplied "over";
/// the colours are sRGB settings turned into working values. Used by `apply_fx`.
pub fn particles(list: &[Particle], src: &[Px], w: usize, h: usize, sp: BlendSpace) -> Vec<Px> {
    let mut acc = vec![[0.0f32; 4]; w * h];
    for p in list {
        let reach = p.reach();
        let (x0, x1) = (
            (p.x - reach).floor().max(0.0),
            (p.x + reach).ceil().min(w as f32),
        );
        let (y0, y1) = (
            (p.y - reach).floor().max(0.0),
            (p.y + reach).ceil().min(h as f32),
        );
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let c = work(p.colour, sp);
        for y in y0 as usize..y1 as usize {
            for x in x0 as usize..x1 as usize {
                let a = p.cover(x as f32 + 0.5, y as f32 + 0.5) * p.alpha;
                if a <= 0.0 {
                    continue;
                }
                let d = &mut acc[y * w + x];
                for i in 0..3 {
                    d[i] = c[i] * a + d[i] * (1.0 - a);
                }
                d[3] = a + d[3] * (1.0 - a);
            }
        }
    }
    acc.iter()
        .zip(src)
        .map(|(t, &s)| {
            let b = premultiply(s);
            unpremultiply(std::array::from_fn(|i| t[i] + b[i] * (1.0 - t[3])))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, c: Px) -> Vec<Px> {
        vec![c; w * h]
    }

    #[test]
    fn transitions_show_nothing_at_zero_and_everything_at_one() {
        let (w, h) = (24, 16);
        let src: Vec<Px> = (0..w * h)
            .map(|i| [(i % w) as f32 / w as f32, 0.5, 0.2, 1.0])
            .collect();
        for k in [
            FxKind::Dissolve,
            FxKind::LinearWipe,
            FxKind::ShapeWipe,
            FxKind::ClockWipe,
            FxKind::Slide,
            FxKind::ZoomIn,
            FxKind::BlurDissolve,
            FxKind::LumaWipe,
            FxKind::FoldAway,
        ] {
            let mut fx = Fx::new(k);
            fx.set("progress", 0.0);
            let out = apply_fx(&fx, &src, w, h, BlendSpace::Linear);
            assert!(out.iter().all(|p| p[3] < 1e-3), "{k:?} at 0 shows nothing");
            fx.set("progress", 0.9999);
            let out = apply_fx(&fx, &src, w, h, BlendSpace::Linear);
            let shown = out.iter().filter(|p| p[3] > 0.99).count();
            assert!(
                shown > w * h * 9 / 10,
                "{k:?} near 1 shows almost all: {shown}"
            );
            fx.set("progress", 0.5);
            let out = apply_fx(&fx, &src, w, h, BlendSpace::Linear);
            let a: f32 = out.iter().map(|p| p[3]).sum::<f32>() / (w * h) as f32;
            assert!(a > 0.05 && a < 0.95, "{k:?} halfway shows part: {a}");
        }
    }

    #[test]
    fn generators_cover_the_backdrop_by_their_opacity() {
        let (w, h) = (20, 12);
        let src = flat(w, h, [0.0, 0.0, 1.0, 1.0]);
        for k in [
            FxKind::Ramp,
            FxKind::FourColour,
            FxKind::Checkerboard,
            FxKind::FractalNoise,
            FxKind::Cells,
        ] {
            let fx = Fx::new(k);
            let out = apply_fx(&fx, &src, w, h, BlendSpace::Linear);
            assert!(out.iter().all(|p| (p[3] - 1.0).abs() < 1e-5), "{k:?}");
            assert!(
                out.iter().any(|p| p[2] < 0.9),
                "{k:?} draws its own colours"
            );
        }
        // Over transparency the generator makes its own alpha.
        let clear = flat(w, h, [0.0; 4]);
        let mut fx = Fx::new(FxKind::Ramp);
        fx.set("opacity", 0.5);
        let out = apply_fx(&fx, &clear, w, h, BlendSpace::Linear);
        assert!(out.iter().all(|p| (p[3] - 0.5).abs() < 1e-5));
    }

    #[test]
    fn keys_remove_what_they_should() {
        let green = [0.0, 1.0, 0.0, 1.0];
        let red = [1.0, 0.0, 0.0, 1.0];
        let fx = Fx::new(FxKind::ChromaKey);
        let mut key = fx;
        key.set_colour("key", [0.0, 1.0, 0.0]);
        let out = apply_fx(&key, &[green, red], 2, 1, BlendSpace::Linear);
        assert!(out[0][3] < 0.01 && out[1][3] > 0.99);
        let lk = Fx::new(FxKind::LumaKey);
        let out = apply_fx(
            &lk,
            &[[0.0, 0.0, 0.0, 1.0], [1.0; 4]],
            2,
            1,
            BlendSpace::Linear,
        );
        assert!(out[0][3] < 0.01 && out[1][3] > 0.99);
        let mut cr = Fx::new(FxKind::ColourRangeKey);
        cr.set_colour("color", [1.0, 0.0, 0.0]);
        let out = apply_fx(&cr, &[red, [0.0, 0.0, 1.0, 1.0]], 2, 1, BlendSpace::Linear);
        assert!(out[0][3] < 0.01 && out[1][3] > 0.99, "{out:?}");
    }

    #[test]
    fn a_choke_shrinks_and_a_spread_grows_the_matte() {
        let (w, h) = (30, 30);
        let src: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if (10..20).contains(&x) && (10..20).contains(&y) {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0; 4]
                }
            })
            .collect();
        let area = |out: &[Px]| out.iter().map(|p| p[3]).sum::<f32>();
        let mut fx = Fx::new(FxKind::MatteChoke);
        fx.set("softness", 2.0);
        fx.set("choke", 0.6);
        let choked = area(&apply_fx(&fx, &src, w, h, BlendSpace::Linear));
        fx.set("choke", -0.6);
        let spread = area(&apply_fx(&fx, &src, w, h, BlendSpace::Linear));
        assert!(choked < 100.0 && spread > 100.0, "{choked} {spread}");
    }

    #[test]
    fn particles_land_where_the_simulation_puts_them() {
        let (w, h) = (64, 64);
        let src = flat(w, h, [0.0; 4]);
        let mut fx = Fx::new(FxKind::Particles);
        fx.set("rate", 5.0);
        fx.set("speed", 0.0);
        fx.set("gravity", 0.0);
        fx.set("turbulence", 0.0);
        fx.set("opacity_end", 1.0);
        fx.set("shape", 1.0);
        fx.set_clock(0.1);
        let out = apply_fx(&fx, &src, w, h, BlendSpace::Linear);
        // One particle (born at 0) at the emitter (0.5, 0.7) of the canvas.
        let at = |x: usize, y: usize| out[y * w + x][3];
        assert!(at(32, 44) > 0.99);
        assert_eq!(at(5, 5), 0.0);
    }

    #[test]
    fn every_effect_survives_hostile_settings() {
        let (w, h) = (9, 7);
        let src: Vec<Px> = (0..w * h)
            .map(|i| [0.3, (i % 5) as f32 / 5.0, 0.8, 0.7])
            .collect();
        for info in nvp_core::fxlib::LIBRARY {
            for bad in [f32::NAN, 1e30, -1e30, 0.0] {
                let fx = Fx::from_params(info.kind, &vec![bad; info.kind.count()]).unwrap();
                for sp in [BlendSpace::Linear, BlendSpace::Srgb] {
                    let out = apply_fx(&fx, &src, w, h, sp);
                    assert_eq!(out.len(), w * h);
                    for p in &out {
                        assert!(p.iter().all(|v| v.is_finite()), "{} {bad}: {p:?}", info.id);
                    }
                }
            }
        }
    }

    #[test]
    fn hsl_matches_known_colours() {
        assert_eq!(hsl([1.0, 0.0, 0.0]), [0.0, 1.0, 0.5]);
        assert_eq!(hsl([0.0, 1.0, 0.0]), [120.0, 1.0, 0.5]);
        assert_eq!(hsl([0.0, 0.0, 1.0]), [240.0, 1.0, 0.5]);
        assert_eq!(hsl([0.5, 0.5, 0.5]), [0.0, 0.0, 0.5]);
    }
}
