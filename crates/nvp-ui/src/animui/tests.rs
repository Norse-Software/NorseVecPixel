//! The editing model of the Effects persona: posing never dirties, edits at the playhead
//! become keys in their own undo step, keys and playback, the keyboard, the layout.

use nvp_core::anim::{Fps, Prop, Time};
use nvp_core::{LayerId, LayerKind, SetOpacity, SetTransform, Transform};

use crate::app::Ui;
use crate::keymap::{Action, AnimKey, AnimProp};
use crate::persona::Persona;

/// A 64 x 32 document with one 8 x 8 red square "Logo" at 4,4, at 10 fps for 2 s, in the
/// Effects persona; the document counts as saved.
fn square() -> (Ui, LayerId) {
    let mut doc = nvp_core::Document::new(64, 32, 72.0);
    let id = doc.add_layer(None, "Logo", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id)
        .unwrap()
        .fill_rect(4, 4, 8, 8, [255, 0, 0, 255]);
    let mut ui = Ui::new();
    ui.create_document(doc);
    ui.persona = Persona::Effects;
    ui.selected = Some(id);
    let mut s = ui.doc.anim().setup;
    s.fps = Fps { num: 10, den: 1 };
    s.duration = Time::from_seconds(2.0);
    s.work_end = s.duration;
    ui.anim_set_setup(s);
    ui.history = nvp_core::History::new();
    ui.mark_clean();
    (ui, id)
}

fn x_of(ui: &Ui, id: LayerId) -> f32 {
    ui.doc.layer(id).unwrap().transform.apply((0.0, 0.0)).0
}

/// What the service tick does after an edit (the router).
fn settle(ui: &mut Ui) {
    ui.anim_settle_edits();
}

#[test]
fn moving_the_playhead_never_makes_the_document_changed_or_an_undo_step() {
    let (mut ui, id) = square();
    ui.anim_toggle_stopwatch(id, Prop::Position);
    ui.anim_go_to_frame(10);
    ui.exec(SetTransform::new(id, Transform::translate(30.0, 0.0)));
    settle(&mut ui);
    ui.mark_clean();
    let steps = ui.history.len();
    for f in [0, 5, 10, 19, 3] {
        ui.anim_go_to_frame(f);
        settle(&mut ui);
        assert!(!ui.is_dirty(), "frame {f}: posing is no change");
    }
    assert_eq!(ui.history.len(), steps);
    ui.anim_go_to_frame(5);
    assert!((x_of(&ui, id) - 15.0).abs() < 0.01, "{}", x_of(&ui, id));
}

#[test]
fn a_move_at_the_playhead_is_a_key_in_the_same_undo_step() {
    let (mut ui, id) = square();
    ui.anim_toggle_stopwatch(id, Prop::Position);
    assert_eq!(
        ui.doc.anim().track(id, Prop::Position).unwrap().keys.len(),
        1
    );
    ui.anim_go_to_frame(10);
    let steps = ui.history.len();
    ui.exec(SetTransform::new(id, Transform::translate(40.0, 0.0)));
    settle(&mut ui);
    assert_eq!(
        ui.history.len(),
        steps + 1,
        "the move and its key are one step"
    );
    let tr = ui.doc.anim().track(id, Prop::Position).unwrap().clone();
    assert_eq!(tr.keys.len(), 2);
    // Halfway the layer is halfway.
    ui.anim_go_to_frame(5);
    assert!((x_of(&ui, id) - 20.0).abs() < 0.01);
    // One undo takes the key and the move away together.
    ui.anim_go_to_frame(10);
    ui.undo();
    settle(&mut ui);
    assert_eq!(
        ui.doc.anim().track(id, Prop::Position).unwrap().keys.len(),
        1
    );
    assert!(x_of(&ui, id).abs() < 0.01, "back where it was");
    ui.redo();
    settle(&mut ui);
    assert_eq!(
        ui.doc.anim().track(id, Prop::Position).unwrap().keys.len(),
        2
    );
    assert!((x_of(&ui, id) - 40.0).abs() < 0.01);
}

#[test]
fn without_auto_key_a_still_property_changes_for_all_frames_and_with_it_gets_keys() {
    let (mut ui, id) = square();
    ui.anim_go_to_frame(5);
    ui.exec(SetOpacity::new(id, 0.5));
    settle(&mut ui);
    assert!(ui.doc.anim().track(id, Prop::Opacity).is_none());
    ui.anim_go_to_frame(15);
    assert!((ui.doc.layer(id).unwrap().opacity - 0.5).abs() < 1e-6);
    ui.anim.autokey = true;
    ui.anim_force_pose();
    ui.exec(SetOpacity::new(id, 0.2));
    settle(&mut ui);
    let tr = ui
        .doc
        .anim()
        .track(id, Prop::Opacity)
        .expect("auto-key made a track");
    assert_eq!(tr.keys.len(), 1);
    assert_eq!(tr.keys[0].t, ui.doc.anim().setup.fps.frame_time(15));
}

#[test]
fn keys_move_delete_and_ease_in_one_step_each() {
    let (mut ui, id) = square();
    ui.anim_toggle_stopwatch(id, Prop::Rotation);
    ui.anim_go_to_frame(10);
    ui.anim_add_key(id, Prop::Rotation);
    let fps = ui.doc.anim().setup.fps;
    let k10 = (id, Prop::Rotation, fps.frame_time(10));
    assert!(ui.anim_move_keys(&[k10], 4));
    let tr = ui.doc.anim().track(id, Prop::Rotation).unwrap().clone();
    assert_eq!(tr.keys[1].t, fps.frame_time(14));
    // Onto another key: refused, nothing changes.
    let k14 = (id, Prop::Rotation, fps.frame_time(14));
    assert!(!ui.anim_move_keys(&[k14], -14));
    ui.anim.keys_sel = vec![k14];
    ui.anim_ease_keys(nvp_core::anim::NamedEase::EasyEase);
    let tr = ui.doc.anim().track(id, Prop::Rotation).unwrap().clone();
    assert_eq!(tr.keys[1].inn, nvp_core::anim::Interp::Bezier);
    ui.anim_delete_keys(&[k14]);
    assert_eq!(
        ui.doc.anim().track(id, Prop::Rotation).unwrap().keys.len(),
        1
    );
    ui.anim_toggle_stopwatch(id, Prop::Rotation);
    assert!(ui.doc.anim().track(id, Prop::Rotation).is_none());
}

#[test]
fn timeline_keys_work_only_in_the_effects_persona() {
    let (mut ui, id) = square();
    ui.anim_go_to_frame(3);
    ui.run_action(Action::Anim(AnimKey::NextFrame));
    assert_eq!(ui.anim_frame(), 4);
    ui.run_action(Action::Anim(AnimKey::Show(AnimProp::Position)));
    assert!(ui.anim.open.contains(&id));
    assert_eq!(ui.anim.solo, Some(vec![Prop::Position]));
    ui.run_action(Action::Anim(AnimKey::AddShow(AnimProp::Opacity)));
    assert_eq!(ui.anim.solo, Some(vec![Prop::Position, Prop::Opacity]));
    ui.run_action(Action::Anim(AnimKey::KeyAt(AnimProp::Scale)));
    assert!(ui.doc.anim().track(id, Prop::Scale).is_some());
    ui.run_action(Action::Anim(AnimKey::PlayPause));
    assert!(ui.anim.playing);
    ui.run_action(Action::Anim(AnimKey::PlayPause));
    assert!(!ui.anim.playing);
    // Through the real keyboard path: P in Effects shows Position, in Vector picks the Pen.
    let ctx = egui::Context::default();
    let press = |key: egui::Key| egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let run = |ctx: &egui::Context, raw: egui::RawInput, f: &mut dyn FnMut(&mut egui::Ui)| {
        ctx.run_ui(raw, f).textures_delta.clear();
    };
    ui.anim.solo = None;
    run(&ctx, press(egui::Key::P), &mut |c: &mut egui::Ui| {
        crate::app::shortcuts(c.ctx(), &mut ui)
    });
    assert_eq!(ui.anim.solo, Some(vec![Prop::Position]));
    assert_ne!(ui.tool, crate::persona::Tool::Pen);
    ui.persona = Persona::Vector;
    run(&ctx, press(egui::Key::P), &mut |c: &mut egui::Ui| {
        crate::app::shortcuts(c.ctx(), &mut ui)
    });
    assert_eq!(ui.tool, crate::persona::Tool::Pen);
    let f = ui.anim_frame();
    run(&ctx, press(egui::Key::Period), &mut |c: &mut egui::Ui| {
        crate::app::shortcuts(c.ctx(), &mut ui)
    });
    assert_eq!(ui.anim_frame(), f, "no frame step outside Effects");
}

#[test]
fn a_template_animates_the_selected_layer_in_one_step() {
    let (mut ui, id) = square();
    let steps = ui.history.len();
    ui.anim_apply_template(super::Template::GlideIn);
    assert_eq!(ui.history.len(), steps + 1);
    assert!(ui.doc.anim().track(id, Prop::Position).is_some());
    assert!(ui.doc.anim().track(id, Prop::Opacity).is_some());
    ui.anim_go_to_frame(0);
    assert!(ui.doc.layer(id).unwrap().opacity < 0.01);
}

#[test]
fn playback_keeps_time_by_skipping_frames_and_loops() {
    let (mut ui, id) = square();
    ui.anim_toggle_stopwatch(id, Prop::Position);
    let ctx = egui::Context::default();
    ui.anim_toggle_play();
    // Pretend 1.25 s went by: the playhead is at frame 12 (10 fps), not one frame on.
    ui.anim.play_from = Some((
        std::time::Instant::now() - std::time::Duration::from_millis(1250),
        Time(0),
    ));
    ui.anim_tick(&ctx);
    assert_eq!(ui.anim_frame(), 12);
    assert!(ui.anim.dropped >= 11);
    // Past the end of the 2 s work area it starts over.
    ui.anim.play_from = Some((
        std::time::Instant::now() - std::time::Duration::from_millis(2350),
        Time(0),
    ));
    ui.anim_tick(&ctx);
    assert_eq!(ui.anim_frame(), 3);
    assert!(ui.anim.playing);
    assert_eq!(ui.anim_playing_layers(), Some(vec![id]));
    ui.anim_toggle_play();
    assert!(ui.anim_playing_layers().is_none());
}

#[test]
fn the_move_tool_never_bakes_an_animated_shape() {
    let mut ui = Ui::new();
    ui.create_document(nvp_core::Document::new(64, 64, 72.0));
    let data = nvp_core::VectorData {
        paths: vec![nvp_vector::rectangle(10.0, 10.0, 30.0, 30.0)],
        fill: Some(nvp_core::Paint::Solid([0, 0, 255, 255])),
        ..Default::default()
    };
    ui.add_shape_data("Box", data);
    let id = *ui.doc.roots().last().unwrap();
    ui.persona = Persona::Effects;
    let before = ui.doc.vector(id).unwrap().paths.clone();
    ui.anim_toggle_stopwatch(id, Prop::Position);
    ui.exec_transform(id, Transform::translate(5.0, 0.0));
    settle(&mut ui);
    assert_eq!(ui.doc.vector(id).unwrap().paths, before, "the paths stay");
    assert_eq!(
        ui.doc.anim().track(id, Prop::Position).unwrap().keys.len(),
        1
    );
}

/// The Effects layout docked and floating at two window sizes: the timeline, the Inspector
/// and the Library are on screen and apart, and every button has a name.
#[test]
fn the_effects_layout_fits_docked_and_floating_and_names_its_controls() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let (mut ui, id) = square();
            ui.anim.open.insert(id);
            ui.anim_toggle_stopwatch(id, Prop::Position);
            ui.settings.layout = layout;
            ui.settings.theme = crate::theme::ThemeChoice::Dark;
            let mut dock = crate::layout::default_dock();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
            let mut update = None;
            for i in 0..4 {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(f64::from(i) * 0.05),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |c| {
                    crate::theme::apply_look(c.ctx(), ui.settings.look, crate::theme::Mode::Dark);
                    crate::app::chrome_regions(c, &mut ui, &mut dock);
                    egui::CentralPanel::default().show(c, |c| crate::tabs::bar(c, &mut ui));
                });
                out.textures_delta.clear();
                update = out.platform_output.accesskit_update;
            }
            let update = update.expect("accesskit");
            let find = |name: &str| {
                update
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(name))
                    .and_then(|(_, n)| n.bounds())
                    .map(|b| {
                        egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        )
                    })
            };
            let ctxt = format!("{layout:?} {size:?}");
            let ruler = find("Time ruler").unwrap_or_else(|| panic!("{ctxt}: no ruler"));
            let play = find("Play").unwrap_or_else(|| panic!("{ctxt}: no Play"));
            let stopwatch = find("Animate Position of Logo")
                .unwrap_or_else(|| panic!("{ctxt}: no Position row"));
            // The Library opens on the template gallery.
            let glide = find("Search templates").unwrap_or_else(|| panic!("{ctxt}: no Library"));
            for (what, r) in [
                ("ruler", ruler),
                ("play", play),
                ("stopwatch", stopwatch),
                ("library", glide),
            ] {
                assert!(screen.contains_rect(r), "{ctxt}: {what} {r:?} outside");
            }
            assert!(
                !ruler.intersects(glide),
                "{ctxt}: timeline over the Library"
            );
            assert!(
                ruler.top() > size.1 * 0.4,
                "{ctxt}: the timeline is at the bottom"
            );
            if let Some(free) = ui.canvas_free {
                assert!(
                    !free.intersects(ruler),
                    "{ctxt}: the timeline covers the view"
                );
            }
            let unnamed: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, n)| {
                    n.role() == egui::accesskit::Role::Button
                        && n.label().is_none_or(|l| l.trim().is_empty())
                        && n.value().is_none()
                })
                .map(|(id, n)| format!("{id:?} {:?}", n.bounds()))
                .collect();
            assert!(
                unnamed.is_empty(),
                "{ctxt}: buttons without a name: {unnamed:?}"
            );
        }
    }
}

/// The demo of the persona: a logo glides in and fades in. The frames written in the window
/// and by an agent through the commands are the same files, byte for byte.
#[test]
fn a_glide_made_by_hand_and_by_an_agent_gives_the_same_frames() {
    let (mut ui, id) = square();
    ui.anim_go_to_frame(0);
    ui.anim_apply_template(super::Template::GlideIn);
    let by_hand = (0..10)
        .map(|f| super::frame_rgba(&ui.doc, f).data)
        .collect::<Vec<_>>();
    // The same through the agent API on a fresh copy of the still document.
    let (mut agent, aid) = square();
    crate::api::test_link(&mut agent);
    let data = ui.doc.anim_arc();
    let tr = |p| data.track(id, p).unwrap().clone();
    for p in [Prop::Position, Prop::Opacity] {
        let t = tr(p);
        let mut keys = Vec::new();
        for k in &t.keys {
            keys.push(serde_json::json!(data.setup.fps.frame_at(k.t)));
            for v in &k.v[..p.dims()] {
                keys.push(serde_json::json!(v));
            }
        }
        agent
            .api_dispatch_wait(
                "anim_set",
                serde_json::json!({"layer": aid.0, "prop": p.id(), "keys": keys, "ease": "easy_ease"}),
            )
            .unwrap();
    }
    for (f, want) in by_hand.iter().enumerate() {
        let got = super::frame_rgba(&agent.doc, f as i64).data;
        assert!(got == *want, "frame {f} differs");
    }
    // The glide really moves and fades.
    assert_ne!(by_hand[0], by_hand[9]);
}

/// Typing a number into an Inspector field is ONE undo step, taken when Enter is pressed, and
/// the canvas does not show the half-typed values on the way.
#[test]
fn a_number_typed_into_an_inspector_field_is_one_undo_step() {
    let (mut ui, id) = square();
    ui.anim.open.insert(id);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 700.0));
    let mut t = 0.0;
    let mut frame = |ui: &mut Ui, events: Vec<egui::Event>| {
        t += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(t),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |c| {
            egui::CentralPanel::default().show(c, |c| super::inspector::inspector(c, ui));
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update
    };
    let mut update = None;
    for _ in 0..3 {
        update = frame(&mut ui, vec![]);
    }
    let update = update.expect("accesskit");
    let b = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Position x"))
        .and_then(|(_, n)| n.bounds())
        .expect("the Position x field");
    let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
    let click = |down: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut ui, vec![egui::Event::PointerMoved(at)]);
    frame(&mut ui, vec![click(true)]);
    frame(&mut ui, vec![click(false)]);
    frame(&mut ui, vec![]);
    let steps = ui.history.len();
    for d in ["2", "5"] {
        frame(&mut ui, vec![egui::Event::Text(d.into())]);
        frame(&mut ui, vec![]);
    }
    assert_eq!(
        ui.history.len(),
        steps,
        "half-typed numbers make no undo steps"
    );
    for pressed in [true, false] {
        frame(
            &mut ui,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    frame(&mut ui, vec![]);
    settle(&mut ui);
    assert_eq!(ui.history.len(), steps + 1, "Enter makes exactly one step");
    assert!(
        (x_of(&ui, id) - 25.0).abs() < 0.5
            || ui
                .anim_value(id, Prop::Position)
                .is_some_and(|v| (v[0] - 25.0).abs() < 0.5)
    );
}

/// Beside a long Inspector the Effects part of the Library is only a few rows high: it scrolls,
/// so every effect can be reached.
#[test]
fn the_effects_library_scrolls_when_it_is_short() {
    let (mut ui, _id) = square();
    ui.anim.library = super::inspector::LibraryTab::Effects;
    ui.anim.fx_search = "particle".into();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 120.0));
    let mut t = 0.0;
    let mut frame = |ui: &mut Ui, events: Vec<egui::Event>| {
        t += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(t),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |c| {
            egui::CentralPanel::default().show(c, |c| super::inspector::library(c, ui));
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update.expect("accesskit")
    };
    let top_of = |u: &egui::accesskit::TreeUpdate| {
        u.nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Add effect Particle Emitter"))
            .and_then(|(_, n)| n.bounds())
            .map(|b| b.y0)
    };
    let mut u = frame(&mut ui, vec![]);
    for _ in 0..2 {
        u = frame(&mut ui, vec![]);
    }
    let before = top_of(&u).expect("the effect button exists");
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -200.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut ui,
        vec![egui::Event::PointerMoved(egui::pos2(100.0, 60.0))],
    );
    frame(&mut ui, vec![wheel]);
    let u = frame(&mut ui, vec![]);
    let after = top_of(&u).expect("still there");
    assert!(
        after < before - 5.0,
        "the list scrolled: {before} -> {after}"
    );
}
