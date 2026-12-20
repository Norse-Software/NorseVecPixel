//! Which parts of a detail render are drawn at a coarser scale.
//!
//! A detail render draws the document at the screen's scale. Blurs and the layer styles built on
//! them (glows, shadows, satin, bevel, ...) scale their size with the camera, and the GPU kernels
//! have limits (`MAX_BLUR`, `MAX_STROKE_DETAIL`, ...). Before, one live filter or style that
//! passed its limit at the current zoom refused the detail render of the WHOLE document, so every
//! shape on the page showed its stored 1x pixels, enlarged. Now only the layers such a filter
//! acts on are drawn at a coarser scale (the largest at which the filter fits): the bottom part
//! of the filter's own layer list, up to and including the filter, is composited into a smaller
//! texture with the camera scaled down by `factor`, then enlarged bilinearly into the full-size
//! render, and the layers above it are drawn at full scale as before. What such a filter shows
//! is smooth at that size (a blur wider than the kernel), so the enlargement costs little.
//!
//! A filter drawn BEHIND what it acts on (outer glow, drop shadow, outside stroke) is split
//! further: the layers below it stay at full scale and only the effect is drawn coarse ("effect
//! only"), enlarged and laid behind them, so a shape with a big glow keeps sharp edges. A filter
//! that only works on single canvas pixels (emboss, pixelate, median, ...) is drawn the same way
//! on the canvas pixel grid itself (the normal 1x render of that part) and enlarged.
//!
//! The plan is one pure function of the document and the view, used by the compositor (which
//! lists to draw coarse) and by the program (at which scale to draw each shape's picture), so the
//! two always agree.

use std::collections::HashMap;

use nvp_core::{Document, Filter, LayerId, LayerKind, Transform};

use crate::compositor::DetailView;

/// The largest camera scale (target pixels per canvas pixel) at which the GPU can draw `f` in a
/// detail render: `INFINITY` when any scale works, 0 when no scale but 1:1 does (filters that
/// work on single canvas pixels).
pub fn filter_scale_limit(f: &Filter) -> f32 {
    use nvp_core::filter::{MAX_BLUR, MAX_CUTOUT_REGION, MAX_STROKE_DETAIL};
    if f.is_identity() {
        return f32::INFINITY;
    }
    let below = |limit: f32, size: f32| {
        if size > 0.0 {
            limit / size
        } else {
            f32::INFINITY
        }
    };
    match f {
        Filter::GaussianBlur { radius }
        | Filter::UnsharpMask { radius, .. }
        | Filter::Bloom { radius, .. }
        | Filter::OuterGlow { size: radius, .. }
        | Filter::DropShadow { size: radius, .. }
        | Filter::InnerShade { size: radius, .. }
        | Filter::Satin { size: radius, .. }
        | Filter::Bevel { size: radius, .. }
        | Filter::HighPass { radius }
        | Filter::LocalContrast { radius, .. }
        | Filter::Clarity { radius, .. } => below(MAX_BLUR, *radius),
        Filter::MotionBlur { length, .. } => below(400.0, *length),
        Filter::Stroke { width, .. } => below(MAX_STROKE_DETAIL, *width),
        // The distance field is made at the target's own scale; its reach must stay within what
        // the 16-bit coordinates and the pass count allow.
        Filter::StickerOutline(s) => below(nvp_core::filter::MAX_STICKER_DETAIL, s.reach() + 0.5),
        // The smoothing blur, the region disc and the Kuwahara window grow with the camera; the
        // band thresholds do not depend on scale, so the magnified look matches 1x.
        Filter::Cutout { simplicity, .. } => below(
            MAX_CUTOUT_REGION as f32,
            nvp_core::filter::cutout_region_radius(*simplicity) as f32,
        )
        .min(below(
            MAX_BLUR,
            nvp_core::filter::cutout_blur_sigma(*simplicity),
        )),
        // Their pixels belong to the canvas, which the shader finds through the camera; the
        // colour overlay works on each pixel alone.
        Filter::AddNoise { .. }
        | Filter::Vignette { .. }
        | Filter::ColorOverlay { .. }
        | Filter::LumaToAlpha
        | Filter::ColourTransform { .. }
        | Filter::GradientOverlay { .. }
        | Filter::PatternOverlay { .. } => f32::INFINITY,
        // The flare is a closed-form function of the canvas point, which the shader finds
        // through the camera: the same picture at any zoom.
        Filter::LensFlare(_) => f32::INFINITY,
        // Library effects that are a function of the canvas point and the pixel itself
        // (transitions by a map, generators, keys); the others move or sample pixels by canvas
        // distances and are drawn on the canvas grid (below).
        Filter::Fx(fx) => {
            use nvp_core::FxKind::*;
            match fx.kind {
                Dissolve | LinearWipe | ShapeWipe | ClockWipe | LumaWipe | Ramp | FourColour
                | Checkerboard | Grid | FractalNoise | Cells | Rays | ChromaKey | LumaKey
                | ColourRangeKey => f32::INFINITY,
                _ => 0.0,
            }
        }
        // Emboss looks at the next canvas pixels; ripple, twirl and spherize move pixels by
        // canvas distances the shader does not map back through the camera; median, lens blur,
        // pixelate, oil paint ... work on single canvas pixels.
        _ => 0.0,
    }
}

/// Whether the GPU can draw `f` in a detail render whose camera scale is `scale`.
pub fn filter_fits(f: &Filter, scale: f32) -> bool {
    scale <= filter_scale_limit(f)
}

/// The scale of a camera (target pixels per canvas pixel).
pub(crate) fn camera_scale(camera: Transform) -> f32 {
    camera.a.hypot(camera.b)
}

/// Texels of the coarse target kept around the part the full target needs, so that the
/// enlargement never samples past what was drawn (it would fade the view's edges).
pub(crate) const COARSE_MARGIN: f32 = 1.0;

/// `view` drawn `factor` times coarser: the camera scaled down about the target's corner (and
/// moved by `COARSE_MARGIN` texels), and a target just big enough to cover the full one when
/// enlarged again, with that margin on every side.
pub fn reduced_view(view: DetailView, factor: f32) -> DetailView {
    let side = |n: u32| ((n as f32 / factor).ceil() as u32).max(1) + 2 * COARSE_MARGIN as u32;
    DetailView {
        camera: view.camera.then(to_coarse(factor)),
        size: (side(view.size.0), side(view.size.1)),
        nearest: view.nearest,
    }
}

/// Target pixels of the full view -> texels of its `factor` times coarser view.
pub(crate) fn to_coarse(factor: f32) -> Transform {
    Transform::scale_about(1.0 / factor, 1.0 / factor, (0.0, 0.0))
        .then(Transform::translate(COARSE_MARGIN, COARSE_MARGIN))
}

/// Whether `f` is drawn BEHIND what it acts on (its picture is the input laid over the effect):
/// an outer glow, a drop shadow, a stroke outside the shape. Such a filter can be drawn alone at
/// a coarser scale (`effect only` in `filter.wgsl`) and the layers it acts on at full scale on top.
pub fn is_behind_effect(f: &Filter) -> bool {
    matches!(
        f,
        Filter::OuterGlow { .. }
            | Filter::DropShadow { .. }
            | Filter::StickerOutline(_)
            | Filter::Stroke { position: 0, .. }
    )
}

/// A view on the canvas pixel grid itself (the 1x render): filters that work on single canvas
/// pixels are drawn there exactly as in the normal render.
pub(crate) fn canvas_view(doc: &Document, nearest: bool) -> DetailView {
    let (w, h) = doc.canvas_size();
    DetailView {
        camera: Transform::IDENTITY,
        size: (w.max(1), h.max(1)),
        nearest,
    }
}

/// Whether `view` is the canvas pixel grid (`canvas_view`): every filter draws there exactly as in
/// the normal render, so nothing in it needs a coarser part.
pub fn is_canvas_grid(view: DetailView) -> bool {
    view.camera.is_identity()
}

/// The coarse bottom part of one layer list.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cut {
    /// Index of the last layer of the part.
    pub last: usize,
    /// When set, the layers before this index are drawn at the list's own scale and only the
    /// behind effects from here to `last` are drawn coarse ("effect only"), then enlarged and
    /// laid behind those layers.
    pub split: Option<usize>,
    /// The view the part is drawn with.
    pub small: DetailView,
    /// Pixels of the list's own target -> texels of `small`.
    pub to_small: Transform,
}

/// How a detail render is drawn: which layer lists start with a coarse part, and the view each
/// layer inside such a part is drawn with.
#[derive(Clone, Debug, Default)]
pub struct DetailPlan {
    /// Per layer list (the children of a group, `None` = the document's top level): its coarse
    /// bottom part.
    pub(crate) lists: HashMap<Option<LayerId>, Cut>,
    /// The view every layer inside a coarse part is drawn with (layers not listed use the full
    /// view).
    views: HashMap<LayerId, DetailView>,
    /// Layers met at the full view (to find a layer that would need two scales).
    full: std::collections::HashSet<LayerId>,
}

impl DetailPlan {
    /// The view the picture of layer `id` must be drawn with (the full `view` unless the layer
    /// sits under a filter that is drawn coarser).
    pub fn view_for(&self, id: LayerId, view: DetailView) -> DetailView {
        self.views.get(&id).copied().unwrap_or(view)
    }

    /// Whether some part of the render is drawn coarser than the view.
    pub fn is_reduced(&self) -> bool {
        !self.lists.is_empty()
    }

    /// Whether some list draws only its behind effects coarse and its layers at full scale.
    pub fn has_split(&self) -> bool {
        self.lists.values().any(|c| c.split.is_some())
    }

    /// The largest reduction of any layer (1 when nothing is reduced), for diagnostics and tests.
    pub fn largest_reduction(&self, view: DetailView) -> f32 {
        let full = camera_scale(view.camera);
        self.views
            .values()
            .map(|v| full / camera_scale(v.camera))
            .fold(1.0, f32::max)
    }

    /// The largest coarse target of the plan (to check it against the GPU's texture limit).
    pub fn largest_part(&self) -> u32 {
        self.lists
            .values()
            .map(|c| c.small.size.0.max(c.small.size.1))
            .max()
            .unwrap_or(0)
    }
}

/// The plan for a detail render of `doc` through `view`, or `None` when the GPU cannot make one
/// (a filter inside a live group that passes its limit, or a layer that would need two different
/// scales).
pub fn detail_plan(doc: &Document, view: DetailView) -> Option<DetailPlan> {
    plan_of_render(&doc.for_render(), view)
}

/// `detail_plan` for a document that is already the render copy (`Document::for_render`).
pub(crate) fn plan_of_render(doc: &Document, view: DetailView) -> Option<DetailPlan> {
    let mut plan = DetailPlan::default();
    walk_list(doc, None, doc.roots(), view, None, &mut plan)?;
    Some(plan)
}

/// Whether `f` can be drawn in a part seen through `here`.
fn fits_in(f: &Filter, here: DetailView) -> bool {
    is_canvas_grid(here) || filter_fits(f, camera_scale(here.camera))
}

/// `reduced`: the view of this list when it is drawn coarser than the full view.
fn walk_list(
    doc: &Document,
    key: Option<LayerId>,
    ids: &[LayerId],
    view: DetailView,
    reduced: Option<DetailView>,
    plan: &mut DetailPlan,
) -> Option<()> {
    let here = reduced.unwrap_or(view);
    let scale = camera_scale(here.camera);
    // The last filter that does not fit, the first one, the smallest limit up to the last, and
    // whether one of them only works on the canvas pixel grid.
    let mut last: Option<usize> = None;
    let mut first: Option<usize> = None;
    let mut limit = f32::INFINITY;
    let mut grid = false;
    if !is_canvas_grid(here) {
        for (i, &id) in ids.iter().enumerate() {
            let Some(f) = visible_filter(doc, id) else {
                continue;
            };
            if fits_in(f, here) {
                continue;
            }
            let l = filter_scale_limit(f);
            last = Some(i);
            first.get_or_insert(i);
            if l <= 0.0 {
                grid = true;
            } else {
                limit = limit.min(l);
            }
        }
    }
    let cut = last.map(|k| {
        let (small, to_small) = if grid {
            // Drawn as the normal render does, on whole canvas pixels, and enlarged.
            let small = canvas_view(doc, here.nearest);
            let to_small = here
                .camera
                .inverse()
                .unwrap_or(Transform::IDENTITY)
                .then(small.camera);
            (small, to_small)
        } else {
            // A hair below the limit so that rounding never puts the scale just above it.
            let factor = scale / (limit * 0.999);
            (reduced_view(here, factor), to_coarse(factor))
        };
        // The behind effects at the top of the part can be drawn alone (effect only) when every
        // filter that does not fit is one of them: the layers below stay at this list's scale.
        let mut s = k;
        while s > 0 && behind_or_hidden(doc, ids[s - 1]) {
            s -= 1;
        }
        let split =
            (!grid && behind_or_hidden(doc, ids[k]) && first.is_some_and(|f| f >= s) && s > 0)
                .then_some(s);
        Cut {
            last: k,
            split,
            small,
            to_small,
        }
    });
    if let Some(c) = cut {
        plan.lists.insert(key, c);
    }
    for (i, &id) in ids.iter().enumerate() {
        let inner = match cut {
            Some(c) if c.split.is_none() && i <= c.last => Some(c.small),
            _ => reduced,
        };
        walk_layer(doc, id, view, inner, plan)?;
    }
    Some(())
}

/// A hidden layer, or a visible behind effect (`is_behind_effect`) or identity filter.
fn behind_or_hidden(doc: &Document, id: LayerId) -> bool {
    let Some(l) = doc.layer(id) else {
        return true;
    };
    if !l.visible {
        return true;
    }
    l.kind == LayerKind::LiveFilter
        && doc
            .filter(id)
            .is_none_or(|f| f.is_identity() || is_behind_effect(f))
}

fn walk_layer(
    doc: &Document,
    id: LayerId,
    view: DetailView,
    reduced: Option<DetailView>,
    plan: &mut DetailPlan,
) -> Option<()> {
    let layer = doc.layer(id)?;
    if !layer.visible {
        return Some(());
    }
    // A layer listed in two groups of the render copy (fill opacity with effects) must be drawn
    // at one scale only.
    if let Some(v) = reduced {
        if plan.full.contains(&id) {
            return None;
        }
        match plan.views.get(&id) {
            Some(old) if old.size != v.size || old.camera != v.camera => return None,
            _ => {
                plan.views.insert(id, v);
            }
        }
    } else if plan.views.contains_key(&id) {
        return None;
    } else {
        plan.full.insert(id);
    }
    if layer.kind != LayerKind::Group {
        return Some(());
    }
    if layer.group_mode.is_live() {
        // A live group draws each child alone and its filters onto the combined picture; that
        // path has no coarse part, so its filters must fit as they are.
        let here = reduced.unwrap_or(view);
        for &c in &layer.children {
            if visible_filter(doc, c).is_some_and(|f| !fits_in(f, here)) {
                return None;
            }
            walk_layer(doc, c, view, reduced, plan)?;
        }
        return Some(());
    }
    walk_list(doc, Some(id), &layer.children, view, reduced, plan)
}

fn visible_filter(doc: &Document, id: LayerId) -> Option<&Filter> {
    let l = doc.layer(id)?;
    if l.kind != LayerKind::LiveFilter || !l.visible {
        return None;
    }
    doc.filter(id).filter(|f| !f.is_identity())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{GroupMode, LayerEffects, OuterGlow};

    fn view(scale: f32) -> DetailView {
        DetailView {
            camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
            size: (1000, 600),
            nearest: true,
        }
    }

    /// A small document of the reported case: a blurred background group, a group with an
    /// outer glow, and a shape on its own at the top level.
    fn scene() -> (Document, [LayerId; 5]) {
        let mut doc = Document::new(200, 100, 72.0);
        let nebula = doc.add_layer(None, "nebula", LayerKind::Group).unwrap();
        let cloud = doc
            .add_layer(Some(nebula), "cloud", LayerKind::Pixel)
            .unwrap();
        doc.add_filter_layer(Some(nebula), "blur", Filter::GaussianBlur { radius: 28.0 })
            .unwrap();
        let stars = doc.add_layer(None, "stars", LayerKind::Group).unwrap();
        let star = doc
            .add_layer(Some(stars), "star", LayerKind::Pixel)
            .unwrap();
        doc.set_effects(
            stars,
            Some(LayerEffects {
                outer_glow: Some(OuterGlow {
                    color: [0.5, 0.8, 1.0],
                    opacity: 0.5,
                    size: 6.0,
                    spread: 0.0,
                }),
                ..Default::default()
            }),
        )
        .unwrap();
        let logo = doc.add_layer(None, "logo", LayerKind::Pixel).unwrap();
        (doc, [nebula, cloud, stars, star, logo])
    }

    #[test]
    fn only_the_layers_under_a_filter_past_its_limit_are_drawn_coarser() {
        let (doc, [_, cloud, stars, star, logo]) = scene();
        // 3x: the 28 px blur needs 84 px, which fits; nothing is reduced.
        let p = detail_plan(&doc, view(3.0)).unwrap();
        assert!(!p.is_reduced());
        assert_eq!(p.view_for(cloud, view(3.0)).size, (1000, 600));
        // 4x: 112 px does not fit. Only the blurred group's content is drawn coarser, at the
        // largest scale where the kernel fits (100 / 28); the star and the logo stay sharp.
        let p = detail_plan(&doc, view(4.0)).unwrap();
        let v = p.view_for(cloud, view(4.0));
        let s = camera_scale(v.camera);
        assert!(s < 100.0 / 28.0 && s > 0.99 * 100.0 / 28.0, "{s}");
        assert!(filter_fits(&Filter::GaussianBlur { radius: 28.0 }, s));
        // The coarse target covers the full one when enlarged again.
        let f = 4.0 / s;
        let inner = (v.size.0 - 2, v.size.1 - 2);
        assert!(inner.0 as f32 * f >= 1000.0 && (inner.0 as f32 - 1.0) * f < 1000.0);
        assert!(inner.1 as f32 * f >= 600.0 && (inner.1 as f32 - 1.0) * f < 600.0);
        assert_eq!(p.view_for(star, view(4.0)).size, (1000, 600));
        assert_eq!(p.view_for(logo, view(4.0)).size, (1000, 600));
        // 20x: now the glow (6 px x 20 = 120) passes its limit too. Only the glow is drawn
        // coarser (at 100 / 6, effect only); the stars it lies behind and the logo stay sharp.
        let p = detail_plan(&doc, view(20.0)).unwrap();
        assert!(p.has_split());
        assert_eq!(p.view_for(star, view(20.0)).camera, view(20.0).camera);
        let shown = doc.for_render();
        let wrap = doc.render_id(&shown, stars);
        let cut = p.lists[&Some(wrap)];
        assert_eq!((cut.split, cut.last), (Some(1), 1));
        let s = camera_scale(cut.small.camera);
        assert!(s < 100.0 / 6.0 && s > 0.99 * 100.0 / 6.0, "{s}");
        assert_eq!(p.view_for(logo, view(20.0)).camera, view(20.0).camera);
        assert!((p.largest_reduction(view(20.0)) - 20.0 / (100.0 / 28.0 * 0.999)).abs() < 1e-3);
    }
    #[test]
    fn nested_filters_multiply_and_what_cannot_scale_is_still_refused() {
        let mut doc = Document::new(100, 100, 72.0);
        let outer = doc.add_layer(None, "outer", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(outer), "inner", LayerKind::Group)
            .unwrap();
        let px = doc.add_layer(Some(inner), "px", LayerKind::Pixel).unwrap();
        doc.add_filter_layer(
            Some(inner),
            "small blur",
            Filter::GaussianBlur { radius: 10.0 },
        )
        .unwrap();
        doc.add_filter_layer(
            Some(outer),
            "big blur",
            Filter::GaussianBlur { radius: 50.0 },
        )
        .unwrap();
        // 20x: the outer list is drawn at 2x (100 / 50); inside it the inner blur needs
        // 10 x 2 = 20 px, which fits there, so the pixel layer is drawn at 2x too.
        let p = detail_plan(&doc, view(20.0)).unwrap();
        let s = camera_scale(p.view_for(px, view(20.0)).camera);
        assert!((s - 2.0 / 0.999).abs() < 0.01, "{s}");
        // A filter on single canvas pixels is drawn with its part on the canvas pixel grid (the
        // 1x render); only that part: a layer above it stays at the full scale.
        let f = doc
            .add_filter_layer(None, "pixelate", Filter::Pixelate { size: 4 })
            .unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        let p = detail_plan(&doc, view(2.0)).unwrap();
        assert!(is_canvas_grid(p.view_for(px, view(2.0))));
        assert_eq!(p.view_for(px, view(2.0)).size, (100, 100));
        assert_eq!(p.view_for(top, view(2.0)).camera, view(2.0).camera);
        assert!(!p.has_split());
        doc.layer_mut(f).unwrap().visible = false;
        assert!(
            !detail_plan(&doc, view(2.0)).unwrap().is_reduced(),
            "hidden, it does not count"
        );
        // A pixel filter inside a group only affects that group.
        doc.layer_mut(f).unwrap().visible = true;
        doc.move_layer(f, Some(inner), 2).unwrap();
        let p = detail_plan(&doc, view(20.0)).unwrap();
        assert!(is_canvas_grid(p.view_for(px, view(20.0))));
        assert_eq!(p.view_for(top, view(20.0)).camera, view(20.0).camera);
        doc.layer_mut(f).unwrap().visible = false;
        // A live group's filter past its limit has no coarse path.
        doc.layer_mut(outer).unwrap().group_mode = GroupMode::Mean;
        assert!(detail_plan(&doc, view(20.0)).is_none());
        assert!(detail_plan(&doc, view(1.5)).is_some());
    }

    #[test]
    fn behind_effects_split_only_when_every_filter_past_its_limit_is_one() {
        let mut doc = Document::new(100, 100, 72.0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let shape = doc.add_layer(Some(g), "shape", LayerKind::Pixel).unwrap();
        let glow = Filter::OuterGlow {
            color: [1.0; 3],
            opacity: 1.0,
            size: 20.0,
            spread: 0.0,
        };
        doc.add_filter_layer(Some(g), "glow", glow).unwrap();
        let shadow = Filter::DropShadow {
            color: [0.0; 3],
            opacity: 1.0,
            size: 4.0,
            spread: 0.0,
            dx: 3.0,
            dy: 3.0,
        };
        doc.add_filter_layer(Some(g), "shadow", shadow).unwrap();
        // 10x: the glow (200 px) does not fit, the shadow (40) does; both are drawn coarse
        // after the shape, which stays sharp.
        let p = detail_plan(&doc, view(10.0)).unwrap();
        let cut = p.lists[&Some(g)];
        assert_eq!((cut.split, cut.last), (Some(1), 1));
        assert_eq!(p.view_for(shape, view(10.0)).camera, view(10.0).camera);
        // A blur that does not fit below them: no split, the shape is drawn coarse.
        let blur = doc
            .add_filter_layer(Some(g), "blur", Filter::GaussianBlur { radius: 30.0 })
            .unwrap();
        doc.move_layer(blur, Some(g), 1).unwrap();
        let p = detail_plan(&doc, view(10.0)).unwrap();
        assert_eq!(p.lists[&Some(g)].split, None);
        assert!(camera_scale(p.view_for(shape, view(10.0)).camera) < 4.0);
        // A blur that fits sits between: no split either (it is not a behind effect).
        doc.set_filter(blur, Filter::GaussianBlur { radius: 1.0 })
            .unwrap();
        let p = detail_plan(&doc, view(10.0)).unwrap();
        let cut = p.lists[&Some(g)];
        assert_eq!((cut.split, cut.last), (Some(2), 2));
        // A non-behind filter past its limit at the top: no split.
        doc.add_filter_layer(Some(g), "big", Filter::GaussianBlur { radius: 30.0 })
            .unwrap();
        assert_eq!(
            detail_plan(&doc, view(10.0)).unwrap().lists[&Some(g)].split,
            None
        );
    }

    #[test]
    fn the_limits_are_the_kernel_sizes() {
        let blur = Filter::GaussianBlur { radius: 25.0 };
        assert_eq!(filter_scale_limit(&blur), 4.0);
        assert!(filter_fits(&blur, 4.0) && !filter_fits(&blur, 4.01));
        assert_eq!(
            filter_scale_limit(&Filter::GaussianBlur { radius: 0.0 }),
            f32::INFINITY
        );
        assert_eq!(filter_scale_limit(&Filter::Pixelate { size: 4 }), 0.0);
        let stroke = Filter::Stroke {
            color: [0.0; 3],
            opacity: 1.0,
            width: 4.0,
            position: 0,
        };
        assert_eq!(filter_scale_limit(&stroke), 12.0);
    }
}
