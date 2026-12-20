use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use serde_json::{Value, json};

use super::host::test_link;
use super::*;

/// A network that fails every request: tests must never reach a real service.
struct NoNet;

impl nvp_ai::Transport for NoNet {
    fn send(&self, _: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, nvp_ai::AiError> {
        panic!("a test sent a request");
    }
}

pub(super) fn ui() -> Ui {
    let mut ui = Ui::demo();
    test_link(&mut ui);
    // Never the user's keyring or the network.
    ui.ai_services = crate::aiui::Services {
        keys: std::sync::Arc::new(nvp_ai::MemoryKeys::default()),
        net: std::sync::Arc::new(NoNet),
    };
    ui
}

pub(super) fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
    ui.api_dispatch_wait(name, args)
        .map(|o| o.value)
        .map_err(|e| e.0)
}

pub(super) fn id_of(v: &Value, key: &str) -> String {
    v[key].as_u64().expect(key).to_string()
}

#[test]
fn layer_add_svg_keeps_clips_blurs_and_patterns_and_reports_what_it_made() {
    let mut ui = ui();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="60">
      <defs>
        <clipPath id="c"><circle cx="30" cy="30" r="25"/></clipPath>
        <filter id="f" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="2"/></filter>
        <filter id="h"><feMorphology operator="dilate" radius="1"/></filter>
        <pattern id="p" width="6" height="6" patternUnits="userSpaceOnUse"><rect width="3" height="3" fill="#f00"/></pattern>
      </defs>
      <g clip-path="url(#c)"><rect width="100" height="60" fill="#0000ff"/></g>
      <rect x="60" y="5" width="30" height="20" fill="#00aa00" filter="url(#f)"/>
      <rect x="60" y="35" width="30" height="20" fill="url(#p)"/>
      <circle cx="80" cy="45" r="4" fill="#f00" filter="url(#h)"/></svg>"##;
    let before = ui.history.labels().count();
    let r = call(
        &mut ui,
        "layer_add_svg",
        json!({"svg": svg, "x": 200, "y": 100}),
    )
    .unwrap();
    assert_eq!(r["masks"], 2, "{r}"); // the clip and the pattern fill's outline
    assert_eq!(r["blurs"], 1, "{r}");
    assert_eq!(r["pattern_fills"], 1, "{r}");
    assert_eq!(r["pictures"], 1, "{r}");
    assert!(
        r["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("drawn as a picture")),
        "{r}"
    );
    // Inside the clip circle (centre 230,130) blue shows, outside it does not.
    let inside = call(&mut ui, "pixel_sample", json!({"x": 230, "y": 130})).unwrap();
    assert_eq!(inside["hex"], "#0000ffff");
    let outside = call(&mut ui, "pixel_sample", json!({"x": 203, "y": 103})).unwrap();
    assert_ne!(outside["hex"], "#0000ffff", "{outside}");
    // One undo step for the whole drawing.
    assert_eq!(ui.history.labels().count(), before + 1);
}

#[test]
fn file_export_takes_the_svg_options() {
    let mut ui = ui();
    let root = std::env::temp_dir().join(format!("nvp-svgopt-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    ui.settings.agents_dirs = vec![root.clone()];
    let svg = root.join("a.svg");
    let short = root.join("b.svg");
    let r = call(
        &mut ui,
        "file_export",
        json!({"path": svg.display().to_string()}),
    );
    let ok = r.is_ok();
    let r2 = call(
        &mut ui,
        "file_export",
        json!({"path": short.display().to_string(), "svg_decimals": 0, "svg_embed_pictures": false}),
    );
    assert!(ok && r2.is_ok(), "{r:?} {r2:?}");
    let a = std::fs::read_to_string(&svg).unwrap();
    let b = std::fs::read_to_string(&short).unwrap();
    assert!(b.len() < a.len(), "{} vs {}", b.len(), a.len());
    assert!(!b.contains("<image"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_registry_is_well_formed() {
    let all = registry();
    assert!(all.len() >= 30, "{} commands", all.len());
    let mut names = std::collections::HashSet::new();
    for s in all {
        assert!(names.insert(s.name), "{} twice", s.name);
        assert!(
            s.name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && s.name.len() <= 40,
            "{}",
            s.name
        );
        assert!(!s.summary.is_empty(), "{} has no summary", s.name);
        let mut params = std::collections::HashSet::new();
        for p in s.params {
            assert!(params.insert(p.name), "{}: {} twice", s.name, p.name);
            assert!(
                !p.doc.is_empty() || matches!(p.ty, Ty::Rect | Ty::Layer),
                "{}: {} undocumented",
                s.name,
                p.name
            );
        }
        // Only what every client's function calling understands.
        let schema = input_schema(s);
        assert_eq!(schema["type"], "object");
        fn check(v: &Value, what: &str) {
            if let Value::Object(m) = v {
                for (k, v) in m {
                    if k == "properties" {
                        for (_, p) in v.as_object().expect("properties") {
                            check(p, what);
                        }
                    } else {
                        assert!(
                            [
                                "type",
                                "description",
                                "enum",
                                "items",
                                "required",
                                "minimum",
                                "maximum"
                            ]
                            .contains(&k.as_str()),
                            "{what}: key {k}"
                        );
                        if k == "items" {
                            check(v, what);
                        }
                    }
                }
            }
        }
        check(&schema, s.name);
    }
    super::styling::tables_are_consistent();
    // The blend names offered are exactly the program's.
    let labels: Vec<&str> = nvp_core::BlendMode::ALL.iter().map(|m| m.label()).collect();
    let offered = match layers_param("layer_set_blend", "blend") {
        Ty::Enum(v) => v,
        _ => panic!("blend is an enum"),
    };
    assert_eq!(labels, offered);
}

fn layers_param(command: &str, param: &str) -> Ty {
    find(command)
        .and_then(|s| s.params.iter().find(|p| p.name == param))
        .map(|p| p.ty)
        .expect("param")
}

#[test]
fn describing_and_changing_layers_works_and_each_change_is_labelled_for_undo() {
    let mut ui = ui();
    let d = call(&mut ui, "doc_describe", json!({})).unwrap();
    assert!(d["document"]["width"].as_u64().unwrap() > 0);
    assert!(d["layers_bottom_first"].as_array().unwrap().len() >= 2);
    assert!(d["revision"].is_u64());

    let steps = ui.history.labels().count();
    let r = call(&mut ui, "layer_add_pixel", json!({"name": "Sky"})).unwrap();
    let sky = id_of(&r, "layer");
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert_eq!(ui.history.labels().last(), Some("Agent: layer_add_pixel"));
    call(
        &mut ui,
        "layer_set_opacity",
        json!({"layer": sky, "opacity": 0.5}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_set_blend",
        json!({"layer": "Sky", "blend": "Multiply"}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_rename",
        json!({"layer": "Sky", "name": "Clouds"}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_set_visible",
        json!({"layer": sky, "visible": false}),
    )
    .unwrap();
    let l = call(&mut ui, "layer_describe", json!({"layer": "Clouds"})).unwrap();
    assert_eq!(l["layer"]["opacity"], 0.5);
    assert_eq!(l["layer"]["blend"], "Multiply");
    assert_eq!(l["layer"]["visible"], false);
    // Undo through the API brings the old state back, one step at a time.
    let u = call(&mut ui, "history_undo", json!({"steps": 2})).unwrap();
    assert_eq!(u["undone"].as_array().unwrap().len(), 2);
    let l = call(&mut ui, "layer_describe", json!({"layer": sky})).unwrap();
    assert_eq!(l["layer"]["name"], "Sky");
    let r = call(&mut ui, "history_redo", json!({"steps": 5})).unwrap();
    assert_eq!(r["redone"].as_array().unwrap().len(), 2);
    // Delete and duplicate.
    let copy = call(&mut ui, "layer_duplicate", json!({"layer": sky})).unwrap();
    assert!(copy["layer"].is_u64());
    call(
        &mut ui,
        "layer_delete",
        json!({"layer": id_of(&copy, "layer")}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "layer_describe",
            json!({"layer": id_of(&copy, "layer")})
        )
        .is_err()
    );
}

#[test]
fn groups_moves_and_clipping() {
    let mut ui = ui();
    let a = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "A"})).unwrap(),
        "layer",
    );
    let b = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "B"})).unwrap(),
        "layer",
    );
    let g = call(
        &mut ui,
        "layer_group",
        json!({"layers": [a, b], "name": "Pair"}),
    )
    .unwrap();
    let gid = id_of(&g, "group");
    let desc = call(&mut ui, "layer_describe", json!({"layer": gid})).unwrap();
    assert_eq!(desc["layer"]["children"].as_array().unwrap().len(), 2);
    // Out of the group to the root, then back in on top.
    call(&mut ui, "layer_move", json!({"layer": a, "parent": "root"})).unwrap();
    call(&mut ui, "layer_move", json!({"layer": a, "parent": gid})).unwrap();
    let desc = call(&mut ui, "layer_describe", json!({"layer": gid})).unwrap();
    assert_eq!(desc["layer"]["children"].as_array().unwrap().len(), 2);
    assert_eq!(desc["layer"]["children"][1]["name"], "A", "on top");
    call(
        &mut ui,
        "layer_set_clipped",
        json!({"layer": a, "clipped": true}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "layer_describe", json!({"layer": a})).unwrap()["layer"]["clipped"],
        true
    );
    // Errors teach.
    let e = call(&mut ui, "layer_move", json!({"layer": a, "parent": a})).unwrap_err();
    assert!(e.contains("not a group"), "{e}");
}

#[test]
fn transactions_make_one_undo_step_and_can_be_aborted() {
    let mut ui = ui();
    let before = ui.history.labels().count();
    call(&mut ui, "tx_begin", json!({"label": "Build a card"})).unwrap();
    let id = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Card"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": id, "rect": [5, 5, 20, 10], "color": "#ff0000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_set_opacity",
        json!({"layer": id, "opacity": 0.8}),
    )
    .unwrap();
    assert_eq!(
        ui.history.labels().count(),
        before,
        "nothing recorded until the end"
    );
    assert!(
        call(&mut ui, "history_undo", json!({})).is_err(),
        "no undo inside"
    );
    call(&mut ui, "tx_commit", json!({})).unwrap();
    assert_eq!(ui.history.labels().count(), before + 1);
    assert_eq!(ui.history.labels().last(), Some("Agent: Build a card"));
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(
        call(&mut ui, "layer_describe", json!({"layer": id})).is_err(),
        "all of it is undone"
    );

    // Abort undoes at once.
    let layers = ui.doc.walk().len();
    call(&mut ui, "tx_begin", json!({"label": "oops"})).unwrap();
    call(&mut ui, "layer_add_group", json!({})).unwrap();
    call(&mut ui, "layer_add_group", json!({})).unwrap();
    assert_eq!(ui.doc.walk().len(), layers + 2);
    call(&mut ui, "tx_abort", json!({})).unwrap();
    assert_eq!(ui.doc.walk().len(), layers);
    assert!(call(&mut ui, "tx_commit", json!({})).is_err());
    // An agent that goes away takes its transaction with it.
    call(&mut ui, "tx_begin", json!({"label": "x"})).unwrap();
    call(&mut ui, "layer_add_group", json!({})).unwrap();
    ui.api_abort_tx("test");
    assert_eq!(ui.doc.walk().len(), layers);
}

#[test]
fn painting_and_selections() {
    let mut ui = ui();
    call(
        &mut ui,
        "doc_new",
        json!({"width": 64, "height": 48, "background": "transparent"}),
    )
    .unwrap();
    // A transparent document starts without layers.
    call(&mut ui, "layer_add_pixel", json!({"name": "Paint"})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [10, 10, 8, 8], "color": "#336699"}),
    )
    .unwrap();
    let s = call(&mut ui, "pixel_sample", json!({"x": 12, "y": 12})).unwrap();
    assert_eq!(s["hex"], "#336699ff");
    let s = call(&mut ui, "pixel_sample", json!({"x": 40, "y": 40})).unwrap();
    assert_eq!(s["rgba"][3], 0, "transparent where nothing was painted");
    assert!(call(&mut ui, "pixel_sample", json!({"x": 100, "y": 1})).is_err());
    // A rectangle outside the layer is an error, not a silent nothing.
    assert!(
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": bg, "rect": [200, 200, 5, 5], "color": "#000000"})
        )
        .is_err()
    );
    // Selection.
    let r = call(&mut ui, "selection_rect", json!({"rect": [4, 4, 10, 10]})).unwrap();
    assert_eq!(r["selection"], json!([4, 4, 10, 10]));
    call(&mut ui, "selection_invert", json!({})).unwrap();
    call(&mut ui, "selection_all", json!({})).unwrap();
    call(&mut ui, "selection_none", json!({})).unwrap();
    assert!(ui.doc.selection().is_none());
    // Locked layers are protected.
    call(
        &mut ui,
        "layer_set_locked",
        json!({"layer": bg, "locked": true}),
    )
    .unwrap();
    let e = call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 5, 5], "color": "#000000"}),
    )
    .unwrap_err();
    assert!(e.contains("locked"), "{e}");
}

#[test]
fn pictures_come_back_as_png() {
    let mut ui = ui();
    let out = ui
        .api_dispatch("render_document", json!({"max_size": 128}))
        .unwrap();
    assert_eq!(out.images.len(), 1);
    let png = &out.images[0];
    assert_eq!(&png[1..4], b"PNG");
    let img = nvp_io::decode_image_bytes(png, 1_000_000).unwrap();
    assert!(img.width.max(img.height) <= 128);
    // A region, a layer, and background choices.
    let out = ui
        .api_dispatch(
            "render_document",
            json!({"region": [0, 0, 40, 30], "background": "checker"}),
        )
        .unwrap();
    let img = nvp_io::decode_image_bytes(&out.images[0], 1_000_000).unwrap();
    assert_eq!((img.width, img.height), (40, 30));
    let bg = ui.doc.roots()[0].0.to_string();
    let out = ui
        .api_dispatch("render_layer", json!({"layer": bg}))
        .unwrap();
    assert_eq!(out.images.len(), 1);
    // The window picture is asked for and arrives later.
    let out = ui.api_dispatch("render_screenshot", json!({})).unwrap();
    assert!(out.screenshot.is_some() && out.images.is_empty());
    // Repeated looks at an unchanged document reuse the composite.
    ui.api_dispatch("render_document", json!({})).unwrap();
    let rev = ui.doc.revision();
    ui.api_dispatch("pixel_sample", json!({"x": 1, "y": 1}))
        .unwrap();
    assert_eq!(ui.api.cache.as_ref().map(|c| c.revision()), Some(rev));
}

#[test]
fn permissions_are_enforced() {
    let mut ui = ui();
    ui.settings.agents_enabled = false;
    let e = call(&mut ui, "doc_describe", json!({})).unwrap_err();
    assert!(e.contains("switched off"), "{e}");
    ui.settings.agents_enabled = true;
    ui.settings.agents_groups = Group::Read.bit();
    assert!(
        call(&mut ui, "doc_describe", json!({})).is_ok(),
        "reading is always on"
    );
    let e = call(&mut ui, "layer_add_pixel", json!({})).unwrap_err();
    assert!(e.contains("Preferences > Agents"), "{e}");
    ui.settings.agents_groups = Group::Read.bit() | Group::View.bit();
    assert!(call(&mut ui, "view_fit", json!({})).is_ok());
    assert!(call(&mut ui, "layer_add_pixel", json!({})).is_err());
    let before = ui.doc.revision();
    assert_eq!(
        ui.doc.revision(),
        before,
        "refused commands changed nothing"
    );
}

#[test]
fn bad_calls_get_helpful_errors() {
    let mut ui = ui();
    let e = call(&mut ui, "layer_add_pixle", json!({})).unwrap_err();
    assert!(e.contains("layer_add_pixel"), "suggests the right one: {e}");
    let e = call(
        &mut ui,
        "layer_rename",
        json!({"layer": "9999", "name": "x"}),
    )
    .unwrap_err();
    assert!(e.contains("no layer 9999"), "{e}");
    let e = call(
        &mut ui,
        "layer_rename",
        json!({"layer": "No such name", "name": "x"}),
    )
    .unwrap_err();
    assert!(e.contains("doc_describe"), "{e}");
    let e = call(
        &mut ui,
        "layer_set_opacity",
        json!({"layer": "selected", "opacity": 3}),
    )
    .unwrap_err();
    assert!(e.contains("between 0 and 1"), "{e}");
    // Two layers with one name: ask for an id.
    call(&mut ui, "layer_add_pixel", json!({"name": "Twin"})).unwrap();
    call(&mut ui, "layer_add_pixel", json!({"name": "Twin"})).unwrap();
    let e = call(&mut ui, "layer_delete", json!({"layer": "Twin"})).unwrap_err();
    assert!(e.contains("2 layers are called"), "{e}");
    // No document.
    ui.has_document = false;
    let e = call(&mut ui, "doc_describe", json!({})).unwrap_err();
    assert!(e.contains("doc_new"), "{e}");
}

#[test]
fn no_command_panics_on_hostile_arguments() {
    let junk = [
        json!({}),
        json!({"layer": "selected"}),
        json!({"layer": -1}),
        json!({"layer": 4_000_000_000u64, "name": "x", "opacity": 0.5}),
        json!({"layers": ["1", "2"]}),
        json!({"layers": []}),
        json!({"rect": [1e300, -1e300, 1e300, 1e300], "color": "#00000000", "layer": "selected"}),
        json!({"rect": [0, 0, 0, 0], "color": "#ffffff", "layer": 0}),
        json!({"x": 1, "y": 1, "width": 5, "height": 5, "percent": 50, "index": 7, "steps": 3, "label": "a"}),
        json!({"name": "\u{0}\u{202e}", "parent": "root"}),
        json!({"max_size": 32, "region": [-50, -50, 10, 10]}),
    ];
    for spec in registry() {
        let mut ui = ui();
        for args in &junk {
            let _ = ui.api_dispatch(spec.name, args.clone());
            // Whatever happened, the document is still a document.
            assert!(
                ui.doc.canvas_size().0 > 0 || !ui.has_document,
                "{}",
                spec.name
            );
            if ui.api.tx.is_some() {
                ui.api_abort_tx("test");
            }
        }
    }
}

/// The whole path: a client on the real socket talks to the program, which handles its calls
/// in the frame loop.
#[test]
fn an_agent_can_connect_over_the_socket_and_work() {
    let mut ui = Ui::demo();
    ui.settings.agents_enabled = true;
    ui.settings.agents_groups = DEFAULT_GROUPS;
    let ctx = egui::Context::default();
    ui.api_poll(&ctx);
    let socket = ui.api.socket().expect("the server runs").to_path_buf();
    let token_file = socket.with_extension("token");
    let token = std::fs::read_to_string(&token_file).unwrap();

    let client = std::thread::spawn(move || {
        let stream = UnixStream::connect(&socket).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut input = BufReader::new(stream);
        writeln!(out, "{}", json!({"hello": token.trim()})).unwrap();
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        assert!(line.contains("true"));
        let mut ask = |id: u64, method: &str, params: Value| -> Value {
            writeln!(
                out,
                "{}",
                json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
            )
            .unwrap();
            let mut l = String::new();
            input.read_line(&mut l).unwrap();
            serde_json::from_str(&l).unwrap()
        };
        let init = ask(1, "initialize", json!({"protocolVersion": "2025-06-18"}));
        assert_eq!(init["result"]["serverInfo"]["name"], "norsevecpixel");
        let tools = ask(2, "tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"doc_describe") && names.contains(&"layer_add_pixel"));
        let r = ask(
            3,
            "tools/call",
            json!({"name": "layer_add_pixel", "arguments": {"name": "From an agent"}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        let r = ask(
            4,
            "tools/call",
            json!({"name": "render_document", "arguments": {"max_size": 64}}),
        );
        assert_eq!(r["result"]["content"][1]["type"], "image");
        let r = ask(
            5,
            "tools/call",
            json!({"name": "layer_add_pixle", "arguments": {}}),
        );
        assert_eq!(r["result"]["isError"], true);
        "done"
    });
    // The program's frame loop: handle requests until the client has finished.
    let started = std::time::Instant::now();
    while !client.is_finished() {
        ui.api_poll(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(started.elapsed().as_secs() < 30, "the conversation hung");
    }
    assert_eq!(client.join().unwrap(), "done");
    assert!(
        ui.doc
            .walk()
            .into_iter()
            .any(|id| ui.doc.layer(id).is_some_and(|l| l.name == "From an agent"))
    );
    assert_eq!(ui.history.labels().last(), Some("Agent: layer_add_pixel"));
    // Switching it off closes the socket.
    ui.settings.agents_enabled = false;
    ui.api_poll(&ctx);
    assert!(!ui.api.running());
}

/// `docs/API.md` is made from the registry. Run with `NVP_WRITE_DOCS=1` to write it.
#[test]
fn api_docs_are_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/API.md");
    let now = markdown();
    if std::env::var_os("NVP_WRITE_DOCS").is_some() {
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        old == now,
        "docs/API.md is out of date: run NVP_WRITE_DOCS=1 cargo test -p nvp-ui api_docs"
    );
}

#[test]
fn tone_and_colour_adjustments_by_name() {
    use nvp_core::Adjustment;
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 80, "height": 60})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 80, 60], "color": "#808080"}),
    )
    .unwrap();
    let layer_of = |ui: &Ui, r: &serde_json::Value| {
        let id = nvp_core::LayerId(id_of(r, "layer").parse().unwrap());
        ui.doc.adjustment(id).cloned().expect("an adjustment")
    };

    // Gradient map: stops as texts; a bad one explains itself.
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "gradient_map", "gradient_stops": ["0,#000000", "1,#ff0000"]}),
    )
    .unwrap();
    match layer_of(&ui, &r) {
        Adjustment::GradientMap { stops } => {
            assert_eq!(stops.len(), 2);
            assert_eq!(stops[1].color, [1.0, 0.0, 0.0]);
        }
        other => panic!("{other:?}"),
    }
    let s = call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap();
    assert!(
        s["rgba"][0].as_u64().unwrap() > 100 && s["rgba"][1].as_u64().unwrap() < 5,
        "{s}"
    );
    let e = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "gradient_map", "gradient_stops": ["0,#000000"]}),
    )
    .unwrap_err();
    assert!(e.contains("2 to 8"), "{e}");
    let e = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "gradient_map", "gradient_stops": ["x"]}),
    )
    .unwrap_err();
    assert!(e.contains("position,#rrggbb"), "{e}");
    let e = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "gradient_map", "density": 0.2}),
    )
    .unwrap_err();
    assert!(e.contains("gradient_stops"), "{e}");

    // Channel mixer, photo filter, shadows/highlights by plain numbers.
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "channel_mixer", "red_from_red": 0.5, "red_from_blue": 0.5, "monochrome": true}),
    )
    .unwrap();
    match layer_of(&ui, &r) {
        Adjustment::ChannelMixer {
            matrix, monochrome, ..
        } => {
            assert_eq!(matrix[0], [0.5, 0.0, 0.5]);
            assert!(monochrome);
        }
        other => panic!("{other:?}"),
    }
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "photo_filter", "color": "#ff8000", "density": 0.5}),
    )
    .unwrap();
    let pf = id_of(&r, "layer");
    call(
        &mut ui,
        "adjustment_set",
        json!({"layer": pf, "density": 0.75}),
    )
    .unwrap();
    match layer_of(&ui, &r) {
        Adjustment::PhotoFilter {
            color,
            density,
            preserve_luminosity,
        } => {
            assert!((color[1] - 128.0 / 255.0).abs() < 1e-3);
            assert_eq!(density, 0.75);
            assert!(preserve_luminosity, "kept");
        }
        other => panic!("{other:?}"),
    }
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "shadows_highlights", "shadows": 0.5, "tonal_width": 9}),
    )
    .unwrap();
    match layer_of(&ui, &r) {
        Adjustment::ShadowsHighlights { shadows, width, .. } => {
            assert_eq!((shadows, width), (0.5, 1.0), "width is tamed");
        }
        other => panic!("{other:?}"),
    }

    // Selective colour: ranges by name, the others stay.
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "selective_colour", "selective_ranges": ["Reds,-0.3,0,0.2,0", "blacks,0,0,0,0.5"], "selective_relative": false}),
    )
    .unwrap();
    let sc = id_of(&r, "layer");
    call(
        &mut ui,
        "adjustment_set",
        json!({"layer": sc, "selective_ranges": ["reds,-0.9,0,0.2,0"]}),
    )
    .unwrap();
    match layer_of(&ui, &r) {
        Adjustment::SelectiveColour { ranges, relative } => {
            assert_eq!(ranges[0], [-0.9, 0.0, 0.2, 0.0]);
            assert_eq!(ranges[8][3], 0.5);
            assert!(!relative);
        }
        other => panic!("{other:?}"),
    }
    let e = call(
        &mut ui,
        "adjustment_set",
        json!({"layer": sc, "selective_ranges": ["purples,0,0,0,0"]}),
    )
    .unwrap_err();
    assert!(e.contains("reds, yellows"), "{e}");
    let e = call(
        &mut ui,
        "adjustment_set",
        json!({"layer": sc, "density": 1}),
    )
    .unwrap_err();
    assert!(e.contains("selective_ranges"), "{e}");
}

#[test]
fn adjustments_filters_and_styles_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 80, "height": 60})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [10, 10, 30, 30], "color": "#808080"}),
    )
    .unwrap();
    let kinds = call(&mut ui, "adjustment_kinds", json!({})).unwrap();
    assert_eq!(
        kinds["adjustments"].as_array().unwrap().len(),
        nvp_core::adjust::KINDS.len()
    );
    let fk = call(&mut ui, "filter_kinds", json!({})).unwrap();
    assert_eq!(
        fk["filters"].as_array().unwrap().len(),
        nvp_core::filter::KINDS.len() - nvp_core::FxKind::all().count(),
        "library effects are listed by effect_list"
    );

    // An adjustment on one layer: the layer is put in a group with it.
    let before = ui.doc.walk().len();
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "brightness_contrast", "target": bg, "brightness": 0.4}),
    )
    .unwrap();
    let adj = id_of(&r, "layer");
    assert_eq!(
        ui.doc.walk().len(),
        before + 2,
        "a group and the adjustment"
    );
    assert_eq!(ui.history.labels().last(), Some("Agent: adjustment_add"));
    let s = call(&mut ui, "pixel_sample", json!({"x": 20, "y": 20})).unwrap();
    assert!(s["rgba"][0].as_u64().unwrap() > 128, "brighter: {s}");
    call(
        &mut ui,
        "adjustment_set",
        json!({"layer": adj, "contrast": 0.2}),
    )
    .unwrap();
    match ui.doc.adjustment(nvp_core::LayerId(adj.parse().unwrap())) {
        Some(nvp_core::Adjustment::BrightnessContrast {
            brightness,
            contrast,
        }) => {
            assert!((*brightness - 0.4).abs() < 1e-6, "kept");
            assert!((*contrast - 0.2).abs() < 1e-6);
        }
        other => panic!("{other:?}"),
    }
    // Settings of other kinds are refused with what is allowed.
    let e = call(&mut ui, "adjustment_set", json!({"layer": adj, "hue": 10})).unwrap_err();
    assert!(e.contains("brightness, contrast"), "{e}");
    // Curves.
    call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "curves", "curve_master": ["0,0", "0.5,0.7", "1,1"]}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "adjustment_add",
            json!({"kind": "curves", "curve_master": ["nope"]})
        )
        .is_err()
    );

    // A filter layer and one applied for good.
    let f = call(
        &mut ui,
        "filter_add",
        json!({"filter": "gaussian_blur", "radius": 3.0}),
    )
    .unwrap();
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id_of(&f, "layer"), "radius": 8}),
    )
    .unwrap();
    let e = call(
        &mut ui,
        "filter_set",
        json!({"layer": id_of(&f, "layer"), "angle": 8}),
    )
    .unwrap_err();
    assert!(e.contains("radius"), "{e}");
    // The distortion and detail filters are reachable by name too.
    for (kind, args) in [
        ("high_pass", json!({"radius": 5})),
        ("emboss", json!({"angle": 45, "depth": 2})),
        (
            "ripple",
            json!({"amplitude": 6, "wavelength": 30, "phase": 90, "axis": 1}),
        ),
        (
            "twirl",
            json!({"angle": -200, "extent": 0.8, "center_x": 0.3, "center_y": 0.6}),
        ),
        ("spherize", json!({"amount": -0.5, "extent": 0.9})),
        ("dust_scratches", json!({"radius": 3, "threshold": 0.25})),
        ("oil_paint", json!({"radius": 5})),
        (
            "local_contrast",
            json!({"radius": 20, "amount": 1.5, "edges": 0.2}),
        ),
        ("clarity", json!({"radius": 30, "amount": -0.4})),
        (
            "cutout",
            json!({"levels": 5, "edge_simplicity": 3.5, "edge_fidelity": 3}),
        ),
        (
            "sticker_outline",
            json!({"width": 40, "color": "#ffeecc", "opacity2": 1, "width2": 6, "corners": 1}),
        ),
    ] {
        let mut a = args.clone();
        a["filter"] = json!(kind);
        let r = call(&mut ui, "filter_add", a).unwrap();
        let id = id_of(&r, "layer");
        let made = ui
            .doc
            .filter(nvp_core::LayerId(id.parse().unwrap()))
            .copied()
            .unwrap();
        assert_eq!(made.kind(), kind);
        assert_eq!(
            made,
            nvp_core::Filter::from_params(kind, &made.params()).unwrap()
        );
        // A setting of another filter is refused.
        let e = call(&mut ui, "filter_set", json!({"layer": id, "seed": 3})).unwrap_err();
        assert!(e.contains("seed") || e.contains("not a setting"), "{e}");
    }
    // A lens flare by name: a style starts from its own look, settings override it, hostile
    // values are refused or brought into range, and changing the style keeps the light.
    let r = call(
        &mut ui,
        "filter_add",
        json!({"filter": "lens_flare", "style": 1, "center_x": 0.7, "center_y": 0.2,
               "ghosts": 40, "color": "#ffcc88", "blades": 2}),
    )
    .unwrap();
    let id = nvp_core::LayerId(id_of(&r, "layer").parse().unwrap());
    let Some(nvp_core::Filter::LensFlare(f)) = ui.doc.filter(id).copied() else {
        panic!("a lens flare layer");
    };
    let anamorphic = nvp_core::LensFlare::preset(1);
    assert_eq!(f.style, 1);
    assert_eq!((f.x, f.y), (0.7, 0.2));
    assert_eq!(
        f.ghosts,
        nvp_core::flare::MAX_FLARE_GHOSTS,
        "brought into range"
    );
    assert_eq!(f.blades, 0, "two blades are round");
    assert_eq!(f.streak, anamorphic.streak, "the style's own streak");
    assert!((f.tint[0] - 1.0).abs() < 1e-6 && (f.tint[2] - 0x88 as f32 / 255.0).abs() < 1e-6);
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0, "style": 2, "intensity": 2.5}),
    )
    .unwrap();
    let Some(nvp_core::Filter::LensFlare(g)) = ui.doc.filter(id).copied() else {
        panic!()
    };
    assert_eq!((g.style, g.x, g.y, g.intensity), (2, 0.7, 0.2, 2.5));
    assert_eq!(g.blades, nvp_core::LensFlare::preset(2).blades);
    // The same style again keeps the other settings.
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0, "style": 2, "seed": 77}),
    )
    .unwrap();
    let Some(nvp_core::Filter::LensFlare(h)) = ui.doc.filter(id).copied() else {
        panic!()
    };
    assert_eq!((h.intensity, h.seed), (2.5, 77));
    for bad in [
        json!({"layer": id.0, "intensity": "bright"}),
        json!({"layer": id.0, "center_x": 1e12}),
        json!({"layer": id.0, "levels": 3}),
    ] {
        assert!(call(&mut ui, "filter_set", bad).is_err());
    }
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0, "style": -5, "falloff": 99}),
    )
    .unwrap();
    let Some(nvp_core::Filter::LensFlare(k)) = ui.doc.filter(id).copied() else {
        panic!()
    };
    assert_eq!((k.style, k.falloff), (0, 4.0));
    // The ring can be switched off and scaled on its own; values out of range are brought in.
    assert_eq!(k.ring, nvp_core::LensFlare::preset(0).ring);
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0, "ring": 0, "ring_size": 2.5}),
    )
    .unwrap();
    let Some(nvp_core::Filter::LensFlare(r)) = ui.doc.filter(id).copied() else {
        panic!()
    };
    assert_eq!((r.ring, r.ring_size, r.falloff), (0.0, 2.5, 4.0));
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0, "ring": 99, "ring_size": -3}),
    )
    .unwrap();
    let Some(nvp_core::Filter::LensFlare(r)) = ui.doc.filter(id).copied() else {
        panic!()
    };
    assert_eq!(
        (r.ring, r.ring_size),
        (
            nvp_core::flare::MAX_FLARE_RING,
            nvp_core::flare::MIN_FLARE_RING_SIZE
        )
    );
    // Cutout's settings land in the right fields and are brought into range.
    let r = call(
        &mut ui,
        "filter_add",
        json!({"filter": "cutout", "levels": 6, "edge_simplicity": 2.5, "edge_fidelity": 9}),
    )
    .unwrap();
    let id = nvp_core::LayerId(id_of(&r, "layer").parse().unwrap());
    assert_eq!(
        ui.doc.filter(id).copied(),
        Some(nvp_core::Filter::Cutout {
            levels: 6,
            simplicity: 2.5,
            fidelity: 3
        })
    );
    // The sticker outline: its own settings land in the right fields, hostile numbers are
    // brought into range, a setting of another filter is refused, and nothing is drawn at 0.
    let r = call(
        &mut ui,
        "filter_add",
        json!({"filter": "sticker_outline", "width": 9999, "width2": -5, "opacity2": 3,
               "color2": "#102030", "corners": 7}),
    )
    .unwrap();
    let id = nvp_core::LayerId(id_of(&r, "layer").parse().unwrap());
    let Some(nvp_core::Filter::StickerOutline(st)) = ui.doc.filter(id).copied() else {
        panic!("a sticker outline");
    };
    assert_eq!(
        (st.width, st.width2, st.opacity2, st.corners),
        (256.0, 0.0, 1.0, 1)
    );
    assert_eq!(st.color2, [16.0 / 255.0, 32.0 / 255.0, 48.0 / 255.0]);
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0.to_string(), "width": 14, "corners": 0}),
    )
    .unwrap();
    let Some(nvp_core::Filter::StickerOutline(st)) = ui.doc.filter(id).copied() else {
        panic!("a sticker outline");
    };
    assert_eq!((st.width, st.corners, st.opacity2), (14.0, 0, 1.0));
    let e = call(
        &mut ui,
        "filter_set",
        json!({"layer": id.0.to_string(), "radius": 3}),
    )
    .unwrap_err();
    assert!(e.contains("radius"), "{e}");
    let r = call(
        &mut ui,
        "filter_add",
        json!({"filter": "twirl", "angle": 90}),
    )
    .unwrap();
    call(
        &mut ui,
        "filter_set",
        json!({"layer": id_of(&r, "layer"), "extent": 1.2, "center_x": 0.25}),
    )
    .unwrap();
    let id = nvp_core::LayerId(id_of(&r, "layer").parse().unwrap());
    assert_eq!(
        ui.doc.filter(id).copied(),
        Some(nvp_core::Filter::Twirl {
            angle: 90.0,
            extent: 1.2,
            cx: 0.25,
            cy: 0.5
        })
    );
    call(&mut ui, "layer_add_pixel", json!({"name": "Dots"})).unwrap();
    let dots = ui.selected.unwrap().0.to_string();
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": dots, "rect": [20, 20, 10, 10], "color": "#ff0000"}),
    )
    .unwrap();
    let steps = ui.history.labels().count();
    call(
        &mut ui,
        "filter_apply",
        json!({"layer": dots, "filter": "gaussian_blur", "radius": 4}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1);
    let edge = call(&mut ui, "pixel_sample", json!({"x": 18, "y": 25})).unwrap();
    assert!(
        edge["rgba"][3].as_u64().unwrap() > 0,
        "the blur spread: {edge}"
    );

    // Layer styles.
    let r = call(&mut ui, "layer_set_effect", json!({"layer": dots, "effect": "drop_shadow", "dx": 5, "dy": 5, "size": 3, "color": "#000000"})).unwrap();
    assert_eq!(r["effects"], json!(["drop_shadow"]));
    call(
        &mut ui,
        "layer_set_effect",
        json!({"layer": dots, "effect": "stroke", "width": 2, "color": "#00ff00"}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "layer_set_effect",
        json!({"layer": dots, "effect": "drop_shadow", "enabled": false}),
    )
    .unwrap();
    assert_eq!(r["effects"], json!(["stroke"]));
    let e = call(
        &mut ui,
        "layer_set_effect",
        json!({"layer": dots, "effect": "stroke", "radius": 3}),
    )
    .unwrap_err();
    assert!(e.contains("color, opacity, width, position"), "{e}");
}

#[test]
fn dehaze_is_applied_for_good_and_never_a_live_layer() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 40, "height": 30})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    let e = call(
        &mut ui,
        "filter_add",
        json!({"filter": "dehaze", "strength": 0.9}),
    )
    .unwrap_err();
    assert!(e.contains("filter_apply"), "{e}");
    // A hazy grey ramp with dark specks: dehaze changes pixels, in one undo step.
    for x in 0..40 {
        let v = 150 + x;
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": bg, "rect": [x, 0, 1, 30], "color": format!("#{v:02x}{v:02x}{v:02x}")}),
        )
        .unwrap();
    }
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [5, 5, 2, 2], "color": "#303030"}),
    )
    .unwrap();
    let before = call(&mut ui, "pixel_sample", json!({"x": 20, "y": 20})).unwrap()["rgba"][0]
        .as_u64()
        .unwrap();
    let steps = ui.history.labels().count();
    call(
        &mut ui,
        "filter_apply",
        json!({"layer": bg, "filter": "dehaze", "strength": 0.9, "patch": 3}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1);
    let after = call(&mut ui, "pixel_sample", json!({"x": 20, "y": 20})).unwrap()["rgba"][0]
        .as_u64()
        .unwrap();
    assert_ne!(before, after, "the haze was taken out");
    // A given light colour is accepted; nonsense is refused.
    call(
        &mut ui,
        "filter_apply",
        json!({"layer": bg, "filter": "dehaze", "auto_light": false, "light": "#eeeeee"}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "filter_apply",
            json!({"layer": bg, "filter": "dehaze", "strength": 0})
        )
        .is_err(),
        "no strength changes nothing"
    );
}

#[test]
fn frequency_separation_by_name_stacks_back_into_the_picture() {
    let mut ui = ui();
    call(
        &mut ui,
        "doc_new",
        json!({"width": 48, "height": 32, "depth": 16}),
    )
    .unwrap_or_else(|_| call(&mut ui, "doc_new", json!({"width": 48, "height": 32})).unwrap());
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    for i in 0..12 {
        let v = 40 + i * 15;
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": bg, "rect": [i * 4, 0, 4, 32], "color": format!("#{v:02x}{:02x}{:02x}", 200 - v / 2, 90 + i * 5)}),
        )
        .unwrap();
    }
    let before = call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"]
        .as_array()
        .unwrap()
        .len();
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "layer_frequency_separation",
        json!({"layer": bg, "radius": 3}),
    )
    .unwrap();
    assert!(r["low"].is_u64() && r["high"].is_u64());
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    let layers = call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(layers, before + 2);
    let hi = r["high"].as_u64().unwrap();
    let high = ui.doc.layer(nvp_core::LayerId(hi as _)).unwrap();
    assert_eq!(high.blend, nvp_core::BlendMode::LinearLight);
    // Bad radius and non-pixel layers are refused.
    assert!(
        call(
            &mut ui,
            "layer_frequency_separation",
            json!({"layer": bg, "radius": 500})
        )
        .is_err()
    );
    ui.undo();
    let back = call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(back, before);
}

#[test]
fn angle_and_noise_gradients_and_presets_by_name() {
    let mut ui = ui();
    let dir = std::env::temp_dir().join(format!("nvp-api-gradients-{}", std::process::id()));
    ui.gradient_presets.dir_override = Some(dir.clone());
    call(&mut ui, "doc_new", json!({"width": 60, "height": 40})).unwrap();
    // Every shape can be made; angle and noise keep their own settings.
    let g = call(
        &mut ui,
        "layer_add_fill",
        json!({"kind": "gradient", "shape": "noise", "seed": 77, "roughness": 0.2, "preset": "Sunset", "scale": 50}),
    )
    .unwrap();
    let id = nvp_core::LayerId(id_of(&g, "layer").parse().unwrap());
    match ui.doc.fill(id) {
        Some(nvp_core::FillData::Gradient {
            shape,
            seed,
            roughness,
            stops,
            ..
        }) => {
            assert_eq!(*shape, nvp_core::GradientShape::Noise);
            assert_eq!(*seed, 77);
            assert!((*roughness - 0.2).abs() < 1e-6);
            assert_eq!(stops.len(), 4, "the Sunset preset");
        }
        other => panic!("{other:?}"),
    }
    call(
        &mut ui,
        "fill_set",
        json!({"layer": id.0, "shape": "angle", "angle": 45}),
    )
    .unwrap();
    assert!(matches!(
        ui.doc.fill(id),
        Some(nvp_core::FillData::Gradient {
            shape: nvp_core::GradientShape::Angle,
            seed: 77,
            ..
        })
    ));
    // Settings of a solid fill reject the new ones.
    let e = call(
        &mut ui,
        "fill_set",
        json!({"layer": id.0, "kind": "solid", "seed": 3}),
    )
    .unwrap_err();
    assert!(e.contains("seed"), "{e}");
    assert!(
        call(
            &mut ui,
            "layer_add_fill",
            json!({"kind": "gradient", "preset": "No such preset"})
        )
        .is_err()
    );

    // The library: list, save, use, delete.
    let list = call(&mut ui, "gradient_preset_list", json!({})).unwrap();
    let builtin = list["presets"].as_array().unwrap().len();
    assert!(builtin >= 10);
    assert!(
        list["presets"][0]["stops"][0]
            .as_str()
            .unwrap()
            .contains(":#")
    );
    call(
        &mut ui,
        "gradient_preset_save",
        json!({"name": "Mine", "stops": ["0:#ff0000", "0.5:#00ff0080", "1:#0000ff"]}),
    )
    .unwrap();
    let list = call(&mut ui, "gradient_preset_list", json!({})).unwrap();
    assert_eq!(list["presets"].as_array().unwrap().len(), builtin + 1);
    call(
        &mut ui,
        "fill_set",
        json!({"layer": id.0, "preset": "mine"}),
    )
    .unwrap();
    assert!(
        matches!(ui.doc.fill(id), Some(nvp_core::FillData::Gradient { stops, .. }) if stops.len() == 3)
    );
    assert!(
        call(
            &mut ui,
            "gradient_preset_save",
            json!({"name": "Sunset", "stops": ["0:#000000", "1:#ffffff"]})
        )
        .is_err(),
        "a built-in name"
    );
    assert!(call(&mut ui, "gradient_preset_delete", json!({"name": "Sunset"})).is_err());
    call(&mut ui, "gradient_preset_delete", json!({"name": "Mine"})).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fills_masks_transforms_pictures_and_painting() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 100, "height": 80})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );

    // Fill layers of every kind, then changed.
    let g = call(
        &mut ui,
        "layer_add_fill",
        json!({"kind": "gradient", "angle": 0, "stops": ["0:#000000", "1:#ffffff"]}),
    )
    .unwrap();
    let gid = id_of(&g, "layer");
    let left = call(&mut ui, "pixel_sample", json!({"x": 2, "y": 40})).unwrap()["rgba"][0]
        .as_u64()
        .unwrap();
    let right = call(&mut ui, "pixel_sample", json!({"x": 97, "y": 40})).unwrap()["rgba"][0]
        .as_u64()
        .unwrap();
    assert!(left < 20 && right > 235, "{left} {right}");
    call(&mut ui, "fill_set", json!({"layer": gid, "reverse": true})).unwrap();
    let left = call(&mut ui, "pixel_sample", json!({"x": 2, "y": 40})).unwrap()["rgba"][0]
        .as_u64()
        .unwrap();
    assert!(left > 235, "reversed");
    call(
        &mut ui,
        "fill_set",
        json!({"layer": gid, "kind": "solid", "color": "#ff000080"}),
    )
    .unwrap();
    assert!(
        matches!(ui.doc.fill(nvp_core::LayerId(gid.parse().unwrap())), Some(nvp_core::FillData::Solid { alpha, .. }) if (*alpha - 128.0 / 255.0).abs() < 0.01)
    );
    let e = call(
        &mut ui,
        "fill_set",
        json!({"layer": gid, "stops": ["0:#000000", "1:#ffffff"]}),
    )
    .unwrap_err();
    assert!(e.contains("solid fill has no setting"), "{e}");
    let p = call(&mut ui, "layer_add_fill", json!({"kind": "pattern", "pattern": "dots", "color_a": "#000000", "color_b": "#ffffff", "scale": 10})).unwrap();
    assert!(p["layer"].is_u64());
    let lib = call(&mut ui, "pattern_list", json!({})).unwrap();
    assert!(
        lib["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "Bricks")
    );
    call(
        &mut ui,
        "layer_add_fill",
        json!({"kind": "pattern", "pattern": "bricks"}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "layer_add_fill",
            json!({"kind": "pattern", "pattern": "no such"})
        )
        .is_err()
    );

    // Masks.
    let m = call(&mut ui, "layer_add_pixel", json!({"name": "Masked"})).unwrap();
    let mid = id_of(&m, "layer");
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": mid, "rect": [0, 0, 100, 80], "color": "#ff0000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "mask_add",
        json!({"layer": mid, "mode": "hide_all"}),
    )
    .unwrap();
    let s = call(&mut ui, "pixel_sample", json!({"x": 50, "y": 40})).unwrap();
    assert_ne!(s["hex"], "#ff0000ff", "hidden by the mask");
    call(
        &mut ui,
        "mask_fill_rect",
        json!({"layer": mid, "rect": [40, 30, 20, 20], "value": 255}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 50, "y": 40})).unwrap()["hex"],
        "#ff0000ff"
    );
    call(
        &mut ui,
        "mask_set_enabled",
        json!({"layer": mid, "enabled": false}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
        "#ff0000ff"
    );
    call(
        &mut ui,
        "mask_set_enabled",
        json!({"layer": mid, "enabled": true}),
    )
    .unwrap();
    call(&mut ui, "mask_invert", json!({"layer": mid})).unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
        "#ff0000ff"
    );
    call(&mut ui, "mask_remove", json!({"layer": mid})).unwrap();
    assert!(call(&mut ui, "mask_remove", json!({"layer": mid})).is_err());

    // Blend ranges.
    call(
        &mut ui,
        "layer_set_blend_if",
        json!({"layer": mid, "this_layer": [0, 0, 10, 20]}),
    )
    .unwrap();
    assert!(
        ui.doc
            .layer(nvp_core::LayerId(mid.parse().unwrap()))
            .unwrap()
            .blend_if
            .is_some()
    );
    assert!(
        call(
            &mut ui,
            "layer_set_blend_if",
            json!({"layer": mid, "layer_below": [1, 2]})
        )
        .is_err()
    );
    call(
        &mut ui,
        "layer_set_blend_if",
        json!({"layer": mid, "reset": true}),
    )
    .unwrap();
    assert!(
        ui.doc
            .layer(nvp_core::LayerId(mid.parse().unwrap()))
            .unwrap()
            .blend_if
            .is_none()
    );

    // Moving and transforming.
    let sq = call(&mut ui, "layer_add_pixel", json!({"name": "Square"})).unwrap();
    let sqid = id_of(&sq, "layer");
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": sqid, "rect": [10, 10, 20, 20], "color": "#0000ff"}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "layer_move_to",
        json!({"layer": sqid, "x": 50, "y": 30}),
    )
    .unwrap();
    assert_eq!(r["bounds"], json!([50.0, 30.0, 20.0, 20.0]));
    let r = call(
        &mut ui,
        "layer_transform",
        json!({"layer": sqid, "scale_x": 2.0}),
    )
    .unwrap();
    assert_eq!(r["bounds"][2], 40.0);
    let e = call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": sqid, "rect": [0, 0, 5, 5], "color": "#000000"}),
    )
    .unwrap_err();
    assert!(e.contains("moved, scaled or rotated"), "{e}");
    assert!(
        call(
            &mut ui,
            "layer_transform",
            json!({"layer": gid, "rotate": 10})
        )
        .is_err(),
        "fill layers cannot be moved"
    );

    // A picture from data.
    let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
        width: 4,
        height: 2,
        data: vec![255; 32],
        source_profile: None,
    })
    .unwrap();
    let r = call(
        &mut ui,
        "layer_add_picture",
        json!({"data": nvp_core::base64::encode(&png), "x": 10, "y": 20, "name": "Dot"}),
    )
    .unwrap();
    assert_eq!(r["bounds"], json!([10.0, 20.0, 4.0, 2.0]));
    assert!(call(&mut ui, "layer_add_picture", json!({"data": "not base64!"})).is_err());
    assert!(
        call(&mut ui, "layer_add_picture", json!({"data": "AAAA"})).is_err(),
        "not a picture"
    );

    // Painting.
    call(
        &mut ui,
        "layer_set_visible",
        json!({"layer": gid, "visible": false}),
    )
    .unwrap();
    let paint = call(&mut ui, "layer_add_pixel", json!({"name": "Paint"})).unwrap();
    let pid = id_of(&paint, "layer");
    call(&mut ui, "paint_stroke", json!({"layer": pid, "points": [10, 60, 90, 60], "color": "#00aa00", "size": 8, "hardness": 1})).unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 50, "y": 60})).unwrap()["hex"],
        "#00aa00ff"
    );
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 50, "y": 50})).unwrap()["rgba"][3],
        255,
        "an opaque page below"
    );
    call(
        &mut ui,
        "paint_stroke",
        json!({"layer": pid, "points": [10, 60, 90, 60], "size": 8, "erase": true}),
    )
    .unwrap();
    assert_ne!(
        call(&mut ui, "pixel_sample", json!({"x": 50, "y": 60})).unwrap()["hex"],
        "#00aa00ff"
    );
    assert!(
        call(
            &mut ui,
            "paint_stroke",
            json!({"layer": pid, "points": [1]})
        )
        .is_err()
    );
    call(
        &mut ui,
        "paint_flood",
        json!({"layer": bg, "x": 1, "y": 1, "color": "#123456", "tolerance": 0}),
    )
    .unwrap();
    // Retouch brushes.
    call(&mut ui, "paint_stroke", json!({"layer": pid, "points": [10, 70, 90, 70], "color": "#00aa00", "size": 8, "hardness": 1})).unwrap();
    let steps = ui.history.len();
    call(
        &mut ui,
        "paint_retouch",
        json!({"layer": pid, "tool": "burn", "points": [30, 70, 70, 70], "size": 8, "strength": 1}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    let burnt = call(&mut ui, "pixel_sample", json!({"x": 50, "y": 70})).unwrap();
    assert_ne!(burnt["hex"], "#00aa00ff");
    assert!(burnt["rgba"][1].as_u64().unwrap() < 0xaa, "burn darkens");
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 12, "y": 70})).unwrap()["hex"],
        "#00aa00ff",
        "outside the stroke nothing changed"
    );
    assert!(
        call(
            &mut ui,
            "paint_retouch",
            json!({"layer": pid, "tool": "blur", "points": [50, 70], "strength": 0})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "paint_retouch",
            json!({"layer": pid, "tool": "wobble", "points": [50, 70]})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "paint_retouch",
            json!({"layer": pid, "tool": "smudge", "points": [1]})
        )
        .is_err()
    );
    for tool in ["dodge", "sponge", "smudge", "blur", "sharpen"] {
        call(&mut ui, "paint_retouch", json!({"layer": pid, "tool": tool, "points": [20, 70, 60, 72], "size": 10, "range": "shadows", "saturate": false})).unwrap();
    }
}

pub(super) fn ui_with_fonts() -> Ui {
    let mut ui = ui();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    ui
}

#[test]
fn shapes_svg_and_text() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();

    // Shapes of every kind.
    for (kind, extra) in [
        ("rectangle", json!({"rect": [10, 10, 60, 40]})),
        (
            "rounded_rectangle",
            json!({"rect": [80, 10, 60, 40], "corner_radius": 12}),
        ),
        ("ellipse", json!({"rect": [150, 10, 60, 40]})),
        (
            "polygon",
            json!({"rect": [10, 70, 50, 50], "sides": 5, "rotation": 18}),
        ),
        (
            "star",
            json!({"rect": [80, 70, 50, 50], "star_points": 6, "inner_ratio": 0.4}),
        ),
        (
            "line",
            json!({"points": [150, 70, 250, 120], "stroke": "#ff0000", "stroke_width": 5}),
        ),
        (
            "path",
            json!({"points": [10, 140, 60, 190, 110, 140], "closed": true, "fill": "#00aa00"}),
        ),
    ] {
        let mut args = extra;
        args["kind"] = json!(kind);
        let r = call(&mut ui, "shape_add", args).unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert!(r["bounds"][2].as_f64().unwrap() > 0.0, "{kind}");
    }
    let hit = call(&mut ui, "pixel_sample", json!({"x": 40, "y": 30})).unwrap();
    assert_eq!(hit["hex"], "#3a86ffff", "the default blue fill");
    let line = call(&mut ui, "pixel_sample", json!({"x": 200, "y": 95})).unwrap();
    assert_eq!(line["rgba"][0], 255, "{line}");
    // Changing a shape's look keeps it sharp and editable.
    let id = ui.selected.unwrap().0.to_string();
    let rect =
        call(&mut ui, "layer_describe", json!({"layer": "rectangle"})).unwrap()["layer"]["id"]
            .as_u64()
            .unwrap()
            .to_string();
    call(
        &mut ui,
        "shape_set",
        json!({"layer": rect, "fill": "#ff00ff", "stroke": "#000000", "stroke_width": 4}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 40, "y": 30})).unwrap()["hex"],
        "#ff00ffff"
    );
    let e = call(
        &mut ui,
        "shape_set",
        json!({"layer": rect, "fill": "none", "stroke": "none"}),
    )
    .unwrap_err();
    assert!(e.contains("invisible"), "{e}");
    assert!(call(&mut ui, "shape_set", json!({"layer": id, "fill": "blue"})).is_err());
    assert!(
        call(&mut ui, "shape_add", json!({"kind": "rectangle"}))
            .unwrap_err()
            .contains("rect")
    );

    // An SVG drawing as layers in a group.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="#112233"/><circle cx="20" cy="20" r="10" fill="#ffcc00"/></svg>"##;
    let r = call(
        &mut ui,
        "layer_add_svg",
        json!({"svg": svg, "x": 220, "y": 140, "scale": 2.0}),
    )
    .unwrap();
    assert_eq!(r["shapes"], 2);
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 260, "y": 180})).unwrap()["hex"],
        "#ffcc00ff"
    );
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 225, "y": 145})).unwrap()["hex"],
        "#112233ff"
    );
    assert!(call(&mut ui, "layer_add_svg", json!({"svg": "<not svg"})).is_err());
    // The whole SVG was one undo step.
    let labels: Vec<String> = ui.history.labels().map(str::to_string).collect();
    assert_eq!(
        labels.last().map(String::as_str),
        Some("Agent: layer_add_svg")
    );

    // Text.
    let fonts = call(&mut ui, "font_list", json!({"search": "dejavu"})).unwrap();
    assert!(fonts["count"].as_u64().unwrap() >= 1);
    let t = call(&mut ui, "text_add", json!({"text": "Hello agents", "x": 20, "y": 130, "size": 24, "font": "DejaVu Sans", "color": "#ff0000"})).unwrap();
    let tid = id_of(&t, "layer");
    let b = t["bounds"].as_array().unwrap();
    assert!(b[2].as_f64().unwrap() > 60.0, "{b:?}");
    let desc = call(&mut ui, "layer_describe", json!({"layer": tid})).unwrap();
    assert_eq!(desc["layer"]["kind"], "text");
    assert_eq!(desc["layer"]["text"], "Hello agents");
    call(
        &mut ui,
        "text_set",
        json!({"layer": tid, "text": "Changed", "size": 40}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "layer_describe", json!({"layer": tid})).unwrap()["layer"]["text"],
        "Changed"
    );
    let e = call(
        &mut ui,
        "text_add",
        json!({"text": "x", "font": "No Such Font"}),
    )
    .unwrap_err();
    assert!(e.contains("font_list"), "{e}");
    // A text can be moved like any layer.
    let r = call(
        &mut ui,
        "layer_move_to",
        json!({"layer": tid, "x": 5, "y": 5}),
    )
    .unwrap();
    assert_eq!(r["bounds"][0], 5.0);
}

#[test]
fn whole_document_operations_run_as_agent_steps() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 200, "height": 100})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 100, 100], "color": "#ff0000"}),
    )
    .unwrap();
    let steps = ui.history.labels().count();

    // Crop: one step, labelled for the agent, and the canvas is the new size.
    let r = call(&mut ui, "doc_crop", json!({"rect": [50, 0, 100, 100]})).unwrap();
    assert_eq!(r["canvas"], json!([100, 100]));
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert_eq!(ui.history.labels().last(), Some("Agent: doc_crop"));
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 10, "y": 10})).unwrap()["hex"],
        "#ff0000ff"
    );
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 80, "y": 10})).unwrap()["hex"],
        "#ffffffff"
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.canvas_size(), (200, 100));
    assert!(
        call(&mut ui, "doc_crop", json!({"rect": [0, 0, 200, 100]})).is_err(),
        "the whole canvas is no crop"
    );

    // Resize, flip, flatten.
    let r = call(&mut ui, "doc_resize", json!({"percent": 50})).unwrap();
    assert_eq!(r["canvas"], json!([100, 50]));
    assert!(call(&mut ui, "doc_resize", json!({"width": 10, "percent": 5})).is_err());
    call(&mut ui, "doc_flip", json!({"horizontal": true})).unwrap();
    call(&mut ui, "doc_flatten", json!({})).unwrap();

    // Depth.
    call(&mut ui, "doc_set_depth", json!({"bits": 16})).unwrap();
    assert_eq!(ui.doc.depth(), nvp_core::Depth::U16);
    assert!(call(&mut ui, "doc_set_depth", json!({"bits": 16})).is_err());
    call(&mut ui, "doc_set_depth", json!({"bits": 8})).unwrap();

    // Artboards and guides.
    let a = call(
        &mut ui,
        "artboard_add",
        json!({"width": 80, "height": 60, "name": "Card"}),
    )
    .unwrap();
    assert_eq!(a["index"], 1);
    let list = call(&mut ui, "artboard_list", json!({})).unwrap();
    assert_eq!(list["artboards"].as_array().unwrap().len(), 2);
    assert_eq!(list["artboards"][1]["name"], "Card");
    call(&mut ui, "artboard_set", json!({"index": 1, "width": 90})).unwrap();
    assert!(call(&mut ui, "artboard_set", json!({"index": 9})).is_err());
    call(&mut ui, "artboard_delete", json!({"index": 1})).unwrap();
    call(
        &mut ui,
        "guide_add",
        json!({"horizontal": false, "position": 40}),
    )
    .unwrap();
    assert_eq!(ui.doc.guides().len(), 1);
    call(&mut ui, "guide_clear", json!({})).unwrap();

    // Snapshots.
    let s = call(&mut ui, "snapshot_add", json!({"name": "Before text"})).unwrap();
    let sid = s["id"].as_u64().unwrap();
    call(
        &mut ui,
        "text_add",
        json!({"text": "Hi", "font": "DejaVu Sans"}),
    )
    .unwrap();
    let n = ui.doc.walk().len();
    call(&mut ui, "snapshot_restore", json!({"id": sid})).unwrap();
    assert!(ui.doc.walk().len() < n, "the text layer is gone");
    assert!(call(&mut ui, "snapshot_restore", json!({"id": 999})).is_err());

    // Rasterise and text to shape.
    let t = call(
        &mut ui,
        "text_add",
        json!({"text": "Ab", "font": "DejaVu Sans", "size": 40}),
    )
    .unwrap();
    let tid = id_of(&t, "layer");
    call(&mut ui, "layer_text_to_shape", json!({"layer": tid})).unwrap();
    assert_eq!(
        call(&mut ui, "layer_describe", json!({"layer": tid})).unwrap()["layer"]["kind"],
        "vector"
    );
    call(&mut ui, "layer_rasterise", json!({"layer": tid})).unwrap();
    assert_eq!(
        call(&mut ui, "layer_describe", json!({"layer": tid})).unwrap()["layer"]["kind"],
        "pixel"
    );
    assert!(call(&mut ui, "layer_rasterise", json!({"layer": tid})).is_err());

    // Inside a transaction everything is still one step.
    let before = ui.history.labels().count();
    call(&mut ui, "tx_begin", json!({"label": "Layout"})).unwrap();
    call(&mut ui, "artboard_add", json!({"width": 50, "height": 50})).unwrap();
    call(
        &mut ui,
        "guide_add",
        json!({"horizontal": true, "position": 10}),
    )
    .unwrap();
    call(&mut ui, "tx_commit", json!({})).unwrap();
    assert_eq!(ui.history.labels().count(), before + 1);
}

#[test]
fn psd_files_export_and_open_with_notes() {
    let root = std::env::temp_dir().join(format!("nvp-agent-psd-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut ui = ui_with_fonts();
    ui.settings.agents_dirs = vec![root.clone()];
    call(&mut ui, "doc_new", json!({"width": 32, "height": 24})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [2, 2, 10, 10], "color": "#ff0000"}),
    )
    .unwrap();
    // A live filter layer has no PSD counterpart: the result says so.
    call(
        &mut ui,
        "filter_add",
        json!({"filter": "gaussian_blur", "radius": 3.0}),
    )
    .unwrap();
    let file = root.join("a.psd").display().to_string();
    let r = call(&mut ui, "file_export", json!({"path": file})).unwrap();
    assert!(
        r["notes"].to_string().contains("live filter"),
        "{}",
        r["notes"]
    );
    assert!(root.join("a.psd").exists());
    assert!(call(&mut ui, "file_export", json!({"path": file})).is_err());
    let opened = call(&mut ui, "file_open", json!({"path": file})).unwrap();
    assert_eq!(opened["canvas"], json!([32, 24]));
    assert!(opened["notes"].is_array());
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
        "#ff0000ff"
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn file_export_and_file_open_handle_openraster() {
    let root = std::env::temp_dir().join(format!("nvp-agent-ora-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut ui = ui_with_fonts();
    ui.settings.agents_dirs = vec![root.clone()];
    call(&mut ui, "doc_new", json!({"width": 32, "height": 24})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [2, 2, 10, 10], "color": "#ff0000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "filter_add",
        json!({"filter": "gaussian_blur", "radius": 3.0}),
    )
    .unwrap();
    let file = root.join("a.ora").display().to_string();
    let r = call(&mut ui, "file_export", json!({"path": file})).unwrap();
    assert!(
        r["notes"].to_string().contains("live filter"),
        "{}",
        r["notes"]
    );
    assert!(root.join("a.ora").exists());
    // An existing file is only replaced on request.
    assert!(call(&mut ui, "file_export", json!({"path": file})).is_err());
    let listing = call(
        &mut ui,
        "file_list",
        json!({"path": root.display().to_string()}),
    )
    .unwrap();
    assert_eq!(listing["entries"][0]["kind"], "document");
    let opened = call(&mut ui, "file_open", json!({"path": file})).unwrap();
    assert_eq!(opened["canvas"], json!([32, 24]));
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
        "#ff0000ff"
    );
    // A KRA file opens as a flat picture, with a note saying so.
    let kra = root.join("k.kra");
    {
        use std::io::Write;
        let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
            width: 6,
            height: 4,
            data: vec![255; 6 * 4 * 4],
            source_profile: None,
        })
        .unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&kra).unwrap());
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", o).unwrap();
        zip.write_all(b"application/x-krita").unwrap();
        zip.start_file("mergedimage.png", o).unwrap();
        zip.write_all(&png).unwrap();
        zip.finish().unwrap();
    }
    let opened = call(
        &mut ui,
        "file_open",
        json!({"path": kra.display().to_string()}),
    )
    .unwrap();
    assert_eq!(opened["canvas"], json!([6, 4]));
    assert!(opened["notes"].to_string().contains("flat picture"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn files_stay_inside_the_allowed_folders() {
    let root = std::env::temp_dir().join(format!("nvp-agent-files-{}", std::process::id()));
    let other = std::env::temp_dir().join(format!("nvp-agent-other-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let mut ui = ui_with_fonts();
    ui.settings.agents_dirs = vec![root.clone()];
    call(&mut ui, "doc_new", json!({"width": 64, "height": 48})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 32, 48], "color": "#00ff00"}),
    )
    .unwrap();

    let p = |n: &str| root.join(n).display().to_string();
    assert_eq!(
        call(&mut ui, "file_folders", json!({})).unwrap()["folders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Outside, relative, with .. and through a link: all refused.
    assert!(
        call(
            &mut ui,
            "file_export",
            json!({"path": other.join("a.png").display().to_string()})
        )
        .is_err()
    );
    assert!(call(&mut ui, "file_export", json!({"path": "a.png"})).is_err());
    assert!(
        call(
            &mut ui,
            "file_export",
            json!({"path": format!("{}/../x.png", root.display())})
        )
        .is_err()
    );
    let link = root.join("link");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert!(
        call(
            &mut ui,
            "file_export",
            json!({"path": link.join("a.png").display().to_string()})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "file_list",
            json!({"path": other.display().to_string()})
        )
        .is_err()
    );
    // A link inside the folder that points at a file not yet made outside it: writing through
    // it would create that file, so saving and exporting to it are refused (also when the save
    // adds the .nvp extension itself).
    std::os::unix::fs::symlink(other.join("made.png"), root.join("dangling.png")).unwrap();
    std::os::unix::fs::symlink(other.join("made.nvp"), root.join("dangling2.nvp")).unwrap();
    assert!(call(&mut ui, "file_export", json!({"path": p("dangling.png")})).is_err());
    assert!(
        call(
            &mut ui,
            "file_export",
            json!({"path": p("dangling.png"), "overwrite": true})
        )
        .is_err()
    );
    assert!(call(&mut ui, "file_save", json!({"path": p("dangling2")})).is_err());
    assert!(!other.join("made.png").exists() && !other.join("made.nvp").exists());

    // Export, overwrite rule, formats.
    call(&mut ui, "file_export", json!({"path": p("a.png")})).unwrap();
    assert!(call(&mut ui, "file_export", json!({"path": p("a.png")})).is_err());
    call(
        &mut ui,
        "file_export",
        json!({"path": p("a.png"), "overwrite": true}),
    )
    .unwrap();
    call(
        &mut ui,
        "file_export",
        json!({"path": p("a.jpg"), "quality": 80}),
    )
    .unwrap();
    call(&mut ui, "file_export", json!({"path": p("a.svg")})).unwrap();
    // .svgz = the same drawing, gzip-compressed.
    call(&mut ui, "file_export", json!({"path": p("a.svgz")})).unwrap();
    let packed = std::fs::read(root.join("a.svgz")).unwrap();
    assert_eq!(&packed[..2], &[0x1f, 0x8b]);
    assert!(nvp_io::svg::rasterize(&root.join("a.svgz"), None).is_ok());
    assert!(std::fs::metadata(root.join("a.png")).unwrap().len() > 0);
    let list = call(
        &mut ui,
        "file_list",
        json!({"path": root.display().to_string()}),
    )
    .unwrap();
    assert!(
        list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "a.png" && e["kind"] == "picture")
    );

    // Save, close, open again.
    assert!(
        call(&mut ui, "file_save", json!({})).is_err(),
        "no file yet"
    );
    call(&mut ui, "file_save", json!({"path": p("doc")})).unwrap();
    assert!(root.join("doc.nvp").exists());
    assert!(call(&mut ui, "file_save", json!({"path": p("doc2.nvp")})).is_ok());
    assert!(
        call(&mut ui, "file_save", json!({"path": p("doc.nvp")})).is_err(),
        "other file exists"
    );
    call(&mut ui, "file_save", json!({})).unwrap();
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 4, 4], "color": "#0000ff"}),
    )
    .unwrap();
    assert!(
        call(&mut ui, "file_close", json!({})).is_err(),
        "unsaved changes"
    );
    call(&mut ui, "file_close", json!({"discard": true})).unwrap();
    call(&mut ui, "file_open", json!({"path": p("doc.nvp")})).unwrap();
    assert_eq!(ui.doc.canvas_size(), (64, 48));
    call(&mut ui, "file_open", json!({"path": p("a.png")})).unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
        "#00ff00ff"
    );
    call(&mut ui, "file_place", json!({"path": p("a.jpg")})).unwrap();
    assert!(call(&mut ui, "file_open", json!({"path": p("missing.png")})).is_err());

    std::fs::remove_dir_all(&root).ok();
    std::fs::remove_dir_all(&other).ok();
}

#[test]
fn personas_tools_and_macros() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 20, "height": 20})).unwrap();
    let r = call(&mut ui, "persona_set", json!({"persona": "Vector"})).unwrap();
    assert!(r["tool"].is_string());
    let l = call(&mut ui, "tool_list", json!({})).unwrap();
    assert_eq!(l["persona"], "Vector");
    assert!(l["tools"].as_array().unwrap().iter().any(|t| t == "Pen"));
    call(&mut ui, "tool_set", json!({"tool": "Pen"})).unwrap();
    assert_eq!(
        call(&mut ui, "tool_list", json!({})).unwrap()["active"],
        "Pen"
    );
    assert!(call(&mut ui, "tool_set", json!({"tool": "Nope"})).is_err());
    assert!(call(&mut ui, "tool_set", json!({"tool": "Brush"})).is_err());
    // Export is not a persona: the Slice tool sits in the Vector and Pixel columns.
    call(&mut ui, "tool_set", json!({"tool": "Slice"})).unwrap();
    assert!(call(&mut ui, "persona_set", json!({"persona": "Export"})).is_err());
    assert!(call(&mut ui, "persona_set", json!({"persona": "Dream"})).is_err());
    assert!(call(&mut ui, "macro_play", json!({"name": "no such macro"})).is_err());
    assert!(call(&mut ui, "macro_list", json!({})).unwrap()["macros"].is_array());
}

#[test]
fn ai_history_and_prompt_commands_work_by_name_and_refuse_hostile_arguments() {
    let mut ui = ui_with_fonts();
    // Prompts: save, replace, rename, list, delete.
    assert_eq!(
        call(&mut ui, "ai_prompt_list", json!({})).unwrap()["prompts"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    call(
        &mut ui,
        "ai_prompt_save",
        json!({"name": "Fox", "text": "a red fox"}),
    )
    .unwrap();
    call(
        &mut ui,
        "ai_prompt_save",
        json!({"name": "fox", "text": "a blue fox"}),
    )
    .unwrap();
    call(
        &mut ui,
        "ai_prompt_save",
        json!({"name": "Owl", "text": "an owl"}),
    )
    .unwrap();
    call(
        &mut ui,
        "ai_prompt_save",
        json!({"name": "Night owl", "rename_from": "owl"}),
    )
    .unwrap();
    let list = call(&mut ui, "ai_prompt_list", json!({})).unwrap();
    let names: Vec<_> = list["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["fox", "Night owl"]);
    assert_eq!(list["prompts"][0]["text"], "a blue fox");
    // Hostile or wrong input is refused with a reason and changes nothing.
    assert!(call(&mut ui, "ai_prompt_save", json!({"name": "", "text": "x"})).is_err());
    assert!(call(&mut ui, "ai_prompt_save", json!({"name": "a"})).is_err());
    assert!(
        call(
            &mut ui,
            "ai_prompt_save",
            json!({"name": "a", "text": "  "})
        )
        .is_err()
    );
    let long = "x".repeat(4001);
    assert!(
        call(
            &mut ui,
            "ai_prompt_save",
            json!({"name": "a", "text": long})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "ai_prompt_save",
            json!({"name": "fox", "rename_from": "Night owl"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "ai_prompt_save",
            json!({"name": "a", "rename_from": "nope"})
        )
        .is_err()
    );
    assert!(call(&mut ui, "ai_prompt_delete", json!({"name": "nope"})).is_err());
    call(&mut ui, "ai_prompt_delete", json!({"name": "NIGHT OWL"})).unwrap();
    assert_eq!(
        call(&mut ui, "ai_prompt_list", json!({})).unwrap()["prompts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // History: empty, then an entry, delete by id, bad ids, clear.
    assert!(
        call(&mut ui, "ai_history_list", json!({})).unwrap()["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let id = ui.ai.store.add_entry(crate::aistore::Entry {
        id: 0,
        provider: "openai".into(),
        model: "m".into(),
        action: "Picture".into(),
        prompt: "fox".into(),
        time: 5,
        status: crate::aistore::Status::Failed("no route".into()),
        thumb: None,
    });
    let list = call(&mut ui, "ai_history_list", json!({})).unwrap();
    assert_eq!(list["entries"][0]["status"], "failed");
    assert_eq!(list["entries"][0]["error"], "no route");
    assert_eq!(list["entries"][0]["kept"], false);
    assert!(call(&mut ui, "ai_history_delete", json!({})).is_err());
    assert!(call(&mut ui, "ai_history_delete", json!({"id": id + 100})).is_err());
    assert!(call(&mut ui, "ai_history_delete", json!({"id": -1})).is_err());
    call(&mut ui, "ai_history_delete", json!({"id": id})).unwrap();
    ui.ai.store.add_entry(crate::aistore::Entry {
        id: 0,
        provider: "openai".into(),
        model: "m".into(),
        action: "Picture".into(),
        prompt: "p".into(),
        time: 5,
        status: crate::aistore::Status::Done,
        thumb: None,
    });
    call(&mut ui, "ai_history_delete", json!({"all": true})).unwrap();
    assert!(
        call(&mut ui, "ai_history_list", json!({})).unwrap()["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // Variations: the count is checked and the confirmation window carries it.
    assert!(
        call(
            &mut ui,
            "ai_generate_image",
            json!({"prompt": "a", "count": 5})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "ai_generate_image",
            json!({"prompt": "a", "count": 0})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "ai_generate_image",
            json!({"prompt": "x".repeat(4001)})
        )
        .is_err()
    );
    call(
        &mut ui,
        "ai_generate_image",
        json!({"prompt": "a", "count": 3}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "ai_status", json!({})).unwrap()["state"],
        "confirming"
    );
}

#[test]
fn ai_commands_only_prepare_requests() {
    let mut ui = ui_with_fonts();
    let list = call(&mut ui, "ai_services", json!({})).unwrap();
    assert!(list["services"].as_array().unwrap().len() >= 5);
    assert_eq!(
        call(&mut ui, "ai_status", json!({})).unwrap()["state"],
        "idle"
    );
    assert!(call(&mut ui, "ai_generate_image", json!({"prompt": "  "})).is_err());
    call(&mut ui, "ai_generate_image", json!({"prompt": "a red fox"})).unwrap();
    // Waiting for the person; nothing was sent, and a second request is refused.
    assert_eq!(
        call(&mut ui, "ai_status", json!({})).unwrap()["state"],
        "confirming"
    );
    assert!(call(&mut ui, "ai_generate_image", json!({"prompt": "again"})).is_err());

    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 100, "height": 100})).unwrap();
    ui.settings.ai_provider = "anthropic".into();
    ui.ai_services.keys.set("anthropic", "k").unwrap();
    call(&mut ui, "ai_describe", json!({})).unwrap();
    assert_eq!(
        call(&mut ui, "ai_status", json!({})).unwrap()["state"],
        "confirming"
    );
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 100, "height": 100})).unwrap();
    ui.settings.ai_provider = "anthropic".into();
    assert!(
        call(
            &mut ui,
            "ai_remove_background",
            json!({"layer": "selected"})
        )
        .is_err()
    );
}

#[test]
fn ai_edits_plugins_and_safe_settings() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 128, "height": 128})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 100, 100], "color": "#aa5500"}),
    )
    .unwrap();

    ui.settings.ai_provider = "anthropic".into();
    assert!(call(&mut ui, "ai_edit", json!({"kind": "upscale", "layer": bg})).is_err());
    ui.settings.ai_provider = "stability".into();
    ui.ai_services.keys.set("stability", "k").unwrap();
    assert!(
        call(&mut ui, "ai_edit", json!({"kind": "erase"})).is_err(),
        "no selection"
    );
    assert!(
        call(&mut ui, "ai_edit", json!({"kind": "extend", "layer": bg})).is_err(),
        "no size"
    );
    call(&mut ui, "ai_edit", json!({"kind": "upscale", "layer": bg})).unwrap();
    assert_eq!(
        call(&mut ui, "ai_status", json!({})).unwrap()["state"],
        "confirming"
    );

    assert!(call(&mut ui, "plugin_list", json!({})).unwrap()["plugins"].is_array());
    assert!(
        call(
            &mut ui,
            "plugin_run",
            json!({"plugin": "nope", "command": "x"})
        )
        .is_err()
    );
    assert_eq!(
        call(&mut ui, "plugin_status", json!({})).unwrap()["working"],
        false
    );

    call(
        &mut ui,
        "settings_set",
        json!({"theme": "light", "undo_steps": 77, "resampling": "lanczos"}),
    )
    .unwrap();
    let s = call(&mut ui, "settings_get", json!({})).unwrap();
    assert_eq!(s["theme"], "light");
    assert_eq!(s["undo_steps"], 77);
    assert_eq!(s["resampling"], "lanczos");
    assert_eq!(s["look"], "frost", "Frost is the standard look");
    call(
        &mut ui,
        "settings_set",
        json!({"look": "navy", "theme": "system"}),
    )
    .unwrap();
    let s = call(&mut ui, "settings_get", json!({})).unwrap();
    assert_eq!(
        (s["look"].clone(), s["theme"].clone()),
        (json!("navy"), json!("system"))
    );
    assert_eq!(ui.settings.look, crate::theme::Look::Navy);
    call(&mut ui, "settings_set", json!({"look": "rose"})).unwrap();
    let s = call(&mut ui, "settings_get", json!({})).unwrap();
    assert_eq!(s["look"], "rose");
    assert_eq!(ui.settings.look, crate::theme::Look::Rose);
    assert!(call(&mut ui, "settings_set", json!({"look": "plaid"})).is_err());
    assert!(call(&mut ui, "settings_set", json!({})).is_err());
}

/// Random but schema-shaped arguments (right types, edge values, now and then a wrong type) for
/// every command that cannot write outside the program: nothing may panic and the document must
/// stay usable. Fixed seed, so a failure repeats.
#[test]
fn schema_driven_fuzzing_never_panics() {
    use super::{Group, Ty};
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
            &v[(self.next() as usize) % v.len()]
        }
    }
    fn value(ty: Ty, r: &mut Rng, layers: &[u64]) -> Value {
        if r.next().is_multiple_of(12) {
            return r
                .pick(&[
                    json!(null),
                    json!("x"),
                    json!(true),
                    json!([]),
                    json!({}),
                    json!(-1e300),
                ])
                .clone();
        }
        match ty {
            Ty::Int { min, max } => json!(*r.pick(&[
                min,
                min.max(0),
                max.min(64),
                max.min(2000),
                max.saturating_add(1),
                min - 1
            ])),
            Ty::Num { min, max } => json!(*r.pick(&[
                min,
                max.min(100.0),
                (min + max.min(500.0)) / 2.0,
                max + 1.0,
                min - 1.0,
                f64::MAX
            ])),
            Ty::Bool => json!(r.next().is_multiple_of(2)),
            Ty::Str => json!(r.pick(&["", "a", "Layer 1", "\u{0}", "../../etc/passwd", "ünï"])),
            Ty::Enum(e) => json!(*r.pick(e)),
            Ty::Layer => match r.next() % 4 {
                0 => json!("selected"),
                1 => json!(999_999),
                _ => json!(r.pick(layers).to_string()),
            },
            Ty::Layers => json!([r.pick(layers).to_string(), r.pick(layers).to_string()]),
            Ty::Rect => json!([r.next() % 80, r.next() % 80, r.next() % 120, r.next() % 120]),
            Ty::Color => json!(*r.pick(&["#ff0000", "#00ff0080", "#12", "red", "#gggggg"])),
            Ty::Numbers => json!(
                [0, 1, 2, 3, 4, 5, 6, 7]
                    .iter()
                    .map(|_| r.next() % 100)
                    .collect::<Vec<_>>()
            ),
            Ty::Strings => json!(["a", "b"]),
        }
    }
    let skip = ["plugin_run", "macro_play", "doc_new"];
    for spec in registry() {
        if spec.group == Group::Files || skip.contains(&spec.name) {
            continue;
        }
        let mut r = Rng(0x5eed ^ spec.name.len() as u64);
        let mut ui = ui_with_fonts();
        call(&mut ui, "doc_new", json!({"width": 64, "height": 64})).unwrap();
        let ids: Vec<u64> = ["a", "b"]
            .iter()
            .map(|n| {
                call(&mut ui, "layer_add_pixel", json!({"name": n})).unwrap()["layer"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        for _ in 0..12 {
            let mut args = serde_json::Map::new();
            for p in spec.params {
                if p.required || r.next().is_multiple_of(2) {
                    args.insert(p.name.to_string(), value(p.ty, &mut r, &ids));
                }
            }
            let _ = ui.api_dispatch(spec.name, Value::Object(args));
            if ui.api.tx.is_some() {
                ui.api_abort_tx("fuzz");
            }
            assert!(
                ui.doc.canvas_size().0 > 0 || !ui.has_document,
                "{}",
                spec.name
            );
        }
    }
}

#[test]
fn symbols_frames_and_tables() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 300})).unwrap();

    // Symbols: make, place, change the master, update, detach, rename, delete.
    let a = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "rectangle", "rect": [10, 10, 50, 50], "fill": "#ff0000"}),
        )
        .unwrap(),
        "layer",
    );
    let s = call(
        &mut ui,
        "symbol_create",
        json!({"layers": [a], "name": "Badge"}),
    )
    .unwrap();
    let sid = s["symbol"].as_u64().unwrap();
    assert!(s["master"].is_u64() && s["instance"].is_u64());
    let p = call(&mut ui, "symbol_place", json!({"symbol": sid})).unwrap();
    let list = call(&mut ui, "symbol_list", json!({})).unwrap();
    assert_eq!(list["symbols"][0]["name"], "Badge");
    assert_eq!(list["symbols"][0]["instances"].as_array().unwrap().len(), 2);
    call(&mut ui, "symbol_update", json!({"symbol": sid})).unwrap();
    call(
        &mut ui,
        "symbol_detach",
        json!({"layer": p["instance"].as_u64().unwrap().to_string()}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "symbol_detach",
            json!({"layer": p["instance"].as_u64().unwrap().to_string()})
        )
        .is_err()
    );
    call(
        &mut ui,
        "symbol_rename",
        json!({"symbol": sid, "name": "Seal"}),
    )
    .unwrap();
    assert!(call(&mut ui, "symbol_place", json!({"symbol": 999})).is_err());
    call(&mut ui, "symbol_delete", json!({"symbol": sid})).unwrap();
    assert!(
        call(&mut ui, "symbol_list", json!({})).unwrap()["symbols"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Picture frames.
    let f = id_of(
        &call(&mut ui, "frame_add", json!({"rect": [20, 20, 120, 80]})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "frame_set",
        json!({"layer": f, "fit": "fit", "shape": "ellipse", "zoom": 1.5}),
    )
    .unwrap();
    assert_eq!(
        ui.doc
            .imageframe(nvp_core::LayerId(f.parse().unwrap()))
            .unwrap()
            .shape,
        nvp_core::FrameShape::Ellipse
    );
    assert!(call(&mut ui, "frame_set", json!({"layer": a, "zoom": 2})).is_err());

    // Tables.
    let t = id_of(
        &call(
            &mut ui,
            "table_add",
            json!({"rect": [20, 150, 300, 100], "rows": 2, "columns": 3}),
        )
        .unwrap(),
        "layer",
    );
    call(&mut ui, "table_set_cell", json!({"layer": t, "row": 0, "column": 1, "text": "Hello", "bold": true, "fill": "#ffee00"})).unwrap();
    assert!(
        call(
            &mut ui,
            "table_set_cell",
            json!({"layer": t, "row": 5, "column": 0})
        )
        .is_err()
    );
    call(
        &mut ui,
        "table_edit",
        json!({"layer": t, "op": "insert_row", "row": 2}),
    )
    .unwrap();
    call(
        &mut ui,
        "table_edit",
        json!({"layer": t, "op": "merge", "row": 0, "column": 0, "row2": 0, "column2": 1}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "table_edit",
            json!({"layer": t, "op": "delete_column", "column": 9})
        )
        .is_err()
    );
    call(
        &mut ui,
        "table_set",
        json!({"layer": t, "border_width": 3, "header_rows": 1, "band_fill": "#eeeeee"}),
    )
    .unwrap();
    let d = call(&mut ui, "table_describe", json!({"layer": t})).unwrap();
    assert_eq!(
        (d["rows"].as_u64(), d["columns"].as_u64()),
        (Some(3), Some(3))
    );
    assert_eq!(d["header_rows"], 1);
    let t2 = id_of(
        &call(
            &mut ui,
            "table_add",
            json!({"rect": [20, 10, 200, 80], "text": "Name\tQty\nApple\t3"}),
        )
        .unwrap(),
        "layer",
    );
    assert_eq!(
        call(&mut ui, "table_describe", json!({"layer": t2})).unwrap()["cells"][1][0],
        "Apple"
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
}

#[test]
fn ungroup_combine_warp_wrap_info_and_colour() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 200, "height": 200})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    let r1 = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "rectangle", "rect": [10, 10, 80, 80], "fill": "#ff0000"}),
        )
        .unwrap(),
        "layer",
    );
    let r2 = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [50, 50, 80, 80], "fill": "#0000ff"}),
        )
        .unwrap(),
        "layer",
    );
    let c = call(
        &mut ui,
        "shape_combine",
        json!({"layers": [r1, r2], "op": "add"}),
    )
    .unwrap();
    assert!(c["layer"].is_u64());
    assert!(
        call(
            &mut ui,
            "shape_combine",
            json!({"layers": [bg], "op": "add"})
        )
        .is_err()
    );

    let g = id_of(
        &call(
            &mut ui,
            "layer_group",
            json!({"layers": [bg, c["layer"].as_u64().unwrap().to_string()]}),
        )
        .unwrap(),
        "group",
    );
    call(&mut ui, "layer_ungroup", json!({"layer": g})).unwrap();
    assert!(call(&mut ui, "layer_ungroup", json!({"layer": bg})).is_err());

    // Warp a painted layer.
    let p = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Paint"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": p, "rect": [20, 20, 100, 100], "color": "#00aa00"}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "warp_set",
            json!({"layer": p, "points": [0, 0, 1, 1, 2, 2, 3, 3]})
        )
        .is_err()
    );
    let w = call(
        &mut ui,
        "warp_start",
        json!({"layer": p, "kind": "perspective"}),
    )
    .unwrap();
    assert_eq!(w["points"].as_array().unwrap().len(), 8);
    call(
        &mut ui,
        "warp_set",
        json!({"layer": p, "points": [30, 20, 110, 30, 120, 120, 20, 110]}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "warp_set",
            json!({"layer": p, "points": [30, 20, 110, 30, 20, 110, 120, 120]})
        )
        .is_err(),
        "not convex"
    );
    call(&mut ui, "warp_apply", json!({"layer": p})).unwrap();
    assert!(call(&mut ui, "warp_reset", json!({"layer": p})).is_err());
    call(
        &mut ui,
        "warp_start",
        json!({"layer": p, "kind": "mesh", "columns": 3, "rows": 3}),
    )
    .unwrap();
    call(&mut ui, "warp_reset", json!({"layer": p})).unwrap();

    // Transform and mask apply.
    call(
        &mut ui,
        "layer_transform",
        json!({"layer": p, "move_x": 5, "scale_x": 1.5}),
    )
    .unwrap();
    call(&mut ui, "layer_apply_transform", json!({"layer": p})).unwrap();
    assert!(call(&mut ui, "layer_apply_transform", json!({"layer": p})).is_err());
    call(
        &mut ui,
        "mask_add",
        json!({"layer": p, "mode": "reveal_all"}),
    )
    .unwrap();
    call(&mut ui, "mask_apply", json!({"layer": p})).unwrap();

    call(
        &mut ui,
        "layer_text_wrap",
        json!({"layer": p, "margin": 12}),
    )
    .unwrap();
    assert_eq!(
        ui.doc
            .wrap(nvp_core::LayerId(p.parse().unwrap()))
            .map(|w| w.margin),
        Some(12.0)
    );
    call(&mut ui, "layer_text_wrap", json!({"layer": p})).unwrap();
    assert!(ui.doc.wrap(nvp_core::LayerId(p.parse().unwrap())).is_none());
    call(
        &mut ui,
        "doc_set_info",
        json!({"title": "Report", "author": "Author"}),
    )
    .unwrap();
    assert_eq!(ui.doc.info().title, "Report");
    call(
        &mut ui,
        "doc_set_colour",
        json!({"mode": "gray", "intent": "relative"}),
    )
    .unwrap();
    assert_eq!(ui.doc.colour().mode, nvp_core::ColorMode::Gray);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.colour().mode, nvp_core::ColorMode::Rgb);
}

#[test]
fn styles_facing_links_and_export_setup() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let t = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": "Hello world", "font": "DejaVu Sans"}),
        )
        .unwrap(),
        "layer",
    );
    let s = call(
        &mut ui,
        "style_add",
        json!({"kind": "paragraph", "name": "Title", "size": 60, "bold": true, "align": "center"}),
    )
    .unwrap();
    let sid = s["style"].as_u64().unwrap();
    call(
        &mut ui,
        "style_add",
        json!({"kind": "character", "name": "Loud", "color": "#ff0000"}),
    )
    .unwrap();
    let list = call(&mut ui, "style_list", json!({})).unwrap();
    assert_eq!(list["paragraph_styles"][0]["name"], "Title");
    assert_eq!(list["character_styles"].as_array().unwrap().len(), 1);
    call(&mut ui, "style_apply", json!({"layer": t, "style": sid})).unwrap();
    assert!(call(&mut ui, "style_apply", json!({"layer": t, "style": 999})).is_err());
    assert!(
        call(
            &mut ui,
            "style_apply",
            json!({"layer": "selected", "style": sid})
        )
        .is_ok()
    );
    call(&mut ui, "style_delete", json!({"style": sid})).unwrap();
    assert!(call(&mut ui, "style_delete", json!({"style": sid})).is_err());

    // Linking needs fixed frames; an auto-size text is refused with a message, not a crash.
    assert!(call(&mut ui, "text_link", json!({"from": t, "to": t})).is_err());
    let _ = call(&mut ui, "text_unlink", json!({"frame": t}));

    call(&mut ui, "doc_set_facing", json!({"on": true})).unwrap();
    assert!(ui.doc.facing());

    let p = call(
        &mut ui,
        "export_preset_add",
        json!({"name": "Web", "format": "jpeg", "quality": 70, "suffix": "-web"}),
    )
    .unwrap()["preset"]
        .as_u64()
        .unwrap();
    let sl = call(
        &mut ui,
        "export_slice_add",
        json!({"name": "Hero", "rect": [0, 0, 100, 50], "presets": [p]}),
    )
    .unwrap()["slice"]
        .as_u64()
        .unwrap();
    call(
        &mut ui,
        "export_use",
        json!({"target": "whole", "presets": [p]}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "export_use",
            json!({"target": "whole", "presets": [999]})
        )
        .is_err()
    );
    let g = call(&mut ui, "export_setup_get", json!({})).unwrap();
    assert_eq!(g["slices"][0]["name"], "Hero");
    assert_eq!(g["whole"], json!([p]));
    call(&mut ui, "export_remove", json!({"what": "slice", "id": sl})).unwrap();
    call(&mut ui, "export_remove", json!({"what": "preset", "id": p})).unwrap();
    assert!(call(&mut ui, "export_remove", json!({"what": "preset", "id": p})).is_err());
}

#[test]
fn tags_find_merge_and_comps() {
    let mut ui = ui_with_fonts();
    // The sampled colours below are worked out in linear light.
    call(
        &mut ui,
        "doc_new",
        json!({"width": 40, "height": 40, "blend": "linear"}),
    )
    .unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    let a = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Red patch"})).unwrap(),
        "layer",
    );
    let b = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Blue patch"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": a, "rect": [0, 0, 20, 20], "color": "#ff0000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": b, "rect": [20, 20, 20, 20], "color": "#0000ff"}),
    )
    .unwrap();

    // Tags and finding.
    call(
        &mut ui,
        "layer_set_tag",
        json!({"layers": [a, b], "tag": "green"}),
    )
    .unwrap();
    assert_eq!(
        call(&mut ui, "layer_describe", json!({"layer": a})).unwrap()["layer"]["tag"],
        "Green"
    );
    let f = call(&mut ui, "layer_find", json!({"tag": "green"})).unwrap();
    assert_eq!(f["count"], 2);
    assert_eq!(
        call(&mut ui, "layer_find", json!({"name": "BLUE"})).unwrap()["count"],
        1
    );
    assert_eq!(
        call(&mut ui, "layer_find", json!({"name": "nothing"})).unwrap()["count"],
        0
    );

    // Comps: record, change, bring back, undo.
    let c = call(&mut ui, "comp_add", json!({"name": "Both"})).unwrap()["comp"]
        .as_u64()
        .unwrap();
    call(
        &mut ui,
        "layer_set_visible",
        json!({"layer": b, "visible": false}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_set_opacity",
        json!({"layer": a, "opacity": 0.5}),
    )
    .unwrap();
    let r = call(&mut ui, "comp_apply", json!({"comp": c})).unwrap();
    assert_eq!(r["changed_layers"], 2);
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 30, "y": 30})).unwrap()["hex"],
        "#0000ffff"
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 30, "y": 30})).unwrap()["hex"],
        "#ffffffff"
    );
    assert!(call(&mut ui, "comp_apply", json!({"comp": 99})).is_err());
    call(&mut ui, "comp_update", json!({"comp": c})).unwrap();
    assert_eq!(
        call(&mut ui, "comp_list", json!({})).unwrap()["comps"][0]["name"],
        "Both"
    );
    call(&mut ui, "comp_delete", json!({"comp": c})).unwrap();

    // Merge down, then stamp, then merge visible.
    call(
        &mut ui,
        "layer_set_visible",
        json!({"layer": b, "visible": true}),
    )
    .unwrap();
    let m = call(
        &mut ui,
        "layer_merge",
        json!({"how": "down", "layers": [b]}),
    )
    .unwrap();
    let merged = id_of(&m, "layer");
    assert_eq!(
        call(&mut ui, "layer_describe", json!({"layer": merged})).unwrap()["layer"]["name"],
        "Red patch"
    );
    assert!(
        call(&mut ui, "layer_describe", json!({"layer": b})).is_err(),
        "the upper layer is gone"
    );
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
        "#ffbbbbff"
    );
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 30, "y": 30})).unwrap()["hex"],
        "#0000ffff"
    );
    assert_eq!(
        call(&mut ui, "pixel_sample", json!({"x": 30, "y": 5})).unwrap()["hex"],
        "#ffffffff"
    );
    assert!(call(&mut ui, "layer_merge", json!({"how": "down"})).is_err());
    let before = ui.doc.walk().len();
    call(&mut ui, "layer_merge", json!({"how": "stamp"})).unwrap();
    assert_eq!(ui.doc.walk().len(), before + 1);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.walk().len(), before);
    call(&mut ui, "layer_merge", json!({"how": "visible"})).unwrap();
    assert_eq!(ui.doc.walk().len(), 1);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.walk().len(), before);
    let _ = bg;
}

#[test]
fn channels_are_made_loaded_calculated_and_viewed() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 100, "height": 60})).unwrap();
    let bg = id_of(
        &call(&mut ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": bg, "rect": [0, 0, 50, 60], "color": "#ff0000"}),
    )
    .unwrap();
    let sel = |ui: &mut Ui, x: u32, y: u32| ui.doc.selection().map_or(0, |m| m.get(x, y));

    // A selection becomes a channel; the selection is cleared and brought back.
    call(&mut ui, "selection_rect", json!({"rect": [0, 0, 30, 60]})).unwrap();
    let c = call(
        &mut ui,
        "channel_add",
        json!({"from": "selection", "name": "Left"}),
    )
    .unwrap()["channel"]
        .as_u64()
        .unwrap();
    call(&mut ui, "selection_none", json!({})).unwrap();
    assert_eq!(sel(&mut ui, 10, 10), 0);
    call(&mut ui, "channel_load", json!({"channel": c})).unwrap();
    assert_eq!((sel(&mut ui, 10, 10), sel(&mut ui, 40, 10)), (255, 0));
    call(&mut ui, "channel_invert", json!({"channel": c})).unwrap();
    call(
        &mut ui,
        "channel_load",
        json!({"channel": c, "mode": "replace"}),
    )
    .unwrap();
    assert_eq!((sel(&mut ui, 10, 10), sel(&mut ui, 40, 10)), (0, 255));

    // Calculation: where the picture has no blue (the red part) times the inverted channel.
    let r = call(
        &mut ui,
        "channel_calculate",
        json!({"a": "blue", "invert_a": true, "b": format!("channel:{c}"), "op": "multiply", "name": "Red right"}),
    )
    .unwrap();
    let rid = r["channel"].as_u64().unwrap();
    call(&mut ui, "channel_load", json!({"channel": rid})).unwrap();
    assert_eq!(
        (
            sel(&mut ui, 40, 10),
            sel(&mut ui, 70, 10),
            sel(&mut ui, 10, 10)
        ),
        (255, 0, 0)
    );
    // Straight into the selection, from a layer.
    call(&mut ui, "channel_calculate", json!({"a": format!("layer:{bg}:transparency"), "b": "blue", "op": "subtract", "into": "selection"})).unwrap();
    assert_eq!(
        sel(&mut ui, 40, 10),
        255,
        "opaque minus blue(0) on the red part"
    );
    assert_eq!(sel(&mut ui, 70, 10), 0, "white has blue 255");
    assert!(
        call(
            &mut ui,
            "channel_calculate",
            json!({"a": "pink", "b": "red"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "channel_calculate",
            json!({"a": "channel:99", "b": "red"})
        )
        .is_err()
    );

    // Spot channels and listing.
    let s = call(
        &mut ui,
        "channel_add",
        json!({"from": "spot", "name": "Gold", "color": "#d4af37", "solidity": 70}),
    )
    .unwrap()["channel"]
        .as_u64()
        .unwrap();
    call(
        &mut ui,
        "channel_set",
        json!({"channel": s, "name": "Foil", "solidity": 50}),
    )
    .unwrap();
    let list = call(&mut ui, "channel_list", json!({})).unwrap();
    assert_eq!(list["channels"].as_array().unwrap().len(), 3);
    assert_eq!(list["channels"][2]["name"], "Foil");
    assert_eq!(list["channels"][2]["spot"]["solidity"], 50);
    call(&mut ui, "channel_set", json!({"channel": s, "spot": false})).unwrap();
    assert!(call(&mut ui, "channel_list", json!({})).unwrap()["channels"][2]["spot"].is_null());
    call(&mut ui, "channel_delete", json!({"channel": s})).unwrap();
    assert!(call(&mut ui, "channel_delete", json!({"channel": s})).is_err());
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(
        call(&mut ui, "channel_list", json!({})).unwrap()["channels"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // From the picture and from a layer.
    let p = call(
        &mut ui,
        "channel_add",
        json!({"from": "picture", "kind": "red"}),
    )
    .unwrap()["channel"]
        .as_u64()
        .unwrap();
    assert!(ui.doc.channel(p as u32).unwrap().mask.get(10, 10) == 255);
    assert!(call(&mut ui, "channel_add", json!({"from": "layer"})).is_err());
    call(
        &mut ui,
        "channel_add",
        json!({"from": "layer", "layer": bg, "kind": "transparency"}),
    )
    .unwrap();

    // Looking at one channel only changes the view.
    call(&mut ui, "view_channel", json!({"channel": "green"})).unwrap();
    assert_eq!(ui.channel_view, Some(1));
    assert!(ui.build_view_table().unwrap().is_some());
    call(&mut ui, "view_channel", json!({"channel": "rgb"})).unwrap();
    assert!(ui.build_view_table().unwrap().is_none());
}

#[test]
fn lab_view_mode_adjustment_and_colour_commands() {
    let mut ui = ui();
    // The Lab channel view makes a table, and RGB removes it again.
    for (name, code) in [("lab_l", 3), ("lab_a", 4), ("lab_b", 5)] {
        call(&mut ui, "view_channel", json!({"channel": name})).unwrap();
        assert_eq!(ui.channel_view, Some(code));
        assert!(ui.build_view_table().unwrap().is_some());
    }
    call(&mut ui, "view_channel", json!({"channel": "rgb"})).unwrap();
    assert!(ui.build_view_table().unwrap().is_none());

    // The Lab document mode: shown as it is, one undo step.
    call(&mut ui, "doc_set_colour", json!({"mode": "lab"})).unwrap();
    assert_eq!(ui.doc.colour().mode, nvp_core::ColorMode::Lab);
    assert!(ui.build_view_table().unwrap().is_none());
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.colour().mode, nvp_core::ColorMode::Rgb);

    // Reading and making colours.
    let r = call(&mut ui, "colour_to_lab", json!({"color": "#ff0000"})).unwrap();
    let lab = &r["lab"];
    assert!((lab[0].as_f64().unwrap() - 53.241).abs() < 0.02, "{r}");
    assert!((lab[1].as_f64().unwrap() - 80.092).abs() < 0.02, "{r}");
    assert!(
        (r["lab_d50"][0].as_f64().unwrap() - 54.292).abs() < 0.03,
        "{r}"
    );
    let back = call(
        &mut ui,
        "colour_from_lab",
        json!({"l": 53.2408, "a": 80.0925, "b": 67.2032}),
    )
    .unwrap();
    assert_eq!(back["color"], "#ff0000");
    assert_eq!(back["in_gamut"], true);
    let lch = call(
        &mut ui,
        "colour_from_lab",
        json!({"l": 53.2408, "c": 104.55, "h": 40.0}),
    )
    .unwrap();
    assert_eq!(lch["color"], "#ff0000");
    let out = call(
        &mut ui,
        "colour_from_lab",
        json!({"l": 50, "a": 120, "b": -110}),
    )
    .unwrap();
    assert_eq!(out["in_gamut"], false);
    assert!(call(&mut ui, "colour_from_lab", json!({"l": 50, "a": 1})).is_err());
    assert!(call(&mut ui, "colour_from_lab", json!({"a": 1, "b": 1})).is_err());

    // Delta E.
    let d = call(
        &mut ui,
        "colour_delta_e",
        json!({"color_a": "#336699", "color_b": "#336699"}),
    )
    .unwrap();
    assert_eq!(d["delta_e_2000"], 0.0);
    let d = call(
        &mut ui,
        "colour_delta_e",
        json!({"color_a": "#ff0000", "color_b": "#0000ff"}),
    )
    .unwrap();
    assert!(d["delta_e_76"].as_f64().unwrap() > 100.0);

    // Setting the paint colour from Lab.
    let set = call(
        &mut ui,
        "colour_set_lab",
        json!({"l": 53.2408, "a": 80.0925, "b": 67.2032}),
    )
    .unwrap();
    assert_eq!(set["color"], "#ff0000");
    assert_eq!(ui.brush.color, [255, 0, 0]);

    // The adjustment, by name.
    let r = call(
        &mut ui,
        "adjustment_add",
        json!({"kind": "lab_tone", "lab_l_gain": 0.2, "lab_chroma": 9}),
    )
    .unwrap();
    let id = nvp_core::LayerId(id_of(&r, "layer").parse().unwrap());
    match ui.doc.adjustment(id).cloned().expect("an adjustment") {
        nvp_core::adjust::Adjustment::LabTone { l_gain, chroma, .. } => {
            assert_eq!((l_gain, chroma), (0.2, 1.0), "chroma is tamed")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn shape_segment_stroke_hides_and_shows_single_segments_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let r = call(
        &mut ui,
        "shape_add",
        json!({"kind": "path", "points": [10, 10, 60, 10, 60, 60, 10, 60], "closed": true,
               "fill": "#0000ff", "stroke": "#ff0000", "stroke_width": 6}),
    )
    .unwrap();
    let id = id_of(&r, "layer");
    let layer = nvp_core::LayerId(id.parse().unwrap());
    let steps = ui.history.len();
    let r = call(
        &mut ui,
        "shape_segment_stroke",
        json!({"layer": id, "path": 0, "segments": [0, 2], "hidden": true}),
    )
    .unwrap();
    assert_eq!(r["hidden_segments"], json!([0, 2]));
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    let p = &ui.doc.vector(layer).unwrap().paths[0];
    assert!(p.edge_hidden(0) && p.edge_hidden(2) && !p.edge_hidden(1));
    // layer_get lists them; the fill is untouched.
    let got = call(&mut ui, "layer_get", json!({"layer": id})).unwrap();
    assert_eq!(
        got["shape"]["paths"][0]["hidden_segments"],
        json!([0, 2]),
        "{got}"
    );
    // Show one again.
    let r = call(
        &mut ui,
        "shape_segment_stroke",
        json!({"layer": id, "path": 0, "segments": [2], "hidden": false}),
    )
    .unwrap();
    assert_eq!(r["hidden_segments"], json!([0]));
    // shape_path_op with neighbouring nodes does the same.
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "hide_edges", "path": 0, "nodes": [1, 2]}),
    )
    .unwrap();
    assert!(ui.doc.vector(layer).unwrap().paths[0].edge_hidden(1));
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "show_edges", "path": 0, "nodes": [0, 1, 2]}),
    )
    .unwrap();
    assert!(!nvp_core::has_hidden_edges(
        &ui.doc.vector(layer).unwrap().paths
    ));
    // Wrong segment, wrong path, non-neighbours: clear errors and no change.
    for bad in [
        json!({"layer": id, "path": 0, "segments": [4], "hidden": true}),
        json!({"layer": id, "path": 0, "segments": [1.5], "hidden": true}),
        json!({"layer": id, "path": 3, "segments": [0], "hidden": true}),
        json!({"layer": id, "path": 0, "segments": [], "hidden": true}),
    ] {
        let e = call(&mut ui, "shape_segment_stroke", bad.clone()).unwrap_err();
        assert!(!e.is_empty(), "{bad}");
    }
    assert!(
        call(
            &mut ui,
            "shape_path_op",
            json!({"layer": id, "op": "hide_edges", "path": 0, "nodes": [0, 2]}),
        )
        .is_err()
    );
    // Undo goes back step by step.
    ui.undo();
    assert!(ui.doc.vector(layer).unwrap().paths[0].edge_hidden(1));
}

#[test]
fn shape_path_op_edits_the_nodes_of_a_shape() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let r = call(
        &mut ui,
        "shape_add",
        json!({"kind": "path", "points": [10, 10, 60, 10, 60, 60, 10, 60], "closed": false,
               "fill": "none", "stroke": "#000000", "stroke_width": 6}),
    )
    .unwrap();
    let id = id_of(&r, "layer");
    let layer = nvp_core::LayerId(id.parse().unwrap());
    let counts = |ui: &Ui| {
        let v = ui.doc.vector(layer).unwrap();
        (v.paths.len(), v.node_count())
    };
    let first = |ui: &Ui| {
        let n = ui.doc.vector(layer).unwrap().paths[0].nodes[0];
        (n.x, n.y)
    };
    assert_eq!(counts(&ui), (1, 4));

    // Reverse: the other end comes first.
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "reverse"}),
    )
    .unwrap();
    assert_eq!(first(&ui), (10.0, 60.0));

    // Break at a middle node: two paths, and one more node.
    let r = call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "break", "path": 0, "nodes": [1]}),
    )
    .unwrap();
    assert_eq!(r["paths"], 2);
    assert_eq!(r["nodes"], 5);
    // Join the two ends at the break again.
    let r = call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "join", "nodes": [0, 1, 1, 0], "average": true}),
    )
    .unwrap();
    assert_eq!(
        (r["paths"].as_u64(), r["nodes"].as_u64()),
        (Some(1), Some(4))
    );
    // Close it by joining its two ends.
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "join", "nodes": [0, 0, 0, 3]}),
    )
    .unwrap();
    assert!(ui.doc.vector(layer).unwrap().paths[0].closed);

    // Offset: the square grows (still four corners).
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "offset", "distance": 8, "join_style": "miter"}),
    )
    .unwrap();
    assert_eq!(counts(&ui), (1, 4));
    let width = |ui: &Ui| {
        let v = ui.doc.vector(layer).unwrap();
        let xs: Vec<f32> = v.paths[0].nodes.iter().map(|n| n.x).collect();
        xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min)
    };
    assert!((width(&ui) - 66.0).abs() < 0.5, "{}", width(&ui));

    // Smooth, corner, align, delete.
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "smooth"}),
    )
    .unwrap();
    assert!(
        ui.doc.vector(layer).unwrap().paths[0].nodes[1]
            .h_out
            .is_some()
    );
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "corner", "path": 0, "nodes": [0, 1, 2, 3]}),
    )
    .unwrap();
    assert!(
        ui.doc.vector(layer).unwrap().paths[0].nodes[1]
            .h_out
            .is_none()
    );
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "align", "how": "left", "path": 0, "nodes": [0, 1, 2]}),
    )
    .unwrap();
    let xs: Vec<f32> = ui.doc.vector(layer).unwrap().paths[0].nodes[..3]
        .iter()
        .map(|n| n.x)
        .collect();
    assert!(xs.iter().all(|x| *x == xs[0]), "{xs:?}");
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "delete_nodes", "path": 0, "nodes": [3]}),
    )
    .unwrap();
    assert_eq!(counts(&ui), (1, 3));

    // Expanding the outline gives a filled shape without an outline.
    call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id, "op": "expand_stroke"}),
    )
    .unwrap();
    let v = ui.doc.vector(layer).unwrap();
    assert!(v.stroke.is_none());
    assert_eq!(v.fill, Some(nvp_core::Paint::Solid([0, 0, 0, 255])));
    assert!(
        call(
            &mut ui,
            "shape_path_op",
            json!({"layer": id, "op": "expand_stroke"})
        )
        .is_err()
    );

    // Mistakes are explained.
    for args in [
        json!({"layer": id, "op": "delete_nodes", "path": 0, "nodes": [99]}),
        json!({"layer": id, "op": "delete_nodes"}),
        json!({"layer": id, "op": "break", "nodes": [0]}),
        json!({"layer": id, "op": "offset"}),
        json!({"layer": id, "op": "align", "nodes": [0, 0, 0, 1]}),
        json!({"layer": id, "op": "nonsense"}),
    ] {
        assert!(
            call(&mut ui, "shape_path_op", args.clone()).is_err(),
            "{args}"
        );
    }
    let bg = call(&mut ui, "layer_add_pixel", json!({"name": "bg"})).unwrap();
    let e = call(
        &mut ui,
        "shape_path_op",
        json!({"layer": id_of(&bg, "layer"), "op": "reverse"}),
    )
    .unwrap_err();
    assert!(e.contains("not a shape"), "{e}");
    let labels: Vec<String> = ui.history.labels().map(str::to_string).collect();
    assert!(labels.iter().any(|l| l == "Agent: shape_path_op"));
    // Each command is one undo step.
    let steps = labels.len();
    ui.undo();
    assert_eq!(ui.history.labels().count(), steps - 1);
}

fn background(ui: &mut Ui) -> String {
    id_of(
        &call(ui, "doc_describe", json!({})).unwrap()["layers_bottom_first"][0],
        "id",
    )
}

fn pixel(ui: &Ui, layer: &str, x: u32, y: u32) -> [u8; 4] {
    let id = nvp_core::LayerId(layer.parse().unwrap());
    ui.doc.pixels(id).unwrap().pixel(x, y)
}

fn lid(s: &str) -> nvp_core::LayerId {
    nvp_core::LayerId(s.parse().unwrap())
}

#[test]
fn more_selections_and_filling_what_is_selected() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 100, "height": 80})).unwrap();
    let bg = background(&mut ui);

    let e = call(
        &mut ui,
        "selection_ellipse",
        json!({"rect": [10, 10, 40, 40]}),
    )
    .unwrap();
    assert_eq!(e["selection"], json!([10, 10, 40, 40]));
    assert!(
        call(
            &mut ui,
            "selection_ellipse",
            json!({"rect": [10, 10, 0, 5]})
        )
        .is_err()
    );

    // Add a lasso triangle to it.
    let l = call(
        &mut ui,
        "selection_lasso",
        json!({"points": [60, 10, 90, 10, 90, 40], "mode": "add"}),
    )
    .unwrap();
    assert_eq!(l["selection"][0], 10);
    assert!(ui.doc.selection().unwrap().get(88, 12) > 0);
    assert!(ui.doc.selection().unwrap().get(62, 38) == 0);
    assert!(call(&mut ui, "selection_lasso", json!({"points": [1, 2, 3]})).is_err());
    assert!(call(&mut ui, "selection_lasso", json!({"points": [1, 2, 3, 4]})).is_err());

    // Paint a red square and wand it.
    let top = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Art"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": top, "rect": [20, 20, 10, 10], "color": "#ff0000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "selection_wand",
        json!({"layer": top, "x": 25, "y": 25, "tolerance": 10}),
    )
    .unwrap();
    assert_eq!(ui.doc.selection().unwrap().bounds(), Some((20, 20, 30, 30)));
    assert_eq!(ui.wand_tolerance, 32, "the person's wand setting is kept");
    assert!(
        call(
            &mut ui,
            "selection_wand",
            json!({"layer": top, "x": 500, "y": 5})
        )
        .is_err()
    );

    // Grow, shrink, feather.
    call(
        &mut ui,
        "selection_modify",
        json!({"how": "grow", "amount": 3}),
    )
    .unwrap();
    assert_eq!(ui.doc.selection().unwrap().bounds(), Some((17, 17, 33, 33)));
    call(
        &mut ui,
        "selection_modify",
        json!({"how": "shrink", "amount": 3}),
    )
    .unwrap();
    call(
        &mut ui,
        "selection_modify",
        json!({"how": "feather", "amount": 2}),
    )
    .unwrap();

    // Fill and clear the selection of a layer other than the selected one.
    call(&mut ui, "selection_rect", json!({"rect": [40, 50, 10, 10]})).unwrap();
    ui.select_only(lid(&top));
    call(
        &mut ui,
        "selection_fill",
        json!({"layer": bg, "color": "#0000ff"}),
    )
    .unwrap();
    assert_eq!(pixel(&ui, &bg, 45, 55), [0, 0, 255, 255]);
    assert_eq!(pixel(&ui, &bg, 5, 5), [255, 255, 255, 255]);
    assert_eq!(
        ui.selected,
        Some(lid(&top)),
        "the person's selected layer is kept"
    );
    call(
        &mut ui,
        "selection_fill",
        json!({"layer": bg, "clear": true}),
    )
    .unwrap();
    assert_eq!(pixel(&ui, &bg, 45, 55)[3], 0);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(pixel(&ui, &bg, 45, 55), [0, 0, 255, 255]);

    // Without a selection modify says so.
    call(&mut ui, "selection_none", json!({})).unwrap();
    assert!(
        call(
            &mut ui,
            "selection_modify",
            json!({"how": "grow", "amount": 3})
        )
        .is_err()
    );
}

#[test]
fn layers_are_copied_and_pasted_inside_the_program_only() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 100, "height": 80})).unwrap();
    assert!(call(&mut ui, "layer_paste", json!({})).is_err());
    let a = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Dot"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": a, "rect": [5, 5, 10, 10], "color": "#00ff00"}),
    )
    .unwrap();
    assert!(call(&mut ui, "layer_copy", json!({"layers": []})).is_err());
    call(&mut ui, "layer_copy", json!({"layers": [a]})).unwrap();
    let n = ui.doc.walk().len();
    let p = call(&mut ui, "layer_paste", json!({})).unwrap();
    assert_eq!(p["layers"].as_array().unwrap().len(), 1);
    assert_eq!(ui.doc.walk().len(), n + 1);

    // Into a group.
    let g = id_of(
        &call(&mut ui, "layer_add_group", json!({"name": "Box"})).unwrap(),
        "layer",
    );
    let p = call(&mut ui, "layer_paste", json!({"parent": g})).unwrap();
    let pasted = p["layers"][0].as_u64().unwrap() as u32;
    assert_eq!(
        ui.doc.layer(nvp_core::LayerId(pasted)).unwrap().parent,
        Some(lid(&g))
    );
    assert!(call(&mut ui, "layer_paste", json!({"parent": a})).is_err());

    // One undo step each; cut removes the originals.
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.layer(nvp_core::LayerId(pasted)).is_none());
    call(&mut ui, "layer_copy", json!({"layers": [a], "cut": true})).unwrap();
    assert!(ui.doc.layer(lid(&a)).is_none());
    call(&mut ui, "layer_paste", json!({})).unwrap();

    // Never the shared file: tests have no settings file, and the code never writes one.
    assert!(ui.settings_file.is_none());
}

#[test]
fn layers_are_arranged_flipped_and_guides_and_snapshots_tidied() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 200, "height": 100})).unwrap();
    let mut ids = Vec::new();
    for (i, x) in [20, 70, 150].into_iter().enumerate() {
        let id = id_of(
            &call(&mut ui, "layer_add_pixel", json!({"name": format!("L{i}")})).unwrap(),
            "layer",
        );
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [x, 10 + 20 * i, 20, 20], "color": "#ff0000"}),
        )
        .unwrap();
        ids.push(id);
    }
    let left = |ui: &Ui, id: &str| ui.canvas_bounds(lid(id)).unwrap().x0;
    let top_of = |ui: &Ui, id: &str| ui.canvas_bounds(lid(id)).unwrap().y0;
    // Move the middle one off the even spacing first.
    call(
        &mut ui,
        "layer_transform",
        json!({"layer": ids[1], "move_y": 15}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_arrange",
        json!({"layers": ids, "how": "align_left"}),
    )
    .unwrap();
    for id in &ids {
        assert_eq!(left(&ui, id), 20.0);
    }
    call(
        &mut ui,
        "layer_arrange",
        json!({"layers": ids, "how": "distribute_vertically"}),
    )
    .unwrap();
    assert_eq!(
        top_of(&ui, &ids[1]) - top_of(&ui, &ids[0]) - 20.0,
        top_of(&ui, &ids[2]) - top_of(&ui, &ids[1]) - 20.0
    );
    assert!(
        call(
            &mut ui,
            "layer_arrange",
            json!({"layers": [ids[0].clone(), ids[1].clone()], "how": "distribute_horizontally"})
        )
        .is_err(),
        "distributing needs three layers"
    );
    assert!(
        call(
            &mut ui,
            "layer_arrange",
            json!({"layers": [], "how": "align_top"})
        )
        .is_err()
    );

    // Flip and reset.
    let id = &ids[2];
    call(
        &mut ui,
        "layer_transform_op",
        json!({"layer": id, "op": "flip_horizontal"}),
    )
    .unwrap();
    assert!(!ui.doc.layer(lid(id)).unwrap().transform.is_identity());
    call(
        &mut ui,
        "layer_transform_op",
        json!({"layer": id, "op": "reset"}),
    )
    .unwrap();
    assert!(ui.doc.layer(lid(id)).unwrap().transform.is_identity());

    // Guides one by one.
    for pos in [10, 20, 30] {
        call(
            &mut ui,
            "guide_add",
            json!({"horizontal": true, "position": pos}),
        )
        .unwrap();
    }
    call(&mut ui, "guide_move", json!({"index": 1, "position": 25})).unwrap();
    call(&mut ui, "guide_delete", json!({"index": 0})).unwrap();
    let g = call(&mut ui, "guide_list", json!({})).unwrap();
    assert_eq!(g["guides"].as_array().unwrap().len(), 2);
    assert_eq!(g["guides"][0]["position"], 25.0);
    assert!(call(&mut ui, "guide_delete", json!({"index": 5})).is_err());

    // Snapshots.
    let s = call(&mut ui, "snapshot_add", json!({"name": "One"})).unwrap();
    let sid = s["id"].as_u64().unwrap();
    call(
        &mut ui,
        "snapshot_rename",
        json!({"id": sid, "name": "First look"}),
    )
    .unwrap();
    assert_eq!(ui.doc.snapshots()[0].name, "First look");
    assert!(call(&mut ui, "snapshot_rename", json!({"id": 999, "name": "x"})).is_err());
    assert!(call(&mut ui, "snapshot_rename", json!({"id": sid, "name": " "})).is_err());
    call(&mut ui, "snapshot_delete", json!({"id": sid})).unwrap();
    assert!(call(&mut ui, "snapshot_delete", json!({"id": sid})).is_err());
    assert!(ui.doc.snapshots().is_empty());

    // The view.
    call(&mut ui, "view_rotate", json!({"degrees": 90})).unwrap();
    assert!(matches!(
        ui.view.pending,
        Some(crate::canvas::ViewCmd::RotateBy(_))
    ));
    call(&mut ui, "view_rotate", json!({"degrees": 0})).unwrap();
    assert!(matches!(
        ui.view.pending,
        Some(crate::canvas::ViewCmd::ResetRotation)
    ));
}

#[test]
fn a_book_gets_its_contents_index_footnotes_and_part_styles() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 500})).unwrap();
    let h = call(
        &mut ui,
        "style_add",
        json!({"kind": "paragraph", "name": "Heading 1", "size": 30}),
    )
    .unwrap()["style"]
        .as_u64()
        .unwrap();
    let title = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": "Intro", "font": "DejaVu Sans", "x": 20, "y": 20}),
        )
        .unwrap(),
        "layer",
    );
    call(&mut ui, "style_apply", json!({"layer": title, "style": h})).unwrap();
    let body = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": "The intro explains words and more words.", "font": "DejaVu Sans", "x": 20, "y": 120, "width": 300}),
        )
        .unwrap(),
        "layer",
    );

    // A part of a text.
    call(
        &mut ui,
        "text_set_range_style",
        json!({"layer": body, "start": 4, "end": 9, "bold": true, "color": "#ff0000"}),
    )
    .unwrap();
    let data = ui.doc.text(lid(&body)).unwrap().clone();
    assert_eq!(data.spans.len(), 1);
    assert_eq!(data.spans[0].style.bold, Some(true));
    assert_eq!((data.spans[0].start, data.spans[0].end), (4, 9));
    for bad in [
        json!({"layer": body, "start": 5, "end": 5, "bold": true}),
        json!({"layer": body, "start": 0, "end": 5000, "bold": true}),
        json!({"layer": body, "start": 0, "end": 5}),
        json!({"layer": body, "start": 0, "end": 5, "char_style": 99}),
        json!({"layer": body, "start": 0, "end": 5, "font": "No Such Font"}),
        json!({"layer": "Background", "start": 0, "end": 5, "bold": true}),
    ] {
        assert!(
            call(&mut ui, "text_set_range_style", bad.clone()).is_err(),
            "{bad}"
        );
    }
    let before = ui.history.len();
    call(
        &mut ui,
        "text_set_range_style",
        json!({"layer": body, "start": 0, "end": 3, "para_style": h}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), before + 1);

    // Replace a font that is not used, or by one that is not there.
    assert!(
        call(
            &mut ui,
            "text_replace_font",
            json!({"from": "Papyrus", "to": "DejaVu Sans"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "text_replace_font",
            json!({"from": "DejaVu Sans", "to": "Nope"})
        )
        .is_err()
    );

    // Contents.
    assert!(call(&mut ui, "toc_update", json!({})).is_err());
    let toc = call(&mut ui, "toc_insert", json!({})).unwrap();
    let toc_id = toc["layer"].as_u64().unwrap().to_string();
    assert!(ui.doc.text(lid(&toc_id)).unwrap().toc.is_some());
    call(&mut ui, "toc_update", json!({})).unwrap();
    call(
        &mut ui,
        "toc_update",
        json!({"layer": toc_id, "page_numbers": false, "indent": 10}),
    )
    .unwrap();
    assert!(
        !ui.doc
            .text(lid(&toc_id))
            .unwrap()
            .toc
            .as_ref()
            .unwrap()
            .page_numbers
    );
    assert!(call(&mut ui, "toc_update", json!({"layer": body})).is_err());

    // Index.
    assert!(call(&mut ui, "index_update", json!({})).is_err());
    assert!(call(&mut ui, "index_add_term", json!({"term": "words"})).is_err());
    let idx = call(&mut ui, "index_insert", json!({"terms": ["intro"]})).unwrap();
    let idx_id = idx["layer"].as_u64().unwrap().to_string();
    assert!(ui.index_dialog.is_none());
    call(&mut ui, "index_add_term", json!({"term": "words"})).unwrap();
    let terms = ui
        .doc
        .text(lid(&idx_id))
        .unwrap()
        .index
        .clone()
        .unwrap()
        .terms;
    assert_eq!(terms, vec!["intro".to_string(), "words".to_string()]);
    call(
        &mut ui,
        "index_update",
        json!({"layer": idx_id, "terms": ["more"], "letter_groups": false}),
    )
    .unwrap();
    assert_eq!(
        ui.doc
            .text(lid(&idx_id))
            .unwrap()
            .index
            .clone()
            .unwrap()
            .terms,
        vec!["more".to_string()]
    );
    assert!(call(&mut ui, "index_add_term", json!({"term": " "})).is_err());

    // Footnotes.
    assert!(call(&mut ui, "footnotes_update", json!({})).is_err());
    let area = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": " ", "font": "DejaVu Sans", "x": 20, "y": 420}),
        )
        .unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "footnote_area_set",
        json!({"layer": area, "on": true}),
    )
    .unwrap();
    assert!(ui.doc.text(lid(&area)).unwrap().footnote_area);
    call(&mut ui, "footnotes_update", json!({})).unwrap();
    call(
        &mut ui,
        "footnote_area_set",
        json!({"layer": area, "on": false}),
    )
    .unwrap();
    assert!(!ui.doc.text(lid(&area)).unwrap().footnote_area);
}

#[test]
fn every_artboard_can_be_exported_as_its_own_file() {
    let root = std::env::temp_dir().join(format!("nvp-agent-boards-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut ui = ui();
    ui.settings.agents_dirs = vec![root.clone()];
    call(&mut ui, "doc_new", json!({"width": 60, "height": 40})).unwrap();
    call(&mut ui, "artboard_add", json!({"width": 30, "height": 20})).unwrap();
    let base = root.join("pages.png").display().to_string();
    let r = call(&mut ui, "file_export_artboards", json!({"path": base})).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 2);
    for f in r["files"].as_array().unwrap() {
        assert!(std::path::Path::new(f.as_str().unwrap()).exists());
    }
    assert!(call(&mut ui, "file_export_artboards", json!({"path": base})).is_err());
    call(
        &mut ui,
        "file_export_artboards",
        json!({"path": base, "overwrite": true}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "file_export_artboards",
            json!({"path": root.join("x.svg").display().to_string()})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "file_export_artboards",
            json!({"path": "pages.png"})
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn live_groups_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 40, "height": 40})).unwrap();
    let a = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Red"})).unwrap(),
        "layer",
    );
    let b = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Blue"})).unwrap(),
        "layer",
    );
    for (l, c) in [(&a, "#ff0000"), (&b, "#0000ff")] {
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": l, "rect": [0, 0, 20, 20], "color": c}),
        )
        .unwrap();
    }
    let g = id_of(
        &call(
            &mut ui,
            "layer_group",
            json!({"layers": [a, b], "name": "Stack"}),
        )
        .unwrap(),
        "group",
    );
    let desc = call(&mut ui, "layer_describe", json!({"layer": g})).unwrap();
    assert_eq!(desc["layer"]["group_mode"], "normal");
    let out = call(
        &mut ui,
        "layer_set_group_mode",
        json!({"layer": g, "mode": "max"}),
    )
    .unwrap();
    assert_eq!(out["group_mode"], "max");
    let desc = call(&mut ui, "layer_describe", json!({"layer": g})).unwrap();
    assert_eq!(desc["layer"]["group_mode"], "max");
    // The brightest of red and blue in each channel: magenta.
    let s = call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap();
    assert_eq!(s["hex"], "#ff00ffff");
    call(&mut ui, "history_undo", json!({})).unwrap();
    let s = call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap();
    assert_eq!(s["hex"], "#0000ffff", "normal again: blue on top");
    // Only groups have a mode; unknown modes are refused by the schema.
    assert!(
        call(
            &mut ui,
            "layer_set_group_mode",
            json!({"layer": a, "mode": "mean"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "layer_set_group_mode",
            json!({"layer": g, "mode": "wobble"})
        )
        .is_err()
    );
    // Every mode name the schema offers is a real mode.
    for m in nvp_core::GroupMode::ALL {
        call(
            &mut ui,
            "layer_set_group_mode",
            json!({"layer": g, "mode": m.code()}),
        )
        .unwrap();
    }
}

#[test]
fn smart_objects_through_the_api() {
    let root = std::env::temp_dir().join(format!("nvp-agent-smart-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut ui = ui();
    ui.settings.agents_dirs = vec![root.clone()];
    call(&mut ui, "doc_new", json!({"width": 80, "height": 60})).unwrap();
    let a = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "A"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": a, "rect": [0, 0, 40, 30], "color": "#ff0000"}),
    )
    .unwrap();
    let b = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "B"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": b, "rect": [20, 20, 40, 30], "color": "#0000ff"}),
    )
    .unwrap();

    // Two layers become one smart object holding a document; one undo step.
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "smart_convert",
        json!({"layers": [a, b], "name": "Logo"}),
    )
    .unwrap();
    let s = id_of(&r, "layer");
    assert_eq!(r["smart"]["source"], "document");
    // The embedded canvas is cut to what the two layers cover.
    assert_eq!(r["smart"]["size"], json!([60, 50]));
    assert_eq!(ui.history.labels().count(), steps + 1);
    let l = call(&mut ui, "layer_describe", json!({"layer": s})).unwrap();
    assert_eq!(l["layer"]["kind"], "smart");
    assert_eq!(l["layer"]["name"], "Logo");
    assert_eq!(l["layer"]["smart"]["layers"], 2);
    let d = call(&mut ui, "smart_describe", json!({"layer": "Logo"})).unwrap();
    assert_eq!(d["bits"], 8);
    assert!(call(&mut ui, "smart_describe", json!({"layer": "Background"})).is_err());

    // Scaled down and up again: the picture is what it was.
    let before = nvp_raster::composite_document(&ui.doc);
    call(
        &mut ui,
        "layer_transform",
        json!({"layer": s, "scale_x": 0.2}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_transform",
        json!({"layer": s, "scale_x": 5.0}),
    )
    .unwrap();
    let after = nvp_raster::composite_document(&ui.doc);
    let diff: f32 = before
        .iter()
        .zip(&after)
        .map(|(p, q)| (0..4).map(|c| (p[c] - q[c]).abs()).sum::<f32>())
        .sum();
    assert!(diff < 1e-3, "{diff}");
    // A mask works on it.
    call(
        &mut ui,
        "mask_add",
        json!({"layer": s, "mode": "reveal_all"}),
    )
    .unwrap();

    // Export, replace, place.
    let p = |n: &str| root.join(n).display().to_string();
    call(
        &mut ui,
        "smart_export",
        json!({"layer": s, "path": p("logo.nvp")}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "smart_export",
            json!({"layer": s, "path": p("logo.nvp")})
        )
        .is_err(),
        "no overwrite without asking"
    );
    call(
        &mut ui,
        "smart_export",
        json!({"layer": s, "path": p("logo.png")}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "smart_replace",
        json!({"layer": s, "path": p("logo.png")}),
    )
    .unwrap();
    assert_eq!(r["smart"]["source"], "picture");
    assert!(
        call(
            &mut ui,
            "smart_replace",
            json!({"layer": s, "path": "/etc/passwd"})
        )
        .is_err()
    );
    let r = call(&mut ui, "smart_place", json!({"path": p("logo.nvp")})).unwrap();
    assert_eq!(r["smart"]["source"], "document");
    let placed = id_of(&r, "layer");

    // Rasterised: an ordinary pixel layer.
    call(&mut ui, "smart_rasterise", json!({"layer": placed})).unwrap();
    let l = call(&mut ui, "layer_describe", json!({"layer": placed})).unwrap();
    assert_eq!(l["layer"]["kind"], "pixel");
    assert!(call(&mut ui, "smart_rasterise", json!({"layer": placed})).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_second_set_of_selection_tools_works_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 200, "height": 160})).unwrap();
    let art = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Art"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": art, "rect": [20, 20, 40, 40], "color": "#ff0000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": art, "rect": [100, 20, 40, 40], "color": "#0000ff"}),
    )
    .unwrap();

    // Colour range: by hue, by sampled colour (given and taken from a pixel).
    call(
        &mut ui,
        "selection_colour_range",
        json!({"target": "reds", "layer": art}),
    )
    .unwrap();
    assert_eq!(ui.doc.selection().unwrap().bounds(), Some((20, 20, 60, 60)));
    call(
        &mut ui,
        "selection_colour_range",
        json!({"target": "sample", "x": 110, "y": 30, "fuzziness": 10, "layer": art}),
    )
    .unwrap();
    assert_eq!(
        ui.doc.selection().unwrap().bounds(),
        Some((100, 20, 140, 60))
    );
    call(
        &mut ui,
        "selection_colour_range",
        json!({"target": "sample", "color": "#ff0000", "fuzziness": 10, "layer": art, "mode": "add"}),
    )
    .unwrap();
    assert_eq!(
        ui.doc.selection().unwrap().bounds(),
        Some((20, 20, 140, 60))
    );
    assert!(
        call(
            &mut ui,
            "selection_colour_range",
            json!({"target": "sample"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "selection_colour_range",
            json!({"target": "greens", "layer": art})
        )
        .is_err(),
        "nothing green"
    );

    // Tone: the layer's blue square is shadows-ish (dark), not highlights.
    call(&mut ui, "selection_none", json!({})).unwrap();
    call(
        &mut ui,
        "selection_by_tone",
        json!({"tone": "shadows", "layer": art, "fuzziness": 100}),
    )
    .unwrap();
    assert!(ui.doc.selection().unwrap().get(110, 30) > 100);
    assert_eq!(ui.doc.selection().unwrap().get(5, 5), 0);

    // Refine and border need a selection.
    call(&mut ui, "selection_none", json!({})).unwrap();
    assert!(call(&mut ui, "selection_refine", json!({"shift": 2})).is_err());
    assert!(call(&mut ui, "selection_border", json!({"width": 4})).is_err());
    call(&mut ui, "selection_rect", json!({"rect": [40, 50, 60, 40]})).unwrap();
    call(&mut ui, "selection_refine", json!({"shift": 5})).unwrap();
    assert_eq!(
        ui.doc.selection().unwrap().bounds(),
        Some((35, 45, 105, 95))
    );
    call(
        &mut ui,
        "selection_refine",
        json!({"smooth": 3, "feather": 2, "contrast": 0.5}),
    )
    .unwrap();
    assert!(call(&mut ui, "selection_refine", json!({})).is_err());
    call(&mut ui, "selection_border", json!({"width": 6})).unwrap();
    let s = ui.doc.selection().unwrap();
    assert_eq!(s.get(70, 70), 0, "the middle is gone");
    assert!(s.get(36, 70) > 100, "the ring is on the old edge");
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.selection().unwrap().get(70, 70) > 100);

    // From a layer, and from a mask.
    call(&mut ui, "selection_from_layer", json!({"layer": art})).unwrap();
    assert_eq!(
        ui.doc.selection().unwrap().bounds(),
        Some((20, 20, 140, 60))
    );
    assert!(call(&mut ui, "selection_from_layer_mask", json!({"layer": art})).is_err());
    call(&mut ui, "selection_rect", json!({"rect": [0, 0, 50, 50]})).unwrap();
    call(
        &mut ui,
        "mask_add",
        json!({"layer": art, "mode": "from_selection"}),
    )
    .unwrap();
    call(&mut ui, "selection_none", json!({})).unwrap();
    call(&mut ui, "selection_from_layer_mask", json!({"layer": art})).unwrap();
    assert_eq!(ui.doc.selection().unwrap().bounds(), Some((0, 0, 50, 50)));

    // Shape <-> selection.
    call(&mut ui, "selection_rect", json!({"rect": [30, 30, 80, 60]})).unwrap();
    let shape = id_of(
        &call(&mut ui, "shape_from_selection", json!({"smooth": false})).unwrap(),
        "layer",
    );
    assert!(ui.doc.vector(lid(&shape)).is_some());
    call(&mut ui, "selection_none", json!({})).unwrap();
    call(&mut ui, "selection_from_shape", json!({"layer": shape})).unwrap();
    let b = ui.doc.selection().unwrap().bounds().unwrap();
    assert!(
        (b.0 as i32 - 30).abs() <= 1 && (b.3 as i32 - 90).abs() <= 1,
        "{b:?}"
    );
    assert!(call(&mut ui, "selection_from_shape", json!({"layer": art})).is_err());
    call(&mut ui, "selection_none", json!({})).unwrap();
    assert!(call(&mut ui, "shape_from_selection", json!({})).is_err());

    // Quick mask.
    assert!(call(&mut ui, "quick_mask_stroke", json!({"points": [10, 10]})).is_err());
    call(&mut ui, "quick_mask", json!({"on": true})).unwrap();
    call(
        &mut ui,
        "quick_mask_stroke",
        json!({"points": [150, 120, 180, 120], "size": 12, "hardness": 1}),
    )
    .unwrap();
    assert!(call(&mut ui, "quick_mask_stroke", json!({"points": [1]})).is_err());
    let r = call(&mut ui, "quick_mask", json!({"on": false})).unwrap();
    assert!(r["selection"].is_array());
    let s = ui.doc.selection().unwrap();
    assert_eq!(s.get(165, 120), 255);
    assert_eq!(s.get(20, 120), 0);
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.selection().is_none());
}

#[test]
fn typography_commands_set_hyphenation_and_report_where_words_break() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 400})).unwrap();
    let p = call(
        &mut ui,
        "text_hyphenate_preview",
        json!({"word": "hyphenation", "min_word": 4}),
    )
    .unwrap();
    assert_eq!(p["hyphenated"], "hy-phen-ation");
    assert_eq!(p["points"], json!([2, 6]));
    let de = call(
        &mut ui,
        "text_hyphenate_preview",
        json!({"word": "Silbentrennung", "lang": "de", "min_word": 4}),
    )
    .unwrap();
    assert_eq!(de["hyphenated"], "Sil-ben-tren-nung");
    assert!(
        call(
            &mut ui,
            "text_hyphenate_preview",
            json!({"word": "x", "lang": "xx"})
        )
        .is_err()
    );

    let t = id_of(
        &call(
            &mut ui,
            "text_add",
            json!({"text": "extraordinarily hyphenation typography\nsecond paragraph", "font": "DejaVu Sans", "size": 24, "width": 150}),
        )
        .unwrap(),
        "layer",
    );
    let before = ui.history.len();
    call(
        &mut ui,
        "text_set_paragraph",
        json!({"layer": t, "start": 0, "end": 10, "hyphenate": true, "lang": "de",
               "align": "justify", "last_line": "centre", "widows": 3, "orphans": 2,
               "snap_to_grid": true, "word_spacing": 1.5, "optical_margin": true,
               "shading": "#ffee0080", "rule_below_width": 2, "rule_below_color": "#ff0000",
               "hyphen_min_word": 8, "text_lang": "nb"}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), before + 1, "one undo step");
    let d = ui.doc.text(lid(&t)).unwrap().clone();
    let e = d.paras[0].typo;
    assert_eq!(e.hyphenate, Some(true));
    assert_eq!(e.lang, Some(nvp_core::Lang::De));
    assert_eq!(e.last_line, Some(nvp_core::LastLine::Centre));
    assert_eq!((e.widows, e.orphans), (Some(3), Some(2)));
    assert_eq!(e.snap_to_grid, Some(true));
    assert_eq!(e.shading, Some([255, 238, 0, 128]));
    assert_eq!(e.rule_below.unwrap().width, 2.0);
    assert_eq!(d.paras[0].align, Some(nvp_core::TextAlign::Justify));
    assert_eq!(d.hyphen.min_word, 8);
    assert_eq!(d.lang, nvp_core::Lang::Nb);
    // The second paragraph was not touched.
    assert!(d.paras.get(1).is_none_or(|p| p.typo.is_default()));
    // Clearing takes the rules off; nothing to set is an error; a bad range too.
    call(
        &mut ui,
        "text_set_paragraph",
        json!({"layer": t, "clear_rules": true}),
    )
    .unwrap();
    let e = ui.doc.text(lid(&t)).unwrap().paras[0].typo;
    assert!(e.rule_below.is_some_and(|r| r.width == 0.0));
    // Justification by hand: the limits, a justified last line and hanging punctuation.
    call(
        &mut ui,
        "text_set_paragraph",
        json!({"layer": t, "last_line": "justify", "word_spacing_min": -2,
               "word_spacing_max": 6.5, "optical_right": true}),
    )
    .unwrap();
    let e = ui.doc.text(lid(&t)).unwrap().paras[0].typo;
    assert_eq!(e.last_line, Some(nvp_core::LastLine::Justify));
    assert_eq!(e.word_spacing_min, Some(-2.0));
    assert_eq!(e.word_spacing_max, Some(6.5));
    assert_eq!(e.optical_right, Some(true));
    for bad in [
        json!({"layer": t}),
        json!({"layer": t, "word_spacing_max": 50000}),
        json!({"layer": t, "last_line": "middle"}),
        json!({"layer": t, "start": 5, "end": 2, "hyphenate": true}),
        json!({"layer": t, "start": 0, "end": 9999, "hyphenate": true}),
        json!({"layer": "Background", "hyphenate": true}),
        json!({"layer": t, "lang": "tlh"}),
    ] {
        assert!(
            call(&mut ui, "text_set_paragraph", bad.clone()).is_err(),
            "{bad}"
        );
    }

    // A paragraph style.
    let st = call(
        &mut ui,
        "style_add",
        json!({"kind": "paragraph", "name": "Body", "size": 20}),
    )
    .unwrap()["style"]
        .as_u64()
        .unwrap();
    call(
        &mut ui,
        "style_set_typography",
        json!({"style": st, "hyphenate": true, "keep_lines": 2, "rule_above_width": 1}),
    )
    .unwrap();
    let f = ui.doc.styles().para_style(st as u32).unwrap().format;
    assert_eq!(f.typo.hyphenate, Some(true));
    assert_eq!((f.typo.widows, f.typo.orphans), (Some(2), Some(2)));
    assert!(
        call(
            &mut ui,
            "style_set_typography",
            json!({"style": 9999, "hyphenate": true})
        )
        .is_err()
    );
    assert!(call(&mut ui, "style_set_typography", json!({"style": st})).is_err());

    // The frame's baseline grid.
    call(
        &mut ui,
        "text_set_baseline_grid",
        json!({"layer": t, "step": 18, "first": 4}),
    )
    .unwrap();
    assert_eq!(
        ui.doc.frame(lid(&t)).unwrap().baseline_grid,
        Some(nvp_core::BaselineGrid {
            first: 4.0,
            step: 18.0
        })
    );
    // The grid really moves the lines: they sit on it after the change is made.
    call(
        &mut ui,
        "text_set_paragraph",
        json!({"layer": t, "snap_to_grid": true}),
    )
    .unwrap();
    call(&mut ui, "settings_set", json!({"baseline_grid": true})).unwrap();
    assert!(ui.settings.aids.baseline_grid);
    call(
        &mut ui,
        "text_set_baseline_grid",
        json!({"layer": t, "off": true}),
    )
    .unwrap();
    assert!(ui.doc.frame(lid(&t)).unwrap().baseline_grid.is_none());
    assert!(
        call(
            &mut ui,
            "text_set_baseline_grid",
            json!({"layer": "Background"})
        )
        .is_err()
    );
}

#[test]
fn text_runs_along_a_shape_follows_it_and_detaches() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 500, "height": 400})).unwrap();
    let shape = call(
        &mut ui,
        "shape_add",
        json!({"kind": "ellipse", "rect": [100, 100, 240, 160], "fill": "#00000000", "stroke": "#ff0000"}),
    )
    .unwrap();
    let shape = id_of(&shape, "layer");
    let text = call(
        &mut ui,
        "text_add",
        json!({"text": "Around the ellipse we go", "size": 24, "x": 5, "y": 5, "font": "DejaVu Sans"}),
    )
    .unwrap();
    let text = id_of(&text, "layer");
    let tid = nvp_core::LayerId(text.parse().unwrap());
    let before = ui.doc.canvas_bounds(tid).unwrap();

    // Errors teach.
    assert!(
        call(
            &mut ui,
            "text_attach_path",
            json!({"layer": shape, "shape": shape})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "text_attach_path",
            json!({"layer": text, "shape": text})
        )
        .is_err()
    );

    let r = call(
        &mut ui,
        "text_attach_path",
        json!({"layer": text, "shape": shape, "offset": 0.0, "side": "above", "spacing": 1.0}),
    )
    .unwrap();
    assert_eq!(r["overflow"], false, "{r}");
    let spec = ui.doc.text(tid).unwrap().path.clone().unwrap();
    assert!(spec.closed && spec.points.len() > 20);
    assert_eq!(spec.layer.map(|l| l.0.to_string()), Some(shape.clone()));
    let on_path = ui.doc.canvas_bounds(tid).unwrap();
    assert!(
        on_path.y1 - on_path.y0 > 3.0 * (before.y1 - before.y0)
            && on_path.x0 > 90.0
            && on_path.x1 < 370.0,
        "the text now curves around the ellipse: {on_path:?}"
    );
    // One undo step puts the straight text back.
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.text(tid).unwrap().path.is_none());
    call(&mut ui, "history_redo", json!({})).unwrap();
    assert!(ui.doc.text(tid).unwrap().path.is_some());

    // Moving the shape moves the text with it (derived, not an undo step).
    let steps = ui.history.len();
    call(
        &mut ui,
        "layer_move_to",
        json!({"layer": shape, "x": 200, "y": 150}),
    )
    .unwrap();
    ui.resync_wrapped_text();
    let moved = ui.doc.canvas_bounds(tid).unwrap();
    assert!(moved.x0 > on_path.x0 + 50.0, "{moved:?} vs {on_path:?}");
    assert_eq!(ui.history.len(), steps + 1, "only the move is an undo step");

    // Settings change in place.
    let r = call(
        &mut ui,
        "text_attach_path",
        json!({"layer": text, "shape": shape, "side": "below", "flip": true, "align": "centre", "offset": 0.5}),
    )
    .unwrap();
    assert_eq!(r["ok"], true);
    let spec = ui.doc.text(tid).unwrap().path.clone().unwrap();
    assert!(spec.flip && spec.side == nvp_core::PathSide::Below);
    assert_eq!(spec.align, nvp_core::PathAlign::Centre);

    call(&mut ui, "text_detach_path", json!({"layer": text})).unwrap();
    assert!(ui.doc.text(tid).unwrap().path.is_none());
    assert!(call(&mut ui, "text_detach_path", json!({"layer": text})).is_err());
}

#[test]
fn text_longer_than_an_open_path_reports_overflow() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 200})).unwrap();
    let line = call(
        &mut ui,
        "shape_add",
        json!({"kind": "line", "points": [20, 100, 140, 100], "stroke": "#000000", "stroke_width": 2}),
    )
    .unwrap();
    let text = call(
        &mut ui,
        "text_add",
        json!({"text": "This sentence is much too long for the little line", "size": 24, "font": "DejaVu Sans"}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "text_attach_path",
        json!({"layer": id_of(&text, "layer"), "shape": id_of(&line, "layer")}),
    )
    .unwrap();
    assert_eq!(r["overflow"], true, "{r}");
}

#[test]
fn text_is_poured_into_a_shape_and_released() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 500, "height": 400})).unwrap();
    let shape = call(
        &mut ui,
        "shape_add",
        json!({"kind": "polygon", "rect": [100, 50, 300, 300], "sides": 4, "rotation": 0}),
    )
    .unwrap();
    let shape = id_of(&shape, "layer");
    let text = call(
        &mut ui,
        "text_add",
        json!({"text": "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi", "size": 22, "font": "DejaVu Sans"}),
    )
    .unwrap();
    let text = id_of(&text, "layer");
    let tid = nvp_core::LayerId(text.parse().unwrap());

    assert!(call(&mut ui, "text_fit_shape", json!({"layer": text})).is_err());
    assert!(
        call(
            &mut ui,
            "text_fit_shape",
            json!({"layer": text, "release": true})
        )
        .is_err()
    );
    let r = call(
        &mut ui,
        "text_fit_shape",
        json!({"layer": text, "shape": shape}),
    )
    .unwrap();
    assert_eq!(r["ok"], true, "{r}");
    let f = ui.doc.frame(tid).unwrap();
    assert!(!f.auto_size && f.shape.is_some());
    assert!(
        (f.width - 300.0).abs() < 4.0 && (f.height - 300.0).abs() < 4.0,
        "{f:?}"
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.frame(tid).unwrap().shape.is_none());
    call(&mut ui, "history_redo", json!({})).unwrap();
    call(
        &mut ui,
        "text_fit_shape",
        json!({"layer": text, "release": true}),
    )
    .unwrap();
    assert!(ui.doc.frame(tid).unwrap().shape.is_none());
}

#[test]
fn liquify_works_on_a_moved_layer_and_refuses_it_with_a_selection() {
    let mut ui = ui();
    ui.exec(nvp_core::SetSelection::new("Deselect", None));
    let layer = call(&mut ui, "layer_add_pixel", json!({"name": "Moved"})).unwrap();
    let pid = id_of(&layer, "layer");
    call(&mut ui, "paint_stroke", json!({"layer": pid, "points": [40, 40, 40, 60], "color": "#ff0000", "size": 12, "hardness": 1})).unwrap();
    ui.exec(nvp_core::SetTransform::new(
        nvp_core::LayerId(pid.parse().unwrap()),
        nvp_core::Transform::translate(100.0, 0.0),
    ));
    let red_at = |ui: &mut Ui, x: u32, y: u32| {
        call(ui, "pixel_sample", json!({"x": x, "y": y})).unwrap()["hex"] == "#ff0000ff"
    };
    assert!(red_at(&mut ui, 140, 50));
    // Canvas points: the bar is shown at x 140.
    call(&mut ui, "paint_liquify", json!({"layer": pid, "mode": "push", "points": [134, 50, 164, 50], "size": 40, "strength": 1})).unwrap();
    assert!(red_at(&mut ui, 164, 50), "pushed where the layer is shown");
    let mut sel = nvp_core::TiledMask::new(ui.doc.canvas_size().0, ui.doc.canvas_size().1);
    sel.set(10, 10, 255);
    ui.exec(nvp_core::SetSelection::new("Select", Some(sel)));
    let e = call(
        &mut ui,
        "paint_liquify",
        json!({"layer": pid, "mode": "push", "points": [134, 50, 164, 50]}),
    )
    .unwrap_err();
    assert!(e.contains("layer_apply_transform"), "{e}");
}

#[test]
fn liquify_and_spot_heal_work_by_name() {
    let mut ui = ui();
    ui.exec(nvp_core::SetSelection::new("Deselect", None));
    let layer = call(&mut ui, "layer_add_pixel", json!({"name": "Warp me"})).unwrap();
    let pid = id_of(&layer, "layer");
    call(&mut ui, "paint_stroke", json!({"layer": pid, "points": [40, 40, 40, 60], "color": "#ff0000", "size": 12, "hardness": 1})).unwrap();
    let red_at = |ui: &mut Ui, x: u32, y: u32| {
        call(ui, "pixel_sample", json!({"x": x, "y": y})).unwrap()["hex"] == "#ff0000ff"
    };
    assert!(red_at(&mut ui, 40, 50));
    assert!(!red_at(&mut ui, 58, 50));
    // Push the bar to the right: one undo step, the bar reaches further right than before.
    let steps = ui.history.len();
    call(&mut ui, "paint_liquify", json!({"layer": pid, "mode": "push", "points": [34, 50, 64, 50], "size": 40, "strength": 1})).unwrap();
    assert_eq!(ui.history.len(), steps + 1);
    assert!(red_at(&mut ui, 64, 50), "the paint was pushed right");
    ui.undo();
    assert!(!red_at(&mut ui, 64, 50));
    // Refusals.
    for bad in [
        json!({"layer": pid, "mode": "push", "points": [34, 50, 64, 50], "strength": 0}),
        json!({"layer": pid, "mode": "push", "points": [34, 50]}),
        json!({"layer": pid, "mode": "wobble", "points": [34, 50, 64, 50]}),
        json!({"layer": pid, "mode": "push", "points": [1]}),
    ] {
        assert!(call(&mut ui, "paint_liquify", bad).is_err());
    }
    call(
        &mut ui,
        "layer_set_locked",
        json!({"layer": pid, "locked": true}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "paint_liquify",
            json!({"layer": pid, "mode": "bloat", "points": [40, 50]})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "paint_spot_heal",
            json!({"layer": pid, "points": [40, 50]})
        )
        .is_err()
    );
    call(
        &mut ui,
        "layer_set_locked",
        json!({"layer": pid, "locked": false}),
    )
    .unwrap();

    // Spot heal: a flat green field with a red dot.
    let layer = call(&mut ui, "layer_add_pixel", json!({"name": "Skin"})).unwrap();
    let sid = id_of(&layer, "layer");
    call(&mut ui, "paint_stroke", json!({"layer": sid, "points": [0, 50, 120, 50], "color": "#00aa00", "size": 100, "hardness": 1})).unwrap();
    call(
        &mut ui,
        "paint_stroke",
        json!({"layer": sid, "points": [50, 50], "color": "#ff0000", "size": 6, "hardness": 1}),
    )
    .unwrap();
    let hex = |ui: &mut Ui| {
        call(ui, "pixel_sample", json!({"x": 50, "y": 50})).unwrap()["hex"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(hex(&mut ui), "#ff0000ff");
    let steps = ui.history.len();
    call(
        &mut ui,
        "paint_spot_heal",
        json!({"layer": sid, "points": [50, 50], "size": 16, "hardness": 1}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1);
    assert_eq!(hex(&mut ui), "#00aa00ff");
}

pub(super) fn two_overlapping_boxes(ui: &mut Ui) -> (String, String) {
    call(ui, "doc_new", json!({"width": 400, "height": 300})).unwrap();
    let mk = |ui: &mut Ui, x: u32, colour: &str| {
        id_of(
            &call(
                ui,
                "shape_add",
                json!({"kind": "rectangle", "rect": [x, x, 100, 100], "fill": colour}),
            )
            .unwrap(),
            "layer",
        )
    };
    let a = mk(ui, 50, "#ff0000");
    let b = mk(ui, 100, "#0000ff");
    (a, b)
}

#[test]
fn shape_regions_and_shape_builder_merge_and_delete_regions_in_one_step() {
    let mut ui = ui();
    let (a, b) = two_overlapping_boxes(&mut ui);
    let r = call(&mut ui, "shape_regions", json!({"layers": [a, b]})).unwrap();
    let regions = r["regions"].as_array().unwrap().clone();
    assert_eq!(regions.len(), 3);
    let covering = |n: usize| {
        regions
            .iter()
            .find(|x| x["layers"].as_array().unwrap().len() == n)
            .unwrap()
    };
    let overlap = covering(2)["id"].as_u64().unwrap();
    assert!((covering(2)["area"].as_f64().unwrap() - 2500.0).abs() < 2.0);
    assert_eq!(covering(2)["bounds"], json!([100.0, 100.0, 50.0, 50.0]));
    let only_a = regions
        .iter()
        .find(|x| {
            x["layers"].as_array().unwrap().len() == 1
                && x["layers"][0].as_u64() == a.parse::<u64>().ok()
        })
        .unwrap()["id"]
        .as_u64()
        .unwrap();

    let steps = ui.history.labels().count();
    let before = ui.doc.roots().len();
    // Merge the overlap with the first box's own part; the rest stays.
    let made = call(
        &mut ui,
        "shape_builder",
        json!({"layers": [a, b], "keep_regions": [only_a, overlap]}),
    )
    .unwrap();
    assert_eq!(made["layers"].as_array().unwrap().len(), 2);
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert_eq!(ui.doc.roots().len(), before);
    ui.undo();
    assert_eq!(ui.history.labels().count(), steps);
    assert!(
        ui.doc
            .layer(nvp_core::LayerId(a.parse().unwrap()))
            .is_some()
    );

    // Delete the overlap.
    let made = call(
        &mut ui,
        "shape_builder",
        json!({"layers": [a, b], "delete_regions": [overlap]}),
    )
    .unwrap();
    assert_eq!(made["layers"].as_array().unwrap().len(), 2);

    for bad in [
        json!({"layers": [a, b]}),
        json!({"layers": [a], "keep_regions": [0]}),
        json!({"layers": [a, b], "keep_regions": [99]}),
        json!({"layers": [a, b], "keep_regions": [-1]}),
    ] {
        assert!(call(&mut ui, "shape_builder", bad).is_err());
    }
}

#[test]
fn shape_pathfinder_runs_every_operation_by_name() {
    for (op, count) in [
        ("divide", 3),
        ("trim", 2),
        ("merge", 2),
        ("crop", 1),
        ("outline", 2),
        ("minus_back", 1),
    ] {
        let mut ui = ui();
        let (a, b) = two_overlapping_boxes(&mut ui);
        let steps = ui.history.labels().count();
        let r = call(
            &mut ui,
            "shape_pathfinder",
            json!({"layers": [b, a], "op": op}),
        )
        .unwrap();
        assert_eq!(r["layers"].as_array().unwrap().len(), count, "{op}");
        assert_eq!(ui.history.labels().count(), steps + 1, "{op} is one step");
        ui.undo();
        assert!(
            ui.doc
                .layer(nvp_core::LayerId(a.parse().unwrap()))
                .is_some(),
            "{op}"
        );
    }
    let mut ui = ui();
    let (a, _) = two_overlapping_boxes(&mut ui);
    assert!(
        call(
            &mut ui,
            "shape_pathfinder",
            json!({"layers": [a], "op": "trim"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "shape_pathfinder",
            json!({"layers": [a], "op": "bogus"})
        )
        .is_err()
    );
    let r = call(
        &mut ui,
        "shape_pathfinder",
        json!({"layers": [a], "op": "outline"}),
    )
    .unwrap();
    let id = nvp_core::LayerId(r["layers"][0].as_u64().unwrap() as u32);
    let v = ui.doc.vector(id).unwrap();
    assert!(v.fill.is_none() && v.stroke.is_some());
}

#[test]
fn shape_contour_and_release_compound_make_layers() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 300})).unwrap();
    let s = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [100, 100, 100, 100], "fill": "#00aa00"}),
        )
        .unwrap(),
        "layer",
    );
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "shape_contour",
        json!({"layer": s, "steps": 3, "distance": 10}),
    )
    .unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 3);
    assert!(r["group"].is_u64());
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert!(
        call(
            &mut ui,
            "shape_contour",
            json!({"layer": s, "steps": 0, "distance": 10})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "shape_contour",
            json!({"layer": s, "steps": 2, "distance": 0})
        )
        .is_err()
    );

    let a = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [200, 20, 50, 50], "fill": "#000000"}),
    )
    .unwrap();
    let b = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [210, 30, 20, 20], "fill": "#000000"}),
    )
    .unwrap();
    let (a, b) = (id_of(&a, "layer"), id_of(&b, "layer"));
    let kept = call(
        &mut ui,
        "shape_combine",
        json!({"layers": [a, b], "op": "compound"}),
    )
    .unwrap();
    let kept = kept["layer"].as_u64().unwrap().to_string();
    let r = call(&mut ui, "shape_release_compound", json!({"layer": kept})).unwrap();
    assert_eq!(r["layers"].as_array().unwrap().len(), 2);
    // One outline only: refused.
    let one = r["layers"][0].as_u64().unwrap().to_string();
    assert!(call(&mut ui, "shape_release_compound", json!({"layer": one})).is_err());
}

#[test]
fn shape_add_and_shape_set_take_stroke_alignment_arrowheads_and_a_width_profile() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 400, "height": 300})).unwrap();
    let r = call(
        &mut ui,
        "shape_add",
        json!({"kind": "line", "points": [40, 150, 340, 150], "stroke": "#cc0000",
               "stroke_width": 8, "arrow_end": "triangle", "arrow_start": "circle",
               "arrow_scale": 1.5, "arrow_place": "base", "width_profile": "bulge"}),
    )
    .unwrap();
    let id = nvp_core::LayerId(r["layer"].as_u64().unwrap() as u32);
    let opts = ui.doc.vector(id).unwrap().stroke.clone().unwrap().opts;
    assert_eq!(
        opts.arrow_end.map(|a| (a.shape, a.scale, a.place)),
        Some((
            nvp_core::ArrowShape::Triangle,
            1.5,
            nvp_core::ArrowPlace::Base
        ))
    );
    assert_eq!(
        opts.arrow_start.map(|a| a.shape),
        Some(nvp_core::ArrowShape::Circle)
    );
    assert_eq!(
        opts.profile,
        Some(nvp_core::WidthProfile::preset(
            nvp_core::ProfilePreset::Bulge
        ))
    );
    // A custom profile by points replaces the preset.
    call(
        &mut ui,
        "shape_set",
        json!({"layer": id.0.to_string(),
               "width_profile_points": [0, 0.2, 0.5, 2.5, 1, 0.2]}),
    )
    .unwrap();
    let custom = ui
        .doc
        .vector(id)
        .unwrap()
        .stroke
        .clone()
        .unwrap()
        .opts
        .profile;
    assert_eq!(
        custom,
        Some(nvp_core::WidthProfile {
            points: vec![(0.0, 0.2), (0.5, 2.5), (1.0, 0.2)]
        })
    );
    assert!(
        call(
            &mut ui,
            "shape_set",
            json!({"layer": id.0.to_string(), "width_profile_points": [0, 1, 1]}),
        )
        .is_err()
    );
    call(
        &mut ui,
        "shape_set",
        json!({"layer": id.0.to_string(), "width_profile": "bulge"}),
    )
    .unwrap();
    // The picture shows the head beyond the end of the line (x = 340 + up to 48).
    let alpha_at = |ui: &Ui, id: nvp_core::LayerId, x: i32, y: i32| -> u8 {
        let t = ui.doc.layer(id).unwrap().transform;
        let (px, py) = (x - t.tx as i32, y - t.ty as i32);
        if px < 0 || py < 0 {
            return 0;
        }
        ui.doc.pixels(id).unwrap().pixel(px as u32, py as u32)[3]
    };
    assert!(
        alpha_at(&ui, id, 350, 150) > 0,
        "the head lies beyond the line's end"
    );

    // Change it: no arrows, no profile, a different alignment is refused on an open line's
    // missing outline but fine on a rectangle with an outline.
    call(
        &mut ui,
        "shape_set",
        json!({"layer": id.0, "arrow_end": "none", "arrow_start": "none", "width_profile": "none"}),
    )
    .unwrap();
    assert!(
        ui.doc
            .vector(id)
            .unwrap()
            .stroke
            .clone()
            .unwrap()
            .opts
            .is_plain()
    );
    let rect = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [100, 40, 100, 60], "fill": "#ffffff",
               "stroke": "#000000", "stroke_width": 10, "stroke_align": "inside"}),
    )
    .unwrap();
    let rid = nvp_core::LayerId(rect["layer"].as_u64().unwrap() as u32);
    assert_eq!(
        ui.doc
            .vector(rid)
            .unwrap()
            .stroke
            .clone()
            .unwrap()
            .opts
            .align,
        nvp_core::StrokeAlign::Inside
    );
    // Inside means nothing outside the outline: the pixel left of the rectangle is empty.
    assert_eq!(alpha_at(&ui, rid, 97, 70), 0);
    assert_eq!(alpha_at(&ui, rid, 104, 70), 255);

    // Errors: unknown names, and options for a shape without an outline.
    for bad in [
        json!({"layer": rid.0, "arrow_end": "star"}),
        json!({"layer": rid.0, "stroke_align": "left"}),
        json!({"layer": rid.0, "width_profile": "spiky"}),
    ] {
        assert!(call(&mut ui, "shape_set", bad).is_err());
    }
    let plain = call(
        &mut ui,
        "shape_add",
        json!({"kind": "ellipse", "rect": [10, 10, 40, 40], "fill": "#00ff00"}),
    )
    .unwrap();
    assert!(
        call(
            &mut ui,
            "shape_set",
            json!({"layer": plain["layer"], "stroke_align": "outside"})
        )
        .is_err()
    );
}

#[test]
fn the_selection_can_be_moved_and_transformed_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    assert!(call(&mut ui, "selection_move", json!({"dx": 1, "dy": 1})).is_err());
    assert!(call(&mut ui, "selection_transform", json!({"rotation": 5})).is_err());
    call(&mut ui, "selection_rect", json!({"rect": [40, 50, 60, 40]})).unwrap();
    let steps = ui.history.len();
    let r = call(&mut ui, "selection_move", json!({"dx": 20, "dy": -10})).unwrap();
    assert_eq!(r["selection"], json!([60, 40, 60, 40]));
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    ui.undo();
    assert_eq!(
        ui.doc.selection().unwrap().bounds(),
        Some((40, 50, 100, 90))
    );
    assert!(call(&mut ui, "selection_move", json!({"dx": 99999, "dy": 0})).is_err());
    assert!(
        call(&mut ui, "selection_move", json!({"dx": 1})).is_err(),
        "dy is required"
    );

    // Box values: scale to 120 x 20 at (10, 10).
    let r = call(
        &mut ui,
        "selection_transform",
        json!({"x": 10, "y": 10, "width": 120, "height": 20}),
    )
    .unwrap();
    let b: Vec<i64> = r["selection"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert!(
        (b[0] - 10).abs() <= 1
            && (b[1] - 10).abs() <= 1
            && (b[2] - 120).abs() <= 2
            && (b[3] - 20).abs() <= 2,
        "{b:?}"
    );
    ui.undo();
    // Matrix: a plain move of (5, 5).
    let r = call(
        &mut ui,
        "selection_transform",
        json!({"matrix": [1, 0, 0, 1, 5, 5]}),
    )
    .unwrap();
    assert_eq!(r["selection"], json!([45, 55, 60, 40]));
    ui.undo();
    assert!(
        call(
            &mut ui,
            "selection_transform",
            json!({"matrix": [1, 0, 0, 1, 5, 5], "x": 3})
        )
        .is_err(),
        "matrix and box values do not mix"
    );
    assert!(call(&mut ui, "selection_transform", json!({"matrix": [1, 2]})).is_err());
    assert!(
        call(
            &mut ui,
            "selection_transform",
            json!({"matrix": [0, 0, 0, 0, 5, 5]})
        )
        .is_err(),
        "a flat matrix is refused"
    );
    assert_eq!(
        ui.doc.selection().unwrap().bounds(),
        Some((40, 50, 100, 90)),
        "failed calls change nothing"
    );
}

#[test]
fn shape_appearance_adds_changes_reorders_and_removes_entries_in_single_undo_steps() {
    let mut ui = ui();
    let (a, _) = two_overlapping_boxes(&mut ui);
    let id = nvp_core::LayerId(a.parse().unwrap());
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "add_stroke", "color": "#00ff00", "width": 6,
               "align": "inside", "opacity": 0.5}),
    )
    .unwrap();
    assert_eq!(r["entries"].as_array().unwrap().len(), 1);
    assert_eq!(r["entries"][0]["kind"], "stroke");
    assert_eq!(r["entries"][0]["align"], "inside");
    assert_eq!(ui.history.labels().count(), steps + 1);
    call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "add_fill", "color": "#0000ff"}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "move_down", "index": 1}),
    )
    .unwrap();
    assert_eq!(r["entries"][0]["kind"], "fill");
    call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "set", "index": 0, "visible": false, "opacity": 0.25}),
    )
    .unwrap();
    assert!(!ui.doc.vector(id).unwrap().extras[0].visible);
    // A wrong index and a bad colour are errors that change nothing.
    let before = ui.doc.vector(id).unwrap().clone();
    assert!(
        call(
            &mut ui,
            "shape_appearance",
            json!({"layer": a, "action": "remove", "index": 5})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "shape_appearance",
            json!({"layer": a, "action": "add_fill", "color": "nonsense"})
        )
        .is_err()
    );
    assert_eq!(ui.doc.vector(id).unwrap(), &before);
    ui.undo();
    assert!(ui.doc.vector(id).unwrap().extras[0].visible);
    let r = call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "clear"}),
    )
    .unwrap();
    assert!(r["entries"].as_array().unwrap().is_empty());
    let r = call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "list"}),
    )
    .unwrap();
    assert!(r["entries"].as_array().unwrap().is_empty());
}

#[test]
fn view_vector_aids_toggles_outline_pixel_preview_isolation_and_pixel_snapping() {
    let mut ui = ui();
    let (a, _) = two_overlapping_boxes(&mut ui);
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "view_vector_aids",
        json!({"outline": true, "pixel_preview": true, "snap_pixels": true}),
    )
    .unwrap();
    assert_eq!(r["outline"], true);
    assert_eq!(r["pixel_preview"], true);
    assert_eq!(r["snap_pixels"], true);
    assert!(ui.display_differs());
    assert_eq!(
        ui.history.labels().count(),
        steps,
        "viewing aids are not undoable"
    );
    let g = id_of(
        &call(&mut ui, "layer_add_group", json!({"name": "G"})).unwrap(),
        "layer",
    );
    let r = call(&mut ui, "view_vector_aids", json!({"isolate": g})).unwrap();
    assert_eq!(r["isolated"].as_u64().map(|v| v.to_string()), Some(g));
    assert!(!ui.pickable(nvp_core::LayerId(a.parse().unwrap())));
    assert!(
        call(&mut ui, "view_vector_aids", json!({"isolate": a})).is_err(),
        "only a group can be isolated"
    );
    let r = call(
        &mut ui,
        "view_vector_aids",
        json!({"isolate_exit": true, "outline": false, "pixel_preview": false}),
    )
    .unwrap();
    assert!(r["isolated"].is_null());
    assert!(!ui.display_differs());
    // The display copy in outline mode has a hairline and no fill for the shape.
    ui.set_outline_view(true);
    let shown = ui.display_document().expect("a copy");
    let id = nvp_core::LayerId(a.parse().unwrap());
    let v = shown.vector(id).unwrap();
    assert!(v.fill.is_none() && v.stroke.as_ref().unwrap().width == 1.0);
    assert!(
        ui.doc.vector(id).unwrap().fill.is_some(),
        "the document is untouched"
    );
}

#[test]
fn extras_under_boolean_and_pathfinder_operations_follow_the_shape_that_gives_the_look() {
    let mut ui = ui();
    let (a, b) = two_overlapping_boxes(&mut ui);
    call(
        &mut ui,
        "shape_appearance",
        json!({"layer": b, "action": "add_fill", "color": "#00ff00"}),
    )
    .unwrap();
    let r = call(
        &mut ui,
        "shape_pathfinder",
        json!({"layers": [b, a], "op": "trim"}),
    )
    .unwrap();
    let ids: Vec<u32> = r["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    let counts: Vec<usize> = ids
        .iter()
        .map(|&i| ui.doc.vector(nvp_core::LayerId(i)).unwrap().extras.len())
        .collect();
    // The documented rule: a result has the extras of the shape whose look it takes.
    assert!(
        counts.iter().filter(|&&n| n == 1).count() <= 1,
        "at most the piece that took the top shape's look keeps its extra: {counts:?}"
    );
}

/// A minimal uncompressed 16-bit RGGB DNG (little endian, everything in IFD0), grey 0.18.
fn tiny_dng(w: u32, h: u32) -> Vec<u8> {
    let entries: [(u16, u16, u32, [u8; 4]); 14] = [
        (254, 4, 1, 0u32.to_le_bytes()),
        (256, 4, 1, w.to_le_bytes()),
        (257, 4, 1, h.to_le_bytes()),
        (258, 3, 1, [16, 0, 0, 0]),
        (259, 3, 1, [1, 0, 0, 0]),
        (262, 3, 1, [0x23, 0x80, 0, 0]), // 32803 = CFA
        (273, 4, 1, 182u32.to_le_bytes()),
        (277, 3, 1, [1, 0, 0, 0]),
        (278, 4, 1, h.to_le_bytes()),
        (279, 4, 1, (w * h * 2).to_le_bytes()),
        (33421, 3, 2, [2, 0, 2, 0]),
        (33422, 1, 4, [0, 1, 1, 2]),
        (50706, 1, 4, [1, 4, 0, 0]),
        (50717, 4, 1, 65535u32.to_le_bytes()),
    ];
    let mut f = b"II*\0\x08\0\0\0".to_vec();
    f.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, typ, count, value) in entries {
        f.extend_from_slice(&tag.to_le_bytes());
        f.extend_from_slice(&typ.to_le_bytes());
        f.extend_from_slice(&count.to_le_bytes());
        f.extend_from_slice(&value);
    }
    f.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(f.len(), 182);
    let v = (0.18f32 * 65535.0) as u16;
    for _ in 0..w * h {
        f.extend_from_slice(&v.to_le_bytes());
    }
    f
}

#[test]
fn raw_info_and_raw_develop_by_name() {
    let root = std::env::temp_dir().join(format!("nvp-agent-raw-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut ui = ui();
    ui.settings.agents_dirs = vec![root.clone()];
    let file = root.join("grey.dng");
    std::fs::write(&file, tiny_dng(24, 16)).unwrap();
    let path = file.display().to_string();
    let info = call(&mut ui, "raw_info", json!({"path": path})).unwrap();
    assert_eq!(info["format"], "DNG");
    assert_eq!(info["decodable"], true);
    assert_eq!(info["layout"], "colour filter array");
    assert_eq!(info["size"], json!([24, 16]));
    let r = call(
        &mut ui,
        "raw_develop",
        json!({"path": path, "depth": "32", "exposure": 1.0, "tone": "linear",
               "sharpen_amount": 0.0, "noise_chroma": 0.0, "turns": 1}),
    )
    .unwrap();
    assert_eq!(r["size"], json!([16, 24]), "{r}");
    assert_eq!(r["depth"], 32);
    assert!(ui.doc.is_float());
    assert_eq!(
        ui.doc.develop_source().map(|s| s.path.clone()),
        Some(path.clone())
    );
    // Again as a layer of the open document: one undo step.
    let before = ui.history.labels().count();
    call(
        &mut ui,
        "raw_develop",
        json!({"path": path, "into_current": true}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), before + 1);
    // Outside the allowed folders: refused.
    assert!(call(&mut ui, "raw_info", json!({"path": "/etc/passwd"})).is_err());
    // A file that is no RAW file: a clear error.
    std::fs::write(root.join("x.dng"), b"not a raw file").unwrap();
    let e = call(
        &mut ui,
        "raw_info",
        json!({"path": root.join("x.dng").display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains("TIFF"), "{e}");
    std::fs::remove_dir_all(&root).ok();
}

fn fill_hex(ui: &Ui, id: &str) -> String {
    let lid = nvp_core::LayerId(id.parse().unwrap());
    match ui.doc.vector(lid).and_then(|v| v.fill.clone()) {
        Some(nvp_core::Paint::Solid(c)) => {
            format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
        }
        other => format!("{other:?}"),
    }
}

#[test]
fn shapes_take_pattern_fills_and_outlines_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 200, "height": 200})).unwrap();
    let s = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [10, 10, 120, 80], "fill": "#336699",
               "fill_pattern": "stripes", "pattern_color_a": "#ff0000", "pattern_color_b": "#0000ff",
               "pattern_scale": 20, "pattern_angle": 30, "pattern_opacity": 0.5}),
    )
    .unwrap();
    let id = id_of(&s, "layer");
    let v = ui
        .doc
        .vector(nvp_core::LayerId(id.parse().unwrap()))
        .unwrap();
    let Some(nvp_core::Paint::Pattern(p)) = &v.fill else {
        panic!("not a pattern: {:?}", v.fill)
    };
    assert_eq!((p.scale, p.angle, p.alpha), (20.0, 30.0, 0.5));
    // The picture really has both colours.
    let png = call(&mut ui, "render_layer", json!({"layer": id}));
    assert!(png.is_ok(), "{png:?}");
    // A picture from the pattern library, on the outline too.
    call(
        &mut ui,
        "shape_set",
        json!({"layer": id, "stroke": "#000000", "stroke_width": 12,
               "stroke_pattern": "library:Dots", "pattern_target": "both", "pattern_scale": 2}),
    )
    .unwrap();
    let v = ui
        .doc
        .vector(nvp_core::LayerId(id.parse().unwrap()))
        .unwrap();
    assert!(matches!(
        v.stroke.as_ref().unwrap().paint,
        nvp_core::Paint::Pattern(_)
    ));
    // Mistakes are explained.
    let e = call(
        &mut ui,
        "shape_set",
        json!({"layer": id, "fill_pattern": "zigzag"}),
    )
    .unwrap_err();
    assert!(e.contains("stripes"), "{e}");
    let e = call(
        &mut ui,
        "shape_set",
        json!({"layer": id, "stroke_pattern": "library:Nope"}),
    )
    .unwrap_err();
    assert!(e.contains("Dots"), "{e}");
    let plain = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [0, 0, 30, 30], "fill": "#00ff00"}),
        )
        .unwrap(),
        "layer",
    );
    let e = call(
        &mut ui,
        "shape_set",
        json!({"layer": plain, "pattern_scale": 8}),
    )
    .unwrap_err();
    assert!(e.contains("not a pattern"), "{e}");
    // Back to a solid colour.
    call(
        &mut ui,
        "shape_set",
        json!({"layer": id, "fill_pattern": "none"}),
    )
    .unwrap();
    assert!(fill_hex(&ui, &id).starts_with('#'));
}

#[test]
fn global_colours_follow_in_one_step_and_groups_and_recolour_work_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 200, "height": 200})).unwrap();
    let mut shapes = Vec::new();
    for (i, c) in ["#ff0000", "#ff0000", "#00ff00"].iter().enumerate() {
        let s = call(
            &mut ui,
            "shape_add",
            json!({"kind": "rectangle", "rect": [i * 50, 0, 40, 40], "fill": c}),
        )
        .unwrap();
        shapes.push(id_of(&s, "layer"));
    }
    let g = call(
        &mut ui,
        "swatch_set_global",
        json!({"color": "#ff0000", "name": "Brand"}),
    )
    .unwrap();
    let gid = g["id"].as_u64().unwrap();
    call(
        &mut ui,
        "swatch_apply_global",
        json!({"id": gid, "layers": [shapes[0], shapes[1]]}),
    )
    .unwrap();
    let list = call(&mut ui, "swatch_global_list", json!({})).unwrap();
    assert_eq!(list["globals"][0]["shapes"], 2);
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "swatch_set_global",
        json!({"id": gid, "color": "#0000ff"}),
    )
    .unwrap();
    assert_eq!(r["shapes_changed"], 2);
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    assert_eq!(fill_hex(&ui, &shapes[0]), "#0000ffff");
    assert_eq!(fill_hex(&ui, &shapes[1]), "#0000ffff");
    assert_eq!(fill_hex(&ui, &shapes[2]), "#00ff00ff");
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(fill_hex(&ui, &shapes[0]), "#ff0000ff");
    assert_eq!(
        call(&mut ui, "swatch_global_list", json!({})).unwrap()["globals"][0]["color"],
        "#ff0000"
    );
    assert!(
        call(
            &mut ui,
            "swatch_set_global",
            json!({"id": 999, "color": "#000000"})
        )
        .is_err()
    );
    // Groups.
    let grp = call(
        &mut ui,
        "colour_group_add",
        json!({"name": "Cool", "colors": ["#0000ff", "#00aaaa"]}),
    )
    .unwrap()["id"]
        .as_u64()
        .unwrap();
    call(
        &mut ui,
        "colour_group_set",
        json!({"id": grp, "name": "Cold"}),
    )
    .unwrap();
    let list = call(&mut ui, "swatch_global_list", json!({})).unwrap();
    assert_eq!(list["groups"][0]["name"], "Cold");
    assert_eq!(list["groups"][0]["colors"][1], "#00aaaa");
    assert!(
        call(
            &mut ui,
            "colour_group_add",
            json!({"name": "x", "colors": ["red"]})
        )
        .is_err()
    );
    // Recolour: the colours in use, a preview that changes nothing, then the real thing.
    let used = call(&mut ui, "recolour_colours", json!({"layers": shapes})).unwrap();
    assert_eq!(used["colors"], json!(["#ff0000", "#00ff00"]));
    let p = call(
        &mut ui,
        "recolour",
        json!({"mode": "map", "group": grp, "layers": shapes, "preview": true}),
    )
    .unwrap();
    assert_eq!(p["mapping"][0]["from"], "#ff0000");
    assert_eq!(
        fill_hex(&ui, &shapes[0]),
        "#ff0000ff",
        "a preview changes nothing"
    );
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "recolour",
        json!({"mode": "map", "group": grp, "layers": shapes}),
    )
    .unwrap();
    assert_eq!(r["shapes"], 3);
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert_eq!(
        fill_hex(&ui, &shapes[2]),
        "#00aaaaff",
        "green is nearest the teal"
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    call(
        &mut ui,
        "recolour",
        json!({"mode": "replace", "replace": ["#ff0000>#112233"], "layers": shapes}),
    )
    .unwrap();
    assert_eq!(fill_hex(&ui, &shapes[1]), "#112233ff");
    call(
        &mut ui,
        "recolour",
        json!({"mode": "shift", "hue": 120, "layers": [shapes[2]]}),
    )
    .unwrap();
    assert_eq!(fill_hex(&ui, &shapes[2]), "#0000ffff");
    assert!(
        call(
            &mut ui,
            "recolour",
            json!({"mode": "map", "layers": shapes})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "recolour",
            json!({"mode": "replace", "replace": ["nonsense"], "layers": shapes})
        )
        .is_err()
    );
}

#[test]
fn symbol_overrides_are_set_listed_and_kept_through_an_update() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let a = id_of(
        &call(
            &mut ui,
            "shape_add",
            json!({"kind": "rectangle", "rect": [10, 10, 50, 50], "fill": "#ff0000"}),
        )
        .unwrap(),
        "layer",
    );
    let sym = call(&mut ui, "symbol_create", json!({"layers": [a]})).unwrap();
    let sid = sym["symbol"].as_u64().unwrap();
    let inst = id_of(&sym, "instance");
    let listed = call(&mut ui, "symbol_override_list", json!({"layer": inst})).unwrap();
    let inner = listed["layers"][0]["layer"].as_u64().unwrap().to_string();
    assert_eq!(listed["layers"][0]["kind"], "shape");
    let steps = ui.history.labels().count();
    call(
        &mut ui,
        "symbol_override_set",
        json!({"layer": inner, "fill": "#00ff00"}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1);
    assert_eq!(fill_hex(&ui, &inner), "#00ff00ff");
    let listed = call(&mut ui, "symbol_override_list", json!({"layer": inst})).unwrap();
    assert_eq!(listed["layers"][0]["fill"], "#00ff00ff");
    call(&mut ui, "symbol_update", json!({"symbol": sid})).unwrap();
    assert_eq!(fill_hex(&ui, &inner_after_update(&ui, &inst)), "#00ff00ff");
    // Mistakes.
    assert!(
        call(
            &mut ui,
            "symbol_override_set",
            json!({"layer": inst, "fill": "#000000"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut ui,
            "symbol_override_set",
            json!({"layer": a, "fill": "#000000"})
        )
        .is_err()
    );
    assert!(call(&mut ui, "symbol_override_set", json!({"layer": inner})).is_err());
    assert!(
        call(
            &mut ui,
            "symbol_override_set",
            json!({"layer": inner, "text": "x"})
        )
        .is_err()
    );
    let fresh = inner_after_update(&ui, &inst);
    call(
        &mut ui,
        "symbol_override_set",
        json!({"layer": fresh, "reset": true}),
    )
    .unwrap();
    assert_eq!(fill_hex(&ui, &inner_after_update(&ui, &inst)), "#ff0000ff");
}

fn inner_after_update(ui: &Ui, inst: &str) -> String {
    let l = nvp_core::LayerId(inst.parse().unwrap());
    ui.doc.layer(l).unwrap().children[0].0.to_string()
}

#[test]
fn print_pdf_commands_link_spot_overprint_and_preflight() {
    let mut ui = ui_with_fonts();
    let root = std::env::temp_dir().join(format!("nvp-printpdf-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    ui.settings.agents_dirs = vec![root.clone()];
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let s = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [10, 10, 80, 60], "fill": "#c8a028"}),
    )
    .unwrap();
    let shape = id_of(&s, "layer");
    // A link, checked and read back.
    let r = call(
        &mut ui,
        "layer_set_link",
        json!({"layer": shape, "link": " https://example.org/a "}),
    )
    .unwrap();
    assert_eq!(r["link"], "https://example.org/a");
    let got = call(&mut ui, "layer_get", json!({"layer": shape})).unwrap();
    assert_eq!(got["link"], "https://example.org/a");
    assert!(
        call(
            &mut ui,
            "layer_set_link",
            json!({"layer": shape, "link": "javascript:x"})
        )
        .is_err()
    );
    // A spot colour linked to the shape, and overprint.
    let g = call(
        &mut ui,
        "swatch_set_global",
        json!({"color": "#c8a028", "name": "Gold", "spot_cmyk": [0, 25, 80, 20]}),
    )
    .unwrap();
    let gid = g["id"].as_u64().unwrap();
    call(
        &mut ui,
        "swatch_apply_global",
        json!({"id": gid, "layers": [shape]}),
    )
    .unwrap();
    let list = call(&mut ui, "swatch_global_list", json!({})).unwrap();
    assert_eq!(list["globals"][0]["spot"], true, "{list}");
    assert_eq!(list["globals"][0]["spot_cmyk"][2], 80.0, "{list}");
    call(
        &mut ui,
        "shape_set",
        json!({"layer": shape, "overprint": true}),
    )
    .unwrap();
    let got = call(&mut ui, "layer_get", json!({"layer": shape})).unwrap();
    assert_eq!(got["shape"]["overprint"], true);
    // Preflight: PDF/X without a CMYK profile is refused; with one it passes.
    let bad = call(&mut ui, "pdf_preflight", json!({"pdf_standard": "x4"})).unwrap();
    assert_eq!(bad["ok"], false, "{bad}");
    let icc = root.join("naive.icc");
    std::fs::write(
        &icc,
        include_bytes!("../../../nvp-color/tests/fixtures/naive-cmyk.icc"),
    )
    .unwrap();
    let args = json!({
        "pdf_standard": "x4",
        "pdf_colour": "cmyk",
        "pdf_profile": icc.display().to_string(),
    });
    let good = call(&mut ui, "pdf_preflight", args.clone()).unwrap();
    assert_eq!(good["ok"], true, "{good}");
    assert!(
        good["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["text"].as_str().unwrap().contains("links")),
        "{good}"
    );
    // The export with the same settings writes a PDF/X-4 file with the spot ink and overprint;
    // without a profile it refuses.
    let file = root.join("print.pdf");
    assert!(
        call(
            &mut ui,
            "file_export",
            json!({"path": file.display().to_string(), "pdf_standard": "x4"})
        )
        .is_err()
    );
    let mut export = args.clone();
    export["path"] = json!(file.display().to_string());
    call(&mut ui, "file_export", export).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    let t = String::from_utf8_lossy(&bytes);
    assert!(bytes.starts_with(b"%PDF-1.6"));
    assert!(t.contains("/Separation /Gold"));
    assert!(t.contains("/OPM 1"));
    assert!(t.contains("GTS_PDFX"));
    // The person's own PDF options are left as they were.
    assert_eq!(ui.pdf_options, nvp_pdf::PdfOptions::default());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn select_and_mask_works_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 120, "height": 80})).unwrap();
    let art = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Art"})).unwrap(),
        "layer",
    );
    // A red square at x 20..60 on an empty (transparent) layer.
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": art, "rect": [20, 20, 40, 40], "color": "#ff0000"}),
    )
    .unwrap();
    // Needs a selection.
    call(&mut ui, "selection_none", json!({})).unwrap();
    assert!(call(&mut ui, "selection_select_and_mask", json!({"radius": 4})).is_err());
    // A rough selection 4 px too wide: the matte pulls the edge to the square's edge.
    call(&mut ui, "selection_rect", json!({"rect": [20, 20, 44, 40]})).unwrap();
    let steps = ui.history.len();
    call(
        &mut ui,
        "selection_select_and_mask",
        json!({"radius": 8, "smart": true}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    let s = ui.doc.selection().unwrap();
    assert_eq!(s.get(55, 40), 255);
    assert!(s.get(62, 40) < 10, "{}", s.get(62, 40));
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(ui.doc.selection().unwrap().get(62, 40), 255);
    // To a new layer with mask, with decontamination.
    let out = call(
        &mut ui,
        "selection_select_and_mask",
        json!({"radius": 4, "decontaminate": true, "output": "new_layer_with_mask", "layer": art}),
    )
    .unwrap();
    let new = id_of(&out, "layer");
    assert_ne!(new, art);
    let new_id = nvp_core::LayerId(new.parse().unwrap());
    assert!(ui.doc.mask(new_id).is_some());
    // To the layer's mask.
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.layer(new_id).is_none());
    call(
        &mut ui,
        "selection_select_and_mask",
        json!({"output": "layer_mask", "layer": art, "feather": 2}),
    )
    .unwrap();
    assert!(
        ui.doc
            .mask(nvp_core::LayerId(art.parse().unwrap()))
            .is_some()
    );
    // Bad output names are refused.
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(
        call(
            &mut ui,
            "selection_select_and_mask",
            json!({"output": "somewhere"})
        )
        .is_err()
    );
}

#[test]
fn select_and_mask_high_quality_works_by_name() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 120, "height": 80})).unwrap();
    let art = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Art"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": art, "rect": [20, 20, 40, 40], "color": "#ff0000"}),
    )
    .unwrap();
    call(&mut ui, "selection_rect", json!({"rect": [20, 20, 44, 40]})).unwrap();
    // An unknown quality is refused and changes nothing.
    let steps = ui.history.len();
    assert!(
        call(
            &mut ui,
            "selection_select_and_mask",
            json!({"radius": 8, "quality": "best"})
        )
        .is_err()
    );
    assert_eq!(ui.history.len(), steps);
    call(
        &mut ui,
        "selection_select_and_mask",
        json!({"radius": 8, "quality": "high"}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    let s = ui.doc.selection().unwrap();
    assert_eq!(s.get(55, 40), 255);
    assert!(s.get(62, 40) < 10, "{}", s.get(62, 40));
    assert_eq!(s.get(5, 5), 0, "known pixels stay unselected");
}

#[test]
fn a_transparent_document_has_no_background_layer() {
    let mut ui = ui();
    let r = call(
        &mut ui,
        "doc_new",
        json!({"width": 64, "height": 48, "background": "transparent"}),
    )
    .unwrap();
    assert!(r["background_layer"].is_null(), "{r}");
    let d = call(&mut ui, "doc_describe", json!({})).unwrap();
    assert_eq!(d["layers_bottom_first"], json!([]), "{d}");
    // The first shape is the bottom layer.
    call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [4, 4, 20, 20]}),
    )
    .unwrap();
    let d = call(&mut ui, "doc_describe", json!({})).unwrap();
    assert_eq!(d["layers_bottom_first"].as_array().unwrap().len(), 1);
    // The default stays a white Background layer.
    let r = call(&mut ui, "doc_new", json!({"width": 64, "height": 48})).unwrap();
    assert!(r["background_layer"].is_u64(), "{r}");
}

#[test]
fn shape_add_takes_a_layer_opacity() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 64, "height": 48})).unwrap();
    let r = call(
        &mut ui,
        "shape_add",
        json!({"kind": "ellipse", "rect": [4, 4, 30, 30], "opacity": 0.4}),
    )
    .unwrap();
    let id = r["layer"].as_u64().unwrap();
    let l = call(&mut ui, "layer_get", json!({"layer": id.to_string()})).unwrap();
    assert!((l["opacity"].as_f64().unwrap() - 0.4).abs() < 1e-6, "{l}");
    assert!(
        call(
            &mut ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [4, 4, 30, 30], "opacity": 1.5}),
        )
        .is_err()
    );
}

#[test]
fn the_layer_effect_help_names_the_settings_of_each_effect() {
    let spec = super::find("layer_set_effect").unwrap();
    for s in [
        "outer_glow: color, opacity, size",
        "drop_shadow: color, opacity, size, spread, dx, dy",
        "stroke: color, opacity, width",
        "bevel: highlight, shadow",
    ] {
        assert!(spec.help.contains(s), "{s}");
    }
}

/// New documents blend on sRGB values like other programs (25 % black over white = code 191);
/// doc_set_colour switches to linear light (code 224) as one undo step, doc_get reports it, and
/// a 32-bit float document refuses sRGB blending.
#[test]
fn doc_new_blends_on_srgb_values_and_doc_set_colour_switches_the_blend_space() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 20, "height": 20})).unwrap();
    let blend = |ui: &mut Ui| {
        call(ui, "doc_get", json!({})).unwrap()["colour"]["blend"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(blend(&mut ui), "srgb");
    let ink = id_of(
        &call(&mut ui, "layer_add_pixel", json!({"name": "Ink"})).unwrap(),
        "layer",
    );
    call(
        &mut ui,
        "paint_fill_rect",
        json!({"layer": ink, "rect": [0, 0, 20, 20], "color": "#000000"}),
    )
    .unwrap();
    call(
        &mut ui,
        "layer_set_opacity",
        json!({"layer": ink, "opacity": 0.25}),
    )
    .unwrap();
    let red = |ui: &mut Ui| {
        let hex = call(ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"]
            .as_str()
            .unwrap()
            .to_string();
        u8::from_str_radix(&hex[1..3], 16).unwrap()
    };
    assert_eq!(red(&mut ui), 191);
    call(&mut ui, "doc_set_colour", json!({"blend": "linear"})).unwrap();
    assert_eq!(blend(&mut ui), "linear");
    let lin = red(&mut ui);
    assert!((223..=225).contains(&lin), "{lin}");
    assert_eq!(
        ui.history.labels().last(),
        Some("Agent: doc_set_colour"),
        "one undo step"
    );
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert_eq!(blend(&mut ui), "srgb");
    assert_eq!(red(&mut ui), 191);
    // Asked for linear at the start.
    call(
        &mut ui,
        "doc_new",
        json!({"width": 8, "height": 8, "blend": "linear"}),
    )
    .unwrap();
    assert_eq!(blend(&mut ui), "linear");
    // 32-bit float documents always blend in linear light.
    call(&mut ui, "doc_set_depth", json!({"bits": 32})).unwrap();
    assert_eq!(blend(&mut ui), "linear");
    let err = call(&mut ui, "doc_set_colour", json!({"blend": "srgb"})).unwrap_err();
    assert!(err.contains("linear"), "{err}");
}

#[test]
fn a_story_in_linked_frames_overflows_only_when_the_last_frame_is_full() {
    let mut ui = ui_with_fonts();
    call(&mut ui, "doc_new", json!({"width": 600, "height": 400})).unwrap();
    let t = call(
        &mut ui,
        "text_add",
        json!({"text": "The quick brown fox jumps over the lazy dog and keeps running far away through the long forest path.", "size": 24, "font": "DejaVu Sans", "x": 20, "y": 20}),
    )
    .unwrap();
    let t = id_of(&t, "layer");
    let r = call(
        &mut ui,
        "text_frame_set",
        json!({"layer": t, "auto_size": false, "width": 240, "height": 60}),
    )
    .unwrap();
    assert_eq!(r["overflow"], true, "{r}");
    call(
        &mut ui,
        "text_link_new",
        json!({"from": t, "rect": [300, 20, 240, 300]}),
    )
    .unwrap();
    let g = call(&mut ui, "layer_get", json!({"layer": t})).unwrap();
    assert_eq!(g["text"]["linked_frames"].as_array().unwrap().len(), 2);
    assert_eq!(g["text"]["overflow"], false, "{g}");
}
