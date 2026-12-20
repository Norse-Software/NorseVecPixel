//! PDF import through the agent API and the program: a document written by the program's own
//! PDF writer comes back as editable layers that look the same.

use serde_json::json;

use super::tests::{call, ui};
use crate::app::Ui;

fn folder(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-pdf-import-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn with_dejavu(ui: &mut Ui) {
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
}

/// Every layer of the document, depth first.
fn layers(doc: &nvp_core::Document) -> Vec<nvp_core::LayerId> {
    fn walk(doc: &nvp_core::Document, ids: &[nvp_core::LayerId], out: &mut Vec<nvp_core::LayerId>) {
        for &id in ids {
            out.push(id);
            if let Some(l) = doc.layer(id) {
                walk(doc, &l.children, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.roots(), &mut out);
    out
}

/// The composite over white as sRGB-like codes (0..=255 per channel).
fn on_white(doc: &nvp_core::Document) -> Vec<[f32; 3]> {
    nvp_raster::composite_document(doc)
        .iter()
        .map(|p| {
            let k = |c: f32| 255.0 * (c + (1.0 - p[3])).clamp(0.0, 1.0).powf(1.0 / 2.2);
            [k(p[0]), k(p[1]), k(p[2])]
        })
        .collect()
}

/// A page with a white background, a red ellipse with a blue outline, a green box and a line of
/// text, written as a PDF by the program and opened again.
fn round_trip(dir: &std::path::Path) -> (Ui, Ui) {
    let mut a = ui();
    with_dejavu(&mut a);
    a.settings.agents_dirs = vec![dir.to_path_buf()];
    call(&mut a, "doc_new", json!({"width": 400, "height": 300})).unwrap();
    call(
        &mut a,
        "shape_add",
        json!({"kind": "ellipse", "rect": [40, 40, 160, 100], "fill": "#e02020",
               "stroke": "#2020e0", "stroke_width": 6}),
    )
    .unwrap();
    call(
        &mut a,
        "shape_add",
        json!({"kind": "rectangle", "rect": [240, 60, 100, 140], "fill": "#20a040"}),
    )
    .unwrap();
    call(
        &mut a,
        "text_add",
        json!({"text": "Hello PDF", "x": 40, "y": 200, "font": "DejaVu Sans", "size": 40,
               "color": "#202020"}),
    )
    .unwrap();
    let file = dir.join("page.pdf");
    call(
        &mut a,
        "file_export",
        json!({"path": file.display().to_string()}),
    )
    .unwrap();
    let mut b = ui();
    with_dejavu(&mut b);
    b.settings.agents_dirs = vec![dir.to_path_buf()];
    let r = call(
        &mut b,
        "file_open",
        json!({"path": file.display().to_string(), "dpi": 72}),
    )
    .unwrap();
    assert_eq!(r["canvas"], json!([400, 300]), "{r}");
    (a, b)
}

#[test]
fn a_pdf_written_by_the_program_comes_back_as_editable_layers_that_look_the_same() {
    let dir = folder("golden");
    let (a, b) = round_trip(&dir);
    // The text is a text layer again, in the same font.
    let texts: Vec<nvp_core::TextData> = layers(&b.doc)
        .into_iter()
        .filter_map(|id| b.doc.text(id).cloned())
        .collect();
    assert_eq!(texts.len(), 1, "one text layer");
    assert_eq!(texts[0].text, "Hello PDF");
    assert_eq!(texts[0].family, "DejaVu Sans");
    assert!((texts[0].size - 40.0).abs() < 0.5, "{}", texts[0].size);
    // Shapes are shapes (the ellipse keeps fill and outline in one layer).
    let shapes: Vec<nvp_core::VectorData> = layers(&b.doc)
        .into_iter()
        .filter_map(|id| b.doc.vector(id).cloned())
        .collect();
    assert!(
        shapes.iter().any(
            |v| v.fill == Some(nvp_core::Paint::Solid([0xe0, 0x20, 0x20, 255]))
                && v.stroke.is_some()
        ),
        "{} shapes",
        shapes.len()
    );
    // Golden comparison: the same picture within anti-aliasing and text layout.
    let (pa, pb) = (on_white(&a.doc), on_white(&b.doc));
    assert_eq!(pa.len(), pb.len());
    let (mut sum, mut far) = (0.0f64, 0usize);
    for (x, y) in pa.iter().zip(pb.iter()) {
        let d = (0..3).map(|c| (x[c] - y[c]).abs()).fold(0.0f32, f32::max);
        sum += f64::from(d);
        if d > 64.0 {
            far += 1;
        }
    }
    let mean = sum / pa.len() as f64;
    let share = far as f64 / pa.len() as f64;
    assert!(mean < 2.0, "mean difference {mean:.2} codes");
    assert!(
        share < 0.01,
        "{:.3} % of the pixels differ a lot",
        share * 100.0
    );
}

#[test]
fn a_pdf_can_be_edited_and_written_again() {
    let dir = folder("edit");
    let (_, mut b) = round_trip(&dir);
    let id = layers(&b.doc)
        .into_iter()
        .find(|id| b.doc.text(*id).is_some())
        .unwrap();
    call(
        &mut b,
        "text_set",
        json!({"layer": id.0.to_string(), "text": "Changed"}),
    )
    .unwrap();
    let again = dir.join("again.pdf");
    call(
        &mut b,
        "file_export",
        json!({"path": again.display().to_string()}),
    )
    .unwrap();
    let d = nvp_io::pdf_import::import(&again, &Default::default()).unwrap();
    assert_eq!(d.page_count, 1);
}

#[test]
fn file_open_and_file_place_take_a_page_and_a_resolution() {
    let dir = folder("pages");
    let mut a = ui();
    with_dejavu(&mut a);
    a.settings.agents_dirs = vec![dir.clone()];
    call(&mut a, "doc_new", json!({"width": 200, "height": 100})).unwrap();
    call(&mut a, "artboard_add", json!({"width": 200, "height": 100})).unwrap();
    call(&mut a, "artboard_add", json!({"width": 300, "height": 100})).unwrap();
    let file = dir.join("three.pdf");
    call(
        &mut a,
        "file_export",
        json!({"path": file.display().to_string()}),
    )
    .unwrap();
    let pages = nvp_io::pdf_import::page_count(&file).unwrap();
    assert!(pages >= 2, "{pages} pages");

    let mut b = ui();
    b.settings.agents_dirs = vec![dir.clone()];
    let path = file.display().to_string();
    call(&mut b, "file_open", json!({"path": path})).unwrap();
    assert_eq!(b.doc.artboards().len(), pages, "one artboard per page");
    call(
        &mut b,
        "file_open",
        json!({"path": path, "page": 2, "dpi": 144}),
    )
    .unwrap();
    assert_eq!(b.doc.canvas_size(), (400, 200), "page 2 at 144 ppi");
    assert!(call(&mut b, "file_open", json!({"path": path, "page": 99})).is_err());
    // Placing puts the page in as one group.
    call(&mut b, "doc_new", json!({"width": 800, "height": 600})).unwrap();
    let r = call(&mut b, "file_place", json!({"path": path, "page": 1})).unwrap();
    assert!(r["ok"].as_bool().unwrap_or(false), "{r}");
    let g = layers(&b.doc)
        .into_iter()
        .filter_map(|id| b.doc.layer(id))
        .find(|l| l.name == "three")
        .expect("a group named after the file");
    assert_eq!(g.kind, nvp_core::LayerKind::Group);
}

#[test]
fn an_encrypted_or_broken_pdf_is_refused_with_a_message() {
    let dir = folder("bad");
    let mut b = ui();
    b.settings.agents_dirs = vec![dir.clone()];
    let file = dir.join("locked.pdf");
    std::fs::write(
        &file,
        b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R /Encrypt 2 0 R >>\n%%EOF\n",
    )
    .unwrap();
    let e = call(
        &mut b,
        "file_open",
        json!({"path": file.display().to_string()}),
    )
    .unwrap_err();
    assert!(e.contains("encrypted"), "{e}");
    let junk = dir.join("junk.pdf");
    std::fs::write(&junk, b"not a pdf at all").unwrap();
    assert!(
        call(
            &mut b,
            "file_open",
            json!({"path": junk.display().to_string()})
        )
        .is_err()
    );
}

/// Timing of a 100-page text PDF and a heavy vector page (`--ignored --nocapture`).
#[test]
#[ignore]
fn perfstudy_pdf_import() {
    let dir = folder("perf");
    // 100 pages of 50 lines in a standard font, written by hand.
    let mut objs: Vec<Vec<u8>> = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()];
    let n = 100;
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).into_bytes());
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    for p in 0..n {
        objs.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents {} 0 R \
                 /Resources << /Font << /F1 3 0 R >> >> >>",
                5 + 2 * p
            )
            .into_bytes(),
        );
        let mut c = String::from("BT /F1 11 Tf 14 TL 50 800 Td ");
        for l in 0..50 {
            c +=
                &format!("(Page {p} line {l}: the quick brown fox jumps over the lazy dog) Tj T* ");
        }
        c += "ET";
        objs.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()).into_bytes());
    }
    let text_pdf = dir.join("text100.pdf");
    std::fs::write(&text_pdf, pdf_file(&objs)).unwrap();
    // One page of 20 000 small paths.
    let mut c = String::new();
    for i in 0..20_000 {
        let (x, y) = ((i % 200) as f32 * 2.9, (i / 200) as f32 * 8.0);
        c += &format!(
            "{} {} {} rg {x} {y} m {} {} l {} {} l h f ",
            (i % 7) as f32 / 7.0,
            (i % 5) as f32 / 5.0,
            (i % 3) as f32 / 3.0,
            x + 2.5,
            y,
            x + 1.2,
            y + 6.0
        );
    }
    let vec_objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R >>".to_vec(),
        format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()).into_bytes(),
    ];
    let vec_pdf = dir.join("vector.pdf");
    std::fs::write(&vec_pdf, pdf_file(&vec_objs)).unwrap();

    for (label, file) in [("100-page text", &text_pdf), ("20 000 paths", &vec_pdf)] {
        let t = std::time::Instant::now();
        let d = nvp_io::pdf_import::import(file, &Default::default()).unwrap();
        let parse = t.elapsed();
        let mut b = ui();
        with_dejavu(&mut b);
        let t = std::time::Instant::now();
        b.open_pdf_drawing(d);
        let build = t.elapsed();
        println!(
            "{label}: parse + interpret {:.0} ms, build layers {:.0} ms, {} layers",
            parse.as_secs_f64() * 1000.0,
            build.as_secs_f64() * 1000.0,
            layers(&b.doc).len()
        );
    }
}

/// A PDF file of numbered objects, object 1 the catalog.
fn pdf_file(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn a_pdf_with_several_pages_asks_which_to_take_when_opened_or_dropped() {
    let dir = folder("ask");
    let mut a = ui();
    with_dejavu(&mut a);
    a.settings.agents_dirs = vec![dir.clone()];
    call(&mut a, "doc_new", json!({"width": 200, "height": 100})).unwrap();
    call(&mut a, "artboard_add", json!({"width": 200, "height": 100})).unwrap();
    let file = dir.join("two.pdf");
    call(
        &mut a,
        "file_export",
        json!({"path": file.display().to_string()}),
    )
    .unwrap();

    let mut b = ui();
    with_dejavu(&mut b);
    b.open_in_background(&file).unwrap();
    let ask = b.pdf_ask.clone().expect("asks which pages");
    assert_eq!(ask.count, 2);
    assert!(ask.all && !ask.place);
    // The person picks page 2 and Open.
    let mut one = ask.clone();
    one.all = false;
    one.page = 2;
    one.dpi = 72.0;
    b.pdf_ask = None;
    b.go_pdf(&file, one.options(), false).unwrap();
    b.wait_for_open();
    assert!(b.doc.artboards().is_empty(), "one page: no artboards");
    assert_eq!(b.doc.canvas_size(), (200, 100));
    // A dropped PDF on a document with work in it asks too, to place it.
    call(
        &mut b,
        "shape_add",
        json!({"kind": "rectangle", "rect": [1, 1, 5, 5], "fill": "#000000"}),
    )
    .unwrap();
    b.files_dropped(vec![file.clone()]);
    assert!(b.pdf_ask.as_ref().is_some_and(|a| a.place));
}

fn vector_files(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let eps = dir.join("art.eps");
    std::fs::write(
        &eps,
        "%!PS-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 100\n\
         1 0 0 setrgbcolor 10 10 80 60 rectfill\n0 0 1 setrgbcolor 3 setlinewidth \
         120 20 moveto 180 20 lineto 150 80 lineto closepath stroke\n\
         /Helvetica findfont 14 scalefont setfont 0 setgray 10 85 moveto (Label) show\nshowpage\n",
    )
    .unwrap();
    let dxf = dir.join("plan.dxf");
    std::fs::write(
        &dxf,
        "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n\
         0\nLINE\n8\nWalls\n10\n0\n20\n0\n11\n100\n21\n0\n0\nCIRCLE\n8\nDoors\n10\n50\n20\n50\n40\n20\n\
         0\nTEXT\n8\nNotes\n10\n5\n20\n5\n40\n4\n1\nRoom\n0\nENDSEC\n0\nEOF\n",
    )
    .unwrap();
    (eps, dxf)
}

#[test]
fn eps_and_dxf_files_open_and_place_through_the_api() {
    let dir = folder("eps-dxf");
    let (eps, dxf) = vector_files(&dir);
    let mut a = ui();
    with_dejavu(&mut a);
    a.settings.agents_dirs = vec![dir.clone()];
    call(
        &mut a,
        "file_open",
        json!({"path": eps.display().to_string()}),
    )
    .unwrap();
    assert_eq!(a.doc.canvas_size(), (267, 133));
    let n = layers(&a.doc).len();
    assert!(n >= 3, "{n} layers from the EPS");
    call(
        &mut a,
        "file_open",
        json!({"path": dxf.display().to_string()}),
    )
    .unwrap();
    let names: Vec<String> = layers(&a.doc)
        .into_iter()
        .filter_map(|id| a.doc.layer(id).map(|l| l.name.clone()))
        .collect();
    for want in ["Walls", "Doors", "Notes"] {
        assert!(names.iter().any(|n| n == want), "{want} in {names:?}");
    }
    call(&mut a, "doc_new", json!({"width": 800, "height": 600})).unwrap();
    for f in [&eps, &dxf] {
        let r = call(
            &mut a,
            "file_place",
            json!({"path": f.display().to_string()}),
        )
        .unwrap();
        assert!(r["ok"].as_bool().unwrap_or(false), "{r}");
    }
    for f in [&eps, &dxf] {
        assert!(crate::pdfimportui::is_pdf(f) && crate::thumbs::previewable(f));
    }
}

/// Layer building for a big PostScript and DXF drawing (`--ignored --nocapture`).
#[test]
#[ignore]
fn perfstudy_ps_dxf_build() {
    let dir = folder("perf-vec");
    let mut ps = String::from("%!PS\n%%BoundingBox: 0 0 600 800\n");
    for i in 0..20_000 {
        let (x, y) = ((i % 200) as f32 * 2.9, (i / 200) as f32 * 7.5);
        ps += &format!(
            "{} {} {} setrgbcolor {x} {y} moveto {} {y} lineto {} {} lineto fill\n",
            (i % 7) as f32 / 7.0,
            (i % 5) as f32 / 5.0,
            (i % 3) as f32 / 3.0,
            x + 2.5,
            x + 1.2,
            y + 6.0
        );
    }
    let psf = dir.join("big.eps");
    std::fs::write(&psf, ps).unwrap();
    let mut dx = String::from("0\nSECTION\n2\nENTITIES\n");
    for i in 0..20_000 {
        dx += &format!(
            "0\nLWPOLYLINE\n8\nL{}\n90\n3\n70\n1\n10\n{}\n20\n{}\n10\n{}\n20\n{}\n42\n0.4\n10\n{}\n20\n{}\n",
            i % 20,
            i % 200,
            i / 200,
            i % 200 + 2,
            i / 200,
            i % 200 + 1,
            i / 200 + 3
        );
    }
    dx += "0\nENDSEC\n0\nEOF\n";
    let dxf = dir.join("big.dxf");
    std::fs::write(&dxf, dx).unwrap();
    for (label, file) in [
        ("20 000 PostScript fills", &psf),
        ("20 000 DXF polylines", &dxf),
    ] {
        let t = std::time::Instant::now();
        let d = nvp_io::pdf_import::import(file, &Default::default()).unwrap();
        let parse = t.elapsed();
        let mut b = ui();
        let t = std::time::Instant::now();
        b.open_pdf_drawing(d);
        println!(
            "{label}: parse + interpret {:.0} ms, build layers {:.0} ms, {} layers",
            parse.as_secs_f64() * 1000.0,
            t.elapsed().as_secs_f64() * 1000.0,
            layers(&b.doc).len()
        );
    }
}
