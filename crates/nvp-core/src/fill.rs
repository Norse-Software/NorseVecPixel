//! Fill layers: a layer whose picture is made by a rule instead of pixels, over the whole canvas:
//! a solid colour, a gradient with several stops, or a pattern (a built-in one or a small
//! picture from the pattern library). Masks, opacity, blend modes and clipping work on them as
//! on any layer. The renderers make the picture from these settings (`nvp-raster::fill`, the
//! GPU in `filter.wgsl`), so it is razor sharp at any zoom and costs no memory.

use std::sync::Arc;

use crate::pixels::srgb_decode;
use crate::{Command, DocError, Document, LayerId, LayerKind, Removed};

/// Most colour stops in one gradient.
pub const MAX_STOPS: usize = 8;
/// Longest side of a pattern picture.
pub const MAX_PATTERN_SIDE: u32 = 1024;

/// One colour of a gradient: a place on the line (0..=1), a displayed (sRGB) colour and alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub pos: f32,
    pub color: [f32; 3],
    pub alpha: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientShape {
    /// Along a line at `angle`.
    Linear,
    /// Out from the centre.
    Radial,
    /// Along a line, mirrored about the centre.
    Reflected,
    /// Out from the centre in a diamond.
    Diamond,
    /// Round the centre like a colour wheel (conic): the gradient runs once through the full
    /// turn, starting at `angle`. `scale` has no effect.
    Angle,
    /// Smooth value noise (`seed`, `roughness`): the position on the gradient is the noise value,
    /// so the colours form clouds. `scale` sets the size of the features, `angle` turns the
    /// noise and the centre moves it.
    Noise,
}

impl GradientShape {
    pub const ALL: [GradientShape; 6] = [
        GradientShape::Linear,
        GradientShape::Radial,
        GradientShape::Reflected,
        GradientShape::Diamond,
        GradientShape::Angle,
        GradientShape::Noise,
    ];

    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn label(self) -> &'static str {
        match self {
            GradientShape::Linear => "Linear",
            GradientShape::Radial => "Radial",
            GradientShape::Reflected => "Reflected",
            GradientShape::Diamond => "Diamond",
            GradientShape::Angle => "Angle",
            GradientShape::Noise => "Noise",
        }
    }

    pub fn from_index(i: u32) -> Self {
        Self::ALL.get(i as usize).copied().unwrap_or(Self::Linear)
    }
}

/// A small picture that repeats: sRGB, straight alpha, 8 bits.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternImage {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

impl PatternImage {
    /// A picture of `width` x `height` pixels, or `None` when the size and data do not fit.
    pub fn new(name: impl Into<String>, width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let ok = (1..=MAX_PATTERN_SIDE).contains(&width)
            && (1..=MAX_PATTERN_SIDE).contains(&height)
            && rgba.len() == width as usize * height as usize * 4;
        ok.then(|| Self {
            name: clean_name(&name.into()),
            width,
            height,
            rgba: Arc::new(rgba),
        })
    }
}

fn clean_name(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Where a pattern's picture comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum PatternSource {
    /// A procedural pattern (0 stripes, 1 checks, 2 dots, 3 grid) between two displayed colours.
    Builtin {
        kind: u32,
        a: [f32; 3],
        b: [f32; 3],
    },
    Image(PatternImage),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FillData {
    /// One colour (sRGB) with an alpha.
    Solid { color: [f32; 3], alpha: f32 },
    Gradient {
        shape: GradientShape,
        /// Degrees; 0 = left to right, 90 = top to bottom.
        angle: f32,
        /// How far the gradient reaches, in percent of the default (10..=1000).
        scale: f32,
        /// The centre as fractions of the canvas (0..=1 each).
        center: [f32; 2],
        reverse: bool,
        stops: Vec<Stop>,
        /// `Noise` only: the random seed (0..=`MAX_SEED`).
        seed: u32,
        /// `Noise` only: how much the finer layers of noise count, 0 (smooth blobs) to 1.
        roughness: f32,
    },
    Pattern {
        source: PatternSource,
        /// A built-in pattern: the length of one repeat in pixels (2..=200). A picture: the
        /// factor it is enlarged by (0.05..=16).
        scale: f32,
        angle: f32,
        /// Moves the pattern (pixels).
        offset: [f32; 2],
    },
}

fn num(v: f32, lo: f32, hi: f32, d: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { d }
}

fn colour(c: [f32; 3], d: [f32; 3]) -> [f32; 3] {
    [
        num(c[0], 0.0, 1.0, d[0]),
        num(c[1], 0.0, 1.0, d[1]),
        num(c[2], 0.0, 1.0, d[2]),
    ]
}

impl FillData {
    pub fn solid(color: [f32; 3]) -> Self {
        FillData::Solid { color, alpha: 1.0 }
    }

    /// A two-stop gradient from `a` to `b`.
    pub fn gradient(a: [f32; 3], b: [f32; 3]) -> Self {
        FillData::Gradient {
            shape: GradientShape::Linear,
            angle: 90.0,
            scale: 100.0,
            center: [0.5, 0.5],
            reverse: false,
            stops: vec![
                Stop {
                    pos: 0.0,
                    color: a,
                    alpha: 1.0,
                },
                Stop {
                    pos: 1.0,
                    color: b,
                    alpha: 1.0,
                },
            ],
            seed: 1,
            roughness: 0.5,
        }
    }

    pub fn pattern(kind: u32, a: [f32; 3], b: [f32; 3]) -> Self {
        FillData::Pattern {
            source: PatternSource::Builtin { kind, a, b },
            scale: 16.0,
            angle: 0.0,
            offset: [0.0; 2],
        }
    }

    pub fn image_pattern(image: PatternImage) -> Self {
        FillData::Pattern {
            source: PatternSource::Image(image),
            scale: 1.0,
            angle: 0.0,
            offset: [0.0; 2],
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            FillData::Solid { .. } => "Solid Colour",
            FillData::Gradient { .. } => "Gradient",
            FillData::Pattern { .. } => "Pattern",
        }
    }

    /// The numbers brought into range, the stops sorted and limited, and a picture whose
    /// data does not fit replaced by a plain pattern: odd files cannot make something the
    /// renderers cannot handle.
    pub fn sanitized(self) -> Self {
        match self {
            FillData::Solid { color, alpha } => FillData::Solid {
                color: colour(color, [0.5; 3]),
                alpha: num(alpha, 0.0, 1.0, 1.0),
            },
            FillData::Gradient {
                shape,
                angle,
                scale,
                center,
                reverse,
                mut stops,
                seed,
                roughness,
            } => {
                stops.truncate(MAX_STOPS);
                for s in &mut stops {
                    s.pos = num(s.pos, 0.0, 1.0, 0.0);
                    s.color = colour(s.color, [0.5; 3]);
                    s.alpha = num(s.alpha, 0.0, 1.0, 1.0);
                }
                stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
                if stops.len() < 2 {
                    let c = stops.first().map_or([0.5; 3], |s| s.color);
                    stops = vec![
                        Stop {
                            pos: 0.0,
                            color: c,
                            alpha: 1.0,
                        },
                        Stop {
                            pos: 1.0,
                            color: c,
                            alpha: 1.0,
                        },
                    ];
                }
                FillData::Gradient {
                    shape,
                    angle: num(angle, -360.0, 360.0, 90.0),
                    scale: num(scale, 10.0, 1000.0, 100.0),
                    center: [num(center[0], 0.0, 1.0, 0.5), num(center[1], 0.0, 1.0, 0.5)],
                    reverse,
                    stops,
                    seed: seed.min(crate::filter::MAX_SEED),
                    roughness: num(roughness, 0.0, 1.0, 0.5),
                }
            }
            FillData::Pattern {
                source,
                scale,
                angle,
                offset,
            } => {
                let source = match source {
                    PatternSource::Builtin { kind, a, b } => PatternSource::Builtin {
                        kind: kind.min(3),
                        a: colour(a, [0.0; 3]),
                        b: colour(b, [1.0; 3]),
                    },
                    PatternSource::Image(img) => {
                        match PatternImage::new(
                            img.name.clone(),
                            img.width,
                            img.height,
                            (*img.rgba).clone(),
                        ) {
                            Some(ok) => PatternSource::Image(ok),
                            None => PatternSource::Builtin {
                                kind: 1,
                                a: [0.8; 3],
                                b: [1.0; 3],
                            },
                        }
                    }
                };
                let scale = match source {
                    PatternSource::Builtin { .. } => num(scale, 2.0, 200.0, 16.0),
                    PatternSource::Image(_) => num(scale, 0.05, 16.0, 1.0),
                };
                FillData::Pattern {
                    source,
                    scale,
                    angle: num(angle, -360.0, 360.0, 0.0),
                    offset: [
                        num(offset[0], -1e5, 1e5, 0.0),
                        num(offset[1], -1e5, 1e5, 0.0),
                    ],
                }
            }
        }
    }
}

/// The colour of a gradient at `t` (0..=1) as linear light with straight alpha. Colours are
/// mixed as displayed, like most editors do. The GPU does the same sums (`filter.wgsl`).
pub fn gradient_at(stops: &[Stop], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    let last = stops.len() - 1;
    let (c, a) = if t <= stops[0].pos {
        (stops[0].color, stops[0].alpha)
    } else if t >= stops[last].pos {
        (stops[last].color, stops[last].alpha)
    } else {
        let mut i = 0;
        while i + 1 < last && t >= stops[i + 1].pos {
            i += 1;
        }
        let (s0, s1) = (&stops[i], &stops[i + 1]);
        let f = (t - s0.pos) / (s1.pos - s0.pos).max(1e-6);
        (
            std::array::from_fn(|k| s0.color[k] + (s1.color[k] - s0.color[k]) * f),
            s0.alpha + (s1.alpha - s0.alpha) * f,
        )
    };
    [srgb_decode(c[0]), srgb_decode(c[1]), srgb_decode(c[2]), a]
}

/// Distance from the centre to where a gradient (or a noise cell) ends, for `shape` at `k`
/// (scale / 100) on a canvas of `size`, along the direction (`cos`, `sin`).
pub fn gradient_reach(
    shape: GradientShape,
    k: f32,
    (w, h): (f32, f32),
    (cos, sin): (f32, f32),
) -> f32 {
    match shape {
        GradientShape::Linear | GradientShape::Reflected => {
            (cos.abs() * w + sin.abs() * h) / 2.0 * k
        }
        GradientShape::Radial => w.hypot(h) / 2.0 * k,
        GradientShape::Diamond => (w + h) / 2.0 * k,
        // The conic gradient has no length; a handle sits a fixed way out to show its start.
        GradientShape::Angle => 0.25 * w.min(h),
        GradientShape::Noise => (0.25 * w.min(h) * k).max(2.0),
    }
}

/// The two points that describe a gradient on a canvas of `size` (canvas pixels): for a linear
/// gradient where it starts and where it ends; for the others the centre and the end of its
/// reach along the angle. `None` for fills that are not gradients.
pub fn gradient_handles(fill: &FillData, size: (f32, f32)) -> Option<[(f32, f32); 2]> {
    let FillData::Gradient {
        shape,
        angle,
        scale,
        center,
        ..
    } = fill
    else {
        return None;
    };
    let (sin, cos) = angle.to_radians().sin_cos();
    let c = (center[0] * size.0, center[1] * size.1);
    let len = gradient_reach(*shape, scale / 100.0, size, (cos, sin));
    let end = (c.0 + cos * len, c.1 + sin * len);
    Some(match shape {
        GradientShape::Linear => [(c.0 - cos * len, c.1 - sin * len), end],
        _ => [c, end],
    })
}

/// The stops as the flat list of numbers the GPU reads: the count, then position, red, green,
/// blue, alpha for each stop.
pub fn stop_floats(stops: &[Stop]) -> Vec<f32> {
    let mut out = vec![stops.len() as f32];
    for s in stops {
        out.extend([s.pos, s.color[0], s.color[1], s.color[2], s.alpha]);
    }
    out
}

impl Document {
    /// What a fill layer fills with.
    pub fn fill(&self, id: LayerId) -> Option<&FillData> {
        self.fills.get(&id)
    }

    /// Changes what a fill layer fills with; returns the old setting.
    pub fn set_fill(&mut self, id: LayerId, fill: FillData) -> Result<FillData, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Fill {
            return Err(DocError::Invalid("not a fill layer".into()));
        }
        self.revision += 1;
        Ok(self
            .fills
            .insert(id, fill.sanitized())
            .unwrap_or_else(|| FillData::solid([0.5; 3])))
    }

    /// Adds a fill layer on top of `parent` (or at root level).
    pub fn add_fill_layer(
        &mut self,
        parent: Option<LayerId>,
        name: impl Into<String>,
        fill: FillData,
    ) -> Result<LayerId, DocError> {
        let id = self.add_layer(parent, name, LayerKind::Fill)?;
        self.fills.insert(id, fill.sanitized());
        Ok(id)
    }
}

/// Adds a fill layer.
pub struct AddFillLayer {
    parent: Option<LayerId>,
    name: String,
    fill: FillData,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddFillLayer {
    pub fn new(parent: Option<LayerId>, name: impl Into<String>, fill: FillData) -> Self {
        Self {
            parent,
            name: name.into(),
            fill,
            id: None,
            stash: None,
        }
    }

    /// The new layer, once the command has run.
    pub fn result(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for AddFillLayer {
    fn label(&self) -> &str {
        "New fill layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        match self.stash.take() {
            Some(removed) => doc.restore(removed),
            None => {
                self.id =
                    Some(doc.add_fill_layer(self.parent, self.name.clone(), self.fill.clone())?);
                Ok(())
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self
            .id
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Changes what a fill layer fills with.
pub struct SetFill {
    layer: LayerId,
    new: FillData,
    old: Option<FillData>,
}

impl SetFill {
    pub fn new(layer: LayerId, fill: FillData) -> Self {
        Self {
            layer,
            new: fill,
            old: None,
        }
    }
}

impl Command for SetFill {
    fn label(&self) -> &str {
        "Change fill"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_fill(self.layer, self.new.clone())?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        doc.set_fill(self.layer, old)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    #[test]
    fn gradients_mix_stops_as_displayed() {
        let stops = [
            Stop {
                pos: 0.0,
                color: [0.0; 3],
                alpha: 1.0,
            },
            Stop {
                pos: 0.5,
                color: [1.0, 0.0, 0.0],
                alpha: 0.5,
            },
            Stop {
                pos: 1.0,
                color: [1.0; 3],
                alpha: 1.0,
            },
        ];
        assert_eq!(gradient_at(&stops, -1.0), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(gradient_at(&stops, 2.0), [1.0, 1.0, 1.0, 1.0]);
        let mid = gradient_at(&stops, 0.5);
        assert_eq!((mid[0], mid[1], mid[3]), (1.0, 0.0, 0.5));
        // Halfway between black and red is half red as displayed, not as light.
        let q = gradient_at(&stops, 0.25);
        assert!((q[0] - srgb_decode(0.5)).abs() < 1e-6 && (q[3] - 0.75).abs() < 1e-6);
        assert_eq!(stop_floats(&stops).len(), 1 + 5 * 3);
    }

    #[test]
    fn hostile_fills_are_made_safe() {
        let f = FillData::Gradient {
            shape: GradientShape::Radial,
            angle: f32::NAN,
            scale: 1e9,
            center: [5.0, -3.0],
            reverse: false,
            seed: u32::MAX,
            roughness: f32::NAN,
            stops: (0..20)
                .map(|i| Stop {
                    pos: 1.0 - i as f32 / 10.0,
                    color: [9.0, f32::NAN, -1.0],
                    alpha: 7.0,
                })
                .collect(),
        }
        .sanitized();
        let FillData::Gradient {
            stops,
            scale,
            center,
            ..
        } = f
        else {
            panic!("still a gradient");
        };
        assert_eq!(stops.len(), MAX_STOPS);
        assert!(stops.windows(2).all(|w| w[0].pos <= w[1].pos));
        assert!(scale <= 1000.0 && center == [1.0, 0.0]);
        // A single stop becomes a flat two-stop gradient.
        let one = FillData::Gradient {
            shape: GradientShape::Linear,
            angle: 0.0,
            scale: 100.0,
            center: [0.5; 2],
            reverse: false,
            seed: 1,
            roughness: 0.5,
            stops: vec![Stop {
                pos: 0.3,
                color: [1.0, 0.0, 0.0],
                alpha: 1.0,
            }],
        }
        .sanitized();
        assert!(matches!(one, FillData::Gradient { ref stops, .. } if stops.len() == 2));
        // A picture whose data is too short is replaced.
        let bad = FillData::Pattern {
            source: PatternSource::Image(PatternImage {
                name: "x".into(),
                width: 4,
                height: 4,
                rgba: Arc::new(vec![0; 10]),
            }),
            scale: 1.0,
            angle: 0.0,
            offset: [0.0; 2],
        }
        .sanitized();
        assert!(matches!(
            bad,
            FillData::Pattern {
                source: PatternSource::Builtin { .. },
                ..
            }
        ));
        assert!(PatternImage::new("ok", 2, 2, vec![0; 16]).is_some());
        assert!(PatternImage::new("big", 5000, 1, vec![0; 20000]).is_none());
    }

    #[test]
    fn fill_layers_are_added_edited_removed_and_undone() {
        let mut doc = Document::new(30, 20, 72.0);
        let mut h = History::new();
        let mut add = AddFillLayer::new(None, "Colour", FillData::solid([1.0, 0.0, 0.0]));
        add.apply(&mut doc).unwrap();
        let id = add.result().unwrap();
        h.record(Box::new(add));
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Fill);
        assert!(matches!(doc.fill(id), Some(FillData::Solid { .. })));
        h.execute(
            Box::new(SetFill::new(id, FillData::gradient([0.0; 3], [1.0; 3]))),
            &mut doc,
        )
        .unwrap();
        assert!(matches!(doc.fill(id), Some(FillData::Gradient { .. })));
        h.undo(&mut doc).unwrap();
        assert!(matches!(doc.fill(id), Some(FillData::Solid { .. })));
        h.undo(&mut doc).unwrap();
        assert!(doc.layer(id).is_none());
        h.redo(&mut doc).unwrap();
        assert!(doc.fill(id).is_some(), "redo brings the fill back");
        // Other layer kinds refuse a fill.
        let px = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        assert!(doc.set_fill(px, FillData::solid([0.0; 3])).is_err());
    }
}
