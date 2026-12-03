//! Timing and memory of a big document. Slow, so ignored:
//! `cargo test -p nvp-io --test perf -- --ignored --nocapture`

#![allow(clippy::unwrap_used)]

use nvp_core::{Document, LayerKind};
use std::time::Instant;

/// Peak resident memory of this process in MB (Linux).
fn peak_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .map_or(0, |kb| kb / 1024)
}

fn big(side: u32, layers: u32) -> Document {
    let mut doc = Document::new(side, side, 72.0);
    for n in 0..layers {
        let id = doc
            .add_layer(None, format!("L{n}"), LayerKind::Pixel)
            .unwrap();
        let img = doc.pixels_mut(id).unwrap();
        // Blocks of changing colour with some texture, over half of the canvas.
        let mut y = 0;
        while y + 64 <= side / 2 + n * 8 {
            let mut x = 0;
            while x + 64 <= side {
                let c = [(x / 7 + n * 11) as u8, (y / 5) as u8, (x ^ y) as u8, 255];
                img.fill_rect(x, y, 64, 64, c);
                x += 64;
            }
            y += 64;
        }
    }
    doc
}

#[test]
#[ignore]
fn a_big_document_saves_and_opens_in_reasonable_time_and_memory() {
    let t = Instant::now();
    let doc = big(6000, 20);
    println!("built in {:?}, peak {} MB", t.elapsed(), peak_mb());
    let path = std::env::temp_dir().join(format!("nvp-perf-{}.nvp", std::process::id()));

    let t = Instant::now();
    nvp_io::nvp::save(&path, &doc).unwrap();
    let save = t.elapsed();
    let size = std::fs::metadata(&path).unwrap().len();
    println!(
        "save {save:?}, file {} MB, peak {} MB",
        size / (1 << 20),
        peak_mb()
    );

    let t = Instant::now();
    let back = nvp_io::nvp::load(&path).unwrap();
    let load = t.elapsed();
    println!("open {load:?}, peak {} MB", peak_mb());
    let _ = std::fs::remove_file(&path);
    assert_eq!(back.canvas_size(), (6000, 6000));
    assert!(save.as_secs() < 20, "saving took {save:?}");
    assert!(load.as_secs() < 20, "opening took {load:?}");
    assert!(peak_mb() < 6000, "peak memory {} MB", peak_mb());
}
