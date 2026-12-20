// A puppet's bent mesh (nvp_core::rig, a WarpKind::Triangles warp): every triangle is drawn
// at its bent place and reads the layer's picture at its rest place. Bilinear on premultiplied
// working colour, the mask read the same way and multiplied in, straight alpha out, no blending
// (a later triangle covers an earlier one). Mirrors nvp_raster::puppet::render_triangles.

struct Params {
    size: vec2<f32>,           // target size in pixels
    src_k: f32,                // texels of the source texture per layer pixel
    mask_k: f32,               // the same for the mask texture
    src_origin: vec2<i32>,     // where the source texture's top-left sits in layer pixels
    src_size: vec2<i32>,
    mask_origin: vec2<i32>,
    mask_size: vec2<i32>,
    src_is_srgb: u32,          // 1 = decode the sRGB curve (8/16-bit layer in a linear document)
    mask_enabled: u32,
    mask_default: f32,
    linear_work: f32,          // 1 = work textures hold linear light
    m0: vec4<f32>,             // layer -> target: x = m0.x * lx + m0.y * ly + m0.z
    m1: vec4<f32>,             //                  y = m1.x * lx + m1.y * ly + m1.z
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var mask_tex: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@location(0) posed: vec2<f32>, @location(1) rest: vec2<f32>) -> VOut {
    let x = params.m0.x * posed.x + params.m0.y * posed.y + params.m0.z;
    let y = params.m1.x * posed.x + params.m1.y * posed.y + params.m1.z;
    var out: VOut;
    out.pos = vec4<f32>(x / params.size.x * 2.0 - 1.0, 1.0 - y / params.size.y * 2.0, 0.0, 1.0);
    out.uv = rest;
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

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

@fragment
fn fs(v: VOut) -> @location(0) vec4<f32> {
    let sp = v.uv - vec2<f32>(0.5);
    let ss = (sp + vec2<f32>(0.5)) * params.src_k - vec2<f32>(0.5);
    let fl = floor(ss);
    let f = ss - fl;
    let i0 = vec2<i32>(fl);
    var acc = (1.0 - f.x) * (1.0 - f.y) * fetch_src(i0) + f.x * (1.0 - f.y) * fetch_src(i0 + vec2<i32>(1, 0))
        + (1.0 - f.x) * f.y * fetch_src(i0 + vec2<i32>(0, 1)) + f.x * f.y * fetch_src(i0 + vec2<i32>(1, 1));
    if (params.mask_enabled == 1u) {
        var ms = sp;
        if (params.mask_k != 1.0) {
            ms = (sp + vec2<f32>(0.5)) * params.mask_k - vec2<f32>(0.5);
        }
        let mf = floor(ms);
        let g = ms - mf;
        let j0 = vec2<i32>(mf);
        let m = (1.0 - g.x) * (1.0 - g.y) * fetch_mask(j0) + g.x * (1.0 - g.y) * fetch_mask(j0 + vec2<i32>(1, 0))
            + (1.0 - g.x) * g.y * fetch_mask(j0 + vec2<i32>(0, 1)) + g.x * g.y * fetch_mask(j0 + vec2<i32>(1, 1));
        acc = acc * m;
    }
    // The CPU reference keeps the bent picture as 8-bit straight sRGB codes: round the same
    // way (half away from zero, as the CPU does), so both draw the same picture.
    let a = floor(clamp(acc.a, 0.0, 1.0) * 255.0 + 0.5) / 255.0;
    if (a <= 0.0) {
        return vec4<f32>(0.0);
    }
    var c = clamp(acc.rgb / acc.a, vec3<f32>(0.0), vec3<f32>(1.0));
    if (params.linear_work == 1.0) {
        let lo = c * 12.92;
        let hi = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
        let e = floor(select(hi, lo, c <= vec3<f32>(0.0031308)) * 255.0 + vec3<f32>(0.5)) / 255.0;
        c = srgb_to_linear(e);
    } else {
        c = floor(c * 255.0 + vec3<f32>(0.5)) / 255.0;
    }
    return vec4<f32>(c, a);
}
