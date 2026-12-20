//! Shapes and text as PDF paths: Bezier outlines, solid and gradient paints, strokes.

use nvp_core::{
    FillRule, GradientStop, LayerId, LineCap, LineJoin, Paint, SubPath, Transform, VectorData,
};
use pdf_writer::types::{ColorSpaceOperand, LineCapStyle, LineJoinStyle};
use pdf_writer::{Content, Finish, Name, Ref};

use crate::page::PageCtx;

/// Appends the paths of a shape (in its own coordinates) to the content stream.
fn path_ops(c: &mut Content, paths: &[SubPath]) {
    for p in paths {
        let Some(first) = p.nodes.first() else {
            continue;
        };
        c.move_to(first.x, first.y);
        let segment = |c: &mut Content, a: &nvp_core::Node, b: &nvp_core::Node| {
            if a.h_out.is_none() && b.h_in.is_none() {
                c.line_to(b.x, b.y);
            } else {
                let o = a.h_out.unwrap_or((a.x, a.y));
                let i = b.h_in.unwrap_or((b.x, b.y));
                c.cubic_to(o.0, o.1, i.0, i.1, b.x, b.y);
            }
        };
        for w in p.nodes.windows(2) {
            segment(c, &w[0], &w[1]);
        }
        if p.closed && p.nodes.len() > 1 {
            segment(c, &p.nodes[p.nodes.len() - 1], first);
        }
        if p.closed {
            c.close_path();
        }
    }
}

fn polygon_ops(c: &mut Content, polys: &[Vec<(f32, f32)>]) {
    for poly in polys {
        let Some(&(x, y)) = poly.first() else {
            continue;
        };
        c.move_to(x, y);
        for &(x, y) in &poly[1..] {
            c.line_to(x, y);
        }
        c.close_path();
    }
}

fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}

/// The Separation colour space of a spot colour (made once per ink name): full tint is the ink,
/// its alternate is the colour in the file's own space (the ink's CMYK when it has one).
pub(crate) fn separation(ctx: &mut crate::Ctx, g: &nvp_core::GlobalColour) -> Ref {
    // A PDF name may be at most 127 bytes once written (bytes outside plain ASCII take three).
    let mut name = String::new();
    let mut written = 0;
    for c in g.name.chars().filter(|c| !c.is_control()) {
        let cost: usize = c
            .to_string()
            .bytes()
            .map(|b| if b.is_ascii_graphic() { 1 } else { 3 })
            .sum();
        if written + cost > 120 {
            break;
        }
        written += cost;
        name.push(c);
    }
    // "All" and "None" have a meaning of their own in PDF.
    if name == "All" || name == "None" || name.is_empty() {
        name = format!("Spot {name}");
    }
    if let Some(&(_, r)) = ctx.spots.iter().find(|(n, _)| *n == name) {
        return r;
    }
    let alt = match (&ctx.space, g.spot.and_then(|s| s.cmyk)) {
        (crate::colour::Space::Cmyk { .. }, Some(c)) => c.to_vec(),
        _ => ctx.space.solid(g.rgb),
    };
    let paper = ctx.space.paper();
    let n = ctx.space.n();
    let id = ctx.refs.next();
    let mut sep = ctx.pdf.color_space(id).separation(Name(name.as_bytes()));
    match n {
        1 => sep.alternate_color_space().device_gray(),
        4 => sep.alternate_color_space().device_cmyk(),
        _ => sep.alternate_color_space().device_rgb(),
    }
    sep.tint_exponential()
        .domain([0.0, 1.0])
        .c0(paper)
        .c1(alt)
        .n(1.0);
    ctx.spots.push((name, id));
    id
}

/// The most tiles a pattern may need over a shape before the shape is written as a picture.
const MAX_TILES: f32 = 250_000.0;

/// Whether a paint can be written as it is: solid, a gradient that is not stretched (transparent
/// stops are carried by a soft mask), or a pattern that does not need an absurd number of tiles
/// over the shape's `bounds` (shape space, width and height).
fn simple(p: &Paint, bounds: (f32, f32)) -> bool {
    match p {
        Paint::Solid(_) => true,
        // Pad is what a PDF shading does natively (Extend); reflect and repeat have no
        // equivalent, so those shapes are written as pictures.
        Paint::Linear { stops, spread, .. } => {
            !stops.is_empty() && *spread == nvp_core::Spread::Pad
        }
        Paint::Radial {
            stops,
            warp,
            spread,
            ..
        } => warp.is_none() && !stops.is_empty() && *spread == nvp_core::Spread::Pad,
        Paint::Pattern(pp) => {
            let t = nvp_raster::pattern::tile(pp);
            let (tw, th) = (t.width as f32 * t.unit, t.height as f32 * t.unit);
            (bounds.0 / tw.max(0.01) + 1.0) * (bounds.1 / th.max(0.01) + 1.0) <= MAX_TILES
        }
    }
}

/// Whether a gradient has stops that are not opaque (it then needs a soft mask).
fn transparent(p: &Paint) -> bool {
    match p {
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
            stops.iter().any(|s| s.color[3] != 255)
        }
        _ => false,
    }
}

/// The colour function of a gradient along 0..=1.
fn colour_function(pc: &mut PageCtx, stops: &[GradientStop]) -> Ref {
    // Each stop in the file's colour space (the blend between stops then happens there).
    let mut converted: Vec<([u8; 4], Vec<f32>)> = Vec::new();
    for g in stops {
        if !converted.iter().any(|(c, _)| *c == g.color) {
            let v = pc.ctx.space.solid(rgb(g.color));
            converted.push((g.color, v));
        }
    }
    stops_function(pc, stops, |c| {
        converted
            .iter()
            .find(|(k, _)| *k == c)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    })
}

/// The opacity of a gradient along 0..=1 (one component), for a soft mask.
fn alpha_function(pc: &mut PageCtx, stops: &[GradientStop]) -> Ref {
    stops_function(pc, stops, |c| vec![f32::from(c[3]) / 255.0])
}

fn stops_function(
    pc: &mut PageCtx,
    stops: &[GradientStop],
    value: impl Fn([u8; 4]) -> Vec<f32>,
) -> Ref {
    let mut s: Vec<GradientStop> = stops.to_vec();
    s.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if s[0].pos > 0.0 {
        s.insert(
            0,
            GradientStop {
                pos: 0.0,
                color: s[0].color,
            },
        );
    }
    if s[s.len() - 1].pos < 1.0 {
        s.push(GradientStop {
            pos: 1.0,
            color: s[s.len() - 1].color,
        });
    }
    let mut parts = Vec::new();
    for w in s.windows(2) {
        let id = pc.ctx.refs.next();
        pc.ctx
            .pdf
            .exponential_function(id)
            .domain([0.0, 1.0])
            .c0(value(w[0].color))
            .c1(value(w[1].color))
            .n(1.0);
        parts.push(id);
    }
    if parts.len() == 1 {
        return parts[0];
    }
    let id = pc.ctx.refs.next();
    let bounds: Vec<f32> = s[1..s.len() - 1]
        .iter()
        .map(|g| g.pos.clamp(0.0, 1.0))
        .collect();
    let encode: Vec<f32> = parts.iter().flat_map(|_| [0.0, 1.0]).collect();
    pc.ctx
        .pdf
        .stitching_function(id)
        .domain([0.0, 1.0])
        .functions(parts)
        .bounds(bounds)
        .encode(encode);
    id
}

type Geometry<'a> = (
    &'a [GradientStop],
    pdf_writer::types::FunctionShadingType,
    Vec<f32>,
);

/// A soft mask that gives the following drawing the gradient's opacity (a luminosity mask whose
/// group paints the gradient's alpha as grey). The mask is in the coordinates current when the
/// graphics state is set, which is the paint's own space. Nothing is written for an opaque paint.
fn gradient_alpha_mask(pc: &mut PageCtx, paint: &Paint) {
    if !transparent(paint) {
        return;
    }
    let Some((stops, kind, coords)) = gradient_geometry(paint) else {
        return;
    };
    let f = alpha_function(pc, stops);
    let sh = pc.ctx.refs.next();
    let mut shading = pc.ctx.pdf.function_shading(sh);
    shading.shading_type(kind);
    shading.color_space().device_gray();
    shading.coords(coords);
    shading.function(f);
    shading.extend([true, true]);
    shading.finish();
    let form = pc.ctx.refs.next();
    let mut x = pc.ctx.pdf.form_xobject(form, b"/Sh0 sh");
    x.bbox(pdf_writer::Rect::new(-1.0e5, -1.0e5, 1.0e5, 1.0e5));
    x.group().transparency().color_space().device_gray();
    x.resources().shadings().pair(Name(b"Sh0"), sh);
    x.finish();
    let gs = pc.ctx.refs.next();
    pc.ctx
        .pdf
        .ext_graphics(gs)
        .soft_mask()
        .subtype(pdf_writer::types::MaskType::Luminosity)
        .group(form);
    pc.res.masks.push(gs);
    let name = format!("Sm{}", pc.res.masks.len() - 1);
    pc.content.set_parameters(Name(name.as_bytes()));
}

/// A tiling pattern: one repeat of the pattern paint as a picture, placed by `matrix` (shape
/// space -> page).
fn tiling_pattern(
    pc: &mut PageCtx,
    pp: &nvp_core::PatternPaint,
    matrix: [f32; 6],
) -> Option<String> {
    let tile = nvp_raster::pattern::tile(pp);
    let img = crate::pic::write_image(
        pc.ctx,
        &crate::pic::Rgba {
            w: tile.width,
            h: tile.height,
            data: tile.rgba.clone(),
        },
    );
    let (w, h) = (tile.width as f32, tile.height as f32);
    let mut body = Content::new();
    // Pattern space is shape space (y down), the picture's first row is its top.
    body.transform([w, 0.0, 0.0, -h, 0.0, h]);
    body.x_object(Name(b"Im0"));
    let bytes = body.finish();
    let own = Transform::from_params(&nvp_raster::pattern::tile_matrix(pp, tile.unit))?;
    let m = own.then(Transform::from_params(&matrix)?);
    let pid = pc.ctx.refs.next();
    let mut t = pc.ctx.pdf.tiling_pattern(pid, &bytes);
    t.paint_type(pdf_writer::types::PaintType::Colored)
        .tiling_type(pdf_writer::types::TilingType::ConstantSpacing)
        .bbox(pdf_writer::Rect::new(0.0, 0.0, w, h))
        .x_step(w)
        .y_step(h)
        .matrix(m.params());
    t.resources().x_objects().pair(Name(b"Im0"), img);
    t.finish();
    Some(pc.pattern_name(pid))
}

fn gradient_geometry(paint: &Paint) -> Option<Geometry<'_>> {
    Some(match paint {
        Paint::Linear {
            from, to, stops, ..
        } => (
            stops,
            pdf_writer::types::FunctionShadingType::Axial,
            vec![from.0, from.1, to.0, to.1],
        ),
        Paint::Radial {
            center,
            radius,
            stops,
            ..
        } => (
            stops,
            pdf_writer::types::FunctionShadingType::Radial,
            vec![
                center.0,
                center.1,
                0.0,
                center.0,
                center.1,
                radius.max(0.001),
            ],
        ),
        Paint::Solid(_) | Paint::Pattern(_) => return None,
    })
}

/// A shading pattern for a gradient, placed by `matrix` (the paint's own coordinates -> page).
fn gradient_pattern(pc: &mut PageCtx, paint: &Paint, matrix: [f32; 6]) -> Option<String> {
    let (stops, kind, coords) = gradient_geometry(paint)?;
    let f = colour_function(pc, stops);
    let sh = pc.ctx.refs.next();
    let mut shading = pc.ctx.pdf.function_shading(sh);
    shading.shading_type(kind);
    match pc.ctx.space.n() {
        1 => shading.color_space().device_gray(),
        4 => shading.color_space().device_cmyk(),
        _ => shading.color_space().device_rgb(),
    }
    shading.coords(coords);
    shading.function(f);
    shading.extend([true, true]);
    shading.finish();
    let pid = pc.ctx.refs.next();
    pc.ctx
        .pdf
        .shading_pattern(pid)
        .shading_ref(sh)
        .matrix(matrix);
    Some(pc.pattern_name(pid))
}

/// Sets the fill or stroke paint; returns the paint's alpha (255 for a gradient). `spot` is the
/// global colour a solid paint was taken from: a spot colour is written as its ink.
fn set_paint(
    pc: &mut PageCtx,
    paint: &Paint,
    matrix: [f32; 6],
    stroke: bool,
    spot: Option<u32>,
) -> u8 {
    match paint {
        Paint::Solid(c) => {
            if !spot.is_some_and(|id| pc.spot(id, rgb(*c), stroke)) {
                pc.colour(rgb(*c), stroke);
            }
            c[3]
        }
        Paint::Pattern(pp) => {
            if let Some(name) = tiling_pattern(pc, pp, matrix) {
                if stroke {
                    pc.content
                        .set_stroke_color_space(ColorSpaceOperand::Pattern);
                    pc.content.set_stroke_pattern([], Name(name.as_bytes()));
                } else {
                    pc.content.set_fill_color_space(ColorSpaceOperand::Pattern);
                    pc.content.set_fill_pattern([], Name(name.as_bytes()));
                }
            }
            (pp.alpha.clamp(0.0, 1.0) * 255.0).round() as u8
        }
        _ => {
            if let Some(name) = gradient_pattern(pc, paint, matrix) {
                if stroke {
                    pc.content
                        .set_stroke_color_space(ColorSpaceOperand::Pattern);
                    pc.content.set_stroke_pattern([], Name(name.as_bytes()));
                } else {
                    pc.content.set_fill_color_space(ColorSpaceOperand::Pattern);
                    pc.content.set_fill_pattern([], Name(name.as_bytes()));
                }
            }
            255
        }
    }
}

fn mul(a: u8, opacity: f32) -> u8 {
    (f32::from(a) * opacity).round().clamp(0.0, 255.0) as u8
}

/// The pieces a shape is drawn in: its own fill and stroke, then every visible extra (Appearance)
/// as a piece of its own with the entry's opacity folded into the paint.
fn pieces(v: &VectorData) -> Vec<VectorData> {
    let mut base = v.clone();
    base.extras.clear();
    let mut out = Vec::new();
    if base.fill.is_some() || base.stroke.is_some() {
        out.push(base.clone());
    }
    for e in v.extras.iter().filter(|e| e.visible) {
        // Appearance entries are never linked to a global colour.
        let mut piece = VectorData {
            fill: None,
            stroke: None,
            global_fill: None,
            global_stroke: None,
            ..base.clone()
        };
        match &e.kind {
            nvp_core::ExtraKind::Fill(p) => piece.fill = Some(nvp_core::Extra::faded(p, e.opacity)),
            nvp_core::ExtraKind::Stroke(s) => {
                piece.stroke = Some(nvp_core::StrokeStyle {
                    paint: nvp_core::Extra::faded(&s.paint, e.opacity),
                    ..s.clone()
                });
            }
        }
        out.push(piece);
    }
    out
}

/// Draws a shape layer as paths. Returns whether it could (otherwise the layer's picture is used).
pub(crate) fn shape(pc: &mut PageCtx, v: &VectorData, eff: Transform, opacity: f32) -> bool {
    // A repeater's copies are written as plain paths.
    let v = &*v.expanded();
    let list = pieces(v);
    let size = nvp_vector::bounds(v).map_or((0.0, 0.0), |b| (b.x1 - b.x0, b.y1 - b.y0));
    let ok = |p: &VectorData| {
        p.fill.as_ref().is_none_or(|f| simple(f, size))
            && p.stroke.as_ref().is_none_or(|s| simple(&s.paint, size))
    };
    if !list.iter().all(ok) {
        pc.ctx.note(
            "Shapes with stretched gradients, gradients that reflect or repeat, or patterns with too many repeats were written as pictures"
                .into(),
        );
        return false;
    }
    for piece in &list {
        shape_piece(pc, piece, eff, opacity);
    }
    true
}

/// One fill and one stroke of a shape (the caller has checked the paints).
fn shape_piece(pc: &mut PageCtx, v: &VectorData, eff: Transform, opacity: f32) {
    // Shape coordinates -> canvas: the picture starts at `origin`, the layer's transform places it.
    let to_canvas = Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32)).then(eff);
    let cm = to_canvas.then(pc.m0);
    let matrix = [cm.a, cm.b, cm.c, cm.d, cm.tx, cm.ty];
    pc.content.save_state();
    pc.content.transform(matrix);
    if v.overprint {
        pc.overprint();
    }
    if let Some(fill) = &v.fill {
        pc.content.save_state();
        let a = set_paint(pc, fill, matrix, false, v.global_fill);
        pc.alpha(mul(a, opacity), 255);
        gradient_alpha_mask(pc, fill);
        path_ops(&mut pc.content, &v.paths);
        match v.fill_rule {
            FillRule::NonZero => pc.content.fill_nonzero(),
            FillRule::EvenOdd => pc.content.fill_even_odd(),
        };
        pc.content.restore_state();
    }
    if let Some(s) = &v.stroke {
        pc.content.save_state();
        // A line aligned inside or outside the outline is the double-width line cut by a clip
        // path: the outline itself (inside) or a huge rectangle with the outline cut out
        // (outside, even-odd).
        if s.opts.align != nvp_core::StrokeAlign::Centre && s.brush.is_none() {
            if s.opts.align == nvp_core::StrokeAlign::Outside {
                pc.content
                    .rect(-100_000.0, -100_000.0, 200_000.0, 200_000.0);
            }
            path_ops(&mut pc.content, &v.paths);
            if s.opts.align == nvp_core::StrokeAlign::Outside || v.fill_rule == FillRule::EvenOdd {
                pc.content.clip_even_odd();
            } else {
                pc.content.clip_nonzero();
            }
            pc.content.end_path();
        }
        let a = set_paint(pc, &s.paint, matrix, true, v.global_stroke);
        gradient_alpha_mask(pc, &s.paint);
        // Hidden edges go through the plan too: only the visible runs are stroked.
        let plan = nvp_core::strokeopts::needs_plan_on(&v.paths, s)
            .then(|| nvp_core::strokeopts::plan(&v.paths, s));
        let polys = match plan.as_ref().map(|p| &p.body) {
            Some(nvp_core::strokeopts::Body::Polygons(p)) => Some(p.as_slice()),
            _ => None,
        };
        if let Some(polys) = polys {
            // A brush or width-profile stroke is a set of polygons filled like a shape.
            let fa = set_paint(pc, &s.paint, matrix, false, v.global_stroke);
            pc.alpha(mul(fa.min(a), opacity), mul(a, opacity));
            polygon_ops(&mut pc.content, polys);
            pc.content.fill_nonzero();
        } else {
            pc.alpha(255, mul(a, opacity));
            pc.content
                .set_line_width(s.width)
                .set_line_cap(match s.cap {
                    LineCap::Butt => LineCapStyle::ButtCap,
                    LineCap::Round => LineCapStyle::RoundCap,
                    LineCap::Square => LineCapStyle::ProjectingSquareCap,
                })
                .set_line_join(match s.join {
                    LineJoin::Miter => LineJoinStyle::MiterJoin,
                    LineJoin::Round => LineJoinStyle::RoundJoin,
                    LineJoin::Bevel => LineJoinStyle::BevelJoin,
                })
                .set_miter_limit(s.miter_limit.max(1.0));
            if !s.dash.is_empty() {
                // PDF wants a phase of 0 or more: wrap a negative offset by the pattern length.
                let total: f32 = if s.dash.len() % 2 == 1 {
                    s.dash.iter().sum::<f32>() * 2.0
                } else {
                    s.dash.iter().sum()
                };
                let phase = if total > 0.0 {
                    s.opts.dash_offset.rem_euclid(total)
                } else {
                    0.0
                };
                pc.content.set_dash_pattern(s.dash.iter().copied(), phase);
            }
            match plan.as_ref().map(|p| &p.body) {
                Some(nvp_core::strokeopts::Body::Plain(body)) => path_ops(&mut pc.content, body),
                _ => path_ops(&mut pc.content, &v.paths),
            }
            pc.content.stroke();
        }
        if let Some(plan) = plan.as_ref().filter(|p| !p.arrows.is_empty()) {
            let fa = set_paint(pc, &s.paint, matrix, false, v.global_stroke);
            pc.alpha(mul(fa.min(a), opacity), mul(a, opacity));
            polygon_ops(&mut pc.content, &plan.arrows);
            pc.content.fill_nonzero();
        }
        pc.content.restore_state();
    }
    pc.content.restore_state();
}

/// Draws text with the fonts embedded, so it can be selected and searched. Returns false (and
/// draws nothing) when a font cannot be embedded: a restricted licence, a variable font set to
/// another weight, or an unreadable file.
fn embedded_text(
    pc: &mut PageCtx,
    data: &nvp_core::TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
    eff: Transform,
    opacity: f32,
) -> bool {
    // Letters turned along a path or moved by animators are written as outlines (an embedded
    // glyph has no turn or scale of its own).
    if data.path.is_some() || !data.animators.is_empty() {
        return false;
    }
    let Ok(runs) = nvp_text::text_runs(pc.ctx.fonts, data, frames, which) else {
        return false;
    };
    let mut face = Vec::new();
    for f in &runs.fonts {
        // PDF 1.4 (PDF/X-1a) has no place for OpenType (CFF) font files: outlines instead.
        if pc.ctx.opts.standard == crate::PdfStandard::X1a && crate::fonts::is_cff(f) {
            pc.ctx.issue(
                crate::Severity::Warning,
                format!(
                    "Text in \"{}\" (an OpenType CFF font) was written as outlines: PDF/X-1a cannot embed that kind of font file",
                    crate::fonts::font_name(f)
                ),
            );
            return false;
        }
        match pc.ctx.book.face(&mut pc.ctx.refs, f) {
            Some(i) => face.push(i),
            None => {
                if pc.ctx.opts.standard != crate::PdfStandard::None {
                    // The standards want every font embedded; outlines would hide that the
                    // text is no longer text, so the export refuses and names the font.
                    pc.ctx.issue(
                        crate::Severity::Error,
                        format!(
                            "The font \"{}\" cannot be embedded (its licence forbids it, or it is a variable font set to another style): choose another font or convert the text to shapes",
                            crate::fonts::font_name(f)
                        ),
                    );
                } else {
                    pc.ctx.note(
                        "Text in a font that cannot be embedded was written as outlines".into(),
                    );
                }
                return false;
            }
        }
    }
    let cm = eff.then(pc.m0);
    pc.content.save_state();
    pc.content.transform([cm.a, cm.b, cm.c, cm.d, cm.tx, cm.ty]);
    // Shading and paragraph rules lie behind the letters.
    for (colour, r) in &runs.backs {
        pc.content.save_state();
        pc.colour(rgb(*colour), false);
        pc.alpha(mul(colour[3], opacity), 255);
        pc.content.rect(r[0], r[1], r[2] - r[0], r[3] - r[1]);
        pc.content.fill_nonzero();
        pc.content.restore_state();
    }
    for (colour, r) in &runs.rules {
        pc.content.save_state();
        pc.colour(rgb(*colour), false);
        pc.alpha(mul(colour[3], opacity), 255);
        pc.content.rect(r[0], r[1], r[2] - r[0], r[3] - r[1]);
        pc.content.fill_nonzero();
        pc.content.restore_state();
    }
    for g in &runs.glyphs {
        let Some(font) = runs.fonts.get(g.font) else {
            continue;
        };
        let at = face[g.font];
        let gid = pc.ctx.book.use_glyph(at, g.id, &g.text);
        let name = pc.font_name(pc.ctx.book.id(at));
        pc.content.save_state();
        pc.colour(rgb(g.colour), false);
        pc.alpha(mul(g.colour[3], opacity), 255);
        // The picture's y axis points down, so the glyphs are turned back up again.
        pc.content
            .begin_text()
            .set_font(Name(name.as_bytes()), 1.0)
            .set_text_matrix([font.size, 0.0, 0.0, -font.size, g.x, g.y])
            .show(pdf_writer::Str(&gid.to_be_bytes()))
            .end_text();
        pc.content.restore_state();
    }
    pc.content.restore_state();
    true
}

/// Draws a text layer as glyph outlines. Returns whether it could (text with a shadow, or when
/// the fonts are not available, is written as the layer's picture).
pub(crate) fn text(pc: &mut PageCtx, id: LayerId, eff: Transform, opacity: f32) -> bool {
    let doc = pc.ctx.doc;
    let (Some(data), true) = (doc.text(id), !pc.ctx.fonts.is_empty()) else {
        return false;
    };
    let data = doc.rendered_text(id, data);
    if data.shadow.is_some() {
        pc.ctx
            .note("Text with a drop shadow was written as a picture".into());
        return false;
    }
    let (chain, which) = doc.chain_frames(id);
    let refs: Vec<&nvp_core::FrameData> = chain.iter().collect();
    draw_text(pc, &data, &refs, which, eff, opacity)
}

/// Draws resolved text without a shadow: with embedded fonts when it can, else as outlines.
fn draw_text(
    pc: &mut PageCtx,
    data: &nvp_core::TextData,
    refs: &[&nvp_core::FrameData],
    which: usize,
    eff: Transform,
    opacity: f32,
) -> bool {
    if data.outline.is_none() && embedded_text(pc, data, refs, which, eff, opacity) {
        return true;
    }
    let Ok(groups) = nvp_text::coloured_paths(pc.ctx.fonts, data, refs, which) else {
        return false;
    };
    let cm = eff.then(pc.m0);
    pc.content.save_state();
    pc.content.transform([cm.a, cm.b, cm.c, cm.d, cm.tx, cm.ty]);
    if let Some(o) = data.outline {
        // The outline is a stroke twice as wide under the letters, like in the picture.
        pc.content.save_state();
        pc.colour(rgb(o.color), true);
        pc.alpha(255, mul(o.color[3], opacity));
        pc.content
            .set_line_width(o.width * 2.0)
            .set_line_join(LineJoinStyle::RoundJoin)
            .set_line_cap(LineCapStyle::RoundCap);
        for (_, paths) in &groups {
            path_ops(&mut pc.content, paths);
        }
        pc.content.stroke();
        pc.content.restore_state();
    }
    for (colour, paths) in &groups {
        pc.content.save_state();
        pc.colour(rgb(*colour), false);
        pc.alpha(mul(colour[3], opacity), 255);
        path_ops(&mut pc.content, paths);
        pc.content.fill_nonzero();
        pc.content.restore_state();
    }
    pc.content.restore_state();
    true
}

/// Draws a table layer: fills and lines as vector shapes, the text of the cells as text. Returns
/// whether it could (text with a shadow, or no fonts, is written as the layer's picture).
pub(crate) fn table(pc: &mut PageCtx, id: LayerId, eff: Transform, opacity: f32) -> bool {
    use nvp_text::TABLE_PAD;
    let doc = pc.ctx.doc;
    let (Some(t), true) = (doc.table(id), !pc.ctx.fonts.is_empty()) else {
        return false;
    };
    if t.cells.iter().any(|c| c.text.shadow.is_some()) {
        pc.ctx
            .note("A table with a drop shadow in its text was written as a picture".into());
        return false;
    }
    let Some(lay) = nvp_text::table_layout(pc.ctx.fonts, t) else {
        return false;
    };
    let off = TABLE_PAD;
    let to_page = Transform::translate(off, off).then(eff);
    let cm = to_page.then(pc.m0);
    let flat = [cm.a, cm.b, cm.c, cm.d, cm.tx, cm.ty];
    // Fills.
    pc.content.save_state();
    pc.content.transform(flat);
    for r in 0..t.rows() {
        for c in 0..t.cols() {
            if t.cell(r, c).is_none_or(|x| x.merged_into.is_some()) {
                continue;
            }
            let Some(fill) = t.fill_of(r, c) else {
                continue;
            };
            let (x0, y0, x1, y1) = lay.cell_rect(t, r, c);
            pc.content.save_state();
            pc.colour(rgb(fill), false);
            pc.alpha(mul(fill[3], opacity), 255);
            pc.content.rect(x0, y0, x1 - x0, y1 - y0);
            pc.content.fill_nonzero();
            pc.content.restore_state();
        }
    }
    pc.content.restore_state();
    // Text, each cell in a fixed frame like the picture does it.
    for r in 0..t.rows() {
        for c in 0..t.cols() {
            let Some(cell) = t.cell(r, c) else { continue };
            if cell.merged_into.is_some() || cell.text.text.is_empty() {
                continue;
            }
            let (x0, y0, x1, y1) = lay.cell_rect(t, r, c);
            let mut frame = nvp_core::FrameData::fixed(
                (x1 - x0 - 2.0 * t.padding).max(1.0),
                (y1 - y0 - 2.0 * t.padding).max(1.0),
            );
            frame.v_align = cell.valign;
            let data = cell.text.resolved(doc.styles());
            let pad = data.padding() as f32;
            let place =
                Transform::translate(x0 + t.padding - pad + off, y0 + t.padding - pad + off)
                    .then(eff);
            draw_text(pc, &data, &[&frame], 0, place, opacity);
        }
    }
    // Lines: the edges of every cell, each once.
    if t.border_width > 0.0 {
        pc.content.save_state();
        pc.content.transform(flat);
        pc.colour(rgb(t.border_color), true);
        pc.alpha(255, mul(t.border_color[3], opacity));
        pc.content
            .set_line_width(t.border_width)
            .set_line_cap(LineCapStyle::ProjectingSquareCap);
        let mut seen: Vec<(i32, i32, i32, i32)> = Vec::new();
        for r in 0..t.rows() {
            for c in 0..t.cols() {
                if t.cell(r, c).is_none_or(|x| x.merged_into.is_some()) {
                    continue;
                }
                let (x0, y0, x1, y1) = lay.cell_rect(t, r, c);
                for (ax, ay, bx, by) in [
                    (x0, y0, x1, y0),
                    (x1, y0, x1, y1),
                    (x0, y1, x1, y1),
                    (x0, y0, x0, y1),
                ] {
                    let key = (
                        ax.round() as i32,
                        ay.round() as i32,
                        bx.round() as i32,
                        by.round() as i32,
                    );
                    if !seen.contains(&key) {
                        seen.push(key);
                        pc.content.move_to(ax, ay).line_to(bx, by);
                    }
                }
            }
        }
        pc.content.stroke();
        pc.content.restore_state();
    }
    true
}
