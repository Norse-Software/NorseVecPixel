//! Selection algorithms: magic wand and outline extraction.

use nvp_core::{TiledImage, TiledMask};

fn close(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= tolerance)
}

/// Selects pixels similar to the one at (x, y). `tolerance` is the largest allowed difference
/// per channel (0..=255). With `contiguous`, only pixels connected to the seed (4-neighbours)
/// are selected; otherwise the whole layer is searched.
pub fn magic_wand(
    image: &TiledImage,
    x: u32,
    y: u32,
    tolerance: u8,
    contiguous: bool,
) -> TiledMask {
    let (w, h) = (image.width(), image.height());
    let mut mask = TiledMask::new(w, h);
    if x >= w || y >= h {
        return mask;
    }
    let seed = image.pixel(x, y);
    if !contiguous {
        for py in 0..h {
            for px in 0..w {
                if close(image.pixel(px, py), seed, tolerance) {
                    mask.set(px, py, 255);
                }
            }
        }
        return mask;
    }
    let mut visited = vec![false; (w as usize) * (h as usize)];
    let idx = |px: u32, py: u32| (py as usize) * (w as usize) + px as usize;
    let mut stack = vec![(x, y)];
    visited[idx(x, y)] = true;
    while let Some((px, py)) = stack.pop() {
        if !close(image.pixel(px, py), seed, tolerance) {
            continue;
        }
        mask.set(px, py, 255);
        let neighbours = [
            (px.wrapping_sub(1), py),
            (px + 1, py),
            (px, py.wrapping_sub(1)),
            (px, py + 1),
        ];
        for (nx, ny) in neighbours {
            if nx < w && ny < h && !visited[idx(nx, ny)] {
                visited[idx(nx, ny)] = true;
                stack.push((nx, ny));
            }
        }
    }
    mask
}

/// The border of the selected area (mask value >= 128) as line segments
/// `[x0, y0, x1, y1]` in image pixel coordinates, merged into runs.
pub fn outline(mask: &TiledMask) -> Vec<[f32; 4]> {
    let Some((x0, y0, x1, y1)) = mask.bounds() else {
        return Vec::new();
    };
    let inside =
        |x: i64, y: i64| -> bool { x >= 0 && y >= 0 && mask.get(x as u32, y as u32) >= 128 };
    let mut out = Vec::new();
    // Horizontal edges on the line between row y-1 and row y.
    for y in y0 as i64..=y1 as i64 {
        let mut run: Option<i64> = None;
        for x in x0 as i64..=x1 as i64 {
            let edge = x < x1 as i64 && inside(x, y - 1) != inside(x, y);
            match (edge, run) {
                (true, None) => run = Some(x),
                (false, Some(start)) => {
                    out.push([start as f32, y as f32, x as f32, y as f32]);
                    run = None;
                }
                _ => {}
            }
        }
    }
    // Vertical edges on the line between column x-1 and column x.
    for x in x0 as i64..=x1 as i64 {
        let mut run: Option<i64> = None;
        for y in y0 as i64..=y1 as i64 {
            let edge = y < y1 as i64 && inside(x - 1, y) != inside(x, y);
            match (edge, run) {
                (true, None) => run = Some(y),
                (false, Some(start)) => {
                    out.push([x as f32, start as f32, x as f32, y as f32]);
                    run = None;
                }
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_regions() -> TiledImage {
        // Red 10x10 square at (0,0), another red square at (20,0), blue everywhere else.
        let mut img = TiledImage::new(40, 10);
        img.fill_rect(0, 0, 40, 10, [0, 0, 255, 255]);
        img.fill_rect(0, 0, 10, 10, [255, 0, 0, 255]);
        img.fill_rect(20, 0, 10, 10, [250, 5, 0, 255]);
        img
    }

    #[test]
    fn contiguous_wand_stays_in_its_region() {
        let img = two_regions();
        let m = magic_wand(&img, 5, 5, 0, true);
        assert_eq!(m.bounds(), Some((0, 0, 10, 10)));
    }

    #[test]
    fn non_contiguous_wand_and_tolerance() {
        let img = two_regions();
        // The second square is slightly different red: tolerance 0 misses it, 10 gets it.
        let strict = magic_wand(&img, 5, 5, 0, false);
        assert_eq!(strict.bounds(), Some((0, 0, 10, 10)));
        let loose = magic_wand(&img, 5, 5, 10, false);
        assert_eq!(loose.bounds(), Some((0, 0, 30, 10)));
        assert_eq!(loose.get(15, 5), 0, "blue gap stays unselected");
        assert_eq!(loose.get(25, 5), 255);
    }

    #[test]
    fn wand_outside_the_image_selects_nothing() {
        let img = two_regions();
        assert!(magic_wand(&img, 100, 100, 0, true).is_empty());
    }

    #[test]
    fn outline_of_a_rectangle_is_four_merged_segments() {
        let m = TiledMask::rect(100, 100, 10, 20, 50, 60);
        let mut segs = outline(&m);
        segs.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        assert_eq!(segs.len(), 4, "{segs:?}");
        assert!(segs.contains(&[10.0, 20.0, 50.0, 20.0]));
        assert!(segs.contains(&[10.0, 60.0, 50.0, 60.0]));
        assert!(segs.contains(&[10.0, 20.0, 10.0, 60.0]));
        assert!(segs.contains(&[50.0, 20.0, 50.0, 60.0]));
        assert!(outline(&TiledMask::new(10, 10)).is_empty());
    }

    #[test]
    fn outline_of_a_selection_touching_the_image_edge_is_closed() {
        let m = TiledMask::rect(40, 40, 0, 0, 20, 20);
        assert_eq!(outline(&m).len(), 4);
    }
}

/// Fills a free-form polygon (even-odd rule) given in image pixel coordinates. Edges are
/// anti-aliased: exact horizontally, four sub-scanlines vertically.
pub fn lasso(width: u32, height: u32, points: &[(f32, f32)]) -> TiledMask {
    let mut mask = TiledMask::new(width, height);
    if points.len() < 3 || width == 0 || height == 0 {
        return mask;
    }
    let (min_y, max_y) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
        (lo.min(p.1), hi.max(p.1))
    });
    let y_start = min_y.floor().max(0.0) as u32;
    let y_end = (max_y.ceil().max(0.0) as u32).min(height);
    const SUB: u32 = 4;
    let mut row = vec![0.0f32; width as usize];
    for y in y_start..y_end {
        row.iter_mut().for_each(|v| *v = 0.0);
        for sub in 0..SUB {
            let sy = y as f32 + (sub as f32 + 0.5) / SUB as f32;
            let mut xs: Vec<f32> = Vec::new();
            for i in 0..points.len() {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                if (a.1 <= sy) != (b.1 <= sy) {
                    xs.push(a.0 + (sy - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(f32::total_cmp);
            for pair in xs.as_chunks::<2>().0 {
                let (x0, x1) = (pair[0].max(0.0), pair[1].min(width as f32));
                if x1 <= x0 {
                    continue;
                }
                let (c0, c1) = (
                    x0.floor() as usize,
                    (x1.ceil() as usize).min(width as usize),
                );
                for (x, v) in row.iter_mut().enumerate().take(c1).skip(c0) {
                    let cover = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                    *v += cover / SUB as f32;
                }
            }
        }
        for (x, v) in row.iter().enumerate() {
            if *v > 0.0 {
                mask.set(x as u32, y, (v.min(1.0) * 255.0).round() as u8);
            }
        }
    }
    mask
}

/// A dense copy of the mask over `bounds` grown by `pad` on every side.
pub(crate) struct Dense {
    pub(crate) x0: i64,
    pub(crate) y0: i64,
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) data: Vec<u8>,
}

impl Dense {
    pub(crate) fn from_mask(mask: &TiledMask, pad: u32) -> Option<Self> {
        let (bx0, by0, bx1, by1) = mask.bounds()?;
        let pad = i64::from(pad);
        let x0 = (i64::from(bx0) - pad).max(0);
        let y0 = (i64::from(by0) - pad).max(0);
        let x1 = (i64::from(bx1) + pad).min(i64::from(mask.width()));
        let y1 = (i64::from(by1) + pad).min(i64::from(mask.height()));
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut data = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                data[y * w + x] = mask.get((x0 + x as i64) as u32, (y0 + y as i64) as u32);
            }
        }
        Some(Self { x0, y0, w, h, data })
    }

    pub(crate) fn into_mask(self, width: u32, height: u32) -> TiledMask {
        let mut mask = TiledMask::new(width, height);
        for y in 0..self.h {
            for x in 0..self.w {
                let v = self.data[y * self.w + x];
                if v > 0 {
                    mask.set((self.x0 + x as i64) as u32, (self.y0 + y as i64) as u32, v);
                }
            }
        }
        mask
    }
}

/// One box-blur pass of half-width `r` along rows (or columns if `vertical`).
pub(crate) fn box_blur(d: &mut Dense, r: usize, vertical: bool) {
    let (len, lines) = if vertical { (d.h, d.w) } else { (d.w, d.h) };
    let at = |line: usize, i: usize| {
        if vertical {
            i * d.w + line
        } else {
            line * d.w + i
        }
    };
    let window = (2 * r + 1) as u32;
    let data = &d.data;
    // Every line is independent: the lines go to the threads, the results are put back after.
    let lines_out: Vec<Vec<u8>> = crate::par::par_lines(lines, |line| {
        let mut res = vec![0u8; len];
        let mut sum: u32 = (0..=r.min(len - 1))
            .map(|i| u32::from(data[at(line, i)]))
            .sum();
        for i in 0..len {
            res[i] = ((sum + window / 2) / window) as u8;
            if i + r + 1 < len {
                sum += u32::from(data[at(line, i + r + 1)]);
            }
            if i >= r {
                sum -= u32::from(data[at(line, i - r)]);
            }
        }
        res
    });
    let mut out = vec![0u8; d.data.len()];
    for (line, res) in lines_out.iter().enumerate() {
        for (i, v) in res.iter().enumerate() {
            out[at(line, i)] = *v;
        }
    }
    d.data = out;
}

/// Softens the edge of a selection: a blur whose reach is about `radius` pixels.
pub fn feather(mask: &TiledMask, radius: u32) -> TiledMask {
    if radius == 0 {
        return mask.clone();
    }
    let Some(mut d) = Dense::from_mask(mask, radius * 2 + 1) else {
        return mask.clone();
    };
    // Three box passes approximate a Gaussian.
    let r = (radius as usize).div_ceil(2).max(1);
    for _ in 0..3 {
        box_blur(&mut d, r, false);
        box_blur(&mut d, r, true);
    }
    d.into_mask(mask.width(), mask.height())
}

/// One dilation (`grow`) or erosion step with a cross or square 3x3 neighbourhood.
fn morph_step(d: &mut Dense, grow: bool, square: bool) {
    let mut out = d.data.clone();
    let (w, h) = (d.w as i64, d.h as i64);
    let data = &d.data;
    crate::par::par_chunks(&mut out, d.w.max(1), |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = (first + j) as i64;
            let (x, y) = (i % w, i / w);
            let mut best = data[i as usize];
            for (dx, dy) in [
                (-1i64, 0i64),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                if !square && dx != 0 && dy != 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                // Outside the dense area counts as unselected.
                let v = if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    0
                } else {
                    data[(ny * w + nx) as usize]
                };
                best = if grow { best.max(v) } else { best.min(v) };
            }
            *o = best;
        }
    });
    d.data = out;
}

/// Expands (`amount > 0`) or contracts (`amount < 0`) a selection by about `amount` pixels,
/// with a roughly round (octagonal) footprint.
pub fn grow_shrink(mask: &TiledMask, amount: i32) -> TiledMask {
    if amount == 0 {
        return mask.clone();
    }
    let steps = amount.unsigned_abs();
    let grow = amount > 0;
    let Some(mut d) = Dense::from_mask(mask, if grow { steps + 1 } else { 1 }) else {
        return mask.clone();
    };
    for i in 0..steps {
        // Alternating cross and square steps give an octagon instead of a diamond/square.
        morph_step(&mut d, grow, i % 2 == 1);
    }
    d.into_mask(mask.width(), mask.height())
}

#[cfg(test)]
mod refine_tests {
    use super::*;

    #[test]
    fn lasso_fills_a_triangle_and_respects_even_odd() {
        let tri = lasso(100, 100, &[(10.0, 10.0), (90.0, 10.0), (50.0, 90.0)]);
        assert_eq!(tri.get(50, 20), 255);
        assert_eq!(tri.get(15, 80), 0);
        assert_eq!(tri.get(95, 5), 0);

        // A square drawn twice around the same area cancels out with the even-odd rule.
        let sq = [(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)];
        let twice: Vec<_> = sq.iter().chain(sq.iter()).copied().collect();
        // (the doubled outline retraces the same edges, so every scanline crosses 4 edges)
        assert!(lasso(100, 100, &twice).is_empty());
        assert!(
            lasso(100, 100, &[(1.0, 1.0), (5.0, 5.0)]).is_empty(),
            "fewer than 3 points"
        );
    }

    #[test]
    fn lasso_edges_are_anti_aliased_and_clipped_to_the_image() {
        let m = lasso(
            50,
            50,
            &[(10.5, 10.0), (30.5, 10.0), (30.5, 30.0), (10.5, 30.0)],
        );
        assert_eq!(m.get(10, 20), 128, "half-covered column");
        assert_eq!(m.get(20, 20), 255);
        let off = lasso(
            20,
            20,
            &[
                (-50.0, -50.0),
                (500.0, -50.0),
                (500.0, 500.0),
                (-50.0, 500.0),
            ],
        );
        assert_eq!(off.get(0, 0), 255);
        assert_eq!(off.get(19, 19), 255);
    }

    #[test]
    fn feather_softens_the_edge_and_keeps_the_middle() {
        let hard = TiledMask::rect(200, 200, 60, 60, 140, 140);
        let soft = feather(&hard, 10);
        assert_eq!(soft.get(100, 100), 255, "centre stays selected");
        let edge = soft.get(60, 100);
        assert!(edge > 60 && edge < 200, "edge is half way: {edge}");
        assert!(
            soft.get(52, 100) > 0 && soft.get(52, 100) < edge,
            "fades outwards"
        );
        assert_eq!(soft.get(10, 100), 0, "far away stays unselected");
        assert_eq!(feather(&hard, 0).bounds(), hard.bounds());
        assert!(feather(&TiledMask::new(10, 10), 5).is_empty());
    }

    #[test]
    fn grow_and_shrink_move_the_edge_by_about_the_amount() {
        let m = TiledMask::rect(200, 200, 80, 80, 120, 120);
        let g = grow_shrink(&m, 5);
        assert_eq!(g.get(75, 100), 255);
        assert_eq!(g.get(74, 100), 0);
        assert_eq!(g.get(100, 75), 255);
        let s = grow_shrink(&m, -5);
        assert_eq!(s.bounds(), Some((85, 85, 115, 115)));
        // Growing by 5 and shrinking by 5 returns a rectangle's straight sides (corners may
        // stay slightly rounded).
        let back = grow_shrink(&g, -5);
        assert_eq!(back.get(100, 80), 255);
        assert_eq!(back.get(100, 79), 0);
        // Shrinking a small selection away completely.
        assert!(grow_shrink(&TiledMask::rect(50, 50, 10, 10, 14, 14), -5).is_empty());
        // Selections touching the image edge do not wrap or panic.
        let edge = TiledMask::rect(50, 50, 0, 0, 10, 10);
        assert_eq!(grow_shrink(&edge, 3).get(12, 5), 255);
    }
}
