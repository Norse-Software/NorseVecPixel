//! EPS, PostScript and `.ai` files saved without PDF compatibility, read by a restricted
//! PostScript interpreter that feeds the same item tree as the PDF import ([`SvgShapes`]).
//!
//! Own code written from the PostScript Language Reference (3rd edition, the public language
//! description); no PostScript interpreter was copied or read. It is a SUBSET on purpose:
//!
//! - Language: numbers (also radix), names, strings, procedures, arrays, dictionaries, the
//!   operand, dictionary and graphics-state stacks, control flow (`if ifelse for repeat loop
//!   forall exit stopped`), arithmetic, relational and boolean operators, string and array
//!   operators, `def store load known where`, `save`/`restore` as graphics-state saves.
//! - Graphics: paths (`moveto lineto curveto arc arcn arct arcto closepath` and the relative
//!   forms), `fill eofill stroke clip eoclip rectfill rectstroke rectclip`, the matrix operators,
//!   line width, caps, joins, miter limit, dashes, gray / RGB / CMYK / HSB colours (and
//!   `setcolorspace`/`setcolor` for the device spaces; other spaces become a grey with a note),
//!   `shfill` for axial and radial shadings whose function is exponential or stitching, and
//!   `show` family operators as editable text lines (letter widths are estimated, since no font
//!   metrics exist in the file's operators).
//! - Not available, by design: every file, device, system, resource and network operator
//!   (`file run deletefile renamefile status filenameforall readstring` ...), `exitserver`,
//!   `startjob`, `setpagedevice` effects, fonts as programs (`eexec` data is skipped), images
//!   (their data is skipped and a note says so), patterns, forms, halftones and transfer
//!   functions. An undefined or unsupported operator is counted, noted once, and execution
//!   continues with the next token (a real interpreter would stop with an error).
//!
//! Limits (all hard): [`MAX_FILE`] bytes of input, [`MAX_STEPS`] interpreted tokens,
//! [`MAX_CELLS`] elements of arrays, strings and dictionaries made, a 5000-deep operand stack,
//! 120 levels of nested procedures, 256 saved graphics states, [`MAX_SEGMENTS`] segments in one
//! path, the page item caps of the PDF import, and a wall-clock limit of [`MAX_SECONDS`].
//! The reader also runs in the isolated child process like the other readers.
//!
//! Page: the `%%BoundingBox` comment (else 612 x 792 points) is the canvas, 1 point = `dpi / 72`
//! pixels; one page group holds everything (`showpage` does not start a new page). Clip paths
//! become group masks exactly as in the PDF import.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hayro_interpret::kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use nvp_core::{
    BlendMode, FillRule, GradientStop, LineCap, LineJoin, Paint, Spread, StrokeStyle, TextData,
    VectorData,
};

use crate::IoError;
use crate::pdf_import::{
    Budget, DEFAULT_DPI, MAX_CANVAS, MAX_DEPTH, MAX_DPI, MAX_ITEMS, MAX_MASK_TOTAL, MAX_PAGE_ITEMS,
    MIN_DPI, PdfDrawing, PdfOptions, PdfPage, coverage, families_of, items_bounds, path_rect,
    split_parts, subpaths,
};
use crate::svg_shapes::{
    SvgAnchor, SvgGroup, SvgItem, SvgMask, SvgShape, SvgShapes, SvgText, SvgTextChunk,
};

/// Largest file read.
pub const MAX_FILE: u64 = 64 * 1024 * 1024;
/// Most interpreted tokens (operators, names and values counted alike).
pub const MAX_STEPS: u64 = 40_000_000;
/// Most elements of arrays, bytes of strings and entries of dictionaries made in all.
pub const MAX_CELLS: u64 = 24_000_000;
/// Most segments in one path.
pub const MAX_SEGMENTS: usize = 2_000_000;
/// Wall-clock limit of one interpretation.
pub const MAX_SECONDS: u64 = 30;

const MAX_OPERANDS: usize = 5000;
const MAX_NESTING: usize = 120;
const MAX_GSTATES: usize = 256;
const MAX_DICT_STACK: usize = 100;
const MAX_ERRORS: usize = 300;
const MAX_PROC_TOKENS: usize = 2_000_000;
const MAX_TEXT: usize = 4000;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Whether the bytes are PostScript (with or without the DOS EPS binary header).
pub fn sniff(data: &[u8]) -> bool {
    body_start(data).is_some()
}

/// The offset of the PostScript part: 0, or the one a DOS EPS header names.
fn body_start(data: &[u8]) -> Option<usize> {
    if data.starts_with(b"\xc5\xd0\xd3\xc6") && data.len() >= 12 {
        let off = u32::from_le_bytes(data[4..8].try_into().ok()?) as usize;
        let len = u32::from_le_bytes(data[8..12].try_into().ok()?) as usize;
        if off >= 12 && off <= data.len() && data[off..].starts_with(b"%!") {
            let _ = len;
            return Some(off);
        }
        return None;
    }
    let head = &data[..data.len().min(64)];
    let skip = if head.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    };
    data[skip..].starts_with(b"%!PS").then_some(skip)
}

// ---------------------------------------------------------------------------------------------
// Objects

#[derive(Clone)]
enum Obj {
    Int(i64),
    Real(f64),
    Bool(bool),
    Null,
    Mark,
    /// A name; executable names run, literal ones are pushed.
    Name(Rc<str>, bool),
    Str(Rc<RefCell<Vec<u8>>>),
    /// An array; executable ones are procedures.
    Array(Rc<RefCell<Vec<Obj>>>, bool),
    Dict(Rc<RefCell<Dict>>),
    /// The file being read (`currentfile`).
    File,
}

#[derive(Default)]
struct Dict {
    map: HashMap<String, Obj>,
    /// `systemdict`: names it does not hold are operators.
    system: bool,
}

fn key_of(o: &Obj) -> Option<String> {
    Some(match o {
        Obj::Name(n, _) => format!("n:{n}"),
        Obj::Int(i) => format!("i:{i}"),
        Obj::Real(r) => format!("i:{}", *r as i64),
        Obj::Str(s) => format!("n:{}", String::from_utf8_lossy(&s.borrow())),
        Obj::Bool(b) => format!("b:{b}"),
        _ => return None,
    })
}

fn num(o: &Obj) -> Option<f64> {
    match o {
        Obj::Int(i) => Some(*i as f64),
        Obj::Real(r) => Some(*r),
        _ => None,
    }
}

fn name(s: &str) -> Obj {
    Obj::Name(Rc::from(s), false)
}

fn arr(v: Vec<Obj>) -> Obj {
    Obj::Array(Rc::new(RefCell::new(v)), false)
}

/// How execution stops early.
enum Flow {
    Exit,
    Stop,
    Quit,
    Error(String),
}

type R = Result<(), Flow>;

fn err<T>(why: &str) -> Result<T, Flow> {
    Err(Flow::Error(why.to_string()))
}

// ---------------------------------------------------------------------------------------------
// Matrices

/// `[a b c d tx ty]` as PostScript has them: `x' = a x + c y + tx`, `y' = b x + d y + ty`.
type Mat = [f64; 6];
const IDENT: Mat = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m1` first, then `m2`.
fn mul(m1: &Mat, m2: &Mat) -> Mat {
    [
        m1[0] * m2[0] + m1[1] * m2[2],
        m1[0] * m2[1] + m1[1] * m2[3],
        m1[2] * m2[0] + m1[3] * m2[2],
        m1[2] * m2[1] + m1[3] * m2[3],
        m1[4] * m2[0] + m1[5] * m2[2] + m2[4],
        m1[4] * m2[1] + m1[5] * m2[3] + m2[5],
    ]
}

fn apply(m: &Mat, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn apply_d(m: &Mat, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y, m[1] * x + m[3] * y)
}

fn invert(m: &Mat) -> Option<Mat> {
    let det = m[0] * m[3] - m[1] * m[2];
    if !det.is_finite() || det.abs() < 1e-14 {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    let r = [a, b, c, d, -(m[4] * a + m[5] * c), -(m[4] * b + m[5] * d)];
    r.iter().all(|v| v.is_finite()).then_some(r)
}

fn scale_of(m: &Mat) -> f64 {
    let d = (m[0] * m[3] - m[1] * m[2]).abs().sqrt();
    if d.is_finite() { d } else { 1.0 }
}

// ---------------------------------------------------------------------------------------------
// Graphics state

#[derive(Clone, Copy, PartialEq)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
    Other,
}

#[derive(Clone)]
struct Font {
    name: String,
    /// Em size in user units.
    size: f64,
}

#[derive(Clone)]
struct Gs {
    ctm: Mat,
    path: BezPath,
    cur: Option<Point>,
    start: Option<Point>,
    colour: [u8; 4],
    space: Space,
    width: f64,
    cap: LineCap,
    join: LineJoin,
    miter: f64,
    dash: Vec<f64>,
    dash_offset: f64,
    font: Option<Font>,
    /// How many clip frames were open when this state was saved.
    frames: usize,
}

struct Frame {
    clip: Option<(BezPath, bool)>,
    items: Vec<SvgItem>,
}

struct Interp<'d> {
    src: &'d [u8],
    pos: usize,
    stack: Vec<Obj>,
    dicts: Vec<Rc<RefCell<Dict>>>,
    gs: Gs,
    saved: Vec<Gs>,
    initial: Mat,
    frames: Vec<Frame>,
    canvas: (f64, f64),
    budget: Budget,
    steps: u64,
    cells: u64,
    depth: usize,
    started: Instant,
    notes: Vec<String>,
    noted: std::collections::HashSet<String>,
    errors: usize,
    shapes: usize,
    items: usize,
    full: bool,
    last_fill: Option<(BezPath, usize, usize)>,
    /// Counts of operators that were not available, by name.
    unsupported: HashMap<String, u32>,
    marks: usize,
}

impl<'d> Interp<'d> {
    fn note_once(&mut self, key: &str, text: String) {
        if self.noted.insert(key.to_string()) {
            self.notes.push(text);
        }
    }

    fn tick(&mut self) -> R {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(Flow::Quit);
        }
        if self.steps & 0xfff == 0 && self.started.elapsed() > Duration::from_secs(MAX_SECONDS) {
            self.note_once(
                "time",
                "The file took too long to interpret; what was drawn up to then is shown.".into(),
            );
            return Err(Flow::Quit);
        }
        Ok(())
    }

    fn spend(&mut self, n: usize) -> R {
        self.cells += n as u64;
        if self.cells > MAX_CELLS {
            self.note_once(
                "memory",
                "The file asked for more memory than the program allows; what was drawn up to \
                 then is shown."
                    .into(),
            );
            return Err(Flow::Quit);
        }
        Ok(())
    }

    fn push(&mut self, o: Obj) -> R {
        if self.stack.len() >= MAX_OPERANDS {
            return err("stackoverflow");
        }
        self.stack.push(o);
        Ok(())
    }

    fn pop(&mut self) -> Result<Obj, Flow> {
        self.stack.pop().ok_or(Flow::Error("stackunderflow".into()))
    }

    fn pop_num(&mut self) -> Result<f64, Flow> {
        let o = self.pop()?;
        match num(&o) {
            Some(v) if v.is_finite() => Ok(v),
            Some(_) => err("undefinedresult"),
            None => err("typecheck"),
        }
    }

    fn pop_int(&mut self) -> Result<i64, Flow> {
        match self.pop()? {
            Obj::Int(i) => Ok(i),
            Obj::Real(r) if r.is_finite() => Ok(r as i64),
            _ => err("typecheck"),
        }
    }

    fn pop_bool(&mut self) -> Result<bool, Flow> {
        match self.pop()? {
            Obj::Bool(b) => Ok(b),
            _ => err("typecheck"),
        }
    }

    fn pop_array(&mut self) -> Result<Rc<RefCell<Vec<Obj>>>, Flow> {
        match self.pop()? {
            Obj::Array(a, _) => Ok(a),
            _ => err("typecheck"),
        }
    }

    fn pop_nums(&mut self, n: usize) -> Result<Vec<f64>, Flow> {
        let mut v = vec![0.0; n];
        for i in (0..n).rev() {
            v[i] = self.pop_num()?;
        }
        Ok(v)
    }

    // ---- scanning ------------------------------------------------------------------------

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c == b'%' {
                while self.pos < self.src.len()
                    && self.src[self.pos] != b'\n'
                    && self.src[self.pos] != b'\r'
                {
                    self.pos += 1;
                }
            } else if c.is_ascii_whitespace() || c == 0 {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    /// The next token of the file as an object, `}` and `{` as names, `None` at the end.
    fn scan(&mut self) -> Result<Option<Obj>, Flow> {
        self.skip_ws();
        let Some(&c) = self.src.get(self.pos) else {
            return Ok(None);
        };
        let at = self.pos;
        match c {
            b'(' => {
                self.pos += 1;
                let s = self.scan_string()?;
                self.spend(s.len())?;
                Ok(Some(Obj::Str(Rc::new(RefCell::new(s)))))
            }
            b'<' => {
                if self.src.get(at + 1) == Some(&b'<') {
                    self.pos += 2;
                    return Ok(Some(Obj::Name(Rc::from("<<"), true)));
                }
                self.pos += 1;
                if self.src.get(self.pos) == Some(&b'~') {
                    // ASCII85 data is not decoded.
                    while self.pos + 1 < self.src.len()
                        && !(self.src[self.pos] == b'~' && self.src[self.pos + 1] == b'>')
                    {
                        self.pos += 1;
                    }
                    self.pos = (self.pos + 2).min(self.src.len());
                    return Ok(Some(Obj::Str(Rc::new(RefCell::new(Vec::new())))));
                }
                let mut out = Vec::new();
                let mut hi: Option<u8> = None;
                while self.pos < self.src.len() {
                    let d = self.src[self.pos];
                    self.pos += 1;
                    if d == b'>' {
                        break;
                    }
                    if let Some(v) = (d as char).to_digit(16) {
                        match hi.take() {
                            Some(h) => out.push(h << 4 | v as u8),
                            None => hi = Some(v as u8),
                        }
                    }
                }
                if let Some(h) = hi {
                    out.push(h << 4);
                }
                self.spend(out.len())?;
                Ok(Some(Obj::Str(Rc::new(RefCell::new(out)))))
            }
            b'>' => {
                self.pos += 1;
                if self.src.get(self.pos) == Some(&b'>') {
                    self.pos += 1;
                }
                Ok(Some(Obj::Name(Rc::from(">>"), true)))
            }
            b'[' | b']' | b'{' | b'}' => {
                self.pos += 1;
                Ok(Some(Obj::Name(
                    Rc::from((c as char).to_string().as_str()),
                    true,
                )))
            }
            b')' => {
                self.pos += 1;
                self.scan()
            }
            b'/' => {
                self.pos += 1;
                let immediate = self.src.get(self.pos) == Some(&b'/');
                if immediate {
                    self.pos += 1;
                }
                let w = self.word();
                if immediate {
                    let key = format!("n:{w}");
                    for d in self.dicts.iter().rev() {
                        if let Some(v) = d.borrow().map.get(&key) {
                            return Ok(Some(v.clone()));
                        }
                    }
                }
                Ok(Some(Obj::Name(Rc::from(w.as_str()), false)))
            }
            _ => {
                let w = self.word();
                if w.is_empty() {
                    self.pos += 1;
                    return self.scan();
                }
                Ok(Some(match parse_number(&w) {
                    Some(n) => n,
                    None => Obj::Name(Rc::from(w.as_str()), true),
                }))
            }
        }
    }

    fn word(&mut self) -> String {
        let s = self.pos;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c.is_ascii_whitespace()
                || c == 0
                || matches!(
                    c,
                    b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
                )
            {
                break;
            }
            self.pos += 1;
        }
        String::from_utf8_lossy(&self.src[s..self.pos])
            .chars()
            .take(200)
            .collect()
    }

    fn scan_string(&mut self) -> Result<Vec<u8>, Flow> {
        let mut out = Vec::new();
        let mut depth = 1;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            self.pos += 1;
            match c {
                b'(' => {
                    depth += 1;
                    out.push(c);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(c);
                }
                b'\\' => {
                    let Some(&e) = self.src.get(self.pos) else {
                        break;
                    };
                    self.pos += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.src.get(self.pos) == Some(&b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut v = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.src.get(self.pos) {
                                    Some(&d @ b'0'..=b'7') => {
                                        v = v * 8 + u32::from(d - b'0');
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v as u8);
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(c),
            }
            if out.len() > 8 * 1024 * 1024 {
                return err("limitcheck");
            }
        }
        Ok(out)
    }

    /// Reads a procedure body after its `{`.
    fn scan_proc(&mut self, level: usize) -> Result<Obj, Flow> {
        if level > 100 {
            return err("limitcheck");
        }
        let mut body = Vec::new();
        loop {
            let Some(t) = self.scan()? else {
                return err("syntaxerror");
            };
            self.tick()?;
            if body.len() > MAX_PROC_TOKENS {
                return err("limitcheck");
            }
            match &t {
                Obj::Name(n, true) if &**n == "}" => break,
                Obj::Name(n, true) if &**n == "{" => body.push(self.scan_proc(level + 1)?),
                _ => body.push(t),
            }
        }
        self.spend(body.len())?;
        Ok(Obj::Array(Rc::new(RefCell::new(body)), true))
    }

    // ---- execution -----------------------------------------------------------------------

    fn run_program(&mut self) {
        loop {
            let t = match self.scan() {
                Ok(Some(t)) => t,
                Ok(None) => break,
                Err(Flow::Quit) => break,
                Err(_) => break,
            };
            if let Err(Flow::Quit) = self.tick() {
                break;
            }
            match self.exec_token(t) {
                Ok(()) => {}
                Err(Flow::Quit) => break,
                Err(Flow::Error(e)) => {
                    self.errors += 1;
                    if self.errors <= 3 {
                        self.notes.push(format!(
                            "The file caused the PostScript error '{e}'; the interpreter went on \
                             with the next command."
                        ));
                    }
                    if self.errors > MAX_ERRORS {
                        self.notes
                            .push("Too many PostScript errors; reading stopped.".into());
                        break;
                    }
                    // A failed command leaves its operands behind in a real interpreter too;
                    // keep the stack small so later commands still find their own.
                    if self.stack.len() > 200 {
                        self.stack.clear();
                    }
                }
                Err(Flow::Exit) | Err(Flow::Stop) => {}
            }
        }
    }

    fn exec_token(&mut self, t: Obj) -> R {
        match t {
            Obj::Name(n, true) => {
                if &*n == "{" {
                    let p = self.scan_proc(0)?;
                    return self.push(p);
                }
                self.exec_name(&n)
            }
            other => self.push(other),
        }
    }

    fn exec_obj(&mut self, o: &Obj) -> R {
        match o {
            Obj::Array(body, true) => self.run_proc(body),
            Obj::Name(n, true) => self.exec_name(n),
            Obj::File => Ok(()),
            other => self.push(other.clone()),
        }
    }

    fn run_proc(&mut self, body: &Rc<RefCell<Vec<Obj>>>) -> R {
        if self.depth >= MAX_NESTING {
            return err("limitcheck");
        }
        self.depth += 1;
        let mut i = 0;
        let r = loop {
            let item = match body.borrow().get(i) {
                Some(o) => o.clone(),
                None => break Ok(()),
            };
            i += 1;
            if let Err(f) = self.tick() {
                break Err(f);
            }
            let r = match item {
                Obj::Name(n, true) => self.exec_name(&n),
                other => self.push(other),
            };
            if r.is_err() {
                break r;
            }
        };
        self.depth -= 1;
        r
    }

    fn lookup(&self, key: &str) -> Option<Obj> {
        for d in self.dicts.iter().rev() {
            if let Some(v) = d.borrow().map.get(key) {
                return Some(v.clone());
            }
        }
        None
    }

    fn exec_name(&mut self, n: &Rc<str>) -> R {
        let key = format!("n:{n}");
        if let Some(v) = self.lookup(&key) {
            return match v {
                Obj::Array(body, true) => self.run_proc(&body),
                Obj::Name(m, true) if m != *n => {
                    if self.depth >= MAX_NESTING {
                        return err("limitcheck");
                    }
                    self.depth += 1;
                    let r = self.exec_name(&m);
                    self.depth -= 1;
                    r
                }
                Obj::Name(_, true) => self.builtin(n),
                other => self.push(other),
            };
        }
        self.builtin(n)
    }

    fn truth_proc(&mut self, cond: bool, p: &Obj) -> R {
        if cond { self.exec_obj(p) } else { Ok(()) }
    }

    fn loop_body(&mut self, p: &Obj) -> Result<bool, Flow> {
        self.tick()?;
        match self.exec_obj(p) {
            Ok(()) => Ok(true),
            Err(Flow::Exit) => Ok(false),
            Err(e) => Err(e),
        }
    }

    // ---- graphics helpers ------------------------------------------------------------------

    fn user_to_dev(&self, x: f64, y: f64) -> Point {
        let (a, b) = apply(&self.gs.ctm, x, y);
        Point::new(a, b)
    }

    fn check_path(&mut self) -> R {
        if self.gs.path.elements().len() > MAX_SEGMENTS {
            self.note_once(
                "pathsize",
                "A path in the file is longer than the program allows; it was cut.".into(),
            );
            return err("limitcheck");
        }
        Ok(())
    }

    fn move_to(&mut self, x: f64, y: f64) -> R {
        let p = self.user_to_dev(x, y);
        if !(p.x.is_finite() && p.y.is_finite()) {
            return err("undefinedresult");
        }
        self.gs.path.move_to(p);
        self.gs.cur = Some(p);
        self.gs.start = Some(p);
        self.check_path()
    }

    fn line_to(&mut self, x: f64, y: f64) -> R {
        if self.gs.cur.is_none() {
            return err("nocurrentpoint");
        }
        let p = self.user_to_dev(x, y);
        if !(p.x.is_finite() && p.y.is_finite()) {
            return err("undefinedresult");
        }
        self.gs.path.line_to(p);
        self.gs.cur = Some(p);
        self.check_path()
    }

    fn curve_to(&mut self, v: [f64; 6]) -> R {
        if self.gs.cur.is_none() {
            return err("nocurrentpoint");
        }
        let p1 = self.user_to_dev(v[0], v[1]);
        let p2 = self.user_to_dev(v[2], v[3]);
        let p3 = self.user_to_dev(v[4], v[5]);
        if ![p1, p2, p3]
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite())
        {
            return err("undefinedresult");
        }
        self.gs.path.curve_to(p1, p2, p3);
        self.gs.cur = Some(p3);
        self.check_path()
    }

    /// The current point in user space.
    fn user_point(&self) -> Result<(f64, f64), Flow> {
        let p = self.gs.cur.ok_or(Flow::Error("nocurrentpoint".into()))?;
        let inv = invert(&self.gs.ctm).ok_or(Flow::Error("undefinedresult".into()))?;
        Ok(apply(&inv, p.x, p.y))
    }

    fn arc(&mut self, x: f64, y: f64, r: f64, a1: f64, a2: f64, ccw: bool) -> R {
        let mut sweep = a2 - a1;
        if ccw {
            while sweep < 0.0 {
                sweep += 360.0;
            }
            if sweep > 360.0 {
                sweep %= 360.0;
            }
        } else {
            while sweep > 0.0 {
                sweep -= 360.0;
            }
            if sweep < -360.0 {
                sweep %= 360.0;
            }
        }
        let n = ((sweep.abs() / 90.0).ceil() as usize).clamp(1, 4);
        let step = sweep.to_radians() / n as f64;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let start = a1.to_radians();
        let pt = |t: f64| (x + r * t.cos(), y + r * t.sin());
        let (sx, sy) = pt(start);
        if self.gs.cur.is_some() {
            self.line_to(sx, sy)?;
        } else {
            self.move_to(sx, sy)?;
        }
        for i in 0..n {
            let t0 = start + step * i as f64;
            let t1 = t0 + step;
            let (x0, y0) = pt(t0);
            let (x1, y1) = pt(t1);
            self.curve_to([
                x0 - k * r * t0.sin(),
                y0 + k * r * t0.cos(),
                x1 + k * r * t1.sin(),
                y1 - k * r * t1.cos(),
                x1,
                y1,
            ])?;
        }
        Ok(())
    }

    fn rect_path(&mut self, x: f64, y: f64, w: f64, h: f64) -> R {
        self.move_to(x, y)?;
        self.line_to(x + w, y)?;
        self.line_to(x + w, y + h)?;
        self.line_to(x, y + h)?;
        self.close_path();
        Ok(())
    }

    fn close_path(&mut self) {
        if self.gs.cur.is_some() {
            self.gs.path.close_path();
            self.gs.cur = self.gs.start;
        }
    }

    fn new_path(&mut self) {
        self.gs.path = BezPath::new();
        self.gs.cur = None;
        self.gs.start = None;
    }

    fn room(&mut self) -> bool {
        if self.items >= MAX_PAGE_ITEMS || self.budget.items >= MAX_ITEMS {
            if !self.full {
                self.full = true;
                self.notes.push(
                    "The file has more objects than the program imports at once; the rest was \
                     left out."
                        .into(),
                );
            }
            return false;
        }
        self.items += 1;
        self.budget.items += 1;
        true
    }

    fn top(&mut self) -> &mut Frame {
        let n = self.frames.len() - 1;
        &mut self.frames[n]
    }

    fn stroke_style(&self) -> StrokeStyle {
        let k = scale_of(&self.gs.ctm);
        let width = if self.gs.width <= 0.0 {
            1.0
        } else {
            (self.gs.width * k).max(0.05) as f32
        };
        StrokeStyle {
            paint: Paint::Solid(self.gs.colour),
            width,
            cap: self.gs.cap,
            join: self.gs.join,
            miter_limit: self.gs.miter.clamp(1.0, 100.0) as f32,
            dash: if self.gs.dash.iter().all(|d| *d <= 0.0) {
                Vec::new()
            } else {
                self.gs
                    .dash
                    .iter()
                    .take(16)
                    .map(|d| (d.max(0.0) * k) as f32)
                    .collect()
            },
            brush: None,
            opts: nvp_core::StrokeOpts {
                dash_offset: (self.gs.dash_offset * k) as f32,
                ..Default::default()
            },
        }
    }

    fn add_shape(&mut self, fill: Option<Paint>, rule: FillRule, stroke: Option<StrokeStyle>) {
        if fill.is_none() && stroke.is_none() {
            return;
        }
        let parts = subpaths(&self.gs.path, Affine::IDENTITY);
        if parts.is_empty() {
            return;
        }
        for paths in split_parts(parts) {
            if !self.room() {
                return;
            }
            self.shapes += 1;
            let name = format!("Path {}", self.shapes);
            self.top().items.push(SvgItem::Shape(SvgShape {
                name,
                id: String::new(),
                data: VectorData {
                    paths,
                    fill: fill.clone(),
                    stroke: stroke.clone(),
                    fill_rule: rule,
                    ..VectorData::default()
                },
                opacity: 1.0,
                blend: BlendMode::Normal,
                drawn: None,
            }));
        }
    }

    fn fill(&mut self, rule: FillRule) {
        if self.gs.colour[3] == 0 || self.gs.path.elements().is_empty() {
            return;
        }
        let before = self.top().items.len();
        let paint = Paint::Solid(self.gs.colour);
        self.add_shape(Some(paint), rule, None);
        let after = self.top().items.len();
        self.last_fill =
            (after == before + 1).then(|| (self.gs.path.clone(), self.frames.len(), after));
    }

    fn stroke(&mut self) {
        if self.gs.colour[3] == 0 || self.gs.path.elements().is_empty() {
            return;
        }
        let st = self.stroke_style();
        let len = self.top().items.len();
        let depth = self.frames.len();
        let same = self
            .last_fill
            .as_ref()
            .is_some_and(|(p, d, n)| *p == self.gs.path && *d == depth && *n == len);
        self.last_fill = None;
        if same
            && let Some(SvgItem::Shape(sh)) = self.top().items.last_mut()
            && sh.data.stroke.is_none()
        {
            sh.data.stroke = Some(st);
            return;
        }
        self.add_shape(None, FillRule::NonZero, Some(st));
    }

    /// Finishes the top frame into the one below.
    fn pop_frame(&mut self) {
        if self.frames.len() <= 1 {
            return;
        }
        let Some(f) = self.frames.pop() else {
            return;
        };
        if f.items.is_empty() {
            return;
        }
        let Some((clip, even_odd)) = f.clip else {
            self.top().items.extend(f.items);
            return;
        };
        let inside = items_bounds(&f.items);
        let rect = path_rect(&clip);
        if let (Some(r), Some(b)) = (rect, inside)
            && r.x0 <= b.x0 + 0.5
            && r.y0 <= b.y0 + 0.5
            && r.x1 >= b.x1 - 0.5
            && r.y1 >= b.y1 - 0.5
        {
            self.top().items.extend(f.items);
            return;
        }
        if let Some(b) = inside
            && rect.is_some()
            && b.intersect(clip.bounding_box()).is_zero_area()
        {
            return;
        }
        match self.clip_mask(&clip, even_odd, inside) {
            Some(mask) if self.room() => {
                self.top().items.push(SvgItem::Group(SvgGroup {
                    name: "Clip".into(),
                    opacity: 1.0,
                    blend: BlendMode::Normal,
                    mask: Some(mask),
                    blur: None,
                    shadow: None,
                    overlay: None,
                    children: f.items,
                }));
            }
            _ => {
                self.note_once(
                    "clip",
                    "Some clip paths were left out (too many pixels for their masks); what they \
                     clipped shows whole."
                        .into(),
                );
                self.top().items.extend(f.items);
            }
        }
    }

    fn clip_mask(
        &mut self,
        clip: &BezPath,
        even_odd: bool,
        inside: Option<Rect>,
    ) -> Option<SvgMask> {
        let mut r = clip.bounding_box();
        if let Some(b) = inside {
            r = r.intersect(b);
        }
        let r = r.intersect(Rect::new(0.0, 0.0, self.canvas.0, self.canvas.1));
        if !r.is_finite() || r.width() < 0.5 || r.height() < 0.5 {
            return Some(SvgMask {
                scale: 1.0,
                x: 0,
                y: 0,
                w: 1,
                h: 1,
                data: vec![0],
            });
        }
        let (x, y) = (r.x0.floor() as i32, r.y0.floor() as i32);
        let w = (r.x1.ceil() as i32 - x).max(1) as u32;
        let h = (r.y1.ceil() as i32 - y).max(1) as u32;
        let px = u64::from(w) * u64::from(h);
        if self.budget.mask_pixels + px > MAX_MASK_TOTAL {
            return None;
        }
        let data = coverage(clip, even_odd, x, y, w, h)?;
        self.budget.mask_pixels += px;
        Some(SvgMask {
            scale: 1.0,
            x,
            y,
            w,
            h,
            data,
        })
    }

    fn clip(&mut self, even_odd: bool) {
        if self.gs.path.elements().is_empty() {
            return;
        }
        if self.frames.len() > MAX_DEPTH {
            self.note_once(
                "clipdepth",
                "The file nests clip paths too deeply; the deepest ones were left out.".into(),
            );
            return;
        }
        let path = self.gs.path.clone();
        self.frames.push(Frame {
            clip: Some((path, even_odd)),
            items: Vec::new(),
        });
    }

    fn gsave(&mut self) -> R {
        if self.saved.len() >= MAX_GSTATES {
            return err("limitcheck");
        }
        let mut g = self.gs.clone();
        g.frames = self.frames.len();
        self.saved.push(g);
        Ok(())
    }

    fn grestore(&mut self) {
        if let Some(g) = self.saved.pop() {
            while self.frames.len() > g.frames.max(1) {
                self.pop_frame();
            }
            self.gs = g;
        }
    }

    fn set_rgb(&mut self, r: f64, g: f64, b: f64) {
        let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.gs.colour = [q(r), q(g), q(b), 255];
    }

    fn set_cmyk(&mut self, c: f64, m: f64, y: f64, k: f64) {
        let (c, m, y, k) = (
            c.clamp(0.0, 1.0),
            m.clamp(0.0, 1.0),
            y.clamp(0.0, 1.0),
            k.clamp(0.0, 1.0),
        );
        self.set_rgb(
            (1.0 - c) * (1.0 - k),
            (1.0 - m) * (1.0 - k),
            (1.0 - y) * (1.0 - k),
        );
    }

    fn matrix_arg(&mut self) -> Result<Rc<RefCell<Vec<Obj>>>, Flow> {
        let a = self.pop_array()?;
        if a.borrow().len() != 6 {
            return err("rangecheck");
        }
        Ok(a)
    }

    fn read_mat(a: &Rc<RefCell<Vec<Obj>>>) -> Result<Mat, Flow> {
        let v = a.borrow();
        let mut m = IDENT;
        for (i, o) in v.iter().take(6).enumerate() {
            m[i] = num(o)
                .filter(|x| x.is_finite())
                .ok_or(Flow::Error("typecheck".into()))?;
        }
        Ok(m)
    }

    fn write_mat(a: &Rc<RefCell<Vec<Obj>>>, m: &Mat) {
        let mut v = a.borrow_mut();
        v.clear();
        v.extend(m.iter().map(|x| Obj::Real(*x)));
    }

    fn top_is_matrix(&self) -> bool {
        matches!(self.stack.last(), Some(Obj::Array(a, false)) if a.borrow().len() == 6)
    }

    fn show(&mut self, text: &[u8]) -> R {
        let Some(font) = self.gs.font.clone() else {
            return err("invalidfont");
        };
        let Some(p) = self.gs.cur else {
            return err("nocurrentpoint");
        };
        let s: String = text
            .iter()
            .take(MAX_TEXT)
            .map(|&b| if b < 32 && b != b'\t' { ' ' } else { b as char })
            .collect();
        let trimmed = s.trim_end();
        let units = font.size * 0.5 * s.chars().count() as f64;
        // Advance along the baseline in user space.
        let (ax, ay) = apply_d(&self.gs.ctm, units, 0.0);
        let advance = Point::new(p.x + ax, p.y + ay);
        if trimmed.trim().is_empty() || trimmed.starts_with(char::is_whitespace) {
            self.gs.cur = Some(advance);
            return Ok(());
        }
        let px = font.size * scale_of(&self.gs.ctm);
        let (dx, dy) = apply_d(&self.gs.ctm, 1.0, 0.0);
        let len = (dx * dx + dy * dy).sqrt();
        if (0.5..20_000.0).contains(&px) && len > 1e-12 && self.room() {
            let (c, sn) = (dx / len, dy / len);
            let (families, bold, italic) = families_of(Some(&font.name));
            let colour = self.gs.colour;
            let data = TextData {
                text: trimmed.to_string(),
                family: families.first().cloned().unwrap_or_default(),
                bold,
                italic,
                size: px as f32,
                color: colour,
                ..TextData::default()
            };
            let label: String = trimmed.chars().take(30).collect();
            self.top().items.push(SvgItem::Text(SvgText {
                name: label,
                chunks: vec![SvgTextChunk {
                    data,
                    families: vec![families],
                    at: (0.0, 0.0),
                    anchor: SvgAnchor::Start,
                    scale: 1.0,
                    path_ref: None,
                }],
                to_page: [
                    c as f32, sn as f32, -sn as f32, c as f32, p.x as f32, p.y as f32,
                ],
                outlines: Vec::new(),
            }));
        }
        self.gs.cur = Some(advance);
        Ok(())
    }

    fn shading_fill(&mut self, d: &Rc<RefCell<Dict>>) -> R {
        let get = |k: &str| d.borrow().map.get(&format!("n:{k}")).cloned();
        let kind = get("ShadingType").and_then(|o| num(&o)).unwrap_or(0.0) as i64;
        let coords: Vec<f64> = match get("Coords") {
            Some(Obj::Array(a, _)) => a.borrow().iter().filter_map(num).collect(),
            _ => Vec::new(),
        };
        let space = match get("ColorSpace") {
            Some(Obj::Name(n, _)) => match &*n {
                "DeviceGray" => 1,
                "DeviceCMYK" => 4,
                _ => 3,
            },
            _ => 3,
        };
        let Some(func) = get("Function") else {
            return err("undefined");
        };
        let mut stops: Vec<GradientStop> = Vec::new();
        const STEPS: usize = 16;
        for i in 0..STEPS {
            let t = i as f64 / (STEPS - 1) as f64;
            let Some(c) = eval_function(&func, t, 0) else {
                self.note_once(
                    "shfn",
                    "A colour blend uses a function the program cannot read; it was left out."
                        .into(),
                );
                return Ok(());
            };
            let rgb = match (space, c.len()) {
                (1, n) if n >= 1 => [c[0], c[0], c[0]],
                (4, n) if n >= 4 => [
                    (1.0 - c[0]) * (1.0 - c[3]),
                    (1.0 - c[1]) * (1.0 - c[3]),
                    (1.0 - c[2]) * (1.0 - c[3]),
                ],
                (_, n) if n >= 3 => [c[0], c[1], c[2]],
                _ => return Ok(()),
            };
            let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            stops.push(GradientStop {
                pos: t as f32,
                color: [q(rgb[0]), q(rgb[1]), q(rgb[2]), 255],
            });
        }
        let ctm = self.gs.ctm;
        let paint = match (kind, coords.len()) {
            (2, 4..) => {
                let (a, b) = (
                    apply(&ctm, coords[0], coords[1]),
                    apply(&ctm, coords[2], coords[3]),
                );
                Paint::Linear {
                    from: (a.0 as f32, a.1 as f32),
                    to: (b.0 as f32, b.1 as f32),
                    stops,
                    spread: Spread::Pad,
                }
            }
            (3, 6..) => {
                let c = apply(&ctm, coords[3], coords[4]);
                let r1 = coords[5] * scale_of(&ctm);
                if r1.partial_cmp(&1e-6) != Some(std::cmp::Ordering::Greater) {
                    return Ok(());
                }
                let start = (coords[2] / coords[5]).clamp(0.0, 0.99) as f32;
                let stops = stops
                    .into_iter()
                    .map(|s| GradientStop {
                        pos: start + s.pos * (1.0 - start),
                        color: s.color,
                    })
                    .collect();
                Paint::Radial {
                    center: (c.0 as f32, c.1 as f32),
                    radius: r1 as f32,
                    stops,
                    spread: Spread::Pad,
                    warp: None,
                }
            }
            _ => {
                self.note_once(
                    "shtype",
                    "Only axial and radial colour blends are imported; others were left out."
                        .into(),
                );
                return Ok(());
            }
        };
        // It fills the clip: the part of the canvas inside the innermost clip's box.
        let mut area = Rect::new(0.0, 0.0, self.canvas.0, self.canvas.1);
        if let Some((p, _)) = self.frames.iter().rev().find_map(|f| f.clip.as_ref()) {
            area = area.intersect(p.bounding_box());
        }
        if !area.is_finite() || area.width() < 0.5 || area.height() < 0.5 || !self.room() {
            return Ok(());
        }
        let mut pb = BezPath::new();
        pb.move_to((area.x0, area.y0));
        pb.line_to((area.x1, area.y0));
        pb.line_to((area.x1, area.y1));
        pb.line_to((area.x0, area.y1));
        pb.close_path();
        let parts = subpaths(&pb, Affine::IDENTITY);
        self.shapes += 1;
        let name = format!("Gradient {}", self.shapes);
        self.top().items.push(SvgItem::Shape(SvgShape {
            name,
            id: String::new(),
            data: VectorData {
                paths: parts,
                fill: Some(paint),
                stroke: None,
                ..VectorData::default()
            },
            opacity: 1.0,
            blend: BlendMode::Normal,
            drawn: None,
        }));
        Ok(())
    }

    // ---- the operators ---------------------------------------------------------------------

    fn builtin(&mut self, n: &str) -> R {
        match n {
            // ---- stack
            "pop" => {
                self.pop()?;
            }
            "exch" => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(b)?;
                self.push(a)?;
            }
            "dup" => {
                let a = self.pop()?;
                self.push(a.clone())?;
                self.push(a)?;
            }
            "copy" => {
                if matches!(self.stack.last(), Some(Obj::Int(_)) | Some(Obj::Real(_))) {
                    let n = self.pop_int()?;
                    if n < 0 || n as usize > self.stack.len() {
                        return err("rangecheck");
                    }
                    let from = self.stack.len() - n as usize;
                    let items: Vec<Obj> = self.stack[from..].to_vec();
                    if self.stack.len() + items.len() > MAX_OPERANDS {
                        return err("stackoverflow");
                    }
                    self.stack.extend(items);
                } else {
                    // `array1 array2 copy`, `dict1 dict2 copy`, `string1 string2 copy`.
                    let dst = self.pop()?;
                    let src = self.pop()?;
                    match (&src, &dst) {
                        (Obj::Array(a, _), Obj::Array(b, _)) => {
                            let v: Vec<Obj> = a.borrow().clone();
                            let mut bb = b.borrow_mut();
                            if v.len() > bb.len() {
                                return err("rangecheck");
                            }
                            for (i, o) in v.iter().enumerate() {
                                bb[i] = o.clone();
                            }
                            drop(bb);
                            self.push(dst.clone())?;
                        }
                        (Obj::Dict(a), Obj::Dict(b)) => {
                            let m = a.borrow().map.clone();
                            self.spend(m.len())?;
                            b.borrow_mut().map.extend(m);
                            self.push(dst.clone())?;
                        }
                        (Obj::Str(a), Obj::Str(b)) => {
                            let v = a.borrow().clone();
                            let mut bb = b.borrow_mut();
                            if v.len() > bb.len() {
                                return err("rangecheck");
                            }
                            bb[..v.len()].copy_from_slice(&v);
                            drop(bb);
                            self.push(dst.clone())?;
                        }
                        _ => return err("typecheck"),
                    }
                }
            }
            "index" => {
                let n = self.pop_int()?;
                if n < 0 || n as usize >= self.stack.len() {
                    return err("rangecheck");
                }
                let o = self.stack[self.stack.len() - 1 - n as usize].clone();
                self.push(o)?;
            }
            "roll" => {
                let j = self.pop_int()?;
                let n = self.pop_int()?;
                if n < 0 || n as usize > self.stack.len() {
                    return err("rangecheck");
                }
                let n = n as usize;
                if n > 0 {
                    let from = self.stack.len() - n;
                    let j = j.rem_euclid(n as i64) as usize;
                    self.stack[from..].rotate_right(j);
                }
            }
            "clear" => self.stack.clear(),
            "count" => {
                let n = self.stack.len() as i64;
                self.push(Obj::Int(n))?;
            }
            "mark" | "[" | "<<" => {
                self.marks += 1;
                self.push(Obj::Mark)?;
            }
            "counttomark" => {
                let n = self.mark_distance()?;
                self.push(Obj::Int(n as i64))?;
            }
            "cleartomark" => {
                let n = self.mark_distance()?;
                let at = self.stack.len() - n - 1;
                self.stack.truncate(at);
            }
            "]" => {
                let n = self.mark_distance()?;
                let at = self.stack.len() - n;
                let items: Vec<Obj> = self.stack.drain(at..).collect();
                self.stack.pop();
                self.spend(items.len())?;
                self.push(arr(items))?;
            }
            ">>" => {
                let n = self.mark_distance()?;
                if n % 2 != 0 {
                    return err("rangecheck");
                }
                let at = self.stack.len() - n;
                let items: Vec<Obj> = self.stack.drain(at..).collect();
                self.stack.pop();
                self.spend(items.len())?;
                let mut d = Dict::default();
                for kv in items.chunks(2) {
                    if let Some(k) = key_of(&kv[0]) {
                        d.map.insert(k, kv[1].clone());
                    }
                }
                self.push(Obj::Dict(Rc::new(RefCell::new(d))))?;
            }
            // ---- arithmetic
            "add" | "sub" | "mul" => {
                let b = self.pop()?;
                let a = self.pop()?;
                let r = match (&a, &b) {
                    (Obj::Int(x), Obj::Int(y)) => {
                        let v = match n {
                            "add" => x.checked_add(*y),
                            "sub" => x.checked_sub(*y),
                            _ => x.checked_mul(*y),
                        };
                        match v {
                            Some(v) => Obj::Int(v),
                            None => {
                                let (x, y) = (*x as f64, *y as f64);
                                Obj::Real(match n {
                                    "add" => x + y,
                                    "sub" => x - y,
                                    _ => x * y,
                                })
                            }
                        }
                    }
                    _ => {
                        let (Some(x), Some(y)) = (num(&a), num(&b)) else {
                            return err("typecheck");
                        };
                        Obj::Real(match n {
                            "add" => x + y,
                            "sub" => x - y,
                            _ => x * y,
                        })
                    }
                };
                self.push(finite(r)?)?;
            }
            "div" => {
                let b = self.pop_num()?;
                let a = self.pop_num()?;
                if b == 0.0 {
                    return err("undefinedresult");
                }
                self.push(Obj::Real(a / b))?;
            }
            "idiv" => {
                let b = self.pop_int()?;
                let a = self.pop_int()?;
                if b == 0 {
                    return err("undefinedresult");
                }
                self.push(Obj::Int(a.wrapping_div(b)))?;
            }
            "mod" => {
                let b = self.pop_int()?;
                let a = self.pop_int()?;
                if b == 0 {
                    return err("undefinedresult");
                }
                self.push(Obj::Int(a.wrapping_rem(b)))?;
            }
            "neg" => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Int(i.saturating_neg()))?,
                o => {
                    let v = num(&o).ok_or(Flow::Error("typecheck".into()))?;
                    self.push(Obj::Real(-v))?
                }
            },
            "abs" => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Int(i.saturating_abs()))?,
                o => {
                    let v = num(&o).ok_or(Flow::Error("typecheck".into()))?;
                    self.push(Obj::Real(v.abs()))?
                }
            },
            "ceiling" | "floor" | "round" | "truncate" => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Int(i))?,
                o => {
                    let v = num(&o).ok_or(Flow::Error("typecheck".into()))?;
                    self.push(Obj::Real(match n {
                        "ceiling" => v.ceil(),
                        "floor" => v.floor(),
                        "round" => (v + 0.5).floor(),
                        _ => v.trunc(),
                    }))?
                }
            },
            "sqrt" => {
                let v = self.pop_num()?;
                if v < 0.0 {
                    return err("rangecheck");
                }
                self.push(Obj::Real(v.sqrt()))?;
            }
            "sin" | "cos" => {
                let v = self.pop_num()?.to_radians();
                self.push(Obj::Real(if n == "sin" { v.sin() } else { v.cos() }))?;
            }
            "atan" => {
                let den = self.pop_num()?;
                let numr = self.pop_num()?;
                if den == 0.0 && numr == 0.0 {
                    return err("undefinedresult");
                }
                let mut a = numr.atan2(den).to_degrees();
                if a < 0.0 {
                    a += 360.0;
                }
                self.push(Obj::Real(a))?;
            }
            "exp" => {
                let e = self.pop_num()?;
                let b = self.pop_num()?;
                self.push(finite(Obj::Real(b.powf(e)))?)?;
            }
            "ln" | "log" => {
                let v = self.pop_num()?;
                if v <= 0.0 {
                    return err("rangecheck");
                }
                self.push(Obj::Real(if n == "ln" { v.ln() } else { v.log10() }))?;
            }
            "rand" => self.push(Obj::Int(4))?,
            "srand" => {
                self.pop()?;
            }
            "rrand" => self.push(Obj::Int(0))?,
            "cvi" => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Int(i))?,
                Obj::Real(r) if r.is_finite() => self.push(Obj::Int(r.trunc() as i64))?,
                Obj::Str(s) => {
                    let t = String::from_utf8_lossy(&s.borrow()).trim().to_string();
                    match parse_number(&t) {
                        Some(Obj::Int(i)) => self.push(Obj::Int(i))?,
                        Some(Obj::Real(r)) => self.push(Obj::Int(r as i64))?,
                        _ => return err("syntaxerror"),
                    }
                }
                _ => return err("typecheck"),
            },
            "cvr" => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Real(i as f64))?,
                Obj::Real(r) => self.push(Obj::Real(r))?,
                Obj::Str(s) => {
                    let t = String::from_utf8_lossy(&s.borrow()).trim().to_string();
                    match parse_number(&t) {
                        Some(Obj::Int(i)) => self.push(Obj::Real(i as f64))?,
                        Some(Obj::Real(r)) => self.push(Obj::Real(r))?,
                        _ => return err("syntaxerror"),
                    }
                }
                _ => return err("typecheck"),
            },
            "cvs" => {
                let s = self.pop()?;
                let v = self.pop()?;
                let text = match &v {
                    Obj::Int(i) => i.to_string(),
                    Obj::Real(r) => format!("{r}"),
                    Obj::Bool(b) => b.to_string(),
                    Obj::Name(n, _) => n.to_string(),
                    Obj::Str(s) => String::from_utf8_lossy(&s.borrow()).to_string(),
                    _ => "--nostringval--".to_string(),
                };
                let Obj::Str(buf) = s else {
                    return err("typecheck");
                };
                let n = text.len().min(buf.borrow().len());
                buf.borrow_mut()[..n].copy_from_slice(&text.as_bytes()[..n]);
                let out: Vec<u8> = buf.borrow()[..n].to_vec();
                self.push(Obj::Str(Rc::new(RefCell::new(out))))?;
            }
            "cvn" => match self.pop()? {
                Obj::Str(s) => {
                    let t = String::from_utf8_lossy(&s.borrow()).to_string();
                    self.push(Obj::Name(Rc::from(t.as_str()), true))?
                }
                _ => return err("typecheck"),
            },
            "cvx" => match self.pop()? {
                Obj::Name(n, _) => self.push(Obj::Name(n, true))?,
                Obj::Array(a, _) => self.push(Obj::Array(a, true))?,
                o => self.push(o)?,
            },
            "cvlit" => match self.pop()? {
                Obj::Name(n, _) => self.push(Obj::Name(n, false))?,
                Obj::Array(a, _) => self.push(Obj::Array(a, false))?,
                o => self.push(o)?,
            },
            "xcheck" => {
                let o = self.pop()?;
                self.push(Obj::Bool(matches!(
                    o,
                    Obj::Name(_, true) | Obj::Array(_, true)
                )))?;
            }
            "type" => {
                let o = self.pop()?;
                let t = match o {
                    Obj::Int(_) => "integertype",
                    Obj::Real(_) => "realtype",
                    Obj::Bool(_) => "booleantype",
                    Obj::Null => "nulltype",
                    Obj::Mark => "marktype",
                    Obj::Name(..) => "nametype",
                    Obj::Str(_) => "stringtype",
                    Obj::Array(..) => "arraytype",
                    Obj::Dict(_) => "dicttype",
                    Obj::File => "filetype",
                };
                self.push(Obj::Name(Rc::from(t), true))?;
            }
            // ---- relational, boolean
            "eq" | "ne" => {
                let b = self.pop()?;
                let a = self.pop()?;
                let e = objs_equal(&a, &b);
                self.push(Obj::Bool(if n == "eq" { e } else { !e }))?;
            }
            "gt" | "ge" | "lt" | "le" => {
                let b = self.pop()?;
                let a = self.pop()?;
                let ord = match (num(&a), num(&b)) {
                    (Some(x), Some(y)) => x.partial_cmp(&y),
                    _ => match (&a, &b) {
                        (Obj::Str(x), Obj::Str(y)) => Some(x.borrow().cmp(&y.borrow())),
                        _ => return err("typecheck"),
                    },
                };
                let Some(o) = ord else {
                    return err("undefinedresult");
                };
                use std::cmp::Ordering::*;
                self.push(Obj::Bool(match n {
                    "gt" => o == Greater,
                    "ge" => o != Less,
                    "lt" => o == Less,
                    _ => o != Greater,
                }))?;
            }
            "and" | "or" | "xor" => {
                let b = self.pop()?;
                let a = self.pop()?;
                match (a, b) {
                    (Obj::Bool(x), Obj::Bool(y)) => self.push(Obj::Bool(match n {
                        "and" => x && y,
                        "or" => x || y,
                        _ => x != y,
                    }))?,
                    (Obj::Int(x), Obj::Int(y)) => self.push(Obj::Int(match n {
                        "and" => x & y,
                        "or" => x | y,
                        _ => x ^ y,
                    }))?,
                    _ => return err("typecheck"),
                }
            }
            "not" => match self.pop()? {
                Obj::Bool(b) => self.push(Obj::Bool(!b))?,
                Obj::Int(i) => self.push(Obj::Int(!i))?,
                _ => return err("typecheck"),
            },
            "bitshift" => {
                let s = self.pop_int()?;
                let v = self.pop_int()?;
                let r = if s >= 64 || s <= -64 {
                    0
                } else if s >= 0 {
                    ((v as u64) << s) as i64
                } else {
                    ((v as u64) >> (-s)) as i64
                };
                self.push(Obj::Int(r))?;
            }
            "true" => self.push(Obj::Bool(true))?,
            "false" => self.push(Obj::Bool(false))?,
            "null" => self.push(Obj::Null)?,
            // ---- control
            "if" => {
                let p = self.pop()?;
                let c = self.pop_bool()?;
                self.truth_proc(c, &p)?;
            }
            "ifelse" => {
                let q = self.pop()?;
                let p = self.pop()?;
                let c = self.pop_bool()?;
                self.exec_obj(if c { &p } else { &q })?;
            }
            "exec" => {
                let o = self.pop()?;
                self.exec_obj(&o)?;
            }
            "repeat" => {
                let p = self.pop()?;
                let count = self.pop_int()?;
                for _ in 0..count.max(0) {
                    if !self.loop_body(&p)? {
                        break;
                    }
                }
            }
            "loop" => {
                let p = self.pop()?;
                while self.loop_body(&p)? {}
            }
            "for" => {
                let p = self.pop()?;
                let limit = self.pop()?;
                let inc = self.pop()?;
                let init = self.pop()?;
                if let (Obj::Int(i0), Obj::Int(d), Obj::Int(l)) = (&init, &inc, &limit) {
                    let (mut i, d, l) = (*i0, *d, *l);
                    if d == 0 {
                        return err("rangecheck");
                    }
                    while (d > 0 && i <= l) || (d < 0 && i >= l) {
                        self.push(Obj::Int(i))?;
                        if !self.loop_body(&p)? {
                            break;
                        }
                        i = match i.checked_add(d) {
                            Some(v) => v,
                            None => break,
                        };
                    }
                } else {
                    let (Some(mut i), Some(d), Some(l)) = (num(&init), num(&inc), num(&limit))
                    else {
                        return err("typecheck");
                    };
                    if d == 0.0 || !(i.is_finite() && d.is_finite() && l.is_finite()) {
                        return err("rangecheck");
                    }
                    while (d > 0.0 && i <= l) || (d < 0.0 && i >= l) {
                        self.push(Obj::Real(i))?;
                        if !self.loop_body(&p)? {
                            break;
                        }
                        i += d;
                    }
                }
            }
            "forall" => {
                let p = self.pop()?;
                let o = self.pop()?;
                match o {
                    Obj::Array(a, _) => {
                        let items: Vec<Obj> = a.borrow().clone();
                        for it in items {
                            self.push(it)?;
                            if !self.loop_body(&p)? {
                                break;
                            }
                        }
                    }
                    Obj::Str(s) => {
                        let bytes: Vec<u8> = s.borrow().clone();
                        for b in bytes {
                            self.push(Obj::Int(i64::from(b)))?;
                            if !self.loop_body(&p)? {
                                break;
                            }
                        }
                    }
                    Obj::Dict(d) => {
                        let items: Vec<(String, Obj)> = d
                            .borrow()
                            .map
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        for (k, v) in items {
                            self.push(key_to_obj(&k))?;
                            self.push(v)?;
                            if !self.loop_body(&p)? {
                                break;
                            }
                        }
                    }
                    _ => return err("typecheck"),
                }
            }
            "exit" => return Err(Flow::Exit),
            "stop" => return Err(Flow::Stop),
            "quit" => return Err(Flow::Quit),
            "stopped" => {
                let p = self.pop()?;
                let depth = (self.depth, self.saved.len());
                match self.exec_obj(&p) {
                    Ok(()) => self.push(Obj::Bool(false))?,
                    Err(Flow::Stop) | Err(Flow::Error(_)) => {
                        self.depth = depth.0;
                        self.push(Obj::Bool(true))?;
                    }
                    Err(e) => return Err(e),
                }
            }
            "countexecstack" => self.push(Obj::Int(self.depth as i64))?,
            // ---- dictionaries, arrays, strings
            "dict" => {
                let n = self.pop_int()?;
                if !(0..=100_000).contains(&n) {
                    return err("rangecheck");
                }
                self.spend(n as usize / 4 + 1)?;
                self.push(Obj::Dict(Rc::new(RefCell::new(Dict::default()))))?;
            }
            "begin" => match self.pop()? {
                Obj::Dict(d) => {
                    if self.dicts.len() >= MAX_DICT_STACK {
                        return err("dictstackoverflow");
                    }
                    self.dicts.push(d);
                }
                _ => return err("typecheck"),
            },
            "end" => {
                if self.dicts.len() <= 2 {
                    return err("dictstackunderflow");
                }
                self.dicts.pop();
            }
            "currentdict" => {
                let d = self
                    .dicts
                    .last()
                    .cloned()
                    .ok_or(Flow::Error("dictstackunderflow".into()))?;
                self.push(Obj::Dict(d))?;
            }
            "systemdict" => {
                let d = self.dicts[0].clone();
                self.push(Obj::Dict(d))?;
            }
            "userdict" | "globaldict" => {
                let d = self.dicts[1].clone();
                self.push(Obj::Dict(d))?;
            }
            "statusdict" | "errordict" | "$error" | "internaldict" => {
                self.push(Obj::Dict(Rc::new(RefCell::new(Dict::default()))))?;
            }
            "countdictstack" => self.push(Obj::Int(self.dicts.len() as i64))?,
            "def" => {
                let v = self.pop()?;
                let k = self.pop()?;
                let Some(key) = key_of(&k) else {
                    return err("typecheck");
                };
                self.spend(1)?;
                let top = self
                    .dicts
                    .last()
                    .cloned()
                    .ok_or(Flow::Error("dictstackunderflow".into()))?;
                let mut d = top.borrow_mut();
                if d.map.len() > 200_000 {
                    return err("dictfull");
                }
                d.map.insert(key, v);
            }
            "store" => {
                let v = self.pop()?;
                let k = self.pop()?;
                let Some(key) = key_of(&k) else {
                    return err("typecheck");
                };
                for d in self.dicts.iter().rev() {
                    if d.borrow().map.contains_key(&key) {
                        d.borrow_mut().map.insert(key, v);
                        return Ok(());
                    }
                }
                self.spend(1)?;
                if let Some(top) = self.dicts.last() {
                    top.borrow_mut().map.insert(key, v);
                }
            }
            "load" => {
                let k = self.pop()?;
                let Some(key) = key_of(&k) else {
                    return err("typecheck");
                };
                match self.lookup(&key) {
                    Some(v) => self.push(v)?,
                    None => match k {
                        // An operator: loading it gives the name to execute.
                        Obj::Name(n, _) => self.push(Obj::Name(n, true))?,
                        _ => return err("undefined"),
                    },
                }
            }
            "known" => {
                let k = self.pop()?;
                let d = self.pop()?;
                let (Obj::Dict(d), Some(key)) = (d, key_of(&k)) else {
                    return err("typecheck");
                };
                let r = d.borrow().map.contains_key(&key);
                self.push(Obj::Bool(r))?;
            }
            "where" => {
                let k = self.pop()?;
                let Some(key) = key_of(&k) else {
                    return err("typecheck");
                };
                let found = self
                    .dicts
                    .iter()
                    .rev()
                    .find(|d| d.borrow().map.contains_key(&key))
                    .cloned();
                match found {
                    Some(d) => {
                        self.push(Obj::Dict(d))?;
                        self.push(Obj::Bool(true))?;
                    }
                    None => self.push(Obj::Bool(false))?,
                }
            }
            "undef" => {
                let k = self.pop()?;
                let d = self.pop()?;
                if let (Obj::Dict(d), Some(key)) = (d, key_of(&k)) {
                    d.borrow_mut().map.remove(&key);
                }
            }
            "maxlength" => {
                let d = self.pop()?;
                let Obj::Dict(d) = d else {
                    return err("typecheck");
                };
                let n = d.borrow().map.len() as i64 + 100;
                self.push(Obj::Int(n))?;
            }
            "length" => {
                let o = self.pop()?;
                let n = match o {
                    Obj::Array(a, _) => a.borrow().len(),
                    Obj::Str(s) => s.borrow().len(),
                    Obj::Dict(d) => d.borrow().map.len(),
                    Obj::Name(n, _) => n.len(),
                    _ => return err("typecheck"),
                };
                self.push(Obj::Int(n as i64))?;
            }
            "array" => {
                let n = self.pop_int()?;
                if !(0..=10_000_000).contains(&n) {
                    return err("rangecheck");
                }
                self.spend(n as usize)?;
                self.push(arr(vec![Obj::Null; n as usize]))?;
            }
            "string" => {
                let n = self.pop_int()?;
                if !(0..=10_000_000).contains(&n) {
                    return err("rangecheck");
                }
                self.spend(n as usize)?;
                self.push(Obj::Str(Rc::new(RefCell::new(vec![0; n as usize]))))?;
            }
            "aload" => {
                let a = self.pop_array()?;
                let items: Vec<Obj> = a.borrow().clone();
                if self.stack.len() + items.len() >= MAX_OPERANDS {
                    return err("stackoverflow");
                }
                self.stack.extend(items);
                self.push(Obj::Array(a, false))?;
            }
            "astore" => {
                let a = self.pop_array()?;
                let n = a.borrow().len();
                if n > self.stack.len() {
                    return err("stackunderflow");
                }
                let at = self.stack.len() - n;
                let items: Vec<Obj> = self.stack.drain(at..).collect();
                *a.borrow_mut() = items;
                self.push(Obj::Array(a, false))?;
            }
            "get" => {
                let k = self.pop()?;
                let c = self.pop()?;
                match c {
                    Obj::Array(a, _) => {
                        let i = num(&k).ok_or(Flow::Error("typecheck".into()))? as i64;
                        let v = a
                            .borrow()
                            .get(usize::try_from(i).map_err(|_| Flow::Error("rangecheck".into()))?)
                            .cloned();
                        self.push(v.ok_or(Flow::Error("rangecheck".into()))?)?;
                    }
                    Obj::Str(s) => {
                        let i = num(&k).ok_or(Flow::Error("typecheck".into()))? as i64;
                        let v = s
                            .borrow()
                            .get(usize::try_from(i).map_err(|_| Flow::Error("rangecheck".into()))?)
                            .copied();
                        self.push(Obj::Int(i64::from(
                            v.ok_or(Flow::Error("rangecheck".into()))?,
                        )))?;
                    }
                    Obj::Dict(d) => {
                        let key = key_of(&k).ok_or(Flow::Error("typecheck".into()))?;
                        let (v, sys) = {
                            let b = d.borrow();
                            (b.map.get(&key).cloned(), b.system)
                        };
                        match v {
                            Some(v) => self.push(v)?,
                            None if sys => {
                                if let Obj::Name(n, _) = k {
                                    self.push(Obj::Name(n, true))?;
                                } else {
                                    return err("undefined");
                                }
                            }
                            None => return err("undefined"),
                        }
                    }
                    _ => return err("typecheck"),
                }
            }
            "put" => {
                let v = self.pop()?;
                let k = self.pop()?;
                let c = self.pop()?;
                match c {
                    Obj::Array(a, _) => {
                        let i = num(&k).ok_or(Flow::Error("typecheck".into()))? as i64;
                        let mut b = a.borrow_mut();
                        let i = usize::try_from(i).map_err(|_| Flow::Error("rangecheck".into()))?;
                        if i >= b.len() {
                            return err("rangecheck");
                        }
                        b[i] = v;
                    }
                    Obj::Str(s) => {
                        let i = num(&k).ok_or(Flow::Error("typecheck".into()))? as i64;
                        let mut b = s.borrow_mut();
                        let i = usize::try_from(i).map_err(|_| Flow::Error("rangecheck".into()))?;
                        if i >= b.len() {
                            return err("rangecheck");
                        }
                        b[i] = num(&v).ok_or(Flow::Error("typecheck".into()))? as u8;
                    }
                    Obj::Dict(d) => {
                        let key = key_of(&k).ok_or(Flow::Error("typecheck".into()))?;
                        self.spend(1)?;
                        d.borrow_mut().map.insert(key, v);
                    }
                    _ => return err("typecheck"),
                }
            }
            "getinterval" => {
                let count = self.pop_int()?;
                let index = self.pop_int()?;
                let c = self.pop()?;
                if index < 0 || count < 0 {
                    return err("rangecheck");
                }
                let (i, n) = (index as usize, count as usize);
                match c {
                    Obj::Array(a, x) => {
                        let v = a.borrow();
                        if i.checked_add(n).is_none_or(|e| e > v.len()) {
                            return err("rangecheck");
                        }
                        let part = v[i..i + n].to_vec();
                        drop(v);
                        self.spend(n)?;
                        self.push(Obj::Array(Rc::new(RefCell::new(part)), x))?;
                    }
                    Obj::Str(s) => {
                        let v = s.borrow();
                        if i.checked_add(n).is_none_or(|e| e > v.len()) {
                            return err("rangecheck");
                        }
                        let part = v[i..i + n].to_vec();
                        drop(v);
                        self.spend(n)?;
                        self.push(Obj::Str(Rc::new(RefCell::new(part))))?;
                    }
                    _ => return err("typecheck"),
                }
            }
            "putinterval" => {
                let src = self.pop()?;
                let index = self.pop_int()?;
                let dst = self.pop()?;
                if index < 0 {
                    return err("rangecheck");
                }
                let i = index as usize;
                match (dst, src) {
                    (Obj::Array(d, _), Obj::Array(s, _)) => {
                        let v: Vec<Obj> = s.borrow().clone();
                        let mut b = d.borrow_mut();
                        if i.checked_add(v.len()).is_none_or(|e| e > b.len()) {
                            return err("rangecheck");
                        }
                        for (k, o) in v.into_iter().enumerate() {
                            b[i + k] = o;
                        }
                    }
                    (Obj::Str(d), Obj::Str(s)) => {
                        let v: Vec<u8> = s.borrow().clone();
                        let mut b = d.borrow_mut();
                        if i.checked_add(v.len()).is_none_or(|e| e > b.len()) {
                            return err("rangecheck");
                        }
                        b[i..i + v.len()].copy_from_slice(&v);
                    }
                    _ => return err("typecheck"),
                }
            }
            "search" => {
                let seek = self.pop()?;
                let s = self.pop()?;
                let (Obj::Str(s), Obj::Str(k)) = (s.clone(), seek) else {
                    return err("typecheck");
                };
                let (hay, pat) = (s.borrow().clone(), k.borrow().clone());
                let at = if pat.is_empty() {
                    Some(0)
                } else {
                    hay.windows(pat.len()).position(|w| w == pat.as_slice())
                };
                match at {
                    Some(p) => {
                        let mk = |v: &[u8]| Obj::Str(Rc::new(RefCell::new(v.to_vec())));
                        self.push(mk(&hay[p + pat.len()..]))?;
                        self.push(mk(&hay[p..p + pat.len()]))?;
                        self.push(mk(&hay[..p]))?;
                        self.push(Obj::Bool(true))?;
                    }
                    None => {
                        self.push(Obj::Str(s))?;
                        self.push(Obj::Bool(false))?;
                    }
                }
            }
            // ---- no-ops that programs call
            "bind"
            | "readonly"
            | "executeonly"
            | "noaccess"
            | "rcheck"
            | "wcheck"
            | "setflat"
            | "setoverprint"
            | "setstrokeadjust"
            | "setsmoothness"
            | "setscreen"
            | "settransfer"
            | "setcolortransfer"
            | "setblackgeneration"
            | "setundercolorremoval"
            | "setglobal"
            | "setcacheparams"
            | "setuserparams"
            | "setpagedevice"
            | "showpage"
            | "copypage"
            | "erasepage"
            | "flush"
            | "flushfile"
            | "prompt"
            | "setmiterlimit_"
            | "vmreclaim"
            | "setvmthreshold"
            | "setpacking"
            | "setobjectformat"
            | "setsystemparams"
            | "setdevparams"
            | "sethalftone"
            | "setpagelabel"
            | "initclip"
            | "setopacityalpha"
            | "setfillconstantalpha"
            | "setstrokeconstantalpha"
            | "setblendmode"
            | "setshapealpha"
            | "setalphaisshape"
            | "settexturealpha"
            | "setfilter" => {
                match n {
                    "setpagedevice" => {
                        let _ = self.pop();
                    }
                    "setflat"
                    | "setoverprint"
                    | "setstrokeadjust"
                    | "setsmoothness"
                    | "setglobal"
                    | "setpacking"
                    | "setobjectformat"
                    | "settransfer"
                    | "setblackgeneration"
                    | "setundercolorremoval"
                    | "setuserparams"
                    | "setsystemparams"
                    | "setdevparams"
                    | "sethalftone"
                    | "setopacityalpha"
                    | "setfillconstantalpha"
                    | "setstrokeconstantalpha"
                    | "setblendmode"
                    | "setshapealpha"
                    | "setalphaisshape"
                    | "settexturealpha"
                    | "setfilter"
                    | "setvmthreshold"
                    | "setcacheparams" => {
                        let _ = self.pop();
                    }
                    "setscreen" => {
                        for _ in 0..3 {
                            let _ = self.pop();
                        }
                    }
                    "setcolortransfer" => {
                        for _ in 0..4 {
                            let _ = self.pop();
                        }
                    }
                    _ => {}
                }
                if n.starts_with("setopacity")
                    || n.starts_with("setfillconst")
                    || n.starts_with("setstrokeconst")
                    || n == "setblendmode"
                {
                    self.note_once(
                        "transparency",
                        "Transparency settings in the file were not imported.".into(),
                    );
                }
            }
            "vmstatus" => {
                for v in [0, 0, 0] {
                    self.push(Obj::Int(v))?;
                }
            }
            "currentglobal" | "currentpacking" => self.push(Obj::Bool(false))?,
            "languagelevel" => self.push(Obj::Int(2))?,
            "version" => self.push(Obj::Str(Rc::new(RefCell::new(b"3010".to_vec()))))?,
            "product" => self.push(Obj::Str(Rc::new(RefCell::new(b"Vecpixel".to_vec()))))?,
            "revision" | "serialnumber" => self.push(Obj::Int(1))?,
            "realtime" | "usertime" => self.push(Obj::Int(0))?,
            "=" | "==" | "print" | "pstack" | "stack" | "=only" => {
                if matches!(n, "=" | "==" | "print" | "=only") {
                    self.pop()?;
                }
            }
            "save" => {
                self.gsave()?;
                let id = self.saved.len() as i64;
                self.push(Obj::Int(-id))?;
            }
            "restore" => {
                let o = self.pop()?;
                if let Obj::Int(i) = o {
                    let want = (-i).max(0) as usize;
                    while self.saved.len() >= want.max(1) {
                        self.grestore();
                    }
                }
            }
            "currentfile" => self.push(Obj::File)?,
            "eexec" => {
                // An embedded font program: its encrypted data is skipped up to the
                // `cleartomark` that ends it.
                self.pop()?;
                self.note_once(
                    "fonts",
                    "Font programs in the file were not imported; text uses installed fonts."
                        .into(),
                );
                let rest = &self.src[self.pos..];
                match find(rest, b"cleartomark") {
                    Some(p) => self.pos += p + 11,
                    None => self.pos = self.src.len(),
                }
            }
            "image" | "imagemask" | "colorimage" => self.skip_image(n)?,
            // ---- graphics state
            "gsave" => self.gsave()?,
            "grestore" => self.grestore(),
            "grestoreall" => {
                while !self.saved.is_empty() {
                    self.grestore();
                }
            }
            "initgraphics" => {
                self.gs.ctm = self.initial;
                self.new_path();
                self.gs.colour = [0, 0, 0, 255];
                self.gs.width = 1.0;
            }
            "setlinewidth" => self.gs.width = self.pop_num()?.abs(),
            "currentlinewidth" => self.push(Obj::Real(self.gs.width))?,
            "setlinecap" => {
                self.gs.cap = match self.pop_int()? {
                    1 => LineCap::Round,
                    2 => LineCap::Square,
                    _ => LineCap::Butt,
                }
            }
            "setlinejoin" => {
                self.gs.join = match self.pop_int()? {
                    1 => LineJoin::Round,
                    2 => LineJoin::Bevel,
                    _ => LineJoin::Miter,
                }
            }
            "setmiterlimit" => self.gs.miter = self.pop_num()?,
            "currentmiterlimit" => self.push(Obj::Real(self.gs.miter))?,
            "setdash" => {
                let off = self.pop_num()?;
                let a = self.pop_array()?;
                self.gs.dash = a
                    .borrow()
                    .iter()
                    .take(16)
                    .filter_map(num)
                    .map(|v| v.abs())
                    .collect();
                self.gs.dash_offset = off;
            }
            "setgray" => {
                let g = self.pop_num()?;
                self.gs.space = Space::Gray;
                self.set_rgb(g, g, g);
            }
            "setrgbcolor" => {
                let v = self.pop_nums(3)?;
                self.gs.space = Space::Rgb;
                self.set_rgb(v[0], v[1], v[2]);
            }
            "setcmykcolor" => {
                let v = self.pop_nums(4)?;
                self.gs.space = Space::Cmyk;
                self.set_cmyk(v[0], v[1], v[2], v[3]);
            }
            "sethsbcolor" => {
                let v = self.pop_nums(3)?;
                let (r, g, b) = hsb(v[0], v[1], v[2]);
                self.gs.space = Space::Rgb;
                self.set_rgb(r, g, b);
            }
            "currentgray" => {
                let c = self.gs.colour;
                let g = (0.3 * f64::from(c[0]) + 0.59 * f64::from(c[1]) + 0.11 * f64::from(c[2]))
                    / 255.0;
                self.push(Obj::Real(g))?;
            }
            "currentrgbcolor" => {
                let c = self.gs.colour;
                for v in &c[..3] {
                    self.push(Obj::Real(f64::from(*v) / 255.0))?;
                }
            }
            "setcolorspace" => {
                let o = self.pop()?;
                let nm = match &o {
                    Obj::Name(n, _) => Some(n.to_string()),
                    Obj::Array(a, _) => match a.borrow().first() {
                        Some(Obj::Name(n, _)) => Some(n.to_string()),
                        _ => None,
                    },
                    _ => None,
                };
                self.gs.space = match nm.as_deref() {
                    Some("DeviceGray") | Some("CalGray") => Space::Gray,
                    Some("DeviceRGB") | Some("CalRGB") => Space::Rgb,
                    Some("DeviceCMYK") => Space::Cmyk,
                    _ => Space::Other,
                };
            }
            "setcolor" => {
                match self.gs.space {
                    Space::Gray => {
                        let g = self.pop_num()?;
                        self.set_rgb(g, g, g);
                    }
                    Space::Rgb => {
                        let v = self.pop_nums(3)?;
                        self.set_rgb(v[0], v[1], v[2]);
                    }
                    Space::Cmyk => {
                        let v = self.pop_nums(4)?;
                        self.set_cmyk(v[0], v[1], v[2], v[3]);
                    }
                    Space::Other => {
                        // A tint of a separation (or a pattern name): a grey of that tint.
                        let o = self.pop()?;
                        let t = num(&o).unwrap_or(1.0).clamp(0.0, 1.0);
                        self.set_rgb(1.0 - t, 1.0 - t, 1.0 - t);
                        self.note_once(
                            "space",
                            "Spot colours and other colour spaces were drawn as greys.".into(),
                        );
                    }
                }
            }
            "newpath" => self.new_path(),
            "moveto" => {
                let v = self.pop_nums(2)?;
                self.move_to(v[0], v[1])?;
            }
            "rmoveto" => {
                let v = self.pop_nums(2)?;
                let (x, y) = self.user_point()?;
                self.move_to(x + v[0], y + v[1])?;
            }
            "lineto" => {
                let v = self.pop_nums(2)?;
                self.line_to(v[0], v[1])?;
            }
            "rlineto" => {
                let v = self.pop_nums(2)?;
                let (x, y) = self.user_point()?;
                self.line_to(x + v[0], y + v[1])?;
            }
            "curveto" => {
                let v = self.pop_nums(6)?;
                self.curve_to([v[0], v[1], v[2], v[3], v[4], v[5]])?;
            }
            "rcurveto" => {
                let v = self.pop_nums(6)?;
                let (x, y) = self.user_point()?;
                self.curve_to([x + v[0], y + v[1], x + v[2], y + v[3], x + v[4], y + v[5]])?;
            }
            "closepath" => self.close_path(),
            "arc" | "arcn" => {
                let v = self.pop_nums(5)?;
                self.arc(v[0], v[1], v[2], v[3], v[4], n == "arc")?;
            }
            "arct" | "arcto" => {
                let v = self.pop_nums(5)?;
                let (t1, t2) = self.arcto(v[0], v[1], v[2], v[3], v[4])?;
                if n == "arcto" {
                    for x in [t1.0, t1.1, t2.0, t2.1] {
                        self.push(Obj::Real(x))?;
                    }
                }
            }
            "currentpoint" => {
                let (x, y) = self.user_point()?;
                self.push(Obj::Real(x))?;
                self.push(Obj::Real(y))?;
            }
            "flattenpath" | "reversepath" | "strokepath" | "initviewclip" | "viewclip" => {}
            "clippath" => {
                self.new_path();
                let (w, h) = self.canvas;
                let inv = invert(&self.gs.ctm).unwrap_or(IDENT);
                let a = apply(&inv, 0.0, 0.0);
                let b = apply(&inv, w, 0.0);
                let c = apply(&inv, w, h);
                let d = apply(&inv, 0.0, h);
                self.move_to(a.0, a.1)?;
                self.line_to(b.0, b.1)?;
                self.line_to(c.0, c.1)?;
                self.line_to(d.0, d.1)?;
                self.close_path();
            }
            "fill" => {
                self.fill(FillRule::NonZero);
                self.new_path();
            }
            "eofill" => {
                self.fill(FillRule::EvenOdd);
                self.new_path();
            }
            "stroke" => {
                self.stroke();
                self.new_path();
            }
            "clip" => self.clip(false),
            "eoclip" => self.clip(true),
            "rectfill" | "rectstroke" | "rectclip" => {
                let (x, y, w, h) = self.rect_args()?;
                let saved = (self.gs.path.clone(), self.gs.cur, self.gs.start);
                self.new_path();
                self.rect_path(x, y, w, h)?;
                match n {
                    "rectfill" => self.fill(FillRule::NonZero),
                    "rectstroke" => self.stroke(),
                    _ => self.clip(false),
                }
                self.gs.path = saved.0;
                self.gs.cur = saved.1;
                self.gs.start = saved.2;
            }
            "shfill" => match self.pop()? {
                Obj::Dict(d) => self.shading_fill(&d)?,
                _ => return err("typecheck"),
            },
            "pathbbox" => {
                let b = self.gs.path.bounding_box();
                let inv = invert(&self.gs.ctm).ok_or(Flow::Error("undefinedresult".into()))?;
                let a = apply(&inv, b.x0, b.y0);
                let c = apply(&inv, b.x1, b.y1);
                for v in [a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1)] {
                    self.push(Obj::Real(if v.is_finite() { v } else { 0.0 }))?;
                }
            }
            // ---- matrices
            "matrix" => self.push(arr(IDENT.iter().map(|v| Obj::Real(*v)).collect()))?,
            "identmatrix" => {
                let a = self.matrix_arg()?;
                Self::write_mat(&a, &IDENT);
                self.push(Obj::Array(a, false))?;
            }
            "currentmatrix" => {
                let a = self.matrix_arg()?;
                Self::write_mat(&a, &self.gs.ctm);
                self.push(Obj::Array(a, false))?;
            }
            "defaultmatrix" => {
                let a = self.matrix_arg()?;
                Self::write_mat(&a, &self.initial);
                self.push(Obj::Array(a, false))?;
            }
            "setmatrix" => {
                let a = self.matrix_arg()?;
                self.gs.ctm = Self::read_mat(&a)?;
            }
            "initmatrix" => self.gs.ctm = self.initial,
            "concat" => {
                let a = self.matrix_arg()?;
                let m = Self::read_mat(&a)?;
                self.gs.ctm = mul(&m, &self.gs.ctm);
            }
            "concatmatrix" => {
                let c = self.matrix_arg()?;
                let b = self.matrix_arg()?;
                let a = self.matrix_arg()?;
                let m = mul(&Self::read_mat(&a)?, &Self::read_mat(&b)?);
                Self::write_mat(&c, &m);
                self.push(Obj::Array(c, false))?;
            }
            "invertmatrix" => {
                let b = self.matrix_arg()?;
                let a = self.matrix_arg()?;
                let m =
                    invert(&Self::read_mat(&a)?).ok_or(Flow::Error("undefinedresult".into()))?;
                Self::write_mat(&b, &m);
                self.push(Obj::Array(b, false))?;
            }
            "translate" | "scale" | "rotate" => {
                let target = if self.top_is_matrix() {
                    Some(self.matrix_arg()?)
                } else {
                    None
                };
                let m = match n {
                    "translate" => {
                        let v = self.pop_nums(2)?;
                        [1.0, 0.0, 0.0, 1.0, v[0], v[1]]
                    }
                    "scale" => {
                        let v = self.pop_nums(2)?;
                        [v[0], 0.0, 0.0, v[1], 0.0, 0.0]
                    }
                    _ => {
                        let a = self.pop_num()?.to_radians();
                        [a.cos(), a.sin(), -a.sin(), a.cos(), 0.0, 0.0]
                    }
                };
                match target {
                    Some(t) => {
                        Self::write_mat(&t, &m);
                        self.push(Obj::Array(t, false))?;
                    }
                    None => self.gs.ctm = mul(&m, &self.gs.ctm),
                }
            }
            "transform" | "dtransform" | "itransform" | "idtransform" => {
                let m = if self.top_is_matrix() {
                    let a = self.matrix_arg()?;
                    Self::read_mat(&a)?
                } else {
                    self.gs.ctm
                };
                let v = self.pop_nums(2)?;
                let (x, y) = match n {
                    "transform" => apply(&m, v[0], v[1]),
                    "dtransform" => apply_d(&m, v[0], v[1]),
                    _ => {
                        let inv = invert(&m).ok_or(Flow::Error("undefinedresult".into()))?;
                        if n == "itransform" {
                            apply(&inv, v[0], v[1])
                        } else {
                            apply_d(&inv, v[0], v[1])
                        }
                    }
                };
                self.push(Obj::Real(x))?;
                self.push(Obj::Real(y))?;
            }
            // ---- text
            "findfont" => {
                let n = self.pop()?;
                let nm = match n {
                    Obj::Name(n, _) => n.to_string(),
                    Obj::Str(s) => String::from_utf8_lossy(&s.borrow()).to_string(),
                    _ => return err("typecheck"),
                };
                let mut d = Dict::default();
                d.map.insert("n:FontName".into(), name(&nm));
                d.map.insert("n:ScaleSize".into(), Obj::Real(1.0));
                self.push(Obj::Dict(Rc::new(RefCell::new(d))))?;
            }
            "scalefont" | "makefont" => {
                let size = if n == "scalefont" {
                    self.pop_num()?
                } else {
                    let a = self.matrix_arg()?;
                    scale_of(&Self::read_mat(&a)?)
                };
                let f = self.pop()?;
                let Obj::Dict(d) = f else {
                    return err("typecheck");
                };
                let mut nd = Dict::default();
                {
                    let b = d.borrow();
                    nd.map = b.map.clone();
                    let cur = b.map.get("n:ScaleSize").and_then(num).unwrap_or(1.0);
                    nd.map.insert("n:ScaleSize".into(), Obj::Real(cur * size));
                }
                self.push(Obj::Dict(Rc::new(RefCell::new(nd))))?;
            }
            "setfont" => {
                let f = self.pop()?;
                self.gs.font = font_of(&f);
            }
            "currentfont" => {
                let mut d = Dict::default();
                if let Some(f) = &self.gs.font {
                    d.map.insert("n:FontName".into(), name(&f.name));
                    d.map.insert("n:ScaleSize".into(), Obj::Real(f.size));
                }
                self.push(Obj::Dict(Rc::new(RefCell::new(d))))?;
            }
            "selectfont" => {
                let size = self.pop_num()?;
                let nm = match self.pop()? {
                    Obj::Name(n, _) => n.to_string(),
                    Obj::Str(s) => String::from_utf8_lossy(&s.borrow()).to_string(),
                    _ => return err("typecheck"),
                };
                self.gs.font = Some(Font {
                    name: nm.chars().take(120).collect(),
                    size: size.abs(),
                });
            }
            "show" => {
                let s = self.pop_str()?;
                self.show(&s)?;
            }
            "ashow" => {
                let s = self.pop_str()?;
                self.pop_nums(2)?;
                self.show(&s)?;
            }
            "widthshow" => {
                let s = self.pop_str()?;
                self.pop()?;
                self.pop_nums(2)?;
                self.show(&s)?;
            }
            "awidthshow" => {
                let s = self.pop_str()?;
                self.pop_nums(2)?;
                self.pop()?;
                self.pop_nums(2)?;
                self.show(&s)?;
            }
            "stringwidth" => {
                let s = self.pop_str()?;
                let size = self.gs.font.as_ref().map_or(0.0, |f| f.size);
                self.push(Obj::Real(size * 0.5 * s.len() as f64))?;
                self.push(Obj::Real(0.0))?;
            }
            "charpath" => {
                self.pop()?;
                self.pop_str()?;
                self.note_once(
                    "charpath",
                    "Letter outlines made by charpath were left out.".into(),
                );
            }
            "definefont" => {
                let f = self.pop()?;
                self.pop()?;
                self.push(f)?;
            }
            "currentcolor" | "currentcolorspace" => {}
            // Everything else: not available.
            other => {
                let c = self.unsupported.entry(other.to_string()).or_insert(0);
                *c += 1;
                if *c == 1 {
                    self.note_unsupported(other);
                }
                return err("undefined");
            }
        }
        Ok(())
    }

    fn note_unsupported(&mut self, op: &str) {
        let file_like = matches!(
            op,
            "file"
                | "run"
                | "deletefile"
                | "renamefile"
                | "status"
                | "filenameforall"
                | "readstring"
                | "readhexstring"
                | "readline"
                | "read"
                | "write"
                | "writestring"
                | "writehexstring"
                | "closefile"
                | "setfileposition"
                | "fileposition"
                | "bytesavailable"
                | "resourcestatus"
                | "findresource"
                | "defineresource"
                | "startjob"
                | "exitserver"
                | "token"
                | "currentdevparams"
        );
        let text = if file_like {
            format!(
                "The file used '{op}', which the program does not allow (no file or system \
                 operators are run); that command was skipped."
            )
        } else if self
            .notes
            .iter()
            .filter(|n| n.starts_with("The file used the operator"))
            .count()
            < 6
        {
            format!("The file used the operator '{op}', which is not supported; it was skipped.")
        } else {
            return;
        };
        self.notes.push(text);
    }

    fn mark_distance(&self) -> Result<usize, Flow> {
        for (n, o) in self.stack.iter().rev().enumerate() {
            if matches!(o, Obj::Mark) {
                return Ok(n);
            }
        }
        err("unmatchedmark")
    }

    fn pop_str(&mut self) -> Result<Vec<u8>, Flow> {
        match self.pop()? {
            Obj::Str(s) => Ok(s.borrow().clone()),
            Obj::Name(n, _) => Ok(n.as_bytes().to_vec()),
            _ => err("typecheck"),
        }
    }

    fn rect_args(&mut self) -> Result<(f64, f64, f64, f64), Flow> {
        if matches!(self.stack.last(), Some(Obj::Array(..))) {
            let a = self.pop_array()?;
            let v: Vec<f64> = a.borrow().iter().filter_map(num).collect();
            if v.len() < 4 {
                return err("rangecheck");
            }
            Ok((v[0], v[1], v[2], v[3]))
        } else {
            let v = self.pop_nums(4)?;
            Ok((v[0], v[1], v[2], v[3]))
        }
    }

    fn arcto(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, r: f64) -> Result<(Pt, Pt), Flow> {
        let (x0, y0) = self.user_point()?;
        let (d1x, d1y) = (x0 - x1, y0 - y1);
        let (d2x, d2y) = (x2 - x1, y2 - y1);
        let (l1, l2) = (d1x.hypot(d1y), d2x.hypot(d2y));
        if l1 < 1e-12 || l2 < 1e-12 || r <= 0.0 {
            self.line_to(x1, y1)?;
            return Ok(((x1, y1), (x1, y1)));
        }
        let (u1, u2) = ((d1x / l1, d1y / l1), (d2x / l2, d2y / l2));
        let cross = u1.0 * u2.1 - u1.1 * u2.0;
        let dot = (u1.0 * u2.0 + u1.1 * u2.1).clamp(-1.0, 1.0);
        let half = dot.acos() / 2.0;
        if cross.abs() < 1e-9 || half.tan().abs() < 1e-9 {
            self.line_to(x1, y1)?;
            return Ok(((x1, y1), (x1, y1)));
        }
        let t = r / half.tan();
        let p1 = (x1 + u1.0 * t, y1 + u1.1 * t);
        let p2 = (x1 + u2.0 * t, y1 + u2.1 * t);
        // The centre lies on the bisector.
        let bis = (u1.0 + u2.0, u1.1 + u2.1);
        let bl = bis.0.hypot(bis.1);
        if bl < 1e-12 {
            self.line_to(x1, y1)?;
            return Ok(((x1, y1), (x1, y1)));
        }
        let dist = r / half.sin();
        let c = (x1 + bis.0 / bl * dist, y1 + bis.1 / bl * dist);
        let a1 = (p1.1 - c.1).atan2(p1.0 - c.0).to_degrees();
        let a2 = (p2.1 - c.1).atan2(p2.0 - c.0).to_degrees();
        self.line_to(p1.0, p1.1)?;
        self.arc(c.0, c.1, r, a1, a2, cross < 0.0)?;
        Ok((p1, p2))
    }

    /// An image operator: its operands and, when the data follows in the file, the data are
    /// skipped; nothing is drawn.
    #[allow(unused_assignments)]
    fn skip_image(&mut self, op: &str) -> R {
        self.note_once(
            "image",
            "Pictures in the file were not imported (PostScript images are not supported).".into(),
        );
        let reads_file = |o: &Obj| -> bool {
            match o {
                Obj::File => true,
                Obj::Array(a, _) => a.borrow().iter().any(|x| {
                    matches!(x, Obj::File) || matches!(x, Obj::Name(n, _) if &**n == "currentfile")
                }),
                _ => false,
            }
        };
        let (mut w, mut h, mut bits, mut comps) = (0.0, 0.0, 8.0, 1.0);
        let mut in_file = false;
        if matches!(self.stack.last(), Some(Obj::Dict(_))) {
            let Obj::Dict(d) = self.pop()? else {
                return err("typecheck");
            };
            let get = |k: &str| d.borrow().map.get(&format!("n:{k}")).cloned();
            w = get("Width").and_then(|o| num(&o)).unwrap_or(0.0);
            h = get("Height").and_then(|o| num(&o)).unwrap_or(0.0);
            bits = get("BitsPerComponent").and_then(|o| num(&o)).unwrap_or(8.0);
            comps = if op == "imagemask" { 1.0 } else { 3.0 };
            in_file = get("DataSource").is_some_and(|o| reads_file(&o));
        } else {
            match op {
                "colorimage" => {
                    let n = self.pop_int()?;
                    let multi = self.pop_bool()?;
                    comps = n.clamp(1, 4) as f64;
                    let sources = if multi { comps as usize } else { 1 };
                    for _ in 0..sources {
                        in_file |= reads_file(&self.pop()?);
                    }
                    self.pop()?;
                    bits = self.pop_num()?;
                    h = self.pop_num()?;
                    w = self.pop_num()?;
                }
                "imagemask" => {
                    in_file = reads_file(&self.pop()?);
                    self.pop()?;
                    self.pop()?;
                    h = self.pop_num()?;
                    w = self.pop_num()?;
                    bits = 1.0;
                }
                _ => {
                    in_file = reads_file(&self.pop()?);
                    self.pop()?;
                    bits = self.pop_num()?;
                    h = self.pop_num()?;
                    w = self.pop_num()?;
                }
            }
        }
        if in_file {
            // Skip hexadecimal data: up to the picture's size, ending at the first non-hex byte.
            let want = (w * h * bits * comps / 8.0).clamp(0.0, 4.0e9) as u64;
            let limit = want.saturating_mul(2).saturating_add(64);
            let mut digits = 0u64;
            while self.pos < self.src.len() && digits < limit {
                let c = self.src[self.pos];
                if c.is_ascii_hexdigit() {
                    digits += 1;
                } else if !(c.is_ascii_whitespace() || c == b'>') {
                    break;
                }
                self.pos += 1;
            }
        }
        Ok(())
    }
}

/// A point in user space.
type Pt = (f64, f64);

fn find(hay: &[u8], pat: &[u8]) -> Option<usize> {
    hay.windows(pat.len()).position(|w| w == pat)
}

fn finite(o: Obj) -> Result<Obj, Flow> {
    match o {
        Obj::Real(r) if !r.is_finite() => err("undefinedresult"),
        o => Ok(o),
    }
}

fn objs_equal(a: &Obj, b: &Obj) -> bool {
    match (a, b) {
        (Obj::Bool(x), Obj::Bool(y)) => x == y,
        (Obj::Null, Obj::Null) | (Obj::Mark, Obj::Mark) => true,
        (Obj::Name(x, _), Obj::Name(y, _)) => x == y,
        (Obj::Str(x), Obj::Str(y)) => *x.borrow() == *y.borrow(),
        (Obj::Name(x, _), Obj::Str(y)) | (Obj::Str(y), Obj::Name(x, _)) => {
            x.as_bytes() == y.borrow().as_slice()
        }
        (Obj::Array(x, _), Obj::Array(y, _)) => Rc::ptr_eq(x, y),
        (Obj::Dict(x), Obj::Dict(y)) => Rc::ptr_eq(x, y),
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

fn key_to_obj(k: &str) -> Obj {
    match k.split_once(':') {
        Some(("i", v)) => Obj::Int(v.parse().unwrap_or(0)),
        Some(("b", v)) => Obj::Bool(v == "true"),
        Some((_, v)) => name(v),
        None => name(k),
    }
}

fn font_of(f: &Obj) -> Option<Font> {
    let Obj::Dict(d) = f else {
        return None;
    };
    let b = d.borrow();
    let nm = match b.map.get("n:FontName") {
        Some(Obj::Name(n, _)) => n.to_string(),
        _ => return None,
    };
    let size = b.map.get("n:ScaleSize").and_then(num).unwrap_or(1.0);
    Some(Font {
        name: nm.chars().take(120).collect(),
        size: size.abs(),
    })
}

fn hsb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let (h, s, v) = (h.clamp(0.0, 1.0), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let h6 = (h * 6.0) % 6.0;
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

/// A PostScript function (type 2 exponential, 3 stitching, or a dictionary of them) at `t`.
fn eval_function(f: &Obj, t: f64, depth: usize) -> Option<Vec<f64>> {
    if depth > 8 {
        return None;
    }
    let Obj::Dict(d) = f else {
        return None;
    };
    let get = |k: &str| d.borrow().map.get(&format!("n:{k}")).cloned();
    let nums = |o: Option<Obj>| -> Option<Vec<f64>> {
        match o {
            Some(Obj::Array(a, _)) => Some(a.borrow().iter().filter_map(num).collect()),
            _ => None,
        }
    };
    match get("FunctionType").and_then(|o| num(&o))? as i64 {
        2 => {
            let c0 = nums(get("C0")).unwrap_or_else(|| vec![0.0]);
            let c1 = nums(get("C1")).unwrap_or_else(|| vec![1.0]);
            let n = get("N").and_then(|o| num(&o)).unwrap_or(1.0);
            let k = if (n - 1.0).abs() < 1e-9 {
                t
            } else {
                t.clamp(0.0, 1.0).powf(n)
            };
            let len = c0.len().min(c1.len()).min(8);
            Some((0..len).map(|i| c0[i] + k * (c1[i] - c0[i])).collect())
        }
        3 => {
            let fns = match get("Functions")? {
                Obj::Array(a, _) => a.borrow().clone(),
                _ => return None,
            };
            let bounds = nums(get("Bounds")).unwrap_or_default();
            let enc = nums(get("Encode")).unwrap_or_default();
            let dom = nums(get("Domain"))
                .filter(|d| d.len() >= 2)
                .unwrap_or(vec![0.0, 1.0]);
            if fns.is_empty() || fns.len() > 64 {
                return None;
            }
            let t = t.clamp(dom[0], dom[1]);
            let mut edges = vec![dom[0]];
            edges.extend(bounds.iter().take(fns.len() - 1));
            edges.push(dom[1]);
            let mut i = 0;
            while i + 1 < fns.len() && t >= edges[i + 1] {
                i += 1;
            }
            let (lo, hi) = (edges[i], edges[i + 1]);
            let (e0, e1) = (
                enc.get(2 * i).copied().unwrap_or(0.0),
                enc.get(2 * i + 1).copied().unwrap_or(1.0),
            );
            let u = if (hi - lo).abs() < 1e-12 {
                e0
            } else {
                e0 + (t - lo) / (hi - lo) * (e1 - e0)
            };
            eval_function(&fns[i], u, depth + 1)
        }
        _ => None,
    }
}

fn parse_number(w: &str) -> Option<Obj> {
    let b = w.as_bytes();
    if b.is_empty() {
        return None;
    }
    if let Some((base, digits)) = w.split_once('#')
        && let Ok(base) = base.parse::<u32>()
        && (2..=36).contains(&base)
    {
        return i64::from_str_radix(digits, base).ok().map(Obj::Int);
    }
    let first = b[0];
    if !(first.is_ascii_digit() || matches!(first, b'+' | b'-' | b'.')) {
        return None;
    }
    if !b
        .iter()
        .all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        return None;
    }
    if let Ok(i) = w.parse::<i64>() {
        return Some(Obj::Int(i));
    }
    w.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(Obj::Real)
}

// ---------------------------------------------------------------------------------------------
// The import

/// The bounding box of the drawing in points: the `%%BoundingBox` comment, else US letter.
fn bounding_box(data: &[u8]) -> (f64, f64, f64, f64) {
    let head = &data[..data.len().min(256 * 1024)];
    let tail = &data[data.len().saturating_sub(256 * 1024)..];
    for hay in [head, tail] {
        for key in [&b"%%HiResBoundingBox:"[..], &b"%%BoundingBox:"[..]] {
            let mut from = 0;
            while let Some(p) = find(&hay[from..], key) {
                let s = from + p + key.len();
                let line: Vec<u8> = hay[s..]
                    .iter()
                    .take_while(|c| **c != b'\n' && **c != b'\r')
                    .copied()
                    .collect();
                let text = String::from_utf8_lossy(&line);
                let v: Vec<f64> = text
                    .split_whitespace()
                    .filter_map(|t| t.parse::<f64>().ok())
                    .filter(|x| x.is_finite())
                    .collect();
                if v.len() >= 4
                    && v[2] > v[0]
                    && v[3] > v[1]
                    && v[2] - v[0] < 1e6
                    && v[3] - v[1] < 1e6
                {
                    return (v[0], v[1], v[2], v[3]);
                }
                from = s;
            }
        }
    }
    (0.0, 0.0, 612.0, 792.0)
}

fn builtin_dicts() -> Vec<Rc<RefCell<Dict>>> {
    let system = Rc::new(RefCell::new(Dict {
        map: HashMap::new(),
        system: true,
    }));
    let user = Rc::new(RefCell::new(Dict::default()));
    vec![system, user]
}

/// Reads EPS or PostScript bytes as items.
pub fn import(data: &[u8], opts: &PdfOptions) -> Result<PdfDrawing, IoError> {
    if data.len() as u64 > MAX_FILE {
        return Err(corrupt(format!(
            "the PostScript file is too large ({} MB; at most {} MB)",
            data.len() / (1024 * 1024),
            MAX_FILE / (1024 * 1024)
        )));
    }
    let Some(start) = body_start(data) else {
        return Err(corrupt("the file is not PostScript (no %!PS header)"));
    };
    let dos_end = if data.starts_with(b"\xc5\xd0\xd3\xc6") {
        let len = u32::from_le_bytes(data[8..12].try_into().unwrap_or([0; 4])) as usize;
        (start + len).min(data.len())
    } else {
        data.len()
    };
    let body = &data[start..dos_end];
    let dpi = if opts.dpi.is_finite() {
        opts.dpi.clamp(MIN_DPI, MAX_DPI)
    } else {
        DEFAULT_DPI
    };
    let k = f64::from(dpi) / 72.0;
    let (llx, lly, urx, ury) = bounding_box(body);
    let (w, h) = (
        ((urx - llx) * k).round().max(1.0),
        ((ury - lly) * k).round().max(1.0),
    );
    if w > MAX_CANVAS || h > MAX_CANVAS {
        return Err(corrupt(
            "the drawing would need a canvas larger than the program allows; import it at a \
             lower resolution",
        ));
    }
    let initial: Mat = [k, 0.0, 0.0, -k, -llx * k, ury * k];
    let gs = Gs {
        ctm: initial,
        path: BezPath::new(),
        cur: None,
        start: None,
        colour: [0, 0, 0, 255],
        space: Space::Gray,
        width: 1.0,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        miter: 10.0,
        dash: Vec::new(),
        dash_offset: 0.0,
        font: None,
        frames: 1,
    };
    let mut it = Interp {
        src: body,
        pos: 0,
        stack: Vec::new(),
        dicts: builtin_dicts(),
        gs,
        saved: Vec::new(),
        initial,
        frames: vec![Frame {
            clip: None,
            items: Vec::new(),
        }],
        canvas: (w, h),
        budget: Budget::default(),
        steps: 0,
        cells: 0,
        depth: 0,
        started: Instant::now(),
        notes: Vec::new(),
        noted: Default::default(),
        errors: 0,
        shapes: 0,
        items: 0,
        full: false,
        last_fill: None,
        unsupported: HashMap::new(),
        marks: 0,
    };
    it.run_program();
    if it.steps > MAX_STEPS {
        it.notes.push(
            "The file ran more commands than the program allows; what was drawn up to then is \
             shown."
                .into(),
        );
    }
    while it.frames.len() > 1 {
        it.pop_frame();
    }
    let children = std::mem::take(&mut it.frames[0].items);
    if children.is_empty() {
        it.notes
            .push("The file has no drawing the program can show.".into());
    }
    let name = "Page 1".to_string();
    let page = PdfPage {
        name: name.clone(),
        x: 0,
        y: 0,
        width: w as u32,
        height: h as u32,
    };
    let title = find(&body[..body.len().min(64 * 1024)], b"%%Title:").and_then(|p| {
        let line: Vec<u8> = body[p + 8..]
            .iter()
            .take_while(|c| **c != b'\n' && **c != b'\r')
            .take(200)
            .copied()
            .collect();
        let t: String = String::from_utf8_lossy(&line)
            .trim()
            .trim_matches(['(', ')'])
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        (!t.is_empty()).then_some(t)
    });
    let notes = std::mem::take(&mut it.notes);
    Ok(PdfDrawing {
        shapes: SvgShapes {
            size: (w as u32, h as u32),
            items: vec![SvgItem::Group(SvgGroup {
                name,
                opacity: 1.0,
                blend: BlendMode::Normal,
                mask: None,
                blur: None,
                shadow: None,
                overlay: None,
                children,
            })],
            symbols: Vec::new(),
            notes,
        },
        pages: vec![page],
        page_count: 1,
        dpi,
        title,
    })
}

#[cfg(test)]
mod tests;
