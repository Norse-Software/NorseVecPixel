//! Time for animation: an integer count of "flicks" (1/705 600 000 of a second) and exact
//! rational frame rates.
//!
//! Every common frame rate (23.976, 24, 25, 29.97, 30, 48, 50, 59.94, 60, 90, 120) is a whole
//! number of flicks per frame, so key times survive a change of frame rate and long timelines
//! never drift. The user sees frames or timecode; flicks are only the stored unit.

/// Flicks in one second.
pub const FLICKS: i64 = 705_600_000;

/// The longest time a document can hold (24 hours), either side of zero.
pub const MAX_TIME: i64 = 24 * 3600 * FLICKS;

/// A point in time (or a length of time) in flicks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(pub i64);

impl Time {
    pub const ZERO: Time = Time(0);

    /// The time `seconds` after zero, rounded to the nearest flick (clamped to `MAX_TIME`).
    pub fn from_seconds(seconds: f64) -> Time {
        if !seconds.is_finite() {
            return Time::ZERO;
        }
        let f = (seconds * FLICKS as f64).round();
        Time(f.clamp(-(MAX_TIME as f64), MAX_TIME as f64) as i64)
    }

    pub fn seconds(self) -> f64 {
        self.0 as f64 / FLICKS as f64
    }

    /// The same time clamped into the range a document can hold.
    pub fn clamped(self) -> Time {
        Time(self.0.clamp(-MAX_TIME, MAX_TIME))
    }
}

/// A frame rate as an exact fraction (`num / den` frames per second), e.g. 30000/1001.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Default for Fps {
    fn default() -> Self {
        Fps { num: 30, den: 1 }
    }
}

impl Fps {
    /// Most frames per second accepted.
    pub const MAX: f64 = 240.0;

    /// A rate from a number: whole rates stay whole, the NTSC rates (23.976, 29.97, 59.94,
    /// 119.88) become their exact x/1001 fractions, anything else is rounded to 1/1000.
    pub fn from_f64(fps: f64) -> Option<Fps> {
        if !fps.is_finite() || fps < 1.0 || fps > Self::MAX {
            return None;
        }
        if (fps - fps.round()).abs() < 1e-6 {
            return Some(Fps {
                num: fps.round() as u32,
                den: 1,
            });
        }
        for whole in [24.0, 30.0, 60.0, 120.0] {
            if (fps - whole * 1000.0 / 1001.0).abs() < 0.002 {
                return Some(Fps {
                    num: (whole * 1000.0) as u32,
                    den: 1001,
                });
            }
        }
        Some(
            Fps {
                num: (fps * 1000.0).round() as u32,
                den: 1000,
            }
            .cleaned(),
        )
    }

    /// The rate made safe: at least 1 frame per second, at most `MAX`, never a zero part.
    pub fn cleaned(self) -> Fps {
        if self.num == 0 || self.den == 0 || self.den > 1001 {
            return Fps::default();
        }
        let (num, den) = (self.num, self.den);
        let r = num as f64 / den as f64;
        if !(1.0..=Self::MAX).contains(&r) {
            return Fps::default();
        }
        Fps { num, den }
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// When frame `n` starts (exact when the rate divides the flick rate, which all common
    /// rates do; otherwise rounded down).
    pub fn frame_time(self, n: i64) -> Time {
        let f = n as i128 * self.den as i128 * FLICKS as i128 / self.num.max(1) as i128;
        Time(f.clamp(-(MAX_TIME as i128), MAX_TIME as i128) as i64)
    }

    /// The frame showing at `t` (the last frame that started at or before it).
    pub fn frame_at(self, t: Time) -> i64 {
        let num = t.0 as i128 * self.num as i128;
        let den = self.den as i128 * FLICKS as i128;
        num.div_euclid(den) as i64
    }

    /// The nearest frame start to `t`.
    pub fn snap(self, t: Time) -> Time {
        let a = self.frame_at(t);
        let (t0, t1) = (self.frame_time(a), self.frame_time(a + 1));
        if t.0 - t0.0 <= t1.0 - t.0 { t0 } else { t1 }
    }

    /// Length of one frame in flicks (rounded down).
    pub fn frame_len(self) -> i64 {
        (self.den as i64 * FLICKS) / self.num.max(1) as i64
    }

    /// `HH:MM:SS:FF` timecode of frame `n` (non drop-frame, by whole frames per second rounded
    /// up, as playback programs show it).
    pub fn timecode(self, n: i64) -> String {
        let per = (self.as_f64()).ceil().max(1.0) as i64;
        let sign = if n < 0 { "-" } else { "" };
        let n = n.abs();
        let (ff, s) = (n % per, n / per);
        format!(
            "{sign}{:02}:{:02}:{:02}:{:02}",
            s / 3600,
            (s / 60) % 60,
            s % 60,
            ff
        )
    }

    /// A short label: "30", "29.97", "23.976".
    pub fn label(self) -> String {
        if self.den == 1 {
            return self.num.to_string();
        }
        let v = self.as_f64();
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}
