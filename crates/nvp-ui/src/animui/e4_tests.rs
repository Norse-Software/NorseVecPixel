//! Frame-by-frame cels, layer clocks, precomps and markers in the editing model: one undo
//! step per gesture, painting goes into the cel that shows, the onion skin display copy, the
//! keyboard and the layout of the new timeline and Inspector parts.

use nvp_core::LayerId;
use nvp_core::anim::{Fps, Prop, Time, TimeMap};

use crate::app::Ui;
use crate::keymap::{Action, AnimKey};
use crate::persona::Persona;

fn f(n: i64) -> Time {
    Fps { num: 10, den: 1 }.frame_time(n)
}

/// An empty 64 x 32 document at 10 fps for 2 s in the Effects persona.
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

/// A frame layer with cels at frames 0, 5 and 10.
fn three_cels(ui: &mut Ui) -> (LayerId, [LayerId; 3]) {
    let fl = ui.anim_make_frame_layer(None, 1).unwrap();
    let c1 = ui.doc.layer(fl).unwrap().children[0];
    ui.anim_go_to_frame(5);
    let c2 = ui.anim_new_cel_in(fl, true).unwrap();
    ui.anim_go_to_frame(10);
    let c3 = ui.anim_new_cel_in(fl, false).unwrap();
    ui.anim_go_to_frame(0);
    (fl, [c1, c2, c3])
}

#[test]
fn each_cel_gesture_is_one_undo_step_and_undo_takes_it_back() {
    let mut ui = empty();
    let steps = ui.history.len();
    let (fl, [_, c2, c3]) = three_cels(&mut ui);
    assert_eq!(ui.history.len(), steps + 3, "frame layer + two cels");
    assert_eq!(ui.doc.anim().cel_sheet(fl).unwrap().exposures.len(), 3);
    ui.anim_go_to_frame(7);
    assert!(ui.doc.layer(c2).unwrap().visible);
    assert!(!ui.doc.layer(c3).unwrap().visible);
    // The hold of cel 2 grows to 7 frames: cel 3 moves to frame 12.
    let n = ui.history.len();
    assert!(ui.anim_set_hold_here(fl, 7));
    assert_eq!(ui.history.len(), n + 1);
    assert_eq!(ui.doc.anim().cel_sheet(fl).unwrap().exposures[2].t, f(12));
    ui.undo();
    assert_eq!(ui.doc.anim().cel_sheet(fl).unwrap().exposures[2].t, f(10));
    ui.undo();
    assert!(ui.doc.layer(c3).is_none(), "the new cel goes with its step");
    assert_eq!(ui.doc.anim().cel_sheet(fl).unwrap().exposures.len(), 2);
    // Posing never makes the document changed.
    ui.mark_clean();
    for fr in [0, 4, 9, 15] {
        ui.anim_go_to_frame(fr);
        ui.anim_settle_edits();
    }
    assert!(!ui.is_dirty());
}

#[test]
fn painting_on_a_frame_layer_goes_into_the_cel_that_shows_or_a_new_one() {
    let mut ui = empty();
    let (fl, [c1, c2, _]) = three_cels(&mut ui);
    ui.select_only(fl);
    ui.anim_go_to_frame(6);
    ui.anim_cel_paint_redirect();
    assert_eq!(ui.selected, Some(c2), "the cel at the playhead");
    ui.anim_go_to_frame(2);
    ui.select_only(c2);
    ui.anim_cel_paint_redirect();
    assert_eq!(
        ui.selected,
        Some(c1),
        "a selected cel follows the playhead too"
    );
    // A blank exposure gets a new cel to paint on (one step).
    assert!(ui.anim_expose(fl, 15, None));
    ui.anim_go_to_frame(16);
    ui.select_only(fl);
    let n = ui.history.len();
    ui.anim_cel_paint_redirect();
    assert_eq!(ui.history.len(), n + 1);
    let new = ui.selected.unwrap();
    assert_eq!(ui.doc.layer(new).unwrap().parent, Some(fl));
    assert_eq!(
        ui.doc.anim().cel_sheet(fl).unwrap().exposed_at(f(16)),
        Some(new)
    );
}

#[test]
fn the_onion_skin_shows_neighbours_in_the_display_copy_only() {
    let mut ui = empty();
    let (fl, [c1, _, c3]) = three_cels(&mut ui);
    ui.select_only(fl);
    ui.anim_go_to_frame(6);
    assert!(ui.display_document().is_none());
    ui.anim.onion.on = true;
    ui.anim.onion.before = 1;
    ui.anim.onion.after = 1;
    let d = ui.display_document().expect("ghosts show");
    let ghosts: Vec<LayerId> = d
        .walk()
        .into_iter()
        .filter(|&l| d.layer(l).is_some_and(|x| x.name == "Onion skin"))
        .collect();
    assert_eq!(ghosts.len(), 2);
    for g in &ghosts {
        let l = d.layer(*g).unwrap();
        assert!(l.visible && l.opacity < 1.0 && l.opacity > 0.0);
    }
    // The document itself has no ghosts, and c1/c3 stay hidden in it.
    assert!(!ui.doc.layer(c1).unwrap().visible && !ui.doc.layer(c3).unwrap().visible);
    let n = ui.doc.walk().len();
    assert_eq!(d.walk().len(), n + 2);
    // Alt+O turns it off.
    ui.run_action(Action::Anim(AnimKey::OnionSkin));
    assert!(ui.display_document().is_none());
}

#[test]
fn clocks_markers_and_precomps_are_one_step_each_and_keys_land_in_local_time() {
    let mut ui = empty();
    let id = ui
        .doc
        .add_layer(None, "Dot", nvp_core::LayerKind::Pixel)
        .unwrap();
    ui.select_only(id);
    let n = ui.history.len();
    assert!(ui.anim_set_time_map(
        id,
        Some(TimeMap {
            offset: f(10),
            ..Default::default()
        })
    ));
    assert_eq!(ui.history.len(), n + 1);
    // A key made at frame 14 is at the layer's own frame 4.
    ui.anim_go_to_frame(14);
    ui.anim_toggle_stopwatch(id, Prop::Opacity);
    let t = ui.doc.anim().track(id, Prop::Opacity).unwrap();
    assert_eq!(t.keys[0].t, f(4));
    // Markers by key: M at frame 3 and 8, jump back and forth.
    ui.anim_go_to_frame(3);
    let n = ui.history.len();
    ui.run_action(Action::Anim(AnimKey::AddMarker));
    assert_eq!(ui.history.len(), n + 1);
    ui.anim_go_to_frame(8);
    ui.run_action(Action::Anim(AnimKey::AddMarker));
    ui.anim_go_to_frame(0);
    ui.run_action(Action::Anim(AnimKey::NextMarker));
    assert_eq!(ui.anim_frame(), 3);
    ui.run_action(Action::Anim(AnimKey::NextMarker));
    assert_eq!(ui.anim_frame(), 8);
    ui.run_action(Action::Anim(AnimKey::PrevMarker));
    assert_eq!(ui.anim_frame(), 3);
    ui.undo();
    assert_eq!(ui.doc.anim().markers().len(), 1);
    // A precomp: one step; its instance gets a breadcrumb while edited.
    let n = ui.history.len();
    let (sym, inst) = ui.anim_precomp_make().unwrap();
    assert!(ui.history.len() > n);
    assert_eq!(ui.doc.instance_symbol(inst), Some(sym));
    ui.edit_symbol(sym);
    assert_eq!(ui.anim_breadcrumb().len(), 2);
    ui.finish_symbol_edit();
    assert_eq!(ui.anim_breadcrumb().len(), 1);
}

#[test]
fn f6_and_f7_make_cels_and_a_frame_layer_when_there_is_none() {
    let mut ui = empty();
    ui.run_action(Action::Anim(AnimKey::NewBlankCel));
    let cel = ui.selected.expect("a cel is selected");
    let fl = ui.frame_layer_of(cel).expect("a frame layer was made");
    ui.anim_go_to_frame(4);
    ui.run_action(Action::Anim(AnimKey::DuplicateCel));
    assert_eq!(ui.doc.layer(fl).unwrap().children.len(), 2);
    assert_eq!(ui.doc.anim().cel_sheet(fl).unwrap().exposures.len(), 2);
}

/// The timeline with a clocked frame layer and the Inspector, docked and floating at
/// 1280 x 720: the new menus, cel blocks and settings are on screen and named.
#[test]
fn the_cel_and_clock_parts_fit_docked_and_floating_and_are_named() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let mut ui = empty();
            let (fl, _) = three_cels(&mut ui);
            ui.anim_set_time_map(
                fl,
                Some(TimeMap {
                    speed: 0.5,
                    ..Default::default()
                }),
            );
            ui.anim_add_marker("Beat", None, Some(f(4)));
            ui.select_only(fl);
            ui.anim.open.insert(fl);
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
            for name in ["Cels menu", "Markers menu", "Cel 1 from frame 0"] {
                let r = find(name).unwrap_or_else(|| panic!("{ctxt}: no {name}"));
                assert!(screen.contains_rect(r), "{ctxt}: {name} {r:?} outside");
            }
            for name in ["New blank cel at the playhead (F7)", "Speed in percent"] {
                assert!(find(name).is_some(), "{ctxt}: no {name}");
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

/// Top of the named controls after four frames of the whole window.
fn tops(
    ui: &mut Ui,
    layout: crate::floating::UiLayout,
    size: (f32, f32),
    names: &[&str],
) -> Vec<f32> {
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
            crate::app::chrome_regions(c, ui, &mut dock);
            egui::CentralPanel::default().show(c, |c| crate::tabs::bar(c, ui));
        });
        out.textures_delta.clear();
        update = out.platform_output.accesskit_update;
    }
    let update = update.expect("accesskit");
    names
        .iter()
        .map(|name| {
            update
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(name))
                .and_then(|(_, n)| n.bounds())
                .map(|b| b.y0 as f32)
                .unwrap_or_else(|| panic!("no {name}"))
        })
        .collect()
}

/// The timeline's height and the transport row stay where they are from one document to the
/// next: a precomp breadcrumb, many layers and many markers do not move them.
#[test]
fn the_timeline_and_its_transport_keep_their_place_between_documents() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let names = ["Play", "Markers menu"];
            let mut plain = empty();
            let a = tops(&mut plain, layout, size, &names);
            let mut busy = empty();
            let (fl, _) = three_cels(&mut busy);
            for k in 0..14 {
                busy.anim_add_marker("", None, Some(f(k)));
            }
            busy.select_only(fl);
            busy.anim.open.insert(fl);
            let (sym, _) = busy.anim_precomp_make().unwrap();
            busy.edit_symbol(sym);
            assert_eq!(busy.anim_breadcrumb().len(), 2);
            let b = tops(&mut busy, layout, size, &names);
            for (n, (x, y)) in names.iter().zip(a.iter().zip(&b)) {
                assert!(
                    (x - y).abs() < 0.5,
                    "{layout:?} {size:?}: {n} moved {x} -> {y}"
                );
            }
        }
    }
}

/// Beside a layer's Inspector the Library keeps room for its gallery: at least 260 points when
/// the side is tall enough, and the Inspector is never squeezed below 160.
#[test]
fn the_library_keeps_room_beside_a_tall_inspector() {
    for h in [300.0f32, 400.0, 500.0, 600.0, 700.0, 900.0, 1100.0, 1500.0] {
        let top = super::side_split(h);
        let lib = h - top;
        assert!(top <= h && top >= 0.0);
        let want = 260.0f32.min((h - 160.0).max(0.0));
        assert!(
            lib + 0.5 >= want,
            "side {h}: library only {lib} (inspector {top})"
        );
    }
}
