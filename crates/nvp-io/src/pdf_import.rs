//! Vector document import (this module: PDF; `ps_import` reads EPS, PostScript and `.ai` files
//! saved without PDF compatibility, `dxf_import` reads DXF drawings, both into the same item
//! tree and called from here by content). PDF import: pages become artboards, paths become editable shapes, text becomes text layers
//! where an installed font matches (letter outlines otherwise), pictures become pixel layers.
//!
//! The file is parsed and each page's content stream is interpreted by `hayro-interpret` (pure
//! Rust, MIT OR Apache-2.0), which hands every drawing operation to [`Collector`]: paths with
//! their fill and stroke, clip paths, transparency groups, runs of positioned glyphs and images,
//! all with the full transform. The collector turns them into the same item tree the SVG import
//! makes ([`SvgShapes`]), so the program builds the layers with the SVG builder: one code path
//! for both vector formats.
//!
//! What maps how:
//! - Pages are laid out in a grid on one canvas (`PAGE_GAP` apart) and each one is a group
//!   "Page N"; [`PdfDrawing::pages`] gives their rectangles for the artboards.
//! - Paths: solid colours, axial and radial shadings (as linear and radial gradients, the
//!   colour function sampled into stops), strokes with width, caps, joins, miter and dashes.
//!   Function-based and mesh shadings and tiling patterns are approximated by one colour, with
//!   a note.
//! - Clip paths: a group with a layer mask drawn from the clip outline (a rectangle that holds
//!   all it clips is dropped). Transparency groups: a group with opacity and blend mode; soft
//!   masks are left out with a note.
//! - Text: glyphs that follow each other on one baseline in one font, size and colour are one
//!   line; the line becomes an editable text layer when its font is installed (the program
//!   decides, it has the font library) and the letters are plain (no stretch, slant, mirror or
//!   outline), else the glyph outlines become a shape. Embedded fonts are only read for those
//!   outlines; they are never registered with the program or written anywhere else.
//! - Images: a pixel layer at the image's own resolution, placed by its transform. Stencil
//!   masks are painted in their colour.
//!
//! Limits: file size, page count, items per page and in all, nesting depth, picture pixels and
//! mask pixels are capped (constants below); what goes past a cap is left out with a note.
//! Encrypted files are refused. The program reads PDFs in an isolated child process first like
//! the other readers (`guardio`), so a file that hangs or exhausts memory ends only the child.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use hayro_interpret::font::{FontQuery, Glyph, GlyphRun};
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::kurbo::{self, Affine, BezPath, PathEl, Point, Rect, Shape as _};
use hayro_interpret::pattern::Pattern;
use hayro_interpret::shading::ShadingType;
use hayro_interpret::{
    BlendMode as PdfBlend, ClipPath, Context, Device, DrawMode, DrawProps, FillRule as PdfRule,
    Image, ImageDrawProps, InterpreterCache, InterpreterSettings, Paint as PdfPaint, SoftMask,
    interpret_page,
};
use nvp_core::{
    BlendMode, FillRule, GradientStop, LineCap, LineJoin, Paint, PathBuilder, RadialWarp, Spread,
    StrokeStyle, SubPath, TextData, VectorData,
};

use crate::IoError;
use crate::svg_shapes::{
    SvgAnchor, SvgGroup, SvgItem, SvgMask, SvgPicture, SvgShape, SvgShapes, SvgText, SvgTextChunk,
};

/// Largest file read.
pub const MAX_FILE: u64 = 512 * 1024 * 1024;
/// Most pages imported at once ("all pages"); later pages are left out with a note.
pub const MAX_PAGES: usize = 300;
/// Most items (shapes, text lines, pictures, groups) one page may give.
pub const MAX_PAGE_ITEMS: usize = 40_000;
/// Most items of one import.
pub const MAX_ITEMS: usize = 150_000;
/// Deepest nesting of clip and transparency groups kept (deeper ones are drawn flat).
pub const MAX_DEPTH: usize = 48;
/// Most pixels one picture may have (larger ones are read reduced).
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// Most picture pixels of one import.
pub const MAX_IMAGE_TOTAL: u64 = 200_000_000;
/// Most mask pixels (clip paths) of one import.
pub const MAX_MASK_TOTAL: u64 = 160_000_000;
/// Smallest and largest resolution a page is imported at (dots per inch).
pub const MIN_DPI: f32 = 18.0;
pub const MAX_DPI: f32 = 1200.0;
/// The resolution used when none is asked for: CSS pixels, the unit SVG files use.
pub const DEFAULT_DPI: f32 = 96.0;
/// Room between pages on the canvas (pixels).
pub const PAGE_GAP: u32 = 100;
/// Largest canvas side the pages may need (the program's own limit for a canvas).
pub(crate) const MAX_CANVAS: f64 = 190_000.0;
/// Subpaths and nodes of one shape (the model's limits are 4096 and 20 000).
const SHAPE_SUBPATHS: usize = 4000;
const SHAPE_NODES: usize = 19_000;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Which pages to import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageChoice {
    All,
    /// One page, counted from 0.
    One(usize),
}

/// How to import a PDF.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfOptions {
    pub pages: PageChoice,
    /// Pixels per inch of the canvas (a PDF point is 1/72 inch).
    pub dpi: f32,
}

impl Default for PdfOptions {
    fn default() -> Self {
        Self {
            pages: PageChoice::All,
            dpi: DEFAULT_DPI,
        }
    }
}

/// Where one imported page lies on the canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfPage {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A PDF read as items: the tree (one group per page, bottom first), the page rectangles, how
/// many pages the file has and its title.
pub struct PdfDrawing {
    pub shapes: SvgShapes,
    pub pages: Vec<PdfPage>,
    pub page_count: usize,
    pub dpi: f32,
    pub title: Option<String>,
}

/// Reads the file (size checked first).
fn read_file(path: &Path) -> Result<Vec<u8>, IoError> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_FILE {
        return Err(corrupt(format!(
            "the PDF is too large ({} MB; at most {} MB)",
            len / (1024 * 1024),
            MAX_FILE / (1024 * 1024)
        )));
    }
    Ok(std::fs::read(path)?)
}

/// A file that starts like a PDF (also an `.ai` file saved with PDF compatibility).
pub fn sniff(data: &[u8]) -> bool {
    data[..data.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
}

/// Whether the file says it is encrypted (an `/Encrypt` entry in a trailer or a cross-reference
/// stream). Those are refused: the program does not take passwords and does not decrypt.
fn encrypted(data: &[u8]) -> bool {
    let key = b"/Encrypt";
    let mut i = 0;
    while let Some(p) = data[i..].windows(key.len()).position(|w| w == key) {
        let at = i + p + key.len();
        // `/EncryptMetadata` and other longer names are not the entry.
        match data.get(at) {
            Some(c) if c.is_ascii_alphanumeric() => {}
            _ => return true,
        }
        i = at;
    }
    false
}

/// What a vector document file is, by its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    /// EPS, PostScript, and `.ai` files saved without PDF compatibility.
    PostScript,
    /// An ASCII DXF drawing.
    Dxf,
    Unknown,
}

/// What `data` is: a PDF (also a PDF-compatible `.ai`), PostScript, a DXF drawing or nothing
/// the importer knows.
pub fn kind(data: &[u8]) -> Kind {
    if sniff(data) {
        Kind::Pdf
    } else if crate::ps_import::sniff(data) {
        Kind::PostScript
    } else if crate::dxf_import::sniff(data) {
        Kind::Dxf
    } else {
        Kind::Unknown
    }
}

fn open_pdf(data: Vec<u8>) -> Result<Pdf, IoError> {
    if !sniff(&data) {
        return Err(corrupt("the file is not a PDF (no %PDF- header)"));
    }
    if encrypted(&data) {
        return Err(corrupt(
            "the PDF is encrypted (password protected or with usage rights); save an \
             unprotected copy in a PDF reader first",
        ));
    }
    Pdf::new(data).map_err(|e| match e {
        hayro_interpret::hayro_syntax::LoadPdfError::Decryption(_) => {
            corrupt("the PDF is encrypted and cannot be read")
        }
        _ => corrupt("the PDF is damaged or not a PDF file"),
    })
}

/// How many pages a PDF has.
pub fn page_count(path: &Path) -> Result<usize, IoError> {
    let data = read_file(path)?;
    if matches!(kind(&data), Kind::PostScript | Kind::Dxf) {
        return Ok(1);
    }
    let pdf = open_pdf(data)?;
    Ok(pdf.pages().len())
}

/// The size of the first page in pixels at `dpi` (for previews and the page choice).
pub fn first_page_size(path: &Path, dpi: f32) -> Result<(u32, u32), IoError> {
    let data = read_file(path)?;
    if matches!(kind(&data), Kind::PostScript | Kind::Dxf) {
        let d = import_bytes(
            data,
            &PdfOptions {
                pages: PageChoice::All,
                dpi,
            },
        )?;
        return Ok(d.shapes.size);
    }
    let pdf = open_pdf(data)?;
    let page = pdf
        .pages()
        .first()
        .ok_or_else(|| corrupt("the PDF has no pages"))?;
    let (w, h) = page.render_dimensions();
    let k = f64::from(dpi.clamp(MIN_DPI, MAX_DPI)) / 72.0;
    Ok((
        ((f64::from(w) * k).round() as u32).max(1),
        ((f64::from(h) * k).round() as u32).max(1),
    ))
}

/// Reads a PDF file as items (see the module comment).
pub fn import(path: &Path, opts: &PdfOptions) -> Result<PdfDrawing, IoError> {
    import_bytes(read_file(path)?, opts)
}

/// [`import`] for bytes in memory.
pub fn import_bytes(data: Vec<u8>, opts: &PdfOptions) -> Result<PdfDrawing, IoError> {
    match kind(&data) {
        Kind::PostScript => return crate::ps_import::import(&data, opts),
        Kind::Dxf => return crate::dxf_import::import(&data, opts),
        _ => {}
    }
    let pdf = open_pdf(data)?;
    let pages = pdf.pages();
    let count = pages.len();
    if count == 0 {
        return Err(corrupt("the PDF has no pages"));
    }
    let dpi = if opts.dpi.is_finite() {
        opts.dpi.clamp(MIN_DPI, MAX_DPI)
    } else {
        DEFAULT_DPI
    };
    let k = f64::from(dpi) / 72.0;
    let mut notes = Vec::new();
    let chosen: Vec<usize> = match opts.pages {
        PageChoice::One(i) => {
            if i >= count {
                return Err(corrupt(format!(
                    "the PDF has {count} pages; page {} does not exist",
                    i + 1
                )));
            }
            vec![i]
        }
        PageChoice::All => {
            if count > MAX_PAGES {
                notes.push(format!(
                    "Only the first {MAX_PAGES} of {count} pages were imported; open the others \
                     one page at a time."
                ));
            }
            (0..count.min(MAX_PAGES)).collect()
        }
    };

    // Page sizes in pixels, then a grid: about as many columns as rows.
    let sizes: Vec<(f64, f64)> = chosen
        .iter()
        .map(|&i| {
            let (w, h) = pages[i].render_dimensions();
            (
                (f64::from(w) * k).round().clamp(1.0, 60_000.0),
                (f64::from(h) * k).round().clamp(1.0, 60_000.0),
            )
        })
        .collect();
    let cols = (sizes.len() as f64).sqrt().ceil().max(1.0) as usize;
    let gap = f64::from(PAGE_GAP);
    let mut places = Vec::with_capacity(sizes.len());
    let (mut y, mut width, mut height) = (0.0f64, 0.0f64, 0.0f64);
    for row in sizes.chunks(cols) {
        let mut x = 0.0;
        let row_h = row.iter().map(|s| s.1).fold(0.0, f64::max);
        for s in row {
            places.push((x, y));
            x += s.0 + gap;
        }
        width = width.max(x - gap);
        height = y + row_h;
        y += row_h + gap;
    }
    if width > MAX_CANVAS || height > MAX_CANVAS {
        return Err(corrupt(
            "the pages would need a canvas larger than the program allows; import one page \
             at a time or at a lower resolution",
        ));
    }

    // The fonts a file does not embed are drawn with substitute outlines; their names are kept
    // here by the content hash of the font program, so glyphs drawn with them can still be
    // matched to installed fonts (a Type 1 font tells its glyphs no name of its own).
    let names: FontNames = Arc::new(Mutex::new(HashMap::new()));
    let mut settings = InterpreterSettings::default();
    {
        let names = Arc::clone(&names);
        settings.font_resolver = Arc::new(move |q: &FontQuery| {
            let (sf, name) = match q {
                FontQuery::Standard(s) => (*s, s.postscript_name().to_string()),
                FontQuery::Fallback(f) => (
                    f.pick_standard_font(),
                    f.post_script_name
                        .clone()
                        .or_else(|| f.font_name.clone())
                        .unwrap_or_else(|| f.pick_standard_font().postscript_name().to_string()),
                ),
            };
            let (data, index) = sf.get_font_data();
            let key = program_hash((*data).as_ref(), index);
            if let Ok(mut m) = names.lock() {
                match m.get(&key) {
                    // Several missing fonts drawn with one substitute: the substitute's name.
                    Some(old) if *old != name => {
                        m.insert(key, sf.postscript_name().to_string());
                    }
                    Some(_) => {}
                    None => {
                        m.insert(key, name);
                    }
                }
            }
            Some((data, index))
        });
    }

    let mut budget = Budget::default();
    let mut items = Vec::new();
    let mut out_pages = Vec::new();
    let cache = InterpreterCache::new();
    for (n, &index) in chosen.iter().enumerate() {
        let page = &pages[index];
        let (px, py) = places[n];
        let (pw, ph) = sizes[n];
        let name = format!("Page {}", index + 1);
        let page_t = Affine::translate((px, py))
            * Affine::scale(k)
            * Affine::new(page.initial_transform(true).as_coeffs());
        let bbox = Rect::new(px, py, px + pw, py + ph);
        let mut col = Collector::new(&mut budget, (width, height), index + 1, Arc::clone(&names));
        {
            let mut ctx = Context::new(page_t, bbox, &cache, page.xref(), settings.clone());
            interpret_page(page, &mut ctx, &mut col);
        }
        let (children, page_notes) = col.finish();
        notes.extend(page_notes);
        items.push(SvgItem::Group(SvgGroup {
            name: name.clone(),
            opacity: 1.0,
            blend: BlendMode::Normal,
            mask: None,
            blur: None,
            shadow: None,
            overlay: None,
            children,
        }));
        out_pages.push(PdfPage {
            name,
            x: px as u32,
            y: py as u32,
            width: pw as u32,
            height: ph as u32,
        });
    }
    if budget.items == 0 {
        notes.push("The PDF pages have no content the program can show.".into());
    }
    let title = pdf
        .metadata()
        .title
        .as_ref()
        .map(|t| {
            String::from_utf8_lossy(t)
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect::<String>()
        })
        .filter(|t: &String| !t.trim().is_empty());
    Ok(PdfDrawing {
        shapes: SvgShapes {
            size: (width.ceil().max(1.0) as u32, height.ceil().max(1.0) as u32),
            items,
            symbols: Vec::new(),
            notes,
        },
        pages: out_pages,
        page_count: count,
        dpi,
        title,
    })
}

/// Names of substituted fonts by the content hash of their font program.
type FontNames = Arc<Mutex<HashMap<u128, String>>>;

/// The key the PDF reader gives a font program (`GlyphIdentifier::font_key`): SipHash-1-3 with
/// zero keys over the data and the face index, as the reader computes it.
fn program_hash(data: &[u8], index: u32) -> u128 {
    use std::hash::Hash;
    let mut state = siphasher::sip128::SipHasher13::new();
    (data, index).hash(&mut state);
    siphasher::sip128::Hasher128::finish128(&state).as_u128()
}

/// What one import has used of its caps.
#[derive(Default)]
pub(crate) struct Budget {
    pub(crate) items: usize,
    pub(crate) image_pixels: u64,
    pub(crate) mask_pixels: u64,
}

/// A clip or transparency group being collected.
struct Frame {
    kind: FrameKind,
    items: Vec<SvgItem>,
    /// A text line still growing (merged with the next glyphs when they follow it).
    line: Option<Line>,
}

enum FrameKind {
    Root,
    Clip(ClipPath),
    Group {
        opacity: f32,
        blend: BlendMode,
    },
    /// Past `MAX_DEPTH`: its items go to the frame below.
    Flat,
}

/// The receiving end of the interpreter for one page.
struct Collector<'b> {
    budget: &'b mut Budget,
    canvas: (f64, f64),
    page: usize,
    frames: Vec<Frame>,
    /// Items of this page.
    count: usize,
    full: bool,
    notes: Vec<String>,
    noted: std::collections::HashSet<&'static str>,
    shapes: usize,
    pictures: usize,
    names: FontNames,
    /// The path, transform and place of the last filled shape, so a stroke of the same path
    /// right after it (the `B` operator) becomes that shape's outline.
    last_fill: Option<(BezPath, Affine, usize, usize)>,
}

impl<'b> Collector<'b> {
    fn new(budget: &'b mut Budget, canvas: (f64, f64), page: usize, names: FontNames) -> Self {
        Self {
            names,
            last_fill: None,
            budget,
            canvas,
            page,
            frames: vec![Frame {
                kind: FrameKind::Root,
                items: Vec::new(),
                line: None,
            }],
            count: 0,
            full: false,
            notes: Vec::new(),
            noted: std::collections::HashSet::new(),
            shapes: 0,
            pictures: 0,
        }
    }

    fn note(&mut self, key: &'static str, text: String) {
        if self.noted.insert(key) {
            self.notes.push(text);
        }
    }

    /// Room for one more item (page and import caps).
    fn room(&mut self) -> bool {
        if self.count >= MAX_PAGE_ITEMS || self.budget.items >= MAX_ITEMS {
            if !self.full {
                self.full = true;
                let page = self.page;
                self.notes.push(format!(
                    "Page {page} has more objects than the program imports at once; the rest of \
                     the page was left out."
                ));
            }
            return false;
        }
        self.count += 1;
        self.budget.items += 1;
        true
    }

    fn top(&mut self) -> &mut Frame {
        // The root frame is never popped.
        let n = self.frames.len() - 1;
        &mut self.frames[n]
    }

    fn flush_line(&mut self) {
        if let Some(line) = self.top().line.take() {
            let items = line.finish();
            self.top().items.extend(items);
        }
    }

    fn push_item(&mut self, item: SvgItem) {
        self.flush_line();
        self.top().items.push(item);
    }

    fn push_frame(&mut self, kind: FrameKind) {
        self.flush_line();
        let deep = self
            .frames
            .iter()
            .filter(|f| !matches!(f.kind, FrameKind::Flat))
            .count();
        let kind = if deep > MAX_DEPTH {
            self.note(
                "depth",
                format!(
                    "Page {} nests groups and clip paths too deeply; the deepest ones were drawn \
                     without their clip or group.",
                    self.page
                ),
            );
            FrameKind::Flat
        } else {
            kind
        };
        self.frames.push(Frame {
            kind,
            items: Vec::new(),
            line: None,
        });
    }

    fn pop_frame(&mut self) {
        if self.frames.len() <= 1 {
            return;
        }
        self.flush_line();
        let Some(f) = self.frames.pop() else {
            return;
        };
        if f.items.is_empty() {
            return;
        }
        match f.kind {
            FrameKind::Root | FrameKind::Flat => self.top().items.extend(f.items),
            FrameKind::Group { opacity, blend } => {
                if opacity >= 0.999 && blend == BlendMode::Normal {
                    self.top().items.extend(f.items);
                } else if f.items.len() == 1
                    && let Some(SvgItem::Shape(mut s)) = single(f.items.iter())
                    && s.opacity >= 0.999
                    && s.blend == BlendMode::Normal
                {
                    s.opacity = opacity;
                    s.blend = blend;
                    self.top().items.push(SvgItem::Shape(s));
                } else if self.room() {
                    self.top().items.push(SvgItem::Group(SvgGroup {
                        name: "Group".into(),
                        opacity,
                        blend,
                        mask: None,
                        blur: None,
                        shadow: None,
                        overlay: None,
                        children: f.items,
                    }));
                } else {
                    self.top().items.extend(f.items);
                }
            }
            FrameKind::Clip(clip) => {
                let inside = items_bounds(&f.items);
                let rect = path_rect(&clip.path);
                // A rectangle that holds everything it clips changes nothing.
                if let (Some(r), Some(b)) = (rect, inside)
                    && r.x0 <= b.x0 + 0.5
                    && r.y0 <= b.y0 + 0.5
                    && r.x1 >= b.x1 - 0.5
                    && r.y1 >= b.y1 - 0.5
                {
                    self.top().items.extend(f.items);
                    return;
                }
                // Nothing of the content lies inside the clip: nothing shows.
                let cb = clip.path.bounding_box();
                if let Some(b) = inside
                    && b.intersect(cb).is_zero_area()
                    && rect.is_some()
                {
                    return;
                }
                match self.clip_mask(&clip, inside) {
                    Some(mask) if self.room() => {
                        self.top().items.push(SvgItem::Group(SvgGroup {
                            name: "Clip".into(),
                            opacity: 1.0,
                            blend: BlendMode::Normal,
                            mask: Some(mask),
                            blur: None,
                            shadow: None,
                            overlay: None,
                            children: f.items,
                        }));
                    }
                    _ => {
                        let page = self.page;
                        self.note(
                            "clip",
                            format!(
                                "Some clip paths of page {page} were left out (too many pixels \
                                 for their masks); what they clipped shows whole."
                            ),
                        );
                        self.top().items.extend(f.items);
                    }
                }
            }
        }
    }

    /// The clip as a coverage map over the part of the canvas both the clip and its content
    /// reach.
    fn clip_mask(&mut self, clip: &ClipPath, inside: Option<Rect>) -> Option<SvgMask> {
        let mut r = clip.path.bounding_box();
        if let Some(b) = inside {
            r = r.intersect(b);
        }
        let r = r.intersect(Rect::new(0.0, 0.0, self.canvas.0, self.canvas.1));
        if !r.is_finite() || r.width() < 0.5 || r.height() < 0.5 {
            // Nothing visible: an empty mask hides the content.
            return Some(SvgMask {
                scale: 1.0,
                x: 0,
                y: 0,
                w: 1,
                h: 1,
                data: vec![0],
            });
        }
        let (x, y) = (r.x0.floor() as i32, r.y0.floor() as i32);
        let w = (r.x1.ceil() as i32 - x).max(1) as u32;
        let h = (r.y1.ceil() as i32 - y).max(1) as u32;
        let px = u64::from(w) * u64::from(h);
        if self.budget.mask_pixels + px > MAX_MASK_TOTAL {
            return None;
        }
        let data = coverage(&clip.path, clip.fill == PdfRule::EvenOdd, x, y, w, h)?;
        self.budget.mask_pixels += px;
        Some(SvgMask {
            scale: 1.0,
            x,
            y,
            w,
            h,
            data,
        })
    }

    fn finish(mut self) -> (Vec<SvgItem>, Vec<String>) {
        while self.frames.len() > 1 {
            self.pop_frame();
        }
        self.flush_line();
        let items = std::mem::take(&mut self.frames[0].items);
        (items, self.notes)
    }

    /// A solid colour, gradient or stand-in colour for a PDF paint.
    fn paint(&mut self, p: &PdfPaint<'_>) -> Option<Paint> {
        match p {
            PdfPaint::Color(c) => {
                let rgba = c.to_rgba().to_rgba8();
                (rgba[3] > 0).then_some(Paint::Solid(rgba))
            }
            PdfPaint::Pattern(pat) => match &**pat {
                Pattern::Shading(sp) => {
                    let paint = shading_paint(sp);
                    if paint.is_none() {
                        let page = self.page;
                        self.note(
                            "shading",
                            format!(
                                "Page {page} has colour blends (function or mesh shadings) the \
                                 program cannot keep as gradients; they were filled with one of \
                                 their colours."
                            ),
                        );
                        return Some(Paint::Solid(shading_colour(sp)));
                    }
                    paint
                }
                Pattern::Tiling(_) => {
                    let page = self.page;
                    self.note(
                        "tiling",
                        format!(
                            "Page {page} fills shapes with repeating patterns; they were filled \
                             with grey instead."
                        ),
                    );
                    Some(Paint::Solid([128, 128, 128, 255]))
                }
            },
        }
    }

    fn soft_mask_note(&mut self, m: &Option<SoftMask<'_>>) {
        if m.is_some() {
            let page = self.page;
            self.note(
                "softmask",
                format!(
                    "Page {page} uses soft masks (transparency by a picture); they were left out, \
                     so those parts show without their fade."
                ),
            );
        }
    }

    /// Adds a shape (split into several when the path is larger than one shape may be).
    fn add_shape(
        &mut self,
        path: &BezPath,
        t: Affine,
        fill: Option<Paint>,
        rule: FillRule,
        stroke: Option<StrokeStyle>,
        blend: BlendMode,
    ) {
        if fill.is_none() && stroke.is_none() {
            return;
        }
        let parts = subpaths(path, t);
        if parts.is_empty() {
            return;
        }
        let pieces = split_parts(parts);
        if pieces.len() > 1 && rule == FillRule::EvenOdd {
            let page = self.page;
            self.note(
                "split",
                format!(
                    "Some paths of page {page} were too large for one shape and were split; holes \
                     of even-odd fills may show filled."
                ),
            );
        }
        for paths in pieces {
            if !self.room() {
                return;
            }
            self.shapes += 1;
            let name = format!("Path {}", self.shapes);
            self.push_item(SvgItem::Shape(SvgShape {
                name,
                id: String::new(),
                data: VectorData {
                    paths,
                    fill: fill.clone(),
                    stroke: stroke.clone(),
                    fill_rule: rule,
                    ..VectorData::default()
                },
                opacity: 1.0,
                blend,
                drawn: None,
            }));
        }
    }

    fn stroke_of(
        &mut self,
        paint: &PdfPaint<'_>,
        s: &hayro_interpret::StrokeProps,
        t: Affine,
    ) -> Option<StrokeStyle> {
        let paint = self.paint(paint)?;
        let k = stretch(t);
        let width = if s.line_width <= 0.0 {
            // The thinnest line a device can draw.
            1.0
        } else {
            (f64::from(s.line_width) * k).max(0.05) as f32
        };
        Some(StrokeStyle {
            paint,
            width,
            cap: match s.line_cap {
                kurbo::Cap::Butt => LineCap::Butt,
                kurbo::Cap::Round => LineCap::Round,
                kurbo::Cap::Square => LineCap::Square,
            },
            join: match s.line_join {
                kurbo::Join::Round => LineJoin::Round,
                kurbo::Join::Bevel => LineJoin::Bevel,
                kurbo::Join::Miter => LineJoin::Miter,
            },
            miter_limit: s.miter_limit.clamp(1.0, 100.0),
            dash: if s.dash_array.iter().all(|d| *d <= 0.0) {
                Vec::new()
            } else {
                s.dash_array
                    .iter()
                    .take(16)
                    .map(|d| (f64::from(d.max(0.0)) * k) as f32)
                    .collect()
            },
            brush: None,
            opts: nvp_core::StrokeOpts {
                dash_offset: (f64::from(s.dash_offset) * k) as f32,
                ..Default::default()
            },
        })
    }

    /// One glyph of a run: merged into the growing line, or a new line.
    fn glyph(&mut self, g: GlyphInfo) {
        let can_merge = self.top().line.as_ref().is_some_and(|l| l.takes(&g));
        if can_merge {
            if let Some(l) = self.top().line.as_mut() {
                l.add(g);
            }
            return;
        }
        self.flush_line();
        if !self.room() {
            return;
        }
        self.top().line = Some(Line::start(g));
    }
}

/// The only element of an iterator of one.
fn single<'x>(mut it: impl Iterator<Item = &'x SvgItem>) -> Option<SvgItem> {
    let first = it.next()?;
    if it.next().is_some() {
        return None;
    }
    match first {
        SvgItem::Shape(s) => Some(SvgItem::Shape(SvgShape {
            name: s.name.clone(),
            id: s.id.clone(),
            data: s.data.clone(),
            opacity: s.opacity,
            blend: s.blend,
            drawn: None,
        })),
        _ => None,
    }
}

impl<'a> Device<'a> for Collector<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if self.full {
            return;
        }
        self.soft_mask_note(&props.soft_mask);
        let blend = blend_of(props.blend_mode);
        let t = props.transform;
        match mode {
            DrawMode::Fill(rule) => {
                let fill = self.paint(&props.paint);
                let before = self.top().items.len();
                self.add_shape(path, t, fill, rule_of(*rule), None, blend);
                let after = self.top().items.len();
                self.last_fill =
                    (after == before + 1).then(|| (path.clone(), t, self.frames.len(), after));
            }
            DrawMode::Stroke(s) => {
                let stroke = self.stroke_of(&props.paint, s, t);
                let depth = self.frames.len();
                let len = self.top().items.len();
                let same = self.top().line.is_none()
                    && self.last_fill.as_ref().is_some_and(|(p, lt, d, n)| {
                        p == path && *lt == t && *d == depth && *n == len
                    });
                self.last_fill = None;
                if same
                    && let Some(SvgItem::Shape(sh)) = self.top().items.last_mut()
                    && sh.data.stroke.is_none()
                    && sh.blend == blend
                {
                    sh.data.stroke = stroke;
                    return;
                }
                self.add_shape(path, t, None, FillRule::NonZero, stroke, blend);
            }
            DrawMode::FillAndStroke(rule, s) => {
                let fill = self.paint(&props.paint);
                let stroke = self.stroke_of(&props.paint, s, t);
                self.add_shape(path, t, fill, rule_of(*rule), stroke, blend);
            }
            DrawMode::Invisible => {}
        }
    }

    fn push_clip_path(&mut self, clip_path: &ClipPath) {
        self.push_frame(FrameKind::Clip(clip_path.clone()));
    }

    fn push_transparency_group(
        &mut self,
        opacity: f32,
        mask: Option<SoftMask<'a>>,
        blend_mode: PdfBlend,
        _isolated: bool,
        _knockout: bool,
    ) {
        self.soft_mask_note(&mask);
        self.push_frame(FrameKind::Group {
            opacity: if opacity.is_finite() {
                opacity.clamp(0.0, 1.0)
            } else {
                1.0
            },
            blend: blend_of(blend_mode),
        });
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        if self.full {
            return;
        }
        let stroke = match mode {
            DrawMode::Invisible => return,
            DrawMode::Fill(_) => None,
            DrawMode::Stroke(s) | DrawMode::FillAndStroke(_, s) => Some(s.clone()),
        };
        let vertical = matches!(
            run.writing_mode(),
            hayro_interpret::hayro_cmap::WritingMode::Vertical
        );
        if let Some(s) = stroke {
            // Outlined letters: their outlines as one stroked shape.
            let mut all = BezPath::new();
            for g in run.glyphs() {
                if let Glyph::Outline(o) = &**g {
                    let gt = props.transform * g.transform();
                    for el in o.outline().elements() {
                        all.push(gt * *el);
                    }
                }
            }
            let st = self.stroke_of(&props.paint, &s, Affine::IDENTITY);
            // The stroke width is in text space; scale it by the run's transform.
            let st = st.map(|mut st| {
                st.width = (f64::from(s.line_width) * stretch(props.transform)).max(0.05) as f32;
                st
            });
            self.add_shape(
                &all,
                Affine::IDENTITY,
                None,
                FillRule::NonZero,
                st,
                blend_of(props.blend_mode),
            );
            return;
        }
        let colour = match &props.paint {
            PdfPaint::Color(c) => Some(c.to_rgba().to_rgba8()),
            _ => None,
        };
        let fill = self.paint(&props.paint);
        let Some(fill) = fill else {
            return;
        };
        for g in run.glyphs() {
            match &**g {
                Glyph::Outline(o) => {
                    let gt = props.transform * g.transform();
                    let outline = o.outline();
                    let text = o.as_unicode().map(|b| match b {
                        hayro_interpret::hayro_cmap::BfString::Char(c) => c.to_string(),
                        hayro_interpret::hayro_cmap::BfString::String(s) => s,
                    });
                    let font = o.font_data();
                    let (font_key, families, bold, italic) = match &font {
                        Some(f) => {
                            let (fam, b, i) = families_of(f.postscript_name.as_deref());
                            (
                                f.cache_key,
                                fam,
                                b || f.weight.is_some_and(|w| w >= 600),
                                i || f.is_italic,
                            )
                        }
                        // A Type 1 font: the name it was asked for, when it was substituted.
                        None => {
                            let key = o.identifier().font_key();
                            let name = self.names.lock().ok().and_then(|m| m.get(&key).cloned());
                            let (fam, b, i) = families_of(name.as_deref());
                            (key, fam, b, i)
                        }
                    };
                    let advance = o.advance_width().map(f64::from);
                    self.glyph(GlyphInfo {
                        t: gt,
                        outline,
                        text,
                        font_key,
                        families,
                        bold,
                        italic,
                        colour,
                        fill: fill.clone(),
                        blend: blend_of(props.blend_mode),
                        advance,
                        vertical,
                    });
                }
                Glyph::Type3(t3) => {
                    // A glyph drawn by PDF operators: its shapes, never text.
                    self.flush_line();
                    let gt = g.transform();
                    t3.interpret(self, props.transform, gt, &props.paint);
                }
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        if self.full {
            return;
        }
        let (w, h) = (u64::from(image.width()), u64::from(image.height()));
        if w == 0 || h == 0 {
            return;
        }
        // Read large pictures reduced to the cap.
        let target = if w * h > MAX_IMAGE_PIXELS {
            let f = (MAX_IMAGE_PIXELS as f64 / (w * h) as f64).sqrt();
            Some((
                ((w as f64) * f).max(1.0) as u32,
                ((h as f64) * f).max(1.0) as u32,
            ))
        } else {
            None
        };
        let mut got: Option<Decoded> = None;
        match image {
            Image::Raster(r) => r.with_rgba(
                |data, alpha| {
                    let (iw, ih) = (data.width(), data.height());
                    let sf = data.scale_factors();
                    let n = iw as usize * ih as usize;
                    let mut rgba = Vec::with_capacity(n * 4);
                    match &data {
                        hayro_interpret::ImageData::Rgb(d) if d.data.len() >= n * 3 => {
                            for p in d.data.as_chunks::<3>().0.iter().take(n) {
                                rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                            }
                        }
                        hayro_interpret::ImageData::Luma(d) if d.data.len() >= n => {
                            for &v in d.data.iter().take(n) {
                                rgba.extend_from_slice(&[v, v, v, 255]);
                            }
                        }
                        _ => return,
                    }
                    if let Some(a) = alpha
                        && a.width == iw
                        && a.height == ih
                        && a.data.len() >= n
                    {
                        for (px, &v) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(a.data.iter()) {
                            px[3] = v;
                        }
                    }
                    got = Some((rgba, iw, ih, sf));
                },
                target,
            ),
            Image::Stencil(s) => s.with_stencil(
                |luma, paint| {
                    let c = match paint {
                        PdfPaint::Color(c) => c.to_rgba().to_rgba8(),
                        _ => [0, 0, 0, 255],
                    };
                    let (iw, ih) = (luma.width, luma.height);
                    let n = iw as usize * ih as usize;
                    if luma.data.len() < n {
                        return;
                    }
                    let mut rgba = Vec::with_capacity(n * 4);
                    for &v in luma.data.iter().take(n) {
                        let a = (u32::from(v) * u32::from(c[3]) / 255) as u8;
                        rgba.extend_from_slice(&[c[0], c[1], c[2], a]);
                    }
                    got = Some((rgba, iw, ih, luma.scale_factors));
                },
                target,
            ),
        }
        let Some((rgba, iw, ih, sf)) = got else {
            let page = self.page;
            self.note(
                "image",
                format!("Some pictures of page {page} could not be read and were left out."),
            );
            return;
        };
        let px = u64::from(iw) * u64::from(ih);
        if self.budget.image_pixels + px > MAX_IMAGE_TOTAL {
            self.note(
                "imagebudget",
                "The PDF holds more picture pixels than the program imports at once; the last \
                 pictures were left out."
                    .into(),
            );
            return;
        }
        if !self.room() {
            return;
        }
        self.budget.image_pixels += px;
        let t = props.transform
            * Affine::scale_non_uniform(f64::from(sf.0.max(1e-6)), f64::from(sf.1.max(1e-6)));
        let c = t.as_coeffs();
        if !c.iter().all(|v| v.is_finite()) || t.determinant().abs() < 1e-12 {
            return;
        }
        let bounds = t.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(iw), f64::from(ih)));
        self.pictures += 1;
        let name = format!("Picture {}", self.pictures);
        self.push_item(SvgItem::Picture(SvgPicture {
            name,
            x: bounds.x0.floor() as i32,
            y: bounds.y0.floor() as i32,
            w: iw,
            h: ih,
            rgba,
            blend: blend_of(props.blend_mode),
            to_page: Some(c.map(|v| v as f32)),
        }));
    }

    fn pop_clip(&mut self) {
        self.pop_frame();
    }

    fn pop_transparency_group(&mut self) {
        self.pop_frame();
    }
}

fn blend_of(b: PdfBlend) -> BlendMode {
    match b {
        PdfBlend::Normal => BlendMode::Normal,
        PdfBlend::Multiply => BlendMode::Multiply,
        PdfBlend::Screen => BlendMode::Screen,
        PdfBlend::Overlay => BlendMode::Overlay,
        PdfBlend::Darken => BlendMode::Darken,
        PdfBlend::Lighten => BlendMode::Lighten,
        PdfBlend::ColorDodge => BlendMode::ColorDodge,
        PdfBlend::ColorBurn => BlendMode::ColorBurn,
        PdfBlend::HardLight => BlendMode::HardLight,
        PdfBlend::SoftLight => BlendMode::SoftLight,
        PdfBlend::Difference => BlendMode::Difference,
        PdfBlend::Exclusion => BlendMode::Exclusion,
        PdfBlend::Hue => BlendMode::Hue,
        PdfBlend::Saturation => BlendMode::Saturation,
        PdfBlend::Color => BlendMode::Color,
        PdfBlend::Luminosity => BlendMode::Luminosity,
    }
}

fn rule_of(r: PdfRule) -> FillRule {
    match r {
        PdfRule::NonZero => FillRule::NonZero,
        PdfRule::EvenOdd => FillRule::EvenOdd,
    }
}

/// How much a transform scales lengths (the square root of its area factor).
fn stretch(t: Affine) -> f64 {
    let d = t.determinant().abs().sqrt();
    if d.is_finite() { d } else { 1.0 }
}

/// The subpaths of `path` mapped by `t` (non-finite points end the path).
pub(crate) fn subpaths(path: &BezPath, t: Affine) -> Vec<SubPath> {
    let mut pb = PathBuilder::new();
    let p = |q: Point| {
        let q = t * q;
        (q.x as f32, q.y as f32)
    };
    for el in path.elements() {
        let ok = match *el {
            PathEl::MoveTo(a) => {
                let a = p(a);
                pb.move_to(a.0, a.1);
                a.0.is_finite() && a.1.is_finite()
            }
            PathEl::LineTo(a) => {
                let a = p(a);
                pb.line_to(a.0, a.1);
                a.0.is_finite() && a.1.is_finite()
            }
            PathEl::QuadTo(c, a) => {
                let (c, a) = (p(c), p(a));
                pb.quad_to(c, a.0, a.1);
                a.0.is_finite() && a.1.is_finite() && c.0.is_finite() && c.1.is_finite()
            }
            PathEl::CurveTo(c1, c2, a) => {
                let (c1, c2, a) = (p(c1), p(c2), p(a));
                pb.cubic_to(c1, c2, a.0, a.1);
                [c1.0, c1.1, c2.0, c2.1, a.0, a.1]
                    .iter()
                    .all(|v| v.is_finite())
            }
            PathEl::ClosePath => {
                pb.close();
                true
            }
        };
        if !ok {
            return Vec::new();
        }
    }
    pb.build()
        .into_iter()
        .filter(|s| !s.nodes.is_empty())
        .collect()
}

/// Splits subpaths into groups that each fit one shape (subpath and node caps); a single
/// subpath over the node cap is cut into open pieces.
pub(crate) fn split_parts(parts: Vec<SubPath>) -> Vec<Vec<SubPath>> {
    let mut out = Vec::new();
    let mut cur: Vec<SubPath> = Vec::new();
    let mut nodes = 0;
    for mut sp in parts {
        while sp.nodes.len() > SHAPE_NODES {
            let rest = sp.nodes.split_off(SHAPE_NODES - 1);
            let mut head = SubPath {
                nodes: std::mem::take(&mut sp.nodes),
                closed: false,
            };
            // The next piece starts where this one ends.
            if let Some(first) = rest.first() {
                head.nodes.push(*first);
            }
            out.push(vec![head]);
            sp.nodes = rest;
        }
        if cur.len() >= SHAPE_SUBPATHS || nodes + sp.nodes.len() > SHAPE_NODES {
            out.push(std::mem::take(&mut cur));
            nodes = 0;
        }
        nodes += sp.nodes.len();
        cur.push(sp);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A path that is one axis-aligned rectangle, as that rectangle.
pub(crate) fn path_rect(path: &BezPath) -> Option<Rect> {
    let mut pts = Vec::new();
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push(p),
            PathEl::ClosePath => {}
            _ => return None,
        }
    }
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    if pts.len() != 4 {
        return None;
    }
    let r = Rect::from_points(pts[0], pts[2]);
    let on = |p: Point| {
        ((p.x - r.x0).abs() < 1e-3 || (p.x - r.x1).abs() < 1e-3)
            && ((p.y - r.y0).abs() < 1e-3 || (p.y - r.y1).abs() < 1e-3)
    };
    (pts.iter().all(|p| on(*p)) && r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

/// The rectangle all items cover (strokes counted).
pub(crate) fn items_bounds(items: &[SvgItem]) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    let mut add = |r: Rect| {
        if r.is_finite() {
            acc = Some(acc.map_or(r, |a| a.union(r)));
        }
    };
    for it in items {
        match it {
            SvgItem::Shape(s) => {
                if let Some(r) = shape_bounds(&s.data) {
                    add(r);
                }
            }
            SvgItem::Group(g) => {
                if let Some(r) = items_bounds(&g.children) {
                    add(r);
                }
            }
            SvgItem::Picture(p) => match p.to_page {
                Some(c) => {
                    let t = Affine::new(c.map(f64::from));
                    add(t.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(p.w), f64::from(p.h))));
                }
                None => add(Rect::new(
                    f64::from(p.x),
                    f64::from(p.y),
                    f64::from(p.x) + f64::from(p.w),
                    f64::from(p.y) + f64::from(p.h),
                )),
            },
            SvgItem::Text(t) => {
                if let Some(r) = items_bounds(&t.outlines) {
                    add(r);
                }
            }
            SvgItem::Fill { .. } => add(Rect::new(-1e9, -1e9, 1e9, 1e9)),
            SvgItem::Instance(i) => {
                if let Some(r) = items_bounds(&i.copies) {
                    add(r);
                }
            }
        }
    }
    acc
}

pub(crate) fn shape_bounds(d: &VectorData) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for sp in &d.paths {
        for n in &sp.nodes {
            for (x, y) in std::iter::once((n.x, n.y)).chain(n.h_in).chain(n.h_out) {
                let p = Rect::new(f64::from(x), f64::from(y), f64::from(x), f64::from(y));
                r = Some(r.map_or(p, |a| a.union(p)));
            }
        }
    }
    let pad = d.stroke.as_ref().map_or(0.0, |s| f64::from(s.width) * 2.0);
    r.map(|r| r.inflate(pad, pad))
}

/// How much of each pixel of a `w` x `h` window at (`x`, `y`) the path covers, 0..=255.
pub(crate) fn coverage(
    path: &BezPath,
    even_odd: bool,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    use resvg::tiny_skia;
    let mut pb = tiny_skia::PathBuilder::new();
    let f = |p: Point| (p.x as f32, p.y as f32);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                let a = f(a);
                pb.move_to(a.0, a.1);
            }
            PathEl::LineTo(a) => {
                let a = f(a);
                pb.line_to(a.0, a.1);
            }
            PathEl::QuadTo(c, a) => {
                let (c, a) = (f(c), f(a));
                pb.quad_to(c.0, c.1, a.0, a.1);
            }
            PathEl::CurveTo(c1, c2, a) => {
                let (c1, c2, a) = (f(c1), f(c2), f(a));
                pb.cubic_to(c1.0, c1.1, c2.0, c2.1, a.0, a.1);
            }
            PathEl::ClosePath => pb.close(),
        }
    }
    let p = pb.finish()?;
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(0, 0, 0, 255);
    paint.anti_alias = true;
    let rule = if even_odd {
        tiny_skia::FillRule::EvenOdd
    } else {
        tiny_skia::FillRule::Winding
    };
    pm.fill_path(
        &p,
        &paint,
        rule,
        tiny_skia::Transform::from_translate(-(x as f32), -(y as f32)),
        None,
    );
    Some(pm.pixels().iter().map(|c| c.alpha()).collect())
}

/// Font families to look for, from a PostScript name like `ABCDEF+DejaVuSans-BoldOblique`,
/// and whether the name says bold or italic. Names of the standard PDF fonts are matched to
/// common installed families with the same letter widths.
pub(crate) fn families_of(ps: Option<&str>) -> (Vec<String>, bool, bool) {
    let Some(ps) = ps else {
        return (Vec::new(), false, false);
    };
    let ps: String = ps.chars().filter(|c| !c.is_control()).take(120).collect();
    // A subset tag: six capital letters and a plus sign.
    let ps = match ps.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => {
            rest.to_string()
        }
        _ => ps,
    };
    let (base, style) = match ps.split_once(['-', ',']) {
        Some((b, s)) => (b.to_string(), s.to_ascii_lowercase()),
        None => (ps.clone(), String::new()),
    };
    let lower = ps.to_ascii_lowercase();
    let bold = style.contains("bold")
        || style.contains("black")
        || style.contains("heavy")
        || style.contains("semibold")
        || lower.ends_with("bold");
    let italic = style.contains("italic") || style.contains("oblique") || lower.ends_with("italic");
    let mut out = Vec::new();
    let std = |names: &[&str]| names.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let b = base.to_ascii_lowercase();
    if b == "helvetica" || b == "arial" || b == "arialmt" {
        out.extend(std(&[
            "Helvetica",
            "Arial",
            "Liberation Sans",
            "Nimbus Sans",
            "Nimbus Sans L",
            "TeX Gyre Heros",
        ]));
    } else if b.starts_with("times") {
        out.extend(std(&[
            "Times New Roman",
            "Times",
            "Liberation Serif",
            "Nimbus Roman",
            "Nimbus Roman No9 L",
            "TeX Gyre Termes",
        ]));
    } else if b.starts_with("courier") {
        out.extend(std(&[
            "Courier New",
            "Courier",
            "Liberation Mono",
            "Nimbus Mono PS",
            "Nimbus Mono L",
            "TeX Gyre Cursor",
        ]));
    } else {
        out.push(base.clone());
        // Names often end in the maker's suffix: ArialMT, TimesNewRomanPSMT.
        for suffix in ["PSMT", "MT", "PS"] {
            if let Some(s) = base.strip_suffix(suffix)
                && !s.is_empty()
            {
                out.push(s.to_string());
                break;
            }
        }
    }
    out.dedup();
    (out, bold, italic)
}

/// One glyph as the interpreter gave it.
struct GlyphInfo {
    /// From the glyph's outline units (1000 per em) to the canvas.
    t: Affine,
    outline: BezPath,
    text: Option<String>,
    font_key: u128,
    families: Vec<String>,
    bold: bool,
    italic: bool,
    /// The solid colour (None for a gradient or pattern: those lines stay outlines).
    colour: Option<[u8; 4]>,
    fill: Paint,
    blend: BlendMode,
    /// In outline units.
    advance: Option<f64>,
    vertical: bool,
}

impl GlyphInfo {
    fn origin(&self) -> Point {
        self.t * Point::ORIGIN
    }

    /// Font size on the canvas (length of one em upwards).
    fn size(&self) -> f64 {
        (self.t * Point::new(0.0, 1000.0) - self.origin()).hypot()
    }

    /// Unit direction of the baseline.
    fn dir(&self) -> (f64, f64) {
        let v = self.t * Point::new(1000.0, 0.0) - self.origin();
        let l = v.hypot().max(1e-9);
        (v.x / l, v.y / l)
    }

    /// Whether the glyph is drawn as plain upright letters a text layer can show: not mirrored,
    /// stretched or slanted.
    fn plain(&self) -> bool {
        let o = self.origin();
        let x = self.t * Point::new(1000.0, 0.0) - o;
        let y = self.t * Point::new(0.0, 1000.0) - o;
        let (lx, ly) = (x.hypot(), y.hypot());
        if lx < 1e-6 || ly < 1e-6 {
            return false;
        }
        // Text space has y up, the canvas y down: an unmirrored glyph has a negative cross
        // product here.
        let cross = x.x * y.y - x.y * y.x;
        let dot = (x.x * y.x + x.y * y.y) / (lx * ly);
        cross < 0.0 && dot.abs() < 0.02 && (lx / ly - 1.0).abs() < 0.02 && !self.vertical
    }
}

/// A text line being collected.
struct Line {
    first: GlyphInfo,
    text: String,
    editable: bool,
    outlines: BezPath,
    /// Where the next glyph is expected (the end of the last glyph's advance).
    end: Point,
    size: f64,
    dir: (f64, f64),
    glyphs: usize,
}

impl Line {
    fn start(g: GlyphInfo) -> Self {
        let size = g.size();
        let dir = g.dir();
        let mut l = Self {
            text: String::new(),
            editable: g.plain() && g.colour.is_some() && !g.families.is_empty(),
            outlines: BezPath::new(),
            end: g.origin(),
            size,
            dir,
            glyphs: 0,
            first: GlyphInfo {
                t: g.t,
                outline: BezPath::new(),
                text: None,
                font_key: g.font_key,
                families: g.families.clone(),
                bold: g.bold,
                italic: g.italic,
                colour: g.colour,
                fill: g.fill.clone(),
                blend: g.blend,
                advance: None,
                vertical: g.vertical,
            },
        };
        l.add(g);
        l
    }

    /// Whether `g` continues this line: same font, size, colour and direction, on the baseline,
    /// close after the last glyph.
    fn takes(&self, g: &GlyphInfo) -> bool {
        if g.font_key != self.first.font_key
            || g.colour != self.first.colour
            || g.blend != self.first.blend
            || g.fill != self.first.fill
            || g.vertical != self.first.vertical
            || self.glyphs > 2000
            || self.outlines.elements().len() > 60_000
        {
            return false;
        }
        let size = g.size();
        if (size - self.size).abs() > self.size * 0.01 + 1e-6 {
            return false;
        }
        let d = g.dir();
        if (d.0 - self.dir.0).abs() > 0.01 || (d.1 - self.dir.1).abs() > 0.01 {
            return false;
        }
        let o = g.origin();
        let (vx, vy) = (o.x - self.end.x, o.y - self.end.y);
        let along = vx * self.dir.0 + vy * self.dir.1;
        let across = -vx * self.dir.1 + vy * self.dir.0;
        across.abs() < self.size * 0.05 && along > -self.size * 0.3 && along < self.size * 1.5
    }

    fn add(&mut self, g: GlyphInfo) {
        let o = g.origin();
        if self.glyphs > 0 {
            let (vx, vy) = (o.x - self.end.x, o.y - self.end.y);
            let along = vx * self.dir.0 + vy * self.dir.1;
            // A gap of a fifth of an em or more is a word space the PDF left out.
            if along > self.size * 0.2
                && !self.text.ends_with(' ')
                && g.text.as_deref() != Some(" ")
            {
                self.text.push(' ');
            }
        }
        match &g.text {
            Some(s) if !s.chars().any(|c| c.is_control() && c != '\t') => self.text.push_str(s),
            _ => self.editable = false,
        }
        for el in g.outline.elements() {
            self.outlines.push(g.t * *el);
        }
        let adv = g.advance.unwrap_or(500.0);
        self.end = g.t * Point::new(adv, 0.0);
        self.glyphs += 1;
    }

    /// The line as items: a text (with its outlines to fall back on) or only the outlines.
    fn finish(self) -> Vec<SvgItem> {
        let outline_shapes = || -> Vec<SvgItem> {
            let parts = subpaths(&self.outlines, Affine::IDENTITY);
            if parts.is_empty() {
                return Vec::new();
            }
            let name = {
                let w: String = self.text.trim().chars().take(30).collect();
                if w.is_empty() {
                    "Text outlines".to_string()
                } else {
                    w
                }
            };
            split_parts(parts)
                .into_iter()
                .map(|paths| {
                    SvgItem::Shape(SvgShape {
                        name: name.clone(),
                        id: String::new(),
                        data: VectorData {
                            paths,
                            fill: Some(self.first.fill.clone()),
                            stroke: None,
                            fill_rule: FillRule::NonZero,
                            ..VectorData::default()
                        },
                        opacity: 1.0,
                        blend: self.first.blend,
                        drawn: None,
                    })
                })
                .collect()
        };
        let text = self.text.trim_end().to_string();
        let lead = text.len() - text.trim_start().len();
        if !self.editable || text.trim().is_empty() || lead > 0 {
            return outline_shapes();
        }
        let Some(colour) = self.first.colour else {
            return outline_shapes();
        };
        let o = self.first.origin();
        let (c, s) = self.dir;
        let data = TextData {
            text: text.clone(),
            family: self.first.families.first().cloned().unwrap_or_default(),
            bold: self.first.bold,
            italic: self.first.italic,
            size: self.size as f32,
            color: colour,
            ..TextData::default()
        };
        let outlines = outline_shapes();
        let name: String = text.chars().take(30).collect();
        vec![SvgItem::Text(SvgText {
            name,
            chunks: vec![SvgTextChunk {
                data,
                families: vec![self.first.families.clone()],
                at: (0.0, 0.0),
                anchor: SvgAnchor::Start,
                scale: 1.0,
                path_ref: None,
            }],
            to_page: [
                c as f32, s as f32, -s as f32, c as f32, o.x as f32, o.y as f32,
            ],
            outlines,
        })]
    }
}

/// A gradient for an axial or radial shading (its colour function sampled into stops), or
/// `None` for the other kinds.
fn shading_paint(sp: &hayro_interpret::pattern::ShadingPattern) -> Option<Paint> {
    let ShadingType::RadialAxial {
        coords,
        domain,
        function,
        axial,
        ..
    } = &*sp.shading.shading_type
    else {
        return None;
    };
    let m = sp.matrix;
    if !m.as_coeffs().iter().all(|v| v.is_finite()) || m.determinant().abs() < 1e-12 {
        return None;
    }
    let cs = &sp.shading.color_space;
    let n = function.num_outputs().clamp(1, 8);
    let mut stops = Vec::new();
    const STEPS: usize = 16;
    for i in 0..STEPS {
        let t = i as f32 / (STEPS - 1) as f32;
        let input = domain[0] + (domain[1] - domain[0]) * t;
        let mut out = [0.0f32; 8];
        function.eval(&[input], &mut out[..n])?;
        let c = cs.to_rgba(&out[..n], sp.opacity.clamp(0.0, 1.0)).to_rgba8();
        stops.push(GradientStop { pos: t, color: c });
    }
    // Drop stops that lie on the line between their neighbours (within one code).
    let mut kept: Vec<GradientStop> = Vec::new();
    for (i, s) in stops.iter().enumerate() {
        if i > 0 && i + 1 < stops.len() {
            let (a, b) = (kept[kept.len() - 1], stops[i + 1]);
            let f = (s.pos - a.pos) / (b.pos - a.pos).max(1e-6);
            let on = (0..4).all(|k| {
                let lerp =
                    f32::from(a.color[k]) + (f32::from(b.color[k]) - f32::from(a.color[k])) * f;
                (lerp - f32::from(s.color[k])).abs() <= 1.0
            });
            if on {
                continue;
            }
        }
        kept.push(*s);
    }
    let [x0, y0, a2, a3, a4, a5] = coords.map(f64::from);
    if *axial {
        let (x1, y1) = (a2, a3);
        let d = (x1 - x0, y1 - y0);
        let dd = d.0 * d.0 + d.1 * d.1;
        if dd < 1e-12 {
            return None;
        }
        // t(p) = dot(M^-1 p - p0, d) / |d|^2 is affine in canvas p: t = dot(p, g) + c.
        let inv = m.inverse();
        let [ia, ib, ic, id, _, _] = inv.as_coeffs();
        // M^-1 p = (ia x + ic y + e, ib x + id y + f): the gradient of t.
        let g = ((ia * d.0 + ib * d.1) / dd, (ic * d.0 + id * d.1) / dd);
        let gg = g.0 * g.0 + g.1 * g.1;
        if gg < 1e-18 {
            return None;
        }
        let from = m * Point::new(x0, y0);
        let to = Point::new(from.x + g.0 / gg, from.y + g.1 / gg);
        Some(Paint::Linear {
            from: (from.x as f32, from.y as f32),
            to: (to.x as f32, to.y as f32),
            stops: kept,
            spread: Spread::Pad,
        })
    } else {
        let (r0, x1, y1, r1) = (a2, a3, a4, a5);
        if r1 <= 1e-9 || !r1.is_finite() {
            return None;
        }
        // An inner circle of radius r0 is approximated by starting the stops further out.
        let start = (r0 / r1).clamp(0.0, 0.99) as f32;
        let stops = kept
            .into_iter()
            .map(|s| GradientStop {
                pos: start + s.pos * (1.0 - start),
                color: s.color,
            })
            .collect();
        let c = m * Point::new(x1, y1);
        let k = stretch(m);
        Some(Paint::Radial {
            center: (c.x as f32, c.y as f32),
            radius: (r1 * k) as f32,
            stops,
            spread: Spread::Pad,
            warp: Some(RadialWarp {
                matrix: m.as_coeffs().map(|v| v as f32),
                center: (x1 as f32, y1 as f32),
                focus: (x0 as f32, y0 as f32),
                radius: r1 as f32,
            }),
        })
    }
}

/// One colour standing for a shading the program cannot keep as a gradient.
fn shading_colour(sp: &hayro_interpret::pattern::ShadingPattern) -> [u8; 4] {
    let cs = &sp.shading.color_space;
    let op = sp.opacity.clamp(0.0, 1.0);
    let n = usize::from(cs.num_components()).clamp(1, 8);
    let mut out = [0.0f32; 8];
    match &*sp.shading.shading_type {
        ShadingType::FunctionBased {
            domain, function, ..
        } => {
            let mid = [(domain[0] + domain[1]) / 2.0, (domain[2] + domain[3]) / 2.0];
            let k = function.num_outputs().clamp(1, 8);
            if function.eval(&mid, &mut out[..k]).is_some() {
                return cs.to_rgba(&out[..k], op).to_rgba8();
            }
        }
        ShadingType::TriangleMesh {
            triangles,
            function,
        } => {
            if let Some(v) = triangles.first().map(|t| &t.vertices[0]) {
                return colour_of(cs, &v.colors, function.as_ref(), op, n);
            }
        }
        ShadingType::PatchMesh { patches, function } => {
            if let Some(c) = patches.first().map(|p| &p.colors[0][0]) {
                return colour_of(cs, c, function.as_ref(), op, n);
            }
        }
        _ => {}
    }
    [128, 128, 128, 255]
}

fn colour_of(
    cs: &hayro_interpret::color::ColorSpace,
    c: &[f32],
    f: Option<&hayro_interpret::shading::ShadingFunction>,
    op: f32,
    n: usize,
) -> [u8; 4] {
    let mut out = [0.0f32; 8];
    match f {
        Some(f) => {
            let k = f.num_outputs().clamp(1, 8);
            if c.is_empty() || f.eval(&c[..1], &mut out[..k]).is_none() {
                return [128, 128, 128, 255];
            }
            cs.to_rgba(&out[..k], op).to_rgba8()
        }
        None => cs.to_rgba(&c[..c.len().min(n)], op).to_rgba8(),
    }
}

#[cfg(test)]
mod tests;

/// A decoded picture: RGBA bytes, width, height and the decoder's scale factors.
type Decoded = (Vec<u8>, u32, u32, (f32, f32));

mod preview;
pub use preview::first_page as thumbnail;
