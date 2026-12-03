//! Pixel-perfect lines: a stroke that walks the pixels one by one, without the
//! "L-shaped" corners a plain Bresenham line makes where the pointer turns.
//!
//! The pointer positions are floored to pixels, joined with Bresenham lines, and every pixel
//! `b` that sits between two others `a` and `c` at a right angle (`a` and `c` touch each other
//! diagonally, so `b` adds nothing but a thick corner) is dropped. The filter looks one pixel
//! ahead, so the stream is one pixel behind the pointer; `finish` flushes the last one.

/// The pixels of the Bresenham line from `a` to `b`, both ends included.
pub fn line(a: (i32, i32), b: (i32, i32)) -> Vec<(i32, i32)> {
    let (mut x, mut y) = a;
    let (dx, dy) = ((b.0 - a.0).abs(), -(b.1 - a.1).abs());
    let (sx, sy) = (
        if a.0 < b.0 { 1 } else { -1 },
        if a.1 < b.1 { 1 } else { -1 },
    );
    let mut err = dx + dy;
    let mut out = Vec::with_capacity((dx.max(-dy) + 1) as usize);
    loop {
        out.push((x, y));
        if (x, y) == b {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
    out
}

fn touching(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() == 1
}

/// Whether `b` is the inner corner of an L between `a` and `c`.
fn is_l(a: (i32, i32), b: (i32, i32), c: (i32, i32)) -> bool {
    touching(a, b) && touching(b, c) && (a.0 - c.0).abs() == 1 && (a.1 - c.1).abs() == 1
}

/// The streaming filter: feed pointer positions, get final pixels.
#[derive(Clone, Debug, Default)]
pub struct PixelPerfect {
    /// The pixel of the last pointer position.
    at: Option<(i32, i32)>,
    /// The last pixel that was handed out.
    prev: Option<(i32, i32)>,
    /// The newest pixel, not handed out yet (it may still turn out to be an L corner).
    held: Option<(i32, i32)>,
}

impl PixelPerfect {
    pub fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, q: (i32, i32), out: &mut Vec<(i32, i32)>) {
        match self.held {
            None => self.held = Some(q),
            Some(h) if h == q => {}
            Some(h) => {
                if self.prev.is_some_and(|a| is_l(a, h, q)) {
                    self.held = Some(q);
                } else {
                    out.push(h);
                    self.prev = Some(h);
                    self.held = Some(q);
                }
            }
        }
    }

    /// A pointer position in image pixels; returns the pixels that became final.
    pub fn feed(&mut self, x: f32, y: f32) -> Vec<(i32, i32)> {
        let p = (x.floor() as i32, y.floor() as i32);
        let mut out = Vec::new();
        match self.at {
            None => self.push(p, &mut out),
            Some(last) if last == p => {}
            Some(last) => {
                for q in line(last, p).into_iter().skip(1) {
                    self.push(q, &mut out);
                }
            }
        }
        self.at = Some(p);
        out
    }

    /// The stroke ends: hands out the pixel still held back.
    pub fn finish(&mut self) -> Vec<(i32, i32)> {
        self.at = None;
        self.prev = None;
        self.held.take().into_iter().collect()
    }
}

/// The whole filter at once (what the streaming filter hands out in total).
pub fn pixel_perfect(points: &[(f32, f32)]) -> Vec<(i32, i32)> {
    let mut f = PixelPerfect::new();
    let mut out = Vec::new();
    for &(x, y) in points {
        out.extend(f.feed(x, y));
    }
    out.extend(f.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bresenham_includes_both_ends_and_is_connected() {
        let l = line((0, 0), (5, 2));
        assert_eq!(l.first(), Some(&(0, 0)));
        assert_eq!(l.last(), Some(&(5, 2)));
        assert_eq!(l.len(), 6);
        for w in l.windows(2) {
            assert!((w[0].0 - w[1].0).abs() <= 1 && (w[0].1 - w[1].1).abs() <= 1);
        }
        assert_eq!(line((3, 3), (3, 3)), vec![(3, 3)]);
        assert_eq!(line((2, 0), (0, 0)), vec![(2, 0), (1, 0), (0, 0)]);
    }

    #[test]
    fn a_right_angle_loses_its_inner_corner() {
        // Right then down: a plain walk gives (0,0) (1,0) (1,1); the corner (1,0) goes.
        let out = pixel_perfect(&[(0.5, 0.5), (1.5, 0.5), (1.5, 1.5)]);
        assert_eq!(out, vec![(0, 0), (1, 1)]);
    }

    #[test]
    fn straight_lines_and_diagonals_are_untouched() {
        let out = pixel_perfect(&[(0.5, 0.5), (4.5, 0.5)]);
        assert_eq!(out, line((0, 0), (4, 0)));
        let out = pixel_perfect(&[(0.5, 0.5), (3.5, 3.5)]);
        assert_eq!(out, line((0, 0), (3, 3)));
    }

    #[test]
    fn no_pixel_of_the_result_is_an_l_corner_and_the_path_stays_connected() {
        // A wobbly hand-drawn path.
        let pts: Vec<(f32, f32)> = (0..60)
            .map(|i| {
                let t = i as f32 * 0.4;
                (10.0 + t * 1.3, 10.0 + (t * 0.9).sin() * 6.0 + t * 0.2)
            })
            .collect();
        let out = pixel_perfect(&pts);
        for w in out.windows(3) {
            assert!(!is_l(w[0], w[1], w[2]), "L corner at {:?}", w[1]);
        }
        for w in out.windows(2) {
            assert!(
                (w[0].0 - w[1].0).abs() <= 1 && (w[0].1 - w[1].1).abs() <= 1,
                "gap between {:?} and {:?}",
                w[0],
                w[1]
            );
        }
        // And it is no longer than the plain walk.
        let mut plain = Vec::new();
        for w in pts.windows(2) {
            let (a, b) = (
                (w[0].0.floor() as i32, w[0].1.floor() as i32),
                (w[1].0.floor() as i32, w[1].1.floor() as i32),
            );
            plain.extend(line(a, b));
        }
        plain.dedup();
        assert!(out.len() <= plain.len());
    }

    #[test]
    fn a_pixel_perfect_stroke_paints_exactly_the_pixels_of_the_filter() {
        use crate::{Brush, StrokePath};
        use nvp_core::{LayerId, StrokeRecorder, TiledImage};
        let pts = [(2.5f32, 2.5f32), (6.5, 2.5), (6.5, 6.5)];
        let paint = |perfect: bool| {
            let mut img = TiledImage::new(12, 12);
            let mut rec = StrokeRecorder::new(LayerId(1));
            let brush = Brush {
                radius: 0.5,
                hardness: 1.0,
                ..Brush::default()
            };
            let mut path = StrokePath::new();
            path.set_pixel_perfect(perfect);
            for (x, y) in pts {
                path.add_point(&mut img, &mut rec, &brush, None, x, y);
            }
            path.end(&mut img, &mut rec, &brush, None);
            let mut set = Vec::new();
            for y in 0..12 {
                for x in 0..12 {
                    if img.pixel(x, y)[3] > 0 {
                        set.push((x as i32, y as i32));
                    }
                }
            }
            set
        };
        let mut want = pixel_perfect(&pts);
        want.sort();
        let mut got = paint(true);
        got.sort();
        assert_eq!(got, want);
        assert!(!got.contains(&(6, 2)), "the inner corner is gone");
        assert!(got.contains(&(5, 2)) && got.contains(&(6, 3)));
        // Without the mode the corner is there (the plain brush paints it).
        assert!(paint(false).contains(&(6, 2)));
    }

    #[test]
    fn a_click_gives_one_pixel_and_the_stream_is_one_behind() {
        let mut f = PixelPerfect::new();
        assert!(f.feed(4.2, 7.9).is_empty(), "held back");
        assert_eq!(f.finish(), vec![(4, 7)]);
        let mut f = PixelPerfect::new();
        assert!(f.feed(0.5, 0.5).is_empty());
        assert_eq!(f.feed(1.5, 0.5), vec![(0, 0)]);
    }
}
