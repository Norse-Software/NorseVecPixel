//! Measurement of how sharp `render_in_view` (the text of the
//! magnified "detail" render) is compared with filling the letters' outlines directly in screen
//! pixels with the same rasteriser. `render_in_view` draws the whole text at (at most) the view's
//! scale and then resamples that picture bilinearly onto the screen, so every non-integer zoom,
//! every rotation and every text box larger than the engine's limits adds a resampling blur.
//! `text_in_the_detail_render_against_outlines_drawn_in_place` is ignored (it prints numbers); run
//! with `cargo test --release -p nvp-text --test view_quality -- --ignored --nocapture`.
//!
//! Plain text in the detail render is no longer drawn by `render_in_view` but filled in place
//! from `coloured_paths` by the same rasteriser as shapes (`nvp-ui/src/detail.rs::text_jobs`).
//! `filled_in_place_is_as_sharp_as_drawing_the_outlines_directly` pins that route: edges differ
//! by at most 8 levels from the outlines drawn straight into the view, and the number of
//! partly covered pixels is within 10 % of it, at fractional scales and turned views too (where
//! `render_in_view` has 116 to 515 % more).

#![allow(clippy::unwrap_used)]

use nvp_core::{TextData, Transform};
use nvp_text::{FontLibrary, outline_paths, render_in_view};

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("fonts/DejaVuSans.ttf").to_vec());
    lib
}

fn text(s: &str, size: f32, width: Option<f32>) -> TextData {
    TextData {
        text: s.into(),
        family: "DejaVu Sans".into(),
        size,
        color: [0, 0, 0, 255],
        box_width: width,
        ..TextData::default()
    }
}

/// The letters' outlines filled straight into the target (what an ideal detail render shows).
fn direct(lib: &FontLibrary, data: &TextData, t: Transform, (tw, th): (u32, u32)) -> Vec<u8> {
    let paths = outline_paths(lib, data, &[], 0).expect("outlines");
    let mut pb = tiny_skia::PathBuilder::new();
    for sp in &paths {
        let n = sp.nodes.len();
        if n == 0 {
            continue;
        }
        pb.move_to(sp.nodes[0].x, sp.nodes[0].y);
        let segs = if sp.closed { n } else { n - 1 };
        for i in 0..segs {
            let (a, b) = (&sp.nodes[i], &sp.nodes[(i + 1) % n]);
            match (a.h_out, b.h_in) {
                (None, None) => pb.line_to(b.x, b.y),
                (o, i2) => {
                    let c1 = o.unwrap_or((a.x, a.y));
                    let c2 = i2.unwrap_or((b.x, b.y));
                    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, b.x, b.y);
                }
            }
        }
        if sp.closed {
            pb.close();
        }
    }
    let path = pb.finish().expect("a path");
    let mut pm = tiny_skia::Pixmap::new(tw, th).unwrap();
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(0, 0, 0, 255);
    pm.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        tiny_skia::Transform::from_row(t.a, t.b, t.c, t.d, t.tx, t.ty),
        None,
    );
    pm.data().chunks(4).map(|p| p[3]).collect()
}

fn via_view(lib: &FontLibrary, data: &TextData, t: Transform, (tw, th): (u32, u32)) -> Vec<u8> {
    let p = render_in_view(lib, data, &[], 0, t, (tw, th))
        .expect("drawn")
        .expect("visible");
    let mut out = vec![0u8; (tw * th) as usize];
    for y in 0..p.height as i32 {
        for x in 0..p.width as i32 {
            let (cx, cy) = (x + p.origin.0, y + p.origin.1);
            if cx >= 0 && cy >= 0 && (cx as u32) < tw && (cy as u32) < th {
                out[(cy as u32 * tw + cx as u32) as usize] =
                    p.rgba[((y * p.width as i32 + x) * 4 + 3) as usize];
            }
        }
    }
    out
}

/// Mean |difference| on pixels where either is partly covered, and the number of partly
/// covered pixels of each (a blurred edge has more of them).
fn compare(got: &[u8], want: &[u8]) -> (f64, usize, usize) {
    let (mut sum, mut n, mut pg, mut pw) = (0.0, 0usize, 0, 0);
    for (g, w) in got.iter().zip(want) {
        let (gp, wp) = (*g > 0 && *g < 255, *w > 0 && *w < 255);
        pg += usize::from(gp);
        pw += usize::from(wp);
        if gp || wp {
            sum += (f64::from(*g) - f64::from(*w)).abs();
            n += 1;
        }
    }
    (sum / n.max(1) as f64, pg, pw)
}

#[test]
#[ignore]
fn text_in_the_detail_render_against_outlines_drawn_in_place() {
    let lib = library();
    let word = text("Illuminating hamburgefonstiv", 24.0, None);
    let long: String = "The quick brown fox jumps over the lazy dog and keeps running. ".repeat(60);
    let para = text(&long, 24.0, Some(1400.0));
    let target = (2400, 1500);
    let cases = [
        (
            "word, 4x",
            &word,
            Transform::scale_about(4.0, 4.0, (0.0, 0.0)),
        ),
        (
            "word, 3.7x",
            &word,
            Transform::scale_about(3.7, 3.7, (0.0, 0.0)),
        ),
        (
            "word, 3.7x turned 10 degrees",
            &word,
            Transform::scale_about(3.7, 3.7, (0.0, 0.0))
                .then(Transform::rotate_about(10.0, (0.0, 0.0)))
                .then(Transform::translate(300.0, 0.0)),
        ),
        (
            "1400 px paragraph, 2x",
            &para,
            Transform::scale_about(2.0, 2.0, (0.0, 0.0)).then(Transform::translate(-400.0, -200.0)),
        ),
        (
            "1400 px paragraph, 8x",
            &para,
            Transform::scale_about(8.0, 8.0, (0.0, 0.0))
                .then(Transform::translate(-4000.0, -2000.0)),
        ),
    ];
    eprintln!(
        "case | mean |diff| on edges (0..255) | partial pixels detail / in place | time of render_in_view"
    );
    for (name, data, t) in cases {
        let want = direct(&lib, data, t, target);
        let started = std::time::Instant::now();
        let got = via_view(&lib, data, t, target);
        let took = started.elapsed();
        let (mean, pg, pw) = compare(&got, &want);
        eprintln!(
            "{name:30} | {mean:6.1} | {pg} / {pw} ({:+.0} %) | {took:?}",
            (pg as f64 / pw.max(1) as f64 - 1.0) * 100.0
        );
    }
}

/// The outlines of `paths` filled with nvp-vector straight into a `target`-sized view.
fn vector_alpha(paths: Vec<nvp_core::SubPath>, t: Transform, (tw, th): (u32, u32)) -> Vec<u8> {
    let data = nvp_core::VectorData {
        paths,
        fill: Some(nvp_core::Paint::Solid([0, 0, 0, 255])),
        stroke: None,
        fill_rule: nvp_core::FillRule::NonZero,
        origin: (0, 0),
        extras: Vec::new(),
        global_fill: None,
        global_stroke: None,
        overprint: false,
        repeater: None,
    };
    let r = nvp_vector::render(&data.transformed(t), Some((0, 0, tw as i32, th as i32)))
        .expect("drawn");
    let mut out = vec![0u8; (tw * th) as usize];
    for y in 0..r.height as i32 {
        for x in 0..r.width as i32 {
            let (cx, cy) = (x + r.origin.0, y + r.origin.1);
            if cx >= 0 && cy >= 0 && (cx as u32) < tw && (cy as u32) < th {
                out[(cy as u32 * tw + cx as u32) as usize] =
                    r.rgba[((y * r.width as i32 + x) * 4 + 3) as usize];
            }
        }
    }
    out
}

#[test]
fn filled_in_place_is_as_sharp_as_drawing_the_outlines_directly() {
    let lib = library();
    let word = text("Illuminating hamburgefonstiv", 24.0, None);
    let target = (1200, 700);
    for scale in [1.0f32, 1.5, 3.7, 8.0] {
        for turn in [0.0f32, 10.0] {
            let t = Transform::scale_about(scale, scale, (0.0, 0.0))
                .then(Transform::rotate_about(turn, (0.0, 0.0)))
                .then(Transform::translate(200.0, 100.0));
            let groups = nvp_text::coloured_paths(&lib, &word, &[], 0).expect("paths");
            assert_eq!(groups.len(), 1, "one colour");
            let got = vector_alpha(groups.into_iter().next().unwrap().1, t, target);
            // The ideal: the outlines through the one function that draws shapes.
            let want = vector_alpha(outline_paths(&lib, &word, &[], 0).unwrap(), t, target);
            let (mean, pg, pw) = compare(&got, &want);
            assert!(pw > 50, "something is drawn at {scale}x");
            assert!(mean <= 8.0, "{scale}x turned {turn}: mean diff {mean}");
            let ratio = pg as f64 / pw as f64;
            assert!(
                (0.9..=1.1).contains(&ratio),
                "{scale}x turned {turn}: partial pixels {pg} / {pw}"
            );
            // And it is nothing like the resampled whole-box picture on edges: that one has
            // more soft pixels at awkward scales.
            if scale == 3.7 {
                let soft = via_view(&lib, &word, t, target);
                let (_, ps, _) = compare(&soft, &want);
                assert!(ps as f64 > pw as f64 * 1.1, "render_in_view is softer");
            }
        }
    }
}

#[test]
fn a_big_paragraph_is_filled_in_place_at_8x_without_enlarging() {
    let lib = library();
    let long: String = "The quick brown fox jumps over the lazy dog and keeps running. ".repeat(60);
    let para = text(&long, 24.0, Some(1400.0));
    let t =
        Transform::scale_about(8.0, 8.0, (0.0, 0.0)).then(Transform::translate(-4000.0, -2000.0));
    let target = (1200, 700);
    let groups = nvp_text::coloured_paths(&lib, &para, &[], 0).expect("paths");
    let got = vector_alpha(groups.into_iter().next().unwrap().1, t, target);
    let want = vector_alpha(outline_paths(&lib, &para, &[], 0).unwrap(), t, target);
    let (mean, pg, pw) = compare(&got, &want);
    assert!(pw > 100);
    assert!(mean <= 8.0, "mean diff {mean}");
    assert!((0.9..=1.1).contains(&(pg as f64 / pw as f64)));
}
