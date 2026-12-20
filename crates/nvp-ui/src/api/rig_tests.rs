//! The rig and modifier commands called by name.

use serde_json::json;

use super::tests::{call, id_of, ui};

#[test]
fn rig_commands_work_by_name() {
    let mut ui = ui();
    call(
        &mut ui,
        "doc_new",
        json!({"width": 200, "height": 120, "background": "transparent"}),
    )
    .unwrap();
    let l = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Block"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": l, "rect": [20, 20, 120, 60], "color": "#ffffff"}),
    )
    .unwrap();
    let id = nvp_core::LayerId(l.parse().unwrap());
    let call = |ui: &mut crate::app::Ui, name: &str, args: serde_json::Value| {
        call(ui, name, args).unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    let out = call(&mut ui, "puppet_add", json!({"layer": l, "cell": 10}));
    assert!(out["triangles"].as_u64().unwrap() > 0);
    let a = call(
        &mut ui,
        "puppet_pin_add",
        json!({"layer": l, "x": 30, "y": 50}),
    );
    let b = call(
        &mut ui,
        "puppet_pin_add",
        json!({"layer": l, "x": 130, "y": 50, "stiffness": 2.0, "radius": 50}),
    );
    let (pa, pb) = (a["pin"].as_u64().unwrap(), b["pin"].as_u64().unwrap());
    call(
        &mut ui,
        "puppet_pin_move",
        json!({"layer": l, "pin": pb, "x": 130, "y": 30}),
    );
    let got = call(&mut ui, "puppet_get", json!({"layer": l}));
    assert_eq!(got["pins"].as_array().unwrap().len(), 2);
    assert_eq!(got["pins"][1]["at"][1].as_f64().unwrap(), 30.0);
    assert_eq!(got["pins"][1]["stiffness"].as_f64().unwrap(), 2.0);
    let up = call(
        &mut ui,
        "bone_add",
        json!({"x": 30, "y": 50, "tip_x": 80, "tip_y": 50}),
    )["layer"]
        .as_u64()
        .unwrap()
        .to_string();
    let low = call(
        &mut ui,
        "bone_add",
        json!({"x": 80, "y": 50, "tip_x": 130, "tip_y": 50, "parent": up}),
    )["layer"]
        .as_u64()
        .unwrap()
        .to_string();
    call(&mut ui, "bone_set", json!({"layer": low, "length": 40}));
    let ik = call(
        &mut ui,
        "ik_set",
        json!({"layer": low, "target_x": 90, "target_y": 70}),
    );
    let tip = ik["tip"].as_array().unwrap();
    assert!((tip[0].as_f64().unwrap() - 90.0).abs() < 0.2);
    let rig = call(&mut ui, "rig_get", json!({}));
    assert_eq!(rig["bones"].as_array().unwrap().len(), 2);
    call(
        &mut ui,
        "puppet_pin_set",
        json!({"layer": l, "pin": pa, "bone": up}),
    );
    call(
        &mut ui,
        "puppet_skin",
        json!({"layer": l, "bones": [up, low]}),
    );
    call(
        &mut ui,
        "modifier_add",
        json!({"layer": l, "property": "rotation", "kind": "wiggle", "settings": [3, 5]}),
    );
    call(
        &mut ui,
        "modifier_set",
        json!({"layer": l, "property": "rotation", "index": 0, "enabled": false}),
    );
    let list = call(&mut ui, "modifier_list", json!({"layer": l}));
    assert_eq!(list["tracks"][0]["modifiers"][0]["kind"], "wiggle");
    assert_eq!(list["tracks"][0]["modifiers"][0]["enabled"], false);
    call(
        &mut ui,
        "modifier_remove",
        json!({"layer": l, "property": "rotation", "index": 0}),
    );
    call(&mut ui, "puppet_pin_delete", json!({"layer": l, "pin": pa}));
    // Refusals say why.
    for (name, args) in [
        (
            "puppet_pin_move",
            json!({"layer": l, "pin": 999, "x": 1, "y": 1}),
        ),
        (
            "modifier_add",
            json!({"layer": l, "property": "nonsense", "kind": "wiggle"}),
        ),
        ("ik_set", json!({"layer": up})),
        ("bone_set", json!({"layer": l, "length": 5})),
        ("puppet_skin", json!({"layer": l, "bones": [l]})),
    ] {
        let e = super::tests::call(&mut ui, name, args).expect_err(name);
        assert!(!e.is_empty(), "{name}");
    }
    call(&mut ui, "puppet_remove", json!({"layer": l, "apply": true}));
    assert!(ui.doc.puppet(id).is_none());
}
