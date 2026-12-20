//! Track modifiers: procedural changes applied after the keys, in list order, each a pure
//! function of time (no state, so any frame can be drawn in any order).
//!
//! The set is closed and small: wiggle (seeded smooth noise), spring (a damped overshoot after a
//! key is reached), delay (the motion later), smooth (an average over a time window), loop
//! (cycle or ping-pong after the last key, optionally before the first) and clamp. A modifier is
//! stored as a kind word and numbers (`Modifier`), so files from versions with more kinds keep
//! the ones they do not know (they are skipped while evaluating). Expressions, when they come,
//! run after the modifiers.

use super::curve::Value;
use super::time::{FLICKS, Time};
use super::{Modifier, Track};

/// The kinds of modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModKind {
    Wiggle,
    Spring,
    Delay,
    Smooth,
    Loop,
    PingPong,
    Clamp,
}

/// Every kind, in the order menus list them.
pub const MOD_KINDS: [ModKind; 7] = [
    ModKind::Wiggle,
    ModKind::Spring,
    ModKind::Delay,
    ModKind::Smooth,
    ModKind::Loop,
    ModKind::PingPong,
    ModKind::Clamp,
];

/// Largest number of evaluations of the keys one value may cost (modifiers that look at other
/// times multiply it); modifiers past it are switched off by `Track::cleaned`.
pub const MAX_EVAL_COST: u32 = 64;

impl ModKind {
    pub fn id(self) -> &'static str {
        match self {
            ModKind::Wiggle => "wiggle",
            ModKind::Spring => "spring",
            ModKind::Delay => "delay",
            ModKind::Smooth => "smooth",
            ModKind::Loop => "loop",
            ModKind::PingPong => "pingpong",
            ModKind::Clamp => "clamp",
        }
    }

    pub fn parse(s: &str) -> Option<ModKind> {
        MOD_KINDS.into_iter().find(|k| k.id() == s.trim())
    }

    pub fn label(self) -> &'static str {
        match self {
            ModKind::Wiggle => "Wiggle",
            ModKind::Spring => "Spring",
            ModKind::Delay => "Delay",
            ModKind::Smooth => "Smooth",
            ModKind::Loop => "Loop",
            ModKind::PingPong => "Ping-pong",
            ModKind::Clamp => "Clamp",
        }
    }

    /// Names of the settings, in order.
    pub fn params(self) -> &'static [&'static str] {
        match self {
            ModKind::Wiggle => &["frequency", "amplitude", "octaves", "seed", "roughness"],
            ModKind::Spring => &["frequency", "decay"],
            ModKind::Delay => &["seconds"],
            ModKind::Smooth => &["window", "samples"],
            ModKind::Loop | ModKind::PingPong => &["before"],
            ModKind::Clamp => &["min", "max"],
        }
    }

    pub fn defaults(self) -> Vec<f64> {
        match self {
            ModKind::Wiggle => vec![2.0, 10.0, 1.0, 1.0, 0.5],
            ModKind::Spring => vec![3.0, 5.0],
            ModKind::Delay => vec![0.1],
            ModKind::Smooth => vec![0.2, 5.0],
            ModKind::Loop | ModKind::PingPong => vec![0.0],
            ModKind::Clamp => vec![0.0, 100.0],
        }
    }

    /// The range of setting `i`.
    pub fn range(self, i: usize) -> (f64, f64) {
        match (self, i) {
            (ModKind::Wiggle, 0) => (0.01, 100.0),
            (ModKind::Wiggle, 1) => (-1e6, 1e6),
            (ModKind::Wiggle, 2) => (1.0, 6.0),
            (ModKind::Wiggle, 3) => (0.0, 1e6),
            (ModKind::Wiggle, 4) => (0.0, 1.0),
            (ModKind::Spring, 0) => (0.1, 20.0),
            (ModKind::Spring, 1) => (0.1, 50.0),
            (ModKind::Delay, 0) => (-60.0, 60.0),
            (ModKind::Smooth, 0) => (0.0, 5.0),
            (ModKind::Smooth, 1) => (3.0, 9.0),
            (ModKind::Loop | ModKind::PingPong, 0) => (0.0, 1.0),
            (ModKind::Clamp, _) => (-1e9, 1e9),
            _ => (-1e9, 1e9),
        }
    }

    /// Evaluations of the keys this modifier makes per value.
    fn cost(self, params: &[f64]) -> u32 {
        match self {
            ModKind::Spring => 2,
            ModKind::Smooth => {
                let n = params.get(1).copied().unwrap_or(5.0);
                (n.clamp(3.0, 9.0) as u32) | 1
            }
            _ => 1,
        }
    }
}

impl Modifier {
    /// A modifier of `kind` with its default settings.
    pub fn of(kind: ModKind) -> Modifier {
        Modifier {
            kind: kind.id().into(),
            params: kind.defaults(),
            enabled: true,
        }
    }

    pub fn kind(&self) -> Option<ModKind> {
        ModKind::parse(&self.kind)
    }

    /// Setting `i`, or its default, in range.
    pub fn param(&self, i: usize) -> f64 {
        let Some(k) = self.kind() else {
            return 0.0;
        };
        let (lo, hi) = k.range(i);
        let v = self
            .params
            .get(i)
            .copied()
            .unwrap_or_else(|| k.defaults().get(i).copied().unwrap_or(0.0));
        if v.is_finite() { v.clamp(lo, hi) } else { lo }
    }
}

/// Switches off the modifiers past the evaluation budget (in list order).
pub(crate) fn enforce_budget(mods: &mut [Modifier]) {
    let mut cost = 1u32;
    for m in mods.iter_mut() {
        if !m.enabled {
            continue;
        }
        let Some(k) = m.kind() else { continue };
        let c = k.cost(&m.params);
        if cost.saturating_mul(c) > MAX_EVAL_COST {
            m.enabled = false;
        } else {
            cost *= c;
        }
    }
}

/// Whether any modifier of the track does something.
pub fn active(track: &Track) -> bool {
    track
        .modifiers
        .iter()
        .any(|m| m.enabled && m.kind().is_some())
}

fn secs(t: Time) -> f64 {
    t.0 as f64 / FLICKS as f64
}

fn at_secs(s: f64) -> Time {
    let s = if s.is_finite() {
        s.clamp(-1e7, 1e7)
    } else {
        0.0
    };
    Time((s * FLICKS as f64).round() as i64)
}

/// The value of `track` at `t` with its first `n` modifiers applied.
pub(crate) fn value(track: &Track, n: usize, t: Time) -> Option<Value> {
    let dims = track.prop.dims();
    // Find the last working modifier among the first n.
    let mut i = n;
    let m = loop {
        if i == 0 {
            return super::curve::evaluate(&track.keys, t, dims, track.prop.spatial());
        }
        i -= 1;
        let m = &track.modifiers[i];
        if m.enabled && m.kind().is_some() {
            break m;
        }
    };
    let below = |tt: Time| value(track, i, tt);
    let kind = m.kind()?;
    match kind {
        ModKind::Wiggle => {
            let mut v = below(t)?;
            let (f, amp, oct, seed, rough) = (
                m.param(0),
                m.param(1),
                m.param(2).round() as u32,
                m.param(3),
                m.param(4),
            );
            let x = secs(t) * f;
            for (d, c) in v.iter_mut().enumerate().take(dims) {
                *c += amp * fractal(x, seed as u64, d as u64, oct, rough);
            }
            Some(v)
        }
        ModKind::Delay => below(at_secs(secs(t) - m.param(0))),
        ModKind::Smooth => {
            let w = m.param(0);
            let n = (m.param(1).round() as usize).clamp(3, 9) | 1;
            if w <= 0.0 {
                return below(t);
            }
            let mut acc = [0.0f64; 4];
            for k in 0..n {
                let off = (k as f64 / (n - 1) as f64 - 0.5) * w;
                let v = below(at_secs(secs(t) + off))?;
                for d in 0..4 {
                    acc[d] += v[d];
                }
            }
            Some(acc.map(|a| a / n as f64))
        }
        ModKind::Loop | ModKind::PingPong => {
            let (first, last) = match (track.keys.first(), track.keys.last()) {
                (Some(a), Some(b)) if b.t.0 > a.t.0 => (a.t.0, b.t.0),
                _ => return below(t),
            };
            let before = m.param(0) >= 0.5;
            if t.0 <= last && (t.0 >= first || !before) {
                return below(t);
            }
            let span = last - first;
            let rel = t.0 - first;
            let lt = if kind == ModKind::PingPong {
                let p = rel.rem_euclid(2 * span);
                if p > span {
                    first + 2 * span - p
                } else {
                    first + p
                }
            } else {
                first + rel.rem_euclid(span)
            };
            below(Time(lt))
        }
        ModKind::Clamp => {
            let (lo, hi) = (m.param(0), m.param(1));
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            let mut v = below(t)?;
            for c in v.iter_mut().take(dims) {
                *c = c.clamp(lo, hi);
            }
            Some(v)
        }
        ModKind::Spring => {
            let v = below(t)?;
            // The last key reached before t that has a key before it.
            let k = track.keys.partition_point(|k| k.t <= t);
            if k < 2 {
                return Some(v);
            }
            let tk = track.keys[k - 1].t;
            let dt = secs(t) - secs(tk);
            if dt <= 0.0 {
                return Some(v);
            }
            let h = 1.0 / 240.0;
            let (a, b) = (below(tk)?, below(at_secs(secs(tk) - h))?);
            let omega = std::f64::consts::TAU * m.param(0);
            let decay = m.param(1);
            let s = (omega * dt).sin() / omega * (-decay * dt).exp();
            let mut out = v;
            for d in 0..dims {
                out[d] += (a[d] - b[d]) / h * s;
            }
            Some(out)
        }
    }
}

/// SplitMix64.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A value in -1..1 for lattice point `i` of noise `seed`, channel `d`.
fn lattice(seed: u64, d: u64, i: i64) -> f64 {
    let h = mix(seed ^ mix(d.wrapping_add(0x51ED_270B) ^ mix(i as u64)));
    (h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

/// Smooth value noise in -1..1 (quintic fade between lattice values).
fn noise(x: f64, seed: u64, d: u64) -> f64 {
    let x = if x.is_finite() {
        x.clamp(-1e12, 1e12)
    } else {
        0.0
    };
    let i = x.floor();
    let f = x - i;
    let i = i as i64;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let (a, b) = (lattice(seed, d, i), lattice(seed, d, i.wrapping_add(1)));
    a + (b - a) * u
}

/// Sum of `octaves` noises, each twice as fast and `rough` times as strong, scaled back to -1..1.
fn fractal(x: f64, seed: u64, d: u64, octaves: u32, rough: f64) -> f64 {
    let (mut sum, mut norm, mut amp, mut freq) = (0.0, 0.0, 1.0, 1.0);
    for o in 0..octaves.clamp(1, 6) {
        sum += amp * noise(x * freq, seed.wrapping_add(u64::from(o) * 7919), d);
        norm += amp;
        amp *= rough;
        freq *= 2.0;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::super::curve::Key;
    use super::super::prop::Prop;
    use super::*;
    use crate::layer::LayerId;

    fn track(keys: &[(f64, f64)]) -> Track {
        let mut t = Track::new(LayerId(1), Prop::Rotation);
        for &(s, v) in keys {
            t.put(Key::new(at_secs(s), [v, 0.0, 0.0, 0.0]), false);
        }
        t
    }

    fn at(t: &Track, s: f64) -> f64 {
        t.value_at(at_secs(s)).unwrap()[0]
    }

    #[test]
    fn wiggle_is_deterministic_bounded_and_depends_on_the_seed() {
        let mut t = track(&[(0.0, 0.0), (10.0, 0.0)]);
        t.modifiers.push(Modifier {
            kind: "wiggle".into(),
            params: vec![3.0, 5.0, 3.0, 42.0, 0.5],
            enabled: true,
        });
        let a: Vec<f64> = (0..200).map(|i| at(&t, i as f64 * 0.037)).collect();
        let b: Vec<f64> = (0..200).map(|i| at(&t, i as f64 * 0.037)).collect();
        assert_eq!(a, b, "the same time gives the same value");
        assert!(a.iter().all(|v| v.abs() <= 5.0 + 1e-9));
        assert!(a.iter().any(|v| v.abs() > 1.0), "it moves");
        t.modifiers[0].params[3] = 7.0;
        let c: Vec<f64> = (0..200).map(|i| at(&t, i as f64 * 0.037)).collect();
        assert_ne!(a, c);
        // Smooth: neighbouring samples are close.
        let d = (at(&t, 1.0) - at(&t, 1.001)).abs();
        assert!(d < 0.2, "{d}");
    }

    #[test]
    fn delay_loop_pingpong_and_clamp() {
        let mut t = track(&[(0.0, 0.0), (1.0, 100.0)]);
        let plain = at(&t, 0.5);
        t.modifiers.push(Modifier::of(ModKind::Delay));
        t.modifiers[0].params[0] = 0.25;
        assert!((at(&t, 0.75) - plain).abs() < 1e-9);
        t.modifiers.clear();
        t.modifiers.push(Modifier::of(ModKind::Loop));
        assert!(
            (at(&t, 1.5) - plain).abs() < 1e-9,
            "cycles after the last key"
        );
        assert!((at(&t, 2.5) - plain).abs() < 1e-9);
        t.modifiers[0] = Modifier::of(ModKind::PingPong);
        assert!((at(&t, 1.25) - at(&t, 0.75)).abs() < 1e-6, "comes back");
        t.modifiers[0] = Modifier {
            kind: "clamp".into(),
            params: vec![10.0, 40.0],
            enabled: true,
        };
        assert_eq!(at(&t, 0.0), 10.0);
        assert_eq!(at(&t, 1.0), 40.0);
    }

    #[test]
    fn spring_overshoots_then_settles_and_smooth_averages() {
        let mut t = track(&[(0.0, 0.0), (0.5, 100.0)]);
        t.modifiers.push(Modifier::of(ModKind::Spring));
        let vals: Vec<f64> = (0..100).map(|i| at(&t, 0.5 + i as f64 * 0.01)).collect();
        assert!(vals.iter().any(|&v| v > 100.5), "overshoots");
        assert!((vals[99] - 100.0).abs() < 1.0, "settles");
        assert_eq!(
            at(&t, 0.25),
            track(&[(0.0, 0.0), (0.5, 100.0)])
                .value_at(at_secs(0.25))
                .unwrap()[0]
        );
        let mut s = track(&[(0.0, 0.0), (1.0, 0.0), (1.001, 100.0), (2.0, 100.0)]);
        s.modifiers.push(Modifier::of(ModKind::Smooth));
        let mid = at(&s, 1.0);
        assert!(mid > 20.0 && mid < 80.0, "the step is softened: {mid}");
    }

    #[test]
    fn hostile_chains_stay_within_the_budget_and_unknown_kinds_are_kept_but_skipped() {
        let mut t = track(&[(0.0, 0.0), (1.0, 1.0)]);
        for _ in 0..15 {
            t.modifiers.push(Modifier {
                kind: "smooth".into(),
                params: vec![1.0, 9.0],
                enabled: true,
            });
        }
        t.modifiers.push(Modifier {
            kind: "from_the_future".into(),
            params: vec![f64::NAN],
            enabled: true,
        });
        let t = t.cleaned();
        assert_eq!(
            t.modifiers
                .iter()
                .filter(|m| m.enabled && m.kind == "smooth")
                .count(),
            1
        );
        let start = std::time::Instant::now();
        for i in 0..1000 {
            let _ = at(&t, i as f64 * 0.001);
        }
        assert!(start.elapsed().as_secs_f64() < 2.0);
        assert_eq!(t.modifiers.last().unwrap().kind, "from_the_future");
        let mut h = track(&[(0.0, 0.0), (1.0, 1.0)]);
        h.modifiers.push(Modifier {
            kind: "wiggle".into(),
            params: vec![f64::INFINITY, 1e300, -5.0, f64::NAN, 9.0],
            enabled: true,
        });
        let h = h.cleaned();
        assert!(at(&h, 0.3).is_finite());
    }
}
