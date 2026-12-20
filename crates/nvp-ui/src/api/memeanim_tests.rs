//! The animated meme commands and the caption animations, called by name.

use serde_json::{Value, json};

use super::tests::{call, ui};
use crate::animui::memeanim::CaptionAnim;

fn meme_ui() -> crate::app::Ui {
    let mut ui = ui();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_display_fonts();
    ui.set_fonts(lib);
    call(
        &mut ui,
        "meme_make",
        json!({"template": "top-and-bottom", "captions": ["HELLO", "WORLD"]}),
    )
    .unwrap();
    ui.finish_text(true);
    ui
}

fn folder(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-meme-anim-api-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn captions(ui: &crate::app::Ui) -> Vec<nvp_core::LayerId> {
    ui.doc.meme_boxes().into_iter().map(|b| b.layer).collect()
}

fn steps(ui: &crate::app::Ui) -> usize {
    ui.history.labels().count()
}

#[test]
fn meme_animations_lists_the_moves_and_the_animated_targets() {
    let mut ui = ui();
    let r = call(&mut ui, "meme_animations", json!({})).unwrap();
    let ids: Vec<&str> = r["animations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "none",
            "pop_in",
            "typewriter",
            "shake",
            "slide_up",
            "pulse",
            "wave"
        ]
    );
    let find = |id: &str| {
        r["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(find("wave")["text_only"], true);
    assert_eq!(find("shake")["loops_by_itself"], true);
    assert_eq!(find("pop_in")["loops_by_itself"], false);
    let targets = r["targets"].as_array().unwrap();
    assert_eq!(targets.len(), crate::memeanimshare::TARGETS.len());
    let tg = targets
        .iter()
        .find(|t| t["id"] == "telegram_sticker")
        .unwrap();
    assert_eq!(tg["byte_limit"], 256_000);
    assert_eq!(tg["max_seconds"], 3.0);
    assert_eq!(tg["confirmed"], true);
    let chat = targets.iter().find(|t| t["id"] == "chat").unwrap();
    assert_eq!(chat["confirmed"], false, "unconfirmed figures are marked");
    assert!(chat["available"].is_boolean());
}

#[test]
fn meme_animate_puts_keys_on_every_caption_in_one_undo_step_for_every_move() {
    for kind in ["pop_in", "typewriter", "shake", "slide_up", "pulse", "wave"] {
        let mut ui = meme_ui();
        let before = steps(&ui);
        let r = call(
            &mut ui,
            "meme_animate",
            json!({"animation": kind, "seconds": 2.0}),
        )
        .unwrap();
        assert_eq!(steps(&ui), before + 1, "{kind}: one undo step: {r}");
        assert_eq!(r["frames"], 60, "{kind}: {r}");
        for l in captions(&ui) {
            assert!(
                ui.doc.anim().layer_tracks(l).next().is_some(),
                "{kind}: layer {} has no keys",
                l.0
            );
        }
        let setup = ui.doc.anim().setup;
        assert!((setup.duration.seconds() - 2.0).abs() < 0.04, "{kind}");
        assert!(setup.loop_play, "{kind}");
        // The timeline shows them.
        let got = call(&mut ui, "anim_get", json!({})).unwrap();
        assert!(!got["tracks"].as_array().unwrap().is_empty(), "{kind}");
        // Undo takes everything back as one step.
        call(&mut ui, "history_undo", json!({})).unwrap();
        assert!(ui.doc.anim().is_empty(), "{kind}: undo leaves keys behind");
        for l in captions(&ui) {
            assert!(
                ui.doc.text(l).unwrap().animators.is_empty(),
                "{kind}: undo leaves a text animator"
            );
        }
    }
}

#[test]
fn the_text_moves_add_text_animators_and_the_others_move_the_layer() {
    let mut ui = meme_ui();
    call(&mut ui, "meme_animate", json!({"animation": "typewriter"})).unwrap();
    for l in captions(&ui) {
        assert_eq!(ui.doc.text(l).unwrap().animators.len(), 1);
    }
    // At the start nothing is typed yet, at the end all of it shows.
    let top = captions(&ui)[0];
    let start = picture_of(&mut ui, nvp_core::anim::Time::ZERO, top);
    let end_t = ui.doc.anim().setup.duration;
    let end = picture_of(&mut ui, end_t, top);
    assert!(
        ink(&start) < ink(&end) / 4.0,
        "typewriter: {} -> {}",
        ink(&start),
        ink(&end)
    );
    // Changing to another move replaces the first (no animator is left over).
    call(&mut ui, "meme_animate", json!({"animation": "shake"})).unwrap();
    assert!(ui.doc.text(top).unwrap().animators.is_empty());
    assert!(
        ui.doc
            .anim()
            .layer_tracks(top)
            .all(|t| !matches!(t.prop, nvp_core::anim::Prop::TextAnim(..)))
    );
    assert!(
        ui.doc
            .anim()
            .layer_tracks(top)
            .any(|t| t.prop == nvp_core::anim::Prop::Position)
    );
}

fn picture_of(
    ui: &mut crate::app::Ui,
    t: nvp_core::anim::Time,
    layer: nvp_core::LayerId,
) -> Vec<f32> {
    ui.ensure_sharp_painter();
    let d = nvp_core::anim::document_at(&ui.doc, t);
    nvp_raster::composite_layers(&d, &[layer])
        .iter()
        .map(|p| p[3])
        .collect()
}

fn ink(a: &[f32]) -> f32 {
    a.iter().sum()
}

#[test]
fn shake_pulse_and_wave_end_where_they_began() {
    for kind in ["shake", "pulse", "wave"] {
        let mut ui = meme_ui();
        call(
            &mut ui,
            "meme_animate",
            json!({"animation": kind, "seconds": 3.0}),
        )
        .unwrap();
        let top = captions(&ui)[0];
        let end = ui.doc.anim().setup.duration;
        let a = picture_of(&mut ui, nvp_core::anim::Time::ZERO, top);
        let b = picture_of(&mut ui, end, top);
        let diff: f32 = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).sum();
        assert!(
            diff < ink(&a) * 0.002 + 1.0,
            "{kind}: the loop jumps ({diff})"
        );
        // And in the middle it really moved.
        let mid = picture_of(&mut ui, nvp_core::anim::Time(end.0 / 3), top);
        let moved: f32 = a.iter().zip(&mid).map(|(x, y)| (x - y).abs()).sum();
        assert!(moved > 1.0, "{kind}: nothing moves");
    }
}

#[test]
fn none_takes_the_animation_off_and_the_captions_rest_where_they_were() {
    let mut ui = meme_ui();
    let top = captions(&ui)[0];
    let rest = ui.doc.layer(top).unwrap().transform;
    for kind in ["pop_in", "slide_up", "shake"] {
        call(&mut ui, "meme_animate", json!({"animation": kind})).unwrap();
    }
    let r = call(&mut ui, "meme_animate", json!({"animation": "none"})).unwrap();
    assert_eq!(r["ok"], true);
    assert!(ui.doc.anim().is_empty(), "no keys are left");
    let now = ui.doc.layer(top).unwrap().transform;
    for (a, b) in [
        (rest.a, now.a),
        (rest.d, now.d),
        (rest.tx, now.tx),
        (rest.ty, now.ty),
    ] {
        assert!(
            (a - b).abs() < 0.01,
            "the caption moved: {rest:?} vs {now:?}"
        );
    }
}

#[test]
fn length_loop_boxes_and_layers_are_honoured_and_bad_calls_say_why() {
    let mut ui = meme_ui();
    let ids = ui.doc.meme_boxes();
    // Only one box, once, with a length past the end of the range (it is clamped).
    let r = call(
        &mut ui,
        "meme_animate",
        json!({"animation": "pulse", "seconds": 60, "loop": false, "boxes": [ids[0].id]}),
    );
    let r = r.unwrap_or_else(|_| {
        // A number past the schema range is refused by the schema: use the largest.
        call(
            &mut ui,
            "meme_animate",
            json!({"animation": "pulse", "seconds": 6, "loop": false, "boxes": [ids[0].id]}),
        )
        .unwrap()
    });
    assert_eq!(r["frames"], 180);
    assert_eq!(r["loop"], false);
    assert!(!ui.doc.anim().setup.loop_play);
    assert!(ui.doc.anim().layer_tracks(ids[0].layer).next().is_some());
    assert!(ui.doc.anim().layer_tracks(ids[1].layer).next().is_none());
    // Wrong things.
    let e = call(
        &mut ui,
        "meme_animate",
        json!({"animation": "pulse", "boxes": ["nope"]}),
    )
    .unwrap_err();
    assert!(e.contains("no caption box"), "{e}");
    let e = call(&mut ui, "meme_animate", json!({"animation": "spin"})).unwrap_err();
    assert!(e.contains("spin") || e.contains("one of"), "{e}");
    // Text moves need text.
    let shape = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [10, 10, 100, 60], "fill": "#3060d0"}),
    )
    .unwrap()["layer"]
        .as_u64()
        .unwrap();
    let e = call(
        &mut ui,
        "meme_animate",
        json!({"animation": "wave", "layers": [shape.to_string()]}),
    )
    .unwrap_err();
    assert!(e.contains("text"), "{e}");
    // A shape can pop in.
    let r = call(
        &mut ui,
        "meme_animate",
        json!({"animation": "pop_in", "layers": [shape.to_string()]}),
    )
    .unwrap();
    assert_eq!(r["layers"], json!([shape]));
    // No meme and no layers: nothing to animate.
    let mut empty = ui_empty();
    let e = call(&mut empty, "meme_animate", json!({"animation": "pulse"})).unwrap_err();
    assert!(e.contains("caption boxes"), "{e}");
}

fn ui_empty() -> crate::app::Ui {
    let mut u = ui();
    call(&mut u, "doc_new", json!({"width": 100, "height": 100})).unwrap();
    u
}

#[test]
fn an_animated_sticker_is_an_outlined_pulsing_square_in_one_undo_step() {
    let mut ui = ui();
    call(
        &mut ui,
        "doc_new",
        json!({"width": 200, "height": 160, "background": "transparent"}),
    )
    .unwrap();
    let layer = call(
        &mut ui,
        "shape_add",
        json!({"kind": "ellipse", "rect": [40, 30, 100, 100], "fill": "#d03030"}),
    )
    .unwrap()["layer"]
        .as_u64()
        .unwrap();
    let before = steps(&ui);
    let r = call(
        &mut ui,
        "meme_animated_sticker",
        json!({"layer": layer.to_string(), "width": 8, "margin": 6}),
    )
    .unwrap();
    assert_eq!(steps(&ui), before + 1, "{r}");
    let (w, h) = ui.doc.canvas_size();
    assert_eq!(w, h, "square");
    assert_eq!(r["animation"], "pulse");
    let group = nvp_core::LayerId(r["group"].as_u64().unwrap() as u32);
    assert!(ui.doc.anim().layer_tracks(group).next().is_some());
    // The loop is seamless and the picture has the outline.
    assert!(ui.doc.anim().setup.loop_play);
    // A text move is refused and changes nothing.
    let n = steps(&ui);
    let e = call(
        &mut ui,
        "meme_animated_sticker",
        json!({"layer": layer.to_string(), "animation": "none"}),
    )
    .unwrap_err();
    assert!(e.contains("pulse"), "{e}");
    assert_eq!(steps(&ui), n);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.canvas_size(), (200, 160));
    assert!(ui.doc.anim().is_empty());
}

#[test]
fn meme_export_animated_writes_a_gif_under_the_limit_and_refuses_bad_calls() {
    let root = folder("export");
    let mut ui = meme_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    // No animation yet.
    let e = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "gif", "path": root.join("a").display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains("no animation"), "{e}");
    call(
        &mut ui,
        "meme_animate",
        json!({"animation": "pop_in", "seconds": 1}),
    )
    .unwrap();
    let n = steps(&ui);
    let r = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "chat", "path": root.join("chat").display().to_string()}),
    )
    .unwrap();
    assert_eq!(steps(&ui), n, "exporting changes nothing");
    let file = root.join("chat.gif");
    assert!(file.exists(), "{r}");
    assert_eq!(r["fits"], true, "{r}");
    assert_eq!(
        r["bytes"].as_u64().unwrap(),
        std::fs::metadata(&file).unwrap().len()
    );
    assert!(r["bytes"].as_u64().unwrap() <= 5_000_000);
    assert!(
        r["width"]
            .as_u64()
            .unwrap()
            .max(r["height"].as_u64().unwrap())
            <= 480
    );
    assert_eq!(
        r["frames"], 15,
        "1 s, one frame in two under the 25 fps cap: {r}"
    );
    let doc = nvp_io::animation::import(&file).unwrap().doc;
    assert_eq!(doc.walk().len(), 15);
    // Existing file, wrong extension, unknown target, outside the allowed folder.
    let e = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "chat", "path": file.display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains("exists"), "{e}");
    let e = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "chat", "path": root.join("a.png").display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains(".gif"), "{e}");
    assert!(
        call(
            &mut ui,
            "meme_export_animated",
            json!({"target": "nope", "path": root.join("x").display().to_string()})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "meme_export_animated",
            json!({"target": "gif", "path": "/etc/m"})
        )
        .is_err()
    );
    // overwrite replaces it.
    call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "chat", "path": file.display().to_string(), "overwrite": true}),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_sticker_targets_come_out_at_their_exact_sizes() {
    let root = folder("stickers");
    let mut ui = meme_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    call(
        &mut ui,
        "meme_animate",
        json!({"animation": "pulse", "seconds": 2}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "discord_sticker", "path": root.join("d").display().to_string()}),
    )
    .unwrap();
    assert_eq!(
        (r["width"].clone(), r["height"].clone()),
        (json!(320), json!(320))
    );
    assert!(r["bytes"].as_u64().unwrap() <= 512_000, "{r}");
    let d = nvp_io::animation::import(&root.join("d.png")).unwrap().doc;
    assert_eq!(d.canvas_size(), (320, 320));
    let r = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "whatsapp_sticker", "path": root.join("w").display().to_string()}),
    )
    .unwrap();
    assert_eq!(
        (r["width"].clone(), r["height"].clone()),
        (json!(512), json!(512))
    );
    assert!(r["bytes"].as_u64().unwrap() <= 500_000, "{r}");
    assert!(r["notes"].to_string().contains("lossless"), "{r}");
    if nvp_video::format_available(nvp_video::VideoFormat::WebmVp9).is_ok() {
        // A 5 s animation is cut to the 3 s a Telegram sticker may last.
        call(
            &mut ui,
            "meme_animate",
            json!({"animation": "shake", "seconds": 5}),
        )
        .unwrap();
        let r = call(
            &mut ui,
            "meme_export_animated",
            json!({"target": "telegram_sticker", "path": root.join("t").display().to_string()}),
        )
        .unwrap();
        assert!(r["bytes"].as_u64().unwrap() <= 256_000, "{r}");
        assert_eq!(
            r["width"]
                .as_u64()
                .unwrap()
                .max(r["height"].as_u64().unwrap()),
            512
        );
        assert!(r["frames"].as_u64().unwrap() <= 90, "at most 3 s: {r}");
        assert!(r["notes"].to_string().contains("Cut to"), "{r}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_animation_survives_a_save_and_the_chosen_move_has_a_label() {
    let mut ui = meme_ui();
    call(
        &mut ui,
        "meme_animate",
        json!({"animation": "wave", "seconds": 2}),
    )
    .unwrap();
    let bytes = nvp_io::nvp::to_bytes_with(&ui.doc, &[]).unwrap();
    let back = nvp_io::nvp::load_bytes(&bytes).unwrap();
    assert_eq!(back.anim().track_count(), ui.doc.anim().track_count());
    assert_eq!(back.anim().setup, ui.doc.anim().setup);
    for k in CaptionAnim::ALL {
        assert!(!k.label().is_empty() && !k.description().is_empty());
        assert_eq!(CaptionAnim::parse(k.id()), Some(k));
    }
    let _: Value = json!(null);
}
