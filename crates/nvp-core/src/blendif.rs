//! "Blend if": where a layer shows depending on how bright it is itself and how bright what
//! lies below it is. Each range has four numbers on a 0..=255 scale of displayed brightness:
//! the layer fades in between the first two (dark end) and out between the last two (light end).

/// Blend ranges of one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendIf {
    /// For the layer's own brightness: [dark start, dark full, light full, light end].
    pub this: [f32; 4],
    /// The same for what is below the layer.
    pub under: [f32; 4],
}

/// Everything shows.
pub const OPEN_RANGE: [f32; 4] = [0.0, 0.0, 255.0, 255.0];

impl Default for BlendIf {
    fn default() -> Self {
        Self {
            this: OPEN_RANGE,
            under: OPEN_RANGE,
        }
    }
}

fn clean_range(r: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0; 4];
    let mut floor = 0.0f32;
    for i in 0..4 {
        let v = if r[i].is_finite() {
            r[i]
        } else {
            OPEN_RANGE[i]
        };
        out[i] = v.clamp(floor, 255.0);
        floor = out[i];
    }
    out
}

/// How much of a pixel of displayed brightness `lum` (0..=255) a range lets through.
pub fn range_weight(r: &[f32; 4], lum: f32) -> f32 {
    let up = if r[1] <= r[0] {
        f32::from(lum >= r[0])
    } else {
        ((lum - r[0]) / (r[1] - r[0])).clamp(0.0, 1.0)
    };
    let down = if r[3] <= r[2] {
        f32::from(lum <= r[2])
    } else {
        ((r[3] - lum) / (r[3] - r[2])).clamp(0.0, 1.0)
    };
    up * down
}

/// The brightness the ranges look at: Rec. 709 weights on displayed (sRGB-encoded) values,
/// 0..=255, from a linear colour.
pub fn brightness(linear: [f32; 3]) -> f32 {
    let e = linear.map(|c| crate::pixels::srgb_encode(c.clamp(0.0, 1.0)));
    255.0 * (0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2])
}

/// `brightness` of a colour that is already sRGB-encoded.
pub fn brightness_encoded(e: [f32; 3]) -> f32 {
    let e = e.map(|c| c.clamp(0.0, 1.0));
    255.0 * (0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2])
}

impl BlendIf {
    pub fn cleaned(self) -> Self {
        Self {
            this: clean_range(self.this),
            under: clean_range(self.under),
        }
    }

    pub fn is_open(&self) -> bool {
        self.this == OPEN_RANGE && self.under == OPEN_RANGE
    }

    /// The factor for the layer's alpha, from the layer's own (linear) colour and the backdrop's.
    pub fn weight(&self, own: [f32; 3], below: [f32; 3]) -> f32 {
        range_weight(&self.this, brightness(own)) * range_weight(&self.under, brightness(below))
    }

    /// `weight` for colours given as sRGB-encoded values (an sRGB-blended document, see
    /// `BlendSpace`).
    pub fn weight_encoded(&self, own: [f32; 3], below: [f32; 3]) -> f32 {
        range_weight(&self.this, brightness_encoded(own))
            * range_weight(&self.under, brightness_encoded(below))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_range_lets_everything_through_and_ramps_are_linear() {
        for l in [0.0, 1.0, 128.0, 255.0] {
            assert_eq!(range_weight(&OPEN_RANGE, l), 1.0);
        }
        let r = [50.0, 100.0, 150.0, 200.0];
        assert_eq!(range_weight(&r, 25.0), 0.0);
        assert!((range_weight(&r, 75.0) - 0.5).abs() < 1e-6);
        assert_eq!(range_weight(&r, 125.0), 1.0);
        assert!((range_weight(&r, 175.0) - 0.5).abs() < 1e-6);
        assert_eq!(range_weight(&r, 220.0), 0.0);
        // Hard edges.
        let hard = [100.0, 100.0, 200.0, 200.0];
        assert_eq!(range_weight(&hard, 99.0), 0.0);
        assert_eq!(range_weight(&hard, 100.0), 1.0);
        assert_eq!(range_weight(&hard, 200.0), 1.0);
        assert_eq!(range_weight(&hard, 201.0), 0.0);
    }

    #[test]
    fn hostile_numbers_are_put_in_order() {
        let b = BlendIf {
            this: [f32::NAN, 400.0, 10.0, -5.0],
            under: [200.0, 100.0, 50.0, 300.0],
        }
        .cleaned();
        for r in [b.this, b.under] {
            assert!(r.windows(2).all(|w| w[0] <= w[1]));
            assert!(r.iter().all(|v| (0.0..=255.0).contains(v)));
        }
        assert!(BlendIf::default().is_open());
        assert!(!b.is_open());
    }

    #[test]
    fn brightness_follows_the_displayed_value() {
        assert_eq!(brightness([0.0; 3]), 0.0);
        assert!((brightness([1.0; 3]) - 255.0).abs() < 1e-3);
        let mid = crate::pixels::srgb_decode(0.5);
        assert!((brightness([mid; 3]) - 127.5).abs() < 0.01);
    }
}
