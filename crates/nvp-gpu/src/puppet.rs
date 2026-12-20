//! GPU draw of a puppet's bent mesh (`WarpKind::Triangles`, see `nvp_core::rig`): the mesh is
//! drawn as textured triangles from the layer's OWN texture into a cleared work texture, which
//! is then blended like any picture. The points and triangles go into ONE persistent vertex
//! buffer and ONE index buffer, each puppet of a compose in its own aligned range (several
//! puppets in one command encoder never overwrite each other before the submit), so nothing is
//! allocated per frame once the buffers have grown to the largest frame. The shader is
//! `shaders/puppet.wgsl`; its CPU reference is `nvp_raster::puppet::render_triangles`.

use nvp_core::Transform;

/// The uniform of `puppet.wgsl` (std140 layout, 96 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    size: [f32; 2],
    src_k: f32,
    mask_k: f32,
    src_origin: [i32; 2],
    src_size: [i32; 2],
    mask_origin: [i32; 2],
    mask_size: [i32; 2],
    src_is_srgb: u32,
    mask_enabled: u32,
    mask_default: f32,
    pad: f32,
    m0: [f32; 4],
    m1: [f32; 4],
}

/// Ranges in the buffers start on this many bytes.
const ALIGN: u64 = 256;

/// Where the source (and its mask) lie in their textures.
pub(crate) struct MeshSource<'a> {
    pub view: &'a wgpu::TextureView,
    pub origin: (i32, i32),
    pub size: (i32, i32),
    pub k: f32,
    pub srgb: bool,
    /// The work textures hold linear light (not sRGB-encoded values).
    pub linear_work: bool,
    pub mask: Option<MeshMask<'a>>,
}

/// The mask of a mesh source: view, origin, size, k, default value 0..1.
pub(crate) type MeshMask<'a> = (&'a wgpu::TextureView, (i32, i32), (i32, i32), f32, f32);

pub(crate) struct PuppetPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    vertices: Option<wgpu::Buffer>,
    indices: Option<wgpu::Buffer>,
    params: Option<wgpu::Buffer>,
    vcap: u64,
    icap: u64,
    pcap: u64,
    vused: u64,
    iused: u64,
    pused: u64,
    /// A 1 x 1 mask for puppets without one (bound but not read).
    no_mask: wgpu::TextureView,
    /// Kept between frames: the vertex and index bytes.
    vbytes: Vec<f32>,
    ibytes: Vec<u32>,
    /// The queue of the compose running now (set by `begin`).
    queue: Option<wgpu::Queue>,
}

impl PuppetPipeline {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/puppet.wgsl"));
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("puppet"),
            entries: &[
                tex(0),
                tex(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("puppet"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("puppet"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 8,
                            shader_location: 1,
                        },
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::compositor::WORK_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let one = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("puppet no mask"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            pipeline,
            layout,
            vertices: None,
            indices: None,
            params: None,
            vcap: 0,
            icap: 0,
            pcap: 0,
            vused: 0,
            iused: 0,
            pused: 0,
            no_mask: one.create_view(&Default::default()),
            vbytes: Vec::new(),
            ibytes: Vec::new(),
            queue: None,
        }
    }

    /// A compose begins: the buffers' ranges are free again.
    pub(crate) fn begin(&mut self, queue: &wgpu::Queue) {
        if self.queue.is_none() {
            self.queue = Some(queue.clone());
        }
        self.vused = 0;
        self.iused = 0;
        self.pused = 0;
    }

    /// Grows buffer `slot` to hold `need` bytes from offset `used` (keeping what earlier draws of
    /// this compose wrote by starting a fresh buffer that they no longer reference).
    fn room(
        device: &wgpu::Device,
        slot: &mut Option<wgpu::Buffer>,
        cap: &mut u64,
        used: &mut u64,
        need: u64,
        usage: wgpu::BufferUsages,
        label: &str,
    ) -> u64 {
        let offset = used.div_ceil(ALIGN) * ALIGN;
        if slot.is_none() || offset + need > *cap {
            let want = (offset + need).max(1 << 16).next_power_of_two();
            *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: want,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            *cap = want;
            *used = 0;
            return 0;
        }
        offset
    }

    /// Draws mesh `rest` -> `posed` (layer pixels) with triangles `tris` from `src` into
    /// `target` (cleared first) of `size` pixels; `to_target` maps layer pixels to target
    /// pixels.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        to_target: Transform,
        rest: &[[f32; 2]],
        posed: &[[f32; 2]],
        tris: &[[u32; 3]],
        src: &MeshSource<'_>,
    ) {
        let n = rest.len().min(posed.len());
        self.vbytes.clear();
        for (p, r) in posed.iter().zip(rest).take(n) {
            self.vbytes.extend_from_slice(&[p[0], p[1], r[0], r[1]]);
        }
        self.ibytes.clear();
        for t in tris {
            if t.iter().all(|&i| (i as usize) < n) {
                self.ibytes.extend_from_slice(t);
            }
        }
        let count = self.ibytes.len() as u32;
        let mut pass = crate::compositor::begin_pass(encoder, target, "puppet");
        if count == 0 {
            return;
        }
        let vlen = (self.vbytes.len() * 4) as u64;
        let ilen = (self.ibytes.len() * 4) as u64;
        let plen = std::mem::size_of::<Params>() as u64;
        let voff = Self::room(
            device,
            &mut self.vertices,
            &mut self.vcap,
            &mut self.vused,
            vlen,
            wgpu::BufferUsages::VERTEX,
            "puppet vertices",
        );
        let ioff = Self::room(
            device,
            &mut self.indices,
            &mut self.icap,
            &mut self.iused,
            ilen,
            wgpu::BufferUsages::INDEX,
            "puppet indices",
        );
        let poff = Self::room(
            device,
            &mut self.params,
            &mut self.pcap,
            &mut self.pused,
            plen,
            wgpu::BufferUsages::UNIFORM,
            "puppet params",
        );
        let (Some(vb), Some(ib), Some(pb), Some(queue)) =
            (&self.vertices, &self.indices, &self.params, &self.queue)
        else {
            return;
        };
        let (mask_view, mo, ms, mk, md, me) = match src.mask {
            Some((v, o, s, k, d)) => (v, o, s, k, d, 1u32),
            None => (&self.no_mask, (0, 0), (0, 0), 1.0, 1.0, 0u32),
        };
        let params = Params {
            size: [size.0 as f32, size.1 as f32],
            src_k: src.k,
            mask_k: mk,
            src_origin: [src.origin.0, src.origin.1],
            src_size: [src.size.0, src.size.1],
            mask_origin: [mo.0, mo.1],
            mask_size: [ms.0, ms.1],
            src_is_srgb: u32::from(src.srgb),
            mask_enabled: me,
            mask_default: md,
            pad: if src.linear_work { 1.0 } else { 0.0 },
            m0: [to_target.a, to_target.c, to_target.tx, 0.0],
            m1: [to_target.b, to_target.d, to_target.ty, 0.0],
        };
        queue.write_buffer(vb, voff, bytemuck::cast_slice(&self.vbytes));
        queue.write_buffer(ib, ioff, bytemuck::cast_slice(&self.ibytes));
        queue.write_buffer(pb, poff, bytemuck::bytes_of(&params));
        self.vused = voff + vlen;
        self.iused = ioff + ilen;
        self.pused = poff + plen;
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("puppet"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: pb,
                        offset: poff,
                        size: std::num::NonZeroU64::new(plen),
                    }),
                },
            ],
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_vertex_buffer(0, vb.slice(voff..voff + vlen));
        pass.set_index_buffer(ib.slice(ioff..ioff + ilen), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..count, 0, 0..1);
    }
}

/// The target pixels the bent mesh can reach (x, y, width, height), or `None` when it misses.
pub(crate) fn mesh_reach(
    posed: &[[f32; 2]],
    to_target: Transform,
    size: (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in posed {
        let (x, y) = to_target.apply((p[0], p[1]));
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return Some((0, 0, size.0, size.1));
    }
    let lim = 4.0e9f32;
    let x0 = ((x0.clamp(-lim, lim).floor() as i64) - 2).max(0);
    let y0 = ((y0.clamp(-lim, lim).floor() as i64) - 2).max(0);
    let x1 = ((x1.clamp(-lim, lim).ceil() as i64) + 2).min(i64::from(size.0));
    let y1 = ((y1.clamp(-lim, lim).ceil() as i64) + 2).min(i64::from(size.1));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}
