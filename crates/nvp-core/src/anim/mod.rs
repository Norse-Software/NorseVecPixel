//! Animation: a timeline of property tracks on top of the plain document.
//!
//! A document with animation is still an ordinary document: every animated property is a plain
//! field (a layer's transform, opacity, a filter's settings ...) that `pose` sets to its value at
//! a time. Renderers and exports therefore draw `document_at(doc, t)` and know nothing about
//! time. The live document of the program is kept posed at the playhead.
//!
//! A track = keys + modifiers + an optional expression. The evaluation order is keys, then
//! modifiers (`modifier.rs`, a small closed set), then the expression (`expr/`), which sees the
//! value so far as `value`.

pub mod audio;
pub mod clip;
pub mod commands;
pub mod curve;
pub mod easelib;
pub mod expr;
pub mod graph;
pub mod modifier;
pub mod morph;
pub mod pose;
pub mod prop;
pub mod time;
pub mod xform;

#[cfg(test)]
mod clip_tests;
#[cfg(test)]
mod perf_tests;
#[cfg(test)]
mod pro_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::document::Document;
use crate::layer::LayerId;

pub use audio::{AudioClip, AudioData, MAX_AUDIO_BYTES, MAX_AUDIO_CLIPS};
pub use clip::{
    CelSheet, Exposure, LoopMode, MARKER_COLOURS, Marker, TimeMap, local_time, markers_chapters,
    markers_srt, parent_time,
};
pub use commands::SetAnim;
pub use curve::{
    DIMS, Ease, EaseDir, EaseShape, Interp, Key, NamedEase, Value, cubic_ease, evaluate,
};
pub use easelib::{EASE_IDS, EASE_LIBRARY, EaseKind, EasePreset, ease_preset};
pub use modifier::{MOD_KINDS, ModKind};
pub use morph::{ShapeKey, ShapeTarget, ShapeTrack};
pub use pose::{
    AnimPainter, PoseReport, document_at, install_painter, orient_angle, pose, pose_into, redraw,
    xf_parts_at,
};
pub use prop::{Prop, TRANSFORM_PROPS};
pub use time::{FLICKS, Fps, MAX_TIME, Time};
pub use xform::XfParts;

/// Most tracks in one document.
pub const MAX_TRACKS: usize = 4000;
/// Most keys on one track.
pub const MAX_KEYS: usize = 10_000;
/// Most keys in one document.
pub const MAX_TOTAL_KEYS: usize = 200_000;
/// Most reserved modifiers on one track.
pub const MAX_MODIFIERS: usize = 16;
/// Longest reserved expression text (bytes).
pub const MAX_EXPRESSION: usize = 16 * 1024;

/// Every change to animation data gets a number no other change has, so caches keyed by it are
/// never fooled by two documents or by undo.
static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

fn next_gen() -> u64 {
    NEXT_GEN.fetch_add(1, Ordering::Relaxed)
}

/// The time settings of a document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimSetup {
    pub fps: Fps,
    /// Length of the timeline from time zero.
    pub duration: Time,
    /// The part that plays and exports: start and end (end excluded).
    pub work_start: Time,
    pub work_end: Time,
    /// Playback starts again at the work-area start.
    pub loop_play: bool,
    /// The comp's motion blur (see `space3d.rs`).
    pub motion_blur: crate::space3d::MotionBlur,
}

impl Default for AnimSetup {
    fn default() -> Self {
        let d = Time(5 * FLICKS);
        AnimSetup {
            fps: Fps::default(),
            duration: d,
            work_start: Time::ZERO,
            work_end: d,
            loop_play: true,
            motion_blur: Default::default(),
        }
    }
}

impl AnimSetup {
    /// The setup made safe: a rate in range, a duration of at least one frame and at most 24
    /// hours, a work area inside it of at least one frame.
    pub fn cleaned(self) -> AnimSetup {
        let fps = self.fps.cleaned();
        let one = fps.frame_len().max(1);
        let duration = Time(self.duration.0.clamp(one, MAX_TIME));
        let ws = Time(self.work_start.0.clamp(0, duration.0 - one));
        let we = Time(self.work_end.0.clamp(ws.0 + one, duration.0));
        AnimSetup {
            fps,
            duration,
            work_start: ws,
            work_end: we,
            loop_play: self.loop_play,
            motion_blur: self.motion_blur.cleaned(),
        }
    }

    /// Number of frames in the work area.
    pub fn work_frames(&self) -> (i64, i64) {
        let a = self.fps.frame_at(self.work_start);
        let b = self.fps.frame_at(Time(self.work_end.0 - 1)).max(a);
        (a, b)
    }

    /// Number of frames of the whole timeline.
    pub fn frame_count(&self) -> i64 {
        self.fps.frame_at(Time(self.duration.0 - 1)).max(0) + 1
    }
}

/// A procedural modifier of a track (see `modifier.rs`): a kind word and its settings. Kinds
/// this version does not know are kept as they are and skipped.
#[derive(Clone, Debug, PartialEq)]
pub struct Modifier {
    pub kind: String,
    pub params: Vec<f64>,
    pub enabled: bool,
}

/// One animated property of one layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub layer: LayerId,
    pub prop: Prop,
    /// Sorted by time, never two at the same time.
    pub keys: Vec<Key>,
    /// Applied after the keys, in order (see `modifier.rs`).
    pub modifiers: Vec<Modifier>,
    /// The expression that computes the value from the keys (`expr/`).
    pub expression: Option<String>,
    /// Whether the expression is used (a switched-off one is kept).
    pub expression_on: bool,
    /// A disabled track keeps its keys but does not set the property.
    pub enabled: bool,
}

impl Track {
    pub fn new(layer: LayerId, prop: Prop) -> Track {
        Track {
            layer,
            prop,
            keys: Vec::new(),
            modifiers: Vec::new(),
            expression: None,
            expression_on: true,
            enabled: true,
        }
    }

    /// Whether the track has an expression that is switched on.
    pub fn has_active_expression(&self) -> bool {
        self.expression_on
            && self
                .expression
                .as_deref()
                .is_some_and(|e| !e.trim().is_empty())
    }

    /// The value at `t`: the keys, then the modifiers (the expression is worked out by `pose`).
    pub fn value_at(&self, t: Time) -> Option<Value> {
        let v = if modifier::active(self) {
            modifier::value(self, self.modifiers.len(), t)?
        } else {
            curve::evaluate(&self.keys, t, self.prop.dims(), self.prop.spatial())?
        };
        Some(self.prop.clamp(v))
    }

    /// The value of the keys alone at `t` (what editing a key changes).
    pub fn keys_value_at(&self, t: Time) -> Option<Value> {
        let v = curve::evaluate(&self.keys, t, self.prop.dims(), self.prop.spatial())?;
        Some(self.prop.clamp(v))
    }

    /// Index of the key at exactly `t`.
    pub fn key_at(&self, t: Time) -> Option<usize> {
        self.keys.binary_search_by(|k| k.t.cmp(&t)).ok()
    }

    /// Sets a key: a new key at `t`, or a new value for the key already there (keeping its
    /// easing when `keep_ease`).
    pub fn put(&mut self, key: Key, keep_ease: bool) -> usize {
        let mut key = key.cleaned();
        key.v = self.prop.clamp(key.v);
        if self.prop.hold_only() {
            key.out = Interp::Hold;
        }
        match self.keys.binary_search_by(|k| k.t.cmp(&key.t)) {
            Ok(i) => {
                if keep_ease {
                    self.keys[i].v = key.v;
                } else {
                    self.keys[i] = key;
                }
                i
            }
            Err(i) => {
                if self.keys.len() < MAX_KEYS {
                    self.keys.insert(i, key);
                }
                i.min(self.keys.len().saturating_sub(1))
            }
        }
    }

    /// The track made safe (sorted unique keys, finite values, caps).
    pub fn cleaned(mut self) -> Track {
        self.keys = self.keys.into_iter().map(Key::cleaned).collect();
        self.keys.sort_by_key(|k| k.t);
        self.keys.dedup_by_key(|k| k.t);
        self.keys.truncate(MAX_KEYS);
        let prop = self.prop;
        for k in &mut self.keys {
            k.v = prop.clamp(k.v);
            if prop.hold_only() {
                k.out = Interp::Hold;
            }
        }
        self.modifiers.truncate(MAX_MODIFIERS);
        for m in &mut self.modifiers {
            m.kind.truncate(64);
            m.params.truncate(64);
            for p in &mut m.params {
                if !p.is_finite() {
                    *p = 0.0;
                }
            }
        }
        modifier::enforce_budget(&mut self.modifiers);
        if let Some(e) = &mut self.expression
            && e.len() > MAX_EXPRESSION
        {
            let mut cut = MAX_EXPRESSION;
            while !e.is_char_boundary(cut) {
                cut -= 1;
            }
            e.truncate(cut);
        }
        self
    }
}

/// All the animation of a document.
#[derive(Clone, Debug, Default)]
pub struct AnimData {
    pub setup: AnimSetup,
    /// Sorted by (layer, property), at most one track per pair.
    tracks: Vec<Arc<Track>>,
    /// The transform channels that are not animated, for every layer with a transform track
    /// (the anchor is always here for such a layer).
    xf: BTreeMap<LayerId, XfParts>,
    /// Sound clips (see `audio.rs`).
    audio: Vec<AudioClip>,
    /// Tracks of whole shapes (path morph), sorted by (layer, target).
    shapes: Vec<Arc<ShapeTrack>>,
    /// Layers turned along their motion path (their rotation follows the path's direction).
    orient: std::collections::BTreeSet<LayerId>,
    /// Own clocks of layers and clips (see `clip.rs`).
    maps: BTreeMap<LayerId, Arc<clip::TimeMap>>,
    /// Exposure sheets of frame layers (see `clip.rs`).
    cels: BTreeMap<LayerId, Arc<clip::CelSheet>>,
    /// Markers, sorted by time.
    markers: Vec<clip::Marker>,
    /// Changes with every change (see `next_gen`); 0 = never changed.
    generation: u64,
    /// Compiled expressions and their plan (not part of equality).
    pub(crate) expr: expr::Cache,
}

/// Whether two lists of shared items are equal: the same allocation is equal without looking
/// inside (an edit changes one track and shares the thousands of others).
fn same_arcs<T: PartialEq>(a: &[Arc<T>], b: &[Arc<T>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Arc::ptr_eq(x, y) || x == y)
}

impl PartialEq for AnimData {
    fn eq(&self, other: &Self) -> bool {
        self.setup == other.setup
            && same_arcs(&self.tracks, &other.tracks)
            && self.xf == other.xf
            && self.audio == other.audio
            && same_arcs(&self.shapes, &other.shapes)
            && self.orient == other.orient
            && self.maps == other.maps
            && self.cels == other.cels
            && self.markers == other.markers
    }
}

impl AnimData {
    /// Whether nothing is animated (the setup alone does not count).
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.shapes.is_empty() && self.cels.is_empty()
    }

    /// The shape tracks (path morph), sorted by layer and target.
    pub fn shape_tracks(&self) -> impl Iterator<Item = &ShapeTrack> {
        self.shapes.iter().map(|t| t.as_ref())
    }

    /// The shape tracks of one layer.
    pub fn shape_tracks_of(&self, layer: LayerId) -> impl Iterator<Item = &ShapeTrack> {
        let start = self.shapes.partition_point(|t| t.layer < layer);
        self.shapes[start..]
            .iter()
            .take_while(move |t| t.layer == layer)
            .map(|t| t.as_ref())
    }

    fn find_shape(&self, layer: LayerId, target: ShapeTarget) -> Result<usize, usize> {
        self.shapes
            .binary_search_by(|t| (t.layer, t.target).cmp(&(layer, target)))
    }

    pub fn shape_track(&self, layer: LayerId, target: ShapeTarget) -> Option<&ShapeTrack> {
        self.find_shape(layer, target)
            .ok()
            .map(|i| self.shapes[i].as_ref())
    }

    /// A shape track to change (made when missing, unless the cap is reached).
    pub fn shape_track_mut(
        &mut self,
        layer: LayerId,
        target: ShapeTarget,
    ) -> Option<&mut ShapeTrack> {
        self.touch();
        let i = match self.find_shape(layer, target) {
            Ok(i) => i,
            Err(i) => {
                if self.shapes.len() >= MAX_TRACKS {
                    return None;
                }
                self.shapes
                    .insert(i, Arc::new(ShapeTrack::new(layer, target)));
                i
            }
        };
        Some(Arc::make_mut(&mut self.shapes[i]))
    }

    pub fn remove_shape_track(
        &mut self,
        layer: LayerId,
        target: ShapeTarget,
    ) -> Option<ShapeTrack> {
        let i = self.find_shape(layer, target).ok()?;
        self.touch();
        Some(Arc::unwrap_or_clone(self.shapes.remove(i)))
    }

    /// Puts a shape track in (replacing one for the same layer and target).
    pub fn put_shape_track(&mut self, track: ShapeTrack) {
        let track = track.cleaned();
        self.touch();
        match self.find_shape(track.layer, track.target) {
            Ok(i) => self.shapes[i] = Arc::new(track),
            Err(i) => {
                if self.shapes.len() < MAX_TRACKS {
                    self.shapes.insert(i, Arc::new(track));
                }
            }
        }
    }

    /// Whether the layer turns along its motion path.
    pub fn orients(&self, layer: LayerId) -> bool {
        self.orient.contains(&layer)
    }

    /// Turns auto-orient on or off for a layer.
    pub fn set_orient(&mut self, layer: LayerId, on: bool) {
        let changed = if on {
            self.orient.insert(layer)
        } else {
            self.orient.remove(&layer)
        };
        if changed {
            self.touch();
        }
    }

    /// The layers with auto-orient.
    pub fn oriented_layers(&self) -> impl Iterator<Item = LayerId> + '_ {
        self.orient.iter().copied()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().map(|t| t.as_ref())
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    fn find(&self, layer: LayerId, prop: Prop) -> Result<usize, usize> {
        self.tracks
            .binary_search_by(|t| (t.layer, t.prop).cmp(&(layer, prop)))
    }

    pub fn track(&self, layer: LayerId, prop: Prop) -> Option<&Track> {
        self.find(layer, prop).ok().map(|i| self.tracks[i].as_ref())
    }

    /// A shared handle on a track (cheap to keep; the keys are not copied).
    pub fn track_arc(&self, layer: LayerId, prop: Prop) -> Option<Arc<Track>> {
        self.find(layer, prop).ok().map(|i| self.tracks[i].clone())
    }

    /// The tracks of one layer, in property order.
    pub fn layer_tracks(&self, layer: LayerId) -> impl Iterator<Item = &Track> {
        let start = self.tracks.partition_point(|t| t.layer < layer);
        self.tracks[start..]
            .iter()
            .take_while(move |t| t.layer == layer)
            .map(|t| t.as_ref())
    }

    /// Whether any property of the layer is animated.
    pub fn is_animated(&self, layer: LayerId) -> bool {
        self.layer_tracks(layer).next().is_some() || self.shapes.iter().any(|t| t.layer == layer)
    }

    /// Whether the layer's transform is animated (it must keep its channels and never be baked).
    pub fn has_transform(&self, layer: LayerId) -> bool {
        self.xf.contains_key(&layer)
    }

    /// The layers that have tracks, each once.
    pub fn animated_layers(&self) -> Vec<LayerId> {
        let mut out: Vec<LayerId> = self.tracks.iter().map(|t| t.layer).collect();
        out.extend(self.shapes.iter().map(|t| t.layer));
        out.extend(self.cels.keys().copied());
        out.sort();
        out.dedup();
        out
    }

    /// The static transform channels of a layer with a transform track.
    pub fn xf_base(&self, layer: LayerId) -> Option<XfParts> {
        self.xf.get(&layer).copied()
    }

    pub fn set_xf_base(&mut self, layer: LayerId, parts: XfParts) {
        self.xf.insert(layer, parts.cleaned());
        self.touch();
    }

    fn touch(&mut self) {
        self.generation = next_gen();
    }

    /// A track to change (made when missing, unless the cap is reached).
    pub fn track_mut(&mut self, layer: LayerId, prop: Prop) -> Option<&mut Track> {
        self.touch();
        let i = match self.find(layer, prop) {
            Ok(i) => i,
            Err(i) => {
                if self.tracks.len() >= MAX_TRACKS {
                    return None;
                }
                self.tracks.insert(i, Arc::new(Track::new(layer, prop)));
                i
            }
        };
        Some(Arc::make_mut(&mut self.tracks[i]))
    }

    /// Removes a track; returns it. The transform channels' base goes when the layer's last
    /// transform track goes.
    pub fn remove_track(&mut self, layer: LayerId, prop: Prop) -> Option<Track> {
        let i = self.find(layer, prop).ok()?;
        self.touch();
        let t = self.tracks.remove(i);
        if prop.is_transform()
            && !TRANSFORM_PROPS
                .iter()
                .any(|&p| self.track(layer, p).is_some())
        {
            self.xf.remove(&layer);
        }
        Some(Arc::unwrap_or_clone(t))
    }

    /// Puts a track in (replacing one for the same layer and property).
    pub fn put_track(&mut self, track: Track) {
        let track = track.cleaned();
        self.touch();
        match self.find(track.layer, track.prop) {
            Ok(i) => self.tracks[i] = Arc::new(track),
            Err(i) => {
                if self.tracks.len() < MAX_TRACKS {
                    self.tracks.insert(i, Arc::new(track));
                }
            }
        }
    }

    /// Removes every track and base of a layer (a deleted layer).
    pub fn forget_layer(&mut self, layer: LayerId) {
        self.tracks.retain(|t| t.layer != layer);
        self.shapes.retain(|t| t.layer != layer);
        self.orient.remove(&layer);
        self.xf.remove(&layer);
        self.maps.remove(&layer);
        self.cels.remove(&layer);
        self.markers.retain(|m| m.layer != Some(layer));
        self.touch();
    }

    /// Times of every key of the given tracks (or all), sorted, each once.
    pub fn key_times(&self, layers: Option<&[LayerId]>) -> Vec<Time> {
        let mut out: Vec<Time> = Vec::new();
        match layers {
            // A few layers: look only at their own tracks (the list is sorted by layer).
            Some(l) if l.len() <= 8 => {
                for &id in l {
                    for t in self.layer_tracks(id) {
                        out.extend(t.keys.iter().map(|k| k.t));
                    }
                    for t in self.shape_tracks_of(id) {
                        out.extend(t.keys.iter().map(|k| k.t));
                    }
                }
            }
            _ => {
                out.extend(
                    self.tracks
                        .iter()
                        .filter(|t| layers.is_none_or(|l| l.contains(&t.layer)))
                        .flat_map(|t| t.keys.iter().map(|k| k.t)),
                );
                out.extend(
                    self.shapes
                        .iter()
                        .filter(|t| layers.is_none_or(|l| l.contains(&t.layer)))
                        .flat_map(|t| t.keys.iter().map(|k| k.t)),
                );
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Number of keys of every track together.
    pub fn key_count(&self) -> usize {
        self.tracks.iter().map(|t| t.keys.len()).sum::<usize>()
            + self.shapes.iter().map(|t| t.keys.len()).sum::<usize>()
    }

    /// Builds the data from parts (a file); everything is made safe: tracks sorted and unique,
    /// tracks of missing layers or of properties the layer lacks are dropped by
    /// `Document::load_anim`, caps applied.
    pub fn from_parts(setup: AnimSetup, tracks: Vec<Track>, xf: Vec<(LayerId, XfParts)>) -> Self {
        Self::from_all(setup, tracks, xf, Vec::new(), Vec::new())
    }

    /// `from_parts` with shape tracks and the layers with auto-orient.
    pub fn from_all(
        setup: AnimSetup,
        tracks: Vec<Track>,
        xf: Vec<(LayerId, XfParts)>,
        shapes: Vec<ShapeTrack>,
        orient: Vec<LayerId>,
    ) -> Self {
        let mut data = AnimData {
            setup: setup.cleaned(),
            ..Default::default()
        };
        let mut total = 0usize;
        for t in tracks {
            let t = t.cleaned();
            // Without keys only a transform channel has a value of its own (its still base).
            let keep = !t.keys.is_empty() || (t.expression.is_some() && t.prop.is_transform());
            if !keep || total + t.keys.len() > MAX_TOTAL_KEYS {
                continue;
            }
            total += t.keys.len();
            data.put_track(t);
        }
        for (id, p) in xf {
            if TRANSFORM_PROPS.iter().any(|&p| data.track(id, p).is_some()) {
                data.xf.insert(id, p.cleaned());
            }
        }
        // A layer with transform tracks always has a base.
        let ids: Vec<LayerId> = data
            .tracks
            .iter()
            .filter(|t| t.prop.is_transform())
            .map(|t| t.layer)
            .collect();
        for id in ids {
            data.xf.entry(id).or_default();
        }
        for t in shapes {
            let t = t.cleaned();
            if t.keys.is_empty() || total + t.keys.len() > MAX_TOTAL_KEYS {
                continue;
            }
            total += t.keys.len();
            data.put_shape_track(t);
        }
        for l in orient {
            data.orient.insert(l);
        }
        data.touch();
        data
    }

    /// The parts a file stores: the bases of the transform channels.
    pub fn xf_bases(&self) -> impl Iterator<Item = (LayerId, XfParts)> + '_ {
        self.xf.iter().map(|(&k, &v)| (k, v))
    }
}

impl Document {
    /// The animation of the document (empty for a still document).
    pub fn anim(&self) -> &AnimData {
        &self.anim
    }

    /// The shared animation data (cheap to keep: undo steps hold these).
    pub fn anim_arc(&self) -> Arc<AnimData> {
        self.anim.clone()
    }

    /// Replaces the animation; returns the old one. A change of the document.
    pub fn set_anim(&mut self, data: Arc<AnimData>) -> Arc<AnimData> {
        self.revision += 1;
        std::mem::replace(&mut self.anim, data)
    }

    /// Installs animation read from a file: tracks of layers that are missing or lack the
    /// property are dropped. Not an edit.
    pub fn load_anim(&mut self, data: AnimData) {
        let mut data = data;
        let dead: Vec<(LayerId, Prop)> = data
            .tracks()
            .filter(|t| !prop::applies(self, t.layer, t.prop))
            .map(|t| (t.layer, t.prop))
            .collect();
        for (l, p) in dead {
            data.remove_track(l, p);
        }
        let dead: Vec<(LayerId, ShapeTarget)> = data
            .shape_tracks()
            .filter(|t| !morph_applies(self, t.layer, t.target))
            .map(|t| (t.layer, t.target))
            .collect();
        for (l, t) in dead {
            data.remove_shape_track(l, t);
        }
        let gone: Vec<LayerId> = data
            .oriented_layers()
            .filter(|&l| self.layer(l).is_none())
            .collect();
        for l in gone {
            data.set_orient(l, false);
        }
        let gone: Vec<LayerId> = data
            .time_mapped_layers()
            .map(|(l, _)| l)
            .filter(|&l| self.layer(l).is_none())
            .collect();
        for l in gone {
            data.set_time_map(l, None);
        }
        let gone: Vec<LayerId> = data
            .cel_sheets()
            .map(|(l, _)| l)
            .filter(|&l| {
                self.layer(l)
                    .is_none_or(|x| x.kind != crate::layer::LayerKind::Group)
            })
            .collect();
        for l in gone {
            data.set_cel_sheet(l, None);
        }
        let dead: Vec<u32> = data
            .markers()
            .iter()
            .filter(|m| m.layer.is_some_and(|l| self.layer(l).is_none()))
            .map(|m| m.id)
            .collect();
        for id in dead {
            data.remove_marker(id);
        }
        self.anim = Arc::new(data);
    }
}

/// Whether a shape track of `target` can exist on layer `id`: a shape layer for its path, a
/// layer with an animated mask for the mask's path.
pub fn morph_applies(doc: &Document, id: LayerId, target: ShapeTarget) -> bool {
    match target {
        ShapeTarget::Path => doc.vector(id).is_some(),
        ShapeTarget::Mask => doc.layer(id).is_some_and(|l| l.mask_shape.is_some()),
    }
}
