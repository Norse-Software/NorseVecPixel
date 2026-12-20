// Blends one source layer onto a backdrop. Mirrors nvp-core::blend (the CPU reference);
// the numbering of `mode` is BlendMode::index(). All colour is linear, alpha is straight.

struct Params {
    mode: u32,
    opacity: f32,
    src_is_srgb: u32,   // 1 = source is a layer texture (sRGB-encoded 8-bit), 0 = already linear
    nearest: u32,       // 1 = a transformed source is sampled nearest-neighbour (zoomed-in view)
    src_origin: vec2<i32>,  // where the source texture's top-left sits on the canvas
    src_size: vec2<i32>,    // size of the source texture; outside it the source is transparent
    mask_origin: vec2<i32>, // the same for the layer mask texture
    mask_size: vec2<i32>,   // outside it the mask has `mask_default`
    mask_default: f32,
    mask_enabled: u32,      // 0 = no mask (or switched off)
    src_xform: u32,         // 1 = sample the source through inv0/inv1 (bilinear), 0 = pixel for pixel
    mask_xform: u32,        // the same for the mask
    inv0: vec4<f32>,        // canvas -> layer: x = inv0.x * cx + inv0.y * cy + inv0.z
    inv1: vec4<f32>,        //                  y = inv1.x * cx + inv1.y * cy + inv1.z
    src_k: f32,             // texels of the source texture per layer pixel (1, or 1/2^n for a reduced copy)
    clip: f32,              // 1 = the layer only shows where the backdrop has something (clipping mask)
    edges: f32,             // 1 = drawn content: edges mixed on encoded values (nvp_core::edges)
    encoded: f32,           // 1 = an sRGB-blended document: colours are encoded values
    bi_this: vec4<f32>,     // blend ranges of the layer's own brightness (see nvp_core::BlendIf)
    bi_under: vec4<f32>,    // and of what is below
    mask_k: f32,            // texels of the mask texture per layer pixel (1, or 1/2^n for a reduced copy)
    pad_c: f32,
    pad_d: f32,
    pad_e: f32,
}

@group(0) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var mask_tex: texture_2d<f32>;

// A 3D or motion-blurred layer (nvp_core::space3d): the layer is seen through `count` canvas ->
// layer homographies (three rows each: x, y, w) and the average of what they show is drawn,
// mask included, its colour multiplied by `shade`. count 0 = the ordinary path above.
struct Space {
    head: vec4<f32>,               // x = count, yzw = shade (linear-light multiplier)
    maps: array<vec4<f32>, 48>,    // 16 samples x 3 rows
}
@group(0) @binding(4) var<uniform> space: Space;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    // Exact curve in the shader instead of the texture unit's sRGB decode: the hardware
    // decode precision differs between vendors, this does not.
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One oversized triangle covering the whole target.
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn color_burn(cb: f32, cs: f32) -> f32 {
    if (cb >= 1.0) { return 1.0; }
    if (cs <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - cb) / cs, 1.0);
}

fn color_dodge(cb: f32, cs: f32) -> f32 {
    if (cb <= 0.0) { return 0.0; }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (1.0 - cs), 1.0);
}

fn hard_light(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) {
        return cb * 2.0 * cs;
    }
    let s = 2.0 * cs - 1.0;
    return cb + s - cb * s;
}

fn soft_light(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) {
        return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
    }
    var d: f32;
    if (cb <= 0.25) {
        d = ((16.0 * cb - 12.0) * cb + 4.0) * cb;
    } else {
        d = sqrt(cb);
    }
    return cb + (2.0 * cs - 1.0) * (d - cb);
}

fn blend_channel(mode: u32, cb: f32, cs: f32) -> f32 {
    var r: f32;
    switch (mode) {
        case 0u: { r = cs; }
        case 1u: { r = min(cb, cs); }
        case 2u: { r = cb * cs; }
        case 3u: { r = color_burn(cb, cs); }
        case 4u: { r = max(cb + cs - 1.0, 0.0); }
        case 5u: { r = max(cb, cs); }
        case 6u: { r = cb + cs - cb * cs; }
        case 7u: { r = color_dodge(cb, cs); }
        case 8u: { r = min(cb + cs, 1.0); }
        case 9u: { r = hard_light(cs, cb); }
        case 10u: { r = soft_light(cb, cs); }
        case 11u: { r = hard_light(cb, cs); }
        case 12u: {
            if (cs <= 0.5) {
                r = color_burn(cb, 2.0 * cs);
            } else {
                r = color_dodge(cb, 2.0 * cs - 1.0);
            }
        }
        case 13u: { r = cb + 2.0 * cs - 1.0; }
        case 14u: {
            if (cs <= 0.5) {
                r = min(cb, 2.0 * cs);
            } else {
                r = max(cb, 2.0 * cs - 1.0);
            }
        }
        case 15u: {
            if (cb + cs >= 1.0) { r = 1.0; } else { r = 0.0; }
        }
        case 16u: { r = abs(cb - cs); }
        case 17u: { r = cb + cs - 2.0 * cb * cs; }
        case 18u: { r = max(cb - cs, 0.0); }
        case 19u: {
            if (cs <= 0.0) { r = 1.0; } else { r = min(cb / cs, 1.0); }
        }
        default: { r = cs; }
    }
    // The same modes as the CPU reference keep values above 1 (floating-point pictures).
    if (mode == 0u || mode == 1u || mode == 2u || mode == 5u || mode == 16u || mode == 18u) {
        return r;
    }
    return clamp(r, 0.0, 1.0);
}

fn lum(c: vec3<f32>) -> f32 {
    return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
}

fn clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = lum(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    var out = c;
    if (n < 0.0) {
        out = l + (out - vec3<f32>(l)) * l / (l - n);
    }
    if (x > 1.0) {
        out = l + (out - vec3<f32>(l)) * (1.0 - l) / (x - l);
    }
    return out;
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    return clip_color(c + vec3<f32>(l - lum(c)));
}

fn sat(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    if (mx > mn) {
        return (c - vec3<f32>(mn)) * s / (mx - mn);
    }
    return vec3<f32>(0.0);
}

fn blend_rgb(mode: u32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    switch (mode) {
        case 20u: { return set_lum(set_sat(cs, sat(cb)), lum(cb)); }
        case 21u: { return set_lum(set_sat(cb, sat(cs)), lum(cb)); }
        case 22u: { return set_lum(cs, lum(cb)); }
        case 23u: { return set_lum(cb, lum(cs)); }
        default: {
            return vec3<f32>(
                blend_channel(mode, cb.r, cs.r),
                blend_channel(mode, cb.g, cs.g),
                blend_channel(mode, cb.b, cs.b),
            );
        }
    }
}

// Displayed brightness 0..255 of a linear colour (see nvp_core::blendif::brightness).
fn brightness(c: vec3<f32>) -> f32 {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    if (params.encoded > 0.5) {
        return 255.0 * (0.2126 * v.r + 0.7152 * v.g + 0.0722 * v.b);
    }
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    let e = select(hi, lo, v <= vec3<f32>(0.0031308));
    return 255.0 * (0.2126 * e.r + 0.7152 * e.g + 0.0722 * e.b);
}

fn range_weight(r: vec4<f32>, l: f32) -> f32 {
    var up = 0.0;
    if (r.y <= r.x) {
        if (l >= r.x) { up = 1.0; }
    } else {
        up = clamp((l - r.x) / (r.y - r.x), 0.0, 1.0);
    }
    var down = 0.0;
    if (r.w <= r.z) {
        if (l <= r.z) { down = 1.0; }
    } else {
        down = clamp((r.w - l) / (r.w - r.z), 0.0, 1.0);
    }
    return up * down;
}

fn blend_pixel(mode: u32, b: vec4<f32>, s: vec4<f32>, opacity: f32) -> vec4<f32> {
    let ab = b.a;
    let a_s = s.a * opacity;
    if (mode == 24u) {
        return vec4<f32>(b.rgb, ab * (1.0 - a_s));
    }
    let bl = blend_rgb(mode, b.rgb, s.rgb);
    if (params.clip > 0.5) {
        // Source atop: the backdrop's alpha stays, nothing shows over nothing.
        if (ab <= 0.0) {
            return vec4<f32>(0.0);
        }
        return vec4<f32>((1.0 - a_s) * b.rgb + a_s * bl, ab);
    }
    let ar = a_s + ab * (1.0 - a_s);
    if (ar <= 0.0) {
        return vec4<f32>(0.0);
    }
    let c = ((1.0 - a_s) * ab * b.rgb + a_s * ((1.0 - ab) * s.rgb + ab * bl)) / ar;
    return vec4<f32>(c, ar);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, v <= vec3<f32>(0.0031308));
}

// Normal source over of a drawn layer's partly covered pixel (nvp_core::edges::blend_pixel_edges):
// its own alpha `cover` mixed on encoded premultiplied colour, then the rest of its alpha
// (`t` = mask x blend ranges x opacity) in linear light.
fn edge_over(b: vec4<f32>, cs: vec3<f32>, cover: f32, t: f32) -> vec4<f32> {
    let ab = b.a;
    let pa = cover + ab * (1.0 - cover);
    let over = srgb_to_linear((cover * linear_to_srgb(cs) + (1.0 - cover) * ab * linear_to_srgb(b.rgb)) / pa);
    let ra = ab + t * (pa - ab);
    if (ra <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>((ab * b.rgb + t * (pa * over - ab * b.rgb)) / ra, ra);
}

// Where the centre of canvas pixel `c` lies in the layer's own grid, minus half a pixel so that
// integer coordinates are pixel centres (matches the CPU reference exactly).
fn layer_pos(c: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        params.inv0.x * c.x + params.inv0.y * c.y + params.inv0.z - 0.5,
        params.inv1.x * c.x + params.inv1.y * c.y + params.inv1.z - 0.5);
}

// Premultiplied linear colour of a source texel; transparent outside the texture.
fn fetch_src(t: vec2<i32>) -> vec4<f32> {
    let q = t - params.src_origin;
    if (q.x >= 0 && q.y >= 0 && q.x < params.src_size.x && q.y < params.src_size.y) {
        var s = textureLoad(src_tex, q, 0);
        if (params.src_is_srgb == 1u) {
            s = vec4<f32>(srgb_to_linear(s.rgb), s.a);
        }
        return vec4<f32>(s.rgb * s.a, s.a);
    }
    return vec4<f32>(0.0);
}

fn fetch_mask(t: vec2<i32>) -> f32 {
    let q = t - params.mask_origin;
    if (q.x >= 0 && q.y >= 0 && q.x < params.mask_size.x && q.y < params.mask_size.y) {
        return textureLoad(mask_tex, q, 0).r;
    }
    return params.mask_default;
}

// The mask at layer position `sp` (layer pixels, pixel centres at whole numbers), bilinear; a
// reduced mask copy (mask_k < 1) is read at its own texels.
fn mask_at(sp: vec2<f32>) -> f32 {
    var ms = sp;
    if (params.mask_k != 1.0) {
        ms = (sp + vec2<f32>(0.5)) * params.mask_k - vec2<f32>(0.5);
    }
    let fl = floor(ms);
    let f = ms - fl;
    let i0 = vec2<i32>(fl);
    return (1.0 - f.x) * (1.0 - f.y) * fetch_mask(i0) + f.x * (1.0 - f.y) * fetch_mask(i0 + vec2<i32>(1, 0))
        + (1.0 - f.x) * f.y * fetch_mask(i0 + vec2<i32>(0, 1)) + f.x * f.y * fetch_mask(i0 + vec2<i32>(1, 1));
}

// Premultiplied colour of the layer seen through sample `i` of `space`, its mask folded in;
// transparent where the point lies behind the horizon. Mirrors nvp_raster's projected layers.
fn space_sample(i: u32, c: vec2<f32>) -> vec4<f32> {
    let r0 = space.maps[3u * i];
    let r1 = space.maps[3u * i + 1u];
    let r2 = space.maps[3u * i + 2u];
    let w = r2.x * c.x + r2.y * c.y + r2.z;
    if (w <= 1e-9) {
        return vec4<f32>(0.0);
    }
    let sp = vec2<f32>(
        (r0.x * c.x + r0.y * c.y + r0.z) / w - 0.5,
        (r1.x * c.x + r1.y * c.y + r1.z) / w - 0.5);
    let ss = (sp + vec2<f32>(0.5)) * params.src_k - vec2<f32>(0.5);
    let fl = floor(ss);
    let f = ss - fl;
    let i0 = vec2<i32>(fl);
    var acc = (1.0 - f.x) * (1.0 - f.y) * fetch_src(i0) + f.x * (1.0 - f.y) * fetch_src(i0 + vec2<i32>(1, 0))
        + (1.0 - f.x) * f.y * fetch_src(i0 + vec2<i32>(0, 1)) + f.x * f.y * fetch_src(i0 + vec2<i32>(1, 1));
    if (params.mask_enabled == 1u) {
        acc = acc * mask_at(sp);
    }
    return acc;
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let b = textureLoad(backdrop_tex, p, 0);

    let n = u32(space.head.x);
    if (n > 0u && params.mode != 255u) {
        var acc = vec4<f32>(0.0);
        for (var i = 0u; i < n; i = i + 1u) {
            acc = acc + space_sample(i, pos.xy);
        }
        acc = acc / f32(n);
        var s = vec4<f32>(0.0);
        if (acc.a > 0.0) {
            s = vec4<f32>(acc.rgb / acc.a * space.head.yzw, acc.a);
        }
        let rw = range_weight(params.bi_this, brightness(s.rgb)) * range_weight(params.bi_under, brightness(b.rgb));
        s.a = s.a * rw;
        return blend_pixel(params.mode, b, s, params.opacity);
    }

    // Bilinear weights for the transformed case (unused otherwise). `sp` is in layer pixels (the
    // mask lives there), `ss` in texels of the source texture (the same unless it is a reduced copy).
    let sp = layer_pos(pos.xy);
    let ss = (sp + vec2<f32>(0.5)) * params.src_k - vec2<f32>(0.5);
    let sfl = floor(ss);
    let sf = ss - sfl;
    let s0 = vec2<i32>(sfl);
    let v00 = (1.0 - sf.x) * (1.0 - sf.y);
    let v10 = sf.x * (1.0 - sf.y);
    let v01 = (1.0 - sf.x) * sf.y;
    let v11 = sf.x * sf.y;

    // Mask view (mode 255): show the layer mask itself as an opaque grey picture.
    if (params.mode == 255u) {
        var mv: f32;
        if (params.mask_xform == 1u) {
            mv = mask_at(sp);
        } else {
            mv = fetch_mask(p);
        }
        return vec4<f32>(srgb_to_linear(vec3<f32>(mv)), 1.0);
    }

    var s = vec4<f32>(0.0);
    if (params.src_xform == 1u) {
        var acc: vec4<f32>;
        if (params.nearest == 1u) {
            acc = fetch_src(vec2<i32>(floor(ss + vec2<f32>(0.5))));
        } else {
            acc = v00 * fetch_src(s0) + v10 * fetch_src(s0 + vec2<i32>(1, 0))
                + v01 * fetch_src(s0 + vec2<i32>(0, 1)) + v11 * fetch_src(s0 + vec2<i32>(1, 1));
        }
        if (acc.a > 0.0) {
            s = vec4<f32>(acc.rgb / acc.a, acc.a);
        }
    } else {
        let q = p - params.src_origin;
        if (q.x >= 0 && q.y >= 0 && q.x < params.src_size.x && q.y < params.src_size.y) {
            s = textureLoad(src_tex, q, 0);
            if (params.src_is_srgb == 1u) {
                s = vec4<f32>(srgb_to_linear(s.rgb), s.a);
            }
        }
    }
    let cover = s.a;
    var weight = 1.0;
    if (params.mask_enabled == 1u) {
        var m: f32;
        if (params.mask_xform == 1u) {
            // Masks are smooth data (painted soft edges, gradients): always bilinear, also
            // when the view is magnified and the picture itself shows its pixels.
            m = mask_at(sp);
        } else {
            m = fetch_mask(p);
        }
        s.a = s.a * m;
        weight = m;
    }
    s.a = s.a * range_weight(params.bi_this, brightness(s.rgb)) * range_weight(params.bi_under, brightness(b.rgb));
    let rw = range_weight(params.bi_this, brightness(s.rgb)) * range_weight(params.bi_under, brightness(b.rgb));
    if (params.edges > 0.5 && cover > 0.0 && cover < 1.0 && b.a > 0.0) {
        return edge_over(b, s.rgb, cover, weight * rw * params.opacity);
    }
    return blend_pixel(params.mode, b, s, params.opacity);
}
