//! Tests of clocks (time remap, stretch, reverse, freeze, loops), cels, symbol clips and
//! markers.

use std::sync::Arc;

use super::clip::*;
use super::*;
use crate::history::Command;
use crate::layer::LayerKind;
use crate::symbol_commands::{MakeSymbol, PlaceInstance};
use crate::transform::Transform;

fn sec(s: f64) -> Time {
    Time::from_seconds(s)
}

fn v1(x: f64) -> Value {
    [x, 0.0, 0.0, 0.0]
}

fn len10() -> Time {
    sec(10.0)
}

#[test]
fn offset_speed_reverse_freeze_and_loops_map_time() {
    let mut m = TimeMap {
        offset: sec(1.0),
        ..Default::default()
    };
    assert_eq!(m.local(sec(3.0), len10()), sec(2.0));
    // Before its start a clip that plays once holds its first frame.
    assert_eq!(m.local(sec(0.5), len10()), Time::ZERO);
    m.speed = 2.0;
    assert_eq!(m.local(sec(3.0), len10()), sec(4.0));
    m.speed = 0.5;
    assert_eq!(m.local(sec(3.0), len10()), sec(1.0));
    // Reverse plays from the end of the length.
    let r = TimeMap {
        reverse: true,
        length: sec(4.0),
        ..Default::default()
    };
    assert_eq!(r.local(sec(0.0), len10()), sec(4.0));
    assert_eq!(r.local(sec(1.0), len10()), sec(3.0));
    assert_eq!(r.local(sec(9.0), len10()), Time::ZERO);
    // Loops and ping-pong.
    let l = TimeMap {
        mode: LoopMode::Loop,
        length: sec(2.0),
        ..Default::default()
    };
    assert_eq!(l.local(sec(5.5), len10()), sec(1.5));
    let p = TimeMap {
        mode: LoopMode::PingPong,
        length: sec(2.0),
        ..Default::default()
    };
    assert_eq!(p.local(sec(1.5), len10()), sec(1.5));
    assert_eq!(p.local(sec(2.5), len10()), sec(1.5));
    assert_eq!(p.local(sec(4.25), len10()), sec(0.25));
    // A freeze frame wins over everything.
    let f = TimeMap {
        freeze: Some(sec(0.75)),
        speed: 3.0,
        ..Default::default()
    };
    assert_eq!(f.local(sec(7.0), len10()), sec(0.75));
    // Identity is spotted and never stored.
    assert!(TimeMap::default().is_identity());
    let mut a = AnimData::default();
    a.set_time_map(crate::LayerId(1), Some(TimeMap::default()));
    assert!(!a.has_time_maps());
}

#[test]
fn hostile_clock_numbers_are_made_safe() {
    let m = TimeMap {
        offset: Time(i64::MAX),
        speed: f64::NAN,
        length: Time(-5),
        remap: vec![
            Key::new(Time(i64::MIN), [f64::INFINITY, 1.0, 2.0, 3.0]),
            Key::new(Time(5), v1(1.0)),
            Key::new(Time(5), v1(2.0)),
        ],
        ..Default::default()
    }
    .cleaned();
    assert_eq!(m.speed, 1.0);
    assert_eq!(m.length, Time::ZERO);
    assert_eq!(m.remap.len(), 2);
    assert!(m.remap.iter().all(|k| k.v.iter().all(|x| x.is_finite())));
    for t in [i64::MIN, -1, 0, 7, i64::MAX] {
        let _ = m.local(Time(t), len10());
    }
    let tiny = TimeMap {
        speed: 1e-30,
        mode: LoopMode::PingPong,
        ..Default::default()
    }
    .cleaned();
    assert_eq!(tiny.speed, MIN_SPEED);
    let _ = tiny.local(Time(MAX_TIME), Time(1));
}

#[test]
fn a_remap_with_eased_keys_is_a_speed_ramp() {
    let m = TimeMap::default();
    let keys = m.speed_ramp(sec(2.0), sec(4.0), 1.0, 0.25, len10());
    let r = TimeMap {
        remap: keys,
        ..Default::default()
    }
    .cleaned();
    // Before the ramp the clip runs at normal speed, after it at a quarter.
    let speed = |t: f64| {
        let a = r.local(sec(t), len10()).seconds();
        let b = r.local(sec(t + 0.01), len10()).seconds();
        (b - a) / 0.01
    };
    assert!((speed(1.2) - 1.0).abs() < 0.02, "{}", speed(1.2));
    assert!((speed(4.5) - 0.25).abs() < 0.02, "{}", speed(4.5));
    // The speed falls without a jump.
    let mut last = speed(1.9);
    for i in 0..40 {
        let s = speed(2.0 + i as f64 * 0.05);
        assert!(s <= last + 0.05, "speed rises at {i}: {s} after {last}");
        last = s;
    }
    assert!((r.local(sec(2.0), len10()).seconds() - 2.0).abs() < 1e-6);
}

fn keyed_opacity(doc: &mut Document, id: crate::LayerId) -> AnimData {
    let mut a = (*doc.anim_arc()).clone();
    let tr = a.track_mut(id, Prop::Opacity).unwrap();
    tr.put(Key::new(sec(0.0), v1(0.0)), false);
    tr.put(Key::new(sec(4.0), v1(1.0)), false);
    a
}

#[test]
fn layers_inside_a_clocked_group_play_at_the_groups_time() {
    let mut doc = Document::new(32, 32, 72.0);
    let g = doc.add_layer(None, "Comp", LayerKind::Group).unwrap();
    let l = doc.add_layer(Some(g), "Dot", LayerKind::Pixel).unwrap();
    let mut a = keyed_opacity(&mut doc, l);
    a.set_time_map(
        g,
        Some(TimeMap {
            offset: sec(1.0),
            speed: 2.0,
            ..Default::default()
        }),
    );
    // The layer's own clock comes on top of the group's.
    a.set_time_map(
        l,
        Some(TimeMap {
            reverse: true,
            length: sec(4.0),
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(a));
    // At 1.5 s: group time 1 s, layer time 4 - 1 = 3 s -> opacity 0.75.
    pose(&mut doc, sec(1.5));
    assert!((doc.layer(l).unwrap().opacity - 0.75).abs() < 1e-4);
    assert_eq!(local_time(&doc, doc.anim(), l, sec(1.5)), sec(3.0));
    assert_eq!(parent_time(&doc, doc.anim(), g, sec(2.0)), Some(sec(2.0)));
    assert_eq!(parent_time(&doc, doc.anim(), l, sec(2.0)), None);
}

#[test]
fn a_freeze_frame_holds_one_moment_of_a_layer() {
    let mut doc = Document::new(32, 32, 72.0);
    let l = doc.add_layer(None, "Dot", LayerKind::Pixel).unwrap();
    let mut a = keyed_opacity(&mut doc, l);
    a.set_time_map(
        l,
        Some(TimeMap {
            freeze: Some(sec(1.0)),
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(a));
    for t in [0.0, 2.0, 3.9] {
        pose(&mut doc, sec(t));
        assert!((doc.layer(l).unwrap().opacity - 0.25).abs() < 1e-4);
    }
}

fn frame_layer(n: usize) -> (Document, crate::LayerId, Vec<crate::LayerId>) {
    let mut doc = Document::new(16, 16, 72.0);
    let f = doc.add_layer(None, "Walk", LayerKind::Group).unwrap();
    let cels: Vec<_> = (0..n)
        .map(|i| {
            doc.add_layer(Some(f), format!("Cel {}", i + 1), LayerKind::Pixel)
                .unwrap()
        })
        .collect();
    (doc, f, cels)
}

#[test]
fn a_frame_layer_shows_exactly_its_exposed_cel() {
    let (mut doc, f, cels) = frame_layer(3);
    let fps = Fps::default();
    let mut sheet = CelSheet::default();
    // Cel 1 on twos, cel 2 for three frames, a blank frame, cel 3.
    sheet.set(fps.frame_time(0), Some(cels[0]));
    sheet.set(fps.frame_time(2), Some(cels[1]));
    sheet.set(fps.frame_time(5), None);
    sheet.set(fps.frame_time(6), Some(cels[2]));
    let mut a = AnimData::default();
    a.set_cel_sheet(f, Some(sheet));
    doc.set_anim(Arc::new(a));
    let shown = |doc: &Document| -> Vec<bool> {
        cels.iter()
            .map(|&c| doc.layer(c).unwrap().visible)
            .collect()
    };
    pose(&mut doc, fps.frame_time(1));
    assert_eq!(shown(&doc), [true, false, false]);
    pose(&mut doc, fps.frame_time(4));
    assert_eq!(shown(&doc), [false, true, false]);
    pose(&mut doc, fps.frame_time(5));
    assert_eq!(shown(&doc), [false, false, false]);
    let r = pose(&mut doc, fps.frame_time(9));
    assert_eq!(shown(&doc), [false, false, true]);
    assert_eq!(r.writes, 1);
    // Posing the same frame again writes nothing (caches keep their revision).
    let rev = doc.revision();
    let r = pose(&mut doc, fps.frame_time(9));
    assert_eq!(r.writes, 0);
    assert_eq!(doc.revision(), rev);
}

#[test]
fn holds_ripple_later_exposures_and_onion_neighbours_step_over_drawings() {
    let end = sec(10.0);
    let fps = Fps::default();
    let ids: Vec<crate::LayerId> = (1..=4).map(crate::LayerId).collect();
    let mut s = CelSheet::default();
    for (i, &c) in ids.iter().enumerate() {
        s.set(fps.frame_time(i as i64 * 2), Some(c));
    }
    assert_eq!(s.hold(0, end), fps.frame_time(2));
    assert!(s.set_hold(0, fps.frame_time(4), end));
    assert_eq!(s.exposures[1].t, fps.frame_time(4));
    assert_eq!(s.exposures[3].t, fps.frame_time(8));
    assert!(!s.set_hold(0, Time::ZERO, end));
    // The same drawing exposed twice in a row counts once.
    s.set(fps.frame_time(5), Some(ids[1]));
    let mut out = Vec::new();
    // Frame 7 shows cel 3; cel 2 (exposed at 4 and 5) is one drawing before it.
    s.neighbours(fps.frame_time(7), 2, 2, &mut out);
    assert_eq!(out, vec![(-1, ids[1]), (-2, ids[0]), (1, ids[3])]);
    s.neighbours(fps.frame_time(9), 3, 0, &mut out);
    assert_eq!(out, vec![(-1, ids[2]), (-2, ids[1]), (-3, ids[0])]);
    s.neighbours(fps.frame_time(9), 1, 3, &mut out);
    assert_eq!(out, vec![(-1, ids[2])]);
    // Removing with ripple pulls the later ones up.
    let t2 = s.exposures[2].t;
    assert!(s.remove(fps.frame_time(4), true, end));
    assert!(s.exposures[1].t < t2);
    let hostile = CelSheet {
        exposures: vec![
            Exposure {
                t: Time(i64::MAX),
                cel: None,
            },
            Exposure {
                t: Time(-9),
                cel: Some(ids[0]),
            },
            Exposure {
                t: Time(-9),
                cel: Some(ids[1]),
            },
        ],
    }
    .cleaned();
    assert_eq!(hostile.exposures.len(), 2);
    assert_eq!(hostile.exposures[0].t, Time::ZERO);
}

#[test]
fn cels_follow_the_frame_layers_clock() {
    let (mut doc, f, cels) = frame_layer(2);
    let mut sheet = CelSheet::default();
    sheet.set(sec(0.0), Some(cels[0]));
    sheet.set(sec(1.0), Some(cels[1]));
    let mut a = AnimData::default();
    a.set_cel_sheet(f, Some(sheet));
    a.set_time_map(
        f,
        Some(TimeMap {
            mode: LoopMode::Loop,
            length: sec(2.0),
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(a));
    pose(&mut doc, sec(2.5));
    assert!(doc.layer(cels[0]).unwrap().visible);
    pose(&mut doc, sec(3.5));
    assert!(doc.layer(cels[1]).unwrap().visible);
}

/// A symbol whose master holds one layer with keyed opacity, and `n` instances.
fn symbol_clips(n: usize) -> (Document, Vec<crate::LayerId>) {
    let mut doc = Document::new(32, 32, 72.0);
    let dot = doc.add_layer(None, "Dot", LayerKind::Pixel).unwrap();
    let mut mk = MakeSymbol::new(vec![dot], "Blink");
    mk.apply(&mut doc).unwrap();
    let (sym, first) = mk.result().unwrap();
    let mut inst = vec![first];
    for _ in 1..n {
        let mut p = PlaceInstance::new(sym, Transform::IDENTITY);
        p.apply(&mut doc).unwrap();
        inst.push(p.instance().unwrap());
    }
    let a = keyed_opacity(&mut doc, dot);
    doc.set_anim(Arc::new(a));
    (doc, inst)
}

fn child(doc: &Document, g: crate::LayerId) -> crate::LayerId {
    doc.layer(g).unwrap().children[0]
}

#[test]
fn symbol_instances_play_the_master_animation_each_on_its_own_clock() {
    let (mut doc, inst) = symbol_clips(3);
    let mut a = (*doc.anim_arc()).clone();
    a.set_time_map(
        inst[1],
        Some(TimeMap {
            offset: sec(2.0),
            ..Default::default()
        }),
    );
    a.set_time_map(
        inst[2],
        Some(TimeMap {
            mode: LoopMode::Loop,
            length: sec(1.0),
            speed: 2.0,
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(a));
    pose(&mut doc, sec(3.0));
    let op = |doc: &Document, i: usize| doc.layer(child(doc, inst[i])).unwrap().opacity;
    assert!((op(&doc, 0) - 0.75).abs() < 1e-4, "{}", op(&doc, 0));
    assert!((op(&doc, 1) - 0.25).abs() < 1e-4, "{}", op(&doc, 1));
    // 3 s x 2 = 6 s, looped in 1 s -> 0 s.
    assert!(op(&doc, 2).abs() < 1e-4, "{}", op(&doc, 2));
    pose(&mut doc, sec(3.25));
    assert!((op(&doc, 2) - 0.125).abs() < 1e-4, "{}", op(&doc, 2));
}

#[test]
fn a_symbol_inside_a_symbol_plays_nested_with_both_clocks() {
    let (mut doc, inst) = symbol_clips(1);
    // Put the instance into a second symbol and place that twice.
    let mut mk = MakeSymbol::new(vec![inst[0]], "Outer");
    mk.apply(&mut doc).unwrap();
    let (outer_sym, outer) = mk.result().unwrap();
    let mut p = PlaceInstance::new(outer_sym, Transform::IDENTITY);
    p.apply(&mut doc).unwrap();
    let outer2 = p.instance().unwrap();
    let mut a = (*doc.anim_arc()).clone();
    a.set_time_map(
        outer2,
        Some(TimeMap {
            speed: 0.5,
            ..Default::default()
        }),
    );
    doc.set_anim(Arc::new(a));
    pose(&mut doc, sec(2.0));
    let leaf = |doc: &Document, o| child(doc, child(doc, o));
    assert!((doc.layer(leaf(&doc, outer)).unwrap().opacity - 0.5).abs() < 1e-4);
    assert!((doc.layer(leaf(&doc, outer2)).unwrap().opacity - 0.25).abs() < 1e-4);
}

#[test]
fn markers_become_subtitles_and_chapters() {
    let mut a = AnimData::default();
    let mut m = Marker::new(sec(1.5), "Hello\tthere\u{7}");
    m.colour = 99;
    let id = a.add_marker(m).unwrap();
    assert_eq!(a.marker(id).unwrap().name, "Hello there");
    assert_eq!(
        a.marker(id).unwrap().colour as usize,
        MARKER_COLOURS.len() - 1
    );
    a.add_marker(Marker {
        duration: sec(0.5),
        ..Marker::new(sec(4.0), "Two")
    });
    a.add_marker(Marker {
        layer: Some(crate::LayerId(3)),
        ..Marker::new(sec(2.0), "Layer only")
    });
    let srt = markers_srt(a.markers(), sec(10.0));
    assert!(srt.starts_with(
        "1\n00:00:01,500 --> 00:00:04,000\nHello there\n\n2\n00:00:04,000 --> 00:00:04,500\nTwo"
    ));
    assert!(!srt.contains("Layer only"));
    let ch = markers_chapters(a.markers());
    assert_eq!(
        ch,
        "00:00:00.000 Intro\n00:00:01.500 Hello there\n00:00:04.000 Two\n"
    );
    assert_eq!(a.marker_after(sec(1.5), true, &[]), Some(sec(4.0)));
    assert_eq!(
        a.marker_after(sec(1.5), true, &[crate::LayerId(3)]),
        Some(sec(2.0))
    );
    assert_eq!(a.marker_after(sec(1.5), false, &[]), None);
    assert!(a.remove_marker(id).is_some());
    let long = "x".repeat(1000);
    assert!(clean_name(&long).len() <= MAX_MARKER_NAME);
    assert_eq!(marker_colour("Blue"), Some(5));
    assert_eq!(marker_colour("12"), None);
}

#[test]
fn clocks_cels_and_markers_undo_with_the_animation_and_go_with_their_layer() {
    let (mut doc, f, cels) = frame_layer(2);
    let mut h = crate::history::History::new();
    let mut a = AnimData::default();
    let mut sheet = CelSheet::default();
    sheet.set(Time::ZERO, Some(cels[1]));
    a.set_cel_sheet(f, Some(sheet));
    a.set_time_map(
        f,
        Some(TimeMap {
            speed: 2.0,
            ..Default::default()
        }),
    );
    a.add_marker(Marker {
        layer: Some(f),
        ..Marker::new(sec(1.0), "Hit")
    });
    h.execute(Box::new(SetAnim::new("Cels", a)), &mut doc)
        .unwrap();
    assert!(doc.anim().is_frame_layer(f));
    h.undo(&mut doc).unwrap();
    assert!(!doc.anim().is_frame_layer(f));
    assert!(doc.anim().markers().is_empty());
    h.redo(&mut doc).unwrap();
    let mut a = (*doc.anim_arc()).clone();
    a.forget_layer(f);
    assert!(!a.is_frame_layer(f) && !a.has_time_maps() && a.markers().is_empty());
}

/// Pose cost of clocks, cels and symbol clips next to the plain E1 case (release:
/// `cargo test --release -p nvp-core pose_cost_clips -- --ignored --nocapture`).
#[test]
#[ignore]
fn pose_cost_clips() {
    let frames = 150;
    let time = |doc: &mut Document, label: &str| {
        let fps = doc.anim().setup.fps;
        let mut report = PoseReport::default();
        pose_into(doc, sec(0.1), &mut report);
        let start = std::time::Instant::now();
        let mut worst = 0.0f64;
        for f in 0..frames {
            let t0 = std::time::Instant::now();
            pose_into(doc, fps.frame_time(f), &mut report);
            worst = worst.max(t0.elapsed().as_secs_f64());
        }
        let mean = start.elapsed().as_secs_f64() / frames as f64;
        eprintln!(
            "{label}: mean {:.3} ms, worst {:.3} ms, {} writes",
            mean * 1000.0,
            worst * 1000.0,
            report.writes
        );
    };
    let tracks = |a: &mut AnimData, id: crate::LayerId, i: usize| {
        a.set_xf_base(id, XfParts::default());
        for (p, x, y) in [
            (
                Prop::Position,
                [0.0, i as f64, 0.0, 0.0],
                [1900.0, 900.0, 0.0, 0.0],
            ),
            (Prop::Rotation, v1(0.0), v1(360.0)),
            (Prop::Opacity, v1(0.0), v1(1.0)),
        ] {
            let tr = a.track_mut(id, p).unwrap();
            for (t, v) in [(sec(0.0), x), (sec(2.0), y), (sec(4.0), x)] {
                let mut k = Key::new(t, v);
                NamedEase::EasyEase.apply(&mut k);
                tr.put(k, false);
            }
        }
    };
    // Baseline: 1000 layers x 3 eased tracks, no clocks (the E1 case).
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut a = AnimData::default();
    let mut groups = Vec::new();
    for gi in 0..50 {
        let g = doc
            .add_layer(None, format!("g{gi}"), LayerKind::Group)
            .unwrap();
        groups.push(g);
        for i in 0..20 {
            let id = doc
                .add_layer(Some(g), format!("l{i}"), LayerKind::Pixel)
                .unwrap();
            tracks(&mut a, id, i);
        }
    }
    doc.set_anim(Arc::new(a.clone()));
    time(&mut doc, "baseline 1000 layers x 3 tracks in 50 groups");
    // The same with a clock on every group and every layer.
    for (gi, &g) in groups.iter().enumerate() {
        a.set_time_map(
            g,
            Some(TimeMap {
                offset: sec(gi as f64 * 0.01),
                speed: 1.5,
                mode: LoopMode::Loop,
                length: sec(3.0),
                ..Default::default()
            }),
        );
        for &c in &doc.layer(g).unwrap().children.clone() {
            a.set_time_map(
                c,
                Some(TimeMap {
                    reverse: true,
                    length: sec(4.0),
                    ..Default::default()
                }),
            );
        }
    }
    doc.set_anim(Arc::new(a));
    time(&mut doc, "1000 layers x 3 tracks, 1050 clocks");
    // 50 frame layers of 24 cels on twos.
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut a = AnimData::default();
    for fi in 0..50 {
        let f = doc
            .add_layer(None, format!("f{fi}"), LayerKind::Group)
            .unwrap();
        let mut sheet = CelSheet::default();
        for c in 0..24 {
            let id = doc
                .add_layer(Some(f), format!("c{c}"), LayerKind::Pixel)
                .unwrap();
            sheet.set(Fps::default().frame_time(c * 2), Some(id));
        }
        a.set_cel_sheet(f, Some(sheet));
    }
    doc.set_anim(Arc::new(a));
    time(&mut doc, "50 frame layers x 24 cels");
    // 20 instances of a symbol whose master holds 50 animated layers.
    let mut doc = Document::new(1920, 1080, 72.0);
    let ids: Vec<_> = (0..50)
        .map(|i| {
            doc.add_layer(None, format!("m{i}"), LayerKind::Pixel)
                .unwrap()
        })
        .collect();
    let mut mk = MakeSymbol::new(ids, "Clip");
    mk.apply(&mut doc).unwrap();
    let (sym, first) = mk.result().unwrap();
    let mut inst = vec![first];
    for _ in 1..20 {
        let mut p = PlaceInstance::new(sym, Transform::IDENTITY);
        p.apply(&mut doc).unwrap();
        inst.push(p.instance().unwrap());
    }
    let master = doc.symbol_master(sym).unwrap();
    let mut a = AnimData::default();
    for (i, &c) in doc
        .layer(master)
        .unwrap()
        .children
        .clone()
        .iter()
        .enumerate()
    {
        tracks(&mut a, c, i);
    }
    for (i, &g) in inst.iter().enumerate() {
        a.set_time_map(
            g,
            Some(TimeMap {
                offset: sec(i as f64 * 0.1),
                ..Default::default()
            }),
        );
    }
    doc.set_anim(Arc::new(a));
    time(
        &mut doc,
        "20 clips x 50 animated layers (1050 layers posed)",
    );
}
