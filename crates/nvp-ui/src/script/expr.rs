//! Expressions of scripts: a small, pure language over JSON values (numbers, texts, lists,
//! objects, true, false, null). No I/O, no loops of its own (only bounded list functions), a
//! fixed set of functions, a depth limit when parsing and a step count when evaluating, so a
//! hostile expression can neither hang nor blow the stack.
//!
//! Grammar (lowest precedence first): `a || b` (also `or`), `a && b` (also `and`),
//! `== != < <= > >=`, `+ -`, `* / %`, unary `-` and `!` (also `not`), then `a.field`,
//! `a[index]`, and primaries: numbers, `'text'` or `"text"`, `true`, `false`, `null`, variable
//! names, `name(args)`, `(expr)`, `[a, b, ...]`.

use serde_json::{Map, Value, json};

/// The longest expression text.
pub const MAX_EXPR_CHARS: usize = 4000;
/// How deeply an expression may nest.
pub const MAX_EXPR_DEPTH: usize = 64;
/// The longest text a script may make.
pub const MAX_TEXT: usize = 1 << 20;
/// The longest list a script may make.
pub const MAX_LIST: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// The functions a script can call. Chosen when the expression is read, so an unknown name is
/// a mistake found before anything runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Func {
    Len,
    Abs,
    Floor,
    Ceil,
    Round,
    Sqrt,
    Sin,
    Cos,
    Atan2,
    Pi,
    Min,
    Max,
    Str,
    Num,
    Int,
    Range,
    Keys,
    Contains,
    Join,
    Split,
    Append,
    Get,
    Hex,
    Rand,
    Upper,
    Lower,
}

impl Func {
    const ALL: [(&'static str, Func); 26] = [
        ("len", Func::Len),
        ("abs", Func::Abs),
        ("floor", Func::Floor),
        ("ceil", Func::Ceil),
        ("round", Func::Round),
        ("sqrt", Func::Sqrt),
        ("sin", Func::Sin),
        ("cos", Func::Cos),
        ("atan2", Func::Atan2),
        ("pi", Func::Pi),
        ("min", Func::Min),
        ("max", Func::Max),
        ("str", Func::Str),
        ("num", Func::Num),
        ("int", Func::Int),
        ("range", Func::Range),
        ("keys", Func::Keys),
        ("contains", Func::Contains),
        ("join", Func::Join),
        ("split", Func::Split),
        ("append", Func::Append),
        ("get", Func::Get),
        ("hex", Func::Hex),
        ("rand", Func::Rand),
        ("upper", Func::Upper),
        ("lower", Func::Lower),
    ];

    fn by_name(name: &str) -> Option<Func> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    }

    /// The names, for help texts and errors.
    pub fn names() -> impl Iterator<Item = &'static str> {
        Self::ALL.iter().map(|(n, _)| *n)
    }

    /// How many arguments it takes: (least, most).
    fn arity(self) -> (usize, usize) {
        match self {
            Func::Pi => (0, 0),
            Func::Len
            | Func::Abs
            | Func::Floor
            | Func::Ceil
            | Func::Sqrt
            | Func::Sin
            | Func::Cos
            | Func::Str
            | Func::Num
            | Func::Int
            | Func::Keys
            | Func::Upper
            | Func::Lower => (1, 1),
            Func::Round | Func::Rand => (1, 2),
            Func::Atan2 | Func::Contains | Func::Join | Func::Split | Func::Append => (2, 2),
            Func::Get => (2, 3),
            Func::Range | Func::Hex => (1, 4),
            Func::Min | Func::Max => (1, 64),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Lit(Value),
    Var(String),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
    List(Vec<Expr>),
}

/// Words that cannot be variable names.
pub const KEYWORDS: [&str; 6] = ["true", "false", "null", "and", "or", "not"];

/// True for a valid variable name: a letter or `_`, then letters, digits or `_`, at most 40.
pub fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= 40
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&s)
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit()
            || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit))
        {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text: String = chars[start..i].iter().collect();
            let n: f64 = text
                .parse()
                .map_err(|_| format!("\"{text}\" is not a number"))?;
            if !n.is_finite() {
                return Err(format!("\"{text}\" is too big"));
            }
            out.push(Tok::Num(n));
        } else if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            let mut s = String::new();
            loop {
                let Some(&d) = chars.get(i) else {
                    return Err("a text is not closed with its quote".into());
                };
                i += 1;
                if d == quote {
                    break;
                }
                if d == '\\' {
                    let Some(&e) = chars.get(i) else {
                        return Err("a text ends with \\".into());
                    };
                    i += 1;
                    s.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                } else {
                    s.push(d);
                }
            }
            out.push(Tok::Str(s));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
        } else {
            let two: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = ["||", "&&", "==", "!=", "<=", ">="]
                .into_iter()
                .find(|o| two == *o);
            if let Some(op) = op {
                out.push(Tok::Op(op));
                i += 2;
                continue;
            }
            let op = match c {
                '+' => "+",
                '-' => "-",
                '*' => "*",
                '/' => "/",
                '%' => "%",
                '<' => "<",
                '>' => ">",
                '!' => "!",
                '(' => "(",
                ')' => ")",
                '[' => "[",
                ']' => "]",
                ',' => ",",
                '.' => ".",
                other => return Err(format!("\"{other}\" cannot be used in an expression")),
            };
            out.push(Tok::Op(op));
            i += 1;
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(o)) if o == w)
    }

    fn expect(&mut self, op: &str) -> Result<(), String> {
        if self.is_op(op) {
            self.at += 1;
            Ok(())
        } else {
            Err(format!("\"{op}\" is missing"))
        }
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_EXPR_DEPTH {
            Err(format!(
                "the expression nests more than {MAX_EXPR_DEPTH} levels deep"
            ))
        } else {
            Ok(())
        }
    }

    fn expr(&mut self) -> Result<Expr, String> {
        self.deeper()?;
        let r = self.or();
        self.depth -= 1;
        r
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut a = self.and()?;
        while self.is_op("||") || self.is_word("or") {
            self.at += 1;
            let b = self.and()?;
            a = Expr::Binary(BinOp::Or, Box::new(a), Box::new(b));
        }
        Ok(a)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut a = self.cmp()?;
        while self.is_op("&&") || self.is_word("and") {
            self.at += 1;
            let b = self.cmp()?;
            a = Expr::Binary(BinOp::And, Box::new(a), Box::new(b));
        }
        Ok(a)
    }

    fn cmp(&mut self) -> Result<Expr, String> {
        let a = self.add()?;
        let op = match self.peek() {
            Some(Tok::Op("==")) => BinOp::Eq,
            Some(Tok::Op("!=")) => BinOp::Ne,
            Some(Tok::Op("<")) => BinOp::Lt,
            Some(Tok::Op("<=")) => BinOp::Le,
            Some(Tok::Op(">")) => BinOp::Gt,
            Some(Tok::Op(">=")) => BinOp::Ge,
            _ => return Ok(a),
        };
        self.at += 1;
        let b = self.add()?;
        Ok(Expr::Binary(op, Box::new(a), Box::new(b)))
    }

    fn add(&mut self) -> Result<Expr, String> {
        let mut a = self.mul()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("+")) => BinOp::Add,
                Some(Tok::Op("-")) => BinOp::Sub,
                _ => return Ok(a),
            };
            self.at += 1;
            let b = self.mul()?;
            a = Expr::Binary(op, Box::new(a), Box::new(b));
        }
    }

    fn mul(&mut self) -> Result<Expr, String> {
        let mut a = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("*")) => BinOp::Mul,
                Some(Tok::Op("/")) => BinOp::Div,
                Some(Tok::Op("%")) => BinOp::Rem,
                _ => return Ok(a),
            };
            self.at += 1;
            let b = self.unary()?;
            a = Expr::Binary(op, Box::new(a), Box::new(b));
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        let op = if self.is_op("-") {
            Some(UnOp::Neg)
        } else if self.is_op("!") || self.is_word("not") {
            Some(UnOp::Not)
        } else {
            None
        };
        if let Some(op) = op {
            self.at += 1;
            self.deeper()?;
            let e = self.unary();
            self.depth -= 1;
            return Ok(Expr::Unary(op, Box::new(e?)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.primary()?;
        let mut links = 0;
        loop {
            if self.is_op(".") {
                self.at += 1;
                match self.peek().cloned() {
                    Some(Tok::Ident(f)) => {
                        self.at += 1;
                        e = Expr::Field(Box::new(e), f);
                    }
                    _ => return Err("a field name must follow \".\"".into()),
                }
            } else if self.is_op("[") {
                self.at += 1;
                let i = self.expr()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(i));
            } else {
                return Ok(e);
            }
            links += 1;
            if links > MAX_EXPR_DEPTH {
                return Err("too many fields and indexes in a row".into());
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let Some(tok) = self.peek().cloned() else {
            return Err("the expression ends too early".into());
        };
        self.at += 1;
        match tok {
            Tok::Num(n) => Ok(Expr::Lit(number(n)?)),
            Tok::Str(s) => Ok(Expr::Lit(Value::String(s))),
            Tok::Ident(w) => match w.as_str() {
                "true" => Ok(Expr::Lit(Value::Bool(true))),
                "false" => Ok(Expr::Lit(Value::Bool(false))),
                "null" => Ok(Expr::Lit(Value::Null)),
                _ if self.is_op("(") => {
                    let f = Func::by_name(&w).ok_or_else(|| {
                        format!(
                            "there is no function {w}; the functions are {}",
                            Func::names().collect::<Vec<_>>().join(", ")
                        )
                    })?;
                    self.at += 1;
                    let args = self.list_until(")")?;
                    let (lo, hi) = f.arity();
                    if args.len() < lo || args.len() > hi {
                        return Err(format!("{w} takes {lo} to {hi} values, not {}", args.len()));
                    }
                    Ok(Expr::Call(f, args))
                }
                _ if is_name(&w) => Ok(Expr::Var(w)),
                _ => Err(format!("\"{w}\" cannot be used here")),
            },
            Tok::Op("(") => {
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Op("[") => Ok(Expr::List(self.list_until("]")?)),
            Tok::Op(o) => Err(format!("\"{o}\" cannot start a value")),
        }
    }

    fn list_until(&mut self, close: &str) -> Result<Vec<Expr>, String> {
        let mut items = Vec::new();
        if self.is_op(close) {
            self.at += 1;
            return Ok(items);
        }
        loop {
            items.push(self.expr()?);
            if items.len() > 1000 {
                return Err("too many values in one list".into());
            }
            if self.is_op(",") {
                self.at += 1;
            } else {
                self.expect(close)?;
                return Ok(items);
            }
        }
    }
}

/// Reads an expression.
pub fn parse(src: &str) -> Result<Expr, String> {
    if src.chars().count() > MAX_EXPR_CHARS {
        return Err(format!(
            "an expression may be at most {MAX_EXPR_CHARS} characters"
        ));
    }
    let toks = lex(src)?;
    if toks.is_empty() {
        return Err("the expression is empty".into());
    }
    let mut p = Parser {
        toks,
        at: 0,
        depth: 0,
    };
    let e = p.expr()?;
    if p.at < p.toks.len() {
        return Err("there is more after the end of the expression".into());
    }
    Ok(e)
}

/// What an expression can see while it is evaluated.
pub trait Scope {
    fn var(&self, name: &str) -> Option<&Value>;
}

/// The counter every evaluation step adds to; it fails once the script's limit is passed.
pub struct Budget {
    pub used: u64,
    pub limit: u64,
}

impl Budget {
    pub fn take(&mut self, n: u64) -> Result<(), String> {
        self.used = self.used.saturating_add(n);
        if self.used > self.limit {
            Err(format!(
                "the script took more than {} steps and was stopped",
                self.limit
            ))
        } else {
            Ok(())
        }
    }
}

/// A number as JSON: whole numbers as integers (so commands that want an integer get one).
pub fn number(n: f64) -> Result<Value, String> {
    if !n.is_finite() {
        return Err("a calculation gave a number that is not finite".into());
    }
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Ok(json!(n as i64))
    } else {
        Ok(json!(n))
    }
}

/// Whether a value counts as true: everything but false, null, 0, "", [] and {}.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// A value as text: texts as they are, whole numbers without ".0", the rest as JSON.
pub fn to_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "true/false",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn num(v: &Value, what: &str) -> Result<f64, String> {
    v.as_f64()
        .ok_or_else(|| format!("{what} needs a number, not {}", kind(v)))
}

/// Deep equality where 1 and 1.0 are the same number.
pub fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equal(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| equal(v, w)))
        }
        _ => a == b,
    }
}

fn text_ok(s: String) -> Result<Value, String> {
    if s.len() > MAX_TEXT {
        Err(format!("a text grew past {MAX_TEXT} bytes"))
    } else {
        Ok(Value::String(s))
    }
}

/// A random number in 0..1 that only depends on its seeds (SplitMix64).
pub fn rand_of(seed: f64, n: f64) -> f64 {
    let mut z = seed
        .to_bits()
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(n.to_bits())
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// Evaluates an expression.
pub fn eval(e: &Expr, scope: &dyn Scope, budget: &mut Budget) -> Result<Value, String> {
    budget.take(1)?;
    match e {
        Expr::Lit(v) => Ok(v.clone()),
        Expr::Var(name) => scope.var(name).cloned().ok_or_else(|| {
            format!("there is no variable {name}; give it a value with \"let\" first")
        }),
        Expr::Field(base, field) => match eval(base, scope, budget)? {
            Value::Object(mut o) => Ok(o.remove(field).unwrap_or(Value::Null)),
            Value::Null => Ok(Value::Null),
            other => Err(format!(
                "\".{field}\" needs an object, not {}",
                kind(&other)
            )),
        },
        Expr::Index(base, index) => {
            let b = eval(base, scope, budget)?;
            let i = eval(index, scope, budget)?;
            match (b, i) {
                (Value::Array(mut a), Value::Number(n)) => {
                    let n = n.as_f64().unwrap_or(f64::NAN);
                    if n.fract() != 0.0 {
                        return Err("a list position must be a whole number".into());
                    }
                    let len = a.len() as f64;
                    let at = if n < 0.0 { len + n } else { n };
                    if at < 0.0 || at >= len {
                        return Err(format!(
                            "position {n} is outside the list (it has {} items)",
                            a.len()
                        ));
                    }
                    Ok(a.swap_remove(at as usize))
                }
                (Value::Object(mut o), Value::String(k)) => Ok(o.remove(&k).unwrap_or(Value::Null)),
                (Value::Null, _) => Ok(Value::Null),
                (b, i) => Err(format!("{} cannot be indexed with {}", kind(&b), kind(&i))),
            }
        }
        Expr::Unary(op, inner) => {
            let v = eval(inner, scope, budget)?;
            match op {
                UnOp::Neg => number(-num(&v, "\"-\"")?),
                UnOp::Not => Ok(Value::Bool(!truthy(&v))),
            }
        }
        Expr::Binary(BinOp::Or, a, b) => {
            let a = eval(a, scope, budget)?;
            if truthy(&a) {
                Ok(a)
            } else {
                eval(b, scope, budget)
            }
        }
        Expr::Binary(BinOp::And, a, b) => {
            let a = eval(a, scope, budget)?;
            if truthy(&a) {
                eval(b, scope, budget)
            } else {
                Ok(a)
            }
        }
        Expr::Binary(op, a, b) => {
            let a = eval(a, scope, budget)?;
            let b = eval(b, scope, budget)?;
            binary(*op, a, b, budget)
        }
        Expr::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for i in items {
                out.push(eval(i, scope, budget)?);
            }
            Ok(Value::Array(out))
        }
        Expr::Call(f, args) => {
            let mut vals = Vec::with_capacity(args.len());
            for a in args {
                vals.push(eval(a, scope, budget)?);
            }
            call(*f, vals, budget)
        }
    }
}

fn binary(op: BinOp, a: Value, b: Value, budget: &mut Budget) -> Result<Value, String> {
    match op {
        BinOp::Eq => Ok(Value::Bool(equal(&a, &b))),
        BinOp::Ne => Ok(Value::Bool(!equal(&a, &b))),
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let ord = match (&a, &b) {
                (Value::Number(x), Value::Number(y)) => x
                    .as_f64()
                    .partial_cmp(&y.as_f64())
                    .ok_or("numbers that cannot be compared")?,
                (Value::String(x), Value::String(y)) => x.cmp(y),
                _ => {
                    return Err(format!("{} and {} cannot be compared", kind(&a), kind(&b)));
                }
            };
            use std::cmp::Ordering::*;
            Ok(Value::Bool(match op {
                BinOp::Lt => ord == Less,
                BinOp::Le => ord != Greater,
                BinOp::Gt => ord == Greater,
                _ => ord != Less,
            }))
        }
        BinOp::Add => match (a, b) {
            (Value::Number(x), Value::Number(y)) => {
                number(x.as_f64().unwrap_or(0.0) + y.as_f64().unwrap_or(0.0))
            }
            (Value::Array(mut x), Value::Array(y)) => {
                if x.len() + y.len() > MAX_LIST {
                    return Err(format!("a list grew past {MAX_LIST} items"));
                }
                budget.take((x.len() + y.len()) as u64)?;
                x.extend(y);
                Ok(Value::Array(x))
            }
            (x @ Value::String(_), y) | (x, y @ Value::String(_)) => {
                let s = to_text(&x) + &to_text(&y);
                budget.take(s.len() as u64 / 64)?;
                text_ok(s)
            }
            (x, y) => Err(format!("{} and {} cannot be added", kind(&x), kind(&y))),
        },
        BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
            let (x, y) = (num(&a, "arithmetic")?, num(&b, "arithmetic")?);
            match op {
                BinOp::Sub => number(x - y),
                BinOp::Mul => number(x * y),
                BinOp::Div if y == 0.0 => Err("division by zero".into()),
                BinOp::Div => number(x / y),
                _ if y == 0.0 => Err("remainder of a division by zero".into()),
                _ => number(x % y),
            }
        }
        BinOp::Or | BinOp::And => unreachable!("handled before both sides are evaluated"),
    }
}

fn call(f: Func, mut a: Vec<Value>, budget: &mut Budget) -> Result<Value, String> {
    match f {
        Func::Pi => number(std::f64::consts::PI),
        Func::Len => match &a[0] {
            Value::String(s) => number(s.chars().count() as f64),
            Value::Array(l) => number(l.len() as f64),
            Value::Object(o) => number(o.len() as f64),
            other => Err(format!(
                "len needs a text, list or object, not {}",
                kind(other)
            )),
        },
        Func::Abs => number(num(&a[0], "abs")?.abs()),
        Func::Floor => number(num(&a[0], "floor")?.floor()),
        Func::Ceil => number(num(&a[0], "ceil")?.ceil()),
        Func::Sqrt => {
            let x = num(&a[0], "sqrt")?;
            if x < 0.0 {
                return Err("sqrt of a negative number".into());
            }
            number(x.sqrt())
        }
        Func::Sin => number(num(&a[0], "sin")?.sin()),
        Func::Cos => number(num(&a[0], "cos")?.cos()),
        Func::Atan2 => number(num(&a[0], "atan2")?.atan2(num(&a[1], "atan2")?)),
        Func::Round => {
            let x = num(&a[0], "round")?;
            let digits = match a.get(1) {
                Some(d) => num(d, "round")?.clamp(0.0, 10.0) as i32,
                None => 0,
            };
            let k = 10f64.powi(digits);
            number((x * k).round() / k)
        }
        Func::Min | Func::Max => {
            let list = if a.len() == 1 && a[0].is_array() {
                match a.pop() {
                    Some(Value::Array(l)) => l,
                    _ => Vec::new(),
                }
            } else {
                a
            };
            budget.take(list.len() as u64)?;
            let mut best: Option<f64> = None;
            for v in &list {
                let x = num(v, if f == Func::Min { "min" } else { "max" })?;
                best = Some(match best {
                    None => x,
                    Some(b) if f == Func::Min => b.min(x),
                    Some(b) => b.max(x),
                });
            }
            best.map_or_else(
                || Err("min and max need at least one number".into()),
                number,
            )
        }
        Func::Str => text_ok(to_text(&a[0])),
        Func::Num => match &a[0] {
            Value::Number(n) => number(n.as_f64().unwrap_or(0.0)),
            Value::Bool(b) => number(if *b { 1.0 } else { 0.0 }),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map_or_else(|| Err(format!("\"{s}\" is not a number")), number),
            other => Err(format!("num cannot read {}", kind(other))),
        },
        Func::Int => number(num(&a[0], "int")?.trunc()),
        Func::Range => {
            let n: Vec<f64> = a
                .iter()
                .map(|v| num(v, "range"))
                .collect::<Result<_, _>>()?;
            let (from, to, step) = match n.len() {
                1 => (0.0, n[0], 1.0),
                2 => (n[0], n[1], 1.0),
                _ => (n[0], n[1], n[2]),
            };
            if step == 0.0 {
                return Err("range cannot step by 0".into());
            }
            let count = ((to - from) / step).ceil().max(0.0);
            if count > MAX_LIST as f64 {
                return Err(format!("range would make more than {MAX_LIST} numbers"));
            }
            budget.take(count as u64)?;
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count as usize {
                out.push(number(from + step * i as f64)?);
            }
            Ok(Value::Array(out))
        }
        Func::Keys => match &a[0] {
            Value::Object(o) => {
                budget.take(o.len() as u64)?;
                Ok(Value::Array(
                    o.keys().map(|k| Value::String(k.clone())).collect(),
                ))
            }
            other => Err(format!("keys needs an object, not {}", kind(other))),
        },
        Func::Contains => match (&a[0], &a[1]) {
            (Value::Array(l), x) => {
                budget.take(l.len() as u64)?;
                Ok(Value::Bool(l.iter().any(|v| equal(v, x))))
            }
            (Value::String(s), x) => Ok(Value::Bool(s.contains(&to_text(x)))),
            (Value::Object(o), Value::String(k)) => Ok(Value::Bool(o.contains_key(k))),
            (c, _) => Err(format!("contains cannot look inside {}", kind(c))),
        },
        Func::Join => match (&a[0], &a[1]) {
            (Value::Array(l), sep) => {
                budget.take(l.len() as u64)?;
                let sep = to_text(sep);
                let mut s = String::new();
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        s.push_str(&sep);
                    }
                    s.push_str(&to_text(v));
                    if s.len() > MAX_TEXT {
                        return Err(format!("a text grew past {MAX_TEXT} bytes"));
                    }
                }
                Ok(Value::String(s))
            }
            (other, _) => Err(format!("join needs a list, not {}", kind(other))),
        },
        Func::Split => match (&a[0], &a[1]) {
            (Value::String(s), sep) => {
                let sep = to_text(sep);
                if sep.is_empty() {
                    return Err("split needs a separator that is not empty".into());
                }
                let parts: Vec<Value> = s
                    .split(sep.as_str())
                    .take(MAX_LIST + 1)
                    .map(|p| Value::String(p.to_string()))
                    .collect();
                if parts.len() > MAX_LIST {
                    return Err(format!("split would make more than {MAX_LIST} parts"));
                }
                budget.take(parts.len() as u64)?;
                Ok(Value::Array(parts))
            }
            (other, _) => Err(format!("split needs a text, not {}", kind(other))),
        },
        Func::Append => {
            let item = a.pop().unwrap_or(Value::Null);
            match a.pop() {
                Some(Value::Array(mut l)) => {
                    if l.len() >= MAX_LIST {
                        return Err(format!("a list grew past {MAX_LIST} items"));
                    }
                    budget.take(l.len() as u64 / 16 + 1)?;
                    l.push(item);
                    Ok(Value::Array(l))
                }
                Some(other) => Err(format!("append needs a list, not {}", kind(&other))),
                None => Err("append needs a list".into()),
            }
        }
        Func::Get => {
            let default = (if a.len() == 3 { a.pop() } else { None }).unwrap_or(Value::Null);
            let key = a.pop().unwrap_or(Value::Null);
            match (a.pop(), key) {
                (Some(Value::Object(mut o)), Value::String(k)) => {
                    Ok(o.remove(&k).filter(|v| !v.is_null()).unwrap_or(default))
                }
                (Some(Value::Array(mut l)), Value::Number(n)) => {
                    let i = n.as_f64().unwrap_or(-1.0);
                    if i >= 0.0 && i.fract() == 0.0 && (i as usize) < l.len() {
                        Ok(l.swap_remove(i as usize))
                    } else {
                        Ok(default)
                    }
                }
                _ => Ok(default),
            }
        }
        Func::Hex => {
            if a.len() < 3 {
                return Err("hex needs red, green and blue (0 to 255) and maybe alpha".into());
            }
            let mut s = String::from("#");
            for v in &a {
                let c = num(v, "hex")?.round().clamp(0.0, 255.0) as u8;
                s.push_str(&format!("{c:02x}"));
            }
            Ok(Value::String(s))
        }
        Func::Rand => {
            let seed = num(&a[0], "rand")?;
            let n = match a.get(1) {
                Some(v) => num(v, "rand")?,
                None => 0.0,
            };
            number(rand_of(seed, n))
        }
        Func::Upper => match &a[0] {
            Value::String(s) => Ok(Value::String(s.to_uppercase())),
            other => Err(format!("upper needs a text, not {}", kind(other))),
        },
        Func::Lower => match &a[0] {
            Value::String(s) => Ok(Value::String(s.to_lowercase())),
            other => Err(format!("lower needs a text, not {}", kind(other))),
        },
    }
}

/// A rough size in bytes of a value (for the memory limit of scripts).
pub fn size_of(v: &Value) -> usize {
    match v {
        Value::Null | Value::Bool(_) | Value::Number(_) => 16,
        Value::String(s) => 24 + s.len(),
        Value::Array(a) => 24 + a.iter().map(size_of).sum::<usize>(),
        Value::Object(o) => {
            48 + o
                .iter()
                .map(|(k, v)| 32 + k.len() + size_of(v))
                .sum::<usize>()
        }
    }
}

/// An empty object, for callers that build one.
pub fn object() -> Value {
    Value::Object(Map::new())
}
