// The view transform of a 32-bit float document (scene-referred colour): working values ->
// display values. Put in front of the shaders that use it (present.wgsl, viewframe.wgsl).
// CPU reference: nvp_core::scene::SceneView::encode (same maths, same order).

// The transform, fixed per pipeline: 0 Standard (sRGB curve), 1 Filmic, 2 Rec. 709 (BT.1886),
// 3 Rec. 2020 PQ. Code must test VIEW, never a uniform, so each pipeline keeps one curve.
override VIEW: u32 = 0u;

struct SceneView {
    m0: vec4<f32>,     // working -> display primaries, row 0 (w unused)
    m1: vec4<f32>,
    m2: vec4<f32>,
    p: vec4<f32>,      // x: exposure in stops, y: 1 / gamma
}

fn sv_srgb(v: f32) -> f32 {
    let c = clamp(v, 0.0, 1.0);
    if (c <= 0.0031308) {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

fn sv_filmic(v: f32) -> f32 {
    // nvp_core::scene::filmic: -10..+6.5 stops around 0.18, toe and shoulder power 1.4,
    // lifted so that the pivot lands on sRGB 0.18.
    let lo = -10.0;
    let range = 16.5;
    let u = clamp((log2(max(v, 1e-10) / 0.18) - lo) / range, 0.0, 1.0);
    let p = -lo / range;
    var s: f32;
    if (u < p) {
        s = p * pow(u / p, 1.4);
    } else {
        s = 1.0 - (1.0 - p) * pow((1.0 - u) / (1.0 - p), 1.4);
    }
    let g = log(sv_srgb(0.18)) / log(p);
    return pow(max(s, 0.0), g);
}

// Rec. 2020 linear -> Rec. 709 linear, rows (checked against the Rust matrix by a test).
const R2020_709_0: vec3<f32> = vec3<f32>(1.6604910, -0.5876411, -0.0728499);
const R2020_709_1: vec3<f32> = vec3<f32>(-0.1245505, 1.1328999, -0.0083494);
const R2020_709_2: vec3<f32> = vec3<f32>(-0.0181508, -0.1005789, 1.1187297);

const PQ_M1: f32 = 0.1593017578125;
const PQ_M2: f32 = 78.84375;
const PQ_C1: f32 = 0.8359375;
const PQ_C2: f32 = 18.8515625;
const PQ_C3: f32 = 18.6875;

fn sv_pq_oetf(y: f32) -> f32 {
    let p = pow(clamp(y, 0.0, 1.0), PQ_M1);
    return pow((PQ_C1 + PQ_C2 * p) / (1.0 + PQ_C3 * p), PQ_M2);
}

fn sv_pq_eotf(e: f32) -> f32 {
    let p = pow(clamp(e, 0.0, 1.0), 1.0 / PQ_M2);
    return pow(max(p - PQ_C1, 0.0) / (PQ_C2 - PQ_C3 * p), 1.0 / PQ_M1);
}

fn sv_pq_preview_one(c: f32) -> f32 {
    let nits = clamp(c * 203.0, 0.0, 1000.0);
    let e = round(sv_pq_oetf(nits / 10000.0) * 1023.0) / 1023.0;
    return sv_pq_eotf(e) * 10.0;
}

// Display values (0..1, encoded) of a scene colour; `screen` = for the SDR screen (the PQ
// transform shows its preview), else what a display-referred file holds.
fn sv_encode(rgb: vec3<f32>, s: SceneView, screen: bool) -> vec3<f32> {
    let x = rgb * exp2(s.p.x);
    let v = vec3<f32>(dot(s.m0.xyz, x), dot(s.m1.xyz, x), dot(s.m2.xyz, x));
    var e: vec3<f32>;
    if (VIEW == 1u) {
        e = vec3<f32>(sv_filmic(v.x), sv_filmic(v.y), sv_filmic(v.z));
    } else if (VIEW == 2u) {
        e = pow(clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.4));
    } else if (VIEW == 3u) {
        if (screen) {
            let l = vec3<f32>(sv_pq_preview_one(v.x), sv_pq_preview_one(v.y), sv_pq_preview_one(v.z));
            // Rec. 2020 -> Rec. 709 (nvp_core::scene::rec2020_to_709).
            let d = vec3<f32>(dot(R2020_709_0, l), dot(R2020_709_1, l), dot(R2020_709_2, l));
            e = vec3<f32>(sv_srgb(d.x), sv_srgb(d.y), sv_srgb(d.z));
        } else {
            e = vec3<f32>(sv_pq_oetf(v.x * 0.0203), sv_pq_oetf(v.y * 0.0203), sv_pq_oetf(v.z * 0.0203));
        }
    } else {
        e = vec3<f32>(sv_srgb(v.x), sv_srgb(v.y), sv_srgb(v.z));
    }
    return pow(max(e, vec3<f32>(0.0)), vec3<f32>(s.p.y));
}
