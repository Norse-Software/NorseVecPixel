//! Plane geometry for merging: 3x3 homographies and warping a picture through one.

use super::Img;
use crate::par::par_chunks;

/// A 3x3 matrix, row major, acting on homogeneous pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography(pub [f64; 9]);

impl Homography {
    pub const IDENTITY: Homography = Homography([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    pub fn translation(tx: f64, ty: f64) -> Self {
        Homography([1.0, 0.0, tx, 0.0, 1.0, ty, 0.0, 0.0, 1.0])
    }

    /// Where (x, y) goes; `None` when it lies at infinity.
    pub fn apply(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        if w.abs() < 1e-12 || !w.is_finite() {
            return None;
        }
        let px = (m[0] * x + m[1] * y + m[2]) / w;
        let py = (m[3] * x + m[4] * y + m[5]) / w;
        (px.is_finite() && py.is_finite()).then_some((px, py))
    }

    /// `self` after `first`: applies `first`, then `self`.
    pub fn after(&self, first: &Homography) -> Homography {
        let a = &self.0;
        let b = &first.0;
        let mut o = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                o[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
            }
        }
        Homography(o)
    }

    pub fn inverse(&self) -> Option<Homography> {
        let m = &self.0;
        let c = [
            m[4] * m[8] - m[5] * m[7],
            m[5] * m[6] - m[3] * m[8],
            m[3] * m[7] - m[4] * m[6],
        ];
        let det = m[0] * c[0] + m[1] * c[1] + m[2] * c[2];
        if det.abs() < 1e-14 || !det.is_finite() {
            return None;
        }
        let i = 1.0 / det;
        let inv = [
            c[0] * i,
            (m[2] * m[7] - m[1] * m[8]) * i,
            (m[1] * m[5] - m[2] * m[4]) * i,
            c[1] * i,
            (m[0] * m[8] - m[2] * m[6]) * i,
            (m[2] * m[3] - m[0] * m[5]) * i,
            c[2] * i,
            (m[1] * m[6] - m[0] * m[7]) * i,
            (m[0] * m[4] - m[1] * m[3]) * i,
        ];
        inv.iter().all(|v| v.is_finite()).then_some(Homography(inv))
    }

    /// Scaled so the last entry is 1 (when it is not near 0).
    pub fn normalised(&self) -> Homography {
        let s = self.0[8];
        if s.abs() < 1e-12 {
            return *self;
        }
        Homography(self.0.map(|v| v / s))
    }
}

/// Samples `img` at (x, y) (pixel centres at whole numbers + 0.5 is NOT used: pixel (i, j) is at
/// (i, j)) with bilinear weights on premultiplied colour; pixels outside count as transparent.
#[inline]
pub fn sample(img: &Img, x: f64, y: f64) -> [f32; 4] {
    let x0f = x.floor();
    let y0f = y.floor();
    if x0f < -1.0 || y0f < -1.0 || x0f >= img.w as f64 || y0f >= img.h as f64 {
        return [0.0; 4];
    }
    let fx = (x - x0f) as f32;
    let fy = (y - y0f) as f32;
    let x0 = x0f as i64;
    let y0 = y0f as i64;
    let mut acc = [0.0f32; 4];
    for (dy, wy) in [(0i64, 1.0 - fy), (1, fy)] {
        for (dx, wx) in [(0i64, 1.0 - fx), (1, fx)] {
            let w = wx * wy;
            if w <= 0.0 {
                continue;
            }
            let (px, py) = (x0 + dx, y0 + dy);
            if px < 0 || py < 0 || px >= img.w as i64 || py >= img.h as i64 {
                continue;
            }
            let p = img.px[py as usize * img.w + px as usize];
            acc[0] += p[0] * p[3] * w;
            acc[1] += p[1] * p[3] * w;
            acc[2] += p[2] * p[3] * w;
            acc[3] += p[3] * w;
        }
    }
    if acc[3] <= 1e-6 {
        return [0.0; 4];
    }
    [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3]]
}

/// A `ow` x `oh` picture whose pixel (x, y) is `img` sampled at `out_to_src` (x, y).
pub fn warp(img: &Img, out_to_src: &Homography, ow: usize, oh: usize) -> Img {
    let mut px = vec![[0.0f32; 4]; ow * oh];
    par_chunks(&mut px, ow.max(1), |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let (x, y) = ((i % ow) as f64, (i / ow) as f64);
            if let Some((sx, sy)) = out_to_src.apply(x, y) {
                *o = sample(img, sx, sy);
            }
        }
    });
    Img { w: ow, h: oh, px }
}

/// Like [`warp`] with any map from output to source pixel positions (`None` = nothing there).
pub fn warp_fn(
    img: &Img,
    ow: usize,
    oh: usize,
    map: &(impl Fn(f64, f64) -> Option<(f64, f64)> + Sync),
) -> Img {
    let mut px = vec![[0.0f32; 4]; ow * oh];
    par_chunks(&mut px, ow.max(1), |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            if let Some((sx, sy)) = map((i % ow) as f64, (i / ow) as f64) {
                *o = sample(img, sx, sy);
            }
        }
    });
    Img { w: ow, h: oh, px }
}

/// Solves `a x = b` for a small dense system (Gaussian elimination, partial pivoting).
/// `a` is `n` x `n` row major. `None` when the matrix is singular.
pub fn solve(a: &[f64], b: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut m: Vec<f64> = Vec::with_capacity(n * (n + 1));
    for r in 0..n {
        m.extend_from_slice(&a[r * n..r * n + n]);
        m.push(b[r]);
    }
    let w = n + 1;
    for col in 0..n {
        let (piv, best) = (col..n)
            .map(|r| (r, m[r * w + col].abs()))
            .max_by(|x, y| x.1.total_cmp(&y.1))?;
        if best < 1e-12 || !best.is_finite() {
            return None;
        }
        if piv != col {
            for c in 0..w {
                m.swap(col * w + c, piv * w + c);
            }
        }
        for r in col + 1..n {
            let f = m[r * w + col] / m[col * w + col];
            if f != 0.0 {
                for c in col..w {
                    m[r * w + c] -= f * m[col * w + c];
                }
            }
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let mut s = m[r * w + n];
        for c in r + 1..n {
            s -= m[r * w + c] * x[c];
        }
        x[r] = s / m[r * w + r];
        if !x[r].is_finite() {
            return None;
        }
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inverse_undoes_the_matrix() {
        let h = Homography([1.1, 0.2, 5.0, -0.1, 0.9, -3.0, 0.0004, 0.0002, 1.0]);
        let inv = h.inverse().unwrap();
        let (x, y) = h.apply(120.0, 80.0).unwrap();
        let (bx, by) = inv.apply(x, y).unwrap();
        assert!((bx - 120.0).abs() < 1e-6 && (by - 80.0).abs() < 1e-6);
        assert!(Homography([0.0; 9]).inverse().is_none());
    }

    #[test]
    fn a_whole_pixel_shift_moves_pixels_exactly_and_leaves_transparent_room() {
        let mut img = Img::empty(4, 1);
        for (i, v) in [0.1, 0.2, 0.3, 0.4].iter().enumerate() {
            img.px[i] = [*v, *v, *v, 1.0];
        }
        // Output pixel x reads source x - 1.
        let out = warp(&img, &Homography::translation(-1.0, 0.0), 4, 1);
        assert_eq!(out.px[0][3], 0.0);
        assert!((out.px[1][0] - 0.1).abs() < 1e-6 && out.px[1][3] == 1.0);
        assert!((out.px[3][0] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn linear_systems_are_solved_and_singular_ones_refused() {
        let x = solve(&[2.0, 1.0, 1.0, 3.0], &[5.0, 10.0], 2).unwrap();
        assert!((x[0] - 1.0).abs() < 1e-9 && (x[1] - 3.0).abs() < 1e-9);
        assert!(solve(&[1.0, 2.0, 2.0, 4.0], &[1.0, 2.0], 2).is_none());
    }
}
