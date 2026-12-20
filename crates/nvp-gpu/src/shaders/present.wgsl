// Draws the composited document onto the screen: nearest-neighbour when zoomed in
// (pixel grid visible) and at exactly 100 %, bilinear/trilinear otherwise, over a checkerboard
// for transparency. The textures hold STRAIGHT alpha, so every filtered read is done by hand on
// premultiplied colour (a hardware sampler would mix the black of transparent texels into the
// edge colour and give edges over transparency a dark fringe).

struct Present {
    center: vec2<f32>,   // framebuffer position of the document centre
    size: vec2<f32>,     // document size in pixels
    inv0: vec2<f32>,     // inverse view matrix (framebuffer -> document), column 0
    inv1: vec2<f32>,     // column 1; includes the 1/scale factor
    cell: f32,           // checkerboard cell size in framebuffer pixels
    scale: f32,          // framebuffer pixels per document pixel
    max_lod: f32,        // last mip level of the texture
    encode_srgb: u32,    // 1 = shader must apply the sRGB curve (target is not an *Srgb format)
    detail0: vec4<f32>,  // document -> detail texture pixels: x' = detail0.x * x + detail0.y * y + detail0.z
    detail1: vec4<f32>,  //                                  y' = detail1.x * x + detail1.y * y + detail1.z
    detail_size: vec2<f32>,
    detail_on: u32,
    exposure: f32,       // stops: the picture is multiplied by 2^exposure before it is shown
    lut_on: u32,         // 1 = the colours go through the view table (proof, grey, monitor)
    gamut_on: u32,       // 1 = colours the table flags as out of gamut are marked
    lut_n: f32,          // grid points per side of the table
    filter_enc: u32,     // 1 = filtered reads mix sRGB-encoded values (an sRGB-blended document)
    tex_k: vec2<f32>,    // texture size / document size (1 unless the picture is a reduced copy)
    scene_on: u32,       // 1 = the picture goes through the view transform (view.wgsl, VIEW)
    pad2: f32,
    sv: SceneView,       // the view transform's matrix, exposure and gamma
}

@group(0) @binding(0) var doc_tex: texture_2d<f32>;
@group(0) @binding(1) var doc_samp: sampler;
@group(0) @binding(2) var<uniform> u: Present;
@group(0) @binding(3) var detail_tex: texture_2d<f32>;
@group(0) @binding(4) var view_lut: texture_3d<f32>;

// Premultiplied bilinear read of mip level `level` at the normalised position `uv`, returned
// as straight alpha again, in the mixing space of `to_mix`. Positions outside the texture repeat
// the edge texel.
fn bilinear_pm(t: texture_2d<f32>, uv: vec2<f32>, level: i32) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(t, level));
    let p = uv * vec2<f32>(dims) - vec2<f32>(0.5);
    let fl = floor(p);
    let f = p - fl;
    let i0 = vec2<i32>(fl);
    let last = dims - vec2<i32>(1);
    var acc = vec4<f32>(0.0);
    for (var j = 0; j < 2; j++) {
        for (var i = 0; i < 2; i++) {
            let q = clamp(i0 + vec2<i32>(i, j), vec2<i32>(0), last);
            let s = to_mix(textureLoad(t, q, level));
            let wx = select(1.0 - f.x, f.x, i == 1);
            let wy = select(1.0 - f.y, f.y, j == 1);
            acc += wx * wy * vec4<f32>(s.rgb * s.a, s.a);
        }
    }
    if (acc.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(acc.rgb / acc.a, acc.a);
}

// A texel (linear light, straight alpha) in the space filtered reads are mixed in, and back:
// sRGB-encoded values for an sRGB-blended document (CPU reference: `nvp_raster::crop_resize_in`).
fn to_mix(s: vec4<f32>) -> vec4<f32> {
    if (u.filter_enc == 1u) {
        return vec4<f32>(linear_to_srgb(s.rgb), s.a);
    }
    return s;
}

fn from_mix(s: vec4<f32>) -> vec4<f32> {
    if (u.filter_enc == 1u) {
        return vec4<f32>(srgb_to_linear(s.rgb), s.a);
    }
    return s;
}

// Trilinear read (two mip levels mixed), premultiplied like `bilinear_pm`; the result is in the
// mixing space (`to_mix`).
fn trilinear_pm(t: texture_2d<f32>, uv: vec2<f32>, lod: f32) -> vec4<f32> {
    let l0 = floor(lod);
    let k = lod - l0;
    let a = bilinear_pm(t, uv, i32(l0));
    if (k <= 0.0) {
        return a;
    }
    let b = bilinear_pm(t, uv, i32(l0) + 1);
    let pm = mix(vec4<f32>(a.rgb * a.a, a.a), vec4<f32>(b.rgb * b.a, b.a), k);
    if (pm.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(pm.rgb / pm.a, pm.a);
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, v <= vec3<f32>(0.0031308));
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let rel = pos.xy - u.center;
    let doc = u.size * 0.5 + mat2x2<f32>(u.inv0, u.inv1) * rel;
    if (doc.x < 0.0 || doc.y < 0.0 || doc.x >= u.size.x || doc.y >= u.size.y) {
        discard;
    }
    var c: vec4<f32>;
    var from_detail = false;
    if (u.detail_on == 1u) {
        // The document seen at the screen's own scale: used wherever it covers the pixel.
        let d = vec2<f32>(
            u.detail0.x * doc.x + u.detail0.y * doc.y + u.detail0.z,
            u.detail1.x * doc.x + u.detail1.y * doc.y + u.detail1.z);
        if (d.x >= 0.0 && d.y >= 0.0 && d.x < u.detail_size.x && d.y < u.detail_size.y) {
            c = from_mix(bilinear_pm(detail_tex, d / u.detail_size, 0));
            from_detail = true;
        }
    }
    if (from_detail) {
    } else if (u.scale >= 2.0 || (abs(u.scale - 1.0) < 1e-3 && abs(u.inv0.y) < 1e-6)) {
        // Zoomed in, or exactly 100 % without a turn (the caller snaps the page to whole
        // framebuffer pixels then, see `snap_center`): one texel per pixel, no smearing.
        c = textureLoad(doc_tex, vec2<i32>(doc * u.tex_k), 0);
    } else {
        let lod = clamp(log2(1.0 / max(u.scale, 1e-6)), 0.0, u.max_lod);
        c = from_mix(trilinear_pm(doc_tex, doc / u.size, lod));
    }
    let cell = vec2<i32>(floor(pos.xy / u.cell));
    let odd = ((cell.x + cell.y) & 1) == 1;
    let grey = select(0.902, 0.812, odd);
    let checker = srgb_to_linear(vec3<f32>(grey));
    var pic = c.rgb * exp2(u.exposure);
    if (u.scene_on == 1u) {
        // Scene-referred view (a float document): working values -> display values, shown as
        // the linear light the rest of this shader works with.
        pic = srgb_to_linear(sv_encode(pic, u.sv, true));
    }
    if (u.lut_on == 1u) {
        // Through the view table: sRGB-encoded in, the screen's colour out.
        let e = linear_to_srgb(pic);
        let at = (e * (u.lut_n - 1.0) + vec3<f32>(0.5)) / u.lut_n;
        let s = textureSampleLevel(view_lut, doc_samp, at, 0.0);
        var shown = s.rgb;
        if (u.gamut_on == 1u && s.a > 0.5) {
            shown = mix(shown, vec3<f32>(0.55), 0.65);
        }
        pic = srgb_to_linear(shown);
    }
    let lin = pic * c.a + checker * (1.0 - c.a);
    var out = lin;
    if (u.encode_srgb == 1u) {
        out = linear_to_srgb(lin);
    }
    return vec4<f32>(out, 1.0);
}
