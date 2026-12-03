//! Thin dark lines keep their weight wherever they sit on the pixel grid (`nvp_core::edges`): a shape layer's anti-aliased edges are
//! mixed on encoded values, like web browsers do. Before, with linear-light mixing,
//! the ink of a 1 px black line on white was 1.000 / 0.585 / 0.532 at x = 10.0 / 10.25 / 10.5.

#![allow(clippy::unwrap_used)]

use nvp_core::{Document, FillRule, LayerKind, Paint, VectorData};

fn srgb(v: f32) -> f32 {
    nvp_core::pixels::srgb_encode(v)
}

/// The ink (sum over a row of 1 - displayed value) of a black filled rectangle `width` px wide
/// starting at `x0`, on a white page, through the CPU reference compositor. `drawn` = the layer
/// is a real shape layer; otherwise the same pixels as a plain pixel layer.
fn ink(x0: f32, width: f32, colour: [u8; 4], drawn: bool) -> f32 {
    let mut doc = Document::new(24, 4, 72.0);
    let bg = doc.add_layer(None, "white", LayerKind::Pixel).unwrap();
    doc.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 24, 4, [255, 255, 255, 255]);
    let data = VectorData {
        paths: vec![nvp_vector::rectangle(x0, -1.0, x0 + width, 5.0)],
        fill: Some(Paint::Solid(colour)),
        fill_rule: FillRule::NonZero,
        ..VectorData::default()
    };
    let r = nvp_vector::render(&data, Some((0, 0, 24, 4))).unwrap();
    let id = doc.add_layer(None, "line", LayerKind::Pixel).unwrap();
    let (ox, oy) = (r.origin.0.max(0) as u32, r.origin.1.max(0) as u32);
    doc.pixels_mut(id)
        .unwrap()
        .blit_rgba8(ox, oy, r.width, r.height, &r.rgba);
    if drawn {
        doc.replace_vector(id, Some(data)).unwrap();
    }
    let out = nvp_raster::composite_document(&doc);
    (4..20).map(|x| 1.0 - srgb(out[24 + x][0])).sum()
}

#[test]
fn a_thin_dark_line_keeps_its_ink_at_every_subpixel_position() {
    for width in [1.0f32, 0.5, 2.0] {
        let at: Vec<f32> = [10.0f32, 10.25, 10.5, 10.75]
            .iter()
            .map(|&x| ink(x, width, [0, 0, 0, 255], true))
            .collect();
        let linear: Vec<f32> = [10.0f32, 10.25, 10.5, 10.75]
            .iter()
            .map(|&x| ink(x, width, [0, 0, 0, 255], false))
            .collect();
        eprintln!("width {width}: shape layer {at:.3?}, plain pixel layer {linear:.3?}");
        for v in &at {
            assert!(
                (v / width - 1.0).abs() <= 0.03,
                "width {width}: ink {at:?} not within 3 % of {width}"
            );
        }
    }
    // A plain pixel layer still mixes in linear light (photos, painted strokes are unchanged).
    let half = ink(10.5, 1.0, [0, 0, 0, 255], false);
    assert!((half - 0.532).abs() < 0.02, "{half}");
}

#[test]
fn a_solid_shape_with_opacity_looks_as_before_inside() {
    // Inside the shape (full coverage) layer opacity still mixes in linear light.
    let mut doc = Document::new(8, 8, 72.0);
    let bg = doc.add_layer(None, "white", LayerKind::Pixel).unwrap();
    doc.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 8, 8, [255, 255, 255, 255]);
    let data = VectorData {
        paths: vec![nvp_vector::rectangle(0.0, 0.0, 8.0, 8.0)],
        fill: Some(Paint::Solid([0, 0, 0, 255])),
        ..VectorData::default()
    };
    let r = nvp_vector::render(&data, Some((0, 0, 8, 8))).unwrap();
    let id = doc.add_layer(None, "box", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .blit_rgba8(0, 0, r.width, r.height, &r.rgba);
    doc.replace_vector(id, Some(data)).unwrap();
    doc.layer_mut(id).unwrap().opacity = 0.5;
    let out = nvp_raster::composite_document(&doc);
    assert!((out[3 * 8 + 3][0] - 0.5).abs() < 1e-5, "{:?}", out[27]);
}
