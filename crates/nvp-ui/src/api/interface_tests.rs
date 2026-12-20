//! Tests that the agent API matches the interface: what a setter writes, a getter
//! reads back (round trips over every setter), the commands that do what the tools do by mouse,
//! background jobs, and a whole MCP conversation over the real socket and the stdio bridge.

use std::io::BufReader;

use serde_json::{Value, json};

use super::testkit::{self, Client, Mode};
use super::*;

fn ui() -> Ui {
    testkit::ui(Mode::Live)
}

fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
    ui.api_dispatch_wait(name, args)
        .map(|o| o.value)
        .map_err(|e| e.0)
}

fn ok(ui: &mut Ui, name: &str, args: Value) -> Value {
    call(ui, name, args.clone()).unwrap_or_else(|e| panic!("{name} {args}: {e}"))
}

fn id(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.clone(),
        other => other.as_u64().expect(key).to_string(),
    }
}

fn get(v: &Value, ptr: &str) -> Value {
    v.pointer(ptr)
        .cloned()
        .unwrap_or_else(|| panic!("{ptr} missing in {v}"))
}

fn close(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-3
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| close(p, q))
        }
        _ => a == b,
    }
}

/// A document with one layer of every kind the setters below need.
struct Fixture {
    pixel: String,
    shape: String,
    text: String,
    adjust: String,
    filter: String,
    fill: String,
    table: String,
    frame: String,
}

fn fixture(ui: &mut Ui) -> Fixture {
    ok(ui, "doc_new", json!({"width": 400, "height": 300}));
    let pixel = id(&ok(ui, "layer_add_pixel", json!({"name": "P"})), "layer");
    let shape = id(
        &ok(
            ui,
            "shape_add",
            json!({"kind": "rectangle", "rect": [20, 20, 100, 60], "stroke": "#000000"}),
        ),
        "layer",
    );
    let text = id(
        &ok(
            ui,
            "text_add",
            json!({"text": "Hello world\nSecond line", "x": 10, "y": 150, "font": "DejaVu Sans", "size": 20}),
        ),
        "layer",
    );
    let adjust = id(
        &ok(ui, "adjustment_add", json!({"kind": "brightness_contrast"})),
        "layer",
    );
    let filter = id(
        &ok(ui, "filter_add", json!({"filter": "gaussian_blur"})),
        "layer",
    );
    let fill = id(&ok(ui, "layer_add_fill", json!({"kind": "solid"})), "layer");
    let table = id(
        &ok(
            ui,
            "table_add",
            json!({"rect": [200, 20, 150, 80], "rows": 2, "columns": 2}),
        ),
        "layer",
    );
    let frame = id(
        &ok(ui, "frame_add", json!({"rect": [200, 150, 120, 80]})),
        "layer",
    );
    Fixture {
        pixel,
        shape,
        text,
        adjust,
        filter,
        fill,
        table,
        frame,
    }
}

/// Setters that are checked elsewhere or have nothing to read back, with the reason. Every
/// other command with `_set` in its name must appear in the round trips below.
const SETTERS_CHECKED_ELSEWHERE: &[(&str, &str)] = &[
    (
        "expression_set",
        "read back with expression_get in expressions_work_by_name (api/expressions_tests.rs)",
    ),
    (
        "puppet_pin_set",
        "read back with puppet_get in rig_commands_work_by_name (api/rig_tests.rs)",
    ),
    (
        "bone_set",
        "read back with rig_get and ik_set in rig_commands_work_by_name (api/rig_tests.rs)",
    ),
    (
        "ik_set",
        "read back with its answer (tip) in rig_commands_work_by_name (api/rig_tests.rs)",
    ),
    (
        "modifier_set",
        "read back with modifier_list in rig_commands_work_by_name (api/rig_tests.rs)",
    ),
    (
        "doc_set_working_space",
        "read back with view_transform_get in working_space_and_view_commands_work_by_name (api/scene.rs)",
    ),
    (
        "view_transform_set",
        "read back with view_transform_get in working_space_and_view_commands_work_by_name (api/scene.rs)",
    ),
    (
        "camera_set",
        "read back with scene_get and the document in cameras_and_lights_are_layers_that_shade_and_see_the_scene (api/space3d_tests.rs)",
    ),
    (
        "light_set",
        "read back with scene_get in cameras_and_lights_are_layers_that_shade_and_see_the_scene (api/space3d_tests.rs)",
    ),
    (
        "motion_blur_set",
        "read back with scene_get in motion_blur_set_and_the_layer_switch_blur_a_moving_layer (api/space3d_tests.rs)",
    ),
    (
        "effect_set",
        "read back from the layer and with layer_get in an_effect_is_added_changed_reset_and_undone_by_name (api/fxlibrary.rs)",
    ),
    (
        "anim_marker_set",
        "read back with anim_marker_list and anim_marker_export in markers_are_added_changed_jumped_exported_and_written_by_name (api/animclips_tests.rs)",
    ),
    (
        "doc_variable_set",
        "read back with doc_variable_list in document_variables_show_in_text_survive_a_save_and_undo (api/pubflow_tests.rs)",
    ),
    (
        "template_set_param",
        "read back through template_list open.params in template_apply_set_param_and_save_work_by_name (api/templates_tests.rs)",
    ),
    (
        "anim_ease_set",
        "read back from the track in eases_keys_copy_paste_orient_and_tangents_work_by_name (api/animpro_tests.rs)",
    ),
    (
        "meme_caption_set",
        "read back with meme_templates (open.boxes) in every_meme_command_works_by_name (api/meme.rs)",
    ),
    (
        "meme_style_set",
        "checked through the text layers in every_meme_command_works_by_name (api/meme.rs) and memeui::tests",
    ),
    (
        "anim_set",
        "read back with anim_get in keys_set_by_an_agent_move_the_layer_over_time_in_one_undo_step (api/anim_tests.rs)",
    ),
    (
        "anim_setup_set",
        "read back with anim_get in keys_set_by_an_agent_move_the_layer_over_time_in_one_undo_step (api/anim_tests.rs)",
    ),
    (
        "layer_set_link",
        "read back with layer_get link in print_pdf_commands_link_spot_overprint_and_preflight (api/tests.rs)",
    ),
    (
        "symbol_override_set",
        "read back with symbol_override_list in the symbol override tests of api/tests.rs",
    ),
    (
        "colour_group_set",
        "groups are read back through swatch_global_list in the colour book tests of api/tests.rs",
    ),
    (
        "swatch_set_global",
        "read back with swatch_global_list in the colour book tests of api/tests.rs",
    ),
    (
        "colour_set_lab",
        "converts a Lab colour and applies it; read back in lab_view_mode_adjustment_and_colour_commands",
    ),
    (
        "frame_set_picture",
        "reads a picture file; layer_get reports the picture size (symbols_frames_and_tables)",
    ),
    (
        "text_set_paragraph",
        "typography settings; read back by typography_commands_set_hyphenation_and_report_where_words_break and layer_get paragraphs",
    ),
    (
        "style_set_typography",
        "changes a style in the sheet; style_list reads it",
    ),
    (
        "text_set_baseline_grid",
        "frame baseline grid; layer_get frame.baseline_grid (round trip below via text_frame_set's frame)",
    ),
    (
        "doc_set_depth",
        "converts the pixels; doc_get depth (whole_document_operations_run_as_agent_steps)",
    ),
    (
        "channel_set",
        "channel name and spot ink; channel_list reads them (channels_are_made_loaded_calculated_and_viewed)",
    ),
    (
        "artboard_set",
        "artboard frame; artboard_list reads it (whole_document_operations_run_as_agent_steps)",
    ),
    (
        "shape_path_set",
        "replaces a whole path; read back in tool_commands_do_what_the_mouse_does",
    ),
    (
        "export_slice_set",
        "read back in tool_commands_do_what_the_mouse_does",
    ),
    (
        "page_set",
        "needs pages; read back in pages_masters_and_export_run",
    ),
    (
        "footnote_area_set",
        "turns a text into a footnote area and fills it; layer_get text.footnote_area (a_book_gets_its_contents_index_footnotes_and_part_styles)",
    ),
];

#[test]
fn every_setter_reads_back_what_it_wrote() {
    let mut ui = ui();
    let f = fixture(&mut ui);
    let group = id(
        &ok(&mut ui, "layer_add_group", json!({"name": "G"})),
        "layer",
    );
    let warped = id(
        &ok(&mut ui, "layer_add_pixel", json!({"name": "W"})),
        "layer",
    );
    ok(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": warped, "rect": [100, 100, 40, 40], "color": "#00ff00"}),
    );
    ok(
        &mut ui,
        "warp_start",
        json!({"layer": warped, "kind": "perspective"}),
    );
    // (setter, its arguments, getter, getter arguments, JSON pointer, expected value)
    let trips: Vec<(&str, Value, &str, Value, &str, Value)> = vec![
        (
            "layer_set_opacity",
            json!({"layer": f.pixel, "opacity": 0.25}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/opacity",
            json!(0.25),
        ),
        (
            "layer_set_visible",
            json!({"layer": f.pixel, "visible": false}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/visible",
            json!(false),
        ),
        (
            "layer_set_locked",
            json!({"layer": f.frame, "locked": true}),
            "layer_get",
            json!({"layer": f.frame}),
            "/locked",
            json!(true),
        ),
        (
            "layer_set_fill_opacity",
            json!({"layer": f.pixel, "fill_opacity": 0.5}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/fill_opacity",
            json!(0.5),
        ),
        (
            "layer_set_blend",
            json!({"layer": f.pixel, "blend": "Multiply"}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/blend",
            json!("Multiply"),
        ),
        (
            "layer_set_clipped",
            json!({"layer": f.pixel, "clipped": true}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/clipped",
            json!(true),
        ),
        (
            "warp_set",
            json!({"layer": warped, "points": [105, 100, 140, 102, 138, 140, 100, 136]}),
            "layer_get",
            json!({"layer": warped}),
            "/warp/points",
            json!([105.0, 100.0, 140.0, 102.0, 138.0, 140.0, 100.0, 136.0]),
        ),
        (
            "layer_set_group_mode",
            json!({"layer": group, "mode": "median"}),
            "layer_get",
            json!({"layer": group}),
            "/group_mode",
            json!("median"),
        ),
        (
            "layer_set_tag",
            json!({"layers": [f.pixel], "tag": "red"}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/tag",
            json!("Red"),
        ),
        (
            "layer_set_blend_if",
            json!({"layer": f.pixel, "this_layer": [10, 20, 200, 240]}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/blend_if/this_layer",
            json!([10.0, 20.0, 200.0, 240.0]),
        ),
        (
            "layer_set_effect",
            json!({"layer": f.shape, "effect": "drop_shadow", "dx": 7, "dy": 3, "opacity": 0.4}),
            "layer_get",
            json!({"layer": f.shape}),
            "/effects/drop_shadow/dx",
            json!(7.0),
        ),
        (
            "layer_set_effect",
            json!({"layer": f.shape, "effect": "stroke", "width": 3, "color": "#ff0000"}),
            "layer_get",
            json!({"layer": f.shape}),
            "/effects/stroke/color",
            json!("#ff0000"),
        ),
        (
            "adjustment_set",
            json!({"layer": f.adjust, "brightness": 0.3, "contrast": -0.2}),
            "layer_get",
            json!({"layer": f.adjust}),
            "/adjustment/brightness",
            json!(0.3),
        ),
        (
            "filter_set",
            json!({"layer": f.filter, "radius": 4.5}),
            "layer_get",
            json!({"layer": f.filter}),
            "/filter/radius",
            json!(4.5),
        ),
        (
            "fill_set",
            json!({"layer": f.fill, "color": "#336699", "alpha": 0.5}),
            "layer_get",
            json!({"layer": f.fill}),
            "/fill/color",
            json!("#336699"),
        ),
        (
            "fill_set",
            json!({"layer": f.fill, "kind": "gradient", "angle": 45, "stops": ["0:#000000", "1:#ffffff"]}),
            "layer_get",
            json!({"layer": f.fill}),
            "/fill/angle",
            json!(45.0),
        ),
        (
            "mask_add",
            json!({"layer": f.pixel, "mode": "reveal_all"}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/mask/enabled",
            json!(true),
        ),
        (
            "mask_set_enabled",
            json!({"layer": f.pixel, "enabled": false}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/mask/enabled",
            json!(false),
        ),
        (
            "layer_move_to",
            json!({"layer": f.pixel, "x": 30, "y": 40}),
            "layer_get",
            json!({"layer": f.pixel}),
            "/transform/4",
            json!(30.0),
        ),
        (
            "shape_set",
            json!({"layer": f.shape, "fill": "#00ff00", "stroke_width": 6}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/fill",
            json!("#00ff00ff"),
        ),
        (
            "shape_set",
            json!({"layer": f.shape, "cap": "round", "stroke_align": "inside"}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/stroke/stroke_align",
            json!("inside"),
        ),
        (
            "shape_set_stroke_style",
            json!({"layer": f.shape, "dash": [4, 2]}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/stroke/dash",
            json!([4.0, 2.0]),
        ),
        (
            "shape_set_stroke_style",
            json!({"layer": f.shape, "dash": [4, 2], "dash_offset": 3}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/stroke/dash_offset",
            json!(3.0),
        ),
        (
            "shape_set_gradient",
            json!({"layer": f.shape, "kind": "linear", "spread": "reflect", "stops": ["0:#ff0000", "1:#0000ff"]}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/fill/spread",
            json!("reflect"),
        ),
        (
            "shape_set_stroke_style",
            json!({"layer": f.shape, "brush": "tapered", "taper_start": 0.2}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/stroke/brush/taper_start",
            json!(0.2),
        ),
        (
            "shape_set_gradient",
            json!({"layer": f.shape, "kind": "linear", "x0": 20, "y0": 50, "x1": 120, "y1": 50, "stops": ["0:#ff0000", "1:#0000ff"]}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/fill/x1",
            json!(120.0),
        ),
        (
            "shape_node_set",
            json!({"layer": f.shape, "node": 0, "x": 25, "y": 22}),
            "layer_get",
            json!({"layer": f.shape}),
            "/shape/paths/0/nodes/0",
            json!(25.0),
        ),
        (
            "text_set",
            json!({"layer": f.text, "size": 24, "color": "#112233"}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/size",
            json!(24.0),
        ),
        (
            "text_replace_range",
            json!({"layer": f.text, "start": 6, "end": 11, "text": "there"}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/text",
            json!("Hello there\nSecond line"),
        ),
        (
            "text_set_range_style",
            json!({"layer": f.text, "start": 0, "end": 5, "bold": true}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/spans/0/style/bold",
            json!(true),
        ),
        (
            "text_set_para_format",
            json!({"layer": f.text, "start": 0, "end": 3, "left_indent": 12, "tabs": ["80:right"], "list": "decimal"}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/paragraphs/0/format/left_indent",
            json!(12.0),
        ),
        (
            "text_set_para_format",
            json!({"layer": f.text, "start": 13, "end": 14, "space_before": 6}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/paragraphs/1/format/space_before",
            json!(6.0),
        ),
        (
            "text_set_para_format",
            json!({"layer": f.text, "start": 0, "end": 5, "features": ["smcp=1"]}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/spans/0/style/features",
            json!(["smcp=1"]),
        ),
        (
            "text_frame_set",
            json!({"layer": f.text, "auto_size": false, "width": 300, "height": 100, "columns": 2, "gutter": 10}),
            "layer_get",
            json!({"layer": f.text}),
            "/text/frame/columns",
            json!(2),
        ),
        (
            "layer_text_wrap",
            json!({"layer": f.shape, "margin": 8}),
            "layer_get",
            json!({"layer": f.shape}),
            "/text_wrap/margin",
            json!(8.0),
        ),
        (
            "table_set",
            json!({"layer": f.table, "col_widths": [60, 90], "padding": 5}),
            "layer_get",
            json!({"layer": f.table}),
            "/table/col_widths",
            json!([60.0, 90.0]),
        ),
        (
            "table_set_cell",
            json!({"layer": f.table, "row": 1, "column": 0, "text": "x", "valign": "bottom"}),
            "layer_get",
            json!({"layer": f.table}),
            "/table/cells/1/0/valign",
            json!("bottom"),
        ),
        (
            "frame_set",
            json!({"layer": f.frame, "fit": "fit", "width": 140}),
            "layer_get",
            json!({"layer": f.frame}),
            "/picture_frame/width",
            json!(140.0),
        ),
        (
            "doc_set_info",
            json!({"title": "Book", "author": "Author"}),
            "doc_get",
            json!({}),
            "/info/title",
            json!("Book"),
        ),
        (
            "doc_set_colour",
            json!({"mode": "gray", "intent": "relative"}),
            "doc_get",
            json!({}),
            "/colour/intent",
            json!("relative"),
        ),
        (
            "doc_set_facing",
            json!({"on": true}),
            "doc_get",
            json!({}),
            "/facing",
            json!(true),
        ),
        (
            "palette_set",
            json!({"builtin": "Dusk 16", "name": "Round trip"}),
            "palette_get",
            json!({}),
            "/name",
            json!("Round trip"),
        ),
        (
            "guide_add",
            json!({"horizontal": true, "position": 77}),
            "doc_get",
            json!({}),
            "/guides/0/position",
            json!(77.0),
        ),
        (
            "settings_set",
            json!({"grid": true, "grid_size": 32, "snap_to_guides": false}),
            "settings_get",
            json!({}),
            "/grid_size",
            json!(32),
        ),
        (
            "settings_set",
            json!({"rulers": false}),
            "settings_get",
            json!({}),
            "/rulers",
            json!(false),
        ),
        (
            "settings_set",
            json!({"look": "navy"}),
            "settings_get",
            json!({}),
            "/look",
            json!("navy"),
        ),
        (
            "export_preset_add",
            json!({"name": "Big", "format": "png", "scale": 2}),
            "export_setup_get",
            json!({}),
            "/presets/3/scale",
            json!(2.0),
        ),
        (
            "export_preset_set",
            json!({"id": 1, "scale": 3, "suffix": "@3x", "background": "#ffffff"}),
            "export_setup_get",
            json!({}),
            "/presets/0/suffix",
            json!("@3x"),
        ),
    ];
    ok(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": f.pixel, "rect": [0, 0, 20, 20], "color": "#ff0000"}),
    );
    let mut covered = std::collections::BTreeSet::new();
    for (setter, args, getter, gargs, ptr, want) in &trips {
        ok(&mut ui, setter, args.clone());
        let got = ok(&mut ui, getter, gargs.clone());
        let v = get(&got, ptr);
        assert!(
            close(&v, want),
            "{setter} {args} then {getter}: {ptr} is {v}, wanted {want}"
        );
        covered.insert(*setter);
    }
    // Every setter is either round-tripped here or listed with where it is checked.
    for s in registry() {
        if s.name.contains("_set") && s.changes_doc || s.name == "settings_set" {
            assert!(
                covered.contains(s.name)
                    || SETTERS_CHECKED_ELSEWHERE.iter().any(|(n, _)| *n == s.name),
                "{} has no round trip: add it to every_setter_reads_back_what_it_wrote or SETTERS_CHECKED_ELSEWHERE",
                s.name
            );
        }
    }
    for (n, why) in SETTERS_CHECKED_ELSEWHERE {
        assert!(find(n).is_some(), "{n} is gone");
        assert!(why.len() > 10);
    }
}

#[test]
fn layer_get_reports_the_settings_of_every_kind() {
    let mut ui = ui();
    let f = fixture(&mut ui);
    let t = ok(&mut ui, "layer_get", json!({"layer": f.text}));
    assert_eq!(t["text"]["letters"], 23, "{t}");
    assert!(t["text"]["frame"]["auto_size"].as_bool().unwrap());
    let s = ok(&mut ui, "layer_get", json!({"layer": f.shape}));
    let nodes = s["shape"]["paths"][0]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len() % 6, 0);
    assert_eq!(s["shape"]["stroke"]["paint"], "#000000ff");
    let a = ok(&mut ui, "layer_get", json!({"layer": f.adjust}));
    assert_eq!(a["adjustment"]["kind"], "brightness_contrast");
    let fl = ok(&mut ui, "layer_get", json!({"layer": f.filter}));
    assert_eq!(fl["filter"]["kind"], "gaussian_blur");
    let tb = ok(&mut ui, "layer_get", json!({"layer": f.table}));
    assert_eq!(tb["table"]["rows"], 2);
    let d = ok(&mut ui, "doc_get", json!({}));
    assert_eq!(d["canvas"], json!([400, 300]));
    let h = ok(&mut ui, "doc_histogram", json!({"bins": 16}));
    assert_eq!(h["luminosity"]["bins"].as_array().unwrap().len(), 16);
    // A setter fed what the getter said changes nothing visible: write the filter back.
    let radius = fl["filter"]["radius"].clone();
    ok(
        &mut ui,
        "filter_set",
        json!({"layer": f.filter, "radius": radius}),
    );
    let again = ok(&mut ui, "layer_get", json!({"layer": f.filter}));
    assert_eq!(again["filter"], fl["filter"]);
}

#[test]
fn tool_commands_do_what_the_mouse_does() {
    tool_commands(Mode::Live);
}

/// The same commands in the headless program: no second code path.
#[test]
fn tool_commands_do_what_the_mouse_does_headless() {
    tool_commands(Mode::Headless);
}

fn tool_commands(mode: Mode) {
    let mut ui = testkit::ui(mode);
    let f = fixture(&mut ui);
    // Pen: a curved path in one call, then a second path added and the first changed.
    let pen = ok(
        &mut ui,
        "shape_add",
        json!({"kind": "path", "closed": false, "stroke": "#000000",
               "nodes": [10, 10, 10, 10, 40, 0, 100, 10, 60, 0, 100, 10]}),
    );
    let pen = id(&pen, "layer");
    let g = ok(&mut ui, "layer_get", json!({"layer": pen}));
    assert_eq!(
        g["shape"]["paths"][0]["nodes"],
        json!([
            10.0, 10.0, 10.0, 10.0, 40.0, 0.0, 100.0, 10.0, 60.0, 0.0, 100.0, 10.0
        ])
    );
    ok(
        &mut ui,
        "shape_path_set",
        json!({"layer": pen, "path": 1, "nodes": [0, 50, 0, 50, 0, 50, 50, 50, 50, 50, 50, 50], "closed": false}),
    );
    let g = ok(&mut ui, "layer_get", json!({"layer": pen}));
    assert_eq!(g["shape"]["paths"].as_array().unwrap().len(), 2);
    ok(
        &mut ui,
        "shape_path_set",
        json!({"layer": pen, "path": 1, "nodes": []}),
    );
    // Pencil: a fitted curve has fewer nodes than points.
    let pts: Vec<f64> = (0..40)
        .flat_map(|i| {
            let x = f64::from(i) * 5.0;
            [x, 100.0 + (x / 20.0).sin() * 20.0]
        })
        .collect();
    let pencil = id(
        &ok(
            &mut ui,
            "shape_add",
            json!({"kind": "path", "closed": false, "points": pts, "smooth": 2}),
        ),
        "layer",
    );
    let g = ok(&mut ui, "layer_get", json!({"layer": pencil}));
    assert!(g["shape"]["paths"][0]["nodes"].as_array().unwrap().len() / 6 < 40);
    // Node tool: handles; Corner tool: rounding a rectangle adds nodes.
    ok(
        &mut ui,
        "shape_node_set",
        json!({"layer": f.shape, "node": 1, "out_x": 140, "out_y": 10}),
    );
    let before = ok(&mut ui, "layer_get", json!({"layer": f.shape}))["shape"]["paths"][0]["nodes"]
        .as_array()
        .unwrap()
        .len();
    let r = ok(
        &mut ui,
        "shape_round_corners",
        json!({"layer": f.shape, "radius": 5}),
    );
    assert!(r["rounded"].as_u64().unwrap() >= 1, "{r}");
    let after = ok(&mut ui, "layer_get", json!({"layer": f.shape}))["shape"]["paths"][0]["nodes"]
        .as_array()
        .unwrap()
        .len();
    assert!(after > before);
    // Brush with a library brush, clone stamp and heal.
    ok(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": f.pixel, "rect": [0, 0, 40, 40], "color": "#ff0000"}),
    );
    let brushes = ok(&mut ui, "brush_list", json!({}));
    let name = brushes["brushes"][0]["name"].as_str().unwrap().to_string();
    ok(&mut ui, "brush_select", json!({"name": name}));
    ok(
        &mut ui,
        "paint_stroke",
        json!({"layer": f.pixel, "points": [100, 250, 150, 250], "use_brush": true, "color": "#0000ff"}),
    );
    // The solid fill layer covers the canvas: hide it to see the pixel layer.
    ok(
        &mut ui,
        "layer_set_visible",
        json!({"layer": f.fill, "visible": false}),
    );
    ok(
        &mut ui,
        "paint_clone",
        json!({"layer": f.pixel, "points": [370, 270, 375, 270], "source_x": 20, "source_y": 20, "size": 10, "hardness": 1}),
    );
    let p = ok(&mut ui, "pixel_sample", json!({"x": 370, "y": 270}));
    // Red, softened by the blur layer above it.
    assert!(
        p["rgba"][0].as_u64().unwrap() > 220 && p["rgba"][1].as_u64().unwrap() < 230,
        "the clone copied red: {p}"
    );
    ok(
        &mut ui,
        "paint_clone",
        json!({"layer": f.pixel, "points": [320, 60], "source_x": 20, "source_y": 20, "heal": true}),
    );
    assert!(
        call(
            &mut ui,
            "paint_clone",
            json!({"layer": f.pixel, "points": [5, 5], "source_x": 5, "source_y": 5})
        )
        .is_err()
    );
    // Slice tool: move and resize a slice.
    let s = ok(
        &mut ui,
        "export_slice_add",
        json!({"name": "Logo", "rect": [0, 0, 50, 50]}),
    );
    let sid = s["slice"].as_u64().unwrap();
    ok(
        &mut ui,
        "export_slice_set",
        json!({"id": sid, "rect": [10, 20, 30, 40], "name": "Mark"}),
    );
    let setup = ok(&mut ui, "export_setup_get", json!({}));
    let slice = setup["slices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == sid)
        .unwrap()
        .clone();
    assert_eq!(slice["rect"], json!([10, 20, 30, 40]));
    assert_eq!(slice["name"], "Mark");
    // Typing: insert, delete, a line break makes a paragraph that keeps its format.
    ok(
        &mut ui,
        "text_replace_range",
        json!({"layer": f.text, "start": 0, "text": ">> "}),
    );
    ok(
        &mut ui,
        "text_replace_range",
        json!({"layer": f.text, "start": 0, "end": 3, "text": ""}),
    );
    let t = ok(&mut ui, "layer_get", json!({"layer": f.text}));
    assert_eq!(t["text"]["text"], "Hello world\nSecond line");
    assert!(
        call(
            &mut ui,
            "text_replace_range",
            json!({"layer": f.text, "start": 99, "text": "x"})
        )
        .is_err()
    );
}

#[test]
fn pages_masters_and_export_run() {
    let mut ui = ui();
    let f = fixture(&mut ui);
    ok(
        &mut ui,
        "artboard_add",
        json!({"width": 200, "height": 150}),
    );
    ok(
        &mut ui,
        "artboard_add",
        json!({"width": 200, "height": 150}),
    );
    ok(
        &mut ui,
        "page_set",
        json!({"index": 1, "margins": [10, 20, 10, 20], "bleed": 9, "section": "lower_roman", "section_start": 3}),
    );
    let d = ok(&mut ui, "doc_get", json!({}));
    assert_eq!(d["pages"][1]["margins"], json!([10, 20, 10, 20]));
    assert_eq!(d["pages"][1]["bleed"], 9);
    assert_eq!(d["pages"][1]["label"], "iii");
    let name0 = d["pages"][0]["name"].clone();
    ok(&mut ui, "page_move", json!({"index": 0, "by": 1}));
    let d = ok(&mut ui, "doc_get", json!({}));
    assert_eq!(d["pages"][1]["name"], name0);
    // A master from the shape, shown on the other page, then deleted.
    let m = ok(&mut ui, "master_make", json!({"layers": [f.shape]}));
    let sym = m["symbol"].as_u64().unwrap();
    let d = ok(&mut ui, "doc_get", json!({}));
    let other = d["pages"]
        .as_array()
        .unwrap()
        .iter()
        .position(|p| p["master"].is_null())
        .expect("a page without the master");
    ok(
        &mut ui,
        "master_assign",
        json!({"index": other, "symbol": sym}),
    );
    let d = ok(&mut ui, "doc_get", json!({}));
    assert_eq!(d["pages"][other]["master"], sym);
    ok(&mut ui, "master_delete", json!({"symbol": sym}));
    // Export run into an allowed folder, in the background.
    let dir = std::env::temp_dir().join(format!("nvp-export-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ui.settings.agents_dirs = vec![dir.clone()];
    ok(
        &mut ui,
        "export_use",
        json!({"target": "whole", "presets": [1]}),
    );
    let out = dir.join("out");
    let r = ok(
        &mut ui,
        "export_run",
        json!({"folder": out.to_string_lossy(), "scope": "whole"}),
    );
    let written = r["written"].as_array().unwrap();
    assert_eq!(written.len(), 1, "{r}");
    assert!(std::path::Path::new(written[0].as_str().unwrap()).exists());
    // Again without overwrite: refused.
    assert!(
        call(
            &mut ui,
            "export_run",
            json!({"folder": out.to_string_lossy(), "scope": "whole"})
        )
        .is_err()
    );
    // file_export in the background, with profile and grey output.
    let png = dir.join("grey.png");
    ok(
        &mut ui,
        "file_export",
        json!({"path": png.to_string_lossy(), "output": "gray", "profile": "display_p3"}),
    );
    assert!(png.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_background_job_answers_later_and_the_program_keeps_going() {
    let mut ui = ui();
    ok(&mut ui, "doc_new", json!({"width": 64, "height": 64}));
    let dir = std::env::temp_dir().join(format!("nvp-job-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ui.settings.agents_dirs = vec![dir.clone()];
    let png = dir.join("a.png");
    let mut out = ui
        .api_dispatch("file_export", json!({"path": png.to_string_lossy()}))
        .unwrap();
    let rx = out
        .later
        .take()
        .expect("pictures are written in the background");
    // Meanwhile other commands run.
    ok(&mut ui, "layer_add_pixel", json!({"name": "meanwhile"}));
    let finish = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
    let done = finish(&mut ui).unwrap();
    assert_eq!(done.value["ok"], true);
    assert!(png.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_whole_mcp_conversation_over_the_socket_and_the_bridge() {
    let mut ui = ui();
    ui.settings.agents_enabled = true;
    ui.settings.agents_groups = DEFAULT_GROUPS;
    let dir = std::env::temp_dir().join(format!("nvp-mcp-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ui.settings.agents_dirs = vec![dir.clone()];
    let ctx = egui::Context::default();
    ui.api_poll(&ctx);
    let socket = ui.api.socket().expect("the server runs").to_path_buf();
    let token = std::fs::read_to_string(socket.with_extension("token")).unwrap();
    let enabled = testkit::listed(Mode::Live, DEFAULT_GROUPS);
    let export_path = dir.join("e2e.png");

    let (sock, tok, names, exp) = (
        socket.clone(),
        token.clone(),
        enabled.clone(),
        export_path.clone(),
    );
    let client = std::thread::spawn(move || {
        let mut c = Client::socket(&sock, &tok);
        testkit::conversation(&mut c, Mode::Live, &names, &exp)
    });
    testkit::run_live(&mut ui, &ctx, &client);
    assert_eq!(client.join().unwrap(), "done");

    // Read-only agents through the stdio bridge: the list shrinks and edits are refused.
    ui.settings.agents_groups = 0;
    ui.api_poll(&ctx);
    let (sock, tok) = (socket.clone(), token.clone());
    let client = std::thread::spawn(move || {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"layer_add_pixel","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"doc_describe","arguments":{}}}"#,
            "\n",
        );
        // The program thread may still be restarting the server after the permission change on a
        // busy machine, so a refused connection is retried for a few seconds.
        let mut out: Vec<u8> = Vec::new();
        let mut tries = 0;
        loop {
            out.clear();
            match nvp_mcp::bridge(
                &sock,
                &tok,
                BufReader::new(std::io::Cursor::new(input.as_bytes().to_vec())),
                &mut out,
            ) {
                Ok(()) => break,
                Err(e) if tries < 50 => {
                    tries += 1;
                    let _ = e;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(e) => panic!("the bridge failed after {tries} retries: {e}"),
            }
        }
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 4, "the notification gets no answer: {text}");
        let tools = lines[1]["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().all(|t| {
            find(t["name"].as_str().unwrap()).is_some_and(|s| s.group == Group::Read)
        }));
        assert_eq!(lines[2]["result"]["isError"], true);
        assert!(
            lines[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("switched off")
        );
        assert_eq!(lines[3]["result"]["isError"], false);
        "done"
    });
    testkit::run_live(&mut ui, &ctx, &client);
    assert_eq!(client.join().unwrap(), "done");
    ui.settings.agents_enabled = false;
    ui.api_poll(&ctx);
    assert!(!ui.api.running());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The conversation of the test above, with the headless program (`norsevecpixel --mcp`)
/// over a stream, as an agent client that starts it as a subprocess talks to it.
#[test]
fn the_same_conversation_runs_headless_over_a_stream() {
    let dir = std::env::temp_dir().join(format!("nvp-mcp-headless-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut o = crate::headless::Options::new(crate::headless::Mode::Stdio);
    o.allow_dirs = vec![dir.canonicalize().unwrap()];
    o.system_fonts = false;
    o.font_dirs = vec![testkit::font_dir()];
    let ui = Ui::headless(&o);
    let names = testkit::listed(Mode::Headless, crate::headless::HEADLESS_GROUPS);
    assert!(!names.contains(&"render_screenshot"));
    let export = dir.join("headless.png");
    let exp = export.clone();
    let (ui, said) = testkit::run_headless(ui, move |mut c| {
        testkit::conversation(&mut c, Mode::Headless, &names, &exp)
    });
    assert_eq!(said, "done");
    assert!(
        ui.api.tx.is_none(),
        "nothing is left open when the agent goes away"
    );
    // A transaction left open by an agent that went away is undone.
    let (ui, _) = testkit::run_headless(ui, |mut c| {
        assert!(c.tool("tx_begin", json!({"label": "left open"})).0);
        assert!(c.tool("layer_add_pixel", json!({"name": "orphan"})).0);
        "gone"
    });
    assert!(ui.api.tx.is_none());
    assert!(
        !ui.doc
            .walk()
            .iter()
            .any(|id| ui.doc.layer(*id).is_some_and(|l| l.name == "orphan"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_registry_and_its_documentation_agree() {
    let all = registry();
    let docs = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/API.md"),
    )
    .unwrap();
    let listed = docs.matches("\n### `").count();
    assert_eq!(listed, all.len(), "docs/API.md lists {listed} commands");
    for s in all {
        assert!(s.name.len() <= 64);
        assert!(docs.contains(&format!("### `{}`", s.name)), "{}", s.name);
    }
}

/// The lens flare's settings reach agents through MCP like the tools: tools/list offers every
/// setting (ring strength and size included) with its doc string on filter_add, filter_set and
/// filter_apply, a tools/call with them changes the picture, and layer_get reports them back.
#[test]
fn lens_flare_settings_are_in_the_mcp_schema_and_round_trip_through_calls() {
    let mut o = crate::headless::Options::new(crate::headless::Mode::Stdio);
    o.system_fonts = false;
    o.font_dirs = vec![testkit::font_dir()];
    let ui = Ui::headless(&o);
    let (_, said) = testkit::run_headless(ui, |mut c| {
        c.ask("initialize", json!({"protocolVersion": "2025-06-18"}));
        let tools = c.ask("tools/list", json!({}));
        let list = tools["result"]["tools"].as_array().unwrap().clone();
        let flare_settings = [
            "style",
            "center_x",
            "center_y",
            "intensity",
            "size",
            "color",
            "ghosts",
            "spread",
            "blades",
            "rotation",
            "streak",
            "streak_angle",
            "dispersion",
            "seed",
            "falloff",
            "ring",
            "ring_size",
        ];
        for tool in ["filter_add", "filter_set", "filter_apply"] {
            let t = list
                .iter()
                .find(|t| t["name"] == tool)
                .unwrap_or_else(|| panic!("{tool} in tools/list"));
            let props = &t["inputSchema"]["properties"];
            for s in flare_settings {
                let d = props[s]["description"].as_str().unwrap_or("");
                assert!(d.contains("lens_flare"), "{tool}.{s}: {d}");
            }
            for s in ["ring", "ring_size"] {
                assert_eq!(props[s]["type"], "number", "{tool}.{s}");
                assert!(
                    props[s]["description"]
                        .as_str()
                        .unwrap()
                        .contains("halo ring"),
                    "{tool}.{s}"
                );
            }
        }
        // filter_kinds lists them, in order.
        let (ok, kinds) = c.tool("filter_kinds", json!({}));
        assert!(ok, "{kinds}");
        let flare = kinds["filters"]
            .as_array()
            .or_else(|| kinds.as_array())
            .and_then(|a| a.iter().find(|k| k["kind"] == "lens_flare"))
            .cloned()
            .unwrap_or_else(|| panic!("lens_flare in {kinds}"));
        let names: Vec<&str> = flare["settings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, flare_settings);

        // A flare over nothing: the ring's light makes alpha where it lies.
        let (ok, r) = c.tool(
            "doc_new",
            json!({"width": 300, "height": 300, "background": "transparent"}),
        );
        assert!(ok, "{r}");
        let (ok, r) = c.tool(
            "filter_add",
            json!({"filter": "lens_flare", "style": 5, "center_x": 0.5, "center_y": 0.5,
                   "ghosts": 0, "blades": 0, "streak": 0}),
        );
        assert!(ok, "{r}");
        let layer = r["layer"].clone();
        let get = |c: &mut Client| {
            let (ok, g) = c.tool("layer_get", json!({"layer": layer}));
            assert!(ok, "{g}");
            g["filter"].clone()
        };
        let f = get(&mut c);
        assert_eq!(f["kind"], json!("lens_flare"), "{f}");
        assert_eq!(
            (f["ring"].clone(), f["ring_size"].clone()),
            (json!(1.0), json!(1.0))
        );
        // On the halo's ring (radius 4.2 x 3.5 % of the diagonal), with and without it.
        let ring_x = 150 + (4.2f64 * 0.035 * 300f64.hypot(300.0)).round() as i64;
        let sample = |c: &mut Client| {
            let (ok, s) = c.tool("pixel_sample", json!({"x": ring_x, "y": 150, "size": 3}));
            assert!(ok, "{s}");
            s["rgba"].clone()
        };
        let with_ring = sample(&mut c);
        let (ok, r) = c.tool(
            "filter_set",
            json!({"layer": layer, "ring": 0, "ring_size": 2.5}),
        );
        assert!(ok, "{r}");
        let f = get(&mut c);
        assert_eq!(
            (f["ring"].clone(), f["ring_size"].clone()),
            (json!(0.0), json!(2.5))
        );
        let without = sample(&mut c);
        assert_ne!(
            with_ring, without,
            "switching the ring off changes the picture"
        );
        let (ok, r) = c.tool(
            "filter_set",
            json!({"layer": layer, "ring": 1, "ring_size": 1}),
        );
        assert!(ok, "{r}");
        assert_eq!(sample(&mut c), with_ring, "back to the same ring");
        // Applied for good on a pixel layer, the ring settings are taken too.
        let (ok, r) = c.tool("layer_add_pixel", json!({"name": "lit"}));
        assert!(ok, "{r}");
        let (ok, r) = c.tool(
            "filter_apply",
            json!({"layer": r["layer"].clone(), "filter": "lens_flare", "ring": 0.5,
                   "ring_size": 0.75}),
        );
        assert!(ok, "{r}");
        let (ok, r) = c.tool("filter_set", json!({"layer": layer, "ring": "bright"}));
        assert!(!ok, "{r}");
        "done"
    });
    assert_eq!(said, "done");
}
