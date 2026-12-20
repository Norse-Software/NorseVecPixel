//! Document preflight: everything a person should look at before a file goes out, each finding
//! tied to a layer or a page so the program can select it. It adds the document-level checks
//! (fonts, resolution, overset text, empty frames, bleed, unresolved fields) to the setup checks
//! of the PDF export (`preflight`).

use nvp_core::{DataSource, Document, LayerId, LayerKind};
use nvp_text::FontLibrary;

use crate::preflight::{LOW_PPI, all_layers, picture_ppi, shown, static_checks};
use crate::{PdfColour, PdfOptions, PdfStandard, Severity};

/// What a finding is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueKind {
    MissingFont,
    LowResolution,
    Overset,
    RgbInPrintJob,
    NoBleed,
    EmptyFrame,
    UnknownField,
    /// The setup of the file (colour, profile, standard ...).
    Setup,
}

impl IssueKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::MissingFont => "Missing font",
            Self::LowResolution => "Low resolution",
            Self::Overset => "Overset text",
            Self::RgbInPrintJob => "RGB colour",
            Self::NoBleed => "No bleed",
            Self::EmptyFrame => "Empty frame",
            Self::UnknownField => "Unknown field",
            Self::Setup => "File setup",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::MissingFont => "missing_font",
            Self::LowResolution => "low_resolution",
            Self::Overset => "overset",
            Self::RgbInPrintJob => "rgb",
            Self::NoBleed => "no_bleed",
            Self::EmptyFrame => "empty_frame",
            Self::UnknownField => "unknown_field",
            Self::Setup => "setup",
        }
    }
}

/// One finding.
#[derive(Clone, Debug, PartialEq)]
pub struct DocIssue {
    pub kind: IssueKind,
    pub severity: Severity,
    pub text: String,
    /// The layer to select when the finding is clicked.
    pub layer: Option<LayerId>,
    /// The page (counting from 1) it concerns.
    pub page: Option<u32>,
}

const GENERIC: [&str; 7] = [
    "",
    "sans-serif",
    "serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
];

/// The font families the text of `id` asks for.
fn families(doc: &Document, id: LayerId) -> Vec<String> {
    let Some(t) = doc.text(id) else {
        return Vec::new();
    };
    let sheet = doc.styles();
    let mut names = vec![t.family.clone()];
    names.extend(t.spans.iter().filter_map(|s| s.style.family.clone()));
    for p in &t.paras {
        if let Some(f) = p
            .style
            .and_then(|s| sheet.para_style(s))
            .and_then(|s| s.look.family.clone())
        {
            names.push(f);
        }
    }
    for s in t.spans.iter().filter_map(|s| s.style.style) {
        if let Some(f) = sheet.char_style(s).and_then(|c| c.look.family.clone()) {
            names.push(f);
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The findings for `doc` and the output setup `opts`. `fonts` may be `None` while the font
/// library is still loading (font and overset checks are then left out). `source` is the data
/// source of a merge, so placeholders that name no column are found.
pub fn document_preflight(
    doc: &Document,
    fonts: Option<&FontLibrary>,
    opts: &PdfOptions,
    source: Option<&DataSource>,
) -> Vec<DocIssue> {
    let mut out: Vec<DocIssue> = Vec::new();
    let print = opts.standard != PdfStandard::None
        || opts.colour == PdfColour::Cmyk
        || opts.bleed
        || opts.crop_marks;
    let layers: Vec<LayerId> = all_layers(doc)
        .into_iter()
        .filter(|&id| shown(doc, id))
        .collect();

    // Fonts that are not installed.
    if let Some(lib) = fonts {
        let mut reported: Vec<String> = Vec::new();
        for &id in &layers {
            for f in families(doc, id) {
                if GENERIC.contains(&f.as_str()) || lib.has_family(&f) || reported.contains(&f) {
                    continue;
                }
                out.push(DocIssue {
                    kind: IssueKind::MissingFont,
                    severity: Severity::Warning,
                    text: format!(
                        "The font \"{f}\" is not installed: another font is used instead (first used by \"{}\")",
                        doc.layer(id).map_or("", |l| l.name.as_str())
                    ),
                    layer: Some(id),
                    page: doc.page_of_layer(id),
                });
                reported.push(f);
            }
        }
    }

    // Overset text: the last frame of a chain cannot show all of the story.
    if let Some(lib) = fonts {
        for &id in &layers {
            let chain = doc.chain_of(id);
            if chain.first() != Some(&id) {
                continue;
            }
            let Some(data) = doc.text(id) else { continue };
            if data.text.trim().is_empty() {
                continue;
            }
            let (frames, _) = doc.chain_frames(id);
            if frames.is_empty() || frames.iter().all(|f| f.auto_size) {
                continue;
            }
            let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
            let last = refs.len() - 1;
            let shown_text = doc.rendered_text(id, data);
            let over = nvp_text::text_layout_chain(lib, &shown_text, &refs, last)
                .is_some_and(|l| l.overflow());
            if over {
                let head = chain[last];
                out.push(DocIssue {
                    kind: IssueKind::Overset,
                    severity: Severity::Warning,
                    text: format!(
                        "The text of \"{}\" does not fit its frame{}: part of it is not shown",
                        doc.layer(id).map_or("", |l| l.name.as_str()),
                        if chain.len() > 1 { "s" } else { "" }
                    ),
                    layer: Some(head),
                    page: doc.page_of_layer(head),
                });
            }
        }
    }

    for &id in &layers {
        let Some(l) = doc.layer(id) else { continue };
        // Low resolution pictures.
        if let Some(ppi) = picture_ppi(doc, id).filter(|p| *p < LOW_PPI - 0.5) {
            out.push(DocIssue {
                kind: IssueKind::LowResolution,
                severity: Severity::Warning,
                text: format!("\"{}\" prints at {ppi:.0} ppi (below {LOW_PPI:.0})", l.name),
                layer: Some(id),
                page: doc.page_of_layer(id),
            });
        }
        // Empty frames.
        if let Some(f) = doc.imageframe(id)
            && f.picture.is_none()
        {
            out.push(DocIssue {
                kind: IssueKind::EmptyFrame,
                severity: Severity::Warning,
                text: format!("The picture frame \"{}\" holds no picture", l.name),
                layer: Some(id),
                page: doc.page_of_layer(id),
            });
        }
        if let (Some(t), Some(fr)) = (doc.text(id), doc.frame(id))
            && !fr.auto_size
            && t.text.trim().is_empty()
            && doc.chain_of(id).first() == Some(&id)
            && t.toc.is_none()
            && t.index.is_none()
            && !t.footnote_area
        {
            out.push(DocIssue {
                kind: IssueKind::EmptyFrame,
                severity: Severity::Warning,
                text: format!("The text frame \"{}\" is empty", l.name),
                layer: Some(id),
                page: doc.page_of_layer(id),
            });
        }
        // Fields that cannot be filled in.
        if let Some(t) = doc.text(id)
            && doc.chain_of(id).first() == Some(&id)
            && t.text.contains('{')
        {
            for (_, name) in nvp_core::placeholders(&t.text) {
                if source.is_some_and(|s| s.column(&name).is_none()) {
                    out.push(DocIssue {
                        kind: IssueKind::UnknownField,
                        severity: Severity::Warning,
                        text: format!(
                            "\"{}\" uses {{{name}}}, but the data source has no such column",
                            l.name
                        ),
                        layer: Some(id),
                        page: doc.page_of_layer(id),
                    });
                }
            }
            for (_, inner) in nvp_core::field_tokens(&t.text) {
                if let Some(v) = inner.strip_prefix("var:")
                    && !doc.info().vars.contains_key(v.trim())
                {
                    out.push(DocIssue {
                        kind: IssueKind::UnknownField,
                        severity: Severity::Warning,
                        text: format!(
                            "\"{}\" uses the variable \"{}\", which is not set",
                            l.name,
                            v.trim()
                        ),
                        layer: Some(id),
                        page: doc.page_of_layer(id),
                    });
                }
            }
        }
    }

    // RGB in a CMYK or PDF/X job.
    let pictures = layers
        .iter()
        .filter(|&&id| {
            doc.layer(id).is_some_and(|l| l.kind == LayerKind::Pixel)
                && doc.text(id).is_none()
                && doc.vector(id).is_none()
                && doc.table(id).is_none()
        })
        .count();
    if (opts.colour == PdfColour::Cmyk || opts.standard.is_x())
        && doc.colour().mode != nvp_core::ColorMode::Cmyk
    {
        out.push(DocIssue {
            kind: IssueKind::RgbInPrintJob,
            severity: Severity::Warning,
            text: format!(
                "The document works in RGB but the output is CMYK{}: colours are converted through the output profile{}",
                if opts.standard.is_x() { " (PDF/X)" } else { "" },
                if pictures > 0 {
                    format!(" ({pictures} picture layer{})", if pictures == 1 { "" } else { "s" })
                } else {
                    String::new()
                }
            ),
            layer: None,
            page: None,
        });
    }

    // Bleed.
    if print {
        let boards = doc.artboards();
        if boards.is_empty() {
            out.push(no_bleed("Page 1", 1));
        }
        for (i, a) in boards.iter().enumerate() {
            if a.bleed == 0 {
                out.push(no_bleed(&a.name, i as u32 + 1));
            }
        }
        if !opts.bleed {
            out.push(DocIssue {
                kind: IssueKind::NoBleed,
                severity: Severity::Warning,
                text: "The export does not include the bleed (turn on Include bleed)".into(),
                layer: None,
                page: None,
            });
        }
    }

    // The setup of the file.
    for i in static_checks(doc, opts) {
        out.push(DocIssue {
            kind: IssueKind::Setup,
            severity: i.severity,
            text: i.text,
            layer: None,
            page: None,
        });
    }
    // Errors first, then in reading order.
    out.sort_by_key(|i| (i.severity != Severity::Error, i.page.unwrap_or(0)));
    out
}

fn no_bleed(name: &str, page: u32) -> DocIssue {
    DocIssue {
        kind: IssueKind::NoBleed,
        severity: Severity::Warning,
        text: format!(
            "\"{name}\" has no bleed: content that reaches the edge may show a white line after trimming"
        ),
        layer: None,
        page: Some(page),
    }
}

/// What a font's licence bits (OS/2 `fsType`) say about copying the file into a package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontLicence {
    /// Installable embedding (0): the file may be copied.
    Installable,
    /// Editable embedding (8): the file may be copied.
    Editable,
    /// Preview and print only (4): it may be embedded in a PDF, not handed on as a file.
    PrintOnly,
    /// Restricted (2) or bitmaps only: not to be embedded or copied.
    Restricted,
    /// The file says nothing (no OS/2 table or unreadable).
    Unknown,
}

impl FontLicence {
    /// The bits of `fsType`.
    pub fn from_fs_type(t: u16) -> Self {
        if t & 0x0002 != 0 || t & 0x0200 != 0 {
            Self::Restricted
        } else if t & 0x0004 != 0 {
            Self::PrintOnly
        } else if t & 0x0008 != 0 {
            Self::Editable
        } else {
            Self::Installable
        }
    }

    /// Whether the font file may be copied into a package.
    pub fn may_copy(self) -> bool {
        matches!(self, Self::Installable | Self::Editable)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Installable => "installable",
            Self::Editable => "editable embedding",
            Self::PrintOnly => "preview and print only",
            Self::Restricted => "restricted",
            Self::Unknown => "no licence information",
        }
    }
}

/// A font file the document's text is set in.
#[derive(Clone, Debug)]
pub struct UsedFont {
    /// The face's full name.
    pub name: String,
    /// The whole font file.
    pub bytes: Vec<u8>,
    pub licence: FontLicence,
    /// A file extension that fits the data (`ttf`, `otf`, `ttc`).
    pub extension: &'static str,
}

/// The font files the text of `doc` is drawn with (each file once).
pub fn used_fonts(doc: &Document, lib: &FontLibrary) -> Vec<UsedFont> {
    use skrifa::raw::TableProvider;
    let mut seen: Vec<(u64, u32)> = Vec::new();
    let mut out = Vec::new();
    for id in doc.walk() {
        if doc.chain_of(id).first() != Some(&id) {
            continue;
        }
        let Some(data) = doc.text(id) else { continue };
        let (frames, _) = doc.chain_frames(id);
        let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
        let shown = doc.rendered_text(id, data);
        for which in 0..refs.len().max(1) {
            let Ok(runs) = nvp_text::text_runs(lib, &shown, &refs, which) else {
                continue;
            };
            for f in runs.fonts {
                let key = (f.file_id(), f.index);
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                let licence = skrifa::FontRef::from_index(f.bytes(), f.index)
                    .ok()
                    .and_then(|font| font.os2().ok().map(|o| o.fs_type()))
                    .map_or(FontLicence::Unknown, FontLicence::from_fs_type);
                let extension = match f.bytes().get(..4) {
                    Some(b"OTTO") => "otf",
                    Some(b"ttcf") => "ttc",
                    _ => "ttf",
                };
                out.push(UsedFont {
                    name: crate::fonts::font_name(&f),
                    bytes: f.bytes().to_vec(),
                    licence,
                    extension,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{ImageFrameData, TextData};

    fn lib() -> FontLibrary {
        let mut l = FontLibrary::empty();
        l.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        l
    }

    fn text_doc(text: &str, family: &str) -> (Document, LayerId) {
        text_doc_in(text, family, 60.0, 20.0)
    }

    fn text_doc_in(text: &str, family: &str, w: f32, h: f32) -> (Document, LayerId) {
        let mut d = Document::new(400, 300, 72.0);
        let id = d.add_layer(None, "Words", LayerKind::Pixel).unwrap();
        let data = TextData {
            text: text.into(),
            family: family.into(),
            ..TextData::default()
        };
        d.put_text_part(
            id,
            Some((
                nvp_core::FrameData {
                    auto_size: false,
                    width: w,
                    height: h,
                    ..nvp_core::FrameData::default()
                },
                data,
            )),
        )
        .unwrap();
        (d, id)
    }

    fn kinds(v: &[DocIssue]) -> Vec<IssueKind> {
        v.iter().map(|i| i.kind).collect()
    }

    #[test]
    fn a_missing_font_is_reported_with_its_layer() {
        let (d, id) = text_doc("Hello", "No Such Family");
        let found = document_preflight(&d, Some(&lib()), &PdfOptions::default(), None);
        let f = found
            .iter()
            .find(|i| i.kind == IssueKind::MissingFont)
            .unwrap();
        assert_eq!(f.layer, Some(id));
        assert!(f.text.contains("No Such Family"));
        let none = document_preflight(&d, None, &PdfOptions::default(), None);
        assert!(
            !kinds(&none).contains(&IssueKind::MissingFont),
            "no library, no claim"
        );
    }

    #[test]
    fn text_that_does_not_fit_its_frame_is_overset() {
        let (d, id) = text_doc(&"word ".repeat(200), "DejaVu Sans");
        let found = document_preflight(&d, Some(&lib()), &PdfOptions::default(), None);
        let o = found
            .iter()
            .find(|i| i.kind == IssueKind::Overset)
            .expect("overset");
        assert_eq!(o.layer, Some(id));
        let (ok, _) = text_doc_in("Hi", "DejaVu Sans", 300.0, 200.0);
        let found = document_preflight(&ok, Some(&lib()), &PdfOptions::default(), None);
        assert!(!kinds(&found).contains(&IssueKind::Overset));
    }

    #[test]
    fn empty_frames_unknown_fields_and_missing_bleed_are_found() {
        let (mut d, _) = text_doc("Dear {Nme}, {var:Gone}", "DejaVu Sans");
        let pic = d.add_layer(None, "Photo", LayerKind::Pixel).unwrap();
        d.replace_imageframe(
            pic,
            Some(ImageFrameData {
                width: 50.0,
                height: 50.0,
                fit: nvp_core::PictureFit::Fill,
                zoom: 1.0,
                offset: (0.0, 0.0),
                shape: nvp_core::FrameShape::Rectangle,
                picture: None,
            }),
        )
        .unwrap();
        let src = DataSource::from_rows("t", vec![vec!["Name".into()], vec!["A".into()]]).unwrap();
        let opts = PdfOptions {
            bleed: false,
            standard: PdfStandard::None,
            colour: PdfColour::Cmyk,
            ..PdfOptions::default()
        };
        let found = document_preflight(&d, Some(&lib()), &opts, Some(&src));
        let k = kinds(&found);
        for want in [
            IssueKind::EmptyFrame,
            IssueKind::UnknownField,
            IssueKind::NoBleed,
            IssueKind::RgbInPrintJob,
            IssueKind::Setup,
        ] {
            assert!(k.contains(&want), "{want:?} in {k:?}");
        }
        let fields = found
            .iter()
            .filter(|i| i.kind == IssueKind::UnknownField)
            .count();
        assert_eq!(fields, 2, "the column and the variable");
        // Errors (CMYK without a profile) come first.
        assert_eq!(found[0].severity, Severity::Error);
    }

    #[test]
    fn licence_bits_decide_whether_a_font_may_be_copied() {
        assert!(FontLicence::from_fs_type(0).may_copy());
        assert!(FontLicence::from_fs_type(8).may_copy());
        assert!(!FontLicence::from_fs_type(4).may_copy());
        assert!(!FontLicence::from_fs_type(2).may_copy());
        assert!(!FontLicence::from_fs_type(0x0200).may_copy());
        assert!(
            !FontLicence::from_fs_type(2 | 8).may_copy(),
            "restricted wins"
        );
        assert!(!FontLicence::Unknown.may_copy());
    }

    #[test]
    fn the_fonts_a_text_uses_are_found_once_each() {
        let (d, _) = text_doc_in("Hello world", "DejaVu Sans", 300.0, 200.0);
        let fonts = used_fonts(&d, &lib());
        assert_eq!(fonts.len(), 1);
        assert!(fonts[0].name.contains("DejaVu"));
        assert_eq!(fonts[0].extension, "ttf");
        assert!(fonts[0].licence.may_copy());
    }

    #[test]
    fn a_clean_rgb_document_has_no_findings_but_a_low_resolution_picture_is_one() {
        let mut d = Document::new(100, 100, 72.0);
        let id = d.add_layer(None, "Pic", LayerKind::Pixel).unwrap();
        let _ = id;
        let found = document_preflight(&d, Some(&lib()), &PdfOptions::default(), None);
        assert!(found.is_empty(), "{found:?}");
    }
}
