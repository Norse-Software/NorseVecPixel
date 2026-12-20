//! Motion blur of a layer moved by an expression, through the CPU reference: the blurred frame
//! is the average of the frames at the sub-frame times the blur picked, so a wiggling layer is
//! smeared along the path its expression makes (and not drawn sharp, as its keys alone would
//! give).

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use nvp_core::anim::{AnimData, Prop, Time, XfParts, pose};
use nvp_core::space3d::pick_samples;
use nvp_core::{Document, LayerId, LayerKind, LayerSpace, MotionBlur};
use nvp_raster::composite_document;

const W: u32 = 200;
const H: u32 = 20;

fn scene(blur: bool) -> (Document, LayerId) {
    let mut doc = Document::new(W, H, 72.0);
    let id = doc.add_layer(None, "bar", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(0, 0, 4, H, [255, 255, 255, 255]);
    let mut data = AnimData::default();
    data.setup.motion_blur = MotionBlur {
        on: blur,
        angle: 360.0,
        phase: -180.0,
        samples: 16,
    };
    data.set_xf_base(
        id,
        XfParts {
            position: [98.0, 0.0],
            ..Default::default()
        },
    );
    // Only the expression moves it: 80 pixels of wiggle at 25 cycles a second, along x.
    assert!(data.set_expression(
        &doc,
        id,
        Prop::Position,
        Some("[wiggle(25, 80)[0], value[1]]"),
        Time::from_seconds(0.0),
    ));
    doc.set_anim(Arc::new(data));
    doc.set_space(
        id,
        Some(LayerSpace {
            motion_blur: true,
            ..Default::default()
        }),
    );
    (doc, id)
}

/// The alpha of one row of the frame.
fn row(img: &[[f32; 4]]) -> Vec<f32> {
    (0..W as usize)
        .map(|x| img[10 * W as usize + x][3])
        .collect()
}

#[test]
fn a_wiggling_layer_is_smeared_along_the_path_its_expression_makes() {
    let t = Time::from_seconds(1.0);
    let (mut doc, id) = scene(true);
    pose(&mut doc, t);
    let blurred = row(&composite_document(&doc));
    // The frames at the sub-frame times the blur uses, each drawn sharp.
    let n = doc
        .for_render()
        .shown_space(id)
        .expect("blurred")
        .maps
        .len();
    assert!(n >= 4, "samples: {n}");
    let frame = doc.anim().setup.fps.frame_len() as f64;
    let offs: Vec<f64> = doc.anim().setup.motion_blur.offsets().collect();
    let (sharp_doc, _) = scene(false);
    let mut want = vec![0.0f32; W as usize];
    let mut lefts = Vec::new();
    for k in pick_samples(offs.len(), n) {
        let tk = Time(t.0 + (offs[k] * frame).round() as i64);
        let mut one = sharp_doc.clone();
        pose(&mut one, tk);
        let r = row(&composite_document(&one));
        lefts.push(r.iter().position(|&a| a > 0.5).unwrap_or(0));
        for (w, a) in want.iter_mut().zip(&r) {
            *w += a / n as f32;
        }
    }
    let worst = blurred
        .iter()
        .zip(&want)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        worst < 0.02,
        "blurred frame vs the average of its sub-frames: {worst}"
    );
    // The sub-frames really spread out, and so does the blurred bar (wider than the bar).
    let spread = lefts.iter().max().unwrap() - lefts.iter().min().unwrap();
    assert!(spread >= 4, "sub-frame places: {lefts:?}");
    let covered = blurred.iter().filter(|&&a| a > 0.01).count();
    assert!(covered > 8, "blurred width {covered}");
    // Without motion blur the bar is the sharp 4 pixels at the frame's own place.
    let mut still = sharp_doc.clone();
    pose(&mut still, t);
    let sharp = row(&composite_document(&still));
    assert!(sharp.iter().filter(|&&a| a > 0.01).count() <= 5);
}
