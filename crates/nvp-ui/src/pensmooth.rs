//! Smoothing of pen input before it reaches the painting tools.
//!
//! A pen reports a couple of hundred positions a second, each with a little sensor noise, and
//! the hand that holds it trembles (about 8 to 12 times a second). Painted straight through, both
//! show as a wavy or ragged edge, and the noise of the pressure makes the dab size wobble. This
//! filter takes the jitter out while the pen is down, in SCREEN points (so it feels the same at
//! every zoom), and leaves the mouse and hovering alone.
//!
//! It is a "One Euro" filter (Casiez, Roussel and Vogel, CHI 2012), here with two exponential
//! averages in a row so the tremor is cut more steeply: the cut-off frequency rises with the
//! speed of the pen. Slow, careful strokes (where a wobble shows)
//! are smoothed strongly; fast sweeps are hardly delayed. One speed is used for both axes, so a
//! vertical stroke is not smoothed differently across than along. Pressure and tilt get an
//! ordinary exponential average of the same strength. When the pen lifts, the smoothed position
//! catches up with the last real one, so a stroke ends where the pen did.

use crate::tablet::PenPoint;

/// The strength a new installation starts with (0 = off, 1 = strongest).
pub const DEFAULT_STRENGTH: f32 = 0.5;

/// Sample interval used when the tablet gives no usable time (seconds).
const DEFAULT_DT: f32 = 1.0 / 200.0;
/// Speed filter cut-off of the One Euro filter (Hz).
const SPEED_CUTOFF: f32 = 8.0;
/// The catch-up after the pen lifts stops this close to the last real position (points).
const CATCH_UP_CLOSE: f32 = 0.2;
/// At most this many catch-up points.
const CATCH_UP_STEPS: usize = 64;

/// The filter settings for a strength 0..=1: lowest position cut-off (Hz), how fast the cut-off
/// rises with speed (Hz per point per second), and the pressure/tilt cut-off (Hz).
pub fn params(strength: f32) -> (f32, f32, f32) {
    let s = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    // Each runs from its value at 0 (barely smoothed) to its value at 1 (very steady), evenly
    // on a log scale: half strength = 3.5 Hz at rest, 6 Hz at 120 points a second, 24 Hz at
    // 1000 points a second.
    let between = |weak: f32, strong: f32| weak * (strong / weak).powf(s);
    (between(20.0, 0.6), between(0.1, 0.004), between(25.0, 1.5))
}

/// Fraction of the way an exponential average with `cutoff` Hz moves in `dt` seconds.
fn alpha(cutoff: f32, dt: f32) -> f32 {
    let tau = 1.0 / (std::f32::consts::TAU * cutoff.max(1e-3));
    1.0 / (1.0 + tau / dt)
}

#[derive(Clone, Copy, Debug)]
struct Track {
    /// Smoothed position (first and second stage), pressure and tilt.
    mid: (f32, f32),
    pos: (f32, f32),
    pressure: f32,
    tilt: (f32, f32),
    /// The last real sample.
    raw: PenPoint,
    /// Smoothed speed (points per second).
    speed: f32,
    time: Option<u32>,
}

/// The running state of the pen filter. One per window; strokes reset it.
#[derive(Clone, Debug, Default)]
pub struct PenFilter {
    /// 0 = off (samples pass unchanged), 1 = strongest.
    pub strength: f32,
    track: Option<Track>,
}

impl PenFilter {
    pub fn new(strength: f32) -> Self {
        Self {
            strength,
            track: None,
        }
    }

    fn on(&self) -> bool {
        self.strength.is_finite() && self.strength > 0.0
    }

    /// Feeds one pen sample (`time_ms` = the tablet's own clock in milliseconds, 0 if unknown)
    /// and returns the points to hand on: the sample itself (smoothed while the pen is down),
    /// and when the pen has just lifted, first the catch-up to the last real position.
    pub fn sample(&mut self, p: PenPoint, time_ms: u32) -> Vec<PenPoint> {
        if !p.down {
            let mut out = self.finish();
            out.push(p);
            return out;
        }
        if !self.on() || !p.pos.x.is_finite() || !p.pos.y.is_finite() {
            self.track = None;
            return vec![p];
        }
        let Some(t) = self.track.as_mut() else {
            // The tip just touched: start exactly there.
            self.track = Some(Track {
                mid: (p.pos.x, p.pos.y),
                pos: (p.pos.x, p.pos.y),
                pressure: p.pressure,
                tilt: p.tilt,
                raw: p,
                speed: 0.0,
                time: (time_ms != 0).then_some(time_ms),
            });
            return vec![p];
        };
        let dt = match (t.time, time_ms) {
            (Some(a), b) if b != 0 && b > a => ((b - a) as f32 / 1000.0).clamp(0.002, 0.05),
            _ => DEFAULT_DT,
        };
        if time_ms != 0 {
            t.time = Some(time_ms);
        }
        let (fc_min, beta, fc_p) = params(self.strength);
        let moved = (p.pos.x - t.raw.pos.x).hypot(p.pos.y - t.raw.pos.y);
        t.speed += alpha(SPEED_CUTOFF, dt) * (moved / dt - t.speed);
        let a = alpha(fc_min + beta * t.speed, dt);
        t.mid.0 += a * (p.pos.x - t.mid.0);
        t.mid.1 += a * (p.pos.y - t.mid.1);
        t.pos.0 += a * (t.mid.0 - t.pos.0);
        t.pos.1 += a * (t.mid.1 - t.pos.1);
        let ap = alpha(fc_p, dt);
        t.pressure += ap * (p.pressure - t.pressure);
        t.tilt.0 += ap * (p.tilt.0 - t.tilt.0);
        t.tilt.1 += ap * (p.tilt.1 - t.tilt.1);
        t.raw = p;
        vec![PenPoint {
            pos: egui::pos2(t.pos.0, t.pos.1),
            pressure: t.pressure.clamp(0.0, 1.0),
            down: true,
            tilt: t.tilt,
        }]
    }

    /// The pen lifted (or the stroke was given up): the smoothed position walks to the last real
    /// one in small steps, so the stroke ends where the pen did. Forgets the stroke.
    pub fn finish(&mut self) -> Vec<PenPoint> {
        let Some(mut t) = self.track.take() else {
            return Vec::new();
        };
        let (fc_min, _, fc_p) = params(self.strength);
        let (a, ap) = (alpha(fc_min, DEFAULT_DT).max(0.2), alpha(fc_p, DEFAULT_DT));
        let goal = (t.raw.pos.x, t.raw.pos.y);
        let mut out = Vec::new();
        for _ in 0..CATCH_UP_STEPS {
            if (goal.0 - t.pos.0).hypot(goal.1 - t.pos.1) <= CATCH_UP_CLOSE {
                break;
            }
            t.mid.0 += a * (goal.0 - t.mid.0);
            t.mid.1 += a * (goal.1 - t.mid.1);
            t.pos.0 += a * (t.mid.0 - t.pos.0);
            t.pos.1 += a * (t.mid.1 - t.pos.1);
            t.pressure += ap * (t.raw.pressure - t.pressure);
            out.push(PenPoint {
                pos: egui::pos2(t.pos.0, t.pos.1),
                pressure: t.pressure.clamp(0.0, 1.0),
                down: true,
                tilt: t.tilt,
            });
        }
        if (goal.0 - t.pos.0).hypot(goal.1 - t.pos.1) > f32::EPSILON {
            out.push(PenPoint {
                pos: egui::pos2(goal.0, goal.1),
                pressure: t.pressure.clamp(0.0, 1.0),
                down: true,
                tilt: t.tilt,
            });
        }
        out
    }
}

#[cfg(test)]
#[path = "pensmooth_tests.rs"]
mod tests;
