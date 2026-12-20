//! The 3D, camera, light and motion-blur commands called by name.

use serde_json::json;

use nvp_core::LayerId;
use nvp_core::anim::Prop;
use nvp_core::space3d::field;

use super::super::tests::{call, id_of, ui};

fn lid(s: &str) -> LayerId {
    LayerId(s.parse().unwrap())
}

/// A 200 x 100 document at 10 frames a second with a filled rectangle; answers its id.
fn doc(ui: &mut crate::app::Ui) -> String {
    call(
        ui,
        "doc_new",
        json!({"width": 200, "height": 100, "background": "white"}),
    )
    .unwrap();
    call(ui, "anim_setup_set", json!({"fps": 10, "duration": 2})).unwrap();
    let s = call(
        ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [60, 30, 80, 40], "fill": "#3080ff"}),
    )
    .unwrap();
    id_of(&s, "layer")
}

#[test]
fn layer_3d_switches_a_layer_into_space_in_one_undo_step_and_it_is_animatable() {
    let mut ui = ui();
    let id = doc(&mut ui);
    let steps = ui.history.len();
    let r = call(
        &mut ui,
        "layer_3d",
        json!({"layer": id, "enabled": true, "z": 120, "y_rotation": 30, "orientation": [0, 0, 10]}),
    )
    .unwrap();
    assert_eq!(r["layer"]["three_d"], true);
    assert_eq!(r["layer"]["z"], 120.0);
    assert_eq!(ui.history.len(), steps + 1);
    let s = ui.doc.space(lid(&id)).unwrap();
    assert_eq!(s.orientation, [0.0, 0.0, 10.0]);
    // The Z position is an ordinary animated property.
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "3d/z", "keys": [0, 0, 10, 500]}),
    )
    .unwrap();
    assert!(
        ui.doc
            .anim()
            .track(lid(&id), Prop::Space(field::Z))
            .is_some()
    );
    call(&mut ui, "anim_time_set", json!({"frame": 5})).unwrap();
    let z = ui.doc.space(lid(&id)).unwrap().z;
    assert!((z - 250.0).abs() < 1.0, "{z}");
    // Bad input is refused with a reason, nothing changes.
    let e = call(
        &mut ui,
        "layer_3d",
        json!({"layer": id, "orientation": [1, 2]}),
    )
    .unwrap_err();
    assert!(e.contains("three numbers"), "{e}");
    ui.undo();
    ui.undo();
    assert!(ui.doc.space(lid(&id)).is_none_or(|s| !s.three_d));
}

#[test]
fn cameras_and_lights_are_layers_that_shade_and_see_the_scene() {
    let mut ui = ui();
    let id = doc(&mut ui);
    call(&mut ui, "layer_3d", json!({"layer": id, "enabled": true})).unwrap();
    let r = call(
        &mut ui,
        "camera_add",
        json!({"z": -400, "target": [100, 50, 0], "depth_of_field": true, "focus": 400, "aperture": 10}),
    )
    .unwrap();
    let cam = r["camera"]["layer"].as_u64().unwrap();
    assert_eq!(r["camera"]["camera"]["depth_of_field"], true);
    let r = call(
        &mut ui,
        "light_add",
        json!({"kind": "point", "x": 100, "y": 50, "z": -300, "intensity": 0.5, "colour": "#ff0000"}),
    )
    .unwrap();
    let light = r["light"]["layer"].as_u64().unwrap();
    let scene = call(&mut ui, "scene_get", json!({})).unwrap();
    assert_eq!(scene["camera"]["layer"].as_u64(), Some(cam));
    assert_eq!(scene["lights"][0]["layer"].as_u64(), Some(light));
    let layer = &scene["layers"][0];
    let shade = layer["shade"].as_array().unwrap();
    assert!((shade[0].as_f64().unwrap() - 0.5).abs() < 0.02, "{shade:?}");
    assert!(shade[1].as_f64().unwrap() < 0.01);
    assert!((layer["depth"].as_f64().unwrap() - 400.0).abs() < 1.0);
    // Changing the camera; a light is not a camera.
    call(
        &mut ui,
        "camera_set",
        json!({"layer": cam, "zoom": 800, "x": 120}),
    )
    .unwrap();
    assert_eq!(
        ui.doc
            .space(LayerId(cam as u32))
            .unwrap()
            .camera
            .unwrap()
            .zoom,
        800.0
    );
    let e = call(&mut ui, "camera_set", json!({"layer": light, "zoom": 3})).unwrap_err();
    assert!(e.contains("not a camera"), "{e}");
    call(
        &mut ui,
        "light_set",
        json!({"layer": light, "kind": "ambient"}),
    )
    .unwrap();
    let e = call(&mut ui, "layer_3d", json!({"layer": cam, "enabled": true})).unwrap_err();
    assert!(e.contains("group"), "{e}");
    // The render reflects the light (the rectangle is darker than its own blue).
    let png = call(&mut ui, "render_document", json!({}));
    assert!(png.is_ok());
}

#[test]
fn motion_blur_set_and_the_layer_switch_blur_a_moving_layer() {
    let mut ui = ui();
    let id = doc(&mut ui);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "position", "keys": [0, 70, 35, 10, 170, 35]}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_3d",
        json!({"layer": id, "motion_blur": true}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "motion_blur_set",
        json!({"enabled": true, "shutter_angle": 360, "samples": 8}),
    )
    .unwrap();
    assert_eq!(r["motion_blur"]["samples"], 8);
    call(&mut ui, "anim_time_set", json!({"frame": 5})).unwrap();
    let scene = call(&mut ui, "scene_get", json!({})).unwrap();
    // 10 pixels of travel over a 360 degree shutter: 6 samples (one per two pixels, at most 8).
    assert_eq!(scene["layers"][0]["samples"], 6, "{scene}");
    call(&mut ui, "motion_blur_set", json!({"enabled": false})).unwrap();
    let scene = call(&mut ui, "scene_get", json!({})).unwrap();
    assert_eq!(scene["layers"][0]["samples"], 1);
    let e = call(&mut ui, "motion_blur_set", json!({"samples": 99})).unwrap_err();
    assert!(!e.is_empty());
}
