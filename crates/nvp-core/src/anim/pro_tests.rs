//! Tests of the Pro timeline model: analytic eases, the ease library, the graph handles, path
//! morph, trim paths, repeaters, text animator ranges and hostile input.

use super::graph::{self, GraphView, Side};
use super::*;
use crate::layer::LayerKind;
use crate::strokeopts::{Trim, trim_paths};
use crate::textanim::{SelShape, SelUnits, TextAnimator, units_of};
use crate::vector::{Node, Repeater, SubPath, VectorData};

fn n(x: f32, y: f32) -> Node {
    Node {
        x,
        y,
        h_in: None,
        h_out: None,
        hide_edge: false,
    }
}

fn square(x0: f32, y0: f32, s: f32) -> SubPath {
    SubPath {
        closed: true,
        nodes: vec![n(x0, y0), n(x0 + s, y0), n(x0 + s, y0 + s), n(x0, y0 + s)],
    }
}

fn line(len: f32) -> SubPath {
    SubPath {
        closed: false,
        nodes: vec![n(0.0, 0.0), n(len, 0.0)],
    }
}

fn track(values: &[(f64, f64)]) -> Track {
    let mut t = Track::new(LayerId(1), Prop::Rotation);
    for &(s, v) in values {
        t.put(Key::new(Time::from_seconds(s), [v, 0.0, 0.0, 0.0]), false);
    }
    t
}

#[test]
fn analytic_eases_start_and_end_exactly_and_have_their_character() {
    let shapes = [
        EaseShape::Back {
            amount: 1.70158,
            dir: EaseDir::Out,
        },
        EaseShape::Spring {
            frequency: 3.0,
            damping: 0.3,
            dir: EaseDir::Out,
        },
        EaseShape::Bounce {
            bounces: 3.0,
            restitution: 0.5,
            dir: EaseDir::Out,
        },
    ];
    for dir in [EaseDir::In, EaseDir::Out, EaseDir::InOut] {
        for s in shapes {
            let s = match s {
                EaseShape::Back { amount, .. } => EaseShape::Back { amount, dir },
                EaseShape::Spring {
                    frequency, damping, ..
                } => EaseShape::Spring {
                    frequency,
                    damping,
                    dir,
                },
                EaseShape::Bounce {
                    bounces,
                    restitution,
                    ..
                } => EaseShape::Bounce {
                    bounces,
                    restitution,
                    dir,
                },
                EaseShape::None => EaseShape::None,
            };
            assert_eq!(s.eval(0.0), 0.0, "{s:?}");
            assert_eq!(s.eval(1.0), 1.0, "{s:?}");
            for i in 0..=100 {
                let v = s.eval(i as f64 / 100.0);
                assert!(v.is_finite() && v > -1.0 && v < 2.0, "{s:?} {v}");
            }
        }
    }
    // Overshoot goes past the target; a bounce never does; a spring swings past.
    let back = shapes[0];
    assert!((0..100).any(|i| back.eval(i as f64 / 100.0) > 1.01));
    let bounce = shapes[2];
    assert!((0..=100).all(|i| bounce.eval(i as f64 / 100.0) <= 1.0 + 1e-9));
    assert!(
        (1..100).any(|i| {
            let u = i as f64 / 100.0;
            bounce.eval(u) < bounce.eval(u - 0.01)
        }),
        "a bounce falls back between bounces"
    );
    let spring = shapes[1];
    assert!((0..100).any(|i| spring.eval(i as f64 / 100.0) > 1.02));
    // Parts round trip; hostile parts are cleaned.
    for s in shapes {
        let (k, d, a, b) = s.parts();
        assert_eq!(EaseShape::from_parts(k, d, a, b), s);
    }
    for s in [
        EaseShape::from_parts(1, 9, f32::NAN, f32::INFINITY),
        EaseShape::from_parts(2, 0, -1e30, 1e30),
        EaseShape::from_parts(3, 1, f32::NAN, -5.0),
        EaseShape::from_parts(200, 200, 1.0, 1.0),
    ] {
        let s = s.cleaned();
        assert_eq!(s.eval(0.0), 0.0);
        assert_eq!(s.eval(1.0), 1.0);
        for i in 0..=50 {
            assert!(s.eval(i as f64 / 50.0).is_finite());
        }
    }
}

#[test]
fn a_key_with_an_analytic_ease_follows_it_between_its_values() {
    let mut t = track(&[(0.0, 0.0), (1.0, 100.0)]);
    t.keys[0].shape = EaseShape::Bounce {
        bounces: 3.0,
        restitution: 0.5,
        dir: EaseDir::Out,
    };
    let at = |s: f64| t.value_at(Time::from_seconds(s)).unwrap()[0];
    assert_eq!(at(0.0), 0.0);
    assert!((at(1.0) - 100.0).abs() < 1e-9);
    let mid = at(0.5);
    let want = 100.0 * t.keys[0].shape.eval(0.5);
    assert!((mid - want).abs() < 1e-6, "{mid} vs {want}");
}

#[test]
fn every_library_ease_applies_and_keeps_the_key_values() {
    assert_eq!(EASE_IDS.len(), EASE_LIBRARY.len());
    for (i, e) in EASE_LIBRARY.iter().enumerate() {
        assert_eq!(EASE_IDS[i], e.id);
        assert!(ease_preset(e.id).is_some());
        let mut t = track(&[(0.0, 10.0), (1.0, 90.0), (2.0, 30.0)]);
        let chosen = vec![false, true, false];
        easelib::apply_around(&mut t.keys, &chosen, 1, e);
        assert_eq!(t.keys[0].v[0], 10.0);
        assert_eq!(t.keys[1].v[0], 90.0);
        assert_eq!(t.keys[2].v[0], 30.0);
        for s in 0..=40 {
            let v = t.value_at(Time::from_seconds(s as f64 * 0.05)).unwrap()[0];
            assert!(v.is_finite(), "{}: {v}", e.id);
        }
        // Ends are exact (holds keep the first value up to the next key).
        assert!(
            (t.value_at(Time::from_seconds(1.0)).unwrap()[0] - 90.0).abs() < 1e-6,
            "{}",
            e.id
        );
    }
    // A cubic bezier ease from the library is converted to speed and influence that draw
    // the same curve: ease in-out cubic at a quarter of the way.
    let mut t = track(&[(0.0, 0.0), (1.0, 1.0)]);
    let e = ease_preset("cubic_in_out").unwrap();
    easelib::apply_to_segment(&mut t.keys, 0, 1, e);
    let v = t.value_at(Time::from_seconds(0.5)).unwrap()[0];
    assert!(
        (v - 0.5).abs() < 0.02,
        "symmetric ease is half way at half time: {v}"
    );
    let q = t.value_at(Time::from_seconds(0.25)).unwrap()[0];
    assert!(q < 0.2, "slow start: {q}");
}

#[test]
fn graph_handles_round_trip_through_the_ease_of_a_key() {
    let mut t = track(&[(0.0, 0.0), (2.0, 100.0)]);
    assert!(graph::set_value_handle(&mut t, 0, Side::Out, (0.6, 0.0)));
    assert!(graph::set_value_handle(&mut t, 0, Side::In, (1.4, 100.0)));
    let (ht, hv) = graph::value_handle(&t, 0, Side::Out).unwrap();
    assert!((ht - 0.6).abs() < 1e-6 && hv.abs() < 1e-6, "{ht} {hv}");
    let (ht, hv) = graph::value_handle(&t, 0, Side::In).unwrap();
    assert!((ht - 1.4).abs() < 1e-6 && (hv - 100.0).abs() < 1e-6);
    // Flat handles: no speed at the keys, so the curve starts and ends slowly.
    assert!(graph::speed_at(&t, 0.001) < 5.0);
    assert!(graph::speed_at(&t, 1.0) > 50.0);
    // The speed graph handle sets the speed directly.
    assert!(graph::set_speed_handle(&mut t, 0, Side::Out, (0.5, 80.0)));
    let (_, s) = graph::speed_handle(&t, 0, Side::Out).unwrap();
    assert!((s - 80.0).abs() < 1e-6);
    // No segment: no handle.
    assert!(graph::value_handle(&t, 1, Side::Out).is_none());
    assert!(!graph::set_value_handle(&mut t, 5, Side::Out, (0.0, 0.0)));
    // Hostile drags stay finite.
    graph::set_value_handle(&mut t, 0, Side::Out, (f64::NAN, f64::INFINITY));
    for s in 0..=20 {
        assert!(t.value_at(Time::from_seconds(s as f64 * 0.1)).unwrap()[0].is_finite());
    }
    // Samples and the view.
    let mut buf = Vec::new();
    graph::sample_value(&t, 0, 0.0, 2.0, 50, &mut buf);
    assert_eq!(buf.len(), 50);
    let v = GraphView::fitted([0.0, 0.0, 200.0, 100.0], 0.0, 2.0, 0.0, 100.0);
    let p = v.to_screen(1.0, 50.0);
    let (tt, vv) = v.from_screen(p);
    assert!((tt - 1.0).abs() < 1e-4 && (vv - 50.0).abs() < 1e-3);
    // Snapping goes to whole frames and to near targets.
    assert!((graph::snap_time(0.52, 10.0, &[], 0.0) - 0.5).abs() < 1e-9);
    assert!((graph::snap_time(0.52, 10.0, &[0.55], 0.05) - 0.55).abs() < 1e-9);
}

#[test]
fn shapes_with_matching_nodes_blend_and_others_are_given_matching_nodes() {
    let a = vec![square(0.0, 0.0, 10.0)];
    let b = vec![square(10.0, 0.0, 20.0)];
    assert!(morph::compatible(&a, &b));
    let mut out = Vec::new();
    morph::blend_into(&a, &b, 0.5, &mut out);
    assert_eq!(out[0].nodes.len(), 4);
    assert!((out[0].nodes[0].x - 5.0).abs() < 1e-4);
    // A triangle and a square: the triangle gets a fourth node.
    let tri = vec![SubPath {
        closed: true,
        nodes: vec![n(0.0, 0.0), n(10.0, 0.0), n(5.0, 10.0)],
    }];
    assert!(!morph::compatible(&tri, &a));
    let mut tr = ShapeTrack::new(LayerId(1), ShapeTarget::Path);
    tr.put(Time::ZERO, tri.clone());
    tr.put(Time::from_seconds(1.0), a.clone());
    let mut got = Vec::new();
    assert!(tr.eval_into(Time::from_seconds(0.5), &mut got));
    assert_eq!(got.len(), 1);
    assert!(got[0].nodes.len() >= 4);
    for nd in &got[0].nodes {
        assert!(nd.x.is_finite() && nd.y.is_finite());
    }
    // The ends are the keys themselves.
    assert!(tr.eval_into(Time::ZERO, &mut got));
    assert_eq!(got, tri);
    assert!(tr.eval_into(Time::from_seconds(9.0), &mut got));
    assert_eq!(got, a);
    // Different numbers of paths still morph (extra paths grow from a point).
    let two = vec![square(0.0, 0.0, 10.0), square(30.0, 0.0, 5.0)];
    tr.put(Time::from_seconds(2.0), two);
    assert!(tr.eval_into(Time::from_seconds(1.5), &mut got));
    assert!(!got.is_empty());
    // Hostile shapes: nonsense numbers and empty paths.
    let mut bad = ShapeTrack::new(LayerId(1), ShapeTarget::Mask);
    bad.put(Time::ZERO, vec![square(f32::NAN, f32::INFINITY, -1e30)]);
    bad.put(Time::from_seconds(1.0), Vec::new());
    let bad = bad.cleaned();
    let _ = bad.eval_into(Time::from_seconds(0.5), &mut got);
    for p in &got {
        for nd in &p.nodes {
            assert!(nd.x.is_finite() && nd.y.is_finite());
        }
    }
}

#[test]
fn shape_tracks_and_orient_survive_the_layer_bookkeeping() {
    let mut doc = Document::new(64, 64, 72.0);
    let id = doc.add_layer(None, "S", LayerKind::Pixel).unwrap();
    let mut a = AnimData::default();
    if let Some(t) = a.shape_track_mut(id, ShapeTarget::Path) {
        t.put(Time::ZERO, vec![square(0.0, 0.0, 4.0)]);
    }
    a.set_orient(id, true);
    assert!(a.is_animated(id));
    assert!(a.orients(id));
    assert_eq!(a.oriented_layers().count(), 1);
    let mut b = a.clone();
    b.forget_layer(id);
    assert!(b.shape_tracks().next().is_none());
    assert!(!b.orients(id));
    assert_ne!(a, b);
}

fn ring_len(paths: &[SubPath]) -> f32 {
    paths
        .iter()
        .map(|p| {
            let mut l = 0.0;
            for w in p.nodes.windows(2) {
                l += ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2)).sqrt();
            }
            if p.closed && p.nodes.len() > 1 {
                let (a, b) = (p.nodes[p.nodes.len() - 1], p.nodes[0]);
                l += ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
            }
            l
        })
        .sum()
}

#[test]
fn trim_keeps_the_part_of_the_length_asked_for() {
    let l = vec![line(100.0)];
    let half = trim_paths(
        &l,
        Trim {
            start: 0.25,
            end: 0.75,
            offset: 0.0,
        },
    );
    assert!((ring_len(&half) - 50.0).abs() < 0.5, "{}", ring_len(&half));
    assert!((half[0].nodes[0].x - 25.0).abs() < 0.5);
    let none = trim_paths(
        &l,
        Trim {
            start: 0.5,
            end: 0.5,
            offset: 0.0,
        },
    );
    assert!(ring_len(&none) < 1e-3);
    // A closed square: a quarter of it, also across the start point with an offset.
    let sq = vec![square(0.0, 0.0, 10.0)];
    for off in [0.0, 0.9, -0.3, 3.6] {
        let q = trim_paths(
            &sq,
            Trim {
                start: 0.0,
                end: 0.25,
                offset: off,
            },
        );
        assert!(
            (ring_len(&q) - 10.0).abs() < 0.3,
            "offset {off}: {}",
            ring_len(&q)
        );
        assert!(q.iter().all(|p| !p.closed));
    }
    // Hostile numbers are cleaned.
    let t = Trim {
        start: f32::NAN,
        end: f32::INFINITY,
        offset: -1e30,
    }
    .cleaned();
    let r = trim_paths(&sq, t);
    for p in &r {
        for nd in &p.nodes {
            assert!(nd.x.is_finite());
        }
    }
}

#[test]
fn a_repeater_shows_its_copies_moved_turned_and_scaled() {
    let mut v = VectorData {
        paths: vec![square(0.0, 0.0, 10.0)],
        ..Default::default()
    };
    v.repeater = Some(Repeater {
        copies: 3.0,
        offset: (20.0, 0.0),
        rotation: 0.0,
        scale: 1.0,
    });
    let shown = v.shown_paths();
    assert_eq!(shown.len(), 3);
    assert!((shown[2].nodes[0].x - 40.0).abs() < 1e-4);
    assert_eq!(v.expanded().paths.len(), 3);
    assert!(v.expanded().repeater.is_none());
    v.repeater = Some(
        Repeater {
            copies: 1e9,
            offset: (f32::NAN, 1e30),
            rotation: f32::INFINITY,
            scale: -4.0,
        }
        .cleaned(),
    );
    let shown = v.shown_paths();
    assert!(shown.len() <= crate::vector::MAX_REPEAT as usize);
    for p in shown.iter() {
        for nd in &p.nodes {
            assert!(nd.x.is_finite() && nd.y.is_finite());
        }
    }
    v.repeater = None;
    assert_eq!(v.shown_paths().len(), 1);
}

#[test]
fn range_selectors_pick_units_by_their_shape() {
    let chars: Vec<char> = "ab cd\nef".chars().collect();
    let lines = vec![0, 0, 0, 0, 0, 0, 1, 1];
    let mut u = Vec::new();
    assert_eq!(
        units_of(&chars, &lines, SelUnits::Characters, &mut u),
        6,
        "spaces count for nothing"
    );
    assert_eq!(units_of(&chars, &lines, SelUnits::Words, &mut u), 3);
    assert_eq!(u[0], u[1]);
    assert_ne!(u[1], u[3]);
    assert_eq!(units_of(&chars, &lines, SelUnits::Lines, &mut u), 2);
    let sq = TextAnimator {
        start: 0.0,
        end: 0.5,
        ..Default::default()
    };
    assert_eq!(sq.amount(0, 4), 1.0);
    assert_eq!(sq.amount(3, 4), 0.0);
    let ramp = TextAnimator {
        shape: SelShape::RampUp,
        start: 0.0,
        end: 1.0,
        ..Default::default()
    };
    assert!(ramp.amount(0, 4) < ramp.amount(3, 4));
    let tri = TextAnimator {
        shape: SelShape::Triangle,
        ..Default::default()
    };
    assert!(tri.amount(2, 5) > tri.amount(0, 5));
    let smooth = TextAnimator {
        shape: SelShape::Smooth,
        offset: 2.0,
        ..Default::default()
    };
    assert_eq!(smooth.amount(1, 4), 0.0, "moved out of the text");
    // Hostile settings are cleaned and never give NaN.
    let bad = TextAnimator {
        start: f32::NAN,
        end: f32::INFINITY,
        offset: -1e30,
        scale: f32::NAN,
        colour: [f32::NAN; 4],
        ..Default::default()
    }
    .cleaned();
    for s in SelShape::ALL {
        let b = TextAnimator { shape: s, ..bad };
        for i in 0..10 {
            assert!(b.amount(i, 10).is_finite());
        }
        assert_eq!(b.amount(0, 0), 0.0);
    }
    // Every field round trips through get and set.
    let mut a = TextAnimator::default();
    for f in 0..crate::textanim::field::COUNT {
        let v = [0.25, 0.5, 0.75, 1.0];
        a.set(f, v);
        let back = a.get(f);
        for d in 0..TextAnimator::dims(f) {
            assert!((back[d] - v[d]).abs() < 1e-6, "field {f}");
        }
    }
}

/// Cost of `pose` with the Pro features: 1000 layers with position (bounce ease, curved path,
/// auto-orient), rotation (spring) and opacity keys, plus 200 shape layers with a morphing
/// outline and animated trim, and 50 masked layers with animated feather. No painter, so this
/// is the cost of evaluating and writing the fields:
/// `cargo test --release -p nvp-core pose_cost_pro -- --ignored --nocapture`.
#[test]
#[ignore = "timing, run by hand"]
fn pose_cost_pro() {
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut data = AnimData::default();
    let sec = Time::from_seconds;
    for i in 0..1000 {
        let id = doc
            .add_layer(None, format!("l{i}"), LayerKind::Pixel)
            .unwrap();
        data.set_xf_base(id, XfParts::default());
        data.set_orient(id, true);
        for (p, a, b, shape) in [
            (
                Prop::Position,
                [0.0, i as f64, 0.0, 0.0],
                [1900.0, 1000.0 - i as f64, 0.0, 0.0],
                EaseShape::Bounce {
                    bounces: 3.0,
                    restitution: 0.5,
                    dir: EaseDir::Out,
                },
            ),
            (
                Prop::Rotation,
                [0.0; 4],
                [360.0, 0.0, 0.0, 0.0],
                EaseShape::Spring {
                    frequency: 3.0,
                    damping: 0.3,
                    dir: EaseDir::Out,
                },
            ),
            (
                Prop::Opacity,
                [0.0; 4],
                [1.0, 0.0, 0.0, 0.0],
                EaseShape::None,
            ),
        ] {
            let tr = data.track_mut(id, p).unwrap();
            for (t, v) in [(sec(0.0), a), (sec(2.0), b), (sec(4.0), a)] {
                let mut k = Key::new(t, v);
                k.shape = shape;
                k.tan_out = [40.0, 80.0];
                tr.put(k, false);
            }
        }
    }
    for i in 0..200 {
        let id = doc
            .add_layer(None, format!("s{i}"), LayerKind::Pixel)
            .unwrap();
        let mut stroke = crate::vector::StrokeStyle::solid([0, 0, 0, 255], 2.0);
        stroke.opts.trim = Some(Trim {
            start: 0.0,
            end: 0.5,
            offset: 0.0,
        });
        let v = VectorData {
            paths: vec![square(0.0, 0.0, 10.0)],
            stroke: Some(stroke),
            ..Default::default()
        };
        doc.replace_vector(id, Some(v)).unwrap();
        let tr = data.shape_track_mut(id, ShapeTarget::Path).unwrap();
        tr.put(sec(0.0), vec![square(0.0, 0.0, 10.0)]);
        tr.put(
            sec(4.0),
            vec![SubPath {
                closed: true,
                nodes: vec![n(0.0, 0.0), n(30.0, 0.0), n(15.0, 30.0)],
            }],
        );
        let tr = data.track_mut(id, Prop::TrimEnd).unwrap();
        tr.put(Key::new(sec(0.0), [0.0; 4]), false);
        tr.put(Key::new(sec(4.0), [1.0, 0.0, 0.0, 0.0]), false);
    }
    for i in 0..50 {
        let id = doc
            .add_layer(None, format!("m{i}"), LayerKind::Pixel)
            .unwrap();
        doc.layer_mut(id).unwrap().mask_shape = Some(Box::new(crate::MaskShape {
            paths: vec![square(0.0, 0.0, 100.0)],
            ..Default::default()
        }));
        let tr = data.track_mut(id, Prop::MaskFeather).unwrap();
        tr.put(Key::new(sec(0.0), [0.0; 4]), false);
        tr.put(Key::new(sec(4.0), [20.0, 0.0, 0.0, 0.0]), false);
    }
    doc.set_anim(std::sync::Arc::new(data));
    let fps = doc.anim().setup.fps;
    let mut report = PoseReport::default();
    pose_into(&mut doc, sec(0.1), &mut report);
    let frames = 150;
    let start = std::time::Instant::now();
    let mut worst = 0.0f64;
    for f in 0..frames {
        let t0 = std::time::Instant::now();
        pose_into(&mut doc, fps.frame_time(f), &mut report);
        worst = worst.max(t0.elapsed().as_secs_f64());
    }
    let mean = start.elapsed().as_secs_f64() / frames as f64;
    eprintln!(
        "pose 1000 layers (bounce, spring, orient, curved) + 200 morphing trimmed shapes + 50 \
         animated masks: mean {:.3} ms, worst {:.3} ms, {} writes in the last frame",
        mean * 1000.0,
        worst * 1000.0,
        report.writes
    );
}
