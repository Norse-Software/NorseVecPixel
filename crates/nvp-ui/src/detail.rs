//! Sharp shapes when zoomed in.
//!
//! The document is composited at its own resolution, so magnifying it only enlarges pixels. For
//! a document with shapes (or text) that is not good enough: they must stay sharp at any zoom.
//! So, when the view is magnified, the GPU also composites the document a second time at the
//! screen's own scale ("detail render", `Compositor::compose_detail`), with every shape drawn
//! again by `tiny-skia` at that scale in place of its stored pixels. The presenter shows this
//! render wherever it covers the screen. It is made when the view has been still for a moment, so
//! panning and zooming stay smooth (the older render is shown, resampled, meanwhile) and it is
//! dropped as soon as the document changes.

use nvp_core::{Document, LayerId, Transform};
use nvp_gpu::{DetailPicture, DetailView};

/// The view as the detail render needs it, made by the canvas every frame the view is magnified.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetailRequest {
    /// Canvas points to pixels of the render, which covers the canvas widget.
    pub camera: Transform,
    pub size: (u32, u32),
}

/// Largest side of a detail render, in pixels.
pub const MAX_SIDE: u32 = 8192;

/// Magnification (screen pixels per canvas pixel) above which a detail render is made.
pub const MIN_SCALE: f32 = 1.0;

/// The camera for a view: the page centre `center_px` (window pixels), rotation, scale (window
/// pixels per canvas pixel), page size; `origin_px` is the whole-pixel window position of the
/// render's top-left corner.
pub fn camera(
    center_px: (f32, f32),
    rotation: f32,
    scale: f32,
    doc_size: (f32, f32),
    origin_px: (i32, i32),
) -> Transform {
    let (s, c) = rotation.sin_cos();
    let (a, b, cc, d) = (scale * c, scale * s, -scale * s, scale * c);
    Transform {
        a,
        b,
        c: cc,
        d,
        tx: center_px.0 - origin_px.0 as f32 - (a * doc_size.0 / 2.0 + cc * doc_size.1 / 2.0),
        ty: center_px.1 - origin_px.1 as f32 - (b * doc_size.0 / 2.0 + d * doc_size.1 / 2.0),
    }
}

/// The page centre (framebuffer pixels) the canvas draws with: at exactly 100 % without a turn
/// `nvp_gpu::snap_center` (the page's corner on a whole pixel); at every other view the centre
/// is put on a whole framebuffer pixel, so that moving the view keeps the parts of a pixel the
/// detail render's camera has and its tiles can be reused (`detailtiles::split_camera`).
pub fn snap_view_center(
    center_px: [f32; 2],
    doc_size: (u32, u32),
    scale: f32,
    rotation: f32,
) -> [f32; 2] {
    let turned = rotation.rem_euclid(std::f32::consts::TAU);
    let upright = turned < 1e-6 || std::f32::consts::TAU - turned < 1e-6;
    if (scale - 1.0).abs() < 1e-3 && upright {
        return nvp_gpu::snap_center(center_px, doc_size, scale, rotation);
    }
    center_px.map(|v| if v.is_finite() { v.round() } else { v })
}

/// Whether the document has anything that gains from a detail render (a visible shape, text,
/// table or picture frame).
pub fn worth_it(doc: &Document) -> bool {
    doc.walk()
        .into_iter()
        .any(|id| is_redrawn(doc, id) && doc.layer(id).is_some_and(|l| l.visible))
}

/// Whether the detail render draws this layer afresh (a shape, text, table or picture frame)
/// instead of showing its stored pixels.
pub fn is_redrawn(doc: &Document, id: LayerId) -> bool {
    doc.vector(id).is_some()
        || doc.text(id).is_some()
        || doc.table(id).is_some()
        || doc.imageframe(id).is_some()
}

/// Whether the GPU can make a detail render of this document at camera scale `scale`. Masks
/// (also of adjustment and filter layers) are looked up through the camera, blurs and layer
/// styles scale with it, and a filter or style that passes its GPU limit at this scale only makes
/// the layers it acts on drawn coarser (`nvp_gpu::detail_plan`), not the whole document: a glow,
/// shadow or outside stroke only draws itself coarser (its layer stays sharp), and a filter that
/// works on single canvas pixels (emboss, pixelate, median, ...) draws its part as the 1x render,
/// enlarged. What is still refused: a filter of a live group past its limit, and a layer that
/// would have to be drawn at two scales.
pub fn supported(doc: &Document, scale: f32) -> bool {
    let view = DetailView {
        camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
        size: (1, 1),
        nearest: true,
    };
    nvp_gpu::detail_plan(doc, view).is_some()
}

/// Every shape of the document drawn at the view's scale, as pictures for `compose_detail`.
pub fn pictures(
    doc: &Document,
    view: &DetailView,
    fonts: Option<&nvp_text::FontLibrary>,
) -> Vec<DetailPicture> {
    pictures_with(doc, view, fonts, false)
}

/// What one layer turned into while the pictures are collected.
enum Item {
    /// Finished (`None`: the layer keeps its stored picture).
    Ready(Option<DetailPicture>),
    /// `count` vector jobs from `first` on, all painted into this layer's picture (one per
    /// colour of a text).
    Jobs {
        id: LayerId,
        first: usize,
        count: usize,
    },
}

/// Like `pictures`; with `outline` every shape is drawn as a one pixel line of its paths (at the
/// view's scale, so the line stays one screen pixel wide at any zoom).
///
/// Shapes and plain text are painted by the same rasteriser on several threads; the text engine
/// sits behind a lock, so the letters' outlines are fetched one layer after the other first.
pub fn pictures_with(
    doc: &Document,
    view: &DetailView,
    fonts: Option<&nvp_text::FontLibrary>,
    outline: bool,
) -> Vec<DetailPicture> {
    // Layers under a filter that passes its GPU limit at this scale are drawn at the coarser
    // scale the compositor draws that part with.
    let plan = nvp_gpu::detail_plan(doc, *view);
    let mut items: Vec<Item> = Vec::new();
    let mut jobs: Vec<(nvp_core::VectorData, (i32, i32))> = Vec::new();
    for id in doc.walk() {
        if !doc.layer(id).is_some_and(|l| l.visible) {
            continue;
        }
        let here = plan.as_ref().map_or(*view, |p| p.view_for(id, *view));
        // A part drawn on the canvas pixel grid is the normal 1x render: the stored pixels are
        // exactly what it needs.
        if nvp_gpu::is_canvas_grid(here) {
            continue;
        }
        let view = &here;
        let size = (view.size.0 as i32, view.size.1 as i32);
        if let Some(v) = doc.vector(id) {
            let mut drawn = v.transformed(shape_to_target(doc, id, v, view.camera));
            if outline {
                // The shape is already in target pixels here, so one unit is one screen pixel.
                drawn = crate::viewaids::outline_look(&drawn, 1.0);
            }
            items.push(Item::Jobs {
                id,
                first: jobs.len(),
                count: 1,
            });
            jobs.push((drawn, size));
        } else if let (Some(t), Some(lib)) = (doc.text(id), fonts) {
            let to_target = precise(doc, id, view.camera, (0.0, 0.0));
            match text_jobs(doc, id, t, lib, to_target, view.size) {
                TextPlan::Jobs(list) => {
                    items.push(Item::Jobs {
                        id,
                        first: jobs.len(),
                        count: list.len(),
                    });
                    jobs.extend(list.into_iter().map(|j| (j, size)));
                }
                TextPlan::Picture(p) => items.push(Item::Ready(p)),
            }
        } else if let (Some(t), Some(lib)) = (doc.table(id), fonts) {
            let to_target = precise(doc, id, view.camera, (0.0, 0.0));
            items.push(Item::Ready(table_picture(id, t, lib, to_target, view.size)));
        } else if let Some(f) = doc.imageframe(id) {
            let to_target = precise(doc, id, view.camera, (0.0, 0.0));
            items.push(Item::Ready(frame_picture(id, f, to_target, view.size)));
        }
    }
    let rendered = nvp_raster::par::par_collect(jobs.len(), |i| {
        let (data, (tw, th)) = &jobs[i];
        nvp_vector::render(data, Some((0, 0, *tw, *th)))
    });
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Ready(Some(p)) => out.push(p),
            Item::Ready(None) => {}
            Item::Jobs { id, first, count } => {
                if let Some(p) = merge(id, &rendered[first..first + count]) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// One text, table or picture frame layer drawn through `to_target` (layer pixels -> picture
/// pixels) into a picture of `size`, the way the detail render draws it. `None` when it cannot be
/// drawn (no fonts for text, too big) or the layer is none of these.
pub(crate) fn layer_picture(
    doc: &Document,
    id: LayerId,
    fonts: Option<&nvp_text::FontLibrary>,
    to_target: Transform,
    size: (u32, u32),
) -> Option<DetailPicture> {
    if let Some(t) = doc.text(id) {
        return match text_jobs(doc, id, t, fonts?, to_target, size) {
            TextPlan::Picture(p) => p,
            TextPlan::Jobs(list) => {
                let clip = Some((0, 0, size.0 as i32, size.1 as i32));
                let rendered = nvp_raster::par::par_collect(list.len(), |i| {
                    nvp_vector::render(&list[i], clip)
                });
                merge(id, &rendered)
            }
        };
    }
    if let Some(t) = doc.table(id) {
        return table_picture(id, t, fonts?, to_target, size);
    }
    frame_picture(id, doc.imageframe(id)?, to_target, size)
}

pub(crate) fn transparent(id: LayerId) -> DetailPicture {
    DetailPicture {
        id,
        origin: (0, 0),
        size: (1, 1),
        rgba: vec![0; 4],
        pieces: Vec::new(),
    }
}

/// The pictures drawn into one: the first drawn first, each over the ones before. `None` when one
/// of them could not be drawn (too big), so the layer keeps its stored picture.
pub(crate) fn merge(
    id: LayerId,
    parts: &[Result<nvp_vector::Rendered, nvp_vector::VectorError>],
) -> Option<DetailPicture> {
    let mut real: Vec<&nvp_vector::Rendered> = Vec::new();
    for r in parts {
        match r {
            Ok(r) if r.width == 1 && r.height == 1 && r.rgba[3] == 0 => {}
            Ok(r) => real.push(r),
            Err(nvp_vector::VectorError::Empty) => {}
            Err(_) => return None,
        }
    }
    match real.as_slice() {
        [] => Some(transparent(id)),
        [r] => Some(DetailPicture {
            id,
            origin: r.origin,
            size: (r.width, r.height),
            rgba: r.rgba.clone(),
            pieces: Vec::new(),
        }),
        many => {
            let x0 = many.iter().map(|r| r.origin.0).min()?;
            let y0 = many.iter().map(|r| r.origin.1).min()?;
            let x1 = many.iter().map(|r| r.origin.0 + r.width as i32).max()?;
            let y1 = many.iter().map(|r| r.origin.1 + r.height as i32).max()?;
            let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
            // Straight alpha, composited in float over transparent.
            let mut acc = vec![[0.0f32; 4]; w * h];
            for r in many {
                for y in 0..r.height as usize {
                    let row = (r.origin.1 - y0) as usize + y;
                    for x in 0..r.width as usize {
                        let i = (y * r.width as usize + x) * 4;
                        let sa = f32::from(r.rgba[i + 3]) / 255.0;
                        if sa == 0.0 {
                            continue;
                        }
                        let d = &mut acc[row * w + (r.origin.0 - x0) as usize + x];
                        let oa = sa + d[3] * (1.0 - sa);
                        for c in 0..3 {
                            d[c] = (f32::from(r.rgba[i + c]) * sa + d[c] * d[3] * (1.0 - sa)) / oa;
                        }
                        d[3] = oa;
                    }
                }
            }
            let rgba = acc
                .iter()
                .flat_map(|p| {
                    [
                        p[0].round() as u8,
                        p[1].round() as u8,
                        p[2].round() as u8,
                        (p[3] * 255.0).round() as u8,
                    ]
                })
                .collect();
            Some(DetailPicture {
                id,
                origin: (x0, y0),
                size: (w as u32, h as u32),
                rgba,
                pieces: Vec::new(),
            })
        }
    }
}

/// Layer pixels (or shape space, given a `shift`) -> render pixels, worked out around the
/// render's corner in double precision: at a huge zoom the camera's offset is a number in the
/// millions, which loses the fractions a smooth edge needs, so the content is first moved so that
/// the render's corner is the origin (small numbers) and only then magnified.
fn precise(doc: &Document, id: LayerId, camera: Transform, shift: (f32, f32)) -> Transform {
    precise_to(
        Transform::translate(shift.0, shift.1).then(doc.effective_transform(id)),
        camera,
    )
}

/// `to_canvas` (content -> canvas) followed by `camera`, worked out around the render's corner
/// as `precise` does.
pub(crate) fn precise_to(to_canvas: Transform, camera: Transform) -> Transform {
    let (o_x, o_y) = canvas_origin_of(camera);
    let linear = Transform {
        tx: 0.0,
        ty: 0.0,
        ..camera
    };
    to_canvas
        .then(Transform::translate(-(o_x as f32), -(o_y as f32)))
        .then(linear)
}

fn shape_to_target(
    doc: &Document,
    id: LayerId,
    v: &nvp_core::VectorData,
    camera: Transform,
) -> Transform {
    precise(
        doc,
        id,
        camera,
        (-(v.origin.0 as f32), -(v.origin.1 as f32)),
    )
}

enum TextPlan {
    Jobs(Vec<nvp_core::VectorData>),
    Picture(Option<DetailPicture>),
}

/// Plain text (no outline, no shadow) is filled in place: its letters' outlines go through the
/// same rasteriser as shapes, at the view's real scale and position, so nothing is resampled and
/// only glyphs that touch the view are drawn. Text with an outline or a shadow is drawn as a
/// whole picture at the view's scale and resampled onto the screen.
fn text_jobs(
    doc: &Document,
    id: LayerId,
    t: &nvp_core::TextData,
    lib: &nvp_text::FontLibrary,
    to_target: Transform,
    size: (u32, u32),
) -> TextPlan {
    let resolved = doc.rendered_text(id, t);
    let (chain, which) = doc.chain_frames(id);
    let refs: Vec<&nvp_core::FrameData> = chain.iter().collect();
    if resolved.outline.is_none()
        && resolved.shadow.is_none()
        && let Ok(groups) = nvp_text::coloured_paths(lib, &resolved, &refs, which)
    {
        let (tw, th) = (size.0 as f32, size.1 as f32);
        let jobs: Vec<nvp_core::VectorData> = groups
            .into_iter()
            .filter_map(|(colour, paths)| {
                let paths: Vec<nvp_core::SubPath> = paths
                    .into_iter()
                    .filter(|sp| touches_view(sp, to_target, tw, th))
                    .collect();
                if paths.is_empty() {
                    return None;
                }
                let data = nvp_core::VectorData {
                    paths,
                    fill: Some(nvp_core::Paint::Solid(colour)),
                    stroke: None,
                    fill_rule: nvp_core::FillRule::NonZero,
                    origin: (0, 0),
                    extras: Vec::new(),
                    global_fill: None,
                    global_stroke: None,
                    overprint: false,
                    repeater: None,
                };
                Some(data.transformed(to_target))
            })
            .collect();
        return TextPlan::Jobs(jobs);
    }
    TextPlan::Picture(
        match nvp_text::render_in_view(lib, &resolved, &refs, which, to_target, size) {
            Ok(Some(p)) => Some(DetailPicture {
                id,
                origin: p.origin,
                size: (p.width, p.height),
                rgba: p.rgba,
                pieces: Vec::new(),
            }),
            Ok(None) => Some(transparent(id)),
            // No font, or too big: the layer keeps its ordinary picture.
            Err(_) => None,
        },
    )
}

/// Whether the box around the points of a sub-path (handles included) overlaps the render.
fn touches_view(sp: &nvp_core::SubPath, t: Transform, tw: f32, th: f32) -> bool {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for n in &sp.nodes {
        for p in [Some((n.x, n.y)), n.h_in, n.h_out].into_iter().flatten() {
            let (x, y) = t.apply(p);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    // One pixel of room for the soft edge.
    !x0.is_finite() || !(x1 < -1.0 || y1 < -1.0 || x0 > tw + 1.0 || y0 > th + 1.0)
}

fn table_picture(
    id: LayerId,
    t: &nvp_core::TableData,
    lib: &nvp_text::FontLibrary,
    to_target: Transform,
    size: (u32, u32),
) -> Option<DetailPicture> {
    match nvp_text::render_table_in_view(lib, t, to_target, size) {
        Ok(Some(p)) => Some(DetailPicture {
            id,
            origin: p.origin,
            size: (p.width, p.height),
            rgba: p.rgba,
            pieces: Vec::new(),
        }),
        Ok(None) => Some(transparent(id)),
        Err(_) => None,
    }
}

fn frame_picture(
    id: LayerId,
    f: &nvp_core::ImageFrameData,
    to_target: Transform,
    size: (u32, u32),
) -> Option<DetailPicture> {
    Some(
        match nvp_raster::render_image_frame_in_view(f, to_target, size) {
            Some(p) => DetailPicture {
                id,
                origin: p.origin,
                size: (p.width, p.height),
                rgba: p.rgba,
                pieces: Vec::new(),
            },
            None => transparent(id),
        },
    )
}

/// The canvas point that lies at the render's top-left pixel (the camera turned round), worked
/// out in double precision.
fn canvas_origin_of(c: Transform) -> (f64, f64) {
    let (a, b, cc, d) = (
        f64::from(c.a),
        f64::from(c.b),
        f64::from(c.c),
        f64::from(c.d),
    );
    let (tx, ty) = (f64::from(c.tx), f64::from(c.ty));
    let det = a * d - b * cc;
    if det.abs() < 1e-30 {
        return (0.0, 0.0);
    }
    // camera: x' = a x + cc y + tx, y' = b x + d y + ty; solve for x' = y' = 0.
    ((cc * ty - d * tx) / det, (b * tx - a * ty) / det)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Filter, LayerKind, Node, SubPath, VectorData};

    /// How many times coarser than the view the most reduced part of a detail render at
    /// `scale` is drawn (1 = nothing reduced).
    fn split(doc: &Document, scale: f32) -> bool {
        let view = DetailView {
            camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
            size: (100, 100),
            nearest: true,
        };
        nvp_gpu::detail_plan(doc, view)
            .expect("supported")
            .has_split()
    }

    fn reduction(doc: &Document, scale: f32) -> f32 {
        let view = DetailView {
            camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
            size: (100, 100),
            nearest: true,
        };
        nvp_gpu::detail_plan(doc, view)
            .expect("supported")
            .largest_reduction(view)
    }

    pub(super) fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> VectorData {
        VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(x0, y0),
                    Node::corner(x1, y0),
                    Node::corner(x1, y1),
                    Node::corner(x0, y1),
                ],
                closed: true,
            }],
            fill: Some(nvp_core::Paint::Solid([255, 0, 0, 255])),
            stroke: None,
            fill_rule: nvp_core::FillRule::NonZero,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }
    }

    #[test]
    fn the_camera_maps_the_page_centre_and_corners_like_the_canvas_does() {
        // No rotation, 4x, page 100 x 50 centred at window pixel (500, 300), render starts at (100, 100).
        let k = camera((500.0, 300.0), 0.0, 4.0, (100.0, 50.0), (100, 100));
        assert_eq!(k.apply((50.0, 25.0)), (400.0, 200.0), "the page centre");
        assert_eq!(k.apply((0.0, 0.0)), (200.0, 100.0));
        assert_eq!(k.apply((100.0, 50.0)), (600.0, 300.0));
        // Rotated a quarter turn clockwise: the page's right edge points down.
        let k = camera(
            (0.0, 0.0),
            std::f32::consts::FRAC_PI_2,
            1.0,
            (10.0, 10.0),
            (0, 0),
        );
        let (x, y) = k.apply((10.0, 5.0));
        assert!((x - 0.0).abs() < 1e-4 && (y - 5.0).abs() < 1e-4, "{x},{y}");
    }

    #[test]
    fn a_cutout_layer_is_drawn_sharp_while_its_region_disc_stays_small_enough() {
        let mut doc = Document::new(100, 100, 72.0);
        let cut = |simplicity| nvp_core::Filter::Cutout {
            levels: 4,
            simplicity,
            fidelity: 2,
        };
        let id = doc.add_filter_layer(None, "Cutout", cut(0.0)).unwrap();
        // Region radius 1: drawn at full scale up to 16x; beyond, the layers under it are drawn
        // at 16x and enlarged (the rest of the document stays sharp).
        assert!(supported(&doc, 1.0) && supported(&doc, 16.0));
        assert_eq!(reduction(&doc, 16.0), 1.0);
        assert!(supported(&doc, 16.5) && reduction(&doc, 16.5) > 1.0);
        // Region radius 4 (simplicity 3): up to 4x.
        doc.set_filter(id, cut(3.0)).unwrap();
        assert_eq!(reduction(&doc, 4.0), 1.0);
        assert!((reduction(&doc, 8.0) - 2.0 / 0.999).abs() < 1e-3);
        // Hidden, it does not matter.
        doc.layer_mut(id).unwrap().visible = false;
        assert_eq!(reduction(&doc, 50.0), 1.0);
    }

    #[test]
    fn the_render_origin_is_found_in_double_precision_and_edges_stay_smooth_at_a_huge_zoom() {
        // 900x, looking at a canvas point far from the origin.
        let (look_x, look_y) = (3999.37_f64, 2500.81_f64);
        let scale = 900.0_f32;
        let camera = Transform {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: scale,
            tx: -(look_x * f64::from(scale)) as f32,
            ty: -(look_y * f64::from(scale)) as f32,
        };
        let (ox, oy) = canvas_origin_of(camera);
        assert!(
            (ox - look_x).abs() < 1e-3 && (oy - look_y).abs() < 1e-3,
            "{ox},{oy}"
        );
        // A square with a corner just inside the view; its straight edge must be one anti-aliased
        // step wide, and in the right place, not smeared or shifted by rounding.
        let mut doc = Document::new(5000, 5000, 72.0);
        let id = doc.add_layer(None, "box", LayerKind::Pixel).unwrap();
        doc.replace_vector(id, Some(square(4000.0, 2501.0, 4100.0, 2600.0)))
            .unwrap();
        let view = DetailView {
            camera,
            size: (800, 400),
            nearest: true,
        };
        let pics = pictures(&doc, &view, None);
        let p = pics.iter().find(|p| p.id == id).expect("a picture");
        // The left edge sits at (4000 - 3999.37) * 900 = 567 target pixels.
        let row = (p.size.0 as usize) * ((200 - p.origin.1) as usize) * 4;
        let alpha = |x: i32| {
            if x < p.origin.0 {
                0
            } else {
                p.rgba[row + ((x - p.origin.0) as usize) * 4 + 3]
            }
        };
        assert_eq!(alpha(560), 0);
        assert_eq!(alpha(570), 255);
        let edge: Vec<u8> = (564..571).map(alpha).collect();
        let soft = edge.iter().filter(|a| **a > 0 && **a < 255).count();
        assert!(soft <= 1, "one anti-aliased pixel at most: {edge:?}");
    }

    #[test]
    fn shapes_are_drawn_again_at_the_view_scale_and_only_where_the_view_looks() {
        let mut doc = Document::new(100, 100, 72.0);
        let id = doc.add_layer(None, "box", LayerKind::Pixel).unwrap();
        doc.replace_vector(id, Some(square(10.0, 10.0, 30.0, 30.0)))
            .unwrap();
        // 8x, looking at the canvas from (0, 0): the box covers 80..240 in the render.
        let view = DetailView {
            camera: Transform::scale_about(8.0, 8.0, (0.0, 0.0)),
            size: (200, 200),
            nearest: true,
        };
        let pics = pictures(&doc, &view, None);
        assert_eq!(pics.len(), 1);
        let p = &pics[0];
        assert_eq!(p.id, id);
        // Clipped to the render: starts a little before 80 (soft edge) and ends at the render's edge.
        assert!(p.origin.0 >= 76 && p.origin.0 <= 80, "{:?}", p.origin);
        assert_eq!(p.origin.0 + p.size.0 as i32, 200);
        let px = |x: i32, y: i32| {
            let i = (((y - p.origin.1) as u32 * p.size.0 + (x - p.origin.0) as u32) * 4) as usize;
            [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2], p.rgba[i + 3]]
        };
        assert_eq!(px(150, 150), [255, 0, 0, 255]);
        // The edge at canvas x = 10 is at render x = 80 exactly: one hard step, not an enlarged blur.
        assert_eq!(px(80, 150), [255, 0, 0, 255]);
        if p.origin.0 <= 79 {
            assert_eq!(px(79, 150)[3], 0);
        }

        // A shape wholly outside the view draws nothing.
        let far = doc.add_layer(None, "far", LayerKind::Pixel).unwrap();
        doc.replace_vector(far, Some(square(90.0, 90.0, 99.0, 99.0)))
            .unwrap();
        let pics = pictures(&doc, &view, None);
        let far_pic = pics.iter().find(|p| p.id == far).expect("an entry for it");
        assert_eq!(far_pic.size, (1, 1));
        assert_eq!(far_pic.rgba[3], 0);
    }

    #[test]
    fn layer_styles_keep_a_document_sharp_until_their_size_passes_the_limits() {
        let mut doc = Document::new(40, 40, 72.0);
        let id = doc.add_layer(None, "px", LayerKind::Pixel).unwrap();
        let overlay = nvp_core::LayerEffects {
            color_overlay: Some(Filter::ColorOverlay {
                color: [1.0, 0.0, 0.0],
                opacity: 0.5,
            }),
            ..Default::default()
        };
        doc.set_effects(id, Some(overlay)).unwrap();
        assert!(
            supported(&doc, 8.0),
            "a colour overlay works on single pixels"
        );
        let shadow = nvp_core::LayerEffects {
            drop_shadow: Some(Filter::DropShadow {
                color: [0.0; 3],
                opacity: 0.5,
                size: 2.0,
                spread: 0.0,
                dx: 3.0,
                dy: 3.0,
            }),
            ..overlay
        };
        doc.set_effects(id, Some(shadow)).unwrap();
        assert!(
            supported(&doc, 8.0),
            "offsets and size scale with the camera"
        );
        assert!(supported(&doc, 1.0));
        assert_eq!(reduction(&doc, 50.0), 1.0);
        assert!(
            supported(&doc, 60.0) && reduction(&doc, 60.0) == 1.0 && split(&doc, 60.0),
            "2 px x 60 passes the blur limit: only the shadow is drawn coarser, the layer and \
             the page stay sharp"
        );
        assert!(!split(&doc, 50.0));
        let stroke = |width: f32| nvp_core::LayerEffects {
            stroke: Some(Filter::Stroke {
                color: [0.0; 3],
                opacity: 1.0,
                width,
                position: 0,
            }),
            ..Default::default()
        };
        doc.set_effects(id, Some(stroke(4.0))).unwrap();
        assert!(supported(&doc, 8.0));
        assert_eq!(reduction(&doc, 12.0), 1.0);
        assert!(
            reduction(&doc, 16.0) == 1.0 && split(&doc, 16.0),
            "a 64 px outside stroke is more than the filter loop draws: the stroke alone is \
             drawn at 12x and enlarged, the layer stays sharp"
        );
        // A centred stroke also lies over the layer: the layer is drawn coarse with it.
        doc.set_effects(
            id,
            Some(nvp_core::LayerEffects {
                stroke: Some(Filter::Stroke {
                    color: [0.0; 3],
                    opacity: 1.0,
                    width: 4.0,
                    position: 2,
                }),
                ..Default::default()
            }),
        )
        .unwrap();
        assert!(reduction(&doc, 16.0) > 1.0 && !split(&doc, 16.0));
        let bevel = nvp_core::LayerEffects {
            bevel: Some(Filter::Bevel {
                highlight: [1.0; 3],
                shadow: [0.0; 3],
                highlight_opacity: 0.5,
                shadow_opacity: 0.5,
                size: 3.0,
                depth: 1.0,
                dx: 2.0,
                dy: 2.0,
            }),
            ..Default::default()
        };
        doc.set_effects(id, Some(bevel)).unwrap();
        assert!(supported(&doc, 8.0));
    }

    #[test]
    fn support_and_worth_follow_the_layers() {
        let mut doc = Document::new(10, 10, 72.0);
        let px = doc.add_layer(None, "px", LayerKind::Pixel).unwrap();
        assert!(!worth_it(&doc), "only pixels: nothing gains");
        assert!(supported(&doc, 4.0));
        let v = doc.add_layer(None, "v", LayerKind::Pixel).unwrap();
        doc.replace_vector(v, Some(square(1.0, 1.0, 5.0, 5.0)))
            .unwrap();
        assert!(worth_it(&doc));
        doc.layer_mut(v).unwrap().visible = false;
        assert!(!worth_it(&doc), "a hidden shape does not count");
        let f = doc.add_layer(None, "blur", LayerKind::LiveFilter).unwrap();
        assert!(supported(&doc, 4.0), "an unset filter changes nothing");
        doc.set_filter(f, Filter::Pixelate { size: 4 }).unwrap();
        assert!(
            supported(&doc, 4.0) && reduction(&doc, 4.0) == 4.0,
            "pixelate works on blocks of canvas pixels: what is under it is the 1x render"
        );
        doc.set_filter(
            f,
            Filter::Vignette {
                amount: -0.5,
                radius: 0.5,
                softness: 0.5,
            },
        )
        .unwrap();
        assert!(supported(&doc, 4.0), "the vignette follows the canvas");
        doc.set_filter(f, Filter::GaussianBlur { radius: 10.0 })
            .unwrap();
        assert!(supported(&doc, 4.0));
        assert!(
            supported(&doc, 40.0) && reduction(&doc, 40.0) > 1.0,
            "the kernel would not fit at 40x: what is under the blur is drawn coarser"
        );
        doc.layer_mut(f).unwrap().visible = false;
        assert!(supported(&doc, 40.0));
        assert_eq!(reduction(&doc, 40.0), 1.0);
        let _ = px;
    }

    #[test]
    fn a_big_blur_no_longer_makes_every_shape_on_the_page_pixelated() {
        // A wallpaper-like document: a blurred nebula group (radius 28) under 1400 small shapes.
        // From 100 / 28 = 3.6x on (238 % on a 1.5x monitor) the whole sharp render used to be
        // refused, so every shape showed its stored pixels enlarged. Now the shapes outside the
        // blurred group are drawn at the view's full scale and the nebula's shapes at the largest
        // scale the blur kernel allows.
        let mut doc = Document::new(400, 300, 72.0);
        let nebula = doc.add_layer(None, "nebula", LayerKind::Group).unwrap();
        let cloud = doc
            .add_layer(Some(nebula), "cloud", LayerKind::Pixel)
            .unwrap();
        doc.replace_vector(cloud, Some(square(50.0, 50.0, 250.0, 200.0)))
            .unwrap();
        doc.add_filter_layer(Some(nebula), "blur", Filter::GaussianBlur { radius: 28.0 })
            .unwrap();
        let star = doc.add_layer(None, "star", LayerKind::Pixel).unwrap();
        doc.replace_vector(star, Some(square(20.0, 20.0, 30.0, 30.0)))
            .unwrap();
        let scale = 6.0;
        assert!(supported(&doc, scale));
        let view = DetailView {
            camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
            size: (300, 300),
            nearest: true,
        };
        let pics = pictures(&doc, &view, None);
        // The star: drawn at 6x, its left edge at x = 120 one hard step.
        let p = pics
            .iter()
            .find(|p| p.id == star)
            .expect("the star is drawn");
        let alpha = |x: i32| {
            let row = (150 - p.origin.1) as usize * p.size.0 as usize;
            p.rgba[(row + (x - p.origin.0) as usize) * 4 + 3]
        };
        assert_eq!(alpha(120), 255);
        assert_eq!(alpha(179), 255);
        assert!(
            p.origin.0 >= 118 && p.origin.0 + p.size.0 as i32 <= 182,
            "{:?} {:?}",
            p.origin,
            p.size
        );
        // The cloud: drawn for the coarser view (100 / 28 x 0.999), in its texels.
        let coarse = nvp_gpu::detail_plan(&doc, view)
            .unwrap()
            .view_for(cloud, view);
        let s = coarse.camera.a;
        assert!((s - 100.0 / 28.0 * 0.999).abs() < 1e-3, "{s}");
        let c = pics
            .iter()
            .find(|p| p.id == cloud)
            .expect("the cloud is drawn");
        let (x0, _) = coarse.camera.apply((50.0, 50.0));
        // (The rasteriser starts a few pixels early for the soft edge.)
        let starts = x0.floor() as i32;
        assert!(
            c.origin.0 <= starts && c.origin.0 >= starts - 4,
            "{:?} vs {x0}",
            c.origin
        );
        assert!(c.origin.0 + c.size.0 as i32 <= coarse.size.0 as i32);
    }

    #[test]
    fn shapes_under_a_big_glow_and_beside_a_pixel_filter_stay_sharp() {
        // Star groups: an outer glow of size 6 on a group of shapes. Past 100 / 6 =
        // 16.7x the stars used to be drawn coarse with the glow; now only the glow is.
        let mut doc = Document::new(400, 300, 72.0);
        let stars = doc.add_layer(None, "stars", LayerKind::Group).unwrap();
        let star = doc
            .add_layer(Some(stars), "star", LayerKind::Pixel)
            .unwrap();
        doc.replace_vector(star, Some(square(20.0, 20.0, 30.0, 30.0)))
            .unwrap();
        doc.set_effects(
            stars,
            Some(nvp_core::LayerEffects {
                outer_glow: Some(nvp_core::OuterGlow {
                    color: [0.5, 0.8, 1.0],
                    opacity: 0.5,
                    size: 6.0,
                    spread: 0.0,
                }),
                ..Default::default()
            }),
        )
        .unwrap();
        let scale = 30.0;
        let view = DetailView {
            camera: Transform::scale_about(scale, scale, (0.0, 0.0))
                .then(Transform::translate(-450.0, -450.0)),
            size: (400, 400),
            nearest: true,
        };
        let plan = nvp_gpu::detail_plan(&doc, view).unwrap();
        assert!(plan.has_split());
        assert_eq!(plan.view_for(star, view).camera, view.camera);
        let pics = pictures(&doc, &view, None);
        let p = pics
            .iter()
            .find(|p| p.id == star)
            .expect("the star is drawn");
        // Drawn at 30x: the star covers 300 x 300 target pixels with a hard edge.
        let alpha = |x: i32, y: i32| {
            let row = (y - p.origin.1) as usize * p.size.0 as usize;
            p.rgba[(row + (x - p.origin.0) as usize) * 4 + 3]
        };
        let (ex, ey) = view.camera.apply((20.0, 25.0));
        let (ex, ey) = (ex.round() as i32, ey.round() as i32);
        assert_eq!(alpha(ex, ey), 255);
        assert_eq!(alpha(ex - 1, ey), 0);

        // A pixelate layer in another group: that group is the 1x render (no picture: the
        // stored pixels are it), the stars are still drawn at full scale.
        let mosaic = doc.add_layer(None, "mosaic", LayerKind::Group).unwrap();
        let tile = doc
            .add_layer(Some(mosaic), "tile", LayerKind::Pixel)
            .unwrap();
        doc.replace_vector(tile, Some(square(100.0, 100.0, 200.0, 200.0)))
            .unwrap();
        doc.add_filter_layer(Some(mosaic), "pixelate", Filter::Pixelate { size: 8 })
            .unwrap();
        let plan = nvp_gpu::detail_plan(&doc, view).unwrap();
        assert!(nvp_gpu::is_canvas_grid(plan.view_for(tile, view)));
        assert_eq!(plan.view_for(star, view).camera, view.camera);
        let pics = pictures(&doc, &view, None);
        assert!(pics.iter().all(|p| p.id != tile));
        assert!(pics.iter().any(|p| p.id == star));
        assert!(supported(&doc, scale));
    }
}

#[cfg(test)]
mod redrawn_tests {
    use super::*;
    use nvp_core::{LayerKind, TextData};
    use nvp_text::FontLibrary;

    fn library() -> FontLibrary {
        let mut lib = FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        lib
    }

    /// Alpha of a picture in a `size` view, 0 outside it.
    fn alpha_of(p: &DetailPicture, size: (u32, u32)) -> Vec<u8> {
        let mut out = vec![0u8; (size.0 * size.1) as usize];
        for y in 0..p.size.1 as i32 {
            for x in 0..p.size.0 as i32 {
                let (cx, cy) = (x + p.origin.0, y + p.origin.1);
                if cx >= 0 && cy >= 0 && (cx as u32) < size.0 && (cy as u32) < size.1 {
                    out[(cy as u32 * size.0 + cx as u32) as usize] =
                        p.rgba[((y * p.size.0 as i32 + x) * 4 + 3) as usize];
                }
            }
        }
        out
    }

    fn partial(a: &[u8]) -> usize {
        a.iter().filter(|v| **v > 0 && **v < 255).count()
    }

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> nvp_core::VectorData {
        super::tests::square(x0, y0, x1, y1)
    }

    #[test]
    fn plain_text_is_filled_in_place_like_a_shape_at_every_scale_and_turn() {
        let lib = library();
        let mut doc = Document::new(600, 200, 72.0);
        let id = doc.add_layer(None, "t", LayerKind::Pixel).unwrap();
        let data = TextData {
            text: "Illuminating hamburgefonstiv".into(),
            family: "DejaVu Sans".into(),
            size: 24.0,
            color: [0, 0, 0, 255],
            ..TextData::default()
        };
        doc.replace_text(id, Some(data.clone())).unwrap();
        let size = (1200, 700);
        for scale in [1.0f32, 1.5, 3.7, 8.0] {
            for turn in [0.0f32, 10.0] {
                let camera = Transform::scale_about(scale, scale, (0.0, 0.0))
                    .then(Transform::rotate_about(turn, (0.0, 0.0)))
                    .then(Transform::translate(100.0, 50.0));
                let view = DetailView {
                    camera,
                    size,
                    nearest: true,
                };
                let pics = pictures(&doc, &view, Some(&lib));
                let got = alpha_of(pics.iter().find(|p| p.id == id).expect("a picture"), size);
                // The ideal: the outlines through the function that draws shapes.
                let paths = nvp_text::outline_paths(&lib, &data, &[], 0).unwrap();
                let shape = nvp_core::VectorData {
                    paths,
                    fill: Some(nvp_core::Paint::Solid([0, 0, 0, 255])),
                    ..square(0.0, 0.0, 1.0, 1.0)
                };
                let r = nvp_vector::render(
                    &shape.transformed(camera),
                    Some((0, 0, size.0 as i32, size.1 as i32)),
                )
                .unwrap();
                let want = alpha_of(
                    &DetailPicture {
                        id,
                        origin: r.origin,
                        size: (r.width, r.height),
                        rgba: r.rgba,
                        pieces: Vec::new(),
                    },
                    size,
                );
                let (mut sum, mut n) = (0.0f64, 0usize);
                for (g, w) in got.iter().zip(&want) {
                    if (*g > 0 && *g < 255) || (*w > 0 && *w < 255) {
                        sum += (f64::from(*g) - f64::from(*w)).abs();
                        n += 1;
                    }
                }
                let (pg, pw) = (partial(&got), partial(&want));
                assert!(pw > 50, "text is drawn at {scale}x");
                assert!(
                    sum / n.max(1) as f64 <= 8.0,
                    "{scale}x turned {turn}: mean {}",
                    sum / n.max(1) as f64
                );
                let ratio = pg as f64 / pw as f64;
                assert!(
                    (0.9..=1.1).contains(&ratio),
                    "{scale}x turned {turn}: partial pixels {pg} / {pw}"
                );
            }
        }
    }

    #[test]
    fn text_with_an_outline_keeps_the_whole_picture_route() {
        let lib = library();
        let mut doc = Document::new(300, 100, 72.0);
        let id = doc.add_layer(None, "t", LayerKind::Pixel).unwrap();
        let data = TextData {
            text: "Hi".into(),
            family: "DejaVu Sans".into(),
            size: 40.0,
            outline: Some(nvp_core::TextOutline {
                width: 2.0,
                color: [255, 0, 0, 255],
            }),
            ..TextData::default()
        };
        doc.replace_text(id, Some(data)).unwrap();
        let view = DetailView {
            camera: Transform::scale_about(3.0, 3.0, (0.0, 0.0)),
            size: (400, 300),
            nearest: true,
        };
        let pics = pictures(&doc, &view, Some(&lib));
        let p = pics.iter().find(|p| p.id == id).expect("a picture");
        // The red outline is part of the picture.
        assert!(
            p.rgba
                .chunks(4)
                .any(|c| c[0] > 200 && c[1] < 60 && c[3] > 200)
        );
    }

    #[test]
    fn glyphs_outside_the_view_are_not_drawn() {
        let lib = library();
        let mut doc = Document::new(5000, 400, 72.0);
        let id = doc.add_layer(None, "t", LayerKind::Pixel).unwrap();
        let data = TextData {
            text: "far away words far away words far away words".into(),
            family: "DejaVu Sans".into(),
            size: 60.0,
            ..TextData::default()
        };
        doc.replace_text(id, Some(data)).unwrap();
        // 8x on the start of the text: the picture covers only the view, never the whole line.
        let view = DetailView {
            camera: Transform::scale_about(8.0, 8.0, (0.0, 0.0)),
            size: (500, 400),
            nearest: true,
        };
        let pics = pictures(&doc, &view, Some(&lib));
        let p = pics.iter().find(|p| p.id == id).expect("a picture");
        assert!(p.origin.0 + p.size.0 as i32 <= 500 && p.size.1 <= 400);
    }

    #[test]
    fn a_table_is_drawn_again_at_the_view_scale() {
        let lib = library();
        let mut doc = Document::new(300, 200, 72.0);
        let id = doc.add_layer(None, "table", LayerKind::Pixel).unwrap();
        let mut t = nvp_core::TableData::new(2, 2, 60.0, 30.0);
        t.border_width = 1.0;
        t.border_color = [0, 0, 0, 255];
        t.cells[0].text.text = "Hi".into();
        t.cells[0].text.family = "DejaVu Sans".into();
        doc.replace_table(id, Some(t)).unwrap();
        assert!(worth_it(&doc), "a table gains from the detail render");
        let size = (1000, 800);
        let view = DetailView {
            camera: Transform::scale_about(3.7, 3.7, (0.0, 0.0)),
            size,
            nearest: true,
        };
        let pics = pictures(&doc, &view, Some(&lib));
        let p = pics.iter().find(|p| p.id == id).expect("a picture");
        assert!(p.size.0 > 100, "covers the table, not a stub");
        // A row of the picture across the vertical lines: lines are 3.7 px wide and only their
        // edge pixels are partly covered (the stored picture enlarged would smear much more).
        let a = alpha_of(p, size);
        let y = 300usize; // inside the second row, below the text
        let row = &a[y * size.0 as usize..(y + 1) * size.0 as usize];
        let soft = row.iter().filter(|v| **v > 0 && **v < 255).count();
        let solid = row.iter().filter(|v| **v == 255).count();
        assert!(solid >= 4, "three lines of 3.7 px: {solid}");
        assert!(soft <= 8, "crisp edges: {soft} partly covered pixels");
    }

    #[test]
    fn a_picture_frame_shows_its_full_picture_when_magnified() {
        // A 400 px picture with one dark column, in a 40 px frame: at 8x the column is under one
        // screen pixel wide, not the 8 pixels of the frame's own enlarged picture.
        let mut pic = nvp_core::TiledImage::new(400, 400);
        pic.fill_rect(0, 0, 400, 400, [255, 255, 255, 255]);
        pic.fill_rect(200, 0, 1, 400, [0, 0, 0, 255]);
        let mut doc = Document::new(100, 100, 72.0);
        let id = doc.add_layer(None, "frame", LayerKind::Pixel).unwrap();
        let mut f = nvp_core::ImageFrameData::empty(40.0, 40.0);
        f.picture = Some(std::sync::Arc::new(pic));
        f.fit = nvp_core::PictureFit::Stretch;
        doc.replace_imageframe(id, Some(f)).unwrap();
        assert!(worth_it(&doc));
        let size = (400, 400);
        let view = DetailView {
            camera: Transform::scale_about(8.0, 8.0, (0.0, 0.0)),
            size,
            nearest: true,
        };
        let pics = pictures(&doc, &view, None);
        let p = pics.iter().find(|p| p.id == id).expect("a picture");
        let y = 100i32;
        let dark: Vec<i32> = (0..p.size.0 as i32)
            .filter(|x| {
                let i = (((y - p.origin.1) * p.size.0 as i32 + x) * 4) as usize;
                p.rgba[i + 3] > 0 && p.rgba[i] < 200
            })
            .collect();
        assert!(!dark.is_empty(), "the column is there");
        assert!(dark.len() <= 3, "narrow, not 8 pixels wide: {}", dark.len());
        // The frame ends sharply at its edge (40 * 8 = 320).
        assert_eq!(p.origin.0 + p.size.0 as i32, 321);
    }

    #[test]
    fn what_the_detail_render_redraws_is_shapes_text_tables_and_frames() {
        let mut doc = Document::new(50, 50, 72.0);
        let id = doc.add_layer(None, "box", LayerKind::Pixel).unwrap();
        assert!(!is_redrawn(&doc, id));
        doc.replace_vector(id, Some(square(1.0, 1.0, 5.0, 5.0)))
            .unwrap();
        assert!(is_redrawn(&doc, id));
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    #[test]
    #[ignore]
    fn time_many_shapes_at_view_scale() {
        use nvp_core::{LayerKind, Node, SubPath, VectorData};
        let mut doc = Document::new(4000, 4000, 72.0);
        for i in 0..300 {
            let id = doc.add_layer(None, "s", LayerKind::Pixel).unwrap();
            let (x, y) = ((i % 20) as f32 * 190.0, (i / 20) as f32 * 250.0);
            let v = VectorData {
                paths: vec![SubPath {
                    nodes: vec![
                        Node::corner(x, y),
                        Node::corner(x + 150.0, y + 10.0),
                        Node::corner(x + 80.0, y + 200.0),
                    ],
                    closed: true,
                }],
                fill: Some(nvp_core::Paint::Solid([255, 0, 0, 255])),
                stroke: None,
                fill_rule: nvp_core::FillRule::NonZero,
                origin: (0, 0),
                extras: Vec::new(),
                global_fill: None,
                global_stroke: None,
                overprint: false,
                repeater: None,
            };
            doc.replace_vector(id, Some(v)).unwrap();
        }
        for scale in [2.0f32, 8.0, 40.0] {
            let view = DetailView {
                camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
                size: (3000, 1900),
                nearest: true,
            };
            let t = std::time::Instant::now();
            let n = pictures(&doc, &view, None).len();
            eprintln!("scale {scale}: {n} pictures in {:?}", t.elapsed());
        }
    }

    /// Large shapes: each one fills most of the view (the expensive case of finding 4).
    #[test]
    #[ignore]
    fn time_large_shapes_at_view_scale() {
        use nvp_core::LayerKind;
        let mut doc = Document::new(4000, 4000, 72.0);
        for i in 0..40 {
            let id = doc.add_layer(None, "s", LayerKind::Pixel).unwrap();
            let o = i as f32 * 20.0;
            doc.replace_vector(id, Some(super::tests::square(o, o, o + 1200.0, o + 800.0)))
                .unwrap();
        }
        for scale in [1.5f32, 4.0] {
            let view = DetailView {
                camera: Transform::scale_about(scale, scale, (0.0, 0.0)),
                size: (2400, 1500),
                nearest: true,
            };
            let t = std::time::Instant::now();
            let pics = pictures(&doc, &view, None);
            let mb: usize = pics.iter().map(|p| p.rgba.len()).sum::<usize>() / 1_000_000;
            eprintln!(
                "scale {scale}: {} large pictures, {mb} MB in {:?}",
                pics.len(),
                t.elapsed()
            );
        }
    }
}

#[cfg(test)]
mod scene {
    use super::*;

    /// Writes a document with shapes, a rotated group and filters to the file named by
    /// `NVP_SCENE_OUT`, to look at in the program. Not a real test.
    #[test]
    #[ignore]
    fn write_a_scene_for_looking_at() {
        use nvp_core::{Filter, History, LayerKind, Node, SubPath, Transform, VectorData};
        let Ok(out) = std::env::var("NVP_SCENE_OUT") else {
            return;
        };
        let mut doc = Document::new(1200, 900, 72.0);
        let bg = doc.add_layer(None, "Background", LayerKind::Pixel).unwrap();
        doc.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 1200, 900, [235, 235, 225, 255]);
        let tri = |x: f32, y: f32, s: f32, col: [u8; 4]| VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(x, y),
                    Node::corner(x + s, y + s * 0.2),
                    Node::corner(x + s * 0.4, y + s),
                ],
                closed: true,
            }],
            fill: Some(nvp_core::Paint::Solid(col)),
            stroke: None,
            fill_rule: nvp_core::FillRule::NonZero,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        };
        // Made the way the program makes a shape: the shape, its picture and the layer's place.
        let mut history = History::new();
        let mut make = |doc: &mut Document, name: &str, parent, data: VectorData| {
            let (data, img) =
                crate::app::Ui::render_shape(&data, Some((-256, -256, 1456, 1156))).unwrap();
            let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
            let before = doc.walk();
            history
                .execute(
                    Box::new(nvp_core::AddVectorLayer::new(name, parent, data, img, t)),
                    doc,
                )
                .unwrap();
            doc.walk()
                .into_iter()
                .find(|i| !before.contains(i))
                .unwrap()
        };
        make(
            &mut doc,
            "Triangle",
            None,
            tri(100.0, 100.0, 300.0, [200, 40, 40, 255]),
        );
        let g = doc.add_layer(None, "Group", LayerKind::Group).unwrap();
        doc.layer_mut(g).unwrap().transform = Transform::rotate_about(12.0, (700.0, 400.0));
        make(
            &mut doc,
            "In group",
            Some(g),
            tri(600.0, 300.0, 300.0, [30, 60, 200, 255]),
        );
        doc.add_filter_layer(
            None,
            "Vignette",
            Filter::Vignette {
                amount: -0.5,
                radius: 0.5,
                softness: 0.6,
            },
        )
        .unwrap();
        nvp_io::nvp::save(std::path::Path::new(&out), &doc).unwrap();
    }
}
