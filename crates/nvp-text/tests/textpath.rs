//! Text on a path and text in a shape, with the bundled DejaVu Sans.

use nvp_core::{FrameData, PathAlign, PathSide, TextData, TextPathSpec, TextShape};
use nvp_text::{FontLibrary, Rendered, padding, render};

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

fn alpha(r: &Rendered, x: u32, y: u32) -> u8 {
    r.rgba[((y * r.width + x) * 4 + 3) as usize]
}

fn ink(r: &Rendered) -> Option<(u32, u32, u32, u32)> {
    let mut b: Option<(u32, u32, u32, u32)> = None;
    for y in 0..r.height {
        for x in 0..r.width {
            if alpha(r, x, y) > 8 {
                b = Some(match b {
                    None => (x, y, x + 1, y + 1),
                    Some((a, c, d, e)) => (a.min(x), c.min(y), d.max(x + 1), e.max(y + 1)),
                });
            }
        }
    }
    b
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

fn line(points: &[(f32, f32)]) -> TextPathSpec {
    TextPathSpec {
        points: points.to_vec(),
        ..TextPathSpec::default()
    }
}

#[test]
fn text_on_a_circle_covers_the_ring_and_not_the_middle() {
    let lib = library();
    let mut t = text("Round and round we go");
    t.size = 30.0;
    let (cx, cy, r) = (200.0, 200.0, 140.0);
    t.path = Some(circle_path(cx, cy, r));
    let pad = padding(&t);
    let out = render(&lib, &t).unwrap();
    assert!(!out.overflow);
    let (mut near, mut far) = (0, 0);
    for y in 0..out.height.saturating_sub(2 * pad) {
        for x in 0..out.width.saturating_sub(2 * pad) {
            if alpha(&out, pad + x, pad + y) > 100 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                if (d - r).abs() < 36.0 {
                    near += 1;
                } else {
                    far += 1;
                }
                assert!(d > r - 12.0, "ink inside the circle at distance {d}");
            }
        }
    }
    assert!(near > 300, "too little ink near the ring: {near}");
    assert_eq!(far, 0, "ink away from the ring");
    for y in 150..250 {
        for x in 150..250 {
            assert!(alpha(&out, pad + x, pad + y) < 100);
        }
    }
}

#[test]
fn text_below_the_path_hangs_on_the_other_side() {
    let lib = library();
    let mut t = text("Hello");
    t.path = Some(line(&[(20.0, 100.0), (400.0, 100.0)]));
    let pad = padding(&t);
    let above = ink(&render(&lib, &t).unwrap()).unwrap();
    t.path.as_mut().unwrap().side = PathSide::Below;
    let below = ink(&render(&lib, &t).unwrap()).unwrap();
    assert!(above.3 <= pad + 100 + 12, "{above:?}");
    assert!(below.1 >= pad + 100, "{below:?}");
}

#[test]
fn text_longer_than_an_open_path_is_cut_and_reported() {
    let lib = library();
    let mut t = text("This sentence is far too long for the path");
    t.path = Some(line(&[(20.0, 100.0), (220.0, 100.0)]));
    let pad = padding(&t);
    let r = render(&lib, &t).unwrap();
    assert!(r.overflow);
    let b = ink(&r).unwrap();
    assert!(b.2 <= pad + 220 + 4, "ink past the end of the path: {b:?}");
    t.text = "Hi".into();
    assert!(!render(&lib, &t).unwrap().overflow);
}

#[test]
fn start_offset_and_alignment_move_the_text_along_the_path() {
    let lib = library();
    let mut t = text("Hi");
    t.path = Some(TextPathSpec {
        start: 0.5,
        align: PathAlign::Centre,
        ..line(&[(0.0, 100.0), (400.0, 100.0)])
    });
    let pad = padding(&t);
    let b = ink(&render(&lib, &t).unwrap()).unwrap();
    let mid = (b.0 + b.2) / 2;
    assert!((mid as i32 - (pad + 200) as i32).abs() < 14, "{b:?}");
    t.path.as_mut().unwrap().align = PathAlign::End;
    let b = ink(&render(&lib, &t).unwrap()).unwrap();
    assert!(b.2 <= pad + 200 + 6, "{b:?}");
}

#[test]
fn flipping_runs_the_text_backwards_along_the_path() {
    let lib = library();
    let mut t = text("Hi");
    t.path = Some(TextPathSpec {
        flip: true,
        ..line(&[(0.0, 100.0), (400.0, 100.0)])
    });
    let pad = padding(&t);
    let b = ink(&render(&lib, &t).unwrap()).unwrap();
    assert!(b.0 > pad + 300, "{b:?}");
}

#[test]
fn letter_spacing_of_the_path_spreads_the_letters() {
    let lib = library();
    let mut t = text("Hello");
    t.path = Some(line(&[(0.0, 100.0), (600.0, 100.0)]));
    let tight = ink(&render(&lib, &t).unwrap()).unwrap();
    t.path.as_mut().unwrap().spacing = 20.0;
    let wide = ink(&render(&lib, &t).unwrap()).unwrap();
    assert!(wide.2 - wide.0 > tight.2 - tight.0 + 60);
}

#[test]
fn outlines_follow_the_path_too() {
    let lib = library();
    let mut t = text("Hi");
    t.path = Some(line(&[(0.0, 300.0), (300.0, 0.0)]));
    let paths = nvp_text::outline_paths(&lib, &t, &[], 0).unwrap();
    let ys: Vec<f32> = paths
        .iter()
        .flat_map(|p| p.nodes.iter().map(|n| n.y))
        .collect();
    assert!(!ys.is_empty());
    // Straight text would sit near y = 0..40; on this path it starts low on the page.
    assert!(ys.iter().any(|y| *y > 200.0), "paths were not moved");
}

#[test]
fn a_degenerate_or_hostile_path_never_crashes() {
    let lib = library();
    let mut t = text("Hello");
    t.path = Some(line(&[(5.0, 5.0), (5.0, 5.0)]));
    assert!(render(&lib, &t).is_ok());
    t.path = Some(TextPathSpec {
        start: f32::INFINITY,
        spacing: f32::NAN,
        ..line(&[(0.0, 0.0), (f32::NAN, 1.0), (1e9, 1e9), (100.0, 0.0)])
    });
    assert!(render(&lib, &t).is_ok());
}

#[test]
fn text_in_a_diamond_stays_inside_it() {
    let lib = library();
    let words = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron";
    let mut t = text(words);
    t.size = 24.0;
    let mut f = FrameData::fixed(400.0, 400.0);
    f.shape = Some(TextShape {
        layer: None,
        polygons: vec![vec![
            (200.0, 0.0),
            (400.0, 200.0),
            (200.0, 400.0),
            (0.0, 200.0),
        ]],
    });
    let pad = padding(&t);
    let r = nvp_text::render_in(&lib, &t, Some(&f)).unwrap();
    let mut n = 0;
    for y in 0..400u32 {
        for x in 0..400u32 {
            if alpha(&r, pad + x, pad + y) > 100 {
                n += 1;
                let d = (x as f32 - 200.0).abs() + (y as f32 - 200.0).abs();
                assert!(d <= 206.0, "ink outside the diamond at {x},{y}");
            }
        }
    }
    assert!(n > 400, "too little text: {n}");
    // Without the shape the text starts in the top-left corner.
    f.shape = None;
    let r0 = nvp_text::render_in(&lib, &t, Some(&f)).unwrap();
    assert!((0..30u32).any(|y| (0..60u32).any(|x| alpha(&r0, pad + x, pad + y) > 100)));
}

#[test]
fn text_on_a_path_drawn_in_a_magnified_view_lands_on_the_same_place() {
    let lib = library();
    let mut t = text("Hello");
    t.path = Some(line(&[(0.0, 100.0), (400.0, 100.0)]));
    let pad = padding(&t) as f32;
    let flat = render(&lib, &t).unwrap();
    let b = ink(&flat).unwrap();
    // The stored picture at 3x, with the box corner at the target's origin.
    let to_target = nvp_core::Transform {
        a: 3.0,
        b: 0.0,
        c: 0.0,
        d: 3.0,
        tx: -3.0 * pad,
        ty: -3.0 * pad,
    };
    let v = nvp_text::render_in_view(&lib, &t, &[], 0, to_target, (2000, 1000))
        .unwrap()
        .unwrap();
    let (mut x0, mut x1) = (u32::MAX, 0);
    for y in 0..v.height {
        for x in 0..v.width {
            if v.rgba[((y * v.width + x) * 4 + 3) as usize] > 60 {
                x0 = x0.min(x);
                x1 = x1.max(x);
            }
        }
    }
    let (left, right) = (
        (v.origin.0 as f32 + x0 as f32) / 3.0,
        (v.origin.0 as f32 + x1 as f32) / 3.0,
    );
    assert!((left - (b.0 as f32 - pad)).abs() < 4.0, "{left} vs {}", b.0);
    assert!(
        (right - (b.2 as f32 - pad)).abs() < 4.0,
        "{right} vs {}",
        b.2
    );
}
