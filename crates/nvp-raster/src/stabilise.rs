//! Stroke stabiliser: smooths the path a brush follows so shaky hands draw clean lines.
//!
//! Two methods, both pure functions of the sequence of pointer samples (never of time or of how
//! the samples were grouped into frames), so a stroke replays identically and what is painted
//! live is exactly what is committed:
//!
//! * **Rope** ("lazy string"): the brush hangs on a string of a fixed length behind the pointer
//!   and only moves when the string is pulled tight; it then moves straight towards the pointer
//!   until the string is exactly its length again. Small wobbles inside the string's reach do
//!   nothing.
//! * **Smooth**: an exponential moving average; every sample pulls the brush a fixed fraction of
//!   the way towards the pointer.
//!
//! When the button is released the brush catches up with the last pointer position
//! (`Stabilise::finish`), so the stroke ends where the pointer did.

/// Which smoothing a stroke uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StabMode {
    #[default]
    Off,
    Rope,
    Smooth,
}

impl StabMode {
    pub const ALL: [StabMode; 3] = [StabMode::Off, StabMode::Rope, StabMode::Smooth];

    pub fn label(self) -> &'static str {
        match self {
            StabMode::Off => "Off",
            StabMode::Rope => "Rope",
            StabMode::Smooth => "Smooth",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            StabMode::Off => "off",
            StabMode::Rope => "rope",
            StabMode::Smooth => "smooth",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == s)
    }
}

/// Stabiliser settings: a method and a strength 0..=1.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Stabiliser {
    pub mode: StabMode,
    pub strength: f32,
}

/// The longest rope, in the units of `Stabilise::new`'s `scale` (the program passes one screen
/// point in image pixels, so the rope feels the same at every zoom).
pub const MAX_ROPE: f32 = 80.0;

/// Smallest fraction of the way a smoothed brush moves per sample (at full strength).
const MIN_FOLLOW: f32 = 0.04;
/// Catch-up of the smoothed brush on release: at most this many extra steps.
const CATCH_UP_STEPS: u32 = 64;

impl Stabiliser {
    /// Whether it changes anything.
    pub fn active(&self) -> bool {
        self.mode != StabMode::Off && self.strength.is_finite() && self.strength > 0.0
    }

    /// The same with every number in range.
    pub fn sanitized(self) -> Self {
        Self {
            mode: self.mode,
            strength: if self.strength.is_finite() {
                self.strength.clamp(0.0, 1.0)
            } else {
                0.0
            },
        }
    }

    /// Rope length in image pixels for a given scale (image pixels per screen point).
    pub fn rope_length(&self, scale: f32) -> f32 {
        self.sanitized().strength * MAX_ROPE * scale.max(1e-3)
    }

    /// Fraction of the way the smoothed brush follows the pointer per sample.
    pub fn follow(&self) -> f32 {
        1.0 - (1.0 - MIN_FOLLOW) * self.sanitized().strength
    }
}

/// The running state of one stroke's stabiliser.
#[derive(Clone, Debug, Default)]
pub struct Stabilise {
    settings: Stabiliser,
    scale: f32,
    /// Where the brush is.
    brush: Option<(f32, f32)>,
    /// The last pointer position.
    pointer: Option<(f32, f32)>,
}

impl Stabilise {
    /// `scale` = image pixels per screen point (1 when there is no screen, as for agents).
    pub fn new(settings: Stabiliser, scale: f32) -> Self {
        Self {
            settings: settings.sanitized(),
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
            brush: None,
            pointer: None,
        }
    }

    /// Feeds one pointer sample; `out` gets every position the brush moves to (none, one, or
    /// more on release).
    pub fn push(&mut self, x: f32, y: f32, out: &mut Vec<(f32, f32)>) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.pointer = Some((x, y));
        let Some((bx, by)) = self.brush else {
            self.brush = Some((x, y));
            out.push((x, y));
            return;
        };
        if !self.settings.active() {
            self.brush = Some((x, y));
            out.push((x, y));
            return;
        }
        match self.settings.mode {
            StabMode::Rope => {
                let len = self.settings.rope_length(self.scale);
                let (dx, dy) = (x - bx, y - by);
                let d = dx.hypot(dy);
                if d > len {
                    let k = (d - len) / d;
                    let p = (bx + dx * k, by + dy * k);
                    self.brush = Some(p);
                    out.push(p);
                }
            }
            StabMode::Smooth => {
                let f = self.settings.follow();
                let p = (bx + (x - bx) * f, by + (y - by) * f);
                self.brush = Some(p);
                out.push(p);
            }
            StabMode::Off => unreachable!("handled above"),
        }
    }

    /// The button went up: the brush catches up with the last pointer position.
    pub fn finish(&mut self, out: &mut Vec<(f32, f32)>) {
        let (Some(mut b), Some(p)) = (self.brush, self.pointer) else {
            return;
        };
        if b == p {
            return;
        }
        if self.settings.active() && self.settings.mode == StabMode::Smooth {
            // Keep easing in for a few steps so the end is not a straight jump.
            let f = self.settings.follow().max(0.25);
            for _ in 0..CATCH_UP_STEPS {
                b = (b.0 + (p.0 - b.0) * f, b.1 + (p.1 - b.1) * f);
                if (p.0 - b.0).hypot(p.1 - b.1) < 0.25 {
                    break;
                }
                out.push(b);
            }
        }
        out.push(p);
        self.brush = Some(p);
    }

    /// Where the brush is now (for drawing the rope).
    pub fn brush(&self) -> Option<(f32, f32)> {
        self.brush
    }
}

/// The whole stabilised path of a list of samples, release included.
pub fn stabilise_path(settings: Stabiliser, scale: f32, points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut s = Stabilise::new(settings, scale);
    let mut out = Vec::with_capacity(points.len() + 8);
    for &(x, y) in points {
        s.push(x, y, &mut out);
    }
    s.finish(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wobbly(n: usize) -> Vec<(f32, f32)> {
        (0..n)
            .map(|i| {
                let t = i as f32;
                (
                    t * 3.0,
                    50.0 + (t * 1.7).sin() * 4.0 + nvp_core::filter::noise_unit(i as u32, 0, 1, 9),
                )
            })
            .collect()
    }

    fn roughness(p: &[(f32, f32)]) -> f32 {
        p.windows(3)
            .map(|w| {
                let (ax, ay) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
                let (bx, by) = (w[2].0 - w[1].0, w[2].1 - w[1].1);
                (bx - ax).hypot(by - ay)
            })
            .sum::<f32>()
            / p.len().max(1) as f32
    }

    #[test]
    fn off_passes_points_through() {
        let pts = wobbly(30);
        let out = stabilise_path(Stabiliser::default(), 1.0, &pts);
        assert_eq!(out, pts);
        let zero = Stabiliser {
            mode: StabMode::Rope,
            strength: 0.0,
        };
        assert_eq!(stabilise_path(zero, 1.0, &pts), pts);
    }

    #[test]
    fn rope_ignores_wobbles_inside_its_reach_and_ends_at_the_pointer() {
        let s = Stabiliser {
            mode: StabMode::Rope,
            strength: 0.25,
        };
        // Wobbling around one place within 20 px moves nothing.
        let mut st = Stabilise::new(s, 1.0);
        let mut out = Vec::new();
        st.push(100.0, 100.0, &mut out);
        for i in 0..20 {
            let a = i as f32;
            st.push(100.0 + a.sin() * 8.0, 100.0 + a.cos() * 8.0, &mut out);
        }
        assert_eq!(out, vec![(100.0, 100.0)], "the string stays slack");
        // A long pull moves the brush to exactly one rope length behind.
        st.push(200.0, 100.0, &mut out);
        let b = st.brush().unwrap();
        assert!((200.0 - b.0 - s.rope_length(1.0)).abs() < 1e-3, "{b:?}");
        // Release catches up.
        st.finish(&mut out);
        assert_eq!(*out.last().unwrap(), (200.0, 100.0));
    }

    #[test]
    fn smoothing_makes_the_path_calmer_and_still_reaches_the_end() {
        let pts = wobbly(200);
        for mode in [StabMode::Rope, StabMode::Smooth] {
            let s = Stabiliser {
                mode,
                strength: 0.6,
            };
            let out = stabilise_path(s, 0.2, &pts);
            assert!(
                roughness(&out) < roughness(&pts) * 0.7,
                "{mode:?}: {} vs {}",
                roughness(&out),
                roughness(&pts)
            );
            assert_eq!(out.last(), pts.last(), "{mode:?} catches up");
            assert!(out.iter().all(|p| p.0.is_finite() && p.1.is_finite()));
        }
    }

    #[test]
    fn results_do_not_depend_on_how_samples_arrive_and_replay_identically() {
        let pts = wobbly(120);
        let s = Stabiliser {
            mode: StabMode::Smooth,
            strength: 0.8,
        };
        let whole = stabilise_path(s, 1.0, &pts);
        // Fed in uneven chunks (as frames would group them).
        let mut st = Stabilise::new(s, 1.0);
        let mut out = Vec::new();
        for chunk in pts.chunks(7) {
            for &(x, y) in chunk {
                st.push(x, y, &mut out);
            }
        }
        st.finish(&mut out);
        assert_eq!(out, whole);
        assert_eq!(stabilise_path(s, 1.0, &pts), whole);
    }

    #[test]
    fn hostile_numbers_are_harmless() {
        let s = Stabiliser {
            mode: StabMode::Rope,
            strength: f32::NAN,
        };
        let out = stabilise_path(s, f32::INFINITY, &[(0.0, 0.0), (f32::NAN, 1.0), (5.0, 5.0)]);
        assert_eq!(out, vec![(0.0, 0.0), (5.0, 5.0)]);
        assert_eq!(StabMode::from_code("rope"), Some(StabMode::Rope));
        assert_eq!(StabMode::from_code("x"), None);
    }
}
