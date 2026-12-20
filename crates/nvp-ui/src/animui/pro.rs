//! The Pro half of the timeline as plain `Ui` methods (menus, the graph editor, the Inspector
//! and agents all call these): eases from the named library, copy and paste of keys,
//! auto-orient and motion-path tangents, shape keys (path morph), animated masks, track
//! mattes, text animators, trim / dash / repeater settings, and ready-made animations
//! (`anim_apply_preset`).

use nvp_core::anim::{
    AnimData, Key, NamedEase, Prop, ShapeTarget, Time, Value, XfParts, ease_preset, prop, xform,
};
use nvp_core::textanim::{SelShape, SelUnits, TextAnimator, field};
use nvp_core::{LayerId, MaskShape, MatteMode, Repeater, Trim};

use super::channel;
use crate::app::Ui;

/// A copied key: property, frames after the first copied key, the key (time unused).
#[derive(Clone, Debug, PartialEq)]
pub struct CopiedKey {
    pub prop: Prop,
    pub frames: i64,
    pub key: Key,
}

/// Ready-made animations an agent or the Library can put on layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimPreset {
    GlideIn,
    PopIn,
    FadeOut,
    /// Position drops in from above and bounces.
    BounceIn,
    /// Scale springs from nothing past full size and settles.
    SpringPop,
    /// The outline of a shape draws itself (trim end 0 -> 1).
    DrawOn,
    /// The letters of a text appear one by one.
    Typewriter,
    /// The letters rise and fade in one after the other.
    TextRise,
}

impl AnimPreset {
    pub const ALL: [AnimPreset; 8] = [
        AnimPreset::GlideIn,
        AnimPreset::PopIn,
        AnimPreset::FadeOut,
        AnimPreset::BounceIn,
        AnimPreset::SpringPop,
        AnimPreset::DrawOn,
        AnimPreset::Typewriter,
        AnimPreset::TextRise,
    ];

    /// Ids for agents (`anim_apply`).
    pub const IDS: [&'static str; 8] = [
        "glide_in",
        "pop_in",
        "fade_out",
        "bounce_in",
        "spring_pop",
        "draw_on",
        "typewriter",
        "text_rise",
    ];

    pub fn id(self) -> &'static str {
        Self::IDS[Self::ALL.iter().position(|p| *p == self).unwrap_or(0)]
    }

    pub fn parse(s: &str) -> Option<AnimPreset> {
        Self::IDS.iter().position(|i| *i == s).map(|n| Self::ALL[n])
    }

    pub fn label(self) -> &'static str {
        match self {
            AnimPreset::GlideIn => "Glide in and fade in",
            AnimPreset::PopIn => "Pop in",
            AnimPreset::FadeOut => "Fade out",
            AnimPreset::BounceIn => "Bounce in",
            AnimPreset::SpringPop => "Spring pop",
            AnimPreset::DrawOn => "Draw on",
            AnimPreset::Typewriter => "Typewriter",
            AnimPreset::TextRise => "Letters rise in",
        }
    }

    /// Whether the preset fits layer `id` (and why not).
    pub fn fits(self, doc: &nvp_core::Document, id: LayerId) -> Result<(), &'static str> {
        match self {
            AnimPreset::DrawOn => {
                if doc.vector(id).is_some_and(|v| v.stroke.is_some()) {
                    Ok(())
                } else {
                    Err("draw on needs a shape with an outline")
                }
            }
            AnimPreset::Typewriter | AnimPreset::TextRise => {
                if doc.text(id).is_some() {
                    Ok(())
                } else {
                    Err("this preset needs a text layer")
                }
            }
            _ => {
                if prop::applies(doc, id, Prop::Position) {
                    Ok(())
                } else {
                    Err("this layer has no position to animate")
                }
            }
        }
    }
}

fn one(v: f64) -> Value {
    [v, 0.0, 0.0, 0.0]
}

impl Ui {
    /// Gives the target keys (selected keys, else the keys at the playhead) the named ease
    /// `id` from the library, on the segments next to them (one undo step). Answers how many
    /// keys were eased.
    pub fn anim_apply_ease_id(&mut self, id: &str) -> Result<usize, String> {
        let preset = ease_preset(id).ok_or_else(|| format!("there is no ease called {id:?}"))?;
        let keys = self.anim_target_keys();
        if keys.is_empty() {
            return Err("select keys first (or put the playhead on a key)".into());
        }
        let mut data = (*self.doc.anim_arc()).clone();
        let mut tracks: Vec<(LayerId, Prop)> = keys.iter().map(|k| (k.0, k.1)).collect();
        tracks.sort();
        tracks.dedup();
        let mut n = 0;
        for (l, p) in tracks {
            if data.track(l, p).is_none() {
                continue;
            }
            if let Some(tr) = data.track_mut(l, p) {
                let chosen: Vec<bool> = tr
                    .keys
                    .iter()
                    .map(|k| keys.contains(&(l, p, k.t)))
                    .collect();
                n += chosen.iter().filter(|c| **c).count();
                nvp_core::anim::easelib::apply_around(&mut tr.keys, &chosen, p.dims(), preset);
            }
        }
        self.anim_commit(preset.label, data);
        Ok(n)
    }

    /// Copies the target keys (relative to the first of them). Answers how many.
    pub fn anim_copy_keys(&mut self) -> usize {
        let keys = self.anim_target_keys();
        let fps = self.doc.anim().setup.fps;
        let Some(first) = keys.iter().map(|k| k.2).min() else {
            return 0;
        };
        let f0 = fps.frame_at(first);
        let mut out = Vec::new();
        for (l, p, t) in keys {
            if let Some(tr) = self.doc.anim().track(l, p)
                && let Some(i) = tr.key_at(t)
            {
                out.push(CopiedKey {
                    prop: p,
                    frames: fps.frame_at(t) - f0,
                    key: tr.keys[i],
                });
            }
        }
        let n = out.len();
        self.anim.key_clip = out;
        n
    }

    /// Pastes copied keys at the playhead onto `onto` (the selected layers when empty), on the
    /// properties those layers have. One undo step; answers how many keys were put.
    pub fn anim_paste_keys(&mut self, onto: &[LayerId]) -> Result<usize, String> {
        if self.anim.key_clip.is_empty() {
            return Err("there are no copied keys".into());
        }
        let layers: Vec<LayerId> = if onto.is_empty() {
            self.selection()
        } else {
            onto.to_vec()
        };
        if layers.is_empty() {
            return Err("select layers to paste the keys onto".into());
        }
        let s = self.doc.anim().setup;
        let f0 = s.fps.frame_at(self.anim.time);
        let mut data = (*self.doc.anim_arc()).clone();
        let mut n = 0;
        for &l in &layers {
            for c in self.anim.key_clip.clone() {
                if !prop::applies(&self.doc, l, c.prop) {
                    continue;
                }
                let f = f0 + c.frames;
                if f >= s.frame_count() {
                    continue;
                }
                if c.prop.is_transform() && !data.has_transform(l) {
                    let anchor = xform::default_anchor(&self.doc, l);
                    if let Some(parts) = xform::current_parts(&self.doc, l, anchor) {
                        data.set_xf_base(l, parts);
                    }
                }
                if let Some(tr) = data.track_mut(l, c.prop) {
                    let mut k = c.key;
                    k.t = s.fps.frame_time(f);
                    tr.put(k, false);
                    n += 1;
                }
            }
        }
        if n == 0 {
            return Err("none of the copied properties fit those layers".into());
        }
        self.anim_commit("Paste keys", data);
        Ok(n)
    }

    /// Turns auto-orient on or off for a layer: it turns along its motion path (one step).
    pub fn anim_set_orient(&mut self, layer: LayerId, on: bool) -> Result<(), String> {
        if !prop::applies(&self.doc, layer, Prop::Rotation) {
            return Err("this layer cannot turn".into());
        }
        let mut data = self.anim_editable(layer, Prop::Rotation);
        data.set_orient(layer, on);
        self.anim_commit(
            if on {
                "Orient along path"
            } else {
                "Stop orienting along path"
            },
            data,
        );
        Ok(())
    }

    /// Sets the spatial tangents (canvas pixels, relative to the key) of the position key at
    /// `t`: the bezier handles of the motion path. One undo step.
    pub fn anim_set_tangents(
        &mut self,
        layer: LayerId,
        t: Time,
        tan_in: Option<[f64; 2]>,
        tan_out: Option<[f64; 2]>,
    ) -> Result<(), String> {
        let mut data = (*self.doc.anim_arc()).clone();
        let Some(tr) = data
            .track(layer, Prop::Position)
            .is_some()
            .then(|| data.track_mut(layer, Prop::Position))
            .flatten()
        else {
            return Err("the position of this layer is not animated".into());
        };
        let Some(i) = tr.key_at(t) else {
            return Err("there is no position key at that frame".into());
        };
        let fin = |v: [f64; 2]| v.iter().all(|x| x.is_finite() && x.abs() < 1e7);
        if let Some(v) = tan_in {
            if !fin(v) {
                return Err("a tangent is not a usable number".into());
            }
            tr.keys[i].tan_in = v;
        }
        if let Some(v) = tan_out {
            if !fin(v) {
                return Err("a tangent is not a usable number".into());
            }
            tr.keys[i].tan_out = v;
        }
        self.anim_commit("Motion path handle", data);
        Ok(())
    }

    /// Puts a shape key with the outline the layer has now at the playhead (the track is made
    /// when there is none): the outline then morphs between its keys. One undo step; answers
    /// the number of shape keys.
    pub fn anim_shape_key(&mut self, layer: LayerId, target: ShapeTarget) -> Result<usize, String> {
        if !nvp_core::anim::morph_applies(&self.doc, layer, target) {
            return Err(match target {
                ShapeTarget::Path => "only shape layers have an outline to morph".into(),
                ShapeTarget::Mask => "this layer has no animated mask".into(),
            });
        }
        let paths = match target {
            ShapeTarget::Path => self.doc.vector(layer).map(|v| v.paths.clone()),
            ShapeTarget::Mask => self
                .doc
                .layer(layer)
                .and_then(|l| l.mask_shape.as_ref())
                .map(|m| m.paths.clone()),
        }
        .unwrap_or_default();
        let t = self.anim.time;
        let mut data = (*self.doc.anim_arc()).clone();
        let n = match data.shape_track_mut(layer, target) {
            Some(tr) => {
                tr.put(t, paths);
                tr.keys.len()
            }
            None => return Err("too many shape tracks".into()),
        };
        self.anim_commit(&format!("Key {}", target.label()), data);
        Ok(n)
    }

    /// Sets (or removes) the animated mask of a layer; the layer's mask is drawn from it. One
    /// undo step.
    pub fn set_mask_shape(
        &mut self,
        layer: LayerId,
        shape: Option<MaskShape>,
    ) -> Result<(), String> {
        let l = self.doc.layer(layer).ok_or("there is no such layer")?;
        if matches!(
            l.kind,
            nvp_core::LayerKind::Adjustment | nvp_core::LayerKind::LiveFilter
        ) && shape.is_some()
        {
            // Their masks work like any other; allowed.
        }
        let shape = shape.map(MaskShape::cleaned);
        let mask = shape.as_ref().map(|s| {
            let (w, h) = self
                .doc
                .pixels(layer)
                .map(|p| (p.width(), p.height()))
                .unwrap_or_else(|| self.doc.canvas_size());
            nvp_vector::mask_of_shape(s, w, h)
        });
        let label_on = shape.is_some();
        self.exec(nvp_core::SetMaskShape::new(layer, shape, mask));
        if !label_on {
            // The animated mask properties have nothing left to act on.
            let mut data = (*self.doc.anim_arc()).clone();
            for p in [Prop::MaskExpansion, Prop::MaskFeather, Prop::MaskOpacity] {
                data.remove_track(layer, p);
            }
            data.remove_shape_track(layer, ShapeTarget::Mask);
            self.anim_fold_or_commit(data);
        }
        Ok(())
    }

    /// An animated mask shaped like a rectangle or an ellipse over the layer's content (the
    /// canvas when it has none). One undo step.
    pub fn add_mask_shape(&mut self, layer: LayerId, ellipse: bool) -> Result<(), String> {
        let shape = self.default_mask_shape(layer, ellipse);
        self.set_mask_shape(layer, Some(shape))
    }

    /// The rectangle or ellipse recipe over the layer's content (the canvas when it has none).
    pub fn default_mask_shape(&self, layer: LayerId, ellipse: bool) -> MaskShape {
        let (w, h) = self
            .doc
            .pixels(layer)
            .map(|p| (p.width(), p.height()))
            .unwrap_or_else(|| self.doc.canvas_size());
        let (x0, y0, x1, y1) = self
            .doc
            .pixels(layer)
            .and_then(|p| p.content_bounds())
            .map(|(a, b, c, d)| (a as f32, b as f32, c as f32, d as f32))
            .unwrap_or((0.0, 0.0, w as f32, h as f32));
        let path = if ellipse {
            nvp_vector::ellipse(
                (x0 + x1) / 2.0,
                (y0 + y1) / 2.0,
                (x1 - x0) / 2.0,
                (y1 - y0) / 2.0,
            )
        } else {
            nvp_vector::rectangle(x0, y0, x1, y1)
        };
        MaskShape {
            paths: vec![path],
            ..Default::default()
        }
    }

    /// Sets how a layer uses the layer above it as a track matte (`None`: no matte). One
    /// undo step.
    pub fn set_matte(&mut self, layer: LayerId, mode: Option<MatteMode>) -> Result<(), String> {
        if self.doc.layer(layer).is_none() {
            return Err("there is no such layer".into());
        }
        if mode.is_some() && self.doc.layer_above(layer).is_none() {
            return Err("a track matte needs a layer directly above this one".into());
        }
        self.exec(nvp_core::SetMatte::new(layer, mode));
        Ok(())
    }

    /// Replaces the text animators of a text layer (one undo step).
    pub fn set_text_animators(
        &mut self,
        layer: LayerId,
        animators: Vec<TextAnimator>,
    ) -> Result<(), String> {
        let Some(mut data) = self.doc.text(layer).cloned() else {
            return Err("this is not a text layer".into());
        };
        let had = data.animators.len();
        data.animators = animators
            .into_iter()
            .take(nvp_core::textanim::MAX_ANIMATORS)
            .map(TextAnimator::cleaned)
            .collect();
        let now = data.animators.len();
        self.apply_text_data(layer, data, "Text animators");
        if now < had {
            // Tracks of animators that are gone.
            let mut anim = (*self.doc.anim_arc()).clone();
            for i in now..had {
                for f in 0..field::COUNT {
                    anim.remove_track(layer, Prop::TextAnim(i as u8, f));
                }
            }
            self.anim_fold_or_commit(anim);
        }
        Ok(())
    }

    /// Sets the trim of a shape's outline (`None`: the whole outline). One undo step.
    pub fn set_trim(&mut self, layer: LayerId, trim: Option<Trim>) -> Result<(), String> {
        if !self.doc.vector(layer).is_some_and(|v| v.stroke.is_some()) {
            return Err("trim paths needs a shape with an outline".into());
        }
        self.edit_shapes(&[layer], "Trim paths", |v| {
            let mut v = v.clone();
            if let Some(s) = v.stroke.as_mut() {
                s.opts.trim = trim.map(Trim::cleaned).filter(|t| !t.is_full());
            }
            v
        });
        Ok(())
    }

    /// Sets the repeater of a shape (`None`: just the shape). One undo step.
    pub fn set_repeater(&mut self, layer: LayerId, rep: Option<Repeater>) -> Result<(), String> {
        if self.doc.vector(layer).is_none() {
            return Err("a repeater needs a shape layer".into());
        }
        self.edit_shapes(&[layer], "Repeater", |v| {
            let mut v = v.clone();
            v.repeater = rep.map(Repeater::cleaned);
            v
        });
        if rep.is_none() {
            let mut anim = (*self.doc.anim_arc()).clone();
            for p in [
                Prop::RepeatCopies,
                Prop::RepeatOffset,
                Prop::RepeatRotation,
                Prop::RepeatScale,
            ] {
                anim.remove_track(layer, p);
            }
            self.anim_fold_or_commit(anim);
        }
        Ok(())
    }

    /// Records an animation change into the last undo step when it is a follow-up of it, or
    /// as its own step.
    fn anim_fold_or_commit(&mut self, data: AnimData) {
        if &data != self.doc.anim() {
            self.anim_commit("Animation", data);
        }
    }

    /// Puts a ready-made animation on layers, starting at the playhead (one undo step for all
    /// of them). Answers the layers it went on.
    pub fn anim_apply_preset(
        &mut self,
        layers: &[LayerId],
        preset: AnimPreset,
        seconds: f64,
    ) -> Result<Vec<LayerId>, String> {
        if layers.is_empty() {
            return Err("select layers to animate first".into());
        }
        for &l in layers {
            preset
                .fits(&self.doc, l)
                .map_err(|e| format!("layer {}: {e}", l.0))?;
        }
        // Text animators and trims are document settings: put them first (own steps folded at
        // the end into one).
        let steps_before = self.history.len();
        for &l in layers {
            match preset {
                AnimPreset::Typewriter => {
                    let mut a = TextAnimator {
                        shape: SelShape::Square,
                        units: SelUnits::Characters,
                        opacity: 0.0,
                        ..Default::default()
                    };
                    a.start = 0.0;
                    a.end = 1.0;
                    self.add_text_animator(l, a)?;
                }
                AnimPreset::TextRise => {
                    let a = TextAnimator {
                        shape: SelShape::RampUp,
                        units: SelUnits::Characters,
                        start: 0.0,
                        end: 0.3,
                        offset: -0.3,
                        opacity: 0.0,
                        position: [0.0, 24.0],
                        ..Default::default()
                    };
                    self.add_text_animator(l, a)?;
                }
                _ => {}
            }
        }
        let s = self.doc.anim().setup;
        let fps = s.fps;
        let start = self.anim.time;
        let span = (fps.as_f64() * seconds.clamp(0.05, 600.0)).round().max(1.0) as i64;
        let last = s.frame_count() - 1;
        let end_f = (fps.frame_at(start) + span).min(last);
        let end = fps.frame_time(end_f);
        let mid = fps.frame_time((fps.frame_at(start) + end_f) / 2);
        let mut data = (*self.doc.anim_arc()).clone();
        for &id in layers {
            // Keys ease in and out, unless `linear`.
            let key = |data: &mut AnimData, p: Prop, t: Time, v: Value, linear: Option<()>| {
                if let Some(tr) = data.track_mut(id, p) {
                    let mut k = Key::new(t, p.clamp(v));
                    if linear.is_none() {
                        NamedEase::EasyEase.apply(&mut k);
                    }
                    tr.put(k, false);
                }
            };
            let needs_xf = matches!(
                preset,
                AnimPreset::GlideIn
                    | AnimPreset::PopIn
                    | AnimPreset::BounceIn
                    | AnimPreset::SpringPop
            );
            if needs_xf && !data.has_transform(id) {
                let anchor = xform::default_anchor(&self.doc, id);
                if let Some(parts) = xform::current_parts(&self.doc, id, anchor) {
                    data.set_xf_base(id, parts);
                }
            }
            let base: XfParts = data.xf_base(id).unwrap_or_default();
            let here = super::parts_at(&data, id, base, start);
            let pos = channel(&here, Prop::Position);
            let sc = channel(&here, Prop::Scale);
            let opacity = prop::read(&self.doc, id, Prop::Opacity).map_or(1.0, |v| v[0]);
            let (w, h) = self.doc.canvas_size();
            match preset {
                AnimPreset::GlideIn => {
                    key(
                        &mut data,
                        Prop::Position,
                        start,
                        [pos[0] - w as f64 * 0.25, pos[1], 0.0, 0.0],
                        None,
                    );
                    key(&mut data, Prop::Position, end, pos, None);
                    key(&mut data, Prop::Opacity, start, one(0.0), None);
                    key(&mut data, Prop::Opacity, end, one(opacity), None);
                }
                AnimPreset::PopIn => {
                    key(
                        &mut data,
                        Prop::Scale,
                        start,
                        [0.0001, 0.0001, 0.0, 0.0],
                        None,
                    );
                    key(
                        &mut data,
                        Prop::Scale,
                        mid,
                        [sc[0] * 1.12, sc[1] * 1.12, 0.0, 0.0],
                        None,
                    );
                    key(&mut data, Prop::Scale, end, sc, None);
                }
                AnimPreset::FadeOut => {
                    key(&mut data, Prop::Opacity, start, one(opacity), None);
                    key(&mut data, Prop::Opacity, end, one(0.0), None);
                }
                AnimPreset::BounceIn => {
                    key(
                        &mut data,
                        Prop::Position,
                        start,
                        [pos[0], pos[1] - h as f64 * 0.4, 0.0, 0.0],
                        None,
                    );
                    key(&mut data, Prop::Position, end, pos, None);
                    if let Some(tr) = data.track_mut(id, Prop::Position)
                        && let Some(pre) = ease_preset("bounce_out")
                    {
                        let chosen: Vec<bool> = tr.keys.iter().map(|k| k.t == start).collect();
                        if let Some(i) = chosen.iter().position(|c| *c) {
                            nvp_core::anim::easelib::apply_to_segment(&mut tr.keys, i, 2, pre);
                        }
                    }
                }
                AnimPreset::SpringPop => {
                    key(
                        &mut data,
                        Prop::Scale,
                        start,
                        [0.0001, 0.0001, 0.0, 0.0],
                        None,
                    );
                    key(&mut data, Prop::Scale, end, sc, None);
                    if let Some(tr) = data.track_mut(id, Prop::Scale)
                        && let Some(pre) = ease_preset("spring")
                        && let Some(i) = tr.key_at(start)
                    {
                        nvp_core::anim::easelib::apply_to_segment(&mut tr.keys, i, 2, pre);
                    }
                }
                AnimPreset::DrawOn => {
                    key(&mut data, Prop::TrimEnd, start, one(0.0), None);
                    key(&mut data, Prop::TrimEnd, end, one(1.0), None);
                }
                AnimPreset::Typewriter | AnimPreset::TextRise => {
                    let n = self.doc.text(id).map_or(1, |t| t.animators.len().max(1)) - 1;
                    let (f, a, b) = if preset == AnimPreset::Typewriter {
                        (field::START, 0.0, 1.0)
                    } else {
                        (field::OFFSET, -0.3, 1.0)
                    };
                    let p = Prop::TextAnim(n as u8, f);
                    key(&mut data, p, start, one(a), Some(()));
                    key(&mut data, p, end, one(b), Some(()));
                }
            }
        }
        self.anim_commit(preset.label(), data);
        // One undo step for the settings and the keys together.
        self.fold_steps(steps_before, preset.label());
        Ok(layers.to_vec())
    }

    /// Removes text animator `i` with its keys; the keys of the animators after it follow
    /// them down (one undo step).
    pub fn remove_text_animator(&mut self, layer: LayerId, i: usize) -> Result<(), String> {
        let Some(t) = self.doc.text(layer) else {
            return Err("this is not a text layer".into());
        };
        if i >= t.animators.len() {
            return Err(format!("the text has {} animator(s)", t.animators.len()));
        }
        let n = t.animators.len();
        let mut list = t.animators.clone();
        list.remove(i);
        let before = self.history.len();
        // The tracks first, so no track ever names an animator that is not there.
        let mut anim = (*self.doc.anim_arc()).clone();
        for j in i..n {
            for f in 0..field::COUNT {
                let old = Prop::TextAnim(j as u8, f);
                let Some(tr) = anim.remove_track(layer, old) else {
                    continue;
                };
                if j > i {
                    let mut moved = tr;
                    moved.prop = Prop::TextAnim((j - 1) as u8, f);
                    anim.put_track(moved);
                }
            }
        }
        self.anim_fold_or_commit(anim);
        self.set_text_animators(layer, list)?;
        self.fold_steps(before, "Remove text animator");
        Ok(())
    }

    /// Adds a text animator to a text layer (one undo step).
    pub fn add_text_animator(&mut self, layer: LayerId, a: TextAnimator) -> Result<(), String> {
        let Some(t) = self.doc.text(layer) else {
            return Err("this is not a text layer".into());
        };
        if t.animators.len() >= nvp_core::textanim::MAX_ANIMATORS {
            return Err("this text has the most animators it can have".into());
        }
        let mut list = t.animators.clone();
        list.push(a);
        self.set_text_animators(layer, list)
    }
}
