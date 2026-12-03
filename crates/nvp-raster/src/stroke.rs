//! A brush stroke from pointer positions to dabs: stabiliser, even spacing, random variation,
//! symmetry copies, and the painting of each dab with the brush's texture, dual tip, wet edges
//! or mixer. Everything is a pure function of the positions fed in (never of time or of how they
//! were grouped), so a stroke replays identically and what is painted live is what is kept.

use std::collections::VecDeque;

use nvp_core::{LayerMask, MaskRecorder, StrokeRecorder, TiledImage, TiledMask, Transform};

use crate::brush::{Brush, BrushStyle, stamp_buffered, stamp_direct, stamp_mask_core};
use crate::brushfx::{
    DualBrush, DualDab, MAX_DUAL_DABS, StrokeBuffer, dual_combine, dual_coverage, wet_edge,
};
use crate::mixer::{MixState, mixer_dab};
use crate::stabilise::Stabilise;

/// Most second-tip dabs looked at for one main dab (the newest that reach it), so a huge brush
/// with a tiny second tip stays bounded in time.
const MAX_NEAR_DUAL: usize = 128;

/// The smallest distance between two dabs of a stroke, in pixels.
pub const MIN_SPACING: f32 = 0.5;

/// One dab of a stroke: the brush it is stamped with (variation and symmetry applied), where,
/// whether a tip picture is mirrored, and which symmetry copy it is (0 = the dab itself).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dab {
    pub brush: Brush,
    pub x: f32,
    pub y: f32,
    pub flip: bool,
    pub copy: usize,
}

/// Lays positions at even distances along a polyline.
#[derive(Clone, Debug, Default)]
struct Walker {
    last: Option<(f32, f32)>,
    /// Distance travelled since the last position.
    carry: f32,
}

impl Walker {
    /// `dab` gets each position and how far along the piece from the last point it is (0..=1).
    fn walk(&mut self, spacing: f32, x: f32, y: f32, mut dab: impl FnMut(f32, f32, f32)) {
        let Some((lx, ly)) = self.last else {
            dab(x, y, 1.0);
            self.last = Some((x, y));
            return;
        };
        let (dx, dy) = (x - lx, y - ly);
        let len = dx.hypot(dy);
        if len <= f32::EPSILON {
            return;
        }
        let mut pos = spacing - self.carry;
        while pos <= len {
            let t = pos / len;
            dab(lx + dx * t, ly + dy * t, t);
            pos += spacing;
        }
        self.carry = len - (pos - spacing);
        self.last = Some((x, y));
    }
}

/// Turns a stream of pointer positions into dabs and paints them.
#[derive(Default)]
pub struct StrokePath {
    main: Walker,
    style: BrushStyle,
    /// Dabs laid so far; the random variation of a dab is a function of this number, so a
    /// stroke looks the same every time it is replayed.
    count: u32,
    stab: Option<Stabilise>,
    /// Image pixels per screen point, for the rope length (0 = 1).
    stab_scale: f32,
    /// Symmetry copies (image coordinates) and their inverses.
    copies: Vec<Transform>,
    inverse: Vec<Transform>,
    buffer: StrokeBuffer,
    dual_walk: Walker,
    dual_count: u32,
    dual_dabs: VecDeque<DualDab>,
    /// Mixer state per symmetry copy.
    mix: Vec<MixState>,
    /// Mixer state left by the previous stroke (used when the brush is not cleaned).
    mix_start: Option<MixState>,
    /// Pixel-perfect mode: dabs sit on pixel centres, no L-shaped corners (see `pixelperfect`).
    pixel_perfect: bool,
    pp: crate::pixelperfect::PixelPerfect,
    /// The brush of the previous point: size, flow and roundness change gradually from it to
    /// the next point's along the dabs in between (a pen's pressure changes per report, and a
    /// sudden step would show as a notch in the edge).
    prev_brush: Option<Brush>,
}

/// The brush `t` (0..=1) of the way from `a` to `b`: size, flow and roundness in between, the
/// rest as `b`.
fn brush_between(a: &Brush, b: &Brush, t: f32) -> Brush {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Brush {
        radius: mix(a.radius, b.radius).max(0.5),
        flow: mix(a.flow, b.flow).clamp(0.0, 1.0),
        roundness: mix(a.roundness, b.roundness).clamp(0.01, 1.0),
        ..*b
    }
}

/// The dab for number `n` of a stroke, with the style's random variation applied, and how far
/// it is shifted from the path.
fn varied(brush: &Brush, style: &BrushStyle, n: u32) -> (Brush, f32, f32) {
    use nvp_core::filter::noise_unit;
    let h = |salt: u32| noise_unit(n, 0, salt, 0x5eed);
    let mut b = *brush;
    b.radius = (brush.radius * (1.0 - style.size_jitter.clamp(0.0, 1.0) * h(1))).max(0.5);
    b.flow = (brush.flow * (1.0 - style.flow_jitter.clamp(0.0, 1.0) * h(2))).clamp(0.0, 1.0);
    let reach = style.scatter.clamp(0.0, 2.0) * brush.radius * 2.0;
    (b, (h(3) - 0.5) * 2.0 * reach, (h(4) - 0.5) * 2.0 * reach)
}

/// The dab angle (degrees) after a symmetry map, and whether the map mirrors.
fn map_angle(m: &Transform, angle: f32) -> (f32, bool) {
    let (s, c) = angle.to_radians().sin_cos();
    let (vx, vy) = (m.a * c + m.c * s, m.b * c + m.d * s);
    (vy.atan2(vx).to_degrees(), m.determinant() < 0.0)
}

impl StrokePath {
    pub fn new() -> Self {
        Self::default()
    }

    /// A stroke laid out and shaped by `style`.
    pub fn with_style(style: BrushStyle) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    pub fn style(&self) -> &BrushStyle {
        &self.style
    }

    /// Pixel-perfect mode: the stroke walks the pixels one by one (a dab on every pixel centre,
    /// no spacing, no jitter-free guarantee beyond the style) and drops L-shaped corners. Meant
    /// for hard one-pixel brushes. Call before the first point.
    pub fn set_pixel_perfect(&mut self, on: bool) {
        self.pixel_perfect = on;
    }

    /// Image pixels per screen point (sets the rope length of the stabiliser). Call before the
    /// first point.
    pub fn set_stabiliser_scale(&mut self, scale: f32) {
        self.stab_scale = scale;
    }

    /// Symmetry copies of every dab, as maps of the image's own pixels (without the identity).
    /// Maps that cannot be undone are left out.
    pub fn set_copies(&mut self, maps: Vec<Transform>) {
        let (copies, inverse): (Vec<_>, Vec<_>) = maps
            .into_iter()
            .filter_map(|m| m.inverse().map(|inv| (m, inv)))
            .unzip();
        self.copies = copies;
        self.inverse = inverse;
    }

    /// The map of symmetry copy `copy` (0 = the identity).
    pub fn copy_map(&self, copy: usize) -> Transform {
        copy.checked_sub(1)
            .and_then(|i| self.copies.get(i).copied())
            .unwrap_or(Transform::IDENTITY)
    }

    /// Mixer brush: the state a stroke starts from when the brush is not cleaned.
    pub fn set_mixer_state(&mut self, state: Option<MixState>) {
        self.mix_start = state;
    }

    /// The mixer state at the end of the stroke (the dab itself, not its copies).
    pub fn mixer_state(&self) -> Option<MixState> {
        self.mix.first().copied().or(self.mix_start)
    }

    /// The stroke coverage buffer (wet edges / whole-stroke texture).
    pub fn buffer(&self) -> &StrokeBuffer {
        &self.buffer
    }

    /// Calls `dab` at evenly spaced positions from the previous point to (x, y). Plain walking:
    /// no stabiliser, no variation, no copies (used by retouch and liquify).
    pub fn walk(&mut self, brush: &Brush, x: f32, y: f32, mut dab: impl FnMut(f32, f32)) {
        let spacing = (brush.radius * 2.0 * self.style.spacing.clamp(0.01, 3.0)).max(1.0);
        self.main.walk(spacing, x, y, |x, y, _| dab(x, y));
    }

    /// Feeds one pointer position; returns the dabs (copies included) to stamp.
    pub fn feed(&mut self, brush: &Brush, x: f32, y: f32) -> Vec<Dab> {
        self.lay(brush, Some((x, y)))
    }

    /// The button went up: the stabilised brush catches up with the pointer. Returns the last
    /// dabs.
    pub fn release(&mut self, brush: &Brush) -> Vec<Dab> {
        self.lay(brush, None)
    }

    fn lay(&mut self, brush: &Brush, point: Option<(f32, f32)>) -> Vec<Dab> {
        let scale = if self.stab_scale > 0.0 {
            self.stab_scale
        } else {
            1.0
        };
        let settings = self.style.stabiliser;
        let stab = self
            .stab
            .get_or_insert_with(|| Stabilise::new(settings, scale));
        let mut pts = Vec::new();
        match point {
            Some((x, y)) => stab.push(x, y, &mut pts),
            None => stab.finish(&mut pts),
        }
        if self.pixel_perfect {
            let mut px = Vec::new();
            for (x, y) in pts {
                px.extend(self.pp.feed(x, y));
            }
            if point.is_none() {
                px.extend(self.pp.finish());
            }
            pts = px
                .into_iter()
                .map(|(x, y)| (x as f32 + 0.5, y as f32 + 0.5))
                .collect();
        }
        let style = self.style.clone();
        let dual = style.dual.clone().map(DualBrush::sanitized);
        // Small brushes (seen up close) may lay dabs closer than a pixel: with a whole pixel
        // between them a 2 pixel brush's edge ripples visibly at high zoom.
        let spacing = (brush.radius * 2.0 * style.spacing.clamp(0.01, 3.0)).max(MIN_SPACING);
        let mut out = Vec::new();
        let mut from = self.prev_brush.unwrap_or(*brush);
        for (x, y) in pts {
            if let Some(d) = &dual {
                let rd = (brush.radius * d.size).max(0.5);
                let dspacing = (rd * 2.0 * d.spacing).max(1.0);
                let reach = d.scatter * rd * 2.0;
                let mut n = self.dual_count;
                let dabs = &mut self.dual_dabs;
                let tip_brush = Brush {
                    radius: rd,
                    hardness: d.hardness,
                    opacity: 1.0,
                    flow: 1.0,
                    roundness: 1.0,
                    angle: brush.angle,
                    erase: false,
                    color: brush.color,
                };
                self.dual_walk.walk(dspacing, x, y, |px, py, _| {
                    use nvp_core::filter::noise_unit;
                    let h = |salt: u32| noise_unit(n, 1, salt, 0xd0a1);
                    dabs.push_back(DualDab {
                        x: px + (h(1) - 0.5) * 2.0 * reach,
                        y: py + (h(2) - 0.5) * 2.0 * reach,
                        brush: Brush {
                            angle: tip_brush.angle + (h(3) - 0.5) * 360.0 * d.scatter.min(1.0),
                            ..tip_brush
                        },
                    });
                    if dabs.len() > MAX_DUAL_DABS {
                        dabs.pop_front();
                    }
                    n = n.wrapping_add(1);
                });
                self.dual_count = n;
            }
            let mut n = self.count;
            let copies = &self.copies;
            let mut emit = |px: f32, py: f32, t: f32| {
                let (b, jx, jy) = varied(&brush_between(&from, brush, t), &style, n);
                n = n.wrapping_add(1);
                let p = (px + jx, py + jy);
                out.push(Dab {
                    brush: b,
                    x: p.0,
                    y: p.1,
                    flip: false,
                    copy: 0,
                });
                for (k, m) in copies.iter().enumerate() {
                    let q = m.apply(p);
                    let (angle, flip) = map_angle(m, b.angle);
                    out.push(Dab {
                        brush: Brush { angle, ..b },
                        x: q.0,
                        y: q.1,
                        flip,
                        copy: k + 1,
                    });
                }
            };
            if self.pixel_perfect {
                emit(x, y, 1.0);
            } else {
                self.main.walk(spacing, x, y, &mut emit);
            }
            self.count = n;
            from = *brush;
        }
        if point.is_some() {
            self.prev_brush = Some(*brush);
        }
        out
    }

    /// Adds a pointer position (image pixels) and stamps the dabs along the way.
    pub fn add_point(
        &mut self,
        image: &mut TiledImage,
        rec: &mut StrokeRecorder,
        brush: &Brush,
        mask: Option<&TiledMask>,
        x: f32,
        y: f32,
    ) {
        let dabs = self.feed(brush, x, y);
        self.paint(image, rec, mask, &dabs);
    }

    /// The button went up: stamps what the stabiliser still owes.
    pub fn end(
        &mut self,
        image: &mut TiledImage,
        rec: &mut StrokeRecorder,
        brush: &Brush,
        mask: Option<&TiledMask>,
    ) {
        let dabs = self.release(brush);
        self.paint(image, rec, mask, &dabs);
    }

    /// Stamps `dabs` on a pixel image with everything the style asks for.
    pub fn paint(
        &mut self,
        image: &mut TiledImage,
        rec: &mut StrokeRecorder,
        mask: Option<&TiledMask>,
        dabs: &[Dab],
    ) {
        if dabs.is_empty() {
            return;
        }
        let StrokePath {
            style,
            buffer,
            dual_dabs,
            inverse,
            mix,
            mix_start,
            ..
        } = self;
        let tip = style.tip.as_deref();
        let texture = style
            .texture
            .clone()
            .map(|t| t.sanitized())
            .filter(|t| t.active());
        let sampler = texture.as_ref().map(|t| t.sampler());
        let tex_each = sampler
            .as_ref()
            .filter(|_| texture.as_ref().is_some_and(|t| t.each_dab));
        let tex_stroke = sampler
            .as_ref()
            .filter(|_| texture.as_ref().is_some_and(|t| !t.each_dab));
        let dual = style.dual.clone().map(DualBrush::sanitized);
        let wet = style.wet_edges.clamp(0.0, 1.0);
        let buffered = style.buffered();
        let mixer = style.mixer.map(|m| m.sanitized());
        let modifies = tex_each.is_some() || dual.is_some();
        for dab in dabs {
            let b = &dab.brush;
            let back = dab
                .copy
                .checked_sub(1)
                .and_then(|i| inverse.get(i).copied());
            let near: Vec<&DualDab> = if dual.is_some() {
                let c = back.map_or((dab.x, dab.y), |m| m.apply((dab.x, dab.y)));
                dual_dabs
                    .iter()
                    .rev()
                    .filter(|d| (d.x - c.0).hypot(d.y - c.1) <= b.radius + d.brush.radius + 2.0)
                    .take(MAX_NEAR_DUAL)
                    .collect()
            } else {
                Vec::new()
            };
            let modify = |c: f32, x: f32, y: f32| -> f32 {
                let mut a = c;
                if let Some(t) = tex_each {
                    a = t.apply(a, x, y);
                }
                if let Some(d) = &dual {
                    let q = (x + 0.5, y + 0.5);
                    let q = back.map_or(q, |m| m.apply(q));
                    let u = dual_coverage(&near, d.tip.as_deref(), q.0, q.1);
                    a = dual_combine(d.mode, a, u);
                }
                a
            };
            if let Some(m) = mixer.filter(|_| !b.erase) {
                while mix.len() <= dab.copy {
                    let start = if m.clean { None } else { *mix_start };
                    mix.push(start.unwrap_or_else(|| MixState::clean(b.color)));
                }
                let state = &mut mix[dab.copy];
                let cov = |x: u32, y: u32| {
                    let c = b.coverage_flip(
                        tip,
                        x as f32 + 0.5 - dab.x,
                        y as f32 + 0.5 - dab.y,
                        dab.flip,
                    );
                    // `modify` works on coverage times flow (as for paint); the mixer applies
                    // the flow itself.
                    if c <= 0.0 || b.flow <= 0.0 {
                        0.0
                    } else {
                        modify(c * b.flow, x as f32, y as f32) / b.flow
                    }
                };
                mixer_dab(image, rec, b, mask, &m, state, dab.x, dab.y, &cov);
            } else if buffered {
                let finish = |s: f32, x: f32, y: f32| {
                    let v = wet_edge(s, wet);
                    match tex_stroke {
                        Some(t) => t.apply(v, x, y),
                        None => v,
                    }
                };
                stamp_buffered(
                    image, rec, buffer, b, tip, dab.flip, mask, dab.x, dab.y, modify, finish,
                );
            } else if modifies {
                stamp_direct(image, rec, b, tip, dab.flip, mask, dab.x, dab.y, modify);
            } else {
                stamp_direct(
                    image,
                    rec,
                    b,
                    tip,
                    dab.flip,
                    mask,
                    dab.x,
                    dab.y,
                    |c, _, _| c,
                );
            }
        }
    }

    /// Like `add_point`, but paints the layer mask towards `value` (0 hides, 255 reveals). The
    /// texture (per dab) and the dual tip apply; wet edges, a whole-stroke texture and the mixer
    /// do not (they are about paint).
    #[allow(clippy::too_many_arguments)]
    pub fn add_mask_point(
        &mut self,
        layer_mask: &mut LayerMask,
        rec: &mut MaskRecorder,
        brush: &Brush,
        selection: Option<&TiledMask>,
        value: u8,
        x: f32,
        y: f32,
    ) {
        let dabs = self.feed(brush, x, y);
        self.paint_mask(layer_mask, rec, selection, value, &dabs);
    }

    /// The mask version of `end`.
    pub fn end_mask(
        &mut self,
        layer_mask: &mut LayerMask,
        rec: &mut MaskRecorder,
        brush: &Brush,
        selection: Option<&TiledMask>,
        value: u8,
    ) {
        let dabs = self.release(brush);
        self.paint_mask(layer_mask, rec, selection, value, &dabs);
    }

    fn paint_mask(
        &mut self,
        layer_mask: &mut LayerMask,
        rec: &mut MaskRecorder,
        selection: Option<&TiledMask>,
        value: u8,
        dabs: &[Dab],
    ) {
        let style = &self.style;
        let tip = style.tip.as_deref();
        let texture = style
            .texture
            .clone()
            .map(|t| t.sanitized())
            .filter(|t| t.active() && t.each_dab);
        let sampler = texture.as_ref().map(|t| t.sampler());
        let dual = style.dual.clone().map(DualBrush::sanitized);
        for dab in dabs {
            let b = &dab.brush;
            let back = dab
                .copy
                .checked_sub(1)
                .and_then(|i| self.inverse.get(i).copied());
            let near: Vec<&DualDab> = if dual.is_some() {
                let c = back.map_or((dab.x, dab.y), |m| m.apply((dab.x, dab.y)));
                self.dual_dabs
                    .iter()
                    .rev()
                    .filter(|d| (d.x - c.0).hypot(d.y - c.1) <= b.radius + d.brush.radius + 2.0)
                    .take(MAX_NEAR_DUAL)
                    .collect()
            } else {
                Vec::new()
            };
            let modify = |c: f32, x: f32, y: f32| -> f32 {
                let mut a = c;
                if let Some(t) = &sampler {
                    a = t.apply(a, x, y);
                }
                if let Some(d) = &dual {
                    let q = back.map_or((x + 0.5, y + 0.5), |m| m.apply((x + 0.5, y + 0.5)));
                    a = dual_combine(d.mode, a, dual_coverage(&near, d.tip.as_deref(), q.0, q.1));
                }
                a
            };
            stamp_mask_core(
                layer_mask, rec, b, tip, dab.flip, selection, value, dab.x, dab.y, modify,
            );
        }
    }
}

#[cfg(test)]
#[path = "stroke_tests.rs"]
mod tests;
