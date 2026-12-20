//! Closed loops in quick mask mode: a stroke that ends back near where it started also fills
//! what it encloses (an Eraser stroke clears it), in the stroke's own undo step.
//!
//! Whether a stroke is a loop is judged in SCREEN points, so it feels the same at every zoom:
//! the stroke must be long enough, reach far enough from its start, enclose enough area, be
//! round enough (a zig-zag scribble that happens to end at its start encloses almost nothing)
//! and end within a small gap of its start. A dab, a short stroke or a scribble never counts.

use nvp_core::{LayerMask, MaskRecorder, TILE_SIZE, Transform};

/// The end may be this far from the start (screen points), plus the brush radius on screen.
pub const CLOSE_GAP: f32 = 24.0;
/// ... but never more than this share of how far the stroke went from its start.
pub const GAP_SHARE: f32 = 0.35;
/// The stroke must be at least this long (screen points).
pub const MIN_LENGTH: f32 = 120.0;
/// Some point of the stroke must be at least this far from its start (screen points).
pub const MIN_REACH: f32 = 40.0;
/// The loop must enclose at least this much (square screen points: about 40 x 40).
pub const MIN_AREA: f32 = 1600.0;
/// Roundness 4 pi area / length^2 (1 for a circle, 0.79 for a square, about 0.12 for a loop
/// twenty times longer than wide); scribbles stay far below.
pub const MIN_ROUNDNESS: f32 = 0.1;
/// Points kept per stroke; longer strokes keep every other point.
pub const MAX_POINTS: usize = 20_000;

/// What the stroke so far looks like as a loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Judge {
    /// Releasing now would fill the loop.
    pub closes: bool,
    /// Length of the stroke in screen points.
    pub length: f32,
    /// The largest gap between end and start that still closes (canvas pixels).
    pub gap_canvas: f32,
}

/// Judges a stroke given as canvas points. `scale` = screen points per canvas pixel,
/// `radius` = brush radius in canvas pixels.
pub fn judge(points: &[(f32, f32)], scale: f32, radius: f32) -> Judge {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let radius = if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    };
    let mut length = 0.0f32;
    let mut reach = 0.0f32;
    let mut area2 = 0.0f64;
    let start = points.first().copied().unwrap_or((0.0, 0.0));
    for w in points.windows(2) {
        length += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
    }
    for p in points {
        reach = reach.max((p.0 - start.0).hypot(p.1 - start.1));
    }
    let n = points.len();
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        area2 += f64::from(a.0 - start.0) * f64::from(b.1 - start.1)
            - f64::from(b.0 - start.0) * f64::from(a.1 - start.1);
    }
    // Everything in screen points from here on.
    let length = length * scale;
    let reach = reach * scale;
    let area = (area2.abs() / 2.0) as f32 * scale * scale;
    let gap = points
        .last()
        .map_or(f32::INFINITY, |e| (e.0 - start.0).hypot(e.1 - start.1))
        * scale;
    let allowed = (CLOSE_GAP + radius * scale).min(GAP_SHARE * reach);
    let roundness = if length > 0.0 {
        4.0 * std::f32::consts::PI * area / (length * length)
    } else {
        0.0
    };
    let closes = n >= 8
        && length >= MIN_LENGTH
        && reach >= MIN_REACH
        && area >= MIN_AREA
        && roundness >= MIN_ROUNDNESS
        && gap <= allowed;
    Judge {
        closes,
        length,
        gap_canvas: allowed.max(0.0) / scale,
    }
}

/// Adds a point to a stroke's trail (canvas pixels) when it moved at least half a screen point,
/// keeping the trail at most `MAX_POINTS` long.
pub fn push_point(trail: &mut Vec<(f32, f32)>, p: (f32, f32), scale: f32) {
    if !(p.0.is_finite() && p.1.is_finite()) {
        return;
    }
    let min = 0.5 / scale.max(1e-4);
    if trail
        .last()
        .is_some_and(|l| (l.0 - p.0).hypot(l.1 - p.1) < min)
    {
        return;
    }
    if trail.len() >= MAX_POINTS {
        let mut i = 0;
        trail.retain(|_| {
            i += 1;
            i % 2 == 1
        });
    }
    trail.push(p);
}

/// Fills the inside of the closed polygon `poly` (canvas pixels, non-zero rule, pixel centres)
/// in `mask`, moving each pixel towards `value` by `strength` (0..=1). Tiles are noted in `rec`
/// before they change. Returns the canvas rectangle changed (x0, y0, x1, y1).
pub fn fill_polygon(
    mask: &mut LayerMask,
    rec: &mut MaskRecorder,
    poly: &[(f32, f32)],
    value: u8,
    strength: f32,
) -> Option<[f32; 4]> {
    let (w, h) = (mask.width(), mask.height());
    if poly.len() < 3 || w == 0 || h == 0 {
        return None;
    }
    if poly.iter().any(|p| !(p.0.is_finite() && p.1.is_finite())) {
        return None;
    }
    let s = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if s <= 0.0 {
        return None;
    }
    // Edges as (y top, y bottom, x at top, dx per y, direction).
    let mut edges: Vec<(f32, f32, f32, f32, i32)> = Vec::with_capacity(poly.len());
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        if a.1 == b.1 {
            continue;
        }
        let (top, bot, dir) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
        edges.push((top.1, bot.1, top.0, (bot.0 - top.0) / (bot.1 - top.1), dir));
    }
    if edges.is_empty() {
        return None;
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ymin = edges.iter().map(|e| e.0).fold(f32::INFINITY, f32::min);
    let ymax = edges.iter().map(|e| e.1).fold(f32::NEG_INFINITY, f32::max);
    let row0 = (ymin - 0.5).ceil().max(0.0) as u32;
    let row1 = ((ymax - 0.5).ceil().max(0.0) as u32).min(h);
    let mut next = 0usize;
    let mut active: Vec<usize> = Vec::new();
    let mut xs: Vec<(f32, i32)> = Vec::new();
    let mut changed: Option<[f32; 4]> = None;
    for y in row0..row1 {
        let yc = y as f32 + 0.5;
        while next < edges.len() && edges[next].0 <= yc {
            active.push(next);
            next += 1;
        }
        active.retain(|&i| edges[i].1 > yc);
        xs.clear();
        for &i in &active {
            let e = edges[i];
            if e.0 <= yc {
                xs.push((e.2 + (yc - e.0) * e.3, e.4));
            }
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut wind = 0;
        for k in 0..xs.len() {
            wind += xs[k].1;
            if wind == 0 || k + 1 >= xs.len() {
                continue;
            }
            let x0 = (xs[k].0 - 0.5).ceil().max(0.0);
            let x1 = (xs[k + 1].0 - 0.5).ceil().min(w as f32);
            if x1 <= x0 {
                continue;
            }
            let (x0, x1) = (x0 as u32, x1 as u32);
            fill_span(mask, rec, y, x0, x1, value, s);
            changed = Some(match changed {
                Some(c) => [
                    c[0].min(x0 as f32),
                    c[1].min(y as f32),
                    c[2].max(x1 as f32),
                    c[3].max(y as f32 + 1.0),
                ],
                None => [x0 as f32, y as f32, x1 as f32, y as f32 + 1.0],
            });
        }
    }
    changed
}

fn fill_span(
    mask: &mut LayerMask,
    rec: &mut MaskRecorder,
    y: u32,
    x0: u32,
    x1: u32,
    value: u8,
    s: f32,
) {
    let ty = y / TILE_SIZE;
    let ly = (y % TILE_SIZE) as usize;
    let mut x = x0;
    while x < x1 {
        let tx = x / TILE_SIZE;
        let end = ((tx + 1) * TILE_SIZE).min(x1);
        rec.touch(mask, (tx, ty));
        let tile = mask.tile_for_edit((tx, ty));
        let row = ly * TILE_SIZE as usize;
        for px in x..end {
            let i = row + (px % TILE_SIZE) as usize;
            let m = f32::from(tile[i]);
            tile[i] = if s >= 1.0 {
                value
            } else {
                (m + (f32::from(value) - m) * s).round().clamp(0.0, 255.0) as u8
            };
        }
        x = end;
    }
}

/// The loop and its symmetry copies, each mapped by one of `copies` (canvas maps).
pub fn with_copies(poly: &[(f32, f32)], copies: &[Transform]) -> Vec<Vec<(f32, f32)>> {
    let mut out = vec![poly.to_vec()];
    for m in copies {
        out.push(poly.iter().map(|&p| m.apply(p)).collect());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(cx: f32, cy: f32, r: f32, turns: f32, n: usize) -> Vec<(f32, f32)> {
        (0..=n)
            .map(|i| {
                let a = turns * std::f32::consts::TAU * i as f32 / n as f32;
                (cx + r * a.cos(), cy + r * a.sin())
            })
            .collect()
    }

    #[test]
    fn a_round_loop_closes_and_dabs_lines_and_scribbles_do_not() {
        // A circle of radius 60 screen points at 100 %.
        assert!(judge(&circle(100.0, 100.0, 60.0, 1.0, 64), 1.0, 5.0).closes);
        // Almost round, a small gap at the end.
        assert!(judge(&circle(100.0, 100.0, 60.0, 0.95, 64), 1.0, 5.0).closes);
        // Half a circle: the end is far from the start.
        assert!(!judge(&circle(100.0, 100.0, 60.0, 0.5, 64), 1.0, 5.0).closes);
        // A dab and a short stroke.
        assert!(!judge(&[(10.0, 10.0)], 1.0, 5.0).closes);
        assert!(!judge(&[(10.0, 10.0), (40.0, 10.0), (10.0, 12.0)], 1.0, 5.0).closes);
        // A small loop: too little area and length.
        assert!(!judge(&circle(100.0, 100.0, 10.0, 1.0, 32), 1.0, 2.0).closes);
        // Out and back along the same line ends at the start but encloses nothing.
        let mut back: Vec<(f32, f32)> = (0..=40).map(|i| (i as f32 * 5.0, 50.0)).collect();
        back.extend((0..=40).rev().map(|i| (i as f32 * 5.0, 51.0)));
        assert!(!judge(&back, 1.0, 5.0).closes);
        // A zig-zag scribble that comes back to its start.
        let mut zig: Vec<(f32, f32)> = (0..30)
            .map(|i| (i as f32 * 8.0, if i % 2 == 0 { 0.0 } else { 30.0 }))
            .collect();
        zig.extend(
            (0..30)
                .rev()
                .map(|i| (i as f32 * 8.0, if i % 2 == 0 { 2.0 } else { 28.0 })),
        );
        assert!(!judge(&zig, 1.0, 3.0).closes);
    }

    #[test]
    fn the_loop_is_judged_in_screen_points() {
        // A circle of radius 20 canvas pixels is too small at 100 %, a real loop at 400 %.
        let c = circle(100.0, 100.0, 20.0, 1.0, 48);
        assert!(!judge(&c, 1.0, 2.0).closes);
        assert!(judge(&c, 4.0, 2.0).closes);
        // The allowed gap shrinks with the zoom in canvas pixels.
        let near = judge(&c, 4.0, 0.0).gap_canvas;
        let far = judge(&circle(100.0, 100.0, 200.0, 1.0, 64), 1.0, 0.0).gap_canvas;
        assert!(near < far);
        // Hostile numbers never close.
        assert!(!judge(&[(f32::NAN, 0.0); 20], f32::NAN, f32::INFINITY).closes);
    }

    #[test]
    fn the_inside_of_a_polygon_is_filled_and_noted_for_undo() {
        let mut mask = LayerMask::hide_all(600, 400);
        let mut rec = MaskRecorder::new(nvp_core::LayerId(0));
        let square = [(10.0, 10.0), (300.0, 10.0), (300.0, 300.0), (10.0, 300.0)];
        let r = fill_polygon(&mut mask, &mut rec, &square, 255, 1.0).unwrap();
        assert_eq!(r, [10.0, 10.0, 300.0, 300.0]);
        assert_eq!(mask.value(10, 10), 255);
        assert_eq!(mask.value(299, 299), 255);
        assert_eq!(mask.value(300, 300), 0);
        assert_eq!(mask.value(9, 50), 0);
        assert_eq!(
            mask.value(400, 50),
            0,
            "across a tile edge nothing else changed"
        );
        // Undo puts every tile back.
        let stroke = rec.finish(&mask).unwrap();
        stroke.revert_on(&mut mask);
        assert_eq!(mask.value(100, 100), 0);
        stroke.replay_on(&mut mask);
        assert_eq!(mask.value(100, 100), 255);
        // Clearing at half strength, and a ring (non-zero: both turns the same way fill).
        let mut rec = MaskRecorder::new(nvp_core::LayerId(0));
        fill_polygon(&mut mask, &mut rec, &square, 0, 0.5);
        assert_eq!(mask.value(100, 100), 128);
        // Off the canvas and hostile input are harmless.
        let off = [(-50.0, -50.0), (-10.0, -50.0), (-10.0, -10.0)];
        assert!(fill_polygon(&mut mask, &mut rec, &off, 255, 1.0).is_none());
        let bad = [(f32::NAN, 0.0), (1.0, 1.0), (2.0, 5.0)];
        assert!(fill_polygon(&mut mask, &mut rec, &bad, 255, 1.0).is_none());
        let huge = [(-1e9, -1e9), (1e9, -1e9), (1e9, 1e9), (-1e9, 1e9)];
        assert!(fill_polygon(&mut mask, &mut rec, &huge, 255, 1.0).is_some());
        assert_eq!(mask.value(599, 399), 255);
    }

    #[test]
    fn long_trails_keep_every_other_point() {
        let mut t = Vec::new();
        for i in 0..(MAX_POINTS + 10) {
            push_point(&mut t, (i as f32, 0.0), 1.0);
        }
        assert!(t.len() <= MAX_POINTS);
        let before = t.len();
        let near = (t.last().unwrap().0 + 0.1, 0.0);
        push_point(&mut t, near, 1.0);
        assert_eq!(
            t.len(),
            before,
            "a move under half a screen point is not kept"
        );
    }
}
