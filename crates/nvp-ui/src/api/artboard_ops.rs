//! Commands that closed the last gaps of the menus: duplicating an artboard, locking every
//! layer, zooming to a layer or to the selection, and cropping to an aspect ratio.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::extraops::{Anchor, parse_ratio};

pub static SPECS: &[Spec] = &[
    Spec {
        name: "artboard_duplicate",
        group: Group::Edit,
        summary: "Copy an artboard and the layers inside it.",
        help: "The copy is placed to the right of all the artboards and is called \"<name> \
               copy\". The layers that belong to the artboard (those whose middle lies in it; \
               a group goes with all its layers) are duplicated and moved along, so the copy \
               looks like the original. Returns the new artboard's index and the new layers. \
               One undo step. With no artboards the whole canvas counts as artboard 0.",
        params: &[Param::req(
            "index",
            Ty::Int { min: 0, max: 63 },
            "Position in artboard_list, starting at 0.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: artboard_duplicate,
    },
    Spec {
        name: "layer_lock_all",
        group: Group::Edit,
        summary: "Lock every layer, or unlock every layer.",
        help: "A locked layer cannot be painted on, moved or deleted by the person at the \
               screen. One undo step. Returns how many layers changed.",
        params: &[Param::opt(
            "locked",
            Ty::Bool,
            "true (the default) locks all layers, false unlocks them all.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_lock_all,
    },
    Spec {
        name: "view_zoom_to",
        group: Group::Read,
        summary: "Fit the view to a layer or to the pixel selection.",
        help: "Changes only what the person sees, not the document. Give a layer, or leave it \
               out to zoom to the selection.",
        params: &[Param::opt(
            "layer",
            Ty::Layer,
            "The layer to zoom to. Leave out to zoom to the pixel selection.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_zoom_to,
    },
    Spec {
        name: "doc_crop_ratio",
        group: Group::Edit,
        summary: "Crop the canvas to an aspect ratio such as 16:9.",
        help: "Makes the largest rectangle of that ratio that fits in the region (the whole \
               canvas by default) and crops to it, like doc_crop. anchor says where the \
               rectangle sits when there is room to spare. Returns the crop rectangle and the \
               new canvas size.",
        params: &[
            Param::req(
                "ratio",
                Ty::Str,
                "Width and height as \"16:9\", \"4/3\", \"3x2\", or one number for width/height such as \"1.5\".",
            ),
            Param::opt(
                "anchor",
                Ty::Enum(&[
                    "center",
                    "top_left",
                    "top",
                    "top_right",
                    "left",
                    "right",
                    "bottom_left",
                    "bottom",
                    "bottom_right",
                ]),
                "Where the crop sits in the region. Default center.",
            ),
            Param::opt(
                "region",
                Ty::Rect,
                "Rectangle [x, y, width, height] in canvas pixels to cut the ratio from. Default the whole canvas.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: doc_crop_ratio,
    },
];

fn artboard_duplicate(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let index = a.int("index").unwrap_or(0).max(0) as usize;
    let mut result = Err("nothing happened".to_string());
    ui.api_run(|ui| result = ui.duplicate_artboard(index))?;
    let (new, layers) = result.map_err(ApiError::new)?;
    let ids: Vec<u32> = layers.iter().map(|l| l.0).collect();
    Ok(Out::json(
        json!({"ok": true, "artboard": new, "layers": ids}),
    ))
}

fn layer_lock_all(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let locked = a.flag("locked").unwrap_or(true);
    let mut changed = 0;
    ui.api_run(|ui| changed = ui.lock_all_layers(locked))?;
    Ok(Out::json(
        json!({"ok": true, "locked": locked, "changed": changed}),
    ))
}

fn view_zoom_to(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if a.has("layer") {
        let id = a.layer(ui, "layer")?;
        ui.zoom_to_layer(id).map_err(ApiError::new)?;
    } else {
        ui.zoom_to_selection().map_err(ApiError::new)?;
    }
    Ok(Out::ok("zoomed"))
}

fn doc_crop_ratio(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let text = a.text("ratio").unwrap_or("");
    let ratio = parse_ratio(text).ok_or_else(|| {
        ApiError::new(format!(
            "\"{text}\" is not a ratio: write it as \"16:9\", \"4/3\" or a number such as 1.5"
        ))
    })?;
    let anchor = Anchor::from_name(a.text("anchor").unwrap_or("center"))
        .ok_or_else(|| ApiError::new("anchor is not one of the listed names"))?;
    let region = match a.rect("region") {
        Some([x, y, w, h]) => {
            if w < 1.0 || h < 1.0 || w > 30_000.0 || h > 30_000.0 || x.abs() > 1e6 || y.abs() > 1e6
            {
                return Err(ApiError::new(
                    "the region must be 1 to 30000 pixels wide and high",
                ));
            }
            Some((
                x.round() as i32,
                y.round() as i32,
                w.round() as u32,
                h.round() as u32,
            ))
        }
        None => None,
    };
    let mut result = Err("nothing happened".to_string());
    ui.api_run(|ui| result = ui.crop_to_ratio(ratio, anchor, region))?;
    let b = result.map_err(ApiError::new)?;
    let (w, h) = ui.doc.canvas_size();
    Ok(Out::json(json!({
        "ok": true,
        "crop": [b.x0, b.y0, b.width(), b.height()],
        "canvas": [w, h],
    })))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::api::host::test_link;
    use crate::app::Ui;

    fn ui() -> Ui {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        ui
    }

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    fn new_doc(ui: &mut Ui, w: u32, h: u32) {
        call(ui, "doc_new", json!({"width": w, "height": h})).unwrap();
    }

    #[test]
    fn crop_ratio_makes_the_ratio_and_undoes() {
        let mut ui = ui();
        new_doc(&mut ui, 1000, 800);
        let steps = ui.history.len();
        let r = call(
            &mut ui,
            "doc_crop_ratio",
            json!({"ratio": "16:9", "anchor": "top"}),
        )
        .unwrap();
        assert_eq!(r["canvas"], json!([1000, 563]));
        assert_eq!(r["crop"], json!([0, 0, 1000, 563]));
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        ui.undo();
        assert_eq!(ui.doc.canvas_size(), (1000, 800));
        // Inside a region, with a tall ratio.
        let r = call(
            &mut ui,
            "doc_crop_ratio",
            json!({"ratio": "1:2", "region": [100, 100, 400, 600], "anchor": "right"}),
        )
        .unwrap();
        assert_eq!(r["crop"], json!([200, 100, 300, 600]));
        assert_eq!(ui.doc.canvas_size(), (300, 600));
        // Bad input is taught, not accepted.
        let e = call(&mut ui, "doc_crop_ratio", json!({"ratio": "wide"})).unwrap_err();
        assert!(e.contains("not a ratio"), "{e}");
        let e = call(
            &mut ui,
            "doc_crop_ratio",
            json!({"ratio": "1:1", "region": [0, 0, 0, 5]}),
        )
        .unwrap_err();
        assert!(!e.is_empty());
    }

    #[test]
    fn locking_every_layer_is_one_undo_step() {
        let mut ui = ui();
        new_doc(&mut ui, 64, 48);
        call(&mut ui, "layer_add_pixel", json!({"name": "A"})).unwrap();
        call(&mut ui, "layer_add_pixel", json!({"name": "B"})).unwrap();
        let ids = ui.doc.walk();
        assert!(ids.len() >= 3);
        let steps = ui.history.len();
        let r = call(&mut ui, "layer_lock_all", json!({})).unwrap();
        assert_eq!(r["changed"], json!(ids.len()));
        assert!(ids.iter().all(|&i| ui.doc.layer(i).unwrap().locked));
        assert_eq!(ui.history.len(), steps + 1);
        // Locking again changes nothing and says so.
        let r = call(&mut ui, "layer_lock_all", json!({"locked": true})).unwrap();
        assert_eq!(r["changed"], json!(0));
        let r = call(&mut ui, "layer_lock_all", json!({"locked": false})).unwrap();
        assert_eq!(r["changed"], json!(ids.len()));
        assert!(ids.iter().all(|&i| !ui.doc.layer(i).unwrap().locked));
        ui.undo();
        assert!(ids.iter().all(|&i| ui.doc.layer(i).unwrap().locked));
    }

    #[test]
    fn zoom_to_a_layer_or_the_selection_sets_the_view() {
        let mut ui = ui();
        new_doc(&mut ui, 200, 100);
        let r = call(&mut ui, "layer_add_pixel", json!({"name": "Dot"})).unwrap();
        let id = r["layer"].as_u64().unwrap().to_string();
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [20, 10, 40, 30], "color": "#ff0000"}),
        )
        .unwrap();
        ui.view.pending = None;
        call(&mut ui, "view_zoom_to", json!({"layer": id})).unwrap();
        assert!(matches!(
            ui.view.pending,
            Some(crate::canvas::ViewCmd::FitRect([x0, y0, x1, y1]))
                if (x0, y0, x1, y1) == (20.0, 10.0, 60.0, 40.0)
        ));
        // No selection: a clear message.
        ui.view.pending = None;
        let e = call(&mut ui, "view_zoom_to", json!({})).unwrap_err();
        assert!(e.contains("no selection"), "{e}");
        call(
            &mut ui,
            "selection_ellipse",
            json!({"rect": [50, 20, 100, 60]}),
        )
        .unwrap();
        call(&mut ui, "view_zoom_to", json!({})).unwrap();
        assert!(matches!(
            ui.view.pending,
            Some(crate::canvas::ViewCmd::FitRect(_))
        ));
    }

    #[test]
    fn duplicating_an_artboard_copies_its_layers_in_one_undo_step() {
        let mut ui = ui();
        new_doc(&mut ui, 200, 100);
        let r = call(&mut ui, "layer_add_pixel", json!({"name": "Dot"})).unwrap();
        let dot = r["layer"].as_u64().unwrap().to_string();
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": dot, "rect": [20, 10, 40, 30], "color": "#00ff00"}),
        )
        .unwrap();
        // Two artboards: the first holds the dot.
        call(
            &mut ui,
            "artboard_add",
            json!({"width": 200, "height": 100}),
        )
        .unwrap();
        let boards = ui.doc.artboards().len();
        assert!(boards >= 1);
        let layers_before = ui.doc.walk().len();
        let steps = ui.history.len();
        let r = call(&mut ui, "artboard_duplicate", json!({"index": 0})).unwrap();
        assert_eq!(ui.doc.artboards().len(), boards + 1);
        assert_eq!(r["artboard"], json!(boards));
        let copies = r["layers"].as_array().unwrap();
        assert!(!copies.is_empty(), "the dot was copied");
        assert!(ui.doc.walk().len() > layers_before);
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        let source = ui.doc.artboards()[0].clone();
        let copy = ui.doc.artboards()[boards].clone();
        assert!(copy.name.ends_with("copy"), "{}", copy.name);
        assert_eq!((copy.width, copy.height), (source.width, source.height));
        // The copied layer sits at the same place inside the copy as the original does in the
        // source.
        let copy_id = copies
            .iter()
            .map(|c| nvp_core::LayerId(c.as_u64().unwrap() as u32))
            .find(|&l| ui.doc.layer(l).unwrap().name.starts_with("Dot"))
            .expect("a copy of the dot");
        let b = ui.canvas_bounds(copy_id).unwrap();
        assert_eq!(
            (b.x0 as i32 - copy.x, b.y0 as i32 - copy.y),
            (20 - source.x, 10 - source.y)
        );
        ui.undo();
        assert_eq!(ui.doc.artboards().len(), boards);
        assert_eq!(ui.doc.walk().len(), layers_before);
        // A missing artboard is refused.
        let e = call(&mut ui, "artboard_duplicate", json!({"index": 9})).unwrap_err();
        assert!(e.contains("no artboard"), "{e}");
    }

    #[test]
    fn red_eye_and_colour_replace_work_by_name() {
        let mut ui = ui();
        new_doc(&mut ui, 80, 60);
        let r = call(&mut ui, "layer_add_pixel", json!({"name": "Eye"})).unwrap();
        let id = r["layer"].as_u64().unwrap().to_string();
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [0, 0, 80, 60], "color": "#808080"}),
        )
        .unwrap();
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [30, 20, 20, 20], "color": "#d02828"}),
        )
        .unwrap();
        let steps = ui.history.len();
        call(
            &mut ui,
            "paint_retouch",
            json!({"layer": id, "tool": "red_eye", "points": [40, 30], "size": 40, "strength": 1, "darken": 0.4}),
        )
        .unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        let px = call(&mut ui, "pixel_sample", json!({"x": 40, "y": 30})).unwrap();
        let rgba = &px["rgba"];
        assert!(
            rgba[0].as_u64().unwrap() < 0x80,
            "red taken out of the pupil: {px}"
        );
        assert_eq!(
            call(&mut ui, "pixel_sample", json!({"x": 5, "y": 5})).unwrap()["hex"],
            "#808080ff",
            "grey is not red eye"
        );
        // A stroke over grey only changes nothing and says so.
        let e = call(
            &mut ui,
            "paint_retouch",
            json!({"layer": id, "tool": "red_eye", "points": [8, 8], "size": 6, "strength": 1}),
        )
        .unwrap_err();
        assert!(e.contains("changed nothing"), "{e}");
        // Colour replace: the colour under the first point turns green.
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": id, "rect": [0, 0, 30, 20], "color": "#d02828"}),
        )
        .unwrap();
        call(
            &mut ui,
            "paint_retouch",
            json!({"layer": id, "tool": "colour_replace", "points": [10, 10, 12, 10], "size": 30,
                   "strength": 1, "tolerance": 0.3, "hue": 120}),
        )
        .unwrap();
        let px = call(&mut ui, "pixel_sample", json!({"x": 10, "y": 10})).unwrap();
        assert!(
            px["rgba"][1].as_u64().unwrap() > px["rgba"][0].as_u64().unwrap(),
            "red became green: {px}"
        );
        let e = call(
            &mut ui,
            "paint_retouch",
            json!({"layer": id, "tool": "colour_replace", "points": [10, 10], "hue": 400}),
        )
        .unwrap_err();
        assert!(!e.is_empty());
    }

    #[test]
    fn a_look_up_table_file_makes_an_adjustment_through_the_api() {
        let root = std::env::temp_dir().join(format!("nvp-api-lut-{}", std::process::id()));
        let other = std::env::temp_dir().join(format!("nvp-api-lut-other-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let mut lut = nvp_core::Lut3d::identity(3);
        lut.title = "Look".into();
        lut.data.iter_mut().for_each(|v| *v = 1.0 - *v);
        std::fs::write(root.join("a.cube"), nvp_io::cube::to_cube(&lut)).unwrap();
        std::fs::write(other.join("b.cube"), nvp_io::cube::to_cube(&lut)).unwrap();
        std::fs::write(root.join("bad.cube"), "LUT_1D_SIZE 3\n").unwrap();
        let mut ui = ui();
        ui.settings.agents_dirs = vec![root.clone()];
        new_doc(&mut ui, 40, 30);
        let steps = ui.history.len();
        let r = call(
            &mut ui,
            "adjustment_add",
            json!({"kind": "lut3d", "lut_path": root.join("a.cube").to_str().unwrap(), "intensity": 0.5}),
        )
        .unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        let id = nvp_core::LayerId(r["layer"].as_u64().unwrap() as u32);
        let Some(nvp_core::Adjustment::Lut3D { lut, intensity }) = ui.doc.adjustment(id) else {
            panic!("not a look-up table");
        };
        assert_eq!((lut.size, *intensity, lut.title.as_str()), (3, 0.5, "Look"));
        // The path is required, kept inside the allowed folders, and must be a real table.
        let e = call(&mut ui, "adjustment_add", json!({"kind": "lut3d"})).unwrap_err();
        assert!(e.contains("lut_path"), "{e}");
        let e = call(
            &mut ui,
            "adjustment_add",
            json!({"kind": "lut3d", "lut_path": other.join("b.cube").to_str().unwrap()}),
        )
        .unwrap_err();
        assert!(e.contains("outside"), "{e}");
        let e = call(
            &mut ui,
            "adjustment_add",
            json!({"kind": "lut3d", "lut_path": root.join("bad.cube").to_str().unwrap()}),
        )
        .unwrap_err();
        assert!(e.contains("1D"), "{e}");
        let e = call(
            &mut ui,
            "adjustment_add",
            json!({"kind": "lut3d", "lut_path": root.join("a.cube").to_str().unwrap(), "stops": 1}),
        )
        .unwrap_err();
        assert!(e.contains("no setting"), "{e}");
        // Another kind refuses the path.
        let e = call(
            &mut ui,
            "adjustment_add",
            json!({"kind": "invert", "lut_path": root.join("a.cube").to_str().unwrap()}),
        )
        .unwrap_err();
        assert!(!e.is_empty());
        // Changing only the intensity keeps the table.
        call(
            &mut ui,
            "adjustment_set",
            json!({"layer": id.0, "intensity": 1.0}),
        )
        .unwrap();
        let Some(nvp_core::Adjustment::Lut3D { lut, intensity }) = ui.doc.adjustment(id) else {
            panic!();
        };
        assert_eq!((lut.size, *intensity), (3, 1.0));
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&other).ok();
    }
}
