//! More ways to make and change a pixel selection: refine edge, colour range, select by tone,
//! border, and tracing a selection's outline (for turning it into a vector shape).
//!
//! Everything here is a pure, deterministic function of its input.

use std::collections::HashMap;

use nvp_core::pixels::TILE_SIZE;
use nvp_core::{SelectOp, TiledMask, Transform};

use crate::select::{Dense, box_blur};
use crate::{feather, grow_shrink};

/// A selection mask of the size `w` x `h` whose value at pixel index `i` (row-major) is `f(i)`.
pub fn mask_from_fn(w: u32, h: u32, f: impl Fn(usize) -> u8) -> TiledMask {
    let mut m = TiledMask::new(w, h);
    for ty in 0..h.div_ceil(TILE_SIZE) {
        for tx in 0..w.div_ceil(TILE_SIZE) {
            let mut tile = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize];
            let mut any = false;
            for y in 0..TILE_SIZE.min(h - ty * TILE_SIZE) {
                for x in 0..TILE_SIZE.min(w - tx * TILE_SIZE) {
                    let (px, py) = (tx * TILE_SIZE + x, ty * TILE_SIZE + y);
                    let v = f((py * w + px) as usize);
                    tile[(y * TILE_SIZE + x) as usize] = v;
                    any |= v != 0;
                }
            }
            if any {
                m.set_tile_data((tx, ty), Some(tile.into_boxed_slice()));
            }
        }
    }
    m
}

// ------------------------------------------------------------------------- refine edge

/// What "refine edge" does, in this order: smooth, feather, contrast, shift.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RefineParams {
    /// Rounds corners and removes specks: radius in pixels (0 = off, at most 100).
    pub smooth: u32,
    /// Blur of the edge in pixels (0 = off).
    pub feather: u32,
    /// Steepens a soft edge, 0 (off) to 1 (a hard edge).
    pub contrast: f32,
    /// Moves the edge: positive grows, negative shrinks, in pixels.
    pub shift: i32,
}

impl RefineParams {
    pub fn is_identity(&self) -> bool {
        self.smooth == 0 && self.feather == 0 && self.contrast <= 0.0 && self.shift == 0
    }
}

/// Smooths the edge: blur, then a steep ramp around 50 % (about one pixel of anti-aliasing is
/// kept). Corners round off and isolated specks and pinholes vanish.
fn smooth_mask(mask: &TiledMask, radius: u32) -> TiledMask {
    let radius = radius.min(100);
    let Some(mut d) = Dense::from_mask(mask, radius + 1) else {
        return mask.clone();
    };
    box_blur(&mut d, radius as usize, false);
    box_blur(&mut d, radius as usize, true);
    for v in &mut d.data {
        *v = ramp(*v, 8.0);
    }
    d.into_mask(mask.width(), mask.height())
}

fn ramp(v: u8, slope: f32) -> u8 {
    (((f32::from(v) - 127.5) * slope + 127.5).round()).clamp(0.0, 255.0) as u8
}

fn contrast_mask(mask: &TiledMask, contrast: f32) -> TiledMask {
    let c = contrast.clamp(0.0, 1.0);
    let slope = if c >= 0.999 { 255.0 } else { 1.0 / (1.0 - c) };
    let Some(mut d) = Dense::from_mask(mask, 0) else {
        return mask.clone();
    };
    for v in &mut d.data {
        *v = ramp(*v, slope);
    }
    d.into_mask(mask.width(), mask.height())
}

/// Smooth, feather, contrast and shift the edge of a selection (in that order).
pub fn refine_selection(mask: &TiledMask, p: &RefineParams) -> TiledMask {
    let mut m = mask.clone();
    if p.smooth > 0 {
        m = smooth_mask(&m, p.smooth);
    }
    if p.feather > 0 {
        m = feather(&m, p.feather.min(250));
    }
    if p.contrast > 0.0 {
        m = contrast_mask(&m, p.contrast);
    }
    if p.shift != 0 {
        m = grow_shrink(&m, p.shift.clamp(-250, 250));
    }
    m
}

// ------------------------------------------------------------------ border

/// A ring of about `width` pixels centred on the edge of the selection.
pub fn border(mask: &TiledMask, width: u32) -> TiledMask {
    let width = width.clamp(1, 250);
    let outer = width.div_ceil(2) as i32;
    let inner = (width / 2) as i32;
    let mut ring = grow_shrink(mask, outer);
    ring.combine(&grow_shrink(mask, -inner), SelectOp::Subtract);
    ring
}

// ---------------------------------------------------------------- colour and tone

/// The hue families of the colour range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HueBand {
    Reds,
    Yellows,
    Greens,
    Cyans,
    Blues,
    Magentas,
}

impl HueBand {
    pub const ALL: [HueBand; 6] = [
        HueBand::Reds,
        HueBand::Yellows,
        HueBand::Greens,
        HueBand::Cyans,
        HueBand::Blues,
        HueBand::Magentas,
    ];

    fn centre(self) -> f32 {
        match self {
            HueBand::Reds => 0.0,
            HueBand::Yellows => 60.0,
            HueBand::Greens => 120.0,
            HueBand::Cyans => 180.0,
            HueBand::Blues => 240.0,
            HueBand::Magentas => 300.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HueBand::Reds => "reds",
            HueBand::Yellows => "yellows",
            HueBand::Greens => "greens",
            HueBand::Cyans => "cyans",
            HueBand::Blues => "blues",
            HueBand::Magentas => "magentas",
        }
    }
}

/// Brightness ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Shadows,
    Midtones,
    Highlights,
}

impl Tone {
    pub const ALL: [Tone; 3] = [Tone::Shadows, Tone::Midtones, Tone::Highlights];

    pub fn label(self) -> &'static str {
        match self {
            Tone::Shadows => "shadows",
            Tone::Midtones => "midtones",
            Tone::Highlights => "highlights",
        }
    }
}

/// What a colour range looks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RangeTarget {
    /// A sampled colour (sRGB, 0..=255).
    Sampled([u8; 3]),
    Hue(HueBand),
    Tone(Tone),
}

/// A pixel as it is shown: straight sRGB 0..1 and its alpha.
fn shown(p: [f32; 4]) -> Option<([f32; 3], f32)> {
    let a = p[3].clamp(0.0, 1.0);
    if a <= 0.0 {
        return None;
    }
    let c = |v: f32| nvp_color::linear_to_srgb((v / a).clamp(0.0, 1.0));
    Some(([c(p[0]), c(p[1]), c(p[2])], a))
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// 1 up to `full`, falling linearly to 0 at `zero`.
fn falloff(d: f32, full: f32, zero: f32) -> f32 {
    if d <= full {
        1.0
    } else if d >= zero {
        0.0
    } else {
        1.0 - (d - full) / (zero - full)
    }
}

fn tone_weight(l: f32, tone: Tone, f: f32) -> f32 {
    // `f` (0..1) widens the soft edges of the range.
    let w = 0.12 * f;
    match tone {
        Tone::Shadows => falloff(l, 0.25, 0.5 + w * 2.0),
        Tone::Highlights => falloff(1.0 - l, 0.25, 0.5 + w * 2.0),
        Tone::Midtones => falloff((l - 0.5).abs(), 0.1, 0.35 + w * 2.0),
    }
}

fn hue_of(c: [f32; 3]) -> (f32, f32, f32) {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let d = max - min;
    let h = if d <= 1e-6 {
        0.0
    } else if max == c[0] {
        60.0 * ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if max == c[1] {
        60.0 * ((c[2] - c[0]) / d + 2.0)
    } else {
        60.0 * ((c[0] - c[1]) / d + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    (h, s, max)
}

fn weight_of(c: [f32; 3], target: RangeTarget, fuzziness: u32) -> f32 {
    let f = (fuzziness.min(200) as f32) / 200.0;
    match target {
        RangeTarget::Sampled(t) => {
            let d2: f32 = (0..3)
                .map(|i| {
                    let d = c[i] * 255.0 - f32::from(t[i]);
                    d * d
                })
                .sum();
            let d = (d2 / 3.0).sqrt();
            let radius = fuzziness.min(200) as f32;
            if radius <= 0.0 {
                return if d < 0.5 { 1.0 } else { 0.0 };
            }
            falloff(d, radius * 0.5, radius)
        }
        RangeTarget::Hue(band) => {
            let (h, s, v) = hue_of(c);
            let mut dh = (h - band.centre()).abs();
            if dh > 180.0 {
                dh = 360.0 - dh;
            }
            let w = falloff(dh, 12.0 + 18.0 * f, 35.0 + 35.0 * f);
            // Greys and near-blacks have no real hue.
            w * (s * 5.0).min(1.0) * (v * 10.0).min(1.0)
        }
        RangeTarget::Tone(t) => tone_weight(luma(c), t, f),
    }
}

/// Selects the pixels of `pixels` (the canvas as `composite_document` / `composite_layers`
/// return it: linear light, premultiplied) that match `target`. `fuzziness` 0..=200 makes the
/// match looser; the selection is soft near the limit and follows the pixels' opacity.
pub fn colour_range(
    pixels: &[[f32; 4]],
    w: u32,
    h: u32,
    target: RangeTarget,
    fuzziness: u32,
) -> TiledMask {
    mask_from_fn(w, h, |i| {
        let Some(p) = pixels.get(i) else {
            return 0;
        };
        match shown(*p) {
            Some((c, a)) => (weight_of(c, target, fuzziness) * a * 255.0).round() as u8,
            None => 0,
        }
    })
}

/// Selects shadows, midtones or highlights by the brightness of the pixels.
pub fn select_by_tone(
    pixels: &[[f32; 4]],
    w: u32,
    h: u32,
    tone: Tone,
    fuzziness: u32,
) -> TiledMask {
    colour_range(pixels, w, h, RangeTarget::Tone(tone), fuzziness)
}

/// The opacity of the pixels as a selection.
pub fn alpha_mask(pixels: &[[f32; 4]], w: u32, h: u32) -> TiledMask {
    mask_from_fn(w, h, |i| {
        pixels
            .get(i)
            .map_or(0, |p| (p[3].clamp(0.0, 1.0) * 255.0).round() as u8)
    })
}

// -------------------------------------------------------------------------- tracing

/// A point on a lattice edge: the lattice point it starts at and whether it runs down (`true`)
/// or to the right.
type EdgeId = (i32, i32, bool);

/// Traces the outline of the selection where its value crosses `level` (marching squares with
/// the crossing placed by linear interpolation between pixel centres). Returns closed loops of
/// canvas points (the last point is NOT repeated). Holes come out as loops of their own, so
/// the even-odd rule fills the right area.
pub fn trace_outline(mask: &TiledMask, level: u8) -> Vec<Vec<(f32, f32)>> {
    let Some((bx0, by0, bx1, by1)) = mask.bounds() else {
        return Vec::new();
    };
    let level_f = f32::from(level.max(1));
    // Lattice point (i, j) is the centre of pixel (i, j); outside the canvas counts as 0.
    let val = |i: i32, j: i32| -> f32 {
        if i < 0 || j < 0 {
            0.0
        } else {
            f32::from(mask.get(i as u32, j as u32))
        }
    };
    // Where the line crosses the lattice edge `e`.
    let cross = |e: EdgeId| -> (f32, f32) {
        let (i, j, down) = e;
        let a = val(i, j);
        let b = if down { val(i, j + 1) } else { val(i + 1, j) };
        let t = if (b - a).abs() < 1e-6 {
            0.5
        } else {
            ((level_f - a) / (b - a)).clamp(0.0, 1.0)
        };
        if down {
            (i as f32 + 0.5, j as f32 + 0.5 + t)
        } else {
            (i as f32 + 0.5 + t, j as f32 + 0.5)
        }
    };

    let mut segs: Vec<(EdgeId, EdgeId)> = Vec::new();
    for j in (by0 as i32 - 2)..=(by1 as i32 + 1) {
        for i in (bx0 as i32 - 2)..=(bx1 as i32 + 1) {
            let (vtl, vtr) = (val(i, j), val(i + 1, j));
            let (vbl, vbr) = (val(i, j + 1), val(i + 1, j + 1));
            let inside = |v: f32| v >= level_f;
            let case = u8::from(inside(vtl))
                | u8::from(inside(vtr)) << 1
                | u8::from(inside(vbr)) << 2
                | u8::from(inside(vbl)) << 3;
            let top: EdgeId = (i, j, false);
            let bottom: EdgeId = (i, j + 1, false);
            let left: EdgeId = (i, j, true);
            let right: EdgeId = (i + 1, j, true);
            let centre_inside = (vtl + vtr + vbl + vbr) / 4.0 >= level_f;
            match case {
                0 | 15 => {}
                1 | 14 => segs.push((left, top)),
                2 | 13 => segs.push((top, right)),
                3 | 12 => segs.push((left, right)),
                4 | 11 => segs.push((right, bottom)),
                6 | 9 => segs.push((top, bottom)),
                7 | 8 => segs.push((left, bottom)),
                5 => {
                    if centre_inside {
                        segs.push((top, right));
                        segs.push((left, bottom));
                    } else {
                        segs.push((left, top));
                        segs.push((right, bottom));
                    }
                }
                _ => {
                    // 10
                    if centre_inside {
                        segs.push((left, top));
                        segs.push((right, bottom));
                    } else {
                        segs.push((top, right));
                        segs.push((left, bottom));
                    }
                }
            }
        }
    }

    // Join the segments: every crossing belongs to exactly two of them.
    let mut at: HashMap<EdgeId, Vec<usize>> = HashMap::new();
    for (n, (a, b)) in segs.iter().enumerate() {
        at.entry(*a).or_default().push(n);
        at.entry(*b).or_default().push(n);
    }
    let mut used = vec![false; segs.len()];
    let mut loops = Vec::new();
    for start in 0..segs.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let (first, mut at_end) = segs[start];
        let mut ids = vec![first, at_end];
        loop {
            if at_end == first {
                ids.pop();
                break;
            }
            let next = at
                .get(&at_end)
                .and_then(|v| v.iter().copied().find(|&n| !used[n]));
            let Some(n) = next else {
                break;
            };
            used[n] = true;
            let (a, b) = segs[n];
            at_end = if a == at_end { b } else { a };
            ids.push(at_end);
        }
        if ids.len() >= 3 {
            loops.push(ids.into_iter().map(cross).collect());
        }
    }
    loops
}

/// Douglas-Peucker simplification of a closed loop (it is cut at the point farthest from its
/// first point). `tolerance` in pixels.
pub fn simplify_loop(points: &[(f32, f32)], tolerance: f32) -> Vec<(f32, f32)> {
    let n = points.len();
    if n <= 3 {
        return points.to_vec();
    }
    let far = (1..n)
        .max_by(|&a, &b| {
            dist2(points[0], points[a])
                .partial_cmp(&dist2(points[0], points[b]))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(1);
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    rdp(points, 0, far, tolerance, &mut keep);
    // The second half wraps around: copy it into a straight list.
    let tail: Vec<(f32, f32)> = points[far..]
        .iter()
        .chain(std::iter::once(&points[0]))
        .copied()
        .collect();
    let mut keep_tail = vec![false; tail.len()];
    keep_tail[0] = true;
    keep_tail[tail.len() - 1] = true;
    rdp(&tail, 0, tail.len() - 1, tolerance, &mut keep_tail);
    let mut out: Vec<(f32, f32)> = (0..=far).filter(|&i| keep[i]).map(|i| points[i]).collect();
    out.extend(
        (1..tail.len() - 1)
            .filter(|&i| keep_tail[i])
            .map(|i| tail[i]),
    );
    out
}

fn dist2(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)
}

fn rdp(p: &[(f32, f32)], a: usize, b: usize, tol: f32, keep: &mut [bool]) {
    if b <= a + 1 {
        return;
    }
    let (pa, pb) = (p[a], p[b]);
    let (dx, dy) = (pb.0 - pa.0, pb.1 - pa.1);
    let len = dx.hypot(dy);
    let mut best = (0.0f32, a);
    for (i, q) in p.iter().enumerate().take(b).skip(a + 1) {
        let d = if len < 1e-6 {
            dist2(*q, pa).sqrt()
        } else {
            ((q.0 - pa.0) * dy - (q.1 - pa.1) * dx).abs() / len
        };
        if d > best.0 {
            best = (d, i);
        }
    }
    if best.0 > tol {
        keep[best.1] = true;
        rdp(p, a, best.1, tol, keep);
        rdp(p, best.1, b, tol, keep);
    }
}

// ------------------------------------------------------------------ transform selection

/// Largest side or offset the selection transform accepts, in pixels.
const XF_LIMIT: f32 = 1.0e6;

/// The transform "Transform Selection" applies: the source box `bounds` = (x, y, width, height)
/// is scaled to `w` x `h`, put with its top-left corner at (`x`, `y`), then turned clockwise by
/// `rotation` degrees about the middle of the new box. Sizes below 0.01 and values beyond
/// +-1e6 are clamped; `None` for a non-finite number or an empty source box.
pub fn selection_matrix(
    bounds: (f32, f32, f32, f32),
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rotation: f32,
) -> Option<Transform> {
    let all = [bounds.0, bounds.1, bounds.2, bounds.3, x, y, w, h, rotation];
    if all.iter().any(|v| !v.is_finite()) || bounds.2 <= 0.0 || bounds.3 <= 0.0 {
        return None;
    }
    let (x, y) = (x.clamp(-XF_LIMIT, XF_LIMIT), y.clamp(-XF_LIMIT, XF_LIMIT));
    let (w, h) = (w.clamp(0.01, XF_LIMIT), h.clamp(0.01, XF_LIMIT));
    let rotation = rotation.rem_euclid(360.0);
    Some(
        Transform::translate(-bounds.0, -bounds.1)
            .then(Transform::scale_about(
                w / bounds.2,
                h / bounds.3,
                (0.0, 0.0),
            ))
            .then(Transform::translate(x, y))
            .then(Transform::rotate_about(
                rotation,
                (x + w / 2.0, y + h / 2.0),
            )),
    )
}

/// The selection `mask` moved, scaled and turned by `t` (source pixel -> new pixel), on a canvas
/// of the same size. Whole-pixel moves are exact; everything else samples the 8-bit values
/// bilinearly (pixel centres at +0.5), so soft edges stay soft and a hard edge gets one
/// anti-aliased pixel. `None` when `t` is not a usable transform (non-finite or flat).
pub fn transform_mask(mask: &TiledMask, t: Transform) -> Option<TiledMask> {
    let (w, h) = (mask.width(), mask.height());
    let p = t.params();
    if p.iter().any(|v| !v.is_finite()) {
        return None;
    }
    if let Some((dx, dy)) = t.integer_translation() {
        return Some(mask.shifted(-dx, -dy, w, h));
    }
    let inv = t.inverse()?;
    let (x0, y0, x1, y1) = mask.bounds()?;
    // The new box: corners of the old pixel box, clamped to the canvas.
    let corners = [
        (x0 as f32, y0 as f32),
        (x1 as f32, y0 as f32),
        (x0 as f32, y1 as f32),
        (x1 as f32, y1 as f32),
    ]
    .map(|c| t.apply(c));
    let lo = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::INFINITY, f32::min);
    let hi = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::NEG_INFINITY, f32::max);
    let bx0 = (lo(|c| c.0).floor() - 1.0).clamp(0.0, w as f32) as u32;
    let by0 = (lo(|c| c.1).floor() - 1.0).clamp(0.0, h as f32) as u32;
    let bx1 = (hi(|c| c.0).ceil() + 1.0).clamp(0.0, w as f32) as u32;
    let by1 = (hi(|c| c.1).ceil() + 1.0).clamp(0.0, h as f32) as u32;
    let mut out = TiledMask::new(w, h);
    let at = |x: i64, y: i64| -> f32 {
        if x < 0 || y < 0 {
            0.0
        } else {
            f32::from(mask.get(x as u32, y as u32))
        }
    };
    for y in by0..by1 {
        for x in bx0..bx1 {
            let (u, v) = inv.apply((x as f32 + 0.5, y as f32 + 0.5));
            let (fu, fv) = (u - 0.5, v - 0.5);
            let (iu, iv) = (fu.floor(), fv.floor());
            let (ax, ay) = (fu - iu, fv - iv);
            let (ix, iy) = (iu as i64, iv as i64);
            let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
            let bottom = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
            let val = (top * (1.0 - ay) + bottom * ay).round();
            if val >= 1.0 {
                out.set(x, y, val.min(255.0) as u8);
            }
        }
    }
    Some(out)
}

/// The selection `mask` bent by `warp` (perspective corners or a mesh, in canvas pixels, over
/// `warp.src` = a part of the canvas, usually the selection's box). Drawn with the same
/// sampling as a warped layer (`render_warp`: inverse projective map or small triangles, 2 x 2
/// samples per pixel unless the preview flag is on), the mask being the alpha of a white
/// picture. `None` when the warp cannot be drawn; the result is cut to the canvas.
pub fn warp_mask(mask: &TiledMask, warp: &nvp_core::Warp) -> Option<TiledMask> {
    let (w, h) = (mask.width(), mask.height());
    let [sx, sy, sw, sh] = warp.src;
    if sw < 1 || sh < 1 {
        return None;
    }
    // The part of the mask the warp reads, as the alpha of a white picture.
    let mut src = nvp_core::TiledImage::new(w, h);
    let (x0, y0) = (sx.max(0) as u32, sy.max(0) as u32);
    let (x1, y1) = (
        ((sx + sw).max(0) as u32).min(w),
        ((sy + sh).max(0) as u32).min(h),
    );
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let mut row = vec![0u8; ((x1 - x0) * 4) as usize];
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((x - x0) * 4) as usize;
            let a = mask.get(x, y);
            row[i..i + 4].copy_from_slice(&[255, 255, 255, a]);
        }
        src.blit_rgba8(x0, y, x1 - x0, 1, &row);
    }
    let shown = crate::warp::render_warp(&src, warp)?;
    let (ox, oy) = shown.offset;
    let mut out = TiledMask::new(w, h);
    let (iw, ih) = (shown.image.width(), shown.image.height());
    for y in 0..ih {
        let cy = oy + y as i32;
        if cy < 0 || cy >= h as i32 {
            continue;
        }
        for x in 0..iw {
            let cx = ox + x as i32;
            if cx < 0 || cx >= w as i32 {
                continue;
            }
            let a = shown.image.pixel(x, y)[3];
            if a > 0 {
                out.set(cx as u32, cy as u32, a);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod warp_mask_tests {
    use super::*;

    #[test]
    fn a_selection_is_bent_by_a_perspective_warp_and_a_mesh() {
        let mask = TiledMask::rect(200, 200, 40, 40, 120, 100);
        // Pull the bottom corners outwards: a trapezoid, wider at the bottom.
        let warp = nvp_core::Warp {
            src: [40, 40, 80, 60],
            kind: nvp_core::WarpKind::Perspective {
                corners: [[40.0, 40.0], [120.0, 40.0], [150.0, 100.0], [10.0, 100.0]],
            },
        };
        let out = warp_mask(&mask, &warp).unwrap();
        assert_eq!(out.get(80, 70), 255, "the middle stays selected");
        assert_eq!(out.get(20, 98), 255, "a new bottom-left part");
        assert_eq!(out.get(20, 45), 0, "the top did not widen");
        // A flat mesh changes nothing.
        let flat = nvp_core::Warp::mesh([40, 40, 80, 60], 4, 4);
        let same = warp_mask(&mask, &flat).unwrap();
        assert_eq!(same.bounds(), mask.bounds());
        assert_eq!(same.get(41, 41), 255);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(m: &TiledMask) -> u64 {
        let mut s = 0u64;
        for y in 0..m.height() {
            for x in 0..m.width() {
                s += u64::from(m.get(x, y));
            }
        }
        s
    }

    #[test]
    fn identity_refine_changes_nothing() {
        let m = TiledMask::rect(100, 100, 20, 20, 60, 60);
        let r = refine_selection(&m, &RefineParams::default());
        assert!(RefineParams::default().is_identity());
        for (x, y) in [(20, 20), (19, 20), (59, 59), (60, 60), (40, 40)] {
            assert_eq!(r.get(x, y), m.get(x, y));
        }
    }

    #[test]
    fn smooth_removes_specks_and_pinholes_and_rounds_corners() {
        let mut m = TiledMask::rect(120, 120, 30, 30, 90, 90);
        m.set(10, 10, 255); // a speck
        m.set(60, 60, 0); // a pinhole
        let r = refine_selection(
            &m,
            &RefineParams {
                smooth: 3,
                ..Default::default()
            },
        );
        assert_eq!(r.get(10, 10), 0, "speck gone");
        assert_eq!(r.get(60, 60), 255, "pinhole filled");
        assert_eq!(r.get(60, 40), 255, "inside stays");
        assert_eq!(r.get(30, 60), 255, "straight edge stays in place");
        assert_eq!(r.get(29, 60), 0);
        assert!(r.get(30, 30) < 255, "the corner is rounded off");
    }

    #[test]
    fn feather_contrast_and_shift_edge() {
        let m = TiledMask::rect(200, 200, 60, 60, 140, 140);
        let soft = refine_selection(
            &m,
            &RefineParams {
                feather: 8,
                ..Default::default()
            },
        );
        let e = soft.get(60, 100);
        assert!(e > 40 && e < 215, "soft edge {e}");
        // Contrast steepens the soft edge.
        let hard = refine_selection(
            &m,
            &RefineParams {
                feather: 8,
                contrast: 1.0,
                ..Default::default()
            },
        );
        for x in 40..80 {
            assert!(hard.get(x, 100) == 0 || hard.get(x, 100) == 255);
        }
        let mid = refine_selection(
            &m,
            &RefineParams {
                feather: 8,
                contrast: 0.5,
                ..Default::default()
            },
        );
        let steps = |m: &TiledMask| {
            (40..80)
                .filter(|&x| (1..255).contains(&m.get(x, 100)))
                .count()
        };
        assert!(
            steps(&mid) < steps(&soft),
            "{} < {}",
            steps(&mid),
            steps(&soft)
        );
        // Shift edge.
        let grown = refine_selection(
            &m,
            &RefineParams {
                shift: 4,
                ..Default::default()
            },
        );
        assert_eq!(grown.bounds(), Some((56, 56, 144, 144)));
        let shrunk = refine_selection(
            &m,
            &RefineParams {
                shift: -4,
                ..Default::default()
            },
        );
        assert_eq!(shrunk.bounds(), Some((64, 64, 136, 136)));
    }

    #[test]
    fn border_is_a_ring_around_the_edge() {
        let m = TiledMask::rect(200, 200, 80, 80, 120, 120);
        let r = border(&m, 4);
        assert_eq!(r.get(79, 100), 255);
        assert_eq!(r.get(78, 100), 255);
        assert_eq!(r.get(77, 100), 0);
        assert_eq!(r.get(80, 100), 255);
        assert_eq!(r.get(81, 100), 255);
        assert_eq!(r.get(82, 100), 0);
        assert_eq!(r.get(100, 100), 0, "the middle is empty");
        assert_eq!(r.get(10, 10), 0);
        assert!(border(&TiledMask::new(10, 10), 3).is_empty());
    }

    /// Linear-light premultiplied pixels from straight sRGB bytes.
    fn px(c: [u8; 3]) -> [f32; 4] {
        let l = |v: u8| nvp_color::srgb_to_linear(f32::from(v) / 255.0);
        [l(c[0]), l(c[1]), l(c[2]), 1.0]
    }

    #[test]
    fn colour_range_by_sample_hue_and_tone() {
        let cols = [
            [255, 0, 0],
            [200, 30, 20],
            [0, 255, 0],
            [255, 255, 0],
            [0, 0, 255],
            [128, 128, 128],
            [10, 10, 10],
            [245, 245, 245],
        ];
        let p: Vec<_> = cols.iter().map(|c| px(*c)).collect();
        let near = colour_range(&p, 8, 1, RangeTarget::Sampled([255, 0, 0]), 0);
        assert_eq!(near.get(0, 0), 255);
        assert_eq!(near.get(1, 0), 0, "fuzziness 0 means exact");
        let loose = colour_range(&p, 8, 1, RangeTarget::Sampled([255, 0, 0]), 60);
        assert!(loose.get(1, 0) > 0, "a near red is caught");
        assert_eq!(loose.get(2, 0), 0);
        assert_eq!(loose.get(4, 0), 0);

        let reds = colour_range(&p, 8, 1, RangeTarget::Hue(HueBand::Reds), 40);
        assert_eq!(reds.get(0, 0), 255);
        assert!(reds.get(1, 0) > 200);
        assert_eq!(reds.get(2, 0), 0);
        assert_eq!(reds.get(5, 0), 0, "grey has no hue");
        let yellows = colour_range(&p, 8, 1, RangeTarget::Hue(HueBand::Yellows), 40);
        assert_eq!(yellows.get(3, 0), 255);
        assert_eq!(yellows.get(0, 0), 0);
        let blues = colour_range(&p, 8, 1, RangeTarget::Hue(HueBand::Blues), 40);
        assert_eq!(blues.get(4, 0), 255);

        let sh = select_by_tone(&p, 8, 1, Tone::Shadows, 40);
        let mid = select_by_tone(&p, 8, 1, Tone::Midtones, 40);
        let hi = select_by_tone(&p, 8, 1, Tone::Highlights, 40);
        assert_eq!(sh.get(6, 0), 255);
        assert_eq!(sh.get(7, 0), 0);
        assert_eq!(hi.get(7, 0), 255);
        assert_eq!(hi.get(6, 0), 0);
        assert_eq!(mid.get(5, 0), 255);
        assert_eq!(mid.get(6, 0), 0);
        assert_eq!(mid.get(7, 0), 0);
    }

    #[test]
    fn transparent_pixels_are_never_selected_and_alpha_follows_opacity() {
        let p = vec![[0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.5]];
        let m = colour_range(&p, 2, 1, RangeTarget::Tone(Tone::Shadows), 100);
        assert_eq!(m.get(0, 0), 0);
        assert!(m.get(1, 0) > 100 && m.get(1, 0) < 140);
        let a = alpha_mask(&p, 2, 1);
        assert_eq!((a.get(0, 0), a.get(1, 0)), (0, 128));
    }

    #[test]
    fn tracing_a_rectangle_gives_one_loop_around_it() {
        let m = TiledMask::rect(50, 50, 10, 10, 30, 20);
        let loops = trace_outline(&m, 128);
        assert_eq!(loops.len(), 1);
        let l = &loops[0];
        let (x0, x1) = l
            .iter()
            .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
        let (y0, y1) = l
            .iter()
            .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
        // The line runs along the pixel borders of the rectangle.
        assert!(
            (x0 - 10.0).abs() < 0.1 && (x1 - 30.0).abs() < 0.1,
            "{x0} {x1}"
        );
        assert!(
            (y0 - 10.0).abs() < 0.1 && (y1 - 20.0).abs() < 0.1,
            "{y0} {y1}"
        );
        let simple = simplify_loop(l, 0.6);
        assert_eq!(
            simple.len(),
            4,
            "a rectangle needs four corners: {simple:?}"
        );
    }

    #[test]
    fn tracing_finds_holes_islands_and_the_canvas_edge() {
        let mut m = TiledMask::rect(60, 60, 5, 5, 40, 40);
        m.combine(&TiledMask::rect(60, 60, 15, 15, 25, 25), SelectOp::Subtract);
        m.combine(&TiledMask::rect(60, 60, 45, 45, 55, 55), SelectOp::Add);
        assert_eq!(trace_outline(&m, 128).len(), 3, "outside, hole, island");
        // A selection touching the canvas edge still closes.
        let all = TiledMask::all(20, 20);
        assert_eq!(trace_outline(&all, 128).len(), 1);
        assert!(trace_outline(&TiledMask::new(10, 10), 128).is_empty());
        // The two diagonal pixels of a saddle make two loops, not one figure eight.
        let mut d = TiledMask::new(10, 10);
        d.set(3, 3, 255);
        d.set(4, 4, 255);
        assert_eq!(trace_outline(&d, 128).len(), 2);
    }

    #[test]
    fn trace_gives_back_about_the_same_area() {
        let m = TiledMask::ellipse(100, 100, 20.0, 30.0, 80.0, 70.0);
        let loops = trace_outline(&m, 128);
        assert_eq!(loops.len(), 1);
        let l = &loops[0];
        let mut a = 0.0f32;
        for i in 0..l.len() {
            let (p, q) = (l[i], l[(i + 1) % l.len()]);
            a += p.0 * q.1 - q.0 * p.1;
        }
        let area = a.abs() / 2.0;
        let mask_area = sum(&m) as f32 / 255.0;
        assert!(
            (area - mask_area).abs() / mask_area < 0.03,
            "{area} vs {mask_area}"
        );
    }

    fn eq_masks(a: &TiledMask, b: &TiledMask) -> bool {
        (0..a.height()).all(|y| (0..a.width()).all(|x| a.get(x, y) == b.get(x, y)))
    }

    #[test]
    fn transform_identity_and_whole_moves_are_exact() {
        let m = TiledMask::ellipse(90, 70, 10.0, 12.0, 50.0, 40.0);
        let same = transform_mask(&m, Transform::IDENTITY).unwrap();
        assert!(eq_masks(&m, &same));
        let moved = transform_mask(&m, Transform::translate(7.0, -3.0)).unwrap();
        for (x, y) in [(30u32, 25u32), (20, 20), (45, 30)] {
            assert_eq!(moved.get(x + 7, y - 3), m.get(x, y));
        }
        // The general path with a fractional matrix that is really the identity.
        let t = selection_matrix((10.0, 12.0, 40.0, 28.0), 10.0, 12.0, 40.0, 28.0, 0.0).unwrap();
        assert!(eq_masks(&m, &transform_mask(&m, t).unwrap()));
    }

    #[test]
    fn transform_quarter_turn_is_exact() {
        let m = TiledMask::rect(100, 100, 10, 20, 40, 30); // 30 wide, 10 tall
        let t = Transform::rotate_about(90.0, (50.0, 50.0));
        let r = transform_mask(&m, t).unwrap();
        // (x, y) -> (100 - y, x): the box becomes x 70..80, y 10..40.
        assert_eq!(r.bounds(), Some((70, 10, 80, 40)));
        assert_eq!(r.get(75, 25), 255);
        assert_eq!(r.get(69, 25), 0);
        assert_eq!(sum_of(&r), sum_of(&m));
    }

    fn sum_of(m: &TiledMask) -> u64 {
        let mut s = 0u64;
        for y in 0..m.height() {
            for x in 0..m.width() {
                s += u64::from(m.get(x, y));
            }
        }
        s
    }

    #[test]
    fn transform_scale_up_and_back_stays_close() {
        let m = TiledMask::rect(200, 200, 60, 60, 100, 100);
        let up = selection_matrix((60.0, 60.0, 40.0, 40.0), 40.0, 40.0, 80.0, 80.0, 0.0).unwrap();
        let big = transform_mask(&m, up).unwrap();
        assert_eq!(big.get(80, 80), 255);
        assert_eq!(big.get(117, 117), 255);
        assert_eq!(big.get(30, 30), 0);
        let down = selection_matrix((40.0, 40.0, 80.0, 80.0), 60.0, 60.0, 40.0, 40.0, 0.0).unwrap();
        let back = transform_mask(&big, down).unwrap();
        let wrong = (0..200u32)
            .flat_map(|y| (0..200u32).map(move |x| (x, y)))
            .filter(|&(x, y)| back.get(x, y).abs_diff(m.get(x, y)) > 128)
            .count();
        assert!(wrong <= 8, "{wrong} pixels differ a lot");
        let area = sum_of(&back) as f64 / 255.0;
        assert!((area - 1600.0).abs() < 60.0, "area {area}");
    }

    #[test]
    fn transform_hostile_values_clamp_or_refuse() {
        let b = (10.0, 10.0, 20.0, 20.0);
        assert!(selection_matrix(b, f32::NAN, 0.0, 5.0, 5.0, 0.0).is_none());
        assert!(selection_matrix(b, 0.0, 0.0, f32::INFINITY, 5.0, 0.0).is_none());
        assert!(selection_matrix((0.0, 0.0, 0.0, 5.0), 0.0, 0.0, 5.0, 5.0, 0.0).is_none());
        // Zero and huge sizes are clamped, not rejected.
        let t = selection_matrix(b, 0.0, 0.0, 0.0, 1.0e12, 720.0).unwrap();
        assert!(t.params().iter().all(|v| v.is_finite()));
        let m = TiledMask::rect(64, 64, 10, 10, 30, 30);
        assert!(transform_mask(&m, t).is_some_and(|r| r.width() == 64));
        let flat = Transform {
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            tx: 1.5,
            ty: 0.0,
        };
        assert!(transform_mask(&m, flat).is_none());
        let bad = Transform {
            a: f32::NAN,
            ..Transform::IDENTITY
        };
        assert!(transform_mask(&m, bad).is_none());
        // Far off the canvas: an empty result, no panic.
        let off = Transform::translate(5.5e5, 0.5);
        assert!(transform_mask(&m, off).unwrap().is_empty());
    }
}
