//! Drawing a shape to pixels: exact-area edges from vello_cpu (`coverage.rs`), paints from
//! `tiny-skia` shaders.

use nvp_core::{FillRule, LineCap, LineJoin, Node, Paint, VectorData};
use tiny_skia as sk;

use crate::coverage::{self, Backend, Coverage};
use crate::geometry::bounds;

/// Largest side and area of a rendered shape picture.
const MAX_SIDE: i32 = 16_384;
const MAX_PIXELS: i64 = 24_000_000;

#[derive(Debug, PartialEq, Eq)]
pub enum VectorError {
    /// The shape has nothing to draw.
    Empty,
    /// The picture would be too large (even after clipping to the clip area).
    TooBig,
}

impl std::fmt::Display for VectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VectorError::Empty => write!(f, "the shape is empty"),
            VectorError::TooBig => write!(f, "the shape would be too large"),
        }
    }
}

/// A rendered shape: RGBA8, straight alpha, sRGB. `origin` is the shape-space point that is the
/// top-left pixel of the picture.
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub origin: (i32, i32),
    pub rgba: Vec<u8>,
}

/// Room one stroke needs around the outline, in pixels.
fn stroke_margin(s: &nvp_core::StrokeStyle) -> f32 {
    let extra = nvp_core::strokeopts::reach(s);
    if let Some(b) = &s.brush {
        return nvp_core::pathbrush::reach(s.width, b).max(extra);
    }
    let reach = match (s.join, s.cap) {
        (LineJoin::Miter, _) => s.miter_limit.max(1.5),
        (_, LineCap::Square) => 1.5,
        _ => 1.0,
    };
    let w = if s.opts.align == nvp_core::StrokeAlign::Centre {
        s.width
    } else {
        s.width * 2.0
    };
    (w / 2.0 * reach).max(extra)
}

/// Room needed around the outline for the strokes and the soft edge, in pixels.
fn margin(data: &VectorData) -> f32 {
    let primary = data.stroke.as_ref().map_or(0.0, stroke_margin);
    let extras = data
        .extras
        .iter()
        .filter(|e| e.visible)
        .filter_map(|e| match &e.kind {
            nvp_core::ExtraKind::Stroke(s) => Some(stroke_margin(s)),
            nvp_core::ExtraKind::Fill(_) => None,
        })
        .fold(0.0_f32, f32::max);
    primary.max(extras) + 2.0
}

/// The tile pixmap of a pattern paint (nothing for other paints); it has to outlive the
/// `sk::Paint` made from it.
struct Prepared(Option<(sk::Pixmap, [f32; 6], f32)>);

impl Prepared {
    fn of(p: &Paint) -> Self {
        let Paint::Pattern(pp) = p else {
            return Self(None);
        };
        let tile = nvp_raster::pattern::tile(pp);
        let data = nvp_raster::pattern::premultiplied(&tile);
        let pix = sk::IntSize::from_wh(tile.width, tile.height)
            .and_then(|size| sk::Pixmap::from_vec(data, size));
        Self(pix.map(|px| {
            (
                px,
                nvp_raster::pattern::tile_matrix(pp, tile.unit),
                pp.alpha,
            )
        }))
    }
}

fn shader_paint<'a>(p: &Paint, off: (f32, f32), prep: &'a Prepared) -> sk::Paint<'a> {
    let color = |c: [u8; 4]| sk::Color::from_rgba8(c[0], c[1], c[2], c[3]);
    let stops = |s: &[nvp_core::GradientStop]| {
        s.iter()
            .map(|g| sk::GradientStop::new(g.pos, color(g.color)))
            .collect::<Vec<_>>()
    };
    let mut paint = sk::Paint {
        anti_alias: true,
        ..sk::Paint::default()
    };
    match p {
        Paint::Solid(c) => paint.set_color(color(*c)),
        Paint::Pattern(_) => match &prep.0 {
            Some((pix, m, alpha)) => {
                paint.shader = sk::Pattern::new(
                    pix.as_ref(),
                    sk::SpreadMode::Repeat,
                    sk::FilterQuality::Bilinear,
                    *alpha,
                    sk::Transform::from_row(m[0], m[1], m[2], m[3], m[4] - off.0, m[5] - off.1),
                );
            }
            None => paint.set_color(color([0, 0, 0, 0])),
        },
        Paint::Linear {
            from,
            to,
            stops: s,
            spread,
        } => {
            let shader = sk::LinearGradient::new(
                sk::Point::from_xy(from.0 - off.0, from.1 - off.1),
                sk::Point::from_xy(to.0 - off.0, to.1 - off.1),
                stops(s),
                spread_mode(*spread),
                sk::Transform::identity(),
            );
            match shader {
                Some(sh) => paint.shader = sh,
                // A zero-length gradient is a flat colour: the last stop's.
                None => paint.set_color(color(s.last().map_or([0, 0, 0, 255], |g| g.color))),
            }
        }
        Paint::Radial {
            center,
            radius,
            stops: s,
            spread,
            warp,
        } => {
            // A stretched or focal gradient is drawn in its own space and placed by its matrix.
            let (start, end, r, transform) = match warp {
                Some(w) => {
                    let m = w.matrix;
                    (
                        sk::Point::from_xy(w.focus.0, w.focus.1),
                        sk::Point::from_xy(w.center.0, w.center.1),
                        w.radius,
                        sk::Transform::from_row(m[0], m[1], m[2], m[3], m[4] - off.0, m[5] - off.1),
                    )
                }
                None => {
                    let c = sk::Point::from_xy(center.0 - off.0, center.1 - off.1);
                    (c, c, *radius, sk::Transform::identity())
                }
            };
            match sk::RadialGradient::new(start, end, r, stops(s), spread_mode(*spread), transform)
            {
                Some(sh) => paint.shader = sh,
                None => paint.set_color(color(s.last().map_or([0, 0, 0, 255], |g| g.color))),
            }
        }
    }
    paint
}

fn spread_mode(s: nvp_core::Spread) -> sk::SpreadMode {
    match s {
        nvp_core::Spread::Pad => sk::SpreadMode::Pad,
        nvp_core::Spread::Reflect => sk::SpreadMode::Reflect,
        nvp_core::Spread::Repeat => sk::SpreadMode::Repeat,
    }
}

pub(crate) fn skia_path(data: &VectorData, off: (f32, f32)) -> Option<sk::Path> {
    let mut pb = sk::PathBuilder::new();
    for p in &data.paths {
        let Some(first) = p.nodes.first() else {
            continue;
        };
        pb.move_to(first.x - off.0, first.y - off.1);
        let count = p.nodes.len();
        let segments = if p.closed { count } else { count - 1 };
        for i in 0..segments {
            let (a, b): (&Node, &Node) = (&p.nodes[i], &p.nodes[(i + 1) % count]);
            if a.h_out.is_none() && b.h_in.is_none() {
                pb.line_to(b.x - off.0, b.y - off.1);
            } else {
                let c1 = a.h_out.unwrap_or((a.x, a.y));
                let c2 = b.h_in.unwrap_or((b.x, b.y));
                pb.cubic_to(
                    c1.0 - off.0,
                    c1.1 - off.1,
                    c2.0 - off.0,
                    c2.1 - off.1,
                    b.x - off.0,
                    b.y - off.1,
                );
            }
        }
        if p.closed {
            pb.close();
        }
    }
    pb.finish()
}

/// The stroker settings of a plain line of width `width`.
fn line_stroke(s: &nvp_core::StrokeStyle, width: f32) -> sk::Stroke {
    sk::Stroke {
        width,
        miter_limit: s.miter_limit,
        line_cap: match s.cap {
            LineCap::Butt => sk::LineCap::Butt,
            LineCap::Round => sk::LineCap::Round,
            LineCap::Square => sk::LineCap::Square,
        },
        line_join: match s.join {
            LineJoin::Miter => sk::LineJoin::Miter,
            LineJoin::Round => sk::LineJoin::Round,
            LineJoin::Bevel => sk::LineJoin::Bevel,
        },
        dash: if s.dash.is_empty() {
            None
        } else {
            // Dash arrays need an even number of entries.
            let mut d = s.dash.clone();
            if d.len() % 2 == 1 {
                d.extend(s.dash.clone());
            }
            sk::StrokeDash::new(d, s.opts.dash_offset)
        },
    }
}

fn polygon_path(polys: &[Vec<(f32, f32)>], off: (f32, f32)) -> Option<sk::Path> {
    let mut pb = sk::PathBuilder::new();
    for poly in polys {
        for (i, (x, y)) in poly.iter().enumerate() {
            if i == 0 {
                pb.move_to(x - off.0, y - off.1);
            } else {
                pb.line_to(x - off.0, y - off.1);
            }
        }
        pb.close();
    }
    pb.finish()
}

/// A picture being drawn and the rasteriser that gives its edges.
struct Canvas {
    pixmap: sk::Pixmap,
    backend: Backend,
}

impl Canvas {
    fn cover(&self, path: &sk::Path, rule: sk::FillRule) -> Option<Coverage> {
        self.cover_by(path, rule, self.backend)
    }

    fn cover_by(&self, path: &sk::Path, rule: sk::FillRule, backend: Backend) -> Option<Coverage> {
        coverage::cover(
            path,
            rule,
            self.pixmap.width(),
            self.pixmap.height(),
            backend,
        )
    }

    /// Fills `path` by `rule` with the paint `p`. Solid colours go straight through
    /// vello_cpu; other paints (and the reference backend) through a coverage picture and a
    /// tiny-skia shader.
    fn draw(&mut self, path: &sk::Path, rule: sk::FillRule, p: &Paint, off: (f32, f32)) {
        self.draw_by(path, rule, p, off, self.backend);
    }

    fn draw_by(
        &mut self,
        path: &sk::Path,
        rule: sk::FillRule,
        p: &Paint,
        off: (f32, f32),
        backend: Backend,
    ) {
        if backend == Backend::Vello
            && let Paint::Solid(c) = p
            && coverage::fill_solid(&mut self.pixmap, path, rule, *c)
        {
            return;
        }
        if let Some(cov) = self.cover_by(path, rule, backend) {
            let prep = Prepared::of(p);
            coverage::paint_through(&mut self.pixmap, &shader_paint(p, off, &prep), &cov);
        }
    }
}

/// A stroke with a brush, a width profile, arrowheads or an alignment (see
/// `nvp_core::strokeopts`): the body is a stroked path or a set of polygons, cut to the inside
/// or outside of the outline when it is aligned there; arrowheads come last.
fn draw_planned(
    canvas: &mut Canvas,
    data: &VectorData,
    s: &nvp_core::StrokeStyle,
    outline: &sk::Path,
    rule: sk::FillRule,
    off: (f32, f32),
) {
    use nvp_core::StrokeAlign;
    use nvp_core::strokeopts::{Body, plan};
    let plan = plan(&data.paths, s);
    // Exact-area coverage adds up where two polygons of one set overlap inside a pixel (the
    // pieces of a brush or width profile overlap on purpose, with edges side by side), which
    // would bead their edges; such sets keep tiny-skia's supersampled coverage, which counts
    // every point once.
    let sets = |n: usize| {
        if n > 1 {
            Backend::TinySkia
        } else {
            canvas.backend
        }
    };
    let body_backend = match &plan.body {
        Body::Plain(_) => canvas.backend,
        Body::Polygons(polys) => sets(polys.len()),
    };
    let arrow_backend = sets(plan.arrows.len());
    let body = match &plan.body {
        Body::Plain(paths) => {
            let body = VectorData {
                paths: paths.clone(),
                ..VectorData::default()
            };
            skia_path(&body, off)
                .and_then(|path| coverage::stroke_outline(&path, &line_stroke(s, plan.width)))
        }
        Body::Polygons(polys) => polygon_path(polys, off),
    };
    if let Some(body) = body {
        if plan.align == StrokeAlign::Centre {
            canvas.draw_by(&body, sk::FillRule::Winding, &s.paint, off, body_backend);
        } else if let (Some(mut cov), Some(mut side)) = (
            canvas.cover_by(&body, sk::FillRule::Winding, body_backend),
            canvas.cover(outline, rule),
        ) {
            // Cut to the inside or the outside of the outline.
            if plan.align == StrokeAlign::Outside {
                side.invert();
            }
            cov.intersect(&side);
            let prep = Prepared::of(&s.paint);
            coverage::paint_through(
                &mut canvas.pixmap,
                &shader_paint(&s.paint, off, &prep),
                &cov,
            );
        }
    }
    if let Some(arrows) = polygon_path(&plan.arrows, off) {
        canvas.draw_by(&arrows, sk::FillRule::Winding, &s.paint, off, arrow_backend);
    }
}

/// One stroke of the shape: an even line, or the planned pieces of a brush, profile, arrowheads
/// or an alignment.
fn draw_stroke(
    canvas: &mut Canvas,
    data: &VectorData,
    s: &nvp_core::StrokeStyle,
    path: &sk::Path,
    rule: sk::FillRule,
    off: (f32, f32),
) {
    if s.width <= 0.0 {
        return;
    }
    // Hidden edges also go through the plan: it strokes only the visible runs.
    if nvp_core::strokeopts::needs_plan_on(&data.paths, s) {
        draw_planned(canvas, data, s, path, rule, off);
    } else if let Some(outline) = coverage::stroke_outline(path, &line_stroke(s, s.width)) {
        canvas.draw(&outline, sk::FillRule::Winding, &s.paint, off);
    }
}

/// Premultiplied RGBA8 to straight alpha, with the same rounding as tiny-skia's
/// `PremultipliedColorU8::demultiply` (opaque and empty pixels skip the division).
fn straight_alpha(premultiplied: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; premultiplied.len()];
    for (o, p) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(premultiplied.as_chunks::<4>().0)
    {
        match p[3] {
            0 => {}
            255 => o.copy_from_slice(p),
            a => {
                let a = f64::from(a) / 255.0;
                for c in 0..3 {
                    o[c] = (f64::from(p[c]) / a + 0.5) as u8;
                }
                o[3] = p[3];
            }
        }
    }
    out
}

/// The pixel box (x0, y0, x1, y1, end exclusive) [`render`] draws for this shape without a clip:
/// the outline's bounds plus the room its strokes need. `None` for a shape with nothing to draw.
pub fn pixel_bounds(data: &VectorData) -> Option<(i32, i32, i32, i32)> {
    let mut data = data.expanded().into_owned();
    data.sanitize();
    let b = bounds(&data)?;
    let m = margin(&data);
    let f = |v: f32| v.is_finite().then_some(v);
    Some((
        f((b.x0 - m).floor())? as i32,
        f((b.y0 - m).floor())? as i32,
        f((b.x1 + m).ceil())? as i32,
        f((b.y1 + m).ceil())? as i32,
    ))
}

/// Draws the shape. With `clip` (shape-space `x0, y0, x1, y1`) only that part is drawn, so a
/// shape much bigger than the canvas does not need a huge picture.
///
/// Edges are exact-area coverage (vello_cpu, curves flattened at 0.02 px); paints are
/// tiny-skia shaders. Stored layer pixels and the magnified detail render both come from here,
/// so a shape looks the same at every zoom.
pub fn render(
    data: &VectorData,
    clip: Option<(i32, i32, i32, i32)>,
) -> Result<Rendered, VectorError> {
    render_with(data, clip, Backend::Vello)
}

/// [`render`] with the edges from a chosen rasteriser; `Backend::TinySkia` is the old 4 x 4
/// supersampled coverage, kept as a reference for tests and measurements.
pub fn render_with(
    data: &VectorData,
    clip: Option<(i32, i32, i32, i32)>,
    backend: Backend,
) -> Result<Rendered, VectorError> {
    let mut data = data.expanded().into_owned();
    data.sanitize();
    let b = bounds(&data).ok_or(VectorError::Empty)?;
    let m = margin(&data);
    let (mut x0, mut y0) = ((b.x0 - m).floor() as i32, (b.y0 - m).floor() as i32);
    let (mut x1, mut y1) = ((b.x1 + m).ceil() as i32, (b.y1 + m).ceil() as i32);
    if let Some((cx0, cy0, cx1, cy1)) = clip {
        x0 = x0.max(cx0);
        y0 = y0.max(cy0);
        x1 = x1.min(cx1);
        y1 = y1.min(cy1);
    }
    if x1 <= x0 || y1 <= y0 {
        // Nothing of it is in the clip area.
        return Ok(Rendered {
            width: 1,
            height: 1,
            origin: (x0.min(x1), y0.min(y1)),
            rgba: vec![0; 4],
        });
    }
    let (w, h) = (x1 - x0, y1 - y0);
    if w > MAX_SIDE || h > MAX_SIDE || i64::from(w) * i64::from(h) > MAX_PIXELS {
        return Err(VectorError::TooBig);
    }
    let off = (x0 as f32, y0 as f32);
    let pixmap = sk::Pixmap::new(w as u32, h as u32).ok_or(VectorError::TooBig)?;
    let mut canvas = Canvas { pixmap, backend };
    if let Some(path) = skia_path(&data, off) {
        let rule = match data.fill_rule {
            FillRule::NonZero => sk::FillRule::Winding,
            FillRule::EvenOdd => sk::FillRule::EvenOdd,
        };
        if let Some(fill) = &data.fill {
            canvas.draw(&path, rule, fill, off);
        }
        if let Some(s) = &data.stroke {
            draw_stroke(&mut canvas, &data, s, &path, rule, off);
        }
        // More fills and strokes (Appearance), bottom to top.
        for e in data.extras.iter().filter(|e| e.visible && e.opacity > 0.0) {
            match &e.kind {
                nvp_core::ExtraKind::Fill(p) => {
                    canvas.draw(&path, rule, &nvp_core::Extra::faded(p, e.opacity), off);
                }
                nvp_core::ExtraKind::Stroke(st) => {
                    let st = nvp_core::StrokeStyle {
                        paint: nvp_core::Extra::faded(&st.paint, e.opacity),
                        ..st.clone()
                    };
                    draw_stroke(&mut canvas, &data, &st, &path, rule, off);
                }
            }
        }
    }
    let rgba = straight_alpha(canvas.pixmap.data());
    Ok(Rendered {
        width: w as u32,
        height: h as u32,
        origin: (x0, y0),
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::{ellipse, line, rectangle};
    use nvp_core::{GradientStop, StrokeStyle, SubPath};

    fn px(r: &Rendered, x: i32, y: i32) -> [u8; 4] {
        let (lx, ly) = (x - r.origin.0, y - r.origin.1);
        if lx < 0 || ly < 0 || lx >= r.width as i32 || ly >= r.height as i32 {
            return [0; 4]; // outside the picture: nothing drawn there
        }
        let (lx, ly) = (lx as u32, ly as u32);
        let i = ((ly * r.width + lx) * 4) as usize;
        [r.rgba[i], r.rgba[i + 1], r.rgba[i + 2], r.rgba[i + 3]]
    }

    fn filled(path: SubPath, color: [u8; 4]) -> VectorData {
        VectorData {
            paths: vec![path],
            fill: Some(Paint::Solid(color)),
            ..VectorData::default()
        }
    }

    #[test]
    fn a_filled_rectangle_has_its_colour_inside_and_nothing_outside() {
        let r = render(
            &filled(rectangle(10.0, 20.0, 50.0, 40.0), [200, 30, 10, 255]),
            None,
        )
        .unwrap();
        assert_eq!(px(&r, 30, 30), [200, 30, 10, 255]);
        assert_eq!(px(&r, 10, 20), [200, 30, 10, 255]);
        assert_eq!(px(&r, 9, 30)[3], 0);
        assert_eq!(px(&r, 30, 41)[3], 0);
        // The picture starts a little before the shape so soft edges fit.
        assert!(r.origin.0 < 10 && r.origin.1 < 20);
    }

    fn patterned(kind: u32, scale: f32, angle: f32, offset: (f32, f32)) -> VectorData {
        let mut pp = nvp_core::PatternPaint::builtin(kind, [0.0; 3], [1.0; 3], scale);
        pp.angle = angle;
        pp.offset = offset;
        VectorData {
            paths: vec![rectangle(0.0, 0.0, 200.0, 100.0)],
            fill: Some(Paint::Pattern(pp)),
            ..VectorData::default()
        }
    }

    #[test]
    fn a_pattern_fill_repeats_with_its_period_and_has_no_seams() {
        // Vertical stripes, one repeat = 20 units: the picture must repeat every 20 pixels at
        // every row and column, including across the tile borders at multiples of 20.
        let r = render(&patterned(0, 20.0, 0.0, (0.0, 0.0)), None).unwrap();
        for y in [3, 50, 97] {
            for x in 2..150 {
                let (a, b) = (px(&r, x, y), px(&r, x + 20, y));
                for c in 0..3 {
                    assert!(
                        (i32::from(a[c]) - i32::from(b[c])).abs() <= 3,
                        "x {x} y {y}: {a:?} vs {b:?}"
                    );
                }
            }
        }
        // And it is a pattern: dark and light both occur within one repeat.
        let row: Vec<u8> = (0..20).map(|x| px(&r, 40 + x, 50)[0]).collect();
        assert!(
            row.iter().any(|v| *v < 40) && row.iter().any(|v| *v > 215),
            "{row:?}"
        );
        // Every pixel inside is opaque (the tile has no transparent seams).
        assert!((1..199).all(|x| px(&r, x, 50)[3] == 255));
    }

    #[test]
    fn a_pattern_offset_slides_it_and_an_angle_turns_it() {
        let a = render(&patterned(0, 20.0, 0.0, (0.0, 0.0)), None).unwrap();
        let b = render(&patterned(0, 20.0, 0.0, (5.0, 0.0)), None).unwrap();
        // Moving by 5 shifts every column by 5.
        for x in 30..60 {
            let (p, q) = (px(&a, x, 50), px(&b, x + 5, 50));
            assert!((i32::from(p[0]) - i32::from(q[0])).abs() <= 4, "{x}");
        }
        // Turned by 90 degrees the stripes run across: constant along x, changing along y.
        let t = render(&patterned(0, 20.0, 90.0, (0.0, 0.0)), None).unwrap();
        let along_x: Vec<u8> = (30..60).map(|x| px(&t, x, 40)[0]).collect();
        assert!(
            along_x
                .windows(2)
                .all(|w| (i32::from(w[0]) - i32::from(w[1])).abs() <= 4)
        );
        let along_y: Vec<u8> = (30..50).map(|y| px(&t, 40, y)[0]).collect();
        assert!(along_y.iter().any(|v| *v < 40) && along_y.iter().any(|v| *v > 215));
    }

    #[test]
    fn a_picture_pattern_in_a_stroke_and_an_alpha_pattern_render() {
        let img = nvp_core::fill::PatternImage::new(
            "t",
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        )
        .unwrap();
        let mut pp = nvp_core::PatternPaint::image(img, 5.0);
        let mut d = VectorData {
            paths: vec![line(10.0, 50.0, 190.0, 50.0)],
            fill: None,
            stroke: Some(StrokeStyle {
                paint: Paint::Pattern(pp.clone()),
                ..StrokeStyle::solid([0, 0, 0, 255], 20.0)
            }),
            ..VectorData::default()
        };
        let r = render(&d, None).unwrap();
        // Inside the stroke there are red, green, blue and yellow texels; outside nothing.
        let colours: std::collections::HashSet<[u8; 4]> = (20..60).map(|x| px(&r, x, 45)).collect();
        assert!(colours.len() >= 4, "{colours:?}");
        assert_eq!(px(&r, 100, 30)[3], 0);
        // Half alpha halves the opacity.
        pp.alpha = 0.5;
        d.stroke.as_mut().unwrap().paint = Paint::Pattern(pp);
        let h = render(&d, None).unwrap();
        let a = px(&h, 100, 45)[3];
        assert!((120..=135).contains(&a), "{a}");
    }

    #[test]
    fn half_covered_pixels_are_half_transparent() {
        let r = render(
            &filled(rectangle(10.5, 10.0, 40.0, 30.0), [0, 0, 0, 255]),
            None,
        )
        .unwrap();
        let edge = px(&r, 10, 20);
        assert!((100..=156).contains(&edge[3]), "{edge:?}");
    }

    /// A blue square 20..80 with a red 10 px outline whose top edge (node 0 -> 1) is hidden.
    pub(crate) fn hidden_top(cap: LineCap) -> VectorData {
        let mut path = SubPath {
            nodes: vec![
                Node::corner(20.0, 20.0),
                Node::corner(80.0, 20.0),
                Node::corner(80.0, 80.0),
                Node::corner(20.0, 80.0),
            ],
            closed: true,
        };
        path.set_edge_hidden(0, true);
        let mut d = filled(path, [0, 0, 255, 255]);
        d.stroke = Some(StrokeStyle {
            cap,
            ..StrokeStyle::solid([255, 0, 0, 255], 10.0)
        });
        d
    }

    #[test]
    fn a_hidden_edge_draws_no_stroke_but_keeps_the_fill_and_the_ends_get_the_cap() {
        for backend in [Backend::Vello, Backend::TinySkia] {
            let r = render_with(&hidden_top(LineCap::Butt), None, backend).unwrap();
            assert_eq!(
                px(&r, 50, 16)[3],
                0,
                "{backend:?}: no line above the hidden edge"
            );
            assert_eq!(
                px(&r, 50, 22),
                [0, 0, 255, 255],
                "the fill reaches the hidden edge"
            );
            assert_eq!(
                px(&r, 16, 50),
                [255, 0, 0, 255],
                "the left edge has its line"
            );
            assert_eq!(px(&r, 84, 50), [255, 0, 0, 255], "the right edge too");
            assert_eq!(px(&r, 50, 84), [255, 0, 0, 255], "and the bottom");
            // Butt ends stop at the corner; a square cap reaches 5 px past it.
            assert_eq!(px(&r, 17, 17)[3], 0, "{backend:?}: butt end");
            let sq = render_with(&hidden_top(LineCap::Square), None, backend).unwrap();
            assert_eq!(px(&sq, 17, 17), [255, 0, 0, 255], "{backend:?}: square cap");
            let round = render_with(&hidden_top(LineCap::Round), None, backend).unwrap();
            assert_eq!(px(&round, 18, 18)[0], 255, "{backend:?}: round cap");
            assert_eq!(
                px(&round, 15, 15)[3],
                0,
                "{backend:?}: round cap ends at 5 px"
            );
            // Showing the edge again draws the whole outline.
            let mut all = hidden_top(LineCap::Butt);
            all.paths[0].set_edge_hidden(0, false);
            let r = render_with(&all, None, backend).unwrap();
            assert_eq!(px(&r, 50, 16), [255, 0, 0, 255]);
        }
    }

    #[test]
    fn hidden_edges_work_with_alignment_dashes_brushes_profiles_and_extras() {
        let base = hidden_top(LineCap::Butt);
        let mut cases: Vec<(&str, VectorData)> = Vec::new();
        let mut inside = base.clone();
        inside.stroke.as_mut().unwrap().opts.align = nvp_core::StrokeAlign::Inside;
        cases.push(("inside", inside));
        let mut outside = base.clone();
        outside.stroke.as_mut().unwrap().opts.align = nvp_core::StrokeAlign::Outside;
        cases.push(("outside", outside));
        let mut dashed = base.clone();
        dashed.stroke.as_mut().unwrap().dash = vec![6.0, 3.0];
        cases.push(("dashed", dashed));
        let mut brush = base.clone();
        brush.stroke.as_mut().unwrap().brush = Some(nvp_core::PathBrush::tapered());
        cases.push(("tapered brush", brush));
        let mut profile = base.clone();
        profile.stroke.as_mut().unwrap().opts.profile = Some(nvp_core::WidthProfile::preset(
            nvp_core::ProfilePreset::Pressure,
        ));
        cases.push(("profile", profile));
        let mut extra = base.clone();
        extra.stroke = None;
        extra.extras = vec![nvp_core::Extra::stroke(StrokeStyle::solid(
            [255, 0, 0, 255],
            10.0,
        ))];
        cases.push(("extra stroke", extra));
        for (name, d) in cases {
            let r = render(&d, None).unwrap();
            // Above the hidden edge nothing; the left edge has red ink somewhere across it.
            for x in [40, 50, 60] {
                assert_eq!(px(&r, x, 15)[3], 0, "{name}: nothing above the hidden edge");
                let p = px(&r, x, 22);
                assert!(
                    p[0] == 0 && p[2] == 255,
                    "{name}: fill only below it, {p:?}"
                );
            }
            let red = (12..=28).any(|x| {
                let p = px(&r, x, 50);
                p[0] > 200 && p[3] > 200
            });
            assert!(red, "{name}: the left edge keeps its line");
        }
    }

    #[test]
    fn strokes_even_odd_holes_and_dashes() {
        // Stroke only: the inside stays empty.
        let mut d = filled(rectangle(20.0, 20.0, 80.0, 80.0), [0, 0, 0, 255]);
        d.fill = None;
        d.stroke = Some(StrokeStyle::solid([255, 0, 0, 255], 10.0));
        let r = render(&d, None).unwrap();
        assert_eq!(px(&r, 50, 50)[3], 0, "no fill inside");
        assert_eq!(px(&r, 20, 50), [255, 0, 0, 255], "on the edge");
        assert_eq!(
            px(&r, 16, 50),
            [255, 0, 0, 255],
            "stroke reaches 5 px outside"
        );
        assert_eq!(px(&r, 13, 50)[3], 0);

        // Even-odd turns the inner square into a hole.
        let mut h = filled(rectangle(0.0, 0.0, 100.0, 100.0), [0, 0, 255, 255]);
        h.paths.push(rectangle(25.0, 25.0, 75.0, 75.0));
        h.fill_rule = FillRule::EvenOdd;
        let r = render(&h, None).unwrap();
        assert_eq!(px(&r, 50, 50)[3], 0);
        assert_eq!(px(&r, 10, 10), [0, 0, 255, 255]);

        // A dashed line has gaps.
        let l = VectorData {
            paths: vec![line(0.0, 10.0, 100.0, 10.0)],
            fill: None,
            stroke: Some(StrokeStyle {
                dash: vec![10.0, 10.0],
                ..StrokeStyle::solid([0, 0, 0, 255], 4.0)
            }),
            ..VectorData::default()
        };
        let r = render(&l, None).unwrap();
        assert_eq!(px(&r, 5, 10)[3], 255);
        assert_eq!(px(&r, 15, 10)[3], 0);
        assert_eq!(px(&r, 25, 10)[3], 255);
    }

    #[test]
    fn gradient_spread_and_dash_offset_change_what_is_drawn() {
        // Red to blue over x 0..50 on a 100 px wide bar.
        let ramp = |spread| Paint::Linear {
            from: (0.0, 0.0),
            to: (50.0, 0.0),
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: [255, 0, 0, 255],
                },
                GradientStop {
                    pos: 1.0,
                    color: [0, 0, 255, 255],
                },
            ],
            spread,
        };
        let mut d = filled(rectangle(0.0, 0.0, 100.0, 20.0), [0, 0, 0, 255]);
        let mut at = |spread, x| {
            d.fill = Some(ramp(spread));
            px(&render(&d, None).unwrap(), x, 10)
        };
        // x = 75 is half way into the second period.
        let pad = at(nvp_core::Spread::Pad, 75);
        assert!(
            pad[2] > 240 && pad[0] < 15,
            "pad holds the last colour {pad:?}"
        );
        let rep = at(nvp_core::Spread::Repeat, 75);
        assert!(
            (i32::from(rep[0]) - 128).abs() < 14,
            "repeat starts over {rep:?}"
        );
        let refl = at(nvp_core::Spread::Reflect, 75);
        assert!(
            (i32::from(refl[0]) - 128).abs() < 14,
            "reflect mid {refl:?}"
        );
        // Near x = 60 repeat is back at red, reflect is still mostly blue.
        let (rep, refl) = (
            at(nvp_core::Spread::Repeat, 52),
            at(nvp_core::Spread::Reflect, 52),
        );
        assert!(rep[0] > 230, "{rep:?}");
        assert!(refl[2] > 230, "{refl:?}");
        // Radial: the ring beyond the radius repeats.
        d.fill = Some(Paint::Radial {
            center: (50.0, 10.0),
            radius: 10.0,
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: [255, 255, 255, 255],
                },
                GradientStop {
                    pos: 1.0,
                    color: [0, 0, 0, 255],
                },
            ],
            spread: nvp_core::Spread::Repeat,
            warp: None,
        });
        let r = render(&d, None).unwrap();
        assert!(
            px(&r, 50, 10)[0] > 220 && px(&r, 89, 10)[0] < 80,
            "centre bright: {:?} {:?}",
            px(&r, 50, 10),
            px(&r, 89, 10)
        );
        assert!(
            px(&r, 71, 10)[0] > 200,
            "just past the radius it is bright again"
        );

        // A dash offset moves the pattern: with 10 on / 10 off, offset 10 turns x = 5 off.
        let line_with = |offset: f32| VectorData {
            paths: vec![line(0.0, 10.0, 100.0, 10.0)],
            fill: None,
            stroke: Some(StrokeStyle {
                dash: vec![10.0, 10.0],
                opts: nvp_core::StrokeOpts {
                    dash_offset: offset,
                    ..Default::default()
                },
                ..StrokeStyle::solid([0, 0, 0, 255], 4.0)
            }),
            ..VectorData::default()
        };
        let r0 = render(&line_with(0.0), None).unwrap();
        let r10 = render(&line_with(10.0), None).unwrap();
        assert_eq!((px(&r0, 5, 10)[3], px(&r0, 15, 10)[3]), (255, 0));
        assert_eq!((px(&r10, 5, 10)[3], px(&r10, 15, 10)[3]), (0, 255));
        let neg = render(&line_with(-10.0), None).unwrap();
        assert_eq!((px(&neg, 5, 10)[3], px(&neg, 15, 10)[3]), (0, 255));
    }

    #[test]
    fn gradients_run_between_their_stops() {
        let mut d = filled(rectangle(0.0, 0.0, 100.0, 20.0), [0, 0, 0, 255]);
        d.fill = Some(Paint::Linear {
            from: (0.0, 0.0),
            to: (100.0, 0.0),
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: [255, 0, 0, 255],
                },
                GradientStop {
                    pos: 1.0,
                    color: [0, 0, 255, 255],
                },
            ],
            spread: Default::default(),
        });
        let r = render(&d, None).unwrap();
        let (a, b, mid) = (px(&r, 2, 10), px(&r, 97, 10), px(&r, 50, 10));
        assert!(a[0] > 240 && a[2] < 15, "{a:?}");
        assert!(b[2] > 240 && b[0] < 15, "{b:?}");
        assert!(
            (mid[0] as i32 - 128).abs() < 12 && (mid[2] as i32 - 128).abs() < 12,
            "{mid:?}"
        );

        d.fill = Some(Paint::Radial {
            center: (50.0, 10.0),
            radius: 40.0,
            warp: None,
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: [255, 255, 255, 255],
                },
                GradientStop {
                    pos: 1.0,
                    color: [0, 0, 0, 255],
                },
            ],
            spread: Default::default(),
        });
        let r = render(&d, None).unwrap();
        assert!(px(&r, 50, 10)[0] > 240 && px(&r, 2, 10)[0] < 40);
        // A gradient with no length does not crash; it becomes a flat colour.
        d.fill = Some(Paint::Linear {
            from: (5.0, 5.0),
            to: (5.0, 5.0),
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: [1, 2, 3, 255],
                },
                GradientStop {
                    pos: 1.0,
                    color: [9, 8, 7, 255],
                },
            ],
            spread: Default::default(),
        });
        assert_eq!(px(&render(&d, None).unwrap(), 50, 10), [9, 8, 7, 255]);
    }

    #[test]
    fn clipping_limits_the_picture_and_the_limits_are_enforced() {
        let big = filled(ellipse(0.0, 0.0, 50_000.0, 50_000.0), [0, 0, 0, 255]);
        assert_eq!(render(&big, None).err(), Some(VectorError::TooBig));
        // Clipped to a canvas-sized window it is fine, and fully covered there.
        let r = render(&big, Some((0, 0, 400, 300))).unwrap();
        assert_eq!((r.width, r.height, r.origin), (400, 300, (0, 0)));
        assert_eq!(px(&r, 399, 299), [0, 0, 0, 255]);
        // A shape outside the clip window is a tiny empty picture.
        let far = filled(rectangle(1000.0, 1000.0, 1100.0, 1100.0), [0, 0, 0, 255]);
        let r = render(&far, Some((0, 0, 400, 300))).unwrap();
        assert_eq!((r.width, r.height), (1, 1));
        assert_eq!(r.rgba, vec![0; 4]);
        assert_eq!(
            render(&VectorData::default(), None).err(),
            Some(VectorError::Empty)
        );
    }

    #[test]
    fn hostile_values_do_not_crash_the_renderer() {
        let mut d = filled(rectangle(0.0, 0.0, 30.0, 30.0), [0, 0, 0, 255]);
        d.paths[0].nodes[1].x = f32::NAN;
        d.paths[0].nodes[2].h_out = Some((f32::INFINITY, 1.0e30));
        d.stroke = Some(StrokeStyle {
            dash: vec![0.0, 0.0, 1.0],
            miter_limit: f32::NAN,
            ..StrokeStyle::solid([0, 0, 0, 255], f32::INFINITY)
        });
        assert!(render(&d, Some((-100, -100, 500, 500))).is_ok());
        // A path with one node still draws a (round-capped) dot or nothing, never a panic.
        let single = VectorData {
            paths: vec![SubPath {
                nodes: vec![nvp_core::Node::corner(5.0, 5.0)],
                closed: true,
            }],
            stroke: Some(StrokeStyle {
                cap: LineCap::Round,
                ..StrokeStyle::solid([0, 0, 0, 255], 8.0)
            }),
            ..VectorData::default()
        };
        assert!(render(&single, None).is_ok());
    }

    fn alpha(r: &Rendered, x: i32, y: i32) -> u8 {
        let (px, py) = (x - r.origin.0, y - r.origin.1);
        if px < 0 || py < 0 || px >= r.width as i32 || py >= r.height as i32 {
            return 0;
        }
        r.rgba[((py as u32 * r.width + px as u32) * 4 + 3) as usize]
    }

    fn brush_line(brush: nvp_core::PathBrush, width: f32) -> VectorData {
        VectorData {
            paths: vec![SubPath {
                nodes: vec![Node::corner(10.0, 40.0), Node::corner(210.0, 40.0)],
                closed: false,
            }],
            fill: None,
            stroke: Some(StrokeStyle {
                brush: Some(brush),
                ..StrokeStyle::solid([200, 30, 30, 255], width)
            }),
            fill_rule: FillRule::NonZero,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }
    }

    #[test]
    fn a_tapered_brush_is_pointed_at_the_ends_and_full_in_the_middle() {
        let r = render(&brush_line(nvp_core::PathBrush::tapered(), 24.0), None).unwrap();
        let thickness = |x: i32| (0..80).filter(|&y| alpha(&r, x, y) > 127).count();
        assert!(thickness(14) <= 4, "near the start: {}", thickness(14));
        assert!(thickness(206) <= 4, "near the end: {}", thickness(206));
        assert!(
            (thickness(110) as i32 - 24).abs() <= 1,
            "middle: {}",
            thickness(110)
        );
        assert!(thickness(40) > thickness(14) && thickness(40) < thickness(110));
        // The colour is the stroke colour.
        let i = (((40 - r.origin.1) as u32 * r.width + (110 - r.origin.0) as u32) * 4) as usize;
        assert_eq!(&r.rgba[i..i + 3], &[200, 30, 30]);
    }

    #[test]
    fn a_stamp_brush_draws_separate_shapes_with_gaps_between() {
        let b = nvp_core::PathBrush::Stamp {
            shape: nvp_core::StampShape::Square,
            spacing: 2.0,
            follow: true,
            size_jitter: 0.0,
            offset_jitter: 0.0,
            seed: 1,
        };
        // Width 10, spacing 20: squares centred at x = 10, 30, 50 ... 210, each 10 wide.
        let r = render(&brush_line(b, 10.0), None).unwrap();
        for centre in [30, 70, 150] {
            assert_eq!(alpha(&r, centre, 40), 255, "stamp at {centre}");
            assert_eq!(alpha(&r, centre, 40 - 4), 255);
            assert_eq!(alpha(&r, centre, 40 - 8), 0, "above the stamp");
        }
        for gap in [20, 60, 100] {
            assert_eq!(alpha(&r, gap, 40), 0, "gap at {gap}");
        }
    }

    #[test]
    fn brushes_make_room_for_themselves_and_survive_hostile_numbers() {
        let b = nvp_core::PathBrush::Stamp {
            shape: nvp_core::StampShape::Star,
            spacing: 1.0,
            follow: false,
            size_jitter: 1.0,
            offset_jitter: 1.0,
            seed: 3,
        };
        let data = brush_line(b, 40.0);
        let r = render(&data, None).unwrap();
        // Everything painted lies inside the picture (nothing is cut off at the edge).
        for x in 0..r.width as usize {
            assert_eq!(r.rgba[x * 4 + 3], 0, "top row is empty at column {x}");
            let last = (r.height as usize - 1) * r.width as usize + x;
            assert_eq!(r.rgba[last * 4 + 3], 0, "bottom row is empty at column {x}");
        }
        // Absurd values are brought in range by the renderer's own sanitising.
        let mut hostile = brush_line(nvp_core::PathBrush::tapered(), 30.0);
        if let Some(s) = &mut hostile.stroke {
            s.brush = Some(nvp_core::PathBrush::Stamp {
                shape: nvp_core::StampShape::Circle,
                spacing: f32::NAN,
                follow: true,
                size_jitter: f32::INFINITY,
                offset_jitter: -9.0,
                seed: 0,
            });
        }
        assert!(render(&hostile, None).is_ok());
        // A zero-width brush draws nothing but is not an error.
        let zero = brush_line(nvp_core::PathBrush::tapered(), 0.0);
        let r = render(&zero, None).unwrap();
        assert!(r.rgba.chunks(4).all(|p| p[3] == 0));
    }

    #[test]
    fn extra_fills_and_strokes_are_drawn_over_the_shapes_own_look_in_order() {
        use nvp_core::{Extra, Paint};
        let mut d = filled(rectangle(20.0, 20.0, 80.0, 80.0), [255, 0, 0, 255]);
        // Nothing extra: as before.
        let base = render(&d, None).unwrap();
        d.extras = vec![
            Extra::fill(Paint::Solid([0, 0, 255, 255])),
            Extra::stroke(StrokeStyle::solid([0, 255, 0, 255], 10.0)),
        ];
        let r = render(&d, None).unwrap();
        assert_eq!(px(&base, 50, 50), [255, 0, 0, 255]);
        assert_eq!(px(&r, 50, 50), [0, 0, 255, 255], "the extra fill is on top");
        assert_eq!(
            px(&r, 22, 50),
            [0, 255, 0, 255],
            "the extra stroke is centred on the edge"
        );
        assert_eq!(px(&r, 16, 50), [0, 255, 0, 255], "and reaches outside");
        // A hidden entry, or one with no opacity, draws nothing.
        d.extras[0].visible = false;
        d.extras[1].opacity = 0.0;
        let r = render(&d, None).unwrap();
        assert_eq!(px(&r, 50, 50), [255, 0, 0, 255]);
        assert_eq!(px(&r, 16, 50)[3], 0);
        // Half opacity blends with what is below.
        d.extras = vec![Extra::fill(Paint::Solid([0, 0, 255, 255]))];
        d.extras[0].opacity = 0.5;
        let r = render(&d, None).unwrap();
        let p = px(&r, 50, 50);
        assert!(
            p[0] > 100 && p[0] < 155 && p[2] > 100 && p[2] < 155,
            "{p:?}"
        );
    }

    #[test]
    fn an_extra_stroke_keeps_its_own_alignment_and_room() {
        use nvp_core::{Extra, StrokeAlign};
        let mut d = filled(rectangle(20.0, 20.0, 80.0, 80.0), [0, 0, 0, 255]);
        d.fill = None;
        let mut st = StrokeStyle::solid([255, 0, 0, 255], 10.0);
        st.opts.align = StrokeAlign::Outside;
        d.extras = vec![Extra::stroke(st)];
        let r = render(&d, None).unwrap();
        assert_eq!(px(&r, 15, 50), [255, 0, 0, 255]);
        assert_eq!(px(&r, 25, 50)[3], 0, "nothing inside");
        assert!(r.origin.0 <= 10, "room for the outside half");
    }

    fn outline_only(width: f32, align: nvp_core::StrokeAlign) -> VectorData {
        let mut d = filled(rectangle(20.0, 20.0, 80.0, 80.0), [0, 0, 0, 255]);
        d.fill = None;
        let mut st = StrokeStyle::solid([255, 0, 0, 255], width);
        st.opts.align = align;
        d.stroke = Some(st);
        d
    }

    #[test]
    fn a_line_aligned_inside_or_outside_stays_on_its_side_of_the_outline() {
        use nvp_core::StrokeAlign;
        let inside = render(&outline_only(10.0, StrokeAlign::Inside), None).unwrap();
        assert_eq!(px(&inside, 25, 50), [255, 0, 0, 255], "inside the outline");
        assert_eq!(px(&inside, 50, 50)[3], 0, "not in the middle");
        assert_eq!(px(&inside, 17, 50)[3], 0, "nothing outside");
        assert_eq!(px(&inside, 31, 50)[3], 0, "only 10 px wide");
        let outside = render(&outline_only(10.0, StrokeAlign::Outside), None).unwrap();
        assert_eq!(
            px(&outside, 15, 50),
            [255, 0, 0, 255],
            "outside the outline"
        );
        assert_eq!(px(&outside, 25, 50)[3], 0, "nothing inside");
        assert_eq!(px(&outside, 8, 50)[3], 0, "only 10 px wide");
        // The picture is big enough for the outside half.
        assert!(outside.origin.0 <= 10);
        let centre = render(&outline_only(10.0, StrokeAlign::Centre), None).unwrap();
        assert_eq!(px(&centre, 17, 50), [255, 0, 0, 255]);
        assert_eq!(px(&centre, 23, 50), [255, 0, 0, 255]);
    }

    #[test]
    fn arrowheads_are_drawn_beyond_the_width_of_the_line_and_the_line_stops_at_the_head() {
        use nvp_core::{Arrow, ArrowShape};
        let mut d = VectorData {
            paths: vec![line(10.0, 50.0, 90.0, 50.0)],
            fill: None,
            ..VectorData::default()
        };
        let mut st = StrokeStyle::solid([255, 0, 0, 255], 4.0);
        d.stroke = Some(st.clone());
        let plain = render(&d, None).unwrap();
        assert_eq!(px(&plain, 76, 44)[3], 0);
        st.opts.arrow_end = Some(Arrow::new(ArrowShape::Triangle));
        d.stroke = Some(st);
        let arrow = render(&d, None).unwrap();
        assert_eq!(
            px(&arrow, 76, 45),
            [255, 0, 0, 255],
            "the head is wider than the line"
        );
        assert_eq!(px(&arrow, 86, 50)[3], 255);
        assert!(px(&arrow, 89, 50)[3] > 0, "the tip is on the end");
        assert_eq!(px(&arrow, 91, 50)[3], 0);
        assert_eq!(px(&arrow, 20, 50), [255, 0, 0, 255]);
    }

    #[test]
    fn a_width_profile_thins_the_ends() {
        use nvp_core::{ProfilePreset, WidthProfile};
        let mut d = VectorData {
            paths: vec![line(10.0, 50.0, 190.0, 50.0)],
            fill: None,
            ..VectorData::default()
        };
        let mut st = StrokeStyle::solid([0, 0, 0, 255], 20.0);
        st.opts.profile = Some(WidthProfile::preset(ProfilePreset::TaperBoth));
        d.stroke = Some(st);
        let r = render(&d, None).unwrap();
        assert_eq!(px(&r, 100, 42)[3], 255, "thick in the middle");
        assert_eq!(px(&r, 20, 45)[3], 0, "thin near the start");
        assert_eq!(px(&r, 180, 45)[3], 0, "thin near the end");
        assert!(px(&r, 20, 50)[3] > 0);
    }

    #[test]
    fn a_profiled_ring_is_thicker_where_the_profile_says_and_has_no_seams() {
        use nvp_core::{ProfilePreset, WidthProfile};
        let mut d = VectorData {
            paths: vec![crate::ellipse(100.0, 100.0, 70.0, 70.0)],
            fill: None,
            ..VectorData::default()
        };
        let mut st = StrokeStyle::solid([0, 0, 0, 255], 16.0);
        st.opts.profile = Some(WidthProfile::preset(ProfilePreset::Wave));
        d.stroke = Some(st);
        let r = render(&d, None).unwrap();
        // Every sampled point of the centre line is covered (no holes or seams) and the
        // thickness of the ring varies.
        let alpha = |x: f32, y: f32| px(&r, x as i32, y as i32)[3];
        for k in 0..360 {
            let a = (k as f32).to_radians();
            let (x, y) = (100.0 + 70.0 * a.cos(), 100.0 + 70.0 * a.sin());
            assert!(alpha(x, y) > 250, "hole at {k} degrees");
        }
        let thickness = |deg: f32| -> usize {
            let a = deg.to_radians();
            (-12..=12)
                .filter(|i| {
                    let rr = 70.0 + *i as f32;
                    alpha(100.0 + rr * a.cos(), 100.0 + rr * a.sin()) > 128
                })
                .count()
        };
        let widths: Vec<usize> = (0..8).map(|k| thickness(k as f32 * 45.0 + 2.0)).collect();
        assert!(
            widths.iter().max().unwrap() > &(widths.iter().min().unwrap() + 4),
            "{widths:?}"
        );
    }

    #[test]
    fn a_hole_of_a_compound_shape_stays_a_hole_when_its_nodes_move() {
        // A frame: outer square and inner square in one shape (even-odd).
        let mut d = filled(rectangle(10.0, 10.0, 110.0, 110.0), [0, 0, 0, 255]);
        d.paths.push(rectangle(40.0, 40.0, 80.0, 80.0));
        d.fill_rule = FillRule::EvenOdd;
        let before = render(&d, None).unwrap();
        assert_eq!(px(&before, 60, 60)[3], 0, "hole");
        assert_eq!(px(&before, 20, 20)[3], 255);
        // Move the two right-hand nodes of the hole (path 1, nodes 1 and 2) and a node of the
        // outer square: the hole follows its nodes and stays empty.
        crate::move_nodes(&mut d.paths, &[(1, 1), (1, 2)], 15.0, 0.0);
        crate::move_nodes(&mut d.paths, &[(0, 2)], 10.0, 10.0);
        let after = render(&d, None).unwrap();
        assert_eq!(px(&after, 60, 60)[3], 0, "still a hole");
        assert_eq!(px(&after, 90, 60)[3], 0, "the hole grew to the right");
        assert_eq!(px(&after, 20, 20)[3], 255, "the frame is still filled");
        assert_eq!(px(&after, 112, 112)[3], 255, "the outer corner moved out");
        assert_eq!(
            px(&after, 100, 60)[3],
            255,
            "the frame is closed on the right"
        );
    }

    /// Mean and largest difference of all channels between two renders of the same shape.
    fn difference(a: &Rendered, b: &Rendered) -> (f64, u8) {
        assert_eq!((a.width, a.height, a.origin), (b.width, b.height, b.origin));
        let (mut sum, mut max) = (0u64, 0u8);
        for (p, q) in a.rgba.chunks(4).zip(b.rgba.chunks(4)) {
            // Colour only counts as much as the pixel is visible.
            let (pa, qa) = (u32::from(p[3]), u32::from(q[3]));
            for c in 0..4 {
                let d = if c == 3 {
                    p[3].abs_diff(q[3])
                } else {
                    ((u32::from(p[c]) * pa).abs_diff(u32::from(q[c]) * qa) / 255) as u8
                };
                sum += u64::from(d);
                max = max.max(d);
            }
        }
        (sum as f64 / a.rgba.len() as f64, max)
    }

    #[test]
    fn every_paint_and_stroke_kind_looks_the_same_with_both_rasterisers() {
        use nvp_core::{Arrow, ArrowShape, Extra, PathBrush, RadialWarp, Spread, StrokeAlign};
        let stops = vec![
            GradientStop {
                pos: 0.0,
                color: [255, 0, 0, 255],
            },
            GradientStop {
                pos: 1.0,
                color: [0, 0, 255, 128],
            },
        ];
        let mut cases: Vec<(&str, VectorData)> = Vec::new();
        let mut base = filled(ellipse(60.0, 50.0, 45.0, 30.0), [10, 200, 30, 255]);
        cases.push(("solid", base.clone()));
        base.fill = Some(Paint::Linear {
            from: (20.0, 0.0),
            to: (60.0, 0.0),
            stops: stops.clone(),
            spread: Spread::Reflect,
        });
        cases.push(("linear reflect", base.clone()));
        base.fill = Some(Paint::Radial {
            center: (60.0, 50.0),
            radius: 20.0,
            stops: stops.clone(),
            spread: Spread::Repeat,
            warp: Some(RadialWarp {
                matrix: [1.5, 0.3, 0.0, 0.8, 60.0, 50.0],
                center: (0.0, 0.0),
                focus: (5.0, 3.0),
                radius: 20.0,
            }),
        });
        cases.push(("focal radial repeat", base.clone()));
        cases.push(("pattern", patterned(1, 12.0, 30.0, (3.0, 1.0))));
        let mut stroked = base.clone();
        stroked.fill = None;
        stroked.stroke = Some(StrokeStyle {
            dash: vec![9.0, 4.0, 2.0],
            ..StrokeStyle::solid([0, 0, 0, 200], 5.0)
        });
        cases.push(("dashed", stroked.clone()));
        for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
            let mut s = StrokeStyle::solid([200, 0, 100, 255], 8.0);
            s.opts.align = align;
            stroked.stroke = Some(s);
            cases.push(("aligned", stroked.clone()));
        }
        let mut s = StrokeStyle::solid([0, 0, 0, 255], 3.0);
        s.opts.arrow_end = Some(Arrow::new(ArrowShape::Triangle));
        cases.push((
            "arrow",
            VectorData {
                paths: vec![line(10.0, 10.0, 100.0, 70.0)],
                fill: None,
                stroke: Some(s),
                ..VectorData::default()
            },
        ));
        cases.push(("brush", brush_line(PathBrush::tapered(), 18.0)));
        let mut extras = filled(rectangle(10.5, 10.5, 90.0, 70.0), [255, 255, 0, 255]);
        extras.extras = vec![
            Extra::fill(Paint::Solid([0, 0, 255, 255])),
            Extra::stroke(StrokeStyle::solid([0, 255, 0, 255], 4.0)),
        ];
        extras.extras[0].opacity = 0.4;
        cases.push(("extras", extras));
        for (name, d) in cases {
            let new = render(&d, None).unwrap();
            let old = render_with(&d, None, Backend::TinySkia).unwrap();
            let (mean, max) = difference(&new, &old);
            // Only the edges differ (tiny-skia is off by up to about 46 of 255 there).
            assert!(mean < 1.5 && max <= 64, "{name}: mean {mean:.2}, max {max}");
            // And the result is drawn at all.
            assert!(new.rgba.chunks(4).any(|p| p[3] > 0), "{name}");
        }
    }

    #[test]
    fn solid_colours_are_exact_inside_and_partly_covered_pixels_are_exact_too() {
        let r = render(
            &filled(rectangle(10.25, 10.0, 40.0, 30.0), [40, 80, 120, 200]),
            None,
        )
        .unwrap();
        assert_eq!(px(&r, 20, 20), [40, 80, 120, 200]);
        // Three quarters of the pixel at x = 10 is covered: alpha 0.75 x 200 = 150.
        let edge = px(&r, 10, 20);
        assert!((149..=151).contains(&edge[3]), "{edge:?}");
        assert!((edge[0] as i32 - 40).abs() <= 1, "{edge:?}");
    }
}
