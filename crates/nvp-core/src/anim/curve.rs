//! Keys and how a value moves between them: hold, linear or eased (a cubic Bezier in time
//! given by a speed and an influence on each side of a key), optional steps, and for positions
//! an optional curved path through space walked at constant speed (arc length).
//!
//! The maths: between key A (time a, value p) and key B (time b, value q) the PROGRESS from 0 to
//! 1 follows a cubic Bezier whose x is the time fraction and whose y is the progress. A side
//! with ease has its handle at x = influence (A) or 1 - influence (B) and the y that gives the
//! side's speed; a linear side keeps its handle on the straight line (x = y = 1/3 or 2/3). The
//! value is then p + (q - p) * progress, or for a curved position the point that far along the
//! path. All of it is pure and allocation free.

use super::time::Time;

/// How a key leaves (or is reached).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Interp {
    /// The value jumps at the next key (only meaningful on the way out).
    Hold,
    #[default]
    Linear,
    /// Eased by the speed and influence of the side's `Ease`.
    Bezier,
}

impl Interp {
    pub fn code(self) -> u8 {
        match self {
            Interp::Hold => 0,
            Interp::Linear => 1,
            Interp::Bezier => 2,
        }
    }

    pub fn from_code(c: u8) -> Interp {
        match c {
            0 => Interp::Hold,
            2 => Interp::Bezier,
            _ => Interp::Linear,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Interp::Hold => "hold",
            Interp::Linear => "linear",
            Interp::Bezier => "bezier",
        }
    }
}

/// The ease of one side of a key: the speed there (value units per second; 0 = the value
/// comes to rest) and the influence (how far towards the neighbour key the ease reaches, as a
/// share of the time between them, 0.01..=1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ease {
    pub speed: f64,
    pub influence: f64,
}

impl Default for Ease {
    fn default() -> Self {
        Ease {
            speed: 0.0,
            influence: 1.0 / 3.0,
        }
    }
}

impl Ease {
    pub fn cleaned(self) -> Ease {
        Ease {
            speed: if self.speed.is_finite() {
                self.speed.clamp(-1e7, 1e7)
            } else {
                0.0
            },
            influence: if self.influence.is_finite() {
                self.influence.clamp(0.01, 1.0)
            } else {
                1.0 / 3.0
            },
        }
    }
}

/// Named easing a person picks without seeing curves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedEase {
    Linear,
    Hold,
    /// Slow in and slow out (speed 0 on both sides, a third of the way).
    EasyEase,
    /// Slows down when arriving at the key.
    EaseIn,
    /// Starts slowly when leaving the key.
    EaseOut,
    /// Jumps in `n` equal steps on the way to the next key.
    Steps(u16),
}

impl NamedEase {
    pub const WORDS: [&'static str; 6] = [
        "linear",
        "hold",
        "easy_ease",
        "ease_in",
        "ease_out",
        "steps",
    ];

    pub fn parse(word: &str, steps: u16) -> Option<NamedEase> {
        Some(match word.trim().to_ascii_lowercase().as_str() {
            "linear" => NamedEase::Linear,
            "hold" => NamedEase::Hold,
            "easy_ease" | "easy" | "ease" | "smooth" => NamedEase::EasyEase,
            "ease_in" | "in" => NamedEase::EaseIn,
            "ease_out" | "out" => NamedEase::EaseOut,
            "steps" => NamedEase::Steps(steps.clamp(1, 1000)),
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            NamedEase::Linear => "Linear",
            NamedEase::Hold => "Hold",
            NamedEase::EasyEase => "Easy Ease",
            NamedEase::EaseIn => "Ease In",
            NamedEase::EaseOut => "Ease Out",
            NamedEase::Steps(_) => "Steps",
        }
    }

    /// Gives `key` this easing (on both sides for Easy Ease and Linear; the arriving side for
    /// Ease In, the leaving side for Ease Out, keeping the other side).
    pub fn apply(self, key: &mut Key) {
        let soft = Ease::default();
        match self {
            NamedEase::Linear => {
                key.inn = Interp::Linear;
                key.out = Interp::Linear;
                key.steps = 0;
                key.shape = EaseShape::None;
            }
            NamedEase::Hold => {
                key.out = Interp::Hold;
                key.steps = 0;
                key.shape = EaseShape::None;
            }
            NamedEase::EasyEase => {
                key.shape = EaseShape::None;
                key.inn = Interp::Bezier;
                key.out = Interp::Bezier;
                key.ease_in = soft;
                key.ease_out = soft;
                key.steps = 0;
            }
            NamedEase::EaseIn => {
                key.inn = Interp::Bezier;
                key.ease_in = soft;
            }
            NamedEase::EaseOut => {
                key.shape = EaseShape::None;
                key.out = Interp::Bezier;
                key.ease_out = soft;
                key.steps = 0;
            }
            NamedEase::Steps(n) => {
                if key.out == Interp::Hold {
                    key.out = Interp::Linear;
                }
                key.steps = n.max(1);
            }
        }
    }
}

/// Most numbers a value has (a colour: red, green, blue, alpha).
pub const DIMS: usize = 4;

/// A value: up to four numbers; how many are used depends on the property.
pub type Value = [f64; DIMS];

/// One key of a track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub t: Time,
    pub v: Value,
    /// How the value arrives at this key from the key before.
    pub inn: Interp,
    /// How the value leaves this key towards the next.
    pub out: Interp,
    pub ease_in: Ease,
    pub ease_out: Ease,
    /// Steps on the way to the next key (0 = smooth).
    pub steps: u16,
    /// Positions only: the path leaves this key along `tan_out` and arrives along `tan_in`
    /// (offsets from the key's point; zero = a straight path).
    pub tan_in: [f64; 2],
    pub tan_out: [f64; 2],
    /// An analytic ease of the way to the next key (spring, bounce, overshoot); when set it
    /// replaces the Bezier ease of that segment (`EaseShape::None` = the Bezier/linear ease).
    pub shape: EaseShape,
}

impl Key {
    pub fn new(t: Time, v: Value) -> Key {
        Key {
            t,
            v,
            inn: Interp::Linear,
            out: Interp::Linear,
            ease_in: Ease::default(),
            ease_out: Ease::default(),
            steps: 0,
            tan_in: [0.0; 2],
            tan_out: [0.0; 2],
            shape: EaseShape::None,
        }
    }

    /// A key that holds its value until the next one (for on/off properties).
    pub fn hold(t: Time, v: Value) -> Key {
        Key {
            out: Interp::Hold,
            ..Key::new(t, v)
        }
    }

    /// The key made safe: finite numbers in range, a time inside the document's range.
    pub fn cleaned(self) -> Key {
        let fin = |x: f64| {
            if x.is_finite() {
                x.clamp(-1e7, 1e7)
            } else {
                0.0
            }
        };
        Key {
            t: self.t.clamped(),
            v: self.v.map(fin),
            inn: self.inn,
            out: self.out,
            ease_in: self.ease_in.cleaned(),
            ease_out: self.ease_out.cleaned(),
            steps: self.steps.min(1000),
            tan_in: self.tan_in.map(fin),
            tan_out: self.tan_out.map(fin),
            shape: self.shape.cleaned(),
        }
    }
}

/// Where on a cubic Bezier from 0 to 1 with handles (x1, y1), (x2, y2) the curve's x equals
/// `x`: returns its y. x1 and x2 must lie in 0..=1 (then x grows with the curve parameter).
pub fn cubic_ease(x: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bez = |s: f64, p1: f64, p2: f64| {
        let r = 1.0 - s;
        3.0 * r * r * s * p1 + 3.0 * r * s * s * p2 + s * s * s
    };
    let dbez = |s: f64, p1: f64, p2: f64| {
        let r = 1.0 - s;
        3.0 * r * r * p1 + 6.0 * r * s * (p2 - p1) + 3.0 * s * s * (1.0 - p2)
    };
    // Newton's method from the straight guess, then bisection if it wandered off.
    let mut s = x;
    for _ in 0..8 {
        let e = bez(s, x1, x2) - x;
        if e.abs() < 1e-12 {
            return bez(s, y1, y2);
        }
        let d = dbez(s, x1, x2);
        if d.abs() < 1e-9 {
            break;
        }
        s -= e / d;
        if !(0.0..=1.0).contains(&s) {
            break;
        }
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    s = x;
    for _ in 0..60 {
        let e = bez(s, x1, x2) - x;
        if e.abs() < 1e-12 {
            break;
        }
        if e > 0.0 {
            hi = s;
        } else {
            lo = s;
        }
        s = 0.5 * (lo + hi);
    }
    bez(s, y1, y2)
}

/// A point on the cubic Bezier p0, p1, p2, p3 at parameter `s`.
fn cubic_point(p: &[[f64; 2]; 4], s: f64) -> [f64; 2] {
    let r = 1.0 - s;
    let (a, b, c, d) = (r * r * r, 3.0 * r * r * s, 3.0 * r * s * s, s * s * s);
    [
        a * p[0][0] + b * p[1][0] + c * p[2][0] + d * p[3][0],
        a * p[0][1] + b * p[1][1] + c * p[2][1] + d * p[3][1],
    ]
}

/// Samples of the arc length table of a curved position path.
const ARC_STEPS: usize = 32;

/// Cumulative lengths of the curve at `ARC_STEPS` equal steps of its parameter.
fn arc_table(p: &[[f64; 2]; 4]) -> [f64; ARC_STEPS + 1] {
    let mut lens = [0.0f64; ARC_STEPS + 1];
    let mut prev = p[0];
    for (i, len) in lens.iter_mut().enumerate().skip(1) {
        let q = cubic_point(p, i as f64 / ARC_STEPS as f64);
        *len = (q[0] - prev[0]).hypot(q[1] - prev[1]);
        prev = q;
    }
    for i in 1..=ARC_STEPS {
        lens[i] += lens[i - 1];
    }
    lens
}

/// The point a share `u` (0..=1) of the way along the curve whose table is `lens`.
fn along_table(p: &[[f64; 2]; 4], lens: &[f64; ARC_STEPS + 1], u: f64) -> [f64; 2] {
    let total = lens[ARC_STEPS];
    if total <= 1e-12 {
        return p[0];
    }
    let want = u.clamp(0.0, 1.0) * total;
    let i = lens.partition_point(|&l| l < want).clamp(1, ARC_STEPS);
    let (l0, l1) = (lens[i - 1], lens[i]);
    let f = if l1 > l0 {
        (want - l0) / (l1 - l0)
    } else {
        0.0
    };
    let s = ((i - 1) as f64 + f) / ARC_STEPS as f64;
    cubic_point(p, s)
}

/// Length of the straight or curved way between two keys of `dims` numbers.
fn distance(a: &Key, b: &Key, dims: usize, spatial: bool) -> f64 {
    if spatial && curved(a, b) {
        let p = path_points(a, b);
        let lens = arc_table(&p);
        return if lens[ARC_STEPS] <= 1e-12 {
            0.0
        } else {
            lens[ARC_STEPS]
        };
    }
    let mut s = 0.0;
    for i in 0..dims.min(DIMS) {
        let d = b.v[i] - a.v[i];
        s += d * d;
    }
    s.sqrt()
}

fn curved(a: &Key, b: &Key) -> bool {
    a.tan_out != [0.0; 2] || b.tan_in != [0.0; 2]
}

fn path_points(a: &Key, b: &Key) -> [[f64; 2]; 4] {
    [
        [a.v[0], a.v[1]],
        [a.v[0] + a.tan_out[0], a.v[1] + a.tan_out[1]],
        [b.v[0] + b.tan_in[0], b.v[1] + b.tan_in[1]],
        [b.v[0], b.v[1]],
    ]
}

/// The progress (0 at `a`, 1 at `b`, may overshoot with large speeds) at time fraction `u`.
pub(crate) fn progress(a: &Key, b: &Key, u: f64, dist: f64) -> f64 {
    if a.out == Interp::Linear && b.inn == Interp::Linear {
        return u;
    }
    let dt = (b.t.0 - a.t.0) as f64 / super::time::FLICKS as f64;
    // Speed in value units per second, turned into progress per time fraction.
    let slope = |speed: f64| {
        if dist > 1e-12 { speed * dt / dist } else { 0.0 }
    };
    let (x1, y1) = if a.out == Interp::Bezier {
        let inf = a.ease_out.influence.clamp(0.01, 1.0);
        (inf, slope(a.ease_out.speed) * inf)
    } else {
        (1.0 / 3.0, 1.0 / 3.0)
    };
    let (x2, y2) = if b.inn == Interp::Bezier {
        let inf = b.ease_in.influence.clamp(0.01, 1.0);
        (1.0 - inf, 1.0 - slope(b.ease_in.speed) * inf)
    } else {
        (2.0 / 3.0, 2.0 / 3.0)
    };
    cubic_ease(u, x1, y1, x2, y2)
}

/// The value of a list of keys (sorted by time, no two at the same time) at `t`, for a property
/// of `dims` numbers. `spatial` = the first two numbers are a point that may follow a curved
/// path. `None` for an empty list.
pub fn evaluate(keys: &[Key], t: Time, dims: usize, spatial: bool) -> Option<Value> {
    let first = keys.first()?;
    if keys.len() == 1 || t <= first.t {
        return Some(first.v);
    }
    let last = keys[keys.len() - 1];
    if t >= last.t {
        return Some(last.v);
    }
    // The segment: the last key at or before t.
    let i = keys.partition_point(|k| k.t <= t) - 1;
    let (a, b) = (&keys[i], &keys[i + 1]);
    if a.out == Interp::Hold {
        return Some(a.v);
    }
    let span = (b.t.0 - a.t.0) as f64;
    let mut u = if span > 0.0 {
        (t.0 - a.t.0) as f64 / span
    } else {
        1.0
    };
    if a.steps > 0 {
        let n = a.steps as f64;
        u = (u * n).floor() / n;
    }
    // A curved position path measures itself once for the ease and the point on it.
    let pts = path_points(a, b);
    let table = (spatial && curved(a, b)).then(|| arc_table(&pts));
    let p = if a.shape != EaseShape::None {
        a.shape.eval(u)
    } else {
        let dist = match &table {
            Some(t) if t[ARC_STEPS] > 1e-12 => t[ARC_STEPS],
            Some(_) => 0.0,
            None => distance(a, b, dims, spatial),
        };
        progress(a, b, u, dist)
    };
    let mut out = a.v;
    if let Some(table) = &table {
        let pt = along_table(&pts, table, p);
        out[0] = pt[0];
        out[1] = pt[1];
        for k in 2..dims.min(DIMS) {
            out[k] = a.v[k] + (b.v[k] - a.v[k]) * p;
        }
    } else {
        for k in 0..dims.min(DIMS) {
            out[k] = a.v[k] + (b.v[k] - a.v[k]) * p;
        }
    }
    Some(out)
}

/// Which end of a segment an analytic ease acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EaseDir {
    /// At the start (the value winds up before it leaves).
    In,
    /// At the end (the value overshoots, springs or bounces as it arrives).
    #[default]
    Out,
    /// Both ends.
    InOut,
}

impl EaseDir {
    pub fn code(self) -> u8 {
        match self {
            EaseDir::In => 0,
            EaseDir::Out => 1,
            EaseDir::InOut => 2,
        }
    }

    pub fn from_code(c: u8) -> EaseDir {
        match c {
            0 => EaseDir::In,
            2 => EaseDir::InOut,
            _ => EaseDir::Out,
        }
    }
}

/// An ease given by a formula instead of a Bezier curve: overshoot ("back"), a damped spring
/// or a bouncing ball. Each is exact at the ends (0 at the start of the segment, 1 at its end),
/// so keys are always met; in between the progress may pass 1 (overshoot) or stay at or below
/// it (bounce).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum EaseShape {
    #[default]
    None,
    /// Goes `amount` past the target and back (0 = a plain cubic ease; 1.70158 is the classic
    /// ten per cent overshoot).
    Back { amount: f32, dir: EaseDir },
    /// A damped spring: `frequency` swings over the segment, `damping` 0..1 (1 = no swing).
    Spring {
        frequency: f32,
        damping: f32,
        dir: EaseDir,
    },
    /// A ball dropped onto the target: `bounces` bounces, each `restitution` (0..1) of the
    /// speed of the one before.
    Bounce {
        bounces: f32,
        restitution: f32,
        dir: EaseDir,
    },
}

fn tame(x: f32, lo: f32, hi: f32, or: f32) -> f32 {
    if x.is_finite() { x.clamp(lo, hi) } else { or }
}

impl EaseShape {
    pub fn cleaned(self) -> EaseShape {
        match self {
            EaseShape::None => EaseShape::None,
            EaseShape::Back { amount, dir } => EaseShape::Back {
                amount: tame(amount, 0.0, 10.0, 1.70158),
                dir,
            },
            EaseShape::Spring {
                frequency,
                damping,
                dir,
            } => EaseShape::Spring {
                frequency: tame(frequency, 0.1, 20.0, 2.0),
                damping: tame(damping, 0.0, 1.0, 0.3),
                dir,
            },
            EaseShape::Bounce {
                bounces,
                restitution,
                dir,
            } => EaseShape::Bounce {
                bounces: tame(bounces, 1.0, 10.0, 3.0).round(),
                restitution: tame(restitution, 0.05, 0.95, 0.5),
                dir,
            },
        }
    }

    /// Number of the kind (files): 0 none, 1 back, 2 spring, 3 bounce.
    pub fn code(self) -> u8 {
        match self {
            EaseShape::None => 0,
            EaseShape::Back { .. } => 1,
            EaseShape::Spring { .. } => 2,
            EaseShape::Bounce { .. } => 3,
        }
    }

    /// The kind, direction and two numbers (files).
    pub fn parts(self) -> (u8, u8, f32, f32) {
        match self {
            EaseShape::None => (0, 1, 0.0, 0.0),
            EaseShape::Back { amount, dir } => (1, dir.code(), amount, 0.0),
            EaseShape::Spring {
                frequency,
                damping,
                dir,
            } => (2, dir.code(), frequency, damping),
            EaseShape::Bounce {
                bounces,
                restitution,
                dir,
            } => (3, dir.code(), bounces, restitution),
        }
    }

    pub fn from_parts(kind: u8, dir: u8, a: f32, b: f32) -> EaseShape {
        let dir = EaseDir::from_code(dir);
        match kind {
            1 => EaseShape::Back { amount: a, dir },
            2 => EaseShape::Spring {
                frequency: a,
                damping: b,
                dir,
            },
            3 => EaseShape::Bounce {
                bounces: a,
                restitution: b,
                dir,
            },
            _ => EaseShape::None,
        }
        .cleaned()
    }

    fn dir(self) -> EaseDir {
        match self {
            EaseShape::None => EaseDir::Out,
            EaseShape::Back { dir, .. }
            | EaseShape::Spring { dir, .. }
            | EaseShape::Bounce { dir, .. } => dir,
        }
    }

    /// The "out" form at `u` (0..=1).
    fn out(self, u: f64) -> f64 {
        match self {
            EaseShape::None => u,
            EaseShape::Back { amount, .. } => {
                let s = amount as f64;
                let v = u - 1.0;
                1.0 + (s + 1.0) * v * v * v + s * v * v
            }
            EaseShape::Spring {
                frequency, damping, ..
            } => {
                let w = std::f64::consts::TAU * frequency as f64;
                let z = (damping as f64).clamp(0.0, 1.0);
                // Decay strong enough that a damping of 1 settles without a swing.
                let decay = z * w + 3.0 * z;
                let wd = w * (1.0 - z * z).max(0.0).sqrt();
                let g = |x: f64| (-decay * x).exp() * (wd * x).cos();
                // Corrected so the end is exactly the target.
                1.0 - (g(u) - u * g(1.0))
            }
            EaseShape::Bounce {
                bounces,
                restitution,
                ..
            } => bounce_out(u, bounces.round().max(1.0) as u32, restitution as f64),
        }
    }

    /// The progress (0 at the start of the segment, exactly 1 at its end) at time share `u`.
    pub fn eval(self, u: f64) -> f64 {
        if self == EaseShape::None {
            return u.clamp(0.0, 1.0);
        }
        if u <= 0.0 {
            return 0.0;
        }
        if u >= 1.0 {
            return 1.0;
        }
        let v = match self.dir() {
            EaseDir::Out => self.out(u),
            EaseDir::In => 1.0 - self.out(1.0 - u),
            EaseDir::InOut => {
                if u < 0.5 {
                    0.5 * (1.0 - self.out(1.0 - 2.0 * u))
                } else {
                    0.5 + 0.5 * self.out(2.0 * u - 1.0)
                }
            }
        };
        if v.is_finite() { v } else { u }
    }
}

/// A ball falling from 0 to 1 (a parabola) and bouncing `n` times, each bounce `e` times the
/// speed of the one before; the time is stretched so the last bounce ends at 1.
fn bounce_out(u: f64, n: u32, e: f64) -> f64 {
    // Fall of height 1 takes time 1; bounce k (1-based) takes 2 e^k and rises e^(2k).
    let mut total = 1.0;
    let mut ek = 1.0;
    for _ in 0..n {
        ek *= e;
        total += 2.0 * ek;
    }
    let mut t = u * total;
    if t <= 1.0 {
        return t * t;
    }
    t -= 1.0;
    let mut ek = 1.0;
    for _ in 0..n {
        ek *= e;
        let d = 2.0 * ek;
        if t <= d {
            let x = t - ek;
            return 1.0 - (ek * ek - x * x);
        }
        t -= d;
    }
    1.0
}
