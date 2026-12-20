//! Track mattes through the CPU reference: a layer shows only where the layer above it has
//! pixels (alpha) or is bright (luma), or the opposite; the matte layer itself is not drawn.

#![allow(clippy::unwrap_used)]

use nvp_core::{Command, Document, LayerKind, MatteMode, SetMatte};
use nvp_raster::composite_document;

/// A 20 x 10 document: a full red layer, and above it a matte whose left half is white and
/// right half black (`luma_doc`) or left half opaque and right half empty.
fn doc(luma: bool) -> (Document, nvp_core::LayerId) {
    let mut d = Document::new(20, 10, 72.0);
    let red = d.add_layer(None, "Red", LayerKind::Pixel).unwrap();
    d.pixels_mut(red)
        .unwrap()
        .fill_rect(0, 0, 20, 10, [255, 0, 0, 255]);
    let m = d.add_layer(None, "Matte", LayerKind::Pixel).unwrap();
    let p = d.pixels_mut(m).unwrap();
    p.fill_rect(0, 0, 10, 10, [255, 255, 255, 255]);
    if luma {
        p.fill_rect(10, 0, 10, 10, [0, 0, 0, 255]);
    }
    (d, red)
}

fn at(img: &[[f32; 4]], x: usize, y: usize) -> [f32; 4] {
    img[y * 20 + x]
}

#[test]
fn every_matte_mode_shows_the_layer_where_it_should_and_hides_the_matte() {
    for luma in [false, true] {
        for mode in MatteMode::ALL {
            if luma != matches!(mode, MatteMode::Luma | MatteMode::LumaInverted) {
                continue;
            }
            let (mut d, red) = doc(luma);
            SetMatte::new(red, Some(mode)).apply(&mut d).unwrap();
            let img = composite_document(&d);
            let (l, r) = (at(&img, 3, 5), at(&img, 16, 5));
            let inverted = matches!(mode, MatteMode::AlphaInverted | MatteMode::LumaInverted);
            let (shown, hidden) = if inverted { (r, l) } else { (l, r) };
            assert!(
                shown[3] > 0.99 && shown[0] > 0.99 && shown[1] < 0.01,
                "{mode:?}: red shows {shown:?}"
            );
            assert!(
                hidden[3] < 0.01,
                "{mode:?}: nothing where the matte hides: {hidden:?}"
            );
            // Undo puts the matte layer back as an ordinary layer.
            let mut d2 = d.clone();
            SetMatte::new(red, None).apply(&mut d2).unwrap();
            let plain = composite_document(&d2);
            assert!(at(&plain, 3, 5)[1] > 0.99, "white matte drawn again");
        }
    }
}

#[test]
fn a_matte_without_a_layer_above_draws_the_layer_as_it_is() {
    let mut d = Document::new(8, 8, 72.0);
    let red = d.add_layer(None, "Red", LayerKind::Pixel).unwrap();
    d.pixels_mut(red)
        .unwrap()
        .fill_rect(0, 0, 8, 8, [255, 0, 0, 255]);
    if let Some(l) = d.layer_mut(red) {
        l.matte = Some(MatteMode::Alpha);
    }
    let img = composite_document(&d);
    assert!(img[0][3] > 0.99 && img[0][0] > 0.99);
}
