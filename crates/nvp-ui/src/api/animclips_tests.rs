//! Cels, layer time, precomps and markers called by name.

use serde_json::json;

use nvp_core::LayerId;

use super::super::tests::{call, id_of, ui};

fn lid(s: &str) -> LayerId {
    LayerId(s.parse().unwrap())
}

fn doc(ui: &mut crate::app::Ui) {
    call(
        ui,
        "doc_new",
        json!({"width": 64, "height": 64, "background": "white"}),
    )
    .unwrap();
    call(ui, "anim_setup_set", json!({"fps": 10, "duration": 4})).unwrap();
}

#[test]
fn cels_are_made_exposed_held_listed_and_deleted_by_name() {
    let mut ui = ui();
    doc(&mut ui);
    let r = call(&mut ui, "anim_cel_layer", json!({})).unwrap();
    let f = id_of(&r, "layer");
    assert_eq!(r["cels"].as_array().unwrap().len(), 1);
    let steps = ui.history.len();
    let r = call(
        &mut ui,
        "anim_cel_add",
        json!({"layer": f, "frame": 3, "duplicate": true}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1, "a new cel is one step");
    let c2 = id_of(&r, "cel");
    call(&mut ui, "anim_cel_add", json!({"layer": f, "frame": 6})).unwrap();
    // The cel at frame 3 holds 2 frames instead of 3: the one after moves to frame 5.
    call(
        &mut ui,
        "anim_cel_hold",
        json!({"layer": f, "frame": 4, "frames": 2}),
    )
    .unwrap();
    let list = call(&mut ui, "anim_cel_list", json!({"layer": f})).unwrap();
    let ex = list["exposures"].as_array().unwrap();
    let frames: Vec<i64> = ex.iter().map(|e| e["frame"].as_i64().unwrap()).collect();
    assert_eq!(frames, [0, 3, 5]);
    assert_eq!(ex[1]["cel"].as_u64(), Some(lid(&c2).0 as u64));
    assert_eq!(ex[1]["hold"].as_i64(), Some(2));
    // A blank frame, then delete it.
    call(
        &mut ui,
        "anim_cel_expose",
        json!({"layer": f, "frame": 8, "cel": "blank"}),
    )
    .unwrap();
    call(&mut ui, "anim_time_set", json!({"frame": 9})).unwrap();
    let list = call(&mut ui, "anim_cel_list", json!({"layer": f})).unwrap();
    assert!(list["showing"].is_null(), "{list}");
    call(&mut ui, "anim_cel_delete", json!({"layer": f, "frame": 8})).unwrap();
    // The posed document shows exactly the exposed cel.
    call(&mut ui, "anim_time_set", json!({"frame": 4})).unwrap();
    let kids = ui.doc.layer(lid(&f)).unwrap().children.clone();
    let shown: Vec<bool> = kids
        .iter()
        .map(|&c| ui.doc.layer(c).unwrap().visible)
        .collect();
    assert_eq!(shown.iter().filter(|v| **v).count(), 1);
    assert!(ui.doc.layer(lid(&c2)).unwrap().visible);
    // Hostile and wrong arguments.
    assert!(call(&mut ui, "anim_cel_add", json!({"layer": "nothing here"})).is_err());
    let other = call(&mut ui, "layer_add_pixel", json!({"name": "Other"})).unwrap();
    let o = id_of(&other, "layer");
    assert!(call(&mut ui, "anim_cel_list", json!({"layer": o})).is_err());
    assert!(
        call(
            &mut ui,
            "anim_cel_expose",
            json!({"layer": f, "frame": 1, "cel": o})
        )
        .is_err()
    );
    assert!(call(&mut ui, "anim_cel_delete", json!({"layer": f, "frame": 2})).is_err());
    assert!(call(&mut ui, "anim_cel_hold", json!({"layer": f, "frames": 0})).is_err());
}

#[test]
fn onion_settings_and_the_light_table_are_set_by_name() {
    let mut ui = ui();
    doc(&mut ui);
    let r = call(&mut ui, "anim_cel_layer", json!({})).unwrap();
    let f = id_of(&r, "layer");
    let c = r["cels"][0].as_u64().unwrap().to_string();
    call(&mut ui, "anim_cel_add", json!({"layer": f, "frame": 2})).unwrap();
    let o = call(
        &mut ui,
        "anim_cel_onion",
        json!({"on": true, "before": 2, "after": 0, "opacity": 0.5, "pin": c}),
    )
    .unwrap();
    assert_eq!(o["before"], 2);
    assert_eq!(o["light_table"][0].as_u64(), Some(lid(&c).0 as u64));
    call(&mut ui, "anim_time_set", json!({"frame": 3})).unwrap();
    // The display copy holds the ghost of cel 1 (onion) and the pinned cel (light table).
    let d = ui.display_document().expect("ghosts change what shows");
    let ghosts = d
        .walk()
        .into_iter()
        .filter(|&l| d.layer(l).is_some_and(|x| x.name == "Onion skin"))
        .count();
    assert_eq!(ghosts, 2);
    assert!(
        call(&mut ui, "anim_cel_onion", json!({"pin": f})).is_err(),
        "a frame layer is no cel"
    );
    call(
        &mut ui,
        "anim_cel_onion",
        json!({"on": false, "clear_light_table": true}),
    )
    .unwrap();
    assert!(ui.display_document().is_none());
}

#[test]
fn layer_time_is_remapped_stretched_frozen_and_ramped_by_name() {
    let mut ui = ui();
    doc(&mut ui);
    let r = call(&mut ui, "layer_add_pixel", json!({"name": "Dot"})).unwrap();
    let id = id_of(&r, "layer");
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "opacity", "keys": [0, 0, 20, 1]}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "anim_remap",
        json!({"layer": id, "start": 5, "speed": 200}),
    )
    .unwrap();
    assert_eq!(r["clock"]["start"], 5);
    call(&mut ui, "anim_time_set", json!({"frame": 10})).unwrap();
    // Own time (10 - 5) x 2 = frame 10 of 20 -> half.
    let op = ui.doc.layer(lid(&id)).unwrap().opacity;
    assert!((op - 0.5).abs() < 1e-3, "{op}");
    call(&mut ui, "anim_remap", json!({"layer": id, "freeze": 4})).unwrap();
    call(&mut ui, "anim_time_set", json!({"frame": 30})).unwrap();
    assert!((ui.doc.layer(lid(&id)).unwrap().opacity - 0.2).abs() < 1e-3);
    call(
        &mut ui,
        "anim_remap",
        json!({"layer": id, "freeze": -1, "remap": [0, 20, 20, 0], "ease": "easy_ease"}),
    )
    .unwrap();
    call(&mut ui, "anim_time_set", json!({"frame": 10})).unwrap();
    assert!((ui.doc.layer(lid(&id)).unwrap().opacity - 0.5).abs() < 1e-3);
    let r = call(
        &mut ui,
        "anim_remap",
        json!({"layer": id, "ramp": [0, 10, 100, 25]}),
    )
    .unwrap();
    assert!(r["clock"]["remap"].as_array().unwrap().len() >= 3);
    // An edit at the playhead of a clocked layer keys its own time.
    call(&mut ui, "anim_remap", json!({"layer": id, "clear": true})).unwrap();
    call(&mut ui, "anim_remap", json!({"layer": id, "start": 10})).unwrap();
    call(&mut ui, "anim_time_set", json!({"frame": 15})).unwrap();
    call(
        &mut ui,
        "layer_set_opacity",
        json!({"layer": id, "opacity": 0.9}),
    )
    .unwrap();
    let keys = call(&mut ui, "anim_get", json!({"layer": id})).unwrap();
    assert!(
        keys.to_string().contains("\"frame\":5"),
        "the key is at the layer's own frame 5: {keys}"
    );
    assert!(
        call(
            &mut ui,
            "anim_remap",
            json!({"layer": id, "remap": [1, 2, 3]})
        )
        .is_err()
    );
    assert!(call(&mut ui, "anim_remap", json!({"layer": id, "ramp": [1]})).is_err());
    assert!(
        call(
            &mut ui,
            "anim_remap",
            json!({"layer": id, "loop": "sideways"})
        )
        .is_err()
    );
}

#[test]
fn precomps_are_made_placed_listed_and_edited_by_name() {
    let mut ui = ui();
    doc(&mut ui);
    let r = call(&mut ui, "layer_add_pixel", json!({"name": "Blink"})).unwrap();
    let id = id_of(&r, "layer");
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "opacity", "keys": [0, 0, 10, 1]}),
    )
    .unwrap();
    let r = call(&mut ui, "anim_precomp_make", json!({"layers": [id]})).unwrap();
    let sym = r["symbol"].as_u64().unwrap();
    let inst = id_of(&r, "instance");
    let r = call(
        &mut ui,
        "anim_precomp_place",
        json!({"symbol": sym, "start": 5, "loop": "loop"}),
    )
    .unwrap();
    let inst2 = id_of(&r, "instance");
    call(&mut ui, "anim_time_set", json!({"frame": 8})).unwrap();
    let leaf = |ui: &crate::app::Ui, i: &str| {
        let c = ui.doc.layer(lid(i)).unwrap().children[0];
        ui.doc.layer(c).unwrap().opacity
    };
    assert!(
        (leaf(&ui, &inst) - 0.8).abs() < 1e-3,
        "{}",
        leaf(&ui, &inst)
    );
    assert!(
        (leaf(&ui, &inst2) - 0.3).abs() < 1e-3,
        "{}",
        leaf(&ui, &inst2)
    );
    let list = call(&mut ui, "anim_precomp_list", json!({})).unwrap();
    assert_eq!(
        list["precomps"][0]["instances"].as_array().unwrap().len(),
        2
    );
    let e = call(&mut ui, "anim_precomp_edit", json!({"instance": inst})).unwrap();
    assert_eq!(e["breadcrumb"].as_array().unwrap().len(), 2);
    call(&mut ui, "anim_precomp_edit", json!({"done": true})).unwrap();
    assert!(call(&mut ui, "anim_precomp_edit", json!({"done": true})).is_err());
    assert!(call(&mut ui, "anim_precomp_place", json!({"symbol": 999})).is_err());
}

#[test]
fn markers_are_added_changed_jumped_exported_and_written_by_name() {
    let mut ui = ui();
    doc(&mut ui);
    let r = call(
        &mut ui,
        "anim_marker_add",
        json!({"name": "Intro ends", "frame": 10, "colour": "blue", "duration": 5}),
    )
    .unwrap();
    let id = r["id"].as_u64().unwrap();
    assert_eq!(r["marker"]["colour"], "blue");
    call(
        &mut ui,
        "anim_marker_add",
        json!({"name": "Drop", "frame": 30}),
    )
    .unwrap();
    call(
        &mut ui,
        "anim_marker_set",
        json!({"id": id, "name": "Verse"}),
    )
    .unwrap();
    call(&mut ui, "anim_time_set", json!({"frame": 0})).unwrap();
    let j = call(&mut ui, "anim_marker_jump", json!({})).unwrap();
    assert_eq!(j["frame"], 10);
    let j = call(&mut ui, "anim_marker_jump", json!({"forward": true})).unwrap();
    assert_eq!(j["frame"], 30);
    assert!(call(&mut ui, "anim_marker_jump", json!({})).is_err());
    let srt = call(&mut ui, "anim_marker_export", json!({"format": "srt"})).unwrap();
    assert!(
        srt["text"]
            .as_str()
            .unwrap()
            .contains("00:00:01,000 --> 00:00:01,500\nVerse"),
        "{srt}"
    );
    let ch = call(&mut ui, "anim_marker_export", json!({"format": "chapters"})).unwrap();
    assert!(
        ch["text"]
            .as_str()
            .unwrap()
            .starts_with("00:00:00.000 Intro\n")
    );
    let list = call(&mut ui, "anim_marker_list", json!({})).unwrap();
    assert_eq!(list["markers"].as_array().unwrap().len(), 2);
    call(&mut ui, "anim_marker_delete", json!({"id": id})).unwrap();
    assert!(call(&mut ui, "anim_marker_delete", json!({"id": id})).is_err());
    assert!(
        call(
            &mut ui,
            "anim_marker_add",
            json!({"name": "x", "colour": "plaid"})
        )
        .is_err()
    );
    // Writing needs an allowed folder and refuses to overwrite unasked.
    let dir = std::env::temp_dir().join(format!("nvp-markers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    ui.settings.agents_dirs = vec![dir.clone()];
    let path = dir.join("chapters.txt");
    let p = path.to_string_lossy().to_string();
    call(
        &mut ui,
        "anim_marker_write",
        json!({"format": "chapters", "path": p}),
    )
    .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("Drop"));
    assert!(
        call(
            &mut ui,
            "anim_marker_write",
            json!({"format": "chapters", "path": p})
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
