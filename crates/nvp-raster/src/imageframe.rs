//! Draws a picture frame: the picture, fitted and cut to the frame's shape.

use nvp_core::{FrameShape, ImageFrameData, TiledImage};

/// How much of the pixel at (`x`, `y`) lies inside `shape` (0..=1, soft over one pixel), for a
/// `w` x `h` frame.
fn coverage(shape: FrameShape, w: f32, h: f32, x: u32, y: u32) -> f32 {
    cover_at(shape, w, h, x as f32 + 0.5, y as f32 + 0.5, 1.0)
}

/// Like `coverage` at the frame position (`px`, `py`); the soft edge is one pixel of a view
/// that shows `scale` pixels per frame pixel.
fn cover_at(shape: FrameShape, w: f32, h: f32, px: f32, py: f32, scale: f32) -> f32 {
    let (cx, cy) = (w / 2.0, h / 2.0);
    match shape {
        FrameShape::Rectangle => 1.0,
        FrameShape::Ellipse => {
            let (rx, ry) = (cx.max(0.5), cy.max(0.5));
            let (nx, ny) = ((px - cx) / rx, (py - cy) / ry);
            // Distance from the outline in pixels, roughly.
            let d = ((nx * nx + ny * ny).sqrt() - 1.0) * rx.min(ry) * scale;
            (0.5 - d).clamp(0.0, 1.0)
        }
        FrameShape::Rounded(r) => {
            let r = r.min(cx).min(cy).max(0.0);
            let (qx, qy) = ((px - cx).abs() - (cx - r), (py - cy).abs() - (cy - r));
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let d = (outside + qx.max(qy).min(0.0) - r) * scale;
            (0.5 - d).clamp(0.0, 1.0)
        }
    }
}

/// `pic` reduced by a whole factor `k` (box average on premultiplied colour), so a big picture
/// shown small is not sampled with gaps.
fn reduce(pic: &TiledImage, k: u32) -> TiledImage {
    let (w, h) = ((pic.width() / k).max(1), (pic.height() / k).max(1));
    let mut out = TiledImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0f32; 4];
            let mut n = 0.0;
            for dy in 0..k {
                for dx in 0..k {
                    let (sx, sy) = (x * k + dx, y * k + dy);
                    if sx < pic.width() && sy < pic.height() {
                        let p = pic.pixel(sx, sy);
                        let a = f32::from(p[3]);
                        for c in 0..3 {
                            sum[c] += f32::from(p[c]) * a;
                        }
                        sum[3] += a;
                        n += 1.0;
                    }
                }
            }
            if sum[3] > 0.0 {
                out.set_pixel(
                    x,
                    y,
                    [
                        (sum[0] / sum[3]).round() as u8,
                        (sum[1] / sum[3]).round() as u8,
                        (sum[2] / sum[3]).round() as u8,
                        (sum[3] / n).round() as u8,
                    ],
                );
            }
        }
    }
    out
}

/// Bilinear sample of `pic` at picture position (`u`, `v`) (pixel centres at .5), the edge
/// pixels repeated outward, on premultiplied colour. Returns straight RGBA, alpha 0..=255.
fn sample(pic: &TiledImage, u: f32, v: f32) -> [f32; 4] {
    let (fx, fy) = (u - 0.5, v - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let at = |x: f32, y: f32| {
        let xi = (x.max(0.0) as u32).min(pic.width() - 1);
        let yi = (y.max(0.0) as u32).min(pic.height() - 1);
        pic.pixel(xi, yi)
    };
    let mut acc = [0.0f32; 4];
    for (dx, dy, wgt) in [
        (0.0, 0.0, (1.0 - tx) * (1.0 - ty)),
        (1.0, 0.0, tx * (1.0 - ty)),
        (0.0, 1.0, (1.0 - tx) * ty),
        (1.0, 1.0, tx * ty),
    ] {
        let p = at(x0 + dx, y0 + dy);
        let a = f32::from(p[3]);
        for c in 0..3 {
            acc[c] += f32::from(p[c]) * a * wgt;
        }
        acc[3] += a * wgt;
    }
    if acc[3] > 0.0 {
        [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3]]
    } else {
        [0.0; 4]
    }
}

/// The picture of a frame: `width` x `height` pixels. An empty frame is a faint grey plate (so it
/// can be seen and picked); a frame with a picture shows it fitted, zoomed and moved as the record
/// says, resampled smoothly (the picture's edge repeats outward, so a picture that covers the
/// frame leaves no soft border), and cut to the shape.
pub fn render_image_frame(data: &ImageFrameData) -> TiledImage {
    let (w, h) = (data.width.max(1.0) as u32, data.height.max(1.0) as u32);
    let mut out = TiledImage::new(w, h);
    let drawn = match (&data.picture, data.picture_transform()) {
        (Some(pic), Some(t)) => draw_picture(&mut out, pic, t, w, h),
        _ => false,
    };
    if !drawn {
        out.fill_rect(0, 0, w, h, [200, 200, 200, 70]);
    }
    if data.shape != FrameShape::Rectangle {
        let (fw, fh) = (w as f32, h as f32);
        for y in 0..h {
            for x in 0..w {
                let px = out.pixel(x, y);
                if px[3] == 0 {
                    continue;
                }
                let c = coverage(data.shape, fw, fh, x, y);
                if c < 1.0 {
                    let a = (f32::from(px[3]) * c).round() as u8;
                    out.set_pixel(x, y, [px[0], px[1], px[2], a]);
                }
            }
        }
    }
    out
}

/// A frame drawn at the scale of a view: straight sRGB RGBA8 covering `width` x `height` target
/// pixels from `origin`.
pub struct ViewFrame {
    pub origin: (i32, i32),
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draws a picture frame at the scale of a view, so the picture inside stays as sharp as its
/// own pixels allow (a 4000 px photo in a 400 px frame shows its real pixels when magnified) and
/// the frame's shape has a smooth edge. `layer_to_target` maps frame pixels (the layer's own
/// pixels) to pixels of a `target`-sized render; only the part inside the target is drawn.
/// `None` when no part of the frame lands inside the target.
pub fn render_image_frame_in_view(
    data: &ImageFrameData,
    layer_to_target: nvp_core::Transform,
    target: (u32, u32),
) -> Option<ViewFrame> {
    let (fw, fh) = (data.width.max(1.0).floor(), data.height.max(1.0).floor());
    let s = layer_to_target.determinant().abs().sqrt();
    let inv = layer_to_target.inverse()?;
    if !s.is_finite() || s <= 0.0 {
        return None;
    }
    let corners = [(0.0, 0.0), (fw, 0.0), (fw, fh), (0.0, fh)].map(|p| layer_to_target.apply(p));
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return None;
    }
    let bx0 = (x0.floor() as i64 - 1).max(0);
    let by0 = (y0.floor() as i64 - 1).max(0);
    let bx1 = (x1.ceil() as i64 + 1).min(i64::from(target.0));
    let by1 = (y1.ceil() as i64 + 1).min(i64::from(target.1));
    if bx1 <= bx0 || by1 <= by0 {
        return None;
    }
    let (bw, bh) = ((bx1 - bx0) as usize, (by1 - by0) as usize);
    // The picture, averaged down first when it is shown smaller than it is.
    let pic_t = data.picture_transform();
    let mut reduced = None;
    let mut pt = pic_t;
    if let (Some(pic), Some(t)) = (&data.picture, pic_t) {
        let shown = (t.a.abs().min(t.d.abs()) * s).max(1e-6);
        let shrink = (shown.recip().floor() as u32).clamp(1, 64);
        if shrink > 1 {
            let k = shrink as f32;
            reduced = Some(reduce(pic, shrink));
            pt = Some(nvp_core::Transform {
                a: t.a * k,
                d: t.d * k,
                ..t
            });
        }
    }
    let pic = reduced.as_ref().or(data.picture.as_deref());
    let pic_inv = pt.and_then(nvp_core::Transform::inverse);
    let plate = pic.is_none() || pic_inv.is_none();
    let (ox, oy) = (bx0 as f32, by0 as f32);
    let px: Vec<[u8; 4]> = crate::par::par_map(bw, bh, |x, y| {
        let (fx, fy) = inv.apply((x as f32 + ox + 0.5, y as f32 + oy + 0.5));
        // Soft over the last target pixel at every side of the frame.
        let edge = fx.min(fw - fx).min(fy.min(fh - fy)) * s;
        let mut cover = (0.5 + edge).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return [0; 4];
        }
        if data.shape != FrameShape::Rectangle {
            cover *= cover_at(data.shape, fw, fh, fx, fy, s);
            if cover <= 0.0 {
                return [0; 4];
            }
        }
        if plate {
            return [200, 200, 200, (70.0 * cover).round() as u8];
        }
        let (Some(pic), Some(t), Some(pinv)) = (pic, pt, pic_inv) else {
            return [0; 4];
        };
        let (pw, ph) = (pic.width() as f32, pic.height() as f32);
        let (u, v) = pinv.apply((fx, fy));
        let inside = (u.min(pw - u) * t.a.abs()).min(v.min(ph - v) * t.d.abs()) * s;
        let pcover = (0.5 + inside).clamp(0.0, 1.0);
        if pcover <= 0.0 {
            return [0; 4];
        }
        let p = sample(pic, u.clamp(0.0, pw), v.clamp(0.0, ph));
        let a = (p[3] * pcover * cover).round().clamp(0.0, 255.0) as u8;
        if a == 0 {
            return [0; 4];
        }
        [
            p[0].round().clamp(0.0, 255.0) as u8,
            p[1].round().clamp(0.0, 255.0) as u8,
            p[2].round().clamp(0.0, 255.0) as u8,
            a,
        ]
    });
    Some(ViewFrame {
        origin: (bx0 as i32, by0 as i32),
        width: bw as u32,
        height: bh as u32,
        rgba: px.into_iter().flatten().collect(),
    })
}

fn draw_picture(
    out: &mut TiledImage,
    pic: &TiledImage,
    t: nvp_core::Transform,
    w: u32,
    h: u32,
) -> bool {
    // A picture shown much smaller than it is gets averaged down first.
    let shrink = (t.a.abs().min(t.d.abs()).recip().floor() as u32).clamp(1, 64);
    let reduced;
    let (pic, t) = if shrink > 1 {
        reduced = reduce(pic, shrink);
        let k = shrink as f32;
        (
            &reduced,
            nvp_core::Transform {
                a: t.a * k,
                d: t.d * k,
                ..t
            },
        )
    } else {
        (pic, t)
    };
    let Some(inv) = t.inverse() else {
        return false;
    };
    let (pw, ph) = (pic.width() as f32, pic.height() as f32);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = inv.apply((x as f32 + 0.5, y as f32 + 0.5));
            // How far inside the picture's rectangle (in frame pixels): soft over the last pixel.
            let inside = (u.min(pw - u) * t.a.abs()).min(v.min(ph - v) * t.d.abs());
            let cover = (0.5 + inside).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let p = sample(pic, u.clamp(0.0, pw), v.clamp(0.0, ph));
            let a = (p[3] * cover).round().clamp(0.0, 255.0) as u8;
            if a > 0 {
                out.set_pixel(
                    x,
                    y,
                    [
                        p[0].round().clamp(0.0, 255.0) as u8,
                        p[1].round().clamp(0.0, 255.0) as u8,
                        p[2].round().clamp(0.0, 255.0) as u8,
                        a,
                    ],
                );
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn red(w: u32, h: u32) -> Arc<TiledImage> {
        let mut img = TiledImage::new(w, h);
        img.fill_rect(0, 0, w, h, [255, 0, 0, 255]);
        Arc::new(img)
    }

    #[test]
    fn a_picture_is_fitted_and_cut_to_the_frame() {
        let mut d = ImageFrameData::empty(100.0, 50.0);
        d.picture = Some(red(20, 20));
        // Fill: the whole frame is covered.
        let r = render_image_frame(&d);
        assert_eq!(r.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(r.pixel(99, 49), [255, 0, 0, 255]);
        // Fit: a square in the middle, transparent at the sides.
        d.fit = nvp_core::PictureFit::Fit;
        let r = render_image_frame(&d);
        assert_eq!(r.pixel(50, 25)[3], 255);
        assert_eq!(r.pixel(5, 25)[3], 0);
        // Zooming in and moving the picture changes what is where.
        d.fit = nvp_core::PictureFit::Original;
        d.zoom = 1.0;
        d.offset = (-40.0, 0.0);
        let r = render_image_frame(&d);
        assert_eq!(r.pixel(10, 25)[3], 255, "the picture moved left");
        assert_eq!(r.pixel(90, 25)[3], 0);
    }

    #[test]
    fn shapes_cut_the_corners_and_an_empty_frame_is_a_plate() {
        let mut d = ImageFrameData::empty(60.0, 60.0);
        d.picture = Some(red(60, 60));
        d.shape = FrameShape::Ellipse;
        let r = render_image_frame(&d);
        assert_eq!(r.pixel(30, 30)[3], 255);
        assert_eq!(r.pixel(1, 1)[3], 0, "corner is outside the ellipse");
        d.shape = FrameShape::Rounded(20.0);
        let r = render_image_frame(&d);
        assert_eq!(r.pixel(30, 2)[3], 255);
        assert_eq!(r.pixel(0, 0)[3], 0);
        assert!(r.pixel(30, 30)[3] == 255);
        let plate = render_image_frame(&ImageFrameData::empty(10.0, 10.0));
        assert!(plate.pixel(5, 5)[3] > 0 && plate.pixel(5, 5)[3] < 255);
    }
}
