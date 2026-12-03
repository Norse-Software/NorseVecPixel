//! OpenRaster: files built here by hand (a zip writer and XML text written separately from the
//! code under test), hostile archives, round trips, and an independent reader when Python is
//! installed.

#![allow(clippy::unwrap_used)]

use nvp_core::{Adjustment, BlendMode, Document, LayerId, LayerKind, LayerMask, Transform};

use super::{MAX_ENTRY, encode, import_bytes};
use crate::Rgba8Image;

// ---------------------------------------------------------------------------------------------
// A tiny zip builder (stored or deflated entries), independent of the `zip` crate
// ---------------------------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

struct Entry {
    name: String,
    /// What is stored in the archive.
    data: Vec<u8>,
    method: u16,
    /// What the headers say about the uncompressed size.
    size: u32,
    crc: u32,
}

fn stored(name: &str, data: &[u8]) -> Entry {
    Entry {
        name: name.into(),
        data: data.to_vec(),
        method: 0,
        size: data.len() as u32,
        crc: crc32(data),
    }
}

fn deflated(name: &str, data: &[u8]) -> Entry {
    Entry {
        name: name.into(),
        data: miniz_oxide::deflate::compress_to_vec(data, 6),
        method: 8,
        size: data.len() as u32,
        crc: crc32(data),
    }
}

fn zip_of(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let offset = out.len() as u32;
        let mut local = Vec::new();
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&e.method.to_le_bytes());
        local.extend_from_slice(&[0; 4]); // time and date
        local.extend_from_slice(&e.crc.to_le_bytes());
        local.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
        local.extend_from_slice(&e.size.to_le_bytes());
        local.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(e.name.as_bytes());
        out.extend_from_slice(&local);
        out.extend_from_slice(&e.data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&e.method.to_le_bytes());
        central.extend_from_slice(&[0; 4]);
        central.extend_from_slice(&e.crc.to_le_bytes());
        central.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
        central.extend_from_slice(&e.size.to_le_bytes());
        central.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]); // extra, comment, disk, internal, external
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(e.name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..w * h {
        data.extend_from_slice(&rgba);
    }
    crate::encode_png(&Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    })
    .unwrap()
}

fn ora(stack: &str, extra: Vec<Entry>) -> Vec<u8> {
    let mut entries = vec![
        stored("mimetype", b"image/openraster"),
        deflated("stack.xml", stack.as_bytes()),
    ];
    entries.extend(extra);
    zip_of(&entries)
}

fn px(doc: &Document, id: LayerId, x: u32, y: u32) -> [u8; 4] {
    doc.pixels(id).unwrap().pixel(x, y)
}

fn named(doc: &Document, name: &str) -> LayerId {
    doc.walk()
        .into_iter()
        .find(|id| doc.layer(*id).is_some_and(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

#[test]
fn reads_layers_groups_offsets_modes_and_visibility() {
    let stack = r#"<?xml version='1.0' encoding='UTF-8'?>
<image version="0.0.3" w="8" h="6" xres="150" yres="150">
 <stack>
  <layer name="Top &amp; co" src="data/top.png" x="2" y="1" opacity="0.5" visibility="visible" composite-op="svg:multiply"/>
  <stack name="Group" visibility="hidden" opacity="0.25" composite-op="svg:screen" isolation="isolate">
    <layer name="inner" src="data/inner.png" x="1" y="1" composite-op="svg:plus"/>
  </stack>
  <layer name="bg" src="data/bg.png" composite-op="vendor:strange" edit-locked="true"/>
 </stack>
</image>"#;
    let bytes = ora(
        stack,
        vec![
            deflated("data/top.png", &png(2, 2, [255, 0, 0, 255])),
            stored("data/inner.png", &png(3, 3, [0, 255, 0, 255])),
            stored("data/bg.png", &png(8, 6, [0, 0, 255, 255])),
        ],
    );
    let got = import_bytes(&bytes, "x").unwrap();
    let d = &got.doc;
    assert_eq!(d.canvas_size(), (8, 6));
    assert!((d.dpi - 150.0).abs() < 1e-9);
    // The file lists the topmost layer first; ours are bottom first.
    let roots: Vec<String> = d
        .roots()
        .iter()
        .map(|id| d.layer(*id).unwrap().name.clone())
        .collect();
    assert_eq!(roots, ["bg", "Group", "Top & co"]);
    let top = named(d, "Top & co");
    let l = d.layer(top).unwrap();
    assert_eq!(l.blend, BlendMode::Multiply);
    assert!((l.opacity - 0.5).abs() < 1e-6 && l.visible);
    assert_eq!(px(d, top, 2, 1), [255, 0, 0, 255]);
    assert_eq!(px(d, top, 3, 2), [255, 0, 0, 255]);
    assert_eq!(px(d, top, 1, 1)[3], 0);
    assert_eq!(px(d, top, 4, 1)[3], 0);
    let g = d.layer(named(d, "Group")).unwrap();
    assert_eq!(g.kind, LayerKind::Group);
    assert!(!g.visible);
    assert_eq!(g.blend, BlendMode::Screen);
    assert!((g.opacity - 0.25).abs() < 1e-6);
    let inner = d.layer(named(d, "inner")).unwrap();
    assert_eq!(inner.parent, Some(g.id));
    assert_eq!(inner.blend, BlendMode::LinearDodge);
    assert_eq!(px(d, inner.id, 1, 1), [0, 255, 0, 255]);
    let bg = d.layer(named(d, "bg")).unwrap();
    assert_eq!(bg.blend, BlendMode::Normal);
    assert!(bg.locked);
    assert!(
        got.warnings.iter().any(|w| w.contains("vendor:strange")),
        "{:?}",
        got.warnings
    );
}

#[test]
fn nested_stacks_accumulate_offsets_and_cut_at_the_canvas() {
    let stack = r#"<image w="10" h="10"><stack>
      <stack name="A" x="3" y="3"><layer name="L" src="a.png" x="-1" y="0"/></stack>
    </stack></image>"#;
    let bytes = ora(stack, vec![stored("a.png", &png(4, 4, [9, 9, 9, 255]))]);
    let got = import_bytes(&bytes, "x").unwrap();
    let id = named(&got.doc, "L");
    // x = 3 - 1 = 2, y = 3
    assert_eq!(px(&got.doc, id, 2, 3), [9, 9, 9, 255]);
    assert_eq!(px(&got.doc, id, 1, 3)[3], 0);
    assert_eq!(px(&got.doc, id, 5, 6), [9, 9, 9, 255]);
    assert_eq!(px(&got.doc, id, 6, 6)[3], 0);
    // A layer pushed over the edge is cut, with a note.
    let stack =
        r#"<image w="4" h="4"><stack><layer name="L" src="a.png" x="2" y="2"/></stack></image>"#;
    let bytes = ora(stack, vec![stored("a.png", &png(4, 4, [9, 9, 9, 255]))]);
    let got = import_bytes(&bytes, "x").unwrap();
    assert!(
        got.warnings
            .iter()
            .any(|w| w.contains("outside the canvas"))
    );
}

#[test]
fn a_file_without_layers_opens_its_merged_picture() {
    let stack = r#"<image w="3" h="2"><stack/></image>"#;
    let bytes = ora(
        stack,
        vec![stored("mergedimage.png", &png(3, 2, [1, 2, 3, 255]))],
    );
    let got = import_bytes(&bytes, "Flat").unwrap();
    let id = named(&got.doc, "Flat");
    assert_eq!(px(&got.doc, id, 2, 1), [1, 2, 3, 255]);
    assert!(got.warnings.iter().any(|w| w.contains("no layers")));
}

#[test]
fn rejects_files_that_are_not_openraster() {
    let wrong = zip_of(&[
        stored("mimetype", b"application/zip"),
        stored("stack.xml", b"<image w='1' h='1'><stack/></image>"),
    ]);
    assert!(import_bytes(&wrong, "x").is_err());
    assert!(import_bytes(b"not a zip at all", "x").is_err());
    let no_stack = zip_of(&[stored("mimetype", b"image/openraster")]);
    assert!(import_bytes(&no_stack, "x").is_err());
    let not_xml = ora("this is not xml", vec![]);
    assert!(import_bytes(&not_xml, "x").is_err());
    let wrong_root = ora("<other w='1' h='1'/>", vec![]);
    assert!(import_bytes(&wrong_root, "x").is_err());
}

// ---------------------------------------------------------------------------------------------
// Hostile input
// ---------------------------------------------------------------------------------------------

#[test]
fn src_entries_never_reach_outside_the_archive() {
    // A real file next to the program must never be read, whatever `src` says.
    let secret = std::env::temp_dir().join(format!("nvp-ora-secret-{}.png", std::process::id()));
    std::fs::write(&secret, png(2, 2, [1, 1, 1, 255])).unwrap();
    let rel = format!("../../../../../../../../../../{}", secret.display());
    for src in [
        rel.as_str(),
        secret.to_str().unwrap(),
        "/etc/passwd",
        "data/../../x.png",
        "..\\..\\x.png",
        "",
        "a//b.png",
        "file:///etc/passwd",
        "data/missing.png",
    ] {
        let stack = format!(
            "<image w=\"4\" h=\"4\"><stack><layer name=\"L\" src=\"{}\"/></stack></image>",
            src.replace('&', "&amp;")
        );
        let bytes = ora(&stack, vec![]);
        let got = import_bytes(&bytes, "x").unwrap();
        let id = named(&got.doc, "L");
        assert!(
            got.doc.pixels(id).unwrap().content_bounds().is_none(),
            "src {src:?} produced pixels"
        );
        assert!(!got.warnings.is_empty());
    }
    let _ = std::fs::remove_file(&secret);
}

#[test]
fn absurd_sizes_are_refused() {
    for (w, h) in [
        ("1000000", "1000000"),
        ("30000", "30000"),
        ("0", "5"),
        ("-3", "5"),
        ("abc", "5"),
        ("1e30", "1"),
    ] {
        let stack = format!("<image w=\"{w}\" h=\"{h}\"><stack/></image>");
        assert!(
            import_bytes(&ora(&stack, vec![]), "x").is_err(),
            "{w} x {h}"
        );
    }
}

#[test]
fn a_zip_bomb_is_stopped_before_it_is_expanded() {
    // Zeros deflate to almost nothing; the header claims 600 MB: refused by the declared size.
    let big = vec![0u8; 16 << 20];
    let packed = miniz_oxide::deflate::compress_to_vec(&big, 1);
    drop(big);
    assert!(packed.len() < 1 << 20);
    let bomb = Entry {
        name: "data/bomb.png".into(),
        data: packed.clone(),
        method: 8,
        size: (600u32) << 20,
        crc: 0,
    };
    let stack =
        r#"<image w="4" h="4"><stack><layer name="L" src="data/bomb.png"/></stack></image>"#;
    let got = import_bytes(&ora(stack, vec![bomb]), "x").unwrap();
    assert!(
        got.warnings
            .iter()
            .any(|w| w.contains("missing or damaged"))
    );
    // The same data with a lying small size in the header: the inflater has a hard limit.
    let liar = Entry {
        name: "data/bomb.png".into(),
        data: packed,
        method: 8,
        size: 1000,
        crc: 0,
    };
    let got = import_bytes(&ora(stack, vec![liar]), "x").unwrap();
    assert!(
        got.warnings
            .iter()
            .any(|w| w.contains("missing or damaged"))
    );
    // A bomb as stack.xml itself.
    let bomb_xml = Entry {
        name: "stack.xml".into(),
        data: miniz_oxide::deflate::compress_to_vec(&vec![b' '; 40 << 20], 1),
        method: 8,
        size: 40 << 20,
        crc: 0,
    };
    let bytes = zip_of(&[stored("mimetype", b"image/openraster"), bomb_xml]);
    assert!(import_bytes(&bytes, "x").is_err());
}

#[test]
fn xml_tricks_and_deep_nesting_are_refused() {
    let laughs = r#"<?xml version="1.0"?>
<!DOCTYPE image [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">]>
<image w="4" h="4"><stack><layer name="&b;" src="x.png"/></stack></image>"#;
    assert!(import_bytes(&ora(laughs, vec![]), "x").is_err());
    let mut deep = String::from("<image w=\"4\" h=\"4\"><stack>");
    for _ in 0..200 {
        deep.push_str("<stack>");
    }
    for _ in 0..200 {
        deep.push_str("</stack>");
    }
    deep.push_str("</stack></image>");
    assert!(import_bytes(&ora(&deep, vec![]), "x").is_err());
    let mut many = String::from("<image w=\"4\" h=\"4\"><stack>");
    for i in 0..1500 {
        many.push_str(&format!("<layer name=\"{i}\" src=\"x.png\"/>"));
    }
    many.push_str("</stack></image>");
    assert!(import_bytes(&ora(&many, vec![]), "x").is_err());
    // Far deeper than the stack depth check: the XML parser itself must never see it (it
    // recursed until the stack overflowed and the program aborted).
    let n = 400_000;
    let abyss = format!(
        "<image w=\"4\" h=\"4\">{}{}</image>",
        "<stack>".repeat(n),
        "</stack>".repeat(n)
    );
    let Err(e) = import_bytes(&ora(&abyss, vec![]), "x") else {
        panic!("read");
    };
    assert!(e.to_string().contains("nested too deeply"), "{e}");
}

#[test]
fn a_damaged_layer_picture_leaves_that_layer_empty() {
    let stack = r#"<image w="4" h="4"><stack><layer name="Bad" src="bad.png"/><layer name="Good" src="good.png"/></stack></image>"#;
    let bytes = ora(
        stack,
        vec![
            stored("bad.png", b"\x89PNG\r\n\x1a\nnot really"),
            stored("good.png", &png(4, 4, [5, 5, 5, 255])),
        ],
    );
    let got = import_bytes(&bytes, "x").unwrap();
    assert!(
        got.doc
            .pixels(named(&got.doc, "Bad"))
            .unwrap()
            .content_bounds()
            .is_none()
    );
    assert_eq!(px(&got.doc, named(&got.doc, "Good"), 0, 0), [5, 5, 5, 255]);
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

fn sample() -> Document {
    let mut d = Document::new(40, 30, 96.0);
    let bg = d.add_layer(None, "Paper", LayerKind::Pixel).unwrap();
    d.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 40, 30, [250, 240, 200, 255]);
    let g = d.add_layer(None, "Group <1>", LayerKind::Group).unwrap();
    let red = d.add_layer(Some(g), "Red", LayerKind::Pixel).unwrap();
    d.pixels_mut(red)
        .unwrap()
        .fill_rect(5, 4, 10, 8, [255, 0, 0, 255]);
    {
        let l = d.layer_mut(red).unwrap();
        l.opacity = 0.5;
        l.blend = BlendMode::Multiply;
    }
    let green = d.add_layer(Some(g), "Green", LayerKind::Pixel).unwrap();
    d.pixels_mut(green)
        .unwrap()
        .fill_rect(0, 0, 6, 6, [0, 255, 0, 255]);
    {
        let l = d.layer_mut(green).unwrap();
        l.transform = Transform::translate(20.0, 10.0);
        l.visible = false;
        l.locked = true;
    }
    d.layer_mut(g).unwrap().opacity = 0.75;
    let masked = d.add_layer(None, "Masked", LayerKind::Pixel).unwrap();
    d.pixels_mut(masked)
        .unwrap()
        .fill_rect(0, 0, 40, 30, [0, 0, 255, 255]);
    let mut m = LayerMask::reveal_all(40, 30);
    for y in 0..30u32 {
        for x in 0..20u32 {
            m.tile_for_edit((0, 0))[(y * 256 + x) as usize] = 0;
        }
    }
    d.set_mask(masked, Some(m)).unwrap();
    d.add_adjustment_layer(None, "Adj", Adjustment::Invert)
        .unwrap();
    d
}

fn merged_of(doc: &Document) -> Vec<[u8; 4]> {
    nvp_raster::composite_document(doc)
        .iter()
        .map(|p| nvp_color::linear_to_rgba8(*p))
        .collect()
}

#[test]
fn round_trip_keeps_layers_groups_and_notes_what_it_could_not() {
    let doc = sample();
    let (bytes, notes) = encode(&doc).unwrap();
    let back = import_bytes(&bytes, "x").unwrap().doc;
    assert_eq!(back.canvas_size(), (40, 30));
    assert!((back.dpi - 96.0).abs() < 0.01);
    // Order, names (XML specials survive), attributes.
    let roots: Vec<String> = back
        .roots()
        .iter()
        .map(|id| back.layer(*id).unwrap().name.clone())
        .collect();
    assert_eq!(roots, ["Paper", "Group <1>", "Masked"]);
    let g = back.layer(named(&back, "Group <1>")).unwrap();
    assert_eq!(g.kind, LayerKind::Group);
    assert!((g.opacity - 0.75).abs() < 1e-3);
    let red = back.layer(named(&back, "Red")).unwrap();
    assert_eq!(red.blend, BlendMode::Multiply);
    assert!((red.opacity - 0.5).abs() < 1e-3);
    assert_eq!(red.parent, Some(g.id));
    assert_eq!(px(&back, red.id, 5, 4), [255, 0, 0, 255]);
    assert_eq!(px(&back, red.id, 4, 4)[3], 0);
    let green = back.layer(named(&back, "Green")).unwrap();
    assert!(!green.visible && green.locked);
    // The move is stored as the layer's offset.
    assert_eq!(px(&back, green.id, 20, 10), [0, 255, 0, 255]);
    assert_eq!(px(&back, green.id, 19, 10)[3], 0);
    // The mask was applied to the picture.
    let m = named(&back, "Masked");
    assert_eq!(px(&back, m, 5, 5)[3], 0);
    assert_eq!(px(&back, m, 30, 5), [0, 0, 255, 255]);
    assert!(back.mask(m).is_none());
    // The adjustment layer is gone from the stack, and the notes say so.
    assert!(
        back.walk()
            .iter()
            .all(|id| back.layer(*id).unwrap().name != "Adj")
    );
    assert!(notes.iter().any(|n| n.contains("Adj")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("masks")), "{notes:?}");
}

#[test]
fn the_merged_picture_matches_the_document() {
    let doc = sample();
    let (bytes, _) = encode(&doc).unwrap();
    let mut zip = super::Archive::open(&bytes).unwrap();
    let m = crate::decode_image_bytes(&zip.read("mergedimage.png", MAX_ENTRY).unwrap(), 1 << 20)
        .unwrap();
    let want = merged_of(&doc);
    assert_eq!((m.width, m.height), (40, 30));
    for (i, w) in want.iter().enumerate() {
        assert_eq!(&m.data[i * 4..i * 4 + 4], w, "pixel {i}");
    }
    let t = zip.read("Thumbnails/thumbnail.png", MAX_ENTRY).unwrap();
    assert!(crate::decode_image_bytes(&t, 1 << 20).is_ok());
}

#[test]
fn archive_layout_follows_the_container_rules() {
    let (bytes, _) = encode(&sample()).unwrap();
    // The first bytes: local header of "mimetype", stored, with the type text right after.
    assert_eq!(&bytes[0..4], b"PK\x03\x04");
    assert_eq!(
        u16::from_le_bytes([bytes[8], bytes[9]]),
        0,
        "mimetype is stored"
    );
    assert_eq!(&bytes[30..38], b"mimetype");
    assert_eq!(&bytes[38..54], b"image/openraster");
}

#[test]
fn unusual_blend_modes_and_clipping_are_noted() {
    let mut d = Document::new(8, 8, 72.0);
    let a = d.add_layer(None, "A", LayerKind::Pixel).unwrap();
    d.pixels_mut(a)
        .unwrap()
        .fill_rect(0, 0, 8, 8, [10, 20, 30, 255]);
    let b = d.add_layer(None, "B", LayerKind::Pixel).unwrap();
    d.pixels_mut(b)
        .unwrap()
        .fill_rect(0, 0, 4, 4, [200, 20, 30, 255]);
    {
        let l = d.layer_mut(b).unwrap();
        l.blend = BlendMode::VividLight;
        l.clipped = true;
    }
    let (bytes, notes) = encode(&d).unwrap();
    assert!(notes.iter().any(|n| n.contains("Vivid")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("Clipping")), "{notes:?}");
    assert!(import_bytes(&bytes, "x").is_ok());
}

#[test]
fn deep_documents_and_layers_that_need_baking_still_round_trip() {
    // 16-bit: every layer is written as a picture.
    let mut d = sample();
    d.set_depth(nvp_core::Depth::U16);
    let (bytes, notes) = encode(&d).unwrap();
    assert!(notes.iter().any(|n| n.contains("8 bits")));
    let back = import_bytes(&bytes, "x").unwrap().doc;
    assert!(back.walk().len() >= 4);
    // Fractional move -> baked, still there.
    let mut d = Document::new(16, 16, 72.0);
    let a = d.add_layer(None, "A", LayerKind::Pixel).unwrap();
    d.pixels_mut(a)
        .unwrap()
        .fill_rect(0, 0, 6, 6, [255, 0, 0, 255]);
    d.layer_mut(a).unwrap().transform = Transform::translate(3.5, 2.0);
    let (bytes, notes) = encode(&d).unwrap();
    let back = import_bytes(&bytes, "x").unwrap().doc;
    let id = named(&back, "A");
    assert!(px(&back, id, 6, 3)[3] > 0);
    assert!(notes.iter().any(|n| n.contains("as pictures")), "{notes:?}");
}

#[test]
fn export_and_import_files_on_disk() {
    let path = std::env::temp_dir().join(format!("nvp-ora-{}.ora", std::process::id()));
    let notes = super::export(&path, &sample()).unwrap();
    assert!(!notes.is_empty());
    let got = super::import(&path).unwrap();
    assert_eq!(got.doc.canvas_size(), (40, 30));
    let flat = super::read_flat(&path, false).unwrap();
    assert_eq!((flat.width, flat.height), (40, 30));
    let small = super::read_flat(&path, true).unwrap();
    assert_eq!((small.width, small.height), (40, 30));
    let _ = std::fs::remove_file(&path);
}

// ---------------------------------------------------------------------------------------------
// An independent reader
// ---------------------------------------------------------------------------------------------

const CHECK_PY: &str = r#"
import sys, zipfile, xml.etree.ElementTree as ET
z = zipfile.ZipFile(sys.argv[1])
names = z.namelist()
assert names[0] == "mimetype", names
assert z.getinfo("mimetype").compress_type == zipfile.ZIP_STORED
assert z.read("mimetype") == b"image/openraster"
root = ET.fromstring(z.read("stack.xml"))
assert root.tag == "image"
w, h = int(root.get("w")), int(root.get("h"))
layers = list(root.iter("layer"))
print(w, h, len(layers))
try:
    from PIL import Image
    import io
    for l in layers:
        im = Image.open(io.BytesIO(z.read(l.get("src"))))
        im.load()
        assert im.mode == "RGBA", im.mode
    m = Image.open(io.BytesIO(z.read("mergedimage.png")))
    assert m.size == (w, h)
    t = Image.open(io.BytesIO(z.read("Thumbnails/thumbnail.png")))
    assert max(t.size) <= 256
    print("pillow ok")
except ImportError:
    print("no pillow")
"#;

#[test]
fn an_independent_reader_accepts_the_file() {
    let python = std::process::Command::new("python3").arg("-V").output();
    if python.is_err() {
        eprintln!("python3 is not installed; skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("nvp-ora-py-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.ora");
    super::export(&file, &sample()).unwrap();
    let script = std::env::temp_dir().join(format!("nvp-ora-check-{}.py", std::process::id()));
    std::fs::write(&script, CHECK_PY).unwrap();
    let out = std::process::Command::new("python3")
        .arg("-I")
        .arg(&script)
        .arg(&file)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{text}");
    assert!(text.starts_with("40 30 "), "{text}");
}

/// Files made by real programs: `NVP_ORA_SAMPLES=a.ora:b.ora cargo test -p nvp-io real_files
/// -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_files_from_the_environment() {
    let Ok(list) = std::env::var("NVP_ORA_SAMPLES") else {
        return;
    };
    for p in list.split(':').filter(|p| !p.is_empty()) {
        let got = super::import(std::path::Path::new(p)).unwrap();
        println!(
            "{p}: {}x{} {} layers, notes {:?}",
            got.doc.canvas_size().0,
            got.doc.canvas_size().1,
            got.doc.walk().len(),
            got.warnings
        );
    }
}

// ---------------------------------------------------------------------------------------------
// KRA files (flat import)
// ---------------------------------------------------------------------------------------------

fn kra(extra: Vec<Entry>) -> Vec<u8> {
    let main = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE DOC PUBLIC '-//EXAMPLE//DTD kra 2.0//EN' 'http://example.invalid/kra-2.0.dtd'>
<DOC editor="KRA" syntaxVersion="2.0">
 <IMAGE width="3" height="2" x-res="144" y-res="144" name="T">
  <layers>
   <layer name="One" nodetype="paintlayer" filename="layer2"/>
   <layer name="Two" nodetype="paintlayer" filename="layer3"/>
  </layers>
 </IMAGE>
</DOC>"#;
    let mut entries = vec![
        stored("mimetype", b"application/x-krita"),
        deflated("maindoc.xml", main.as_bytes()),
        stored("T/layers/layer2", &[1, 2, 3]),
    ];
    entries.extend(extra);
    zip_of(&entries)
}

#[test]
fn a_krita_file_opens_as_its_merged_picture_with_a_note() {
    let bytes = kra(vec![stored("mergedimage.png", &png(3, 2, [7, 8, 9, 255]))]);
    let got = crate::kra::import_bytes(&bytes, "Art").unwrap();
    assert_eq!(got.doc.canvas_size(), (3, 2));
    assert!((got.doc.dpi - 144.0).abs() < 1e-9);
    let id = named(&got.doc, "Art");
    assert_eq!(px(&got.doc, id, 2, 1), [7, 8, 9, 255]);
    assert!(
        got.warnings
            .iter()
            .any(|w| w.contains("2 layers") && w.contains("flat")),
        "{:?}",
        got.warnings
    );
}

#[test]
fn a_krita_file_without_a_merged_picture_uses_the_preview_or_fails() {
    let bytes = kra(vec![stored("preview.png", &png(2, 2, [1, 1, 1, 255]))]);
    let got = crate::kra::import_bytes(&bytes, "Art").unwrap();
    assert_eq!(got.doc.canvas_size(), (2, 2));
    assert!(got.warnings.iter().any(|w| w.contains("preview")));
    assert!(crate::kra::import_bytes(&kra(vec![]), "Art").is_err());
    // Not KRA.
    let other = zip_of(&[stored("mimetype", b"image/openraster")]);
    assert!(crate::kra::import_bytes(&other, "x").is_err());
    assert!(crate::kra::import_bytes(b"junk", "x").is_err());
}

/// Real KRA files: `NVP_KRA_SAMPLES=a.kra:b.kra cargo test -p nvp-io real_kra -- --ignored`.
#[test]
#[ignore]
fn real_kra_files_from_the_environment() {
    let Ok(list) = std::env::var("NVP_KRA_SAMPLES") else {
        return;
    };
    for p in list.split(':').filter(|p| !p.is_empty()) {
        match crate::kra::import(std::path::Path::new(p)) {
            Ok(got) => println!(
                "{p}: {:?} dpi {} notes {:?}",
                got.doc.canvas_size(),
                got.doc.dpi,
                got.warnings
            ),
            Err(e) => println!("{p}: error {e}"),
        }
    }
}
