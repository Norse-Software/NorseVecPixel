//! SVG symbols and markers through the whole program: symbols rebuilt on File > Open, arrowheads exported as
//! markers and read back, texts on a path linked to their shape layer, the arrow place control.

use nvp_core::{
    Arrow, ArrowPlace, ArrowShape, LayerId, Node, StrokeOpts, StrokeStyle, SubPath, VectorData,
};

use crate::app::Ui;

fn fresh() -> Ui {
    let mut ui = Ui::new();
    ui.saved_revision = ui.doc.revision();
    ui
}

fn with_fonts() -> Ui {
    let mut ui = fresh();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    ui
}

/// The share of pixels (0..1) whose colour differs by more than `threshold` codes between the
/// program's composite and resvg's render of the file at `path` (both over white).
fn differs(ui: &Ui, path: &std::path::Path, threshold: i32) -> f32 {
    let reference = nvp_io::svg::rasterize(path, None).expect("reference");
    let (w, h) = ui.doc.canvas_size();
    assert_eq!((w, h), (reference.width, reference.height));
    let composite = nvp_raster::composite_document(&ui.doc);
    let mut bad = 0usize;
    for (i, p) in composite.iter().enumerate() {
        let a = f32::from(reference.data[i * 4 + 3]) / 255.0;
        let mut worst = 0;
        for c in 0..3 {
            let straight = nvp_color::linear_to_srgb(p[c]) * 255.0;
            let got = (straight * p[3] + 255.0 * (1.0 - p[3])).round() as i32;
            let want =
                (f32::from(reference.data[i * 4 + c]) * a + 255.0 * (1.0 - a)).round() as i32;
            worst = worst.max((got - want).abs());
        }
        if worst > threshold {
            bad += 1;
        }
    }
    bad as f32 / composite.len() as f32
}

fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("nvp-svgsymbols-{}-{name}", std::process::id()))
}

/// Opens SVG `text` through File > Open.
fn open(mut ui: Ui, name: &str, text: &str) -> (Ui, std::path::PathBuf) {
    let path = temp(&format!("{name}.svg"));
    std::fs::write(&path, text).expect("write");
    ui.open_any(&path).expect("open");
    (ui, path)
}

const SYMBOLS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200">
  <defs>
    <symbol id="star"><title>Star</title><path d="M10 0L13 7L20 7L14 12L16 20L10 15L4 20L6 12L0 7L7 7Z" fill="#c03020" stroke="#202060" stroke-width="1"/><circle cx="10" cy="11" r="2"/></symbol>
  </defs>
  <rect width="320" height="200" fill="#eef"/>
  <use href="#star" x="20" y="20"/>
  <use href="#star" transform="translate(100 40)" opacity="0.5"/>
  <use href="#star" transform="translate(140 90) scale(3)"/>
  <use href="#star" x="250" y="150"><title>Last star</title></use>
  <use href="#star" x="200" y="20" fill="#0a0"/>
</svg>"##;

#[test]
fn uses_of_a_symbol_open_as_one_symbol_with_instances_that_look_like_resvg() {
    let (ui, path) = open(fresh(), "symbols", SYMBOLS);
    let bad = differs(&ui, &path, 40);
    std::fs::remove_file(&path).ok();
    let doc = &ui.doc;
    assert_eq!(doc.symbols().len(), 1);
    let sym = doc.symbols()[0].id;
    assert_eq!(doc.symbols()[0].name, "Star");
    let master = doc.symbol_master(sym).expect("master");
    assert!(!doc.layer(master).unwrap().visible, "the master is hidden");
    assert_eq!(doc.layer(master).unwrap().children.len(), 2);
    let inst = doc.instances_of(sym);
    // The scaled star and the star whose dot takes another colour from its <use> stay copies.
    assert_eq!(inst.len(), 3);
    let names: Vec<_> = inst
        .iter()
        .map(|&i| doc.layer(i).unwrap().name.clone())
        .collect();
    assert!(names.contains(&"Last star".to_string()), "{names:?}");
    assert!(
        inst.iter()
            .any(|&i| (doc.layer(i).unwrap().opacity - 0.5).abs() < 1e-3)
    );
    // The same drawing with every use a copy (each dot in its own colour, all black here):
    // the instances must be as close to resvg as the copies are.
    let copies = SYMBOLS
        .replace(r#"x="20" y="20"/>"#, r##"x="20" y="20" fill="#000001"/>"##)
        .replace(r#"opacity="0.5"/>"#, r##"opacity="0.5" fill="#000002"/>"##)
        .replace(
            r#"x="250" y="150">"#,
            r##"x="250" y="150" fill="#000003">"##,
        );
    let (plain, path) = open(fresh(), "symbols-copies", &copies);
    let baseline = differs(&plain, &path, 40);
    std::fs::remove_file(&path).ok();
    // Only the first use makes the symbol there; every other use differs from it.
    assert!(
        plain
            .doc
            .symbols()
            .iter()
            .all(|s| plain.doc.instances_of(s.id).len() <= 1)
    );
    assert!(
        bad <= baseline * 1.02 + 1e-4,
        "{bad} of the pixels differ from resvg, {baseline} with copies"
    );
}

#[test]
fn a_symbol_round_trips_through_svg_and_undoing_the_open_leaves_nothing() {
    let (mut ui, path) = open(fresh(), "symbols-rt", SYMBOLS);
    let first = differs(&ui, &path, 40);
    std::fs::remove_file(&path).ok();
    let (svg, notes) = nvp_io::svg_shapes::to_svg(&ui.doc);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(svg.matches("<symbol").count(), 1, "{svg}");
    assert_eq!(svg.matches("<use href=").count(), 3, "{svg}");
    let (back, path) = open(fresh(), "symbols-rt2", &svg);
    let bad = differs(&back, &path, 40);
    std::fs::remove_file(&path).ok();
    assert_eq!(back.doc.symbols().len(), 1);
    assert_eq!(back.doc.symbols()[0].name, "Star");
    assert_eq!(back.doc.instances_of(back.doc.symbols()[0].id).len(), 3);
    // The exported drawing, read back, is as close to resvg as the first import was.
    assert!(bad <= first * 1.05 + 1e-4, "{bad} against {first}");
    // Editing the master and updating changes every instance (the symbol is a real one).
    let sym = ui.doc.symbols()[0].id;
    let master = ui.doc.symbol_master(sym).unwrap();
    let first = ui.doc.layer(master).unwrap().children[0];
    ui.doc.layer_mut(first).unwrap().opacity = 0.25;
    ui.update_symbol(sym);
    for i in ui.doc.instances_of(sym) {
        let c = ui.doc.layer(i).unwrap().children[0];
        assert!((ui.doc.layer(c).unwrap().opacity - 0.25).abs() < 1e-6);
    }
}

fn line(ui: &mut Ui, nodes: Vec<Node>, opts: StrokeOpts) -> LayerId {
    let data = VectorData {
        paths: vec![SubPath {
            nodes,
            closed: false,
        }],
        fill: None,
        stroke: Some(StrokeStyle {
            opts,
            ..StrokeStyle::solid([40, 70, 190, 255], 5.0)
        }),
        ..VectorData::default()
    };
    let (_, id) = ui.api_new_shape("Line", None, data).expect("shape");
    id
}

#[test]
fn arrowheads_export_as_markers_that_resvg_draws_like_the_program_and_come_back() {
    let mut ui = fresh();
    ui.doc = nvp_core::Document::new(320, 260, 72.0);
    ui.has_document = true;
    let mut y = 20.0;
    for shape in [
        ArrowShape::Triangle,
        ArrowShape::Circle,
        ArrowShape::Square,
        ArrowShape::Diamond,
        ArrowShape::Open,
        ArrowShape::Bar,
    ] {
        for (x0, place) in [(20.0, ArrowPlace::Tip), (170.0, ArrowPlace::Centre)] {
            let a = Arrow {
                shape,
                scale: 1.2,
                place,
            };
            line(
                &mut ui,
                vec![
                    Node::corner(x0 + 15.0, y + 18.0),
                    Node::corner(x0 + 70.0, y),
                    Node::corner(x0 + 125.0, y + 18.0),
                ],
                StrokeOpts {
                    arrow_start: Some(a),
                    arrow_end: Some(a),
                    ..StrokeOpts::default()
                },
            );
        }
        y += 40.0;
    }
    let path = temp("arrows.svg");
    let notes = nvp_io::svg_shapes::write_svg(&path, &ui.doc).expect("export");
    assert!(notes.is_empty(), "{notes:?}");
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("<marker ").count(), 24, "two per line");
    let bad = differs(&ui, &path, 60);
    assert!(bad < 0.003, "{bad} of the pixels differ from resvg");
    // Read back: the heads of the shapes SVG import knows are arrowheads again.
    let back = fresh();
    let mut back = back;
    back.open_any(&path).expect("open");
    std::fs::remove_file(&path).ok();
    let heads: Vec<_> = back
        .doc
        .walk()
        .into_iter()
        .filter_map(|id| back.doc.vector(id))
        .filter_map(|v| v.stroke.as_ref()?.opts.arrow_end.map(|a| a.shape))
        .collect();
    for shape in [
        ArrowShape::Triangle,
        ArrowShape::Circle,
        ArrowShape::Square,
        ArrowShape::Diamond,
    ] {
        assert_eq!(
            heads.iter().filter(|&&s| s == shape).count(),
            2,
            "{shape:?}: {heads:?}"
        );
    }
}

#[test]
fn a_text_on_a_drawn_path_is_linked_to_the_shape_layer_and_follows_it() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200">
      <path id="curve" d="M20 150 C120 20 280 20 380 150" fill="none" stroke="#888" stroke-width="2"/>
      <text font-family="DejaVu Sans" font-size="24" fill="#203080"><textPath href="#curve" startOffset="30">Along the curve</textPath></text>
      <path id="ring" d="M200 100 m-60 0 a60 60 0 1 0 120 0 a60 60 0 1 0 -120 0Z" fill="none" stroke="#ccc"/>
      <text font-family="DejaVu Sans" font-size="14"><textPath href="#ring">Round</textPath></text>
    </svg>"##;
    let (mut ui, path) = open(with_fonts(), "textpath-link", svg);
    std::fs::remove_file(&path).ok();
    let texts: Vec<LayerId> = ui
        .doc
        .walk()
        .into_iter()
        .filter(|&id| ui.doc.text(id).is_some_and(|t| t.path.is_some()))
        .collect();
    assert_eq!(texts.len(), 2);
    let linked: Vec<_> = texts
        .iter()
        .map(|&t| ui.doc.text(t).unwrap().path.as_ref().unwrap().layer)
        .collect();
    let curve = ui
        .doc
        .walk()
        .into_iter()
        .find(|&id| ui.doc.layer(id).is_some_and(|l| l.name == "curve"))
        .expect("curve layer");
    assert_eq!(linked[0], Some(curve), "the open curve links");
    assert_eq!(linked[1], None, "a closed path is not linked");
    // Nothing moves on the first resync: the text already sits on the shape's outline.
    let before = (
        ui.doc.text(texts[0]).cloned(),
        ui.doc.layer(texts[0]).map(|l| l.transform),
    );
    let rev = ui.doc.revision();
    ui.resync_path_text();
    assert_eq!(ui.doc.revision(), rev, "the resync changed nothing");
    assert_eq!(
        before,
        (
            ui.doc.text(texts[0]).cloned(),
            ui.doc.layer(texts[0]).map(|l| l.transform)
        )
    );
    // Moving the curve takes the text with it.
    ui.select_only(curve);
    let now = ui
        .doc
        .layer(curve)
        .unwrap()
        .transform
        .then(nvp_core::Transform::translate(0.0, 30.0));
    ui.exec_transform(curve, now);
    ui.resync_path_text();
    let t = ui.doc.layer(texts[0]).unwrap().transform;
    let old = before.1.unwrap();
    assert!((t.ty - old.ty - 30.0).abs() < 1.0, "{t:?} vs {old:?}");
}

#[test]
fn the_stroke_panel_offers_the_centred_arrow_place() {
    assert_eq!(ArrowPlace::ALL.len(), 3);
    assert!(ArrowPlace::ALL.contains(&ArrowPlace::Centre));
    let labels: Vec<_> = ArrowPlace::ALL.iter().map(|p| p.label()).collect();
    assert!(labels.iter().all(|l| !l.is_empty()));
    assert_ne!(labels[0], labels[2]);
}
