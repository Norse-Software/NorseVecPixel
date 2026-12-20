//! Preflight: what stands in the way of the chosen colour and standard, before a file is
//! written. Errors stop the export; warnings say what will be changed or may print badly.

use nvp_core::{Document, LayerId, LayerKind};
use nvp_text::FontLibrary;

use crate::{PdfColour, PdfOptions, PdfStandard};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The file cannot meet the chosen setup; the export refuses.
    Error,
    /// The file is written, but something is changed or may print badly.
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub text: String,
}

impl Issue {
    fn error(text: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            text: text.into(),
        }
    }

    fn warning(text: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            text: text.into(),
        }
    }
}

/// Pictures printed below this resolution are reported.
pub const LOW_PPI: f32 = 150.0;

/// Whether the layer and every group around it are visible.
pub(crate) fn shown(doc: &Document, id: LayerId) -> bool {
    let mut at = Some(id);
    while let Some(i) = at {
        let Some(l) = doc.layer(i) else { return false };
        if !l.visible {
            return false;
        }
        at = l.parent;
    }
    true
}

/// Every layer, depth first.
pub(crate) fn all_layers(doc: &Document) -> Vec<LayerId> {
    fn walk(doc: &Document, ids: &[LayerId], out: &mut Vec<LayerId>) {
        for &id in ids {
            out.push(id);
            if let Some(l) = doc.layer(id) {
                walk(doc, &l.children, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.roots(), &mut out);
    out
}

/// The ICC major version (byte 8 of the header).
fn icc_major(bytes: &[u8]) -> Option<u8> {
    bytes.get(8).copied()
}

/// Checks that need no drawing: colour, profiles, links, overprint, resolution.
pub(crate) fn static_checks(doc: &Document, opts: &PdfOptions) -> Vec<Issue> {
    let mut out = Vec::new();
    let std = opts.standard;
    let profile = opts.cmyk_profile(doc);
    let print = std != PdfStandard::None || opts.colour == PdfColour::Cmyk;
    if std.is_x() && opts.colour == PdfColour::Rgb {
        out.push(Issue::error(format!(
            "{} needs CMYK or grey colour: choose Colour CMYK (or Grey)",
            std.label()
        )));
    }
    let needs_cmyk_profile = opts.colour == PdfColour::Cmyk || std.is_x();
    if needs_cmyk_profile {
        match profile {
            None => out.push(Issue::error(
                "No CMYK output profile: give the document one (Document > Colour Mode) or choose a profile file",
            )),
            Some(p) => match nvp_color::icc::describe_profile(&p.bytes) {
                Ok((_, nvp_color::icc::ProfileKind::Cmyk)) => {
                    if let Err(e) = crate::colour::Space::cmyk(&p.bytes, doc.colour().intent) {
                        out.push(Issue::error(format!(
                            "The CMYK profile \"{}\" cannot be used: {e}",
                            p.name
                        )));
                    }
                    if std == PdfStandard::X1a && icc_major(&p.bytes).is_some_and(|v| v >= 4) {
                        out.push(Issue::error(format!(
                            "PDF/X-1a (PDF 1.4) can only carry a version 2 ICC profile; \"{}\" is version 4: use PDF/X-4 or another profile",
                            p.name
                        )));
                    }
                }
                Ok(_) => out.push(Issue::error(format!(
                    "\"{}\" is not a CMYK profile",
                    p.name
                ))),
                Err(e) => out.push(Issue::error(format!(
                    "The profile \"{}\" cannot be read: {e}",
                    p.name
                ))),
            },
        }
    }
    if opts.colour == PdfColour::Cmyk
        && let Some(p) = profile
    {
        out.push(Issue::warning(format!(
            "RGB colours and pictures are converted to CMYK through \"{}\"",
            p.name
        )));
    }
    if std == PdfStandard::None && opts.colour == PdfColour::Cmyk {
        out.push(Issue::warning(
            "No standard chosen: the file names no output intent (choose PDF/X-4 for print)",
        ));
    }
    let layers: Vec<LayerId> = all_layers(doc)
        .into_iter()
        .filter(|&id| shown(doc, id))
        .collect();
    let pages = if doc.artboards().is_empty() {
        1
    } else {
        doc.artboards().len()
    };
    let mut links = 0;
    for &id in &layers {
        let Some(l) = doc.layer(id) else { continue };
        if let Some(link) = l.link.as_deref() {
            links += 1;
            if let Some(nvp_core::Link::Page(n)) = nvp_core::Link::parse(link)
                && n as usize > pages
            {
                out.push(Issue::warning(format!(
                    "Layer \"{}\" links to page {n}, but the document has {pages}: the link is left out",
                    l.name
                )));
            }
        }
        if doc.vector(id).is_some_and(|v| v.overprint) && opts.colour != PdfColour::Cmyk {
            out.push(Issue::warning(format!(
                "Layer \"{}\" overprints, which only shows in CMYK output",
                l.name
            )));
        }
        if print {
            let ppi = picture_ppi(doc, id);
            if let Some(ppi) = ppi.filter(|p| *p < LOW_PPI - 0.5) {
                out.push(Issue::warning(format!(
                    "Layer \"{}\" prints at {ppi:.0} ppi (below {LOW_PPI:.0})",
                    l.name
                )));
            }
        }
    }
    if links > 0 && std.is_x() {
        out.push(Issue::warning(format!(
            "{} allows no links on the page: {links} link{} left out",
            std.label(),
            if links == 1 { " is" } else { "s are" }
        )));
    }
    if print && opts.raster_dpi.is_some_and(|d| d < LOW_PPI) {
        out.push(Issue::warning(format!(
            "Flattened pictures are made at {:.0} dpi (below {LOW_PPI:.0})",
            opts.raster_dpi.unwrap_or(0.0)
        )));
    }
    out
}

/// The resolution a picture layer prints at (pixels per inch on the page), or `None` for layers
/// that are drawn from their settings (text, shapes, tables) or hold no picture.
pub(crate) fn picture_ppi(doc: &Document, id: LayerId) -> Option<f32> {
    let l = doc.layer(id)?;
    if !matches!(l.kind, LayerKind::Pixel | LayerKind::Embedded)
        || doc.text(id).is_some()
        || doc.vector(id).is_some()
        || doc.table(id).is_some()
    {
        return None;
    }
    let place = doc.display_transform(id);
    let t = match doc.imageframe(id) {
        // The picture lands in the frame's own pixels (not in a sharper display picture).
        Some(f) => f.picture_transform()?.then(doc.effective_transform(id)),
        None => {
            doc.pixels(id)?.content_bounds()?;
            place
        }
    };
    let k = t.determinant().abs().sqrt();
    (k > 1e-6).then(|| (doc.dpi as f32) / k)
}

/// Everything that stands in the way of `opts` for `doc`: the checks above, and what writing the
/// file finds (fonts that cannot be embedded, layers flattened for PDF/X-1a ...). The file itself
/// is made in memory and thrown away, so this takes as long as an export.
pub fn preflight(doc: &Document, fonts: &FontLibrary, opts: &PdfOptions) -> Vec<Issue> {
    let mut out = static_checks(doc, opts);
    if out.iter().any(|i| i.severity == Severity::Error) {
        return out;
    }
    match crate::build(doc, fonts, opts) {
        Ok((_, _, issues)) => {
            for i in issues {
                if !out.contains(&i) {
                    out.push(i);
                }
            }
        }
        Err(e) => out.push(Issue::error(e.to_string())),
    }
    out
}
