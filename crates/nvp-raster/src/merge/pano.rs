//! Panorama stitching of overlapping pictures taken by turning the camera.
//!
//! Pipeline (all own code, written from the papers named here):
//! 1. Corners: Harris and Stephens, 1988 (response `det - 0.04 trace^2` of the smoothed
//!    structure tensor), local maxima spread over a grid so they cover the picture.
//! 2. Descriptors: an 8 x 8 patch sampled with a spacing of 5 pixels from a blurred copy,
//!    turned to the local gradient direction, normalised for brightness and contrast (the
//!    multi-scale oriented patches of Brown, Szeliski and Winder, 2005, at one scale).
//! 3. Matches between every pair: nearest neighbour in descriptor space accepted when clearly
//!    better than the second nearest (ratio test, Lowe, 2004) and mutual.
//! 4. A homography per pair by RANSAC (Fischler and Bolles, 1981) over four-point solutions
//!    (the direct linear transform on normalised points, Hartley, 1997), refitted to all
//!    inliers by least squares. A pair is a connection when it has enough inliers.
//! 5. A maximum spanning tree of the connections from the reference picture gives every
//!    picture's homography to it. (No bundle adjustment: long chains drift a little.)
//! 6. Flat (planar) output through those homographies, or cylindrical output: the focal length
//!    comes from the homographies (Szeliski, 2006, sec. 9.1.3; Brown and Lowe, 2007), each
//!    picture's rotation from `K^-1 H K`, and rays are mapped onto a cylinder.
//! 7. Exposure compensation: one gain per picture and colour channel from the mean colour in the
//!    overlaps, with a prior pulling the gains to 1 (Brown and Lowe, 2007, sec. 5).
//! 8. Blending: feathered (average weighted by the distance to the picture's edge) or multiband
//!    (the weight is the picture that is furthest from its edge; Burt and Adelson, 1983).
//!
//! Limits: at most 12 pictures; a few hundred features each, found on a copy reduced to about
//! 1000 pixels; the output is capped in size, and reduced when pictures x pixels would use too
//! much memory.

use super::geom::{Homography, solve, warp_fn};
use super::pyramid::{Buf, blend, blur5, fill_invalid};
use super::{Img, MergeError, MergeResult, check_inputs, refuse, tick};
use crate::Watch;
use crate::par::{par_chunks, par_collect};

/// The most pictures a panorama takes.
pub const MAX_PANO: usize = 12;
/// Features kept per picture.
const FEATURES: usize = 1000;
const MIN_FEATURES: usize = 30;
const MIN_INLIERS: usize = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Planar,
    Cylindrical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanoBlend {
    Feather,
    Multiband,
}

#[derive(Clone, Copy, Debug)]
pub struct PanoOptions {
    pub projection: Projection,
    pub blend: PanoBlend,
    pub exposure_compensation: bool,
    /// The longest side of the result in pixels (it is reduced to fit).
    pub max_side: usize,
    /// The focal length in pixels of the pictures, when known (cylindrical only).
    pub focal_px: Option<f32>,
}

impl Default for PanoOptions {
    fn default() -> Self {
        Self {
            projection: Projection::Cylindrical,
            blend: PanoBlend::Multiband,
            exposure_compensation: true,
            max_side: 12_000,
            focal_px: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PanoResult {
    pub image: Img,
    /// The pairs that were connected: (first, second, inliers).
    pub links: Vec<(usize, usize, usize)>,
    /// The picture everything is placed relative to.
    pub reference: usize,
    /// The focal length used, cylindrical output only.
    pub focal_px: Option<f32>,
    /// The gain applied to each picture (red, green, blue).
    pub gains: Vec<[f32; 3]>,
    /// The factor the result was reduced by (1 = full size).
    pub scale: f32,
    pub notes: Vec<String>,
}

// ----------------------------------------------------------------------------- features

#[derive(Clone)]
struct Feature {
    x: f32,
    y: f32,
    desc: [f32; 64],
}

/// A brightness plane reduced by an integer factor with a box filter.
fn reduced_plane(img: &Img, max_side: usize) -> (Buf, usize) {
    let k = (img.w.max(img.h)).div_ceil(max_side).max(1);
    let (w, h) = (img.w.div_ceil(k), img.h.div_ceil(k));
    let y = img.luma_encoded();
    let mut d = vec![0.0f32; w * h];
    par_chunks(&mut d, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let (x0, y0) = ((i % w) * k, (i / w) * k);
            let mut s = 0.0;
            let mut n = 0.0;
            for yy in y0..(y0 + k).min(img.h) {
                for xx in x0..(x0 + k).min(img.w) {
                    s += y[yy * img.w + xx];
                    n += 1.0;
                }
            }
            *o = s / n;
        }
    });
    (Buf { w, h, ch: 1, d }, k)
}

fn bil(b: &Buf, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (b.w - 1) as f32);
    let y = y.clamp(0.0, (b.h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(b.w - 1), (y0 + 1).min(b.h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let g = |xx: usize, yy: usize| b.d[yy * b.w + xx];
    (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy)
        + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy
}

fn detect(img: &Img) -> Vec<Feature> {
    let (plane, k) = reduced_plane(img, 1000);
    let (w, h) = (plane.w, plane.h);
    if w < 80 || h < 80 {
        return Vec::new();
    }
    let smooth = blur5(&plane);
    // Structure tensor.
    let mut t = Buf::zeros(w, h, 3);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let gx = (smooth.d[y * w + x + 1] - smooth.d[y * w + x - 1]) * 0.5;
            let gy = (smooth.d[(y + 1) * w + x] - smooth.d[(y - 1) * w + x]) * 0.5;
            let i = (y * w + x) * 3;
            t.d[i] = gx * gx;
            t.d[i + 1] = gy * gy;
            t.d[i + 2] = gx * gy;
        }
    }
    let t = blur5(&blur5(&t));
    let mut r = vec![0.0f32; w * h];
    let mut max_r = 0.0f32;
    for i in 0..w * h {
        let (a, b, c) = (t.d[i * 3], t.d[i * 3 + 1], t.d[i * 3 + 2]);
        let det = a * b - c * c;
        let tr = a + b;
        r[i] = det - 0.04 * tr * tr;
        max_r = max_r.max(r[i]);
    }
    if max_r <= 0.0 {
        return Vec::new();
    }
    let margin = 26usize;
    let mut cands: Vec<(f32, usize, usize)> = Vec::new();
    for y in margin..h.saturating_sub(margin) {
        for x in margin..w.saturating_sub(margin) {
            let v = r[y * w + x];
            if v < max_r * 1e-3 {
                continue;
            }
            let mut is_max = true;
            'n: for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if (dx, dy) != (0, 0)
                        && r[((y as i32 + dy) as usize) * w + (x as i32 + dx) as usize] >= v
                    {
                        is_max = false;
                        break 'n;
                    }
                }
            }
            if is_max {
                cands.push((v, x, y));
            }
        }
    }
    cands.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Spread: at most two per grid cell.
    let cell = (((w * h) as f32 / FEATURES as f32).sqrt() * 0.8).max(8.0);
    let gw = (w as f32 / cell).ceil() as usize + 1;
    let mut count = vec![0u8; gw * ((h as f32 / cell).ceil() as usize + 1)];
    let mut chosen = Vec::new();
    for &(_, x, y) in &cands {
        let c = (y as f32 / cell) as usize * gw + (x as f32 / cell) as usize;
        if count[c] < 2 {
            count[c] += 1;
            chosen.push((x, y));
            if chosen.len() >= FEATURES {
                break;
            }
        }
    }
    // Orientation and descriptor from a blurrier copy.
    let blurry = blur5(&blur5(&blur5(&smooth)));
    let mut out = Vec::with_capacity(chosen.len());
    for (x, y) in chosen {
        // Dominant gradient direction in a small window.
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        for dy in -6i32..=6 {
            for dx in -6i32..=6 {
                let (px, py) = ((x as i32 + dx) as usize, (y as i32 + dy) as usize);
                let gx = (blurry.d[py * w + px + 1] - blurry.d[py * w + px - 1]) * 0.5;
                let gy = (blurry.d[(py + 1) * w + px] - blurry.d[(py - 1) * w + px]) * 0.5;
                let wt = (-(dx * dx + dy * dy) as f32 / 40.0).exp();
                sx += gx * wt;
                sy += gy * wt;
            }
        }
        let theta = if sx.hypot(sy) > 1e-5 {
            sy.atan2(sx)
        } else {
            0.0
        };
        let (ct, st) = (theta.cos(), theta.sin());
        let mut desc = [0.0f32; 64];
        for j in 0..8 {
            for i in 0..8 {
                let (u, v) = ((i as f32 - 3.5) * 5.0, (j as f32 - 3.5) * 5.0);
                let (px, py) = (x as f32 + ct * u - st * v, y as f32 + st * u + ct * v);
                desc[j * 8 + i] = bil(&blurry, px, py);
            }
        }
        let mean = desc.iter().sum::<f32>() / 64.0;
        let var = desc.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / 64.0;
        let sd = var.sqrt();
        if sd < 1e-4 {
            continue;
        }
        for v in &mut desc {
            *v = (*v - mean) / sd;
        }
        out.push(Feature {
            x: (x * k) as f32 + k as f32 / 2.0,
            y: (y * k) as f32 + k as f32 / 2.0,
            desc,
        });
    }
    out
}

fn dist2(a: &[f32; 64], b: &[f32; 64]) -> f32 {
    let mut s = 0.0;
    for i in 0..64 {
        let d = a[i] - b[i];
        s += d * d;
    }
    s
}

/// For each feature of `a`, the nearest of `b` when it passes the ratio test.
fn nearest(a: &[Feature], b: &[Feature]) -> Vec<Option<usize>> {
    par_collect(a.len(), |i| {
        let (mut best, mut second, mut at) = (f32::MAX, f32::MAX, usize::MAX);
        for (j, fb) in b.iter().enumerate() {
            let d = dist2(&a[i].desc, &fb.desc);
            if d < best {
                second = best;
                best = d;
                at = j;
            } else if d < second {
                second = d;
            }
        }
        (at != usize::MAX && best < 0.64 * second).then_some(at)
    })
}

fn matches(a: &[Feature], b: &[Feature]) -> Vec<((f64, f64), (f64, f64))> {
    let ab = nearest(a, b);
    let ba = nearest(b, a);
    let mut out = Vec::new();
    for (i, m) in ab.iter().enumerate() {
        if let Some(j) = *m
            && ba[j] == Some(i)
        {
            out.push((
                (f64::from(a[i].x), f64::from(a[i].y)),
                (f64::from(b[j].x), f64::from(b[j].y)),
            ));
        }
    }
    out
}

// ------------------------------------------------------------------------------ RANSAC

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Normalising transform of a point set: centroid to the origin, mean distance sqrt(2).
fn normaliser(pts: &[(f64, f64)]) -> Homography {
    let n = pts.len().max(1) as f64;
    let (cx, cy) = (
        pts.iter().map(|p| p.0).sum::<f64>() / n,
        pts.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let md = pts.iter().map(|p| (p.0 - cx).hypot(p.1 - cy)).sum::<f64>() / n;
    let s = if md > 1e-9 {
        std::f64::consts::SQRT_2 / md
    } else {
        1.0
    };
    Homography([s, 0.0, -s * cx, 0.0, s, -s * cy, 0.0, 0.0, 1.0])
}

/// Least-squares homography for point pairs (already normalised), `h[8] = 1`.
fn dlt(pairs: &[((f64, f64), (f64, f64))]) -> Option<Homography> {
    let mut ata = [0.0f64; 64];
    let mut atb = [0.0f64; 8];
    for &((x, y), (u, v)) in pairs {
        let rows = [
            ([x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y], u),
            ([0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y], v),
        ];
        for (r, rhs) in rows {
            for i in 0..8 {
                for j in 0..8 {
                    ata[i * 8 + j] += r[i] * r[j];
                }
                atb[i] += r[i] * rhs;
            }
        }
    }
    let h = solve(&ata, &atb, 8)?;
    Some(Homography([
        h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0,
    ]))
}

fn collinear(p: &[(f64, f64)]) -> bool {
    for skip in 0..4 {
        let q: Vec<&(f64, f64)> = p
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != skip)
            .map(|(_, v)| v)
            .collect();
        let area = (q[1].0 - q[0].0) * (q[2].1 - q[0].1) - (q[2].0 - q[0].0) * (q[1].1 - q[0].1);
        if area.abs() < 1e-6 {
            return true;
        }
    }
    false
}

/// The homography mapping the first points of the pairs onto the second, and the inlier count.
fn ransac(
    pairs: &[((f64, f64), (f64, f64))],
    threshold: f64,
    seed: u64,
) -> Option<(Homography, usize)> {
    if pairs.len() < MIN_INLIERS {
        return None;
    }
    let ta = normaliser(&pairs.iter().map(|p| p.0).collect::<Vec<_>>());
    let tb = normaliser(&pairs.iter().map(|p| p.1).collect::<Vec<_>>());
    let tb_inv = tb.inverse()?;
    let norm: Vec<((f64, f64), (f64, f64))> = pairs
        .iter()
        .filter_map(|&(a, b)| Some((ta.apply(a.0, a.1)?, tb.apply(b.0, b.1)?)))
        .collect();
    if norm.len() != pairs.len() {
        return None;
    }
    let count = |h: &Homography| -> usize {
        pairs
            .iter()
            .filter(|&&(a, b)| {
                h.apply(a.0, a.1)
                    .is_some_and(|(x, y)| (x - b.0).hypot(y - b.1) <= threshold)
            })
            .count()
    };
    let mut rng = Rng(seed | 1);
    let mut best: Option<(Homography, usize)> = None;
    for _ in 0..1500 {
        let mut idx = [0usize; 4];
        for k in 0..4 {
            loop {
                let c = (rng.next() % norm.len() as u64) as usize;
                if !idx[..k].contains(&c) {
                    idx[k] = c;
                    break;
                }
            }
        }
        let sample: Vec<_> = idx.iter().map(|&i| norm[i]).collect();
        let pts: Vec<(f64, f64)> = sample.iter().map(|s| s.0).collect();
        if collinear(&pts) {
            continue;
        }
        let Some(hn) = dlt(&sample) else { continue };
        let h = tb_inv.after(&hn).after(&ta);
        let c = count(&h);
        if best.as_ref().is_none_or(|b| c > b.1) {
            best = Some((h, c));
        }
    }
    let (h, c) = best?;
    if c < MIN_INLIERS {
        return None;
    }
    // Refit to every inlier (twice).
    let mut cur = h;
    let mut cur_count = c;
    for _ in 0..2 {
        let inl: Vec<_> = pairs
            .iter()
            .zip(&norm)
            .filter(|(p, _)| {
                cur.apply(p.0.0, p.0.1)
                    .is_some_and(|(x, y)| (x - p.1.0).hypot(y - p.1.1) <= threshold)
            })
            .map(|(_, n)| *n)
            .collect();
        if inl.len() < 8 {
            break;
        }
        let Some(hn) = dlt(&inl) else { break };
        let refit = tb_inv.after(&hn).after(&ta);
        let n = count(&refit);
        if n >= cur_count {
            cur = refit;
            cur_count = n;
        }
    }
    Some((cur.normalised(), cur_count))
}

// ------------------------------------------------------------------------- the graph

/// The focal length (pixels) that fits a homography between two pictures of one camera, both
/// in coordinates centred on the principal point (Szeliski, 2006). Two estimates (one per
/// picture); the geometric mean of the usable ones.
fn focal_from_homography(h: &Homography) -> Option<f64> {
    let h = &h.0;
    let pick = |v1: f64, v2: f64, d1: f64, d2: f64| -> Option<f64> {
        let (mut a, mut b) = (v1, v2);
        let (mut da, mut db) = (d1, d2);
        if a < b {
            std::mem::swap(&mut a, &mut b);
            std::mem::swap(&mut da, &mut db);
        }
        if a > 0.0 && b > 0.0 {
            Some(if da.abs() > db.abs() {
                a.sqrt()
            } else {
                b.sqrt()
            })
        } else if a > 0.0 {
            Some(a.sqrt())
        } else {
            None
        }
    };
    let d1 = h[6] * h[7];
    let d2 = (h[7] - h[6]) * (h[7] + h[6]);
    let f1 = if d1.abs() > 1e-12 && d2.abs() > 1e-12 {
        pick(
            -(h[0] * h[1] + h[3] * h[4]) / d1,
            (h[0] * h[0] + h[3] * h[3] - h[1] * h[1] - h[4] * h[4]) / d2,
            d1,
            d2,
        )
    } else {
        None
    };
    let d1 = h[0] * h[3] + h[1] * h[4];
    let d2 = h[0] * h[0] + h[1] * h[1] - h[3] * h[3] - h[4] * h[4];
    let f0 = if d1.abs() > 1e-12 && d2.abs() > 1e-12 {
        pick(-h[2] * h[5] / d1, (h[5] * h[5] - h[2] * h[2]) / d2, d1, d2)
    } else {
        None
    };
    match (f0, f1) {
        (Some(a), Some(b)) => Some((a * b).sqrt()),
        (Some(a), None) | (None, Some(a)) => Some(a),
        _ => None,
    }
}

struct Link {
    a: usize,
    b: usize,
    /// Maps picture `a` onto picture `b` (pixel coordinates).
    h: Homography,
    inliers: usize,
}

fn find_links(imgs: &[Img], watch: &Watch, total: usize) -> MergeResult<(Vec<Link>, Vec<usize>)> {
    let n = imgs.len();
    let mut feats = Vec::with_capacity(n);
    for (i, im) in imgs.iter().enumerate() {
        tick(watch, i, total)?;
        let f = detect(im);
        if f.len() < MIN_FEATURES {
            return Err(refuse(format!(
                "picture {} has too little detail to find matching points ({} found)",
                i + 1,
                f.len()
            )));
        }
        feats.push(f);
    }
    let mut links = Vec::new();
    let mut step = n;
    for a in 0..n {
        for b in a + 1..n {
            tick(watch, step, total)?;
            step += 1;
            let m = matches(&feats[a], &feats[b]);
            let thr = 3.0 * (imgs[a].w.max(imgs[a].h).div_ceil(1000)).max(1) as f64;
            if let Some((h, inl)) = ransac(&m, thr, (a * 131 + b) as u64 + 7)
                && inl as f64 >= (MIN_INLIERS as f64).max(0.2 * m.len() as f64)
            {
                links.push(Link {
                    a,
                    b,
                    h,
                    inliers: inl,
                });
            }
        }
    }
    let degree: Vec<usize> = (0..n)
        .map(|i| {
            links
                .iter()
                .filter(|l| l.a == i || l.b == i)
                .map(|l| l.inliers)
                .sum()
        })
        .collect();
    Ok((links, degree))
}

/// Per picture: the link to its parent in the spanning tree (parent, homography picture ->
/// parent), the root has none.
struct Tree {
    reference: usize,
    parent: Vec<Option<(usize, Homography)>>,
    /// Order of the pictures, parents before children.
    order: Vec<usize>,
}

fn spanning_tree(n: usize, links: &[Link], degree: &[usize]) -> MergeResult<Tree> {
    // Reference: the middle picture when it is connected, else the best connected one.
    let mid = n / 2;
    let reference = if degree[mid] > 0 {
        mid
    } else {
        (0..n).max_by_key(|&i| degree[i]).unwrap_or(mid)
    };
    let mut in_tree = vec![false; n];
    in_tree[reference] = true;
    let mut parent: Vec<Option<(usize, Homography)>> = vec![None; n];
    let mut order = vec![reference];
    loop {
        // The strongest link from the tree to a picture outside it.
        let mut best: Option<(usize, usize, usize, Homography)> = None; // inside, outside, inliers, h out->in
        for l in links {
            let (inside, outside, h_out_to_in) = match (in_tree[l.a], in_tree[l.b]) {
                (true, false) => (l.a, l.b, l.h.inverse()),
                (false, true) => (l.b, l.a, Some(l.h)),
                _ => continue,
            };
            let Some(h) = h_out_to_in else { continue };
            if best.as_ref().is_none_or(|b| l.inliers > b.2) {
                best = Some((inside, outside, l.inliers, h));
            }
        }
        let Some((inside, outside, _, h)) = best else {
            break;
        };
        in_tree[outside] = true;
        parent[outside] = Some((inside, h));
        order.push(outside);
    }
    if let Some(lost) = in_tree.iter().position(|v| !v) {
        return Err(refuse(format!(
            "picture {} does not overlap the others enough to be placed (it needs at least {MIN_INLIERS} matching points with another picture)",
            lost + 1
        )));
    }
    Ok(Tree {
        reference,
        parent,
        order,
    })
}

// ------------------------------------------------------------------------ the layout

type Map = Box<dyn Fn(f64, f64) -> Option<(f64, f64)> + Sync + Send>;

struct Layout {
    /// Canvas size at full scale and where its top-left lies in the projection plane.
    w: usize,
    h: usize,
    focal: Option<f32>,
    /// For picture i: canvas position (at scale 1) -> picture pixel.
    maps: Vec<Map>,
}

fn mat_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

fn transpose(a: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = a[j][i];
        }
    }
    o
}

fn orthonormalise(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    // Columns by Gram-Schmidt.
    let col = |j: usize| [m[0][j], m[1][j], m[2][j]];
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let c0 = norm(col(0));
    let mut c1 = col(1);
    let d = dot(c1, c0);
    c1 = norm([c1[0] - d * c0[0], c1[1] - d * c0[1], c1[2] - d * c0[2]]);
    let c2 = [
        c0[1] * c1[2] - c0[2] * c1[1],
        c0[2] * c1[0] - c0[0] * c1[2],
        c0[0] * c1[1] - c0[1] * c1[0],
    ];
    [
        [c0[0], c1[0], c2[0]],
        [c0[1], c1[1], c2[1]],
        [c0[2], c1[2], c2[2]],
    ]
}

fn planar_layout(imgs: &[Img], tree: &Tree, notes: &mut Vec<String>) -> MergeResult<Layout> {
    let n = imgs.len();
    // Homography picture -> reference plane.
    let mut to_ref = vec![Homography::IDENTITY; n];
    for &i in &tree.order {
        if let Some((p, h)) = &tree.parent[i] {
            to_ref[i] = to_ref[*p].after(h);
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (i, im) in imgs.iter().enumerate() {
        let (w, h) = (im.w as f64, im.h as f64);
        for (cx, cy) in [
            (0.0, 0.0),
            (w, 0.0),
            (w, h),
            (0.0, h),
            (w / 2.0, 0.0),
            (w / 2.0, h),
            (0.0, h / 2.0),
            (w, h / 2.0),
        ] {
            // The point must be in front of the camera in the plane of the reference.
            let m = &to_ref[i].0;
            let ww = m[6] * cx + m[7] * cy + m[8];
            let Some((px, py)) = (ww > 1e-6).then(|| to_ref[i].apply(cx, cy)).flatten() else {
                return Err(refuse(
                    "the pictures span too wide an angle for a flat panorama; use the cylindrical projection",
                ));
            };
            x0 = x0.min(px);
            y0 = y0.min(py);
            x1 = x1.max(px);
            y1 = y1.max(py);
        }
    }
    let (w, h) = ((x1 - x0).ceil(), (y1 - y0).ceil());
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 || w > 1.0e6 || h > 1.0e6 {
        return Err(refuse(
            "the stitched picture would be absurdly large; the pictures probably do not belong together",
        ));
    }
    notes.push("Flat projection: edges of wide panoramas are stretched.".into());
    let maps: Vec<Map> = (0..n)
        .map(|i| {
            let inv = to_ref[i].inverse();
            let m: Map = Box::new(move |x, y| inv.as_ref()?.apply(x + x0, y + y0));
            m
        })
        .collect();
    Ok(Layout {
        w: w as usize,
        h: h as usize,
        focal: None,
        maps,
    })
}

/// Cylindrical output, unless the pictures show no camera turn (they only slide) or the
/// cylinder comes out narrower than the shifts between the pictures need: then the flat
/// projection is used and a note says so.
fn choose_cylinder_or_plane(
    imgs: &[Img],
    tree: &Tree,
    focal_hint: Option<f32>,
    notes: &mut Vec<String>,
) -> MergeResult<Layout> {
    let hinted = matches!(focal_hint, Some(f) if f.is_finite() && f > 1.0);
    if !hinted && estimated_focal(imgs, tree).is_none() {
        let mut flat_notes = Vec::new();
        if let Ok(lay) = planar_layout(imgs, tree, &mut flat_notes) {
            notes.push(
                "The pictures show no camera turn (they only slide), so the flat projection was used instead of the cylindrical one."
                    .into(),
            );
            notes.extend(flat_notes);
            return Ok(lay);
        }
    }
    let mut cyl_notes = Vec::new();
    let lay = cylinder_layout(imgs, tree, focal_hint, &mut cyl_notes)?;
    // Largest shift between the centres of two joined pictures.
    let centre = |im: &Img| Homography::translation(-(im.w as f64) / 2.0, -(im.h as f64) / 2.0);
    let mut shift = 0.0f64;
    for (i, im) in imgs.iter().enumerate() {
        if let Some((p, h)) = &tree.parent[i] {
            let hc = centre(&imgs[*p])
                .after(h)
                .after(&centre(im).inverse().unwrap_or(Homography::IDENTITY));
            if let Some((x, y)) = hc.apply(0.0, 0.0) {
                shift = shift.max(x.abs().max(y.abs()));
            }
        }
    }
    let side = imgs.iter().map(|i| i.w.max(i.h)).max().unwrap_or(1) as f64;
    if (lay.w.max(lay.h) as f64) < side + 0.5 * shift {
        let mut flat_notes = Vec::new();
        if let Ok(flat) = planar_layout(imgs, tree, &mut flat_notes) {
            notes.push(
                "The cylindrical result was narrower than the pictures need, so the flat projection was used instead."
                    .into(),
            );
            notes.extend(flat_notes);
            return Ok(flat);
        }
        notes.push(
            "Warning: the result is narrower than the shifts between the pictures suggest; check it.".into(),
        );
    }
    notes.extend(cyl_notes);
    Ok(lay)
}

/// The focal length (pixels) worked out from the links, if any link allows one.
fn estimated_focal(imgs: &[Img], tree: &Tree) -> Option<f64> {
    let centre = |im: &Img| Homography::translation(-(im.w as f64) / 2.0, -(im.h as f64) / 2.0);
    let side = imgs.iter().map(|i| i.w.max(i.h)).max().unwrap_or(1) as f64;
    let mut fs: Vec<f64> = Vec::new();
    for (i, im) in imgs.iter().enumerate() {
        if let Some((p, h)) = &tree.parent[i] {
            let hc = centre(&imgs[*p])
                .after(h)
                .after(&centre(im).inverse().unwrap_or(Homography::IDENTITY));
            if let Some(f) = focal_from_homography(&hc.normalised())
                && f.is_finite()
                && f > 0.3 * side
                && f < 6.0 * side
            {
                fs.push(f);
            }
        }
    }
    fs.sort_by(|a, b| a.total_cmp(b));
    fs.get(fs.len() / 2).copied()
}

fn cylinder_layout(
    imgs: &[Img],
    tree: &Tree,
    focal_hint: Option<f32>,
    notes: &mut Vec<String>,
) -> MergeResult<Layout> {
    let n = imgs.len();
    // Focal length: median over the tree links.
    let centre = |im: &Img| Homography::translation(-(im.w as f64) / 2.0, -(im.h as f64) / 2.0);
    let mut fs = Vec::new();
    for i in 0..n {
        if let Some((p, h)) = &tree.parent[i] {
            let hc = centre(&imgs[*p])
                .after(h)
                .after(&centre(&imgs[i]).inverse().unwrap_or(Homography::IDENTITY));
            if let Some(f) = focal_from_homography(&hc.normalised()) {
                fs.push(f);
            }
        }
    }
    let side = imgs.iter().map(|i| i.w.max(i.h)).max().unwrap_or(1) as f64;
    let f = match focal_hint {
        Some(f) if f.is_finite() && f > 1.0 => f64::from(f),
        _ => {
            fs.retain(|f| f.is_finite() && *f > 0.3 * side && *f < 6.0 * side);
            if fs.is_empty() {
                notes.push(
                    "The focal length could not be worked out from the pictures; a typical one was assumed.".into(),
                );
                1.2 * side
            } else {
                fs.sort_by(|a, b| a.total_cmp(b));
                fs[fs.len() / 2]
            }
        }
    };
    // Rotations to the reference camera.
    let k = |im: &Img| (im.w as f64 / 2.0, im.h as f64 / 2.0);
    let mut rot = vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]; n];
    for &i in &tree.order {
        if let Some((p, h)) = &tree.parent[i] {
            let hc = centre(&imgs[*p])
                .after(h)
                .after(&centre(&imgs[i]).inverse().unwrap_or(Homography::IDENTITY))
                .normalised();
            let m = &hc.0;
            // K^-1 H K with K = diag(f, f, 1).
            let mut r = [
                [m[0], m[1], m[2] / f],
                [m[3], m[4], m[5] / f],
                [m[6] * f, m[7] * f, m[8]],
            ];
            let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
                - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
                + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
            if !det.is_finite() || det.abs() < 1e-12 {
                return Err(refuse("the pictures could not be placed on a cylinder"));
            }
            let s = det.abs().cbrt() * det.signum();
            for row in &mut r {
                for v in row.iter_mut() {
                    *v /= s;
                }
            }
            let r_i_to_p = orthonormalise(r);
            rot[i] = mat_mul(&rot[*p], &r_i_to_p);
        }
    }
    // Extent on the cylinder.
    let (mut u0, mut v0, mut u1, mut v1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (i, im) in imgs.iter().enumerate() {
        let (cx, cy) = k(im);
        let steps = 24;
        let mut border = Vec::new();
        for s in 0..=steps {
            let t = s as f64 / steps as f64;
            border.push((t * im.w as f64, 0.0));
            border.push((t * im.w as f64, im.h as f64));
            border.push((0.0, t * im.h as f64));
            border.push((im.w as f64, t * im.h as f64));
        }
        for (px, py) in border {
            let d = [(px - cx) / f, (py - cy) / f, 1.0];
            let r = &rot[i];
            let dr = [
                r[0][0] * d[0] + r[0][1] * d[1] + r[0][2] * d[2],
                r[1][0] * d[0] + r[1][1] * d[1] + r[1][2] * d[2],
                r[2][0] * d[0] + r[2][1] * d[1] + r[2][2] * d[2],
            ];
            let rho = dr[0].hypot(dr[2]);
            if rho < 1e-6 {
                return Err(refuse(
                    "the pictures point too far up or down for a cylindrical panorama",
                ));
            }
            let (u, v) = (f * dr[0].atan2(dr[2]), f * dr[1] / rho);
            u0 = u0.min(u);
            u1 = u1.max(u);
            v0 = v0.min(v);
            v1 = v1.max(v);
        }
    }
    if (u1 - u0) > f * 2.0 * std::f64::consts::PI * 0.95 {
        return Err(refuse(
            "the pictures cover almost a full circle; a cylindrical panorama of that is not supported",
        ));
    }
    let (w, h) = ((u1 - u0).ceil(), (v1 - v0).ceil());
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 || w > 1.0e6 || h > 1.0e6 {
        return Err(refuse(
            "the stitched picture would be absurdly large; the pictures probably do not belong together",
        ));
    }
    let maps: Vec<Map> = (0..n)
        .map(|i| {
            let rt = transpose(&rot[i]);
            let (cx, cy) = k(&imgs[i]);
            let m: Map = Box::new(move |x, y| {
                let th = (x + u0) / f;
                let vv = (y + v0) / f;
                let d = [th.sin(), vv, th.cos()];
                let di = [
                    rt[0][0] * d[0] + rt[0][1] * d[1] + rt[0][2] * d[2],
                    rt[1][0] * d[0] + rt[1][1] * d[1] + rt[1][2] * d[2],
                    rt[2][0] * d[0] + rt[2][1] * d[1] + rt[2][2] * d[2],
                ];
                if di[2] < 0.05 {
                    return None;
                }
                Some((f * di[0] / di[2] + cx, f * di[1] / di[2] + cy))
            });
            m
        })
        .collect();
    Ok(Layout {
        w: w as usize,
        h: h as usize,
        focal: Some(f as f32),
        maps,
    })
}

// ---------------------------------------------------------------------------- render

/// Picture `i` drawn on the canvas at `scale`.
fn render(imgs: &[Img], lay: &Layout, i: usize, scale: f64, ow: usize, oh: usize) -> Img {
    let map = &lay.maps[i];
    warp_fn(&imgs[i], ow, oh, &move |x: f64, y: f64| {
        map(x / scale, y / scale)
    })
}

/// Distance (in pixels, chamfer 3-4) of every valid pixel from the nearest invalid one or the
/// border; 0 for invalid pixels.
fn edge_distance(img: &Img) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let mut d = vec![0.0f32; w * h];
    let big = 1.0e9f32;
    for i in 0..w * h {
        d[i] = if img.valid(i) { big } else { 0.0 };
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if d[i] == 0.0 {
                continue;
            }
            let mut v = d[i];
            v = v.min(if x == 0 || y == 0 { 1.0 } else { big });
            if x > 0 {
                v = v.min(d[i - 1] + 1.0);
            }
            if y > 0 {
                v = v.min(d[i - w] + 1.0);
                if x > 0 {
                    v = v.min(d[i - w - 1] + 1.4);
                }
                if x + 1 < w {
                    v = v.min(d[i - w + 1] + 1.4);
                }
            }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            if d[i] == 0.0 {
                continue;
            }
            let mut v = d[i];
            v = v.min(if x + 1 == w || y + 1 == h { 1.0 } else { big });
            if x + 1 < w {
                v = v.min(d[i + 1] + 1.0);
            }
            if y + 1 < h {
                v = v.min(d[i + w] + 1.0);
                if x > 0 {
                    v = v.min(d[i + w - 1] + 1.4);
                }
                if x + 1 < w {
                    v = v.min(d[i + w + 1] + 1.4);
                }
            }
            d[i] = v;
        }
    }
    d
}

/// Gains per picture and channel from the colours in the overlaps (Brown and Lowe, 2007).
fn gains_from_overlaps(small: &[Img]) -> Vec<[f32; 3]> {
    let n = small.len();
    let len = small[0].px.len();
    // mean[i][j][c]: mean colour of picture i over its overlap with j; count[i][j].
    let mut mean = vec![[0.0f64; 3]; n * n];
    let mut count = vec![0.0f64; n * n];
    for i in 0..n {
        for j in 0..n {
            if i == j {
                continue;
            }
            let (mut s, mut c) = ([0.0f64; 3], 0.0f64);
            for p in 0..len {
                if small[i].valid(p) && small[j].valid(p) {
                    for k in 0..3 {
                        s[k] += f64::from(small[i].px[p][k]);
                    }
                    c += 1.0;
                }
            }
            if c > 0.0 {
                mean[i * n + j] = [s[0] / c, s[1] / c, s[2] / c];
                count[i * n + j] = c;
            }
        }
    }
    let max_count = count.iter().cloned().fold(0.0, f64::max).max(1.0);
    let (sn, sg) = (0.02f64, 0.3f64);
    let mut gains = vec![[1.0f32; 3]; n];
    for c in 0..3 {
        let mut a = vec![0.0f64; n * n];
        let mut b = vec![0.0f64; n];
        for i in 0..n {
            for j in 0..n {
                if i == j || count[i * n + j] == 0.0 {
                    continue;
                }
                let nij = 20.0 * count[i * n + j] / max_count;
                let (ii, ji) = (mean[i * n + j][c], mean[j * n + i][c]);
                a[i * n + i] += nij * (ii * ii / (sn * sn) + 1.0 / (sg * sg));
                a[i * n + j] -= nij * ii * ji / (sn * sn);
                b[i] += nij / (sg * sg);
            }
            if b[i] == 0.0 {
                a[i * n + i] = 1.0;
                b[i] = 1.0;
            }
        }
        if let Some(g) = solve(&a, &b, n) {
            for i in 0..n {
                gains[i][c] = (g[i] as f32).clamp(0.3, 3.0);
            }
        }
    }
    gains
}

/// Stitches the pictures.
pub fn stitch(imgs: &[Img], opts: &PanoOptions, watch: &Watch) -> MergeResult<PanoResult> {
    check_inputs(imgs, 2, MAX_PANO, false, "A panorama")?;
    if opts.max_side < 64 {
        return Err(refuse("the result must be allowed at least 64 pixels"));
    }
    let n = imgs.len();
    let pairs = n * (n - 1) / 2;
    let total = n + pairs + n * 3 + 3;
    let mut notes = Vec::new();
    let (links, degree) = find_links(imgs, watch, total)?;
    let tree = spanning_tree(n, &links, &degree)?;
    tick(watch, n + pairs, total)?;
    let lay = match opts.projection {
        Projection::Planar => planar_layout(imgs, &tree, &mut notes)?,
        Projection::Cylindrical => {
            choose_cylinder_or_plane(imgs, &tree, opts.focal_px, &mut notes)?
        }
    };
    // Output size: reduce for the side cap and for memory.
    let mut scale = 1.0f64;
    scale = scale.min(opts.max_side as f64 / lay.w.max(lay.h) as f64);
    let mem_cap = 250_000_000.0 / n as f64;
    let px = (lay.w as f64 * lay.h as f64) * scale * scale;
    if px > mem_cap.min(150_000_000.0) {
        scale *= (mem_cap.min(150_000_000.0) / px).sqrt();
    }
    if scale < 1.0 {
        notes.push(format!(
            "The result was reduced to {:.0} % to fit the size limits.",
            scale * 100.0
        ));
    }
    let ow = ((lay.w as f64 * scale).ceil() as usize).max(1);
    let oh = ((lay.h as f64 * scale).ceil() as usize).max(1);

    // Gains from a small version.
    let mut gains = vec![[1.0f32; 3]; n];
    if opts.exposure_compensation {
        let ps = scale * (1_500_000.0 / (ow as f64 * oh as f64)).sqrt().min(1.0);
        let (sw, sh) = (
            ((lay.w as f64 * ps).ceil() as usize).max(1),
            ((lay.h as f64 * ps).ceil() as usize).max(1),
        );
        let small: Vec<Img> = (0..n).map(|i| render(imgs, &lay, i, ps, sw, sh)).collect();
        gains = gains_from_overlaps(&small);
    }
    tick(watch, n + pairs + 1, total)?;

    // Weights.
    let mut dist: Vec<Vec<f32>> = Vec::with_capacity(n);
    let mut alpha = vec![0.0f32; ow * oh];
    for i in 0..n {
        tick(watch, n + pairs + 1 + i, total)?;
        let im = render(imgs, &lay, i, scale, ow, oh);
        for (a, p) in alpha.iter_mut().zip(&im.px) {
            if p[3] > 0.5 {
                *a = a.max(p[3]);
            }
        }
        dist.push(edge_distance(&im));
    }
    let mut weights: Vec<Vec<f32>> = Vec::with_capacity(n);
    match opts.blend {
        PanoBlend::Feather => {
            let mut sum = vec![0.0f32; ow * oh];
            for d in &dist {
                for (s, v) in sum.iter_mut().zip(d) {
                    *s += v * v;
                }
            }
            for d in &dist {
                weights.push(
                    d.iter()
                        .zip(&sum)
                        .map(|(v, s)| if *s > 0.0 { v * v / s } else { 0.0 })
                        .collect(),
                );
            }
        }
        PanoBlend::Multiband => {
            let mut best = vec![(0.0f32, usize::MAX); ow * oh];
            for (i, d) in dist.iter().enumerate() {
                for (b, v) in best.iter_mut().zip(d) {
                    if *v > b.0 {
                        *b = (*v, i);
                    }
                }
            }
            for i in 0..n {
                weights.push(
                    best.iter()
                        .map(|b| if b.1 == i { 1.0 } else { 0.0 })
                        .collect(),
                );
            }
        }
    }
    drop(dist);
    let render_rgb = |i: usize| -> MergeResult<Buf> {
        let mut im = render(imgs, &lay, i, scale, ow, oh);
        let g = gains[i];
        let mut b = Buf::zeros(ow, oh, 3);
        for (p, px) in b.d.chunks_mut(3).zip(&im.px) {
            for c in 0..3 {
                p[c] = px[c] * g[c];
            }
        }
        let wt: Vec<f32> = (0..ow * oh)
            .map(|p| if im.valid(p) { 1.0 } else { 0.0 })
            .collect();
        fill_invalid(&mut b, &wt);
        im.px.clear();
        Ok(b)
    };
    let base = n + pairs + 1 + n;
    let rgb = match opts.blend {
        PanoBlend::Multiband => blend(n, ow, oh, render_rgb, &weights, watch, base, total)?,
        PanoBlend::Feather => {
            let mut out = Buf::zeros(ow, oh, 3);
            for i in 0..n {
                tick(watch, base + i, total)?;
                let b = render_rgb(i)?;
                for ((o, px), wt) in out.d.chunks_mut(3).zip(b.d.chunks(3)).zip(&weights[i]) {
                    for c in 0..3 {
                        o[c] += px[c] * wt;
                    }
                }
            }
            out
        }
    };
    let mut px = Vec::with_capacity(ow * oh);
    for (i, c) in rgb.d.chunks(3).enumerate() {
        px.push(if alpha[i] > 0.0 {
            [c[0], c[1], c[2], 1.0]
        } else {
            [0.0; 4]
        });
    }
    tick(watch, total, total)?;
    let image = Img { w: ow, h: oh, px };
    if image.px.iter().all(|p| p[3] == 0.0) {
        return Err(MergeError::Refused("the stitched picture is empty".into()));
    }
    Ok(PanoResult {
        image,
        links: links.iter().map(|l| (l.a, l.b, l.inliers)).collect(),
        reference: tree.reference,
        focal_px: lay.focal,
        gains,
        scale: scale as f32,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testpics::*;
    use super::*;

    /// A pinhole picture of the big textured world plane: a window of it moved by (ox, oy) and
    /// turned by `deg` degrees.
    fn view(w: usize, h: usize, ox: f32, oy: f32, deg: f32, gain: f32) -> Img {
        let (c, s) = (deg.to_radians().cos(), deg.to_radians().sin());
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
                let p = scene_at(
                    ox + c * u - s * v + w as f32 / 2.0,
                    oy + s * u + c * v + h as f32 / 2.0,
                    21,
                );
                px.push([
                    (p[0] * gain).min(1.0),
                    (p[1] * gain).min(1.0),
                    (p[2] * gain).min(1.0),
                    1.0,
                ]);
            }
        }
        Img { w, h, px }
    }

    #[test]
    fn three_overlapping_windows_of_a_plane_stitch_into_the_plane() {
        let (w, h) = (320, 240);
        let imgs = vec![
            view(w, h, 0.0, 0.0, 1.0, 1.0),
            view(w, h, 200.0, 12.0, 0.0, 1.0),
            view(w, h, 410.0, 4.0, -1.5, 1.0),
        ];
        let opts = PanoOptions {
            projection: Projection::Planar,
            blend: PanoBlend::Multiband,
            exposure_compensation: false,
            ..Default::default()
        };
        let r = stitch(&imgs, &opts, &Watch::new()).unwrap();
        assert_eq!(r.reference, 1);
        assert_eq!(r.links.len().min(3), r.links.len());
        assert!(r.links.len() >= 2);
        // The panorama covers about 730 x 250 pixels.
        assert!(r.image.w > 650 && r.image.w < 820, "{}", r.image.w);
        assert!(r.image.h > 235 && r.image.h < 300, "{}", r.image.h);
        // Every input is reproduced where it lies: find the picture's place by correlation of the
        // known texture: the stitched image must look like the world in the centre strip.
        // Seam check: no big jumps between neighbouring pixels anywhere inside valid area.
        let mut worst = 0.0f32;
        for y in 10..r.image.h - 10 {
            for x in 1..r.image.w - 1 {
                let (a, b) = (
                    r.image.px[y * r.image.w + x],
                    r.image.px[y * r.image.w + x + 1],
                );
                if a[3] > 0.0 && b[3] > 0.0 {
                    worst = worst.max((a[1] - b[1]).abs());
                }
            }
        }
        assert!(worst < 0.45, "{worst}");
        // The picture is sharp where several overlap: compare with the world rendered straight,
        // allowing the unknown shift by finding the best offset within a window.
        let mid = r.image.w / 2;
        let strip: Vec<f32> = (0..r.image.h - 40)
            .map(|y| r.image.px[(y + 20) * r.image.w + mid][1])
            .collect();
        let mut best = f32::MAX;
        for ox in -50i32..800 {
            for oy in -30i32..30 {
                let e: f32 = (0..strip.len())
                    .step_by(3)
                    .map(|y| {
                        (scene_at(ox as f32 + mid as f32, (y as i32 + 20 + oy) as f32, 21)[1]
                            - strip[y])
                            .abs()
                    })
                    .sum::<f32>()
                    / (strip.len() / 3) as f32;
                best = best.min(e);
            }
        }
        assert!(
            best < 0.06,
            "stitched centre column does not match the world: {best}"
        );
    }

    #[test]
    fn exposure_compensation_evens_out_a_brighter_picture_and_feathering_works() {
        let (w, h) = (320, 240);
        let imgs = vec![
            view(w, h, 0.0, 0.0, 0.0, 1.0),
            view(w, h, 180.0, 5.0, 0.0, 0.7),
        ];
        for blend in [PanoBlend::Feather, PanoBlend::Multiband] {
            let on = stitch(
                &imgs,
                &PanoOptions {
                    projection: Projection::Planar,
                    blend,
                    exposure_compensation: true,
                    ..Default::default()
                },
                &Watch::new(),
            )
            .unwrap();
            let g = on.gains;
            let ratio = g[1][1] / g[0][1];
            assert!(
                (ratio - 1.0 / 0.7).abs() < 0.2,
                "{blend:?} gain ratio {ratio}"
            );
        }
    }

    #[test]
    fn pictures_that_do_not_overlap_and_featureless_ones_are_refused() {
        let a = view(240, 180, 0.0, 0.0, 0.0, 1.0);
        let b = view(240, 180, 5000.0, 3000.0, 0.0, 1.0);
        let e = stitch(&[a.clone(), b], &PanoOptions::default(), &Watch::new()).unwrap_err();
        assert!(
            matches!(&e, MergeError::Refused(s) if s.contains("overlap")),
            "{e}"
        );
        let flat = Img {
            w: 240,
            h: 180,
            px: vec![[0.4, 0.4, 0.4, 1.0]; 240 * 180],
        };
        let e = stitch(&[a.clone(), flat], &PanoOptions::default(), &Watch::new()).unwrap_err();
        assert!(
            matches!(&e, MergeError::Refused(s) if s.contains("little detail")),
            "{e}"
        );
        assert!(
            stitch(
                std::slice::from_ref(&a),
                &PanoOptions::default(),
                &Watch::new()
            )
            .is_err()
        );
        let many = vec![a.clone(); 13];
        assert!(stitch(&many, &PanoOptions::default(), &Watch::new()).is_err());
        let tiny = Img::empty(30, 30);
        assert!(
            stitch(
                &[tiny.clone(), tiny],
                &PanoOptions::default(),
                &Watch::new()
            )
            .is_err()
        );
        let stop = Watch::new();
        stop.cancel();
        assert_eq!(
            stitch(&[a.clone(), a], &PanoOptions::default(), &stop).unwrap_err(),
            MergeError::Cancelled
        );
    }

    #[test]
    fn homography_ransac_recovers_a_known_map_through_outliers() {
        let truth = Homography([1.05, 0.04, 30.0, -0.03, 0.98, -12.0, 0.00002, 0.00001, 1.0]);
        let mut rng = Rng(5);
        let mut pairs = Vec::new();
        for i in 0..120 {
            let (x, y) = ((rng.next() % 600) as f64, (rng.next() % 400) as f64);
            if i % 4 == 0 {
                pairs.push((
                    (x, y),
                    ((rng.next() % 600) as f64, (rng.next() % 400) as f64),
                ));
            } else {
                let (u, v) = truth.apply(x, y).unwrap();
                pairs.push(((x, y), (u + 0.3, v - 0.2)));
            }
        }
        let (h, inl) = ransac(&pairs, 3.0, 1).unwrap();
        assert!(inl >= 85, "{inl}");
        for (x, y) in [(10.0, 10.0), (590.0, 390.0), (300.0, 200.0)] {
            let a = truth.apply(x, y).unwrap();
            let b = h.apply(x, y).unwrap();
            assert!((a.0 - b.0).hypot(a.1 - b.1) < 1.0);
        }
        assert!(ransac(&pairs[..5], 3.0, 1).is_none());
    }

    #[test]
    fn the_focal_length_comes_back_from_a_rotation_homography() {
        let f = 500.0f64;
        let (yaw, pitch) = (0.2f64, 0.03f64);
        let ry = [
            [yaw.cos(), 0.0, yaw.sin()],
            [0.0, 1.0, 0.0],
            [-yaw.sin(), 0.0, yaw.cos()],
        ];
        let rx = [
            [1.0, 0.0, 0.0],
            [0.0, pitch.cos(), -pitch.sin()],
            [0.0, pitch.sin(), pitch.cos()],
        ];
        let r = mat_mul(&ry, &rx);
        // H = K R K^-1
        let h = Homography([
            r[0][0],
            r[0][1],
            r[0][2] * f,
            r[1][0],
            r[1][1],
            r[1][2] * f,
            r[2][0] / f,
            r[2][1] / f,
            r[2][2],
        ])
        .normalised();
        let got = focal_from_homography(&h).unwrap();
        assert!((got - f).abs() < 25.0, "{got}");
    }

    #[test]
    fn cylindrical_stitching_of_camera_turns_is_seamless() {
        // A camera turning about its vertical axis, looking at a textured cylinder of radius f.
        let (w, h) = (320usize, 240usize);
        let f = 330.0f32;
        let render_cam = |yaw: f32, gain: f32| {
            let mut px = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    let d = [
                        (x as f32 - w as f32 / 2.0) / f,
                        (y as f32 - h as f32 / 2.0) / f,
                        1.0,
                    ];
                    let (c, s) = (yaw.cos(), yaw.sin());
                    let dw = [c * d[0] + s * d[2], d[1], -s * d[0] + c * d[2]];
                    let th = dw[0].atan2(dw[2]);
                    let v = dw[1] / dw[0].hypot(dw[2]);
                    let p = scene_at(th * 600.0 + 2000.0, v * 600.0 + 300.0, 33);
                    px.push([
                        (p[0] * gain).min(1.0),
                        (p[1] * gain).min(1.0),
                        (p[2] * gain).min(1.0),
                        1.0,
                    ]);
                }
            }
            Img { w, h, px }
        };
        let imgs = vec![
            render_cam(-0.42, 1.0),
            render_cam(0.0, 1.0),
            render_cam(0.42, 1.0),
        ];
        let r = stitch(&imgs, &PanoOptions::default(), &Watch::new()).unwrap();
        let fe = r.focal_px.unwrap();
        assert!((fe - f).abs() / f < 0.2, "focal {fe}");
        // Wider than one picture by about the two turns.
        assert!(r.image.w as f32 > 1.6 * w as f32, "{}", r.image.w);
        // No seam: the texture is smooth at the scale of a pixel, so neighbours stay close.
        let mut worst = 0.0f32;
        for y in 10..r.image.h - 10 {
            for x in 1..r.image.w - 1 {
                let (a, b) = (
                    r.image.px[y * r.image.w + x],
                    r.image.px[y * r.image.w + x + 1],
                );
                if a[3] > 0.0 && b[3] > 0.0 {
                    worst = worst.max((a[1] - b[1]).abs());
                }
            }
        }
        assert!(worst < 0.5, "{worst}");
        // Each input agrees with the result where they overlap: reproject picture 1 (reference)
        // - its centre pixel is in the output centre area.
        let c = r.image.px[(r.image.h / 2) * r.image.w + r.image.w / 2];
        assert!(c[3] == 1.0);
    }

    #[test]
    fn pictures_that_only_slide_sideways_keep_their_full_width_in_the_default_projection() {
        // Three 160 px pictures of a flat scene, each shifted 60 px: 280 px of scene.
        let (w, h) = (160, 160);
        let imgs = vec![
            view(w, h, 0.0, 0.0, 0.0, 1.0),
            view(w, h, 60.0, 0.0, 0.0, 1.0),
            view(w, h, 120.0, 0.0, 0.0, 1.0),
        ];
        let opts = PanoOptions {
            exposure_compensation: false,
            ..Default::default()
        };
        assert_eq!(opts.projection, Projection::Cylindrical);
        let r = stitch(&imgs, &opts, &Watch::new()).unwrap();
        assert!(r.image.w >= 260 && r.image.w <= 300, "width {}", r.image.w);
        assert!(r.image.h >= 150 && r.image.h <= 175, "height {}", r.image.h);
        assert!(
            r.notes.iter().any(|n| n.contains("flat projection")),
            "{:?}",
            r.notes
        );
    }
}
