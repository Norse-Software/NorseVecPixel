//! Formulas in table cells. A cell whose text starts with `=` holds a formula; the cell keeps
//! the formula (`Cell::formula`) and shows the value in its text, so drawing, PDF and SVG need
//! nothing special. The language is small and safe: numbers, cell references (`B2`), ranges
//! (`B2:B9`), `+ - * /`, brackets, unary minus and the functions SUM, AVERAGE, MIN, MAX, COUNT,
//! ROUND and ABS. It is deterministic, does no input or output, and has hard limits on the
//! length of a formula, on nesting, and on the total work of one recalculation.
//!
//! Cells are worked out in dependency order (Kahn's algorithm, no recursion), so a long chain of
//! cells cannot overflow the stack; cells that depend on each other in a circle show `#CYCLE!`.

use crate::table::TableData;

/// Longest formula, in characters.
pub const MAX_FORMULA_LEN: usize = 240;
/// Deepest nesting of brackets and function calls.
pub const MAX_DEPTH: usize = 24;
/// Most tokens in one formula.
const MAX_TOKENS: usize = 160;
/// Most dependency links followed in one recalculation.
const MAX_EDGES: usize = 2_000_000;
/// Most work steps (operations and range cells read) in one recalculation.
const MAX_STEPS: usize = 4_000_000;

/// Why a cell has no number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcError {
    /// A reference outside the table, or a range turned around.
    Ref,
    Div0,
    Cycle,
    /// Text where a number is needed.
    Value,
    /// An unknown function name.
    Name,
    /// The formula does not read, or is too long or too deep.
    Syntax,
}

impl CalcError {
    pub fn text(self) -> &'static str {
        match self {
            Self::Ref => "#REF!",
            Self::Div0 => "#DIV/0!",
            Self::Cycle => "#CYCLE!",
            Self::Value => "#VALUE!",
            Self::Name => "#NAME?",
            Self::Syntax => "#ERROR!",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Func {
    Sum,
    Average,
    Min,
    Max,
    Count,
    Round,
    Abs,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Num(f64),
    Ref(usize, usize),
    Range(usize, usize, usize, usize),
    Neg(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Name(String),
    Op(char),
    Open,
    Close,
    Comma,
    Colon,
}

fn lex(src: &str) -> Result<Vec<Tok>, CalcError> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if out.len() >= MAX_TOKENS {
            return Err(CalcError::Syntax);
        }
        match c {
            c if c.is_whitespace() => i += 1,
            '+' | '-' | '*' | '/' => {
                out.push(Tok::Op(c));
                i += 1;
            }
            '(' => {
                out.push(Tok::Open);
                i += 1;
            }
            ')' => {
                out.push(Tok::Close);
                i += 1;
            }
            ',' | ';' => {
                out.push(Tok::Comma);
                i += 1;
            }
            ':' => {
                out.push(Tok::Colon);
                i += 1;
            }
            c if c.is_ascii_digit() || c == '.' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                let v: f64 = s.parse().map_err(|_| CalcError::Syntax)?;
                if !v.is_finite() {
                    return Err(CalcError::Syntax);
                }
                out.push(Tok::Num(v));
            }
            c if c.is_ascii_alphabetic() || c == '$' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '$') {
                    i += 1;
                }
                let s: String = chars[start..i].iter().filter(|c| **c != '$').collect();
                out.push(Tok::Name(s.to_ascii_uppercase()));
            }
            _ => return Err(CalcError::Syntax),
        }
    }
    Ok(out)
}

/// `B12` -> (row 11, column 1).
fn parse_ref(name: &str) -> Option<(usize, usize)> {
    let letters: String = name.chars().take_while(char::is_ascii_alphabetic).collect();
    let digits = &name[letters.len()..];
    if letters.is_empty() || letters.len() > 2 || digits.is_empty() || digits.len() > 4 {
        return None;
    }
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let col = letters
        .bytes()
        .fold(0usize, |a, b| a * 26 + usize::from(b - b'A') + 1);
    let row: usize = digits.parse().ok()?;
    (row >= 1 && col >= 1).then(|| (row - 1, col - 1))
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        t
    }

    fn expr(&mut self, depth: usize) -> Result<Expr, CalcError> {
        if depth > MAX_DEPTH {
            return Err(CalcError::Syntax);
        }
        let mut left = self.term(depth)?;
        while let Some(Tok::Op(c @ ('+' | '-'))) = self.peek().cloned() {
            self.at += 1;
            let right = self.term(depth)?;
            left = Expr::Bin(c, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn term(&mut self, depth: usize) -> Result<Expr, CalcError> {
        let mut left = self.unary(depth)?;
        while let Some(Tok::Op(c @ ('*' | '/'))) = self.peek().cloned() {
            self.at += 1;
            let right = self.unary(depth)?;
            left = Expr::Bin(c, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self, depth: usize) -> Result<Expr, CalcError> {
        if depth > MAX_DEPTH {
            return Err(CalcError::Syntax);
        }
        match self.peek() {
            Some(Tok::Op('-')) => {
                self.at += 1;
                Ok(Expr::Neg(Box::new(self.unary(depth + 1)?)))
            }
            Some(Tok::Op('+')) => {
                self.at += 1;
                self.unary(depth + 1)
            }
            _ => self.atom(depth),
        }
    }

    fn atom(&mut self, depth: usize) -> Result<Expr, CalcError> {
        match self.next() {
            Some(Tok::Num(v)) => Ok(Expr::Num(v)),
            Some(Tok::Open) => {
                let e = self.expr(depth + 1)?;
                match self.next() {
                    Some(Tok::Close) => Ok(e),
                    _ => Err(CalcError::Syntax),
                }
            }
            Some(Tok::Name(n)) => {
                if matches!(self.peek(), Some(Tok::Open)) {
                    self.at += 1;
                    let f = match n.as_str() {
                        "SUM" => Func::Sum,
                        "AVERAGE" | "AVG" => Func::Average,
                        "MIN" => Func::Min,
                        "MAX" => Func::Max,
                        "COUNT" => Func::Count,
                        "ROUND" => Func::Round,
                        "ABS" => Func::Abs,
                        _ => return Err(CalcError::Name),
                    };
                    let mut args = Vec::new();
                    if matches!(self.peek(), Some(Tok::Close)) {
                        self.at += 1;
                    } else {
                        loop {
                            args.push(self.expr(depth + 1)?);
                            match self.next() {
                                Some(Tok::Comma) => {}
                                Some(Tok::Close) => break,
                                _ => return Err(CalcError::Syntax),
                            }
                            if args.len() > 64 {
                                return Err(CalcError::Syntax);
                            }
                        }
                    }
                    return Ok(Expr::Call(f, args));
                }
                let (r, c) = parse_ref(&n).ok_or(CalcError::Name)?;
                if matches!(self.peek(), Some(Tok::Colon)) {
                    self.at += 1;
                    let Some(Tok::Name(m)) = self.next() else {
                        return Err(CalcError::Syntax);
                    };
                    let (r2, c2) = parse_ref(&m).ok_or(CalcError::Ref)?;
                    if r2 < r || c2 < c {
                        return Err(CalcError::Ref);
                    }
                    return Ok(Expr::Range(r, c, r2, c2));
                }
                Ok(Expr::Ref(r, c))
            }
            _ => Err(CalcError::Syntax),
        }
    }
}

/// Reads a formula (with or without the leading `=`).
fn parse(src: &str) -> Result<Expr, CalcError> {
    let s = src.trim();
    let s = s.strip_prefix('=').unwrap_or(s);
    if s.chars().count() > MAX_FORMULA_LEN {
        return Err(CalcError::Syntax);
    }
    let toks = lex(s)?;
    if toks.is_empty() {
        return Err(CalcError::Syntax);
    }
    let mut p = Parser { toks, at: 0 };
    let e = p.expr(0)?;
    if p.at < p.toks.len() {
        return Err(CalcError::Syntax);
    }
    Ok(e)
}

/// The number a plain cell text stands for: `12`, `-3.5`, `1,234.50`.
pub fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let v = match t.parse::<f64>() {
        Ok(v) => v,
        Err(_) => {
            // Thousands separators: 1,234 or 1,234,567.89 (groups of three after the first).
            let (int, frac) = t.split_once('.').map_or((t, None), |(a, b)| (a, Some(b)));
            let (sign, digits) = match int.strip_prefix('-') {
                Some(d) => ("-", d),
                None => ("", int),
            };
            let groups: Vec<&str> = digits.split(',').collect();
            let ok = groups.len() > 1
                && !groups[0].is_empty()
                && groups[0].len() <= 3
                && groups[1..].iter().all(|g| g.len() == 3)
                && groups.iter().all(|g| g.chars().all(|c| c.is_ascii_digit()));
            if !ok {
                return None;
            }
            let mut s = format!("{sign}{}", groups.concat());
            if let Some(f) = frac {
                s.push('.');
                s.push_str(f);
            }
            s.parse().ok()?
        }
    };
    v.is_finite().then_some(v)
}

/// A number as a cell shows it: whole numbers without decimals, others to six places, trimmed.
pub fn format_number(v: f64) -> String {
    if !v.is_finite() {
        return CalcError::Value.text().to_string();
    }
    if v == v.trunc() && v.abs() < 1e15 {
        // `-0` shows as 0.
        return format!("{}", v as i64);
    }
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

#[derive(Clone, Copy)]
enum Val {
    Empty,
    Num(f64),
    Text,
    Err(CalcError),
}

struct Ctx<'a> {
    rows: usize,
    cols: usize,
    vals: &'a [Val],
    steps: usize,
}

impl Ctx<'_> {
    fn val(&self, r: usize, c: usize) -> Result<Val, CalcError> {
        if r >= self.rows || c >= self.cols {
            return Err(CalcError::Ref);
        }
        Ok(self.vals[r * self.cols + c])
    }

    fn step(&mut self, n: usize) -> Result<(), CalcError> {
        self.steps += n;
        if self.steps > MAX_STEPS {
            Err(CalcError::Syntax)
        } else {
            Ok(())
        }
    }

    fn scalar(&mut self, e: &Expr) -> Result<f64, CalcError> {
        self.step(1)?;
        match e {
            Expr::Num(v) => Ok(*v),
            Expr::Ref(r, c) => match self.val(*r, *c)? {
                Val::Num(v) => Ok(v),
                Val::Empty => Ok(0.0),
                Val::Text => Err(CalcError::Value),
                Val::Err(e) => Err(e),
            },
            Expr::Range(..) => Err(CalcError::Value),
            Expr::Neg(a) => Ok(-self.scalar(a)?),
            Expr::Bin(op, a, b) => {
                let (x, y) = (self.scalar(a)?, self.scalar(b)?);
                let v = match op {
                    '+' => x + y,
                    '-' => x - y,
                    '*' => x * y,
                    _ => {
                        if y == 0.0 {
                            return Err(CalcError::Div0);
                        }
                        x / y
                    }
                };
                if v.is_finite() {
                    Ok(v)
                } else {
                    Err(CalcError::Value)
                }
            }
            Expr::Call(f, args) => self.call(*f, args),
        }
    }

    /// The numbers in the arguments of an aggregate; text and empty cells are skipped.
    fn numbers(&mut self, args: &[Expr]) -> Result<Vec<f64>, CalcError> {
        let mut out = Vec::new();
        for a in args {
            match a {
                Expr::Range(r0, c0, r1, c1) => {
                    if *r1 >= self.rows || *c1 >= self.cols {
                        return Err(CalcError::Ref);
                    }
                    self.step((r1 - r0 + 1) * (c1 - c0 + 1))?;
                    for r in *r0..=*r1 {
                        for c in *c0..=*c1 {
                            match self.vals[r * self.cols + c] {
                                Val::Num(v) => out.push(v),
                                Val::Err(e) => return Err(e),
                                _ => {}
                            }
                        }
                    }
                }
                Expr::Ref(r, c) => match self.val(*r, *c)? {
                    Val::Num(v) => out.push(v),
                    Val::Err(e) => return Err(e),
                    _ => {}
                },
                other => out.push(self.scalar(other)?),
            }
        }
        Ok(out)
    }

    fn call(&mut self, f: Func, args: &[Expr]) -> Result<f64, CalcError> {
        match f {
            Func::Round => {
                if args.is_empty() || args.len() > 2 {
                    return Err(CalcError::Syntax);
                }
                let v = self.scalar(&args[0])?;
                let n = match args.get(1) {
                    Some(a) => self.scalar(a)?.trunc().clamp(-15.0, 15.0) as i32,
                    None => 0,
                };
                let k = 10f64.powi(n);
                let out = (v * k).round() / k;
                if out.is_finite() {
                    Ok(out)
                } else {
                    Err(CalcError::Value)
                }
            }
            Func::Abs => {
                if args.len() != 1 {
                    return Err(CalcError::Syntax);
                }
                Ok(self.scalar(&args[0])?.abs())
            }
            _ => {
                let n = self.numbers(args)?;
                let v = match f {
                    Func::Sum => n.iter().sum(),
                    Func::Count => n.len() as f64,
                    Func::Average => {
                        if n.is_empty() {
                            return Err(CalcError::Div0);
                        }
                        n.iter().sum::<f64>() / n.len() as f64
                    }
                    Func::Min => n.iter().copied().reduce(f64::min).unwrap_or(0.0),
                    _ => n.iter().copied().reduce(f64::max).unwrap_or(0.0),
                };
                if v.is_finite() {
                    Ok(v)
                } else {
                    Err(CalcError::Value)
                }
            }
        }
    }
}

/// Every cell the expression reads, as indices into the grid (only cells in range).
fn reads(e: &Expr, rows: usize, cols: usize, out: &mut Vec<usize>, budget: &mut usize) {
    match e {
        Expr::Ref(r, c) => {
            if *r < rows && *c < cols {
                out.push(r * cols + c);
            }
        }
        Expr::Range(r0, c0, r1, c1) => {
            for r in *r0..=(*r1).min(rows.saturating_sub(1)) {
                for c in *c0..=(*c1).min(cols.saturating_sub(1)) {
                    if *budget == 0 {
                        return;
                    }
                    *budget -= 1;
                    out.push(r * cols + c);
                }
            }
        }
        Expr::Neg(a) => reads(a, rows, cols, out, budget),
        Expr::Bin(_, a, b) => {
            reads(a, rows, cols, out, budget);
            reads(b, rows, cols, out, budget);
        }
        Expr::Call(_, args) => {
            for a in args {
                reads(a, rows, cols, out, budget);
            }
        }
        Expr::Num(_) => {}
    }
}

impl TableData {
    /// True when some cell holds a formula or text that starts one.
    pub fn has_formulas(&self) -> bool {
        self.cells.iter().any(|c| {
            c.formula.is_some() || (c.merged_into.is_none() && c.text.text.starts_with('='))
        })
    }

    /// Sets (or, with `None`, removes) the formula of a cell and works the table out again.
    /// Removing a formula keeps the value it showed as plain text.
    pub fn set_formula(&mut self, r: usize, c: usize, formula: Option<&str>) {
        let (or, oc) = self.origin(r, c);
        let Some(cell) = self.cell_mut(or, oc) else {
            return;
        };
        match formula {
            Some(f) => {
                let f = f.trim();
                let f = if f.starts_with('=') {
                    f.to_string()
                } else {
                    format!("={f}")
                };
                cell.formula = Some(f.chars().take(MAX_FORMULA_LEN + 1).collect());
            }
            None => cell.formula = None,
        }
        self.recalc();
    }

    /// Works out every formula and writes the values into the cells' text. Text that starts with
    /// `=` in a cell without a formula becomes that cell's formula first. Cheap when the table
    /// has no formulas.
    pub fn recalc(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        for c in &mut self.cells {
            if c.merged_into.is_some() {
                c.formula = None;
            } else if c.formula.is_none() && c.text.text.starts_with('=') && c.text.text.len() > 1 {
                c.formula = Some(c.text.text.clone());
            }
        }
        if !self.cells.iter().any(|c| c.formula.is_some()) {
            return;
        }
        // Plain values first.
        let mut vals: Vec<Val> = self
            .cells
            .iter()
            .map(|c| {
                if c.formula.is_some() || c.text.text.trim().is_empty() {
                    Val::Empty
                } else {
                    parse_number(&c.text.text).map_or(Val::Text, Val::Num)
                }
            })
            .collect();
        let n = rows * cols;
        let mut parsed: Vec<Option<Result<Expr, CalcError>>> = vec![None; n];
        let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut budget = MAX_EDGES;
        for (i, cell) in self.cells.iter().enumerate() {
            let Some(f) = &cell.formula else { continue };
            let p = parse(f);
            if let Ok(e) = &p {
                let mut d = Vec::new();
                reads(e, rows, cols, &mut d, &mut budget);
                d.retain(|&j| self.cells[j].formula.is_some());
                d.sort_unstable();
                d.dedup();
                deps[i] = d;
            }
            parsed[i] = Some(p);
        }
        // Kahn: a formula is ready when every formula it reads is done.
        let mut waiting = vec![0usize; n];
        let mut users: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut ready: Vec<usize> = Vec::new();
        for i in 0..n {
            if parsed[i].is_none() {
                continue;
            }
            waiting[i] = deps[i].len();
            for &j in &deps[i] {
                users[j].push(i);
            }
            if waiting[i] == 0 {
                ready.push(i);
            }
        }
        let mut done = vec![false; n];
        let mut steps = 0usize;
        while let Some(i) = ready.pop() {
            let result = match parsed[i].as_ref() {
                Some(Ok(e)) => {
                    let mut ctx = Ctx {
                        rows,
                        cols,
                        vals: &vals,
                        steps,
                    };
                    let r = ctx.scalar(e);
                    steps = ctx.steps;
                    r
                }
                Some(Err(e)) => Err(*e),
                None => continue,
            };
            vals[i] = match result {
                Ok(v) => Val::Num(v),
                Err(e) => Val::Err(e),
            };
            done[i] = true;
            for &u in &users[i] {
                waiting[u] -= 1;
                if waiting[u] == 0 {
                    ready.push(u);
                }
            }
        }
        for i in 0..n {
            if parsed[i].is_some() && !done[i] {
                vals[i] = Val::Err(CalcError::Cycle);
            }
        }
        for (i, cell) in self.cells.iter_mut().enumerate() {
            if cell.formula.is_some() {
                cell.text.text = match vals[i] {
                    Val::Num(v) => format_number(v),
                    Val::Err(e) => e.text().to_string(),
                    _ => String::new(),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[&[&str]]) -> TableData {
        let mut t = TableData::new(rows.len(), rows[0].len(), 100.0, 40.0);
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                t.cell_mut(r, c).unwrap().text.text = (*v).to_string();
            }
        }
        t.sanitize();
        t
    }

    fn at(t: &TableData, r: usize, c: usize) -> &str {
        &t.cell(r, c).unwrap().text.text
    }

    #[test]
    fn sums_averages_and_arithmetic_work_out() {
        let t = table(&[
            &["Item", "Cost"],
            &["a", "10"],
            &["b", "2.5"],
            &["c", "1,000"],
            &["total", "=SUM(B2:B4)"],
            &["mean", "=average(B2:B4)"],
            &["calc", "=(B2+B3)*2-B2/4"],
            &["round", "=ROUND(B6, 1)"],
            &["count", "=COUNT(A1:B4)"],
            &["minmax", "=MAX(B2:B4)-MIN(B2:B4)"],
        ]);
        assert_eq!(at(&t, 4, 1), "1012.5");
        assert_eq!(at(&t, 5, 1), "337.5");
        assert_eq!(at(&t, 6, 1), "22.5");
        assert_eq!(at(&t, 7, 1), "337.5");
        assert_eq!(at(&t, 8, 1), "3");
        assert_eq!(at(&t, 9, 1), "997.5");
        // The formula is kept.
        assert_eq!(
            t.cell(4, 1).unwrap().formula.as_deref(),
            Some("=SUM(B2:B4)")
        );
    }

    #[test]
    fn a_change_flows_through_dependent_cells_in_order() {
        let mut t = table(&[&["1", "=A1+1", "=B1*2"], &["=C1+A1", "", ""]]);
        assert_eq!(at(&t, 0, 2), "4");
        assert_eq!(at(&t, 1, 0), "5");
        t.cell_mut(0, 0).unwrap().text.text = "10".into();
        t.recalc();
        assert_eq!(at(&t, 0, 2), "22");
        assert_eq!(at(&t, 1, 0), "32");
    }

    #[test]
    fn errors_are_shown_and_spread() {
        let t = table(&[
            &["=1/0", "=A1+1", "=Z9", "=FOO(1)"],
            &["=A2", "=B2+C2", "=SUM(", "=B1:A1"],
            &["x", "=A3+1", "=SUM(A3:A3)", "=AVERAGE(A3)"],
        ]);
        assert_eq!(at(&t, 0, 0), "#DIV/0!");
        assert_eq!(at(&t, 0, 1), "#DIV/0!");
        assert_eq!(at(&t, 0, 2), "#REF!");
        assert_eq!(at(&t, 0, 3), "#NAME?");
        assert_eq!(at(&t, 1, 0), "#CYCLE!");
        assert_eq!(at(&t, 1, 1), "#CYCLE!");
        assert_eq!(at(&t, 1, 2), "#ERROR!");
        assert_eq!(at(&t, 1, 3), "#REF!");
        assert_eq!(at(&t, 2, 1), "#VALUE!");
        assert_eq!(at(&t, 2, 2), "0");
        assert_eq!(at(&t, 2, 3), "#DIV/0!");
    }

    #[test]
    fn a_circle_of_cells_is_found_and_the_others_still_work() {
        let t = table(&[&["=B1", "=C1", "=A1", "=5+1"], &["=A1+D1", "=D1", "", ""]]);
        assert_eq!(at(&t, 0, 0), "#CYCLE!");
        assert_eq!(at(&t, 0, 1), "#CYCLE!");
        assert_eq!(at(&t, 0, 2), "#CYCLE!");
        assert_eq!(at(&t, 0, 3), "6");
        assert_eq!(at(&t, 1, 0), "#CYCLE!");
        assert_eq!(at(&t, 1, 1), "6");
    }

    #[test]
    fn hostile_formulas_are_refused_without_hanging() {
        let deep = format!("={}1{}", "(".repeat(5000), ")".repeat(5000));
        let long = format!("=1{}", "+1".repeat(5000));
        let many = format!("=SUM({})", vec!["A1"; 400].join(","));
        let t = table(&[&[
            &deep, &long, &many, "=1e999", "=--1", "=-(-3)", "=1+*2", "=",
        ]]);
        assert_eq!(at(&t, 0, 0), "#ERROR!");
        assert_eq!(at(&t, 0, 1), "#ERROR!");
        assert_eq!(at(&t, 0, 2), "#ERROR!");
        assert_eq!(at(&t, 0, 3), "#ERROR!");
        assert_eq!(at(&t, 0, 4), "1");
        assert_eq!(at(&t, 0, 5), "3");
        assert_eq!(at(&t, 0, 6), "#ERROR!");
        // A lone "=" is just text.
        assert_eq!(at(&t, 0, 7), "=");
        // Unicode and control characters do not panic.
        let _ = table(&[&["=\u{0}\u{202e}\u{1F600}", "=A\u{301}1", "=\u{ff21}1"]]);
    }

    #[test]
    fn a_long_chain_and_a_full_table_stay_fast_and_exact() {
        let mut t = TableData::new(200, 40, 50.0, 20.0);
        t.cell_mut(0, 0).unwrap().text.text = "1".into();
        for r in 1..200 {
            t.cell_mut(r, 0).unwrap().text.text = format!("=A{}+1", r);
        }
        for c in 1..40 {
            t.cell_mut(0, c).unwrap().text.text = format!("=SUM(A1:A200)+{c}");
        }
        let start = std::time::Instant::now();
        t.sanitize();
        let ms = start.elapsed().as_secs_f64() * 1e3;
        eprintln!("recalc 200-long chain + 39 range sums: {ms:.2} ms");
        assert_eq!(at(&t, 199, 0), "200");
        assert_eq!(at(&t, 0, 1), "20101");
        assert!(ms < 500.0);
    }

    #[test]
    fn set_formula_and_removing_it_keeps_the_value() {
        let mut t = table(&[&["2", "3", ""]]);
        t.set_formula(0, 2, Some("A1*B1"));
        assert_eq!(at(&t, 0, 2), "6");
        t.set_formula(0, 2, None);
        t.cell_mut(0, 0).unwrap().text.text = "9".into();
        t.recalc();
        assert_eq!(at(&t, 0, 2), "6");
        assert!(!t.has_formulas());
    }

    #[test]
    fn numbers_read_and_print_the_same_way_everywhere() {
        assert_eq!(parse_number("1,234.5"), Some(1234.5));
        assert_eq!(parse_number("-1,000"), Some(-1000.0));
        assert_eq!(parse_number("1,23"), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("inf"), None);
        assert_eq!(format_number(3.0), "3");
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(1.0 / 3.0), "0.333333");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
    }
}
