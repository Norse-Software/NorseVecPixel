//! Image stacks: N aligned pictures of the same scene reduced to one by a statistic per pixel.
//! Mean, median, maximum, minimum, range, sum and standard deviation are the live group modes
//! of `nvp_core::GroupMode` (the same code, so a stack made here equals a live group of the
//! same layers); the sigma-clipped mean is new: samples further than `kappa` standard
//! deviations from the mean are thrown out and the mean is taken again, which removes
//! passers-by, satellites and hot pixels while keeping the noise reduction of a mean.

use super::align::align_all;
use super::{Img, MergeResult, check_inputs, tick};
use crate::Watch;
use crate::par::par_chunks;
use nvp_core::GroupMode;

/// How the pictures are combined.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StackMode {
    /// One of the live group statistics (not `Normal`).
    Group(GroupMode),
    /// The mean without samples beyond `kappa` standard deviations, repeated up to
    /// `iterations` times.
    SigmaClip { kappa: f32, iterations: u32 },
}

impl StackMode {
    pub const DEFAULT_SIGMA: StackMode = StackMode::SigmaClip {
        kappa: 2.0,
        iterations: 3,
    };

    pub fn label(self) -> String {
        match self {
            StackMode::Group(m) => m.label().to_string(),
            StackMode::SigmaClip { .. } => "Sigma-clipped mean".into(),
        }
    }

    /// The name used by the agent API.
    pub fn code(self) -> &'static str {
        match self {
            StackMode::Group(m) => m.code(),
            StackMode::SigmaClip { .. } => "sigma_clip",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        if code == "sigma_clip" {
            return Some(Self::DEFAULT_SIGMA);
        }
        GroupMode::from_code(code)
            .filter(|m| m.is_live())
            .map(StackMode::Group)
    }

    /// The modes offered, in menu order.
    pub fn all() -> Vec<StackMode> {
        let mut v = vec![StackMode::DEFAULT_SIGMA];
        v.extend(
            GroupMode::ALL
                .into_iter()
                .filter(|m| m.is_live())
                .map(StackMode::Group),
        );
        v
    }
}

/// The options of a stack.
#[derive(Clone, Copy, Debug)]
pub struct StackOptions {
    pub mode: StackMode,
    /// Align every picture to the middle one first.
    pub align: bool,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            mode: StackMode::DEFAULT_SIGMA,
            align: false,
        }
    }
}

/// The sigma-clipped mean of the samples (straight linear colour, alpha above 0 only).
fn sigma_clip(
    samples: &[[f32; 4]],
    kappa: f32,
    iterations: u32,
    keep: &mut Vec<usize>,
) -> [f32; 4] {
    keep.clear();
    keep.extend((0..samples.len()).filter(|&i| samples[i][3] > 0.0));
    let alpha = keep.iter().fold(0.0f32, |a, &i| a.max(samples[i][3]));
    if keep.is_empty() {
        return [0.0; 4];
    }
    let kappa = kappa.max(0.5);
    for _ in 0..iterations {
        if keep.len() < 3 {
            break;
        }
        let n = keep.len() as f32;
        let mut mean = [0.0f32; 3];
        for &i in keep.iter() {
            for c in 0..3 {
                mean[c] += samples[i][c];
            }
        }
        for m in &mut mean {
            *m /= n;
        }
        let mut var = [0.0f32; 3];
        for &i in keep.iter() {
            for c in 0..3 {
                var[c] += (samples[i][c] - mean[c]).powi(2);
            }
        }
        let sd: [f32; 3] = std::array::from_fn(|c| (var[c] / n).sqrt());
        let before = keep.len();
        // A sample goes when any channel is an outlier; never throw out everything.
        let kept: Vec<usize> = keep
            .iter()
            .copied()
            .filter(|&i| (0..3).all(|c| (samples[i][c] - mean[c]).abs() <= kappa * sd[c] + 1e-6))
            .collect();
        if kept.is_empty() || kept.len() == before {
            break;
        }
        *keep = kept;
    }
    let n = keep.len() as f32;
    let mut out = [0.0f32; 4];
    for &i in keep.iter() {
        for c in 0..3 {
            out[c] += samples[i][c];
        }
    }
    for c in 0..3 {
        out[c] /= n;
    }
    out[3] = alpha;
    out
}

/// Reduces the pictures (same size) to one. With `align`, every picture is first moved onto the
/// middle one.
pub fn stack(imgs: &[Img], opts: &StackOptions, watch: &Watch) -> MergeResult<Img> {
    check_inputs(imgs, 2, super::MAX_IMAGES, true, "A stack")?;
    if let StackMode::Group(GroupMode::Normal) = opts.mode {
        return Err(super::refuse("Normal is not a way to combine pictures"));
    }
    let n = imgs.len();
    let total = if opts.align { n * 2 } else { n + 1 };
    let mut work: Vec<Img>;
    let src: &[Img] = if opts.align {
        work = imgs.to_vec();
        align_all(&mut work, n / 2, watch, 0, total)?;
        &work
    } else {
        imgs
    };
    tick(watch, total - 1, total)?;
    let (w, h) = (src[0].w, src[0].h);
    let mut out = vec![[0.0f32; 4]; w * h];
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    par_chunks(&mut out, w, |first, chunk| {
        if watch.is_cancelled() {
            cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let mut samples = vec![[0.0f32; 4]; n];
        let mut keep = Vec::with_capacity(n);
        for (j, px) in chunk.iter_mut().enumerate() {
            let i = first + j;
            for (s, im) in samples.iter_mut().zip(src) {
                *s = im.px[i];
            }
            *px = match opts.mode {
                StackMode::Group(m) => m.combine(&samples),
                StackMode::SigmaClip { kappa, iterations } => {
                    sigma_clip(&samples, kappa, iterations, &mut keep)
                }
            };
        }
    });
    if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(super::MergeError::Cancelled);
    }
    tick(watch, total, total)?;
    Ok(Img { w, h, px: out })
}

#[cfg(test)]
mod tests {
    use super::super::MergeError;
    use super::super::testpics::*;
    use super::*;

    fn noisy(base: &Img, k: u64, amp: f32) -> Img {
        let mut im = base.clone();
        for (i, p) in im.px.iter_mut().enumerate() {
            let h = ((i as u64).wrapping_mul(2654435761).wrapping_add(k * 40503) % 1000) as f32
                / 1000.0
                - 0.5;
            for c in 0..3 {
                p[c] = (p[c] + h * amp).clamp(0.0, 1.0);
            }
        }
        im
    }

    #[test]
    fn a_sigma_clipped_mean_drops_a_passer_by_and_keeps_the_noise_reduction() {
        let base = scene(64, 48, 2);
        let mut frames: Vec<Img> = (0..7).map(|k| noisy(&base, k, 0.06)).collect();
        // A bright blob in one frame only.
        for y in 10..20 {
            for x in 10..20 {
                frames[3].px[y * 64 + x] = [1.0, 0.0, 0.0, 1.0];
            }
        }
        let opts = StackOptions::default();
        let out = stack(&frames, &opts, &Watch::new()).unwrap();
        let mean = stack(
            &frames,
            &StackOptions {
                mode: StackMode::Group(GroupMode::Mean),
                align: false,
            },
            &Watch::new(),
        )
        .unwrap();
        let err = |a: &Img, x0: usize, x1: usize| {
            let mut s = 0.0;
            let mut n = 0.0;
            for y in 0..48 {
                for x in x0..x1 {
                    s += (a.px[y * 64 + x][0] - base.px[y * 64 + x][0]).abs();
                    n += 1.0;
                }
            }
            s / n
        };
        // Away from the blob: clipped mean is about as good as the plain mean.
        assert!(err(&out, 30, 64) < 0.03, "{}", err(&out, 30, 64));
        // On the blob: the plain mean is pulled towards red, the clipped mean is not.
        let blob = |a: &Img| (a.px[15 * 64 + 15][0] - base.px[15 * 64 + 15][0]).abs();
        assert!(
            blob(&mean) > 0.05 && blob(&out) < 0.03,
            "{} {}",
            blob(&mean),
            blob(&out)
        );
    }

    #[test]
    fn the_group_statistics_equal_the_live_group_code() {
        let a = scene(16, 16, 1);
        let b = scene(16, 16, 2);
        let c = scene(16, 16, 3);
        for mode in [
            GroupMode::Median,
            GroupMode::Maximum,
            GroupMode::Minimum,
            GroupMode::Range,
        ] {
            let out = stack(
                &[a.clone(), b.clone(), c.clone()],
                &StackOptions {
                    mode: StackMode::Group(mode),
                    align: false,
                },
                &Watch::new(),
            )
            .unwrap();
            for i in 0..256 {
                let want = mode.combine(&[a.px[i], b.px[i], c.px[i]]);
                assert_eq!(out.px[i], want, "{mode:?} {i}");
            }
        }
    }

    #[test]
    fn stacking_with_alignment_undoes_a_shift_between_frames() {
        let base = scene(200, 150, 4);
        let frames = vec![shifted(&base, 6, -3), base.clone(), shifted(&base, -4, 5)];
        let out = stack(
            &frames,
            &StackOptions {
                mode: StackMode::Group(GroupMode::Median),
                align: true,
            },
            &Watch::new(),
        )
        .unwrap();
        // Inside the area every frame covers, the median is the middle frame.
        let mut worst = 0.0f32;
        for y in 20..130 {
            for x in 20..180 {
                let i = y * 200 + x;
                worst = worst.max((out.px[i][0] - base.px[i][0]).abs());
            }
        }
        assert!(worst < 0.05, "{worst}");
    }

    #[test]
    fn hostile_inputs_are_refused() {
        let a = scene(8, 8, 1);
        let w = Watch::new();
        assert!(stack(std::slice::from_ref(&a), &StackOptions::default(), &w).is_err());
        assert!(stack(&[a.clone(), scene(9, 8, 1)], &StackOptions::default(), &w).is_err());
        let many = vec![a.clone(); 40];
        assert!(stack(&many, &StackOptions::default(), &w).is_err());
        assert!(
            stack(
                &[a.clone(), a.clone()],
                &StackOptions {
                    mode: StackMode::Group(GroupMode::Normal),
                    align: false
                },
                &w
            )
            .is_err()
        );
        let bad = Img {
            w: 4,
            h: 4,
            px: vec![[0.0; 4]; 3],
        };
        assert!(stack(&[bad.clone(), bad], &StackOptions::default(), &w).is_err());
        let stop = Watch::new();
        stop.cancel();
        assert_eq!(
            stack(&[a.clone(), a], &StackOptions::default(), &stop).unwrap_err(),
            MergeError::Cancelled
        );
        assert_eq!(
            StackMode::from_code("sigma_clip"),
            Some(StackMode::DEFAULT_SIGMA)
        );
        assert_eq!(StackMode::from_code("normal"), None);
    }
}
