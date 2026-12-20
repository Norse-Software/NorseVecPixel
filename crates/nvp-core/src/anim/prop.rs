//! The properties that can be animated, addressed by layer id + property path, and how each is
//! read from and written to a plain document.
//!
//! Text ids (files, the agent API): `anchor`, `position`, `scale`, `rotation`, `skew`,
//! `opacity`, `fill_opacity`, `visible`, `filter/<n>` (number n of a live filter layer's
//! settings), `adjust/<n>` (of an adjustment layer), `effect/<slot>/<n>` (of a layer style, slot
//! as in `effects::SLOTS`), `shape/fill_colour`, `shape/stroke_colour`, `shape/stroke_width`,
//! `text/size`, `text/colour`, `shape/trim_start`, `shape/trim_end`, `shape/trim_offset`,
//! `shape/dash_offset`, `shape/repeat_copies`, `shape/repeat_offset`, `shape/repeat_rotation`,
//! `shape/repeat_scale`, `mask/feather`, `mask/expansion`, `mask/opacity`,
//! `text/animator/<i>/<setting>` (setting as in `textanim::field::IDS`).

use crate::document::Document;
use crate::layer::{LayerId, LayerKind};

use super::curve::Value;

/// An animatable property of a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Prop {
    Anchor,
    Position,
    Scale,
    Rotation,
    Skew,
    Opacity,
    FillOpacity,
    Visible,
    /// Number n of a live filter layer's settings (`Filter::params`).
    Filter(u8),
    /// Number n of an adjustment layer's settings (`Adjustment::params`).
    Adjust(u8),
    /// Number n of the settings of layer style slot s (`effects::SLOTS[s]`).
    Effect(u8, u8),
    ShapeFill,
    ShapeStroke,
    ShapeStrokeWidth,
    TextSize,
    TextColour,
    /// Trim paths of a shape's stroke: start, end (shares 0..1) and offset (turns).
    TrimStart,
    TrimEnd,
    TrimOffset,
    /// Where the dash pattern of a shape's stroke starts.
    DashOffset,
    /// A shape's repeater: number of copies, the step's move (x, y), turn and scale.
    RepeatCopies,
    RepeatOffset,
    RepeatRotation,
    RepeatScale,
    /// An animated mask's softening, growth and strength.
    MaskFeather,
    MaskExpansion,
    MaskOpacity,
    /// Setting f (`textanim::field`) of text animator i.
    TextAnim(u8, u8),
    /// Field f (`space3d::field`) of a 3D layer, camera or light.
    Space(u8),
    /// Where puppet pin `id` (`rig::PuppetPin::id`) is pulled to (layer pixels).
    PinPos(u16),
    /// The inverse-kinematics target of a bone (canvas pixels).
    IkTarget,
    /// The length of a bone.
    BoneLength,
}

/// The transform channels, in the order the panels list them.
pub const TRANSFORM_PROPS: [Prop; 5] = [
    Prop::Anchor,
    Prop::Position,
    Prop::Scale,
    Prop::Rotation,
    Prop::Skew,
];

impl Prop {
    /// Whether the property is one of the transform channels.
    pub fn is_transform(self) -> bool {
        TRANSFORM_PROPS.contains(&self)
    }

    /// How many numbers its value has.
    pub fn dims(self) -> usize {
        match self {
            Prop::Anchor | Prop::Position | Prop::Scale | Prop::RepeatOffset => 2,
            Prop::PinPos(_) | Prop::IkTarget => 2,
            Prop::ShapeFill | Prop::ShapeStroke | Prop::TextColour => 4,
            Prop::TextAnim(_, f) => crate::textanim::TextAnimator::dims(f).max(1),
            Prop::Space(f) => crate::space3d::field::dims(f),
            _ => 1,
        }
    }

    /// Whether the value is a point that may follow a curved path.
    pub fn spatial(self) -> bool {
        matches!(
            self,
            Prop::Position | Prop::Anchor | Prop::PinPos(_) | Prop::IkTarget
        )
    }

    /// On/off properties only hold (no in-between).
    pub fn hold_only(self) -> bool {
        self == Prop::Visible
    }

    /// Whether changing it needs the layer's pixels drawn again (shapes and text).
    pub fn needs_repaint(self) -> bool {
        matches!(
            self,
            Prop::ShapeFill
                | Prop::ShapeStroke
                | Prop::ShapeStrokeWidth
                | Prop::TextSize
                | Prop::TextColour
                | Prop::TrimStart
                | Prop::TrimEnd
                | Prop::TrimOffset
                | Prop::DashOffset
                | Prop::RepeatCopies
                | Prop::RepeatOffset
                | Prop::RepeatRotation
                | Prop::RepeatScale
                | Prop::TextAnim(..)
        )
    }

    /// Whether changing it needs the layer's mask drawn again (animated masks).
    pub fn needs_mask(self) -> bool {
        matches!(
            self,
            Prop::MaskFeather | Prop::MaskExpansion | Prop::MaskOpacity
        )
    }

    pub fn id(self) -> String {
        match self {
            Prop::Anchor => "anchor".into(),
            Prop::Position => "position".into(),
            Prop::Scale => "scale".into(),
            Prop::Rotation => "rotation".into(),
            Prop::Skew => "skew".into(),
            Prop::Opacity => "opacity".into(),
            Prop::FillOpacity => "fill_opacity".into(),
            Prop::Visible => "visible".into(),
            Prop::Filter(n) => format!("filter/{n}"),
            Prop::Adjust(n) => format!("adjust/{n}"),
            Prop::Effect(s, n) => format!(
                "effect/{}/{n}",
                crate::effects::SLOTS
                    .get(s as usize)
                    .map_or("?", |(k, _)| *k)
            ),
            Prop::ShapeFill => "shape/fill_colour".into(),
            Prop::ShapeStroke => "shape/stroke_colour".into(),
            Prop::ShapeStrokeWidth => "shape/stroke_width".into(),
            Prop::TextSize => "text/size".into(),
            Prop::TextColour => "text/colour".into(),
            Prop::TrimStart => "shape/trim_start".into(),
            Prop::TrimEnd => "shape/trim_end".into(),
            Prop::TrimOffset => "shape/trim_offset".into(),
            Prop::DashOffset => "shape/dash_offset".into(),
            Prop::RepeatCopies => "shape/repeat_copies".into(),
            Prop::RepeatOffset => "shape/repeat_offset".into(),
            Prop::RepeatRotation => "shape/repeat_rotation".into(),
            Prop::RepeatScale => "shape/repeat_scale".into(),
            Prop::MaskFeather => "mask/feather".into(),
            Prop::MaskExpansion => "mask/expansion".into(),
            Prop::MaskOpacity => "mask/opacity".into(),
            Prop::TextAnim(i, f) => format!(
                "text/animator/{i}/{}",
                crate::textanim::field::IDS
                    .get(f as usize)
                    .copied()
                    .unwrap_or("?")
            ),
            Prop::Space(f) => crate::space3d::field::IDS
                .get(f as usize)
                .copied()
                .unwrap_or("3d/?")
                .into(),
            Prop::PinPos(i) => format!("puppet/pin/{i}"),
            Prop::IkTarget => "bone/ik_target".into(),
            Prop::BoneLength => "bone/length".into(),
        }
    }

    pub fn parse(id: &str) -> Option<Prop> {
        let id = id.trim();
        let simple = match id {
            "anchor" | "anchor_point" => Some(Prop::Anchor),
            "position" => Some(Prop::Position),
            "scale" => Some(Prop::Scale),
            "rotation" => Some(Prop::Rotation),
            "skew" => Some(Prop::Skew),
            "opacity" => Some(Prop::Opacity),
            "fill_opacity" => Some(Prop::FillOpacity),
            "visible" => Some(Prop::Visible),
            "shape/fill_colour" | "shape/fill_color" => Some(Prop::ShapeFill),
            "shape/stroke_colour" | "shape/stroke_color" => Some(Prop::ShapeStroke),
            "shape/stroke_width" => Some(Prop::ShapeStrokeWidth),
            "text/size" => Some(Prop::TextSize),
            "text/colour" | "text/color" => Some(Prop::TextColour),
            "shape/trim_start" => Some(Prop::TrimStart),
            "shape/trim_end" => Some(Prop::TrimEnd),
            "shape/trim_offset" => Some(Prop::TrimOffset),
            "shape/dash_offset" => Some(Prop::DashOffset),
            "shape/repeat_copies" => Some(Prop::RepeatCopies),
            "shape/repeat_offset" => Some(Prop::RepeatOffset),
            "shape/repeat_rotation" => Some(Prop::RepeatRotation),
            "shape/repeat_scale" => Some(Prop::RepeatScale),
            "mask/feather" => Some(Prop::MaskFeather),
            "mask/expansion" => Some(Prop::MaskExpansion),
            "mask/opacity" => Some(Prop::MaskOpacity),
            "bone/ik_target" => Some(Prop::IkTarget),
            "bone/length" => Some(Prop::BoneLength),
            _ => None,
        };
        if simple.is_some() {
            return simple;
        }
        if let Some(f) = crate::space3d::field::IDS.iter().position(|x| *x == id) {
            return Some(Prop::Space(f as u8));
        }
        let mut parts = id.split('/');
        let head = parts.next()?;
        let num = |s: Option<&str>| s.and_then(|s| s.parse::<u8>().ok());
        match head {
            "puppet" => {
                if parts.next()? != "pin" {
                    return None;
                }
                let n = parts.next()?.parse::<u16>().ok()?;
                parts.next().is_none().then_some(Prop::PinPos(n))
            }
            "filter" => {
                let n = num(parts.next())?;
                parts.next().is_none().then_some(Prop::Filter(n))
            }
            "adjust" => {
                let n = num(parts.next())?;
                parts.next().is_none().then_some(Prop::Adjust(n))
            }
            "text" => {
                if parts.next()? != "animator" {
                    return None;
                }
                let i = num(parts.next())?;
                let f = parts.next()?;
                let f = crate::textanim::field::IDS.iter().position(|x| *x == f)? as u8;
                parts.next().is_none().then_some(Prop::TextAnim(i, f))
            }
            "effect" => {
                let slot = parts.next()?;
                let s = crate::effects::SLOTS.iter().position(|(k, _)| *k == slot)? as u8;
                let n = num(parts.next())?;
                parts.next().is_none().then_some(Prop::Effect(s, n))
            }
            _ => None,
        }
    }

    /// A name for people.
    pub fn label(self) -> String {
        match self {
            Prop::Anchor => "Anchor Point".into(),
            Prop::Position => "Position".into(),
            Prop::Scale => "Scale".into(),
            Prop::Rotation => "Rotation".into(),
            Prop::Skew => "Skew".into(),
            Prop::Opacity => "Opacity".into(),
            Prop::FillOpacity => "Fill Opacity".into(),
            Prop::Visible => "Visible".into(),
            Prop::Filter(n) => format!("Filter setting {}", n + 1),
            Prop::Adjust(n) => format!("Adjustment setting {}", n + 1),
            Prop::Effect(s, n) => format!(
                "{} {}",
                crate::effects::SLOTS
                    .get(s as usize)
                    .map_or("Effect", |(k, _)| *k)
                    .replace('_', " "),
                n + 1
            ),
            Prop::ShapeFill => "Fill Colour".into(),
            Prop::ShapeStroke => "Stroke Colour".into(),
            Prop::ShapeStrokeWidth => "Stroke Width".into(),
            Prop::TextSize => "Text Size".into(),
            Prop::TextColour => "Text Colour".into(),
            Prop::TrimStart => "Trim Start".into(),
            Prop::TrimEnd => "Trim End".into(),
            Prop::TrimOffset => "Trim Offset".into(),
            Prop::DashOffset => "Dash Offset".into(),
            Prop::RepeatCopies => "Copies".into(),
            Prop::RepeatOffset => "Copy Offset".into(),
            Prop::RepeatRotation => "Copy Rotation".into(),
            Prop::RepeatScale => "Copy Scale".into(),
            Prop::MaskFeather => "Mask Feather".into(),
            Prop::MaskExpansion => "Mask Expansion".into(),
            Prop::MaskOpacity => "Mask Opacity".into(),
            Prop::TextAnim(i, f) => {
                let names = [
                    "Start", "End", "Offset", "Position", "Scale", "Rotation", "Opacity", "Colour",
                    "Tracking", "Blur",
                ];
                format!(
                    "Animator {} {}",
                    i + 1,
                    names.get(f as usize).copied().unwrap_or("?")
                )
            }
            Prop::Space(f) => crate::space3d::field::LABELS
                .get(f as usize)
                .copied()
                .unwrap_or("3D")
                .into(),
            Prop::PinPos(i) => format!("Pin {}", u32::from(i) + 1),
            Prop::IkTarget => "IK Target".into(),
            Prop::BoneLength => "Bone Length".into(),
        }
    }

    /// The value made sensible for the property (ranges, on/off).
    pub fn clamp(self, mut v: Value) -> Value {
        match self {
            Prop::Opacity | Prop::FillOpacity => v[0] = v[0].clamp(0.0, 1.0),
            Prop::Visible => v[0] = if v[0] >= 0.5 { 1.0 } else { 0.0 },
            Prop::ShapeFill | Prop::ShapeStroke | Prop::TextColour => {
                for c in &mut v {
                    *c = c.clamp(0.0, 1.0);
                }
            }
            Prop::ShapeStrokeWidth => v[0] = v[0].clamp(0.0, 10_000.0),
            Prop::TextSize => v[0] = v[0].clamp(1.0, 5_000.0),
            Prop::TrimStart | Prop::TrimEnd | Prop::MaskOpacity => v[0] = v[0].clamp(0.0, 1.0),
            Prop::RepeatCopies => v[0] = v[0].clamp(1.0, crate::vector::MAX_REPEAT as f64),
            Prop::RepeatScale => v[0] = v[0].clamp(0.01, 10.0),
            Prop::MaskFeather => {
                v[0] = v[0].clamp(0.0, crate::maskshape::MAX_MASK_RADIUS as f64);
            }
            Prop::MaskExpansion => {
                let r = crate::maskshape::MAX_MASK_RADIUS as f64;
                v[0] = v[0].clamp(-r, r);
            }
            Prop::TextAnim(_, f) => {
                let mut a = crate::textanim::TextAnimator::default();
                a.set(f, v);
                v = a.get(f);
            }
            Prop::PinPos(_) | Prop::IkTarget => {
                for c in &mut v[..2] {
                    *c = if c.is_finite() {
                        c.clamp(-1e6, 1e6)
                    } else {
                        0.0
                    };
                }
            }
            Prop::BoneLength => {
                v[0] = if v[0].is_finite() {
                    v[0].clamp(0.0, crate::rig::MAX_BONE_LENGTH as f64)
                } else {
                    0.0
                };
            }
            _ => {}
        }
        v
    }
}

fn rgba(c: [u8; 4]) -> Value {
    c.map(|v| v as f64 / 255.0)
}

fn to_u8(v: &Value) -> [u8; 4] {
    let q = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(v[0]), q(v[1]), q(v[2]), q(v[3])]
}

/// Whether `prop` exists on layer `id` (the layer must be of the right kind and have that
/// setting). Transform channels exist for pixel layers, groups and smart objects.
pub fn applies(doc: &Document, id: LayerId, prop: Prop) -> bool {
    let Some(layer) = doc.layer(id) else {
        return false;
    };
    match prop {
        Prop::Anchor | Prop::Position | Prop::Scale | Prop::Rotation | Prop::Skew => !matches!(
            layer.kind,
            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill
        ),
        Prop::Opacity | Prop::Visible => true,
        Prop::FillOpacity => !matches!(layer.kind, LayerKind::Adjustment | LayerKind::LiveFilter),
        Prop::Filter(n) => doc
            .filter(id)
            .is_some_and(|f| (n as usize) < f.params().len()),
        Prop::Adjust(n) => doc
            .adjustment(id)
            .is_some_and(|a| (n as usize) < a.params().len()),
        Prop::Effect(s, n) => {
            effect_filter(doc, id, s).is_some_and(|f| (n as usize) < f.params().len())
        }
        Prop::ShapeFill => doc
            .vector(id)
            .is_some_and(|v| matches!(v.fill, Some(crate::vector::Paint::Solid(_)))),
        Prop::ShapeStroke => doc
            .vector(id)
            .and_then(|v| v.stroke.as_ref())
            .is_some_and(|s| matches!(s.paint, crate::vector::Paint::Solid(_))),
        Prop::ShapeStrokeWidth => doc.vector(id).is_some_and(|v| v.stroke.is_some()),
        Prop::TextSize | Prop::TextColour => doc.text(id).is_some(),
        Prop::TrimStart | Prop::TrimEnd | Prop::TrimOffset | Prop::DashOffset => {
            doc.vector(id).is_some_and(|v| v.stroke.is_some())
        }
        Prop::RepeatCopies | Prop::RepeatOffset | Prop::RepeatRotation | Prop::RepeatScale => {
            doc.vector(id).is_some_and(|v| v.repeater.is_some())
        }
        Prop::MaskFeather | Prop::MaskExpansion | Prop::MaskOpacity => layer.mask_shape.is_some(),
        Prop::TextAnim(i, f) => {
            f < crate::textanim::field::COUNT
                && doc
                    .text(id)
                    .is_some_and(|t| (i as usize) < t.animators.len())
        }
        Prop::Space(f) => layer.space.as_ref().is_some_and(|s| s.has(f)),
        Prop::PinPos(i) => layer
            .puppet
            .as_ref()
            .and_then(|p| p.pin(i))
            .is_some_and(|p| p.bone.is_none()),
        Prop::IkTarget => layer.bone.as_ref().is_some_and(|b| b.ik.is_some()),
        Prop::BoneLength => layer.bone.is_some(),
    }
}

fn effect_filter(doc: &Document, id: LayerId, slot: u8) -> Option<crate::filter::Filter> {
    let (key, _) = crate::effects::SLOTS.get(slot as usize)?;
    doc.layer(id)?.effects.as_ref()?.slot(key)
}

/// The value a (non-transform) property has in the document now. Transform channels are read
/// through `xform::current_parts`.
pub fn read(doc: &Document, id: LayerId, prop: Prop) -> Option<Value> {
    let layer = doc.layer(id)?;
    let one = |x: f64| Some([x, 0.0, 0.0, 0.0]);
    match prop {
        Prop::Opacity => one(layer.opacity as f64),
        Prop::FillOpacity => one(layer.fill_opacity as f64),
        Prop::Visible => one(if layer.visible { 1.0 } else { 0.0 }),
        Prop::Filter(n) => doc
            .filter(id)?
            .params()
            .get(n as usize)
            .and_then(|&v| one(v as f64)),
        Prop::Adjust(n) => doc
            .adjustment(id)?
            .params()
            .get(n as usize)
            .and_then(|&v| one(v as f64)),
        Prop::Effect(s, n) => effect_filter(doc, id, s)?
            .params()
            .get(n as usize)
            .and_then(|&v| one(v as f64)),
        Prop::ShapeFill => match doc.vector(id)?.fill {
            Some(crate::vector::Paint::Solid(c)) => Some(rgba(c)),
            _ => None,
        },
        Prop::ShapeStroke => match doc.vector(id)?.stroke.as_ref()?.paint {
            crate::vector::Paint::Solid(c) => Some(rgba(c)),
            _ => None,
        },
        Prop::ShapeStrokeWidth => one(doc.vector(id)?.stroke.as_ref()?.width as f64),
        Prop::TextSize => one(doc.text(id)?.size as f64),
        Prop::TextColour => Some(rgba(doc.text(id)?.color)),
        Prop::TrimStart | Prop::TrimEnd | Prop::TrimOffset => {
            let t = doc
                .vector(id)?
                .stroke
                .as_ref()?
                .opts
                .trim
                .unwrap_or_default();
            one(match prop {
                Prop::TrimStart => t.start,
                Prop::TrimEnd => t.end,
                _ => t.offset,
            } as f64)
        }
        Prop::DashOffset => one(doc.vector(id)?.stroke.as_ref()?.opts.dash_offset as f64),
        Prop::RepeatCopies | Prop::RepeatOffset | Prop::RepeatRotation | Prop::RepeatScale => {
            let r = doc.vector(id)?.repeater?;
            match prop {
                Prop::RepeatCopies => one(r.copies as f64),
                Prop::RepeatOffset => Some([r.offset.0 as f64, r.offset.1 as f64, 0.0, 0.0]),
                Prop::RepeatRotation => one(r.rotation as f64),
                _ => one(r.scale as f64),
            }
        }
        Prop::MaskFeather | Prop::MaskExpansion | Prop::MaskOpacity => {
            let m = layer.mask_shape.as_ref()?;
            one(match prop {
                Prop::MaskFeather => m.feather,
                Prop::MaskExpansion => m.expansion,
                _ => m.opacity,
            } as f64)
        }
        Prop::TextAnim(i, f) => Some(doc.text(id)?.animators.get(i as usize)?.get(f)),
        Prop::Space(f) => layer.space.as_ref()?.get(f),
        Prop::PinPos(i) => {
            let p = layer.puppet.as_ref()?.pin(i)?.pos;
            Some([p[0] as f64, p[1] as f64, 0.0, 0.0])
        }
        Prop::IkTarget => {
            let t = layer.bone.as_ref()?.ik?.target;
            Some([t[0] as f64, t[1] as f64, 0.0, 0.0])
        }
        Prop::BoneLength => one(layer.bone.as_ref()?.length as f64),
        _ => None,
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * (1.0 + a.abs().max(b.abs()))
}

/// Writes a (non-transform) property; returns true when the document changed. Nothing is
/// written when the value is already there (no revision bump, so caches stay).
pub fn write(doc: &mut Document, id: LayerId, prop: Prop, v: Value) -> bool {
    let v = prop.clamp(v);
    let Some(old) = read(doc, id, prop) else {
        return false;
    };
    if (0..prop.dims()).all(|i| close(old[i], v[i])) {
        return false;
    }
    match prop {
        Prop::Opacity | Prop::FillOpacity | Prop::Visible => {
            let Some(layer) = doc.layer_mut(id) else {
                return false;
            };
            match prop {
                Prop::Opacity => layer.opacity = v[0] as f32,
                Prop::FillOpacity => layer.fill_opacity = v[0] as f32,
                _ => layer.visible = v[0] >= 0.5,
            }
            true
        }
        Prop::Filter(n) => {
            let Some(f) = doc.filter(id) else {
                return false;
            };
            let mut p = f.params();
            p[n as usize] = v[0] as f32;
            match crate::filter::Filter::from_params(f.kind(), &p) {
                Some(nf) => doc.set_filter(id, nf).is_ok(),
                None => false,
            }
        }
        Prop::Adjust(n) => {
            let Some(a) = doc.adjustment(id) else {
                return false;
            };
            let mut p = a.params();
            p[n as usize] = v[0] as f32;
            match crate::adjust::Adjustment::from_params(a.kind(), &p) {
                Some(na) => doc.set_adjustment(id, na).is_ok(),
                None => false,
            }
        }
        Prop::Effect(s, n) => {
            let Some(f) = effect_filter(doc, id, s) else {
                return false;
            };
            let mut p = f.params();
            p[n as usize] = v[0] as f32;
            let Some(nf) = crate::filter::Filter::from_params(f.kind(), &p) else {
                return false;
            };
            let key = crate::effects::SLOTS[s as usize].0;
            let Some(layer) = doc.layer_mut(id) else {
                return false;
            };
            layer
                .effects
                .as_mut()
                .is_some_and(|e| e.set_slot(key, Some(nf)))
        }
        Prop::ShapeFill | Prop::ShapeStroke | Prop::ShapeStrokeWidth => {
            let Some(mut data) = doc.vector(id).cloned() else {
                return false;
            };
            match prop {
                Prop::ShapeFill => data.fill = Some(crate::vector::Paint::Solid(to_u8(&v))),
                Prop::ShapeStroke => {
                    if let Some(s) = data.stroke.as_mut() {
                        s.paint = crate::vector::Paint::Solid(to_u8(&v));
                    }
                }
                _ => {
                    if let Some(s) = data.stroke.as_mut() {
                        s.width = v[0] as f32;
                    }
                }
            }
            doc.replace_vector(id, Some(data)).is_ok()
        }
        Prop::TextSize | Prop::TextColour => {
            let Some((frame, mut text)) = doc.text_part(id).map(|p| (p.0, p.1)) else {
                return false;
            };
            if prop == Prop::TextSize {
                text.size = v[0] as f32;
            } else {
                text.color = to_u8(&v);
            }
            doc.put_text_part(id, Some((frame, text))).is_ok()
        }
        Prop::TrimStart | Prop::TrimEnd | Prop::TrimOffset | Prop::DashOffset => {
            let Some(mut data) = doc.vector(id).cloned() else {
                return false;
            };
            let Some(s) = data.stroke.as_mut() else {
                return false;
            };
            if prop == Prop::DashOffset {
                s.opts.dash_offset = v[0] as f32;
            } else {
                let mut t = s.opts.trim.unwrap_or_default();
                match prop {
                    Prop::TrimStart => t.start = v[0] as f32,
                    Prop::TrimEnd => t.end = v[0] as f32,
                    _ => t.offset = v[0] as f32,
                }
                let t = t.cleaned();
                s.opts.trim = (!t.is_full()).then_some(t);
            }
            doc.replace_vector(id, Some(data)).is_ok()
        }
        Prop::RepeatCopies | Prop::RepeatOffset | Prop::RepeatRotation | Prop::RepeatScale => {
            let Some(mut data) = doc.vector(id).cloned() else {
                return false;
            };
            let Some(r) = data.repeater.as_mut() else {
                return false;
            };
            match prop {
                Prop::RepeatCopies => r.copies = v[0] as f32,
                Prop::RepeatOffset => r.offset = (v[0] as f32, v[1] as f32),
                Prop::RepeatRotation => r.rotation = v[0] as f32,
                _ => r.scale = v[0] as f32,
            }
            *r = r.cleaned();
            doc.replace_vector(id, Some(data)).is_ok()
        }
        Prop::MaskFeather | Prop::MaskExpansion | Prop::MaskOpacity => {
            let Some(m) = doc.layer_mut(id).and_then(|l| l.mask_shape.as_mut()) else {
                return false;
            };
            match prop {
                Prop::MaskFeather => m.feather = v[0] as f32,
                Prop::MaskExpansion => m.expansion = v[0] as f32,
                _ => m.opacity = v[0] as f32,
            }
            true
        }
        Prop::TextAnim(i, f) => {
            let Some((frame, mut text)) = doc.text_part(id).map(|p| (p.0, p.1)) else {
                return false;
            };
            let Some(a) = text.animators.get_mut(i as usize) else {
                return false;
            };
            a.set(f, v);
            doc.put_text_part(id, Some((frame, text))).is_ok()
        }
        Prop::Space(f) => doc
            .layer_mut(id)
            .and_then(|l| l.space.as_mut())
            .is_some_and(|s| s.set(f, v)),
        Prop::PinPos(i) => {
            let Some(p) = doc.layer_mut(id).and_then(|l| l.puppet.as_mut()) else {
                return false;
            };
            match std::sync::Arc::make_mut(p).pin_mut(i) {
                Some(pin) => {
                    pin.pos = [v[0] as f32, v[1] as f32];
                    true
                }
                None => false,
            }
        }
        Prop::IkTarget => doc
            .layer_mut(id)
            .and_then(|l| l.bone.as_mut())
            .and_then(|b| b.ik.as_mut())
            .map(|ik| ik.target = [v[0] as f32, v[1] as f32])
            .is_some(),
        Prop::BoneLength => doc
            .layer_mut(id)
            .and_then(|l| l.bone.as_mut())
            .map(|b| b.length = v[0] as f32)
            .is_some(),
        _ => false,
    }
}
