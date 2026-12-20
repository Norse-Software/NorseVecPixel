use super::*;
use crate::history::{Command, History};
use crate::layer::LayerKind;
use crate::transform::Transform;

fn sec(s: f64) -> Time {
    Time::from_seconds(s)
}

fn v1(x: f64) -> Value {
    [x, 0.0, 0.0, 0.0]
}

fn v2(x: f64, y: f64) -> Value {
    [x, y, 0.0, 0.0]
}

#[test]
fn common_frame_rates_are_whole_flicks_per_frame_and_never_drift() {
    for (num, den) in [
        (24, 1),
        (25, 1),
        (30, 1),
        (48, 1),
        (50, 1),
        (60, 1),
        (90, 1),
        (120, 1),
        (24000, 1001),
        (30000, 1001),
        (60000, 1001),
    ] {
        let fps = Fps { num, den };
        assert_eq!(
            (den as i64 * FLICKS) % num as i64,
            0,
            "{num}/{den} is not whole flicks"
        );
        // 24 hours of frames land exactly where they should.
        let n = (fps.as_f64() * 24.0 * 3600.0).floor() as i64 - 1;
        let t = fps.frame_time(n);
        assert_eq!(fps.frame_at(t), n);
        assert_eq!(fps.frame_at(Time(t.0 - 1)), n - 1);
    }
    assert_eq!(
        Fps::from_f64(29.97),
        Some(Fps {
            num: 30000,
            den: 1001
        })
    );
    assert_eq!(
        Fps::from_f64(23.976),
        Some(Fps {
            num: 24000,
            den: 1001
        })
    );
    assert_eq!(Fps::from_f64(25.0), Some(Fps { num: 25, den: 1 }));
    assert_eq!(Fps::from_f64(f64::NAN), None);
    assert_eq!(Fps::from_f64(0.0), None);
    assert_eq!(Fps { num: 0, den: 0 }.cleaned(), Fps::default());
    assert_eq!(
        Fps {
            num: 30000,
            den: 1001
        }
        .label(),
        "29.97"
    );
    assert_eq!(Fps::default().timecode(30 * 61 + 5), "00:01:01:05");
    assert_eq!(Fps::default().frame_at(Time(-1)), -1);
    assert_eq!(
        Fps::default().snap(Time(FLICKS / 30 / 2 + 3)),
        Fps::default().frame_time(1)
    );
}

#[test]
fn linear_hold_and_steps_interpolate_as_expected() {
    let mut keys = vec![Key::new(sec(0.0), v1(0.0)), Key::new(sec(1.0), v1(10.0))];
    assert_eq!(evaluate(&keys, sec(-1.0), 1, false).unwrap()[0], 0.0);
    assert!((evaluate(&keys, sec(0.25), 1, false).unwrap()[0] - 2.5).abs() < 1e-9);
    assert_eq!(evaluate(&keys, sec(2.0), 1, false).unwrap()[0], 10.0);
    keys[0].out = Interp::Hold;
    assert_eq!(evaluate(&keys, sec(0.99), 1, false).unwrap()[0], 0.0);
    assert_eq!(evaluate(&keys, sec(1.0), 1, false).unwrap()[0], 10.0);
    keys[0].out = Interp::Linear;
    keys[0].steps = 4;
    assert!((evaluate(&keys, sec(0.3), 1, false).unwrap()[0] - 2.5).abs() < 1e-9);
    assert!((evaluate(&keys, sec(0.74), 1, false).unwrap()[0] - 5.0).abs() < 1e-9);
    assert!(evaluate(&[], sec(0.0), 1, false).is_none());
}

#[test]
fn the_cubic_solver_matches_the_standard_ease_curve() {
    // The common "ease" curve (0.25, 0.1, 0.25, 1): published values at x = 0.25, 0.5, 0.75.
    let e = |x| cubic_ease(x, 0.25, 0.1, 0.25, 1.0);
    assert!((e(0.5) - 0.8024).abs() < 1e-3, "{}", e(0.5));
    assert!((e(0.25) - 0.4085).abs() < 2e-3, "{}", e(0.25));
    assert!((e(0.75) - 0.9604).abs() < 2e-3, "{}", e(0.75));
    // The straight line stays straight.
    for i in 0..=10 {
        let x = i as f64 / 10.0;
        assert!((cubic_ease(x, 1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0) - x).abs() < 1e-9);
    }
}

#[test]
fn easy_ease_is_symmetric_and_slow_at_both_ends() {
    let mut a = Key::new(sec(0.0), v1(0.0));
    let mut b = Key::new(sec(2.0), v1(100.0));
    NamedEase::EasyEase.apply(&mut a);
    NamedEase::EasyEase.apply(&mut b);
    let keys = [a, b];
    let at = |s| evaluate(&keys, sec(s), 1, false).unwrap()[0];
    assert!((at(1.0) - 50.0).abs() < 1e-6, "{}", at(1.0));
    assert!(at(0.1) < 5.0 * 0.5, "slow start: {}", at(0.1));
    assert!(100.0 - at(1.9) < 5.0 * 0.5, "slow end: {}", at(1.9));
    assert!((at(0.5) + at(1.5) - 100.0).abs() < 1e-6, "symmetric");
    // Ease in only: fast start, slow end.
    let mut c = Key::new(sec(0.0), v1(0.0));
    let mut d = Key::new(sec(2.0), v1(100.0));
    NamedEase::EaseIn.apply(&mut d);
    NamedEase::Linear.apply(&mut c);
    let keys = [c, d];
    let at = |s| evaluate(&keys, sec(s), 1, false).unwrap()[0];
    assert!(at(1.0) > 50.0);
}

#[test]
fn speeds_set_the_slope_of_the_eased_curve() {
    let mut a = Key::new(sec(0.0), v1(0.0));
    let mut b = Key::new(sec(1.0), v1(10.0));
    a.out = Interp::Bezier;
    b.inn = Interp::Bezier;
    // Speeds equal to the straight speed give a straight line.
    a.ease_out = Ease {
        speed: 10.0,
        influence: 0.5,
    };
    b.ease_in = Ease {
        speed: 10.0,
        influence: 0.5,
    };
    let keys = [a, b];
    for i in 0..=10 {
        let s = i as f64 / 10.0;
        let v = evaluate(&keys, sec(s), 1, false).unwrap()[0];
        assert!((v - 10.0 * s).abs() < 1e-3, "{s}: {v}");
    }
}

#[test]
fn a_curved_position_path_is_walked_by_length() {
    let mut a = Key::new(sec(0.0), v2(0.0, 0.0));
    let mut b = Key::new(sec(1.0), v2(100.0, 0.0));
    a.tan_out = [0.0, 60.0];
    b.tan_in = [0.0, 60.0];
    let keys = [a, b];
    // Half way in time = half way by length: on the symmetric arc that is the middle.
    let m = evaluate(&keys, sec(0.5), 2, true).unwrap();
    assert!((m[0] - 50.0).abs() < 0.5, "{m:?}");
    assert!(m[1] > 40.0, "the path bulges: {m:?}");
    // Even spacing: the distances covered in equal times are equal.
    let p = |s| evaluate(&keys, sec(s), 2, true).unwrap();
    let mut prev = p(0.0);
    let mut steps = Vec::new();
    for i in 1..=10 {
        let q = p(i as f64 / 10.0);
        steps.push((q[0] - prev[0]).hypot(q[1] - prev[1]));
        prev = q;
    }
    let (lo, hi) = steps
        .iter()
        .fold((f64::MAX, 0.0f64), |(l, h), &s| (l.min(s), h.max(s)));
    assert!(hi / lo < 1.05, "{steps:?}");
    // Without tangents the path is straight.
    let keys = [
        Key::new(sec(0.0), v2(0.0, 0.0)),
        Key::new(sec(1.0), v2(10.0, 20.0)),
    ];
    assert_eq!(evaluate(&keys, sec(0.5), 2, true).unwrap(), v2(5.0, 10.0));
}

#[test]
fn hostile_tracks_are_made_safe() {
    let mut t = Track::new(LayerId(1), Prop::Opacity);
    t.keys = vec![
        Key::new(Time(i64::MAX), v1(f64::NAN)),
        Key::new(sec(1.0), v1(5.0)),
        Key::new(sec(1.0), v1(0.5)),
        Key::new(Time(i64::MIN), v1(f64::INFINITY)),
    ];
    t.keys[1].ease_in.influence = f64::NAN;
    t.expression = Some("x".repeat(MAX_EXPRESSION + 10) + "\u{e9}");
    t.modifiers = vec![
        Modifier {
            kind: "wiggle".into(),
            params: vec![f64::NAN],
            enabled: true,
        };
        100
    ];
    let t = t.cleaned();
    assert_eq!(t.keys.len(), 3);
    assert!(t.keys.windows(2).all(|w| w[0].t < w[1].t));
    assert!(t.keys.iter().all(|k| k.v.iter().all(|x| x.is_finite())));
    assert!(t.keys.iter().all(|k| k.t.0.abs() <= MAX_TIME));
    assert!(
        t.keys.iter().all(|k| (0.0..=1.0).contains(&k.v[0])),
        "opacity clamped"
    );
    assert!(t.expression.as_ref().unwrap().len() <= MAX_EXPRESSION);
    assert_eq!(t.modifiers.len(), MAX_MODIFIERS);
    assert!(t.modifiers[0].params[0].is_finite());
    // Caps: too many keys and tracks are cut, never a panic.
    let mut many = Track::new(LayerId(1), Prop::Rotation);
    many.keys = (0..MAX_KEYS as i64 + 50)
        .map(|i| Key::new(Time(i), v1(0.0)))
        .collect();
    assert_eq!(many.cleaned().keys.len(), MAX_KEYS);
    let tracks: Vec<Track> = (0..(MAX_TRACKS + 10) as u32)
        .map(|i| {
            let mut t = Track::new(LayerId(i), Prop::Opacity);
            t.keys.push(Key::new(Time::ZERO, v1(1.0)));
            t
        })
        .collect();
    let data = AnimData::from_parts(
        AnimSetup {
            fps: Fps { num: 0, den: 0 },
            duration: Time(-5),
            work_start: Time(i64::MAX),
            work_end: Time(i64::MIN),
            loop_play: false,
            motion_blur: Default::default(),
        },
        tracks,
        vec![],
    );
    assert_eq!(data.track_count(), MAX_TRACKS);
    let s = data.setup;
    assert!(s.duration.0 >= s.fps.frame_len());
    assert!(s.work_start < s.work_end && s.work_end <= s.duration);
}

#[test]
fn transform_channels_compose_and_decompose_exactly_enough() {
    let p = XfParts {
        anchor: [20.0, 10.0],
        position: [300.0, 200.0],
        scale: [1.5, -0.75],
        rotation: 33.0,
        skew: 12.0,
    };
    let m = p.compose();
    // The anchor lands on the position.
    let (x, y) = m.apply((20.0, 10.0));
    assert!((x - 300.0).abs() < 1e-3 && (y - 200.0).abs() < 1e-3);
    let q = XfParts::decompose(m, [20.0, 10.0]);
    assert!((q.rotation - p.rotation).abs() < 1e-3, "{q:?}");
    assert!((q.skew - p.skew).abs() < 1e-3, "{q:?}");
    assert!((q.scale[0] - p.scale[0]).abs() < 1e-4 && (q.scale[1] - p.scale[1]).abs() < 1e-4);
    assert!((q.position[0] - 300.0).abs() < 1e-3);
    // Hostile channels never give a broken map.
    let bad = XfParts {
        anchor: [f64::NAN, 0.0],
        position: [f64::INFINITY, 0.0],
        scale: [0.0, f64::NAN],
        rotation: f64::NAN,
        skew: 90.0,
    }
    .compose();
    assert!(
        [bad.a, bad.b, bad.c, bad.d, bad.tx, bad.ty]
            .iter()
            .all(|v| v.is_finite())
    );
    assert!(bad.determinant().abs() > 0.0);
}

/// A document with one 40 x 20 opaque block and a fade + slide.
fn demo() -> (Document, LayerId) {
    let mut doc = Document::new(200, 100, 72.0);
    let id = doc.add_layer(None, "Logo", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(0, 0, 40, 20, [255, 0, 0, 255]);
    let mut a = AnimData::default();
    a.set_xf_base(
        id,
        XfParts {
            anchor: [20.0, 10.0],
            position: [20.0, 10.0],
            ..Default::default()
        },
    );
    let t = a.track_mut(id, Prop::Position).unwrap();
    t.put(Key::new(sec(0.0), v2(20.0, 10.0)), false);
    t.put(Key::new(sec(1.0), v2(120.0, 50.0)), false);
    let t = a.track_mut(id, Prop::Opacity).unwrap();
    t.put(Key::new(sec(0.0), v1(1.0)), false);
    t.put(Key::new(sec(1.0), v1(0.0)), false);
    doc.set_anim(std::sync::Arc::new(a));
    (doc, id)
}

#[test]
fn pose_sets_the_fields_and_is_deterministic_and_idempotent() {
    let (mut doc, id) = demo();
    let r = pose(&mut doc, sec(0.5));
    assert_eq!(r.writes, 2);
    let l = doc.layer(id).unwrap();
    assert!((l.opacity - 0.5).abs() < 1e-6);
    let (x, y) = l.transform.apply((20.0, 10.0));
    assert!(
        (x - 70.0).abs() < 1e-3 && (y - 30.0).abs() < 1e-3,
        "{x} {y}"
    );
    // Posing again at the same time writes nothing and keeps the revision.
    let rev = doc.revision();
    let again = pose(&mut doc, sec(0.5));
    assert_eq!(again.writes, 0);
    assert_eq!(doc.revision(), rev);
    // Any route to the same time gives the same fields, bit for bit.
    let direct = document_at(&doc, sec(0.25));
    let mut walked = doc.clone();
    for s in [0.9, 0.1, 0.7, 0.25] {
        pose(&mut walked, sec(s));
    }
    let (a, b) = (
        direct.layer(id).unwrap().clone(),
        walked.layer(id).unwrap().clone(),
    );
    assert_eq!(a.transform, b.transform);
    assert_eq!(a.opacity, b.opacity);
    // The source document is not touched by document_at.
    assert!((doc.layer(id).unwrap().opacity - 0.5).abs() < 1e-6);
}

#[test]
fn a_still_document_is_left_alone() {
    let mut doc = Document::new(10, 10, 72.0);
    doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
    let rev = doc.revision();
    let r = pose(&mut doc, sec(3.0));
    assert_eq!(r.writes, 0);
    assert_eq!(doc.revision(), rev);
}

#[test]
fn visibility_holds_and_settings_of_filters_animate() {
    let mut doc = Document::new(10, 10, 72.0);
    let l = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
    let f = doc
        .add_filter_layer(
            None,
            "Blur",
            crate::filter::Filter::GaussianBlur { radius: 1.0 },
        )
        .unwrap();
    let mut a = AnimData::default();
    let t = a.track_mut(l, Prop::Visible).unwrap();
    t.put(Key::new(sec(0.0), v1(1.0)), false);
    t.put(Key::new(sec(1.0), v1(0.0)), false);
    assert!(prop::applies(&doc, f, Prop::Filter(0)));
    assert!(!prop::applies(&doc, f, Prop::Filter(9)));
    let t = a.track_mut(f, Prop::Filter(0)).unwrap();
    t.put(Key::new(sec(0.0), v1(0.0)), false);
    t.put(Key::new(sec(1.0), v1(10.0)), false);
    doc.set_anim(std::sync::Arc::new(a));
    pose(&mut doc, sec(0.9));
    assert!(doc.layer(l).unwrap().visible, "held until the next key");
    match doc.filter(f) {
        Some(crate::filter::Filter::GaussianBlur { radius }) => {
            assert!((radius - 9.0).abs() < 1e-4)
        }
        other => panic!("{other:?}"),
    }
    pose(&mut doc, sec(1.0));
    assert!(!doc.layer(l).unwrap().visible);
}

#[test]
fn set_anim_undoes_and_redoes_as_one_step() {
    let (mut doc, id) = demo();
    let mut h = History::new();
    let mut data = (*doc.anim_arc()).clone();
    data.track_mut(id, Prop::Rotation)
        .unwrap()
        .put(Key::new(sec(0.0), v1(45.0)), false);
    h.execute(Box::new(SetAnim::new("Add key", data)), &mut doc)
        .unwrap();
    assert!(doc.anim().track(id, Prop::Rotation).is_some());
    h.undo(&mut doc).unwrap();
    assert!(doc.anim().track(id, Prop::Rotation).is_none());
    assert!(doc.anim().track(id, Prop::Position).is_some());
    h.redo(&mut doc).unwrap();
    assert!(doc.anim().track(id, Prop::Rotation).is_some());
    let mut bad = SetAnim::new("x", AnimData::default());
    assert!(bad.revert(&mut doc).is_err());
}

#[test]
fn tracks_of_missing_layers_and_properties_are_dropped_on_load() {
    let (mut doc, id) = demo();
    let mut a = (*doc.anim_arc()).clone();
    a.track_mut(LayerId(999), Prop::Opacity)
        .unwrap()
        .put(Key::new(Time::ZERO, v1(1.0)), false);
    a.track_mut(id, Prop::Filter(0))
        .unwrap()
        .put(Key::new(Time::ZERO, v1(1.0)), false);
    doc.load_anim(a);
    assert!(doc.anim().track(LayerId(999), Prop::Opacity).is_none());
    assert!(doc.anim().track(id, Prop::Filter(0)).is_none());
    assert!(doc.anim().track(id, Prop::Position).is_some());
}

#[test]
fn property_ids_round_trip() {
    let all = [
        Prop::Anchor,
        Prop::Position,
        Prop::Scale,
        Prop::Rotation,
        Prop::Skew,
        Prop::Opacity,
        Prop::FillOpacity,
        Prop::Visible,
        Prop::Filter(3),
        Prop::Adjust(0),
        Prop::Effect(9, 2),
        Prop::ShapeFill,
        Prop::ShapeStroke,
        Prop::ShapeStrokeWidth,
        Prop::TextSize,
        Prop::TextColour,
    ];
    for p in all {
        assert_eq!(Prop::parse(&p.id()), Some(p), "{}", p.id());
    }
    for bad in [
        "",
        "filter",
        "filter/x",
        "filter/1/2",
        "effect/none/1",
        "../x",
        "position ",
    ] {
        if bad == "position " {
            assert_eq!(Prop::parse(bad), Some(Prop::Position));
        } else {
            assert_eq!(Prop::parse(bad), None, "{bad}");
        }
    }
}

#[test]
fn the_transform_follows_a_shape_s_origin_when_the_shape_is_drawn_again() {
    // A shape layer's channels live in shape space: moving the origin keeps the canvas place.
    let mut doc = Document::new(100, 100, 72.0);
    let id = doc.add_layer(None, "s", LayerKind::Pixel).unwrap();
    let data = crate::vector::VectorData {
        origin: (5, 7),
        ..Default::default()
    };
    doc.replace_vector(id, Some(data)).unwrap();
    doc.layer_mut(id).unwrap().transform = Transform::translate(5.0, 7.0);
    let m = xform::content_transform(&doc, id, doc.layer(id).unwrap().transform);
    assert_eq!(m.apply((10.0, 10.0)), (10.0, 10.0));
}

/// Cost of `pose` with 100 and 1000 layers, each with position, rotation and opacity keyed
/// (eased): `cargo test --release -p nvp-core pose_cost -- --ignored --nocapture`.
#[test]
#[ignore = "timing, run by hand"]
fn pose_cost() {
    for n in [100usize, 1000] {
        let mut doc = Document::new(1920, 1080, 72.0);
        let mut data = AnimData::default();
        for i in 0..n {
            let id = doc
                .add_layer(None, format!("l{i}"), LayerKind::Pixel)
                .unwrap();
            data.set_xf_base(id, XfParts::default());
            for (p, a, b) in [
                (
                    Prop::Position,
                    v2(0.0, i as f64),
                    v2(1900.0, 1000.0 - i as f64),
                ),
                (Prop::Rotation, v1(0.0), v1(360.0)),
                (Prop::Opacity, v1(0.0), v1(1.0)),
            ] {
                let tr = data.track_mut(id, p).unwrap();
                for (t, v) in [(sec(0.0), a), (sec(2.0), b), (sec(4.0), a)] {
                    let mut k = Key::new(t, v);
                    NamedEase::EasyEase.apply(&mut k);
                    tr.put(k, false);
                }
            }
        }
        doc.set_anim(std::sync::Arc::new(data));
        let fps = doc.anim().setup.fps;
        let mut report = PoseReport::default();
        let frames = 150;
        // Warm up, then time every frame of 5 s at 30 fps.
        pose_into(&mut doc, sec(0.1), &mut report);
        let start = std::time::Instant::now();
        let mut worst = 0.0f64;
        for f in 0..frames {
            let t0 = std::time::Instant::now();
            pose_into(&mut doc, fps.frame_time(f), &mut report);
            worst = worst.max(t0.elapsed().as_secs_f64());
        }
        let mean = start.elapsed().as_secs_f64() / frames as f64;
        eprintln!(
            "pose {n} layers x 3 tracks: mean {:.3} ms, worst {:.3} ms, {} writes in the last frame",
            mean * 1000.0,
            worst * 1000.0,
            report.writes
        );
    }
}
