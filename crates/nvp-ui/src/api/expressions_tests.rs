//! The expression commands called by name.

use serde_json::json;

use super::tests::{call, id_of, ui};

fn two_layers(ui: &mut crate::app::Ui) -> (String, String) {
    call(
        ui,
        "doc_new",
        json!({"width": 200, "height": 100, "background": "transparent"}),
    )
    .unwrap();
    let a = id_of(
        &call(ui, "layer_add_pixel", json!({"name": "Lead"})).unwrap(),
        "layer",
    );
    let b = id_of(
        &call(ui, "layer_add_pixel", json!({"name": "Tail"})).unwrap(),
        "layer",
    );
    for id in [&a, &b] {
        call(
            ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [0, 0, 10, 10], "color": "#ff0000"}),
        )
        .unwrap();
    }
    call(ui, "anim_setup_set", json!({"fps": 10, "duration": 2})).unwrap();
    call(
        ui,
        "anim_set",
        json!({"layer": a, "prop": "position", "keys": [0, 10, 10, 10, 110, 10]}),
    )
    .unwrap();
    (a, b)
}

#[test]
fn expressions_work_by_name() {
    let mut ui = ui();
    let (a, b) = two_layers(&mut ui);
    let steps = ui.history.len();
    let r = call(
        &mut ui,
        "expression_set",
        json!({"layer": b, "prop": "position", "expression": "layer(\"Lead\").position + [5, 20]"}),
    )
    .unwrap();
    assert!(r["problem"].is_null(), "{r}");
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    call(&mut ui, "anim_time_set", json!({"frame": 5})).unwrap();
    let got = call(
        &mut ui,
        "expression_get",
        json!({"layer": b, "prop": "position"}),
    )
    .unwrap();
    assert_eq!(got["on"], true);
    assert_eq!(got["expression"], "layer(\"Lead\").position + [5, 20]");
    let v = got["value"].as_array().unwrap();
    assert!((v[0].as_f64().unwrap() - 65.0).abs() < 0.01, "{got}");
    assert!((v[1].as_f64().unwrap() - 30.0).abs() < 0.01, "{got}");
    // Off: the layer shows its keys (its still place).
    call(
        &mut ui,
        "expression_enable",
        json!({"layer": b, "prop": "position", "on": false}),
    )
    .unwrap();
    let got = call(
        &mut ui,
        "expression_get",
        json!({"layer": b, "prop": "position"}),
    )
    .unwrap();
    assert_eq!(got["on"], false);
    assert!((got["value"][0].as_f64().unwrap() - 65.0).abs() > 1.0);
    call(
        &mut ui,
        "expression_enable",
        json!({"layer": b, "prop": "position", "on": true}),
    )
    .unwrap();
    // Check without setting.
    let ok = call(
        &mut ui,
        "expression_check",
        json!({"expression": "wiggle(2, 10)"}),
    )
    .unwrap();
    assert_eq!(ok["ok"], true);
    assert_eq!(ok["uses_time"], true);
    let bad = call(
        &mut ui,
        "expression_check",
        json!({"expression": "value +\n  * 2"}),
    )
    .unwrap();
    assert_eq!(bad["ok"], false);
    assert_eq!(bad["line"], 2);
    assert_eq!(bad["column"], 3);
    // A mistake is refused by expression_set with where it is.
    let e = call(
        &mut ui,
        "expression_set",
        json!({"layer": b, "prop": "rotation", "expression": "sin("}),
    )
    .unwrap_err();
    assert!(e.contains("line 1"), "{e}");
    // A cycle shows in the list; the document still poses.
    call(
        &mut ui,
        "expression_set",
        json!({"layer": a, "prop": "position", "expression": "layer(\"Tail\").position"}),
    )
    .unwrap();
    let list = call(&mut ui, "expression_list", json!({})).unwrap();
    assert_eq!(list["expressions"].as_array().unwrap().len(), 2);
    let probs = list["problems"].as_array().unwrap();
    assert_eq!(probs.len(), 2, "{list}");
    assert!(probs.iter().all(|p| p["kind"] == "cycle"));
    // Take it away; undo brings it back.
    call(
        &mut ui,
        "expression_set",
        json!({"layer": a, "prop": "position"}),
    )
    .unwrap();
    let list = call(&mut ui, "expression_list", json!({})).unwrap();
    assert_eq!(list["expressions"].as_array().unwrap().len(), 1);
    assert!(list["problems"].as_array().unwrap().is_empty());
    ui.undo();
    let list = call(&mut ui, "expression_list", json!({})).unwrap();
    assert_eq!(list["expressions"].as_array().unwrap().len(), 2);
    // Properties that do not apply are refused.
    assert!(
        call(
            &mut ui,
            "expression_set",
            json!({"layer": b, "prop": "text/size", "expression": "10"}),
        )
        .is_err()
    );
}

#[test]
fn an_expression_survives_a_save_and_the_same_frames_render_with_and_without_the_cache() {
    let mut ui = ui();
    let (_a, b) = two_layers(&mut ui);
    call(
        &mut ui,
        "expression_set",
        json!({"layer": b, "prop": "rotation", "expression": "time * 90 + wiggle(3, 5)"}),
    )
    .unwrap();
    call(
        &mut ui,
        "expression_set",
        json!({"layer": b, "prop": "opacity", "expression": "0.5"}),
    )
    .unwrap();
    call(
        &mut ui,
        "expression_enable",
        json!({"layer": b, "prop": "opacity", "on": false}),
    )
    .unwrap();
    let bytes = nvp_io::nvp::to_bytes_with(&ui.doc, &[]).unwrap();
    let back = nvp_io::nvp::load_bytes(&bytes).unwrap();
    let a1: Vec<_> = ui
        .doc
        .anim()
        .expressions()
        .map(|(l, p, t, on)| (l, p, t.to_string(), on))
        .collect();
    let a2: Vec<_> = back
        .anim()
        .expressions()
        .map(|(l, p, t, on)| (l, p, t.to_string(), on))
        .collect();
    assert_eq!(a1, a2);
    // Frames posed one after another (with the cache) equal frames posed fresh.
    let mut doc = back;
    let mut report = nvp_core::anim::PoseReport::default();
    for f in [0i64, 7, 3, 12, 3] {
        let t = doc.anim().setup.fps.frame_time(f);
        nvp_core::anim::pose_into(&mut doc, t, &mut report);
        let cached = doc
            .layer(nvp_core::LayerId(b.parse().unwrap()))
            .unwrap()
            .transform;
        let fresh = nvp_core::anim::document_at(&doc, t);
        let fresh = fresh
            .layer(nvp_core::LayerId(b.parse().unwrap()))
            .unwrap()
            .transform;
        assert_eq!(cached, fresh, "frame {f}");
    }
}
