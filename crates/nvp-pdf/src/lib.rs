//! PDF export. Every page of the document (its artboards, or the whole canvas) becomes a PDF page
//! made of what each layer can be written as without losing anything: text as glyph outlines
//! (sharp at any size), shapes as paths with solid or gradient fills and strokes, pictures as
//! images with their own transparency. Layers that mix with what is below them in a way PDF
//! cannot express as separate objects (blend modes, masks, adjustments, filters) are flattened
//! together with everything beneath them into one picture, so the page always looks like the
//! document.
//!
//! Pages have a TrimBox (the page), a BleedBox (with the bleed, when asked for) and optional crop
//! marks; the file can carry a title, an author and a bookmark for every page.
//!
//! Colour can be written as RGB, grey or CMYK (through a CMYK ICC profile); spot colours become
//! Separation colour spaces, shapes can overprint, layers can carry links. The file can follow
//! the mechanics of PDF/X-1a:2003, PDF/X-4 or PDF/A-2b (see `standard.rs`; nothing here is
//! certified by a validator). `preflight` lists what stands in the way of a chosen setup.

mod colour;
mod docflight;
mod draw;
mod fonts;
mod impose;
mod page;
mod pic;
mod preflight;
mod standard;

pub use docflight::{DocIssue, FontLicence, IssueKind, UsedFont, document_preflight, used_fonts};
pub use preflight::{Issue, Severity, preflight};

use nvp_core::{Document, IccData};
use nvp_text::FontLibrary;
use pdf_writer::types::NumberingStyle;
use pdf_writer::types::PageLayout;
use pdf_writer::writers::PageLabel;
use pdf_writer::{Finish, Pdf, Ref, TextStr};

/// The colours the file is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfColour {
    /// sRGB values as the document has them (DeviceRGB).
    #[default]
    Rgb,
    /// One grey channel (DeviceGray), luminance in linear light.
    Gray,
    /// Ink amounts (DeviceCMYK) through the output profile: `PdfOptions::output_profile`, else
    /// the document's CMYK profile.
    Cmyk,
}

impl PdfColour {
    pub const ALL: [PdfColour; 3] = [PdfColour::Rgb, PdfColour::Gray, PdfColour::Cmyk];

    pub fn label(self) -> &'static str {
        match self {
            PdfColour::Rgb => "RGB",
            PdfColour::Gray => "Grey",
            PdfColour::Cmyk => "CMYK",
        }
    }
}

/// A standard whose rules the file follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfStandard {
    #[default]
    None,
    /// PDF/X-1a:2003 (ISO 15930-4): PDF 1.4, CMYK/grey/spot only, no transparency.
    X1a,
    /// PDF/X-4 (ISO 15930-7): PDF 1.6, CMYK/grey/spot, transparency kept, XMP metadata.
    X4,
    /// PDF/A-2b (ISO 19005-2, level B): PDF 1.7 for archiving, everything embedded.
    A2b,
}

impl PdfStandard {
    pub const ALL: [PdfStandard; 4] = [
        PdfStandard::None,
        PdfStandard::X1a,
        PdfStandard::X4,
        PdfStandard::A2b,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PdfStandard::None => "None",
            PdfStandard::X1a => "PDF/X-1a:2003",
            PdfStandard::X4 => "PDF/X-4",
            PdfStandard::A2b => "PDF/A-2b",
        }
    }

    pub fn is_x(self) -> bool {
        matches!(self, PdfStandard::X1a | PdfStandard::X4)
    }
}

/// What the export should do.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfOptions {
    /// Resolution of the flattened pictures (those made where layers cannot be written
    /// separately), in dots per inch; `None` keeps the document's own resolution.
    pub raster_dpi: Option<f32>,
    /// JPEG quality 1..=100 for pictures without transparency, `None` for lossless.
    pub jpeg_quality: Option<u8>,
    /// Include each page's bleed (the part outside the page) and mark it as the BleedBox.
    pub bleed: bool,
    /// Draw crop marks outside the bleed (the media box grows to hold them).
    pub crop_marks: bool,
    pub title: String,
    pub author: String,
    /// A bookmark per page, named like the page.
    pub bookmarks: bool,
    pub colour: PdfColour,
    pub standard: PdfStandard,
    /// The CMYK profile to convert to (and to name as the output intent); `None` = the
    /// document's CMYK profile.
    pub output_profile: Option<IccData>,
    /// Lay the pages out on printer sheets (spreads, 2-up, booklet) instead of one per page.
    pub impose: Option<nvp_core::Imposition>,
}

impl Default for PdfOptions {
    fn default() -> Self {
        Self {
            raster_dpi: None,
            jpeg_quality: None,
            bleed: false,
            crop_marks: false,
            title: String::new(),
            author: String::new(),
            bookmarks: true,
            colour: PdfColour::Rgb,
            standard: PdfStandard::None,
            output_profile: None,
            impose: None,
        }
    }
}

impl PdfOptions {
    /// The CMYK profile the export uses: the chosen one, else the document's.
    pub fn cmyk_profile<'a>(&'a self, doc: &'a Document) -> Option<&'a IccData> {
        self.output_profile.as_ref().or(doc.colour().cmyk.as_ref())
    }
}

/// What happened, for the user to read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PdfReport {
    pub pages: usize,
    /// Things that were written differently from how they look in the program (a layer turned
    /// into a picture, say).
    pub notes: Vec<String>,
}

#[derive(Debug)]
pub enum PdfError {
    Io(std::io::Error),
    /// A page is too large to draw as a picture.
    TooBig(String),
    /// The chosen colour or standard cannot be met; the reasons (from `preflight`).
    Refused(Vec<String>),
}

impl std::fmt::Display for PdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PdfError::Io(e) => write!(f, "{e}"),
            PdfError::TooBig(m) => write!(f, "{m}"),
            PdfError::Refused(why) => write!(f, "Not exported: {}", why.join("; ")),
        }
    }
}

impl std::error::Error for PdfError {}

impl From<std::io::Error> for PdfError {
    fn from(e: std::io::Error) -> Self {
        PdfError::Io(e)
    }
}

/// Counts out the object numbers of the file.
pub(crate) struct Refs(i32);

impl Refs {
    pub(crate) fn next(&mut self) -> Ref {
        self.0 += 1;
        Ref::new(self.0)
    }
}

/// The whole file.
pub(crate) struct Ctx<'a> {
    pub pdf: Pdf,
    pub refs: Refs,
    pub doc: &'a Document,
    pub fonts: &'a FontLibrary,
    pub opts: &'a PdfOptions,
    pub book: fonts::FontBook,
    pub notes: Vec<String>,
    /// Problems found while writing (fonts that cannot be embedded, flattening for X-1a ...).
    pub issues: Vec<Issue>,
    pub space: colour::Space,
    /// Separation colour spaces made so far: ink name and the object.
    pub spots: Vec<(String, Ref)>,
    /// Every page's object, made before the pages so links can point to any page.
    pub page_ids: Vec<Ref>,
    /// Set when transparency had to be left out where the standard forbids it (a safety net;
    /// the page planning should make it impossible).
    pub dropped_transparency: bool,
    /// Where the pages of the document being written start in `page_ids` (merged files).
    pub page_base: usize,
    /// Write every page as a form XObject for the sheets of an imposed file.
    pub form_mode: bool,
    /// The forms made in form mode: object and size in points.
    pub forms: Vec<(Ref, f32, f32)>,
}

impl Ctx<'_> {
    /// Notes each kind of remark once.
    pub(crate) fn note(&mut self, text: String) {
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    /// Records an issue once.
    pub(crate) fn issue(&mut self, severity: Severity, text: String) {
        if !self.issues.iter().any(|i| i.text == text) {
            self.issues.push(Issue { severity, text });
        }
    }

    /// Whether transparency may be written (PDF/X-1a forbids it).
    pub(crate) fn transparency_allowed(&self) -> bool {
        self.opts.standard != PdfStandard::X1a
    }
}

/// The pages the document has: its artboards, or the canvas as one page.
fn pages(doc: &Document) -> Vec<nvp_core::Artboard> {
    if doc.artboards().is_empty() {
        let (w, h) = doc.canvas_size();
        vec![nvp_core::Artboard::new("Page 1", 0, 0, w, h)]
    } else {
        doc.artboards().to_vec()
    }
}

/// The colour space for the options, or why there is none.
fn space_for(doc: &Document, opts: &PdfOptions) -> Result<colour::Space, String> {
    Ok(match opts.colour {
        PdfColour::Rgb => colour::Space::Rgb,
        PdfColour::Gray => colour::Space::Gray,
        PdfColour::Cmyk => {
            let icc = opts.cmyk_profile(doc).ok_or(
                "CMYK output needs a CMYK profile: give the document one (Document > Colour Mode) or choose a profile file",
            )?;
            colour::Space::cmyk(&icc.bytes, doc.colour().intent)
                .map_err(|e| format!("the CMYK profile \"{}\" cannot be used: {e}", icc.name))?
        }
    })
}

/// Writes the file and gathers what preflight reports; errors in the issues mean the file does
/// not meet the chosen standard and must not be used.
pub(crate) fn build(
    doc: &Document,
    fonts: &FontLibrary,
    opts: &PdfOptions,
) -> Result<(Vec<u8>, PdfReport, Vec<Issue>), PdfError> {
    build_many(&[doc], fonts, opts)
}

/// One file from several documents: their pages follow each other (the first document's colour
/// setup, title and standard apply to the whole file).
pub(crate) fn build_many(
    docs: &[&Document],
    fonts: &FontLibrary,
    opts: &PdfOptions,
) -> Result<(Vec<u8>, PdfReport, Vec<Issue>), PdfError> {
    let Some(&doc) = docs.first() else {
        return Err(PdfError::Refused(vec!["There is nothing to write".into()]));
    };
    let space = space_for(doc, opts).map_err(|e| PdfError::Refused(vec![e]))?;
    let lists: Vec<Vec<nvp_core::Artboard>> = docs.iter().map(|d| pages(d)).collect();
    let list: Vec<nvp_core::Artboard> = lists.iter().flatten().cloned().collect();
    let imposing = opts.impose;
    let mut ctx = Ctx {
        pdf: Pdf::new(),
        refs: Refs(0),
        doc,
        fonts,
        opts,
        book: fonts::FontBook::default(),
        notes: Vec::new(),
        issues: Vec::new(),
        space,
        spots: Vec::new(),
        page_ids: Vec::new(),
        dropped_transparency: false,
        page_base: 0,
        form_mode: imposing.is_some(),
        forms: Vec::new(),
    };
    let catalog = ctx.refs.next();
    let tree = ctx.refs.next();
    let info = ctx.refs.next();
    ctx.page_ids = list.iter().map(|_| ctx.refs.next()).collect();
    let mut base = 0;
    for (k, l) in lists.iter().enumerate() {
        ctx.doc = docs[k];
        ctx.page_base = base;
        for (i, a) in l.iter().enumerate() {
            page::write_page(&mut ctx, tree, base + i, a)?;
        }
        base += l.len();
    }
    ctx.doc = doc;
    let mut page_ids = ctx.page_ids.clone();
    let mut sheet_count = None;
    if let Some(imp) = imposing {
        page_ids = impose::write_sheets(&mut ctx, tree, &imp);
        sheet_count = Some(page_ids.len());
    }
    ctx.pdf
        .pages(tree)
        .kids(page_ids.iter().copied())
        .count(page_ids.len() as i32);

    fonts::write_all(&mut ctx);

    // Bookmarks.
    let outline =
        (opts.bookmarks && !list.is_empty() && imposing.is_none()).then(|| ctx.refs.next());
    if let Some(root) = outline {
        let items: Vec<Ref> = list.iter().map(|_| ctx.refs.next()).collect();
        ctx.pdf
            .outline(root)
            .first(items[0])
            .last(items[items.len() - 1])
            .count(items.len() as i32);
        for (i, a) in list.iter().enumerate() {
            let mut item = ctx.pdf.outline_item(items[i]);
            item.parent(root).title(TextStr(&a.name));
            if i > 0 {
                item.prev(items[i - 1]);
            }
            if i + 1 < items.len() {
                item.next(items[i + 1]);
            }
            item.dest().page(page_ids[i]).fit();
            item.finish();
        }
    }
    // Page labels: where the numbering starts anew, in its own style.
    let mut starts: Vec<(i32, Ref, nvp_core::NumStyle, u32)> = Vec::new();
    let mut at = 0;
    let mut label_base = 0;
    for l in &lists {
        for (i, a) in l.iter().enumerate() {
            let (style, start) = match a.section {
                Some(s) => (s.style, s.start),
                None if i == 0 => (nvp_core::NumStyle::Arabic, 1),
                None => continue,
            };
            starts.push(((label_base + i) as i32, ctx.refs.next(), style, start));
            at += 1;
        }
        label_base += l.len();
    }
    if imposing.is_some() {
        starts.clear();
        at = 0;
    }
    if at == 0 {
        starts.push((0, ctx.refs.next(), nvp_core::NumStyle::Arabic, 1));
    }
    for (_, id, style, start) in &starts {
        let mut l = ctx.pdf.indirect(*id).start::<PageLabel>();
        l.style(match style {
            nvp_core::NumStyle::Arabic => NumberingStyle::Arabic,
            nvp_core::NumStyle::LowerRoman => NumberingStyle::LowerRoman,
            nvp_core::NumStyle::UpperRoman => NumberingStyle::UpperRoman,
            nvp_core::NumStyle::LowerAlpha => NumberingStyle::LowerAlpha,
            nvp_core::NumStyle::UpperAlpha => NumberingStyle::UpperAlpha,
        })
        .offset(*start as i32);
        l.finish();
    }
    // The standard's parts: output intent, XMP metadata, file version and identifier.
    let meta = standard::prepare(&mut ctx, sheet_count.unwrap_or(list.len()));
    let mut cat = ctx.pdf.catalog(catalog);
    cat.pages(tree);
    {
        let mut labels = cat.page_labels();
        let mut nums = labels.nums();
        for (i, id, _, _) in &starts {
            nums.insert(*i, *id);
        }
    }
    if doc.facing() && imposing.is_none() {
        // The first page stands alone on the right, like a book.
        cat.page_layout(PageLayout::TwoPageRight);
    }
    if let Some(root) = outline {
        cat.outlines(root);
    }
    standard::catalog_entries(&mut cat, &meta);
    cat.finish();
    let mut di = ctx.pdf.document_info(info);
    di.producer(TextStr(standard::PRODUCER));
    standard::info_entries(&mut di, &meta, opts);
    di.finish();
    let report = PdfReport {
        pages: sheet_count.unwrap_or(list.len()),
        notes: ctx.notes.clone(),
    };
    if ctx.dropped_transparency {
        ctx.issue(
            Severity::Error,
            "Some transparency could not be flattened and was left out (PDF/X-1a allows none)"
                .into(),
        );
    }
    let issues = std::mem::take(&mut ctx.issues);
    let mut pdf = ctx.pdf;
    standard::finish_file(&mut pdf, &meta);
    Ok((pdf.finish(), report, issues))
}

/// The PDF file for `doc`. Refused (with the reasons) when the chosen colour or standard cannot
/// be met; warnings from preflight are added to the report's notes.
pub fn pdf_bytes(
    doc: &Document,
    fonts: &FontLibrary,
    opts: &PdfOptions,
) -> Result<(Vec<u8>, PdfReport), PdfError> {
    pdf_bytes_many(&[doc], fonts, opts)
}

/// One PDF file from several documents (a data merge: one document per record): their pages
/// follow each other. Colour, standard, title and output profile come from the first document
/// and `opts`. With `opts.impose` the pages of all documents go onto printer sheets together.
pub fn pdf_bytes_many(
    docs: &[&Document],
    fonts: &FontLibrary,
    opts: &PdfOptions,
) -> Result<(Vec<u8>, PdfReport), PdfError> {
    if docs.is_empty() {
        return Err(PdfError::Refused(vec!["There is nothing to write".into()]));
    }
    let mut static_issues = Vec::new();
    for d in docs {
        for i in preflight::static_checks(d, opts) {
            if !static_issues.contains(&i) {
                static_issues.push(i);
            }
        }
    }
    let errors: Vec<String> = static_issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.text.clone())
        .collect();
    if !errors.is_empty() {
        return Err(PdfError::Refused(errors));
    }
    let (bytes, mut report, issues) = build_many(docs, fonts, opts)?;
    let errors: Vec<String> = issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.text.clone())
        .collect();
    if !errors.is_empty() {
        return Err(PdfError::Refused(errors));
    }
    for i in static_issues.iter().chain(issues.iter()) {
        if !report.notes.contains(&i.text) {
            report.notes.push(i.text.clone());
        }
    }
    Ok((bytes, report))
}

/// Writes the PDF file for `doc` to `path`.
pub fn write_pdf(
    path: &std::path::Path,
    doc: &Document,
    fonts: &FontLibrary,
    opts: &PdfOptions,
) -> Result<PdfReport, PdfError> {
    let (bytes, report) = pdf_bytes(doc, fonts, opts)?;
    // Written next to the target first, flushed and renamed (`nvp_core::atomicfile`), so a failed
    // export never damages an existing file and never leaves its temporary file behind.
    nvp_core::atomicfile::write_bytes(path, &bytes)?;
    Ok(report)
}
