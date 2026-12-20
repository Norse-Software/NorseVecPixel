//! The template and Lottie commands, called by name.

use serde_json::json;

use super::tests::{call, ui};

fn fonts_ui() -> crate::app::Ui {
    let mut ui = ui();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    ui
}

fn folder(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-tplapi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn template_list_filters_by_category_and_words() {
    let mut ui = fonts_ui();
    let all = call(&mut ui, "template_list", json!({})).unwrap();
    let n = all["templates"].as_array().unwrap().len();
    assert!(n >= 12, "{n}");
    assert!(all["open"].is_null());
    let lower = call(
        &mut ui,
        "template_list",
        json!({"category": "lower-thirds"}),
    )
    .unwrap();
    let lower = lower["templates"].as_array().unwrap();
    assert!(!lower.is_empty() && lower.iter().all(|t| t["category"] == "lower-thirds"));
    let logo = call(&mut ui, "template_list", json!({"search": "logo"})).unwrap();
    assert!(logo["templates"].as_array().unwrap().len() >= 2);
    let first = &all["templates"][0];
    assert_eq!(first["source"], "builtin");
    assert!(
        first["params"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["kind"] == "duration")
    );
    let err = call(&mut ui, "template_list", json!({"category": "jokes"})).unwrap_err();
    assert!(err.contains("unknown category"), "{err}");
}

#[test]
fn template_apply_set_param_and_save_work_by_name() {
    let root = folder("apply");
    let mut ui = fonts_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    let r = call(
        &mut ui,
        "template_apply",
        json!({"template": "clean-title", "values": ["title=Launch day", "accent=#3366ff", "length=6"]}),
    )
    .unwrap();
    let params = r["open"]["params"].as_array().unwrap();
    let get = |id: &str| params.iter().find(|p| p["id"] == id).unwrap()["value"].clone();
    assert_eq!(get("title"), "Launch day");
    assert_eq!(get("accent"), "#3366ff");
    assert_eq!(get("length"), 6.0);

    let steps = ui.history.len();
    let r = call(
        &mut ui,
        "template_set_param",
        json!({"param": "subtitle", "value": "Join us"}),
    )
    .unwrap();
    assert_eq!(r["value"], "Join us");
    assert_eq!(ui.history.len(), steps + 1);
    assert!(ui.history.labels().last().unwrap().starts_with("Agent"));

    for bad in [
        json!({"param": "nope", "value": "x"}),
        json!({"param": "accent", "value": "not a colour"}),
        json!({"param": "length", "value": "-"}),
    ] {
        assert!(call(&mut ui, "template_set_param", bad).is_err());
    }
    assert!(call(&mut ui, "template_apply", json!({"template": "missing"})).is_err());
    assert!(
        call(
            &mut ui,
            "template_apply",
            json!({"template": "clean-title", "values": ["no equals sign"]})
        )
        .is_err()
    );

    let path = root.join("mine.nvp");
    let r = call(
        &mut ui,
        "template_save",
        json!({"name": "Launch", "path": path.display().to_string()}),
    )
    .unwrap();
    assert_eq!(r["manifest"]["id"], "launch");
    assert!(path.exists());
    assert!(
        call(
            &mut ui,
            "template_save",
            json!({"path": path.display().to_string()})
        )
        .is_err(),
        "no overwrite"
    );
    let outside = std::env::temp_dir().join("nvp-outside-template.nvp");
    assert!(
        call(
            &mut ui,
            "template_save",
            json!({"path": outside.display().to_string()})
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_picture_setting_reads_a_file_from_an_allowed_folder() {
    let root = folder("picture");
    let mut ui = fonts_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    let png = root.join("logo.png");
    let img = nvp_io::Rgba8Image {
        width: 32,
        height: 32,
        data: [0u8, 120, 255, 255].repeat(32 * 32),
        source_profile: None,
    };
    std::fs::write(&png, nvp_io::encode_png(&img).unwrap()).unwrap();
    call(
        &mut ui,
        "template_apply",
        json!({"template": "logo-pop", "values": [format!("logo={}", png.display())]}),
    )
    .unwrap();
    let m = ui.doc.template().unwrap().clone();
    let frame = m.param("logo").unwrap().targets[0].layer;
    assert_eq!(
        ui.doc
            .imageframe(frame)
            .unwrap()
            .picture
            .as_ref()
            .unwrap()
            .width(),
        32
    );
    let err = call(
        &mut ui,
        "template_set_param",
        json!({"param": "logo", "value": "/etc/hostname"}),
    )
    .unwrap_err();
    assert!(!err.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn lottie_export_and_import_work_by_name() {
    let root = folder("lottie");
    let mut ui = fonts_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    call(
        &mut ui,
        "template_apply",
        json!({"template": "bar-lower-third"}),
    )
    .unwrap();
    let keys = ui.doc.anim().key_count();
    let path = root.join("third.json");
    let r = call(
        &mut ui,
        "lottie_export",
        json!({"path": path.display().to_string()}),
    )
    .unwrap();
    assert_eq!(r["ok"], true);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with('{') && text.contains("\"layers\""));
    assert!(
        call(
            &mut ui,
            "lottie_export",
            json!({"path": path.display().to_string()})
        )
        .is_err(),
        "no overwrite"
    );
    assert!(
        call(
            &mut ui,
            "lottie_export",
            json!({"path": root.join("x.txt").display().to_string()})
        )
        .is_err()
    );
    let r = call(
        &mut ui,
        "lottie_import",
        json!({"path": path.display().to_string()}),
    )
    .unwrap();
    assert!(r["layers"].as_u64().unwrap() >= 4);
    assert_eq!(r["seconds"], 5.0);
    assert!(r["keys"].as_u64().unwrap() as usize >= keys - 2, "{r}");
    std::fs::write(root.join("junk.json"), b"{\"w\":").unwrap();
    assert!(
        call(
            &mut ui,
            "lottie_import",
            json!({"path": root.join("junk.json").display().to_string()})
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}
