//! Vector > Arrange Along Path and Layer > Select Similar Layers, called by name.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::arrangeui::{ArrangeOptions, Mode, Order, PathAfter, SimilarBy, Source};

const ORDERS: &[&str] = &["layers", "selection", "name", "colour", "random"];

const ARRANGE: &[Param] = &[
    Param::opt(
        "path",
        Ty::Layer,
        "The shape layer to follow (open or closed; with several subpaths the longest is used), \
         or a group of shapes (every visible shape in it counts, holes of compound shapes stay \
         empty). For mode=fill it must be closed. Needed unless area=selection.",
    ),
    Param::opt(
        "area",
        Ty::Enum(&["path", "selection"]),
        "path (default): use `path`. selection: use the outline of the pixel selection instead \
         (traced where it is half selected), so an area can be filled without drawing a shape.",
    ),
    Param::opt(
        "objects",
        Ty::Layers,
        "The layers to arrange (any kind: shapes, text, pictures, groups). Default: the \
         selected layers except the path, so more than 500 objects can be arranged by \
         selecting them first (layer_select_similar).",
    ),
    Param::opt(
        "mode",
        Ty::Enum(&["along", "fill"]),
        "along (default): on the outline. fill: spread evenly inside the closed path, holes \
         left empty.",
    ),
    Param::opt(
        "spacing",
        Ty::Num {
            min: -10_000.0,
            max: 100_000.0,
        },
        "Along: pixels from the middle of one object to the next (with by_size: the gap \
         between their edges, may be negative). Leave out to spread exactly the objects over \
         the whole range (an open path gets one at each end). Fill: the gap between \
         neighbours' bounding circles with by_size, else the distance between middles; leave \
         out to fill the whole area.",
    ),
    Param::opt(
        "by_size",
        Ty::Bool,
        "Space by the objects' own sizes (default false): along a path the spacing is the gap \
         between the objects' edges, inside a shape every object keeps room for its own \
         bounding circle so large and small ones neither overlap nor leave holes. No effect \
         with size=fit.",
    ),
    Param::opt(
        "end",
        Ty::Num {
            min: 0.0,
            max: 100.0,
        },
        "Along: where the range ends, in percent of the path's length (default: the whole \
         path from `start`). On a closed path the range may run past the start point; on an \
         open path it must not end before `start`.",
    ),
    Param::opt(
        "upright",
        Ty::Bool,
        "Along, with follow: objects that would stand upside down are turned half round \
         (default false).",
    ),
    Param::opt(
        "scale_start",
        Ty::Num {
            min: 1.0,
            max: 10_000.0,
        },
        "Along: size in percent at the start of the range (default 100), changing evenly to \
         `scale_end`.",
    ),
    Param::opt(
        "scale_end",
        Ty::Num {
            min: 1.0,
            max: 10_000.0,
        },
        "Along: size in percent at the end of the range (default 100).",
    ),
    Param::opt(
        "random_scale_min",
        Ty::Num {
            min: 1.0,
            max: 10_000.0,
        },
        "Every object gets a random size between random_scale_min and random_scale_max \
         percent (seeded; default 100 and 100 = off).",
    ),
    Param::opt(
        "random_scale_max",
        Ty::Num {
            min: 1.0,
            max: 10_000.0,
        },
        "See random_scale_min.",
    ),
    Param::opt(
        "edge",
        Ty::Enum(&["inside", "overhang"]),
        "Fill: inside (default) keeps every object wholly inside the area; overhang only keeps \
         the middles inside.",
    ),
    Param::opt(
        "margin",
        Ty::Num {
            min: 0.0,
            max: 100_000.0,
        },
        "Fill: pixels kept free along the outline (default 0).",
    ),
    Param::opt(
        "no_overlap",
        Ty::Bool,
        "Fill: push apart objects whose bounding circles still overlap (default false).",
    ),
    Param::opt(
        "largest_first",
        Ty::Bool,
        "Fill: place the biggest objects first (default true). false = place them in the \
         order given by `order`, so the first ones get the best spots.",
    ),
    Param::opt(
        "start",
        Ty::Num {
            min: 0.0,
            max: 100.0,
        },
        "Where the first object goes, in percent of the path's length (default 0).",
    ),
    Param::opt(
        "reverse",
        Ty::Bool,
        "Walk the path the other way (default false).",
    ),
    Param::opt(
        "follow",
        Ty::Bool,
        "Turn each object to the direction of the path (default true; along only).",
    ),
    Param::opt(
        "angle",
        Ty::Num {
            min: -360.0,
            max: 360.0,
        },
        "Degrees added to every object's turn (default 0).",
    ),
    Param::opt(
        "random_turn",
        Ty::Num {
            min: 0.0,
            max: 180.0,
        },
        "Each object is also turned by a random amount up to this many degrees either way \
         (default 0, seeded).",
    ),
    Param::opt(
        "order",
        Ty::Enum(ORDERS),
        "Which object goes first: layers (bottom to top, default), selection (the order they \
         were selected in, or the order of `objects`), name (numbers as numbers), colour (hue \
         of the fill or text colour), random (seeded).",
    ),
    Param::opt(
        "reverse_order",
        Ty::Bool,
        "Turn the order round (default false).",
    ),
    Param::opt(
        "seed",
        Ty::Int {
            min: 0,
            max: 1_000_000,
        },
        "Seed for the random order, the random turn and the fill (default 1).",
    ),
    Param::opt(
        "size",
        Ty::Enum(&["keep", "fit"]),
        "keep (default): each object keeps its size times `scale`. fit: each object is scaled so \
         its longer side is `scale` percent of the distance between neighbours.",
    ),
    Param::opt(
        "scale",
        Ty::Num {
            min: 1.0,
            max: 10_000.0,
        },
        "Percent (default 100).",
    ),
    Param::opt(
        "copy",
        Ty::Bool,
        "Arrange copies and leave the originals where they are (default false: move them).",
    ),
    Param::opt(
        "repeat",
        Ty::Bool,
        "With `spacing`: go round the objects again until the path (or, with mode=fill, the \
         area) is full; the extra places get copies (default false: objects that do not fit \
         stay where they are).",
    ),
    Param::opt(
        "path_after",
        Ty::Enum(&["keep", "hide", "delete"]),
        "What happens to the path (default keep).",
    ),
    Param::opt(
        "preview",
        Ty::Bool,
        "Only work out the places and return them; nothing changes (default false).",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "shape_arrange_along_path",
        group: Group::Edit,
        summary: "Put objects on a path (evenly or a fixed distance apart), or spread them \
                  inside a closed shape.",
        help: "Moves (or copies) the objects so their middles sit on the outline of `path`, \
               turned with it, or with mode=fill spreads them evenly inside it. The path may \
               be a shape, a group of shapes, or (area=selection) the outline of the pixel \
               selection. Locked layers, \
               adjustment and filter layers, the path itself and layers inside another chosen \
               layer are left out (counted in `skipped`). Shapes stay sharp: the move is baked \
               into their paths; other layers and groups keep it as their transform. Returns \
               the arranged layer ids (copies included), how many were copies, how many did \
               not fit (`left_over`) and were left out, and for a fill the gap aimed at, \
               how many pairs still overlap and whether the objects are too large (`crowded`). \
               One undo step. With preview=true nothing changes and the places (x, y) are \
               returned.",
        params: ARRANGE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_arrange_along_path,
    },
    Spec {
        name: "layer_select_similar",
        group: Group::View,
        summary: "Select every layer like the given ones: same name without its number, same \
                  first word, same fill colour or same kind.",
        help: "name: \"Star white 12\" finds every \"Star white N\". first_word: \"Star white \
               12\" also finds \"Star cyan 4\". colour: the same solid fill (shapes) or text \
               colour. kind: shape, text, picture, pixel, group ... Hidden and locked layers are \
               left out. The layers found become the selection (the last given layer stays \
               active when it is among them). Returns their ids and how many.",
        params: &[
            Param::opt(
                "layers",
                Ty::Layers,
                "The example layers (default: the selected layers).",
            ),
            Param::req(
                "by",
                Ty::Enum(&["name", "first_word", "colour", "kind"]),
                "What must be alike.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: layer_select_similar,
    },
];

fn options(a: &Args) -> Result<ArrangeOptions, ApiError> {
    let d = ArrangeOptions::default();
    let num = |n: &str, def: f32| a.num(n).map_or(def, |v| v as f32);
    Ok(ArrangeOptions {
        mode: match a.text("mode") {
            None => d.mode,
            Some(m) => {
                Mode::from_id(m).ok_or_else(|| ApiError::new("mode must be along or fill"))?
            }
        },
        spacing: a.num("spacing").map(|v| v as f32),
        start: num("start", d.start),
        reverse: a.flag("reverse").unwrap_or(d.reverse),
        follow: a.flag("follow").unwrap_or(d.follow),
        angle: num("angle", d.angle),
        jitter: num("random_turn", d.jitter),
        order: match a.text("order") {
            None => d.order,
            Some(o) => Order::from_id(o)
                .ok_or_else(|| ApiError::new(format!("order must be one of {ORDERS:?}")))?,
        },
        reverse_order: a.flag("reverse_order").unwrap_or(d.reverse_order),
        seed: a.int("seed").map_or(d.seed, |v| v.max(0) as u64),
        fit: a.text("size") == Some("fit"),
        scale: num("scale", d.scale),
        copy: a.flag("copy").unwrap_or(d.copy),
        repeat: a.flag("repeat").unwrap_or(d.repeat),
        path_after: match a.text("path_after") {
            None => d.path_after,
            Some(p) => PathAfter::from_id(p)
                .ok_or_else(|| ApiError::new("path_after must be keep, hide or delete"))?,
        },
        end: a.num("end").map(|v| v as f32),
        upright: a.flag("upright").unwrap_or(d.upright),
        scale_start: num("scale_start", d.scale_start),
        scale_end: num("scale_end", d.scale_end),
        scale_min: num("random_scale_min", d.scale_min),
        scale_max: num("random_scale_max", d.scale_max),
        by_size: a.flag("by_size").unwrap_or(d.by_size),
        edge: match a.text("edge") {
            None | Some("inside") => nvp_vector::FillEdge::Inside,
            Some("overhang") => nvp_vector::FillEdge::Overhang,
            Some(_) => return Err(ApiError::new("edge must be inside or overhang")),
        },
        margin: num("margin", d.margin),
        no_overlap: a.flag("no_overlap").unwrap_or(d.no_overlap),
        largest_first: a.flag("largest_first").unwrap_or(d.largest_first),
    })
}

fn shape_arrange_along_path(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let src = match a.text("area") {
        Some("selection") => Source::Selection,
        None | Some("path") => {
            if !a.has("path") {
                return Err(ApiError::new(
                    "give `path` (a shape or a group of shapes), or area=selection to use the \
                     pixel selection",
                ));
            }
            Source::Layer(a.layer(ui, "path")?)
        }
        Some(_) => return Err(ApiError::new("area must be path or selection")),
    };
    let regions = ui.arrange_regions(src).map_err(|e| {
        ApiError::new(match src {
            Source::Layer(id) => format!("layer {}: {e} (shape_add draws one)", id.0),
            Source::Selection => e,
        })
    })?;
    let path = regions.layer;
    let objects = if a.has("objects") {
        a.layers(ui, "objects")?
    } else {
        ui.selection_order()
            .into_iter()
            .filter(|&id| Some(id) != path)
            .collect()
    };
    if objects.is_empty() {
        return Err(ApiError::new(
            "no objects: give `objects` or select the layers to arrange first",
        ));
    }
    let opts = options(a)?;
    if a.flag("preview") == Some(true) {
        let plan = ui
            .arrange_plan_in(&regions, &objects, &opts)
            .map_err(ApiError::new)?;
        let places: Vec<serde_json::Value> = plan
            .placements
            .iter()
            .map(|p| json!({"layer": p.layer.0, "copy": p.copy, "x": p.at.0, "y": p.at.1}))
            .collect();
        return Ok(Out::json(json!({
            "ok": true,
            "places": places,
            "left_over": plan.left_over,
            "skipped": plan.skipped,
            "gap": plan.gap,
            "overlaps": plan.overlaps,
            "crowded": plan.crowded,
        })));
    }
    let mut result = Err(String::new());
    ui.api_run(|ui| {
        result = ui.arrange_from(src, &objects, &opts);
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    })?;
    let r = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "layers": r.placed.iter().map(|i| i.0).collect::<Vec<u32>>(),
        "copies": r.copies,
        "left_over": r.left_over,
        "skipped": r.skipped,
        "overlaps": r.overlaps,
    })))
}

fn layer_select_similar(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let by = SimilarBy::from_id(a.text("by").unwrap_or(""))
        .ok_or_else(|| ApiError::new("by must be name, first_word, colour or kind"))?;
    let base = if a.has("layers") {
        a.layers(ui, "layers")?
    } else {
        ui.selection()
    };
    if base.is_empty() {
        return Err(ApiError::new(
            "no example layer: give `layers` or select one first",
        ));
    }
    if a.has("layers") {
        ui.select_layers(&base, false);
    }
    let n = ui.select_similar(by);
    ui.message = None;
    if n == 0 {
        return Err(ApiError::new(match by {
            SimilarBy::Colour => {
                "nothing found: the example has no solid fill or text colour, or no visible \
                 unlocked layer shares it"
            }
            _ => "nothing found: no visible, unlocked layer is alike",
        }));
    }
    let ids: Vec<u32> = ui.selection().iter().map(|i| i.0).collect();
    Ok(Out::json(json!({"ok": true, "count": n, "layers": ids})))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{call, id_of, ui};

    fn shape(
        ui: &mut crate::app::Ui,
        name: &str,
        kind: &str,
        rect: [u32; 4],
        fill: &str,
    ) -> String {
        id_of(
            &call(
                ui,
                "shape_add",
                json!({"kind": kind, "rect": rect, "fill": fill, "name": name}),
            )
            .unwrap(),
            "layer",
        )
    }

    fn setup(ui: &mut crate::app::Ui) -> (Vec<String>, String) {
        call(ui, "doc_new", json!({"width": 800, "height": 600})).unwrap();
        let icons: Vec<String> = (0..6)
            .map(|i| {
                let x = 10 + i * 20;
                let fill = if i % 2 == 0 { "#ffffff" } else { "#20c0e0" };
                let name = if i % 2 == 0 {
                    format!("Star white {i}")
                } else {
                    format!("Star cyan {i}")
                };
                shape(ui, &name, "rectangle", [x, 10, 10, 10], fill)
            })
            .collect();
        let ring = shape(ui, "Ring", "ellipse", [200, 200, 200, 200], "#000000");
        (icons, ring)
    }

    #[test]
    fn shape_arrange_along_path_moves_the_objects_in_one_undo_step() {
        let mut ui = ui();
        let (icons, ring) = setup(&mut ui);
        let steps = ui.history.labels().count();
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": ring, "objects": icons, "preview": true}),
        )
        .unwrap();
        assert_eq!(r["places"].as_array().unwrap().len(), 6);
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "a preview changes nothing"
        );
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": ring, "objects": icons, "order": "name", "random_turn": 10}),
        )
        .unwrap();
        assert_eq!(r["layers"].as_array().unwrap().len(), 6);
        assert_eq!(r["copies"], 0);
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        // The objects' middles lie on the ring (centre 300,300, radius 100).
        for id in &icons {
            let b = ui
                .canvas_bounds(nvp_core::LayerId(id.parse().unwrap()))
                .unwrap()
                .center();
            let r = (b.0 - 300.0).hypot(b.1 - 300.0);
            assert!((r - 100.0).abs() < 3.0, "{r}");
        }
        ui.undo();
        assert_eq!(ui.history.labels().count(), steps);
        // Fill mode with copies and the path deleted; objects from the selection.
        call(&mut ui, "layer_select", json!({"layers": icons})).unwrap();
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": ring, "mode": "fill", "copy": true, "path_after": "delete", "size": "fit", "scale": 50}),
        )
        .unwrap();
        assert_eq!(r["copies"], 6);
        assert!(
            ui.doc
                .layer(nvp_core::LayerId(ring.parse().unwrap()))
                .is_none()
        );
        ui.undo();
        assert!(
            ui.doc
                .layer(nvp_core::LayerId(ring.parse().unwrap()))
                .is_some()
        );
    }

    #[test]
    fn shape_arrange_along_path_refuses_hostile_arguments_with_reasons() {
        let mut ui = ui();
        let (icons, ring) = setup(&mut ui);
        let steps = ui.history.labels().count();
        let bad = [
            json!({"path": ring, "objects": [ring]}),
            json!({"path": ring, "objects": []}),
            json!({"path": ring, "objects": ["no such layer"]}),
            json!({"path": ring, "objects": icons, "spacing": 0}),
            json!({"path": ring, "objects": icons, "spacing": "wide"}),
            json!({"path": ring, "objects": icons, "start": -5}),
            json!({"path": ring, "objects": icons, "start": 1.0e30}),
            json!({"path": ring, "objects": icons, "order": "sideways"}),
            json!({"path": ring, "objects": icons, "seed": -1}),
            json!({"path": ring, "objects": icons, "scale": 0}),
            json!({"path": ring, "objects": icons, "mode": "spiral"}),
            json!({"path": ring, "objects": icons, "path_after": "burn"}),
            json!({"path": ring, "objects": icons, "angle": f64::MAX}),
            json!({"path": 4_000_000_000u64, "objects": icons}),
            json!({"objects": icons}),
        ];
        for b in bad {
            let e = call(&mut ui, "shape_arrange_along_path", b.clone()).unwrap_err();
            assert!(!e.is_empty(), "{b}");
        }
        assert_eq!(ui.history.labels().count(), steps, "nothing changed");
        // Nothing selected and no objects: a reason.
        call(&mut ui, "layer_select", json!({"layers": [ring]})).unwrap();
        let e = call(&mut ui, "shape_arrange_along_path", json!({"path": ring})).unwrap_err();
        assert!(e.contains("no objects"), "{e}");
        // An open path cannot be filled.
        let line = id_of(
            &call(
                &mut ui,
                "shape_add",
                json!({"kind": "line", "points": [0, 500, 300, 500]}),
            )
            .unwrap(),
            "layer",
        );
        let e = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": line, "objects": icons, "mode": "fill"}),
        )
        .unwrap_err();
        assert!(e.contains("inside"), "{e}");
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "only the line was added"
        );
    }

    #[test]
    fn shape_arrange_along_path_fills_the_pixel_selection_and_takes_the_new_options() {
        let mut ui = ui();
        let (icons, ring) = setup(&mut ui);
        call(
            &mut ui,
            "selection_ellipse",
            json!({"rect": [400, 200, 300, 300]}),
        )
        .unwrap();
        let steps = ui.history.labels().count();
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"area": "selection", "objects": icons, "mode": "fill", "by_size": true,
                   "no_overlap": true, "edge": "inside", "margin": 5,
                   "random_scale_min": 80, "random_scale_max": 120, "preview": true}),
        )
        .unwrap();
        assert_eq!(r["places"].as_array().unwrap().len(), 6);
        assert_eq!(r["overlaps"], 0);
        assert_eq!(r["crowded"], false);
        assert!(r["gap"].as_f64().is_some());
        for p in r["places"].as_array().unwrap() {
            let (x, y) = (p["x"].as_f64().unwrap(), p["y"].as_f64().unwrap());
            assert!((x - 550.0).hypot(y - 350.0) < 150.0, "{p}");
        }
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "a preview changes nothing"
        );
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"area": "selection", "objects": icons, "mode": "fill"}),
        )
        .unwrap();
        assert_eq!(r["layers"].as_array().unwrap().len(), 6);
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        ui.undo();
        // Along the ring: part of it, upright, a size ramp and gaps by size.
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": ring, "objects": icons, "end": 50, "upright": true,
                   "scale_start": 50, "scale_end": 200, "by_size": true, "spacing": 3,
                   "repeat": true, "preview": true}),
        )
        .unwrap();
        assert!(r["places"].as_array().unwrap().len() >= 6, "{r}");
        // Fill with a fixed gap and repeat: copies until the ring is full.
        let r = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": ring, "objects": icons, "mode": "fill", "by_size": true,
                   "spacing": 6, "repeat": true, "edge": "overhang"}),
        )
        .unwrap();
        assert!(r["copies"].as_u64().unwrap() > 20, "{r}");
    }

    #[test]
    fn shape_arrange_along_path_refuses_hostile_new_options_with_reasons() {
        let mut ui = ui();
        let (icons, ring) = setup(&mut ui);
        let steps = ui.history.labels().count();
        let bad = [
            json!({"path": ring, "objects": icons, "area": "moon"}),
            json!({"area": "selection", "objects": icons}),
            json!({"path": ring, "objects": icons, "edge": "outside"}),
            json!({"path": ring, "objects": icons, "margin": -1}),
            json!({"path": ring, "objects": icons, "end": 101}),
            json!({"path": ring, "objects": icons, "end": "half"}),
            json!({"path": ring, "objects": icons, "random_scale_min": 0}),
            json!({"path": ring, "objects": icons, "random_scale_max": 1.0e9}),
            json!({"path": ring, "objects": icons, "scale_start": -5}),
            json!({"path": ring, "objects": icons, "scale_end": 0}),
            json!({"path": ring, "objects": icons, "by_size": "yes"}),
            json!({"path": ring, "objects": icons, "no_overlap": 3}),
            json!({"path": ring, "objects": icons, "spacing": -1.0e9}),
            json!({"path": ring, "objects": icons, "mode": "fill", "spacing": 0.0001,
                   "repeat": true, "by_size": true, "random_scale_min": 1,
                   "random_scale_max": 1, "scale": 1}),
        ];
        for b in bad {
            let e = call(&mut ui, "shape_arrange_along_path", b.clone()).unwrap_err();
            assert!(!e.is_empty(), "{b}");
        }
        assert_eq!(ui.history.labels().count(), steps, "nothing changed");
        let e = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"area": "selection", "objects": icons}),
        )
        .unwrap_err();
        assert!(e.contains("selection"), "{e}");
        // An open path: the end of the range must come after the start.
        let line = id_of(
            &call(
                &mut ui,
                "shape_add",
                json!({"kind": "line", "points": [0, 500, 300, 500]}),
            )
            .unwrap(),
            "layer",
        );
        let e = call(
            &mut ui,
            "shape_arrange_along_path",
            json!({"path": line, "objects": icons, "start": 60, "end": 40}),
        )
        .unwrap_err();
        assert!(e.contains("end"), "{e}");
    }

    #[test]
    fn layer_select_similar_selects_by_name_word_colour_and_kind() {
        let mut ui = ui();
        let (icons, ring) = setup(&mut ui);
        let r = call(
            &mut ui,
            "layer_select_similar",
            json!({"layers": [icons[0]], "by": "name"}),
        )
        .unwrap();
        assert_eq!(r["count"], 3);
        let r = call(
            &mut ui,
            "layer_select_similar",
            json!({"layers": [icons[0]], "by": "first_word"}),
        )
        .unwrap();
        assert_eq!(r["count"], 6);
        let r = call(
            &mut ui,
            "layer_select_similar",
            json!({"layers": [icons[1]], "by": "colour"}),
        )
        .unwrap();
        assert_eq!(r["count"], 3);
        let r = call(
            &mut ui,
            "layer_select_similar",
            json!({"layers": [ring], "by": "kind"}),
        )
        .unwrap();
        assert_eq!(r["count"], 7, "every shape");
        // Then arrange the selection (no `objects`) along the ring.
        call(
            &mut ui,
            "layer_select_similar",
            json!({"layers": [icons[0]], "by": "first_word"}),
        )
        .unwrap();
        let r = call(&mut ui, "shape_arrange_along_path", json!({"path": ring})).unwrap();
        assert_eq!(r["layers"].as_array().unwrap().len(), 6);
        assert!(call(&mut ui, "layer_select_similar", json!({"by": "sideways"})).is_err());
    }
}
