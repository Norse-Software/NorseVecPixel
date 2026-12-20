//! The picture-merging commands, called by name.
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::tests::ui;
use crate::app::Ui;
use nvp_core::{LayerId, LayerKind};

fn texture(x: u32, y: u32) -> f32 {
    (((x * 37 + y * 91) % 29) as f32) / 29.0 * 0.6 + 0.2
}

fn pictures(ui: &mut Ui, n: usize, f: impl Fn(usize, u32, u32) -> [u8; 4]) -> Vec<u64> {
    let (w, h) = ui.doc.canvas_size();
    (0..n)
        .map(|k| {
            let id = ui
                .doc
                .add_layer(None, format!("Shot {k}"), LayerKind::Pixel)
                .unwrap();
            if let Some(img) = ui.doc.pixels_mut(id) {
                for y in 0..h.min(96) {
                    for x in 0..w.min(128) {
                        img.set_pixel(x, y, f(k, x, y));
                    }
                }
            }
            u64::from(id.0)
        })
        .collect()
}

fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
    ui.api_dispatch_wait(name, args)
        .map(|o| o.value)
        .map_err(|e| e.0)
}

#[test]
fn an_image_stack_is_made_by_name_in_one_agent_step_and_undo_removes_it() {
    let mut ui = ui();
    let ids = pictures(&mut ui, 7, |k, x, y| {
        let v = (texture(x, y) * 255.0) as u8;
        if k == 2 && x < 16 && y < 16 {
            [255, 0, 0, 255]
        } else {
            [v, v, v, 255]
        }
    });
    let layers = ui.doc.walk().len();
    let steps = ui.history.labels().count();
    let v = call(
        &mut ui,
        "merge_image_stack",
        json!({"layers": ids, "mode": "sigma_clip"}),
    )
    .unwrap();
    let id = LayerId(v["layer"].as_u64().unwrap() as u32);
    assert_eq!(ui.doc.walk().len(), layers + 1);
    assert_eq!(ui.history.labels().count(), steps + 1, "{v}");
    let px = ui.doc.pixels(id).unwrap().pixel(4, 4);
    assert!(i32::from(px[0]) - i32::from(px[1]) < 25, "{px:?}");
    ui.undo();
    assert!(ui.doc.layer(id).is_none());
    // The median and an unknown mode.
    assert!(
        call(
            &mut ui,
            "merge_image_stack",
            json!({"layers": ids, "mode": "median"})
        )
        .is_ok()
    );
    let e = call(
        &mut ui,
        "merge_image_stack",
        json!({"layers": ids, "mode": "bogus"}),
    )
    .unwrap_err();
    assert!(e.contains("mode"), "{e}");
}

#[test]
fn an_hdr_merge_by_name_with_given_exposures_makes_a_float_layer() {
    let mut ui = ui();
    let ids = pictures(&mut ui, 3, |k, x, y| {
        let radiance = 0.05 + 3.0 * (x as f32 / 127.0) * (0.8 + 0.2 * texture(x, y));
        let t = [0.25f32, 1.0, 4.0][k];
        let b = (nvp_color::linear_to_srgb((radiance * t).clamp(0.0, 1.0)) * 255.0).round() as u8;
        [b, b, b, 255]
    });
    let v = call(
        &mut ui,
        "merge_hdr",
        json!({"layers": ids, "exposure_ev": [-2, 0, 2]}),
    )
    .unwrap();
    assert_eq!(v["converted_to_32bit"], json!(true));
    assert_eq!(ui.doc.depth(), nvp_core::Depth::F32);
    let ev: Vec<f64> = v["exposures_ev"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_f64().unwrap())
        .collect();
    assert_eq!(ev, vec![-2.0, 0.0, 2.0]);
    // Wrong number of exposures is refused with a reason and changes nothing.
    let steps = ui.history.labels().count();
    let e = call(
        &mut ui,
        "merge_hdr",
        json!({"layers": ids, "exposure_ev": [0, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("exposure"), "{e}");
    assert_eq!(ui.history.labels().count(), steps);
}

#[test]
fn a_focus_stack_can_come_as_masked_layers() {
    let mut ui = ui();
    let ids = pictures(&mut ui, 2, |_, x, y| {
        let v = (texture(x * 3, y * 5) * 255.0) as u8;
        [v, v, v, 255]
    });
    let v = call(
        &mut ui,
        "merge_focus_stack",
        json!({"layers": ids, "align": false, "as_layers": true}),
    )
    .unwrap();
    let g = LayerId(v["group"].as_u64().unwrap() as u32);
    assert_eq!(ui.doc.layer(g).unwrap().children.len(), 2);
    let one = call(
        &mut ui,
        "merge_focus_stack",
        json!({"layers": ids, "align": false, "method": "weighted"}),
    )
    .unwrap();
    assert!(one["layer"].is_u64());
}

#[test]
fn auto_align_and_panorama_refuse_what_they_cannot_do_and_change_nothing() {
    let mut ui = ui();
    let ids = pictures(&mut ui, 2, |_, _, _| [100, 100, 100, 255]);
    let steps = ui.history.labels().count();
    let layers = ui.doc.walk().len();
    let e = call(&mut ui, "merge_panorama", json!({"layers": ids})).unwrap_err();
    assert!(!e.is_empty());
    let e = call(&mut ui, "layer_auto_align", json!({"layers": ids}));
    assert!(e.is_err() || ui.history.labels().count() == steps + 1);
    let e = call(&mut ui, "merge_image_stack", json!({"layers": [ids[0]]})).unwrap_err();
    assert!(e.contains("at least 2"), "{e}");
    let e = call(
        &mut ui,
        "merge_image_stack",
        json!({"layers": [ids[0], ids[0]]}),
    )
    .unwrap_err();
    assert!(e.contains("twice"), "{e}");
    assert_eq!(ui.doc.walk().len(), layers + usize::from(e.is_empty()));
}

#[test]
fn too_many_pictures_and_pictures_of_different_sizes_are_refused() {
    let mut ui = ui();
    let ids = pictures(&mut ui, 2, |_, _, _| [50, 60, 70, 255]);
    // A third layer of another size.
    let odd = ui.doc.add_layer(None, "Odd", LayerKind::Pixel).unwrap();
    if let Some(p) = ui.doc.pixels_mut(odd) {
        p.resize(40, 30);
    }
    let mut three = ids.clone();
    three.push(u64::from(odd.0));
    let e = call(&mut ui, "merge_image_stack", json!({"layers": three})).unwrap_err();
    assert!(e.contains("same size"), "{e}");
    // Thirty-three layers are over the limit of 32.
    let many = pictures(&mut ui, 33, |_, _, _| [10, 10, 10, 255]);
    let e = call(&mut ui, "merge_image_stack", json!({"layers": many})).unwrap_err();
    assert!(e.contains("at most 32"), "{e}");
    // Adjustment layers have no picture.
    let adj = ui
        .doc
        .add_layer(None, "Curves", LayerKind::Adjustment)
        .unwrap();
    let e = call(
        &mut ui,
        "merge_image_stack",
        json!({"layers": [ids[0], u64::from(adj.0)]}),
    )
    .unwrap_err();
    assert!(e.contains("adjustment"), "{e}");
}
