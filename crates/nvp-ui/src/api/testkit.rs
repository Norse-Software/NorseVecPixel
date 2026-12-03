//! Shared by the protocol tests so ONE conversation runs in both modes of the program: a
//! JSON-RPC client over any stream, the two ways of driving the program (`Mode::Live` = the
//! windowed frame loop with fake window pictures, `Mode::Headless` = the real headless `Host`
//! over a stream pair, as `norsevecpixel --mcp` runs it), and the conversation itself.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use serde_json::{Value, json};

use super::{ALL_GROUPS, Group, find, registry, windowless};
use crate::app::Ui;
use crate::headless::{Host, Mode as HeadlessMode, Options};

/// Which program a test talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The windowed program's `Ui` (frames driven by the test, window pictures faked).
    Live,
    /// `Ui::headless` driven by `headless::Host`.
    Headless,
}

/// The bundled test font folder (DejaVu Sans).
pub(crate) fn font_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../nvp-text/tests/fonts")
}

/// A program with agents on (every group) and the test font, in either mode.
pub(crate) fn ui(mode: Mode) -> Ui {
    match mode {
        Mode::Live => {
            let mut ui = Ui::demo();
            super::host::test_link(&mut ui);
            let mut lib = nvp_text::FontLibrary::empty();
            lib.add_font_data(
                include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec(),
            );
            ui.set_fonts(lib);
            ui
        }
        Mode::Headless => {
            let mut o = Options::new(HeadlessMode::Stdio);
            o.groups = ALL_GROUPS & !Group::Ai.bit();
            o.system_fonts = false;
            o.font_dirs = vec![font_dir()];
            Ui::headless(&o)
        }
    }
}

/// The names agents of this mode see in tools/list with `groups` switched on.
pub(crate) fn listed(mode: Mode, groups: u32) -> Vec<&'static str> {
    registry()
        .iter()
        .filter(|s| (groups | Group::Read.bit()) & s.group.bit() != 0)
        .filter(|s| mode == Mode::Live || !windowless::needs_window(s.name))
        .map(|s| s.name)
        .collect()
}

/// One request/answer at a time over a stream.
pub(crate) struct Client {
    out: Box<dyn Write + Send>,
    input: BufReader<Box<dyn Read + Send>>,
    next: u64,
}

impl Client {
    /// Over the program's socket, after the token handshake.
    pub(crate) fn socket(socket: &Path, token: &str) -> Self {
        let stream = UnixStream::connect(socket).unwrap();
        let mut c = Self::stream(stream);
        writeln!(c.out, "{}", json!({"hello": token.trim()})).unwrap();
        let mut line = String::new();
        c.input.read_line(&mut line).unwrap();
        assert!(line.contains("true"), "{line}");
        c
    }

    /// Over a plain stream (stdio-like: no handshake).
    pub(crate) fn stream(stream: UnixStream) -> Self {
        let out = stream.try_clone().unwrap();
        Self {
            out: Box::new(out),
            input: BufReader::new(Box::new(stream)),
            next: 1,
        }
    }

    pub(crate) fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(
            self.out,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
        .unwrap();
        let mut l = String::new();
        self.input.read_line(&mut l).unwrap();
        let v: Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["id"], id, "{v}");
        v
    }

    pub(crate) fn tool(&mut self, name: &str, args: Value) -> (bool, Value) {
        let r = self.ask("tools/call", json!({"name": name, "arguments": args}));
        let res = &r["result"];
        let text = res["content"][0]["text"].as_str().unwrap_or("").to_string();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (!res["isError"].as_bool().unwrap_or(true), value)
    }
}

/// The windowed program's frame loop: every frame may carry a window picture (what eframe sends
/// after a ViewportCommand::Screenshot), so render_screenshot can finish.
pub(crate) fn run_live(
    ui: &mut Ui,
    ctx: &egui::Context,
    client: &std::thread::JoinHandle<&'static str>,
) {
    let started = std::time::Instant::now();
    let image = std::sync::Arc::new(egui::ColorImage::new([8, 6], vec![egui::Color32::RED; 48]));
    while !client.is_finished() {
        let raw = egui::RawInput {
            events: vec![egui::Event::Screenshot {
                viewport_id: egui::ViewportId::ROOT,
                user_data: egui::UserData::default(),
                image: image.clone(),
            }],
            ..egui::RawInput::default()
        };
        ctx.begin_pass(raw);
        ui.service_tick(ctx);
        let mut out = ctx.end_pass();
        out.textures_delta.clear();
        std::thread::sleep(std::time::Duration::from_millis(3));
        assert!(started.elapsed().as_secs() < 60, "the conversation hung");
    }
}

/// Runs `talk` as an agent of the headless program over a stream pair: the program side is the
/// real headless loop, which ends when the agent's side of the stream closes.
pub(crate) fn run_headless(
    ui: Ui,
    talk: impl FnOnce(Client) -> &'static str + Send + 'static,
) -> (Ui, &'static str) {
    let mut host = Host::new(ui);
    let (program, agent) = UnixStream::pair().unwrap();
    let ctx = host.ctx.clone();
    let ended =
        host.ui
            .api_attach_stream(&ctx, BufReader::new(program.try_clone().unwrap()), program);
    let client = std::thread::spawn(move || talk(Client::stream(agent)));
    host.run_until(|| ended.load(std::sync::atomic::Ordering::Relaxed));
    let said = client.join().expect("the agent side panicked");
    (host.ui, said)
}

/// The conversation an agent has with the program, the same in both modes: initialize,
/// tools/list with schema checks, representative calls across the groups, pictures, a
/// background job, teaching errors, a refused group, transactions with commit and abort.
/// `names` are the tools the agent must see; `export` is a file in an allowed folder.
pub(crate) fn conversation(
    c: &mut Client,
    mode: Mode,
    names: &[&'static str],
    export: &Path,
) -> &'static str {
    let init = c.ask("initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(init["result"]["serverInfo"]["name"], "norsevecpixel");
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.len() > 100);
    assert_eq!(instructions.contains("HEADLESS"), mode == Mode::Headless);
    // tools/list: every enabled command, unique names, valid schemas with documented params.
    let tools = c.ask("tools/list", json!({}));
    let list = tools["result"]["tools"].as_array().unwrap().clone();
    let mut seen = std::collections::BTreeSet::new();
    for t in &list {
        let name = t["name"].as_str().unwrap();
        assert!(seen.insert(name.to_string()), "{name} twice");
        assert!(name.len() <= 64, "{name} longer than 64");
        assert!(
            t["description"].as_str().unwrap().len() >= 10,
            "{name} has no description"
        );
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        for (p, v) in schema["properties"].as_object().unwrap() {
            assert!(
                v["description"]
                    .as_str()
                    .is_some_and(|d| !d.trim().is_empty()),
                "{name}.{p} undocumented"
            );
            assert!(v["type"].is_string(), "{name}.{p} has no type");
        }
        if let Some(req) = schema["required"].as_array() {
            for r in req {
                assert!(
                    schema["properties"].get(r.as_str().unwrap()).is_some(),
                    "{name}: required {r} is not a property"
                );
            }
        }
    }
    assert_eq!(
        seen.len(),
        names.len(),
        "tools/list and the registry differ"
    );
    for n in names {
        assert!(seen.contains(*n), "{n} missing from tools/list");
    }
    // Fifteen representative calls across the groups.
    let (good, doc) = c.tool("doc_new", json!({"width": 120, "height": 90}));
    assert!(good, "{doc}");
    let (good, l) = c.tool("layer_add_pixel", json!({"name": "Agent paint"}));
    assert!(good, "{l}");
    let layer = l["layer"].to_string().trim_matches('"').to_string();
    let calls: Vec<(&str, Value)> = vec![
        (
            "paint_stroke",
            json!({"layer": layer, "points": [10, 10, 60, 40], "color": "#ff0000", "size": 8}),
        ),
        (
            "shape_add",
            json!({"kind": "ellipse", "rect": [60, 20, 40, 30]}),
        ),
        (
            "text_add",
            json!({"text": "Hello", "x": 5, "y": 60, "font": "DejaVu Sans", "size": 14}),
        ),
        ("selection_rect", json!({"rect": [0, 0, 50, 50]})),
        ("adjustment_add", json!({"kind": "exposure", "stops": 0.5})),
        (
            "filter_add",
            json!({"filter": "gaussian_blur", "radius": 1}),
        ),
        ("layer_get", json!({"layer": layer})),
        ("doc_get", json!({})),
        ("doc_describe", json!({})),
        ("doc_histogram", json!({"bins": 0})),
        ("guide_add", json!({"horizontal": false, "position": 30})),
        ("view_zoom", json!({"percent": 200})),
        ("history_list", json!({})),
        (
            "export_preset_add",
            json!({"name": "Half", "format": "jpeg", "scale": 0.5}),
        ),
    ];
    for (name, args) in &calls {
        let (good, v) = c.tool(name, args.clone());
        assert!(good, "{name}: {v}");
    }
    // Pictures come back as image content.
    let r = c.ask(
        "tools/call",
        json!({"name": "render_document", "arguments": {"max_size": 64}}),
    );
    assert_eq!(r["result"]["content"][1]["type"], "image", "{r}");
    assert!(r["result"]["content"][1]["data"].as_str().unwrap().len() > 50);
    let (good, v) = c.tool("render_screenshot", json!({"max_size": 64}));
    match mode {
        Mode::Live => assert!(good, "{v}"),
        Mode::Headless => assert!(
            !good && v.as_str().unwrap().contains("render_document"),
            "a window picture is refused headless with advice: {v}"
        ),
    }
    // A background job: the answer comes when the file is written.
    let (good, v) = c.tool("file_export", json!({"path": export.to_string_lossy()}));
    assert!(good, "{v}");
    assert!(export.exists());
    // Teaching errors.
    let (good, v) = c.tool("layer_add_pixle", json!({}));
    assert!(!good && v.as_str().unwrap().contains("did you mean"), "{v}");
    let (good, v) = c.tool(
        "layer_set_opacity",
        json!({"layer": layer, "opacity": "lots"}),
    );
    assert!(!good && v.as_str().unwrap().contains("opacity"), "{v}");
    let (good, v) = c.tool(
        "layer_set_opacity",
        json!({"layer": "no such layer", "opacity": 1}),
    );
    assert!(!good, "{v}");
    // Settings are off by default in both modes.
    let (good, v) = c.tool("settings_set", json!({"grid": true}));
    let says = v.as_str().unwrap_or("");
    assert!(!good, "{v}");
    match mode {
        Mode::Live => assert!(says.contains("switched off"), "{v}"),
        Mode::Headless => assert!(says.contains("--groups"), "{v}"),
    }
    // Transactions: commit makes one step; abort undoes.
    let before = c.tool("history_list", json!({})).1["total"]
        .as_u64()
        .unwrap();
    assert!(c.tool("tx_begin", json!({"label": "two layers"})).0);
    assert!(c.tool("layer_add_pixel", json!({"name": "t1"})).0);
    assert!(c.tool("layer_add_pixel", json!({"name": "t2"})).0);
    assert!(c.tool("tx_commit", json!({})).0);
    let after = c.tool("history_list", json!({})).1["total"]
        .as_u64()
        .unwrap();
    assert_eq!(after, before + 1);
    assert!(c.tool("tx_begin", json!({"label": "dropped"})).0);
    assert!(c.tool("layer_add_pixel", json!({"name": "gone"})).0);
    assert!(c.tool("tx_abort", json!({})).0);
    let found = c.tool("layer_find", json!({"name": "gone"})).1;
    assert_eq!(found["layers"].as_array().map_or(0, Vec::len), 0, "{found}");
    // The tools listed are exactly the ones that are not refused.
    for t in &list {
        let s = find(t["name"].as_str().unwrap()).unwrap();
        assert!(mode == Mode::Live || !windowless::needs_window(s.name));
    }
    "done"
}
