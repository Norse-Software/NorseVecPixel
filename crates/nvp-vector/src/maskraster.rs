//! Draws an animated mask recipe (`nvp_core::MaskShape`) into a layer mask: the paths filled
//! even-odd with exact-area edges, grown or shrunk, feathered, inverted and faded by opacity.

use nvp_core::{FillRule, LayerMask, MaskShape, Paint, TiledMask, VectorData};

/// The mask `shape` makes for a layer of `width` x `height` pixels.
pub fn mask_of_shape(shape: &MaskShape, width: u32, height: u32) -> LayerMask {
    let (width, height) = (width.max(1), height.max(1));
    let mut sel = TiledMask::new(width, height);
    let data = VectorData {
        paths: shape.paths.clone(),
        fill: Some(Paint::Solid([255, 255, 255, 255])),
        fill_rule: FillRule::EvenOdd,
        ..Default::default()
    };
    let m = (shape.expansion.abs() + shape.feather * 2.0).ceil() as i32 + 2;
    let clip = (-m, -m, width as i32 + m, height as i32 + m);
    if let Ok(r) = crate::render(&data, Some(clip)) {
        for y in 0..r.height {
            let cy = r.origin.1 + y as i32;
            if cy < 0 || cy >= height as i32 {
                continue;
            }
            for x in 0..r.width {
                let cx = r.origin.0 + x as i32;
                if cx < 0 || cx >= width as i32 {
                    continue;
                }
                let a = r.rgba[((y * r.width + x) * 4 + 3) as usize];
                if a > 0 {
                    sel.set(cx as u32, cy as u32, a);
                }
            }
        }
    }
    let grow = shape.expansion.round() as i32;
    if grow != 0 {
        sel = nvp_raster::grow_shrink(&sel, grow);
    }
    let soft = shape.feather.round() as u32;
    if soft > 0 {
        sel = nvp_raster::feather(&sel, soft);
    }
    let o = shape.opacity.clamp(0.0, 1.0);
    if !shape.invert && o >= 1.0 {
        return LayerMask::from_selection(&sel);
    }
    // Invert and fade: work on every pixel (the result is no longer empty outside the paths).
    let mut out = TiledMask::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let mut v = f32::from(sel.get(x, y)) / 255.0;
            if shape.invert {
                v = 1.0 - v;
            }
            v = 1.0 - o * (1.0 - v);
            let b = (v * 255.0).round() as u8;
            if b > 0 {
                out.set(x, y, b);
            }
        }
    }
    LayerMask::from_selection(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Node, SubPath};

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> SubPath {
        let n = |x, y| Node {
            x,
            y,
            h_in: None,
            h_out: None,
            hide_edge: false,
        };
        SubPath {
            closed: true,
            nodes: vec![n(x0, y0), n(x1, y0), n(x1, y1), n(x0, y1)],
        }
    }

    #[test]
    fn a_square_mask_shows_its_inside_and_grows_feathers_inverts_and_fades() {
        let mut s = MaskShape {
            paths: vec![square(10.0, 10.0, 30.0, 30.0)],
            ..Default::default()
        };
        let m = mask_of_shape(&s, 40, 40);
        assert_eq!(m.value(20, 20), 255);
        assert_eq!(m.value(5, 5), 0);
        s.expansion = 4.0;
        let g = mask_of_shape(&s, 40, 40);
        assert!(g.value(8, 20) > 200, "grown edge {}", g.value(8, 20));
        s.expansion = 0.0;
        s.feather = 4.0;
        let f = mask_of_shape(&s, 40, 40);
        let edge = f.value(10, 20);
        assert!(edge > 40 && edge < 220, "soft edge {edge}");
        s.feather = 0.0;
        s.invert = true;
        let i = mask_of_shape(&s, 40, 40);
        assert_eq!(i.value(20, 20), 0);
        assert_eq!(i.value(2, 2), 255);
        s.invert = false;
        s.opacity = 0.5;
        let h = mask_of_shape(&s, 40, 40);
        assert_eq!(h.value(20, 20), 255);
        assert!((h.value(2, 2) as i32 - 128).abs() <= 1);
    }

    #[test]
    fn hostile_recipes_make_a_mask_without_trouble() {
        let s = MaskShape {
            paths: vec![square(f32::NAN, -1e30, 1e30, f32::INFINITY)],
            expansion: 1e9,
            feather: f32::NAN,
            opacity: -3.0,
            invert: true,
        }
        .cleaned();
        let m = mask_of_shape(&s, 16, 16);
        assert_eq!(m.width(), 16);
        let e = mask_of_shape(&MaskShape::default(), 0, 0);
        assert_eq!(e.width(), 1);
    }
}
