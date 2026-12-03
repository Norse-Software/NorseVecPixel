//! Vector > Arrange Along Path: put the selected objects (any layers: shapes, text, pictures,
//! groups) on a path, or spread them inside a closed shape, and Select > Similar Layers to pick
//! many look-alike objects at once.
//!
//! Behaviour taken from what drawing programs commonly offer ("pattern along path", "place on
//! path", spray/scatter): ONE-SHOT, not live. The window shows a preview on the canvas through
//! the display copy of the document (`Ui::display_document`), so the document itself is not
//! touched until Apply, which records everything as ONE undo step (`Batch`). Cancel, closing
//! the window or switching documents leaves the document exactly as it was.
//!
//! The geometry (arc length, even and fixed spacing, filling a shape) is in
//! `nvp-vector/src/arrange.rs`; this file measures the layers, orders them and turns the slots
//! into layer transforms. Shapes bake the move into their paths like every other transform
//! (`Ui::transform_command`), other layers keep it as their transform.

use crate::theme::FieldExt as _;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use egui::{Color32, Stroke};
use nvp_core::vector::{Paint, VectorData};
use nvp_core::{Batch, Command, LayerId, LayerKind, Transform};
use nvp_vector as sv;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

type P = (f32, f32);

// ------------------------------------------------------------------------------- options

/// Along the outline, or spread inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Along,
    Fill,
}

impl Mode {
    pub fn id(self) -> &'static str {
        match self {
            Mode::Along => "along",
            Mode::Fill => "fill",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Mode::Along, Mode::Fill].into_iter().find(|m| m.id() == id)
    }
}

/// The order in which the objects are given their places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Bottom to top in the Layers panel.
    Layers,
    /// The order the layers were selected in.
    Selection,
    /// By name, numbers counted as numbers ("Star 2" before "Star 10").
    Name,
    /// By the hue, then the lightness, of the fill (or text) colour.
    Colour,
    /// Shuffled with the seed.
    Random,
}

impl Order {
    pub const ALL: [Order; 5] = [
        Order::Layers,
        Order::Selection,
        Order::Name,
        Order::Colour,
        Order::Random,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Order::Layers => "layers",
            Order::Selection => "selection",
            Order::Name => "name",
            Order::Colour => "colour",
            Order::Random => "random",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Order::Layers => "Layer order",
            Order::Selection => "Selection order",
            Order::Name => "By name",
            Order::Colour => "By colour",
            Order::Random => "Random",
        }
    }
}

/// What happens to the path afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathAfter {
    Keep,
    Hide,
    Delete,
}

impl PathAfter {
    pub const ALL: [PathAfter; 3] = [PathAfter::Keep, PathAfter::Hide, PathAfter::Delete];

    pub fn id(self) -> &'static str {
        match self {
            PathAfter::Keep => "keep",
            PathAfter::Hide => "hide",
            PathAfter::Delete => "delete",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            PathAfter::Keep => "Keep the path",
            PathAfter::Hide => "Hide the path",
            PathAfter::Delete => "Delete the path",
        }
    }
}

/// Everything the window and the API can set.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrangeOptions {
    pub mode: Mode,
    /// `None` = spread exactly the objects over the whole path; `Some(d)` = `d` pixels apart.
    pub spacing: Option<f32>,
    /// Where the first object goes, in percent of the path's length.
    pub start: f32,
    /// Walk the path the other way.
    pub reverse: bool,
    /// Turn each object to the direction of the path.
    pub follow: bool,
    /// Degrees added to every object's turn.
    pub angle: f32,
    /// Each object is turned by a random amount up to this many degrees either way.
    pub jitter: f32,
    pub order: Order,
    pub reverse_order: bool,
    /// Seed for the random order, the random turns and the fill.
    pub seed: u64,
    /// `false` = keep each object's size (times `scale`); `true` = scale each object so its
    /// longer side is `scale` times the distance between neighbours.
    pub fit: bool,
    /// Percent.
    pub scale: f32,
    /// Leave the originals and arrange copies.
    pub copy: bool,
    /// With a fixed spacing: go round the objects again until the path (or, in Fill mode, the
    /// area) is full (the extra ones are copies).
    pub repeat: bool,
    pub path_after: PathAfter,
    /// Along: where the range ends, in percent of the path's length (`None` = the whole path
    /// from `start` on; on a closed path the range may run past the start point).
    pub end: Option<f32>,
    /// Along, with `follow`: objects that would stand upside down are turned half round.
    pub upright: bool,
    /// Along: size in percent at the start and at the end of the range (changes evenly).
    pub scale_start: f32,
    pub scale_end: f32,
    /// Every object gets a random size between these percentages (seeded; 100/100 = off).
    pub scale_min: f32,
    pub scale_max: f32,
    /// Spacing by the objects' own sizes: along a path the spacing is the gap between the
    /// objects' edges; in Fill mode every object keeps room for its own size, so large and
    /// small ones neither overlap nor leave holes. No effect with `fit` (all the same size).
    pub by_size: bool,
    /// Fill: keep every object wholly inside the area, or only its middle.
    pub edge: sv::FillEdge,
    /// Fill: pixels kept free along the outline.
    pub margin: f32,
    /// Fill: push apart objects whose bounding circles still overlap.
    pub no_overlap: bool,
    /// Fill: place the biggest objects first (default). Off: place them in `order`.
    pub largest_first: bool,
}

impl Default for ArrangeOptions {
    fn default() -> Self {
        Self {
            mode: Mode::Along,
            spacing: None,
            start: 0.0,
            reverse: false,
            follow: true,
            angle: 0.0,
            jitter: 0.0,
            order: Order::Layers,
            reverse_order: false,
            seed: 1,
            fit: false,
            scale: 100.0,
            copy: false,
            repeat: false,
            path_after: PathAfter::Keep,
            end: None,
            upright: false,
            scale_start: 100.0,
            scale_end: 100.0,
            scale_min: 100.0,
            scale_max: 100.0,
            by_size: false,
            edge: sv::FillEdge::Inside,
            margin: 0.0,
            no_overlap: false,
            largest_first: true,
        }
    }
}

/// Where the path or area comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A shape layer, or a group of shapes (every shape in it counts).
    Layer(LayerId),
    /// The outline of the pixel selection.
    Selection,
}

/// The outlines of the path or area on the canvas, each with its fill rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Regions {
    pub list: Vec<(sv::Flat, bool)>,
    /// The layer they came from (`None` for the selection).
    pub layer: Option<LayerId>,
}

// --------------------------------------------------------------------------------- plan

/// One object put in one place: `own` is the layer's new own transform.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub layer: LayerId,
    /// A copy of `layer` goes there (the original stays where it is).
    pub copy: bool,
    pub own: Transform,
    /// The place on the canvas.
    pub at: P,
}

/// What Apply would do.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The path layer (`None` when the area is the pixel selection).
    pub path: Option<LayerId>,
    pub placements: Vec<Placement>,
    /// Objects that got no place (fixed spacing on a path that is too short).
    pub left_over: usize,
    /// Objects that were left out (locked, empty, or not movable), with the first reason.
    pub skipped: usize,
    pub path_after: PathAfter,
    /// The path on the canvas (the longest subpath, or every outline for a fill).
    pub outline: Vec<(bool, Vec<P>)>,
    /// Fill: the gap aimed at between neighbouring objects' circles.
    pub gap: Option<f32>,
    /// Fill: pairs of objects whose bounding circles still overlap.
    pub overlaps: usize,
    /// Fill: the objects are too large or too many for the area.
    pub crowded: bool,
}

/// What an object looks like to the arranging.
struct Info {
    id: LayerId,
    centre: P,
    size: P,
    own: Transform,
    parents: Transform,
}

/// What a preview was worked out for: epoch, revision, path, selection or not, objects and
/// options.
type PlanKey = (
    u64,
    u64,
    Option<LayerId>,
    bool,
    Vec<LayerId>,
    ArrangeOptions,
);

/// The window's state, kept between frames.
#[derive(Clone, Debug)]
pub struct Session {
    pub path: Option<LayerId>,
    /// Use the outline of the pixel selection instead of `path`.
    pub from_selection: bool,
    /// The traced selection outline, for (epoch, selection revision): tracing a large
    /// selection takes a moment, so option changes reuse it.
    sel_regions: Option<(u64, u64, std::sync::Arc<Regions>)>,
    pub objects: Vec<LayerId>,
    pub opts: ArrangeOptions,
    pub show_preview: bool,
    /// The plan the preview shows, worked out for `key`.
    pub preview: Option<Result<Plan, String>>,
    key: Option<PlanKey>,
    /// Changes whenever the preview shows something else (part of the display copy's key).
    pub shown_gen: u64,
}

/// The longest side of an object counts at least this much when sizes are fitted.
const MIN_SIDE: f32 = 0.5;

fn parents_of(doc: &nvp_core::Document, id: LayerId) -> Transform {
    doc.layer(id)
        .and_then(|l| l.parent)
        .map_or(Transform::IDENTITY, |p| doc.effective_transform(p))
}

/// `a` lies inside `b` (or is `b`).
fn within(doc: &nvp_core::Document, a: LayerId, b: LayerId) -> bool {
    let mut cur = Some(a);
    while let Some(c) = cur {
        if c == b {
            return true;
        }
        cur = doc.layer(c).and_then(|l| l.parent);
    }
    false
}

/// Compares names with runs of digits as numbers: "Star 2" < "Star 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n.push(c);
                    x.next();
                }
                let mut m = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    m.push(d);
                    y.next();
                }
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let o = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// A layer name without its trailing number: "Star white 1398" -> "Star white".
pub fn name_stem(name: &str) -> &str {
    let t = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let t = t.trim_end_matches(|c: char| c.is_whitespace() || "-_#.".contains(c));
    if t.is_empty() { name.trim() } else { t }
}

/// The first word of a name: "Star white 1398" -> "Star".
pub fn first_word(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or("")
}

/// Hue (degrees), saturation and lightness of an sRGB colour.
fn hsl(c: [u8; 4]) -> (f32, f32, f32) {
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= 1.0e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1.0e-6);
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, s, l)
}

impl Ui {
    /// The fill colour of a shape (solid fills only) or the colour of a text layer.
    pub fn layer_colour(&self, id: LayerId) -> Option<[u8; 4]> {
        if let Some(v) = self.doc.vector(id) {
            return match &v.fill {
                Some(Paint::Solid(c)) => Some(*c),
                _ => None,
            };
        }
        self.doc.text(id).map(|t| t.color)
    }

    /// A shape layer's paths on the canvas.
    fn shape_on_canvas(&self, id: LayerId) -> Option<VectorData> {
        let v = self.shape_in_parent(id)?;
        Some(v.transformed(parents_of(&self.doc, id)))
    }

    /// The path and the objects the window starts with. The path is a selected shape whose name
    /// (without its number) differs from all the others: the active layer when it is such a
    /// shape (the one Ctrl+clicked last), else the only one; failing that the largest selected
    /// shape. So "select the icons, then Ctrl+click the star" and "the star, then the icons"
    /// both work. The objects are the rest of the selection, in the order they were picked.
    pub fn arrange_guess(&mut self) -> (Option<LayerId>, Vec<LayerId>) {
        let (path, objects, _) = self.arrange_guess_sure();
        (path, objects)
    }

    /// `arrange_guess`, and whether the path stands out (a shape whose name differs from the
    /// others, or one of only two layers) rather than being merely the largest shape.
    pub fn arrange_guess_sure(&mut self) -> (Option<LayerId>, Vec<LayerId>, bool) {
        let order = self.selection_order();
        let stem = |ui: &Ui, id: LayerId| {
            ui.doc
                .layer(id)
                .map(|l| name_stem(&l.name).to_lowercase())
                .unwrap_or_default()
        };
        let mut counts: HashMap<String, usize> = HashMap::new();
        for &id in &order {
            *counts.entry(stem(self, id)).or_default() += 1;
        }
        let shapes: Vec<LayerId> = order
            .iter()
            .copied()
            .filter(|&id| self.doc.vector(id).is_some())
            .collect();
        let unique: Vec<LayerId> = shapes
            .iter()
            .copied()
            .filter(|&id| counts.get(&stem(self, id)) == Some(&1))
            .collect();
        let active = self.selected.filter(|a| unique.contains(a));
        let mut sure = order.len() <= 2;
        let path = if order.len() > 2 && active.is_some() {
            sure = true;
            active
        } else if order.len() > 2 && unique.len() == 1 {
            sure = true;
            Some(unique[0])
        } else {
            let area = |id: LayerId| {
                self.shape_on_canvas(id)
                    .and_then(|v| sv::bounds(&v))
                    .map_or(0.0, |b| b.width() * b.height())
            };
            shapes
                .iter()
                .copied()
                .map(|id| (area(id), id))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, id)| id)
        };
        let objects = order.into_iter().filter(|&id| Some(id) != path).collect();
        (path, objects, sure && path.is_some())
    }

    /// The selected layers in the order they were picked (the active layer last).
    pub fn selection_order(&mut self) -> Vec<LayerId> {
        let all = self.selection();
        let mut ids: Vec<LayerId> = Vec::with_capacity(all.len());
        if self.extra_for == self.selected {
            ids.extend(self.extra_selected.iter().copied());
        }
        ids.extend(self.selected);
        ids.retain(|id| all.contains(id));
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(*id));
        ids
    }

    /// The outlines of a path layer on the canvas: a shape, or every visible shape inside a
    /// group (each with its own fill rule; together they make one area).
    pub fn layer_regions(&self, id: LayerId) -> Result<Regions, String> {
        if let Some(v) = self.shape_on_canvas(id) {
            let even_odd = v.fill_rule == nvp_core::vector::FillRule::EvenOdd;
            return Ok(Regions {
                list: vec![(sv::flatten(&v), even_odd)],
                layer: Some(id),
            });
        }
        let Some(layer) = self.doc.layer(id) else {
            return Err("the path layer is gone".into());
        };
        if layer.kind == LayerKind::Group {
            let list: Vec<(sv::Flat, bool)> = self
                .doc
                .walk()
                .into_iter()
                .filter(|&d| d != id && within(&self.doc, d, id))
                .filter(|&d| self.doc.layer(d).is_some_and(|l| l.visible))
                .filter_map(|d| self.shape_on_canvas(d))
                .map(|v| {
                    let even_odd = v.fill_rule == nvp_core::vector::FillRule::EvenOdd;
                    (sv::flatten(&v), even_odd)
                })
                .collect();
            if list.is_empty() {
                return Err("the group holds no visible shapes to use as the path".into());
            }
            return Ok(Regions {
                list,
                layer: Some(id),
            });
        }
        Err(
            "the path must be a shape layer or a group of shapes (draw one with the Shape, Pen \
             or Pencil tool), or use the pixel selection"
                .into(),
        )
    }

    /// The outline of the pixel selection, traced where it is half selected (like Make Shape
    /// from Selection, without the curve fitting). Islands and holes stay as they are
    /// (even-odd).
    pub fn selection_regions(&self) -> Result<Regions, String> {
        let mask = self
            .doc
            .selection()
            .ok_or("there is no pixel selection: select an area first")?;
        let flat: sv::Flat = nvp_raster::trace_outline(mask, 128)
            .iter()
            .map(|l| nvp_raster::simplify_loop(l, 0.5))
            .filter(|l| l.len() >= 3)
            .map(|l| (true, l))
            .collect();
        if flat.is_empty() {
            return Err("the selection has no edge to trace".into());
        }
        Ok(Regions {
            list: vec![(flat, true)],
            layer: None,
        })
    }

    /// The outlines `src` stands for.
    pub fn arrange_regions(&self, src: Source) -> Result<Regions, String> {
        match src {
            Source::Layer(id) => self.layer_regions(id),
            Source::Selection => self.selection_regions(),
        }
    }

    /// Works out where the objects go along or inside the shape `path`. Nothing is changed.
    pub fn arrange_plan(
        &self,
        path: LayerId,
        objects: &[LayerId],
        opts: &ArrangeOptions,
    ) -> Result<Plan, String> {
        let regions = self.layer_regions(path)?;
        self.arrange_plan_in(&regions, objects, opts)
    }

    /// Works out where the objects go along or inside `regions`. Nothing is changed.
    pub fn arrange_plan_in(
        &self,
        regions: &Regions,
        objects: &[LayerId],
        opts: &ArrangeOptions,
    ) -> Result<Plan, String> {
        let percent = |v: f32| v.is_finite() && v > 0.0 && v <= 100_000.0;
        if !(opts.start.is_finite()
            && opts.angle.is_finite()
            && opts.jitter.is_finite()
            && percent(opts.scale)
            && percent(opts.scale_start)
            && percent(opts.scale_end)
            && percent(opts.scale_min)
            && percent(opts.scale_max)
            && opts
                .end
                .is_none_or(|e| e.is_finite() && (0.0..=100.0).contains(&e))
            && opts.margin.is_finite()
            && (0.0..=1.0e6).contains(&opts.margin)
            && opts
                .spacing
                .is_none_or(|d| d.is_finite() && d.abs() <= 1.0e6))
        {
            return Err("a number is out of range".into());
        }
        let path = regions.layer;
        // The objects that can be moved: not the path, not a group that holds the path or
        // that the path holds, not inside another object, not locked, not an adjustment or
        // filter layer.
        let mut infos: Vec<Info> = Vec::with_capacity(objects.len());
        let mut skipped = 0;
        let mut seen = HashSet::new();
        let chosen: HashSet<LayerId> = objects.iter().copied().collect();
        for &id in objects {
            if !seen.insert(id) {
                continue;
            }
            let Some(layer) = self.doc.layer(id) else {
                skipped += 1;
                continue;
            };
            let near_path = path
                .is_some_and(|p| id == p || within(&self.doc, p, id) || within(&self.doc, id, p));
            let movable = !near_path
                && !layer.locked
                && !matches!(layer.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                && !self.inside_one_of(id, &chosen);
            if !movable {
                skipped += 1;
                continue;
            }
            let parents = parents_of(&self.doc, id);
            if parents.inverse().is_none() {
                skipped += 1;
                continue;
            }
            let bounds = match self.shape_on_canvas(id) {
                Some(v) => sv::bounds(&v),
                None => self.canvas_bounds(id),
            };
            let Some(b) = bounds.filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()))
            else {
                skipped += 1;
                continue;
            };
            infos.push(Info {
                id,
                centre: b.center(),
                size: (b.width(), b.height()),
                own: layer.transform,
                parents,
            });
        }
        if infos.is_empty() {
            return Err("select the objects to arrange as well as the path".into());
        }
        self.order_infos(&mut infos, objects, opts);
        let n = infos.len();
        // A random size factor per object (seeded), then the size before any fitting.
        let (lo, hi) = (
            opts.scale_min.min(opts.scale_max) / 100.0,
            opts.scale_min.max(opts.scale_max) / 100.0,
        );
        let mut vary_rng = sv::SeededRng::new(opts.seed ^ 0x5CA1_E5CA);
        let base: Vec<f32> = (0..n)
            .map(|_| {
                let f = if hi > lo {
                    lo + (hi - lo) * vary_rng.unit()
                } else {
                    lo
                };
                opts.scale / 100.0 * f
            })
            .collect();
        let longest = |k: usize| infos[k].size.0.max(infos[k].size.1).max(MIN_SIDE);
        let by_size = opts.by_size && !opts.fit;
        // Per slot: item, place, turn, size factor.
        let mut slots: Vec<(usize, P, f32, f32)> = Vec::new();
        let outline: Vec<(bool, Vec<P>)>;
        let (mut gap, mut overlaps, mut crowded) = (None, 0, false);
        match opts.mode {
            Mode::Along => {
                let line = regions
                    .list
                    .iter()
                    .flat_map(|(f, _)| f.iter())
                    .filter_map(|(closed, pts)| sv::Polyline::new(pts, *closed))
                    .max_by(|a, b| a.length().total_cmp(&b.length()))
                    .ok_or("the path has no length")?;
                let length = match opts.end {
                    None => 1.0,
                    Some(e) if line.closed() => {
                        let f = (e - opts.start).rem_euclid(100.0) / 100.0;
                        if f < 1.0e-6 { 1.0 } else { f }
                    }
                    Some(e) => {
                        if e < opts.start {
                            return Err("the end of the range must come after its start".into());
                        }
                        (e - opts.start) / 100.0
                    }
                };
                let along = sv::AlongOptions {
                    spacing: match (opts.spacing, by_size) {
                        (None, false) => sv::Spacing::Even,
                        (Some(d), false) => sv::Spacing::Fixed(d),
                        (None, true) => sv::Spacing::EvenGap,
                        (Some(d), true) => sv::Spacing::Gap(d),
                    },
                    start: opts.start / 100.0,
                    length,
                    reverse: opts.reverse,
                    follow: opts.follow,
                    upright: opts.upright,
                    angle: opts.angle,
                    repeat: opts.repeat,
                    scale_start: opts.scale_start / 100.0,
                    scale_end: opts.scale_end / 100.0,
                };
                // How long each object is along the path: its width when it turns with the
                // path, else its longer side.
                let extents: Vec<f32> = (0..n)
                    .map(|k| {
                        let (w, h) = infos[k].size;
                        base[k] * if opts.follow { w } else { w.max(h) }
                    })
                    .collect();
                let lay =
                    sv::arrange_along_sized(&line, &extents, &along).map_err(|e| e.to_string())?;
                for slot in &lay.slots {
                    let k = slot.item;
                    let s = if opts.fit {
                        base[k] * lay.step / longest(k)
                    } else {
                        base[k]
                    };
                    slots.push((k, slot.at, slot.angle, s * slot.scale));
                }
                outline = vec![(line.closed(), line.points().to_vec())];
            }
            Mode::Fill => {
                let area = sv::FillArea::new(&regions.list).map_err(|e| e.to_string())?;
                let half = |k: usize| 0.5 * infos[k].size.0.hypot(infos[k].size.1);
                let count = match (opts.repeat, opts.spacing) {
                    (true, Some(d)) => {
                        let r = if by_size {
                            (0..n).map(|k| half(k) * base[k]).sum::<f32>() / n as f32
                        } else {
                            0.0
                        };
                        area.capacity(r, d, opts.margin)
                            .map_err(|e| e.to_string())?
                            .max(n.min(1))
                    }
                    _ => n,
                };
                // The distance between middles that "Fit to spacing" sizes the objects by.
                let centre_gap = match opts.spacing {
                    Some(d) if !by_size => d.max(MIN_SIDE),
                    _ => area.spacing_for(count, opts.margin),
                };
                let size_of = |k: usize| {
                    if opts.fit {
                        base[k] * centre_gap / longest(k)
                    } else {
                        base[k]
                    }
                };
                let radii: Vec<f32> = (0..count).map(|p| half(p % n) * size_of(p % n)).collect();
                let mean = radii.iter().sum::<f32>() / count as f32;
                let fo = sv::FillOptions {
                    seed: opts.seed,
                    edge: opts.edge,
                    margin: opts.margin,
                    gap: opts
                        .spacing
                        .map(|d| if by_size { d } else { d - 2.0 * mean }),
                    by_size,
                    no_overlap: opts.no_overlap,
                    largest_first: opts.largest_first,
                };
                let res = area.spread(&radii, &fo).map_err(|e| e.to_string())?;
                for (p, at) in res.points.iter().enumerate() {
                    slots.push((p % n, *at, opts.angle, size_of(p % n)));
                }
                gap = Some(res.gap);
                overlaps = res.overlaps;
                crowded = res.crowded();
                outline = regions
                    .list
                    .iter()
                    .flat_map(|(f, _)| f.iter().map(|(_, p)| (true, p.clone())))
                    .collect();
            }
        }
        let mut jitter = sv::SeededRng::new(opts.seed ^ 0xA5A5_5A5A);
        let mut used = vec![false; n];
        let mut placements = Vec::with_capacity(slots.len());
        for &(k, at, angle, s) in &slots {
            let Some(info) = infos.get(k) else {
                continue;
            };
            let turn = angle
                + if opts.jitter > 0.0 {
                    (jitter.unit() * 2.0 - 1.0) * opts.jitter.min(360.0)
                } else {
                    0.0
                };
            let s = if s.is_finite() {
                s.clamp(1.0e-4, 1.0e4)
            } else {
                1.0
            };
            let canvas = Transform::translate(-info.centre.0, -info.centre.1)
                .then(Transform::scale_about(s, s, (0.0, 0.0)))
                .then(Transform::rotate_about(turn, (0.0, 0.0)))
                .then(Transform::translate(at.0, at.1));
            let Some(up) = info.parents.inverse() else {
                continue;
            };
            let own = info.own.then(info.parents).then(canvas).then(up);
            if !own.params().iter().all(|v| v.is_finite()) {
                continue;
            }
            placements.push(Placement {
                layer: info.id,
                copy: opts.copy || used[k],
                own,
                at,
            });
            used[k] = true;
        }
        let left_over = used.iter().filter(|u| !**u).count();
        Ok(Plan {
            path,
            placements,
            left_over,
            skipped,
            path_after: opts.path_after,
            outline,
            gap,
            overlaps,
            crowded,
        })
    }

    /// Whether a group above `id` is one of `set`.
    fn inside_one_of(&self, id: LayerId, set: &HashSet<LayerId>) -> bool {
        let mut up = self.doc.layer(id).and_then(|l| l.parent);
        while let Some(p) = up {
            if set.contains(&p) {
                return true;
            }
            up = self.doc.layer(p).and_then(|l| l.parent);
        }
        false
    }

    /// Puts `infos` in the order the options ask for.
    fn order_infos(&self, infos: &mut [Info], picked: &[LayerId], opts: &ArrangeOptions) {
        let walk: HashMap<LayerId, usize> = self
            .doc
            .walk()
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        let pos = |id: LayerId| walk.get(&id).copied().unwrap_or(usize::MAX);
        match opts.order {
            Order::Layers => infos.sort_by_key(|i| pos(i.id)),
            Order::Selection => {
                let at: HashMap<LayerId, usize> =
                    picked.iter().enumerate().map(|(i, &id)| (id, i)).collect();
                infos.sort_by_key(|i| at.get(&i.id).copied().unwrap_or(usize::MAX));
            }
            Order::Name => {
                let names: HashMap<LayerId, String> = infos
                    .iter()
                    .map(|i| {
                        let n = self.doc.layer(i.id).map(|l| l.name.clone());
                        (i.id, n.unwrap_or_default())
                    })
                    .collect();
                infos.sort_by(|a, b| {
                    natural_cmp(&names[&a.id], &names[&b.id]).then(pos(a.id).cmp(&pos(b.id)))
                });
            }
            Order::Colour => {
                let keys: HashMap<LayerId, Option<(f32, f32, f32)>> = infos
                    .iter()
                    .map(|i| (i.id, self.layer_colour(i.id).map(hsl)))
                    .collect();
                infos.sort_by(|a, b| match (keys[&a.id], keys[&b.id]) {
                    (Some(x), Some(y)) => {
                        x.0.total_cmp(&y.0)
                            .then(x.2.total_cmp(&y.2))
                            .then(x.1.total_cmp(&y.1))
                            .then(pos(a.id).cmp(&pos(b.id)))
                    }
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => pos(a.id).cmp(&pos(b.id)),
                });
            }
            Order::Random => {
                infos.sort_by_key(|i| pos(i.id));
                let order = sv::shuffled(infos.len(), opts.seed);
                let rank: HashMap<LayerId, usize> = order
                    .iter()
                    .enumerate()
                    .map(|(r, &i)| (infos[i].id, r))
                    .collect();
                infos.sort_by_key(|i| rank.get(&i.id).copied().unwrap_or(usize::MAX));
            }
        }
        if opts.reverse_order {
            infos.reverse();
        }
    }

    /// Arranges the objects: ONE undo step. Returns the arranged layers (copies included).
    pub fn arrange_along_path(
        &mut self,
        path: LayerId,
        objects: &[LayerId],
        opts: &ArrangeOptions,
    ) -> Result<ArrangeResult, String> {
        self.arrange_from(Source::Layer(path), objects, opts)
    }

    /// Arranges the objects along or inside `src` (a shape, a group of shapes or the pixel
    /// selection): ONE undo step.
    pub fn arrange_from(
        &mut self,
        src: Source,
        objects: &[LayerId],
        opts: &ArrangeOptions,
    ) -> Result<ArrangeResult, String> {
        if !self.has_document {
            return Err("create or open a document first".into());
        }
        let regions = self.arrange_regions(src)?;
        let plan = self.arrange_plan_in(&regions, objects, opts)?;
        self.apply_arrange_plan(&plan, opts.mode)
    }

    /// Carries out a plan worked out for the document as it is now.
    fn apply_arrange_plan(&mut self, plan: &Plan, mode: Mode) -> Result<ArrangeResult, String> {
        if plan.placements.is_empty() {
            return Err("there is no room on the path for any object".into());
        }
        self.cancel_vector_edit();
        let mut done: Vec<Box<dyn Command>> = Vec::with_capacity(plan.placements.len() * 2 + 1);
        let mut placed = Vec::with_capacity(plan.placements.len());
        let mut fail: Option<String> = None;
        for pl in &plan.placements {
            let target = if pl.copy {
                let mut dup = nvp_core::DuplicateLayer::new(pl.layer);
                if let Err(e) = dup.apply(&mut self.doc) {
                    fail = Some(e.to_string());
                    break;
                }
                let Some(copy) = dup.copy() else {
                    fail = Some("a copy could not be made".into());
                    break;
                };
                done.push(Box::new(dup));
                copy
            } else {
                pl.layer
            };
            let before = self.message.clone();
            match self.transform_command(target, pl.own) {
                Some(mut cmd) => {
                    if let Err(e) = cmd.apply(&mut self.doc) {
                        fail = Some(e.to_string());
                        break;
                    }
                    done.push(cmd);
                }
                None if self.message != before => {
                    fail = self.message.clone();
                    break;
                }
                None => {}
            }
            placed.push(target);
        }
        if let Some(path) = plan.path
            && fail.is_none()
            && !placed.contains(&path)
        {
            let cmd: Option<Box<dyn Command>> = match plan.path_after {
                PathAfter::Keep => None,
                PathAfter::Hide => Some(Box::new(nvp_core::SetVisible::new(path, false))),
                PathAfter::Delete => Some(Box::new(nvp_core::RemoveLayer::new(path))),
            };
            if let Some(mut cmd) = cmd {
                match cmd.apply(&mut self.doc) {
                    Ok(()) => done.push(cmd),
                    Err(e) => fail = Some(e.to_string()),
                }
            }
        }
        if let Some(e) = fail {
            for mut cmd in done.into_iter().rev() {
                let _ = cmd.revert(&mut self.doc);
            }
            return Err(e);
        }
        let label = match mode {
            Mode::Along => "Arrange along path",
            Mode::Fill => "Fill shape with objects",
        };
        self.history.record(Box::new(Batch::applied(label, done)));
        self.select_layers(&placed, false);
        Ok(ArrangeResult {
            placed,
            copies: plan.placements.iter().filter(|p| p.copy).count(),
            left_over: plan.left_over,
            skipped: plan.skipped,
            overlaps: plan.overlaps,
        })
    }

    // ----- the window's session

    /// Opens the Arrange Along Path window with the path and objects taken from the selection.
    /// When there is a pixel selection and no shape among the selected layers stands out as
    /// the path, the area is the pixel selection and every selected layer is an object.
    pub fn open_arrange_dialog(&mut self) {
        let (guess, objects, sure) = self.arrange_guess_sure();
        let from_selection = self.doc.selection().is_some() && !sure;
        let (path, objects) = if from_selection {
            (None, self.selection_order())
        } else {
            (guess, objects)
        };
        let opts = self
            .arrange
            .as_ref()
            .map(|s| s.opts.clone())
            .unwrap_or_default();
        self.arrange = Some(Session {
            path,
            from_selection,
            sel_regions: None,
            objects,
            opts,
            show_preview: true,
            preview: None,
            key: None,
            shown_gen: 0,
        });
        self.arrange_refresh();
    }

    /// The outlines the window works with, tracing the selection only when it changed.
    fn session_regions(&mut self) -> Result<std::sync::Arc<Regions>, String> {
        let Some(s) = self.arrange.as_ref() else {
            return Err("the window is closed".into());
        };
        if !s.from_selection {
            return match s.path {
                Some(p) => self.layer_regions(p).map(std::sync::Arc::new),
                None => Err("select a shape to use as the path, or use the pixel selection".into()),
            };
        }
        let key = (self.epoch, self.doc.selection_revision());
        if let Some((e, r, regions)) = &s.sel_regions
            && (*e, *r) == key
        {
            return Ok(regions.clone());
        }
        let regions = std::sync::Arc::new(self.selection_regions()?);
        if let Some(s) = self.arrange.as_mut() {
            s.sel_regions = Some((key.0, key.1, regions.clone()));
        }
        Ok(regions)
    }

    /// Works the preview out again when the options or the document changed.
    pub fn arrange_refresh(&mut self) {
        let Some(s) = self.arrange.as_ref() else {
            return;
        };
        let key = (
            self.epoch,
            self.doc.revision(),
            s.path,
            s.from_selection,
            s.objects.clone(),
            s.opts.clone(),
        );
        if s.key.as_ref() == Some(&key) {
            return;
        }
        let (objects, opts) = (s.objects.clone(), s.opts.clone());
        let plan = self
            .session_regions()
            .and_then(|r| self.arrange_plan_in(&r, &objects, &opts));
        if let Some(s) = self.arrange.as_mut() {
            s.preview = Some(plan);
            s.key = Some(key);
            s.shown_gen = s.shown_gen.wrapping_add(1);
        }
    }

    /// Part of the display copy's key.
    pub fn arrange_gen(&self) -> u64 {
        self.arrange
            .as_ref()
            .filter(|_| self.arrange_shows())
            .map_or(0, |s| s.shown_gen)
    }

    /// Whether the preview changes the display copy (the Move tool's frame is then hidden:
    /// it would show the objects where they still are in the document).
    pub fn arrange_shows(&self) -> bool {
        self.arrange.as_ref().is_some_and(|s| {
            s.show_preview
                && s.preview
                    .as_ref()
                    .is_some_and(|p| p.as_ref().is_ok_and(|p| !p.placements.is_empty()))
        })
    }

    /// Shows the preview in the display copy `d` of the document.
    pub(crate) fn arrange_overlay(&self, d: &mut nvp_core::Document) {
        if !self.arrange_shows() {
            return;
        }
        let Some(Some(Ok(plan))) = self.arrange.as_ref().map(|s| s.preview.as_ref()) else {
            return;
        };
        for pl in &plan.placements {
            let target = if pl.copy {
                match d.duplicate_layer(pl.layer) {
                    Ok(c) => c,
                    Err(_) => continue,
                }
            } else {
                pl.layer
            };
            if let Some(l) = d.layer_mut(target) {
                l.transform = pl.own;
            }
        }
        if plan.path_after != PathAfter::Keep
            && let Some(path) = plan.path
            && !plan.placements.iter().any(|p| p.layer == path)
            && let Some(l) = d.layer_mut(path)
        {
            l.visible = false;
        }
    }

    /// Apply in the window: arranges (the plan the preview shows) and closes it.
    pub fn apply_arrange_dialog(&mut self) {
        if !self.has_document {
            self.message = Some("Arrange Along Path: create or open a document first".into());
            return;
        }
        self.arrange_refresh();
        let Some(s) = self.arrange.clone() else {
            return;
        };
        let result = match s.preview {
            Some(Ok(plan)) => self.apply_arrange_plan(&plan, s.opts.mode),
            Some(Err(e)) => Err(e),
            None => Err("nothing to arrange".into()),
        };
        match result {
            Ok(r) => {
                self.message = Some(r.summary());
                self.arrange = None;
            }
            Err(e) => self.message = Some(format!("Arrange Along Path: {e}")),
        }
    }

    /// Cancel: nothing in the document was changed, so the window just closes.
    pub fn cancel_arrange_dialog(&mut self) {
        self.arrange = None;
    }
}

/// What an arrangement did.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrangeResult {
    pub placed: Vec<LayerId>,
    pub copies: usize,
    pub left_over: usize,
    pub skipped: usize,
    /// Fill: pairs of objects whose bounding circles still overlap.
    pub overlaps: usize,
}

impl ArrangeResult {
    pub fn summary(&self) -> String {
        let mut s = format!("Arranged {} object(s)", self.placed.len());
        if self.copies > 0 {
            s.push_str(&format!(" ({} copies)", self.copies));
        }
        if self.left_over > 0 {
            s.push_str(&format!(
                "; {} did not fit on the path and stayed",
                self.left_over
            ));
        }
        if self.skipped > 0 {
            s.push_str(&format!(
                "; {} left out (locked, empty or inside another object)",
                self.skipped
            ));
        }
        if self.overlaps > 0 {
            s.push_str(&format!(
                "; {} pair(s) still overlap (lower the scale or tick No overlap)",
                self.overlaps
            ));
        }
        s
    }
}

// ------------------------------------------------------------------------- select similar

/// What "similar" means for Select > Similar Layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimilarBy {
    /// The same name apart from a trailing number ("Star white 12", "Star white 13").
    Name,
    /// The same first word ("Star white 12", "Star cyan 4").
    FirstWord,
    /// The same fill colour (shapes) or text colour.
    Colour,
    /// The same kind of layer (shape, text, picture, group ...).
    Kind,
}

impl SimilarBy {
    pub const ALL: [SimilarBy; 4] = [
        SimilarBy::Name,
        SimilarBy::FirstWord,
        SimilarBy::Colour,
        SimilarBy::Kind,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SimilarBy::Name => "name",
            SimilarBy::FirstWord => "first_word",
            SimilarBy::Colour => "colour",
            SimilarBy::Kind => "kind",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            SimilarBy::Name => "Same Name (without number)",
            SimilarBy::FirstWord => "Same First Word",
            SimilarBy::Colour => "Same Fill Colour",
            SimilarBy::Kind => "Same Kind",
        }
    }
}

impl Ui {
    fn similar_key(&self, id: LayerId, by: SimilarBy) -> Option<String> {
        let layer = self.doc.layer(id)?;
        match by {
            SimilarBy::Name => Some(name_stem(&layer.name).to_lowercase()),
            SimilarBy::FirstWord => Some(first_word(&layer.name).to_lowercase()),
            SimilarBy::Colour => self
                .layer_colour(id)
                .map(|c| format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])),
            SimilarBy::Kind => Some(crate::plugincmd::kind_word(self, id, layer.kind).to_string()),
        }
    }

    /// Every visible, unlocked layer that is like one of `base` in the way `by` says, top to
    /// bottom as in the Layers panel order reversed (bottom first). In isolation mode only
    /// what can be picked counts.
    pub fn similar_layers(&self, base: &[LayerId], by: SimilarBy) -> Vec<LayerId> {
        let keys: HashSet<String> = base
            .iter()
            .filter_map(|&id| self.similar_key(id, by))
            .filter(|k| !k.is_empty())
            .collect();
        if keys.is_empty() {
            return Vec::new();
        }
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| {
                self.pickable(id)
                    && self.doc.layer(id).is_some_and(|l| {
                        l.visible
                            && !l.locked
                            && !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                    })
                    && self.similar_key(id, by).is_some_and(|k| keys.contains(&k))
            })
            .collect()
    }

    /// Select > Similar Layers: selects every layer like the selected ones. Returns how many.
    pub fn select_similar(&mut self, by: SimilarBy) -> usize {
        let base = self.selection();
        if base.is_empty() {
            self.message = Some("Select a layer first: similar layers are found from it".into());
            return 0;
        }
        let found = self.similar_layers(&base, by);
        if found.is_empty() {
            self.message = Some(match by {
                SimilarBy::Colour => "The selected layer has no plain fill or text colour".into(),
                _ => "No similar layers".into(),
            });
            return 0;
        }
        // Keep the active layer active when it is among them.
        let mut ids = found.clone();
        if let Some(a) = self.selected.filter(|a| ids.contains(a)) {
            ids.retain(|&i| i != a);
            ids.push(a);
        }
        self.select_layers(&ids, false);
        self.message = Some(format!("Selected {} similar layer(s)", found.len()));
        found.len()
    }
}

// ---------------------------------------------------------------------------------- window

/// The path and the places, drawn over the canvas while the window is open.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some(Some(Ok(plan))) = app.arrange.as_ref().map(|s| s.preview.as_ref()) else {
        return;
    };
    let colour = Color32::from_rgb(0xE0, 0x3C, 0xC8);
    for (closed, pts) in &plan.outline {
        let mut screen: Vec<egui::Pos2> = pts.iter().map(|&p| xf.to_screen_pos(p)).collect();
        if *closed && let Some(&first) = screen.first() {
            screen.push(first);
        }
        if screen.len() > 1 {
            painter.add(egui::Shape::line(screen, Stroke::new(1.5, colour)));
        }
    }
    // Dots for the places (only when there are not too many to be useful).
    if plan.placements.len() <= 2000 {
        for pl in &plan.placements {
            painter.circle_filled(xf.to_screen_pos(pl.at), 2.0, colour);
        }
    }
}

/// Filling a shape looks uneven when the objects differ in size, so switching to Fill ticks
/// "Fit to spacing" (with some air between the objects); switching back unticks it.
pub(crate) fn fit_for_mode(o: &mut ArrangeOptions) {
    match o.mode {
        Mode::Fill => {
            // "Fit to spacing" and "Space by object size" exclude each other.
            o.fit = !o.by_size;
            if (o.scale - 100.0).abs() < f32::EPSILON {
                o.scale = 80.0;
            }
        }
        Mode::Along => {
            o.fit = false;
            if (o.scale - 80.0).abs() < f32::EPSILON {
                o.scale = 100.0;
            }
        }
    }
}

fn number(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add_field(egui::DragValue::new(v).range(range).speed(0.5))
            .named(label);
    });
}

/// A number that can be switched off: a checkbox and, when it is on, the value.
fn optional_number(
    ui: &mut egui::Ui,
    check: &str,
    label: &str,
    v: &mut Option<f32>,
    default: f32,
    range: std::ops::RangeInclusive<f32>,
) {
    let mut on = v.is_some();
    ui.checkbox(&mut on, check).named(check);
    if on {
        let mut d = v.unwrap_or(default);
        number(ui, label, &mut d, range);
        *v = Some(d);
    } else {
        *v = None;
    }
}

/// The Arrange Along Path window (called every frame).
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if app.arrange.is_none() {
        return;
    }
    app.arrange_refresh();
    let Some(mut s) = app.arrange.clone() else {
        return;
    };
    let mut open = true;
    let mut apply = false;
    let mut cancel = false;
    let mut take_path = false;
    let mut take_objects = false;
    let has_selection = app.doc.selection().is_some();
    let path_name = s
        .path
        .and_then(|p| app.doc.layer(p))
        .map_or_else(|| "(none)".to_string(), |l| l.name.clone());
    let win_id = egui::Id::new("arrange_window");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Arrange Along Path"))
        .resizable(false)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Arrange Along Path", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                ui.label("Path or area");
                ui.selectable_value(&mut s.from_selection, false, "Shape layer")
                    .on_hover_text("A shape, a compound shape or a group of shapes");
                ui.add_enabled_ui(has_selection || s.from_selection, |ui| {
                    ui.selectable_value(&mut s.from_selection, true, "Pixel selection")
                        .on_hover_text(
                            "The outline of the current pixel selection (select an area with \
                             the marquee, lasso or wand first)",
                        );
                });
            });
            if !s.from_selection {
                ui.horizontal(|ui| {
                    ui.label(format!("Path: {path_name}"));
                    take_path = ui
                        .button("Use active layer")
                        .on_hover_text("Make the active layer (a shape or a group) the path")
                        .clicked();
                });
            }
            ui.horizontal(|ui| {
                ui.label(format!("Objects: {}", s.objects.len()));
                take_objects = ui
                    .button("Use the selection")
                    .on_hover_text(
                        "Arrange the layers selected now (everything but the path). Tip: \
                         Select > Similar Layers picks all look-alike objects at once",
                    )
                    .clicked();
            });
            ui.separator();
            let o = &mut s.opts;
            let before_mode = o.mode;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut o.mode, Mode::Along, "Along the path");
                ui.selectable_value(&mut o.mode, Mode::Fill, "Fill the shape");
            });
            if before_mode != o.mode {
                fit_for_mode(o);
            }
            if o.mode == Mode::Along {
                let mut fixed = o.spacing.is_some();
                ui.horizontal(|ui| {
                    ui.label("Spacing");
                    ui.selectable_value(&mut fixed, false, "Even");
                    ui.selectable_value(&mut fixed, true, "Fixed");
                });
                if fixed {
                    let mut d = o.spacing.unwrap_or(if o.by_size { 4.0 } else { 40.0 });
                    let label = if o.by_size && !o.fit {
                        "Gap"
                    } else {
                        "Distance"
                    };
                    number(ui, label, &mut d, -10_000.0..=100_000.0);
                    o.spacing = Some(d);
                    ui.checkbox(&mut o.repeat, "Repeat objects until the path is full")
                        .named("Repeat objects until the path is full");
                } else {
                    o.spacing = None;
                }
                number(ui, "Start (%)", &mut o.start, 0.0..=100.0);
                optional_number(
                    ui,
                    "Only part of the path",
                    "End (%)",
                    &mut o.end,
                    100.0,
                    0.0..=100.0,
                );
                ui.checkbox(&mut o.reverse, "Reverse direction")
                    .named("Reverse direction");
                ui.checkbox(&mut o.follow, "Turn with the path")
                    .named("Turn with the path");
                ui.add_enabled(
                    o.follow,
                    egui::Checkbox::new(&mut o.upright, "Keep upright"),
                )
                .on_hover_text(
                    "Objects that would stand upside down (on the underside of a circle) \
                         are turned half round",
                )
                .named("Keep upright");
                number(ui, "Size at start (%)", &mut o.scale_start, 1.0..=10_000.0);
                number(ui, "Size at end (%)", &mut o.scale_end, 1.0..=10_000.0);
            } else {
                ui.weak("Spreads the objects inside the closed path or area (holes stay empty)");
                optional_number(
                    ui,
                    "Fixed gap",
                    "Gap",
                    &mut o.spacing,
                    4.0,
                    -10_000.0..=100_000.0,
                );
                if o.spacing.is_some() {
                    ui.checkbox(&mut o.repeat, "Repeat objects until the area is full")
                        .named("Repeat objects until the area is full");
                }
                ui.horizontal(|ui| {
                    ui.label("Edge");
                    ui.selectable_value(&mut o.edge, sv::FillEdge::Inside, "Keep inside")
                        .on_hover_text("Every object stays wholly inside the area");
                    ui.selectable_value(&mut o.edge, sv::FillEdge::Overhang, "Allow overhang")
                        .on_hover_text("Only the middles stay inside: objects may stick out");
                });
                number(ui, "Margin", &mut o.margin, 0.0..=100_000.0);
                ui.checkbox(&mut o.no_overlap, "No overlap")
                    .on_hover_text(
                        "Push apart objects whose bounding circles still overlap (they may \
                         end up closer to the edge)",
                    )
                    .named("No overlap");
            }
            ui.add_enabled(
                !o.fit,
                egui::Checkbox::new(&mut o.by_size, "Space by object size"),
            )
            .on_hover_text(
                "Leave room for each object's own size: along a path the spacing is the gap \
                 between the objects' edges, inside a shape large and small objects neither \
                 overlap nor leave holes. Not together with Fit to spacing (all objects the \
                 same size).",
            )
            .on_disabled_hover_text(
                "Switch off Fit to spacing first: it makes all objects the same size, so \
                 there is nothing to space by.",
            )
            .named("Space by object size");
            number(ui, "Extra turn", &mut o.angle, -360.0..=360.0);
            number(ui, "Random turn", &mut o.jitter, 0.0..=180.0);
            ui.separator();
            if o.mode == Mode::Fill {
                ui.checkbox(&mut o.largest_first, "Place largest first")
                    .on_hover_text(
                        "On: the biggest objects get their spots first and the small ones fit \
                         in between (the Order below then only decides which object is used \
                         for each spot when objects are repeated). Off: objects are placed in \
                         the Order chosen below, so the first ones get the best spots.",
                    )
                    .named("Place largest first");
            }
            ui.horizontal(|ui| {
                ui.label("Order");
                egui::ComboBox::from_id_salt("arrange_order")
                    .selected_text(o.order.label())
                    .show_ui(ui, |ui| {
                        for ord in Order::ALL {
                            ui.selectable_value(&mut o.order, ord, ord.label());
                        }
                    })
                    .named("Order");
            });
            ui.checkbox(&mut o.reverse_order, "Reverse order")
                .named("Reverse order");
            ui.horizontal(|ui| {
                ui.label("Seed");
                ui.add_field(egui::DragValue::new(&mut o.seed).range(0..=1_000_000))
                    .on_hover_text(
                        "For the random order, the random turn, the random size and the fill",
                    )
                    .named("Seed");
            });
            ui.add_enabled(
                !o.by_size,
                egui::Checkbox::new(&mut o.fit, "Fit to spacing"),
            )
            .on_disabled_hover_text(
                "Switch off Space by object size first: Fit to spacing makes all objects \
                     the same size, so the two cannot be used together.",
            )
            .on_hover_text(
                "Scale every object so its longer side matches the distance between \
                     neighbours (times Scale). Use it when the objects differ in size and \
                     you want an even result. Off: each object keeps its own size (times Scale).",
            )
            .named("Fit to spacing");
            number(ui, "Scale (%)", &mut o.scale, 1.0..=10_000.0);
            ui.horizontal(|ui| {
                ui.label("Random size (%)");
                ui.add_field(egui::DragValue::new(&mut o.scale_min).range(1.0..=10_000.0))
                    .on_hover_text("Smallest random size, in percent (seeded)")
                    .named("Random size from (%)");
                ui.label("to");
                ui.add_field(egui::DragValue::new(&mut o.scale_max).range(1.0..=10_000.0))
                    .on_hover_text("Largest random size, in percent (100 and 100 = off)")
                    .named("Random size to (%)");
            });
            ui.separator();
            ui.checkbox(&mut o.copy, "Copy instead of move")
                .named("Copy instead of move");
            if s.from_selection {
                // A pixel selection is no layer: there is nothing to hide or delete.
                o.path_after = PathAfter::Keep;
            }
            ui.horizontal(|ui| {
                ui.label("Afterwards");
                ui.add_enabled_ui(!s.from_selection, |ui| {
                    egui::ComboBox::from_id_salt("arrange_path_after")
                        .selected_text(o.path_after.label())
                        .show_ui(ui, |ui| {
                            for a in PathAfter::ALL {
                                ui.selectable_value(&mut o.path_after, a, a.label());
                            }
                        })
                        .response
                        .on_disabled_hover_text(
                            "The area is a pixel selection, not a layer, so there is no path \
                             to hide or delete.",
                        )
                        .named("Afterwards");
                });
            });
            ui.checkbox(&mut s.show_preview, "Preview").named("Preview");
            match &s.preview {
                Some(Ok(plan)) => {
                    let mut t = format!("{} place(s)", plan.placements.len());
                    if plan.left_over > 0 {
                        t.push_str(&format!(", {} object(s) do not fit", plan.left_over));
                    }
                    if plan.skipped > 0 {
                        t.push_str(&format!(", {} left out", plan.skipped));
                    }
                    if plan.overlaps > 0 {
                        t.push_str(&format!(", {} overlap(s)", plan.overlaps));
                    }
                    ui.weak(t);
                    if plan.crowded {
                        ui.colored_label(
                            crate::theme::tokens().warning,
                            "The objects are too large for the area: lower the scale",
                        );
                    }
                }
                Some(Err(e)) => {
                    ui.colored_label(crate::theme::tokens().danger, e);
                }
                None => {}
            }
            let ok = matches!(&s.preview, Some(Ok(p)) if !p.placements.is_empty());
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    apply = ui
                        .add_enabled(ok, crate::dialogshell::primary_button("Apply"))
                        .clicked();
                    cancel = ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked();
                },
            );
        });
    if take_path {
        s.path = app.selected.filter(|&id| app.layer_regions(id).is_ok());
        if s.path.is_none() {
            app.message = Some(
                "Arrange Along Path: the active layer is not a shape or a group of shapes".into(),
            );
        }
        s.from_selection = false;
        s.objects.retain(|&o| Some(o) != s.path);
    }
    if take_objects {
        let order = app.selection_order();
        s.objects = order
            .into_iter()
            .filter(|&o| s.from_selection || Some(o) != s.path)
            .collect();
    }
    app.arrange = Some(s);
    if apply {
        app.apply_arrange_dialog();
    } else if cancel || !open {
        app.cancel_arrange_dialog();
    } else {
        app.arrange_refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_shape(ui: &mut Ui, name: &str, path: nvp_core::SubPath, colour: [u8; 4]) -> LayerId {
        let mut data = ui.vector_style.shape(vec![path]);
        data.fill = Some(Paint::Solid(colour));
        data.stroke = None;
        ui.add_shape_data(name, data);
        ui.selected.expect("selected")
    }

    /// The middle of a layer's shape on the canvas.
    fn centre(ui: &Ui, id: LayerId) -> P {
        sv::bounds(&ui.shape_on_canvas(id).expect("shape"))
            .expect("bounds")
            .center()
    }

    fn icons(ui: &mut Ui, n: usize) -> Vec<LayerId> {
        (0..n)
            .map(|i| {
                let x = 20.0 + (i % 40) as f32 * 12.0;
                let y = 20.0 + (i / 40) as f32 * 12.0;
                let colour = if i % 2 == 0 {
                    [255, 255, 255, 255]
                } else {
                    [40, 200, 230, 255]
                };
                let name = if i % 2 == 0 {
                    format!("Icon white {i}")
                } else {
                    format!("Icon cyan {i}")
                };
                add_shape(ui, &name, sv::rectangle(x, y, x + 6.0, y + 6.0), colour)
            })
            .collect()
    }

    #[test]
    fn names_compare_with_numbers_as_numbers_and_lose_their_number() {
        assert_eq!(natural_cmp("Star 2", "Star 10"), Ordering::Less);
        assert_eq!(natural_cmp("star 10", "Star 9"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "a 1"), Ordering::Less);
        assert_eq!(name_stem("Star white-ice 1398"), "Star white-ice");
        assert_eq!(name_stem("Star-12"), "Star");
        assert_eq!(name_stem("1234"), "1234");
        assert_eq!(first_word("Star white 3"), "Star");
        assert_eq!(first_word(""), "");
    }

    #[test]
    fn objects_go_onto_the_path_evenly_in_one_undo_step_and_cancel_changes_nothing() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 8);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let before_rev = ui.doc.revision();
        let steps = ui.history.len();
        let mut picked = objs.clone();
        picked.push(ring);
        ui.select_layers(&picked, false);
        ui.open_arrange_dialog();
        let s = ui.arrange.as_ref().expect("session");
        assert_eq!(s.path, Some(ring));
        assert_eq!(s.objects.len(), 8);
        assert!(ui.arrange_shows(), "a preview is ready");
        // The preview lives in the display copy only.
        let shown = ui.display_document().expect("display copy");
        assert_eq!(ui.doc.revision(), before_rev);
        let moved = shown.layer(objs[0]).expect("layer").transform;
        assert_ne!(moved, ui.doc.layer(objs[0]).expect("layer").transform);
        ui.cancel_arrange_dialog();
        assert_eq!(ui.doc.revision(), before_rev);
        assert_eq!(ui.history.len(), steps);
        assert!(ui.display_document().is_none());

        let r = ui
            .arrange_along_path(ring, &objs, &ArrangeOptions::default())
            .expect("arranged");
        assert_eq!(r.placed.len(), 8);
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        for &o in &objs {
            let c = centre(&ui, o);
            let r = (c.0 - 300.0).hypot(c.1 - 300.0);
            assert!((r - 100.0).abs() < 1.5, "on the circle: {r}");
        }
        let a = centre(&ui, objs[0]);
        let b = centre(&ui, objs[1]);
        let chord = (a.0 - b.0).hypot(a.1 - b.1);
        assert!((chord - 76.5).abs() < 2.0, "even spacing: {chord}");
        let after: Vec<P> = objs.iter().map(|&o| centre(&ui, o)).collect();
        ui.undo();
        assert!(
            (centre(&ui, objs[0]).0 - 23.0).abs() < 0.6,
            "undo puts them back"
        );
        ui.redo();
        let again: Vec<P> = objs.iter().map(|&o| centre(&ui, o)).collect();
        for (x, y) in after.iter().zip(&again) {
            assert!((x.0 - y.0).abs() < 1e-3 && (x.1 - y.1).abs() < 1e-3);
        }
    }

    #[test]
    fn copies_leave_the_originals_and_the_path_can_be_hidden_or_deleted() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 3);
        let line = nvp_core::SubPath {
            nodes: vec![
                nvp_core::Node::corner(100.0, 400.0),
                nvp_core::Node::corner(400.0, 400.0),
            ],
            closed: false,
        };
        let path = add_shape(&mut ui, "Line", line, [0, 0, 0, 255]);
        let start: Vec<P> = objs.iter().map(|&o| centre(&ui, o)).collect();
        let layers = ui.doc.walk().len();
        let opts = ArrangeOptions {
            copy: true,
            spacing: Some(50.0),
            repeat: true,
            path_after: PathAfter::Hide,
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(path, &objs, &opts).expect("arranged");
        assert_eq!(r.placed.len(), 7, "300 px at 50 px: seven places");
        assert_eq!(r.copies, 7);
        assert_eq!(ui.doc.walk().len(), layers + 7);
        for (o, s) in objs.iter().zip(&start) {
            assert_eq!(centre(&ui, *o), *s, "originals stay");
        }
        assert!(!ui.doc.layer(path).expect("path").visible);
        let last = centre(&ui, r.placed[6]);
        assert!((last.0 - 400.0).abs() < 1.0 && (last.1 - 400.0).abs() < 1.0);
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
        assert!(ui.doc.layer(path).expect("path").visible);
        let opts = ArrangeOptions {
            path_after: PathAfter::Delete,
            ..ArrangeOptions::default()
        };
        ui.arrange_along_path(path, &objs, &opts).expect("arranged");
        assert!(ui.doc.layer(path).is_none());
        ui.undo();
        assert!(ui.doc.layer(path).is_some());
    }

    #[test]
    fn fixed_spacing_reports_what_did_not_fit_and_order_rotation_and_fit_apply() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 6);
        let line = nvp_core::SubPath {
            nodes: vec![
                nvp_core::Node::corner(100.0, 400.0),
                nvp_core::Node::corner(100.0, 500.0),
            ],
            closed: false,
        };
        let path = add_shape(&mut ui, "Down", line, [0, 0, 0, 255]);
        let opts = ArrangeOptions {
            spacing: Some(40.0),
            order: Order::Name,
            reverse_order: true,
            ..ArrangeOptions::default()
        };
        let plan = ui.arrange_plan(path, &objs, &opts).expect("plan");
        assert_eq!(plan.placements.len(), 3);
        assert_eq!(plan.left_over, 3);
        // By name reversed: "Icon white 4" > "Icon white 2" > ... > "Icon cyan 1".
        let first = ui
            .doc
            .layer(plan.placements[0].layer)
            .expect("l")
            .name
            .clone();
        assert_eq!(first, "Icon white 4");
        // Turned with the path: the line goes down, so a 6x6 square turned 90 degrees.
        let t = plan.placements[0].own;
        assert!(
            (t.rotation_degrees() - 90.0).abs() < 1e-3,
            "{}",
            t.rotation_degrees()
        );
        // Fit: longest side = 50 % of the 40 px step.
        let opts = ArrangeOptions {
            spacing: Some(40.0),
            fit: true,
            scale: 50.0,
            follow: false,
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(path, &objs, &opts).expect("arranged");
        let b = sv::bounds(&ui.shape_on_canvas(r.placed[0]).expect("shape")).expect("b");
        assert!((b.width() - 20.0).abs() < 0.2, "{}", b.width());
        assert_eq!(r.left_over, 3);
        assert!(r.summary().contains("did not fit"));
    }

    #[test]
    fn random_order_and_turn_follow_the_seed() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 12);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let opts = |seed| ArrangeOptions {
            order: Order::Random,
            jitter: 30.0,
            seed,
            ..ArrangeOptions::default()
        };
        let a = ui.arrange_plan(ring, &objs, &opts(3)).expect("plan");
        let b = ui.arrange_plan(ring, &objs, &opts(3)).expect("plan");
        let c = ui.arrange_plan(ring, &objs, &opts(4)).expect("plan");
        assert_eq!(a, b);
        assert_ne!(a, c);
        let mut ids: Vec<LayerId> = a.placements.iter().map(|p| p.layer).collect();
        ids.sort_by_key(|i| i.0);
        let mut want = objs.clone();
        want.sort_by_key(|i| i.0);
        assert_eq!(ids, want, "every object exactly once");
        // By colour: the white ones (hue 0, light) come after the cyan ones? Hue 0 < 190, so
        // the white ones (saturation 0, hue 0) come first.
        let p = ui
            .arrange_plan(
                ring,
                &objs,
                &ArrangeOptions {
                    order: Order::Colour,
                    ..ArrangeOptions::default()
                },
            )
            .expect("plan");
        let firsts: Vec<[u8; 4]> = p.placements[..6]
            .iter()
            .filter_map(|pl| ui.layer_colour(pl.layer))
            .collect();
        assert!(firsts.iter().all(|c| *c == [255, 255, 255, 255]));
    }

    #[test]
    fn fill_mode_spreads_the_objects_inside_a_closed_shape() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 30);
        let disc = add_shape(
            &mut ui,
            "Disc",
            sv::ellipse(300.0, 300.0, 150.0, 150.0),
            [0, 0, 0, 255],
        );
        let opts = ArrangeOptions {
            mode: Mode::Fill,
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(disc, &objs, &opts).expect("filled");
        assert_eq!(r.placed.len(), 30);
        for &o in &objs {
            let c = centre(&ui, o);
            assert!((c.0 - 300.0).hypot(c.1 - 300.0) < 150.0);
        }
        // An open line cannot be filled.
        let line = nvp_core::SubPath {
            nodes: vec![
                nvp_core::Node::corner(0.0, 0.0),
                nvp_core::Node::corner(10.0, 0.0),
            ],
            closed: false,
        };
        let open = add_shape(&mut ui, "Line", line, [0, 0, 0, 255]);
        assert!(ui.arrange_plan(open, &objs, &opts).is_err());
    }

    fn line(ui: &mut Ui, name: &str, a: P, b: P) -> LayerId {
        let path = nvp_core::SubPath {
            nodes: vec![
                nvp_core::Node::corner(a.0, a.1),
                nvp_core::Node::corner(b.0, b.1),
            ],
            closed: false,
        };
        add_shape(ui, name, path, [0, 0, 0, 255])
    }

    #[test]
    fn fit_to_spacing_and_space_by_size_exclude_each_other() {
        let mut o = ArrangeOptions {
            by_size: true,
            mode: Mode::Fill,
            ..ArrangeOptions::default()
        };
        fit_for_mode(&mut o);
        assert!(
            !o.fit && o.by_size,
            "switching to Fill keeps by-size, no fit"
        );
        assert!(ArrangeOptions::default().largest_first);
    }

    #[test]
    fn switching_to_fill_ticks_fit_to_spacing_and_back() {
        let mut o = ArrangeOptions::default();
        assert!(!o.fit);
        o.mode = Mode::Fill;
        fit_for_mode(&mut o);
        assert!(o.fit && (o.scale - 80.0).abs() < 1e-6);
        o.mode = Mode::Along;
        fit_for_mode(&mut o);
        assert!(!o.fit && (o.scale - 100.0).abs() < 1e-6);
        // A scale the person chose is left alone.
        o.scale = 55.0;
        o.mode = Mode::Fill;
        fit_for_mode(&mut o);
        assert!((o.scale - 55.0).abs() < 1e-6);
    }

    #[test]
    fn fit_makes_unequal_objects_the_same_size_in_fill_mode() {
        let mut ui = Ui::new();
        let objs: Vec<LayerId> = (0..12)
            .map(|i| {
                let side = 4.0 + (i % 4) as f32 * 6.0;
                let x = 20.0 + i as f32 * 30.0;
                add_shape(
                    &mut ui,
                    &format!("Box {i}"),
                    sv::rectangle(x, 20.0, x + side, 20.0 + side),
                    [200, 50, 50, 255],
                )
            })
            .collect();
        let disc = add_shape(
            &mut ui,
            "Disc",
            sv::ellipse(300.0, 300.0, 120.0, 120.0),
            [0, 0, 0, 255],
        );
        let mut opts = ArrangeOptions {
            mode: Mode::Fill,
            ..ArrangeOptions::default()
        };
        fit_for_mode(&mut opts);
        ui.arrange_along_path(disc, &objs, &opts).expect("filled");
        let sides: Vec<f32> = objs
            .iter()
            .map(|&o| {
                let b = sv::bounds(&ui.shape_on_canvas(o).expect("shape")).expect("b");
                b.width().max(b.height())
            })
            .collect();
        let (lo, hi) = sides
            .iter()
            .fold((f32::MAX, 0.0f32), |(l, h), &v| (l.min(v), h.max(v)));
        assert!(hi - lo < 0.5, "equal sizes after fitting: {sides:?}");
    }

    #[test]
    fn fixed_spacing_places_objects_at_the_distance_and_stops_at_the_end() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 4);
        let path = line(&mut ui, "Line", (100.0, 400.0), (300.0, 400.0));
        let steps = ui.history.len();
        let opts = ArrangeOptions {
            spacing: Some(60.0),
            follow: false,
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(path, &objs, &opts).expect("ok");
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(r.left_over, 0);
        for (i, &o) in objs.iter().enumerate() {
            let c = centre(&ui, o);
            assert!((c.0 - (100.0 + 60.0 * i as f32)).abs() < 0.5, "{c:?}");
            assert!((c.1 - 400.0).abs() < 0.5);
        }
        ui.undo();
        assert_eq!(ui.history.len(), steps);
        let opts = ArrangeOptions {
            spacing: Some(120.0),
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(path, &objs, &opts).expect("ok");
        assert_eq!(r.placed.len(), 2, "0 and 120 fit, 240 is past the end");
        assert_eq!(r.left_over, 2);
    }

    #[test]
    fn copy_mode_is_one_undo_step_and_selects_the_copies() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 5);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let start: Vec<P> = objs.iter().map(|&o| centre(&ui, o)).collect();
        let layers = ui.doc.walk().len();
        let steps = ui.history.len();
        let opts = ArrangeOptions {
            copy: true,
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(ring, &objs, &opts).expect("ok");
        assert_eq!(r.copies, 5);
        assert_eq!(ui.doc.walk().len(), layers + 5);
        assert_eq!(ui.history.len(), steps + 1);
        for (o, s) in objs.iter().zip(&start) {
            assert_eq!(centre(&ui, *o), *s);
        }
        let mut sel = ui.selection();
        sel.sort_by_key(|i| i.0);
        let mut want = r.placed.clone();
        want.sort_by_key(|i| i.0);
        assert_eq!(sel, want, "the copies are selected");
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
        assert_eq!(ui.history.len(), steps);
        ui.redo();
        assert_eq!(ui.doc.walk().len(), layers + 5);
    }

    #[test]
    fn every_order_gives_its_own_sequence_and_reverse_flips_it() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 6);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let seq = |ui: &Ui, order, rev, picked: &[LayerId]| -> Vec<LayerId> {
            let o = ArrangeOptions {
                order,
                reverse_order: rev,
                ..ArrangeOptions::default()
            };
            ui.arrange_plan(ring, picked, &o)
                .expect("plan")
                .placements
                .iter()
                .map(|p| p.layer)
                .collect()
        };
        assert_eq!(seq(&ui, Order::Layers, false, &objs), objs);
        let mut rev = objs.clone();
        rev.reverse();
        assert_eq!(seq(&ui, Order::Layers, true, &objs), rev);
        let shuffled = vec![objs[3], objs[0], objs[5], objs[1], objs[4], objs[2]];
        assert_eq!(seq(&ui, Order::Selection, false, &shuffled), shuffled);
        // "Icon cyan 1, 3, 5" sort before "Icon white 0, 2, 4"; numbers count as numbers.
        let by_name = seq(&ui, Order::Name, false, &shuffled);
        assert_eq!(
            by_name,
            vec![objs[1], objs[3], objs[5], objs[0], objs[2], objs[4]]
        );
        // White (hue 0) before cyan.
        let by_colour = seq(&ui, Order::Colour, false, &objs);
        assert!(by_colour[..3].iter().all(|id| objs[0].0 % 2 == id.0 % 2));
        let a = seq(&ui, Order::Random, false, &objs);
        assert_eq!(a, seq(&ui, Order::Random, false, &objs));
        let mut sorted = a.clone();
        sorted.sort_by_key(|i| i.0);
        let mut all = objs.clone();
        all.sort_by_key(|i| i.0);
        assert_eq!(sorted, all);
    }

    #[test]
    fn after_apply_with_the_path_hidden_the_new_objects_are_selected_and_can_be_grouped() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 6);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let mut picked = objs.clone();
        picked.push(ring);
        ui.select_layers(&picked, false);
        ui.open_arrange_dialog();
        ui.arrange.as_mut().expect("s").opts.path_after = PathAfter::Hide;
        ui.apply_arrange_dialog();
        assert!(ui.arrange.is_none(), "{:?}", ui.message);
        assert!(!ui.doc.layer(ring).expect("ring").visible);
        let mut sel = ui.selection();
        sel.sort_by_key(|i| i.0);
        let mut want = objs.clone();
        want.sort_by_key(|i| i.0);
        assert_eq!(sel, want, "exactly the arranged objects");
        let steps = ui.history.len();
        ui.group_selection();
        assert_eq!(ui.history.len(), steps + 1, "Ctrl+G made a group");
        let g = ui.selected.expect("group");
        assert_eq!(ui.doc.layer(g).expect("g").children.len(), 6);
    }

    /// 500 objects: the preview must follow option changes at interactive speed.
    #[test]
    fn five_hundred_objects_keep_the_preview_responsive() {
        let mut ui = Ui::new();
        let objs: Vec<LayerId> = (0..500)
            .map(|i| {
                let side = 4.0 + (i % 5) as f32 * 2.0;
                let x = 10.0 + (i % 25) as f32 * 14.0;
                let y = 10.0 + (i / 25) as f32 * 14.0;
                add_shape(
                    &mut ui,
                    &format!("Dot {i}"),
                    sv::rectangle(x, y, x + side, y + side),
                    [255, 255, 255, 255],
                )
            })
            .collect();
        let disc = add_shape(
            &mut ui,
            "Disc",
            sv::ellipse(500.0, 500.0, 300.0, 300.0),
            [0, 0, 0, 255],
        );
        let mut picked = objs.clone();
        picked.push(disc);
        ui.select_layers(&picked, false);
        ui.open_arrange_dialog();
        let mut worst = std::time::Duration::ZERO;
        for i in 0..8 {
            {
                let s = ui.arrange.as_mut().expect("session");
                s.opts.mode = Mode::Fill;
                s.opts.fit = true;
                s.opts.scale = 60.0 + i as f32 * 5.0;
            }
            let t = std::time::Instant::now();
            ui.arrange_refresh();
            assert!(ui.display_document().is_some());
            worst = worst.max(t.elapsed());
        }
        // Unchanged options: the cached plan is reused.
        let gen_before = ui.arrange.as_ref().expect("s").shown_gen;
        ui.arrange_refresh();
        assert_eq!(ui.arrange.as_ref().expect("s").shown_gen, gen_before);
        eprintln!("500 objects: slowest preview refresh {worst:?}");
        assert!(worst.as_millis() < 2000, "{worst:?}");
    }

    #[test]
    fn bad_input_is_refused_and_groups_and_text_follow_their_transform() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 2);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        // Not a shape as the path, no objects, locked objects, NaN numbers.
        let pixel = ui.doc.roots()[0];
        assert!(
            ui.arrange_plan(pixel, &objs, &ArrangeOptions::default())
                .is_err()
        );
        assert!(
            ui.arrange_plan(ring, &[], &ArrangeOptions::default())
                .is_err()
        );
        assert!(
            ui.arrange_plan(ring, &[ring], &ArrangeOptions::default())
                .is_err()
        );
        let nan = ArrangeOptions {
            start: f32::NAN,
            ..ArrangeOptions::default()
        };
        assert!(ui.arrange_plan(ring, &objs, &nan).is_err());
        ui.doc.layer_mut(objs[0]).expect("l").locked = true;
        let plan = ui
            .arrange_plan(ring, &objs, &ArrangeOptions::default())
            .expect("plan");
        assert_eq!((plan.placements.len(), plan.skipped), (1, 1));
        ui.doc.layer_mut(objs[0]).expect("l").locked = false;
        // A group moves as one with its transform.
        ui.select_layers(&objs, false);
        ui.group_selection();
        let group = ui.selected.expect("group");
        let r = ui
            .arrange_along_path(ring, &[group], &ArrangeOptions::default())
            .expect("arranged");
        assert_eq!(r.placed, vec![group]);
        let b = ui.canvas_bounds(group).expect("bounds");
        let c = b.center();
        // The ellipse's outline starts at its top.
        assert!(
            (c.0 - 300.0).abs() < 2.0 && (c.1 - 200.0).abs() < 2.0,
            "{c:?}"
        );
    }

    #[test]
    fn select_similar_finds_look_alikes_by_name_word_colour_and_kind() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 10);
        let star = add_shape(
            &mut ui,
            "Star",
            sv::star(300.0, 300.0, 100.0, 40.0, 5, 0.0),
            [255, 255, 255, 255],
        );
        ui.select_only(objs[0]);
        assert_eq!(ui.select_similar(SimilarBy::Name), 5);
        assert!(ui.selection().iter().all(|&id| {
            ui.doc
                .layer(id)
                .is_some_and(|l| l.name.starts_with("Icon white"))
        }));
        assert_eq!(ui.selected, Some(objs[0]), "the active layer stays active");
        ui.select_only(objs[0]);
        assert_eq!(ui.select_similar(SimilarBy::FirstWord), 10);
        ui.select_only(objs[0]);
        assert_eq!(
            ui.select_similar(SimilarBy::Colour),
            6,
            "five white icons and the star"
        );
        ui.select_only(star);
        // Kind: every shape (the background is a pixel layer).
        assert_eq!(ui.select_similar(SimilarBy::Kind), 11);
        ui.doc.layer_mut(objs[2]).expect("l").locked = true;
        ui.select_only(objs[0]);
        assert_eq!(
            ui.select_similar(SimilarBy::Name),
            4,
            "locked layers are left out"
        );
        // Then the path guess: the star is the odd one out.
        ui.toggle_selected(star);
        ui.select_only(star);
        ui.select_similar(SimilarBy::Colour);
        let (path, objects) = ui.arrange_guess();
        assert_eq!(path, Some(star));
        assert_eq!(objects.len(), 4);
        // Two shapes, the star picked first: the larger one is the path.
        ui.select_layers(&[star, objs[1]], false);
        assert_eq!(ui.arrange_guess(), (Some(star), vec![objs[1]]));
    }

    /// A wallpaper-like document: 1400 small shapes and a star. Preview and Apply must be
    /// quick and Apply one undo step.
    #[test]
    fn fourteen_hundred_objects_preview_and_apply_quickly_as_one_step() {
        let mut ui = Ui::new();
        ui.doc.layer_mut(ui.doc.roots()[0]).expect("bg").name = "Background".into();
        let objs: Vec<LayerId> = (0..1400)
            .map(|i| {
                let x = 10.0 + (i % 50) as f32 * 9.0;
                let y = 10.0 + (i / 50) as f32 * 9.0;
                let mut data = ui
                    .vector_style
                    .shape(vec![sv::star(x, y, 4.0, 2.0, 5, 0.0)]);
                data.fill = Some(Paint::Solid([255, 255, 255, 255]));
                data.stroke = None;
                ui.add_shape_data(&format!("Star white {i}"), data);
                ui.selected.expect("shape")
            })
            .collect();
        let star = add_shape(
            &mut ui,
            "Star",
            sv::star(600.0, 500.0, 400.0, 160.0, 5, 0.0),
            [0, 0, 0, 255],
        );
        ui.select_only(objs[0]);
        assert_eq!(ui.select_similar(SimilarBy::Name), 1400);
        ui.toggle_selected(star);
        let t = std::time::Instant::now();
        ui.open_arrange_dialog();
        let shown = ui.display_document();
        let preview = t.elapsed();
        assert!(shown.is_some());
        let s = ui.arrange.as_ref().expect("session");
        assert_eq!(s.path, Some(star));
        assert_eq!(s.objects.len(), 1400);
        let steps = ui.history.len();
        let t = std::time::Instant::now();
        ui.apply_arrange_dialog();
        let apply = t.elapsed();
        assert!(ui.arrange.is_none(), "{:?}", ui.message);
        assert_eq!(ui.history.len(), steps + 1);
        let moved = centre(&ui, objs[0]);
        assert!((moved.0 - 10.0).hypot(moved.1 - 10.0) > 50.0, "{moved:?}");
        let star_data = ui.shape_on_canvas(star).expect("star");
        let d = sv::distance_to_outline(&star_data, moved).expect("d").0;
        assert!(d < 1.0, "on the star's outline: {d}");
        eprintln!("1400 objects: preview {preview:?}, apply {apply:?}");
        assert!(preview.as_secs_f32() < 10.0 && apply.as_secs_f32() < 30.0);
        let t = std::time::Instant::now();
        ui.undo();
        eprintln!("undo {:?}", t.elapsed());
        assert_eq!(ui.history.len(), steps);
        let c = centre(&ui, objs[0]);
        assert!(
            (c.0 - 10.0).abs() < 1.0 && (c.1 - 10.0).abs() < 1.0,
            "{c:?}"
        );
    }

    #[test]
    fn a_pixel_selection_is_filled_without_drawing_a_shape() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 40);
        let (w, h) = ui.doc.canvas_size();
        ui.doc.set_selection(Some(nvp_core::TiledMask::ellipse(
            w, h, 300.0, 200.0, 600.0, 500.0,
        )));
        ui.select_layers(&objs, false);
        ui.open_arrange_dialog();
        let s = ui.arrange.as_ref().expect("session");
        assert!(
            s.from_selection,
            "no shape stands out: the selection is the area"
        );
        assert_eq!(s.objects.len(), 40, "every selected layer is an object");
        ui.arrange.as_mut().expect("s").opts.mode = Mode::Fill;
        ui.arrange_refresh();
        assert!(
            ui.arrange_shows(),
            "{:?}",
            ui.arrange.as_ref().map(|s| &s.preview)
        );
        let steps = ui.history.len();
        ui.apply_arrange_dialog();
        assert!(ui.arrange.is_none(), "{:?}", ui.message);
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        for &o in &objs {
            let c = centre(&ui, o);
            let (dx, dy) = ((c.0 - 450.0) / 150.0, (c.1 - 350.0) / 150.0);
            assert!(
                dx * dx + dy * dy < 1.0,
                "inside the selected ellipse: {c:?}"
            );
        }
        // Without a selection the source reports why.
        ui.doc.set_selection(None);
        assert!(ui.selection_regions().is_err());
        assert!(
            ui.arrange_from(Source::Selection, &objs, &ArrangeOptions::default())
                .is_err()
        );
    }

    #[test]
    fn a_group_of_shapes_and_a_compound_shape_with_a_hole_are_one_area() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 40);
        let a = add_shape(
            &mut ui,
            "Left disc",
            sv::ellipse(200.0, 400.0, 80.0, 80.0),
            [0, 0, 0, 255],
        );
        let b = add_shape(
            &mut ui,
            "Right disc",
            sv::ellipse(600.0, 400.0, 80.0, 80.0),
            [0, 0, 0, 255],
        );
        ui.select_layers(&[a, b], false);
        ui.group_selection();
        let group = ui.selected.expect("group");
        let opts = ArrangeOptions {
            mode: Mode::Fill,
            ..ArrangeOptions::default()
        };
        ui.arrange_along_path(group, &objs, &opts).expect("filled");
        let (mut left, mut right) = (0, 0);
        for &o in &objs {
            let c = centre(&ui, o);
            if (c.0 - 200.0).hypot(c.1 - 400.0) < 80.0 {
                left += 1;
            } else if (c.0 - 600.0).hypot(c.1 - 400.0) < 80.0 {
                right += 1;
            } else {
                panic!("outside both discs: {c:?}");
            }
        }
        assert!(left >= 12 && right >= 12, "{left} / {right}");
        // A group holding objects never moves the path itself; the shapes in it are left out.
        let plan = ui.arrange_plan(group, &[a, objs[0]], &opts).expect("plan");
        assert_eq!((plan.placements.len(), plan.skipped), (1, 1));
        // A compound shape (ring) keeps its hole empty.
        let mut ring = ui.vector_style.shape(vec![
            sv::ellipse(400.0, 900.0, 200.0, 200.0),
            sv::ellipse(400.0, 900.0, 100.0, 100.0),
        ]);
        ring.fill_rule = nvp_core::vector::FillRule::EvenOdd;
        ring.fill = Some(Paint::Solid([0, 0, 0, 255]));
        ui.add_shape_data("Ring", ring);
        let ring = ui.selected.expect("ring");
        ui.undo();
        ui.redo();
        let plan = ui.arrange_plan(ring, &objs, &opts).expect("plan");
        for p in &plan.placements {
            let r = (p.at.0 - 400.0).hypot(p.at.1 - 900.0);
            assert!(r > 100.0 && r < 200.0, "{r}");
        }
    }

    #[test]
    fn fill_by_size_keeps_big_and_small_objects_apart_inside_the_area() {
        let mut ui = Ui::new();
        let objs: Vec<LayerId> = (0..30)
            .map(|i| {
                let side = if i % 5 == 0 { 40.0 } else { 10.0 };
                let x = 20.0 + i as f32 * 45.0;
                add_shape(
                    &mut ui,
                    &format!("Box {i}"),
                    sv::rectangle(x, 20.0, x + side, 20.0 + side),
                    [200, 50, 50, 255],
                )
            })
            .collect();
        let disc = add_shape(
            &mut ui,
            "Disc",
            sv::ellipse(500.0, 500.0, 250.0, 250.0),
            [0, 0, 0, 255],
        );
        let opts = ArrangeOptions {
            mode: Mode::Fill,
            by_size: true,
            no_overlap: true,
            ..ArrangeOptions::default()
        };
        let plan = ui.arrange_plan(disc, &objs, &opts).expect("plan");
        assert_eq!(plan.overlaps, 0);
        assert!(!plan.crowded);
        ui.arrange_along_path(disc, &objs, &opts).expect("filled");
        let boxes: Vec<nvp_core::Rect> = objs
            .iter()
            .map(|&o| sv::bounds(&ui.shape_on_canvas(o).expect("shape")).expect("b"))
            .collect();
        for (i, a) in boxes.iter().enumerate() {
            // Wholly inside the disc (corners within the radius, a pixel for the polygon).
            for c in [(a.x0, a.y0), (a.x1, a.y0), (a.x0, a.y1), (a.x1, a.y1)] {
                assert!((c.0 - 500.0).hypot(c.1 - 500.0) <= 251.0, "{c:?}");
            }
            for b in &boxes[i + 1..] {
                let apart = a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0;
                assert!(apart, "boxes overlap: {a:?} {b:?}");
            }
        }
        // Overhang: middles inside, but objects may reach over the edge; a margin keeps room.
        let over = ArrangeOptions {
            edge: sv::FillEdge::Overhang,
            ..opts.clone()
        };
        let plan = ui.arrange_plan(disc, &objs, &over).expect("plan");
        assert!(
            plan.placements
                .iter()
                .all(|p| (p.at.0 - 500.0).hypot(p.at.1 - 500.0) < 250.0)
        );
        let margin = ArrangeOptions {
            margin: 40.0,
            ..opts.clone()
        };
        let plan = ui.arrange_plan(disc, &objs, &margin).expect("plan");
        assert!(
            plan.placements
                .iter()
                .all(|p| (p.at.0 - 500.0).hypot(p.at.1 - 500.0) < 215.0)
        );
        // Too big for the area: crowded is reported.
        let big = ArrangeOptions {
            scale: 1000.0,
            ..opts.clone()
        };
        assert!(ui.arrange_plan(disc, &objs, &big).expect("plan").crowded);
    }

    #[test]
    fn a_fixed_gap_with_repeat_fills_the_area_with_copies() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 3);
        let disc = add_shape(
            &mut ui,
            "Disc",
            sv::ellipse(500.0, 500.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let layers = ui.doc.walk().len();
        let opts = ArrangeOptions {
            mode: Mode::Fill,
            by_size: true,
            spacing: Some(4.0),
            repeat: true,
            ..ArrangeOptions::default()
        };
        let r = ui.arrange_along_path(disc, &objs, &opts).expect("filled");
        // 6 x 6 icons (circle radius 4.2) with 4 px gaps: a few hundred in a radius-100 disc.
        assert!(r.placed.len() > 100, "{}", r.placed.len());
        assert_eq!(r.copies, r.placed.len() - 3);
        assert_eq!(ui.doc.walk().len(), layers + r.copies);
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
    }

    #[test]
    fn along_by_size_range_upright_ramp_and_random_size() {
        let mut ui = Ui::new();
        let objs: Vec<LayerId> = (0..4)
            .map(|i| {
                let side = if i % 2 == 0 { 10.0 } else { 30.0 };
                let x = 20.0 + i as f32 * 40.0;
                add_shape(
                    &mut ui,
                    &format!("Box {i}"),
                    sv::rectangle(x, 20.0, x + side, 20.0 + side),
                    [200, 50, 50, 255],
                )
            })
            .collect();
        let path = line(&mut ui, "Line", (100.0, 400.0), (400.0, 400.0));
        // Gaps of 5 px between the edges.
        let opts = ArrangeOptions {
            by_size: true,
            spacing: Some(5.0),
            follow: false,
            ..ArrangeOptions::default()
        };
        let plan = ui.arrange_plan(path, &objs, &opts).expect("plan");
        let xs: Vec<f32> = plan.placements.iter().map(|p| p.at.0).collect();
        // 10 / 30 / 10 / 30 wide: middles 100, 125, 150, 175.
        for (x, want) in xs.iter().zip([100.0, 125.0, 150.0, 175.0]) {
            assert!((x - want).abs() < 1e-3, "{xs:?}");
        }
        // Only the first half of the line, evenly.
        let opts = ArrangeOptions {
            end: Some(50.0),
            ..ArrangeOptions::default()
        };
        let plan = ui.arrange_plan(path, &objs, &opts).expect("plan");
        assert!((plan.placements[3].at.0 - 250.0).abs() < 1e-3);
        let bad = ArrangeOptions {
            start: 60.0,
            end: Some(50.0),
            ..ArrangeOptions::default()
        };
        assert!(ui.arrange_plan(path, &objs, &bad).is_err());
        // Size from 100 % to 300 % along the line.
        let opts = ArrangeOptions {
            scale_start: 100.0,
            scale_end: 300.0,
            follow: false,
            ..ArrangeOptions::default()
        };
        let plan = ui.arrange_plan(path, &objs, &opts).expect("plan");
        let s_last = plan.placements[3].own.scale().0;
        assert!((s_last - 3.0).abs() < 1e-3, "{s_last}");
        // A line walked to the left with upright: no object upside down.
        let back = line(&mut ui, "Back", (400.0, 600.0), (100.0, 600.0));
        let opts = ArrangeOptions {
            upright: true,
            ..ArrangeOptions::default()
        };
        let plan = ui.arrange_plan(back, &objs, &opts).expect("plan");
        assert!(
            plan.placements
                .iter()
                .all(|p| p.own.rotation_degrees().abs() < 1e-3)
        );
        // Random sizes between 50 and 150 %: seeded and within range.
        let opts = ArrangeOptions {
            scale_min: 50.0,
            scale_max: 150.0,
            follow: false,
            ..ArrangeOptions::default()
        };
        let a = ui.arrange_plan(path, &objs, &opts).expect("plan");
        assert_eq!(a, ui.arrange_plan(path, &objs, &opts).expect("plan"));
        let sizes: Vec<f32> = a.placements.iter().map(|p| p.own.scale().0).collect();
        assert!(sizes.iter().all(|s| (0.5..=1.5).contains(s)), "{sizes:?}");
        assert!(sizes.windows(2).any(|w| (w[0] - w[1]).abs() > 1e-3));
        // Hostile numbers are refused.
        for bad in [
            ArrangeOptions {
                scale_min: 0.0,
                ..ArrangeOptions::default()
            },
            ArrangeOptions {
                scale_end: f32::NAN,
                ..ArrangeOptions::default()
            },
            ArrangeOptions {
                margin: -1.0,
                ..ArrangeOptions::default()
            },
            ArrangeOptions {
                end: Some(f32::INFINITY),
                ..ArrangeOptions::default()
            },
        ] {
            assert!(ui.arrange_plan(path, &objs, &bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_move_tools_frame_is_hidden_while_the_preview_shows() {
        let mut ui = Ui::new();
        let objs = icons(&mut ui, 6);
        let ring = add_shape(
            &mut ui,
            "Ring",
            sv::ellipse(300.0, 300.0, 100.0, 100.0),
            [0, 0, 0, 255],
        );
        let mut picked = objs.clone();
        picked.push(ring);
        ui.select_layers(&picked, false);
        assert!(!ui.arrange_shows());
        ui.open_arrange_dialog();
        assert!(ui.arrange_shows(), "mover::draw_frame returns early");
        ui.arrange.as_mut().expect("s").show_preview = false;
        assert!(!ui.arrange_shows(), "preview off: the frame is drawn again");
        ui.cancel_arrange_dialog();
        assert!(!ui.arrange_shows());
    }

    /// 1500 objects of mixed sizes: Fill by size with no overlap must follow option changes at
    /// interactive speed (the plan is cached; only a changed option works it out again).
    #[test]
    fn fifteen_hundred_objects_fill_by_size_stays_responsive() {
        let mut ui = Ui::new();
        let objs: Vec<LayerId> = (0..1500)
            .map(|i| {
                let side = 3.0 + (i % 4) as f32 * 2.0;
                let x = 10.0 + (i % 50) as f32 * 12.0;
                let y = 10.0 + (i / 50) as f32 * 12.0;
                let mut data = ui
                    .vector_style
                    .shape(vec![sv::rectangle(x, y, x + side, y + side)]);
                data.fill = Some(Paint::Solid([255, 255, 255, 255]));
                data.stroke = None;
                ui.add_shape_data(&format!("Star white {i}"), data);
                ui.selected.expect("shape")
            })
            .collect();
        let star = add_shape(
            &mut ui,
            "Star",
            sv::star(900.0, 700.0, 600.0, 260.0, 5, 0.0),
            [0, 0, 0, 255],
        );
        ui.select_only(objs[0]);
        ui.select_similar(SimilarBy::Name);
        ui.toggle_selected(star);
        ui.open_arrange_dialog();
        let mut worst = std::time::Duration::ZERO;
        for (i, scale) in [100.0, 110.0, 120.0].into_iter().enumerate() {
            {
                let s = ui.arrange.as_mut().expect("session");
                s.opts.mode = Mode::Fill;
                s.opts.fit = false;
                s.opts.by_size = true;
                s.opts.no_overlap = i > 0;
                s.opts.scale = scale;
            }
            let t = std::time::Instant::now();
            ui.arrange_refresh();
            assert!(ui.display_document().is_some());
            worst = worst.max(t.elapsed());
        }
        let plan = ui
            .arrange
            .as_ref()
            .and_then(|s| s.preview.clone())
            .expect("plan")
            .expect("ok");
        assert_eq!(plan.placements.len(), 1500);
        let gen_before = ui.arrange.as_ref().expect("s").shown_gen;
        ui.arrange_refresh();
        assert_eq!(ui.arrange.as_ref().expect("s").shown_gen, gen_before);
        eprintln!("1500 objects, fill by size: slowest preview refresh {worst:?}");
        // Generous: debug build on a busy machine; release is far quicker.
        assert!(worst.as_secs_f32() < 20.0, "{worst:?}");
    }

    /// A real drawing (path in `NVP_ARRANGE_SVG`, nothing is written): every "Star ..." layer
    /// arranged along a star, timed. `cargo test -p nvp-ui --lib real_drawing -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore]
    fn real_drawing_with_many_objects_arranges_quickly() {
        let Ok(file) = std::env::var("NVP_ARRANGE_SVG") else {
            return;
        };
        let mut ui = Ui::new();
        let t = std::time::Instant::now();
        ui.open_any(std::path::Path::new(&file)).expect("opened");
        eprintln!("opened in {:?}", t.elapsed());
        let first = ui
            .doc
            .walk()
            .into_iter()
            .find(|&id| {
                ui.doc
                    .layer(id)
                    .is_some_and(|l| l.name.starts_with("Star white"))
            })
            .expect("an Star layer");
        let (w, h) = ui.doc.canvas_size();
        let star = add_shape(
            &mut ui,
            "Star",
            sv::star(
                w as f32 / 2.0,
                h as f32 / 2.0,
                h as f32 * 0.45,
                h as f32 * 0.18,
                5,
                0.0,
            ),
            [0, 0, 0, 255],
        );
        ui.select_only(first);
        let n = ui.select_similar(SimilarBy::FirstWord);
        ui.toggle_selected(star);
        let t = std::time::Instant::now();
        ui.open_arrange_dialog();
        let plan_time = t.elapsed();
        let t = std::time::Instant::now();
        let shown = ui.display_document();
        let copy_time = t.elapsed();
        assert!(shown.is_some());
        let s = ui.arrange.as_ref().expect("session");
        assert_eq!(s.path, Some(star));
        for (label, fill) in [("along", false), ("fill", true)] {
            if let Some(s) = ui.arrange.as_mut() {
                s.opts.mode = if fill { Mode::Fill } else { Mode::Along };
            }
            let t = std::time::Instant::now();
            ui.arrange_refresh();
            eprintln!("{label}: plan again {:?}", t.elapsed());
        }
        if let Some(s) = ui.arrange.as_mut() {
            s.opts.mode = Mode::Along;
        }
        ui.arrange_refresh();
        let steps = ui.history.len();
        let t = std::time::Instant::now();
        ui.apply_arrange_dialog();
        let apply = t.elapsed();
        assert_eq!(ui.history.len(), steps + 1, "{:?}", ui.message);
        let t = std::time::Instant::now();
        ui.undo();
        let undo = t.elapsed();
        eprintln!(
            "{n} objects: plan {plan_time:?}, display copy {copy_time:?}, apply {apply:?}, undo {undo:?}"
        );
    }
}
