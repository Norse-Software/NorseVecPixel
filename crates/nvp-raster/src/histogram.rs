//! Histogram of a composited picture, on the values people see (sRGB-encoded 8-bit codes).

/// Number of bins: one per 8-bit code.
pub const BINS: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    /// Red, green, blue and luminosity, each `BINS` long. A pixel counts as much as it is opaque.
    pub bins: [[f32; BINS]; 4],
    /// Total weight (the number of fully opaque pixels).
    pub weight: f32,
}

pub const RED: usize = 0;
pub const GREEN: usize = 1;
pub const BLUE: usize = 2;
pub const LUMA: usize = 3;

fn code(linear: f32) -> usize {
    let v = nvp_color::linear_to_srgb(linear.clamp(0.0, 1.0));
    ((v * 255.0).round() as usize).min(BINS - 1)
}

impl Histogram {
    /// Builds the histogram of linear straight-alpha pixels (what the compositor produces).
    pub fn of(pixels: &[[f32; 4]]) -> Self {
        let mut h = Histogram {
            bins: [[0.0; BINS]; 4],
            weight: 0.0,
        };
        for p in pixels {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.0 || !a.is_finite() {
                continue;
            }
            h.weight += a;
            for (bins, v) in h.bins.iter_mut().zip(&p[..3]) {
                bins[code(*v)] += a;
            }
            // Luminosity of the displayed colour, as the Threshold adjustment defines it.
            let e = [p[0], p[1], p[2]].map(|v| nvp_color::linear_to_srgb(v.clamp(0.0, 1.0)));
            let luma = 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2];
            h.bins[LUMA][((luma * 255.0).round() as usize).min(BINS - 1)] += a;
        }
        h
    }

    /// Mean code (0..=255) of a channel, or 0 for an empty picture.
    pub fn mean(&self, channel: usize) -> f32 {
        if self.weight <= 0.0 {
            return 0.0;
        }
        let sum: f32 = self.bins[channel]
            .iter()
            .enumerate()
            .map(|(i, n)| i as f32 * n)
            .sum();
        sum / self.weight
    }

    /// Share (0..=1) of the channel that sits in the lowest `codes` codes.
    pub fn share_below(&self, channel: usize, codes: usize) -> f32 {
        if self.weight <= 0.0 {
            return 0.0;
        }
        self.bins[channel][..codes.min(BINS)].iter().sum::<f32>() / self.weight
    }

    /// Share (0..=1) of the channel that sits in the highest `codes` codes.
    pub fn share_above(&self, channel: usize, codes: usize) -> f32 {
        if self.weight <= 0.0 {
            return 0.0;
        }
        self.bins[channel][BINS - codes.min(BINS)..]
            .iter()
            .sum::<f32>()
            / self.weight
    }

    /// The largest bin of the channel (for scaling the plot).
    pub fn peak(&self, channel: usize) -> f32 {
        self.bins[channel].iter().copied().fold(0.0, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_color::rgba8_to_linear;

    fn px(rgba: [u8; 4]) -> [f32; 4] {
        rgba8_to_linear(rgba)
    }

    #[test]
    fn counts_each_channel_at_its_displayed_code() {
        let h = Histogram::of(&[px([10, 128, 250, 255]), px([10, 0, 250, 255])]);
        assert_eq!(h.weight, 2.0);
        assert_eq!(h.bins[RED][10], 2.0);
        assert_eq!(h.bins[GREEN][128], 1.0);
        assert_eq!(h.bins[GREEN][0], 1.0);
        assert_eq!(h.bins[BLUE][250], 2.0);
        assert_eq!(h.bins[LUMA].iter().sum::<f32>(), 2.0);
    }

    #[test]
    fn transparent_pixels_do_not_count_and_partial_ones_count_partly() {
        let h = Histogram::of(&[
            [0.5, 0.5, 0.5, 0.0],
            [1.0, 1.0, 1.0, 0.25],
            [f32::NAN, 0.0, 0.0, f32::NAN],
        ]);
        assert_eq!(h.weight, 0.25);
        assert_eq!(h.bins[RED][255], 0.25);
    }

    #[test]
    fn grey_has_equal_luminosity_and_channel_codes() {
        let h = Histogram::of(&[px([77, 77, 77, 255])]);
        assert_eq!(h.bins[LUMA][77], 1.0);
        assert_eq!(h.mean(RED), 77.0);
    }

    #[test]
    fn clipping_shares() {
        let h = Histogram::of(&[
            px([0, 0, 0, 255]),
            px([255, 255, 255, 255]),
            px([255, 255, 255, 255]),
            px([100, 100, 100, 255]),
        ]);
        assert_eq!(h.share_below(LUMA, 1), 0.25);
        assert_eq!(h.share_above(LUMA, 1), 0.5);
        assert_eq!(Histogram::of(&[]).share_above(LUMA, 1), 0.0);
        assert_eq!(Histogram::of(&[]).mean(RED), 0.0);
    }
}
