//! Tests of the reader against files built by `testkit` (written from the specification) and of
//! the writer against the reader.

use nvp_core::{Adjustment, BlendMode, Depth, Document, Filter, LayerId, LayerKind};

use super::testkit::{Layer, Mask, Psd, be16, be32};
use super::{PsdImport, import_bytes};

fn imp(p: &Psd) -> PsdImport {
    import_bytes(&p.build(), "test").expect("import")
}

fn named(doc: &Document, name: &str) -> LayerId {
    doc.walk()
        .into_iter()
        .find(|id| doc.layer(*id).is_some_and(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
}

fn has_note(i: &PsdImport, what: &str) -> bool {
    i.warnings.iter().any(|w| w.contains(what))
}

#[test]
fn layers_and_groups_take_their_properties_from_the_right_records() {
    let mut p = Psd::new(30, 20, 8);
    p.layers.push(Layer::solid(
        "Paper",
        (0, 0, 20, 30),
        [250, 240, 200, 255],
        1,
    ));
    p.layers.push(Layer::empty("</Layer group>").section(3));
    let mut red = Layer::solid("Red patch", (5, 10, 15, 20), [255, 0, 0, 255], 1);
    red.blend = *b"mul ";
    red.opacity = 128;
    p.layers.push(red);
    let mut ghost = Layer::solid("Ghost", (0, 0, 4, 4), [0, 255, 0, 255], 1);
    ghost.flags = 2; // hidden
    p.layers.push(ghost);
    let mut folder = Layer::empty("Stuff").section(1);
    folder.opacity = 100;
    folder.blend = *b"pass";
    p.layers.push(folder);
    let i = imp(&p);
    let d = &i.doc;
    assert_eq!(d.roots().len(), 2);
    let stuff = named(d, "Stuff");
    let g = d.layer(stuff).unwrap();
    assert_eq!(g.kind, LayerKind::Group);
    assert!((g.opacity - 100.0 / 255.0).abs() < 1e-6);
    assert_eq!(g.children.len(), 2);
    let r = d.layer(named(d, "Red patch")).unwrap();
    assert_eq!(r.blend, BlendMode::Multiply);
    assert!((r.opacity - 128.0 / 255.0).abs() < 1e-6);
    assert_eq!(d.pixels(r.id).unwrap().pixel(10, 5), [255, 0, 0, 255]);
    assert_eq!(d.pixels(r.id).unwrap().pixel(9, 5), [0, 0, 0, 0]);
    assert!(!d.layer(named(d, "Ghost")).unwrap().visible);
    assert!(has_note(&i, "Pass-through"));
}

#[test]
fn nested_groups_and_unbalanced_markers_do_not_lose_layers() {
    let mut p = Psd::new(8, 8, 8);
    p.layers.push(Layer::empty("</Layer group>").section(3));
    p.layers.push(Layer::empty("</Layer group>").section(3));
    p.layers
        .push(Layer::solid("Deep", (0, 0, 2, 2), [1, 2, 3, 255], 1));
    p.layers.push(Layer::empty("Inner").section(2));
    p.layers.push(Layer::empty("Outer").section(1));
    // A stray folder record and an end marker that is never closed.
    p.layers.push(Layer::empty("Stray").section(1));
    p.layers.push(Layer::empty("</Layer group>").section(3));
    p.layers
        .push(Layer::solid("Lost", (0, 0, 1, 1), [9, 9, 9, 255], 1));
    let i = imp(&p);
    let d = &i.doc;
    let outer = d.layer(named(d, "Outer")).unwrap();
    let inner = d.layer(outer.children[0]).unwrap();
    assert_eq!(inner.name, "Inner");
    assert_eq!(d.layer(inner.children[0]).unwrap().name, "Deep");
    assert!(
        d.walk()
            .iter()
            .any(|id| d.layer(*id).unwrap().name == "Lost")
    );
}

#[test]
fn masks_get_their_default_flags_and_density() {
    let mut p = Psd::new(8, 8, 8);
    let mut a = Layer::solid("Ramp", (0, 0, 8, 8), [10, 20, 30, 255], 1);
    a.mask = Some(Mask {
        rect: (0, 0, 2, 4),
        default: 255,
        flags: 0,
        values: (0..8).map(|i| (i * 30) as u8).collect(),
        density: None,
    });
    p.layers.push(a);
    let mut b = Layer::solid("Hidden by default", (0, 0, 8, 8), [1, 1, 1, 255], 1);
    b.mask = Some(Mask {
        rect: (2, 2, 4, 4),
        default: 0,
        flags: 2, // disabled
        values: vec![255; 4],
        density: None,
    });
    p.layers.push(b);
    let mut c = Layer::solid("Inverted", (0, 0, 8, 8), [1, 1, 1, 255], 1);
    c.mask = Some(Mask {
        rect: (0, 0, 1, 2),
        default: 255,
        flags: 4,
        values: vec![0, 200],
        density: None,
    });
    p.layers.push(c);
    let mut e = Layer::solid("Dense", (0, 0, 8, 8), [1, 1, 1, 255], 1);
    e.mask = Some(Mask {
        rect: (0, 0, 1, 1),
        default: 255,
        flags: 0,
        values: vec![0],
        density: Some(128),
    });
    p.layers.push(e);
    let i = imp(&p);
    let d = &i.doc;
    let m = d.mask(named(d, "Ramp")).unwrap();
    assert_eq!(m.value(0, 0), 0);
    assert_eq!(m.value(3, 0), 90);
    assert_eq!(m.value(1, 1), 150);
    assert_eq!(
        m.value(7, 7),
        255,
        "outside the rectangle the default colour counts"
    );
    let h = named(d, "Hidden by default");
    let m = d.mask(h).unwrap();
    assert_eq!(m.value(0, 0), 0);
    assert_eq!(m.value(2, 2), 255);
    assert!(!d.layer(h).unwrap().mask_enabled);
    let m = d.mask(named(d, "Inverted")).unwrap();
    assert_eq!((m.value(0, 0), m.value(1, 0)), (255, 55));
    let m = d.mask(named(d, "Dense")).unwrap();
    // Half density: a fully hidden pixel only hides about half.
    assert!((126..=130).contains(&m.value(0, 0)), "{}", m.value(0, 0));
}

#[test]
fn clipping_blend_ranges_fill_opacity_tags_and_unicode_names() {
    let mut p = Psd::new(8, 8, 8);
    p.layers
        .push(Layer::solid("Base", (0, 0, 8, 8), [9, 9, 9, 255], 1));
    let mut up = Layer::solid("ascii", (0, 0, 4, 4), [200, 0, 0, 255], 1);
    up.clipping = 1;
    up.ranges = vec![
        10, 20, 200, 250, // this layer
        0, 0, 255, 255, // underlying
        0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
        255, 0, 0, 255, 255, 0, 0, 255, 255,
    ];
    let mut name = Vec::new();
    be32(&mut name, 3);
    for u in "Ünï".encode_utf16() {
        be16(&mut name, u);
    }
    up = up
        .block(b"luni", name)
        .block(b"iOpa", vec![128])
        .block(b"lclr", vec![0, 4, 0, 0, 0, 0, 0, 0]);
    p.layers.push(up);
    let i = imp(&p);
    let d = &i.doc;
    let id = named(d, "Ünï");
    let l = d.layer(id).unwrap();
    assert!(l.clipped);
    assert!((l.fill_opacity - 128.0 / 255.0).abs() < 1e-6);
    assert_eq!(l.tag, 4);
    assert_eq!(l.blend_if.unwrap().this, [10.0, 20.0, 200.0, 250.0]);
    assert!(!d.layer(named(d, "Base")).unwrap().clipped);
}

#[test]
fn adjustment_layers_with_a_counterpart_are_mapped_and_the_rest_reported() {
    use super::adj;
    let mut p = Psd::new(8, 8, 8);
    p.layers
        .push(Layer::solid("Base", (0, 0, 8, 8), [100, 100, 100, 255], 1));
    let levels = Adjustment::Levels {
        in_black: 0.1,
        in_white: 0.9,
        gamma: 1.4,
        out_black: 0.0,
        out_white: 1.0,
    };
    let (k, data) = adj::write(&levels).unwrap();
    p.layers.push(Layer::empty("Lv").block(&k, data));
    let (k, data) = adj::write(&Adjustment::Invert).unwrap();
    let mut inv = Layer::empty("Inv").block(&k, data);
    inv.mask = Some(Mask {
        rect: (0, 0, 8, 8),
        default: 255,
        flags: 0,
        values: vec![77; 64],
        density: None,
    });
    p.layers.push(inv);
    p.layers
        .push(Layer::empty("Sel").block(b"selc", vec![0; 12]));
    // A hand-written brightness/contrast block: brightness 75, contrast -50.
    let mut brit = Vec::new();
    be16(&mut brit, 75);
    be16(&mut brit, (-50i16) as u16);
    be16(&mut brit, 127);
    brit.extend_from_slice(&[0, 0]);
    p.layers.push(Layer::empty("Bc").block(b"brit", brit));
    let i = imp(&p);
    let d = &i.doc;
    match d.adjustment(named(d, "Lv")).unwrap() {
        Adjustment::Levels {
            in_black, gamma, ..
        } => {
            assert!((in_black - 0.1).abs() < 0.01 && (gamma - 1.4).abs() < 0.01);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        d.layer(named(d, "Inv")).unwrap().kind,
        LayerKind::Adjustment
    );
    assert_eq!(d.mask(named(d, "Inv")).unwrap().value(3, 3), 77);
    match d.adjustment(named(d, "Bc")).unwrap() {
        Adjustment::BrightnessContrast {
            brightness,
            contrast,
        } => {
            assert!((brightness - 0.5).abs() < 1e-6 && (contrast + 0.5).abs() < 1e-6);
        }
        other => panic!("{other:?}"),
    }
    assert!(
        d.walk()
            .iter()
            .all(|id| d.layer(*id).unwrap().name != "Sel")
    );
    assert!(has_note(&i, "Selective Color"));
}

#[test]
fn layer_effects_of_a_layer_become_style_slots() {
    use super::desc::build as b;
    let mut d = Vec::new();
    d.extend_from_slice(&0u32.to_be_bytes());
    d.extend_from_slice(&16u32.to_be_bytes());
    b::head(&mut d, "null", 2);
    b::boolean(&mut d, "masterFXSwitch", true);
    b::object(&mut d, "OrGl", "OrGl", 4);
    b::boolean(&mut d, "enab", true);
    b::colour(&mut d, "Clr ", [255.0, 255.0, 0.0]);
    b::unit(&mut d, "Opct", b"#Prc", 60.0);
    b::unit(&mut d, "blur", b"#Pxl", 20.0);
    let mut p = Psd::new(16, 16, 8);
    p.layers
        .push(Layer::solid("Glow", (4, 4, 8, 8), [255, 255, 255, 255], 1).block(b"lfx2", d));
    let i = imp(&p);
    let fx = i.doc.effects(named(&i.doc, "Glow")).expect("effects");
    let g = fx.outer_glow.expect("glow");
    assert_eq!(g.color, [1.0, 1.0, 0.0]);
    assert!((g.opacity - 0.6).abs() < 1e-6 && (g.size - 10.0).abs() < 1e-6);
}

#[test]
fn sixteen_and_thirty_two_bit_files_keep_their_depth_in_every_compression() {
    for depth in [16u16, 32] {
        for compression in 0..=3u16 {
            for in_lr in [false, true] {
                let mut p = Psd::new(5, 3, depth);
                p.in_lr_block = in_lr;
                let bps = p.bps();
                let mut l = Layer::empty("L");
                l.rect = (0, 0, 3, 5);
                l.compression = compression;
                for (id, mul) in [(0i16, 1u32), (1, 2), (2, 3), (-1, 0)] {
                    let mut plane = Vec::new();
                    for i in 0..15u32 {
                        if depth == 16 {
                            let v = if id == -1 {
                                65535
                            } else {
                                (i * 4001 * mul + 77) % 65536
                            };
                            plane.extend_from_slice(&(v as u16).to_be_bytes());
                        } else {
                            let v = if id == -1 {
                                1.0
                            } else {
                                (i as f32 * 0.37 * mul as f32) - 0.5
                            };
                            plane.extend_from_slice(&v.to_be_bytes());
                        }
                    }
                    assert_eq!(plane.len(), 15 * bps);
                    l.channels.push((id, plane));
                }
                p.layers.push(l);
                let i = imp(&p);
                let d = &i.doc;
                let img = d.pixels(named(d, "L")).unwrap();
                if depth == 16 {
                    assert_eq!(d.depth(), Depth::U16);
                    for n in 0..15u32 {
                        let (x, y) = (n % 5, n / 5);
                        let px = img.pixel16(x, y);
                        for (k, mul) in [(0usize, 1u32), (1, 2), (2, 3)] {
                            assert_eq!(
                                u32::from(px[k]),
                                (n * 4001 * mul + 77) % 65536,
                                "depth {depth} compression {compression} lr {in_lr} px {n} ch {k}"
                            );
                        }
                    }
                } else {
                    assert_eq!(d.depth(), Depth::F32);
                    for n in 0..15u32 {
                        let (x, y) = (n % 5, n / 5);
                        let px = img.pixel_f32(x, y);
                        for (k, mul) in [(0usize, 1.0f32), (1, 2.0), (2, 3.0)] {
                            let want = n as f32 * 0.37 * mul - 0.5;
                            assert!(
                                (px[k] - want).abs() < 1e-5,
                                "compression {compression} lr {in_lr} px {n}: {} vs {want}",
                                px[k]
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn eight_bit_zip_and_prediction_channels_decode() {
    for compression in [2u16, 3] {
        let mut p = Psd::new(7, 4, 8);
        let mut l = Layer::empty("Z");
        l.rect = (0, 0, 4, 7);
        l.compression = compression;
        for (id, mul) in [(0i16, 3u32), (1, 5), (2, 7), (-1, 0)] {
            let plane: Vec<u8> = (0..28u32)
                .map(|i| if id == -1 { 255 } else { (i * mul + 9) as u8 })
                .collect();
            l.channels.push((id, plane));
        }
        p.layers.push(l);
        let i = imp(&p);
        let img = i.doc.pixels(named(&i.doc, "Z")).unwrap();
        for n in 0..28u32 {
            assert_eq!(
                img.pixel(n % 7, n / 7)[..3],
                [(n * 3 + 9) as u8, (n * 5 + 9) as u8, (n * 7 + 9) as u8]
            );
        }
    }
}

#[test]
fn colour_modes_are_converted_to_rgb() {
    // CMYK without a profile: simple formula, inverted storage.
    let mut p = Psd::new(2, 1, 8);
    p.mode = 4;
    let mut l = Layer::empty("C");
    l.rect = (0, 0, 1, 2);
    // Pixel 0: pure cyan ink; pixel 1: no ink at all.
    l.channels = vec![
        (0, vec![0, 255]),
        (1, vec![255, 255]),
        (2, vec![255, 255]),
        (3, vec![255, 255]),
        (-1, vec![255, 255]),
    ];
    p.layers.push(l);
    let i = imp(&p);
    let img = i.doc.pixels(named(&i.doc, "C")).unwrap();
    assert_eq!(img.pixel(0, 0), [0, 255, 255, 255]);
    assert_eq!(img.pixel(1, 0), [255, 255, 255, 255]);
    assert!(has_note(&i, "simple formula"));

    // The same with a CMYK profile (an idealised test profile): close to the same colours.
    let icc = include_bytes!("../../../nvp-color/tests/fixtures/naive-cmyk.icc");
    let mut p2 = Psd::new(2, 1, 8);
    p2.mode = 4;
    p2.resource(1039, icc);
    let mut l = Layer::empty("C");
    l.rect = (0, 0, 1, 2);
    l.channels = vec![
        (0, vec![0, 255]),
        (1, vec![255, 255]),
        (2, vec![255, 255]),
        (3, vec![255, 255]),
        (-1, vec![255, 255]),
    ];
    p2.layers.push(l);
    let i2 = imp(&p2);
    assert!(has_note(&i2, "converted from"));
    let img = i2.doc.pixels(named(&i2.doc, "C")).unwrap();
    let px = img.pixel(0, 0);
    assert!(px[0] < 40 && px[1] > 215 && px[2] > 215, "{px:?}");
    let px = img.pixel(1, 0);
    assert!(px[0] > 235 && px[1] > 235 && px[2] > 235, "{px:?}");

    // Greyscale, 8 and 16 bits.
    for depth in [8u16, 16] {
        let mut g = Psd::new(2, 1, depth);
        g.mode = 1;
        let mut l = Layer::empty("G");
        l.rect = (0, 0, 1, 2);
        let v = |x: u16| {
            if depth == 8 {
                vec![x as u8]
            } else {
                (x * 257).to_be_bytes().to_vec()
            }
        };
        l.channels = vec![
            (0, [v(100), v(200)].concat()),
            (-1, [v(255), v(255)].concat()),
        ];
        g.layers.push(l);
        let i = imp(&g);
        let img = i.doc.pixels(named(&i.doc, "G")).unwrap();
        if depth == 8 {
            assert_eq!(img.pixel(0, 0), [100, 100, 100, 255]);
        } else {
            assert_eq!(img.pixel16(1, 0), [200 * 257, 200 * 257, 200 * 257, 65535]);
        }
    }

    // Indexed colour: a palette, one merged channel, one transparent index.
    let mut ix = Psd::new(3, 1, 8);
    ix.mode = 2;
    ix.merged_channels = 1;
    let mut pal = vec![0u8; 768];
    pal[1] = 255; // index 1: red
    pal[256 + 2] = 255; // index 2: green
    ix.colour_data = pal;
    ix.resource(1047, &[0, 2]);
    ix.merged = Some(vec![vec![0, 1, 2]]);
    let i = imp(&ix);
    let img = i.doc.pixels(i.doc.roots()[0]).unwrap();
    assert_eq!(img.pixel(0, 0), [0, 0, 0, 255]);
    assert_eq!(img.pixel(1, 0), [255, 0, 0, 255]);
    assert_eq!(img.pixel(2, 0)[3], 0, "the transparent index");

    // Bitmap: one bit per pixel, 1 = black.
    let mut bm = Psd::new(8, 2, 1);
    bm.mode = 0;
    bm.merged_channels = 1;
    bm.merged = Some(vec![vec![0b1000_0000, 0b0100_0000]]);
    let i = imp(&bm);
    let img = i.doc.pixels(i.doc.roots()[0]).unwrap();
    assert_eq!(img.pixel(0, 0), [0, 0, 0, 255]);
    assert_eq!(img.pixel(1, 0), [255, 255, 255, 255]);
    assert_eq!(img.pixel(1, 1), [0, 0, 0, 255]);
}

#[test]
fn a_file_without_layers_uses_the_merged_image_and_the_resolution() {
    for compression in [0u16, 1] {
        let mut p = Psd::new(3, 2, 8);
        p.merged_compression = compression;
        p.merged = Some(vec![
            vec![10, 20, 30, 40, 50, 60],
            vec![1, 2, 3, 4, 5, 6],
            vec![200; 6],
        ]);
        let mut res = Vec::new();
        be32(&mut res, 300 << 16);
        be16(&mut res, 1);
        be16(&mut res, 1);
        be32(&mut res, 300 << 16);
        be16(&mut res, 1);
        be16(&mut res, 1);
        p.resource(1005, &res);
        let i = imp(&p);
        assert!((i.doc.dpi - 300.0).abs() < 1e-9);
        let img = i.doc.pixels(i.doc.roots()[0]).unwrap();
        assert_eq!(img.pixel(1, 1), [50, 5, 200, 255]);
    }
}

#[test]
fn text_smart_object_and_fill_layers_arrive_as_pictures_with_notes() {
    let mut p = Psd::new(8, 8, 8);
    p.layers
        .push(Layer::solid("T", (0, 0, 2, 2), [0, 0, 0, 255], 1).block(b"TySh", vec![0; 8]));
    p.layers
        .push(Layer::solid("S", (0, 0, 2, 2), [0, 0, 0, 255], 1).block(b"SoLd", vec![0; 8]));
    p.layers
        .push(Layer::solid("F", (0, 0, 8, 8), [0, 0, 0, 255], 1).block(b"SoCo", vec![0; 8]));
    let v = Layer::solid("V", (0, 0, 8, 8), [0, 0, 0, 255], 1).block(b"vmsk", vec![0; 8]);
    p.layers.push(v);
    let i = imp(&p);
    assert!(has_note(&i, "text layer"));
    assert!(has_note(&i, "smart object"));
    assert!(has_note(&i, "fill or shape"));
    assert!(has_note(&i, "vector mask"), "{:?}", i.warnings);
    assert_eq!(i.doc.walk().len(), 4);
}

#[test]
fn hostile_sizes_and_data_are_refused_not_followed() {
    // A canvas that is too big, and a header that is cut off.
    let mut big = Psd::new(8, 8, 8).build();
    big[14..18].copy_from_slice(&40_000u32.to_be_bytes());
    assert!(import_bytes(&big, "x").is_err());
    let mut many = Psd::new(8, 8, 8).build();
    many[18..22].copy_from_slice(&20_000u32.to_be_bytes());
    many[14..18].copy_from_slice(&20_000u32.to_be_bytes());
    assert!(import_bytes(&many, "x").is_err(), "400 megapixels");
    assert!(import_bytes(&big[..10], "x").is_err());
    // A large PSB is named as such.
    let mut psb = Psd::new(8, 8, 8).build();
    psb[4..6].copy_from_slice(&2u16.to_be_bytes());
    assert!(
        import_bytes(&psb, "x")
            .err()
            .expect("refused")
            .to_string()
            .contains("psb")
    );

    // A layer that claims 30000 x 30000 pixels but has almost no data.
    let mut p = Psd::new(16, 16, 8);
    let mut l = Layer::empty("huge");
    l.rect = (0, 0, 30_000, 30_000);
    l.compression = 0;
    l.channels = vec![(0, vec![1; 4]), (1, vec![1; 4]), (2, vec![1; 4])];
    p.layers.push(l);
    let i = imp(&p);
    assert!(has_note(&i, "could not be decoded") || has_note(&i, "too much"));

    // A rectangle 2^31 - 1 pixels wide and high in a 32-bit file: its byte count does not fit
    // 64 bits, which must be noticed (saturating), never wrap round or panic.
    let mut p = Psd::new(16, 16, 32);
    let mut l = Layer::empty("endless");
    l.rect = (0, 0, i32::MAX, i32::MAX);
    l.compression = 0;
    l.channels = vec![
        (0, vec![1; 4]),
        (1, vec![1; 4]),
        (2, vec![1; 4]),
        (-1, vec![1; 4]),
    ];
    l.mask = Some(Mask {
        rect: (0, 0, i32::MAX, i32::MAX),
        default: 0,
        flags: 0,
        values: vec![1; 4],
        density: None,
    });
    p.layers.push(l);
    let i = imp(&p);
    assert!(has_note(&i, "too much"), "{:?}", i.warnings);

    // The same channel given twice: only the first copy is decoded and used.
    let mut p = Psd::new(2, 2, 8);
    let mut l = Layer::solid("twice", (0, 0, 2, 2), [10, 20, 30, 255], 1);
    l.channels.push((0, vec![200; 4]));
    p.layers.push(l);
    let i = imp(&p);
    let id = named(&i.doc, "twice");
    let px = i.doc.pixels(id).unwrap().pixel(0, 0);
    assert_eq!(px[0], 10, "the first red plane wins");

    // A layer count bomb: the layers are dropped, the merged image is used.
    let mut p = Psd::new(4, 4, 8);
    p.layers
        .push(Layer::solid("a", (0, 0, 1, 1), [1, 1, 1, 255], 1));
    let mut bytes = p.build();
    // The layer count sits after the header (26), the colour data length (4), the resources
    // length (4), the layer section length (4) and the layer info length (4).
    let count_at = 26 + 4 + 4 + 4 + 4;
    bytes[count_at..count_at + 2].copy_from_slice(&30_000i16.to_be_bytes());
    let i = import_bytes(&bytes, "x").expect("falls back to the merged image");
    assert!(has_note(&i, "limit"), "{:?}", i.warnings);

    // An RLE row that decodes to more than the row, and counts that run off the data.
    let mut p = Psd::new(4, 1, 8);
    let mut l = Layer::empty("rle");
    l.rect = (0, 0, 1, 4);
    l.channels = vec![(0, vec![1; 4]), (1, vec![1; 4]), (2, vec![1; 4])];
    p.layers.push(l);
    let mut bytes = p.build();
    // Overwrite every byte in turn with 0xFF: counts and lengths become absurd.
    for i in 0..bytes.len().saturating_sub(1) {
        let saved = bytes[i];
        bytes[i] = 0xFF;
        let _ = import_bytes(&bytes, "x");
        bytes[i] = saved;
    }

    // A ZIP stream that inflates to far more than the channel can hold.
    let mut p = Psd::new(4, 4, 8);
    let mut l = Layer::empty("zip");
    l.rect = (0, 0, 4, 4);
    l.compression = 2;
    l.channels = vec![(0, vec![0; 16]), (1, vec![0; 16]), (2, vec![0; 16])];
    p.layers.push(l);
    let good = p.build();
    let _ = import_bytes(&good, "x").expect("fine");
    let mut bytes = good;
    for i in 0..bytes.len() {
        let saved = bytes[i];
        bytes[i] ^= 0x55;
        let _ = import_bytes(&bytes, "x");
        bytes[i] = saved;
    }
}

#[test]
fn damaged_rich_files_never_panic() {
    use super::adj;
    let mut p = Psd::new(12, 10, 8);
    let (k, d) = adj::write(&Adjustment::Posterize { levels: 4 }).unwrap();
    p.layers.push(Layer::empty("</Layer group>").section(3));
    let mut m = Layer::solid("m", (1, 1, 9, 9), [5, 6, 7, 200], 1).block(b"lclr", vec![0; 8]);
    m.mask = Some(Mask {
        rect: (0, 0, 10, 12),
        default: 255,
        flags: 0,
        values: (0..120).map(|i| i as u8).collect(),
        density: Some(100),
    });
    p.layers.push(m);
    p.layers.push(Layer::empty("adj").block(&k, d));
    p.layers.push(Layer::empty("g").section(1));
    let good = p.build();
    assert!(import_bytes(&good, "x").is_ok());
    // Bit flips and truncations with a fixed seed.
    let mut seed = 0x1234_5678_u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for _ in 0..400 {
        let mut b = good.clone();
        for _ in 0..1 + next() % 4 {
            let at = next() as usize % b.len();
            b[at] ^= 1 << (next() % 8);
        }
        let _ = import_bytes(&b, "x");
    }
    for cut in 0..good.len() {
        let _ = import_bytes(&good[..cut], "x");
    }
    let _ = Filter::default_for("bloom");
}
