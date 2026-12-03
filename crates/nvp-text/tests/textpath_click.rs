//! Clicking on text that runs along a path: the point is projected back onto the straight text.

use nvp_core::{TextData, TextPathSpec};
use nvp_text::FontLibrary;

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("fonts/DejaVuSans.ttf").to_vec());
    lib
}

fn text(s: &str) -> TextData {
    TextData {
        text: s.into(),
        family: "DejaVu Sans".into(),
        size: 40.0,
        color: [255, 0, 0, 255],
        ..TextData::default()
    }
}

fn circle_path(cx: f32, cy: f32, r: f32) -> TextPathSpec {
    let n = 360;
    let points = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    TextPathSpec {
        points,
        closed: true,
        ..TextPathSpec::default()
    }
}

#[test]
fn a_click_on_text_on_a_circle_maps_back_to_the_straight_text() {
    let lib = library();
    let mut d = text("Hello world");
    d.path = Some(circle_path(200.0, 200.0, 120.0));
    let m = nvp_text::path_mapper(&lib, &d).expect("a mapper");
    for (x, y) in [(10.0, 35.0), (60.0, 30.0), (150.0, 35.0), (230.0, 40.0)] {
        let (px, py) = m.map(x, y);
        let (bx, by) = m.unmap(px, py);
        assert!(
            (bx - x).abs() < 1.5 && (by - y).abs() < 1.5,
            "({x}, {y}) -> ({px}, {py}) -> ({bx}, {by})"
        );
    }
    // A click well off the path still lands on the nearest place along it.
    let (px, py) = m.map(100.0, 30.0);
    let away = (px + (px - 200.0) * 0.1, py + (py - 200.0) * 0.1);
    let (bx, _) = m.unmap(away.0, away.1);
    assert!((bx - 100.0).abs() < 8.0, "{bx}");
}

#[test]
fn clicks_on_a_straight_open_path_find_the_place_under_them() {
    let lib = library();
    let mut d = text("abcdef");
    d.path = Some(TextPathSpec {
        points: vec![(0.0, 100.0), (400.0, 100.0)],
        ..TextPathSpec::default()
    });
    let m = nvp_text::path_mapper(&lib, &d).expect("a mapper");
    let (x, y) = m.unmap(120.0, 90.0);
    assert!((x - 120.0).abs() < 0.01, "{x}");
    // 10 px above the path is 10 px above the baseline (the baseline sits at 0.9 of the size).
    assert!((y - (36.0 - 10.0)).abs() < 0.01, "{y}");
}
