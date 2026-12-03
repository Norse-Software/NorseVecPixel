//! Camera RAW files: metadata and developing. Paths follow the allowed-folder rules of
//! `files.rs`. Only DNG sensor data is decoded; other TIFF-based camera formats (CR2, NEF, ARW,
//! ORF, RW2, PEF ...) report their metadata and can be opened as their embedded preview with
//! file_open.

use nvp_raw::{Demosaic, HighlightMode, Settings, ToneMode, WhiteBalance, WorkingSpace};
use serde_json::json;

use super::files::check_path;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::rawui::OutDepth;

const PATH: Param = Param::req(
    "path",
    Ty::Str,
    "Absolute path of the RAW file, inside an allowed folder (see file_folders).",
);

const fn num(name: &'static str, min: f64, max: f64, help: &'static str) -> Param {
    Param::opt(name, Ty::Num { min, max }, help)
}

pub static SPECS: &[Spec] = &[
    Spec {
        name: "raw_info",
        group: Group::Files,
        summary: "Read the metadata of a camera RAW file (no pixels).",
        help: "Camera, exposure, lens, sensor size, bits, compression, colour filter pattern, \
               orientation, the size a develop gives, whether an embedded preview exists, and \
               `decodable` with `why_not`: only DNG sensor data is decoded; other formats can \
               be opened as their embedded preview with file_open.",
        params: &[PATH],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: raw_info,
    },
    Spec {
        name: "raw_develop",
        group: Group::Files,
        summary: "Develop a DNG file into a new 16-bit or 32-bit document (one layer).",
        help: "Every setting is optional; leave one out for its default. White balance is the \
               camera's as-shot one unless `temperature` is given. The develop runs at full \
               resolution and may take some seconds for big files. The document remembers the \
               file and settings (Document > Re-develop RAW...). With `into_current: true` the \
               result becomes a new layer of the open document instead (one undo step).",
        params: &[
            PATH,
            Param::opt(
                "depth",
                Ty::Enum(&["16", "32"]),
                "16 = 16 bits per channel (default), 32 = 32-bit floating point.",
            ),
            Param::opt(
                "into_current",
                Ty::Bool,
                "Add the result as a layer of the open document. Default false.",
            ),
            num(
                "temperature",
                2000.0,
                15000.0,
                "White balance colour temperature in kelvin.",
            ),
            num(
                "tint",
                -150.0,
                150.0,
                "White balance tint (positive = magenta), with temperature.",
            ),
            num(
                "exposure",
                -5.0,
                5.0,
                "Exposure in EV, added to the file's baseline exposure.",
            ),
            Param::opt(
                "tone",
                Ty::Enum(&["filmic", "linear"]),
                "filmic = S-shaped tone curve (default); linear = scene-linear values.",
            ),
            num("contrast", -1.0, 1.0, "Contrast, default 0."),
            num(
                "white_ev",
                1.0,
                8.0,
                "Filmic white point in EV above mid grey, default 4.",
            ),
            num(
                "highlights",
                -1.0,
                1.0,
                "Negative darkens the brights, default 0.",
            ),
            num(
                "shadows",
                -1.0,
                1.0,
                "Positive brightens the darks, default 0.",
            ),
            Param::opt(
                "clipped",
                Ty::Enum(&["reconstruct", "clip"]),
                "Clipped highlights: rebuild from the other channels (default) or cut.",
            ),
            num(
                "vibrance",
                -1.0,
                1.0,
                "Vibrance (boosts dull colours most), default 0.",
            ),
            num("saturation", -1.0, 1.0, "Saturation, default 0."),
            Param::opt(
                "working_space",
                Ty::Enum(&["rec2020", "srgb"]),
                "Space the colour stages work in, default rec2020; the document is always sRGB.",
            ),
            num(
                "noise_luma",
                0.0,
                1.0,
                "Luminance noise reduction, default 0.",
            ),
            num(
                "noise_chroma",
                0.0,
                1.0,
                "Colour noise reduction, default 0.25.",
            ),
            num(
                "sharpen_amount",
                0.0,
                3.0,
                "Sharpening amount, default 0.5.",
            ),
            num(
                "sharpen_radius",
                0.3,
                3.0,
                "Sharpening radius in pixels, default 1.",
            ),
            num(
                "sharpen_masking",
                0.0,
                1.0,
                "Leave flat areas unsharpened, default 0.3.",
            ),
            Param::opt(
                "demosaic",
                Ty::Enum(&["malvar", "bilinear"]),
                "Demosaic method: gradient-corrected Malvar-He-Cutler (default) or bilinear.",
            ),
            num(
                "vignette",
                -2.0,
                2.0,
                "Vignetting correction in EV at the corners, default 0.",
            ),
            num(
                "straighten",
                -45.0,
                45.0,
                "Straighten angle in degrees (counter-clockwise).",
            ),
            Param::opt(
                "turns",
                Ty::Int { min: 0, max: 3 },
                "Extra quarter turns clockwise after the file's orientation.",
            ),
            Param::opt(
                "crop",
                Ty::Numbers,
                "[left, top, right, bottom] as fractions 0..1 of the picture.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: raw_develop,
    },
];

fn read(ui: &Ui, a: &Args) -> Result<(std::path::PathBuf, Vec<u8>), ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or(""), true)?;
    let data = nvp_raw::read_file(&path).map_err(|e| ApiError::new(e.to_string()))?;
    Ok((path, data))
}

fn raw_info(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (_, data) = read(ui, a)?;
    let i = nvp_raw::read_info(&data).map_err(|e| ApiError::new(e.to_string()))?;
    Ok(Out::json(json!({
        "format": i.format.label(),
        "make": i.make,
        "model": i.model,
        "software": i.software,
        "date_time": i.date_time,
        "iso": i.iso,
        "exposure_time": i.exposure_time,
        "f_number": i.f_number,
        "focal_length": i.focal_length,
        "lens": i.lens,
        "orientation": i.orientation,
        "sensor": [i.raw_width, i.raw_height],
        "bits_per_sample": i.bits_per_sample,
        "compression": i.compression,
        "layout": i.layout,
        "size": [i.width, i.height],
        "dng_version": i.dng_version,
        "as_shot_neutral": i.as_shot_neutral,
        "baseline_exposure": i.baseline_exposure,
        "decodable": i.decodable,
        "why_not": i.why_not,
        "has_preview": i.has_preview,
    })))
}

/// Develop settings from the arguments (missing ones keep their defaults).
fn settings(a: &Args) -> Settings {
    let mut s = Settings::default();
    let f = |n: &str| a.num(n).map(|v| v as f32);
    if let Some(t) = a.num("temperature") {
        s.white_balance = WhiteBalance::Temperature {
            temp: t,
            tint: a.num("tint").unwrap_or(0.0),
        };
    }
    let set = |slot: &mut f32, n: &str| {
        if let Some(v) = f(n) {
            *slot = v;
        }
    };
    set(&mut s.exposure, "exposure");
    set(&mut s.contrast, "contrast");
    set(&mut s.white_ev, "white_ev");
    set(&mut s.highlights, "highlights");
    set(&mut s.shadows, "shadows");
    set(&mut s.vibrance, "vibrance");
    set(&mut s.saturation, "saturation");
    set(&mut s.noise_luma, "noise_luma");
    set(&mut s.noise_chroma, "noise_chroma");
    set(&mut s.sharpen_amount, "sharpen_amount");
    set(&mut s.sharpen_radius, "sharpen_radius");
    set(&mut s.sharpen_masking, "sharpen_masking");
    set(&mut s.vignette, "vignette");
    set(&mut s.straighten, "straighten");
    if let Some(t) = a.text("tone") {
        s.tone = if t == "linear" {
            ToneMode::Linear
        } else {
            ToneMode::Filmic
        };
    }
    if let Some(t) = a.text("clipped") {
        s.highlight_mode = if t == "clip" {
            HighlightMode::Clip
        } else {
            HighlightMode::Reconstruct
        };
    }
    if let Some(t) = a.text("working_space") {
        s.working = if t == "srgb" {
            WorkingSpace::Srgb
        } else {
            WorkingSpace::Rec2020
        };
    }
    if let Some(t) = a.text("demosaic") {
        s.demosaic = if t == "bilinear" {
            Demosaic::Bilinear
        } else {
            Demosaic::Malvar
        };
    }
    if let Some(t) = a.int("turns") {
        s.turns = t.rem_euclid(4) as u8;
    }
    if let Some(c) = a.numbers("crop")
        && c.len() == 4
    {
        s.crop = [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32];
    }
    s.sanitized()
}

/// Decoding and developing take seconds for a large sensor, so they run on a worker thread and
/// the program keeps drawing; the developed picture is placed on the UI thread afterwards.
fn raw_develop(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (path, data) = read(ui, a)?;
    let s = settings(a);
    let depth = if a.text("depth") == Some("32") {
        OutDepth::Float
    } else {
        OutDepth::Sixteen
    };
    let into = a.flag("into_current").unwrap_or(false);
    if into && !ui.has_document {
        return Err(ApiError::new("into_current needs an open document"));
    }
    Ok(Out::later(move || -> super::value::Finish {
        match nvp_raw::decode(&data) {
            Err(e) => {
                let msg = format!("{e}. file_open opens the embedded preview of camera formats.");
                Box::new(move |_: &mut Ui| Err(ApiError::new(msg)))
            }
            Ok(raw) => {
                let d = nvp_raw::develop(&raw, &s);
                Box::new(move |ui: &mut Ui| place_developed(ui, &d, depth, &path, &s, into))
            }
        }
    }))
}

fn place_developed(
    ui: &mut Ui,
    d: &nvp_raw::Developed,
    depth: OutDepth,
    path: &std::path::Path,
    s: &Settings,
    into: bool,
) -> Result<Out, ApiError> {
    if into && !ui.has_document {
        return Err(ApiError::new(
            "the document was closed while the picture was developed",
        ));
    }
    let msg = if into {
        let mut result = Err(String::new());
        ui.api_run(|ui| result = ui.take_developed(d, depth, path, s, true))?;
        result.map_err(ApiError::new)?
    } else {
        ui.take_developed(d, depth, path, s, false)
            .map_err(ApiError::new)?
    };
    Ok(Out::json(json!({
        "ok": true,
        "message": msg,
        "size": [d.width, d.height],
        "depth": if depth == OutDepth::Float { 32 } else { 16 },
        "layer": ui.selected.map(|i| i.0.to_string()),
        "settings": s.to_pairs().into_iter().map(|(k, v)| (k, json!(v))).collect::<serde_json::Map<_, _>>(),
    })))
}
