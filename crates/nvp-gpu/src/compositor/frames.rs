//! Frames leaving the compositor for video export and the RAM preview, without stalls.
//!
//! EXPORT ([`FrameReader`]): the composite (linear RGBA16F) is turned into sRGB-encoded RGBA8 by
//! one full-screen pass on the GPU and copied into one of a ring of staging buffers, whose map is
//! requested at once. The caller keeps several frames in flight (compose frame n + k while frame
//! n is read), so the copy back overlaps the composing of the next frames and the conversion
//! does not cost processor time; a frame read back is 4 bytes a pixel instead of 8 (or 16 as
//! floats). With `linear` the RGBA16F composite is copied too (EXR and deep sequences).
//! Nothing is allocated per frame: the ring's textures and buffers are made once.
//!
//! RAM PREVIEW ([`Compositor::encode_frame`], [`Compositor::show_frame`]): a composed frame is
//! kept as an RGBA8 texture on the card (half the memory of the composite, no mip levels) and
//! shown again later by decoding it into the display texture (one pass and the mip chain), so
//! a cached frame costs well under a millisecond to show whatever the document holds.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use super::{Compositor, WORK_FORMAT, begin_pass};

/// The pipelines and layout the frame passes use (made once per device).
pub struct FramePipes {
    layout: wgpu::BindGroupLayout,
    encode8: wgpu::RenderPipeline,
    decode8: wgpu::RenderPipeline,
    /// The view transform of a float document for video frames (`set_scene_view`).
    view: Option<ViewPass>,
}

/// `encode8` through a view transform: its pipeline (the transform is a pipeline constant) and
/// the settings as a uniform (group 1).
struct ViewPass {
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(entry),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&pl),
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
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl FramePipes {
    pub fn new(device: &wgpu::Device) -> FramePipes {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("frames"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/mip.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frames"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let encode8 = pipeline(
            device,
            &layout,
            &shader,
            "fs_encode8",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let decode8 = pipeline(device, &layout, &shader, "fs_decode", WORK_FORMAT);
        FramePipes {
            layout,
            encode8,
            decode8,
            view: None,
        }
    }

    /// Frames encoded by `encode_frame` go through the view transform of a float document
    /// (`None` or a plain view: the sRGB curve, as before). Made once per export, not per frame.
    pub fn set_scene_view(&mut self, device: &wgpu::Device, view: Option<nvp_core::SceneView>) {
        use crate::BufferInit;
        let Some(v) = view.filter(|v| !v.is_plain()) else {
            self.view = None;
            return;
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("view frame"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../shaders/view.wgsl"),
                    include_str!("../shaders/viewframe.wgsl")
                )
                .into(),
            ),
        });
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("view frame"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("view frame"),
            bind_group_layouts: &[Some(&self.layout), Some(&layout1)],
            immediate_size: 0,
        });
        let constants = [("VIEW", f64::from(v.transform.index()))];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("view frame"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &constants,
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let buffer = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("view frame"),
            contents: bytemuck::cast_slice(&v.uniform()),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view frame"),
            layout: &layout1,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        self.view = Some(ViewPass { pipeline, bind });
    }

    fn pass(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipe: &wgpu::RenderPipeline,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
    ) {
        self.pass_with(device, encoder, pipe, src, dst, None);
    }

    fn pass_with(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipe: &wgpu::RenderPipeline,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        extra: Option<&wgpu::BindGroup>,
    ) {
        let view = src.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        let out = dst.create_view(&Default::default());
        let mut pass = begin_pass(encoder, &out, "frame");
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bind, &[]);
        if let Some(extra) = extra {
            pass.set_bind_group(1, extra, &[]);
        }
        pass.draw(0..3, 0..1);
    }
}

/// A texture holding one frame as sRGB-encoded RGBA8 (straight alpha).
pub fn frame_texture(device: &wgpu::Device, (w, h): (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame rgba8"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

impl Compositor {
    /// Draws the last composite into `dst` (an RGBA8 [`frame_texture`] of the canvas size) as
    /// sRGB-encoded values. Recorded into `encoder`; false when there is no composite of that
    /// size (a proxy canvas, nothing composed).
    pub fn encode_frame(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipes: &FramePipes,
        dst: &wgpu::Texture,
    ) -> bool {
        let Some(src) = self.result() else {
            return false;
        };
        if self.proxy
            || self.display_scale != 1.0
            || (src.width(), src.height()) != (dst.width(), dst.height())
        {
            return false;
        }
        match &pipes.view {
            Some(v) => pipes.pass_with(device, encoder, &v.pipeline, src, dst, Some(&v.bind)),
            None => pipes.pass(device, encoder, &pipes.encode8, src, dst),
        }
        true
    }

    /// Shows a frame kept by [`encode_frame`](Self::encode_frame) as the composite (display
    /// texture and its mip levels), as if `compose` had drawn it. False when the size differs.
    pub fn show_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipes: &FramePipes,
        frame: &wgpu::Texture,
    ) -> bool {
        if (frame.width(), frame.height()) != self.size || self.proxy {
            return false;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("show frame"),
        });
        let work = self.acquire(device);
        pipes.pass(device, &mut encoder, &pipes.decode8, frame, &work);
        self.update_display(device, &mut encoder, &work);
        self.display_scale = 1.0;
        self.pool.push(work);
        queue.submit([encoder.finish()]);
        self.composed = true;
        true
    }
}

/// States of a ring slot.
const FREE: u8 = 0;
const WAITING: u8 = 1;
const MAPPED: u8 = 2;
const FAILED: u8 = 3;

struct Slot {
    texture: wgpu::Texture,
    rgba: wgpu::Buffer,
    linear: Option<wgpu::Buffer>,
    state: Arc<AtomicU8>,
    linear_state: Arc<AtomicU8>,
}

/// Reads composed frames back through a ring of staging buffers (see the module comment).
pub struct FrameReader {
    pipes: FramePipes,
    size: (u32, u32),
    padded8: u32,
    padded16: u32,
    slots: Vec<Slot>,
}

fn staging(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame read-back"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

fn half_to_f32(h: u16) -> f32 {
    let s = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = i32::from((h >> 10) & 0x1f);
    let m = f32::from(h & 0x3ff);
    match e {
        0 => s * m * (1.0 / 16_777_216.0),
        31 => {
            if m == 0.0 {
                s * f32::INFINITY
            } else {
                0.0
            }
        }
        _ => s * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

impl FrameReader {
    /// A reader for frames of `size` with `slots` frames in flight; `linear` also reads the
    /// float composite.
    pub fn new(device: &wgpu::Device, size: (u32, u32), slots: usize, linear: bool) -> FrameReader {
        let (w, h) = size;
        let padded8 = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let padded16 = (w * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let slots = (0..slots.max(1))
            .map(|_| Slot {
                texture: frame_texture(device, size),
                rgba: staging(device, u64::from(padded8) * u64::from(h)),
                linear: linear.then(|| staging(device, u64::from(padded16) * u64::from(h))),
                state: Arc::new(AtomicU8::new(FREE)),
                linear_state: Arc::new(AtomicU8::new(FREE)),
            })
            .collect();
        FrameReader {
            pipes: FramePipes::new(device),
            size,
            padded8,
            padded16,
            slots,
        }
    }

    /// Frames read from now on go through the view transform of a float document (see
    /// `FramePipes::set_scene_view`).
    pub fn set_scene_view(&mut self, device: &wgpu::Device, view: Option<nvp_core::SceneView>) {
        self.pipes.set_scene_view(device, view);
    }

    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// Bytes of GPU memory the ring holds.
    pub fn bytes(&self) -> u64 {
        let (w, h) = (u64::from(self.size.0), u64::from(self.size.1));
        let per = w * h * 4
            + u64::from(self.padded8) * h
            + self.slots.first().map_or(0, |s| {
                if s.linear.is_some() {
                    u64::from(self.padded16) * h
                } else {
                    0
                }
            });
        per * self.slots.len() as u64
    }

    /// Starts reading the compositor's last composite into `slot` (the slot must have been
    /// fetched or never used). False when the composite has another size.
    pub fn submit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &Compositor,
        slot: usize,
    ) -> bool {
        let (w, h) = self.size;
        let Some(s) = self.slots.get(slot) else {
            return false;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame read-back"),
        });
        if !compositor.encode_frame(device, &mut encoder, &self.pipes, &s.texture) {
            return false;
        }
        let extent = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        encoder.copy_texture_to_buffer(
            s.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &s.rgba,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded8),
                    rows_per_image: Some(h),
                },
            },
            extent,
        );
        if let (Some(buf), Some(src)) = (&s.linear, compositor.result()) {
            encoder.copy_texture_to_buffer(
                src.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: buf,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(self.padded16),
                        rows_per_image: Some(h),
                    },
                },
                extent,
            );
        }
        queue.submit([encoder.finish()]);
        let map = |buf: &wgpu::Buffer, state: &Arc<AtomicU8>| {
            state.store(WAITING, Ordering::Release);
            let st = state.clone();
            buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                st.store(if r.is_ok() { MAPPED } else { FAILED }, Ordering::Release);
            });
        };
        map(&s.rgba, &s.state);
        if let Some(buf) = &s.linear {
            map(buf, &s.linear_state);
        }
        true
    }

    /// Waits for `slot` and copies it out: RGBA8 (sRGB, straight) into `rgba`, and the linear
    /// floats into `linear` when it is not empty. The slot is free again afterwards.
    pub fn fetch(
        &mut self,
        device: &wgpu::Device,
        slot: usize,
        rgba: &mut [u8],
        linear: &mut [[f32; 4]],
    ) -> Result<(), String> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let s = self.slots.get(slot).ok_or("no such read-back slot")?;
        let wait = |state: &AtomicU8| -> Result<(), String> {
            loop {
                match state.load(Ordering::Acquire) {
                    MAPPED => return Ok(()),
                    FAILED => return Err("the graphics card could not hand the frame back".into()),
                    FREE => return Err("nothing was read into this slot".into()),
                    _ => {
                        device
                            .poll(wgpu::PollType::wait_indefinitely())
                            .map_err(|e| format!("graphics device: {e}"))?;
                    }
                }
            }
        };
        wait(&s.state)?;
        {
            let data = s
                .rgba
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("read-back: {e}"))?;
            let row = w * 4;
            for (y, dst) in rgba.chunks_exact_mut(row).take(h).enumerate() {
                let at = y * self.padded8 as usize;
                dst.copy_from_slice(&data[at..at + row]);
            }
        }
        s.rgba.unmap();
        s.state.store(FREE, Ordering::Release);
        if let Some(buf) = &s.linear {
            wait(&s.linear_state)?;
            if !linear.is_empty() {
                let data = buf
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| format!("read-back: {e}"))?;
                for (y, dst) in linear.chunks_exact_mut(w).take(h).enumerate() {
                    let at = y * self.padded16 as usize;
                    for (x, px) in dst.iter_mut().enumerate() {
                        let p = at + x * 8;
                        let ch = |i: usize| {
                            half_to_f32(u16::from_le_bytes([data[p + i * 2], data[p + i * 2 + 1]]))
                        };
                        *px = [ch(0), ch(1), ch(2), ch(3)];
                    }
                }
            }
            buf.unmap();
            s.linear_state.store(FREE, Ordering::Release);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::half_to_f32;

    #[test]
    fn halves_decode() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0), 0.0);
        assert!((half_to_f32(0x7bff) - 65504.0).abs() < 1e-3);
    }
}
