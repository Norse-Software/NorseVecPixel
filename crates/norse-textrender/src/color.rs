//! Colour glyphs from the `COLR`/`CPAL` tables (v0 layers and v1 paint graphs: Twemoji-COLR, Noto Color Emoji's
//! COLRv1 build and others), painted with tiny-skia through skrifa's
//! [`ColorPainter`]. A glyph is painted once per size into a premultiplied RGBA bitmap that the
//! glyph cache keeps, like CBDT emoji.
//!
//! Supported: solid fills, linear and radial gradients (tiny-skia's two-point conical gradient;
//! radial gradients whose start circle has a radius are approximated), sweep gradients (per pixel),
//! clip glyphs and clip boxes, transforms, and every composite mode tiny-skia has.

use skrifa::color::{Brush, ColorPainter, ColorStop, CompositeMode, Extend, Transform as CTransform};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::prelude::*;
use skrifa::raw::types::BoundingBox;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect,
    Shader, SpreadMode, Transform,
};

// Source: the original engine's `src/text/color.rs`; the `unwrap`s on the transform and layer stacks became
// fallbacks (the stacks are never empty there).

/// Colour used for palette entry 0xFFFF ("the text colour"). The glyph cache does not know the
/// text colour, so it is a light foreground that reads on a dark background.
const FOREGROUND: [u8; 4] = [236, 239, 244, 255];

struct PathPen(PathBuilder);

impl OutlinePen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

/// The outline of `gid` in font units (y up), unhinted.
fn glyph_path(font: &FontRef, loc: LocationRef, gid: GlyphId) -> Option<Path> {
    let og = font.outline_glyphs().get(gid)?;
    let mut pen = PathPen(PathBuilder::new());
    og.draw(DrawSettings::unhinted(Size::unscaled(), loc), &mut pen).ok()?;
    pen.0.finish()
}

fn tf(t: CTransform) -> Transform {
    Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

fn box_path(b: BoundingBox<f32>) -> Option<Path> {
    Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).map(PathBuilder::from_rect)
}

/// First pass: the union of everything the glyph can paint, in font units (clip glyphs and boxes
/// through the transforms).
struct Bounds<'a> {
    font: &'a FontRef<'a>,
    loc: LocationRef<'a>,
    stack: Vec<Transform>,
    acc: Option<(f32, f32, f32, f32)>,
}

impl Bounds<'_> {
    fn add(&mut self, r: tiny_skia::Rect) {
        let t = self.stack.last().copied().unwrap_or_default();
        let mut pts = [
            Point::from_xy(r.left(), r.top()),
            Point::from_xy(r.right(), r.top()),
            Point::from_xy(r.left(), r.bottom()),
            Point::from_xy(r.right(), r.bottom()),
        ];
        t.map_points(&mut pts);
        for p in pts {
            let a = self.acc.get_or_insert((p.x, p.y, p.x, p.y));
            a.0 = a.0.min(p.x);
            a.1 = a.1.min(p.y);
            a.2 = a.2.max(p.x);
            a.3 = a.3.max(p.y);
        }
    }
}

impl ColorPainter for Bounds<'_> {
    fn push_transform(&mut self, t: CTransform) {
        let cur = self.stack.last().copied().unwrap_or_default();
        self.stack.push(cur.pre_concat(tf(t)));
    }
    fn pop_transform(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }
    fn push_clip_glyph(&mut self, gid: GlyphId) {
        if let Some(p) = glyph_path(self.font, self.loc, gid) {
            self.add(p.bounds());
        }
    }
    fn push_clip_box(&mut self, _b: BoundingBox<f32>) {}
    fn pop_clip(&mut self) {}
    fn fill(&mut self, _brush: Brush<'_>) {}
    fn push_layer(&mut self, _m: CompositeMode) {}
}

/// Second pass: paint into layers of the bitmap's size.
struct Painter<'a> {
    font: &'a FontRef<'a>,
    loc: LocationRef<'a>,
    palette: Vec<[u8; 4]>,
    w: u32,
    h: u32,
    stack: Vec<Transform>,
    clips: Vec<Option<Mask>>,
    layers: Vec<Pixmap>,
}

fn blend(m: CompositeMode) -> BlendMode {
    use CompositeMode as C;
    match m {
        C::Clear => BlendMode::Clear,
        C::Src => BlendMode::Source,
        C::Dest => BlendMode::Destination,
        C::SrcOver => BlendMode::SourceOver,
        C::DestOver => BlendMode::DestinationOver,
        C::SrcIn => BlendMode::SourceIn,
        C::DestIn => BlendMode::DestinationIn,
        C::SrcOut => BlendMode::SourceOut,
        C::DestOut => BlendMode::DestinationOut,
        C::SrcAtop => BlendMode::SourceAtop,
        C::DestAtop => BlendMode::DestinationAtop,
        C::Xor => BlendMode::Xor,
        C::Plus => BlendMode::Plus,
        C::Screen => BlendMode::Screen,
        C::Overlay => BlendMode::Overlay,
        C::Darken => BlendMode::Darken,
        C::Lighten => BlendMode::Lighten,
        C::ColorDodge => BlendMode::ColorDodge,
        C::ColorBurn => BlendMode::ColorBurn,
        C::HardLight => BlendMode::HardLight,
        C::SoftLight => BlendMode::SoftLight,
        C::Difference => BlendMode::Difference,
        C::Exclusion => BlendMode::Exclusion,
        C::Multiply => BlendMode::Multiply,
        C::HslHue => BlendMode::Hue,
        C::HslSaturation => BlendMode::Saturation,
        C::HslColor => BlendMode::Color,
        C::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}

fn spread(e: Extend) -> SpreadMode {
    match e {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

impl Painter<'_> {
    fn color(&self, index: u16, alpha: f32) -> Color {
        let c = if index == 0xFFFF { FOREGROUND } else { self.palette.get(index as usize).copied().unwrap_or(FOREGROUND) };
        let a = (c[3] as f32 / 255.0 * alpha).clamp(0.0, 1.0);
        Color::from_rgba(c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, a).unwrap_or(Color::BLACK)
    }

    fn stops(&self, stops: &[ColorStop], map: impl Fn(f32) -> f32) -> Vec<GradientStop> {
        stops.iter().map(|s| GradientStop::new(map(s.offset).clamp(0.0, 1.0), self.color(s.palette_index, s.alpha))).collect()
    }

    /// The colour of a sweep gradient at angle `deg` (clockwise from +x, 0..360).
    fn sweep_at(&self, stops: &[ColorStop], start: f32, end: f32, extend: Extend, deg: f32) -> [f32; 4] {
        let span = end - start;
        let mut t = if span.abs() < 1e-6 { 0.0 } else { (deg - start) / span };
        match extend {
            Extend::Repeat => t = t.rem_euclid(1.0),
            Extend::Reflect => {
                let r = t.rem_euclid(2.0);
                t = if r > 1.0 { 2.0 - r } else { r };
            }
            _ => t = t.clamp(0.0, 1.0),
        }
        let col = |s: &ColorStop| {
            let c = self.color(s.palette_index, s.alpha);
            [c.red(), c.green(), c.blue(), c.alpha()]
        };
        let Some(first) = stops.first() else { return [0.0; 4] };
        if t <= first.offset {
            return col(first);
        }
        for w in stops.windows(2) {
            if t <= w[1].offset {
                let k = if w[1].offset > w[0].offset { (t - w[0].offset) / (w[1].offset - w[0].offset) } else { 0.0 };
                let (a, b) = (col(&w[0]), col(&w[1]));
                return [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k, a[3] + (b[3] - a[3]) * k];
            }
        }
        stops.last().map(col).unwrap_or([0.0; 4])
    }

    /// The brush as a tiny-skia paint, in font space under `t`; `None` = paint per pixel (sweep).
    fn shader(&self, brush: &Brush<'_>, t: Transform) -> Option<Shader<'static>> {
        match brush {
            Brush::Solid { palette_index, alpha } => Some(Shader::SolidColor(self.color(*palette_index, *alpha))),
            Brush::LinearGradient { p0, p1, color_stops, extend } => {
                if color_stops.len() == 1 {
                    return Some(Shader::SolidColor(self.color(color_stops[0].palette_index, color_stops[0].alpha)));
                }
                LinearGradient::new(Point::from_xy(p0.x, p0.y), Point::from_xy(p1.x, p1.y), self.stops(color_stops, |o| o), spread(*extend), t)
                    .or_else(|| color_stops.last().map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha))))
            }
            Brush::RadialGradient { c0, r0, c1, r1, color_stops, extend } => {
                if color_stops.len() == 1 {
                    return Some(Shader::SolidColor(self.color(color_stops[0].palette_index, color_stops[0].alpha)));
                }
                // tiny-skia's radial gradient starts at a point (radius 0); a start circle with a
                // radius is folded into the stop offsets.
                let (r0, r1) = (r0.max(0.0), r1.max(0.0));
                let rr = r1.max(1e-3);
                let stops = self.stops(color_stops, |o| (r0 + o * (r1 - r0)) / rr);
                RadialGradient::new(Point::from_xy(c0.x, c0.y), Point::from_xy(c1.x, c1.y), rr, stops, spread(*extend), t)
                    .or_else(|| color_stops.last().map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha))))
            }
            Brush::SweepGradient { .. } => None,
        }
    }

    fn top(&mut self) -> Option<&mut Pixmap> {
        self.layers.last_mut()
    }

    /// Fills the current clip (optionally intersected with `path` under `pt`) with `brush`, whose
    /// coordinates are under `bt`.
    fn paint(&mut self, brush: Brush<'_>, path: Option<(&Path, Transform)>, bt: Transform) {
        let mask_for_path = |clip: Option<&Mask>, w: u32, h: u32, p: &Path, pt: Transform| -> Option<Mask> {
            let mut m = match clip {
                Some(c) => c.clone(),
                None => {
                    let mut m = Mask::new(w, h)?;
                    m.fill_path(
                        &PathBuilder::from_rect(Rect::from_xywh(0.0, 0.0, w as f32, h as f32)?),
                        FillRule::Winding,
                        false,
                        Transform::identity(),
                    );
                    m
                }
            };
            m.intersect_path(p, FillRule::Winding, true, pt);
            Some(m)
        };
        let clip = self.clips.last().and_then(|c| c.as_ref());
        if let Brush::SweepGradient { c0, start_angle, end_angle, color_stops, extend } = brush {
            // Per pixel: the angle of the pixel centre around c0 in font space.
            let (w, h) = (self.w, self.h);
            let Some(inv) = bt.invert() else { return };
            let Some(mut tmp) = Pixmap::new(w, h) else { return };
            for y in 0..h {
                for x in 0..w {
                    let mut p = [Point::from_xy(x as f32 + 0.5, y as f32 + 0.5)];
                    inv.map_points(&mut p);
                    // Font space is y up; angles are clockwise in skrifa's normalisation, as drawn y down.
                    let deg = (-(p[0].y - c0.y)).atan2(p[0].x - c0.x).to_degrees().rem_euclid(360.0);
                    let c = self.sweep_at(color_stops, start_angle, end_angle, extend, deg);
                    let a = c[3];
                    let px = &mut tmp.data_mut()[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize];
                    px.copy_from_slice(&[
                        (c[0] * a * 255.0).round() as u8,
                        (c[1] * a * 255.0).round() as u8,
                        (c[2] * a * 255.0).round() as u8,
                        (a * 255.0).round() as u8,
                    ]);
                }
            }
            let m = match path {
                Some((p, pt)) => mask_for_path(clip, w, h, p, pt),
                None => clip.cloned(),
            };
            if let Some(top) = self.top() {
                top.draw_pixmap(0, 0, tmp.as_ref(), &PixmapPaint::default(), Transform::identity(), m.as_ref());
            }
            return;
        }
        // tiny-skia applies a path's transform to the shader too: express the brush relative to it.
        let st = match path {
            Some((_, pt)) => pt.invert().map(|i| i.pre_concat(bt)).unwrap_or(bt),
            None => bt,
        };
        let Some(shader) = self.shader(&brush, st) else { return };
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        let (w, h) = (self.w, self.h);
        let clip = self.clips.last().and_then(|c| c.clone());
        let Some(top) = self.top() else { return };
        match path {
            Some((p, pt)) => top.fill_path(p, &paint, FillRule::Winding, pt, clip.as_ref()),
            None => {
                if let Some(r) = Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
                    top.fill_rect(r, &paint, Transform::identity(), clip.as_ref());
                }
            }
        }
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, t: CTransform) {
        let cur = self.stack.last().copied().unwrap_or_default();
        self.stack.push(cur.pre_concat(tf(t)));
    }
    fn pop_transform(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }
    fn push_clip_glyph(&mut self, gid: GlyphId) {
        let t = self.stack.last().copied().unwrap_or_default();
        let m = glyph_path(self.font, self.loc, gid).and_then(|p| self.clip_mask(&p, t));
        self.clips.push(m.or_else(|| Mask::new(self.w, self.h)));
    }
    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let t = self.stack.last().copied().unwrap_or_default();
        let m = box_path(b).and_then(|p| self.clip_mask(&p, t));
        self.clips.push(m.or_else(|| Mask::new(self.w, self.h)));
    }
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn fill(&mut self, brush: Brush<'_>) {
        let t = self.stack.last().copied().unwrap_or_default();
        self.paint(brush, None, t);
    }
    fn fill_glyph(&mut self, gid: GlyphId, brush_transform: Option<CTransform>, brush: Brush<'_>) {
        let t = self.stack.last().copied().unwrap_or_default();
        let bt = match brush_transform {
            Some(b) => t.pre_concat(tf(b)),
            None => t,
        };
        if let Some(p) = glyph_path(self.font, self.loc, gid) {
            self.paint(brush, Some((&p, t)), bt);
        }
    }
    fn push_layer(&mut self, _m: CompositeMode) {
        if let Some(p) = Pixmap::new(self.w, self.h) {
            self.layers.push(p);
        }
    }
    fn pop_layer_with_mode(&mut self, m: CompositeMode) {
        if self.layers.len() < 2 {
            return;
        }
        let Some(layer) = self.layers.pop() else { return };
        let paint = PixmapPaint { blend_mode: blend(m), ..Default::default() };
        if let Some(top) = self.top() {
            top.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
        }
    }
}

impl Painter<'_> {
    fn clip_mask(&self, p: &Path, t: Transform) -> Option<Mask> {
        match self.clips.last().and_then(|c| c.as_ref()) {
            Some(prev) => {
                let mut m = prev.clone();
                m.intersect_path(p, FillRule::Winding, true, t);
                Some(m)
            }
            None => {
                let mut m = Mask::new(self.w, self.h)?;
                m.fill_path(p, FillRule::Winding, true, t);
                Some(m)
            }
        }
    }
}

/// A painted colour glyph: premultiplied RGBA, its size and the top-left offset from the pen on
/// the baseline (y down).
pub struct ColorRaster {
    pub rgba: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub xoff: i32,
    pub yoff: i32,
}

/// Paints `gid` at em size `px` (device px). `None` when the glyph has no colour version.
pub fn rasterise(font: &FontRef, coords: &[skrifa::instance::NormalizedCoord], gid: GlyphId, px: f32) -> Option<ColorRaster> {
    let cg = font.color_glyphs().get(gid)?;
    let loc = LocationRef::new(coords);
    let upem = font.head().ok()?.units_per_em().max(1) as f32;
    let s = px / upem;
    // Bounds in font units (y up), clipped by the glyph's clip box when it has one.
    let mut b = Bounds { font, loc, stack: vec![Transform::identity()], acc: None };
    cg.paint(loc, &mut b).ok()?;
    let (mut x0, mut y0, mut x1, mut y1) = b.acc?;
    if let Some(cb) = cg.bounding_box(loc, Size::unscaled()) {
        x0 = x0.max(cb.x_min);
        y0 = y0.max(cb.y_min);
        x1 = x1.min(cb.x_max);
        y1 = y1.min(cb.y_max);
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    // Device bounds: x right, y down, one pixel of room for antialiasing.
    let (dx0, dx1) = ((x0 * s).floor() as i32 - 1, (x1 * s).ceil() as i32 + 1);
    let (dy0, dy1) = ((-y1 * s).floor() as i32 - 1, (-y0 * s).ceil() as i32 + 1);
    let (w, h) = ((dx1 - dx0).max(1) as u32, (dy1 - dy0).max(1) as u32);
    if w as u64 * h as u64 > 1024 * 1024 {
        return None;
    }
    let palette: Vec<[u8; 4]> =
        font.color_palettes().get(0).map(|p| p.colors().iter().map(|c| [c.red, c.green, c.blue, c.alpha]).collect()).unwrap_or_default();
    // Font units -> bitmap pixels.
    let base = Transform::from_row(s, 0.0, 0.0, -s, -dx0 as f32, -dy0 as f32);
    let mut p = Painter { font, loc, palette, w, h, stack: vec![base], clips: Vec::new(), layers: vec![Pixmap::new(w, h)?] };
    cg.paint(loc, &mut p).ok()?;
    while p.layers.len() > 1 {
        p.pop_layer_with_mode(CompositeMode::SrcOver);
    }
    let pm = p.layers.pop()?;
    Some(ColorRaster { rgba: pm.take(), w: w as usize, h: h as usize, xoff: dx0, yoff: dy0 })
}
