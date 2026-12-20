#![allow(clippy::unwrap_used)]
//! PDF export tests. The structure is checked by reading the file's text (the object dictionaries
//! are not compressed); when `qpdf` is installed the file is also checked by it.

use nvp_core::{
    Artboard, BlendMode, Document, FillRule, FrameData, LayerKind, Node, Paint, SubPath, TextData,
    TiledImage, VectorData,
};
use nvp_pdf::{PdfOptions, pdf_bytes};
use nvp_text::FontLibrary;

fn fonts() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    lib
}

#[test]
fn a_failed_pdf_write_leaves_no_temporary_file_and_a_good_one_only_the_pdf() {
    let dir = std::env::temp_dir().join(format!("nvp-pdf-atomic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let names = |d: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let doc = Document::new(40, 30, 72.0);
    let ok = dir.join("ok.pdf");
    nvp_pdf::write_pdf(&ok, &doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(names(&dir), vec!["ok.pdf".to_string()]);
    // The target is a folder that is not empty: the final rename fails.
    let busy = dir.join("busy.pdf");
    std::fs::create_dir_all(busy.join("inside")).unwrap();
    assert!(nvp_pdf::write_pdf(&busy, &doc, &fonts(), &PdfOptions::default()).is_err());
    assert_eq!(
        names(&dir),
        vec!["busy.pdf".to_string(), "ok.pdf".to_string()]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn count(bytes: &[u8], needle: &str) -> usize {
    String::from_utf8_lossy(bytes).matches(needle).count()
}

/// A page with a background, a red rectangle shape and some text.
fn sample() -> Document {
    let mut doc = Document::new(600, 400, 72.0);
    let bg = doc.add_layer(None, "Background", LayerKind::Pixel).unwrap();
    doc.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 600, 400, [250, 250, 240, 255]);
    let shape = doc.add_layer(None, "Box", LayerKind::Pixel).unwrap();
    doc.pixels_mut(shape)
        .unwrap()
        .fill_rect(50, 50, 200, 100, [255, 0, 0, 255]);
    doc.replace_vector(
        shape,
        Some(VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(0.0, 0.0),
                    Node::corner(200.0, 0.0),
                    Node::corner(200.0, 100.0),
                    Node::corner(0.0, 100.0),
                ],
                closed: true,
            }],
            fill: Some(Paint::Solid([255, 0, 0, 255])),
            stroke: None,
            fill_rule: FillRule::NonZero,
            origin: (-50, -50),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }),
    )
    .unwrap();
    let text = doc.add_layer(None, "Hello", LayerKind::Pixel).unwrap();
    doc.pixels_mut(text)
        .unwrap()
        .fill_rect(300, 200, 100, 40, [0, 0, 0, 255]);
    doc.put_text_part(
        text,
        Some((
            FrameData::default(),
            TextData {
                text: "Hello PDF".into(),
                family: "DejaVu Sans".into(),
                size: 40.0,
                color: [0, 0, 120, 255],
                ..TextData::default()
            },
        )),
    )
    .unwrap();
    doc
}

#[test]
fn a_page_is_text_and_shapes_as_paths_and_the_background_as_a_picture() {
    let (bytes, report) = pdf_bytes(&sample(), &fonts(), &PdfOptions::default()).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(bytes.ends_with(b"%%EOF\n") || bytes.ends_with(b"%%EOF"));
    assert_eq!(report.pages, 1);
    // Only the background is a picture: the shape and the text are paths.
    assert_eq!(count(&bytes, "/Subtype /Image"), 1, "one picture");
    assert_eq!(
        count(&bytes, "/Type /Page\n") + count(&bytes, "/Type /Page "),
        1
    );
    assert!(report.notes.is_empty(), "{:?}", report.notes);
}

#[test]
fn artboards_become_pages_with_boxes_marks_and_bookmarks() {
    let mut doc = sample();
    let mut a = Artboard::new("Cover", 0, 0, 300, 400);
    a.bleed = 9;
    doc.set_artboards(vec![a, Artboard::new("Back", 300, 0, 300, 400)]);
    let opts = PdfOptions {
        bleed: true,
        crop_marks: true,
        title: "Test book".into(),
        author: "Author".into(),
        ..PdfOptions::default()
    };
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &opts).unwrap();
    assert_eq!(report.pages, 2);
    assert_eq!(count(&bytes, "/BleedBox"), 2);
    assert_eq!(count(&bytes, "/TrimBox"), 2);
    assert_eq!(count(&bytes, "/Title"), 3, "two bookmarks and the document");
    assert!(String::from_utf8_lossy(&bytes).contains("/Author"));
    // Without bookmarks there is no outline.
    let plain = PdfOptions {
        bookmarks: false,
        ..PdfOptions::default()
    };
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &plain).unwrap();
    assert_eq!(count(&bytes, "/Outlines"), 0);
}

#[test]
fn a_live_group_is_flattened_and_a_plain_one_is_taken_apart() {
    let mut doc = sample();
    let g = doc.add_layer(None, "Stack", LayerKind::Group).unwrap();
    for k in 0..2u8 {
        let l = doc.add_layer(Some(g), "frame", LayerKind::Pixel).unwrap();
        doc.pixels_mut(l)
            .unwrap()
            .fill_rect(10, 300, 80, 80, [k * 200, 40, 90, 255]);
    }
    let (_, plain) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(
        !plain.notes.iter().any(|n| n.contains("flattened")),
        "{:?}",
        plain.notes
    );
    doc.layer_mut(g).unwrap().group_mode = nvp_core::GroupMode::Mean;
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains("flattened")),
        "{:?}",
        report.notes
    );
    assert_eq!(count(&bytes, "/Subtype /Image"), 1);
}

#[test]
fn layers_that_mix_with_what_is_below_flatten_the_page_below_them() {
    let mut doc = sample();
    let glow = doc.add_layer(None, "Glow", LayerKind::Pixel).unwrap();
    doc.pixels_mut(glow)
        .unwrap()
        .fill_rect(100, 100, 200, 200, [0, 80, 255, 255]);
    doc.layer_mut(glow).unwrap().blend = BlendMode::Multiply;
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains("flattened")),
        "{:?}",
        report.notes
    );
    // Everything up to the top blending layer is one picture; the glow was the top layer.
    assert_eq!(count(&bytes, "/Subtype /Image"), 1);
    // Reduced resolution makes the flattened picture smaller.
    let low = PdfOptions {
        raster_dpi: Some(18.0),
        ..PdfOptions::default()
    };
    let (small, _) = pdf_bytes(&doc, &fonts(), &low).unwrap();
    assert!(small.len() <= bytes.len());
    assert!(
        String::from_utf8_lossy(&small).contains("/Width 150"),
        "a quarter of 600"
    );
}

#[test]
fn qpdf_accepts_the_file_when_it_is_installed() {
    let Ok(out) = std::process::Command::new("qpdf").arg("--version").output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let mut doc = sample();
    doc.set_artboards(vec![
        Artboard::new("A", 0, 0, 300, 400),
        Artboard::new("B", 300, 0, 300, 400),
    ]);
    let glow = doc.add_layer(None, "Glow", LayerKind::Pixel).unwrap();
    doc.pixels_mut(glow)
        .unwrap()
        .fill_rect(10, 10, 20, 20, [0, 80, 255, 128]);
    doc.layer_mut(glow).unwrap().blend = BlendMode::Screen;
    let opts = PdfOptions {
        bleed: true,
        crop_marks: true,
        jpeg_quality: Some(80),
        title: "t".into(),
        ..PdfOptions::default()
    };
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &opts).unwrap();
    let path = std::env::temp_dir().join(format!("nvp-pdf-test-{}.pdf", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let check = std::process::Command::new("qpdf")
        .arg("--check")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(&path).ok();
    assert!(
        check.status.success(),
        "{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let _ = TiledImage::new(1, 1);
}

#[test]
fn text_is_written_with_an_embedded_font_that_can_be_selected() {
    let (bytes, report) = pdf_bytes(&sample(), &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/Subtype /CIDFontType2"), 1);
    assert_eq!(count(&bytes, "/FontFile2"), 1);
    assert!(count(&bytes, "/ToUnicode") >= 1);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    // Only the glyphs of the text are in the file, not the whole font (DejaVu Sans is 750 kB).
    assert!(bytes.len() < 100_000, "{} bytes", bytes.len());
    let path = std::env::temp_dir().join(format!("nvp-pdf-text-{}.pdf", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    if let Ok(keep) = std::env::var("NVP_PDF_KEEP") {
        std::fs::write(keep, &bytes).unwrap();
    }
    let text = std::process::Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output();
    std::fs::remove_file(&path).ok();
    if let Ok(text) = text {
        let s = String::from_utf8_lossy(&text.stdout);
        assert!(s.contains("Hello PDF"), "{s:?}");
    }
}

#[test]
fn numbering_sections_become_page_labels() {
    let mut doc = sample();
    let mut list: Vec<Artboard> = (0..3)
        .map(|i| Artboard::new(format!("P{i}"), i * 200, 0, 200, 200))
        .collect();
    list[0].section = Some(nvp_core::PageSection {
        style: nvp_core::NumStyle::LowerRoman,
        start: 1,
    });
    list[2].section = Some(nvp_core::PageSection {
        style: nvp_core::NumStyle::Arabic,
        start: 1,
    });
    doc.set_artboards(list);
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/Type /PageLabel"), 2);
    assert_eq!(count(&bytes, "/S /r"), 1);
    assert!(count(&bytes, "/PageLabels") >= 1);
    assert_eq!(count(&bytes, "/PageLayout"), 0);
    doc.set_facing(true);
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/PageLayout /TwoPageRight"), 1);
}

#[test]
fn text_with_an_outline_stays_outlines() {
    let mut doc = sample();
    let id = doc
        .roots()
        .iter()
        .copied()
        .find(|&l| doc.text(l).is_some())
        .unwrap();
    let (frame, mut data) = doc.text_part(id).unwrap();
    data.outline = Some(nvp_core::TextOutline {
        color: [0, 0, 0, 255],
        width: 2.0,
    });
    doc.put_text_part(id, Some((frame, data))).unwrap();
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/FontFile2"), 0);
}

#[test]
fn text_on_a_path_stays_vector_outlines() {
    let mut doc = sample();
    let id = doc
        .roots()
        .iter()
        .copied()
        .find(|&l| doc.text(l).is_some())
        .unwrap();
    let (frame, mut data) = doc.text_part(id).unwrap();
    data.path = Some(nvp_core::TextPathSpec {
        points: vec![(10.0, 100.0), (100.0, 60.0), (200.0, 100.0)],
        ..nvp_core::TextPathSpec::default()
    });
    doc.put_text_part(id, Some((frame, data))).unwrap();
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    // Turned letters are paths, not embedded glyphs.
    assert_eq!(count(&bytes, "/FontFile2"), 0);
}

#[test]
fn a_table_is_vector_lines_fills_and_selectable_text() {
    let mut doc = sample();
    let before = count(
        &pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap().0,
        "/Subtype /Image",
    );
    let layer = doc.add_layer(None, "Table", LayerKind::Pixel).unwrap();
    let mut t = nvp_core::TableData::new(2, 2, 120.0, 40.0);
    for c in &mut t.cells {
        c.text.family = "DejaVu Sans".into();
        c.text.size = 20.0;
    }
    t.cell_mut(0, 0).unwrap().text.text = "Name".into();
    t.cell_mut(0, 1).unwrap().text.text = "Price".into();
    t.cell_mut(1, 0).unwrap().text.text = "Tea".into();
    t.header_rows = 1;
    t.header_fill = Some([255, 200, 0, 255]);
    doc.replace_table(layer, Some(t)).unwrap();
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(
        count(&bytes, "/Subtype /Image"),
        before,
        "the table is not a picture: {:?}",
        report.notes
    );
    let path = std::env::temp_dir().join(format!("nvp-pdf-table-{}.pdf", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    if let Ok(keep) = std::env::var("NVP_PDF_KEEP") {
        std::fs::write(keep, &bytes).unwrap();
    }
    let text = std::process::Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output();
    std::fs::remove_file(&path).ok();
    if let Ok(text) = text {
        let s = String::from_utf8_lossy(&text.stdout);
        for word in ["Name", "Price", "Tea"] {
            assert!(s.contains(word), "{word} in {s:?}");
        }
    }
}

#[test]
fn a_smart_object_is_written_as_a_picture_of_its_contents() {
    let mut doc = sample();
    let mut pic = TiledImage::new(400, 300);
    pic.fill_rect(0, 0, 400, 300, [10, 120, 40, 255]);
    let obj = nvp_core::SmartObject::from_picture("photo", pic).unwrap();
    let id = doc.add_smart_layer(None, "Photo", obj).unwrap();
    // Shown at a quarter of its size: the picture keeps its own 400 x 300 pixels.
    doc.layer_mut(id).unwrap().transform = nvp_core::Transform::scale_about(0.25, 0.25, (0.0, 0.0));
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(
        count(&bytes, "/Subtype /Image"),
        2,
        "background and smart object"
    );
    assert!(String::from_utf8_lossy(&bytes).contains("/Width 400"));
    assert!(
        report.notes.iter().any(|n| n.contains("Smart objects")),
        "{:?}",
        report.notes
    );
}

/// How many rectangles (`re` operators) the content streams of a file draw.
fn rectangle_count(bytes: &[u8]) -> usize {
    streams(bytes).matches(" re\n").count()
}

/// All inflated streams of a file, joined.
fn streams(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut at = 0;
    while let Some(i) = bytes[at..].windows(7).position(|w| w == b"stream\n") {
        let start = at + i + 7;
        let Some(len) = bytes[start..]
            .windows(10)
            .position(|w| w == b"endstream\n" || w == b"\nendstream")
        else {
            break;
        };
        if let Ok(data) = miniz_oxide::inflate::decompress_to_vec_zlib(&bytes[start..start + len]) {
            out.push_str(&String::from_utf8_lossy(&data));
        }
        at = start + len + 10;
    }
    out
}

#[test]
fn paragraph_rules_and_shading_are_vector_rectangles_behind_the_selectable_text() {
    let plain = sample();
    let (plain_bytes, _) = pdf_bytes(&plain, &fonts(), &PdfOptions::default()).unwrap();
    let mut doc = sample();
    let id = *doc.walk().last().unwrap();
    let (frame, mut data) = doc.text_part(id).unwrap();
    data.paras = vec![nvp_core::ParaFormat {
        typo: nvp_core::ParaExtra {
            shading: Some([0, 0, 255, 255]),
            rule_above: Some(nvp_core::ParaRule {
                width: 2.0,
                color: [0, 120, 0, 255],
                ..nvp_core::ParaRule::default()
            }),
            rule_below: Some(nvp_core::ParaRule {
                width: 3.0,
                color: [200, 0, 0, 255],
                ..nvp_core::ParaRule::default()
            }),
            ..nvp_core::ParaExtra::default()
        },
        ..nvp_core::ParaFormat::default()
    }];
    doc.put_text_part(id, Some((frame, data))).unwrap();
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    // Shading and two rules: three more rectangles, and the text is still embedded text.
    assert_eq!(rectangle_count(&bytes), rectangle_count(&plain_bytes) + 3);
    assert_eq!(count(&bytes, "/FontFile2"), 1);
    assert_eq!(
        count(&bytes, "/Subtype /Image"),
        count(&plain_bytes, "/Subtype /Image")
    );
}

/// A page with one open line, drawn with the given stroke options.
fn line_doc(opts: nvp_core::StrokeOpts) -> Document {
    let mut doc = Document::new(300, 200, 72.0);
    let layer = doc.add_layer(None, "Line", LayerKind::Pixel).unwrap();
    doc.pixels_mut(layer)
        .unwrap()
        .fill_rect(20, 90, 200, 20, [255, 0, 0, 255]);
    doc.replace_vector(
        layer,
        Some(VectorData {
            paths: vec![SubPath {
                nodes: vec![Node::corner(0.0, 0.0), Node::corner(200.0, 0.0)],
                closed: false,
            }],
            fill: None,
            stroke: Some(nvp_core::StrokeStyle {
                opts,
                ..nvp_core::StrokeStyle::solid([255, 0, 0, 255], 6.0)
            }),
            fill_rule: FillRule::NonZero,
            origin: (-20, -100),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }),
    )
    .unwrap();
    doc
}

#[test]
fn arrowheads_profiles_and_aligned_lines_stay_vector() {
    use nvp_core::{Arrow, ArrowShape, ProfilePreset, StrokeAlign, StrokeOpts, WidthProfile};
    let arrows = StrokeOpts {
        arrow_end: Some(Arrow::new(ArrowShape::Triangle)),
        ..StrokeOpts::default()
    };
    let (bytes, report) = pdf_bytes(&line_doc(arrows), &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/Subtype /Image"), 0, "{:?}", report.notes);
    let profile = StrokeOpts {
        profile: Some(WidthProfile::preset(ProfilePreset::Bulge)),
        ..StrokeOpts::default()
    };
    let (bytes, _) = pdf_bytes(&line_doc(profile), &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/Subtype /Image"), 0);
    let inside = StrokeOpts {
        align: StrokeAlign::Inside,
        ..StrokeOpts::default()
    };
    let (bytes, report) = pdf_bytes(&line_doc(inside), &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(
        count(&bytes, "/Subtype /Image"),
        0,
        "a clip path does the cutting: {:?}",
        report.notes
    );
    let text = streams(&bytes);
    assert!(
        text.matches("W\nn").count() >= 2,
        "no clip for the line: {text}"
    );
}

#[test]
fn extra_fills_and_strokes_are_drawn_as_vector_paths_in_order() {
    use nvp_core::{Extra, StrokeStyle};
    let mut doc = line_doc(nvp_core::StrokeOpts::default());
    let id = doc.roots()[0];
    let mut data = doc.vector(id).cloned().expect("shape");
    let before = {
        let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
        streams(&bytes).matches("\nS\n").count()
    };
    data.extras = vec![
        Extra::fill(Paint::Solid([0, 0, 255, 255])),
        Extra::stroke(StrokeStyle::solid([0, 255, 0, 255], 4.0)),
    ];
    doc.replace_vector(id, Some(data)).unwrap();
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert_eq!(count(&bytes, "/Subtype /Image"), 0, "{:?}", report.notes);
    let after = streams(&bytes).matches("\nS\n").count();
    assert!(after > before, "the extra stroke adds a stroke operator");
}

/// One page of `bytes` as RGB samples through poppler's `pdftoppm`, or `None` when it is not
/// installed.
fn render_with_poppler(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let dir = std::env::temp_dir().join(format!(
        "pdf-poppler-{}-{}",
        std::process::id(),
        bytes.len()
    ));
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join("t.pdf");
    std::fs::write(&file, bytes).ok()?;
    let out = std::process::Command::new("pdftoppm")
        .args(["-r", "72", "-singlefile", "-f", "1", "-l", "1"])
        .arg(&file)
        .arg(dir.join("t"))
        .output()
        .ok()?;
    // From here on poppler exists, so a failure is a failure of the file.
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ppm = std::fs::read(dir.join("t.ppm")).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    // "P6\nW H\n255\n" then the samples.
    let mut parts = ppm.splitn(4, |b| *b == b'\n');
    parts.next()?;
    let dims = String::from_utf8_lossy(parts.next()?).to_string();
    parts.next()?;
    let data = parts.next()?.to_vec();
    let mut it = dims.split_whitespace().map(|v| v.parse::<usize>().unwrap());
    Some((it.next()?, it.next()?, data))
}

#[test]
fn an_srgb_blended_document_looks_in_a_pdf_viewer_like_its_canvas() {
    // White page; a half-opacity black layer (native opacity), a black layer with half
    // transparent pixels (native soft mask) and a group at half opacity (flattened).
    let page = |space: nvp_core::BlendSpace| {
        let mut doc = Document::new(300, 100, 72.0);
        let mut setup = doc.colour().clone();
        setup.blend = space;
        doc.set_colour(setup);
        let bg = doc.add_layer(None, "Paper", LayerKind::Pixel).unwrap();
        doc.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 300, 100, [255, 255, 255, 255]);
        let group = doc.add_layer(None, "Faded", LayerKind::Group).unwrap();
        doc.layer_mut(group).unwrap().opacity = 0.5;
        let inside = doc.add_layer(Some(group), "Ink", LayerKind::Pixel).unwrap();
        doc.pixels_mut(inside)
            .unwrap()
            .fill_rect(200, 0, 100, 100, [0, 0, 0, 255]);
        let faded = doc.add_layer(None, "Half", LayerKind::Pixel).unwrap();
        doc.pixels_mut(faded)
            .unwrap()
            .fill_rect(0, 0, 100, 100, [0, 0, 0, 255]);
        doc.layer_mut(faded).unwrap().opacity = 0.5;
        let glass = doc.add_layer(None, "Glass", LayerKind::Pixel).unwrap();
        doc.pixels_mut(glass)
            .unwrap()
            .fill_rect(100, 0, 100, 100, [0, 0, 0, 128]);
        doc
    };
    for space in [nvp_core::BlendSpace::Srgb, nvp_core::BlendSpace::Linear] {
        let doc = page(space);
        let canvas = nvp_raster::composite_document(&doc);
        let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
        // The paper and the group are one flattened picture; the two layers above stay native
        // pictures (one with a soft mask).
        assert!(count(&bytes, "/Subtype /Image") >= 3, "{:?}", report.notes);
        let Some((w, _, px)) = render_with_poppler(&bytes) else {
            eprintln!("pdftoppm is not installed: viewer comparison skipped");
            return;
        };
        for (x, what) in [
            (50usize, "layer opacity"),
            (150, "pixel alpha"),
            (250, "group opacity"),
        ] {
            let want = f32::from(nvp_color::linear_to_rgba8(canvas[50 * 300 + x])[0]);
            let got = f32::from(px[(50 * w + x) * 3]);
            eprintln!(
                "  {space:?} {what}: viewer {got}, canvas {want} ({:?})",
                report.notes
            );
            if space.is_encoded() || what == "group opacity" {
                assert!(
                    (got - want).abs() <= 2.0,
                    "{space:?} {what}: {got} vs {want}"
                );
            } else {
                // Linear light documents: the viewer mixes native transparency on encoded
                // values (128), the canvas in linear light (188). Known, documented.
                assert!(want - got > 40.0, "{space:?} {what}: {got} vs {want}");
            }
        }
    }
}

fn shape_page(fill: Option<Paint>, stroke: Option<nvp_core::StrokeStyle>) -> Document {
    let mut doc = Document::new(200, 200, 72.0);
    let layer = doc.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
    doc.pixels_mut(layer)
        .unwrap()
        .fill_rect(0, 0, 200, 200, [1, 1, 1, 255]);
    doc.replace_vector(
        layer,
        Some(VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(0.0, 0.0),
                    Node::corner(200.0, 0.0),
                    Node::corner(200.0, 200.0),
                    Node::corner(0.0, 200.0),
                ],
                closed: true,
            }],
            fill,
            stroke,
            ..VectorData::default()
        }),
    )
    .unwrap();
    doc
}

#[test]
fn a_pattern_fill_is_a_tiling_pattern_that_a_real_viewer_repeats() {
    let mut pp = nvp_core::PatternPaint::builtin(0, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 20.0);
    pp.angle = 0.0;
    let doc = shape_page(Some(Paint::Pattern(pp)), None);
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(count(&bytes, "/PatternType 1"), 1);
    // The picture of the page itself is not used: the only image is the tile.
    assert_eq!(count(&bytes, "/Subtype /Image"), 1);
    if let Some((w, h, px)) = render_with_poppler(&bytes) {
        let at = |x: usize, y: usize| &px[(y * w + x) * 3..][..3];
        assert!(w >= 200 && h >= 200);
        let row: Vec<&[u8]> = (10..90).map(|x| at(x, 100)).collect();
        assert!(row.iter().any(|p| p[0] > 200 && p[2] < 80), "no red");
        assert!(row.iter().any(|p| p[2] > 200 && p[0] < 80), "no blue");
        // Periodic every 20 pt (allow a pixel of slack at the stripe edges).
        let same = (10..150)
            .filter(|&x| {
                let (a, b) = (at(x, 100), at(x + 20, 100));
                (0..3).all(|c| (i32::from(a[c]) - i32::from(b[c])).abs() < 90)
            })
            .count();
        assert!(same > 120, "periodic columns: {same}");
    }
}

#[test]
fn a_gradient_with_transparent_stops_stays_vector_through_a_soft_mask() {
    let paint = Paint::Linear {
        from: (0.0, 0.0),
        to: (200.0, 0.0),
        stops: vec![
            nvp_core::GradientStop {
                pos: 0.0,
                color: [255, 0, 0, 255],
            },
            nvp_core::GradientStop {
                pos: 1.0,
                color: [255, 0, 0, 0],
            },
        ],
        spread: Default::default(),
    };
    let doc = shape_page(Some(paint.clone()), None);
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(count(&bytes, "/Subtype /Image"), 0, "stays vector");
    assert!(count(&bytes, "/Luminosity") >= 1);
    assert!(count(&bytes, "/SMask") >= 1);
    if let Some((w, _, px)) = render_with_poppler(&bytes) {
        let at = |x: usize, y: usize| &px[(y * w + x) * 3..][..3];
        // Opaque red on the left, nearly the white paper on the right.
        let (l, r) = (at(5, 100), at(194, 100));
        assert!(l[0] > 200 && l[1] < 60 && l[2] < 60, "left {l:?}");
        assert!(r[1] > 200 && r[2] > 200, "right {r:?}");
        let m = at(100, 100);
        assert!(m[1] > 90 && m[1] < 190, "middle {m:?}");
    }
    // A stroke with the same paint is masked too.
    let stroked = shape_page(
        None,
        Some(nvp_core::StrokeStyle {
            paint,
            ..nvp_core::StrokeStyle::solid([0, 0, 0, 255], 30.0)
        }),
    );
    let (bytes, report) = pdf_bytes(&stroked, &fonts(), &PdfOptions::default()).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert!(count(&bytes, "/Luminosity") >= 1);
}

#[test]
fn a_pattern_needing_an_absurd_number_of_tiles_falls_back_to_a_picture_with_a_note() {
    let pp = nvp_core::PatternPaint::builtin(0, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 2.0);
    let mut doc = shape_page(Some(Paint::Pattern(pp)), None);
    let id = doc.roots()[0];
    let mut d = doc.vector(id).cloned().unwrap();
    // A shape a hundred thousand units wide with 2-unit tiles is far over the limit.
    for p in &mut d.paths {
        for n in &mut p.nodes {
            n.x *= 1000.0;
            n.y *= 1000.0;
        }
    }
    doc.replace_vector(id, Some(d)).unwrap();
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains("pattern")),
        "{:?}",
        report.notes
    );
    assert_eq!(count(&bytes, "/PatternType 1"), 0);
}

#[test]
fn a_dash_offset_is_the_phase_and_reflected_gradients_fall_back_to_a_picture_with_a_note() {
    // Dash 10 on / 6 off with an offset of 7 (and -9, which wraps to 7 in a period of 16).
    for offset in [7.0, -9.0] {
        let stroke = nvp_core::StrokeStyle {
            dash: vec![10.0, 6.0],
            opts: nvp_core::StrokeOpts {
                dash_offset: offset,
                ..Default::default()
            },
            ..nvp_core::StrokeStyle::solid([0, 0, 0, 255], 4.0)
        };
        let doc = shape_page(None, Some(stroke));
        let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
        let text = streams(&bytes);
        assert!(text.contains("[10 6] 7 d"), "dash phase 7: {text}");
    }
    let ramp = |spread| Paint::Linear {
        from: (0.0, 0.0),
        to: (50.0, 0.0),
        stops: vec![
            nvp_core::GradientStop {
                pos: 0.0,
                color: [255, 0, 0, 255],
            },
            nvp_core::GradientStop {
                pos: 1.0,
                color: [0, 0, 255, 255],
            },
        ],
        spread,
    };
    let (bytes, report) = pdf_bytes(
        &shape_page(Some(ramp(nvp_core::Spread::Pad)), None),
        &fonts(),
        &PdfOptions::default(),
    )
    .unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert!(
        count(&bytes, "/ShadingType 2") >= 1,
        "pad stays a native shading"
    );
    for spread in [nvp_core::Spread::Reflect, nvp_core::Spread::Repeat] {
        let (bytes, report) = pdf_bytes(
            &shape_page(Some(ramp(spread)), None),
            &fonts(),
            &PdfOptions::default(),
        )
        .unwrap();
        assert!(
            report.notes.iter().any(|n| n.contains("reflect or repeat")),
            "{:?}",
            report.notes
        );
        assert_eq!(count(&bytes, "/ShadingType 2"), 0);
    }
}

#[test]
fn a_hidden_edge_is_left_out_of_the_stroked_path_and_the_fill_stays_closed() {
    let stroke = nvp_core::StrokeStyle::solid([255, 0, 0, 255], 10.0);
    let mut doc = shape_page(Some(Paint::Solid([0, 0, 255, 255])), Some(stroke));
    let id = doc.roots()[0];
    let mut v = doc.vector(id).unwrap().clone();
    v.paths[0].set_edge_hidden(0, true); // the top edge
    doc.replace_vector(id, Some(v)).unwrap();
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let text = streams(&bytes);
    // The fill is the whole closed square; the line is one open run from the top-right corner
    // round to the top-left one.
    assert!(
        text.contains("0 0 m\n200 0 l\n200 200 l\n0 200 l\n0 0 l\nh\nf"),
        "{text}"
    );
    assert!(
        text.contains("200 0 m\n200 200 l\n0 200 l\n0 0 l\nS"),
        "{text}"
    );
    if let Some((w, _, px)) = render_with_poppler(&bytes) {
        let at = |x: usize, y: usize| &px[(y * w + x) * 3..][..3];
        let top = at(100, 2);
        assert!(
            top[2] > 200 && top[0] < 60,
            "no red line at the hidden edge: {top:?}"
        );
        let left = at(2, 100);
        assert!(
            left[0] > 200 && left[2] < 60,
            "the left edge has its line: {left:?}"
        );
    }
}

#[test]
fn a_dash_list_of_six_numbers_and_gradient_strokes_are_written() {
    // Up to six numbers (three dash and gap pairs) go into the dash array as they are.
    let stroke = nvp_core::StrokeStyle {
        dash: vec![8.0, 3.0, 2.0, 3.0, 1.0, 3.0],
        ..nvp_core::StrokeStyle::solid([0, 0, 0, 255], 4.0)
    };
    let (bytes, _) = pdf_bytes(
        &shape_page(None, Some(stroke)),
        &fonts(),
        &PdfOptions::default(),
    )
    .unwrap();
    let text = streams(&bytes);
    assert!(text.contains("[8 3 2 3 1 3] 0 d"), "{text}");

    // A gradient outline is a native shading (axial or radial), not a picture.
    let stops = vec![
        nvp_core::GradientStop {
            pos: 0.0,
            color: [255, 0, 0, 255],
        },
        nvp_core::GradientStop {
            pos: 1.0,
            color: [0, 0, 255, 255],
        },
    ];
    let linear = Paint::Linear {
        from: (0.0, 0.0),
        to: (50.0, 0.0),
        stops: stops.clone(),
        spread: nvp_core::Spread::Pad,
    };
    let radial = Paint::Radial {
        center: (25.0, 25.0),
        radius: 30.0,
        stops,
        spread: nvp_core::Spread::Pad,
        warp: None,
    };
    for (paint, shading) in [(linear, "/ShadingType 2"), (radial, "/ShadingType 3")] {
        let stroke = nvp_core::StrokeStyle {
            paint,
            dash: vec![6.0, 4.0],
            ..nvp_core::StrokeStyle::solid([0, 0, 0, 255], 6.0)
        };
        let (bytes, report) = pdf_bytes(
            &shape_page(None, Some(stroke)),
            &fonts(),
            &PdfOptions::default(),
        )
        .unwrap();
        assert!(report.notes.is_empty(), "{:?}", report.notes);
        assert!(count(&bytes, shading) >= 1, "{shading}");
        assert!(streams(&bytes).contains("[6 4] 0 d"));
    }
}
