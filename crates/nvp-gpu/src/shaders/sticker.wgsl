// Sticker outline distance field (CPU reference: nvp-raster::sticker). Jump flooding: `fs_seed`
// writes, for every pixel of the shape (alpha at or above the cut), its own place; each `fs_step`
// pass lets a pixel take the nearest seed seen by its eight neighbours `step` pixels away, with
// steps of 2^k down to 1; `fs_resolve` turns the nearest seed into the coverage of the two rings
// (r = inner ring, g = both rings), one pixel soft at the rim.

struct P {
    step: i32,
    corners: u32,        // 0 round (Euclidean), 1 hard (largest axis distance)
    effect_only: u32,    // 1: the shape is `aux over tex_a` (see filter.wgsl `src_pm`)
    pad: u32,
    size: vec2<i32>,
    w1: f32,             // reach of the inner ring in target pixels, negative = no ring
    w2: f32,             // reach of both rings, negative = no ring
    cut: f32,
    pad1: f32,
    pad2: f32,
    pad3: f32,
}

@group(0) @binding(0) var flood: texture_2d<u32>;
@group(0) @binding(1) var<uniform> p: P;
@group(0) @binding(2) var tex_a: texture_2d<f32>;
@group(0) @binding(3) var aux_tex: texture_2d<f32>;

const NONE: u32 = 65535u;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn shape_alpha(q: vec2<i32>) -> f32 {
    let b = textureLoad(tex_a, q, 0).a;
    if (p.effect_only == 0u) {
        return b;
    }
    let x = textureLoad(aux_tex, q, 0).a;
    return x + b * (1.0 - x);
}

@fragment
fn fs_seed(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<u32> {
    let q = vec2<i32>(pos.xy);
    if (shape_alpha(q) >= p.cut) {
        return vec4<u32>(u32(q.x), u32(q.y), 0u, 0u);
    }
    return vec4<u32>(NONE, NONE, 0u, 0u);
}

// Squared Euclidean or Chebyshev distance between two pixels (exact in 32-bit integers).
fn dist(a: vec2<i32>, b: vec2<i32>) -> i32 {
    let d = abs(a - b);
    if (p.corners == 1u) {
        return max(d.x, d.y);
    }
    return d.x * d.x + d.y * d.y;
}

@fragment
fn fs_step(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<u32> {
    let q = vec2<i32>(pos.xy);
    var best = textureLoad(flood, q, 0).xy;
    var best_d = 2147483647;
    if (best.x != NONE) {
        best_d = dist(q, vec2<i32>(best));
    }
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            if (dx == 0 && dy == 0) { continue; }
            let n = q + vec2<i32>(dx, dy) * p.step;
            if (n.x < 0 || n.y < 0 || n.x >= p.size.x || n.y >= p.size.y) { continue; }
            let s = textureLoad(flood, n, 0).xy;
            if (s.x == NONE) { continue; }
            let d = dist(q, vec2<i32>(s));
            if (d < best_d) {
                best_d = d;
                best = s;
            }
        }
    }
    return vec4<u32>(best.x, best.y, 0u, 0u);
}

@fragment
fn fs_resolve(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let q = vec2<i32>(pos.xy);
    let s = textureLoad(flood, q, 0).xy;
    var d = 1.0e9;
    if (s.x != NONE) {
        let sq = dist(q, vec2<i32>(s));
        if (p.corners == 1u) {
            d = f32(sq);
        } else {
            d = sqrt(f32(sq));
        }
    }
    let c1 = clamp(p.w1 + 0.5 - d, 0.0, 1.0);
    let c2 = clamp(p.w2 + 0.5 - d, 0.0, 1.0);
    return vec4<f32>(c1, c2, 0.0, 0.0);
}
