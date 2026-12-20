//! The pictures of the detail render drawn in tiles, kept in a cache and made on a worker thread
//!
//! `detail::pictures_with` draws every shape and text of the view in one go on the calling
//! thread; for a big document that blocked the window for a tenth of a second or more on every
//! pan, zoom and edit. Here the same pictures are made:
//!
//! - in TILES of [`TILE`] x [`TILE`] pixels of a grid that does not move when the view is moved
//!   by whole pixels ([`split_camera`]), so a pan only draws the tiles that came into view;
//! - kept in a CACHE per layer, keyed by what the layer draws (its content, its transform and the
//!   camera without its whole pixels), so an edit draws again only the layers it changed; the
//!   cache holds at most [`KEEP_BYTES`] and forgets the tiles used longest ago;
//! - on a WORKER thread ([`Worker`]): every request carries a generation number, a newer request
//!   stops the one being drawn (tiles already drawn stay in the cache), and only the result of
//!   the newest request is ever handed out.
//!
//! Shapes and plain text (filled glyph outlines) are tiled. Text with an outline or a shadow,
//! tables and picture frames are drawn as one picture of the whole view (their renderers draw a
//! picture of a target, and a picture frame reduces its whole picture first, which would be
//! repeated for every tile), kept while the view stays exactly the same.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use nvp_core::{Document, LayerId, Transform};
use nvp_gpu::{DetailPicture, DetailPiece, DetailView};

/// Side of a tile, in target pixels.
pub const TILE: i32 = 512;

/// The most memory the cached tiles may take.
pub const KEEP_BYTES: usize = 192 * 1024 * 1024;

/// A camera's offset is rounded to this fraction of a pixel, so that the same view moved by
/// whole pixels gives exactly the same grid (the offset is worked out in `f32`).
const FRACTION_STEPS: f32 = 256.0;

/// What a cached tile costs besides its pixels (an estimate, so that empty tiles count too).
const TILE_OVERHEAD: usize = 64;

/// `camera` split into a grid camera, whose offset is less than a pixel (rounded to
/// 1/[`FRACTION_STEPS`]), and the whole pixels of the offset: target = grid + shift.
pub fn split_camera(camera: Transform) -> (Transform, (i32, i32)) {
    let part = |t: f32| -> (f32, i32) {
        if !t.is_finite() {
            return (0.0, 0);
        }
        let whole = t.floor();
        let mut frac = ((t - whole) * FRACTION_STEPS).round() / FRACTION_STEPS;
        let mut whole = whole.clamp(-1.0e9, 1.0e9) as i32;
        if frac >= 1.0 {
            frac -= 1.0;
            whole += 1;
        }
        (frac, whole)
    };
    let (fx, sx) = part(camera.tx);
    let (fy, sy) = part(camera.ty);
    (
        Transform {
            tx: fx,
            ty: fy,
            ..camera
        },
        (sx, sy),
    )
}

/// `view` with its camera's offset rounded the way the tiles are drawn ([`split_camera`]); the
/// detail render must be composed with this view so that the tiles land exactly.
pub fn quantised(view: DetailView) -> DetailView {
    let (g, s) = split_camera(view.camera);
    DetailView {
        camera: Transform {
            tx: g.tx + s.0 as f32,
            ty: g.ty + s.1 as f32,
            ..g
        },
        ..view
    }
}

/// What a layer draws in the detail render.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// A shape (in its own shape space).
    Vector(nvp_core::VectorData),
    /// Text with styles and fields resolved, in the frames of its story.
    Text {
        data: nvp_core::TextData,
        frames: Vec<nvp_core::FrameData>,
        which: usize,
    },
    Table(nvp_core::TableData),
    Frame(nvp_core::ImageFrameData),
}

/// One layer of a request.
#[derive(Clone, Debug)]
pub struct LayerJob {
    pub id: LayerId,
    /// The view this layer is drawn for (a coarser one under a filter past its GPU limit).
    pub view: DetailView,
    /// The content's own space (shape space or layer pixels) -> canvas.
    pub to_canvas: Transform,
    pub content: Arc<Content>,
}

/// What the program asks the worker for.
#[derive(Clone)]
pub struct Request {
    pub view: DetailView,
    pub layers: Vec<LayerJob>,
    pub fonts: Option<crate::textui::Fonts>,
    /// Outline mode: every shape as a one pixel line.
    pub outline: bool,
}

/// The document state the layer contents of [`Memo`] were read from.
pub type MemoKey = (u64, u64, bool, Option<LayerId>, u64);

/// The contents of the last request, so that a new request after a pan (same document state)
/// takes them without reading the document again, and one after an edit shares the contents
/// that did not change (the cache compares them by address first).
#[derive(Default)]
pub struct Memo {
    key: Option<MemoKey>,
    contents: HashMap<LayerId, Arc<Content>>,
}

/// The layers of `doc` the detail render draws afresh in `view` (the view as [`quantised`]),
/// in the order of `detail::pictures_with`. `fonts`: whether the font library is loaded (text
/// and tables need it). `key` names the document state for the memo.
pub fn collect(
    doc: &Document,
    view: DetailView,
    fonts: bool,
    memo: &mut Memo,
    key: MemoKey,
) -> Vec<LayerJob> {
    let same = memo.key == Some(key);
    let plan = nvp_gpu::detail_plan(doc, view);
    let mut out = Vec::new();
    let mut contents = HashMap::new();
    for id in doc.walk() {
        if !doc.layer(id).is_some_and(|l| l.visible) {
            continue;
        }
        let here = plan.as_ref().map_or(view, |p| p.view_for(id, view));
        if nvp_gpu::is_canvas_grid(here) {
            continue;
        }
        let old = memo.contents.get(&id);
        let effective = doc.effective_transform(id);
        let (content, to_canvas) = if let Some(v) = doc.vector(id) {
            let to =
                Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32)).then(effective);
            let c = match old {
                Some(o) if same => o.clone(),
                Some(o) if matches!(&**o, Content::Vector(ov) if ov == v) => o.clone(),
                _ => Arc::new(Content::Vector(v.clone())),
            };
            (c, to)
        } else if let (Some(t), true) = (doc.text(id), fonts) {
            let c = match old {
                Some(o) if same => o.clone(),
                _ => {
                    let (frames, which) = doc.chain_frames(id);
                    let fresh = Content::Text {
                        data: doc.rendered_text(id, t),
                        frames,
                        which,
                    };
                    match old {
                        Some(o) if **o == fresh => o.clone(),
                        _ => Arc::new(fresh),
                    }
                }
            };
            (c, effective)
        } else if let (Some(t), true) = (doc.table(id), fonts) {
            let c = match old {
                Some(o) if same => o.clone(),
                Some(o) if matches!(&**o, Content::Table(ot) if ot == t) => o.clone(),
                _ => Arc::new(Content::Table(t.clone())),
            };
            (c, effective)
        } else if let Some(f) = doc.imageframe(id) {
            let c = match old {
                Some(o) if same => o.clone(),
                Some(o) if matches!(&**o, Content::Frame(of) if of == f) => o.clone(),
                _ => Arc::new(Content::Frame(f.clone())),
            };
            (c, effective)
        } else {
            continue;
        };
        contents.insert(id, content.clone());
        out.push(LayerJob {
            id,
            view: here,
            to_canvas,
            content,
        });
    }
    memo.key = Some(key);
    memo.contents = contents;
    out
}

/// A drawn tile: pixels in grid pixels (target pixels of the view for a whole-view picture).
#[derive(Clone)]
struct Piece {
    origin: (i32, i32),
    size: (u32, u32),
    rgba: Arc<Vec<u8>>,
}

/// `Err`: the layer cannot be drawn (too big, no font); it keeps its stored picture.
type TileResult = Result<Option<Piece>, ()>;

struct Tile {
    piece: TileResult,
    used: u64,
}

impl Tile {
    fn bytes(&self) -> usize {
        TILE_OVERHEAD
            + match &self.piece {
                Ok(Some(p)) => p.rgba.len(),
                _ => 0,
            }
    }
}

/// The glyph outlines of one colour of a text, each with its box in grid pixels.
type GlyphGroup = ([u8; 4], Vec<(nvp_core::SubPath, [f32; 4])>);

/// How a layer is drawn, worked out once per cache entry.
enum Prep {
    /// A shape; the box it draws in grid pixels (`None`: nothing to draw).
    Vector {
        bounds: Option<(i32, i32, i32, i32)>,
    },
    /// Filled glyph outlines (text space), each with its box in grid pixels.
    Glyphs {
        groups: Vec<GlyphGroup>,
        bounds: Option<(i32, i32, i32, i32)>,
    },
    /// One picture of the whole view.
    Whole,
}

struct Entry {
    content: Arc<Content>,
    to_canvas: Transform,
    grid: Transform,
    outline: bool,
    /// For a whole-view picture: the view it was drawn for.
    whole: Option<DetailView>,
    prep: Prep,
    tiles: HashMap<(i32, i32), Tile>,
    used: u64,
}

/// Counts of the last [`TileCache::render`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Tiles drawn (not found in the cache).
    pub drawn: usize,
    /// Tiles taken from the cache.
    pub reused: usize,
    /// Bytes the cache holds afterwards.
    pub bytes: usize,
}

/// The tiles of every layer drawn lately.
pub struct TileCache {
    entries: HashMap<LayerId, Entry>,
    bytes: usize,
    keep: usize,
    stamp: u64,
}

impl TileCache {
    /// A cache that keeps at most `keep` bytes.
    pub fn new(keep: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            keep,
            stamp: 0,
        }
    }

    /// Bytes the cached tiles take.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The pictures for `req`, from the cache where it has them. `cancelled` is asked before
    /// every tile; once it says yes, nothing more is drawn and `None` is returned (what was
    /// drawn stays in the cache).
    pub fn render(
        &mut self,
        req: &Request,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<(Vec<DetailPicture>, Stats)> {
        self.stamp += 1;
        let stamp = self.stamp;
        let lib = req.fonts.as_ref().and_then(|f| f.get());
        // 1. Every layer's entry up to date, and the tiles it needs.
        let mut wanted: Vec<Vec<(i32, i32)>> = Vec::with_capacity(req.layers.len());
        let mut todo: Vec<(usize, (i32, i32))> = Vec::new();
        let mut reused = 0;
        for (ji, job) in req.layers.iter().enumerate() {
            let (grid, shift) = split_camera(job.view.camera);
            let fresh = match self.entries.get(&job.id) {
                Some(e) => {
                    !(Arc::ptr_eq(&e.content, &job.content) || *e.content == *job.content)
                        || e.to_canvas != job.to_canvas
                        || e.grid != grid
                        || e.outline != req.outline
                }
                None => true,
            };
            if fresh {
                if let Some(old) = self.entries.remove(&job.id) {
                    self.bytes -= old.tiles.values().map(Tile::bytes).sum::<usize>();
                }
                let prep = prepare(job, grid, req.outline, lib);
                self.entries.insert(
                    job.id,
                    Entry {
                        content: job.content.clone(),
                        to_canvas: job.to_canvas,
                        grid,
                        outline: req.outline,
                        whole: None,
                        prep,
                        tiles: HashMap::new(),
                        used: stamp,
                    },
                );
            }
            let Some(e) = self.entries.get_mut(&job.id) else {
                wanted.push(Vec::new());
                continue;
            };
            e.used = stamp;
            // A whole-view picture is only good for exactly the view it was drawn for.
            if matches!(e.prep, Prep::Whole) && !e.whole.is_some_and(|w| same_view(w, job.view)) {
                self.bytes -= e.tiles.values().map(Tile::bytes).sum::<usize>();
                e.tiles.clear();
                e.whole = Some(job.view);
            }
            let keys = tiles_of(&e.prep, job.view.size, shift);
            for &k in &keys {
                match e.tiles.get_mut(&k) {
                    Some(t) => {
                        t.used = stamp;
                        reused += 1;
                    }
                    None => todo.push((ji, k)),
                }
            }
            wanted.push(keys);
        }
        // 2. The missing tiles, on all threads.
        let entries = &self.entries;
        let results: Vec<Option<TileResult>> = nvp_raster::par::par_collect(todo.len(), |i| {
            if cancelled() {
                return None;
            }
            let (ji, key) = todo[i];
            let job = &req.layers[ji];
            let e = entries.get(&job.id)?;
            Some(draw_tile(e, job, key, req.outline, lib))
        });
        let mut drawn = 0;
        let mut stopped = false;
        for ((ji, key), r) in todo.iter().zip(results) {
            let Some(piece) = r else {
                stopped = true;
                continue;
            };
            if let Some(e) = self.entries.get_mut(&req.layers[*ji].id) {
                let t = Tile { piece, used: stamp };
                self.bytes += t.bytes();
                if let Some(old) = e.tiles.insert(*key, t) {
                    self.bytes -= old.bytes();
                }
                drawn += 1;
            }
        }
        // 3. The pictures, before anything is forgotten.
        let pictures = (!stopped).then(|| {
            req.layers
                .iter()
                .zip(&wanted)
                .filter_map(|(job, keys)| self.picture(job, keys))
                .collect::<Vec<_>>()
        });
        self.evict(stamp);
        let stats = Stats {
            drawn,
            reused,
            bytes: self.bytes,
        };
        pictures.map(|p| (p, stats))
    }

    /// The picture of one layer from its tiles; `None` when one of them could not be drawn.
    fn picture(&self, job: &LayerJob, keys: &[(i32, i32)]) -> Option<DetailPicture> {
        let e = self.entries.get(&job.id)?;
        let (_, shift) = split_camera(job.view.camera);
        let whole = matches!(e.prep, Prep::Whole);
        let mut pieces = Vec::new();
        for k in keys {
            match &e.tiles.get(k)?.piece {
                Err(()) => return None,
                Ok(None) => {}
                Ok(Some(p)) => {
                    let origin = if whole {
                        p.origin
                    } else {
                        (p.origin.0 + shift.0, p.origin.1 + shift.1)
                    };
                    pieces.push(DetailPiece {
                        origin,
                        size: p.size,
                        rgba: p.rgba.clone(),
                    });
                }
            }
        }
        // The pieces' box, cut to the view.
        let (vw, vh) = (job.view.size.0 as i64, job.view.size.1 as i64);
        let (mut x0, mut y0, mut x1, mut y1) = (vw, vh, 0i64, 0i64);
        for p in &pieces {
            let (px, py) = (i64::from(p.origin.0), i64::from(p.origin.1));
            x0 = x0.min(px.max(0));
            y0 = y0.min(py.max(0));
            x1 = x1.max((px + i64::from(p.size.0)).min(vw));
            y1 = y1.max((py + i64::from(p.size.1)).min(vh));
        }
        if x1 <= x0 || y1 <= y0 {
            return Some(crate::detail::transparent(job.id));
        }
        Some(DetailPicture {
            id: job.id,
            origin: (x0 as i32, y0 as i32),
            size: ((x1 - x0) as u32, (y1 - y0) as u32),
            rgba: Vec::new(),
            pieces,
        })
    }

    /// Forgets the tiles used longest ago until the cache fits its budget, and entries of layers
    /// that were not asked for and hold nothing.
    fn evict(&mut self, stamp: u64) {
        if self.bytes > self.keep {
            let mut all: Vec<(u64, LayerId, (i32, i32))> = self
                .entries
                .iter()
                .flat_map(|(id, e)| e.tiles.iter().map(move |(k, t)| (t.used, *id, *k)))
                .collect();
            all.sort_unstable_by_key(|(used, id, k)| (*used, *id, *k));
            for (_, id, k) in all {
                if self.bytes <= self.keep {
                    break;
                }
                if let Some(t) = self.entries.get_mut(&id).and_then(|e| e.tiles.remove(&k)) {
                    self.bytes -= t.bytes();
                }
            }
        }
        self.entries
            .retain(|_, e| e.used == stamp || !e.tiles.is_empty());
    }
}

fn same_view(a: DetailView, b: DetailView) -> bool {
    a.camera == b.camera && a.size == b.size
}

fn floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// The tiles a layer needs for a view of `size` whose camera has the whole-pixel `shift`.
fn tiles_of(prep: &Prep, size: (u32, u32), shift: (i32, i32)) -> Vec<(i32, i32)> {
    let bounds = match prep {
        Prep::Whole => return vec![(0, 0)],
        Prep::Vector { bounds } | Prep::Glyphs { bounds, .. } => match bounds {
            Some(b) => *b,
            None => return Vec::new(),
        },
    };
    // The view in grid pixels.
    let (vx0, vy0) = (-i64::from(shift.0), -i64::from(shift.1));
    let (vx1, vy1) = (vx0 + i64::from(size.0), vy0 + i64::from(size.1));
    let (x0, y0) = (vx0.max(i64::from(bounds.0)), vy0.max(i64::from(bounds.1)));
    let (x1, y1) = (vx1.min(i64::from(bounds.2)), vy1.min(i64::from(bounds.3)));
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let t = i64::from(TILE);
    let (i0, i1) = (floor_div(x0, t), floor_div(x1 - 1, t));
    let (j0, j1) = (floor_div(y0, t), floor_div(y1 - 1, t));
    let mut out = Vec::new();
    for j in j0..=j1 {
        for i in i0..=i1 {
            out.push((i as i32, j as i32));
        }
    }
    out
}

/// The canvas point at grid pixel `(gx, gy)`, in double precision (the grid camera turned
/// round).
fn canvas_at(grid: Transform, gx: f64, gy: f64) -> (f64, f64) {
    let (a, b, c, d) = (
        f64::from(grid.a),
        f64::from(grid.b),
        f64::from(grid.c),
        f64::from(grid.d),
    );
    let det = a * d - b * c;
    if det.abs() < 1e-30 {
        return (0.0, 0.0);
    }
    let (x, y) = (gx - f64::from(grid.tx), gy - f64::from(grid.ty));
    ((d * x - c * y) / det, (a * y - b * x) / det)
}

/// Content space -> pixels of a target whose top-left pixel is grid pixel `(gx, gy)`: the
/// content is moved so that this corner is the origin before it is magnified, so the numbers
/// stay small at any zoom (as `detail::precise` does for a whole view).
fn to_target_at(to_canvas: Transform, grid: Transform, gx: f64, gy: f64) -> Transform {
    let (ox, oy) = canvas_at(grid, gx, gy);
    to_canvas
        .then(Transform::translate(-(ox as f32), -(oy as f32)))
        .then(Transform {
            tx: 0.0,
            ty: 0.0,
            ..grid
        })
}

fn prepare(
    job: &LayerJob,
    grid: Transform,
    outline: bool,
    lib: Option<&nvp_text::FontLibrary>,
) -> Prep {
    let to_grid = job.to_canvas.then(grid);
    match &*job.content {
        Content::Vector(v) => {
            let mut g = v.transformed(to_grid);
            if outline {
                g = crate::viewaids::outline_look(&g, 1.0);
            }
            Prep::Vector {
                bounds: nvp_vector::pixel_bounds(&g),
            }
        }
        Content::Text {
            data,
            frames,
            which,
        } => {
            let Some(lib) = lib else {
                return Prep::Whole;
            };
            if data.outline.is_some() || data.shadow.is_some() {
                return Prep::Whole;
            }
            let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
            let Ok(groups) = nvp_text::coloured_paths(lib, data, &refs, *which) else {
                return Prep::Whole;
            };
            let mut all = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            let groups = groups
                .into_iter()
                .map(|(colour, paths)| {
                    let boxed = paths
                        .into_iter()
                        .map(|sp| {
                            let b = path_box(&sp, to_grid);
                            all = (
                                all.0.min(b[0]),
                                all.1.min(b[1]),
                                all.2.max(b[2]),
                                all.3.max(b[3]),
                            );
                            (sp, b)
                        })
                        .collect();
                    (colour, boxed)
                })
                .collect();
            let bounds = (all.0.is_finite() && all.2 >= all.0).then(|| {
                (
                    (all.0 - 2.0).floor().max(-1.0e9) as i32,
                    (all.1 - 2.0).floor().max(-1.0e9) as i32,
                    (all.2 + 2.0).ceil().min(1.0e9) as i32,
                    (all.3 + 2.0).ceil().min(1.0e9) as i32,
                )
            });
            Prep::Glyphs { groups, bounds }
        }
        Content::Table(_) | Content::Frame(_) => Prep::Whole,
    }
}

/// The box of a sub-path's points (handles included) through `t`.
fn path_box(sp: &nvp_core::SubPath, t: Transform) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for n in &sp.nodes {
        for p in [Some((n.x, n.y)), n.h_in, n.h_out].into_iter().flatten() {
            let (x, y) = t.apply(p);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    if !b.iter().all(|v| v.is_finite()) {
        // Unknown: let it touch every tile.
        return [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
    }
    b
}

fn piece_of(r: nvp_vector::Rendered, at: (i32, i32)) -> Option<Piece> {
    if r.width == 1 && r.height == 1 && r.rgba[3] == 0 {
        return None;
    }
    Some(Piece {
        origin: (at.0 + r.origin.0, at.1 + r.origin.1),
        size: (r.width, r.height),
        rgba: Arc::new(r.rgba),
    })
}

fn draw_tile(
    e: &Entry,
    job: &LayerJob,
    key: (i32, i32),
    outline: bool,
    lib: Option<&nvp_text::FontLibrary>,
) -> TileResult {
    let at = (key.0 * TILE, key.1 * TILE);
    let clip = Some((0, 0, TILE, TILE));
    match (&e.prep, &*job.content) {
        (Prep::Vector { .. }, Content::Vector(v)) => {
            let t = to_target_at(job.to_canvas, e.grid, f64::from(at.0), f64::from(at.1));
            let mut data = v.transformed(t);
            if outline {
                data = crate::viewaids::outline_look(&data, 1.0);
            }
            match nvp_vector::render(&data, clip) {
                Ok(r) => Ok(piece_of(r, at)),
                Err(nvp_vector::VectorError::Empty) => Ok(None),
                Err(_) => Err(()),
            }
        }
        (Prep::Glyphs { groups, .. }, _) => {
            let t = to_target_at(job.to_canvas, e.grid, f64::from(at.0), f64::from(at.1));
            let (tx0, ty0) = (at.0 as f32 - 1.0, at.1 as f32 - 1.0);
            let (tx1, ty1) = (tx0 + TILE as f32 + 2.0, ty0 + TILE as f32 + 2.0);
            let mut parts = Vec::new();
            for (colour, paths) in groups {
                let paths: Vec<nvp_core::SubPath> = paths
                    .iter()
                    .filter(|(_, b)| !(b[2] < tx0 || b[3] < ty0 || b[0] > tx1 || b[1] > ty1))
                    .map(|(sp, _)| sp.clone())
                    .collect();
                if paths.is_empty() {
                    continue;
                }
                let data = nvp_core::VectorData {
                    paths,
                    fill: Some(nvp_core::Paint::Solid(*colour)),
                    stroke: None,
                    fill_rule: nvp_core::FillRule::NonZero,
                    origin: (0, 0),
                    extras: Vec::new(),
                    global_fill: None,
                    global_stroke: None,
                    overprint: false,
                    repeater: None,
                };
                parts.push(nvp_vector::render(&data.transformed(t), clip));
            }
            if parts.is_empty() {
                return Ok(None);
            }
            let p = crate::detail::merge(job.id, &parts).ok_or(())?;
            if p.size == (1, 1) && p.rgba.get(3) == Some(&0) {
                return Ok(None);
            }
            Ok(Some(Piece {
                origin: (at.0 + p.origin.0, at.1 + p.origin.1),
                size: p.size,
                rgba: Arc::new(p.rgba),
            }))
        }
        (Prep::Whole, content) => {
            let t = crate::detail::precise_to(job.to_canvas, job.view.camera);
            let size = job.view.size;
            let pic = match content {
                Content::Text {
                    data,
                    frames,
                    which,
                } => {
                    let lib = lib.ok_or(())?;
                    let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
                    match nvp_text::render_in_view(lib, data, &refs, *which, t, size) {
                        Ok(Some(p)) => Some((p.origin, (p.width, p.height), p.rgba)),
                        Ok(None) => None,
                        Err(_) => return Err(()),
                    }
                }
                Content::Table(tab) => {
                    let lib = lib.ok_or(())?;
                    match nvp_text::render_table_in_view(lib, tab, t, size) {
                        Ok(Some(p)) => Some((p.origin, (p.width, p.height), p.rgba)),
                        Ok(None) => None,
                        Err(_) => return Err(()),
                    }
                }
                Content::Frame(f) => nvp_raster::render_image_frame_in_view(f, t, size)
                    .map(|p| (p.origin, (p.width, p.height), p.rgba)),
                Content::Vector(_) => return Err(()),
            };
            Ok(pic.map(|(origin, size, rgba)| Piece {
                origin,
                size,
                rgba: Arc::new(rgba),
            }))
        }
        _ => Err(()),
    }
}

/// A finished request.
pub struct Done {
    /// The generation of the request it answers.
    pub generation: u64,
    pub view: DetailView,
    pub pictures: Vec<DetailPicture>,
    /// How long the worker took.
    pub took: Duration,
    pub stats: Stats,
}

/// What the worker runs for a request: the pictures, or `None` when it was stopped.
pub type RenderFn = Box<
    dyn FnMut(&Request, &(dyn Fn() -> bool + Sync)) -> Option<(Vec<DetailPicture>, Stats)> + Send,
>;

/// Called when a result is ready (the program asks for a new frame).
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// The worker thread that makes the pictures.
pub struct Worker {
    send: Option<mpsc::Sender<(u64, Request)>>,
    done: mpsc::Receiver<Done>,
    latest: Arc<AtomicU64>,
    next: u64,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    /// A worker drawing through a [`TileCache`] of `keep` bytes.
    pub fn new(keep: usize, notify: Option<Notify>) -> Self {
        let mut cache = TileCache::new(keep);
        Self::with_renderer(
            Box::new(move |req, cancelled| cache.render(req, cancelled)),
            notify,
        )
    }

    /// A worker that runs `render` for every request it takes.
    pub fn with_renderer(mut render: RenderFn, notify: Option<Notify>) -> Self {
        let (send, take) = mpsc::channel::<(u64, Request)>();
        let (give, done) = mpsc::channel::<Done>();
        let latest = Arc::new(AtomicU64::new(0));
        let newest = latest.clone();
        let thread = std::thread::Builder::new()
            .name("detail-render".into())
            .spawn(move || {
                // The interface thread keeps showing the old picture meanwhile, so this work
                // gives way to it (and its row-band helpers follow the lower priority).
                let _ = nvp_raster::lower_thread_priority();
                while let Ok(mut job) = take.recv() {
                    // Only the newest request is worth drawing.
                    while let Ok(newer) = take.try_recv() {
                        job = newer;
                    }
                    let (generation, req) = job;
                    if newest.load(Ordering::Acquire) != generation {
                        continue;
                    }
                    let started = Instant::now();
                    let cancelled = || newest.load(Ordering::Acquire) != generation;
                    let Some((pictures, stats)) = render(&req, &cancelled) else {
                        continue;
                    };
                    let answer = Done {
                        generation,
                        view: req.view,
                        pictures,
                        took: started.elapsed(),
                        stats,
                    };
                    if give.send(answer).is_err() {
                        break;
                    }
                    if let Some(n) = &notify {
                        n();
                    }
                }
            })
            .ok();
        Self {
            send: Some(send),
            done,
            latest,
            next: 0,
            thread,
        }
    }

    /// Hands `req` to the worker; any older request still being drawn stops and its result is
    /// never handed out. Returns the request's generation.
    pub fn request(&mut self, req: Request) -> u64 {
        self.next += 1;
        self.latest.store(self.next, Ordering::Release);
        if let Some(s) = &self.send {
            let _ = s.send((self.next, req));
        }
        self.next
    }

    /// Stops the request being drawn; nothing asked so far is handed out any more.
    pub fn cancel(&mut self) {
        self.next += 1;
        self.latest.store(self.next, Ordering::Release);
    }

    /// The result of the newest request if it is ready; results of older requests are dropped.
    pub fn poll(&mut self) -> Option<Done> {
        let mut found = None;
        while let Ok(d) = self.done.try_recv() {
            if d.generation == self.next {
                found = Some(d);
            }
        }
        found
    }

    /// Like [`poll`](Self::poll), waiting up to `timeout` for the result.
    pub fn wait(&mut self, timeout: Duration) -> Option<Done> {
        if let Some(d) = self.poll() {
            return Some(d);
        }
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.done.recv_timeout(left) {
                Ok(d) if d.generation == self.next => return Some(d),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }
}

impl Drop for Worker {
    /// The thread is stopped, not waited for: it ends after the tile it is drawing (closing a
    /// window must not wait for a render).
    fn drop(&mut self) {
        self.cancel();
        self.send = None;
        self.thread = None;
    }
}

#[cfg(test)]
#[path = "detailtiles_tests.rs"]
mod tests;
