//! More stroke options: alignment (centre, inside, outside), arrowheads at the ends of open paths
//! and a width profile along the path (taper, bulge ...).
//!
//! Like the path brushes, the geometry is made here as plain data (a path to stroke, polygons to
//! fill) so the renderer (`nvp-vector`), the SVG writer (`nvp-io`) and the PDF writer (`nvp-pdf`)
//! draw the same thing. All shapes of the arrowheads are original work (simple polygons).

use crate::pathbrush::{P, circle, dist, oriented, polygons, profile_polygons, smooth};
use crate::vector::{Node, StrokeStyle, SubPath};

/// The most points a width profile may have.
pub const MAX_PROFILE_POINTS: usize = 16;
/// The most polygons the arrowheads of one shape may consist of.
const MAX_ARROW_POLYGONS: usize = 20_000;
/// Longest side of an arrowhead, in pixels.
const MAX_ARROW: f32 = 4000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeAlign {
    /// The line is centred on the outline (the usual look).
    #[default]
    Centre,
    /// The whole line lies inside the outline.
    Inside,
    /// The whole line lies outside the outline.
    Outside,
}

impl StrokeAlign {
    pub const ALL: [StrokeAlign; 3] = [
        StrokeAlign::Centre,
        StrokeAlign::Inside,
        StrokeAlign::Outside,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StrokeAlign::Centre => "Centre",
            StrokeAlign::Inside => "Inside",
            StrokeAlign::Outside => "Outside",
        }
    }

    pub fn code(self) -> u8 {
        match self {
            StrokeAlign::Centre => 0,
            StrokeAlign::Inside => 1,
            StrokeAlign::Outside => 2,
        }
    }

    pub fn from_code(c: u8) -> Self {
        match c {
            1 => StrokeAlign::Inside,
            2 => StrokeAlign::Outside,
            _ => StrokeAlign::Centre,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowShape {
    Triangle,
    /// Two strokes forming a "V".
    Open,
    Circle,
    Square,
    Diamond,
    /// A short line across the path.
    Bar,
}

impl ArrowShape {
    pub const ALL: [ArrowShape; 6] = [
        ArrowShape::Triangle,
        ArrowShape::Open,
        ArrowShape::Circle,
        ArrowShape::Square,
        ArrowShape::Diamond,
        ArrowShape::Bar,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ArrowShape::Triangle => "Triangle",
            ArrowShape::Open => "Open arrow",
            ArrowShape::Circle => "Circle",
            ArrowShape::Square => "Square",
            ArrowShape::Diamond => "Diamond",
            ArrowShape::Bar => "Bar",
        }
    }

    /// The name used in files and by the agent API.
    pub fn id(self) -> &'static str {
        match self {
            ArrowShape::Triangle => "triangle",
            ArrowShape::Open => "open",
            ArrowShape::Circle => "circle",
            ArrowShape::Square => "square",
            ArrowShape::Diamond => "diamond",
            ArrowShape::Bar => "bar",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArrowPlace {
    /// The tip of the arrowhead is at the end of the path (the head lies on the path).
    #[default]
    Tip,
    /// The head starts at the end of the path and points beyond it.
    Base,
    /// The middle of the head is on the end of the path (a dot on the end point, as SVG markers
    /// with their reference point in the middle draw it); the line is not cut back.
    Centre,
}

impl ArrowPlace {
    pub const ALL: [ArrowPlace; 3] = [ArrowPlace::Tip, ArrowPlace::Base, ArrowPlace::Centre];

    /// What the Stroke panel calls it.
    pub fn label(self) -> &'static str {
        match self {
            ArrowPlace::Tip => "Tip on the end",
            ArrowPlace::Base => "Beyond the end",
            ArrowPlace::Centre => "Centred on the end",
        }
    }

    /// The number stored in `.nvp` files (older programs read anything but 1 as Tip).
    pub fn code(self) -> u8 {
        match self {
            ArrowPlace::Tip => 0,
            ArrowPlace::Base => 1,
            ArrowPlace::Centre => 2,
        }
    }

    pub fn from_code(c: u8) -> Self {
        match c {
            1 => ArrowPlace::Base,
            2 => ArrowPlace::Centre,
            _ => ArrowPlace::Tip,
        }
    }

    /// The name used by the agent API.
    pub fn id(self) -> &'static str {
        match self {
            ArrowPlace::Tip => "tip",
            ArrowPlace::Base => "base",
            ArrowPlace::Centre => "centre",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "tip" => Some(ArrowPlace::Tip),
            "base" => Some(ArrowPlace::Base),
            "centre" | "center" => Some(ArrowPlace::Centre),
            _ => None,
        }
    }
}

/// An arrowhead at one end of an open path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrow {
    pub shape: ArrowShape,
    /// Size relative to the line width: 1 is four line widths long (at least four pixels).
    pub scale: f32,
    pub place: ArrowPlace,
}

impl Arrow {
    pub fn new(shape: ArrowShape) -> Self {
        Self {
            shape,
            scale: 1.0,
            place: ArrowPlace::Tip,
        }
    }

    pub fn sanitize(&mut self) {
        self.scale = if self.scale.is_finite() {
            self.scale.clamp(0.1, 10.0)
        } else {
            1.0
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfilePreset {
    TaperBoth,
    TaperStart,
    TaperEnd,
    Bulge,
    /// Thin, thick, thin: like a pen pressed hard in the middle of a stroke.
    Pressure,
    Wave,
}

impl ProfilePreset {
    pub const ALL: [ProfilePreset; 6] = [
        ProfilePreset::TaperBoth,
        ProfilePreset::TaperStart,
        ProfilePreset::TaperEnd,
        ProfilePreset::Bulge,
        ProfilePreset::Pressure,
        ProfilePreset::Wave,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProfilePreset::TaperBoth => "Taper both ends",
            ProfilePreset::TaperStart => "Taper start",
            ProfilePreset::TaperEnd => "Taper end",
            ProfilePreset::Bulge => "Bulge",
            ProfilePreset::Pressure => "Pressure",
            ProfilePreset::Wave => "Wave",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            ProfilePreset::TaperBoth => "taper_both",
            ProfilePreset::TaperStart => "taper_start",
            ProfilePreset::TaperEnd => "taper_end",
            ProfilePreset::Bulge => "bulge",
            ProfilePreset::Pressure => "pressure",
            ProfilePreset::Wave => "wave",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// How wide the line is along an open path: points of (position 0..=1 along the length, factor
/// of the stroke width 0..=4), joined by smoothstep ease between neighbours (flat tangent at every
/// point: never overshoots, so a factor stays inside the range of the points). A closed path wraps
/// (`factor_closed`). A profile and a path brush exclude each other: the profile wins when set
/// (`plan` draws the profile; the API and the panels clear the brush when a profile is set).
#[derive(Clone, Debug, PartialEq)]
pub struct WidthProfile {
    pub points: Vec<(f32, f32)>,
}

impl WidthProfile {
    pub fn preset(p: ProfilePreset) -> Self {
        let points = match p {
            ProfilePreset::TaperBoth => vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)],
            ProfilePreset::TaperStart => vec![(0.0, 0.0), (0.6, 1.0), (1.0, 1.0)],
            ProfilePreset::TaperEnd => vec![(0.0, 1.0), (0.4, 1.0), (1.0, 0.0)],
            ProfilePreset::Bulge => vec![(0.0, 0.35), (0.5, 1.4), (1.0, 0.35)],
            ProfilePreset::Pressure => {
                vec![(0.0, 0.1), (0.2, 0.7), (0.5, 1.5), (0.8, 0.7), (1.0, 0.1)]
            }
            ProfilePreset::Wave => {
                vec![(0.0, 0.4), (0.25, 1.4), (0.5, 0.4), (0.75, 1.4), (1.0, 0.4)]
            }
        };
        Self { points }
    }

    /// The width factor on a closed path: the profile with a linear correction so that the
    /// start and the end of the loop (t = 0 and t = 1) get the same width.
    pub fn factor_closed(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        (self.factor(t) + t * (self.factor(0.0) - self.factor(1.0))).clamp(0.0, 4.0)
    }

    /// The same profile run backwards.
    pub fn reversed(&self) -> Self {
        let mut points: Vec<_> = self.points.iter().map(|p| (1.0 - p.0, p.1)).collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { points }
    }

    /// The first half mirrored onto the second, so both ends look alike.
    pub fn mirrored(&self) -> Self {
        let mut points: Vec<(f32, f32)> =
            self.points.iter().copied().filter(|p| p.0 < 0.5).collect();
        points.push((0.5, self.factor(0.5)));
        let n = points.len() - 1;
        for i in (0..n).rev() {
            points.push((1.0 - points[i].0, points[i].1));
        }
        points.truncate(MAX_PROFILE_POINTS);
        Self { points }
    }

    /// Adds a point at `t` on the curve (kept sorted); `None` when full.
    pub fn insert(&mut self, t: f32) -> Option<usize> {
        if self.points.len() >= MAX_PROFILE_POINTS {
            return None;
        }
        let t = t.clamp(0.0, 1.0);
        let f = self.factor(t);
        let at = self.points.partition_point(|p| p.0 <= t);
        self.points.insert(at, (t, f));
        Some(at)
    }

    /// Removes point `i` unless that would leave fewer than two.
    pub fn remove(&mut self, i: usize) -> bool {
        if self.points.len() <= 2 || i >= self.points.len() {
            return false;
        }
        self.points.remove(i);
        true
    }

    /// Sorts the points and brings them into range. Fewer than two points: `false` (drop it).
    pub fn sanitize(&mut self) -> bool {
        self.points.retain(|p| p.0.is_finite() && p.1.is_finite());
        self.points.truncate(MAX_PROFILE_POINTS);
        for p in &mut self.points {
            p.0 = p.0.clamp(0.0, 1.0);
            p.1 = p.1.clamp(0.0, 4.0);
        }
        self.points.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.points.len() >= 2
    }

    /// The width factor at position `t` (0..=1).
    pub fn factor(&self, t: f32) -> f32 {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return 1.0;
        };
        if t <= first.0 {
            return first.1;
        }
        if t >= last.0 {
            return last.1;
        }
        for w in self.points.windows(2) {
            let ((t0, f0), (t1, f1)) = (w[0], w[1]);
            if t >= t0 && t <= t1 {
                let u = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
                return f0 + (f1 - f0) * smooth(u);
            }
        }
        last.1
    }
}

/// The extra stroke options of a shape (`StrokeStyle::opts`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrokeOpts {
    pub align: StrokeAlign,
    pub arrow_start: Option<Arrow>,
    pub arrow_end: Option<Arrow>,
    pub profile: Option<WidthProfile>,
    /// Where the dash pattern starts (SVG `stroke-dashoffset`), in the stroke's own length unit.
    /// It lives here so that the many places that build a `StrokeStyle` keep working; it does
    /// NOT make the stroke "special" (see `is_plain`).
    pub dash_offset: f32,
    /// Trim paths: only a part of each path is stroked ("draw on"); `None` = all of it.
    pub trim: Option<Trim>,
}

/// The part of each path that is stroked: from `start` to `end` (shares of the path's length,
/// 0..=1), the whole range moved along by `offset` (turns; it wraps around, so a closed path
/// shows a piece crossing its start point and an open path two pieces).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trim {
    pub start: f32,
    pub end: f32,
    pub offset: f32,
}

impl Default for Trim {
    fn default() -> Self {
        Trim {
            start: 0.0,
            end: 1.0,
            offset: 0.0,
        }
    }
}

impl Trim {
    pub fn cleaned(self) -> Trim {
        let f =
            |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
        Trim {
            start: f(self.start, 0.0, 1.0, 0.0),
            end: f(self.end, 0.0, 1.0, 1.0),
            offset: f(self.offset, -1000.0, 1000.0, 0.0),
        }
    }

    /// Whether every path is stroked whole.
    pub fn is_full(&self) -> bool {
        self.start <= 0.0 && self.end >= 1.0
    }
}

impl StrokeOpts {
    /// Nothing special: the stroke is the plain even line (a dash offset is still a plain line).
    pub fn is_plain(&self) -> bool {
        StrokeOpts {
            dash_offset: 0.0,
            ..self.clone()
        } == StrokeOpts::default()
    }

    pub fn sanitize(&mut self) {
        if !self.dash_offset.is_finite() {
            self.dash_offset = 0.0;
        }
        self.trim = self.trim.map(Trim::cleaned).filter(|t| !t.is_full());
        self.dash_offset = self.dash_offset.clamp(-1.0e6, 1.0e6);
        for a in [&mut self.arrow_start, &mut self.arrow_end]
            .into_iter()
            .flatten()
        {
            a.sanitize();
        }
        if let Some(p) = &mut self.profile
            && !p.sanitize()
        {
            self.profile = None;
        }
    }
}

// ----------------------------------------------------------------------------- geometry

fn seg_ctrl(a: &Node, b: &Node) -> (P, P, P, P) {
    (
        (a.x, a.y),
        a.h_out.unwrap_or((a.x, a.y)),
        b.h_in.unwrap_or((b.x, b.y)),
        (b.x, b.y),
    )
}

fn cubic_at(c: (P, P, P, P), t: f32) -> P {
    let u = 1.0 - t;
    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        w0 * c.0.0 + w1 * c.1.0 + w2 * c.2.0 + w3 * c.3.0,
        w0 * c.0.1 + w1 * c.1.1 + w2 * c.2.1 + w3 * c.3.1,
    )
}

const SAMPLES: usize = 32;

fn seg_len(a: &Node, b: &Node) -> f32 {
    if a.h_out.is_none() && b.h_in.is_none() {
        return dist((a.x, a.y), (b.x, b.y));
    }
    let c = seg_ctrl(a, b);
    let mut prev = c.0;
    let mut len = 0.0;
    for i in 1..=SAMPLES {
        let p = cubic_at(c, i as f32 / SAMPLES as f32);
        len += dist(prev, p);
        prev = p;
    }
    len
}

/// The parameter at which the arc length from the start of the segment is `target`.
fn t_at_length(a: &Node, b: &Node, target: f32) -> f32 {
    let c = seg_ctrl(a, b);
    let mut prev = c.0;
    let mut acc = 0.0;
    for i in 1..=SAMPLES {
        let t = i as f32 / SAMPLES as f32;
        let p = cubic_at(c, t);
        let step = dist(prev, p);
        if acc + step >= target && step > 1e-9 {
            let u = (target - acc) / step;
            return ((i - 1) as f32 + u) / SAMPLES as f32;
        }
        acc += step;
        prev = p;
    }
    1.0
}

fn lerp(a: P, b: P, t: f32) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Cuts `amount` pixels off the end of an open path (curves are split exactly).
fn trim_end(nodes: &mut Vec<Node>, amount: f32) {
    let mut rem = amount;
    while nodes.len() >= 2 && rem > 1e-4 {
        let n = nodes.len();
        let (a, b) = (nodes[n - 2], nodes[n - 1]);
        let len = seg_len(&a, &b);
        if rem >= len - 1e-4 {
            rem -= len;
            nodes.pop();
            continue;
        }
        if a.h_out.is_none() && b.h_in.is_none() {
            let p = lerp((a.x, a.y), (b.x, b.y), (len - rem) / len);
            nodes[n - 1] = Node::corner(p.0, p.1);
        } else {
            let t = t_at_length(&a, &b, len - rem);
            let (p0, c1, c2, p3) = seg_ctrl(&a, &b);
            let (q0, q1) = (lerp(p0, c1, t), lerp(c1, c2, t));
            let q2 = lerp(c2, p3, t);
            let (r0, r1) = (lerp(q0, q1, t), lerp(q1, q2, t));
            let m = lerp(r0, r1, t);
            nodes[n - 2].h_out = Some(q0);
            nodes[n - 1] = Node {
                x: m.0,
                y: m.1,
                h_in: Some(r0),
                h_out: None,
                hide_edge: false,
            };
        }
        return;
    }
}

fn reversed(nodes: &[Node]) -> Vec<Node> {
    crate::vector::reverse_nodes(nodes)
}

/// The nodes of an open path from `a` to `b` pixels along it (0 <= a < b <= its length).
fn cut_open(nodes: &[Node], a: f32, b: f32) -> Vec<Node> {
    let total: f32 = nodes.windows(2).map(|w| seg_len(&w[0], &w[1])).sum();
    let mut out = nodes.to_vec();
    if b < total {
        trim_end(&mut out, total - b);
    }
    if a > 0.0 {
        let mut r = reversed(&out);
        trim_end(&mut r, a);
        out = reversed(&r);
    }
    out
}

/// The parts of `paths` a trim keeps (each path trimmed on its own, as open paths).
pub fn trim_paths(paths: &[SubPath], trim: Trim) -> Vec<SubPath> {
    let trim = trim.cleaned();
    let mut out = Vec::new();
    let (lo, hi) = (trim.start.min(trim.end), trim.start.max(trim.end));
    let span = hi - lo;
    if span <= 0.0 {
        return out;
    }
    for p in paths {
        if p.nodes.len() < 2 {
            continue;
        }
        // A closed path as an open one that comes back to its first node.
        let mut ring = p.nodes.clone();
        if p.closed {
            ring.push(Node {
                h_out: None,
                ..p.nodes[0]
            });
        }
        let total: f32 = ring.windows(2).map(|w| seg_len(&w[0], &w[1])).sum();
        if total <= 1e-6 {
            continue;
        }
        let s0 = lo + trim.offset;
        let start = s0 - s0.floor();
        let end = start + span;
        let piece = |a: f32, b: f32, nodes: &[Node]| SubPath {
            nodes: cut_open(nodes, a, b),
            closed: false,
        };
        if span >= 1.0 {
            out.push(p.clone());
        } else if end <= 1.0 {
            out.push(piece(start * total, end * total, &ring));
        } else if p.closed {
            // Across the start point: the ring twice over.
            let mut twice = ring.clone();
            let j = ring.len() - 1;
            twice[j].h_out = p.nodes[0].h_out;
            twice.extend(ring.iter().skip(1).copied());
            out.push(piece(start * total, end * total, &twice));
        } else {
            out.push(piece(start * total, total, &ring));
            out.push(piece(0.0, (end - 1.0) * total, &ring));
        }
    }
    out.retain(|p| p.nodes.len() >= 2);
    out
}

/// The end of an open path and the direction it is travelling there (unit vector).
fn end_tangent(nodes: &[Node]) -> Option<(P, P)> {
    let n = nodes.len();
    if n < 2 {
        return None;
    }
    let (a, b) = (&nodes[n - 2], &nodes[n - 1]);
    let end = (b.x, b.y);
    let candidates = [b.h_in, a.h_out, Some((a.x, a.y))];
    for c in candidates.into_iter().flatten() {
        let d = dist(end, c);
        if d > 1e-3 {
            return Some((end, ((end.0 - c.0) / d, (end.1 - c.1) / d)));
        }
    }
    None
}

/// An arrowhead pointing along +x with its base at x = 0: the polygons, the length (to the tip)
/// and how far the line must be cut back so it does not poke out round the head.
fn arrow_local(shape: ArrowShape, size: f32, line: f32) -> (Vec<Vec<P>>, f32, f32) {
    let h = size / 2.0;
    match shape {
        ArrowShape::Triangle => (vec![vec![(0.0, -h), (size, 0.0), (0.0, h)]], size, size),
        ArrowShape::Open => {
            let t = (size * 0.2).max(line.max(1.0));
            let arm = |from: P| -> Vec<P> {
                let tip = (size, 0.0);
                let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
                let l = dx.hypot(dy).max(1e-6);
                let (ux, uy) = (dx / l, dy / l);
                let (nx, ny) = (-uy * t / 2.0, ux * t / 2.0);
                // The arm reaches a little past the tip so the two arms join in a point.
                let end = (tip.0 + ux * t / 2.0, tip.1 + uy * t / 2.0);
                vec![
                    (from.0 + nx, from.1 + ny),
                    (end.0 + nx, end.1 + ny),
                    (end.0 - nx, end.1 - ny),
                    (from.0 - nx, from.1 - ny),
                ]
            };
            (vec![arm((0.0, -h)), arm((0.0, h))], size, t)
        }
        ArrowShape::Circle => (vec![circle((h, 0.0), h)], size, h),
        ArrowShape::Square => (
            vec![vec![(0.0, -h), (size, -h), (size, h), (0.0, h)]],
            size,
            size,
        ),
        ArrowShape::Diamond => (
            vec![vec![(0.0, 0.0), (h, -h), (size, 0.0), (h, h)]],
            size,
            h,
        ),
        ArrowShape::Bar => {
            let t = (size * 0.18).max(1.0);
            let hh = size * 0.6;
            (vec![vec![(0.0, -hh), (t, -hh), (t, hh), (0.0, hh)]], t, 0.0)
        }
    }
}

/// An arrowhead in its own frame, for writers that place it themselves (SVG markers): +x points
/// out of the line, the end point of the uncut path is at x = 0.
pub struct ArrowHead {
    /// Positively wound polygons (filled non-zero), already shifted so the end point of the
    /// path is the origin.
    pub polygons: Vec<Vec<(f32, f32)>>,
    /// For a Circle: its centre (on the x axis) and radius in the same frame (the polygon is an
    /// approximation of this circle).
    pub circle: Option<((f32, f32), f32)>,
    /// How far `plan` cuts the line back for this head (before the 90 % limit for short paths).
    pub cut: f32,
}

/// The head `make_arrow` draws for `arrow` on a line `line` wide, in its own frame.
pub fn arrow_head(arrow: &Arrow, line: f32) -> ArrowHead {
    let size = (arrow.scale * line.max(1.0) * 4.0).clamp(1.0, MAX_ARROW);
    let (polys, len, setback) = arrow_local(arrow.shape, size, line);
    let shift = match arrow.place {
        ArrowPlace::Tip => -len,
        ArrowPlace::Base => 0.0,
        ArrowPlace::Centre => -len / 2.0,
    };
    let polygons = polys
        .into_iter()
        .filter_map(|poly| oriented(poly.into_iter().map(|(x, y)| (x + shift, y)).collect()))
        .collect();
    let round =
        (arrow.shape == ArrowShape::Circle).then_some(((size / 2.0 + shift, 0.0), size / 2.0));
    let cut = match arrow.place {
        ArrowPlace::Tip => setback,
        ArrowPlace::Base | ArrowPlace::Centre => 0.0,
    };
    ArrowHead {
        polygons,
        circle: round,
        cut,
    }
}

/// How far a line is cut back for this arrow (and the polygons of the head placed at `end`,
/// pointing along `dir`).
fn make_arrow(arrow: &Arrow, line: f32, end: P, dir: P) -> (f32, Vec<Vec<P>>) {
    let size = (arrow.scale * line.max(1.0) * 4.0).clamp(1.0, MAX_ARROW);
    let (polys, len, setback) = arrow_local(arrow.shape, size, line);
    let shift = match arrow.place {
        ArrowPlace::Tip => -len,
        ArrowPlace::Base => 0.0,
        ArrowPlace::Centre => -len / 2.0,
    };
    let n = (-dir.1, dir.0);
    let out = polys
        .into_iter()
        .filter_map(|poly| {
            oriented(
                poly.into_iter()
                    .map(|(x, y)| {
                        let x = x + shift;
                        (end.0 + dir.0 * x + n.0 * y, end.1 + dir.1 * x + n.1 * y)
                    })
                    .collect(),
            )
        })
        .collect();
    let cut = match arrow.place {
        ArrowPlace::Tip => setback,
        ArrowPlace::Base | ArrowPlace::Centre => 0.0,
    };
    (cut, out)
}

/// What to draw for a stroke.
pub enum Body {
    /// The (possibly shortened) paths, to be stroked with the ordinary line stroker.
    Plain(Vec<SubPath>),
    /// Polygons to be filled with the stroke's paint, non-zero rule (brush or width profile).
    Polygons(Vec<Vec<(f32, f32)>>),
}

pub struct Plan {
    pub body: Body,
    /// Arrowheads: filled with the stroke's paint, never clipped by the alignment.
    pub arrows: Vec<Vec<(f32, f32)>>,
    /// The width to stroke with: twice the line width when the line is aligned inside or
    /// outside (the unwanted half is cut away afterwards).
    pub width: f32,
    pub align: StrokeAlign,
}

/// Does this stroke need `plan` (otherwise the plain stroker draws it as it always did)?
pub fn needs_plan(s: &StrokeStyle) -> bool {
    s.brush.is_some() || !s.opts.is_plain()
}

/// Does the stroke `s` on `paths` need `plan`: [`needs_plan`], or some segment of the paths has
/// its stroke hidden (then only the visible runs are stroked).
pub fn needs_plan_on(paths: &[SubPath], s: &StrokeStyle) -> bool {
    needs_plan(s) || crate::vector::has_hidden_edges(paths)
}

/// Works out what to draw for the stroke `s` on `paths`. Segments whose stroke is hidden
/// (`Node::hide_edge`) are left out: the body is drawn along the visible runs, whose new ends
/// get the stroke's cap; a dash pattern, path brush or width profile starts again on every
/// run, and an arrowhead is only drawn at an end of an open path whose end segment is visible.
pub fn plan(paths: &[SubPath], s: &StrokeStyle) -> Plan {
    // A width profile wins over a path brush.
    let stamp = s.opts.profile.is_none() && matches!(s.brush, Some(crate::PathBrush::Stamp { .. }));
    let align = if stamp {
        StrokeAlign::Centre
    } else {
        s.opts.align
    };
    let width = if align == StrokeAlign::Centre {
        s.width
    } else {
        s.width * 2.0
    };
    let mut body_paths: Vec<SubPath> = match s.opts.trim {
        Some(t) if !t.is_full() => trim_paths(paths, t),
        _ => paths.to_vec(),
    };
    let mut arrows: Vec<Vec<P>> = Vec::new();
    if s.opts.arrow_start.is_some() || s.opts.arrow_end.is_some() {
        let ends = [
            s.opts.arrow_start.as_ref().map(|a| (a, true)),
            s.opts.arrow_end.as_ref().map(|a| (a, false)),
        ];
        for path in &mut body_paths {
            if path.closed || path.nodes.len() < 2 || arrows.len() > MAX_ARROW_POLYGONS {
                continue;
            }
            let last_seg = path.nodes.len() - 2;
            let total: f32 = path.nodes.windows(2).map(|w| seg_len(&w[0], &w[1])).sum();
            let mut cuts = [0.0f32; 2];
            for (slot, end) in ends.iter().enumerate() {
                let Some((arrow, at_start)) = end else {
                    continue;
                };
                // No head on an end whose segment shows no line.
                if path.edge_hidden(if *at_start { 0 } else { last_seg }) {
                    continue;
                }
                let nodes = if *at_start {
                    reversed(&path.nodes)
                } else {
                    path.nodes.clone()
                };
                if let Some((p, d)) = end_tangent(&nodes) {
                    let (cut, polys) = make_arrow(arrow, s.width, p, d);
                    cuts[slot] = cut;
                    arrows.extend(polys);
                }
            }
            // Never cut away more than most of the path.
            let limit = total * 0.9;
            let sum = cuts[0] + cuts[1];
            if sum > limit && sum > 0.0 {
                let k = limit / sum;
                cuts[0] *= k;
                cuts[1] *= k;
            }
            if cuts[0] > 0.0 {
                let mut r = reversed(&path.nodes);
                trim_end(&mut r, cuts[0]);
                path.nodes = reversed(&r);
            }
            if cuts[1] > 0.0 {
                trim_end(&mut path.nodes, cuts[1]);
            }
        }
    }
    let body_paths = crate::vector::edge_runs(&body_paths);
    let body = if let Some(profile) = &s.opts.profile {
        Body::Polygons(profile_polygons(&body_paths, width, s.cap, profile))
    } else if let Some(brush) = &s.brush {
        Body::Polygons(polygons(&body_paths, width, s.cap, brush))
    } else {
        Body::Plain(body_paths)
    };
    Plan {
        body,
        arrows,
        width,
        align,
    }
}

/// How far the stroke of `s` can reach beyond the outline, for sizing the picture.
pub fn reach(s: &StrokeStyle) -> f32 {
    let mut r = 0.0f32;
    for a in [&s.opts.arrow_start, &s.opts.arrow_end]
        .into_iter()
        .flatten()
    {
        let size = (a.scale * s.width.max(1.0) * 4.0).clamp(1.0, MAX_ARROW);
        r = r.max(size * 1.5);
    }
    if s.opts.align != StrokeAlign::Centre {
        r = r.max(s.width);
    }
    if let Some(p) = &s.opts.profile {
        let m = p.points.iter().map(|p| p.1).fold(1.0f32, f32::max);
        let k = if s.opts.align == StrokeAlign::Centre {
            0.5
        } else {
            1.0
        };
        r = r.max(s.width * m * k);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(x0: f32, y0: f32, x1: f32, y1: f32) -> SubPath {
        SubPath {
            nodes: vec![Node::corner(x0, y0), Node::corner(x1, y1)],
            closed: false,
        }
    }

    fn stroke(width: f32) -> StrokeStyle {
        StrokeStyle::solid([0, 0, 0, 255], width)
    }

    fn max_x(polys: &[Vec<P>]) -> f32 {
        polys.iter().flatten().map(|p| p.0).fold(f32::MIN, f32::max)
    }

    fn min_x(polys: &[Vec<P>]) -> f32 {
        polys.iter().flatten().map(|p| p.0).fold(f32::MAX, f32::min)
    }

    #[test]
    fn a_plain_stroke_needs_no_plan_and_an_aligned_one_doubles_the_width() {
        let mut s = stroke(4.0);
        assert!(!needs_plan(&s));
        s.opts.align = StrokeAlign::Inside;
        assert!(needs_plan(&s));
        let p = plan(&[line(0.0, 0.0, 50.0, 0.0)], &s);
        assert_eq!(p.width, 8.0);
        assert!(matches!(p.body, Body::Plain(_)));
        // Stamps cannot be aligned.
        s.brush = Some(crate::PathBrush::stamp(crate::StampShape::Circle));
        assert_eq!(plan(&[line(0.0, 0.0, 50.0, 0.0)], &s).width, 4.0);
    }

    #[test]
    fn an_arrow_at_the_end_has_its_tip_on_the_end_and_the_line_stops_at_its_base() {
        let mut s = stroke(4.0);
        s.opts.arrow_end = Some(Arrow::new(ArrowShape::Triangle));
        let p = plan(&[line(0.0, 0.0, 100.0, 0.0)], &s);
        assert!(
            (max_x(&p.arrows) - 100.0).abs() < 1e-3,
            "{}",
            max_x(&p.arrows)
        );
        // The head is 16 px long (4 line widths).
        assert!((min_x(&p.arrows) - 84.0).abs() < 1e-3);
        let Body::Plain(paths) = &p.body else {
            panic!("plain body")
        };
        let end = paths[0].nodes.last().unwrap();
        assert!((end.x - 84.0).abs() < 1e-3 && end.y.abs() < 1e-3);
        // The start is untouched.
        assert_eq!(paths[0].nodes[0].x, 0.0);

        // Base placement: the head lies beyond the end and the line is not cut.
        let mut a = Arrow::new(ArrowShape::Triangle);
        a.place = ArrowPlace::Base;
        s.opts.arrow_end = Some(a);
        let p = plan(&[line(0.0, 0.0, 100.0, 0.0)], &s);
        assert!((max_x(&p.arrows) - 116.0).abs() < 1e-3);
        let Body::Plain(paths) = &p.body else {
            panic!()
        };
        assert_eq!(paths[0].nodes.last().unwrap().x, 100.0);
    }

    #[test]
    fn start_arrows_point_backwards_and_every_shape_makes_polygons() {
        let mut s = stroke(3.0);
        s.opts.arrow_start = Some(Arrow::new(ArrowShape::Triangle));
        let p = plan(&[line(10.0, 5.0, 110.0, 5.0)], &s);
        assert!((min_x(&p.arrows) - 10.0).abs() < 1e-3, "tip at the start");
        for shape in ArrowShape::ALL {
            let mut s = stroke(3.0);
            s.opts.arrow_end = Some(Arrow::new(shape));
            s.opts.arrow_start = Some(Arrow::new(shape));
            let p = plan(&[line(0.0, 0.0, 80.0, 40.0)], &s);
            assert!(!p.arrows.is_empty(), "{shape:?}");
            assert!(
                p.arrows
                    .iter()
                    .flatten()
                    .all(|q| q.0.is_finite() && q.1.is_finite())
            );
            assert_eq!(ArrowShape::from_id(shape.id()), Some(shape));
        }
    }

    #[test]
    fn a_centred_head_sits_on_the_end_point_and_keeps_the_line_whole() {
        let mut s = stroke(4.0);
        s.opts.arrow_end = Some(Arrow {
            place: ArrowPlace::Centre,
            ..Arrow::new(ArrowShape::Circle)
        });
        let p = plan(&[line(10.0, 5.0, 110.0, 5.0)], &s);
        // A circle 16 px across centred on x = 110.
        assert!(
            (max_x(&p.arrows) - 118.0).abs() < 1e-3,
            "{}",
            max_x(&p.arrows)
        );
        assert!((min_x(&p.arrows) - 102.0).abs() < 1e-3);
        let Body::Plain(paths) = &p.body else {
            panic!("a plain line");
        };
        let end = paths[0].nodes.last().unwrap();
        assert!((end.x - 110.0).abs() < 1e-3, "the line is not cut back");
        for place in [ArrowPlace::Tip, ArrowPlace::Base, ArrowPlace::Centre] {
            assert_eq!(ArrowPlace::from_code(place.code()), place);
            assert_eq!(ArrowPlace::from_id(place.id()), Some(place));
        }
    }

    #[test]
    fn hidden_edges_are_left_out_of_the_body_and_lose_their_arrowheads() {
        let mut s = stroke(4.0);
        assert!(!needs_plan_on(&[line(0.0, 0.0, 10.0, 0.0)], &s));
        let mut p = SubPath {
            nodes: (0..4)
                .map(|i| Node::corner(i as f32 * 100.0, 0.0))
                .collect(),
            closed: false,
        };
        p.set_edge_hidden(1, true);
        assert!(needs_plan_on(std::slice::from_ref(&p), &s));
        s.opts.arrow_start = Some(Arrow::new(ArrowShape::Triangle));
        s.opts.arrow_end = Some(Arrow::new(ArrowShape::Triangle));
        let plan_of = |p: &SubPath| plan(std::slice::from_ref(p), &s);
        let pl = plan_of(&p);
        let Body::Plain(runs) = &pl.body else {
            panic!()
        };
        assert_eq!(runs.len(), 2, "the hidden middle segment splits the line");
        assert!(runs[0].nodes[1].x <= 100.0 && runs[1].nodes[0].x >= 200.0);
        // Both ends still show their line, so both heads stay; the start is cut back.
        assert!(pl.arrows.len() >= 2);
        assert!(runs[0].nodes[0].x > 0.0, "cut back for the start arrow");
        // Hide the last segment: its head goes, the start head stays.
        p.set_edge_hidden(2, true);
        let one = plan_of(&p).arrows.len();
        assert!(one >= 1 && one < pl.arrows.len());
        p.set_edge_hidden(0, true);
        let pl = plan_of(&p);
        assert!(pl.arrows.is_empty(), "no line at either end: no heads");
        let Body::Plain(runs) = &pl.body else {
            panic!()
        };
        assert!(runs.is_empty());
    }

    #[test]
    fn closed_and_short_paths_get_no_arrows_or_cuts() {
        let mut s = stroke(4.0);
        s.opts.arrow_end = Some(Arrow::new(ArrowShape::Triangle));
        let closed = SubPath {
            nodes: vec![
                Node::corner(0.0, 0.0),
                Node::corner(10.0, 0.0),
                Node::corner(10.0, 10.0),
            ],
            closed: true,
        };
        assert!(plan(&[closed], &s).arrows.is_empty());
        // A path shorter than the head is not cut away entirely.
        let p = plan(&[line(0.0, 0.0, 6.0, 0.0)], &s);
        let Body::Plain(paths) = &p.body else {
            panic!()
        };
        assert!(paths[0].nodes.len() >= 2);
        assert!(paths[0].nodes.last().unwrap().x >= 0.5);
    }

    #[test]
    fn cutting_a_curve_keeps_it_on_the_same_curve() {
        let a = Node {
            x: 0.0,
            y: 0.0,
            h_in: None,
            h_out: Some((0.0, 60.0)),
            hide_edge: false,
        };
        let b = Node {
            x: 100.0,
            y: 0.0,
            h_in: Some((100.0, 60.0)),
            h_out: None,
            hide_edge: false,
        };
        let mut nodes = vec![a, b];
        let before = seg_len(&a, &b);
        trim_end(&mut nodes, 20.0);
        let after = seg_len(&nodes[0], &nodes[1]);
        assert!((before - after - 20.0).abs() < 0.5, "{before} {after}");
        // The new end is a point of the original curve.
        let c = seg_ctrl(&a, &b);
        let e = (nodes[1].x, nodes[1].y);
        let near = (0..=400)
            .map(|i| dist(cubic_at(c, i as f32 / 400.0), e))
            .fold(f32::MAX, f32::min);
        assert!(near < 0.3, "{near}");
    }

    #[test]
    fn width_profiles_interpolate_and_hostile_ones_are_repaired() {
        let p = WidthProfile::preset(ProfilePreset::TaperBoth);
        assert_eq!(p.factor(0.0), 0.0);
        assert_eq!(p.factor(0.5), 1.0);
        assert_eq!(p.factor(1.0), 0.0);
        assert!(p.factor(0.25) > 0.3 && p.factor(0.25) < 0.7);
        let mut bad = WidthProfile {
            points: vec![
                (f32::NAN, 1.0),
                (2.0, 99.0),
                (-1.0, -5.0),
                (0.5, f32::INFINITY),
            ],
        };
        assert!(bad.sanitize());
        assert!(
            bad.points
                .iter()
                .all(|p| (0.0..=1.0).contains(&p.0) && (0.0..=4.0).contains(&p.1))
        );
        assert!(bad.points.windows(2).all(|w| w[0].0 <= w[1].0));
        let mut one = WidthProfile {
            points: vec![(0.5, 1.0)],
        };
        assert!(!one.sanitize());
        let mut many = WidthProfile {
            points: (0..100).map(|i| (i as f32 / 100.0, 1.0)).collect(),
        };
        many.sanitize();
        assert_eq!(many.points.len(), MAX_PROFILE_POINTS);
        let mut opts = StrokeOpts {
            profile: Some(WidthProfile { points: vec![] }),
            arrow_end: Some(Arrow {
                shape: ArrowShape::Bar,
                scale: f32::NAN,
                place: ArrowPlace::Tip,
            }),
            ..StrokeOpts::default()
        };
        opts.sanitize();
        assert!(opts.profile.is_none());
        assert_eq!(opts.arrow_end.unwrap().scale, 1.0);
    }

    #[test]
    fn a_profile_makes_a_thin_end_and_a_thick_middle() {
        let mut s = stroke(10.0);
        s.opts.profile = Some(WidthProfile::preset(ProfilePreset::TaperBoth));
        let p = plan(&[line(0.0, 0.0, 200.0, 0.0)], &s);
        let Body::Polygons(polys) = &p.body else {
            panic!("polygons")
        };
        let height_at = |x: f32| -> f32 {
            let mut lo = f32::MAX;
            let mut hi = f32::MIN;
            for poly in polys {
                for q in poly {
                    if (q.0 - x).abs() < 3.0 {
                        lo = lo.min(q.1);
                        hi = hi.max(q.1);
                    }
                }
            }
            hi - lo
        };
        assert!(height_at(100.0) > 8.0);
        assert!(height_at(8.0) < height_at(100.0) * 0.6);
        assert!(!polys.is_empty());
    }

    #[test]
    fn new_presets_editing_helpers_and_closed_wrapping() {
        for preset in ProfilePreset::ALL {
            let p = WidthProfile::preset(preset);
            let mut q = p.clone();
            assert!(q.sanitize());
            assert_eq!(p, q, "{preset:?} is already clean");
            assert_eq!(ProfilePreset::from_id(preset.id()), Some(preset));
        }
        let wave = WidthProfile::preset(ProfilePreset::Wave);
        assert!(wave.factor(0.25) > 1.3 && wave.factor(0.5) < 0.5);
        // Smooth interpolation never leaves the range of its points.
        let pressure = WidthProfile::preset(ProfilePreset::Pressure);
        assert!((0..=200).all(|k| (0.1..=1.5).contains(&pressure.factor(k as f32 / 200.0))));
        let start = WidthProfile::preset(ProfilePreset::TaperStart);
        let rev = start.reversed();
        assert_eq!(rev.factor(0.0), start.factor(1.0));
        assert_eq!(rev.factor(1.0), start.factor(0.0));
        let m = start.mirrored();
        assert!((m.factor(0.2) - m.factor(0.8)).abs() < 1e-4);
        // Insert keeps order and the curve; remove keeps two.
        let mut p = WidthProfile::preset(ProfilePreset::TaperBoth);
        let want = p.factor(0.25);
        let at = p.insert(0.25).unwrap();
        assert_eq!(at, 1);
        assert!((p.points[1].1 - want).abs() < 1e-5);
        assert!(p.remove(1));
        assert!(p.remove(0));
        assert!(!p.remove(0), "two points stay");
        let mut full = WidthProfile {
            points: (0..MAX_PROFILE_POINTS)
                .map(|i| (i as f32 / 20.0, 1.0))
                .collect(),
        };
        assert!(full.insert(0.9).is_none());
        // A closed loop has the same width at both ends of the parameter.
        let q = WidthProfile::preset(ProfilePreset::TaperStart);
        assert!((q.factor_closed(0.0) - q.factor_closed(1.0)).abs() < 1e-6);
    }

    #[test]
    fn a_closed_path_follows_the_profile_without_a_seam() {
        let square = SubPath {
            nodes: vec![
                Node::corner(0.0, 0.0),
                Node::corner(200.0, 0.0),
                Node::corner(200.0, 200.0),
                Node::corner(0.0, 200.0),
            ],
            closed: true,
        };
        let mut s = stroke(20.0);
        s.opts.profile = Some(WidthProfile::preset(ProfilePreset::Bulge));
        let p = plan(&[square], &s);
        let Body::Polygons(polys) = &p.body else {
            panic!("polygons")
        };
        assert!(!polys.is_empty());
        let thick = |x_lo: f32, x_hi: f32, y_lo: f32, y_hi: f32, horizontal: bool| -> f32 {
            let mut lo = f32::MAX;
            let mut hi = f32::MIN;
            for q in polys.iter().flatten() {
                if q.0 >= x_lo && q.0 <= x_hi && q.1 >= y_lo && q.1 <= y_hi {
                    let v = if horizontal { q.1 } else { q.0 };
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            hi - lo
        };
        // Bulge: thin at t = 0 (the top-left corner), thickest at t = 0.5 (bottom-right).
        let top = thick(90.0, 110.0, -30.0, 30.0, true);
        let bottom = thick(90.0, 110.0, 170.0, 230.0, true);
        let right = thick(170.0, 230.0, 90.0, 110.0, false);
        assert!(top > 1.0);
        assert!(bottom > top * 1.5, "{bottom} {top}");
        assert!(right > top);
        // No gap at the seam: the first corner is covered.
        assert!(polys.iter().flatten().any(|q| q.0 < 3.0 && q.1 < 3.0));
    }

    #[test]
    fn a_profile_wins_over_a_brush() {
        let mut s = stroke(10.0);
        s.brush = Some(crate::PathBrush::stamp(crate::StampShape::Star));
        s.opts.profile = Some(WidthProfile::preset(ProfilePreset::Wave));
        let with_both = plan(&[line(0.0, 0.0, 200.0, 0.0)], &s);
        s.brush = None;
        let profile_only = plan(&[line(0.0, 0.0, 200.0, 0.0)], &s);
        let (Body::Polygons(a), Body::Polygons(b)) = (&with_both.body, &profile_only.body) else {
            panic!("polygons")
        };
        assert_eq!(a, b);
        // The picture makes room for the thickest part.
        s.opts.profile = Some(WidthProfile {
            points: vec![(0.0, 4.0), (1.0, 4.0)],
        });
        assert!(reach(&s) >= 20.0);
    }
}
