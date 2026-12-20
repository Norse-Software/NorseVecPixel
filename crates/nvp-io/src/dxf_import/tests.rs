use super::*;
use crate::pdf_import::{Kind, kind};

/// A DXF file: header variables, tables, blocks and entities, each given as raw group text.
fn dxf(header: &str, tables: &str, blocks: &str, entities: &str) -> Vec<u8> {
    format!(
        "0\nSECTION\n2\nHEADER\n{header}0\nENDSEC\n0\nSECTION\n2\nTABLES\n{tables}0\nENDSEC\n\
         0\nSECTION\n2\nBLOCKS\n{blocks}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n"
    )
    .into_bytes()
}

fn simple(entities: &str) -> Vec<u8> {
    dxf("9\n$INSUNITS\n70\n1\n", "", "", entities)
}

fn line(layer: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    format!("0\nLINE\n8\n{layer}\n10\n{x0}\n20\n{y0}\n30\n0\n11\n{x1}\n21\n{y1}\n31\n0\n")
}

fn load(data: &[u8]) -> PdfDrawing {
    import(data, &PdfOptions::default()).unwrap()
}

fn shapes(items: &[SvgItem], out: &mut Vec<(String, VectorData)>) {
    for it in items {
        match it {
            SvgItem::Shape(s) => out.push((s.name.clone(), s.data.clone())),
            SvgItem::Group(g) => shapes(&g.children, out),
            _ => {}
        }
    }
}

fn all(d: &PdfDrawing) -> Vec<(String, VectorData)> {
    let mut v = Vec::new();
    shapes(&d.shapes.items, &mut v);
    v
}

fn group_names(d: &PdfDrawing) -> Vec<String> {
    d.shapes
        .items
        .iter()
        .filter_map(|i| match i {
            SvgItem::Group(g) => Some(g.name.clone()),
            _ => None,
        })
        .collect()
}

fn bounds(d: &VectorData) -> (f32, f32, f32, f32) {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &d.paths {
        for n in &p.nodes {
            x0 = x0.min(n.x);
            y0 = y0.min(n.y);
            x1 = x1.max(n.x);
            y1 = y1.max(n.y);
        }
    }
    (x0, y0, x1, y1)
}

#[test]
fn sniffing_and_the_dispatch() {
    let d = simple(&line("0", 0.0, 0.0, 100.0, 50.0));
    assert!(sniff(&d));
    assert_eq!(kind(&d), Kind::Dxf);
    assert!(!sniff(b"%PDF-1.4"));
    assert!(!sniff(b"hello world\nthis is not a DXF file"));
    assert!(sniff(b"999\nmade by a program\n0\nSECTION\n2\nENTITIES\n"));
    let r = crate::pdf_import::import_bytes(d, &PdfOptions::default()).unwrap();
    assert_eq!(r.page_count, 1);
}

#[test]
fn a_line_in_inches_is_sized_by_the_resolution_and_flipped() {
    let d = load(&simple(&line("Walls", 0.0, 0.0, 10.0, 5.0)));
    // 10 inches at 96 dpi = 960 px (plus the margins).
    assert_eq!(d.shapes.size, (960 + 40, 480 + 40));
    let s = all(&d);
    assert_eq!(s.len(), 1);
    assert_eq!(group_names(&d), vec!["Walls".to_string()]);
    let n = &s[0].1.paths[0].nodes;
    // (0,0) is the bottom-left: large y in the page.
    assert!(
        (n[0].x - 20.0).abs() < 0.01 && (n[0].y - 500.0).abs() < 0.01,
        "{n:?}"
    );
    assert!(
        (n[1].x - 980.0).abs() < 0.01 && (n[1].y - 20.0).abs() < 0.01,
        "{n:?}"
    );
    assert!(s[0].1.stroke.is_some() && s[0].1.fill.is_none());
    let d2 = import(
        &simple(&line("0", 0.0, 0.0, 10.0, 5.0)),
        &PdfOptions {
            dpi: 192.0,
            ..PdfOptions::default()
        },
    )
    .unwrap();
    assert_eq!(d2.shapes.size.0, 1920 + 40);
}

#[test]
fn millimetres_and_unitless_drawings_are_sized_sensibly() {
    // 100 mm = 3.937 in = 378 px at 96 dpi.
    let mm = dxf(
        "9\n$INSUNITS\n70\n4\n",
        "",
        "",
        &line("0", 0.0, 0.0, 100.0, 10.0),
    );
    let d = load(&mm);
    assert!((d.shapes.size.0 as f64 - (100.0 / 25.4 * 96.0 + 40.0)).abs() <= 1.5);
    // No units: one unit is a pixel.
    let un = dxf("", "", "", &line("0", 0.0, 0.0, 400.0, 100.0));
    assert_eq!(load(&un).shapes.size.0, 440);
    // A tiny unitless drawing is fitted, with a note.
    let tiny = dxf("", "", "", &line("0", 0.0, 0.0, 2.0, 1.0));
    let d = load(&tiny);
    assert!(d.shapes.size.0 > 1000);
    assert!(
        d.shapes.notes.iter().any(|n| n.contains("fitted")),
        "{:?}",
        d.shapes.notes
    );
}

#[test]
fn polylines_with_bulges_circles_arcs_and_ellipses() {
    let lw = "0\nLWPOLYLINE\n8\nA\n90\n4\n70\n1\n10\n0\n20\n0\n10\n100\n20\n0\n42\n1\n10\n100\n20\n100\n10\n0\n20\n100\n";
    let circle = "0\nCIRCLE\n8\nA\n10\n300\n20\n50\n40\n50\n";
    let arc = "0\nARC\n8\nA\n10\n500\n20\n50\n40\n50\n50\n0\n51\n90\n";
    let ell =
        "0\nELLIPSE\n8\nA\n10\n700\n20\n50\n11\n60\n21\n0\n40\n0.5\n41\n0\n42\n6.283185307179586\n";
    let d = load(&dxf(
        "9\n$INSUNITS\n70\n4\n",
        "",
        "",
        &format!("{lw}{circle}{arc}{ell}"),
    ));
    let k = 96.0f32 / 25.4;
    let s = all(&d);
    assert_eq!(s.len(), 4);
    // The bulge of 1 is a half circle: the first segment is a curve.
    assert!(s[0].1.paths[0].closed);
    assert!(
        s[0].1.paths[0]
            .nodes
            .iter()
            .any(|n| n.h_in.is_some() || n.h_out.is_some())
    );
    // The circle: bounds are 100 px (inches * 96... units are inches): 100 units * 96.
    let (x0, y0, x1, y1) = bounds(&s[1].1);
    assert!(((x1 - x0) - 100.0 * k).abs() < 2.0, "{x0} {x1}");
    assert!(((y1 - y0) - 100.0 * k).abs() < 2.0);
    assert!(s[1].1.paths[0].closed);
    // The quarter arc is open and as wide as the radius.
    assert!(!s[2].1.paths[0].closed);
    let (x0, _, x1, _) = bounds(&s[2].1);
    assert!(((x1 - x0) - 50.0 * k).abs() < 3.0, "{x0} {x1}");
    // The ellipse: 120 wide, 60 tall.
    let (x0, y0, x1, y1) = bounds(&s[3].1);
    assert!(((x1 - x0) - 120.0 * k).abs() < 4.0);
    assert!(((y1 - y0) - 60.0 * k).abs() < 4.0);
}

#[test]
fn layers_become_groups_and_colours_and_frozen_layers_follow_the_tables() {
    let tables = "0\nTABLE\n2\nLAYER\n\
        0\nLAYER\n2\nRed\n70\n0\n62\n1\n6\nCONTINUOUS\n\
        0\nLAYER\n2\nHidden\n70\n1\n62\n3\n6\nCONTINUOUS\n\
        0\nLAYER\n2\nBlue\n70\n0\n62\n5\n6\nCONTINUOUS\n0\nENDTAB\n";
    let ents = format!(
        "{}{}{}0\nLINE\n8\nBlue\n62\n3\n10\n0\n20\n9\n11\n5\n21\n9\n0\nLINE\n8\nBlue\n420\n16711680\n10\n0\n20\n8\n11\n5\n21\n8\n",
        line("Red", 0.0, 0.0, 10.0, 0.0),
        line("Hidden", 0.0, 1.0, 10.0, 1.0),
        line("Blue", 0.0, 2.0, 10.0, 2.0)
    );
    let d = load(&dxf("9\n$INSUNITS\n70\n1\n", tables, "", &ents));
    assert_eq!(group_names(&d), vec!["Red".to_string(), "Blue".to_string()]);
    let s = all(&d);
    assert_eq!(s.len(), 4);
    let col = |i: usize| match &s[i].1.stroke.as_ref().unwrap().paint {
        Paint::Solid(c) => [c[0], c[1], c[2]],
        _ => panic!(),
    };
    assert_eq!(col(0), [255, 0, 0]);
    assert_eq!(col(1), [0, 0, 255]);
    // ACI 3 on the entity and a true colour.
    assert_eq!(col(2), [0, 255, 0]);
    assert_eq!(col(3), [255, 0, 0]);
}

#[test]
fn the_index_colours_follow_the_palette_structure() {
    assert_eq!(aci_rgb(1), [255, 0, 0]);
    assert_eq!(aci_rgb(10), [255, 0, 0]);
    assert_eq!(aci_rgb(11), [255, 128, 128]);
    assert_eq!(aci_rgb(12), [204, 0, 0]);
    assert_eq!(aci_rgb(7), [0, 0, 0]);
    assert_eq!(aci_rgb(250), [51, 51, 51]);
    // Every index has a colour and none panics.
    for i in 0..400 {
        let _ = aci_rgb(i);
    }
}

#[test]
fn blocks_are_inserted_with_scale_rotation_and_arrays() {
    let blocks = "0\nBLOCK\n2\nSQ\n10\n0\n20\n0\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n0\nLINE\n8\n0\n10\n10\n20\n0\n11\n10\n21\n10\n0\nENDBLK\n";
    let ents = "0\nINSERT\n2\nSQ\n8\nPlan\n10\n100\n20\n100\n41\n2\n42\n2\n50\n90\n\
                0\nINSERT\n2\nSQ\n8\nPlan\n10\n0\n20\n0\n70\n3\n71\n2\n44\n20\n45\n20\n";
    let d = load(&dxf("9\n$INSUNITS\n70\n4\n", "", blocks, ents));
    let s = all(&d);
    // 2 lines in the first insert, 2 x 6 in the array.
    assert_eq!(s.len(), 2 + 12);
    assert_eq!(
        group_names(&d),
        vec!["Plan".to_string()],
        "block layer 0 takes the insert's layer"
    );
    // The first inserted line, scaled by 2 and turned 90 degrees: from (100,100) up to (100,120).
    let b = bounds(&s[0].1);
    let k = 96.0 / 25.4;
    assert!(
        ((b.3 - b.1) as f64 - 20.0 * k).abs() < 0.5 && ((b.2 - b.0) as f64) < 0.5,
        "{b:?}"
    );
}

#[test]
fn nested_blocks_and_a_block_that_inserts_itself_end() {
    let blocks = "0\nBLOCK\n2\nA\n10\n0\n20\n0\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n\
        0\nINSERT\n2\nA\n8\n0\n10\n1\n20\n0\n70\n10\n71\n10\n44\n1\n45\n1\n0\nENDBLK\n";
    let ents = "0\nINSERT\n2\nA\n8\n0\n10\n0\n20\n0\n70\n100\n71\n100\n44\n3\n45\n3\n";
    let t = std::time::Instant::now();
    let d = import(&dxf("", "", blocks, ents), &PdfOptions::default());
    assert!(d.is_ok());
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    // Two blocks that insert each other.
    let blocks = "0\nBLOCK\n2\nA\n10\n0\n20\n0\n0\nINSERT\n2\nB\n8\n0\n10\n0\n20\n0\n70\n50\n71\n50\n44\n1\n45\n1\n0\nENDBLK\n\
        0\nBLOCK\n2\nB\n10\n0\n20\n0\n0\nINSERT\n2\nA\n8\n0\n10\n0\n20\n0\n70\n50\n71\n50\n44\n1\n45\n1\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n0\nENDBLK\n";
    let t = std::time::Instant::now();
    let _ = import(
        &dxf("", "", blocks, ents.replace('A', "B").as_str()),
        &PdfOptions::default(),
    );
    assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
}

#[test]
fn splines_from_control_points_and_from_fit_points() {
    let ctrl = "0\nSPLINE\n8\nS\n70\n8\n71\n3\n72\n8\n73\n4\n\
        40\n0\n40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n40\n1\n\
        10\n0\n20\n0\n10\n30\n20\n100\n10\n70\n20\n100\n10\n100\n20\n0\n";
    let fit =
        "0\nSPLINE\n8\nS\n70\n0\n71\n3\n74\n3\n11\n0\n21\n200\n11\n50\n21\n250\n11\n100\n21\n200\n";
    let d = load(&dxf(
        "9\n$INSUNITS\n70\n4\n",
        "",
        "",
        &format!("{ctrl}{fit}"),
    ));
    let s = all(&d);
    assert_eq!(s.len(), 2);
    // A clamped cubic through (0,0) and (100,0) bulging towards y = 75 (not up to the 100 of
    // the control points).
    let (x0, y0, x1, y1) = bounds(&s[0].1);
    let k = 96.0f32 / 25.4;
    assert!(((x1 - x0) - 100.0 * k).abs() < 1.0, "{x0} {x1}");
    assert!(((y1 - y0) - 75.0 * k).abs() < 2.0, "{y0} {y1}");
    assert!(s[1].1.paths[0].nodes.iter().any(|n| n.h_out.is_some()));
}

#[test]
fn text_and_mtext_become_text_layers() {
    let ents = "0\nTEXT\n8\nT\n10\n10\n20\n10\n40\n2.5\n1\nHello %%p5 %%d\n50\n30\n\
                0\nMTEXT\n8\nT\n10\n10\n20\n40\n40\n2\n1\n{\\fArial|b1;First}\\PSecond \\H2x;line\n";
    let d = load(&simple(&format!(
        "{ents}{}",
        line("T", 0.0, 0.0, 50.0, 50.0)
    )));
    let mut found = Vec::new();
    fn walk(items: &[SvgItem], out: &mut Vec<(String, f32, [f32; 6])>) {
        for i in items {
            match i {
                SvgItem::Text(t) => {
                    out.push((
                        t.chunks[0].data.text.clone(),
                        t.chunks[0].data.size,
                        t.to_page,
                    ));
                }
                SvgItem::Group(g) => walk(&g.children, out),
                _ => {}
            }
        }
    }
    walk(&d.shapes.items, &mut found);
    assert_eq!(found.len(), 3, "{found:?}");
    assert_eq!(found[0].0, "Hello \u{b1}5 \u{b0}");
    // 2.5 units tall = 240 px, the size is a bit more than the cap height.
    assert!((found[0].1 - 2.5 * 96.0 * 1.35).abs() < 0.5);
    // Turned 30 degrees counter-clockwise: the baseline runs up on the page.
    assert!(
        found[0].2[1] < -0.4 && found[0].2[0] > 0.8,
        "{:?}",
        found[0].2
    );
    assert_eq!(found[1].0, "First");
    assert_eq!(found[2].0, "Second line");
}

#[test]
fn solids_and_dimensions_and_unsupported_entities() {
    let blocks =
        "0\nBLOCK\n2\n*D1\n10\n0\n20\n0\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n0\nENDBLK\n";
    let ents = "0\nSOLID\n8\nF\n10\n0\n20\n0\n11\n10\n21\n0\n12\n0\n22\n10\n13\n10\n23\n10\n\
                0\nDIMENSION\n8\nD\n2\n*D1\n\
                0\nHATCH\n8\nH\n0\nIMAGE\n8\nI\n";
    let d = load(&dxf("9\n$INSUNITS\n70\n1\n", "", blocks, ents));
    let s = all(&d);
    assert_eq!(s.len(), 2);
    // The SOLID is filled and a quad in drawing order (swap of the last two corners).
    assert!(s[0].1.fill.is_some() && s[0].1.paths[0].nodes.len() == 4);
    assert!(d.shapes.notes.iter().any(|n| n.contains("Hatch")));
}

#[test]
fn old_style_polylines_with_vertices() {
    let ents = "0\nPOLYLINE\n8\nP\n70\n1\n0\nVERTEX\n8\nP\n10\n0\n20\n0\n0\nVERTEX\n8\nP\n10\n10\n20\n0\n42\n0.5\n\
                0\nVERTEX\n8\nP\n10\n10\n20\n10\n0\nSEQEND\n8\nP\n";
    let d = load(&simple(ents));
    let s = all(&d);
    assert_eq!(s.len(), 1);
    assert!(s[0].1.paths[0].closed);
    assert!(s[0].1.paths[0].nodes.len() >= 4);
}

#[test]
fn many_lines_on_a_layer_are_merged_per_style() {
    let mut ents = String::new();
    for i in 0..2000 {
        ents.push_str(&line(
            "Map",
            i as f64,
            0.0,
            i as f64 + 0.5,
            10.0 + (i % 7) as f64,
        ));
    }
    let d = load(&dxf("", "", "", &ents));
    let s = all(&d);
    assert_eq!(s.len(), 1, "one shape for one style");
    assert_eq!(s[0].1.paths.len(), 2000);
    assert_eq!(s[0].0, "Map lines");
}

#[test]
fn binary_dxf_and_empty_files_are_refused() {
    assert!(import(b"Auto\x43AD Binary DXF\r\n\x1a\x00", &PdfOptions::default()).is_err());
    let e = dxf("", "", "", "");
    assert!(import(&e, &PdfOptions::default()).is_err());
    assert!(import(b"", &PdfOptions::default()).is_err());
}

#[test]
fn hostile_numbers_and_structures() {
    let ents = "0\nLINE\n8\n0\n10\n1e300\n20\n0\n11\n5\n21\n5\n\
        0\nLINE\n8\n0\n10\nnan\n20\ninf\n11\n5\n21\n5\n\
        0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n1e11\n\
        0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n-5\n\
        0\nARC\n8\n0\n10\n0\n20\n0\n40\n5\n50\n0\n51\n0\n\
        0\nELLIPSE\n8\n0\n10\n0\n20\n0\n11\n0\n21\n0\n40\n0\n\
        0\nLWPOLYLINE\n8\n0\n90\n99999\n10\n1\n20\n2\n42\n1e30\n\
        0\nSPLINE\n8\n0\n71\n9999\n73\n3\n72\n9\n40\n0\n40\n0\n40\n0\n10\n0\n20\n0\n\
        0\nINSERT\n2\nNOPE\n8\n0\n\
        0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n1e11\n1\nhuge\n\
        0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\n\\\\\\{{{{\\f\n\
        0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n10\n";
    let d = import(
        &dxf("9\n$INSUNITS\n70\n4\n", "", "", ents),
        &PdfOptions::default(),
    );
    assert!(d.is_ok(), "{:?}", d.err());
    // A group-code line that is not a number, odd line counts, no EOF.
    let _ = import(
        b"0\nSECTION\n2\nENTITIES\nxx\n0\nLINE\n10\n",
        &PdfOptions::default(),
    );
    let _ = import(
        b"0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n1\n20\n2\n11\n3\n21\n4",
        &PdfOptions::default(),
    );
}

#[test]
fn damaged_files_never_panic() {
    let base = dxf(
        "9\n$INSUNITS\n70\n4\n",
        "0\nTABLE\n2\nLAYER\n0\nLAYER\n2\nA\n62\n1\n0\nENDTAB\n",
        "0\nBLOCK\n2\nB\n10\n0\n20\n0\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n5\n21\n5\n0\nENDBLK\n",
        &format!(
            "{}0\nINSERT\n2\nB\n8\nA\n10\n3\n20\n3\n50\n45\n0\nCIRCLE\n8\nA\n10\n5\n20\n5\n40\n3\n\
             0\nLWPOLYLINE\n8\nA\n90\n3\n70\n1\n10\n0\n20\n0\n10\n9\n20\n0\n42\n0.5\n10\n9\n20\n9\n\
             0\nTEXT\n8\nA\n10\n1\n20\n1\n40\n2\n1\nhi\n",
            line("A", 0.0, 0.0, 9.0, 9.0)
        ),
    );
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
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
    for n in 0..base.len().min(500) {
        let _ = import(&base[..n], &PdfOptions::default());
    }
    assert!(t.elapsed().as_secs() < 60, "{:?}", t.elapsed());
}

/// 200 000 separate lines on one layer, then 20 000 on 400 layers: parse and build numbers.
#[test]
#[ignore = "timing"]
fn perfstudy_dxf_import() {
    let mut ents = String::new();
    for i in 0..200_000 {
        ents.push_str(&line(
            "Map",
            (i % 1000) as f64,
            (i / 1000) as f64,
            (i % 1000) as f64 + 0.7,
            (i / 1000) as f64 + 0.4,
        ));
    }
    let data = dxf("9\n$INSUNITS\n70\n4\n", "", "", &ents);
    let t = std::time::Instant::now();
    let d = import(&data, &PdfOptions::default()).unwrap();
    println!(
        "DXF merged: {} bytes, {} shapes in {:?}",
        data.len(),
        all(&d).len(),
        t.elapsed()
    );
    let mut ents = String::new();
    for i in 0..20_000 {
        ents.push_str(&line(
            &format!("L{}", i % 400),
            (i % 100) as f64,
            (i / 100) as f64,
            (i % 100) as f64 + 0.7,
            (i / 100) as f64 + 0.4,
        ));
    }
    let data = dxf("9\n$INSUNITS\n70\n4\n", "", "", &ents);
    let t = std::time::Instant::now();
    let d = import(&data, &PdfOptions::default()).unwrap();
    println!(
        "DXF 400 layers: {} bytes, {} shapes in {:?}",
        data.len(),
        all(&d).len(),
        t.elapsed()
    );
}
