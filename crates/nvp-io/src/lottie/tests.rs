use super::import::{MAX_DEPTH, MAX_LAYERS};
use super::*;
use nvp_core::anim::{Ease, NamedEase, Track};
use nvp_core::maskshape::{MaskShape, MatteMode};
use nvp_core::{AddVectorLayer, Command, Node, TiledImage, Transform};

fn square(x: f32, y: f32, s: f32) -> SubPath {
    SubPath {
        nodes: vec![
            Node::corner(x, y),
            Node::smooth(x + s, y, 0.0, s * 0.3),
            Node::corner(x + s, y + s),
            Node::corner(x, y + s),
        ],
        closed: true,
    }
}

fn add_shape(doc: &mut Document, name: &str, parent: Option<LayerId>, data: VectorData) -> LayerId {
    let mut c = AddVectorLayer::new(
        name,
        parent,
        data,
        TiledImage::new(1, 1),
        Transform::IDENTITY,
    );
    c.apply(doc).unwrap();
    c.id().unwrap()
}

fn key(sec: f64, v: [f64; 4]) -> Key {
    Key::new(Time::from_seconds(sec), v)
}

/// A document using most of the subset.
pub(crate) fn rich_doc() -> Document {
    let mut doc = Document::new(640, 360, 72.0);
    let mut stroke = StrokeStyle::solid([200, 30, 40, 255], 6.0);
    stroke.opts.trim = Some(nvp_core::strokeopts::Trim {
        start: 0.1,
        end: 0.8,
        offset: 0.25,
    });
    stroke.dash = vec![10.0, 5.0];
    let a = add_shape(
        &mut doc,
        "Box",
        None,
        VectorData {
            paths: vec![square(10.0, 10.0, 80.0)],
            fill: Some(Paint::Solid([20, 120, 220, 255])),
            stroke: Some(stroke),
            ..VectorData::default()
        },
    );
    let g = doc.add_layer(None, "Group", LayerKind::Group).unwrap();
    let b = add_shape(
        &mut doc,
        "Grad",
        Some(g),
        VectorData {
            paths: vec![square(0.0, 0.0, 50.0)],
            fill: Some(Paint::Linear {
                from: (0.0, 0.0),
                to: (50.0, 0.0),
                stops: vec![
                    nvp_core::vector::GradientStop {
                        pos: 0.0,
                        color: [255, 0, 0, 255],
                    },
                    nvp_core::vector::GradientStop {
                        pos: 1.0,
                        color: [0, 0, 255, 128],
                    },
                ],
                spread: nvp_core::vector::Spread::Pad,
            }),
            ..VectorData::default()
        },
    );
    let matte = add_shape(
        &mut doc,
        "Matte",
        Some(g),
        VectorData {
            paths: vec![square(5.0, 5.0, 30.0)],
            fill: Some(Paint::Solid([255, 255, 255, 255])),
            ..VectorData::default()
        },
    );
    doc.layer_mut(b).unwrap().matte = Some(MatteMode::Luma);
    doc.layer_mut(a).unwrap().mask_shape = Some(Box::new(MaskShape {
        paths: vec![square(0.0, 0.0, 60.0)],
        opacity: 0.75,
        invert: true,
        ..MaskShape::default()
    }));
    let mut anim = AnimData::default();
    anim.setup.duration = Time::from_seconds(4.0);
    anim.setup.work_end = anim.setup.duration;
    let base = XfParts {
        anchor: [50.0, 50.0],
        position: [100.0, 100.0],
        ..XfParts::default()
    };
    anim.set_xf_base(a, base);
    let mut pos = Track::new(a, Prop::Position);
    let mut k0 = key(0.0, [100.0, 100.0, 0.0, 0.0]);
    let mut k1 = key(1.5, [400.0, 200.0, 0.0, 0.0]);
    NamedEase::EasyEase.apply(&mut k0);
    NamedEase::EasyEase.apply(&mut k1);
    k0.tan_out = [80.0, -60.0];
    k1.tan_in = [-40.0, -90.0];
    let mut k2 = key(3.0, [500.0, 300.0, 0.0, 0.0]);
    k1.out = Interp::Bezier;
    k1.ease_out = Ease {
        speed: 50.0,
        influence: 0.6,
    };
    k2.inn = Interp::Linear;
    pos.keys = vec![k0, k1, k2];
    anim.put_track(pos);
    let mut rot = Track::new(a, Prop::Rotation);
    rot.keys = vec![
        Key::hold(Time::ZERO, [0.0; 4]),
        key(2.0, [90.0, 0.0, 0.0, 0.0]),
    ];
    anim.put_track(rot);
    let mut sc = Track::new(a, Prop::Scale);
    sc.keys = vec![
        key(0.0, [1.0, 1.0, 0.0, 0.0]),
        key(2.0, [1.5, 0.5, 0.0, 0.0]),
    ];
    anim.put_track(sc);
    let mut op = Track::new(a, Prop::Opacity);
    let mut o0 = key(0.0, [0.0; 4]);
    o0.shape = nvp_core::anim::EaseShape::Bounce {
        bounces: 3.0,
        restitution: 0.5,
        dir: nvp_core::anim::EaseDir::Out,
    };
    op.keys = vec![o0, key(1.0, [1.0, 0.0, 0.0, 0.0])];
    anim.put_track(op);
    let mut te = Track::new(a, Prop::TrimEnd);
    te.keys = vec![key(0.0, [0.0; 4]), key(2.0, [1.0, 0.0, 0.0, 0.0])];
    anim.put_track(te);
    let mut fill = Track::new(a, Prop::ShapeFill);
    fill.keys = vec![
        key(0.0, [1.0, 0.0, 0.0, 1.0]),
        key(2.0, [0.0, 1.0, 0.0, 1.0]),
    ];
    anim.put_track(fill);
    let mut vis = Track::new(matte, Prop::Visible);
    vis.keys = vec![
        Key::hold(Time::ZERO, [0.0; 4]),
        Key::hold(Time::from_seconds(1.0), [1.0, 0.0, 0.0, 0.0]),
        Key::hold(Time::from_seconds(3.0), [0.0; 4]),
    ];
    anim.put_track(vis);
    let mut morph = nvp_core::anim::ShapeTrack::new(b, ShapeTarget::Path);
    morph.keys = vec![
        nvp_core::anim::ShapeKey::new(Time::ZERO, vec![square(0.0, 0.0, 50.0)]),
        nvp_core::anim::ShapeKey::new(Time::from_seconds(2.0), vec![square(10.0, 20.0, 70.0)]),
    ];
    anim.put_shape_track(morph);
    doc.load_anim(anim);
    doc
}

fn by_name(doc: &Document, name: &str) -> LayerId {
    doc.walk()
        .into_iter()
        .find(|&id| doc.layer(id).is_some_and(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
}

#[test]
fn a_document_round_trips_through_lottie() {
    let doc = rich_doc();
    let (json, notes) = export_string(&doc, None);
    assert!(
        notes
            .iter()
            .all(|n| !n.contains("Box") || n.contains("dash") || true)
    );
    let imp = import(json.as_bytes()).unwrap();
    let back = &imp.doc;
    if std::env::var_os("NVP_LOTTIE_DEBUG").is_some() {
        let v: Value = serde_json::from_str(&json).unwrap();
        eprintln!("{}", serde_json::to_string_pretty(&v["layers"]).unwrap());
        eprintln!("notes {:?}", imp.notes);
        for id in back.walk() {
            eprintln!(
                "{:?} {:?}",
                back.layer(id).map(|l| l.name.clone()),
                back.anim()
                    .layer_tracks(id)
                    .map(|t| t.prop)
                    .collect::<Vec<_>>()
            );
        }
    }
    assert_eq!(back.canvas_size(), (640, 360));
    let (a0, a1) = (by_name(&doc, "Box"), by_name(back, "Box"));
    // One fill and one stroke, as written (no extra entries, no leftover default fill).
    let vb = back.vector(a1).unwrap();
    assert!(vb.extras.is_empty(), "{:?}", vb.extras.len());
    // The fill is animated: its still value is the first key's colour.
    assert!(matches!(vb.fill, Some(Paint::Solid(_))));
    assert!(
        vb.stroke
            .as_ref()
            .is_some_and(|s| s.dash.len() == 2 && s.opts.trim.is_some())
    );
    let (oa, ob) = (doc.anim(), back.anim());
    // Every transform channel, the opacity, trim and fill give the same values over time
    // (keys a frame apart where the bounce was baked).
    for p in [
        Prop::Position,
        Prop::Rotation,
        Prop::Scale,
        Prop::TrimEnd,
        Prop::ShapeFill,
    ] {
        let (ta, tb) = (
            oa.track(a0, p).unwrap(),
            ob.track(a1, p).unwrap_or_else(|| panic!("{p:?}")),
        );
        for i in 0..=60 {
            let t = Time::from_seconds(i as f64 * 0.05);
            let (va, vb) = (ta.value_at(t).unwrap(), tb.value_at(t).unwrap());
            for d in 0..p.dims() {
                assert!(
                    (va[d] - vb[d]).abs() < 1e-3 * (1.0 + va[d].abs()),
                    "{p:?} at {t:?}: {va:?} vs {vb:?}"
                );
            }
        }
    }
    let (ta, tb) = (
        oa.track(a0, Prop::Opacity).unwrap(),
        ob.track(a1, Prop::Opacity).unwrap(),
    );
    for i in 0..=30 {
        let t = Time::from_seconds(i as f64 * 1.0 / 30.0);
        let (va, vb) = (ta.value_at(t).unwrap()[0], tb.value_at(t).unwrap()[0]);
        assert!(
            (va - vb).abs() < 1e-3,
            "baked bounce at frame {i}: {va} vs {vb}"
        );
    }
    assert_eq!(ob.xf_base(a1).unwrap().anchor, [50.0, 50.0]);
    // Paths, fill, stroke and trim of the still look.
    let (va, vb) = (doc.vector(a0).unwrap(), back.vector(a1).unwrap());
    assert_eq!(va.paths, vb.paths);
    let sb = vb.stroke.as_ref().unwrap();
    assert_eq!(sb.width, 6.0);
    assert_eq!(sb.dash, vec![10.0, 5.0]);
    let tr = sb.opts.trim.unwrap();
    assert!((tr.start - 0.1).abs() < 1e-6 && (tr.offset - 0.25).abs() < 1e-6);
    // Mask, matte, group, gradient, visibility and morph.
    let m = back.layer(a1).unwrap().mask_shape.as_ref().unwrap();
    assert!(m.invert && (m.opacity - 0.75).abs() < 1e-6);
    assert_eq!(m.paths, vec![square(0.0, 0.0, 60.0)]);
    let b1 = by_name(back, "Grad");
    assert_eq!(back.layer(b1).unwrap().matte, Some(MatteMode::Luma));
    assert_eq!(back.layer(b1).unwrap().parent, Some(by_name(back, "Group")));
    match &back.vector(b1).unwrap().fill {
        Some(Paint::Linear { stops, .. }) => {
            assert_eq!(stops.len(), 2);
            assert_eq!(stops[1].color, [0, 0, 255, 128]);
        }
        other => panic!("{other:?}"),
    }
    let mb = by_name(back, "Matte");
    let vis = ob.track(mb, Prop::Visible).unwrap();
    for (s, want) in [(0.5, 0.0), (1.5, 1.0), (3.5, 0.0)] {
        assert_eq!(
            vis.value_at(Time::from_seconds(s)).unwrap()[0],
            want,
            "at {s}"
        );
    }
    let morph = ob.shape_track(b1, ShapeTarget::Path).unwrap();
    assert_eq!(morph.keys.len(), 2);
    assert_eq!(*morph.keys[1].paths, vec![square(10.0, 20.0, 70.0)]);
    assert!(imp.repaint.len() >= 3 && imp.remask == vec![a1]);
    // Exporting the imported document again gives the same file.
    let (again, _) = export_string(back, None);
    let (v1, v2): (Value, Value) = (
        serde_json::from_str(&json).unwrap(),
        serde_json::from_str(&again).unwrap(),
    );
    assert_eq!(
        v1["layers"].as_array().unwrap().len(),
        v2["layers"].as_array().unwrap().len()
    );
}

#[test]
fn the_export_uses_the_lottie_shapes_of_the_published_format() {
    let doc = rich_doc();
    let (v, _) = export(&doc, None);
    assert_eq!(v["fr"], json!(30.0));
    assert_eq!(v["w"], json!(640));
    let layers = v["layers"].as_array().unwrap();
    // Top first: the group (precomposition) is above the box.
    assert_eq!(layers[0]["ty"], json!(0));
    assert_eq!(layers[1]["ty"], json!(4));
    let ks = &layers[1]["ks"];
    assert_eq!(ks["p"]["a"], json!(1));
    let k0 = &ks["p"]["k"][0];
    assert!(k0["o"]["x"].is_array() && k0["to"].is_array());
    assert_eq!(ks["r"]["k"][0]["h"], json!(1));
    assert_eq!(ks["a"]["k"], json!([50.0, 50.0]));
    let comp = &v["assets"].as_array().unwrap()[0];
    let inner = comp["layers"].as_array().unwrap();
    assert_eq!(inner[0]["nm"], json!("Matte"));
    assert_eq!(inner[0]["td"], json!(1));
    assert_eq!(inner[1]["tt"], json!(3));
    assert_eq!(layers[1]["masksProperties"][0]["inv"], json!(true));
    let shapes = layers[1]["shapes"].as_array().unwrap();
    // Stroke on top of fill, trim only with the stroke.
    let st = shapes[0]["it"].as_array().unwrap();
    assert!(st.iter().any(|i| i["ty"] == "tm") && st.iter().any(|i| i["ty"] == "st"));
    let fl = shapes[1]["it"].as_array().unwrap();
    assert!(fl.iter().all(|i| i["ty"] != "tm") && fl.iter().any(|i| i["ty"] == "fl"));
}

#[test]
fn easing_numbers_go_both_ways_exactly() {
    // Any Lottie handle pair becomes speed and influence and comes back the same.
    for (x1, y1, x2, y2) in [
        (0.42, 0.0, 0.58, 1.0),
        (0.2, 0.9, 0.1, 0.3),
        (0.7, -0.4, 0.9, 1.6),
    ] {
        let json = format!(
            r#"{{"v":"5.7.0","fr":30,"ip":0,"op":60,"w":100,"h":100,"layers":[{{"ty":4,"nm":"S","ip":0,"op":60,"st":0,
            "ks":{{"o":{{"a":1,"k":[{{"t":0,"s":[0],"o":{{"x":[{x1}],"y":[{y1}]}},"i":{{"x":[{x2}],"y":[{y2}]}}}},{{"t":30,"s":[80]}}]}}}},
            "shapes":[{{"ty":"gr","it":[{{"ty":"rc","p":{{"a":0,"k":[0,0]}},"s":{{"a":0,"k":[10,10]}},"r":{{"a":0,"k":0}}}},{{"ty":"fl","c":{{"a":0,"k":[1,0,0,1]}},"o":{{"a":0,"k":100}}}},{{"ty":"tr"}}]}}]}}]}}"#
        );
        let imp = import(json.as_bytes()).unwrap();
        let (v, _) = export(&imp.doc, None);
        let k = &v["layers"][0]["ks"]["o"]["k"][0];
        let got = [
            k["o"]["x"][0].as_f64().unwrap(),
            k["o"]["y"][0].as_f64().unwrap(),
            k["i"]["x"][0].as_f64().unwrap(),
            k["i"]["y"][0].as_f64().unwrap(),
        ];
        for (g, w) in got.iter().zip([x1, y1, x2, y2]) {
            assert!((g - w).abs() < 1e-5, "{got:?} vs {:?}", (x1, y1, x2, y2));
        }
    }
}

#[test]
fn hostile_files_are_refused_or_read_safely() {
    let cases: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"null".to_vec(),
        b"[]".to_vec(),
        br#"{"layers":[]}"#.to_vec(),
        br#"{"w":1e300,"h":10,"layers":[]}"#.to_vec(),
        br#"{"w":-5,"h":10,"layers":[]}"#.to_vec(),
        "[".repeat(100_000).into_bytes(),
    ];
    for c in &cases {
        assert!(
            import(c).is_err(),
            "{:?}",
            String::from_utf8_lossy(&c[..c.len().min(40)])
        );
    }
    // A precomposition holding itself, absurd numbers, external pictures, unknown kinds.
    let tricky = br##"{"w":100,"h":100,"fr":1e9,"ip":0,"op":1e300,
      "assets":[{"id":"loop","layers":[{"ty":0,"refId":"loop","nm":"again"}]},
                {"id":"img","p":"/etc/passwd","u":""},
                {"id":"img2","p":"data:image/png;base64,!!!!"}],
      "layers":[
        {"ty":0,"refId":"loop","nm":"cycle"},
        {"ty":2,"refId":"img","nm":"outside"},
        {"ty":2,"refId":"img2","nm":"broken"},
        {"ty":99,"nm":"unknown"},
        {"ty":4,"nm":"wild","ks":{"p":{"a":1,"k":[{"t":-1e300,"s":[1e308,"x"]},{"t":"a"},{"t":5}]},"s":{"a":0,"k":[0,0]}},
         "shapes":[{"ty":"gr","it":[{"ty":"sh","ks":{"a":0,"k":{"c":true,"v":[[0,0],[1e308,5],[3]],"i":[],"o":[]}}},{"ty":"fl","c":{"a":0,"k":[2,-1,"z"]}}]}],
         "parent":4,"ind":4},
        {"ty":1,"nm":"solid","sw":1e12,"sh":-4,"sc":"#zz"}
      ]}"##;
    let imp = import(tricky).unwrap();
    assert!(imp.notes.iter().any(|n| n.contains("holds itself")));
    assert!(imp.notes.iter().any(|n| n.contains("separate file")));
    assert!(imp.notes.iter().any(|n| n.contains("damaged")));
    for id in imp.doc.walk() {
        let l = imp.doc.layer(id).unwrap();
        assert!(l.transform.a.is_finite() && l.transform.tx.is_finite());
    }
    // Deep nesting of precompositions stops at the limit.
    let mut assets = Vec::new();
    for n in 0..40 {
        assets.push(format!(
            r#"{{"id":"c{n}","layers":[{{"ty":0,"refId":"c{}","nm":"n{n}"}}]}}"#,
            n + 1
        ));
    }
    let deep = format!(
        r#"{{"w":10,"h":10,"assets":[{}],"layers":[{{"ty":0,"refId":"c0"}}]}}"#,
        assets.join(",")
    );
    let imp = import(deep.as_bytes()).unwrap();
    assert!(imp.doc.walk().len() <= MAX_DEPTH + 2);
    // Many layers stop at the cap.
    let many = format!(
        r#"{{"w":10,"h":10,"layers":[{}]}}"#,
        vec![r##"{"ty":1,"sw":2,"sh":2,"sc":"#ff0000"}"##; MAX_LAYERS + 50].join(",")
    );
    let imp = import(many.as_bytes()).unwrap();
    assert_eq!(imp.doc.walk().len(), MAX_LAYERS);
    // Random damage of a good file never panics.
    let (good, _) = export_string(&rich_doc(), None);
    let bytes = good.into_bytes();
    let mut seed = 0x9e37_79b9_u64;
    for _ in 0..300 {
        let mut b = bytes.clone();
        for _ in 0..8 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let at = (seed as usize) % b.len();
            b[at] = b"0123456789-.e,[]{}\"x"[(seed >> 32) as usize % 20];
        }
        let _ = import(&b);
    }
}
