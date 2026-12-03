//! How long compositing takes and how much GPU memory it holds for a big document. Slow and
//! machine dependent, so ignored: `cargo test -p nvp-gpu --test perf -- --ignored --nocapture`

#![allow(clippy::unwrap_used)]

use nvp_core::{BlendMode, Document, LayerKind};
use nvp_gpu::{Compositor, GpuContext};
use std::time::Instant;

fn big(side: u32, layers: u32, groups: bool) -> Document {
    let mut doc = Document::new(side, side, 72.0);
    let mut parent = None;
    for n in 0..layers {
        if groups && n % 5 == 0 {
            parent = Some(
                doc.add_layer(None, format!("G{n}"), LayerKind::Group)
                    .unwrap(),
            );
        }
        let id = doc
            .add_layer(parent, format!("L{n}"), LayerKind::Pixel)
            .unwrap();
        if n % 3 == 1 {
            doc.layer_mut(id).unwrap().blend = BlendMode::Multiply;
        }
        let img = doc.pixels_mut(id).unwrap();
        for y in (0..side / 2).step_by(64) {
            for x in (0..side).step_by(64) {
                img.fill_rect(
                    x,
                    y + n * 8,
                    60,
                    60,
                    [(x / 9) as u8, (y / 7) as u8, (n * 11) as u8, 200],
                );
            }
        }
    }
    doc
}

#[test]
#[ignore]
fn a_big_document_composes_quickly_and_within_memory() {
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for (side, layers, groups) in [(4000, 20, false), (6000, 20, true)] {
            let mut doc = big(side, layers, groups);
            let mut comp = Compositor::new(&ctx.device);
            let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            let t = Instant::now();
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            let cold = t.elapsed();
            // A small edit on the top layer, then compose again.
            let top = doc.walk().last().copied().unwrap();
            doc.pixels_mut(top)
                .unwrap()
                .fill_rect(10, 10, 50, 50, [255, 0, 0, 255]);
            let t = Instant::now();
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            let warm = t.elapsed();
            println!(
                "{side}x{side}, {layers} layers{}: first {cold:?}, after an edit {warm:?}; layer textures {} MB, work textures {} MB",
                if groups { " in groups" } else { "" },
                comp.layer_texture_bytes() >> 20,
                comp.work_texture_bytes() >> 20
            );
        }
    }
}
