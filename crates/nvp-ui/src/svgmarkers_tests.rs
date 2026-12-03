//! SVG marker shapes and text paths through the whole program: marker shapes as arrowheads and text on a path, opened
//! with File > Open and compared with resvg's own render of the same file.

use crate::app::Ui;

fn fresh() -> Ui {
    let mut ui = Ui::new();
    ui.saved_revision = ui.doc.revision();
    ui
}

/// A Ui with the bundled test font (DejaVu Sans) as its only font.
fn with_fonts() -> Ui {
    let mut ui = fresh();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    ui
}

/// Opens `text` through File > Open and returns the share of pixels (0..1) whose colour differs
/// from resvg's render by more than `threshold` codes (both over white), and the program.
fn compare(mut ui: Ui, name: &str, text: &str, threshold: i32) -> (f32, Ui) {
    let path =
        std::env::temp_dir().join(format!("nvp-svgmarkers-{}-{name}.svg", std::process::id()));
    std::fs::write(&path, text).expect("write");
    ui.open_any(&path).expect("open");
    let reference = nvp_io::svg::rasterize(&path, None).expect("reference");
    std::fs::remove_file(&path).ok();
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
    (bad as f32 / composite.len() as f32, ui)
}

/// Whether resvg (system fonts) can draw DejaVu Sans, which the text comparison needs.
fn system_has_dejavu() -> bool {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><text x="2" y="30" font-family="DejaVu Sans" font-size="30">H</text></svg>"#;
    let path = std::env::temp_dir().join(format!("nvp-svgmarkers-dv-{}.svg", std::process::id()));
    std::fs::write(&path, svg).expect("write");
    let ok = nvp_io::svg::rasterize(&path, None).is_ok_and(|i| i.data.chunks(4).any(|p| p[3] > 0));
    std::fs::remove_file(&path).ok();
    ok
}

#[test]
fn dot_square_diamond_and_open_markers_become_arrowheads_close_to_resvg() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="220">
      <defs>
        <marker id="dot" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="3" markerHeight="3"><circle cx="5" cy="5" r="5" fill="context-stroke"/></marker>
        <marker id="box" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="3" markerHeight="3" orient="auto"><rect width="10" height="10" fill="context-stroke"/></marker>
        <marker id="dia" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="4" markerHeight="4" orient="auto"><polygon points="0,5 5,0 10,5 5,10" fill="context-stroke"/></marker>
        <marker id="vee" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><polyline points="1,1 9,5 1,9" fill="none" stroke="context-stroke" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/></marker>
      </defs>
      <path d="M40 30 L260 30" stroke="#203080" stroke-width="6" marker-start="url(#dot)" marker-end="url(#dot)"/>
      <path d="M40 80 L260 80" stroke="#208030" stroke-width="6" marker-end="url(#box)"/>
      <line x1="40" y1="120" x2="260" y2="150" stroke="#802030" stroke-width="5" marker-end="url(#dia)"/>
      <path d="M40 190 L260 190" stroke="#000" stroke-width="4" marker-start="url(#vee)" marker-end="url(#vee)"/>
    </svg>"##;
    let (bad, ui) = compare(fresh(), "markers", svg, 40);
    let shapes: Vec<_> = ui
        .doc
        .walk()
        .into_iter()
        .filter_map(|id| ui.doc.vector(id))
        .collect();
    assert_eq!(shapes.len(), 4, "four lines: {:?}", ui.import_notes);
    assert!(
        shapes.iter().all(|v| {
            let o = &v.stroke.as_ref().unwrap().opts;
            o.arrow_end.is_some()
        }),
        "every line has its head"
    );
    eprintln!("markers: {bad} of the pixels differ");
    assert!(bad < 0.006, "{bad} of the pixels differ from resvg");
}

#[test]
fn text_on_a_path_opens_as_text_that_follows_it_close_to_resvg() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="200">
      <defs><path id="arc" d="M30 170 A170 170 0 0 1 330 170"/></defs>
      <text font-family="DejaVu Sans" font-size="26" fill="#1e3ca0"><textPath href="#arc" startOffset="50%" text-anchor="middle">Along the arc</textPath></text>
    </svg>"##;
    let (bad, ui) = compare(with_fonts(), "textpath", svg, 60);
    let texts: Vec<_> = ui
        .doc
        .walk()
        .into_iter()
        .filter_map(|id| ui.doc.text(id))
        .collect();
    assert_eq!(texts.len(), 1, "{:?}", ui.import_notes);
    let spec = texts[0].path.as_ref().expect("the text follows a path");
    assert_eq!(spec.align, nvp_core::PathAlign::Centre);
    assert!((spec.start - 0.5).abs() < 0.01, "{}", spec.start);
    if system_has_dejavu() {
        eprintln!("text on a path: {bad} of the pixels differ");
        assert!(bad < 0.01, "{bad} of the pixels differ from resvg");
    } else {
        eprintln!("DejaVu Sans is not installed: the resvg comparison is skipped");
    }
}
