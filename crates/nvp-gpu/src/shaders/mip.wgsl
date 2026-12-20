// Halves an image: premultiplied 2x2 box filter (so transparent pixels do not bleed their
// colour into neighbours). Input and output are linear RGBA16F with straight alpha.

@group(0) @binding(0) var src_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let d = vec2<i32>(textureDimensions(src_tex, 0)) - vec2<i32>(1);
    let base = vec2<i32>(pos.xy) * 2;
    var acc = vec4<f32>(0.0);
    for (var j = 0; j < 2; j++) {
        for (var i = 0; i < 2; i++) {
            let t = textureLoad(src_tex, min(base + vec2<i32>(i, j), d), 0);
            acc += vec4<f32>(t.rgb * t.a, t.a);
        }
    }
    let a = acc.a / 4.0;
    if (a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(acc.rgb / acc.a, a);
}

fn decode(e: vec3<f32>) -> vec3<f32> {
    let c = clamp(e, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn encode(l: vec3<f32>) -> vec3<f32> {
    let v = clamp(l, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, v <= vec3<f32>(0.0031308));
}

// An sRGB-blended document's composite holds encoded values (straight alpha); everything after
// the compositor (display, mip levels, read-back) takes linear light: decode it once.
@fragment
fn fs_decode(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let t = textureLoad(src_tex, vec2<i32>(pos.xy), 0);
    return vec4<f32>(decode(t.rgb), t.a);
}

// `fs` for an sRGB-blended document: the levels stay linear light, but the 2x2 average is taken
// on sRGB-encoded values (as other programs shrink a picture), so a fine black and white
// pattern seen zoomed out is mid grey, not the lighter linear-light average.
// CPU reference: `nvp_raster::crop_resize_in(.., BlendSpace::Srgb)` halving the level.
@fragment
fn fs_srgb(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let d = vec2<i32>(textureDimensions(src_tex, 0)) - vec2<i32>(1);
    let base = vec2<i32>(pos.xy) * 2;
    var acc = vec4<f32>(0.0);
    for (var j = 0; j < 2; j++) {
        for (var i = 0; i < 2; i++) {
            let t = textureLoad(src_tex, min(base + vec2<i32>(i, j), d), 0);
            acc += vec4<f32>(encode(t.rgb) * t.a, t.a);
        }
    }
    let a = acc.a / 4.0;
    if (a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(decode(acc.rgb / acc.a), a);
}

// A frame for video export and the RAM preview: linear light to sRGB-encoded RGBA8 (straight
// alpha), written to an Rgba8Unorm target. `fs_decode` turns it back.
@fragment
fn fs_encode8(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let t = textureLoad(src_tex, vec2<i32>(pos.xy), 0);
    return vec4<f32>(encode(t.rgb), clamp(t.a, 0.0, 1.0));
}
