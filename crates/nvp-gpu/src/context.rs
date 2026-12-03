//! Device creation. The app itself gets its device from eframe; this is for tests,
//! benchmarks and headless tools.

use crate::GpuInfo;

pub struct GpuContext {
    pub info: GpuInfo,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// One context per Vulkan adapter (real GPUs and software rasterizers alike).
    /// Adapters that fail to give a device are skipped.
    pub fn all_vulkan() -> Vec<GpuContext> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        adapters
            .into_iter()
            .filter_map(|adapter| {
                let info = crate::info_from(&adapter.get_info());
                let (device, queue) =
                    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                        label: Some("nvp-gpu"),
                        required_limits: adapter.limits(),
                        ..Default::default()
                    }))
                    .ok()?;
                Some(GpuContext {
                    info,
                    device,
                    queue,
                })
            })
            .collect()
    }
}
