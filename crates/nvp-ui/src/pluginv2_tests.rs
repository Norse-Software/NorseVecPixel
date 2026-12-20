//! Plugin interface version 2: reads given with the input, registry calls in the answer, and
//! permissions the user grants.

use std::path::PathBuf;
use std::sync::Arc;

use nvp_core::TiledMask;
use nvp_plugin::Plugin;

use crate::app::Ui;

/// A version 2 plugin whose command answers with `reply` (an operation and registry calls).
fn calls_plugin(root: &std::path::Path, reply: &str) -> PathBuf {
    let escaped = reply.replace('\\', "\\\\").replace('"', "\\\"");
    let wat = format!(
        r#"(module
          (memory (export "memory") 1)
          (data (i32.const 2048) "{escaped}")
          (global $heap (mut i32) (i32.const 8192))
          (func (export "nvp_abi_version") (result i32) i32.const 2)
          (func (export "nvp_alloc") (param $len i32) (result i32)
            (local $p i32) (local $end i32)
            global.get $heap local.set $p
            local.get $p local.get $len i32.add local.set $end
            (block $done
              (loop $grow
                local.get $end memory.size i32.const 16 i32.shl i32.le_u br_if $done
                i32.const 1 memory.grow i32.const -1 i32.eq
                (if (then i32.const 0 return))
                br $grow))
            local.get $end global.set $heap
            local.get $p)
          (func (export "nvp_command") (param i32 i32 i32) (result i64)
            i64.const {len} i64.const 32 i64.shl i64.const 2048 i64.or))"#,
        len = reply.len()
    );
    let dir = root.join("grid");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"format": "norsevecpixel-plugin", "manifest_version": 2, "id": "grid",
            "name": "Grid", "version": "2", "wasm": "p.wasm", "permissions": ["edit"],
            "commands": [{"id": "make", "name": "Make", "reads": ["contents"]}]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("p.wasm"), wat::parse_str(wat).unwrap()).unwrap();
    dir
}

fn run_command(ui: &mut Ui, plugin: Arc<Plugin>) {
    ui.start_plugin_command(plugin, "make".into(), vec![]);
    assert!(ui.plugin_busy(), "{:?}", ui.message);
    for _ in 0..600 {
        if !ui.poll_plugin_command() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the plugin never answered");
}

const REPLY: &str = r#"{"message":"Grid made","ops":[{"op":"add_layer","name":"Grid","kind":"group","as":"g"}],"calls":[{"name":"shape_add","args":{"kind":"ellipse","rect":[10,10,20,20],"name":"Dot","parent":"Grid"}},{"name":"layer_set_opacity","args":{"layer":"Dot","opacity":0.5}}]}"#;

#[test]
fn a_version_2_command_runs_registry_calls_only_with_granted_permissions() {
    let root = std::env::temp_dir().join(format!("nvp-ui-v2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    calls_plugin(&root, REPLY);
    let mut ui = Ui::demo();
    ui.plugins.load_from(Some(&root));
    let plugin = Arc::clone(&ui.plugins.plugins()[0]);
    assert!(plugin.is_ready(), "{:?}", plugin.status);
    assert_eq!(plugin.abi, 2);
    let (layers, steps) = (ui.doc.walk().len(), ui.history.len());
    // Not ticked: the calls are refused and the operation before them is taken back.
    run_command(&mut ui, Arc::clone(&plugin));
    let m = ui.message.clone().unwrap_or_default();
    assert!(m.contains("not allowed"), "{m}");
    assert_eq!((ui.doc.walk().len(), ui.history.len()), (layers, steps));
    // Ticked: one undo step with the group, the dot and its opacity.
    ui.settings
        .plugin_perms
        .insert("grid".into(), vec!["edit".into()]);
    run_command(&mut ui, Arc::clone(&plugin));
    assert!(
        ui.message.clone().unwrap_or_default().contains("Grid made"),
        "{:?}",
        ui.message
    );
    assert_eq!(ui.doc.walk().len(), layers + 2);
    assert_eq!(ui.history.len(), steps + 1);
    let dot = ui
        .doc
        .walk()
        .into_iter()
        .find(|id| ui.doc.layer(*id).is_some_and(|l| l.name == "Dot"))
        .unwrap();
    assert_eq!(ui.doc.layer(dot).unwrap().opacity, 0.5);
    ui.undo();
    assert_eq!(ui.doc.walk().len(), layers);
    // A version 1 plugin cannot answer with calls.
    let reply = nvp_plugin::parse_reply(REPLY.as_bytes()).unwrap();
    assert!(ui.apply_plugin_answer(&reply, 1, u32::MAX).is_err());
    assert_eq!(ui.doc.walk().len(), layers);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_version_2_command_reads_pixels_selection_and_contents_within_bounds() {
    let mut ui = Ui::demo();
    let id = ui
        .doc
        .add_layer(None, "Photo", nvp_core::LayerKind::Pixel)
        .unwrap();
    ui.doc
        .pixels_mut(id)
        .unwrap()
        .fill_rect(4, 4, 8, 8, [10, 20, 30, 255]);
    ui.select_only(id);
    let (cw, ch) = ui.doc.canvas_size();
    ui.doc
        .set_selection(Some(TiledMask::rect(cw, ch, 4, 4, 6, 6)));
    let m = ui
        .plugin_reads(&["pixels".into(), "selection".into(), "contents".into()])
        .unwrap();
    let p = &m["pixels"];
    assert_eq!((p["x"].as_u64(), p["width"].as_u64()), (Some(4), Some(2)));
    let rgba = nvp_core::base64::decode(p["rgba"].as_str().unwrap()).unwrap();
    assert_eq!(rgba.len(), 2 * 2 * 4);
    assert_eq!(&rgba[..4], &[10, 20, 30, 255]);
    let s = &m["selection"];
    assert_eq!(s["width"], 2);
    let mask = nvp_core::base64::decode(s["mask"].as_str().unwrap()).unwrap();
    assert!(mask.iter().all(|v| *v == 255));
    assert_eq!(m["contents"].as_array().unwrap().len(), 1);
    assert!(
        m["contents"][0].to_string().contains("Photo"),
        "{}",
        m["contents"][0]
    );
    // No pixel layer selected: refused with a reason.
    ui.selected = None;
    assert!(ui.plugin_reads(&["pixels".into()]).is_err());
}

/// The cost of one plugin command call (a fresh sandbox per call) and of applying its calls.
/// `cargo test --release -p nvp-ui plugin_call_overhead -- --ignored --nocapture`
#[test]
#[ignore]
fn plugin_call_overhead() {
    let root = std::env::temp_dir().join(format!("nvp-ui-v2-perf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    calls_plugin(&root, REPLY);
    let mut ui = Ui::demo();
    ui.plugins.load_from(Some(&root));
    let plugin = Arc::clone(&ui.plugins.plugins()[0]);
    let input = br#"{"abi":2,"command":"make","params":{},"document":{"layers":[]}}"#;
    let n = 1000;
    let t = std::time::Instant::now();
    for _ in 0..n {
        plugin
            .run_command("make", input, &nvp_plugin::Limits::default())
            .unwrap();
    }
    let per = t.elapsed().as_secs_f64() * 1e6 / f64::from(n);
    println!("plugin command call (instantiate + call + read answer): {per:.1} us");
    ui.settings
        .plugin_perms
        .insert("grid".into(), vec!["edit".into()]);
    let reply = nvp_plugin::parse_reply(REPLY.as_bytes()).unwrap();
    let groups = ui.plugin_groups(plugin.manifest.as_ref().unwrap());
    let mut spent = std::time::Duration::ZERO;
    for _ in 0..200 {
        let t = std::time::Instant::now();
        ui.apply_plugin_answer(&reply, 2, groups).unwrap();
        spent += t.elapsed();
        // Undone each time, so the names in the answer stay unique.
        ui.undo();
    }
    println!(
        "applying an answer of 1 operation + 2 registry calls: {:.1} us",
        spent.as_secs_f64() * 1e6 / 200.0
    );
    let _ = std::fs::remove_dir_all(&root);
}
