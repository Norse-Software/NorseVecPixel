//! HDR merge: several exposures of one scene become one picture of linear radiance, values
//! above 1 allowed (a 32-bit float layer).
//!
//! Model: the pictures are taken as linear light after the sRGB decode (no camera response
//! curve is recovered: for photographs from a camera with a strong tone curve the result is an
//! approximation). A pixel of exposure `i` equals `radiance * t_i`, clipped at white. The
//! radiance is the weighted mean of `value_i / t_i`, weights being a hat function of the
//! displayed value (well-exposed pixels count, clipped and nearly black ones almost not;
//! Debevec and Malik, 1997, without the response curve) times `t_i` (a longer exposure carries
//! less noise per unit of radiance; Granados et al., 2010). The exposure ratios come from the
//! caller (EXIF or typed in) or are estimated from the pictures themselves as the median ratio of
//! the pixels that are well exposed in two neighbouring brackets.
//!
//! Ghost removal: when three or more pictures cover a pixel, samples that disagree with the
//! weighted median of the estimates by more than a tolerance are thrown out (outlier
//! rejection, as in Khan et al., 2006, and Granados et al., 2013, in a simple form), so a
//! car that moved between frames is taken from the frames that agree.

use super::align::align_all;
use super::{Img, MergeResult, check_inputs, median, refuse, tick};
use crate::Watch;
use crate::par::par_chunks;

/// The most pictures an HDR merge takes.
pub const MAX_BRACKETS: usize = 16;

#[derive(Clone, Debug)]
pub struct HdrOptions {
    /// Align the pictures to the reference exposure first (hand-held brackets).
    pub align: bool,
    /// The exposure of each picture in stops (EV, any zero point; +1 = twice the light), when
    /// known. `None` = estimated from the pictures.
    pub exposure_ev: Option<Vec<f32>>,
    /// How strictly samples that disagree are rejected: 0 = never, 1 = usual, 2 = strict.
    pub ghost_removal: f32,
}

impl Default for HdrOptions {
    fn default() -> Self {
        Self {
            align: false,
            exposure_ev: None,
            ghost_removal: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HdrResult {
    pub image: Img,
    /// The exposure of each picture in stops relative to the reference one.
    pub ev: Vec<f32>,
    /// The picture the radiance is scaled to (its pixels keep their values where well exposed).
    pub reference: usize,
    /// Samples thrown out as moving objects.
    pub rejected: usize,
    pub notes: Vec<String>,
}

/// How much a displayed value `z` (0..1) is trusted.
fn hat(z: f32) -> f32 {
    if z >= 0.985 {
        return 1e-4;
    }
    if z <= 0.02 {
        return 1e-4 * (z / 0.02).max(0.1);
    }
    (1.0 - (2.0 * z - 1.0).abs()).max(0.02)
}

fn encoded(v: f32) -> f32 {
    nvp_color::linear_to_srgb(v.clamp(0.0, 1.0))
}

fn lum(p: &[f32; 4]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// The brightness ratio `b / a` of two pictures: the median over pixels well exposed in both.
fn ratio(a: &Img, b: &Img) -> Option<f32> {
    let n = a.px.len();
    let step = (n / 400_000).max(1);
    let mut r = Vec::new();
    let mut both = 0usize;
    for i in (0..n).step_by(step) {
        if !a.valid(i) || !b.valid(i) {
            continue;
        }
        both += 1;
        let (la, lb) = (lum(&a.px[i]), lum(&b.px[i]));
        let (ea, eb) = (encoded(la), encoded(lb));
        if (0.1..0.9).contains(&ea) && (0.1..0.9).contains(&eb) && la > 1e-5 {
            r.push(lb / la);
        }
    }
    (r.len() >= 200 || (r.len() >= 20 && r.len() * 20 >= both)).then(|| median(&mut r))
}

fn mean_brightness(im: &Img) -> f32 {
    let step = (im.px.len() / 100_000).max(1);
    let (mut s, mut n) = (0.0f64, 0.0f64);
    for p in im.px.iter().step_by(step) {
        if p[3] > 0.5 {
            s += f64::from(encoded(lum(p)));
            n += 1.0;
        }
    }
    if n > 0.0 { (s / n) as f32 } else { 0.0 }
}

/// Merges the brackets.
pub fn merge(imgs: &[Img], opts: &HdrOptions, watch: &Watch) -> MergeResult<HdrResult> {
    check_inputs(imgs, 2, MAX_BRACKETS, true, "An HDR merge")?;
    let n = imgs.len();
    if let Some(ev) = &opts.exposure_ev {
        if ev.len() != n {
            return Err(refuse(format!(
                "{} exposure values were given for {n} pictures",
                ev.len()
            )));
        }
        if ev.iter().any(|e| !e.is_finite() || e.abs() > 40.0) {
            return Err(refuse(
                "an exposure value is not a sensible number of stops",
            ));
        }
    }
    if !opts.ghost_removal.is_finite() || !(0.0..=4.0).contains(&opts.ghost_removal) {
        return Err(refuse("the ghost removal strength must be between 0 and 4"));
    }
    let total = n * 3 + 2;
    let mut notes = Vec::new();

    // The reference is the picture of middle brightness.
    tick(watch, 0, total)?;
    let bright: Vec<f32> = imgs.iter().map(mean_brightness).collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| bright[a].total_cmp(&bright[b]));
    let reference = order[n / 2];

    let mut work: Vec<Img>;
    let src: &[Img] = if opts.align {
        work = imgs.to_vec();
        align_all(&mut work, reference, watch, 1, total)?;
        &work
    } else {
        imgs
    };

    // Exposure of every picture relative to the reference, as a brightness factor `t`.
    let t: Vec<f32> = match &opts.exposure_ev {
        Some(ev) => ev.iter().map(|e| (e - ev[reference]).exp2()).collect(),
        None => {
            // Chain the ratios of neighbours in brightness order.
            let mut t = vec![1.0f32; n];
            let mut chain = vec![1.0f32; n]; // factor of order[k] relative to order[0]
            for k in 1..n {
                let (a, b) = (order[k - 1], order[k]);
                let r = ratio(&src[a], &src[b]).ok_or_else(|| {
                    refuse(format!(
                        "the exposure difference between pictures {} and {} could not be \
                         estimated (they share too few well-exposed pixels); give the \
                         exposures",
                        a + 1,
                        b + 1
                    ))
                })?;
                chain[k] = chain[k - 1] * r;
            }
            let ref_pos = n / 2;
            for k in 0..n {
                t[order[k]] = chain[k] / chain[ref_pos];
            }
            t
        }
    };
    if t.iter().any(|v| !v.is_finite() || *v <= 1e-6 || *v > 1e6) {
        return Err(refuse(
            "the exposures are not usable (a picture is black or the ratios are absurd)",
        ));
    }
    let ev: Vec<f32> = t.iter().map(|v| v.log2()).collect();
    if ev.iter().all(|e| e.abs() < 0.05) {
        notes.push("All pictures have the same exposure; the merge is a plain average.".into());
    }

    tick(watch, n * 2 + 1, total)?;
    let (w, h) = (src[0].w, src[0].h);
    let strict = opts.ghost_removal;
    let tol = if strict > 0.0 {
        0.45 / strict
    } else {
        f32::INFINITY
    };
    let rejected = std::sync::atomic::AtomicUsize::new(0);
    let mut out = vec![[0.0f32; 4]; w * h];
    par_chunks(&mut out, w, |first, chunk| {
        if watch.is_cancelled() {
            return;
        }
        let mut cand: Vec<(f32, f32)> = Vec::with_capacity(n); // (estimate, weight)
        let mut local_rejected = 0usize;
        for (j, px) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let mut alpha = 0.0f32;
            let mut any = false;
            for im in src {
                if im.px[i][3] > 0.0 {
                    alpha = alpha.max(im.px[i][3]);
                }
                any |= im.valid(i);
            }
            if !any {
                *px = [0.0; 4];
                continue;
            }
            // Luminance estimates for outlier rejection.
            let mut keep = [true; MAX_BRACKETS];
            if n >= 3 && strict > 0.0 {
                cand.clear();
                for (k, im) in src.iter().enumerate() {
                    let p = im.px[i];
                    if !im.valid(i) {
                        continue;
                    }
                    let z = encoded(p[0].max(p[1]).max(p[2]));
                    cand.push((lum(&p) / t[k], hat(z) * t[k]));
                }
                if cand.len() >= 3 {
                    let mut sorted = cand.clone();
                    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let half = sorted.iter().map(|c| c.1).sum::<f32>() * 0.5;
                    let mut acc = 0.0;
                    let mut med = sorted[sorted.len() / 2].0;
                    for c in &sorted {
                        acc += c.1;
                        if acc >= half {
                            med = c.0;
                            break;
                        }
                    }
                    let floor = 0.004;
                    for (k, im) in src.iter().enumerate() {
                        let p = im.px[i];
                        if !im.valid(i) {
                            continue;
                        }
                        let z = encoded(p[0].max(p[1]).max(p[2]));
                        // Only trustworthy samples can be called outliers.
                        if hat(z) > 0.15 && (lum(&p) / t[k] - med).abs() > tol * med.max(floor) {
                            keep[k] = false;
                            local_rejected += 1;
                        }
                    }
                    if !keep[..n].iter().zip(src).any(|(&kp, im)| kp && im.valid(i)) {
                        keep = [true; MAX_BRACKETS];
                    }
                }
            }
            let mut sum = [0.0f32; 3];
            let mut wsum = [0.0f32; 3];
            for (k, im) in src.iter().enumerate() {
                if !keep[k] || !im.valid(i) {
                    continue;
                }
                let p = im.px[i];
                for c in 0..3 {
                    let wt = hat(encoded(p[c])) * t[k];
                    sum[c] += wt * p[c] / t[k];
                    wsum[c] += wt;
                }
            }
            for c in 0..3 {
                px[c] = if wsum[c] > 0.0 { sum[c] / wsum[c] } else { 0.0 };
            }
            px[3] = alpha;
        }
        rejected.fetch_add(local_rejected, std::sync::atomic::Ordering::Relaxed);
    });
    tick(watch, total, total)?;
    Ok(HdrResult {
        image: Img { w, h, px: out },
        ev,
        reference,
        rejected: rejected.load(std::sync::atomic::Ordering::Relaxed),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::super::MergeError;
    use super::super::testpics::*;
    use super::*;

    /// A scene of radiance 0.02 .. 6 and its exposures (clipped, 8-bit quantised, as pictures
    /// from a camera would be after the sRGB decode).
    fn radiance(w: usize, h: usize) -> Img {
        let mut s = scene(w, h, 8);
        for (i, p) in s.px.iter_mut().enumerate() {
            let x = (i % w) as f32 / w as f32;
            let k = 0.02 * (300.0f32).powf(x); // 0.02 .. 6 across the picture
            for c in 0..3 {
                p[c] = k * (0.6 + 0.8 * p[c]);
            }
        }
        s
    }

    fn expose(r: &Img, t: f32) -> Img {
        let mut e = r.clone();
        for p in &mut e.px {
            for c in 0..3 {
                let v = (p[c] * t).clamp(0.0, 1.0);
                let q = (nvp_color::linear_to_srgb(v) * 255.0).round() / 255.0;
                p[c] = nvp_color::srgb_to_linear(q);
            }
        }
        e
    }

    #[test]
    fn three_brackets_recover_the_radiance_and_the_exposure_ratios() {
        let (w, h) = (160, 90);
        let r = radiance(w, h);
        let imgs = vec![expose(&r, 4.0), expose(&r, 0.25), expose(&r, 1.0)];
        let res = merge(&imgs, &HdrOptions::default(), &Watch::new()).unwrap();
        assert_eq!(res.reference, 2, "the middle exposure is the reference");
        let want = [2.0, -2.0, 0.0];
        for (g, e) in res.ev.iter().zip(want) {
            assert!((g - e).abs() < 0.12, "{:?}", res.ev);
        }
        let mut worst = 0.0f32;
        let mut n = 0;
        for i in 0..w * h {
            for c in 0..3 {
                let truth = r.px[i][c];
                if (0.05..3.0).contains(&truth) {
                    worst = worst.max((res.image.px[i][c] / truth - 1.0).abs());
                    n += 1;
                }
            }
        }
        assert!(n > 5000);
        assert!(worst < 0.25, "worst relative error {worst}");
        // Values above white exist in the result.
        assert!(res.image.px.iter().any(|p| p[0] > 1.5));
    }

    #[test]
    fn given_exposures_are_used_and_agree_with_the_estimate() {
        let (w, h) = (96, 64);
        let r = radiance(w, h);
        let imgs = vec![expose(&r, 0.5), expose(&r, 2.0)];
        let opts = HdrOptions {
            exposure_ev: Some(vec![-1.0, 1.0]),
            ..Default::default()
        };
        let res = merge(&imgs, &opts, &Watch::new()).unwrap();
        assert!(
            (res.ev[res.reference ^ 1] - if res.reference == 0 { 2.0 } else { -2.0 }).abs() < 1e-4
        );
        let est = merge(&imgs, &HdrOptions::default(), &Watch::new()).unwrap();
        for (a, b) in res.ev.iter().zip(&est.ev) {
            assert!((a - b).abs() < 0.12, "{:?} {:?}", res.ev, est.ev);
        }
    }

    #[test]
    fn a_moving_object_in_one_frame_is_rejected() {
        let (w, h) = (96, 64);
        let mut r = radiance(w, h);
        // Put a region of radiance about 0.2 in the middle.
        for y in 20..40 {
            for x in 30..50 {
                r.px[y * w + x] = [0.2, 0.2, 0.2, 1.0];
            }
        }
        let mut imgs = vec![expose(&r, 0.25), expose(&r, 1.0), expose(&r, 4.0)];
        // In the middle exposure a passer-by shows 0.6 instead of 0.2.
        for y in 20..40 {
            for x in 30..50 {
                imgs[1].px[y * w + x] = [0.6, 0.6, 0.6, 1.0];
            }
        }
        let on = merge(&imgs, &HdrOptions::default(), &Watch::new()).unwrap();
        let off = merge(
            &imgs,
            &HdrOptions {
                ghost_removal: 0.0,
                ..Default::default()
            },
            &Watch::new(),
        )
        .unwrap();
        let at = 30 * w + 40;
        let (good, bad) = (on.image.px[at][0], off.image.px[at][0]);
        assert!((good / 0.2 - 1.0).abs() < 0.15, "with removal {good}");
        assert!(bad > 0.28, "without removal {bad}");
        assert!(on.rejected > 100);
    }

    #[test]
    fn alignment_lets_a_shaken_bracket_merge_sharply() {
        let (w, h) = (200, 150);
        let r = radiance(w, h);
        let imgs = vec![
            expose(&r, 1.0),
            shifted(&expose(&r, 4.0), 5, -3),
            shifted(&expose(&r, 0.25), -4, 4),
        ];
        let opts = HdrOptions {
            align: true,
            ..Default::default()
        };
        let res = merge(&imgs, &opts, &Watch::new()).unwrap();
        let mut worst = 0.0f32;
        for y in 20..130 {
            for x in 20..180 {
                let i = y * w + x;
                let truth = r.px[i][1];
                if (0.05..3.0).contains(&truth) {
                    worst = worst.max((res.image.px[i][1] / truth - 1.0).abs());
                }
            }
        }
        assert!(worst < 0.3, "{worst}");
    }

    #[test]
    fn nonsense_is_refused_and_a_stop_is_honoured() {
        let a = scene(16, 16, 1);
        let w = Watch::new();
        assert!(merge(std::slice::from_ref(&a), &HdrOptions::default(), &w).is_err());
        assert!(merge(&[a.clone(), scene(8, 8, 1)], &HdrOptions::default(), &w).is_err());
        let bad_ev = HdrOptions {
            exposure_ev: Some(vec![0.0]),
            ..Default::default()
        };
        assert!(merge(&[a.clone(), a.clone()], &bad_ev, &w).is_err());
        let nan_ev = HdrOptions {
            exposure_ev: Some(vec![0.0, f32::NAN]),
            ..Default::default()
        };
        assert!(merge(&[a.clone(), a.clone()], &nan_ev, &w).is_err());
        let bad_ghost = HdrOptions {
            ghost_removal: f32::NAN,
            ..Default::default()
        };
        assert!(merge(&[a.clone(), a.clone()], &bad_ghost, &w).is_err());
        // Two black pictures cannot give an exposure ratio.
        let black = Img {
            w: 16,
            h: 16,
            px: vec![[0.0, 0.0, 0.0, 1.0]; 256],
        };
        assert!(merge(&[black.clone(), black], &HdrOptions::default(), &w).is_err());
        let stop = Watch::new();
        stop.cancel();
        assert_eq!(
            merge(&[a.clone(), a], &HdrOptions::default(), &stop).unwrap_err(),
            MergeError::Cancelled
        );
    }
}
