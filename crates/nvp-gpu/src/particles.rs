//! GPU draw of the particle emitter (`nvp_core::particles`): the CPU simulates the frame once
//! (closed form, no state), the list is written into ONE persistent storage buffer (each
//! particle layer of a compose gets its own aligned range, so several emitters in one command
//! encoder never overwrite each other before the submit), and one instanced draw of six
//! vertices per particle paints them with premultiplied "over" blending. Nothing is allocated
//! per frame once the buffer and the lists have grown to the largest frame.

use nvp_core::Fx;
use nvp_core::particles::{Particle, simulate};

/// One particle as the shader reads it (48 bytes, std430).
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuParticle {
    pos: [f32; 2],
    radius: f32,
    stretch: f32,
    dir: [f32; 2],
    alpha: f32,
    shape: u32,
    colour: [f32; 4],
}

/// The header before the particles of one draw.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Header {
    size: [f32; 2],
    count: u32,
    pad: u32,
}

/// Ranges in the storage buffer start on this many bytes (the storage offset alignment every
/// adapter allows).
const ALIGN: u64 = 256;

pub(crate) struct ParticlePipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    buffer: Option<wgpu::Buffer>,
    /// Bytes of `buffer`.
    capacity: u64,
    /// Bytes handed out since the compose began.
    used: u64,
    /// The queue of the compose running now (set by `begin`).
    queue: Option<wgpu::Queue>,
    /// Kept between frames: the simulated list and its GPU form.
    list: Vec<Particle>,
    bytes: Vec<u8>,
}

impl ParticlePipeline {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/particles.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particles"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let over = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("particles"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::compositor::WORK_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: over,
                        alpha: over,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            layout,
            buffer: None,
            capacity: 0,
            used: 0,
            queue: None,
            list: Vec::new(),
            bytes: Vec::new(),
        }
    }

    /// A compose begins: the buffer's ranges are free again.
    pub(crate) fn begin(&mut self, queue: &wgpu::Queue) {
        self.used = 0;
        if self.queue.is_none() {
            self.queue = Some(queue.clone());
        }
    }

    /// Simulates `fx` at its clock on a canvas of `canvas` and paints the particles into
    /// `target` (cleared first) of `size` pixels. `encoded`: colours stay sRGB-encoded (an
    /// sRGB-blended document), else they are turned into linear light.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        fx: &Fx,
        canvas: (u32, u32),
        size: (u32, u32),
        encoded: bool,
    ) {
        let mut list = std::mem::take(&mut self.list);
        simulate(fx, (canvas.0 as f32, canvas.1 as f32), &mut list);
        let count = list.len();
        self.bytes.clear();
        self.bytes.extend_from_slice(bytemuck::bytes_of(&Header {
            size: [size.0 as f32, size.1 as f32],
            count: count as u32,
            pad: 0,
        }));
        let lin = |v: f32| {
            if encoded {
                v.clamp(0.0, 1.0)
            } else {
                srgb_to_linear(v)
            }
        };
        for p in &list {
            self.bytes
                .extend_from_slice(bytemuck::bytes_of(&GpuParticle {
                    pos: [p.x, p.y],
                    radius: p.radius,
                    stretch: p.stretch,
                    dir: p.dir,
                    alpha: p.alpha,
                    shape: p.shape,
                    colour: [lin(p.colour[0]), lin(p.colour[1]), lin(p.colour[2]), 1.0],
                }));
        }
        self.list = list;
        // A storage binding needs at least one element.
        if count == 0 {
            self.bytes
                .extend_from_slice(bytemuck::bytes_of(&GpuParticle::default()));
        }
        let len = self.bytes.len() as u64;
        let offset = self.used.div_ceil(ALIGN) * ALIGN;
        if offset + len > self.capacity {
            // Grow (to the next power of two, at least 1 MB); earlier draws of this compose keep
            // the old buffer alive through their bind groups.
            let want = (offset + len).max(1 << 20).next_power_of_two();
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("particles"),
                size: want,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity = want;
            self.used = 0;
        }
        let offset = self.used.div_ceil(ALIGN) * ALIGN;
        let Some(buffer) = self.buffer.as_ref() else {
            return;
        };
        match &self.queue {
            Some(q) => q.write_buffer(buffer, offset, &self.bytes),
            None => return,
        }
        self.used = offset + len;
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particles"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset,
                    size: std::num::NonZeroU64::new(len),
                }),
            }],
        });
        let mut pass = crate::compositor::begin_pass(encoder, target, "particles");
        if count > 0 {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..6, 0..count as u32);
        }
    }
}

/// sRGB-encoded value -> linear light (the shader's `dec`, without the clamp's effect for
/// values in range).
fn srgb_to_linear(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
