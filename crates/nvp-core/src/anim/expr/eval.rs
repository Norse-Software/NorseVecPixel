//! The evaluator: walks compiled code with values that live on the stack (no allocation).
//! Every number is checked to stay finite, and a step count stops anything unexpectedly long.

use super::compile::{Code, Func, LoopKind, Node, SELF_REF, Var};
use super::noise;
use super::parse::BinOp;
use super::{MAX_LOCALS, MAX_STEPS};
use crate::anim::curve::{self, Key};
use crate::anim::time::Time;

/// A value: a number or a list of 2 to 4 numbers (points, sizes, colours).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct V {
    /// 1 = a number.
    pub n: u8,
    pub v: [f64; 4],
}

impl V {
    pub const ZERO: V = V { n: 1, v: [0.0; 4] };

    pub fn num(x: f64) -> V {
        V {
            n: 1,
            v: [x, 0.0, 0.0, 0.0],
        }
    }

    pub fn of(v: [f64; 4], dims: usize) -> V {
        V {
            n: dims.clamp(1, 4) as u8,
            v,
        }
    }

    fn x(self) -> f64 {
        self.v[0]
    }

    fn len(self) -> usize {
        self.n as usize
    }

    fn map(self, f: impl Fn(f64) -> f64) -> V {
        let mut o = self;
        for i in 0..self.len() {
            o.v[i] = f(self.v[i]);
        }
        o
    }

    /// Bitwise equality (for the cache of unchanged inputs).
    pub fn same(&self, o: &V) -> bool {
        self.n == o.n && (0..4).all(|i| self.v[i].to_bits() == o.v[i].to_bits())
    }
}

pub type R = Result<V, &'static str>;

/// What the code reads from outside.
pub struct Env<'a> {
    /// Seconds at the layer's own time.
    pub t: f64,
    pub fps: f64,
    pub duration: f64,
    pub comp: (f64, f64),
    pub num_layers: f64,
    /// The keyed value of this property.
    pub value: V,
    pub dims: usize,
    /// This property's keys.
    pub keys: &'a [Key],
    pub spatial: bool,
    /// Values of the referenced properties (`Code::refs` order).
    pub refs: &'a [V],
    /// The referenced properties (their keys for `valueAtTime`).
    pub links: &'a [super::plan::Link],
    /// Place (1 = top) and list length of the layers of `Code::layers`.
    pub places: &'a [(f64, f64)],
    pub seed: u64,
    /// The document and plan, for `valueAtTime` and `key` on properties that have expressions
    /// themselves (`None`: their keys only).
    pub world: Option<&'a super::plan::World<'a>>,
}

struct St<'a, 'b> {
    code: &'a Code,
    env: &'a Env<'b>,
    locals: [V; MAX_LOCALS],
    steps: usize,
    seed: u64,
}

pub fn run(code: &Code, env: &Env) -> R {
    let mut st = St {
        code,
        env,
        locals: [V::ZERO; MAX_LOCALS],
        steps: 0,
        seed: env.seed,
    };
    let v = st.node(code.root)?;
    if v.v[..v.len()].iter().all(|x| x.is_finite()) {
        Ok(v)
    } else {
        Err("the result is not a finite number")
    }
}

fn fin(v: V) -> R {
    if v.v[..v.len()].iter().all(|x| x.is_finite()) {
        Ok(v)
    } else {
        Err("a number became too large or undefined")
    }
}

fn truthy(v: V) -> bool {
    v.v[..v.len()].iter().any(|&x| x != 0.0)
}

/// `a op b` element by element; a number and a list mix as the number against every element;
/// two lists of different lengths count missing elements as 0.
fn zip(a: V, b: V, f: impl Fn(f64, f64) -> f64) -> V {
    let n = a.n.max(b.n);
    let mut o = V { n, v: [0.0; 4] };
    for i in 0..n as usize {
        let x = if a.n == 1 { a.v[0] } else { a.v[i] };
        let y = if b.n == 1 { b.v[0] } else { b.v[i] };
        o.v[i] = f(x, y);
    }
    o
}

fn bin(op: BinOp, a: V, b: V) -> R {
    let cmp = |r: bool| Ok(V::num(if r { 1.0 } else { 0.0 }));
    match op {
        BinOp::Add => fin(zip(a, b, |x, y| x + y)),
        BinOp::Sub => fin(zip(a, b, |x, y| x - y)),
        BinOp::Mul => {
            if a.n > 1 && b.n > 1 && a.n != b.n {
                return Err("lists of different lengths cannot be multiplied");
            }
            fin(zip(a, b, |x, y| x * y))
        }
        BinOp::Div => {
            if b.v[..b.len()].contains(&0.0) {
                return Err("division by zero");
            }
            fin(zip(a, b, |x, y| x / y))
        }
        BinOp::Rem => {
            if b.v[..b.len()].contains(&0.0) {
                return Err("remainder of a division by zero");
            }
            fin(zip(a, b, |x, y| x % y))
        }
        BinOp::Pow => fin(zip(a, b, f64::powf)),
        BinOp::Eq => cmp(a.n == b.n && a.v[..a.len()] == b.v[..b.len()]),
        BinOp::Ne => cmp(!(a.n == b.n && a.v[..a.len()] == b.v[..b.len()])),
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            if a.n > 1 || b.n > 1 {
                return Err("only numbers can be compared with < or >");
            }
            let (x, y) = (a.x(), b.x());
            cmp(match op {
                BinOp::Lt => x < y,
                BinOp::Le => x <= y,
                BinOp::Gt => x > y,
                _ => x >= y,
            })
        }
        BinOp::And | BinOp::Or => unreachable_op(),
    }
}

fn unreachable_op() -> R {
    Err("internal: logical operators are evaluated apart")
}

/// Interpolation of `linear`/`ease`: a share 0..1 of the way from `a` to `b`.
fn mix(a: V, b: V, s: f64) -> V {
    zip(a, b, |x, y| x + (y - x) * s)
}

fn ease_curve(f: Func, s: f64) -> f64 {
    let s = s.clamp(0.0, 1.0);
    match f {
        Func::Linear => s,
        Func::Ease => s * s * (3.0 - 2.0 * s),
        Func::EaseIn => s * s * s,
        _ => 1.0 - (1.0 - s).powi(3),
    }
}

impl St<'_, '_> {
    fn step(&mut self) -> Result<(), &'static str> {
        self.steps += 1;
        // Nested evaluations (`valueAtTime` through other expressions) share one budget.
        if self.steps > MAX_STEPS || self.env.world.is_some_and(|w| !w.spend()) {
            Err("the expression takes too many steps")
        } else {
            Ok(())
        }
    }

    fn kid(&self, s: u32, i: u16) -> u32 {
        self.code.kids[s as usize + i as usize]
    }

    fn node(&mut self, i: u32) -> R {
        self.step()?;
        let n = self.code.nodes[i as usize];
        let env = self.env;
        match n {
            Node::Num(x) => Ok(V::num(x)),
            Node::Local(s) => Ok(self.locals[s as usize]),
            Node::Let(s, a) => {
                let v = self.node(a)?;
                self.locals[s as usize] = v;
                Ok(v)
            }
            Node::Seq(s, len) => {
                let mut v = V::ZERO;
                for k in 0..len {
                    v = self.node(self.kid(s, k))?;
                }
                Ok(v)
            }
            Node::List(s, len) => {
                let mut o = V {
                    n: len as u8,
                    v: [0.0; 4],
                };
                for k in 0..len {
                    let x = self.node(self.kid(s, k))?;
                    if x.n != 1 {
                        return Err("a list holds numbers, not lists");
                    }
                    o.v[k as usize] = x.x();
                }
                Ok(o)
            }
            Node::Neg(a) => Ok(self.node(a)?.map(|x| -x)),
            Node::Not(a) => Ok(V::num(if truthy(self.node(a)?) { 0.0 } else { 1.0 })),
            Node::Bin(op, a, b) => {
                let (a, b) = (self.node(a)?, self.node(b)?);
                bin(op, a, b)
            }
            Node::And(a, b) => {
                let a = self.node(a)?;
                if !truthy(a) { Ok(a) } else { self.node(b) }
            }
            Node::Or(a, b) => {
                let a = self.node(a)?;
                if truthy(a) { Ok(a) } else { self.node(b) }
            }
            Node::Cond(c, a, b) => {
                if truthy(self.node(c)?) {
                    self.node(a)
                } else {
                    self.node(b)
                }
            }
            Node::When(c, a) => {
                if truthy(self.node(c)?) {
                    self.node(a)
                } else {
                    Ok(env.value)
                }
            }
            Node::Index(a, i) => {
                let a = self.node(a)?;
                let i = self.node(i)?;
                if i.n != 1 {
                    return Err("an index is a number");
                }
                let k = i.x();
                if k < 0.0 || k.fract() != 0.0 || k as usize >= a.len() {
                    return Err("the index is outside the list");
                }
                Ok(V::num(a.v[k as usize]))
            }
            Node::Comp(a, c) => {
                let a = self.node(a)?;
                if c as usize >= a.len() {
                    return Err("the value has fewer numbers than that");
                }
                Ok(V::num(a.v[c as usize]))
            }
            Node::Var(v) => Ok(V::num(match v {
                Var::Time => env.t,
                Var::Frame => (env.t * env.fps + 1e-9).floor(),
                Var::Fps => env.fps,
                Var::Duration => env.duration,
                Var::FrameDuration => 1.0 / env.fps.max(1e-9),
                Var::Value => return Ok(env.value),
                Var::CompWidth => env.comp.0,
                Var::CompHeight => env.comp.1,
                Var::NumLayers => env.num_layers,
                Var::Pi => std::f64::consts::PI,
                Var::E => std::f64::consts::E,
            })),
            Node::Ref(r) => Ok(if r == SELF_REF {
                env.value
            } else {
                env.refs[r as usize]
            }),
            Node::AtTime(r, a) => {
                let t = self.node(a)?;
                if t.n != 1 {
                    return Err("a time is a number of seconds");
                }
                Ok(self.keyed_at(r, t.x()))
            }
            Node::NumKeys(r) => Ok(V::num(self.keys_of(r).0.len() as f64)),
            Node::KeyValue(r, a) | Node::KeyTime(r, a) => {
                let k = self.node(a)?.x();
                let (keys, dims, _) = self.keys_of(r);
                if k < 1.0 || k.fract() != 0.0 || k as usize > keys.len() {
                    return Err("there is no key with that number");
                }
                let key = keys[k as usize - 1];
                Ok(match n {
                    // Another property's key: its value at that time after its own
                    // expression, when it has one (like `valueAtTime(keyTime(n))`).
                    Node::KeyValue(..) => match self.through_expression(r, key.t.seconds()) {
                        Some(v) => v,
                        None => V::of(key.v, dims),
                    },
                    _ => V::num(key.t.seconds()),
                })
            }
            Node::LayerIndex(l) => Ok(V::num(env.places[l as usize].0)),
            Node::LayerCount(l) => Ok(V::num(env.places[l as usize].1)),
            Node::Call(f, s, len) => {
                let mut a = [V::ZERO; 8];
                for k in 0..len {
                    a[k as usize] = self.node(self.kid(s, k))?;
                }
                call(f, &a[..len as usize])
            }
            Node::Random(site, s, len) => {
                let mut a = [V::ZERO; 2];
                for k in 0..len {
                    a[k as usize] = self.node(self.kid(s, k))?;
                }
                let base = noise::mix(self.seed ^ noise::mix(site as u64 + 1));
                let unit = |d: u64| noise::unit(noise::mix(base ^ d.wrapping_mul(0x9e37)));
                Ok(match len {
                    0 => V::num(unit(0)),
                    1 => {
                        let mut o = a[0];
                        for d in 0..o.len() {
                            o.v[d] = a[0].v[d] * unit(d as u64);
                        }
                        o
                    }
                    _ => {
                        let mut o = zip(a[0], a[1], |_, _| 0.0);
                        for d in 0..o.len() {
                            let lo = if a[0].n == 1 { a[0].v[0] } else { a[0].v[d] };
                            let hi = if a[1].n == 1 { a[1].v[0] } else { a[1].v[d] };
                            o.v[d] = lo + (hi - lo) * unit(d as u64);
                        }
                        o
                    }
                })
            }
            Node::SeedRandom(a) => {
                let v = self.node(a)?;
                self.seed = noise::mix(env.seed ^ v.x().to_bits());
                Ok(v)
            }
            Node::Wiggle(s, len) => {
                let mut a = [V::ZERO; 5];
                for k in 0..len {
                    a[k as usize] = self.node(self.kid(s, k))?;
                }
                let freq = a[0].x();
                let amp = a[1];
                let oct = if len > 2 { a[2].x() } else { 1.0 };
                let mult = if len > 3 {
                    a[3].x().clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let t = if len > 4 { a[4].x() } else { env.t };
                if !(freq.is_finite() && oct.is_finite() && mult.is_finite() && t.is_finite()) {
                    return Err("wiggle() needs finite numbers");
                }
                let oct = oct.clamp(1.0, 8.0) as u32;
                let mut o = env.value;
                for d in 0..o.len() {
                    let w =
                        noise::fractal1(t * freq, self.seed ^ ((d as u64 + 1) * 0x51ed), oct, mult);
                    let am = if amp.n == 1 {
                        amp.v[0]
                    } else {
                        amp.v[d.min(3)]
                    };
                    o.v[d] += am * w;
                    self.steps += oct as usize;
                }
                fin(o)
            }
            Node::Loop(kind, out, nk) => {
                let n = match nk {
                    Some(a) => self.node(a)?.x().max(0.0) as usize,
                    None => 0,
                };
                Ok(self.looped(kind, out, n))
            }
        }
    }

    fn keys_of(&self, r: u16) -> (&[Key], usize, bool) {
        if r == SELF_REF {
            (self.env.keys, self.env.dims, self.env.spatial)
        } else {
            let l = &self.env.links[r as usize];
            (
                l.track.as_ref().map_or(&[][..], |t| &t.keys[..]),
                l.prop.dims(),
                l.prop.spatial(),
            )
        }
    }

    /// The value of another property `r` at `t` seconds worked out by its own expression (and
    /// what that one reads at that time); `None` for this property, a property without an
    /// expression, or when the nesting is too deep.
    fn through_expression(&self, r: u16, t: f64) -> Option<V> {
        if r == SELF_REF {
            return None;
        }
        let w = self.env.world?;
        let l = &self.env.links[r as usize];
        let v = w.value_at(l.dep?, t)?;
        Some(V::of(v, l.prop.dims()))
    }

    /// The value of property `r` at `t` seconds: this property's keys (its value when it has
    /// none), another property's value through its expression when it has one, else its keys.
    fn keyed_at(&self, r: u16, t: f64) -> V {
        if let Some(v) = self.through_expression(r, t) {
            return v;
        }
        let (keys, dims, spatial) = self.keys_of(r);
        match curve::evaluate(keys, Time::from_seconds(t), dims, spatial) {
            Some(v) => V::of(v, dims),
            None => {
                if r == SELF_REF {
                    self.env.value
                } else {
                    self.env.refs[r as usize]
                }
            }
        }
    }

    /// `loopOut` / `loopIn`: the keys of this property repeated after the last key (before the
    /// first), using the last (first) `n` keys, all when 0.
    fn looped(&self, kind: LoopKind, out: bool, n: usize) -> V {
        let keys = self.env.keys;
        let t = self.env.t;
        if keys.len() < 2 {
            return self.env.value;
        }
        let last = keys.len() - 1;
        let span = if n == 0 || n >= keys.len() { last } else { n };
        let (a, b) = if out {
            (keys[last - span].t.seconds(), keys[last].t.seconds())
        } else {
            (keys[0].t.seconds(), keys[span].t.seconds())
        };
        let p = b - a;
        if p <= 0.0 || (out && t <= b) || (!out && t >= a) {
            return self.env.value;
        }
        let at = |s: f64| self.keyed_at(SELF_REF, s);
        match kind {
            LoopKind::Continue => {
                let edge = if out { b } else { a };
                let h = (p * 1e-3).min(1.0 / self.env.fps.max(1.0));
                let (v0, v1) = if out {
                    (at(edge - h), at(edge))
                } else {
                    (at(edge), at(edge + h))
                };
                let vel = zip(v1, v0, |x, y| (x - y) / h);
                let base = if out { v1 } else { v0 };
                zip(base, vel, |x, s| x + s * (t - edge))
            }
            LoopKind::Cycle | LoopKind::Offset | LoopKind::PingPong => {
                let d = if out { t - b } else { a - t };
                let cycles = (d / p).floor();
                let frac = d - cycles * p;
                let local = match kind {
                    LoopKind::PingPong => {
                        let backwards = (cycles as i64) % 2 == 0;
                        if out {
                            if backwards { b - frac } else { a + frac }
                        } else if backwards {
                            a + frac
                        } else {
                            b - frac
                        }
                    }
                    _ => {
                        if out {
                            a + frac
                        } else {
                            b - frac
                        }
                    }
                };
                let v = at(local);
                if kind == LoopKind::Offset {
                    let step = zip(at(b), at(a), |x, y| x - y);
                    let k = cycles + 1.0;
                    if out {
                        zip(v, step, |x, s| x + s * k)
                    } else {
                        zip(v, step, |x, s| x - s * k)
                    }
                } else {
                    v
                }
            }
        }
    }
}

fn num(a: V) -> Result<f64, &'static str> {
    if a.n == 1 {
        Ok(a.x())
    } else {
        Err("this function takes a number, not a list")
    }
}

fn call(f: Func, a: &[V]) -> R {
    use Func::*;
    let one = |g: fn(f64) -> f64| fin(a[0].map(g));
    match f {
        Sin => one(f64::sin),
        Cos => one(f64::cos),
        Tan => one(f64::tan),
        Asin => one(|x| x.clamp(-1.0, 1.0).asin()),
        Acos => one(|x| x.clamp(-1.0, 1.0).acos()),
        Atan => one(f64::atan),
        Atan2 => fin(V::num(num(a[0])?.atan2(num(a[1])?))),
        Sqrt => {
            if a[0].v[..a[0].len()].iter().any(|&x| x < 0.0) {
                return Err("sqrt() of a negative number");
            }
            one(f64::sqrt)
        }
        Pow => fin(zip(a[0], a[1], f64::powf)),
        Exp => one(f64::exp),
        Log => {
            if a[0].v[..a[0].len()].iter().any(|&x| x <= 0.0) {
                return Err("log() of a number that is not above zero");
            }
            one(f64::ln)
        }
        Abs => one(f64::abs),
        Floor => one(f64::floor),
        Ceil => one(f64::ceil),
        Round => {
            if a.len() == 2 {
                let d = num(a[1])?.clamp(0.0, 12.0);
                let m = 10f64.powf(d.round());
                fin(a[0].map(|x| (x * m).round() / m))
            } else {
                one(f64::round)
            }
        }
        Sign => one(|x| {
            if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            }
        }),
        Fract => one(|x| x - x.floor()),
        Mod => {
            if a[1].v[..a[1].len()].contains(&0.0) {
                return Err("mod() by zero");
            }
            fin(zip(a[0], a[1], |x, y| x - y * (x / y).floor()))
        }
        Min | Max => {
            let mut o = a[0];
            for b in &a[1..] {
                o = zip(o, *b, |x, y| if (f == Min) == (y < x) { y } else { x });
            }
            Ok(o)
        }
        Clamp => Ok(zip(zip(a[0], a[1], f64::max), a[2], f64::min)),
        Lerp => {
            let s = num(a[2])?;
            fin(mix(a[0], a[1], s))
        }
        Smoothstep => {
            let (e0, e1, x) = (num(a[0])?, num(a[1])?, num(a[2])?);
            let s = if e1 == e0 {
                if x < e0 { 0.0 } else { 1.0 }
            } else {
                ((x - e0) / (e1 - e0)).clamp(0.0, 1.0)
            };
            Ok(V::num(s * s * (3.0 - 2.0 * s)))
        }
        Hypot => fin(V::num(num(a[0])?.hypot(num(a[1])?))),
        DegToRad => one(f64::to_radians),
        RadToDeg => one(f64::to_degrees),
        Add => bin(BinOp::Add, a[0], a[1]),
        Sub => bin(BinOp::Sub, a[0], a[1]),
        Mul => bin(BinOp::Mul, a[0], a[1]),
        Div => bin(BinOp::Div, a[0], a[1]),
        Length => {
            let v = if a.len() == 2 {
                zip(a[0], a[1], |x, y| x - y)
            } else {
                a[0]
            };
            fin(V::num(
                v.v[..v.len()].iter().map(|x| x * x).sum::<f64>().sqrt(),
            ))
        }
        Normalize => {
            let l = a[0].v[..a[0].len()]
                .iter()
                .map(|x| x * x)
                .sum::<f64>()
                .sqrt();
            if l == 0.0 {
                return Ok(a[0]);
            }
            fin(a[0].map(|x| x / l))
        }
        Dot => {
            let p = zip(a[0], a[1], |x, y| x * y);
            fin(V::num(p.v[..p.len()].iter().sum()))
        }
        Cross => {
            let (u, w) = (a[0], a[1]);
            if u.n == 2 && w.n == 2 {
                return fin(V::num(u.v[0] * w.v[1] - u.v[1] * w.v[0]));
            }
            if u.n != 3 || w.n != 3 {
                return Err("cross() takes two lists of 2 or 3 numbers");
            }
            fin(V {
                n: 3,
                v: [
                    u.v[1] * w.v[2] - u.v[2] * w.v[1],
                    u.v[2] * w.v[0] - u.v[0] * w.v[2],
                    u.v[0] * w.v[1] - u.v[1] * w.v[0],
                    0.0,
                ],
            })
        }
        Rotate => {
            let p = a[0];
            if p.n < 2 {
                return Err("rotate() turns a point of 2 numbers");
            }
            let deg = num(a[1])?;
            let c = if a.len() == 3 {
                a[2]
            } else {
                V { n: 2, v: [0.0; 4] }
            };
            let (s, co) = deg.to_radians().sin_cos();
            let (dx, dy) = (p.v[0] - c.v[0], p.v[1] - c.v[1]);
            let mut o = p;
            o.v[0] = c.v[0] + dx * co - dy * s;
            o.v[1] = c.v[1] + dx * s + dy * co;
            fin(o)
        }
        Linear | Ease | EaseIn | EaseOut => {
            let t = num(a[0])?;
            let (s, lo, hi) = match a.len() {
                3 => (t, a[1], a[2]),
                5 => {
                    let (t0, t1) = (num(a[1])?, num(a[2])?);
                    let s = if t1 == t0 {
                        if t < t0 { 0.0 } else { 1.0 }
                    } else {
                        (t - t0) / (t1 - t0)
                    };
                    (s, a[3], a[4])
                }
                _ => return Err("linear() and ease() take 3 or 5 arguments"),
            };
            fin(mix(lo, hi, ease_curve(f, s)))
        }
        Noise => {
            let p = a[0];
            Ok(V::num(match p.n {
                1 => noise::noise1(p.v[0], 0),
                2 => noise::noise2(p.v[0], p.v[1], 0),
                _ => noise::noise3(p.v[0], p.v[1], p.v[2], 0),
            }))
        }
        HslToRgb => {
            let p = a[0];
            if p.n < 3 {
                return Err("hslToRgb() takes [hue, saturation, lightness, alpha]");
            }
            let (r, g, b) = hsl(p.v[0], p.v[1], p.v[2]);
            Ok(V {
                n: 4,
                v: [r, g, b, if p.n == 4 { p.v[3] } else { 1.0 }],
            })
        }
        Rgb => {
            let mut o = V {
                n: 4,
                v: [num(a[0])?, num(a[1])?, num(a[2])?, 1.0],
            };
            if a.len() == 4 {
                o.v[3] = num(a[3])?;
            }
            fin(o)
        }
    }
}

/// Hue (0..1 of a turn), saturation and lightness (0..1) to red, green and blue (0..1).
fn hsl(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = h - h.floor();
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let f = |t: f64| {
        let t = t - t.floor();
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}
