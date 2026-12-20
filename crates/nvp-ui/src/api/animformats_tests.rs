//! Animated GIF/APNG/WebP, JPEG XL and AVIF through the agent API and File > Open.

use serde_json::json;

use super::tests::{call, id_of, ui};

fn folder(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-anim-api-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// A new document of three frames: red, green and blue squares on transparent layers.
fn three_frames(ui: &mut crate::app::Ui) {
    call(
        ui,
        "doc_new",
        json!({"width": 24, "height": 16, "background": "transparent"}),
    )
    .unwrap();
    for (i, c) in ["#ff0000", "#00ff00", "#0000ff"].iter().enumerate() {
        let r = call(
            ui,
            "layer_add_pixel",
            json!({"name": format!("Frame {} ({} ms)", i + 1, 50 + 30 * i)}),
        )
        .unwrap();
        let id = id_of(&r, "layer");
        call(
            ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [2 + 4 * i, 2, 6, 6], "color": c}),
        )
        .unwrap();
    }
}

#[test]
fn layers_go_out_as_a_gif_and_an_apng_and_come_back_as_frames() {
    for ext in ["gif", "png"] {
        let mut ui = ui();
        let root = folder(ext);
        ui.settings.agents_dirs = vec![root.clone()];
        three_frames(&mut ui);
        let file = root.join(format!("walk.{ext}")).display().to_string();
        let r = call(
            &mut ui,
            "file_export",
            json!({"path": file, "animation": true, "frame_delay": 70, "loops": 2}),
        )
        .unwrap();
        assert!(r["message"].as_str().unwrap().contains("3 frames"), "{r}");
        let opened = call(&mut ui, "file_open", json!({"path": file})).unwrap();
        assert_eq!(opened["canvas"], json!([24, 16]), "{opened}");
        let d = call(&mut ui, "doc_describe", json!({})).unwrap();
        let layers = d["layers_bottom_first"].as_array().unwrap();
        assert_eq!(layers.len(), 3, "{d}");
        for (i, l) in layers.iter().enumerate() {
            let name = l["name"].as_str().unwrap();
            assert_eq!(
                nvp_io::animation::delay_in_name(name),
                Some(50 + 30 * i as u32),
                "{name}"
            );
        }
        // The top frame (blue) shows; the red square of the bottom frame is under it.
        let px = call(&mut ui, "pixel_sample", json!({"x": 11, "y": 4})).unwrap();
        assert_eq!(px["hex"], "#0000ffff", "{ext}: {px}");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn animations_need_a_gif_or_png_name_and_frames() {
    let mut ui = ui();
    let root = folder("refuse");
    ui.settings.agents_dirs = vec![root.clone()];
    three_frames(&mut ui);
    let jpg = root.join("a.jpg").display().to_string();
    assert!(
        call(
            &mut ui,
            "file_export",
            json!({"path": jpg, "animation": true})
        )
        .is_err()
    );
    call(
        &mut ui,
        "doc_new",
        json!({"width": 8, "height": 8, "background": "transparent"}),
    )
    .unwrap();
    let gif = root.join("empty.gif").display().to_string();
    let e = call(
        &mut ui,
        "file_export",
        json!({"path": gif, "animation": true}),
    )
    .unwrap_err();
    assert!(e.contains("no visible layers"), "{e}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn still_gif_avif_and_jpeg_xl_are_written_and_jxl_opens_again() {
    let mut ui = ui();
    let root = folder("still");
    ui.settings.agents_dirs = vec![root.clone()];
    three_frames(&mut ui);
    for ext in ["gif", "avif", "jxl"] {
        let file = root.join(format!("still.{ext}"));
        call(
            &mut ui,
            "file_export",
            json!({"path": file.display().to_string(), "quality": 80}),
        )
        .unwrap_or_else(|e| panic!("{ext}: {e}"));
        let head = std::fs::read(&file).unwrap();
        match ext {
            "gif" => assert!(head.starts_with(b"GIF89a")),
            "avif" => assert_eq!(&head[4..12], b"ftypavif"),
            _ => assert!(nvp_io::jxl::is_jxl(&head)),
        }
    }
    let jxl = root.join("still.jxl").display().to_string();
    call(&mut ui, "file_open", json!({"path": jxl})).unwrap();
    // JPEG XL is lossless: the blue square on transparency comes back exactly.
    let px = call(&mut ui, "pixel_sample", json!({"x": 11, "y": 4})).unwrap();
    assert_eq!(px["hex"], "#0000ffff", "{px}");
    let px = call(&mut ui, "pixel_sample", json!({"x": 20, "y": 14})).unwrap();
    assert_eq!(px["hex"], "#00000000", "{px}");
    // AVIF is written only: opening says so instead of failing in the decoder.
    let avif = root.join("still.avif").display().to_string();
    let e = call(&mut ui, "file_open", json!({"path": avif})).unwrap_err();
    assert!(e.contains("AVIF"), "{e}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_still_png_still_opens_as_a_picture_not_as_frames() {
    let mut ui = ui();
    let root = folder("stillpng");
    ui.settings.agents_dirs = vec![root.clone()];
    three_frames(&mut ui);
    let file = root.join("flat.png").display().to_string();
    call(&mut ui, "file_export", json!({"path": file})).unwrap();
    call(&mut ui, "file_open", json!({"path": file})).unwrap();
    let d = call(&mut ui, "doc_describe", json!({})).unwrap();
    assert_eq!(d["layers_bottom_first"].as_array().unwrap().len(), 1, "{d}");
    let _ = std::fs::remove_dir_all(root);
}
