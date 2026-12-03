//! Every file writer replaces its target atomically: success leaves only the new file, and a
//! failure (here: the target is a folder that is not empty, so the final rename fails) leaves no
//! temporary file behind and the target untouched.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use nvp_core::{Document, Macro, MacroStep, Palette};
use nvp_io::brushes::{BrushPreset, BrushSettings};

fn folder(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-io-atomic-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn listing(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

type Writer = fn(&Path) -> Result<(), String>;

fn writers() -> Vec<(&'static str, &'static str, Writer)> {
    fn doc() -> Document {
        Document::new(16, 16, 72.0)
    }
    vec![
        ("nvp", "doc.nvp", |p| {
            nvp_io::nvp::save(p, &doc()).map_err(|e| e.to_string())
        }),
        ("psd", "doc.psd", |p| {
            nvp_io::psd::export(p, &doc())
                .map(|_| ())
                .map_err(|e| e.to_string())
        }),
        ("ora", "doc.ora", |p| {
            nvp_io::openraster::export(p, &doc())
                .map(|_| ())
                .map_err(|e| e.to_string())
        }),
        ("svg", "doc.svg", |p| {
            nvp_io::svg_shapes::write_svg(p, &doc())
                .map(|_| ())
                .map_err(|e| e.to_string())
        }),
        ("macro", "m.nvpmacro", |p| {
            let m = Macro {
                name: "Flip".into(),
                steps: vec![MacroStep::Flatten],
            };
            nvp_io::macrofile::save(p, &m).map_err(|e| e.to_string())
        }),
        ("brushes", "b.nvpbrush", |p| {
            let b = BrushPreset::new("Plain", "Basic", BrushSettings::default());
            nvp_io::brushes::write_brushes(p, &[b]).map_err(|e| e.to_string())
        }),
        ("palette", "p.txt", |p| {
            let pal = Palette::new("P", [[0, 0, 0, 255], [255, 255, 255, 255]]);
            nvp_io::write_palette(p, &pal).map_err(|e| e.to_string())
        }),
    ]
}

#[test]
fn every_writer_leaves_only_the_new_file() {
    for (tag, name, write) in writers() {
        let d = folder(&format!("ok-{tag}"));
        let p = d.join(name);
        std::fs::write(&p, b"old").unwrap();
        write(&p).unwrap_or_else(|e| panic!("{tag}: {e}"));
        assert_ne!(std::fs::read(&p).unwrap(), b"old", "{tag}: not replaced");
        assert_eq!(listing(&d), vec![name.to_string()], "{tag}: leftovers");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn a_failed_write_leaves_no_temporary_file() {
    for (tag, name, write) in writers() {
        let d = folder(&format!("fail-{tag}"));
        let p = d.join(name);
        std::fs::create_dir_all(p.join("inside")).unwrap();
        assert!(write(&p).is_err(), "{tag}: writing over a folder worked");
        assert_eq!(
            listing(&d),
            vec![name.to_string()],
            "{tag}: a temporary file was left behind"
        );
        assert!(p.join("inside").is_dir(), "{tag}: the target was changed");
        let _ = std::fs::remove_dir_all(&d);
    }
}
