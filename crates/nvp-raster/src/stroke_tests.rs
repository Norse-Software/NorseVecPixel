//! Tests of the stroke engine (stabiliser, symmetry, wet edges, texture, dual tip, mixer).

use std::sync::Arc;

use super::*;
use crate::brushfx::{BrushTexture, DualMode, TextureMode, TexturePattern};
use crate::mixer::Mixer;
use crate::stabilise::{StabMode, Stabiliser};
use crate::symmetry::{SymMode, Symmetry};
use nvp_core::{Depth, LayerId};

fn soft(radius: f32) -> Brush {
    Brush {
        radius,
        hardness: 0.2,
        opacity: 1.0,
        flow: 1.0,
        color: [200, 40, 20],
        ..Brush::default()
    }
}

fn paint(
    style: &BrushStyle,
    brush: &Brush,
    size: (u32, u32),
    pts: &[(f32, f32)],
    copies: Vec<Transform>,
) -> TiledImage {
    paint_on(TiledImage::new(size.0, size.1), style, brush, pts, copies)
}

fn paint_on(
    mut img: TiledImage,
    style: &BrushStyle,
    brush: &Brush,
    pts: &[(f32, f32)],
    copies: Vec<Transform>,
) -> TiledImage {
    let mut rec = StrokeRecorder::new(LayerId(0));
    let mut path = StrokePath::with_style(style.clone());
    path.set_copies(copies);
    for &(x, y) in pts {
        path.add_point(&mut img, &mut rec, brush, None, x, y);
    }
    path.end(&mut img, &mut rec, brush, None);
    img
}

fn same(a: &TiledImage, b: &TiledImage, tol: u8) -> bool {
    (0..a.height()).all(|y| {
        (0..a.width()).all(|x| {
            let (p, q) = (a.pixel(x, y), b.pixel(x, y));
            p.iter().zip(q).all(|(u, v)| u.abs_diff(v) <= tol)
        })
    })
}

fn line(n: usize, from: (f32, f32), to: (f32, f32)) -> Vec<(f32, f32)> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
        })
        .collect()
}

fn pattern() -> Arc<TexturePattern> {
    // A 4 x 4 checker of two 2 x 2 cells: bright and dark.
    let data = (0..16)
        .map(|i| if (i % 4 < 2) ^ (i / 4 < 2) { 255 } else { 30 })
        .collect();
    Arc::new(TexturePattern::new("checks", 4, 4, data).unwrap())
}

#[test]
fn the_plain_engine_is_unchanged_and_replays_identically() {
    let pts = line(30, (10.0, 40.0), (180.0, 60.0));
    let a = paint(&BrushStyle::default(), &soft(8.0), (200, 100), &pts, vec![]);
    let b = paint(&BrushStyle::default(), &soft(8.0), (200, 100), &pts, vec![]);
    assert!(same(&a, &b, 0));
    // Zero-strength extras take the plain path: bit for bit the same picture.
    let zero = BrushStyle {
        wet_edges: 0.0,
        texture: Some(BrushTexture {
            depth: 0.0,
            each_dab: false,
            ..BrushTexture::new(pattern())
        }),
        stabiliser: Stabiliser {
            mode: StabMode::Rope,
            strength: 0.0,
        },
        ..BrushStyle::default()
    };
    assert!(!zero.buffered());
    assert!(same(
        &a,
        &paint(&zero, &soft(8.0), (200, 100), &pts, vec![]),
        0
    ));
}

#[test]
fn a_stabilised_stroke_is_calmer_and_the_same_however_points_arrive() {
    let shaky: Vec<(f32, f32)> = (0..120)
        .map(|i| {
            let t = i as f32;
            (10.0 + t * 1.5, 50.0 + if i % 2 == 0 { 6.0 } else { -6.0 })
        })
        .collect();
    let style = BrushStyle {
        stabiliser: Stabiliser {
            mode: StabMode::Smooth,
            strength: 0.9,
        },
        ..BrushStyle::default()
    };
    let brush = Brush {
        radius: 2.0,
        hardness: 1.0,
        ..soft(2.0)
    };
    let calm = paint(&style, &brush, (220, 100), &shaky, vec![]);
    let raw = paint(&BrushStyle::default(), &brush, (220, 100), &shaky, vec![]);
    let spread = |img: &TiledImage| {
        (40..180u32)
            .flat_map(|x| (0..100u32).map(move |y| (x, y)))
            .filter(|&(x, y)| img.pixel(x, y)[3] > 0)
            .map(|(_, y)| (y as f32 - 50.0).abs())
            .fold(0.0f32, f32::max)
    };
    assert!(
        spread(&calm) < spread(&raw) - 2.0,
        "{} {}",
        spread(&calm),
        spread(&raw)
    );
    // The stroke still ends at the last point (catch-up on release).
    let end = shaky.last().unwrap();
    assert!(calm.pixel(end.0 as u32, end.1 as u32)[3] > 0);
    // Feeding the same points through separate calls in another grouping changes nothing,
    // so the live picture is the committed one.
    let mut img = TiledImage::new(220, 100);
    let mut rec = StrokeRecorder::new(LayerId(0));
    let mut path = StrokePath::with_style(style.clone());
    for chunk in shaky.chunks(5) {
        for &(x, y) in chunk {
            let dabs = path.feed(&brush, x, y);
            path.paint(&mut img, &mut rec, None, &dabs);
        }
    }
    path.end(&mut img, &mut rec, &brush, None);
    assert!(same(&img, &calm, 0));
}

#[test]
fn symmetry_copies_mirror_and_turn_every_dab_in_one_stroke() {
    let pts = line(20, (20.0, 30.0), (40.0, 80.0));
    let brush = soft(6.0);
    let sym = Symmetry {
        mode: SymMode::Vertical,
        centre: (50.0, 50.0),
        ..Symmetry::default()
    };
    let img = paint(
        &BrushStyle::default(),
        &brush,
        (100, 100),
        &pts,
        sym.copies(),
    );
    for y in 0..100 {
        for x in 0..100 {
            let (p, q) = (img.pixel(x, y), img.pixel(99 - x, y));
            assert!(p[3].abs_diff(q[3]) <= 1, "{x},{y}: {p:?} {q:?}");
        }
    }
    assert!(img.pixel(70, 55)[3] > 0, "the mirrored copy is there");
    // Radial with four axes: turning by a quarter maps the picture onto itself.
    let sym = Symmetry {
        mode: SymMode::Radial,
        axes: 4,
        centre: (50.0, 50.0),
        ..Symmetry::default()
    };
    let mut rec = StrokeRecorder::new(LayerId(0));
    let mut img = TiledImage::new(100, 100);
    let mut path = StrokePath::new();
    path.set_copies(sym.copies());
    for &(x, y) in &pts {
        path.add_point(&mut img, &mut rec, &brush, None, x, y);
    }
    for y in 0..100u32 {
        for x in 0..100u32 {
            // (x, y) -> (99 - y, x) is a quarter turn about (50, 50) on pixel centres.
            let (p, q) = (img.pixel(x, y), img.pixel(99 - y, x));
            assert!(p[3].abs_diff(q[3]) <= 1, "{x},{y}");
        }
    }
    // All copies are in the one record: a single undo step.
    assert!(rec.finish(&img).is_some());
}

#[test]
fn a_mirrored_copy_mirrors_a_tip_picture_too() {
    // A tip painted only in its top half.
    let side = 16u32;
    let data: Vec<u8> = (0..side * side)
        .map(|i| if i / side < side / 2 { 255 } else { 0 })
        .collect();
    let style = BrushStyle {
        tip: Some(Arc::new(crate::brush::Tip::new(side, data).unwrap())),
        ..BrushStyle::default()
    };
    let sym = Symmetry {
        mode: SymMode::Horizontal,
        centre: (50.0, 50.0),
        ..Symmetry::default()
    };
    let img = paint(
        &style,
        &soft(10.0),
        (100, 100),
        &[(30.0, 20.0)],
        sym.copies(),
    );
    // The dab itself: paint above its centre; the copy (mirrored top to bottom): below.
    assert!(img.pixel(30, 15)[3] > 0 && img.pixel(30, 25)[3] == 0);
    assert!(img.pixel(30, 84)[3] > 0 && img.pixel(30, 74)[3] == 0);
}

#[test]
fn wet_edges_thin_the_middle_and_darken_the_rim_and_opacity_is_a_ceiling() {
    let pts = line(40, (30.0, 50.0), (170.0, 50.0));
    let brush = Brush {
        radius: 14.0,
        hardness: 0.0,
        ..soft(14.0)
    };
    let wet = BrushStyle {
        wet_edges: 1.0,
        ..BrushStyle::default()
    };
    let img = paint(&wet, &brush, (200, 100), &pts, vec![]);
    let mid = img.pixel(100, 50)[3];
    let rim = (36..50).map(|y| img.pixel(100, y)[3]).max().unwrap();
    assert!(rim > mid + 20, "rim {rim} middle {mid}");
    // The same stroke again replays exactly.
    assert!(same(
        &img,
        &paint(&wet, &brush, (200, 100), &pts, vec![]),
        0
    ));
    // A buffered stroke never goes beyond its opacity, however often it crosses itself.
    let capped = BrushStyle {
        wet_edges: 1e-6,
        ..BrushStyle::default()
    };
    let half = Brush {
        opacity: 0.5,
        ..brush
    };
    let back_and_forth: Vec<_> = (0..6)
        .flat_map(|i| {
            if i % 2 == 0 {
                line(10, (30.0, 50.0), (170.0, 50.0))
            } else {
                line(10, (170.0, 50.0), (30.0, 50.0))
            }
        })
        .collect();
    let img = paint(&capped, &half, (200, 100), &back_and_forth, vec![]);
    assert!(img.pixel(100, 50)[3] <= 129, "{}", img.pixel(100, 50)[3]);
    let built = paint(
        &BrushStyle::default(),
        &half,
        (200, 100),
        &back_and_forth,
        vec![],
    );
    assert!(built.pixel(100, 50)[3] > 200, "unbuffered paint builds up");
}

#[test]
fn a_texture_shows_in_the_paint_has_no_tile_seams_and_works_at_every_depth() {
    for each_dab in [true, false] {
        for mode in TextureMode::ALL {
            let style = BrushStyle {
                texture: Some(BrushTexture {
                    mode,
                    depth: 0.9,
                    scale: 2.0,
                    each_dab,
                    ..BrushTexture::new(pattern())
                }),
                ..BrushStyle::default()
            };
            let brush = Brush {
                flow: 0.3,
                ..soft(10.0)
            };
            // The stroke crosses the tile border at x = 256; the second one is shifted by two
            // texture periods (16 px), so the tile border falls elsewhere in it.
            let first = line(20, (200.0, 30.0), (320.0, 30.0));
            let shifted = line(20, (216.0, 30.0), (336.0, 30.0));
            let a = paint(&style, &brush, (400, 60), &first, vec![]);
            let b = paint(&style, &brush, (400, 60), &shifted, vec![]);
            for y in 0..60 {
                for x in 180..340 {
                    let (p, q) = (a.pixel(x, y), b.pixel(x + 16, y));
                    assert!(
                        p[3].abs_diff(q[3]) <= 1,
                        "{mode:?} each {each_dab}: {x},{y} {p:?} {q:?}"
                    );
                }
            }
            // The grain is visible: neighbouring texture cells differ along the stroke.
            let row: Vec<u8> = (240..280).map(|x| a.pixel(x, 30)[3]).collect();
            let (lo, hi) = (row.iter().min().unwrap(), row.iter().max().unwrap());
            assert!(hi - lo > 20, "{mode:?} each {each_dab}: {row:?}");
            // 16-bit and float pictures get the same paint (within 8-bit rounding).
            for depth in [Depth::U16, Depth::F32] {
                let mut img = TiledImage::new(400, 60);
                img.set_depth(depth);
                let d = paint_on(img, &style, &brush, &first, vec![]);
                for x in (200..320).step_by(3) {
                    let (p, q) = (a.pixel(x, 30), d.pixel(x, 30));
                    assert!(
                        p[3].abs_diff(q[3]) <= 1,
                        "{depth:?} {mode:?} {x}: {p:?} {q:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn wet_edges_keep_sixteen_bit_and_float_precision() {
    let wet = BrushStyle {
        wet_edges: 0.7,
        ..BrushStyle::default()
    };
    let brush = Brush {
        opacity: 0.013,
        ..soft(9.0)
    };
    let pts = line(10, (20.0, 30.0), (100.0, 30.0));
    let shallow = paint(&wet, &brush, (120, 60), &pts, vec![]);
    let mut deep = TiledImage::new(120, 60);
    deep.set_depth(Depth::U16);
    let deep = paint_on(deep, &wet, &brush, &pts, vec![]);
    let mut float = TiledImage::new(120, 60);
    float.set_depth(Depth::F32);
    let float = paint_on(float, &wet, &brush, &pts, vec![]);
    // A faint stroke: the deep and float alphas agree finely, the 8-bit one only to a step.
    let (d, f) = (
        f32::from(deep.pixel16(60, 30)[3]) / 65535.0,
        float.pixel_f32(60, 30)[3],
    );
    assert!((d - f).abs() < 2e-4, "{d} {f}");
    assert!((f32::from(shallow.pixel(60, 30)[3]) / 255.0 - f).abs() < 1.0 / 255.0);
    assert!(d > 0.0);
}

#[test]
fn a_dual_tip_breaks_up_the_stroke_in_its_own_rhythm() {
    let pts = line(30, (20.0, 50.0), (280.0, 50.0));
    let brush = Brush {
        radius: 12.0,
        hardness: 0.8,
        ..soft(12.0)
    };
    let ink = |img: &TiledImage| -> u64 {
        (0..300u32)
            .flat_map(|x| (0..100u32).map(move |y| (x, y)))
            .map(|(x, y)| u64::from(img.pixel(x, y)[3]))
            .sum()
    };
    let plain = paint(&BrushStyle::default(), &brush, (300, 100), &pts, vec![]);
    let mut results = Vec::new();
    for mode in DualMode::ALL {
        let style = BrushStyle {
            dual: Some(DualBrush {
                mode,
                size: 0.25,
                spacing: 1.5,
                scatter: 1.0,
                hardness: 1.0,
                tip: None,
            }),
            ..BrushStyle::default()
        };
        let img = paint(&style, &brush, (300, 100), &pts, vec![]);
        assert!(same(
            &img,
            &paint(&style, &brush, (300, 100), &pts, vec![]),
            0
        ));
        results.push(ink(&img));
    }
    let (mul, sub, ovl) = (results[0], results[1], results[2]);
    assert!(
        mul > 0 && mul < ink(&plain) * 9 / 10,
        "multiply {mul} vs {}",
        ink(&plain)
    );
    assert!(sub > 0 && sub < ink(&plain), "subtract {sub}");
    assert!(ovl > mul, "overlay keeps more than multiply");
}

#[test]
fn a_mixer_stroke_drags_colour_and_an_uncleaned_brush_keeps_it() {
    let mut base = TiledImage::new(200, 40);
    base.fill_rect(0, 0, 60, 40, [0, 0, 255, 255]);
    base.fill_rect(60, 0, 140, 40, [255, 255, 255, 255]);
    let style = BrushStyle {
        mixer: Some(Mixer {
            wet: 0.3,
            load: 0.3,
            mix: 0.8,
            clean: true,
        }),
        ..BrushStyle::default()
    };
    let brush = Brush {
        color: [255, 255, 0],
        ..soft(8.0)
    };
    let mut img = base.clone();
    let mut rec = StrokeRecorder::new(LayerId(0));
    let mut path = StrokePath::with_style(style.clone());
    for &(x, y) in &line(30, (20.0, 20.0), (150.0, 20.0)) {
        path.add_point(&mut img, &mut rec, &brush, None, x, y);
    }
    // Blue was carried into the white part (red goes down there).
    let p = img.pixel(72, 20);
    assert!(p[0] < 240 && p[2] > p[0], "{p:?}");
    let carried = path.mixer_state().unwrap();
    assert!(carried.load_left < 1.0);
    // A brush that is not cleaned starts the next stroke with that paint.
    let dirty = BrushStyle {
        mixer: Some(Mixer {
            clean: false,
            ..style.mixer.unwrap()
        }),
        ..style.clone()
    };
    let mut next = StrokePath::with_style(dirty);
    next.set_mixer_state(Some(carried));
    let mut img2 = TiledImage::new(60, 40);
    img2.fill_rect(0, 0, 60, 40, [255, 255, 255, 255]);
    next.add_point(&mut img2, &mut rec, &brush, None, 30.0, 20.0);
    let mut fresh = StrokePath::with_style(style);
    fresh.set_mixer_state(Some(carried));
    let mut img3 = TiledImage::new(60, 40);
    img3.fill_rect(0, 0, 60, 40, [255, 255, 255, 255]);
    fresh.add_point(&mut img3, &mut rec, &brush, None, 30.0, 20.0);
    assert_ne!(
        img2.pixel(30, 20),
        img3.pixel(30, 20),
        "clean ignores the carried state"
    );
}

#[test]
fn masks_get_symmetry_and_the_dual_tip_too() {
    let style = BrushStyle {
        dual: Some(DualBrush::default()),
        ..BrushStyle::default()
    };
    let sym = Symmetry {
        mode: SymMode::Vertical,
        centre: (100.0, 50.0),
        ..Symmetry::default()
    };
    let mut m = LayerMask::reveal_all(200, 100);
    let mut rec = MaskRecorder::new(LayerId(0));
    let mut path = StrokePath::with_style(style);
    path.set_copies(sym.copies());
    let b = soft(10.0);
    for &(x, y) in &line(10, (30.0, 50.0), (60.0, 50.0)) {
        path.add_mask_point(&mut m, &mut rec, &b, None, 0, x, y);
    }
    path.end_mask(&mut m, &mut rec, &b, None, 0);
    let left: u32 = (20..70).map(|x| 255 - u32::from(m.value(x, 50))).sum();
    let right: u32 = (130..180).map(|x| 255 - u32::from(m.value(x, 50))).sum();
    assert!(left > 0 && right > 0);
    assert!(left.abs_diff(right) <= 60, "{left} vs {right}");
}

#[test]
fn the_dab_size_changes_gradually_between_two_points_with_different_pressure() {
    // A pen reports a new pressure per position; the dabs in between grow step by step instead
    // of all taking the new size at once (which notches the edge).
    let mut path = StrokePath::with_style(BrushStyle::default());
    let small = Brush {
        radius: 4.0,
        flow: 0.4,
        ..soft(4.0)
    };
    let big = Brush {
        radius: 8.0,
        flow: 0.8,
        ..soft(8.0)
    };
    assert_eq!(path.feed(&small, 10.0, 10.0).len(), 1);
    let dabs = path.feed(&big, 10.0, 60.0);
    assert!(dabs.len() > 10);
    let radii: Vec<f32> = dabs.iter().map(|d| d.brush.radius).collect();
    assert!(
        radii.windows(2).all(|w| w[1] >= w[0] - 1e-4),
        "growing: {radii:?}"
    );
    assert!(radii[0] < 4.6, "starts near the first size: {}", radii[0]);
    assert!(
        radii.iter().filter(|r| **r < 7.9).count() > dabs.len() / 2,
        "most dabs lie in between: {radii:?}"
    );
    for d in &dabs {
        let t = (d.y - 10.0) / 50.0;
        assert!((d.brush.radius - (4.0 + 4.0 * t)).abs() < 0.05);
        assert!((d.brush.flow - (0.4 + 0.4 * t)).abs() < 0.01);
    }
}
