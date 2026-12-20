//! Drawing laid out text to pixels with `tiny-skia`.

use nvp_core::TextData;
use skrifa::outline::OutlinePen;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};

use crate::fonts::FontLibrary;
use crate::layout::layout;

/// The longest side, and most pixels, of a rendered text picture.
const MAX_SIDE: f32 = 16_384.0;
const MAX_PIXELS: f64 = 24.0e6;

#[derive(Debug, PartialEq, Eq)]
pub enum TextError {
    /// There is no font to draw with.
    NoFont,
    /// The text would be too large a picture.
    TooBig,
}

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextError::NoFont => write!(f, "no font is available"),
            TextError::TooBig => write!(f, "the text would be too large"),
        }
    }
}

/// A rendered text picture: RGBA8, straight alpha, sRGB colour.
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Some text did not fit into its frame and is left out.
    pub overflow: bool,
}

/// How much room is left around the text on every side for the outline and the shadow, in whole
/// pixels. The text's own top-left corner is at (`padding`, `padding`) in the picture.
pub fn padding(data: &TextData) -> u32 {
    data.padding()
}

struct Outline {
    pb: PathBuilder,
    scale: f32,
    ox: f32,
    oy: f32,
}

impl Outline {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.scale, self.oy - y * self.scale)
    }
}

impl Outline {
    /// A filled rectangle in box coordinates (an underline or strike-through).
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        if let Some(r) = tiny_skia::Rect::from_ltrb(x0, y0, x1, y1) {
            self.pb.push_rect(r);
        }
    }
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ((x1, y1), (x, y)) = (self.p(x1, y1), self.p(x, y));
        self.pb.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let ((x1, y1), (x2, y2), (x, y)) = (self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.pb.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

/// Collects glyph outlines as editable paths (`nvp-core` nodes) instead of drawing them.
struct PathOutline {
    pb: nvp_core::PathBuilder,
    scale: f32,
    ox: f32,
    oy: f32,
}

impl PathOutline {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.scale, self.oy - y * self.scale)
    }
}

impl PathOutline {
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.pb.move_to(x0, y0);
        self.pb.line_to(x1, y0);
        self.pb.line_to(x1, y1);
        self.pb.line_to(x0, y1);
        self.pb.close();
    }
}

impl OutlinePen for PathOutline {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, (x, y)) = (self.p(x1, y1), self.p(x, y));
        self.pb.quad_to(c, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, (x, y)) = (self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.pb.cubic_to(c1, c2, x, y);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

/// Puts a frame's fit (`fit.rs`) into `$data` and `$frames`: the text at its fitted size and
/// the frame without the fit. `$pad` is taken from the stored text first, so the picture keeps
/// the padding the layer is placed by.
macro_rules! fitted {
    ($lib:expr, $data:ident, $frames:ident, $pad:ident) => {
        let $pad = padding(&$data) as f32;
        let fitted = crate::fit::fitted($lib, &$data, $frames);
        let one;
        let $frames: &[&nvp_core::FrameData] = match &fitted {
            Some((d, f)) => {
                $data = d.clone();
                one = [f];
                &one
            }
            None => $frames,
        };
    };
}

/// The letters of `data` as paths, positioned like the rendered picture (the text box's top-left
/// corner at (`padding`, `padding`)), to be filled with the non-zero rule. Outline and shadow are
/// not part of it.
pub fn outline_paths(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
) -> Result<Vec<nvp_core::SubPath>, TextError> {
    let mut data = data.clone();
    data.sanitize();
    fitted!(lib, data, frames, pad);
    let lay = layout(lib, &data, frames, which).ok_or(TextError::NoFont)?;
    let mut b = PathOutline {
        pb: nvp_core::PathBuilder::new(),
        scale: 1.0,
        ox: 0.0,
        oy: 0.0,
    };
    for g in &lay.glyphs {
        b.ox = pad + g.x;
        b.oy = pad + g.y;
        lay.outline(g, &mut b);
    }
    for r in &lay.rules {
        b.rect(pad + r.x0, pad + r.y0, pad + r.x1, pad + r.y1);
    }
    Ok(b.pb.build())
}

/// The paths of the letters of one colour.
pub type ColouredPaths = ([u8; 4], Vec<nvp_core::SubPath>);

/// The letters (and underline and strike-through rules) of frame `which` as paths, one group
/// per colour, positioned like the rendered picture (the text box's top-left corner at
/// (`padding`, `padding`)); fill each group with the non-zero rule. Outline and shadow are not
/// part of it.
pub fn coloured_paths(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
) -> Result<Vec<ColouredPaths>, TextError> {
    let mut data = data.clone();
    data.sanitize();
    fitted!(lib, data, frames, pad);
    let lay = layout(lib, &data, frames, which).ok_or(TextError::NoFont)?;
    let new = || PathOutline {
        pb: nvp_core::PathBuilder::new(),
        scale: 1.0,
        ox: 0.0,
        oy: 0.0,
    };
    let mut groups: Vec<([u8; 4], PathOutline)> = Vec::new();
    let group = |colour: [u8; 4], groups: &mut Vec<([u8; 4], PathOutline)>| -> usize {
        let colour = if plain_colour(&data) {
            data.color
        } else {
            colour
        };
        groups
            .iter()
            .position(|(c, _)| *c == colour)
            .unwrap_or_else(|| {
                groups.push((colour, new()));
                groups.len() - 1
            })
    };
    // Shading and paragraph rules first, so they lie behind the letters; they keep their own
    // colours.
    let mut backs: Vec<([u8; 4], PathOutline)> = Vec::new();
    for b in &lay.backs {
        let at = backs
            .iter()
            .position(|(c, _)| *c == b.color)
            .unwrap_or_else(|| {
                backs.push((b.color, new()));
                backs.len() - 1
            });
        backs[at]
            .1
            .rect(pad + b.x0, pad + b.y0, pad + b.x1, pad + b.y1);
    }
    for g in &lay.glyphs {
        let at = group(g.color, &mut groups);
        let part = &mut groups[at].1;
        part.ox = pad + g.x;
        part.oy = pad + g.y;
        lay.outline(g, part);
    }
    for r in &lay.rules {
        let at = group(r.color, &mut groups);
        groups[at]
            .1
            .rect(pad + r.x0, pad + r.y0, pad + r.x1, pad + r.y1);
    }
    Ok(backs
        .into_iter()
        .chain(groups)
        .map(|(c, o)| (c, o.pb.build()))
        .filter(|(_, p)| !p.is_empty())
        .collect())
}

/// A font face the letters of a text were set in.
pub struct TextFont {
    blob: parley::fontique::Blob<u8>,
    /// The face's number inside a font collection (0 for a plain font file).
    pub index: u32,
    /// The size the letters were set at, in pixels.
    pub size: f32,
    /// A variable font set away from its default (it cannot be embedded as it is).
    pub variable: bool,
}

impl TextFont {
    /// The font file.
    pub fn bytes(&self) -> &[u8] {
        self.blob.data()
    }

    /// Tells font files apart (the same file gives the same number while it is loaded).
    pub fn file_id(&self) -> u64 {
        self.blob.id()
    }
}

/// One glyph of a text, placed in the picture's coordinates (y pointing down).
pub struct TextGlyph {
    pub font: usize,
    pub colour: [u8; 4],
    pub id: u16,
    /// Pen position on the baseline.
    pub x: f32,
    pub y: f32,
    /// The characters it stands for (empty for the rest of a cluster).
    pub text: String,
}

/// The glyphs of one frame of a text, for output formats that embed the fonts.
pub struct TextRuns {
    pub fonts: Vec<TextFont>,
    pub glyphs: Vec<TextGlyph>,
    /// Underline and strike-through rules: colour and `[x0, y0, x1, y1]`.
    pub rules: Vec<([u8; 4], [f32; 4])>,
    /// Shading and the rules above and below paragraphs, to be drawn behind the letters: colour
    /// (with alpha) and `[x0, y0, x1, y1]`.
    pub backs: Vec<([u8; 4], [f32; 4])>,
}

/// The glyphs (with their fonts and characters) and rules of frame `which`, positioned like the
/// rendered picture (the text box's top-left corner at (`padding`, `padding`)). Outline and
/// shadow are not part of it.
pub fn text_runs(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
) -> Result<TextRuns, TextError> {
    let mut data = data.clone();
    data.sanitize();
    fitted!(lib, data, frames, pad);
    let lay = layout(lib, &data, frames, which).ok_or(TextError::NoFont)?;
    let colour = |c: [u8; 4]| if plain_colour(&data) { data.color } else { c };
    let fonts = lay
        .fonts
        .iter()
        .map(|f| TextFont {
            blob: f.data.data.clone(),
            index: f.data.index,
            size: f.size,
            variable: f.coords.iter().any(|c| c.to_bits() != 0),
        })
        .collect();
    let glyphs = lay
        .glyphs
        .iter()
        .map(|g| TextGlyph {
            font: g.font,
            colour: colour(g.color),
            id: u16::try_from(g.id).unwrap_or(0),
            x: pad + g.x,
            y: pad + g.y,
            text: g
                .text
                .and_then(|(a, b)| lay.chars.get(a as usize..b as usize))
                .unwrap_or("")
                .to_string(),
        })
        .collect();
    let rules = lay
        .rules
        .iter()
        .map(|r| {
            (
                colour(r.color),
                [pad + r.x0, pad + r.y0, pad + r.x1, pad + r.y1],
            )
        })
        .collect();
    let backs = lay
        .backs
        .iter()
        .map(|r| (r.color, [pad + r.x0, pad + r.y0, pad + r.x1, pad + r.y1]))
        .collect();
    Ok(TextRuns {
        fonts,
        glyphs,
        rules,
        backs,
    })
}

/// Whether every letter has the text's own colour (no coloured parts, no animators that may
/// tint or fade single letters).
fn plain_colour(data: &TextData) -> bool {
    data.spans.is_empty() && data.animators.is_empty()
}

fn color(c: [u8; 4]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

fn paint(c: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(c));
    p.anti_alias = true;
    p
}

/// A blur made of three box blurs, which comes close to a Gaussian of the same radius.
fn blur(pixmap: &mut Pixmap, radius: f32) {
    let r = radius.round() as usize;
    if r == 0 {
        return;
    }
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let data = pixmap.data_mut();
    let mut tmp = vec![0u8; data.len()];
    for _ in 0..3 {
        // Horizontal then vertical, on all four premultiplied channels.
        box_pass(data, &mut tmp, w, h, r, true);
        box_pass(&tmp, data, w, h, r, false);
    }
}

fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let window = (2 * r + 1) as u32;
    for line in 0..lines {
        let at = |i: usize| {
            if horizontal {
                (line * w + i) * 4
            } else {
                (i * w + line) * 4
            }
        };
        for c in 0..4 {
            let mut sum: u32 = 0;
            for i in 0..=r.min(len - 1) {
                sum += u32::from(src[at(i) + c]);
            }
            for i in 0..len {
                dst[at(i) + c] = (sum / window).min(255) as u8;
                let add = i + r + 1;
                if add < len {
                    sum += u32::from(src[at(add) + c]);
                }
                if i >= r {
                    sum -= u32::from(src[at(i - r) + c]);
                }
            }
        }
    }
}

/// Draws `data` and returns the picture. Its top-left glyph corner sits at (`padding`, `padding`).
pub fn render(lib: &FontLibrary, data: &TextData) -> Result<Rendered, TextError> {
    render_in(lib, data, None)
}

/// Like `render`, for text in a frame: the picture is the frame (and the padding around it).
pub fn render_in(
    lib: &FontLibrary,
    data: &TextData,
    frame: Option<&nvp_core::FrameData>,
) -> Result<Rendered, TextError> {
    let frames: Vec<&nvp_core::FrameData> = frame.into_iter().collect();
    render_chain(lib, data, &frames, 0)
}

/// Draws frame number `which` of a chain of frames that show the same text.
pub fn render_chain(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
) -> Result<Rendered, TextError> {
    let mut data = data.clone();
    data.sanitize();
    fitted!(lib, data, frames, pad);
    let lay = layout(lib, &data, frames, which).ok_or(TextError::NoFont)?;
    draw(&data, &lay, pad)
}

/// Draws every frame of a chain (the text is laid out once).
pub fn render_all(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
) -> Result<Vec<Rendered>, TextError> {
    let mut data = data.clone();
    data.sanitize();
    if lib.is_empty() {
        return Err(TextError::NoFont);
    }
    fitted!(lib, data, frames, pad);
    let laid = crate::layout::lay_out(lib, &data, frames).ok_or(TextError::NoFont)?;
    (0..frames.len().max(1))
        .map(|k| {
            let mut lay = crate::layout::glyphs_of(&laid, k);
            if let Some(path) = &data.path {
                crate::textpath::follow(&mut lay, path, data.size);
            }
            crate::animate::apply(&mut lay, &data);
            draw(&data, &lay, pad)
        })
        .collect()
}

fn draw(data: &TextData, lay: &crate::layout::Layout, pad: f32) -> Result<Rendered, TextError> {
    let (w, h) = (
        (lay.width + 2.0 * pad).ceil(),
        (lay.height + 2.0 * pad).ceil(),
    );
    if w > MAX_SIDE || h > MAX_SIDE || f64::from(w) * f64::from(h) > MAX_PIXELS {
        return Err(TextError::TooBig);
    }
    let (w, h) = (w as u32, h as u32);

    // All glyphs as one path (for the outline and the shadow), and one path per colour (for the
    // fill). A glyph without an outline (a space) simply draws nothing.
    let new_outline = || Outline {
        pb: PathBuilder::new(),
        scale: 1.0,
        ox: 0.0,
        oy: 0.0,
    };
    let mut b = new_outline();
    let mut colours: Vec<([u8; 4], Outline)> = Vec::new();
    for g in &lay.glyphs {
        b.ox = pad + g.x;
        b.oy = pad + g.y;
        // A letter a text animator has hidden (typewriter) takes its outline and shadow with it.
        if g.color[3] > 0 || data.animators.is_empty() {
            lay.outline(g, &mut b);
        }
        if !plain_colour(data) {
            let at = colours
                .iter()
                .position(|(c, _)| *c == g.color)
                .unwrap_or_else(|| {
                    colours.push((g.color, new_outline()));
                    colours.len() - 1
                });
            let part = &mut colours[at].1;
            part.ox = pad + g.x;
            part.oy = pad + g.y;
            lay.outline(g, part);
        }
    }
    for r in &lay.rules {
        b.rect(pad + r.x0, pad + r.y0, pad + r.x1, pad + r.y1);
        if !plain_colour(data) {
            let at = colours
                .iter()
                .position(|(c, _)| *c == r.color)
                .unwrap_or_else(|| {
                    colours.push((r.color, new_outline()));
                    colours.len() - 1
                });
            colours[at]
                .1
                .rect(pad + r.x0, pad + r.y0, pad + r.x1, pad + r.y1);
        }
    }
    let path = b.pb.finish();
    let fills: Vec<([u8; 4], tiny_skia::Path)> = if plain_colour(data) {
        path.iter().map(|p| (data.color, p.clone())).collect()
    } else {
        colours
            .into_iter()
            .filter_map(|(c, o)| Some((c, o.pb.finish()?)))
            .collect()
    };

    let mut canvas = Pixmap::new(w, h).ok_or(TextError::TooBig)?;
    // Shading and paragraph rules lie behind the letters.
    for b in &lay.backs {
        if let Some(r) = tiny_skia::Rect::from_ltrb(pad + b.x0, pad + b.y0, pad + b.x1, pad + b.y1)
        {
            canvas.fill_rect(r, &paint(b.color), Transform::identity(), None);
        }
    }
    if let Some(path) = &path {
        let identity = Transform::identity();
        let outline_stroke = data.outline.map(|o| Stroke {
            // The stroke is centred on the edge and the fill covers its inner half, so twice
            // the width leaves `width` showing outside.
            width: o.width * 2.0,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        });

        if let Some(s) = data.shadow {
            let mut shadow = Pixmap::new(w, h).ok_or(TextError::TooBig)?;
            let shadow_paint = paint(s.color);
            if let (Some(o), Some(stroke)) = (data.outline, &outline_stroke) {
                shadow.stroke_path(path, &paint(o.color), stroke, identity, None);
            }
            shadow.fill_path(path, &shadow_paint, FillRule::Winding, identity, None);
            // Flatten the shadow to one colour, keeping only its shape.
            let sc = color(s.color);
            for px in shadow.pixels_mut() {
                let a = f32::from(px.alpha()) / 255.0 * sc.alpha();
                *px = tiny_skia::ColorU8::from_rgba(
                    (sc.red() * 255.0) as u8,
                    (sc.green() * 255.0) as u8,
                    (sc.blue() * 255.0) as u8,
                    (a * 255.0).round() as u8,
                )
                .premultiply();
            }
            blur(&mut shadow, s.blur);
            canvas.draw_pixmap(
                s.dx.round() as i32,
                s.dy.round() as i32,
                shadow.as_ref(),
                &PixmapPaint::default(),
                identity,
                None,
            );
        }
        if let (Some(o), Some(stroke)) = (data.outline, &outline_stroke) {
            canvas.stroke_path(path, &paint(o.color), stroke, identity, None);
        }
        for (c, p) in &fills {
            canvas.fill_path(p, &paint(*c), FillRule::Winding, identity, None);
        }
    }

    // tiny-skia keeps premultiplied alpha; layers use straight alpha.
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in canvas.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok(Rendered {
        width: w,
        height: h,
        rgba,
        overflow: lay.overflow,
    })
}

/// A text picture drawn straight into the view: `origin` is its top-left pixel in the target.
pub struct ViewPicture {
    pub origin: (i32, i32),
    pub width: u32,
    pub height: u32,
    /// RGBA8, straight alpha, sRGB colour.
    pub rgba: Vec<u8>,
}

/// Draws the text at the scale of a view, so it stays sharp when the page is magnified.
/// `layer_to_target` maps the layer's own pixels (where the stored picture lives) to pixels of a
/// `target`-sized render. Returns `None` when none of the text lands inside the target.
pub fn render_in_view(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
    layer_to_target: nvp_core::Transform,
    target: (u32, u32),
) -> Result<Option<ViewPicture>, TextError> {
    let mut data = data.clone();
    data.sanitize();
    // The fit is chosen at the stored scale (its sizes are pixels of the layer), then the
    // fitted text is scaled like any other.
    fitted!(lib, data, frames, stored_pad);
    let s = layer_to_target.determinant().abs().sqrt();
    if !s.is_finite() || s <= 0.0 {
        return Ok(None);
    }
    // The picture is drawn at scale `drawn_at`: the view's scale, unless the text engine's
    // limits (largest font size, widest box, biggest picture) force a smaller one; the picture is
    // then enlarged a little on the way to the target.
    let mut drawn_at = s.min(2000.0 / data.size);
    for sp in &data.spans {
        if let Some(size) = sp.style.size {
            drawn_at = drawn_at.min(2000.0 / size);
        }
    }
    if let Some(w) = data.box_width {
        drawn_at = drawn_at.min(20_000.0 / w);
    }
    for f in frames {
        drawn_at = drawn_at.min(20_000.0 / f.width.max(f.height).max(1.0));
    }
    if let Some(o) = &data.outline {
        drawn_at = drawn_at.min(200.0 / o.width);
    }
    if let Some(sh) = &data.shadow {
        drawn_at = drawn_at.min(500.0 / sh.dx.abs().max(sh.dy.abs()).max(1e-3));
        if sh.blur > 0.0 {
            drawn_at = drawn_at.min(200.0 / sh.blur);
        }
    }
    let mut tries = 0;
    let (scaled, drawn, k) = loop {
        let k = drawn_at;
        let mut scaled = data.clone();
        scaled.size *= k;
        for p in &mut scaled.paras {
            for v in [
                &mut p.first_indent,
                &mut p.left_indent,
                &mut p.right_indent,
                &mut p.space_before,
                &mut p.space_after,
            ]
            .into_iter()
            .flatten()
            {
                *v *= k;
            }
        }
        for p in &mut scaled.paras {
            p.typo.scale(k);
        }
        scaled.hyphen.zone *= k;
        for p in &mut scaled.paras {
            if let Some(t) = &mut p.tabs {
                let stops: Vec<nvp_core::TabStop> = t
                    .as_slice()
                    .iter()
                    .map(|s| nvp_core::TabStop {
                        pos: s.pos * k,
                        kind: s.kind,
                    })
                    .collect();
                *t = nvp_core::TabStops::new(&stops);
            }
        }
        for sp in &mut scaled.spans {
            if let Some(size) = &mut sp.style.size {
                *size *= k;
            }
        }
        scaled.letter_spacing *= k;
        if let Some(p) = &mut scaled.path {
            for pt in &mut p.points {
                *pt = (pt.0 * k, pt.1 * k);
            }
            p.spacing *= k;
        }
        scaled.box_width = scaled.box_width.map(|w| w * k);
        if let Some(o) = &mut scaled.outline {
            o.width *= k;
        }
        if let Some(sh) = &mut scaled.shadow {
            sh.dx *= k;
            sh.dy *= k;
            sh.blur *= k;
        }
        let scaled_frames: Vec<nvp_core::FrameData> = frames
            .iter()
            .map(|f| {
                let mut f = (*f).clone();
                f.width *= k;
                f.height *= k;
                f.gutter *= k;
                f.insets = f.insets.map(|v| v * k);
                f.baseline_grid = f.baseline_grid.map(|g| g.scaled(k));
                if let Some(sh) = &mut f.shape {
                    for pt in sh.polygons.iter_mut().flatten() {
                        *pt = (pt.0 * k, pt.1 * k);
                    }
                }
                f
            })
            .collect();
        let refs: Vec<&nvp_core::FrameData> = scaled_frames.iter().collect();
        match render_chain(lib, &scaled, &refs, which) {
            Ok(d) => break (scaled, d, k),
            Err(TextError::TooBig) if tries < 8 => {
                tries += 1;
                drawn_at *= 0.6;
            }
            Err(e) => return Err(e),
        }
    };
    let (pad, pad_scaled) = (stored_pad, padding(&scaled) as f32);
    // Picture pixel -> layer pixel: the text box corner is at (pad_scaled, pad_scaled) in the
    // scaled picture and at (pad, pad) in the stored one.
    let back = nvp_core::Transform {
        a: 1.0 / k,
        b: 0.0,
        c: 0.0,
        d: 1.0 / k,
        tx: pad - pad_scaled / k,
        ty: pad - pad_scaled / k,
    };
    let to_target = back.then(layer_to_target);
    let (w, h) = (drawn.width as f32, drawn.height as f32);
    let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|p| to_target.apply(p));
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let (bx0, by0) = (
        (x0.floor() as i64 - 1).max(0),
        (y0.floor() as i64 - 1).max(0),
    );
    let (bx1, by1) = (
        (x1.ceil() as i64 + 1).min(i64::from(target.0)),
        (y1.ceil() as i64 + 1).min(i64::from(target.1)),
    );
    if bx1 <= bx0 || by1 <= by0 {
        return Ok(None);
    }
    let (bw, bh) = ((bx1 - bx0) as u32, (by1 - by0) as u32);
    let Some(mut out) = Pixmap::new(bw, bh) else {
        return Err(TextError::TooBig);
    };
    // The picture as a premultiplied pixmap.
    let Some(mut src) = Pixmap::new(drawn.width, drawn.height) else {
        return Err(TextError::TooBig);
    };
    for (dst, px) in src
        .pixels_mut()
        .iter_mut()
        .zip(drawn.rgba.as_chunks::<4>().0)
    {
        *dst = tiny_skia::ColorU8::from_rgba(px[0], px[1], px[2], px[3]).premultiply();
    }
    let t = to_target.then(nvp_core::Transform::translate(-(bx0 as f32), -(by0 as f32)));
    let paint = PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_row(t.a, t.b, t.c, t.d, t.tx, t.ty),
        None,
    );
    let mut rgba = Vec::with_capacity((bw * bh * 4) as usize);
    for px in out.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok(Some(ViewPicture {
        origin: (bx0 as i32, by0 as i32),
        width: bw,
        height: bh,
        rgba,
    }))
}
