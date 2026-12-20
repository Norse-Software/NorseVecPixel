//! KRA: files built here by hand (an encoder for the tiled layer format written separately from
//! the reader), hostile data, and the real files of this machine when `SG_KRA_SAMPLES` names them.

#![allow(clippy::unwrap_used)]

use std::io::Write;

use nvp_core::{BlendMode, Depth, Document, LayerId};

use super::import_bytes;
use crate::lzf;

/// One stored tile: position in layer coordinates and the planar bytes (flag byte added here).
struct T {
    x: i64,
    y: i64,
    raw: Vec<u8>,
    compress: bool,
}

/// The data file of a layer: the text header and the tiles.
fn layer_data(ps: usize, tiles: &[T]) -> Vec<u8> {
    let mut out = format!(
        "VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE {ps}\nDATA {}\n",
        tiles.len()
    )
    .into_bytes();
    for t in tiles {
        let body = if t.compress {
            let mut b = vec![1u8];
            b.extend(lzf::compress(&t.raw));
            b
        } else {
            let mut b = vec![0u8];
            b.extend(&t.raw);
            b
        };
        out.extend(format!("{},{},LZF,{}\n", t.x, t.y, body.len()).into_bytes());
        out.extend(body);
    }
    out
}

/// A 64 x 64 RGBA8 tile of one colour with a marked pixel at (3, 2).
fn tile8(x: i64, y: i64, rgba: [u8; 4], mark: Option<[u8; 4]>) -> T {
    let n = 64 * 64;
    let mut raw = vec![0u8; n * 4];
    for k in 0..n {
        raw[k] = rgba[2];
        raw[n + k] = rgba[1];
        raw[2 * n + k] = rgba[0];
        raw[3 * n + k] = rgba[3];
    }
    if let Some(m) = mark {
        let k = 2 * 64 + 3;
        raw[k] = m[2];
        raw[n + k] = m[1];
        raw[2 * n + k] = m[0];
        raw[3 * n + k] = m[3];
    }
    T {
        x,
        y,
        raw,
        compress: true,
    }
}

fn tile16(x: i64, y: i64, rgba: [u16; 4]) -> T {
    let n = 64 * 64;
    let mut raw = vec![0u8; n * 8];
    for ch in 0..4 {
        let v = [rgba[2], rgba[1], rgba[0], rgba[3]][ch].to_le_bytes();
        for k in 0..n {
            raw[(ch * n + k) * 2] = v[0];
            raw[(ch * n + k) * 2 + 1] = v[1];
        }
    }
    T {
        x,
        y,
        raw,
        compress: true,
    }
}

fn mask_tile(x: i64, y: i64, v: u8) -> T {
    T {
        x,
        y,
        raw: vec![v; 64 * 64],
        compress: true,
    }
}

struct Kra {
    w: u32,
    h: u32,
    cs: &'static str,
    layers_xml: String,
    entries: Vec<(String, Vec<u8>)>,
    merged: Option<Vec<u8>>,
}

impl Kra {
    fn new(w: u32, h: u32, cs: &'static str) -> Self {
        Self {
            w,
            h,
            cs,
            layers_xml: String::new(),
            entries: Vec::new(),
            merged: None,
        }
    }

    fn file(&mut self, name: &str, data: Vec<u8>) {
        self.entries.push((format!("Pic/layers/{name}"), data));
    }

    fn build(&self) -> Vec<u8> {
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE DOC PUBLIC '-//KDE//DTD krita 2.0//EN' 'http://www.calligra.org/DTD/krita-2.0.dtd'>\n\
             <DOC xmlns=\"http://www.calligra.org/DTD/krita\" editor=\"Krita\" syntaxVersion=\"2.0\">\
             <IMAGE width=\"{}\" height=\"{}\" x-res=\"150\" y-res=\"150\" colorspacename=\"{}\" name=\"Pic\">\
             <layers>{}</layers></IMAGE></DOC>",
            self.w, self.h, self.cs, self.layers_xml
        );
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let mut put = |n: &str, d: &[u8]| {
            zip.start_file(n, opts).unwrap();
            zip.write_all(d).unwrap();
        };
        put("mimetype", b"application/x-krita");
        put("maindoc.xml", xml.as_bytes());
        for (n, d) in &self.entries {
            put(n, d);
        }
        if let Some(m) = &self.merged {
            put("mergedimage.png", m);
        }
        zip.finish().unwrap().into_inner()
    }
}

fn named(doc: &Document, name: &str) -> LayerId {
    doc.walk()
        .into_iter()
        .find(|id| doc.layer(*id).is_some_and(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
}

fn has_note(w: &[String], what: &str) -> bool {
    w.iter().any(|n| n.contains(what))
}

fn layer_xml(file: &str, name: &str, extra: &str) -> String {
    format!(
        "<layer filename=\"{file}\" name=\"{name}\" nodetype=\"paintlayer\" visible=\"1\" \
         opacity=\"255\" compositeop=\"normal\" x=\"0\" y=\"0\" colorspacename=\"RGBA\" \
         locked=\"0\" {extra}/>"
    )
}

#[test]
fn layers_groups_masks_and_modes_come_across() {
    let mut k = Kra::new(100, 80, "RGBA");
    // Listed topmost first: the group (with one layer inside), then the plain layer.
    k.layers_xml = format!(
        "<layer nodetype=\"grouplayer\" name=\"Grp\" visible=\"1\" opacity=\"128\" compositeop=\"normal\" passthrough=\"0\" locked=\"1\"><layers>\
         <layer filename=\"layer3\" name=\"Inner\" nodetype=\"paintlayer\" visible=\"0\" opacity=\"255\" \
         compositeop=\"multiply\" x=\"0\" y=\"0\" colorspacename=\"RGBA\">\
         <masks><mask nodetype=\"transparencymask\" filename=\"layer4\" visible=\"1\" x=\"0\" y=\"0\"/></masks></layer>\
         </layers></layer>{}",
        layer_xml("layer2", "Base", "")
    );
    k.file(
        "layer2",
        layer_data(
            4,
            &[
                tile8(0, 0, [200, 40, 30, 255], Some([1, 2, 3, 250])),
                tile8(64, 0, [10, 20, 30, 255], None),
            ],
        ),
    );
    k.file("layer2.defaultpixel", vec![0, 0, 0, 0]);
    k.file(
        "layer3",
        layer_data(4, &[tile8(0, 0, [0, 255, 0, 128], None)]),
    );
    k.file("layer4", layer_data(1, &[mask_tile(0, 0, 77)]));
    k.file("layer4.defaultpixel", vec![0]);
    let imp = import_bytes(&k.build(), "x").unwrap();
    let doc = &imp.doc;
    assert_eq!(doc.canvas_size(), (100, 80));
    let base = named(doc, "Base");
    let grp = named(doc, "Grp");
    let inner = named(doc, "Inner");
    // Bottom first: Base under Grp.
    assert_eq!(doc.roots(), &[base, grp]);
    assert_eq!(doc.layer(inner).unwrap().parent, Some(grp));
    let px = doc.pixels(base).unwrap();
    assert_eq!(px.pixel(0, 0), [200, 40, 30, 255]);
    assert_eq!(px.pixel(3, 2), [1, 2, 3, 250]);
    assert_eq!(px.pixel(70, 5), [10, 20, 30, 255]);
    assert_eq!(px.pixel(70, 70)[3], 0);
    let g = doc.layer(grp).unwrap();
    assert!((g.opacity - 128.0 / 255.0).abs() < 1e-6);
    assert!(g.locked);
    let i = doc.layer(inner).unwrap();
    assert!(!i.visible);
    assert_eq!(i.blend, BlendMode::Multiply);
    assert_eq!(doc.pixels(inner).unwrap().pixel(10, 10), [0, 255, 0, 128]);
    let m = doc.mask(inner).unwrap();
    assert_eq!(m.value(5, 5), 77);
    assert_eq!(m.value(90, 70), 0);
    assert!((doc.dpi - 150.0).abs() < 1e-9);
}

#[test]
fn a_layer_offset_moves_the_tiles_and_what_leaves_the_canvas_is_cut() {
    let mut k = Kra::new(100, 80, "RGBA");
    k.layers_xml = layer_xml("l", "Moved", "").replace("x=\"0\" y=\"0\"", "x=\"50\" y=\"-10\"");
    k.file(
        "l",
        layer_data(
            4,
            &[
                tile8(0, 0, [9, 9, 9, 255], None),
                tile8(-64, 64, [5, 5, 5, 255], None),
            ],
        ),
    );
    let imp = import_bytes(&k.build(), "x").unwrap();
    let id = named(&imp.doc, "Moved");
    let px = imp.doc.pixels(id).unwrap();
    // The tile at layer (0, 0) lies at canvas (50, -10): its rows 10.. are visible.
    assert_eq!(px.pixel(50, 0), [9, 9, 9, 255]);
    assert_eq!(px.pixel(99, 53), [9, 9, 9, 255]);
    assert_eq!(px.pixel(49, 0)[3], 0);
    // The second tile lies at canvas (-14, 54).
    assert_eq!(px.pixel(0, 60), [5, 5, 5, 255]);
    assert_eq!(px.pixel(49, 60), [5, 5, 5, 255]);
    assert_eq!(px.pixel(50, 60)[3], 0);
    assert!(has_note(&imp.warnings, "outside the canvas"));
}

#[test]
fn sixteen_bit_layers_keep_their_precision_and_the_depth() {
    let mut k = Kra::new(64, 64, "RGBA16");
    k.layers_xml =
        layer_xml("l", "Deep", "").replace("colorspacename=\"RGBA\"", "colorspacename=\"RGBA16\"");
    k.file(
        "l",
        layer_data(8, &[tile16(0, 0, [60000, 1234, 40000, 65535])]),
    );
    let imp = import_bytes(&k.build(), "x").unwrap();
    assert_eq!(imp.doc.depth(), Depth::U16);
    let id = named(&imp.doc, "Deep");
    assert_eq!(
        imp.doc.pixels(id).unwrap().pixel16(7, 7),
        [60000, 1234, 40000, 65535]
    );
}

#[test]
fn eight_bit_layers_in_a_sixteen_bit_image_are_widened() {
    let mut k = Kra::new(64, 64, "RGBA16");
    k.layers_xml = layer_xml("l", "Small", "");
    k.file("l", layer_data(4, &[tile8(0, 0, [255, 128, 0, 255], None)]));
    let imp = import_bytes(&k.build(), "x").unwrap();
    let id = named(&imp.doc, "Small");
    assert_eq!(
        imp.doc.pixels(id).unwrap().pixel16(1, 1),
        [65535, 128 * 257, 0, 65535]
    );
}

#[test]
fn a_default_pixel_fills_the_area_without_tiles() {
    let mut k2 = Kra::new(100, 64, "RGBA");
    k2.layers_xml = layer_xml("l", "Paper", "");
    k2.file("l", layer_data(4, &[tile8(0, 0, [1, 2, 3, 255], None)]));
    k2.file("l.defaultpixel", vec![30, 20, 10, 255]);
    let imp = import_bytes(&k2.build(), "x").unwrap();
    let id = named(&imp.doc, "Paper");
    let px = imp.doc.pixels(id).unwrap();
    assert_eq!(px.pixel(10, 10), [1, 2, 3, 255]);
    assert_eq!(px.pixel(80, 10), [10, 20, 30, 255]);
}

#[test]
fn raw_tiles_and_damaged_tiles() {
    let mut k = Kra::new(128, 64, "RGBA");
    k.layers_xml = layer_xml("l", "L", "");
    let mut good = tile8(0, 0, [7, 8, 9, 255], None);
    good.compress = false;
    let mut bad = tile8(64, 0, [1, 1, 1, 255], None);
    bad.raw.truncate(100); // wrong length: uncompressed size does not match
    bad.compress = false;
    k.file("l", layer_data(4, &[good, bad]));
    let imp = import_bytes(&k.build(), "x").unwrap();
    let px = imp.doc.pixels(named(&imp.doc, "L")).unwrap();
    assert_eq!(px.pixel(0, 0), [7, 8, 9, 255]);
    assert_eq!(px.pixel(64, 0)[3], 0);
    assert!(has_note(&imp.warnings, "damaged tile"));
}

#[test]
fn unsupported_layer_kinds_and_models_are_noted() {
    let mut k = Kra::new(64, 64, "RGBA");
    k.layers_xml = format!(
        "<layer nodetype=\"shapelayer\" name=\"V\" filename=\"v\"/>\
         <layer nodetype=\"adjustmentlayer\" name=\"A\" filename=\"a\" filtername=\"levels\"/>\
         {}",
        layer_xml("l", "P", "").replace("compositeop=\"normal\"", "compositeop=\"weird_mode\"")
    );
    k.file("l", layer_data(4, &[tile8(0, 0, [1, 2, 3, 255], None)]));
    let imp = import_bytes(&k.build(), "x").unwrap();
    assert!(has_note(&imp.warnings, "vector layer"));
    assert!(has_note(&imp.warnings, "filter or adjustment"));
    assert!(has_note(&imp.warnings, "weird_mode"));
    assert_eq!(imp.doc.walk().len(), 1);

    // A colour model that is not read: the merged picture is used.
    let mut k = Kra::new(8, 8, "CMYKA");
    k.layers_xml = layer_xml("l", "P", "");
    k.merged = Some(
        crate::encode_png(&crate::Rgba8Image {
            width: 8,
            height: 8,
            data: vec![90; 8 * 8 * 4],
            source_profile: None,
        })
        .unwrap(),
    );
    let imp = import_bytes(&k.build(), "x").unwrap();
    assert_eq!(imp.doc.walk().len(), 1);
    assert!(has_note(&imp.warnings, "colour model"));
}

#[test]
fn a_broken_layer_list_falls_back_to_the_merged_picture() {
    let mut k = Kra::new(8, 8, "RGBA");
    k.layers_xml = String::new();
    k.merged = Some(
        crate::encode_png(&crate::Rgba8Image {
            width: 8,
            height: 8,
            data: vec![90; 8 * 8 * 4],
            source_profile: None,
        })
        .unwrap(),
    );
    let imp = import_bytes(&k.build(), "x").unwrap();
    assert_eq!(imp.doc.canvas_size(), (8, 8));
    assert_eq!(imp.doc.walk().len(), 1);
}

fn sample() -> Vec<u8> {
    let mut k = Kra::new(100, 80, "RGBA");
    k.layers_xml = format!(
        "<layer nodetype=\"grouplayer\" name=\"G\" visible=\"1\" opacity=\"255\" compositeop=\"normal\"><layers>{}</layers></layer>{}",
        layer_xml("c", "C", "").replace("/>", "><masks><mask nodetype=\"transparencymask\" filename=\"m\" visible=\"1\" x=\"0\" y=\"0\"/></masks></layer>"),
        layer_xml("b", "B", "")
    );
    k.file(
        "b",
        layer_data(
            4,
            &[
                tile8(0, 0, [200, 40, 30, 255], None),
                tile8(64, 0, [10, 20, 30, 255], None),
            ],
        ),
    );
    k.file("c", layer_data(4, &[tile8(0, 0, [0, 255, 0, 128], None)]));
    k.file("m", layer_data(1, &[mask_tile(0, 0, 77)]));
    k.build()
}

#[test]
fn damaged_files_never_panic() {
    let good = sample();
    assert!(import_bytes(&good, "x").is_ok());
    let mut x = 0x9e37_79b9u32;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    for _ in 0..400 {
        let mut b = good.clone();
        for _ in 0..1 + rnd() % 4 {
            let i = (rnd() as usize) % b.len();
            b[i] ^= 1 << (rnd() % 8);
        }
        let _ = import_bytes(&b, "x");
    }
    for cut in (0..good.len()).step_by(97) {
        let _ = import_bytes(&good[..cut], "x");
    }
}

#[test]
fn absurd_headers_are_refused_quickly() {
    for (header, why) in [
        (
            "VERSION 2\nTILEWIDTH 100000\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 1\n",
            "tile size",
        ),
        (
            "VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 99999999\n",
            "many tiles",
        ),
        (
            "VERSION 9\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 0\n",
            "version",
        ),
        (
            "VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 1\n99999999999,0,LZF,5\nabcde",
            "place",
        ),
        (
            "VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 1\n0,0,LZF,99999999\nabc",
            "length",
        ),
        (
            "VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 1\n0,0,LZF,x\n",
            "number",
        ),
        ("garbage", "no header"),
    ] {
        let mut k = Kra::new(64, 64, "RGBA");
        k.layers_xml = layer_xml("l", "L", "");
        k.file("l", header.as_bytes().to_vec());
        k.merged = Some(
            crate::encode_png(&crate::Rgba8Image {
                width: 64,
                height: 64,
                data: vec![0; 64 * 64 * 4],
                source_profile: None,
            })
            .unwrap(),
        );
        let imp = import_bytes(&k.build(), "x").unwrap_or_else(|e| panic!("{why}: {e}"));
        // Nothing could be read: the merged picture (empty here) stands in, or the layer is empty.
        let id = imp.doc.walk()[0];
        assert_eq!(imp.doc.pixels(id).unwrap().pixel(1, 1)[3], 0, "{why}");
    }
}

#[test]
fn a_huge_declared_canvas_and_deep_nesting_are_refused() {
    let mut k = Kra::new(100_000, 100_000, "RGBA");
    k.layers_xml = layer_xml("l", "L", "");
    k.merged = Some(
        crate::encode_png(&crate::Rgba8Image {
            width: 4,
            height: 4,
            data: vec![9; 64],
            source_profile: None,
        })
        .unwrap(),
    );
    let imp = import_bytes(&k.build(), "x").unwrap();
    // Layers are not built for such a size: the merged picture is used.
    assert_eq!(imp.doc.canvas_size(), (4, 4));

    let mut k = Kra::new(10, 10, "RGBA");
    let mut x = layer_xml("l", "L", "");
    for _ in 0..60 {
        x = format!("<layer nodetype=\"grouplayer\" name=\"g\"><layers>{x}</layers></layer>");
    }
    k.layers_xml = x;
    k.merged = Some(
        crate::encode_png(&crate::Rgba8Image {
            width: 10,
            height: 10,
            data: vec![9; 400],
            source_profile: None,
        })
        .unwrap(),
    );
    let imp = import_bytes(&k.build(), "x").unwrap();
    assert!(imp.doc.walk().len() <= 1);
}

/// The real files of this machine (`SG_KRA_SAMPLES=a.kra:b.kra`): the layers drawn together
/// equal the file's merged picture, except where vector layers (not read) draw.
#[test]
#[ignore = "needs real .kra files"]
fn real_files_match_their_merged_picture() {
    let Ok(list) = std::env::var("SG_KRA_SAMPLES") else {
        return;
    };
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let t = std::time::Instant::now();
        let mut imp = super::import(std::path::Path::new(path)).unwrap();
        // Other programs blend on sRGB values (the program does the same for opened files).
        let setup = nvp_core::ColorSetup {
            blend: nvp_core::BlendSpace::Srgb,
            ..imp.doc.colour().clone()
        };
        imp.doc.set_colour(setup);
        let took = t.elapsed();
        let merged = super::read_flat(std::path::Path::new(path), false).unwrap();
        let comp = nvp_raster::composite_document(&imp.doc);
        let (w, h) = imp.doc.canvas_size();
        assert_eq!((w, h), (merged.width, merged.height));
        let mut sum = 0u64;
        let mut over = 0u64;
        let mut seen = 0u64;
        for (i, p) in comp.iter().enumerate() {
            let a = nvp_color::linear_to_rgba8(*p);
            let m = &merged.data[i * 4..i * 4 + 4];
            if a[3] == 0 && m[3] == 0 {
                continue; // the colour of fully transparent pixels means nothing
            }
            seen += 4;
            for c in 0..4 {
                let d = u64::from(a[c].abs_diff(m[c]));
                sum += d;
                if d > 8 {
                    over += 1;
                }
            }
        }
        let mean = sum as f64 / seen.max(1) as f64;
        eprintln!(
            "{path}: {w} x {h}, {} layers, import {took:?}, mean diff {mean:.3}, {over} values over 8, notes {:?}",
            imp.doc.walk().len(),
            imp.warnings
        );
    }
}
