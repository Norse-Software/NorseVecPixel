//! Exporting every artboard (page) as a picture of its own.

use serde_json::json;

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[Spec {
    name: "file_export_artboards",
    group: Group::Files,
    summary: "Export every artboard as its own PNG, JPEG, WebP or TIFF file.",
    help: "path names the first file and decides the format and folder; each artboard becomes \
           <name>_<artboard name>.<ext> next to it. Without artboards the whole canvas is one \
           page. Artboards entirely off the canvas are skipped. Returns the files written.",
    params: &[
        Param::req(
            "path",
            Ty::Str,
            "Absolute path used as the base of the file names, inside an allowed folder (see file_folders).",
        ),
        Param::opt(
            "quality",
            Ty::Int { min: 1, max: 100 },
            "JPEG quality, default 92.",
        ),
        Param::opt(
            "bits",
            Ty::Int { min: 8, max: 16 },
            "8 or 16 bits per channel (PNG and TIFF), default the document's depth.",
        ),
        Param::opt(
            "overwrite",
            Ty::Bool,
            "Replace files that exist. Default false.",
        ),
    ],
    needs_doc: true,
    changes_doc: false,
    destructive: false,
    handler: file_export_artboards,
}];

fn file_export_artboards(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let base = check_path(ui, a.text("path").unwrap_or(""), false)?;
    let ext = base
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !["png", "jpg", "jpeg", "webp", "tif", "tiff"].contains(&ext.as_str()) {
        return Err(ApiError::new(
            "artboards are saved as PNG, JPEG, WebP or TIFF: give a path ending in one of them",
        ));
    }
    ui.finish_pending_edits();
    let pages = ui.pages();
    let names: Vec<&str> = pages.iter().map(|p| p.name.as_str()).collect();
    let files = crate::artboards::export_paths(&base, &names);
    let overwrite = a.flag("overwrite").unwrap_or(false);
    if !overwrite && let Some(f) = files.iter().find(|f| f.exists()) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            f.display()
        )));
    }
    let mut options = nvp_io::ExportOptions::default();
    if let Some(q) = a.int("quality") {
        options.jpeg_quality = q.clamp(1, 100) as u8;
    }
    options.sixteen_bit = match a.int("bits") {
        Some(16) => true,
        Some(8) => false,
        _ => ui.doc.depth() != nvp_core::Depth::U8,
    };
    let (cw, ch) = ui.doc.canvas_size();
    let pixels = nvp_raster::composite_document(&ui.doc);
    let mut written = Vec::new();
    for (page, file) in pages.iter().zip(&files) {
        let frame = (page.x, page.y, page.width, page.height);
        let Some((w, h, part)) = crate::artboards::crop_pixels(&pixels, cw, ch, frame) else {
            continue;
        };
        crate::guardio::write_part("export.image", file, |tmp| {
            nvp_io::write_image_linear_with(tmp, w, h, &part, &options)
        })
        .map_err(|e| ApiError::new(format!("{}: {e}", file.display())))?;
        written.push(file.display().to_string());
    }
    Ok(Out::json(json!({"ok": true, "files": written})))
}
