//! Draws a warped layer (`nvp_core::Warp`): the CPU answer for both compositors, which show this
//! picture instead of the layer's own pixels.
//!
//! Perspective is drawn by mapping every output pixel back through the inverse projective map;
//! a mesh by splitting the smooth surface into small triangles and filling them. Edges are
//! smoothed by taking 2 x 2 samples per pixel (1 x 1 while a point is being dragged, see
//! `set_preview`). Colour is blended on straight sRGB values weighted by alpha, like the
//! picture frames.

use nvp_core::warp::{invert3, mesh_eval, quad_homography};
use nvp_core::{Document, LayerId, Shown, TiledImage, Warp, WarpKind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static PREVIEW: AtomicBool = AtomicBool::new(false);

/// While on, warps are drawn with one sample per pixel (fast, jagged edges). The UI sets it
/// while a control point is being dragged.
pub fn set_preview(on: bool) {
    PREVIEW.store(on, Ordering::Relaxed);
}

/// Largest area of the source part that is warped, in pixels.
const MAX_SOURCE_PIXELS: u64 = 120_000_000;
/// Rows drawn by one piece of work.
const STRIP: u32 = 32;
/// Each cell of a mesh is split into this many small cells per side.
const SUBDIVISION: u32 = 12;

/// The part of the source picture that is warped, as one block.
struct Flat {
    w: i32,
    h: i32,
    data: Vec<u8>,
}

impl Flat {
    fn of(img: &TiledImage, rect: [i32; 4]) -> Option<Self> {
        let [x0, y0, w, h] = rect;
        if w < 1 || h < 1 || u64::from(w as u32) * u64::from(h as u32) > MAX_SOURCE_PIXELS {
            return None;
        }
        let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
        for (key, tile) in img.tiles() {
            let (tx0, ty0) = (
                (key.0 * nvp_core::TILE_SIZE) as i32,
                (key.1 * nvp_core::TILE_SIZE) as i32,
            );
            let ts = nvp_core::TILE_SIZE as i32;
            let (ax0, ay0) = (tx0.max(x0), ty0.max(y0));
            let (ax1, ay1) = ((tx0 + ts).min(x0 + w), (ty0 + ts).min(y0 + h));
            if ax0 >= ax1 || ay0 >= ay1 {
                continue;
            }
            let td = tile.data();
            for y in ay0..ay1 {
                let s = (((y - ty0) * ts + (ax0 - tx0)) * 4) as usize;
                let d = (((y - y0) * w + (ax0 - x0)) * 4) as usize;
                let n = ((ax1 - ax0) * 4) as usize;
                data[d..d + n].copy_from_slice(&td[s..s + n]);
            }
        }
        Some(Self { w, h, data })
    }

    /// Multiplies the alpha by the mask, `rect` being the block's place in the layer's pixels.
    fn apply_mask(&mut self, mask: &nvp_core::LayerMask, rect: [i32; 4]) {
        let [x0, y0, ..] = rect;
        let w = self.w as usize;
        for y in 0..self.h {
            for x in 0..self.w {
                let (lx, ly) = (x0 + x, y0 + y);
                let m = if lx < 0 || ly < 0 {
                    mask.default_value()
                } else {
                    mask.value(lx as u32, ly as u32)
                };
                if m == 255 {
                    continue;
                }
                let a = &mut self.data[(y as usize * w + x as usize) * 4 + 3];
                *a = ((u32::from(*a) * u32::from(m) + 127) / 255) as u8;
            }
        }
    }

    /// Bilinear sample at (`u`, `v`) in picture pixels (pixel centres at +0.5); edges repeat.
    /// Returns premultiplied colour in 0..=255 units and alpha 0..=255.
    fn sample(&self, u: f32, v: f32, smooth: bool) -> [f32; 4] {
        if !smooth {
            // The nearest pixel: with 2 x 2 samples per output pixel this is a box filter when
            // the picture shrinks and leaves it untouched when it hardly changes.
            let (x, y) = (
                (u.floor() as i32).clamp(0, self.w - 1),
                (v.floor() as i32).clamp(0, self.h - 1),
            );
            let i = ((y * self.w + x) * 4) as usize;
            let a = f32::from(self.data[i + 3]);
            return [
                f32::from(self.data[i]) * a / 255.0,
                f32::from(self.data[i + 1]) * a / 255.0,
                f32::from(self.data[i + 2]) * a / 255.0,
                a,
            ];
        }
        let (fu, fv) = (u - 0.5, v - 0.5);
        let (x0, y0) = (fu.floor(), fv.floor());
        let (tx, ty) = (fu - x0, fv - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let at = |x: i32, y: i32| {
            let (x, y) = (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1));
            let i = ((y * self.w + x) * 4) as usize;
            let a = f32::from(self.data[i + 3]);
            [
                f32::from(self.data[i]) * a / 255.0,
                f32::from(self.data[i + 1]) * a / 255.0,
                f32::from(self.data[i + 2]) * a / 255.0,
                a,
            ]
        };
        let (p00, p10, p01, p11) = (
            at(x0, y0),
            at(x0 + 1, y0),
            at(x0, y0 + 1),
            at(x0 + 1, y0 + 1),
        );
        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let top = p00[c] + (p10[c] - p00[c]) * tx;
            let bottom = p01[c] + (p11[c] - p01[c]) * tx;
            out[c] = top + (bottom - top) * ty;
        }
        out
    }
}

/// Turns an average of premultiplied samples into a straight RGBA8 pixel.
fn finish(acc: [f32; 4], n: f32) -> [u8; 4] {
    let a = acc[3] / n;
    if a < 0.5 {
        return [0; 4];
    }
    let scale = 255.0 / acc[3];
    [
        (acc[0] * scale).round().clamp(0.0, 255.0) as u8,
        (acc[1] * scale).round().clamp(0.0, 255.0) as u8,
        (acc[2] * scale).round().clamp(0.0, 255.0) as u8,
        a.round().clamp(0.0, 255.0) as u8,
    ]
}

/// What a strip of the output needs to know.
struct Job<'a> {
    flat: &'a Flat,
    frame: [i32; 4],
    samples: u32,
    /// Interpolate between pixels (the picture is enlarged) instead of taking the nearest.
    smooth: bool,
    kind: Kind,
}

enum Kind {
    /// Inverse projective map from layer coordinates to coordinates inside the source picture.
    Perspective { inv: [f64; 9], sign: f64 },
    /// Triangles: three layer-space points and three picture-space points each.
    Mesh { tris: Vec<[[f32; 2]; 6]> },
}

fn render_strip(job: &Job, row0: u32, rows: u32) -> Vec<u8> {
    let [fx, fy, fw, _] = job.frame;
    let s = job.samples;
    let n = (s * s) as f32;
    let mut out = vec![0u8; (fw as usize) * (rows as usize) * 4];
    let subs = |i: u32| (i as f32 + 0.5) / s as f32;
    match &job.kind {
        Kind::Perspective { inv, sign } => {
            let (pw, ph) = (job.flat.w as f64, job.flat.h as f64);
            for ry in 0..rows {
                for x in 0..fw as u32 {
                    let mut acc = [0.0f32; 4];
                    for sy in 0..s {
                        for sx in 0..s {
                            let px = f64::from(fx) + f64::from(x) + f64::from(subs(sx));
                            let py = f64::from(fy) + f64::from(row0 + ry) + f64::from(subs(sy));
                            let d = inv[6] * px + inv[7] * py + inv[8];
                            if d * sign <= 1e-12 {
                                continue;
                            }
                            let u = (inv[0] * px + inv[1] * py + inv[2]) / d;
                            let v = (inv[3] * px + inv[4] * py + inv[5]) / d;
                            if u < 0.0 || v < 0.0 || u >= pw || v >= ph {
                                continue;
                            }
                            let c = job.flat.sample(u as f32, v as f32, job.smooth);
                            for k in 0..4 {
                                acc[k] += c[k];
                            }
                        }
                    }
                    if acc[3] > 0.0 {
                        let i = ((ry * fw as u32 + x) * 4) as usize;
                        out[i..i + 4].copy_from_slice(&finish(acc, n));
                    }
                }
            }
        }
        Kind::Mesh { tris } => {
            let sw = (fw as u32 * s) as usize;
            let sh = (rows * s) as usize;
            let mut buf = vec![[0.0f32; 4]; sw * sh];
            let mut covered = vec![false; sw * sh];
            // Sample positions of this strip, in layer coordinates.
            let (ox, oy) = (fx as f32, fy as f32 + row0 as f32);
            for t in tris {
                let [ax, ay, bx, by, cx, cy] =
                    [t[0][0], t[0][1], t[1][0], t[1][1], t[2][0], t[2][1]];
                let (min_x, max_x) = (ax.min(bx).min(cx), ax.max(bx).max(cx));
                let (min_y, max_y) = (ay.min(by).min(cy), ay.max(by).max(cy));
                if max_y < oy || min_y > oy + rows as f32 || max_x < ox || min_x > ox + fw as f32 {
                    continue;
                }
                let det = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
                if det.abs() < 1e-9 {
                    continue;
                }
                let inv_det = 1.0 / det;
                // Range of sample indices to try.
                let sx0 = (((min_x - ox) * s as f32).floor() as i32).max(0);
                let sx1 = (((max_x - ox) * s as f32).ceil() as i32).min(sw as i32 - 1);
                let sy0 = (((min_y - oy) * s as f32).floor() as i32).max(0);
                let sy1 = (((max_y - oy) * s as f32).ceil() as i32).min(sh as i32 - 1);
                for iy in sy0..=sy1 {
                    let py = oy + (iy as f32 + 0.5) / s as f32;
                    for ix in sx0..=sx1 {
                        let px = ox + (ix as f32 + 0.5) / s as f32;
                        let l0 = ((by - cy) * (px - cx) + (cx - bx) * (py - cy)) * inv_det;
                        let l1 = ((cy - ay) * (px - cx) + (ax - cx) * (py - cy)) * inv_det;
                        let l2 = 1.0 - l0 - l1;
                        const EPS: f32 = -1e-4;
                        if l0 < EPS || l1 < EPS || l2 < EPS {
                            continue;
                        }
                        let (u, v) = (
                            l0 * t[3][0] + l1 * t[4][0] + l2 * t[5][0],
                            l0 * t[3][1] + l1 * t[4][1] + l2 * t[5][1],
                        );
                        let k = iy as usize * sw + ix as usize;
                        buf[k] = job.flat.sample(
                            u.clamp(0.0, job.flat.w as f32),
                            v.clamp(0.0, job.flat.h as f32),
                            job.smooth,
                        );
                        covered[k] = true;
                    }
                }
            }
            for ry in 0..rows as usize {
                for x in 0..fw as usize {
                    let mut acc = [0.0f32; 4];
                    for sy in 0..s as usize {
                        for sx in 0..s as usize {
                            let k = (ry * s as usize + sy) * sw + x * s as usize + sx;
                            if covered[k] {
                                for c in 0..4 {
                                    acc[c] += buf[k][c];
                                }
                            }
                        }
                    }
                    if acc[3] > 0.0 {
                        let i = (ry * fw as usize + x) * 4;
                        out[i..i + 4].copy_from_slice(&finish(acc, n));
                    }
                }
            }
        }
    }
    out
}

/// Draws the warped picture of `src` (the layer's own pixels).
pub fn render_warp(src: &TiledImage, warp: &Warp) -> Option<Shown> {
    render_warp_masked(src, warp, None)
}

/// `render_warp` for a layer with a mask: the mask (in the layer's own pixels, like the
/// picture) multiplies the alpha of the source BEFORE it is warped, so the mask bends with the
/// picture. The compositors then skip the mask of a warped layer (it is already in the
/// picture), which keeps CPU and GPU identical.
pub fn render_warp_masked(
    src: &TiledImage,
    warp: &Warp,
    mask: Option<&nvp_core::LayerMask>,
) -> Option<Shown> {
    if warp.is_triangles() {
        return crate::puppet::render_triangles(src, mask, warp, true);
    }
    let frame = warp.frame()?;
    let mut flat = Flat::of(src, warp.src)?;
    if let Some(m) = mask {
        flat.apply_mask(m, warp.src);
    }
    let [sx, sy, sw, sh] = warp.src;
    let samples = if PREVIEW.load(Ordering::Relaxed) {
        1
    } else {
        2
    };
    let kind = match &warp.kind {
        WarpKind::Perspective { corners } => {
            let from = [
                [0.0, 0.0],
                [f64::from(sw), 0.0],
                [f64::from(sw), f64::from(sh)],
                [0.0, f64::from(sh)],
            ];
            let to = corners.map(|p| [f64::from(p[0]), f64::from(p[1])]);
            let h = quad_homography(from, to)?;
            let inv = invert3(h)?;
            // Which side of the horizon the quad is on: the sign at its middle.
            let mid = [
                to.iter().map(|p| p[0]).sum::<f64>() / 4.0,
                to.iter().map(|p| p[1]).sum::<f64>() / 4.0,
            ];
            let sign = (inv[6] * mid[0] + inv[7] * mid[1] + inv[8]).signum();
            Kind::Perspective { inv, sign }
        }
        WarpKind::Mesh { cols, rows, points } => {
            let (nu, nv) = ((cols - 1) * SUBDIVISION, (rows - 1) * SUBDIVISION);
            let mut verts = Vec::with_capacity(((nu + 1) * (nv + 1)) as usize);
            for j in 0..=nv {
                for i in 0..=nu {
                    let (gu, gv) = (i as f32 / SUBDIVISION as f32, j as f32 / SUBDIVISION as f32);
                    let p = mesh_eval(points, *cols, *rows, gu, gv);
                    let uv = [
                        gu / (*cols - 1) as f32 * sw as f32,
                        gv / (*rows - 1) as f32 * sh as f32,
                    ];
                    verts.push((p, uv));
                }
            }
            let mut tris = Vec::with_capacity((nu * nv * 2) as usize);
            for j in 0..nv {
                for i in 0..nu {
                    let at = |a: u32, b: u32| verts[(b * (nu + 1) + a) as usize];
                    let (p00, p10, p01, p11) =
                        (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
                    // Positions are shifted to the frame's own origin by the sampler (ox, oy);
                    // here they stay in layer coordinates, like `ox` and `oy` there.
                    for (a, b, c) in [(p00, p10, p01), (p10, p11, p01)] {
                        tris.push([a.0, b.0, c.0, a.1, b.1, c.1]);
                    }
                }
            }
            Kind::Mesh { tris }
        }
        WarpKind::Triangles { .. } => return None,
    };
    let _ = (sx, sy);
    // How much bigger the warped shape is than the source, by area.
    let outline: Vec<[f32; 2]> = match &warp.kind {
        WarpKind::Perspective { corners } => corners.to_vec(),
        WarpKind::Triangles { posed, .. } => posed.clone(),
        WarpKind::Mesh { cols, rows, points } => {
            let mut o = Vec::new();
            let (nu, nv) = ((cols - 1) * 8, (rows - 1) * 8);
            for i in 0..nu {
                o.push(mesh_eval(points, *cols, *rows, i as f32 / 8.0, 0.0));
            }
            for j in 0..nv {
                o.push(mesh_eval(
                    points,
                    *cols,
                    *rows,
                    (cols - 1) as f32,
                    j as f32 / 8.0,
                ));
            }
            for i in (1..=nu).rev() {
                o.push(mesh_eval(
                    points,
                    *cols,
                    *rows,
                    i as f32 / 8.0,
                    (rows - 1) as f32,
                ));
            }
            for j in (1..=nv).rev() {
                o.push(mesh_eval(points, *cols, *rows, 0.0, j as f32 / 8.0));
            }
            o
        }
    };
    let area: f32 = (0..outline.len())
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f32>()
        .abs()
        / 2.0;
    let smooth = area >= 1.3 * (sw as f32) * (sh as f32);
    let job = Job {
        flat: &flat,
        frame,
        samples,
        smooth,
        kind,
    };
    let (fw, fh) = (frame[2] as u32, frame[3] as u32);
    let strips: Vec<u32> = (0..fh).step_by(STRIP as usize).collect();
    let threads = crate::par::threads().min(strips.len().max(1));
    let results = std::sync::Mutex::new(Vec::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&row0) = strips.get(i) else { break };
                    let rows = STRIP.min(fh - row0);
                    let data = render_strip(&job, row0, rows);
                    if let Ok(mut r) = results.lock() {
                        r.push((row0, rows, data));
                    }
                }
            });
        }
    });
    let mut image = TiledImage::new(fw, fh);
    for (row0, rows, data) in results.into_inner().ok()? {
        image.blit_rgba8(0, row0, fw, rows, &data);
    }
    Some(Shown {
        offset: (frame[0], frame[1]),
        image,
    })
}

/// A number that changes when the source pixels do (tile versions), for the cache key.
fn source_key(img: &TiledImage) -> u64 {
    let mut sum = (u64::from(img.width()) << 32) ^ u64::from(img.height());
    for (key, tile) in img.tiles() {
        let h = (u64::from(key.0) << 40) ^ (u64::from(key.1) << 20) ^ tile.version();
        sum = sum.wrapping_add(h.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }
    sum
}

/// A number that changes when the mask does (default value, tile versions).
fn mask_key(m: &nvp_core::LayerMask) -> u64 {
    let mut sum =
        (u64::from(m.default_value()) << 56) ^ (u64::from(m.width()) << 28) ^ u64::from(m.height());
    for (key, _) in m.tiles() {
        let v = m.tile_version(key).unwrap_or(0);
        let h = (u64::from(key.0) << 40) ^ (u64::from(key.1) << 20) ^ v;
        sum = sum.wrapping_add(h.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }
    sum
}

/// The picture a pixel layer shows: its own pixels, or the warped picture of a warped layer.
pub enum Display<'a> {
    Own(&'a TiledImage),
    Warped(Arc<Shown>),
    /// A text, table or picture frame shown larger than its pixels, drawn again larger (see
    /// `nvp_core::sharp`).
    Sharp(Arc<TiledImage>),
}

impl Display<'_> {
    pub fn image(&self) -> &TiledImage {
        match self {
            Display::Own(i) => i,
            Display::Warped(s) => &s.image,
            Display::Sharp(i) => i,
        }
    }
}

/// The picture to show for pixel layer `id`: worked out once per change and kept in the
/// document's cache. Pair it with `Document::display_transform`.
pub fn display_image(doc: &Document, id: LayerId) -> Option<Display<'_>> {
    // A smart object shows its picture like a pixel layer (see `nvp_core::smart`).
    let img = doc.picture(id)?;
    let Some(warp) = doc.warp(id) else {
        if let Some((_, sharp)) = doc.sharp_picture(id) {
            return Some(Display::Sharp(sharp));
        }
        return Some(Display::Own(img));
    };
    // A mask that is on bends with the picture (see `render_warp_masked`).
    let mask = doc
        .mask(id)
        .filter(|_| doc.layer(id).is_some_and(|l| l.mask_enabled));
    let tri = warp.is_triangles();
    let linear = !doc.blend_space().is_encoded();
    let key = warp.fingerprint()
        ^ source_key(img).rotate_left(17)
        ^ mask.map_or(0, |m| mask_key(m).rotate_left(31) | 1)
        ^ if tri {
            u64::from(linear) << 7
        } else {
            u64::from(PREVIEW.load(Ordering::Relaxed))
        };
    if let Some(hit) = doc.shown_cache().get(id, key) {
        return Some(Display::Warped(hit));
    }
    let made = if tri {
        crate::puppet::render_triangles(img, mask, warp, linear)
    } else {
        render_warp_masked(img, warp, mask)
    };
    let Some(shown) = made else {
        return Some(Display::Own(img));
    };
    let shown = Arc::new(shown);
    doc.shown_cache().put(id, key, shown.clone());
    Some(Display::Warped(shown))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{LayerKind, Warp};

    fn picture() -> TiledImage {
        let mut img = TiledImage::new(100, 60);
        img.fill_rect(0, 0, 100, 60, [200, 40, 40, 255]);
        img.fill_rect(0, 0, 50, 30, [40, 40, 200, 255]);
        img
    }

    #[test]
    fn an_untouched_warp_reproduces_the_picture() {
        let img = picture();
        for warp in [
            Warp::perspective([0, 0, 100, 60]),
            Warp::mesh([0, 0, 100, 60], 3, 3),
        ] {
            let shown = render_warp(&img, &warp).unwrap();
            let (ox, oy) = shown.offset;
            for (x, y) in [(10, 10), (80, 10), (10, 50), (80, 50), (50, 30), (49, 29)] {
                let got = shown.image.pixel((x - ox) as u32, (y - oy) as u32);
                let want = img.pixel(x as u32, y as u32);
                for c in 0..4 {
                    assert!(
                        (i32::from(got[c]) - i32::from(want[c])).abs() <= 2,
                        "{warp:?} at {x},{y}: {got:?} vs {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_perspective_warp_moves_the_corners_where_they_were_told() {
        let img = picture();
        let mut w = Warp::perspective([0, 0, 100, 60]);
        // Pull the top right corner down and in: a trapezoid.
        w.set_handle(1, [80.0, 20.0]);
        let shown = render_warp(&img, &w).unwrap();
        let (ox, oy) = shown.offset;
        let at = |x: i32, y: i32| shown.image.pixel((x - ox) as u32, (y - oy) as u32);
        assert_eq!(at(5, 5)[3], 255, "inside near the top left corner");
        assert_eq!(at(95, 5)[3], 0, "the cut-off corner is empty");
        assert_eq!(at(5, 55)[3], 255);
        assert_eq!(at(70, 25)[3], 255, "inside the new top edge");
    }

    #[test]
    fn a_mesh_warp_follows_a_moved_point_and_leaves_no_holes() {
        let img = picture();
        let mut w = Warp::mesh([0, 0, 100, 60], 3, 3);
        w.set_handle(4, [60.0, 40.0]);
        let shown = render_warp(&img, &w).unwrap();
        let (ox, oy) = shown.offset;
        let mut holes = 0;
        for y in 5..55 {
            for x in 5..95 {
                if shown.image.pixel((x - ox) as u32, (y - oy) as u32)[3] != 255 {
                    holes += 1;
                }
            }
        }
        assert_eq!(holes, 0, "inside the shape every pixel is covered");
        // The blue quarter's corner moved with the middle point: (60, 40) is near its edge.
        let near = shown.image.pixel((58 - ox) as u32, (38 - oy) as u32);
        assert!(
            near[2] > near[0],
            "still blue just inside the moved corner: {near:?}"
        );
        let out = shown.image.pixel((66 - ox) as u32, (45 - oy) as u32);
        assert!(out[0] > out[2], "red beyond it: {out:?}");
    }

    #[test]
    fn the_display_image_is_cached_and_follows_changes() {
        let mut doc = Document::new(120, 80, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        *doc.pixels_mut(id).unwrap() = picture();
        assert!(matches!(display_image(&doc, id), Some(Display::Own(_))));
        let mut w = Warp::mesh([0, 0, 100, 60], 2, 2);
        w.set_handle(3, [90.0, 70.0]);
        doc.set_warp(id, Some(w.clone())).unwrap();
        let a = match display_image(&doc, id) {
            Some(Display::Warped(a)) => a,
            _ => panic!("warped"),
        };
        let b = match display_image(&doc, id) {
            Some(Display::Warped(b)) => b,
            _ => panic!("warped"),
        };
        assert!(Arc::ptr_eq(&a, &b), "second call hits the cache");
        w.set_handle(3, [100.0, 80.0]);
        doc.set_warp(id, Some(w)).unwrap();
        let c = match display_image(&doc, id) {
            Some(Display::Warped(c)) => c,
            _ => panic!("warped"),
        };
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn applying_a_warp_keeps_the_picture_and_undo_brings_the_warp_back() {
        use nvp_core::{BakeWarp, History, Transform};
        let mut doc = Document::new(160, 120, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        *doc.pixels_mut(id).unwrap() = picture();
        doc.layer_mut(id).unwrap().transform = Transform::translate(20.0, 15.0);
        let mut w = Warp::mesh([0, 0, 100, 60], 3, 3);
        w.set_handle(4, [60.0, 40.0]);
        w.set_handle(0, [-8.0, -5.0]);
        doc.set_warp(id, Some(w.clone())).unwrap();
        let before = crate::composite_document(&doc);
        let shown = render_warp(doc.pixels(id).unwrap(), &w).unwrap();
        let mut history = History::new();
        history
            .execute(
                Box::new(BakeWarp::new(id, shown.image, shown.offset)),
                &mut doc,
            )
            .unwrap();
        assert!(doc.warp(id).is_none());
        let after = crate::composite_document(&doc);
        let worst = before
            .iter()
            .zip(&after)
            .map(|(a, b)| (0..4).map(|c| (a[c] - b[c]).abs()).fold(0.0f32, f32::max))
            .fold(0.0f32, f32::max);
        assert!(worst < 0.02, "applying changed the picture by {worst}");
        history.undo(&mut doc).unwrap();
        assert_eq!(doc.warp(id), Some(&w));
        assert_eq!(
            doc.layer(id).unwrap().transform,
            Transform::translate(20.0, 15.0)
        );
        assert_eq!(crate::composite_document(&doc), before);
        history.redo(&mut doc).unwrap();
        assert!(doc.warp(id).is_none());
    }

    #[test]
    fn a_mask_bends_with_the_picture() {
        use nvp_core::{Document, LayerMask};
        // Opaque picture + mask, against the same picture with the mask written into its alpha.
        let mut doc = Document::new(120, 80, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let pre = doc.add_layer(None, "pre", LayerKind::Pixel).unwrap();
        let mut mask = LayerMask::reveal_all(120, 80);
        for y in 0..80u32 {
            for x in 0..120u32 {
                let m = if x < 30 {
                    0
                } else {
                    ((x * 5 + y * 3) % 200 + 55) as u8
                };
                let ts = nvp_core::TILE_SIZE;
                mask.tile_for_edit((x / ts, y / ts))[((y % ts) * ts + x % ts) as usize] = m;
                let (px, pa) = ([(x * 2) as u8, (y * 3) as u8, 90], m);
                doc.pixels_mut(id)
                    .unwrap()
                    .set_pixel(x, y, [px[0], px[1], px[2], 255]);
                doc.pixels_mut(pre)
                    .unwrap()
                    .set_pixel(x, y, [px[0], px[1], px[2], pa]);
            }
        }
        let mut w = Warp::mesh([0, 0, 120, 80], 3, 3);
        w.set_handle(4, [70.0, 30.0]);
        w.set_handle(2, [140.0, 10.0]);
        doc.set_mask(id, Some(mask)).unwrap();
        doc.set_warp(id, Some(w.clone())).unwrap();
        doc.set_warp(pre, Some(w)).unwrap();
        let masked = display_image(&doc, id).unwrap();
        let plain = display_image(&doc, pre).unwrap();
        let (a, b) = (masked.image(), plain.image());
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        for y in 0..a.height() {
            for x in 0..a.width() {
                assert_eq!(a.pixel(x, y), b.pixel(x, y), "at {x},{y}");
            }
        }
        // An edited mask changes the cache key, so the picture is made again.
        let key_a = mask_key(doc.mask(id).unwrap());
        doc.mask_mut(id).unwrap().tile_for_edit((0, 0))[0] ^= 0x55;
        assert_ne!(
            key_a,
            mask_key(doc.mask(id).unwrap()),
            "an edited mask changes the key"
        );
    }
}
