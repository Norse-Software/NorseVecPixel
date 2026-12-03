//! The ways a picture can be resampled when it is resized or a transform is baked in.
//!
//! The kernels are the textbook ones (Catmull-Rom cubic, Lanczos with three lobes); the
//! resampling itself lives in `nvp-raster`.

/// A resampling filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resampler {
    /// Box average when shrinking, bilinear when enlarging.
    #[default]
    Auto,
    Nearest,
    Bilinear,
    /// Catmull-Rom cubic: sharper than bilinear, mild overshoot.
    Bicubic,
    /// Lanczos with three lobes: the sharpest, some ringing.
    Lanczos,
}

impl Resampler {
    pub const ALL: [Resampler; 5] = [
        Resampler::Auto,
        Resampler::Nearest,
        Resampler::Bilinear,
        Resampler::Bicubic,
        Resampler::Lanczos,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Resampler::Auto => "Automatic",
            Resampler::Nearest => "Nearest neighbour",
            Resampler::Bilinear => "Bilinear",
            Resampler::Bicubic => "Bicubic",
            Resampler::Lanczos => "Lanczos",
        }
    }

    /// The name used in files.
    pub fn code(self) -> &'static str {
        match self {
            Resampler::Auto => "auto",
            Resampler::Nearest => "nearest",
            Resampler::Bilinear => "bilinear",
            Resampler::Bicubic => "bicubic",
            Resampler::Lanczos => "lanczos",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.code() == code)
    }

    /// How far (in source pixels, at scale 1) the kernel reaches to each side.
    pub fn support(self) -> f32 {
        match self {
            Resampler::Auto | Resampler::Bilinear => 1.0,
            Resampler::Nearest => 0.5,
            Resampler::Bicubic => 2.0,
            Resampler::Lanczos => 3.0,
        }
    }

    /// The kernel's weight at distance `x` from the sample point.
    pub fn weight(self, x: f32) -> f32 {
        let x = x.abs();
        match self {
            Resampler::Nearest => {
                if x < 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Resampler::Auto | Resampler::Bilinear => (1.0 - x).max(0.0),
            Resampler::Bicubic => {
                // Catmull-Rom: a = -0.5.
                if x < 1.0 {
                    1.5 * x * x * x - 2.5 * x * x + 1.0
                } else if x < 2.0 {
                    -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
                } else {
                    0.0
                }
            }
            Resampler::Lanczos => {
                if x < 1e-6 {
                    1.0
                } else if x < 3.0 {
                    let px = std::f32::consts::PI * x;
                    3.0 * px.sin() * (px / 3.0).sin() / (px * px)
                } else {
                    0.0
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kernel_is_one_at_the_centre_and_zero_at_whole_steps() {
        for r in Resampler::ALL {
            assert!((r.weight(0.0) - 1.0).abs() < 1e-6, "{r:?}");
            if r != Resampler::Nearest {
                for k in 1..4 {
                    assert!(r.weight(k as f32).abs() < 1e-5, "{r:?} at {k}");
                }
            }
        }
    }

    #[test]
    fn the_kernels_nearly_add_up_to_one_and_taps_are_normalised_later() {
        for r in [Resampler::Bilinear, Resampler::Bicubic, Resampler::Lanczos] {
            for i in 0..20 {
                let f = i as f32 / 20.0;
                let sum: f32 = (-3..=3).map(|k| r.weight(f - k as f32)).sum();
                assert!((sum - 1.0).abs() < 1e-2, "{r:?} at {f}: {sum}");
            }
        }
    }

    #[test]
    fn codes_round_trip() {
        for r in Resampler::ALL {
            assert_eq!(Resampler::from_code(r.code()), Some(r));
        }
        assert_eq!(Resampler::from_code("sinc"), None);
    }
}
