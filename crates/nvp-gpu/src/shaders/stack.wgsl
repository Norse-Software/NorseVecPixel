// Live groups: combines the pictures of up to 16 children (each drawn alone, linear, straight
// alpha, bottom first) pixel by pixel. Mirrors nvp_core::livegroup::GroupMode::combine (the CPU
// reference): samples with alpha 0 are left out, the result's alpha is the highest alpha, the
// colour statistic is taken per channel on straight colour. `mode` is GroupMode::index().

struct StackParams {
    mode: u32,
    count: u32,   // how many of t0..t15 hold a child picture
    pad0: u32,
    pad1: u32,
}

@group(0) @binding(0) var t0: texture_2d<f32>;
@group(0) @binding(1) var t1: texture_2d<f32>;
@group(0) @binding(2) var t2: texture_2d<f32>;
@group(0) @binding(3) var t3: texture_2d<f32>;
@group(0) @binding(4) var t4: texture_2d<f32>;
@group(0) @binding(5) var t5: texture_2d<f32>;
@group(0) @binding(6) var t6: texture_2d<f32>;
@group(0) @binding(7) var t7: texture_2d<f32>;
@group(0) @binding(8) var t8: texture_2d<f32>;
@group(0) @binding(9) var t9: texture_2d<f32>;
@group(0) @binding(10) var t10: texture_2d<f32>;
@group(0) @binding(11) var t11: texture_2d<f32>;
@group(0) @binding(12) var t12: texture_2d<f32>;
@group(0) @binding(13) var t13: texture_2d<f32>;
@group(0) @binding(14) var t14: texture_2d<f32>;
@group(0) @binding(15) var t15: texture_2d<f32>;
@group(0) @binding(16) var<uniform> params: StackParams;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn child(i: u32, p: vec2<i32>) -> vec4<f32> {
    switch i {
        case 0u: { return textureLoad(t0, p, 0); }
        case 1u: { return textureLoad(t1, p, 0); }
        case 2u: { return textureLoad(t2, p, 0); }
        case 3u: { return textureLoad(t3, p, 0); }
        case 4u: { return textureLoad(t4, p, 0); }
        case 5u: { return textureLoad(t5, p, 0); }
        case 6u: { return textureLoad(t6, p, 0); }
        case 7u: { return textureLoad(t7, p, 0); }
        case 8u: { return textureLoad(t8, p, 0); }
        case 9u: { return textureLoad(t9, p, 0); }
        case 10u: { return textureLoad(t10, p, 0); }
        case 11u: { return textureLoad(t11, p, 0); }
        case 12u: { return textureLoad(t12, p, 0); }
        case 13u: { return textureLoad(t13, p, 0); }
        case 14u: { return textureLoad(t14, p, 0); }
        default: { return textureLoad(t15, p, 0); }
    }
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    var v: array<vec4<f32>, 16>;
    var n = 0u;
    var alpha = 0.0;
    var weight = 0.0;
    for (var i = 0u; i < min(params.count, 16u); i++) {
        let s = child(i, p);
        if (s.a > 0.0) {
            v[n] = s;
            n += 1u;
            alpha = max(alpha, s.a);
            weight += s.a;
        }
    }
    if (n == 0u) {
        return vec4<f32>(0.0);
    }
    let count = f32(n);
    var sum = vec3<f32>(0.0);
    var hi = vec3<f32>(-3.4e38);
    var lo = vec3<f32>(3.4e38);
    var weighted = vec3<f32>(0.0);
    for (var i = 0u; i < n; i++) {
        sum += v[i].rgb;
        hi = max(hi, v[i].rgb);
        lo = min(lo, v[i].rgb);
        weighted += v[i].rgb * v[i].a;
    }
    var rgb = sum / count;
    switch params.mode {
        case 2u: {
            // Median: insertion sort of each channel (the same steps as the CPU).
            for (var c = 0u; c < 3u; c++) {
                var a: array<f32, 16>;
                for (var i = 0u; i < n; i++) {
                    let x = v[i][c];
                    var j = i;
                    while (j > 0u && a[j - 1u] > x) {
                        a[j] = a[j - 1u];
                        j -= 1u;
                    }
                    a[j] = x;
                }
                if (n % 2u == 1u) {
                    rgb[c] = a[n / 2u];
                } else {
                    rgb[c] = (a[n / 2u - 1u] + a[n / 2u]) * 0.5;
                }
            }
        }
        case 3u: { rgb = hi; }
        case 4u: { rgb = lo; }
        case 5u: { rgb = hi - lo; }
        case 6u: { rgb = clamp(sum, vec3<f32>(0.0), vec3<f32>(1.0)); }
        case 7u: {
            let mean = sum / count;
            var dev = vec3<f32>(0.0);
            for (var i = 0u; i < n; i++) {
                let d = v[i].rgb - mean;
                dev += d * d;
            }
            rgb = sqrt(max(dev / count, vec3<f32>(0.0)));
        }
        case 8u: { rgb = weighted / max(weight, 1.17549435e-38); }
        default: {}
    }
    return vec4<f32>(rgb, min(alpha, 1.0));
}
