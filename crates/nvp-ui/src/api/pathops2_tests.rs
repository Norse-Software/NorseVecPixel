//! Knife, Scissors, Blend and Repeat, called by name.

use serde_json::json;

use super::tests::{call, id_of, two_overlapping_boxes, ui};

#[test]
fn shape_knife_cuts_in_one_undo_step_and_reports_the_new_layers() {
    let mut ui = ui();
    let (a, b) = two_overlapping_boxes(&mut ui);
    let steps = ui.history.labels().count();
    let roots = ui.doc.roots().len();
    // Only box a is named: box b (also under the line) stays whole.
    let r = call(
        &mut ui,
        "shape_knife",
        json!({"x0": 75, "y0": 0, "x1": 75, "y1": 300, "layers": [a.clone()]}),
    )
    .unwrap();
    assert_eq!(r["cut"], 1);
    assert_eq!(r["layers"].as_array().unwrap().len(), 2);
    assert_eq!(ui.doc.roots().len(), roots + 1);
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    assert!(
        ui.doc
            .vector(nvp_core::LayerId(b.parse().unwrap()))
            .is_some()
    );
    // No layers given: everything under the line. Box b spans x 100..200.
    let r = call(
        &mut ui,
        "shape_knife",
        json!({"x0": 150, "y0": 0, "x1": 150, "y1": 300}),
    )
    .unwrap();
    assert_eq!(r["cut"], 1);
    // A line that crosses nothing, or only dips in, is an error with a reason.
    let e = call(
        &mut ui,
        "shape_knife",
        json!({"x0": 390, "y0": 0, "x1": 390, "y1": 300}),
    )
    .unwrap_err();
    assert!(e.contains("did not go across"), "{}", e);
    ui.undo();
    ui.undo();
    assert_eq!(ui.doc.roots().len(), roots);
}

#[test]
fn shape_scissors_opens_a_closed_path_and_refuses_a_miss() {
    let mut ui = ui();
    let (a, _) = two_overlapping_boxes(&mut ui);
    let r = call(
        &mut ui,
        "shape_scissors",
        json!({"layer": a.clone(), "x": 100, "y": 50}),
    )
    .unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 1);
    let made = nvp_core::LayerId(r["layers"][0].as_u64().unwrap() as u32);
    assert!(!ui.doc.vector(made).unwrap().paths[0].closed);
    // Far from any outline of the (new) layer.
    let e = call(
        &mut ui,
        "shape_scissors",
        json!({"layer": made.0.to_string(), "x": 100, "y": 100, "tolerance": 2}),
    )
    .unwrap_err();
    assert!(e.contains("no outline"), "{}", e);
    // An open line is split into two shapes.
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let l = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "path", "points": [20, 20, 220, 20], "closed": false,
                   "fill": "none", "stroke": "#000000", "stroke_width": 4}),
        )
        .unwrap(),
        "layer",
    );
    let r = call(
        &mut ui,
        "shape_scissors",
        json!({"layer": l, "x": 120, "y": 21}),
    )
    .unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 2);
}

#[test]
fn shape_blend_groups_the_ends_and_the_steps() {
    let mut ui = ui();
    let (a, b) = two_overlapping_boxes(&mut ui);
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "shape_blend",
        json!({"from": a.clone(), "to": b.clone(), "steps": 3}),
    )
    .unwrap();
    let layers = r["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 5);
    assert_eq!(ui.history.labels().count(), steps + 1);
    // The middle shape is halfway between the boxes and its colour is mixed.
    let mid = nvp_core::LayerId(layers[2].as_u64().unwrap() as u32);
    let v = ui.doc.vector(mid).unwrap();
    let bb = nvp_vector::bounds(v).unwrap();
    assert!((bb.x0 - 75.0).abs() < 0.5, "{bb:?}");
    assert_eq!(
        v.fill,
        Some(nvp_core::vector::Paint::Solid([128, 0, 128, 255]))
    );
    assert!(call(&mut ui, "shape_blend", json!({"from": a, "to": a})).is_err());
    assert!(
        call(
            &mut ui,
            "shape_blend",
            json!({"from": "nope", "to": "also nope"})
        )
        .is_err()
    );
}

#[test]
fn shape_repeat_makes_copies_in_every_mode_and_refuses_bad_input() {
    let mut ui = ui();
    let (a, b) = two_overlapping_boxes(&mut ui);
    let r = call(
        &mut ui,
        "shape_repeat",
        json!({"layer": a, "mode": "linear", "count": 4, "dx": 120, "dy": 0}),
    )
    .unwrap();
    let ids = r["layers"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 4);
    let last = nvp_core::LayerId(ids[3].as_u64().unwrap() as u32);
    let bb = nvp_vector::bounds(ui.doc.vector(last).unwrap()).unwrap();
    assert!((bb.x0 - (50.0 + 360.0)).abs() < 0.5, "{bb:?}");
    // Radial, grid and path on the other box.
    let r = call(
        &mut ui,
        "shape_repeat",
        json!({"layer": b.clone(), "mode": "radial", "count": 6, "centre_x": 150, "centre_y": 150}),
    )
    .unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 6);
    let first = r["layers"][0].as_u64().unwrap().to_string();
    let r = call(
        &mut ui,
        "shape_repeat",
        json!({"layer": first, "mode": "grid", "cols": 2, "rows": 3, "dx": 5, "dy": 5}),
    )
    .unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 6);
    for bad in [
        json!({"layer": "selected", "mode": "linear", "count": 1}),
        json!({"layer": "selected", "mode": "wave"}),
        json!({"layer": "selected", "mode": "path"}),
        json!({"layer": "selected", "mode": "radial", "centre_x": 1}),
        json!({"layer": "selected", "mode": "grid", "cols": 100, "rows": 100}),
    ] {
        assert!(call(&mut ui, "shape_repeat", bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn shape_repeat_along_a_path_uses_the_second_shape_and_keeps_it() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 300})).unwrap();
    let mk = |ui: &mut crate::app::Ui, v: serde_json::Value| {
        id_of(&call(ui, "shape_add", v).unwrap(), "layer")
    };
    let small = mk(
        &mut ui,
        json!({"kind": "rectangle", "rect": [10, 10, 20, 20], "fill": "#00ff00"}),
    );
    let path = mk(
        &mut ui,
        json!({"kind": "ellipse", "rect": [100, 100, 200, 120], "fill": "#cccccc"}),
    );
    let r = call(
        &mut ui,
        "shape_repeat",
        json!({"layer": small, "mode": "path", "path_layer": path.clone(), "count": 8}),
    )
    .unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 8);
    assert!(
        ui.doc
            .vector(nvp_core::LayerId(path.parse().unwrap()))
            .is_some()
    );
    // Every copy sits on the ellipse (centre 200,160; radii 100 x 60), within the shape size.
    for l in r["layers"].as_array().unwrap() {
        let v = ui
            .doc
            .vector(nvp_core::LayerId(l.as_u64().unwrap() as u32))
            .unwrap();
        let bb = nvp_vector::bounds(v).unwrap();
        let (cx, cy) = ((bb.x0 + bb.x1) / 2.0, (bb.y0 + bb.y1) / 2.0);
        let k = ((cx - 200.0) / 100.0).powi(2) + ((cy - 160.0) / 60.0).powi(2);
        assert!((k - 1.0).abs() < 0.08, "copy at ({cx}, {cy}): {k}");
    }
}
