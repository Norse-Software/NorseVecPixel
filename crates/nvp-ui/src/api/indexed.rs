//! Indexed colour and pixel art for agents: the document palette, cutting a palette from a
//! picture, quantising onto it, and the whole-pixel zoom. Indexed PNG export is the `indexed`
//! parameter of `file_export`; pixel-perfect strokes are the `pixel_perfect` parameter of
//! `paint_stroke`.

use serde_json::{Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::indexedui::{DitherKind, QuantiseSettings, hex};
use nvp_core::Palette;

const DITHER_PARAMS: &[Param] = &[
    Param::opt(
        "dither",
        Ty::Enum(&["none", "floyd_steinberg", "bayer"]),
        "How rounding to the palette is spread. Default none (nearest colour).",
    ),
    Param::opt(
        "dither_strength",
        Ty::Int { min: 0, max: 100 },
        "Percent of the rounding error that is spread / the strength of the ordered pattern. Default 100.",
    ),
    Param::opt(
        "dither_matrix",
        Ty::Int { min: 2, max: 8 },
        "With dither bayer: matrix size 2, 4 or 8. Default 4.",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "palette_get",
        group: Group::Read,
        summary: "The document's indexed-colour palette and the built-in ones.",
        help: "Returns name, count and colours as \"#rrggbb\" (\"#rrggbbaa\" when an entry is \
               not opaque; alpha 0 is the transparent entry of an indexed PNG). The palette is \
               empty until you set or cut one. builtins lists the names palette_set accepts \
               for \"builtin\".",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: palette_get,
    },
    Spec {
        name: "palette_set",
        group: Group::Edit,
        summary: "Set or edit the document palette (up to 256 colours).",
        help: "Give ONE source to replace the palette: \"colours\" (hex list), \"builtin\" (a \
               name from palette_get) or \"file\" (a text list of hex colours or a PNG strip \
               with one colour per pixel). Without a source the current palette is edited. \
               Then, in this order, \"append\" adds colours at the end, \"remove\" drops the \
               entry at that index and \"set_index\" with \"set_colour\" changes one entry. \
               One undo step. Returns the new palette.",
        params: &[
            Param::opt("name", Ty::Str, "A name for the palette."),
            Param::opt(
                "colours",
                Ty::Strings,
                "Replace with these colours (\"#rrggbb\" or \"#rrggbbaa\").",
            ),
            Param::opt(
                "builtin",
                Ty::Str,
                "Replace with a built-in palette, such as \"Dusk 16\" (see palette_get).",
            ),
            Param::opt(
                "file",
                Ty::Str,
                "Replace with a palette file (absolute path in a folder agents may read).",
            ),
            Param::opt("append", Ty::Strings, "Colours to add at the end."),
            Param::opt(
                "remove",
                Ty::Int { min: 0, max: 255 },
                "Index of an entry to remove.",
            ),
            Param::opt(
                "set_index",
                Ty::Int { min: 0, max: 255 },
                "Index of an entry to change (needs set_colour).",
            ),
            Param::opt("set_colour", Ty::Color, "The new colour for set_index."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: palette_set,
    },
    Spec {
        name: "palette_save",
        group: Group::Files,
        summary: "Write the document palette to a file.",
        help: "A path ending in .png writes a strip (one pixel per colour); anything else \
               writes the text form (name line, one #rrggbb per line). Refuses to replace a \
               file unless overwrite is true.",
        params: &[
            Param::req("path", Ty::Str, "Absolute path of the file to write."),
            Param::opt(
                "overwrite",
                Ty::Bool,
                "Replace an existing file. Default false.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: true,
        handler: palette_save,
    },
    Spec {
        name: "palette_extract",
        group: Group::Edit,
        summary: "Cut a palette from a layer or the whole picture (median cut).",
        help: "Finds the n colours (2 to 256) that best stand for the pixels, sorted by \
               brightness; the same picture always gives the same palette. A transparent \
               pixel adds a transparent entry first. With apply (the default) the palette \
               becomes the document palette as one undo step; with apply false it is only \
               returned.",
        params: &[
            Param::opt(
                "layer",
                Ty::Layer,
                "The layer to cut from. Leave out to use everything visible.",
            ),
            Param::opt(
                "colours",
                Ty::Int { min: 2, max: 256 },
                "How many colours. Default 16.",
            ),
            Param::opt(
                "apply",
                Ty::Bool,
                "Make it the document palette. Default true.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: palette_extract,
    },
    Spec {
        name: "palette_quantise",
        group: Group::Edit,
        summary: "Map a layer or all pixel layers onto the document palette, with optional dithering.",
        help: "Changes the pixels for good (one undo step). scope \"layer\" (the default) takes \
               \"layer\" or the selected layer and only the selected area; scope \"document\" \
               takes every visible, unlocked plain pixel layer. If the document has no palette \
               one is cut from the same pixels first (\"colours\" entries, default 16) and \
               kept. Dithers: none, floyd_steinberg, bayer. Returns changed (pixels), colours \
               and the palette. Fails when nothing would change.",
        params: &[
            Param::opt(
                "scope",
                Ty::Enum(&["layer", "document"]),
                "What to change. Default layer.",
            ),
            Param::opt(
                "layer",
                Ty::Layer,
                "With scope layer: the layer. Default the selected layer.",
            ),
            Param::opt(
                "colours",
                Ty::Int { min: 2, max: 256 },
                "Palette size when one has to be cut. Default 16.",
            ),
            DITHER_PARAMS[0],
            DITHER_PARAMS[1],
            DITHER_PARAMS[2],
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: palette_quantise,
    },
    Spec {
        name: "view_zoom_whole_pixels",
        group: Group::Read,
        summary: "Zoom to the nearest whole-pixel scale (1x, 2x, 3x ...; or 1/2, 1/3 ...).",
        help: "Pixel art looks uneven at 340 %: some pixels are three screen pixels wide and \
               some four. This sets the nearest even scale. Changes only the view. Returns \
               the zoom in percent.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_zoom_whole_pixels,
    },
];

fn palette_json(p: &Palette) -> Value {
    json!({
        "name": p.name,
        "count": p.len(),
        "colours": p.colours().iter().map(|c| hex(*c)).collect::<Vec<_>>(),
    })
}

fn palette_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let mut v = palette_json(ui.doc.palette());
    v["builtins"] = json!(Palette::BUILTIN);
    Ok(Out::json(v))
}

fn parse_list(list: &[&str]) -> Result<Vec<[u8; 4]>, ApiError> {
    Palette::from_text(&list.join("\n"))
        .map(|p| p.colours().to_vec())
        .map_err(|e| ApiError::new(e.to_string()))
}

fn palette_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let sources = ["colours", "builtin", "file"]
        .iter()
        .filter(|k| a.has(k))
        .count();
    if sources > 1 {
        return Err(ApiError::new(
            "give only one of \"colours\", \"builtin\" and \"file\"",
        ));
    }
    let mut p = ui.doc.palette().clone();
    if let Some(list) = a.strings("colours") {
        p = Palette::new(&p.name, parse_list(&list)?);
    } else if let Some(name) = a.text("builtin") {
        p = Palette::builtin(name).ok_or_else(|| {
            ApiError::new(format!(
                "no built-in palette \"{name}\"; the names are: {}",
                Palette::BUILTIN.join(", ")
            ))
        })?;
    } else if let Some(file) = a.text("file") {
        let path = super::files::check_path(ui, file, true)?;
        p = nvp_io::read_palette(&path).map_err(|e| ApiError::new(e.to_string()))?;
    }
    if let Some(list) = a.strings("append") {
        for c in parse_list(&list)? {
            if !p.push(c) {
                return Err(ApiError::new("a palette holds at most 256 colours"));
            }
        }
    }
    if let Some(i) = a.int("remove")
        && p.remove(i as usize).is_none()
    {
        return Err(ApiError::new(format!(
            "no colour at index {i} (the palette has {})",
            p.len()
        )));
    }
    if let Some(i) = a.int("set_index") {
        let c = a
            .color("set_colour")
            .ok_or_else(|| ApiError::new("set_index needs set_colour"))?;
        if !p.set(i as usize, c) {
            return Err(ApiError::new(format!(
                "no colour at index {i} (the palette has {})",
                p.len()
            )));
        }
    }
    if let Some(n) = a.text("name") {
        p = Palette::new(n, p.colours().iter().copied());
    }
    ui.api_run(|ui| ui.set_document_palette("Palette", p))?;
    Ok(Out::json(
        json!({"ok": true, "palette": palette_json(ui.doc.palette())}),
    ))
}

fn palette_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = super::files::check_path(ui, a.text("path").unwrap_or(""), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    if ui.doc.palette().is_empty() {
        return Err(ApiError::new(
            "the document has no palette: palette_set or palette_extract first",
        ));
    }
    let msg = ui.save_palette_file(&path).map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "message": msg})))
}

fn palette_extract(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = if a.has("layer") {
        Some(a.layer(ui, "layer")?)
    } else {
        None
    };
    let n = a.int("colours").map_or(16, |v| v.clamp(2, 256) as usize);
    if a.flag("apply").unwrap_or(true) {
        let mut r = Ok(0);
        ui.api_run(|ui| r = ui.extract_document_palette(layer, n))?;
        r.map_err(ApiError::new)?;
    } else {
        let p = ui.extract_palette(layer, n).map_err(ApiError::new)?;
        return Ok(Out::json(json!({"ok": true, "palette": palette_json(&p)})));
    }
    Ok(Out::json(
        json!({"ok": true, "palette": palette_json(ui.doc.palette())}),
    ))
}

fn settings_from(a: &Args) -> QuantiseSettings {
    QuantiseSettings {
        kind: a
            .text("dither")
            .and_then(DitherKind::from_id)
            .unwrap_or(DitherKind::None),
        strength: a
            .int("dither_strength")
            .map_or(100, |v| v.clamp(0, 100) as u8),
        bayer: a.int("dither_matrix").map_or(4, |v| v.clamp(2, 8) as u8),
        colours: a.int("colours").map_or(16, |v| v.clamp(2, 256) as usize),
    }
}

fn palette_quantise(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let s = settings_from(a);
    let layer = match a.text("scope").unwrap_or("layer") {
        "document" => None,
        _ => Some(if a.has("layer") {
            a.layer(ui, "layer")?
        } else {
            ui.selected
                .ok_or_else(|| ApiError::new("no layer given and none is selected"))?
        }),
    };
    let mut r = Err("nothing happened".to_string());
    ui.api_run(|ui| r = ui.quantise(layer, &s))?;
    let (changed, colours) = r.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "changed": changed,
        "colours": colours,
        "palette": palette_json(ui.doc.palette()),
    })))
}

fn view_zoom_whole_pixels(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let scale = ui.zoom_whole_pixels();
    Ok(Out::json(
        json!({"ok": true, "zoom_percent": scale * 100.0}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::host::test_link;

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    fn fresh() -> (Ui, u64) {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        call(&mut ui, "doc_new", json!({"width": 64, "height": 48})).unwrap();
        let id = call(&mut ui, "layer_add_pixel", json!({"name": "Art"})).unwrap()["layer"]
            .as_u64()
            .unwrap();
        // A smooth gradient to quantise.
        let img = ui.doc.pixels_mut(nvp_core::LayerId(id as u32)).unwrap();
        for y in 0..48u32 {
            for x in 0..64u32 {
                img.set_pixel(x, y, [(x * 4) as u8, (y * 5) as u8, 90, 255]);
            }
        }
        (ui, id)
    }

    #[test]
    fn the_palette_can_be_set_edited_read_and_undone_by_name() {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        call(&mut ui, "doc_new", json!({"width": 16, "height": 16})).unwrap();
        let g = call(&mut ui, "palette_get", json!({})).unwrap();
        assert_eq!(g["count"], 0);
        assert_eq!(g["builtins"].as_array().unwrap().len(), 7);
        let steps = ui.history.len();
        let r = call(&mut ui, "palette_set", json!({"builtin": "grey 4"})).unwrap();
        assert_eq!(r["palette"]["count"], 4);
        assert_eq!(ui.history.len(), steps + 1);
        let r = call(
            &mut ui,
            "palette_set",
            json!({"append": ["#ff0000", "00ff0080"], "remove": 0, "set_index": 0, "set_colour": "#123456", "name": "Mine"}),
        )
        .unwrap();
        assert_eq!(r["palette"]["name"], "Mine");
        assert_eq!(
            r["palette"]["colours"],
            json!(["#123456", "#aaaaaa", "#ffffff", "#ff0000", "#00ff0080"])
        );
        // Refusals teach.
        let e = call(&mut ui, "palette_set", json!({"builtin": "nope"})).unwrap_err();
        assert!(e.contains("Dusk 16"), "{e}");
        let e = call(&mut ui, "palette_set", json!({"colours": ["#zzz"]})).unwrap_err();
        assert!(e.contains("not a colour"), "{e}");
        let e = call(
            &mut ui,
            "palette_set",
            json!({"builtin": "Grey 4", "colours": ["#000000"]}),
        )
        .unwrap_err();
        assert!(e.contains("only one"), "{e}");
        ui.undo();
        ui.undo();
        assert!(ui.doc.palette().is_empty());
    }

    #[test]
    fn extract_then_quantise_gives_only_palette_colours_and_one_undo_step() {
        let (mut ui, id) = fresh();
        let r = call(
            &mut ui,
            "palette_extract",
            json!({"layer": id, "colours": 8}),
        )
        .unwrap();
        assert!(r["palette"]["count"].as_u64().unwrap() <= 8);
        // Same picture, same palette.
        let again = call(
            &mut ui,
            "palette_extract",
            json!({"layer": id, "colours": 8, "apply": false}),
        )
        .unwrap();
        assert_eq!(again["palette"], r["palette"]);
        let steps = ui.history.len();
        let q = call(
            &mut ui,
            "palette_quantise",
            json!({"layer": id, "dither": "floyd_steinberg"}),
        )
        .unwrap();
        assert!(q["changed"].as_u64().unwrap() > 0);
        assert_eq!(ui.history.len(), steps + 1);
        let pal = ui.doc.palette().clone();
        let img = ui.doc.pixels(nvp_core::LayerId(id as u32)).unwrap();
        for y in 0..48 {
            for x in 0..64 {
                let p = img.pixel(x, y);
                if p[3] == 255 {
                    assert!(pal.colours().contains(&p), "({x},{y}) {p:?}");
                }
            }
        }
        // Everything already fits: a second run is refused, nothing is recorded.
        let e = call(&mut ui, "palette_quantise", json!({"layer": id})).unwrap_err();
        assert!(e.contains("already"), "{e}");
        assert_eq!(ui.history.len(), steps + 1);
    }

    #[test]
    fn the_document_scope_changes_every_pixel_layer_and_cuts_a_palette_when_none_exists() {
        let (mut ui, id) = fresh();
        let q = call(
            &mut ui,
            "palette_quantise",
            json!({"scope": "document", "colours": 4, "dither": "bayer", "dither_matrix": 8}),
        )
        .unwrap();
        assert!(q["colours"].as_u64().unwrap() <= 4);
        let pal = ui.doc.palette().clone();
        let img = ui.doc.pixels(nvp_core::LayerId(id as u32)).unwrap();
        assert!(pal.colours().contains(&img.pixel(10, 10)));
    }

    #[test]
    fn palettes_save_and_load_through_files_and_the_indexed_png_reads_back() {
        let (mut ui, id) = fresh();
        let dir = std::env::temp_dir().join(format!("nvp-idx-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        ui.settings.agents_dirs = vec![dir.clone()];
        call(&mut ui, "palette_set", json!({"builtin": "RGBI 16"})).unwrap();
        let file = dir.join("p.txt");
        call(
            &mut ui,
            "palette_save",
            json!({"path": file.to_string_lossy()}),
        )
        .unwrap();
        call(&mut ui, "palette_set", json!({"colours": ["#000000"]})).unwrap();
        call(
            &mut ui,
            "palette_set",
            json!({"file": file.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(ui.doc.palette().len(), 16);
        // Indexed PNG through file_export.
        let png_path = dir.join("art.png");
        let _ = id;
        ui.api_dispatch_wait(
            "file_export",
            json!({"path": png_path.to_string_lossy(), "indexed": true, "dither": "bayer"}),
        )
        .unwrap();
        let bytes = std::fs::read(&png_path).unwrap();
        let dec = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .unwrap();
        assert_eq!(dec.info().color_type, png::ColorType::Indexed);
        assert_eq!(dec.info().palette.as_ref().unwrap().len(), 16 * 3);
        assert_eq!(dec.info().bit_depth as u8, 4);
        // A non-PNG indexed export is refused.
        let e = match ui.api_dispatch_wait(
            "file_export",
            json!({"path": dir.join("art.jpg").to_string_lossy(), "indexed": true}),
        ) {
            Ok(_) => panic!("a JPEG cannot be indexed"),
            Err(e) => e.0,
        };
        assert!(e.contains("PNG"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pixel_perfect_strokes_and_the_whole_pixel_zoom_are_reachable_by_name() {
        let (mut ui, _) = fresh();
        let id = call(&mut ui, "layer_add_pixel", json!({"name": "Line"})).unwrap()["layer"]
            .as_u64()
            .unwrap();
        // Right, then down: the inner corner pixel is dropped.
        call(
            &mut ui,
            "paint_stroke",
            json!({"layer": id, "points": [10.5, 10.5, 14.5, 10.5, 14.5, 14.5], "size": 1, "hardness": 1, "pixel_perfect": true}),
        )
        .unwrap();
        let img = ui.doc.pixels(nvp_core::LayerId(id as u32)).unwrap();
        assert!(img.pixel(13, 10)[3] > 0 && img.pixel(14, 11)[3] > 0);
        assert_eq!(img.pixel(14, 10)[3], 0, "no L corner");
        let z = call(&mut ui, "view_zoom_whole_pixels", json!({})).unwrap();
        assert!(z["zoom_percent"].as_f64().unwrap() > 0.0);
    }
}
