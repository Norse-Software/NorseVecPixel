//! The extra parts of brush engine v2 that change how much paint a dab lays: a paper texture,
//! a second ("dual") tip, and wet edges. All are functions of the dab's coverage, the pixel's
//! place on the canvas and per-stroke state, so a stroke replays identically and tiles never
//! show seams. Own design; see docs/PROVENANCE.md.
//!
//! * TEXTURE: a greyscale tile picture repeated over the canvas (anchored to the image's own
//!   pixel grid, so strokes painted at different times line up). Its value `t` (0..1, 1 = paint
//!   passes) changes the coverage `a` with a depth `d`:
//!   - multiply: `a * (1 - d (1 - t))`
//!   - subtract: `max(0, a - d (1 - t))`
//!   - height:   the texture is a relief and stronger coverage reaches deeper into it:
//!     `lerp(a, a * clamp(4 (t + a - 1) + 0.5), d)`
//!
//!   With "texture each dab" the change is made per dab (overlapping dabs fill in the grain);
//!   otherwise once for the whole stroke on the stroke buffer.
//! * DUAL BRUSH: a second tip stamped along the same path with its own size, spacing and scatter;
//!   its coverage `u` (the union of the second tip's dabs) is combined with the main dab's:
//!   multiply `a u`, subtract `a (1 - u)`, overlay (`2 a u` below a half, `1 - 2 (1-a)(1-u)` above).
//! * WET EDGES: the stroke's accumulated coverage `S` (0..1) is remapped so the middle of the
//!   stroke is thinner and the rim denser, like watercolour drying at its edges:
//!   `g(S) = min(1, S (1 + k)) * (1 - 0.6 k S^4)`, `k` = strength (0 = unchanged).

use std::collections::HashMap;
use std::sync::Arc;

use nvp_core::{TILE_SIZE, TileKey};

use crate::brush::{Brush, Tip};

/// Largest texture picture side.
pub const MAX_TEXTURE_SIDE: u32 = 1024;

/// A greyscale picture repeated as a brush texture: 255 = paint passes, 0 = blocked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TexturePattern {
    pub name: String,
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl TexturePattern {
    /// `data` is `width * height` values. `None` when the size is wrong or too big.
    pub fn new(name: impl Into<String>, width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        ((1..=MAX_TEXTURE_SIDE).contains(&width)
            && (1..=MAX_TEXTURE_SIDE).contains(&height)
            && data.len() == (width as usize) * (height as usize))
            .then(|| Self {
                name: name.into(),
                width,
                height,
                data,
            })
    }

    /// From an RGBA8 (straight alpha) picture: brightness, transparent parts count as white.
    pub fn from_rgba(
        name: impl Into<String>,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Option<Self> {
        if rgba.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        let data = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                let l = (u32::from(p[0]) * 2126 + u32::from(p[1]) * 7152 + u32::from(p[2]) * 722)
                    / 10_000;
                let a = u32::from(p[3]);
                ((l.min(255) * a + 255 * (255 - a)) / 255) as u8
            })
            .collect();
        Self::new(name, width, height, data)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Bilinear value 0..=1 at picture position (u, v), repeating in both directions.
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        let (w, h) = (self.width as f32, self.height as f32);
        let fx = (u - 0.5).rem_euclid(w);
        let fy = (v - 0.5).rem_euclid(h);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as u32 % self.width, y0 as u32 % self.height);
        let (x1, y1) = ((x0 + 1) % self.width, (y0 + 1) % self.height);
        let at = |x: u32, y: u32| f32::from(self.data[(y * self.width + x) as usize]);
        let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
        let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
        (top * (1.0 - ty) + bottom * ty) / 255.0
    }
}

/// How a texture changes the coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextureMode {
    #[default]
    Multiply,
    Subtract,
    Height,
}

impl TextureMode {
    pub const ALL: [TextureMode; 3] = [
        TextureMode::Multiply,
        TextureMode::Subtract,
        TextureMode::Height,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TextureMode::Multiply => "Multiply",
            TextureMode::Subtract => "Subtract",
            TextureMode::Height => "Height",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            TextureMode::Multiply => "multiply",
            TextureMode::Subtract => "subtract",
            TextureMode::Height => "height",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == s)
    }
}

/// A brush texture and how it is applied.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushTexture {
    pub pattern: Arc<TexturePattern>,
    pub mode: TextureMode,
    /// 0..=1; 0 changes nothing.
    pub depth: f32,
    /// One texture pixel covers this many image pixels, 0.1..=10.
    pub scale: f32,
    /// Turn of the texture in degrees.
    pub rotation: f32,
    pub invert: bool,
    /// Apply to every dab (true) or once to the whole stroke (false).
    pub each_dab: bool,
}

impl BrushTexture {
    pub fn new(pattern: Arc<TexturePattern>) -> Self {
        Self {
            pattern,
            mode: TextureMode::Multiply,
            depth: 0.6,
            scale: 1.0,
            rotation: 0.0,
            invert: false,
            each_dab: true,
        }
    }

    pub fn sanitized(mut self) -> Self {
        let tame =
            |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.depth = tame(self.depth, 0.0, 1.0, 0.0);
        self.scale = tame(self.scale, 0.1, 10.0, 1.0);
        self.rotation = tame(self.rotation, -360.0, 360.0, 0.0);
        self
    }

    /// Whether it changes anything at all.
    pub fn active(&self) -> bool {
        self.depth > 0.0
    }

    /// A ready-to-sample form (the turn worked out once).
    pub(crate) fn sampler(&self) -> TexSampler<'_> {
        let s = self.clone().sanitized();
        let (sin, cos) = (-s.rotation).to_radians().sin_cos();
        TexSampler {
            pattern: &self.pattern,
            mode: s.mode,
            depth: s.depth,
            inv_scale: 1.0 / s.scale,
            sin,
            cos,
            invert: s.invert,
        }
    }
}

pub(crate) struct TexSampler<'a> {
    pattern: &'a TexturePattern,
    mode: TextureMode,
    depth: f32,
    inv_scale: f32,
    sin: f32,
    cos: f32,
    invert: bool,
}

impl TexSampler<'_> {
    /// The texture value at the centre of image pixel (x, y).
    pub(crate) fn value(&self, x: f32, y: f32) -> f32 {
        let (px, py) = (x + 0.5, y + 0.5);
        let u = (px * self.cos - py * self.sin) * self.inv_scale;
        let v = (px * self.sin + py * self.cos) * self.inv_scale;
        let t = self.pattern.sample(u, v);
        if self.invert { 1.0 - t } else { t }
    }

    pub(crate) fn apply(&self, a: f32, x: f32, y: f32) -> f32 {
        texture_apply(self.mode, self.depth, a, self.value(x, y))
    }
}

/// The texture formula: coverage `a`, texture value `t`, depth `d` (all 0..1).
pub fn texture_apply(mode: TextureMode, d: f32, a: f32, t: f32) -> f32 {
    if d <= 0.0 || a <= 0.0 {
        return a.max(0.0);
    }
    let out = match mode {
        TextureMode::Multiply => a * (1.0 - d * (1.0 - t)),
        TextureMode::Subtract => (a - d * (1.0 - t)).max(0.0),
        TextureMode::Height => {
            let h = a * ((t + a - 1.0) * 4.0 + 0.5).clamp(0.0, 1.0);
            a + (h - a) * d
        }
    };
    out.clamp(0.0, 1.0)
}

/// The wet-edge remap of a stroke's accumulated coverage.
pub fn wet_edge(s: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return s;
    }
    let k = k.min(1.0);
    let s = s.clamp(0.0, 1.0);
    (s * (1.0 + k)).min(1.0) * (1.0 - 0.6 * k * s.powi(4))
}

/// How the second tip combines with the main one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DualMode {
    #[default]
    Multiply,
    Subtract,
    Overlay,
}

impl DualMode {
    pub const ALL: [DualMode; 3] = [DualMode::Multiply, DualMode::Subtract, DualMode::Overlay];

    pub fn label(self) -> &'static str {
        match self {
            DualMode::Multiply => "Multiply",
            DualMode::Subtract => "Subtract",
            DualMode::Overlay => "Overlay",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            DualMode::Multiply => "multiply",
            DualMode::Subtract => "subtract",
            DualMode::Overlay => "overlay",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == s)
    }
}

/// The dual-brush formula: main coverage `a`, second tip's coverage `u`.
pub fn dual_combine(mode: DualMode, a: f32, u: f32) -> f32 {
    let out = match mode {
        DualMode::Multiply => a * u,
        DualMode::Subtract => a * (1.0 - u),
        DualMode::Overlay => {
            if a < 0.5 {
                2.0 * a * u
            } else {
                1.0 - 2.0 * (1.0 - a) * (1.0 - u)
            }
        }
    };
    out.clamp(0.0, 1.0)
}

/// A second tip laid along the stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct DualBrush {
    /// The second tip's shape; `None` = a round dab of `hardness`.
    pub tip: Option<Arc<Tip>>,
    pub mode: DualMode,
    /// Diameter as a fraction of the main brush's, 0.05..=2.
    pub size: f32,
    /// Distance between its dabs in its own diameters, 0.05..=3.
    pub spacing: f32,
    /// Random sideways shift in its own diameters, 0..=4.
    pub scatter: f32,
    pub hardness: f32,
}

impl Default for DualBrush {
    fn default() -> Self {
        Self {
            tip: None,
            mode: DualMode::Multiply,
            size: 0.3,
            spacing: 0.5,
            scatter: 1.0,
            hardness: 0.6,
        }
    }
}

impl DualBrush {
    pub fn sanitized(mut self) -> Self {
        let tame =
            |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        let d = Self::default();
        self.size = tame(self.size, 0.05, 2.0, d.size);
        self.spacing = tame(self.spacing, 0.05, 3.0, d.spacing);
        self.scatter = tame(self.scatter, 0.0, 4.0, d.scatter);
        self.hardness = tame(self.hardness, 0.0, 1.0, d.hardness);
        self
    }
}

/// One dab of the second tip, in the stroke's own (primary) coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DualDab {
    pub x: f32,
    pub y: f32,
    pub brush: Brush,
}

/// Most second-tip dabs remembered per stroke (the oldest are dropped first).
pub(crate) const MAX_DUAL_DABS: usize = 512;

/// The union coverage 0..=1 of the second-tip dabs at (x, y).
pub(crate) fn dual_coverage(dabs: &[&DualDab], tip: Option<&Tip>, x: f32, y: f32) -> f32 {
    let mut miss = 1.0f32;
    for d in dabs {
        let c = d.brush.coverage_at(tip, x - d.x, y - d.y);
        if c > 0.0 {
            miss *= 1.0 - c;
            if miss <= 0.0 {
                return 1.0;
            }
        }
    }
    1.0 - miss
}

/// Per-stroke coverage buffer: how much paint the stroke has laid at every pixel it reached
/// (0..1, accumulated like paint: `S + a (1 - S)`). The picture is worked out from the pixels as
/// they were before the stroke plus this buffer, so wet edges and a whole-stroke texture are
/// pure functions of the buffer and never compound.
#[derive(Clone, Debug, Default)]
pub struct StrokeBuffer {
    tiles: HashMap<TileKey, Vec<f32>>,
}

impl StrokeBuffer {
    pub(crate) fn tile(&mut self, key: TileKey) -> &mut [f32] {
        self.tiles
            .entry(key)
            .or_insert_with(|| vec![0.0; (TILE_SIZE * TILE_SIZE) as usize])
    }

    /// The coverage at image pixel (x, y) (0 where the stroke never came).
    pub fn get(&self, x: u32, y: u32) -> f32 {
        self.tiles
            .get(&(x / TILE_SIZE, y / TILE_SIZE))
            .map_or(0.0, |t| {
                t[((y % TILE_SIZE) * TILE_SIZE + x % TILE_SIZE) as usize]
            })
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_identity_at_zero_and_stay_in_range() {
        for mode in TextureMode::ALL {
            for a in [0.0, 0.1, 0.5, 0.9, 1.0] {
                for t in [0.0, 0.3, 1.0] {
                    assert_eq!(texture_apply(mode, 0.0, a, t), a, "{mode:?}");
                    let v = texture_apply(mode, 0.7, a, t);
                    assert!(
                        (0.0..=a.max(0.0) + 1e-6).contains(&v),
                        "{mode:?} {a} {t} -> {v}"
                    );
                    // White texture never takes paint away (except height's soft start).
                    if mode != TextureMode::Height {
                        assert!((texture_apply(mode, 1.0, a, 1.0) - a).abs() < 1e-6);
                    }
                }
            }
        }
        for s in [0.0, 0.2, 0.5, 1.0] {
            assert_eq!(wet_edge(s, 0.0), s);
            let w = wet_edge(s, 1.0);
            assert!((0.0..=1.0).contains(&w));
        }
        // Wet edges: the middle of a stroke is thinner than its rim.
        assert!(wet_edge(1.0, 1.0) < wet_edge(0.6, 1.0));
        for mode in DualMode::ALL {
            for a in [0.0, 0.3, 0.8] {
                for u in [0.0, 0.5, 1.0] {
                    let v = dual_combine(mode, a, u);
                    assert!((0.0..=1.0).contains(&v));
                }
            }
        }
        assert_eq!(dual_combine(DualMode::Multiply, 0.8, 1.0), 0.8);
        assert_eq!(dual_combine(DualMode::Subtract, 0.8, 0.0), 0.8);
    }

    #[test]
    fn textures_repeat_without_seams_and_reject_bad_sizes() {
        let p = TexturePattern::new("t", 4, 2, vec![0, 64, 128, 255, 10, 20, 30, 40]).unwrap();
        // Repeats exactly every width / height.
        for (u, v) in [(0.5, 0.5), (1.7, 1.2), (3.9, 0.1)] {
            assert!((p.sample(u, v) - p.sample(u + 4.0, v + 2.0)).abs() < 1e-5);
            assert!((p.sample(u, v) - p.sample(u - 8.0, v - 6.0)).abs() < 1e-5);
        }
        assert!((p.sample(0.5, 0.5) - 0.0).abs() < 1e-6);
        assert!((p.sample(3.5, 0.5) - 1.0).abs() < 1e-6);
        // Between the last and the first column it wraps smoothly.
        let mid = p.sample(4.0, 0.5);
        assert!((mid - 0.5).abs() < 0.01, "{mid}");
        assert!(TexturePattern::new("x", 0, 2, vec![]).is_none());
        assert!(TexturePattern::new("x", 2, 2, vec![0; 3]).is_none());
        assert!(TexturePattern::new("x", MAX_TEXTURE_SIDE + 1, 1, vec![0; 1025]).is_none());
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(
            TexturePattern::from_rgba("x", 3, 1, &rgba).unwrap().data(),
            &[0, 255, 255]
        );
    }
}
