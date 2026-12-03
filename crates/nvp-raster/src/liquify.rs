//! Liquify: a coarse displacement field pushed around by brush dabs, and the resampler that
//! turns "original pixels + field" into the warped picture.
//!
//! The field is a grid of `(dx, dy)` vectors, one vertex per `cell` pixels of the layer. It is
//! a BACKWARD map: the output pixel at `p` shows the original at `p + d(p)`. Pushing content
//! to the right therefore stores a negative `dx`. The picture is always recomputed from the
//! untouched original, so many dabs do not blur it more and more. Dabs are plain functions of
//! the field, which makes them testable without any picture.
//!
//! Algorithms: forward-warp / twirl / pinch / bloat brushes as in the classic liquify
//! description (displacement mesh edited by a smooth radial falloff); resampling is plain
//! bilinear interpolation on premultiplied colour (textbook).

use crate::clone::read;
use nvp_core::{Depth, TiledImage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquifyMode {
    /// Pixels follow the brush along its path.
    Push,
    /// Content turns clockwise around the brush centre.
    TwirlCw,
    /// Content turns counter-clockwise.
    TwirlCcw,
    /// Content shrinks towards the brush centre.
    Pucker,
    /// Content grows away from the brush centre.
    Bloat,
    /// Brings the field back towards "no distortion".
    Reconstruct,
    /// Protects the area: later dabs cannot move it.
    Freeze,
    /// Removes protection again.
    Thaw,
}

impl LiquifyMode {
    pub const ALL: [LiquifyMode; 8] = [
        LiquifyMode::Push,
        LiquifyMode::TwirlCw,
        LiquifyMode::TwirlCcw,
        LiquifyMode::Pucker,
        LiquifyMode::Bloat,
        LiquifyMode::Reconstruct,
        LiquifyMode::Freeze,
        LiquifyMode::Thaw,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LiquifyMode::Push => "Push",
            LiquifyMode::TwirlCw => "Twirl clockwise",
            LiquifyMode::TwirlCcw => "Twirl counter-clockwise",
            LiquifyMode::Pucker => "Pucker",
            LiquifyMode::Bloat => "Bloat",
            LiquifyMode::Reconstruct => "Reconstruct",
            LiquifyMode::Freeze => "Freeze",
            LiquifyMode::Thaw => "Thaw",
        }
    }

    /// The name used by the agent API.
    pub fn code(self) -> &'static str {
        match self {
            LiquifyMode::Push => "push",
            LiquifyMode::TwirlCw => "twirl_cw",
            LiquifyMode::TwirlCcw => "twirl_ccw",
            LiquifyMode::Pucker => "pucker",
            LiquifyMode::Bloat => "bloat",
            LiquifyMode::Reconstruct => "reconstruct",
            LiquifyMode::Freeze => "freeze",
            LiquifyMode::Thaw => "thaw",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == s)
    }
}

/// The displacement field of one layer.
#[derive(Clone, Debug)]
pub struct DisplacementMap {
    cell: f32,
    nx: usize,
    ny: usize,
    /// Backward offsets, row-major, `nx * ny` vertices.
    d: Vec<[f32; 2]>,
    /// Frozen share 0..1 per vertex.
    frozen: Vec<f32>,
}

const MAX_VERTICES: usize = 1_500_000;

impl DisplacementMap {
    /// A field for a `width` x `height` picture, one vertex per `cell` pixels (made coarser
    /// when the picture is so big that the field would hold over 1.5 million vertices).
    pub fn new(width: u32, height: u32, cell: u32) -> Self {
        let mut cell = cell.max(1) as f32;
        let count = |c: f32| {
            let nx = (width as f32 / c).ceil() as usize + 1;
            let ny = (height as f32 / c).ceil() as usize + 1;
            (nx, ny)
        };
        let (mut nx, mut ny) = count(cell);
        while nx * ny > MAX_VERTICES {
            cell *= 1.5;
            (nx, ny) = count(cell);
        }
        Self {
            cell,
            nx,
            ny,
            d: vec![[0.0; 2]; nx * ny],
            frozen: vec![0.0; nx * ny],
        }
    }

    pub fn cell(&self) -> f32 {
        self.cell
    }

    /// True while no vertex is displaced.
    pub fn is_zero(&self) -> bool {
        self.d.iter().all(|v| v[0] == 0.0 && v[1] == 0.0)
    }

    /// Sets every offset back to zero (the freeze mask stays).
    pub fn clear(&mut self) {
        self.d.iter_mut().for_each(|v| *v = [0.0; 2]);
    }

    /// The offset at the vertex `(i, j)`.
    pub fn vertex(&self, i: usize, j: usize) -> [f32; 2] {
        self.d[j.min(self.ny - 1) * self.nx + i.min(self.nx - 1)]
    }

    /// The largest offset length of any vertex.
    pub fn max_offset(&self) -> f32 {
        self.d
            .iter()
            .map(|v| (v[0] * v[0] + v[1] * v[1]).sqrt())
            .fold(0.0, f32::max)
    }

    /// The (bilinearly interpolated) offset at a picture point.
    pub fn sample(&self, x: f32, y: f32) -> [f32; 2] {
        let gx = (x / self.cell).clamp(0.0, (self.nx - 1) as f32);
        let gy = (y / self.cell).clamp(0.0, (self.ny - 1) as f32);
        let (i, j) = (gx.floor() as usize, gy.floor() as usize);
        let (fx, fy) = (gx - i as f32, gy - j as f32);
        let a = self.vertex(i, j);
        let b = self.vertex(i + 1, j);
        let c = self.vertex(i, j + 1);
        let e = self.vertex(i + 1, j + 1);
        let mix = |k: usize| {
            let top = a[k] + (b[k] - a[k]) * fx;
            let bot = c[k] + (e[k] - c[k]) * fx;
            top + (bot - top) * fy
        };
        [mix(0), mix(1)]
    }

    /// One brush dab centred on (`cx`, `cy`) with `radius` (pixels). `amount` is 0..1 (how
    /// strong), `dir` the pointer movement since the last dab (used by Push only).
    pub fn dab(
        &mut self,
        mode: LiquifyMode,
        cx: f32,
        cy: f32,
        radius: f32,
        amount: f32,
        dir: (f32, f32),
    ) {
        let radius = radius.max(0.5);
        let amount = amount.clamp(0.0, 1.0);
        let i0 = (((cx - radius) / self.cell).floor().max(0.0)) as usize;
        let j0 = (((cy - radius) / self.cell).floor().max(0.0)) as usize;
        let i1 = ((((cx + radius) / self.cell).ceil()).max(0.0) as usize).min(self.nx - 1);
        let j1 = ((((cy + radius) / self.cell).ceil()).max(0.0) as usize).min(self.ny - 1);
        if mode == LiquifyMode::Push {
            self.push_dab(cx, cy, radius, amount, dir, (i0, j0, i1, j1));
            return;
        }
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (px, py) = (i as f32 * self.cell, j as f32 * self.cell);
                let (vx, vy) = (px - cx, py - cy);
                let t = (vx * vx + vy * vy).sqrt() / radius;
                if t >= 1.0 {
                    continue;
                }
                let falloff = (1.0 - t * t) * (1.0 - t * t);
                let w = falloff * amount;
                let idx = j * self.nx + i;
                match mode {
                    LiquifyMode::Freeze => {
                        self.frozen[idx] = (self.frozen[idx] + w).min(1.0);
                        continue;
                    }
                    LiquifyMode::Thaw => {
                        self.frozen[idx] = (self.frozen[idx] - w).max(0.0);
                        continue;
                    }
                    _ => {}
                }
                let free = 1.0 - self.frozen[idx];
                if free <= 0.0 {
                    continue;
                }
                let v = &mut self.d[idx];
                match mode {
                    LiquifyMode::Push => {}
                    LiquifyMode::TwirlCw | LiquifyMode::TwirlCcw => {
                        let sign = if mode == LiquifyMode::TwirlCw {
                            -1.0
                        } else {
                            1.0
                        };
                        let a = sign * 0.2 * w * free;
                        let (s, c) = a.sin_cos();
                        // The sample position is the vertex turned the other way.
                        v[0] += vx * c - vy * s - vx;
                        v[1] += vx * s + vy * c - vy;
                    }
                    LiquifyMode::Pucker => {
                        v[0] += vx * 0.12 * w * free;
                        v[1] += vy * 0.12 * w * free;
                    }
                    LiquifyMode::Bloat => {
                        v[0] -= vx * 0.12 * w * free;
                        v[1] -= vy * 0.12 * w * free;
                    }
                    LiquifyMode::Reconstruct => {
                        let k = (1.0 - 0.3 * w * free).clamp(0.0, 1.0);
                        v[0] *= k;
                        v[1] *= k;
                    }
                    LiquifyMode::Freeze | LiquifyMode::Thaw => {}
                }
            }
        }
    }

    /// Push: the content under the brush moves by `dir` times the weight. The move is COMPOSED
    /// with the field so far (the new field at `p` is the old field read at `p - u` minus `u`),
    /// so content that is being pushed keeps following the brush instead of stopping after a
    /// fixed distance. The weight is the falloff times the square root of `amount`: half
    /// strength already moves the middle of the brush at 70 % of the pointer's speed, full
    /// strength drags it along with the pointer.
    fn push_dab(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        amount: f32,
        dir: (f32, f32),
        (i0, j0, i1, j1): (usize, usize, usize, usize),
    ) {
        if amount <= 0.0 || (dir.0 == 0.0 && dir.1 == 0.0) {
            return;
        }
        let gain = amount.sqrt();
        let mut changed = Vec::new();
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (px, py) = (i as f32 * self.cell, j as f32 * self.cell);
                let (vx, vy) = (px - cx, py - cy);
                let t = (vx * vx + vy * vy).sqrt() / radius;
                if t >= 1.0 {
                    continue;
                }
                let idx = j * self.nx + i;
                let free = 1.0 - self.frozen[idx];
                if free <= 0.0 {
                    continue;
                }
                let w = (1.0 - t * t) * (1.0 - t * t) * gain * free;
                let u = (dir.0 * w, dir.1 * w);
                let old = self.sample(px - u.0, py - u.1);
                changed.push((idx, [old[0] - u.0, old[1] - u.1]));
            }
        }
        for (idx, v) in changed {
            self.d[idx] = v;
        }
    }

    /// Dabs along the straight path from `from` to `to`, spaced a fifth of the radius apart;
    /// a path of no length makes one dab (so twirl and pucker work while holding still).
    /// Push gets the share of the movement that belongs to each dab.
    pub fn stroke_segment(
        &mut self,
        mode: LiquifyMode,
        from: (f32, f32),
        to: (f32, f32),
        radius: f32,
        amount: f32,
    ) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = (dx * dx + dy * dy).sqrt();
        let spacing = (radius * 0.2).max(1.0);
        let n = ((len / spacing).ceil() as usize).max(1);
        let step = (dx / n as f32, dy / n as f32);
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let c = (from.0 + dx * t, from.1 + dy * t);
            self.dab(mode, c.0, c.1, radius, amount, step);
        }
    }
}

/// A pixel as premultiplied floats (colour times alpha, alpha).
fn premul(p: [f32; 4]) -> [f32; 4] {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

/// The original at a fractional position, bilinear on premultiplied colour; outside the
/// picture there is nothing (transparent).
fn bilinear(src: &TiledImage, x: f32, y: f32) -> [f32; 4] {
    let (w, h) = (i64::from(src.width()), i64::from(src.height()));
    let (fx, fy) = (x - 0.5, y - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let mut acc = [0.0f32; 4];
    for (ox, oy, wgt) in [
        (0, 0, (1.0 - tx) * (1.0 - ty)),
        (1, 0, tx * (1.0 - ty)),
        (0, 1, (1.0 - tx) * ty),
        (1, 1, tx * ty),
    ] {
        if wgt <= 0.0 {
            continue;
        }
        let (px, py) = (x0 + ox, y0 + oy);
        if px < 0 || py < 0 || px >= w || py >= h {
            continue;
        }
        let p = premul(read(src, px as u32, py as u32));
        for c in 0..4 {
            acc[c] += p[c] * wgt;
        }
    }
    if acc[3] <= 0.0 {
        return [0.0; 4];
    }
    [
        acc[0] / acc[3],
        acc[1] / acc[3],
        acc[2] / acc[3],
        acc[3].min(1.0),
    ]
}

/// The warped pixel at (`x`, `y`): the original itself when the field is zero there.
pub fn warped_pixel(src: &TiledImage, map: &DisplacementMap, x: u32, y: u32) -> [f32; 4] {
    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
    let d = map.sample(fx, fy);
    if d[0] == 0.0 && d[1] == 0.0 {
        return read(src, x, y);
    }
    bilinear(src, fx + d[0], fy + d[1])
}

/// A pixel rectangle `(x0, y0, x1, y1)`, end exclusive.
pub type Rect = (u32, u32, u32, u32);

/// The warped pixels of a rectangle (row-major), clipped to the picture; returns the clipped
/// rectangle with them.
pub fn render_rect(src: &TiledImage, map: &DisplacementMap, rect: Rect) -> (Rect, Vec<[f32; 4]>) {
    let x1 = rect.2.min(src.width());
    let y1 = rect.3.min(src.height());
    let (x0, y0) = (rect.0.min(x1), rect.1.min(y1));
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    if w == 0 || h == 0 {
        return ((x0, y0, x1, y1), Vec::new());
    }
    let px = crate::par::par_map(w, h, |i, j| {
        warped_pixel(src, map, x0 + i as u32, y0 + j as u32)
    });
    ((x0, y0, x1, y1), px)
}

/// Writes the warped picture of a rectangle into `dst` (a copy of `src`), changing only pixels
/// that differ and calling `touch(dst, tile)` before the first write to a tile. A selection
/// limits the change (a share between 0 and 255 mixes warped and original).
pub fn apply_rect(
    src: &TiledImage,
    dst: &mut TiledImage,
    map: &DisplacementMap,
    selection: Option<&nvp_core::TiledMask>,
    rect: Rect,
    mut touch: impl FnMut(&TiledImage, (u32, u32)),
) {
    use crate::clone::{quantise, write};
    use nvp_core::TILE_SIZE;
    let ((x0, y0, x1, _), px) = render_rect(src, map, rect);
    if px.is_empty() {
        return;
    }
    let w = (x1 - x0) as usize;
    let depth: Depth = dst.depth();
    for (n, warped) in px.into_iter().enumerate() {
        let (x, y) = (x0 + (n % w) as u32, y0 + (n / w) as u32);
        let mut out = warped;
        if let Some(m) = selection {
            let s = f32::from(m.get(x, y)) / 255.0;
            if s < 1.0 {
                let o = read(src, x, y);
                let (po, pw) = (premul(o), premul(warped));
                let mix: [f32; 4] = std::array::from_fn(|c| po[c] + (pw[c] - po[c]) * s);
                out = if mix[3] <= 0.0 {
                    [0.0; 4]
                } else {
                    [mix[0] / mix[3], mix[1] / mix[3], mix[2] / mix[3], mix[3]]
                };
            }
        }
        let cur = read(dst, x, y);
        if quantise(depth, out) == quantise(depth, cur) {
            continue;
        }
        touch(dst, (x / TILE_SIZE, y / TILE_SIZE));
        write(dst, x, y, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot_image(size: u32, at: (u32, u32)) -> TiledImage {
        let mut img = TiledImage::new(size, size);
        img.set_pixel(at.0, at.1, [255, 255, 255, 255]);
        img
    }

    fn centroid(img: &TiledImage) -> (f32, f32, f32) {
        let (mut sx, mut sy, mut sum) = (0.0, 0.0, 0.0);
        for y in 0..img.height() {
            for x in 0..img.width() {
                let a = f32::from(img.pixel(x, y)[3]);
                sx += a * (x as f32 + 0.5);
                sy += a * (y as f32 + 0.5);
                sum += a;
            }
        }
        (sx / sum, sy / sum, sum)
    }

    fn run(img: &TiledImage, map: &DisplacementMap) -> TiledImage {
        let mut out = img.clone();
        apply_rect(img, &mut out, map, None, (0, 0, 1000, 1000), |_, _| {});
        out
    }

    #[test]
    fn zero_field_changes_nothing() {
        let img = dot_image(40, (20, 20));
        let map = DisplacementMap::new(40, 40, 4);
        assert!(map.is_zero());
        let mut touched = 0;
        let mut out = img.clone();
        apply_rect(&img, &mut out, &map, None, (0, 0, 40, 40), |_, _| {
            touched += 1;
        });
        assert_eq!(touched, 0);
        assert_eq!(out.pixel(20, 20), [255, 255, 255, 255]);
    }

    #[test]
    fn zero_strength_dabs_change_nothing() {
        let mut map = DisplacementMap::new(40, 40, 4);
        for m in LiquifyMode::ALL {
            map.dab(m, 20.0, 20.0, 15.0, 0.0, (5.0, 0.0));
        }
        assert!(map.is_zero());
    }

    #[test]
    fn push_moves_pixels_along_the_stroke() {
        let img = dot_image(60, (28, 30));
        let mut map = DisplacementMap::new(60, 60, 2);
        map.stroke_segment(LiquifyMode::Push, (22.0, 30.0), (34.0, 30.0), 16.0, 1.0);
        let out = run(&img, &map);
        let (cx, cy, sum) = centroid(&out);
        assert!(sum > 0.0);
        assert!(cx > 28.5 + 2.0, "dot should have moved right: {cx}");
        assert!((cy - 30.5).abs() < 1.0, "no vertical drift: {cy}");
    }

    #[test]
    fn pucker_pulls_and_bloat_pushes_away_from_the_centre() {
        let img = dot_image(60, (36, 30)); // 6 px right of the centre (30, 30)
        for (mode, sign) in [(LiquifyMode::Pucker, -1.0), (LiquifyMode::Bloat, 1.0)] {
            let mut map = DisplacementMap::new(60, 60, 2);
            for _ in 0..6 {
                map.dab(mode, 30.5, 30.5, 20.0, 1.0, (0.0, 0.0));
            }
            let (cx, _, sum) = centroid(&run(&img, &map));
            assert!(sum > 0.0);
            assert!(
                (cx - 36.5) * sign > 0.5,
                "{mode:?}: dot at {cx} should move {sign} from 36.5"
            );
        }
    }

    #[test]
    fn twirl_rotates_and_the_two_directions_are_opposite() {
        let img = dot_image(60, (36, 30)); // on the +x axis of the centre
        let mut ys = Vec::new();
        for mode in [LiquifyMode::TwirlCw, LiquifyMode::TwirlCcw] {
            let mut map = DisplacementMap::new(60, 60, 2);
            for _ in 0..4 {
                map.dab(mode, 30.5, 30.5, 22.0, 1.0, (0.0, 0.0));
            }
            ys.push(centroid(&run(&img, &map)).1 - 30.5);
        }
        // Clockwise on screen (y down) takes the +x axis towards +y.
        assert!(ys[0] > 0.5, "cw: {}", ys[0]);
        assert!(ys[1] < -0.5, "ccw: {}", ys[1]);
    }

    #[test]
    fn reconstruct_decays_the_offsets() {
        let mut map = DisplacementMap::new(60, 60, 2);
        map.stroke_segment(LiquifyMode::Push, (20.0, 30.0), (40.0, 30.0), 16.0, 1.0);
        let before = map.max_offset();
        assert!(before > 1.0);
        for _ in 0..40 {
            map.dab(LiquifyMode::Reconstruct, 30.0, 30.0, 30.0, 1.0, (0.0, 0.0));
        }
        assert!(
            map.max_offset() < before * 0.1,
            "{} vs {before}",
            map.max_offset()
        );
    }

    #[test]
    fn frozen_areas_stay_put_and_thaw_releases_them() {
        let mut map = DisplacementMap::new(60, 60, 2);
        for _ in 0..4 {
            map.dab(LiquifyMode::Freeze, 30.0, 30.0, 25.0, 1.0, (0.0, 0.0));
        }
        map.stroke_segment(LiquifyMode::Push, (25.0, 30.0), (35.0, 30.0), 10.0, 1.0);
        assert!(map.is_zero(), "frozen vertices must not move");
        for _ in 0..6 {
            map.dab(LiquifyMode::Thaw, 30.0, 30.0, 25.0, 1.0, (0.0, 0.0));
        }
        map.stroke_segment(LiquifyMode::Push, (25.0, 30.0), (35.0, 30.0), 10.0, 1.0);
        assert!(!map.is_zero());
    }

    #[test]
    fn a_cleared_field_gives_the_original_back_exactly() {
        let mut img = TiledImage::new(30, 30);
        for y in 0..30 {
            for x in 0..30 {
                img.set_pixel(x, y, [(x * 8) as u8, (y * 8) as u8, 77, 255]);
            }
        }
        let mut map = DisplacementMap::new(30, 30, 2);
        map.stroke_segment(LiquifyMode::Push, (5.0, 15.0), (25.0, 15.0), 10.0, 0.8);
        map.clear();
        let out = run(&img, &map);
        for y in 0..30 {
            for x in 0..30 {
                assert_eq!(out.pixel(x, y), img.pixel(x, y));
            }
        }
    }

    #[test]
    fn warping_keeps_sixteen_bit_precision_and_float_values() {
        let mut deep = TiledImage::new_deep(20, 20);
        deep.set_pixel16(10, 10, [1000, 2000, 3000, 65535]);
        let mut map = DisplacementMap::new(20, 20, 2);
        map.stroke_segment(LiquifyMode::Push, (6.0, 10.0), (14.0, 10.0), 10.0, 1.0);
        let (_, px) = render_rect(&deep, &map, (0, 0, 20, 20));
        assert!(px.iter().any(|p| p[3] > 0.0));
        let mut fl = TiledImage::new_float(20, 20);
        fl.set_pixel_f32(10, 10, [4.0, 2.0, 1.0, 1.0]);
        let (_, px) = render_rect(&fl, &map, (0, 0, 20, 20));
        let best = px.iter().map(|p| p[0]).fold(0.0, f32::max);
        assert!(best > 1.5, "float values above white survive: {best}");
    }

    #[test]
    fn selection_limits_the_change() {
        let img = dot_image(60, (28, 30));
        let mut map = DisplacementMap::new(60, 60, 2);
        map.stroke_segment(LiquifyMode::Push, (22.0, 30.0), (34.0, 30.0), 16.0, 1.0);
        let mask = nvp_core::TiledMask::new(60, 60); // nothing selected
        let mut out = img.clone();
        apply_rect(&img, &mut out, &map, Some(&mask), (0, 0, 60, 60), |_, _| {});
        assert_eq!(out.pixel(28, 30), [255, 255, 255, 255]);
    }

    #[test]
    fn half_strength_push_drags_content_well_past_a_fixed_offset() {
        // A bar 20 px wide, a brush of radius 24 at strength 0.5 dragged 140 px across it in
        // 10 px steps (what the canvas sends with the default settings). The old additive push
        // stopped every point after about half a radius (the bar moved 12.7 px); the composed
        // push keeps the content under the brush moving.
        let mut img = TiledImage::new(600, 400);
        img.fill_rect(290, 100, 20, 200, [255, 0, 0, 255]);
        let mut map = DisplacementMap::new(600, 400, 4);
        let mut from = (236.0f32, 200.0f32);
        for k in 1..=14 {
            let to = (236.0 + 10.0 * k as f32, 200.0);
            map.stroke_segment(LiquifyMode::Push, from, to, 24.0, 0.5);
            from = to;
        }
        let out = run(&img, &map);
        let (mut sx, mut n) = (0.0, 0.0);
        for x in 0..600 {
            let a = f32::from(out.pixel(x, 200)[3]);
            sx += a * (x as f32 + 0.5);
            n += a;
        }
        let moved = sx / n - 300.0;
        assert!(moved > 30.0, "the bar moved only {moved} px");
        // Rows outside the brush stay.
        assert_eq!(out.pixel(295, 150), [255, 0, 0, 255]);
    }
}
