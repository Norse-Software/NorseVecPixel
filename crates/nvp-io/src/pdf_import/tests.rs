use super::*;

/// A PDF file of numbered objects (1, 2, ...): object 1 is the catalog. The cross-reference
/// table is written with the real offsets.
pub(crate) fn pdf_of(objects: &[Vec<u8>]) -> Vec<u8> {
    pdf_with_trailer(objects, b"")
}

fn pdf_with_trailer(objects: &[Vec<u8>], extra: &[u8]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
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
        format!("trailer\n<< /Size {} /Root 1 0 R ", objects.len() + 1).as_bytes(),
    );
    out.extend_from_slice(extra);
    out.extend_from_slice(format!(">>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut v = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    v.extend_from_slice(data);
    v.extend_from_slice(b"\nendstream");
    v
}

fn s(t: &str) -> Vec<u8> {
    t.as_bytes().to_vec()
}

/// One page of 200 x 100 points with `content` and `resources`, plus extra objects from 5 on.
fn one_page(content: &[u8], resources: &str, extra: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objs = vec![
        s("<< /Type /Catalog /Pages 2 0 R >>"),
        s("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        s(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << {resources} >> >>"
        )),
        stream("", content),
    ];
    objs.extend(extra);
    pdf_of(&objs)
}

fn opts72() -> PdfOptions {
    PdfOptions {
        pages: PageChoice::All,
        dpi: 72.0,
    }
}

fn flat(items: &[SvgItem], out: &mut Vec<String>) {
    for it in items {
        match it {
            SvgItem::Shape(s) => out.push(format!("shape:{}", s.name)),
            SvgItem::Group(g) => {
                out.push(format!(
                    "group:{}{}",
                    g.name,
                    if g.mask.is_some() { "+mask" } else { "" }
                ));
                flat(&g.children, out);
                out.push("end".into());
            }
            SvgItem::Picture(p) => out.push(format!("picture:{}x{}", p.w, p.h)),
            SvgItem::Text(t) => out.push(format!("text:{}", t.chunks[0].data.text)),
            SvgItem::Fill { .. } => out.push("fill".into()),
            SvgItem::Instance(_) => out.push("instance".into()),
        }
    }
}

fn shapes_of(items: &[SvgItem], out: &mut Vec<VectorData>) {
    for it in items {
        match it {
            SvgItem::Shape(s) => out.push(s.data.clone()),
            SvgItem::Group(g) => shapes_of(&g.children, out),
            _ => {}
        }
    }
}

#[test]
fn a_filled_and_stroked_path_becomes_a_shape_on_the_page() {
    let pdf = one_page(b"1 0 0 rg 0 0 1 RG 4 w 10 10 50 30 re B", "", vec![]);
    let d = import_bytes(pdf, &opts72()).unwrap();
    assert_eq!(d.page_count, 1);
    assert_eq!(d.shapes.size, (200, 100));
    assert_eq!(
        d.pages,
        vec![PdfPage {
            name: "Page 1".into(),
            x: 0,
            y: 0,
            width: 200,
            height: 100
        }]
    );
    let mut shapes = Vec::new();
    shapes_of(&d.shapes.items, &mut shapes);
    assert_eq!(shapes.len(), 1);
    let v = &shapes[0];
    assert_eq!(v.fill, Some(Paint::Solid([255, 0, 0, 255])));
    let st = v.stroke.as_ref().unwrap();
    assert_eq!(st.paint, Paint::Solid([0, 0, 255, 255]));
    assert!((st.width - 4.0).abs() < 1e-4);
    // y flipped: the rectangle 10..40 from the bottom is 60..90 from the top.
    let ys: Vec<f32> = v.paths[0].nodes.iter().map(|n| n.y).collect();
    let (lo, hi) = ys
        .iter()
        .fold((f32::MAX, f32::MIN), |a, &y| (a.0.min(y), a.1.max(y)));
    assert!(
        (lo - 60.0).abs() < 1e-3 && (hi - 90.0).abs() < 1e-3,
        "{ys:?}"
    );
}

#[test]
fn the_resolution_scales_everything() {
    let pdf = one_page(b"0 g 10 10 50 30 re f", "", vec![]);
    let d = import_bytes(
        pdf,
        &PdfOptions {
            pages: PageChoice::All,
            dpi: 144.0,
        },
    )
    .unwrap();
    assert_eq!(d.shapes.size, (400, 200));
    let mut shapes = Vec::new();
    shapes_of(&d.shapes.items, &mut shapes);
    let xs: Vec<f32> = shapes[0].paths[0].nodes.iter().map(|n| n.x).collect();
    assert!(
        xs.iter().any(|x| (x - 20.0).abs() < 1e-3) && xs.iter().any(|x| (x - 120.0).abs() < 1e-3)
    );
}

#[test]
fn a_clip_that_cuts_becomes_a_masked_group_and_one_that_holds_everything_is_dropped() {
    // Clip to a circle-ish triangle that cuts the rectangle, then a rectangle clip around all.
    let pdf = one_page(
        b"q 0 0 m 100 0 l 50 80 l h W n 0 g 0 0 200 100 re f Q \
          q 0 0 200 100 re W n 1 g 20 20 10 10 re f Q",
        "",
        vec![],
    );
    let d = import_bytes(pdf, &opts72()).unwrap();
    let mut l = Vec::new();
    flat(&d.shapes.items, &mut l);
    assert_eq!(
        l,
        vec![
            "group:Page 1",
            "group:Clip+mask",
            "shape:Path 1",
            "end",
            "shape:Path 2",
            "end"
        ],
        "{l:?}"
    );
}

#[test]
fn transparency_and_blend_modes_are_kept() {
    let pdf = one_page(
        b"/G1 gs 0 0 1 rg 10 10 50 50 re f /G2 gs 30 30 50 50 re f",
        "/ExtGState << /G1 << /ca 0.5 >> /G2 << /ca 1 /BM /Multiply >> >>",
        vec![],
    );
    let d = import_bytes(pdf, &opts72()).unwrap();
    let mut shapes = Vec::new();
    shapes_of(&d.shapes.items, &mut shapes);
    assert_eq!(shapes.len(), 2);
    assert_eq!(shapes[0].fill, Some(Paint::Solid([0, 0, 255, 128])));
    let SvgItem::Group(page) = &d.shapes.items[0] else {
        panic!()
    };
    let SvgItem::Shape(second) = &page.children[1] else {
        panic!()
    };
    assert_eq!(second.blend, BlendMode::Multiply);
}

#[test]
fn an_axial_shading_becomes_a_linear_gradient_across_the_shape() {
    let pdf = one_page(
        b"/Pattern cs /P0 scn 0 0 200 100 re f",
        "/Pattern << /P0 5 0 R >>",
        vec![s(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB \
             /Coords [0 0 200 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] \
             /C1 [0 0 1] /N 1 >> /Extend [true true] >> >>",
        )],
    );
    let d = import_bytes(pdf, &opts72()).unwrap();
    let mut shapes = Vec::new();
    shapes_of(&d.shapes.items, &mut shapes);
    let Some(Paint::Linear {
        from, to, stops, ..
    }) = &shapes[0].fill
    else {
        panic!("{:?}", shapes[0].fill)
    };
    assert!(
        (from.0 - 0.0).abs() < 1e-3 && (to.0 - 200.0).abs() < 1e-3,
        "{from:?} {to:?}"
    );
    assert!((from.1 - to.1).abs() < 1e-3);
    // A straight blend keeps only its two ends.
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert_eq!(stops[0].color, [255, 0, 0, 255]);
    assert_eq!(stops[1].color, [0, 0, 255, 255]);
}

#[test]
fn text_in_a_standard_font_becomes_one_editable_line_with_outlines_to_fall_back_on() {
    let pdf = one_page(
        b"BT /F1 20 Tf 10 40 Td (Hello) Tj ( world) Tj ET",
        "/Font << /F1 5 0 R >>",
        vec![s("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")],
    );
    let d = import_bytes(pdf, &opts72()).unwrap();
    let SvgItem::Group(page) = &d.shapes.items[0] else {
        panic!()
    };
    assert_eq!(page.children.len(), 1, "one line");
    let SvgItem::Text(t) = &page.children[0] else {
        panic!("not a text")
    };
    let c = &t.chunks[0];
    assert_eq!(c.data.text, "Hello world");
    assert!((c.data.size - 20.0).abs() < 0.01);
    assert!(c.families[0].iter().any(|f| f == "Liberation Sans"));
    // Baseline at 100 - 40.
    assert!((t.to_page[4] - 10.0).abs() < 1e-3 && (t.to_page[5] - 60.0).abs() < 1e-3);
    assert!(!t.outlines.is_empty());
}

#[test]
fn turned_text_stays_text_and_stretched_text_becomes_outlines() {
    let pdf = one_page(
        b"BT /F1 12 Tf 0 1 -1 0 50 10 Tm (Up) Tj ET BT /F1 12 Tf 200 Tz 100 50 Td (Wide) Tj ET",
        "/Font << /F1 5 0 R >>",
        vec![s("<< /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >>")],
    );
    let d = import_bytes(pdf, &opts72()).unwrap();
    let mut l = Vec::new();
    flat(&d.shapes.items, &mut l);
    assert_eq!(l[1], "text:Up");
    assert!(l[2].starts_with("shape:"), "{l:?}");
    let SvgItem::Group(page) = &d.shapes.items[0] else {
        panic!()
    };
    let SvgItem::Text(t) = &page.children[0] else {
        panic!()
    };
    assert!(t.chunks[0].data.bold);
    // Turned a quarter: the baseline runs upwards on the page.
    assert!(
        t.to_page[0].abs() < 1e-4 && (t.to_page[1] + 1.0).abs() < 1e-4,
        "{:?}",
        t.to_page
    );
}

#[test]
fn a_picture_keeps_its_own_pixels_and_is_placed_by_its_transform() {
    let pixels: Vec<u8> = (0..4 * 2 * 3).map(|i| (i * 10) as u8).collect();
    let pdf = one_page(
        b"q 80 0 0 40 10 20 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            &pixels,
        )],
    );
    let d = import_bytes(pdf, &opts72()).unwrap();
    let SvgItem::Group(page) = &d.shapes.items[0] else {
        panic!()
    };
    let SvgItem::Picture(p) = &page.children[0] else {
        panic!()
    };
    assert_eq!((p.w, p.h), (4, 2));
    assert_eq!(&p.rgba[..4], &[0, 10, 20, 255]);
    let t = p.to_page.unwrap();
    // 4 px across 80 points, top row at 100 - 60 = 40.
    assert!(
        (t[0] - 20.0).abs() < 1e-3 && (t[3] - 20.0).abs() < 1e-3,
        "{t:?}"
    );
    assert!(
        (t[4] - 10.0).abs() < 1e-3 && (t[5] - 40.0).abs() < 1e-3,
        "{t:?}"
    );
}

#[test]
fn pages_are_laid_out_in_a_grid_and_one_page_can_be_chosen() {
    let mut objs = vec![
        s("<< /Type /Catalog /Pages 2 0 R >>"),
        s("<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>"),
    ];
    for i in 0..3 {
        objs.push(s(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 {}] /Contents 6 0 R >>",
            100 + 50 * i
        )));
    }
    objs.push(stream("", b"0 g 10 10 20 20 re f"));
    let pdf = pdf_of(&objs);
    let d = import_bytes(pdf.clone(), &opts72()).unwrap();
    assert_eq!(d.page_count, 3);
    let places: Vec<(u32, u32, u32, u32)> = d
        .pages
        .iter()
        .map(|p| (p.x, p.y, p.width, p.height))
        .collect();
    assert_eq!(
        places,
        vec![(0, 0, 100, 100), (200, 0, 100, 150), (0, 250, 100, 200)]
    );
    assert_eq!(d.shapes.size, (300, 450));
    let one = import_bytes(
        pdf.clone(),
        &PdfOptions {
            pages: PageChoice::One(2),
            dpi: 72.0,
        },
    )
    .unwrap();
    assert_eq!(one.pages.len(), 1);
    assert_eq!(one.pages[0].name, "Page 3");
    assert_eq!(one.shapes.size, (100, 200));
    assert!(
        import_bytes(
            pdf,
            &PdfOptions {
                pages: PageChoice::One(3),
                dpi: 72.0
            }
        )
        .is_err()
    );
}

#[test]
fn encrypted_files_are_refused_with_a_message() {
    let objs = vec![
        s("<< /Type /Catalog /Pages 2 0 R >>"),
        s("<< /Type /Pages /Kids [] /Count 0 >>"),
        s("<< /Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4 >>"),
    ];
    let pdf = pdf_with_trailer(&objs, b"/Encrypt 3 0 R ");
    let e = import_bytes(pdf, &opts72()).err().unwrap().to_string();
    assert!(e.contains("encrypted"), "{e}");
    // /EncryptMetadata alone is not encryption.
    assert!(!encrypted(b"<< /EncryptMetadata false >>"));
}

#[test]
fn not_a_pdf_and_empty_files_are_errors() {
    assert!(import_bytes(b"hello".to_vec(), &opts72()).is_err());
    assert!(import_bytes(Vec::new(), &opts72()).is_err());
    assert!(import_bytes(b"%PDF-1.4\n".to_vec(), &opts72()).is_err());
    // PostScript (EPS, or a vector file saved without PDF compatibility) says so.
    // is read by the PostScript reader: an empty one opens with a note.
    let e = import_bytes(b"%!PS-3.0 EPSF-3.0\n".to_vec(), &opts72()).unwrap();
    assert!(
        e.shapes.notes.iter().any(|n| n.contains("no drawing")),
        "{:?}",
        e.shapes.notes
    );
}

#[test]
fn postscript_names_give_families_and_styles() {
    let (f, b, i) = families_of(Some("ABCDEF+DejaVuSans-BoldOblique"));
    assert_eq!(f, vec!["DejaVuSans".to_string()]);
    assert!(b && i);
    let (f, b, i) = families_of(Some("TimesNewRomanPSMT"));
    assert!(f.contains(&"Times New Roman".to_string()));
    assert!(!b && !i);
    let (f, _, _) = families_of(Some("GaramondPSMT"));
    assert_eq!(f, vec!["GaramondPSMT".to_string(), "Garamond".to_string()]);
    let (f, _, _) = families_of(Some("Helvetica-Bold"));
    assert!(f.contains(&"Liberation Sans".to_string()));
    let (f, _, _) = families_of(Some("\u{1}\u{2}"));
    assert!(f.iter().all(|s| !s.contains('\u{1}')));
}

/// Hostile structures: self-referencing pages and forms, very deep nesting, objects that claim
/// huge lengths. None may panic or hang; each either imports or is an error.
#[test]
fn hostile_pdfs_import_or_fail_without_a_panic() {
    let cases: Vec<Vec<u8>> = vec![
        // A page tree that lists itself.
        pdf_of(&[
            s("<< /Type /Catalog /Pages 2 0 R >>"),
            s("<< /Type /Pages /Kids [2 0 R 3 0 R] /Count 2 >>"),
            s("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
        ]),
        // A form that draws itself.
        one_page(
            b"/X1 Do",
            "/XObject << /X1 5 0 R >>",
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /X1 5 0 R >> >>",
                b"0 g 0 0 10 10 re f /X1 Do",
            )],
        ),
        // 5000 nested saves and clips.
        one_page(&b"q 0 0 100 100 re W n ".repeat(5000), "", vec![]),
        // A stream that claims to be a terabyte long.
        pdf_of(&[
            s("<< /Type /Catalog /Pages 2 0 R >>"),
            s("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            s("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>"),
            s("<< /Length 1000000000000 >>\nstream\n0 g 0 0 5 5 re f\nendstream"),
        ]),
        // Deeply nested arrays.
        one_page(
            b"",
            &format!("/X {}{}", "[".repeat(20_000), "]".repeat(20_000)),
            vec![],
        ),
        // A media box of absurd size and one of zero size.
        pdf_of(&[
            s("<< /Type /Catalog /Pages 2 0 R >>"),
            s("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
            s("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1e30 1e30] >>"),
            s("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 0 0] >>"),
        ]),
        // An image that claims a billion pixels.
        one_page(
            b"q 10 0 0 10 0 0 cm /Im1 Do Q",
            "/XObject << /Im1 5 0 R >>",
            vec![stream(
                "/Type /XObject /Subtype /Image /Width 100000 /Height 100000 /ColorSpace /DeviceRGB /BitsPerComponent 8",
                b"\x00\x01\x02",
            )],
        ),
        // Non-finite and huge numbers in paths and the text matrix.
        one_page(
            b"0 g 1e38 1e38 m 1e38 -1e38 l 0 0 l h f BT /F1 1e30 Tf (A) Tj ET",
            "/Font << /F1 5 0 R >>",
            vec![s("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")],
        ),
    ];
    for (i, pdf) in cases.into_iter().enumerate() {
        let start = std::time::Instant::now();
        let r = std::panic::catch_unwind(|| import_bytes(pdf, &opts72()));
        assert!(r.is_ok(), "case {i} panicked");
        assert!(start.elapsed().as_secs() < 20, "case {i} took too long");
    }
}

/// Bit flips, truncations and garbage on a valid file with paths, text, a picture, a clip and a
/// shading: never a panic.
#[test]
fn damaged_pdfs_never_panic() {
    let pixels: Vec<u8> = (0..4 * 4 * 3).map(|i| (i * 5) as u8).collect();
    let good = one_page(
        b"q 0 0 m 100 0 l 50 80 l h W n /Pattern cs /P0 scn 0 0 200 100 re f Q \
          BT /F1 20 Tf 10 40 Td (Hello) Tj ET q 80 0 0 40 10 20 cm /Im1 Do Q",
        "/Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >> /Pattern << /P0 7 0 R >>",
        vec![
            s("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8",
                &pixels,
            ),
            s(
                "<< /PatternType 2 /Shading << /ShadingType 3 /ColorSpace /DeviceRGB \
               /Coords [50 50 0 50 50 40] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 1 0] \
               /C1 [0 1 1] /N 1 >> >> >>",
            ),
        ],
    );
    assert!(import_bytes(good.clone(), &opts72()).is_ok());
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for case in 0..300 {
        let mut d = good.clone();
        match case % 3 {
            0 => {
                for _ in 0..1 + next() % 8 {
                    let at = (next() as usize) % d.len();
                    d[at] ^= 1 << (next() % 8);
                }
            }
            1 => d.truncate((next() as usize) % d.len()),
            _ => {
                let at = (next() as usize) % d.len();
                let junk: Vec<u8> = (0..1 + next() % 64).map(|_| next() as u8).collect();
                d.splice(at..at, junk);
            }
        }
        let r = std::panic::catch_unwind(|| import_bytes(d, &opts72()));
        assert!(r.is_ok(), "case {case} panicked");
    }
}
