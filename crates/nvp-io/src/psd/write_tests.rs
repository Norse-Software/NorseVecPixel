//! The writer, checked by reading its output back with our reader and, when ImageMagick is
//! installed, with an independent decoder.

use nvp_core::{
    Adjustment, BlendMode, Depth, Document, LayerEffects, LayerId, LayerKind, LayerMask, Transform,
};

use super::{PsdImport, encode, import_bytes};

fn named(doc: &Document, name: &str) -> LayerId {
    doc.walk()
        .into_iter()
        .find(|id| doc.layer(*id).is_some_and(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
}

fn round_trip(doc: &Document) -> (Vec<String>, PsdImport) {
    let (bytes, notes) = encode(doc).expect("encode");
    let back = import_bytes(&bytes, "x").expect("the written file reads back");
    (notes, back)
}

fn sample() -> Document {
    let mut d = Document::new(40, 30, 150.0);
    let bg = d.add_layer(None, "Paper", LayerKind::Pixel).unwrap();
    d.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 40, 30, [250, 240, 200, 255]);
    let g = d.add_layer(None, "Group", LayerKind::Group).unwrap();
    let red = d.add_layer(Some(g), "Red", LayerKind::Pixel).unwrap();
    d.pixels_mut(red)
        .unwrap()
        .fill_rect(5, 4, 10, 8, [255, 0, 0, 255]);
    {
        let l = d.layer_mut(red).unwrap();
        l.opacity = 0.5;
        l.blend = BlendMode::Multiply;
        l.tag = 3;
        l.fill_opacity = 0.8;
    }
    let green = d.add_layer(Some(g), "Green", LayerKind::Pixel).unwrap();
    d.pixels_mut(green)
        .unwrap()
        .fill_rect(0, 0, 6, 6, [0, 255, 0, 255]);
    {
        let l = d.layer_mut(green).unwrap();
        l.transform = Transform::translate(20.0, 10.0);
        l.clipped = true;
        l.visible = false;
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
    d
}

#[test]
fn a_document_survives_the_round_trip() {
    let d = sample();
    let (notes, back) = round_trip(&d);
    assert!(notes.is_empty(), "{notes:?}");
    let b = &back.doc;
    assert_eq!(b.canvas_size(), (40, 30));
    assert!((b.dpi - 150.0).abs() < 0.01);
    let names: Vec<_> = b
        .roots()
        .iter()
        .map(|i| b.layer(*i).unwrap().name.clone())
        .collect();
    assert_eq!(names, ["Paper", "Group", "Masked"]);
    let grp = b.layer(named(b, "Group")).unwrap();
    assert_eq!(grp.kind, LayerKind::Group);
    assert!((grp.opacity - 0.75).abs() < 0.005);
    assert_eq!(grp.children.len(), 2);
    let red = b.layer(named(b, "Red")).unwrap();
    assert_eq!(red.blend, BlendMode::Multiply);
    assert!((red.opacity - 0.5).abs() < 0.005 && red.tag == 3);
    assert!((red.fill_opacity - 0.8).abs() < 0.005);
    assert_eq!(b.pixels(red.id).unwrap().pixel(5, 4), [255, 0, 0, 255]);
    assert_eq!(b.pixels(red.id).unwrap().pixel(4, 4), [0, 0, 0, 0]);
    // The translated, clipped, hidden layer sits where it looked.
    let green = b.layer(named(b, "Green")).unwrap();
    assert!(green.clipped && !green.visible);
    assert_eq!(b.pixels(green.id).unwrap().pixel(20, 10), [0, 255, 0, 255]);
    assert_eq!(b.pixels(green.id).unwrap().pixel(19, 10), [0, 0, 0, 0]);
    assert_eq!(b.pixels(green.id).unwrap().pixel(26, 16), [0, 0, 0, 0]);
    // The mask.
    let m = b.mask(named(b, "Masked")).expect("mask");
    assert_eq!((m.value(5, 5), m.value(25, 5)), (0, 255));
}

#[test]
fn sixteen_bit_documents_keep_fine_steps_and_floats_are_noted() {
    let mut d = Document::new(4, 2, 72.0);
    d.set_depth(Depth::U16);
    let id = d.add_layer(None, "Deep", LayerKind::Pixel).unwrap();
    d.pixels_mut(id)
        .unwrap()
        .set_pixel16(1, 1, [0x1234, 0x4321, 0xFFFF, 0xFFFF]);
    let (notes, back) = round_trip(&d);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(back.doc.depth(), Depth::U16);
    let px = back
        .doc
        .pixels(named(&back.doc, "Deep"))
        .unwrap()
        .pixel16(1, 1);
    assert_eq!(px, [0x1234, 0x4321, 0xFFFF, 0xFFFF]);

    let mut f = Document::new(4, 2, 72.0);
    f.set_depth(Depth::F32);
    let id = f.add_layer(None, "Hdr", LayerKind::Pixel).unwrap();
    f.pixels_mut(id)
        .unwrap()
        .set_pixel_f32(0, 0, [0.5, 0.25, 2.0, 1.0]);
    let (notes, back) = round_trip(&f);
    assert!(notes.iter().any(|n| n.contains("32-bit")), "{notes:?}");
    assert_eq!(back.doc.depth(), Depth::U16);
    let px = back
        .doc
        .pixels(named(&back.doc, "Hdr"))
        .unwrap()
        .pixel_f32(0, 0);
    assert!(
        (px[0] - 0.5).abs() < 0.001 && (px[1] - 0.25).abs() < 0.001,
        "{px:?}"
    );
    assert!(
        (px[2] - 1.0).abs() < 0.001,
        "values above white are clipped"
    );
}

#[test]
fn adjustments_map_and_what_has_no_counterpart_is_drawn_or_reported() {
    let mut d = Document::new(16, 16, 72.0);
    let bg = d.add_layer(None, "Base", LayerKind::Pixel).unwrap();
    d.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 16, 16, [100, 100, 100, 255]);
    d.add_adjustment_layer(
        None,
        "Levels",
        Adjustment::Levels {
            in_black: 0.1,
            in_white: 0.9,
            gamma: 1.2,
            out_black: 0.0,
            out_white: 1.0,
        },
    )
    .unwrap();
    // No counterpart in the file format.
    d.add_adjustment_layer(
        None,
        "Vibrance",
        Adjustment::Vibrance {
            vibrance: 0.5,
            saturation: 0.0,
        },
    )
    .unwrap();
    d.add_layer(None, "Blur", LayerKind::LiveFilter).unwrap();
    // A layer with an effect is drawn with it.
    let fx = d.add_layer(None, "Glowing", LayerKind::Pixel).unwrap();
    d.pixels_mut(fx)
        .unwrap()
        .fill_rect(6, 6, 4, 4, [255, 255, 255, 255]);
    let mut e = LayerEffects::default();
    e.set_slot("outer_glow", LayerEffects::standard("outer_glow"));
    d.set_effects(fx, Some(e)).unwrap();
    // A rotated layer is drawn as it looks.
    let rot = d.add_layer(None, "Rotated", LayerKind::Pixel).unwrap();
    d.pixels_mut(rot)
        .unwrap()
        .fill_rect(0, 0, 8, 2, [0, 0, 0, 255]);
    d.layer_mut(rot).unwrap().transform =
        Transform::rotate_about(90.0, (4.0, 1.0)).then(Transform::translate(8.0, 4.0));
    let (notes, back) = round_trip(&d);
    let b = &back.doc;
    assert!(matches!(
        b.adjustment(named(b, "Levels")),
        Some(Adjustment::Levels { .. })
    ));
    assert!(
        b.walk()
            .iter()
            .all(|i| !["Vibrance", "Blur"].contains(&b.layer(*i).unwrap().name.as_str()))
    );
    assert!(notes.iter().any(|n| n.contains("Vibrance")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("effects")), "{notes:?}");
    assert!(
        notes.iter().any(|n| n.contains("written as pictures")),
        "{notes:?}"
    );
    // The glow made the picture bigger than the 4 x 4 square.
    let glow = b.pixels(named(b, "Glowing")).unwrap();
    assert!(glow.pixel(4, 8)[3] > 0 && glow.pixel(7, 7) == [255, 255, 255, 255]);
    // The rotated bar is now vertical.
    let r = b.pixels(named(b, "Rotated")).unwrap();
    let (wide, tall) = r
        .content_bounds()
        .map(|(x0, y0, x1, y1)| (x1 - x0, y1 - y0))
        .unwrap();
    assert!(tall > wide, "{wide} x {tall}");
}

#[test]
fn limits_are_checked() {
    let big = Document::new(30_001, 10, 72.0);
    assert!(encode(&big).is_err());
    let mut many = Document::new(4, 4, 72.0);
    for i in 0..1001 {
        many.add_layer(None, format!("L{i}"), LayerKind::Pixel)
            .unwrap();
    }
    assert!(encode(&many).is_err());
}

#[test]
fn semi_transparent_pixels_are_written_with_their_alpha() {
    let mut d = Document::new(4, 4, 72.0);
    let id = d.add_layer(None, "Glass", LayerKind::Pixel).unwrap();
    d.pixels_mut(id)
        .unwrap()
        .fill_rect(0, 0, 4, 4, [255, 0, 0, 128]);
    let (_, back) = round_trip(&d);
    assert_eq!(
        back.doc
            .pixels(named(&back.doc, "Glass"))
            .unwrap()
            .pixel(1, 1),
        [255, 0, 0, 128]
    );
}

#[test]
fn exported_files_are_read_the_same_by_an_independent_decoder() {
    // ImageMagick reads PSD files with its own code; used when it is installed.
    let Ok(out) = std::process::Command::new("magick")
        .arg("-version")
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    for sixteen in [false, true] {
        let mut d = sample();
        if sixteen {
            d.set_depth(Depth::U16);
        }
        let dir =
            std::env::temp_dir().join(format!("nvp-psd-magick-{}-{sixteen}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.psd");
        super::export(&file, &d).unwrap();
        // The merged image.
        let raw = dir.join("m.rgba");
        let st = std::process::Command::new("magick")
            .arg(format!("{}[0]", file.display()))
            .args(["-depth", "8"])
            .arg(format!("rgba:{}", raw.display()))
            .status()
            .unwrap();
        assert!(
            st.success(),
            "magick could not read the merged image (16-bit: {sixteen})"
        );
        let got = std::fs::read(&raw).unwrap();
        let want = nvp_raster::composite_document(&d);
        assert_eq!(got.len(), 40 * 30 * 4);
        for (i, p) in want.iter().enumerate() {
            let w = nvp_color::linear_to_rgba8(*p);
            for k in 0..4 {
                assert!(
                    got[i * 4 + k].abs_diff(w[k]) <= 1,
                    "pixel {i} channel {k}: {} vs {} (16-bit: {sixteen})",
                    got[i * 4 + k],
                    w[k]
                );
            }
        }
        // The layers: one entry for the merged image and one per layer record.
        let ident = std::process::Command::new("magick")
            .args(["identify", "-format", "%[scene] "])
            .arg(file.display().to_string())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&ident.stdout).to_string();
        assert!(text.split_whitespace().count() >= 5, "{text:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Files written by ImageMagick's own PSD encoder (an independent writer), when it is
/// installed: layers with an offset, CMYK and greyscale. The pictures are plain colours and
/// gradients made by ImageMagick itself.
#[test]
fn files_from_an_independent_writer_are_read() {
    let magick = |args: &[&str], out: &std::path::Path| -> bool {
        std::process::Command::new("magick")
            .args(args)
            .arg(out)
            .status()
            .is_ok_and(|s| s.success())
    };
    if std::process::Command::new("magick")
        .arg("-version")
        .output()
        .is_err()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("nvp-psd-im-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let import = |name: &str| super::import(&dir.join(name)).expect(name);

    let f = dir.join("layers.psd");
    if magick(
        &[
            "-size",
            "6x4",
            "xc:rgb(200,100,50)",
            "(",
            "-size",
            "3x3",
            "xc:rgb(10,20,250)",
            "-repage",
            "6x4+1+1",
            ")",
        ],
        &f,
    ) {
        let i = import("layers.psd");
        let found = i.doc.walk().into_iter().any(|id| {
            let px = i.doc.pixels(id).unwrap();
            if i.doc.depth() == Depth::U16 {
                let p = px.pixel16(2, 2);
                (i32::from(p[0]) - 10 * 257).abs() < 300
                    && (i32::from(p[2]) - 250 * 257).abs() < 300
            } else {
                let p = px.pixel(2, 2);
                p[0].abs_diff(10) <= 1 && p[2].abs_diff(250) <= 1
            }
        });
        assert!(found, "the blue layer was not found: {:?}", i.warnings);
    }
    let f = dir.join("cmyk.psd");
    if magick(
        &["-size", "6x4", "gradient:red-blue", "-colorspace", "CMYK"],
        &f,
    ) {
        let i = import("cmyk.psd");
        let px = i.doc.pixels(i.doc.walk()[0]).unwrap().pixel(0, 0);
        assert!(px[0] > 230 && px[1] < 40 && px[2] < 40, "{px:?}");
    }
    let f = dir.join("gray.psd");
    if magick(
        &[
            "-size",
            "6x4",
            "gradient:black-white",
            "-colorspace",
            "Gray",
        ],
        &f,
    ) {
        let i = import("gray.psd");
        let img = i.doc.pixels(i.doc.walk()[0]).unwrap();
        let (a, b) = (img.pixel(0, 0), img.pixel(0, 3));
        assert!(a[0] == a[1] && a[1] == a[2] && b[0] > a[0], "{a:?} {b:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Writes the sample document to the path in `NVP_PSD_OUT`, for looking at it with other tools.
#[test]
#[ignore]
fn write_a_file_for_looking_at() {
    let Ok(path) = std::env::var("NVP_PSD_OUT") else {
        return;
    };
    super::export(std::path::Path::new(&path), &sample()).unwrap();
}
