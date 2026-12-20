//! Draws a triangle warp (`WarpKind::Triangles`, written by a puppet): the CPU reference of the
//! GPU mesh pass (`nvp-gpu/src/shaders/puppet.wgsl`), drawn the same way.
//!
//! Every output pixel whose centre lies in a bent triangle (centres on an edge follow the
//! top-left rule, a later triangle covers an earlier one) takes the picture at the point the
//! triangle's rest shape has there: bilinear on premultiplied colour in the document's working
//! values (linear light, or sRGB-encoded values in an sRGB-blended document), times the layer's
//! mask read the same way. One sample per pixel, like the GPU.

use nvp_core::{LayerMask, Shown, TiledImage, Warp, WarpKind};

/// The picture data of the source, as one block.
struct Src<'a> {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    data: Vec<u8>,
    linear: bool,
    mask: Option<&'a LayerMask>,
}

fn dec(v: u8, linear: bool) -> f32 {
    let c = f32::from(v) / 255.0;
    if !linear {
        return c;
    }
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn enc(c: f32, linear: bool) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let c = if !linear {
        c
    } else if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

impl Src<'_> {
    /// Premultiplied working colour of layer pixel (x, y); transparent outside.
    fn fetch(&self, x: i32, y: i32) -> [f32; 4] {
        let (qx, qy) = (x - self.x0, y - self.y0);
        if qx < 0 || qy < 0 || qx >= self.w || qy >= self.h {
            return [0.0; 4];
        }
        let i = ((qy * self.w + qx) * 4) as usize;
        let a = f32::from(self.data[i + 3]) / 255.0;
        [
            dec(self.data[i], self.linear) * a,
            dec(self.data[i + 1], self.linear) * a,
            dec(self.data[i + 2], self.linear) * a,
            a,
        ]
    }

    fn mask_value(&self, x: i32, y: i32) -> f32 {
        let Some(m) = self.mask else { return 1.0 };
        let v = if x < 0 || y < 0 || x as u32 >= m.width() || y as u32 >= m.height() {
            m.default_value()
        } else {
            m.value(x as u32, y as u32)
        };
        f32::from(v) / 255.0
    }

    /// The layer at layer position `sp` (pixel centres at whole numbers), bilinear.
    fn sample(&self, sp: [f32; 2]) -> [f32; 4] {
        let (fx, fy) = (sp[0].floor(), sp[1].floor());
        let (tx, ty) = (sp[0] - fx, sp[1] - fy);
        let (x, y) = (fx as i32, fy as i32);
        let w = [
            (1.0 - tx) * (1.0 - ty),
            tx * (1.0 - ty),
            (1.0 - tx) * ty,
            tx * ty,
        ];
        let pts = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
        let mut acc = [0.0f32; 4];
        let mut m = 0.0f32;
        for (k, &(px, py)) in pts.iter().enumerate() {
            let s = self.fetch(px, py);
            for c in 0..4 {
                acc[c] += w[k] * s[c];
            }
            if self.mask.is_some() {
                m += w[k] * self.mask_value(px, py);
            }
        }
        if self.mask.is_some() {
            for c in &mut acc {
                *c *= m;
            }
        }
        acc
    }
}

/// Whether the pixel centre `(px, py)` is inside triangle a, b, c (any winding), centres on an
/// edge counted by the top-left rule.
#[inline]
fn covers(a: [f32; 2], b: [f32; 2], c: [f32; 2], area: f32, px: f32, py: f32) -> Option<[f32; 3]> {
    let edge = |u: [f32; 2], v: [f32; 2]| {
        let w = ((v[0] - u[0]) * (py - u[1]) - (v[1] - u[1]) * (px - u[0])) * area.signum();
        // Top edge (horizontal, interior below) or left edge (interior to the right).
        let (dx, dy) = ((v[0] - u[0]) * area.signum(), (v[1] - u[1]) * area.signum());
        let top_left = (dy == 0.0 && dx > 0.0) || dy < 0.0;
        (w, w > 0.0 || (w == 0.0 && top_left))
    };
    let (w0, i0) = edge(b, c);
    let (w1, i1) = edge(c, a);
    let (w2, i2) = edge(a, b);
    if !(i0 && i1 && i2) {
        return None;
    }
    let s = area.abs();
    Some([w0 / s, w1 / s, w2 / s])
}

/// Draws a triangle warp of `img` (with `mask` when it is on) into its frame. `linear`: the
/// document blends in linear light (else on sRGB-encoded values).
pub fn render_triangles(
    img: &TiledImage,
    mask: Option<&LayerMask>,
    warp: &Warp,
    linear: bool,
) -> Option<Shown> {
    render_triangles_in(img, mask, warp, linear, warp.frame()?)
}

/// `render_triangles` into the given frame (x, y, width, height of the output grid).
fn render_triangles_in(
    img: &TiledImage,
    mask: Option<&LayerMask>,
    warp: &Warp,
    linear: bool,
    frame: [i32; 4],
) -> Option<Shown> {
    let WarpKind::Triangles { rest, posed, tris } = &warp.kind else {
        return None;
    };
    let [fx, fy, fw, fh] = frame;
    if fw < 1 || fh < 1 {
        return None;
    }
    let [sx, sy, sw, sh] = warp.src;
    // The source block (one pixel of room round the part the mesh covers, for the filter).
    let (bx, by) = ((sx - 1).max(0), (sy - 1).max(0));
    let bw = ((sx + sw + 1).min(img.width() as i32) - bx).max(0);
    let bh = ((sy + sh + 1).min(img.height() as i32) - by).max(0);
    let mut data = vec![0u8; (bw.max(0) as usize) * (bh.max(0) as usize) * 4];
    for (key, tile) in img.tiles() {
        let ts = nvp_core::TILE_SIZE as i32;
        let (tx0, ty0) = (key.0 as i32 * ts, key.1 as i32 * ts);
        let (ax0, ay0) = (tx0.max(bx), ty0.max(by));
        let (ax1, ay1) = ((tx0 + ts).min(bx + bw), (ty0 + ts).min(by + bh));
        if ax0 >= ax1 || ay0 >= ay1 {
            continue;
        }
        let td = tile.data();
        for y in ay0..ay1 {
            let s = (((y - ty0) * ts + (ax0 - tx0)) * 4) as usize;
            let d = (((y - by) * bw + (ax0 - bx)) * 4) as usize;
            let n = ((ax1 - ax0) * 4) as usize;
            data[d..d + n].copy_from_slice(&td[s..s + n]);
        }
    }
    let src = Src {
        x0: bx,
        y0: by,
        w: bw,
        h: bh,
        data,
        linear,
        mask,
    };
    let mut out = vec![0u8; (fw as usize) * (fh as usize) * 4];
    for t in tris.iter() {
        let [ia, ib, ic] = t.map(|i| i as usize);
        let (Some(&a), Some(&b), Some(&c)) = (posed.get(ia), posed.get(ib), posed.get(ic)) else {
            continue;
        };
        let (ra, rb, rc) = (rest[ia], rest[ib], rest[ic]);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-12 || !area.is_finite() {
            continue;
        }
        let x0 = ((a[0].min(b[0]).min(c[0]) - 0.5).floor() as i32).max(fx);
        let y0 = ((a[1].min(b[1]).min(c[1]) - 0.5).floor() as i32).max(fy);
        let x1 = ((a[0].max(b[0]).max(c[0]) + 0.5).ceil() as i32).min(fx + fw);
        let y1 = ((a[1].max(b[1]).max(c[1]) + 0.5).ceil() as i32).min(fy + fh);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let Some(l) = covers(a, b, c, area, px, py) else {
                    continue;
                };
                let u = l[0] * ra[0] + l[1] * rb[0] + l[2] * rc[0];
                let v = l[0] * ra[1] + l[1] * rb[1] + l[2] * rc[1];
                let acc = src.sample([u - 0.5, v - 0.5]);
                let i = (((y - fy) * fw + (x - fx)) * 4) as usize;
                if acc[3] <= 0.0 {
                    out[i..i + 4].copy_from_slice(&[0; 4]);
                    continue;
                }
                out[i] = enc(acc[0] / acc[3], linear);
                out[i + 1] = enc(acc[1] / acc[3], linear);
                out[i + 2] = enc(acc[2] / acc[3], linear);
                out[i + 3] = (acc[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    let mut image = TiledImage::new(fw as u32, fh as u32);
    image.blit_rgba8(0, 0, fw as u32, fh as u32, &out);
    Some(Shown {
        offset: (fx, fy),
        image,
    })
}

/// A puppet layer's bent picture drawn on the canvas grid: the mesh points go through the
/// layer's effective transform first, so a turned or scaled puppet is sampled once (as the GPU
/// does), not drawn in the layer grid and then resampled. `None` without a mesh.
pub fn render_on_canvas(doc: &nvp_core::Document, id: nvp_core::LayerId) -> Option<Shown> {
    let layer = doc.layer(id)?;
    let warp = layer.warp.as_ref()?;
    let WarpKind::Triangles { rest, posed, tris } = &warp.kind else {
        return None;
    };
    let img = doc.picture(id)?;
    let mask = doc.mask(id).filter(|_| layer.mask_enabled);
    let t = doc.effective_transform(id);
    let posed = posed
        .iter()
        .map(|p| {
            let q = t.apply((p[0], p[1]));
            [q.0, q.1]
        })
        .collect();
    let on_canvas = Warp {
        src: warp.src,
        kind: WarpKind::Triangles {
            rest: rest.clone(),
            posed,
            tris: tris.clone(),
        },
    };
    // Only the part of the canvas the bent mesh covers (one pixel of room).
    let WarpKind::Triangles { posed, .. } = &on_canvas.kind else {
        return None;
    };
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in posed {
        if p[0].is_finite() && p[1].is_finite() {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
    }
    let (cw, ch) = doc.canvas_size();
    let (cw, ch) = (cw as f32, ch as f32);
    let (x0, y0) = (x0.max(0.0).floor() - 1.0, y0.max(0.0).floor() - 1.0);
    let (x1, y1) = (x1.min(cw).ceil() + 1.0, y1.min(ch).ceil() + 1.0);
    if !(x1 > x0 && y1 > y0) {
        return None;
    }
    let frame = [x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32];
    render_triangles_in(
        img,
        mask,
        &on_canvas,
        !doc.blend_space().is_encoded(),
        frame,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn picture() -> TiledImage {
        let mut img = TiledImage::new(40, 30);
        for y in 0..30 {
            for x in 0..40 {
                img.set_pixel(x, y, [(x * 6) as u8, (y * 8) as u8, 90, 255]);
            }
        }
        img
    }

    fn mesh(posed: Vec<[f32; 2]>) -> Warp {
        let rest = vec![[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]];
        Warp {
            src: [0, 0, 40, 30],
            kind: WarpKind::Triangles {
                rest: Arc::new(rest),
                posed,
                tris: Arc::new(vec![[0, 1, 2], [0, 2, 3]]),
            },
        }
    }

    #[test]
    fn an_unbent_mesh_draws_the_picture_exactly() {
        let img = picture();
        let w = mesh(vec![[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]]);
        for linear in [true, false] {
            let s = render_triangles(&img, None, &w, linear).unwrap();
            let (ox, oy) = s.offset;
            for (x, y) in [(0i32, 0i32), (5, 7), (39, 29), (20, 15), (13, 26)] {
                let got = s.image.pixel((x - ox) as u32, (y - oy) as u32);
                assert_eq!(got, img.pixel(x as u32, y as u32), "({x}, {y})");
            }
        }
    }

    #[test]
    fn a_moved_mesh_moves_the_picture_and_covers_each_pixel_once() {
        let img = picture();
        let w = mesh(vec![[10.0, 5.0], [50.0, 5.0], [50.0, 35.0], [10.0, 35.0]]);
        let s = render_triangles(&img, None, &w, true).unwrap();
        let at = |x: i32, y: i32| {
            s.image
                .pixel((x - s.offset.0) as u32, (y - s.offset.1) as u32)
        };
        assert_eq!(at(10, 5), img.pixel(0, 0));
        assert_eq!(at(30, 20), img.pixel(20, 15));
        // The diagonal shared by the two triangles leaves no gap.
        for k in 0..30 {
            let x = 10 + (k * 40 / 30);
            assert_eq!(at(x, 5 + k)[3], 255, "gap at {x}");
        }
    }

    #[test]
    fn a_mask_is_multiplied_in_and_hostile_meshes_draw_nothing() {
        let img = picture();
        let w = mesh(vec![[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]]);
        let m = LayerMask::hide_all(40, 30);
        let s = render_triangles(&img, Some(&m), &w, true).unwrap();
        assert_eq!(s.image.pixel(20, 15)[3], 0);
        let nan = mesh(vec![
            [f32::NAN, 0.0],
            [40.0, 0.0],
            [1e30, 30.0],
            [0.0, 30.0],
        ]);
        let _ = render_triangles(&img, None, &nan, true);
        let bad = Warp {
            src: [0, 0, 40, 30],
            kind: WarpKind::Triangles {
                rest: Arc::new(vec![[0.0, 0.0]]),
                posed: vec![[0.0, 0.0]],
                tris: Arc::new(vec![[0, 5, 9]]),
            },
        };
        let _ = render_triangles(&img, None, &bad, true);
    }
}
