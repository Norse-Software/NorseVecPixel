//! The Pro half of the timeline: the graph editor's key moves, eases, copy and paste, the
//! motion path, auto-orient with the router, shape keys and the Pro layout.

use nvp_core::LayerId;
use nvp_core::anim::{Fps, Key, Prop, ShapeTarget, Time};

use super::graphui::{self, GraphMode};
use super::motionpath::{self, MotionGrab};
use crate::app::Ui;
use crate::persona::Persona;

fn doc() -> (Ui, LayerId) {
    let mut d = nvp_core::Document::new(200, 100, 72.0);
    let id = d
        .add_layer(None, "Logo", nvp_core::LayerKind::Pixel)
        .unwrap();
    d.pixels_mut(id)
        .unwrap()
        .fill_rect(10, 10, 20, 20, [255, 0, 0, 255]);
    let mut ui = Ui::new();
    ui.create_document(d);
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

fn f(n: i64) -> Time {
    Fps { num: 10, den: 1 }.frame_time(n)
}

/// Position keys at frames 0 and 10 (20,20 -> 120,20).
fn moving(ui: &mut Ui, id: LayerId) {
    let mut data = ui.anim_editable(id, Prop::Position);
    let tr = data.track_mut(id, Prop::Position).unwrap();
    tr.put(Key::new(f(0), [20.0, 20.0, 0.0, 0.0]), false);
    tr.put(Key::new(f(10), [120.0, 20.0, 0.0, 0.0]), false);
    ui.anim_commit("Keys", data);
}

#[test]
fn graph_key_moves_snap_to_frames_and_never_land_on_another_key() {
    let (mut ui, id) = doc();
    moving(&mut ui, id);
    let base = ui.doc.anim_arc();
    let sel = vec![(id, Prop::Position, f(10))];
    let (moved, new_sel) = graphui::moved_keys(&base, &sel, 3, 1, 15.0);
    let tr = moved.track(id, Prop::Position).unwrap();
    assert_eq!(tr.keys[1].t, f(13));
    assert!((tr.keys[1].v[1] - 35.0).abs() < 1e-9, "value raised");
    assert_eq!(new_sel, vec![(id, Prop::Position, f(13))]);
    // Onto the other key: the time stays, the value still moves.
    let (moved, _) = graphui::moved_keys(&base, &sel, -10, 0, 0.0);
    assert_eq!(moved.track(id, Prop::Position).unwrap().keys[1].t, f(10));
    // Past the end of the timeline: stays.
    let (moved, _) = graphui::moved_keys(&base, &sel, 500, 0, 0.0);
    assert_eq!(moved.track(id, Prop::Position).unwrap().keys[1].t, f(10));
    // The tracks the graph shows: the selected layer's.
    assert_eq!(graphui::graph_tracks(&mut ui), vec![(id, Prop::Position)]);
    let mut buf = Vec::new();
    let v = graphui::fit_view(
        ui.doc.anim(),
        &[(id, Prop::Position)],
        GraphMode::Speed,
        [0.0, 0.0, 400.0, 200.0],
        &mut buf,
    );
    assert!(v.v0 <= 0.0 && v.v1 > 0.0, "speed graph includes zero");
}

#[test]
fn library_eases_copy_and_paste_are_one_undo_step_each() {
    let (mut ui, id) = doc();
    moving(&mut ui, id);
    let steps = ui.history.len();
    ui.anim.keys_sel = vec![(id, Prop::Position, f(0))];
    assert_eq!(ui.anim_apply_ease_id("bounce_out").unwrap(), 1);
    assert_eq!(ui.history.len(), steps + 1);
    let k = ui.doc.anim().track(id, Prop::Position).unwrap().keys[0];
    assert!(matches!(k.shape, nvp_core::anim::EaseShape::Bounce { .. }));
    assert!(ui.anim_apply_ease_id("nonsense").is_err());
    ui.anim.keys_sel = vec![(id, Prop::Position, f(0)), (id, Prop::Position, f(10))];
    assert_eq!(ui.anim_copy_keys(), 2);
    ui.anim_go_to_frame(5);
    let n = ui.anim_paste_keys(&[id]).unwrap();
    assert_eq!(n, 2);
    let tr = ui.doc.anim().track(id, Prop::Position).unwrap();
    assert_eq!(tr.keys.len(), 4, "keys at 0, 5, 10 and 15");
    assert!(tr.key_at(f(15)).is_some());
    assert_eq!(ui.history.len(), steps + 2);
    ui.undo();
    assert_eq!(
        ui.doc.anim().track(id, Prop::Position).unwrap().keys.len(),
        2
    );
}

#[test]
fn the_motion_path_bends_with_its_handles_and_auto_orient_follows_it() {
    let (mut ui, id) = doc();
    moving(&mut ui, id);
    let base = ui.doc.anim_arc();
    // Pull the leaving handle of the first key down: the path bulges down.
    let bent = motionpath::moved_path(
        &base,
        id,
        0,
        MotionGrab::Out,
        (20.0, 80.0),
        (20.0, 20.0),
        false,
    );
    let k = bent.track(id, Prop::Position).unwrap().keys[0];
    assert_eq!(k.tan_out, [0.0, 60.0]);
    let mid = bent
        .track(id, Prop::Position)
        .unwrap()
        .value_at(f(5))
        .unwrap();
    assert!(mid[1] > 25.0, "the path bulges: {mid:?}");
    // Moving the key moves its value.
    let moved = motionpath::moved_path(
        &base,
        id,
        1,
        MotionGrab::Key,
        (130.0, 40.0),
        (120.0, 20.0),
        false,
    );
    let k = moved.track(id, Prop::Position).unwrap().keys[1];
    assert_eq!([k.v[0], k.v[1]], [130.0, 40.0]);
    // The canvas shows the path with the Move tool in the Effects persona.
    ui.tool = crate::persona::Tool::Move;
    assert_eq!(motionpath::path_layer(&ui), Some(id));
    ui.anim.hide_paths = true;
    assert_eq!(motionpath::path_layer(&ui), None);
    // Auto-orient: no rotation key is made by posing or by a move at the playhead.
    ui.anim.hide_paths = false;
    ui.anim_set_orient(id, true).unwrap();
    ui.anim_go_to_frame(5);
    ui.anim_settle_edits();
    assert!(ui.doc.anim().track(id, Prop::Rotation).is_none());
    let v = ui.anim_value(id, Prop::Rotation).unwrap();
    assert!(v[0].abs() < 1e-6, "the rotation channel stays 0: {}", v[0]);
}

#[test]
fn a_shape_key_makes_the_outline_morph_and_edits_become_keys() {
    let (mut ui, _) = doc();
    let mut d = ui.doc.clone();
    let sid = d
        .add_layer(None, "Box", nvp_core::LayerKind::Pixel)
        .unwrap();
    let mut v = nvp_core::VectorData {
        paths: vec![nvp_vector::rectangle(10.0, 10.0, 30.0, 30.0)],
        fill: Some(nvp_core::Paint::Solid([0, 0, 255, 255])),
        ..Default::default()
    };
    d.replace_vector(sid, Some(v.clone())).unwrap();
    ui.doc = d;
    assert!(ui.anim_shape_key(sid, ShapeTarget::Path).is_ok());
    assert!(ui.anim_shape_key(sid, ShapeTarget::Mask).is_err());
    ui.anim_go_to_frame(10);
    for n in &mut v.paths[0].nodes {
        n.y += 20.0;
    }
    let new = v.clone();
    ui.edit_shapes(&[sid], "Move", move |_| new.clone());
    ui.anim_settle_edits();
    let tr = ui.doc.anim().shape_track(sid, ShapeTarget::Path).unwrap();
    assert_eq!(tr.keys.len(), 2);
    ui.anim_go_to_frame(5);
    let y = ui.doc.vector(sid).unwrap().paths[0].nodes[0].y;
    assert!((y - 20.0).abs() < 0.5, "half way: {y}");
}

/// The Pro graph view docked and floating at two window sizes: the graph, its toolbar and the
/// Inspector's Pro settings are on screen and named.
#[test]
fn the_pro_graph_layout_fits_docked_and_floating_and_names_its_controls() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let (mut ui, id) = doc();
            moving(&mut ui, id);
            ui.anim.pro = true;
            ui.anim.bottom = super::BottomView::Graph;
            ui.anim.keys_sel = vec![(id, Prop::Position, f(0))];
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
            for name in [
                "Graph editor",
                "Value graph",
                "Speed graph",
                "Ease library",
                "Copy keys",
                "Paste keys",
                "Orient along path",
            ] {
                let r = find(name).unwrap_or_else(|| panic!("{ctxt}: no {name}"));
                assert!(screen.contains_rect(r), "{ctxt}: {name} {r:?} outside");
            }
            let graph = find("Graph editor").unwrap();
            assert!(
                graph.height() >= 60.0 && graph.width() >= 300.0,
                "{ctxt}: the graph has room: {graph:?}"
            );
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

/// A graph drag that starts on a key and leaves it within one frame (a fast stroke) still takes
/// the key: the grab is looked for where the button went down, not where egui saw the first move.
#[test]
fn a_fast_drag_from_a_key_in_the_graph_moves_it() {
    let (mut ui, id) = doc();
    moving(&mut ui, id);
    ui.anim.pro = true;
    ui.anim.bottom = super::BottomView::Graph;
    ui.anim.graph_mode = GraphMode::Value;
    ui.settings.theme = crate::theme::ThemeChoice::Dark;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let mut dock = crate::layout::default_dock();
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
            crate::theme::apply_look(c.ctx(), ui.settings.look, crate::theme::Mode::Dark);
            crate::app::chrome_regions(c, ui, &mut dock);
            egui::CentralPanel::default().show(c, |c| crate::tabs::bar(c, ui));
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update
    };
    let mut update = None;
    for _ in 0..4 {
        update = frame(&mut ui, vec![]);
    }
    let update = update.expect("accesskit");
    let b = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Graph editor"))
        .and_then(|(_, n)| n.bounds())
        .expect("graph editor");
    let rect = egui::Rect::from_min_max(
        egui::pos2(b.x0 as f32, b.y0 as f32),
        egui::pos2(b.x1 as f32, b.y1 as f32),
    );
    let inner = rect.shrink(10.0);
    let tracks = graphui::graph_tracks(&mut ui);
    let mut buf = Vec::new();
    let view = graphui::fit_view(
        ui.doc.anim(),
        &tracks,
        GraphMode::Value,
        [inner.left(), inner.top(), inner.right(), inner.bottom()],
        &mut buf,
    );
    let tr = ui.doc.anim().track(id, Prop::Position).unwrap().clone();
    let key = graphui::key_point(&view, &tr, 1, 0, GraphMode::Value);
    let steps = ui.history.len();
    let m = egui::Modifiers::NONE;
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: m,
    };
    frame(&mut ui, vec![egui::Event::PointerMoved(key)]);
    frame(&mut ui, vec![button(key, true)]);
    // One big jump: the first frame egui sees a drag is already far from the key.
    let far = key - egui::vec2(60.0, 0.0);
    frame(&mut ui, vec![egui::Event::PointerMoved(far)]);
    frame(&mut ui, vec![egui::Event::PointerMoved(far)]);
    frame(&mut ui, vec![button(far, false)]);
    frame(&mut ui, vec![]);
    assert!(
        ui.history.len() > steps,
        "the drag made an undo step (keys {:?})",
        ui.doc.anim().track(id, Prop::Position).map(|t| t
            .keys
            .iter()
            .map(|k| k.t)
            .collect::<Vec<_>>())
    );
    let moved = ui.doc.anim().track(id, Prop::Position).unwrap();
    assert!(moved.keys[1].t < f(10), "the key moved earlier in time");
}

#[test]
fn the_graph_and_the_motion_path_show_what_the_expression_makes() {
    let (mut ui, id) = doc();
    moving(&mut ui, id);
    ui.expr_set(id, Prop::Position, Some("value + wiggle(4, 15)"))
        .unwrap();
    // The graph's dashed curve: every sample is the value the pose gives at that time.
    let mut buf = Vec::new();
    for d in 0..2 {
        assert!(graphui::expression_samples(
            &ui.doc,
            id,
            Prop::Position,
            GraphMode::Value,
            d,
            (0.0, 2.0),
            graphui::EXPR_SAMPLES,
            &mut buf,
        ));
        assert_eq!(buf.len(), graphui::EXPR_SAMPLES);
        for &(s, v) in buf.iter().step_by(17) {
            let mut one = ui.doc.clone();
            let mut r = nvp_core::anim::PoseReport::default();
            nvp_core::anim::pose_into(&mut one, Time::from_seconds(s), &mut r);
            let posed = r.expr.value_of(id, Prop::Position).unwrap();
            assert_eq!(posed[d], v, "number {d} at {s}");
        }
    }
    // It differs from the keyed curve (the wiggle shows), and the speed graph has one too.
    let mut keyed = Vec::new();
    let tr = ui.doc.anim().track(id, Prop::Position).unwrap().clone();
    nvp_core::anim::graph::sample_value(&tr, 1, 0.0, 2.0, graphui::EXPR_SAMPLES, &mut keyed);
    graphui::expression_samples(
        &ui.doc,
        id,
        Prop::Position,
        GraphMode::Value,
        1,
        (0.0, 2.0),
        graphui::EXPR_SAMPLES,
        &mut buf,
    );
    assert!(keyed.iter().zip(&buf).any(|(a, b)| (a.1 - b.1).abs() > 1.0));
    assert!(graphui::expression_samples(
        &ui.doc,
        id,
        Prop::Position,
        GraphMode::Speed,
        0,
        (0.0, 2.0),
        graphui::EXPR_SAMPLES,
        &mut buf,
    ));
    assert!(buf.iter().all(|&(_, v)| v.is_finite() && v >= 0.0));
    // The motion path draws the expression's path (once a frame) next to the keys, which stay
    // editable.
    ui.tool = crate::persona::Tool::Move;
    let (layer, curve) = motionpath::expression_path(&ui).expect("dashed path");
    assert_eq!(layer, id);
    assert_eq!(curve.len(), 21);
    assert_eq!(motionpath::path_layer(&ui), Some(id));
    // No expression: no dashed path.
    ui.expr_set(id, Prop::Position, None).unwrap();
    assert!(motionpath::expression_path(&ui).is_none());
    assert!(!graphui::expression_samples(
        &ui.doc,
        id,
        Prop::Position,
        GraphMode::Value,
        0,
        (0.0, 2.0),
        graphui::EXPR_SAMPLES,
        &mut buf,
    ));
}
