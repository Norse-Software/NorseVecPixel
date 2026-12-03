#![allow(clippy::unwrap_used)]
//! Print PDFs: CMYK and grey output, PDF/X-1a, PDF/X-4 and PDF/A-2b mechanics, spot colours,
//! overprint, links and preflight. The files are taken apart by a small reader of our own (it
//! inflates the streams and reads the XMP packet), which is written separately from the writer,
//! and by poppler's tools when they are installed. The CMYK profile is the idealised test profile
//! of `nvp-color` (not a press profile).

use nvp_core::{
    Artboard, ColourBook, Document, IccData, LayerKind, Node, Paint, SpotInk, SubPath, TextData,
    VectorData,
};
use nvp_pdf::{PdfColour, PdfError, PdfOptions, PdfStandard, Severity, pdf_bytes, preflight};
use nvp_text::FontLibrary;

const NAIVE_CMYK: &[u8] = include_bytes!("../../nvp-color/tests/fixtures/naive-cmyk.icc");

fn fonts() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    lib
}

fn profile() -> IccData {
    IccData::new("Naive CMYK (test)", NAIVE_CMYK.to_vec()).unwrap()
}

fn rect(w: f32, h: f32) -> Vec<SubPath> {
    vec![SubPath {
        nodes: vec![
            Node::corner(0.0, 0.0),
            Node::corner(w, 0.0),
            Node::corner(w, h),
            Node::corner(0.0, h),
        ],
        closed: true,
    }]
}

/// A shape layer: a `w` x `h` rectangle at (`x`, `y`); its picture is the rectangle in the
/// fill's colour (what the program would draw for a solid fill).
fn add_shape(doc: &mut Document, name: &str, x: i32, y: i32, w: f32, h: f32, v: VectorData) {
    let id = doc.add_layer(None, name, LayerKind::Pixel).unwrap();
    let colour = match &v.fill {
        Some(Paint::Solid(c)) => *c,
        _ => [9, 9, 9, 255],
    };
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(x as u32, y as u32, w as u32, h as u32, colour);
    doc.replace_vector(
        id,
        Some(VectorData {
            paths: rect(w, h),
            origin: (-x, -y),
            ..v
        }),
    )
    .unwrap();
}

/// A page with an opaque background, a red box and text.
fn sample() -> Document {
    add_text(base())
}

/// A page with an opaque background and a red box.
fn base() -> Document {
    let mut doc = Document::new(400, 300, 72.0);
    let bg = doc.add_layer(None, "Background", LayerKind::Pixel).unwrap();
    doc.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 400, 300, [240, 240, 220, 255]);
    add_shape(
        &mut doc,
        "Red",
        20,
        20,
        100.0,
        80.0,
        VectorData {
            fill: Some(Paint::Solid([255, 0, 0, 255])),
            ..VectorData::default()
        },
    );
    doc
}

/// Adds a text layer on top.
fn add_text(mut doc: Document) -> Document {
    let text = doc.add_layer(None, "Hello", LayerKind::Pixel).unwrap();
    doc.pixels_mut(text)
        .unwrap()
        .fill_rect(200, 200, 100, 40, [0, 0, 0, 255]);
    doc.put_text_part(
        text,
        Some((
            nvp_core::FrameData::default(),
            TextData {
                text: "Hello PDF".into(),
                family: "DejaVu Sans".into(),
                size: 30.0,
                color: [0, 0, 0, 255],
                origin: (200.0, 200.0),
                ..TextData::default()
            },
        )),
    )
    .unwrap();
    doc
}

fn with_glass(mut doc: Document) -> Document {
    add_shape(
        &mut doc,
        "Glass",
        60,
        60,
        120.0,
        120.0,
        VectorData {
            fill: Some(Paint::Solid([0, 0, 255, 128])),
            ..VectorData::default()
        },
    );
    doc
}

// ---- A small PDF reader, independent of the writer ----

/// Every stream's data (inflated when it is Flate-compressed) with its dictionary text.
fn streams(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(p) = find(bytes, b"stream", at) {
        // Skip "endstream".
        if p >= 3 && &bytes[p - 3..p] == b"end" {
            at = p + 6;
            continue;
        }
        let dict_start = rfind(bytes, b"<<", p).unwrap_or(0);
        let dict = String::from_utf8_lossy(&bytes[dict_start..p]).to_string();
        let mut start = p + 6;
        if bytes[start] == b'\r' {
            start += 1;
        }
        if bytes[start] == b'\n' {
            start += 1;
        }
        let end = find(bytes, b"endstream", start).unwrap();
        let mut data = bytes[start..end].to_vec();
        while data.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
            data.pop();
        }
        if dict.contains("/FlateDecode") {
            data = miniz_oxide::inflate::decompress_to_vec_zlib(&data).unwrap_or_default();
        }
        out.push((dict, data));
        at = end + 9;
    }
    out
}

fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    h.get(from..)?
        .windows(n.len())
        .position(|w| w == n)
        .map(|p| p + from)
}

fn rfind(h: &[u8], n: &[u8], before: usize) -> Option<usize> {
    h[..before].windows(n.len()).rposition(|w| w == n)
}

/// The page content streams (those whose dictionary has no type and that hold drawing).
fn contents(bytes: &[u8]) -> String {
    streams(bytes)
        .into_iter()
        .filter(|(d, _)| {
            !d.contains("/Subtype")
                && !d.contains("/Type")
                && !d.contains("/N ")
                && !d.contains("/Length1")
        })
        .map(|(_, data)| String::from_utf8_lossy(&data).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether an operator appears as a word in the content.
fn has_op(content: &str, op: &str) -> bool {
    content.split_whitespace().any(|w| w == op)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// The XMP packet, if any.
fn xmp(bytes: &[u8]) -> Option<String> {
    streams(bytes)
        .into_iter()
        .find(|(d, _)| d.contains("/Subtype /XML"))
        .map(|(_, data)| String::from_utf8(data).unwrap())
}

/// The text between `<tag>` and `</tag>`.
fn xml_value(x: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let a = x.find(&open)? + open.len();
    let b = x[a..].find(&close)? + a;
    Some(x[a..b].to_string())
}

/// A literal string value `/Key (value)` from the Info dictionary.
fn info_value(bytes: &[u8], key: &str) -> Option<String> {
    let t = text(bytes);
    let at = t.find(&format!("/{key} ("))? + key.len() + 3;
    let end = t[at..].find(')')? + at;
    Some(t[at..end].to_string())
}

fn cmyk_opts(standard: PdfStandard) -> PdfOptions {
    PdfOptions {
        colour: PdfColour::Cmyk,
        standard,
        output_profile: Some(profile()),
        title: "Print test".into(),
        author: "Tester".into(),
        ..PdfOptions::default()
    }
}

// ---- Tests ----

#[test]
fn cmyk_output_has_no_rgb_anywhere() {
    let doc = with_glass(sample());
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &cmyk_opts(PdfStandard::None)).unwrap();
    let t = text(&bytes);
    assert!(!t.contains("/DeviceRGB"), "no RGB colour space");
    assert!(t.contains("/DeviceCMYK"));
    let c = contents(&bytes);
    assert!(has_op(&c, "k"), "CMYK fill operator");
    assert!(!has_op(&c, "rg") && !has_op(&c, "RG"), "no RGB operators");
    assert!(
        report.notes.iter().any(|n| n.contains("converted to CMYK")),
        "{:?}",
        report.notes
    );
    // Pure red through the naive profile: lots of magenta and yellow, little cyan.
    let fill = c
        .lines()
        .find(|l| l.ends_with(" k"))
        .map(|l| {
            l.split_whitespace()
                .take(4)
                .map(|v| v.parse::<f32>().unwrap())
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert!(fill[1] > 0.8 && fill[2] > 0.8 && fill[0] < 0.2, "{fill:?}");
}

#[test]
fn grey_output_is_device_grey_only() {
    let doc = sample();
    let opts = PdfOptions {
        colour: PdfColour::Gray,
        ..PdfOptions::default()
    };
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &opts).unwrap();
    let t = text(&bytes);
    assert!(!t.contains("/DeviceRGB") && !t.contains("/DeviceCMYK"));
    assert!(t.contains("/DeviceGray"));
    let c = contents(&bytes);
    assert!(has_op(&c, "g"));
    assert!(!has_op(&c, "rg") && !has_op(&c, "k"));
}

#[test]
fn cmyk_without_a_profile_is_refused_with_a_reason() {
    let doc = sample();
    let opts = PdfOptions {
        colour: PdfColour::Cmyk,
        ..PdfOptions::default()
    };
    match pdf_bytes(&doc, &fonts(), &opts) {
        Err(PdfError::Refused(why)) => assert!(why[0].contains("CMYK"), "{why:?}"),
        other => panic!("expected a refusal, got {:?}", other.map(|r| r.1)),
    }
    // The document's own CMYK profile is used when none is chosen.
    let mut doc = sample();
    let mut setup = doc.colour().clone();
    setup.cmyk = Some(profile());
    doc.set_colour(setup);
    assert!(pdf_bytes(&doc, &fonts(), &opts).is_ok());
}

#[test]
fn pdf_x1a_follows_the_mechanics_of_the_standard() {
    // The see-through box lies under the text, so the text stays text.
    let doc = add_text(with_glass(base()));
    let (bytes, report) = pdf_bytes(&doc, &fonts(), &cmyk_opts(PdfStandard::X1a)).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.4"));
    let t = text(&bytes);
    // Output intent with the embedded profile.
    assert!(t.contains("/OutputIntents"));
    assert!(t.contains("/S /GTS_PDFX"));
    assert!(t.contains("/DestOutputProfile"));
    let icc = streams(&bytes)
        .into_iter()
        .find(|(d, _)| d.contains("/N 4"))
        .unwrap();
    assert_eq!(icc.1, NAIVE_CMYK, "the profile is embedded unchanged");
    // Info and XMP.
    assert_eq!(
        info_value(&bytes, "GTS_PDFXVersion").as_deref(),
        Some("PDF/X-1:2003")
    );
    assert_eq!(
        info_value(&bytes, "GTS_PDFXConformance").as_deref(),
        Some("PDF/X-1a:2003")
    );
    assert!(t.contains("/Trapped /False"));
    assert!(t.contains("/ID ["), "file identifier in the trailer");
    let x = xmp(&bytes).unwrap();
    assert_eq!(
        xml_value(&x, "pdfx:GTS_PDFXConformance").as_deref(),
        Some("PDF/X-1a:2003")
    );
    // No transparency of any kind and no RGB.
    assert!(!t.contains("/SMask"), "no soft masks");
    assert!(
        !t.contains("/CA ") && !t.contains("/ca "),
        "no constant alpha"
    );
    assert!(!t.contains("/DeviceRGB") && !t.contains("/ICCBased"));
    assert!(!t.contains("/Annots"));
    assert!(t.contains("/TrimBox") && t.contains("/BleedBox"));
    assert!(t.contains("/FontFile2"), "the font is embedded");
    // The see-through box was flattened (with what is below it) into an opaque picture.
    assert!(
        report.notes.iter().any(|n| n.contains("flattened")),
        "{:?}",
        report.notes
    );
}

#[test]
fn pdf_x4_keeps_transparency_and_writes_its_xmp() {
    let mut doc = with_glass(sample());
    // A picture with see-through pixels keeps its soft mask in PDF/X-4.
    let pic = doc.add_layer(None, "Spot", LayerKind::Pixel).unwrap();
    doc.pixels_mut(pic)
        .unwrap()
        .fill_rect(300, 20, 40, 40, [0, 200, 0, 100]);
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &cmyk_opts(PdfStandard::X4)).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.6"));
    let t = text(&bytes);
    assert!(t.contains("/SMask") || t.contains("/ca "));
    assert_eq!(
        info_value(&bytes, "GTS_PDFXVersion").as_deref(),
        Some("PDF/X-4")
    );
    let x = xmp(&bytes).unwrap();
    assert_eq!(
        xml_value(&x, "pdfxid:GTS_PDFXVersion").as_deref(),
        Some("PDF/X-4")
    );
    assert_eq!(xml_value(&x, "xmpMM:VersionID").as_deref(), Some("1"));
    assert_eq!(
        xml_value(&x, "xmpMM:RenditionClass").as_deref(),
        Some("default")
    );
    assert!(
        xml_value(&x, "xmpMM:DocumentID")
            .unwrap()
            .starts_with("uuid:")
    );
    assert!(x.contains("Print test"));
    assert!(!t.contains("/DeviceRGB"));
}

#[test]
fn pdf_a2b_matches_info_and_xmp_and_uses_an_srgb_intent() {
    let mut doc = sample();
    doc.layer_mut(nvp_core::LayerId(1)).unwrap().link = Some("https://example.org/".into());
    let opts = PdfOptions {
        standard: PdfStandard::A2b,
        title: "Archive & test".into(),
        author: "Tester".into(),
        ..PdfOptions::default()
    };
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &opts).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7\n%"));
    assert!(bytes[10..14].iter().all(|b| *b > 127), "binary comment");
    let t = text(&bytes);
    assert!(t.contains("/S /GTS_PDFA1"));
    let icc = streams(&bytes)
        .into_iter()
        .find(|(d, _)| d.contains("/N 3"))
        .unwrap();
    let (name, kind) = nvp_color::icc::describe_profile(&icc.1).unwrap();
    assert_eq!(kind, nvp_color::icc::ProfileKind::Rgb, "{name}");
    assert!(!t.contains("/Interpolate true"));
    let x = xmp(&bytes).unwrap();
    assert_eq!(xml_value(&x, "pdfaid:part").as_deref(), Some("2"));
    assert_eq!(xml_value(&x, "pdfaid:conformance").as_deref(), Some("B"));
    // The XMP title is the Info title (escaped for XML).
    assert!(x.contains("<rdf:li xml:lang=\"x-default\">Archive &amp; test</rdf:li>"));
    assert!(t.contains("/Title (Archive & test)"));
    assert_eq!(
        xml_value(&x, "pdf:Producer"),
        info_value(&bytes, "Producer")
    );
    // Dates agree: D:YYYYMMDDHHmmSSZ in Info, YYYY-MM-DDTHH:MM:SSZ in XMP.
    let d = info_value(&bytes, "CreationDate").unwrap();
    let xd = xml_value(&x, "xmp:CreateDate").unwrap();
    let digits: String = xd.chars().filter(char::is_ascii_digit).collect();
    assert_eq!(&d[2..16], digits, "{d} vs {xd}");
    // The link carries the print flag that PDF/A asks for.
    assert!(t.contains("/Subtype /Link"));
    assert!(t.contains("/F 4"));
    assert!(t.contains("/S /URI"));
}

#[test]
fn spot_colours_are_separations_and_overprint_is_a_graphics_state() {
    let mut doc = sample();
    let mut book = ColourBook::default();
    let id = book.add_global("Gold 871", [200, 160, 40]).unwrap();
    book.globals[0].spot = Some(SpotInk {
        cmyk: Some([0.0, 0.25, 0.8, 0.2]),
    });
    doc.set_colour_book(book);
    add_shape(
        &mut doc,
        "Gold",
        150,
        30,
        60.0,
        60.0,
        VectorData {
            fill: Some(Paint::Solid([200, 160, 40, 255])),
            global_fill: Some(id),
            overprint: true,
            ..VectorData::default()
        },
    );
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &cmyk_opts(PdfStandard::X4)).unwrap();
    let t = text(&bytes);
    assert!(
        t.contains("/Separation /Gold#20871 /DeviceCMYK"),
        "a Separation space named after the ink"
    );
    // The tint transform goes from no ink to the ink's own CMYK.
    assert!(t.contains("/C0 [0 0 0 0]"));
    assert!(t.contains("/C1 [0 0.25 0.8 0.2]"));
    assert!(t.contains("/OP true") && t.contains("/op true") && t.contains("/OPM 1"));
    let c = contents(&bytes);
    assert!(
        c.contains("/Cs0 cs") && c.contains("1 scn"),
        "full tint of the ink"
    );
    // A shape that no longer has the spot's colour is a process colour again.
    let mut doc2 = doc.clone();
    let last = *doc2.roots().last().unwrap();
    let mut v = doc2.vector(last).unwrap().clone();
    v.fill = Some(Paint::Solid([10, 160, 40, 255]));
    doc2.replace_vector(last, Some(v)).unwrap();
    let (bytes2, _) = pdf_bytes(&doc2, &fonts(), &cmyk_opts(PdfStandard::X4)).unwrap();
    assert!(!text(&bytes2).contains("/Separation"));
}

#[test]
fn links_go_to_web_addresses_and_pages_with_the_right_area() {
    let mut doc = sample();
    doc.set_artboards(vec![
        Artboard::new("One", 0, 0, 200, 300),
        Artboard::new("Two", 200, 0, 200, 300),
    ]);
    // The red box (20..120 x 20..100 on the canvas) links to page 2.
    let red = doc.roots()[1];
    doc.layer_mut(red).unwrap().link = Some("page:2".into());
    let hello = doc.roots()[2];
    doc.layer_mut(hello).unwrap().link = Some("https://example.org/x".into());
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &PdfOptions::default()).unwrap();
    let t = text(&bytes);
    assert_eq!(t.matches("/Subtype /Link").count(), 2);
    // Page one is 300 pt high: the box's top 20 becomes y 280, its bottom 100 becomes y 200.
    assert!(t.contains("/Rect [20 200 120 280]"), "{t}");
    assert!(t.contains("/S /GoTo"));
    assert!(t.contains("/URI (https://example.org/x)"));
    // The GoTo points at the second page object.
    let kids = t.find("/Kids [").unwrap() + 7;
    let second = t[kids..].split(" R").nth(1).unwrap().trim().to_string();
    assert!(t.contains(&format!("/D [{second} R /Fit]")), "{second}");
    // PDF/X allows no links: none are written, and preflight says so.
    let mut setup = doc.colour().clone();
    setup.cmyk = Some(profile());
    doc.set_colour(setup);
    let x = cmyk_opts(PdfStandard::X4);
    let (bytes, _) = pdf_bytes(&doc, &fonts(), &x).unwrap();
    assert!(!text(&bytes).contains("/Annots"));
    assert!(
        preflight(&doc, &fonts(), &x)
            .iter()
            .any(|i| i.severity == Severity::Warning && i.text.contains("links"))
    );
}

#[test]
fn preflight_names_what_stands_in_the_way() {
    let doc = sample();
    // PDF/X with RGB colour and without a profile.
    let bad = PdfOptions {
        standard: PdfStandard::X1a,
        ..PdfOptions::default()
    };
    let issues = preflight(&doc, &fonts(), &bad);
    let errors: Vec<_> = issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .collect();
    assert!(
        errors.iter().any(|i| i.text.contains("CMYK or grey")),
        "{issues:?}"
    );
    assert!(
        errors.iter().any(|i| i.text.contains("profile")),
        "{issues:?}"
    );
    assert!(matches!(
        pdf_bytes(&doc, &fonts(), &bad),
        Err(PdfError::Refused(_))
    ));
    // A grey profile is not a CMYK profile.
    let grey = PdfOptions {
        output_profile: IccData::new("grey", nvp_color::view::grey_device_profile()),
        ..cmyk_opts(PdfStandard::X4)
    };
    assert!(
        preflight(&doc, &fonts(), &grey)
            .iter()
            .any(|i| i.severity == Severity::Error && i.text.contains("not a CMYK profile"))
    );
    // A clean setup has no errors; the 72 ppi background is reported as low resolution.
    let ok = preflight(&doc, &fonts(), &cmyk_opts(PdfStandard::X4));
    assert!(!ok.iter().any(|i| i.severity == Severity::Error), "{ok:?}");
    assert!(
        ok.iter()
            .any(|i| i.text.contains("Background") && i.text.contains("72 ppi")),
        "{ok:?}"
    );
    // Overprint in RGB output does nothing: a warning.
    let mut op = doc.clone();
    let red = op.roots()[1];
    let mut v = op.vector(red).unwrap().clone();
    v.overprint = true;
    op.replace_vector(red, Some(v)).unwrap();
    assert!(
        preflight(&op, &fonts(), &PdfOptions::default())
            .iter()
            .any(|i| i.text.contains("overprints"))
    );
}

/// DejaVu Sans with its licence bits set to "restricted" (OS/2 fsType = 2).
fn restricted_font() -> Vec<u8> {
    let mut f = include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec();
    let tables = u16::from_be_bytes([f[4], f[5]]) as usize;
    for i in 0..tables {
        let rec = 12 + i * 16;
        if &f[rec..rec + 4] == b"OS/2" {
            let off =
                u32::from_be_bytes([f[rec + 8], f[rec + 9], f[rec + 10], f[rec + 11]]) as usize;
            // fsType is at offset 8 of the OS/2 table.
            f[off + 8] = 0;
            f[off + 9] = 2;
        }
    }
    f
}

#[test]
fn a_font_that_cannot_be_embedded_stops_a_standard_export_and_is_named() {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(restricted_font());
    let doc = sample();
    // Without a standard the text is written as outlines, as before.
    let (_, report) = pdf_bytes(&doc, &lib, &PdfOptions::default()).unwrap();
    assert!(report.notes.iter().any(|n| n.contains("outlines")));
    // With one, the export refuses and names the font.
    let opts = PdfOptions {
        standard: PdfStandard::A2b,
        ..PdfOptions::default()
    };
    match pdf_bytes(&doc, &lib, &opts) {
        Err(PdfError::Refused(why)) => {
            assert!(why.iter().any(|w| w.contains("DejaVu Sans")), "{why:?}")
        }
        other => panic!("expected a refusal, got {:?}", other.map(|r| r.1)),
    }
    assert!(
        preflight(&doc, &lib, &opts)
            .iter()
            .any(|i| i.severity == Severity::Error && i.text.contains("cannot be embedded"))
    );
}

/// Runs a poppler tool on the file; `None` when the tool is not installed.
fn poppler(tool: &str, bytes: &[u8], args: &[&str]) -> Option<String> {
    let dir = std::env::temp_dir().join(format!(
        "nvp-pdf-print-{}-{}-{tool}",
        std::process::id(),
        bytes.len()
    ));
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join("t.pdf");
    std::fs::write(&file, bytes).ok()?;
    let out = std::process::Command::new(tool)
        .args(args)
        .arg(&file)
        .args(if tool == "pdftoppm" {
            vec![dir.join("t").to_string_lossy().to_string()]
        } else if tool == "pdftotext" {
            vec!["-".to_string()]
        } else {
            vec![]
        })
        .output()
        .ok()?;
    assert!(
        out.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut s = String::from_utf8_lossy(&out.stdout).to_string();
    if tool == "pdftoppm" {
        let ppm = std::fs::read(dir.join("t.ppm")).unwrap();
        s = ppm.iter().map(|b| format!("{b:02x}")).collect();
    }
    std::fs::remove_dir_all(&dir).ok();
    Some(s)
}

#[test]
fn poppler_reads_the_print_files_when_it_is_installed() {
    let mut doc = with_glass(base());
    let mut book = ColourBook::default();
    let id = book.add_global("Gold", [200, 160, 40]).unwrap();
    book.globals[0].spot = Some(SpotInk::default());
    doc.set_colour_book(book);
    add_shape(
        &mut doc,
        "Gold",
        300,
        30,
        60.0,
        60.0,
        VectorData {
            fill: Some(Paint::Solid([200, 160, 40, 255])),
            global_fill: Some(id),
            ..VectorData::default()
        },
    );
    let doc = add_text(doc);
    for std in [PdfStandard::X1a, PdfStandard::X4] {
        let (bytes, _) = pdf_bytes(&doc, &fonts(), &cmyk_opts(std)).unwrap();
        if let Ok(dir) = std::env::var("NVP_PDF_KEEP_DIR") {
            std::fs::write(format!("{dir}/{std:?}.pdf"), &bytes).unwrap();
        }
        let Some(info) = poppler("pdfinfo", &bytes, &[]) else {
            return;
        };
        let version = if std == PdfStandard::X1a {
            "1.4"
        } else {
            "1.6"
        };
        let line = info
            .lines()
            .find(|l| l.starts_with("PDF version:"))
            .unwrap_or_default();
        assert_eq!(line.split_whitespace().last(), Some(version), "{info}");
        assert!(info.contains("Print test"), "{info}");
        let fonts_out = poppler("pdffonts", &bytes, &[]).unwrap();
        // name, type, encoding, emb, sub, uni, object ID: "yes yes yes".
        assert!(fonts_out.contains("yes yes yes"), "{fonts_out}");
        let words = poppler("pdftotext", &bytes, &["-q"]).unwrap_or_default();
        assert!(words.contains("Hello PDF"), "{words:?}");
        // Rendered, the red box is still red and the gold spot shows its alternate colour.
        let hex = poppler("pdftoppm", &bytes, &["-r", "72", "-singlefile"]).unwrap();
        let ppm: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
            .collect();
        // Header "P6\n400 300\n255\n" = 15 bytes.
        let px = |x: usize, y: usize| {
            let o = 15 + (y * 400 + x) * 3;
            [ppm[o], ppm[o + 1], ppm[o + 2]]
        };
        let red = px(30, 30);
        assert!(red[0] > 180 && red[1] < 80 && red[2] < 80, "{red:?}");
        let gold = px(330, 60);
        assert!(gold[0] > 150 && gold[1] > 110 && gold[2] < 110, "{gold:?}");
    }
}
