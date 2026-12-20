//! The maths of the graph editor: the value and speed of a track over time, and the Bezier
//! handles of a segment as points in (time, value) or (time, speed) that can be dragged.
//!
//! A segment's ease is stored as a speed (value units per second) and an influence (share of
//! the segment's time) on each side (`curve::Ease`). In the VALUE graph of a one-number
//! property the leaving handle of key A is at (t_A + influence * dt, v_A + s * speed *
//! influence * dt), where s is the direction of the segment (the sign of v_B - v_A); the
//! arriving handle of key B mirrors it from v_B. In the SPEED graph a handle is at
//! (t + influence * dt, speed). Dragging a handle sets speed and influence back from the point.
//! Everything is pure; sampling writes into a list the caller keeps (no allocation per frame
//! once it has room).

use super::Track;
use super::curve::{Ease, Interp};
use super::time::{FLICKS, Time};

/// Seconds of a time.
fn secs(t: Time) -> f64 {
    t.0 as f64 / FLICKS as f64
}

/// Which handle of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The leaving handle of the key at the start of the segment.
    Out,
    /// The arriving handle of the key at its end.
    In,
}

/// Samples number `dim` of the track's value at `n` times evenly spread over `t0..t1`
/// (seconds) into `out` as (seconds, value).
pub fn sample_value(
    track: &Track,
    dim: usize,
    t0: f64,
    t1: f64,
    n: usize,
    out: &mut Vec<(f64, f64)>,
) {
    out.clear();
    let n = n.clamp(2, 4096);
    for i in 0..n {
        let s = t0 + (t1 - t0) * i as f64 / (n - 1) as f64;
        if let Some(v) = track.value_at(Time::from_seconds(s)) {
            out.push((s, v[dim.min(3)]));
        }
    }
}

/// How fast the value changes at `t` (seconds), in value units per second: the length of the
/// change of all its numbers (so a position's speed along its path). Measured over one
/// millisecond on each side.
pub fn speed_at(track: &Track, t: f64) -> f64 {
    let h = 1e-3;
    let dims = track.prop.dims();
    let (Some(a), Some(b)) = (
        track.value_at(Time::from_seconds(t - h)),
        track.value_at(Time::from_seconds(t + h)),
    ) else {
        return 0.0;
    };
    let d: f64 = (0..dims).map(|i| (b[i] - a[i]).powi(2)).sum::<f64>().sqrt();
    d / (2.0 * h)
}

/// Samples the speed like `sample_value`.
pub fn sample_speed(track: &Track, t0: f64, t1: f64, n: usize, out: &mut Vec<(f64, f64)>) {
    out.clear();
    let n = n.clamp(2, 4096);
    for i in 0..n {
        let s = t0 + (t1 - t0) * i as f64 / (n - 1) as f64;
        out.push((s, speed_at(track, s)));
    }
}

/// The direction of segment `i` (from key i to key i + 1) of a one-number track: 1 or -1.
fn sign(track: &Track, i: usize) -> f64 {
    let (a, b) = (track.keys[i].v[0], track.keys[i + 1].v[0]);
    if b < a { -1.0 } else { 1.0 }
}

fn ease_of(track: &Track, i: usize, side: Side) -> (Interp, Ease) {
    match side {
        Side::Out => (track.keys[i].out, track.keys[i].ease_out),
        Side::In => (track.keys[i + 1].inn, track.keys[i + 1].ease_in),
    }
}

/// The handle of segment `i` on `side` in the value graph of a one-number track, as (seconds,
/// value). A linear side shows its handle a third of the way along the straight line. `None`
/// for a held segment or one past the end.
pub fn value_handle(track: &Track, i: usize, side: Side) -> Option<(f64, f64)> {
    if i + 1 >= track.keys.len() || track.keys[i].out == Interp::Hold {
        return None;
    }
    let (a, b) = (&track.keys[i], &track.keys[i + 1]);
    let (ta, tb) = (secs(a.t), secs(b.t));
    let dt = tb - ta;
    let (interp, ease) = ease_of(track, i, side);
    let s = sign(track, i);
    if interp != Interp::Bezier {
        let third = (b.v[0] - a.v[0]) / 3.0;
        return Some(match side {
            Side::Out => (ta + dt / 3.0, a.v[0] + third),
            Side::In => (tb - dt / 3.0, b.v[0] - third),
        });
    }
    let reach = ease.speed * ease.influence * dt * s;
    Some(match side {
        Side::Out => (ta + ease.influence * dt, a.v[0] + reach),
        Side::In => (tb - ease.influence * dt, b.v[0] - reach),
    })
}

/// The handle in the speed graph: (seconds, speed).
pub fn speed_handle(track: &Track, i: usize, side: Side) -> Option<(f64, f64)> {
    if i + 1 >= track.keys.len() || track.keys[i].out == Interp::Hold {
        return None;
    }
    let (ta, tb) = (secs(track.keys[i].t), secs(track.keys[i + 1].t));
    let dt = tb - ta;
    let (interp, ease) = ease_of(track, i, side);
    let speed = if interp == Interp::Bezier {
        ease.speed
    } else {
        speed_at(
            track,
            if side == Side::Out {
                ta + 1e-3
            } else {
                tb - 1e-3
            },
        )
    };
    let inf = if interp == Interp::Bezier {
        ease.influence
    } else {
        1.0 / 3.0
    };
    Some(match side {
        Side::Out => (ta + inf * dt, speed),
        Side::In => (tb - inf * dt, speed),
    })
}

/// Sets the ease of segment `i` on `side` from a handle dragged to `at` (seconds, value) in the
/// value graph. The side becomes Bezier. Returns false when there is no such segment.
pub fn set_value_handle(track: &mut Track, i: usize, side: Side, at: (f64, f64)) -> bool {
    if i + 1 >= track.keys.len() {
        return false;
    }
    let (a, b) = (track.keys[i], track.keys[i + 1]);
    let (ta, tb) = (secs(a.t), secs(b.t));
    let dt = (tb - ta).max(1e-9);
    let s = sign(track, i);
    let (inf, rise) = match side {
        Side::Out => ((at.0 - ta) / dt, at.1 - a.v[0]),
        Side::In => ((tb - at.0) / dt, b.v[0] - at.1),
    };
    let inf = inf.clamp(0.01, 1.0);
    let speed = rise * s / (inf * dt);
    set_side(
        track,
        i,
        side,
        Ease {
            speed,
            influence: inf,
        },
    );
    true
}

/// Sets the ease of segment `i` on `side` from a handle dragged to `at` (seconds, speed) in the
/// speed graph.
pub fn set_speed_handle(track: &mut Track, i: usize, side: Side, at: (f64, f64)) -> bool {
    if i + 1 >= track.keys.len() {
        return false;
    }
    let (ta, tb) = (secs(track.keys[i].t), secs(track.keys[i + 1].t));
    let dt = (tb - ta).max(1e-9);
    let inf = match side {
        Side::Out => (at.0 - ta) / dt,
        Side::In => (tb - at.0) / dt,
    }
    .clamp(0.01, 1.0);
    set_side(
        track,
        i,
        side,
        Ease {
            speed: at.1,
            influence: inf,
        },
    );
    true
}

fn set_side(track: &mut Track, i: usize, side: Side, ease: Ease) {
    let ease = ease.cleaned();
    match side {
        Side::Out => {
            let k = &mut track.keys[i];
            if k.out == Interp::Hold {
                return;
            }
            k.out = Interp::Bezier;
            k.shape = super::EaseShape::None;
            k.ease_out = ease;
        }
        Side::In => {
            let k = &mut track.keys[i + 1];
            k.inn = Interp::Bezier;
            k.ease_in = ease;
        }
    }
}

/// The view of a graph: the time and value ranges shown in a rectangle of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphView {
    /// Seconds at the left and right edges.
    pub t0: f64,
    pub t1: f64,
    /// Values at the bottom and top edges.
    pub v0: f64,
    pub v1: f64,
    /// The rectangle: left, top, right, bottom.
    pub rect: [f32; 4],
}

impl GraphView {
    /// The screen point of (seconds, value).
    pub fn to_screen(&self, t: f64, v: f64) -> [f32; 2] {
        let [x0, y0, x1, y1] = self.rect;
        let tx = if self.t1 > self.t0 {
            (t - self.t0) / (self.t1 - self.t0)
        } else {
            0.0
        };
        let vy = if self.v1 > self.v0 {
            (v - self.v0) / (self.v1 - self.v0)
        } else {
            0.5
        };
        [x0 + (x1 - x0) * tx as f32, y1 - (y1 - y0) * vy as f32]
    }

    /// The (seconds, value) of a screen point.
    pub fn from_screen(&self, p: [f32; 2]) -> (f64, f64) {
        let [x0, y0, x1, y1] = self.rect;
        let fx = if x1 > x0 {
            (p[0] - x0) / (x1 - x0)
        } else {
            0.0
        };
        let fy = if y1 > y0 {
            (y1 - p[1]) / (y1 - y0)
        } else {
            0.0
        };
        (
            self.t0 + (self.t1 - self.t0) * fx as f64,
            self.v0 + (self.v1 - self.v0) * fy as f64,
        )
    }

    /// A view that shows `t0..t1` and the values in `lo..hi` with a margin of a tenth.
    pub fn fitted(rect: [f32; 4], t0: f64, t1: f64, lo: f64, hi: f64) -> GraphView {
        let (lo, hi) = if (hi - lo).abs() < 1e-9 {
            (lo - 1.0, hi + 1.0)
        } else {
            (lo, hi)
        };
        let m = (hi - lo) * 0.1;
        GraphView {
            t0,
            t1: if t1 > t0 { t1 } else { t0 + 1.0 },
            v0: lo - m,
            v1: hi + m,
            rect,
        }
    }
}

/// Snaps `t` (seconds) to the nearest whole frame of `fps`, and to `targets` (seconds, such as
/// the playhead and other keys) when one is within `reach` seconds.
pub fn snap_time(t: f64, fps: f64, targets: &[f64], reach: f64) -> f64 {
    if let Some(&best) = targets
        .iter()
        .filter(|&&x| (x - t).abs() <= reach)
        .min_by(|a, b| (*a - t).abs().total_cmp(&(*b - t).abs()))
    {
        return best;
    }
    if fps > 0.0 {
        (t * fps).round() / fps
    } else {
        t
    }
}
