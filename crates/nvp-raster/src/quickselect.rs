//! Quick Selection: a brush-driven region selection by graph cut.
//!
//! The person paints over what they want (foreground strokes) and, optionally, over what they do
//! not want (background strokes). The picture is segmented by a minimum cut of the usual
//! two-label energy of interactive segmentation (Boykov and Jolly, "Interactive Graph Cuts for
//! Optimal Boundary and Region Segmentation", ICCV 2001; colour models as in Rother, Kolmogorov
//! and Blake, "GrabCut", SIGGRAPH 2004):
//!
//! * data term: `-ln p(colour)` under a Gaussian mixture model (up to five components, full
//!   covariance) fitted to the foreground strokes, and another one fitted to the background;
//! * smoothness term between 4-neighbours: `lambda * exp(-beta |c_p - c_q|^2)` with `beta` the
//!   inverse of twice the mean squared neighbour difference, so cuts prefer colour edges;
//! * stroke pixels are hard constraints (infinite terminal links).
//!
//! When there are (almost) no background strokes, the background model is fitted to pixels
//! farther than about two brush radii from the foreground strokes (optionally only from a given
//! region, e.g. what is not selected yet), the cut is made, and both models are fitted again to
//! the result once more (the GrabCut iteration). Finally only the parts of the result that are
//! connected to a foreground stroke are kept, so a click selects the region it is in and not every
//! patch of a similar colour elsewhere.
//!
//! Big pictures are segmented on a reduced copy (longer side `max_side`, at most about a
//! megapixel) and the result is brought back to full size with the guided filter (`guided.rs`)
//! using the full picture as the guide, so the edge follows the real picture's edges. The
//! mixture models are fitted by binary splitting along the principal axis (the
//! Orchard-Bouman-style initialisation GrabCut uses) and a few hard-assignment rounds; every step
//! is sequential or a pure function per pixel, so the result does not depend on the thread count.

#![allow(clippy::needless_range_loop)]

use nvp_core::TiledMask;

use crate::graphcut::{Graph, grid};
use crate::guided::guided_color;
use crate::matting::{MatteParams, distance_to, reduce_factor, reduce_mask, select_and_mask};
use crate::selecttools::{RefineParams, mask_from_fn};

/// Default longer side of the working copy.
pub const MAX_SIDE: usize = 1024;
/// The working copy never has more pixels than this.
pub const MAX_WORK_PIXELS: usize = 1 << 20;
/// Longer side of the copy used for the live preview while dragging.
pub const PREVIEW_SIDE: usize = 256;
/// Gaussians per colour model.
const COMPONENTS: usize = 5;
/// Samples used to fit a colour model at most.
const MAX_SAMPLES: usize = 24_000;
/// Fewer background stroke pixels than this: the background model is found automatically.
const MIN_SEEDS: usize = 16;
/// Energies are multiplied by this before being rounded to the integer capacities of the cut.
const SCALE: f64 = 32.0;
/// The largest data term (nats).
const MAX_COST: f64 = 40.0;
/// Capacity of a hard constraint.
const HARD: i32 = 1 << 24;

/// One brush stroke, in the coordinates of the picture it is applied to.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub points: Vec<(f32, f32)>,
    /// Brush radius in pixels.
    pub radius: f32,
    /// True = this is what to select; false = what not to select.
    pub foreground: bool,
}

/// Settings of `quick_select`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuickParams {
    /// Longer side of the working copy (the picture is reduced when it is bigger).
    pub max_side: usize,
    /// Weight of the smoothness term (higher = shorter, smoother outlines). Default 50.
    pub smoothness: f32,
    /// Refine the result's edge with Select and Mask (radius 2) afterwards.
    pub auto_enhance: bool,
}

impl Default for QuickParams {
    fn default() -> Self {
        Self {
            max_side: MAX_SIDE,
            smoothness: 50.0,
            auto_enhance: false,
        }
    }
}

// ------------------------------------------------------------------ colour models

#[derive(Clone, Copy, Debug)]
struct Gauss {
    mean: [f64; 3],
    inv: [[f64; 3]; 3],
    /// `ln(weight) - ln(sqrt((2 pi)^3 det))`.
    log_norm: f64,
}

/// A Gaussian mixture model of colours (0..1 per channel).
#[derive(Clone, Debug)]
pub struct Gmm {
    comps: Vec<Gauss>,
}

/// Mean and covariance (regularised) of some samples.
fn stats(samples: &[[f32; 3]], idx: &[usize]) -> ([f64; 3], [[f64; 3]; 3]) {
    let n = idx.len().max(1) as f64;
    let mut m = [0.0f64; 3];
    for &i in idx {
        for c in 0..3 {
            m[c] += f64::from(samples[i][c]);
        }
    }
    m = m.map(|v| v / n);
    let mut cov = [[0.0f64; 3]; 3];
    for &i in idx {
        let d = [0, 1, 2].map(|c| f64::from(samples[i][c]) - m[c]);
        for a in 0..3 {
            for b in 0..3 {
                cov[a][b] += d[a] * d[b];
            }
        }
    }
    for a in 0..3 {
        for b in 0..3 {
            cov[a][b] /= n;
        }
        // Keeps flat colours (zero spread) usable and limits how sharp a component can be.
        cov[a][a] += 2e-4;
    }
    (m, cov)
}

fn det3(m: &[[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

fn inverse3(m: &[[f64; 3]; 3]) -> Option<([[f64; 3]; 3], f64)> {
    let det = det3(m);
    if !(det.is_finite() && det > 1e-30) {
        return None;
    }
    let c =
        |r0: usize, c0: usize, r1: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let adj = [
        [c(1, 1, 2, 2), -c(0, 1, 2, 2), c(0, 1, 1, 2)],
        [-c(1, 0, 2, 2), c(0, 0, 2, 2), -c(0, 0, 1, 2)],
        [c(1, 0, 2, 1), -c(0, 0, 2, 1), c(0, 0, 1, 1)],
    ];
    Some((adj.map(|r| r.map(|v| v / det)), det))
}

/// The direction of largest spread (power iteration) and its variance.
fn principal(cov: &[[f64; 3]; 3]) -> ([f64; 3], f64) {
    let mut v = [0.577_350_269, 0.577_350_269, 0.577_350_269];
    let mut lambda = 0.0;
    for _ in 0..40 {
        let w = [0, 1, 2].map(|a| (0..3).map(|b| cov[a][b] * v[b]).sum::<f64>());
        let n = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
        if !(n.is_finite() && n > 1e-300) {
            return (v, 0.0);
        }
        lambda = n;
        v = w.map(|x| x / n);
    }
    (v, lambda)
}

impl Gmm {
    /// Fits a model with up to `k` components to the samples. `None` without samples.
    pub fn fit(samples: &[[f32; 3]], k: usize) -> Option<Gmm> {
        if samples.is_empty() {
            return None;
        }
        let k = k.clamp(1, 8);
        // Binary splitting along the principal axis of the cluster with the most spread.
        let mut clusters: Vec<Vec<usize>> = vec![(0..samples.len()).collect()];
        while clusters.len() < k {
            let mut best: Option<(usize, f64)> = None;
            for (ci, c) in clusters.iter().enumerate() {
                if c.len() < 2 {
                    continue;
                }
                let (_, cov) = stats(samples, c);
                let (_, l) = principal(&cov);
                if l > 3e-4 && best.is_none_or(|(_, bl)| l > bl) {
                    best = Some((ci, l));
                }
            }
            let Some((ci, _)) = best else { break };
            let c = std::mem::take(&mut clusters[ci]);
            let (m, cov) = stats(samples, &c);
            let (v, _) = principal(&cov);
            let at = v[0] * m[0] + v[1] * m[1] + v[2] * m[2];
            let (a, b): (Vec<usize>, Vec<usize>) = c.iter().partition(|&&i| {
                let s = samples[i];
                v[0] * f64::from(s[0]) + v[1] * f64::from(s[1]) + v[2] * f64::from(s[2]) <= at
            });
            if a.is_empty() || b.is_empty() {
                clusters[ci] = c;
                break;
            }
            clusters[ci] = a;
            clusters.push(b);
        }
        let mut model = Self::from_clusters(samples, &clusters)?;
        // A few rounds of hard assignment to the most likely component.
        for _ in 0..3 {
            let mut next: Vec<Vec<usize>> = vec![Vec::new(); model.comps.len()];
            for (i, s) in samples.iter().enumerate() {
                let c = [0, 1, 2].map(|j| f64::from(s[j]));
                let mut best = (0usize, f64::NEG_INFINITY);
                for (gi, g) in model.comps.iter().enumerate() {
                    let l = g.log_norm - 0.5 * mahalanobis(g, &c);
                    if l > best.1 {
                        best = (gi, l);
                    }
                }
                next[best.0].push(i);
            }
            next.retain(|c| !c.is_empty());
            match Self::from_clusters(samples, &next) {
                Some(m) => model = m,
                None => break,
            }
        }
        Some(model)
    }

    fn from_clusters(samples: &[[f32; 3]], clusters: &[Vec<usize>]) -> Option<Gmm> {
        let total = clusters.iter().map(Vec::len).sum::<usize>().max(1) as f64;
        let comps: Vec<Gauss> = clusters
            .iter()
            .filter(|c| !c.is_empty())
            .filter_map(|c| {
                let (mean, cov) = stats(samples, c);
                let (inv, det) = inverse3(&cov)?;
                let w = c.len() as f64 / total;
                Some(Gauss {
                    mean,
                    inv,
                    log_norm: w.ln() - 0.5 * ((2.0 * std::f64::consts::PI).powi(3) * det).ln(),
                })
            })
            .collect();
        (!comps.is_empty()).then_some(Gmm { comps })
    }

    /// `-ln p(colour)`, limited to 0..`MAX_COST` relative to the model's peak.
    pub fn cost(&self, c: [f32; 3]) -> f64 {
        let c = c.map(f64::from);
        let mut best = f64::NEG_INFINITY;
        let ls: Vec<f64> = self
            .comps
            .iter()
            .map(|g| {
                let l = g.log_norm - 0.5 * mahalanobis(g, &c);
                best = best.max(l);
                l
            })
            .collect();
        if !best.is_finite() {
            return MAX_COST;
        }
        let s: f64 = ls.iter().map(|l| (l - best).exp()).sum();
        -(best + s.ln())
    }
}

fn mahalanobis(g: &Gauss, c: &[f64; 3]) -> f64 {
    let d = [c[0] - g.mean[0], c[1] - g.mean[1], c[2] - g.mean[2]];
    let mut s = 0.0;
    for a in 0..3 {
        for b in 0..3 {
            s += d[a] * g.inv[a][b] * d[b];
        }
    }
    s.max(0.0)
}

// ------------------------------------------------------------------ the segmentation

/// The colour of a pixel as 0..1 values, mixed towards grey where it is transparent.
fn colour(px: [u8; 4]) -> [f32; 3] {
    let a = f32::from(px[3]) / 255.0;
    [0, 1, 2].map(|c| (f32::from(px[c]) / 255.0) * a + 0.5 * (1.0 - a))
}

/// Pixel labels of the strokes: 0 none, 1 foreground, 2 background. Later strokes win.
fn seeds(strokes: &[Stroke], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for s in strokes {
        if !s.radius.is_finite() {
            continue;
        }
        // At least the pixel holding the point.
        let r = s.radius.clamp(0.71, (w.max(h) as f32) * 2.0);
        let label = if s.foreground { 1 } else { 2 };
        let pts: Vec<(f32, f32)> = s
            .points
            .iter()
            .copied()
            .filter(|p| p.0.is_finite() && p.1.is_finite() && p.0.abs() < 1e7 && p.1.abs() < 1e7)
            .collect();
        for k in 0..pts.len() {
            let a = pts[k];
            let b = if k + 1 < pts.len() { pts[k + 1] } else { a };
            let x0 = (a.0.min(b.0) - r).floor().max(0.0) as usize;
            let y0 = (a.1.min(b.1) - r).floor().max(0.0) as usize;
            let x1 = ((a.0.max(b.0) + r).ceil().max(0.0) as usize).min(w);
            let y1 = ((a.1.max(b.1) + r).ceil().max(0.0) as usize).min(h);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            for y in y0..y1 {
                for x in x0..x1 {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let t = if len2 > 0.0 {
                        (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let (qx, qy) = (a.0 + t * dx - px, a.1 + t * dy - py);
                    if qx * qx + qy * qy <= r * r {
                        out[y * w + x] = label;
                    }
                }
            }
        }
    }
    out
}

/// Every `n`-th index of `idx` so that at most `MAX_SAMPLES` remain.
fn thin(idx: Vec<usize>) -> Vec<usize> {
    if idx.len() <= MAX_SAMPLES {
        return idx;
    }
    let step = idx.len().div_ceil(MAX_SAMPLES);
    idx.into_iter().step_by(step).collect()
}

fn model_of(cols: &[[f32; 3]], idx: &[usize]) -> Option<Gmm> {
    let s: Vec<[f32; 3]> = idx.iter().map(|&i| cols[i]).collect();
    Gmm::fit(&s, COMPONENTS)
}

/// Keeps the foreground pixels that are 4-connected to a foreground seed.
fn connected(labels: &[bool], seed: &[u8], w: usize, h: usize) -> Vec<bool> {
    let mut out = vec![false; w * h];
    let mut stack: Vec<usize> = (0..w * h).filter(|&i| seed[i] == 1 && labels[i]).collect();
    for &i in &stack {
        out[i] = true;
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % w, i / w);
        let mut go = |j: usize| {
            if labels[j] && !out[j] {
                out[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            go(i - 1);
        }
        if x + 1 < w {
            go(i + 1);
        }
        if y > 0 {
            go(i - w);
        }
        if y + 1 < h {
            go(i + w);
        }
    }
    out
}

/// One cut with the given models.
#[allow(clippy::too_many_arguments)]
fn cut(
    cols: &[[f32; 3]],
    seed: &[u8],
    w: usize,
    h: usize,
    fg: &Gmm,
    bg: &Gmm,
    lambda: f64,
    beta: f64,
) -> Vec<bool> {
    let mut g: Graph = grid(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let c = cols[i];
            let mut link = |j: usize| {
                let d: f64 = (0..3)
                    .map(|k| {
                        let v = f64::from(c[k] - cols[j][k]);
                        v * v
                    })
                    .sum();
                let cap = (lambda * (-beta * d).exp() * SCALE).round() as i32;
                g.add_edge(i, j, cap, cap);
            };
            if x + 1 < w {
                link(i + 1);
            }
            if y + 1 < h {
                link(i + w);
            }
            match seed[i] {
                1 => g.add_terminal(i, HARD, 0),
                2 => g.add_terminal(i, 0, HARD),
                _ => {
                    let dfg = fg.cost(c).clamp(0.0, MAX_COST);
                    let dbg = bg.cost(c).clamp(0.0, MAX_COST);
                    // Cutting the source link labels the pixel background, so it costs the
                    // background term, and the other way round.
                    g.add_terminal(
                        i,
                        (dbg * SCALE).round() as i32,
                        (dfg * SCALE).round() as i32,
                    );
                }
            }
        }
    }
    g.max_flow();
    (0..w * h).map(|i| g.source_side(i)).collect()
}

/// Segments a (working-size) picture: true = selected. `region` (same size), when given, says
/// where the background model may be sampled automatically. `None` when there is no foreground
/// stroke on the picture or the input is unusable.
pub fn segment(
    image: &[[u8; 4]],
    w: usize,
    h: usize,
    strokes: &[Stroke],
    region: Option<&[bool]>,
    smoothness: f32,
) -> Option<Vec<bool>> {
    let n = w.checked_mul(h)?;
    if n == 0 || image.len() != n || n > 4 * MAX_WORK_PIXELS {
        return None;
    }
    let seed = seeds(strokes, w, h);
    let fg_idx: Vec<usize> = (0..n).filter(|&i| seed[i] == 1).collect();
    if fg_idx.is_empty() {
        return None;
    }
    let cols: Vec<[f32; 3]> = image.iter().map(|p| colour(*p)).collect();
    let bg_seed: Vec<usize> = (0..n).filter(|&i| seed[i] == 2).collect();
    let automatic = bg_seed.len() < MIN_SEEDS;
    let mut bg_idx = bg_seed.clone();
    if automatic {
        let radius = strokes
            .iter()
            .filter(|s| s.foreground && s.radius.is_finite())
            .map(|s| s.radius)
            .fold(0.0f32, f32::max)
            .clamp(0.71, (w.max(h) as f32) * 2.0);
        let far = (2.0 * radius).max(3.0);
        let fg_mask: Vec<bool> = seed.iter().map(|&s| s == 1).collect();
        let dist = distance_to(&fg_mask, w, h);
        let pick = |use_region: bool| -> Vec<usize> {
            (0..n)
                .filter(|&i| {
                    seed[i] != 1
                        && (seed[i] == 2 || dist[i] > far)
                        && (!use_region || region.is_none_or(|r| r.get(i) == Some(&true)))
                })
                .collect()
        };
        bg_idx = pick(true);
        if bg_idx.len() < MIN_SEEDS && region.is_some() {
            bg_idx = pick(false);
        }
    }
    if bg_idx.is_empty() {
        // Nothing is known to be background: the strokes ask for everything.
        return Some(seed.iter().map(|&s| s != 2).collect());
    }
    let lambda = f64::from(if smoothness.is_finite() {
        smoothness.clamp(0.0, 1000.0)
    } else {
        50.0
    });
    // beta from the mean squared neighbour difference.
    let (mut sum, mut count) = (0.0f64, 0usize);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut add = |j: usize| {
                sum += (0..3)
                    .map(|k| f64::from(cols[i][k] - cols[j][k]).powi(2))
                    .sum::<f64>();
                count += 1;
            };
            if x + 1 < w {
                add(i + 1);
            }
            if y + 1 < h {
                add(i + w);
            }
        }
    }
    let mean = if count > 0 { sum / count as f64 } else { 0.0 };
    let beta = if mean > 1e-12 { 0.5 / mean } else { 0.0 };

    let mut fg = model_of(&cols, &thin(fg_idx))?;
    let mut bg = model_of(&cols, &thin(bg_idx))?;
    let rounds = if automatic { 2 } else { 1 };
    let mut labels = Vec::new();
    for round in 0..rounds {
        labels = connected(
            &cut(&cols, &seed, w, h, &fg, &bg, lambda, beta),
            &seed,
            w,
            h,
        );
        if round + 1 < rounds {
            let f: Vec<usize> = (0..n).filter(|&i| labels[i]).collect();
            let b: Vec<usize> = (0..n)
                .filter(|&i| !labels[i] && region.is_none_or(|r| r.get(i) != Some(&false)))
                .collect();
            let b = if b.len() < MIN_SEEDS {
                (0..n).filter(|&i| !labels[i]).collect()
            } else {
                b
            };
            if b.is_empty() {
                break;
            }
            if let Some(m) = model_of(&cols, &thin(f)) {
                fg = m;
            }
            if let Some(m) = model_of(&cols, &thin(b)) {
                bg = m;
            }
        }
    }
    Some(labels)
}

// ------------------------------------------------------------------ working copy and the whole

/// A reduced copy of a picture for segmenting (`f` picture pixels per copy pixel and side).
#[derive(Clone, Debug)]
pub struct Working {
    pub image: Vec<[u8; 4]>,
    pub w: usize,
    pub h: usize,
    pub f: usize,
}

impl Working {
    /// The copy of `image` (`w` x `h`) whose longer side is at most `max_side` and which has at
    /// most `MAX_WORK_PIXELS` pixels (box averages, colours weighted by alpha).
    pub fn new(image: &[[u8; 4]], w: usize, h: usize, max_side: usize) -> Option<Working> {
        let n = w.checked_mul(h)?;
        if n == 0 || image.len() != n {
            return None;
        }
        let mut f = reduce_factor(w, h, max_side.max(1));
        while w.div_ceil(f) * h.div_ceil(f) > MAX_WORK_PIXELS {
            f += 1;
        }
        if f <= 1 {
            return Some(Working {
                image: image.to_vec(),
                w,
                h,
                f: 1,
            });
        }
        let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
        let img = crate::par::par_map(nw, nh, |x, y| {
            let mut s = [0.0f32; 4];
            let mut cnt = 0.0f32;
            for yy in y * f..((y + 1) * f).min(h) {
                for xx in x * f..((x + 1) * f).min(w) {
                    let px = image[yy * w + xx];
                    let a = f32::from(px[3]);
                    for c in 0..3 {
                        s[c] += f32::from(px[c]) * a;
                    }
                    s[3] += a;
                    cnt += 1.0;
                }
            }
            if s[3] <= 0.0 {
                return [0; 4];
            }
            [
                (s[0] / s[3]).round() as u8,
                (s[1] / s[3]).round() as u8,
                (s[2] / s[3]).round() as u8,
                (s[3] / cnt).round() as u8,
            ]
        });
        Some(Working {
            image: img,
            w: nw,
            h: nh,
            f,
        })
    }

    /// Strokes given in picture coordinates, moved into the copy's.
    pub fn strokes(&self, strokes: &[Stroke]) -> Vec<Stroke> {
        let k = 1.0 / self.f as f32;
        strokes
            .iter()
            .map(|s| Stroke {
                points: s.points.iter().map(|p| (p.0 * k, p.1 * k)).collect(),
                radius: s.radius * k,
                foreground: s.foreground,
            })
            .collect()
    }

    /// Where the background may be sampled: the pixels of the copy that are mostly selected in
    /// `mask` (`inside`) or mostly not (`!inside`).
    pub fn region(&self, mask: &TiledMask, inside: bool) -> Vec<bool> {
        let m = reduce_mask(mask, self.f);
        (0..self.w * self.h)
            .map(|i| {
                let v = m.get((i % self.w) as u32, (i / self.w) as u32);
                (v >= 128) == inside
            })
            .collect()
    }

    /// Segments the copy (see `segment`); strokes and the region mask are in picture terms.
    pub fn segment(
        &self,
        strokes: &[Stroke],
        region: Option<(&TiledMask, bool)>,
        smoothness: f32,
    ) -> Option<Vec<bool>> {
        let r = region.map(|(m, inside)| self.region(m, inside));
        segment(
            &self.image,
            self.w,
            self.h,
            &self.strokes(strokes),
            r.as_deref(),
            smoothness,
        )
    }
}

/// Brings labels of a copy reduced by `f` back to the picture (`image`, `w` x `h`): bilinear,
/// then the guided filter with the picture as guide, then a steep ramp around one half so the
/// edge stays about a pixel or two soft.
pub fn upsample(
    labels: &[bool],
    lw: usize,
    lh: usize,
    f: usize,
    image: &[[u8; 4]],
    w: usize,
    h: usize,
) -> TiledMask {
    if labels.len() != lw * lh || lw == 0 || lh == 0 || image.len() != w * h {
        return TiledMask::new(w as u32, h as u32);
    }
    if f <= 1 && lw == w && lh == h {
        return mask_from_fn(w as u32, h as u32, |i| if labels[i] { 255 } else { 0 });
    }
    let fl = f.max(1) as f32;
    let at = |x: i64, y: i64| -> f32 {
        let xx = x.clamp(0, lw as i64 - 1) as usize;
        let yy = y.clamp(0, lh as i64 - 1) as usize;
        if labels[yy * lw + xx] { 1.0 } else { 0.0 }
    };
    let p = crate::par::par_map(w, h, |x, y| {
        let u = (x as f32 + 0.5) / fl - 0.5;
        let v = (y as f32 + 0.5) / fl - 0.5;
        let (x0, y0) = (u.floor(), v.floor());
        let (tx, ty) = (u - x0, v - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
        let bot = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
        top * (1.0 - ty) + bot * ty
    });
    let guide: Vec<[f32; 3]> = image.iter().map(|px| colour(*px)).collect();
    let r = (f * 2).clamp(2, 32);
    let q = guided_color(&guide, &p, None, w, h, r, 1e-3);
    mask_from_fn(w as u32, h as u32, |i| {
        let v = ((q[i] - 0.5) * 3.0 + 0.5).clamp(0.0, 1.0);
        (v * 255.0).round() as u8
    })
}

/// The whole Quick Selection step on a picture (RGBA8, sRGB, straight alpha, `w` x `h`): the
/// region the foreground strokes ask for, at full size. `region` = where the background may be
/// sampled automatically (a mask and whether its inside or its outside counts). `None` when there
/// is no foreground stroke on the picture or the input is unusable.
pub fn quick_select(
    image: &[[u8; 4]],
    w: usize,
    h: usize,
    strokes: &[Stroke],
    region: Option<(&TiledMask, bool)>,
    p: &QuickParams,
) -> Option<TiledMask> {
    let work = Working::new(image, w, h, p.max_side)?;
    let labels = work.segment(strokes, region, p.smoothness)?;
    let mask = upsample(&labels, work.w, work.h, work.f, image, w, h);
    if !p.auto_enhance {
        return Some(mask);
    }
    let params = MatteParams {
        radius: 2.0,
        refine: RefineParams {
            smooth: 1,
            ..RefineParams::default()
        },
        ..MatteParams::default()
    };
    Some(select_and_mask(image, &mask, &params).mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u8 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 56) as u8
        }
    }

    /// A noisy grey picture with a flat red disc.
    fn disc_on_noise(w: usize, h: usize, cx: f32, cy: f32, r: f32) -> Vec<[u8; 4]> {
        let mut rng = Lcg(5);
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let n = rng.next();
                if (x - cx).powi(2) + (y - cy).powi(2) <= r * r {
                    [220, 30, 40, 255]
                } else {
                    let g = 60 + n / 2;
                    [g, g, g, 255]
                }
            })
            .collect()
    }

    fn click(x: f32, y: f32, r: f32, fg: bool) -> Stroke {
        Stroke {
            points: vec![(x, y)],
            radius: r,
            foreground: fg,
        }
    }

    fn in_disc(i: usize, w: usize, cx: f32, cy: f32, r: f32) -> bool {
        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        (x - cx).powi(2) + (y - cy).powi(2) <= r * r
    }

    #[test]
    fn a_click_on_a_disc_selects_the_disc() {
        let (w, h) = (96, 80);
        let img = disc_on_noise(w, h, 40.0, 38.0, 18.0);
        let got = segment(&img, w, h, &[click(40.0, 38.0, 4.0, true)], None, 50.0).unwrap();
        let wrong = (0..w * h)
            .filter(|&i| got[i] != in_disc(i, w, 40.0, 38.0, 18.0))
            .count();
        assert!(wrong <= 8, "{wrong} pixels wrong");
    }

    #[test]
    fn a_stroke_on_one_half_selects_that_half() {
        let (w, h) = (60, 40);
        let img: Vec<[u8; 4]> = (0..w * h)
            .map(|i| {
                if i % w < w / 2 {
                    [30, 90, 200, 255]
                } else {
                    [240, 200, 60, 255]
                }
            })
            .collect();
        let s = Stroke {
            points: vec![(5.0, 20.0), (20.0, 22.0)],
            radius: 3.0,
            foreground: true,
        };
        let got = segment(&img, w, h, &[s], None, 50.0).unwrap();
        for i in 0..w * h {
            assert_eq!(got[i], i % w < w / 2, "pixel {i}");
        }
    }

    #[test]
    fn stroke_pixels_are_hard_and_background_strokes_are_never_selected() {
        let (w, h) = (64, 48);
        // Two discs of the same colour; one is asked for, the other is marked as background.
        let mut img = disc_on_noise(w, h, 16.0, 24.0, 10.0);
        let other = disc_on_noise(w, h, 48.0, 24.0, 10.0);
        for i in 0..w * h {
            if in_disc(i, w, 48.0, 24.0, 10.0) {
                img[i] = other[i];
            }
        }
        let strokes = [
            click(16.0, 24.0, 3.0, true),
            Stroke {
                points: vec![(44.0, 24.0), (52.0, 24.0)],
                radius: 3.0,
                foreground: false,
            },
            Stroke {
                points: vec![(2.0, 2.0), (60.0, 2.0)],
                radius: 1.5,
                foreground: false,
            },
            Stroke {
                points: vec![(2.0, 45.0), (60.0, 45.0)],
                radius: 1.5,
                foreground: false,
            },
        ];
        let got = segment(&img, w, h, &strokes, None, 50.0).unwrap();
        let seed = seeds(&strokes, w, h);
        for i in 0..w * h {
            if seed[i] == 1 {
                assert!(got[i]);
            }
            if seed[i] == 2 {
                assert!(!got[i]);
            }
        }
        assert!(got[24 * w + 16]);
        assert!(!got[24 * w + 48]);
    }

    #[test]
    fn tiny_pictures_work() {
        for (w, h) in [(1, 1), (2, 1), (1, 5), (3, 3)] {
            let img: Vec<[u8; 4]> = (0..w * h).map(|i| [(i * 40) as u8, 10, 10, 255]).collect();
            let got = segment(&img, w, h, &[click(0.5, 0.5, 1.0, true)], None, 50.0).unwrap();
            assert!(got[0], "{w}x{h}");
            let m = quick_select(
                &img,
                w,
                h,
                &[click(0.5, 0.5, 1.0, true)],
                None,
                &QuickParams::default(),
            )
            .unwrap();
            assert_eq!(m.get(0, 0), 255);
        }
    }

    #[test]
    fn strokes_over_everything_select_everything_and_background_alone_selects_nothing() {
        let (w, h) = (20, 16);
        let img = disc_on_noise(w, h, 10.0, 8.0, 4.0);
        let all = segment(&img, w, h, &[click(10.0, 8.0, 100.0, true)], None, 50.0).unwrap();
        assert!(all.iter().all(|&v| v));
        assert!(segment(&img, w, h, &[click(10.0, 8.0, 3.0, false)], None, 50.0).is_none());
        assert!(segment(&img, w, h, &[], None, 50.0).is_none());
        // A stroke entirely off the picture asks for nothing.
        assert!(segment(&img, w, h, &[click(-50.0, -50.0, 3.0, true)], None, 50.0).is_none());
    }

    #[test]
    fn the_background_region_steers_the_model() {
        // Left: blue, right: yellow; the region says only the far right may be background.
        let (w, h) = (40, 20);
        let img: Vec<[u8; 4]> = (0..w * h)
            .map(|i| {
                if i % w < 30 {
                    [30, 90, 200, 255]
                } else {
                    [240, 200, 60, 255]
                }
            })
            .collect();
        let region: Vec<bool> = (0..w * h).map(|i| i % w >= 30).collect();
        let got = segment(
            &img,
            w,
            h,
            &[click(5.0, 10.0, 2.0, true)],
            Some(&region),
            50.0,
        )
        .unwrap();
        assert!((0..w * h).all(|i| got[i] == (i % w < 30)));
    }

    #[test]
    fn hostile_input_never_panics() {
        let (w, h) = (16, 12);
        let img = disc_on_noise(w, h, 8.0, 6.0, 4.0);
        let weird = [
            Stroke {
                points: vec![
                    (f32::NAN, 3.0),
                    (f32::INFINITY, f32::NEG_INFINITY),
                    (8.0, 6.0),
                ],
                radius: 2.0,
                foreground: true,
            },
            Stroke {
                points: vec![(1e30, -1e30)],
                radius: f32::INFINITY,
                foreground: true,
            },
            Stroke {
                points: vec![(4.0, 4.0)],
                radius: f32::NAN,
                foreground: false,
            },
            Stroke {
                points: vec![(4.0, 4.0)],
                radius: -5.0,
                foreground: false,
            },
        ];
        for smooth in [f32::NAN, -3.0, 0.0, 1e9] {
            let _ = segment(&img, w, h, &weird, None, smooth);
        }
        assert!(segment(&img, w + 1, h, &weird, None, 50.0).is_none());
        assert!(segment(&[], 0, 0, &weird, None, 50.0).is_none());
        assert!(segment(&img, usize::MAX, 2, &weird, None, 50.0).is_none());
        assert!(quick_select(&img, w, h + 3, &weird, None, &QuickParams::default()).is_none());
        let p = QuickParams {
            max_side: 0,
            smoothness: f32::NAN,
            auto_enhance: true,
        };
        let _ = quick_select(&img, w, h, &weird, None, &p);
        let flat = vec![[0u8; 4]; w * h];
        let _ = quick_select(&flat, w, h, &[click(3.0, 3.0, 2.0, true)], None, &p);
        // Wrongly sized region masks are ignored, not trusted.
        let _ = segment(
            &img,
            w,
            h,
            &[click(3.0, 3.0, 2.0, true)],
            Some(&[true; 3]),
            50.0,
        );
    }

    #[test]
    fn the_models_prefer_their_own_colours() {
        let red: Vec<[f32; 3]> = (0..50)
            .map(|i| [0.8 + (i % 5) as f32 * 0.01, 0.1, 0.1])
            .collect();
        let blue: Vec<[f32; 3]> = (0..50)
            .map(|i| [0.1, 0.1, 0.8 + (i % 7) as f32 * 0.01])
            .collect();
        let r = Gmm::fit(&red, COMPONENTS).unwrap();
        let b = Gmm::fit(&blue, COMPONENTS).unwrap();
        assert!(r.cost([0.82, 0.1, 0.1]) < b.cost([0.82, 0.1, 0.1]));
        assert!(b.cost([0.1, 0.1, 0.83]) < r.cost([0.1, 0.1, 0.83]));
        assert!(Gmm::fit(&[], 5).is_none());
        // Two clearly different clusters give at least two components.
        let both: Vec<[f32; 3]> = red.iter().chain(blue.iter()).copied().collect();
        assert!(Gmm::fit(&both, COMPONENTS).unwrap().comps.len() >= 2);
    }

    #[test]
    fn a_reduced_copy_is_brought_back_along_the_real_edge() {
        let (w, h) = (300, 200);
        let img = disc_on_noise(w, h, 150.0, 100.0, 60.0);
        let p = QuickParams {
            max_side: 100,
            ..QuickParams::default()
        };
        let m = quick_select(&img, w, h, &[click(150.0, 100.0, 9.0, true)], None, &p).unwrap();
        let mut wrong = 0;
        for i in 0..w * h {
            let want = in_disc(i, w, 150.0, 100.0, 60.0);
            let v = m.get((i % w) as u32, (i / w) as u32);
            if (v >= 128) != want {
                wrong += 1;
            }
        }
        // Only a sliver along the circle may differ (its length is about 380 pixels).
        assert!(wrong < 380, "{wrong}");
    }

    #[test]
    fn the_result_does_not_depend_on_the_thread_count() {
        let (w, h) = (300, 240);
        let img = disc_on_noise(w, h, 120.0, 90.0, 50.0);
        let p = QuickParams {
            max_side: 90,
            auto_enhance: true,
            ..QuickParams::default()
        };
        let run = || quick_select(&img, w, h, &[click(120.0, 90.0, 8.0, true)], None, &p).unwrap();
        crate::par::set_threads(1);
        let one = run();
        crate::par::set_threads(5);
        let five = run();
        crate::par::set_threads(0);
        let all = run();
        for y in 0..h as u32 {
            for x in 0..w as u32 {
                assert_eq!(one.get(x, y), five.get(x, y));
                assert_eq!(one.get(x, y), all.get(x, y));
            }
        }
    }
}
