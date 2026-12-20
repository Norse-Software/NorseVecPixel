#![allow(clippy::unwrap_used)]
//! Text fitted to its frame (`TextFit`): the largest size that fits, never below the smallest,
//! the same in every renderer, quick (bundled DejaVu Sans, so the numbers do not depend on the
//! machine's fonts).

use nvp_core::{FrameData, SpanStyle, TextData, TextFit, TextOutline};
use nvp_text::{FontLibrary, fitted_size, render_in, render_in_view, text_layout_in, text_runs};

const FONT: &[u8] = include_bytes!("fonts/DejaVuSans.ttf");

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(FONT.to_vec());
    lib
}

fn caption(s: &str) -> TextData {
    TextData {
        text: s.into(),
        family: "DejaVu Sans".into(),
        size: 100.0,
        align: nvp_core::TextAlign::Center,
        outline: Some(TextOutline {
            width: 8.0,
            color: [0, 0, 0, 255],
        }),
        ..TextData::default()
    }
}

fn frame(w: f32, h: f32, fit: TextFit) -> FrameData {
    let mut f = FrameData::fixed(w, h);
    f.fit = Some(fit);
    f
}

fn fit(min: f32, max: f32, lines: u32) -> TextFit {
    TextFit {
        min_size: min,
        max_size: max,
        max_lines: lines,
        outline_ratio: Some(0.08),
    }
}

/// Whether the text fits at `size` (no fit: the plain frame decides by overflow and lines).
fn fits_plain(lib: &FontLibrary, data: &TextData, w: f32, h: f32, size: f32, lines: u32) -> bool {
    let mut d = data.clone();
    d.size = size;
    let f = FrameData::fixed(w, h);
    let r = render_in(lib, &d, Some(&f)).unwrap();
    let lay = text_layout_in(lib, &d, Some(&f)).unwrap();
    let n = lay.line_count();
    !r.overflow && (lines == 0 || n <= lines as usize)
}

#[test]
fn the_largest_size_that_fits_is_chosen_and_half_a_pixel_more_does_not_fit() {
    let lib = library();
    for (text, w, h) in [
        ("WHEN THE CODE WORKS", 600.0, 150.0),
        ("a", 300.0, 300.0),
        (
            "one two three four five six seven eight nine ten",
            400.0,
            200.0,
        ),
        ("TOP\nTEXT", 500.0, 260.0),
    ] {
        let d = caption(text);
        let f = frame(w, h, fit(8.0, 300.0, 0));
        let size = fitted_size(&lib, &d, &f).unwrap();
        assert!((8.0..=300.0).contains(&size), "{text}: {size}");
        assert!(
            fits_plain(&lib, &d, w, h, size, 0),
            "{text} does not fit at {size}"
        );
        if size < 300.0 {
            assert!(
                !fits_plain(&lib, &d, w, h, size + 0.5, 0),
                "{text} would fit at {} too",
                size + 0.5
            );
        }
    }
}

#[test]
fn a_bigger_box_never_gives_smaller_text() {
    let lib = library();
    let d = caption("ONE DOES NOT SIMPLY WRITE A LONG CAPTION");
    let mut last = 0.0;
    for w in [200.0, 260.0, 340.0, 420.0, 520.0, 700.0, 900.0] {
        let size = fitted_size(&lib, &d, &frame(w, 220.0, fit(6.0, 200.0, 0))).unwrap();
        assert!(size + 1e-3 >= last, "{w}: {size} < {last}");
        last = size;
    }
}

#[test]
fn max_lines_minimum_size_and_long_words() {
    let lib = library();
    let d = caption("one two three four five six");
    let free = fitted_size(&lib, &d, &frame(400.0, 400.0, fit(6.0, 200.0, 0))).unwrap();
    let one = fitted_size(&lib, &d, &frame(400.0, 400.0, fit(6.0, 200.0, 1))).unwrap();
    assert!(one < free);
    assert!(fits_plain(&lib, &d, 400.0, 400.0, one, 1));
    // A word wider than the box at any size above the minimum: the minimum is used.
    let long = caption("Pneumonoultramicroscopicsilicovolcanoconiosis");
    let size = fitted_size(&lib, &long, &frame(100.0, 400.0, fit(20.0, 200.0, 0))).unwrap();
    assert_eq!(size, 20.0);
    // The same word in a box wide enough is not broken.
    let size = fitted_size(&lib, &long, &frame(600.0, 400.0, fit(4.0, 200.0, 0))).unwrap();
    let mut d = long.clone();
    d.size = size;
    let lay = text_layout_in(&lib, &d, Some(&FrameData::fixed(600.0, 400.0))).unwrap();
    assert_eq!(lay.line_count(), 1);
    // Empty text takes the largest size.
    let size = fitted_size(&lib, &caption(""), &frame(100.0, 100.0, fit(4.0, 50.0, 0))).unwrap();
    assert_eq!(size, 50.0);
}

#[test]
fn hostile_fits_and_texts_never_panic() {
    let lib = library();
    let huge = "word ".repeat(2000);
    let rtl = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} hello";
    for text in [huge.as_str(), rtl, "\n\n\n", "\u{0}\u{7}x"] {
        for t in [
            TextFit {
                min_size: f32::NAN,
                max_size: f32::INFINITY,
                max_lines: u32::MAX,
                outline_ratio: Some(f32::NAN),
            },
            TextFit {
                min_size: -1.0,
                max_size: 1e30,
                max_lines: 0,
                outline_ratio: Some(-3.0),
            },
            fit(500.0, 2.0, 3),
        ] {
            let mut f = FrameData::fixed(300.0, 200.0);
            f.fit = Some(t);
            f.sanitize();
            let mut d = caption(text);
            d.sanitize();
            let size = fitted_size(&lib, &d, &f).unwrap();
            assert!(size.is_finite() && size >= nvp_core::MIN_FIT_SIZE);
            let _ = render_in(&lib, &d, Some(&f));
        }
    }
}

#[test]
fn every_renderer_draws_the_fitted_size_and_the_outline_follows() {
    let lib = library();
    let mut d = caption("SAME SIZE EVERYWHERE");
    // A part with its own size keeps its ratio.
    d.apply_style(
        0..4,
        &SpanStyle {
            size: Some(50.0),
            ..Default::default()
        },
    );
    let f = frame(500.0, 140.0, fit(8.0, 200.0, 0));
    let size = fitted_size(&lib, &d, &f).unwrap();
    assert!(size < 100.0);
    // The picture equals the plain frame drawn at the fitted size with the scaled outline, and
    // keeps the stored padding.
    let mut by_hand = d.clone();
    by_hand.size = size;
    by_hand.spans[0].style.size = Some(50.0 * size / 100.0);
    by_hand.outline.as_mut().unwrap().width = 0.08 * size;
    let plain = FrameData::fixed(500.0, 140.0);
    let a = render_in(&lib, &d, Some(&f)).unwrap();
    let b = render_in(&lib, &by_hand, Some(&plain)).unwrap();
    let pad_diff = nvp_text::padding(&d) - nvp_text::padding(&by_hand);
    assert_eq!(a.width, b.width + 2 * pad_diff);
    assert_eq!(a.height, b.height + 2 * pad_diff);
    // Same pixels once the padding difference is taken out.
    let mut same = 0usize;
    let mut total = 0usize;
    for y in 0..b.height {
        for x in 0..b.width {
            let ia = (((y + pad_diff) * a.width + x + pad_diff) * 4) as usize;
            let ib = ((y * b.width + x) * 4) as usize;
            total += 1;
            if a.rgba[ia..ia + 4] == b.rgba[ib..ib + 4] {
                same += 1;
            }
        }
    }
    assert_eq!(same, total);
    // The glyphs handed to PDF have the fitted size.
    let runs = text_runs(&lib, &d, &[&f], 0).unwrap();
    let runs_plain = text_runs(&lib, &by_hand, &[&plain], 0).unwrap();
    assert_eq!(runs.glyphs.len(), runs_plain.glyphs.len());
    for (g, h) in runs.glyphs.iter().zip(&runs_plain.glyphs) {
        assert!(
            (g.x - h.x - pad_diff as f32).abs() < 1e-3
                && (g.y - h.y - pad_diff as f32).abs() < 1e-3
        );
    }
    // The magnified detail view lays the text out at the same size: at 2x its picture is about
    // twice the picture of the stored scale.
    let view = render_in_view(
        &lib,
        &d,
        &[&f],
        0,
        nvp_core::Transform::scale_about(2.0, 2.0, (0.0, 0.0)),
        (4000, 4000),
    )
    .unwrap()
    .unwrap();
    let ink = |rgba: &[u8]| rgba.chunks(4).filter(|p| p[3] > 128).count() as f64;
    let ratio = ink(&view.rgba) / ink(&a.rgba);
    assert!((3.4..4.6).contains(&ratio), "ink ratio {ratio}");
}

/// Timing of one fit with an empty cache (`cargo test --release -p nvp-text --test fit --
/// --ignored --nocapture`).
#[test]
#[ignore]
fn fit_cost() {
    let lib = library();
    let text200: String = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi".into();
    for (name, text, w, h) in [
        (
            "short caption",
            "WHEN THE CODE WORKS".to_string(),
            1100.0,
            180.0,
        ),
        ("200 characters", text200.clone(), 1100.0, 400.0),
        ("2000 characters", text200.repeat(10), 1100.0, 1100.0),
    ] {
        let d = caption(&text);
        let f = frame(w, h, fit(8.0, 200.0, 0));
        let runs = 20;
        let t = std::time::Instant::now();
        let mut size = 0.0;
        for _ in 0..runs {
            nvp_text::clear_fit_cache();
            size = fitted_size(&lib, &d, &f).unwrap();
        }
        let cold = t.elapsed().as_secs_f64() * 1000.0 / runs as f64;
        let t = std::time::Instant::now();
        for _ in 0..1000 {
            fitted_size(&lib, &d, &f).unwrap();
        }
        let warm = t.elapsed().as_secs_f64() * 1000.0 / 1000.0;
        let t = std::time::Instant::now();
        for _ in 0..runs {
            render_in(&lib, &d, Some(&f)).unwrap();
        }
        let draw = t.elapsed().as_secs_f64() * 1000.0 / runs as f64;
        println!(
            "{name}: size {size:.2}, fit (cold) {cold:.3} ms, cached lookup {warm:.4} ms, whole picture {draw:.3} ms"
        );
    }
}
