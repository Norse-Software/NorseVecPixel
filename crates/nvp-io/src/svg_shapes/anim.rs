//! Animated SVG: CSS `@keyframes` on wrapper groups around animated layers (export only).
//!
//! The document is written as it is at the start of the work area; every layer whose
//! transform, opacity or visibility is animated is wrapped in groups that each animate ONE
//! channel (position, rotation, skew, scale, anchor, opacity, visibility), so every channel
//! keeps its own key times and eases: a segment between two keys is a CSS `cubic-bezier`
//! (the same curve the program evaluates), `step-end` for held keys, and channels with
//! springs, bounces, steps, curved motion paths or auto-orient are sampled once per frame.
//! Other animated properties (colours, widths, shapes ...) are written as they are at the
//! start, with a note. Players without CSS animation show that first frame.

use std::fmt::Write as _;

use nvp_core::anim::{AnimData, EaseShape, Interp, Key, Prop, Time, curve, xf_parts_at};
use nvp_core::{Document, LayerId};

use super::num;

/// The animation part of one export.
pub(super) struct CssAnim {
    pub css: String,
    pub notes: Vec<String>,
    count: u32,
    start: Time,
    len: f64,
    fps: f64,
    looped: bool,
}

/// What wraps one layer.
pub(super) struct Wrap {
    pub open: String,
    pub close: String,
    /// The layer's own transform is replaced by the wrappers.
    pub transform: bool,
    pub opacity: bool,
    pub visible: bool,
}

fn pct(x: f64) -> String {
    let p = (x * 100.0).clamp(0.0, 100.0);
    let s = format!("{:.4}", p);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

impl CssAnim {
    pub fn new(doc: &Document) -> CssAnim {
        let s = doc.anim().setup;
        let len = ((s.work_end.0 - s.work_start.0) as f64 / nvp_core::anim::time::FLICKS as f64)
            .max(1e-3);
        CssAnim {
            css: String::new(),
            notes: Vec::new(),
            count: 0,
            start: s.work_start,
            len,
            fps: s.fps.as_f64(),
            looped: s.loop_play,
        }
    }

    fn frac(&self, t: Time) -> f64 {
        (t.0 - self.start.0) as f64 / nvp_core::anim::time::FLICKS as f64 / self.len
    }

    /// One `@keyframes` rule; answers the `animation` declaration that plays it.
    fn rule(&mut self, frames: &[(f64, String, Option<String>)]) -> String {
        self.count += 1;
        let name = format!("nvpa{}", self.count);
        let _ = writeln!(self.css, "@keyframes {name} {{");
        for (at, decl, timing) in frames {
            let t = timing
                .as_ref()
                .map(|t| format!(" animation-timing-function:{t};"))
                .unwrap_or_default();
            let _ = writeln!(self.css, "  {} {{ {decl};{t} }}", pct(*at));
        }
        self.css.push_str("}\n");
        let count = if self.looped { "infinite" } else { "1" };
        format!(
            "animation:{name} {}s linear {count} both;transform-box:view-box;transform-origin:0 0",
            num(self.len as f32)
        )
    }

    /// Keyframes of one channel: from its keys when they map onto CSS directly, else a frame
    /// at a time. `css` turns a value into the declaration.
    fn channel(
        &mut self,
        keys: &[Key],
        dims: usize,
        spatial: bool,
        sample: Option<&dyn Fn(Time) -> nvp_core::anim::Value>,
        css: &dyn Fn(&nvp_core::anim::Value) -> String,
    ) -> String {
        let end = Time(self.start.0 + (self.len * nvp_core::anim::time::FLICKS as f64) as i64);
        let inside = keys.iter().all(|k| k.t >= self.start && k.t <= end);
        let simple = sample.is_none()
            && inside
            && keys.windows(2).all(|w| {
                let (a, b) = (&w[0], &w[1]);
                a.shape == EaseShape::None
                    && a.steps == 0
                    && !(spatial && (a.tan_out != [0.0; 2] || b.tan_in != [0.0; 2]))
            });
        let at = |t: Time| -> nvp_core::anim::Value {
            match sample {
                Some(f) => f(t),
                None => curve::evaluate(keys, t, dims, spatial).unwrap_or([0.0; 4]),
            }
        };
        let mut frames: Vec<(f64, String, Option<String>)> = Vec::new();
        if simple {
            let first = keys.first().map_or(self.start, |k| k.t);
            if first > self.start {
                frames.push((0.0, css(&at(self.start)), Some("step-end".into())));
            }
            for (i, k) in keys.iter().enumerate() {
                let timing = keys.get(i + 1).map(|b| {
                    if k.out == Interp::Hold {
                        "step-end".to_string()
                    } else {
                        let d = crate::lottie::segment_distance(k, b, dims, spatial);
                        let (x1, y1, x2, y2) = crate::lottie::bezier_handles(k, b, d);
                        format!(
                            "cubic-bezier({},{},{},{})",
                            num(x1 as f32),
                            num(y1 as f32),
                            num(x2 as f32),
                            num(y2 as f32)
                        )
                    }
                });
                frames.push((self.frac(k.t), css(&k.v), timing));
            }
            if keys.last().is_some_and(|k| k.t < end) {
                frames.push((1.0, css(&at(end)), None));
            }
        } else {
            let n = (self.len * self.fps).ceil().clamp(1.0, 3000.0) as i64;
            for f in 0..=n {
                let t = Time(
                    self.start.0
                        + (f as f64 / n as f64 * self.len * nvp_core::anim::time::FLICKS as f64)
                            as i64,
                );
                frames.push((f as f64 / n as f64, css(&at(t)), Some("linear".into())));
            }
        }
        self.rule(&frames)
    }

    /// The wrappers of layer `id`, when its transform, opacity or visibility is animated.
    pub fn wrap(&mut self, doc: &Document, id: LayerId) -> Option<Wrap> {
        let anim: &AnimData = doc.anim();
        let name = doc.layer(id).map_or(String::new(), |l| l.name.clone());
        let mut other = Vec::new();
        for t in anim.layer_tracks(id) {
            if t.enabled
                && !t.prop.is_transform()
                && !matches!(t.prop, Prop::Opacity | Prop::Visible)
            {
                other.push(t.prop.label());
            }
        }
        if anim.shape_tracks().any(|t| t.layer == id) {
            other.push("Shape".into());
        }
        if !other.is_empty() {
            self.notes.push(format!(
                "'{name}': only position, rotation, scale, skew, anchor, opacity and visibility \
                 animate in SVG; {} were written as they are at the start.",
                other.join(", ")
            ));
        }
        let xf = anim.has_transform(id);
        let op = anim
            .track(id, Prop::Opacity)
            .filter(|t| t.enabled && t.keys.len() > 1);
        let vis = anim
            .track(id, Prop::Visible)
            .filter(|t| t.enabled && t.keys.len() > 1);
        if !xf && op.is_none() && vis.is_none() {
            return None;
        }
        let mut open = String::new();
        let mut close = String::new();
        // Each wrapper carries its value at the start as an attribute (what players without
        // CSS animation show) and, when it moves, the animation (which wins in a browser).
        let push = |attr: String, style: Option<String>, open: &mut String, close: &mut String| {
            let style = style.map(|s| format!(" style=\"{s}\"")).unwrap_or_default();
            let _ = writeln!(open, "<g {attr}{style}>");
            close.insert_str(0, "</g>\n");
        };
        let start = self.start;
        if let Some(t) = vis {
            let s = self.channel(&t.keys, 1, false, None, &|v| {
                if v[0] >= 0.5 {
                    "visibility:visible".into()
                } else {
                    "visibility:hidden".into()
                }
            });
            let v0 = t.value_at(start).map_or(1.0, |v| v[0]);
            let attr = format!(
                "visibility=\"{}\"",
                if v0 >= 0.5 { "visible" } else { "hidden" }
            );
            push(attr, Some(s), &mut open, &mut close);
        }
        if let Some(t) = op {
            let s = self.channel(&t.keys, 1, false, None, &|v| {
                format!("opacity:{}", num(v[0] as f32))
            });
            let v0 = t.value_at(start).map_or(1.0, |v| v[0]);
            push(
                format!("opacity=\"{}\"", num(v0 as f32)),
                Some(s),
                &mut open,
                &mut close,
            );
        }
        if xf {
            let base = anim.xf_base(id).unwrap_or_default();
            let orient = anim.orients(id);
            let at_start = xf_parts_at(anim, id, base, start);
            // Outside in: position, rotation, skew, scale, anchor.
            for prop in [
                Prop::Position,
                Prop::Rotation,
                Prop::Skew,
                Prop::Scale,
                Prop::Anchor,
            ] {
                let css = |v: &nvp_core::anim::Value| -> String {
                    let (x, y) = (num(v[0] as f32), num(v[1] as f32));
                    match prop {
                        Prop::Position => format!("transform:translate({x}px,{y}px)"),
                        Prop::Rotation => format!("transform:rotate({x}deg)"),
                        Prop::Skew => format!("transform:skewX({x}deg)"),
                        Prop::Scale => format!("transform:scale({x},{y})"),
                        _ => format!(
                            "transform:translate({}px,{}px)",
                            num(-v[0] as f32),
                            num(-v[1] as f32)
                        ),
                    }
                };
                let v0 = match prop {
                    Prop::Position => [at_start.position[0], at_start.position[1], 0.0, 0.0],
                    Prop::Rotation => [at_start.rotation, 0.0, 0.0, 0.0],
                    Prop::Skew => [at_start.skew, 0.0, 0.0, 0.0],
                    Prop::Scale => [at_start.scale[0], at_start.scale[1], 0.0, 0.0],
                    _ => [at_start.anchor[0], at_start.anchor[1], 0.0, 0.0],
                };
                let (x, y) = (num(v0[0] as f32), num(v0[1] as f32));
                let attr = match prop {
                    Prop::Position => format!("transform=\"translate({x} {y})\""),
                    Prop::Rotation => format!("transform=\"rotate({x})\""),
                    Prop::Skew => format!("transform=\"skewX({x})\""),
                    Prop::Scale => format!("transform=\"scale({x} {y})\""),
                    _ => format!(
                        "transform=\"translate({} {})\"",
                        num(-v0[0] as f32),
                        num(-v0[1] as f32)
                    ),
                };
                let track = anim
                    .track(id, prop)
                    .filter(|t| t.enabled && t.keys.len() > 1);
                let orient_here = prop == Prop::Rotation && orient;
                let style = if orient_here {
                    let f = |t: Time| {
                        let p = xf_parts_at(anim, id, base, t);
                        [p.rotation, 0.0, 0.0, 0.0]
                    };
                    let keys = track.map_or(&[][..], |t| t.keys.as_slice());
                    Some(self.channel(keys, 1, false, Some(&f), &css))
                } else {
                    track.map(|t| self.channel(&t.keys, prop.dims(), prop.spatial(), None, &css))
                };
                if style.is_none() {
                    let nothing = match prop {
                        Prop::Rotation | Prop::Skew => v0[0] == 0.0,
                        Prop::Scale => v0[0] == 1.0 && v0[1] == 1.0,
                        _ => v0[0] == 0.0 && v0[1] == 0.0,
                    };
                    if nothing {
                        continue;
                    }
                }
                push(attr, style, &mut open, &mut close);
            }
        }
        Some(Wrap {
            open,
            close,
            transform: xf,
            opacity: op.is_some(),
            visible: vis.is_some(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SvgOptions, to_svg_with};
    use nvp_core::anim::{AnimData, Key, NamedEase, Prop, Time, Track, XfParts};
    use nvp_core::{Document, LayerKind};

    fn moving_square() -> Document {
        let mut doc = Document::new(200, 120, 72.0);
        let id = doc.add_layer(None, "Square", LayerKind::Pixel).unwrap();
        doc.pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 30, 30, [200, 40, 40, 255]);
        let mut anim = AnimData::default();
        anim.setup.duration = Time::from_seconds(2.0);
        anim.setup.work_end = anim.setup.duration;
        anim.set_xf_base(
            id,
            XfParts {
                anchor: [25.0, 25.0],
                position: [25.0, 25.0],
                ..XfParts::default()
            },
        );
        let mut p = Track::new(id, Prop::Position);
        let mut a = Key::new(Time::ZERO, [25.0, 25.0, 0.0, 0.0]);
        NamedEase::EasyEase.apply(&mut a);
        let mut b = Key::new(Time::from_seconds(1.0), [150.0, 80.0, 0.0, 0.0]);
        NamedEase::EasyEase.apply(&mut b);
        p.keys = vec![a, b];
        anim.put_track(p);
        let mut r = Track::new(id, Prop::Rotation);
        r.keys = vec![
            Key::hold(Time::ZERO, [0.0; 4]),
            Key::new(Time::from_seconds(1.5), [45.0, 0.0, 0.0, 0.0]),
        ];
        anim.put_track(r);
        let mut o = Track::new(id, Prop::Opacity);
        o.keys = vec![
            Key::new(Time::from_seconds(0.5), [1.0, 0.0, 0.0, 0.0]),
            Key::new(Time::from_seconds(2.0), [0.2, 0.0, 0.0, 0.0]),
        ];
        anim.put_track(o);
        doc.load_anim(anim);
        // The live document is posed somewhere in the middle: the export starts at the start.
        nvp_core::anim::pose(&mut doc, Time::from_seconds(1.2));
        doc
    }

    #[test]
    fn an_animated_svg_has_one_keyframe_rule_per_channel_and_draws_its_first_frame() {
        let doc = moving_square();
        let (svg, notes) = to_svg_with(
            &doc,
            &SvgOptions {
                animate: true,
                ..SvgOptions::default()
            },
        );
        assert!(notes.is_empty(), "{notes:?}");
        assert!(svg.contains("<style>"));
        assert_eq!(svg.matches("@keyframes").count(), 3, "{svg}");
        assert!(
            svg.contains("cubic-bezier(0.333,0,0.667,1)"),
            "easy ease: {svg}"
        );
        assert!(svg.contains("step-end"), "held rotation");
        assert!(svg.contains("translate(150px,80px)"));
        assert!(svg.contains("opacity:0.2"));
        assert!(svg.contains("translate(-25 -25)"), "the still anchor");
        assert!(
            svg.contains("transform=\"translate(25 25)\""),
            "start position"
        );
        assert!(svg.contains("infinite"));
        // Without CSS (resvg ignores it) the picture is the first frame.
        let start = nvp_core::anim::document_at(&doc, Time::ZERO);
        let (mean, _) = super::super::tests::svg_vs_composite(&start, &svg);
        assert!(mean < 1.0, "mean difference {mean}");
        // Off: a still drawing of the posed document, no style.
        let (still, _) = to_svg_with(&doc, &SvgOptions::default());
        assert!(!still.contains("@keyframes"));
    }
}
