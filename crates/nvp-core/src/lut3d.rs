//! A 3D colour look-up table (the `.cube` kind used for film looks and grading): a cube of
//! `size` x `size` x `size` output colours, sampled with trilinear interpolation. This is the
//! data and the maths; reading `.cube` text is in `nvp-io::cube`, the adjustment layer that uses
//! it is `Adjustment::Lut3D`, and the GPU version of the sampling is in `adjust.wgsl`.

/// Largest cube side we accept (65 is the largest size in common use).
pub const MAX_LUT_SIZE: usize = 65;

#[derive(Clone, Debug, PartialEq)]
pub struct Lut3d {
    /// A name for lists; not used for anything else.
    pub title: String,
    /// Entries per side, 2..=`MAX_LUT_SIZE`.
    pub size: usize,
    /// The input values that map to the first and last entry on every axis (usually 0 and 1).
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    /// `size^3` colours of three numbers, the red index varying fastest, then green, then blue
    /// (the order of `.cube` files).
    pub data: Vec<f32>,
}

impl Lut3d {
    /// A cube that returns its input.
    pub fn identity(size: usize) -> Self {
        let size = size.clamp(2, MAX_LUT_SIZE);
        let mut data = Vec::with_capacity(size * size * size * 3);
        let step = 1.0 / (size - 1) as f32;
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    data.extend([r as f32 * step, g as f32 * step, b as f32 * step]);
                }
            }
        }
        Self {
            title: String::new(),
            size,
            domain_min: [0.0; 3],
            domain_max: [1.0; 3],
            data,
        }
    }

    /// Checks and cleans the parts: the size, the data length and the domain must fit and every
    /// number must be finite (output values are brought into 0..=1). `None` otherwise.
    pub fn new(
        title: &str,
        size: usize,
        domain_min: [f32; 3],
        domain_max: [f32; 3],
        data: Vec<f32>,
    ) -> Option<Self> {
        if !(2..=MAX_LUT_SIZE).contains(&size) || data.len() != size * size * size * 3 {
            return None;
        }
        let domain_ok = (0..3).all(|i| {
            domain_min[i].is_finite()
                && domain_max[i].is_finite()
                && domain_min[i] < domain_max[i]
                && domain_min[i].abs() < 1e4
                && domain_max[i].abs() < 1e4
        });
        if !domain_ok || data.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let title: String = title
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        Some(Self {
            title,
            size,
            domain_min,
            domain_max,
            data: data.into_iter().map(|v| v.clamp(0.0, 1.0)).collect(),
        })
    }

    /// The cube's colour for an input colour (any numbers; clamped to the domain), by trilinear
    /// interpolation: along red, then green, then blue.
    pub fn sample(&self, e: [f32; 3]) -> [f32; 3] {
        let n = self.size;
        let top = (n - 1) as f32;
        let mut i0 = [0usize; 3];
        let mut i1 = [0usize; 3];
        let mut f = [0.0f32; 3];
        for c in 0..3 {
            let t = ((e[c] - self.domain_min[c]) / (self.domain_max[c] - self.domain_min[c]))
                .clamp(0.0, 1.0)
                * top;
            let lo = t.floor().min(top);
            i0[c] = lo as usize;
            i1[c] = (i0[c] + 1).min(n - 1);
            f[c] = t - lo;
        }
        let at = |r: usize, g: usize, b: usize| {
            let i = (r + n * (g + n * b)) * 3;
            [self.data[i], self.data[i + 1], self.data[i + 2]]
        };
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
            std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
        };
        let layer = |b: usize| {
            let r0 = mix(at(i0[0], i0[1], b), at(i1[0], i0[1], b), f[0]);
            let r1 = mix(at(i0[0], i1[1], b), at(i1[0], i1[1], b), f[0]);
            mix(r0, r1, f[1])
        };
        mix(layer(i0[2]), layer(i1[2]), f[2])
    }

    /// The cube as RGBA texels (alpha 1) in the same order, for the GPU.
    pub fn texels(&self) -> Vec<[f32; 4]> {
        self.data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2], 1.0])
            .collect()
    }

    /// Whether every entry equals its position (the cube changes nothing).
    pub fn is_identity(&self) -> bool {
        self.domain_min == [0.0; 3]
            && self.domain_max == [1.0; 3]
            && self
                .data
                .iter()
                .zip(&Lut3d::identity(self.size).data)
                .all(|(a, b)| (a - b).abs() < 1e-6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_returns_its_input_at_any_size() {
        for size in [2, 3, 17, 33] {
            let lut = Lut3d::identity(size);
            assert!(lut.is_identity());
            for c in [
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
                [0.2, 0.55, 0.9],
                [0.31, 0.07, 0.66],
            ] {
                let o = lut.sample(c);
                for k in 0..3 {
                    assert!((o[k] - c[k]).abs() < 1e-5, "{size} {c:?} {o:?}");
                }
            }
        }
    }

    #[test]
    fn a_swap_cube_swaps_red_and_blue_and_interpolates_between_entries() {
        let n = 5;
        let mut lut = Lut3d::identity(n);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let i = (r + n * (g + n * b)) * 3;
                    lut.data.swap(i, i + 2);
                }
            }
        }
        let o = lut.sample([0.1, 0.5, 0.8]);
        assert!(
            (o[0] - 0.8).abs() < 1e-5 && (o[1] - 0.5).abs() < 1e-5 && (o[2] - 0.1).abs() < 1e-5
        );
        // Inputs outside the domain are clamped; a smaller domain stretches.
        let mut wide = lut.clone();
        wide.domain_max = [2.0; 3];
        let o = wide.sample([5.0, 5.0, 5.0]);
        assert!((o[0] - 1.0).abs() < 1e-5);
        let o = wide.sample([1.0, 0.0, 0.0]);
        assert!((o[2] - 0.5).abs() < 1e-5, "{o:?}");
    }

    #[test]
    fn new_refuses_bad_data() {
        let ok = Lut3d::identity(2);
        assert!(Lut3d::new("t", 2, [0.0; 3], [1.0; 3], ok.data.clone()).is_some());
        assert!(Lut3d::new("t", 1, [0.0; 3], [1.0; 3], vec![0.0; 3]).is_none());
        assert!(Lut3d::new("t", 66, [0.0; 3], [1.0; 3], vec![]).is_none());
        assert!(Lut3d::new("t", 2, [0.0; 3], [1.0; 3], vec![0.0; 23]).is_none());
        assert!(Lut3d::new("t", 2, [1.0; 3], [1.0; 3], ok.data.clone()).is_none());
        let mut nan = ok.data.clone();
        nan[4] = f32::NAN;
        assert!(Lut3d::new("t", 2, [0.0; 3], [1.0; 3], nan).is_none());
        let mut big = ok.data;
        big[0] = 7.0;
        let l = Lut3d::new("t\n", 2, [0.0; 3], [1.0; 3], big).unwrap();
        assert_eq!(l.data[0], 1.0);
        assert_eq!(l.title, "t");
    }
}
