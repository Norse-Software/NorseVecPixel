//! Reads a Lottie JSON file into a document (the subset in docs/TEMPLATES.md). Everything is
//! checked and capped: sizes, counts, nesting of precompositions (cycles are refused), numbers
//! that are not finite. Pictures are only taken from `data:` addresses inside the file; a file
//! that points at other files or addresses gets a note and nothing is read.
//!
//! Shapes, text and masks get no pixels here (this crate does not draw shapes): the answer lists
//! the layers the program must draw (`repaint`) and the ones whose mask it must draw
//! (`remask`). Mask paths are given in the layer's content space, which equals its pixel grid
//! until the layer is drawn (the program moves them when drawing moves the grid).

use std::collections::HashMap;

use nvp_core::anim::{
    AnimData, AnimSetup, Ease, Fps, Interp, Key, Prop, ShapeKey, ShapeTarget, ShapeTrack, Time,
    Track, XfParts, xform,
};
use nvp_core::maskshape::{MaskShape, MatteMode};
use nvp_core::vector::{Extra, GradientStop, Spread};
use nvp_core::{
    Command, Document, FillRule, LayerId, LayerKind, LineCap, LineJoin, Node, Paint, StrokeStyle,
    SubPath, TextData, TiledImage, Transform, VectorData,
};
use serde_json::Value;

use super::{blend_of, segment_distance};
use crate::IoError;

/// Largest file read.
pub const MAX_FILE: u64 = 64 << 20;
/// Most layers made from one file.
pub const MAX_LAYERS: usize = 4000;
/// Deepest nesting of precompositions.
pub const MAX_DEPTH: usize = 16;
/// Most keys read for one property.
pub const MAX_KEYS: usize = 10_000;
/// Most points of one path.
pub const MAX_VERTICES: usize = 20_000;
/// Largest canvas side.
pub const MAX_SIDE: f64 = 30_000.0;
/// Most pixels of one embedded picture.
pub const MAX_PICTURE_PIXELS: u64 = 64_000_000;

/// A file read into a document.
pub struct Imported {
    pub doc: Document,
    /// What was left out or changed, and why.
    pub notes: Vec<String>,
    /// Shape and text layers whose pixels the program must draw.
    pub repaint: Vec<LayerId>,
    /// Layers whose mask (from `mask_shape`) the program must draw.
    pub remask: Vec<LayerId>,
}

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

fn num(v: &Value) -> Option<f64> {
    let x = match v {
        Value::Number(n) => n.as_f64()?,
        Value::Array(a) => num(a.first()?)?,
        _ => return None,
    };
    x.is_finite().then_some(x)
}

/// A number list (a value of several dimensions); a plain number is a list of one.
fn nums(v: &Value) -> Vec<f64> {
    match v {
        Value::Number(_) => num(v).into_iter().collect(),
        Value::Array(a) => a.iter().take(64).map(|x| num(x).unwrap_or(0.0)).collect(),
        _ => Vec::new(),
    }
}

/// The still value of a property, or the first key's value of an animated one.
fn first_value(p: &Value) -> Vec<f64> {
    match p.get("k") {
        Some(Value::Array(a)) if a.first().is_some_and(|x| x.get("t").is_some()) => a
            .first()
            .and_then(|x| x.get("s"))
            .map(nums)
            .unwrap_or_default(),
        Some(v) => nums(v),
        None => Vec::new(),
    }
}

fn clamp_val(x: f64) -> f64 {
    if x.is_finite() {
        x.clamp(-1e6, 1e6)
    } else {
        0.0
    }
}

fn text_of(v: &Value, max: usize) -> String {
    v.as_str()
        .map(|s| nvp_core::template::clean_text(s, max))
        .unwrap_or_default()
}

fn animated(p: &Value) -> bool {
    p.get("a").and_then(num).is_some_and(|a| a != 0.0)
        || p.get("k")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .is_some_and(|k| k.get("t").is_some())
}

/// One raw keyframe.
struct RawKey {
    t: f64,
    v: Vec<f64>,
    hold: bool,
    o: Option<(f64, f64)>,
    i: Option<(f64, f64)>,
    to: [f64; 2],
    ti: [f64; 2],
}

fn handle(h: Option<&Value>) -> Option<(f64, f64)> {
    let h = h?;
    let x = num(h.get("x")?)?;
    let y = num(h.get("y")?)?;
    Some((x.clamp(0.0, 1.0), clamp_val(y)))
}

fn pair(v: Option<&Value>) -> [f64; 2] {
    let n = v.map(nums).unwrap_or_default();
    [
        clamp_val(n.first().copied().unwrap_or(0.0)),
        clamp_val(n.get(1).copied().unwrap_or(0.0)),
    ]
}

/// The raw keyframes of an animated property (old files with `e` end values included).
fn raw_keys(p: &Value, value_of: &dyn Fn(&Value) -> Option<Vec<f64>>) -> Vec<RawKey> {
    let Some(list) = p.get("k").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<RawKey> = Vec::new();
    let mut prev_end: Option<Vec<f64>> = None;
    for k in list.iter().take(MAX_KEYS) {
        let Some(t) = k.get("t").and_then(num) else {
            continue;
        };
        let v = k.get("s").and_then(value_of).or_else(|| prev_end.clone());
        prev_end = k.get("e").and_then(value_of);
        let Some(v) = v else { continue };
        out.push(RawKey {
            t,
            v,
            hold: k.get("h").and_then(num).is_some_and(|h| h != 0.0),
            o: handle(k.get("o")),
            i: handle(k.get("i")),
            to: pair(k.get("to")),
            ti: pair(k.get("ti")),
        });
    }
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    out.dedup_by(|b, a| (a.t - b.t).abs() < 1e-9);
    out
}

/// Context of one import.
struct Ctx<'a> {
    doc: Document,
    anim: AnimData,
    notes: Vec<String>,
    repaint: Vec<LayerId>,
    remask: Vec<LayerId>,
    assets: HashMap<String, &'a Value>,
    fonts: HashMap<String, String>,
    fps: f64,
    duration: f64,
    layers: usize,
    /// Precompositions being read (cycle guard).
    stack: Vec<String>,
}

impl<'a> Ctx<'a> {
    fn note(&mut self, s: String) {
        if !self.notes.contains(&s) && self.notes.len() < 200 {
            self.notes.push(s);
        }
    }

    /// Seconds of frame `f` of a list whose time starts `offset` frames later.
    fn time(&self, f: f64, offset: f64) -> Time {
        Time::from_seconds(((f + offset) / self.fps).clamp(-1e6, 1e6))
    }

    /// Keys of an animated property: values through `map`, `dims` numbers each.
    fn keys(
        &mut self,
        p: &Value,
        dims: usize,
        spatial: bool,
        offset: f64,
        map: &dyn Fn(&[f64]) -> [f64; 4],
    ) -> Vec<Key> {
        let raw = raw_keys(p, &|v| Some(nums(v)));
        let mut keys: Vec<Key> = raw
            .iter()
            .map(|r| Key::new(self.time(r.t, offset), map(&r.v)))
            .collect();
        if spatial {
            // `to` of key n leaves it; `ti` of key n arrives at key n + 1 (both relative).
            let n = keys.len();
            for k in 0..n {
                if k + 1 < n {
                    keys[k].tan_out = raw[k].to;
                    keys[k + 1].tan_in = raw[k].ti;
                }
            }
        }
        for n in 0..keys.len().saturating_sub(1) {
            let r = &raw[n];
            if r.hold {
                keys[n].out = Interp::Hold;
                continue;
            }
            let (x1, y1) = r.o.unwrap_or((1.0 / 3.0, 1.0 / 3.0));
            let (x2, y2) = r.i.unwrap_or((2.0 / 3.0, 2.0 / 3.0));
            let lin = |a: f64, b: f64, c: f64| (a - c).abs() < 1e-4 && (b - c).abs() < 1e-4;
            if lin(x1, y1, 1.0 / 3.0) && lin(x2, y2, 2.0 / 3.0) {
                continue;
            }
            let (a, b) = (keys[n], keys[n + 1]);
            let dist = segment_distance(&a, &b, dims, spatial);
            let dt = (b.t.0 - a.t.0) as f64 / nvp_core::anim::time::FLICKS as f64;
            if dist < 1e-9 || dt <= 0.0 {
                continue;
            }
            let inf1 = x1.clamp(0.01, 1.0);
            let inf2 = (1.0 - x2).clamp(0.01, 1.0);
            keys[n].out = Interp::Bezier;
            keys[n].ease_out = Ease {
                speed: y1 / inf1 * dist / dt,
                influence: inf1,
            };
            keys[n + 1].inn = Interp::Bezier;
            keys[n + 1].ease_in = Ease {
                speed: (1.0 - y2) / inf2 * dist / dt,
                influence: inf2,
            };
        }
        keys
    }

    /// Puts a property of a layer: a track when animated, else nothing (the caller wrote the
    /// still value). Answers the still (first) value.
    fn track(
        &mut self,
        layer: LayerId,
        prop: Prop,
        p: Option<&Value>,
        offset: f64,
        map: &dyn Fn(&[f64]) -> [f64; 4],
    ) -> Option<[f64; 4]> {
        let p = p?;
        if animated(p) {
            let keys = self.keys(p, prop.dims(), prop.spatial(), offset, map);
            let first = keys.first()?.v;
            if keys.len() > 1 {
                let mut t = Track::new(layer, prop);
                t.keys = keys;
                self.anim.put_track(t);
            }
            Some(first)
        } else {
            let k = p.get("k")?;
            let v = nums(k);
            (!v.is_empty()).then(|| map(&v))
        }
    }

    /// Transform channels from `ks` (or a group's `tr`): still values into the layer, animated
    /// ones into tracks.
    fn transform(&mut self, id: LayerId, ks: Option<&Value>, offset: f64) {
        let Some(ks) = ks else { return };
        let get = |k: &str| ks.get(k);
        let xy = |v: &[f64]| {
            [
                clamp_val(v.first().copied().unwrap_or(0.0)),
                clamp_val(v.get(1).copied().unwrap_or(0.0)),
                0.0,
                0.0,
            ]
        };
        let pc = |v: &[f64]| {
            let x = v.first().copied().unwrap_or(100.0);
            [
                clamp_val(x / 100.0),
                clamp_val(v.get(1).copied().unwrap_or(x) / 100.0),
                0.0,
                0.0,
            ]
        };
        let one = |v: &[f64]| [clamp_val(v.first().copied().unwrap_or(0.0)), 0.0, 0.0, 0.0];
        let neg = |v: &[f64]| [clamp_val(-v.first().copied().unwrap_or(0.0)), 0.0, 0.0, 0.0];
        let opc = |v: &[f64]| {
            [
                (v.first().copied().unwrap_or(100.0) / 100.0).clamp(0.0, 1.0),
                0.0,
                0.0,
                0.0,
            ]
        };
        let mut parts = XfParts::default();
        if let Some(v) = self.track(id, Prop::Anchor, get("a"), offset, &xy) {
            parts.anchor = [v[0], v[1]];
        }
        // A position split into x and y.
        let p = get("p");
        if let Some(p) = p.filter(|p| p.get("s").and_then(Value::as_bool) == Some(true)) {
            let x = p
                .get("x")
                .and_then(|x| x.get("k"))
                .map(nums)
                .unwrap_or_default();
            let y = p
                .get("y")
                .and_then(|y| y.get("k"))
                .map(nums)
                .unwrap_or_default();
            if p.get("x").is_some_and(animated) || p.get("y").is_some_and(animated) {
                self.note("A position split into x and y keys was read as its first value.".into());
            }
            parts.position = [
                clamp_val(x.first().copied().unwrap_or(0.0)),
                clamp_val(y.first().copied().unwrap_or(0.0)),
            ];
        } else if let Some(v) = self.track(id, Prop::Position, p, offset, &xy) {
            parts.position = [v[0], v[1]];
        }
        if let Some(v) = self.track(id, Prop::Scale, get("s"), offset, &pc) {
            parts.scale = [v[0], v[1]];
        }
        let r = get("r").or_else(|| get("rz"));
        if let Some(v) = self.track(id, Prop::Rotation, r, offset, &one) {
            parts.rotation = v[0];
        }
        if let Some(sk) = get("sk") {
            let axis = get("sa")
                .and_then(|a| a.get("k"))
                .and_then(num)
                .unwrap_or(0.0);
            if axis.abs() > 1e-6 {
                self.note("A skew along a turned axis was read as a horizontal skew.".into());
            }
            if let Some(v) = self.track(id, Prop::Skew, Some(sk), offset, &neg) {
                parts.skew = v[0].clamp(-89.0, 89.0);
            }
        }
        if let Some(v) = self.track(id, Prop::Opacity, get("o"), offset, &opc)
            && let Some(l) = self.doc.layer_mut(id)
        {
            l.opacity = v[0] as f32;
        }
        let parts = parts.cleaned();
        let t = xform::layer_transform(&self.doc, id, parts.compose());
        if let Some(l) = self.doc.layer_mut(id) {
            l.transform = t;
        }
        if nvp_core::anim::TRANSFORM_PROPS
            .iter()
            .any(|p| self.anim.track(id, *p).is_some())
        {
            self.anim.set_xf_base(id, parts);
        }
    }

    fn add(&mut self, parent: Option<LayerId>, name: &str, kind: LayerKind) -> Option<LayerId> {
        if self.layers >= MAX_LAYERS {
            self.note(format!("Only the first {MAX_LAYERS} layers were read."));
            return None;
        }
        self.layers += 1;
        let name = if name.is_empty() { "Layer" } else { name };
        self.doc.add_layer(parent, name, kind).ok()
    }

    fn add_shape(
        &mut self,
        parent: Option<LayerId>,
        name: &str,
        data: VectorData,
    ) -> Option<LayerId> {
        if self.layers >= MAX_LAYERS {
            self.note(format!("Only the first {MAX_LAYERS} layers were read."));
            return None;
        }
        self.layers += 1;
        let mut data = data;
        data.origin = (0, 0);
        let mut c = nvp_core::AddVectorLayer::new(
            if name.is_empty() { "Shape" } else { name },
            parent,
            data,
            TiledImage::new(1, 1),
            Transform::IDENTITY,
        );
        c.apply(&mut self.doc).ok()?;
        let id = c.id()?;
        self.repaint.push(id);
        Some(id)
    }

    /// The layers of a list (top first in the file), bottom first into `parent`.
    fn list(&mut self, layers: &'a [Value], parent: Option<LayerId>, offset: f64, depth: usize) {
        if depth > MAX_DEPTH {
            self.note(format!(
                "Precompositions nested deeper than {MAX_DEPTH} were left out."
            ));
            return;
        }
        let by_ind: HashMap<i64, &Value> = layers
            .iter()
            .filter_map(|l| Some((l.get("ind").and_then(num)? as i64, l)))
            .collect();
        // Layers used as a matte by the layer below them.
        let mut matte_used = vec![false; layers.len()];
        for (n, l) in layers.iter().enumerate() {
            if l.get("tt").and_then(num).is_some_and(|t| t > 0.0) && n > 0 {
                matte_used[n - 1] = true;
            }
        }
        let mut made: Vec<Option<(LayerId, bool)>> = vec![None; layers.len()];
        for n in (0..layers.len()).rev() {
            let l = &layers[n];
            // Parents (transform only) become groups around the layer, farthest first.
            let mut chain: Vec<&Value> = Vec::new();
            let mut cur = l;
            while let Some(p) = cur.get("parent").and_then(num) {
                let Some(pl) = by_ind.get(&(p as i64)) else {
                    break;
                };
                if chain.len() > 32 || chain.iter().any(|c| std::ptr::eq(*c, *pl)) {
                    self.note("A circle of parent layers was cut.".into());
                    break;
                }
                chain.push(pl);
                cur = pl;
            }
            let mut into = parent;
            for pl in chain.iter().rev() {
                let name = format!("{} (parent)", text_of(&pl["nm"], 60));
                let Some(g) = self.add(into, &name, LayerKind::Group) else {
                    return;
                };
                self.transform(
                    g,
                    pl.get("ks"),
                    offset + pl.get("st").and_then(num).unwrap_or(0.0),
                );
                into = Some(g);
            }
            let id = self.layer(l, into, offset, depth);
            if let Some(id) = id {
                made[n] = Some((id, !chain.is_empty()));
                if l.get("td").and_then(num).is_some_and(|t| t != 0.0) && !matte_used[n] {
                    // A matte nobody uses is not drawn in Lottie.
                    if let Some(x) = self.doc.layer_mut(id) {
                        x.visible = false;
                    }
                }
            }
        }
        // Track mattes: the layer above (in the file: before) is the matte.
        for n in 1..layers.len() {
            let Some(tt) = layers[n].get("tt").and_then(num) else {
                continue;
            };
            let mode = match tt as i64 {
                1 => MatteMode::Alpha,
                2 => MatteMode::AlphaInverted,
                3 => MatteMode::Luma,
                4 => MatteMode::LumaInverted,
                _ => continue,
            };
            match (made[n], made[n - 1]) {
                (Some((id, false)), Some((m, false))) if self.doc.layer_above(id) == Some(m) => {
                    if let Some(x) = self.doc.layer_mut(id) {
                        x.matte = Some(mode);
                    }
                }
                _ => self.note(
                    "A track matte between layers with parents or of different groups was \
                     left out."
                        .into(),
                ),
            }
        }
    }

    /// One layer; answers the layer made.
    fn layer(
        &mut self,
        l: &'a Value,
        parent: Option<LayerId>,
        offset: f64,
        depth: usize,
    ) -> Option<LayerId> {
        let name = text_of(&l["nm"], 120);
        let ty = l.get("ty").and_then(num).map_or(-1, |t| t as i64);
        let st = l.get("st").and_then(num).unwrap_or(0.0).clamp(-1e6, 1e6);
        let offset = offset + st;
        if l.get("sr")
            .and_then(num)
            .is_some_and(|s| (s - 1.0).abs() > 1e-6)
        {
            self.note(format!(
                "'{name}': a stretched layer time was read at normal speed."
            ));
        }
        if l.get("ddd").and_then(num).is_some_and(|d| d != 0.0) {
            self.note(format!("'{name}': 3D layers were read flat."));
        }
        let id = match ty {
            0 => {
                let refid = l
                    .get("refId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let Some(asset) = self.assets.get(&refid).copied() else {
                    self.note(format!("'{name}': its precomposition is missing."));
                    return None;
                };
                if self.stack.contains(&refid) {
                    self.note(format!(
                        "'{name}': a precomposition that holds itself was cut."
                    ));
                    return None;
                }
                if l.get("tm").is_some() {
                    self.note(format!("'{name}': time remapping was left out."));
                }
                let g = self.add(parent, &name, LayerKind::Group)?;
                self.stack.push(refid);
                if let Some(inner) = asset.get("layers").and_then(Value::as_array) {
                    self.list(inner, Some(g), offset, depth + 1);
                }
                self.stack.pop();
                g
            }
            1 => {
                let w = l
                    .get("sw")
                    .and_then(num)
                    .unwrap_or(0.0)
                    .clamp(0.0, MAX_SIDE) as f32;
                let h = l
                    .get("sh")
                    .and_then(num)
                    .unwrap_or(0.0)
                    .clamp(0.0, MAX_SIDE) as f32;
                let c = l
                    .get("sc")
                    .and_then(Value::as_str)
                    .and_then(crate::animtemplate::parse_hex)
                    .unwrap_or([0, 0, 0, 255]);
                let data = VectorData {
                    paths: vec![rect_path(0.0, 0.0, w, h, 0.0)],
                    fill: Some(Paint::Solid(c)),
                    ..VectorData::default()
                };
                self.add_shape(parent, &name, data)?
            }
            2 => self.picture(l, parent, &name)?,
            3 => {
                // A null with nothing parented to it in this list draws nothing.
                return None;
            }
            4 => self.shape_layer(l, parent, &name, offset)?,
            5 => self.text_layer(l, parent, &name)?,
            _ => {
                self.note(format!("'{name}': this kind of layer ({ty}) is not read."));
                return None;
            }
        };
        if let Some(x) = self.doc.layer_mut(id) {
            if l.get("hd").and_then(Value::as_bool) == Some(true) {
                x.visible = false;
            }
            if let Some(b) = l.get("bm").and_then(num) {
                x.blend = blend_of(b as i64);
            }
        }
        // Shape layers already took their transform (they may be groups of pieces).
        if ty != 4 {
            self.transform(id, l.get("ks"), offset);
        }
        if l.get("ao").and_then(num).is_some_and(|a| a != 0.0) {
            self.anim.set_orient(id, true);
        }
        self.in_out(id, l, offset);
        self.masks(id, l, offset, &name);
        Some(id)
    }

    /// In and out points: a hold track of visibility when they do not cover the timeline.
    fn in_out(&mut self, id: LayerId, l: &Value, offset: f64) {
        let ip = l.get("ip").and_then(num).unwrap_or(0.0).clamp(-1e6, 1e6) + offset;
        let op = l.get("op").and_then(num).unwrap_or(1e6).clamp(-1e6, 1e6) + offset;
        let end = self.duration * self.fps;
        if ip <= 0.0 && op >= end {
            return;
        }
        let mut t = Track::new(id, Prop::Visible);
        let shown = self.doc.layer(id).is_some_and(|x| x.visible);
        if ip > 0.0 {
            t.keys.push(Key::hold(Time::ZERO, [0.0; 4]));
        }
        t.keys.push(Key::hold(
            self.time(ip.max(0.0), 0.0),
            [if shown { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        ));
        if op < end {
            t.keys.push(Key::hold(self.time(op, 0.0), [0.0; 4]));
        }
        self.anim.put_track(t);
    }

    fn picture(&mut self, l: &Value, parent: Option<LayerId>, name: &str) -> Option<LayerId> {
        let refid = l.get("refId").and_then(Value::as_str).unwrap_or("");
        let asset = self.assets.get(refid).copied();
        let p = asset
            .and_then(|a| a.get("p"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(data) = p
            .strip_prefix("data:image/")
            .and_then(|r| r.split_once(";base64,"))
            .map(|(_, d)| d)
        else {
            self.note(format!(
                "'{name}': its picture is a separate file or address; only pictures inside the \
                 file are read."
            ));
            return None;
        };
        let bytes = match nvp_core::base64::decode(data) {
            Some(b) => b,
            None => {
                self.note(format!("'{name}': its picture is damaged."));
                return None;
            }
        };
        let img = match crate::decode_image_bytes(&bytes, MAX_PICTURE_PIXELS) {
            Ok(i) => i,
            Err(e) => {
                self.note(format!("'{name}': its picture cannot be read ({e})."));
                return None;
            }
        };
        let id = self.add(parent, name, LayerKind::Pixel)?;
        let mut t = TiledImage::new(img.width, img.height);
        t.blit_rgba8(0, 0, img.width, img.height, &img.data);
        let _ = self.doc.replace_pixels(id, t);
        Some(id)
    }

    fn text_layer(&mut self, l: &Value, parent: Option<LayerId>, name: &str) -> Option<LayerId> {
        let doc0 = l
            .get("t")?
            .get("d")?
            .get("k")?
            .as_array()?
            .first()?
            .get("s")?;
        if l.get("t")?
            .get("d")?
            .get("k")?
            .as_array()
            .is_some_and(|a| a.len() > 1)
        {
            self.note(format!(
                "'{name}': text that changes over time was read as its first words."
            ));
        }
        let text: String = doc0
            .get("t")
            .and_then(Value::as_str)
            .unwrap_or("")
            .replace('\r', "\n")
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .take(nvp_core::MAX_TEXT_CHARS)
            .collect();
        let size = doc0
            .get("s")
            .and_then(num)
            .unwrap_or(48.0)
            .clamp(1.0, 2000.0) as f32;
        let font = doc0.get("f").and_then(Value::as_str).unwrap_or("");
        let family = self
            .fonts
            .get(font)
            .cloned()
            .unwrap_or_else(|| "sans-serif".into());
        let c = doc0.get("fc").map(nums).unwrap_or_default();
        let ch =
            |i: usize| (c.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        let align = match doc0.get("j").and_then(num).map(|j| j as i64) {
            Some(1) => nvp_core::TextAlign::Right,
            Some(2) => nvp_core::TextAlign::Center,
            _ => nvp_core::TextAlign::Left,
        };
        let mut data = TextData {
            text,
            family,
            size,
            color: [ch(0), ch(1), ch(2), 255],
            align,
            ..TextData::default()
        };
        data.outline = None;
        data.shadow = None;
        data.sanitize();
        if self.layers >= MAX_LAYERS {
            return None;
        }
        self.layers += 1;
        let mut cmd = nvp_core::AddTextLayer::new(
            if name.is_empty() { "Text" } else { name },
            parent,
            data,
            TiledImage::new(1, 1),
        );
        cmd.apply(&mut self.doc).ok()?;
        let id = cmd.id()?;
        self.repaint.push(id);
        self.note(format!(
            "'{name}' became an editable text layer; its place and font are approximate."
        ));
        Some(id)
    }

    /// A shape layer: one shape layer when it is one piece, else a group of pieces. Takes the
    /// layer's transform.
    fn shape_layer(
        &mut self,
        l: &'a Value,
        parent: Option<LayerId>,
        name: &str,
        offset: f64,
    ) -> Option<LayerId> {
        let items = l
            .get("shapes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut nodes = Vec::new();
        self.group(items, Transform::IDENTITY, &[], 0, &mut nodes, offset);
        let mut nodes = merge_pieces(nodes);
        let id = if let [Node2::Shape(_)] = nodes.as_slice() {
            let Some(Node2::Shape(piece)) = nodes.pop() else {
                return None;
            };
            self.add_piece(parent, name, piece, offset)?
        } else {
            let g = self.add(parent, name, LayerKind::Group)?;
            self.build(nodes, g, offset);
            g
        };
        self.transform(id, l.get("ks"), offset);
        Some(id)
    }

    /// A shape layer of a piece, with its morph keys and animated style properties.
    fn add_piece(
        &mut self,
        parent: Option<LayerId>,
        name: &str,
        piece: Piece<'_>,
        offset: f64,
    ) -> Option<LayerId> {
        let id = self.add_shape(parent, name, piece.data)?;
        if let Some(keys) = piece.morph {
            let mut t = ShapeTrack::new(id, ShapeTarget::Path);
            t.keys = keys;
            self.anim.put_shape_track(t);
        }
        let mut seen: Vec<Prop> = Vec::new();
        for a in piece.anims {
            if seen.contains(&a.prop) || !nvp_core::anim::prop::applies(&self.doc, id, a.prop) {
                continue;
            }
            seen.push(a.prop);
            let (sc, alpha) = (a.scale, a.alpha);
            let colour = a.prop.dims() == 4;
            self.track(id, a.prop, Some(a.value), offset, &|v: &[f64]| {
                if colour {
                    let c = |i: usize| v.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    [c(0), c(1), c(2), alpha]
                } else {
                    [
                        clamp_val(v.first().copied().unwrap_or(0.0) * sc),
                        0.0,
                        0.0,
                        0.0,
                    ]
                }
            });
        }
        Some(id)
    }

    fn build(&mut self, nodes: Vec<Node2<'_>>, into: LayerId, offset: f64) {
        for n in merge_pieces(nodes).into_iter().rev() {
            match n {
                Node2::Shape(piece) => {
                    self.add_piece(Some(into), "Shape", piece, offset);
                }
                Node2::Group(name, tr, children) => {
                    if let Some(g) = self.add(Some(into), &name, LayerKind::Group) {
                        self.build(children, g, offset);
                        self.transform(g, Some(&tr), offset);
                    }
                }
            }
        }
    }

    /// The items of a shape group into nodes (top first, like the file). `xf` = still
    /// transforms of the groups around; `inherited` = styles of the groups around that apply.
    fn group(
        &mut self,
        items: &'a [Value],
        xf: Transform,
        inherited: &[&'a Value],
        depth: usize,
        out: &mut Vec<Node2<'a>>,
        offset: f64,
    ) {
        if depth > 32 {
            self.note("Shape groups nested deeper than 32 were left out.".into());
            return;
        }
        let items = &items[..items.len().min(2000)];
        let ty = |v: &Value| {
            v.get("ty")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        // The group's own transform comes last in its list.
        let mut pieces: Vec<(Vec<usize>, Vec<&'a Value>)> = Vec::new();
        for (j, it) in items.iter().enumerate() {
            match ty(it).as_str() {
                "sh" | "rc" | "el" | "sr" => {
                    let mut styles: Vec<&'a Value> = items[j + 1..]
                        .iter()
                        .filter(|s| matches!(ty(s).as_str(), "fl" | "st" | "gf" | "gs"))
                        .collect();
                    styles.extend_from_slice(inherited);
                    match pieces.iter_mut().find(|(_, s)| same_styles(s, &styles)) {
                        Some(p) => p.0.push(j),
                        None => pieces.push((vec![j], styles)),
                    }
                }
                "gr" => {
                    let inner = it
                        .get("it")
                        .and_then(Value::as_array)
                        .map_or(&[][..], Vec::as_slice);
                    let tr = inner.iter().rev().find(|x| ty(x) == "tr");
                    let mut inh: Vec<&'a Value> = items[j + 1..]
                        .iter()
                        .filter(|s| matches!(ty(s).as_str(), "fl" | "st" | "gf" | "gs"))
                        .collect();
                    inh.extend_from_slice(inherited);
                    if it.get("hd").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    let tr_animated = tr.is_some_and(|t| {
                        ["a", "p", "s", "r", "o", "sk"]
                            .iter()
                            .any(|k| t.get(*k).is_some_and(animated))
                    });
                    if tr_animated {
                        let mut children = Vec::new();
                        self.group(
                            inner,
                            Transform::IDENTITY,
                            &inh,
                            depth + 1,
                            &mut children,
                            offset,
                        );
                        let name = text_of(&it["nm"], 60);
                        out.push(Node2::Group(
                            if name.is_empty() {
                                "Group".into()
                            } else {
                                name
                            },
                            tr.cloned().unwrap_or(Value::Null),
                            children,
                        ));
                        if !xf_is_identity(xf) {
                            self.note("A moving shape group inside a still moved group was read without the outer move.".into());
                        }
                    } else {
                        let (t, o) = tr.map_or((Transform::IDENTITY, 1.0), still_tr);
                        if o < 0.999 {
                            self.note("The opacity of a shape group was left out.".into());
                        }
                        self.group(inner, t.then(xf), &inh, depth + 1, out, offset);
                    }
                }
                "fl" | "st" | "gf" | "gs" | "tr" | "tm" | "rp" => {}
                other => self.note(format!("Shape item '{other}' is not read.")),
            }
        }
        let trim = items.iter().find(|i| ty(i) == "tm");
        let repeater = items.iter().find(|i| ty(i) == "rp");
        for (paths_at, styles) in pieces {
            if styles.is_empty() {
                continue;
            }
            let mut data = VectorData {
                fill: None,
                ..VectorData::default()
            };
            let mut morph: Option<Vec<ShapeKey>> = None;
            for &j in &paths_at {
                let it = &items[j];
                if let Some(p) = self.path_item(it) {
                    data.paths.push(transform_path(&p, xf));
                }
                if ty(it) == "sh" && it.get("ks").is_some_and(animated) {
                    if paths_at.len() == 1 {
                        morph = self.morph_keys(it.get("ks"), xf, offset);
                    } else {
                        self.note(
                            "A moving path among other paths of one style was read still.".into(),
                        );
                    }
                }
            }
            if data.paths.is_empty() {
                continue;
            }
            let mut anims = Vec::new();
            for s in &styles {
                self.style(&mut data, s, xf, &mut anims);
            }
            if let (Some(tm), Some(stroke)) = (trim, data.stroke.as_mut()) {
                let pct = |k: &str| tm.get(k).map(first_value).and_then(|v| v.first().copied());
                stroke.opts.trim = Some(nvp_core::strokeopts::Trim {
                    start: (pct("s").unwrap_or(0.0) / 100.0).clamp(0.0, 1.0) as f32,
                    end: (pct("e").unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32,
                    offset: (pct("o").unwrap_or(0.0) / 360.0).clamp(-1e3, 1e3) as f32,
                });
                for (k, prop, scale) in [
                    ("s", Prop::TrimStart, 0.01),
                    ("e", Prop::TrimEnd, 0.01),
                    ("o", Prop::TrimOffset, 1.0 / 360.0),
                ] {
                    if let Some(v) = tm.get(k).filter(|v| animated(v)) {
                        anims.push(AnimRef {
                            prop,
                            value: v,
                            scale,
                            alpha: 1.0,
                        });
                    }
                }
            } else if trim.is_some() {
                self.note("Trim paths of a fill were left out (only strokes are trimmed).".into());
            }
            if let Some(rp) = repeater {
                data.repeater = Some(read_repeater(rp, &data.paths));
            }
            data.sanitize();
            out.push(Node2::Shape(Piece { data, morph, anims }));
        }
    }

    fn morph_keys(
        &mut self,
        ks: Option<&Value>,
        xf: Transform,
        offset: f64,
    ) -> Option<Vec<ShapeKey>> {
        let ks = ks?;
        let raw = raw_keys(ks, &|v| {
            let s = match v {
                Value::Array(a) => a.first()?,
                other => other,
            };
            Some(flatten_shape(s))
        });
        if raw.len() < 2 {
            return None;
        }
        let mut keys = Vec::with_capacity(raw.len());
        // Timing as a 0 -> 1 number track.
        let num_keys = {
            let wrapped = Value::Object(
                [
                    (
                        "k".to_string(),
                        Value::Array(
                            ks.get("k")?
                                .as_array()?
                                .iter()
                                .take(MAX_KEYS)
                                .enumerate()
                                .map(|(n, k)| {
                                    let mut k = k.clone();
                                    if let Some(o) = k.as_object_mut() {
                                        o.insert("s".into(), Value::from(vec![n as f64]));
                                        o.remove("e");
                                    }
                                    k
                                })
                                .collect(),
                        ),
                    ),
                    ("a".into(), Value::from(1)),
                ]
                .into_iter()
                .collect(),
            );
            self.keys(&wrapped, 1, false, offset, &|v| {
                [v.first().copied().unwrap_or(0.0), 0.0, 0.0, 0.0]
            })
        };
        for (n, r) in raw.iter().enumerate() {
            let p = unflatten_shape(&r.v)?;
            let mut sk = ShapeKey::new(self.time(r.t, offset), vec![transform_path(&p, xf)]);
            if let Some(k) = num_keys.get(n) {
                sk.set_timing(k);
            }
            keys.push(sk);
        }
        Some(keys)
    }

    fn path_item(&mut self, it: &Value) -> Option<SubPath> {
        let ty = it.get("ty").and_then(Value::as_str).unwrap_or("");
        let first = |k: &str| -> Vec<f64> {
            let Some(p) = it.get(k) else {
                return Vec::new();
            };
            match p.get("k") {
                Some(Value::Array(a)) if a.first().is_some_and(|x| x.get("t").is_some()) => a
                    .first()
                    .and_then(|x| x.get("s"))
                    .map(nums)
                    .unwrap_or_default(),
                Some(v) => nums(v),
                None => Vec::new(),
            }
        };
        let anim = ["p", "s", "r", "or", "ir", "pt"]
            .iter()
            .any(|k| it.get(*k).is_some_and(animated));
        if anim && ty != "sh" {
            self.note(format!(
                "An animated '{ty}' shape was read at its first value."
            ));
        }
        let g = |v: &Vec<f64>, i: usize, d: f64| clamp_val(v.get(i).copied().unwrap_or(d)) as f32;
        let p = match ty {
            "sh" => {
                let ks = it.get("ks")?;
                let s = match ks.get("k")? {
                    Value::Array(a) if a.first().is_some_and(|x| x.get("t").is_some()) => {
                        let s = a.first()?.get("s")?;
                        match s {
                            Value::Array(b) => b.first()?.clone(),
                            o => o.clone(),
                        }
                    }
                    other => other.clone(),
                };
                unflatten_shape(&flatten_shape(&s))?
            }
            "rc" => {
                let (p, s, r) = (first("p"), first("s"), first("r"));
                let (w, h) = (g(&s, 0, 0.0).abs(), g(&s, 1, 0.0).abs());
                rect_path(
                    g(&p, 0, 0.0) - w / 2.0,
                    g(&p, 1, 0.0) - h / 2.0,
                    w,
                    h,
                    g(&r, 0, 0.0),
                )
            }
            "el" => {
                let (p, s) = (first("p"), first("s"));
                ellipse_path(
                    g(&p, 0, 0.0),
                    g(&p, 1, 0.0),
                    g(&s, 0, 0.0).abs() / 2.0,
                    g(&s, 1, 0.0).abs() / 2.0,
                )
            }
            "sr" => {
                let p = first("p");
                let n = (g(&first("pt"), 0, 5.0).round() as usize).clamp(3, 100);
                let outer = g(&first("or"), 0, 50.0).abs();
                let inner = if it.get("sy").and_then(num) == Some(2.0) {
                    None
                } else {
                    Some(g(&first("ir"), 0, 25.0).abs())
                };
                star_path(
                    g(&p, 0, 0.0),
                    g(&p, 1, 0.0),
                    n,
                    outer,
                    inner,
                    g(&first("r"), 0, 0.0),
                )
            }
            _ => return None,
        };
        if it.get("d").and_then(num) == Some(3.0) {
            // Drawn the other way round.
            let mut p = p;
            p.nodes.reverse();
            for n in &mut p.nodes {
                std::mem::swap(&mut n.h_in, &mut n.h_out);
            }
            return Some(p);
        }
        Some(p)
    }

    fn style(
        &mut self,
        data: &mut VectorData,
        s: &'a Value,
        xf: Transform,
        anims: &mut Vec<AnimRef<'a>>,
    ) {
        let ty = s.get("ty").and_then(Value::as_str).unwrap_or("");
        let still_num = |k: &str, d: f64| {
            s.get(k)
                .map(first_value)
                .and_then(|v| v.first().copied())
                .unwrap_or(d)
        };
        let opacity = (still_num("o", 100.0) / 100.0).clamp(0.0, 1.0);
        let first = (ty == "fl" && data.fill.is_none()) || (ty == "st" && data.stroke.is_none());
        if s.get("o").is_some_and(animated) {
            self.note("Animated fill and stroke opacities were read at their first value.".into());
        }
        if let Some(c) = s.get("c").filter(|c| animated(c)) {
            if first {
                let prop = if ty == "fl" {
                    Prop::ShapeFill
                } else {
                    Prop::ShapeStroke
                };
                anims.push(AnimRef {
                    prop,
                    value: c,
                    scale: 1.0,
                    alpha: opacity,
                });
            } else {
                self.note("Animated colours of extra fills and strokes were read still.".into());
            }
        }
        if ty == "st"
            && first
            && let Some(w) = s.get("w").filter(|w| animated(w))
        {
            anims.push(AnimRef {
                prop: Prop::ShapeStrokeWidth,
                value: w,
                scale: xf.a.hypot(xf.b).max(1e-6) as f64,
                alpha: 1.0,
            });
        }
        if let Some(d) = s
            .get("d")
            .and_then(Value::as_array)
            .and_then(|d| {
                d.iter()
                    .find(|e| e.get("n").and_then(Value::as_str) == Some("o"))
            })
            .and_then(|e| e.get("v"))
            .filter(|v| animated(v))
            && first
        {
            anims.push(AnimRef {
                prop: Prop::DashOffset,
                value: d,
                scale: 1.0,
                alpha: 1.0,
            });
        }
        let paint = match ty {
            "fl" | "st" => {
                let c = s
                    .get("c")
                    .map(|c| match c.get("k") {
                        Some(Value::Array(a))
                            if a.first().is_some_and(|x| x.get("t").is_some()) =>
                        {
                            a.first()
                                .and_then(|x| x.get("s"))
                                .map(nums)
                                .unwrap_or_default()
                        }
                        Some(v) => nums(v),
                        None => Vec::new(),
                    })
                    .unwrap_or_default();
                let ch = |i: usize| {
                    (c.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8
                };
                Paint::Solid([ch(0), ch(1), ch(2), (opacity * 255.0).round() as u8])
            }
            "gf" | "gs" => {
                let gv = s.get("g");
                let count = gv
                    .and_then(|g| g.get("p"))
                    .and_then(num)
                    .unwrap_or(0.0)
                    .clamp(0.0, 64.0) as usize;
                let k = gv
                    .and_then(|g| g.get("k"))
                    .map(|k| match k.get("k") {
                        Some(Value::Array(a))
                            if a.first().is_some_and(|x| x.get("t").is_some()) =>
                        {
                            a.first()
                                .and_then(|x| x.get("s"))
                                .map(nums)
                                .unwrap_or_default()
                        }
                        Some(v) => nums(v),
                        None => Vec::new(),
                    })
                    .unwrap_or_default();
                let mut stops = Vec::new();
                for n in 0..count {
                    let Some(q) = k.get(n * 4..n * 4 + 4) else {
                        break;
                    };
                    let u = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
                    stops.push(GradientStop {
                        pos: q[0].clamp(0.0, 1.0) as f32,
                        color: [u(q[1]), u(q[2]), u(q[3]), u(opacity)],
                    });
                }
                // Alpha pairs after the colours.
                let alpha = &k[(count * 4).min(k.len())..];
                if alpha.len() >= 2 * count && count > 0 {
                    for (n, st) in stops.iter_mut().enumerate() {
                        let a = alpha[n * 2 + 1].clamp(0.0, 1.0) * opacity;
                        st.color[3] = (a * 255.0).round() as u8;
                    }
                }
                if stops.len() < 2 {
                    return;
                }
                let pt = |k: &str| {
                    let v = s
                        .get(k)
                        .and_then(|v| v.get("k"))
                        .map(nums)
                        .unwrap_or_default();
                    xf.apply((
                        clamp_val(v.first().copied().unwrap_or(0.0)) as f32,
                        clamp_val(v.get(1).copied().unwrap_or(0.0)) as f32,
                    ))
                };
                let (a, b) = (pt("s"), pt("e"));
                if s.get("t").and_then(num) == Some(2.0) {
                    Paint::Radial {
                        center: a,
                        radius: (b.0 - a.0).hypot(b.1 - a.1).max(0.5),
                        stops,
                        spread: Spread::Pad,
                        warp: None,
                    }
                } else {
                    Paint::Linear {
                        from: a,
                        to: b,
                        stops,
                        spread: Spread::Pad,
                    }
                }
            }
            _ => return,
        };
        if ty == "fl" || ty == "gf" {
            if data.fill.is_none() {
                data.fill = Some(paint);
                data.fill_rule = if s.get("r").and_then(num) == Some(2.0) {
                    FillRule::EvenOdd
                } else {
                    FillRule::NonZero
                };
            } else {
                data.extras.insert(0, Extra::fill(paint));
            }
        } else {
            let scale = xf.a.hypot(xf.b).max(1e-6);
            let mut st = StrokeStyle::solid(
                [0, 0, 0, 255],
                (still_num("w", 1.0) as f32 * scale).clamp(0.0, 10_000.0),
            );
            st.paint = paint;
            st.cap = match s.get("lc").and_then(num).map(|x| x as i64) {
                Some(2) => LineCap::Round,
                Some(3) => LineCap::Square,
                _ => LineCap::Butt,
            };
            st.join = match s.get("lj").and_then(num).map(|x| x as i64) {
                Some(2) => LineJoin::Round,
                Some(3) => LineJoin::Bevel,
                _ => LineJoin::Miter,
            };
            st.miter_limit = s.get("ml").and_then(num).unwrap_or(4.0).clamp(1.0, 100.0) as f32;
            if let Some(d) = s.get("d").and_then(Value::as_array) {
                for e in d.iter().take(32) {
                    let len = e
                        .get("v")
                        .and_then(|v| v.get("k"))
                        .and_then(num)
                        .unwrap_or(0.0);
                    match e.get("n").and_then(Value::as_str) {
                        Some("d") | Some("g") => st.dash.push((len.clamp(0.0, 1e5) as f32) * scale),
                        Some("o") => st.opts.dash_offset = (clamp_val(len) as f32) * scale,
                        _ => {}
                    }
                }
            }
            if data.stroke.is_none() {
                data.stroke = Some(st);
            } else {
                data.extras.insert(0, Extra::stroke(st));
            }
        }
    }

    fn masks(&mut self, id: LayerId, l: &Value, offset: f64, name: &str) {
        let Some(list) = l.get("masksProperties").and_then(Value::as_array) else {
            return;
        };
        let mut shape = MaskShape::default();
        let mut morph: Option<Vec<ShapeKey>> = None;
        let mut invert: Option<bool> = None;
        for m in list.iter().take(64) {
            let mode = m.get("mode").and_then(Value::as_str).unwrap_or("a");
            if mode == "n" {
                continue;
            }
            if mode != "a" {
                self.note(format!(
                    "'{name}': mask modes other than add were read as add."
                ));
            }
            let inv = m.get("inv").and_then(Value::as_bool).unwrap_or(false);
            if invert.is_some_and(|i| i != inv) {
                self.note(format!(
                    "'{name}': masks with different inversion were read alike."
                ));
            }
            invert.get_or_insert(inv);
            let Some(pt) = m.get("pt") else { continue };
            if animated(pt) && list.len() == 1 {
                morph = self.morph_keys(Some(pt), Transform::IDENTITY, offset);
            } else if animated(pt) {
                self.note(format!("'{name}': only a single animated mask path moves."));
            }
            let s = match pt.get("k") {
                Some(Value::Array(a)) if a.first().is_some_and(|x| x.get("t").is_some()) => a
                    .first()
                    .and_then(|x| x.get("s"))
                    .map(|s| match s {
                        Value::Array(b) => b.first().cloned().unwrap_or(Value::Null),
                        o => o.clone(),
                    })
                    .unwrap_or(Value::Null),
                Some(v) => v.clone(),
                None => Value::Null,
            };
            if let Some(mut p) = unflatten_shape(&flatten_shape(&s)) {
                p.closed = true;
                shape.paths.push(p);
            }
            let o = m
                .get("o")
                .and_then(|o| o.get("k"))
                .and_then(num)
                .unwrap_or(100.0);
            shape.opacity = (o / 100.0).clamp(0.0, 1.0) as f32;
            shape.expansion = m
                .get("x")
                .and_then(|x| x.get("k"))
                .and_then(num)
                .unwrap_or(0.0)
                .clamp(-500.0, 500.0) as f32;
            if m.get("o").is_some_and(animated) {
                self.track(id, Prop::MaskOpacity, m.get("o"), offset, &|v| {
                    [
                        (v.first().copied().unwrap_or(100.0) / 100.0).clamp(0.0, 1.0),
                        0.0,
                        0.0,
                        0.0,
                    ]
                });
            }
        }
        if shape.paths.is_empty() {
            return;
        }
        shape.invert = invert.unwrap_or(false);
        if let Some(x) = self.doc.layer_mut(id) {
            x.mask_shape = Some(Box::new(shape));
        }
        if let Some(keys) = morph {
            let mut t = ShapeTrack::new(id, ShapeTarget::Mask);
            t.keys = keys;
            self.anim.put_shape_track(t);
        }
        self.remask.push(id);
    }
}

/// A shape-group node read from a file.
// A short-lived tree of one shape layer's items: boxing the pieces would only add allocations.
#[allow(clippy::large_enum_variant)]
enum Node2<'a> {
    Shape(Piece<'a>),
    Group(String, Value, Vec<Node2<'a>>),
}

/// One shape made from a group's paths and the styles that apply to them.
struct Piece<'a> {
    data: VectorData,
    morph: Option<Vec<ShapeKey>>,
    /// Animated style properties (colour, width, trim ...) that become tracks of the layer.
    anims: Vec<AnimRef<'a>>,
}

/// An animated style property found while reading.
#[derive(Clone, Copy)]
struct AnimRef<'a> {
    prop: Prop,
    value: &'a Value,
    /// Multiplies the file's numbers (percent -> share ...).
    scale: f64,
    /// Alpha for colours (the style's opacity).
    alpha: f64,
}

/// Puts shapes with the same paths together (the writer gives each style its own group): the
/// lower one keeps its fill, the upper one adds its stroke, anything more becomes extras.
fn merge_pieces(nodes: Vec<Node2<'_>>) -> Vec<Node2<'_>> {
    let mut out: Vec<Node2<'_>> = Vec::new();
    // Bottom first.
    for n in nodes.into_iter().rev() {
        let Node2::Shape(up) = n else {
            out.push(n);
            continue;
        };
        if let Some(Node2::Shape(low)) = out.last_mut()
            && low.data.paths == up.data.paths
            && low.morph.as_ref().map(Vec::len) == up.morph.as_ref().map(Vec::len)
            && low.data.repeater == up.data.repeater
        {
            let mut up = up;
            if low.data.stroke.is_none() && up.data.fill.is_none() && up.data.stroke.is_some() {
                low.data.stroke = up.data.stroke.take();
                low.anims.append(&mut up.anims);
            } else {
                if let Some(f) = up.data.fill.take() {
                    low.data.extras.push(Extra::fill(f));
                }
                if let Some(s) = up.data.stroke.take() {
                    low.data.extras.push(Extra::stroke(s));
                }
                low.data.extras.append(&mut up.data.extras);
            }
            continue;
        }
        out.push(Node2::Shape(up));
    }
    out.reverse();
    out
}

fn same_styles(a: &[&Value], b: &[&Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| std::ptr::eq(*x, *y))
}

fn xf_is_identity(t: Transform) -> bool {
    t.is_identity()
}

/// A still group transform (`tr`): the map and the group opacity.
fn still_tr(tr: &Value) -> (Transform, f64) {
    let v = |k: &str| {
        tr.get(k)
            .and_then(|p| p.get("k"))
            .map(nums)
            .unwrap_or_default()
    };
    let (a, p, s, r) = (v("a"), v("p"), v("s"), v("r"));
    let g = |x: &Vec<f64>, i: usize, d: f64| clamp_val(x.get(i).copied().unwrap_or(d));
    let parts = XfParts {
        anchor: [g(&a, 0, 0.0), g(&a, 1, 0.0)],
        position: [g(&p, 0, 0.0), g(&p, 1, 0.0)],
        scale: [g(&s, 0, 100.0) / 100.0, g(&s, 1, g(&s, 0, 100.0)) / 100.0],
        rotation: g(&r, 0, 0.0),
        skew: -g(&v("sk"), 0, 0.0),
    };
    let o = g(&v("o"), 0, 100.0) / 100.0;
    (parts.cleaned().compose(), o.clamp(0.0, 1.0))
}

fn read_repeater(rp: &Value, paths: &[SubPath]) -> nvp_core::Repeater {
    let k = |obj: Option<&Value>, key: &str| {
        obj.and_then(|o| o.get(key))
            .and_then(|v| v.get("k"))
            .map(nums)
            .unwrap_or_default()
    };
    let tr = rp.get("tr");
    let copies = k(Some(rp), "c").first().copied().unwrap_or(1.0);
    let (p, a, s, r) = (k(tr, "p"), k(tr, "a"), k(tr, "s"), k(tr, "r"));
    let g = |x: &Vec<f64>, i: usize, d: f64| clamp_val(x.get(i).copied().unwrap_or(d));
    let _ = paths;
    nvp_core::Repeater {
        copies: copies.clamp(1.0, nvp_core::vector::MAX_REPEAT as f64) as f32,
        offset: (
            (g(&p, 0, 0.0) - g(&a, 0, 0.0)) as f32,
            (g(&p, 1, 0.0) - g(&a, 1, 0.0)) as f32,
        ),
        rotation: g(&r, 0, 0.0) as f32,
        scale: (g(&s, 0, 100.0) / 100.0).clamp(0.01, 10.0) as f32,
    }
}

/// A Lottie shape value (`c`, `v`, `i`, `o`) as numbers: closed, count, then per vertex the
/// point, in and out offsets.
fn flatten_shape(s: &Value) -> Vec<f64> {
    let get = |k: &str| {
        s.get(k)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
    };
    let (v, i, o) = (get("v"), get("i"), get("o"));
    let n = v.len().min(MAX_VERTICES);
    let mut out = Vec::with_capacity(2 + n * 6);
    out.push(if s.get("c").and_then(Value::as_bool) == Some(true) {
        1.0
    } else {
        0.0
    });
    out.push(n as f64);
    for k in 0..n {
        for list in [v, i, o] {
            let p = list.get(k).map(nums).unwrap_or_default();
            out.push(clamp_val(p.first().copied().unwrap_or(0.0)));
            out.push(clamp_val(p.get(1).copied().unwrap_or(0.0)));
        }
    }
    out
}

fn unflatten_shape(f: &[f64]) -> Option<SubPath> {
    let closed = *f.first()? != 0.0;
    let n = (*f.get(1)? as usize).min(MAX_VERTICES);
    if n == 0 || f.len() < 2 + n * 6 {
        return None;
    }
    let mut nodes = Vec::with_capacity(n);
    for k in 0..n {
        let q = &f[2 + k * 6..2 + k * 6 + 6];
        let (x, y) = (q[0] as f32, q[1] as f32);
        let h = |dx: f64, dy: f64| {
            (dx.abs() > 1e-9 || dy.abs() > 1e-9).then_some((x + dx as f32, y + dy as f32))
        };
        nodes.push(Node {
            x,
            y,
            h_in: h(q[2], q[3]),
            h_out: h(q[4], q[5]),
            hide_edge: false,
        });
    }
    Some(SubPath { nodes, closed })
}

fn transform_path(p: &SubPath, t: Transform) -> SubPath {
    if t.is_identity() {
        return p.clone();
    }
    let mut p = p.clone();
    for n in &mut p.nodes {
        let (x, y) = t.apply((n.x, n.y));
        n.x = x;
        n.y = y;
        n.h_in = n.h_in.map(|h| t.apply(h));
        n.h_out = n.h_out.map(|h| t.apply(h));
    }
    p
}

/// Handle length of a quarter circle as a share of its radius.
const KAPPA: f32 = 0.552_284_8;

fn rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> SubPath {
    let r = r.max(0.0).min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        return SubPath {
            nodes: vec![
                Node::corner(x, y),
                Node::corner(x + w, y),
                Node::corner(x + w, y + h),
                Node::corner(x, y + h),
            ],
            closed: true,
        };
    }
    let k = r * KAPPA;
    let n = |px: f32, py: f32, hin: (f32, f32), hout: (f32, f32)| Node {
        x: px,
        y: py,
        h_in: (hin != (px, py)).then_some(hin),
        h_out: (hout != (px, py)).then_some(hout),
        hide_edge: false,
    };
    let (x1, y1) = (x + w, y + h);
    SubPath {
        nodes: vec![
            n(x + r, y, (x + r - k, y), (x + r, y)),
            n(x1 - r, y, (x1 - r, y), (x1 - r + k, y)),
            n(x1, y + r, (x1, y + r - k), (x1, y + r)),
            n(x1, y1 - r, (x1, y1 - r), (x1, y1 - r + k)),
            n(x1 - r, y1, (x1 - r + k, y1), (x1 - r, y1)),
            n(x + r, y1, (x + r, y1), (x + r - k, y1)),
            n(x, y1 - r, (x, y1 - r + k), (x, y1 - r)),
            n(x, y + r, (x, y + r), (x, y + r - k)),
        ],
        closed: true,
    }
}

fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> SubPath {
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let node = |x: f32, y: f32, hin: (f32, f32), hout: (f32, f32)| Node {
        x,
        y,
        h_in: Some(hin),
        h_out: Some(hout),
        hide_edge: false,
    };
    SubPath {
        nodes: vec![
            node(cx, cy - ry, (cx - kx, cy - ry), (cx + kx, cy - ry)),
            node(cx + rx, cy, (cx + rx, cy - ky), (cx + rx, cy + ky)),
            node(cx, cy + ry, (cx + kx, cy + ry), (cx - kx, cy + ry)),
            node(cx - rx, cy, (cx - rx, cy + ky), (cx - rx, cy - ky)),
        ],
        closed: true,
    }
}

fn star_path(cx: f32, cy: f32, n: usize, outer: f32, inner: Option<f32>, rot: f32) -> SubPath {
    let mut nodes = Vec::new();
    let steps = if inner.is_some() { n * 2 } else { n };
    for k in 0..steps {
        let r = match inner {
            Some(ir) if k % 2 == 1 => ir,
            _ => outer,
        };
        let a = (rot - 90.0).to_radians() + std::f32::consts::TAU * k as f32 / steps as f32;
        nodes.push(Node::corner(cx + r * a.cos(), cy + r * a.sin()));
    }
    SubPath {
        nodes,
        closed: true,
    }
}

/// Reads a Lottie file held in memory.
pub fn import(bytes: &[u8]) -> Result<Imported, IoError> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(corrupt("the Lottie file is too large"));
    }
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|e| corrupt(format!("the file is not Lottie JSON: {e}")))?;
    if !root.is_object() || root.get("layers").and_then(Value::as_array).is_none() {
        return Err(corrupt(
            "the file is not a Lottie animation (it has no layers)",
        ));
    }
    let side = |k: &str| {
        root.get(k)
            .and_then(num)
            .filter(|x| *x >= 1.0 && *x <= MAX_SIDE)
    };
    let (Some(w), Some(h)) = (side("w"), side("h")) else {
        return Err(corrupt("the Lottie file has no sensible width and height"));
    };
    let fr = root
        .get("fr")
        .and_then(num)
        .filter(|f| (1.0..=240.0).contains(f))
        .unwrap_or(30.0);
    let ip = root.get("ip").and_then(num).unwrap_or(0.0).clamp(-1e6, 1e6);
    let op = root
        .get("op")
        .and_then(num)
        .unwrap_or(ip + fr)
        .clamp(-1e6, 1e6);
    let fps = Fps::from_f64(fr).unwrap_or_default();
    let fpsf = fps.as_f64();
    let frames = (op - ip).max(1.0);
    let duration = (frames / fpsf).clamp(1.0 / fpsf, 3600.0);
    let mut assets = HashMap::new();
    if let Some(list) = root.get("assets").and_then(Value::as_array) {
        for a in list.iter().take(2000) {
            if let Some(id) = a.get("id").and_then(Value::as_str) {
                assets.insert(id.to_string(), a);
            }
        }
    }
    let mut fonts = HashMap::new();
    if let Some(list) = root
        .get("fonts")
        .and_then(|f| f.get("list"))
        .and_then(Value::as_array)
    {
        for f in list.iter().take(200) {
            if let (Some(n), Some(fam)) = (
                f.get("fName").and_then(Value::as_str),
                f.get("fFamily").and_then(Value::as_str),
            ) {
                fonts.insert(n.to_string(), nvp_core::template::clean_text(fam, 80));
            }
        }
    }
    let mut ctx = Ctx {
        doc: Document::new(w.round() as u32, h.round() as u32, 72.0),
        anim: AnimData::default(),
        notes: Vec::new(),
        repaint: Vec::new(),
        remask: Vec::new(),
        assets,
        fonts,
        fps: fpsf,
        duration,
        layers: 0,
        stack: Vec::new(),
    };
    ctx.anim.setup = AnimSetup {
        fps,
        duration: Time::from_seconds(duration),
        work_start: Time::ZERO,
        work_end: Time::from_seconds(duration),
        loop_play: true,
        ..AnimSetup::default()
    }
    .cleaned();
    let layers = root["layers"].as_array().map_or(&[][..], Vec::as_slice);
    ctx.list(layers, None, -ip, 0);
    if root
        .get("markers")
        .and_then(Value::as_array)
        .is_some_and(|m| !m.is_empty())
    {
        ctx.note("Markers were left out.".into());
    }
    let mut doc = ctx.doc;
    doc.load_anim(ctx.anim);
    Ok(Imported {
        doc,
        notes: ctx.notes,
        repaint: ctx.repaint,
        remask: ctx.remask,
    })
}

/// Reads a Lottie file (at most `MAX_FILE`; links are not followed).
pub fn import_file(path: &std::path::Path) -> Result<Imported, IoError> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(corrupt("a Lottie file must be a plain file"));
    }
    if meta.len() > MAX_FILE {
        return Err(corrupt("the Lottie file is too large"));
    }
    import(&std::fs::read(path)?)
}
