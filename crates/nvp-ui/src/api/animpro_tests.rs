//! The Pro timeline commands called by name.

use serde_json::json;

use nvp_core::LayerId;
use nvp_core::anim::{EaseShape, Prop, ShapeTarget};

use super::super::tests::{call, id_of, ui, ui_with_fonts};

fn lid(s: &str) -> LayerId {
    LayerId(s.parse().unwrap())
}

/// A 200 x 100 document with a stroked rectangle; answers its id.
fn shape_doc(ui: &mut crate::app::Ui) -> String {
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
        json!({"kind": "rectangle", "rect": [20, 20, 60, 40], "fill": "#3080ff", "stroke": "#000000"}),
    )
    .unwrap();
    id_of(&s, "layer")
}

#[test]
fn anim_apply_puts_each_preset_on_layers_in_one_undo_step() {
    let mut ui = ui();
    let id = shape_doc(&mut ui);
    for preset in [
        "glide_in",
        "pop_in",
        "fade_out",
        "bounce_in",
        "spring_pop",
        "draw_on",
    ] {
        let steps = ui.history.len();
        let r = call(
            &mut ui,
            "anim_apply",
            json!({"preset": preset, "layers": [id], "seconds": 1.0}),
        )
        .unwrap_or_else(|e| panic!("{preset}: {e}"));
        assert_eq!(r["layers"][0].as_u64(), Some(lid(&id).0 as u64));
        assert_eq!(ui.history.len(), steps + 1, "{preset} is one step");
    }
    let a = ui.doc.anim();
    assert!(
        a.track(lid(&id), Prop::TrimEnd).is_some(),
        "draw on keys the trim"
    );
    let pos = a.track(lid(&id), Prop::Position).unwrap();
    assert!(
        pos.keys
            .iter()
            .any(|k| matches!(k.shape, EaseShape::Bounce { .. })),
        "bounce in uses the bounce ease"
    );
    // A text preset on a shape is refused with a reason.
    let e = call(
        &mut ui,
        "anim_apply",
        json!({"preset": "typewriter", "layers": [id]}),
    )
    .unwrap_err();
    assert!(e.contains("text layer"), "{e}");
    let e = call(
        &mut ui,
        "anim_apply",
        json!({"preset": "wobble", "layers": [id]}),
    )
    .unwrap_err();
    assert!(!e.is_empty());
}

#[test]
fn typewriter_reveals_letters_through_a_text_animator() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 80})).unwrap();
    call(&mut ui, "anim_setup_set", json!({"fps": 10, "duration": 2})).unwrap();
    let t = call(
        &mut ui,
        "text_add",
        json!({"text": "Hello", "x": 10, "y": 40, "size": 24, "font": "DejaVu Sans"}),
    )
    .unwrap();
    let tid = id_of(&t, "layer");
    let steps = ui.history.len();
    call(
        &mut ui,
        "anim_apply",
        json!({"preset": "typewriter", "layers": [tid]}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1, "animator and keys in one step");
    let data = ui.doc.text(lid(&tid)).unwrap();
    assert_eq!(data.animators.len(), 1);
    assert!(
        ui.doc
            .anim()
            .track(lid(&tid), Prop::TextAnim(0, 0))
            .is_some()
    );
    // At the start nothing shows; at the end everything.
    call(&mut ui, "anim_time_set", json!({"frame": 0})).unwrap();
    let ink0 = ink(&ui, lid(&tid));
    call(&mut ui, "anim_time_set", json!({"frame": 8})).unwrap();
    let ink1 = ink(&ui, lid(&tid));
    assert!(
        ink0 < ink1 / 10 + 1,
        "hidden at the start: {ink0} vs {ink1}"
    );
    // Removing it takes its keys too; undo brings both back.
    call(
        &mut ui,
        "text_animator_remove",
        json!({"layer": tid, "index": 0}),
    )
    .unwrap();
    assert!(ui.doc.text(lid(&tid)).unwrap().animators.is_empty());
    assert!(
        ui.doc
            .anim()
            .track(lid(&tid), Prop::TextAnim(0, 0))
            .is_none()
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.text(lid(&tid)).unwrap().animators.len(), 1);
}

fn ink(ui: &crate::app::Ui, id: LayerId) -> u64 {
    let p = ui.doc.pixels(id).unwrap();
    let mut n = 0;
    for y in 0..p.height() {
        for x in 0..p.width() {
            n += u64::from(p.pixel(x, y)[3]);
        }
    }
    n
}

#[test]
fn eases_keys_copy_paste_orient_and_tangents_work_by_name() {
    let mut ui = ui();
    let id = shape_doc(&mut ui);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "position", "keys": [0, 40, 40, 10, 160, 40]}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "anim_ease_set",
        json!({"layer": id, "prop": "position", "ease": "overshoot"}),
    )
    .unwrap();
    assert_eq!(r["keys"], 2);
    let e = call(
        &mut ui,
        "anim_ease_set",
        json!({"layer": id, "prop": "position", "ease": "nope"}),
    )
    .unwrap_err();
    assert!(!e.is_empty());
    // Copy and paste onto a second shape at frame 5.
    let other = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [100, 50, 20, 20]}),
        )
        .unwrap(),
        "layer",
    );
    let c = call(
        &mut ui,
        "anim_keys_copy",
        json!({"layer": id, "prop": "position"}),
    )
    .unwrap();
    assert_eq!(c["copied"], 2);
    let p = call(
        &mut ui,
        "anim_keys_paste",
        json!({"layers": [other], "frame": 5}),
    )
    .unwrap();
    assert_eq!(p["pasted"], 2);
    let tr = ui.doc.anim().track(lid(&other), Prop::Position).unwrap();
    let fps = ui.doc.anim().setup.fps;
    assert_eq!(fps.frame_at(tr.keys[0].t), 5);
    assert_eq!(fps.frame_at(tr.keys[1].t), 15);
    // Auto-orient: moving right, the layer faces right (0 degrees); bending the path changes it.
    call(&mut ui, "anim_orient", json!({"layer": id, "on": true})).unwrap();
    assert!(ui.doc.anim().orients(lid(&id)));
    call(
        &mut ui,
        "anim_key_tangent",
        json!({"layer": id, "frame": 0, "tan_out": [0, 60]}),
    )
    .unwrap();
    let a = nvp_core::anim::orient_angle(ui.doc.anim(), lid(&id), nvp_core::anim::Time::ZERO);
    assert!(a > 45.0, "leaves downwards now: {a}");
    let e = call(
        &mut ui,
        "anim_key_tangent",
        json!({"layer": id, "frame": 3, "tan_out": [1, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("no position key"), "{e}");
    let e = call(
        &mut ui,
        "anim_key_tangent",
        json!({"layer": id, "frame": 0, "tan_in": [1]}),
    )
    .unwrap_err();
    assert!(e.contains("two numbers"), "{e}");
    // Editing the rotation on an oriented layer keys the rotation channel without the orient.
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "rotation", "keys": [0, 10]}),
    )
    .unwrap();
    call(&mut ui, "anim_time_set", json!({"frame": 0})).unwrap();
    let v = ui.anim_value(lid(&id), Prop::Rotation).unwrap();
    assert!(
        (v[0] - 10.0).abs() < 1e-6,
        "the channel shows its own value: {}",
        v[0]
    );
}

#[test]
fn shape_keys_trim_repeater_masks_and_mattes_by_name() {
    let mut ui = ui();
    let id = shape_doc(&mut ui);
    // Shape keys: key the outline, change it at another frame, it morphs between.
    let r = call(&mut ui, "anim_shape_key", json!({"layer": id})).unwrap();
    assert_eq!(r["keys"], 1);
    call(&mut ui, "anim_time_set", json!({"frame": 10})).unwrap();
    let mut v = ui.doc.vector(lid(&id)).unwrap().clone();
    for n in &mut v.paths[0].nodes {
        n.x += 40.0;
    }
    let data = v.clone();
    ui.edit_shapes(&[lid(&id)], "Move nodes", move |_| data.clone());
    ui.anim_settle_edits();
    let tr = ui
        .doc
        .anim()
        .shape_track(lid(&id), ShapeTarget::Path)
        .unwrap();
    assert_eq!(tr.keys.len(), 2, "the edit became a shape key");
    call(&mut ui, "anim_time_set", json!({"frame": 5})).unwrap();
    let x0 = ui.doc.vector(lid(&id)).unwrap().paths[0].nodes[0].x;
    call(&mut ui, "anim_time_set", json!({"frame": 0})).unwrap();
    let a = ui.doc.vector(lid(&id)).unwrap().paths[0].nodes[0].x;
    assert!((x0 - a - 20.0).abs() < 1.0, "halfway: {a} -> {x0}");
    // Trim and repeater.
    call(&mut ui, "shape_trim", json!({"layer": id, "end": 0.5})).unwrap();
    let t = ui
        .doc
        .vector(lid(&id))
        .unwrap()
        .stroke
        .as_ref()
        .unwrap()
        .opts
        .trim
        .unwrap();
    assert!((t.end - 0.5).abs() < 1e-6);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "shape/trim_end", "keys": [0, 0, 10, 1]}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "shape_repeater",
        json!({"layer": id, "copies": 4, "offset_x": 30, "rotation": 10}),
    )
    .unwrap();
    assert_eq!(r["copies"], 4);
    assert!(ui.doc.anim().track(lid(&id), Prop::TrimEnd).is_some());
    call(
        &mut ui,
        "shape_repeater",
        json!({"layer": id, "remove": true}),
    )
    .unwrap();
    assert!(ui.doc.vector(lid(&id)).unwrap().repeater.is_none());
    // Animated mask: an ellipse over the shape, feathered; the layer gets a mask.
    call(
        &mut ui,
        "layer_mask_shape",
        json!({"layer": id, "shape": "ellipse", "feather": 4}),
    )
    .unwrap();
    let l = ui.doc.layer(lid(&id)).unwrap();
    assert!(
        l.mask_shape
            .as_ref()
            .is_some_and(|m| (m.feather - 4.0).abs() < 1e-6)
    );
    assert!(ui.doc.mask(lid(&id)).is_some());
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "mask/expansion", "keys": [0, -10, 10, 10]}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "anim_shape_key",
        json!({"layer": id, "target": "mask_path"}),
    )
    .unwrap();
    assert_eq!(r["target"], "mask_path");
    call(
        &mut ui,
        "layer_mask_shape",
        json!({"layer": id, "shape": "none"}),
    )
    .unwrap();
    assert!(ui.doc.layer(lid(&id)).unwrap().mask_shape.is_none());
    assert!(ui.doc.anim().track(lid(&id), Prop::MaskExpansion).is_none());
    // Track matte: needs a layer above.
    let e = call(
        &mut ui,
        "layer_matte",
        json!({"layer": id, "mode": "alpha"}),
    )
    .unwrap_err();
    assert!(e.contains("above"), "{e}");
    let top = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [10, 10, 40, 40]}),
        )
        .unwrap(),
        "layer",
    );
    // The layer right under the new one.
    let roots = ui.doc.roots().to_vec();
    let at = roots.iter().position(|l| *l == lid(&top)).unwrap();
    assert!(at > 0);
    let under = roots[at - 1].0.to_string();
    call(
        &mut ui,
        "layer_matte",
        json!({"layer": under, "mode": "luma_inverted"}),
    )
    .unwrap();
    assert_eq!(
        ui.doc.layer(lid(&under)).unwrap().matte,
        Some(nvp_core::MatteMode::LumaInverted)
    );
    call(
        &mut ui,
        "layer_matte",
        json!({"layer": under, "mode": "none"}),
    )
    .unwrap();
    assert!(ui.doc.layer(lid(&under)).unwrap().matte.is_none());
}

#[test]
fn text_animators_by_name_and_hostile_values_are_refused() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 80})).unwrap();
    let t = call(
        &mut ui,
        "text_add",
        json!({"text": "Hi there", "x": 10, "y": 40, "size": 24, "font": "DejaVu Sans"}),
    )
    .unwrap();
    let tid = id_of(&t, "layer");
    let r = call(
        &mut ui,
        "text_animator_add",
        json!({"layer": tid, "shape": "triangle", "units": "words", "position": [0, -10],
               "rotation": 15, "colour": "#ff000080", "blur": 3}),
    )
    .unwrap();
    assert_eq!(r["index"], 0);
    let a = ui.doc.text(lid(&tid)).unwrap().animators[0];
    assert_eq!(a.units, nvp_core::SelUnits::Words);
    assert!((a.colour[3] - 128.0 / 255.0).abs() < 1e-3);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": tid, "prop": "text/animator/0/offset", "keys": [0, -1, 10, 1]}),
    )
    .unwrap();
    let e = call(
        &mut ui,
        "text_animator_add",
        json!({"layer": tid, "position": [1, 2, 3]}),
    )
    .unwrap_err();
    assert!(e.contains("two numbers"), "{e}");
    let e = call(
        &mut ui,
        "text_animator_remove",
        json!({"layer": tid, "index": 5}),
    )
    .unwrap_err();
    assert!(e.contains("animator"), "{e}");
    let e = call(
        &mut ui,
        "anim_set",
        json!({"layer": tid, "prop": "text/animator/3/opacity", "keys": [0, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("cannot be animated"), "{e}");
}
