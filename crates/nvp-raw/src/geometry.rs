//! Orientation (TIFF/EXIF tag 274), straightening by an angle and cropping, on interleaved f32
//! images with any number of channels.

/// An interleaved image.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub data: Vec<f32>,
}

impl Image {
    pub fn new(width: usize, height: usize, channels: usize, data: Vec<f32>) -> Image {
        debug_assert_eq!(data.len(), width * height * channels);
        Image {
            width,
            height,
            channels,
            data,
        }
    }

    fn px(&self, x: usize, y: usize) -> &[f32] {
        let i = (y * self.width + x) * self.channels;
        &self.data[i..i + self.channels]
    }
}

/// Applies an EXIF orientation (1..8) so the picture stands as it should be seen.
pub fn orient(img: &Image, orientation: u8) -> Image {
    let (w, h, ch) = (img.width, img.height, img.channels);
    if !(2..=8).contains(&orientation) {
        return img.clone();
    }
    let swap = orientation >= 5;
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    let mut data = vec![0f32; ow * oh * ch];
    crate::par::rows(&mut data, ow * ch, |oy, row| {
        for ox in 0..ow {
            let (sx, sy) = match orientation {
                2 => (w - 1 - ox, oy),
                3 => (w - 1 - ox, h - 1 - oy),
                4 => (ox, h - 1 - oy),
                5 => (oy, ox),
                6 => (oy, h - 1 - ox),
                7 => (w - 1 - oy, h - 1 - ox),
                _ => (w - 1 - oy, ox),
            };
            row[ox * ch..(ox + 1) * ch].copy_from_slice(img.px(sx, sy));
        }
    });
    Image::new(ow, oh, ch, data)
}

/// Turns the picture by `degrees` (positive = counter-clockwise) about its centre and cuts the
/// largest rectangle of the same proportions that has no empty corners. Bilinear sampling.
pub fn straighten(img: &Image, degrees: f32) -> Image {
    if degrees.abs() < 0.005 || img.width < 2 || img.height < 2 {
        return img.clone();
    }
    let (w, h, ch) = (img.width as f32, img.height as f32, img.channels);
    let t = degrees.to_radians();
    let (s, c) = (t.sin().abs(), t.cos().abs());
    let k = (w / (w * c + h * s)).min(h / (w * s + h * c));
    let ow = ((w * k).floor() as usize).max(1);
    let oh = ((h * k).floor() as usize).max(1);
    let (sin, cos) = t.sin_cos();
    let mut data = vec![0f32; ow * oh * ch];
    crate::par::rows(&mut data, ow * ch, |oy, row| {
        for ox in 0..ow {
            // Output point relative to the centre, turned back into the source.
            let px = ox as f32 + 0.5 - ow as f32 / 2.0;
            let py = oy as f32 + 0.5 - oh as f32 / 2.0;
            // Image y points down, so a counter-clockwise turn on screen is (x, y) -> R(-t).
            let sx = cos * px - sin * py + w / 2.0 - 0.5;
            let sy = sin * px + cos * py + h / 2.0 - 0.5;
            sample(img, sx, sy, &mut row[ox * ch..(ox + 1) * ch]);
        }
    });
    Image::new(ow, oh, ch, data)
}

fn sample(img: &Image, x: f32, y: f32, out: &mut [f32]) {
    let x = x.clamp(0.0, (img.width - 1) as f32);
    let y = y.clamp(0.0, (img.height - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(img.width - 1), (y0 + 1).min(img.height - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (a, b, c, d) = (
        img.px(x0, y0),
        img.px(x1, y0),
        img.px(x0, y1),
        img.px(x1, y1),
    );
    for k in 0..out.len() {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bot = c[k] + (d[k] - c[k]) * fx;
        out[k] = top + (bot - top) * fy;
    }
}

/// Cuts a rectangle given as fractions of the picture: left, top, right, bottom (0..1).
pub fn crop_fraction(img: &Image, f: [f32; 4]) -> Image {
    let clamp = |v: f32| v.clamp(0.0, 1.0);
    let (l, t, r, b) = (clamp(f[0]), clamp(f[1]), clamp(f[2]), clamp(f[3]));
    if l <= 0.0 && t <= 0.0 && r >= 1.0 && b >= 1.0 {
        return img.clone();
    }
    let x0 = (l * img.width as f32).round() as usize;
    let y0 = (t * img.height as f32).round() as usize;
    let x1 = ((r * img.width as f32).round() as usize).clamp(x0 + 1, img.width.max(x0 + 1));
    let y1 = ((b * img.height as f32).round() as usize).clamp(y0 + 1, img.height.max(y0 + 1));
    crop(img, x0.min(img.width - 1), y0.min(img.height - 1), x1, y1)
}

/// Cuts pixels x0..x1, y0..y1 (clamped to the picture, at least one pixel).
pub fn crop(img: &Image, x0: usize, y0: usize, x1: usize, y1: usize) -> Image {
    let x0 = x0.min(img.width - 1);
    let y0 = y0.min(img.height - 1);
    let x1 = x1.clamp(x0 + 1, img.width);
    let y1 = y1.clamp(y0 + 1, img.height);
    let (w, h, ch) = (x1 - x0, y1 - y0, img.channels);
    let mut data = Vec::with_capacity(w * h * ch);
    for y in y0..y1 {
        let i = (y * img.width + x0) * ch;
        data.extend_from_slice(&img.data[i..i + w * ch]);
    }
    Image::new(w, h, ch, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(w: usize, h: usize) -> Image {
        Image::new(w, h, 1, (0..w * h).map(|i| i as f32).collect())
    }

    #[test]
    fn orientations_put_the_top_left_pixel_where_exif_says() {
        // 3 x 2 picture: 0 1 2 / 3 4 5.
        let img = numbered(3, 2);
        let o = |n| orient(&img, n).data;
        assert_eq!(o(1), vec![0., 1., 2., 3., 4., 5.]);
        assert_eq!(o(2), vec![2., 1., 0., 5., 4., 3.]);
        assert_eq!(o(3), vec![5., 4., 3., 2., 1., 0.]);
        assert_eq!(o(4), vec![3., 4., 5., 0., 1., 2.]);
        assert_eq!(o(5), vec![0., 3., 1., 4., 2., 5.]);
        // 6 = turn 90 degrees clockwise: the bottom-left pixel ends top-left.
        assert_eq!(o(6), vec![3., 0., 4., 1., 5., 2.]);
        assert_eq!(o(7), vec![5., 2., 4., 1., 3., 0.]);
        assert_eq!(o(8), vec![2., 5., 1., 4., 0., 3.]);
        assert_eq!((orient(&img, 6).width, orient(&img, 6).height), (2, 3));
    }

    #[test]
    fn straightening_keeps_proportions_and_has_no_empty_corners() {
        let img = Image::new(200, 100, 1, vec![1.0; 200 * 100]);
        let s = straighten(&img, 5.0);
        assert!(s.width < 200 && s.height < 100);
        let ratio = s.width as f32 / s.height as f32;
        assert!((ratio - 2.0).abs() < 0.05);
        assert!(s.data.iter().all(|&v| (v - 1.0).abs() < 1e-6));
    }

    #[test]
    fn straightening_turns_the_right_way() {
        // A bright pixel right of the centre moves up when turned counter-clockwise.
        let (w, h) = (101, 101);
        let mut d = vec![0f32; w * h];
        d[50 * w + 80] = 1.0;
        let s = straighten(&Image::new(w, h, 1, d), 10.0);
        let (mut bx, mut by, mut bv) = (0, 0, 0.0);
        for y in 0..s.height {
            for x in 0..s.width {
                if s.data[y * s.width + x] > bv {
                    bv = s.data[y * s.width + x];
                    bx = x;
                    by = y;
                }
            }
        }
        assert!(by < s.height / 2 && bx > s.width / 2, "{bx},{by}");
    }

    #[test]
    fn crop_fraction_cuts_the_right_part() {
        let img = numbered(10, 10);
        let c = crop_fraction(&img, [0.2, 0.3, 0.5, 0.6]);
        assert_eq!((c.width, c.height), (3, 3));
        assert_eq!(c.data[0], 32.0);
    }
}
