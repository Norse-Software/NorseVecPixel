//! GPU layer over wgpu. On Linux everything goes through Vulkan, which covers NVIDIA, AMD
//! and Intel with the same code. OpenGL is only an emergency fallback, and the CPU path in
//! `nvp-raster` is the reference everything here is verified against.

use std::fmt;

mod compositor;
mod context;
mod detailplan;
mod particles;
mod present;
mod puppet;
mod stack;
mod sticker;

pub use compositor::{
    AdaptiveRes, BoundedPasses, Compositor, DetailPicture, DetailPiece, DetailView, FramePipes,
    FrameReader, INTERACTION_FRAME_BUDGET_MS, InteractionReport, frame_texture,
};
pub use context::GpuContext;
pub use detailplan::{
    DetailPlan, detail_plan, filter_fits, filter_scale_limit, is_behind_effect, is_canvas_grid,
    reduced_view,
};
pub use present::{PresentParams, Presenter, snap_center};

/// `wgpu::util::DeviceExt::create_buffer_init` without its panic: when the card is out of memory
/// (another program can fill it) the buffer is invalid and wgpu's version panics on mapping it,
/// which took the whole program down. Here the buffer stays
/// invalid, the use of it is a graphics error that `on_uncaptured_error` logs, and the picture
/// is drawn again once there is memory.
trait BufferInit {
    fn buffer_init(&self, desc: &wgpu::util::BufferInitDescriptor) -> wgpu::Buffer;
}

impl BufferInit for wgpu::Device {
    fn buffer_init(&self, desc: &wgpu::util::BufferInitDescriptor) -> wgpu::Buffer {
        let unpadded = desc.contents.len() as wgpu::BufferAddress;
        let align = wgpu::COPY_BUFFER_ALIGNMENT - 1;
        let size = ((unpadded + align) & !align).max(wgpu::COPY_BUFFER_ALIGNMENT);
        let buffer = self.create_buffer(&wgpu::BufferDescriptor {
            label: desc.label,
            size,
            usage: desc.usage,
            mapped_at_creation: true,
        });
        if let Ok(mut range) = buffer.get_mapped_range_mut(..) {
            range
                .slice(..desc.contents.len())
                .copy_from_slice(desc.contents);
        }
        buffer.unmap();
        buffer
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl GpuVendor {
    /// From the PCI vendor id.
    pub fn from_pci(id: u32) -> Self {
        match id {
            0x10DE => GpuVendor::Nvidia,
            0x1002 | 0x1022 => GpuVendor::Amd,
            0x8086 => GpuVendor::Intel,
            _ => GpuVendor::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
}

impl fmt::Display for GpuInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} [{:?}, {}, {}] driver: {}",
            self.name, self.vendor, self.backend, self.device_type, self.driver
        )
    }
}

pub(crate) fn info_from(i: &wgpu::AdapterInfo) -> GpuInfo {
    GpuInfo {
        name: i.name.clone(),
        vendor: GpuVendor::from_pci(i.vendor),
        backend: format!("{:?}", i.backend),
        device_type: format!("{:?}", i.device_type),
        driver: format!("{} {}", i.driver, i.driver_info).trim().to_string(),
    }
}

/// Lists every GPU wgpu can use.
pub fn list_adapters() -> Vec<GpuInfo> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
        .iter()
        .map(|a| info_from(&a.get_info()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_ids() {
        assert_eq!(GpuVendor::from_pci(0x10DE), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci(0x1234), GpuVendor::Other);
    }

    /// An invalid buffer (here by a usage wgpu refuses; on a full card by running out of
    /// memory) must not panic like `create_buffer_init` does.
    #[test]
    fn a_buffer_the_card_refuses_is_no_panic() {
        for ctx in GpuContext::all_vulkan() {
            let scope = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let buffer = ctx.device.buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("refused"),
                contents: &[1, 2, 3, 4, 5],
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::UNIFORM,
            });
            let error = pollster::block_on(scope.pop());
            assert!(error.is_some(), "the usage should have been refused");
            drop(buffer);
            // A good buffer still holds its bytes (padded to four).
            let good = ctx.device.buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("good"),
                contents: &[7, 8, 9, 10, 11],
                usage: wgpu::BufferUsages::COPY_SRC,
            });
            assert_eq!(good.size(), 8);
        }
    }
}
