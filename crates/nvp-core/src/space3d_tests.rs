use super::*;
use crate::anim::{AnimData, Key, Prop, Time, XfParts, pose};
use crate::history::Command;

fn block(doc: &mut Document, name: &str, x: u32, y: u32) -> LayerId {
    let id = doc.add_layer(None, name, LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(x, y, 40, 20, [255, 0, 0, 255]);
    id
}

fn three_d(doc: &mut Document, id: LayerId, f: impl FnOnce(&mut LayerSpace)) {
    let mut s = LayerSpace {
        three_d: true,
        ..Default::default()
    };
    f(&mut s);
    assert!(doc.set_space(id, Some(s)));
}

fn near(a: (f64, f64), b: (f64, f64), tol: f64) -> bool {
    (a.0 - b.0).abs() <= tol && (a.1 - b.1).abs() <= tol
}

#[test]
fn homographies_compose_and_invert() {
    let h = Homography {
        m: [1.2, 0.1, 5.0, -0.2, 0.9, -3.0, 0.001, -0.0005, 1.0],
    };
    let inv = h.inverse().unwrap();
    for p in [(0.0, 0.0), (10.0, 20.0), (-30.0, 7.5)] {
        let q = h.apply(p).unwrap();
        let back = inv.apply(q).unwrap();
        assert!(near(back, p, 1e-9), "{back:?} {p:?}");
    }
    let t = Transform::rotate_about(30.0, (4.0, 5.0));
    let a = Homography::from_affine(t);
    let both = a.then(h);
    let p = (3.0, -2.0);
    let (x, y) = t.apply((3.0, -2.0));
    assert!(near(
        both.apply(p).unwrap(),
        h.apply((x as f64, y as f64)).unwrap(),
        1e-4
    ));
    // Behind the horizon: no point.
    let behind = Homography {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0],
    };
    assert!(behind.apply((1.0, 1.0)).is_none());
    assert!(Homography { m: [0.0; 9] }.inverse().is_none());
}

#[test]
fn a_flat_3d_layer_with_the_default_camera_looks_as_in_2d() {
    let mut doc = Document::new(300, 200, 72.0);
    let id = block(&mut doc, "a", 0, 0);
    doc.layer_mut(id).unwrap().transform =
        Transform::rotate_about(20.0, (10.0, 10.0)).then(Transform::translate(60.0, 40.0));
    three_d(&mut doc, id, |_| {});
    let r = doc.for_render();
    let shown = r.shown_space(id).expect("3D layer is shown through a map");
    assert_eq!(shown.maps.len(), 1);
    assert_eq!(shown.shade, [1.0; 3]);
    let t = doc.display_transform(id);
    for p in [(0.0, 0.0), (40.0, 0.0), (17.0, 13.0)] {
        let (x, y) = t.apply((p.0 as f32, p.1 as f32));
        let q = shown.maps[0].apply(p).unwrap();
        assert!(near(q, (x as f64, y as f64), 1e-3), "{q:?} vs {x} {y}");
    }
}

#[test]
fn depth_rotation_and_a_camera_change_the_picture_as_a_lens_would() {
    let mut doc = Document::new(400, 300, 72.0);
    let id = block(&mut doc, "a", 180, 140);
    let f = f64::from(default_zoom(400));
    // Twice as far from the default camera: half the size about the canvas centre.
    three_d(&mut doc, id, |s| s.z = f as f32);
    let m = doc.for_render().shown_space(id).unwrap().maps[0];
    let (a, b) = (
        m.apply((180.0, 140.0)).unwrap(),
        m.apply((220.0, 160.0)).unwrap(),
    );
    assert!(((b.0 - a.0) - 20.0).abs() < 1e-3, "{a:?} {b:?}");
    assert!(near(a, (200.0 - 10.0, 150.0 - 5.0), 1e-3), "{a:?}");
    // Turned 60 degrees about Y: half as wide, and the far edge shorter than the near one.
    three_d(&mut doc, id, |s| s.y_rotation = 60.0);
    let m = doc.for_render().shown_space(id).unwrap().maps[0];
    let (l0, l1) = (
        m.apply((180.0, 140.0)).unwrap(),
        m.apply((180.0, 160.0)).unwrap(),
    );
    let (r0, r1) = (
        m.apply((220.0, 140.0)).unwrap(),
        m.apply((220.0, 160.0)).unwrap(),
    );
    let width = (r0.0 - l0.0).abs();
    assert!(width > 15.0 && width < 25.0, "{width}");
    assert!(
        ((l1.1 - l0.1) - (r1.1 - r0.1)).abs() > 0.5,
        "perspective: edges differ"
    );
    // A camera looking at the layer from the side sees it at the canvas centre.
    let cam = doc.add_layer(None, "Camera", LayerKind::Group).unwrap();
    doc.layer_mut(cam).unwrap().transform = Transform::translate(500.0, 150.0);
    let mut c = Camera::for_canvas(400, 300);
    c.target = Some([200.0, 150.0, 0.0]);
    doc.set_space(
        cam,
        Some(LayerSpace {
            z: -400.0,
            camera: Some(c),
            ..Default::default()
        }),
    );
    let r = doc.for_render();
    assert!(!r.layer(cam).unwrap().visible, "the camera draws nothing");
    let m = r.shown_space(id).unwrap().maps[0];
    let centre = m.apply((200.0, 150.0)).unwrap();
    assert!(near(centre, (200.0, 150.0), 1e-3), "{centre:?}");
    // Moving the camera behind the plane's back hides nothing that would be in front.
    doc.layer_mut(cam).unwrap().transform = Transform::translate(200.0, 150.0);
    doc.set_space(
        cam,
        Some(LayerSpace {
            z: 2000.0,
            camera: Some(Camera {
                target: Some([200.0, 150.0, 5000.0]),
                ..c
            }),
            ..Default::default()
        }),
    );
    assert!(
        !doc.for_render().layer(id).unwrap().visible,
        "behind the camera"
    );
}

#[test]
fn nearer_3d_layers_are_drawn_over_farther_ones_whatever_the_layer_order() {
    let mut doc = Document::new(200, 200, 72.0);
    let near_one = block(&mut doc, "near", 0, 0);
    let far_one = block(&mut doc, "far", 0, 0);
    let flat = block(&mut doc, "flat", 0, 0);
    three_d(&mut doc, near_one, |s| s.z = -100.0);
    three_d(&mut doc, far_one, |s| s.z = 300.0);
    let r = doc.for_render();
    // The far one is first (drawn first), the near one after it; the 2D layer stays on top.
    assert_eq!(r.roots(), &[far_one, near_one, flat]);
    assert!(r.shown_space(far_one).unwrap().depth > r.shown_space(near_one).unwrap().depth);
    // The document itself is not reordered.
    assert_eq!(doc.roots(), &[near_one, far_one, flat]);
}

#[test]
fn lights_shade_lit_3d_layers() {
    let mut doc = Document::new(200, 200, 72.0);
    let id = block(&mut doc, "a", 80, 90);
    three_d(&mut doc, id, |_| {});
    let light = |doc: &mut Document, kind: LightKind, at: (f32, f32, f32), t: [f32; 3]| {
        let l = doc.add_layer(None, "Light", LayerKind::Group).unwrap();
        doc.layer_mut(l).unwrap().transform = Transform::translate(at.0, at.1);
        doc.set_space(
            l,
            Some(LayerSpace {
                z: at.2,
                light: Some(Light::new(kind, t)),
                ..Default::default()
            }),
        );
        l
    };
    // A point light straight in front: full light.
    let p = light(&mut doc, LightKind::Point, (100.0, 100.0, -300.0), [0.0; 3]);
    let s = doc.for_render().shown_space(id).unwrap().shade;
    assert!((s[0] - 1.0).abs() < 0.01, "{s:?}");
    // Ambient adds; colour multiplies.
    let a = light(&mut doc, LightKind::Ambient, (0.0, 0.0, 0.0), [0.0; 3]);
    let s2 = doc.for_render().shown_space(id).unwrap().shade;
    assert!((s2[0] - 1.2).abs() < 0.01, "{s2:?}");
    doc.remove_layer(a).unwrap();
    // A spot pointing away: no light from it.
    doc.remove_layer(p).unwrap();
    let _spot = light(
        &mut doc,
        LightKind::Spot,
        (100.0, 100.0, -300.0),
        [100.0, 100.0, -900.0],
    );
    assert_eq!(doc.for_render().shown_space(id).unwrap().shade, [0.0; 3]);
    // A layer that does not take light keeps its colours.
    three_d(&mut doc, id, |s| s.lit = false);
    assert_eq!(doc.for_render().shown_space(id).unwrap().shade, [1.0; 3]);
}

#[test]
fn depth_of_field_blurs_layers_away_from_the_focus_distance() {
    let mut doc = Document::new(200, 200, 72.0);
    let sharp = block(&mut doc, "sharp", 0, 0);
    let soft = block(&mut doc, "soft", 0, 0);
    let f = default_zoom(200);
    three_d(&mut doc, sharp, |_| {});
    three_d(&mut doc, soft, |s| s.z = 2.0 * f);
    let cam = doc.add_layer(None, "Camera", LayerKind::Group).unwrap();
    doc.layer_mut(cam).unwrap().transform = Transform::translate(100.0, 100.0);
    let mut c = Camera::for_canvas(200, 200);
    c.dof = true;
    c.focus = f;
    c.aperture = 9.0;
    doc.set_space(
        cam,
        Some(LayerSpace {
            z: -f,
            camera: Some(c),
            ..Default::default()
        }),
    );
    let r = doc.for_render();
    let wrap = r.layer(soft).unwrap().parent.expect("soft layer wrapped");
    let blur = r.layer(wrap).unwrap().children[1];
    match r.filter(blur) {
        Some(Filter::GaussianBlur { radius }) => assert!((radius - 6.0).abs() < 0.01, "{radius}"),
        other => panic!("{other:?}"),
    }
    assert!(
        r.layer(sharp).unwrap().parent.is_none(),
        "in focus: not wrapped"
    );
    assert!((dof_radius(&c, f64::from(f)) - 0.0).abs() < 1e-6);
}

/// A 3D layer gliding right by 100 pixels a second at 10 frames a second, with motion blur.
fn gliding(samples: u32) -> (Document, LayerId) {
    let mut doc = Document::new(400, 100, 72.0);
    let id = block(&mut doc, "a", 0, 0);
    let mut a = AnimData::default();
    a.setup.fps = crate::anim::Fps { num: 10, den: 1 };
    a.setup.motion_blur = MotionBlur {
        on: true,
        angle: 180.0,
        phase: -90.0,
        samples,
    };
    a.set_xf_base(
        id,
        XfParts {
            anchor: [20.0, 10.0],
            position: [20.0, 10.0],
            ..Default::default()
        },
    );
    let t = a.track_mut(id, Prop::Position).unwrap();
    t.put(
        Key::new(Time::from_seconds(0.0), [20.0, 10.0, 0.0, 0.0]),
        false,
    );
    t.put(
        Key::new(Time::from_seconds(2.0), [220.0, 10.0, 0.0, 0.0]),
        false,
    );
    doc.set_anim(std::sync::Arc::new(a));
    doc.set_space(
        id,
        Some(LayerSpace {
            motion_blur: true,
            ..Default::default()
        }),
    );
    (doc, id)
}

#[test]
fn motion_blur_samples_the_shutter_and_adapts_to_how_far_things_move() {
    let (mut doc, id) = gliding(16);
    pose(&mut doc, Time::from_seconds(1.0));
    let subs = &doc.space(id).unwrap().subs;
    assert_eq!(subs.len(), 16);
    // 180 degree shutter centred on the frame: 5 pixels of travel (half a 10 px frame).
    let x = |p: &Pose3| f64::from(p.transform.apply((20.0, 10.0)).0);
    assert!(
        (x(&subs[0]) - (120.0 - 2.5 + 5.0 / 32.0)).abs() < 1e-3,
        "{}",
        x(&subs[0])
    );
    assert!((x(&subs[15]) - (120.0 + 2.5 - 5.0 / 32.0)).abs() < 1e-3);
    // About one sample per two pixels of travel: 4.7 pixels -> 4 samples.
    let r = doc.for_render();
    assert_eq!(r.shown_space(id).unwrap().maps.len(), 4);
    // A layer that does not move gets no samples at all (plain 2D drawing).
    let mut still = doc.clone();
    let mut a = (*still.anim_arc()).clone();
    a.track_mut(id, Prop::Position).unwrap().keys[1].v = [20.0, 10.0, 0.0, 0.0];
    still.set_anim(std::sync::Arc::new(a));
    pose(&mut still, Time::from_seconds(1.0));
    assert!(still.for_render().shown_space(id).is_none());
    // The comp switch off: no sub-frames, no blur.
    let mut off = doc.clone();
    let mut a = (*off.anim_arc()).clone();
    a.setup.motion_blur.on = false;
    off.set_anim(std::sync::Arc::new(a));
    pose(&mut off, Time::from_seconds(1.0));
    assert!(off.space(id).unwrap().subs.is_empty());
    assert!(off.for_render().shown_space(id).is_none());
    // Posing again at the same time writes nothing.
    let rev = doc.revision();
    assert_eq!(pose(&mut doc, Time::from_seconds(1.0)).writes, 0);
    assert_eq!(doc.revision(), rev);
}

#[test]
fn space_fields_are_animatable_properties() {
    let mut doc = Document::new(100, 100, 72.0);
    let id = block(&mut doc, "a", 0, 0);
    assert!(!crate::anim::prop::applies(&doc, id, Prop::Space(field::Z)));
    three_d(&mut doc, id, |_| {});
    for f in 0..field::COUNT {
        let p = Prop::Space(f);
        assert_eq!(Prop::parse(&p.id()), Some(p), "{}", p.id());
    }
    let z = Prop::Space(field::Z);
    assert!(crate::anim::prop::applies(&doc, id, z));
    assert!(!crate::anim::prop::applies(
        &doc,
        id,
        Prop::Space(field::ZOOM)
    ));
    assert!(crate::anim::prop::write(
        &mut doc,
        id,
        z,
        [55.0, 0.0, 0.0, 0.0]
    ));
    assert_eq!(crate::anim::prop::read(&doc, id, z).unwrap()[0], 55.0);
    let o = Prop::Space(field::ORIENTATION);
    assert_eq!(o.dims(), 3);
    assert!(crate::anim::prop::write(
        &mut doc,
        id,
        o,
        [1.0, 2.0, 3.0, 0.0]
    ));
    assert_eq!(doc.space(id).unwrap().orientation, [1.0, 2.0, 3.0]);
    // Hostile values are made safe.
    crate::anim::prop::write(&mut doc, id, z, [f64::NAN, 0.0, 0.0, 0.0]);
    assert!(doc.space(id).unwrap().z.is_finite());
}

#[test]
fn space_settings_undo_and_hostile_ones_are_cleaned() {
    let mut doc = Document::new(100, 100, 72.0);
    let id = block(&mut doc, "a", 0, 0);
    let mut cmd = SetSpace::new(
        id,
        Some(LayerSpace {
            three_d: true,
            z: f32::INFINITY,
            x_rotation: f32::NAN,
            camera: None,
            ..Default::default()
        }),
    );
    cmd.apply(&mut doc).unwrap();
    let s = doc.space(id).unwrap();
    assert!(s.three_d && s.z.is_finite() && s.x_rotation == 0.0);
    cmd.revert(&mut doc).unwrap();
    assert!(doc.space(id).is_none());
    // A plain setting is no setting at all.
    assert!(!doc.set_space(id, Some(LayerSpace::default())));
    let m = MotionBlur {
        on: true,
        angle: f32::NAN,
        phase: 9999.0,
        samples: 0,
    }
    .cleaned();
    assert_eq!((m.angle, m.phase, m.samples), (180.0, 360.0, 2));
    assert_eq!(samples_for(0.2, 16), 1);
    assert_eq!(samples_for(3.0, 16), 3);
    assert_eq!(samples_for(1.0e9, 16), 16);
    assert_eq!(samples_for(f64::NAN, 16), 1);
    let picked: Vec<usize> = pick_samples(16, 4).collect();
    assert_eq!(picked, vec![2, 6, 10, 14]);
}
