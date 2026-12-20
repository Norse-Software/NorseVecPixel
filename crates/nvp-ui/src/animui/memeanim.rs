//! Caption animations for memes: a short list of ready-made moves (pop in, typewriter, shake,
//! slide up, pulse, wave) that the Meme window and agents put on the caption layers of a meme (or
//! on any layer, for stickers). They are ordinary keys and text animators, so they stay editable
//! on the timeline; one call is one undo step.
//!
//! * `PopIn`, `SlideUp` and `Typewriter` play once at the start and then hold.
//! * `Shake`, `Pulse` and `Wave` run through the whole length and end exactly where they began,
//!   so a looped export has no jump.
//!
//! Choosing `None` takes the animation off the layers again (they go back to where they rest).

use nvp_core::anim::{
    AnimData, AnimSetup, Key, NamedEase, PoseReport, Prop, Time, Value, XfParts, pose_into, prop,
    xform,
};
use nvp_core::textanim::{SelShape, SelUnits, TextAnimator, field};
use nvp_core::{Document, LayerId};

use crate::app::Ui;

/// The shortest and longest animation a meme gets, in seconds.
pub const MIN_SECONDS: f64 = 1.0;
pub const MAX_SECONDS: f64 = 6.0;

/// A ready-made caption animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptionAnim {
    /// Takes the animation off again.
    #[default]
    None,
    PopIn,
    Typewriter,
    Shake,
    SlideUp,
    Pulse,
    Wave,
}

impl CaptionAnim {
    pub const ALL: [CaptionAnim; 7] = [
        CaptionAnim::None,
        CaptionAnim::PopIn,
        CaptionAnim::Typewriter,
        CaptionAnim::Shake,
        CaptionAnim::SlideUp,
        CaptionAnim::Pulse,
        CaptionAnim::Wave,
    ];

    /// The ids agents use (`meme_animate`), in `ALL` order.
    pub const IDS: [&'static str; 7] = [
        "none",
        "pop_in",
        "typewriter",
        "shake",
        "slide_up",
        "pulse",
        "wave",
    ];

    pub fn id(self) -> &'static str {
        Self::IDS[Self::ALL.iter().position(|a| *a == self).unwrap_or(0)]
    }

    pub fn parse(s: &str) -> Option<CaptionAnim> {
        Self::IDS.iter().position(|i| *i == s).map(|n| Self::ALL[n])
    }

    pub fn label(self) -> &'static str {
        match self {
            CaptionAnim::None => "None",
            CaptionAnim::PopIn => "Pop in",
            CaptionAnim::Typewriter => "Typewriter",
            CaptionAnim::Shake => "Shake",
            CaptionAnim::SlideUp => "Slide up",
            CaptionAnim::Pulse => "Pulse",
            CaptionAnim::Wave => "Wave",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            CaptionAnim::None => "Take the animation off the captions",
            CaptionAnim::PopIn => "The caption grows in with a little overshoot",
            CaptionAnim::Typewriter => "The letters appear one by one",
            CaptionAnim::Shake => "The caption trembles, over and over",
            CaptionAnim::SlideUp => "The caption rises into place and fades in",
            CaptionAnim::Pulse => "The caption swells and shrinks, over and over",
            CaptionAnim::Wave => "The letters bob up and down in a wave",
        }
    }

    /// True when the animation only makes sense for text.
    pub fn text_only(self) -> bool {
        matches!(self, CaptionAnim::Typewriter | CaptionAnim::Wave)
    }

    /// True when the animation ends where it began (a loop without a jump).
    pub fn cycles(self) -> bool {
        matches!(
            self,
            CaptionAnim::Shake | CaptionAnim::Pulse | CaptionAnim::Wave
        )
    }
}

/// What `Ui::meme_animate` did.
#[derive(Clone, Debug, PartialEq)]
pub struct Animated {
    pub layers: Vec<LayerId>,
    pub frames: i64,
    pub seconds: f64,
}

fn one(v: f64) -> Value {
    [v, 0.0, 0.0, 0.0]
}

/// A repeatable pseudo-random number in -1..1 (SplitMix64), so a shake looks the same every time.
fn jitter(seed: u64, i: u64) -> f64 {
    let mut z = seed
        .wrapping_add(i.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

fn put(data: &mut AnimData, id: LayerId, p: Prop, t: Time, v: Value, easy: bool) {
    if let Some(tr) = data.track_mut(id, p) {
        let mut k = Key::new(t, p.clamp(v));
        if easy {
            NamedEase::EasyEase.apply(&mut k);
        }
        tr.put(k, false);
    }
}

impl Ui {
    /// Puts caption animation `kind` on layers (the caption boxes `boxes` of the open meme, all
    /// when empty, plus any `extra` layers). Replaces whatever animation they had. The timeline is
    /// set to `seconds` and to loop or not; the playhead goes back to the start. One undo step.
    pub fn meme_animate(
        &mut self,
        kind: CaptionAnim,
        seconds: f64,
        looped: bool,
        boxes: &[String],
        extra: &[LayerId],
    ) -> Result<Animated, String> {
        if !seconds.is_finite() {
            return Err("the length is not a number".into());
        }
        // An animated picture (frame layer) keeps its own length: the moves run over it.
        let has_clip = self.doc.anim().cel_sheets().next().is_some();
        let seconds = if has_clip {
            self.doc.anim().setup.duration.seconds().max(0.1)
        } else {
            seconds.clamp(MIN_SECONDS, MAX_SECONDS)
        };
        let mut layers: Vec<LayerId> = Vec::new();
        if extra.is_empty() || !boxes.is_empty() {
            if boxes.is_empty() {
                layers.extend(self.doc.meme_boxes().into_iter().map(|b| b.layer));
            } else {
                for b in boxes {
                    layers.push(self.meme_box(b)?.layer);
                }
            }
        }
        for l in extra {
            if self.doc.layer(*l).is_none() {
                return Err(format!("layer {} does not exist", l.0));
            }
            if !layers.contains(l) {
                layers.push(*l);
            }
        }
        if layers.is_empty() {
            return Err(
                "the open document has no caption boxes: open a meme, or name the layers".into(),
            );
        }
        for &l in &layers {
            if kind.text_only() && self.doc.text(l).is_none() {
                return Err(format!(
                    "{} needs text: layer {} is not a text layer",
                    kind.label(),
                    l.0
                ));
            }
            if kind != CaptionAnim::None && !prop::applies(&self.doc, l, Prop::Position) {
                return Err(format!("layer {} has nothing to move", l.0));
            }
        }
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let before = self.history.len();
        // 1. Back to rest: pose where the old animation ends (it ended on the resting state),
        //    then drop every track and text animator of these layers.
        let old = self.doc.anim_arc();
        if let Some(last) = old.key_times(Some(layers.as_slice())).last().copied() {
            let mut report = PoseReport::default();
            pose_into(&mut self.doc, last, &mut report);
        }
        for &l in &layers {
            if self.doc.text(l).is_some_and(|t| !t.animators.is_empty()) {
                self.set_text_animators(l, Vec::new())?;
            }
        }
        let mut data = (*self.doc.anim_arc()).clone();
        for &l in &layers {
            let props: Vec<Prop> = data.layer_tracks(l).map(|t| t.prop).collect();
            for p in props {
                data.remove_track(l, p);
            }
        }
        // 2. The timeline.
        let fps = data.setup.fps;
        let frames = ((fps.as_f64() * seconds).round() as i64).max(1);
        if kind != CaptionAnim::None && !has_clip {
            let d = fps.frame_time(frames);
            data.setup = AnimSetup {
                duration: d,
                work_start: Time::ZERO,
                work_end: d,
                loop_play: looped,
                ..data.setup
            }
            .cleaned();
        }
        // 3. The text animators (document settings, so before the keys that name them), then the
        //    keys.
        if kind == CaptionAnim::Typewriter || kind == CaptionAnim::Wave {
            for &l in &layers {
                let a = self.meme_text_animator(l, kind);
                self.add_text_animator(l, a)?;
            }
        }
        if kind != CaptionAnim::None {
            for &l in &layers {
                self.meme_keys(&mut data, l, kind, seconds)?;
            }
        }
        self.anim.time = Time::ZERO;
        self.anim_commit(&format!("Animate captions: {}", kind.label()), data);
        self.fold_steps(before, &format!("Animate captions: {}", kind.label()));
        self.anim_force_pose();
        Ok(Animated {
            layers,
            frames,
            seconds,
        })
    }

    fn meme_text_animator(&self, layer: LayerId, kind: CaptionAnim) -> TextAnimator {
        if kind == CaptionAnim::Typewriter {
            return TextAnimator {
                shape: SelShape::Square,
                units: SelUnits::Characters,
                opacity: 0.0,
                start: 0.0,
                end: 1.0,
                ..Default::default()
            };
        }
        // The wave: a travelling bump of letters lifted by a fraction of the box's height.
        let h = self
            .doc
            .frame(layer)
            .filter(|f| !f.auto_size)
            .map_or(80.0, |f| f.height);
        TextAnimator {
            shape: SelShape::Triangle,
            units: SelUnits::Characters,
            start: 0.0,
            end: 0.35,
            offset: -0.35,
            position: [0.0, -(h * 0.12).clamp(6.0, 40.0)],
            ..Default::default()
        }
    }

    fn meme_keys(
        &self,
        data: &mut AnimData,
        id: LayerId,
        kind: CaptionAnim,
        seconds: f64,
    ) -> Result<(), String> {
        let fps = data.setup.fps;
        let at = |s: f64| fps.snap(Time::from_seconds(s));
        let end = data.setup.duration;
        let needs_xf = matches!(
            kind,
            CaptionAnim::PopIn | CaptionAnim::SlideUp | CaptionAnim::Shake | CaptionAnim::Pulse
        );
        if needs_xf && !data.has_transform(id) {
            let anchor = xform::default_anchor(&self.doc, id);
            if let Some(parts) = xform::current_parts(&self.doc, id, anchor) {
                data.set_xf_base(id, parts);
            }
        }
        let base: XfParts = data.xf_base(id).unwrap_or_default();
        let (pos, sc, rot) = (base.position, base.scale, base.rotation);
        let opacity = prop::read(&self.doc, id, Prop::Opacity).map_or(1.0, |v| v[0]);
        let (w, h) = self.doc.canvas_size();
        match kind {
            CaptionAnim::None => {}
            CaptionAnim::PopIn => {
                let intro = (seconds * 0.5).min(0.5);
                put(
                    data,
                    id,
                    Prop::Scale,
                    Time::ZERO,
                    [0.0001, 0.0001, 0.0, 0.0],
                    true,
                );
                put(
                    data,
                    id,
                    Prop::Scale,
                    at(intro * 0.6),
                    [sc[0] * 1.12, sc[1] * 1.12, 0.0, 0.0],
                    true,
                );
                put(
                    data,
                    id,
                    Prop::Scale,
                    at(intro),
                    [sc[0], sc[1], 0.0, 0.0],
                    true,
                );
            }
            CaptionAnim::SlideUp => {
                let intro = (seconds * 0.5).min(0.6);
                put(
                    data,
                    id,
                    Prop::Position,
                    Time::ZERO,
                    [pos[0], pos[1] + h as f64 * 0.2, 0.0, 0.0],
                    true,
                );
                put(
                    data,
                    id,
                    Prop::Position,
                    at(intro),
                    [pos[0], pos[1], 0.0, 0.0],
                    true,
                );
                put(data, id, Prop::Opacity, Time::ZERO, one(0.0), true);
                put(data, id, Prop::Opacity, at(intro), one(opacity), true);
            }
            CaptionAnim::Typewriter => {
                let chars = self.doc.text(id).map_or(10, |t| t.text.chars().count()) as f64;
                let intro = (chars * 0.06).clamp(0.5, seconds * 0.8);
                let p = Prop::TextAnim(0, field::START);
                put(data, id, p, Time::ZERO, one(0.0), false);
                put(data, id, p, at(intro), one(1.0), false);
            }
            CaptionAnim::Wave => {
                let p = Prop::TextAnim(0, field::OFFSET);
                put(data, id, p, Time::ZERO, one(-0.35), false);
                put(data, id, p, end, one(1.0), false);
            }
            CaptionAnim::Pulse => {
                let cycles = (seconds / 0.75).round().max(1.0);
                let period = seconds / cycles;
                for c in 0..cycles as u64 {
                    let t0 = c as f64 * period;
                    put(
                        data,
                        id,
                        Prop::Scale,
                        at(t0),
                        [sc[0], sc[1], 0.0, 0.0],
                        true,
                    );
                    put(
                        data,
                        id,
                        Prop::Scale,
                        at(t0 + period / 2.0),
                        [sc[0] * 1.1, sc[1] * 1.1, 0.0, 0.0],
                        true,
                    );
                }
                put(data, id, Prop::Scale, end, [sc[0], sc[1], 0.0, 0.0], true);
            }
            CaptionAnim::Shake => {
                let reach = (w.min(h) as f64 * 0.012).max(2.0);
                let step = 2;
                let frames = fps.frame_at(end);
                let seed = 0x5EED ^ u64::from(id.0);
                let n = frames / step;
                for i in 1..n {
                    let t = fps.frame_time(i * step);
                    let (dx, dy) = (jitter(seed, i as u64 * 3), jitter(seed, i as u64 * 3 + 1));
                    put(
                        data,
                        id,
                        Prop::Position,
                        t,
                        [pos[0] + dx * reach, pos[1] + dy * reach, 0.0, 0.0],
                        false,
                    );
                    put(
                        data,
                        id,
                        Prop::Rotation,
                        t,
                        one(rot + jitter(seed, i as u64 * 3 + 2) * 1.5),
                        false,
                    );
                }
                for t in [Time::ZERO, end] {
                    put(
                        data,
                        id,
                        Prop::Position,
                        t,
                        [pos[0], pos[1], 0.0, 0.0],
                        false,
                    );
                    put(data, id, Prop::Rotation, t, one(rot), false);
                }
            }
        }
        Ok(())
    }

    /// An animated sticker: the picture gets the die-cut outline (`make_sticker`, a square canvas
    /// by default) and the whole sticker (the picture with its outline) pulses or does another
    /// loop. One undo step. Returns the sticker's group.
    pub fn meme_animated_sticker(
        &mut self,
        layer: LayerId,
        spec: &crate::stickerui::StickerSpec,
        kind: CaptionAnim,
        seconds: f64,
    ) -> Result<LayerId, String> {
        if kind.text_only() {
            return Err("a sticker moves as a whole: use pop_in, slide_up, shake or pulse".into());
        }
        let before = self.history.len();
        let made = self.make_sticker(layer, spec);
        let made = match made {
            Ok(m) => m,
            Err(e) => {
                self.undo_to(before);
                return Err(e);
            }
        };
        let target = made.group.unwrap_or(layer);
        if let Err(e) = self.meme_animate(kind, seconds, true, &[], &[target]) {
            self.undo_to(before);
            return Err(e);
        }
        self.fold_steps(before, "Animated sticker");
        Ok(target)
    }

    /// Undoes steps until the history is `len` steps long (cleaning up after a failed compound
    /// action).
    pub(crate) fn undo_to(&mut self, len: usize) {
        while self.history.len() > len {
            self.undo();
        }
    }
}

/// The length of the document's animation in frames (work area), at least one.
pub fn frames_of(doc: &Document) -> i64 {
    let (a, b) = doc.anim().setup.work_frames();
    (b - a + 1).max(1)
}
