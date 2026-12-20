//! From the tree to `Code`: a flat list of nodes with every name decided. Property and layer
//! references are collected in tables (`refs`, `layers`) that are tied to a document later
//! (`plan.rs`), so compiled code can be shared by every document and kept in a cache.

use super::parse::{BinOp, Ex, Pos, Stmt};
use super::{ExprError, MAX_LOCALS, MAX_NODES, MAX_TREE};
use crate::anim::Prop;

/// A built-in value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Var {
    Time,
    Frame,
    Fps,
    Duration,
    FrameDuration,
    Value,
    CompWidth,
    CompHeight,
    NumLayers,
    Pi,
    E,
}

/// Which layer a reference is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerSel {
    This,
    /// The group holding this layer.
    Parent,
    Name(String),
    /// Number n from the top of this layer's list (1 = top).
    Abs(i64),
    /// `index + n`: n places below this layer in its list.
    Rel(i64),
}

/// A property of a layer the code reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefSpec {
    /// Index into `Code::layers`.
    pub layer: u16,
    pub prop: Prop,
}

/// The reference slot that means "this property" (its keyed value).
pub const SELF_REF: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopKind {
    Cycle,
    PingPong,
    Offset,
    Continue,
}

macro_rules! funcs {
    ($($v:ident $name:literal $lo:literal $hi:literal),* $(,)?) => {
        /// The functions, with their names and number of arguments.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Func { $($v),* }
        impl Func {
            pub const ALL: &'static [Func] = &[$(Func::$v),*];
            pub fn name(self) -> &'static str { match self { $(Func::$v => $name),* } }
            pub fn arity(self) -> (usize, usize) { match self { $(Func::$v => ($lo, $hi)),* } }
        }
    };
}

funcs! {
    Sin "sin" 1 1, Cos "cos" 1 1, Tan "tan" 1 1, Asin "asin" 1 1, Acos "acos" 1 1,
    Atan "atan" 1 1, Atan2 "atan2" 2 2, Sqrt "sqrt" 1 1, Pow "pow" 2 2, Exp "exp" 1 1,
    Log "log" 1 1, Abs "abs" 1 1, Floor "floor" 1 1, Ceil "ceil" 1 1, Round "round" 1 2,
    Sign "sign" 1 1, Fract "fract" 1 1, Mod "mod" 2 2, Min "min" 1 8, Max "max" 1 8,
    Clamp "clamp" 3 3, Lerp "lerp" 3 3, Smoothstep "smoothstep" 3 3, Hypot "hypot" 2 2,
    DegToRad "degreesToRadians" 1 1, RadToDeg "radiansToDegrees" 1 1,
    Add "add" 2 2, Sub "sub" 2 2, Mul "mul" 2 2, Div "div" 2 2, Length "length" 1 2,
    Normalize "normalize" 1 1, Dot "dot" 2 2, Cross "cross" 2 2, Rotate "rotate" 2 3,
    Linear "linear" 3 5, Ease "ease" 3 5, EaseIn "easeIn" 3 5, EaseOut "easeOut" 3 5,
    Noise "noise" 1 1, HslToRgb "hslToRgb" 1 1, Rgb "rgb" 3 4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Node {
    Num(f64),
    Local(u8),
    Let(u8, u32),
    /// Statements: children at `kids[start..start + len]`; the value is the last one's.
    Seq(u32, u16),
    List(u32, u16),
    Neg(u32),
    Not(u32),
    Bin(BinOp, u32, u32),
    And(u32, u32),
    Or(u32, u32),
    Cond(u32, u32, u32),
    /// `if` without `else`: the keyed value when the condition is false.
    When(u32, u32),
    Index(u32, u32),
    Comp(u32, u8),
    Var(Var),
    /// The value of a referenced property (slot in `refs`, or `SELF_REF`).
    Ref(u16),
    /// The keyed value of a referenced property at a time (seconds).
    AtTime(u16, u32),
    NumKeys(u16),
    KeyValue(u16, u32),
    KeyTime(u16, u32),
    /// Place (1 = top) of a layer (slot in `layers`) in its list, and the list's length.
    LayerIndex(u16),
    LayerCount(u16),
    Call(Func, u32, u16),
    /// `random(...)`: call site, arguments.
    Random(u32, u32, u16),
    /// `wiggle(freq, amp, octaves, amp_mult, t)`.
    Wiggle(u32, u16),
    Loop(LoopKind, bool, Option<u32>),
    SeedRandom(u32),
}

/// Compiled code of one expression.
#[derive(Clone, Debug, Default)]
pub struct Code {
    pub nodes: Vec<Node>,
    pub kids: Vec<u32>,
    pub root: u32,
    pub refs: Vec<RefSpec>,
    pub layers: Vec<LayerSel>,
    pub locals: u8,
    /// Whether the value can change with time alone (time, frame, wiggle, loops, keys at a
    /// time): such code is never skipped while scrubbing.
    pub uses_time: bool,
}

struct C<'a> {
    code: Code,
    /// Local names: value slot, or a layer (`let l = layer("A")`).
    names: Vec<(String, Local)>,
    /// The property the expression is on.
    own: Prop,
    sites: u32,
    _src: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Local {
    Slot(u8),
    Layer(u16),
}

fn at(p: Pos, msg: impl Into<String>) -> ExprError {
    ExprError {
        line: p.line,
        col: p.col,
        msg: msg.into(),
    }
}

/// The property names of a layer, as written after a dot.
pub const PROP_NAMES: &[(&str, Prop)] = &[
    ("position", Prop::Position),
    ("anchor", Prop::Anchor),
    ("anchorPoint", Prop::Anchor),
    ("scale", Prop::Scale),
    ("rotation", Prop::Rotation),
    ("skew", Prop::Skew),
    ("opacity", Prop::Opacity),
    ("fillOpacity", Prop::FillOpacity),
];

fn prop_name(s: &str) -> Option<Prop> {
    PROP_NAMES.iter().find(|(n, _)| *n == s).map(|(_, p)| *p)
}

pub fn compile(body: &[Stmt], own: Prop, src: &str) -> Result<Code, ExprError> {
    let mut c = C {
        code: Code::default(),
        names: Vec::new(),
        own,
        sites: 0,
        _src: src,
    };
    let root = c.stmts(body)?;
    c.code.root = root;
    let depth = tree_depth(&c.code);
    if depth > MAX_TREE {
        return Err(ExprError {
            line: 1,
            col: 1,
            msg: format!("the expression is too deeply built ({depth} levels)"),
        });
    }
    Ok(c.code)
}

/// How deep the tree is (no recursion: evaluated over the flat list, children come first).
fn tree_depth(code: &Code) -> usize {
    let mut d = vec![1usize; code.nodes.len()];
    for i in 0..code.nodes.len() {
        let mut m = 0;
        for k in children(code, i) {
            m = m.max(d[k as usize]);
        }
        d[i] = m + 1;
    }
    d.get(code.root as usize).copied().unwrap_or(1)
}

/// The children of node i (they always come before it in the list).
pub fn children(code: &Code, i: usize) -> Vec<u32> {
    let k = |s: u32, n: u16| code.kids[s as usize..s as usize + n as usize].to_vec();
    match code.nodes[i] {
        Node::Let(_, a) | Node::Neg(a) | Node::Not(a) | Node::Comp(a, _) | Node::SeedRandom(a) => {
            vec![a]
        }
        Node::AtTime(_, a) | Node::KeyValue(_, a) | Node::KeyTime(_, a) => vec![a],
        Node::Bin(_, a, b)
        | Node::And(a, b)
        | Node::Or(a, b)
        | Node::When(a, b)
        | Node::Index(a, b) => vec![a, b],
        Node::Cond(a, b, c) => vec![a, b, c],
        Node::Seq(s, n) | Node::List(s, n) | Node::Call(_, s, n) | Node::Wiggle(s, n) => k(s, n),
        Node::Random(_, s, n) => k(s, n),
        Node::Loop(_, _, Some(a)) => vec![a],
        _ => Vec::new(),
    }
}

impl C<'_> {
    fn push(&mut self, n: Node) -> Result<u32, ExprError> {
        if self.code.nodes.len() >= MAX_NODES {
            return Err(ExprError {
                line: 1,
                col: 1,
                msg: "the expression is too long".into(),
            });
        }
        self.code.nodes.push(n);
        Ok((self.code.nodes.len() - 1) as u32)
    }

    fn kids(&mut self, ids: &[u32]) -> (u32, u16) {
        let s = self.code.kids.len() as u32;
        self.code.kids.extend_from_slice(ids);
        (s, ids.len() as u16)
    }

    fn stmts(&mut self, body: &[Stmt]) -> Result<u32, ExprError> {
        let mut ids = Vec::with_capacity(body.len());
        for s in body {
            ids.push(self.stmt(s)?);
        }
        if ids.len() == 1 {
            return Ok(ids[0]);
        }
        let (s, n) = self.kids(&ids);
        self.push(Node::Seq(s, n))
    }

    fn stmt(&mut self, s: &Stmt) -> Result<u32, ExprError> {
        match s {
            Stmt::Expr(e) => self.ex(e),
            Stmt::Let(name, e, pos) => {
                if is_builtin_name(name) {
                    return Err(at(
                        *pos,
                        format!("'{name}' is a built-in name and cannot be set"),
                    ));
                }
                // A layer kept in a name is decided now.
                if let Some(l) = self.layer_of(e)? {
                    self.bind(name, Local::Layer(l));
                    return self.push(Node::Num(0.0));
                }
                let v = self.ex(e)?;
                let slot = match self.lookup(name) {
                    Some(Local::Slot(s)) => s,
                    _ => {
                        if self.code.locals as usize >= MAX_LOCALS {
                            return Err(at(*pos, "too many names"));
                        }
                        let s = self.code.locals;
                        self.code.locals += 1;
                        self.bind(name, Local::Slot(s));
                        s
                    }
                };
                self.push(Node::Let(slot, v))
            }
            Stmt::If(c, a, b) => {
                let c = self.ex(c)?;
                let a = self.stmts(a)?;
                match b {
                    Some(b) => {
                        let b = self.stmts(b)?;
                        self.push(Node::Cond(c, a, b))
                    }
                    None => self.push(Node::When(c, a)),
                }
            }
        }
    }

    fn bind(&mut self, name: &str, l: Local) {
        self.names.retain(|(n, _)| n != name);
        self.names.push((name.to_string(), l));
    }

    fn lookup(&self, name: &str) -> Option<Local> {
        self.names
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, l)| *l)
    }

    fn layer_slot(&mut self, sel: LayerSel) -> u16 {
        if let Some(i) = self.code.layers.iter().position(|l| *l == sel) {
            return i as u16;
        }
        self.code.layers.push(sel);
        (self.code.layers.len() - 1) as u16
    }

    fn ref_slot(&mut self, layer: u16, prop: Prop) -> Result<u16, ExprError> {
        // This layer's own property is the keyed value.
        if self.code.layers[layer as usize] == LayerSel::This && prop == self.own {
            return Ok(super::compile::SELF_REF);
        }
        let r = RefSpec { layer, prop };
        if let Some(i) = self.code.refs.iter().position(|x| *x == r) {
            return Ok(i as u16);
        }
        if self.code.refs.len() >= super::MAX_REFS {
            return Err(ExprError {
                line: 1,
                col: 1,
                msg: "the expression reads too many properties".into(),
            });
        }
        self.code.refs.push(r);
        Ok((self.code.refs.len() - 1) as u16)
    }

    /// The layer an expression names, when it is one.
    fn layer_of(&mut self, e: &Ex) -> Result<Option<u16>, ExprError> {
        Ok(match e {
            Ex::Name(n, _) if n == "thisLayer" => Some(self.layer_slot(LayerSel::This)),
            Ex::Name(n, _) => match self.lookup(n) {
                Some(Local::Layer(l)) => Some(l),
                _ => None,
            },
            Ex::Member(base, m, _) if m == "parent" => match self.layer_of(base)? {
                Some(l) if self.code.layers[l as usize] == LayerSel::This => {
                    Some(self.layer_slot(LayerSel::Parent))
                }
                Some(_) => {
                    return Err(at(pos_of(e), "only thisLayer.parent can be used"));
                }
                None => None,
            },
            Ex::Call(f, args, pos) => {
                let is_layer = match f.as_ref() {
                    Ex::Name(n, _) => n == "layer",
                    Ex::Member(b, n, _) => {
                        n == "layer"
                            && matches!(b.as_ref(), Ex::Name(c, _) if c == "comp" || c == "thisComp")
                    }
                    _ => false,
                };
                if !is_layer {
                    return Ok(None);
                }
                if args.len() != 1 {
                    return Err(at(*pos, "layer() takes one name in quotes or a number"));
                }
                let sel = match &args[0] {
                    Ex::Str(s, _) => LayerSel::Name(s.clone()),
                    Ex::Num(v) => LayerSel::Abs(*v as i64),
                    other => match index_offset(other) {
                        Some(k) => LayerSel::Rel(k),
                        None => {
                            return Err(at(
                                *pos,
                                "layer() takes a name in quotes, a number, or index + a number",
                            ));
                        }
                    },
                };
                Some(self.layer_slot(sel))
            }
            _ => None,
        })
    }

    /// The property an expression names, when it is one.
    fn prop_of(&mut self, e: &Ex) -> Result<Option<u16>, ExprError> {
        Ok(match e {
            Ex::Name(n, _) if n == "thisProperty" => Some(SELF_REF),
            Ex::Name(n, _) if self.lookup(n).is_none() => match prop_name(n) {
                Some(p) => {
                    let l = self.layer_slot(LayerSel::This);
                    Some(self.ref_slot(l, p)?)
                }
                None => None,
            },
            Ex::Member(base, m, pos) => {
                let Some(l) = self.layer_of(base)? else {
                    return Ok(None);
                };
                match prop_name(m) {
                    Some(p) => Some(self.ref_slot(l, p)?),
                    None if matches!(m.as_str(), "index" | "count" | "parent" | "prop") => None,
                    None => return Err(at(*pos, format!("a layer has no property '{m}'"))),
                }
            }
            Ex::Call(f, args, pos) => {
                let Ex::Member(base, m, _) = f.as_ref() else {
                    return Ok(None);
                };
                if m != "prop" {
                    return Ok(None);
                }
                let Some(l) = self.layer_of(base)? else {
                    return Ok(None);
                };
                let id = match args.as_slice() {
                    [Ex::Str(s, _)] => s.clone(),
                    _ => return Err(at(*pos, "prop() takes a property id in quotes")),
                };
                let Some(p) = Prop::parse(&id) else {
                    return Err(at(*pos, format!("'{id}' is not a property id")));
                };
                Some(self.ref_slot(l, p)?)
            }
            _ => None,
        })
    }

    fn ex(&mut self, e: &Ex) -> Result<u32, ExprError> {
        if let Some(r) = self.prop_of(e)? {
            return self.push(Node::Ref(r));
        }
        match e {
            Ex::Num(v) => self.push(Node::Num(*v)),
            Ex::Str(_, pos) => Err(at(
                *pos,
                "a text in quotes can only name a layer or a property",
            )),
            Ex::Name(n, pos) => self.name(n, *pos),
            Ex::List(items, pos) => {
                if items.is_empty() || items.len() > 4 {
                    return Err(at(*pos, "a list holds 1 to 4 numbers"));
                }
                let ids = items
                    .iter()
                    .map(|x| self.ex(x))
                    .collect::<Result<Vec<_>, _>>()?;
                let (s, n) = self.kids(&ids);
                self.push(Node::List(s, n))
            }
            Ex::Neg(a) => {
                let a = self.ex(a)?;
                self.push(Node::Neg(a))
            }
            Ex::Not(a) => {
                let a = self.ex(a)?;
                self.push(Node::Not(a))
            }
            Ex::Bin(op, a, b, _) => {
                let (a, b) = (self.ex(a)?, self.ex(b)?);
                self.push(match op {
                    BinOp::And => Node::And(a, b),
                    BinOp::Or => Node::Or(a, b),
                    _ => Node::Bin(*op, a, b),
                })
            }
            Ex::Cond(c, a, b) => {
                let (c, a, b) = (self.ex(c)?, self.ex(a)?, self.ex(b)?);
                self.push(Node::Cond(c, a, b))
            }
            Ex::Index(a, i, _) => {
                let (a, i) = (self.ex(a)?, self.ex(i)?);
                self.push(Node::Index(a, i))
            }
            Ex::Member(base, m, pos) => self.member(base, m, *pos),
            Ex::Call(f, args, pos) => self.call(f, args, *pos),
        }
    }

    fn name(&mut self, n: &str, pos: Pos) -> Result<u32, ExprError> {
        if let Some(l) = self.lookup(n) {
            return match l {
                Local::Slot(s) => self.push(Node::Local(s)),
                Local::Layer(_) => Err(at(
                    pos,
                    format!("'{n}' is a layer; use one of its properties"),
                )),
            };
        }
        let v = match n {
            "time" => Var::Time,
            "frame" => Var::Frame,
            "fps" => Var::Fps,
            "duration" => Var::Duration,
            "frameDuration" => Var::FrameDuration,
            "value" => Var::Value,
            "PI" => Var::Pi,
            "E" => Var::E,
            "index" => {
                let l = self.layer_slot(LayerSel::This);
                return self.push(Node::LayerIndex(l));
            }
            "count" => {
                let l = self.layer_slot(LayerSel::This);
                return self.push(Node::LayerCount(l));
            }
            "numKeys" => return self.push(Node::NumKeys(SELF_REF)),
            "thisLayer" | "comp" | "thisComp" => {
                return Err(at(pos, format!("'{n}' needs a property after a dot")));
            }
            _ => return Err(at(pos, format!("'{n}' is not a known name"))),
        };
        if matches!(v, Var::Time | Var::Frame) {
            self.code.uses_time = true;
        }
        self.push(Node::Var(v))
    }

    fn member(&mut self, base: &Ex, m: &str, pos: Pos) -> Result<u32, ExprError> {
        // comp.width ...
        if let Ex::Name(c, _) = base
            && (c == "comp" || c == "thisComp")
        {
            let v = match m {
                "width" => Var::CompWidth,
                "height" => Var::CompHeight,
                "duration" => Var::Duration,
                "fps" | "frameRate" => Var::Fps,
                "frameDuration" => Var::FrameDuration,
                "numLayers" => Var::NumLayers,
                _ => return Err(at(pos, format!("the comp has no '{m}'"))),
            };
            return self.push(Node::Var(v));
        }
        if let Some(l) = self.layer_of(base)? {
            return match m {
                "index" => self.push(Node::LayerIndex(l)),
                "count" => self.push(Node::LayerCount(l)),
                _ => Err(at(pos, format!("a layer has no '{m}'"))),
            };
        }
        if let Some(r) = self.prop_of(base)?
            && m == "numKeys"
        {
            return self.push(Node::NumKeys(r));
        }
        let comp = match m {
            "x" | "r" | "width" => 0,
            "y" | "g" | "height" => 1,
            "z" | "b" => 2,
            "w" | "a" => 3,
            _ => return Err(at(pos, format!("'{m}' is not known after a dot"))),
        };
        let a = self.ex(base)?;
        self.push(Node::Comp(a, comp))
    }

    fn args(&mut self, args: &[Ex]) -> Result<(u32, u16), ExprError> {
        let ids = args
            .iter()
            .map(|x| self.ex(x))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.kids(&ids))
    }

    fn call(&mut self, f: &Ex, args: &[Ex], _at: Pos) -> Result<u32, ExprError> {
        // Mistakes are shown at the function's name.
        let pos = pos_of(f);
        if args.len() > 8 {
            return Err(at(pos, "too many arguments"));
        }
        // Methods of properties: p.valueAtTime(t), p.key(n), p.keyTime(n).
        if let Ex::Member(base, m, _) = f
            && matches!(m.as_str(), "valueAtTime" | "key" | "keyTime")
        {
            let Some(r) = self.prop_of(base)? else {
                return Err(at(pos, format!("{m}() belongs to a property")));
            };
            return self.prop_method(r, m, args, pos);
        }
        let Ex::Name(name, _) = f else {
            return Err(at(pos, "only named functions can be called"));
        };
        match name.as_str() {
            "valueAtTime" | "key" | "keyTime" => {
                return self.prop_method(SELF_REF, name, args, pos);
            }
            "random" => {
                if args.len() > 2 {
                    return Err(at(pos, "random() takes up to two arguments"));
                }
                let site = self.sites;
                self.sites += 1;
                let (s, n) = self.args(args)?;
                return self.push(Node::Random(site, s, n));
            }
            "seedRandom" => {
                if args.len() != 1 {
                    return Err(at(pos, "seedRandom() takes one number"));
                }
                let a = self.ex(&args[0])?;
                return self.push(Node::SeedRandom(a));
            }
            "wiggle" => {
                if !(2..=5).contains(&args.len()) {
                    return Err(at(
                        pos,
                        "wiggle() takes 2 to 5 arguments: frequency, amount, octaves, amount per octave, time",
                    ));
                }
                self.code.uses_time = true;
                let (s, n) = self.args(args)?;
                return self.push(Node::Wiggle(s, n));
            }
            "loopOut" | "loopIn" => {
                if args.len() > 2 {
                    return Err(at(
                        pos,
                        format!("{name}() takes a kind in quotes and a number of keys"),
                    ));
                }
                let kind = match args.first() {
                    None => LoopKind::Cycle,
                    Some(Ex::Str(s, p)) => match s.as_str() {
                        "cycle" => LoopKind::Cycle,
                        "pingpong" => LoopKind::PingPong,
                        "offset" => LoopKind::Offset,
                        "continue" => LoopKind::Continue,
                        _ => {
                            return Err(at(
                                *p,
                                "the kind is \"cycle\", \"pingpong\", \"offset\" or \"continue\"",
                            ));
                        }
                    },
                    Some(_) => return Err(at(pos, "the kind of loop is a word in quotes")),
                };
                let n = match args.get(1) {
                    Some(a) => Some(self.ex(a)?),
                    None => None,
                };
                self.code.uses_time = true;
                return self.push(Node::Loop(kind, name == "loopOut", n));
            }
            _ => {}
        }
        let Some(func) = Func::ALL.iter().copied().find(|f| f.name() == name) else {
            return Err(at(pos, format!("'{name}' is not a known function")));
        };
        let (lo, hi) = func.arity();
        if args.len() < lo || args.len() > hi {
            let want = if lo == hi {
                format!("{lo}")
            } else {
                format!("{lo} to {hi}")
            };
            return Err(at(
                pos,
                format!("{name}() takes {want} arguments, not {}", args.len()),
            ));
        }
        let (s, n) = self.args(args)?;
        self.push(Node::Call(func, s, n))
    }

    fn prop_method(&mut self, r: u16, m: &str, args: &[Ex], pos: Pos) -> Result<u32, ExprError> {
        if args.len() != 1 {
            return Err(at(pos, format!("{m}() takes one argument")));
        }
        let a = self.ex(&args[0])?;
        self.code.uses_time |= m == "valueAtTime";
        self.push(match m {
            "valueAtTime" => Node::AtTime(r, a),
            "key" => Node::KeyValue(r, a),
            _ => Node::KeyTime(r, a),
        })
    }
}

fn pos_of(e: &Ex) -> Pos {
    match e {
        Ex::Str(_, p)
        | Ex::Name(_, p)
        | Ex::List(_, p)
        | Ex::Bin(_, _, _, p)
        | Ex::Call(_, _, p)
        | Ex::Member(_, _, p)
        | Ex::Index(_, _, p) => *p,
        Ex::Neg(a) | Ex::Not(a) => pos_of(a),
        Ex::Cond(a, _, _) => pos_of(a),
        Ex::Num(_) => Pos { line: 1, col: 1 },
    }
}

/// `index`, `index + n`, `index - n` as the offset n.
fn index_offset(e: &Ex) -> Option<i64> {
    match e {
        Ex::Name(n, _) if n == "index" => Some(0),
        Ex::Bin(BinOp::Add, a, b, _) => match (a.as_ref(), b.as_ref()) {
            (Ex::Name(n, _), Ex::Num(k)) | (Ex::Num(k), Ex::Name(n, _)) if n == "index" => {
                Some(*k as i64)
            }
            _ => None,
        },
        Ex::Bin(BinOp::Sub, a, b, _) => match (a.as_ref(), b.as_ref()) {
            (Ex::Name(n, _), Ex::Num(k)) if n == "index" => Some(-(*k as i64)),
            _ => None,
        },
        _ => None,
    }
}

fn is_builtin_name(n: &str) -> bool {
    matches!(
        n,
        "time"
            | "frame"
            | "fps"
            | "duration"
            | "frameDuration"
            | "value"
            | "index"
            | "count"
            | "thisLayer"
            | "thisComp"
            | "comp"
            | "thisProperty"
            | "PI"
            | "E"
            | "numKeys"
    ) || prop_name(n).is_some()
}
