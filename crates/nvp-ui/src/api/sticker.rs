//! `meme_sticker`: a die-cut sticker border round a layer, on a canvas cut to the sticker.

use nvp_core::filter::StickerOutline;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::stickerui::StickerSpec;

const PX: Ty = Ty::Num {
    min: 0.0,
    max: 256.0,
};
const UNIT: Ty = Ty::Num { min: 0.0, max: 1.0 };

pub static SPECS: &[Spec] = &[Spec {
    name: "meme_sticker",
    group: Group::Edit,
    summary: "Make a sticker of a layer: a solid border (and an optional cut line) round the \
              picture's transparency, on a canvas cut to the sticker with a margin.",
    help: "The border is a live Sticker Outline filter in a group with the layer, so it can be \
           changed afterwards with filter_set (width, color, width2, color2 ...). The shape it \
           follows is every pixel of the layer whose alpha is at least one half; cut = alpha \
           (default) uses the layer's own transparency, so cut the subject out first (a mask \
           from selection_quick or select-and-mask, or ai_remove_background; a masked layer is \
           outlined as it looks). width is the border in pixels (0 to 256), width2 and color2 a \
           second ring beyond it (the cut line, opacity2 0 = none), corners round or hard. With \
           fit_canvas (default true) the canvas is cut to the sticker plus margin pixels of \
           transparent room, square when square is true. One undo step; the answer names the \
           filter layer, the group and the canvas size.",
    params: &[
        Param::opt(
            "layer",
            Ty::Layer,
            "The picture's layer. Default: the selected layer.",
        ),
        Param::opt("width", PX, "Border width in pixels, 0 to 256. Default 12."),
        Param::opt("color", Ty::Color, "Border colour. Default white."),
        Param::opt("opacity", UNIT, "Border opacity, 0 to 1. Default 1."),
        Param::opt(
            "width2",
            PX,
            "Cut line: how far it reaches beyond the border, pixels. Default 0.",
        ),
        Param::opt("color2", Ty::Color, "Cut line colour. Default black."),
        Param::opt(
            "opacity2",
            UNIT,
            "Cut line opacity, 0 to 1; 0 (default) = no cut line.",
        ),
        Param::opt(
            "corners",
            Ty::Enum(&["round", "hard"]),
            "round (default): the border is an offset of the shape; hard: square corners.",
        ),
        Param::opt(
            "cut",
            Ty::Enum(&["alpha", "none"]),
            "alpha (default) and none both follow the layer's own transparency; the picture is \
             never changed here.",
        ),
        Param::opt(
            "margin",
            Ty::Int { min: 0, max: 2000 },
            "Transparent room round the border, pixels. Default 8.",
        ),
        Param::opt(
            "fit_canvas",
            Ty::Bool,
            "Cut the canvas to the sticker (default true).",
        ),
        Param::opt(
            "square",
            Ty::Bool,
            "Make that canvas square, the sticker centred. Default false.",
        ),
    ],
    needs_doc: true,
    changes_doc: true,
    destructive: false,
    handler: meme_sticker,
}];

fn meme_sticker(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = if a.has("layer") {
        a.layer(ui, "layer")?
    } else {
        ui.selected
            .ok_or_else(|| ApiError::new("select a layer or give layer"))?
    };
    let std = StickerOutline::standard();
    let colour = |name: &str, default: [f32; 3]| {
        a.color(name).map_or(default, |c| {
            [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0)
        })
    };
    let outline = StickerOutline {
        color: colour("color", std.color),
        opacity: a.num("opacity").map_or(1.0, |v| v as f32),
        width: a.num("width").map_or(std.width, |v| v as f32),
        color2: colour("color2", std.color2),
        opacity2: a.num("opacity2").map_or(0.0, |v| v as f32),
        width2: a.num("width2").map_or(0.0, |v| v as f32),
        corners: u32::from(a.text("corners") == Some("hard")),
    };
    // Bring every number into range the way a saved file would.
    let outline = StickerOutline::from_params(&outline.params())
        .ok_or_else(|| ApiError::new("the settings do not fit"))?;
    let spec = StickerSpec {
        outline,
        margin: a.int("margin").unwrap_or(8).clamp(0, 2000) as u32,
        fit_canvas: a.flag("fit_canvas").unwrap_or(true),
        square: a.flag("square").unwrap_or(false),
    };
    let mut made = None;
    let mut failed = None;
    ui.api_run(|ui| match ui.make_sticker(layer, &spec) {
        Ok(m) => made = Some(m),
        Err(e) => failed = Some(e),
    })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    let m = made.ok_or_else(|| ApiError::new("nothing was made"))?;
    Ok(Out::json(json!({
        "ok": true,
        "filter": m.filter.0,
        "group": m.group.map(|g| g.0),
        "canvas": [m.canvas.0, m.canvas.1],
    })))
}

#[cfg(test)]
mod tests {
    use nvp_core::{Document, Filter, LayerKind};
    use serde_json::json;

    use super::super::tests::{call, ui};

    /// A program with a 20 x 14 red blob at (30, 20) on a transparent 120 x 80 canvas.
    fn ui_with_blob() -> crate::app::Ui {
        let mut doc = Document::new(120, 80, 72.0);
        let id = doc
            .add_layer(None, "Blob", LayerKind::Pixel)
            .expect("layer");
        doc.pixels_mut(id)
            .expect("pixels")
            .fill_rect(30, 20, 20, 14, [220, 30, 30, 255]);
        let mut ui = ui();
        ui.replace_document(doc, None);
        ui.selected = Some(id);
        ui
    }

    #[test]
    fn meme_sticker_adds_a_live_outline_and_cuts_the_canvas_in_one_undo_step() {
        let mut ui = ui_with_blob();
        let steps = ui.history.labels().count();
        let r = call(
            &mut ui,
            "meme_sticker",
            json!({"width": 10, "margin": 4, "width2": 3, "opacity2": 1, "color2": "#000000"}),
        )
        .unwrap();
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step: {r}");
        // 20 x 14 blob + 13 outline + 4 margin on every side.
        assert_eq!(r["canvas"], json!([54, 48]), "{r}");
        assert_eq!(ui.doc.canvas_size(), (54, 48));
        let id = nvp_core::LayerId(r["filter"].as_u64().unwrap() as u32);
        let Some(Filter::StickerOutline(s)) = ui.doc.filter(id).copied() else {
            panic!("a sticker outline filter: {r}");
        };
        assert_eq!((s.width, s.width2, s.opacity2), (10.0, 3.0, 1.0));
        // The outline can be changed afterwards.
        call(
            &mut ui,
            "filter_set",
            json!({"layer": id.0.to_string(), "width": 6, "corners": 1}),
        )
        .unwrap();
        // The picture is still there, and a border pixel next to it is white and opaque.
        let inside = call(&mut ui, "pixel_sample", json!({"x": 27, "y": 24})).unwrap();
        assert_eq!(inside["hex"], "#dc1e1eff", "{inside}");
        let border = call(&mut ui, "pixel_sample", json!({"x": 12, "y": 24})).unwrap();
        assert_eq!(border["hex"], "#ffffffff", "{border}");
        let corner = call(&mut ui, "pixel_sample", json!({"x": 0, "y": 0})).unwrap();
        assert_eq!(corner["rgba"][3], 0, "transparent room all round");
        // The edit of the outline was one step, the sticker itself another.
        call(&mut ui, "history_undo", json!({})).unwrap();
        call(&mut ui, "history_undo", json!({})).unwrap();
        assert_eq!(
            ui.doc.canvas_size(),
            (120, 80),
            "undo takes the sticker back"
        );
    }

    #[test]
    fn meme_sticker_squares_the_canvas_keeps_it_on_request_and_refuses_odd_input() {
        let mut ui = ui_with_blob();
        let r = call(
            &mut ui,
            "meme_sticker",
            json!({"width": 5, "margin": 0, "square": true}),
        )
        .unwrap();
        let c = r["canvas"].as_array().unwrap();
        assert_eq!(c[0], c[1], "{r}");
        assert_eq!(c[0], 30, "30 = 20 + 2 x 5");
        let mut ui = ui_with_blob();
        let e = call(&mut ui, "meme_sticker", json!({"width": 5000})).unwrap_err();
        assert!(e.contains("width"), "{e}");
        let r = call(
            &mut ui,
            "meme_sticker",
            json!({"width": 256, "fit_canvas": false, "layer": "Blob"}),
        )
        .unwrap();
        assert_eq!(r["canvas"], json!([120, 80]), "the canvas is kept: {r}");
        let id = nvp_core::LayerId(r["filter"].as_u64().unwrap() as u32);
        let Some(Filter::StickerOutline(s)) = ui.doc.filter(id).copied() else {
            panic!("a sticker outline");
        };
        assert_eq!(s.width, 256.0);
        // An empty layer, a filter layer and bad words are refused with a reason.
        let mut ui = ui_with_blob();
        let e = call(&mut ui, "layer_add_pixel", json!({"name": "Empty"})).unwrap();
        let e = call(
            &mut ui,
            "meme_sticker",
            json!({"layer": e["layer"].to_string()}),
        )
        .unwrap_err();
        assert!(e.contains("empty") || e.contains("no pixels"), "{e}");
        let e = call(&mut ui, "meme_sticker", json!({"corners": "pointy"})).unwrap_err();
        assert!(e.contains("corners"), "{e}");
        let e = call(&mut ui, "meme_sticker", json!({"width": "wide"})).unwrap_err();
        assert!(e.contains("width"), "{e}");
    }
}
