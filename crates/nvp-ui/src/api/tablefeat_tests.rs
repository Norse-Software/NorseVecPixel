//! Table styles, sorting, formulas and splitting, through the registry commands by name.

use serde_json::json;

use super::tests::{call, id_of, ui};
use super::*;

fn ui_with_fonts() -> Ui {
    let mut ui = ui();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    call(&mut ui, "doc_new", json!({"width": 1200, "height": 900})).unwrap();
    ui
}

/// A table with a header and `n` body rows: item names and numbers.
fn sample(ui: &mut Ui, n: usize) -> String {
    let mut text = String::from("Item\tQty\n");
    for i in 0..n {
        text.push_str(&format!("item {}\t{}\n", (i * 7) % n, (i * 13) % 50));
    }
    let t = id_of(
        &call(
            ui,
            "table_add",
            json!({"rect": [20, 20, 300, 100], "text": text}),
        )
        .unwrap(),
        "layer",
    );
    call(ui, "table_set", json!({"layer": t, "header_rows": 1})).unwrap();
    t
}

fn cells(ui: &mut Ui, t: &str) -> Vec<Vec<String>> {
    let d = call(ui, "table_describe", json!({"layer": t})).unwrap();
    d["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            r.as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        })
        .collect()
}

#[test]
fn table_styles_are_saved_listed_applied_and_undone_by_name() {
    let mut ui = ui_with_fonts();
    let a = sample(&mut ui, 4);
    call(
        &mut ui,
        "table_set",
        json!({"layer": a, "border_width": 5, "header_fill": "#112233", "band_fill": "#ddeeff", "padding": 14}),
    )
    .unwrap();
    call(
        &mut ui,
        "table_set_cell",
        json!({"layer": a, "row": 0, "column": 0, "bold": true, "color": "#ffffff"}),
    )
    .unwrap();
    let saved = call(
        &mut ui,
        "table_style_save",
        json!({"layer": a, "name": "Report"}),
    )
    .unwrap();
    let sid = id_of(&saved, "style");
    let list = call(&mut ui, "table_style_list", json!({})).unwrap();
    assert_eq!(list["styles"][0]["name"], "Report");

    let b = sample(&mut ui, 3);
    let steps = ui.history.labels().count();
    // By id and by name.
    call(
        &mut ui,
        "table_style_apply",
        json!({"layer": b, "style": "Report"}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    let t = ui.doc.table(nvp_core::LayerId(b.parse().unwrap())).unwrap();
    assert_eq!(t.border_width, 5.0);
    assert_eq!(t.padding, 14.0);
    assert_eq!(t.header_fill, Some([0x11, 0x22, 0x33, 255]));
    assert!(t.cell(0, 0).unwrap().text.bold);
    assert!(!t.cell(1, 0).unwrap().text.bold);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(
        ui.doc
            .table(nvp_core::LayerId(b.parse().unwrap()))
            .unwrap()
            .border_width,
        2.0
    );
    call(
        &mut ui,
        "table_style_apply",
        json!({"layer": b, "style": sid}),
    )
    .unwrap();

    // Errors name the problem.
    assert!(
        call(
            &mut ui,
            "table_style_apply",
            json!({"layer": b, "style": "nope"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "table_style_apply",
            json!({"layer": "0", "style": sid})
        )
        .is_err()
    );
    assert!(call(&mut ui, "table_style_delete", json!({"style": "nope"})).is_err());

    // The style survives a save and load.
    let dir = std::env::temp_dir().join(format!("nvp-tstyle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.nvp");
    nvp_io::nvp::save(&path, &ui.doc).unwrap();
    let back = nvp_io::nvp::load(&path).unwrap();
    assert_eq!(back.styles().tables, ui.doc.styles().tables);
    let _ = std::fs::remove_dir_all(&dir);

    call(&mut ui, "table_style_delete", json!({"style": "Report"})).unwrap();
    assert!(
        call(&mut ui, "table_style_list", json!({})).unwrap()["styles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(
        call(&mut ui, "table_style_list", json!({})).unwrap()["styles"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn sorting_is_one_undo_step_keeps_the_header_and_refuses_bad_input() {
    let mut ui = ui_with_fonts();
    let t = sample(&mut ui, 6);
    let before = cells(&mut ui, &t);
    let steps = ui.history.labels().count();
    call(&mut ui, "table_sort", json!({"layer": t, "column": 1})).unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1);
    let sorted = cells(&mut ui, &t);
    assert_eq!(sorted[0], ["Item", "Qty"]);
    let qty: Vec<f64> = sorted[1..].iter().map(|r| r[1].parse().unwrap()).collect();
    assert!(qty.windows(2).all(|w| w[0] <= w[1]), "{qty:?}");
    call(
        &mut ui,
        "table_sort",
        json!({"layer": t, "column": 1, "descending": true}),
    )
    .unwrap();
    let qty: Vec<f64> = cells(&mut ui, &t)[1..]
        .iter()
        .map(|r| r[1].parse().unwrap())
        .collect();
    assert!(qty.windows(2).all(|w| w[0] >= w[1]));
    call(&mut ui, "history_undo", json!({})).unwrap();
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(cells(&mut ui, &t), before);
    // Column out of range, not a table, merged rows.
    assert!(call(&mut ui, "table_sort", json!({"layer": t, "column": 9})).is_err());
    assert!(call(&mut ui, "table_sort", json!({"layer": "0", "column": 0})).is_err());
    call(
        &mut ui,
        "table_edit",
        json!({"layer": t, "op": "merge", "row": 2, "column": 0, "row2": 3, "column2": 0}),
    )
    .unwrap();
    let err = call(&mut ui, "table_sort", json!({"layer": t, "column": 0})).unwrap_err();
    assert!(err.contains("merged"), "{err}");
}

#[test]
fn formulas_show_values_recalculate_report_errors_and_survive_a_save() {
    let mut ui = ui_with_fonts();
    let t = sample(&mut ui, 3);
    // Qty cells: 0, 13, 26.
    let r = call(
        &mut ui,
        "table_formula",
        json!({"layer": t, "row": 0, "column": 1, "formula": "=SUM(B2:B4)"}),
    )
    .unwrap();
    assert_eq!(r["value"], "39");
    call(
        &mut ui,
        "table_set_cell",
        json!({"layer": t, "row": 1, "column": 1, "text": "100"}),
    )
    .unwrap();
    assert_eq!(cells(&mut ui, &t)[0][1], "139");
    for (formula, shown) in [
        ("=B2/0", "#DIV/0!"),
        ("=A1", "#CYCLE!"),
        ("=ZZ99", "#REF!"),
        ("=NOPE(1)", "#NAME?"),
        ("=(1+", "#ERROR!"),
        ("=A2+1", "#VALUE!"),
        ("=ROUND(B3/3, 2)", "4.33"),
    ] {
        let r = call(
            &mut ui,
            "table_formula",
            json!({"layer": t, "row": 0, "column": 0, "formula": formula}),
        )
        .unwrap();
        assert_eq!(r["value"], shown, "{formula}");
    }
    // Describe lists formulas.
    let d = call(&mut ui, "table_describe", json!({"layer": t})).unwrap();
    assert_eq!(d["formulas"].as_array().unwrap().len(), 2, "{d}");
    // Save and load keep the formula text.
    let dir = std::env::temp_dir().join(format!("nvp-tcalc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.nvp");
    nvp_io::nvp::save(&path, &ui.doc).unwrap();
    let back = nvp_io::nvp::load(&path).unwrap();
    let tb = back.table(nvp_core::LayerId(t.parse().unwrap())).unwrap();
    assert_eq!(
        tb.cell(0, 1).unwrap().formula.as_deref(),
        Some("=SUM(B2:B4)")
    );
    assert_eq!(tb.cell(0, 1).unwrap().text.text, "139");
    let _ = std::fs::remove_dir_all(&dir);
    // Removing keeps the value.
    call(
        &mut ui,
        "table_formula",
        json!({"layer": t, "row": 0, "column": 1, "formula": ""}),
    )
    .unwrap();
    assert_eq!(cells(&mut ui, &t)[0][1], "139");
    // Hostile input.
    let long = format!("={}", "1+".repeat(400));
    assert!(
        call(
            &mut ui,
            "table_formula",
            json!({"layer": t, "row": 0, "column": 1, "formula": long})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "table_formula",
            json!({"layer": t, "row": 90, "column": 1, "formula": "=1"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "table_formula",
            json!({"layer": t, "row": 0, "column": 1})
        )
        .is_err()
    );
    let deep = format!("={}1{}", "(".repeat(300), ")".repeat(300));
    let r = call(
        &mut ui,
        "table_formula",
        json!({"layer": t, "row": 0, "column": 1, "formula": deep}),
    );
    assert!(r.is_err() || r.unwrap()["value"] == "#ERROR!");
}

#[test]
fn a_long_table_splits_into_pieces_with_repeated_headers_in_one_undo_step() {
    let mut ui = ui_with_fonts();
    let t = sample(&mut ui, 12);
    let layers_before = ui.doc.walk().len();
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "table_split",
        json!({"layer": t, "height": 160, "gap": 30}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    let pieces = r["pieces"].as_u64().unwrap() as usize;
    assert!(pieces >= 3, "{r}");
    assert_eq!(ui.doc.walk().len(), layers_before + pieces - 1);
    // Every piece has the header on top and together they hold every body row once.
    let mut body = 0;
    for l in r["layers"].as_array().unwrap() {
        let c = cells(&mut ui, &l.as_u64().unwrap().to_string());
        assert_eq!(c[0], ["Item", "Qty"]);
        body += c.len() - 1;
    }
    assert_eq!(body, 12);
    // The pieces stand side by side, left to right.
    let xs: Vec<f32> = r["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            ui.doc
                .canvas_bounds(nvp_core::LayerId(l.as_u64().unwrap() as u32))
                .unwrap()
                .x0
        })
        .collect();
    assert!(xs.windows(2).all(|w| w[1] > w[0] + 100.0), "{xs:?}");
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.walk().len(), layers_before);
    assert_eq!(cells(&mut ui, &t).len(), 13);
    call(&mut ui, "history_redo", json!({})).unwrap();
    assert_eq!(ui.doc.walk().len(), layers_before + pieces - 1);
}

#[test]
fn a_table_flows_through_frames_and_refuses_when_they_run_out() {
    let mut ui = ui_with_fonts();
    let t = sample(&mut ui, 12);
    // Row heights are about 50 px here; frames of 220 px hold 4 rows each.
    let f1 = id_of(
        &call(&mut ui, "frame_add", json!({"rect": [20, 10, 300, 220]})).unwrap(),
        "layer",
    );
    let f2 = id_of(
        &call(&mut ui, "frame_add", json!({"rect": [400, 40, 300, 220]})).unwrap(),
        "layer",
    );
    let f3 = id_of(
        &call(&mut ui, "frame_add", json!({"rect": [800, 70, 300, 220]})).unwrap(),
        "layer",
    );
    let few = call(
        &mut ui,
        "table_split",
        json!({"layer": t, "frames": [f1, f2]}),
    );
    assert!(few.unwrap_err().contains("frame"), "runs out of frames");
    // Nothing was changed by the refusal.
    assert_eq!(cells(&mut ui, &t).len(), 13);
    let many = [f1.clone(), f2.clone(), f3.clone()];
    let big = id_of(
        &call(&mut ui, "frame_add", json!({"rect": [20, 400, 200, 400]})).unwrap(),
        "layer",
    );
    let mut frames: Vec<String> = many.to_vec();
    frames.extend(std::iter::repeat_n(big, 8));
    let r = call(
        &mut ui,
        "table_split",
        json!({"layer": t, "frames": frames}),
    )
    .unwrap();
    let layers = r["layers"].as_array().unwrap();
    assert!(layers.len() >= 4, "{r}");
    // The second piece starts at the second frame's corner.
    let b = ui
        .doc
        .canvas_bounds(nvp_core::LayerId(layers[1].as_u64().unwrap() as u32))
        .unwrap();
    assert!(
        (b.x0 - 400.0).abs() < 8.0 && (b.y0 - 40.0).abs() < 8.0,
        "{b:?}"
    );
}

#[test]
fn splitting_refuses_what_makes_no_sense() {
    let mut ui = ui_with_fonts();
    let t = sample(&mut ui, 2);
    let steps = ui.history.labels().count();
    // Fits: nothing to split.
    assert!(call(&mut ui, "table_split", json!({"layer": t, "height": 5000})).is_err());
    // No room given at all.
    assert!(call(&mut ui, "table_split", json!({"layer": t})).is_err());
    // Not a table, bad frames.
    assert!(call(&mut ui, "table_split", json!({"layer": "0", "height": 100})).is_err());
    assert!(
        call(
            &mut ui,
            "table_split",
            json!({"layer": t, "frames": [t, "99999"]})
        )
        .is_err()
    );
    assert_eq!(ui.history.labels().count(), steps);
    // A hostile tiny room on a big table is bounded.
    let big = sample(&mut ui, 150);
    let r = call(&mut ui, "table_split", json!({"layer": big, "height": 20}));
    assert!(r.is_err(), "more than 60 pieces are refused: {r:?}");
}
