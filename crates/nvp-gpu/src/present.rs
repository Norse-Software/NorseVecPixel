//! Draws the composited document into a render pass owned by someone else (egui, in the app).

use crate::BufferInit;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    center: [f32; 2],
    size: [f32; 2],
    inv0: [f32; 2],
    inv1: [f32; 2],
    cell: f32,
    scale: f32,
    max_lod: f32,
    encode_srgb: u32,
    /// canvas -> detail texture pixels, rows (a, c, tx) and (b, d, ty); `detail.z` is 1 when a
    /// detail texture is bound, `detail_size` its size.
    detail0: [f32; 4],
    detail1: [f32; 4],
    detail_size: [f32; 2],
    detail_on: u32,
    /// Exposure in stops applied to the picture before it is shown (HDR viewing).
    exposure: f32,
    lut_on: u32,
    gamut_on: u32,
    lut_n: f32,
    /// 1 = the picture's texels are mixed on sRGB-encoded values when filtered (an sRGB-blended
    /// document, see `Presenter::set_encoded_filtering`).
    filter_enc: u32,
    tex_k: [f32; 2],
    scene_on: u32,
    pad2: f32,
    /// The view transform (`nvp_core::scene::SceneView::uniform`).
    sv: [[f32; 4]; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct PresentParams {
    /// Where the centre of the document is, in framebuffer pixels.
    pub center_px: [f32; 2],
    /// View rotation in radians (clockwise on screen).
    pub rotation: f32,
    /// Framebuffer pixels per document pixel.
    pub scale: f32,
    /// Checkerboard cell size in framebuffer pixels.
    pub cell_px: f32,
    /// Exposure in stops (0 = as it is); for looking at floating-point (HDR) pictures.
    pub exposure_ev: f32,
}

/// The page centre to draw with: at exactly 100 % (one document pixel per framebuffer pixel)
/// and without a turn the centre is moved by less than half a pixel so that the page's corner
/// lands on a whole framebuffer pixel and every document pixel covers exactly one screen pixel
/// (the presenter then reads texels without filtering). Any other view is returned unchanged.
/// Overlays drawn over the page must use the same centre.
pub fn snap_center(
    center_px: [f32; 2],
    doc_size: (u32, u32),
    scale: f32,
    rotation: f32,
) -> [f32; 2] {
    let turned = rotation.rem_euclid(std::f32::consts::TAU);
    let upright = turned < 1e-6 || std::f32::consts::TAU - turned < 1e-6;
    if (scale - 1.0).abs() >= 1e-3 || !upright || !center_px.iter().all(|v| v.is_finite()) {
        return center_px;
    }
    let snap = |c: f32, side: u32| {
        let half = side as f32 / 2.0;
        (c - half).round() + half
    };
    [
        snap(center_px[0], doc_size.0),
        snap(center_px[1], doc_size.1),
    ]
}

pub struct Presenter {
    dummy: wgpu::Texture,
    /// One pipeline per view transform (`VIEW` of view.wgsl), made when first used; the
    /// Standard one at once.
    pipelines: [Option<wgpu::RenderPipeline>; 4],
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    target_format: wgpu::TextureFormat,
    /// The scene-referred view of a float document (`None` = the plain sRGB curve).
    scene: Option<nvp_core::SceneView>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    encode_srgb: bool,
    /// The table that turns picture colours into screen colours (proof, grey, monitor).
    lut: Option<(wgpu::Texture, u32)>,
    dummy_lut: wgpu::Texture,
    gamut_warning: bool,
    /// Filter (zoomed out, between texels) on encoded values: an sRGB-blended document.
    encoded_filtering: bool,
    bind_group: Option<wgpu::BindGroup>,
}

impl Presenter {
    /// `target_format` is the format of the surface the pass renders to.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("present"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("shaders/view.wgsl"),
                    include_str!("shaders/present.wgsl")
                )
                .into(),
            ),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("present"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = make_pipeline(device, &shader, &pipeline_layout, target_format, 0);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no detail"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let dummy_lut = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no view table"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            lut: None,
            dummy_lut,
            gamut_warning: false,
            encoded_filtering: false,
            dummy,
            pipelines: [Some(pipeline), None, None, None],
            shader,
            pipeline_layout,
            target_format,
            scene: None,
            layout,
            sampler,
            encode_srgb: !target_format.is_srgb(),
            bind_group: None,
        }
    }

    /// Sets the table that turns the picture's colours into the colours for the screen (a soft
    /// proof, greyscale, the monitor's profile): `n` x `n` x `n` entries, `data[r + n * (g + n * b)]`,
    /// RGB sRGB-encoded and alpha = 1 for colours the simulated device cannot reproduce.
    /// `None` shows the picture as it is. `gamut_warning` marks the flagged colours.
    pub fn set_view_lut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: Option<(u32, &[[f32; 4]])>,
        gamut_warning: bool,
    ) {
        self.gamut_warning = gamut_warning;
        let Some((n, data)) = lut.filter(|(n, d)| *n >= 2 && d.len() == (*n as usize).pow(3))
        else {
            self.lut = None;
            return;
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("view table"),
            size: wgpu::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: n,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bytes: Vec<u8> = data
            .iter()
            .flatten()
            .flat_map(|v| crate::compositor::f16_bits(*v).to_le_bytes())
            .collect();
        queue.write_texture(
            texture.as_image_copy(),
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(n * 8),
                rows_per_image: Some(n),
            },
            wgpu::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: n,
            },
        );
        self.lut = Some((texture, n));
    }

    /// Mixes texels on sRGB-encoded values when the view filters the picture (zoomed out or
    /// at a zoom between whole steps), as an sRGB-blended document shrinks and blends: pass
    /// `Compositor::blends_encoded`. The textures stay linear light; only the mixing changes.
    pub fn set_encoded_filtering(&mut self, on: bool) {
        self.encoded_filtering = on;
    }

    /// Sets the scene-referred view of a float document (working space matrix, view transform,
    /// exposure, gamma); `None` or a plain view shows the picture with the sRGB curve as before.
    /// Cheap: the pipeline of a transform is made once, the settings travel in the uniform.
    pub fn set_scene_view(&mut self, device: &wgpu::Device, view: Option<nvp_core::SceneView>) {
        let view = view.filter(|v| !v.is_plain());
        if let Some(v) = view {
            let k = v.transform.index() as usize;
            if self.pipelines[k].is_none() {
                self.pipelines[k] = Some(make_pipeline(
                    device,
                    &self.shader,
                    &self.pipeline_layout,
                    self.target_format,
                    k as u32,
                ));
            }
        }
        self.scene = view;
    }

    /// The view set by `set_scene_view`.
    pub fn scene_view(&self) -> Option<nvp_core::SceneView> {
        self.scene
    }

    /// Call before `draw` each frame (the composited texture may have changed).
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        texture: &wgpu::Texture,
        doc_size: (u32, u32),
        params: PresentParams,
        detail: Option<(&wgpu::Texture, crate::DetailView)>,
    ) {
        // screen = center + R(rot) * (doc - doc_centre) * scale, so the inverse is R(-rot) / scale.
        let (sin, cos) = params.rotation.sin_cos();
        let inv_scale = 1.0 / params.scale.max(1e-6);
        let uniform = Uniform {
            center: params.center_px,
            size: [doc_size.0 as f32, doc_size.1 as f32],
            inv0: [cos * inv_scale, -sin * inv_scale],
            inv1: [sin * inv_scale, cos * inv_scale],
            cell: params.cell_px.max(1.0),
            scale: params.scale,
            max_lod: texture.mip_level_count().saturating_sub(1) as f32,
            encode_srgb: u32::from(self.encode_srgb),
            detail0: detail.map_or([0.0; 4], |(_, v)| {
                [v.camera.a, v.camera.c, v.camera.tx, 0.0]
            }),
            detail1: detail.map_or([0.0; 4], |(_, v)| {
                [v.camera.b, v.camera.d, v.camera.ty, 0.0]
            }),
            detail_size: detail.map_or([1.0; 2], |(_, v)| [v.size.0 as f32, v.size.1 as f32]),
            detail_on: u32::from(detail.is_some()),
            exposure: params.exposure_ev,
            lut_on: u32::from(self.lut.is_some()),
            gamut_on: u32::from(self.gamut_warning),
            lut_n: self.lut.as_ref().map_or(2.0, |l| l.1 as f32),
            filter_enc: u32::from(self.encoded_filtering),
            tex_k: [
                texture.width() as f32 / doc_size.0.max(1) as f32,
                texture.height() as f32 / doc_size.1.max(1) as f32,
            ],
            scene_on: u32::from(self.scene.is_some()),
            pad2: 0.0,
            sv: self.scene.unwrap_or_default().uniform(),
        };
        let buffer = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("present uniform"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let lut_view = self
            .lut
            .as_ref()
            .map_or(&self.dummy_lut, |l| &l.0)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let detail_view = detail.map_or_else(
            || {
                self.dummy
                    .create_view(&wgpu::TextureViewDescriptor::default())
            },
            |(t, _)| t.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("present"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&detail_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&lut_view),
                },
            ],
        }));
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(bind_group) = &self.bind_group else {
            return;
        };
        let k = self.scene.map_or(0, |v| v.transform.index() as usize);
        let Some(pipeline) = self.pipelines[k].as_ref().or(self.pipelines[0].as_ref()) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The presenter's pipeline for view transform `view` (the `VIEW` constant of view.wgsl).
fn make_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    target_format: wgpu::TextureFormat,
    view: u32,
) -> wgpu::RenderPipeline {
    let constants = [("VIEW", f64::from(view))];
    let options = wgpu::PipelineCompilationOptions {
        constants: &constants,
        ..Default::default()
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("present"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            compilation_options: options,
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    /// The Rec. 2020 -> Rec. 709 rows written into view.wgsl are the matrix the CPU uses.
    #[test]
    fn the_shader_constants_are_the_rust_matrix() {
        let src = include_str!("shaders/view.wgsl");
        let m = nvp_core::scene::rec2020_to_709();
        for (row, want) in m.iter().enumerate() {
            let tag = format!("const R2020_709_{row}: vec3<f32> = vec3<f32>(");
            let at = src.find(&tag).expect("constant in view.wgsl") + tag.len();
            let end = at + src[at..].find(')').expect("closing bracket");
            let got: Vec<f32> = src[at..end]
                .split(',')
                .map(|v| v.trim().parse().expect("a number"))
                .collect();
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 2e-6, "row {row}: {got:?} vs {want:?}");
            }
        }
    }
}
