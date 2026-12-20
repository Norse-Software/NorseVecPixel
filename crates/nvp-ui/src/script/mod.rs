//! Scripts: automation without compiling anything. A script is JSON: a list of statements that
//! call registry commands (the same commands agents use) with variables, loops and conditions
//! worked out by this small interpreter. It has no I/O of its own: everything it does goes
//! through registry commands, checked like an agent's calls. It is bounded (steps, calls,
//! time, memory, nesting), deterministic (no clock, no real randomness: `rand(seed)` is a hash)
//! and can be stopped between any two steps.
//!
//! Statements (each a JSON object):
//! - a call: `{"name": "shape_add", "args": {...}, "as": "shape", "try": true}`
//! - `{"let": {"x": 10, "label": "Star ${i}"}}`
//! - `{"if": "x > 3", "then": [...], "else": [...]}`
//! - `{"for": "i", "from": 1, "to": 10, "step": 1, "do": [...]}` (both ends included)
//! - `{"for": "item", "in": "layers", "do": [...]}`
//! - `{"while": "n < 10", "do": [...]}`
//! - `{"print": "..."}`, `{"fail": "..."}`, `{"break": true}`, `{"continue": true}`
//!
//! In argument values and `let`, a text that starts with `=` is an expression and `${...}`
//! inside other texts is replaced by the value of the expression; `==` at the start means a
//! plain `=`, `$${` a plain `${`. In `if`, `while`, `from`, `to`, `step` and `in` a text is
//! always an expression. See `docs/PLUGINS.md` (Scripts) for the whole language.

pub mod expr;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use expr::{Budget, Expr, Scope};

/// The biggest script text.
pub const MAX_SCRIPT_BYTES: usize = 1 << 20;
/// The most statements in a script.
pub const MAX_STATEMENTS: usize = 20_000;
/// How deeply blocks may nest.
pub const MAX_DEPTH: usize = 32;
/// The most variables.
pub const MAX_VARS: usize = 1000;
/// How deeply a value may nest (lists in lists ...).
pub const MAX_VALUE_DEPTH: usize = 64;

/// What a run may use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Statements and expression steps.
    pub steps: u64,
    /// Registry calls.
    pub calls: u64,
    /// Time spent running (pauses between slices do not count).
    pub time: Duration,
    /// Bytes held in variables (estimated).
    pub memory: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            steps: 5_000_000,
            calls: 100_000,
            time: Duration::from_secs(60),
            memory: 64 * 1024 * 1024,
        }
    }
}

/// A JSON value that may hold expressions.
#[derive(Clone, Debug, PartialEq)]
pub enum Template {
    Lit(Value),
    Expr(Expr),
    Text(Vec<Piece>),
    List(Vec<Template>),
    Object(Vec<(String, Template)>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(String),
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Call {
        name: String,
        args: Template,
        store: Option<String>,
        tried: bool,
    },
    Let(Vec<(String, Template)>),
    If {
        cond: Template,
        then: Body,
        otherwise: Body,
    },
    ForRange {
        var: String,
        from: Template,
        to: Template,
        step: Option<Template>,
        body: Body,
    },
    ForIn {
        var: String,
        list: Template,
        body: Body,
    },
    While {
        cond: Template,
        body: Body,
    },
    Print(Template),
    Fail(Template),
    Break,
    Continue,
}

/// A statement and its number (1, 2, ... in reading order), for messages.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub n: u32,
    pub stmt: Stmt,
}

pub type Body = Arc<[Node]>;

/// A script that has been read and checked.
#[derive(Clone, Debug)]
pub struct Script {
    pub name: String,
    pub body: Body,
    /// Starting values of variables (`"vars"` of the object form).
    pub vars: Vec<(String, Value)>,
    pub statements: usize,
}

struct Reader {
    count: usize,
}

fn at(n: usize) -> String {
    format!("statement {n}")
}

/// Reads a template: texts with `=` or `${` become expressions.
pub fn template(v: &Value) -> Result<Template, String> {
    template_at(v, 0)
}

fn template_at(v: &Value, depth: usize) -> Result<Template, String> {
    if depth > MAX_VALUE_DEPTH {
        return Err("a value nests too deeply".into());
    }
    Ok(match v {
        Value::String(s) => {
            if let Some(rest) = s.strip_prefix("==") {
                Template::Lit(Value::String(format!("={rest}")))
            } else if let Some(src) = s.strip_prefix('=') {
                Template::Expr(expr::parse(src).map_err(|e| format!("in \"{s}\": {e}"))?)
            } else if s.contains("${") {
                Template::Text(pieces(s)?)
            } else if s.contains("$${") {
                Template::Lit(Value::String(s.replace("$${", "${")))
            } else {
                Template::Lit(v.clone())
            }
        }
        Value::Array(items) => {
            let parts = items
                .iter()
                .map(|i| template_at(i, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            if parts.iter().all(|p| matches!(p, Template::Lit(_))) {
                Template::Lit(v.clone())
            } else {
                Template::List(parts)
            }
        }
        Value::Object(o) => {
            let parts = o
                .iter()
                .map(|(k, i)| Ok((k.clone(), template_at(i, depth + 1)?)))
                .collect::<Result<Vec<_>, String>>()?;
            if parts.iter().all(|(_, p)| matches!(p, Template::Lit(_))) {
                Template::Lit(v.clone())
            } else {
                Template::Object(parts)
            }
        }
        _ => Template::Lit(v.clone()),
    })
}

/// `Star ${i + 1}` as text and expression pieces. `$${` is a plain `${`.
fn pieces(s: &str) -> Result<Vec<Piece>, String> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('$') {
        text.push_str(&rest[..i]);
        let after = &rest[i..];
        if let Some(r) = after.strip_prefix("$${") {
            text.push_str("${");
            rest = r;
        } else if let Some(r) = after.strip_prefix("${") {
            // The expression ends at the first "}" outside quotes.
            let mut quote: Option<char> = None;
            let mut end = None;
            let mut escaped = false;
            for (j, c) in r.char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                match (quote, c) {
                    (Some(_), '\\') => escaped = true,
                    (Some(q), c) if c == q => quote = None,
                    (None, '\'' | '"') => quote = Some(c),
                    (None, '}') => {
                        end = Some(j);
                        break;
                    }
                    _ => {}
                }
            }
            let end =
                end.ok_or_else(|| format!("in \"{s}\": \"${{\" is not closed with \"}}\""))?;
            if !text.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut text)));
            }
            out.push(Piece::Expr(
                expr::parse(&r[..end]).map_err(|e| format!("in \"{s}\": {e}"))?,
            ));
            rest = &r[end + 1..];
        } else {
            text.push('$');
            rest = &after[1..];
        }
    }
    text.push_str(rest);
    if !text.is_empty() {
        out.push(Piece::Text(text));
    }
    Ok(out)
}

/// A condition or a loop bound: a text is always an expression.
fn condition(v: &Value, what: &str) -> Result<Template, String> {
    match v {
        Value::String(s) => {
            let src = s.strip_prefix('=').unwrap_or(s);
            Ok(Template::Expr(
                expr::parse(src).map_err(|e| format!("{what} \"{s}\": {e}"))?,
            ))
        }
        other => template(other),
    }
}

fn name_of(v: Option<&Value>, what: &str) -> Result<String, String> {
    let s = v
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{what} must be a variable name"))?;
    if expr::is_name(s) {
        Ok(s.to_string())
    } else {
        Err(format!(
            "\"{s}\" is not a variable name (a letter or _, then letters, digits or _)"
        ))
    }
}

const STATEMENT_KEYS: [&str; 9] = [
    "name", "let", "if", "for", "while", "print", "fail", "break", "continue",
];

impl Reader {
    fn block(&mut self, v: &Value, depth: usize, loops: usize) -> Result<Body, String> {
        if depth > MAX_DEPTH {
            return Err(format!("blocks nest more than {MAX_DEPTH} levels deep"));
        }
        let list = match v {
            Value::Array(l) => l,
            Value::Null => return Ok(Arc::from(Vec::new())),
            _ => return Err("a block must be a list of statements".into()),
        };
        let mut out = Vec::with_capacity(list.len());
        for s in list {
            out.push(self.statement(s, depth, loops)?);
        }
        Ok(Arc::from(out))
    }

    fn statement(&mut self, v: &Value, depth: usize, loops: usize) -> Result<Node, String> {
        self.count += 1;
        let n = self.count;
        if n > MAX_STATEMENTS {
            return Err(format!(
                "a script may have at most {MAX_STATEMENTS} statements"
            ));
        }
        let wrap = |e: String| format!("{}: {e}", at(n));
        let o = v
            .as_object()
            .ok_or_else(|| wrap("a statement must be a JSON object".into()))?;
        let kinds: Vec<&str> = STATEMENT_KEYS
            .into_iter()
            .filter(|k| o.contains_key(*k))
            .collect();
        let kind = match kinds.as_slice() {
            [one] => *one,
            [] => {
                return Err(wrap(format!(
                    "a statement needs one of {}",
                    STATEMENT_KEYS.join(", ")
                )));
            }
            many => {
                return Err(wrap(format!(
                    "one statement cannot be {}",
                    many.join(" and ")
                )));
            }
        };
        let allowed: &[&str] = match kind {
            "name" => &["name", "args", "arguments", "as", "try"],
            "let" => &["let"],
            "if" => &["if", "then", "else"],
            "for" => &["for", "from", "to", "step", "in", "do"],
            "while" => &["while", "do"],
            "print" => &["print"],
            "fail" => &["fail"],
            "break" => &["break"],
            _ => &["continue"],
        };
        if let Some(k) = o
            .keys()
            .find(|k| !allowed.contains(&k.as_str()) && !k.starts_with('#'))
        {
            return Err(wrap(format!(
                "\"{k}\" does not belong in a \"{kind}\" statement"
            )));
        }
        let stmt = match kind {
            "name" => {
                let name = o
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 60)
                    .ok_or_else(|| wrap("\"name\" must be a command name".into()))?;
                let args = match o.get("args").or_else(|| o.get("arguments")) {
                    None | Some(Value::Null) => Template::Lit(expr::object()),
                    Some(a @ Value::Object(_)) => template(a).map_err(wrap)?,
                    Some(Value::String(s)) if s.starts_with('=') => {
                        template(&Value::String(s.clone())).map_err(wrap)?
                    }
                    Some(_) => return Err(wrap("\"args\" must be an object".into())),
                };
                let store = match o.get("as") {
                    None | Some(Value::Null) => None,
                    some => Some(name_of(some, "\"as\"").map_err(wrap)?),
                };
                Stmt::Call {
                    name: name.to_string(),
                    args,
                    store,
                    tried: o.get("try").and_then(Value::as_bool).unwrap_or(false),
                }
            }
            "let" => {
                let m = o["let"]
                    .as_object()
                    .ok_or_else(|| wrap("\"let\" must be an object of names and values".into()))?;
                let mut list = Vec::new();
                for (k, val) in m {
                    if !expr::is_name(k) {
                        return Err(wrap(format!("\"{k}\" is not a variable name")));
                    }
                    list.push((k.clone(), template(val).map_err(wrap)?));
                }
                Stmt::Let(list)
            }
            "if" => Stmt::If {
                cond: condition(&o["if"], "the condition").map_err(wrap)?,
                then: self
                    .block(o.get("then").unwrap_or(&Value::Null), depth + 1, loops)
                    .map_err(wrap)?,
                otherwise: self
                    .block(o.get("else").unwrap_or(&Value::Null), depth + 1, loops)
                    .map_err(wrap)?,
            },
            "for" => {
                let var = name_of(o.get("for"), "\"for\"").map_err(wrap)?;
                let body = self
                    .block(o.get("do").unwrap_or(&Value::Null), depth + 1, loops + 1)
                    .map_err(wrap)?;
                if let Some(list) = o.get("in") {
                    if o.contains_key("from") || o.contains_key("to") {
                        return Err(wrap(
                            "a loop has \"in\" or \"from\"/\"to\", not both".into(),
                        ));
                    }
                    Stmt::ForIn {
                        var,
                        list: condition(list, "\"in\"").map_err(wrap)?,
                        body,
                    }
                } else {
                    let (Some(from), Some(to)) = (o.get("from"), o.get("to")) else {
                        return Err(wrap(
                            "a \"for\" loop needs \"in\", or \"from\" and \"to\"".into(),
                        ));
                    };
                    Stmt::ForRange {
                        var,
                        from: condition(from, "\"from\"").map_err(wrap)?,
                        to: condition(to, "\"to\"").map_err(wrap)?,
                        step: o
                            .get("step")
                            .map(|s| condition(s, "\"step\""))
                            .transpose()
                            .map_err(wrap)?,
                        body,
                    }
                }
            }
            "while" => Stmt::While {
                cond: condition(&o["while"], "the condition").map_err(wrap)?,
                body: self
                    .block(o.get("do").unwrap_or(&Value::Null), depth + 1, loops + 1)
                    .map_err(wrap)?,
            },
            "print" => Stmt::Print(template(&o["print"]).map_err(wrap)?),
            "fail" => Stmt::Fail(template(&o["fail"]).map_err(wrap)?),
            "break" | "continue" => {
                if loops == 0 {
                    return Err(wrap(format!("\"{kind}\" is only allowed inside a loop")));
                }
                if kind == "break" {
                    Stmt::Break
                } else {
                    Stmt::Continue
                }
            }
            _ => unreachable!("every kind is listed"),
        };
        Ok(Node { n: n as u32, stmt })
    }
}

impl Script {
    /// Reads a script from its JSON text.
    pub fn parse(text: &str) -> Result<Script, String> {
        if text.len() > MAX_SCRIPT_BYTES {
            return Err(format!(
                "a script may be at most {} KB",
                MAX_SCRIPT_BYTES / 1024
            ));
        }
        let v: Value =
            serde_json::from_str(text).map_err(|e| format!("the script is not JSON: {e}"))?;
        Self::from_value(&v)
    }

    /// Reads a script: a list of statements, or `{"name", "description", "vars", "script"}`.
    pub fn from_value(v: &Value) -> Result<Script, String> {
        let mut reader = Reader { count: 0 };
        let (name, body, vars) = match v {
            Value::Array(_) => (String::new(), v, Vec::new()),
            Value::Object(o) if o.contains_key("script") => {
                if let Some(k) = o.keys().find(|k| {
                    !["format", "name", "description", "vars", "script"].contains(&k.as_str())
                }) {
                    return Err(format!("\"{k}\" does not belong at the top of a script"));
                }
                let name: String = o
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect();
                let mut vars = Vec::new();
                match o.get("vars") {
                    None | Some(Value::Null) => {}
                    Some(Value::Object(m)) => {
                        for (k, val) in m {
                            if !expr::is_name(k) {
                                return Err(format!("\"{k}\" is not a variable name"));
                            }
                            vars.push((k.clone(), val.clone()));
                        }
                    }
                    Some(_) => return Err("\"vars\" must be an object".into()),
                }
                (name, &o["script"], vars)
            }
            _ => {
                return Err(
                    "a script is a JSON list of statements, or an object with \"script\"".into(),
                );
            }
        };
        if vars.len() > MAX_VARS {
            return Err(format!("at most {MAX_VARS} variables"));
        }
        let body = reader.block(body, 0, 0)?;
        Ok(Script {
            name,
            body,
            vars,
            statements: reader.count,
        })
    }

    /// The names of every command the script calls (to check them before it runs).
    pub fn commands(&self) -> Vec<String> {
        fn walk(body: &[Node], out: &mut Vec<String>) {
            for node in body {
                match &node.stmt {
                    Stmt::Call { name, .. } => {
                        if !out.contains(name) {
                            out.push(name.clone());
                        }
                    }
                    Stmt::If {
                        then, otherwise, ..
                    } => {
                        walk(then, out);
                        walk(otherwise, out);
                    }
                    Stmt::ForRange { body, .. }
                    | Stmt::ForIn { body, .. }
                    | Stmt::While { body, .. } => walk(body, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.body, &mut out);
        out
    }

    /// Fails for the first command `known` does not know.
    pub fn check_commands(&self, known: impl Fn(&str) -> bool) -> Result<(), String> {
        match self.commands().into_iter().find(|c| !known(c)) {
            Some(c) => Err(format!("the script calls {c}, which is not a command")),
            None => Ok(()),
        }
    }
}

/// What a script runs against: the registry (or a stand-in in tests).
pub trait Host {
    /// Runs a command; `Ok` is its answer.
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String>;
    /// A line the script printed.
    fn print(&mut self, line: &str);
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// It stopped with this reason.
    Failed(String),
    /// Somebody stopped it.
    Stopped,
}

#[derive(Default)]
struct Vars {
    map: HashMap<String, (Value, usize)>,
    total: usize,
}

impl Scope for Vars {
    fn var(&self, name: &str) -> Option<&Value> {
        self.map.get(name).map(|(v, _)| v)
    }
}

fn depth_within(v: &Value, left: usize) -> bool {
    if left == 0 {
        return !matches!(v, Value::Array(_) | Value::Object(_));
    }
    match v {
        Value::Array(a) => a.iter().all(|x| depth_within(x, left - 1)),
        Value::Object(o) => o.values().all(|x| depth_within(x, left - 1)),
        _ => true,
    }
}

impl Vars {
    fn set(&mut self, name: &str, v: Value, limit: usize) -> Result<(), String> {
        if !depth_within(&v, MAX_VALUE_DEPTH) {
            return Err(format!(
                "the value of {name} nests more than {MAX_VALUE_DEPTH} levels deep"
            ));
        }
        let size = expr::size_of(&v);
        let old = self.map.get(name).map_or(0, |(_, s)| *s);
        let total = self.total - old + size;
        if total > limit {
            return Err(format!(
                "the variables would hold more than {} MB",
                limit / (1024 * 1024)
            ));
        }
        if old == 0 && !self.map.contains_key(name) && self.map.len() >= MAX_VARS {
            return Err(format!("a script may have at most {MAX_VARS} variables"));
        }
        self.total = total;
        self.map.insert(name.to_string(), (v, size));
        Ok(())
    }
}

enum Frame {
    Block {
        body: Body,
        pc: usize,
    },
    Range {
        var: String,
        next: f64,
        to: f64,
        step: f64,
        body: Body,
    },
    Each {
        var: String,
        items: Vec<Value>,
        at: usize,
        body: Body,
    },
    While {
        cond: Template,
        body: Body,
    },
}

impl Frame {
    fn is_loop(&self) -> bool {
        !matches!(self, Frame::Block { .. })
    }
}

/// A script being run. `resume` runs it for a while (or to the end); between two calls nothing
/// of the program is borrowed, so a window can run it a slice per frame.
pub struct Run {
    pub name: String,
    frames: Vec<Frame>,
    vars: Vars,
    budget: Budget,
    pub calls: u64,
    pub failed_calls: u64,
    /// The run stopped because a call failed (its error is the outcome).
    pub failed_by_call: bool,
    pub limits: Limits,
    spent: Duration,
    cancel: Arc<AtomicBool>,
    /// A call that fails without `"try"` does not stop the script (headless `--keep-going`).
    pub keep_going: bool,
    outcome: Option<Outcome>,
}

impl Run {
    pub fn new(script: &Script, limits: Limits) -> Self {
        let mut vars = Vars::default();
        let mut outcome = None;
        for (k, v) in &script.vars {
            if let Err(e) = vars.set(k, v.clone(), limits.memory) {
                outcome = Some(Outcome::Failed(e));
            }
        }
        Self {
            name: script.name.clone(),
            frames: vec![Frame::Block {
                body: script.body.clone(),
                pc: 0,
            }],
            vars,
            budget: Budget {
                used: 0,
                limit: limits.steps,
            },
            calls: 0,
            failed_calls: 0,
            failed_by_call: false,
            limits,
            spent: Duration::ZERO,
            cancel: Arc::new(AtomicBool::new(false)),
            keep_going: false,
            outcome,
        }
    }

    /// The flag that stops the run at its next step (any thread may set it).
    pub fn stopper(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    pub fn steps(&self) -> u64 {
        self.budget.used
    }

    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    /// A variable's value after (or during) the run.
    pub fn var(&self, name: &str) -> Option<&Value> {
        self.vars.var(name)
    }

    /// The variables, as one object (for answers), leaving out values bigger than `max` bytes.
    pub fn vars_object(&self, max: usize) -> Value {
        let mut keys: Vec<&String> = self.vars.map.keys().collect();
        keys.sort();
        let mut m = Map::new();
        for k in keys {
            let (v, size) = &self.vars.map[k];
            if *size <= max {
                m.insert(k.clone(), v.clone());
            }
        }
        Value::Object(m)
    }

    /// Runs until the end, or until `slice` has passed (then `None`: call again).
    pub fn resume(&mut self, host: &mut dyn Host, slice: Option<Duration>) -> Option<&Outcome> {
        if self.outcome.is_some() {
            return self.outcome.as_ref();
        }
        let started = Instant::now();
        let mut n: u32 = 0;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                self.outcome = Some(Outcome::Stopped);
                break;
            }
            n = n.wrapping_add(1);
            if n.is_multiple_of(64) {
                let now = started.elapsed();
                if self.spent + now > self.limits.time {
                    self.outcome = Some(Outcome::Failed(format!(
                        "the script ran for more than {} s and was stopped",
                        self.limits.time.as_secs_f64()
                    )));
                    break;
                }
                if slice.is_some_and(|s| now >= s) {
                    self.spent += now;
                    return None;
                }
            }
            match self.step(host) {
                Ok(true) => {}
                Ok(false) => {
                    self.outcome = Some(if self.failed_calls > 0 {
                        Outcome::Failed(format!("{} command(s) failed", self.failed_calls))
                    } else {
                        Outcome::Done
                    });
                    break;
                }
                Err(e) => {
                    self.outcome = Some(Outcome::Failed(e));
                    break;
                }
            }
        }
        self.spent += started.elapsed();
        self.frames.clear();
        self.outcome.as_ref()
    }

    fn eval(&mut self, t: &Template) -> Result<Value, String> {
        eval_template(t, &self.vars, &mut self.budget)
    }

    /// One statement (or one turn of a loop). `Ok(false)` at the end of the script.
    fn step(&mut self, host: &mut dyn Host) -> Result<bool, String> {
        self.budget.take(1)?;
        let Some(top) = self.frames.last_mut() else {
            return Ok(false);
        };
        match top {
            Frame::Block { body, pc } => {
                if *pc >= body.len() {
                    self.frames.pop();
                    return Ok(true);
                }
                let body = body.clone();
                let node = &body[*pc];
                *pc += 1;
                self.exec(node, host)
                    .map_err(|e| format!("{}: {e}", at(node.n as usize)))?;
            }
            Frame::Range {
                var,
                next,
                to,
                step,
                body,
            } => {
                let more = if *step > 0.0 {
                    *next <= *to
                } else {
                    *next >= *to
                };
                if !more {
                    self.frames.pop();
                    return Ok(true);
                }
                let (var, value, body) = (var.clone(), *next, body.clone());
                *next += *step;
                self.vars
                    .set(&var, expr::number(value)?, self.limits.memory)?;
                self.frames.push(Frame::Block { body, pc: 0 });
            }
            Frame::Each {
                var,
                items,
                at,
                body,
            } => {
                if *at >= items.len() {
                    self.frames.pop();
                    return Ok(true);
                }
                let value = std::mem::take(&mut items[*at]);
                *at += 1;
                let (var, body) = (var.clone(), body.clone());
                self.vars.set(&var, value, self.limits.memory)?;
                self.frames.push(Frame::Block { body, pc: 0 });
            }
            Frame::While { cond, body } => {
                let (cond, body) = (cond.clone(), body.clone());
                if expr::truthy(&self.eval(&cond)?) {
                    self.frames.push(Frame::Block { body, pc: 0 });
                } else {
                    self.frames.pop();
                }
            }
        }
        Ok(true)
    }

    fn exec(&mut self, node: &Node, host: &mut dyn Host) -> Result<(), String> {
        if self.frames.len() > MAX_DEPTH * 2 + 4 {
            return Err("blocks nest too deeply".into());
        }
        match &node.stmt {
            Stmt::Call {
                name,
                args,
                store,
                tried,
            } => {
                if self.calls >= self.limits.calls {
                    return Err(format!(
                        "the script made more than {} command calls and was stopped",
                        self.limits.calls
                    ));
                }
                let args = self.eval(args)?;
                if !args.is_object() {
                    return Err("the arguments of a command must be an object".into());
                }
                self.calls += 1;
                match host.call(name, args) {
                    Ok(v) => {
                        if let Some(s) = store {
                            self.vars.set(s, v, self.limits.memory)?;
                        }
                    }
                    Err(e) if *tried => {
                        if let Some(s) = store {
                            let mut m = Map::new();
                            m.insert("ok".into(), Value::Bool(false));
                            m.insert("error".into(), Value::String(e));
                            self.vars.set(s, Value::Object(m), self.limits.memory)?;
                        }
                    }
                    Err(e) if self.keep_going => {
                        let _ = e;
                        self.failed_calls += 1;
                    }
                    Err(e) => {
                        self.failed_by_call = true;
                        return Err(format!("{name}: {e}"));
                    }
                }
            }
            Stmt::Let(list) => {
                for (k, t) in list {
                    let v = self.eval(t)?;
                    self.vars.set(k, v, self.limits.memory)?;
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
            } => {
                let body = if expr::truthy(&self.eval(cond)?) {
                    then.clone()
                } else {
                    otherwise.clone()
                };
                if !body.is_empty() {
                    self.frames.push(Frame::Block { body, pc: 0 });
                }
            }
            Stmt::ForRange {
                var,
                from,
                to,
                step,
                body,
            } => {
                let num = |v: Value, what: &str| {
                    v.as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| format!("\"{what}\" must be a number"))
                };
                let from = num(self.eval(from)?, "from")?;
                let to = num(self.eval(to)?, "to")?;
                let step = match step {
                    Some(s) => num(self.eval(s)?, "step")?,
                    None => 1.0,
                };
                if step == 0.0 {
                    return Err("a loop cannot step by 0".into());
                }
                self.frames.push(Frame::Range {
                    var: var.clone(),
                    next: from,
                    to,
                    step,
                    body: body.clone(),
                });
            }
            Stmt::ForIn { var, list, body } => {
                let items = match self.eval(list)? {
                    Value::Array(a) => a,
                    Value::Object(o) => o.into_iter().map(|(k, _)| Value::String(k)).collect(),
                    Value::Null => Vec::new(),
                    other => {
                        return Err(format!(
                            "\"in\" needs a list or an object, not {}",
                            expr::to_text(&other)
                        ));
                    }
                };
                self.frames.push(Frame::Each {
                    var: var.clone(),
                    items,
                    at: 0,
                    body: body.clone(),
                });
            }
            Stmt::While { cond, body } => {
                self.frames.push(Frame::While {
                    cond: cond.clone(),
                    body: body.clone(),
                });
            }
            Stmt::Print(t) => {
                let v = self.eval(t)?;
                let line: String = expr::to_text(&v).chars().take(2000).collect();
                host.print(&line);
            }
            Stmt::Fail(t) => {
                let v = self.eval(t)?;
                return Err(expr::to_text(&v).chars().take(500).collect());
            }
            Stmt::Break | Stmt::Continue => {
                while let Some(f) = self.frames.last() {
                    if f.is_loop() {
                        break;
                    }
                    self.frames.pop();
                }
                if matches!(node.stmt, Stmt::Break) {
                    self.frames.pop();
                }
            }
        }
        Ok(())
    }
}

/// Works out a template's value.
pub fn eval_template(
    t: &Template,
    scope: &dyn Scope,
    budget: &mut Budget,
) -> Result<Value, String> {
    Ok(match t {
        Template::Lit(v) => {
            budget.take(1)?;
            v.clone()
        }
        Template::Expr(e) => expr::eval(e, scope, budget)?,
        Template::Text(parts) => {
            let mut s = String::new();
            for p in parts {
                match p {
                    Piece::Text(t) => s.push_str(t),
                    Piece::Expr(e) => s.push_str(&expr::to_text(&expr::eval(e, scope, budget)?)),
                }
                if s.len() > expr::MAX_TEXT {
                    return Err(format!("a text grew past {} bytes", expr::MAX_TEXT));
                }
            }
            Value::String(s)
        }
        Template::List(items) => Value::Array(
            items
                .iter()
                .map(|i| eval_template(i, scope, budget))
                .collect::<Result<_, _>>()?,
        ),
        Template::Object(fields) => {
            let mut m = Map::new();
            for (k, v) in fields {
                m.insert(k.clone(), eval_template(v, scope, budget)?);
            }
            Value::Object(m)
        }
    })
}

/// Runs a whole script against `host` (no slices) and gives the outcome.
pub fn run_to_end(script: &Script, limits: Limits, host: &mut dyn Host) -> (Outcome, Run) {
    let mut run = Run::new(script, limits);
    let outcome = run.resume(host, None).cloned().unwrap_or(Outcome::Done);
    (outcome, run)
}
