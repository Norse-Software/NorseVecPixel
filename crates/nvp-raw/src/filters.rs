//! Neighbourhood filters on single planes of f32: Gaussian blur, a bilateral filter (Tomasi and
//! Manduchi, "Bilateral filtering for gray and color images", ICCV 1998) and box reduction.

/// The normalised Gaussian kernel for `sigma` (3 sigma each side).
pub fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let sigma = sigma.max(0.01);
    let r = (sigma * 3.0).ceil().clamp(1.0, 200.0) as isize;
    let mut k: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let s: f32 = k.iter().sum();
    for v in &mut k {
        *v /= s;
    }
    k
}

/// Separable Gaussian blur of a `w` x `h` plane (edges repeated).
pub fn gaussian_blur(p: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.05 || w == 0 || h == 0 {
        return p.to_vec();
    }
    let k = gaussian_kernel(sigma);
    let r = (k.len() / 2) as isize;
    let mut tmp = vec![0f32; w * h];
    crate::par::rows(&mut tmp, w, |y, row| {
        let src = &p[y * w..(y + 1) * w];
        for (x, out) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for (i, kv) in k.iter().enumerate() {
                let sx = (x as isize + i as isize - r).clamp(0, w as isize - 1) as usize;
                s += kv * src[sx];
            }
            *out = s;
        }
    });
    let mut out = vec![0f32; w * h];
    crate::par::rows(&mut out, w, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for (i, kv) in k.iter().enumerate() {
                let sy = (y as isize + i as isize - r).clamp(0, h as isize - 1) as usize;
                s += kv * tmp[sy * w + x];
            }
            *o = s;
        }
    });
    out
}

/// Bilateral filter: weights fall off with distance (`sigma_s` pixels) and with the difference of
/// values (`sigma_r`). The window is `2 * ceil(2 sigma_s) + 1` wide, at most 13.
pub fn bilateral(p: &[f32], w: usize, h: usize, sigma_s: f32, sigma_r: f32) -> Vec<f32> {
    if sigma_s <= 0.05 || sigma_r <= 0.0 || w == 0 || h == 0 {
        return p.to_vec();
    }
    let r = (2.0 * sigma_s).ceil().clamp(1.0, 6.0) as isize;
    let mut spatial = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            let d2 = (dx * dx + dy * dy) as f32;
            spatial.push((dx, dy, (-d2 / (2.0 * sigma_s * sigma_s)).exp()));
        }
    }
    let inv_r = 1.0 / (2.0 * sigma_r * sigma_r);
    let mut out = vec![0f32; w * h];
    crate::par::rows(&mut out, w, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let c = p[y * w + x];
            let (mut s, mut ws) = (0.0f32, 0.0f32);
            for &(dx, dy, g) in &spatial {
                let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                let v = p[sy * w + sx];
                let d = v - c;
                let wt = g * (-d * d * inv_r).exp();
                s += wt * v;
                ws += wt;
            }
            *o = if ws > 0.0 { s / ws } else { c };
        }
    });
    out
}

/// Reduces an interleaved image with `ch` channels by an integer factor (box average).
pub fn reduce(img: &[f32], w: usize, h: usize, ch: usize, f: usize) -> (Vec<f32>, usize, usize) {
    if f <= 1 {
        return (img.to_vec(), w, h);
    }
    let (ow, oh) = ((w / f).max(1), (h / f).max(1));
    let mut out = vec![0f32; ow * oh * ch];
    crate::par::rows(&mut out, ow * ch, |y, row| {
        for x in 0..ow {
            for c in 0..ch {
                let mut s = 0.0;
                let mut n = 0;
                for sy in y * f..((y + 1) * f).min(h) {
                    for sx in x * f..((x + 1) * f).min(w) {
                        s += img[(sy * w + sx) * ch + c];
                        n += 1;
                    }
                }
                row[x * ch + c] = s / n.max(1) as f32;
            }
        }
    });
    (out, ow, oh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_flat_planes_and_the_mean() {
        let p = vec![0.5f32; 30 * 20];
        let b = gaussian_blur(&p, 30, 20, 2.0);
        assert!(b.iter().all(|v| (v - 0.5).abs() < 1e-5));
        let mut q = vec![0f32; 31 * 31];
        q[15 * 31 + 15] = 1.0;
        let b = gaussian_blur(&q, 31, 31, 2.0);
        let s: f32 = b.iter().sum();
        assert!((s - 1.0).abs() < 1e-4);
        assert!(b[15 * 31 + 15] < 0.1 && b[15 * 31 + 16] > 0.0);
    }

    #[test]
    fn bilateral_smooths_noise_but_keeps_a_step() {
        let (w, h) = (24, 8);
        let mut p = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let noise = if (x * 7 + y * 13) % 5 == 0 {
                    0.02
                } else {
                    -0.005
                };
                p[y * w + x] = if x < 12 { 0.2 } else { 0.8 } + noise;
            }
        }
        let b = bilateral(&p, w, h, 1.5, 0.05);
        // The step stays a step...
        assert!(b[4 * w + 10] < 0.25 && b[4 * w + 13] > 0.75);
        // ...and the noise is smaller.
        let var = |v: &[f32]| {
            let row = &v[4 * w..4 * w + 10];
            let m: f32 = row.iter().sum::<f32>() / 10.0;
            row.iter().map(|x| (x - m).powi(2)).sum::<f32>()
        };
        assert!(var(&b) < var(&p) * 0.5);
    }

    #[test]
    fn reduce_averages_blocks() {
        let img: Vec<f32> = (0..16).map(|i| i as f32).collect();
        let (o, w, h) = reduce(&img, 4, 4, 1, 2);
        assert_eq!((w, h), (2, 2));
        assert_eq!(o, vec![2.5, 4.5, 10.5, 12.5]);
    }
}
