//! Data merge, document variables, preflight, imposition and packages, by command name.

use serde_json::json;

use super::tests::{call, id_of, ui_with_fonts};
use super::*;

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-pf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn merge_ui(root: &std::path::Path) -> Ui {
    let mut ui = ui_with_fonts();
    ui.settings.agents_dirs = vec![root.to_path_buf()];
    call(&mut ui, "doc_new", json!({"width": 300, "height": 120})).unwrap();
    ui
}

fn people(root: &std::path::Path) -> String {
    let p = root.join("people.csv");
    std::fs::write(
        &p,
        "Name,City\nAnn,Oslo\n\"Bo, Jr\",Bergen\nCy,Troms\u{f8}\n",
    )
    .unwrap();
    p.display().to_string()
}

fn text_of_active(ui: &Ui) -> String {
    ui.doc
        .walk()
        .into_iter()
        .find_map(|id| ui.doc.text(id).map(|t| t.text.clone()))
        .unwrap_or_default()
}

#[test]
fn a_csv_is_loaded_and_described() {
    let root = dir("load");
    let mut ui = merge_ui(&root);
    let r = call(&mut ui, "data_merge_load", json!({"path": people(&root)})).unwrap();
    assert_eq!(r["records"], 3);
    let info = call(&mut ui, "data_merge_info", json!({})).unwrap();
    assert_eq!(info["columns"], json!(["Name", "City"]));
    assert_eq!(info["listed"][1]["values"]["Name"], "Bo, Jr");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_record_is_previewed_in_a_new_tab_and_the_document_is_untouched() {
    let root = dir("preview");
    let mut ui = merge_ui(&root);
    call(
        &mut ui,
        "text_add",
        json!({"text": "Hello {Name} from {City} {Nope}", "x": 5, "y": 5}),
    )
    .unwrap();
    call(&mut ui, "data_merge_load", json!({"path": people(&root)})).unwrap();
    let tabs_before = ui.docs.len();
    let r = call(&mut ui, "data_merge_preview", json!({"record": 2})).unwrap();
    assert_eq!(text_of_active(&ui), "Hello Bo, Jr from Bergen {Nope}");
    assert!(
        r["notes"][0].as_str().unwrap().contains("Nope"),
        "unknown columns are reported: {r}"
    );
    assert_eq!(ui.docs.len(), tabs_before + 1);
    // The original tab still holds the placeholders.
    ui.switch_to(tabs_before - 1);
    assert_eq!(text_of_active(&ui), "Hello {Name} from {City} {Nope}");
    // A record that does not exist.
    let e = call(&mut ui, "data_merge_preview", json!({"record": 9})).unwrap_err();
    assert!(e.contains("no record"), "{e}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn one_pdf_per_record_and_one_multi_page_pdf() {
    let root = dir("export");
    let mut ui = merge_ui(&root);
    call(
        &mut ui,
        "text_add",
        json!({"text": "Dear {Name}", "x": 5, "y": 5}),
    )
    .unwrap();
    call(&mut ui, "data_merge_load", json!({"path": people(&root)})).unwrap();
    let out = root.join("out");
    let r = call(
        &mut ui,
        "data_merge_export",
        json!({"path": out.display().to_string(), "template": "{n}-{Name}"}),
    )
    .unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 3);
    let first = std::fs::read(out.join("1-Ann.pdf")).unwrap();
    assert!(first.starts_with(b"%PDF"));
    assert!(out.join("2-Bo, Jr.pdf").exists());
    // The same names again are refused unless overwriting.
    let again = call(
        &mut ui,
        "data_merge_export",
        json!({"path": out.display().to_string(), "template": "{n}-{Name}"}),
    );
    assert!(again.unwrap_err().contains("exists"));
    // One file for all records.
    let one = root.join("all.pdf");
    let r = call(
        &mut ui,
        "data_merge_export",
        json!({"path": one.display().to_string(), "single_pdf": true}),
    )
    .unwrap();
    assert_eq!(r["records"], 3);
    let bytes = std::fs::read(&one).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Count 3"), "three pages");
    // A range.
    let part = root.join("part");
    let r = call(
        &mut ui,
        "data_merge_export",
        json!({"path": part.display().to_string(), "first": 2, "last": 3, "format": "png"}),
    )
    .unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 2);
    assert!(part.join("2.png").exists() && part.join("3.png").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn file_names_from_the_data_cannot_leave_the_folder() {
    let root = dir("names");
    let mut ui = merge_ui(&root);
    let p = root.join("evil.csv");
    std::fs::write(&p, "Name\n../../escape\n/etc/passwd\n..\n").unwrap();
    call(
        &mut ui,
        "data_merge_load",
        json!({"path": p.display().to_string()}),
    )
    .unwrap();
    let out = root.join("out");
    let r = call(
        &mut ui,
        "data_merge_export",
        json!({"path": out.display().to_string(), "template": "{Name}"}),
    )
    .unwrap();
    for f in r["files"].as_array().unwrap() {
        let path = std::path::PathBuf::from(f.as_str().unwrap());
        assert_eq!(path.parent().unwrap(), out.canonicalize().unwrap());
    }
    assert!(!root.join("escape.pdf").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn picture_frames_named_after_a_column_get_the_picture_of_the_record() {
    let root = dir("pics");
    let mut ui = merge_ui(&root);
    for (name, rgba) in [
        ("red.png", [255u8, 0, 0, 255]),
        ("blue.png", [0, 0, 255, 255]),
    ] {
        let img = nvp_io::Rgba8Image {
            width: 4,
            height: 4,
            data: rgba.iter().copied().cycle().take(64).collect(),
            source_profile: None,
        };
        std::fs::write(root.join(name), nvp_io::encode_png(&img).unwrap()).unwrap();
    }
    let csv = root.join("pics.csv");
    std::fs::write(
        &csv,
        "Photo\nred.png\nblue.png\n../outside.png\nmissing.png\nnotes.txt\n",
    )
    .unwrap();
    let f = call(&mut ui, "frame_add", json!({"rect": [0, 0, 60, 60]})).unwrap();
    let fid = id_of(&f, "layer");
    call(
        &mut ui,
        "layer_rename",
        json!({"layer": fid, "name": "{Photo}"}),
    )
    .unwrap();
    call(
        &mut ui,
        "data_merge_load",
        json!({"path": csv.display().to_string()}),
    )
    .unwrap();

    let out = root.join("png");
    let r = call(
        &mut ui,
        "data_merge_export",
        json!({"path": out.display().to_string(), "format": "png"}),
    )
    .unwrap();
    let px = |n: &str| {
        let img = nvp_io::read_image(&out.join(n)).unwrap();
        let i = (30 * img.width as usize + 30) * 4;
        [img.data[i], img.data[i + 1], img.data[i + 2]]
    };
    assert_eq!(px("1.png"), [255, 0, 0], "record 1 shows the red picture");
    assert_eq!(px("2.png"), [0, 0, 255], "record 2 shows the blue picture");
    let notes = r["notes"].to_string();
    assert!(
        notes.contains("outside"),
        "a path with .. is refused: {notes}"
    );
    assert!(
        notes.contains("Cannot reach") || notes.contains("missing"),
        "{notes}"
    );
    assert!(notes.contains("not a picture file"), "{notes}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn pictures_outside_the_allowed_folders_are_not_read() {
    let root = dir("allowed");
    let other = dir("allowed-other");
    let mut ui = merge_ui(&root);
    let img = nvp_io::Rgba8Image {
        width: 2,
        height: 2,
        data: vec![255; 16],
        source_profile: None,
    };
    let secret = other.join("secret.png");
    std::fs::write(&secret, nvp_io::encode_png(&img).unwrap()).unwrap();
    let csv = root.join("a.csv");
    std::fs::write(&csv, format!("Photo\n{}\n", secret.display())).unwrap();
    let f = call(&mut ui, "frame_add", json!({"rect": [0, 0, 20, 20]})).unwrap();
    call(
        &mut ui,
        "layer_rename",
        json!({"layer": id_of(&f, "layer"), "name": "{Photo}"}),
    )
    .unwrap();
    call(
        &mut ui,
        "data_merge_load",
        json!({"path": csv.display().to_string()}),
    )
    .unwrap();
    let r = call(&mut ui, "data_merge_preview", json!({"record": 1})).unwrap();
    assert!(
        r["notes"].to_string().contains("outside the folders"),
        "{r}"
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn document_variables_show_in_text_survive_a_save_and_undo() {
    let root = dir("vars");
    let mut ui = merge_ui(&root);
    call(
        &mut ui,
        "text_add",
        json!({"text": "(c) {var:Company} {var:Gone}", "x": 5, "y": 5}),
    )
    .unwrap();
    call(
        &mut ui,
        "doc_variable_set",
        json!({"name": "Company", "value": "Acme"}),
    )
    .unwrap();
    let list = call(&mut ui, "doc_variable_list", json!({})).unwrap();
    assert_eq!(list["variables"][0]["value"], "Acme");
    let id = ui
        .doc
        .walk()
        .into_iter()
        .find(|&i| ui.doc.text(i).is_some())
        .unwrap();
    let shown = ui.doc.rendered_text(id, ui.doc.text(id).unwrap());
    assert_eq!(shown.text, "(c) Acme ?", "an unset variable shows ?");
    // Saved and loaded.
    let file = root.join("v.nvp");
    nvp_io::nvp::save(&file, &ui.doc).unwrap();
    let back = nvp_io::nvp::load(&file).unwrap();
    assert_eq!(
        back.info().vars.get("Company").map(String::as_str),
        Some("Acme")
    );
    // Hostile names and values are cleaned; undo restores.
    call(
        &mut ui,
        "doc_variable_set",
        json!({"name": "a{b}\nc", "value": "x\ny\u{0}z"}),
    )
    .unwrap();
    assert!(ui.doc.info().vars.contains_key("abc"));
    assert_eq!(ui.doc.info().vars["abc"], "x yz");
    assert!(
        call(
            &mut ui,
            "doc_variable_set",
            json!({"name": "{}", "value": "x"})
        )
        .is_err()
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(!ui.doc.info().vars.contains_key("abc"));
    call(&mut ui, "doc_variable_delete", json!({"name": "Company"})).unwrap();
    assert!(ui.doc.info().vars.is_empty());
    assert!(call(&mut ui, "doc_variable_delete", json!({"name": "Company"})).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn preflight_finds_the_usual_problems_with_the_layer_to_select() {
    let root = dir("flight");
    let mut ui = merge_ui(&root);
    let t = call(&mut ui, "text_add", json!({"text": "Hi {Gone}"})).unwrap();
    let tid = t["layer"].as_u64().unwrap();
    {
        let id = nvp_core::LayerId(tid as u32);
        let (frame, mut data) = ui.doc.text_part(id).unwrap();
        data.family = "Missing Font Family".into();
        ui.doc.put_text_part(id, Some((frame, data))).unwrap();
    }
    let f = call(&mut ui, "frame_add", json!({"rect": [0, 60, 40, 40]})).unwrap();
    let r = call(
        &mut ui,
        "doc_preflight",
        json!({"pdf_colour": "cmyk", "pdf_standard": "x4"}),
    )
    .unwrap();
    assert_eq!(r["ok"], false, "X-4 without a profile is an error: {r}");
    let kinds: Vec<String> = r["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap().to_string())
        .collect();
    for want in ["missing_font", "empty_frame", "no_bleed", "rgb", "setup"] {
        assert!(kinds.iter().any(|k| k == want), "{want} in {kinds:?}");
    }
    let font = r["issues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "missing_font")
        .unwrap();
    assert_eq!(font["layer"].as_u64(), Some(tid));
    let empty = r["issues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "empty_frame")
        .unwrap();
    assert_eq!(empty["layer"].to_string(), id_of(&f, "layer"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_overset_text_frame_is_found() {
    let root = dir("overset");
    let mut ui = merge_ui(&root);
    let t = call(
        &mut ui,
        "text_add",
        json!({"text": "word word word word word word word word word word word word word word"}),
    )
    .unwrap();
    let id = nvp_core::LayerId(t["layer"].as_u64().unwrap() as u32);
    // A small fixed frame.
    let (mut frame, data) = ui.doc.text_part(id).unwrap();
    frame.auto_size = false;
    frame.width = 40.0;
    frame.height = 20.0;
    ui.doc.put_text_part(id, Some((frame, data))).unwrap();
    let r = call(&mut ui, "doc_preflight", json!({})).unwrap();
    assert!(
        r["issues"].to_string().contains("overset"),
        "{}",
        r["issues"]
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn four_pages(ui: &mut Ui) {
    // The first one also turns the canvas into page 1.
    for _ in 0..3 {
        ui.add_artboard(200, 100);
    }
}

#[test]
fn a_booklet_and_two_up_are_written_as_sheets() {
    let root = dir("impose");
    let mut ui = merge_ui(&root);
    four_pages(&mut ui);
    for (kind, sheets) in [("booklet", 2), ("two_up", 2), ("spreads", 3), ("none", 4)] {
        let p = root.join(format!("{kind}.pdf"));
        call(
            &mut ui,
            "file_export",
            json!({"path": p.display().to_string(), "pdf_impose": kind, "pdf_impose_gap": 6}),
        )
        .unwrap();
        let bytes = std::fs::read(&p).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains(&format!("/Count {sheets}")),
            "{kind}: expected {sheets} sheets"
        );
        if kind != "none" {
            // The sheet is two pages wide: 2 x 150 pt (200 px at 96 dpi) + the gap.
            assert!(
                text.contains("/Subtype /Form"),
                "{kind}: pages written as forms"
            );
        }
    }
    // A booklet of 5 pages pads to 8 (two sheets, four sides).
    ui.add_artboard(200, 100);
    let p = root.join("five.pdf");
    call(
        &mut ui,
        "file_export",
        json!({"path": p.display().to_string(), "pdf_impose": "booklet"}),
    )
    .unwrap();
    let text = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
    assert!(
        text.contains("/Count 4"),
        "five pages: two sheets, four sides"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_package_holds_the_document_the_copyable_fonts_the_data_and_a_report() {
    let root = dir("package");
    let mut ui = merge_ui(&root);
    call(
        &mut ui,
        "text_add",
        json!({"text": "Hello {Name}", "x": 5, "y": 5}),
    )
    .unwrap();
    call(&mut ui, "data_merge_load", json!({"path": people(&root)})).unwrap();
    let out = root.join("pkg");
    let r = call(
        &mut ui,
        "package_create",
        json!({"path": out.display().to_string()}),
    )
    .unwrap();
    let files: Vec<String> = r["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(files.iter().any(|f| f.ends_with(".nvp")), "{files:?}");
    assert!(
        files.iter().any(|f| f.starts_with("Fonts/DejaVu")),
        "{files:?}"
    );
    assert!(files.contains(&"Links/people.csv".to_string()), "{files:?}");
    assert!(r["report"].as_str().unwrap().contains("Fonts used"));
    let folder = std::path::PathBuf::from(r["written"].as_str().unwrap());
    assert!(folder.join("Package report.txt").exists());
    assert!(folder.join("Links/people.csv").exists());
    // The packaged document opens.
    let nvp = files.iter().find(|f| f.ends_with(".nvp")).unwrap();
    nvp_io::nvp::load(&folder.join(nvp)).unwrap();
    // As a zip.
    let z = call(
        &mut ui,
        "package_create",
        json!({"path": out.display().to_string(), "zip": true}),
    )
    .unwrap();
    let zp = std::path::PathBuf::from(z["written"].as_str().unwrap());
    let zf = zip::ZipArchive::new(std::fs::File::open(&zp).unwrap()).unwrap();
    assert!(zf.file_names().any(|n| n == "Package report.txt"));
    // Outside the allowed folders: refused.
    let e = call(&mut ui, "package_create", json!({"path": "/proc/nvp-nope"})).unwrap_err();
    assert!(!e.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "timing: cargo test --release -p nvp-ui pubflow_tests::merge_of_a_thousand -- --ignored --nocapture"]
fn merge_of_a_thousand_records_is_timed() {
    let root = dir("perf");
    let mut ui = merge_ui(&root);
    call(
        &mut ui,
        "text_add",
        json!({"text": "Dear {Name} of {City}", "x": 5, "y": 5}),
    )
    .unwrap();
    let csv = root.join("big.csv");
    let mut data = String::from("Name,City\n");
    for i in 0..1000 {
        data.push_str(&format!("Person {i},Town {}\n", i % 37));
    }
    std::fs::write(&csv, data).unwrap();
    let t = std::time::Instant::now();
    call(
        &mut ui,
        "data_merge_load",
        json!({"path": csv.display().to_string()}),
    )
    .unwrap();
    let load = t.elapsed();
    let one = root.join("one.pdf");
    let t = std::time::Instant::now();
    let r = call(
        &mut ui,
        "data_merge_export",
        json!({"path": one.display().to_string(), "single_pdf": true}),
    )
    .unwrap();
    let single = t.elapsed();
    let many = root.join("many");
    let t = std::time::Instant::now();
    call(
        &mut ui,
        "data_merge_export",
        json!({"path": many.display().to_string()}),
    )
    .unwrap();
    let each = t.elapsed();
    eprintln!(
        "1000 records: load {load:?}, one multi-page PDF {single:?} ({} bytes), 1000 PDFs {each:?}",
        std::fs::metadata(&one).unwrap().len()
    );
    assert_eq!(r["records"], 1000);
    let _ = std::fs::remove_dir_all(&root);
}
