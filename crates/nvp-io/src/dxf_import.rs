//! ASCII DXF drawings read into editable shapes (the same item tree the SVG and PDF imports
//! make, so `Ui::build_svg` builds the layers).
//!
//! Own code written from the public structure of the format (group-code / value pairs in the
//! HEADER, TABLES, BLOCKS and ENTITIES sections); no CAD library was used or read.
//!
//! What is read:
//! - Entities: `LINE`, `LWPOLYLINE` (with bulges and the closed flag), `POLYLINE`/`VERTEX`/
//!   `SEQEND` (2D and 3D polylines, bulges), `CIRCLE`, `ARC`, `ELLIPSE` (also partial),
//!   `SPLINE` (B-spline from control points and knots, else a smooth curve through the fit
//!   points), `SOLID`/`TRACE`/`3DFACE` (filled / outlined), `LEADER`, `TEXT`, `MTEXT`,
//!   `ATTRIB`, `INSERT` (blocks, nested up to 8 levels, scale, rotation, rows and columns),
//!   `DIMENSION` (through the anonymous block it names). Circles, arcs and ellipses become cubic
//!   Beziers (at most a quarter turn per piece).
//! - Layers become groups named after the layer, in order of first use; frozen and switched-off
//!   layers are left out. Colours: the CAD index colour (`62`, also by layer and by block),
//!   true colour (`420`); line weights (`370`); dashes from the line type table.
//! - Units: `$INSUNITS` sets the pixel size (a unit is its length in inches times the
//!   resolution); drawings without units use 1 unit = 1 pixel at 96 dpi; a drawing that would
//!   come out smaller than 50 or larger than 20 000 pixels is fitted to the canvas instead, with
//!   a note. The y axis is flipped, so the drawing is upright.
//! - Text is an editable text layer per line (`MTEXT` lines are split at `\P`); the font is the
//!   program's sans-serif, the height gives the size.
//!
//! Left out, with a note: `HATCH`, images, viewports, 3D solids and meshes, proxy entities,
//! binary DXF files. Many entities on a layer are merged into a few shapes per colour, width
//! and dash (a layer with more than 300 paths), so a map with 100 000 lines stays usable.
//!
//! Limits: file size, [`MAX_PRIMS`] drawn pieces, 8 levels of blocks, 10 000 copies of one array
//! insert, points per piece, and every number must be finite and below 1e12 or the entity is
//! dropped. The reader runs in the isolated child process like the other readers.

use std::collections::HashMap;

use hayro_interpret::kurbo::{Affine, BezPath, Point};
use nvp_core::{BlendMode, FillRule, LineCap, LineJoin, Paint, StrokeStyle, TextData, VectorData};

use crate::IoError;
use crate::pdf_import::{
    DEFAULT_DPI, MAX_CANVAS, MAX_DPI, MAX_ITEMS, MIN_DPI, PdfDrawing, PdfOptions, PdfPage,
    split_parts, subpaths,
};
use crate::svg_shapes::{SvgAnchor, SvgGroup, SvgItem, SvgShape, SvgShapes, SvgText, SvgTextChunk};

/// Largest file read.
pub const MAX_FILE: u64 = 96 * 1024 * 1024;
/// Most drawn pieces (lines, curves, texts) after blocks are expanded.
pub const MAX_PRIMS: usize = 600_000;
/// Most entities read from the file.
pub const MAX_ENTITIES: usize = 3_000_000;
const MAX_BLOCK_DEPTH: usize = 8;
/// Most entities visited while blocks are expanded.
const MAX_VISITS: usize = 6_000_000;
const MAX_ARRAY: usize = 10_000;
const MAX_POINTS: usize = 200_000;
const MAX_LAYERS: usize = 4000;
const MERGE_ABOVE: usize = 300;
const MAX_ABS: f64 = 1.0e12;
const MARGIN_PX: f64 = 20.0;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Whether the bytes look like an ASCII DXF file: group code 0 and `SECTION` (or `COMMENT`
/// first) at the start.
pub fn sniff(data: &[u8]) -> bool {
    let head = &data[..data.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let (a, b) = (lines.next(), lines.next());
    match (a, b) {
        (Some("0"), Some("SECTION")) => true,
        // A comment (group 999) may come first.
        (Some("999"), _) => text.contains("SECTION"),
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// Group-code reader

struct Ent<'a> {
    kind: &'a str,
    g: Vec<(i32, &'a str)>,
    /// `VERTEX` entities of a `POLYLINE` (and nothing else).
    sub: Vec<Ent<'a>>,
}

impl<'a> Ent<'a> {
    fn f(&self, code: i32) -> Option<f64> {
        self.g
            .iter()
            .find(|(c, _)| *c == code)
            .and_then(|(_, v)| num(v))
    }

    fn fd(&self, code: i32, default: f64) -> f64 {
        self.f(code).unwrap_or(default)
    }

    fn s(&self, code: i32) -> Option<&'a str> {
        self.g.iter().find(|(c, _)| *c == code).map(|(_, v)| *v)
    }

    fn all(&self, code: i32) -> impl Iterator<Item = f64> + '_ {
        self.g
            .iter()
            .filter(move |(c, _)| *c == code)
            .filter_map(|(_, v)| num(v))
    }

    fn i(&self, code: i32) -> i64 {
        self.f(code).map_or(0, |v| v as i64)
    }
}

fn num(v: &str) -> Option<f64> {
    let x: f64 = v.trim().parse().ok()?;
    (x.is_finite() && x.abs() <= MAX_ABS).then_some(x)
}

/// Splits the text into (code, value) pairs.
struct Pairs<'a> {
    lines: std::str::Lines<'a>,
}

impl<'a> Iterator for Pairs<'a> {
    type Item = (i32, &'a str);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let c = self.lines.next()?;
            let v = self.lines.next()?;
            // Group codes are integers; a bad one skips the pair.
            if let Ok(code) = c.trim().parse::<i32>() {
                return Some((code, v.trim_end_matches(['\r', '\n'])));
            }
        }
    }
}

struct Layer {
    rgb: [u8; 3],
    off: bool,
    lw: f64,
    ltype: String,
}

struct Block<'a> {
    base: (f64, f64),
    ents: Vec<Ent<'a>>,
}

struct Doc<'a> {
    insunits: i64,
    measurement: i64,
    layers: HashMap<String, Layer>,
    ltypes: HashMap<String, Vec<f64>>,
    blocks: HashMap<String, Block<'a>>,
    open_block: Option<String>,
    entities: Vec<Ent<'a>>,
}

fn parse(text: &str) -> Result<Doc<'_>, IoError> {
    let mut doc = Doc {
        insunits: 0,
        measurement: -1,
        layers: HashMap::new(),
        ltypes: HashMap::new(),
        blocks: HashMap::new(),
        open_block: None,
        entities: Vec::new(),
    };
    let mut pairs = Pairs {
        lines: text.lines(),
    }
    .peekable();
    let mut section = "";
    let mut count = 0usize;
    // Entities of the section being read, as flat entity records.
    while let Some((code, val)) = pairs.next() {
        if code != 0 {
            continue;
        }
        match val.trim() {
            "SECTION" => {
                if let Some((2, n)) = pairs.peek().copied() {
                    section = n.trim();
                    pairs.next();
                }
            }
            "ENDSEC" => section = "",
            "EOF" => break,
            kind => {
                // One entity (or table entry, block header, header variable group): collect
                // pairs until the next group code 0.
                let mut g = Vec::new();
                while let Some(&(c, v)) = pairs.peek() {
                    if c == 0 {
                        break;
                    }
                    g.push((c, v));
                    pairs.next();
                    if g.len() > 200_000 {
                        return Err(corrupt("a DXF entity is absurdly large"));
                    }
                }
                count += 1;
                if count > MAX_ENTITIES {
                    return Err(corrupt(
                        "the DXF file has more entities than the program reads",
                    ));
                }
                let e = Ent {
                    kind,
                    g,
                    sub: Vec::new(),
                };
                match section {
                    "TABLES" => table_entry(&mut doc, &e),
                    "BLOCKS" => block_entry(&mut doc, e),
                    "ENTITIES" => push_entity(&mut doc.entities, e),
                    _ => {}
                }
            }
        }
    }
    header_vars(&mut doc, text);
    Ok(doc)
}

/// `POLYLINE`'s vertices follow as separate entities; `SEQEND` ends them.
fn push_entity<'a>(list: &mut Vec<Ent<'a>>, e: Ent<'a>) {
    match e.kind {
        "VERTEX" => {
            if let Some(last) = list.last_mut()
                && last.kind == "POLYLINE"
            {
                last.sub.push(e);
            }
        }
        "SEQEND" => {}
        _ => list.push(e),
    }
}

fn block_entry<'a>(doc: &mut Doc<'a>, e: Ent<'a>) {
    match e.kind {
        "BLOCK" => {
            let name = e.s(2).unwrap_or("").to_string();
            let base = (e.fd(10, 0.0), e.fd(20, 0.0));
            doc.blocks.insert(
                name.clone(),
                Block {
                    base,
                    ents: Vec::new(),
                },
            );
            doc.open_block = Some(name);
        }
        "ENDBLK" => doc.open_block = None,
        _ => {
            let Some(cur) = doc.open_block.clone() else {
                return;
            };
            if let Some(b) = doc.blocks.get_mut(&cur) {
                push_entity(&mut b.ents, e);
            }
        }
    }
}

fn table_entry(doc: &mut Doc<'_>, e: &Ent<'_>) {
    match e.kind {
        "LAYER" => {
            if doc.layers.len() >= MAX_LAYERS {
                return;
            }
            let name = clean(e.s(2).unwrap_or("0"), 80);
            let aci = e.i(62);
            let rgb = if e.f(420).is_some() {
                true_colour(e.i(420))
            } else {
                aci_rgb(aci.unsigned_abs() as usize)
            };
            let frozen = e.i(70) & 1 != 0;
            doc.layers.insert(
                name.clone(),
                Layer {
                    rgb,
                    off: frozen || aci < 0,
                    lw: e.fd(370, -3.0),
                    ltype: e.s(6).unwrap_or("CONTINUOUS").to_string(),
                },
            );
        }
        "LTYPE" => {
            let name = e.s(2).unwrap_or("").to_string();
            let dashes: Vec<f64> = e.all(49).map(f64::abs).take(16).collect();
            if !name.is_empty() {
                doc.ltypes.insert(name, dashes);
            }
        }
        _ => {}
    }
}

/// `$INSUNITS` and `$MEASUREMENT` from the header: `9`, name, then the value group.
fn header_vars(doc: &mut Doc<'_>, text: &str) {
    let head_end = text.find("ENDSEC").unwrap_or(0).min(text.len());
    let head = &text[..head_end];
    let mut it = Pairs {
        lines: head.lines(),
    };
    while let Some((c, v)) = it.next() {
        if c != 9 {
            continue;
        }
        let which = v.trim();
        if (which == "$INSUNITS" || which == "$MEASUREMENT")
            && let Some((_, val)) = it.next()
        {
            let n = val.trim().parse::<i64>().unwrap_or(0);
            if which == "$INSUNITS" {
                doc.insunits = n;
            } else {
                doc.measurement = n;
            }
        }
    }
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn true_colour(v: i64) -> [u8; 3] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// The CAD colour index as RGB. 1-9 and 250-255 are the fixed ones; 10-249 follow the
/// palette's regular structure: 24 hues in steps of 15 degrees, ten shades each (full and half
/// saturation at four brightness levels and two dark ones). Index 7 is black (it is white on
/// dark backgrounds; the canvas is light).
fn aci_rgb(i: usize) -> [u8; 3] {
    match i {
        0 | 7 => [0, 0, 0],
        1 => [255, 0, 0],
        2 => [255, 255, 0],
        3 => [0, 255, 0],
        4 => [0, 255, 255],
        5 => [0, 0, 255],
        6 => [255, 0, 255],
        8 => [128, 128, 128],
        9 => [192, 192, 192],
        10..=249 => {
            let n = i - 10;
            let hue = (n / 10) as f64 * 15.0;
            const SHADES: [(f64, f64); 10] = [
                (1.0, 1.0),
                (0.5, 1.0),
                (1.0, 0.8),
                (0.5, 0.8),
                (1.0, 0.6),
                (0.5, 0.6),
                (1.0, 0.5),
                (0.5, 0.5),
                (1.0, 0.3),
                (0.5, 0.3),
            ];
            let (s, v) = SHADES[n % 10];
            let (r, g, b) = hsv(hue, s, v);
            [
                (r * 255.0).round() as u8,
                (g * 255.0).round() as u8,
                (b * 255.0).round() as u8,
            ]
        }
        250 => [51, 51, 51],
        251 => [80, 80, 80],
        252 => [105, 105, 105],
        253 => [130, 130, 130],
        254 => [190, 190, 190],
        255 => [255, 255, 255],
        _ => [0, 0, 0],
    }
}

fn hsv(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let h6 = (h / 60.0) % 6.0;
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

// ---------------------------------------------------------------------------------------------
// Geometry in drawing units

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy)]
struct M([f64; 6]);

impl M {
    const ID: M = M([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn p(&self, x: f64, y: f64) -> (f64, f64) {
        let m = &self.0;
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }

    /// `self` first, then `o`.
    fn then(&self, o: &M) -> M {
        let (a, b) = (&self.0, &o.0);
        M([
            a[0] * b[0] + a[1] * b[2],
            a[0] * b[1] + a[1] * b[3],
            a[2] * b[0] + a[3] * b[2],
            a[2] * b[1] + a[3] * b[3],
            a[4] * b[0] + a[5] * b[2] + b[4],
            a[4] * b[1] + a[5] * b[3] + b[5],
        ])
    }

    fn scale(&self) -> f64 {
        let d = (self.0[0] * self.0[3] - self.0[1] * self.0[2]).abs().sqrt();
        if d.is_finite() && d > 0.0 { d } else { 1.0 }
    }

    fn angle(&self) -> f64 {
        self.0[1].atan2(self.0[0]).to_degrees()
    }
}

#[derive(Clone, Copy)]
enum S {
    Move(f64, f64),
    Line(f64, f64),
    Curve([f64; 6]),
    Close,
}

struct Pen {
    segs: Vec<S>,
    last: (f64, f64),
}

impl Pen {
    fn new() -> Self {
        Self {
            segs: Vec::new(),
            last: (0.0, 0.0),
        }
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.segs.push(S::Move(x, y));
        self.last = (x, y);
    }

    fn line_to(&mut self, x: f64, y: f64) {
        self.segs.push(S::Line(x, y));
        self.last = (x, y);
    }

    fn close(&mut self) {
        self.segs.push(S::Close);
    }

    /// An elliptical arc by parameter: `c + major cos t + minor sin t` for `t` from `t0` over
    /// `sweep` radians (signed).
    fn ellipse_arc(
        &mut self,
        c: (f64, f64),
        major: (f64, f64),
        minor: (f64, f64),
        t0: f64,
        sweep: f64,
        join: bool,
    ) {
        let n = ((sweep.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize).clamp(1, 8);
        let dt = sweep / n as f64;
        let k = 4.0 / 3.0 * (dt / 4.0).tan();
        let pt = |t: f64| {
            (
                c.0 + major.0 * t.cos() + minor.0 * t.sin(),
                c.1 + major.1 * t.cos() + minor.1 * t.sin(),
            )
        };
        let d = |t: f64| {
            (
                -major.0 * t.sin() + minor.0 * t.cos(),
                -major.1 * t.sin() + minor.1 * t.cos(),
            )
        };
        let s = pt(t0);
        if join {
            self.line_to(s.0, s.1);
        } else {
            self.move_to(s.0, s.1);
        }
        for i in 0..n {
            let a = t0 + dt * i as f64;
            let b = a + dt;
            let (pa, pb) = (pt(a), pt(b));
            let (da, db) = (d(a), d(b));
            self.segs.push(S::Curve([
                pa.0 + k * da.0,
                pa.1 + k * da.1,
                pb.0 - k * db.0,
                pb.1 - k * db.1,
                pb.0,
                pb.1,
            ]));
            self.last = pb;
        }
    }

    /// A bulged segment from the current point to `to` (`bulge` = tan of a quarter of the
    /// included angle, positive counter-clockwise).
    fn bulge_to(&mut self, to: (f64, f64), bulge: f64) {
        let from = self.last;
        if bulge.abs() < 1e-9 || !bulge.is_finite() {
            self.line_to(to.0, to.1);
            return;
        }
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = dx.hypot(dy);
        if len < 1e-12 {
            self.line_to(to.0, to.1);
            return;
        }
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let n = (-dy / len, dx / len);
        let off = len / 2.0 * (1.0 - bulge * bulge) / (2.0 * bulge);
        let c = (mid.0 + n.0 * off, mid.1 + n.1 * off);
        let r = (from.0 - c.0).hypot(from.1 - c.1);
        if !(r.is_finite() && r < MAX_ABS) {
            self.line_to(to.0, to.1);
            return;
        }
        let a0 = (from.1 - c.1).atan2(from.0 - c.0);
        let sweep = 4.0 * bulge.atan();
        self.ellipse_arc(c, (r, 0.0), (0.0, r), a0, sweep, true);
        // Land exactly on the end point.
        if let Some(S::Curve(v)) = self.segs.last_mut() {
            v[4] = to.0;
            v[5] = to.1;
        }
        self.last = to;
    }
}

enum Geo {
    Path {
        segs: Vec<S>,
        closed: bool,
        fill: bool,
    },
    Text(TextPrim),
}

struct TextPrim {
    text: String,
    at: (f64, f64),
    /// Degrees, counter-clockwise.
    rot: f64,
    height: f64,
    anchor: SvgAnchor,
}

struct Prim {
    kind: &'static str,
    layer: usize,
    rgb: [u8; 3],
    /// Line weight in millimetres (0 = the thinnest line).
    lw_mm: f64,
    dash: Vec<f64>,
    geo: Geo,
}

struct Ctx<'a, 'd> {
    doc: &'a Doc<'d>,
    prims: Vec<Prim>,
    layer_names: Vec<String>,
    layer_index: HashMap<String, usize>,
    notes: Vec<String>,
    noted: std::collections::HashSet<&'static str>,
    full: bool,
    /// Entities visited, blocks expanded (a block that inserts itself many times must end).
    visits: usize,
}

#[derive(Clone)]
struct Inherit {
    layer: Option<String>,
    rgb: Option<[u8; 3]>,
    lw: Option<f64>,
    ltype: Option<String>,
}

impl<'a, 'd> Ctx<'a, 'd> {
    fn note(&mut self, key: &'static str, text: &str) {
        if self.noted.insert(key) {
            self.notes.push(text.to_string());
        }
    }

    fn layer_slot(&mut self, name: &str) -> usize {
        if let Some(&i) = self.layer_index.get(name) {
            return i;
        }
        let i = self.layer_names.len();
        self.layer_names.push(name.to_string());
        self.layer_index.insert(name.to_string(), i);
        i
    }

    fn style(&mut self, e: &Ent<'_>, inh: &Inherit) -> Option<(usize, [u8; 3], f64, Vec<f64>)> {
        let own = clean(e.s(8).unwrap_or("0"), 80);
        // Layer 0 in a block takes the layer of the insert.
        let lname = match (&inh.layer, own.as_str()) {
            (Some(l), "0") => l.clone(),
            _ => own,
        };
        let layer = self.doc.layers.get(&lname);
        if layer.is_some_and(|l| l.off) {
            return None;
        }
        let aci = e.f(62).map(|v| v as i64);
        let rgb = if e.f(420).is_some() {
            true_colour(e.i(420))
        } else {
            match aci {
                Some(0) => inh.rgb.unwrap_or([0, 0, 0]),
                Some(256) | None => layer.map_or([0, 0, 0], |l| l.rgb),
                Some(n) if n < 0 => return None,
                Some(n) => aci_rgb(n as usize),
            }
        };
        let lw = match e.f(370).map(|v| v as i64) {
            Some(-2) => inh.lw.unwrap_or(0.0),
            Some(n) if n >= 0 => f64::from(n as i32) / 100.0,
            _ => layer.map_or(0.0, |l| if l.lw >= 0.0 { l.lw / 100.0 } else { 0.0 }),
        };
        let lt = e
            .s(6)
            .map(str::to_string)
            .or_else(|| inh.ltype.clone())
            .or_else(|| layer.map(|l| l.ltype.clone()))
            .unwrap_or_default();
        let dash = match lt.to_ascii_uppercase().as_str() {
            "" | "BYLAYER" | "BYBLOCK" | "CONTINUOUS" => Vec::new(),
            _ => self.doc.ltypes.get(&lt).cloned().unwrap_or_default(),
        };
        let slot = self.layer_slot(&lname);
        Some((slot, rgb, lw, dash))
    }

    fn add(&mut self, e: &Ent<'_>, inh: &Inherit, kind: &'static str, geo: Geo) {
        if self.prims.len() >= MAX_PRIMS {
            if !self.full {
                self.full = true;
                self.notes.push(
                    "The drawing has more pieces than the program imports at once; the rest was \
                     left out."
                        .into(),
                );
            }
            return;
        }
        let Some((layer, rgb, lw_mm, dash)) = self.style(e, inh) else {
            return;
        };
        self.prims.push(Prim {
            kind,
            layer,
            rgb,
            lw_mm,
            dash,
            geo,
        });
    }

    fn entities(&mut self, ents: &[Ent<'_>], m: &M, inh: &Inherit, depth: usize) {
        for e in ents {
            self.visits += 1;
            if self.visits > MAX_VISITS {
                self.note(
                    "visits",
                    "The drawing's blocks expand to far too many entities; the rest was left out.",
                );
                return;
            }
            if self.prims.len() >= MAX_PRIMS {
                self.add_full();
                return;
            }
            self.entity(e, m, inh, depth);
        }
    }

    fn add_full(&mut self) {
        if !self.full {
            self.full = true;
            self.notes.push(
                "The drawing has more pieces than the program imports at once; the rest was \
                 left out."
                    .into(),
            );
        }
    }

    #[allow(unused_assignments)]
    fn entity(&mut self, e: &Ent<'_>, m: &M, inh: &Inherit, depth: usize) {
        // An extrusion towards -z mirrors x (the common case of the arbitrary axis rule).
        let flip = e.f(230).is_some_and(|z| z < -0.5);
        let mir = if flip {
            M([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
        } else {
            M::ID
        };
        let mm = mir.then(m);
        match e.kind {
            "LINE" => {
                let (a, b) = (
                    mm.p(e.fd(10, 0.0), e.fd(20, 0.0)),
                    mm.p(e.fd(11, 0.0), e.fd(21, 0.0)),
                );
                let mut pen = Pen::new();
                pen.move_to(a.0, a.1);
                pen.line_to(b.0, b.1);
                self.add(
                    e,
                    inh,
                    "Line",
                    Geo::Path {
                        segs: pen.segs,
                        closed: false,
                        fill: false,
                    },
                );
            }
            "LWPOLYLINE" => {
                let xs: Vec<f64> = e.all(10).collect();
                let ys: Vec<f64> = e.all(20).collect();
                let n = xs.len().min(ys.len());
                // Bulges belong to the vertex before them: walk the groups in order.
                let mut verts: Vec<(f64, f64, f64)> = Vec::new();
                let (mut cx, mut cy) = (None, None);
                for (c, v) in &e.g {
                    match c {
                        10 => cx = num(v),
                        20 => {
                            cy = num(v);
                            if let (Some(x), Some(y)) = (cx, cy) {
                                if verts.len() >= MAX_POINTS {
                                    break;
                                }
                                verts.push((x, y, 0.0));
                            }
                        }
                        42 => {
                            if let (Some(l), Some(b)) = (verts.last_mut(), num(v)) {
                                l.2 = b;
                            }
                        }
                        _ => {}
                    }
                }
                let _ = n;
                let closed = e.i(70) & 1 != 0;
                self.polyline(e, inh, &verts, closed, &mm, "Polyline");
            }
            "POLYLINE" => {
                let flags = e.i(70);
                if flags & (16 | 64) != 0 {
                    self.note("mesh", "3D meshes in the drawing were left out.");
                    return;
                }
                let verts: Vec<(f64, f64, f64)> = e
                    .sub
                    .iter()
                    .filter(|v| v.i(70) & 16 == 0)
                    .take(MAX_POINTS)
                    .map(|v| (v.fd(10, 0.0), v.fd(20, 0.0), v.fd(42, 0.0)))
                    .collect();
                self.polyline(e, inh, &verts, flags & 1 != 0, &mm, "Polyline");
            }
            "CIRCLE" => {
                let (c, r) = ((e.fd(10, 0.0), e.fd(20, 0.0)), e.fd(40, 0.0));
                if r > 0.0 {
                    self.conic(
                        e,
                        inh,
                        "Circle",
                        &mm,
                        c,
                        (r, 0.0),
                        1.0,
                        0.0,
                        std::f64::consts::TAU,
                        true,
                    );
                }
            }
            "ARC" => {
                let (c, r) = ((e.fd(10, 0.0), e.fd(20, 0.0)), e.fd(40, 0.0));
                if r > 0.0 {
                    let a0 = e.fd(50, 0.0).to_radians();
                    let mut a1 = e.fd(51, 360.0).to_radians();
                    while a1 <= a0 {
                        a1 += std::f64::consts::TAU;
                    }
                    self.conic(e, inh, "Arc", &mm, c, (r, 0.0), 1.0, a0, a1 - a0, false);
                }
            }
            "ELLIPSE" => {
                let c = (e.fd(10, 0.0), e.fd(20, 0.0));
                let major = (e.fd(11, 1.0), e.fd(21, 0.0));
                let ratio = e.fd(40, 1.0).clamp(1e-6, 1.0e6);
                let t0 = e.fd(41, 0.0);
                let mut t1 = e.fd(42, std::f64::consts::TAU);
                while t1 <= t0 {
                    t1 += std::f64::consts::TAU;
                }
                let full = (t1 - t0 - std::f64::consts::TAU).abs() < 1e-6;
                if major.0.hypot(major.1) > 0.0 {
                    self.conic(e, inh, "Ellipse", &mm, c, major, ratio, t0, t1 - t0, full);
                }
            }
            "SPLINE" => self.spline(e, inh, &mm),
            "SOLID" | "TRACE" | "3DFACE" => {
                let mut pts = Vec::new();
                for i in 0..4 {
                    let (x, y) = (e.f(10 + i), e.f(20 + i));
                    if let (Some(x), Some(y)) = (x, y) {
                        pts.push(mm.p(x, y));
                    }
                }
                if pts.len() < 3 {
                    return;
                }
                // SOLID lists its corners in a Z order: swap the last two.
                if e.kind != "3DFACE" && pts.len() == 4 {
                    pts.swap(2, 3);
                }
                let mut pen = Pen::new();
                pen.move_to(pts[0].0, pts[0].1);
                for p in &pts[1..] {
                    pen.line_to(p.0, p.1);
                }
                pen.close();
                let fill = e.kind != "3DFACE";
                self.add(
                    e,
                    inh,
                    "Solid",
                    Geo::Path {
                        segs: pen.segs,
                        closed: true,
                        fill,
                    },
                );
            }
            "LEADER" => {
                let xs: Vec<f64> = e.all(10).collect();
                let ys: Vec<f64> = e.all(20).collect();
                let verts: Vec<(f64, f64, f64)> = xs
                    .iter()
                    .zip(&ys)
                    .take(MAX_POINTS)
                    .map(|(x, y)| (*x, *y, 0.0))
                    .collect();
                self.polyline(e, inh, &verts, false, &mm, "Leader");
            }
            "TEXT" | "ATTRIB" => {
                let Some(raw) = e.s(1) else { return };
                let text = text_of(raw);
                if text.trim().is_empty() {
                    return;
                }
                let h = e.fd(40, 0.0);
                if h <= 0.0 {
                    return;
                }
                let halign = e.i(72);
                let align_pt = (e.f(11), e.f(21));
                let (at, anchor) = match (halign, align_pt) {
                    (1 | 4, (Some(x), Some(y))) => ((x, y), SvgAnchor::Middle),
                    (2, (Some(x), Some(y))) => ((x, y), SvgAnchor::End),
                    _ => ((e.fd(10, 0.0), e.fd(20, 0.0)), SvgAnchor::Start),
                };
                let p = mm.p(at.0, at.1);
                self.add(
                    e,
                    inh,
                    "Text",
                    Geo::Text(TextPrim {
                        text,
                        at: p,
                        rot: e.fd(50, 0.0) + mm.angle(),
                        height: h * mm.scale(),
                        anchor,
                    }),
                );
            }
            "MTEXT" => {
                let mut raw = String::new();
                for (c, v) in &e.g {
                    if *c == 3 {
                        raw.push_str(v);
                    }
                }
                raw.push_str(e.s(1).unwrap_or(""));
                let h = e.fd(40, 0.0);
                if h <= 0.0 || raw.is_empty() {
                    return;
                }
                let rot = if let (Some(dx), Some(dy)) = (e.f(11), e.f(21)) {
                    dy.atan2(dx).to_degrees()
                } else {
                    e.fd(50, 0.0)
                };
                let (x, y) = (e.fd(10, 0.0), e.fd(20, 0.0));
                let lines = mtext_lines(&raw);
                let attach = e.i(71);
                let anchor = match attach {
                    2 | 5 | 8 => SvgAnchor::Middle,
                    3 | 6 | 9 => SvgAnchor::End,
                    _ => SvgAnchor::Start,
                };
                let (c, s) = (rot.to_radians().cos(), rot.to_radians().sin());
                for (i, line) in lines.iter().enumerate().take(500) {
                    if line.trim().is_empty() {
                        continue;
                    }
                    // The first baseline lies one height below the top; lines follow at 1.6.
                    let down = h * (1.0 + 1.6 * i as f64);
                    let p = mm.p(x + s * down, y - c * down);
                    self.add(
                        e,
                        inh,
                        "Text",
                        Geo::Text(TextPrim {
                            text: line.clone(),
                            at: p,
                            rot: rot + mm.angle(),
                            height: h * mm.scale(),
                            anchor,
                        }),
                    );
                }
            }
            "INSERT" => self.insert(e, &mm, inh, depth),
            "DIMENSION" => {
                // The drawing of a dimension is kept in an anonymous block.
                if let Some(name) = e.s(2)
                    && let Some(b) = self.doc.blocks.get(name)
                {
                    if depth >= MAX_BLOCK_DEPTH {
                        return;
                    }
                    let t = M([1.0, 0.0, 0.0, 1.0, -b.base.0, -b.base.1]).then(&mm);
                    self.entities(&b.ents, &t, inh, depth + 1);
                } else {
                    self.note("dim", "Dimensions without a drawn block were left out.");
                }
            }
            "HATCH" => self.note("hatch", "Hatch fills in the drawing were left out."),
            "IMAGE" | "WIPEOUT" | "OLE2FRAME" | "VIEWPORT" | "MESH" | "3DSOLID" | "BODY"
            | "REGION" | "SURFACE" | "ACAD_PROXY_ENTITY" | "UNDERLAY" | "MLINE" | "TABLE" => {
                self.note(
                    "unsupported",
                    "Images, 3D solids, tables and other entities the program does not draw \
                     were left out.",
                );
            }
            _ => {}
        }
    }

    fn polyline(
        &mut self,
        e: &Ent<'_>,
        inh: &Inherit,
        verts: &[(f64, f64, f64)],
        closed: bool,
        m: &M,
        kind: &'static str,
    ) {
        if verts.len() < 2 {
            return;
        }
        let mut pen = Pen::new();
        let p0 = m.p(verts[0].0, verts[0].1);
        pen.move_to(p0.0, p0.1);
        let count = if closed { verts.len() } else { verts.len() - 1 };
        // Bulges are in the entity's own plane: take the arc in entity space, then map it.
        for i in 0..count {
            let a = verts[i];
            let b = verts[(i + 1) % verts.len()];
            if a.2.abs() < 1e-9 {
                let p = m.p(b.0, b.1);
                pen.line_to(p.0, p.1);
            } else {
                let mut local = Pen::new();
                local.move_to(a.0, a.1);
                local.bulge_to((b.0, b.1), a.2);
                for s in local.segs.iter().skip(1) {
                    match *s {
                        S::Line(x, y) => {
                            let p = m.p(x, y);
                            pen.line_to(p.0, p.1);
                        }
                        S::Curve(v) => {
                            let (c1, c2, p) = (m.p(v[0], v[1]), m.p(v[2], v[3]), m.p(v[4], v[5]));
                            pen.segs.push(S::Curve([c1.0, c1.1, c2.0, c2.1, p.0, p.1]));
                            pen.last = p;
                        }
                        _ => {}
                    }
                }
            }
        }
        if closed {
            pen.close();
        }
        self.add(
            e,
            inh,
            kind,
            Geo::Path {
                segs: pen.segs,
                closed,
                fill: false,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn conic(
        &mut self,
        e: &Ent<'_>,
        inh: &Inherit,
        kind: &'static str,
        m: &M,
        c: (f64, f64),
        major: (f64, f64),
        ratio: f64,
        t0: f64,
        sweep: f64,
        full: bool,
    ) {
        let minor = (-major.1 * ratio, major.0 * ratio);
        let mut pen = Pen::new();
        // Build in entity space, then map every point.
        pen.ellipse_arc(c, major, minor, t0, sweep, false);
        if full {
            pen.close();
        }
        let mut segs = Vec::with_capacity(pen.segs.len());
        for s in pen.segs {
            segs.push(match s {
                S::Move(x, y) => {
                    let p = m.p(x, y);
                    S::Move(p.0, p.1)
                }
                S::Line(x, y) => {
                    let p = m.p(x, y);
                    S::Line(p.0, p.1)
                }
                S::Curve(v) => {
                    let (a, b, p) = (m.p(v[0], v[1]), m.p(v[2], v[3]), m.p(v[4], v[5]));
                    S::Curve([a.0, a.1, b.0, b.1, p.0, p.1])
                }
                S::Close => S::Close,
            });
        }
        self.add(
            e,
            inh,
            kind,
            Geo::Path {
                segs,
                closed: full,
                fill: false,
            },
        );
    }

    fn spline(&mut self, e: &Ent<'_>, inh: &Inherit, m: &M) {
        let degree = e.i(71).clamp(1, 10) as usize;
        let knots: Vec<f64> = e.all(40).take(MAX_POINTS + 20).collect();
        let xs: Vec<f64> = e.all(10).take(MAX_POINTS).collect();
        let ys: Vec<f64> = e.all(20).take(MAX_POINTS).collect();
        let ctrl: Vec<(f64, f64)> = xs.iter().zip(&ys).map(|(x, y)| (*x, *y)).collect();
        let closed = e.i(70) & 1 != 0;
        let mut pen = Pen::new();
        if ctrl.len() > degree && knots.len() == ctrl.len() + degree + 1 {
            let (lo, hi) = (knots[degree], knots[ctrl.len()]);
            if hi.partial_cmp(&lo) != Some(std::cmp::Ordering::Greater) {
                return;
            }
            let n = (ctrl.len() * 12).clamp(24, 4000);
            for i in 0..=n {
                let t = lo + (hi - lo) * i as f64 / n as f64;
                let (x, y) = de_boor(degree, &knots, &ctrl, t);
                let p = m.p(x, y);
                if i == 0 {
                    pen.move_to(p.0, p.1);
                } else {
                    pen.line_to(p.0, p.1);
                }
            }
        } else {
            let fx: Vec<f64> = e.all(11).take(MAX_POINTS).collect();
            let fy: Vec<f64> = e.all(21).take(MAX_POINTS).collect();
            let fit: Vec<(f64, f64)> = fx.iter().zip(&fy).map(|(x, y)| m.p(*x, *y)).collect();
            let pts = if fit.len() >= 2 {
                fit
            } else {
                ctrl.iter().map(|(x, y)| m.p(*x, *y)).collect()
            };
            if pts.len() < 2 {
                return;
            }
            catmull_rom(&mut pen, &pts);
        }
        if closed {
            pen.close();
        }
        self.add(
            e,
            inh,
            "Spline",
            Geo::Path {
                segs: pen.segs,
                closed,
                fill: false,
            },
        );
    }

    fn insert(&mut self, e: &Ent<'_>, m: &M, inh: &Inherit, depth: usize) {
        let Some(name) = e.s(2) else { return };
        let Some(block) = self.doc.blocks.get(name) else {
            self.note(
                "noblock",
                "Some block references have no block and were left out.",
            );
            return;
        };
        if depth >= MAX_BLOCK_DEPTH {
            self.note("depth", "Blocks nested too deeply were cut at 8 levels.");
            return;
        }
        let (sx, sy) = (e.fd(41, 1.0), e.fd(42, 1.0));
        let rot = e.fd(50, 0.0).to_radians();
        let (cols, rows) = (
            e.i(70).clamp(1, 10_000) as usize,
            e.i(71).clamp(1, 10_000) as usize,
        );
        if cols * rows > MAX_ARRAY {
            self.note("array", "A block array with too many copies was cut.");
        }
        let (dc, dr) = (e.fd(44, 0.0), e.fd(45, 0.0));
        let (c, s) = (rot.cos(), rot.sin());
        // Layer, colour, weight and line type the block's own entities may take from it.
        let own = clean(e.s(8).unwrap_or("0"), 80);
        let layer = match (&inh.layer, own.as_str()) {
            (Some(l), "0") => l.clone(),
            _ => own,
        };
        let lay = self.doc.layers.get(&layer);
        let rgb = match e.f(62).map(|v| v as i64) {
            Some(n) if (1..256).contains(&n) => Some(aci_rgb(n as usize)),
            _ if e.f(420).is_some() => Some(true_colour(e.i(420))),
            _ => lay.map(|l| l.rgb).or(inh.rgb),
        };
        let child = Inherit {
            layer: Some(layer),
            rgb,
            lw: lay.map(|l| l.lw.max(0.0) / 100.0).or(inh.lw),
            ltype: inh.ltype.clone(),
        };
        let base = block.base;
        let (ix, iy) = (e.fd(10, 0.0), e.fd(20, 0.0));
        let mut done = 0usize;
        'outer: for r in 0..rows {
            for col in 0..cols {
                if done >= MAX_ARRAY {
                    break 'outer;
                }
                done += 1;
                self.visits += 1;
                if self.visits > MAX_VISITS {
                    return;
                }
                let off = (col as f64 * dc, r as f64 * dr);
                // Block point -> minus base -> scale -> rotate -> insertion + array offset.
                let local = M([
                    c * sx,
                    s * sx,
                    -s * sy,
                    c * sy,
                    ix + off.0 * c - off.1 * s,
                    iy + off.0 * s + off.1 * c,
                ]);
                let t = M([1.0, 0.0, 0.0, 1.0, -base.0, -base.1])
                    .then(&local)
                    .then(m);
                self.entities(&block.ents, &t, &child, depth + 1);
                if self.prims.len() >= MAX_PRIMS {
                    self.add_full();
                    return;
                }
            }
        }
    }
}

fn catmull_rom(pen: &mut Pen, pts: &[(f64, f64)]) {
    pen.move_to(pts[0].0, pts[0].1);
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let (p1, p2) = (pts[i], pts[i + 1]);
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        pen.segs
            .push(S::Curve([c1.0, c1.1, c2.0, c2.1, p2.0, p2.1]));
        pen.last = p2;
    }
}

/// A point of a B-spline (Cox-de Boor, in the de Boor form).
fn de_boor(p: usize, knots: &[f64], ctrl: &[(f64, f64)], t: f64) -> (f64, f64) {
    let n = ctrl.len();
    // The span with knots[k] <= t < knots[k+1] (the last span for t at the end).
    let mut k = p;
    while k + 1 < n && t >= knots[k + 1] {
        k += 1;
    }
    let mut d: Vec<(f64, f64)> = (0..=p).map(|j| ctrl[j + k - p]).collect();
    for r in 1..=p {
        for j in (r..=p).rev() {
            let (a, b) = (knots[j + k - p], knots[j + 1 + k - r]);
            let den = b - a;
            let alpha = if den.abs() < 1e-12 {
                0.0
            } else {
                (t - a) / den
            };
            d[j] = (
                (1.0 - alpha) * d[j - 1].0 + alpha * d[j].0,
                (1.0 - alpha) * d[j - 1].1 + alpha * d[j].1,
            );
        }
    }
    d[p]
}

/// Text of a `TEXT` entity: the common `%%` codes turned into their characters.
fn text_of(raw: &str) -> String {
    let s = raw
        .replace("%%d", "\u{b0}")
        .replace("%%D", "\u{b0}")
        .replace("%%p", "\u{b1}")
        .replace("%%P", "\u{b1}")
        .replace("%%c", "\u{2300}")
        .replace("%%C", "\u{2300}");
    clean(&s, 2000)
}

/// The lines of an `MTEXT` string with its formatting codes taken out.
fn mtext_lines(raw: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('P') | Some('p') => out.push(String::new()),
                Some('~') => out.last_mut().map(|l| l.push(' ')).unwrap_or(()),
                Some('\\') => out.last_mut().map(|l| l.push('\\')).unwrap_or(()),
                Some('{') => out.last_mut().map(|l| l.push('{')).unwrap_or(()),
                Some('}') => out.last_mut().map(|l| l.push('}')).unwrap_or(()),
                Some(
                    'f' | 'F' | 'H' | 'C' | 'c' | 'T' | 'Q' | 'W' | 'A' | 'S' | 'L' | 'l' | 'O'
                    | 'o' | 'K' | 'k' | 'X',
                ) => {
                    // A code with arguments up to `;` (or none, for L, O and K).
                    let mut guard = 0;
                    while let Some(&n) = it.peek() {
                        if guard > 200 {
                            break;
                        }
                        guard += 1;
                        it.next();
                        if n == ';' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '{' | '}' => {}
            c => {
                if let Some(l) = out.last_mut() {
                    l.push(c);
                }
            }
        }
        if out.len() > 2000 {
            break;
        }
    }
    out.into_iter().map(|l| clean(&l, 1000)).collect()
}

// ---------------------------------------------------------------------------------------------
// Import

/// Pixels per drawing unit for an `$INSUNITS` code at `dpi` (0 = no units).
fn inches_per_unit(code: i64) -> Option<f64> {
    Some(match code {
        1 => 1.0,
        2 => 12.0,
        3 => 63360.0,
        4 => 1.0 / 25.4,
        5 => 1.0 / 2.54,
        6 => 39.370_078_74,
        7 => 39_370.078_74,
        8 => 1.0e-6,
        9 => 0.001,
        10 => 36.0,
        11 => 1.0e-10 / 0.0254,
        12 => 1.0e-9 / 0.0254,
        13 => 1.0e-6 / 0.0254,
        14 => 0.1 / 0.0254,
        15 => 10.0 / 0.0254,
        16 => 100.0 / 0.0254,
        17 => 1.0e9 / 0.0254,
        _ => return None,
    })
}

/// Reads ASCII DXF bytes as items.
pub fn import(data: &[u8], opts: &PdfOptions) -> Result<PdfDrawing, IoError> {
    if data.len() as u64 > MAX_FILE {
        return Err(corrupt(format!(
            "the DXF file is too large ({} MB; at most {} MB)",
            data.len() / (1024 * 1024),
            MAX_FILE / (1024 * 1024)
        )));
    }
    if data.starts_with(concat!("Auto", "CAD Binary DXF").as_bytes()) {
        return Err(corrupt(
            "the DXF file is in the binary form; save it as ASCII DXF in the CAD program",
        ));
    }
    let text = String::from_utf8_lossy(data);
    let doc = parse(&text)?;
    if doc.entities.is_empty() {
        return Err(corrupt("the DXF file has no drawing entities"));
    }
    let dpi = if opts.dpi.is_finite() {
        opts.dpi.clamp(MIN_DPI, MAX_DPI)
    } else {
        DEFAULT_DPI
    };
    let mut cx = Ctx {
        doc: &doc,
        prims: Vec::new(),
        layer_names: Vec::new(),
        layer_index: HashMap::new(),
        notes: Vec::new(),
        noted: Default::default(),
        full: false,
        visits: 0,
    };
    let inh = Inherit {
        layer: None,
        rgb: None,
        lw: None,
        ltype: None,
    };
    cx.entities(&doc.entities, &M::ID, &inh, 0);
    if cx.prims.is_empty() {
        return Err(corrupt("the DXF file has nothing the program can draw"));
    }

    // Extent of every point (control points included).
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    {
        let mut add = |x: f64, y: f64| {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        };
        for p in &cx.prims {
            match &p.geo {
                Geo::Path { segs, .. } => {
                    for s in segs {
                        match *s {
                            S::Move(x, y) | S::Line(x, y) => add(x, y),
                            S::Curve(v) => {
                                add(v[0], v[1]);
                                add(v[2], v[3]);
                                add(v[4], v[5]);
                            }
                            S::Close => {}
                        }
                    }
                }
                Geo::Text(t) => {
                    add(t.at.0, t.at.1);
                    add(t.at.0 + t.height * 4.0, t.at.1 + t.height);
                }
            }
        }
    }
    if !(x1 >= x0 && y1 >= y0) {
        return Err(corrupt("the DXF drawing has no extent"));
    }
    let (bw, bh) = ((x1 - x0).max(1e-9), (y1 - y0).max(1e-9));
    let mut notes = std::mem::take(&mut cx.notes);
    let mut scale = match inches_per_unit(doc.insunits) {
        Some(inch) => inch * f64::from(dpi),
        None => f64::from(dpi) / 96.0,
    };
    let long = bw.max(bh);
    let px_long = long * scale;
    if !(50.0..=20_000.0).contains(&px_long) {
        let target = if px_long < 50.0 { 1200.0 } else { 8000.0 };
        scale = target / long;
        notes.push(format!(
            "The drawing's size ({} units) did not fit a sensible pixel size, so it was fitted \
             to {target:.0} pixels on its long side.",
            long as i64
        ));
    }
    let max_side = MAX_CANVAS - 2.0 * MARGIN_PX;
    if bw * scale > max_side || bh * scale > max_side {
        scale = max_side / bw.max(bh);
        notes.push(
            "The drawing was scaled down to fit the largest canvas the program allows.".into(),
        );
    }
    let width = (bw * scale + 2.0 * MARGIN_PX).ceil();
    let height = (bh * scale + 2.0 * MARGIN_PX).ceil();
    let tx = |x: f64, y: f64| ((x - x0) * scale + MARGIN_PX, (y1 - y) * scale + MARGIN_PX);
    let px_per_mm = f64::from(dpi) / 25.4;
    let hair = f64::from(dpi) / 96.0;

    // Group the pieces by layer, in order of first use.
    let mut by_layer: Vec<Vec<&Prim>> = vec![Vec::new(); cx.layer_names.len()];
    for p in &cx.prims {
        by_layer[p.layer].push(p);
    }
    let mut groups: Vec<SvgItem> = Vec::new();
    let mut items_made = 0usize;
    let mut shapes = 0usize;
    for (li, prims) in by_layer.iter().enumerate() {
        if prims.is_empty() {
            continue;
        }
        let mut children: Vec<SvgItem> = Vec::new();
        let paths = prims
            .iter()
            .filter(|p| matches!(p.geo, Geo::Path { .. }))
            .count();
        let merge = paths > MERGE_ABOVE;
        // Merged strokes: one shape per style.
        let mut merged: Vec<(MergeKey, BezPath)> = Vec::new();
        let mut merged_index: HashMap<MergeKey, usize> = HashMap::new();
        for p in prims {
            let width = (p.lw_mm * px_per_mm).max(hair) as f32;
            match &p.geo {
                Geo::Path { segs, closed, fill } => {
                    let bez = to_bez(segs, &tx);
                    if merge && !*fill {
                        let key = MergeKey {
                            rgb: p.rgb,
                            width: width.to_bits(),
                            dash: p.dash.iter().map(|d| (d * scale).to_bits()).collect(),
                        };
                        let i = *merged_index.entry(key.clone()).or_insert_with(|| {
                            merged.push((key.clone(), BezPath::new()));
                            merged.len() - 1
                        });
                        for el in bez.elements() {
                            merged[i].1.push(*el);
                        }
                        continue;
                    }
                    if items_made >= MAX_ITEMS {
                        continue;
                    }
                    let parts = subpaths(&bez, Affine::IDENTITY);
                    if parts.is_empty() {
                        continue;
                    }
                    let colour = Paint::Solid([p.rgb[0], p.rgb[1], p.rgb[2], 255]);
                    for part in split_parts(parts) {
                        shapes += 1;
                        items_made += 1;
                        children.push(SvgItem::Shape(SvgShape {
                            name: p.kind.to_string(),
                            id: String::new(),
                            data: VectorData {
                                paths: part,
                                fill: (*fill).then(|| colour.clone()),
                                stroke: (!*fill)
                                    .then(|| line(colour.clone(), width, &p.dash, scale)),
                                fill_rule: FillRule::NonZero,
                                ..VectorData::default()
                            },
                            opacity: 1.0,
                            blend: BlendMode::Normal,
                            drawn: None,
                        }));
                    }
                    let _ = closed;
                }
                Geo::Text(t) => {
                    if items_made >= MAX_ITEMS {
                        continue;
                    }
                    let size = (t.height * scale * 1.35).clamp(1.0, 5000.0);
                    let at = tx(t.at.0, t.at.1);
                    // The page is y-down: a counter-clockwise angle runs up on the screen.
                    let a = t.rot.to_radians();
                    let (c, s) = (a.cos(), -a.sin());
                    let data = TextData {
                        text: t.text.clone(),
                        family: String::new(),
                        size: size as f32,
                        color: [p.rgb[0], p.rgb[1], p.rgb[2], 255],
                        ..TextData::default()
                    };
                    items_made += 1;
                    children.push(SvgItem::Text(SvgText {
                        name: t.text.chars().take(30).collect(),
                        chunks: vec![SvgTextChunk {
                            data,
                            families: vec![vec!["sans-serif".to_string()]],
                            at: (0.0, 0.0),
                            anchor: t.anchor,
                            scale: 1.0,
                            path_ref: None,
                        }],
                        to_page: [
                            c as f32,
                            s as f32,
                            -s as f32,
                            c as f32,
                            at.0 as f32,
                            at.1 as f32,
                        ],
                        outlines: Vec::new(),
                    }));
                }
            }
        }
        for (key, bez) in merged {
            for part in split_parts(subpaths(&bez, Affine::IDENTITY)) {
                if items_made >= MAX_ITEMS {
                    break;
                }
                shapes += 1;
                items_made += 1;
                let dash: Vec<f64> = key
                    .dash
                    .iter()
                    .map(|b| f64::from_bits(*b) / scale)
                    .collect();
                children.push(SvgItem::Shape(SvgShape {
                    name: format!("{} lines", cx.layer_names[li]),
                    id: String::new(),
                    data: VectorData {
                        paths: part,
                        fill: None,
                        stroke: Some(line(
                            Paint::Solid([key.rgb[0], key.rgb[1], key.rgb[2], 255]),
                            f32::from_bits(key.width),
                            &dash,
                            scale,
                        )),
                        fill_rule: FillRule::NonZero,
                        ..VectorData::default()
                    },
                    opacity: 1.0,
                    blend: BlendMode::Normal,
                    drawn: None,
                }));
            }
        }
        if children.is_empty() {
            continue;
        }
        groups.push(SvgItem::Group(SvgGroup {
            name: cx.layer_names[li].clone(),
            opacity: 1.0,
            blend: BlendMode::Normal,
            mask: None,
            blur: None,
            shadow: None,
            overlay: None,
            children,
        }));
    }
    if items_made >= MAX_ITEMS {
        notes.push("The drawing has more shapes than the program imports at once.".into());
    }
    if shapes > 0 && cx.prims.iter().any(|p| matches!(p.geo, Geo::Text(_))) {
        notes.push(
            "Text is imported as text layers in the sans-serif font; the drawing's own text \
             styles and fonts are not kept."
                .into(),
        );
    }
    let (w, h) = (width as u32, height as u32);
    Ok(PdfDrawing {
        shapes: SvgShapes {
            size: (w.max(1), h.max(1)),
            items: groups,
            symbols: Vec::new(),
            notes,
        },
        pages: vec![PdfPage {
            name: "Drawing".into(),
            x: 0,
            y: 0,
            width: w.max(1),
            height: h.max(1),
        }],
        page_count: 1,
        dpi,
        title: None,
    })
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct MergeKey {
    rgb: [u8; 3],
    width: u32,
    dash: Vec<u64>,
}

fn line(paint: Paint, width: f32, dash: &[f64], scale: f64) -> StrokeStyle {
    StrokeStyle {
        paint,
        width,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        miter_limit: 10.0,
        dash: if dash.iter().all(|d| *d <= 0.0) {
            Vec::new()
        } else {
            dash.iter()
                .take(16)
                .map(|d| (d.max(0.0) * scale) as f32)
                .collect()
        },
        brush: None,
        opts: nvp_core::StrokeOpts::default(),
    }
}

fn to_bez(segs: &[S], tx: &dyn Fn(f64, f64) -> (f64, f64)) -> BezPath {
    let mut b = BezPath::new();
    let pt = |x: f64, y: f64| {
        let (a, c) = tx(x, y);
        Point::new(a, c)
    };
    for s in segs {
        match *s {
            S::Move(x, y) => b.move_to(pt(x, y)),
            S::Line(x, y) => b.line_to(pt(x, y)),
            S::Curve(v) => b.curve_to(pt(v[0], v[1]), pt(v[2], v[3]), pt(v[4], v[5])),
            S::Close => b.close_path(),
        }
    }
    b
}

#[cfg(test)]
mod tests;
