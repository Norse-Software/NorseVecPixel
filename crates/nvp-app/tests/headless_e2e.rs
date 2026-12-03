//! The real binary in headless mode, started the way an agent client (or CI job) starts it:
//! as a subprocess with NO display (`DISPLAY`, `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR` are
//! removed from its environment), talking MCP over its standard input and output.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_norsevecpixel")
}

fn fonts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../nvp-text/tests/fonts")
}

/// A fresh folder for one test.
fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// The binary with no display of any kind.
fn headless(args: &[&str]) -> Command {
    let mut c = Command::new(binary());
    c.args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_RUNTIME_DIR")
        .env("RUST_BACKTRACE", "1");
    c
}

struct Agent {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    next: u64,
}

impl Agent {
    fn start(dir: &Path, extra: &[&str]) -> Self {
        let font_dir = fonts();
        let mut args = vec![
            "--mcp",
            "--allow-dir",
            dir.to_str().unwrap(),
            "--no-system-fonts",
            "--font-dir",
            font_dir.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let mut child = headless(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary starts");
        let to = child.stdin.take();
        let from = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            to,
            from,
            next: 1,
        }
    }

    fn send(&mut self, v: &Value) {
        let to = self.to.as_mut().unwrap();
        writeln!(to, "{v}").unwrap();
        to.flush().unwrap();
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "the program closed its output");
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(v["id"], id, "{v}");
        v
    }

    fn tool(&mut self, name: &str, args: Value) -> (bool, Value, Value) {
        let r = self.ask("tools/call", json!({"name": name, "arguments": args}));
        let res = r["result"].clone();
        let text = res["content"][0]["text"].as_str().unwrap_or("").to_string();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (!res["isError"].as_bool().unwrap_or(true), value, res)
    }

    fn ok(&mut self, name: &str, args: Value) -> Value {
        let (good, v, _) = self.tool(name, args.clone());
        assert!(good, "{name} {args}: {v}");
        v
    }

    /// Closes standard input and waits for the program to end by itself.
    fn finish(mut self) -> (i32, String) {
        drop(self.to.take());
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let mut err = String::new();
                if let Some(mut e) = self.child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                return (status.code().unwrap_or(-1), err);
            }
            if started.elapsed() > Duration::from_secs(30) {
                let _ = self.child.kill();
                panic!("the program did not end after its input closed");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn layer_id(v: &Value) -> String {
    match &v["layer"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[test]
fn a_whole_mcp_conversation_with_the_headless_binary() {
    let dir = folder("mcp");
    let started = Instant::now();
    let mut a = Agent::start(&dir, &[]);
    let init = a.ask(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "clientInfo": {"name": "e2e", "version": "1"}}),
    );
    let startup = started.elapsed();
    assert_eq!(init["result"]["serverInfo"]["name"], "norsevecpixel");
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("HEADLESS")
    );
    // Starting is quick: no window, fonts load while the agent says hello.
    assert!(startup < Duration::from_secs(5), "startup took {startup:?}");
    a.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    // tools/list: no window-only commands, no AI or settings by default, schemas valid.
    let tools = a.ask("tools/list", json!({}));
    let list = tools["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = list.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.len() > 200, "{} tools", names.len());
    for absent in [
        "render_screenshot",
        "workspace_save",
        "shortcuts_import",
        "ai_generate_image",
        "settings_set",
    ] {
        assert!(!names.contains(&absent), "{absent} is listed");
    }
    for present in [
        "doc_new",
        "shape_add",
        "text_add",
        "file_export",
        "render_document",
        "tx_begin",
    ] {
        assert!(names.contains(&present), "{present} is missing");
    }
    for t in list {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
    }

    // A document with a shape, text in the bundled font, a pixel stroke and a live filter.
    a.ok("doc_new", json!({"width": 200, "height": 120}));
    let shape = layer_id(&a.ok(
        "shape_add",
        json!({"kind": "star", "rect": [10, 10, 80, 80], "fill": "#2060ff", "stroke": "#000000"}),
    ));
    let fonts = a.ok("font_list", json!({}));
    assert!(fonts.to_string().contains("DejaVu Sans"), "{fonts}");
    let text = layer_id(&a.ok(
        "text_add",
        json!({"text": "Headless", "x": 100, "y": 40, "font": "DejaVu Sans", "size": 18, "color": "#202020"}),
    ));
    let paint = layer_id(&a.ok("layer_add_pixel", json!({"name": "Paint"})));
    a.ok(
        "paint_stroke",
        json!({"layer": paint, "points": [20, 100, 180, 100], "color": "#ff0000", "size": 6}),
    );
    a.ok(
        "filter_add",
        json!({"filter": "gaussian_blur", "radius": 1}),
    );
    let got = a.ok("layer_get", json!({"layer": text}));
    assert!(got.to_string().contains("Headless"), "{got}");
    assert!(a.ok("layer_get", json!({"layer": shape})).is_object());

    // Pictures: an image from render_document.
    let (good, _, res) = a.tool("render_document", json!({"max_size": 128}));
    assert!(good);
    assert_eq!(res["content"][1]["type"], "image", "{res}");
    assert_eq!(res["content"][1]["mimeType"], "image/png");

    // Exports into the allowed folder: PNG (a background job), SVG and PDF.
    let png = dir.join("out.png");
    let svg = dir.join("out.svg");
    let pdf = dir.join("out.pdf");
    for p in [&png, &svg, &pdf] {
        a.ok("file_export", json!({"path": p.to_string_lossy()}));
        assert!(p.exists(), "{} was not written", p.display());
    }
    let img = nvp_io::read_image(&png).unwrap();
    assert_eq!((img.width, img.height), (200, 120));
    assert!(
        img.data.chunks(4).any(|p| p[2] > 200 && p[0] < 100),
        "the blue star is in the PNG"
    );
    let svg_text = std::fs::read_to_string(&svg).unwrap();
    assert!(svg_text.contains("<svg") && svg_text.contains("<path"));
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
    // Outside the allowed folder: refused with the operator's flag named.
    let (good, v, _) = a.tool("file_export", json!({"path": "/tmp/../etc/nope.png"}));
    assert!(!good, "{v}");
    let (good, v, _) = a.tool(
        "file_export",
        json!({"path": std::env::temp_dir().join("nvp-not-allowed.png").to_string_lossy()}),
    );
    assert!(!good && v.as_str().unwrap().contains("--allow-dir"), "{v}");

    // Transactions: commit is one undo step, abort undoes.
    let before = a.ok("history_list", json!({}))["total"].as_u64().unwrap();
    a.ok("tx_begin", json!({"label": "two"}));
    a.ok("layer_add_pixel", json!({"name": "t1"}));
    a.ok("layer_add_pixel", json!({"name": "t2"}));
    a.ok("tx_commit", json!({}));
    assert_eq!(
        a.ok("history_list", json!({}))["total"].as_u64().unwrap(),
        before + 1
    );
    a.ok("tx_begin", json!({"label": "dropped"}));
    a.ok("layer_add_pixel", json!({"name": "gone"}));
    a.ok("tx_abort", json!({}));
    let found = a.ok("layer_find", json!({"name": "gone"}));
    assert_eq!(found["layers"].as_array().map_or(0, Vec::len), 0, "{found}");

    // Error cases teach.
    let (good, v, _) = a.tool("layer_add_pixle", json!({}));
    assert!(!good && v.as_str().unwrap().contains("did you mean"), "{v}");
    let (good, v, _) = a.tool(
        "layer_set_opacity",
        json!({"layer": paint, "opacity": "lots"}),
    );
    assert!(!good && v.as_str().unwrap().contains("opacity"), "{v}");
    let (good, v, _) = a.tool("render_screenshot", json!({}));
    assert!(
        !good && v.as_str().unwrap().contains("render_document"),
        "{v}"
    );
    let (good, v, _) = a.tool("settings_set", json!({"grid": true}));
    assert!(!good && v.as_str().unwrap().contains("--groups"), "{v}");
    let (good, v, _) = a.tool("ai_generate_image", json!({"prompt": "x"}));
    assert!(!good && v.as_str().unwrap().contains("--allow-ai"), "{v}");
    // Garbage on the line gets a JSON-RPC error, the program goes on.
    a.to.as_mut()
        .unwrap()
        .write_all(b"this is not json\n")
        .unwrap();
    let mut line = String::new();
    a.from.read_line(&mut line).unwrap();
    assert!(line.contains("-32700"), "{line}");
    assert!(a.ok("api_status", json!({}))["headless"] == true);

    // A transaction left open is undone when the agent goes away; the program ends cleanly.
    a.ok("tx_begin", json!({"label": "left open"}));
    let (code, err) = a.finish();
    assert_eq!(code, 0, "exit code; stderr: {err}");
    assert!(!err.contains("panicked"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_and_render_single_shot() {
    let dir = folder("run");
    let font_dir = fonts();
    let nvp = dir.join("doc.nvp");
    let script = dir.join("script.json");
    std::fs::write(
        &script,
        json!([
            {"name": "doc_new", "args": {"width": 100, "height": 60}},
            {"name": "shape_add", "args": {"kind": "rectangle", "rect": [10, 10, 40, 20], "fill": "#00ff00"}},
            {"name": "artboard_add", "args": {"width": 50, "height": 30}},
            {"name": "file_save", "args": {"path": nvp.to_string_lossy()}},
        ])
        .to_string(),
    )
    .unwrap();
    let out = headless(&[
        "--run",
        script.to_str().unwrap(),
        "--allow-dir",
        dir.to_str().unwrap(),
        "--no-system-fonts",
        "--font-dir",
        font_dir.to_str().unwrap(),
    ])
    .output()
    .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert!(lines.iter().all(|l| l["ok"] == true), "{stdout}");
    assert!(nvp.exists());

    // A failing script: exit code 1, stops at the failure.
    std::fs::write(
        &script,
        json!([{"name": "doc_new", "args": {"width": 10, "height": 10}}, {"name": "no_such_command"}, {"name": "doc_get"}]).to_string(),
    )
    .unwrap();
    let out = headless(&["--run", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 2);

    // --render: the saved document to a PNG, the second artboard (the first add also made the
    // canvas artboard 1) at twice the size.
    let png = dir.join("page.png");
    let out = headless(&[
        "--render",
        nvp.to_str().unwrap(),
        png.to_str().unwrap(),
        "--artboard",
        "2",
        "--scale",
        "2",
        "--no-system-fonts",
    ])
    .output()
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let img = nvp_io::read_image(&png).unwrap();
    assert_eq!((img.width, img.height), (100, 60));
    // Usage errors: exit code 2.
    let out = headless(&["--mcp", "--groups", "everything"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = headless(&["--help"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--allow-dir"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_socket_server_and_the_existing_bridge_work_together() {
    let dir = folder("socket");
    let sockets = dir.join("sockets");
    let mut server = headless(&[
        "--mcp-socket",
        sockets.to_str().unwrap(),
        "--allow-dir",
        dir.to_str().unwrap(),
        "--no-system-fonts",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    // The server says where it listens.
    let mut err = BufReader::new(server.stderr.take().unwrap());
    let mut line = String::new();
    err.read_line(&mut line).unwrap();
    let socket = PathBuf::from(
        line.trim()
            .strip_prefix("norsevecpixel: listening on ")
            .unwrap_or_else(|| panic!("{line}")),
    );
    assert!(socket.exists());
    assert!(socket.with_extension("token").exists());
    // `--mcp-stdio`, the bridge an agent uses for a program with a window, reaches it too.
    let mut bridge = headless(&["--mcp-stdio"])
        .env("NORSEVECPIXEL_AGENT_SOCKET", &socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut to = bridge.stdin.take().unwrap();
        for msg in [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                   "params": {"name": "doc_new", "arguments": {"width": 10, "height": 10}}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                   "params": {"name": "doc_describe", "arguments": {}}}),
        ] {
            writeln!(to, "{msg}").unwrap();
        }
    }
    let out = bridge.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(
        lines[0]["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("HEADLESS")
    );
    assert_eq!(lines[1]["result"]["isError"], false, "{text}");
    assert_eq!(lines[2]["result"]["isError"], false, "{text}");
    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
