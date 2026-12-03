//! Live groups on the CPU: the children of a group combined by a statistic (see
//! `nvp_core::livegroup` for the rules). The GPU twin is `nvp-gpu/src/shaders/stack.wgsl`.

use crate::par::par_chunks;
use nvp_core::{GroupMode, MAX_STACK};

/// Combines full-canvas pictures (linear, straight alpha, bottom first, all `w` x `h`) pixel by
/// pixel with `mode`. Pictures beyond `MAX_STACK` and pictures of the wrong size are ignored.
pub fn stack_combine(mode: GroupMode, pictures: &[Vec<[f32; 4]>], w: u32, h: u32) -> Vec<[f32; 4]> {
    let len = (w as usize) * (h as usize);
    let pictures: Vec<&Vec<[f32; 4]>> = pictures
        .iter()
        .filter(|p| p.len() == len)
        .take(MAX_STACK)
        .collect();
    let mut out = vec![[0.0f32; 4]; len];
    par_chunks(&mut out, (w as usize).max(1), |first, chunk| {
        let mut samples = [[0.0f32; 4]; MAX_STACK];
        for (j, px) in chunk.iter_mut().enumerate() {
            let i = first + j;
            for (slot, p) in samples.iter_mut().zip(&pictures) {
                *slot = p[i];
            }
            *px = mode.combine(&samples[..pictures.len()]);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Document, LayerKind};

    #[test]
    fn a_median_group_removes_what_only_one_frame_has() {
        // Three frames of a grey wall; a red "passer-by" in the top one.
        let mut doc = Document::new(3, 1, 72.0);
        let g = doc.add_layer(None, "stack", LayerKind::Group).unwrap();
        for k in 0..3 {
            let l = doc
                .add_layer(Some(g), format!("f{k}"), LayerKind::Pixel)
                .unwrap();
            let img = doc.pixels_mut(l).unwrap();
            for x in 0..3 {
                img.set_pixel(x, 0, [128, 128, 128, 255]);
            }
            if k == 2 {
                img.set_pixel(1, 0, [255, 0, 0, 255]);
            }
        }
        doc.layer_mut(g).unwrap().group_mode = GroupMode::Median;
        let out = crate::composite_document(&doc);
        let grey = nvp_color::rgba8_to_linear([128, 128, 128, 255]);
        for px in &out {
            for c in 0..4 {
                assert!((px[c] - grey[c]).abs() < 1e-6);
            }
        }
        // As a normal group the red frame would show.
        doc.layer_mut(g).unwrap().group_mode = GroupMode::Normal;
        let normal = crate::composite_document(&doc);
        assert!(normal[1][0] > 0.9 && normal[1][1] < 0.01);
    }

    #[test]
    fn group_opacity_mask_hidden_children_and_after_effects_still_apply() {
        let mut doc = Document::new(2, 1, 72.0);
        let g = doc.add_layer(None, "stack", LayerKind::Group).unwrap();
        let a = doc.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(Some(g), "b", LayerKind::Pixel).unwrap();
        let hidden = doc.add_layer(Some(g), "h", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel(0, 0, [255, 255, 255, 255]);
        doc.pixels_mut(b).unwrap().set_pixel(0, 0, [0, 0, 0, 255]);
        doc.pixels_mut(b)
            .unwrap()
            .set_pixel(1, 0, [255, 255, 255, 255]);
        doc.pixels_mut(hidden)
            .unwrap()
            .set_pixel(1, 0, [0, 0, 0, 255]);
        doc.layer_mut(hidden).unwrap().visible = false;
        {
            let l = doc.layer_mut(g).unwrap();
            l.group_mode = GroupMode::Mean;
            l.opacity = 0.5;
        }
        let out = crate::composite_document(&doc);
        // Mean of white and black = 0.5 linear; pixel 1 only has b (the hidden one is left out).
        assert!((out[0][0] - 0.5).abs() < 1e-6 && (out[0][3] - 0.5).abs() < 1e-6);
        assert!((out[1][0] - 1.0).abs() < 1e-6 && (out[1][3] - 0.5).abs() < 1e-6);
        // An adjustment inside the group acts on the combined picture.
        doc.add_adjustment_layer(Some(g), "inv", nvp_core::Adjustment::Invert)
            .unwrap();
        let inverted = crate::composite_document(&doc);
        assert!(inverted[1][0] < 1e-6, "{:?}", inverted[1]);
    }
}
