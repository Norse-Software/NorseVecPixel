// The particle emitter (nvp_core::particles): one instanced quad per particle, drawn in list
// order with premultiplied "over" blending into a cleared work texture; filter.wgsl kind 57
// then lays that texture over the backdrop. The coverage is the same formula as
// `nvp_core::particles::cover`, so the CPU reference (nvp-raster::fxlib::particles) draws the
// same picture.

struct Particle {
    pos: vec2<f32>,
    radius: f32,
    stretch: f32,
    dir: vec2<f32>,
    alpha: f32,
    shape: u32,
    colour: vec4<f32>,         // working values (rgb), a unused
}

struct Data {
    size: vec2<f32>,           // target size in pixels
    count: u32,
    pad: u32,
    parts: array<Particle>,
}

@group(0) @binding(0) var<storage, read> data: Data;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) id: u32,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let pt = data.parts[ii];
    let reach = pt.radius * max(pt.stretch, 1.0) + 1.5;
    var corner = vec2<f32>(-1.0, -1.0);
    switch (vi) {
        case 1u, 4u: { corner = vec2<f32>(1.0, -1.0); }
        case 2u, 3u: { corner = vec2<f32>(-1.0, 1.0); }
        case 5u: { corner = vec2<f32>(1.0, 1.0); }
        default: {}
    }
    let xy = pt.pos + corner * reach;
    var out: VOut;
    out.pos = vec4<f32>(xy.x / data.size.x * 2.0 - 1.0, 1.0 - xy.y / data.size.y * 2.0, 0.0, 1.0);
    out.id = ii;
    return out;
}

fn cover(d: vec2<f32>, r0: f32, dir: vec2<f32>, stretch: f32, shape: u32) -> f32 {
    let r = max(r0, 0.0);
    if (shape == 1u) {
        return clamp(r - length(d) + 0.5, 0.0, 1.0);
    }
    if (shape == 2u) {
        return clamp(r - max(abs(d.x), abs(d.y)) + 0.5, 0.0, 1.0);
    }
    if (shape == 3u) {
        let dd = length(d);
        let th = max(r * 0.25, 1.0);
        return clamp(th / 2.0 - abs(dd - (r - th / 2.0)) + 0.5, 0.0, 1.0);
    }
    let along = d.x * dir.x + d.y * dir.y;
    let across = -d.x * dir.y + d.y * dir.x;
    var s = 1.0;
    if (shape == 4u) {
        s = max(stretch, 1.0);
    }
    let dist = sqrt((along / s) * (along / s) + across * across);
    let t = clamp(1.0 - dist / max(r, 0.5), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let pt = data.parts[in.id];
    let a = cover(in.pos.xy - pt.pos, pt.radius, pt.dir, pt.stretch, pt.shape) * pt.alpha;
    if (a <= 0.0) {
        discard;
    }
    return vec4<f32>(pt.colour.rgb * a, a);
}
