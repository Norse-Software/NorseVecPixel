//! Process-isolated readers (nvp_ui::isolate) with the REAL binary as the child: a reader that
//! loops, aborts or allocates without end ends the child only, and the parent gets a clear error;
//! real files read in the child give exactly what the same reader gives in-process.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use nvp_guard::child::Limits;
use nvp_ui::isolate::{describe_in_process, run_and_describe};
use serde_json::{Value, json};

fn binary() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_norsevecpixel"))
}

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-iso-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn limits(seconds: u64, mb: u64) -> Limits {
    Limits {
        time: Duration::from_secs(seconds),
        memory: mb << 20,
    }
}

fn job(name: &str, l: Limits) -> Result<String, String> {
    run_and_describe(binary(), name, Path::new("/dev/null"), None, l)
}

#[test]
fn a_reader_that_never_ends_is_stopped_at_the_time_limit() {
    let t = Instant::now();
    let e = job("selftest-loop", limits(2, 2048)).unwrap_err();
    assert!(e.contains("ran out of time (2 s)"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    // The parent goes on: the next job works.
    assert!(
        job("selftest-ok", limits(20, 2048))
            .unwrap()
            .starts_with("plain 1x1")
    );
}

#[test]
fn a_reader_that_aborts_is_a_crash_message() {
    let e = job("selftest-abort", limits(20, 2048)).unwrap_err();
    assert!(e.contains("crashed") && e.contains("abort"), "{e}");
}

#[test]
fn a_reader_that_eats_memory_is_stopped_at_the_memory_limit() {
    // The self test grows to 2 GB and then ends normally, so without the check this fails.
    let e = job("selftest-alloc", limits(60, 256)).unwrap_err();
    assert!(e.contains("ran out of memory (limit 256 MB)"), "{e}");
}

#[test]
fn panics_and_reader_errors_stay_ordinary_messages() {
    let e = job("selftest-panic", limits(20, 2048)).unwrap_err();
    assert!(e.contains("the self test fell over"), "{e}");
    let e = job("selftest-error", limits(20, 2048)).unwrap_err();
    assert_eq!(e, "the self test said no");
}

#[test]
fn real_files_read_in_the_child_are_identical_to_an_in_process_read() {
    let dir = folder("same");
    // A PNG with 8 bits, an SVG, a PSD and an OpenRaster file made by the program itself.
    let png = dir.join("p.png");
    let px: Vec<[f32; 4]> = (0..48)
        .map(|i| [i as f32 / 48.0, 0.25, 1.0 - i as f32 / 48.0, 1.0])
        .collect();
    nvp_io::write_image_linear(&png, 8, 6, &px).unwrap();
    let svg = dir.join("d.svg");
    std::fs::write(
        &svg,
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect x="3" y="4" width="20" height="10" fill="#c03"/><circle cx="30" cy="20" r="7" fill="#0a8"/></svg>"##,
    )
    .unwrap();
    let mut doc = nvp_core::Document::new(30, 20, 72.0);
    let a = doc
        .add_layer(None, "Paper", nvp_core::LayerKind::Pixel)
        .unwrap();
    doc.pixels_mut(a)
        .unwrap()
        .fill_rect(0, 0, 30, 20, [240, 230, 200, 255]);
    let b = doc
        .add_layer(None, "Ink", nvp_core::LayerKind::Pixel)
        .unwrap();
    doc.pixels_mut(b)
        .unwrap()
        .fill_rect(4, 3, 9, 7, [20, 40, 200, 180]);
    let psd = dir.join("l.psd");
    nvp_io::psd::export(&psd, &doc).unwrap();
    let ora = dir.join("l.ora");
    nvp_io::openraster::export(&ora, &doc).unwrap();

    let l = limits(60, 4096);
    for (name, file) in [
        ("picture:100000:f", &png),
        ("svg-picture:", &svg),
        ("svg-picture:20x20", &svg),
        ("svg-shapes", &svg),
        ("psd", &psd),
        ("ora", &ora),
        ("ora-flat", &ora),
    ] {
        let child = run_and_describe(binary(), name, file, None, l).unwrap();
        let here = describe_in_process(name, file).unwrap();
        assert_eq!(child, here, "{name}");
    }
    // A damaged file: the reader's own error, word for word.
    let bad = dir.join("bad.psd");
    std::fs::write(&bad, b"8BPS but nothing else").unwrap();
    assert_eq!(
        run_and_describe(binary(), "psd", &bad, None, l).unwrap_err(),
        describe_in_process("psd", &bad).unwrap_err()
    );

    // A writer in the child: the PSD it writes reads back exactly like the one written here
    // (not compared byte for byte: the embedded colour profile carries the time it was made).
    let nvp = dir.join("doc.nvp");
    nvp_io::nvp::save(&nvp, &doc).unwrap();
    let out = dir.join("child.psd");
    let notes = run_and_describe(binary(), "write-psd", &nvp, Some(&out), l).unwrap();
    assert!(notes.starts_with("notes"), "{notes}");
    assert_eq!(
        describe_in_process("psd", &out).unwrap(),
        describe_in_process("psd", &psd).unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The whole chain in a headless run: a picture that needs more memory than the child may use
/// is refused with a message, and the run goes on with the next command (the program survived).
#[test]
fn a_headless_open_that_runs_out_of_memory_leaves_the_program_running() {
    let dir = folder("headless");
    let big = dir.join("big.png");
    // 6000 x 6000 decodes to 144 MB of RGBA8 (plus the decoder's own buffers): over 64 MB.
    let px = vec![[0.2f32, 0.4, 0.6, 1.0]; 6000 * 6000];
    nvp_io::write_image_linear(&big, 6000, 6000, &px).unwrap();
    let small = dir.join("small.png");
    nvp_io::write_image_linear(&small, 4, 3, &[[0.5, 0.5, 0.5, 1.0]; 12]).unwrap();
    let script = dir.join("script.json");
    std::fs::write(
        &script,
        json!([
            {"name": "file_open", "args": {"path": big.to_string_lossy()}},
            {"name": "file_open", "args": {"path": small.to_string_lossy()}},
            {"name": "doc_get"},
        ])
        .to_string(),
    )
    .unwrap();
    let out = Command::new(binary())
        .args([
            "--run",
            script.to_str().unwrap(),
            "--keep-going",
            "--allow-dir",
            dir.to_str().unwrap(),
            "--no-system-fonts",
        ])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("NORSEVECPIXEL_ISOLATE_MB", "64")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines.len(),
        3,
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(lines[0]["ok"], false, "{stdout}");
    assert!(
        lines[0].to_string().contains("ran out of memory"),
        "{stdout}"
    );
    assert_eq!(lines[1]["ok"], true, "{stdout}");
    assert_eq!(lines[2]["result"]["canvas"], json!([4, 3]), "{stdout}");
    assert_eq!(out.status.code(), Some(1), "one command failed");
    let _ = std::fs::remove_dir_all(&dir);
}
