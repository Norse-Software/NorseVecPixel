//! Timing of brush engine v2 strokes: a 1000 px stroke with the heaviest settings must stay
//! interactive. `cargo test --release -p nvp-raster --test brush_perf -- --ignored --nocapture`
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Instant;

use nvp_core::{Depth, LayerId, StrokeRecorder, TiledImage};
use nvp_raster::{
    Brush, BrushStyle, BrushTexture, DualBrush, Mixer, StabMode, Stabiliser, StrokePath, SymMode,
    Symmetry, TexturePattern,
};

fn paper() -> Arc<TexturePattern> {
    let data = (0..128 * 128u32)
        .map(|i| (nvp_core::filter::noise_unit(i % 128, i / 128, 3, 7) * 255.0) as u8)
        .collect();
    Arc::new(TexturePattern::new("noise", 128, 128, data).unwrap())
}

fn time(name: &str, depth: Depth, style: &BrushStyle, copies: usize) -> f64 {
    let mut img = TiledImage::new(1400, 600);
    img.fill_rect(0, 0, 1400, 600, [200, 180, 160, 255]);
    img.set_depth(depth);
    let mut rec = StrokeRecorder::new(LayerId(0));
    let brush = Brush {
        radius: 50.0,
        hardness: 0.3,
        flow: 0.6,
        color: [30, 60, 160],
        ..Brush::default()
    };
    let sym = Symmetry {
        mode: if copies > 0 {
            SymMode::Radial
        } else {
            SymMode::Off
        },
        axes: (copies as u32 + 1).max(2),
        centre: (700.0, 300.0),
        ..Symmetry::default()
    };
    let mut path = StrokePath::with_style(style.clone());
    path.set_copies(sym.copies());
    // 1000 px, sampled every 4 px like a fast pen.
    let start = Instant::now();
    for i in 0..=250 {
        let x = 200.0 + i as f32 * 4.0;
        let y = 300.0 + (i as f32 * 0.05).sin() * 120.0;
        path.add_point(&mut img, &mut rec, &brush, None, x, y);
    }
    path.end(&mut img, &mut rec, &brush, None);
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "{name:<44} {depth:?}: {ms:8.1} ms for the stroke ({:.2} ms per input point)",
        ms / 251.0
    );
    ms
}

#[test]
#[ignore]
fn heavy_brush_strokes_stay_interactive() {
    let texture = BrushTexture {
        each_dab: false,
        depth: 0.7,
        ..BrushTexture::new(paper())
    };
    let plain = BrushStyle {
        spacing: 0.1,
        ..BrushStyle::default()
    };
    let heavy = BrushStyle {
        stabiliser: Stabiliser {
            mode: StabMode::Smooth,
            strength: 0.5,
        },
        wet_edges: 0.8,
        texture: Some(texture.clone()),
        dual: Some(DualBrush {
            size: 0.3,
            spacing: 0.3,
            ..DualBrush::default()
        }),
        ..plain.clone()
    };
    let mixer = BrushStyle {
        mixer: Some(Mixer::default()),
        texture: Some(BrushTexture {
            each_dab: true,
            ..texture
        }),
        dual: heavy.dual.clone(),
        ..plain.clone()
    };
    for depth in [Depth::U8, Depth::U16, Depth::F32] {
        time("plain round", depth, &plain, 0);
        time("wet + stroke texture + dual + stabiliser", depth, &heavy, 0);
        time("the same with 8-way radial symmetry", depth, &heavy, 7);
        time("mixer + dab texture + dual", depth, &mixer, 0);
    }
}
