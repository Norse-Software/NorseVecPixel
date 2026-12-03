//! One loaded font face and its rasteriser: outlines from `skrifa` (with hinting at the chosen strength), coverage
//! from `ab_glyph_rasterizer` (exact area coverage), grey or subpixel (FreeType's light or default LCD filter),
//! optional stem darkening, colour bitmaps (CBDT/sbix) and colour outlines (COLR v0/v1, with the `color` feature).
//!
//! Sizes here are em sizes in device pixels (pixels per em). A [`crate::FontSystem`] works in its own layout unit
//! and converts.

// Source: the original engine's `src/text/face.rs`. Changes: em sizes in the API (the original line-height unit lives
// in `system.rs`), `Result` instead of `expect`, bounds on hostile fonts (hinting limits, bitmap sizes, saturating
// raster bounds), shared or static bytes. The arithmetic of every glyph is unchanged.

use crate::blob::Blob;
use crate::error::{Error, Result};
use crate::render::{Hinting, RenderOpts, StemDarkening};
use ab_glyph_rasterizer::{point, Point, Rasterizer};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen, SmoothMode, Target};
use skrifa::prelude::*;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// The largest em size the rasteriser takes, in px.
pub const MAX_PX: f32 = 16384.0;

/// A glyph bitmap larger than this many pixels is not made (it draws as nothing, its advance is kept).
pub const MAX_GLYPH_PIXELS: usize = 4096 * 4096;

/// Faces whose TrueType programs ask for more than this are drawn unhinted (real fonts stay far below: a twilight
/// zone of tens to hundreds of points, a stack of up to ~2,000 values). The bytecode interpreter's work grows with
/// the zones, not just the instruction count.
pub const MAX_HINT_TWILIGHT: u16 = 1024;
pub const MAX_HINT_STACK: u16 = 4096;

pub struct Face {
    pub blob: Arc<Blob>,
    pub index: u32,
    pub coords: Vec<NormalizedCoord>,
    pub synth_bold: bool,
    pub synth_italic: bool,
    pub family: String,
    pub color_bitmaps: bool,
    /// Has `COLR`/`CPAL` colour glyphs.
    pub colr: bool,
    /// The face's hinting programs are within [`MAX_HINT_TWILIGHT`] and [`MAX_HINT_STACK`].
    hint_ok: bool,
    /// Hinting instances per (quarter px size, hinting mode): LCD and grey text side by side (per screen).
    hints: HashMap<(u16, u8), HintingInstance>,
    /// Hinted (and darkened) outlines per (glyph, size, mode), so the four quarter-pixel positions of a glyph run
    /// the font's hinting program once, not four times (the interpreter is the expensive part of `native`).
    outlines: HashMap<(u32, u16, u8), (Arc<Pen>, f32)>,
}

/// How many hinted outlines a face keeps (a few hundred bytes each).
const OUTLINE_CACHE: usize = 2048;

/// What a glyph rasterises to.
#[derive(Clone, Debug, PartialEq)]
pub enum Bitmap {
    /// A8 coverage.
    Mask(Vec<u8>),
    /// Three coverages per pixel (r, g, b in screen order).
    Lcd(Vec<u8>),
    /// Premultiplied RGBA (colour emoji); not tinted.
    Color(Vec<u8>),
}

/// A rasterised glyph: the bitmap, its size, the offset of its top-left from the pen on the baseline (y down), and
/// the advance in px.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    pub bitmap: Bitmap,
    pub w: usize,
    pub h: usize,
    pub xoff: i32,
    pub yoff: i32,
    pub advance: f32,
}

impl Raster {
    fn empty(advance: f32) -> Raster {
        Raster { bitmap: Bitmap::Mask(vec![]), w: 0, h: 0, xoff: 0, yoff: 0, advance }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Line,
    Quad,
    Cubic,
}

/// The outline as drawn by skrifa, in px (y up, before shear, pen offset and the LCD stretch), as contours of
/// points (control points included), so stem darkening can move the points before the segments are made.
#[derive(Default)]
pub(crate) struct Pen {
    pts: Vec<(f32, f32)>,
    /// (op, index of its first point) after each contour's start point.
    ops: Vec<(Op, usize)>,
    /// Index in `pts` of each contour's start point, and the index in `ops` of its first op.
    contours: Vec<(usize, usize)>,
}

enum Seg {
    L(Point, Point),
    Q(Point, Point, Point),
    C(Point, Point, Point, Point),
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.contours.push((self.pts.len(), self.ops.len()));
        self.pts.push((x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.ops.push((Op::Line, self.pts.len()));
        self.pts.push((x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.ops.push((Op::Quad, self.pts.len()));
        self.pts.extend([(cx, cy), (x, y)]);
    }
    fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
        self.ops.push((Op::Cubic, self.pts.len()));
        self.pts.extend([(c0x, c0y), (c1x, c1y), (x, y)]);
    }
    fn close(&mut self) {}
}

impl Pen {
    fn clear(&mut self) {
        self.pts.clear();
        self.ops.clear();
        self.contours.clear();
    }

    /// Point index ranges of the contours.
    fn ranges(&self) -> Vec<(usize, usize)> {
        (0..self.contours.len()).map(|i| (self.contours[i].0, self.contours.get(i + 1).map(|c| c.0).unwrap_or(self.pts.len()))).collect()
    }

    /// Grows the filled area by `gx`, `gy` px on each side (FreeType's `FT_Outline_EmboldenXY` idea: every point,
    /// control points too, moves along the miter of its neighbours).
    pub(crate) fn embolden(&mut self, gx: f32, gy: f32) {
        if gx <= 0.0 && gy <= 0.0 {
            return;
        }
        let ranges = self.ranges();
        let mut area = 0.0;
        for &(s, e) in &ranges {
            for i in s..e {
                let j = if i + 1 == e { s } else { i + 1 };
                area += self.pts[i].0 * self.pts[j].1 - self.pts[j].0 * self.pts[i].1;
            }
        }
        // Outward normal of direction d: (dy, -dx) for counter-clockwise outer contours (y up); TrueType's
        // clockwise outer contours flip it.
        let flip = if area >= 0.0 { 1.0 } else { -1.0 };
        let mut out = self.pts.clone();
        for (s, e) in ranges {
            let n = e - s;
            if n < 3 {
                continue;
            }
            let distinct = |p: (f32, f32), q: (f32, f32)| (q.0 - p.0).abs() + (q.1 - p.1).abs() > 1e-4;
            for i in 0..n {
                let p = self.pts[s + i];
                let prev = (1..n).map(|k| self.pts[s + (i + n - k) % n]).find(|q| distinct(p, *q));
                let next = (1..n).map(|k| self.pts[s + (i + k) % n]).find(|q| distinct(p, *q));
                let (Some(a), Some(b)) = (prev, next) else { continue };
                let norm = |x: f32, y: f32| {
                    let l = (x * x + y * y).sqrt().max(1e-6);
                    (x / l, y / l)
                };
                let din = norm(p.0 - a.0, p.1 - a.1);
                let dout = norm(b.0 - p.0, b.1 - p.1);
                let d = 1.0 + din.0 * dout.0 + din.1 * dout.1;
                if d < 0.0625 {
                    continue; // a spike: left as it is (FreeType does the same)
                }
                let (mut mx, mut my) = ((din.1 * flip + dout.1 * flip) / d, (-din.0 * flip - dout.0 * flip) / d);
                let l = (mx * mx + my * my).sqrt();
                if l > 2.0 {
                    mx *= 2.0 / l;
                    my *= 2.0 / l;
                }
                out[s + i] = (p.0 + mx * gx, p.1 + my * gy);
            }
        }
        self.pts = out;
    }

    /// The segments in raster space: shear, pen offset `dx`, the LCD stretch (`sx`, `sy`), y down.
    fn segments(&self, sx: f32, sy: f32, shear: f32, dx: f32) -> Vec<Seg> {
        // Font units are y up; the bitmap is y down. Italic shear leans right as y goes up.
        let t = |q: (f32, f32)| point((q.0 + q.1 * shear + dx) * sx, -q.1 * sy);
        let at = |i: usize| self.pts.get(i).copied().map(t);
        let mut segs = Vec::with_capacity(self.ops.len() + self.contours.len());
        for (ci, &(p0, o0)) in self.contours.iter().enumerate() {
            let o1 = self.contours.get(ci + 1).map(|c| c.1).unwrap_or(self.ops.len());
            let Some(start) = at(p0) else { continue };
            let mut last = start;
            for &(op, i) in self.ops.get(o0..o1).unwrap_or(&[]) {
                match op {
                    Op::Line => {
                        let Some(p) = at(i) else { continue };
                        segs.push(Seg::L(last, p));
                        last = p;
                    }
                    Op::Quad => {
                        let (Some(c), Some(p)) = (at(i), at(i + 1)) else { continue };
                        segs.push(Seg::Q(last, c, p));
                        last = p;
                    }
                    Op::Cubic => {
                        let (Some(a), Some(b), Some(p)) = (at(i), at(i + 1), at(i + 2)) else { continue };
                        segs.push(Seg::C(last, a, b, p));
                        last = p;
                    }
                }
            }
            if last != start {
                segs.push(Seg::L(last, start));
            }
        }
        segs
    }
}

fn lcd_filter(src: &[f32], out: &mut [u32], weights: &[u32; 5]) {
    let n = src.len() as isize;
    for i in 0..n {
        let mut acc = 0u32;
        for (k, f) in weights.iter().enumerate() {
            let j = i + k as isize - 2;
            if j >= 0 && j < n {
                acc += (src[j as usize].clamp(0.0, 1.0) * 255.0) as u32 * f;
            }
        }
        if let Some(o) = out.get_mut(i as usize) {
            *o = (acc / 256).min(255);
        }
    }
}

/// The skrifa hinting options for `opts` (`None`: unhinted).
pub fn hint_options(opts: &RenderOpts) -> Option<HintingOptions> {
    let lcd = opts.antialias && opts.subpixel.is_lcd();
    let smooth = |mode| Target::Smooth { mode, symmetric_rendering: true, preserve_linear_metrics: false };
    let lcd_mode = if opts.subpixel.vertical() { SmoothMode::VerticalLcd } else { SmoothMode::Lcd };
    match opts.hinting {
        Hinting::None => None,
        // fontconfig's hintslight: FreeType's light auto-hinter, vertical only, spacing kept.
        Hinting::Slight => Some(HintingOptions {
            engine: Engine::Auto(None),
            target: Target::Smooth { mode: SmoothMode::Light, symmetric_rendering: true, preserve_linear_metrics: true },
        }),
        // Native: the font's instructions (v40: vertical only), advances kept (natural symmetric mode); the
        // autohinter for fonts without instructions. The same for LCD (calibrated that way).
        Hinting::Native => Some(HintingOptions {
            engine: Engine::AutoFallback,
            target: Target::Smooth { mode: SmoothMode::Normal, symmetric_rendering: true, preserve_linear_metrics: true },
        }),
        Hinting::Medium => {
            Some(HintingOptions { engine: Engine::AutoFallback, target: if lcd { smooth(lcd_mode) } else { smooth(SmoothMode::Normal) } })
        }
        // Full: the font's own instructions where it has them; monochrome grid-fitting without antialiasing.
        Hinting::Full => Some(HintingOptions {
            engine: Engine::AutoFallback,
            target: if !opts.antialias {
                Target::Mono
            } else if lcd {
                Target::Smooth { mode: lcd_mode, symmetric_rendering: false, preserve_linear_metrics: false }
            } else {
                Target::Smooth { mode: SmoothMode::Normal, symmetric_rendering: false, preserve_linear_metrics: false }
            },
        }),
    }
}

/// Whether `px` is an em size the rasteriser takes.
pub fn valid_px(px: f32) -> bool {
    px.is_finite() && px > 0.0 && px <= MAX_PX
}

impl Face {
    /// Face `index` of `blob`. `weight`: set the `wght` axis of a variable face. `instance`: a named instance
    /// (1-based; 0 = the default). `family` is a name for the caller's lists (any text).
    pub fn load(blob: Arc<Blob>, index: u32, instance: u16, weight: Option<u16>, family: &str) -> Result<Face> {
        let font = FontRef::from_index(blob.bytes(), index).map_err(|_| Error::BadFont { index })?;
        // A table directory alone parses; a font has at least its header and its glyph count.
        if font.head().is_err() || font.maxp().is_err() {
            return Err(Error::BadFont { index });
        }
        let axes = font.axes();
        let mut coords: Vec<NormalizedCoord> = Vec::new();
        if !axes.is_empty() {
            let wght = skrifa::Tag::new(b"wght");
            // The instance's position (or the default) on every axis, with the weight replaced.
            let user: Vec<f32> = match (instance > 0).then(|| font.named_instances().get(instance as usize - 1)).flatten() {
                Some(ni) => ni.user_coords().collect(),
                None => axes.iter().map(|a| a.default_value()).collect(),
            };
            let settings: Vec<(skrifa::Tag, f32)> = axes
                .iter()
                .zip(user)
                .map(|(a, v)| {
                    (
                        a.tag(),
                        match weight {
                            Some(w) if a.tag() == wght => (w as f32).clamp(a.min_value().min(a.max_value()), a.max_value().max(a.min_value())),
                            _ => v,
                        },
                    )
                })
                .collect();
            let loc = axes.location(settings);
            coords = loc.coords().to_vec();
            if coords.iter().all(|c| c.to_bits() == 0) {
                coords.clear();
            }
        }
        let color_bitmaps = matches!(
            skrifa::bitmap::BitmapStrikes::new(&font).format(),
            Some(skrifa::bitmap::BitmapFormat::Cbdt | skrifa::bitmap::BitmapFormat::Sbix)
        );
        let colr = cfg!(feature = "color") && has_colr(&font);
        let hint_ok = font
            .maxp()
            .is_ok_and(|m| m.max_twilight_points().unwrap_or(0) <= MAX_HINT_TWILIGHT && m.max_stack_elements().unwrap_or(0) <= MAX_HINT_STACK);
        Ok(Face {
            blob,
            index,
            coords,
            synth_bold: false,
            synth_italic: false,
            family: family.to_string(),
            color_bitmaps,
            colr,
            hint_ok,
            hints: HashMap::new(),
            outlines: HashMap::new(),
        })
    }

    /// Face `index` of the font file at `path` (read, or mapped with the `mmap` feature).
    pub fn open(path: &Path, index: u32) -> Result<Face> {
        Face::load(Arc::new(Blob::open(path)?), index, 0, None, "")
    }

    /// Face `index` of `bytes` built into the program.
    pub fn from_static(bytes: &'static [u8], index: u32) -> Result<Face> {
        Face::load(Arc::new(Blob::Static(bytes)), index, 0, None, "")
    }

    /// Face `index` of `bytes` (taken over).
    pub fn from_vec(bytes: Vec<u8>, index: u32) -> Result<Face> {
        Face::load(Arc::new(Blob::Owned(bytes)), index, 0, None, "")
    }

    /// Hinting instances depend on the hinting options: drop them when those change.
    pub fn clear_hints(&mut self) {
        self.hints.clear();
        self.outlines.clear();
    }

    /// Sets the variation coordinates (normalised, 2.14 bits as skrifa takes them). Drops the hinted outlines when
    /// they change.
    pub fn set_coords(&mut self, coords: &[NormalizedCoord]) {
        let same = self.coords.len() == coords.len() && self.coords.iter().zip(coords).all(|(a, b)| a.to_bits() == b.to_bits());
        if !same {
            self.coords = coords.to_vec();
            if self.coords.iter().all(|c| c.to_bits() == 0) {
                self.coords.clear();
            }
            self.clear_hints();
        }
    }

    /// The parsed font (the bytes were checked when the face was loaded).
    pub fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.blob.bytes(), self.index).ok()
    }

    fn loc(&self) -> LocationRef<'_> {
        LocationRef::new(&self.coords)
    }

    /// Whether glyphs of this face come out in colour (bitmaps or COLR).
    pub fn is_color(&self) -> bool {
        self.color_bitmaps || self.colr
    }

    /// Unscaled advance of `gid` in font units (the `hmtx`/`HVAR` value a shaper starts from).
    pub fn advance_units(&self, gid: GlyphId) -> f32 {
        let Some(font) = self.font() else { return 0.0 };
        skrifa::metrics::GlyphMetrics::new(&font, Size::unscaled(), self.loc()).advance_width(gid).unwrap_or(0.0)
    }

    pub fn glyph_id(&self, c: char) -> Option<GlyphId> {
        self.font()?.charmap().map(c).filter(|g| g.to_u32() != 0)
    }

    /// (ascent, descent) at em size `px`, descent positive.
    pub fn line_em(&self, px: f32) -> (f32, f32) {
        let Some(font) = self.font() else { return (0.0, 0.0) };
        let m = skrifa::metrics::Metrics::new(&font, Size::new(px), self.loc());
        (m.ascent, -m.descent)
    }

    /// Unhinted advance of `gid` at em size `px` (plus the synthetic bold's widening).
    pub fn advance_em(&self, gid: GlyphId, px: f32) -> f32 {
        let Some(font) = self.font() else { return 0.0 };
        let gm = skrifa::metrics::GlyphMetrics::new(&font, Size::new(px), self.loc());
        let mut a = gm.advance_width(gid).unwrap_or(0.0);
        if a == 0.0 && self.color_bitmaps {
            if let Some(b) = skrifa::bitmap::BitmapStrikes::new(&font).glyph_for_size(Size::new(px), gid) {
                a = b.advance.unwrap_or(b.width as f32) * px / b.ppem_x.max(1.0);
            }
        }
        if self.synth_bold {
            a += embolden_px(px) as f32;
        }
        a
    }

    /// Rasterises `gid` at em size `px` with `opts`; `dx` is the pen's fraction of a pixel (0..1), for subpixel
    /// positioning. `opts.subpixel` must be a concrete order (`Auto` draws greyscale).
    pub fn rasterise(&mut self, gid: GlyphId, px: f32, opts: &RenderOpts, dx: f32) -> Result<Raster> {
        if !valid_px(px) {
            return Err(Error::BadSize(px));
        }
        if !dx.is_finite() || dx.abs() > 4.0 {
            return Err(Error::BadSize(dx));
        }
        Ok(self.rasterise_em(gid, px, opts, dx))
    }

    /// [`Face::rasterise`] for a size and offset already checked.
    pub(crate) fn rasterise_em(&mut self, gid: GlyphId, px: f32, opts: &RenderOpts, dx: f32) -> Raster {
        if self.color_bitmaps {
            if let Some(r) = self.rasterise_bitmap(gid, px) {
                return r;
            }
        }
        #[cfg(feature = "color")]
        if self.colr {
            if let Some(c) = self.font().and_then(|f| crate::color::rasterise(&f, &self.coords, gid, px)) {
                let advance = self.advance_em(gid, px);
                return Raster { bitmap: Bitmap::Color(c.rgba), w: c.w, h: c.h, xoff: c.xoff, yoff: c.yoff, advance };
            }
        }
        let hint = if self.hint_ok { hint_options(opts) } else { None };
        let size_q = (px * 4.0).round() as u16;
        let lcd = opts.antialias && opts.subpixel.is_lcd();
        let hkey = (size_q, opts.hinting as u8 | (lcd as u8) << 3 | (opts.subpixel.vertical() as u8) << 4 | (opts.antialias as u8) << 5);
        let vertical = opts.subpixel.vertical();
        let (sx, sy) = match (lcd, vertical) {
            (false, _) => (1.0, 1.0),
            (true, false) => (3.0, 1.0),
            (true, true) => (1.0, 3.0),
        };
        let shear = if self.synth_italic { 0.2 } else { 0.0 };
        let okey = (gid.to_u32(), size_q, hkey.1 | (opts.stem as u8) << 6);
        let (pen, advance) = match self.outlines.get(&okey) {
            Some((p, a)) => (p.clone(), *a),
            None => {
                let (p, a) = self.outline(gid, px, opts, hint, hkey);
                if self.outlines.len() >= OUTLINE_CACHE {
                    self.outlines.clear();
                }
                let p = Arc::new(p);
                self.outlines.insert(okey, (p.clone(), a));
                (p, a)
            }
        };
        if pen.ops.is_empty() {
            return Raster::empty(advance);
        }
        let segs = pen.segments(sx, sy, shear, dx);
        // Bounds in the (possibly 3x) raster space.
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut grow = |p: &Point| {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        };
        for s in &segs {
            match s {
                Seg::L(a, b) => [a, b].into_iter().for_each(&mut grow),
                Seg::Q(a, b, c) => [a, b, c].into_iter().for_each(&mut grow),
                Seg::C(a, b, c, d) => [a, b, c, d].into_iter().for_each(&mut grow),
            }
        }
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) || x0 > x1 || y0 > y1 {
            return Raster::empty(advance);
        }
        // One device pixel of room on the subpixel axis for the LCD filter.
        let (padx, pady) = if lcd {
            if vertical {
                (0, 3)
            } else {
                (3, 0)
            }
        } else {
            (0, 0)
        };
        let rx0 = (x0.floor() as i32).saturating_sub(padx);
        let ry0 = (y0.floor() as i32).saturating_sub(pady);
        let rx1 = (x1.ceil() as i32).saturating_add(padx);
        let ry1 = (y1.ceil() as i32).saturating_add(pady);
        // Align the raster origin to whole device pixels.
        let (rx0, rx1) =
            if lcd && !vertical { (rx0.div_euclid(3).saturating_mul(3), rx1.saturating_add(2).div_euclid(3).saturating_mul(3)) } else { (rx0, rx1) };
        let (ry0, ry1) =
            if lcd && vertical { (ry0.div_euclid(3).saturating_mul(3), ry1.saturating_add(2).div_euclid(3).saturating_mul(3)) } else { (ry0, ry1) };
        let (rw, rh) = ((rx1 as i64 - rx0 as i64).max(1) as u64, (ry1 as i64 - ry0 as i64).max(1) as u64);
        if rw.saturating_mul(rh) > MAX_GLYPH_PIXELS as u64 {
            return Raster::empty(advance);
        }
        let (rw, rh) = (rw as usize, rh as usize);
        let mut r = Rasterizer::new(rw, rh);
        let o = |p: &Point| point(p.x - rx0 as f32, p.y - ry0 as f32);
        for s in &segs {
            match s {
                Seg::L(a, b) => r.draw_line(o(a), o(b)),
                Seg::Q(a, b, c) => r.draw_quad(o(a), o(b), o(c)),
                Seg::C(a, b, c, d) => r.draw_cubic(o(a), o(b), o(c), o(d)),
            }
        }
        let mut cov = vec![0f32; rw * rh];
        r.for_each_pixel(|i, a| {
            if let Some(c) = cov.get_mut(i) {
                *c = a;
            }
        });
        if !opts.antialias {
            for c in &mut cov {
                *c = if *c >= 0.5 { 1.0 } else { 0.0 };
            }
        }
        let (xoff, yoff) = (rx0.div_euclid(sx as i32), ry0.div_euclid(sy as i32));
        let bold = if self.synth_bold { embolden_px(px) } else { 0 };
        if !lcd {
            let mut m: Vec<u8> = cov.iter().map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            let w = rw;
            if bold > 0 {
                m = embolden(&m, w, rh, bold);
            }
            return Raster { bitmap: Bitmap::Mask(m), w: w + bold, h: rh, xoff, yoff, advance };
        }
        let swap = opts.subpixel.swapped();
        let weights = opts.lcd_filter.weights();
        let (w, h) = if vertical { (rw, rh / 3) } else { (rw / 3, rh) };
        let mut out = vec![0u8; w * h * 3];
        let put = |out: &mut [u8], i: usize, (a, b, c): (u32, u32, u32)| {
            if let Some(px) = out.get_mut(i * 3..i * 3 + 3) {
                px.copy_from_slice(&if swap { [c as u8, b as u8, a as u8] } else { [a as u8, b as u8, c as u8] });
            }
        };
        if !vertical {
            let mut f = vec![0u32; rw];
            for (y, row) in cov.chunks_exact(rw).enumerate().take(rh) {
                lcd_filter(row, &mut f, &weights);
                for (x, t) in f.as_chunks::<3>().0.iter().enumerate().take(w) {
                    put(&mut out, y * w + x, (t[0], t[1], t[2]));
                }
            }
        } else {
            let mut col = vec![0f32; rh];
            let mut f = vec![0u32; rh];
            for x in 0..rw {
                for (y, c) in col.iter_mut().enumerate() {
                    *c = cov.get(y * rw + x).copied().unwrap_or(0.0);
                }
                lcd_filter(&col, &mut f, &weights);
                for (y, t) in f.as_chunks::<3>().0.iter().enumerate().take(h) {
                    put(&mut out, y * w + x, (t[0], t[1], t[2]));
                }
            }
        }
        if bold > 0 {
            out = embolden3(&out, w, h, bold);
        }
        Raster { bitmap: Bitmap::Lcd(out), w: w + bold, h, xoff, yoff, advance }
    }

    /// The outline of `gid` at em size `px`: hinted per `hint` (instance cached under `hkey`), darkened per
    /// `opts.stem`, in px y up without the pen offset; and the advance.
    fn outline(&mut self, gid: GlyphId, px: f32, opts: &RenderOpts, hint: Option<HintingOptions>, hkey: (u16, u8)) -> (Pen, f32) {
        let mut pen = Pen::default();
        let blob = self.blob.clone();
        let Ok(font) = FontRef::from_index(blob.bytes(), self.index) else { return (pen, 0.0) };
        let outlines = font.outline_glyphs();
        let mut advance = self.advance_em(gid, px);
        if let Some(og) = outlines.get(gid) {
            let mut drawn = false;
            if let Some(h) = hint {
                if !self.hints.contains_key(&hkey) {
                    if self.hints.len() > 24 {
                        self.hints.clear();
                    }
                    if let Ok(inst) = HintingInstance::new(&outlines, Size::new(px), LocationRef::new(&self.coords), h) {
                        self.hints.insert(hkey, inst);
                    }
                }
                if let Some(inst) = self.hints.get(&hkey) {
                    if let Ok(m) = og.draw(DrawSettings::hinted(inst, false), &mut pen) {
                        drawn = true;
                        // Strong hinting fits advances to whole pixels, as FreeType does.
                        if matches!(opts.hinting, Hinting::Medium | Hinting::Full) {
                            advance = m.advance_width.unwrap_or(advance).round() + if self.synth_bold { embolden_px(px) as f32 } else { 0.0 };
                        }
                    } else {
                        pen.clear();
                    }
                }
            }
            if !drawn {
                let _ = og.draw(DrawSettings::unhinted(Size::new(px), LocationRef::new(&self.coords)), &mut pen);
            }
        }
        // Stem darkening after hinting (the stems are not moved by the grid again), before the LCD stretch.
        if opts.stem != StemDarkening::Off {
            let (gx, gy) = opts.stem.amount(px);
            pen.embolden(gx, gy);
        }
        (pen, advance)
    }

    /// Colour bitmap (CBDT, sbix), scaled to `px`. Needs the `color` feature for PNG strikes.
    fn rasterise_bitmap(&self, gid: GlyphId, px: f32) -> Option<Raster> {
        let font = self.font()?;
        let g = skrifa::bitmap::BitmapStrikes::new(&font).glyph_for_size(Size::new(px), gid)?;
        let (sw, sh, rgba) = match g.data {
            #[cfg(feature = "color")]
            skrifa::bitmap::BitmapData::Png(bytes) => {
                let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?.to_rgba8();
                (img.width() as usize, img.height() as usize, img.into_raw())
            }
            skrifa::bitmap::BitmapData::Bgra(bytes) => {
                let (w, h) = (g.width as usize, g.height as usize);
                let mut v = bytes.get(..w.checked_mul(h)?.checked_mul(4)?)?.to_vec();
                for p in v.as_chunks_mut::<4>().0 {
                    p.swap(0, 2);
                }
                (w, h, v)
            }
            _ => return None,
        };
        if sw == 0 || sh == 0 || rgba.len() < sw * sh * 4 {
            return None;
        }
        let k = px / g.ppem_y.max(1.0);
        let (w, h) = (((sw as f32 * k).round() as usize).max(1), ((sh as f32 * k).round() as usize).max(1));
        if w.saturating_mul(h) > MAX_GLYPH_PIXELS {
            return None;
        }
        let scaled = downscale_rgba(&rgba, sw, sh, w, h);
        let xoff = (g.inner_bearing_x * k).round() as i32;
        let yoff = match g.placement_origin {
            skrifa::bitmap::Origin::TopLeft => -(g.inner_bearing_y * k).round() as i32,
            skrifa::bitmap::Origin::BottomLeft => (-((g.inner_bearing_y * k).round() as i32)).saturating_sub(h as i32),
        };
        let advance = g.advance.map(|a| a * k).unwrap_or(w as f32);
        Some(Raster { bitmap: Bitmap::Color(scaled), w, h, xoff, yoff, advance })
    }
}

/// Whether the face has colour glyphs in `COLR`.
pub fn has_colr(font: &FontRef) -> bool {
    font.table_data(skrifa::Tag::new(b"COLR")).is_some() && font.table_data(skrifa::Tag::new(b"CPAL")).is_some()
}

/// How many pixels synthetic bold widens a glyph at em size `px` (FreeType's strength, px/24).
pub fn embolden_px(px: f32) -> usize {
    ((px / 24.0).round() as usize).max(1)
}

fn embolden(m: &[u8], w: usize, h: usize, by: usize) -> Vec<u8> {
    let nw = w + by;
    let mut out = vec![0u8; nw * h];
    for y in 0..h {
        for x in 0..nw {
            let mut v = 0u8;
            for k in 0..=by {
                if x >= k && x - k < w {
                    v = v.max(m.get(y * w + x - k).copied().unwrap_or(0));
                }
            }
            out[y * nw + x] = v;
        }
    }
    out
}

fn embolden3(m: &[u8], w: usize, h: usize, by: usize) -> Vec<u8> {
    let nw = w + by;
    let mut out = vec![0u8; nw * h * 3];
    for y in 0..h {
        for x in 0..nw {
            for c in 0..3 {
                let mut v = 0u8;
                for k in 0..=by {
                    if x >= k && x - k < w {
                        v = v.max(m.get((y * w + x - k) * 3 + c).copied().unwrap_or(0));
                    }
                }
                out[(y * nw + x) * 3 + c] = v;
            }
        }
    }
    out
}

/// Area-average resample of straight RGBA to premultiplied RGBA (bitmaps only shrink in practice; growing falls back
/// to nearest). `src` holds `sw * sh` pixels, both at least 1.
fn downscale_rgba(src: &[u8], sw: usize, sh: usize, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    let (kx, ky) = (sw as f32 / w as f32, sh as f32 / h as f32);
    for y in 0..h {
        let (sy0, sy1) = ((y as f32 * ky) as usize, (((y + 1) as f32 * ky).ceil() as usize).clamp(1, sh));
        for x in 0..w {
            let (sx0, sx1) = ((x as f32 * kx) as usize, (((x + 1) as f32 * kx).ceil() as usize).clamp(1, sw));
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for yy in sy0.min(sh - 1)..sy1.max(sy0 + 1).min(sh) {
                for xx in sx0.min(sw - 1)..sx1.max(sx0 + 1).min(sw) {
                    let Some(p) = src.get((yy * sw + xx) * 4..(yy * sw + xx) * 4 + 4) else { continue };
                    let a = p[3] as u32;
                    acc[0] += p[0] as u32 * a / 255;
                    acc[1] += p[1] as u32 * a / 255;
                    acc[2] += p[2] as u32 * a / 255;
                    acc[3] += a;
                    n += 1;
                }
            }
            let n = n.max(1);
            let o = &mut out[(y * w + x) * 4..(y * w + x) * 4 + 4];
            for c in 0..4 {
                o[c] = (acc[c] / n) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{LcdFilter, Subpixel};

    #[test]
    fn lcd_filter_keeps_energy_and_spreads() {
        let src = [0.0, 0.0, 1.0, 0.0, 0.0];
        let mut out = [0u32; 5];
        lcd_filter(&src, &mut out, &LcdFilter::Default.weights());
        assert_eq!(out, [7, 76, 85, 76, 7]);
        lcd_filter(&src, &mut out, &LcdFilter::Light.weights());
        assert_eq!(out, [0, 84, 85, 84, 0]);
    }

    #[test]
    fn stem_darkening_grows_a_square_on_every_side() {
        // A counter-clockwise 10 x 10 square (y up) and a clockwise one: both grow outward.
        for ccw in [true, false] {
            let mut p = Pen::default();
            let mut sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
            if !ccw {
                sq.reverse();
            }
            p.move_to(sq[0].0, sq[0].1);
            for q in &sq[1..] {
                p.line_to(q.0, q.1);
            }
            p.embolden(0.25, 0.5);
            let xs: Vec<f32> = p.pts.iter().map(|q| q.0).collect();
            let ys: Vec<f32> = p.pts.iter().map(|q| q.1).collect();
            let (x0, x1) = (xs.iter().cloned().fold(f32::MAX, f32::min), xs.iter().cloned().fold(f32::MIN, f32::max));
            let (y0, y1) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
            assert!((x0 + 0.25).abs() < 1e-4 && (x1 - 10.25).abs() < 1e-4, "{ccw}: {x0} {x1}");
            assert!((y0 + 0.5).abs() < 1e-4 && (y1 - 10.5).abs() < 1e-4, "{ccw}: {y0} {y1}");
        }
        assert_eq!(StemDarkening::On.amount(100.0), (0.0, 0.0));
        assert_eq!(StemDarkening::Off.amount(12.0), (0.0, 0.0));
    }

    #[test]
    fn hinting_levels_map_to_distinct_targets() {
        let o = |h, aa, sp| hint_options(&RenderOpts::basic(aa, h, sp));
        let native = o(Hinting::Native, true, Subpixel::None).unwrap();
        assert!(matches!(native.engine, Engine::AutoFallback));
        assert!(matches!(native.target, Target::Smooth { mode: SmoothMode::Normal, symmetric_rendering: true, preserve_linear_metrics: true }));
        assert!(
            matches!(o(Hinting::Medium, true, Subpixel::Auto).unwrap().target, Target::Smooth { mode: SmoothMode::Normal, .. }),
            "auto is greyscale here"
        );
        assert!(o(Hinting::None, true, Subpixel::None).is_none());
        let slight = o(Hinting::Slight, true, Subpixel::None).unwrap();
        assert!(matches!(slight.engine, Engine::Auto(_)));
        assert!(matches!(slight.target, Target::Smooth { mode: SmoothMode::Light, preserve_linear_metrics: true, .. }));
        assert!(matches!(o(Hinting::Medium, true, Subpixel::None).unwrap().target, Target::Smooth { mode: SmoothMode::Normal, .. }));
        assert!(matches!(o(Hinting::Medium, true, Subpixel::Rgb).unwrap().target, Target::Smooth { mode: SmoothMode::Lcd, .. }));
        assert!(matches!(o(Hinting::Medium, true, Subpixel::Vbgr).unwrap().target, Target::Smooth { mode: SmoothMode::VerticalLcd, .. }));
        assert!(matches!(o(Hinting::Full, true, Subpixel::None).unwrap().target, Target::Smooth { symmetric_rendering: false, .. }));
        assert!(matches!(o(Hinting::Full, false, Subpixel::Rgb).unwrap().target, Target::Mono));
    }

    #[test]
    fn embolden_widens() {
        let m = [0, 255, 0];
        assert_eq!(embolden(&m, 3, 1, 1), vec![0, 255, 255, 0]);
        assert_eq!(embolden_px(12.0), 1);
        assert_eq!(embolden_px(48.0), 2);
    }

    #[test]
    fn bad_bytes_and_sizes_are_errors() {
        assert!(matches!(Face::from_vec(vec![], 0), Err(Error::BadFont { index: 0 })));
        assert!(matches!(Face::from_vec(b"OTTO\0\0\0\0garbage".to_vec(), 3), Err(Error::BadFont { .. })));
        assert!(Face::open(Path::new("/nonexistent/font.ttf"), 0).is_err());
        assert!(!valid_px(0.0) && !valid_px(-1.0) && !valid_px(f32::NAN) && !valid_px(f32::INFINITY) && !valid_px(MAX_PX * 2.0));
        assert!(valid_px(13.0) && valid_px(MAX_PX));
    }
}
