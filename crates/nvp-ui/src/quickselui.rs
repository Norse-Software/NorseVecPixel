//! The Quick Selection tool: paint over what you want and the selection grows to the region
//! the strokes ask for (graph cut, `nvp_raster::quickselect`). Dragging shows a live preview made
//! on a small copy of the picture; when the button is released the full-size result is made on a
//! worker thread and becomes the selection as ONE undo step. Alt (or the Subtract button) takes
//! the region away instead.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use egui::{Color32, PointerButton};
use nvp_core::{LayerId, SelectOp, TiledMask};
use nvp_raster::quickselect::{self, PREVIEW_SIDE, QuickParams, Stroke, Working};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

const LABEL: &str = "Quick selection";
/// The preview is made again at most this often while dragging.
const PREVIEW_EVERY: Duration = Duration::from_millis(50);

/// Options of the tool and the work in progress.
pub struct QuickSelState {
    /// Brush diameter in canvas pixels.
    pub size: f32,
    /// Subtract instead of add (Alt does the same for one stroke).
    pub subtract: bool,
    /// Look at the whole picture (true) or the selected layer alone.
    pub sample_all: bool,
    /// Refine the result's edge with Select and Mask (radius 2).
    pub auto_enhance: bool,
    drag: Option<Drag>,
    job: Option<Job>,
}

impl Default for QuickSelState {
    fn default() -> Self {
        Self {
            size: 30.0,
            subtract: false,
            sample_all: true,
            auto_enhance: false,
            drag: None,
            job: None,
        }
    }
}

impl QuickSelState {
    /// A stroke is being painted or its full-size result is being made.
    pub fn busy(&self) -> bool {
        self.drag.is_some() || self.job.is_some()
    }

    /// Drops the work in progress; the selection stays as it is.
    pub fn cancel(&mut self) {
        self.drag = None;
        self.job = None;
    }
}

/// One drag of the tool.
struct Drag {
    op: SelectOp,
    radius: f32,
    points: Vec<(f32, f32)>,
    picture: Arc<Vec<[u8; 4]>>,
    base: Option<TiledMask>,
    small: Working,
    /// Where the background may be sampled in the small copy.
    region: Option<Vec<bool>>,
    /// The present selection on the small copy (selected or not).
    base_small: Vec<bool>,
    segs: Vec<[f32; 4]>,
    dirty: bool,
    last: Option<Instant>,
}

/// The full-size result being made on a worker thread.
struct Job {
    rx: mpsc::Receiver<Option<TiledMask>>,
    revision: u64,
    selection_revision: u64,
    epoch: u64,
    op: SelectOp,
    /// The outline shown until the result comes.
    segs: Vec<[f32; 4]>,
}

impl Ui {
    /// The picture Quick Selection looks at, as RGBA8 (sRGB, straight alpha).
    fn quick_select_picture(&self, sample_all: bool) -> Result<Vec<[u8; 4]>, String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        let layer: Option<LayerId> = if sample_all {
            None
        } else {
            Some(
                self.selected
                    .filter(|id| self.doc.layer(*id).is_some())
                    .ok_or("Select a layer, or turn on Sample all layers")?,
            )
        };
        Ok(crate::selmask::encode(&self.picture_pixels(layer)))
    }

    /// The region the strokes ask for, at canvas size (not yet combined with the selection).
    pub fn quick_select_region(
        &self,
        strokes: &[Stroke],
        op: SelectOp,
        sample_all: bool,
        auto_enhance: bool,
    ) -> Result<TiledMask, String> {
        let picture = self.quick_select_picture(sample_all)?;
        let (w, h) = self.doc.canvas_size();
        let base = self.doc.selection();
        let params = QuickParams {
            auto_enhance,
            ..QuickParams::default()
        };
        quickselect::quick_select(
            &picture,
            w as usize,
            h as usize,
            strokes,
            region_of(base, op),
            &params,
        )
        .filter(|m| !m.is_empty())
        .ok_or_else(|| "Nothing to select there: paint over the picture".to_string())
    }

    /// Quick Selection in one go (the API, and a click with the tool): the region the strokes
    /// ask for is added to (or, with `SelectOp::Subtract`, taken from) the selection as ONE undo
    /// step.
    pub fn quick_select(
        &mut self,
        strokes: &[Stroke],
        op: SelectOp,
        sample_all: bool,
        auto_enhance: bool,
    ) -> Result<(), String> {
        let region = self.quick_select_region(strokes, op, sample_all, auto_enhance)?;
        self.commit_selection(region, op, LABEL);
        Ok(())
    }

    /// Starts a stroke at canvas point `p`.
    fn quick_select_begin(&mut self, p: (f32, f32), op: SelectOp) -> Result<(), String> {
        let picture = self.quick_select_picture(self.quick_sel.sample_all)?;
        let (w, h) = self.doc.canvas_size();
        let small = Working::new(&picture, w as usize, h as usize, PREVIEW_SIDE)
            .ok_or("The picture is empty")?;
        let base = self.doc.selection().cloned();
        let region = region_of(base.as_ref(), op).map(|(m, inside)| small.region(m, inside));
        let base_small = match &base {
            Some(m) => small.region(m, true),
            None => vec![false; small.w * small.h],
        };
        self.quick_sel.job = None;
        self.quick_sel.drag = Some(Drag {
            op,
            radius: (self.quick_sel.size / 2.0).max(0.5),
            points: vec![p],
            picture: Arc::new(picture),
            base,
            small,
            region,
            base_small,
            segs: Vec::new(),
            dirty: true,
            last: None,
        });
        self.quick_select_preview(true);
        Ok(())
    }

    /// Makes the preview outline again when the stroke changed (at most every 50 ms unless
    /// `now`).
    fn quick_select_preview(&mut self, now: bool) {
        let Some(d) = self.quick_sel.drag.as_mut() else {
            return;
        };
        if !d.dirty || (!now && d.last.is_some_and(|t| t.elapsed() < PREVIEW_EVERY)) {
            return;
        }
        d.dirty = false;
        d.last = Some(Instant::now());
        let stroke = [Stroke {
            points: d.points.clone(),
            radius: d.radius,
            foreground: true,
        }];
        let s = &d.small;
        let Some(labels) = quickselect::segment(
            &s.image,
            s.w,
            s.h,
            &s.strokes(&stroke),
            d.region.as_deref(),
            QuickParams::default().smoothness,
        ) else {
            return;
        };
        let shown: Vec<bool> = labels
            .iter()
            .zip(&d.base_small)
            .map(|(&l, &b)| match d.op {
                SelectOp::Subtract => b && !l,
                SelectOp::Intersect => b && l,
                _ => b || l,
            })
            .collect();
        let m =
            nvp_raster::mask_from_fn(s.w as u32, s.h as u32, |i| if shown[i] { 255 } else { 0 });
        let f = s.f as f32;
        d.segs = nvp_raster::outline(&m)
            .into_iter()
            .map(|g| [g[0] * f, g[1] * f, g[2] * f, g[3] * f])
            .collect();
    }

    /// Ends the stroke: the full-size result is made on a worker thread.
    fn quick_select_end(&mut self) {
        let Some(d) = self.quick_sel.drag.take() else {
            return;
        };
        let (w, h) = self.doc.canvas_size();
        let strokes = vec![Stroke {
            points: d.points,
            radius: d.radius,
            foreground: true,
        }];
        let params = QuickParams {
            auto_enhance: self.quick_sel.auto_enhance,
            ..QuickParams::default()
        };
        let (tx, rx) = mpsc::channel();
        let (picture, base, op) = (d.picture, d.base, d.op);
        let spawned = std::thread::Builder::new()
            .name("quick-select".into())
            .spawn(move || {
                let r = quickselect::quick_select(
                    &picture,
                    w as usize,
                    h as usize,
                    &strokes,
                    region_of(base.as_ref(), op),
                    &params,
                );
                let _ = tx.send(r);
            });
        if spawned.is_err() {
            self.message = Some("Quick selection could not start a worker".into());
            return;
        }
        self.quick_sel.job = Some(Job {
            rx,
            revision: self.doc.revision(),
            selection_revision: self.doc.selection_revision(),
            epoch: self.epoch,
            op,
            segs: d.segs,
        });
    }

    /// Takes a finished result (called every frame). True while one is still being made.
    pub fn quick_select_poll(&mut self) -> bool {
        let Some(job) = self.quick_sel.job.as_ref() else {
            return false;
        };
        let got = match job.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.quick_sel.job = None;
                return false;
            }
        };
        let Some(job) = self.quick_sel.job.take() else {
            return false;
        };
        if job.epoch != self.epoch
            || job.revision != self.doc.revision()
            || job.selection_revision != self.doc.selection_revision()
        {
            // The document changed meanwhile: the result is out of date.
            return false;
        }
        match got.filter(|m| !m.is_empty()) {
            Some(region) => self.commit_selection(region, job.op, LABEL),
            None => self.message = Some("Nothing to select there".into()),
        }
        false
    }
}

/// Where the background may be sampled: outside the selection when adding, inside when
/// subtracting.
fn region_of(base: Option<&TiledMask>, op: SelectOp) -> Option<(&TiledMask, bool)> {
    base.map(|m| (m, matches!(op, SelectOp::Subtract)))
}

fn op_for(app: &Ui, m: egui::Modifiers) -> SelectOp {
    if m.alt || app.quick_sel.subtract {
        SelectOp::Subtract
    } else {
        SelectOp::Add
    }
}

/// Canvas input of the tool.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let m = ui.input(|i| i.modifiers);
    let pos = ui.input(|i| i.pointer.interact_pos());
    if response.drag_started_by(PointerButton::Primary)
        && let Some(p) = pos
    {
        let op = op_for(app, m);
        if let Err(e) = app.quick_select_begin(xf.to_doc(p), op) {
            app.message = Some(e);
        }
    }
    if response.dragged_by(PointerButton::Primary)
        && let (Some(p), Some(d)) = (pos, app.quick_sel.drag.as_mut())
    {
        let q = xf.to_doc(p);
        let last = d.points.last().copied().unwrap_or(q);
        // A new point every quarter of the brush is plenty.
        if (q.0 - last.0).hypot(q.1 - last.1) >= (d.radius / 4.0).max(0.5) {
            d.points.push(q);
            d.dirty = true;
        }
    }
    app.quick_select_preview(false);
    if response.drag_stopped() && app.quick_sel.drag.is_some() {
        app.quick_select_end();
    }
    if response.clicked_by(PointerButton::Primary)
        && let Some(p) = pos
    {
        let op = op_for(app, m);
        match app.quick_select_begin(xf.to_doc(p), op) {
            Ok(()) => app.quick_select_end(),
            Err(e) => app.message = Some(e),
        }
    }
}

/// Polls the worker and draws the brush outline (called every frame).
pub fn draw(painter: &egui::Painter, app: &mut Ui, xf: Xf) {
    if app.quick_select_poll() {
        painter
            .ctx()
            .request_repaint_after(Duration::from_millis(30));
    }
    if app.tool != crate::persona::Tool::QuickSelect {
        return;
    }
    if let Some(p) = painter.ctx().input(|i| i.pointer.hover_pos())
        && painter.clip_rect().contains(p)
    {
        let r = app.quick_sel.size / 2.0 * xf.zoom;
        painter.circle_stroke(p, r, egui::Stroke::new(2.5, Color32::from_black_alpha(140)));
        painter.circle_stroke(p, r, egui::Stroke::new(1.0, Color32::WHITE));
        let sign = if app.quick_sel.subtract || painter.ctx().input(|i| i.modifiers.alt) {
            "-"
        } else {
            "+"
        };
        painter.text(
            p,
            egui::Align2::CENTER_CENTER,
            sign,
            egui::FontId::proportional(14.0),
            Color32::WHITE,
        );
    }
}

/// Draws the preview outline in place of the selection's own while a stroke or its result is
/// on its way. True when it drew one.
pub fn draw_outline(painter: &egui::Painter, app: &Ui, xf: Xf) -> bool {
    let segs = match (&app.quick_sel.drag, &app.quick_sel.job) {
        (Some(d), _) => &d.segs,
        (None, Some(j)) => &j.segs,
        _ => return false,
    };
    if segs.is_empty() {
        return false;
    }
    let white = egui::Stroke::new(1.0, Color32::WHITE);
    let dark = egui::Stroke::new(1.0, Color32::BLACK);
    let dashed = segs.len() <= 20_000;
    for s in segs {
        let (a, b) = (xf.to_screen(s[0], s[1]), xf.to_screen(s[2], s[3]));
        painter.line_segment([a, b], white);
        if dashed {
            painter.extend(egui::Shape::dashed_line(&[a, b], dark, 4.0, 4.0));
        }
    }
    true
}

/// The options bar of the tool.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Size");
    ui.add(crate::slider::Slider::new(&mut app.quick_sel.size, 1.0..=500.0).logarithmic(true))
        .named("Size");
    if ui
        .selectable_label(!app.quick_sel.subtract, "Add")
        .on_hover_text("Strokes add to the selection")
        .clicked()
    {
        app.quick_sel.subtract = false;
    }
    if ui
        .selectable_label(app.quick_sel.subtract, "Subtract")
        .on_hover_text("Strokes take away from the selection (or hold Alt)")
        .clicked()
    {
        app.quick_sel.subtract = true;
    }
    ui.checkbox(&mut app.quick_sel.sample_all, "Sample all layers");
    ui.checkbox(&mut app.quick_sel.auto_enhance, "Auto-enhance")
        .on_hover_text("Refine the edge against the picture after each stroke");
    if app.quick_sel.job.is_some() {
        ui.spinner();
    }
    crate::menus::tool_hint(ui, "Paint over what you want · Alt subtracts");
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Document, LayerKind};

    /// A document with a flat red disc on a noisy grey layer.
    fn ui_with_disc() -> Ui {
        let mut doc = Document::new(120, 90, 72.0);
        let id = doc
            .add_layer(None, "Picture", LayerKind::Pixel)
            .expect("layer");
        let img = doc.pixels_mut(id).expect("pixels");
        let mut seed = 1u64;
        for y in 0..90u32 {
            for x in 0..120u32 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let n = (seed >> 58) as u8;
                let inside = (x as f32 - 60.0).powi(2) + (y as f32 - 45.0).powi(2) <= 25.0 * 25.0;
                let px = if inside {
                    [210, 40, 30, 255]
                } else {
                    [70 + n, 70 + n, 70 + n, 255]
                };
                img.set_pixel(x, y, px);
            }
        }
        let mut ui = Ui::demo();
        ui.replace_document(doc, None);
        ui.selected = Some(id);
        ui
    }

    #[test]
    fn a_click_selects_the_disc_in_one_undo_step_and_alt_takes_it_away() {
        let mut ui = ui_with_disc();
        let steps = ui.history.labels().count();
        let click = |x: f32, y: f32| {
            vec![Stroke {
                points: vec![(x, y)],
                radius: 4.0,
                foreground: true,
            }]
        };
        ui.quick_select(&click(60.0, 45.0), SelectOp::Add, true, false)
            .unwrap();
        assert_eq!(ui.history.labels().count(), steps + 1);
        let sel = ui.doc.selection().unwrap().clone();
        assert_eq!(sel.get(60, 45), 255);
        assert_eq!(sel.get(5, 5), 0);
        let (x0, y0, x1, y1) = sel.bounds().unwrap();
        assert!(
            (33..=37).contains(&x0) && (83..=87).contains(&x1),
            "{x0}..{x1}"
        );
        assert!(
            (18..=22).contains(&y0) && (68..=72).contains(&y1),
            "{y0}..{y1}"
        );
        // Subtracting the same region empties the selection again.
        ui.quick_select(&click(60.0, 45.0), SelectOp::Subtract, true, false)
            .unwrap();
        assert!(ui.doc.selection().is_none_or(|s| s.get(60, 45) == 0));
        ui.undo();
        assert_eq!(ui.doc.selection().unwrap().get(60, 45), 255);
    }

    #[test]
    fn the_drag_preview_and_the_worker_make_one_step() {
        let mut ui = ui_with_disc();
        let steps = ui.history.labels().count();
        ui.quick_select_begin((55.0, 45.0), SelectOp::Add).unwrap();
        {
            let d = ui.quick_sel.drag.as_mut().unwrap();
            d.points.push((65.0, 45.0));
            d.dirty = true;
        }
        ui.quick_select_preview(true);
        assert!(!ui.quick_sel.drag.as_ref().unwrap().segs.is_empty());
        assert!(ui.quick_sel.busy());
        assert!(ui.doc.selection().is_none(), "the preview changes nothing");
        ui.quick_select_end();
        let t = Instant::now();
        while ui.quick_select_poll() {
            assert!(t.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!ui.quick_sel.busy());
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.doc.selection().unwrap().get(60, 45), 255);
    }

    #[test]
    fn a_result_for_a_changed_document_is_dropped() {
        let mut ui = ui_with_disc();
        ui.quick_select_begin((60.0, 45.0), SelectOp::Add).unwrap();
        ui.quick_select_end();
        ui.select_all();
        let t = Instant::now();
        while ui.quick_select_poll() {
            assert!(t.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
        }
        let all = ui.doc.selection().unwrap();
        assert_eq!(all.get(1, 1), 255, "select all stays");
    }

    #[test]
    fn nothing_to_select_and_no_document_are_errors() {
        let mut ui = ui_with_disc();
        let off = [Stroke {
            points: vec![(-100.0, -100.0)],
            radius: 3.0,
            foreground: true,
        }];
        assert!(ui.quick_select(&off, SelectOp::Add, true, false).is_err());
        assert!(ui.doc.selection().is_none());
        ui.quick_sel.sample_all = false;
        ui.selected = None;
        assert!(ui.quick_select_begin((10.0, 10.0), SelectOp::Add).is_err());
    }
}
