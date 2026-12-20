//! Puppet pins, bones and modifiers in the editing model: one undo step per edit, pins and IK
//! targets as keyable properties, modifiers never baked into keys, the registry commands by
//! name, and the Inspector's Rig part named docked and floating.

use crate::app::Ui;
use crate::persona::Persona;
use nvp_core::LayerKind;
use nvp_core::anim::{Fps, ModKind, Prop, Time};

fn empty() -> Ui {
    let mut ui = Ui::new();
    ui.create_document(nvp_core::Document::new(200, 120, 72.0));
    ui.persona = Persona::Effects;
    let mut s = ui.doc.anim().setup;
    s.fps = Fps { num: 10, den: 1 };
    s.duration = Time::from_seconds(2.0);
    s.work_end = s.duration;
    ui.anim_set_setup(s);
    ui.history = nvp_core::History::new();
    ui.mark_clean();
    ui
}

fn block(ui: &mut Ui) -> nvp_core::LayerId {
    let id = ui.doc.add_layer(None, "Block", LayerKind::Pixel).unwrap();
    ui.doc
        .pixels_mut(id)
        .unwrap()
        .fill_rect(20, 20, 120, 60, [255, 255, 255, 255]);
    ui.select_only(id);
    id
}

fn posed(ui: &Ui, id: nvp_core::LayerId) -> Vec<[f32; 2]> {
    match &ui.doc.warp(id).expect("bent").kind {
        nvp_core::WarpKind::Triangles { posed, .. } => posed.clone(),
        _ => panic!("not a puppet mesh"),
    }
}

#[test]
fn pins_are_added_moved_and_removed_one_undo_step_each_and_animate() {
    let mut ui = empty();
    let id = block(&mut ui);
    let steps = ui.history.len();
    let a = ui.puppet_pin_add(id, [30.0, 50.0]).unwrap();
    assert_eq!(
        ui.history.len(),
        steps + 1,
        "mesh and first pin are one step"
    );
    let b = ui.puppet_pin_add(id, [130.0, 50.0]).unwrap();
    assert!(
        ui.puppet_pin_add(id, [5.0, 5.0]).is_err(),
        "off the picture"
    );
    assert_eq!(ui.history.len(), steps + 2);
    ui.puppet_pin_move(id, b, [130.0, 20.0]).unwrap();
    assert_eq!(ui.history.len(), steps + 3);
    let moved = posed(&ui, id);
    assert!(moved.iter().any(|p| p[1] < 19.0), "the right side went up");
    ui.undo();
    assert!(ui.doc.warp(id).unwrap().is_identity());
    ui.redo();
    // Animated: the stopwatch, then a move at another frame is a key.
    ui.anim_toggle_stopwatch(id, Prop::PinPos(a));
    ui.anim_go_to_frame(10);
    ui.puppet_pin_move(id, a, [30.0, 90.0]).unwrap();
    let tr = ui.doc.anim().track(id, Prop::PinPos(a)).expect("track");
    assert_eq!(tr.keys.len(), 2);
    ui.anim_go_to_frame(0);
    let start = ui.doc.puppet(id).unwrap().pin(a).unwrap().pos;
    assert_eq!(start, [30.0, 50.0], "posed back at frame 0");
    // Removing a pin takes its track.
    ui.puppet_pin_delete(id, a).unwrap();
    assert!(ui.doc.anim().track(id, Prop::PinPos(a)).is_none());
    ui.undo();
    assert!(ui.doc.anim().track(id, Prop::PinPos(a)).is_some());
    ui.puppet_remove(id).unwrap();
    assert!(ui.doc.puppet(id).is_none() && ui.doc.warp(id).is_none());
}

#[test]
fn bones_ik_and_bound_pins_follow_and_ik_is_never_keyed() {
    let mut ui = empty();
    let id = block(&mut ui);
    let upper = ui.bone_add(None, [30.0, 50.0], [80.0, 50.0]).unwrap();
    let lower = ui
        .bone_add(Some(upper), [80.0, 50.0], [130.0, 50.0])
        .unwrap();
    assert_eq!(ui.doc.layer(lower).unwrap().parent, Some(upper));
    assert!((ui.bone_tip(lower).unwrap()[0] - 130.0).abs() < 1e-3);
    // A pin bound to the lower bone, near its tip, moves with it.
    let pin = ui.puppet_pin_add(id, [128.0, 50.0]).unwrap();
    ui.puppet_pin_bind(id, pin, Some(lower)).unwrap();
    // The bones are animated (rotation tracks), then IK takes over.
    ui.anim_toggle_stopwatch(upper, Prop::Rotation);
    ui.ik_set(lower, Some([100.0, 80.0]), Some(true), true)
        .unwrap();
    let tip = ui.bone_tip(lower).unwrap();
    assert!((tip[0] - 100.0).hypot(tip[1] - 80.0) < 0.1, "{tip:?}");
    let at = ui.doc.pin_targets(id)[0];
    assert!(
        (at[0] - tip[0]).hypot(at[1] - tip[1]) < 3.0,
        "pin {at:?} tip {tip:?}"
    );
    let keys = ui
        .doc
        .anim()
        .track(upper, Prop::Rotation)
        .unwrap()
        .keys
        .len();
    // An unrelated edit does not key what IK turned.
    ui.anim_go_to_frame(5);
    ui.anim_set_value(id, Prop::Opacity, [0.5, 0.0, 0.0, 0.0]);
    assert_eq!(
        ui.doc
            .anim()
            .track(upper, Prop::Rotation)
            .unwrap()
            .keys
            .len(),
        keys
    );
    // Skinning to both bones: one step, weights for every mesh point.
    let steps = ui.history.len();
    ui.puppet_skin(id, &[upper, lower]).unwrap();
    assert_eq!(ui.history.len(), steps + 1);
    assert!(ui.doc.puppet(id).unwrap().skin.is_some());
    assert!(
        ui.ik_set(upper, None, None, true).is_err(),
        "the upper bone has no bone parent"
    );
}

#[test]
fn modifiers_move_by_themselves_and_are_never_baked_into_keys() {
    let mut ui = empty();
    let id = block(&mut ui);
    ui.anim_toggle_stopwatch(id, Prop::Opacity);
    let at = ui.modifier_add(id, Prop::Opacity, ModKind::Clamp).unwrap();
    ui.modifier_edit(id, Prop::Opacity, at, |m| m.params = vec![0.0, 0.4])
        .unwrap();
    ui.anim_go_to_frame(3);
    assert!(
        (ui.doc.layer(id).unwrap().opacity - 0.4).abs() < 1e-6,
        "clamped"
    );
    // Wiggle on the rotation: the value moves without keys.
    ui.modifier_add(id, Prop::Rotation, ModKind::Wiggle)
        .unwrap();
    let r = |ui: &mut Ui, f: i64| {
        ui.anim_go_to_frame(f);
        ui.anim_value(id, Prop::Rotation).unwrap()[0]
    };
    let (a, b) = (r(&mut ui, 2), r(&mut ui, 7));
    assert!((a - b).abs() > 1e-3, "wiggles: {a} {b}");
    // Setting the value keys only what the keys give.
    let shown = r(&mut ui, 7);
    let tr = ui.doc.anim().track(id, Prop::Rotation).unwrap().clone();
    let wig = tr.value_at(ui.anim.time).unwrap()[0] - tr.keys_value_at(ui.anim.time).unwrap()[0];
    ui.anim_set_value(id, Prop::Rotation, [shown + 10.0, 0.0, 0.0, 0.0]);
    let tr = ui.doc.anim().track(id, Prop::Rotation).unwrap();
    let k = tr.keys_value_at(ui.anim.time).unwrap()[0];
    assert!(
        (k - (shown + 10.0 - wig)).abs() < 1e-3,
        "key {k}, shown {shown}, wiggle {wig}"
    );
    let steps = ui.history.len();
    ui.modifier_remove(id, Prop::Rotation, 0).unwrap();
    assert_eq!(ui.history.len(), steps + 1);
    assert!(ui.modifier_remove(id, Prop::Rotation, 3).is_err());
}

/// The Rig part of the Inspector shows in the Pro layout, fits 1280 x 720 and 1920 x 1200 docked
/// and floating, and names every control.
#[test]
fn the_rig_section_is_named_docked_and_floating() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let mut ui = empty();
            let id = block(&mut ui);
            let pin = ui.puppet_pin_add(id, [30.0, 50.0]).unwrap();
            ui.anim.rig.pin = Some((id, pin));
            ui.anim_toggle_stopwatch(id, Prop::Opacity);
            ui.modifier_add(id, Prop::Opacity, ModKind::Spring).unwrap();
            ui.select_only(id);
            ui.anim.pro = true;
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
            let ctxt = format!("{layout:?} {size:?}");
            let labels: Vec<String> = update
                .nodes
                .iter()
                .filter_map(|(_, n)| n.label().map(str::to_string))
                .collect();
            let has = |name: &str| labels.iter().any(|l| l == name);
            for name in [
                "Apply puppet",
                "Remove puppet pins",
                "Pin stiffness",
                "Pin reach",
                "Pin follows bone",
                "Add modifier to Opacity",
                "Spring on Opacity",
                "Stopwatch of Pin 1",
            ] {
                assert!(has(name), "{ctxt}: no control named {name}");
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
            assert!(unnamed.is_empty(), "{ctxt}: unnamed buttons {unnamed:?}");
        }
    }
}

#[test]
fn the_pin_and_bone_tools_are_in_the_effects_column_without_clashing_keys() {
    use crate::persona::Tool;
    assert!(Persona::Effects.tools().contains(&Tool::Pin));
    assert!(Persona::Effects.tools().contains(&Tool::Bone));
    let km = crate::keymap::Keymap::default();
    let mut seen = std::collections::HashMap::new();
    for (a, s) in km.bindings() {
        if let Some(prev) = seen.insert(s, a) {
            assert!(
                crate::keymap::Action::may_share(prev, a),
                "{prev:?} and {a:?} share {s:?}"
            );
        }
    }
}
