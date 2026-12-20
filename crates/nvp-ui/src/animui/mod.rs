//! The Effects persona: the playhead, posing the live document, turning edits into keys, key
//! editing and playback. The panels are in `timeline.rs` and `inspector.rs`, the frame export in
//! `export.rs`.
//!
//! EDITING MODEL. The live document is kept posed at the playhead (`Ui::anim_pose`): every
//! animated field holds its value at that time, so every tool, panel and agent command works on
//! the frame you see. Posing is no edit: no undo step, and a document that was unchanged stays
//! unchanged. After any new undo step the router (`Ui::anim_settle_edits`, `router.rs`)
//! compares the animated properties with what the pose put there: a changed property that has
//! a track gets a key at the playhead; a changed property without one gets a track when
//! auto-key is on, and is a plain still edit otherwise. The key step is folded into the edit's
//! own undo step, so one gesture is one step.

mod clocks;
#[cfg(test)]
mod e4_tests;
mod export;
pub(crate) mod exprui;
#[cfg(test)]
mod exprui_tests;
mod frames;
mod graphui;
mod inspector;
pub mod memeanim;
mod motionpath;
#[cfg(test)]
mod perf_tests;
mod pro;
#[cfg(test)]
mod pro_tests;
pub mod rig;
#[cfg(test)]
mod rig_tests;
mod router;
pub(crate) mod space;
#[cfg(test)]
mod space_tests;
#[cfg(test)]
mod tests;
pub(crate) mod timeline;
mod timeparts;

use std::collections::BTreeSet;
use std::time::Instant;

use nvp_core::anim::{
    AnimData, Key, NamedEase, PoseReport, Prop, SetAnim, TRANSFORM_PROPS, Time, Value, XfParts,
    prop, xform,
};
use nvp_core::{Batch, LayerId};

use crate::app::Ui;

pub use clocks::MarkerFormat;
pub use export::{
    ExportJob, ExportRange, MAX_EXPORT_FRAMES, clean_stem, export_png_sequence, frame_file_name,
    frame_rgba,
};
pub use frames::{MAX_ONION, OnionSkin};
pub use graphui::{GraphDrag, GraphMode};
pub use inspector::{LibraryTab, Template, inspector, library};
pub use motionpath::{MotionDrag, draw_motion_path, motion_path_input};
pub use pro::{AnimPreset, CopiedKey};
pub use timeline::{TIMELINE_DEFAULT_HEIGHT, timeline};

/// Which part of the bottom panel shows (Pro adds the graph).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BottomView {
    #[default]
    Timeline,
    Graph,
}

/// What the list of layers that change while playing was worked out for: tab, animation,
/// place in the history, number of symbols.
type PlayingKey = (u64, u64, u64, usize);

/// The state of the timeline of one document (swapped with the tab).
#[derive(Debug, Default)]
pub struct AnimState {
    /// The playhead.
    pub time: Time,
    pub playing: bool,
    /// When playback started: the moment and the playhead then.
    play_from: Option<(Instant, Time)>,
    /// Changes of properties without a track become keys.
    pub autokey: bool,
    /// Pro layout: the graph view and more panels.
    pub pro: bool,
    pub bottom: BottomView,
    /// Layer rows twirled open in the timeline.
    pub open: BTreeSet<LayerId>,
    /// Properties shown in open rows (`None` = every property). Set by the A/P/S/R/T/U keys.
    pub solo: Option<Vec<Prop>>,
    /// Selected keys: layer, property, time.
    pub keys_sel: Vec<(LayerId, Prop, Time)>,
    /// The expression editor and the expression problems.
    pub expr: exprui::ExprUi,
    /// What the document was last posed for: (epoch, animation generation, time).
    posed: Option<(u64, u64, Time)>,
    /// The place in the history the router last looked at: (epoch, step id).
    hist: Option<(u64, u64)>,
    report: PoseReport,
    /// Values of properties without a track, taken after each pose while auto-key is on (what
    /// an edit is compared with).
    seen: Vec<(LayerId, Prop, Value)>,
    seen_xf: Vec<(LayerId, nvp_core::Transform)>,
    /// Real time between the last frames shown during playback (ms), newest last.
    pub frame_ms: std::collections::VecDeque<f32>,
    last_frame_at: Option<Instant>,
    /// Frames skipped to keep time since playback started.
    pub dropped: u64,
    /// An Inspector number being dragged: layer, property, value before the drag.
    pub(crate) insp: Option<(LayerId, Prop, Value)>,
    /// Which part of the Library shows.
    pub library: inspector::LibraryTab,
    /// Words typed in the Library's effect search.
    pub fx_search: String,
    /// The category of effects shown (None = all).
    pub fx_category: Option<nvp_core::fxlib::Category>,
    /// A PNG sequence being written.
    pub export: Option<export::ExportJob>,
    /// The layers that change while playing, for the state they were worked out for (the
    /// window asks every frame; working them out sorts every animated layer).
    playing_layers: std::sync::Mutex<Option<(PlayingKey, Vec<LayerId>)>>,
    /// The document's revision right after the last pose (a later revision means it was
    /// changed since: kept preview frames no longer show it).
    pub posed_rev: u64,
    /// Copied keys (Pro).
    pub key_clip: Vec<pro::CopiedKey>,
    /// What the graph editor shows (Pro).
    pub graph_mode: graphui::GraphMode,
    /// A drag in the graph editor.
    pub graph_drag: Option<graphui::GraphDrag>,
    /// A motion-path handle being dragged on the canvas.
    pub path_drag: Option<motionpath::MotionDrag>,
    /// Hide the motion paths of the selected layers on the canvas.
    pub hide_paths: bool,
    /// Onion skin and light table (frame layers).
    pub onion: frames::OnionSkin,
    /// A cel exposure whose end is being dragged in the timeline: frame layer, exposure index,
    /// hold in frames now.
    pub(crate) hold_drag: Option<(LayerId, usize, i64)>,
    /// New markers (the M key) go on the selected layer instead of the whole timeline.
    pub layer_markers: bool,
    /// The Pin and Bone tools (see `rig.rs`).
    pub rig: rig::RigState,
}

impl AnimState {
    /// A new history (another tab, a replaced document): the router starts over.
    pub fn forget_history(&mut self) {
        self.hist = None;
        self.posed = None;
        self.playing = false;
        self.play_from = None;
    }

    /// The average frame rate of the last frames shown (playback).
    pub fn real_fps(&self) -> Option<f32> {
        if self.frame_ms.len() < 4 {
            return None;
        }
        let avg = self.frame_ms.iter().sum::<f32>() / self.frame_ms.len() as f32;
        (avg > 0.0).then(|| 1000.0 / avg)
    }
}

/// The value of one transform channel of `p`.
pub fn channel(p: &XfParts, prop: Prop) -> Value {
    match prop {
        Prop::Anchor => [p.anchor[0], p.anchor[1], 0.0, 0.0],
        Prop::Position => [p.position[0], p.position[1], 0.0, 0.0],
        Prop::Scale => [p.scale[0], p.scale[1], 0.0, 0.0],
        Prop::Rotation => [p.rotation, 0.0, 0.0, 0.0],
        Prop::Skew => [p.skew, 0.0, 0.0, 0.0],
        _ => [0.0; 4],
    }
}

/// Sets one transform channel of `p`.
pub fn set_channel(p: &mut XfParts, prop: Prop, v: Value) {
    match prop {
        Prop::Anchor => p.anchor = [v[0], v[1]],
        Prop::Position => p.position = [v[0], v[1]],
        Prop::Scale => p.scale = [v[0], v[1]],
        Prop::Rotation => p.rotation = v[0],
        Prop::Skew => p.skew = v[0],
        _ => {}
    }
}

/// Whether two values of a property differ (more than rounding of the decomposition).
pub fn differs(prop: Prop, a: &Value, b: &Value) -> bool {
    // Absolute steps well above the rounding of an f32 transform, well below anything a person
    // can see or set.
    let tol = match prop {
        Prop::Scale => 1e-4,
        Prop::Rotation | Prop::Skew => 1e-2,
        Prop::Position | Prop::Anchor => 1e-2,
        _ => 1e-5,
    };
    (0..prop.dims()).any(|i| (a[i] - b[i]).abs() > tol)
}

/// The transform channels a layer with base `base` has at `t`.
pub fn parts_at(data: &AnimData, layer: LayerId, base: XfParts, t: Time) -> XfParts {
    let mut p = base;
    for tr in data.layer_tracks(layer) {
        if tr.enabled
            && tr.prop.is_transform()
            && let Some(v) = tr.value_at(t)
        {
            set_channel(&mut p, tr.prop, v);
        }
    }
    p
}

/// The properties people can animate on a layer, in the order the panels list them.
pub fn layer_props(doc: &nvp_core::Document, id: LayerId) -> Vec<Prop> {
    let mut out: Vec<Prop> = Vec::new();
    for p in TRANSFORM_PROPS {
        if prop::applies(doc, id, p) {
            out.push(p);
        }
    }
    for p in [Prop::Opacity, Prop::FillOpacity] {
        if prop::applies(doc, id, p) {
            out.push(p);
        }
    }
    for p in [
        Prop::ShapeFill,
        Prop::ShapeStroke,
        Prop::ShapeStrokeWidth,
        Prop::TextSize,
        Prop::TextColour,
        Prop::TrimStart,
        Prop::TrimEnd,
        Prop::TrimOffset,
        Prop::DashOffset,
        Prop::RepeatCopies,
        Prop::RepeatOffset,
        Prop::RepeatRotation,
        Prop::RepeatScale,
        Prop::MaskExpansion,
        Prop::MaskFeather,
        Prop::MaskOpacity,
    ] {
        if prop::applies(doc, id, p) {
            out.push(p);
        }
    }
    if let Some(t) = doc.text(id) {
        for i in 0..t.animators.len().min(nvp_core::textanim::MAX_ANIMATORS) {
            for f in 0..nvp_core::textanim::field::COUNT {
                out.push(Prop::TextAnim(i as u8, f));
            }
        }
    }
    if let Some(f) = doc.filter(id) {
        // A library effect's clock is written by the animation itself and never keyed.
        let clock = f.fx().and_then(|fx| nvp_core::Fx::clock_slot(fx.kind));
        out.extend(
            (0..f.params().len().min(32))
                .filter(|n| Some(*n) != clock)
                .map(|n| Prop::Filter(n as u8)),
        );
    }
    if let Some(a) = doc.adjustment(id) {
        out.extend((0..a.params().len().min(32)).map(|n| Prop::Adjust(n as u8)));
    }
    if let Some(fx) = doc.layer(id).and_then(|l| l.effects.as_ref()) {
        for (s, (key, _)) in nvp_core::EFFECT_SLOTS.iter().enumerate() {
            if let Some(f) = fx.slot(key) {
                out.extend((0..f.params().len().min(16)).map(|n| Prop::Effect(s as u8, n as u8)));
            }
        }
    }
    out.extend(space::space_props(doc, id));
    if let Some(p) = doc.puppet(id) {
        out.extend(
            p.pins
                .iter()
                .map(|q| Prop::PinPos(q.id))
                .filter(|&pp| prop::applies(doc, id, pp))
                .take(64),
        );
    }
    for p in [Prop::BoneLength, Prop::IkTarget] {
        if prop::applies(doc, id, p) {
            out.push(p);
        }
    }
    if prop::applies(doc, id, Prop::Visible) {
        out.push(Prop::Visible);
    }
    out
}

impl Ui {
    /// The playhead.
    pub fn anim_time(&self) -> Time {
        self.anim.time
    }

    /// The current frame number.
    pub fn anim_frame(&self) -> i64 {
        self.doc.anim().setup.fps.frame_at(self.anim.time)
    }

    /// Moves the playhead to frame `n` (clamped to the timeline) and poses the document there.
    pub fn anim_go_to_frame(&mut self, n: i64) {
        let s = self.doc.anim().setup;
        let n = n.clamp(0, s.frame_count() - 1);
        self.anim_set_time(s.fps.frame_time(n));
    }

    /// Moves the playhead to `t` (snapped to a frame, clamped) and poses the document there.
    pub fn anim_set_time(&mut self, t: Time) {
        let s = self.doc.anim().setup;
        let f = s.fps.frame_at(t).clamp(0, s.frame_count() - 1);
        self.anim.time = s.fps.frame_time(f);
        self.anim_pose();
    }

    /// Poses the live document at the playhead when the time or the animation changed since
    /// the last pose. No undo step; a document without unsaved changes stays without them.
    pub fn anim_pose(&mut self) {
        if !self.has_document {
            return;
        }
        let key = (self.epoch, self.doc.anim().generation(), self.anim.time);
        if self.anim.posed == Some(key) {
            return;
        }
        self.anim_force_pose();
    }

    /// Poses the document at the playhead now.
    pub(crate) fn anim_force_pose(&mut self) {
        if !self.has_document {
            return;
        }
        let clean = !self.is_dirty();
        let mut report = std::mem::take(&mut self.anim.report);
        nvp_core::anim::pose_into(&mut self.doc, self.anim.time, &mut report);
        self.anim.report = report;
        if clean {
            self.saved_revision = self.doc.revision();
        }
        self.anim.posed = Some((self.epoch, self.doc.anim().generation(), self.anim.time));
        self.anim.posed_rev = self.doc.revision();
        if !self.anim.playing {
            self.anim_snapshot();
        }
    }

    /// After undo or redo: the tracks may have changed back, so the fields are posed again
    /// (this is no new edit for the router).
    pub(crate) fn anim_after_history(&mut self) {
        if self.doc.anim().is_empty() && self.anim.posed.is_none() {
            self.anim.hist = Some((self.epoch, self.history.state_id()));
            return;
        }
        self.anim_force_pose();
        self.anim.hist = Some((self.epoch, self.history.state_id()));
    }

    /// Remembers the values of properties without a track (auto-key compares edits with them).
    fn anim_snapshot(&mut self) {
        self.anim.seen.clear();
        self.anim.seen_xf.clear();
        if !self.anim.autokey {
            return;
        }
        let anim = self.doc.anim_arc();
        for id in self.doc.walk() {
            for p in layer_props(&self.doc, id) {
                if p.is_transform() || anim.track(id, p).is_some() {
                    continue;
                }
                if let Some(v) = prop::read(&self.doc, id, p) {
                    self.anim.seen.push((id, p, v));
                }
            }
            if !anim.has_transform(id)
                && prop::applies(&self.doc, id, Prop::Position)
                && let Some(l) = self.doc.layer(id)
            {
                self.anim.seen_xf.push((id, l.transform));
            }
        }
    }

    /// Whether the Move tool and the panels must keep layer `id`'s transform as channels (it is
    /// animated, or auto-key would make it so).
    pub fn anim_keeps_transform(&self, id: LayerId) -> bool {
        self.doc.anim().has_transform(id)
            || (self.anim.autokey && self.persona == crate::persona::Persona::Effects)
    }

    /// Whether group `id` or anything inside it has an animated transform.
    pub fn anim_subtree_has_transform(&self, id: LayerId) -> bool {
        let anim = self.doc.anim();
        if anim.is_empty() {
            return false;
        }
        let mut stack = vec![id];
        while let Some(l) = stack.pop() {
            if anim.has_transform(l) {
                return true;
            }
            if let Some(layer) = self.doc.layer(l) {
                stack.extend(layer.children.iter().copied());
            }
        }
        false
    }

    /// During playback: the layers that change from frame to frame.
    pub fn anim_playing_layers(&self) -> Option<Vec<LayerId>> {
        if !self.anim.playing {
            return None;
        }
        let key = (
            self.epoch,
            self.doc.anim().generation(),
            self.history.state_id(),
            self.doc.symbols().len(),
        );
        let mut cache = self
            .anim
            .playing_layers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((k, ids)) = cache.as_ref()
            && *k == key
        {
            return (!ids.is_empty()).then(|| ids.clone());
        }
        let mut ids = self.doc.anim().animated_layers();
        // Symbol instances play their master's animation (clips).
        if !self.doc.symbols().is_empty() {
            let mut pairs = Vec::new();
            self.doc.instance_pairs(&mut pairs);
            ids.extend(pairs.into_iter().map(|(l, _)| l));
            ids.sort();
            ids.dedup();
        }
        *cache = Some((key, ids.clone()));
        (!ids.is_empty()).then_some(ids)
    }

    /// The value a property shows now (transform channels split from the layer's transform).
    pub fn anim_value(&self, layer: LayerId, p: Prop) -> Option<Value> {
        if p.is_transform() {
            let anchor = self
                .doc
                .anim()
                .xf_base(layer)
                .map(|b| parts_at(self.doc.anim(), layer, b, self.anim_local(layer)).anchor)
                .unwrap_or_else(|| xform::default_anchor(&self.doc, layer));
            let mut parts = xform::current_parts(&self.doc, layer, anchor)?;
            if self.doc.anim().orients(layer) {
                parts.rotation -=
                    nvp_core::anim::orient_angle(self.doc.anim(), layer, self.anim_local(layer));
            }
            return Some(channel(&parts, p));
        }
        prop::read(&self.doc, layer, p)
    }

    /// Records a new version of the animation as one undo step and poses the document.
    pub fn anim_commit(&mut self, label: &str, data: AnimData) {
        if !self.has_document {
            return;
        }
        if &data == self.doc.anim() {
            return;
        }
        if let Err(e) = self
            .history
            .execute(Box::new(SetAnim::new(label, data)), &mut self.doc)
        {
            self.message = Some(format!("Animation change failed: {e}"));
            return;
        }
        self.anim_after_history();
    }

    /// A copy of the animation to change, with the base of `layer`'s transform channels made
    /// when `p` is a transform channel and the layer has none yet.
    pub(crate) fn anim_editable(&self, layer: LayerId, p: Prop) -> AnimData {
        let mut data = (*self.doc.anim_arc()).clone();
        if p.is_transform() && !data.has_transform(layer) {
            let anchor = xform::default_anchor(&self.doc, layer);
            if let Some(parts) = xform::current_parts(&self.doc, layer, anchor) {
                data.set_xf_base(layer, parts);
            }
        }
        data
    }

    /// The stopwatch: starts animating a property (a key with its current value at the
    /// playhead) or stops (the keys go, the property keeps the value it shows now).
    pub fn anim_toggle_stopwatch(&mut self, layer: LayerId, p: Prop) {
        if !prop::applies(&self.doc, layer, p) {
            self.message = Some(format!("{} cannot be animated on this layer", p.label()));
            return;
        }
        let now = self.anim_value(layer, p);
        let mut data = self.anim_editable(layer, p);
        if data.track(layer, p).is_some() {
            data.remove_track(layer, p);
            // A transform channel keeps the value it shows as its still value.
            if p.is_transform()
                && let (Some(mut base), Some(v)) = (data.xf_base(layer), now)
            {
                set_channel(&mut base, p, v);
                data.set_xf_base(layer, base);
            }
            self.anim_commit(&format!("Stop animating {}", p.label()), data);
        } else if let Some(v) = now {
            let t = self.anim_local(layer);
            if let Some(tr) = data.track_mut(layer, p) {
                tr.put(Key::new(t, v), false);
            }
            self.anim_commit(&format!("Animate {}", p.label()), data);
        }
    }

    /// The diamond: adds a key with the current value at the playhead, or removes the key that
    /// is there. A property without a track gets one.
    pub fn anim_toggle_key(&mut self, layer: LayerId, p: Prop) {
        let t = self.anim_local(layer);
        let has = self
            .doc
            .anim()
            .track(layer, p)
            .is_some_and(|tr| tr.key_at(t).is_some());
        if has {
            self.anim_delete_keys(&[(layer, p, t)]);
        } else {
            self.anim_add_key(layer, p);
        }
    }

    /// Adds (or refreshes) a key with the current value at the playhead.
    pub fn anim_add_key(&mut self, layer: LayerId, p: Prop) {
        if !prop::applies(&self.doc, layer, p) {
            return;
        }
        let Some(v) = self.anim_value(layer, p) else {
            return;
        };
        let t = self.anim_local(layer);
        let mut data = self.anim_editable(layer, p);
        if let Some(tr) = data.track_mut(layer, p) {
            tr.put(Key::new(t, v), true);
        }
        self.anim_commit(&format!("Key {}", p.label()), data);
    }

    /// Deletes keys (one undo step). A track left without keys goes; its property keeps the
    /// value it shows.
    pub fn anim_delete_keys(&mut self, keys: &[(LayerId, Prop, Time)]) {
        if keys.is_empty() {
            return;
        }
        let mut data = (*self.doc.anim_arc()).clone();
        let mut emptied = Vec::new();
        for &(l, p, t) in keys {
            if data.track(l, p).is_none() {
                continue;
            }
            if let Some(tr) = data.track_mut(l, p)
                && let Some(i) = tr.key_at(t)
            {
                tr.keys.remove(i);
                if tr.keys.is_empty() {
                    emptied.push((l, p));
                }
            }
        }
        for (l, p) in emptied {
            let now = self.anim_value(l, p);
            data.remove_track(l, p);
            if p.is_transform()
                && let (Some(mut base), Some(v)) = (data.xf_base(l), now)
            {
                set_channel(&mut base, p, v);
                data.set_xf_base(l, base);
            }
        }
        self.anim.keys_sel.retain(|k| !keys.contains(k));
        self.anim_commit("Delete keys", data);
    }

    /// Moves keys by `frames` (one undo step). Keys never move before zero or onto another key
    /// of their track (such a move is refused as a whole).
    pub fn anim_move_keys(&mut self, keys: &[(LayerId, Prop, Time)], frames: i64) -> bool {
        if keys.is_empty() || frames == 0 {
            return false;
        }
        let fps = self.doc.anim().setup.fps;
        let mut data = (*self.doc.anim_arc()).clone();
        let mut moved = Vec::new();
        // Group by track.
        let mut tracks: Vec<(LayerId, Prop)> = keys.iter().map(|k| (k.0, k.1)).collect();
        tracks.sort();
        tracks.dedup();
        for (l, p) in tracks {
            let Some(tr) = data.track(l, p).cloned() else {
                continue;
            };
            let chosen: Vec<Time> = keys
                .iter()
                .filter(|k| k.0 == l && k.1 == p)
                .map(|k| k.2)
                .collect();
            let mut new_keys = Vec::new();
            for k in &tr.keys {
                let mut k = *k;
                if chosen.contains(&k.t) {
                    let f = fps.frame_at(k.t) + frames;
                    if f < 0 {
                        return false;
                    }
                    let nt = fps.frame_time(f);
                    moved.push((l, p, nt));
                    k.t = nt;
                }
                new_keys.push(k);
            }
            let mut times: Vec<Time> = new_keys.iter().map(|k| k.t).collect();
            times.sort();
            let n = times.len();
            times.dedup();
            if times.len() != n {
                self.message = Some("A key cannot move onto another key".into());
                return false;
            }
            new_keys.sort_by_key(|k| k.t);
            let mut t2 = tr.clone();
            t2.keys = new_keys;
            data.put_track(t2);
        }
        self.anim.keys_sel = moved;
        self.anim_commit("Move keys", data);
        true
    }

    /// Gives keys a named easing (one undo step): the selected keys, else the keys at the
    /// playhead of the selected layers.
    pub fn anim_ease_keys(&mut self, ease: NamedEase) {
        let keys = self.anim_target_keys();
        if keys.is_empty() {
            self.message = Some("Select keys first (or put the playhead on a key)".into());
            return;
        }
        let mut data = (*self.doc.anim_arc()).clone();
        for (l, p, t) in keys {
            if data.track(l, p).is_none() {
                continue;
            }
            if let Some(tr) = data.track_mut(l, p)
                && let Some(i) = tr.key_at(t)
            {
                ease.apply(&mut tr.keys[i]);
            }
        }
        self.anim_commit(ease.label(), data);
    }

    /// The selected keys, or the keys at the playhead of the selected layers.
    pub fn anim_target_keys(&mut self) -> Vec<(LayerId, Prop, Time)> {
        if !self.anim.keys_sel.is_empty() {
            return self.anim.keys_sel.clone();
        }
        let mut out = Vec::new();
        for id in self.selection() {
            let t = self.anim_local(id);
            for tr in self.doc.anim().layer_tracks(id) {
                if tr.key_at(t).is_some() {
                    out.push((id, tr.prop, t));
                }
            }
        }
        out
    }

    /// Jumps to the previous (`forward` false) or next key of the selected layers (all layers
    /// when none is selected).
    pub fn anim_jump_key(&mut self, forward: bool) {
        let sel = self.selection();
        let times = self
            .doc
            .anim()
            .key_times((!sel.is_empty()).then_some(sel.as_slice()));
        let t = self.anim.time;
        let target = if forward {
            times.into_iter().find(|&k| k > t)
        } else {
            times.into_iter().rev().find(|&k| k < t)
        };
        if let Some(k) = target {
            self.anim_set_time(k);
        }
    }

    /// Starts or stops playback (from the playhead; at the end of the work area it starts over).
    pub fn anim_toggle_play(&mut self) {
        if self.anim.playing {
            self.anim_stop();
            return;
        }
        let s = self.doc.anim().setup;
        if self.anim.time < s.work_start || self.anim.time >= s.work_end {
            self.anim_set_time(s.work_start);
        }
        self.anim.playing = true;
        self.anim.play_from = Some((Instant::now(), self.anim.time));
        self.anim.frame_ms.clear();
        self.anim.last_frame_at = None;
        self.anim.dropped = 0;
    }

    pub fn anim_stop(&mut self) {
        self.anim.playing = false;
        self.anim.play_from = None;
        // The fields stay at the frame shown; auto-key compares edits with them from now.
        self.anim_snapshot();
    }

    /// One step of playback: the frame for the time that has passed (frames are skipped rather
    /// than slowing down), and when to look again.
    pub fn anim_tick(&mut self, ctx: &egui::Context) {
        if !self.anim.playing || !self.has_document {
            return;
        }
        let Some((start, from)) = self.anim.play_from else {
            self.anim.playing = false;
            return;
        };
        let s = self.doc.anim().setup;
        let now = Instant::now();
        let elapsed = Time::from_seconds(now.duration_since(start).as_secs_f64());
        let mut t = Time(from.0 + elapsed.0);
        let (ws, we) = (s.work_start, s.work_end);
        if t >= we {
            if s.loop_play && we.0 > ws.0 {
                t = Time(ws.0 + (t.0 - ws.0).rem_euclid(we.0 - ws.0));
            } else {
                self.anim_set_time(Time(we.0 - 1));
                self.anim_stop();
                return;
            }
        }
        let frame = s.fps.frame_at(t);
        let old = s.fps.frame_at(self.anim.time);
        if frame != old {
            let step = frame - old;
            if step > 1 {
                self.anim.dropped += (step - 1) as u64;
            }
            self.anim.time = s.fps.frame_time(frame);
            self.anim_pose();
            if let Some(prev) = self.anim.last_frame_at {
                let ms = now.duration_since(prev).as_secs_f32() * 1000.0;
                self.anim.frame_ms.push_back(ms);
                if self.anim.frame_ms.len() > 30 {
                    self.anim.frame_ms.pop_front();
                }
            }
            self.anim.last_frame_at = Some(now);
        }
        // Look again when the next frame is due.
        let next = s.fps.frame_time(frame + 1);
        let wait = (next.0 - t.0).max(0) as f64 / nvp_core::anim::FLICKS as f64;
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.min(0.1)));
    }

    /// Changes the time settings (one undo step).
    pub fn anim_set_setup(&mut self, setup: nvp_core::anim::AnimSetup) {
        let mut data = (*self.doc.anim_arc()).clone();
        data.setup = setup.cleaned();
        self.anim_commit("Timeline settings", data);
        let t = self.anim.time;
        self.anim_set_time(t);
    }

    /// Folds an animation change into the newest undo step (the router's keys go with the edit
    /// that made them).
    fn anim_fold_into_last(&mut self, data: AnimData) {
        use nvp_core::Command as _;
        let steps = self.history.take_last(1);
        let label = steps
            .first()
            .map_or_else(|| "Animate".to_string(), |c| c.label().to_string());
        let mut cmd = SetAnim::new("Keys", data);
        if let Err(e) = cmd.apply(&mut self.doc) {
            self.message = Some(format!("Animation change failed: {e}"));
            for s in steps {
                self.history.record(s);
            }
            return;
        }
        let mut all = steps;
        all.push(Box::new(cmd));
        self.history.record(Box::new(Batch::applied(label, all)));
    }

    /// What a timeline key does (`keymap::AnimKey`).
    pub fn anim_run_key(&mut self, k: crate::keymap::AnimKey) {
        use crate::keymap::AnimKey as K;
        if !self.has_document {
            return;
        }
        let setup = self.doc.anim().setup;
        match k {
            K::PlayPause => self.anim_toggle_play(),
            K::Show(p) => {
                self.anim_open_selected();
                self.anim.solo = Some(vec![prop_of(p)]);
            }
            K::AddShow(p) => {
                self.anim_open_selected();
                let mut v = self
                    .anim
                    .solo
                    .clone()
                    .filter(|v| !v.is_empty())
                    .unwrap_or_default();
                if !v.contains(&prop_of(p)) {
                    v.push(prop_of(p));
                }
                self.anim.solo = Some(v);
            }
            K::KeyAt(p) => {
                for id in self.selection() {
                    self.anim_toggle_key(id, prop_of(p));
                }
            }
            K::ShowAnimated => {
                self.anim_open_selected();
                self.anim.solo = Some(Vec::new());
            }
            K::ShowAll => {
                self.anim_open_selected();
                self.anim.solo = None;
            }
            K::PrevKey => self.anim_jump_key(false),
            K::NextKey => self.anim_jump_key(true),
            K::EasyEase => self.anim_ease_keys(NamedEase::EasyEase),
            K::Start => self.anim_set_time(setup.work_start),
            K::End => self.anim_set_time(Time(setup.work_end.0 - 1)),
            K::PrevFrame => {
                let f = self.anim_frame();
                self.anim_go_to_frame(f - 1);
            }
            K::NextFrame => {
                let f = self.anim_frame();
                self.anim_go_to_frame(f + 1);
            }
            K::AddMarker => {
                let layer = self.selected.filter(|_| self.anim.layer_markers);
                if let Some(id) = self.anim_add_marker("", layer, None) {
                    self.message =
                        Some(format!("Marker {id} added at frame {}", self.anim_frame()));
                }
            }
            K::PrevMarker => {
                self.anim_jump_marker(false);
            }
            K::NextMarker => {
                self.anim_jump_marker(true);
            }
            K::NewBlankCel | K::DuplicateCel => {
                let dup = k == K::DuplicateCel;
                let r = if self.selected_frame_layer().is_some() {
                    self.anim_new_cel(dup)
                } else {
                    self.anim_make_frame_layer(self.selected, 1)
                };
                if let Err(e) = r {
                    self.message = Some(e);
                }
            }
            K::OnionSkin => {
                self.anim.onion.on = !self.anim.onion.on;
            }
        }
    }

    /// Twirls open the rows of the selected layers (all layers when none is selected).
    fn anim_open_selected(&mut self) {
        let mut ids = self.selection();
        if ids.is_empty() {
            ids = self.doc.roots().to_vec();
        }
        self.anim.open.extend(ids);
    }
}

/// The Inspector above the Library: the side of the Effects persona (docked panel or card).
pub fn side_panels(ui: &mut egui::Ui, app: &mut Ui) {
    let h = ui.available_height();
    let top = side_split(h);
    ui.allocate_ui(egui::vec2(ui.available_width(), top), |ui| {
        ui.set_max_height(top);
        inspector(ui, app);
    });
    ui.separator();
    library(ui, app);
}

/// Width the Effects side (Inspector above the Library) starts at in the docked layout: room for
/// a row's two numbers, key, expression and pick-whip buttons.
pub const SIDE_DEFAULT_WIDTH: f32 = 360.0;

/// The room the Library keeps for its gallery beside a tall Inspector.
pub const LIBRARY_MIN_HEIGHT: f32 = 260.0;

/// The height of the Inspector above the Library in a side that is `h` points high.
pub fn side_split(h: f32) -> f32 {
    (h * 0.62).min(h - LIBRARY_MIN_HEIGHT).max(160.0).min(h)
}

/// The timeline card's height in a floating layout `middle` points high.
pub fn timeline_height(middle: f32) -> f32 {
    TIMELINE_DEFAULT_HEIGHT.min((middle * 0.4).max(120.0))
}

/// The property a timeline key names.
pub fn prop_of(p: crate::keymap::AnimProp) -> Prop {
    use crate::keymap::AnimProp as A;
    match p {
        A::Anchor => Prop::Anchor,
        A::Position => Prop::Position,
        A::Scale => Prop::Scale,
        A::Rotation => Prop::Rotation,
        A::Opacity => Prop::Opacity,
    }
}
