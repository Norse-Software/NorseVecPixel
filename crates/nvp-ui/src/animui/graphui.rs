//! The graph editor of the Pro timeline: the value curves of animated properties (one per
//! number) or their speed, keys that can be picked (click, Shift+click, a box), moved in time
//! (whole frames, snapping to the playhead and other keys) and in value, bezier handles that
//! shape the ease, named eases from the library, and copy and paste of keys.
//!
//! The curves come from `nvp_core::anim::graph` (pure and tested there). A drag changes the
//! animation live and is recorded as one undo step when the pointer is let go.

use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use nvp_core::anim::graph::{self, GraphView, Side};
use nvp_core::anim::{AnimData, EASE_LIBRARY, Prop, Time, Track};
use nvp_core::{Document, LayerId};

use crate::app::Ui;
use crate::theme;

/// What the graph shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphMode {
    /// The values of the properties over time.
    #[default]
    Value,
    /// How fast they change.
    Speed,
}

/// A key or a handle in the graph that a press landed on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    /// A key: layer, property, time, which number.
    Key(LayerId, Prop, Time, usize),
    /// A handle of segment `seg` (starting at key `seg`).
    Handle(LayerId, Prop, usize, Side),
}

/// A drag in the graph editor.
#[derive(Clone, Debug)]
pub struct GraphDrag {
    /// The animation when the drag started (the live changes are made from it).
    base: Arc<AnimData>,
    grab: Option<Grab>,
    from: Pos2,
    /// The view when the drag started (so the graph does not rescale under the pointer).
    view: GraphView,
}

/// Most tracks the graph shows at once.
pub const MAX_GRAPH_TRACKS: usize = 8;
/// Reach of a key or handle under the pointer, in points.
const GRAB: f32 = 7.0;
/// Samples of an expression's curve across the graph.
pub const EXPR_SAMPLES: usize = 240;

/// Colours of the numbers of a value (x, y, z, w).
const DIM_COLOURS: [Color32; 4] = [
    Color32::from_rgb(232, 92, 92),
    Color32::from_rgb(96, 196, 110),
    Color32::from_rgb(96, 140, 236),
    Color32::from_rgb(226, 196, 80),
];

/// The tracks the graph shows: those of the selected keys, else the animated properties of
/// the selected layers (visibility is no curve).
pub fn graph_tracks(app: &mut Ui) -> Vec<(LayerId, Prop)> {
    let mut out: Vec<(LayerId, Prop)> = Vec::new();
    for &(l, p, _) in &app.anim.keys_sel {
        if !out.contains(&(l, p)) {
            out.push((l, p));
        }
    }
    if out.is_empty() {
        let sel = app.selection();
        let anim = app.doc.anim();
        for id in sel {
            for tr in anim.layer_tracks(id) {
                if tr.prop != Prop::Visible {
                    out.push((id, tr.prop));
                }
            }
        }
    }
    out.retain(|&(l, p)| app.doc.anim().track(l, p).is_some() && p != Prop::Visible);
    out.truncate(MAX_GRAPH_TRACKS);
    out
}

/// The numbers of a track the value graph draws (a colour has four, all shown).
fn dims_shown(p: Prop) -> usize {
    p.dims()
}

/// Samples of the curve the expression of `layer`'s `prop` makes (what the pose shows): number
/// `dim` of its value, or its speed, at `n` times over `t0..t1` seconds, into `out` as
/// (seconds, value). False when it has no working expression. The samples are kept with the
/// animation, so this costs little every frame.
#[allow(clippy::too_many_arguments)]
pub fn expression_samples(
    doc: &Document,
    layer: LayerId,
    prop: Prop,
    mode: GraphMode,
    dim: usize,
    (t0, t1): (f64, f64),
    n: usize,
    out: &mut Vec<(f64, f64)>,
) -> bool {
    out.clear();
    let anim = doc.anim();
    if !anim
        .track(layer, prop)
        .is_some_and(|t| t.enabled && t.has_active_expression())
    {
        return false;
    }
    let Some(curve) = anim.expr_curve(doc, layer, prop, t0, t1, n) else {
        return false;
    };
    match mode {
        GraphMode::Value => out.extend(curve.iter().map(|&(t, v)| (t, v[dim.min(3)]))),
        GraphMode::Speed => {
            // Speed between neighbouring samples (the samples are a frame or so apart).
            let dims = prop.dims();
            let len = curve.len();
            for i in 0..len {
                let (a, b) = (curve[i.saturating_sub(1)], curve[(i + 1).min(len - 1)]);
                let dt = b.0 - a.0;
                let d: f64 = (0..dims)
                    .map(|k| (b.1[k] - a.1[k]).powi(2))
                    .sum::<f64>()
                    .sqrt();
                out.push((curve[i].0, if dt > 0.0 { d / dt } else { 0.0 }));
            }
        }
    }
    true
}

/// The view that fits the keyed curves of the tracks over the timeline.
#[cfg(test)]
pub fn fit_view(
    anim: &AnimData,
    tracks: &[(LayerId, Prop)],
    mode: GraphMode,
    rect: [f32; 4],
    buf: &mut Vec<(f64, f64)>,
) -> GraphView {
    fit_view_in(None, anim, tracks, mode, rect, buf)
}

/// `fit_view` that also fits the curves expressions make (`doc` given).
fn fit_view_in(
    doc: Option<&Document>,
    anim: &AnimData,
    tracks: &[(LayerId, Prop)],
    mode: GraphMode,
    rect: [f32; 4],
    buf: &mut Vec<(f64, f64)>,
) -> GraphView {
    let t1 = anim.setup.duration.seconds();
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(l, p) in tracks {
        let Some(tr) = anim.track(l, p) else { continue };
        if let Some(doc) = doc {
            let dims = if mode == GraphMode::Value {
                dims_shown(p)
            } else {
                1
            };
            for d in 0..dims {
                if expression_samples(doc, l, p, mode, d, (0.0, t1), EXPR_SAMPLES, buf) {
                    for &(_, v) in buf.iter() {
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
            }
        }
        match mode {
            GraphMode::Value => {
                for d in 0..dims_shown(p) {
                    graph::sample_value(tr, d, 0.0, t1, 160, buf);
                    for &(_, v) in buf.iter() {
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
            }
            GraphMode::Speed => {
                graph::sample_speed(tr, 0.0, t1, 160, buf);
                for &(_, v) in buf.iter() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        (lo, hi) = (0.0, 1.0);
    }
    if mode == GraphMode::Speed {
        lo = lo.min(0.0);
    }
    GraphView::fitted(rect, 0.0, t1, lo, hi)
}

fn secs(t: Time) -> f64 {
    t.seconds()
}

/// The screen point of a key's number `d` (value) or of its speed.
pub(super) fn key_point(view: &GraphView, tr: &Track, i: usize, d: usize, mode: GraphMode) -> Pos2 {
    let k = &tr.keys[i];
    let v = match mode {
        GraphMode::Value => k.v[d],
        GraphMode::Speed => graph::speed_at(tr, secs(k.t)),
    };
    let [x, y] = view.to_screen(secs(k.t), v);
    pos2(x, y)
}

/// The handle a segment shows, if the graph can show one for this track.
fn handle_at(tr: &Track, seg: usize, side: Side, mode: GraphMode) -> Option<(f64, f64)> {
    match mode {
        GraphMode::Value if tr.prop.dims() == 1 => graph::value_handle(tr, seg, side),
        GraphMode::Speed => graph::speed_handle(tr, seg, side),
        _ => None,
    }
}

/// What is under the pointer: handles of selected keys first, then keys.
pub fn grab_at(
    app: &Ui,
    view: &GraphView,
    tracks: &[(LayerId, Prop)],
    mode: GraphMode,
    at: Pos2,
) -> Option<Grab> {
    let anim = app.doc.anim();
    let mut best: Option<(f32, Grab)> = None;
    let mut take = |d: f32, g: Grab| {
        if d <= GRAB && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, g));
        }
    };
    for &(l, p) in tracks {
        let Some(tr) = anim.track(l, p) else { continue };
        for (i, k) in tr.keys.iter().enumerate() {
            if !app.anim.keys_sel.contains(&(l, p, k.t)) {
                continue;
            }
            for (seg, side) in [(i, Side::Out), (i.wrapping_sub(1), Side::In)] {
                if seg == usize::MAX {
                    continue;
                }
                if let Some((t, v)) = handle_at(tr, seg, side, mode) {
                    let [x, y] = view.to_screen(t, v);
                    take(pos2(x, y).distance(at) - 1.0, Grab::Handle(l, p, seg, side));
                }
            }
        }
    }
    for &(l, p) in tracks {
        let Some(tr) = anim.track(l, p) else { continue };
        let dims = if mode == GraphMode::Value {
            dims_shown(p)
        } else {
            1
        };
        for i in 0..tr.keys.len() {
            for d in 0..dims {
                let q = key_point(view, tr, i, d, mode);
                take(q.distance(at), Grab::Key(l, p, tr.keys[i].t, d));
            }
        }
    }
    best.map(|(_, g)| g)
}

/// The keys inside a screen box.
fn keys_in_box(
    anim: &AnimData,
    view: &GraphView,
    tracks: &[(LayerId, Prop)],
    mode: GraphMode,
    r: Rect,
) -> Vec<(LayerId, Prop, Time)> {
    let mut out = Vec::new();
    for &(l, p) in tracks {
        let Some(tr) = anim.track(l, p) else { continue };
        let dims = if mode == GraphMode::Value {
            dims_shown(p)
        } else {
            1
        };
        for i in 0..tr.keys.len() {
            if (0..dims).any(|d| r.contains(key_point(view, tr, i, d, mode))) {
                out.push((l, p, tr.keys[i].t));
            }
        }
    }
    out
}

/// The animation with the selected keys moved by `frames` and number `dim` raised by `dv`
/// (value graph only). A move in time that would land a key on another is left out.
pub fn moved_keys(
    base: &AnimData,
    sel: &[(LayerId, Prop, Time)],
    frames: i64,
    dim: usize,
    dv: f64,
) -> (AnimData, Vec<(LayerId, Prop, Time)>) {
    let mut data = base.clone();
    let fps = base.setup.fps;
    let last = base.setup.frame_count() - 1;
    let mut new_sel = Vec::new();
    let mut tracks: Vec<(LayerId, Prop)> = sel.iter().map(|k| (k.0, k.1)).collect();
    tracks.sort();
    tracks.dedup();
    for (l, p) in tracks {
        let Some(tr) = base.track(l, p) else { continue };
        let chosen = |t: Time| sel.contains(&(l, p, t));
        let mut keys = tr.keys.clone();
        // Whether the time move fits this track.
        let mut times: Vec<i64> = keys
            .iter()
            .map(|k| {
                let f = fps.frame_at(k.t);
                if chosen(k.t) { f + frames } else { f }
            })
            .collect();
        let fits = times.iter().all(|f| (0..=last).contains(f)) && {
            let mut s = times.clone();
            s.sort();
            s.windows(2).all(|w| w[0] != w[1])
        };
        if !fits {
            times = keys.iter().map(|k| fps.frame_at(k.t)).collect();
        }
        for (k, f) in keys.iter_mut().zip(&times) {
            if chosen(k.t) {
                if dim < p.dims() && dv != 0.0 {
                    k.v[dim] += dv;
                    k.v = p.clamp(k.v);
                }
                k.t = fps.frame_time(*f);
                new_sel.push((l, p, k.t));
            }
        }
        keys.sort_by_key(|k| k.t);
        let mut t2 = tr.clone();
        t2.keys = keys;
        data.put_track(t2);
    }
    (data, new_sel)
}

fn graph_toolbar(ui: &mut egui::Ui, app: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (m, name, tip) in [
            (
                GraphMode::Value,
                "Value",
                "Show the values of the properties over time",
            ),
            (
                GraphMode::Speed,
                "Speed",
                "Show how fast the properties change",
            ),
        ] {
            let r = ui.selectable_label(app.anim.graph_mode == m, name);
            if theme::named(r, &format!("{name} graph"))
                .on_hover_text(tip)
                .clicked()
            {
                app.anim.graph_mode = m;
            }
        }
        ui.separator();
        let mut picked: Option<&'static str> = None;
        let combo = egui::ComboBox::from_id_salt("graph_ease_library")
            .selected_text("Ease...")
            .width(140.0)
            .show_ui(ui, |ui| {
                let mut family = "";
                for e in EASE_LIBRARY {
                    if e.family != family {
                        family = e.family;
                        ui.label(
                            egui::RichText::new(family)
                                .small()
                                .color(theme::tokens().text_dim),
                        );
                    }
                    let r = ui.selectable_label(false, e.label);
                    if theme::named(r, e.label).clicked() {
                        picked = Some(e.id);
                    }
                }
            });
        theme::label_as(combo.response, "Ease library")
            .on_hover_text("Give the selected keys a named ease (spring, bounce, overshoot ...)");
        if let Some(id) = picked
            && let Err(e) = app.anim_apply_ease_id(id)
        {
            app.message = Some(e);
        }
        ui.separator();
        let r = ui.button("Copy keys");
        if theme::named(r, "Copy keys")
            .on_hover_text("Copy the selected keys (or the keys at the playhead)")
            .clicked()
        {
            let n = app.anim_copy_keys();
            app.message = Some(format!("Copied {n} key(s)"));
        }
        let r = ui.add_enabled(
            !app.anim.key_clip.is_empty(),
            egui::Button::new("Paste keys"),
        );
        if theme::named(r, "Paste keys")
            .on_hover_text("Paste the copied keys at the playhead on the selected layers")
            .clicked()
            && let Err(e) = app.anim_paste_keys(&[])
        {
            app.message = Some(e);
        }
        ui.separator();
        ui.label(
            egui::RichText::new("Shift+click adds keys, drag empty space to box-select")
                .small()
                .color(theme::tokens().text_dim),
        );
    });
}

/// The graph editor (the Pro "Graph" view of the bottom panel).
pub fn graph_editor(ui: &mut egui::Ui, app: &mut Ui) {
    graph_toolbar(ui, app);
    ui.add_space(theme::SPACE_XS);
    let tracks = graph_tracks(app);
    let avail = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(
        vec2(avail.x.max(80.0), avail.y.max(60.0)),
        Sense::click_and_drag(),
    );
    let resp = theme::label_as(resp, "Graph editor");
    let tok = theme::tokens();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, theme::RADIUS, tok.well);
    let mode = app.anim.graph_mode;
    if tracks.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Select an animated layer or keys to see their curves",
            egui::FontId::proportional(theme::TEXT_BODY),
            tok.text_dim,
        );
        return;
    }
    let inner = rect.shrink(10.0);
    let box_ = [inner.left(), inner.top(), inner.right(), inner.bottom()];
    let mut buf = Vec::new();
    let view = match &app.anim.graph_drag {
        Some(d) => GraphView {
            rect: box_,
            ..d.view
        },
        None => fit_view_in(
            Some(&app.doc),
            app.doc.anim(),
            &tracks,
            mode,
            box_,
            &mut buf,
        ),
    };
    // Grid: a line every second and the zero line.
    let grid = Stroke::new(1.0, tok.hairline);
    let mut s = 0.0;
    while s <= view.t1 {
        let [x, _] = view.to_screen(s, 0.0);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], grid);
        s += 1.0;
    }
    if view.v0 < 0.0 && view.v1 > 0.0 {
        let [_, y] = view.to_screen(0.0, 0.0);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], grid);
    }
    // Curves, keys and handles.
    let anim = app.doc.anim_arc();
    for &(l, p) in &tracks {
        let Some(tr) = anim.track(l, p) else { continue };
        let dims = if mode == GraphMode::Value {
            dims_shown(p)
        } else {
            1
        };
        for d in 0..dims {
            match mode {
                GraphMode::Value => graph::sample_value(tr, d, view.t0, view.t1, 240, &mut buf),
                GraphMode::Speed => graph::sample_speed(tr, view.t0, view.t1, 240, &mut buf),
            }
            let pts: Vec<Pos2> = buf
                .iter()
                .map(|&(t, v)| {
                    let [x, y] = view.to_screen(t, v);
                    pos2(x, y)
                })
                .collect();
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, DIM_COLOURS[d % 4])));
            // What the expression makes of it: dashed over the keyed curve.
            if expression_samples(
                &app.doc,
                l,
                p,
                mode,
                d,
                (view.t0, view.t1),
                EXPR_SAMPLES,
                &mut buf,
            ) {
                let pts: Vec<Pos2> = buf
                    .iter()
                    .map(|&(t, v)| {
                        let [x, y] = view.to_screen(t, v);
                        pos2(x, y)
                    })
                    .collect();
                painter.extend(egui::Shape::dashed_line(
                    &pts,
                    Stroke::new(1.5, DIM_COLOURS[d % 4].gamma_multiply(0.85)),
                    6.0,
                    4.0,
                ));
            }
        }
        for i in 0..tr.keys.len() {
            let chosen = app.anim.keys_sel.contains(&(l, p, tr.keys[i].t));
            for d in 0..dims {
                let q = key_point(&view, tr, i, d, mode);
                let r = Rect::from_center_size(q, vec2(7.0, 7.0));
                painter.rect_filled(r, 1.0, if chosen { tok.accent } else { tok.text });
            }
            if chosen {
                for (seg, side) in [(i, Side::Out), (i.wrapping_sub(1), Side::In)] {
                    if seg == usize::MAX {
                        continue;
                    }
                    let Some((t, v)) = handle_at(tr, seg, side, mode) else {
                        continue;
                    };
                    let [hx, hy] = view.to_screen(t, v);
                    let key_i = if side == Side::Out { seg } else { seg + 1 };
                    let from = key_point(&view, tr, key_i, 0, mode);
                    let h = pos2(hx, hy);
                    painter.line_segment([from, h], Stroke::new(1.0, tok.accent_2));
                    painter.circle_filled(h, 4.0, tok.accent_2);
                }
            }
        }
    }
    // The playhead.
    let [px, _] = view.to_screen(app.anim.time.seconds(), 0.0);
    painter.line_segment(
        [pos2(px, rect.top()), pos2(px, rect.bottom())],
        Stroke::new(1.0, tok.accent),
    );
    graph_input(ui, app, &resp, &view, &tracks, mode);
}

fn graph_input(
    ui: &egui::Ui,
    app: &mut Ui,
    resp: &egui::Response,
    view: &GraphView,
    tracks: &[(LayerId, Prop)],
    mode: GraphMode,
) {
    let shift = ui.input(|i| i.modifiers.shift);
    // The drag starts where the button went down, not where the pointer is once egui has seen
    // it move past its drag threshold (a fast drag would miss a key it started on).
    if resp.drag_started()
        && let Some(at) = ui
            .input(|i| i.pointer.press_origin())
            .or_else(|| resp.interact_pointer_pos())
    {
        let grab = grab_at(app, view, tracks, mode, at);
        if let Some(Grab::Key(l, p, t, _)) = grab
            && !app.anim.keys_sel.contains(&(l, p, t))
        {
            if !shift {
                app.anim.keys_sel.clear();
            }
            app.anim.keys_sel.push((l, p, t));
        }
        app.anim.graph_drag = Some(GraphDrag {
            base: app.doc.anim_arc(),
            grab,
            from: at,
            view: *view,
        });
    }
    if resp.clicked()
        && let Some(at) = resp.interact_pointer_pos()
    {
        match grab_at(app, view, tracks, mode, at) {
            Some(Grab::Key(l, p, t, _)) => {
                let k = (l, p, t);
                if shift {
                    if let Some(i) = app.anim.keys_sel.iter().position(|x| *x == k) {
                        app.anim.keys_sel.remove(i);
                    } else {
                        app.anim.keys_sel.push(k);
                    }
                } else {
                    app.anim.keys_sel = vec![k];
                }
            }
            Some(Grab::Handle(..)) => {}
            None => {
                if !shift {
                    app.anim.keys_sel.clear();
                }
                // A click also moves the playhead there.
                let (t, _) = view.from_screen([at.x, at.y]);
                app.anim_set_time(Time::from_seconds(t.max(0.0)));
            }
        }
    }
    let Some(drag) = app.anim.graph_drag.clone() else {
        return;
    };
    let now = resp.interact_pointer_pos().unwrap_or(drag.from);
    let (t_from, v_from) = drag.view.from_screen([drag.from.x, drag.from.y]);
    let (t_now, v_now) = drag.view.from_screen([now.x, now.y]);
    match drag.grab {
        Some(Grab::Key(l, p, t, d)) => {
            let fps = drag.base.setup.fps;
            // Snap the grabbed key to the playhead and other keys within a few points.
            let reach = (drag.view.t1 - drag.view.t0) * 6.0
                / f64::from((drag.view.rect[2] - drag.view.rect[0]).max(1.0));
            let mut targets = vec![app.anim.time.seconds()];
            for tr in drag.base.tracks() {
                targets.extend(tr.keys.iter().filter(|k| k.t != t).map(|k| k.t.seconds()));
            }
            let want = graph::snap_time(
                t.seconds() + (t_now - t_from),
                fps.as_f64(),
                &targets,
                reach,
            );
            let frames = fps.frame_at(Time::from_seconds(want)) - fps.frame_at(t);
            let dv = if mode == GraphMode::Value {
                v_now - v_from
            } else {
                0.0
            };
            let sel = app.anim.keys_sel.clone();
            let _ = (l, p);
            let (data, new_sel) = moved_keys(&drag.base, &sel, frames, d, dv);
            live(app, data);
            if resp.drag_stopped() {
                let done = (*app.doc.anim_arc()).clone();
                app.doc.set_anim(drag.base.clone());
                app.anim.graph_drag = None;
                app.anim_commit("Move keys", done);
                app.anim.keys_sel = new_sel;
            }
        }
        Some(Grab::Handle(l, p, seg, side)) => {
            let mut data = (*drag.base).clone();
            if let Some(tr) = data.track_mut(l, p) {
                let at = (t_now, v_now);
                match mode {
                    GraphMode::Value => {
                        graph::set_value_handle(tr, seg, side, at);
                    }
                    GraphMode::Speed => {
                        graph::set_speed_handle(tr, seg, side, at);
                    }
                }
            }
            live(app, data);
            if resp.drag_stopped() {
                let done = (*app.doc.anim_arc()).clone();
                app.doc.set_anim(drag.base.clone());
                app.anim.graph_drag = None;
                app.anim_commit("Ease handle", done);
            }
        }
        None => {
            // A box selection.
            let r = Rect::from_two_pos(drag.from, now);
            ui.painter().rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, theme::tokens().accent),
                egui::StrokeKind::Inside,
            );
            if resp.drag_stopped() {
                let found = keys_in_box(&drag.base, &drag.view, tracks, mode, r);
                if !shift {
                    app.anim.keys_sel.clear();
                }
                for k in found {
                    if !app.anim.keys_sel.contains(&k) {
                        app.anim.keys_sel.push(k);
                    }
                }
                app.anim.graph_drag = None;
            }
        }
    }
    if !resp.dragged() && !resp.drag_stopped() && !ui.input(|i| i.pointer.any_down()) {
        // The pointer was let go outside the graph: end the drag as if released.
        if let Some(d) = app.anim.graph_drag.take()
            && d.grab.is_some()
        {
            let done = (*app.doc.anim_arc()).clone();
            app.doc.set_anim(d.base.clone());
            app.anim_commit("Edit keys", done);
        }
    }
}

/// Shows a changed animation at once (no undo step: the drag records it at the end).
fn live(app: &mut Ui, data: AnimData) {
    if &data != app.doc.anim() {
        app.doc.set_anim(Arc::new(data));
        app.anim_force_pose();
    }
}
