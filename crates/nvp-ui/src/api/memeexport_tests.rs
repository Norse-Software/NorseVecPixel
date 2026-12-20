//! The meme sharing commands, called by name.

use serde_json::json;

use super::tests::{call, id_of, ui};

fn fonts_ui() -> crate::app::Ui {
    let mut ui = ui();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    ui
}

fn folder(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-meme-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn picture(ui: &mut crate::app::Ui) {
    call(ui, "doc_new", json!({"width": 640, "height": 480})).unwrap();
    call(
        ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [40, 40, 300, 200], "fill": "#d03030"}),
    )
    .unwrap();
}

fn dims(path: &std::path::Path) -> (u32, u32) {
    let r = nvp_io::decode_image_bytes(&std::fs::read(path).unwrap(), 100_000_000).unwrap();
    (r.width, r.height)
}

fn first_layer(ui: &mut crate::app::Ui) -> String {
    id_of(
        &call(ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    )
}

#[test]
fn meme_targets_lists_every_target_with_its_limits() {
    let mut ui = ui();
    let r = call(&mut ui, "meme_targets", json!({})).unwrap();
    let list = r["targets"].as_array().unwrap();
    assert_eq!(list.len(), crate::memeshare::TARGETS.len());
    let wa = list.iter().find(|t| t["id"] == "whatsapp_sticker").unwrap();
    assert_eq!(wa["byte_limit"], 100_000);
    assert!(wa["note"].as_str().unwrap().contains("WebP"));
    assert_eq!(
        list.iter().find(|t| t["id"] == "chat").unwrap()["confirmed"],
        false
    );
}

#[test]
fn meme_export_writes_the_sticker_to_its_exact_size_and_refuses_bad_calls() {
    let root = folder("export");
    let mut ui = ui();
    ui.settings.agents_dirs = vec![root.clone()];
    picture(&mut ui);
    let steps = ui.history.labels().count();
    let out = root.join("sticker");
    let r = call(
        &mut ui,
        "meme_export",
        json!({"target": "discord_sticker", "path": out.display().to_string()}),
    )
    .unwrap();
    assert_eq!(
        (r["width"].clone(), r["height"].clone()),
        (json!(320), json!(320))
    );
    assert_eq!(r["fits"], true);
    let file = root.join("sticker.png");
    assert_eq!(dims(&file), (320, 320));
    assert!(std::fs::metadata(&file).unwrap().len() <= 512_000);
    assert_eq!(
        ui.history.labels().count(),
        steps,
        "exporting changes nothing"
    );
    // Existing file, wrong extension, unknown target, path outside the allowed folder.
    let e = call(
        &mut ui,
        "meme_export",
        json!({"target": "discord_sticker", "path": file.display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains("exists"), "{e}");
    let e = call(
        &mut ui,
        "meme_export",
        json!({"target": "chat", "path": root.join("a.png").display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains(".jpg"), "{e}");
    assert!(
        call(
            &mut ui,
            "meme_export",
            json!({"target": "nope", "path": "/x"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "meme_export",
            json!({"target": "chat", "path": "/etc/meme.jpg"})
        )
        .is_err()
    );
    // The WhatsApp stand-in is a 512 square PNG under 100 KB and says it is not WebP.
    let r = call(
        &mut ui,
        "meme_export",
        json!({"target": "whatsapp_sticker", "path": root.join("w").display().to_string(), "deep_fry": 4}),
    )
    .unwrap();
    assert!(
        r["bytes"].as_u64().unwrap() <= 100_000 && r["fits"] == true,
        "{r}"
    );
    assert!(r["notes"].to_string().contains("WebP"));
    assert_eq!(dims(&root.join("w.png")), (512, 512));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn meme_batch_fills_the_captions_row_by_row_and_leaves_the_document_as_it_was() {
    let root = folder("batch");
    let mut ui = fonts_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    picture(&mut ui);
    let top = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": "TOP", "x": 20, "y": 20, "font": "DejaVu Sans", "size": 40, "color": "#ffffff"}),
        )
        .unwrap(),
        "layer",
    );
    let bottom = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": "BOTTOM", "x": 20, "y": 400, "font": "DejaVu Sans", "size": 40, "color": "#ffffff"}),
        )
        .unwrap(),
        "layer",
    );
    let steps = ui.history.labels().count();
    let top_id = nvp_core::LayerId(top.parse().unwrap());
    let text_before = ui.doc.text(top_id).unwrap().text.clone();
    let r = call(
        &mut ui,
        "meme_batch",
        json!({"target": "telegram_sticker", "folder": root.display().to_string(),
               "layers": [top.clone(), bottom.clone()],
               "rows": ["[\"one\", \"two\"]", "just top", "[\"a very long first caption\"]"],
               "prefix": "m"}),
    )
    .unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    for (i, f) in files.iter().enumerate() {
        let p = std::path::PathBuf::from(f["path"].as_str().unwrap());
        assert!(p.ends_with(format!("m-{:03}.png", i + 1)), "{p:?}");
        assert_eq!(dims(&p), (512, 384));
    }
    // The rows differ, and the document is as it was.
    let a = std::fs::read(root.join("m-001.png")).unwrap();
    let b = std::fs::read(root.join("m-002.png")).unwrap();
    assert_ne!(a, b);
    assert_eq!(ui.history.labels().count(), steps);
    assert_eq!(ui.doc.text(top_id).unwrap().text, text_before);
    // Errors: too many texts in a row, a layer that is not text, files that exist, an open
    // transaction.
    let e = call(
        &mut ui,
        "meme_batch",
        json!({"target": "original", "folder": root.display().to_string(), "layers": [top.clone()],
               "rows": ["[\"a\",\"b\"]"]}),
    )
    .unwrap_err();
    assert!(e.contains("only 1 layers"), "{e}");
    let bg = first_layer(&mut ui);
    let e = call(
        &mut ui,
        "meme_batch",
        json!({"target": "original", "folder": root.display().to_string(), "layers": [bg], "rows": ["x"]}),
    )
    .unwrap_err();
    assert!(e.contains("not a text layer"), "{e}");
    let e = call(
        &mut ui,
        "meme_batch",
        json!({"target": "telegram_sticker", "folder": root.display().to_string(),
               "layers": [top.clone()], "rows": ["x"], "prefix": "m"}),
    )
    .unwrap_err();
    assert!(e.contains("exists"), "{e}");
    call(&mut ui, "tx_begin", json!({"label": "t"})).unwrap();
    let e = call(
        &mut ui,
        "meme_batch",
        json!({"target": "original", "folder": root.display().to_string(),
               "layers": [top], "rows": ["x"], "prefix": "z"}),
    )
    .unwrap_err();
    assert!(e.contains("transaction"), "{e}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn meme_deep_fry_changes_the_layer_in_one_undo_step() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 64, "height": 48})).unwrap();
    let bg = first_layer(&mut ui);
    for i in 0..8 {
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": bg, "rect": [i * 8, 0, 8, 48],
                   "color": format!("#{:02x}{:02x}{:02x}", i * 30, 255 - i * 25, 90 + i * 10)}),
        )
        .unwrap();
    }
    let sample = |ui: &mut crate::app::Ui| {
        (0..8)
            .map(|i| {
                call(ui, "pixel_sample", json!({"x": i * 8 + 3, "y": 20})).unwrap()["hex"]
                    .to_string()
            })
            .collect::<Vec<_>>()
    };
    let before = sample(&mut ui);
    let steps = ui.history.labels().count();
    call(
        &mut ui,
        "meme_deep_fry",
        json!({"layer": bg, "strength": 8}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert_ne!(before, sample(&mut ui));
    ui.undo();
    assert_eq!(before, sample(&mut ui));
    assert!(
        call(
            &mut ui,
            "meme_deep_fry",
            json!({"layer": bg, "strength": 11})
        )
        .is_err()
    );
}
