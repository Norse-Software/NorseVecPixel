use super::*;
use crate::pdf_import::{Kind, kind};

fn eps(body: &str) -> Vec<u8> {
    format!("%!PS-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 100\n%%EndComments\n{body}\nshowpage\n")
        .into_bytes()
}

fn run(body: &str) -> PdfDrawing {
    import(&eps(body), &PdfOptions::default()).unwrap()
}

fn shapes(items: &[SvgItem], out: &mut Vec<VectorData>) {
    for it in items {
        match it {
            SvgItem::Shape(s) => out.push(s.data.clone()),
            SvgItem::Group(g) => shapes(&g.children, out),
            _ => {}
        }
    }
}

fn all_shapes(d: &PdfDrawing) -> Vec<VectorData> {
    let mut v = Vec::new();
    shapes(&d.shapes.items, &mut v);
    v
}

fn texts(items: &[SvgItem], out: &mut Vec<String>) {
    for it in items {
        match it {
            SvgItem::Text(t) => out.push(t.chunks[0].data.text.clone()),
            SvgItem::Group(g) => texts(&g.children, out),
            _ => {}
        }
    }
}

#[test]
fn a_filled_rectangle_is_a_shape_with_its_colour_and_the_canvas_is_the_bounding_box() {
    let d = run(
        "1 0 0 setrgbcolor 10 10 moveto 110 10 lineto 110 60 lineto 10 60 lineto closepath fill",
    );
    // 200 x 100 points at 96 dpi.
    assert_eq!(d.shapes.size, (267, 133));
    let s = all_shapes(&d);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].fill, Some(Paint::Solid([255, 0, 0, 255])));
    // The y axis is flipped: the point (10, 10) is near the bottom of the page.
    let n = &s[0].paths[0].nodes;
    assert!((n[0].x - 10.0 * 96.0 / 72.0).abs() < 0.01, "{n:?}");
    assert!(
        (n[0].y - (100.0 - 10.0) * 96.0 / 72.0).abs() < 0.01,
        "{n:?}"
    );
    assert_eq!(kind(&eps("")), Kind::PostScript);
}

#[test]
fn definitions_procedures_and_loops_run() {
    let d = run(
        "/box { moveto 10 0 rlineto 0 10 rlineto -10 0 rlineto closepath fill } def \
         0 1 4 { 20 mul 5 exch 5 box } for \
         3 { 100 50 box } repeat \
         true { 150 80 box } if \
         false { 1 1 box } { 160 80 box } ifelse",
    );
    assert_eq!(all_shapes(&d).len(), 5 + 3 + 1 + 1);
    assert!(d.shapes.notes.is_empty(), "{:?}", d.shapes.notes);
}

#[test]
fn arithmetic_stack_arrays_dicts_and_strings() {
    let d = run("/a [ 1 2 3 4 ] def \
         a 2 get 5 mul 7 add 3 idiv /v exch def \
         << /k 40 >> begin k 20 moveto end \
         v 20 lineto \
         (abc) length 10 mul 50 lineto \
         1 2 3 3 1 roll pop pop pop \
         10 3 mod 20 lineto \
         closepath fill");
    let s = all_shapes(&d);
    assert_eq!(s.len(), 1);
    let n = &s[0].paths[0].nodes;
    let k = 96.0 / 72.0;
    // 3 * 5 + 7 = 22, 22 idiv 3 = 7.
    assert!((n[1].x - 7.0 * k).abs() < 0.01, "{n:?}");
    assert!((n[0].x - 40.0 * k).abs() < 0.01);
    assert!((n[2].x - 30.0 * k).abs() < 0.01);
    assert!((n[3].x - 1.0 * k).abs() < 0.01);
}

#[test]
fn a_fill_and_a_stroke_of_the_same_path_make_one_shape() {
    let d = run(
        "0 0 1 setrgbcolor 2 setlinewidth 1 setlinecap 20 20 moveto 80 20 lineto 80 60 lineto closepath \
         gsave fill grestore 1 0 0 setrgbcolor [4 2] 1 setdash stroke",
    );
    let s = all_shapes(&d);
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].fill, Some(Paint::Solid([0, 0, 255, 255])));
    let st = s[0].stroke.as_ref().unwrap();
    assert_eq!(st.paint, Paint::Solid([255, 0, 0, 255]));
    assert!((st.width - 2.0 * 96.0 / 72.0).abs() < 0.01);
    assert_eq!(st.cap, LineCap::Round);
    assert_eq!(st.dash.len(), 2);
}

#[test]
fn curves_arcs_and_the_matrix_operators() {
    let d = run(
        "gsave 100 50 translate 2 2 scale 30 rotate 0 0 10 0 360 arc closepath fill grestore \
         10 10 moveto 20 40 60 40 70 10 curveto stroke",
    );
    let s = all_shapes(&d);
    assert_eq!(s.len(), 2);
    // A full circle is four cubic pieces: four nodes plus the closing one.
    assert!(s[0].paths[0].nodes.len() >= 4);
    let c = &s[0].paths[0];
    let (mut x0, mut x1) = (f32::MAX, f32::MIN);
    for n in &c.nodes {
        x0 = x0.min(n.x);
        x1 = x1.max(n.x);
    }
    // Radius 10 scaled by 2 and by 96/72, turned 30 degrees: the four nodes span 2 r cos(30).
    assert!(
        (x1 - x0 - 2.0 * 10.0 * 2.0 * 96.0 / 72.0 * 0.866).abs() < 2.0,
        "{x0} {x1}"
    );
    assert!(s[1].stroke.is_some() && s[1].fill.is_none());
}

#[test]
fn clip_paths_become_masks_and_end_with_grestore() {
    let d = run(
        "gsave 20 20 moveto 60 20 lineto 40 70 lineto closepath clip \
         0 0 200 100 rectfill grestore 1 0 0 setrgbcolor 150 10 20 20 rectfill",
    );
    fn find(items: &[SvgItem]) -> (usize, usize) {
        let (mut masks, mut plain) = (0, 0);
        for it in items {
            if let SvgItem::Group(g) = it {
                if g.mask.is_some() {
                    masks += 1;
                    plain += g
                        .children
                        .iter()
                        .filter(|c| matches!(c, SvgItem::Shape(_)))
                        .count();
                } else {
                    let (m, p) = find(&g.children);
                    masks += m;
                    plain += p;
                }
            } else if matches!(it, SvgItem::Shape(_)) {
                plain += 1;
            }
        }
        (masks, plain)
    }
    let (masks, plain) = find(&d.shapes.items);
    assert_eq!(masks, 1);
    // The rectangle inside the clip, and the red one after grestore.
    assert_eq!(plain, 2);
}

#[test]
fn an_axial_and_a_radial_shading_become_gradients() {
    let d = run("gsave 0 0 200 100 rectclip \
         << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] \
            /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill grestore \
         gsave 0 0 200 100 rectclip \
         << /ShadingType 3 /ColorSpace /DeviceGray /Coords [100 50 0 100 50 50] \
            /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] \
              /Functions [ << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> \
                           << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> ] >> >> shfill grestore");
    let s = all_shapes(&d);
    assert_eq!(s.len(), 2);
    match &s[0].fill {
        Some(Paint::Linear {
            from, to, stops, ..
        }) => {
            assert!(to.0 > from.0 + 200.0);
            assert_eq!(stops.first().unwrap().color, [255, 0, 0, 255]);
            assert_eq!(stops.last().unwrap().color, [0, 0, 255, 255]);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(s[1].fill, Some(Paint::Radial { .. })));
}

#[test]
fn show_makes_an_editable_text_line() {
    let d = run(
        "/Helvetica-Bold findfont 12 scalefont setfont 0 0.5 0 setrgbcolor 20 30 moveto (Hello world) show",
    );
    let mut t = Vec::new();
    texts(&d.shapes.items, &mut t);
    assert_eq!(t, vec!["Hello world".to_string()]);
    let item = match &d.shapes.items[0] {
        SvgItem::Group(g) => &g.children[0],
        _ => panic!(),
    };
    let SvgItem::Text(tx) = item else { panic!() };
    assert!(tx.chunks[0].data.bold);
    assert!((tx.chunks[0].data.size - 16.0).abs() < 0.01);
    assert_eq!(tx.chunks[0].data.color, [0, 128, 0, 255]);
}

#[test]
fn cmyk_hsb_and_short_operator_names() {
    let d = run(
        "/m /moveto load def /l /lineto load def /f /fill load def /k { setcmykcolor } bind def \
         0 1 1 0 k 10 10 m 50 10 l 50 50 l f \
         0.5 1 1 sethsbcolor 60 10 m 90 10 l 90 50 l f",
    );
    let s = all_shapes(&d);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].fill, Some(Paint::Solid([255, 0, 0, 255])));
    assert_eq!(s[1].fill, Some(Paint::Solid([0, 255, 255, 255])));
}

#[test]
fn a_dos_eps_header_is_skipped_and_the_preview_is_ignored() {
    let ps = eps("0 setgray 0 0 50 50 rectfill");
    let mut data = vec![0xC5, 0xD0, 0xD3, 0xC6];
    data.extend(32u32.to_le_bytes());
    data.extend((ps.len() as u32).to_le_bytes());
    data.extend([0u8; 20]);
    let off = data.len();
    assert_eq!(off, 32);
    data.extend(&ps);
    data.extend(b"\x00\x01\x02 trailing preview bytes");
    assert_eq!(kind(&data), Kind::PostScript);
    let d = import(&data, &PdfOptions::default()).unwrap();
    assert_eq!(all_shapes(&d).len(), 1);
}

#[test]
fn the_dispatch_by_content_reaches_the_reader() {
    let d =
        crate::pdf_import::import_bytes(eps("0 0 10 10 rectfill"), &PdfOptions::default()).unwrap();
    assert_eq!(all_shapes(&d).len(), 1);
    assert_eq!(d.page_count, 1);
    assert_eq!(d.pages.len(), 1);
}

#[test]
fn images_are_skipped_with_a_note_and_the_drawing_goes_on() {
    let d = run(
        "/picstr 12 string def gsave 50 50 scale 4 4 8 [4 0 0 4 0 0] { currentfile picstr readhexstring pop } false 3 colorimage \
         FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000FF0000 grestore \
         0 0 10 10 rectfill",
    );
    assert!(!all_shapes(&d).is_empty());
    assert!(
        d.shapes
            .notes
            .iter()
            .any(|n| n.contains("not supported") || n.contains("Pictures"))
    );
}

#[test]
fn file_and_system_operators_are_refused_and_noted() {
    let d = run(
        "(/etc/passwd) (r) file pop (/tmp/vecpixel-ps-test-file) deletefile \
         (x) (w) file /f exch def (ls) system \
         0 0 10 10 rectfill",
    );
    assert_eq!(all_shapes(&d).len(), 1);
    assert!(
        d.shapes
            .notes
            .iter()
            .any(|n| n.contains("'file'") || n.contains("'deletefile'")),
        "{:?}",
        d.shapes.notes
    );
    assert!(!std::path::Path::new("/tmp/vecpixel-ps-test-file").exists());
}

#[test]
fn an_endless_loop_stops_at_the_step_limit() {
    let t = std::time::Instant::now();
    let d = run("0 0 10 10 rectfill { 1 pop } loop");
    assert_eq!(all_shapes(&d).len(), 1);
    assert!(
        d.shapes.notes.iter().any(|n| n.contains("more commands")),
        "{:?}",
        d.shapes.notes
    );
    assert!(t.elapsed().as_secs() < 25, "{:?}", t.elapsed());
}

#[test]
fn recursion_memory_and_stack_bombs_end_with_errors() {
    // Runaway recursion, an array bomb, a string bomb, a stack bomb, a dict bomb.
    for body in [
        "/f { f f } def f",
        "/f { 1 f } def f",
        "1000000000 array pop",
        "/a 10000000 array def /b 10000000 array def /c 10000000 array def /d 10000000 array def",
        "{ 1 } loop",
        "0 1 100000 { dup } for",
        "/s 100 string def 1 1 100000 { s cvs pop } for",
        "[ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [ [",
        "{ { { { { { { { { { { { { { { { { { { { { {",
        "10000000 { 1 dict pop } repeat",
        "100000 { gsave } repeat",
        "100000 { 0 0 moveto 1 1 lineto } repeat 0 0 1 1 rectfill",
    ] {
        let t = std::time::Instant::now();
        let d = import(&eps(body), &PdfOptions::default());
        assert!(d.is_ok(), "{body}");
        assert!(t.elapsed().as_secs() < 25, "{body}: {:?}", t.elapsed());
    }
}

#[test]
fn hostile_numbers_and_operators_do_not_panic() {
    let d = run(
        "1e308 1e308 mul 0 moveto 1e300 1e300 lineto 0 0 0 0 0 arc nan inf 1 0 div \
         -1 sqrt 0 0 0 0 0 arcto 1 1 1 1 1 1 curveto 99999999999 99999999999 moveto \
         [ 1 2 3 4 5 6 ] concat [0 0 0 0 0 0] concat 0 0 moveto 1 1 lineto fill \
         100 100 scale 1e-300 1e-300 scale 3 4 moveto 5 6 lineto stroke \
         -5 array 99999999999999999999 string (a) 1000000 getinterval",
    );
    let _ = d;
}

#[test]
fn the_bounding_box_picks_the_canvas_and_a_huge_one_is_refused() {
    let d = import(
        b"%!PS-3.0 EPSF-3.0\n%%BoundingBox: 100 200 300 250\n1 0 0 setrgbcolor 100 200 200 50 rectfill\n",
        &PdfOptions::default(),
    )
    .unwrap();
    assert_eq!(d.shapes.size, (267, 67));
    let s = all_shapes(&d);
    assert!((s[0].paths[0].nodes[0].x).abs() < 0.01);
    assert!(
        import(
            b"%!PS-3.0\n%%BoundingBox: 0 0 900000 900000\n",
            &PdfOptions::default()
        )
        .is_err()
    );
    // No bounding box: US letter.
    let d = import(b"%!PS\n0 0 10 10 rectfill\n", &PdfOptions::default()).unwrap();
    assert_eq!(d.shapes.size, (816, 1056));
}

#[test]
fn damaged_files_never_panic_and_end_quickly() {
    let base = eps(
        "/box { moveto 10 0 rlineto 0 10 rlineto -10 0 rlineto closepath fill } def \
         1 0 0 setrgbcolor 0 1 9 { 10 mul 5 box } for gsave 10 10 40 40 rectclip \
         << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill grestore \
         /Times-Roman findfont 10 scalefont setfont 10 10 moveto (Hi) show",
    );
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let t = std::time::Instant::now();
    for _ in 0..400 {
        let mut b = base.clone();
        for _ in 0..1 + next() % 6 {
            let i = (next() as usize) % b.len();
            match next() % 3 {
                0 => b[i] ^= 1 << (next() % 8),
                1 => b[i] = next() as u8,
                _ => {
                    let j = ((next() as usize) % b.len()).max(i);
                    b.drain(i..j.min(i + 20));
                }
            }
        }
        let _ = import(&b, &PdfOptions::default());
    }
    // Truncations and garbage.
    for n in 0..base.len().min(400) {
        let _ = import(&base[..n], &PdfOptions::default());
    }
    let _ = import(
        &[
            b'%', b'!', b'P', b'S', 0xff, 0xfe, 0, 1, 2, 3, b'(', b'<', b'{',
        ],
        &PdfOptions::default(),
    );
    assert!(t.elapsed().as_secs() < 60, "{:?}", t.elapsed());
}

#[test]
fn an_eexec_font_section_is_skipped() {
    let d = run(
        "currentfile eexec \u{1}\u{2}\u{3} (unbalanced ( bytes { [ << \n0000000000000000\ncleartomark\n\
         0 0 20 20 rectfill",
    );
    assert_eq!(all_shapes(&d).len(), 1);
}

/// 150 000 path operators interpreted and built into shapes; the numbers go in the report.
#[test]
#[ignore = "timing"]
fn perfstudy_ps_import() {
    let mut body = String::from("/m /moveto load def /l /lineto load def /f /fill load def\n");
    for i in 0..30_000 {
        let (x, y) = ((i % 200) as f64, (i / 200) as f64 % 100.0);
        body.push_str(&format!(
            "0.{} 0.2 0.3 setrgbcolor {x} {y} m {} {y} l {} {} l f\n",
            i % 10,
            x + 5.0,
            x + 2.0,
            y + 5.0
        ));
    }
    let data = eps(&body);
    let t = std::time::Instant::now();
    let d = import(&data, &PdfOptions::default()).unwrap();
    let parse = t.elapsed();
    println!(
        "PostScript: {} bytes, {} shapes in {parse:?}",
        data.len(),
        all_shapes(&d).len()
    );
}
