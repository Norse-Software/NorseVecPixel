// Live filters. Mirrors nvp-raster::filter (the CPU reference). `kind` is the index in
// nvp_core::filter::KINDS. Blurs run in two passes: `fs_h` writes a horizontally filtered,
// premultiplied copy; `fs_final` finishes the filter and mixes it into the backdrop. Cutout has
// a third pass, `fs_mid`, between the two (it reads the first result and writes the second).

// The filter kind, fixed per pipeline (a pipeline-overridable constant, set when the pipeline is
// made). The shader compiler then drops every other kind: with one shader for all kinds, the
// large window arrays of the median filters cost local memory and registers in EVERY filter's
// pass (about 8.5 ms for a colour-only filter at 1080p on a fast card, 0.04 ms specialised).
override KIND: u32 = 0u;

struct Params {
    kind: u32,                 // the same as KIND (kept for the layout)
    opacity: f32,
    mask_enabled: u32,
    taps: u32,                 // kernel half width / motion half length / pixelate block size
    mask_origin: vec2<i32>,
    mask_size: vec2<i32>,
    mask_default: f32,
    effect_only: u32,          // 1: a behind effect drawn alone (see `src_pm`)
    hdr: u32,                  // 1: a 32-bit float document (light may pass white)
    encoded: u32,              // 1: an sRGB-blended document (working values are encoded)
    size: vec2<i32>,           // canvas size
    dir: vec2<f32>,            // motion direction (cos, sin)
    p0: vec4<f32>,
    p1: vec4<f32>,
    mxf0: vec4<f32>,           // target pixel -> canvas point (a, b, c, d)
    mxf1: vec4<f32>,           // and its offset (tx, ty)
    canvas: vec4<f32>,         // the canvas size (x, y); `size` is the size of the target
    p2: vec4<f32>,             // the filter's settings 8..12
}

@group(0) @binding(0) var tex_a: texture_2d<f32>;      // the backdrop (straight alpha)
@group(0) @binding(1) var tex_t: texture_2d<f32>;      // first-pass result (premultiplied)
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var mask_tex: texture_2d<f32>;
@group(0) @binding(4) var<uniform> kernel: array<vec4<f32>, 151>;
// In "effect only" mode (detail renders, nvp-gpu detailplan): the layers a behind effect acts on.
// tex_a then holds only the behind effects drawn so far, and the pass writes the effects alone.
@group(0) @binding(5) var aux_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn premult(p: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(p.rgb * p.a, p.a);
}

fn unpremult(p: vec4<f32>) -> vec4<f32> {
    if (p.a > 0.0) {
        return vec4<f32>(p.rgb / p.a, p.a);
    }
    return vec4<f32>(0.0);
}

// Working value -> displayed value, and back (nvp-raster `space`): the sRGB curve in a document
// that blends in linear light, nothing but the clamp in one that blends on encoded values.
fn enc(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    if (params.encoded == 1u) {
        return v;
    }
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, v <= vec3<f32>(0.0031308));
}

fn dec(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    if (params.encoded == 1u) {
        return v;
    }
    let lo = v / 12.92;
    let hi = pow((v + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, v <= vec3<f32>(0.04045));
}

// Displayed brightness of a straight-alpha pixel (local contrast, clarity).
fn bright(p: vec4<f32>) -> f32 {
    return dot(enc(p.rgb), vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Local contrast weighs neighbours by how close their brightness is (p0.z); clarity does not.
fn range_weight(d: f32) -> f32 {
    if (KIND == 26u) {
        return 1.0;
    }
    let s = params.p0.z;
    return exp(-(d * d) / (2.0 * s * s));
}

fn clamp_x(x: i32) -> i32 { return clamp(x, 0, params.size.x - 1); }
fn clamp_y(y: i32) -> i32 { return clamp(y, 0, params.size.y - 1); }

// Where a target pixel centre lies on the canvas (the identity unless the render is magnified).
fn canvas_point(q: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        params.mxf0.x * q.x + params.mxf0.z * q.y + params.mxf1.x,
        params.mxf0.y * q.x + params.mxf0.w * q.y + params.mxf1.y);
}

fn weight(i: u32) -> f32 {
    return kernel[i >> 2u][i & 3u];
}

fn noise_hash(x: u32, y: u32, salt: u32, seed: u32) -> u32 {
    var v = x * 1664525u + y * 1013904223u + salt * 2654435761u + seed * 374761393u;
    v = v ^ (v >> 16u);
    v = v * 0x7feb352du;
    v = v ^ (v >> 15u);
    v = v * 0x846ca68bu;
    v = v ^ (v >> 16u);
    return v;
}

fn noise_unit(x: u32, y: u32, salt: u32, seed: u32) -> f32 {
    return f32(noise_hash(x, y, salt, seed) >> 8u) / 16777216.0;
}

// The glowing part of a pixel (see nvp-raster::filter::bloom_knee): colour scaled by how far the
// displayed brightness is above the threshold (params.p0.x).
// Smooth value noise at a lattice point (nvp-raster::fill_layer::value_noise).
fn value_noise(px: f32, py: f32, salt: u32, seed: u32) -> f32 {
    let fx = floor(px);
    let fy = floor(py);
    let ax = px - fx;
    let ay = py - fy;
    let ix = u32(i32(fx));
    let iy = u32(i32(fy));
    let v00 = noise_unit(ix, iy, salt, seed);
    let v10 = noise_unit(ix + 1u, iy, salt, seed);
    let v01 = noise_unit(ix, iy + 1u, salt, seed);
    let v11 = noise_unit(ix + 1u, iy + 1u, salt, seed);
    let sx = ax * ax * (3.0 - 2.0 * ax);
    let sy = ay * ay * (3.0 - 2.0 * ay);
    let top = v00 + (v10 - v00) * sx;
    let bottom = v01 + (v11 - v01) * sx;
    return top + (bottom - top) * sy;
}

fn bloom_knee(p: vec4<f32>) -> vec4<f32> {
    let e = enc(p.rgb);
    let lum = 0.2126 * e.r + 0.7152 * e.g + 0.0722 * e.b;
    let k = clamp((lum - params.p0.x) / max(1.0 - params.p0.x, 0.001), 0.0, 1.0);
    return vec4<f32>(p.rgb * k, p.a);
}

fn mix_in(px: vec4<f32>, colour: vec3<f32>, k: f32) -> vec4<f32> {
    return vec4<f32>(px.rgb + (colour - px.rgb) * k, px.a);
}

// Pattern value at a canvas point (see nvp-raster::filter::pattern_value).
fn pattern_value(kind: u32, scale: f32, c: f32, s: f32, x: f32, y: f32) -> f32 {
    let u = (x * c + y * s) / scale;
    let v = (-x * s + y * c) / scale;
    if (kind == 0u) {
        let tri = abs(2.0 * (u - floor(u)) - 1.0);
        return clamp(0.5 + (tri - 0.5) * scale / 2.0, 0.0, 1.0);
    }
    if (kind == 1u) {
        let ta = abs(2.0 * (u - floor(u)) - 1.0);
        let tb = abs(2.0 * (v - floor(v)) - 1.0);
        let a = clamp(0.5 + (ta - 0.5) * scale / 2.0, 0.0, 1.0);
        let b = clamp(0.5 + (tb - 0.5) * scale / 2.0, 0.0, 1.0);
        return a + b - 2.0 * a * b;
    }
    let fu = u - floor(u);
    let fv = v - floor(v);
    if (kind == 2u) {
        let d = length(vec2<f32>(fu - 0.5, fv - 0.5)) * scale;
        return clamp(0.5 + (0.3 * scale - d), 0.0, 1.0);
    }
    let dmin = min(min(fu, 1.0 - fu), min(fv, 1.0 - fv)) * scale;
    return clamp(1.5 - dmin, 0.0, 1.0);
}


// Displayed brightness times alpha of the backdrop pixel at (x, y), edges clamped (emboss).
fn relief_height(x: i32, y: i32) -> f32 {
    let p = textureLoad(tex_a, vec2<i32>(clamp_x(x), clamp_y(y)), 0);
    let e = enc(p.rgb);
    return (0.2126 * e.r + 0.7152 * e.g + 0.0722 * e.b) * p.a;
}

// What the filter acts on at `q`, premultiplied: the backdrop, or in "effect only" mode the
// layers (aux_tex) over the effects drawn so far (tex_a). A behind effect is made from that
// picture's alpha and laid behind tex_a only, so `aux over result` = the normal pass of
// `aux over tex_a`.
fn src_pm(q: vec2<i32>) -> vec4<f32> {
    let b = premult(textureLoad(tex_a, q, 0));
    if (params.effect_only == 0u) {
        return b;
    }
    let x = premult(textureLoad(aux_tex, q, 0));
    return x + b * (1.0 - x.a);
}

fn tap_pm(x: i32, y: i32) -> vec4<f32> {
    return premult(textureLoad(tex_a, vec2<i32>(clamp_x(x), clamp_y(y)), 0));
}

// The per-channel median of the (2r + 1)-square window around p (edges clamped), premultiplied:
// the value at index n / 2 of each channel's sorted window, like the CPU's sort. Found by
// counting, for each window value, how many values lie below it and how many at or below it
// (the value at sorted index n / 2 is the one with below <= n / 2 < at-or-below). This keeps no
// window array: a sorted array indexed at run time lives in slow local memory, and counting
// from the texture cache is several times faster for the radii allowed (<= 4).
fn median_pm(p: vec2<i32>, r: i32) -> vec4<f32> {
    let n = (2 * r + 1) * (2 * r + 1);
    let h = vec4<f32>(f32(n / 2));
    var m = vec4<f32>(0.0);
    var found = vec4<bool>(false);
    for (var cy = -r; cy <= r; cy++) {
        for (var cx = -r; cx <= r; cx++) {
            let c = premult(textureLoad(tex_a, vec2<i32>(clamp_x(p.x + cx), clamp_y(p.y + cy)), 0));
            var below = vec4<f32>(0.0);
            var upto = vec4<f32>(0.0);
            for (var dy = -r; dy <= r; dy++) {
                for (var dx = -r; dx <= r; dx++) {
                    let q = premult(textureLoad(tex_a, vec2<i32>(clamp_x(p.x + dx), clamp_y(p.y + dy)), 0));
                    below += select(vec4<f32>(0.0), vec4<f32>(1.0), q < c);
                    upto += select(vec4<f32>(0.0), vec4<f32>(1.0), q <= c);
                }
            }
            let hit = (below <= h) & (h < upto);
            m = select(m, c, hit);
            found = found | hit;
            if (all(found)) {
                return m;
            }
        }
    }
    return m;
}

// Kuwahara mean at p of the backdrop (nvp-raster::filter::kuwahara_premult_at), premultiplied:
// four quadrants of (r + 1) x (r + 1) pixels meet in p; the one whose brightness varies least
// wins, the first of near-equal ones.
fn kuwahara_pm(p: vec2<i32>, r: i32) -> vec4<f32> {
    let nq = f32((r + 1) * (r + 1));
    var best_var = 3.4e38;
    var best = vec4<f32>(0.0);
    for (var q = 0; q < 4; q++) {
        let xs = select(0, -r, q % 2 == 0);
        let ys = select(0, -r, q < 2);
        var acc = vec4<f32>(0.0);
        var s1 = 0.0;
        var s2 = 0.0;
        for (var dy = ys; dy <= ys + r; dy++) {
            for (var dx = xs; dx <= xs + r; dx++) {
                let v = tap_pm(p.x + dx, p.y + dy);
                acc += v;
                let l = 0.2126 * v.r + 0.7152 * v.g + 0.0722 * v.b;
                s1 += l;
                s2 += l * l;
            }
        }
        let mean = s1 / nq;
        let variance = s2 / nq - mean * mean;
        if (variance < best_var - 1e-5) {
            best_var = variance;
            best = acc / nq;
        }
    }
    return best;
}

// Bilinear sample of the backdrop at a point (pixel centres at half-integers), premultiplied;
// the same sums as nvp-raster::filter::bilinear.
fn sample_bilinear(f: vec2<f32>) -> vec4<f32> {
    let u = f.x - 0.5;
    let v = f.y - 0.5;
    let x0 = floor(u);
    let y0 = floor(v);
    let tx = u - x0;
    let ty = v - y0;
    let xa = i32(x0);
    let ya = i32(y0);
    let p00 = tap_pm(xa, ya);
    let p10 = tap_pm(xa + 1, ya);
    let p01 = tap_pm(xa, ya + 1);
    let p11 = tap_pm(xa + 1, ya + 1);
    let top = p00 + (p10 - p00) * tx;
    let bottom = p01 + (p11 - p01) * tx;
    return top + (bottom - top) * ty;
}

// One sine wave of a ripple: the angle is wrapped to a turn first (see nvp-raster ripple).
fn ripple_wave(v: f32, len: f32, ph: f32) -> f32 {
    let t = v / len + ph;
    return sin((t - floor(t)) * 6.28318530717958647692);
}

// One texel of a repeating picture (tex_t), as premultiplied linear colour.
fn pattern_texel(i: i32, j: i32, iw: i32, ih: i32) -> vec4<f32> {
    let ii = ((i % iw) + iw) % iw;
    let jj = ((j % ih) + ih) % ih;
    let p = textureLoad(tex_t, vec2<i32>(ii, jj), 0);
    return vec4<f32>(dec(p.rgb) * p.a, p.a);
}

// Pass 1: horizontal.
// Lens flare (nvp-raster::flare, nvp_core::flare): the element list is in the kernel buffer, the
// count first, then 12 floats per element (3 vec4s from index 1).
fn flare_smooth(e0: f32, e1: f32, x: f32) -> f32 {
    if (e0 == e1) {
        return select(1.0, 0.0, x < e0);
    }
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn flare_element(i: u32, q: vec2<f32>) -> vec3<f32> {
    let v0 = kernel[1u + 3u * i];
    let v1 = kernel[2u + 3u * i];
    let x = kernel[3u + 3u * i];
    let kind = u32(v0.x + 0.5);
    let d = q - v0.yz;
    let r = length(d);
    let big_r = max(v0.w, 0.001);
    let colour = v1.xyz;
    switch (kind) {
        case 0u: {
            // Glow.
            let reach = x.y * big_r;
            if (r >= reach) {
                return vec3<f32>(0.0);
            }
            let u = r / big_r;
            return colour * pow(1.0 + u * u, -x.x) * (1.0 - flare_smooth(0.6 * reach, reach, r));
        }
        case 1u: {
            // Ring; red larger, blue smaller.
            let width = max(x.x, 0.001);
            var res = vec3<f32>(0.0);
            for (var c = 0; c < 3; c++) {
                let rc = big_r * (1.0 + x.y * (1.0 - f32(c)));
                let t = (r - rc) / width;
                if (abs(t) <= 4.0) {
                    res[c] = colour[c] * exp(-t * t);
                }
            }
            return res;
        }
        case 2u: {
            // Ghost: an aperture-shaped disc, brighter towards its rim.
            let stretch = max(x.z, 1.0);
            let l = vec2<f32>(d.x / stretch, d.y);
            let lr = length(l);
            let blades = i32(x.x);
            var rp = lr;
            if (blades >= 3) {
                let n = f32(blades);
                let sector = 6.283185307179586 / n;
                let th = atan2(l.y, l.x) - x.y;
                let t = th - sector * floor(th / sector) - sector / 2.0;
                rp = lr * cos(t) / cos(3.141592653589793 / n);
            }
            let soft = clamp(v1.w, 0.0, 1.0);
            var res = vec3<f32>(0.0);
            for (var c = 0; c < 3; c++) {
                let rc = big_r * (1.0 + x.w * (1.0 - f32(c)));
                let u = rp / max(rc, 0.001);
                if (u < 1.0) {
                    let edge = 1.0 - flare_smooth(1.0 - soft, 1.0, u);
                    res[c] = colour[c] * edge * (0.18 + 0.82 * u * u * u);
                }
            }
            return res;
        }
        case 3u: {
            // Streak.
            let s = sin(x.x);
            let co = cos(x.x);
            let along = d.x * co + d.y * s;
            let across = -d.x * s + d.y * co;
            let a = abs(along) / max(x.y, 0.001);
            if (a > 12.0) {
                return vec3<f32>(0.0);
            }
            let th = max(x.z, 0.001) * (1.0 + 0.6 * a);
            let v = across / th;
            if (abs(v) > 4.0) {
                return vec3<f32>(0.0);
            }
            return colour * (exp(-v * v) * exp(-a) * max(x.z, 0.001) / th);
        }
        case 4u: {
            // Rays: lines through the centre, each side with its own (seeded) length.
            let lines = clamp(i32(x.x), 0, 12);
            let len = max(x.z, 0.001);
            let thick = max(x.w, 0.001);
            let seed = u32(v1.w);
            var g = 0.0;
            for (var k = 0; k < lines; k++) {
                let phi = x.y + f32(k) * 3.141592653589793 / f32(lines);
                let s = sin(phi);
                let co = cos(phi);
                let along = d.x * co + d.y * s;
                let across = -d.x * s + d.y * co;
                let side = select(0u, 1u, along < 0.0);
                let l = len * (0.55 + 0.9 * noise_unit(u32(k), side, 23u, seed));
                let a = abs(along) / l;
                if (a > 12.0) {
                    continue;
                }
                let th = thick * (1.0 + 0.6 * a);
                let v = across / th;
                if (abs(v) > 4.0) {
                    continue;
                }
                g += exp(-v * v) * exp(-2.0 * a) / (1.0 + 2.0 * a) * thick / th;
            }
            return colour * g;
        }
        default: {
            return vec3<f32>(0.0);
        }
    }
}

// The light of the flare laid onto a straight-alpha pixel (nvp-raster::flare::light_over).
fn flare_over(px: vec4<f32>, light: vec3<f32>) -> vec4<f32> {
    let a = clamp(px.a, 0.0, 1.0);
    let pm = px.rgb * a;
    if (params.hdr == 1u) {
        let l = max(light, vec3<f32>(0.0));
        let la = min(max(l.r, max(l.g, l.b)), 1.0);
        return unpremult(vec4<f32>(pm + l, a + la * (1.0 - a)));
    }
    let l = clamp(light, vec3<f32>(0.0), vec3<f32>(1.0));
    let la = max(l.r, max(l.g, l.b));
    let dd = clamp(pm, vec3<f32>(0.0), vec3<f32>(1.0));
    return unpremult(vec4<f32>(l + dd - l * dd, a + la - la * a));
}

// ---------------------------------------------------------------------------------------------
// The effects library (nvp_core::fxlib, CPU reference nvp-raster::fxlib), kinds 32 on. Settings
// are read with `fxp(i)` from the kernel buffer (in table order); the two blur-based kinds
// (blur dissolve 38, matte choke 51) keep the Gaussian weights there and read p0 instead.

fn fxp(i: u32) -> f32 {
    return weight(i);
}

fn fx_colour(i: u32) -> vec3<f32> {
    return vec3<f32>(weight(i), weight(i + 1u), weight(i + 2u));
}

fn fx_luma(p: vec4<f32>) -> f32 {
    return dot(enc(p.rgb), vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The soft threshold of transitions (nvp_core::fxlib::reveal).
fn fx_reveal(progress: f32, v: f32, softness: f32) -> f32 {
    let s = max(softness, 1e-4);
    return clamp((progress * (1.0 + s) - v) / s, 0.0, 1.0);
}

fn fx_half_extent(c: f32, s: f32) -> f32 {
    return max((abs(c) * params.canvas.x + abs(s) * params.canvas.y) / 2.0, 0.5);
}

fn fx_fade(p: vec4<f32>, k: f32) -> vec4<f32> {
    if (k >= 1.0) {
        return p;
    }
    if (k <= 0.0 || p.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(p.rgb, p.a * k);
}

// `top` (working colour, alpha a0) over the straight pixel p.
fn fx_over(top: vec3<f32>, a0: f32, p: vec4<f32>) -> vec4<f32> {
    let a = clamp(a0, 0.0, 1.0);
    let b = premult(p);
    return unpremult(vec4<f32>(top * a + b.rgb * (1.0 - a), a + b.a * (1.0 - a)));
}

// A tap of the backdrop where places outside it are transparent (premultiplied).
fn fx_tap_zero(x: i32, y: i32) -> vec4<f32> {
    if (x < 0 || y < 0 || x >= params.size.x || y >= params.size.y) {
        return vec4<f32>(0.0);
    }
    return premult(textureLoad(tex_a, vec2<i32>(x, y), 0));
}

fn fx_bilinear_zero(f: vec2<f32>) -> vec4<f32> {
    let u = f.x - 0.5;
    let v = f.y - 0.5;
    let x0 = floor(u);
    let y0 = floor(v);
    let tx = u - x0;
    let ty = v - y0;
    let xa = i32(x0);
    let ya = i32(y0);
    let p00 = fx_tap_zero(xa, ya);
    let p10 = fx_tap_zero(xa + 1, ya);
    let p01 = fx_tap_zero(xa, ya + 1);
    let p11 = fx_tap_zero(xa + 1, ya + 1);
    let top = p00 + (p10 - p00) * tx;
    let bottom = p01 + (p11 - p01) * tx;
    return top + (bottom - top) * ty;
}

// Value noise moving along a third axis (nvp_core::fxlib::moving_noise).
fn fx_moving_noise(px: f32, py: f32, ev: f32, salt: u32, seed: u32) -> f32 {
    let z0 = floor(ev);
    let f = ev - z0;
    let s = f * f * (3.0 - 2.0 * f);
    let zs = u32(i32(z0)) * 7919u;
    let a = value_noise(px, py, salt + zs, seed);
    let b = value_noise(px, py, salt + zs + 7919u, seed);
    return a + (b - a) * s;
}

// Layered moving noise (nvp_core::fxlib::fractal).
fn fx_fractal(px: f32, py: f32, ev: f32, octaves: u32, roughness: f32, style: u32, seed: u32) -> f32 {
    var sum = 0.0;
    var norm = 0.0;
    var amp = 1.0;
    var freq = 1.0;
    let n_oct = clamp(octaves, 1u, 8u);
    for (var o = 0u; o < n_oct; o++) {
        let n = fx_moving_noise(px * freq, py * freq, ev, o * 131u, seed);
        var v = n;
        if (style == 1u) {
            v = abs(2.0 * n - 1.0);
        } else if (style == 2u) {
            v = 1.0 - abs(2.0 * n - 1.0);
        }
        sum += amp * v;
        norm += amp;
        amp = amp * roughness;
        freq = freq * 2.0;
    }
    return sum / max(norm, 1e-6);
}

// The cells pattern (nvp-raster::fxlib::cells).
fn fx_cells(x: f32, y: f32, ev: f32, style: u32, scale: f32, seed: u32) -> f32 {
    let cx = i32(floor(x));
    let cy = i32(floor(y));
    var f1 = 1e9;
    var f2 = 1e9;
    var id = vec2<u32>(0u, 0u);
    let tau = 6.28318530717958647692;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let ix = u32(cx + dx);
            let iy = u32(cy + dy);
            let h1 = noise_unit(ix, iy, 21u, seed);
            let h2 = noise_unit(ix, iy, 22u, seed);
            let h3 = noise_unit(ix, iy, 23u, seed);
            let phi = h3 * tau + ev;
            let px = f32(cx + dx) + 0.5 + 0.4 * cos(phi + h1 * tau);
            let py = f32(cy + dy) + 0.5 + 0.4 * sin(phi + h2 * tau);
            let d = length(vec2<f32>(x - px, y - py));
            if (d < f1) {
                f2 = f1;
                f1 = d;
                id = vec2<u32>(ix, iy);
            } else if (d < f2) {
                f2 = d;
            }
        }
    }
    if (style == 1u) {
        return 1.0 - clamp((f2 - f1) * scale / 2.0, 0.0, 1.0);
    }
    if (style == 2u) {
        return noise_unit(id.x, id.y, 24u, seed);
    }
    return clamp(f1, 0.0, 1.0);
}

// Hue (degrees), saturation and lightness of a displayed colour (nvp-raster::fxlib::hsl).
fn fx_hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.r, c.g), c.b);
    let mn = min(min(c.r, c.g), c.b);
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if (d < 1e-6) {
        return vec3<f32>(0.0, 0.0, l);
    }
    let s = d / max(1.0 - abs(2.0 * l - 1.0), 1e-6);
    var h = 0.0;
    if (mx == c.r) {
        let v = (c.g - c.b) / d;
        h = 60.0 * (v - 6.0 * floor(v / 6.0));
    } else if (mx == c.g) {
        h = 60.0 * ((c.b - c.r) / d + 2.0);
    } else {
        h = 60.0 * ((c.r - c.g) / d + 4.0);
    }
    return vec3<f32>(h, min(s, 1.0), l);
}

fn fx_cbcr(c: vec3<f32>) -> vec2<f32> {
    let y = 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
    return vec2<f32>((c.b - y) * 0.564, (c.r - y) * 0.713);
}

fn fx_wave(f: f32, shape: u32) -> f32 {
    let tau = 6.28318530717958647692;
    if (shape == 1u) {
        let g = f + 0.25;
        return 2.0 * abs(2.0 * (g - floor(g)) - 1.0) - 1.0;
    }
    if (shape == 2u) {
        return clamp(4.0 * sin(f * tau), -1.0, 1.0);
    }
    return sin(f * tau);
}

// The distance of the iris wipe's shape (0 circle, 1 square, 2 diamond).
fn fx_metric(d: vec2<f32>, shape: u32) -> f32 {
    if (shape == 1u) {
        return max(abs(d.x), abs(d.y));
    }
    if (shape == 2u) {
        return abs(d.x) + abs(d.y);
    }
    return length(d);
}

// One library effect at target pixel `pos` (the backdrop pixel `a`). `KIND` is constant per
// pipeline, so every other case is dropped when the pipeline is made.
fn fx_effect(pos: vec2<f32>, a: vec4<f32>) -> vec4<f32> {
    let p = vec2<i32>(pos);
    let q = canvas_point(pos);
    let wf = params.canvas.x;
    let hf = params.canvas.y;
    let tau = 6.28318530717958647692;
    switch (KIND) {
        case 32u: {
            // Dissolve: 0 progress, 1 style, 2 size, 3 softness, 4 seed.
            let style = u32(fxp(1u) + 0.5);
            let size = fxp(2u);
            let seed = u32(fxp(4u) + 0.5);
            var n = 0.0;
            if (style == 0u) {
                n = noise_unit(u32(i32(floor(q.x))), u32(i32(floor(q.y))), 7u, seed);
            } else if (style == 1u) {
                n = noise_unit(u32(i32(floor(q.x / size))), u32(i32(floor(q.y / size))), 7u, seed);
            } else {
                n = value_noise(q.x / size, q.y / size, 7u, seed);
            }
            return fx_fade(a, fx_reveal(fxp(0u), n, fxp(3u)));
        }
        case 33u: {
            // Linear wipe: 0 progress, 1 angle, 2 feather.
            let ang = radians(fxp(1u));
            let cs = cos(ang);
            let sn = sin(ang);
            let e = fx_half_extent(cs, sn);
            let u = (q.x - wf / 2.0) * cs + (q.y - hf / 2.0) * sn;
            return fx_fade(a, fx_reveal(fxp(0u), (u + e) / (2.0 * e), fxp(2u) / (2.0 * e)));
        }
        case 34u: {
            // Iris wipe: 0 progress, 1 shape, 2-3 centre, 4 feather.
            let shape = u32(fxp(1u) + 0.5);
            let c = vec2<f32>(fxp(2u) * wf, fxp(3u) * hf);
            let reach = max(max(max(fx_metric(-c, shape), fx_metric(vec2<f32>(wf, 0.0) - c, shape)),
                max(fx_metric(vec2<f32>(0.0, hf) - c, shape), fx_metric(vec2<f32>(wf, hf) - c, shape))), 1.0);
            let m = fx_metric(q - c, shape);
            return fx_fade(a, fx_reveal(fxp(0u), m / reach, fxp(4u) / reach));
        }
        case 35u: {
            // Clock wipe: 0 progress, 1 start angle, 2-3 centre, 4 feather (degrees), 5 reverse.
            let c = vec2<f32>(fxp(2u) * wf, fxp(3u) * hf);
            let turn = (atan2(q.y - c.y, q.x - c.x) - radians(fxp(1u))) / tau;
            var v = turn - floor(turn);
            if (fxp(5u) >= 0.5) {
                v = 1.0 - v;
            }
            return fx_fade(a, fx_reveal(fxp(0u), v, fxp(4u) / 360.0));
        }
        case 36u: {
            // Slide: 0 progress, 1 direction, 2 distance (percent).
            let ang = radians(fxp(1u));
            let cs = cos(ang);
            let sn = sin(ang);
            let d = (abs(cs) * wf + abs(sn) * hf) * fxp(2u) / 100.0 * (1.0 - fxp(0u));
            return unpremult(fx_bilinear_zero(pos + vec2<f32>(d * cs, d * sn)));
        }
        case 37u: {
            // Zoom in: 0 progress, 1 start size, 2-3 centre, 4 fade.
            let c = vec2<f32>(fxp(2u) * wf, fxp(3u) * hf);
            let s = fxp(1u) + (1.0 - fxp(1u)) * fxp(0u);
            if (abs(s) < 1e-4) {
                return vec4<f32>(0.0);
            }
            var fade = 1.0;
            if (fxp(4u) >= 0.5) {
                fade = fxp(0u);
            }
            return fx_fade(unpremult(fx_bilinear_zero(c + (pos - c) / s)), fade);
        }
        case 38u: {
            // Blur dissolve, vertical pass (p0: progress, radius; the kernel = the weights).
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            return fx_fade(unpremult(acc), params.p0.x);
        }
        case 39u: {
            // Brightness wipe: 0 progress, 1 map, 2 angle, 3 softness, 4 invert, 5 cloud size, 6 seed.
            let source = u32(fxp(1u) + 0.5);
            var v = 0.0;
            if (source == 0u) {
                v = fx_luma(a);
            } else if (source == 1u) {
                let ang = radians(fxp(2u));
                let cs = cos(ang);
                let sn = sin(ang);
                let e = fx_half_extent(cs, sn);
                v = ((q.x - wf / 2.0) * cs + (q.y - hf / 2.0) * sn + e) / (2.0 * e);
            } else if (source == 2u) {
                let half_diag = sqrt(wf * wf + hf * hf) / 2.0;
                v = min(length(q - vec2<f32>(wf / 2.0, hf / 2.0)) / half_diag, 1.0);
            } else {
                v = fx_fractal(q.x / fxp(5u), q.y / fxp(5u), 0.0, 4u, 0.5, 0u, u32(fxp(6u) + 0.5));
            }
            if (fxp(4u) >= 0.5) {
                v = 1.0 - v;
            }
            return fx_fade(a, fx_reveal(fxp(0u), v, fxp(3u)));
        }
        case 40u: {
            // Fold away: 0 progress, 1 angle, 2 shade, 3-5 back colour, 6 back amount.
            let ang = radians(fxp(1u));
            let cs = cos(ang);
            let sn = sin(ang);
            let e = fx_half_extent(cs, sn);
            let line = -e + 2.0 * e * fxp(0u);
            let u = (pos.x - wf / 2.0) * cs + (pos.y - hf / 2.0) * sn;
            if (u >= line) {
                return vec4<f32>(0.0);
            }
            let flat_pm = premult(a);
            let k = 2.0 * (line - u);
            let flap = fx_bilinear_zero(pos + vec2<f32>(k * cs, k * sn));
            if (flap.a <= 0.0) {
                return a;
            }
            let f = unpremult(flap);
            let lit = 1.0 - fxp(2u) * 0.6 * (1.0 - clamp((line - u) / (0.3 * e), 0.0, 1.0));
            let shown = vec3<f32>(enc(f.rgb));
            let c = dec(clamp(mix(shown, fx_colour(3u), fxp(6u)) * lit, vec3<f32>(0.0), vec3<f32>(1.0)));
            let fa = flap.a;
            return unpremult(vec4<f32>(c * fa + flat_pm.rgb * (1.0 - fa), fa + flat_pm.a * (1.0 - fa)));
        }
        case 41u: {
            // Colour ramp: 0 shape, 1-2 start, 3-4 end, 5-7 / 8-10 colours, 11 opacity.
            let s = vec2<f32>(fxp(1u) * wf, fxp(2u) * hf);
            let e = vec2<f32>(fxp(3u) * wf, fxp(4u) * hf);
            let d = e - s;
            let len2 = max(dot(d, d), 1e-6);
            var t = dot(q - s, d) / len2;
            if (u32(fxp(0u) + 0.5) == 1u) {
                t = length(q - s) / max(sqrt(len2), 1e-3);
            }
            let c = mix(fx_colour(5u), fx_colour(8u), clamp(t, 0.0, 1.0));
            return fx_over(dec(c), fxp(11u), a);
        }
        case 42u: {
            // Four-point colour: (x, y, colour) at 0, 5, 10, 15; 20 blend, 21 opacity.
            let diag = max(sqrt(wf * wf + hf * hf), 1.0);
            var acc = vec3<f32>(0.0);
            var sum = 0.0;
            for (var i = 0u; i < 4u; i++) {
                let b = i * 5u;
                let pt = vec2<f32>(fxp(b) * wf, fxp(b + 1u) * hf);
                let d = max(length(q - pt) / diag, 1e-6);
                let wt = 1.0 / (pow(d, fxp(20u)) + 1e-6);
                acc += wt * fx_colour(b + 2u);
                sum += wt;
            }
            return fx_over(dec(acc / sum), fxp(21u), a);
        }
        case 43u: {
            // Checkerboard: 0 size, 1 angle, 2-3 offset, 4-6 / 7-9 colours, 10 opacity.
            let ang = radians(fxp(1u));
            let v = pattern_value(1u, 2.0 * fxp(0u), cos(ang), sin(ang), q.x - fxp(2u), q.y - fxp(3u));
            return fx_over(dec(mix(fx_colour(4u), fx_colour(7u), v)), fxp(10u), a);
        }
        case 44u: {
            // Grid: 0 size, 1 width, 2 angle, 3-4 offset, 5-7 line, 8 line opacity, 9-11
            // background, 12 its opacity.
            let ang = radians(fxp(2u));
            let cs = cos(ang);
            let sn = sin(ang);
            let size = fxp(0u);
            let lw = fxp(1u);
            let pp = q - vec2<f32>(fxp(3u), fxp(4u));
            let fu = (pp.x * cs + pp.y * sn) / size + 0.5;
            let fv = (-pp.x * sn + pp.y * cs) / size + 0.5;
            let du = abs(fu - floor(fu) - 0.5) * size;
            let dv = abs(fv - floor(fv) - 0.5) * size;
            var cov = 0.0;
            if (lw > 0.0) {
                cov = max(clamp(lw / 2.0 + 0.5 - du, 0.0, 1.0), clamp(lw / 2.0 + 0.5 - dv, 0.0, 1.0));
            }
            let l = cov * fxp(8u);
            let ba = fxp(12u);
            let ga = l + ba * (1.0 - l);
            if (ga <= 0.0) {
                return a;
            }
            let c = (dec(fx_colour(5u)) * l + dec(fx_colour(9u)) * ba * (1.0 - l)) / ga;
            return fx_over(c, ga, a);
        }
        case 45u: {
            // Fractal clouds: 0 size, 1 detail, 2 roughness, 3 contrast, 4 brightness, 5 style,
            // 6 evolution, 7 speed, 8 seed, 9-11 / 12-14 colours, 15 opacity, 16 clock.
            let ev = fxp(6u) + fxp(7u) * fxp(16u);
            let v0 = fx_fractal(q.x / fxp(0u), q.y / fxp(0u), ev, u32(fxp(1u) + 0.5), fxp(2u), u32(fxp(5u) + 0.5), u32(fxp(8u) + 0.5));
            let v = clamp((v0 - 0.5) * fxp(3u) + 0.5 + fxp(4u), 0.0, 1.0);
            return fx_over(dec(mix(fx_colour(9u), fx_colour(12u), v)), fxp(15u), a);
        }
        case 46u: {
            // Cells: 0 size, 1 style, 2 evolution, 3 speed, 4 seed, 5-7 / 8-10 colours,
            // 11 opacity, 12 clock.
            let ev = fxp(2u) + fxp(3u) * fxp(12u);
            let v = fx_cells(q.x / fxp(0u), q.y / fxp(0u), ev, u32(fxp(1u) + 0.5), fxp(0u), u32(fxp(4u) + 0.5));
            return fx_over(dec(mix(fx_colour(5u), fx_colour(8u), v)), fxp(11u), a);
        }
        case 47u: {
            // Rays: 0 style, 1-2 centre, 3 count, 4 width, 5 softness, 6 rotation, 7 speed,
            // 8-10 colour, 11 opacity, 12 clock.
            let count = fxp(3u);
            let soft = max(fxp(5u), 1e-3);
            var f = 0.0;
            if (u32(fxp(0u) + 0.5) == 1u) {
                let ang = radians(fxp(6u));
                let cs = cos(ang);
                let sn = sin(ang);
                let period = 2.0 * fx_half_extent(cs, sn) / count;
                f = (q.x * cs + q.y * sn) / period - fxp(7u) * fxp(12u) / 360.0;
            } else {
                let c = vec2<f32>(fxp(1u) * wf, fxp(2u) * hf);
                let turn = (fxp(6u) + fxp(7u) * fxp(12u)) / 360.0;
                f = (atan2(q.y - c.y, q.x - c.x) / tau - turn) * count;
            }
            f = f - floor(f);
            let dist = abs(2.0 * f - 1.0);
            let k = clamp((fxp(4u) - dist) / soft + 0.5, 0.0, 1.0);
            return fx_over(dec(fx_colour(8u)), k * fxp(11u), a);
        }
        case 48u: {
            // Colour screen key: 0-2 key, 3 tolerance, 4 softness, 5 spill.
            if (a.a <= 0.0) {
                return a;
            }
            let key = fx_colour(0u);
            var e = enc(a.rgb);
            let d = length(fx_cbcr(e) - fx_cbcr(key));
            let k = clamp((d - fxp(3u)) / max(fxp(4u), 1e-4), 0.0, 1.0);
            let spill = fxp(5u);
            if (key.r >= key.g && key.r >= key.b) {
                e.r -= spill * max(e.r - (e.g + e.b) / 2.0, 0.0);
            } else if (key.g >= key.b) {
                e.g -= spill * max(e.g - (e.b + e.r) / 2.0, 0.0);
            } else {
                e.b -= spill * max(e.b - (e.r + e.g) / 2.0, 0.0);
            }
            return vec4<f32>(dec(e), a.a * k);
        }
        case 49u: {
            // Brightness key: 0 threshold, 1 softness, 2 keep dark.
            let l = fx_luma(a);
            let soft = max(fxp(1u), 1e-4);
            var k = (l - fxp(0u)) / soft + 0.5;
            if (fxp(2u) >= 0.5) {
                k = (fxp(0u) - l) / soft + 0.5;
            }
            return fx_fade(a, clamp(k, 0.0, 1.0));
        }
        case 50u: {
            // Colour range key: 0-2 colour, 3 hue, 4 saturation, 5 lightness, 6 softness, 7 invert.
            let key = fx_hsl(fx_colour(0u));
            let c = fx_hsl(enc(a.rgb));
            var dh = abs(c.x - key.x);
            dh = min(dh, 360.0 - dh);
            if (c.y < 1e-4 || key.y < 1e-4) {
                dh = 0.0;
            }
            let m = max(max(dh / max(fxp(3u), 1e-4), abs(c.y - key.y) / max(fxp(4u), 1e-4)), abs(c.z - key.z) / max(fxp(5u), 1e-4));
            var k = clamp((m - 1.0) / max(fxp(6u), 1e-4), 0.0, 1.0);
            if (fxp(7u) >= 0.5) {
                k = 1.0 - k;
            }
            return fx_fade(a, k);
        }
        case 51u: {
            // Matte choke, vertical pass (p0: softness, choke; the kernel = the weights).
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            let b = unpremult(acc);
            let choke = params.p0.y;
            let al = clamp((acc.a - (0.5 + 0.45 * choke)) / (1.0 - 0.9 * abs(choke)) + 0.5, 0.0, 1.0);
            if (al <= 0.0) {
                return vec4<f32>(0.0);
            }
            if (a.a > 0.0) {
                return vec4<f32>(a.rgb, al);
            }
            return vec4<f32>(b.rgb, al);
        }
        case 52u: {
            // Displace: 0-1 shift, 2 map, 3 cloud size, 4 seed, 5 evolution, 6 speed, 7 clock.
            var m = 0.0;
            if (u32(fxp(2u) + 0.5) == 0u) {
                m = fx_luma(a);
            } else {
                let ev = fxp(5u) + fxp(6u) * fxp(7u);
                m = fx_fractal(pos.x / fxp(3u), pos.y / fxp(3u), ev, 3u, 0.5, 0u, u32(fxp(4u) + 0.5));
            }
            let k = 2.0 * m - 1.0;
            return unpremult(sample_bilinear(pos + k * vec2<f32>(fxp(0u), fxp(1u))));
        }
        case 53u: {
            // Wave warp: 0 height, 1 length, 2 direction, 3 speed, 4 phase, 5 shape, 6 clock.
            let ang = radians(fxp(2u));
            let cs = cos(ang);
            let sn = sin(ang);
            let ph = fxp(4u) / 360.0 - fxp(3u) * fxp(6u);
            let f0 = (pos.x * cs + pos.y * sn) / max(fxp(1u), 1.0) + ph;
            let wv = fx_wave(f0 - floor(f0), u32(fxp(5u) + 0.5));
            let amp = fxp(0u);
            return unpremult(sample_bilinear(pos + vec2<f32>(-sn * amp * wv, cs * amp * wv)));
        }
        case 54u: {
            // Colour fringe: 0 amount, 1 angle, 2 mode, 3-4 centre.
            let amount = fxp(0u);
            let ang = radians(fxp(1u));
            var o = vec2<f32>(cos(ang), sin(ang)) * amount;
            if (u32(fxp(2u) + 0.5) == 1u) {
                let c = vec2<f32>(fxp(3u) * wf, fxp(4u) * hf);
                let half_diag = max(sqrt(wf * wf + hf * hf) / 2.0, 1.0);
                o = (pos - c) / half_diag * amount;
            }
            let r = sample_bilinear(pos + o);
            let g = premult(a);
            let b = sample_bilinear(pos - o);
            return unpremult(vec4<f32>(r.r, g.g, b.b, max(max(r.a, g.a), b.a)));
        }
        case 55u: {
            // Old screen: 0 spacing, 1 thickness, 2 darkness, 3 curvature, 4 dark corners,
            // 5 flicker, 6 roll speed, 7 clock.
            let hw = wf / 2.0;
            let hh = hf / 2.0;
            let n = vec2<f32>((pos.x - hw) / hw, (pos.y - hh) / hh);
            let r2 = dot(n, n);
            let kk = 1.0 + fxp(3u) * 0.25 * r2;
            let src = vec2<f32>(hw + n.x * kk * hw, hh + n.y * kk * hh);
            let s = unpremult(fx_bilinear_zero(src));
            if (s.a <= 0.0) {
                return vec4<f32>(0.0);
            }
            let f0 = (src.y + fxp(6u) * fxp(7u)) / fxp(0u);
            let f = f0 - floor(f0);
            let wl = clamp((abs(2.0 * f - 1.0) - 1.0 + fxp(1u)) * 5.0, 0.0, 1.0);
            let frame = u32(i32(floor(fxp(7u) * 24.0)));
            let fl = 1.0 - fxp(5u) * 0.3 * noise_unit(frame, 0u, 31u, 0u);
            let factor = (1.0 - fxp(2u) * wl) * (1.0 - fxp(4u) * clamp(r2 * 0.5, 0.0, 1.0)) * fl;
            return vec4<f32>(dec(clamp(enc(s.rgb) * factor, vec3<f32>(0.0), vec3<f32>(1.0))), s.a);
        }
        case 56u: {
            // Print dots: 0 size, 1 angle, 2 style, 3 colours, 4-6 ink, 7-9 paper.
            if (a.a <= 0.0) {
                return a;
            }
            let ang = radians(fxp(1u));
            let cs = cos(ang);
            let sn = sin(ang);
            let size = fxp(0u);
            let u = pos.x * cs + pos.y * sn;
            let v = -pos.x * sn + pos.y * cs;
            let uc = (floor(u / size) + 0.5) * size;
            let vc = (floor(v / size) + 0.5) * size;
            let cp = vec2<f32>(uc * cs - vc * sn, uc * sn + vc * cs);
            let cell = textureLoad(tex_a, vec2<i32>(clamp_x(i32(floor(cp.x))), clamp_y(i32(floor(cp.y)))), 0);
            let l = fx_luma(cell);
            var cov = 0.0;
            if (u32(fxp(2u) + 0.5) == 1u) {
                cov = clamp((1.0 - l) * size / 2.0 - abs(v - vc) + 0.5, 0.0, 1.0);
            } else {
                let r = sqrt(max(1.0 - l, 0.0)) * size * 0.70710678118654752440;
                cov = clamp(r - length(vec2<f32>(u - uc, v - vc)) + 0.5, 0.0, 1.0);
            }
            var ink = fx_colour(4u);
            if (u32(fxp(3u) + 0.5) == 1u) {
                ink = enc(cell.rgb);
            }
            return vec4<f32>(dec(mix(fx_colour(7u), ink, cov)), a.a);
        }
        case 57u: {
            // Particles: tex_t holds the particles drawn by particles.wgsl (premultiplied),
            // laid over the backdrop.
            let t = textureLoad(tex_t, p, 0);
            return unpremult(t + premult(a) * (1.0 - t.a));
        }
        default: {}
    }
    return a;
}

@fragment
fn fs_h(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    var acc = vec4<f32>(0.0);
    if (KIND == 4u) {
        // Pixelate: mean over this pixel's block along the row.
        let size = i32(params.taps);
        let x0 = (p.x / size) * size;
        let x1 = min(x0 + size, params.size.x);
        for (var sx = x0; sx < x1; sx++) {
            acc += premult(textureLoad(tex_a, vec2<i32>(sx, p.y), 0));
        }
        return acc / f32(x1 - x0);
    }
    // Gaussian / unsharp mask / the glowing part for bloom.
    let r = i32(params.taps);
    if (KIND == 25u || KIND == 26u) {
        // Local contrast / clarity, horizontal pass: (mean brightness, weight sum).
        let centre = textureLoad(tex_a, p, 0);
        let lp = bright(centre);
        var num = 0.0;
        var den = 0.0;
        for (var k = 0; k <= 2 * r; k++) {
            let q = textureLoad(tex_a, vec2<i32>(clamp_x(p.x + k - r), p.y), 0);
            let lq = bright(q);
            var rw = 1.0;
            if (centre.a > 0.0) {
                rw = range_weight(lq - lp);
            }
            let wt = weight(u32(k)) * rw * q.a;
            num += wt * lq;
            den += wt;
        }
        var mean = lp;
        if (den > 0.0) {
            mean = num / den;
        }
        return vec4<f32>(mean, den, 0.0, 0.0);
    }
    if (KIND == 8u) {
        for (var k = 0; k <= 2 * r; k++) {
            acc += weight(u32(k)) * premult(bloom_knee(textureLoad(tex_a, vec2<i32>(clamp_x(p.x + k - r), p.y), 0)));
        }
        return acc;
    }
    for (var k = 0; k <= 2 * r; k++) {
        acc += weight(u32(k)) * src_pm(vec2<i32>(clamp_x(p.x + k - r), p.y));
    }
    return acc;
}

// Middle pass of three-pass filters (Cutout, nvp-raster::cutout::bands): the vertical blur of
// the horizontal pass in tex_t, mixed with a Kuwahara copy of the backdrop (radius p1.x) by
// fidelity (p0.z) / 3, cut into brightness bands. Writes the band in r (15 = fully transparent
// in the backdrop, no vote); whole numbers below 2048 are exact in half floats.
@fragment
fn fs_mid(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    if (textureLoad(tex_a, p, 0).a <= 0.0) {
        return vec4<f32>(15.0, 0.0, 0.0, 0.0);
    }
    let r = i32(params.taps);
    var soft = vec4<f32>(0.0);
    for (var k = 0; k <= 2 * r; k++) {
        soft += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
    }
    let edge = kuwahara_pm(p, i32(params.p1.x + 0.5));
    let t = clamp(round(params.p0.z), 1.0, 3.0) / 3.0;
    let mixed = soft + (edge - soft) * t;
    let levels = clamp(u32(params.p0.x + 0.5), 2u, 8u);
    let y = dot(enc(unpremult(mixed).rgb), vec3<f32>(0.2126, 0.7152, 0.0722));
    let band = min(u32(max(floor(y * f32(levels)), 0.0)), levels - 1u);
    return vec4<f32>(f32(band), 0.0, 0.0, 0.0);
}

// Pass 2 (or 3): finish the filter and mix it in.
@fragment
fn fs_final(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let a = textureLoad(tex_a, p, 0);
    var filtered = a;

    switch (KIND) {
        case 0u: {
            // Gaussian blur, vertical pass.
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            filtered = unpremult(acc);
        }
        case 1u: {
            // Motion blur: mean along a line of whole-pixel steps.
            let half = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var t = -half; t <= half; t++) {
                let tf = f32(t);
                let o = vec2<i32>(i32(floor(tf * params.dir.x + 0.5)), i32(floor(tf * params.dir.y + 0.5)));
                acc += premult(textureLoad(tex_a, vec2<i32>(clamp_x(p.x + o.x), clamp_y(p.y + o.y)), 0));
            }
            filtered = unpremult(acc / f32(2 * half + 1));
        }
        case 2u: {
            // Unsharp mask: add back the difference from the blurred copy (display values).
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            let blurred = unpremult(acc);
            let e = enc(a.rgb);
            let be = enc(blurred.rgb);
            let sharp = clamp(e + params.p0.y * (e - be), vec3<f32>(0.0), vec3<f32>(1.0));
            filtered = vec4<f32>(dec(sharp), a.a);
        }
        case 3u: {
            // Add noise.
            let seed = u32(params.p0.z);
            // The noise belongs to canvas pixels: in a magnified render each one is a block.
            let cpn = canvas_point(pos.xy);
            let ux = u32(max(floor(cpn.x), 0.0));
            let uy = u32(max(floor(cpn.y), 0.0));
            var n: vec3<f32>;
            if (params.p0.y >= 0.5) {
                n = vec3<f32>(noise_unit(ux, uy, 0u, seed) * 2.0 - 1.0);
            } else {
                n = vec3<f32>(
                    noise_unit(ux, uy, 0u, seed) * 2.0 - 1.0,
                    noise_unit(ux, uy, 1u, seed) * 2.0 - 1.0,
                    noise_unit(ux, uy, 2u, seed) * 2.0 - 1.0);
            }
            let e = enc(a.rgb) + vec3<f32>(params.p0.x * 0.5) * n;
            filtered = vec4<f32>(dec(clamp(e, vec3<f32>(0.0), vec3<f32>(1.0))), a.a);
        }
        case 4u: {
            // Pixelate, vertical pass over the row means.
            let size = i32(params.taps);
            let y0 = (p.y / size) * size;
            let y1 = min(y0 + size, params.size.y);
            var acc = vec4<f32>(0.0);
            for (var sy = y0; sy < y1; sy++) {
                acc += textureLoad(tex_t, vec2<i32>(p.x, sy), 0);
            }
            filtered = unpremult(acc / f32(y1 - y0));
        }
        case 5u: {
            // Vignette.
            let w = params.canvas.x;
            let h = params.canvas.y;
            let half_diag = sqrt(w * w + h * h) / 2.0;
            let c = vec2<f32>(w / 2.0, h / 2.0);
            let d = length(canvas_point(pos.xy) - c) / half_diag;
            let edge1 = params.p0.y + max(params.p0.z, 0.001);
            var t = clamp((d - params.p0.y) / (edge1 - params.p0.y), 0.0, 1.0);
            t = t * t * (3.0 - 2.0 * t);
            let factor = max(1.0 + params.p0.x * t, 0.0);
            filtered = vec4<f32>(clamp(a.rgb * factor, vec3<f32>(0.0), vec3<f32>(1.0)), a.a);
        }
        case 6u: {
            // Median of the window, per premultiplied channel.
            let m = median_pm(p, i32(params.taps));
            if (m.a > 0.0) {
                filtered = vec4<f32>(min(m.rgb / m.a, vec3<f32>(1.0)), m.a);
            } else {
                filtered = vec4<f32>(0.0);
            }
        }
        case 7u: {
            // Lens blur: mean over a disc.
            let r = i32(params.taps);
            let limit = r * r + r;
            var acc = vec4<f32>(0.0);
            var count = 0.0;
            for (var dy = -r; dy <= r; dy++) {
                for (var dx = -r; dx <= r; dx++) {
                    if (dx * dx + dy * dy > limit) { continue; }
                    acc += premult(textureLoad(tex_a, vec2<i32>(clamp_x(p.x + dx), clamp_y(p.y + dy)), 0));
                    count += 1.0;
                }
            }
            filtered = unpremult(acc / count);
        }
        case 8u: {
            // Bloom: add the blurred glowing part (premultiplied) back to the picture.
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            filtered = vec4<f32>(clamp(a.rgb + acc.rgb * params.p0.z, vec3<f32>(0.0), vec3<f32>(1.0)), a.a);
        }
        case 9u: {
            // Outer glow: the blurred alpha, made denser, coloured, and laid BEHIND the picture.
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            let gain = 1.0 + 4.0 * params.p1.y;
            let ga = min(acc.a * gain, 1.0) * params.p0.w;
            let under = vec4<f32>(dec(params.p0.rgb) * ga, ga);
            let over = premult(a);
            filtered = unpremult(over + under * (1.0 - a.a));
        }
        case 10u, 11u: {
            // Drop shadow / inner shade: the blurred alpha at the shifted position.
            let r = i32(params.taps);
            let ox = i32(floor(params.p1.z + 0.5));
            let oy = i32(floor(params.p1.w + 0.5));
            let xx = clamp_x(p.x - ox);
            let yy = clamp_y(p.y - oy);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(xx, clamp_y(yy + k - r)), 0);
            }
            let gain = 1.0 + 4.0 * params.p1.y;
            if (KIND == 10u) {
                let ga = min(acc.a * gain, 1.0) * params.p0.w;
                let under = vec4<f32>(dec(params.p0.rgb) * ga, ga);
                let over = premult(a);
                filtered = unpremult(over + under * (1.0 - a.a));
            } else if (a.a > 0.0) {
                let k = clamp((1.0 - acc.a) * gain, 0.0, 1.0) * params.p0.w;
                filtered = vec4<f32>(a.rgb + (dec(params.p0.rgb) - a.rgb) * k, a.a);
            }
        }
        case 12u: {
            // Colour overlay.
            if (a.a > 0.0) {
                filtered = vec4<f32>(a.rgb + (dec(params.p0.rgb) - a.rgb) * params.p0.w, a.a);
            }
        }
        case 13u: {
            // Stroke: the outside part behind the picture, the inside part on top.
            let width = i32(params.taps);
            let pos = u32(floor(params.p1.y + 0.5));
            var r_out = width;
            var r_in = 0;
            if (pos == 1u) {
                r_out = 0;
                r_in = width;
            } else if (pos == 2u) {
                r_out = width / 2;
                r_in = width / 2;
            }
            let lin = dec(params.p0.rgb);
            var px = a;
            if (r_in > 0 && px.a > 0.0) {
                let limit = r_in * r_in + r_in;
                var lo = 1.0;
                for (var dy = -r_in; dy <= r_in; dy++) {
                    for (var dx = -r_in; dx <= r_in; dx++) {
                        if (dx * dx + dy * dy > limit) { continue; }
                        lo = min(lo, textureLoad(tex_a, vec2<i32>(clamp_x(p.x + dx), clamp_y(p.y + dy)), 0).a);
                    }
                }
                let k = (1.0 - lo) * params.p0.w;
                px = vec4<f32>(px.rgb + (lin - px.rgb) * k, px.a);
            }
            if (r_out > 0) {
                let limit = r_out * r_out + r_out;
                var hi = 0.0;
                for (var dy = -r_out; dy <= r_out; dy++) {
                    for (var dx = -r_out; dx <= r_out; dx++) {
                        if (dx * dx + dy * dy > limit) { continue; }
                        hi = max(hi, src_pm(vec2<i32>(clamp_x(p.x + dx), clamp_y(p.y + dy))).a);
                    }
                }
                let ga = hi * params.p0.w;
                let under = vec4<f32>(lin * ga, ga);
                let over = premult(px);
                px = unpremult(over + under * (1.0 - px.a));
            }
            filtered = px;
        }
        case 14u: {
            // Gradient overlay (p0.xyz from, p1.xyz to, p1.z opacity, p1.w angle, p2 bounds).
            if (a.a > 0.0) {
                var b = params.p2;
                if (b.z <= b.x || b.w <= b.y) {
                    b = vec4<f32>(0.0, 0.0, params.canvas.x, params.canvas.y);
                }
                let c_from = vec3<f32>(params.p0.x, params.p0.y, params.p0.z);
                let c_to = vec3<f32>(params.p0.w, params.p1.x, params.p1.y);
                let ang = radians(params.p1.w);
                let cs = cos(ang);
                let sn = sin(ang);
                let half = max((abs(cs) * (b.z - b.x) + abs(sn) * (b.w - b.y)) / 2.0, 0.001);
                let q = canvas_point(pos.xy) - vec2<f32>((b.x + b.z) / 2.0, (b.y + b.w) / 2.0);
                let t = clamp(0.5 + (q.x * cs + q.y * sn) / (2.0 * half), 0.0, 1.0);
                filtered = mix_in(a, dec(mix(c_from, c_to, t)), params.p1.z);
            }
        }
        case 15u: {
            // Pattern overlay (p0: kind, scale, angle, opacity; p1.xyz colour A; p1.w, p2.xy colour B).
            if (a.a > 0.0) {
                let ang = radians(params.p0.z);
                let q = canvas_point(pos.xy);
                let t = pattern_value(u32(params.p0.x + 0.5), max(params.p0.y, 2.0), cos(ang), sin(ang), q.x, q.y);
                let ca = vec3<f32>(params.p1.x, params.p1.y, params.p1.z);
                let cb = vec3<f32>(params.p1.w, params.p2.x, params.p2.y);
                filtered = mix_in(a, dec(mix(ca, cb, t)), params.p0.w);
            }
        }
        case 16u, 17u: {
            // Satin / bevel: the blurred alpha at the position shifted one way and the other.
            let r = i32(params.taps);
            var ox = i32(floor(params.p1.z + 0.5));
            var oy = i32(floor(params.p1.w + 0.5));
            if (KIND == 17u) {
                ox = i32(floor(params.p2.z + 0.5));
                oy = i32(floor(params.p2.w + 0.5));
            }
            var first = 0.0;
            var second = 0.0;
            for (var pn = 0; pn < 2; pn++) {
                var sgn = 1;
                if (pn == 1) { sgn = -1; }
                let xx = clamp_x(p.x - sgn * ox);
                let yy = clamp_y(p.y - sgn * oy);
                var acc = 0.0;
                for (var k = 0; k <= 2 * r; k++) {
                    acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(xx, clamp_y(yy + k - r)), 0).a;
                }
                if (pn == 0) { first = acc; } else { second = acc; }
            }
            if (a.a > 0.0) {
                if (KIND == 16u) {
                    let gain = 1.0 + 4.0 * params.p1.y;
                    let d = clamp(abs(first - second) * gain, 0.0, 1.0) * params.p0.w;
                    filtered = mix_in(a, dec(params.p0.rgb), d);
                } else {
                    // first = alpha at p - d, second = alpha at p + d; the slope towards the light.
                    let slope = (second - first) * params.p2.y;
                    let lit = clamp(slope, 0.0, 1.0) * params.p1.z;
                    let dark = clamp(-slope, 0.0, 1.0) * params.p1.w;
                    let hi = dec(params.p0.rgb);
                    let sh = dec(vec3<f32>(params.p0.w, params.p1.x, params.p1.y));
                    filtered = mix_in(mix_in(a, hi, lit), sh, dark);
                }
            }
        }
        case 18u: {
            // High pass: the picture minus its blur plus mid grey (display values).
            let r = i32(params.taps);
            var acc = vec4<f32>(0.0);
            for (var k = 0; k <= 2 * r; k++) {
                acc += weight(u32(k)) * textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
            }
            let blurred = unpremult(acc);
            if (a.a > 0.0) {
                let d = clamp(enc(a.rgb) - enc(blurred.rgb) + vec3<f32>(0.5), vec3<f32>(0.0), vec3<f32>(1.0));
                filtered = vec4<f32>(dec(d), a.a);
            }
        }
        case 25u, 26u: {
            // Local contrast / clarity, vertical pass, then add the detail (display values).
            if (a.a > 0.0) {
                let r = i32(params.taps);
                let lp = bright(a);
                var num = 0.0;
                var den = 0.0;
                for (var k = 0; k <= 2 * r; k++) {
                    let t = textureLoad(tex_t, vec2<i32>(p.x, clamp_y(p.y + k - r)), 0);
                    let wt = weight(u32(k)) * range_weight(t.r - lp) * t.g;
                    num += wt * t.r;
                    den += wt;
                }
                var blurred = lp;
                if (den > 0.000001) {
                    blurred = num / den;
                }
                var gain = params.p0.y;
                if (KIND == 26u) {
                    gain = gain * 4.0 * lp * (1.0 - lp);
                }
                let e = enc(a.rgb) + vec3<f32>(gain * (lp - blurred));
                filtered = vec4<f32>(dec(clamp(e, vec3<f32>(0.0), vec3<f32>(1.0))), a.a);
            }
        }
        case 19u: {
            // Emboss: Sobel slope of the brightness along the angle (p0.x), scaled by depth (p0.y).
            if (a.a > 0.0) {
                let ang = radians(params.p0.x);
                let cs = cos(ang);
                let sn = sin(ang);
                let gx = (relief_height(p.x + 1, p.y - 1) + 2.0 * relief_height(p.x + 1, p.y) + relief_height(p.x + 1, p.y + 1))
                    - (relief_height(p.x - 1, p.y - 1) + 2.0 * relief_height(p.x - 1, p.y) + relief_height(p.x - 1, p.y + 1));
                let gy = (relief_height(p.x - 1, p.y + 1) + 2.0 * relief_height(p.x, p.y + 1) + relief_height(p.x + 1, p.y + 1))
                    - (relief_height(p.x - 1, p.y - 1) + 2.0 * relief_height(p.x, p.y - 1) + relief_height(p.x + 1, p.y - 1));
                let v = clamp(0.5 + params.p0.y * (gx * cs + gy * sn) / 8.0, 0.0, 1.0);
                filtered = vec4<f32>(dec(vec3<f32>(v)), a.a);
            }
        }
        case 20u: {
            // Ripple (p0: amplitude, wavelength, phase in degrees, axis). Distortions are not
            // done in a magnified render (detail::supported refuses them), so pos is the canvas.
            let len = max(params.p0.y, 1.0);
            let ph = params.p0.z / 360.0;
            let axis = u32(params.p0.w + 0.5);
            var dx = 0.0;
            var dy = 0.0;
            if (axis != 2u) { dx = params.p0.x * ripple_wave(pos.y, len, ph); }
            if (axis != 1u) { dy = params.p0.x * ripple_wave(pos.x, len, ph); }
            filtered = unpremult(sample_bilinear(vec2<f32>(pos.x + dx, pos.y + dy)));
        }
        case 21u: {
            // Twirl (p0: angle, extent, centre x, y).
            let cw = f32(params.size.x);
            let ch = f32(params.size.y);
            let o = vec2<f32>(params.p0.z * cw, params.p0.w * ch);
            let reach = max(params.p0.y * min(cw, ch) / 2.0, 1.0);
            let d = pos.xy - o;
            let r = length(d);
            if (r < reach) {
                let t = 1.0 - r / reach;
                let ang = radians(params.p0.x) * t * t;
                let sn = sin(ang);
                let cs = cos(ang);
                filtered = unpremult(sample_bilinear(o + vec2<f32>(d.x * cs - d.y * sn, d.x * sn + d.y * cs)));
            }
        }
        case 22u: {
            // Spherize (p0: amount, extent, centre x, y).
            let cw = f32(params.size.x);
            let ch = f32(params.size.y);
            let o = vec2<f32>(params.p0.z * cw, params.p0.w * ch);
            let reach = max(params.p0.y * min(cw, ch) / 2.0, 1.0);
            let d = pos.xy - o;
            let r = length(d) / reach;
            if (r < 1.0 && r > 0.0) {
                let k = pow(r, exp(params.p0.x)) / r;
                filtered = unpremult(sample_bilinear(o + d * k));
            }
        }
        case 23u: {
            // Dust and Scratches: the window median where it is far from the pixel (p0.y =
            // threshold), the pixel itself elsewhere. Same median as above.
            let m = median_pm(p, i32(params.taps));
            let own = premult(a);
            let d = abs(own - m);
            if (max(max(d.x, d.y), max(d.z, d.w)) > params.p0.y) {
                if (m.a > 0.0) {
                    filtered = vec4<f32>(min(m.rgb / m.a, vec3<f32>(1.0)), m.a);
                } else {
                    filtered = vec4<f32>(0.0);
                }
            }
        }
        case 24u: {
            // Oil Paint (Kuwahara): the mean of the quietest of four quadrants.
            filtered = unpremult(kuwahara_pm(p, i32(params.taps)));
        }
        case 28u: {
            // Cutout, step 3 (nvp-raster::cutout::regions): the band most common in the disc of
            // radius p0.w (ties to the LOWEST band; tex_t holds the bands, 15 = no vote) and the
            // alpha-weighted mean original colour of that band, posterised to 2 * levels values.
            if (a.a > 0.0) {
                let levels = clamp(u32(params.p0.x + 0.5), 2u, 8u);
                let r = i32(params.p0.w + 0.5);
                let limit = r * r + r;
                var counts = array<u32, 8>(0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u);
                var sums: array<vec4<f32>, 8>;
                for (var i = 0; i < 8; i++) {
                    sums[i] = vec4<f32>(0.0);
                }
                for (var dy = -r; dy <= r; dy++) {
                    for (var dx = -r; dx <= r; dx++) {
                        if (dx * dx + dy * dy > limit) {
                            continue;
                        }
                        let q = vec2<i32>(clamp_x(p.x + dx), clamp_y(p.y + dy));
                        let b = u32(textureLoad(tex_t, q, 0).r + 0.5);
                        if (b >= levels) {
                            continue;
                        }
                        counts[b] = counts[b] + 1u;
                        sums[b] = sums[b] + premult(textureLoad(tex_a, q, 0));
                    }
                }
                var win = 0u;
                for (var b = 1u; b < levels; b++) {
                    if (counts[b] > counts[win]) {
                        win = b;
                    }
                }
                let s = sums[win];
                if (s.a > 0.0) {
                    let n = f32(2u * levels - 1u);
                    let e = enc(clamp(s.rgb / s.a, vec3<f32>(0.0), vec3<f32>(1.0)));
                    filtered = vec4<f32>(dec(floor(e * n + vec3<f32>(0.5)) / n), a.a);
                }
            }
        }
        case 29u: {
            // Lens flare: the light of every element at this pixel's canvas point.
            let q = canvas_point(pos.xy);
            let n = min(u32(weight(0u) + 0.5), 48u);
            var light = vec3<f32>(0.0);
            for (var i = 0u; i < n; i++) {
                light += flare_element(i, q);
            }
            if (max(light.r, max(light.g, light.b)) > 0.0) {
                if (params.encoded == 1u) {
                    // The light is linear; on encoded working values it is laid on as it is
                    // shown, so a flare over black looks the same in both blend spaces.
                    let v = clamp(light, vec3<f32>(0.0), vec3<f32>(1.0));
                    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
                    light = select(hi, v * 12.92, v <= vec3<f32>(0.0031308));
                }
                filtered = flare_over(a, light);
            }
        }
        case 30u: {
            // Sticker outline (nvp-raster::sticker): tex_t holds the coverage of the rings made
            // by sticker.wgsl (r: inner ring, g: both); p0 = colour and opacity of the inner
            // ring, p1.yzw = colour of the outer ring, p2.x = its opacity. Laid BEHIND the
            // picture, the outer ring beneath the inner one.
            let cov = textureLoad(tex_t, p, 0);
            let a1 = cov.r * params.p0.w;
            let a2 = cov.g * params.p2.x;
            let ring1 = vec4<f32>(dec(params.p0.rgb) * a1, a1);
            let ring2 = vec4<f32>(dec(params.p1.yzw) * a2, a2);
            let under = ring1 + ring2 * (1.0 - a1);
            filtered = unpremult(premult(a) + under * (1.0 - a.a));
        }
        case 31u: {
            // Luma to alpha (nvp-raster filter.rs): alpha times the displayed brightness.
            let d = enc(a.rgb);
            filtered = vec4<f32>(a.rgb, a.a * (0.2126 * d.r + 0.7152 * d.g + 0.0722 * d.b));
        }
        case 58u: {
            // Colour transform (nvp-raster filter.rs, nvp_core::scene): the matrix between two
            // linear working spaces, from the kernel buffer row by row. In an sRGB-blended
            // document the working values are decoded first and encoded (clamped) after.
            var c = a.rgb;
            if (params.encoded == 1u) {
                let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
                c = select(pow((v + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), v / 12.92, v <= vec3<f32>(0.04045));
            }
            c = vec3<f32>(
                weight(0u) * c.r + weight(1u) * c.g + weight(2u) * c.b,
                weight(3u) * c.r + weight(4u) * c.g + weight(5u) * c.b,
                weight(6u) * c.r + weight(7u) * c.g + weight(8u) * c.b);
            if (params.encoded == 1u) {
                let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
                c = select(1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055), v * 12.92, v <= vec3<f32>(0.0031308));
            }
            filtered = vec4<f32>(c, a.a);
        }
        case 100u: {
            // Fill layer, solid: p0 = colour and alpha.
            filtered = vec4<f32>(dec(params.p0.rgb), params.p0.a);
        }
        case 101u: {
            // Fill layer, gradient (nvp-raster::fill_layer::gradient_t and nvp_core::fill::gradient_at):
            // p0 = shape, angle, scale in percent, reverse; p1.xy = centre as fractions of the canvas;
            // the stops are in the kernel buffer: count, then position, r, g, b, a for each.
            let cw = params.canvas.x;
            let ch = params.canvas.y;
            let q = canvas_point(pos.xy);
            let ang = radians(params.p0.y);
            let cs = cos(ang);
            let sn = sin(ang);
            let d = q - vec2<f32>(params.p1.x * cw, params.p1.y * ch);
            let k = params.p0.z / 100.0;
            let shape = u32(params.p0.x + 0.5);
            var t = 0.0;
            let half = max((abs(cs) * cw + abs(sn) * ch) / 2.0 * k, 0.001);
            let lin = 0.5 + (d.x * cs + d.y * sn) / (2.0 * half);
            if (shape == 0u) {
                t = lin;
            } else if (shape == 1u) {
                t = length(d) / max(length(vec2<f32>(cw, ch)) / 2.0 * k, 0.001);
            } else if (shape == 2u) {
                t = abs(2.0 * lin - 1.0);
            } else if (shape == 3u) {
                let u = d.x * cs + d.y * sn;
                let v = -d.x * sn + d.y * cs;
                t = (abs(u) + abs(v)) / max((cw + ch) / 2.0 * k, 0.001);
            } else if (shape == 4u) {
                // Angle (conic): once round the centre, starting at the angle.
                let turn = (atan2(d.y, d.x) - ang) / 6.283185307;
                t = turn - floor(turn);
            } else {
                // Noise: four octaves of value noise; p1.z = seed, p1.w = roughness.
                let u = d.x * cs + d.y * sn;
                let v = -d.x * sn + d.y * cs;
                let cell = max(min(cw, ch) * 0.25 * k, 2.0);
                var sum = 0.0;
                var norm = 0.0;
                var amp = 1.0;
                var freq = 1.0 / cell;
                for (var o = 0u; o < 4u; o++) {
                    sum += amp * value_noise(u * freq, v * freq, o, u32(params.p1.z + 0.5));
                    norm += amp;
                    amp = amp * params.p1.w;
                    freq = freq * 2.0;
                }
                t = (sum / norm - 0.5) * 1.5 + 0.5;
            }
            t = clamp(t, 0.0, 1.0);
            if (params.p0.w > 0.5) { t = 1.0 - t; }
            let n = u32(weight(0u) + 0.5);
            var c = vec4<f32>(weight(2u), weight(3u), weight(4u), weight(5u));
            if (t > weight(1u)) {
                let last = 1u + (n - 1u) * 5u;
                if (t >= weight(last)) {
                    c = vec4<f32>(weight(last + 1u), weight(last + 2u), weight(last + 3u), weight(last + 4u));
                } else {
                    var i = 0u;
                    loop {
                        if (i + 2u >= n || t < weight(1u + (i + 1u) * 5u)) { break; }
                        i = i + 1u;
                    }
                    let b0 = 1u + i * 5u;
                    let b1 = b0 + 5u;
                    let f = (t - weight(b0)) / max(weight(b1) - weight(b0), 0.000001);
                    let c0 = vec4<f32>(weight(b0 + 1u), weight(b0 + 2u), weight(b0 + 3u), weight(b0 + 4u));
                    let c1 = vec4<f32>(weight(b1 + 1u), weight(b1 + 2u), weight(b1 + 3u), weight(b1 + 4u));
                    c = c0 + (c1 - c0) * f;
                }
            }
            filtered = vec4<f32>(dec(c.rgb), c.a);
        }
        case 102u: {
            // Fill layer, built-in pattern: p0 = kind, scale, angle; p1 = colour A, offset x; p2 = colour B, offset y.
            let ang = radians(params.p0.z);
            let q = canvas_point(pos.xy) - vec2<f32>(params.p1.w, params.p2.w);
            let v = pattern_value(u32(params.p0.x + 0.5), params.p0.y, cos(ang), sin(ang), q.x, q.y);
            let ca = vec3<f32>(params.p1.x, params.p1.y, params.p1.z);
            let cb = vec3<f32>(params.p2.x, params.p2.y, params.p2.z);
            filtered = vec4<f32>(dec(mix(ca, cb, v)), 1.0);
        }
        case 103u: {
            // Fill layer, picture pattern: p0 = scale, angle, offset x, y; p1.xy = picture size;
            // the picture is tex_t (sRGB, straight alpha).
            let ang = radians(params.p0.y);
            let q = canvas_point(pos.xy) - vec2<f32>(params.p0.z, params.p0.w);
            let u = (q.x * cos(ang) + q.y * sin(ang)) / params.p0.x - 0.5;
            let v = (-q.x * sin(ang) + q.y * cos(ang)) / params.p0.x - 0.5;
            let fu = floor(u);
            let fv = floor(v);
            let a = u - fu;
            let b = v - fv;
            let iw = i32(params.p1.x + 0.5);
            let ih = i32(params.p1.y + 0.5);
            let i0 = i32(fu);
            let j0 = i32(fv);
            let p00 = pattern_texel(i0, j0, iw, ih);
            let p10 = pattern_texel(i0 + 1, j0, iw, ih);
            let p01 = pattern_texel(i0, j0 + 1, iw, ih);
            let p11 = pattern_texel(i0 + 1, j0 + 1, iw, ih);
            let top = p00 + (p10 - p00) * a;
            let bottom = p01 + (p11 - p01) * a;
            filtered = unpremult(top + (bottom - top) * b);
        }
        case 32u, 33u, 34u, 35u, 36u, 37u, 38u, 39u, 40u, 41u, 42u, 43u, 44u, 45u, 46u, 47u, 48u, 49u, 50u, 51u, 52u, 53u, 54u, 55u, 56u, 57u: {
            // The effects library.
            filtered = fx_effect(pos.xy, a);
        }
        default: {}
    }

    var weight_mix = params.opacity;
    if (params.mask_enabled == 1u) {
        let cp = vec2<f32>(
            params.mxf0.x * (pos.x) + params.mxf0.z * (pos.y) + params.mxf1.x,
            params.mxf0.y * (pos.x) + params.mxf0.w * (pos.y) + params.mxf1.y);
        let mq = vec2<i32>(floor(cp)) - params.mask_origin;
        var m = params.mask_default;
        if (mq.x >= 0 && mq.y >= 0 && mq.x < params.mask_size.x && mq.y < params.mask_size.y) {
            m = textureLoad(mask_tex, mq, 0).r;
        }
        weight_mix = weight_mix * m;
    }
    if (weight_mix <= 0.0) {
        return a;
    }
    let pa = premult(a);
    let pf = premult(filtered);
    return unpremult(pa + (pf - pa) * weight_mix);
}
