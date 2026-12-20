//! Posing: setting every animated field of a document to its value at a time.
//!
//! `pose` is the one function that turns tracks into plain fields; `document_at` is a posed
//! copy for renderers and exports. Shape and text layers whose look is animated need their
//! pixels drawn again, which the document cannot do itself (no vector or font code in this
//! crate): the program gives it an `AnimPainter` (like the sharp painter of `sharp.rs`).
//! Posing allocates nothing unless a shape or text layer has to be drawn again, and writes only
//! fields whose value changes, so an unchanged layer keeps its revision-keyed caches.

use std::sync::Arc;

use crate::document::Document;
use crate::layer::LayerId;

use super::prop::{self, Prop};
use super::time::Time;
use super::xform;

/// Draws the pixels of shape and text layers again after their look was set by `pose`.
pub trait AnimPainter: Send + Sync + std::fmt::Debug {
    fn repaint(&self, doc: &mut Document, layers: &[LayerId]);

    /// Draws the masks of layers with an animated mask (`Layer::mask_shape`) again.
    fn repaint_masks(&self, _doc: &mut Document, _layers: &[LayerId]) {}
}

/// What one pose changed.
#[derive(Debug, Default, Clone)]
pub struct PoseReport {
    /// Fields written (a layer counts once per property).
    pub writes: usize,
    /// Layers whose pixels had to be drawn again (kept between calls to avoid allocating).
    pub repainted: Vec<LayerId>,
    /// Layers whose animated mask had to be drawn again.
    pub remasked: Vec<LayerId>,
    /// Room for the shape of a shape track (kept between calls).
    shape: Vec<crate::vector::SubPath>,
    /// Room for the symbol instances (kept between calls).
    clips: Vec<(LayerId, u32)>,
    /// Transforms of clip copies still to write: copy and its channels.
    clip_xf: Vec<(LayerId, super::XfParts)>,
    /// Room for the sub-frame placements of a motion-blurred layer (kept between calls).
    subs: Vec<crate::space3d::Pose3>,
    /// Room for the effects that move by themselves (kept between calls).
    clocked: Vec<LayerId>,
    /// Values of the expressions at this pose (kept between calls).
    pub expr: super::expr::Scratch,
    /// Expression values at the motion-blur sub-frames (kept between calls).
    sub_expr: super::expr::Frames,
    /// Expression values inside symbol instances, one per level of nesting (kept between calls).
    clip_expr: Vec<super::expr::ClipScratch>,
}

impl Document {
    /// Gives the document the painter of animated shapes and text (`None`: such layers keep the
    /// pixels they have).
    pub fn set_anim_painter(&mut self, painter: Option<Arc<dyn AnimPainter>>) {
        self.anim_painter = painter;
    }

    pub fn has_anim_painter(&self) -> bool {
        self.anim_painter.is_some()
    }
}

/// Installs a painter (convenience for `Document::set_anim_painter`).
pub fn install_painter(doc: &mut Document, painter: Arc<dyn AnimPainter>) {
    doc.set_anim_painter(Some(painter));
}

/// Sets every animated field of `doc` to its value at `t`.
pub fn pose(doc: &mut Document, t: Time) -> PoseReport {
    let mut report = PoseReport::default();
    pose_into(doc, t, &mut report);
    report
}

/// `pose` with a report kept by the caller (no allocation once its list has room).
pub fn pose_into(doc: &mut Document, t: Time, report: &mut PoseReport) {
    report.writes = 0;
    report.repainted.clear();
    report.remasked.clear();
    report.clip_xf.clear();
    // Effects that move by themselves (clouds, rays, particles ...) get the layer's own time,
    // also in a document without keys.
    write_clocks(doc, t, report);
    if doc.anim.is_empty() {
        return;
    }
    // Sub-frames at the end: they read the transforms and 3D values written below.
    pose_body(doc, t, report);
    pose_subs(doc, t, report);
}

fn pose_body(doc: &mut Document, t: Time, report: &mut PoseReport) {
    let anim = doc.anim.clone();
    let timed = anim.has_time_maps();
    // The time a layer's tracks are read at: its own clock (`clip.rs`), or `t`.
    let at = |doc: &Document, layer: LayerId| {
        if timed {
            super::clip::local_time(doc, &anim, layer, t)
        } else {
            t
        }
    };
    // Expressions first, in dependency order: their values replace the keyed ones below.
    let exprs = anim.has_expressions();
    if exprs {
        super::expr::stage(doc, &anim, t, &mut report.expr);
    } else {
        report.expr.clear();
    }
    // Shapes first (a morph draws the paths the trim, stroke and fill then use).
    for track in anim.shape_tracks() {
        let lt = at(doc, track.layer);
        if !track.enabled || !track.eval_into(lt, &mut report.shape) {
            continue;
        }
        if write_shape(doc, track.layer, track.target, &report.shape) {
            report.writes += 1;
            let list = match track.target {
                super::ShapeTarget::Path => &mut report.repainted,
                super::ShapeTarget::Mask => &mut report.remasked,
            };
            if list.last() != Some(&track.layer) {
                list.push(track.layer);
            }
        }
    }
    // Looks first: a shape drawn again may get a new origin, which the transform must follow.
    for track in anim.tracks() {
        if !track.enabled || track.prop.is_transform() {
            continue;
        }
        let from_expr = if exprs && track.expression.is_some() {
            report.expr.value_of(track.layer, track.prop)
        } else {
            None
        };
        let Some(v) = from_expr.or_else(|| track.value_at(at(doc, track.layer))) else {
            continue;
        };
        if prop::write(doc, track.layer, track.prop, v) {
            report.writes += 1;
            if track.prop.needs_repaint() && report.repainted.last() != Some(&track.layer) {
                report.repainted.push(track.layer);
            }
            if track.prop.needs_mask() && report.remasked.last() != Some(&track.layer) {
                report.remasked.push(track.layer);
            }
        }
    }
    // Frame layers: exactly the exposed cel shows.
    for (frame, sheet) in anim.cel_sheets() {
        let lt = at(doc, frame);
        let shown = sheet.exposed_at(lt);
        report.writes += show_only(doc, frame, |c, _| Some(c) == shown);
    }
    // Symbol instances play their master's animation at their own time.
    if !doc.symbols().is_empty() {
        pose_clips(doc, &anim, t, report);
    }
    // A layer can have come up twice (a morph and a look track): once is enough. Checking only
    // the last entry while collecting keeps this linear.
    report.repainted.sort_unstable();
    report.repainted.dedup();
    report.remasked.sort_unstable();
    report.remasked.dedup();
    if !report.repainted.is_empty()
        && let Some(p) = doc.anim_painter.clone()
    {
        p.repaint(doc, &report.repainted);
    }
    if !report.remasked.is_empty()
        && let Some(p) = doc.anim_painter.clone()
    {
        p.repaint_masks(doc, &report.remasked);
    }
    // Then the transforms, from the channels that are not animated and the tracks that are.
    for (layer, base) in anim.xf_bases() {
        if doc.layer(layer).is_none() {
            continue;
        }
        let lt = at(doc, layer);
        let mut parts = xf_parts_at(&anim, layer, base, lt);
        if exprs {
            expr_channels(&anim, layer, lt, &mut parts, |l, p| {
                report.expr.value_of(l, p)
            });
        }
        if write_transform(doc, layer, parts) {
            report.writes += 1;
        }
    }
    for i in 0..report.clip_xf.len() {
        let (copy, parts) = report.clip_xf[i];
        if write_transform(doc, copy, parts) {
            report.writes += 1;
        }
    }
    // Rigs last: inverse kinematics reads the bones' places, puppets their pins and bones.
    if doc.has_rigs() {
        report.writes += doc.resolve_rigs();
    }
}

/// Puts the transform channels that expressions computed (`value`) into `parts`.
fn expr_channels(
    anim: &super::AnimData,
    layer: LayerId,
    t: Time,
    parts: &mut super::XfParts,
    value: impl Fn(LayerId, Prop) -> Option<super::Value>,
) {
    for track in anim.layer_tracks(layer) {
        if !track.enabled || !track.prop.is_transform() || track.expression.is_none() {
            continue;
        }
        let Some(v) = value(layer, track.prop) else {
            continue;
        };
        match track.prop {
            Prop::Anchor => parts.anchor = [v[0], v[1]],
            Prop::Position => parts.position = [v[0], v[1]],
            Prop::Scale => parts.scale = [v[0], v[1]],
            Prop::Rotation => {
                parts.rotation = v[0];
                if anim.orients(layer) {
                    parts.rotation += orient_angle(anim, layer, t);
                }
            }
            Prop::Skew => parts.skew = v[0],
            _ => {}
        }
    }
}

/// Writes the sub-frame placements (`LayerSpace::subs`) of every motion-blurred layer and of
/// cameras while the comp's motion blur is on, and clears them while it is off. Allocates only
/// when a layer's list grows.
fn pose_subs(doc: &mut Document, t: Time, report: &mut PoseReport) {
    let anim = doc.anim.clone();
    let blur = anim.setup.motion_blur.cleaned();
    let frame = anim.setup.fps.frame_len() as f64;
    let timed = anim.has_time_maps();
    // The sub-frame times, and the expressions of blurred layers and cameras (and what they
    // read) worked out at each of them.
    let mut times = [t; crate::space3d::MAX_BLUR_SAMPLES];
    let mut count = 0;
    for off in blur.offsets().take(times.len()) {
        times[count] = Time(t.0.saturating_add((off * frame).round() as i64));
        count += 1;
    }
    let mut sub = std::mem::take(&mut report.sub_expr);
    let exprs = blur.on
        && report.expr.plan().is_some_and(|plan| {
            sub.prepare(plan, count, |it| {
                (it.prop.is_transform() || matches!(it.prop, Prop::Space(_)))
                    && doc
                        .layer(it.layer)
                        .and_then(|l| l.space.as_deref())
                        .is_some_and(|s| s.motion_blur || s.camera.is_some())
            })
        });
    if exprs {
        for (k, &tk) in times[..count].iter().enumerate() {
            sub.stage_slot(doc, &anim, k, tk);
        }
    }
    for i in 0..doc.layer_slots().len() {
        let Some(l) = doc.layer_slots()[i].as_ref() else {
            continue;
        };
        let Some(space) = l.space.as_deref() else {
            continue;
        };
        let id = l.id;
        let wanted = blur.on && (space.motion_blur || space.camera.is_some());
        if !wanted {
            if !space.subs.is_empty()
                && let Some(s) = doc.layer_mut(id).and_then(|l| l.space.as_mut())
            {
                s.subs.clear();
            }
            continue;
        }
        let main = space.pose(l.transform);
        report.subs.clear();
        for (k, &tk) in times[..count].iter().enumerate() {
            let lt = if timed {
                super::clip::local_time(doc, &anim, id, tk)
            } else {
                tk
            };
            let value = |l: LayerId, p: Prop| {
                if exprs { sub.value_of(k, l, p) } else { None }
            };
            let mut p = main;
            if let Some(base) = anim.xf_base(id) {
                let mut parts = xf_parts_at(&anim, id, base, lt);
                if exprs {
                    expr_channels(&anim, id, lt, &mut parts, value);
                }
                p.transform = xform::layer_transform(doc, id, parts.compose());
            }
            for track in anim.layer_tracks(id) {
                let Prop::Space(f) = track.prop else { continue };
                if !track.enabled {
                    continue;
                }
                let from_expr = if track.expression.is_some() {
                    value(id, track.prop)
                } else {
                    None
                };
                if let Some(v) = from_expr.or_else(|| track.value_at(lt)) {
                    crate::space3d::LayerSpace::set_in_pose(&mut p, f, v);
                }
            }
            report.subs.push(p);
        }
        if space.subs != report.subs
            && let Some(s) = doc.layer_mut(id).and_then(|l| l.space.as_mut())
        {
            std::mem::swap(&mut s.subs, &mut report.subs);
            report.writes += 1;
        }
    }
    report.sub_expr = sub;
}

/// Writes the time into every effect that moves by itself: the layer's own time (its clock and
/// those of its groups, `clip.rs`), or `t`.
fn write_clocks(doc: &mut Document, t: Time, report: &mut PoseReport) {
    let mut ids = std::mem::take(&mut report.clocked);
    doc.clock_filters(&mut ids);
    if !ids.is_empty() {
        let anim = doc.anim.clone();
        let timed = anim.has_time_maps();
        for &id in &ids {
            let lt = if timed {
                super::clip::local_time(doc, &anim, id, t)
            } else {
                t
            };
            if doc.set_filter_clock(id, lt.seconds() as f32) {
                report.writes += 1;
            }
        }
    }
    report.clocked = ids;
}

/// Sets layer `layer`'s transform from channel values; true when it changed.
fn write_transform(doc: &mut Document, layer: LayerId, parts: super::XfParts) -> bool {
    let lt = xform::layer_transform(doc, layer, parts.compose());
    if doc.layer(layer).is_some_and(|l| l.transform != lt)
        && let Some(l) = doc.layer_mut(layer)
    {
        l.transform = lt;
        return true;
    }
    false
}

/// Shows the children of `group` for which `want(child, index)` is true and hides the others;
/// returns how many changed. No allocation.
fn show_only(doc: &mut Document, group: LayerId, want: impl Fn(LayerId, usize) -> bool) -> usize {
    let mut n = 0;
    let count = doc.layer(group).map_or(0, |l| l.children.len());
    for k in 0..count {
        let Some(c) = doc.layer(group).and_then(|l| l.children.get(k).copied()) else {
            break;
        };
        let w = want(c, k);
        if doc.layer(c).is_some_and(|l| l.visible != w)
            && let Some(l) = doc.layer_mut(c)
        {
            l.visible = w;
            n += 1;
        }
    }
    n
}

/// Poses the copies inside every symbol instance from the tracks of the master's layers, at
/// the instance's own time (see `clip.rs`).
fn pose_clips(doc: &mut Document, anim: &super::AnimData, t: Time, report: &mut PoseReport) {
    let mut clips = std::mem::take(&mut report.clips);
    doc.instance_pairs(&mut clips);
    // One expression context per level of nesting (an instance inside a master is a clip of
    // its own, on its own clock).
    let mut ctxs = std::mem::take(&mut report.clip_expr);
    if ctxs.len() < super::clip::MAX_CLIP_DEPTH + 1 {
        ctxs.resize_with(super::clip::MAX_CLIP_DEPTH + 1, Default::default);
    }
    for &(inst, sym) in &clips {
        let Some(master) = doc.symbol_master(sym) else {
            continue;
        };
        if master == inst {
            continue;
        }
        let lt = super::clip::local_time(doc, anim, inst, t);
        super::expr::stage_clip(doc, anim, inst, master, lt, t, &report.expr, &mut ctxs[0]);
        pose_copies(doc, anim, inst, master, lt, (1, 1), report, &mut ctxs, t);
    }
    report.clip_expr = ctxs;
    report.clips = clips;
}

/// Poses the children of copy group `copy` from the children of `src` (matched by position) at
/// local time `t`, and their children in turn. `ctxs[nest - 1]` holds the expression values of
/// this clip; `t_doc` is the document's time.
#[allow(clippy::too_many_arguments)]
fn pose_copies(
    doc: &mut Document,
    anim: &super::AnimData,
    copy: LayerId,
    src: LayerId,
    t: Time,
    (depth, nest): (usize, usize),
    report: &mut PoseReport,
    ctxs: &mut [super::expr::ClipScratch],
    t_doc: Time,
) {
    if depth > super::clip::MAX_TREE_DEPTH {
        return;
    }
    let n = match (doc.layer(copy), doc.layer(src)) {
        (Some(a), Some(b)) => a.children.len().min(b.children.len()),
        _ => return,
    };
    let len = anim.setup.duration;
    for k in 0..n {
        let (Some(c), Some(m)) = (
            doc.layer(copy).and_then(|l| l.children.get(k).copied()),
            doc.layer(src).and_then(|l| l.children.get(k).copied()),
        ) else {
            break;
        };
        let map = anim.time_map(c).or_else(|| anim.time_map(m));
        let tc = map.map_or(t, |mp| mp.local(t, len));
        let ctx = ctxs.get(nest - 1).filter(|c| c.is_active());
        pose_copy(doc, anim, c, m, tc, report, ctx);
        // A symbol instance inside the master plays its own symbol (nested clips).
        let (next, nested) = match doc.instance_symbol(m).and_then(|s| doc.symbol_master(s)) {
            Some(sm) => (sm, true),
            None => (m, false),
        };
        if nested && nest >= super::clip::MAX_CLIP_DEPTH {
            continue;
        }
        if doc
            .layer(c)
            .is_some_and(|l| l.kind == crate::layer::LayerKind::Group)
        {
            if nested && let Some(slot) = ctxs.get_mut(nest) {
                super::expr::stage_clip(doc, anim, c, next, tc, t_doc, &report.expr, slot);
            }
            pose_copies(
                doc,
                anim,
                c,
                next,
                tc,
                (depth + 1, nest + usize::from(nested)),
                report,
                ctxs,
                t_doc,
            );
        }
    }
}

/// Poses copy `c` from the animation of master layer `m` at local time `t` (looks, shapes and
/// cels now; the transform is noted for after the repaint). `ctx`: the expression values of the
/// clip.
fn pose_copy(
    doc: &mut Document,
    anim: &super::AnimData,
    c: LayerId,
    m: LayerId,
    t: Time,
    report: &mut PoseReport,
    ctx: Option<&super::expr::ClipScratch>,
) {
    let from_expr = |track: &super::Track| match ctx {
        Some(x) if track.expression.is_some() => x.value_of(m, track.prop),
        _ => None,
    };
    for track in anim.shape_tracks_of(m) {
        if !track.enabled || !track.eval_into(t, &mut report.shape) {
            continue;
        }
        if write_shape(doc, c, track.target, &report.shape) {
            report.writes += 1;
            let list = match track.target {
                super::ShapeTarget::Path => &mut report.repainted,
                super::ShapeTarget::Mask => &mut report.remasked,
            };
            if list.last() != Some(&c) {
                list.push(c);
            }
        }
    }
    for track in anim.layer_tracks(m) {
        if !track.enabled || track.prop.is_transform() || !prop::applies(doc, c, track.prop) {
            continue;
        }
        let Some(v) = from_expr(track).or_else(|| track.value_at(t)) else {
            continue;
        };
        if prop::write(doc, c, track.prop, v) {
            report.writes += 1;
            if track.prop.needs_repaint() && report.repainted.last() != Some(&c) {
                report.repainted.push(c);
            }
            if track.prop.needs_mask() && report.remasked.last() != Some(&c) {
                report.remasked.push(c);
            }
        }
    }
    if let Some(sheet) = anim.cel_sheet(m) {
        let shown = sheet.exposed_at(t);
        let index = shown.and_then(|s| {
            doc.layer(m)
                .and_then(|l| l.children.iter().position(|&x| x == s))
        });
        report.writes += show_only(doc, c, |_, k| Some(k) == index);
    }
    if anim.has_transform(m)
        && let Some(base) = anim.xf_base(m)
    {
        let mut parts = xf_parts_at(anim, m, base, t);
        if let Some(x) = ctx {
            expr_channels(anim, m, t, &mut parts, |l, p| x.value_of(l, p));
        }
        report.clip_xf.push((c, parts));
    }
}

/// Draws layers again through the document's painter: the pixels of `repaint` (shapes, text)
/// and the masks of `remask` (animated masks). For live edits made outside a pose.
pub fn redraw(doc: &mut Document, repaint: &[LayerId], remask: &[LayerId]) {
    let Some(p) = doc.anim_painter.clone() else {
        return;
    };
    if !repaint.is_empty() {
        p.repaint(doc, repaint);
    }
    if !remask.is_empty() {
        p.repaint_masks(doc, remask);
    }
}

/// Writes the shape of a shape track; true when the document changed.
fn write_shape(
    doc: &mut Document,
    layer: LayerId,
    target: super::ShapeTarget,
    paths: &[crate::vector::SubPath],
) -> bool {
    match target {
        super::ShapeTarget::Path => {
            let Some(v) = doc.vector(layer) else {
                return false;
            };
            if v.paths == paths {
                return false;
            }
            let mut v = v.clone();
            v.paths.clear();
            v.paths.extend_from_slice(paths);
            doc.replace_vector(layer, Some(v)).is_ok()
        }
        super::ShapeTarget::Mask => {
            let Some(m) = doc.layer(layer).and_then(|l| l.mask_shape.as_ref()) else {
                return false;
            };
            if m.paths == paths {
                return false;
            }
            if let Some(m) = doc.layer_mut(layer).and_then(|l| l.mask_shape.as_mut()) {
                m.paths.clear();
                m.paths.extend_from_slice(paths);
            }
            true
        }
    }
}

/// The transform channels of a layer whose still channels are `base`, at `t`: the animated
/// channels' values, and for a layer with auto-orient the rotation turned by the direction of
/// its motion path.
pub fn xf_parts_at(
    data: &super::AnimData,
    layer: LayerId,
    base: super::XfParts,
    t: Time,
) -> super::XfParts {
    let mut parts = base;
    for track in data.layer_tracks(layer) {
        if !track.enabled || !track.prop.is_transform() {
            continue;
        }
        let Some(v) = track.value_at(t) else { continue };
        match track.prop {
            Prop::Anchor => parts.anchor = [v[0], v[1]],
            Prop::Position => parts.position = [v[0], v[1]],
            Prop::Scale => parts.scale = [v[0], v[1]],
            Prop::Rotation => parts.rotation = v[0],
            Prop::Skew => parts.skew = v[0],
            _ => {}
        }
    }
    if data.orients(layer) {
        parts.rotation += orient_angle(data, layer, t);
    }
    parts
}

/// The direction (degrees, clockwise on screen) a layer with auto-orient travels along its
/// motion path at `t`: measured over a millisecond, or over longer spans where it stands
/// still; 0 when it never moves.
pub fn orient_angle(data: &super::AnimData, layer: LayerId, t: Time) -> f64 {
    let Some(track) = data.track(layer, Prop::Position) else {
        return 0.0;
    };
    if !track.enabled || track.keys.len() < 2 {
        return 0.0;
    }
    let at = |s: f64| track.value_at(Time(t.0 + (s * super::FLICKS as f64) as i64));
    for h in [1e-3, 1e-2, 0.1, 0.5, 2.0] {
        // Ahead first, then behind: the direction of travel at the start and at the end.
        for (a, b) in [(-h, h), (0.0, h), (-h, 0.0)] {
            if let (Some(p), Some(q)) = (at(a), at(b)) {
                let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                if dx.hypot(dy) > 1e-9 {
                    return dy.atan2(dx).to_degrees();
                }
            }
        }
    }
    0.0
}

/// A copy of `doc` posed at `t`: what renderers and exports draw. The copy shares pixel tiles
/// and the animation with `doc`, so it is cheap.
pub fn document_at(doc: &Document, t: Time) -> Document {
    let mut d = doc.clone();
    pose(&mut d, t);
    d
}
