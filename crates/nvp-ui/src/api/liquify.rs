//! Liquify and spot healing for agents.

use nvp_core::StrokeRecorder;
use nvp_raster::{DisplacementMap, LiquifyMode};

use super::content::plain_pixel_layer;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "paint_liquify",
        group: Group::Edit,
        summary: "Push, twirl, pucker or bloat the pixels of a pixel layer along a path (liquify).",
        help: "The points are canvas pixels: [x0, y0, x1, y1, ...], at most 2000 points; the brush \
               moves along the path like a mouse stroke. push drags pixels along the path, \
               twirl_cw and twirl_ccw turn them around the brush, pucker pulls them towards the \
               brush centre, bloat pushes them away, reconstruct brings an earlier distortion \
               back (it only has an effect inside the same call), freeze and thaw change nothing \
               by themselves. Use a path with at least two points for push. strength is 0 to 1; \
               0 changes nothing, 1 drags the pixels along with the brush. Limited to the pixel \
               selection; one undo step. The layer must be a plain, unlocked pixel layer without a \
               warp. A moved, scaled or rotated layer is liquified where it is shown (the size is \
               in canvas pixels), but not together with a selection: apply its transform \
               (layer_apply_transform) or deselect first.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req(
                "mode",
                Ty::Enum(&[
                    "push",
                    "twirl_cw",
                    "twirl_ccw",
                    "pucker",
                    "bloat",
                    "reconstruct",
                    "freeze",
                    "thaw",
                ]),
                "What the brush does.",
            ),
            Param::req("points", Ty::Numbers, "x, y pairs in canvas pixels."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 2.0,
                    max: 2000.0,
                },
                "Brush diameter in pixels, default 100.",
            ),
            Param::opt(
                "strength",
                Ty::Num { min: 0.0, max: 1.0 },
                "How strong each dab is, default 0.5.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_liquify,
    },
    Spec {
        name: "paint_spot_heal",
        group: Group::Edit,
        summary: "Remove small blemishes from a pixel layer; the source is found automatically.",
        help: "The points are canvas pixels: [x0, y0, x1, y1, ...], at most 2000 points. At each \
               dab the program looks around the spot for the place whose surroundings match best, \
               copies it over and blends in the colour. Make size a little larger than the \
               blemish. Limited to the pixel selection; one undo step. The layer must be a plain, \
               unlocked pixel layer that has not been moved or rotated.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("points", Ty::Numbers, "x, y pairs in canvas pixels."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 2.0,
                    max: 2000.0,
                },
                "Brush diameter in pixels, default 24.",
            ),
            Param::opt(
                "hardness",
                Ty::Num { min: 0.0, max: 1.0 },
                "0 soft edge, 1 hard; default 0.5.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_spot_heal,
    },
];

fn path_points(a: &Args) -> Result<Vec<(f32, f32)>, ApiError> {
    let pts = a.numbers("points").unwrap_or_default();
    if pts.len() < 2 || !pts.len().is_multiple_of(2) || pts.len() > 4000 {
        return Err(ApiError::new("\"points\" is x, y pairs: 1 to 2000 points"));
    }
    Ok(pts.chunks(2).map(|p| (p[0] as f32, p[1] as f32)).collect())
}

fn paint_liquify(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let eff = ui.doc.effective_transform(id);
    if eff.is_identity() {
        plain_pixel_layer(ui, id)?;
    } else {
        // The checks of `plain_pixel_layer` except the transform, which is handled here.
        if let Some((kind, locked)) = ui.doc.layer(id).map(|l| (l.kind, l.locked)) {
            if kind != nvp_core::LayerKind::Pixel
                || ui.doc.text(id).is_some()
                || ui.doc.vector(id).is_some()
                || ui.doc.table(id).is_some()
                || ui.doc.imageframe(id).is_some()
            {
                return Err(ApiError::new(format!(
                    "layer {} is not a plain pixel layer (rasterise it first with layer_rasterise)",
                    id.0
                )));
            }
            if locked {
                return Err(ApiError::new(format!(
                    "layer {} is locked: unlock it first",
                    id.0
                )));
            }
        }
        if ui.doc.selection().is_some() {
            return Err(ApiError::new(format!(
                "layer {} is moved, scaled or rotated and a selection is active: apply the \
                 layer's transform (layer_apply_transform) or deselect first",
                id.0
            )));
        }
    }
    if ui.doc.layer(id).is_some_and(|l| l.warp.is_some()) {
        return Err(ApiError::new(format!(
            "layer {} has a perspective or mesh warp: apply or reset the warp first",
            id.0
        )));
    }
    ui.liquify_commit();
    let inverse = eff
        .inverse()
        .ok_or_else(|| ApiError::new("the layer's transform cannot be undone (scale 0?)"))?;
    let pts: Vec<(f32, f32)> = path_points(a)?
        .into_iter()
        .map(|p| inverse.apply(p))
        .collect();
    let mode = LiquifyMode::from_code(a.text("mode").unwrap_or("push"))
        .ok_or_else(|| ApiError::new("unknown mode"))?;
    let (sx, sy) = eff.scale();
    let layer_scale = ((sx.abs() + sy.abs()) / 2.0).max(1e-3);
    let radius = (a.num("size").unwrap_or(100.0) as f32 / 2.0 / layer_scale).max(1.0);
    let strength = a.num("strength").unwrap_or(0.5) as f32;
    let Some(original) = ui.doc.pixels(id).cloned() else {
        return Err(ApiError::new("the layer has no pixels"));
    };
    let mut map = DisplacementMap::new(
        original.width(),
        original.height(),
        crate::liquifyui::FIELD_CELL,
    );
    let (mut lo, mut hi) = (pts[0], pts[0]);
    let mut from = pts[0];
    for &to in &pts {
        map.stroke_segment(mode, from, to, radius, strength);
        from = to;
        lo = (lo.0.min(to.0), lo.1.min(to.1));
        hi = (hi.0.max(to.0), hi.1.max(to.1));
    }
    if map.is_zero() {
        return Err(ApiError::new(
            "the stroke changed nothing (strength 0, a push needs a path with length, or the mode only protects)",
        ));
    }
    let pad = radius + map.cell() * 2.0;
    let rect = (
        (lo.0 - pad).floor().max(0.0) as u32,
        (lo.1 - pad).floor().max(0.0) as u32,
        (hi.0 + pad).ceil().max(0.0) as u32,
        (hi.1 + pad).ceil().max(0.0) as u32,
    );
    let mut rec = StrokeRecorder::new(id);
    if let Some((img, sel)) = ui.doc.pixels_and_selection(id) {
        nvp_raster::liquify::apply_rect(&original, img, &map, sel, rect, |im, k| {
            rec.touch(im, k);
        });
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => ui.api_record(Box::new(cmd.labelled("Liquify"))),
        None => {
            return Err(ApiError::new(
                "the stroke changed nothing (outside the layer or the selection, or over empty pixels?)",
            ));
        }
    }
    Ok(Out::ok("liquified"))
}

fn paint_spot_heal(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    plain_pixel_layer(ui, id)?;
    let pts = path_points(a)?;
    let brush = nvp_raster::Brush {
        radius: (a.num("size").unwrap_or(24.0) as f32 / 2.0).max(1.0),
        hardness: a.num("hardness").unwrap_or(0.5) as f32,
        ..nvp_raster::Brush::default()
    };
    let mut rec = StrokeRecorder::new(id);
    let mut path = nvp_raster::StrokePath::new();
    if let Some((img, sel)) = ui.doc.pixels_and_selection(id) {
        for p in &pts {
            path.walk(&brush, p.0, p.1, |x, y| {
                nvp_raster::spot_heal_dab(img, &mut rec, &brush, sel, x, y);
            });
        }
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => ui.api_record(Box::new(cmd.labelled("Spot heal"))),
        None => {
            return Err(ApiError::new(
                "the stroke changed nothing (no matching source nearby, nothing to change there, or outside the layer or the selection?)",
            ));
        }
    }
    Ok(Out::ok("healed"))
}
