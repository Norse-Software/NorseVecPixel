//! The animation record of a `.nvp` file (optional: a still document writes none, and older
//! programs ignore it and show the frame the fields were saved at).
//!
//! Numbers are kept as written; `AnimData::from_parts` and `Document::load_anim` make them safe
//! (sorted unique keys, finite values, caps, tracks of missing layers dropped).

use nvp_core::LayerId;
use nvp_core::anim::{
    AnimData, AnimSetup, CelSheet, Ease, EaseShape, Exposure, Fps, Interp, Key, LoopMode, Marker,
    Modifier, Prop, ShapeKey, ShapeTarget, ShapeTrack, Time, TimeMap, Track, XfParts,
};
use serde::{Deserialize, Serialize};

/// Most tracks read from a file (more are ignored; `from_parts` caps again).
const MAX_READ_TRACKS: usize = nvp_core::anim::MAX_TRACKS;

#[derive(Serialize, Deserialize, Default)]
pub(super) struct AnimRec {
    /// Format version of this record.
    #[serde(default)]
    version: u32,
    fps: (u32, u32),
    duration: i64,
    work: (i64, i64),
    #[serde(default)]
    loop_play: bool,
    #[serde(default)]
    tracks: Vec<TrackRec>,
    /// Static transform channels: layer, anchor, position, scale, rotation, skew.
    #[serde(default)]
    xf: Vec<XfRec>,
    /// Sound clips; each file's bytes are the entry `audio/<id>.<ext>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) audio: Vec<AudioRec>,
    /// Layers turned along their motion path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    orient: Vec<u32>,
    /// Shape tracks (path morph).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shapes: Vec<ShapeTrackRec>,
    /// Own clocks of layers and clips (time remap, stretch, reverse, freeze, loops).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    clocks: Vec<ClockRec>,
    /// Exposure sheets of frame layers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cels: Vec<CelRec>,
    /// Markers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    markers: Vec<MarkerRec>,
    /// The comp's motion blur: on, shutter angle, shutter phase, samples. Older files: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_blur: Option<(bool, f32, f32, u32)>,
}

/// The clock of a layer: offset, speed, reverse, loop mode word, length, freeze time, remap keys.
#[derive(Serialize, Deserialize)]
struct ClockRec {
    layer: u32,
    offset: i64,
    speed: f64,
    #[serde(default)]
    reverse: bool,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    length: i64,
    #[serde(default)]
    freeze: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    remap: Vec<KeyRec>,
    /// Posterize time, steps per second (0 = off; older files have none).
    #[serde(default, skip_serializing_if = "is_zero")]
    posterize: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// An exposure sheet: frame layer, then (time, cel layer or blank) per exposure.
#[derive(Serialize, Deserialize)]
struct CelRec {
    layer: u32,
    exposures: Vec<(i64, Option<u32>)>,
}

/// A marker: id, time, length, name, colour index, layer (none = the timeline's).
#[derive(Serialize, Deserialize)]
struct MarkerRec(u32, i64, i64, String, u8, Option<u32>);

fn key_rec(k: &Key) -> KeyRec {
    KeyRec(
        k.t.0,
        k.v,
        (k.inn.code(), k.out.code()),
        (k.ease_in.speed, k.ease_in.influence),
        (k.ease_out.speed, k.ease_out.influence),
        k.steps,
        k.tan_in,
        k.tan_out,
    )
}

fn key_of(k: &KeyRec) -> Key {
    Key {
        t: Time(k.0),
        v: k.1,
        inn: Interp::from_code(k.2.0),
        out: Interp::from_code(k.2.1),
        ease_in: Ease {
            speed: k.3.0,
            influence: k.3.1,
        },
        ease_out: Ease {
            speed: k.4.0,
            influence: k.4.1,
        },
        steps: k.5,
        tan_in: k.6,
        tan_out: k.7,
        shape: EaseShape::None,
    }
}

/// A sound clip: the file's bytes are stored as their own entry (see `entry`).
#[derive(Serialize, Deserialize, Clone)]
pub(super) struct AudioRec {
    pub(super) id: u32,
    pub(super) name: String,
    /// The sound file's name and extension.
    pub(super) file: (String, String),
    pub(super) start: i64,
    pub(super) offset: i64,
    #[serde(default)]
    pub(super) length: Option<i64>,
    #[serde(default)]
    pub(super) gain_db: f32,
    #[serde(default)]
    pub(super) muted: bool,
}

impl AudioRec {
    /// The entry holding the sound file of clip `id`.
    pub(super) fn entry(&self) -> String {
        let ext: String = self
            .file
            .1
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect();
        format!(
            "audio/{}.{}",
            self.id,
            if ext.is_empty() { "bin" } else { &ext }
        )
    }

    pub(super) fn of(c: &nvp_core::anim::AudioClip) -> AudioRec {
        AudioRec {
            id: c.id,
            name: c.name.clone(),
            file: (c.data.name.clone(), c.data.ext.clone()),
            start: c.start.0,
            offset: c.offset.0,
            length: c.length.map(|l| l.0),
            gain_db: c.gain_db,
            muted: c.muted,
        }
    }

    pub(super) fn to_clip(&self, bytes: Vec<u8>) -> nvp_core::anim::AudioClip {
        let data =
            nvp_core::anim::AudioData::new(&self.file.0, &self.file.1, std::sync::Arc::from(bytes));
        nvp_core::anim::AudioClip {
            id: self.id,
            name: self.name.clone(),
            data: std::sync::Arc::new(data),
            start: Time(self.start),
            offset: Time(self.offset),
            length: self.length.map(Time),
            gain_db: self.gain_db,
            muted: self.muted,
        }
        .cleaned()
    }
}

/// An analytic ease: kind, direction, two numbers (`EaseShape::parts`).
type ShapeRec = (u8, u8, f32, f32);

#[derive(Serialize, Deserialize)]
struct ShapeTrackRec {
    layer: u32,
    target: String,
    keys: Vec<ShapeKeyRec>,
    #[serde(default = "yes")]
    enabled: bool,
}

/// A shape key: time, paths, (in, out), ease in, ease out, steps, analytic ease.
#[derive(Serialize, Deserialize)]
struct ShapeKeyRec(
    i64,
    Vec<(bool, Vec<super::NodeRec>)>,
    (u8, u8),
    (f64, f64),
    (f64, f64),
    u16,
    ShapeRec,
);

/// Layer, anchor, position, scale, rotation, skew.
type XfRec = (u32, [f64; 2], [f64; 2], [f64; 2], f64, f64);

#[derive(Serialize, Deserialize)]
struct TrackRec {
    layer: u32,
    prop: String,
    keys: Vec<KeyRec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    modifiers: Vec<(String, Vec<f64>, bool)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expression: Option<String>,
    /// A switched-off expression (kept).
    #[serde(default, skip_serializing_if = "is_false")]
    expression_off: bool,
    #[serde(default = "yes")]
    enabled: bool,
    /// Analytic eases of keys: key number, then the ease.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shapes: Vec<(u32, ShapeRec)>,
}

fn yes() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A key: time, value, (in, out) interpolation codes, ease in (speed, influence), ease out,
/// steps, spatial tangents in and out.
#[derive(Serialize, Deserialize)]
struct KeyRec(
    i64,
    [f64; 4],
    (u8, u8),
    (f64, f64),
    (f64, f64),
    u16,
    [f64; 2],
    [f64; 2],
);

impl AnimRec {
    /// The record of a document's animation; `None` for a still document.
    pub(super) fn of(data: &AnimData) -> Option<AnimRec> {
        if data.is_empty()
            && !data.has_audio()
            && !data.has_time_maps()
            && data.markers().is_empty()
            && data.setup == AnimSetup::default()
        {
            return None;
        }
        let s = data.setup;
        Some(AnimRec {
            version: 1,
            fps: (s.fps.num, s.fps.den),
            duration: s.duration.0,
            work: (s.work_start.0, s.work_end.0),
            loop_play: s.loop_play,
            motion_blur: (s.motion_blur != nvp_core::MotionBlur::default()).then_some((
                s.motion_blur.on,
                s.motion_blur.angle,
                s.motion_blur.phase,
                s.motion_blur.samples,
            )),
            tracks: data
                .tracks()
                .map(|t| TrackRec {
                    layer: t.layer.0,
                    prop: t.prop.id(),
                    keys: t
                        .keys
                        .iter()
                        .map(|k| {
                            KeyRec(
                                k.t.0,
                                k.v,
                                (k.inn.code(), k.out.code()),
                                (k.ease_in.speed, k.ease_in.influence),
                                (k.ease_out.speed, k.ease_out.influence),
                                k.steps,
                                k.tan_in,
                                k.tan_out,
                            )
                        })
                        .collect(),
                    modifiers: t
                        .modifiers
                        .iter()
                        .map(|m| (m.kind.clone(), m.params.clone(), m.enabled))
                        .collect(),
                    expression: t.expression.clone(),
                    expression_off: t.expression.is_some() && !t.expression_on,
                    enabled: t.enabled,
                    shapes: t
                        .keys
                        .iter()
                        .enumerate()
                        .filter(|(_, k)| k.shape != EaseShape::None)
                        .map(|(i, k)| (i as u32, k.shape.parts()))
                        .collect(),
                })
                .collect(),
            orient: data.oriented_layers().map(|l| l.0).collect(),
            shapes: data
                .shape_tracks()
                .map(|t| ShapeTrackRec {
                    layer: t.layer.0,
                    target: t.target.id().to_string(),
                    keys: t
                        .keys
                        .iter()
                        .map(|k| {
                            ShapeKeyRec(
                                k.t.0,
                                super::paths_rec(&k.paths),
                                (k.inn.code(), k.out.code()),
                                (k.ease_in.speed, k.ease_in.influence),
                                (k.ease_out.speed, k.ease_out.influence),
                                k.steps,
                                k.shape.parts(),
                            )
                        })
                        .collect(),
                    enabled: t.enabled,
                })
                .collect(),
            xf: data
                .xf_bases()
                .map(|(id, p)| (id.0, p.anchor, p.position, p.scale, p.rotation, p.skew))
                .collect(),
            audio: data.audio().iter().map(AudioRec::of).collect(),
            clocks: data
                .time_mapped_layers()
                .map(|(l, m)| ClockRec {
                    layer: l.0,
                    offset: m.offset.0,
                    speed: m.speed,
                    reverse: m.reverse,
                    mode: m.mode.word().to_string(),
                    length: m.length.0,
                    freeze: m.freeze.map(|f| f.0),
                    remap: m.remap.iter().map(key_rec).collect(),
                    posterize: m.posterize,
                })
                .collect(),
            cels: data
                .cel_sheets()
                .map(|(l, s)| CelRec {
                    layer: l.0,
                    exposures: s
                        .exposures
                        .iter()
                        .map(|e| (e.t.0, e.cel.map(|c| c.0)))
                        .collect(),
                })
                .collect(),
            markers: data
                .markers()
                .iter()
                .map(|m| {
                    MarkerRec(
                        m.id,
                        m.t.0,
                        m.duration.0,
                        m.name.clone(),
                        m.colour,
                        m.layer.map(|l| l.0),
                    )
                })
                .collect(),
        })
    }

    /// Back to animation data (made safe by `from_parts`). Tracks with an unknown property id
    /// (a newer program) are skipped.
    pub(super) fn to_data(&self) -> AnimData {
        let setup = AnimSetup {
            fps: Fps {
                num: self.fps.0,
                den: self.fps.1,
            },
            duration: Time(self.duration),
            work_start: Time(self.work.0),
            work_end: Time(self.work.1),
            loop_play: self.loop_play,
            motion_blur: self.motion_blur.map_or_else(
                Default::default,
                |(on, angle, phase, samples)| {
                    nvp_core::MotionBlur {
                        on,
                        angle,
                        phase,
                        samples,
                    }
                    .cleaned()
                },
            ),
        };
        let tracks = self
            .tracks
            .iter()
            .take(MAX_READ_TRACKS)
            .filter_map(|t| {
                let prop = Prop::parse(&t.prop)?;
                let mut tr = Track::new(LayerId(t.layer), prop);
                tr.enabled = t.enabled;
                tr.expression = t.expression.clone();
                tr.expression_on = !t.expression_off;
                tr.modifiers = t
                    .modifiers
                    .iter()
                    .take(nvp_core::anim::MAX_MODIFIERS)
                    .map(|(kind, params, enabled)| Modifier {
                        kind: kind.clone(),
                        params: params.iter().take(64).copied().collect(),
                        enabled: *enabled,
                    })
                    .collect();
                tr.keys = t
                    .keys
                    .iter()
                    .take(nvp_core::anim::MAX_KEYS)
                    .map(|k| Key {
                        t: Time(k.0),
                        v: k.1,
                        inn: Interp::from_code(k.2.0),
                        out: Interp::from_code(k.2.1),
                        ease_in: Ease {
                            speed: k.3.0,
                            influence: k.3.1,
                        },
                        ease_out: Ease {
                            speed: k.4.0,
                            influence: k.4.1,
                        },
                        steps: k.5,
                        tan_in: k.6,
                        tan_out: k.7,
                        shape: EaseShape::None,
                    })
                    .collect();
                for &(i, (kind, dir, a, b)) in t.shapes.iter().take(nvp_core::anim::MAX_KEYS) {
                    if let Some(k) = tr.keys.get_mut(i as usize) {
                        k.shape = EaseShape::from_parts(kind, dir, a, b);
                    }
                }
                Some(tr)
            })
            .collect();
        let xf = self
            .xf
            .iter()
            .map(|&(id, anchor, position, scale, rotation, skew)| {
                (
                    LayerId(id),
                    XfParts {
                        anchor,
                        position,
                        scale,
                        rotation,
                        skew,
                    },
                )
            })
            .collect();
        let shapes = self
            .shapes
            .iter()
            .take(MAX_READ_TRACKS)
            .filter_map(|t| {
                let target = ShapeTarget::parse(&t.target)?;
                let mut tr = ShapeTrack::new(LayerId(t.layer), target);
                tr.enabled = t.enabled;
                tr.keys = t
                    .keys
                    .iter()
                    .take(nvp_core::anim::morph::MAX_SHAPE_KEYS)
                    .map(|k| {
                        let mut key = ShapeKey::new(Time(k.0), super::paths_of(&k.1));
                        key.inn = Interp::from_code(k.2.0);
                        key.out = Interp::from_code(k.2.1);
                        key.ease_in = Ease {
                            speed: k.3.0,
                            influence: k.3.1,
                        };
                        key.ease_out = Ease {
                            speed: k.4.0,
                            influence: k.4.1,
                        };
                        key.steps = k.5;
                        key.shape = EaseShape::from_parts(k.6.0, k.6.1, k.6.2, k.6.3);
                        key
                    })
                    .collect();
                Some(tr)
            })
            .collect();
        let orient = self
            .orient
            .iter()
            .take(MAX_READ_TRACKS)
            .map(|&l| LayerId(l))
            .collect();
        let mut data = AnimData::from_all(setup, tracks, xf, shapes, orient);
        for c in self.clocks.iter().take(nvp_core::anim::clip::MAX_TIME_MAPS) {
            let map = TimeMap {
                offset: Time(c.offset),
                speed: c.speed,
                reverse: c.reverse,
                mode: LoopMode::parse(&c.mode).unwrap_or_default(),
                length: Time(c.length),
                freeze: c.freeze.map(Time),
                remap: c
                    .remap
                    .iter()
                    .take(nvp_core::anim::clip::MAX_REMAP_KEYS)
                    .map(key_of)
                    .collect(),
                posterize: c.posterize,
            };
            data.set_time_map(LayerId(c.layer), Some(map));
        }
        for c in self
            .cels
            .iter()
            .take(nvp_core::anim::clip::MAX_FRAME_LAYERS)
        {
            let sheet = CelSheet {
                exposures: c
                    .exposures
                    .iter()
                    .take(nvp_core::anim::clip::MAX_EXPOSURES)
                    .map(|&(t, cel)| Exposure {
                        t: Time(t),
                        cel: cel.map(LayerId),
                    })
                    .collect(),
            };
            data.set_cel_sheet(LayerId(c.layer), Some(sheet));
        }
        data.load_markers(
            self.markers
                .iter()
                .take(nvp_core::anim::clip::MAX_MARKERS)
                .map(|m| Marker {
                    id: m.0,
                    t: Time(m.1),
                    duration: Time(m.2),
                    name: m.3.clone(),
                    colour: m.4,
                    layer: m.5.map(LayerId),
                })
                .collect(),
        );
        data
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use nvp_core::anim::{AnimData, Key, NamedEase, Prop, Time, XfParts};
    use nvp_core::{Document, LayerKind};

    fn bytes(doc: &Document) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        super::super::write_to(&mut out, doc, true).unwrap();
        out.into_inner()
    }

    fn read(b: &[u8]) -> Document {
        super::super::load_from(Cursor::new(b.to_vec()), true).unwrap()
    }

    fn animated() -> (Document, nvp_core::LayerId) {
        let mut doc = Document::new(64, 32, 72.0);
        let id = doc.add_layer(None, "Logo", LayerKind::Pixel).unwrap();
        let mut a = AnimData::default();
        a.setup.fps = nvp_core::anim::Fps {
            num: 30000,
            den: 1001,
        };
        a.set_xf_base(
            id,
            XfParts {
                anchor: [4.0, 2.0],
                ..Default::default()
            },
        );
        let t = a.track_mut(id, Prop::Position).unwrap();
        let mut k = Key::new(Time::ZERO, [1.0, 2.0, 0.0, 0.0]);
        k.tan_out = [3.0, -4.0];
        NamedEase::EasyEase.apply(&mut k);
        t.put(k, false);
        t.put(
            Key::new(Time::from_seconds(1.0), [10.0, 20.0, 0.0, 0.0]),
            false,
        );
        t.expression = Some("time * 2".into());
        t.modifiers.push(nvp_core::anim::Modifier {
            kind: "wiggle".into(),
            params: vec![2.0, 5.0],
            enabled: false,
        });
        let o = a.track_mut(id, Prop::Opacity).unwrap();
        let mut h = Key::new(Time::ZERO, [1.0, 0.0, 0.0, 0.0]);
        NamedEase::Steps(3).apply(&mut h);
        o.put(h, false);
        o.put(Key::new(Time::from_seconds(2.0), [0.0; 4]), false);
        doc.set_anim(Arc::new(a));
        (doc, id)
    }

    #[test]
    fn animation_survives_a_save_and_load() {
        let (doc, id) = animated();
        let back = read(&bytes(&doc));
        assert_eq!(back.anim(), doc.anim());
        let t = back.anim().track(id, Prop::Position).unwrap();
        assert_eq!(t.expression.as_deref(), Some("time * 2"));
        assert_eq!(t.modifiers.len(), 1);
        assert_eq!(back.anim().setup.fps.den, 1001);
        assert_eq!(back.anim().xf_base(id).unwrap().anchor, [4.0, 2.0]);
    }

    #[test]
    fn still_documents_write_no_record_and_load_without_one() {
        let doc = Document::new(8, 8, 72.0);
        assert!(super::AnimRec::of(doc.anim()).is_none());
        let back = read(&bytes(&doc));
        assert!(back.anim().is_empty());
    }

    #[test]
    fn an_older_reader_ignores_the_record_and_hostile_records_are_made_safe() {
        // A reader that knows nothing of animation (a struct without the field) still reads it.
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct Old {
            dpi: f64,
        }
        #[derive(serde::Serialize)]
        struct New {
            dpi: f64,
            anim: super::AnimRec,
        }
        let (doc, _) = animated();
        let rec = super::AnimRec::of(doc.anim()).unwrap();
        let mut cbor = Vec::new();
        ciborium::into_writer(
            &New {
                dpi: 72.0,
                anim: rec,
            },
            &mut cbor,
        )
        .unwrap();
        let old: Old = ciborium::from_reader(cbor.as_slice()).unwrap();
        assert_eq!(old.dpi, 72.0);
        // Hostile numbers: NaN values, absurd times, unknown properties, a zero frame rate.
        let mut bad = super::AnimRec::of(doc.anim()).unwrap();
        bad.fps = (0, 0);
        bad.duration = i64::MIN;
        bad.work = (i64::MAX, i64::MIN);
        bad.tracks[0].prop = "not/a/prop".into();
        bad.tracks[1].keys[0].0 = i64::MAX;
        bad.tracks[1].keys[0].1 = [f64::NAN; 4];
        bad.xf.push((
            9999,
            [f64::NAN; 2],
            [0.0; 2],
            [0.0; 2],
            f64::INFINITY,
            1e300,
        ));
        let data = bad.to_data();
        assert!(data.track_count() <= 1);
        for t in data.tracks() {
            assert!(t.keys.iter().all(|k| k.v.iter().all(|v| v.is_finite())));
        }
        assert!(data.setup.fps.num > 0);
        assert!(data.xf_base(nvp_core::LayerId(9999)).is_none());
    }

    #[test]
    fn sound_clips_travel_with_the_document_and_a_missing_file_only_drops_its_clip() {
        use nvp_core::anim::{AudioClip, AudioData};
        let mut doc = Document::new(16, 16, 72.0);
        let mut a = AnimData::default();
        let wav: Vec<u8> = crate::audio::encode_wav16(&[0.25, -0.25, 0.5, -0.5], 2, 48_000);
        let mut c = AudioClip::new(
            0,
            Arc::new(AudioData::new("beat.wav", "wav", Arc::from(wav.clone()))),
        );
        c.start = Time::from_seconds(1.5);
        c.offset = Time::from_seconds(0.25);
        c.length = Some(Time::from_seconds(2.0));
        c.gain_db = -6.0;
        c.muted = true;
        let id = a.add_audio(c).unwrap();
        a.add_audio(AudioClip::new(
            0,
            Arc::new(AudioData::new(
                "other.mp3",
                "mp3",
                Arc::from(vec![1u8, 2, 3]),
            )),
        ))
        .unwrap();
        doc.set_anim(Arc::new(a));
        let b = bytes(&doc);
        let back = read(&b);
        assert_eq!(back.anim().audio(), doc.anim().audio());
        let got = back.anim().audio_clip(id).unwrap();
        assert_eq!(&*got.data.bytes, wav.as_slice());
        assert!(got.muted && got.gain_db == -6.0);
        // A file whose sound entry is gone opens without that clip.
        let mut zip = zip::ZipArchive::new(Cursor::new(b)).unwrap();
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let e = zip.by_index_raw(i).unwrap();
            if e.name().ends_with(".mp3") {
                continue;
            }
            out.raw_copy_file(e).unwrap();
        }
        let back = read(&out.finish().unwrap().into_inner());
        assert_eq!(back.anim().audio().len(), 1);
        assert_eq!(back.anim().audio()[0].id, id);
    }

    #[test]
    fn pro_animation_and_its_document_settings_survive_a_save_and_load() {
        use nvp_core::anim::{EaseDir, EaseShape, ShapeTarget};
        use nvp_core::{
            MaskShape, MatteMode, Node, Paint, Repeater, StrokeStyle, SubPath, TextAnimator, Trim,
            VectorData,
        };
        let n = |x: f32, y: f32| Node {
            x,
            y,
            h_in: None,
            h_out: Some((x + 1.0, y)),
            hide_edge: false,
        };
        let sq = |o: f32| SubPath {
            closed: true,
            nodes: vec![
                n(o, o),
                n(o + 10.0, o),
                n(o + 10.0, o + 10.0),
                n(o, o + 10.0),
            ],
        };
        let (mut doc, id) = animated();
        // A shape with a trimmed outline and a repeater.
        let mut stroke = StrokeStyle::solid([0, 0, 0, 255], 2.0);
        stroke.opts.trim = Some(Trim {
            start: 0.1,
            end: 0.6,
            offset: 0.25,
        });
        let v = VectorData {
            paths: vec![sq(2.0)],
            fill: Some(Paint::Solid([255, 0, 0, 255])),
            stroke: Some(stroke),
            repeater: Some(Repeater {
                copies: 4.0,
                offset: (12.0, 3.0),
                rotation: 15.0,
                scale: 0.9,
            }),
            ..Default::default()
        };
        let shape = doc.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
        doc.replace_vector(shape, Some(v.clone())).unwrap();
        // A mask recipe and a matte on the first layer.
        if let Some(l) = doc.layer_mut(id) {
            l.mask_shape = Some(Box::new(MaskShape {
                paths: vec![sq(1.0)],
                expansion: -3.0,
                feather: 2.5,
                opacity: 0.75,
                invert: true,
            }));
            l.matte = Some(MatteMode::LumaInverted);
        }
        // Text animators.
        let mut td = nvp_core::TextData {
            text: "Hey".into(),
            ..Default::default()
        };
        td.animators.push(TextAnimator {
            shape: nvp_core::SelShape::Smooth,
            units: nvp_core::SelUnits::Words,
            position: [3.0, -4.0],
            colour: [1.0, 0.5, 0.0, 0.5],
            blur: 2.0,
            ..Default::default()
        });
        let text = doc.add_layer(None, "T", LayerKind::Pixel).unwrap();
        doc.replace_text(text, Some(td.clone())).unwrap();
        // Shape keys, orient and an analytic ease.
        let mut a = (*doc.anim_arc()).clone();
        if let Some(t) = a.shape_track_mut(shape, ShapeTarget::Path) {
            t.put(nvp_core::anim::Time::ZERO, vec![sq(2.0)]);
            t.put(nvp_core::anim::Time::from_seconds(1.0), vec![sq(9.0)]);
            t.keys[0].shape = EaseShape::Spring {
                frequency: 2.0,
                damping: 0.4,
                dir: EaseDir::InOut,
            };
        }
        a.set_orient(id, true);
        if let Some(tr) = a.track_mut(id, Prop::Position) {
            tr.keys[0].shape = EaseShape::Bounce {
                bounces: 3.0,
                restitution: 0.5,
                dir: EaseDir::Out,
            };
        }
        doc.set_anim(Arc::new(a));
        let back = read(&bytes(&doc));
        assert_eq!(
            back.anim(),
            doc.anim(),
            "tracks, shape tracks, orient and eases"
        );
        assert_eq!(back.vector(shape).unwrap().repeater, v.repeater);
        assert_eq!(
            back.vector(shape)
                .unwrap()
                .stroke
                .as_ref()
                .unwrap()
                .opts
                .trim,
            v.stroke.as_ref().unwrap().opts.trim
        );
        let l = back.layer(id).unwrap();
        assert_eq!(l.matte, Some(MatteMode::LumaInverted));
        assert_eq!(l.mask_shape, doc.layer(id).unwrap().mask_shape);
        assert_eq!(back.text(text).unwrap().animators, td.animators);
    }

    #[test]
    fn clocks_cels_and_markers_survive_a_save_and_hostile_ones_are_made_safe() {
        use nvp_core::anim::{CelSheet, LoopMode, Marker, TimeMap};
        let mut doc = Document::new(16, 16, 72.0);
        let f = doc.add_layer(None, "Walk", LayerKind::Group).unwrap();
        let c1 = doc.add_layer(Some(f), "Cel 1", LayerKind::Pixel).unwrap();
        let c2 = doc.add_layer(Some(f), "Cel 2", LayerKind::Pixel).unwrap();
        let mut a = AnimData::default();
        let mut sheet = CelSheet::default();
        sheet.set(Time::ZERO, Some(c1));
        sheet.set(Time::from_seconds(0.1), None);
        sheet.set(Time::from_seconds(0.2), Some(c2));
        a.set_cel_sheet(f, Some(sheet));
        let mut remap = vec![
            Key::new(Time::ZERO, [0.0; 4]),
            Key::new(Time::from_seconds(2.0), [1.0, 0.0, 0.0, 0.0]),
        ];
        NamedEase::EasyEase.apply(&mut remap[1]);
        a.set_time_map(
            f,
            Some(TimeMap {
                offset: Time::from_seconds(0.5),
                speed: 0.5,
                reverse: true,
                mode: LoopMode::PingPong,
                length: Time::from_seconds(3.0),
                freeze: None,
                posterize: 12.0,
                remap,
            }),
        );
        a.set_time_map(
            c1,
            Some(TimeMap {
                freeze: Some(Time::from_seconds(1.0)),
                ..Default::default()
            }),
        );
        a.add_marker(Marker {
            duration: Time::from_seconds(1.0),
            colour: 4,
            ..Marker::new(Time::from_seconds(1.5), "Chorus")
        });
        a.add_marker(Marker {
            layer: Some(c2),
            ..Marker::new(Time::ZERO, "Hit")
        });
        doc.set_anim(Arc::new(a));
        let back = read(&bytes(&doc));
        assert_eq!(back.anim(), doc.anim());
        // Only markers: still a record (a still document with chapters keeps them).
        let mut d2 = Document::new(8, 8, 72.0);
        let mut a2 = AnimData::default();
        a2.add_marker(Marker::new(Time::ZERO, "Start"));
        d2.set_anim(Arc::new(a2));
        assert_eq!(read(&bytes(&d2)).anim().markers().len(), 1);
        // Hostile: clocks and sheets of missing or wrong layers, absurd numbers.
        let mut bad = super::AnimRec::of(doc.anim()).unwrap();
        bad.clocks.push(super::ClockRec {
            layer: 9999,
            offset: i64::MAX,
            speed: f64::NAN,
            posterize: f64::INFINITY,
            reverse: true,
            mode: "sideways".into(),
            length: -1,
            freeze: Some(i64::MIN),
            remap: Vec::new(),
        });
        bad.cels.push(super::CelRec {
            layer: c1.0,
            exposures: vec![(i64::MIN, Some(77)), (i64::MAX, None)],
        });
        bad.markers.push(super::MarkerRec(
            1,
            -5,
            i64::MAX,
            "x".repeat(5000),
            200,
            Some(4242),
        ));
        let mut d3 = doc.clone();
        d3.load_anim(bad.to_data());
        let an = d3.anim();
        assert!(an.time_map(nvp_core::LayerId(9999)).is_none());
        assert!(!an.is_frame_layer(c1), "a pixel layer is no frame layer");
        assert!(
            an.markers()
                .iter()
                .all(|m| m.name.len() <= 200 && m.t.0 >= 0)
        );
        assert!(
            an.markers()
                .iter()
                .all(|m| m.layer != Some(nvp_core::LayerId(4242)))
        );
    }
}

#[cfg(test)]
mod space_tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use nvp_core::anim::AnimData;
    use nvp_core::space3d::{Camera, LayerSpace, Light, LightKind, MotionBlur};
    use nvp_core::{Document, LayerKind};

    fn bytes(doc: &Document) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        super::super::write_to(&mut out, doc, true).unwrap();
        out.into_inner()
    }

    fn read(b: &[u8]) -> Document {
        super::super::load_from(Cursor::new(b.to_vec()), true).unwrap()
    }

    /// 3D settings, cameras, lights and the comp's motion blur survive a save; settings that
    /// do not fit their layer (a camera on a pixel layer, 3D on a group) are dropped, and
    /// hostile numbers are cleaned.
    #[test]
    fn space_settings_survive_a_save_and_hostile_ones_are_cleaned() {
        let mut doc = Document::new(64, 32, 72.0);
        let id = doc.add_layer(None, "Card", LayerKind::Pixel).unwrap();
        let cam = doc.add_layer(None, "Camera", LayerKind::Group).unwrap();
        let light = doc.add_layer(None, "Light", LayerKind::Group).unwrap();
        let odd = doc.add_layer(None, "Odd", LayerKind::Pixel).unwrap();
        let card = LayerSpace {
            three_d: true,
            motion_blur: true,
            z: 40.0,
            x_rotation: 10.0,
            y_rotation: -20.0,
            orientation: [1.0, 2.0, 3.0],
            anchor_z: 5.0,
            lit: false,
            ..Default::default()
        };
        doc.set_space(id, Some(card.clone()));
        let mut c = Camera::for_canvas(64, 32);
        c.dof = true;
        c.focus = 300.0;
        c.target = Some([1.0, 2.0, 3.0]);
        doc.set_space(
            cam,
            Some(LayerSpace {
                z: -100.0,
                camera: Some(c),
                ..Default::default()
            }),
        );
        let mut l = Light::new(LightKind::Spot, [0.0, 0.0, 0.0]);
        l.intensity = 2.0;
        doc.set_space(
            light,
            Some(LayerSpace {
                light: Some(l),
                ..Default::default()
            }),
        );
        doc.layer_mut(odd).unwrap().space = Some(Box::new(LayerSpace {
            z: f32::NAN,
            three_d: true,
            camera: Some(Camera::for_canvas(64, 32)),
            ..Default::default()
        }));
        let mut a = AnimData::default();
        a.setup.motion_blur = MotionBlur {
            on: true,
            angle: 270.0,
            phase: -45.0,
            samples: 9,
        };
        doc.set_anim(Arc::new(a));
        let back = read(&bytes(&doc));
        assert_eq!(back.space(id), Some(&card));
        assert_eq!(back.space(cam).unwrap().camera, Some(c));
        assert_eq!(
            back.space(light).unwrap().light.unwrap().kind,
            LightKind::Spot
        );
        let o = back.space(odd).unwrap();
        assert!(o.camera.is_none(), "a pixel layer is no camera");
        assert!(o.z.is_finite());
        assert_eq!(back.anim().setup.motion_blur, doc.anim().setup.motion_blur);
        // A plain document writes no space at all.
        let plain = Document::new(8, 8, 72.0);
        assert_eq!(
            read(&bytes(&plain)).anim().setup.motion_blur,
            MotionBlur::default()
        );
    }
}
