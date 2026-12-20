use super::*;
use crate::anim::{self, AnimData, Key, Prop, Time, Track};
use crate::history::History;
use crate::warp::WarpKind;

fn square_layer(doc: &mut Document) -> LayerId {
    let id = doc.add_layer(None, "art", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(20, 20, 100, 60, [200, 50, 50, 255]);
    id
}

fn puppet_of(doc: &Document, id: LayerId, cell: u32) -> Puppet {
    let img = doc.pixels(id).unwrap();
    Puppet::build(
        [0, 0, img.width() as i32, img.height() as i32],
        cell,
        |x, y| {
            if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
                0
            } else {
                img.pixel(x as u32, y as u32)[3]
            }
        },
    )
    .unwrap()
}

fn posed(doc: &Document, id: LayerId) -> Vec<[f32; 2]> {
    match &doc.warp(id).unwrap().kind {
        WarpKind::Triangles { posed, .. } => posed.clone(),
        _ => panic!("not a triangle warp"),
    }
}

#[test]
fn the_mesh_covers_only_what_shows() {
    let mut doc = Document::new(200, 120, 72.0);
    let id = square_layer(&mut doc);
    let p = puppet_of(&doc, id, 10);
    // 100 x 60 at cells of 10 starting on a cell edge: 10 x 6 cells, two triangles each.
    assert_eq!(p.tris.len(), 2 * 10 * 6);
    assert_eq!(p.rest.len(), 11 * 7);
    assert!(p.covers([50.0, 50.0]));
    assert!(!p.covers([5.0, 5.0]));
    assert!(p.rest.iter().all(|q| (20.0..=120.0).contains(&q[0])));
    // A very fine cell is made coarser to stay under the cap.
    let big = Puppet::build([0, 0, 4000, 4000], 2, |_, _| 255).unwrap();
    assert!(big.tris.len() <= MAX_PUPPET_TRIANGLES);
    assert!(Puppet::build([0, 0, 10, 10], 4, |_, _| 0).is_none());
}

#[test]
fn a_puppet_without_pins_shows_the_picture_unchanged_and_one_pin_moves_it() {
    let mut doc = Document::new(200, 120, 72.0);
    let id = square_layer(&mut doc);
    let mut p = puppet_of(&doc, id, 10);
    doc.set_puppet(id, Some(p.clone())).unwrap();
    assert!(doc.warp(id).unwrap().is_identity());
    let mut pin = PuppetPin::new(0, [70.0, 50.0]);
    pin.pos = [80.0, 45.0];
    p.pins.push(pin);
    doc.set_puppet(id, Some(p)).unwrap();
    let q = posed(&doc, id);
    let r = doc.puppet(id).unwrap().rest.clone();
    for (a, b) in q.iter().zip(r.iter()) {
        assert!((a[0] - b[0] - 10.0).abs() < 1e-3 && (a[1] - b[1] + 5.0).abs() < 1e-3);
    }
    // Removing the puppet removes its warp.
    doc.set_puppet(id, None).unwrap();
    assert!(doc.warp(id).is_none());
}

#[test]
fn two_pins_turn_the_mesh_without_shearing_it() {
    let rest: Vec<[f32; 2]> = (0..20)
        .flat_map(|j| (0..20).map(move |i| [i as f32 * 5.0, j as f32 * 5.0]))
        .collect();
    let from = [[0.0, 50.0], [100.0, 50.0]];
    // Turn the line between the pins by 90 degrees about (50, 50).
    let to = [[50.0, 0.0], [50.0, 100.0]];
    let mut out = Vec::new();
    mls_rigid(&rest, &from, &to, &[1.0; 2], &[0.0; 2], &mut out);
    for (a, b) in rest.iter().zip(&out) {
        let want = [50.0 - (a[1] - 50.0), 50.0 + (a[0] - 50.0)];
        assert!(
            (b[0] - want[0]).abs() < 1e-2 && (b[1] - want[1]).abs() < 1e-2,
            "{a:?} -> {b:?}, want {want:?}"
        );
    }
    // A pin with a radius leaves far points where they are.
    let from = [[0.0, 0.0], [10.0, 0.0]];
    let to = [[0.0, 5.0], [10.0, 5.0]];
    mls_rigid(
        &[[500.0, 500.0], [5.0, 0.0]],
        &from,
        &to,
        &[1.0; 2],
        &[20.0; 2],
        &mut out,
    );
    assert!((out[0][1] - 500.0).abs() < 1e-3, "{:?}", out[0]);
    assert!((out[1][1] - 5.0).abs() < 0.5, "{:?}", out[1]);
}

fn two_bones(doc: &mut Document) -> (LayerId, LayerId) {
    let a = doc.add_layer(None, "upper", LayerKind::Group).unwrap();
    doc.layer_mut(a).unwrap().transform = Transform::translate(100.0, 100.0);
    doc.set_bone(a, Some(Bone::new(50.0))).unwrap();
    let b = doc.add_layer(Some(a), "lower", LayerKind::Group).unwrap();
    doc.layer_mut(b).unwrap().transform = Transform::translate(50.0, 0.0);
    doc.set_bone(b, Some(Bone::new(40.0))).unwrap();
    (a, b)
}

fn tip(doc: &Document, id: LayerId) -> [f32; 2] {
    let l = doc.bone(id).unwrap().length;
    let p = doc.effective_transform(id).apply((l, 0.0));
    [p.0, p.1]
}

#[test]
fn two_bone_ik_puts_the_tip_on_a_reachable_target_and_points_at_a_far_one() {
    let mut doc = Document::new(400, 400, 72.0);
    let (a, b) = two_bones(&mut doc);
    for (bend, target) in [
        (true, [150.0, 160.0]),
        (false, [120.0, 60.0]),
        (true, [60.0, 120.0]),
    ] {
        let mut bone = doc.bone(b).unwrap().clone();
        bone.ik = Some(Ik {
            target,
            bend,
            enabled: true,
        });
        doc.set_bone(b, Some(bone)).unwrap();
        let t = tip(&doc, b);
        assert!(
            (t[0] - target[0]).hypot(t[1] - target[1]) < 0.05,
            "tip {t:?} target {target:?}"
        );
        // The lengths stay.
        let ha = doc.effective_transform(a).apply((0.0, 0.0));
        assert!((ha.0 - 100.0).abs() < 1e-3 && (ha.1 - 100.0).abs() < 1e-3);
        // Solving again changes nothing.
        assert_eq!(doc.resolve_rigs(), 0);
    }
    // Out of reach: the chain is straight, towards the target.
    let mut bone = doc.bone(b).unwrap().clone();
    bone.ik = Some(Ik {
        target: [400.0, 100.0],
        bend: true,
        enabled: true,
    });
    doc.set_bone(b, Some(bone)).unwrap();
    let t = tip(&doc, b);
    assert!(
        (t[1] - 100.0).abs() < 1.0 && (t[0] - 190.0).abs() < 1.0,
        "{t:?}"
    );
    assert!(doc.ik_driven(a) && doc.ik_driven(b));
}

#[test]
fn a_skinned_mesh_and_a_bound_pin_follow_the_bones() {
    let mut doc = Document::new(400, 300, 72.0);
    let id = doc.add_layer(None, "arm", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(100, 90, 100, 20, [10, 200, 10, 255]);
    let (a, b) = two_bones(&mut doc);
    let mut p = puppet_of(&doc, id, 10);
    let bones = [a, b];
    let ends: Vec<([f32; 2], [f32; 2])> = bones
        .iter()
        .map(|&x| {
            let l = doc.bone(x).unwrap().length;
            let e = doc.effective_transform(x);
            let (h, t) = (e.apply((0.0, 0.0)), e.apply((l, 0.0)));
            ([h.0, h.1], [t.0, t.1])
        })
        .collect();
    p.skin = Some(Skin {
        bones: bones.to_vec(),
        bind: bones.iter().map(|&x| doc.effective_transform(x)).collect(),
        weights: p.rest.iter().map(|&q| auto_weights(q, &ends)).collect(),
    });
    for w in &p.skin.as_ref().unwrap().weights {
        let s: f32 = w.iter().map(|x| x.1).sum();
        assert!((s - 1.0).abs() < 1e-4);
    }
    doc.set_puppet(id, Some(p)).unwrap();
    assert!(doc.warp(id).unwrap().is_identity(), "at bind nothing moves");
    // Turn the lower bone down by 90 degrees about its joint (150, 100).
    let t = doc.layer(b).unwrap().transform;
    doc.layer_mut(b).unwrap().transform = t.then(Transform::rotate_about(90.0, (50.0, 0.0)));
    doc.resolve_rigs();
    let q = posed(&doc, id);
    let rest = doc.puppet(id).unwrap().rest.clone();
    let far = rest
        .iter()
        .position(|r| r[0] == 200.0 && r[1] == 100.0)
        .expect("a point at the end of the arm");
    assert!(
        (q[far][0] - 150.0).abs() < 3.0 && (q[far][1] - 150.0).abs() < 3.0,
        "{:?}",
        q[far]
    );
    let near = rest
        .iter()
        .position(|r| r[0] == 100.0 && r[1] == 100.0)
        .unwrap();
    assert!(
        (q[near][0] - 100.0).abs() < 1.0,
        "the upper part stays: {:?}",
        q[near]
    );

    // A pin bound to the lower bone, without a skin.
    let mut p = doc.puppet(id).unwrap().clone();
    p.skin = None;
    let mut pin = PuppetPin::new(3, [195.0, 100.0]);
    pin.bone = Some((b, t.then(doc.effective_transform(a))));
    p.pins = vec![pin];
    doc.set_puppet(id, Some(p)).unwrap();
    let got = doc.pin_targets(id)[0];
    assert!(
        (got[0] - 150.0).abs() < 0.5 && (got[1] - 145.0).abs() < 0.5,
        "{got:?}"
    );
    assert!(
        !anim::prop::applies(&doc, id, Prop::PinPos(3)),
        "a bound pin is not keyed"
    );
}

#[test]
fn an_animated_pin_bends_the_picture_over_time_and_undo_brings_the_puppet_back() {
    let mut doc = Document::new(200, 120, 72.0);
    let id = square_layer(&mut doc);
    let mut p = puppet_of(&doc, id, 10);
    p.pins.push(PuppetPin::new(0, [30.0, 30.0]));
    p.pins.push(PuppetPin::new(1, [110.0, 70.0]));
    let mut h = History::new();
    h.execute(
        Box::new(SetPuppet::new(id, Some(p), "Add puppet")),
        &mut doc,
    )
    .unwrap();
    assert!(doc.puppet(id).is_some());
    let mut tr = Track::new(id, Prop::PinPos(1));
    tr.put(Key::new(Time::ZERO, [110.0, 70.0, 0.0, 0.0]), false);
    tr.put(Key::new(Time(anim::FLICKS), [150.0, 20.0, 0.0, 0.0]), false);
    let data = AnimData::from_parts(Default::default(), vec![tr], vec![]);
    doc.load_anim(data);
    let a = anim::document_at(&doc, Time::ZERO);
    let b = anim::document_at(&doc, Time(anim::FLICKS));
    assert!(a.warp(id).unwrap().is_identity());
    let pb = posed(&b, id);
    let rest = b.puppet(id).unwrap().rest.clone();
    let corner = rest
        .iter()
        .position(|r| r[0] == 120.0 && r[1] == 80.0)
        .unwrap();
    assert!(
        pb[corner][0] > 140.0 && pb[corner][1] < 40.0,
        "{:?}",
        pb[corner]
    );
    h.undo(&mut doc).unwrap();
    assert!(doc.puppet(id).is_none() && doc.warp(id).is_none());
    h.redo(&mut doc).unwrap();
    assert!(doc.puppet(id).is_some() && doc.warp(id).is_some());
}

#[test]
fn hostile_puppets_and_bones_are_refused_or_made_safe() {
    let mut doc = Document::new(200, 120, 72.0);
    let id = square_layer(&mut doc);
    let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
    let p = puppet_of(&doc, id, 10);
    assert!(
        doc.set_puppet(g, Some(p.clone())).is_err(),
        "groups have no puppet"
    );
    assert!(
        doc.set_bone(id, Some(Bone::new(10.0))).is_err(),
        "only groups are bones"
    );
    let mut bad = p.clone();
    bad.tris = Arc::new(vec![[0, 1, 99_999]]);
    assert!(doc.set_puppet(id, Some(bad)).is_err());
    let mut bad = p.clone();
    bad.rest = Arc::new(vec![[f32::NAN, 0.0]; 3]);
    bad.tris = Arc::new(vec![[0, 1, 2]]);
    assert!(doc.set_puppet(id, Some(bad)).is_err());
    let mut wild = p.clone();
    for i in 0..1500u16 {
        let mut pin = PuppetPin::new(i % 900, [f32::NAN, f32::INFINITY]);
        pin.stiffness = f32::NAN;
        pin.radius = -5.0;
        pin.bone = Some((
            LayerId(77),
            Transform {
                a: 0.0,
                b: 0.0,
                c: 0.0,
                d: 0.0,
                tx: 0.0,
                ty: 0.0,
            },
        ));
        wild.pins.push(pin);
    }
    doc.set_puppet(id, Some(wild)).unwrap();
    let w = doc.puppet(id).unwrap();
    assert!(w.pins.len() <= 900 && w.pins.iter().all(|p| p.bone.is_none()));
    assert!(posed(&doc, id).iter().flatten().all(|v| v.is_finite()));
    // A puppet cannot go on a layer with another warp.
    let other = square_layer(&mut doc);
    doc.set_warp(other, Some(Warp::mesh([0, 0, 50, 50], 3, 3)))
        .unwrap();
    assert!(doc.set_puppet(other, Some(p)).is_err());
    let mut b = Bone::new(f32::NAN);
    b.ik = Some(Ik {
        target: [f32::INFINITY, 1.0],
        bend: false,
        enabled: true,
    });
    let b = b.cleaned();
    assert_eq!(b.length, 0.0);
    assert!(b.ik.unwrap().target[0].is_finite());
}

#[test]
fn rig_property_ids_read_back() {
    for p in [
        Prop::PinPos(0),
        Prop::PinPos(999),
        Prop::IkTarget,
        Prop::BoneLength,
    ] {
        assert_eq!(Prop::parse(&p.id()), Some(p), "{}", p.id());
    }
    assert!(Prop::PinPos(3).spatial() && Prop::PinPos(3).dims() == 2);
}

/// Pose cost of a rig: 200 bones (20 chains of 10 with turning keys, IK on the last bone of
/// each chain with a moving target) and 500 animated pins on 5 puppets, one of them skinned to
/// a chain. Run with `cargo test --release -p nvp-core rig_pose_cost -- --ignored --nocapture`.
#[test]
#[ignore]
fn rig_pose_cost() {
    use crate::transform::Transform;
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut tracks = Vec::new();
    let sec = Time::from_seconds;
    let mut chains = Vec::new();
    for c in 0..20 {
        let mut parent = None;
        let mut chain = Vec::new();
        for b in 0..10 {
            let id = doc
                .add_layer(parent, format!("bone {c} {b}"), LayerKind::Group)
                .unwrap();
            let start = if b == 0 {
                Transform::translate(40.0 + c as f32 * 90.0, 100.0)
            } else {
                Transform::translate(40.0, 0.0)
            };
            doc.layer_mut(id).unwrap().transform = start;
            let mut bone = Bone::new(40.0);
            if b == 9 {
                bone.ik = Some(Ik {
                    target: [60.0 + c as f32 * 90.0, 300.0],
                    bend: c % 2 == 0,
                    enabled: true,
                });
                let mut tr = Track::new(id, Prop::IkTarget);
                tr.put(
                    Key::new(sec(0.0), [60.0 + c as f64 * 90.0, 300.0, 0.0, 0.0]),
                    false,
                );
                tr.put(
                    Key::new(sec(2.0), [90.0 + c as f64 * 90.0, 340.0, 0.0, 0.0]),
                    false,
                );
                tracks.push(tr);
            } else if b < 8 {
                let mut tr = Track::new(id, Prop::Rotation);
                tr.put(Key::new(sec(0.0), [0.0; 4]), false);
                tr.put(Key::new(sec(2.0), [10.0 + b as f64, 0.0, 0.0, 0.0]), false);
                tracks.push(tr);
            }
            doc.set_bone(id, Some(bone)).unwrap();
            chain.push(id);
            parent = Some(id);
        }
        chains.push(chain);
    }
    for k in 0..5u16 {
        let id = doc.add_layer(None, "art", LayerKind::Pixel).unwrap();
        let x0 = 20 + u32::from(k) * 380;
        doc.pixels_mut(id)
            .unwrap()
            .fill_rect(x0, 500, 360, 360, [200, 50, 50, 255]);
        let mut p = puppet_of(&doc, id, 16);
        for i in 0..100u16 {
            let at = [
                x0 as f32 + 10.0 + f32::from(i % 10) * 34.0,
                510.0 + f32::from(i / 10) * 34.0,
            ];
            p.pins.push(PuppetPin::new(i, at));
            let mut tr = Track::new(id, Prop::PinPos(i));
            tr.put(
                Key::new(sec(0.0), [at[0] as f64, at[1] as f64, 0.0, 0.0]),
                false,
            );
            tr.put(
                Key::new(sec(2.0), [at[0] as f64 + 7.0, at[1] as f64 - 5.0, 0.0, 0.0]),
                false,
            );
            tracks.push(tr);
        }
        if k == 0 {
            let bones = &chains[0];
            let ends: Vec<_> = bones
                .iter()
                .map(|&b| {
                    let e = doc.effective_transform(b);
                    let (h, t) = (e.apply((0.0, 0.0)), e.apply((40.0, 0.0)));
                    ([h.0, h.1], [t.0, t.1])
                })
                .collect();
            p.skin = Some(Skin {
                bones: bones.clone(),
                bind: bones.iter().map(|&b| doc.effective_transform(b)).collect(),
                weights: p.rest.iter().map(|&r| auto_weights(r, &ends)).collect(),
            });
        }
        eprintln!(
            "puppet {k}: {} points, {} triangles",
            p.rest.len(),
            p.tris.len()
        );
        doc.set_puppet(id, Some(p)).unwrap();
    }
    doc.load_anim(AnimData::from_parts(Default::default(), tracks, vec![]));
    let mut report = anim::PoseReport::default();
    anim::pose_into(&mut doc, sec(0.05), &mut report);
    let frames = 120;
    let mut worst = 0.0f64;
    let t0 = std::time::Instant::now();
    for f in 0..frames {
        let t1 = std::time::Instant::now();
        anim::pose_into(&mut doc, sec(f as f64 / 60.0), &mut report);
        worst = worst.max(t1.elapsed().as_secs_f64());
    }
    let mean = t0.elapsed().as_secs_f64() / frames as f64;
    eprintln!(
        "rig pose (200 bones, 20 IK, 500 pins on 5 puppets): mean {:.3} ms, worst {:.3} ms",
        mean * 1e3,
        worst * 1e3
    );
    // A still frame (nothing changed) costs next to nothing.
    let t0 = std::time::Instant::now();
    for _ in 0..frames {
        anim::pose_into(&mut doc, sec(1.0), &mut report);
    }
    eprintln!(
        "same frame again: {:.4} ms",
        t0.elapsed().as_secs_f64() / frames as f64 * 1e3
    );
}
