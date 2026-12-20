//! The parser: tokens to a tree, by precedence climbing (Pratt parsing).
//!
//! Grammar, lowest precedence first: `c ? a : b`, `||`, `&&`, `== !=`, `< <= > >=`, `+ -`,
//! `* / %`, `**` (to the right), unary `- + !`, then `a.name`, `a[i]`, `f(args)` and the
//! primaries: numbers, `"names"`, `true`, `false`, names, `(e)`, `[a, b, c, d]`.
//! A program is statements separated by `;` or line breaks: `let x = e` (also `var`, `const`,
//! or `x = e`), `if (c) { .. } else { .. }`, or an expression; its value is the last one's.

use super::lex::{Tok, Token};
use super::{ExprError, MAX_DEPTH};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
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
    Pow,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ex {
    Num(f64),
    Str(String, Pos),
    Name(String, Pos),
    List(Vec<Ex>, Pos),
    Neg(Box<Ex>),
    Not(Box<Ex>),
    Bin(BinOp, Box<Ex>, Box<Ex>, Pos),
    Cond(Box<Ex>, Box<Ex>, Box<Ex>),
    Call(Box<Ex>, Vec<Ex>, Pos),
    Member(Box<Ex>, String, Pos),
    Index(Box<Ex>, Box<Ex>, Pos),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Let(String, Ex, Pos),
    Expr(Ex),
    If(Ex, Vec<Stmt>, Option<Vec<Stmt>>),
}

struct P<'a> {
    t: &'a [Token],
    i: usize,
    depth: usize,
    /// Open brackets: a line break inside them never ends a statement.
    open: usize,
}

fn err(t: &Token, msg: impl Into<String>) -> ExprError {
    ExprError {
        line: t.line,
        col: t.col,
        msg: msg.into(),
    }
}

fn what(t: &Tok) -> String {
    match t {
        Tok::Num(v) => format!("the number {v}"),
        Tok::Str(_) => "a text in quotes".into(),
        Tok::Ident(s) => format!("'{s}'"),
        Tok::Sym(s) => format!("'{s}'"),
        Tok::End => "the end".into(),
    }
}

pub fn parse(tokens: &[Token]) -> Result<Vec<Stmt>, ExprError> {
    let mut p = P {
        t: tokens,
        i: 0,
        depth: 0,
        open: 0,
    };
    let body = p.stmts(true)?;
    if body.is_empty() {
        return Err(err(&tokens[0], "the expression is empty"));
    }
    Ok(body)
}

impl P<'_> {
    fn peek(&self) -> &Token {
        &self.t[self.i.min(self.t.len() - 1)]
    }

    fn next(&mut self) -> &Token {
        let i = self.i.min(self.t.len() - 1);
        if self.i < self.t.len() - 1 {
            self.i += 1;
        }
        &self.t[i]
    }

    fn is(&self, s: &str) -> bool {
        matches!(&self.peek().tok, Tok::Sym(x) if *x == s)
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.is(s) {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, s: &str) -> Result<(), ExprError> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(err(
                self.peek(),
                format!("expected '{s}' but found {}", what(&self.peek().tok)),
            ))
        }
    }

    fn pos(&self) -> Pos {
        let t = self.peek();
        Pos {
            line: t.line,
            col: t.col,
        }
    }

    fn deeper(&mut self) -> Result<(), ExprError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(err(self.peek(), "the expression nests too deeply"));
        }
        Ok(())
    }

    /// Statements until the end (top) or a `}`.
    fn stmts(&mut self, top: bool) -> Result<Vec<Stmt>, ExprError> {
        let mut out = Vec::new();
        loop {
            while self.eat(";") {}
            match &self.peek().tok {
                Tok::End => {
                    if !top {
                        return Err(err(self.peek(), "a '{' is not closed with '}'"));
                    }
                    return Ok(out);
                }
                Tok::Sym("}") if !top => return Ok(out),
                _ => {}
            }
            out.push(self.stmt()?);
            // A statement ends at ';', a line break, '}' or the end.
            let t = self.peek();
            let ends = t.nl_before
                || matches!(t.tok, Tok::End | Tok::Sym(";"))
                || (!top && matches!(t.tok, Tok::Sym("}")));
            if !ends {
                return Err(err(t, format!("unexpected {}", what(&t.tok))));
            }
        }
    }

    fn block(&mut self) -> Result<Vec<Stmt>, ExprError> {
        self.deeper()?;
        let saved = self.open;
        self.open = 0;
        let out = if self.eat("{") {
            let s = self.stmts(false)?;
            self.expect("}")?;
            s
        } else {
            vec![self.stmt()?]
        };
        self.open = saved;
        self.depth -= 1;
        Ok(out)
    }

    fn stmt(&mut self) -> Result<Stmt, ExprError> {
        let pos = self.pos();
        if let Tok::Ident(w) = &self.peek().tok {
            match w.as_str() {
                "let" | "var" | "const" => {
                    self.next();
                    let name = self.name()?;
                    self.expect("=")?;
                    return Ok(Stmt::Let(name, self.expr()?, pos));
                }
                "if" => {
                    self.next();
                    self.expect("(")?;
                    self.open += 1;
                    let c = self.expr()?;
                    self.open -= 1;
                    self.expect(")")?;
                    let a = self.block()?;
                    let b = if matches!(&self.peek().tok, Tok::Ident(w) if w == "else") {
                        self.next();
                        Some(self.block()?)
                    } else {
                        None
                    };
                    return Ok(Stmt::If(c, a, b));
                }
                "return" => {
                    self.next();
                    return Ok(Stmt::Expr(self.expr()?));
                }
                "for" | "while" | "do" | "function" => {
                    return Err(err(
                        self.peek(),
                        format!(
                            "'{w}' is not part of the expression language (no loops or functions of your own)"
                        ),
                    ));
                }
                _ => {}
            }
            // `name = e` (and not `name == e`).
            if matches!(self.t.get(self.i + 1).map(|t| &t.tok), Some(Tok::Sym("="))) {
                let name = self.name()?;
                self.next();
                return Ok(Stmt::Let(name, self.expr()?, pos));
            }
        }
        Ok(Stmt::Expr(self.expr()?))
    }

    fn name(&mut self) -> Result<String, ExprError> {
        match &self.peek().tok {
            Tok::Ident(s) => {
                let s = s.clone();
                self.next();
                Ok(s)
            }
            t => Err(err(
                self.peek(),
                format!("expected a name but found {}", what(t)),
            )),
        }
    }

    pub fn expr(&mut self) -> Result<Ex, ExprError> {
        self.deeper()?;
        let e = self.binary(0)?;
        let e = if self.continues() && self.eat("?") {
            self.open += 1;
            let a = self.expr()?;
            self.expect(":")?;
            self.open -= 1;
            let b = self.expr()?;
            Ex::Cond(Box::new(e), Box::new(a), Box::new(b))
        } else {
            e
        };
        self.depth -= 1;
        Ok(e)
    }

    /// Whether the next token may continue the expression (a line break outside brackets
    /// starts a new statement).
    fn continues(&self) -> bool {
        self.open > 0 || !self.peek().nl_before
    }

    fn infix(&self) -> Option<(BinOp, u8, bool)> {
        if !self.continues() {
            return None;
        }
        let Tok::Sym(s) = self.peek().tok else {
            return None;
        };
        // (operator, binding power, right associative)
        Some(match s {
            "||" => (BinOp::Or, 1, false),
            "&&" => (BinOp::And, 2, false),
            "==" => (BinOp::Eq, 3, false),
            "!=" => (BinOp::Ne, 3, false),
            "<" => (BinOp::Lt, 4, false),
            "<=" => (BinOp::Le, 4, false),
            ">" => (BinOp::Gt, 4, false),
            ">=" => (BinOp::Ge, 4, false),
            "+" => (BinOp::Add, 5, false),
            "-" => (BinOp::Sub, 5, false),
            "*" => (BinOp::Mul, 6, false),
            "/" => (BinOp::Div, 6, false),
            "%" => (BinOp::Rem, 6, false),
            "**" => (BinOp::Pow, 8, true),
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8) -> Result<Ex, ExprError> {
        let mut lhs = self.unary()?;
        while let Some((op, bp, right)) = self.infix() {
            if bp < min {
                break;
            }
            let pos = self.pos();
            self.next();
            self.deeper()?;
            let rhs = self.binary(if right { bp } else { bp + 1 })?;
            self.depth -= 1;
            lhs = Ex::Bin(op, Box::new(lhs), Box::new(rhs), pos);
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Ex, ExprError> {
        if self.eat("-") {
            self.deeper()?;
            // `-a ** b` reads as `-(a ** b)`.
            let e = self.binary(7)?;
            self.depth -= 1;
            return Ok(Ex::Neg(Box::new(e)));
        }
        if self.eat("+") {
            self.deeper()?;
            let e = self.binary(7)?;
            self.depth -= 1;
            return Ok(e);
        }
        if self.eat("!") {
            self.deeper()?;
            let e = self.binary(7)?;
            self.depth -= 1;
            return Ok(Ex::Not(Box::new(e)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Ex, ExprError> {
        let mut e = self.primary()?;
        let mut chain = 0usize;
        loop {
            chain += 1;
            if chain > MAX_DEPTH {
                return Err(err(self.peek(), "the expression nests too deeply"));
            }
            if !self.continues() && !self.is(".") {
                break;
            }
            let pos = self.pos();
            if self.eat(".") {
                let name = self.name()?;
                e = Ex::Member(Box::new(e), name, pos);
            } else if self.continues() && self.eat("(") {
                self.open += 1;
                let args = self.list(")")?;
                self.open -= 1;
                e = Ex::Call(Box::new(e), args, pos);
            } else if self.continues() && self.eat("[") {
                self.open += 1;
                let i = self.expr()?;
                self.expect("]")?;
                self.open -= 1;
                e = Ex::Index(Box::new(e), Box::new(i), pos);
            } else {
                break;
            }
        }
        Ok(e)
    }

    /// Comma-separated expressions up to `close` (consumed).
    fn list(&mut self, close: &str) -> Result<Vec<Ex>, ExprError> {
        let mut out = Vec::new();
        if self.eat(close) {
            return Ok(out);
        }
        loop {
            out.push(self.expr()?);
            if out.len() > 16 {
                return Err(err(self.peek(), "too many items in a list"));
            }
            if self.eat(close) {
                return Ok(out);
            }
            self.expect(",")?;
        }
    }

    fn primary(&mut self) -> Result<Ex, ExprError> {
        let pos = self.pos();
        let t = self.next().clone();
        match t.tok.clone() {
            Tok::Num(v) => Ok(Ex::Num(v)),
            Tok::Str(s) => Ok(Ex::Str(s, pos)),
            Tok::Ident(s) => match s.as_str() {
                "true" => Ok(Ex::Num(1.0)),
                "false" => Ok(Ex::Num(0.0)),
                _ => Ok(Ex::Name(s, pos)),
            },
            Tok::Sym("(") => {
                self.open += 1;
                let e = self.expr()?;
                self.expect(")")?;
                self.open -= 1;
                Ok(e)
            }
            Tok::Sym("[") => {
                self.open += 1;
                let items = self.list("]")?;
                self.open -= 1;
                Ok(Ex::List(items, pos))
            }
            other => Err(err(&t, format!("unexpected {}", what(&other)))),
        }
    }
}
