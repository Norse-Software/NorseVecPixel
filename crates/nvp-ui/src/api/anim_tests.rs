//! The timeline commands called by name.

use serde_json::json;

use super::super::tests::{call, id_of, ui};

/// A transparent 64 x 32 document with one 8 x 8 red square at 4,4; answers its layer id.
fn square(ui: &mut crate::app::Ui) -> String {
    call(
        ui,
        "doc_new",
        json!({"width": 64, "height": 32, "background": "transparent"}),
    )
    .unwrap();
    let made = call(ui, "layer_add_pixel", json!({"name": "Logo"})).unwrap();
    let id = id_of(&made, "layer");
    call(
        ui,
        "paint_fill_rect",
        json!({"layer": id, "rect": [4, 4, 8, 8], "color": "#ff0000"}),
    )
    .unwrap();
    id
}

#[test]
fn keys_set_by_an_agent_move_the_layer_over_time_in_one_undo_step() {
    let mut ui = ui();
    let id = square(&mut ui);
    call(&mut ui, "anim_setup_set", json!({"fps": 10, "duration": 2})).unwrap();
    let steps = ui.history.len();
    // Position is where the anchor (the middle of the square, 8,8) lands.
    let r = call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "position", "keys": [0, 8, 8, 10, 48, 8]}),
    )
    .unwrap();
    assert_eq!(r["keys"], 2);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "opacity", "keys": [0, 0, 10, 1], "ease": "easy_ease"}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 2, "one step per call");
    let got = call(&mut ui, "anim_get", json!({})).unwrap();
    assert_eq!(got["frames"], 20);
    assert_eq!(got["tracks"].as_array().unwrap().len(), 2);
    call(&mut ui, "anim_time_set", json!({"frame": 5})).unwrap();
    let t = ui
        .doc
        .layer(nvp_core::LayerId(id.parse().unwrap()))
        .unwrap()
        .transform;
    let (x, _) = t.apply((4.0, 4.0));
    assert!((x - 24.0).abs() < 0.01, "halfway: {x}");
    // Posing changed nothing that needs saving.
    let before = ui.history.len();
    call(&mut ui, "anim_time_set", json!({"frame": 0})).unwrap();
    assert_eq!(ui.history.len(), before);
    // Undo takes the opacity keys away again.
    call(&mut ui, "history_undo", json!({})).unwrap();
    let got = call(&mut ui, "anim_get", json!({})).unwrap();
    assert_eq!(got["tracks"].as_array().unwrap().len(), 1);
}

#[test]
fn bad_keys_and_properties_are_refused_with_reasons() {
    let mut ui = ui();
    let id = square(&mut ui);
    let e = call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "wobble", "keys": [0, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("no property"), "{e}");
    let e = call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "position", "keys": [0, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("groups of 3"), "{e}");
    let e = call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "opacity", "keys": [99999, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("not a whole frame"), "{e}");
    let e = call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "filter/0", "keys": [0, 1]}),
    )
    .unwrap_err();
    assert!(e.contains("cannot be animated"), "{e}");
    let e = call(
        &mut ui,
        "anim_key_delete",
        json!({"layer": id, "prop": "scale"}),
    )
    .unwrap_err();
    assert!(e.contains("not animated"), "{e}");
}

#[test]
fn keys_are_deleted_by_frame_or_all_at_once() {
    let mut ui = ui();
    let id = square(&mut ui);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "rotation", "keys": [0, 0, 10, 90, 20, 180]}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "anim_key_delete",
        json!({"layer": id, "prop": "rotation", "frames": [10]}),
    )
    .unwrap();
    assert_eq!(r["deleted"], 1);
    call(
        &mut ui,
        "anim_key_delete",
        json!({"layer": id, "prop": "rotation"}),
    )
    .unwrap();
    let got = call(&mut ui, "anim_get", json!({})).unwrap();
    assert!(got["tracks"].as_array().unwrap().is_empty());
}

#[test]
fn a_contact_sheet_and_a_png_sequence_come_from_the_frames() {
    let mut ui = ui();
    let id = square(&mut ui);
    call(
        &mut ui,
        "anim_setup_set",
        json!({"fps": 10, "duration": 1, "work_start": 0, "work_end": 3}),
    )
    .unwrap();
    call(
        &mut ui,
        "anim_set",
        json!({"layer": id, "prop": "position", "keys": [0, 8, 8, 3, 56, 24]}),
    )
    .unwrap();
    let out = ui
        .api_dispatch_wait("render_frames", json!({"count": 4, "cell": 64}))
        .unwrap();
    assert_eq!(out.value["frames"], json!([0, 1, 2, 3]));
    assert_eq!(out.images.len(), 1);
    let dir = std::env::temp_dir().join(format!("nvp-anim-frames-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    ui.settings.agents_dirs = vec![dir.clone()];
    let r = call(
        &mut ui,
        "anim_export_frames",
        json!({"folder": dir.display().to_string(), "stem": "logo"}),
    )
    .unwrap();
    assert_eq!(r["count"], 4);
    assert!(dir.join("logo_00000.png").is_file());
    assert!(dir.join("logo_00003.png").is_file());
    // The files are the reference frames, byte for byte, made again.
    let again = dir.join("again");
    std::fs::create_dir_all(&again).unwrap();
    let files = crate::animui::export_png_sequence(
        &ui.doc,
        &again,
        "logo",
        crate::animui::ExportRange { first: 0, last: 3 },
        &|| false,
        &|_, _| {},
    )
    .unwrap();
    for f in files {
        let name = f.file_name().unwrap();
        assert_eq!(
            std::fs::read(&f).unwrap(),
            std::fs::read(dir.join(name)).unwrap(),
            "{name:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
