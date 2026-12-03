//! Damaged and hostile files: every reader must answer with an error (or a document), never panic
//! or run away. Valid files are damaged in a fixed, repeatable way: bytes flipped at many places
//! and every length cut short.

#![allow(clippy::unwrap_used)]

use nvp_core::{Document, LayerKind};
use std::path::PathBuf;

/// A small repeatable random number generator.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn damaged(original: &[u8], seed: u64) -> Vec<Vec<u8>> {
    let mut rng = Rng(seed);
    let mut out = Vec::new();
    for _ in 0..150 {
        let mut b = original.to_vec();
        for _ in 0..1 + rng.next() % 6 {
            let i = (rng.next() as usize) % b.len();
            b[i] ^= 1 << (rng.next() % 8);
        }
        out.push(b);
    }
    // Cut short at many lengths, and with garbage appended.
    for k in 0..60 {
        let n = original.len() * k / 60;
        out.push(original[..n].to_vec());
    }
    let mut more = original.to_vec();
    more.extend((0..64).map(|_| rng.next() as u8));
    out.push(more);
    out
}

fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("nvp-hostile-{}-{name}", std::process::id()))
}

fn sample_doc() -> Document {
    let mut doc = Document::new(300, 200, 72.0);
    let a = doc.add_layer(None, "A", LayerKind::Pixel).unwrap();
    doc.pixels_mut(a)
        .unwrap()
        .fill_rect(10, 10, 200, 100, [200, 30, 30, 255]);
    let b = doc.add_layer(None, "B", LayerKind::Pixel).unwrap();
    doc.pixels_mut(b)
        .unwrap()
        .fill_rect(100, 50, 150, 100, [30, 30, 200, 128]);
    doc
}

#[test]
fn damaged_nvp_files_never_panic() {
    let path = scratch("a.nvp");
    nvp_io::nvp::save(&path, &sample_doc()).unwrap();
    let good = std::fs::read(&path).unwrap();
    let mut opened = 0;
    for (n, bytes) in damaged(&good, 7).into_iter().enumerate() {
        std::fs::write(&path, &bytes).unwrap();
        if nvp_io::nvp::load(&path).is_ok() {
            opened += 1;
        }
        let _ = nvp_io::nvp::read_preview(&path);
        let _ = n;
    }
    let _ = std::fs::remove_file(&path);
    println!("{opened} damaged copies still opened");
}

#[test]
fn an_nvp_file_of_empty_tiles_is_refused_before_it_unpacks_to_gigabytes() {
    use std::io::{Read, Write};
    // A real document with one 100 000 x 100 000 layer (no pixels yet), then 6000 copies of an
    // empty tile added: about 7 MB on the disk (stored), almost 400 MB unpacked.
    let path = scratch("bomb.nvp");
    let mut doc = Document::new(100_000, 100_000, 72.0);
    let id = doc.add_layer(None, "L", LayerKind::Pixel).unwrap();
    nvp_io::nvp::save(&path, &doc).unwrap();
    let mut src = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for i in 0..src.len() {
        let mut e = src.by_index(i).unwrap();
        let mut b = Vec::new();
        e.read_to_end(&mut b).unwrap();
        out.start_file(e.name().to_string(), opts).unwrap();
        out.write_all(&b).unwrap();
    }
    let tile = lz4_flex::compress_prepend_size(&vec![0u8; 256 * 256 * 4]);
    for i in 0..6000u32 {
        out.start_file(format!("tiles/{}/{}_{}.lz4", id.0, i % 300, i / 300), opts)
            .unwrap();
        out.write_all(&tile).unwrap();
    }
    let bytes = out.finish().unwrap().into_inner();
    assert!(bytes.len() < 10 << 20, "{} bytes", bytes.len());
    std::fs::write(&path, &bytes).unwrap();
    let start = std::time::Instant::now();
    let e = nvp_io::nvp::load_within(&path, 64 << 20).unwrap_err();
    assert!(e.to_string().contains("memory"), "{e}");
    assert!(start.elapsed().as_secs() < 10);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_sixteen_bit_nvp_files_never_panic() {
    let mut doc = sample_doc();
    doc.set_deep(true);
    let id = doc.roots()[0];
    doc.pixels_mut(id)
        .unwrap()
        .set_pixel16(20, 20, [1234, 5678, 9012, 65535]);
    let path = scratch("deep.nvp");
    nvp_io::nvp::save(&path, &doc).unwrap();
    let good = std::fs::read(&path).unwrap();
    for bytes in damaged(&good, 29) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::nvp::load(&path);
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_float_nvp_files_never_panic() {
    let mut doc = sample_doc();
    doc.set_depth(nvp_core::Depth::F32);
    let id = doc.roots()[0];
    doc.pixels_mut(id)
        .unwrap()
        .set_pixel_f32(20, 20, [9.0, 0.5, 0.25, 1.0]);
    let path = scratch("float.nvp");
    nvp_io::nvp::save(&path, &doc).unwrap();
    let good = std::fs::read(&path).unwrap();
    for bytes in damaged(&good, 31) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::nvp::load(&path);
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_floating_point_pictures_never_panic() {
    let path = scratch("f.tif");
    let px: Vec<[f32; 4]> = (0..64 * 48)
        .map(|i| [i as f32 / 7.0, 1.0, 2.0, 1.0])
        .collect();
    nvp_io::write_tiff_f32(&path, 64, 48, &px).unwrap();
    let good = std::fs::read(&path).unwrap();
    for bytes in damaged(&good, 37) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::read_image_f32(&path);
    }
    let hdr = scratch("f.hdr");
    nvp_io::write_hdr(&hdr, 64, 48, &px).unwrap();
    let good = std::fs::read(&hdr).unwrap();
    for bytes in damaged(&good, 41) {
        std::fs::write(&hdr, &bytes).unwrap();
        let _ = nvp_io::read_image_f32(&hdr);
    }
    let exr = scratch("f.exr");
    nvp_io::write_exr(&exr, 64, 48, &px).unwrap();
    let good = std::fs::read(&exr).unwrap();
    for bytes in damaged(&good, 43) {
        std::fs::write(&exr, &bytes).unwrap();
        let _ = nvp_io::read_image_f32(&exr);
    }
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&hdr);
    let _ = std::fs::remove_file(&exr);
}

#[test]
fn damaged_psd_files_never_panic() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let path = scratch("a.psd");
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        if f.path().extension().is_none_or(|e| e != "psd") {
            continue;
        }
        let good = std::fs::read(f.path()).unwrap();
        for bytes in damaged(&good, 11) {
            std::fs::write(&path, &bytes).unwrap();
            let _ = nvp_io::psd::import(&path);
        }
    }
    let _ = std::fs::remove_file(&path);
}

/// Files written by our own exporter (groups, masks, clipping, adjustment, 8 and 16 bits) are
/// damaged the same way: the new blocks (masks, section dividers, tagged blocks, the 16-bit
/// layer block, RLE rows) must be read without a panic or an unbounded allocation.
#[test]
fn damaged_exported_psd_files_never_panic() {
    use nvp_core::{Adjustment, Depth, LayerMask};
    let path = scratch("b.psd");
    for deep in [false, true] {
        let mut doc = sample_doc();
        if deep {
            doc.set_depth(Depth::U16);
        }
        let g = doc.add_layer(None, "Group", LayerKind::Group).unwrap();
        let c = doc.add_layer(Some(g), "Inside", LayerKind::Pixel).unwrap();
        doc.pixels_mut(c)
            .unwrap()
            .fill_rect(20, 20, 50, 50, [10, 200, 10, 255]);
        doc.layer_mut(c).unwrap().clipped = true;
        let mut m = LayerMask::hide_all(300, 200);
        m.tile_for_edit((0, 0))[5] = 200;
        doc.set_mask(c, Some(m)).unwrap();
        doc.add_adjustment_layer(None, "Adj", Adjustment::Posterize { levels: 5 })
            .unwrap();
        nvp_io::psd::export(&path, &doc).unwrap();
        let good = std::fs::read(&path).unwrap();
        assert!(nvp_io::psd::import(&path).is_ok());
        for bytes in damaged(&good, 21) {
            std::fs::write(&path, &bytes).unwrap();
            let _ = nvp_io::psd::import(&path);
        }
    }
    let _ = std::fs::remove_file(&path);
}

/// OpenRaster files written by our exporter (nested stacks, offsets, hidden layers) are damaged
/// in the fixed ways; the reader must answer with an error or a document, never panic.
#[test]
fn damaged_openraster_files_never_panic() {
    let path = scratch("a.ora");
    let mut doc = sample_doc();
    let g = doc.add_layer(None, "Group", LayerKind::Group).unwrap();
    let c = doc.add_layer(Some(g), "Inside", LayerKind::Pixel).unwrap();
    doc.pixels_mut(c)
        .unwrap()
        .fill_rect(20, 20, 50, 50, [10, 200, 10, 255]);
    doc.layer_mut(c).unwrap().visible = false;
    nvp_io::openraster::export(&path, &doc).unwrap();
    let good = std::fs::read(&path).unwrap();
    assert!(nvp_io::openraster::import(&path).is_ok());
    for bytes in damaged(&good, 31) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::openraster::import(&path);
        let _ = nvp_io::openraster::read_flat(&path, true);
    }
    let _ = std::fs::remove_file(&path);
}

/// KRA files: a small archive of the documented parts, damaged the same way.
#[test]
fn damaged_krita_files_never_panic() {
    use std::io::Write;
    let path = scratch("a.kra");
    let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
        width: 40,
        height: 30,
        data: vec![200; 40 * 30 * 4],
        source_profile: None,
    })
    .unwrap();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in [
        ("mimetype", b"application/x-krita".to_vec()),
        (
            "maindoc.xml",
            b"<DOC><IMAGE width=\"40\" height=\"30\" x-res=\"72\"><layers><layer name=\"a\"/></layers></IMAGE></DOC>"
                .to_vec(),
        ),
        ("mergedimage.png", png),
    ] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(&data).unwrap();
    }
    let good = zip.finish().unwrap().into_inner();
    std::fs::write(&path, &good).unwrap();
    assert!(nvp_io::kra::import(&path).is_ok());
    for bytes in damaged(&good, 41) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::kra::import(&path);
        let _ = nvp_io::kra::read_flat(&path, false);
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_brush_packs_never_panic() {
    let path = scratch("a.nvpbrush");
    let mut chalk = nvp_io::brushes::BrushPreset::new(
        "Chalk",
        "Textures",
        nvp_io::brushes::BrushSettings::default(),
    );
    chalk.tip = Some(nvp_io::brushes::TipImage {
        side: 8,
        data: (0..64).map(|i| (i * 4) as u8).collect(),
    });
    // An engine v2 brush too: texture picture, dual tip, wet edges, mixer, stabiliser.
    let mut wet = nvp_io::brushes::BrushPreset::new(
        "Wet",
        "Wet Media",
        nvp_io::brushes::BrushSettings {
            stabiliser: "smooth".into(),
            stabiliser_strength: 0.5,
            wet_edges: 0.6,
            texture: Some(nvp_io::brushes::TextureSettings::default()),
            dual: Some(nvp_io::brushes::DualSettings::default()),
            mixer: Some(nvp_io::brushes::MixerSettings::default()),
            ..nvp_io::brushes::BrushSettings::default()
        },
    );
    wet.dual_tip = Some(nvp_io::brushes::TipImage {
        side: 4,
        data: vec![200; 16],
    });
    wet.texture = Some(nvp_io::brushes::TextureImage {
        name: "Paper".into(),
        width: 9,
        height: 5,
        data: (0..45).map(|i| (i * 5) as u8).collect(),
    });
    let brushes = vec![chalk, wet];
    nvp_io::brushes::write_brushes(&path, &brushes).unwrap();
    let good = std::fs::read(&path).unwrap();
    for bytes in damaged(&good, 13) {
        std::fs::write(&path, &bytes).unwrap();
        if let Ok(read) = nvp_io::brushes::read_brushes(&path) {
            // Whatever survives is in range.
            for b in read {
                let mut s = b.settings.clone();
                s.sanitize();
                assert_eq!(s, b.settings);
                if let Some(t) = &b.texture {
                    assert_eq!(t.data.len(), (t.width * t.height) as usize);
                }
            }
        }
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_macro_files_never_panic() {
    let m = nvp_core::Macro {
        name: "Test".into(),
        steps: vec![
            nvp_core::MacroStep::Flatten,
            nvp_core::MacroStep::Adjust {
                kind: "Invert".into(),
                params: vec![],
            },
        ],
    };
    let good = nvp_io::macrofile::to_json(&m).unwrap().into_bytes();
    for bytes in damaged(&good, 17) {
        let _ = nvp_io::macrofile::from_json(&String::from_utf8_lossy(&bytes));
    }
}

#[test]
fn damaged_svg_files_never_panic() {
    let good = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80" viewBox="0 0 100 80">
      <defs><linearGradient id="g"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs>
      <rect x="5" y="5" width="60" height="40" fill="url(#g)" stroke="#000" stroke-width="2"/>
      <path d="M10 70 C 30 40, 60 90, 90 60 Z" fill="#0a0" opacity="0.5"/></svg>"##;
    let path = scratch("a.svg");
    for bytes in damaged(good, 19) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::svg::natural_size(&path);
        let _ = nvp_io::svg::rasterize(&path, Some((200, 200)));
        let _ = nvp_io::svg_shapes::import_shapes(&path);
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_svg_with_clips_masks_patterns_and_filters_never_panics() {
    let good = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="90">
      <defs>
        <clipPath id="c"><circle cx="40" cy="40" r="30"/></clipPath>
        <mask id="m"><rect width="120" height="90" fill="#888"/></mask>
        <pattern id="p" width="8" height="8" patternUnits="userSpaceOnUse"><rect width="4" height="4" fill="#f00"/></pattern>
        <filter id="f" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="3"/></filter>
        <filter id="h"><feColorMatrix type="hueRotate" values="40"/></filter>
      </defs>
      <g clip-path="url(#c)" mask="url(#m)"><rect width="120" height="90" fill="url(#p)"/></g>
      <rect x="50" y="50" width="40" height="30" fill="#00f" filter="url(#f)"/>
      <circle cx="90" cy="30" r="20" fill="#0a0" filter="url(#h)"/></svg>"##;
    let path = scratch("complex.svg");
    for bytes in damaged(good, 23) {
        std::fs::write(&path, &bytes).unwrap();
        let _ = nvp_io::svg_shapes::import_shapes(&path);
    }
    let _ = std::fs::remove_file(&path);
}

/// Imports `svg` and returns how long it took; any answer (also an error) is fine, but it must
/// come back quickly and not panic.
fn import_timed(svg: &str) -> std::time::Duration {
    let start = std::time::Instant::now();
    let _ = nvp_io::svg_shapes::import_shapes_from_bytes(svg.as_bytes());
    start.elapsed()
}

#[test]
fn looping_and_huge_svg_clips_masks_patterns_and_filters_are_capped() {
    let head = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200">"##;
    let cases = [
        // A mask that uses itself, two clip paths that use each other, a pattern inside itself.
        format!(
            r##"{head}<defs><mask id="m" mask="url(#m)"><rect width="300" height="200" fill="#fff" mask="url(#m)"/></mask>
            <clipPath id="a" clip-path="url(#b)"><rect width="50" height="50"/></clipPath>
            <clipPath id="b" clip-path="url(#a)"><rect width="50" height="50"/></clipPath>
            <pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><rect width="10" height="10" fill="url(#p)"/></pattern></defs>
            <rect width="300" height="200" fill="#f00" mask="url(#m)"/>
            <rect width="300" height="200" fill="#0f0" clip-path="url(#a)"/>
            <rect width="300" height="200" fill="url(#p)" stroke="url(#p)"/></svg>"##
        ),
        // A pattern tile that is absurdly large, and one that is absurdly small.
        format!(
            r##"{head}<defs><pattern id="p" width="1e9" height="1e9" patternUnits="userSpaceOnUse"><rect width="9" height="9" fill="#f00"/></pattern>
            <pattern id="q" width="0.0001" height="0.0001" patternUnits="userSpaceOnUse"><rect width="1" height="1"/></pattern></defs>
            <rect width="300" height="200" fill="url(#p)"/><rect width="300" height="200" fill="url(#q)"/></svg>"##
        ),
        // Blurs that are absurdly strong, on many shapes.
        format!(
            r##"{head}<defs><filter id="f" x="-1000%" y="-1000%" width="3000%" height="3000%"><feGaussianBlur stdDeviation="100000"/></filter></defs>
            {}</svg>"##,
            (0..40)
                .map(|i| format!(
                    r##"<circle cx="{}" cy="50" r="20" filter="url(#f)"/>"##,
                    i * 7
                ))
                .collect::<String>()
        ),
        // Groups with a clip or mask nested two hundred deep.
        format!(
            r##"{head}<defs><clipPath id="c"><rect width="300" height="200"/></clipPath></defs>{}<rect width="9" height="9"/>{}</svg>"##,
            r##"<g clip-path="url(#c)" opacity="0.99">"##.repeat(200),
            "</g>".repeat(200)
        ),
        // The biggest page allowed, with a clip over all of it.
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40000" height="40000">
            <defs><clipPath id="c"><circle cx="9000" cy="9000" r="9000"/></clipPath></defs>
            <g clip-path="url(#c)"><rect width="40000" height="40000" fill="#00f"/></g></svg>"##
            .to_string(),
    ];
    for (i, svg) in cases.iter().enumerate() {
        let took = import_timed(svg);
        assert!(
            took < std::time::Duration::from_secs(60),
            "case {i} took {took:?}"
        );
    }
}

#[test]
fn damaged_pictures_never_panic() {
    let data: Vec<u8> = (0..64 * 48)
        .flat_map(|i| [i as u8, (i / 7) as u8, 90, 255])
        .collect();
    let img = nvp_io::Rgba8Image {
        width: 64,
        height: 48,
        data,
        source_profile: None,
    };
    let png = nvp_io::encode_png(&img).unwrap();
    assert!(nvp_io::decode_image_bytes(&png, 1_000_000).is_ok());
    for bytes in damaged(&png, 23) {
        let _ = nvp_io::decode_image_bytes(&bytes, 1_000_000);
    }
}

/// A document with a float picture smart object and a document smart object that holds another
/// smart object.
fn smart_doc() -> Document {
    use nvp_core::{SmartObject, TiledImage, Transform};
    let mut doc = sample_doc();
    let mut pic = TiledImage::new_float(300, 260);
    pic.set_pixel_f32(5, 5, [4.0, 0.5, 0.25, 1.0]);
    pic.set_pixel_f32(290, 250, [0.1, 0.2, 0.3, 0.5]);
    let p = doc
        .add_smart_layer(
            None,
            "picture",
            SmartObject::from_picture("p", pic).unwrap(),
        )
        .unwrap();
    doc.layer_mut(p).unwrap().transform = Transform::translate(3.0, 4.0);
    let mut inner = sample_doc();
    let mut small = TiledImage::new(20, 20);
    small.fill_rect(0, 0, 20, 20, [1, 2, 3, 255]);
    inner
        .add_smart_layer(
            None,
            "nested",
            SmartObject::from_picture("s", small).unwrap(),
        )
        .unwrap();
    let render = TiledImage::new(300, 200);
    doc.add_smart_layer(
        None,
        "document",
        SmartObject::from_document("d", inner, render).unwrap(),
    )
    .unwrap();
    doc
}

#[test]
fn damaged_smart_objects_never_panic() {
    let path = scratch("smart.nvp");
    nvp_io::nvp::save(&path, &smart_doc()).unwrap();
    let good = std::fs::read(&path).unwrap();
    let mut opened = 0;
    for bytes in damaged(&good, 43) {
        std::fs::write(&path, &bytes).unwrap();
        if nvp_io::nvp::load(&path).is_ok() {
            opened += 1;
        }
    }
    println!("{opened} damaged copies still opened");

    // The embedded document damaged on its own (the outer archive stays valid, so its own
    // checks pass and the inner reader gets the damage).
    use std::io::{Read, Write};
    let mut zin = zip::ZipArchive::new(std::io::Cursor::new(good.clone())).unwrap();
    let mut entries = Vec::new();
    for i in 0..zin.len() {
        let mut f = zin.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        entries.push((f.name().to_string(), b));
    }
    let inner = entries
        .iter()
        .find(|(n, _)| n.starts_with("smart/") && n.ends_with(".nvp"))
        .map(|(_, b)| b.clone())
        .unwrap();
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for bad in damaged(&inner, 47) {
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, b) in &entries {
            out.start_file(name.as_str(), opts).unwrap();
            if name.starts_with("smart/") && name.ends_with(".nvp") {
                out.write_all(&bad).unwrap();
            } else {
                out.write_all(b).unwrap();
            }
        }
        let bytes = out.finish().unwrap().into_inner();
        std::fs::write(&path, &bytes).unwrap();
        // A damaged embedded document leaves its picture: the file itself still opens.
        let doc = nvp_io::nvp::load(&path).unwrap();
        assert_eq!(doc.layer_slots().iter().flatten().count(), 4);
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn damaged_look_up_tables_never_panic() {
    let mut lut = nvp_core::Lut3d::identity(4);
    lut.title = "Look".into();
    let good = nvp_io::cube::to_cube(&lut).into_bytes();
    for bytes in damaged(&good, 23) {
        let _ = nvp_io::cube::parse_cube(&String::from_utf8_lossy(&bytes));
    }
    // And inside a document.
    let mut doc = sample_doc();
    doc.add_adjustment_layer(
        None,
        "Look",
        nvp_core::Adjustment::Lut3D {
            lut: std::sync::Arc::new(lut),
            intensity: 1.0,
        },
    )
    .unwrap();
    let path = scratch("lut.nvp");
    nvp_io::nvp::save(&path, &doc).unwrap();
    let good = std::fs::read(&path).unwrap();
    for bytes in damaged(&good, 29) {
        std::fs::write(&path, bytes).unwrap();
        let _ = nvp_io::nvp::load(&path);
    }
    std::fs::remove_file(&path).ok();
}
