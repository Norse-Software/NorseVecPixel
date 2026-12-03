//! Compositing benchmark: `cargo run --release -p nvp-gpu --example bench [size] [layers] [blur]`.
//! With `blur` (a Gaussian blur radius) a live blur layer is added on top.
//! Reports the cost of the first compose (uploads everything), of a recompose after nothing
//! changed, and of a recompose after one brush-sized edit.

use std::time::Instant;

use nvp_core::{BlendMode, Document, LayerKind};
use nvp_gpu::{Compositor, GpuContext};

fn main() {
    let mut args = std::env::args().skip(1);
    let size: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(4000);
    let layers: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(20);
    let blur: Option<f32> = args.next().and_then(|s| s.parse().ok());

    let mut doc = Document::new(size, size, 72.0);
    let modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::SoftLight,
    ];
    let mut ids = Vec::new();
    for i in 0..layers {
        let id = doc
            .add_layer(None, format!("l{i}"), LayerKind::Pixel)
            .expect("layer");
        let img = doc.pixels_mut(id).expect("pixels");
        // Fill whole tiles with distinct colours (every tile present = worst case).
        let (cols, rows) = img.tile_grid();
        for ty in 0..rows {
            for tx in 0..cols {
                let c = [
                    (tx * 40 + i as u32 * 7) as u8,
                    (ty * 40) as u8,
                    (i * 11) as u8,
                    255,
                ];
                img.fill_rect(tx * 256, ty * 256, 256, 256, c);
            }
        }
        let l = doc.layer_mut(id).expect("layer");
        l.blend = modes[i % modes.len()];
        l.opacity = 0.8;
        ids.push(id);
    }

    if let Some(radius) = blur {
        doc.add_filter_layer(None, "blur", nvp_core::Filter::GaussianBlur { radius })
            .expect("filter layer");
    }

    for ctx in GpuContext::all_vulkan() {
        println!("\n{}  ({size}x{size}, {layers} layers)", ctx.info);
        let mut comp = Compositor::new(&ctx.device);
        let wait = |ctx: &GpuContext| {
            let _ = ctx.device.poll(wgpu::PollType::wait_indefinitely());
        };

        let t = Instant::now();
        comp.compose(&ctx.device, &ctx.queue, &doc);
        wait(&ctx);
        println!(
            "first compose (upload + render): {:>8.1} ms",
            t.elapsed().as_secs_f64() * 1e3
        );

        let n = 20;
        let t = Instant::now();
        for _ in 0..n {
            comp.compose(&ctx.device, &ctx.queue, &doc);
        }
        wait(&ctx);
        println!(
            "recompose, nothing changed:      {:>8.1} ms",
            t.elapsed().as_secs_f64() * 1e3 / n as f64
        );

        let t = Instant::now();
        for k in 0..n {
            let img = doc.pixels_mut(ids[layers / 2]).expect("pixels");
            img.set_pixel(100 + k as u32, 100, [255, 0, 0, 255]);
            comp.compose(&ctx.device, &ctx.queue, &doc);
        }
        wait(&ctx);
        println!(
            "recompose after a 1-tile edit:   {:>8.1} ms",
            t.elapsed().as_secs_f64() * 1e3 / n as f64
        );
    }
}
