//! 3D layers, cameras, lights and motion blur in the editing model: one undo step per change,
//! the values as keyable properties, and the Inspector's Pro section on screen and named.

use nvp_core::LayerKind;
use nvp_core::anim::{Fps, Prop, Time};
use nvp_core::space3d::{LightKind, MotionBlur, field};

use crate::app::Ui;
use crate::persona::Persona;

fn empty() -> Ui {
    let mut ui = Ui::new();
    ui.create_document(nvp_core::Document::new(64, 32, 72.0));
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
        .fill_rect(10, 10, 20, 10, [255, 255, 255, 255]);
    ui.select_only(id);
    id
}

#[test]
fn switches_cameras_lights_and_blur_are_one_undo_step_each() {
    let mut ui = empty();
    let id = block(&mut ui);
    let steps = ui.history.len();
    ui.set_layer_3d(id, true).unwrap();
    assert_eq!(ui.history.len(), steps + 1);
    // A 3D value set in the Inspector is one step and, once animated, a key.
    ui.anim_set_value(id, Prop::Space(field::Z), [40.0, 0.0, 0.0, 0.0]);
    assert_eq!(ui.doc.space(id).unwrap().z, 40.0);
    assert_eq!(ui.history.len(), steps + 2);
    ui.anim_toggle_stopwatch(id, Prop::Space(field::Z));
    ui.anim_go_to_frame(10);
    ui.anim_set_value(id, Prop::Space(field::Z), [90.0, 0.0, 0.0, 0.0]);
    let tr = ui
        .doc
        .anim()
        .track(id, Prop::Space(field::Z))
        .expect("track");
    assert_eq!(tr.keys.len(), 2);
    // Camera and light: a group each, selected, one step; undo removes it.
    let before = ui.history.len();
    let cam = ui.add_camera().unwrap();
    assert_eq!(ui.history.len(), before + 1);
    assert_eq!(ui.selected, Some(cam));
    assert!(ui.doc.space(cam).unwrap().camera.is_some());
    ui.undo();
    assert!(ui.doc.layer(cam).is_none());
    let light = ui.add_light(LightKind::Spot).unwrap();
    assert!(ui.doc.layer(light).unwrap().name.starts_with("Spot Light"));
    // Groups refuse the 3D switch, pixel layers refuse to be cameras.
    assert!(ui.set_layer_3d(light, true).is_err());
    assert!(
        ui.edit_layer_space(id, |s| s.camera =
            Some(nvp_core::Camera::for_canvas(64, 32)))
            .is_err()
    );
    // The comp's motion blur: one step, undone as one.
    let before = ui.history.len();
    ui.set_motion_blur(MotionBlur {
        on: true,
        ..Default::default()
    });
    assert_eq!(ui.history.len(), before + 1);
    assert!(ui.doc.anim().setup.motion_blur.on);
    ui.undo();
    assert!(!ui.doc.anim().setup.motion_blur.on);
}

/// The 3D part of the Inspector shows only in the Pro layout, fits 1280 x 720 docked and
/// floating, and names every control.
#[test]
fn the_3d_section_is_pro_only_and_named_docked_and_floating() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for (size, pro) in [
            ((1280.0, 720.0), true),
            ((1920.0, 1200.0), true),
            ((1280.0, 720.0), false),
        ] {
            let mut ui = empty();
            let id = block(&mut ui);
            ui.set_layer_3d(id, true).unwrap();
            ui.select_only(id);
            ui.anim.pro = pro;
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
            let has = |name: &str| update.nodes.iter().any(|(_, n)| n.label() == Some(name));
            let ctxt = format!("{layout:?} {size:?} pro {pro}");
            for name in [
                "3D layer",
                "Comp motion blur",
                "Add a camera",
                "Shutter angle",
            ] {
                assert_eq!(has(name), pro, "{ctxt}: {name}");
            }
            // The 3D values are Inspector rows in both layouts.
            assert!(has("Z Position"), "{ctxt}: no Z Position row");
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
