//! SVG symbols, markers and text paths: symbols rebuilt on import, arrowheads exported as markers, `<textPath>` side and
//! method.

use super::*;
use nvp_core::{
    AddVectorLayer, Arrow, ArrowPlace, ArrowShape, Command, History, MakeSymbol, Node,
    PlaceInstance, StrokeOpts, SubPath, TiledImage, Transform,
};

fn instances(items: &[SvgItem], out: &mut Vec<usize>) {
    for i in items {
        match i {
            SvgItem::Instance(inst) => out.push(inst.symbol),
            SvgItem::Group(g) => instances(&g.children, out),
            _ => {}
        }
    }
}

fn instances_of(found: &SvgShapes) -> Vec<usize> {
    let mut v = Vec::new();
    instances(&found.items, &mut v);
    v
}

const SYMBOLS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200">
  <defs>
    <symbol id="star"><title>Star</title><path d="M10 0L13 7L20 7L14 12L16 20L10 15L4 20L6 12L0 7L7 7Z" fill="#c03020"/><circle cx="10" cy="11" r="2" fill="#fff"/></symbol>
    <symbol id="plain"><rect x="0" y="0" width="10" height="10"/></symbol>
  </defs>
  <use href="#star" x="20" y="20"/>
  <use href="#star" transform="translate(100 40)" opacity="0.5"/>
  <use href="#star"/>
  <use href="#star" transform="translate(100 140) scale(2)"/>
  <use href="#star" x="150.5" y="10"/>
  <use href="#plain" x="200" y="20"/>
  <use href="#plain" x="220" y="20" fill="#08f"/>
</svg>"##;

#[test]
fn uses_of_a_symbol_become_instances_of_one_symbol_and_differing_uses_stay_copies() {
    let found = import_shapes_from_bytes(SYMBOLS.as_bytes()).unwrap();
    assert_eq!(found.symbols.len(), 2, "{:?}", found.notes);
    let star = &found.symbols[0];
    assert_eq!(star.name, "Star");
    assert_eq!(star.items.len(), 2, "the symbol's two shapes");
    assert_eq!(star.origin, (-1.0, -1.0), "box with a pixel of room");
    let uses = instances_of(&found);
    // Three stars and the first plain square; the scaled star, the star between pixels and the
    // blue square (another look) stay copies.
    assert_eq!(uses, vec![0, 0, 0, 1], "{:?}", found.notes);
    assert!(
        found
            .notes
            .iter()
            .any(|n| n.starts_with("2 uses of symbols")),
        "{:?}",
        found.notes
    );
    let SvgItem::Instance(second) = &found.items[1] else {
        panic!("second item is an instance");
    };
    assert!((second.opacity - 0.5).abs() < 1e-6);
    // A whole-pixel move: the content was moved by the box origin.
    assert_eq!(second.to_page, [1.0, 0.0, 0.0, 1.0, 99.0, 39.0]);
    let SvgItem::Instance(third) = &found.items[2] else {
        panic!("third item is an instance");
    };
    assert_eq!(third.to_page, [1.0, 0.0, 0.0, 1.0, -1.0, -1.0]);
    // The copies are the same drawing on the page.
    assert_eq!(found.shapes().len(), 12);
    let stats = found.stats();
    assert_eq!(stats.instances, 4);
}

#[test]
fn symbols_that_cannot_be_kept_stay_copies_and_nested_uses_inside_a_symbol_are_copies() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
      <defs>
        <filter id="b"><feGaussianBlur stdDeviation="2"/></filter>
        <symbol id="dot"><circle cx="5" cy="5" r="5"/></symbol>
        <symbol id="two"><use href="#dot"/><use href="#dot" x="12"/></symbol>
        <symbol id="soft"><circle cx="5" cy="5" r="5" filter="url(#b)"/></symbol>
        <symbol id="clipped" viewBox="0 0 10 10" overflow="hidden"><circle cx="5" cy="5" r="8"/></symbol>
      </defs>
      <use href="#two" x="10" y="10"/>
      <use href="#two" x="10" y="40"/>
      <use href="#soft" x="60" y="10"/>
      <use href="#clipped" x="100" y="10" width="10" height="10"/>
      <use href="#dot" x="150" y="10" filter="url(#b)"/>
    </svg>"##;
    let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
    let uses = instances_of(&found);
    // "two" is a symbol whose own uses of "dot" are copies inside it ("dot" is a symbol only
    // in the copies kept for when "two" cannot be made); the blurred, clipped and filtered
    // uses are drawn as before.
    let two = found
        .symbols
        .iter()
        .position(|s| s.name == "two")
        .unwrap_or_else(|| {
            panic!(
                "two: {:?} {:?}",
                found.symbols.iter().map(|s| &s.name).collect::<Vec<_>>(),
                found.notes
            )
        });
    assert!(
        found
            .symbols
            .iter()
            .all(|s| s.name == "two" || s.name == "dot")
    );
    assert_eq!(uses, vec![two, two], "{:?}", found.notes);
    assert!(
        found.symbols[two].items.iter().all(local_ok),
        "nothing drawn as pixels"
    );
    assert!(
        found.symbols[two]
            .items
            .iter()
            .all(|i| !matches!(i, SvgItem::Instance(_))),
        "no instance inside a symbol"
    );
}

#[test]
fn a_document_symbol_survives_export_and_import_as_one_symbol_with_its_instances() {
    let (mut doc, id) = tests::red_doc();
    let mut make = MakeSymbol::new(vec![id], "Logo");
    make.apply(&mut doc).unwrap();
    let (sid, _) = make.result().unwrap();
    for t in [
        Transform::translate(20.0, 10.0),
        Transform::translate(-40.0, 30.0),
    ] {
        PlaceInstance::new(sid, t).apply(&mut doc).unwrap();
    }
    assert_eq!(doc.instances_of(sid).len(), 3);
    let (svg, notes) = to_svg(&doc);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(svg.contains("<title>Logo</title>"), "{svg}");
    let back = import_shapes_from_bytes(svg.as_bytes()).unwrap();
    assert_eq!(back.symbols.len(), 1, "{:?}", back.notes);
    assert_eq!(back.symbols[0].name, "Logo");
    assert_eq!(instances_of(&back), vec![0, 0, 0]);
}

#[test]
fn a_use_bomb_of_symbols_is_still_refused_and_deep_symbol_chains_import_quickly() {
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><symbol id="l0"><rect width="1" height="1"/></symbol>"#,
    );
    for d in 1..=12 {
        let _ = write!(svg, r##"<symbol id="l{d}">"##);
        for k in 0..10 {
            let _ = write!(svg, r##"<use href="#l{}" x="{k}"/>"##, d - 1);
        }
        svg.push_str("</symbol>");
    }
    svg.push_str(r##"</defs><use href="#l12"/></svg>"##);
    let t = std::time::Instant::now();
    assert!(import_shapes_from_bytes(svg.as_bytes()).is_err());
    assert!(t.elapsed().as_secs_f32() < 2.0);
    // A chain 40 deep with one use per level: walking each level's content twice must not
    // double the work per level.
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><symbol id="c0"><rect width="3" height="3"/></symbol>"#,
    );
    for d in 1..=40 {
        let _ = write!(
            svg,
            r##"<symbol id="c{d}"><use href="#c{}" x="1"/></symbol>"##,
            d - 1
        );
    }
    svg.push_str(r##"</defs><use href="#c40"/><use href="#c40" y="20"/></svg>"##);
    let t = std::time::Instant::now();
    let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
    assert!(t.elapsed().as_secs_f32() < 2.0, "{:?}", t.elapsed());
    let uses = instances_of(&found);
    assert_eq!(uses.len(), 2);
    assert_eq!(uses[0], uses[1]);
    assert_eq!(found.symbols[uses[0]].name, "c40");
}

fn line_doc(nodes: Vec<Node>, opts: StrokeOpts, width: f32) -> Document {
    let data = VectorData {
        paths: vec![SubPath {
            nodes,
            closed: false,
        }],
        stroke: Some(nvp_core::StrokeStyle {
            opts,
            ..nvp_core::StrokeStyle::solid([30, 60, 200, 255], width)
        }),
        fill: None,
        ..VectorData::default()
    };
    let mut doc = Document::new(240, 120, 72.0);
    let mut history = History::new();
    history
        .execute(
            Box::new(AddVectorLayer::new(
                "Line",
                None,
                data,
                TiledImage::new(4, 4),
                Transform::IDENTITY,
            )),
            &mut doc,
        )
        .expect("add");
    doc
}

#[test]
fn arrowheads_are_markers_on_straight_ends_and_come_back_as_arrowheads() {
    let cases = [
        (ArrowShape::Triangle, ArrowPlace::Tip, ArrowPlace::Base),
        (ArrowShape::Triangle, ArrowPlace::Base, ArrowPlace::Base),
        (ArrowShape::Circle, ArrowPlace::Centre, ArrowPlace::Centre),
        (ArrowShape::Circle, ArrowPlace::Tip, ArrowPlace::Centre),
        (ArrowShape::Square, ArrowPlace::Tip, ArrowPlace::Base),
        (ArrowShape::Diamond, ArrowPlace::Centre, ArrowPlace::Centre),
        (ArrowShape::Diamond, ArrowPlace::Tip, ArrowPlace::Centre),
    ];
    for (shape, place, back_as) in cases {
        let arrow = Arrow {
            shape,
            scale: 1.25,
            place,
        };
        let doc = line_doc(
            vec![
                Node::corner(30.0, 60.0),
                Node::corner(120.0, 40.0),
                Node::corner(200.0, 70.0),
            ],
            StrokeOpts {
                arrow_start: Some(arrow),
                arrow_end: Some(arrow),
                ..StrokeOpts::default()
            },
            4.0,
        );
        let (svg, notes) = to_svg(&doc);
        assert!(notes.is_empty(), "{shape:?} {place:?}: {notes:?}");
        assert_eq!(svg.matches("<marker ").count(), 2, "{svg}");
        assert!(svg.contains("marker-start=") && svg.contains("marker-end="));
        let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
        let shapes = found.shapes();
        assert_eq!(
            shapes.len(),
            1,
            "{shape:?} {place:?}: {:?} {svg}",
            found.notes
        );
        let o = &shapes[0].data.stroke.as_ref().unwrap().opts;
        for a in [o.arrow_start, o.arrow_end] {
            let a = a.unwrap_or_else(|| panic!("{shape:?} {place:?}: {svg}"));
            assert_eq!((a.shape, a.place), (shape, back_as), "{svg}");
            assert!((a.scale - 1.25).abs() < 1e-3, "{}", a.scale);
        }
    }
}

#[test]
fn arrowheads_on_curved_ends_or_special_strokes_stay_filled_shapes_with_a_note() {
    let arrow = Some(Arrow::new(ArrowShape::Triangle));
    let curved = vec![
        Node {
            x: 30.0,
            y: 60.0,
            h_in: None,
            h_out: Some((80.0, 10.0)),
            hide_edge: false,
        },
        Node {
            x: 200.0,
            y: 60.0,
            h_in: Some((150.0, 10.0)),
            h_out: None,
            hide_edge: false,
        },
    ];
    let doc = line_doc(
        curved,
        StrokeOpts {
            arrow_end: arrow,
            ..StrokeOpts::default()
        },
        4.0,
    );
    let (svg, notes) = to_svg(&doc);
    assert!(!svg.contains("<marker"), "{svg}");
    assert!(
        notes.iter().any(|n| n.contains("not SVG markers")),
        "{notes:?}"
    );
    let doc = line_doc(
        vec![Node::corner(30.0, 60.0), Node::corner(200.0, 60.0)],
        StrokeOpts {
            arrow_end: arrow,
            profile: Some(nvp_core::WidthProfile::preset(
                nvp_core::ProfilePreset::TaperEnd,
            )),
            ..StrokeOpts::default()
        },
        4.0,
    );
    let (svg, notes) = to_svg(&doc);
    assert!(!svg.contains("<marker"), "{svg}");
    assert_eq!(notes.len(), 1, "{notes:?}");
}

fn rendered(svg: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!(
        "svg-w4-{}-{}",
        std::process::id(),
        svg.bytes().map(usize::from).sum::<usize>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("f.svg");
    std::fs::write(&file, svg).unwrap();
    let img = crate::svg::rasterize(&file, None).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    img.data
}

/// The marker export draws what the filled-shape export draws (resvg against resvg; the
/// program's own render of both is checked in nvp-ui).
#[test]
fn marker_arrowheads_draw_like_the_filled_heads_they_replace() {
    let mut failed = Vec::new();
    for shape in ArrowShape::ALL {
        for place in ArrowPlace::ALL {
            let arrow = Arrow {
                shape,
                scale: 1.5,
                place,
            };
            let opts = StrokeOpts {
                arrow_start: Some(arrow),
                arrow_end: Some(arrow),
                ..StrokeOpts::default()
            };
            let nodes = vec![
                Node::corner(40.0, 50.0),
                Node::corner(120.0, 80.0),
                Node::corner(190.0, 40.0),
            ];
            let doc = line_doc(nodes.clone(), opts.clone(), 5.0);
            let (with_markers, _) = to_svg(&doc);
            assert!(with_markers.contains("<marker"), "{shape:?}");
            // The same heads as filled polygons, from the stroke plan, instead of the markers.
            let v = doc.vector(doc.walk()[0]).unwrap();
            let plan = nvp_core::strokeopts::plan(&v.paths, v.stroke.as_ref().unwrap());
            let mut d = String::new();
            for p in &plan.arrows {
                for (i, (x, y)) in p.iter().enumerate() {
                    let _ = write!(d, "{}{x} {y}", if i == 0 { "M" } else { "L" });
                }
                d.push('Z');
            }
            let mut plain = with_markers.clone();
            for which in ["marker-start", "marker-end"] {
                let at = plain.find(&format!(" {which}=\"")).unwrap();
                let end = at + plain[at..].find(")\"").unwrap() + 2;
                plain.replace_range(at..end, "");
            }
            let close = plain.rfind("</svg>").unwrap();
            plain.insert_str(close, &format!(r##"<path d="{d}" fill="#1e3cc8"/>"##));
            let (a, b) = (rendered(&with_markers), rendered(&plain));
            let (mut sum, mut bad) = (0u64, 0usize);
            for (p, q) in a.chunks(4).zip(b.chunks(4)) {
                let diff = (0..4)
                    .map(|c| (i32::from(p[c]) - i32::from(q[c])).abs())
                    .max()
                    .unwrap_or(0);
                sum += diff as u64;
                if diff > 60 {
                    bad += 1;
                }
            }
            let mean = sum as f32 / (a.len() / 4) as f32;
            // The circle is a 14-sided polygon in the plan (0.4 px off the circle) and a true
            // circle in the marker, so its rim differs.
            let (m, n) = if shape == ArrowShape::Circle {
                (1.0, 260)
            } else {
                (0.4, 12)
            };
            if !(mean < m && bad < n) {
                failed.push(format!(
                    "{shape:?} {place:?}: mean {mean}, {bad} pixels off"
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn text_path_side_right_runs_backwards_and_stretch_stays_outlines() {
    let text = |attrs: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120">
              <defs><path id="p" d="M20 80 L280 80"/></defs>
              <text font-family="DejaVu Sans" font-size="20"><textPath href="#p" {attrs}>Hello</textPath></text>
            </svg>"##
        )
    };
    let spec = |attrs: &str| -> Option<nvp_core::TextPathSpec> {
        let found = import_shapes_from_bytes(text(attrs).as_bytes()).ok()?;
        found.items.iter().find_map(|i| match i {
            SvgItem::Text(t) => t.chunks.first()?.data.path.clone(),
            _ => None,
        })
    };
    let left = spec("").expect("text on the path");
    assert!(!left.flip);
    let right = spec(r#"side="right""#).expect("text on the path");
    assert!(right.flip, "side=right runs backwards");
    assert_eq!(left.points, right.points);
    assert!(spec(r#"spacing="exact""#).is_some_and(|s| s == left));
    assert!(spec(r#"method="stretch""#).is_none());
    let found = import_shapes_from_bytes(text(r#"method="stretch""#).as_bytes()).unwrap();
    assert!(
        found.notes.iter().any(|n| n.contains("stretched")),
        "{:?}",
        found.notes
    );
    assert!(spec(r#"side="up""#).is_none());
    // The path the text follows is named, so the program can link it to a shape layer.
    let found = import_shapes_from_bytes(text("").as_bytes()).unwrap();
    let r = found.items.iter().find_map(|i| match i {
        SvgItem::Text(t) => t.chunks.first()?.path_ref.clone(),
        _ => None,
    });
    assert_eq!(r.as_deref(), Some("p"));
}
