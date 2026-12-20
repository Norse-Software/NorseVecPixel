//! The canvas: pan, zoom, painting, and the GPU-composited page.

use eframe::egui_wgpu::{self, wgpu};
use egui::{Color32, PointerButton, Rect, Response, Sense, Vec2};
use nvp_core::{SelectOp, TiledMask};
use nvp_gpu::PresentParams;
use nvp_raster::StrokePath;

use crate::app::{
    ActiveMaskStroke, ActiveStroke, CallbackTrait, GpuCanvas, MarqueeDrag, MarqueeShape, Ui,
};
use crate::persona::Tool;

/// A view command issued by a menu or shortcut, carried out on the next canvas frame (when the
/// canvas size is known).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewCmd {
    FitToWindow,
    ActualSize,
    /// Zoom to this many screen points per document pixel (from the status bar slider).
    SetZoom(f32),
    ZoomIn,
    ZoomOut,
    RotateBy(f32),
    ResetRotation,
    /// Fit the view to a canvas rectangle (x0, y0, x1, y1).
    FitRect([f32; 4]),
}

pub struct View {
    /// Screen points per document pixel.
    pub zoom: f32,
    /// Offset of the page centre from the canvas centre, in points.
    pub pan: Vec2,
    /// Rotation in radians, clockwise on screen, around the page centre.
    pub rotation: f32,
    /// Screen pixels per point of the last frame (for the zoom readout and "actual size").
    pub ppp: f32,
    /// Size of the canvas widget in points, as of the last frame (for the Navigator).
    pub canvas_size: Vec2,
    pub pending: Option<ViewCmd>,
    /// How the detail render must look this frame (`None` unless the view is magnified).
    pub detail: Option<crate::detail::DetailRequest>,
    /// The last fit to the window, while the view still is that fit: when the area the view
    /// works in changes size (a window resized, cards or panels hidden), the page is fitted
    /// again.
    pub fitted: Option<ViewFit>,
}

/// A view fitted to its area (`View::fitted`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewFit {
    /// The size of the area it was fitted to (points).
    pub area: Vec2,
    pub zoom: f32,
    pub rotation: f32,
    pub doc: (f32, f32),
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 0.2,
            pan: Vec2::ZERO,
            rotation: 0.0,
            ppp: 1.0,
            canvas_size: Vec2::ZERO,
            pending: None,
            detail: None,
            fitted: None,
        }
    }
}

impl View {
    /// Zoom as shown to the user: 100 % means one document pixel per screen pixel.
    pub fn zoom_percent(&self) -> u32 {
        (self.zoom * self.ppp * 100.0).round() as u32
    }

    pub fn rotation_degrees(&self) -> f32 {
        self.rotation.to_degrees()
    }
}

/// Mapping between document pixels and screen points for one frame.
#[derive(Clone, Copy)]
pub struct Xf {
    /// Screen position of the page centre.
    pub center: egui::Pos2,
    pub zoom: f32,
    pub rotation: f32,
    pub doc_size: (f32, f32),
}

impl Xf {
    pub fn to_screen(self, x: f32, y: f32) -> egui::Pos2 {
        let (dx, dy) = (
            (x - self.doc_size.0 / 2.0) * self.zoom,
            (y - self.doc_size.1 / 2.0) * self.zoom,
        );
        let (s, c) = self.rotation.sin_cos();
        egui::pos2(
            self.center.x + c * dx - s * dy,
            self.center.y + s * dx + c * dy,
        )
    }

    /// `to_screen` for a point given as a pair.
    pub fn to_screen_pos(self, p: (f32, f32)) -> egui::Pos2 {
        self.to_screen(p.0, p.1)
    }

    pub fn to_doc(self, p: egui::Pos2) -> (f32, f32) {
        let (rx, ry) = (p.x - self.center.x, p.y - self.center.y);
        let (s, c) = self.rotation.sin_cos();
        (
            self.doc_size.0 / 2.0 + (c * rx + s * ry) / self.zoom,
            self.doc_size.1 / 2.0 + (-s * rx + c * ry) / self.zoom,
        )
    }

    /// The pan (page centre relative to the canvas centre) that puts document point `p` in the
    /// middle of the canvas, for this zoom and rotation.
    pub fn pan_to_centre(self, p: (f32, f32)) -> Vec2 {
        let at_origin = Xf {
            center: egui::Pos2::ZERO,
            ..self
        };
        let s = at_origin.to_screen(p.0, p.1);
        Vec2::new(-s.x, -s.y)
    }

    fn page_corners(self) -> [egui::Pos2; 4] {
        let (w, h) = self.doc_size;
        [
            self.to_screen(0.0, 0.0),
            self.to_screen(w, 0.0),
            self.to_screen(w, h),
            self.to_screen(0.0, h),
        ]
    }
}

pub const MIN_ZOOM: f32 = 0.02;
/// Pictures made of pixels show as huge blocks long before this; shapes stay smooth to the end.
pub const MAX_ZOOM: f32 = 1000.0;

struct CanvasCallback {
    params: PresentParams,
    /// The view transform of a float document (`None` = the sRGB curve).
    scene: Option<nvp_core::SceneView>,
}

impl CallbackTrait for CanvasCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = resources.get_mut::<GpuCanvas>() {
            // The picture's own size (the texture is smaller for a canvas longer than the card allows).
            let size = match gpu.compositor.canvas_size() {
                (0, _) | (_, 0) => gpu.compositor.size(),
                canvas => canvas,
            };
            if let Some(texture) = gpu.compositor.result().cloned() {
                let detail = gpu.compositor.detail();
                let encoded = gpu.compositor.blends_encoded();
                gpu.presenter.set_encoded_filtering(encoded);
                gpu.presenter.set_scene_view(device, self.scene);
                gpu.presenter
                    .prepare(device, &texture, size, self.params, detail);
            }
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(gpu) = resources.get::<GpuCanvas>() {
            gpu.presenter.draw(pass);
        }
    }
}

/// The empty workspace: no page until the user asks for one.
fn welcome(ui: &mut egui::Ui, app: &mut Ui, rect: egui::Rect) {
    let mut area = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_center_size(
                rect.center(),
                egui::vec2(rect.width().min(900.0) - 40.0, 520.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    crate::recentui::logo(&mut area, 72.0);
    area.add_space(6.0);
    area.add(crate::icons::wordmark(40.0));
    area.add_space(8.0);
    area.heading("No document open");
    area.add_space(6.0);
    area.weak("Create one, open a file, or drop a picture here.");
    area.add_space(14.0);
    crate::welcomeui::quick_start(&mut area, app);
    area.add_space(14.0);
    let mut hide = app.settings.welcome_hidden;
    crate::helpui::hide_switch(&mut area, &mut hide);
    if hide != app.settings.welcome_hidden {
        app.set_welcome_hidden(hide);
    }
    area.add_space(14.0);
    crate::recentui::recent_row(&mut area, app);
}

/// The detail render the view needs: only when the page is magnified on screen and the widget is
/// not absurdly large.
fn detail_request(
    rect: Rect,
    ppp: f32,
    xf: Xf,
    proxy_scale: f32,
) -> Option<crate::detail::DetailRequest> {
    let scale = xf.zoom * ppp;
    // Normally above 100 %; for a canvas shown as a reduced copy, above the copy's resolution.
    if scale <= crate::detail::MIN_SCALE.min(proxy_scale) {
        return None;
    }
    let min = (
        (rect.min.x * ppp).round() as i32,
        (rect.min.y * ppp).round() as i32,
    );
    let max = (
        (rect.max.x * ppp).round() as i32,
        (rect.max.y * ppp).round() as i32,
    );
    let size = ((max.0 - min.0).max(0) as u32, (max.1 - min.1).max(0) as u32);
    if size.0 == 0
        || size.1 == 0
        || size.0 > crate::detail::MAX_SIDE
        || size.1 > crate::detail::MAX_SIDE
    {
        return None;
    }
    Some(crate::detail::DetailRequest {
        camera: crate::detail::camera(
            (xf.center.x * ppp, xf.center.y * ppp),
            xf.rotation,
            scale,
            xf.doc_size,
            min,
        ),
        size,
    })
}

pub fn show(ui: &mut egui::Ui, app: &mut Ui) {
    show_canvas(ui, app);
    // Esc's first step ends with the Move tool, now that the tool has seen the key.
    app.finish_escape();
}

fn show_canvas(ui: &mut egui::Ui, app: &mut Ui) {
    app.sync_tool_brush();
    app.forget_stale_panel_pick();
    let (response, painter) = ui.allocate_painter(
        ui.available_size(),
        Sense::click_and_drag() | Sense::FOCUSABLE,
    );
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new("test_canvas_rect"), response.rect));
    // While text is typed on the canvas, the canvas owns the keyboard: Tab and the arrow keys
    // are the text's, not a way to move between buttons.
    if app.text_session.is_some() && !app.cmd_palette.open && !ui.ctx().text_edit_focused() {
        let id = response.id;
        ui.memory_mut(|m| {
            m.request_focus(id);
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }
    crate::focusring::skip(ui.ctx(), response.id);
    let rect = response.rect;
    crate::theme::paint_canvas_ground(&painter, rect);
    // In the floating layout cards cover parts of the canvas: the page is fitted and centred in
    // the free part and the rulers sit at its edges (the picture is still drawn under the cards).
    let free = free_area(app.canvas_free, rect);
    if !app.has_document {
        welcome(ui, app, free);
        return;
    }

    let ppp = ui.ctx().pixels_per_point();
    app.view.ppp = ppp;
    app.view.canvas_size = free.size();
    let center = free.center();
    let (page_w, page_h) = app.doc.canvas_size();
    refit_when_resized(&mut app.view, free, (page_w as f32, page_h as f32));
    apply_view_command(app, free, (page_w as f32, page_h as f32));

    // Pan: middle/right button, scroll wheel, or the Hand tool. Zoom: Ctrl+scroll / pinch,
    // around the pointer.
    if response.dragged_by(PointerButton::Middle)
        || response.dragged_by(PointerButton::Secondary)
        || (app.tool == Tool::Hand && response.dragged_by(PointerButton::Primary))
    {
        app.view.pan += response.drag_delta();
    }
    // A pinch of several fingers is handled by the touch gestures (`touchgest`) when they are
    // on; egui would count it as a zoom here too.
    let pinch_taken =
        app.settings.touch_gestures && !app.stylus.near && ui.input(|i| i.multi_touch().is_some());
    if response.hovered() && !pinch_taken {
        let (scroll, zoom_delta, hover) =
            ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
        app.view.pan += scroll;
        if (zoom_delta - 1.0).abs() > f32::EPSILON {
            let old = app.view.zoom;
            let new = (old * zoom_delta).clamp(MIN_ZOOM, MAX_ZOOM);
            if let Some(h) = hover {
                // Keep the point under the pointer fixed.
                let rel = h - center - app.view.pan;
                app.view.pan += rel - rel * (new / old);
            }
            app.view.zoom = new;
        }
    }

    // At exactly 100 % the page is put on whole framebuffer pixels so that it is not smeared by
    // half a pixel, at other views its centre (so the sharp render's tiles survive a pan);
    // every overlay below uses this same centre through `xf`.
    let page_center = center + app.view.pan;
    let snapped = crate::detail::snap_view_center(
        [page_center.x * ppp, page_center.y * ppp],
        (page_w, page_h),
        app.view.zoom * ppp,
        app.view.rotation,
    );
    let xf = Xf {
        center: egui::pos2(snapped[0] / ppp, snapped[1] / ppp),
        zoom: app.view.zoom,
        rotation: app.view.rotation,
        doc_size: (page_w as f32, page_h as f32),
    };

    app.view.detail = detail_request(rect, ppp, xf, app.proxy_scale);
    app.snap_hits = Default::default();
    app.rotate_hint = None;
    // Two or more fingers move, pinch and turn the view and take the pointer from the tools.
    let touching = crate::touchgest::input(&response, ui, app, free);
    // Turning the view by hand (R or Shift+Space held) takes the pointer from everything.
    let spinning = touching || crate::viewspin::input(&response, ui, app, free);
    // Dragging a guide out of a ruler (or moving one) takes the pointer from the tools.
    let guide_busy = spinning || crate::rulers::input(&response, ui, app, xf, free);
    // Free Transform and Transform Selection take all pointer input; a drag inside a selection
    // moves it.
    let guide_busy = guide_busy || crate::freexf::input(&response, ui, app, xf);
    let guide_busy = guide_busy || crate::selmove::transform_input(&response, ui, app, xf);
    // The symmetry centre handle takes the pointer from the painting tools while it is dragged.
    let guide_busy = guide_busy || crate::symmetryui::input(&response, ui, app, xf);
    // Select and Mask keeps the pointer for its brushes; no tool may change the document.
    let guide_busy = guide_busy || crate::selmask::input(&response, ui, app, xf);
    let moving_selection = !guide_busy && crate::selmove::move_input(&response, ui, app, xf);
    if !guide_busy && !moving_selection {
        paint_input(&response, ui, app, xf);
        clone_input(&response, ui, app, xf);
        retouch_input(&response, ui, app, xf);
        crate::liquifyui::liquify_input(&response, ui, app, xf);
        crate::liquifyui::spot_heal_input(&response, ui, app, xf);
        crate::patchui::patch_input(&response, ui, app, xf);
        selection_input(&response, ui, app, xf);
        if app.tool == Tool::Move {
            // A gradient fill layer's handles take the pointer from the Move tool.
            if !crate::animui::motion_path_input(&response, ui, app, xf)
                && !crate::fillhandles::input(&response, ui, app, xf)
                && !crate::flarehandle::input(&response, ui, app, xf)
            {
                crate::mover::input(&response, ui, app, xf);
            }
            crate::layermenu::canvas_menu(&response, app, xf);
        } else {
            crate::mover::finish(app);
        }
        // A double-click on a text box edits it, whatever tool is active, with the caret where
        // it was clicked. The Text tool does not see this double-click (it would select a word).
        let mut text_started = false;
        if app.tool != Tool::Text
            && response.double_clicked_by(PointerButton::Primary)
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
            && let Some(id) = app.text_layer_at(xf.to_doc(pos))
        {
            app.tool = Tool::Text;
            app.edit_text_at(id, xf.to_doc(pos));
            text_started = true;
        }
        if text_started {
            // Started above; nothing else this frame.
        } else if app.tool == Tool::Text && app.eyedropper.text_pick {
            // A pick of the text colour: the click samples, the caret stays where it is.
            crate::eyedropper::input(&response, ui, app, xf);
        } else if app.tool == Tool::Text {
            crate::textui::canvas_input(&response, ui, app, xf);
        } else if app.tool == Tool::TextOnPath {
            crate::pathtool::input(&response, ui, app, xf);
        } else if app.tool == Tool::TextFrame {
            crate::textui::frame_input(&response, ui, app, xf);
        } else if app.tool == Tool::PictureFrame {
            crate::imageframeui::input(&response, ui, app, xf);
        } else if app.tool == Tool::Table {
            crate::tableui::input(&response, ui, app, xf);
        } else {
            crate::textui::leave(app);
        }
        match app.tool {
            Tool::Shape => crate::vectorui::shape_input(&response, ui, app, xf),
            Tool::Pen => crate::vectorui::pen_input(&response, ui, app, xf),
            Tool::Node => crate::vectorui::node_input(&response, ui, app, xf),
            Tool::Corner => crate::vectorui::corner_input(&response, ui, app, xf),
            Tool::ShapeBuilder => crate::builderui::input(&response, ui, app, xf),
            Tool::Pencil => crate::vectorui::pencil_input(&response, ui, app, xf),
            Tool::Eyedropper => crate::eyedropper::input(&response, ui, app, xf),
            Tool::Artboard => crate::artboards::input(&response, ui, app, xf),
            Tool::Perspective | Tool::MeshWarp => crate::warpui::input(&response, ui, app, xf),
            Tool::Slice => crate::exportui::slice_input(&response, ui, app, xf),
            Tool::Knife => crate::pathops2ui::knife_input(&response, ui, app, xf),
            Tool::Scissors => crate::pathops2ui::scissors_input(&response, ui, app, xf),
            Tool::QuickSelect => crate::quickselui::input(&response, ui, app, xf),
            Tool::Pin => crate::animui::rig::pin_input(&response, ui, app, xf),
            Tool::Bone => crate::animui::rig::bone_input(&response, ui, app, xf),
            _ => {}
        }
        if !matches!(app.tool, Tool::Perspective | Tool::MeshWarp) {
            app.finish_warp_drag();
        }
        if app.tool != Tool::Slice {
            app.slice_drag = None;
        }
        if app.tool != Tool::Shape {
            app.shape_drag = None;
        }
        if app.tool != Tool::TextFrame {
            app.frame_drag = None;
            app.frame_handle = None;
        }
        if app.tool != Tool::Table {
            app.table_drag = None;
            app.commit_table_edit();
        }
        if app.tool != Tool::PictureFrame {
            app.image_new = None;
            if app.image_drag.take().is_some() {
                app.commit_image_edit();
            }
        }
        if app.tool != Tool::Pencil {
            app.pencil = None;
        }
        if app.tool != Tool::Artboard {
            app.artboard_drag = None;
        }
        if app.tool != Tool::Pen {
            crate::vectorui::finish_pen(app, false);
        }
        if app.tool == Tool::Crop {
            crate::crop::input(&response, ui, app, xf);
        } else {
            app.crop = None;
            app.crop_drag = None;
        }
    }

    let corners = xf.page_corners();
    // In the light looks a soft shadow round the page (a few widening rings) parts a white
    // page from the light ground; the dark grounds already do that.
    if crate::theme::mode() == crate::theme::Mode::Light {
        let middle = corners.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / 4.0;
        for k in (1..=5).rev() {
            let grow = k as f32 * 1.5;
            let ring: Vec<_> = corners
                .iter()
                .map(|p| {
                    let out = (p.to_vec2() - middle).normalized() * grow * std::f32::consts::SQRT_2;
                    *p + out + Vec2::new(0.0, 1.0)
                })
                .collect();
            painter.add(egui::Shape::convex_polygon(
                ring,
                Color32::from_black_alpha(10),
                egui::Stroke::NONE,
            ));
        }
    }
    let shadow: Vec<_> = corners.iter().map(|p| *p + Vec2::new(0.0, 3.0)).collect();
    painter.add(egui::Shape::convex_polygon(
        shadow,
        Color32::from_black_alpha(90),
        egui::Stroke::NONE,
    ));
    painter.add(egui_wgpu::Callback::new_paint_callback(
        rect,
        CanvasCallback {
            params: PresentParams {
                center_px: [xf.center.x * ppp, xf.center.y * ppp],
                rotation: xf.rotation,
                scale: xf.zoom * ppp,
                cell_px: 12.0 * ppp,
                exposure_ev: if app.doc.is_float() { app.hdr_ev } else { 0.0 },
            },
            scene: app.doc.scene_view(),
        },
    ));
    if !app.has_artboards() {
        painter.add(egui::Shape::closed_line(
            corners.to_vec(),
            egui::Stroke::new(1.0, crate::theme::tokens().field_edge_hover),
        ));
    }

    crate::artboards::draw(&painter, ui, app, xf);
    crate::rulers::draw_pixel_grid(&painter, app, xf, ppp);
    crate::rulers::draw_grid(&painter, app, xf);
    crate::rulers::draw_baseline_grids(&painter, app, xf);
    crate::selectui::draw_channel_overlay(&painter, app, xf);
    if app.quick_mask.is_some() {
        crate::selectui::draw_quick_mask(&painter, app, xf);
    } else {
        draw_selection(&painter, app, xf);
    }
    draw_clone_source(&painter, ui, app, xf);
    crate::symmetryui::draw(&painter, app, xf);
    crate::shiftline::draw(&painter, ui, app, xf);
    if app.tool == Tool::Move {
        crate::mover::draw_frame(&painter, app, xf);
        crate::fillhandles::draw(&painter, app, xf);
        crate::flarehandle::draw(&painter, app, xf);
        crate::animui::draw_motion_path(&painter, app, xf);
    }
    crate::freexf::draw(&painter, app, xf);
    crate::xfbox::draw_rotate_hint(&painter, app.rotate_hint);
    if app.tool == Tool::Crop {
        crate::crop::draw(&painter, app, xf);
    }
    crate::textui::draw_frame(&painter, app, xf);
    if app.tool == Tool::PictureFrame {
        crate::imageframeui::draw(&painter, app, xf);
    }
    if app.tool == Tool::Table {
        crate::tableui::draw(&painter, app, xf);
    }
    if matches!(app.tool, Tool::Perspective | Tool::MeshWarp) {
        crate::warpui::draw(&painter, app, xf);
    }
    if app.tool == Tool::Patch {
        crate::patchui::draw(&painter, app, xf);
    }
    crate::exportui::draw(&painter, app, xf, app.tool == Tool::Slice);
    crate::vectorui::draw_overlay(&painter, ui, app, xf);
    crate::builderui::draw(&painter, app, xf);
    crate::pathtool::draw(&painter, app, xf);
    crate::pathops2ui::draw(&painter, app, xf);
    crate::arrangeui::draw(&painter, app, xf);
    crate::memeui::draw(&painter, app, xf);
    crate::quickselui::draw(&painter, app, xf);
    crate::animui::rig::draw(&painter, app, xf);
    if app.tool == Tool::Eyedropper || (app.tool == Tool::Text && app.eyedropper.text_pick) {
        crate::eyedropper::draw(&painter, ui, app, xf);
    }
    crate::rulers::draw_guides(&painter, ui, app, xf);
    crate::rulers::draw_rulers(&painter, ui, app, xf, free);

    if matches!(
        app.tool,
        Tool::Brush
            | Tool::Eraser
            | Tool::Marquee
            | Tool::Lasso
            | Tool::MagicWand
            | Tool::Fill
            | Tool::Crop
            | Tool::CloneStamp
            | Tool::Heal
            | Tool::SpotHeal
            | Tool::Patch
            | Tool::Liquify
            | Tool::Dodge
            | Tool::Burn
            | Tool::Sponge
            | Tool::Smudge
            | Tool::BlurBrush
            | Tool::SharpenBrush
            | Tool::RedEye
            | Tool::ColourReplace
            | Tool::Perspective
            | Tool::MeshWarp
            | Tool::Slice
            | Tool::ShapeBuilder
            | Tool::TextOnPath
            | Tool::Knife
            | Tool::Scissors
            | Tool::QuickSelect
            | Tool::Pin
            | Tool::Bone
    ) && response.hovered()
    {
        ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::Crosshair);
    } else if app.tool == Tool::Hand && response.hovered() {
        ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::Grab);
    }
}

/// The part of the canvas widget `rect` the view works in: the part no floating card covers, or
/// the whole widget when there are no cards (or what they leave is too small to use).
pub(crate) fn free_area(free: Option<Rect>, rect: Rect) -> Rect {
    free.map(|f| f.intersect(rect))
        .filter(|f| f.width() >= 80.0 && f.height() >= 80.0)
        .unwrap_or(rect)
}

/// A view that is still the fit it was given is fitted again when the area it works in changed
/// size (or the page did); once the person zooms, pans or turns it, it is no fit any more.
fn refit_when_resized(v: &mut View, rect: Rect, doc: (f32, f32)) {
    let Some(f) = v.fitted else {
        return;
    };
    let still = v.zoom == f.zoom && v.pan == Vec2::ZERO && v.rotation == f.rotation;
    if !still {
        v.fitted = None;
    } else if v.pending.is_none()
        && ((rect.size() - f.area).length() > 0.5 || doc != f.doc)
        && rect.width() > 0.0
        && rect.height() > 0.0
    {
        v.pending = Some(ViewCmd::FitToWindow);
    }
}

/// Carries out a pending menu/shortcut view command now that the canvas size is known.
fn apply_view_command(app: &mut Ui, rect: Rect, doc: (f32, f32)) {
    let Some(cmd) = app.view.pending.take() else {
        return;
    };
    let v = &mut app.view;
    v.fitted = None;
    match cmd {
        ViewCmd::FitToWindow => {
            // Size of the rotated page's bounding box.
            let (s, c) = v.rotation.sin_cos();
            let bw = doc.0 * c.abs() + doc.1 * s.abs();
            let bh = doc.0 * s.abs() + doc.1 * c.abs();
            let fit = (rect.width() / bw).min(rect.height() / bh) * 0.92;
            v.zoom = fit.clamp(MIN_ZOOM, MAX_ZOOM);
            v.pan = Vec2::ZERO;
            v.fitted = Some(ViewFit {
                area: rect.size(),
                zoom: v.zoom,
                rotation: v.rotation,
                doc,
            });
        }
        ViewCmd::ActualSize => v.zoom = (1.0 / v.ppp).clamp(MIN_ZOOM, MAX_ZOOM),
        ViewCmd::SetZoom(z) => {
            let new = z.clamp(MIN_ZOOM, MAX_ZOOM);
            v.pan *= new / v.zoom;
            v.zoom = new;
        }
        ViewCmd::ZoomIn | ViewCmd::ZoomOut => {
            let factor = if cmd == ViewCmd::ZoomIn { 1.25 } else { 0.8 };
            let new = (v.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            v.pan *= new / v.zoom;
            v.zoom = new;
        }
        ViewCmd::RotateBy(radians) => {
            v.rotation = (v.rotation + radians).rem_euclid(std::f32::consts::TAU);
        }
        ViewCmd::ResetRotation => v.rotation = 0.0,
        ViewCmd::FitRect([x0, y0, x1, y1]) => {
            let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
            let (s, c) = v.rotation.sin_cos();
            let bw = w * c.abs() + h * s.abs();
            let bh = w * s.abs() + h * c.abs();
            v.zoom = ((rect.width() / bw).min(rect.height() / bh) * 0.9).clamp(MIN_ZOOM, MAX_ZOOM);
            let at = Xf {
                center: egui::Pos2::ZERO,
                zoom: v.zoom,
                rotation: v.rotation,
                doc_size: doc,
            };
            v.pan = at.pan_to_centre(((x0 + x1) / 2.0, (y0 + y1) / 2.0));
        }
    }
}

/// Brush and eraser input. Paints straight into the selected pixel layer while the mouse
/// moves, and records the whole stroke as one undo step when it ends.
/// The points a stroke gets this frame, with pressure and tilt at each: all the positions the
/// pen reported (it reports far more than one per frame) while it is in use, else the pointer.
pub(crate) fn stroke_points(app: &Ui, ui: &egui::Ui) -> Vec<crate::tablet::PenPoint> {
    // egui runs a frame a second time when a pass is discarded (a new grid sizing itself, for
    // instance); the positions of this frame belong to its first pass only, or the stroke
    // would jump back to the frame's first position and draw the piece again.
    if ui.ctx().current_pass_index() > 0 {
        return Vec::new();
    }
    if app.stylus.near {
        return app
            .stylus
            .trail
            .iter()
            .filter(|p| p.down)
            .copied()
            .collect();
    }
    ui.input(|i| i.pointer.interact_pos())
        .map(|pos| {
            vec![crate::tablet::PenPoint {
                pos,
                pressure: 1.0,
                down: true,
                tilt: (0.0, 0.0),
            }]
        })
        .unwrap_or_default()
}

/// The brush for one dab: pressure and tilt of the pen applied as the settings ask.
pub(crate) fn dab_for(
    s: &crate::settings::Settings,
    brush: &nvp_raster::Brush,
    p: &crate::tablet::PenPoint,
) -> nvp_raster::Brush {
    let b = crate::tablet::pressure_brush(
        brush,
        p.pressure,
        s.pen_size.then_some(&s.pen_size_curve),
        s.pen_flow.then_some(&s.pen_flow_curve),
    );
    crate::tablet::tilt_brush(&b, p.tilt, s.pen_tilt)
}

/// A new stroke on `layer` with the live brush style: the stabiliser's rope is measured in
/// screen points (so it feels the same at every zoom), symmetry copies follow the layer, and a
/// mixer brush that is not cleaned starts with the paint the last stroke left.
pub(crate) fn new_path(
    app: &Ui,
    layer: nvp_core::LayerId,
    zoom: f32,
    style: nvp_raster::BrushStyle,
) -> StrokePath {
    let eff = app.doc.effective_transform(layer);
    let (sx, sy) = eff.scale();
    let layer_scale = ((sx.abs() + sy.abs()) / 2.0).max(1e-3);
    let mut path = StrokePath::with_style(style);
    path.set_stabiliser_scale(1.0 / (zoom.max(1e-4) * layer_scale));
    path.set_copies(app.symmetry_copies_for(layer));
    path.set_mixer_state(app.mixer_carry);
    path.set_pixel_perfect(app.pixel_perfect);
    path
}

/// Whether the pen's trail of this frame still holds positions with the tip down: on the frame
/// the pen lifts, the positions it reported before lifting must still be painted.
pub(crate) fn pen_tail(app: &Ui, ui: &egui::Ui) -> bool {
    app.stylus.near && ui.ctx().current_pass_index() == 0 && app.stylus.trail.iter().any(|p| p.down)
}

/// The points of a stroke's first frame when it is a Shift+click line: from the last stroke's
/// end (`from`, document coordinates) to the press (kept to 15 degree steps with Ctrl). The
/// rest of the frame's positions follow from the press on.
fn line_points(
    from: (f32, f32),
    points: &[crate::tablet::PenPoint],
    xf: Xf,
    mods: egui::Modifiers,
) -> Vec<crate::tablet::PenPoint> {
    let Some(first) = points.first().copied() else {
        return Vec::new();
    };
    let to = crate::shiftline::target(from, xf.to_doc(first.pos), mods);
    let mut out = vec![
        crate::tablet::PenPoint {
            pos: xf.to_screen(from.0, from.1),
            ..first
        },
        crate::tablet::PenPoint {
            pos: xf.to_screen(to.0, to.1),
            ..first
        },
    ];
    if !(mods.command || mods.ctrl) {
        out.extend(points.iter().skip(1).copied());
    }
    out
}

fn paint_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use crate::shiftline::LineKind;
    let painting_tool = matches!(app.tool, Tool::Brush | Tool::Eraser);
    let pen_down = app.stylus.near && app.stylus.down && response.is_pointer_button_down_on();
    let busy = app.stroke.is_some() || app.mask_stroke.is_some() || app.quick_mask_stroking();
    let primary_down = pen_down
        || response.dragged_by(PointerButton::Primary)
        || response.clicked_by(PointerButton::Primary)
        || (busy && pen_tail(app, ui));
    let mods = ui.input(|i| i.modifiers);

    // Quick mask mode: the brush adds to the selection, the eraser (or the pen's eraser end)
    // takes away. A stroke that ends where it started fills its inside (`quickloop.rs`).
    if app.quick_mask.is_some() {
        if painting_tool && primary_down {
            let brush = app.brush;
            let erase = app.tool == Tool::Eraser || (app.stylus.near && app.stylus.eraser);
            let value = if erase { 0 } else { 255 };
            if !app.quick_mask_stroking() {
                let copies = app.quick_mask_symmetry();
                app.quick_mask_begin_stroke(xf.zoom, copies);
            }
            let settings = app.settings.clone();
            for p in stroke_points(app, ui) {
                let (x, y) = xf.to_doc(p.pos);
                let dab = dab_for(&settings, &brush, &p);
                app.quick_mask_dab(&dab, value, x, y);
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            app.quick_mask_stroke_end();
        }
        return;
    }

    // Painting on a layer mask: black hides, white reveals (the brush colour's brightness
    // decides); the eraser always reveals.
    if let Some(layer) = app.editable_mask_layer() {
        if painting_tool && primary_down {
            // A selection limits the stroke on the canvas grid: put a moved layer on it first.
            if app.mask_stroke.is_none() && app.doc.selection().is_some() {
                app.ensure_canvas_aligned(layer);
            }
            let brush = app.brush;
            let value = if app.tool == Tool::Eraser {
                255
            } else {
                let [r, g, b] = brush.color.map(f32::from);
                (0.299 * r + 0.587 * g + 0.114 * b).round() as u8
            };
            if app
                .mask_stroke
                .as_ref()
                .is_some_and(|s| s.rec.layer() != layer)
            {
                finish_mask_stroke(app);
            }
            let mut line = None;
            if app.mask_stroke.is_none() {
                line = crate::shiftline::start(app, LineKind::Mask, Some(layer), mods);
                let path = new_path(app, layer, xf.zoom, app.brush_style.clone());
                app.mask_stroke = Some(ActiveMaskStroke {
                    rec: nvp_core::MaskRecorder::new(layer),
                    path,
                    value,
                });
            }
            let mut points = stroke_points(app, ui);
            if let Some(from) = line {
                points = line_points(from, &points, xf, mods);
            }
            if let Some(last) = points.last() {
                crate::shiftline::note(app, LineKind::Mask, Some(layer), xf.to_doc(last.pos));
            }
            let settings = app.settings.clone();
            let Some(stroke) = app.mask_stroke.as_mut() else {
                return;
            };
            for p in points {
                let place = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p.pos));
                let dab = dab_for(&settings, &brush, &p);
                app.last_dab = Some(dab);
                if let (Some(((x, y), moved)), Some((lm, sel))) =
                    (place, app.doc.mask_and_selection(layer))
                {
                    let sel = if moved { None } else { sel };
                    stroke
                        .path
                        .add_mask_point(lm, &mut stroke.rec, &dab, sel, value, x, y);
                }
            }
        }
        if app.mask_stroke.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            end_mask_stroke(app);
            finish_mask_stroke(app);
        }
        return;
    }
    finish_mask_stroke(app);

    // Where the paint goes. A Brush stroke with a layer selected that cannot take paint (a
    // shape, text, table, picture frame, group, adjustment, or nothing) starts a new pixel
    // layer above it; the selected layer is never turned into pixels for painting.
    // A frame layer (or one of its cels): the paint goes into the cel at the playhead.
    if painting_tool && primary_down && app.stroke.is_none() {
        app.anim_cel_paint_redirect();
    }
    let mut target = match app.paint_target() {
        crate::paintlayer::PaintTarget::Layer(id) => Some(id),
        _ => None,
    };
    let starting = painting_tool && primary_down && app.stroke.is_none();
    if starting && target.is_none() {
        match app.paint_target() {
            crate::paintlayer::PaintTarget::Blocked(why) => app.message = Some(why),
            _ if app.tool == Tool::Brush && !(app.stylus.near && app.stylus.eraser) => {
                target = app.start_paint_on_new_layer();
            }
            _ => {
                app.message = Some(
                    "The eraser works on pixel layers: select one, or rasterise this layer \
                     first (Layer menu)"
                        .into(),
                );
            }
        }
    }
    if let Some(layer) = target
        && painting_tool
        && primary_down
        && app.stroke.is_none()
    {
        app.ensure_not_text(layer);
        if app.doc.selection().is_some() {
            app.ensure_canvas_aligned(layer);
        }
        make_paint_room(app, layer);
    }

    let brush = nvp_raster::Brush {
        erase: app.tool == Tool::Eraser || (app.stylus.near && app.stylus.eraser),
        ..app.brush
    };

    if let (true, Some(layer), true) = (painting_tool, target, primary_down) {
        if app.stroke.as_ref().is_some_and(|s| s.rec.layer() != layer) {
            finish_stroke(app);
        }
        let mut line = None;
        if app.stroke.is_none() {
            line = crate::shiftline::start(app, LineKind::Paint, Some(layer), mods);
            let path = new_path(app, layer, xf.zoom, app.brush_style.clone());
            app.stroke = Some(ActiveStroke {
                rec: nvp_core::StrokeRecorder::new(layer),
                path,
            });
        }
        let mut points = stroke_points(app, ui);
        if let Some(from) = line {
            points = line_points(from, &points, xf, mods);
        }
        if let Some(last) = points.last() {
            crate::shiftline::note(app, LineKind::Paint, Some(layer), xf.to_doc(last.pos));
        }
        let settings = app.settings.clone();
        let Some(stroke) = app.stroke.as_mut() else {
            return;
        };
        for p in points {
            let place = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p.pos));
            let dab = dab_for(&settings, &brush, &p);
            app.last_dab = Some(dab);
            if let (Some(((x, y), moved)), Some((img, mask))) =
                (place, app.doc.pixels_and_selection(layer))
            {
                let mask = if moved { None } else { mask };
                stroke
                    .path
                    .add_point(img, &mut stroke.rec, &dab, mask, x, y);
            }
        }
    }
    if app.stroke.is_some() && !ui.input(|i| i.pointer.primary_down()) {
        if painting_tool {
            end_paint_stroke(app);
        } else if matches!(app.tool, Tool::CloneStamp | Tool::Heal) {
            end_clone_stroke(app);
        }
        finish_stroke(app);
    }
}

/// The button went up on a paint stroke: the stabilised brush catches up with the pointer,
/// and a mixer brush remembers what it carries.
fn end_paint_stroke(app: &mut Ui) {
    let Some(brush) = app.last_dab.take() else {
        return;
    };
    let Some(stroke) = app.stroke.as_mut() else {
        return;
    };
    let layer = stroke.rec.layer();
    let moved = !app.doc.effective_transform(layer).is_identity();
    if let Some((img, sel)) = app.doc.pixels_and_selection(layer) {
        let sel = if moved { None } else { sel };
        stroke.path.end(img, &mut stroke.rec, &brush, sel);
    }
    if stroke.path.style().mixer.is_some() {
        app.mixer_carry = stroke.path.mixer_state();
    }
}

/// The same for a stroke on a layer mask.
fn end_mask_stroke(app: &mut Ui) {
    let Some(brush) = app.last_dab.take() else {
        return;
    };
    let Some(stroke) = app.mask_stroke.as_mut() else {
        return;
    };
    let layer = stroke.rec.layer();
    let moved = !app.doc.effective_transform(layer).is_identity();
    if let Some((lm, sel)) = app.doc.mask_and_selection(layer) {
        let sel = if moved { None } else { sel };
        stroke
            .path
            .end_mask(lm, &mut stroke.rec, &brush, sel, stroke.value);
    }
}

pub(crate) fn select_op(modifiers: egui::Modifiers) -> SelectOp {
    match (modifiers.shift, modifiers.alt) {
        (true, true) => SelectOp::Intersect,
        (true, false) => SelectOp::Add,
        (false, true) => SelectOp::Subtract,
        (false, false) => SelectOp::Replace,
    }
}

/// Marquee, magic wand and bucket fill input.
fn selection_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let zoom = xf.zoom;
    let to_doc = |p: egui::Pos2| xf.to_doc(p);
    let (w, h) = app.doc.canvas_size();
    let modifiers = ui.input(|i| i.modifiers);

    match app.tool {
        Tool::Marquee => {
            // The corner is where the button went down, not where egui noticed the drag
            // (that is one drag threshold, or one fast mouse step, later).
            if response.drag_started_by(PointerButton::Primary)
                && let Some(p) = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
            {
                let d = to_doc(p);
                app.marquee_drag = Some(MarqueeDrag {
                    start: d,
                    current: d,
                });
            }
            if response.dragged_by(PointerButton::Primary)
                && let (Some(drag), Some(p)) = (
                    app.marquee_drag.as_mut(),
                    ui.input(|i| i.pointer.interact_pos()),
                )
            {
                drag.current = to_doc(p);
            }
            if response.drag_stopped()
                && let Some(drag) = app.marquee_drag.take()
            {
                let (x0, x1) = (
                    drag.start.0.min(drag.current.0),
                    drag.start.0.max(drag.current.0),
                );
                let (y0, y1) = (
                    drag.start.1.min(drag.current.1),
                    drag.start.1.max(drag.current.1),
                );
                if (x1 - x0) * zoom < 2.0 && (y1 - y0) * zoom < 2.0 {
                    app.deselect();
                } else {
                    let shape = match app.marquee_shape {
                        MarqueeShape::Rectangle => TiledMask::rect(
                            w,
                            h,
                            x0.max(0.0).round() as u32,
                            y0.max(0.0).round() as u32,
                            x1.max(0.0).round() as u32,
                            y1.max(0.0).round() as u32,
                        ),
                        MarqueeShape::Ellipse => TiledMask::ellipse(w, h, x0, y0, x1, y1),
                    };
                    app.commit_selection(shape, select_op(modifiers), "Marquee selection");
                }
            }
            if response.clicked_by(PointerButton::Primary) {
                app.deselect();
            }
        }
        Tool::Lasso => {
            if response.drag_started_by(PointerButton::Primary)
                && app.lasso_points.is_empty()
                && let Some(p) = ui.input(|i| i.pointer.press_origin())
            {
                // The loop starts where the button went down, and the keys held now decide how
                // it combines (letting go of Shift before the button changes nothing).
                app.lasso_points.push(to_doc(p));
                app.lasso_op = select_op(modifiers);
            }
            if response.dragged_by(PointerButton::Primary)
                && let Some(p) = ui.input(|i| i.pointer.interact_pos())
            {
                let d = to_doc(p);
                let far_enough = app.lasso_points.last().is_none_or(|l| {
                    ((d.0 - l.0).powi(2) + (d.1 - l.1).powi(2)).sqrt() * zoom >= 2.0
                });
                if far_enough {
                    app.lasso_points.push(d);
                }
            }
            if response.drag_stopped() {
                let mut points = std::mem::take(&mut app.lasso_points);
                // Where the button came up is part of the loop (a fast flick can end between
                // two drag frames).
                if let Some(p) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos())) {
                    let d = to_doc(p);
                    if points.last().is_some_and(|l| *l != d) {
                        points.push(d);
                    }
                }
                if points.len() >= 3 {
                    let shape = nvp_raster::lasso(w, h, &points);
                    app.commit_selection(shape, app.lasso_op, "Lasso selection");
                }
            }
            if response.clicked_by(PointerButton::Primary) {
                app.deselect();
            }
        }
        Tool::MagicWand | Tool::Fill if response.clicked_by(PointerButton::Primary) => {
            let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
                return;
            };
            let (x, y) = to_doc(pos);
            if x < 0.0 || y < 0.0 {
                return;
            }
            if app.tool == Tool::Fill {
                app.flood_fill_at(x as u32, y as u32);
                return;
            }
            let Some(layer) = app.editable_pixel_layer().or(app.selected) else {
                return;
            };
            let Some(region) = app.wand_at(layer, x as u32, y as u32) else {
                app.message = Some("Select a pixel layer first".into());
                return;
            };
            app.commit_selection(region, select_op(modifiers), "Magic wand selection");
        }
        _ => {}
    }
    if app.tool != Tool::Marquee {
        app.marquee_drag = None;
    }
    if app.tool != Tool::Lasso {
        app.lasso_points.clear();
    }
}

/// The outline of the current selection (white with a dark dashed line on top), and the
/// marquee being dragged.
fn draw_selection(painter: &egui::Painter, app: &mut Ui, xf: Xf) {
    let to_screen = |x: f32, y: f32| xf.to_screen(x, y);

    let previewed =
        crate::selmove::draw(painter, app, xf) || crate::freexf::draw_selection(painter, app, xf);
    // Select and Mask draws its own ants (or none) while it is on.
    let previewed = crate::selmask::draw(painter, app, xf) || previewed;
    // A Quick Selection stroke shows its preview outline instead.
    let previewed = crate::quickselui::draw_outline(painter, app, xf) || previewed;
    let rev = app.doc.selection_revision();
    if !previewed && app.outline_cache.0 != rev {
        let segs = app
            .doc
            .selection()
            .map(nvp_raster::outline)
            .unwrap_or_default();
        app.outline_cache = (rev, segs);
    }
    let white = egui::Stroke::new(1.0, Color32::WHITE);
    let dark = egui::Stroke::new(1.0, Color32::BLACK);
    let many = app.outline_cache.1.len() > 20_000;
    for s in app.outline_cache.1.iter().filter(|_| !previewed) {
        let (a, b) = (to_screen(s[0], s[1]), to_screen(s[2], s[3]));
        painter.line_segment([a, b], white);
        if !many {
            painter.extend(egui::Shape::dashed_line(&[a, b], dark, 4.0, 4.0));
        }
    }

    if app.lasso_points.len() >= 2 {
        let line: Vec<_> = app
            .lasso_points
            .iter()
            .map(|p| to_screen(p.0, p.1))
            .collect();
        painter.add(egui::Shape::line(line.clone(), white));
        painter.extend(egui::Shape::dashed_line(&line, dark, 4.0, 4.0));
    }

    if let Some(d) = app.marquee_drag {
        let (x0, x1) = (d.start.0.min(d.current.0), d.start.0.max(d.current.0));
        let (y0, y1) = (d.start.1.min(d.current.1), d.start.1.max(d.current.1));
        let outline: Vec<egui::Pos2> = match app.marquee_shape {
            MarqueeShape::Rectangle => vec![
                to_screen(x0, y0),
                to_screen(x1, y0),
                to_screen(x1, y1),
                to_screen(x0, y1),
            ],
            MarqueeShape::Ellipse => (0..64)
                .map(|i| {
                    let t = i as f32 / 64.0 * std::f32::consts::TAU;
                    to_screen(
                        (x0 + x1) / 2.0 + (x1 - x0) / 2.0 * t.cos(),
                        (y0 + y1) / 2.0 + (y1 - y0) / 2.0 * t.sin(),
                    )
                })
                .collect(),
        };
        painter.add(egui::Shape::closed_line(outline.clone(), white));
        let mut closed = outline.clone();
        closed.push(outline[0]);
        painter.extend(egui::Shape::dashed_line(&closed, dark, 4.0, 4.0));
    }
}

pub(crate) fn finish_mask_stroke(app: &mut Ui) {
    if let Some(stroke) = app.mask_stroke.take()
        && let Some(mask) = app.doc.mask(stroke.rec.layer())
        && let Some(cmd) = stroke.rec.finish(mask)
    {
        app.history.record(Box::new(cmd));
    }
}

/// Clone stamp and healing brush: Alt+click sets the source point, painting copies from there.
fn clone_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let mode = match app.tool {
        Tool::CloneStamp => nvp_raster::CloneMode::Clone,
        Tool::Heal => nvp_raster::CloneMode::Heal,
        _ => return,
    };
    if app.editable_mask_layer().is_some() {
        return;
    }
    let pen_down = app.stylus.near && app.stylus.down && response.is_pointer_button_down_on();
    let primary = pen_down
        || response.dragged_by(PointerButton::Primary)
        || response.clicked_by(PointerButton::Primary);
    let Some(layer) = app.editable_pixel_layer() else {
        if primary {
            app.message = Some("Select a visible, unlocked pixel layer first".into());
        }
        return;
    };
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    if primary && app.stroke.is_none() {
        app.ensure_not_text(layer);
        if app.doc.selection().is_some() {
            app.ensure_canvas_aligned(layer);
        }
    }
    let Some((pt, _moved)) = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(pos)) else {
        return;
    };
    let alt = ui.input(|i| i.modifiers.alt);
    if alt && response.clicked_by(PointerButton::Primary) {
        app.clone_source = Some((layer, pt));
        app.clone_offset = None;
        app.message = Some("Source point set - paint to copy from it".into());
        return;
    }
    if !primary || alt {
        return;
    }
    let Some((src_layer, src)) = app.clone_source else {
        app.message = Some("Alt+click to choose where to copy from".into());
        return;
    };
    if src_layer != layer {
        app.message = Some("The source point is on another layer: Alt+click again".into());
        return;
    }
    if app.stroke.as_ref().is_some_and(|s| s.rec.layer() != layer) {
        finish_stroke(app);
    }
    if app.stroke.is_none() && (app.clone_offset.is_none() || !app.clone_aligned) {
        app.clone_offset = Some((src.0 - pt.0, src.1 - pt.1));
    }
    let Some((fx, fy)) = app.clone_offset else {
        return;
    };
    let brush = app.brush;
    let settings = app.settings.clone();
    let points = stroke_points(app, ui);
    if app.stroke.is_none() {
        // Clone and heal use the stabiliser and symmetry; texture, dual tip, wet edges and
        // the mixer are about paint and are left out.
        let style = nvp_raster::BrushStyle {
            stabiliser: app.brush_style.stabiliser,
            ..nvp_raster::BrushStyle::default()
        };
        let path = new_path(app, layer, xf.zoom, style);
        app.stroke = Some(ActiveStroke {
            rec: nvp_core::StrokeRecorder::new(layer),
            path,
        });
    }
    let Some(stroke) = app.stroke.as_mut() else {
        return;
    };
    for p in points {
        let Some((pt, moved)) = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p.pos))
        else {
            continue;
        };
        let dab = dab_for(&settings, &brush, &p);
        app.last_dab = Some(dab);
        if let Some((img, sel)) = app.doc.pixels_and_selection(layer) {
            let sel = if moved { None } else { sel };
            let ActiveStroke { rec, path } = stroke;
            let dabs = path.feed(&dab, pt.0, pt.1);
            clone_dabs(img, rec, path, sel, mode, (fx, fy), &dabs);
        }
    }
}

/// Clone/heal dabs: a symmetry copy copies from the mirrored (or turned) source, so the
/// copied picture is mirrored too.
fn clone_dabs(
    img: &mut nvp_core::TiledImage,
    rec: &mut nvp_core::StrokeRecorder,
    path: &StrokePath,
    sel: Option<&TiledMask>,
    mode: nvp_raster::CloneMode,
    offset: (f32, f32),
    dabs: &[nvp_raster::Dab],
) {
    for d in dabs {
        let m = path.copy_map(d.copy);
        let o = (
            m.a * offset.0 + m.c * offset.1,
            m.b * offset.0 + m.d * offset.1,
        );
        let o = (o.0.round() as i32, o.1.round() as i32);
        nvp_raster::clone_dab(img, rec, &d.brush, sel, mode, o, d.x, d.y);
    }
}

/// The button went up on a clone/heal stroke: the stabilised brush catches up.
fn end_clone_stroke(app: &mut Ui) {
    let mode = match app.tool {
        Tool::CloneStamp => nvp_raster::CloneMode::Clone,
        Tool::Heal => nvp_raster::CloneMode::Heal,
        _ => return,
    };
    let (Some(brush), Some(offset)) = (app.last_dab.take(), app.clone_offset) else {
        return;
    };
    let Some(stroke) = app.stroke.as_mut() else {
        return;
    };
    let layer = stroke.rec.layer();
    let moved = !app.doc.effective_transform(layer).is_identity();
    if let Some((img, sel)) = app.doc.pixels_and_selection(layer) {
        let sel = if moved { None } else { sel };
        let ActiveStroke { rec, path } = stroke;
        let dabs = path.release(&brush);
        clone_dabs(img, rec, path, sel, mode, offset, &dabs);
    }
}

/// The retouch tool a tool button stands for.
pub fn retouch_tool_of(tool: Tool) -> Option<nvp_raster::RetouchTool> {
    use nvp_raster::RetouchTool as R;
    Some(match tool {
        Tool::Dodge => R::Dodge,
        Tool::Burn => R::Burn,
        Tool::Sponge => R::Sponge,
        Tool::Smudge => R::Smudge,
        Tool::BlurBrush => R::Blur,
        Tool::SharpenBrush => R::Sharpen,
        Tool::RedEye => R::RedEye,
        Tool::ColourReplace => R::ColourReplace,
        _ => return None,
    })
}

/// Dodge, burn, sponge, smudge, blur and sharpen: paint over the pixels of the selected layer.
fn retouch_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(kind) = retouch_tool_of(app.tool) else {
        return;
    };
    if app.editable_mask_layer().is_some() {
        return;
    }
    let pen_down = app.stylus.near && app.stylus.down && response.is_pointer_button_down_on();
    let primary = pen_down
        || response.dragged_by(PointerButton::Primary)
        || response.clicked_by(PointerButton::Primary);
    if !primary {
        return;
    }
    let Some(layer) = app.editable_pixel_layer() else {
        app.message = Some("Select a visible, unlocked pixel layer first".into());
        return;
    };
    if app.stroke.is_none() {
        app.retouch_carry = nvp_raster::Carry::default();
        app.ensure_not_text(layer);
        if app.doc.selection().is_some() {
            app.ensure_canvas_aligned(layer);
        }
    }
    if app.stroke.as_ref().is_some_and(|s| s.rec.layer() != layer) {
        finish_stroke(app);
    }
    let brush = app.brush;
    let settings = app.settings.clone();
    let retouch = nvp_raster::Retouch {
        tool: kind,
        ..app.retouch
    };
    let points = stroke_points(app, ui);
    let stroke = app.stroke.get_or_insert_with(|| ActiveStroke {
        rec: nvp_core::StrokeRecorder::new(layer),
        path: StrokePath::new(),
    });
    for p in points {
        let Some((pt, moved)) = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p.pos))
        else {
            continue;
        };
        let dab = dab_for(&settings, &brush, &p);
        if let Some((img, sel)) = app.doc.pixels_and_selection(layer) {
            let sel = if moved { None } else { sel };
            let ActiveStroke { rec, path } = stroke;
            let carry = &mut app.retouch_carry;
            path.walk(&dab, pt.0, pt.1, |x, y| {
                nvp_raster::retouch_dab(img, rec, &dab, sel, &retouch, carry, x, y);
            });
        }
    }
}

/// A circle where the clone/heal brush is copying from.
fn draw_clone_source(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf) {
    if !matches!(app.tool, Tool::CloneStamp | Tool::Heal) {
        return;
    }
    let Some((layer, src)) = app.clone_source else {
        return;
    };
    if app.editable_pixel_layer() != Some(layer) {
        return;
    }
    let eff = app.doc.effective_transform(layer);
    // While the pointer is over the canvas the circle follows it at the fixed offset.
    let hover = ui.input(|i| i.pointer.hover_pos()).and_then(|p| {
        let offset = app.clone_offset?;
        let (pt, _) = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p))?;
        Some((pt.0 + offset.0, pt.1 + offset.1))
    });
    let at = eff.apply(hover.unwrap_or(src));
    let centre = xf.to_screen(at.0, at.1);
    let r = (app.brush.radius * xf.zoom).max(4.0);
    let stroke = egui::Stroke::new(1.5, Color32::from_rgb(0xFF, 0xD0, 0x40));
    painter.circle_stroke(centre, r, stroke);
    painter.line_segment(
        [centre - Vec2::new(6.0, 0.0), centre + Vec2::new(6.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [centre - Vec2::new(0.0, 6.0), centre + Vec2::new(0.0, 6.0)],
        stroke,
    );
}

pub(crate) fn finish_stroke(app: &mut Ui) {
    let painted = app.stroke.as_ref().map(|s| s.rec.layer());
    let before = app.history.state_id();
    finish_stroke_steps(app);
    // A stroke on one cel only changes the frames that show it (RAM preview keeps the rest).
    if let Some(layer) = painted
        && app.history.state_id() != before
    {
        app.ram_preview_note_cel_edit(layer);
    }
}

fn finish_stroke_steps(app: &mut Ui) {
    let room = app.paint_room.take();
    let made = app.paint_made_layer.take();
    let painted = app.stroke.as_ref().map(|s| s.rec.layer());
    let mut recorded = false;
    if let Some(stroke) = app.stroke.take()
        && let Some(img) = app.doc.pixels(stroke.rec.layer())
        && let Some(cmd) = stroke.rec.finish(img)
    {
        app.history.record(Box::new(cmd));
        recorded = true;
    }
    // What was made ready for the stroke (a new layer, room on the layer) and the stroke are
    // one step; what was made for a stroke that painted nothing is given back.
    let Some(before) = room else {
        return;
    };
    let len = app.history.len();
    let Some(extra) = len
        .checked_sub(before + usize::from(recorded))
        .filter(|n| *n > 0)
    else {
        return;
    };
    if recorded {
        let steps = app.history.take_last(extra + 1);
        let label = steps
            .last()
            .map_or_else(|| "Paint".to_string(), |c| c.label().to_string());
        app.history
            .record(Box::new(nvp_core::Batch::applied(label, steps)));
        if let (Some(previous), Some(layer)) = (made, painted) {
            app.note_paint_layer(layer, previous);
        }
    } else {
        for mut step in app.history.take_last(extra).into_iter().rev() {
            if let Err(e) = step.revert(&mut app.doc) {
                eprintln!("could not give back what was made for a stroke: {e}");
            }
        }
        if let Some(previous) = made {
            app.selected = previous.filter(|&id| app.doc.layer(id).is_some());
            app.message = None;
        }
    }
}

/// Gives the pixel layer `layer` room for a stroke anywhere on the canvas before the stroke
/// starts: a moved, scaled or turned layer (or a rasterised shape, whose pixels only cover the
/// shape) would cut off paint outside its own pixel rectangle. The step is folded into the
/// stroke's undo step by `finish_stroke`.
pub(crate) fn make_paint_room(app: &mut Ui, layer: nvp_core::LayerId) {
    let Some(cmd) = nvp_core::ExtendLayer::for_canvas(&app.doc, layer) else {
        return;
    };
    let before = app.history.len();
    match app.history.execute(Box::new(cmd), &mut app.doc) {
        Ok(()) => {
            app.paint_room.get_or_insert(before);
        }
        Err(e) => eprintln!("could not make room on the layer: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xf(rotation_deg: f32) -> Xf {
        Xf {
            center: egui::pos2(500.0, 300.0),
            zoom: 0.37,
            rotation: rotation_deg.to_radians(),
            doc_size: (2480.0, 3508.0),
        }
    }

    #[test]
    fn document_centre_maps_to_the_view_centre_at_any_rotation() {
        for deg in [0.0, 15.0, 90.0, 200.0, 359.0] {
            let p = xf(deg).to_screen(1240.0, 1754.0);
            assert!(
                (p.x - 500.0).abs() < 1e-3 && (p.y - 300.0).abs() < 1e-3,
                "{deg}"
            );
        }
    }

    #[test]
    fn screen_and_document_coordinates_round_trip() {
        for deg in [0.0, 15.0, 45.0, 137.0, 270.0] {
            let t = xf(deg);
            for (x, y) in [(0.0, 0.0), (100.5, 2000.25), (2480.0, 3508.0)] {
                let (bx, by) = t.to_doc(t.to_screen(x, y));
                assert!(
                    (bx - x).abs() < 0.05 && (by - y).abs() < 0.05,
                    "{deg}: {x},{y} -> {bx},{by}"
                );
            }
        }
    }

    #[test]
    fn quarter_turn_is_clockwise_on_screen() {
        // A point to the right of the centre moves to below it (y grows downwards).
        let t = xf(90.0);
        let p = t.to_screen(1240.0 + 100.0, 1754.0);
        assert!((p.x - 500.0).abs() < 1e-2 && p.y > 300.0, "{p:?}");
    }

    #[test]
    fn panning_to_a_point_puts_it_in_the_middle_of_the_canvas() {
        for deg in [0.0, 30.0, 90.0, 200.0] {
            let base = xf(deg);
            let pan = base.pan_to_centre((300.0, 120.0));
            let moved = Xf {
                center: egui::Pos2::new(pan.x, pan.y),
                ..base
            };
            let s = moved.to_screen(300.0, 120.0);
            assert!(s.x.abs() < 1e-3 && s.y.abs() < 1e-3, "{deg}: {s:?}");
        }
    }
}
