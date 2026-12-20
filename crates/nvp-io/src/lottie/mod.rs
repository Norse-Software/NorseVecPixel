//! Lottie JSON: export and import of the subset of the format that maps onto the program's own
//! model (written from the published Lottie format specification; no code of any player or
//! exporter was used). The subset is listed in docs/TEMPLATES.md ("Lottie"):
//!
//! * shape layers (paths, rectangles, ellipses, stars on import), solid fills and strokes,
//!   linear and radial gradient fills and strokes, trim paths, repeaters (still), dashes;
//! * layer transforms (anchor, position with curved motion paths, scale, rotation, skew without
//!   an axis, opacity) and auto-orient, with hold, linear and Bezier eased keys;
//! * groups as precomposition layers, solid layers, embedded pictures (data addresses only),
//!   masks (add mode, inverted, opacity, expansion), track mattes (alpha, luma, inverted);
//! * text as shapes on export; on import a text layer becomes an editable text layer
//!   (approximate place).
//!
//! What is outside the subset is left out with a note; nothing is ever fetched from a file or
//! the network.

pub mod import;

#[cfg(test)]
mod tests;

use std::fmt::Write as _;

use nvp_core::anim::{
    AnimData, EaseShape, Interp, Key, Prop, ShapeTarget, Time, XfParts, curve, xform,
};
use nvp_core::{BlendMode, Document, LayerId, LayerKind, Paint, StrokeStyle, SubPath, VectorData};
use serde_json::{Value, json};

pub use import::{Imported, import, import_file};

/// The `v` (format version) the writer puts in a file.
pub const WRITER_VERSION: &str = "5.7.0";
/// Largest picture embedded into a file (pixels).
pub const MAX_EMBED_PIXELS: u64 = 16_000_000;

/// The numbers of an easing curve between two keys: `(x1, y1, x2, y2)` of the cubic Bezier of
/// progress over time (the same curve `nvp_core::anim::curve` evaluates). `dist` is the
/// distance between the two values (arc length for a curved motion path).
pub fn bezier_handles(a: &Key, b: &Key, dist: f64) -> (f64, f64, f64, f64) {
    if a.out == Interp::Linear && b.inn == Interp::Linear {
        return (1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0);
    }
    let dt = (b.t.0 - a.t.0) as f64 / nvp_core::anim::time::FLICKS as f64;
    let slope = |speed: f64| {
        if dist > 1e-12 { speed * dt / dist } else { 0.0 }
    };
    let (x1, y1) = if a.out == Interp::Bezier {
        let inf = a.ease_out.influence.clamp(0.01, 1.0);
        (inf, slope(a.ease_out.speed) * inf)
    } else {
        (1.0 / 3.0, 1.0 / 3.0)
    };
    let (x2, y2) = if b.inn == Interp::Bezier {
        let inf = b.ease_in.influence.clamp(0.01, 1.0);
        (1.0 - inf, 1.0 - slope(b.ease_in.speed) * inf)
    } else {
        (2.0 / 3.0, 2.0 / 3.0)
    };
    (x1, y1, x2, y2)
}

/// The distance the easing of a segment is measured over (as `curve` measures it).
pub fn segment_distance(a: &Key, b: &Key, dims: usize, spatial: bool) -> f64 {
    let curved = a.tan_out != [0.0; 2] || b.tan_in != [0.0; 2];
    if spatial && curved {
        let p = [
            [a.v[0], a.v[1]],
            [a.v[0] + a.tan_out[0], a.v[1] + a.tan_out[1]],
            [b.v[0] + b.tan_in[0], b.v[1] + b.tan_in[1]],
            [b.v[0], b.v[1]],
        ];
        let pt = |s: f64| {
            let r = 1.0 - s;
            let (c0, c1, c2, c3) = (r * r * r, 3.0 * r * r * s, 3.0 * r * s * s, s * s * s);
            [
                c0 * p[0][0] + c1 * p[1][0] + c2 * p[2][0] + c3 * p[3][0],
                c0 * p[0][1] + c1 * p[1][1] + c2 * p[2][1] + c3 * p[3][1],
            ]
        };
        let mut len = 0.0;
        let mut prev = p[0];
        for i in 1..=32 {
            let q = pt(i as f64 / 32.0);
            len += (q[0] - prev[0]).hypot(q[1] - prev[1]);
            prev = q;
        }
        return len;
    }
    (0..dims.min(4))
        .map(|i| (b.v[i] - a.v[i]).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// Frames per flick of a rate.
fn frame_of(t: Time, fps: f64) -> f64 {
    t.0 as f64 * fps / nvp_core::anim::time::FLICKS as f64
}

fn round(x: f64) -> f64 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Keys with analytic eases (spring, bounce, back) and steps replaced by keys a frame apart,
/// so every segment is plain hold, linear or Bezier.
fn plain_keys(keys: &[Key], dims: usize, spatial: bool, fps: f64) -> Vec<Key> {
    let mut out: Vec<Key> = Vec::with_capacity(keys.len());
    let mut baked_before = false;
    for (i, k) in keys.iter().enumerate() {
        let mut k = *k;
        if baked_before {
            // The key that ends a baked run arrives linearly from the last sample.
            k.inn = Interp::Linear;
            k.tan_in = [0.0; 2];
        }
        baked_before = false;
        let odd = k.shape != EaseShape::None || (k.steps > 0 && k.out != Interp::Hold);
        let Some(b) = keys.get(i + 1).filter(|_| odd) else {
            out.push(k);
            continue;
        };
        baked_before = true;
        let span = b.t.0 - k.t.0;
        let mut first = k;
        first.shape = EaseShape::None;
        first.steps = 0;
        first.tan_out = [0.0; 2];
        if k.steps > 0 && k.shape == EaseShape::None {
            // Exact steps: a held key at each step.
            first.out = Interp::Hold;
            out.push(first);
            let n = k.steps as i64;
            for j in 1..n {
                let t = Time(k.t.0 + span * j / n);
                let v = curve::evaluate(keys, t, dims, spatial).unwrap_or(k.v);
                out.push(Key::hold(t, v));
            }
        } else {
            first.out = Interp::Linear;
            out.push(first);
            let frames = (span as f64 * fps / nvp_core::anim::time::FLICKS as f64)
                .ceil()
                .clamp(1.0, 2000.0) as i64;
            for j in 1..frames {
                let t = Time(k.t.0 + (span as f64 * j as f64 / frames as f64) as i64);
                let v = curve::evaluate(keys, t, dims, spatial).unwrap_or(k.v);
                out.push(Key::new(t, v));
            }
        }
    }
    out
}

/// An animated Lottie property from keys: values multiplied by `scale`, `dims` numbers each.
fn keyframes(keys: &[Key], dims: usize, spatial: bool, scale: f64, fps: f64) -> Value {
    let keys = plain_keys(keys, dims, spatial, fps);
    let val = |k: &Key| -> Value {
        if dims == 1 {
            json!([round(k.v[0] * scale)])
        } else {
            Value::Array((0..dims).map(|i| json!(round(k.v[i] * scale))).collect())
        }
    };
    let mut out = Vec::with_capacity(keys.len());
    for (i, k) in keys.iter().enumerate() {
        let mut o = json!({"t": round(frame_of(k.t, fps)), "s": val(k)});
        if let Some(b) = keys.get(i + 1) {
            if k.out == Interp::Hold {
                o["h"] = json!(1);
            } else {
                let d = segment_distance(k, b, dims, spatial);
                let (x1, y1, x2, y2) = bezier_handles(k, b, d);
                o["o"] = json!({"x": [round_e(x1)], "y": [round_e(y1)]});
                o["i"] = json!({"x": [round_e(x2)], "y": [round_e(y2)]});
                if spatial && (k.tan_out != [0.0; 2] || b.tan_in != [0.0; 2]) {
                    o["to"] = json!([round(k.tan_out[0] * scale), round(k.tan_out[1] * scale)]);
                    o["ti"] = json!([round(b.tan_in[0] * scale), round(b.tan_in[1] * scale)]);
                }
            }
        }
        out.push(o);
    }
    json!({"a": 1, "k": out})
}

/// Easing numbers keep more digits (they are fractions).
fn round_e(x: f64) -> f64 {
    let r = (x * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}

fn still(v: Value) -> Value {
    json!({"a": 0, "k": v})
}

fn point(p: [f64; 2], scale: f64) -> Value {
    json!([round(p[0] * scale), round(p[1] * scale)])
}

/// Lottie's blend mode numbers.
fn blend_code(b: BlendMode) -> Option<u8> {
    Some(match b {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::Darken => 4,
        BlendMode::Lighten => 5,
        BlendMode::ColorDodge => 6,
        BlendMode::ColorBurn => 7,
        BlendMode::HardLight => 8,
        BlendMode::SoftLight => 9,
        BlendMode::Difference => 10,
        BlendMode::Exclusion => 11,
        BlendMode::Hue => 12,
        BlendMode::Saturation => 13,
        BlendMode::Color => 14,
        BlendMode::Luminosity => 15,
        BlendMode::LinearDodge => 16,
        _ => return None,
    })
}

pub(crate) fn blend_of(code: i64) -> BlendMode {
    match code {
        1 => BlendMode::Multiply,
        2 => BlendMode::Screen,
        3 => BlendMode::Overlay,
        4 => BlendMode::Darken,
        5 => BlendMode::Lighten,
        6 => BlendMode::ColorDodge,
        7 => BlendMode::ColorBurn,
        8 => BlendMode::HardLight,
        9 => BlendMode::SoftLight,
        10 => BlendMode::Difference,
        11 => BlendMode::Exclusion,
        12 => BlendMode::Hue,
        13 => BlendMode::Saturation,
        14 => BlendMode::Color,
        15 => BlendMode::Luminosity,
        16 => BlendMode::LinearDodge,
        _ => BlendMode::Normal,
    }
}

/// A Lottie bezier shape (`v`, `i`, `o` relative to each vertex, `c`).
fn shape_json(p: &SubPath) -> Value {
    let mut v = Vec::with_capacity(p.nodes.len());
    let mut i = Vec::with_capacity(p.nodes.len());
    let mut o = Vec::with_capacity(p.nodes.len());
    for n in &p.nodes {
        v.push(json!([round(n.x as f64), round(n.y as f64)]));
        let rel = |h: Option<(f32, f32)>| match h {
            Some((x, y)) => json!([round((x - n.x) as f64), round((y - n.y) as f64)]),
            None => json!([0, 0]),
        };
        i.push(rel(n.h_in));
        o.push(rel(n.h_out));
    }
    json!({"c": p.closed, "v": v, "i": i, "o": o})
}

fn rgb01(c: [u8; 4]) -> Value {
    json!([
        round_e(c[0] as f64 / 255.0),
        round_e(c[1] as f64 / 255.0),
        round_e(c[2] as f64 / 255.0),
        1
    ])
}

/// Everything the writer of one file needs.
struct Writer<'a> {
    doc: &'a Document,
    anim: &'a AnimData,
    fonts: Option<&'a nvp_text::FontLibrary>,
    fps: f64,
    frames: f64,
    assets: Vec<Value>,
    notes: Vec<String>,
    next_asset: u32,
}

impl Writer<'_> {
    fn note(&mut self, s: String) {
        if !self.notes.contains(&s) {
            self.notes.push(s);
        }
    }

    /// An animated or still property of a layer: the track's keys, or `still`.
    fn prop(&self, id: LayerId, p: Prop, scale: f64, still_v: Value) -> Value {
        match self.anim.track(id, p) {
            Some(t) if t.enabled && !t.keys.is_empty() => {
                if t.keys.len() == 1 {
                    let k = &t.keys[0];
                    if p.dims() == 1 {
                        return still(json!(round(k.v[0] * scale)));
                    }
                    return still(Value::Array(
                        (0..p.dims())
                            .map(|i| json!(round(k.v[i] * scale)))
                            .collect(),
                    ));
                }
                keyframes(&t.keys, p.dims(), p.spatial(), scale, self.fps)
            }
            _ => still(still_v),
        }
    }

    /// The transform `ks` of a layer whose content space is placed by `content_map` (content ->
    /// parent) when nothing is animated.
    fn ks(&mut self, id: LayerId, content_map: nvp_core::Transform, opacity: f32) -> Value {
        let base = self
            .anim
            .xf_base(id)
            .unwrap_or_else(|| XfParts::decompose(content_map, [0.0, 0.0]));
        let skew_tracked = self.anim.track(id, Prop::Skew).is_some();
        let mut ks = json!({
            "a": self.prop(id, Prop::Anchor, 1.0, point(base.anchor, 1.0)),
            "p": self.prop(id, Prop::Position, 1.0, point(base.position, 1.0)),
            "s": self.prop(id, Prop::Scale, 100.0, point(base.scale, 100.0)),
            "r": self.prop(id, Prop::Rotation, 1.0, json!(round(base.rotation))),
            "o": self.prop(id, Prop::Opacity, 100.0, json!(round(opacity as f64 * 100.0))),
        });
        if skew_tracked || base.skew.abs() > 1e-9 {
            ks["sk"] = self.prop(id, Prop::Skew, -1.0, json!(round(-base.skew)));
            ks["sa"] = still(json!(0));
        }
        ks
    }

    /// In and out frames of a layer: a visibility track with one shown stretch maps onto them.
    fn in_out(&mut self, id: LayerId, name: &str) -> (f64, f64, bool) {
        let visible = self.doc.layer(id).is_some_and(|l| l.visible);
        let Some(t) = self.anim.track(id, Prop::Visible).filter(|t| t.enabled) else {
            return (0.0, self.frames, !visible);
        };
        // The stretches where the layer shows.
        let mut on: Option<f64> = None;
        let mut spans: Vec<(f64, f64)> = Vec::new();
        let first_on = t.keys.first().is_some_and(|k| k.v[0] >= 0.5);
        if first_on {
            on = Some(0.0);
        }
        for k in &t.keys {
            let f = frame_of(k.t, self.fps);
            match (k.v[0] >= 0.5, on) {
                (true, None) => on = Some(f),
                (false, Some(s)) => {
                    spans.push((s, f));
                    on = None;
                }
                _ => {}
            }
        }
        if let Some(s) = on {
            spans.push((s, self.frames));
        }
        match spans.as_slice() {
            [] => (0.0, self.frames, true),
            [(a, b)] => (round(*a), round(*b), false),
            _ => {
                self.note(format!(
                    "'{name}' is shown and hidden more than once; Lottie keeps only the first \
                     shown stretch."
                ));
                (round(spans[0].0), round(spans[0].1), false)
            }
        }
    }

    /// The masks of a layer (in content space).
    fn masks(&mut self, id: LayerId, origin: [f64; 2]) -> Option<Value> {
        let layer = self.doc.layer(id)?;
        let m = layer.mask_shape.as_ref()?;
        if m.feather > 0.0 {
            self.note(format!(
                "The feather of the mask of '{}' is not part of Lottie and was left out.",
                layer.name
            ));
        }
        let shift = |p: &SubPath| {
            let mut p = p.clone();
            for n in &mut p.nodes {
                n.x += origin[0] as f32;
                n.y += origin[1] as f32;
                n.h_in = n
                    .h_in
                    .map(|(x, y)| (x + origin[0] as f32, y + origin[1] as f32));
                n.h_out = n
                    .h_out
                    .map(|(x, y)| (x + origin[0] as f32, y + origin[1] as f32));
            }
            p
        };
        let track = self
            .anim
            .shape_track(id, ShapeTarget::Mask)
            .filter(|t| t.enabled && t.keys.len() > 1);
        let mut out = Vec::new();
        for (pi, p) in m.paths.iter().enumerate() {
            let pt = match track {
                Some(t) if t.keys.iter().all(|k| same_structure(&k.paths, &m.paths)) => {
                    let keys: Vec<(Time, Value, Key)> = t
                        .keys
                        .iter()
                        .map(|k| (k.t, shape_json(&shift(&k.paths[pi])), k.timing()))
                        .collect();
                    shape_keys(&keys, self.fps)
                }
                _ => still(shape_json(&shift(p))),
            };
            out.push(json!({
                "nm": format!("Mask {}", pi + 1),
                "mode": "a",
                "inv": m.invert,
                "pt": pt,
                "o": self.prop(id, Prop::MaskOpacity, 100.0, json!(round(m.opacity as f64 * 100.0))),
                "x": self.prop(id, Prop::MaskExpansion, 1.0, json!(round(m.expansion as f64))),
            }));
        }
        Some(Value::Array(out))
    }

    fn paint_item(&mut self, paint: &Paint, stroke: bool, opacity: Value, name: &str) -> Value {
        match paint {
            Paint::Solid(c) => {
                let (c_v, o) = (rgb01(*c), (c[3] as f64 / 255.0 * 100.0).round());
                let o = if o < 100.0 { still(json!(o)) } else { opacity };
                json!({"ty": if stroke {"st"} else {"fl"}, "c": still(c_v), "o": o})
            }
            Paint::Linear {
                from,
                to,
                stops,
                spread,
            } => {
                if *spread != nvp_core::vector::Spread::Pad {
                    self.note(format!(
                        "'{name}': a reflected or repeated gradient is written padded."
                    ));
                }
                json!({
                    "ty": if stroke {"gs"} else {"gf"}, "t": 1, "o": opacity,
                    "s": still(json!([round(from.0 as f64), round(from.1 as f64)])),
                    "e": still(json!([round(to.0 as f64), round(to.1 as f64)])),
                    "g": gradient_stops(stops),
                })
            }
            Paint::Radial {
                center,
                radius,
                stops,
                warp,
                ..
            } => {
                if warp.is_some() {
                    self.note(format!(
                        "'{name}': a stretched or focused radial gradient is written as a circle."
                    ));
                }
                json!({
                    "ty": if stroke {"gs"} else {"gf"}, "t": 2, "o": opacity,
                    "s": still(json!([round(center.0 as f64), round(center.1 as f64)])),
                    "e": still(json!([round((center.0 + radius) as f64), round(center.1 as f64)])),
                    "h": still(json!(0)), "a": still(json!(0)),
                    "g": gradient_stops(stops),
                })
            }
            Paint::Pattern(_) => {
                self.note(format!(
                    "'{name}': pattern paints are not part of Lottie; a grey stand-in was written."
                ));
                json!({"ty": if stroke {"st"} else {"fl"}, "c": still(json!([0.5, 0.5, 0.5, 1])), "o": opacity})
            }
        }
    }

    fn stroke_item(&mut self, id: Option<LayerId>, s: &StrokeStyle, name: &str) -> Value {
        let opacity = still(json!(100));
        let mut item = self.paint_item(&s.paint, true, opacity, name);
        if let (Some(id), Paint::Solid(c)) = (id, &s.paint)
            && self.anim.track(id, Prop::ShapeStroke).is_some()
        {
            item["c"] = self.prop(id, Prop::ShapeStroke, 1.0, rgb01(*c));
        }
        item["w"] = match id {
            Some(id) => self.prop(
                id,
                Prop::ShapeStrokeWidth,
                1.0,
                json!(round(s.width as f64)),
            ),
            None => still(json!(round(s.width as f64))),
        };
        item["lc"] = json!(match s.cap {
            nvp_core::LineCap::Butt => 1,
            nvp_core::LineCap::Round => 2,
            nvp_core::LineCap::Square => 3,
        });
        item["lj"] = json!(match s.join {
            nvp_core::LineJoin::Miter => 1,
            nvp_core::LineJoin::Round => 2,
            nvp_core::LineJoin::Bevel => 3,
        });
        item["ml"] = json!(round(s.miter_limit as f64));
        if !s.dash.is_empty() {
            let mut d = Vec::new();
            for (k, len) in s.dash.iter().enumerate() {
                d.push(json!({"n": if k % 2 == 0 {"d"} else {"g"}, "nm": if k % 2 == 0 {"dash"} else {"gap"}, "v": still(json!(round(*len as f64)))}));
            }
            let off = match id {
                Some(id) => self.prop(
                    id,
                    Prop::DashOffset,
                    1.0,
                    json!(round(s.opts.dash_offset as f64)),
                ),
                None => still(json!(round(s.opts.dash_offset as f64))),
            };
            d.push(json!({"n": "o", "nm": "offset", "v": off}));
            item["d"] = Value::Array(d);
        }
        if s.brush.is_some()
            || s.opts.profile.is_some()
            || s.opts.arrow_start.is_some()
            || s.opts.arrow_end.is_some()
            || s.opts.align != nvp_core::strokeopts::StrokeAlign::Centre
        {
            self.note(format!(
                "'{name}': brushes, width profiles, arrowheads and inside/outside strokes are \
                 not part of Lottie; the stroke was written as a plain centred line."
            ));
        }
        item
    }

    /// The `shapes` of a shape layer.
    fn shape_items(&mut self, id: LayerId, v: &VectorData, name: &str) -> Vec<Value> {
        // The paths: animated when the layer morphs with keys of the same structure.
        let track = self
            .anim
            .shape_track(id, ShapeTarget::Path)
            .filter(|t| t.enabled && t.keys.len() > 1);
        let morph_ok =
            track.is_some_and(|t| t.keys.iter().all(|k| same_structure(&k.paths, &v.paths)));
        if track.is_some() && !morph_ok {
            self.note(format!(
                "'{name}': its shape keys have different numbers of points; Lottie needs equal \
                 ones, so the shape was written still."
            ));
        }
        if v.paths.iter().any(|p| p.nodes.iter().any(|n| n.hide_edge)) {
            self.note(format!(
                "'{name}': hidden stroke segments are drawn in Lottie."
            ));
        }
        let paths: Vec<Value> = v
            .paths
            .iter()
            .enumerate()
            .map(|(pi, p)| {
                let ks = match track {
                    Some(t) if morph_ok => {
                        let keys: Vec<(Time, Value, Key)> = t
                            .keys
                            .iter()
                            .map(|k| (k.t, shape_json(&k.paths[pi]), k.timing()))
                            .collect();
                        shape_keys(&keys, self.fps)
                    }
                    _ => still(shape_json(p)),
                };
                json!({"ty": "sh", "nm": format!("Path {}", pi + 1), "ks": ks})
            })
            .collect();
        // Styles from bottom to top: fill, stroke, extras.
        struct Style {
            item: Value,
            stroke: bool,
        }
        let mut styles: Vec<Style> = Vec::new();
        if let Some(f) = &v.fill {
            let mut item = self.paint_item(f, false, still(json!(100)), name);
            if let Paint::Solid(c) = f
                && self.anim.track(id, Prop::ShapeFill).is_some()
            {
                item["c"] = self.prop(id, Prop::ShapeFill, 1.0, rgb01(*c));
            }
            item["r"] = json!(match v.fill_rule {
                nvp_core::FillRule::NonZero => 1,
                nvp_core::FillRule::EvenOdd => 2,
            });
            styles.push(Style {
                item,
                stroke: false,
            });
        }
        if let Some(s) = &v.stroke {
            let item = self.stroke_item(Some(id), s, name);
            styles.push(Style { item, stroke: true });
        }
        for e in &v.extras {
            if !e.visible {
                continue;
            }
            let o = still(json!(round(e.opacity as f64 * 100.0)));
            let item = match &e.kind {
                nvp_core::vector::ExtraKind::Fill(p) => {
                    let mut item = self.paint_item(p, false, o, name);
                    item["r"] = json!(1);
                    item
                }
                nvp_core::vector::ExtraKind::Stroke(s) => {
                    let mut item = self.stroke_item(None, s, name);
                    item["o"] = o;
                    item
                }
            };
            styles.push(Style {
                stroke: item["ty"] == "st" || item["ty"] == "gs",
                item,
            });
        }
        let trim = v.stroke.as_ref().and_then(|s| s.opts.trim);
        let trim_animated = [Prop::TrimStart, Prop::TrimEnd, Prop::TrimOffset]
            .iter()
            .any(|p| self.anim.track(id, *p).is_some());
        let tm = (trim.is_some() || trim_animated).then(|| {
            let t = trim.unwrap_or_default();
            json!({
                "ty": "tm", "nm": "Trim",
                "s": self.prop(id, Prop::TrimStart, 100.0, json!(round(t.start as f64 * 100.0))),
                "e": self.prop(id, Prop::TrimEnd, 100.0, json!(round(t.end as f64 * 100.0))),
                "o": self.prop(id, Prop::TrimOffset, 360.0, json!(round(t.offset as f64 * 360.0))),
                "m": 1,
            })
        });
        let rp = v.repeater.map(|r| {
            let (cx, cy) = paths_middle(&v.paths);
            json!({
                "ty": "rp", "nm": "Repeater", "m": 1,
                "c": self.prop(id, Prop::RepeatCopies, 1.0, json!(round(r.copies as f64))),
                "o": still(json!(0)),
                "tr": {
                    "ty": "tr",
                    "a": still(json!([round(cx), round(cy)])),
                    "p": still(json!([round(cx + r.offset.0 as f64), round(cy + r.offset.1 as f64)])),
                    "s": still(json!([round(r.scale as f64 * 100.0), round(r.scale as f64 * 100.0)])),
                    "r": still(json!(round(r.rotation as f64))),
                    "so": still(json!(100)), "eo": still(json!(100)),
                }
            })
        });
        if v.repeater.is_some()
            && [Prop::RepeatOffset, Prop::RepeatRotation, Prop::RepeatScale]
                .iter()
                .any(|p| self.anim.track(id, *p).is_some())
        {
            self.note(format!(
                "'{name}': only the copy count of a repeater animates in Lottie."
            ));
        }
        // One group per style, top-most style first (a Lottie list draws its first item on top).
        let mut out = Vec::new();
        for st in styles.into_iter().rev() {
            let mut it = paths.clone();
            if st.stroke
                && let Some(tm) = &tm
            {
                it.push(tm.clone());
            }
            if let Some(rp) = &rp {
                it.push(rp.clone());
            }
            it.push(st.item);
            it.push(identity_tr());
            out.push(json!({"ty": "gr", "nm": "Style", "it": it}));
        }
        out
    }

    fn picture_asset(
        &mut self,
        img: &nvp_core::TiledImage,
        name: &str,
    ) -> Option<(String, u32, u32, u32, u32)> {
        let (x0, y0, x1, y1) = img.content_bounds()?;
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if w == 0 || h == 0 {
            return None;
        }
        if w as u64 * h as u64 > MAX_EMBED_PIXELS {
            self.note(format!(
                "'{name}' is larger than {} pixels and was left out.",
                MAX_EMBED_PIXELS
            ));
            return None;
        }
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                data.extend_from_slice(&img.pixel(x, y));
            }
        }
        let png = crate::encode_png(&crate::Rgba8Image {
            width: w,
            height: h,
            data,
            source_profile: None,
        })
        .ok()?;
        let id = format!("image_{}", self.next_asset);
        self.next_asset += 1;
        self.assets.push(json!({
            "id": id, "w": w, "h": h, "u": "", "e": 1,
            "p": format!("data:image/png;base64,{}", nvp_core::base64::encode(&png)),
        }));
        Some((id, w, h, x0, y0))
    }

    /// The Lottie layers of a list given bottom first; answers them top first.
    fn layers(&mut self, ids: &[LayerId]) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        let mut ind = 0u32;
        // Top first: Lottie draws its first layer on top.
        let order: Vec<LayerId> = ids.iter().rev().copied().collect();
        // Which layers are mattes of the layer below them.
        let mut matte_of: std::collections::HashMap<LayerId, nvp_core::maskshape::MatteMode> =
            Default::default();
        for &id in &order {
            if let Some(m) = self.doc.layer(id).and_then(|l| l.matte)
                && let Some(above) = self.doc.layer_above(id)
            {
                matte_of.insert(above, m);
            }
        }
        for id in order {
            let Some(v) = self.layer(id) else { continue };
            let mut v = v;
            ind += 1;
            v["ind"] = json!(ind);
            if matte_of.contains_key(&id) {
                v["td"] = json!(1);
            }
            if let Some(m) = self.doc.layer(id).and_then(|l| l.matte) {
                v["tt"] = json!(match m {
                    nvp_core::maskshape::MatteMode::Alpha => 1,
                    nvp_core::maskshape::MatteMode::AlphaInverted => 2,
                    nvp_core::maskshape::MatteMode::Luma => 3,
                    nvp_core::maskshape::MatteMode::LumaInverted => 4,
                });
            }
            out.push(v);
        }
        out
    }

    fn layer(&mut self, id: LayerId) -> Option<Value> {
        let doc = self.doc;
        let layer = doc.layer(id)?;
        let name = layer.name.clone();
        let (ip, op, hidden) = self.in_out(id, &name);
        let content = xform::content_transform(doc, id, layer.transform);
        let origin = xform::content_origin(doc, id);
        let mut v = json!({
            "ddd": 0, "nm": name, "sr": 1, "st": 0, "ip": ip, "op": op,
            "ao": if self.anim.orients(id) {1} else {0},
        });
        if hidden {
            v["hd"] = json!(true);
        }
        match blend_code(layer.blend) {
            Some(b) => v["bm"] = json!(b),
            None => {
                v["bm"] = json!(0);
                self.note(format!(
                    "The blend mode of '{name}' is not in Lottie; it was written as normal."
                ));
            }
        }
        if doc.effects(id).is_some_and(|e| !e.is_identity()) {
            self.note(format!(
                "The layer effects of '{name}' are not part of Lottie."
            ));
        }
        if layer.mask_shape.is_none() && doc.mask(id).is_some() && layer.mask_enabled {
            self.note(format!(
                "The painted mask of '{name}' is not part of Lottie (masks drawn as shapes are)."
            ));
        }
        for t in self.anim.layer_tracks(id) {
            if matches!(
                t.prop,
                Prop::Filter(_)
                    | Prop::Adjust(_)
                    | Prop::Effect(..)
                    | Prop::FillOpacity
                    | Prop::TextSize
                    | Prop::TextColour
                    | Prop::TextAnim(..)
                    | Prop::MaskFeather
            ) {
                let p = t.prop.label();
                self.note(format!(
                    "'{name}': the animated '{p}' is not part of Lottie."
                ));
            }
        }
        let opacity = layer.opacity;
        match layer.kind {
            LayerKind::Group => {
                let children = layer.children.clone();
                let refid = format!("comp_{}", self.next_asset);
                self.next_asset += 1;
                let inner = self.layers(&children);
                self.assets
                    .push(json!({"id": refid, "nm": name, "layers": inner}));
                let (w, h) = doc.canvas_size();
                v["ty"] = json!(0);
                v["refId"] = json!(refid);
                v["w"] = json!(w);
                v["h"] = json!(h);
            }
            LayerKind::Adjustment | LayerKind::LiveFilter => {
                self.note(format!(
                    "'{name}' is an adjustment or filter layer; those are not part of Lottie."
                ));
                return None;
            }
            LayerKind::Fill => match doc.fill(id) {
                Some(nvp_core::fill::FillData::Solid { color, alpha }) => {
                    let (w, h) = doc.canvas_size();
                    let hex = format!(
                        "#{:02x}{:02x}{:02x}",
                        (color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (color[2].clamp(0.0, 1.0) * 255.0).round() as u8
                    );
                    v["ty"] = json!(1);
                    v["sc"] = json!(hex);
                    v["sw"] = json!(w);
                    v["sh"] = json!(h);
                    let o = opacity * alpha;
                    v["ks"] = self.ks(id, nvp_core::Transform::IDENTITY, o);
                    return Some(v);
                }
                _ => {
                    self.note(format!(
                        "'{name}': only solid fill layers are part of Lottie."
                    ));
                    return None;
                }
            },
            _ => {
                if let Some(data) = doc.vector(id) {
                    let data = data.clone();
                    v["ty"] = json!(4);
                    v["shapes"] = Value::Array(self.shape_items(id, &data, &name));
                } else if let (Some(lib), Some((frame, data))) = (self.fonts, doc.text_part(id))
                    && let Ok(groups) =
                        nvp_text::coloured_paths(lib, &doc.rendered_text(id, &data), &[&frame], 0)
                {
                    if data.outline.is_some() || data.shadow.is_some() {
                        self.note(format!(
                            "The outline and shadow of the text '{name}' are not part of the \
                             Lottie shapes."
                        ));
                    }
                    v["ty"] = json!(4);
                    let mut items = Vec::new();
                    for (c, paths) in groups.iter().rev() {
                        let mut it: Vec<Value> = paths
                            .iter()
                            .map(|p| json!({"ty": "sh", "ks": still(shape_json(p))}))
                            .collect();
                        let o = (c[3] as f64 / 255.0 * 100.0).round();
                        it.push(json!({"ty": "fl", "c": still(rgb01(*c)), "o": still(json!(o)), "r": 1}));
                        it.push(identity_tr());
                        items.push(json!({"ty": "gr", "nm": "Letters", "it": it}));
                    }
                    v["shapes"] = Value::Array(items);
                } else {
                    let img = doc.pixels(id)?;
                    if doc.text(id).is_some() {
                        self.note(format!(
                            "The text '{name}' was written as a picture (no fonts to outline it)."
                        ));
                    }
                    let img = img.clone();
                    let (refid, _w, _h, x0, y0) = self.picture_asset(&img, &name)?;
                    v["ty"] = json!(2);
                    v["refId"] = json!(refid);
                    // The picture starts at the corner of what it shows.
                    let shifted =
                        nvp_core::Transform::translate(x0 as f32, y0 as f32).then(content);
                    if self.anim.has_transform(id) {
                        // The animated channels place the whole pixel grid: move the anchor.
                        let mut base = self.anim.xf_base(id).unwrap_or_default();
                        base.anchor = [base.anchor[0] - x0 as f64, base.anchor[1] - y0 as f64];
                        let mut ks = self.ks(id, content, opacity);
                        if self.anim.track(id, Prop::Anchor).is_some() {
                            self.note(format!(
                                "'{name}': an animated anchor of a picture is moved by its empty \
                                 border in Lottie."
                            ));
                        } else {
                            ks["a"] = still(point(base.anchor, 1.0));
                        }
                        v["ks"] = ks;
                    } else {
                        v["ks"] = self.ks(id, shifted, opacity);
                    }
                    return Some(v);
                }
            }
        }
        if let Some(m) = self.masks(id, origin) {
            v["hasMask"] = json!(true);
            v["masksProperties"] = m;
        }
        v["ks"] = self.ks(id, content, opacity);
        Some(v)
    }
}

fn identity_tr() -> Value {
    json!({
        "ty": "tr", "p": still(json!([0, 0])), "a": still(json!([0, 0])),
        "s": still(json!([100, 100])), "r": still(json!(0)), "o": still(json!(100)),
        "sk": still(json!(0)), "sa": still(json!(0)),
    })
}

fn gradient_stops(stops: &[nvp_core::vector::GradientStop]) -> Value {
    let mut k: Vec<f64> = Vec::new();
    for s in stops {
        k.push(round_e(s.pos as f64));
        for c in &s.color[..3] {
            k.push(round_e(*c as f64 / 255.0));
        }
    }
    if stops.iter().any(|s| s.color[3] != 255) {
        for s in stops {
            k.push(round_e(s.pos as f64));
            k.push(round_e(s.color[3] as f64 / 255.0));
        }
    }
    json!({"p": stops.len(), "k": still(Value::Array(k.into_iter().map(|x| json!(x)).collect()))})
}

fn paths_middle(paths: &[SubPath]) -> (f64, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for n in paths.iter().flat_map(|p| &p.nodes) {
        x0 = x0.min(n.x as f64);
        y0 = y0.min(n.y as f64);
        x1 = x1.max(n.x as f64);
        y1 = y1.max(n.y as f64);
    }
    if x0 > x1 {
        (0.0, 0.0)
    } else {
        ((x0 + x1) / 2.0, (y0 + y1) / 2.0)
    }
}

/// Whether two shapes have the same paths and node counts (Lottie blends point by point).
pub(crate) fn same_structure(a: &[SubPath], b: &[SubPath]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(p, q)| p.nodes.len() == q.nodes.len() && p.closed == q.closed)
}

/// Keyframes of a shape (path) property: each key has its shape value and its timing.
fn shape_keys(keys: &[(Time, Value, Key)], fps: f64) -> Value {
    let mut out = Vec::with_capacity(keys.len());
    for (i, (t, shape, timing)) in keys.iter().enumerate() {
        let mut o = json!({"t": round(frame_of(*t, fps)), "s": [shape]});
        if let Some((_, _, next)) = keys.get(i + 1) {
            if timing.out == Interp::Hold {
                o["h"] = json!(1);
            } else {
                let mut a = *timing;
                let mut b = *next;
                a.v[0] = 0.0;
                b.v[0] = 1.0;
                let (x1, y1, x2, y2) = bezier_handles(&a, &b, 1.0);
                o["o"] = json!({"x": [round_e(x1)], "y": [round_e(y1)]});
                o["i"] = json!({"x": [round_e(x2)], "y": [round_e(y2)]});
            }
        }
        out.push(o);
    }
    json!({"a": 1, "k": out})
}

/// The Lottie JSON of `doc` (its whole timeline) and notes on what was left out. With `fonts`,
/// text layers become shapes; without, they are pictures.
pub fn export(doc: &Document, fonts: Option<&nvp_text::FontLibrary>) -> (Value, Vec<String>) {
    let anim = doc.anim();
    let setup = anim.setup;
    let fps = setup.fps.as_f64();
    let frames = (frame_of(setup.duration, fps)).max(1.0);
    let mut w = Writer {
        doc,
        anim,
        fonts,
        fps,
        frames: round(frames),
        assets: Vec::new(),
        notes: Vec::new(),
        next_asset: 0,
    };
    let layers = w.layers(doc.roots());
    for t in anim.tracks() {
        if t.expression.is_some() || !t.modifiers.is_empty() {
            w.note("Expressions and modifiers are not written to Lottie.".into());
        }
    }
    let (cw, ch) = doc.canvas_size();
    let name = doc
        .template()
        .map_or_else(|| "Animation".to_string(), |m| m.name.clone());
    let out = json!({
        "v": WRITER_VERSION, "fr": round(fps), "ip": 0, "op": round(frames),
        "w": cw, "h": ch, "nm": name, "ddd": 0,
        "assets": w.assets, "layers": layers,
        "meta": {"g": "Norse Vecpixel"},
    });
    w.notes.sort();
    (out, w.notes)
}

/// The Lottie JSON text of `doc` (compact).
pub fn export_string(
    doc: &Document,
    fonts: Option<&nvp_text::FontLibrary>,
) -> (String, Vec<String>) {
    let (v, notes) = export(doc, fonts);
    (serde_json::to_string(&v).unwrap_or_default(), notes)
}

/// Writes `doc` as a Lottie JSON file (atomically).
pub fn write(
    path: &std::path::Path,
    doc: &Document,
    fonts: Option<&nvp_text::FontLibrary>,
) -> Result<Vec<String>, crate::IoError> {
    let (text, notes) = export_string(doc, fonts);
    nvp_core::atomicfile::write_bytes(path, text.as_bytes())?;
    Ok(notes)
}

/// A short summary of a file's subset, for logs and tests.
pub fn describe(v: &Value) -> String {
    let mut s = String::new();
    let n = v["layers"].as_array().map_or(0, Vec::len);
    let _ = write!(
        s,
        "{n} layers, {} assets",
        v["assets"].as_array().map_or(0, Vec::len)
    );
    s
}
