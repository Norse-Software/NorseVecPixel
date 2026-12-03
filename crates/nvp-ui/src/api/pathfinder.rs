//! Pathfinder operations, the Shape Builder, contours and releasing compound paths.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LAYERS: Param = Param::req(
    "layers",
    Ty::Layers,
    "Two or more filled shape layers with the same parent. Their stacking order decides which \
     is on top.",
);

const REGIONS: &[Param] = &[LAYERS];

const BUILDER: &[Param] = &[
    LAYERS,
    Param::opt(
        "keep_regions",
        Ty::Numbers,
        "Region numbers (from shape_regions) to merge into ONE new shape. The merged shape takes \
         the look of the topmost shape among them.",
    ),
    Param::opt(
        "delete_regions",
        Ty::Numbers,
        "Region numbers to remove. Regions that are in neither list stay as separate shapes.",
    ),
];

const PATHFINDER: &[Param] = &[
    LAYERS,
    Param::req(
        "op",
        Ty::Enum(&["divide", "trim", "merge", "crop", "outline", "minus_back"]),
        "divide: cut the shapes into the pieces their outlines make, each with the look of the \
         topmost shape over it. trim: remove the parts of lower shapes that are hidden (strokes \
         are dropped). merge: trim, then join pieces with the same solid fill. crop: keep what \
         is inside the topmost shape; that shape disappears. outline: turn fills into strokes \
         (also works on one shape). minus_back: the topmost shape with everything behind it \
         cut away.",
    ),
];

const CONTOUR: &[Param] = &[
    Param::req("layer", Ty::Layer, "A shape layer."),
    Param::req(
        "steps",
        Ty::Int { min: 1, max: 100 },
        "How many concentric copies.",
    ),
    Param::req(
        "distance",
        Ty::Num {
            min: -1000.0,
            max: 1000.0,
        },
        "Distance between copies in pixels. Positive goes outwards (copies lie below the \
         shape), negative inwards (copies lie above it). Copies that collapse are left out.",
    ),
    Param::opt(
        "sharp_corners",
        Ty::Bool,
        "Keep corners sharp instead of rounding them (default false).",
    ),
];

const RELEASE: &[Param] = &[Param::req(
    "layer",
    Ty::Layer,
    "A shape layer made of several outlines.",
)];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "shape_regions",
        group: Group::Read,
        summary: "List the pieces the outlines of several shapes cut the plane into.",
        help: "Preview for shape_builder; changes nothing. Returns regions with a number, the \
               layers that cover each (bottom first), the area in square pixels and the \
               bounding box [x, y, width, height] in the parent's coordinates. The numbers are \
               only valid until a layer is changed.",
        params: REGIONS,
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: shape_regions,
    },
    Spec {
        name: "shape_builder",
        group: Group::Edit,
        summary: "Shape Builder: merge or delete regions made by overlapping shapes.",
        help: "Take the region numbers from shape_regions. The originals are replaced by new \
               shape layers, one per remaining region plus one for the merged regions; returns \
               their ids bottom first. With neither list given nothing is done. One undo step.",
        params: BUILDER,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_builder,
    },
    Spec {
        name: "shape_pathfinder",
        group: Group::Edit,
        summary: "Divide, trim, merge, crop, outline or minus-back a stack of shapes.",
        help: "The originals are replaced by new shape layers; returns their ids bottom first. \
               Needs two or more filled shapes (outline also accepts one). One undo step.",
        params: PATHFINDER,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_pathfinder,
    },
    Spec {
        name: "shape_contour",
        group: Group::Edit,
        summary: "Make concentric copies of a shape's outline in a group.",
        help: "The shape and its copies are put in a new group; returns the group and the copy \
               ids. One undo step.",
        params: CONTOUR,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_contour,
    },
    Spec {
        name: "shape_release_compound",
        group: Group::Edit,
        summary: "Split a shape with several outlines into one shape per outline.",
        help: "Each outline becomes a filled shape of its own with the look of the original, so \
               holes turn into filled shapes. Returns the new layer ids. One undo step.",
        params: RELEASE,
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: shape_release_compound,
    },
];

fn ids_json(ids: &[nvp_core::LayerId]) -> Vec<u32> {
    ids.iter().map(|i| i.0).collect()
}

fn indices(a: &Args, name: &str) -> Result<Vec<usize>, ApiError> {
    a.numbers(name)
        .unwrap_or_default()
        .into_iter()
        .map(|v| {
            if v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v < 1.0e6 {
                Ok(v as usize)
            } else {
                Err(ApiError::new(format!(
                    "{v} is not a region number: use whole numbers from 0"
                )))
            }
        })
        .collect()
}

fn shape_regions(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    let stack = ui.shape_regions_of(&ids).map_err(ApiError::new)?;
    let regions: Vec<_> = stack
        .regions
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let b = r.bounds().unwrap_or((0.0, 0.0, 0.0, 0.0));
            json!({
                "id": i,
                "layers": r.members.iter().map(|&m| stack.ids[m].0).collect::<Vec<_>>(),
                "area": r.area.round(),
                "bounds": [b.0.floor(), b.1.floor(), (b.2 - b.0).ceil(), (b.3 - b.1).ceil()],
            })
        })
        .collect();
    Ok(Out::json(
        json!({"layers": ids_json(&stack.ids), "regions": regions}),
    ))
}

fn run(
    ui: &mut Ui,
    f: impl FnOnce(&mut Ui) -> Result<Vec<nvp_core::LayerId>, String>,
) -> Result<Vec<nvp_core::LayerId>, ApiError> {
    let mut result = Err(String::new());
    ui.api_run(|ui| {
        result = f(ui);
        if let Err(e) = &result {
            ui.message = Some(e.clone());
        }
    })?;
    result.map_err(ApiError::new)
}

fn shape_builder(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    let keep = indices(a, "keep_regions")?;
    let del = indices(a, "delete_regions")?;
    let made = run(ui, |ui| ui.run_shape_builder(&ids, &keep, &del))?;
    Ok(Out::json(json!({"layers": ids_json(&made)})))
}

fn shape_pathfinder(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    let op = nvp_vector::Pathfinder::from_id(a.text("op").unwrap_or(""))
        .ok_or_else(|| ApiError::new("unknown op"))?;
    let made = run(ui, |ui| ui.run_pathfinder_on(&ids, op))?;
    Ok(Out::json(json!({"layers": ids_json(&made)})))
}

fn shape_contour(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let steps = a.int("steps").unwrap_or(1).max(1) as usize;
    let distance = a.num("distance").unwrap_or(0.0) as f32;
    let sharp = a.flag("sharp_corners").unwrap_or(false);
    let made = run(ui, |ui| ui.make_contour(id, steps, distance, sharp))?;
    let group = made
        .first()
        .and_then(|&m| ui.doc.layer(m))
        .and_then(|l| l.parent)
        .map(|g| g.0);
    Ok(Out::json(
        json!({"group": group, "layers": ids_json(&made)}),
    ))
}

fn shape_release_compound(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let made = run(ui, |ui| ui.release_compound(id))?;
    Ok(Out::json(json!({"layers": ids_json(&made)})))
}
