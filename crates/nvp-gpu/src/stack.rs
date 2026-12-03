//! Live groups on the GPU: the pass that combines the children's pictures (`shaders/stack.wgsl`).
//! The CPU reference is `nvp_raster::stack_combine`; the rules are in `nvp_core::livegroup`.

use crate::BufferInit;
use nvp_core::{GroupMode, MAX_STACK};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct StackParams {
    mode: u32,
    count: u32,
    pad0: u32,
    pad1: u32,
}

pub(crate) struct StackPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl StackPipeline {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/stack.wgsl"));
        let mut entries: Vec<wgpu::BindGroupLayoutEntry> = (0..MAX_STACK as u32)
            .map(crate::compositor::texture_entry)
            .collect();
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: MAX_STACK as u32,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stack"),
            entries: &entries,
        });
        let pipeline = crate::compositor::fullscreen_pipeline(device, "stack", &shader, &layout);
        Self { pipeline, layout }
    }

    /// Combines `children` (work textures, bottom first, at most `MAX_STACK` are used) into
    /// `out` with `mode`. Unused slots are bound to `dummy` and never read.
    pub(crate) fn pass(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        children: &[wgpu::Texture],
        out: &wgpu::Texture,
        mode: GroupMode,
        dummy: &wgpu::Texture,
    ) {
        let count = children.len().min(MAX_STACK);
        let params = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stack params"),
            contents: bytemuck::bytes_of(&StackParams {
                mode: mode.index(),
                count: count as u32,
                pad0: 0,
                pad1: 0,
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let views: Vec<wgpu::TextureView> = (0..MAX_STACK)
            .map(|i| {
                children
                    .get(i)
                    .unwrap_or(dummy)
                    .create_view(&Default::default())
            })
            .collect();
        let mut entries: Vec<wgpu::BindGroupEntry> = views
            .iter()
            .enumerate()
            .map(|(i, v)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: wgpu::BindingResource::TextureView(v),
            })
            .collect();
        entries.push(wgpu::BindGroupEntry {
            binding: MAX_STACK as u32,
            resource: params.as_entire_binding(),
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stack"),
            layout: &self.layout,
            entries: &entries,
        });
        let out_view = out.create_view(&Default::default());
        let mut pass = crate::compositor::begin_pass(encoder, &out_view, "stack");
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
