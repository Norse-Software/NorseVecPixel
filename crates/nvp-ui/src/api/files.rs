//! Files: open, save, export, place and close. Every path must lie inside one of the folders
//! the user allows for agents (Preferences > Agents; the Pictures folder by default). Links are
//! resolved first, so a link cannot lead out of those folders. Overwriting an existing file
//! needs `overwrite: true`, and closing a document with unsaved changes needs `discard: true`.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const PATH: Param = Param::req(
    "path",
    Ty::Str,
    "Absolute path of the file, inside an allowed folder (see file_folders).",
);
const PDF_PAGE: Param = Param::opt(
    "page",
    Ty::Int {
        min: 1,
        max: 100_000,
    },
    "PDF only: the page to take, from 1 (default: all pages).",
);
const PDF_DPI: Param = Param::opt(
    "dpi",
    Ty::Num {
        min: 18.0,
        max: 1200.0,
    },
    "PDF only: pixels per inch of the canvas (default 96).",
);
const INPUT_SPACE: Param = Param::opt(
    "input_space",
    Ty::Enum(&["srgb_linear", "acescg", "rec2020_linear"]),
    "Floating-point files (EXR, HDR, 32-bit TIFF): the linear space their values are in. \
     Opened: it becomes the document's working space; placed: the values are converted into \
     the document's working space. Default: the preference (sRGB linear unless changed).",
);
const OUTPUT_TRANSFORM: Param = Param::opt(
    "output_transform",
    Ty::Enum(&["view", "none", "standard", "filmic", "rec709", "pq"]),
    "32-bit documents, display-referred pictures (all but EXR, HDR and float TIFF): `view` \
     (default) writes the picture through the document's view transform as the screen shows \
     it (pq writes the HDR10 signal: use a 16-bit PNG); `none` writes the linear values \
     clipped by the sRGB curve as before; a transform name uses that transform with the \
     document's working space, exposure and gamma. Float files always hold the working values.",
);
const PDF_IMPOSE: Param = Param::opt(
    "pdf_impose",
    Ty::Enum(&["none", "spreads", "two_up", "booklet"]),
    "PDF: lay the pages out on printer sheets: spreads (reading pairs, the first page alone on \
     the right), two_up (pages in order, two to a sheet side) or booklet (saddle stitch: the \
     page count is rounded up to a multiple of four with blanks, sheets nested). Default none.",
);
const PDF_IMPOSE_GAP: Param = Param::opt(
    "pdf_impose_gap",
    Ty::Num {
        min: 0.0,
        max: 200.0,
    },
    "PDF imposition: space between the two pages of a sheet side, in points (default 0).",
);
const OVERWRITE: Param = Param::opt(
    "overwrite",
    Ty::Bool,
    "Replace the file if it exists. Default false.",
);

const PDF_COLOUR: Param = Param::opt(
    "pdf_colour",
    Ty::Enum(&["rgb", "gray", "cmyk"]),
    "PDF: the colours of the file. cmyk converts everything through the output profile \
     (pdf_profile, else the document's CMYK profile); gray writes one grey channel. Default rgb.",
);
const PDF_STANDARD: Param = Param::opt(
    "pdf_standard",
    Ty::Enum(&["none", "x1a", "x4", "a2b"]),
    "PDF: follow PDF/X-1a:2003, PDF/X-4 (both need cmyk or gray and a CMYK profile) or \
     PDF/A-2b. The export refuses when pdf_preflight finds an error. Default none.",
);
const PDF_PROFILE: Param = Param::opt(
    "pdf_profile",
    Ty::Str,
    "PDF: absolute path of a CMYK ICC profile to convert to and name as the output intent \
     (default: the document's CMYK profile).",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "file_folders",
        group: Group::Files,
        summary: "List the folders agents may read from and write to.",
        help: "Set in Preferences > Agents. Paths outside them are refused.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: file_folders,
    },
    Spec {
        name: "file_list",
        group: Group::Files,
        summary: "List the files and folders in an allowed folder.",
        help: "Names, kind (folder, document, picture, other) and size. At most 500 entries.",
        params: &[Param::req("path", Ty::Str, "Absolute path of the folder.")],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: file_list,
    },
    Spec {
        name: "file_open",
        group: Group::Files,
        summary: "Open a document (.nvp, .psd, .ora, .kra, .xcf, .svg, .pdf, .ai, .eps, .ps, .dxf) or a picture in a new tab.",
        help: "The opened document becomes the active one. Pictures with 16 or 32 bits keep \
               their depth. OpenRaster (.ora) files open with their layers, groups, opacity, \
               visibility and blend modes; KRA (.kra) and XCF (.xcf) files open with their layers, groups, \
               opacity, visibility, blend modes and layer masks (8 and 16 bits; what cannot \
               be read is listed in `notes`). An animated GIF, PNG (APNG) or WebP opens with one layer \
               per frame, bottom = first frame, each named with its delay (\"Frame 2 (80 ms)\"). \
               JPEG XL (.jxl) opens with 8 or 16 bits; AVIF cannot be opened (only written). \
               A PDF (or an .ai file saved with PDF compatibility) opens with one artboard per \
               page: paths become editable shapes, text becomes text layers where the font is \
               installed (letter outlines otherwise), pictures become pixel layers; `page` picks \
               one page (default: all pages, up to 300) and `dpi` the resolution (default 96). \
               Encrypted PDFs are refused. An EPS or PostScript file (also an .ai file saved \
               without PDF compatibility) is read by a restricted interpreter into editable \
               shapes and text lines on one page (no file or system operators run; pictures \
               are skipped); an ASCII DXF drawing opens with its layers as groups, blocks \
               expanded, curves as Beziers and text as text layers, sized by its units. \
               Import notes, if any, are returned.",
        params: &[PATH, PDF_PAGE, PDF_DPI, INPUT_SPACE],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: file_open,
    },
    Spec {
        name: "file_place",
        group: Group::Files,
        summary: "Add a picture file to the open document as a new layer.",
        help: "Works with PNG, JPEG, WebP, TIFF, GIF, JPEG XL, SVG, PDF, EPS and DXF (as editable \
               shapes in one group, scaled down to fit; `page` and `dpi` as for file_open); of an \
               animation only the first frame is placed. Goes into the selected picture frame \
               if one is selected.",
        params: &[PATH, PDF_PAGE, PDF_DPI, INPUT_SPACE],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: file_place,
    },
    Spec {
        name: "file_save",
        group: Group::Files,
        summary: "Save the document as a .nvp file.",
        help: "Without a path it saves to the file the document came from. A document that \
               was never saved needs a path.",
        params: &[
            Param::opt("path", Ty::Str, "Absolute path; .nvp is added if missing."),
            OVERWRITE,
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: file_save,
    },
    Spec {
        name: "file_export",
        group: Group::Files,
        summary: "Export the picture as PNG, JPEG, WebP, TIFF, GIF, AVIF, JPEG XL, SVG, PDF, PSD or OpenRaster, or the layers as an animated GIF/APNG.",
        help: "The format follows the extension. The result is the whole canvas as it looks \
               (layers, styles and masks included). SVG keeps shapes as shapes (.svgz = the same, gzip-compressed); PDF has one \
               page per artboard; PSD keeps layers, groups, masks and clipping, and \
               the result lists in `notes` what had to be drawn into pictures; OpenRaster (.ora) keeps \
               layers, groups, opacity, visibility and blend modes (masks are applied, adjustment \
               layers left out, as `notes` says). .hdr and .exr \
               are 32-bit floating point. .gif has 256 colours; .avif is lossy (quality = \
               the JPEG quality); .jxl is lossless, 8 or 16 bits. With animation: true a .gif \
               or .png (APNG) gets one frame per visible top-level layer, bottom first; a layer \
               whose name holds \"(80 ms)\" keeps that delay, the others get frame_delay. \
               Pictures (PNG, JPEG, WebP, TIFF, HDR, EXR, GIF, AVIF, JXL) are \
               composited and written in the background: the answer comes when the file is \
               written, and the program keeps drawing meanwhile.",
        params: &[
            PATH,
            Param::opt(
                "quality",
                Ty::Int { min: 1, max: 100 },
                "JPEG quality, default 92.",
            ),
            Param::opt(
                "bits",
                Ty::Int { min: 8, max: 32 },
                "8 or 16 bits per channel (PNG and TIFF), or 32 = floating point (TIFF); default \
                 the document's depth.",
            ),
            Param::opt(
                "profile",
                Ty::Enum(&["srgb", "display_p3", "adobe_rgb"]),
                "Pictures: the colour profile converted to and embedded (default srgb).",
            ),
            Param::opt(
                "output",
                Ty::Enum(&["rgb", "gray", "cmyk"]),
                "Pictures: colour channels. gray = one grey channel (PNG, TIFF, JPEG); cmyk = TIFF \
                 through the document's CMYK profile (doc_set_colour cmyk_profile). Default rgb.",
            ),
            Param::opt(
                "pdf_dpi",
                Ty::Num {
                    min: 36.0,
                    max: 2400.0,
                },
                "PDF: resolution of flattened pictures (default the document's).",
            ),
            Param::opt(
                "pdf_jpeg_quality",
                Ty::Int { min: 1, max: 100 },
                "PDF: JPEG quality for opaque pictures (default lossless).",
            ),
            Param::opt("pdf_bleed", Ty::Bool, "PDF: include each page's bleed."),
            Param::opt("pdf_crop_marks", Ty::Bool, "PDF: draw crop marks."),
            Param::opt(
                "pdf_bookmarks",
                Ty::Bool,
                "PDF: a bookmark per page (default true).",
            ),
            OUTPUT_TRANSFORM,
            PDF_COLOUR,
            PDF_STANDARD,
            PDF_PROFILE,
            PDF_IMPOSE,
            PDF_IMPOSE_GAP,
            Param::opt(
                "svg_embed_pictures",
                Ty::Bool,
                "SVG: embed pixel layers as PNG pictures. Default true; false leaves them out.",
            ),
            Param::opt(
                "svg_decimals",
                Ty::Int { min: 0, max: 6 },
                "SVG: digits after the decimal point in numbers, default 3.",
            ),
            Param::opt(
                "svg_include_hidden",
                Ty::Bool,
                "SVG: also write hidden layers (marked display=none). Default false.",
            ),
            Param::opt(
                "svg_animate",
                Ty::Bool,
                "SVG: animate with CSS keyframes (position, rotation, scale, skew, anchor, \
                 opacity and visibility of the timeline; other animated properties are written \
                 as they are at the start). Default false.",
            ),
            Param::opt(
                "indexed",
                Ty::Bool,
                "PNG only: write an indexed-colour file (8-bit palette with a transparency table) using the document palette (palette_set / palette_extract), or one cut from the picture when the document has none. Default false.",
            ),
            Param::opt(
                "indexed_colours",
                Ty::Int { min: 2, max: 256 },
                "With indexed and no document palette: how many colours to cut. Default 256.",
            ),
            Param::opt(
                "dither",
                Ty::Enum(&["none", "floyd_steinberg", "bayer"]),
                "With indexed: how rounding to the palette is spread. Default none.",
            ),
            Param::opt(
                "dither_strength",
                Ty::Int { min: 0, max: 100 },
                "With indexed and a dither: percent, default 100.",
            ),
            Param::opt(
                "dither_matrix",
                Ty::Int { min: 2, max: 8 },
                "With dither bayer: matrix size 2, 4 or 8 (default 4).",
            ),
            Param::opt(
                "animation",
                Ty::Bool,
                "GIF and PNG: write the visible top-level layers as the frames of an animation (PNG as APNG). Default false.",
            ),
            Param::opt(
                "frame_delay",
                Ty::Int {
                    min: 10,
                    max: 60_000,
                },
                "With animation: milliseconds per frame for layers whose name has no \"(N ms)\". Default 100.",
            ),
            Param::opt(
                "loops",
                Ty::Int { min: 0, max: 1000 },
                "With animation: how often it plays; 0 = forever (default).",
            ),
            OVERWRITE,
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: file_export,
    },
    Spec {
        name: "pdf_preflight",
        group: Group::Files,
        summary: "Check a PDF export before writing it: errors that stop it and warnings.",
        help: "Takes the same pdf_ settings as file_export and writes nothing. Errors (the \
               export would refuse): PDF/X with RGB colour, no or unusable CMYK profile, a \
               version 4 profile for PDF/X-1a, a font that cannot be embedded for a standard. \
               Warnings: RGB converted to CMYK, layers flattened for PDF/X-1a, pictures below \
               150 ppi, links left out of PDF/X, overprint without CMYK. It makes the file in \
               memory, so it takes as long as an export. No validator certifies the result.",
        params: &[
            Param::opt(
                "pdf_dpi",
                Ty::Num {
                    min: 36.0,
                    max: 2400.0,
                },
                "Resolution of flattened pictures (default the document's).",
            ),
            PDF_COLOUR,
            PDF_STANDARD,
            PDF_PROFILE,
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: pdf_preflight,
    },
    Spec {
        name: "file_close",
        group: Group::Files,
        summary: "Close the open document (its tab).",
        help: "Refused when there are unsaved changes, unless discard is true.",
        params: &[Param::opt(
            "discard",
            Ty::Bool,
            "Close even if there are unsaved changes. Default false.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: true,
        handler: file_close,
    },
];

/// Checks `raw` against the allowed folders and returns the path to use. For a file that may
/// not exist yet the folder it will be in must exist and be allowed.
pub(crate) fn check_path(ui: &Ui, raw: &str, must_exist: bool) -> Result<PathBuf, ApiError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(ApiError::new("the path is empty"));
    }
    let p = Path::new(raw);
    if !p.is_absolute() {
        return Err(ApiError::new(
            "give an absolute path (file_folders lists the allowed folders)",
        ));
    }
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(ApiError::new("a path with .. is not accepted"));
    }
    let real = if must_exist || p.exists() {
        p.canonicalize()
            .map_err(|e| ApiError::new(format!("cannot reach {raw}: {e}")))?
    } else {
        // `exists` follows links, so a link that points nowhere (or somewhere unreadable) lands
        // here; writing to it would create its target, which may lie outside the allowed folders.
        if p.symlink_metadata().is_ok() {
            return Err(ApiError::new(format!(
                "{raw} is a link to a file that does not exist; links are not followed for new files"
            )));
        }
        let parent = p
            .parent()
            .ok_or_else(|| ApiError::new("the path has no folder"))?;
        let name = p
            .file_name()
            .ok_or_else(|| ApiError::new("the path has no file name"))?;
        parent
            .canonicalize()
            .map_err(|_| ApiError::new(format!("the folder {} does not exist", parent.display())))?
            .join(name)
    };
    let allowed = super::allowed_dirs_for(ui);
    if allowed.is_empty() && ui.api.headless {
        return Err(ApiError::new(
            "no folder is open to agents: the operator starts the headless program with \
             --allow-dir <folder> to allow one",
        ));
    }
    let inside = allowed
        .iter()
        .filter_map(|d| d.canonicalize().ok())
        .any(|d| real.starts_with(&d));
    if !inside {
        let names: Vec<String> = allowed.iter().map(|d| d.display().to_string()).collect();
        return Err(ApiError::new(format!(
            "{raw} is outside the folders agents may use ({}). {}",
            names.join(", "),
            if ui.api.headless {
                "The operator allows folders with --allow-dir."
            } else {
                "The user can add folders in Preferences > Agents."
            }
        )));
    }
    Ok(real)
}

fn file_folders(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let dirs: Vec<String> = super::allowed_dirs_for(ui)
        .iter()
        .map(|d| d.display().to_string())
        .collect();
    Ok(Out::json(json!({"folders": dirs})))
}

fn file_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let dir = check_path(ui, a.text("path").unwrap_or(""), true)?;
    let read = std::fs::read_dir(&dir).map_err(|e| ApiError::new(e.to_string()))?;
    let mut items: Vec<(String, &'static str, u64)> = Vec::new();
    for entry in read.flatten().take(5000) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let meta = entry.metadata().ok();
        let size = meta.as_ref().map_or(0, |m| m.len());
        let kind = if meta.as_ref().is_some_and(|m| m.is_dir()) {
            "folder"
        } else {
            match Path::new(&name)
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .as_deref()
            {
                Some(
                    "nvp" | "psd" | "ora" | "kra" | "xcf" | "pdf" | "ai" | "eps" | "epsf" | "ps"
                    | "dxf",
                ) => "document",
                Some(e) if nvp_raw::is_raw_extension(e) => "raw",
                Some(
                    "png" | "jpg" | "jpeg" | "webp" | "tif" | "tiff" | "svg" | "svgz" | "hdr"
                    | "exr" | "gif" | "jxl" | "avif",
                ) => "picture",
                _ => "other",
            }
        };
        items.push((name, kind, size));
    }
    items.sort();
    let total = items.len();
    let list: Vec<_> = items
        .into_iter()
        .take(500)
        .map(|(n, k, s)| json!({"name": n, "kind": k, "bytes": s}))
        .collect();
    Ok(Out::json(
        json!({"folder": dir.display().to_string(), "entries": list, "total": total}),
    ))
}

/// The PDF options of a file_open or file_place call.
fn pdf_options(a: &Args) -> nvp_io::pdf_import::PdfOptions {
    nvp_io::pdf_import::PdfOptions {
        pages: match a.int("page") {
            Some(n) if n >= 1 => nvp_io::pdf_import::PageChoice::One(n as usize - 1),
            _ => nvp_io::pdf_import::PageChoice::All,
        },
        dpi: a
            .num("dpi")
            .map_or(nvp_io::pdf_import::DEFAULT_DPI, |d| d as f32),
    }
}

fn file_open(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), true)?;
    ui.import_notes.clear();
    ui.pdf_next = pdf_options(a);
    ui.float_input_once = a
        .text("input_space")
        .and_then(nvp_core::WorkingSpace::from_code);
    let r = ui.open_any(&path);
    ui.float_input_once = None;
    ui.pdf_next = nvp_io::pdf_import::PdfOptions::default();
    let msg = r.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "message": msg,
        "notes": ui.import_notes.clone(),
        "canvas": [ui.doc.canvas_size().0, ui.doc.canvas_size().1],
    })))
}

fn file_place(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), true)?;
    ui.message = None;
    let mut result = Err(String::new());
    ui.pdf_next = pdf_options(a);
    ui.float_input_once = a
        .text("input_space")
        .and_then(nvp_core::WorkingSpace::from_code);
    let run = ui.api_run(|ui| result = ui.place_file(&path));
    ui.float_input_once = None;
    ui.pdf_next = nvp_io::pdf_import::PdfOptions::default();
    run?;
    let msg = result.map_err(ApiError::new)?;
    Ok(Out::json(
        json!({"ok": true, "message": msg, "layer": ui.selected.map(|i| i.0.to_string())}),
    ))
}

fn file_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let overwrite = a.flag("overwrite").unwrap_or(false);
    let path = match a.text("path") {
        Some(p) => {
            // The extension is added before the check, so the file that is written is the one
            // that was checked (not a link of that name next to it).
            let named = if Path::new(p).extension().is_none() {
                format!("{p}.nvp")
            } else {
                p.to_string()
            };
            let path = check_path(ui, &named, false)?;
            if path.exists() && !overwrite && ui.current_path.as_deref() != Some(&path) {
                return Err(ApiError::new(format!(
                    "{} exists; pass overwrite: true to replace it",
                    path.display()
                )));
            }
            path
        }
        None => {
            let current = ui
                .current_path
                .clone()
                .ok_or_else(|| ApiError::new("this document has no file yet: give a path"))?;
            check_path(ui, &current.to_string_lossy(), false)?
        }
    };
    let msg = ui.save_nvp(path).map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "message": msg})))
}

/// The colour, standard and profile settings of a PDF export.
pub(super) fn pdf_colour_args(
    ui: &Ui,
    a: &Args,
    o: &mut nvp_pdf::PdfOptions,
) -> Result<(), ApiError> {
    use nvp_pdf::{PdfColour, PdfStandard};
    if let Some(c) = a.text("pdf_colour") {
        o.colour = match c {
            "gray" => PdfColour::Gray,
            "cmyk" => PdfColour::Cmyk,
            _ => PdfColour::Rgb,
        };
    }
    if let Some(s) = a.text("pdf_standard") {
        o.standard = match s {
            "x1a" => PdfStandard::X1a,
            "x4" => PdfStandard::X4,
            "a2b" => PdfStandard::A2b,
            _ => PdfStandard::None,
        };
    }
    if let Some(k) = a.text("pdf_impose") {
        o.impose = nvp_core::ImposeKind::from_id(k).map(|kind| {
            nvp_core::Imposition {
                kind,
                gap: a.num("pdf_impose_gap").unwrap_or(0.0) as f32,
                ..nvp_core::Imposition::default()
            }
            .sanitized()
        });
    }
    if let Some(p) = a.text("pdf_profile") {
        let path = check_path(ui, p, true)?;
        let meta = std::fs::metadata(&path).map_err(|e| ApiError::new(e.to_string()))?;
        if meta.len() > nvp_core::colour::MAX_PROFILE_BYTES as u64 {
            return Err(ApiError::new("the profile file is too large"));
        }
        let bytes = std::fs::read(&path).map_err(|e| ApiError::new(e.to_string()))?;
        let (name, kind) = nvp_color::icc::describe_profile(&bytes)
            .map_err(|e| ApiError::new(format!("the profile cannot be read: {e}")))?;
        if kind != nvp_color::icc::ProfileKind::Cmyk {
            return Err(ApiError::new(format!("\"{name}\" is not a CMYK profile")));
        }
        o.output_profile = nvp_core::IccData::new(&name, bytes);
    }
    Ok(())
}

fn pdf_preflight(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.finish_pending_edits();
    let keep = ui.pdf_options.clone();
    let mut o = keep.clone();
    if let Some(d) = a.num("pdf_dpi") {
        o.raster_dpi = Some(d as f32);
    }
    pdf_colour_args(ui, a, &mut o)?;
    ui.pdf_options = o;
    let r = ui.pdf_preflight();
    ui.pdf_options = keep;
    let issues = r.map_err(ApiError::new)?;
    let list: Vec<_> = issues
        .iter()
        .map(|i| {
            json!({
                "severity": match i.severity {
                    nvp_pdf::Severity::Error => "error",
                    nvp_pdf::Severity::Warning => "warning",
                },
                "text": i.text,
            })
        })
        .collect();
    let ok = !issues
        .iter()
        .any(|i| i.severity == nvp_pdf::Severity::Error);
    Ok(Out::json(json!({"ok": ok, "issues": list})))
}

fn file_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    ui.finish_pending_edits();
    if a.flag("animation").unwrap_or(false) {
        if !matches!(ext.as_str(), "gif" | "png" | "apng") {
            return Err(ApiError::new(
                "an animation is written as a .gif or .png (APNG) file",
            ));
        }
        let anim = nvp_io::animation::AnimExport {
            delay_ms: a
                .int("frame_delay")
                .map_or(nvp_io::animation::DEFAULT_DELAY_MS, |d| {
                    d.clamp(10, 60_000) as u32
                }),
            loops: a.int("loops").map_or(0, |l| l.clamp(0, 1000) as u16),
        };
        let msg = ui.export_animation(&path, &anim).map_err(ApiError::new)?;
        return Ok(Out::json(
            json!({"ok": true, "message": msg, "notes": Vec::<String>::new()}),
        ));
    }
    let mut notes: Vec<String> = Vec::new();
    let msg = match ext.as_str() {
        "psd" => {
            let doc = &ui.doc;
            notes = crate::guardio::write_layered("psd", &path, doc).map_err(ApiError::new)?;
            format!("Exported {} (PSD file)", path.display())
        }
        "ora" => {
            let doc = &ui.doc;
            notes = crate::guardio::write_layered("ora", &path, doc).map_err(ApiError::new)?;
            format!("Exported {} (OpenRaster file)", path.display())
        }
        "svg" | "svgz" => {
            let defaults = nvp_io::svg_shapes::SvgOptions::default();
            let opts = nvp_io::svg_shapes::SvgOptions {
                embed_pictures: a
                    .flag("svg_embed_pictures")
                    .unwrap_or(defaults.embed_pictures),
                decimals: a
                    .int("svg_decimals")
                    .map_or(defaults.decimals, |d| d.clamp(0, 6) as u8),
                include_hidden: a
                    .flag("svg_include_hidden")
                    .unwrap_or(defaults.include_hidden),
                animate: a.flag("svg_animate").unwrap_or(false),
            };
            let (doc, fonts) = (&ui.doc, ui.fonts.get());
            let notes = crate::guardio::write_part("export.svg", &path, |tmp| {
                nvp_io::svg_shapes::write_svg_fonts(tmp, doc, &opts, fonts)
            })
            .map_err(ApiError::new)?;
            format!("Exported {} ({})", path.display(), notes.join("; "))
        }
        "pdf" => {
            // The person's PDF options stay as they were; the agent's apply to this file only.
            let keep = ui.pdf_options.clone();
            let mut o = keep.clone();
            if let Some(d) = a.num("pdf_dpi") {
                o.raster_dpi = Some(d as f32);
            }
            if let Some(q) = a.int("pdf_jpeg_quality") {
                o.jpeg_quality = Some(q.clamp(1, 100) as u8);
            }
            if let Some(v) = a.flag("pdf_bleed") {
                o.bleed = v;
            }
            if let Some(v) = a.flag("pdf_crop_marks") {
                o.crop_marks = v;
            }
            if let Some(v) = a.flag("pdf_bookmarks") {
                o.bookmarks = v;
            }
            pdf_colour_args(ui, a, &mut o)?;
            ui.pdf_options = o;
            let r = ui.export_pdf(&path);
            ui.pdf_options = keep;
            r.map_err(ApiError::new)?
        }
        _ => {
            let options = picture_options(ui, a)?;
            let doc = ui.doc.clone();
            return Ok(Out::later_watched(move |watch| -> super::value::Finish {
                let (w, h) = doc.canvas_size();
                let Some(pixels) = nvp_raster::composite_document_watched(&doc, watch) else {
                    return super::value::stopped();
                };
                let written = crate::guardio::write_part("export.image", &path, |tmp| {
                    nvp_io::write_image_linear_with(tmp, w, h, &pixels, &options)
                });
                Box::new(move |_: &mut Ui| {
                    written.map_err(ApiError::new)?;
                    Ok(Out::json(json!({
                        "ok": true,
                        "message": format!("Exported {}", path.display()),
                        "notes": Vec::<String>::new(),
                    })))
                })
            }));
        }
    };
    Ok(Out::json(
        json!({"ok": true, "message": msg, "notes": notes}),
    ))
}

/// The export options of a picture file from the arguments.
fn picture_options(ui: &Ui, a: &Args) -> Result<nvp_io::ExportOptions, ApiError> {
    let mut options = nvp_io::ExportOptions::default();
    if let Some(q) = a.int("quality") {
        options.jpeg_quality = q.clamp(1, 100) as u8;
    }
    let deep = ui.doc.depth() != nvp_core::Depth::U8;
    match a.int("bits") {
        Some(8) => options.sixteen_bit = false,
        Some(16) => options.sixteen_bit = true,
        Some(32) => options.float32 = true,
        Some(b) => {
            return Err(ApiError::new(format!("bits must be 8, 16 or 32, not {b}")));
        }
        None => {
            options.sixteen_bit = deep;
            options.float32 = ui.doc.is_float();
        }
    }
    options.profile = match a.text("profile") {
        Some("display_p3") => nvp_color::icc::Profile::DisplayP3,
        Some("adobe_rgb") => nvp_color::icc::Profile::AdobeRgb,
        _ => nvp_color::icc::Profile::Srgb,
    };
    options.output = match a.text("output") {
        Some("gray") => nvp_io::Output::Gray,
        Some("cmyk") => {
            let c = ui.doc.colour();
            let icc = c.cmyk.as_ref().ok_or_else(|| {
                ApiError::new(
                    "the document has no CMYK profile: doc_set_colour with cmyk_profile first",
                )
            })?;
            nvp_io::Output::Cmyk {
                icc: icc.bytes.clone(),
                intent: c.intent,
            }
        }
        _ => nvp_io::Output::Rgb,
    };
    options.display = output_transform(ui, a.text("output_transform"));
    if a.flag("indexed").unwrap_or(false) {
        let kind = a
            .text("dither")
            .and_then(crate::indexedui::DitherKind::from_id)
            .unwrap_or(crate::indexedui::DitherKind::None);
        let s = crate::indexedui::QuantiseSettings {
            kind,
            strength: a
                .int("dither_strength")
                .map_or(100, |v| v.clamp(0, 100) as u8),
            bayer: a.int("dither_matrix").map_or(4, |v| v.clamp(2, 8) as u8),
            colours: a
                .int("indexed_colours")
                .map_or(256, |v| v.clamp(2, 256) as usize),
        };
        options.indexed = Some(nvp_io::IndexedExport {
            palette: (!ui.doc.palette().is_empty()).then(|| ui.doc.palette().clone()),
            colours: s.colours,
            dither: s.dither(),
        });
    }
    Ok(options)
}

/// The output transform of a display-referred picture of a 32-bit document (`output_transform`).
pub(crate) fn output_transform(ui: &Ui, word: Option<&str>) -> Option<nvp_core::SceneView> {
    let scene = ui.doc.scene()?;
    match word {
        None | Some("view") => ui.doc.scene_view(),
        Some("none") => None,
        Some(w) => {
            let mut s = scene;
            s.view.transform = nvp_core::ViewTransform::from_code(w)?;
            Some(s.view())
        }
    }
}

fn file_close(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if ui.is_dirty() && !a.flag("discard").unwrap_or(false) {
        return Err(ApiError::new(
            "the document has unsaved changes: file_save it first, or pass discard: true",
        ));
    }
    ui.close_tab();
    Ok(Out::ok("closed"))
}
