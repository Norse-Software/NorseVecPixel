//! Timing of the CPU reference on a big document (used for export, print and PDF).
//! `cargo test -p nvp-raster --test perf -- --ignored --nocapture`
#![allow(clippy::unwrap_used)]

use nvp_core::{BlendMode, Document, LayerKind};
use std::time::Instant;

#[test]
#[ignore]
fn the_cpu_reference_composites_a_big_document_in_reasonable_time() {
    let side = 4000;
    let mut doc = Document::new(side, side, 72.0);
    for n in 0..20u32 {
        let id = doc
            .add_layer(None, format!("L{n}"), LayerKind::Pixel)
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
    let t = Instant::now();
    let out = nvp_raster::composite_document(&doc);
    let took = t.elapsed();
    println!("{side}x{side}, 20 layers: {took:?} ({} px)", out.len());
    assert!(took.as_secs() < 30, "took {took:?}");
}

/// Layers that are rotated (sampled bilinearly) and live filters: the slow paths.
#[test]
#[ignore]
fn rotated_layers_and_filters_use_all_cores() {
    use nvp_core::{Filter, Transform};
    let side = 3000;
    let mut doc = Document::new(side, side, 72.0);
    for n in 0..6u32 {
        let id = doc
            .add_layer(None, format!("L{n}"), LayerKind::Pixel)
            .unwrap();
        let img = doc.pixels_mut(id).unwrap();
        for y in (0..side).step_by(64) {
            for x in (0..side).step_by(64) {
                img.fill_rect(
                    x,
                    y,
                    60,
                    60,
                    [(x / 13) as u8, (y / 11) as u8, (n * 40) as u8, 220],
                );
            }
        }
        doc.layer_mut(id).unwrap().transform =
            Transform::rotate_about(3.0 + n as f32, (side as f32 / 2.0, side as f32 / 2.0));
    }
    let t = Instant::now();
    let _ = nvp_raster::composite_document(&doc);
    println!("{side}x{side}, 6 rotated layers: {:?}", t.elapsed());

    let px = vec![[0.3f32, 0.5, 0.7, 1.0]; (side * side) as usize];
    for (name, f) in [
        ("gaussian blur 20", Filter::GaussianBlur { radius: 20.0 }),
        ("median 2", Filter::Median { radius: 2 }),
        ("lens blur 6", Filter::LensBlur { radius: 6.0 }),
    ] {
        let t = Instant::now();
        let _ = nvp_raster::apply_filter(&f, &px, side as usize, side as usize);
        println!("{name}: {:?}", t.elapsed());
    }
}

/// A 5K wallpaper made of many small shapes (like an imported SVG drawing): a background, then
/// 1500 soft-edged shapes, two thirds of them inside groups, a third with drawn (vector) edges.
/// Times the compositor against the full-canvas one it replaced and checks they agree bit for
/// bit. `cargo test --release -p nvp-raster --test perf -- --ignored --nocapture five_k`
#[test]
#[ignore]
fn five_k_with_fifteen_hundred_small_shapes() {
    let (w, h) = (5120u32, 2880u32);
    let mut doc = Document::new(w, h, 72.0);
    let bg = doc.add_layer(None, "sky", LayerKind::Pixel).unwrap();
    {
        let img = doc.pixels_mut(bg).unwrap();
        for y in 0..h {
            img.fill_rect(
                0,
                y,
                w,
                1,
                [10, (20 + y / 40) as u8, (60 + y / 30) as u8, 255],
            );
        }
    }
    let groups: Vec<_> = (0..6)
        .map(|g| {
            doc.add_layer(None, format!("Group {g}"), LayerKind::Group)
                .unwrap()
        })
        .collect();
    let mut seed = 12345u64;
    let mut rnd = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % n
    };
    for n in 0..1500u32 {
        let parent = (n % 3 != 0).then(|| groups[(n % 6) as usize]);
        let id = doc
            .add_layer(parent, format!("Shape {n}"), LayerKind::Pixel)
            .unwrap();
        let (cx, cy) = (rnd(w) as f32, rnd(h) as f32);
        let r = 4.0 + rnd(56) as f32;
        let col = [rnd(256) as u8, rnd(256) as u8, rnd(256) as u8];
        let img = doc.pixels_mut(id).unwrap();
        let (x0, x1) = (
            (cx - r - 1.0).max(0.0) as u32,
            ((cx + r + 2.0) as u32).min(w),
        );
        let (y0, y1) = (
            (cy - r - 1.0).max(0.0) as u32,
            ((cy + r + 2.0) as u32).min(h),
        );
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    img.set_pixel(x, y, [col[0], col[1], col[2], (a * 255.0) as u8]);
                }
            }
        }
        if n % 3 == 1 {
            doc.replace_vector(id, Some(nvp_core::VectorData::default()))
                .unwrap();
        }
        if n % 11 == 0 {
            doc.layer_mut(id).unwrap().opacity = 0.7;
        }
    }
    let threads = std::env::var("NVP_THREADS").unwrap_or_else(|_| "all".into());
    let t = Instant::now();
    let new = nvp_raster::composite_document(&doc);
    let took_new = t.elapsed();
    println!("{w}x{h}, 1500 small shapes, bounding boxes: {took_new:?} (threads: {threads})");
    let t = Instant::now();
    let old = nvp_raster::composite_reference::composite_document(&doc);
    let took_old = t.elapsed();
    println!("{w}x{h}, 1500 small shapes, whole canvas per layer: {took_old:?}");
    let same = new
        .iter()
        .zip(&old)
        .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits));
    assert!(same, "the two compositors disagree");
}

/// Remedy R12 of the performance study: how much a fixed piece of foreground work (one thread,
/// standing in for the interface thread) is slowed by background workers on every core, at
/// normal priority and lowered by `lower_thread_priority`.
#[test]
#[ignore]
fn background_workers_at_lower_priority_give_way_to_the_foreground() {
    use nvp_core::Filter;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    // 250 x 250 stays below the size where filters use threads, so every job is one thread.
    let side = 250usize;
    let px = vec![[0.3f32, 0.5, 0.7, 1.0]; side * side];
    let blur = Filter::GaussianBlur { radius: 8.0 };
    let job = |px: &[[f32; 4]]| {
        for _ in 0..30 {
            std::hint::black_box(nvp_raster::apply_filter(&blur, px, side, side));
        }
    };
    let timed = |px: &[[f32; 4]]| {
        let mut best = std::time::Duration::MAX;
        let mut sum = std::time::Duration::ZERO;
        for _ in 0..7 {
            let t = Instant::now();
            job(px);
            let e = t.elapsed();
            best = best.min(e);
            sum += e;
        }
        (best, sum / 7)
    };
    let (idle, idle_mean) = timed(&px);
    println!("foreground job alone: best {idle:?}, mean {idle_mean:?}");
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    // Every core at normal priority (before R12), every core lowered, and the automatic count
    // lowered (after R12).
    let auto = nvp_raster::default_threads();
    for (count, lowered) in [(cores, false), (cores, true), (auto, true)] {
        let stop = Arc::new(AtomicBool::new(false));
        let workers: Vec<_> = (0..count)
            .map(|_| {
                let (stop, px) = (stop.clone(), px.clone());
                std::thread::spawn(move || {
                    if lowered {
                        nvp_raster::lower_thread_priority();
                    }
                    while !stop.load(Ordering::Relaxed) {
                        std::hint::black_box(nvp_raster::apply_filter(&blur, &px, side, side));
                    }
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (best, mean) = timed(&px);
        stop.store(true, Ordering::Relaxed);
        for w in workers {
            let _ = w.join();
        }
        println!(
            "with {count} background workers at {} priority: best {best:?}, mean {mean:?} ({:.2}x of alone)",
            if lowered { "lowered" } else { "normal" },
            mean.as_secs_f64() / idle_mean.as_secs_f64()
        );
    }
}
