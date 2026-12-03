//! Select and Mask: a mode with a live preview for refining the selection's edge against
//! the picture (`nvp_raster::matting`).
//!
//! The preview needs no shaders of its own: while the mode is on, the DISPLAY copy of the document
//! (`Ui::display_document`, `viewaids.rs`) gets one extra pixel layer on top that shows the result
//! the chosen way (a coloured overlay over what is not selected, black, white, cut out to
//! transparent with the Erase blend mode, or the mask in grey). Marching ants are drawn over the
//! canvas instead. Nothing in the real document changes until the result is applied, which is ONE
//! undo step.
//!
//! On a big canvas the preview is first worked out on a copy reduced to `PREVIEW_SIDE` (the
//! overlay layer is then that small picture scaled up by its layer transform), and at full size on
//! a worker thread as soon as no mouse button is held; the full result replaces the reduced one
//! when it is ready.
//!
//! Brushes inside the mode change only the session (the rough selection the matte starts from, or
//! the painted edge band), never the document: Refine Edge paints the band where it goes, Refine
//! Hair widens the band along the selection's edge where it touches it, Add / Subtract paint the
//! rough selection, and Quick Selection grows or shrinks it by the colour regions a stroke covers
//! (`nvp_raster::quickselect`). Applying is still ONE undo step.

use std::sync::{Arc, mpsc};

use egui::{Color32, Key, Modifiers};
use nvp_core::{
    Batch, BlendMode, Command, Document, LayerId, LayerKind, LayerMask, MoveLayer, PlaceImage,
    SelectOp, SetMask, SetSelection, TiledImage, TiledMask, Transform,
};
use nvp_raster::RefineParams;
use nvp_raster::matting::{self, Matte, MatteParams, MatteQuality, TRI_UNKNOWN};
use nvp_raster::quickselect::{self, QuickParams, Stroke};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// Longest side of the reduced preview.
pub const PREVIEW_SIDE: usize = 1024;
/// Largest refine brush, in canvas pixels.
pub const MAX_BRUSH: f32 = 500.0;

/// How the result is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum View {
    /// A coloured, half-transparent cover over what is not selected.
    #[default]
    Overlay,
    OnBlack,
    OnWhite,
    /// What is not selected is cut away (the canvas background shows).
    OnTransparent,
    /// Marching ants along the result's edge.
    Ants,
    /// The mask itself: white = selected, black = not.
    Mask,
}

impl View {
    pub const ALL: [View; 6] = [
        View::Overlay,
        View::OnBlack,
        View::OnWhite,
        View::OnTransparent,
        View::Ants,
        View::Mask,
    ];

    pub fn label(self) -> &'static str {
        match self {
            View::Overlay => "Overlay",
            View::OnBlack => "On black",
            View::OnWhite => "On white",
            View::OnTransparent => "On transparent",
            View::Ants => "Marching ants",
            View::Mask => "Black and white (mask)",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            View::Overlay => "overlay",
            View::OnBlack => "on_black",
            View::OnWhite => "on_white",
            View::OnTransparent => "on_transparent",
            View::Ants => "ants",
            View::Mask => "mask",
        }
    }

    pub fn from_code(code: &str) -> Option<View> {
        View::ALL.into_iter().find(|v| v.code() == code)
    }
}

/// Where the result goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Output {
    #[default]
    Selection,
    LayerMask,
    NewLayer,
    NewLayerWithMask,
    NewDocument,
    NewDocumentWithMask,
}

impl Output {
    pub const ALL: [Output; 6] = [
        Output::Selection,
        Output::LayerMask,
        Output::NewLayer,
        Output::NewLayerWithMask,
        Output::NewDocument,
        Output::NewDocumentWithMask,
    ];

    /// The names agents use.
    pub const CODES: [&'static str; 6] = [
        "selection",
        "layer_mask",
        "new_layer",
        "new_layer_with_mask",
        "new_document",
        "new_document_with_mask",
    ];

    pub fn label(self) -> &'static str {
        match self {
            Output::Selection => "Selection",
            Output::LayerMask => "Layer mask",
            Output::NewLayer => "New layer",
            Output::NewLayerWithMask => "New layer with layer mask",
            Output::NewDocument => "New document",
            Output::NewDocumentWithMask => "New document with layer mask",
        }
    }

    pub fn code(self) -> &'static str {
        Output::CODES[Output::ALL.iter().position(|o| *o == self).unwrap_or(0)]
    }

    pub fn from_code(code: &str) -> Option<Output> {
        Output::ALL.into_iter().find(|o| o.code() == code)
    }

    /// Whether this output makes new pixels (so decontaminated colours can go there).
    pub fn makes_pixels(self) -> bool {
        !matches!(self, Output::Selection | Output::LayerMask)
    }
}

/// The brush of the mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RefineBrush {
    /// No brush: the canvas only pans and zooms.
    #[default]
    Off,
    /// Paints where the edge band should be (Alt: where it should not).
    RefineEdge,
    /// Widens the edge band along the selection's edge where the brush touches it: every pixel
    /// within the brush radius of the edge, up to twice the radius from the brush centre (Alt:
    /// takes that part of the band away).
    RefineHair,
    /// Grows the selection the matte starts from by the colour region a stroke covers (Alt:
    /// shrinks it), like the Quick Selection tool.
    QuickSelect,
    /// Adds to the selection the matte starts from.
    Add,
    /// Takes away from it.
    Subtract,
}

impl RefineBrush {
    pub const ALL: [RefineBrush; 6] = [
        RefineBrush::Off,
        RefineBrush::RefineEdge,
        RefineBrush::RefineHair,
        RefineBrush::QuickSelect,
        RefineBrush::Add,
        RefineBrush::Subtract,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RefineBrush::Off => "No brush",
            RefineBrush::RefineEdge => "Refine edge",
            RefineBrush::RefineHair => "Refine hair",
            RefineBrush::QuickSelect => "Quick selection",
            RefineBrush::Add => "Add",
            RefineBrush::Subtract => "Subtract",
        }
    }

    /// Whether the brush changes the rough selection (not the band).
    fn changes_selection(self) -> bool {
        matches!(
            self,
            RefineBrush::QuickSelect | RefineBrush::Add | RefineBrush::Subtract
        )
    }
}

/// The reduced copy of the picture for the live preview.
struct Small {
    img: Arc<Vec<[u8; 4]>>,
    /// Canvas pixels per reduced pixel.
    f: usize,
    /// The selection reduced the same way (made again when a brush changes it).
    mask: TiledMask,
}

/// The result being shown.
struct Shown {
    w: usize,
    h: usize,
    /// Canvas pixels per shown pixel (1 = full size).
    f: usize,
    alpha: Arc<Vec<u8>>,
    band: Arc<Vec<bool>>,
    /// The inputs it was made from (`Session::stamp`).
    stamp: u64,
}

/// What a Select and Mask session holds.
pub struct Session {
    pub params: MatteParams,
    pub view: View,
    /// Opacity of the overlay colour (Overlay view).
    pub opacity: f32,
    pub colour: [u8; 3],
    /// Show the result only inside the edge band.
    pub show_edge: bool,
    /// Show the picture as it is (P).
    pub show_original: bool,
    pub output: Output,
    pub brush: RefineBrush,
    pub brush_size: f32,
    /// The picture the matte looks at: all layers, or only `layer`.
    pub sample_all: bool,
    /// The layer selected when the mode started (target of Layer mask, source of new layers).
    pub layer: Option<LayerId>,
    source: Arc<Vec<[u8; 4]>>,
    original: Arc<TiledMask>,
    /// The painted edge band (see `matting::select_and_mask_banded`).
    band: Arc<TiledMask>,
    small: Option<Small>,
    shown: Option<Shown>,
    full: Option<(u64, Arc<Matte>)>,
    job: Option<(u64, mpsc::Receiver<Matte>)>,
    /// Goes up whenever an input of the matte changes.
    stamp: u64,
    last_params: MatteParams,
    last_look: (View, u32, [u8; 3], bool, bool),
    /// Goes up whenever what is shown changes (part of the display copy's key).
    shown_gen: u64,
    /// The document's revision when the mode started; any change of it ends the mode.
    revision: u64,
    ants: Option<(u64, Vec<[f32; 4]>)>,
    last_dab: Option<(f32, f32)>,
    /// Distance of every pixel to the rough selection's edge (Refine Hair), made when needed.
    edge: Option<Arc<Vec<f32>>>,
    /// The Quick Selection stroke being drawn, and whether it subtracts (Alt at its start).
    quick_points: Vec<(f32, f32)>,
    quick_subtract: bool,
}

impl Session {
    fn look(&self) -> (View, u32, [u8; 3], bool, bool) {
        (
            self.view,
            (self.opacity * 1000.0) as u32,
            self.colour,
            self.show_edge,
            self.show_original,
        )
    }

    fn band_arg(&self) -> Option<Arc<TiledMask>> {
        (!self.band.is_empty()).then(|| self.band.clone())
    }

    /// The result at full size for the present settings (waits for the worker, or works it
    /// out here).
    fn full_matte(&mut self) -> Arc<Matte> {
        self.sync_params();
        if let Some((st, m)) = &self.full
            && *st == self.stamp
        {
            return m.clone();
        }
        if let Some((st, rx)) = self.job.take()
            && st == self.stamp
            && let Ok(m) = rx.recv()
        {
            let m = Arc::new(m);
            self.full = Some((st, m.clone()));
            return m;
        }
        let band = self.band_arg();
        let m = Arc::new(matting::select_and_mask_banded(
            &self.source,
            &self.original,
            &self.params,
            band.as_deref(),
        ));
        self.full = Some((self.stamp, m.clone()));
        m
    }

    /// Settings changed in the panel (or by a test) make the inputs new.
    fn sync_params(&mut self) {
        if self.params != self.last_params {
            self.last_params = self.params;
            self.stamp += 1;
        }
    }

    fn show(&mut self, m: &Matte, f: usize) {
        let (w, h) = (m.mask.width() as usize, m.mask.height() as usize);
        self.shown = Some(Shown {
            w,
            h,
            f,
            alpha: Arc::new(dense(&m.mask)),
            band: Arc::new(m.trimap.iter().map(|t| *t == TRI_UNKNOWN).collect()),
            stamp: self.stamp,
        });
        self.shown_gen += 1;
    }

    /// Brings the preview up to date. `busy`: a mouse button is held (no full-size work yet).
    fn tick(&mut self, busy: bool) -> bool {
        self.sync_params();
        let look = self.look();
        if look != self.last_look {
            self.last_look = look;
            self.shown_gen += 1;
        }
        let mut working = false;
        if let Some((st, rx)) = &self.job {
            match rx.try_recv() {
                Ok(m) => {
                    let st = *st;
                    self.job = None;
                    if st == self.stamp {
                        let m = Arc::new(m);
                        self.show(&m, 1);
                        self.full = Some((st, m));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => working = true,
                Err(mpsc::TryRecvError::Disconnected) => self.job = None,
            }
        }
        if self.shown.as_ref().map(|s| s.stamp) != Some(self.stamp) {
            if let Some((st, m)) = self.full.clone()
                && st == self.stamp
            {
                self.show(&m, 1);
            } else if let Some(small) = &self.small {
                let f = small.f;
                let band = self.band_arg().map(|b| matting::reduce_mask(&b, f));
                let p = self.params.scaled(1.0 / f as f32);
                let m = matting::select_and_mask_banded(&small.img, &small.mask, &p, band.as_ref());
                self.show(&m, f);
            } else {
                let m = self.full_matte();
                self.show(&m, 1);
            }
        }
        let full_ready = self.full.as_ref().is_some_and(|(st, _)| *st == self.stamp);
        let job_ready = self.job.as_ref().is_some_and(|(st, _)| *st == self.stamp);
        if self.small.is_some() && !busy && !full_ready && !job_ready {
            let (tx, rx) = mpsc::channel();
            let (source, original, band, params) = (
                self.source.clone(),
                self.original.clone(),
                self.band_arg(),
                self.params,
            );
            let spawned = std::thread::Builder::new()
                .name("select-and-mask".into())
                .spawn(move || {
                    let m = matting::select_and_mask_banded(
                        &source,
                        &original,
                        &params,
                        band.as_deref(),
                    );
                    let _ = tx.send(m);
                });
            if spawned.is_ok() {
                self.job = Some((self.stamp, rx));
                working = true;
            }
        }
        working
    }

    /// Paints one dab of the brush at canvas point (x, y).
    fn dab(&mut self, x: f32, y: f32, alt: bool) {
        let r = (self.brush_size / 2.0).max(0.5);
        if self.brush == RefineBrush::RefineHair && self.edge.is_none() {
            self.edge = Some(Arc::new(matting::edge_distance(&self.original)));
        }
        let edge = self.edge.clone();
        let (target, value, reach) = match self.brush {
            RefineBrush::Off | RefineBrush::QuickSelect => return,
            RefineBrush::RefineEdge => (&mut self.band, if alt { 1 } else { 255 }, r),
            RefineBrush::RefineHair => (&mut self.band, if alt { 1 } else { 255 }, 2.0 * r),
            RefineBrush::Add => (&mut self.original, 255, r),
            RefineBrush::Subtract => (&mut self.original, 0, r),
        };
        let hair = self.brush == RefineBrush::RefineHair;
        let m = Arc::make_mut(target);
        let mw = m.width() as usize;
        let (w, h) = (m.width() as f32, m.height() as f32);
        let (x0, x1) = ((x - reach).floor().max(0.0), (x + reach).ceil().min(w));
        let (y0, y1) = ((y - reach).floor().max(0.0), (y + reach).ceil().min(h));
        let mut yy = y0;
        while yy < y1 {
            let mut xx = x0;
            while xx < x1 {
                let (dx, dy) = (xx + 0.5 - x, yy + 0.5 - y);
                let near_edge = !hair
                    || edge
                        .as_ref()
                        .and_then(|e| e.get(yy as usize * mw + xx as usize))
                        .is_some_and(|d| *d <= r);
                if dx * dx + dy * dy <= reach * reach && near_edge {
                    m.set(xx as u32, yy as u32, value);
                }
                xx += 1.0;
            }
            yy += 1.0;
        }
    }

    /// Runs the finished Quick Selection stroke on the picture and adds its region to (or takes
    /// it from) the rough selection. Returns whether anything changed.
    fn quick_stroke(&mut self) -> bool {
        let points = std::mem::take(&mut self.quick_points);
        if points.is_empty() {
            return false;
        }
        let (w, h) = (
            self.original.width() as usize,
            self.original.height() as usize,
        );
        let stroke = Stroke {
            points,
            radius: (self.brush_size / 2.0).max(0.5),
            foreground: true,
        };
        // The background is sampled outside the selection when adding, inside when subtracting.
        let region = Some((&*self.original, self.quick_subtract));
        let Some(found) = quickselect::quick_select(
            &self.source,
            w,
            h,
            &[stroke],
            region,
            &QuickParams::default(),
        ) else {
            return false;
        };
        let op = if self.quick_subtract {
            SelectOp::Subtract
        } else {
            SelectOp::Add
        };
        Arc::make_mut(&mut self.original).combine(&found, op);
        true
    }

    /// Ends a brush stroke: the result is worked out again.
    fn end_stroke(&mut self) {
        self.last_dab = None;
        if self.brush == RefineBrush::QuickSelect {
            self.quick_stroke();
        }
        if self.brush.changes_selection() {
            self.edge = None;
            if let Some(small) = &mut self.small {
                small.mask = matting::reduce_mask(&self.original, small.f);
            }
        }
        self.full = None;
        self.job = None;
        self.stamp += 1;
    }

    /// Paints dabs from the last point to (x, y).
    fn stroke_to(&mut self, x: f32, y: f32, alt: bool) {
        if self.brush == RefineBrush::QuickSelect {
            if self.quick_points.is_empty() {
                self.quick_subtract = alt;
            }
            if self.quick_points.last() != Some(&(x, y)) {
                self.quick_points.push((x, y));
            }
            self.last_dab = Some((x, y));
            return;
        }
        let step = (self.brush_size / 4.0).max(1.0);
        match self.last_dab {
            None => self.dab(x, y, alt),
            Some((lx, ly)) => {
                let d = ((x - lx).powi(2) + (y - ly).powi(2)).sqrt();
                let n = (d / step).ceil().max(1.0) as usize;
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    self.dab(lx + (x - lx) * t, ly + (y - ly) * t, alt);
                }
            }
        }
        self.last_dab = Some((x, y));
    }
}

/// The mask's values as one byte per pixel, row by row.
fn dense(m: &TiledMask) -> Vec<u8> {
    let (w, h) = (m.width(), m.height());
    let mut out = vec![0u8; (w * h) as usize];
    let ts = nvp_core::pixels::TILE_SIZE;
    for (key, data) in m.tiles() {
        for (k, v) in data.iter().enumerate() {
            let (x, y) = (key.0 * ts + k as u32 % ts, key.1 * ts + k as u32 / ts);
            if x < w && y < h {
                out[(y * w + x) as usize] = *v;
            }
        }
    }
    out
}

/// Linear premultiplied pixels as sRGB-encoded straight RGBA8.
pub(crate) fn encode(pixels: &[[f32; 4]]) -> Vec<[u8; 4]> {
    pixels
        .iter()
        .map(|p| {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.0 {
                return [0; 4];
            }
            let c =
                |v: f32| (nvp_color::linear_to_srgb((v / a).clamp(0.0, 1.0)) * 255.0).round() as u8;
            [c(p[0]), c(p[1]), c(p[2]), (a * 255.0).round() as u8]
        })
        .collect()
}

fn maskable(kind: LayerKind) -> bool {
    matches!(
        kind,
        LayerKind::Pixel
            | LayerKind::Embedded
            | LayerKind::Group
            | LayerKind::Adjustment
            | LayerKind::LiveFilter
            | LayerKind::Fill
    )
}

// ------------------------------------------------------------------------- Ui methods

impl Ui {
    pub fn in_select_and_mask(&self) -> bool {
        self.sel_mask.is_some()
    }

    /// Part of the display copy's key: changes whenever the preview shows something else.
    pub fn sel_mask_gen(&self) -> u64 {
        self.sel_mask.as_ref().map_or(0, |s| s.shown_gen)
    }

    /// Whether the preview adds a layer to the display copy.
    pub fn sel_mask_shows(&self) -> bool {
        self.sel_mask
            .as_ref()
            .is_some_and(|s| s.shown.is_some() && !s.show_original && s.view != View::Ants)
    }

    /// The picture the matte looks at: the whole picture or one layer, as RGBA8.
    fn sel_mask_source(&self, layer: Option<LayerId>, sample_all: bool) -> Vec<[u8; 4]> {
        let which = if sample_all { None } else { layer };
        encode(&self.picture_pixels(which))
    }

    /// Starts Select and Mask on the present selection.
    pub fn begin_select_and_mask(&mut self) -> Result<(), String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        self.settle();
        let original = self
            .doc
            .selection()
            .cloned()
            .filter(|s| !s.is_empty())
            .ok_or("Make a selection first: Select and Mask refines its edge")?;
        let layer = self.selected.filter(|id| self.doc.layer(*id).is_some());
        let sample_all = true;
        let source = Arc::new(self.sel_mask_source(layer, sample_all));
        let (w, h) = (original.width() as usize, original.height() as usize);
        let f = matting::reduce_factor(w, h, PREVIEW_SIDE);
        let small = (f > 1).then(|| {
            let (img, mask, _, _, _) = matting::reduce(&source, &original, PREVIEW_SIDE);
            Small {
                img: Arc::new(img),
                f,
                mask,
            }
        });
        let params = MatteParams::default();
        let mut s = Session {
            params,
            view: View::Overlay,
            opacity: 0.5,
            colour: [255, 0, 0],
            show_edge: false,
            show_original: false,
            output: Output::Selection,
            brush: RefineBrush::Off,
            brush_size: 40.0,
            sample_all,
            layer,
            source,
            band: Arc::new(TiledMask::new(w as u32, h as u32)),
            original: Arc::new(original),
            small,
            shown: None,
            full: None,
            job: None,
            stamp: 1,
            last_params: params,
            last_look: (View::Overlay, 0, [0; 3], false, false),
            shown_gen: 1,
            revision: self.doc.revision(),
            ants: None,
            last_dab: None,
            edge: None,
            quick_points: Vec::new(),
            quick_subtract: false,
        };
        s.tick(false);
        self.sel_mask = Some(s);
        Ok(())
    }

    /// Changes which picture the matte looks at.
    pub fn sel_mask_sample_all(&mut self, all: bool) {
        let Some(mut s) = self.sel_mask.take() else {
            return;
        };
        if s.sample_all != all {
            s.sample_all = all;
            s.source = Arc::new(self.sel_mask_source(s.layer, all));
            if s.small.is_some() {
                let (img, _, _, _, _) = matting::reduce(&s.source, &s.original, PREVIEW_SIDE);
                if let Some(small) = &mut s.small {
                    small.img = Arc::new(img);
                }
            }
            s.full = None;
            s.job = None;
            s.stamp += 1;
        }
        self.sel_mask = Some(s);
    }

    /// Brings the preview up to date; returns whether full-size work is still going on. Ends
    /// the mode (with a message) when the document changed under it.
    pub fn sel_mask_tick(&mut self, busy: bool) -> bool {
        let Some(mut s) = self.sel_mask.take() else {
            return false;
        };
        if self.doc.revision() != s.revision || !self.has_document {
            self.message = Some("Select and Mask ended: the document changed".into());
            return false;
        }
        let working = s.tick(busy);
        self.sel_mask = Some(s);
        working
    }

    /// Leaves the mode without changing anything.
    pub fn cancel_select_and_mask(&mut self) {
        self.sel_mask = None;
    }

    /// Puts the result where the session's output says, as one undo step, and leaves the mode.
    /// On a failure the mode stays on.
    pub fn apply_select_and_mask(&mut self) -> Result<Option<LayerId>, String> {
        let mut s = self.sel_mask.take().ok_or("Select and Mask is not on")?;
        if self.doc.revision() != s.revision {
            return Err("Select and Mask ended: the document changed".into());
        }
        let matte = s.full_matte();
        match self.select_and_mask_output(&matte, s.output, s.layer, s.sample_all) {
            Ok(made) => Ok(made),
            Err(e) => {
                self.sel_mask = Some(s);
                Err(e)
            }
        }
    }

    /// Select and Mask in one call (for agents): refines the selection with `p` against the
    /// picture (all layers, or `layer` alone) and sends the result to `output`.
    pub fn select_and_mask(
        &mut self,
        p: &MatteParams,
        output: Output,
        layer: Option<LayerId>,
        sample_all: bool,
    ) -> Result<Option<LayerId>, String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        self.settle();
        let mask = self
            .doc
            .selection()
            .cloned()
            .filter(|s| !s.is_empty())
            .ok_or("Make a selection first: Select and Mask refines its edge")?;
        let source = self.sel_mask_source(layer, sample_all);
        let matte = matting::select_and_mask(&source, &mask, p);
        self.select_and_mask_output(&matte, output, layer, sample_all)
    }

    /// The pixels of the picture (or of one layer) as linear straight RGBA, with the matte's
    /// decontaminated colours put in and, unless `keep_alpha`, the matte multiplied into alpha.
    fn cut_out(
        &self,
        matte: &Matte,
        layer: Option<LayerId>,
        sample_all: bool,
        keep_alpha: bool,
    ) -> Vec<f32> {
        let px = self.picture_pixels(if sample_all { None } else { layer });
        let (w, _) = self.doc.canvas_size();
        let w = w as usize;
        let mut out: Vec<f32> = Vec::with_capacity(px.len() * 4);
        for p in &px {
            let a = p[3];
            if a > 0.0 {
                out.extend_from_slice(&[p[0] / a, p[1] / a, p[2] / a, a]);
            } else {
                out.extend_from_slice(&[0.0; 4]);
            }
        }
        if let Some((x0, y0, cw, ch, colours)) = &matte.colours {
            for y in 0..*ch {
                for x in 0..*cw {
                    let (cx, cy) = (x0 + x, y0 + y);
                    if matte.mask.get(cx as u32, cy as u32) == 255 {
                        continue;
                    }
                    let i = (cy * w + cx) * 4;
                    let c = colours[y * cw + x];
                    for k in 0..3 {
                        out[i + k] = nvp_color::srgb_to_linear(f32::from(c[k]) / 255.0);
                    }
                }
            }
        }
        if !keep_alpha {
            for (i, a) in out.iter_mut().skip(3).step_by(4).enumerate() {
                let m = matte.mask.get((i % w) as u32, (i / w) as u32);
                *a *= f32::from(m) / 255.0;
            }
        }
        out
    }

    /// Sends a finished matte to an output (one undo step in this document, or a new tab).
    pub fn select_and_mask_output(
        &mut self,
        matte: &Matte,
        output: Output,
        layer: Option<LayerId>,
        sample_all: bool,
    ) -> Result<Option<LayerId>, String> {
        const LABEL: &str = "Select and Mask";
        let mask = (!matte.mask.is_empty()).then(|| matte.mask.clone());
        match output {
            Output::Selection => {
                self.exec(SetSelection::new(LABEL, mask));
                Ok(None)
            }
            Output::LayerMask => {
                let id = layer
                    .filter(|id| self.doc.layer(*id).is_some_and(|l| maskable(l.kind)))
                    .ok_or("Select a layer that can have a mask for the Layer mask output")?;
                let new = match &mask {
                    Some(m) => LayerMask::from_selection(m),
                    None => {
                        let (w, h) = self.doc.canvas_size();
                        LayerMask::hide_all(w, h)
                    }
                };
                self.exec_box(Box::new(Batch::new(
                    LABEL,
                    vec![
                        Box::new(SetMask::new(LABEL, id, Some(new))),
                        Box::new(SetSelection::new(LABEL, None)),
                    ],
                )));
                self.edit_mask = true;
                Ok(Some(id))
            }
            Output::NewLayer | Output::NewLayerWithMask => {
                let with_mask = output == Output::NewLayerWithMask;
                let data = self.cut_out(matte, layer, sample_all, with_mask);
                let (w, h) = self.doc.canvas_size();
                let base = layer.and_then(|id| self.doc.layer(id).cloned());
                let parent = base.as_ref().and_then(|l| l.parent);
                let name = match &base {
                    Some(l) if !sample_all => format!("{} (cut out)", l.name),
                    _ => "Cut out".to_string(),
                };
                let before = self.doc.walk();
                let mut done: Vec<Box<dyn Command>> = Vec::new();
                let mut place: Box<dyn Command> =
                    Box::new(PlaceImage::new32(name, parent, (w, h), data));
                place
                    .apply(&mut self.doc)
                    .map_err(|e| format!("Cannot make the layer: {e}"))?;
                done.push(place);
                let new = self
                    .doc
                    .walk()
                    .into_iter()
                    .find(|i| !before.contains(i))
                    .ok_or("Cannot make the layer")?;
                // Right above the layer it came from.
                if let Some(b) = &base {
                    let siblings = match parent {
                        Some(p) => self.doc.layer(p).map(|l| l.children.clone()),
                        None => Some(self.doc.roots().to_vec()),
                    }
                    .unwrap_or_default();
                    if let Some(pos) = siblings.iter().position(|i| *i == b.id) {
                        let mut mv: Box<dyn Command> =
                            Box::new(MoveLayer::new(new, parent, pos + 1));
                        if mv.apply(&mut self.doc).is_ok() {
                            done.push(mv);
                        }
                    }
                }
                let mut rest: Vec<Box<dyn Command>> = Vec::new();
                if with_mask {
                    let m = match &mask {
                        Some(m) => LayerMask::from_selection(m),
                        None => LayerMask::hide_all(w, h),
                    };
                    rest.push(Box::new(SetMask::new(LABEL, new, Some(m))));
                }
                rest.push(Box::new(SetSelection::new(LABEL, None)));
                for mut c in rest {
                    if let Err(e) = c.apply(&mut self.doc) {
                        for mut d in done.into_iter().rev() {
                            let _ = d.revert(&mut self.doc);
                        }
                        return Err(format!("Cannot finish Select and Mask: {e}"));
                    }
                    done.push(c);
                }
                self.history.record(Box::new(Batch::applied(LABEL, done)));
                self.select_only(new);
                Ok(Some(new))
            }
            Output::NewDocument | Output::NewDocumentWithMask => {
                let with_mask = output == Output::NewDocumentWithMask;
                let data = self.cut_out(matte, layer, sample_all, with_mask);
                let (w, h) = self.doc.canvas_size();
                let mut d = Document::new(w, h, self.doc.dpi);
                d.set_depth(self.doc.depth());
                let mut place = PlaceImage::new32("Cut out", None, (w, h), data);
                place
                    .apply(&mut d)
                    .map_err(|e| format!("Cannot make the document: {e}"))?;
                let id = place.id().ok_or("Cannot make the document")?;
                if with_mask {
                    let m = match &mask {
                        Some(m) => LayerMask::from_selection(m),
                        None => LayerMask::hide_all(w, h),
                    };
                    d.set_mask(id, Some(m))
                        .map_err(|e| format!("Cannot make the document: {e}"))?;
                }
                self.replace_document(d, None);
                self.select_only(id);
                Ok(Some(id))
            }
        }
    }

    /// Adds the preview layer to the display copy (`viewaids::display_document`).
    pub(crate) fn sel_mask_overlay(&self, d: &mut Document) {
        let Some(s) = &self.sel_mask else {
            return;
        };
        let Some(sh) = &s.shown else {
            return;
        };
        if s.show_original || s.view == View::Ants {
            return;
        }
        let n = sh.w * sh.h;
        let mut px = vec![0u8; n * 4];
        let cover = (s.opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
        for i in 0..n {
            let a = if s.show_edge && !sh.band[i] {
                0
            } else {
                sh.alpha[i]
            };
            let not = 255 - a;
            let rgba = match s.view {
                View::Overlay => [
                    s.colour[0],
                    s.colour[1],
                    s.colour[2],
                    ((u32::from(not) * cover + 127) / 255) as u8,
                ],
                View::OnBlack => [0, 0, 0, not],
                View::OnWhite => [255, 255, 255, not],
                View::OnTransparent => [0, 0, 0, not],
                View::Mask => [a, a, a, 255],
                View::Ants => [0; 4],
            };
            px[i * 4..i * 4 + 4].copy_from_slice(&rgba);
        }
        let mut img = TiledImage::new(sh.w as u32, sh.h as u32);
        img.blit_rgba8(0, 0, sh.w as u32, sh.h as u32, &px);
        let Ok(id) = d.add_layer(None, "Select and Mask preview", LayerKind::Pixel) else {
            return;
        };
        let _ = d.replace_pixels(id, img);
        if let Some(l) = d.layer_mut(id) {
            let f = sh.f as f32;
            l.transform = Transform::scale_about(f, f, (0.0, 0.0));
            if s.view == View::OnTransparent {
                l.blend = BlendMode::Erase;
            }
        }
    }
}

// ------------------------------------------------------------------------- canvas and keys

/// Enter applies, Esc leaves the mode, P shows the picture as it is.
pub fn keys(ctx: &egui::Context, app: &mut Ui) {
    if app.sel_mask.is_none() || ctx.text_edit_focused() {
        return;
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
        if let Err(e) = app.apply_select_and_mask() {
            app.message = Some(e);
        }
    } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        app.cancel_select_and_mask();
    } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::P))
        && let Some(s) = &mut app.sel_mask
    {
        s.show_original = !s.show_original;
    }
}

/// Takes the canvas pointer while the mode is on (the refine brushes paint; nothing else may
/// change the document). Returns whether it did.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    let Some(s) = &mut app.sel_mask else {
        return false;
    };
    if s.brush == RefineBrush::Off {
        return true;
    }
    let alt = ui.input(|i| i.modifiers.alt);
    let down = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    if down {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let (x, y) = xf.to_doc(pos);
            s.stroke_to(x, y, alt);
        }
    } else if s.last_dab.is_some() {
        s.end_stroke();
    }
    true
}

/// Draws the marching ants of the result (Ants view) and the brush outline. Returns whether the
/// mode is on (then the selection's own ants are not drawn).
pub fn draw(painter: &egui::Painter, app: &mut Ui, xf: Xf) -> bool {
    let Some(s) = &mut app.sel_mask else {
        return false;
    };
    if s.view == View::Ants
        && !s.show_original
        && let Some(sh) = &s.shown
    {
        if s.ants.as_ref().map(|a| a.0) != Some(s.shown_gen) {
            let alpha = sh.alpha.clone();
            let m = nvp_raster::selecttools::mask_from_fn(sh.w as u32, sh.h as u32, |i| alpha[i]);
            let f = sh.f as f32;
            let segs = nvp_raster::outline(&m)
                .into_iter()
                .map(|q| [q[0] * f, q[1] * f, q[2] * f, q[3] * f])
                .collect();
            s.ants = Some((s.shown_gen, segs));
        }
        if let Some((_, segs)) = &s.ants {
            let white = egui::Stroke::new(1.0, Color32::WHITE);
            let dark = egui::Stroke::new(1.0, Color32::BLACK);
            let many = segs.len() > 20_000;
            for q in segs {
                let (a, b) = (xf.to_screen(q[0], q[1]), xf.to_screen(q[2], q[3]));
                painter.line_segment([a, b], white);
                if !many {
                    painter.extend(egui::Shape::dashed_line(&[a, b], dark, 4.0, 4.0));
                }
            }
        }
    }
    if s.brush != RefineBrush::Off
        && let Some(pos) = painter.ctx().input(|i| i.pointer.hover_pos())
        && painter.clip_rect().contains(pos)
    {
        let r = s.brush_size / 2.0 * xf.zoom;
        painter.circle_stroke(pos, r, egui::Stroke::new(1.5, Color32::WHITE));
        painter.circle_stroke(pos, r + 1.0, egui::Stroke::new(1.0, Color32::BLACK));
        if s.brush == RefineBrush::RefineHair {
            // How far along the edge one dab reaches.
            painter.circle_stroke(
                pos,
                2.0 * r,
                egui::Stroke::new(1.0, Color32::from_gray(200)),
            );
        }
        if s.brush == RefineBrush::QuickSelect && !s.quick_points.is_empty() {
            let pts: Vec<egui::Pos2> = s
                .quick_points
                .iter()
                .map(|(x, y)| xf.to_screen(*x, *y))
                .collect();
            let colour = if s.quick_subtract {
                Color32::from_rgb(230, 80, 80)
            } else {
                Color32::from_rgb(80, 200, 120)
            };
            painter.add(egui::Shape::line(
                pts,
                egui::Stroke::new(r.max(1.0) * 2.0, colour.gamma_multiply(0.35)),
            ));
        }
    }
    true
}

// ------------------------------------------------------------------------- the panel

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if app.sel_mask.is_none() {
        return;
    }
    let busy = ctx.input(|i| i.pointer.any_down());
    let working = app.sel_mask_tick(busy);
    if working {
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
    }
    let Some(mut s) = app.sel_mask.take() else {
        return;
    };
    let mut apply = false;
    let mut cancel = false;
    let mut sample_all = s.sample_all;
    let has_layer = s.layer.is_some();
    crate::dialogshell::window_beside(ctx, "Select and Mask", "Select and Mask")
        .default_width(320.0)
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 72.0))
        .show(ctx, |ui| {
            cancel |= crate::dialogshell::title_row(ui, "Select and Mask", None, true);
            egui::ScrollArea::vertical()
                .max_height(
                    (ctx.content_rect().height() - 100.0 - crate::dialogshell::CHROME).max(120.0),
                )
                .show(ui, |ui| {
                    panel(ui, &mut s, &mut sample_all, has_layer, working);
                });
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    apply = ui
                        .add(crate::dialogshell::primary_button("OK"))
                        .on_hover_text("Enter")
                        .clicked();
                    cancel |= ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .on_hover_text("Esc")
                        .clicked();
                },
            );
        });
    app.sel_mask = Some(s);
    if sample_all != app.sel_mask.as_ref().is_some_and(|s| s.sample_all) {
        app.sel_mask_sample_all(sample_all);
    }
    if cancel {
        app.cancel_select_and_mask();
    } else if apply && let Err(e) = app.apply_select_and_mask() {
        app.message = Some(e);
    }
}

fn panel(
    ui: &mut egui::Ui,
    s: &mut Session,
    sample_all: &mut bool,
    has_layer: bool,
    working: bool,
) {
    ui.strong("View");
    ui.horizontal(|ui| {
        ui.label("Mode");
        egui::ComboBox::from_id_salt("selmask_view")
            .selected_text(s.view.label())
            .show_ui(ui, |ui| {
                for v in View::ALL {
                    ui.selectable_value(&mut s.view, v, v.label());
                }
            })
            .response
            .named("View mode");
    });
    if s.view == View::Overlay {
        ui.horizontal(|ui| {
            ui.label("Colour");
            crate::colorui::colour_popup_rgb(ui, "Overlay colour", &mut s.colour);
        });
        ui.add(crate::slider::Slider::new(&mut s.opacity, 0.0..=1.0).text("Opacity"))
            .named("Overlay opacity");
    }
    ui.checkbox(&mut s.show_edge, "Show edge")
        .on_hover_text("Show the result only inside the edge band")
        .named("Show edge");
    ui.checkbox(&mut s.show_original, "Show original (P)")
        .named("Show original");
    ui.add_enabled(
        has_layer,
        egui::Checkbox::new(sample_all, "Sample all layers"),
    )
    .on_hover_text("Off: look at the selected layer alone")
    .named("Sample all layers");

    ui.separator();
    ui.strong("Edge detection");
    ui.add(
        crate::slider::Slider::new(&mut s.params.radius, 0.0..=matting::MAX_RADIUS)
            .text("Radius")
            .suffix(" px"),
    )
    .named("Edge radius");
    ui.checkbox(&mut s.params.smart, "Smart radius")
        .on_hover_text("Narrow band on hard edges, wide band on soft ones and fine detail")
        .named("Smart radius");
    ui.horizontal(|ui| {
        ui.label("Quality");
        egui::ComboBox::from_id_salt("selmask_quality")
            .selected_text(s.params.quality.label())
            .show_ui(ui, |ui| {
                for q in MatteQuality::ALL {
                    ui.selectable_value(&mut s.params.quality, q, q.label());
                }
            })
            .response
            .on_hover_text(
                "High quality solves the closed-form matte over the band: finer hair and fur, \
                 slower (seconds on big bands)",
            )
            .named("Matte quality");
    });

    ui.separator();
    ui.strong("Brush");
    ui.horizontal_wrapped(|ui| {
        for b in RefineBrush::ALL {
            ui.selectable_value(&mut s.brush, b, b.label());
        }
    });
    if s.brush != RefineBrush::Off {
        ui.add(
            crate::slider::Slider::new(&mut s.brush_size, 2.0..=MAX_BRUSH)
                .logarithmic(true)
                .text("Size")
                .suffix(" px"),
        )
        .named("Brush size");
        match s.brush {
            RefineBrush::RefineEdge => {
                ui.weak("Paint over hair and fur; Alt paints the band away.");
            }
            RefineBrush::RefineHair => {
                ui.weak(
                    "Touch the edge: the band widens along it by the brush radius on both \
                     sides. Alt takes it away. Works best with High quality.",
                );
            }
            RefineBrush::QuickSelect => {
                ui.weak("Drag over a region to add it; Alt+drag takes it away.");
            }
            _ => {}
        }
    }

    ui.separator();
    ui.strong("Global refinements");
    let r: &mut RefineParams = &mut s.params.refine;
    ui.add(crate::slider::Slider::new(&mut r.smooth, 0..=100).text("Smooth"))
        .named("Smooth");
    ui.add(
        crate::slider::Slider::new(&mut r.feather, 0..=250)
            .text("Feather")
            .suffix(" px"),
    )
    .named("Feather");
    ui.add(crate::slider::Slider::new(&mut r.contrast, 0.0..=1.0).text("Contrast"))
        .named("Contrast");
    ui.add(
        crate::slider::Slider::new(&mut r.shift, -100..=100)
            .text("Shift edge")
            .suffix(" px"),
    )
    .named("Shift edge");

    ui.separator();
    ui.strong("Output");
    let pixels = s.output.makes_pixels();
    ui.add_enabled(
        pixels,
        egui::Checkbox::new(&mut s.params.decontaminate, "Decontaminate colours"),
    )
    .on_hover_text(
        "Takes the background's colour out of the edge (only for new layers and documents)",
    )
    .named("Decontaminate colours");
    if s.params.decontaminate && pixels {
        ui.add(crate::slider::Slider::new(&mut s.params.amount, 0.0..=1.0).text("Amount"))
            .named("Decontaminate amount");
    }
    ui.horizontal(|ui| {
        ui.label("Output to");
        egui::ComboBox::from_id_salt("selmask_output")
            .selected_text(s.output.label())
            .show_ui(ui, |ui| {
                for o in Output::ALL {
                    if o == Output::LayerMask && !has_layer {
                        continue;
                    }
                    ui.selectable_value(&mut s.output, o, o.label());
                }
            })
            .response
            .named("Output to");
    });
    if !pixels {
        // Decontaminated colours only exist on new pixels; a stale tick would slow the preview.
        s.params.decontaminate = false;
    }
    match &s.shown {
        Some(sh) if sh.f > 1 && working => {
            ui.weak(format!(
                "Preview at 1/{} size; working out full size...",
                sh.f
            ));
        }
        Some(sh) if sh.f > 1 => {
            ui.weak(format!("Preview at 1/{} size", sh.f));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo document with a rectangle selected over the left half of its canvas.
    fn ui_with_selection() -> Ui {
        let mut ui = Ui::demo();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "test",
            Some(TiledMask::rect(w, h, w / 4, h / 4, w / 2, h * 3 / 4)),
        ));
        ui
    }

    fn sel_bounds(ui: &Ui) -> Option<(u32, u32, u32, u32)> {
        ui.doc.selection().and_then(|s| s.bounds())
    }

    #[test]
    fn the_mode_needs_a_selection_and_changes_nothing_until_applied() {
        let mut ui = Ui::demo();
        ui.exec(SetSelection::new("none", None));
        assert!(ui.begin_select_and_mask().is_err());
        let mut ui = ui_with_selection();
        let rev = ui.doc.revision();
        let steps = ui.history.len();
        ui.begin_select_and_mask().unwrap();
        assert!(ui.in_select_and_mask());
        assert!(ui.sel_mask_shows());
        // The display copy has one more layer; the document itself is untouched.
        let shown = ui.display_document().expect("a display copy");
        assert_eq!(shown.walk().len(), ui.doc.walk().len() + 1);
        assert_eq!(ui.doc.revision(), rev);
        ui.cancel_select_and_mask();
        assert!(!ui.in_select_and_mask());
        assert!(ui.display_document().is_none());
        assert_eq!(ui.history.len(), steps);
    }

    #[test]
    fn every_view_builds_a_preview_layer_and_settings_change_the_key() {
        let mut ui = ui_with_selection();
        ui.begin_select_and_mask().unwrap();
        let mut keys = Vec::new();
        for v in View::ALL {
            ui.sel_mask.as_mut().unwrap().view = v;
            ui.sel_mask_tick(false);
            keys.push(ui.sel_mask_gen());
            let d = ui.display_document();
            if v == View::Ants {
                assert!(d.is_none(), "ants are drawn, not composed");
            } else {
                let d = d.expect("a display copy");
                let top = *d.roots().last().unwrap();
                let l = d.layer(top).unwrap();
                assert_eq!(l.name, "Select and Mask preview");
                assert_eq!(l.blend == BlendMode::Erase, v == View::OnTransparent);
            }
        }
        keys.dedup();
        assert_eq!(keys.len(), View::ALL.len(), "every view is a new key");
        // A slider change makes a new preview.
        let before = ui.sel_mask_gen();
        ui.sel_mask.as_mut().unwrap().params.refine.shift = 4;
        ui.sel_mask_tick(false);
        assert!(ui.sel_mask_gen() > before);
        // P shows the original: no overlay.
        ui.sel_mask.as_mut().unwrap().show_original = true;
        ui.sel_mask_tick(false);
        assert!(!ui.sel_mask_shows());
    }

    #[test]
    fn applying_to_the_selection_is_one_undo_step() {
        let mut ui = ui_with_selection();
        let before = sel_bounds(&ui).unwrap();
        let steps = ui.history.len();
        ui.begin_select_and_mask().unwrap();
        ui.sel_mask.as_mut().unwrap().params.refine.shift = 6;
        ui.apply_select_and_mask().unwrap();
        assert!(!ui.in_select_and_mask());
        assert_eq!(ui.history.len(), steps + 1);
        let after = sel_bounds(&ui).unwrap();
        assert_eq!(after.0 + 6, before.0);
        assert_eq!(after.2, before.2 + 6);
        ui.undo();
        assert_eq!(sel_bounds(&ui), Some(before));
    }

    #[test]
    fn a_document_change_ends_the_mode() {
        let mut ui = ui_with_selection();
        ui.begin_select_and_mask().unwrap();
        ui.exec(SetSelection::new("other", None));
        assert!(!ui.sel_mask_tick(false));
        assert!(!ui.in_select_and_mask());
        assert!(ui.message.is_some());
    }

    #[test]
    fn layer_outputs_and_undo() {
        let mut ui = ui_with_selection();
        let target = ui.selected.unwrap();
        let layers = ui.doc.walk().len();
        let steps = ui.history.len();
        let p = MatteParams {
            radius: 3.0,
            decontaminate: true,
            ..MatteParams::default()
        };
        // Layer mask.
        let got = ui
            .select_and_mask(&p, Output::LayerMask, Some(target), true)
            .unwrap();
        assert_eq!(got, Some(target));
        assert!(ui.doc.mask(target).is_some());
        assert!(
            ui.doc.selection().is_none(),
            "the selection became the mask"
        );
        assert_eq!(ui.history.len(), steps + 1);
        ui.undo();
        assert!(ui.doc.selection().is_some());
        // New layer with mask, right above the source layer.
        let new = ui
            .select_and_mask(&p, Output::NewLayerWithMask, Some(target), true)
            .unwrap()
            .unwrap();
        assert_eq!(ui.doc.walk().len(), layers + 1);
        assert!(ui.doc.mask(new).is_some());
        assert_eq!(ui.selected, Some(new));
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
        // New layer: what is outside the selection is transparent.
        let new = ui
            .select_and_mask(&p, Output::NewLayer, Some(target), true)
            .unwrap()
            .unwrap();
        let (w, h) = ui.doc.canvas_size();
        let img = ui.doc.pixels(new).unwrap();
        assert_eq!(img.pixel(w - 2, h - 2)[3], 0);
        assert!(img.pixel(w * 3 / 8, h / 2)[3] > 0);
        assert!(ui.doc.mask(new).is_none());
    }

    #[test]
    fn a_new_document_holds_the_cut_out() {
        let mut ui = ui_with_selection();
        let tabs = ui.docs.len();
        ui.begin_select_and_mask().unwrap();
        ui.sel_mask.as_mut().unwrap().output = Output::NewDocumentWithMask;
        let id = ui.apply_select_and_mask().unwrap().unwrap();
        assert_eq!(ui.docs.len(), tabs + 1);
        assert!(ui.doc.mask(id).is_some());
        assert_eq!(ui.doc.walk().len(), 1);
    }

    #[test]
    fn the_layer_mask_output_needs_a_layer_and_keeps_the_mode_on_failure() {
        let mut ui = ui_with_selection();
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.layer = None;
        s.output = Output::LayerMask;
        assert!(ui.apply_select_and_mask().is_err());
        assert!(ui.in_select_and_mask(), "a failure leaves the mode on");
    }

    #[test]
    fn the_refine_edge_brush_and_the_add_brush_change_the_result() {
        let mut ui = ui_with_selection();
        let (w, h) = ui.doc.canvas_size();
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.brush = RefineBrush::Add;
        s.brush_size = 20.0;
        let (x, y) = ((w * 7 / 8) as f32, (h / 2) as f32);
        s.stroke_to(x, y, false);
        s.stroke_to(x, y + 10.0, false);
        s.end_stroke();
        ui.apply_select_and_mask().unwrap();
        assert_eq!(ui.doc.selection().unwrap().get(x as u32, y as u32 + 5), 255);
        // A painted band is unknown in the trimap.
        let mut ui = ui_with_selection();
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.brush = RefineBrush::RefineEdge;
        s.brush_size = 16.0;
        s.stroke_to((w / 2) as f32, (h / 2) as f32, false);
        s.end_stroke();
        let m = s.full_matte();
        let i = (h / 2) as usize * w as usize + (w / 2) as usize;
        assert_eq!(m.trimap[i], TRI_UNKNOWN);
    }

    /// A 200 x 120 document: a red left half (with a darker red square in it) on a blue right
    /// half, and a small selection inside the red part.
    fn two_halves() -> Ui {
        let mut ui = Ui::demo();
        let mut d = Document::new(200, 120, 72.0);
        let id = d.add_layer(None, "Paper", LayerKind::Pixel).unwrap();
        let px = d.pixels_mut(id).unwrap();
        px.fill_rect(0, 0, 100, 120, [210, 40, 30, 255]);
        px.fill_rect(100, 0, 100, 120, [30, 60, 200, 255]);
        ui.replace_document(d, None);
        ui.selected = Some(id);
        ui.exec(SetSelection::new(
            "test",
            Some(TiledMask::rect(200, 120, 10, 10, 20, 20)),
        ));
        ui
    }

    #[test]
    fn the_quick_selection_brush_grows_and_shrinks_the_rough_selection_in_one_step() {
        let mut ui = two_halves();
        let steps = ui.history.len();
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.brush = RefineBrush::QuickSelect;
        s.brush_size = 10.0;
        s.stroke_to(50.0, 60.0, false);
        s.stroke_to(60.0, 80.0, false);
        s.end_stroke();
        assert!(s.quick_points.is_empty());
        ui.sel_mask_tick(false);
        ui.apply_select_and_mask().unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        let sel = ui.doc.selection().unwrap();
        assert_eq!(sel.get(80, 100), 255, "the red half was added");
        assert_eq!(sel.get(15, 15), 255, "the old selection stays");
        assert_eq!(sel.get(150, 60), 0, "the blue half was not");
        ui.undo();
        assert_eq!(ui.doc.selection().unwrap().get(80, 100), 0);
        // Alt subtracts: a selection over everything loses the blue half.
        ui.exec(SetSelection::new(
            "all",
            Some(TiledMask::rect(200, 120, 0, 0, 200, 120)),
        ));
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.brush = RefineBrush::QuickSelect;
        s.brush_size = 10.0;
        s.stroke_to(150.0, 60.0, true);
        s.end_stroke();
        ui.apply_select_and_mask().unwrap();
        let sel = ui.doc.selection().unwrap();
        assert_eq!(sel.get(150, 60), 0);
        assert_eq!(sel.get(190, 5), 0);
        assert_eq!(sel.get(50, 60), 255);
    }

    #[test]
    fn the_refine_hair_brush_widens_the_band_along_the_edge() {
        let mut ui = two_halves();
        // The selection is the red half, its edge at x = 100.
        ui.exec(SetSelection::new(
            "half",
            Some(TiledMask::rect(200, 120, 0, 0, 100, 120)),
        ));
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.brush = RefineBrush::RefineHair;
        s.brush_size = 20.0;
        s.stroke_to(100.0, 60.0, false);
        s.end_stroke();
        let m = s.full_matte();
        let at = |x: usize, y: usize| m.trimap[y * 200 + x];
        // Along the edge further than the brush radius from the dab, but within twice it.
        assert_eq!(at(99, 75), TRI_UNKNOWN);
        assert_eq!(at(91, 60), TRI_UNKNOWN);
        // Not farther from the edge than the radius, not past twice the radius along it.
        assert_ne!(at(85, 60), TRI_UNKNOWN);
        assert_ne!(at(100, 85), TRI_UNKNOWN);
        // A Refine Edge dab of the same size does not reach (99, 75).
        let mut ui = two_halves();
        ui.exec(SetSelection::new(
            "half",
            Some(TiledMask::rect(200, 120, 0, 0, 100, 120)),
        ));
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.brush = RefineBrush::RefineEdge;
        s.brush_size = 20.0;
        s.stroke_to(100.0, 60.0, false);
        s.end_stroke();
        assert_ne!(s.full_matte().trimap[75 * 200 + 99], TRI_UNKNOWN);
        // Alt takes the hair band away again.
        s.brush = RefineBrush::RefineHair;
        s.stroke_to(100.0, 60.0, false);
        s.end_stroke();
        s.stroke_to(100.0, 60.0, true);
        s.end_stroke();
        assert_ne!(s.full_matte().trimap[75 * 200 + 99], TRI_UNKNOWN);
    }

    #[test]
    fn high_quality_in_the_mode_applies_as_one_step() {
        let mut ui = two_halves();
        ui.exec(SetSelection::new(
            "rough",
            Some(TiledMask::rect(200, 120, 0, 0, 104, 120)),
        ));
        let steps = ui.history.len();
        ui.begin_select_and_mask().unwrap();
        let s = ui.sel_mask.as_mut().unwrap();
        s.params.radius = 8.0;
        s.params.quality = MatteQuality::High;
        ui.sel_mask_tick(false);
        ui.apply_select_and_mask().unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        let sel = ui.doc.selection().unwrap();
        assert_eq!(sel.get(97, 60), 255);
        assert!(sel.get(102, 60) < 10, "{}", sel.get(102, 60));
    }

    #[test]
    fn a_big_canvas_previews_reduced_and_finishes_at_full_size() {
        let mut ui = Ui::demo();
        // A new 3000 x 1500 document with a selection.
        let mut d = Document::new(3000, 1500, 72.0);
        let id = d.add_layer(None, "Paper", LayerKind::Pixel).unwrap();
        d.pixels_mut(id)
            .unwrap()
            .fill_rect(0, 0, 1500, 1500, [200, 50, 50, 255]);
        ui.replace_document(d, None);
        ui.selected = Some(id);
        ui.exec(SetSelection::new(
            "test",
            Some(TiledMask::rect(3000, 1500, 0, 0, 1490, 1500)),
        ));
        ui.begin_select_and_mask().unwrap();
        {
            let s = ui.sel_mask.as_ref().unwrap();
            let sh = s.shown.as_ref().unwrap();
            assert_eq!(sh.f, 3, "the first preview is reduced");
            assert_eq!((sh.w, sh.h), (1000, 500));
        }
        ui.sel_mask.as_mut().unwrap().params.radius = 12.0;
        // While a button is held only the reduced preview is made.
        ui.sel_mask_tick(true);
        {
            let s = ui.sel_mask.as_ref().unwrap();
            assert!(s.job.as_ref().is_none_or(|(st, _)| *st != s.stamp));
            assert_eq!(s.shown.as_ref().unwrap().stamp, s.stamp);
            assert_eq!(s.shown.as_ref().unwrap().f, 3);
        }
        // Released: the worker starts; wait for it.
        assert!(ui.sel_mask_tick(false));
        for _ in 0..600 {
            if !ui.sel_mask_tick(false) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let s = ui.sel_mask.as_ref().unwrap();
        assert_eq!(
            s.shown.as_ref().unwrap().f,
            1,
            "the full result replaced the preview"
        );
        ui.apply_select_and_mask().unwrap();
        // The matte moved the edge to the picture's edge at x = 1500.
        let sel = ui.doc.selection().unwrap();
        assert_eq!(sel.get(1495, 700), 255);
        assert!(sel.get(1503, 700) < 10);
    }
}
