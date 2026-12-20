//! Pages and the Export panel: page margins, bleed, numbering sections, page order, page
//! masters, changing slices and presets after they were made, and running the export setup
//! (what the Export panel's Export button does).

use std::path::PathBuf;

use nvp_core::{NumStyle, OutFormat, PageSection};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::exportui::{LayerInfo, PageInfo, Scope, Source};

const PAGE: Param = Param::req(
    "index",
    Ty::Int { min: 0, max: 63 },
    "The page (artboard) index, counted from 0 (artboard_list shows them).",
);
const NUM_STYLES: &[&str] = &[
    "none",
    "arabic",
    "lower_roman",
    "upper_roman",
    "lower_alpha",
    "upper_alpha",
];
const FORMATS: &[&str] = &["png", "jpeg", "webp", "tiff", "svg", "pdf"];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "page_set",
        group: Group::Edit,
        summary: "Set a page's margins, bleed and numbering section.",
        help: "What the Pages panel edits. margins are [left, top, right, bottom] in pixels \
               (inside / top / outside / bottom with facing pages). section starts a new \
               numbering at this page (none = count on from the page before) from \
               section_start. One undo step. doc_get reads it back.",
        params: &[
            PAGE,
            Param::opt(
                "margins",
                Ty::Numbers,
                "[left, top, right, bottom] in pixels.",
            ),
            Param::opt(
                "bleed",
                Ty::Int { min: 0, max: 2000 },
                "Bleed past every edge, pixels.",
            ),
            Param::opt(
                "section",
                Ty::Enum(NUM_STYLES),
                "Start numbering here in this style, or none.",
            ),
            Param::opt(
                "section_start",
                Ty::Int {
                    min: 1,
                    max: 100_000,
                },
                "First number of the section (default 1).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: page_set,
    },
    Spec {
        name: "page_move",
        group: Group::Edit,
        summary: "Move a page in the page order (its place on the canvas stays).",
        help: "What dragging a row of the Pages panel does. by = -1 moves it one up.",
        params: &[
            PAGE,
            Param::req(
                "by",
                Ty::Int { min: -63, max: 63 },
                "How many places, negative = earlier.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: page_move,
    },
    Spec {
        name: "master_make",
        group: Group::Edit,
        summary: "Make the given layers a page master (they stay on their page as its copy).",
        help: "The layers must share one parent and lie on a page. Returns the symbol id of the \
               master (symbol_list lists it). Edit a master by changing its layers and calling \
               symbol_update; every page that shows it follows.",
        params: &[Param::req("layers", Ty::Layers, "The layers.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: master_make,
    },
    Spec {
        name: "master_assign",
        group: Group::Edit,
        summary: "Show a page master on a page, or remove the master from it.",
        help: "symbol is the master's symbol id (from master_make or symbol_list), or -1 for \
               none.",
        params: &[
            PAGE,
            Param::req(
                "symbol",
                Ty::Int {
                    min: -1,
                    max: 1_000_000,
                },
                "Master symbol id, -1 = no master.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: master_assign,
    },
    Spec {
        name: "master_delete",
        group: Group::Edit,
        summary: "Delete a page master and its copies on every page.",
        help: "",
        params: &[Param::req(
            "symbol",
            Ty::Int {
                min: 0,
                max: 1_000_000,
            },
            "Master symbol id.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: master_delete,
    },
    Spec {
        name: "export_slice_set",
        group: Group::Edit,
        summary: "Move, resize, rename an export slice or change its presets (the Slice tool).",
        help: "Only what you give changes. export_setup_get lists slices and presets.",
        params: &[
            Param::req(
                "id",
                Ty::Int {
                    min: 0,
                    max: 100_000,
                },
                "Slice id.",
            ),
            Param::opt("name", Ty::Str, "New name."),
            Param::opt("rect", Ty::Rect, "New rectangle."),
            Param::opt("presets", Ty::Numbers, "Preset ids."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: export_slice_set,
    },
    Spec {
        name: "export_preset_set",
        group: Group::Edit,
        summary: "Change an export preset: name, format, scale, quality, suffix, background, profile.",
        help: "Only what you give changes. background \"none\" keeps transparency.",
        params: &[
            Param::req(
                "id",
                Ty::Int {
                    min: 0,
                    max: 100_000,
                },
                "Preset id.",
            ),
            Param::opt("name", Ty::Str, "New name."),
            Param::opt("format", Ty::Enum(FORMATS), "File format."),
            Param::opt(
                "scale",
                Ty::Num {
                    min: 0.05,
                    max: 16.0,
                },
                "Size factor.",
            ),
            Param::opt("quality", Ty::Int { min: 1, max: 100 }, "JPEG quality."),
            Param::opt("suffix", Ty::Str, "Added to file names, like @2x."),
            Param::opt(
                "background",
                Ty::Str,
                "A colour (#rrggbb) to flatten on, or \"none\".",
            ),
            Param::opt(
                "profile",
                Ty::Enum(&["srgb", "display_p3", "adobe_rgb"]),
                "Colour profile of the files.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: export_preset_set,
    },
    Spec {
        name: "export_run",
        group: Group::Files,
        summary: "Export with the export setup: every slice, page, the whole picture and/or layers with their presets.",
        help: "What the Export panel's Export button does, into a folder inside an allowed \
               folder (made if missing; file names come from the setup's template). scope picks \
               what is exported (default all); layers are the selected layers. Existing files \
               are refused unless overwrite is true. Pictures are made from the processor's \
               composite (shapes are not re-drawn sharper at scales above 1, unlike the button). \
               Runs in the background; the answer lists the files written.",
        params: &[
            Param::req(
                "folder",
                Ty::Str,
                "Absolute path of the folder, inside an allowed folder.",
            ),
            Param::opt(
                "scope",
                Ty::Enum(&["all", "slices", "pages", "whole", "layers"]),
                "What to export (default all).",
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
        handler: export_run,
    },
];

fn page_count(ui: &Ui, index: usize) -> Result<(), ApiError> {
    let n = ui.doc.artboards().len();
    if index >= n {
        return Err(ApiError::new(if n == 0 {
            "the document has no pages yet: artboard_add makes the first".to_string()
        } else {
            format!("there are {n} pages (0..{n})")
        }));
    }
    Ok(())
}

fn page_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let index = a.int("index").unwrap_or(0) as usize;
    page_count(ui, index)?;
    let page = ui.doc.artboards()[index].clone();
    let mut margins = page.margins;
    if let Some(m) = a.numbers("margins") {
        if m.len() != 4 || m.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(ApiError::new(
                "margins are four numbers 0 or more: left, top, right, bottom",
            ));
        }
        margins = [m[0] as u32, m[1] as u32, m[2] as u32, m[3] as u32];
    }
    let bleed = a.int("bleed").map_or(page.bleed, |b| b as u32);
    let section = match a.text("section") {
        None => page.section,
        Some("none") => None,
        Some(s) => {
            let style = NumStyle::ALL
                .into_iter()
                .zip(&NUM_STYLES[1..])
                .find(|(_, n)| **n == s)
                .map_or(NumStyle::Arabic, |(st, _)| st);
            Some(PageSection {
                style,
                start: a
                    .int("section_start")
                    .map_or(page.section.map_or(1, |p| p.start), |v| v as u32),
            })
        }
    };
    let section = match (section, a.int("section_start")) {
        (Some(mut s), Some(v)) => {
            s.start = v as u32;
            Some(s)
        }
        (None, Some(_)) => {
            return Err(ApiError::new(
                "section_start needs a section (give section: arabic, lower_roman ...)",
            ));
        }
        (s, None) => s,
    };
    if margins == page.margins && bleed == page.bleed && section == page.section {
        return Err(ApiError::new(
            "nothing changes: give margins, bleed or section",
        ));
    }
    ui.api_run(|ui| {
        ui.set_page_setup(index, margins, bleed);
        ui.set_page_section(index, section);
    })?;
    let now = &ui.doc.artboards()[index];
    Ok(Out::json(json!({
        "ok": true, "margins": now.margins, "bleed": now.bleed,
        "label": ui.doc.page_label(index),
    })))
}

fn page_move(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let index = a.int("index").unwrap_or(0) as usize;
    page_count(ui, index)?;
    let by = a.int("by").unwrap_or(0) as isize;
    let to = index as isize + by;
    let n = ui.doc.artboards().len() as isize;
    if by == 0 || to < 0 || to >= n {
        return Err(ApiError::new(format!(
            "the page would land at {to}: pages are 0..{n}"
        )));
    }
    ui.api_run(|ui| ui.move_page(index, by))?;
    Ok(Out::json(json!({"ok": true, "index": to})))
}

fn master_make(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layers = a.layers(ui, "layers")?;
    if layers.is_empty() {
        return Err(ApiError::new("give the layers of the master"));
    }
    let before: Vec<u32> = ui.page_masters().iter().map(|(id, _)| *id).collect();
    ui.select_layers(&layers, false);
    ui.api_run(|ui| ui.make_master_from_selection())?;
    let made = ui
        .page_masters()
        .into_iter()
        .find(|(id, _)| !before.contains(id))
        .ok_or_else(|| ApiError::new("the master was not made"))?;
    Ok(Out::json(
        json!({"ok": true, "symbol": made.0, "name": made.1}),
    ))
}

fn master_assign(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let index = a.int("index").unwrap_or(0) as usize;
    page_count(ui, index)?;
    let symbol = a.int("symbol").unwrap_or(-1);
    let symbol = (symbol >= 0).then_some(symbol as u32);
    if let Some(s) = symbol
        && !ui.page_masters().iter().any(|(id, _)| *id == s)
    {
        return Err(ApiError::new(format!(
            "symbol {s} is not a page master; master_make makes one"
        )));
    }
    if ui.doc.artboards()[index].master.map(|m| m.0) == symbol {
        return Err(ApiError::new("the page already shows that"));
    }
    ui.api_run(|ui| ui.assign_master(index, symbol))?;
    Ok(Out::ok("assigned"))
}

fn master_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let s = a.int("symbol").unwrap_or(0) as u32;
    if !ui.page_masters().iter().any(|(id, _)| *id == s) {
        return Err(ApiError::new(format!("symbol {s} is not a page master")));
    }
    ui.api_run(|ui| ui.delete_master(s))?;
    Ok(Out::ok("deleted"))
}

fn presets_of(ui: &Ui, list: &[f64]) -> Result<Vec<u32>, ApiError> {
    let setup = ui.doc.export_setup();
    list.iter()
        .map(|v| {
            let id = *v as u32;
            setup.preset(id).map(|_| id).ok_or_else(|| {
                ApiError::new(format!("no preset {id}; export_setup_get shows them"))
            })
        })
        .collect()
}

fn export_slice_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    let presets = a
        .numbers("presets")
        .map(|l| presets_of(ui, &l))
        .transpose()?;
    let mut setup = ui.export_edit();
    let s = setup
        .slices
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::new(format!("no slice {id}; export_setup_get shows them")))?;
    if let Some(n) = a.text("name") {
        s.name = n.to_string();
    }
    if let Some(r) = a.rect("rect") {
        if r[2] < 1.0 || r[3] < 1.0 {
            return Err(ApiError::new("the slice needs a width and height"));
        }
        s.x = r[0] as i32;
        s.y = r[1] as i32;
        s.width = r[2] as u32;
        s.height = r[3] as u32;
    }
    if let Some(p) = presets {
        s.presets = p;
    }
    ui.api_run(|ui| ui.export_set(setup, false))?;
    Ok(Out::ok("changed"))
}

fn export_preset_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    let mut setup = ui.export_edit();
    let p = setup
        .presets
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| ApiError::new(format!("no preset {id}; export_setup_get shows them")))?;
    if let Some(n) = a.text("name") {
        p.name = n.to_string();
    }
    if let Some(f) = a.text("format") {
        p.format = match f {
            "jpeg" => OutFormat::Jpeg,
            "webp" => OutFormat::WebP,
            "tiff" => OutFormat::Tiff,
            "svg" => OutFormat::Svg,
            "pdf" => OutFormat::Pdf,
            _ => OutFormat::Png,
        };
    }
    if let Some(s) = a.num("scale") {
        p.scale = s as f32;
    }
    if let Some(q) = a.int("quality") {
        p.jpeg_quality = q as u8;
    }
    if let Some(s) = a.text("suffix") {
        p.suffix = s.to_string();
    }
    if let Some(b) = a.text("background") {
        p.background = if b.trim().eq_ignore_ascii_case("none") {
            None
        } else {
            let c = super::value::parse_color(b)
                .ok_or_else(|| ApiError::new("background is a colour like #ffffff or \"none\""))?;
            Some([c[0], c[1], c[2]])
        };
    }
    if let Some(pr) = a.text("profile") {
        let want = match pr {
            "display_p3" => nvp_color::icc::Profile::DisplayP3,
            "adobe_rgb" => nvp_color::icc::Profile::AdobeRgb,
            _ => nvp_color::icc::Profile::Srgb,
        };
        p.profile = want.label().to_string();
    }
    ui.api_run(|ui| ui.export_set(setup, false))?;
    Ok(Out::ok("changed"))
}

fn export_run(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let raw = a.text("folder").unwrap_or("");
    let folder: PathBuf = {
        let p = std::path::Path::new(raw);
        if !p.exists() {
            // The folder may be new: its parent must be allowed.
            super::files::check_path(ui, raw, false)?;
            std::fs::create_dir_all(p).map_err(|e| ApiError::new(format!("{raw}: {e}")))?;
        }
        super::files::check_path(ui, raw, true)?
    };
    if !folder.is_dir() {
        return Err(ApiError::new(format!("{raw} is not a folder")));
    }
    let scope = match a.text("scope") {
        Some("slices") => Scope::Slices,
        Some("pages") => Scope::Pages,
        Some("whole") => Scope::Whole,
        Some("layers") => Scope::Layers,
        _ => Scope::All,
    };
    let overwrite = a.flag("overwrite").unwrap_or(false);
    ui.finish_pending_edits();
    let setup = ui.export_edit();
    let doc_name = ui
        .current_path
        .as_ref()
        .and_then(|p| p.file_stem())
        .map_or_else(
            || "untitled".to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
    let pages: Vec<PageInfo> = ui
        .pages()
        .iter()
        .map(|p| PageInfo {
            name: p.name.clone(),
            rect: (p.x, p.y, p.width, p.height),
        })
        .collect();
    let layers: Vec<LayerInfo> = ui
        .selection()
        .into_iter()
        .filter_map(|id| {
            let name = ui.doc.layer(id)?.name.clone();
            let rect = ui.doc.canvas_bounds(id).and_then(|b| {
                let (x0, y0) = (b.x0.floor() as i32, b.y0.floor() as i32);
                let (w, h) = (
                    (b.x1.ceil() as i32 - x0).max(0) as u32,
                    (b.y1.ceil() as i32 - y0).max(0) as u32,
                );
                (w > 0 && h > 0).then_some((x0, y0, w, h))
            });
            Some(LayerInfo { id, name, rect })
        })
        .collect();
    let canvas = ui.doc.canvas_size();
    let plan = crate::exportui::plan(&setup, &doc_name, &folder, canvas, &pages, &layers, scope);
    if plan.items.is_empty() {
        return Err(ApiError::new(if plan.skipped.is_empty() {
            "nothing to export: give slices, pages, the whole picture or layers presets \
             (export_use, export_slice_add)"
                .to_string()
        } else {
            format!("nothing to export ({})", plan.skipped.join("; "))
        }));
    }
    if !overwrite && let Some(i) = plan.items.iter().find(|i| i.file.exists()) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace files",
            i.file.display()
        )));
    }
    // SVG and PDF need the program (fonts, notes): written here. Pictures go to the worker.
    let mut written = Vec::new();
    let mut failed = Vec::new();
    let mut pictures = Vec::new();
    for item in plan.items {
        match item.preset.format {
            OutFormat::Svg => match crate::guardio::write_part("export.svg", &item.file, |tmp| {
                nvp_io::svg_shapes::write_svg_fonts(
                    tmp,
                    &ui.doc,
                    &Default::default(),
                    ui.fonts.get(),
                )
            }) {
                Ok(_) => written.push(item.file.display().to_string()),
                Err(e) => failed.push(format!("{}: {e}", item.file.display())),
            },
            OutFormat::Pdf => match ui.export_pdf(&item.file) {
                Ok(_) => written.push(item.file.display().to_string()),
                Err(e) => failed.push(format!("{}: {e}", item.file.display())),
            },
            _ => pictures.push(item),
        }
    }
    let doc = ui.doc.clone();
    let skipped = plan.skipped;
    Ok(Out::later_watched(move |watch| -> super::value::Finish {
        let max_side = nvp_core::export::MAX_OUTPUT_SIDE;
        let needs_canvas = pictures
            .iter()
            .any(|i| !matches!(i.source, Source::Layer(_)));
        let canvas_pixels = if needs_canvas {
            let Some(p) = nvp_raster::composite_document_watched(&doc, watch) else {
                return super::value::stopped();
            };
            p
        } else {
            Vec::new()
        };
        let deep = doc.is_deep() || doc.is_float();
        for item in &pictures {
            let p = &item.preset;
            let result: Result<(), String> = (|| {
                let mut picture = match item.source {
                    Source::Layer(id) => {
                        let mut d = doc.clone();
                        if let Some(l) = d.layer_mut(id) {
                            l.visible = true;
                        }
                        let pm = nvp_raster::composite_layers(&d, &[id]);
                        let straight: Vec<[f32; 4]> = pm
                            .iter()
                            .map(|q| {
                                if q[3] <= 1e-6 {
                                    [0.0; 4]
                                } else {
                                    [q[0] / q[3], q[1] / q[3], q[2] / q[3], q[3]]
                                }
                            })
                            .collect();
                        nvp_raster::crop_scale_in(
                            &straight,
                            canvas.0,
                            canvas.1,
                            item.rect,
                            p.scale,
                            max_side,
                            doc.blend_space(),
                        )
                    }
                    _ => nvp_raster::crop_scale_in(
                        &canvas_pixels,
                        canvas.0,
                        canvas.1,
                        item.rect,
                        p.scale,
                        max_side,
                        doc.blend_space(),
                    ),
                }
                .ok_or("the area is empty")?;
                let bg = p
                    .background
                    .or((p.format == OutFormat::Jpeg).then_some([255, 255, 255]));
                if let Some(bg) = bg {
                    nvp_raster::flatten_on_in(&mut picture.2, bg, doc.blend_space());
                }
                let options = nvp_io::ExportOptions {
                    jpeg_quality: p.jpeg_quality,
                    profile: crate::exportui::profile_of(&p.profile),
                    custom: None,
                    sixteen_bit: deep,
                    float32: false,
                    output: nvp_io::Output::Rgb,
                    indexed: None,
                    blend: doc.blend_space(),
                    animation: None,
                    display: doc.scene_view(),
                };
                crate::guardio::write_part("export.image", &item.file, |tmp| {
                    nvp_io::write_image_linear_with(tmp, picture.0, picture.1, &picture.2, &options)
                })
            })();
            match result {
                Ok(()) => written.push(item.file.display().to_string()),
                Err(e) => failed.push(format!("{}: {e}", item.file.display())),
            }
        }
        Box::new(move |_: &mut Ui| {
            if written.is_empty() {
                return Err(ApiError::new(format!(
                    "no file was written: {}",
                    failed.join("; ")
                )));
            }
            Ok(Out::json(json!({
                "ok": true, "written": written, "failed": failed, "skipped": skipped,
            })))
        })
    }))
}
