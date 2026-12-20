//! One page: which layers can be written as separate objects and which must be flattened, the
//! page's boxes and crop marks, and the content stream.

use nvp_core::{Artboard, BlendMode, Document, LayerId, LayerKind, Rect, Transform};
use pdf_writer::{Content, Filter, Finish, Name, Rect as PdfRect, Ref};

use crate::pic::{self, Rgba};
use crate::{Ctx, PdfError};

/// Room around the page for the crop marks, in points.
const MARKS_MARGIN: f32 = 24.0;
/// Most pixels of a flattened picture.
const MAX_RASTER_PIXELS: f64 = 150_000_000.0;

/// What a page needs in its resource dictionary.
#[derive(Default)]
pub(crate) struct Resources {
    pub images: Vec<Ref>,
    /// Graphics states: fill alpha, stroke alpha, overprint, the object.
    pub gs: Vec<(u8, u8, bool, Ref)>,
    /// Separation (spot colour) spaces (`Cs0`, `Cs1` ...).
    pub spaces: Vec<Ref>,
    pub patterns: Vec<Ref>,
    /// Graphics states that carry a soft mask (`Sm0`, `Sm1` ...).
    pub masks: Vec<Ref>,
    pub fonts: Vec<Ref>,
}

/// The page being written.
pub(crate) struct PageCtx<'c, 'a> {
    pub ctx: &'c mut Ctx<'a>,
    pub content: Content,
    pub res: Resources,
    /// Canvas pixels -> points on the page (y up).
    pub m0: Transform,
}

impl PageCtx<'_, '_> {
    /// Adds a picture to the page's resources: its name.
    pub(crate) fn image_name(&mut self, id: Ref) -> String {
        self.res.images.push(id);
        format!("Im{}", self.res.images.len() - 1)
    }

    /// Adds an embedded font to the page's resources: its name.
    pub(crate) fn font_name(&mut self, id: Ref) -> String {
        let at = self
            .res
            .fonts
            .iter()
            .position(|r| *r == id)
            .unwrap_or_else(|| {
                self.res.fonts.push(id);
                self.res.fonts.len() - 1
            });
        format!("Ft{at}")
    }

    pub(crate) fn pattern_name(&mut self, id: Ref) -> String {
        self.res.patterns.push(id);
        format!("Pt{}", self.res.patterns.len() - 1)
    }

    /// Makes later drawing see through by `fill` and `stroke` (0..=255); nothing is set when
    /// both are opaque. PDF/X-1a allows no transparency: the page planning flattens anything
    /// that needs it, so a call here with less than 255 is a mistake that is noted, not written.
    pub(crate) fn alpha(&mut self, fill: u8, stroke: u8) {
        if fill == 255 && stroke == 255 {
            return;
        }
        if !self.ctx.transparency_allowed() {
            self.ctx.dropped_transparency = true;
            return;
        }
        self.graphics_state(fill, stroke, false);
    }

    /// Prints the following drawing over what is below (overprint on, overprint mode 1).
    pub(crate) fn overprint(&mut self) {
        self.graphics_state(255, 255, true);
    }

    fn graphics_state(&mut self, fill: u8, stroke: u8, overprint: bool) {
        let at = self
            .res
            .gs
            .iter()
            .position(|g| g.0 == fill && g.1 == stroke && g.2 == overprint);
        let name = match at {
            Some(i) => format!("Gs{i}"),
            None => {
                let id = self.ctx.refs.next();
                let mut g = self.ctx.pdf.ext_graphics(id);
                if fill != 255 || stroke != 255 {
                    g.non_stroking_alpha(f32::from(fill) / 255.0)
                        .stroking_alpha(f32::from(stroke) / 255.0);
                }
                if overprint {
                    g.overprint(true)
                        .overprint_fill(true)
                        .overprint_mode(pdf_writer::types::OverprintMode::IgnoreZeroChannel);
                }
                g.finish();
                self.res.gs.push((fill, stroke, overprint, id));
                format!("Gs{}", self.res.gs.len() - 1)
            }
        };
        self.content.set_parameters(Name(name.as_bytes()));
    }

    /// Sets the fill (or stroke) colour from sRGB in the file's colour space.
    pub(crate) fn colour(&mut self, rgb: [u8; 3], stroke: bool) {
        let c = self.ctx.space.solid(rgb);
        match (c.len(), stroke) {
            (1, false) => self.content.set_fill_gray(c[0]),
            (1, true) => self.content.set_stroke_gray(c[0]),
            (4, false) => self.content.set_fill_cmyk(c[0], c[1], c[2], c[3]),
            (4, true) => self.content.set_stroke_cmyk(c[0], c[1], c[2], c[3]),
            (_, false) => self.content.set_fill_rgb(c[0], c[1], c[2]),
            (_, true) => self.content.set_stroke_rgb(c[0], c[1], c[2]),
        };
    }

    /// Sets the fill (or stroke) to full tint of global colour `id` when it is a spot colour
    /// whose value is still `rgb` (the shape follows it); returns whether it did.
    pub(crate) fn spot(&mut self, id: u32, rgb: [u8; 3], stroke: bool) -> bool {
        let Some(g) = self.ctx.doc.colour_book().global(id).cloned() else {
            return false;
        };
        if g.spot.is_none() || g.rgb != rgb {
            return false;
        }
        let space = crate::draw::separation(self.ctx, &g);
        let at = self
            .res
            .spaces
            .iter()
            .position(|r| *r == space)
            .unwrap_or_else(|| {
                self.res.spaces.push(space);
                self.res.spaces.len() - 1
            });
        let name = format!("Cs{at}");
        let op = pdf_writer::types::ColorSpaceOperand::Named(Name(name.as_bytes()));
        if stroke {
            self.content.set_stroke_color_space(op);
            self.content.set_stroke_color([1.0]);
        } else {
            self.content.set_fill_color_space(op);
            self.content.set_fill_color([1.0]);
        }
        true
    }
}

/// A layer on the page, bottom first, and whether it needs what is below it.
pub(crate) struct Leaf {
    pub id: LayerId,
    pub complex: bool,
}

fn mixes(doc: &Document, id: LayerId) -> bool {
    // A layer with effects (a glow) cannot be written as a plain object: it is flattened.
    doc.layer(id).is_some_and(|l| {
        l.blend != BlendMode::Normal
            || (doc.mask(id).is_some() && l.mask_enabled)
            || l.blend_if.is_some_and(|b| !b.is_open())
            || l.fill_opacity < 1.0
            || l.effects.as_ref().is_some_and(|e| !e.is_identity())
            // A live group combines its children by a statistic: only a picture can show it.
            || l.group_mode.is_live()
            // 3D layers (perspective, depth order, light) and motion blur, cameras and lights:
            // the compositor's picture.
            || l.space.as_ref().is_some_and(|s| !s.is_plain())
    })
}

/// Whether a group can be taken apart: it only passes its layers on as they are.
fn plain_group(doc: &Document, id: LayerId) -> bool {
    let Some(l) = doc.layer(id) else { return false };
    l.opacity >= 1.0
        && !mixes(doc, id)
        && l.transform.is_identity()
        && !any_complex(doc, &l.children)
}

fn any_complex(doc: &Document, ids: &[LayerId]) -> bool {
    ids.iter().any(|&c| {
        let Some(l) = doc.layer(c) else { return false };
        if !l.visible {
            return false;
        }
        match l.kind {
            LayerKind::Pixel | LayerKind::Embedded => mixes(doc, c),
            LayerKind::Group => !plain_group(doc, c),
            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill => true,
            _ => false,
        }
    })
}

/// The visible layers in painting order, plain groups taken apart.
fn flatten(doc: &Document, ids: &[LayerId], out: &mut Vec<Leaf>) {
    for &id in ids {
        let Some(l) = doc.layer(id) else { continue };
        if !l.visible {
            continue;
        }
        match l.kind {
            // A smart object is written as its picture at its own size, like a pixel layer.
            LayerKind::Pixel | LayerKind::Embedded => out.push(Leaf {
                id,
                complex: mixes(doc, id),
            }),
            LayerKind::Group => {
                if plain_group(doc, id) {
                    flatten(doc, &l.children, out);
                } else {
                    out.push(Leaf { id, complex: true });
                }
            }
            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill => {
                out.push(Leaf { id, complex: true })
            }
            _ => {}
        }
    }
}

fn grow(r: Rect, by: f32) -> Rect {
    Rect {
        x0: r.x0 - by,
        y0: r.y0 - by,
        x1: r.x1 + by,
        y1: r.y1 + by,
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}

/// Whether drawing the layer as an object would need transparency (an alpha below 1, a soft
/// mask, a pattern tile or a picture with see-through pixels). PDF/X-1a forbids it, so such a
/// layer is flattened onto white with everything below it.
fn needs_transparency(doc: &Document, id: LayerId) -> bool {
    use nvp_core::Paint;
    let Some(l) = doc.layer(id) else { return false };
    if l.opacity < 1.0 {
        return true;
    }
    let see_through = |p: &Paint| match p {
        Paint::Solid(c) => c[3] != 255,
        Paint::Linear { stops, .. } => stops.iter().any(|s| s.color[3] != 255),
        Paint::Radial { stops, warp, .. } => {
            warp.is_some() || stops.iter().any(|s| s.color[3] != 255)
        }
        // Pattern tiles are pictures that may hold transparency.
        Paint::Pattern(_) => true,
    };
    if let Some(v) = doc.vector(id) {
        return v.fill.as_ref().is_some_and(see_through)
            || v.stroke.as_ref().is_some_and(|s| see_through(&s.paint))
            || v.extras.iter().any(|e| {
                e.visible
                    && (e.opacity < 1.0
                        || match &e.kind {
                            nvp_core::ExtraKind::Fill(p) => see_through(p),
                            nvp_core::ExtraKind::Stroke(s) => see_through(&s.paint),
                        })
            });
    }
    let text_alpha = |t: &nvp_core::TextData| {
        t.shadow.is_some()
            || t.color[3] != 255
            || t.outline.is_some_and(|o| o.color[3] != 255)
            || t.spans
                .iter()
                .any(|s| s.style.color.is_some_and(|c| c[3] != 255))
    };
    if let Some(t) = doc.text(id) {
        return text_alpha(&doc.rendered_text(id, t));
    }
    if let Some(t) = doc.table(id) {
        return t.border_color[3] != 255
            || t.header_fill.is_some_and(|c| c[3] != 255)
            || t.band_fill.is_some_and(|c| c[3] != 255)
            || t.cells.iter().any(|c| {
                c.fill.is_some_and(|f| f[3] != 255) || text_alpha(&c.text.resolved(doc.styles()))
            });
    }
    layer_picture(doc, id)
        .is_some_and(|(p, _, _)| p.data.as_chunks::<4>().0.iter().any(|c| c[3] != 255))
}

/// Lays the picture onto white paper (nothing stays see-through).
fn onto_white(p: &mut Rgba) {
    for px in p.data.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        for c in &mut px[..3] {
            *c = ((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
        }
        px[3] = 255;
    }
}

/// Everything of `view` (canvas pixels) that the layers `ids` make, as one picture of
/// `size` pixels (reduced by box averaging when `size` is smaller than the area).
fn flattened(doc: &Document, ids: &[LayerId], view: Rect, scale: f32) -> Option<Rgba> {
    let (cw, ch) = doc.canvas_size();
    let (vx0, vy0) = (view.x0.floor() as i64, view.y0.floor() as i64);
    let (vw, vh) = (
        (view.x1.ceil() as i64 - vx0).max(1) as u32,
        (view.y1.ceil() as i64 - vy0).max(1) as u32,
    );
    let composed = nvp_raster::composite_layers(doc, ids);
    let mut full = vec![0u8; (vw as usize) * (vh as usize) * 4];
    for y in 0..vh {
        let sy = vy0 + i64::from(y);
        if sy < 0 || sy >= i64::from(ch) {
            continue;
        }
        for x in 0..vw {
            let sx = vx0 + i64::from(x);
            if sx < 0 || sx >= i64::from(cw) {
                continue;
            }
            let px = composed[sy as usize * cw as usize + sx as usize];
            let o = ((y as usize) * (vw as usize) + x as usize) * 4;
            full[o..o + 4].copy_from_slice(&nvp_color::linear_to_rgba8(px));
        }
    }
    if scale >= 0.999 {
        return Some(Rgba {
            w: vw,
            h: vh,
            data: full,
        });
    }
    let (w, h) = (
        ((vw as f32 * scale).round() as u32).max(1),
        ((vh as f32 * scale).round() as u32).max(1),
    );
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        let (y0, y1) = (
            (y as u64 * u64::from(vh) / u64::from(h)) as u32,
            (((y as u64 + 1) * u64::from(vh) / u64::from(h)) as u32)
                .max((y as u64 * u64::from(vh) / u64::from(h)) as u32 + 1),
        );
        for x in 0..w {
            let x0 = (x as u64 * u64::from(vw) / u64::from(w)) as u32;
            let x1 = (((x as u64 + 1) * u64::from(vw) / u64::from(w)) as u32).max(x0 + 1);
            let (mut rgb, mut a, mut n) = ([0.0f32; 3], 0.0f32, 0.0f32);
            for sy in y0..y1.min(vh) {
                for sx in x0..x1.min(vw) {
                    let o = ((sy as usize) * (vw as usize) + sx as usize) * 4;
                    let al = f32::from(full[o + 3]);
                    for c in 0..3 {
                        rgb[c] += f32::from(full[o + c]) * al;
                    }
                    a += al;
                    n += 1.0;
                }
            }
            let o = ((y as usize) * (w as usize) + x as usize) * 4;
            if a > 0.0 && n > 0.0 {
                for c in 0..3 {
                    out[o + c] = (rgb[c] / a).round() as u8;
                }
                out[o + 3] = (a / n).round() as u8;
            }
        }
    }
    Some(Rgba { w, h, data: out })
}

/// A layer's own picture, cut to what is drawn: the picture and where its top-left pixel is.
fn layer_picture(doc: &Document, id: LayerId) -> Option<(Rgba, u32, u32)> {
    let shown = nvp_raster::display_image(doc, id)?;
    let img = shown.image();
    let (x0, y0, x1, y1) = img.content_bounds()?;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut data = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            data.extend_from_slice(&img.pixel(x, y));
        }
    }
    Some((Rgba { w, h, data }, x0, y0))
}

fn draw_pixels(pc: &mut PageCtx, id: LayerId, eff: Transform, opacity: f32) {
    let Some((pic, x0, y0)) = layer_picture(pc.ctx.doc, id) else {
        return;
    };
    let name = {
        let r = pic::write_image(pc.ctx, &pic);
        pc.image_name(r)
    };
    // The unit square of an image is its picture, upside down.
    let u = Transform {
        a: pic.w as f32,
        b: 0.0,
        c: 0.0,
        d: -(pic.h as f32),
        tx: x0 as f32,
        ty: (y0 + pic.h) as f32,
    };
    let cm = u.then(eff).then(pc.m0);
    pc.content.save_state();
    pc.alpha((opacity * 255.0).round() as u8, 255);
    pc.content
        .transform([cm.a, cm.b, cm.c, cm.d, cm.tx, cm.ty])
        .x_object(Name(name.as_bytes()));
    pc.content.restore_state();
}

fn draw_leaf(pc: &mut PageCtx, id: LayerId) {
    let doc = pc.ctx.doc;
    let Some(layer) = doc.layer(id) else { return };
    let eff = doc.display_transform(id);
    // Shapes, text and tables written as vectors are placed from the layer's own grid (the
    // picture shown can be a sharper one drawn larger, see `nvp_core::sharp`).
    let own = if doc.warp(id).is_some() {
        eff
    } else {
        doc.effective_transform(id)
    };
    let opacity = layer.opacity.clamp(0.0, 1.0);
    if let Some(v) = doc.vector(id)
        && crate::draw::shape(pc, v, own, opacity)
    {
        return;
    }
    if doc.text(id).is_some() && crate::draw::text(pc, id, own, opacity) {
        return;
    }
    if doc.table(id).is_some() && crate::draw::table(pc, id, own, opacity) {
        return;
    }
    if doc.smart(id).is_some() {
        pc.ctx
            .note("Smart objects were written as pictures at the size of their contents".into());
    }
    draw_pixels(pc, id, eff, opacity);
}

/// Writes the page; returns its object.
pub(crate) fn write_page(
    ctx: &mut Ctx,
    tree: Ref,
    index: usize,
    art: &Artboard,
) -> Result<(), PdfError> {
    let doc = ctx.doc;
    let k = (72.0 / doc.dpi.max(1.0)) as f32;
    let bleed = if ctx.opts.bleed {
        art.bleed as f32
    } else {
        0.0
    };
    let trim = art.rect();
    let view = grow(trim, bleed);
    let margin = if ctx.opts.crop_marks {
        MARKS_MARGIN
    } else {
        0.0
    };
    let (vw, vh) = ((view.x1 - view.x0) * k, (view.y1 - view.y0) * k);
    let m0 = Transform {
        a: k,
        b: 0.0,
        c: 0.0,
        d: -k,
        tx: margin - view.x0 * k,
        ty: margin + view.y1 * k,
    };
    // Which layers can be written as they are.
    let mut leaves = Vec::new();
    if doc.layer_slots().iter().flatten().any(|l| l.clipped) {
        // Clipping masks cannot be written as plain objects: everything is flattened.
        leaves.extend(doc.roots().iter().map(|&id| Leaf { id, complex: true }));
    } else {
        flatten(doc, doc.roots(), &mut leaves);
    }
    let x1a = !ctx.transparency_allowed();
    if x1a {
        let mut flattened = 0;
        for leaf in &mut leaves {
            if !leaf.complex && needs_transparency(doc, leaf.id) {
                leaf.complex = true;
                flattened += 1;
            }
        }
        if flattened > 0 {
            ctx.issue(
                crate::Severity::Warning,
                "PDF/X-1a allows no transparency: see-through layers were flattened into a picture on white, together with everything below them".into(),
            );
        }
    }
    let barrier = leaves.iter().rposition(|l| l.complex);

    let page_id = ctx.page_ids[index];
    let content_id = ctx.refs.next();
    let mut pc = PageCtx {
        ctx,
        content: Content::new(),
        res: Resources::default(),
        m0,
    };
    pc.content.save_state();
    pc.content
        .rect(margin, margin, vw, vh)
        .clip_nonzero()
        .end_path();

    let mut start = 0;
    if let Some(k_idx) = barrier {
        start = k_idx + 1;
        let ids: Vec<LayerId> = leaves[..=k_idx].iter().map(|l| l.id).collect();
        let (w, h) = ((view.x1 - view.x0).ceil(), (view.y1 - view.y0).ceil());
        if f64::from(w) * f64::from(h) > MAX_RASTER_PIXELS {
            return Err(PdfError::TooBig(format!(
                "Page {} is too large to flatten ({w} x {h} pixels)",
                index + 1
            )));
        }
        let scale = pc
            .ctx
            .opts
            .raster_dpi
            .map_or(1.0, |d| (d / doc.dpi.max(1.0) as f32).clamp(0.01, 1.0));
        if let Some(mut pic) = flattened(doc, &ids, view, scale) {
            if x1a {
                onto_white(&mut pic);
            }
            let r = pic::write_image(pc.ctx, &pic);
            let name = pc.image_name(r);
            pc.content.save_state();
            pc.content
                .transform([vw, 0.0, 0.0, vh, margin, margin])
                .x_object(Name(name.as_bytes()));
            pc.content.restore_state();
        }
        pc.ctx.note(
            "Layers with blend modes, masks, adjustments or filters were flattened into a picture, together with everything below them".into(),
        );
    }
    for leaf in &leaves[start..] {
        // Layers entirely outside the page (and its bleed) draw nothing.
        if let Some(b) = doc.canvas_bounds(leaf.id)
            && !overlaps(b, view)
        {
            continue;
        }
        draw_leaf(&mut pc, leaf.id);
    }
    pc.content.restore_state();

    if pc.ctx.opts.crop_marks {
        crop_marks(&mut pc.content, trim, view, k, margin);
    }
    let annots = links(&mut pc, view, k, margin, index);
    let res_all = std::mem::take(&mut pc.res);
    let bytes = std::mem::replace(&mut pc.content, Content::new()).finish();
    let packed = pic::deflate(&bytes);
    let ctx = pc.ctx;
    let media = PdfRect::new(0.0, 0.0, vw + 2.0 * margin, vh + 2.0 * margin);
    if ctx.form_mode {
        // Imposition: the page becomes a form that the sheets place.
        ctx.forms
            .push((page_id, vw + 2.0 * margin, vh + 2.0 * margin));
        let mut form = ctx.pdf.form_xobject(page_id, &packed);
        form.bbox(media);
        form.filter(Filter::FlateDecode);
        write_resources(form.resources(), &res_all);
        form.finish();
        return Ok(());
    }
    ctx.pdf
        .stream(content_id, &packed)
        .filter(Filter::FlateDecode);

    let (tx0, ty0) = (
        margin + (trim.x0 - view.x0) * k,
        margin + (view.y1 - trim.y1) * k,
    );
    let trim_box = PdfRect::new(
        tx0,
        ty0,
        tx0 + (trim.x1 - trim.x0) * k,
        ty0 + (trim.y1 - trim.y0) * k,
    );
    let bleed_box = PdfRect::new(margin, margin, margin + vw, margin + vh);
    let mut page = ctx.pdf.page(page_id);
    page.parent(tree)
        .media_box(media)
        .bleed_box(bleed_box)
        .trim_box(trim_box)
        .contents(content_id);
    if !annots.is_empty() {
        page.annotations(annots.iter().copied());
    }
    write_resources(page.resources(), &res_all);
    page.finish();
    Ok(())
}

/// Writes the resource dictionary of a page or form.
pub(crate) fn write_resources(mut res: pdf_writer::writers::Resources, r: &Resources) {
    if !r.images.is_empty() {
        let mut x = res.x_objects();
        for (i, r) in r.images.iter().enumerate() {
            x.pair(Name(format!("Im{i}").as_bytes()), *r);
        }
        x.finish();
    }
    if !r.gs.is_empty() || !r.masks.is_empty() {
        let mut g = res.ext_g_states();
        for (i, (_, _, _, r)) in r.gs.iter().enumerate() {
            g.pair(Name(format!("Gs{i}").as_bytes()), *r);
        }
        for (i, r) in r.masks.iter().enumerate() {
            g.pair(Name(format!("Sm{i}").as_bytes()), *r);
        }
        g.finish();
    }
    if !r.spaces.is_empty() {
        let mut c = res.color_spaces();
        for (i, r) in r.spaces.iter().enumerate() {
            c.pair(Name(format!("Cs{i}").as_bytes()), *r);
        }
        c.finish();
    }
    if !r.patterns.is_empty() {
        let mut p = res.patterns();
        for (i, r) in r.patterns.iter().enumerate() {
            p.pair(Name(format!("Pt{i}").as_bytes()), *r);
        }
        p.finish();
    }
    if !r.fonts.is_empty() {
        let mut f = res.fonts();
        for (i, r) in r.fonts.iter().enumerate() {
            f.pair(Name(format!("Ft{i}").as_bytes()), *r);
        }
        f.finish();
    }
    res.finish();
}

/// Link annotations for the layers with a link that reach the page (PDF/X allows none). The
/// area is the layer's box on the canvas, cut to the page and its bleed.
fn links(pc: &mut PageCtx, view: Rect, k: f32, margin: f32, index: usize) -> Vec<Ref> {
    let doc = pc.ctx.doc;
    if pc.ctx.opts.standard.is_x() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for id in crate::preflight::all_layers(doc) {
        let Some(link) = doc.link(id).and_then(nvp_core::Link::parse) else {
            continue;
        };
        if !crate::preflight::shown(doc, id) {
            continue;
        }
        let Some(b) = doc.canvas_bounds(id) else {
            continue;
        };
        let (x0, y0, x1, y1) = (
            b.x0.max(view.x0),
            b.y0.max(view.y0),
            b.x1.min(view.x1),
            b.y1.min(view.y1),
        );
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let target = match &link {
            nvp_core::Link::Page(n) => {
                // Pages of this document only: in a merged file every record is its own run.
                let own = if doc.artboards().is_empty() {
                    1
                } else {
                    doc.artboards().len()
                };
                let at = (*n as usize).wrapping_sub(1);
                match pc.ctx.page_ids.get(pc.ctx.page_base + at) {
                    Some(r) if at < own => Some(*r),
                    _ => continue,
                }
            }
            nvp_core::Link::Web(_) => None,
        };
        let rect = PdfRect::new(
            margin + (x0 - view.x0) * k,
            margin + (view.y1 - y1) * k,
            margin + (x1 - view.x0) * k,
            margin + (view.y1 - y0) * k,
        );
        let id = pc.ctx.refs.next();
        let page = pc.ctx.page_ids[index];
        let mut a = pc.ctx.pdf.annotation(id);
        a.subtype(pdf_writer::types::AnnotationType::Link)
            .rect(rect)
            .page(page)
            .border(0.0, 0.0, 0.0, None)
            .flags(pdf_writer::types::AnnotationFlags::PRINT);
        match (&link, target) {
            (nvp_core::Link::Web(url), _) => {
                a.action()
                    .action_type(pdf_writer::types::ActionType::Uri)
                    .uri(pdf_writer::Str(url.as_bytes()));
            }
            (nvp_core::Link::Page(_), Some(t)) => {
                a.action()
                    .action_type(pdf_writer::types::ActionType::GoTo)
                    .destination()
                    .page(t)
                    .fit();
            }
            _ => {}
        }
        a.finish();
        out.push(id);
    }
    out
}

/// Marks at the four corners of the page, outside the bleed: a short line along each edge.
fn crop_marks(c: &mut Content, trim: Rect, view: Rect, k: f32, margin: f32) {
    let gap = 3.0;
    let len = MARKS_MARGIN - gap - 3.0;
    let x = |px: f32| margin + (px - view.x0) * k;
    let y = |py: f32| margin + (view.y1 - py) * k;
    let (left, right, top, bottom) = (x(trim.x0), x(trim.x1), y(trim.y0), y(trim.y1));
    let (vl, vr, vt, vb) = (x(view.x0), x(view.x1), y(view.y0), y(view.y1));
    c.save_state();
    c.set_line_width(0.25).set_stroke_gray(0.0);
    for ty in [top, bottom] {
        // Horizontal marks left and right of the page.
        c.move_to(vl - gap, ty).line_to(vl - gap - len, ty).stroke();
        c.move_to(vr + gap, ty).line_to(vr + gap + len, ty).stroke();
    }
    for tx in [left, right] {
        // Vertical marks above and below.
        c.move_to(tx, vt + gap).line_to(tx, vt + gap + len).stroke();
        c.move_to(tx, vb - gap).line_to(tx, vb - gap - len).stroke();
    }
    c.restore_state();
}
