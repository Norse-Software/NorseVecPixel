//! Mixer brush: a brush loaded with paint that also picks up the colour already on the canvas
//! and mixes it into what it lays down, like wet paint on a palette knife. Own model (see
//! docs/PROVENANCE.md), built next to the smudge carry of `retouch.rs`.
//!
//! State per stroke (`MixState`): the RESERVOIR colour (the brush colour, never changes), the
//! PICKUP (premultiplied linear RGBA the brush has taken from the canvas; starts as the brush
//! colour) and the LOAD left (1 = full, falls per dab when `load` < 1).
//!
//! Per dab, with `C` = the coverage-weighted mean of the canvas under the dab (premultiplied,
//! LINEAR light, read before the dab):
//! 1. `pickup = lerp(pickup, C, wet)`
//! 2. `paint  = lerp(reservoir * load_left, pickup, mix)` (premultiplied)
//! 3. every pixel gets `paint` laid source-over with `coverage * flow` (premultiplied, linear):
//!    `dst' = paint * a + dst * (1 - a * paint.alpha)`, so alpha only ever grows and stays 0..1
//! 4. `load_left *= 1 - 0.08 (1 - load)`
//!
//! "Clean" brushes start every stroke with a fresh pickup and a full load; otherwise the state
//! carries over from the last stroke. Mixing happens in linear light on premultiplied colour, so
//! two paints mix like light, and transparent pixels add no colour.

use nvp_core::{Depth, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

use crate::brush::{Brush, Tip};
use crate::clone::{quantise, read, write};

/// Mixer settings, each 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mixer {
    /// How much canvas paint the brush picks up per dab.
    pub wet: f32,
    /// How much paint the brush holds: 1 never runs dry.
    pub load: f32,
    /// Share of picked-up paint in what is laid down.
    pub mix: f32,
    /// Start every stroke with a clean, full brush.
    pub clean: bool,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            wet: 0.5,
            load: 0.7,
            mix: 0.5,
            clean: true,
        }
    }
}

impl Mixer {
    pub fn sanitized(mut self) -> Self {
        let tame = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
        let d = Self::default();
        self.wet = tame(self.wet, d.wet);
        self.load = tame(self.load, d.load);
        self.mix = tame(self.mix, d.mix);
        self
    }
}

/// What a mixer stroke carries from dab to dab (and, for a brush that is not cleaned, from
/// stroke to stroke).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixState {
    /// Premultiplied linear RGBA.
    pub pickup: [f32; 4],
    pub load_left: f32,
}

impl MixState {
    /// A clean, full brush of `colour` (sRGB).
    pub fn clean(colour: [u8; 3]) -> Self {
        let c = colour.map(nvp_core::decode8);
        Self {
            pickup: [c[0], c[1], c[2], 1.0],
            load_left: 1.0,
        }
    }

    fn sane(self) -> Self {
        let ok = self.pickup.iter().all(|v| v.is_finite()) && self.load_left.is_finite();
        if ok {
            let a = self.pickup[3].clamp(0.0, 1.0);
            Self {
                pickup: [
                    self.pickup[0].max(0.0),
                    self.pickup[1].max(0.0),
                    self.pickup[2].max(0.0),
                    a,
                ],
                load_left: self.load_left.clamp(0.0, 1.0),
            }
        } else {
            Self {
                pickup: [0.0; 4],
                load_left: 0.0,
            }
        }
    }
}

/// A pixel read as premultiplied LINEAR RGBA.
fn read_linear(img: &TiledImage, depth: Depth, x: u32, y: u32) -> [f32; 4] {
    let p = read(img, x, y);
    let a = p[3].clamp(0.0, 1.0);
    let lin = |v: f32| match depth {
        Depth::F32 => v,
        _ => nvp_color::srgb_to_linear(v.clamp(0.0, 1.0)),
    };
    [lin(p[0]) * a, lin(p[1]) * a, lin(p[2]) * a, a]
}

/// Back to the stored form (encoded straight values for 8/16 bits, linear for float).
fn to_stored(depth: Depth, pm: [f32; 4]) -> [f32; 4] {
    let a = pm[3].clamp(0.0, 1.0);
    if a <= 0.0 {
        return [0.0; 4];
    }
    let enc = |v: f32| match depth {
        Depth::F32 => v.max(0.0),
        _ => nvp_color::linear_to_srgb((v / a).clamp(0.0, 1.0)),
    };
    match depth {
        Depth::F32 => [
            pm[0].max(0.0) / a,
            pm[1].max(0.0) / a,
            pm[2].max(0.0) / a,
            a,
        ],
        _ => [enc(pm[0]), enc(pm[1]), enc(pm[2]), a],
    }
}

/// Stamps one mixer dab centred on (`cx`, `cy`). `coverage` gives the dab's coverage at an
/// image pixel (shape, texture and dual tip already applied, without opacity); `selection`
/// limits it.
#[allow(clippy::too_many_arguments)]
pub fn mixer_dab(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    selection: Option<&TiledMask>,
    settings: &Mixer,
    state: &mut MixState,
    cx: f32,
    cy: f32,
    coverage: &dyn Fn(u32, u32) -> f32,
) {
    let m = settings.sanitized();
    *state = state.sane();
    let r = brush.radius.max(0.5);
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    let x0 = ((cx - r - 1.0).floor() as i64).max(0);
    let y0 = ((cy - r - 1.0).floor() as i64).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i64).min(w);
    let y1 = ((cy + r + 1.0).ceil() as i64).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let depth = image.depth();
    // 1. What is under the dab (before it), weighted by the dab's shape.
    let mut sum = [0.0f64; 4];
    let mut weight = 0.0f64;
    let mut cover: Vec<(u32, u32, f32)> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let (ux, uy) = (x as u32, y as u32);
            let c = coverage(ux, uy);
            if c <= 0.0 {
                continue;
            }
            let p = read_linear(image, depth, ux, uy);
            for k in 0..4 {
                sum[k] += f64::from(p[k] * c);
            }
            weight += f64::from(c);
            let mut a = c * brush.opacity * brush.flow;
            if let Some(sel) = selection {
                a *= f32::from(sel.get(ux, uy)) / 255.0;
            }
            if a > 0.0 {
                cover.push((ux, uy, a.min(1.0)));
            }
        }
    }
    if weight <= 0.0 {
        return;
    }
    let under: [f32; 4] = std::array::from_fn(|k| (sum[k] / weight) as f32);
    // 2. The brush picks up some of it and mixes its paint.
    for (p, u) in state.pickup.iter_mut().zip(under) {
        *p += (u - *p) * m.wet;
    }
    let res = brush.color.map(nvp_core::decode8);
    let load = state.load_left;
    let reservoir = [res[0] * load, res[1] * load, res[2] * load, load];
    let paint: [f32; 4] =
        std::array::from_fn(|k| reservoir[k] + (state.pickup[k] - reservoir[k]) * m.mix);
    // 3. Lay it down (everything read above is the picture before this dab).
    let mut writes: Vec<(u32, u32, [f32; 4])> = Vec::with_capacity(cover.len());
    for (x, y, a) in cover {
        let dst = read_linear(image, depth, x, y);
        let out: [f32; 4] = std::array::from_fn(|k| paint[k] * a + dst[k] * (1.0 - a * paint[3]));
        let stored = to_stored(depth, out);
        if quantise(depth, stored) != quantise(depth, read(image, x, y)) {
            writes.push((x, y, stored));
        }
    }
    for (x, y, p) in writes {
        rec.touch(image, (x / TILE_SIZE, y / TILE_SIZE));
        write(image, x, y, p);
    }
    // 4. The brush dries a little.
    state.load_left *= 1.0 - 0.08 * (1.0 - m.load);
}

/// The plain coverage function of a dab (shape only), for callers without texture or dual tip.
pub fn plain_coverage<'a>(
    brush: &'a Brush,
    tip: Option<&'a Tip>,
    cx: f32,
    cy: f32,
) -> impl Fn(u32, u32) -> f32 + 'a {
    move |x, y| brush.coverage_at(tip, x as f32 + 0.5 - cx, y as f32 + 0.5 - cy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerId;

    fn brush(colour: [u8; 3]) -> Brush {
        Brush {
            radius: 8.0,
            hardness: 0.7,
            opacity: 1.0,
            flow: 1.0,
            color: colour,
            ..Brush::default()
        }
    }

    fn dab(img: &mut TiledImage, b: &Brush, m: &Mixer, st: &mut MixState, at: (f32, f32)) {
        let mut rec = StrokeRecorder::new(LayerId(1));
        let cov = plain_coverage(b, None, at.0, at.1);
        mixer_dab(img, &mut rec, b, None, m, st, at.0, at.1, &cov);
    }

    #[test]
    fn full_wet_full_mix_on_a_flat_colour_changes_nothing() {
        for depth in [Depth::U8, Depth::U16, Depth::F32] {
            let mut img = TiledImage::new(40, 40);
            img.fill_rect(0, 0, 40, 40, [90, 160, 40, 255]);
            img.set_depth(depth);
            let before = img.clone();
            let b = brush([255, 0, 0]);
            let m = Mixer {
                wet: 1.0,
                mix: 1.0,
                load: 1.0,
                clean: true,
            };
            let mut st = MixState::clean(b.color);
            dab(&mut img, &b, &m, &mut st, (20.0, 20.0));
            for y in 0..40 {
                for x in 0..40 {
                    let (p, q) = (read(&img, x, y), read(&before, x, y));
                    assert!(
                        p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-3),
                        "{depth:?} at {x},{y}: {p:?} vs {q:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_wet_paints_the_brush_colour_and_a_dry_brush_fades() {
        let mut img = TiledImage::new(80, 40);
        img.fill_rect(0, 0, 80, 40, [255, 255, 255, 255]);
        let b = brush([0, 0, 255]);
        let m = Mixer {
            wet: 0.0,
            mix: 0.0,
            load: 0.0,
            clean: true,
        };
        let mut st = MixState::clean(b.color);
        dab(&mut img, &b, &m, &mut st, (20.0, 20.0));
        assert_eq!(img.pixel(20, 20), [0, 0, 255, 255]);
        for _ in 0..40 {
            dab(&mut img, &b, &m, &mut st, (60.0, 20.0));
        }
        assert!(st.load_left < 0.1, "{}", st.load_left);
    }

    #[test]
    fn picking_up_carries_canvas_colour_alpha_never_drops_and_nothing_is_nan() {
        // Red on the left, transparent on the right.
        let mut img = TiledImage::new(120, 30);
        img.fill_rect(0, 0, 40, 30, [255, 0, 0, 255]);
        let b = brush([0, 0, 255]);
        let m = Mixer {
            wet: 0.3,
            mix: 0.9,
            load: 0.5,
            clean: true,
        };
        let mut st = MixState::clean(b.color);
        let before = img.clone();
        for i in 0..40 {
            dab(&mut img, &b, &m, &mut st, (20.0 + i as f32 * 2.0, 15.0));
        }
        // Red was dragged into the empty part.
        let p = img.pixel(56, 15);
        assert!(p[3] > 0 && p[0] > 40, "{p:?}");
        for y in 0..30 {
            for x in 0..120 {
                let (q, o) = (img.pixel_f32(x, y), before.pixel_f32(x, y));
                assert!(q.iter().all(|v| v.is_finite()));
                assert!(q[3] + 1e-3 >= o[3] && q[3] <= 1.0, "alpha at {x},{y}");
            }
        }
        // Deterministic.
        let mut again = before.clone();
        let mut st2 = MixState::clean(b.color);
        for i in 0..40 {
            dab(&mut again, &b, &m, &mut st2, (20.0 + i as f32 * 2.0, 15.0));
        }
        assert!((0..30).all(|y| (0..120).all(|x| again.pixel(x, y) == img.pixel(x, y))));
        assert_eq!(st, st2);
        // A broken state is repaired, not spread.
        let mut bad = MixState {
            pickup: [f32::NAN; 4],
            load_left: f32::INFINITY,
        };
        dab(&mut again, &b, &m, &mut bad, (60.0, 15.0));
        assert!(bad.pickup.iter().all(|v| v.is_finite()) && bad.load_left.is_finite());
    }
}
