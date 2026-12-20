//! Timings of the picture merges on 12-megapixel pictures (ignored; run with
//! `cargo test --release -p nvp-raster --test merge_perf -- --ignored --nocapture`).
#![allow(clippy::unwrap_used)]

use std::time::Instant;

use nvp_raster::Watch;
use nvp_raster::merge::Img;
use nvp_raster::merge::focus::{FocusMethod, FocusOptions};
use nvp_raster::merge::hdr::HdrOptions;
use nvp_raster::merge::pano::{PanoBlend, PanoOptions, Projection};
use nvp_raster::merge::stats::{StackMode, StackOptions};
use nvp_raster::merge::{align, focus, hdr, pano, stats};

fn hash(x: i64, y: i64, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h & 0xFFFF) as f32 / 65535.0
}

fn noise(x: f32, y: f32, cell: f32, seed: u64) -> f32 {
    let (fx, fy) = (x / cell, y / cell);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let g = |dx: i64, dy: i64| hash(x0 as i64 + dx, y0 as i64 + dy, seed);
    let a = g(0, 0) * (1.0 - tx) + g(1, 0) * tx;
    let b = g(0, 1) * (1.0 - tx) + g(1, 1) * tx;
    a * (1.0 - ty) + b * ty
}

fn world(x: f32, y: f32) -> f32 {
    0.05 + 0.9
        * (0.5 * noise(x, y, 160.0, 1) + 0.3 * noise(x, y, 40.0, 2) + 0.2 * noise(x, y, 7.0, 3))
}

/// A window of the world at (ox, oy), `gain` brighter, optionally with a blur (focus).
fn window(w: usize, h: usize, ox: f32, oy: f32, gain: f32) -> Img {
    let mut px = vec![[0.0f32; 4]; w * h];
    let rows: Vec<&mut [[f32; 4]]> = px.chunks_mut(w).collect();
    std::thread::scope(|s| {
        let n = 8;
        let per = rows.len().div_ceil(n);
        let mut it = rows.into_iter().enumerate().peekable();
        let mut groups = Vec::new();
        while it.peek().is_some() {
            groups.push(it.by_ref().take(per).collect::<Vec<_>>());
        }
        for g in groups {
            s.spawn(move || {
                for (y, row) in g {
                    for (x, p) in row.iter_mut().enumerate() {
                        let v = (world(ox + x as f32, oy + y as f32) * gain).min(1.0);
                        *p = [v, v * 0.9, v * 0.8, 1.0];
                    }
                }
            });
        }
    });
    Img { w, h, px }
}

fn report(what: &str, t: Instant) {
    println!("{what}: {:.2} s", t.elapsed().as_secs_f64());
}

#[test]
#[ignore]
fn merges_of_five_12_megapixel_pictures() {
    let (w, h) = (4000, 3000);
    let t = Instant::now();
    let shots: Vec<Img> = (0..5)
        .map(|k| window(w, h, k as f32 * 3.0, -(k as f32) * 2.0, 1.0))
        .collect();
    report("making 5 pictures", t);
    let watch = Watch::new();

    let t = Instant::now();
    let r = align::estimate(&shots[2], &shots[3], &watch).unwrap();
    report("align one pair", t);
    println!(
        "   score {:.3}, shift {:.2} {:.2}",
        r.score, r.sim.tx, r.sim.ty
    );

    let t = Instant::now();
    stats::stack(&shots, &StackOptions::default(), &watch).unwrap();
    report("stack, sigma-clipped mean, no alignment", t);

    let t = Instant::now();
    stats::stack(
        &shots,
        &StackOptions {
            mode: StackMode::DEFAULT_SIGMA,
            align: true,
        },
        &watch,
    )
    .unwrap();
    report("stack with alignment", t);

    let brackets: Vec<Img> = [0.25f32, 0.5, 1.0, 2.0, 4.0]
        .iter()
        .map(|&g| window(w, h, 0.0, 0.0, g * 0.24))
        .collect();
    let t = Instant::now();
    hdr::merge(&brackets, &HdrOptions::default(), &watch).unwrap();
    report("HDR merge of 5 brackets (no alignment)", t);

    for method in [FocusMethod::Weighted, FocusMethod::Pyramid] {
        let t = Instant::now();
        focus::stack(
            &shots,
            &FocusOptions {
                align: false,
                method,
                ..Default::default()
            },
            &watch,
        )
        .unwrap();
        report(&format!("focus stack {method:?} (no alignment)"), t);
    }

    // A panorama: windows 2400 pixels apart.
    let pics: Vec<Img> = (0..5)
        .map(|k| window(w, h, k as f32 * 2600.0, (k % 2) as f32 * 30.0, 1.0))
        .collect();
    for (projection, blend) in [
        (Projection::Planar, PanoBlend::Feather),
        (Projection::Planar, PanoBlend::Multiband),
    ] {
        let t = Instant::now();
        let r = pano::stitch(
            &pics,
            &PanoOptions {
                projection,
                blend,
                max_side: 8000,
                ..Default::default()
            },
            &watch,
        );
        match r {
            Ok(r) => println!(
                "   panorama {projection:?}/{blend:?} -> {} x {} ({} links)",
                r.image.w,
                r.image.h,
                r.links.len()
            ),
            Err(e) => println!("   panorama refused: {e}"),
        }
        report("panorama of 5 x 12 MP", t);
    }
}
