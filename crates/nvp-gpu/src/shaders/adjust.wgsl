// Colour adjustment layers. Mirrors nvp-core::adjust (the CPU reference); `kind` is the index in
// nvp_core::adjust::KINDS and p0/p1 are Adjustment::params() padded with zeros.

struct Params {
    kind: u32,
    opacity: f32,
    mask_enabled: u32,
    hdr: u32,                  // 1 = a floating-point document: exposure may exceed white
    mask_origin: vec2<i32>,
    mask_size: vec2<i32>,
    mask_default: f32,
    encoded: u32,              // 1: an sRGB-blended document (the backdrop holds encoded values)
    pad2: u32,
    pad3: u32,
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    mxf0: vec4<f32>,           // target pixel -> canvas point (a, b, c, d)
    mxf1: vec4<f32>,           // and its offset (tx, ty)
    lut: array<vec4<f32>, 256>,
}

@group(0) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var mask_tex: texture_2d<f32>;
@group(0) @binding(4) var lut3d_tex: texture_3d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn enc(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, v <= vec3<f32>(0.0031308));
}

fn dec(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = v / 12.92;
    let hi = pow((v + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, v <= vec3<f32>(0.04045));
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if (d <= 1e-6) {
        return vec3<f32>(0.0, 0.0, l);
    }
    let s = d / max(1.0 - abs(2.0 * l - 1.0), 1e-6);
    var h: f32;
    if (mx == c.r) {
        h = (((c.g - c.b) / d) % 6.0 + 6.0) % 6.0;
    } else if (mx == c.g) {
        h = (c.b - c.r) / d + 2.0;
    } else {
        h = (c.r - c.g) / d + 4.0;
    }
    return vec3<f32>(h / 6.0, clamp(s, 0.0, 1.0), l);
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> vec3<f32> {
    let c = (1.0 - abs(2.0 * l - 1.0)) * s;
    let hp = (h - floor(h)) * 6.0;
    let x = c * (1.0 - abs(hp % 2.0 - 1.0));
    var rgb: vec3<f32>;
    switch (u32(hp)) {
        case 0u: { rgb = vec3<f32>(c, x, 0.0); }
        case 1u: { rgb = vec3<f32>(x, c, 0.0); }
        case 2u: { rgb = vec3<f32>(0.0, c, x); }
        case 3u: { rgb = vec3<f32>(0.0, x, c); }
        case 4u: { rgb = vec3<f32>(x, 0.0, c); }
        default: { rgb = vec3<f32>(c, 0.0, x); }
    }
    return rgb + vec3<f32>(l - c / 2.0);
}

fn lut_read(v: f32, ch: u32) -> f32 {
    let pos = clamp(v, 0.0, 1.0) * 255.0;
    let i = min(u32(floor(pos)), 254u);
    let f = pos - f32(i);
    let a = params.lut[i][ch];
    let b = params.lut[i + 1u][ch];
    return a + (b - a) * f;
}

// Settings of the kinds with more than 12 numbers (gradient map, channel mixer, selective
// colour) come in the same array as the curve table: ext(i) is Adjustment::params()[i].
fn ext(i: u32) -> f32 {
    return params.lut[i / 4u][i % 4u];
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn tone_shift(v: vec3<f32>, a: f32, w: f32) -> vec3<f32> {
    if (a >= 0.0) {
        return v + (vec3<f32>(1.0) - v) * (a * w * 0.5);
    }
    return v + v * (a * w * 0.5);
}

fn map_color(t: f32) -> vec3<f32> {
    let n = u32(ext(0u));
    let c0 = vec3<f32>(ext(2u), ext(3u), ext(4u));
    if (t <= ext(1u)) {
        return c0;
    }
    let last = 1u + (n - 1u) * 4u;
    if (t >= ext(last)) {
        return vec3<f32>(ext(last + 1u), ext(last + 2u), ext(last + 3u));
    }
    var k = 0u;
    loop {
        if (k + 2u >= n || t < ext(1u + (k + 1u) * 4u)) {
            break;
        }
        k = k + 1u;
    }
    let ia = 1u + k * 4u;
    let ib = ia + 4u;
    let a = vec3<f32>(ext(ia + 1u), ext(ia + 2u), ext(ia + 3u));
    let b = vec3<f32>(ext(ib + 1u), ext(ib + 2u), ext(ib + 3u));
    let f = clamp((t - ext(ia)) / max(ext(ib) - ext(ia), 1e-6), 0.0, 1.0);
    return a + (b - a) * f;
}

fn adjust(kind: u32, p0: vec4<f32>, p1: vec4<f32>, p2: vec4<f32>, lin: vec3<f32>) -> vec3<f32> {
    if (kind == 1u) {
        // Exposure works in linear light.
        var l = lin * exp2(p0.x) + vec3<f32>(p0.y);
        if (params.hdr == 1u) {
            l = max(l, vec3<f32>(0.0));
        } else {
            l = clamp(l, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        return pow(l, vec3<f32>(1.0 / max(p0.z, 0.01)));
    }
    let e = enc(lin);
    var out: vec3<f32>;
    switch (kind) {
        case 0u: {
            // Brightness / contrast.
            let k = clamp(tan((p0.y + 1.0) * 3.14159265358979 / 4.0), 0.0, 1000.0);
            out = clamp((e - vec3<f32>(0.5)) * k + vec3<f32>(0.5 + p0.x), vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 2u: {
            // Levels: in_black, in_white, gamma, out_black in p0; out_white in p1.x.
            let span = max(p0.y - p0.x, 1e-4);
            let t = pow(clamp((e - vec3<f32>(p0.x)) / span, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / max(p0.z, 0.01)));
            out = clamp(vec3<f32>(p0.w) + t * (p1.x - p0.w), vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 3u: {
            // Hue / saturation / lightness.
            let hsl = rgb_to_hsl(e);
            let h = hsl.x + p0.x / 360.0;
            let s = clamp(hsl.y * (1.0 + p0.y), 0.0, 1.0);
            var l: f32;
            if (p0.z >= 0.0) {
                l = hsl.z + (1.0 - hsl.z) * p0.z;
            } else {
                l = hsl.z * (1.0 + p0.z);
            }
            out = hsl_to_rgb(h, s, clamp(l, 0.0, 1.0));
        }
        case 4u: {
            let g = clamp(e.r * p0.x + e.g * p0.y + e.b * p0.z, 0.0, 1.0);
            out = vec3<f32>(g);
        }
        case 5u: { out = vec3<f32>(1.0) - e; }
        case 6u: {
            let l = 0.2126 * e.r + 0.7152 * e.g + 0.0722 * e.b;
            out = vec3<f32>(select(0.0, 1.0, l >= p0.x));
        }
        case 7u: {
            let n = max(p0.x, 1.0) - 1.0;
            out = clamp(floor(e * n + vec3<f32>(0.5)) / n, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 8u: {
            out = vec3<f32>(lut_read(e.r, 0u), lut_read(e.g, 1u), lut_read(e.b, 2u));
        }
        case 10u: {
            // Vibrance / saturation.
            let lw = vec3<f32>(0.2126, 0.7152, 0.0722);
            let l = dot(e, lw);
            let sat = max(e.r, max(e.g, e.b)) - min(e.r, min(e.g, e.b));
            let factor = max((1.0 + p0.x * (1.0 - sat)) * (1.0 + p0.y), 0.0);
            out = clamp(vec3<f32>(l) + (e - vec3<f32>(l)) * factor, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 11u: {
            // Gradient map: the stops are in ext(): count, then position and colour each.
            out = map_color(clamp(luma(e), 0.0, 1.0));
        }
        case 12u: {
            // Channel mixer: matrix rows 0..8, constants 9..11, monochrome 12.
            let r0 = clamp(dot(e, vec3<f32>(ext(0u), ext(1u), ext(2u))) + ext(9u), 0.0, 1.0);
            if (ext(12u) >= 0.5) {
                out = vec3<f32>(r0);
            } else {
                let r1 = clamp(dot(e, vec3<f32>(ext(3u), ext(4u), ext(5u))) + ext(10u), 0.0, 1.0);
                let r2 = clamp(dot(e, vec3<f32>(ext(6u), ext(7u), ext(8u))) + ext(11u), 0.0, 1.0);
                out = vec3<f32>(r0, r1, r2);
            }
        }
        case 13u: {
            // Photo filter: colour p0.xyz, density p0.w, preserve luminosity p1.x.
            out = e + (e * p0.xyz - e) * p0.w;
            if (p1.x >= 0.5) {
                out = out + vec3<f32>(luma(e) - luma(out));
            }
            out = clamp(out, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 14u: {
            // Selective colour: nine ranges of (c, m, y, k) in ext(0..35), relative in ext(36).
            let mx = max(e.r, max(e.g, e.b));
            let mn = min(e.r, min(e.g, e.b));
            let chroma = mx - mn;
            let hue = rgb_to_hsl(e).x * 360.0;
            var w: array<f32, 9>;
            for (var i = 0u; i < 6u; i = i + 1u) {
                var d = abs(hue - 60.0 * f32(i));
                d = min(d, 360.0 - d);
                w[i] = max(1.0 - d / 60.0, 0.0) * chroma;
            }
            w[6] = clamp((mn - 0.5) * 2.0, 0.0, 1.0);
            w[7] = (1.0 - chroma) * (1.0 - abs(mx + mn - 1.0));
            w[8] = clamp((0.5 - mx) * 2.0, 0.0, 1.0);
            let relative = ext(36u) >= 0.5;
            var dk = 0.0;
            for (var i = 0u; i < 9u; i = i + 1u) {
                dk = dk + w[i] * ext(i * 4u + 3u);
            }
            var res = vec3<f32>(0.0);
            for (var c = 0u; c < 3u; c = c + 1u) {
                var d = 0.0;
                for (var i = 0u; i < 9u; i = i + 1u) {
                    d = d + w[i] * ext(i * 4u + c);
                }
                let ink0 = 1.0 - e[c];
                var ink = ink0 + d;
                if (relative) {
                    ink = ink0 + d * ink0;
                }
                ink = clamp(ink, 0.0, 1.0);
                let v = 1.0 - ink;
                var v2 = v - dk;
                if (relative) {
                    v2 = v - dk * v;
                }
                res[c] = clamp(v2, 0.0, 1.0);
            }
            out = res;
        }
        case 15u: {
            // Shadows / highlights: shadows p0.x, highlights p0.y, width p0.z. The tone is
            // halfway between luma and the brightest channel (nvp-core adjust::sh_tone).
            let l = 0.5 * (luma(e) + max(e.r, max(e.g, e.b)));
            let wd = max(p0.z, 0.05);
            let ts = clamp(1.0 - l / wd, 0.0, 1.0);
            let ws = ts * ts * (3.0 - 2.0 * ts);
            let th = clamp((l - (1.0 - wd)) / wd, 0.0, 1.0);
            let wh = th * th * (3.0 - 2.0 * th);
            out = clamp(tone_shift(tone_shift(e, p0.x, ws), p0.y, wh), vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 16u: {
            // 3D look-up table (nvp-core::lut3d::Lut3d::sample): p0 = size, intensity,
            // domain min x y; p1 = domain min z, domain max x y z. Trilinear by hand so the
            // steps are the CPU's: along red, then green, then blue.
            let n = i32(p0.x + 0.5);
            let top = f32(n - 1);
            let dmin = vec3<f32>(p0.z, p0.w, p1.x);
            let dmax = vec3<f32>(p1.y, p1.z, p1.w);
            let t = clamp((e - dmin) / (dmax - dmin), vec3<f32>(0.0), vec3<f32>(1.0)) * top;
            let lo = min(floor(t), vec3<f32>(top));
            let f = t - lo;
            let i0 = vec3<i32>(lo);
            let i1 = min(i0 + vec3<i32>(1), vec3<i32>(n - 1));
            let c000 = textureLoad(lut3d_tex, vec3<i32>(i0.x, i0.y, i0.z), 0).rgb;
            let c100 = textureLoad(lut3d_tex, vec3<i32>(i1.x, i0.y, i0.z), 0).rgb;
            let c010 = textureLoad(lut3d_tex, vec3<i32>(i0.x, i1.y, i0.z), 0).rgb;
            let c110 = textureLoad(lut3d_tex, vec3<i32>(i1.x, i1.y, i0.z), 0).rgb;
            let c001 = textureLoad(lut3d_tex, vec3<i32>(i0.x, i0.y, i1.z), 0).rgb;
            let c101 = textureLoad(lut3d_tex, vec3<i32>(i1.x, i0.y, i1.z), 0).rgb;
            let c011 = textureLoad(lut3d_tex, vec3<i32>(i0.x, i1.y, i1.z), 0).rgb;
            let c111 = textureLoad(lut3d_tex, vec3<i32>(i1.x, i1.y, i1.z), 0).rgb;
            let b0 = mix(mix(c000, c100, f.x), mix(c010, c110, f.x), f.y);
            let b1 = mix(mix(c001, c101, f.x), mix(c011, c111, f.x), f.y);
            let looked = mix(b0, b1, f.z);
            out = clamp(e + (looked - e) * p0.y, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 17u: {
            // Lab tone (nvp-core::adjust::lab_tone): lightness gain p0.x, a shift p0.y,
            // b shift p0.z, chroma p0.w. D65 white, sRGB primaries.
            let lin = dec(e);
            let xyz = vec3<f32>(
                dot(lin, vec3<f32>(0.4124564, 0.3575761, 0.1804375)),
                dot(lin, vec3<f32>(0.2126729, 0.7151522, 0.0721750)),
                dot(lin, vec3<f32>(0.0193339, 0.1191920, 0.9503041)));
            let wp = vec3<f32>(0.95047, 1.0, 1.08883);
            let eps = 216.0 / 24389.0;
            let kappa = 24389.0 / 27.0;
            let t = xyz / wp;
            let ft = select((kappa * t + vec3<f32>(16.0)) / 116.0, pow(t, vec3<f32>(1.0 / 3.0)), t > vec3<f32>(eps));
            let l0 = 116.0 * ft.y - 16.0;
            let a0 = 500.0 * (ft.x - ft.y);
            let b0 = 200.0 * (ft.y - ft.z);
            let l1 = clamp(l0 * (1.0 + p0.x), 0.0, 100.0);
            let scale = 1.0 + p0.w;
            let a1 = a0 * scale + p0.y * 64.0;
            let b1 = b0 * scale + p0.z * 64.0;
            let fy = (l1 + 16.0) / 116.0;
            let g = vec3<f32>(fy + a1 / 500.0, fy, fy - b1 / 200.0);
            let g3 = g * g * g;
            let inv = select((116.0 * g - vec3<f32>(16.0)) / kappa, g3, g3 > vec3<f32>(eps));
            let xyz2 = wp * inv;
            let lin2 = vec3<f32>(
                dot(xyz2, vec3<f32>(3.2404542, -1.5371385, -0.4985314)),
                dot(xyz2, vec3<f32>(-0.9692660, 1.8760108, 0.0415560)),
                dot(xyz2, vec3<f32>(0.0556434, -0.2040259, 1.0572252)));
            out = enc(clamp(lin2, vec3<f32>(0.0), vec3<f32>(1.0)));
        }
        case 9u: {
            // Colour balance: shadows = p0.xyz, midtones = (p0.w, p1.x, p1.y),
            // highlights = (p1.z, p1.w, p2.x), preserve luminosity = p2.y.
            let shadows = p0.xyz;
            let midtones = vec3<f32>(p0.w, p1.x, p1.y);
            let highlights = vec3<f32>(p1.z, p1.w, p2.x);
            let lw = vec3<f32>(0.2126, 0.7152, 0.0722);
            let l = dot(e, lw);
            let ws = clamp((0.5 - l) / 0.5, 0.0, 1.0);
            let wh = clamp((l - 0.5) / 0.5, 0.0, 1.0);
            let wm = 1.0 - ws - wh;
            let shift = ws * shadows + wm * midtones + wh * highlights;
            out = clamp(e + shift * 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
            if (p2.y >= 0.5) {
                out = clamp(out + vec3<f32>(l - dot(out, lw)), vec3<f32>(0.0), vec3<f32>(1.0));
            }
        }
        default: { out = e; }
    }
    return dec(out);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let b = textureLoad(backdrop_tex, p, 0);
    var w = params.opacity;
    if (params.mask_enabled == 1u) {
        let cp = vec2<f32>(
            params.mxf0.x * (pos.x) + params.mxf0.z * (pos.y) + params.mxf1.x,
            params.mxf0.y * (pos.x) + params.mxf0.w * (pos.y) + params.mxf1.y);
        let mq = vec2<i32>(floor(cp)) - params.mask_origin;
        var m = params.mask_default;
        if (mq.x >= 0 && mq.y >= 0 && mq.x < params.mask_size.x && mq.y < params.mask_size.y) {
            m = textureLoad(mask_tex, mq, 0).r;
        }
        w = w * m;
    }
    if (w <= 0.0) {
        return b;
    }
    // Adjustments take linear light; an sRGB-blended document's encoded values are decoded
    // first and encoded after (nvp-raster `composite::adjust_in`).
    var corrected: vec3<f32>;
    if (params.encoded == 1u) {
        corrected = enc(adjust(params.kind, params.p0, params.p1, params.p2, dec(b.rgb)));
    } else {
        corrected = adjust(params.kind, params.p0, params.p1, params.p2, b.rgb);
    }
    return vec4<f32>(mix(b.rgb, corrected, w), b.a);
}
