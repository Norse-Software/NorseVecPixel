//! The diff-to-key router: turns edits of animated properties into keys at the playhead.
//!
//! It runs once after every new undo step (any tool, panel, menu or agent command), compares the
//! properties with what the pose put there and folds the keys into that same step. Undo and
//! redo are no new steps: they re-pose instead (`Ui::anim_after_history`).

use nvp_core::LayerId;
use nvp_core::anim::{AnimData, Key, Prop, ShapeTarget, Value, XfParts, prop, xform};

use super::{channel, differs, parts_at, set_channel};
use crate::app::Ui;

/// The transform channels the router can read back from a layer's transform (the anchor is a
/// choice of where the layer turns, not something a transform shows).
const READ_BACK: [Prop; 4] = [Prop::Position, Prop::Scale, Prop::Rotation, Prop::Skew];

impl Ui {
    /// Looks at the history: a new step that changed animated properties gets their keys.
    pub fn anim_settle_edits(&mut self) {
        if !self.has_document {
            return;
        }
        let here = (self.epoch, self.history.state_id());
        match self.anim.hist {
            Some(h) if h == here => return,
            Some((epoch, _)) if epoch == self.epoch => {}
            // First look at this history (start, another tab): nothing to compare with.
            _ => {
                self.anim.hist = Some(here);
                self.anim_pose();
                return;
            }
        }
        self.anim.hist = Some(here);
        // A transaction or a gesture still open records later; edits are judged then.
        if self.doc.anim().is_empty() && !self.anim.autokey {
            return;
        }
        if let Some(data) = self.anim_keys_for_edit() {
            self.anim_fold_into_last(data);
            self.anim.hist = Some((self.epoch, self.history.state_id()));
        }
        self.anim_force_pose();
    }

    /// The animation with keys for every animated property the last edit changed, or `None`
    /// when nothing needs a key.
    fn anim_keys_for_edit(&self) -> Option<AnimData> {
        let old = self.doc.anim_arc();
        let t0 = self.anim.time;
        // Every layer's keys are at its own time (its clocks, `clip.rs`).
        let at = |layer: LayerId| nvp_core::anim::local_time(&self.doc, &old, layer, t0);
        let mut data: Option<AnimData> = None;
        // Properties with a track.
        for tr in old.tracks() {
            // A property an expression drives is not keyed by edits (the next pose sets it).
            if tr.prop.is_transform() || !tr.enabled || tr.has_active_expression() {
                continue;
            }
            if !prop::applies(&self.doc, tr.layer, tr.prop) {
                continue;
            }
            let t = at(tr.layer);
            let (Some(want), Some(now)) =
                (tr.value_at(t), prop::read(&self.doc, tr.layer, tr.prop))
            else {
                continue;
            };
            if differs(tr.prop, &want, &now)
                && let Some(track) = edit(&mut data, &old).track_mut(tr.layer, tr.prop)
            {
                let key = without_modifiers(tr, t, now);
                track.put(Key::new(t, key), true);
            }
        }
        // Layers with animated transform channels.
        let bases: Vec<(LayerId, XfParts)> = old.xf_bases().collect();
        for (layer, base) in bases {
            // Bones turned by inverse kinematics are placed by it, not by keys.
            if self.doc.layer(layer).is_none() || self.doc.ik_driven(layer) {
                continue;
            }
            let t = at(layer);
            let want = parts_at(&old, layer, base, t);
            let Some(mut now) = xform::current_parts(&self.doc, layer, want.anchor) else {
                continue;
            };
            // Auto-orient turns the layer on top of its rotation channel.
            if old.orients(layer) {
                now.rotation -= nvp_core::anim::orient_angle(&old, layer, t);
            }
            let mut new_base = base;
            let mut base_changed = false;
            for p in READ_BACK {
                if old
                    .track(layer, p)
                    .is_some_and(|t| t.enabled && t.has_active_expression())
                {
                    continue;
                }
                let (a, b) = (channel(&want, p), channel(&now, p));
                if !differs(p, &a, &b) {
                    continue;
                }
                if old.track(layer, p).is_some() || self.anim.autokey {
                    let b = match old.track(layer, p) {
                        Some(tr) => without_modifiers(tr, t, b),
                        None => b,
                    };
                    if let Some(track) = edit(&mut data, &old).track_mut(layer, p) {
                        track.put(Key::new(t, b), true);
                    }
                } else {
                    set_channel(&mut new_base, p, b);
                    base_changed = true;
                }
            }
            if base_changed {
                edit(&mut data, &old).set_xf_base(layer, new_base);
            }
        }
        // Shapes whose outline morphs: an edited outline becomes a shape key.
        for tr in old.shape_tracks() {
            if !tr.enabled {
                continue;
            }
            let now: Option<Vec<nvp_core::SubPath>> = match tr.target {
                ShapeTarget::Path => self.doc.vector(tr.layer).map(|v| v.paths.clone()),
                ShapeTarget::Mask => self
                    .doc
                    .layer(tr.layer)
                    .and_then(|l| l.mask_shape.as_ref())
                    .map(|m| m.paths.clone()),
            };
            let Some(now) = now else { continue };
            let t = at(tr.layer);
            let mut want = Vec::new();
            if !tr.eval_into(t, &mut want) || want == now {
                continue;
            }
            if let Some(track) = edit(&mut data, &old).shape_track_mut(tr.layer, tr.target) {
                track.put(t, now);
            }
        }
        // Auto-key: properties and transforms that had no track.
        if self.anim.autokey {
            for &(layer, p, ref before) in &self.anim.seen {
                if old.track(layer, p).is_some() || !prop::applies(&self.doc, layer, p) {
                    continue;
                }
                let Some(now) = prop::read(&self.doc, layer, p) else {
                    continue;
                };
                let t = at(layer);
                if differs(p, before, &now)
                    && let Some(track) = edit(&mut data, &old).track_mut(layer, p)
                {
                    track.put(Key::new(t, now), false);
                }
            }
            for &(layer, before) in &self.anim.seen_xf {
                let Some(l) = self.doc.layer(layer) else {
                    continue;
                };
                if l.transform == before || old.has_transform(layer) {
                    continue;
                }
                let anchor = xform::default_anchor(&self.doc, layer);
                let was =
                    XfParts::decompose(xform::content_transform(&self.doc, layer, before), anchor);
                let Some(now) = xform::current_parts(&self.doc, layer, anchor) else {
                    continue;
                };
                let t = at(layer);
                let d = edit(&mut data, &old);
                d.set_xf_base(layer, now);
                for p in READ_BACK {
                    let (a, b): (Value, Value) = (channel(&was, p), channel(&now, p));
                    if differs(p, &a, &b)
                        && let Some(track) = d.track_mut(layer, p)
                    {
                        track.put(Key::new(t, b), false);
                    }
                }
            }
        }
        data.filter(|d| d != &*old)
    }
}

/// The key value that makes the track show `now` at `t`: what its modifiers add there is taken
/// off, so a wiggle or a spring is not baked into the key.
fn without_modifiers(track: &nvp_core::anim::Track, t: nvp_core::anim::Time, now: Value) -> Value {
    match (track.value_at(t), track.keys_value_at(t)) {
        (Some(with), Some(keys)) if with != keys => {
            let mut out = now;
            for d in 0..track.prop.dims() {
                out[d] -= with[d] - keys[d];
            }
            out
        }
        _ => now,
    }
}

/// The animation being changed, copied from `old` the first time.
fn edit<'a>(data: &'a mut Option<AnimData>, old: &AnimData) -> &'a mut AnimData {
    data.get_or_insert_with(|| old.clone())
}
