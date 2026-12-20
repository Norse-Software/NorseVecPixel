//! The named ease library: a list of eases people pick by name (common curve families in,
//! out and in-out, overshoots, springs and bounces), and how one is put on a segment between
//! two keys.
//!
//! A Bezier ease is given as the two handles of a cubic curve from (0, 0) to (1, 1) in time
//! share and progress (the CSS form). The key model stores eases as a speed and an influence
//! on each side of a key (`curve::Ease`), so putting one on a segment turns the handles into
//! those: influence = the handle's time share, speed = its slope times distance / duration.
//! The numbers of the curve families are the usual cubic fits of the polynomial and circular
//! eases; spring, bounce and overshoot shapes are formulas (`curve::EaseShape`).

use super::curve::{Ease, EaseDir, EaseShape, Interp, Key};
use super::time::FLICKS;

/// What a library ease does to a segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EaseKind {
    Linear,
    Hold,
    /// Handles (x1, y1), (x2, y2) of a cubic from (0, 0) to (1, 1).
    Bezier([f64; 4]),
    Shape(EaseShape),
}

/// One ease of the library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EasePreset {
    pub id: &'static str,
    pub label: &'static str,
    /// For grouping in menus.
    pub family: &'static str,
    pub kind: EaseKind,
}

const fn b(id: &'static str, label: &'static str, family: &'static str, h: [f64; 4]) -> EasePreset {
    EasePreset {
        id,
        label,
        family,
        kind: EaseKind::Bezier(h),
    }
}

const fn sh(
    id: &'static str,
    label: &'static str,
    family: &'static str,
    s: EaseShape,
) -> EasePreset {
    EasePreset {
        id,
        label,
        family,
        kind: EaseKind::Shape(s),
    }
}

/// Every ease of the library, in menu order.
pub const EASE_LIBRARY: &[EasePreset] = &[
    EasePreset {
        id: "linear",
        label: "Linear",
        family: "Basic",
        kind: EaseKind::Linear,
    },
    EasePreset {
        id: "hold",
        label: "Hold",
        family: "Basic",
        kind: EaseKind::Hold,
    },
    b(
        "easy_ease",
        "Easy Ease",
        "Basic",
        [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0],
    ),
    b("ease_in", "Ease In", "Basic", [0.42, 0.0, 1.0, 1.0]),
    b("ease_out", "Ease Out", "Basic", [0.0, 0.0, 0.58, 1.0]),
    b(
        "ease_in_out",
        "Ease In Out",
        "Basic",
        [0.42, 0.0, 0.58, 1.0],
    ),
    b("sine_in", "Sine In", "Sine", [0.12, 0.0, 0.39, 0.0]),
    b("sine_out", "Sine Out", "Sine", [0.61, 1.0, 0.88, 1.0]),
    b("sine_in_out", "Sine In Out", "Sine", [0.37, 0.0, 0.63, 1.0]),
    b("quad_in", "Quad In", "Quad", [0.11, 0.0, 0.5, 0.0]),
    b("quad_out", "Quad Out", "Quad", [0.5, 1.0, 0.89, 1.0]),
    b("quad_in_out", "Quad In Out", "Quad", [0.45, 0.0, 0.55, 1.0]),
    b("cubic_in", "Cubic In", "Cubic", [0.32, 0.0, 0.67, 0.0]),
    b("cubic_out", "Cubic Out", "Cubic", [0.33, 1.0, 0.68, 1.0]),
    b(
        "cubic_in_out",
        "Cubic In Out",
        "Cubic",
        [0.65, 0.0, 0.35, 1.0],
    ),
    b("quart_in", "Quart In", "Quart", [0.5, 0.0, 0.75, 0.0]),
    b("quart_out", "Quart Out", "Quart", [0.25, 1.0, 0.5, 1.0]),
    b(
        "quart_in_out",
        "Quart In Out",
        "Quart",
        [0.76, 0.0, 0.24, 1.0],
    ),
    b("expo_in", "Expo In", "Expo", [0.7, 0.0, 0.84, 0.0]),
    b("expo_out", "Expo Out", "Expo", [0.16, 1.0, 0.3, 1.0]),
    b("expo_in_out", "Expo In Out", "Expo", [0.87, 0.0, 0.13, 1.0]),
    b("circ_in", "Circular In", "Circular", [0.55, 0.0, 1.0, 0.45]),
    b(
        "circ_out",
        "Circular Out",
        "Circular",
        [0.0, 0.55, 0.45, 1.0],
    ),
    b(
        "circ_in_out",
        "Circular In Out",
        "Circular",
        [0.85, 0.0, 0.15, 1.0],
    ),
    b(
        "anticipate",
        "Anticipate",
        "Overshoot",
        [0.36, 0.0, 0.66, -0.56],
    ),
    b(
        "overshoot",
        "Overshoot",
        "Overshoot",
        [0.34, 1.56, 0.64, 1.0],
    ),
    b(
        "anticipate_overshoot",
        "Anticipate and Overshoot",
        "Overshoot",
        [0.68, -0.6, 0.32, 1.6],
    ),
    sh(
        "back_out",
        "Back Out",
        "Overshoot",
        EaseShape::Back {
            amount: 1.70158,
            dir: EaseDir::Out,
        },
    ),
    sh(
        "back_in",
        "Back In",
        "Overshoot",
        EaseShape::Back {
            amount: 1.70158,
            dir: EaseDir::In,
        },
    ),
    sh(
        "spring",
        "Spring",
        "Spring",
        EaseShape::Spring {
            frequency: 2.0,
            damping: 0.35,
            dir: EaseDir::Out,
        },
    ),
    sh(
        "spring_soft",
        "Soft Spring",
        "Spring",
        EaseShape::Spring {
            frequency: 1.2,
            damping: 0.6,
            dir: EaseDir::Out,
        },
    ),
    sh(
        "elastic",
        "Elastic",
        "Spring",
        EaseShape::Spring {
            frequency: 3.5,
            damping: 0.15,
            dir: EaseDir::Out,
        },
    ),
    sh(
        "bounce_out",
        "Bounce Out",
        "Bounce",
        EaseShape::Bounce {
            bounces: 3.0,
            restitution: 0.5,
            dir: EaseDir::Out,
        },
    ),
    sh(
        "bounce_in",
        "Bounce In",
        "Bounce",
        EaseShape::Bounce {
            bounces: 3.0,
            restitution: 0.5,
            dir: EaseDir::In,
        },
    ),
    sh(
        "bounce_in_out",
        "Bounce In Out",
        "Bounce",
        EaseShape::Bounce {
            bounces: 2.0,
            restitution: 0.5,
            dir: EaseDir::InOut,
        },
    ),
];

/// The library ease with id `id` (case is ignored).
pub fn ease_preset(id: &str) -> Option<&'static EasePreset> {
    let id = id.trim().to_ascii_lowercase();
    EASE_LIBRARY.iter().find(|p| p.id == id)
}

/// The ids of the library (for the agent API's enum).
pub const EASE_IDS: [&str; EASE_LIBRARY.len()] = {
    let mut out = [""; EASE_LIBRARY.len()];
    let mut i = 0;
    while i < EASE_LIBRARY.len() {
        out[i] = EASE_LIBRARY[i].id;
        i += 1;
    }
    out
};

/// Distance between two keys of `dims` numbers (straight).
fn span(a: &Key, b: &Key, dims: usize) -> f64 {
    (0..dims.min(4))
        .map(|i| (b.v[i] - a.v[i]).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// Puts `preset` on the segment from key `i` to key `i + 1` of `keys` (the leaving side of key
/// i and the arriving side of key i + 1). Nothing happens for the last key.
pub fn apply_to_segment(keys: &mut [Key], i: usize, dims: usize, preset: &EasePreset) {
    if i + 1 >= keys.len() {
        return;
    }
    let (a, b) = (keys[i], keys[i + 1]);
    let dt = (b.t.0 - a.t.0) as f64 / FLICKS as f64;
    let dist = span(&a, &b, dims);
    match preset.kind {
        EaseKind::Linear => {
            keys[i].out = Interp::Linear;
            keys[i].shape = EaseShape::None;
            keys[i].steps = 0;
            keys[i + 1].inn = Interp::Linear;
        }
        EaseKind::Hold => {
            keys[i].out = Interp::Hold;
            keys[i].shape = EaseShape::None;
            keys[i].steps = 0;
        }
        EaseKind::Shape(s) => {
            if keys[i].out == Interp::Hold {
                keys[i].out = Interp::Linear;
            }
            keys[i].shape = s.cleaned();
            keys[i].steps = 0;
        }
        EaseKind::Bezier([x1, y1, x2, y2]) => {
            let speed = |slope: f64| {
                if dt > 0.0 && dist > 1e-12 {
                    slope * dist / dt
                } else {
                    0.0
                }
            };
            let in1 = x1.clamp(0.01, 1.0);
            let in2 = (1.0 - x2).clamp(0.01, 1.0);
            keys[i].out = Interp::Bezier;
            keys[i].shape = EaseShape::None;
            keys[i].steps = 0;
            keys[i].ease_out = Ease {
                speed: speed(y1 / in1),
                influence: in1,
            }
            .cleaned();
            keys[i + 1].inn = Interp::Bezier;
            keys[i + 1].ease_in = Ease {
                speed: speed((1.0 - y2) / in2),
                influence: in2,
            }
            .cleaned();
        }
    }
}

/// Puts `preset` on every segment that starts or ends at a chosen key (`chosen[i]`).
pub fn apply_around(keys: &mut [Key], chosen: &[bool], dims: usize, preset: &EasePreset) {
    for i in 0..keys.len().saturating_sub(1) {
        let around =
            chosen.get(i).copied().unwrap_or(false) || chosen.get(i + 1).copied().unwrap_or(false);
        if around {
            apply_to_segment(keys, i, dims, preset);
        }
    }
}
