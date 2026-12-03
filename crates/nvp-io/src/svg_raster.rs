//! Rasterising parts of an SVG drawing for the shape importer: clip paths and masks become
//! coverage maps (a layer mask in the end), and elements the importer cannot keep editable are
//! drawn to a picture with resvg, in the place where they belong.
//!
//! Everything here works on a REGION of the page (never the whole page when a smaller part will
//! do) and refuses regions above `MAX_REGION` pixels, so a hostile file cannot make it allocate
//! without limit. The transforms are the importer's own products (usvg's `abs_transform` is wrong
//! for the copies made by `<use>`), so the one place that needs the absolute transform of a node,
//! `resvg::render_node`, is called with a compensation (see `draw_node`).

use resvg::{tiny_skia, usvg};

pub(crate) type Affine = usvg::tiny_skia_path::Transform;
type Rect = usvg::tiny_skia_path::Rect;

/// Most pixels one rasterised region may have.
pub(crate) const MAX_REGION: u64 = 24_000_000;
/// How deep clip paths and masks may refer to each other.
const MAX_DEPTH: u32 = 12;

/// A rectangle of the page, in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Region {
    pub fn area(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }

    /// The page area covered by `r` (given in the coordinates `t` maps from), grown by `margin`
    /// and cut to the page. `None` when nothing is left or it is too big to rasterise.
    pub fn of_rect(r: Rect, t: &Affine, page: (u32, u32), margin: i32) -> Option<Region> {
        let b = r.transform(*t)?;
        let x0 = (b.left().floor() as i32).saturating_sub(margin).max(0);
        let y0 = (b.top().floor() as i32).saturating_sub(margin).max(0);
        let x1 = (b.right().ceil() as i32)
            .saturating_add(margin)
            .min(page.0 as i32);
        let y1 = (b.bottom().ceil() as i32)
            .saturating_add(margin)
            .min(page.1 as i32);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let reg = Region {
            x: x0,
            y: y0,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
        };
        (reg.area() <= MAX_REGION).then_some(reg)
    }

    pub fn whole(page: (u32, u32)) -> Option<Region> {
        let reg = Region {
            x: 0,
            y: 0,
            w: page.0,
            h: page.1,
        };
        (reg.w > 0 && reg.h > 0 && reg.area() <= MAX_REGION).then_some(reg)
    }

    fn pixmap(&self) -> Option<tiny_skia::Pixmap> {
        tiny_skia::Pixmap::new(self.w, self.h)
    }

    /// `t` (page coordinates) moved so the region's corner is the origin.
    pub fn local(&self, t: &Affine) -> Affine {
        Affine::from_translate(-(self.x as f32), -(self.y as f32)).pre_concat(*t)
    }
}

fn alpha_of(pm: &tiny_skia::Pixmap) -> Vec<u8> {
    pm.data().as_chunks::<4>().0.iter().map(|p| p[3]).collect()
}

/// One premultiplied pixel appended as straight alpha (a clear pixel becomes all zero).
fn unpremultiply(p: &[u8], out: &mut Vec<u8>) {
    let a = u32::from(p[3]);
    for &c in &p[..3] {
        out.push(
            (u32::from(c) * 255 + a / 2)
                .checked_div(a)
                .map_or(0, |v| v.min(255)) as u8,
        );
    }
    out.push(p[3]);
}

fn multiply(a: &mut [u8], b: &[u8]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x = ((u32::from(*x) * u32::from(*y) + 127) / 255) as u8;
    }
}

fn black(anti_alias: bool) -> tiny_skia::Paint<'static> {
    let mut p = tiny_skia::Paint::default();
    p.set_color_rgba8(0, 0, 0, 255);
    p.anti_alias = anti_alias;
    p
}

fn rule_of(path: &usvg::Path) -> tiny_skia::FillRule {
    match path.fill().map(|f| f.rule()) {
        Some(usvg::FillRule::EvenOdd) => tiny_skia::FillRule::EvenOdd,
        _ => tiny_skia::FillRule::Winding,
    }
}

/// How much of every pixel of `reg` a path covers (255 = fully), `t` maps the path to the page.
pub(crate) fn path_coverage(
    path: &usvg::tiny_skia_path::Path,
    rule: tiny_skia::FillRule,
    t: &Affine,
    reg: &Region,
) -> Option<Vec<u8>> {
    let mut pm = reg.pixmap()?;
    contain(|| pm.fill_path(path, &black(true), rule, reg.local(t), None))?;
    Some(alpha_of(&pm))
}

// ------------------------------------------------------------------------------ clip paths

/// Coverage of a clip path over `reg`. `t` maps the element's space to the page.
pub(crate) fn clip_coverage(clip: &usvg::ClipPath, t: &Affine, reg: &Region) -> Option<Vec<u8>> {
    contain(|| clip_cov(clip, &reg.local(t), reg.w, reg.h, 0)).flatten()
}

fn clip_cov(clip: &usvg::ClipPath, ts: &Affine, w: u32, h: u32, depth: u32) -> Option<Vec<u8>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    draw_clip_children(
        clip.root(),
        &ts.pre_concat(clip.transform()),
        &mut pm,
        depth,
    )?;
    let mut a = alpha_of(&pm);
    if let Some(inner) = clip.clip_path() {
        let b = clip_cov(inner, ts, w, h, depth + 1)?;
        multiply(&mut a, &b);
    }
    Some(a)
}

fn draw_clip_children(
    parent: &usvg::Group,
    ts: &Affine,
    pm: &mut tiny_skia::Pixmap,
    depth: u32,
) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    for child in parent.children() {
        match child {
            usvg::Node::Path(p) => {
                if p.is_visible() {
                    pm.fill_path(
                        p.data(),
                        &black(p.rendering_mode().use_shape_antialiasing()),
                        rule_of(p),
                        *ts,
                        None,
                    );
                }
            }
            usvg::Node::Text(t) => draw_clip_children(t.flattened(), ts, pm, depth + 1)?,
            usvg::Node::Group(g) => {
                let inner = ts.pre_concat(g.transform());
                if let Some(c) = g.clip_path() {
                    // A child with a clip path of its own is drawn alone, clipped, then added.
                    let mut tmp = tiny_skia::Pixmap::new(pm.width(), pm.height())?;
                    draw_clip_children(g, &inner, &mut tmp, depth + 1)?;
                    let cov = clip_cov(c, &inner, pm.width(), pm.height(), depth + 1)?;
                    for (px, k) in tmp.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(cov) {
                        for v in px.iter_mut() {
                            *v = ((u32::from(*v) * u32::from(k) + 127) / 255) as u8;
                        }
                    }
                    pm.draw_pixmap(
                        0,
                        0,
                        tmp.as_ref(),
                        &tiny_skia::PixmapPaint::default(),
                        tiny_skia::Transform::identity(),
                        None,
                    );
                } else {
                    draw_clip_children(g, &inner, pm, depth + 1)?;
                }
            }
            usvg::Node::Image(_) => {}
        }
    }
    Some(())
}

// ------------------------------------------------------------------------------ masks

/// Coverage of an SVG `<mask>` over `reg` (luminance or alpha as the file says).
pub(crate) fn mask_coverage(mask: &usvg::Mask, t: &Affine, reg: &Region) -> Option<Vec<u8>> {
    contain(|| mask_cov(mask, &reg.local(t), reg.w, reg.h, 0)).flatten()
}

fn mask_cov(mask: &usvg::Mask, ts: &Affine, w: u32, h: u32, depth: u32) -> Option<Vec<u8>> {
    if depth > MAX_DEPTH {
        return None;
    }
    if mask.root().children().is_empty() {
        return Some(vec![0; w as usize * h as usize]);
    }
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    let mut area = tiny_skia::Mask::new(w, h)?;
    area.fill_path(
        &tiny_skia::PathBuilder::from_rect(mask.rect().to_rect()),
        tiny_skia::FillRule::Winding,
        true,
        *ts,
    );
    draw_group(mask.root(), ts, &mut pm)?;
    pm.apply_mask(&area);
    let kind = match mask.kind() {
        usvg::MaskType::Luminance => tiny_skia::MaskType::Luminance,
        usvg::MaskType::Alpha => tiny_skia::MaskType::Alpha,
    };
    let mut out = tiny_skia::Mask::from_pixmap(pm.as_ref(), kind)
        .data()
        .to_vec();
    if let Some(inner) = mask.mask() {
        let b = mask_cov(inner, ts, w, h, depth + 1)?;
        multiply(&mut out, &b);
    }
    Some(out)
}

// ------------------------------------------------------------------------------ pictures

/// Draws a node (and its own transform, clip, mask, filters and opacity) onto `pm`. `parent` maps
/// the node's PARENT space to the pixmap.
///
/// `resvg::render_node` shifts the node by its `abs_layer_bounding_box`, which it takes from
/// usvg's (sometimes wrong) absolute transform; shifting back by the same amount cancels it
/// whatever its value is.
///
/// Every resvg drawing of an import goes through here, so this is where the filter work is paid
/// for: a node whose filters would cost more than what is left of the import's budget is not
/// drawn (`None`; the callers then leave the part out or ignore its filter, with a note).
fn draw_node(node: &usvg::Node, parent: &Affine, pm: &mut tiny_skia::Pixmap) -> Option<()> {
    let work = crate::svg::node_filter_work(node, parent);
    let left = FILTER_BUDGET.get();
    if work > left {
        return None;
    }
    FILTER_BUDGET.set(left - work);
    let bbox = node.abs_layer_bounding_box()?;
    // A panic inside resvg or tiny-skia (found by the grammar fuzz test: `feTurbulence` overflow,
    // `feDisplacementMap` size assertions) leaves out THIS part only; the caller names it.
    contain(|| {
        resvg::render_node(
            node,
            parent.pre_translate(bbox.x(), bbox.y()),
            &mut pm.as_mut(),
        )
    })
    .flatten()
}

/// Runs one piece of drawing; a panic inside the drawing libraries becomes `None`.
pub(crate) fn contain<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

thread_local! {
    /// Filter work (pixel visits, see `svg::filter_work`) the current import may still spend.
    static FILTER_BUDGET: std::cell::Cell<f64> =
        const { std::cell::Cell::new(crate::svg::MAX_FILTER_WORK) };
}

/// Gives the import that starts now on this thread the whole filter budget.
pub(crate) fn reset_filter_budget() {
    FILTER_BUDGET.set(crate::svg::MAX_FILTER_WORK);
}

fn draw_group(group: &usvg::Group, parent: &Affine, pm: &mut tiny_skia::Pixmap) -> Option<()> {
    draw_node(&usvg::Node::Group(Box::new(group.clone())), parent, pm)
}

/// A node drawn to a picture of its own: straight-alpha RGBA, trimmed to what is drawn.
pub(crate) struct Raster {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Draws `node` (whose parent space maps to the page by `parent`) inside `reg`.
pub(crate) fn raster_node(node: &usvg::Node, parent: &Affine, reg: &Region) -> Option<Raster> {
    let mut pm = reg.pixmap()?;
    draw_node(node, &reg.local(parent), &mut pm)?;
    let (w, h) = (reg.w as usize, reg.h as usize);
    let data = pm.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if data[(y * w + x) * 4 + 3] != 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            unpremultiply(&data[(y * w + x) * 4..(y * w + x) * 4 + 4], &mut rgba);
        }
    }
    Some(Raster {
        x: reg.x + x0 as i32,
        y: reg.y + y0 as i32,
        w: (x1 - x0) as u32,
        h: (y1 - y0) as u32,
        rgba,
    })
}

/// A pattern's tile drawn at `sx` x `sy` pixels per unit: straight-alpha RGBA.
pub(crate) fn pattern_tile(
    pattern: &usvg::Pattern,
    sx: f32,
    sy: f32,
) -> Option<(u32, u32, Vec<u8>)> {
    let rect = pattern.rect();
    let w = (rect.width() * sx).round();
    let h = (rect.height() * sy).round();
    if !(w >= 1.0 && h >= 1.0 && w <= 1024.0 && h <= 1024.0) {
        return None;
    }
    let (w, h) = (w as u32, h as u32);
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    draw_group(pattern.root(), &Affine::from_scale(sx, sy), &mut pm)?;
    let mut rgba = Vec::with_capacity(pm.data().len());
    for p in pm.data().as_chunks::<4>().0 {
        unpremultiply(p, &mut rgba);
    }
    Some((w, h, rgba))
}
