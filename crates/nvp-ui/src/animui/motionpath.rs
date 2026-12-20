//! The motion path on the canvas (Effects persona, Move tool): where the selected layer's
//! position goes over time, a dot per frame, its position keys as squares and their spatial
//! bezier handles. Drag a key to move it, drag a handle to bend the path (the opposite handle
//! follows unless Alt is held), Alt+drag a key to pull handles out of it. Each drag is one
//! undo step.

use std::sync::Arc;

use egui::{Color32, Pos2, Stroke};
use nvp_core::anim::{AnimData, Prop};
use nvp_core::{LayerId, Transform};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::{Persona, Tool};

/// Reach of a key or handle, in screen points.
const GRAB: f32 = 8.0;
/// Most dots drawn along a path.
const MAX_DOTS: i64 = 2000;

/// What is being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionGrab {
    /// The key itself (its position).
    Key,
    /// The handle the path leaves the key along.
    Out,
    /// The handle the path arrives along.
    In,
}

/// A drag on the motion path.
#[derive(Clone, Debug)]
pub struct MotionDrag {
    pub layer: LayerId,
    pub key: usize,
    pub grab: MotionGrab,
    base: Arc<AnimData>,
    /// Where the press was, in the parent's space.
    from: (f64, f64),
}

/// The layer whose motion path shows: the selected layer with an animated position.
pub fn path_layer(app: &Ui) -> Option<LayerId> {
    if app.persona != Persona::Effects || app.tool != Tool::Move || app.anim.hide_paths {
        return None;
    }
    let id = app.selected?;
    let tr = app.doc.anim().track(id, Prop::Position)?;
    (tr.enabled && tr.keys.len() >= 2).then_some(id)
}

/// The selected layer's path as its position expression makes it: (layer, samples of
/// (seconds, value) once a frame over the whole length, at most `MAX_DOTS`). Kept with the
/// animation (`AnimData::expr_curve`), so drawing it every frame costs nothing.
pub fn expression_path(app: &Ui) -> Option<(LayerId, nvp_core::anim::expr::Curve)> {
    if app.persona != Persona::Effects || app.tool != Tool::Move || app.anim.hide_paths {
        return None;
    }
    let id = app.selected?;
    let anim = app.doc.anim();
    let tr = anim.track(id, Prop::Position)?;
    if !tr.enabled || !tr.has_active_expression() {
        return None;
    }
    let setup = anim.setup;
    let frames = setup.fps.frame_at(setup.duration).clamp(1, MAX_DOTS - 1);
    let curve = anim.expr_curve(
        &app.doc,
        id,
        Prop::Position,
        0.0,
        setup.duration.seconds(),
        frames as usize + 1,
    )?;
    Some((id, curve))
}

/// Draws the path the position expression makes, dashed (the keys keep their own solid path,
/// and stay what is dragged).
fn draw_expression_path(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some((id, curve)) = expression_path(app) else {
        return;
    };
    let m = parent_to_canvas(app, id);
    let pts: Vec<Pos2> = curve
        .iter()
        .map(|&(_, v)| screen(xf, &m, v[0], v[1]))
        .collect();
    let ink = Color32::from_rgb(255, 176, 72);
    painter.extend(egui::Shape::dashed_line(
        &pts,
        Stroke::new(2.0, Color32::from_black_alpha(110)),
        5.0,
        4.0,
    ));
    painter.extend(egui::Shape::dashed_line(
        &pts,
        Stroke::new(1.0, ink),
        5.0,
        4.0,
    ));
}

/// Parent space (where position values live) to canvas.
fn parent_to_canvas(app: &Ui, id: LayerId) -> Transform {
    app.doc
        .layer(id)
        .and_then(|l| l.parent)
        .map_or(Transform::IDENTITY, |p| app.doc.effective_transform(p))
}

fn screen(xf: Xf, m: &Transform, x: f64, y: f64) -> Pos2 {
    xf.to_screen_pos(m.apply((x as f32, y as f32)))
}

/// Draws the motion path of the selected layer.
pub fn draw_motion_path(painter: &egui::Painter, app: &Ui, xf: Xf) {
    draw_expression_path(painter, app, xf);
    let Some(id) = path_layer(app) else { return };
    let anim = app.doc.anim();
    let Some(tr) = anim.track(id, Prop::Position) else {
        return;
    };
    let m = parent_to_canvas(app, id);
    let fps = anim.setup.fps;
    let (f0, f1) = (
        fps.frame_at(tr.keys[0].t),
        fps.frame_at(tr.keys[tr.keys.len() - 1].t),
    );
    let step = ((f1 - f0) / MAX_DOTS).max(1);
    let ink = Color32::from_rgb(120, 190, 255);
    let mut pts = Vec::new();
    let mut f = f0;
    while f <= f1 {
        if let Some(v) = tr.value_at(fps.frame_time(f)) {
            pts.push(screen(xf, &m, v[0], v[1]));
        }
        f += step;
    }
    painter.add(egui::Shape::line(
        pts.clone(),
        Stroke::new(1.0, Color32::from_black_alpha(120)),
    ));
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(1.0, ink)));
    for p in &pts {
        painter.circle_filled(*p, 1.5, ink);
    }
    let last = tr.keys.len() - 1;
    for (i, k) in tr.keys.iter().enumerate() {
        let at = screen(xf, &m, k.v[0], k.v[1]);
        for (side, tan, shown) in [
            (MotionGrab::In, k.tan_in, i > 0),
            (MotionGrab::Out, k.tan_out, i < last),
        ] {
            if !shown || tan == [0.0; 2] {
                continue;
            }
            let _ = side;
            let h = screen(xf, &m, k.v[0] + tan[0], k.v[1] + tan[1]);
            painter.line_segment([at, h], Stroke::new(1.0, ink));
            painter.circle_filled(h, 3.5, Color32::WHITE);
            painter.circle_stroke(h, 3.5, Stroke::new(1.0, ink));
        }
        let r = egui::Rect::from_center_size(at, egui::vec2(8.0, 8.0));
        let on = k.t == app.anim.time;
        painter.rect_filled(r, 1.0, if on { ink } else { Color32::WHITE });
        painter.rect_stroke(r, 1.0, Stroke::new(1.0, ink), egui::StrokeKind::Inside);
    }
}

/// What on the path is under screen point `at`: handles first, then keys.
pub fn motion_grab_at(app: &Ui, xf: Xf, at: Pos2) -> Option<(LayerId, usize, MotionGrab)> {
    let id = path_layer(app)?;
    let tr = app.doc.anim().track(id, Prop::Position)?;
    let m = parent_to_canvas(app, id);
    let last = tr.keys.len() - 1;
    let mut best: Option<(f32, usize, MotionGrab)> = None;
    let mut take = |d: f32, i: usize, g: MotionGrab| {
        if d <= GRAB && best.is_none_or(|(b, _, _)| d < b) {
            best = Some((d, i, g));
        }
    };
    for (i, k) in tr.keys.iter().enumerate() {
        for (g, tan, shown) in [
            (MotionGrab::In, k.tan_in, i > 0),
            (MotionGrab::Out, k.tan_out, i < last),
        ] {
            if shown && tan != [0.0; 2] {
                let h = screen(xf, &m, k.v[0] + tan[0], k.v[1] + tan[1]);
                take(h.distance(at) - 1.0, i, g);
            }
        }
        take(
            screen(xf, &m, k.v[0], k.v[1]).distance(at),
            i,
            MotionGrab::Key,
        );
    }
    best.map(|(_, i, g)| (id, i, g))
}

/// The animation with key `i` of the layer's position moved, or one of its handles set to
/// `to` (parent space). `split`: the opposite handle stays as it is.
pub fn moved_path(
    base: &AnimData,
    layer: LayerId,
    i: usize,
    grab: MotionGrab,
    to: (f64, f64),
    from: (f64, f64),
    split: bool,
) -> AnimData {
    let mut data = base.clone();
    if data.track(layer, Prop::Position).is_none() {
        return data;
    }
    let Some(tr) = data.track_mut(layer, Prop::Position) else {
        return data;
    };
    let last = tr.keys.len().saturating_sub(1);
    let Some(k) = tr.keys.get_mut(i) else {
        return data;
    };
    match grab {
        MotionGrab::Key if !split => {
            k.v[0] += to.0 - from.0;
            k.v[1] += to.1 - from.1;
        }
        // Alt+drag on a key pulls handles out of it.
        MotionGrab::Key | MotionGrab::Out => {
            let tan = [to.0 - k.v[0], to.1 - k.v[1]];
            if i < last {
                k.tan_out = tan;
            }
            if (!split || grab == MotionGrab::Key) && i > 0 {
                k.tan_in = [-tan[0], -tan[1]];
            }
        }
        MotionGrab::In => {
            let tan = [to.0 - k.v[0], to.1 - k.v[1]];
            k.tan_in = tan;
            if !split && i < last {
                k.tan_out = [-tan[0], -tan[1]];
            }
        }
    }
    data
}

/// Handles the pointer on the motion path. Returns true while it owns the pointer.
pub fn motion_path_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    use egui::PointerButton::Primary;
    let alt = ui.input(|i| i.modifiers.alt);
    if let Some(d) = app.anim.path_drag.clone() {
        let to_parent = |p: Pos2| {
            let c = xf.to_doc(p);
            let inv = parent_to_canvas(app, d.layer)
                .inverse()
                .unwrap_or(Transform::IDENTITY);
            let q = inv.apply(c);
            (q.0 as f64, q.1 as f64)
        };
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let to = to_parent(pos);
            let data = moved_path(&d.base, d.layer, d.key, d.grab, to, d.from, alt);
            if &data != app.doc.anim() {
                app.doc.set_anim(Arc::new(data));
                app.anim_force_pose();
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            let done = (*app.doc.anim_arc()).clone();
            app.doc.set_anim(d.base.clone());
            app.anim.path_drag = None;
            app.anim_commit(
                if d.grab == MotionGrab::Key && !alt {
                    "Move key on the motion path"
                } else {
                    "Motion path handle"
                },
                done,
            );
        }
        return true;
    }
    if !response.drag_started_by(Primary) {
        return false;
    }
    let Some(press) = ui.input(|i| i.pointer.press_origin()) else {
        return false;
    };
    let Some((layer, key, grab)) = motion_grab_at(app, xf, press) else {
        return false;
    };
    let c = xf.to_doc(press);
    let inv = parent_to_canvas(app, layer)
        .inverse()
        .unwrap_or(Transform::IDENTITY);
    let q = inv.apply(c);
    app.anim.path_drag = Some(MotionDrag {
        layer,
        key,
        grab,
        base: app.doc.anim_arc(),
        from: (q.0 as f64, q.1 as f64),
    });
    true
}
