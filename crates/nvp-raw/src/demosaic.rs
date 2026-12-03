//! Demosaicing: from one colour per pixel (a 2 x 2 colour filter array) to RGB.
//!
//! * `bilinear`: each missing colour is the mean of the pixels of that colour in the 3 x 3
//!   neighbourhood (for a Bayer pattern this is classic bilinear interpolation).
//! * `malvar`: gradient-corrected linear interpolation, H. S. Malvar, L. He and R. Cutler,
//!   "High-quality linear interpolation for demosaicing of Bayer-patterned color images",
//!   ICASSP 2004. The four 5 x 5 filters of the paper (figure 2) are used as published.
//! * `superpixel`: every 2 x 2 cell becomes one RGB pixel (half size; for quick previews).
//!
//! Borders are handled by mirroring (pixel -k is pixel k), which keeps the pattern phase.
//! Output is interleaved RGB, f32.

use crate::Cfa;

#[inline]
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let mut i = i;
    // At most two reflections are needed for the small offsets used here.
    if i < 0 {
        i = -i;
    }
    if i >= n {
        i = 2 * (n - 1) - i;
    }
    i.clamp(0, n - 1) as usize
}

/// Classic bilinear demosaic for any 2 x 2 pattern holding red, green and blue.
pub fn bilinear(m: &[f32], w: usize, h: usize, cfa: &Cfa) -> Vec<f32> {
    let mut out = vec![0f32; w * h * 3];
    // For each pattern phase and colour, the 3 x 3 offsets that carry that colour.
    let mut offs: Vec<Vec<Vec<(isize, isize)>>> = vec![vec![Vec::new(); 3]; 4];
    for py in 0..2 {
        for px in 0..2 {
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let c = cfa.colour(
                        (px as isize + dx + 2) as usize,
                        (py as isize + dy + 2) as usize,
                    );
                    offs[py * 2 + px][c].push((dx, dy));
                }
            }
        }
    }
    crate::par::rows(&mut out, w * 3, |y, row| {
        for x in 0..w {
            let phase = &offs[(y % 2) * 2 + x % 2];
            let here = cfa.colour(x, y);
            for c in 0..3 {
                row[x * 3 + c] = if c == here {
                    m[y * w + x]
                } else {
                    let list = &phase[c];
                    let s: f32 = list
                        .iter()
                        .map(|&(dx, dy)| {
                            m[mirror(y as isize + dy, h) * w + mirror(x as isize + dx, w)]
                        })
                        .sum();
                    s / list.len().max(1) as f32
                };
            }
        }
    });
    out
}

/// Malvar-He-Cutler demosaic. Patterns that are not Bayer fall back to `bilinear`.
pub fn malvar(m: &[f32], w: usize, h: usize, cfa: &Cfa) -> Vec<f32> {
    if !cfa.is_bayer() || w < 3 || h < 3 {
        return bilinear(m, w, h, cfa);
    }
    let mut out = vec![0f32; w * h * 3];
    crate::par::rows(&mut out, w * 3, |y, row| {
        let at = |dx: isize, dy: isize, x: usize| -> f32 {
            m[mirror(y as isize + dy, h) * w + mirror(x as isize + dx, w)]
        };
        for x in 0..w {
            let here = cfa.colour(x, y);
            let v = m[y * w + x];
            let p = |dx, dy| at(dx, dy, x);
            // Figure 2 of the paper (all filters divided by 8).
            let g_at_rb = || {
                (4.0 * v + 2.0 * (p(-1, 0) + p(1, 0) + p(0, -1) + p(0, 1))
                    - (p(-2, 0) + p(2, 0) + p(0, -2) + p(0, 2)))
                    / 8.0
            };
            // The colour of the horizontal neighbours, at a green pixel.
            let along_row = || {
                (5.0 * v + 4.0 * (p(-1, 0) + p(1, 0))
                    - (p(-2, 0) + p(2, 0))
                    - (p(-1, -1) + p(1, -1) + p(-1, 1) + p(1, 1))
                    + 0.5 * (p(0, -2) + p(0, 2)))
                    / 8.0
            };
            // The colour of the vertical neighbours, at a green pixel.
            let along_col = || {
                (5.0 * v + 4.0 * (p(0, -1) + p(0, 1))
                    - (p(0, -2) + p(0, 2))
                    - (p(-1, -1) + p(1, -1) + p(-1, 1) + p(1, 1))
                    + 0.5 * (p(-2, 0) + p(2, 0)))
                    / 8.0
            };
            // Red at a blue pixel, or blue at a red one.
            let diagonal = || {
                (6.0 * v + 2.0 * (p(-1, -1) + p(1, -1) + p(-1, 1) + p(1, 1))
                    - 1.5 * (p(-2, 0) + p(2, 0) + p(0, -2) + p(0, 2)))
                    / 8.0
            };
            let mut rgb = [0f32; 3];
            match here {
                1 => {
                    rgb[1] = v;
                    let row_colour = cfa.colour(x + 1, y);
                    let col_colour = 2 - row_colour; // the other of red (0) and blue (2)
                    rgb[row_colour] = along_row();
                    rgb[col_colour] = along_col();
                }
                c => {
                    rgb[c] = v;
                    rgb[1] = g_at_rb();
                    rgb[2 - c] = diagonal();
                }
            }
            for (k, value) in rgb.iter().enumerate() {
                row[x * 3 + k] = value.max(0.0);
            }
        }
    });
    out
}

/// Half-size demosaic: every 2 x 2 cell becomes one pixel with the mean of each colour in it.
pub fn superpixel(m: &[f32], w: usize, h: usize, cfa: &Cfa) -> (Vec<f32>, usize, usize) {
    let (ow, oh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0f32; ow * oh * 3];
    crate::par::rows(&mut out, ow * 3, |y, row| {
        for x in 0..ow {
            let mut sum = [0f32; 3];
            let mut n = [0u32; 3];
            for dy in 0..2 {
                for dx in 0..2 {
                    let (sx, sy) = ((2 * x + dx).min(w - 1), (2 * y + dy).min(h - 1));
                    let c = cfa.colour(sx, sy);
                    sum[c] += m[sy * w + sx];
                    n[c] += 1;
                }
            }
            for c in 0..3 {
                row[x * 3 + c] = if n[c] > 0 { sum[c] / n[c] as f32 } else { 0.0 };
            }
        }
    });
    (out, ow, oh)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATTERNS: [[u8; 4]; 4] = [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]];

    fn mosaic(w: usize, h: usize, cfa: &Cfa, f: impl Fn(usize, usize, usize) -> f32) -> Vec<f32> {
        let mut m = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                m[y * w + x] = f(x, y, cfa.colour(x, y));
            }
        }
        m
    }

    #[test]
    fn a_flat_colour_comes_back_exactly_for_every_phase() {
        let colour = [0.2f32, 0.5, 0.8];
        for p in PATTERNS {
            let cfa = Cfa {
                width: 2,
                height: 2,
                pattern: p,
            };
            let m = mosaic(9, 7, &cfa, |_, _, c| colour[c]);
            for out in [bilinear(&m, 9, 7, &cfa), malvar(&m, 9, 7, &cfa)] {
                for px in out.chunks(3) {
                    for c in 0..3 {
                        assert!((px[c] - colour[c]).abs() < 1e-6, "{p:?} {px:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn linear_ramps_are_exact_away_from_the_border() {
        // Each colour a different plane: both methods are exact on linear functions.
        let f = |x: usize, y: usize, c: usize| {
            let (x, y) = (x as f32, y as f32);
            [
                0.1 + 0.01 * x + 0.02 * y,
                0.3 + 0.015 * x - 0.005 * y,
                0.2 - 0.004 * x + 0.012 * y,
            ][c]
        };
        for p in PATTERNS {
            let cfa = Cfa {
                width: 2,
                height: 2,
                pattern: p,
            };
            let (w, h) = (16, 14);
            let m = mosaic(w, h, &cfa, f);
            for (name, out) in [
                ("bilinear", bilinear(&m, w, h, &cfa)),
                ("malvar", malvar(&m, w, h, &cfa)),
            ] {
                for y in 2..h - 2 {
                    for x in 2..w - 2 {
                        for c in 0..3 {
                            let got = out[(y * w + x) * 3 + c];
                            assert!(
                                (got - f(x, y, c)).abs() < 1e-5,
                                "{name} {p:?} ({x},{y}) c{c}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn malvar_keeps_edges_sharper_than_bilinear() {
        // A sharp vertical edge in a grey picture: bilinear makes coloured fringes, the
        // gradient-corrected filters fewer.
        let cfa = Cfa {
            width: 2,
            height: 2,
            pattern: [0, 1, 1, 2],
        };
        let (w, h) = (20, 12);
        let m = mosaic(w, h, &cfa, |x, _, _| if x < 10 { 0.1 } else { 0.9 });
        let err = |out: &[f32]| -> f32 {
            let mut e = 0.0;
            for y in 2..h - 2 {
                for x in 2..w - 2 {
                    let px = &out[(y * w + x) * 3..][..3];
                    e += (px[0] - px[1]).abs() + (px[2] - px[1]).abs();
                }
            }
            e
        };
        assert!(err(&malvar(&m, w, h, &cfa)) < err(&bilinear(&m, w, h, &cfa)));
    }

    #[test]
    fn superpixel_averages_each_cell() {
        let cfa = Cfa {
            width: 2,
            height: 2,
            pattern: [1, 0, 2, 1],
        };
        let m = vec![0.4, 0.9, 0.2, 0.6]; // G R / B G
        let (out, w, h) = superpixel(&m, 2, 2, &cfa);
        assert_eq!((w, h), (1, 1));
        assert!(
            (out[0] - 0.9).abs() < 1e-6
                && (out[1] - 0.5).abs() < 1e-6
                && (out[2] - 0.2).abs() < 1e-6
        );
    }
}
