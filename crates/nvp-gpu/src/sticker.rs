//! The sticker outline's distance field on the GPU: jump flooding (`shaders/sticker.wgsl`).
//! The CPU reference is `nvp_raster::sticker`, which uses an exact distance transform.
//!
//! The passes are one seed pass, `log2(reach)` steps (plus one repeated step that cures most of
//! the method's rare wrong-neighbour cases) and one pass that turns the nearest-seed field into
//! the coverage of the two rings. They work on two 16-bit integer textures that keep the
//! coordinates of the nearest seed; nothing is read back.

use crate::BufferInit;
use nvp_core::filter::{STICKER_ALPHA_CUT, StickerOutline};

const FLOOD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Uint;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    step: i32,
    corners: u32,
    effect_only: u32,
    pad: u32,
    size: [i32; 2],
    w1: f32,
    w2: f32,
    cut: f32,
    pad1: f32,
    pad2: f32,
    pad3: f32,
}

struct Flood {
    size: (u32, u32),
    a: wgpu::Texture,
    b: wgpu::Texture,
}

pub(crate) struct StickerPipeline {
    seed: wgpu::RenderPipeline,
    step: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    flood: Option<Flood>,
    /// 1 x 1 stand-in for the field while it is not read (the seed pass).
    dummy: wgpu::Texture,
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    entry: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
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

fn flood_texture(device: &wgpu::Device, size: (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sticker flood"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FLOOD_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// The reach in target pixels of a ring of `width` canvas pixels seen through a camera of
/// `scale` (target pixels per canvas pixel): the ring ends `width` pixels from the CENTRE of the
/// last shape pixel at 1x, which is `width + 0.5` from its edge; the magnified shape pixel's
/// centre is half a target pixel inside the edge. Negative for no ring.
pub fn ring_reach(width: f32, scale: f32) -> f32 {
    if width <= 0.0 {
        -1.0
    } else {
        (width + 0.5) * scale - 0.5
    }
}

/// The jump distances of a field that must be right up to `reach` pixels from the shape:
/// powers of two from the largest not above `reach + 1` down to 1, then 1 once more.
pub fn steps(reach: f32, longest_side: u32) -> Vec<i32> {
    let n = (reach.max(1.0).ceil() as u32 + 1).max(2);
    let mut k = 1u32 << n.ilog2();
    // Jumps past the picture never find anything.
    let cap = longest_side.max(2).next_power_of_two() / 2;
    k = k.min(cap.max(1));
    let mut out = Vec::new();
    while k >= 1 {
        out.push(k as i32);
        k /= 2;
    }
    out.push(1);
    out
}

impl StickerPipeline {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/sticker.wgsl"));
        let uniform = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uint_texture = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Uint,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sticker"),
            entries: &[
                uint_texture,
                uniform,
                crate::compositor::texture_entry(2),
                crate::compositor::texture_entry(3),
            ],
        });
        Self {
            seed: pipeline(
                device,
                &shader,
                &layout,
                "sticker seed",
                "fs_seed",
                FLOOD_FORMAT,
            ),
            step: pipeline(
                device,
                &shader,
                &layout,
                "sticker step",
                "fs_step",
                FLOOD_FORMAT,
            ),
            resolve: pipeline(
                device,
                &shader,
                &layout,
                "sticker resolve",
                "fs_resolve",
                crate::compositor::WORK_FORMAT,
            ),
            layout,
            flood: None,
            dummy: flood_texture(device, (1, 1)),
        }
    }

    /// Makes (or keeps) the field textures for a target of `size`.
    pub(crate) fn prepare(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.flood.as_ref().is_some_and(|f| f.size != size) {
            self.flood = None;
        }
        if self.flood.is_none() {
            self.flood = Some(Flood {
                size,
                a: flood_texture(device, size),
                b: flood_texture(device, size),
            });
        }
    }

    /// Lets go of big field textures (more than 16 megapixels) after use.
    pub(crate) fn release_if_big(&mut self) {
        if self
            .flood
            .as_ref()
            .is_some_and(|f| u64::from(f.size.0) * u64::from(f.size.1) > 16_000_000)
        {
            self.flood = None;
        }
    }

    /// Bytes of the kept field textures.
    pub(crate) fn bytes(&self) -> u64 {
        self.flood
            .as_ref()
            .map_or(0, |f| 2 * 4 * u64::from(f.size.0) * u64::from(f.size.1))
    }

    /// Writes the coverage of the rings (red: inner ring, green: both) of the shape in `src`
    /// (its alpha, or `aux` over `src` in "effect only" mode) into `out`. `prepare` came first.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn field(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        aux: &wgpu::TextureView,
        out: &wgpu::TextureView,
        size: (u32, u32),
        s: &StickerOutline,
        scale: f32,
        effect_only: bool,
    ) {
        let Some(flood) = &self.flood else { return };
        let w1 = if s.opacity > 0.0 {
            ring_reach(s.width, scale)
        } else {
            -1.0
        };
        let w2 = if s.opacity2 > 0.0 && s.width2 > 0.0 {
            ring_reach(s.width + s.width2, scale)
        } else {
            -1.0
        };
        let reach = w1.max(w2).max(0.0);
        let mut params = Params {
            step: 0,
            corners: s.corners.min(1),
            effect_only: u32::from(effect_only),
            pad: 0,
            size: [size.0 as i32, size.1 as i32],
            w1,
            w2,
            cut: STICKER_ALPHA_CUT,
            pad1: 0.0,
            pad2: 0.0,
            pad3: 0.0,
        };
        let make = |params: &Params| {
            device.buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sticker params"),
                contents: bytemuck::bytes_of(params),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        let group = |label: &str, field: &wgpu::TextureView, buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(field),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(aux),
                    },
                ],
            })
        };
        let views = [
            flood.a.create_view(&Default::default()),
            flood.b.create_view(&Default::default()),
        ];
        let dummy = self.dummy.create_view(&Default::default());
        {
            let buffer = make(&params);
            let g = group("sticker seed", &dummy, &buffer);
            let mut pass = crate::compositor::begin_pass(encoder, &views[0], "sticker seed");
            pass.set_pipeline(&self.seed);
            pass.set_bind_group(0, &g, &[]);
            pass.draw(0..3, 0..1);
        }
        let mut from = 0usize;
        for step in steps(reach, size.0.max(size.1)) {
            params.step = step;
            let buffer = make(&params);
            let g = group("sticker step", &views[from], &buffer);
            let mut pass = crate::compositor::begin_pass(encoder, &views[1 - from], "sticker step");
            pass.set_pipeline(&self.step);
            pass.set_bind_group(0, &g, &[]);
            pass.draw(0..3, 0..1);
            from = 1 - from;
        }
        let buffer = make(&params);
        let g = group("sticker resolve", &views[from], &buffer);
        let mut pass = crate::compositor::begin_pass(encoder, out, "sticker resolve");
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, &g, &[]);
        pass.draw(0..3, 0..1);
    }
}
