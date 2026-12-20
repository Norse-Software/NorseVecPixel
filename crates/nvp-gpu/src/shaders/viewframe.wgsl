// A video frame through the view transform of a float document: linear working values ->
// display values (what a display-referred file holds; for PQ the HDR10 signal) as RGBA8,
// straight alpha. Put after view.wgsl. CPU reference: nvp_core::scene::SceneView::encode(.., false).

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(1) @binding(0) var<uniform> sv: SceneView;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let t = textureLoad(src_tex, vec2<i32>(pos.xy), 0);
    return vec4<f32>(sv_encode(t.rgb, sv, false), clamp(t.a, 0.0, 1.0));
}
