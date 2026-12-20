//! What a vector layer holds: paths made of Bezier nodes, a fill and a stroke. The layer itself
//! is an ordinary pixel layer whose pixels are the rendered shape (by `nvp-vector`), so it
//! composites, masks and exports like any other; this record keeps the shape editable and
//! sharp at any size.

use crate::Transform;

/// A point of a path with its two optional Bezier handles. Handles are absolute positions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    pub x: f32,
    pub y: f32,
    /// Control point of the curve arriving at this node.
    pub h_in: Option<(f32, f32)>,
    /// Control point of the curve leaving this node.
    pub h_out: Option<(f32, f32)>,
    /// The stroke of the segment that leaves this node (to the next node, or from the last node
    /// back to the first of a closed path) is not drawn. The fill and the outline used for
    /// editing are unchanged ("hide edge"). Meaningless, and cleared by `sanitize`, on the last
    /// node of an open path.
    pub hide_edge: bool,
}

impl Node {
    pub fn corner(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            h_in: None,
            h_out: None,
            hide_edge: false,
        }
    }

    /// A node with mirrored handles `(dx, dy)` away from it (out) and the opposite way (in).
    pub fn smooth(x: f32, y: f32, dx: f32, dy: f32) -> Self {
        Self {
            x,
            y,
            h_in: Some((x - dx, y - dy)),
            h_out: Some((x + dx, y + dy)),
            hide_edge: false,
        }
    }

    fn map(self, f: impl Fn((f32, f32)) -> (f32, f32)) -> Self {
        let (x, y) = f((self.x, self.y));
        Self {
            x,
            y,
            h_in: self.h_in.map(&f),
            h_out: self.h_out.map(&f),
            hide_edge: self.hide_edge,
        }
    }
}

/// The nodes of an open path in the other direction: handles swap sides and every hidden edge
/// moves to the node it now leaves from, so the same segments stay hidden.
pub fn reverse_nodes(nodes: &[Node]) -> Vec<Node> {
    let n = nodes.len();
    (0..n)
        .map(|j| {
            let o = nodes[n - 1 - j];
            Node {
                h_in: o.h_out,
                h_out: o.h_in,
                // New segment j runs between old nodes n-1-j and n-2-j: old segment n-2-j.
                hide_edge: j + 1 < n && nodes[n - 2 - j].hide_edge,
                ..o
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubPath {
    pub nodes: Vec<Node>,
    pub closed: bool,
}

impl SubPath {
    /// How many segments the path has (a closed path has one from the last node to the first).
    pub fn segment_count(&self) -> usize {
        let n = self.nodes.len();
        if n < 2 {
            0
        } else if self.closed {
            n
        } else {
            n - 1
        }
    }

    /// Is the stroke of segment `seg` (from node `seg` to the next) hidden?
    pub fn edge_hidden(&self, seg: usize) -> bool {
        seg < self.segment_count() && self.nodes[seg].hide_edge
    }

    /// Hides or shows the stroke of segment `seg`. Returns whether the segment exists.
    pub fn set_edge_hidden(&mut self, seg: usize, hidden: bool) -> bool {
        if seg >= self.segment_count() {
            return false;
        }
        self.nodes[seg].hide_edge = hidden;
        true
    }

    /// The segment between the neighbouring nodes `a` and `b` (in either order), if they are
    /// neighbours along the path.
    pub fn segment_between(&self, a: usize, b: usize) -> Option<usize> {
        let n = self.nodes.len();
        if a >= n || b >= n || a == b {
            return None;
        }
        let count = self.segment_count();
        (0..count).find(|&s| {
            let e = (s + 1) % n;
            (s == a && e == b) || (s == b && e == a)
        })
    }

    pub fn has_hidden_edges(&self) -> bool {
        (0..self.segment_count()).any(|s| self.nodes[s].hide_edge)
    }

    /// The parts of the path whose stroke is drawn, as open paths (a closed path without hidden
    /// edges is returned as it is). A new end gets the stroke's own cap when it is drawn.
    pub fn visible_runs(&self) -> Vec<SubPath> {
        if !self.has_hidden_edges() {
            return vec![self.clone()];
        }
        let n = self.nodes.len();
        let count = self.segment_count();
        // A closed path starts right after a hidden segment so no run is split at node 0.
        let start = if self.closed {
            (0..count)
                .find(|&s| self.nodes[s].hide_edge)
                .map_or(0, |s| (s + 1) % n)
        } else {
            0
        };
        let mut runs = Vec::new();
        let mut cur: Vec<Node> = Vec::new();
        for k in 0..count {
            let s = (start + k) % n;
            let (a, b) = (self.nodes[s], self.nodes[(s + 1) % n]);
            if a.hide_edge {
                if cur.len() >= 2 {
                    runs.push(std::mem::take(&mut cur));
                }
                cur.clear();
                continue;
            }
            if cur.is_empty() {
                cur.push(a);
            }
            cur.push(b);
        }
        if cur.len() >= 2 {
            runs.push(cur);
        }
        runs.into_iter()
            .map(|mut nodes| {
                for node in &mut nodes {
                    node.hide_edge = false;
                }
                SubPath {
                    nodes,
                    closed: false,
                }
            })
            .collect()
    }
}

/// Does any path have a segment whose stroke is hidden?
pub fn has_hidden_edges(paths: &[SubPath]) -> bool {
    paths.iter().any(SubPath::has_hidden_edges)
}

/// The parts of `paths` whose stroke is drawn ([`SubPath::visible_runs`] of each); the paths
/// themselves when nothing is hidden.
pub fn edge_runs(paths: &[SubPath]) -> Vec<SubPath> {
    if !has_hidden_edges(paths) {
        return paths.to_vec();
    }
    paths.iter().flat_map(SubPath::visible_runs).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// What a gradient does beyond its ends (SVG `spreadMethod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Spread {
    /// The end colours go on for ever.
    #[default]
    Pad,
    /// The gradient runs back and forth.
    Reflect,
    /// The gradient starts over.
    Repeat,
}

impl Spread {
    /// The word used in SVG and in `.nvp` files (`pad`, `reflect`, `repeat`).
    pub fn word(self) -> &'static str {
        match self {
            Spread::Pad => "pad",
            Spread::Reflect => "reflect",
            Spread::Repeat => "repeat",
        }
    }

    pub fn from_word(w: &str) -> Spread {
        match w {
            "reflect" => Spread::Reflect,
            "repeat" => Spread::Repeat,
            _ => Spread::Pad,
        }
    }

    /// Where the colour at gradient position `t` (any real number) comes from, 0..=1.
    pub fn fold(self, t: f32) -> f32 {
        match self {
            Spread::Pad => t.clamp(0.0, 1.0),
            Spread::Repeat => t - t.floor(),
            Spread::Reflect => {
                let m = t.rem_euclid(2.0);
                if m > 1.0 { 2.0 - m } else { m }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    /// 0..=1 along the gradient.
    pub pos: f32,
    pub color: [u8; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid([u8; 4]),
    Linear {
        from: (f32, f32),
        to: (f32, f32),
        stops: Vec<GradientStop>,
        /// Beyond the end points (imported drawings; `Pad` for everything made in the program).
        spread: Spread,
    },
    Radial {
        center: (f32, f32),
        radius: f32,
        stops: Vec<GradientStop>,
        /// Beyond the circle.
        spread: Spread,
        /// `None` for a plain circle; set when the gradient is stretched, skewed or has a focus
        /// (imported drawings). `center` and `radius` then only serve the on-canvas handles.
        warp: Option<RadialWarp>,
    },
    /// A repeating pattern: a built-in one between two colours or a picture from the pattern
    /// library (the same sources as fill layers).
    Pattern(PatternPaint),
}

/// A pattern used as the paint of a shape's fill or stroke. The pattern lives in shape space:
/// it is rotated by `angle` about the shape-space origin and moved by `offset`, so it stays put
/// when the shape's path changes and moves with the shape when the shape is moved.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternPaint {
    pub source: crate::fill::PatternSource,
    /// A built-in pattern: the length of one repeat (2..=1000 shape units). A picture: the
    /// factor it is enlarged by (0.05..=16).
    pub scale: f32,
    /// Degrees.
    pub angle: f32,
    pub offset: (f32, f32),
    /// 0..=1, multiplies the pattern's own alpha (the Appearance opacity is folded in here).
    pub alpha: f32,
}

impl PatternPaint {
    pub fn builtin(kind: u32, a: [f32; 3], b: [f32; 3], scale: f32) -> Self {
        Self {
            source: crate::fill::PatternSource::Builtin { kind, a, b },
            scale,
            angle: 0.0,
            offset: (0.0, 0.0),
            alpha: 1.0,
        }
    }

    pub fn image(image: crate::fill::PatternImage, scale: f32) -> Self {
        Self {
            source: crate::fill::PatternSource::Image(image),
            scale,
            angle: 0.0,
            offset: (0.0, 0.0),
            alpha: 1.0,
        }
    }

    /// Brings every number into range; a damaged picture becomes a plain checker.
    pub fn sanitize(&mut self) {
        use crate::fill::{PatternImage, PatternSource};
        let colour = |c: [f32; 3], d: [f32; 3]| {
            std::array::from_fn(|i| {
                if c[i].is_finite() {
                    c[i].clamp(0.0, 1.0)
                } else {
                    d[i]
                }
            })
        };
        self.source = match std::mem::replace(
            &mut self.source,
            PatternSource::Builtin {
                kind: 0,
                a: [0.0; 3],
                b: [1.0; 3],
            },
        ) {
            PatternSource::Builtin { kind, a, b } => PatternSource::Builtin {
                kind: kind.min(3),
                a: colour(a, [0.0; 3]),
                b: colour(b, [1.0; 3]),
            },
            PatternSource::Image(img) => {
                match PatternImage::new(
                    img.name.clone(),
                    img.width,
                    img.height,
                    (*img.rgba).clone(),
                ) {
                    Some(ok) => PatternSource::Image(ok),
                    None => PatternSource::Builtin {
                        kind: 1,
                        a: [0.8; 3],
                        b: [1.0; 3],
                    },
                }
            }
        };
        self.scale = match self.source {
            PatternSource::Builtin { .. } => tame(self.scale, 2.0, 1000.0, 16.0),
            PatternSource::Image(_) => tame(self.scale, 0.05, 16.0, 1.0),
        };
        self.angle = tame(self.angle, -360.0, 360.0, 0.0);
        self.offset = (
            tame(self.offset.0, -COORD, COORD, 0.0),
            tame(self.offset.1, -COORD, COORD, 0.0),
        );
        self.alpha = tame(self.alpha, 0.0, 1.0, 1.0);
    }
}

/// A radial gradient that is not a plain circle, as an SVG describes it: a circle and a focus in
/// the gradient's own space, and the matrix that places that space in the shape's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialWarp {
    /// Gradient space -> shape space, as `Transform::params`.
    pub matrix: [f32; 6],
    pub center: (f32, f32),
    pub focus: (f32, f32),
    pub radius: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrokeStyle {
    pub paint: Paint,
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f32,
    /// Alternating dash and gap lengths; empty = a solid line.
    pub dash: Vec<f32>,
    /// A path brush (tapered or stamped stroke) instead of an even line. The cap decides whether
    /// a tapered stroke has round ends; dashes and joins do not apply to a brush.
    pub brush: Option<crate::pathbrush::PathBrush>,
    /// Alignment, arrowheads and a width profile (all off by default).
    pub opts: crate::strokeopts::StrokeOpts,
}

impl StrokeStyle {
    pub fn solid(color: [u8; 4], width: f32) -> Self {
        Self {
            paint: Paint::Solid(color),
            width,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 4.0,
            dash: Vec::new(),
            brush: None,
            opts: crate::strokeopts::StrokeOpts::default(),
        }
    }
}

/// What one extra appearance entry draws.
#[derive(Clone, Debug, PartialEq)]
pub enum ExtraKind {
    Fill(Paint),
    /// A whole stroke (width, caps, dashes, alignment, arrowheads ...), drawn with the shape's
    /// paths.
    Stroke(StrokeStyle),
}

/// One more fill or stroke of a shape (the Appearance panel). The shape's own `fill` and `stroke`
/// are always drawn first (fill, then stroke); the extras follow in list order, the last one on
/// top. A shape without extras is exactly the old single fill and stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct Extra {
    pub kind: ExtraKind,
    /// 0..=1, multiplies the alpha of the paint.
    pub opacity: f32,
    pub visible: bool,
}

impl Extra {
    pub fn fill(paint: Paint) -> Self {
        Self {
            kind: ExtraKind::Fill(paint),
            opacity: 1.0,
            visible: true,
        }
    }

    pub fn stroke(style: StrokeStyle) -> Self {
        Self {
            kind: ExtraKind::Stroke(style),
            opacity: 1.0,
            visible: true,
        }
    }

    /// The paint with the entry's opacity folded into its alpha.
    pub fn faded(paint: &Paint, opacity: f32) -> Paint {
        let f = |c: [u8; 4]| [c[0], c[1], c[2], (f32::from(c[3]) * opacity).round() as u8];
        let stops = |s: &[GradientStop]| {
            s.iter()
                .map(|g| GradientStop {
                    pos: g.pos,
                    color: f(g.color),
                })
                .collect()
        };
        match paint {
            Paint::Pattern(p) => Paint::Pattern(PatternPaint {
                alpha: p.alpha * opacity,
                ..p.clone()
            }),
            Paint::Solid(c) => Paint::Solid(f(*c)),
            Paint::Linear {
                from,
                to,
                stops: s,
                spread,
            } => Paint::Linear {
                from: *from,
                to: *to,
                stops: stops(s),
                spread: *spread,
            },
            Paint::Radial {
                center,
                radius,
                stops: s,
                spread,
                warp,
            } => Paint::Radial {
                center: *center,
                radius: *radius,
                stops: stops(s),
                spread: *spread,
                warp: *warp,
            },
        }
    }
}

/// The most extra fills and strokes one shape may have.
pub const MAX_EXTRAS: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub struct VectorData {
    pub paths: Vec<SubPath>,
    pub fill: Option<Paint>,
    pub stroke: Option<StrokeStyle>,
    pub fill_rule: FillRule,
    /// Which point of the shape's coordinates is the top-left pixel of the layer's picture. The
    /// paths are in "shape space"; the layer's transform places the picture on the canvas.
    pub origin: (i32, i32),
    /// More fills and strokes drawn over `fill` and `stroke` (empty = none).
    pub extras: Vec<Extra>,
    /// The global colour (see `colourbook`) the fill was taken from. The colour itself stays in
    /// `fill`, so renderers and old programs need nothing; the link only matters when the global
    /// colour is edited, and only while the fill still has that colour's old value.
    pub global_fill: Option<u32>,
    /// The same for the stroke's colour.
    pub global_stroke: Option<u32>,
    /// Print the shape's inks over what is below instead of knocking them out (PDF overprint,
    /// `/OP /op` with overprint mode 1). Only a printed CMYK or spot-colour PDF shows it; the
    /// program draws the shape as usual.
    pub overprint: bool,
    /// Copies of the paths, each moved, turned and scaled a step further than the one before
    /// (see `Repeater`); drawn with the same fill and stroke. `None` = just the shape.
    pub repeater: Option<Repeater>,
}

/// Repeats a shape's paths: copy k (0 = the shape itself) is the shape with the step transform
/// applied k times. The step turns by `rotation` degrees and scales by `scale` about the middle
/// of the shape's paths, then moves by `offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repeater {
    /// How many copies, the shape itself included (1..=`MAX_REPEAT`).
    pub copies: f32,
    pub offset: (f32, f32),
    pub rotation: f32,
    pub scale: f32,
}

/// Most copies a repeater makes.
pub const MAX_REPEAT: f32 = 500.0;

impl Default for Repeater {
    fn default() -> Self {
        Repeater {
            copies: 3.0,
            offset: (100.0, 0.0),
            rotation: 0.0,
            scale: 1.0,
        }
    }
}

impl Repeater {
    pub fn cleaned(self) -> Repeater {
        Repeater {
            copies: tame(self.copies, 1.0, MAX_REPEAT, 1.0),
            offset: (
                tame(self.offset.0, -COORD, COORD, 0.0),
                tame(self.offset.1, -COORD, COORD, 0.0),
            ),
            rotation: tame(self.rotation, -36_000.0, 36_000.0, 0.0),
            scale: tame(self.scale, 0.01, 10.0, 1.0),
        }
    }

    /// Whole copies made (the number may be animated, so it is rounded).
    pub fn count(&self) -> usize {
        self.copies.round().clamp(1.0, MAX_REPEAT) as usize
    }
}

pub const MAX_SUBPATHS: usize = 4096;
pub const MAX_NODES: usize = 20_000;
const COORD: f32 = 1.0e6;
const MAX_STOPS: usize = 16;
const MAX_DASH: usize = 16;

impl Default for VectorData {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            fill: Some(Paint::Solid([0, 0, 0, 255])),
            stroke: None,
            fill_rule: FillRule::NonZero,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }
    }
}

fn tame(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn tame_point(p: (f32, f32)) -> (f32, f32) {
    (tame(p.0, -COORD, COORD, 0.0), tame(p.1, -COORD, COORD, 0.0))
}

fn tame_stops(stops: &mut Vec<GradientStop>) {
    stops.truncate(MAX_STOPS);
    for s in stops.iter_mut() {
        s.pos = tame(s.pos, 0.0, 1.0, 0.0);
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if stops.len() < 2 {
        *stops = vec![
            GradientStop {
                pos: 0.0,
                color: [0, 0, 0, 255],
            },
            GradientStop {
                pos: 1.0,
                color: [255, 255, 255, 255],
            },
        ];
    }
}

fn tame_paint(p: &mut Paint) {
    match p {
        Paint::Solid(_) => {}
        Paint::Pattern(pp) => pp.sanitize(),
        Paint::Linear {
            from, to, stops, ..
        } => {
            *from = tame_point(*from);
            *to = tame_point(*to);
            tame_stops(stops);
        }
        Paint::Radial {
            center,
            radius,
            stops,
            warp,
            ..
        } => {
            *center = tame_point(*center);
            *radius = tame(*radius, 0.01, COORD, 1.0);
            tame_stops(stops);
            if let Some(w) = warp {
                w.center = tame_point(w.center);
                w.focus = tame_point(w.focus);
                w.radius = tame(w.radius, 0.01, COORD, 1.0);
                // A matrix that cannot be inverted or holds nonsense: fall back to the circle.
                let ok = w.matrix.iter().all(|v| v.is_finite() && v.abs() < COORD)
                    && Transform::from_params(&w.matrix).is_some_and(|t| t.inverse().is_some());
                if !ok {
                    *warp = None;
                }
            }
        }
    }
}

fn tame_stroke(s: &mut StrokeStyle) {
    tame_paint(&mut s.paint);
    s.width = tame(s.width, 0.0, 2000.0, 1.0);
    s.miter_limit = tame(s.miter_limit, 1.0, 100.0, 4.0);
    s.dash.truncate(MAX_DASH);
    for d in &mut s.dash {
        *d = tame(*d, 0.0, COORD, 1.0);
    }
    // A dash pattern of only zeros would never end; treat it as a solid line.
    if s.dash.iter().all(|d| *d <= 0.0) {
        s.dash.clear();
    }
    if let Some(b) = &mut s.brush {
        b.sanitize();
    }
    s.opts.sanitize();
}

impl VectorData {
    /// Brings every value into range and the sizes under their limits, so a file or an edit can
    /// never give the renderer something it cannot handle.
    pub fn sanitize(&mut self) {
        self.paths.truncate(MAX_SUBPATHS);
        let mut budget = MAX_NODES;
        for path in &mut self.paths {
            path.nodes.truncate(budget);
            budget -= path.nodes.len();
            for n in &mut path.nodes {
                let (x, y) = tame_point((n.x, n.y));
                n.x = x;
                n.y = y;
                n.h_in = n.h_in.map(tame_point);
                n.h_out = n.h_out.map(tame_point);
            }
            // The last node of an open path leaves along no segment.
            if !path.closed
                && let Some(last) = path.nodes.last_mut()
            {
                last.hide_edge = false;
            }
        }
        self.paths.retain(|p| !p.nodes.is_empty());
        if let Some(f) = &mut self.fill {
            tame_paint(f);
        }
        if let Some(s) = &mut self.stroke {
            tame_stroke(s);
        }
        self.extras.truncate(MAX_EXTRAS);
        for e in &mut self.extras {
            e.opacity = tame(e.opacity, 0.0, 1.0, 1.0);
            match &mut e.kind {
                ExtraKind::Fill(p) => tame_paint(p),
                ExtraKind::Stroke(s) => tame_stroke(s),
            }
        }
        self.origin = (
            self.origin.0.clamp(-1_000_000, 1_000_000),
            self.origin.1.clamp(-1_000_000, 1_000_000),
        );
        self.repeater = self.repeater.map(Repeater::cleaned);
    }

    /// The paths the shape draws: its own, and the repeater's copies after them (capped so the
    /// node limit holds).
    pub fn shown_paths(&self) -> std::borrow::Cow<'_, [SubPath]> {
        let Some(r) = self.repeater else {
            return std::borrow::Cow::Borrowed(&self.paths);
        };
        let n = r.count();
        if n <= 1 || self.paths.is_empty() {
            return std::borrow::Cow::Borrowed(&self.paths);
        }
        let nodes = self.node_count().max(1);
        let n = n.min((MAX_NODES * 4 / nodes).max(1));
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &self.paths {
            for q in &p.nodes {
                x0 = x0.min(q.x);
                y0 = y0.min(q.y);
                x1 = x1.max(q.x);
                y1 = y1.max(q.y);
            }
        }
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let step = Transform::scale_about(r.scale, r.scale, (cx, cy))
            .then(Transform::rotate_about(r.rotation, (cx, cy)))
            .then(Transform::translate(r.offset.0, r.offset.1));
        let mut out = Vec::with_capacity(self.paths.len() * n);
        out.extend(self.paths.iter().cloned());
        let mut t = Transform::IDENTITY;
        for _ in 1..n {
            t = t.then(step);
            out.extend(self.paths.iter().map(|p| SubPath {
                nodes: p.nodes.iter().map(|q| q.map(|v| t.apply(v))).collect(),
                closed: p.closed,
            }));
        }
        std::borrow::Cow::Owned(out)
    }

    /// The shape with the repeater's copies made into plain paths (what renderers draw).
    pub fn expanded(&self) -> std::borrow::Cow<'_, VectorData> {
        if self.repeater.is_none_or(|r| r.count() <= 1) {
            return std::borrow::Cow::Borrowed(self);
        }
        let paths = self.shown_paths().into_owned();
        std::borrow::Cow::Owned(VectorData {
            paths,
            repeater: None,
            ..self.clone()
        })
    }

    pub fn node_count(&self) -> usize {
        self.paths.iter().map(|p| p.nodes.len()).sum()
    }

    /// The same shape moved, scaled or rotated by `t` in shape space. Stroke width and dashes
    /// scale with the average stretch of the transform.
    pub fn transformed(&self, t: Transform) -> VectorData {
        let f = |p: (f32, f32)| t.apply(p);
        let stretch = t.determinant().abs().sqrt();
        let turn = t.rotation_degrees();
        let map_paint = |p: &Paint| match p {
            Paint::Solid(c) => Paint::Solid(*c),
            Paint::Pattern(pp) => Paint::Pattern(PatternPaint {
                scale: pp.scale * stretch,
                angle: pp.angle + turn,
                offset: f(pp.offset),
                ..pp.clone()
            }),
            Paint::Linear {
                from,
                to,
                stops,
                spread,
            } => Paint::Linear {
                from: f(*from),
                to: f(*to),
                stops: stops.clone(),
                spread: *spread,
            },
            Paint::Radial {
                center,
                radius,
                stops,
                spread,
                warp,
            } => Paint::Radial {
                center: f(*center),
                radius: radius * stretch,
                stops: stops.clone(),
                spread: *spread,
                warp: warp.and_then(|w| {
                    let m = Transform::from_params(&w.matrix)?.then(t);
                    Some(RadialWarp {
                        matrix: m.params(),
                        ..w
                    })
                }),
            },
        };
        let map_stroke = |s: &StrokeStyle| StrokeStyle {
            paint: map_paint(&s.paint),
            width: s.width * stretch,
            dash: s.dash.iter().map(|d| d * stretch).collect(),
            opts: crate::strokeopts::StrokeOpts {
                dash_offset: s.opts.dash_offset * stretch,
                ..s.opts.clone()
            },
            ..s.clone()
        };
        VectorData {
            paths: self
                .paths
                .iter()
                .map(|p| SubPath {
                    nodes: p.nodes.iter().map(|n| n.map(f)).collect(),
                    closed: p.closed,
                })
                .collect(),
            fill: self.fill.as_ref().map(map_paint),
            stroke: self.stroke.as_ref().map(map_stroke),
            fill_rule: self.fill_rule,
            origin: self.origin,
            global_fill: self.global_fill,
            global_stroke: self.global_stroke,
            overprint: self.overprint,
            repeater: self.repeater.map(|r| {
                let (ox, oy) = (r.offset.0, r.offset.1);
                let o0 = t.apply((0.0, 0.0));
                let o1 = t.apply((ox, oy));
                Repeater {
                    offset: (o1.0 - o0.0, o1.1 - o0.1),
                    ..r
                }
            }),
            extras: self
                .extras
                .iter()
                .map(|e| Extra {
                    kind: match &e.kind {
                        ExtraKind::Fill(p) => ExtraKind::Fill(map_paint(p)),
                        ExtraKind::Stroke(s) => ExtraKind::Stroke(map_stroke(s)),
                    },
                    ..e.clone()
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> VectorData {
        VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(0.0, 0.0),
                    Node::corner(10.0, 0.0),
                    Node::corner(10.0, 10.0),
                    Node::smooth(0.0, 10.0, 2.0, 0.0),
                ],
                closed: true,
            }],
            stroke: Some(StrokeStyle {
                dash: vec![4.0, 2.0],
                ..StrokeStyle::solid([1, 2, 3, 255], 2.0)
            }),
            ..VectorData::default()
        }
    }

    /// The (start x, end x / y) of each run, for comparing runs briefly.
    /// Start point, end point and node count of a run.
    type RunEnds = ((f32, f32), (f32, f32), usize);

    fn ends(runs: &[SubPath]) -> Vec<RunEnds> {
        runs.iter()
            .map(|r| {
                let (a, b) = (r.nodes[0], r.nodes[r.nodes.len() - 1]);
                ((a.x, a.y), (b.x, b.y), r.nodes.len())
            })
            .collect()
    }

    #[test]
    fn a_closed_path_with_a_hidden_edge_is_stroked_as_one_open_run_round_the_gap() {
        let mut d = square();
        assert!(!has_hidden_edges(&d.paths));
        assert_eq!(
            edge_runs(&d.paths),
            d.paths,
            "nothing hidden: the paths themselves"
        );
        // Hide the top edge (node 0 -> node 1).
        assert!(d.paths[0].set_edge_hidden(0, true));
        assert!(d.paths[0].edge_hidden(0) && !d.paths[0].edge_hidden(1));
        let runs = edge_runs(&d.paths);
        assert_eq!(runs.len(), 1);
        assert!(!runs[0].closed);
        // From node 1 round past node 3 back to node 0: four nodes, three segments.
        assert_eq!(ends(&runs), vec![((10.0, 0.0), (0.0, 0.0), 4)]);
        assert!(runs[0].nodes.iter().all(|n| !n.hide_edge));
        // The closing segment (3 -> 0) hidden too: one run 1 -> 2 -> 3.
        d.paths[0].set_edge_hidden(3, true);
        assert_eq!(
            ends(&edge_runs(&d.paths)),
            vec![((10.0, 0.0), (0.0, 10.0), 3)]
        );
        // Two edges apart: two runs.
        d.paths[0].set_edge_hidden(3, false);
        d.paths[0].set_edge_hidden(2, true);
        assert_eq!(
            ends(&edge_runs(&d.paths)),
            vec![((10.0, 0.0), (10.0, 10.0), 2), ((0.0, 10.0), (0.0, 0.0), 2)]
        );
        // Everything hidden: nothing to stroke; the curve handles survive in the runs.
        for s in 0..4 {
            d.paths[0].set_edge_hidden(s, true);
        }
        assert!(edge_runs(&d.paths).is_empty());
        d.paths[0].set_edge_hidden(2, false);
        let r = edge_runs(&d.paths);
        assert_eq!(r[0].nodes[1].h_in, d.paths[0].nodes[3].h_in);
        // A segment that does not exist cannot be hidden.
        assert!(!d.paths[0].set_edge_hidden(4, true));
    }

    #[test]
    fn an_open_path_splits_at_a_hidden_middle_edge_and_its_last_node_never_hides() {
        let mut p = SubPath {
            nodes: (0..4).map(|i| Node::corner(i as f32 * 10.0, 0.0)).collect(),
            closed: false,
        };
        assert_eq!(p.segment_count(), 3);
        assert!(
            !p.set_edge_hidden(3, true),
            "the last node leaves along nothing"
        );
        p.set_edge_hidden(1, true);
        assert_eq!(
            ends(&p.visible_runs()),
            vec![((0.0, 0.0), (10.0, 0.0), 2), ((20.0, 0.0), (30.0, 0.0), 2)]
        );
        assert_eq!(p.segment_between(2, 1), Some(1));
        assert_eq!(
            p.segment_between(0, 3),
            None,
            "the ends of an open path are no segment"
        );
        // A flag left on the last node (hostile data) is cleared and draws nothing.
        let mut d = VectorData {
            paths: vec![p.clone()],
            ..VectorData::default()
        };
        d.paths[0].nodes[3].hide_edge = true;
        assert_eq!(edge_runs(&d.paths).len(), 2);
        d.sanitize();
        assert!(!d.paths[0].nodes[3].hide_edge);
        assert!(
            d.paths[0].edge_hidden(1),
            "sanitize keeps real hidden edges"
        );
    }

    #[test]
    fn reversing_and_transforming_keep_the_same_segments_hidden() {
        let nodes: Vec<Node> = (0..4).map(|i| Node::corner(i as f32, 0.0)).collect();
        let mut nodes = nodes;
        nodes[0].hide_edge = true; // segment (0, 1)
        nodes[2].hide_edge = true; // segment (2, 3)
        let r = reverse_nodes(&nodes);
        // Reversed: x 3, 2, 1, 0; segment (3, 2) and (1, 0) hidden.
        let hidden: Vec<bool> = r.iter().map(|n| n.hide_edge).collect();
        assert_eq!(hidden, vec![true, false, true, false]);
        assert_eq!(
            reverse_nodes(&r),
            nodes,
            "reversing twice gives the path back"
        );
        let mut d = square();
        d.paths[0].set_edge_hidden(2, true);
        let t = d.transformed(Transform::translate(5.0, 1.0).then(Transform::scale_about(
            2.0,
            2.0,
            (0.0, 0.0),
        )));
        assert!(t.paths[0].edge_hidden(2) && !t.paths[0].edge_hidden(0));
    }

    #[test]
    fn extras_are_tamed_limited_and_follow_a_transform() {
        let mut d = square();
        for i in 0..MAX_EXTRAS + 4 {
            let mut e = if i % 2 == 0 {
                Extra::fill(Paint::Linear {
                    from: (f32::NAN, 0.0),
                    to: (1.0, 1.0),
                    stops: vec![],
                    spread: Default::default(),
                })
            } else {
                Extra::stroke(StrokeStyle {
                    width: -3.0,
                    dash: vec![0.0],
                    ..StrokeStyle::solid([1, 2, 3, 255], 2.0)
                })
            };
            e.opacity = if i % 3 == 0 { f32::NAN } else { 9.0 };
            d.extras.push(e);
        }
        d.sanitize();
        assert_eq!(d.extras.len(), MAX_EXTRAS);
        assert!(d.extras.iter().all(|e| (0.0..=1.0).contains(&e.opacity)));
        match &d.extras[0].kind {
            ExtraKind::Fill(Paint::Linear { from, stops, .. }) => {
                assert_eq!(*from, (0.0, 0.0));
                assert_eq!(stops.len(), 2);
            }
            other => panic!("{other:?}"),
        }
        match &d.extras[1].kind {
            ExtraKind::Stroke(s) => assert_eq!((s.width, s.dash.len()), (0.0, 0)),
            other => panic!("{other:?}"),
        }
        d.extras[1] = Extra::stroke(StrokeStyle::solid([1, 2, 3, 255], 3.0));
        let big = d.transformed(Transform::scale_about(2.0, 2.0, (0.0, 0.0)));
        match &big.extras[1].kind {
            ExtraKind::Stroke(b) => assert_eq!(b.width, 6.0),
            _ => panic!("strokes"),
        }
        assert_eq!(big.extras.len(), d.extras.len());
    }

    #[test]
    fn faded_paints_scale_alpha_only() {
        let p = Extra::faded(&Paint::Solid([10, 20, 30, 200]), 0.5);
        assert_eq!(p, Paint::Solid([10, 20, 30, 100]));
        assert_eq!(
            Extra::faded(&Paint::Solid([1, 2, 3, 255]), 1.0),
            Paint::Solid([1, 2, 3, 255])
        );
    }

    #[test]
    fn sanitize_tames_hostile_values_and_limits() {
        let mut d = square();
        d.paths[0].nodes[0].x = f32::NAN;
        d.paths[0].nodes[1].h_out = Some((f32::INFINITY, 1.0e12));
        d.stroke.as_mut().unwrap().width = -5.0;
        d.stroke.as_mut().unwrap().miter_limit = f32::NAN;
        d.stroke.as_mut().unwrap().dash = vec![0.0, 0.0];
        d.fill = Some(Paint::Linear {
            from: (f32::NAN, 0.0),
            to: (1.0, 1.0),
            stops: vec![],
            spread: Default::default(),
        });
        d.origin = (i32::MAX, i32::MIN);
        d.paths.push(SubPath {
            nodes: vec![],
            closed: false,
        });
        d.sanitize();
        assert_eq!(d.paths.len(), 1, "empty subpaths are dropped");
        assert_eq!(d.paths[0].nodes[0].x, 0.0);
        assert_eq!(d.paths[0].nodes[1].h_out, Some((0.0, 1.0e6)));
        let s = d.stroke.unwrap();
        assert_eq!((s.width, s.miter_limit), (0.0, 4.0));
        assert!(
            s.dash.is_empty(),
            "an all-zero dash pattern is a solid line"
        );
        let Some(Paint::Linear { from, stops, .. }) = d.fill else {
            panic!("linear fill")
        };
        assert_eq!(from, (0.0, 0.0));
        assert_eq!(stops.len(), 2, "a gradient always has at least two stops");
        assert_eq!(d.origin, (1_000_000, -1_000_000));

        let mut many = VectorData {
            paths: (0..MAX_SUBPATHS + 40)
                .map(|_| SubPath {
                    nodes: vec![Node::corner(0.0, 0.0); 200],
                    closed: false,
                })
                .collect(),
            ..VectorData::default()
        };
        many.sanitize();
        assert!(many.paths.len() <= MAX_SUBPATHS);
        assert!(many.node_count() <= MAX_NODES);
    }

    #[test]
    fn transforming_moves_nodes_handles_and_scales_the_stroke() {
        let d = square();
        let t = Transform::scale_about(2.0, 2.0, (0.0, 0.0)).then(Transform::translate(5.0, 1.0));
        let m = d.transformed(t);
        assert_eq!((m.paths[0].nodes[1].x, m.paths[0].nodes[1].y), (25.0, 1.0));
        let smooth = m.paths[0].nodes[3];
        assert_eq!((smooth.x, smooth.y), (5.0, 21.0));
        assert_eq!(
            smooth.h_out,
            Some((9.0, 21.0)),
            "handles move and scale with the node"
        );
        let s = m.stroke.unwrap();
        assert_eq!(s.width, 4.0);
        assert_eq!(s.dash, vec![8.0, 4.0]);
    }

    use crate::history::{
        AddTextLayer, AddVectorLayer, CropCanvas, DuplicateLayer, History, LayerCrop, RemoveLayer,
        SetVector,
    };
    use crate::{Document, LayerKind, TextData, TiledImage};

    fn image(v: u8) -> TiledImage {
        let mut img = TiledImage::new(20, 20);
        img.fill_rect(0, 0, 20, 20, [v, v, v, 255]);
        img
    }

    #[test]
    fn shape_layers_add_edit_rasterise_duplicate_and_remove_with_undo() {
        let mut doc = Document::new(100, 50, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(AddVectorLayer::new(
                "Square",
                None,
                square(),
                image(1),
                Transform::translate(5.0, 6.0),
            )),
            &mut doc,
        )
        .unwrap();
        let id = doc.roots()[0];
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Pixel);
        assert_eq!(doc.vector(id).unwrap().paths.len(), 1);
        assert_eq!(
            doc.layer(id).unwrap().transform,
            Transform::translate(5.0, 6.0)
        );

        let mut moved = square();
        moved.fill = Some(Paint::Solid([9, 9, 9, 255]));
        h.execute(
            Box::new(SetVector::edit(
                id,
                "Edit shape",
                moved.clone(),
                image(2),
                Transform::IDENTITY,
            )),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.vector(id).unwrap().fill, moved.fill);
        assert!(doc.layer(id).unwrap().transform.is_identity());

        h.execute(Box::new(DuplicateLayer::new(id)), &mut doc)
            .unwrap();
        let copy = *doc.roots().last().unwrap();
        assert_eq!(doc.vector(copy), doc.vector(id));
        h.undo(&mut doc).unwrap();

        h.execute(Box::new(SetVector::rasterise(id)), &mut doc)
            .unwrap();
        assert!(doc.vector(id).is_none());
        assert_eq!(doc.pixels(id).unwrap().pixel(0, 0), [2, 2, 2, 255]);
        h.undo(&mut doc).unwrap();
        assert!(doc.vector(id).is_some());
        h.undo(&mut doc).unwrap();
        assert_eq!(
            doc.vector(id).unwrap().fill,
            Some(Paint::Solid([0, 0, 0, 255]))
        );
        assert_eq!(
            doc.layer(id).unwrap().transform,
            Transform::translate(5.0, 6.0)
        );

        h.execute(Box::new(RemoveLayer::new(id)), &mut doc).unwrap();
        assert!(doc.vector(id).is_none());
        h.undo(&mut doc).unwrap();
        assert!(
            doc.vector(id).is_some(),
            "the shape comes back with the layer"
        );
    }

    #[test]
    fn a_layer_is_text_or_a_shape_never_both_and_a_crop_makes_shapes_pixels() {
        let mut doc = Document::new(100, 50, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(AddVectorLayer::new(
                "S",
                None,
                square(),
                image(1),
                Transform::IDENTITY,
            )),
            &mut doc,
        )
        .unwrap();
        let id = doc.roots()[0];
        assert!(doc.replace_text(id, Some(TextData::default())).is_err());
        let group = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        assert!(doc.replace_vector(group, Some(square())).is_err());

        h.execute(
            Box::new(AddTextLayer::new("T", None, TextData::default(), image(3))),
            &mut doc,
        )
        .unwrap();
        let text = *doc.roots().last().unwrap();
        assert!(doc.replace_vector(text, Some(square())).is_err());

        let cut = CropCanvas::new(
            (60, 30),
            vec![LayerCrop {
                id,
                transform: Some(Transform::IDENTITY),
                pixels: Some(image(9)),
                mask: None,
            }],
        );
        h.execute(Box::new(cut), &mut doc).unwrap();
        assert!(doc.vector(id).is_none());
        h.undo(&mut doc).unwrap();
        assert!(doc.vector(id).is_some());
    }
}
