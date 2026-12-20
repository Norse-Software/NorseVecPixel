//! SVG as editable shapes: import turns every drawn path into a `VectorData` (so it can be
//! edited with the Node tool), export writes shape layers as `<path>` elements and picture
//! layers as embedded PNGs.
//!
//! Import is as careful as the picture import in `svg`: the file is untrusted, so the same size
//! limits and parser options apply, and the number of shapes is capped.
//!
//! The drawing becomes a TREE of items (`SvgItem`): shapes, groups that carry what SVG puts on a
//! group (opacity, blend mode, a clip path or mask as a layer mask, a blur or drop shadow as a
//! live effect), pattern fills and pictures. What cannot be kept editable is drawn with resvg
//! element by element and placed as a picture at the right place (`Picture`), with a note.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Cursor;
use std::path::Path;

use nvp_core::{
    BlendMode, Document, FillData, FillRule, GradientStop, LayerId, LayerKind, LineCap, LineJoin,
    Paint, PathBuilder, StrokeStyle, VectorData,
};
use resvg::usvg::{self, tiny_skia_path::PathSegment};

use crate::svg_raster::{self as raster, Affine, Region};

mod anim;
mod filtergraph;
mod masks;
#[cfg(test)]
mod symbols_tests;
mod text;
use crate::{IoError, svg};
pub use text::{SvgAnchor, SvgText, SvgTextChunk};

/// Most items (shapes, groups, pictures) one SVG may become; bigger drawings are opened as a
/// picture instead. Measured: 2900 small rounded rectangles import in 23 ms and build in 0.1 s;
/// the memory guard (`MAX_SHAPE_AREA`) is what limits big shapes, not this number.
pub const MAX_SHAPES: usize = 5000;
/// Why an import with more than `MAX_SHAPES` items was refused (a test keeps the number right).
const TOO_MANY_SHAPES: &str = "the SVG has more than 5000 shapes, the most one import makes \
    into separate layers (groups, pictures and copies made by <use> count too); split the \
    drawing into several imports of fewer shapes each";
/// Most page pixels all shapes together may cover (each shape is a picture of its bounding box).
const MAX_SHAPE_AREA: u64 = 256_000_000;
/// Most pixels all rasterised parts (masks, pictures) of one import may use.
const MAX_RASTER_TOTAL: u64 = 160_000_000;
/// Largest side of the page made for an imported drawing.
const MAX_SIDE: f32 = 16_384.0;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// One path of the drawing.
pub struct SvgShape {
    pub name: String,
    /// The SVG element's id (empty when it has none), so a text on this path can be linked to
    /// the shape layer.
    pub id: String,
    pub data: VectorData,
    /// Layer opacity and blend mode (a group that held only this shape).
    pub opacity: f32,
    pub blend: BlendMode,
    /// The shape's layer picture when it was drawn ahead of building the layers (on a worker
    /// thread, so building does not draw it); `None` as the import leaves it.
    pub drawn: Option<Box<SvgDrawn>>,
}

/// A shape drawn ahead of building its layer: the shape as placed (with the origin of its
/// picture) and the picture, for the placement and the picture window it was drawn for. The
/// builder uses it only when both still match, else it draws the shape itself.
pub struct SvgDrawn {
    /// The placement: scale `k`, then moved by (`dx`, `dy`), as `[k, dx, dy]`.
    pub place: [f32; 3],
    /// The window of shape space the picture was drawn in (left, top, right, bottom).
    pub clip: (i32, i32, i32, i32),
    pub data: VectorData,
    pub pixels: nvp_core::TiledImage,
}

/// How much of the page shows, 0..=255, for a rectangle of the page (nothing outside it).
/// The rectangle is in page pixels times `scale`: a mask made for a drawing that will be placed
/// at 2x is drawn at 2x from the vector clip path, so its edges stay anti-aliased at the size
/// they are used at (`import_shapes_from_bytes_at`).
pub struct SvgMask {
    pub scale: f32,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

/// A drop shadow kept as a layer effect (page pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgShadow {
    pub color: [f32; 3],
    pub opacity: f32,
    /// Blur sigma.
    pub size: f32,
    pub dx: f32,
    pub dy: f32,
}

/// A group with what SVG can put on one.
pub struct SvgGroup {
    pub name: String,
    pub opacity: f32,
    pub blend: BlendMode,
    /// A clip path and/or mask, already worked out as one coverage map.
    pub mask: Option<SvgMask>,
    /// A Gaussian blur of the whole group (sigma in page pixels), kept as a live filter layer.
    pub blur: Option<f32>,
    pub shadow: Option<SvgShadow>,
    /// The whole group painted in one colour (sRGB 0..=1), kept as a colour overlay effect.
    pub overlay: Option<[f32; 3]>,
    pub children: Vec<SvgItem>,
}

/// An element drawn by resvg and placed as pixels.
pub struct SvgPicture {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Straight alpha.
    pub rgba: Vec<u8>,
    pub blend: BlendMode,
    /// From the picture's own pixels to the page, `[sx, ky, kx, sy, tx, ty]`, for a picture
    /// kept at its own resolution (PDF import); `None` = placed pixel for pixel at (`x`, `y`).
    pub to_page: Option<[f32; 6]>,
}

#[allow(clippy::large_enum_variant)] // short-lived import tree; boxing would only add noise
pub enum SvgItem {
    Shape(SvgShape),
    Group(SvgGroup),
    Picture(SvgPicture),
    /// A fill layer (a pattern), to be masked by the group it sits in.
    Fill {
        name: String,
        fill: FillData,
    },
    /// A `<text>` that can become text layers (with its glyph outlines as the fallback).
    Text(SvgText),
    /// A `<use>` of a `<symbol>` that shows the symbol exactly as its other uses do.
    Instance(SvgInstance),
}

/// The content of an SVG `<symbol>` that can be a Vecpixel symbol: shapes, texts and plain
/// groups (nothing drawn as pixels), in the symbol's own coordinates moved so that its box
/// starts at 0, 0.
pub struct SvgSymbol {
    pub name: String,
    pub items: Vec<SvgItem>,
    /// Where the box started in the symbol's own coordinates (the content was moved by minus
    /// this).
    pub origin: (f32, f32),
    /// The size of the content's box, with room for strokes.
    pub size: (f32, f32),
}

/// One use of a symbol.
pub struct SvgInstance {
    pub name: String,
    /// Index into `SvgShapes::symbols`.
    pub symbol: usize,
    /// From the symbol's (moved) coordinates to the page: `[sx, ky, kx, sy, tx, ty]`.
    pub to_page: [f32; 6],
    pub opacity: f32,
    pub blend: BlendMode,
    /// The same use as ordinary items on the page, for when no symbol can be made of it.
    pub copies: Vec<SvgItem>,
}

/// A drawing read as items, bottom first.
pub struct SvgShapes {
    pub size: (u32, u32),
    pub items: Vec<SvgItem>,
    /// The symbols the `SvgItem::Instance`s show.
    pub symbols: Vec<SvgSymbol>,
    /// Things that were left out or simplified.
    pub notes: Vec<String>,
}

/// What an import made, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SvgStats {
    pub shapes: usize,
    pub groups: usize,
    pub pictures: usize,
    pub fills: usize,
    pub masks: usize,
    pub blurs: usize,
    pub shadows: usize,
    pub overlays: usize,
    /// `<text>` elements kept as text (their chunks become text layers).
    pub texts: usize,
    /// Uses of a symbol kept as instances (their copies are counted in the other numbers).
    pub instances: usize,
}

impl SvgShapes {
    /// Every editable shape, bottom first, groups opened.
    pub fn shapes(&self) -> Vec<&SvgShape> {
        fn rec<'a>(items: &'a [SvgItem], out: &mut Vec<&'a SvgShape>) {
            for i in items {
                match i {
                    SvgItem::Shape(s) => out.push(s),
                    SvgItem::Group(g) => rec(&g.children, out),
                    SvgItem::Text(t) => rec(&t.outlines, out),
                    SvgItem::Instance(i) => rec(&i.copies, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        rec(&self.items, &mut out);
        out
    }

    pub fn stats(&self) -> SvgStats {
        fn rec(items: &[SvgItem], s: &mut SvgStats) {
            for i in items {
                match i {
                    SvgItem::Shape(_) => s.shapes += 1,
                    SvgItem::Picture(_) => s.pictures += 1,
                    SvgItem::Fill { .. } => s.fills += 1,
                    SvgItem::Text(_) => s.texts += 1,
                    SvgItem::Instance(i) => {
                        s.instances += 1;
                        rec(&i.copies, s);
                    }
                    SvgItem::Group(g) => {
                        s.groups += 1;
                        s.masks += usize::from(g.mask.is_some());
                        s.blurs += usize::from(g.blur.is_some());
                        s.shadows += usize::from(g.shadow.is_some());
                        s.overlays += usize::from(g.overlay.is_some());
                        rec(&g.children, s);
                    }
                }
            }
        }
        let mut s = SvgStats::default();
        rec(&self.items, &mut s);
        s
    }
}

struct Ctx {
    page: (u32, u32),
    items: usize,
    shape_area: u64,
    raster_px: u64,
    /// Clip paths and masks are drawn at this multiple of the page size.
    mask_scale: f32,
    notes: HashSet<String>,
    over: Option<&'static str>,
    /// Names from `<title>` and `inkscape:label`, by element id.
    labels: svg::Labels,
    /// Walking the content of a symbol in its own coordinates (no instances inside it).
    in_symbol: bool,
    symbols: Vec<SvgSymbol>,
    /// `<symbol>` id -> its index in `symbols`, or `None` when it cannot be a symbol.
    symbol_of: std::collections::HashMap<String, Option<usize>>,
    /// Uses kept as copies because they turn, scale or move the symbol between whole pixels.
    moved_uses: usize,
}

impl Ctx {
    fn note(&mut self, s: impl Into<String>) {
        self.notes.insert(s.into());
    }

    /// Counts one more item; false (and the import is refused) past the cap.
    fn bump(&mut self) -> bool {
        self.items += 1;
        if self.items > MAX_SHAPES {
            self.over = Some(TOO_MANY_SHAPES);
            return false;
        }
        true
    }

    fn spend(&mut self, px: u64) -> bool {
        self.raster_px += px;
        self.raster_px <= MAX_RASTER_TOTAL
    }
}

fn map(t: &Affine, x: f32, y: f32) -> (f32, f32) {
    (t.sx * x + t.kx * y + t.tx, t.ky * x + t.sy * y + t.ty)
}

fn stretch(t: &Affine) -> f32 {
    (t.sx * t.sy - t.kx * t.ky).abs().sqrt()
}

fn colour(c: usvg::Color, opacity: f32) -> [u8; 4] {
    [
        c.red,
        c.green,
        c.blue,
        (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn stops(list: &[usvg::Stop], opacity: f32) -> Vec<GradientStop> {
    list.iter()
        .map(|s| GradientStop {
            pos: s.offset().get(),
            color: colour(s.color(), s.opacity().get() * opacity),
        })
        .collect()
}

fn spread_of(m: usvg::SpreadMethod) -> nvp_core::Spread {
    match m {
        usvg::SpreadMethod::Pad => nvp_core::Spread::Pad,
        usvg::SpreadMethod::Reflect => nvp_core::Spread::Reflect,
        usvg::SpreadMethod::Repeat => nvp_core::Spread::Repeat,
    }
}

/// ` spreadMethod="..."` for a gradient element (nothing for the default, pad).
fn spread_attr(s: nvp_core::Spread) -> String {
    match s {
        nvp_core::Spread::Pad => String::new(),
        other => format!(" spreadMethod=\"{}\"", other.word()),
    }
}

/// `None` for a pattern (handled separately).
fn paint(p: &usvg::Paint, opacity: f32, path: &Affine) -> Option<Paint> {
    Some(match p {
        usvg::Paint::Color(c) => Paint::Solid(colour(*c, opacity)),
        usvg::Paint::LinearGradient(g) => {
            let t = path.pre_concat(g.transform());
            Paint::Linear {
                from: map(&t, g.x1(), g.y1()),
                to: map(&t, g.x2(), g.y2()),
                stops: stops(g.stops(), opacity),
                spread: spread_of(g.spread_method()),
            }
        }
        usvg::Paint::RadialGradient(g) => {
            let t = path.pre_concat(g.transform());
            // A circle whose map is a rotation and an even scale, with no separate focus, is
            // kept as a plain circle; anything else keeps its matrix and focus.
            let even = (t.sx - t.sy).abs() < 1e-3 * stretch(&t).max(1e-6)
                && (t.kx + t.ky).abs() < 1e-3 * stretch(&t).max(1e-6);
            let focal = (g.fx() - g.cx()).abs() > 1e-4 || (g.fy() - g.cy()).abs() > 1e-4;
            let warp = (!even || focal).then(|| nvp_core::RadialWarp {
                matrix: [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty],
                center: (g.cx(), g.cy()),
                focus: (g.fx(), g.fy()),
                radius: g.r().get(),
            });
            Paint::Radial {
                center: map(&t, g.cx(), g.cy()),
                radius: g.r().get() * stretch(&t),
                stops: stops(g.stops(), opacity),
                spread: spread_of(g.spread_method()),
                warp,
            }
        }
        usvg::Paint::Pattern(_) => return None,
    })
}

fn blend_of(b: usvg::BlendMode) -> BlendMode {
    use usvg::BlendMode as U;
    match b {
        U::Normal => BlendMode::Normal,
        U::Multiply => BlendMode::Multiply,
        U::Screen => BlendMode::Screen,
        U::Overlay => BlendMode::Overlay,
        U::Darken => BlendMode::Darken,
        U::Lighten => BlendMode::Lighten,
        U::ColorDodge => BlendMode::ColorDodge,
        U::ColorBurn => BlendMode::ColorBurn,
        U::HardLight => BlendMode::HardLight,
        U::SoftLight => BlendMode::SoftLight,
        U::Difference => BlendMode::Difference,
        U::Exclusion => BlendMode::Exclusion,
        U::Hue => BlendMode::Hue,
        U::Saturation => BlendMode::Saturation,
        U::Color => BlendMode::Color,
        U::Luminosity => BlendMode::Luminosity,
    }
}

impl Ctx {
    /// The layer name for an element: its `<title>` or `inkscape:label`, else its `id`, else
    /// `fallback`; control characters dropped and the length bounded.
    fn name(&self, id: &str, fallback: &str) -> String {
        let named = self.labels.get(id).map(String::as_str).unwrap_or(id);
        // Ids made for labelled elements without one never show.
        let named = if named.starts_with("nvp-label-") {
            ""
        } else {
            named
        };
        crate::svg_prescan::clean_label(named).unwrap_or_else(|| fallback.to_string())
    }
}

/// Walks the children of `group`. `to_canvas` already includes the group's own transform; the
/// transforms are multiplied here rather than read from `abs_transform`, which usvg gets wrong for
/// the copies made by `<use>`.
fn walk_children(group: &usvg::Group, to_canvas: &Affine, ctx: &mut Ctx) -> Vec<SvgItem> {
    let mut out = Vec::new();
    let mut skip_markers = false;
    let kids = group.children();
    for (i, node) in kids.iter().enumerate() {
        if ctx.over.is_some() {
            break;
        }
        if std::mem::take(&mut skip_markers) {
            // The markers of the line before are its arrowheads now.
            continue;
        }
        match node {
            usvg::Node::Group(g) => out.extend(group_items(g, to_canvas, ctx)),
            usvg::Node::Text(t) => {
                let inner = group_items(t.flattened(), to_canvas, ctx);
                let name = ctx.name(t.id(), "Text");
                let attrs = ctx.labels.text_paths.get(t.id()).copied();
                match text::chunks_of(t, to_canvas, attrs) {
                    Ok(chunks) => {
                        if ctx.bump() {
                            let a = to_canvas;
                            out.push(SvgItem::Text(SvgText {
                                name,
                                chunks,
                                to_page: [a.sx, a.ky, a.kx, a.sy, a.tx, a.ty],
                                outlines: inner,
                            }));
                        }
                        continue;
                    }
                    Err(why) => ctx.note(format!(
                        "Some text was imported as letter outlines (not editable as text): {why}."
                    )),
                }
                if inner.len() > 1 && ctx.bump() {
                    out.push(SvgItem::Group(SvgGroup {
                        name: ctx.name(t.id(), "Text"),
                        opacity: 1.0,
                        blend: BlendMode::Normal,
                        mask: None,
                        blur: None,
                        shadow: None,
                        overlay: None,
                        children: inner,
                    }));
                } else {
                    out.extend(inner);
                }
            }
            usvg::Node::Image(_) => {
                if let Some(reg) = Region::whole(ctx.page) {
                    ctx.note("A picture inside the SVG was kept as a picture layer.");
                    out.extend(picture_of(
                        node,
                        to_canvas,
                        &reg,
                        "Picture",
                        BlendMode::Normal,
                        ctx,
                    ));
                }
            }
            usvg::Node::Path(p) => {
                let mut items = path_items(p, to_canvas, ctx);
                // usvg puts a line's markers in an unnamed group right after it.
                if let Some(arrows) = ctx.labels.arrows.get(p.id()).copied()
                    && let Some(usvg::Node::Group(m)) = kids.get(i + 1)
                    && m.id().is_empty()
                    && m.transform().is_identity()
                {
                    if put_arrows(&mut items, arrows) {
                        skip_markers = true;
                    } else {
                        ctx.note(
                            "Some markers were imported as separate shapes (they do not match \
                             the line's colour, or the line is closed or has several parts).",
                        );
                    }
                }
                out.extend(items);
            }
        }
    }
    out
}

/// Gives the one shape in `items` the arrowheads of its markers; false (nothing changed) when
/// they do not fit: the line is closed or has several parts, it has no plain solid stroke, or a
/// marker is painted in another colour.
fn put_arrows(items: &mut [SvgItem], arrows: crate::svg_prescan::MarkerArrows) -> bool {
    let [SvgItem::Shape(s)] = items else {
        return false;
    };
    let d = &mut s.data;
    if d.paths.len() != 1 || d.paths[0].closed || d.paths[0].nodes.len() < 2 {
        return false;
    }
    let Some(st) = d.stroke.as_mut() else {
        return false;
    };
    let Paint::Solid(c) = st.paint else {
        return false;
    };
    let fits = |a: &Option<crate::svg_prescan::MarkerArrow>| {
        a.is_none_or(|a| match a.fill {
            crate::svg_prescan::MarkerFill::Context => true,
            crate::svg_prescan::MarkerFill::Colour(rgb) => rgb == [c[0], c[1], c[2]],
        })
    };
    if !fits(&arrows.start) || !fits(&arrows.end) || st.brush.is_some() {
        return false;
    }
    let make = |a: crate::svg_prescan::MarkerArrow| nvp_core::Arrow {
        shape: a.shape,
        scale: a.scale,
        place: a.place,
    };
    st.opts.arrow_start = arrows.start.map(make);
    st.opts.arrow_end = arrows.end.map(make);
    true
}

/// Draws `node` with resvg inside `reg` and makes a picture item of it.
fn picture_of(
    node: &usvg::Node,
    parent: &Affine,
    reg: &Region,
    name: &str,
    blend: BlendMode,
    ctx: &mut Ctx,
) -> Option<SvgItem> {
    if !ctx.spend(reg.area()) {
        ctx.over
            .get_or_insert("the SVG needs too much memory to import part by part");
        return None;
    }
    if !ctx.bump() {
        return None;
    }
    let r = raster::raster_node(node, parent, reg)?;
    Some(SvgItem::Picture(SvgPicture {
        name: name.to_string(),
        x: r.x,
        y: r.y,
        w: r.w,
        h: r.h,
        rgba: r.rgba,
        blend,
        to_page: None,
    }))
}

fn blur_sigma(a: f32, b: f32, t: &Affine) -> Option<f32> {
    let (kx, ky) = (t.sx.hypot(t.ky), t.kx.hypot(t.sy));
    let (sx, sy) = (a * kx, b * ky);
    if (sx - sy).abs() > 0.05 * sx.max(sy).max(0.01) || sx > 100.0 {
        return None;
    }
    Some((sx + sy) * 0.5)
}

enum FilterPlan {
    None,
    Blur(f32),
    /// The group drawn in one flat colour (a colour overlay).
    Overlay([f32; 3]),
    /// A shadow or glow in the shapes' own colours; the colour in it is a placeholder until the
    /// children are known (`uniform_colour`).
    OwnShadow(SvgShadow),
    /// A filter that is left out; the shapes stay editable. The text names the filter.
    Dropped(String),
    Shadow(SvgShadow),
    /// A blurred copy behind the shape in the shape's own colours (the usual glow); it is only a
    /// layer effect when all shapes of the group have one colour, which is known after the
    /// children are read. The number is the blur sigma.
    OwnGlow(f32),
    Unsupported(&'static str),
}

fn is_ref(i: &usvg::filter::Input, name: &str) -> bool {
    matches!(i, usvg::filter::Input::Reference(r) if r == name)
}

/// Decides whether the filters of a group are one the layer system can do live.
fn plan_filters(g: &usvg::Group, t: &Affine) -> FilterPlan {
    use usvg::filter::{CompositeOperator as Op, Input, Kind};
    let fs = g.filters();
    if fs.is_empty() {
        return FilterPlan::None;
    }
    if fs.len() > 1 {
        return filtergraph::fallback(g);
    }
    let prims = fs[0].primitives();
    let shadow = |color: usvg::Color, opacity: f32, sx: f32, sy: f32, dx: f32, dy: f32| {
        let size = blur_sigma(sx, sy, t)?;
        // The offset is a vector: only the linear part of the transform applies.
        let (px, py) = (t.sx * dx + t.kx * dy, t.ky * dx + t.sy * dy);
        if px.abs() > 200.0 || py.abs() > 200.0 {
            return None;
        }
        Some(FilterPlan::Shadow(SvgShadow {
            color: [
                f32::from(color.red) / 255.0,
                f32::from(color.green) / 255.0,
                f32::from(color.blue) / 255.0,
            ],
            opacity,
            size,
            dx: px,
            dy: py,
        }))
    };
    let plan = match prims {
        [p] => match p.kind() {
            Kind::GaussianBlur(b) if matches!(b.input(), Input::SourceGraphic) => {
                blur_sigma(b.std_dev_x().get(), b.std_dev_y().get(), t).map(FilterPlan::Blur)
            }
            Kind::DropShadow(d) if matches!(d.input(), Input::SourceGraphic) => shadow(
                d.color(),
                d.opacity().get(),
                d.std_dev_x().get(),
                d.std_dev_y().get(),
                d.dx(),
                d.dy(),
            ),
            _ => None,
        },
        // Blur of the shape (or its alpha), put under the shape: a glow.
        [bl, mg] => match (bl.kind(), mg.kind()) {
            (Kind::GaussianBlur(b), Kind::Merge(m))
                if m.inputs().len() == 2
                    && is_ref(&m.inputs()[0], bl.result())
                    && matches!(m.inputs()[1], Input::SourceGraphic) =>
            {
                match b.input() {
                    Input::SourceAlpha => shadow(
                        usvg::Color::black(),
                        1.0,
                        b.std_dev_x().get(),
                        b.std_dev_y().get(),
                        0.0,
                        0.0,
                    ),
                    Input::SourceGraphic => blur_sigma(b.std_dev_x().get(), b.std_dev_y().get(), t)
                        .map(FilterPlan::OwnGlow),
                    _ => None,
                }
            }
            _ => None,
        },
        // Flood, composite in the shape, blur, shape over it: a coloured glow.
        [f, c1, bl, mg] => match (f.kind(), c1.kind(), bl.kind(), mg.kind()) {
            (Kind::Flood(fl), Kind::Composite(a), Kind::GaussianBlur(b), Kind::Merge(m))
                if is_ref(a.input1(), f.result())
                    && matches!(a.input2(), Input::SourceGraphic | Input::SourceAlpha)
                    && a.operator() == Op::In
                    && is_ref(b.input(), c1.result())
                    && m.inputs().len() == 2
                    && is_ref(&m.inputs()[0], bl.result())
                    && matches!(m.inputs()[1], Input::SourceGraphic) =>
            {
                shadow(
                    fl.color(),
                    fl.opacity().get(),
                    b.std_dev_x().get(),
                    b.std_dev_y().get(),
                    0.0,
                    0.0,
                )
            }
            // The same glow written the other way round (blur the shape's alpha first, then
            // colour it with a flood cut to that blur): what hand-written glows and several
            // editors produce. `in` keeps only the blurred alpha, so the blur may also read the
            // whole shape. (The names `f, c1, bl, mg` follow the other order: here `f` is the
            // blur, `c1` the flood and `bl` the composite.)
            (Kind::GaussianBlur(b), Kind::Flood(fl), Kind::Composite(a), Kind::Merge(m))
                if matches!(b.input(), Input::SourceAlpha | Input::SourceGraphic)
                    && is_ref(a.input1(), c1.result())
                    && is_ref(a.input2(), f.result())
                    && a.operator() == Op::In
                    && m.inputs().len() == 2
                    && is_ref(&m.inputs()[0], bl.result())
                    && matches!(m.inputs()[1], Input::SourceGraphic) =>
            {
                shadow(
                    fl.color(),
                    fl.opacity().get(),
                    b.std_dev_x().get(),
                    b.std_dev_y().get(),
                    0.0,
                    0.0,
                )
            }
            _ => None,
        },
        // Blur of the shape's alpha, moved, put under the shape: a black shadow.
        [a, b, c] => match (a.kind(), b.kind(), c.kind()) {
            (Kind::GaussianBlur(bl), Kind::Offset(o), Kind::Merge(m))
                if matches!(bl.input(), Input::SourceAlpha)
                    && is_ref(o.input(), a.result())
                    && m.inputs().len() == 2
                    && is_ref(&m.inputs()[0], b.result())
                    && matches!(m.inputs()[1], Input::SourceGraphic) =>
            {
                shadow(
                    usvg::Color::black(),
                    1.0,
                    bl.std_dev_x().get(),
                    bl.std_dev_y().get(),
                    o.dx(),
                    o.dy(),
                )
            }
            _ => None,
        },
        // Flood, composite in the shape, blur, offset, shape over it: the usual editor shadow.
        [f, c1, bl, o, c2] => match (f.kind(), c1.kind(), bl.kind(), o.kind(), c2.kind()) {
            (
                Kind::Flood(fl),
                Kind::Composite(a),
                Kind::GaussianBlur(b),
                Kind::Offset(off),
                Kind::Composite(z),
            ) if is_ref(a.input1(), f.result())
                && matches!(a.input2(), Input::SourceGraphic)
                && a.operator() == Op::In
                && is_ref(b.input(), c1.result())
                && is_ref(off.input(), bl.result())
                && matches!(z.input1(), Input::SourceGraphic)
                && is_ref(z.input2(), o.result())
                && z.operator() == Op::Over =>
            {
                shadow(
                    fl.color(),
                    fl.opacity().get(),
                    b.std_dev_x().get(),
                    b.std_dev_y().get(),
                    off.dx(),
                    off.dy(),
                )
            }
            _ => None,
        },
        _ => None,
    };
    plan.or_else(|| filtergraph::reduce(&fs[0], t))
        .unwrap_or_else(|| filtergraph::fallback(g))
}

/// Draws the group with resvg and returns it as one picture (with a note), or `None` when that
/// is not possible (then the filter is ignored and a note says so).
fn as_picture(
    g: &usvg::Group,
    parent: &Affine,
    to_canvas: &Affine,
    name: &str,
    blend: BlendMode,
    why: &str,
    ctx: &mut Ctx,
) -> Option<Vec<SvgItem>> {
    let reg = Region::of_rect(g.layer_bounding_box().to_rect(), to_canvas, ctx.page, 2);
    let node = usvg::Node::Group(Box::new(g.clone()));
    let label = format!("{name} (picture)");
    if let Some(reg) = reg
        && let Some(pic) = picture_of(&node, parent, &reg, &label, blend, ctx)
    {
        ctx.note(format!(
            "\'{name}\' uses {why}; it was drawn as a picture and is no longer editable."
        ));
        return Some(vec![pic]);
    }
    ctx.note(format!(
        "\'{name}\' uses {why} and could not be drawn as a picture; its filter was ignored."
    ));
    None
}

/// The one colour (sRGB 0..=1) all shapes of `items` are painted in, if there is exactly one;
/// pictures, gradients, patterns and fill layers have none.
fn uniform_colour(items: &[SvgItem]) -> Option<[f32; 3]> {
    fn rec(items: &[SvgItem], found: &mut Option<[u8; 3]>) -> bool {
        let see = |c: [u8; 4], found: &mut Option<[u8; 3]>| {
            let rgb = [c[0], c[1], c[2]];
            match found {
                None => {
                    *found = Some(rgb);
                    true
                }
                Some(f) => *f == rgb,
            }
        };
        for i in items {
            let ok = match i {
                SvgItem::Shape(s) => {
                    let d = &s.data;
                    if !d.extras.is_empty() {
                        return false;
                    }
                    let fill = match &d.fill {
                        None => true,
                        Some(Paint::Solid(c)) => see(*c, found),
                        Some(_) => false,
                    };
                    let stroke = match &d.stroke {
                        None => true,
                        Some(st) => match &st.paint {
                            Paint::Solid(c) => see(*c, found),
                            _ => false,
                        },
                    };
                    fill && stroke
                }
                SvgItem::Group(g) => {
                    g.blur.is_none() && g.shadow.is_none() && rec(&g.children, found)
                }
                SvgItem::Text(t) => rec(&t.outlines, found),
                SvgItem::Instance(i) => rec(&i.copies, found),
                _ => false,
            };
            if !ok {
                return false;
            }
        }
        true
    }
    let mut found = None;
    if rec(items, &mut found) {
        found.map(|c| c.map(|v| f32::from(v) / 255.0))
    } else {
        None
    }
}

fn group_items(g: &usvg::Group, parent: &Affine, ctx: &mut Ctx) -> Vec<SvgItem> {
    let sym = ctx.labels.symbol_uses.get(g.id()).cloned();
    let (Some(sym), Some(plan)) = (sym, use_plan(g)) else {
        return group_items_plain(g, parent, ctx);
    };
    let copies = use_copies(g, parent, &plan, ctx);
    if ctx.in_symbol || copies.is_empty() || ctx.over.is_some() {
        return copies;
    }
    match symbol_instance(&plan, parent.pre_concat(g.transform()), &sym, &copies, ctx) {
        Some((symbol, a)) => {
            let fallback = ctx
                .labels
                .symbol_names
                .get(&sym)
                .cloned()
                .unwrap_or_else(|| "Symbol".into());
            vec![SvgItem::Instance(SvgInstance {
                name: ctx.name(g.id(), &fallback),
                symbol,
                to_page: [a.sx, a.ky, a.kx, a.sy, a.tx, a.ty],
                opacity: plan.opacity,
                blend: plan.blend,
                copies,
            })]
        }
        None => copies,
    }
}

/// How usvg drew a `<use>` of a `<symbol>`: the group holding the symbol's content, the map
/// from the content to the use's space (x, y, viewBox), the use's opacity and blend mode and
/// the clip rectangle of the symbol's viewport (unless `overflow="visible"`).
struct UsePlan<'a> {
    inner: &'a usvg::Group,
    t: Affine,
    opacity: f32,
    blend: BlendMode,
    /// The clip's own space -> the use's space, and the rectangle in its own space.
    clip: Option<(Affine, [f32; 4])>,
}

/// `None` when the use has a mask, a filter or a clip that is not a plain rectangle: it is then
/// read like any other group.
fn use_plan(g: &usvg::Group) -> Option<UsePlan<'_>> {
    if g.mask().is_some() || !g.filters().is_empty() {
        return None;
    }
    let clip = match g.clip_path() {
        None => None,
        Some(cp) => Some(clip_box(cp)?),
    };
    // usvg wraps the content in unnamed groups carrying the placement and the use's look.
    let (mut inner, mut t) = (g, Affine::identity());
    let (mut opacity, mut blend) = (g.opacity().get(), blend_of(g.blend_mode()));
    while let [usvg::Node::Group(c)] = inner.children()
        && c.id().is_empty()
        && c.clip_path().is_none()
        && c.mask().is_none()
        && c.filters().is_empty()
        && (c.blend_mode() == usvg::BlendMode::Normal || blend == BlendMode::Normal)
    {
        if c.blend_mode() != usvg::BlendMode::Normal {
            blend = blend_of(c.blend_mode());
        }
        opacity *= c.opacity().get();
        t = t.pre_concat(c.transform());
        inner = c.as_ref();
    }
    Some(UsePlan {
        inner,
        t,
        opacity,
        blend,
        clip,
    })
}

/// Whether the box `b` (canvas) lies inside the rectangle `r` of a clip whose space maps to the
/// canvas by `m`.
fn inside_clip(m: &Affine, r: [f32; 4], b: [f32; 4]) -> bool {
    let Some(back) = m.invert() else {
        return false;
    };
    let tol = 0.01 * (r[2] - r[0]).abs().max(r[3] - r[1]).max(1.0);
    [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])]
        .into_iter()
        .all(|(x, y)| {
            let (u, v) = map(&back, x, y);
            u >= r[0] - tol && v >= r[1] - tol && u <= r[2] + tol && v <= r[3] + tol
        })
}

/// The items of a symbol use on the page. A viewport clip that cuts nothing is left out (most
/// symbols are drawn inside their viewport), else it becomes the layer mask of the use's group
/// as for any clipped group.
fn use_copies(g: &usvg::Group, parent: &Affine, plan: &UsePlan, ctx: &mut Ctx) -> Vec<SvgItem> {
    let use_space = parent.pre_concat(g.transform());
    let mut items = walk_children(plan.inner, &use_space.pre_concat(plan.t), ctx);
    if items.is_empty() {
        return items;
    }
    let mut tight = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    items_box(&items, &mut tight, false);
    let cut = plan
        .clip
        .is_some_and(|(ct, r)| !inside_clip(&use_space.pre_concat(ct), r, tight));
    let name = ctx.name(g.id(), "Group");
    let mask = if cut {
        let m = build_mask(g, &use_space, ctx);
        if m.is_none() {
            ctx.note(format!(
                "The clip path or mask of '{name}' was too large or could not be drawn, and was ignored."
            ));
        }
        m
    } else {
        None
    };
    let plain = mask.is_none() && plan.opacity >= 1.0 && plan.blend == BlendMode::Normal;
    if plain && items.len() < 2 {
        return items;
    }
    if mask.is_none() && items.len() == 1 && matches!(items[0], SvgItem::Shape(_)) {
        if let Some(SvgItem::Shape(s)) = items.first_mut() {
            s.opacity *= plan.opacity;
            s.blend = plan.blend;
        }
        return items;
    }
    if !ctx.bump() {
        return Vec::new();
    }
    vec![SvgItem::Group(SvgGroup {
        name,
        opacity: plan.opacity,
        blend: plan.blend,
        mask,
        blur: None,
        shadow: None,
        overlay: None,
        children: items,
    })]
}

/// Items that can live in a symbol's own coordinates: shapes, texts and plain groups (nothing
/// that was drawn in page pixels: pictures, fill layers, masks, blurs, shadows, overlays).
fn local_ok(i: &SvgItem) -> bool {
    match i {
        SvgItem::Shape(_) => true,
        SvgItem::Text(t) => t.outlines.iter().all(local_ok),
        SvgItem::Group(g) => {
            g.mask.is_none()
                && g.blur.is_none()
                && g.shadow.is_none()
                && g.overlay.is_none()
                && g.children.iter().all(local_ok)
        }
        SvgItem::Instance(i) => i.copies.iter().all(local_ok),
        SvgItem::Picture(_) | SvgItem::Fill { .. } => false,
    }
}

/// Grows `b` (x0, y0, x1, y1) by the box of `items`: nodes and curve handles, with room for
/// strokes and arrowheads (generous room when `pad`: for the picture a shape is drawn in; just
/// the half line width and the heads otherwise: for telling whether a clip cuts anything).
fn items_box(items: &[SvgItem], b: &mut [f32; 4], pad: bool) {
    for i in items {
        match i {
            SvgItem::Shape(s) => {
                let d = &s.data;
                let extra = d.extras.iter().filter_map(|e| match &e.kind {
                    nvp_core::ExtraKind::Stroke(st) => Some(st),
                    nvp_core::ExtraKind::Fill(_) => None,
                });
                let mut m = if pad { 1.0f32 } else { 0.0 };
                for st in d.stroke.iter().chain(extra) {
                    let w = st.width.max(0.0);
                    let heads = [st.opts.arrow_start, st.opts.arrow_end]
                        .iter()
                        .flatten()
                        .map(|a| a.scale * w.max(1.0) * 4.0)
                        .fold(0.0f32, f32::max);
                    m = m.max(if pad {
                        w * 0.5 * st.miter_limit.clamp(1.0, 10.0) + heads * 10.0 + 1.0
                    } else {
                        w * 0.5 + heads
                    });
                }
                for p in &d.paths {
                    for n in &p.nodes {
                        for (x, y) in std::iter::once((n.x, n.y)).chain(n.h_in).chain(n.h_out) {
                            b[0] = b[0].min(x - m);
                            b[1] = b[1].min(y - m);
                            b[2] = b[2].max(x + m);
                            b[3] = b[3].max(y + m);
                        }
                    }
                }
            }
            SvgItem::Text(t) => items_box(&t.outlines, b, pad),
            SvgItem::Group(g) => items_box(&g.children, b, pad),
            SvgItem::Instance(i) => items_box(&i.copies, b, pad),
            SvgItem::Picture(_) | SvgItem::Fill { .. } => {}
        }
    }
}

/// `items` moved by (`dx`, `dy`).
fn moved(items: Vec<SvgItem>, dx: f32, dy: f32) -> Vec<SvgItem> {
    let t = nvp_core::Transform::translate(dx, dy);
    items
        .into_iter()
        .map(|i| match i {
            SvgItem::Shape(mut s) => {
                s.data = s.data.transformed(t);
                SvgItem::Shape(s)
            }
            SvgItem::Group(mut g) => {
                g.children = moved(std::mem::take(&mut g.children), dx, dy);
                SvgItem::Group(g)
            }
            SvgItem::Text(mut tx) => {
                tx.to_page[4] += dx;
                tx.to_page[5] += dy;
                tx.outlines = moved(std::mem::take(&mut tx.outlines), dx, dy);
                SvgItem::Text(tx)
            }
            other => other,
        })
        .collect()
}

/// Whether two lists of symbol content draw the same (names do not count: unnamed paths are
/// numbered as they are met).
fn same_items(a: &[SvgItem], b: &[SvgItem]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (SvgItem::Shape(p), SvgItem::Shape(q)) => {
                p.data == q.data && p.opacity == q.opacity && p.blend == q.blend
            }
            (SvgItem::Group(p), SvgItem::Group(q)) => {
                p.opacity == q.opacity
                    && p.blend == q.blend
                    && p.mask.is_none()
                    && q.mask.is_none()
                    && p.blur == q.blur
                    && p.shadow == q.shadow
                    && p.overlay == q.overlay
                    && same_items(&p.children, &q.children)
            }
            (SvgItem::Text(p), SvgItem::Text(q)) => {
                p.to_page == q.to_page
                    && p.chunks.len() == q.chunks.len()
                    && p.chunks.iter().zip(&q.chunks).all(|(c, d)| c.same(d))
                    && same_items(&p.outlines, &q.outlines)
            }
            _ => false,
        })
}

/// When the use with `plan` (its space maps to the page by `use_space`) of the symbol `sym` can
/// be an instance: the symbol's index and the map from the symbol's (moved) coordinates to the
/// page. The first use that works defines the symbol; a later use is an instance only when its
/// content is exactly the same (a `fill` set on one `<use>` and inherited by the content, for
/// example, makes it different), else it stays copies, as do uses whose copies hold anything
/// drawn as pixels or a viewport clip that cuts. Nothing is counted twice: the copies were
/// counted already, the symbol's own content is counted once, when it is made. Uses inside a
/// symbol's content stay copies (`in_symbol`), so nesting costs at most two walks per level.
fn symbol_instance(
    plan: &UsePlan,
    use_space: Affine,
    sym: &str,
    copies: &[SvgItem],
    ctx: &mut Ctx,
) -> Option<(usize, Affine)> {
    if ctx.symbol_of.get(sym) == Some(&None) || !copies.iter().all(local_ok) {
        return None;
    }
    let to_page = use_space.pre_concat(plan.t);
    // An instance shows the master's pictures moved: only a move by whole pixels keeps them
    // exactly as sharp as copies drawn in place (a turn, a scale or a move between pixels would
    // resample them).
    let whole = |a: &Affine| {
        let near = |v: f32| (v - v.round()).abs() < 1e-3;
        near(a.tx) && near(a.ty)
    };
    let linear_ok = (to_page.sx - 1.0).abs() < 1e-5
        && (to_page.sy - 1.0).abs() < 1e-5
        && to_page.kx.abs() < 1e-5
        && to_page.ky.abs() < 1e-5;
    if !linear_ok {
        ctx.moved_uses += 1;
        return None;
    }
    if let Some(Some(idx)) = ctx.symbol_of.get(sym).copied() {
        let (ox, oy) = ctx.symbols[idx].origin;
        if !whole(&to_page.pre_translate(ox, oy)) {
            ctx.moved_uses += 1;
            return None;
        }
    }
    let snap = (ctx.items, ctx.shape_area, ctx.over);
    ctx.in_symbol = true;
    let local = walk_children(plan.inner, &Affine::identity(), ctx);
    ctx.in_symbol = false;
    let failed = ctx.over.is_some();
    let used = ctx.items - snap.0;
    (ctx.items, ctx.shape_area, ctx.over) = snap;
    let rounded = |a: Affine| Affine::from_row(1.0, 0.0, 0.0, 1.0, a.tx.round(), a.ty.round());
    if let Some(Some(idx)) = ctx.symbol_of.get(sym).copied() {
        let (ox, oy) = ctx.symbols[idx].origin;
        let local = moved(local, -ox, -oy);
        let at = to_page.pre_translate(ox, oy);
        return same_items(&local, &ctx.symbols[idx].items).then(|| (idx, rounded(at)));
    }
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    items_box(&local, &mut b, true);
    let usable = !failed
        && !local.is_empty()
        && local.iter().all(local_ok)
        && b.iter().all(|v| v.is_finite() && v.abs() < 1.0e7)
        && b[2] > b[0]
        && b[3] > b[1]
        && ctx.symbols.len() < nvp_core::symbols::MAX_SYMBOLS;
    if !usable {
        ctx.symbol_of.insert(sym.to_string(), None);
        return None;
    }
    // The master's layers are made once more than the copies.
    ctx.items += used;
    if ctx.items > MAX_SHAPES {
        ctx.over = Some(TOO_MANY_SHAPES);
        return None;
    }
    // The box starts where this use lands on a whole pixel (so it is a whole-pixel move).
    b[0] = (b[0] + to_page.tx).floor() - to_page.tx;
    b[1] = (b[1] + to_page.ty).floor() - to_page.ty;
    let idx = ctx.symbols.len();
    ctx.symbols.push(SvgSymbol {
        name: ctx
            .labels
            .symbol_names
            .get(sym)
            .cloned()
            .unwrap_or_else(|| "Symbol".into()),
        items: moved(local, -b[0], -b[1]),
        origin: (b[0], b[1]),
        size: (b[2] - b[0], b[3] - b[1]),
    });
    ctx.symbol_of.insert(sym.to_string(), Some(idx));
    Some((idx, rounded(to_page.pre_translate(b[0], b[1]))))
}

/// The clip `cp` as a rectangle (x0, y0, x1, y1) in its own space and the map from that space
/// to the clipped group's, when it is one plain rectangle (what usvg makes for a symbol's
/// viewport); `None` for any other clip.
fn clip_box(cp: &usvg::ClipPath) -> Option<(Affine, [f32; 4])> {
    if cp.clip_path().is_some() {
        return None;
    }
    let [usvg::Node::Path(p)] = cp.root().children() else {
        return None;
    };
    let pts = p.data().points();
    let r = p.data().bounds();
    let corner = |q: &usvg::tiny_skia_path::Point| {
        (q.x == r.left() || q.x == r.right()) && (q.y == r.top() || q.y == r.bottom())
    };
    if pts.len() != 4 || !pts.iter().all(corner) {
        return None;
    }
    Some((cp.transform(), [r.left(), r.top(), r.right(), r.bottom()]))
}

fn group_items_plain(g: &usvg::Group, parent: &Affine, ctx: &mut Ctx) -> Vec<SvgItem> {
    let to_canvas = parent.pre_concat(g.transform());
    if !g.should_isolate() {
        let children = walk_children(g, &to_canvas, ctx);
        // A plain group with several things in it stays a group layer.
        if children.len() >= 2 && ctx.bump() {
            return vec![SvgItem::Group(SvgGroup {
                name: ctx.name(g.id(), "Group"),
                opacity: 1.0,
                blend: BlendMode::Normal,
                mask: None,
                blur: None,
                shadow: None,
                overlay: None,
                children,
            })];
        }
        return children;
    }
    let name = ctx.name(g.id(), "Group");
    let blend = blend_of(g.blend_mode());
    let has_cut = g.clip_path().is_some() || g.mask().is_some();
    let mut plan = plan_filters(g, &to_canvas);
    let fallback = match &plan {
        FilterPlan::Unsupported(why) => Some(*why),
        FilterPlan::Shadow(_) | FilterPlan::OwnGlow(_) | FilterPlan::OwnShadow(_) if has_cut => {
            Some("a shadow together with a clip path or mask")
        }
        _ => None,
    };
    if let Some(why) = fallback
        && let Some(v) = as_picture(g, parent, &to_canvas, &name, blend, why, ctx)
    {
        return v;
    }
    if let FilterPlan::Dropped(what) = &plan {
        ctx.note(format!(
            "The filter of '{name}' ({what}) cannot be kept as a live layer; the group was \
             kept editable without it."
        ));
        plan = FilterPlan::None;
    }
    // The clip path and the mask become one layer mask on the group. A clip that is one
    // rectangle (a `<symbol>` viewport, an `<svg>` inside the drawing) is first checked against
    // what the group draws: when it cuts nothing it is left out (no mask, nothing lost).
    let box_clip = (g.mask().is_none() && matches!(plan, FilterPlan::None))
        .then(|| g.clip_path().and_then(clip_box))
        .flatten();
    let mut mask = None;
    let unable = |ctx: &mut Ctx| {
        ctx.note(format!(
            "The clip path or mask of '{name}' was too large or could not be drawn, and was ignored."
        ));
    };
    if has_cut && box_clip.is_none() {
        mask = build_mask(g, &to_canvas, ctx);
        if mask.is_none() {
            unable(ctx);
        }
    }
    let children = walk_children(g, &to_canvas, ctx);
    if let Some((ct, r)) = box_clip
        && !children.is_empty()
    {
        let mut tight = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        items_box(&children, &mut tight, false);
        let all = children.iter().all(local_ok);
        if !all || !inside_clip(&to_canvas.pre_concat(ct), r, tight) {
            mask = build_mask(g, &to_canvas, ctx);
            if mask.is_none() {
                unable(ctx);
            }
        } else if g.opacity().get() >= 1.0 && blend == BlendMode::Normal && children.len() < 2 {
            return children;
        }
    }
    if children.is_empty() || !ctx.bump() {
        return Vec::new();
    }
    if let FilterPlan::OwnGlow(sigma) = plan {
        plan = match uniform_colour(&children) {
            Some(color) => FilterPlan::Shadow(SvgShadow {
                color,
                opacity: 1.0,
                size: sigma,
                dx: 0.0,
                dy: 0.0,
            }),
            None => {
                let why = "a glow in the changing colours of its shapes";
                if let Some(v) = as_picture(g, parent, &to_canvas, &name, blend, why, ctx) {
                    return v;
                }
                FilterPlan::None
            }
        };
    }
    if let FilterPlan::OwnShadow(sh) = plan {
        plan = match uniform_colour(&children) {
            Some(color) => FilterPlan::Shadow(SvgShadow { color, ..sh }),
            None => {
                let why = "a shadow in the changing colours of its shapes";
                if let Some(v) = as_picture(g, parent, &to_canvas, &name, blend, why, ctx) {
                    return v;
                }
                FilterPlan::None
            }
        };
    }
    let overlay = match plan {
        FilterPlan::Overlay(c) => Some(c),
        _ => None,
    };
    let (blur, shadow) = match plan {
        FilterPlan::Blur(s) if s > 0.01 => (Some(s), None),
        FilterPlan::Shadow(s) => (None, Some(s)),
        _ => (None, None),
    };
    let opacity = g.opacity().get();
    // A group that only fades one shape is that shape's own opacity.
    if mask.is_none()
        && blur.is_none()
        && shadow.is_none()
        && overlay.is_none()
        && children.len() == 1
        && matches!(children[0], SvgItem::Shape(_))
    {
        return children
            .into_iter()
            .map(|c| match c {
                SvgItem::Shape(mut s) => {
                    s.opacity *= opacity;
                    s.blend = blend;
                    SvgItem::Shape(s)
                }
                other => other,
            })
            .collect();
    }
    vec![SvgItem::Group(SvgGroup {
        name,
        opacity,
        blend,
        mask,
        blur,
        shadow,
        overlay,
        children,
    })]
}

fn build_mask(g: &usvg::Group, to_canvas: &Affine, ctx: &mut Ctx) -> Option<SvgMask> {
    // The coverage is drawn from the vector path at the size the mask will be used at.
    let scale = ctx.mask_scale;
    let to_canvas = &to_canvas.post_scale(scale, scale);
    let page = (
        (ctx.page.0 as f32 * scale).ceil() as u32,
        (ctx.page.1 as f32 * scale).ceil() as u32,
    );
    let reg = Region::of_rect(g.layer_bounding_box().to_rect(), to_canvas, page, 2)?;
    if !ctx.spend(reg.area()) {
        return None;
    }
    let mut cov: Option<Vec<u8>> = None;
    if let Some(c) = g.clip_path() {
        cov = Some(raster::clip_coverage(c, to_canvas, &reg)?);
    }
    if let Some(m) = g.mask() {
        let b = raster::mask_coverage(m, to_canvas, &reg)?;
        cov = Some(match cov {
            None => b,
            Some(mut a) => {
                for (x, y) in a.iter_mut().zip(&b) {
                    *x = ((u32::from(*x) * u32::from(*y) + 127) / 255) as u8;
                }
                a
            }
        });
    }
    Some(SvgMask {
        scale,
        x: reg.x,
        y: reg.y,
        w: reg.w,
        h: reg.h,
        data: cov?,
    })
}

/// The pattern as a fill layer when its tile maps to the page by a turn and an even scale.
fn pattern_fill(pat: &usvg::Pattern, path_to_canvas: &Affine, name: &str) -> Option<FillData> {
    let ts = path_to_canvas.pre_concat(pat.transform());
    let (mut sx, mut sy) = ts.get_scale();
    if !(sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0) {
        return None;
    }
    // Keep the tile within what a pattern picture may be.
    let rect = pat.rect();
    let k = (1024.0 / (rect.width() * sx))
        .min(1024.0 / (rect.height() * sy))
        .min(1.0);
    sx *= k;
    sy *= k;
    let (w, h, rgba) = raster::pattern_tile(pat, sx, sy)?;
    // Where the tile's pixels land on the page.
    let m = ts
        .pre_translate(rect.x(), rect.y())
        .pre_scale(1.0 / sx, 1.0 / sy);
    let scale = m.sx.hypot(m.ky);
    let tol = 0.01 * scale.max(1e-6);
    if !(scale.is_finite() && (m.sx - m.sy).abs() < tol && (m.kx + m.ky).abs() < tol)
        || !(0.05..=16.0).contains(&scale)
    {
        return None;
    }
    let image = nvp_core::PatternImage::new(name, w, h, rgba)?;
    Some(FillData::Pattern {
        source: nvp_core::PatternSource::Image(image),
        scale,
        angle: m.ky.atan2(m.sx).to_degrees(),
        offset: [m.tx, m.ty],
    })
}

fn path_items(p: &usvg::Path, to_canvas: &Affine, ctx: &mut Ctx) -> Vec<SvgItem> {
    if !p.is_visible() {
        return Vec::new();
    }
    let t = *to_canvas;
    let mut pb = PathBuilder::new();
    let point = |q: usvg::tiny_skia_path::Point| map(&t, q.x, q.y);
    for seg in p.data().segments() {
        match seg {
            PathSegment::MoveTo(a) => {
                let a = point(a);
                pb.move_to(a.0, a.1);
            }
            PathSegment::LineTo(a) => {
                let a = point(a);
                pb.line_to(a.0, a.1);
            }
            PathSegment::QuadTo(c, a) => {
                let (c, a) = (point(c), point(a));
                pb.quad_to(c, a.0, a.1);
            }
            PathSegment::CubicTo(c1, c2, a) => {
                let (c1, c2, a) = (point(c1), point(c2), point(a));
                pb.cubic_to(c1, c2, a.0, a.1);
            }
            PathSegment::Close => pb.close(),
        }
    }
    let paths = pb.build();
    if paths.iter().all(|s| s.nodes.len() < 2) {
        return Vec::new();
    }
    let name = ctx.name(p.id(), &format!("Path {}", ctx.items + 1));

    // What this shape costs: a picture of its bounding box (cut to the page).
    if let Some(b) = p.stroke_bounding_box().transform(t) {
        let w = (b.right().min(ctx.page.0 as f32) - b.left().max(0.0)).max(0.0);
        let h = (b.bottom().min(ctx.page.1 as f32) - b.top().max(0.0)).max(0.0);
        ctx.shape_area += (w * h) as u64;
        if ctx.shape_area > MAX_SHAPE_AREA {
            ctx.over = Some("the shapes of the SVG would need too much memory");
            return Vec::new();
        }
    }

    // A pattern stroke cannot be kept: the whole element becomes a picture.
    let pattern_stroke = p
        .stroke()
        .is_some_and(|s| matches!(s.paint(), usvg::Paint::Pattern(_)));
    let mut pattern: Option<(FillData, f32)> = None;
    let mut give_up = pattern_stroke;
    if let Some(f) = p.fill()
        && let usvg::Paint::Pattern(pat) = f.paint()
        && !give_up
    {
        match pattern_fill(pat, &t, &name) {
            Some(fd) => pattern = Some((fd, f.opacity().get())),
            None => give_up = true,
        }
    }
    if give_up {
        let reg = Region::of_rect(p.stroke_bounding_box(), &t, ctx.page, 2);
        let n = usvg::Node::Path(Box::new(p.clone()));
        let label = format!("{name} (picture)");
        if let Some(reg) = reg
            && let Some(pic) = picture_of(&n, &t, &reg, &label, BlendMode::Normal, ctx)
        {
            ctx.note(format!(
                "'{name}' has a pattern that could not be kept editable; it was drawn as a picture."
            ));
            return vec![pic];
        }
        ctx.note(format!(
            "The pattern of '{name}' could not be drawn and was left out."
        ));
    }

    let mut items = Vec::new();
    // A pattern fill: a fill layer cut to the shape's outline.
    if let Some((fd, opacity)) = pattern
        && let Some(reg) = Region::of_rect(p.data().bounds(), &t, ctx.page, 2)
        && ctx.spend(reg.area())
    {
        let rule = match p.fill().map(|f| f.rule()) {
            Some(usvg::FillRule::EvenOdd) => resvg::tiny_skia::FillRule::EvenOdd,
            _ => resvg::tiny_skia::FillRule::Winding,
        };
        if let Some(cov) = raster::path_coverage(p.data(), rule, &t, &reg)
            && ctx.bump()
            && ctx.bump()
        {
            items.push(SvgItem::Group(SvgGroup {
                name: format!("{name} (pattern fill)"),
                opacity,
                blend: BlendMode::Normal,
                mask: Some(SvgMask {
                    scale: 1.0,
                    x: reg.x,
                    y: reg.y,
                    w: reg.w,
                    h: reg.h,
                    data: cov,
                }),
                blur: None,
                shadow: None,
                overlay: None,
                children: vec![SvgItem::Fill {
                    name: "Pattern".into(),
                    fill: fd,
                }],
            }));
        }
    }

    let fill = p
        .fill()
        .and_then(|f| paint(f.paint(), f.opacity().get(), &t));
    let k = stretch(&t);
    let stroke = p.stroke().and_then(|s| {
        let r = paint(s.paint(), s.opacity().get(), &t);
        Some(StrokeStyle {
            paint: r?,
            width: s.width().get() * k,
            cap: match s.linecap() {
                usvg::LineCap::Butt => LineCap::Butt,
                usvg::LineCap::Round => LineCap::Round,
                usvg::LineCap::Square => LineCap::Square,
            },
            join: match s.linejoin() {
                usvg::LineJoin::Round => LineJoin::Round,
                usvg::LineJoin::Bevel => LineJoin::Bevel,
                _ => LineJoin::Miter,
            },
            miter_limit: s.miterlimit().get(),
            dash: s
                .dasharray()
                .map(|d| d.iter().map(|v| v * k).collect())
                .unwrap_or_default(),
            brush: None,
            opts: nvp_core::StrokeOpts {
                // Dash lengths are scaled by `k` above; the start of the pattern with them.
                dash_offset: s.dashoffset() * k,
                ..Default::default()
            },
        })
    });
    if (fill.is_some() || stroke.is_some()) && ctx.bump() {
        items.push(SvgItem::Shape(SvgShape {
            name,
            id: p.id().to_string(),
            data: VectorData {
                paths,
                fill,
                stroke,
                fill_rule: match p.fill().map(|f| f.rule()) {
                    Some(usvg::FillRule::EvenOdd) => FillRule::EvenOdd,
                    _ => FillRule::NonZero,
                },
                origin: (0, 0),
                extras: Vec::new(),
                global_fill: None,
                global_stroke: None,
                overprint: false,
                repeater: None,
            },
            opacity: 1.0,
            blend: BlendMode::Normal,
            drawn: None,
        }));
    }
    items
}

/// Reads an SVG file as editable shapes. Fails (so the caller can open it as a picture) when the
/// drawing has no shapes, or has too many.
pub fn import_shapes(path: &Path) -> Result<SvgShapes, IoError> {
    svg::guarded(|| {
        let (tree, labels) = svg::parse_named(path)?;
        shapes_of(tree, labels, 1.0)
    })
}

/// Like `import_shapes` for SVG text that is already in memory.
pub fn import_shapes_from_bytes(data: &[u8]) -> Result<SvgShapes, IoError> {
    import_shapes_from_bytes_at(data, 1.0)
}

/// Like `import_shapes_from_bytes` for a drawing that will be placed `scale` times larger (or
/// smaller): clip paths and masks are drawn at that size instead of at the drawing's own size
/// and enlarged later, so their edges stay sharp. Shapes are unaffected (they are vectors).
pub fn import_shapes_from_bytes_at(data: &[u8], scale: f32) -> Result<SvgShapes, IoError> {
    let scale = if scale.is_finite() {
        scale.clamp(0.1, 8.0)
    } else {
        1.0
    };
    svg::guarded(|| {
        let (tree, labels) = svg::parse_bytes_named(data)?;
        shapes_of(tree, labels, scale)
    })
}

/// The scale at which a drawing of `page` pixels is placed on a canvas of `fit` pixels: scaled
/// down to fit, never up (0.1 at the smallest).
pub fn fit_scale(page: (u32, u32), fit: (u32, u32)) -> f32 {
    let (w, h) = (page.0.max(1) as f32, page.1.max(1) as f32);
    (fit.0 as f32 / w).min(fit.1 as f32 / h).clamp(0.1, 1.0)
}

/// Reads an SVG file as shapes for placing it on a canvas of `fit` pixels, parsing the file ONCE:
/// the drawing's size is known right after parsing, so clip paths and masks are drawn at the
/// placement scale ([`fit_scale`]) in the same pass (`import_shapes` followed by
/// `import_shapes_from_bytes_at` parsed it twice). Returns the shapes and that scale; the shapes
/// are the same as `import_shapes_from_bytes_at(bytes, scale)` gives.
pub fn import_shapes_fitted(path: &Path, fit: (u32, u32)) -> Result<(SvgShapes, f32), IoError> {
    svg::guarded(|| {
        let (tree, labels) = svg::parse_named(path)?;
        let size = tree.size();
        let (w, h) = (size.width(), size.height());
        let k = if w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0 {
            let page = (w.min(MAX_SIDE).ceil() as u32, h.min(MAX_SIDE).ceil() as u32);
            fit_scale(page, fit)
        } else {
            1.0
        };
        shapes_of(tree, labels, k).map(|s| (s, k))
    })
}

fn shapes_of(tree: usvg::Tree, labels: svg::Labels, mask_scale: f32) -> Result<SvgShapes, IoError> {
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
        return Err(corrupt("the SVG has no usable size"));
    }
    let page = (w.min(MAX_SIDE).ceil() as u32, h.min(MAX_SIDE).ceil() as u32);
    raster::reset_filter_budget();
    let mut ctx = Ctx {
        page,
        items: 0,
        shape_area: 0,
        raster_px: 0,
        mask_scale,
        notes: HashSet::new(),
        over: None,
        labels,
        in_symbol: false,
        symbols: Vec::new(),
        symbol_of: std::collections::HashMap::new(),
        moved_uses: 0,
    };
    let root = tree.root();
    let items = walk_children(
        root,
        &Affine::identity().pre_concat(root.transform()),
        &mut ctx,
    );
    if let Some(why) = ctx.over {
        return Err(corrupt(why));
    }
    if ctx.moved_uses > 0 {
        ctx.note(format!(
            "{} uses of symbols were imported as copies, not symbol instances: they turn or \
             scale the symbol or move it by part of a pixel, which an instance would draw less \
             sharply.",
            ctx.moved_uses
        ));
    }
    if ctx.labels.other_markers > 0 {
        ctx.note(
            "Markers that are not simple arrowheads (a triangle, open arrow, circle, square or \
             diamond at an end) were imported as separate shapes next to their lines.",
        );
    }
    let found = SvgShapes {
        size: page,
        items,
        symbols: std::mem::take(&mut ctx.symbols),
        notes: Vec::new(),
    };
    let stats = found.stats();
    if stats.shapes == 0 && stats.fills == 0 && stats.texts == 0 {
        return Err(corrupt("the SVG has no shapes"));
    }
    let mut notes: Vec<String> = ctx.notes.into_iter().collect();
    notes.sort();
    Ok(SvgShapes { notes, ..found })
}

// ------------------------------------------------------------------------------ export

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            c if c.is_control() => " ".to_string(),
            c => c.to_string(),
        })
        .collect()
}

/// What the SVG writer does besides the defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgOptions {
    /// Write pixel layers as embedded PNG pictures (otherwise they are left out, with a note).
    pub embed_pictures: bool,
    /// Digits after the decimal point in every number (0..=6): fewer make smaller files.
    pub decimals: u8,
    /// Also write hidden layers (marked `display="none"`).
    pub include_hidden: bool,
    /// Animate with CSS keyframes: the document is written as it is at the start of the work
    /// area and animated transforms, opacity and visibility play (see `svg_shapes/anim.rs`).
    pub animate: bool,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self {
            embed_pictures: true,
            decimals: 3,
            include_hidden: false,
            animate: false,
        }
    }
}

thread_local! {
    /// Digits for `num` while a document is being written.
    static DECIMALS: std::cell::Cell<usize> = const { std::cell::Cell::new(3) };
}

fn num(v: f32) -> String {
    let digits = DECIMALS.with(std::cell::Cell::get);
    let s = format!("{v:.digits$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

fn path_d(data: &VectorData) -> String {
    let mut d = String::new();
    for p in &data.paths {
        let Some(first) = p.nodes.first() else {
            continue;
        };
        let _ = write!(d, "M{} {}", num(first.x), num(first.y));
        let seg = |d: &mut String, a: &nvp_core::Node, b: &nvp_core::Node| {
            if a.h_out.is_none() && b.h_in.is_none() {
                let _ = write!(d, "L{} {}", num(b.x), num(b.y));
            } else {
                let c1 = a.h_out.unwrap_or((a.x, a.y));
                let c2 = b.h_in.unwrap_or((b.x, b.y));
                let _ = write!(
                    d,
                    "C{} {} {} {} {} {}",
                    num(c1.0),
                    num(c1.1),
                    num(c2.0),
                    num(c2.1),
                    num(b.x),
                    num(b.y)
                );
            }
        };
        for w in p.nodes.windows(2) {
            seg(&mut d, &w[0], &w[1]);
        }
        if p.closed && p.nodes.len() > 1 {
            seg(&mut d, &p.nodes[p.nodes.len() - 1], first);
            d.push('Z');
        }
    }
    d
}

fn matrix(t: nvp_core::Transform) -> String {
    format!(
        "matrix({} {} {} {} {} {})",
        num(t.a),
        num(t.b),
        num(t.c),
        num(t.d),
        num(t.tx),
        num(t.ty)
    )
}

fn css_blend(b: BlendMode) -> Option<&'static str> {
    Some(match b {
        BlendMode::Darken => "darken",
        BlendMode::Multiply => "multiply",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::Lighten => "lighten",
        BlendMode::Screen => "screen",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::Overlay => "overlay",
        BlendMode::SoftLight => "soft-light",
        BlendMode::HardLight => "hard-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
        BlendMode::Hue => "hue",
        BlendMode::Saturation => "saturation",
        BlendMode::Color => "color",
        BlendMode::Luminosity => "luminosity",
        _ => return None,
    })
}

fn hex3(c: [f32; 3]) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
}

const ALPHA_ONLY: &str = "0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0";

/// SVG filter primitives for a live filter, reading `input` (a filter source or a result name);
/// returns them with the name of their result. `None` when no faithful SVG form exists. Blurs,
/// everything works in linear light like the compositor.
fn filter_prims(
    f: &nvp_core::Filter,
    input: &str,
    tag: &str,
    defs: &mut String,
    canvas: (f32, f32),
) -> Option<(String, String)> {
    use nvp_core::Filter as F;
    let whole = |v: f32| (v + 0.5).floor();
    let mut p = String::new();
    let result;
    match *f {
        F::GaussianBlur { radius } => {
            if radius <= 0.0 {
                return Some((String::new(), input.to_string()));
            }
            result = format!("{tag}b");
            let _ = write!(
                p,
                "<feGaussianBlur in=\"{input}\" stdDeviation=\"{}\" color-interpolation-filters=\"linearRGB\" result=\"{result}\"/>",
                num(radius)
            );
        }
        F::ColorOverlay { color, opacity } => {
            result = format!("{tag}o");
            let _ = write!(
                p,
                "<feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{}\" flood-opacity=\"{}\" result=\"{tag}f\"/><feComposite in=\"{tag}f\" in2=\"{input}\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{result}\"/>",
                hex3(color),
                num(opacity)
            );
        }
        F::OuterGlow {
            color,
            opacity,
            size,
            spread,
        } => return Some(glow(input, tag, color, opacity, size, spread, 0.0, 0.0)),
        F::DropShadow {
            color,
            opacity,
            size,
            spread,
            dx,
            dy,
        } => {
            return Some(glow(
                input,
                tag,
                color,
                opacity,
                size,
                spread,
                whole(dx),
                whole(dy),
            ));
        }
        F::InnerShade {
            color,
            opacity,
            size,
            choke,
            dx,
            dy,
        } => {
            result = format!("{tag}s");
            let gain = 1.0 + 4.0 * choke;
            let _ = write!(
                p,
                "<feColorMatrix in=\"{input}\" type=\"matrix\" values=\"{ALPHA_ONLY}\" result=\"{tag}a\"/>"
            );
            let mut cur = format!("{tag}a");
            if size > 0.0 {
                let _ = write!(
                    p,
                    "<feGaussianBlur in=\"{cur}\" stdDeviation=\"{}\" color-interpolation-filters=\"linearRGB\" result=\"{tag}g\"/>",
                    num(size)
                );
                cur = format!("{tag}g");
            }
            if whole(dx) != 0.0 || whole(dy) != 0.0 {
                let _ = write!(
                    p,
                    "<feOffset in=\"{cur}\" dx=\"{}\" dy=\"{}\" result=\"{tag}t\"/>",
                    num(whole(dx)),
                    num(whole(dy))
                );
                cur = format!("{tag}t");
            }
            let _ = write!(
                p,
                "<feComponentTransfer in=\"{cur}\" result=\"{tag}i\"><feFuncA type=\"linear\" slope=\"{}\" intercept=\"{}\"/></feComponentTransfer><feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{}\" flood-opacity=\"{}\" result=\"{tag}f\"/><feComposite in=\"{tag}f\" in2=\"{tag}i\" operator=\"in\" result=\"{tag}m\"/><feComposite in=\"{tag}m\" in2=\"{input}\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{result}\"/>",
                num(-gain),
                num(gain),
                hex3(color),
                num(opacity)
            );
        }
        F::Stroke {
            color,
            opacity,
            width,
            position,
        } => {
            // The compositor looks at a disc; feMorphology looks at a square of the same
            // radius, so corners of the ring are slightly squarer than in the program.
            let w = width.floor() as i64;
            let (r_out, r_in) = match position {
                0 => (w, 0),
                1 => (0, w),
                _ => (w / 2, w / 2),
            };
            result = format!("{tag}r");
            let _ = write!(
                p,
                "<feColorMatrix in=\"{input}\" type=\"matrix\" values=\"{ALPHA_ONLY}\" result=\"{tag}a\"/>"
            );
            let mut top = input.to_string();
            if r_in > 0 {
                // Inside: the colour on top where the nearest empty spot is within the width.
                let _ = write!(
                    p,
                    "<feMorphology in=\"{tag}a\" operator=\"erode\" radius=\"{r_in}\" result=\"{tag}e\"/><feComponentTransfer in=\"{tag}e\" result=\"{tag}n\"><feFuncA type=\"linear\" slope=\"-1\" intercept=\"1\"/></feComponentTransfer><feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{c}\" flood-opacity=\"{o}\" result=\"{tag}if\"/><feComposite in=\"{tag}if\" in2=\"{tag}n\" operator=\"in\" result=\"{tag}im\"/><feComposite in=\"{tag}im\" in2=\"{input}\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{tag}t\"/>",
                    c = hex3(color),
                    o = num(opacity)
                );
                top = format!("{tag}t");
            }
            if r_out > 0 {
                let _ = write!(
                    p,
                    "<feMorphology in=\"{tag}a\" operator=\"dilate\" radius=\"{r_out}\" result=\"{tag}d\"/><feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{c}\" flood-opacity=\"{o}\" result=\"{tag}of\"/><feComposite in=\"{tag}of\" in2=\"{tag}d\" operator=\"in\" result=\"{tag}om\"/><feMerge color-interpolation-filters=\"linearRGB\" result=\"{result}\"><feMergeNode in=\"{tag}om\"/><feMergeNode in=\"{top}\"/></feMerge>",
                    c = hex3(color),
                    o = num(opacity)
                );
            } else {
                let _ = write!(
                    p,
                    "<feOffset in=\"{top}\" dx=\"0\" dy=\"0\" result=\"{result}\"/>"
                );
            }
        }
        F::GradientOverlay {
            from,
            to,
            opacity,
            angle,
            bounds,
        } => {
            let [mut x0, mut y0, mut x1, mut y1] = bounds;
            if x1 <= x0 || y1 <= y0 {
                (x0, y0, x1, y1) = (0.0, 0.0, canvas.0, canvas.1);
            }
            let (bw, bh) = (x1 - x0, y1 - y0);
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let (sin, cos) = angle.to_radians().sin_cos();
            let half = ((cos.abs() * bw + sin.abs() * bh) / 2.0).max(1e-3);
            // The gradient mixes the displayed colours like the compositor; the rectangle that
            // carries it covers the canvas and is brought in with feImage.
            let _ = write!(
                defs,
                "<linearGradient id=\"{tag}g\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"><stop offset=\"0\" stop-color=\"{}\"/><stop offset=\"1\" stop-color=\"{}\"/></linearGradient><rect id=\"{tag}k\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"url(#{tag}g)\" fill-opacity=\"{}\"/>",
                num(cx - half * cos),
                num(cy - half * sin),
                num(cx + half * cos),
                num(cy + half * sin),
                hex3(from),
                hex3(to),
                num(-canvas.0),
                num(-canvas.1),
                num(canvas.0 * 3.0),
                num(canvas.1 * 3.0),
                num(opacity)
            );
            result = format!("{tag}o");
            let _ = write!(
                p,
                "<feImage href=\"#{tag}k\" color-interpolation-filters=\"linearRGB\" result=\"{tag}i\"/><feComposite in=\"{tag}i\" in2=\"{input}\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{result}\"/>"
            );
        }
        F::Satin {
            color,
            opacity,
            size,
            spread,
            dx,
            dy,
        } => {
            let (dx, dy) = (whole(dx), whole(dy));
            result = format!("{tag}s");
            let _ = write!(
                p,
                "<feColorMatrix in=\"{input}\" type=\"matrix\" values=\"{ALPHA_ONLY}\" result=\"{tag}a\"/>"
            );
            let mut cur = format!("{tag}a");
            if size > 0.0 {
                let _ = write!(
                    p,
                    "<feGaussianBlur in=\"{cur}\" stdDeviation=\"{}\" color-interpolation-filters=\"linearRGB\" result=\"{tag}g\"/>",
                    num(size)
                );
                cur = format!("{tag}g");
            }
            // |A(x - d) - A(x + d)| as two clamped differences added together.
            let gain = 1.0 + 4.0 * spread;
            let _ = write!(
                p,
                "<feOffset in=\"{cur}\" dx=\"{}\" dy=\"{}\" result=\"{tag}p\"/><feOffset in=\"{cur}\" dx=\"{}\" dy=\"{}\" result=\"{tag}q\"/><feComposite in=\"{tag}p\" in2=\"{tag}q\" operator=\"arithmetic\" k1=\"0\" k2=\"{g}\" k3=\"-{g}\" k4=\"0\" result=\"{tag}u\"/><feComposite in=\"{tag}q\" in2=\"{tag}p\" operator=\"arithmetic\" k1=\"0\" k2=\"{g}\" k3=\"-{g}\" k4=\"0\" result=\"{tag}v\"/><feComposite in=\"{tag}u\" in2=\"{tag}v\" operator=\"arithmetic\" k1=\"0\" k2=\"1\" k3=\"1\" k4=\"0\" result=\"{tag}d\"/><feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{}\" flood-opacity=\"{}\" result=\"{tag}f\"/><feComposite in=\"{tag}f\" in2=\"{tag}d\" operator=\"in\" result=\"{tag}m\"/><feComposite in=\"{tag}m\" in2=\"{input}\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{result}\"/>",
                num(dx),
                num(dy),
                num(-dx),
                num(-dy),
                hex3(color),
                num(opacity),
                g = num(gain)
            );
        }
        F::Bevel {
            highlight,
            shadow,
            highlight_opacity,
            shadow_opacity,
            size,
            depth,
            dx,
            dy,
        } => {
            let (dx, dy) = (whole(dx), whole(dy));
            result = format!("{tag}z");
            let _ = write!(
                p,
                "<feColorMatrix in=\"{input}\" type=\"matrix\" values=\"{ALPHA_ONLY}\" result=\"{tag}a\"/>"
            );
            let mut cur = format!("{tag}a");
            if size > 0.0 {
                let _ = write!(
                    p,
                    "<feGaussianBlur in=\"{cur}\" stdDeviation=\"{}\" color-interpolation-filters=\"linearRGB\" result=\"{tag}g\"/>",
                    num(size)
                );
                cur = format!("{tag}g");
            }
            // The blurred alpha is the height: N is the height one step towards the light,
            // M one step away; the clamped difference times the depth lights or shades.
            let _ = write!(
                p,
                "<feOffset in=\"{cur}\" dx=\"{}\" dy=\"{}\" result=\"{tag}n\"/><feOffset in=\"{cur}\" dx=\"{}\" dy=\"{}\" result=\"{tag}m\"/>",
                num(-dx),
                num(-dy),
                num(dx),
                num(dy)
            );
            let d = num(depth);
            let _ = write!(
                p,
                "<feComposite in=\"{tag}n\" in2=\"{tag}m\" operator=\"arithmetic\" k1=\"0\" k2=\"{d}\" k3=\"-{d}\" k4=\"0\" result=\"{tag}l\"/><feComposite in=\"{tag}m\" in2=\"{tag}n\" operator=\"arithmetic\" k1=\"0\" k2=\"{d}\" k3=\"-{d}\" k4=\"0\" result=\"{tag}k\"/>"
            );
            let _ = write!(
                p,
                "<feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{}\" flood-opacity=\"{}\" result=\"{tag}hf\"/><feComposite in=\"{tag}hf\" in2=\"{tag}l\" operator=\"in\" result=\"{tag}hm\"/><feComposite in=\"{tag}hm\" in2=\"{input}\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{tag}h\"/><feFlood color-interpolation-filters=\"linearRGB\" flood-color=\"{}\" flood-opacity=\"{}\" result=\"{tag}sf\"/><feComposite in=\"{tag}sf\" in2=\"{tag}k\" operator=\"in\" result=\"{tag}sm\"/><feComposite in=\"{tag}sm\" in2=\"{tag}h\" operator=\"atop\" color-interpolation-filters=\"linearRGB\" result=\"{result}\"/>",
                hex3(highlight),
                num(highlight_opacity),
                hex3(shadow),
                num(shadow_opacity)
            );
        }
        _ => return None,
    }
    Some((p, result))
}

/// Glow or drop shadow: the blurred, shifted, thickened alpha filled with the colour, behind
/// the picture.
#[allow(clippy::too_many_arguments)]
fn glow(
    input: &str,
    tag: &str,
    color: [f32; 3],
    opacity: f32,
    size: f32,
    spread: f32,
    dx: f32,
    dy: f32,
) -> (String, String) {
    let mut p = format!(
        "<feColorMatrix in=\"{input}\" type=\"matrix\" values=\"{ALPHA_ONLY}\" result=\"{tag}a\"/>"
    );
    let mut cur = format!("{tag}a");
    if size > 0.0 {
        let _ = write!(
            p,
            "<feGaussianBlur in=\"{cur}\" stdDeviation=\"{}\" color-interpolation-filters=\"linearRGB\" result=\"{tag}g\"/>",
            num(size)
        );
        cur = format!("{tag}g");
    }
    if dx != 0.0 || dy != 0.0 {
        let _ = write!(
            p,
            "<feOffset in=\"{cur}\" dx=\"{}\" dy=\"{}\" result=\"{tag}t\"/>",
            num(dx),
            num(dy)
        );
        cur = format!("{tag}t");
    }
    if spread > 0.0 {
        let _ = write!(
            p,
            "<feComponentTransfer in=\"{cur}\" result=\"{tag}d\"><feFuncA type=\"linear\" slope=\"{}\"/></feComponentTransfer>",
            num(1.0 + 4.0 * spread)
        );
        cur = format!("{tag}d");
    }
    let result = format!("{tag}r");
    let _ = write!(
        p,
        "<feFlood flood-color=\"{}\" flood-opacity=\"{}\" color-interpolation-filters=\"linearRGB\" result=\"{tag}f\"/><feComposite in=\"{tag}f\" in2=\"{cur}\" operator=\"in\" result=\"{tag}c\"/><feMerge result=\"{result}\"><feMergeNode in=\"{tag}c\"/><feMergeNode in=\"{input}\"/></feMerge>",
        hex3(color),
        num(opacity)
    );
    (p, result)
}

struct Writer<'a> {
    doc: &'a Document,
    out: String,
    defs: String,
    notes: Vec<String>,
    next_id: u32,
    opts: &'a SvgOptions,
    /// The next `layer` call writes without opacity and blend mode (a clipping base, whose
    /// look is on the group around the run).
    plain_look: bool,
    /// The next `layer` call is clipped by this alpha mask (a layer clipped to its base).
    clip_with: Option<String>,
    /// The program's fonts: text layers are laid out with them and written as `<text>`;
    /// without them text layers are pictures.
    fonts: Option<&'a nvp_text::FontLibrary>,
    /// Symbols written as `<symbol>`: symbol id -> (element id, the master's content as
    /// written by a scratch writer, to compare instances with).
    symbols: std::collections::HashMap<u32, Option<(String, String)>>,
    /// CSS keyframes of an animated export.
    css: Option<anim::CssAnim>,
}

impl Writer<'_> {
    /// A pattern paint: one repeat as an embedded PNG inside a `<pattern>` placed by the same
    /// matrix the renderer uses (scaled to its size, turned, moved).
    fn pattern_ref(&mut self, pp: &nvp_core::PatternPaint) -> (String, f32) {
        let tile = nvp_raster::pattern::tile(pp);
        let m = nvp_raster::pattern::tile_matrix(pp, tile.unit);
        let png = crate::encode_png(&crate::Rgba8Image {
            width: tile.width,
            height: tile.height,
            data: tile.rgba.clone(),
            source_profile: None,
        });
        match png {
            Ok(png) => {
                self.next_id += 1;
                let id = format!("p{}", self.next_id);
                let _ = write!(
                    self.defs,
                    "<pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" width=\"{w}\" height=\"{h}\" patternTransform=\"matrix({} {} {} {} {} {})\"><image width=\"{w}\" height=\"{h}\" href=\"data:image/png;base64,{}\"/></pattern>",
                    num(m[0]),
                    num(m[1]),
                    num(m[2]),
                    num(m[3]),
                    num(m[4]),
                    num(m[5]),
                    nvp_core::base64::encode(&png),
                    w = tile.width,
                    h = tile.height,
                );
                (format!("url(#{id})"), pp.alpha)
            }
            Err(_) => {
                self.notes
                    .push("A pattern could not be written and became grey.".into());
                ("#808080".into(), pp.alpha)
            }
        }
    }

    /// A paint as an attribute value; gradients go to `<defs>`.
    fn paint_ref(&mut self, p: &Paint) -> (String, f32) {
        let rgb = |c: [u8; 4]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        match p {
            Paint::Solid(c) => (rgb(*c), f32::from(c[3]) / 255.0),
            Paint::Pattern(pp) => self.pattern_ref(pp),
            Paint::Linear {
                from,
                to,
                stops,
                spread,
            } => {
                self.next_id += 1;
                let id = format!("g{}", self.next_id);
                let _ = write!(
                    self.defs,
                    "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"{}>{}</linearGradient>",
                    num(from.0),
                    num(from.1),
                    num(to.0),
                    num(to.1),
                    spread_attr(*spread),
                    stop_list(stops)
                );
                (format!("url(#{id})"), 1.0)
            }
            Paint::Radial {
                center,
                radius,
                stops,
                spread,
                warp,
            } => {
                self.next_id += 1;
                let id = format!("g{}", self.next_id);
                let _ = match warp {
                    None => write!(
                        self.defs,
                        "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\"{}>{}</radialGradient>",
                        num(center.0),
                        num(center.1),
                        num(*radius),
                        spread_attr(*spread),
                        stop_list(stops)
                    ),
                    Some(w) => write!(
                        self.defs,
                        "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" fx=\"{}\" fy=\"{}\" r=\"{}\" gradientTransform=\"matrix({} {} {} {} {} {})\"{}>{}</radialGradient>",
                        num(w.center.0),
                        num(w.center.1),
                        num(w.focus.0),
                        num(w.focus.1),
                        num(w.radius),
                        num(w.matrix[0]),
                        num(w.matrix[1]),
                        num(w.matrix[2]),
                        num(w.matrix[3]),
                        num(w.matrix[4]),
                        num(w.matrix[5]),
                        spread_attr(*spread),
                        stop_list(stops)
                    ),
                };
                (format!("url(#{id})"), 1.0)
            }
        }
    }

    fn layer(&mut self, id: LayerId) {
        let plain = std::mem::take(&mut self.plain_look);
        let clip_mask = self.clip_with.take();
        let Some(layer) = self.doc.layer(id) else {
            return;
        };
        if !layer.visible && !self.opts.include_hidden {
            return;
        }
        let wrap = match self.css.as_mut() {
            Some(c) => c.wrap(self.doc, id),
            None => None,
        };
        let animated_xf = wrap.as_ref().is_some_and(|w| w.transform);
        let own_t = if animated_xf {
            nvp_core::anim::xform::layer_transform(self.doc, id, nvp_core::Transform::IDENTITY)
        } else {
            layer.transform
        };
        let wrap_start = self.out.len();
        let mut attrs = String::new();
        let fx = self.effect_filter(id, &layer.name);
        let mut masks: Vec<String> = Vec::new();
        if let Some(m) = self.mask_ref(id) {
            masks.push(m);
        }
        masks.extend(clip_mask);
        if !layer.visible && !wrap.as_ref().is_some_and(|w| w.visible) {
            attrs.push_str(" display=\"none\"");
        }
        if layer.opacity < 1.0 && !plain && !wrap.as_ref().is_some_and(|w| w.opacity) {
            let _ = write!(attrs, " opacity=\"{}\"", num(layer.opacity));
        }
        if plain {
            // The run's group carries opacity and blend mode.
        } else if let Some(css) = css_blend(layer.blend) {
            let _ = write!(attrs, " style=\"mix-blend-mode:{css}\"");
        } else if layer.blend != BlendMode::Normal {
            self.notes.push(format!(
                "Blend mode of '{}' has no SVG equivalent and was left out.",
                layer.name
            ));
        }
        let title = escape(&layer.name);
        // With effects or masks the opacity, blend and visibility go on a wrapper that carries
        // the SVG filter; the layer itself (inside its mask wrappers) is written without them.
        let wrapped = fx.is_some() || !masks.is_empty();
        let outer = if wrapped {
            std::mem::take(&mut attrs)
        } else {
            String::new()
        };
        let start = self.out.len();
        match layer.kind {
            LayerKind::Group => {
                if layer.group_mode.is_live() {
                    self.notes.push(format!(
                        "The group mode ({}) of '{}' has no SVG equivalent: its layers were \
                         written as an ordinary group.",
                        layer.group_mode.label(),
                        layer.name
                    ));
                }
                if !own_t.is_identity() {
                    let _ = write!(attrs, " transform=\"{}\"", matrix(own_t));
                }
                let children = layer.children.clone();
                if let Some(sid) = self
                    .doc
                    .instance_symbol(id)
                    .filter(|_| !layer.group_mode.is_live())
                    .and_then(|sym| self.symbol_ref(sym, &children))
                {
                    let _ = writeln!(
                        self.out,
                        "<use href=\"#{sid}\"{attrs}><title>{title}</title></use>"
                    );
                } else {
                    let _ = writeln!(self.out, "<g{attrs}><title>{title}</title>");
                    self.layers(&children);
                    self.out.push_str("</g>\n");
                }
            }
            LayerKind::Adjustment | LayerKind::LiveFilter => {
                let what = match self.doc.filter(id) {
                    Some(f) => format!("filter '{}'", f.kind()),
                    None => "adjustment".to_string(),
                };
                self.notes.push(format!(
                    "'{}' ({what}) cannot be written to SVG and was left out.",
                    layer.name
                ));
            }
            LayerKind::Fill => {
                if let Some(f) = self.doc.fill(id).cloned() {
                    self.fill_layer(&f, &layer.name, &attrs, &title);
                }
            }
            _ => {
                if let Some(v) = self.doc.vector(id).cloned() {
                    self.shape(&v, own_t, &attrs, &title);
                } else if !self.text_layer(id, own_t, &attrs, &title) {
                    self.picture(id, own_t, &attrs, &title);
                }
            }
        }
        if wrapped {
            let mut inner = self.out.split_off(start);
            for m in &masks {
                inner = format!("<g mask=\"url(#{m})\">\n{inner}</g>\n");
            }
            let filter = fx
                .map(|f| format!(" filter=\"url(#{f})\""))
                .unwrap_or_default();
            let _ = writeln!(self.out, "<g{outer}{filter}>\n{inner}</g>");
        }
        if let Some(w) = wrap {
            let inner = self.out.split_off(wrap_start);
            self.out.push_str(&w.open);
            self.out.push_str(&inner);
            self.out.push_str(&w.close);
        }
    }

    /// Writes sibling layers bottom first. A live filter layer that SVG can express wraps
    /// everything written before it in the same container in a filtered group, which is what it
    /// does to the layers below it.
    fn layers(&mut self, ids: &[LayerId]) {
        let start = self.out.len();
        let mut i = 0;
        while i < ids.len() {
            let id = ids[i];
            let end = self.clip_run_end(ids, i);
            if end > i + 1 {
                self.clip_run(&ids[i..end]);
                i = end;
                continue;
            }
            i += 1;
            let Some(layer) = self.doc.layer(id) else {
                continue;
            };
            if layer.kind == LayerKind::LiveFilter
                && layer.visible
                && let Some(f) = self.doc.filter(id).copied()
                && self.wrap_filter_layer(start, id, &f)
            {
                continue;
            }
            self.layer(id);
        }
    }

    fn wrap_filter_layer(&mut self, start: usize, id: LayerId, f: &nvp_core::Filter) -> bool {
        let Some(layer) = self.doc.layer(id) else {
            return false;
        };
        let name = layer.name.clone();
        let extras = layer.opacity < 1.0 || self.doc.mask(id).is_some();
        let Some(fid) = self.make_filter(&[*f]) else {
            return false;
        };
        if extras {
            self.notes.push(format!(
                "The opacity or mask of the filter layer '{name}' was left out."
            ));
        }
        let inner = self.out.split_off(start);
        let _ = writeln!(
            self.out,
            "<g filter=\"url(#{fid})\"><title>{}</title>\n{inner}</g>",
            escape(&name)
        );
        true
    }

    /// An SVG filter for a layer's effects; notes what cannot be written. `None` = no effect
    /// that shows can be written.
    fn effect_filter(&mut self, id: LayerId, name: &str) -> Option<String> {
        let fx = *self.doc.effects(id)?;
        let mut list = Vec::new();
        for (key, mut f) in fx.filters() {
            if f.is_identity() {
                continue;
            }
            // A gradient overlay spans the layer's own bounds, as the compositor does.
            if let nvp_core::Filter::GradientOverlay { bounds, .. } = &mut f
                && let Some(r) = self.doc.canvas_bounds(id)
            {
                *bounds = [r.x0, r.y0, r.x1, r.y1];
            }
            let (cw, ch) = self.doc.canvas_size();
            if filter_prims(&f, "x", "x", &mut String::new(), (cw as f32, ch as f32)).is_some() {
                list.push(f);
            } else {
                self.notes.push(format!(
                    "The layer effect '{key}' of '{name}' has no SVG equivalent and was left out."
                ));
            }
        }
        self.make_filter(&list)
    }

    /// Defines a `<filter>` that applies `list` one after the other to the source graphic.
    fn make_filter(&mut self, list: &[nvp_core::Filter]) -> Option<String> {
        let mut prims = String::new();
        let mut input = "SourceGraphic".to_string();
        for f in list {
            self.next_id += 1;
            let tag = format!("f{}", self.next_id);
            let (cw, ch) = self.doc.canvas_size();
            let (p, out) = filter_prims(f, &input, &tag, &mut self.defs, (cw as f32, ch as f32))?;
            prims.push_str(&p);
            input = out;
        }
        if prims.is_empty() {
            return None;
        }
        // The primitives are written for a document that blends in linear light; one that
        // blends on sRGB values mixes its effects there too (`Document::blend_space`).
        if self.doc.blend_space().is_encoded() {
            prims = prims.replace(
                "color-interpolation-filters=\"linearRGB\"",
                "color-interpolation-filters=\"sRGB\"",
            );
        }
        self.next_id += 1;
        let id = format!("fx{}", self.next_id);
        let (w, h) = self.doc.canvas_size();
        // Room around the canvas so glows of shapes beside it survive.
        let (w, h) = (w as f32, h as f32);
        // resvg draws an feImage element relative to the filter region instead of the user
        // space, so a filter that brings in a gradient starts its region at the canvas corner
        // (every renderer then agrees); glows left of or above the canvas are cut there.
        let (x0, y0) = if prims.contains("<feImage") {
            (0.0, 0.0)
        } else {
            (-w * 0.25, -h * 0.25)
        };
        let _ = write!(
            self.defs,
            "<filter id=\"{id}\" filterUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\">{prims}</filter>",
            num(x0),
            num(y0),
            num(w * 1.5),
            num(h * 1.5)
        );
        Some(id)
    }

    /// The attributes of an even line of width `width`.
    fn stroke_attrs(&mut self, s: &nvp_core::StrokeStyle, width: f32) -> String {
        let mut style = String::new();
        let (r, a) = self.paint_ref(&s.paint);
        let _ = write!(style, " stroke=\"{r}\" stroke-width=\"{}\"", num(width));
        if a < 1.0 {
            let _ = write!(style, " stroke-opacity=\"{}\"", num(a));
        }
        let cap = match s.cap {
            LineCap::Butt => "butt",
            LineCap::Round => "round",
            LineCap::Square => "square",
        };
        let join = match s.join {
            LineJoin::Miter => "miter",
            LineJoin::Round => "round",
            LineJoin::Bevel => "bevel",
        };
        let _ = write!(
            style,
            " stroke-linecap=\"{cap}\" stroke-linejoin=\"{join}\" stroke-miterlimit=\"{}\"",
            num(s.miter_limit)
        );
        if !s.dash.is_empty() {
            let d: Vec<String> = s.dash.iter().map(|v| num(*v)).collect();
            let _ = write!(style, " stroke-dasharray=\"{}\"", d.join(" "));
            if s.opts.dash_offset != 0.0 {
                let _ = write!(style, " stroke-dashoffset=\"{}\"", num(s.opts.dash_offset));
            }
        }
        style
    }

    fn shape(&mut self, v: &VectorData, t: nvp_core::Transform, attrs: &str, title: &str) {
        // A repeater's copies are written as plain paths.
        let v = &*v.expanded();
        let title_el = if title.is_empty() {
            String::new()
        } else {
            format!("<title>{title}</title>")
        };
        if !v.extras.is_empty() {
            // Several fills and strokes (Appearance): one group, the shape's own fill and stroke
            // first and every visible extra after it as a layered path of its own, in order.
            // Layer opacity and blend apply to the group, so the pieces fade together.
            let mut base = v.clone();
            base.extras.clear();
            let saved = std::mem::take(&mut self.out);
            if base.fill.is_some() || base.stroke.is_some() {
                self.shape(&base, t, "", "");
            }
            for e in v.extras.iter().filter(|e| e.visible) {
                let mut piece = VectorData {
                    fill: None,
                    stroke: None,
                    ..base.clone()
                };
                match &e.kind {
                    nvp_core::ExtraKind::Fill(p) => {
                        piece.fill = Some(nvp_core::Extra::faded(p, e.opacity));
                    }
                    nvp_core::ExtraKind::Stroke(s) => {
                        piece.stroke = Some(nvp_core::StrokeStyle {
                            paint: nvp_core::Extra::faded(&s.paint, e.opacity),
                            ..s.clone()
                        });
                    }
                }
                self.shape(&piece, t, "", "");
            }
            let inner = std::mem::replace(&mut self.out, saved);
            let _ = writeln!(self.out, "<g{attrs}>{title_el}{inner}</g>");
            return;
        }
        // Shape space -> picture pixel -> parent.
        let to_parent =
            nvp_core::Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32)).then(t);
        let mut style = String::new();
        match &v.fill {
            Some(p) => {
                let (r, a) = self.paint_ref(p);
                let _ = write!(style, " fill=\"{r}\"");
                if a < 1.0 {
                    let _ = write!(style, " fill-opacity=\"{}\"", num(a));
                }
                if v.fill_rule == FillRule::EvenOdd {
                    style.push_str(" fill-rule=\"evenodd\"");
                }
            }
            None => style.push_str(" fill=\"none\""),
        }
        let tr = if to_parent.is_identity() {
            String::new()
        } else {
            format!(" transform=\"{}\"", matrix(to_parent))
        };
        // A path brush, a width profile, arrowheads or an alignment are not a line of even width:
        // they are written as the planned pieces (see `nvp_core::strokeopts`).
        let special = v
            .stroke
            .as_ref()
            .filter(|s| s.width > 0.0 && nvp_core::strokeopts::needs_plan_on(&v.paths, s));
        let Some(s) = special else {
            if let Some(s) = v.stroke.as_ref() {
                style.push_str(&self.stroke_attrs(s, s.width));
            }
            let _ = writeln!(
                self.out,
                "<path d=\"{}\"{style}{tr}{attrs}>{title_el}</path>",
                path_d(v)
            );
            return;
        };
        let plan = nvp_core::strokeopts::plan(&v.paths, s);
        // Arrowheads as SVG markers where a marker draws them exactly; else filled shapes.
        let markers = if plan.arrows.is_empty() {
            None
        } else {
            let m = self.arrow_markers(&v.paths, s, &plan);
            if m.is_none() {
                self.notes.push(format!(
                    "The arrowheads of '{title}' were written as filled shapes, not SVG markers \
                     (markers need one open line with straight ends, a solid colour and an even \
                     width)."
                ));
            }
            m
        };
        let polygon_d = |polys: &[Vec<(f32, f32)>]| -> String {
            let mut d = String::new();
            for poly in polys {
                for (i, (x, y)) in poly.iter().enumerate() {
                    let _ = write!(
                        d,
                        "{}{} {}",
                        if i == 0 { "M" } else { "L" },
                        num(*x),
                        num(*y)
                    );
                }
                d.push('Z');
            }
            d
        };
        let (paint, alpha) = self.paint_ref(&s.paint);
        let opacity = if alpha < 1.0 {
            format!(" fill-opacity=\"{}\"", num(alpha))
        } else {
            String::new()
        };
        // Fill and line are written together so layer opacity applies to both as one.
        let mut body = String::new();
        match &plan.body {
            nvp_core::strokeopts::Body::Polygons(polys) => {
                let _ = write!(
                    body,
                    "<path d=\"{}\" fill=\"{paint}\"{opacity} fill-rule=\"nonzero\"{tr}/>",
                    polygon_d(polys)
                );
            }
            nvp_core::strokeopts::Body::Plain(paths) => {
                let shortened = VectorData {
                    paths: paths.clone(),
                    fill: None,
                    stroke: None,
                    fill_rule: FillRule::NonZero,
                    origin: (0, 0),
                    extras: Vec::new(),
                    global_fill: None,
                    global_stroke: None,
                    overprint: false,
                    repeater: None,
                };
                let line = self.stroke_attrs(s, plan.width);
                let marks = markers.as_deref().unwrap_or("");
                let _ = write!(
                    body,
                    "<path d=\"{}\" fill=\"none\"{line}{marks}{tr}/>",
                    path_d(&shortened)
                );
            }
        }
        if plan.align != nvp_core::StrokeAlign::Centre {
            // Cut to the inside or outside of the outline with a clip path or a mask.
            self.next_id += 1;
            let id = format!("a{}", self.next_id);
            let rule = if v.fill_rule == FillRule::EvenOdd {
                "evenodd"
            } else {
                "nonzero"
            };
            if plan.align == nvp_core::StrokeAlign::Inside {
                let _ = write!(
                    self.defs,
                    "<clipPath id=\"{id}\"><path d=\"{}\" clip-rule=\"{rule}\"{tr}/></clipPath>",
                    path_d(v)
                );
                body = format!("<g clip-path=\"url(#{id})\">{body}</g>");
            } else {
                let _ = write!(
                    self.defs,
                    "<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" x=\"-100000\" y=\"-100000\" width=\"200000\" height=\"200000\"><rect x=\"-100000\" y=\"-100000\" width=\"200000\" height=\"200000\" fill=\"#fff\"/><path d=\"{}\" fill=\"#000\" fill-rule=\"{rule}\"{tr}/></mask>",
                    path_d(v)
                );
                body = format!("<g mask=\"url(#{id})\">{body}</g>");
            }
        }
        if !plan.arrows.is_empty() && markers.is_none() {
            let _ = write!(
                body,
                "<path d=\"{}\" fill=\"{paint}\"{opacity} fill-rule=\"nonzero\"{tr}/>",
                polygon_d(&plan.arrows)
            );
        }
        let _ = writeln!(
            self.out,
            "<g{attrs}>{title_el}<path d=\"{}\"{style}{tr}/>{body}</g>",
            path_d(v)
        );
    }

    /// `marker-start` / `marker-end` attributes (the `<marker>`s go into `<defs>`) that draw the
    /// arrowheads of `plan` exactly, or `None`. A marker sits on the end vertex of the line it
    /// is on, turned along the line's last (first) segment, so this needs: the stroke is a plain
    /// even line of a solid colour (no alignment, profile or brush), one open path, and straight
    /// end segments that `plan` only shortened (so the vertex is on the line the head points
    /// along). The marker is in stroke widths (`markerUnits="strokeWidth"`, the importer's form)
    /// with its reference point on the shortened end; the start marker is drawn mirrored with
    /// `orient="auto"` (SVG 1.1) instead of `auto-start-reverse`.
    fn arrow_markers(
        &mut self,
        paths: &[nvp_core::SubPath],
        s: &nvp_core::StrokeStyle,
        plan: &nvp_core::strokeopts::Plan,
    ) -> Option<String> {
        use nvp_core::strokeopts::{Body, arrow_head};
        let Paint::Solid(c) = s.paint else {
            return None;
        };
        let w = s.width;
        if plan.align != nvp_core::StrokeAlign::Centre
            || s.opts.profile.is_some()
            || s.brush.is_some()
            || !(w.is_finite() && w > 0.0)
            || paths.len() != 1
            || paths[0].closed
            || nvp_core::has_hidden_edges(paths)
        {
            return None;
        }
        let Body::Plain(cut) = &plan.body else {
            return None;
        };
        let (o, n) = (&paths[0].nodes, &cut.first()?.nodes);
        if cut.len() != 1 || o.len() < 2 || o.len() != n.len() {
            return None;
        }
        let straight =
            |a: &nvp_core::Node, b: &nvp_core::Node| a.h_out.is_none() && b.h_in.is_none();
        let len = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1);
        let last = o.len() - 1;
        let mut attrs = String::new();
        for (arrow, at_start) in [(s.opts.arrow_start, true), (s.opts.arrow_end, false)] {
            let Some(arrow) = arrow else { continue };
            // The end node, the node before it, as given and as shortened.
            let (oe, ob, ne, nb) = if at_start {
                (&o[0], &o[1], &n[0], &n[1])
            } else {
                (&o[last], &o[last - 1], &n[last], &n[last - 1])
            };
            let segment_ok = if at_start {
                straight(oe, ob) && straight(ne, nb)
            } else {
                straight(ob, oe) && straight(nb, ne)
            };
            let (e, b, e2, b2) = ((oe.x, oe.y), (ob.x, ob.y), (ne.x, ne.y), (nb.x, nb.y));
            let whole = len(e, b);
            if !segment_ok || whole <= 1e-3 || len(e2, b2) <= 1e-3 || len(b, b2) > 1e-3 {
                return None;
            }
            // The shortened end must lie on the same segment (it is moved along it only).
            let moved = len(e, e2);
            let dir = ((e.0 - b.0) / whole, (e.1 - b.1) / whole);
            let across = (e2.0 - e.0) * dir.1 - (e2.1 - e.1) * dir.0;
            if across.abs() > 1e-3 * whole.max(1.0) {
                return None;
            }
            let head = arrow_head(&arrow, w);
            // +x out of the line from the shortened end: the uncut end is `moved` further out.
            let sign = if at_start { -1.0 } else { 1.0 };
            let fx = |x: f32| sign * (x + moved) / w;
            let colour = format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
            let alpha = if c[3] < 255 {
                format!(" fill-opacity=\"{}\"", num(f32::from(c[3]) / 255.0))
            } else {
                String::new()
            };
            let content = if let Some(((cx, _), r)) = head.circle {
                format!(
                    "<circle cx=\"{}\" cy=\"0\" r=\"{}\" fill=\"{colour}\"{alpha}/>",
                    num(fx(cx)),
                    num(r / w)
                )
            } else {
                let mut d = String::new();
                for poly in &head.polygons {
                    for (i, (x, y)) in poly.iter().enumerate() {
                        let _ = write!(
                            d,
                            "{}{} {}",
                            if i == 0 { "M" } else { "L" },
                            num(fx(*x)),
                            num(sign * *y / w)
                        );
                    }
                    d.push('Z');
                }
                format!("<path d=\"{d}\" fill=\"{colour}\"{alpha}/>")
            };
            self.next_id += 1;
            let id = format!("m{}", self.next_id);
            let _ = write!(
                self.defs,
                "<marker id=\"{id}\" markerUnits=\"strokeWidth\" orient=\"auto\" \
                 overflow=\"visible\" refX=\"0\" refY=\"0\" markerWidth=\"1\" \
                 markerHeight=\"1\">{content}</marker>"
            );
            let which = if at_start { "start" } else { "end" };
            let _ = write!(attrs, " marker-{which}=\"url(#{id})\"");
        }
        Some(attrs)
    }

    /// A fill layer. Solid colours, linear and radial gradients are written as the native SVG
    /// things; the other gradients (reflected, diamond, angle, noise) and patterns have no
    /// SVG equivalent and are written as a picture of the fill (gradients sampled at up to
    /// 256 pixels on the long side and stretched, patterns at full size), with a note.
    fn fill_layer(&mut self, fill: &nvp_core::FillData, name: &str, attrs: &str, title: &str) {
        use nvp_core::fill::{gradient_handles, gradient_reach};
        use nvp_core::{FillData, GradientShape};
        let (cw, ch) = self.doc.canvas_size();
        let size = (cw as f32, ch as f32);
        let rgb = |c: [f32; 3]| {
            let e = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            format!("#{:02x}{:02x}{:02x}", e(c[0]), e(c[1]), e(c[2]))
        };
        match fill {
            FillData::Solid { color, alpha } => {
                let mut extra = String::new();
                if *alpha < 1.0 {
                    let _ = write!(extra, " fill-opacity=\"{}\"", num(*alpha));
                }
                let _ = writeln!(
                    self.out,
                    "<rect width=\"{cw}\" height=\"{ch}\" fill=\"{}\"{extra}{attrs}><title>{title}</title></rect>",
                    rgb(*color)
                );
            }
            FillData::Gradient {
                shape: shape @ (GradientShape::Linear | GradientShape::Radial),
                angle,
                scale,
                reverse,
                stops,
                ..
            } => {
                let Some([a, b]) = gradient_handles(fill, size) else {
                    return;
                };
                let mut list: Vec<GradientStop> = stops
                    .iter()
                    .map(|s| GradientStop {
                        pos: if *reverse { 1.0 - s.pos } else { s.pos },
                        color: [
                            (s.color[0] * 255.0).round() as u8,
                            (s.color[1] * 255.0).round() as u8,
                            (s.color[2] * 255.0).round() as u8,
                            (s.alpha * 255.0).round() as u8,
                        ],
                    })
                    .collect();
                list.sort_by(|p, q| p.pos.total_cmp(&q.pos));
                self.next_id += 1;
                let id = format!("g{}", self.next_id);
                if *shape == GradientShape::Linear {
                    let _ = write!(
                        self.defs,
                        "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{}</linearGradient>",
                        num(a.0),
                        num(a.1),
                        num(b.0),
                        num(b.1),
                        stop_list(&list)
                    );
                } else {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let r = gradient_reach(*shape, scale / 100.0, size, (cos, sin));
                    let _ = write!(
                        self.defs,
                        "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\">{}</radialGradient>",
                        num(a.0),
                        num(a.1),
                        num(r),
                        stop_list(&list)
                    );
                }
                let _ = writeln!(
                    self.out,
                    "<rect width=\"{cw}\" height=\"{ch}\" fill=\"url(#{id})\"{attrs}><title>{title}</title></rect>"
                );
            }
            other => {
                if !self.opts.embed_pictures {
                    self.notes.push(format!(
                        "The fill '{name}' was left out (pictures are not embedded)."
                    ));
                    return;
                }
                let sampled = matches!(other, FillData::Gradient { .. });
                let (w, h) = if sampled {
                    let k = (256.0 / cw.max(ch) as f32).min(1.0);
                    (
                        ((cw as f32 * k).round() as u32).max(1),
                        ((ch as f32 * k).round() as u32).max(1),
                    )
                } else if u64::from(cw) * u64::from(ch) <= 16_000_000 {
                    (cw, ch)
                } else {
                    self.notes.push(format!(
                        "The pattern fill '{name}' is too big and was left out."
                    ));
                    return;
                };
                let px = nvp_raster::fill_pixels(other, w, h);
                let mut rgba = Vec::with_capacity(px.len() * 4);
                for p in &px {
                    rgba.extend(nvp_color::linear_to_rgba8(*p));
                }
                let Some(buf) = image::RgbaImage::from_raw(w, h, rgba) else {
                    return;
                };
                let mut png = Cursor::new(Vec::new());
                if buf.write_to(&mut png, image::ImageFormat::Png).is_err() {
                    self.notes
                        .push(format!("Could not encode the fill '{name}'."));
                    return;
                }
                let what = match other {
                    FillData::Gradient { shape, .. } => format!("{} gradient", shape.label()),
                    _ => "pattern".to_string(),
                };
                self.notes.push(format!(
                    "The {what} of '{name}' has no SVG equivalent and was written as a picture{}.",
                    if sampled {
                        format!(" sampled at {w} x {h} pixels")
                    } else {
                        String::new()
                    }
                ));
                let _ = writeln!(
                    self.out,
                    "<image width=\"{cw}\" height=\"{ch}\" preserveAspectRatio=\"none\"{attrs} href=\"data:image/png;base64,{}\"><title>{title}</title></image>",
                    base64(png.get_ref())
                );
            }
        }
    }

    /// What `ids` write as on their own (a fresh writer: ids of definitions count from 1), to
    /// tell whether an instance still looks exactly like its master.
    fn scratch(&self, ids: &[LayerId]) -> String {
        let mut w = Writer {
            doc: self.doc,
            out: String::new(),
            defs: String::new(),
            notes: Vec::new(),
            next_id: 0,
            opts: self.opts,
            plain_look: false,
            clip_with: None,
            fonts: self.fonts,
            symbols: std::collections::HashMap::new(),
            css: None,
        };
        w.layers(ids);
        format!("{}\u{0}{}", w.defs, w.out)
    }

    /// The `<symbol>` element id for symbol `sym` when the instance with `children` writes
    /// exactly like the master (no overrides, nothing edited inside it); the symbol is written
    /// into `<defs>` the first time. `None` = write the instance as a plain group.
    fn symbol_ref(&mut self, sym: u32, children: &[LayerId]) -> Option<String> {
        let master = self.doc.symbol_master(sym)?;
        let master_children = self.doc.layer(master)?.children.clone();
        if !self.symbols.contains_key(&sym) {
            let key = self.scratch(&master_children);
            self.symbols.insert(sym, Some((String::new(), key)));
        }
        let (eid, key) = self.symbols.get(&sym)?.clone()?;
        if master_children.is_empty() || self.scratch(children) != key {
            return None;
        }
        if !eid.is_empty() {
            return Some(eid);
        }
        let start = self.out.len();
        self.layers(&master_children);
        let body = self.out.split_off(start);
        self.next_id += 1;
        let eid = format!("s{}", self.next_id);
        let name = self
            .doc
            .symbol(sym)
            .map(|s| escape(&s.name))
            .unwrap_or_default();
        let _ = write!(
            self.defs,
            "<symbol id=\"{eid}\" overflow=\"visible\"><title>{name}</title>\n{body}</symbol>"
        );
        self.symbols.insert(sym, Some((eid.clone(), key)));
        Some(eid)
    }

    /// Writes text layer `id` as `<text>`; false (with a note) when it must be a picture.
    fn text_layer(
        &mut self,
        id: LayerId,
        t: nvp_core::Transform,
        attrs: &str,
        title: &str,
    ) -> bool {
        let Some(stored) = self.doc.text(id) else {
            return false;
        };
        let name = self.doc.layer(id).map_or("", |l| l.name.as_str());
        if let Some(why) = text::cannot_write(self.doc, id) {
            self.notes.push(format!(
                "The text '{name}' was written as a picture because {why}."
            ));
            return false;
        }
        let Some(lib) = self.fonts else {
            self.notes.push(format!(
                "The text '{name}' was written as a picture (no fonts were at hand to lay it out)."
            ));
            return false;
        };
        let data = self.doc.rendered_text(id, stored);
        if data.path.is_some() {
            self.next_id += 1;
            let pid = format!("tp{}", self.next_id);
            if let Some(svg) = text::write_path_text(&data, t, attrs, title, &mut self.defs, &pid) {
                self.out.push_str(&svg);
                return true;
            }
            self.notes.push(format!(
                "The text '{name}' was written as a picture (its path could not be written)."
            ));
            return false;
        }
        let written = text::text_lines(lib, &data)
            .and_then(|lines| text::write_text(&data, t, &lines, attrs, title));
        match written {
            Some(svg) => {
                self.out.push_str(&svg);
                true
            }
            None => {
                self.notes.push(format!(
                    "The text '{name}' was written as a picture (its letters could not be matched \
                     to its lines)."
                ));
                false
            }
        }
    }

    fn picture(&mut self, id: LayerId, t: nvp_core::Transform, attrs: &str, title: &str) {
        let Some(img) = self.doc.pixels(id) else {
            return;
        };
        let Some((x0, y0, x1, y1)) = img.content_bounds() else {
            return;
        };
        if !self.opts.embed_pictures {
            self.notes.push(format!(
                "The picture '{title}' was left out (pictures are not embedded)."
            ));
            return;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in y0..y1 {
            for x in x0..x1 {
                rgba.extend_from_slice(&img.pixel(x, y));
            }
        }
        let Some(buf) = image::RgbaImage::from_raw(w, h, rgba) else {
            return;
        };
        let mut png = Cursor::new(Vec::new());
        if buf.write_to(&mut png, image::ImageFormat::Png).is_err() {
            self.notes
                .push(format!("Could not encode the picture of '{title}'."));
            return;
        }
        let placed = nvp_core::Transform::translate(x0 as f32, y0 as f32).then(t);
        let _ = writeln!(
            self.out,
            "<image width=\"{w}\" height=\"{h}\" transform=\"{}\"{attrs} href=\"data:image/png;base64,{}\"><title>{title}</title></image>",
            matrix(placed),
            base64(png.get_ref())
        );
    }
}

fn stop_list(stops: &[GradientStop]) -> String {
    let mut s = String::new();
    for st in stops {
        let _ = write!(
            s,
            "<stop offset=\"{}\" stop-color=\"#{:02x}{:02x}{:02x}\" stop-opacity=\"{}\"/>",
            num(st.pos),
            st.color[0],
            st.color[1],
            st.color[2],
            num(f32::from(st.color[3]) / 255.0)
        );
    }
    s
}

/// The document as SVG text, and notes about what could not be kept (masks, adjustments ...).
pub fn to_svg(doc: &Document) -> (String, Vec<String>) {
    to_svg_with(doc, &SvgOptions::default())
}

/// Like `to_svg` with the writer options. Text layers are written as pictures (there are no
/// fonts to lay them out with); use [`to_svg_fonts`] to write them as `<text>`.
pub fn to_svg_with(doc: &Document, opts: &SvgOptions) -> (String, Vec<String>) {
    to_svg_fonts(doc, opts, None)
}

/// Like `to_svg_with`; with `fonts`, plain text layers are written as `<text>` (one `<tspan>`
/// per line where the program's layout puts it), others as pictures with a note.
pub fn to_svg_fonts(
    doc: &Document,
    opts: &SvgOptions,
    fonts: Option<&nvp_text::FontLibrary>,
) -> (String, Vec<String>) {
    /// Puts the digit setting back whatever happens.
    struct Reset(usize);
    impl Drop for Reset {
        fn drop(&mut self) {
            DECIMALS.with(|d| d.set(self.0));
        }
    }
    let _reset = Reset(DECIMALS.with(std::cell::Cell::get));
    DECIMALS.with(|d| d.set(usize::from(opts.decimals.min(6))));
    // An animated export writes the document as it is at the start of the work area.
    let animate = opts.animate && !doc.anim().is_empty();
    let posed;
    let doc = if animate {
        posed = nvp_core::anim::document_at(doc, doc.anim().setup.work_start);
        &posed
    } else {
        doc
    };
    let (w, h) = doc.canvas_size();
    let mut wr = Writer {
        css: animate.then(|| anim::CssAnim::new(doc)),
        doc,
        out: String::new(),
        defs: String::new(),
        notes: Vec::new(),
        next_id: 0,
        opts,
        plain_look: false,
        clip_with: None,
        fonts,
        symbols: std::collections::HashMap::new(),
    };
    wr.layers(doc.roots());
    let mut svg = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n"
    );
    if let Some(c) = wr.css.take() {
        if !c.css.is_empty() {
            let _ = writeln!(svg, "<style>\n{}</style>", c.css);
        }
        wr.notes.extend(c.notes);
    } else if opts.animate {
        wr.notes
            .push("The document has no animation; a still SVG was written.".into());
    }
    if !wr.defs.is_empty() {
        let _ = writeln!(svg, "<defs>{}</defs>", wr.defs);
    }
    svg.push_str(&wr.out);
    svg.push_str("</svg>\n");
    wr.notes.sort();
    wr.notes.dedup();
    (svg, wr.notes)
}

/// Writes the document to `path` as SVG. The notes say what could not be kept.
pub fn write_svg(path: &Path, doc: &Document) -> Result<Vec<String>, IoError> {
    write_svg_with(path, doc, &SvgOptions::default())
}

/// Like `write_svg` with the writer options.
pub fn write_svg_with(
    path: &Path,
    doc: &Document,
    opts: &SvgOptions,
) -> Result<Vec<String>, IoError> {
    write_svg_fonts(path, doc, opts, None)
}

/// Like `write_svg_with`, laying text layers out with `fonts` (see [`to_svg_fonts`]). A path
/// ending in `.svgz` gets the same text gzip-compressed.
pub fn write_svg_fonts(
    path: &Path,
    doc: &Document,
    opts: &SvgOptions,
    fonts: Option<&nvp_text::FontLibrary>,
) -> Result<Vec<String>, IoError> {
    let (text, notes) = to_svg_fonts(doc, opts, fonts);
    // `.svgz` = the same text, gzip-compressed.
    let packed = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
    let bytes = if packed {
        crate::svg::gzip_bytes(text.as_bytes())
    } else {
        text.into_bytes()
    };
    nvp_core::atomicfile::write_bytes(path, &bytes)?;
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{AddVectorLayer, History, Node, SubPath, TiledImage, Transform};

    #[test]
    fn a_drawing_past_the_shape_cap_is_refused_with_the_cap_in_the_message() {
        assert!(TOO_MANY_SHAPES.contains(&MAX_SHAPES.to_string()));
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">"#);
        for i in 0..=MAX_SHAPES {
            let (x, y) = (i % 100 * 4, i / 100 * 4);
            svg.push_str(&format!(
                r#"<rect x="{x}" y="{y}" width="3" height="3" fill="red"/>"#
            ));
        }
        svg.push_str("</svg>");
        let e = import_shapes_from_bytes(svg.as_bytes())
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("more than 5000 shapes"), "{e}");
    }

    fn doc_with_shape() -> Document {
        let mut doc = Document::new(200, 100, 72.0);
        let mut history = History::new();
        let mut img = TiledImage::new(60, 40);
        img.fill_rect(0, 0, 60, 40, [255, 0, 0, 255]);
        let data = VectorData {
            extras: Vec::new(),
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(10.0, 10.0),
                    Node::corner(70.0, 10.0),
                    Node::smooth(70.0, 50.0, -10.0, 0.0),
                ],
                closed: true,
            }],
            fill: Some(Paint::Linear {
                from: (10.0, 10.0),
                to: (70.0, 50.0),
                stops: vec![
                    GradientStop {
                        pos: 0.0,
                        color: [255, 0, 0, 255],
                    },
                    GradientStop {
                        pos: 1.0,
                        color: [0, 0, 255, 128],
                    },
                ],
                spread: Default::default(),
            }),
            stroke: Some(StrokeStyle::solid([0, 0, 0, 255], 4.0)),
            fill_rule: FillRule::EvenOdd,
            origin: (8, 8),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        };
        history
            .execute(
                Box::new(AddVectorLayer::new(
                    "Tri <&>",
                    None,
                    data,
                    img,
                    Transform::translate(8.0, 8.0),
                )),
                &mut doc,
            )
            .expect("add");
        doc
    }

    #[test]
    fn export_then_import_gives_the_same_shape() {
        let doc = doc_with_shape();
        let (text, notes) = to_svg(&doc);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(text.contains("Tri &lt;&amp;&gt;"));
        let dir = std::env::temp_dir().join(format!("nvp-svgshapes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("t.svg");
        write_svg(&file, &doc).expect("write");
        let back = import_shapes(&file).expect("import");
        assert_eq!(back.size, (200, 100));
        assert_eq!(back.shapes().len(), 1);
        let back_shapes = back.shapes();
        assert_eq!(
            back_shapes[0].name, "Tri <&>",
            "the name survives the round trip"
        );
        let v = &back_shapes[0].data;
        assert_eq!(v.fill_rule, FillRule::EvenOdd);
        assert_eq!(v.paths[0].nodes.len(), 3);
        assert!(v.paths[0].closed);
        // Layer transform (8, 8) with origin (8, 8): shape space equals canvas space.
        assert!((v.paths[0].nodes[0].x - 10.0).abs() < 0.01);
        assert!((v.paths[0].nodes[1].x - 70.0).abs() < 0.01);
        assert!(v.paths[0].nodes[2].h_in.is_some());
        assert!(matches!(v.fill, Some(Paint::Linear { .. })));
        assert_eq!(v.stroke.as_ref().map(|s| s.width), Some(4.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_drawing_library_panic_in_one_part_leaves_that_part_out_not_the_file() {
        // `feTurbulence` with a huge base frequency overflows an integer inside resvg (a panic
        // wherever overflow checks are on, a silent wrap otherwise): the filtered circle is drawn
        // as a picture by resvg, which fails; the rectangles around it must survive.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
          <defs><filter id="t"><feTurbulence baseFrequency="3e9 3e9" numOctaves="4"/><feColorMatrix type="hueRotate" values="30"/></filter></defs>
          <rect width="100" height="100" fill="#eee"/>
          <circle cx="50" cy="50" r="30" fill="red" filter="url(#t)"/>
          <rect x="5" y="5" width="20" height="20" fill="blue"/></svg>"##;
        let found = import_shapes_from_bytes(svg.as_bytes()).expect("the file still imports");
        assert!(found.shapes().len() >= 2, "{:?}", found.stats());
        assert!(
            found
                .notes
                .iter()
                .any(|n| n.contains("circle") || n.contains("filter")),
            "{:?}",
            found.notes
        );
    }

    #[test]
    fn layers_are_named_from_title_then_inkscape_label_then_id() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="100" height="100">
          <g inkscape:label="Logos" id="layer1">
            <path id="p1" d="M0 0h10v10z" fill="red"><title>Red   flag</title></path>
            <path id="p2" inkscape:label="Blue&#10;flag" d="M20 0h10v10z" fill="blue"/>
            <path id="p3" d="M40 0h10v10z" fill="green"/>
            <path d="M60 0h10v10z" fill="black"/>
            <path d="M80 0h10v10z" fill="gray"><title>x&#9;&#10;y</title></path>
          </g></svg>"##;
        let found = import_shapes_from_bytes(svg.as_bytes()).expect("import");
        let names: Vec<&str> = found.shapes().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["Red flag", "Blue flag", "p3", "Path 4", "x y"],
            "{names:?}"
        );
        let SvgItem::Group(g) = &found.items[0] else {
            panic!("a group")
        };
        assert_eq!(g.name, "Logos");
        // A very long title is cut.
        let long = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"><title>{}</title></rect></svg>"#,
            "n".repeat(900)
        );
        let f = import_shapes_from_bytes(long.as_bytes()).expect("import");
        assert_eq!(f.shapes()[0].name.chars().count(), 80);
    }

    #[test]
    fn stretched_gradients_and_copies_of_shapes_survive_import_and_export() {
        let dir = std::env::temp_dir().join(format!("nvp-svgshapes-warp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("w.svg");
        std::fs::write(
            &file,
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="300" height="100">
              <defs>
                <radialGradient id="g" gradientUnits="userSpaceOnUse" cx="10" cy="10" fx="14" fy="8" r="20"
                    gradientTransform="matrix(2 0.5 -0.25 1.5 5 6)">
                  <stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/>
                </radialGradient>
                <radialGradient id="plain" gradientUnits="userSpaceOnUse" cx="10" cy="10" r="20">
                  <stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/>
                </radialGradient>
                <path id="p" d="M0 0 L10 0 L10 10 Z" transform="translate(5 5)"/>
              </defs>
              <rect width="50" height="50" fill="url(#g)"/>
              <rect width="50" height="50" fill="url(#plain)"/>
              <use xlink:href="#p" transform="translate(100 0)"/>
              <use xlink:href="#p" transform="translate(200 40)"/>
            </svg>"##,
        )
        .expect("write");
        let found = import_shapes(&file).expect("import");
        let fs = found.shapes();
        assert_eq!(fs.len(), 4);
        // A stretched gradient with a focus keeps its matrix and focus; a plain one stays a circle.
        let Some(Paint::Radial { warp, .. }) = &fs[0].data.fill else {
            panic!("radial");
        };
        let w = warp.expect("warp");
        assert_eq!(w.focus, (14.0, 8.0));
        assert!((w.matrix[0] - 2.0).abs() < 1e-5 && (w.matrix[4] - 5.0).abs() < 1e-5);
        let Some(Paint::Radial { warp, .. }) = &fs[1].data.fill else {
            panic!("radial");
        };
        assert!(warp.is_none());
        // Copies: the shape's own transform comes first, then the copy's.
        let first = |i: usize| {
            let n = &fs[i].data.paths[0].nodes[0];
            (n.x, n.y)
        };
        assert_eq!(first(2), (105.0, 5.0));
        assert_eq!(first(3), (205.0, 45.0));

        // Written out and read back, the gradient is the same.
        let mut doc = Document::new(300, 100, 72.0);
        let mut history = History::new();
        history
            .execute(
                Box::new(AddVectorLayer::new(
                    "g",
                    None,
                    fs[0].data.clone(),
                    TiledImage::new(1, 1),
                    Transform::IDENTITY,
                )),
                &mut doc,
            )
            .expect("add");
        write_svg(&file, &doc).expect("write");
        let back = import_shapes(&file).expect("import again");
        let Some(Paint::Radial { warp, .. }) = &back.shapes()[0].data.fill.clone() else {
            panic!("radial");
        };
        let b = warp.expect("warp kept");
        for (x, y) in b.matrix.iter().zip(w.matrix) {
            assert!((x - y).abs() < 1e-3, "{:?} vs {:?}", b.matrix, w.matrix);
        }
        assert_eq!(b.focus, w.focus);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fill_layers_are_native_where_svg_can_and_a_sampled_picture_otherwise() {
        use nvp_core::{FillData, GradientShape};
        let mut doc = Document::new(200, 100, 72.0);
        doc.add_fill_layer(None, "Flat", FillData::solid([1.0, 0.0, 0.0]))
            .expect("solid");
        let mut linear = FillData::gradient([0.0; 3], [1.0; 3]);
        if let FillData::Gradient { angle, .. } = &mut linear {
            *angle = 0.0;
        }
        doc.add_fill_layer(None, "Lin", linear.clone())
            .expect("linear");
        let mut radial = linear.clone();
        if let FillData::Gradient { shape, .. } = &mut radial {
            *shape = GradientShape::Radial;
        }
        doc.add_fill_layer(None, "Rad", radial).expect("radial");
        let (text, notes) = to_svg(&doc);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(text.matches("<rect").count(), 3, "{text}");
        assert!(text.contains("<linearGradient") && text.contains("<radialGradient"));
        assert!(!text.contains("<image"));
        // The linear gradient runs across the page: x1 = 0 .. x2 = 200 at mid height.
        assert!(
            text.contains("x1=\"0\"") && text.contains("x2=\"200\""),
            "{text}"
        );

        for shape in [
            GradientShape::Angle,
            GradientShape::Noise,
            GradientShape::Diamond,
        ] {
            let mut d = Document::new(300, 200, 72.0);
            let mut g = linear.clone();
            if let FillData::Gradient { shape: s, .. } = &mut g {
                *s = shape;
            }
            d.add_fill_layer(None, "Fancy", g).expect("fill");
            let (text, notes) = to_svg(&d);
            assert!(text.contains("<image"), "{shape:?}");
            assert!(
                notes
                    .iter()
                    .any(|n| n.contains(shape.label()) && n.contains("picture")),
                "{notes:?}"
            );
        }
        // Without pictures the fancy ones are left out, with a note.
        let mut d = Document::new(50, 50, 72.0);
        let mut g = linear;
        if let FillData::Gradient { shape, .. } = &mut g {
            *shape = GradientShape::Angle;
        }
        d.add_fill_layer(None, "Fancy", g).expect("fill");
        let (text, notes) = to_svg_with(
            &d,
            &SvgOptions {
                embed_pictures: false,
                ..SvgOptions::default()
            },
        );
        assert!(!text.contains("<image") && notes.iter().any(|n| n.contains("left out")));
    }

    #[test]
    fn pictures_are_embedded_and_pictures_in_a_file_fall_back_to_a_picture_import() {
        let mut doc = Document::new(50, 50, 72.0);
        let id = doc.add_layer(None, "px", LayerKind::Pixel).expect("layer");
        if let Some(img) = doc.pixels_mut(id) {
            img.fill_rect(5, 5, 10, 10, [0, 255, 0, 255]);
        }
        let (text, _) = to_svg(&doc);
        assert!(text.contains("data:image/png;base64,"));
        let dir = std::env::temp_dir().join(format!("nvp-svgshapes2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("p.svg");
        write_svg(&file, &doc).expect("write");
        assert!(
            import_shapes(&file).is_err(),
            "a drawing with pictures stays a picture"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn export_options_choose_pictures_digits_and_hidden_layers() {
        let mut doc = doc_with_shape();
        let px = doc.add_layer(None, "px", LayerKind::Pixel).expect("layer");
        if let Some(img) = doc.pixels_mut(px) {
            img.fill_rect(5, 5, 10, 10, [0, 255, 0, 255]);
        }
        let (plain, _) = to_svg(&doc);
        assert!(plain.contains("data:image/png;base64,"));

        let (without, notes) = to_svg_with(
            &doc,
            &SvgOptions {
                embed_pictures: false,
                ..SvgOptions::default()
            },
        );
        assert!(!without.contains("<image"));
        assert!(notes.iter().any(|n| n.contains("left out")), "{notes:?}");

        // Fewer digits: the gradient end (70, 50) and the corner (8.123456) are rounded.
        let (short, _) = to_svg_with(
            &doc,
            &SvgOptions {
                decimals: 0,
                ..SvgOptions::default()
            },
        );
        assert!(short.len() < plain.len());
        assert!(!short.contains("0.5"), "no fractions with 0 digits");
        let (long, _) = to_svg_with(
            &doc,
            &SvgOptions {
                decimals: 6,
                ..SvgOptions::default()
            },
        );
        assert!(long.len() >= plain.len());
        // The digit setting is back to normal afterwards.
        assert_eq!(num(1.23456), "1.235");

        // Hidden layers only come out when asked for, and are marked.
        if let Some(l) = doc.layer_mut(px) {
            l.visible = false;
        }
        let (hidden_off, _) = to_svg(&doc);
        assert!(!hidden_off.contains("<image"));
        let (hidden_on, _) = to_svg_with(
            &doc,
            &SvgOptions {
                include_hidden: true,
                ..SvgOptions::default()
            },
        );
        assert!(hidden_on.contains("<image") && hidden_on.contains("display=\"none\""));
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
    }

    #[test]
    fn hostile_files_are_refused() {
        let dir = std::env::temp_dir().join(format!("nvp-svgshapes3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("e.svg");
        std::fs::write(
            &file,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>",
        )
        .expect("w");
        assert!(import_shapes(&file).is_err(), "no shapes");
        std::fs::write(&file, "not svg").expect("w");
        assert!(import_shapes(&file).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn arrowheads_alignment_and_width_profiles_are_written_without_losing_the_look() {
        use nvp_core::{Arrow, ArrowShape, ProfilePreset, StrokeAlign, StrokeOpts, WidthProfile};
        let svg_of = |opts: StrokeOpts, closed: bool| {
            let nodes = if closed {
                vec![
                    Node::corner(20.0, 20.0),
                    Node::corner(80.0, 20.0),
                    Node::corner(80.0, 80.0),
                ]
            } else {
                vec![Node::corner(20.0, 50.0), Node::corner(180.0, 50.0)]
            };
            let data = VectorData {
                extras: Vec::new(),
                paths: vec![SubPath { nodes, closed }],
                fill: closed.then_some(Paint::Solid([0, 200, 0, 255])),
                stroke: Some(nvp_core::StrokeStyle {
                    opts,
                    ..nvp_core::StrokeStyle::solid([200, 30, 30, 255], 8.0)
                }),
                fill_rule: FillRule::NonZero,
                origin: (0, 0),
                global_fill: None,
                global_stroke: None,
                overprint: false,
                repeater: None,
            };
            let mut doc = Document::new(200, 100, 72.0);
            let mut history = History::new();
            let mut img = TiledImage::new(10, 10);
            img.fill_rect(0, 0, 10, 10, [1, 1, 1, 255]);
            history
                .execute(
                    Box::new(AddVectorLayer::new(
                        "S",
                        None,
                        data,
                        img,
                        Transform::IDENTITY,
                    )),
                    &mut doc,
                )
                .expect("add");
            let (text, notes) = to_svg(&doc);
            assert!(notes.is_empty(), "{notes:?}");
            text
        };
        // Arrowheads: the line keeps its stroke attributes (shortened) and the heads are filled.
        let arrows = svg_of(
            StrokeOpts {
                arrow_end: Some(Arrow::new(ArrowShape::Triangle)),
                ..StrokeOpts::default()
            },
            false,
        );
        assert!(arrows.contains("stroke-width=\"8\"") && arrows.contains("fill=\"#c81e1e\""));
        let line = arrows
            .split("<path")
            .find(|p| p.contains("stroke-width"))
            .unwrap_or("");
        assert!(
            !line.contains("180 50"),
            "the line stops short of the tip: {line}"
        );
        // Inside: doubled width, clipped to the outline.
        let inside = svg_of(
            StrokeOpts {
                align: StrokeAlign::Inside,
                ..StrokeOpts::default()
            },
            true,
        );
        assert!(inside.contains("<clipPath") && inside.contains("stroke-width=\"16\""));
        let outside = svg_of(
            StrokeOpts {
                align: StrokeAlign::Outside,
                ..StrokeOpts::default()
            },
            true,
        );
        assert!(outside.contains("<mask") && outside.contains("stroke-width=\"16\""));
        // A profile is a set of filled polygons, not a line of even width.
        let profile = svg_of(
            StrokeOpts {
                profile: Some(WidthProfile::preset(ProfilePreset::TaperBoth)),
                ..StrokeOpts::default()
            },
            false,
        );
        assert!(!profile.contains("stroke=") && profile.contains("fill-rule=\"nonzero\""));
    }

    #[test]
    fn brush_strokes_are_written_as_filled_shapes_and_come_back_as_such() {
        use nvp_core::{PathBrush, StampShape};
        let make = |brush: PathBrush| VectorData {
            extras: Vec::new(),
            paths: vec![SubPath {
                nodes: vec![Node::corner(20.0, 50.0), Node::corner(180.0, 50.0)],
                closed: false,
            }],
            fill: None,
            stroke: Some(nvp_core::StrokeStyle {
                brush: Some(brush),
                ..nvp_core::StrokeStyle::solid([200, 30, 30, 255], 16.0)
            }),
            fill_rule: FillRule::NonZero,
            origin: (0, 0),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        };
        for brush in [PathBrush::tapered(), PathBrush::stamp(StampShape::Star)] {
            let mut doc = Document::new(200, 100, 72.0);
            let mut history = History::new();
            let mut img = TiledImage::new(10, 10);
            img.fill_rect(0, 0, 10, 10, [1, 1, 1, 255]);
            history
                .execute(
                    Box::new(AddVectorLayer::new(
                        "Brush",
                        None,
                        make(brush),
                        img,
                        Transform::IDENTITY,
                    )),
                    &mut doc,
                )
                .expect("add");
            let (text, notes) = to_svg(&doc);
            assert!(notes.is_empty(), "{notes:?}");
            assert!(
                !text.contains("stroke="),
                "no stroke attributes: it is not a line of even width"
            );
            assert!(text.contains("<g") && text.matches("<path").count() == 2);
            assert!(
                text.contains("fill=\"#c81e1e\""),
                "the brush is filled with the stroke colour"
            );
            // It reads back as filled shapes, with area where the brush is.
            let dir = std::env::temp_dir().join(format!("nvp-svgbrush-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("dir");
            let file = dir.join("b.svg");
            write_svg(&file, &doc).expect("write");
            let back = import_shapes(&file).expect("import");
            assert!(!back.shapes().is_empty());
            assert!(back.shapes().iter().all(|s| s.data.fill.is_some()));
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    fn shape_doc(data: VectorData) -> Document {
        let mut doc = Document::new(200, 100, 72.0);
        let mut history = History::new();
        let mut img = TiledImage::new(10, 10);
        img.fill_rect(0, 0, 10, 10, [1, 1, 1, 255]);
        history
            .execute(
                Box::new(AddVectorLayer::new(
                    "Shape",
                    None,
                    data,
                    img,
                    Transform::IDENTITY,
                )),
                &mut doc,
            )
            .expect("add");
        doc
    }

    fn rect_data() -> VectorData {
        VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(20.0, 20.0),
                    Node::corner(120.0, 20.0),
                    Node::corner(120.0, 80.0),
                    Node::corner(20.0, 80.0),
                ],
                closed: true,
            }],
            fill: Some(Paint::Solid([200, 30, 30, 255])),
            stroke: None,
            ..VectorData::default()
        }
    }

    #[test]
    fn a_pattern_fill_is_a_pattern_element_with_an_embedded_picture_and_resvg_draws_it() {
        let mut data = rect_data();
        let pp = nvp_core::PatternPaint::builtin(0, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 20.0);
        data.fill = Some(Paint::Pattern(pp));
        let (text, notes) = to_svg(&shape_doc(data));
        assert!(notes.is_empty(), "{notes:?}");
        assert!(text.contains("<pattern"), "{text}");
        assert!(text.contains("href=\"data:image/png;base64,"), "{text}");
        assert!(text.contains("fill=\"url(#p"), "{text}");
        // An independent renderer (resvg) draws red and blue stripes where the shape is.
        let dir = std::env::temp_dir().join(format!("pat-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("p.svg");
        std::fs::write(&file, &text).unwrap();
        let img = crate::svg::rasterize(&file, None).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let at = |x: usize, y: usize| &img.data[(y * img.width as usize + x) * 4..][..4];
        let row: Vec<[u8; 4]> = (30..60).map(|x| at(x, 50).try_into().unwrap()).collect();
        assert!(
            row.iter().any(|p| p[0] > 200 && p[2] < 60 && p[3] == 255),
            "{row:?}"
        );
        assert!(
            row.iter().any(|p| p[2] > 200 && p[0] < 60 && p[3] == 255),
            "{row:?}"
        );
        assert_eq!(at(5, 5)[3], 0);
    }

    #[test]
    fn extra_fills_and_strokes_are_layered_paths_in_one_group_in_order() {
        let mut data = rect_data();
        data.extras = vec![
            nvp_core::Extra::fill(Paint::Solid([0, 0, 255, 255])),
            nvp_core::Extra::stroke(nvp_core::StrokeStyle::solid([0, 255, 0, 255], 5.0)),
            {
                let mut e = nvp_core::Extra::fill(Paint::Solid([9, 9, 9, 255]));
                e.visible = false;
                e
            },
        ];
        data.extras[0].opacity = 0.5;
        let (text, notes) = to_svg(&shape_doc(data));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(text.matches("<path").count(), 3, "{text}");
        let own = text.find("fill=\"#c81e1e\"").expect("own fill");
        let blue = text.find("fill=\"#0000ff\"").expect("extra fill");
        let green = text.find("stroke=\"#00ff00\"").expect("extra stroke");
        assert!(own < blue && blue < green, "order: {text}");
        assert!(text.contains("fill-opacity=\"0.50"), "{text}");
        assert!(!text.contains("#090909"), "a hidden entry is not written");
    }

    #[test]
    fn a_hidden_edge_is_written_as_the_closed_fill_and_an_open_stroke_path() {
        let mut data = rect_data();
        data.stroke = Some(nvp_core::StrokeStyle::solid([0, 0, 0, 255], 6.0));
        data.paths[0].set_edge_hidden(0, true);
        let (text, notes) = to_svg(&shape_doc(data.clone()));
        assert!(notes.is_empty(), "{notes:?}");
        // The fill: the whole closed outline, without a stroke.
        assert!(
            text.contains("<path d=\"M20 20L120 20L120 80L20 80L20 20Z\" fill=\"#c81e1e\""),
            "{text}"
        );
        // The line: one open run from the end of the hidden edge round to its start.
        assert!(
            text.contains(
                "<path d=\"M120 20L120 80L20 80L20 20\" fill=\"none\" stroke=\"#000000\""
            ),
            "{text}"
        );
        // Nothing hidden: one path as before.
        data.paths[0].set_edge_hidden(0, false);
        let (plain, _) = to_svg(&shape_doc(data));
        assert_eq!(plain.matches("<path").count(), 1, "{plain}");
    }

    #[test]
    fn arrowheads_of_a_line_with_a_hidden_edge_are_filled_shapes_not_markers() {
        let mut data = rect_data();
        data.fill = None;
        data.paths[0].closed = false;
        data.paths[0].set_edge_hidden(1, true);
        let mut s = nvp_core::StrokeStyle::solid([0, 0, 0, 255], 4.0);
        s.opts.arrow_end = Some(nvp_core::strokeopts::Arrow::new(
            nvp_core::strokeopts::ArrowShape::Triangle,
        ));
        data.stroke = Some(s);
        let (text, notes) = to_svg(&shape_doc(data));
        assert!(!text.contains("<marker"), "{text}");
        assert!(
            notes.iter().any(|n| n.contains("filled shapes")),
            "{notes:?}"
        );
        // Two runs (M twice) in the line path.
        let line = text
            .split("<path")
            .find(|p| p.contains("fill=\"none\"") && p.contains("stroke="))
            .expect("a line path");
        assert_eq!(line.matches('M').count(), 2, "{line}");
    }

    #[test]
    fn aligned_strokes_are_emulated_with_a_clip_path_or_a_mask() {
        for (align, tag) in [
            (nvp_core::StrokeAlign::Inside, "<clipPath"),
            (nvp_core::StrokeAlign::Outside, "<mask"),
        ] {
            let mut data = rect_data();
            let mut s = nvp_core::StrokeStyle::solid([0, 0, 0, 255], 10.0);
            s.opts.align = align;
            data.stroke = Some(s);
            let (text, _) = to_svg(&shape_doc(data));
            assert!(text.contains(tag), "{align:?}: {text}");
            // The line is written twice as wide, then cut to one side of the outline.
            assert!(text.contains("stroke-width=\"20\""), "{text}");
        }
    }

    // ---- live filters and layer effects in SVG ----

    /// A red 100 x 60 rectangle at (50, 40) on a 200 x 140 canvas.
    pub(super) fn red_doc() -> (Document, LayerId) {
        let mut doc = Document::new(200, 140, 72.0);
        let mut history = History::new();
        let mut img = TiledImage::new(100, 60);
        img.fill_rect(0, 0, 100, 60, [220, 30, 30, 255]);
        let data = VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(50.0, 40.0),
                    Node::corner(150.0, 40.0),
                    Node::corner(150.0, 100.0),
                    Node::corner(50.0, 100.0),
                ],
                closed: true,
            }],
            fill: Some(Paint::Solid([220, 30, 30, 255])),
            stroke: None,
            origin: (50, 40),
            ..VectorData::default()
        };
        history
            .execute(
                Box::new(AddVectorLayer::new(
                    "Box",
                    None,
                    data,
                    img,
                    Transform::translate(50.0, 40.0),
                )),
                &mut doc,
            )
            .expect("add");
        let id = doc.roots()[0];
        (doc, id)
    }

    /// Mean and largest difference per channel (0..255) between the CPU composite and resvg
    /// drawing the exported SVG, both laid over white as displayed.
    pub(super) fn svg_vs_composite(doc: &Document, svg: &str) -> (f32, f32) {
        let dir = std::env::temp_dir().join(format!(
            "svg-fx-{}-{}",
            std::process::id(),
            svg.len() + svg.bytes().map(usize::from).sum::<usize>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("f.svg");
        std::fs::write(&file, svg).unwrap();
        let img = crate::svg::rasterize(&file, None).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let cpu = nvp_raster::composite_document(doc);
        let (w, h) = doc.canvas_size();
        assert_eq!((img.width, img.height), (w, h));
        // `NVP_SVG_DUMP=<folder>` keeps both pictures and the SVG for looking at.
        if let Some(out) = std::env::var_os("NVP_SVG_DUMP") {
            let out = std::path::Path::new(&out);
            let tag = svg.len();
            let mut mine = Vec::new();
            for p in &cpu {
                for c in 0..3 {
                    let v = nvp_color::linear_to_srgb(p[c].clamp(0.0, 1.0)) * 255.0;
                    mine.push((v * p[3] + 255.0 * (1.0 - p[3])).round() as u8);
                }
                mine.push(255);
            }
            for (what, data) in [("mine", mine), ("resvg", img.data.clone())] {
                if let Some(buf) = image::RgbaImage::from_raw(w, h, data) {
                    let _ = buf.save(out.join(format!("{tag}-{what}.png")));
                }
            }
            let _ = std::fs::write(out.join(format!("{tag}.svg")), svg);
        }
        let (mut sum, mut max) = (0.0f32, 0.0f32);
        for (i, px) in cpu.iter().enumerate() {
            let a = px[3];
            let mut mine = [0.0f32; 3];
            for c in 0..3 {
                let v = nvp_color::linear_to_srgb(px[c].clamp(0.0, 1.0)) * 255.0;
                mine[c] = v * a + 255.0 * (1.0 - a);
            }
            let q = &img.data[i * 4..i * 4 + 4];
            let qa = f32::from(q[3]) / 255.0;
            for c in 0..3 {
                let theirs = f32::from(q[c]) * qa + 255.0 * (1.0 - qa);
                let d = (mine[c] - theirs).abs();
                sum += d;
                max = max.max(d);
            }
        }
        (sum / (cpu.len() * 3) as f32, max)
    }

    #[test]
    fn symbol_instances_are_written_as_use_of_one_symbol_and_draw_the_same() {
        use nvp_core::{Command, MakeSymbol, PlaceInstance};
        let (mut doc, id) = red_doc();
        let mut make = MakeSymbol::new(vec![id], "Logo");
        make.apply(&mut doc).unwrap();
        let (sid, first) = make.result().unwrap();
        let mut place = PlaceInstance::new(
            sid,
            Transform::scale_about(0.5, 0.5, (0.0, 0.0)).then(Transform::translate(20.0, 10.0)),
        );
        place.apply(&mut doc).unwrap();
        let second = place.instance().unwrap();
        doc.layer_mut(second).unwrap().opacity = 0.5;
        // A third instance whose shape was changed inside it no longer looks like the master.
        let mut place = PlaceInstance::new(sid, Transform::translate(-40.0, 30.0));
        place.apply(&mut doc).unwrap();
        let third = place.instance().unwrap();
        let inner = doc.layer(third).unwrap().children[0];
        doc.layer_mut(inner).unwrap().opacity = 0.3;
        let (svg, notes) = to_svg(&doc);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(svg.matches("<symbol").count(), 1, "{svg}");
        assert_eq!(svg.matches("<use href=\"#s").count(), 2, "{svg}");
        assert_eq!(
            svg.matches("<path").count(),
            2,
            "one path in the symbol, one in the changed instance: {svg}"
        );
        assert!(
            svg.contains("opacity=\"0.5\""),
            "the instance keeps its look"
        );
        assert!(doc.instance_symbol(first).is_some());
        let (mean, max) = svg_vs_composite(&doc, &svg);
        assert!(mean < 0.3 && max < 8.0, "mean {mean}, max {max}");
        // Reading it back expands the copies again: three boxes.
        let back = import_shapes_from_bytes(svg.as_bytes()).unwrap();
        assert_eq!(back.shapes().len(), 3, "{:?}", back.notes);
    }

    #[test]
    fn triangle_markers_become_arrowheads_and_others_stay_shapes() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120">
          <defs>
            <marker id="tri" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker>
            <marker id="dot" viewBox="0 0 10 10" refX="5" refY="5" orient="auto"><ellipse cx="5" cy="5" rx="5" ry="3"/></marker>
          </defs>
          <path d="M30 40 L270 40" stroke="#203080" stroke-width="6" marker-start="url(#tri)" marker-end="url(#tri)"/>
          <path d="M30 90 L270 90" stroke="#802030" stroke-width="4" marker-end="url(#dot)"/>
        </svg>"##;
        let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
        let shapes = found.shapes();
        assert_eq!(shapes.len(), 3, "two lines and the dot: {:?}", found.notes);
        let opts = &shapes[0].data.stroke.as_ref().unwrap().opts;
        let end = opts.arrow_end.expect("end arrow");
        assert_eq!(end.shape, nvp_core::ArrowShape::Triangle);
        assert!((end.scale - 1.0).abs() < 1e-4, "{end:?}");
        assert!(opts.arrow_start.is_some());
        let other = &shapes[1].data.stroke.as_ref().unwrap().opts;
        assert!(other.arrow_end.is_none());
        assert!(
            found.notes.iter().any(|n| n.contains("Markers")),
            "{:?}",
            found.notes
        );
        // A marker in another colour than the line stays a shape too.
        let red = svg.replace("context-stroke", "#ff0000").replace(
            r##"<path d="M30 90 L270 90" stroke="#802030" stroke-width="4" marker-end="url(#dot)"/>"##,
            "",
        );
        let found = import_shapes_from_bytes(red.as_bytes()).unwrap();
        assert_eq!(
            found.shapes().len(),
            3,
            "line and two heads: {:?}",
            found.notes
        );
        assert!(
            found.shapes()[0]
                .data
                .stroke
                .as_ref()
                .unwrap()
                .opts
                .arrow_end
                .is_none()
        );
    }

    #[test]
    fn an_svgz_export_is_the_same_drawing_gzip_compressed() {
        let (doc, _) = red_doc();
        let dir = std::env::temp_dir().join(format!("nvp-svgz-out-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let packed = dir.join("drawing.SVGZ");
        let plain = dir.join("drawing.svg");
        write_svg(&packed, &doc).unwrap();
        write_svg(&plain, &doc).unwrap();
        let bytes = std::fs::read(&packed).unwrap();
        assert_eq!(&bytes[..2], &[0x1f, 0x8b], "gzip magic");
        assert_eq!(
            crate::svg::gunzip(&bytes).unwrap(),
            std::fs::read(&plain).unwrap()
        );
        assert!(!dir.join(".part-drawing.svgz").exists());
        let back = import_shapes(&packed).unwrap();
        assert_eq!(
            back.shapes().len(),
            import_shapes(&plain).unwrap().shapes().len()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dot_square_diamond_and_open_markers_become_arrowheads_of_their_shape() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200">
          <defs>
            <marker id="dot" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="3" markerHeight="3"><circle cx="5" cy="5" r="5" fill="context-stroke"/></marker>
            <marker id="box" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="3" markerHeight="3" orient="auto"><rect width="10" height="10" fill="#208030"/></marker>
            <marker id="dia" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="4" markerHeight="4" orient="auto"><polygon points="0,5 5,0 10,5 5,10" fill="context-stroke"/></marker>
            <marker id="vee" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><polyline points="1,1 9,5 1,9" fill="none" stroke="context-stroke" stroke-width="2"/></marker>
          </defs>
          <path d="M30 30 L270 30" stroke="#203080" stroke-width="6" marker-start="url(#dot)" marker-end="url(#dot)"/>
          <path d="M30 80 L270 80" stroke="#208030" stroke-width="6" marker-end="url(#box)"/>
          <line x1="30" y1="130" x2="270" y2="150" stroke="#802030" stroke-width="5" marker-end="url(#dia)" marker-mid="url(#dia)"/>
          <path d="M30 180 L270 180" stroke="#000" stroke-width="4" marker-start="url(#vee)" marker-end="url(#vee)"/>
        </svg>"##;
        let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
        let shapes = found.shapes();
        assert_eq!(
            shapes.len(),
            4,
            "four lines, no extra shapes: {:?}",
            found.notes
        );
        assert!(found.notes.is_empty(), "{:?}", found.notes);
        let opts = |i: usize| shapes[i].data.stroke.as_ref().unwrap().opts.clone();
        use nvp_core::{ArrowPlace as P, ArrowShape as S};
        let ends: Vec<_> = (0..4)
            .map(|i| {
                let o = opts(i);
                (
                    o.arrow_start.map(|a| (a.shape, a.place)),
                    o.arrow_end.map(|a| (a.shape, a.place)),
                )
            })
            .collect();
        assert_eq!(
            ends,
            vec![
                (Some((S::Circle, P::Centre)), Some((S::Circle, P::Centre))),
                (None, Some((S::Square, P::Tip))),
                (None, Some((S::Diamond, P::Centre))),
                (Some((S::Open, P::Tip)), Some((S::Open, P::Tip))),
            ]
        );
        assert!((opts(0).arrow_end.unwrap().scale - 0.75).abs() < 1e-4);
    }

    #[test]
    fn layer_effects_are_svg_filters_that_resvg_draws_like_the_compositor() {
        use nvp_core::{Filter, LayerEffects, OuterGlow};
        let cases: Vec<(&str, LayerEffects)> = vec![
            (
                "outer glow",
                LayerEffects {
                    outer_glow: Some(OuterGlow {
                        color: [1.0, 0.9, 0.2],
                        opacity: 0.8,
                        size: 8.0,
                        spread: 0.3,
                    }),
                    ..LayerEffects::default()
                },
            ),
            (
                "drop shadow",
                LayerEffects {
                    drop_shadow: Some(Filter::DropShadow {
                        color: [0.0, 0.0, 0.2],
                        opacity: 0.7,
                        size: 5.0,
                        spread: 0.0,
                        dx: 10.0,
                        dy: 8.0,
                    }),
                    ..LayerEffects::default()
                },
            ),
            (
                "colour overlay",
                LayerEffects {
                    color_overlay: Some(Filter::ColorOverlay {
                        color: [0.1, 0.4, 0.9],
                        opacity: 0.6,
                    }),
                    ..LayerEffects::default()
                },
            ),
            (
                "inner shadow",
                LayerEffects {
                    inner_shadow: Some(Filter::InnerShade {
                        color: [0.0, 0.0, 0.0],
                        opacity: 0.7,
                        size: 6.0,
                        choke: 0.0,
                        dx: 4.0,
                        dy: 4.0,
                    }),
                    ..LayerEffects::default()
                },
            ),
        ];
        for space in [nvp_core::BlendSpace::Linear, nvp_core::BlendSpace::Srgb] {
            for (name, fx) in cases.clone() {
                let (mut doc, id) = red_doc();
                set_blend_space(&mut doc, space);
                doc.set_effects(id, Some(fx)).unwrap();
                let (svg, notes) = to_svg(&doc);
                assert!(notes.is_empty(), "{name}: {notes:?}");
                assert!(svg.contains("<filter"), "{name}: {svg}");
                let wanted = if space.is_encoded() {
                    "sRGB"
                } else {
                    "linearRGB"
                };
                assert!(
                    svg.contains(&format!("color-interpolation-filters=\"{wanted}\"")),
                    "{name} ({space:?}): {svg}"
                );
                let (mean, max) = svg_vs_composite(&doc, &svg);
                assert!(
                    mean < 2.5 && max < 60.0,
                    "{name} ({space:?}): mean {mean} max {max}\n{svg}"
                );
            }
        }
    }

    fn set_blend_space(doc: &mut Document, space: nvp_core::BlendSpace) {
        let setup = nvp_core::ColorSetup {
            blend: space,
            ..doc.colour().clone()
        };
        doc.set_colour(setup);
    }

    /// A document that blends on sRGB values draws its opacity, its translucent paint and its
    /// group opacity like an SVG viewer: the exported file matches the canvas; in linear light
    /// it does not (50 % black over white is code 128 in a viewer, 188 here).
    #[test]
    fn an_srgb_blended_document_exports_svg_that_looks_like_the_canvas() {
        let make = |space| {
            // Black at 50 % over the opaque red box.
            let (mut doc, id) = red_doc();
            set_blend_space(&mut doc, space);
            let top = doc.duplicate_layer(id).unwrap();
            let mut black = doc.vector(top).unwrap().clone();
            black.fill = Some(Paint::Solid([0, 0, 0, 255]));
            doc.replace_vector(top, Some(black)).unwrap();
            doc.pixels_mut(top)
                .unwrap()
                .fill_rect(0, 0, 100, 60, [0, 0, 0, 255]);
            doc.layer_mut(top).unwrap().opacity = 0.5;
            doc
        };
        let (enc_doc, lin_doc) = (
            make(nvp_core::BlendSpace::Srgb),
            make(nvp_core::BlendSpace::Linear),
        );
        let (svg, _) = to_svg(&enc_doc);
        let (mean_enc, max_enc) = svg_vs_composite(&enc_doc, &svg);
        let (svg, _) = to_svg(&lin_doc);
        let (_, max_lin) = svg_vs_composite(&lin_doc, &svg);
        assert!(
            mean_enc < 0.5 && max_enc < 3.0,
            "sRGB: mean {mean_enc} max {max_enc}"
        );
        assert!(
            max_lin > 40.0,
            "linear light differs from a viewer: max {max_lin}"
        );
    }

    /// Stroke, gradient overlay, satin and bevel as SVG filters. Tolerances: the stroke looks
    /// at a square (feMorphology) where the program looks at a disc, and bevel and satin
    /// depend on blurs and clamped differences that resvg computes in 8 bit; measured: stroke mean
    /// 0.7-1.8 (worst pixel 207, at the corners), gradient 0.28/5, satin 0.31/6, bevel 0.63/18.
    #[test]
    fn stroke_gradient_satin_and_bevel_are_svg_filters_too() {
        use nvp_core::{Filter, LayerEffects};
        let ring = |position| LayerEffects {
            stroke: Some(Filter::Stroke {
                color: [0.1, 0.6, 0.2],
                opacity: 0.9,
                width: 6.0,
                position,
            }),
            ..LayerEffects::default()
        };
        let cases: Vec<(&str, LayerEffects, f32, f32)> = vec![
            ("stroke outside", ring(0), 2.5, 230.0),
            ("stroke inside", ring(1), 2.5, 160.0),
            ("stroke centre", ring(2), 2.5, 230.0),
            (
                "gradient overlay",
                LayerEffects {
                    gradient_overlay: Some(Filter::GradientOverlay {
                        from: [0.1, 0.1, 0.6],
                        to: [0.9, 0.7, 0.1],
                        opacity: 0.8,
                        angle: 30.0,
                        bounds: [0.0; 4],
                    }),
                    ..LayerEffects::default()
                },
                1.0,
                12.0,
            ),
            (
                "satin",
                LayerEffects {
                    satin: Some(Filter::Satin {
                        color: [0.0, 0.0, 0.3],
                        opacity: 0.6,
                        size: 6.0,
                        spread: 0.2,
                        dx: 8.0,
                        dy: 6.0,
                    }),
                    ..LayerEffects::default()
                },
                1.0,
                15.0,
            ),
            (
                "bevel",
                LayerEffects {
                    bevel: Some(Filter::Bevel {
                        highlight: [1.0, 1.0, 1.0],
                        shadow: [0.0, 0.0, 0.0],
                        highlight_opacity: 0.75,
                        shadow_opacity: 0.75,
                        size: 4.0,
                        depth: 1.5,
                        dx: 3.0,
                        dy: 3.0,
                    }),
                    ..LayerEffects::default()
                },
                1.5,
                30.0,
            ),
        ];
        for (name, fx, mean_limit, max_limit) in cases {
            let (mut doc, id) = red_doc();
            doc.set_effects(id, Some(fx)).unwrap();
            let (svg, notes) = to_svg(&doc);
            assert!(notes.is_empty(), "{name}: {notes:?}");
            assert!(svg.contains("<filter"), "{name}: {svg}");
            let (mean, max) = svg_vs_composite(&doc, &svg);
            assert!(
                mean < mean_limit && max < max_limit,
                "{name}: mean {mean} max {max}\n{svg}"
            );
        }
    }

    #[test]
    fn an_effect_with_no_svg_form_is_named_in_a_note() {
        use nvp_core::{Filter, LayerEffects};
        let (mut doc, id) = red_doc();
        doc.set_effects(
            id,
            Some(LayerEffects {
                pattern_overlay: Some(Filter::PatternOverlay {
                    kind: 0,
                    scale: 12.0,
                    angle: 45.0,
                    opacity: 0.5,
                    color_a: [0.0; 3],
                    color_b: [1.0; 3],
                }),
                ..LayerEffects::default()
            }),
        )
        .unwrap();
        let (svg, notes) = to_svg(&doc);
        assert!(
            notes
                .iter()
                .any(|n| n.contains("pattern_overlay") && n.contains("Box")),
            "{notes:?}"
        );
        assert!(!svg.contains("<filter"));
    }

    #[test]
    fn a_blur_filter_layer_filters_everything_below_it_in_its_container() {
        let (mut doc, _) = red_doc();
        let mut history = History::new();
        history
            .execute(
                Box::new(nvp_core::AddFilterLayer::new(
                    None,
                    "Soft",
                    nvp_core::Filter::GaussianBlur { radius: 4.0 },
                )),
                &mut doc,
            )
            .expect("filter");
        let (svg, notes) = to_svg(&doc);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(svg.contains("feGaussianBlur"), "{svg}");
        let (mean, max) = svg_vs_composite(&doc, &svg);
        assert!(mean < 2.0 && max < 70.0, "mean {mean} max {max}\n{svg}");
        // A filter kind SVG cannot do is named.
        let mut doc2 = red_doc().0;
        history
            .execute(
                Box::new(nvp_core::AddFilterLayer::new(
                    None,
                    "Blocks",
                    nvp_core::Filter::Pixelate { size: 4 },
                )),
                &mut doc2,
            )
            .expect("filter");
        let (_, notes) = to_svg(&doc2);
        assert!(
            notes
                .iter()
                .any(|n| n.contains("Blocks") && n.contains("pixelate")),
            "{notes:?}"
        );
    }

    /// Placing reads the file once: the scale comes from the parsed size, and the clip masks are
    /// drawn at it, exactly as the old two-parse way (`import_shapes` + `_from_bytes_at`) did.
    #[test]
    fn a_fitted_import_parses_once_and_matches_the_two_parse_way() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200">
<clipPath id="c"><circle cx="100" cy="100" r="80"/></clipPath>
<g clip-path="url(#c)"><rect width="200" height="200" fill="#f00"/>
<rect x="20" y="20" width="50" height="50" fill="#00f"/></g>
<rect x="250" y="40" width="100" height="100" fill="#0f0"/></svg>"##;
        let path = std::env::temp_dir().join(format!("nvp-fitted-{}.svg", std::process::id()));
        std::fs::write(&path, svg).unwrap();
        for (fit, want_k) in [((100, 100), 0.25), ((800, 800), 1.0), ((10, 10), 0.1)] {
            crate::svg::PARSES.with(|n| n.set(0));
            let (found, k) = import_shapes_fitted(&path, fit).unwrap();
            assert_eq!(
                crate::svg::PARSES.with(|n| n.get()),
                1,
                "{fit:?}: one parse"
            );
            assert!((k - want_k).abs() < 1e-6, "{fit:?}: scale {k}");
            assert_eq!(k, fit_scale(found.size, fit));
            let old = import_shapes_from_bytes_at(svg.as_bytes(), k).unwrap();
            assert_eq!(found.size, old.size);
            assert_eq!(found.stats(), old.stats());
            let mask = |s: &SvgShapes| {
                s.items.iter().find_map(|i| match i {
                    SvgItem::Group(g) => {
                        g.mask.as_ref().map(|m| (m.scale, m.w, m.h, m.data.clone()))
                    }
                    _ => None,
                })
            };
            let (a, b) = (mask(&found).expect("a mask"), mask(&old).expect("a mask"));
            assert_eq!(a, b, "{fit:?}: the clip mask is drawn at the same scale");
            assert!((a.0 - k).abs() < 1e-6);
        }
        std::fs::remove_file(&path).ok();
    }
}
