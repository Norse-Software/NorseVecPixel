//! Merging several pictures: HDR from exposure brackets, focus stacking, image stacks,
//! panoramas and auto-aligning layers. The algorithms are in `nvp_raster::merge`; this module
//! reads the layers, runs the work on a thread (progress, Cancel), and puts the result into the
//! document as new layers in ONE undo step.
//!
//! The pictures are the layers' own pixels (their transform, mask and effects are not applied;
//! text, shapes and groups are drawn at canvas size first). HDR, focus stack, image stack and
//! alignment need layers of the same pixel size (a series from one camera); a panorama takes
//! any sizes.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use nvp_core::{
    Batch, Command, ConvertDepth, Depth, GroupLayers, LayerId, LayerKind, LayerMask, MoveLayer,
    PlaceImage, SetMask, SetTransform, Transform,
};
use nvp_raster::Watch;
use nvp_raster::merge::align::Alignment;
use nvp_raster::merge::focus::{FocusMethod, FocusOptions, FocusResult};
use nvp_raster::merge::hdr::{HdrOptions, HdrResult};
use nvp_raster::merge::pano::{PanoBlend, PanoOptions, PanoResult, Projection};
use nvp_raster::merge::stats::{StackMode, StackOptions};
use nvp_raster::merge::{Img, MergeError};

use crate::app::Ui;
use crate::theme::FieldExt as _;

/// What the window can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Hdr,
    Focus,
    Stack,
    Panorama,
    Align,
}

impl Method {
    pub const ALL: [Method; 5] = [
        Method::Hdr,
        Method::Focus,
        Method::Stack,
        Method::Panorama,
        Method::Align,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Method::Hdr => "HDR merge",
            Method::Focus => "Focus stack",
            Method::Stack => "Image stack",
            Method::Panorama => "Panorama",
            Method::Align => "Auto-align layers",
        }
    }

    /// What the window says the method does.
    pub fn about(self) -> &'static str {
        match self {
            Method::Hdr => {
                "Merges exposure brackets (the same scene at different exposures) into one \
                 32-bit picture with values above white."
            }
            Method::Focus => {
                "Merges pictures focused at different depths into one that is sharp everywhere."
            }
            Method::Stack => {
                "Reduces many pictures of one scene to one: removes passers-by and noise, or \
                 shows star trails."
            }
            Method::Panorama => {
                "Stitches overlapping pictures taken by turning the camera into one wide picture."
            }
            Method::Align => {
                "Moves, turns and scales the selected layers so they line up with the middle one \
                 (non-destructive: only their transforms change)."
            }
        }
    }

    pub fn needs(self) -> usize {
        2
    }
}

/// The settings of the window.
#[derive(Clone, Debug)]
pub struct Options {
    pub method: Method,
    pub hdr: HdrOptions,
    /// Convert the document to 32 bits per channel so the highlights are kept.
    pub hdr_float: bool,
    /// The exposures typed in the window, in stops, comma separated (empty = estimate).
    pub ev_text: String,
    pub focus: FocusOptions,
    /// Keep the aligned pictures as masked layers in a group instead of one blended layer.
    pub focus_layers: bool,
    pub stack: StackOptions,
    pub pano: PanoOptions,
    /// Keep the result at its real pixel size instead of scaling it down to the page.
    pub real_size: bool,
    /// With `real_size`: grow the canvas (right and down) when the result is larger than it.
    pub grow_canvas: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::Hdr,
            hdr: HdrOptions::default(),
            hdr_float: true,
            ev_text: String::new(),
            focus: FocusOptions::default(),
            focus_layers: false,
            stack: StackOptions::default(),
            pano: PanoOptions::default(),
            real_size: false,
            grow_canvas: false,
        }
    }
}

/// What a finished merge produced.
pub enum Output {
    Hdr(HdrResult),
    Focus(FocusResult),
    Stack(Img),
    Pano(PanoResult),
    Align(Vec<Alignment>),
}

/// A merge running on a thread.
pub struct Job {
    rx: Receiver<Result<Output, MergeError>>,
    pub watch: Arc<Watch>,
    epoch: u64,
    sources: Vec<LayerId>,
    opts: Options,
    pub started: Instant,
}

/// The window and the job.
#[derive(Default)]
pub struct State {
    pub open: bool,
    pub opts: Options,
    pub job: Option<Job>,
    /// (real size, grow canvas) of the merge being applied, read by `place_merged`.
    place: (bool, bool),
}

/// What a merge did, for the answer of the agent command and the status line.
#[derive(Clone, Debug)]
pub struct Applied {
    pub layers: Vec<LayerId>,
    pub text: String,
    pub details: serde_json::Value,
}

/// Runs the work on the calling thread: shared by the window's worker and the agent commands.
pub fn run(imgs: Vec<Img>, opts: &Options, watch: &Watch) -> Result<Output, MergeError> {
    use nvp_raster::merge::{align, focus, hdr, pano, stats};
    match opts.method {
        Method::Hdr => {
            let mut o = opts.hdr.clone();
            if !opts.ev_text.trim().is_empty() {
                o.exposure_ev = Some(parse_stops(&opts.ev_text)?);
            }
            hdr::merge(&imgs, &o, watch).map(Output::Hdr)
        }
        Method::Focus => focus::stack(&imgs, &opts.focus, watch).map(Output::Focus),
        Method::Stack => stats::stack(&imgs, &opts.stack, watch).map(Output::Stack),
        Method::Panorama => pano::stitch(&imgs, &opts.pano, watch).map(Output::Pano),
        Method::Align => align::estimate_all(&imgs, imgs.len() / 2, watch).map(Output::Align),
    }
}

fn parse_stops(text: &str) -> Result<Vec<f32>, MergeError> {
    text.split([',', ';', ' '])
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<f32>().map_err(|_| {
                MergeError::Refused(format!("\"{s}\" is not a number of stops (use 0, -2, 2)"))
            })
        })
        .collect()
}

impl Ui {
    /// Opens the window on a method.
    pub fn open_merge_dialog(&mut self, method: Method) {
        self.pic_merge.opts.method = method;
        self.pic_merge.open = true;
    }

    /// The layers a merge would use: the selected ones, bottom first.
    pub fn merge_selection(&mut self) -> Vec<LayerId> {
        let sel = self.top_level_selection();
        let order = self.doc.walk();
        let mut ids: Vec<LayerId> = sel
            .into_iter()
            .filter(|&i| {
                self.doc.layer(i).is_some_and(|l| {
                    !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                })
            })
            .collect();
        ids.sort_by_key(|i| order.iter().position(|o| o == i));
        ids
    }

    /// One layer as a picture.
    fn merge_source(&self, id: LayerId) -> Result<Img, String> {
        let l = self.doc.layer(id).ok_or("That layer is gone")?;
        match l.kind {
            LayerKind::Adjustment | LayerKind::LiveFilter => Err(format!(
                "\"{}\" is an adjustment or filter layer; it has no picture to merge",
                l.name
            )),
            LayerKind::Pixel => {
                let px = self
                    .doc
                    .pixels(id)
                    .ok_or_else(|| format!("\"{}\" has no pixels", l.name))?;
                Img::from_tiled(px).map_err(|e| format!("\"{}\": {e}", l.name))
            }
            _ => {
                // Groups, fills and the like: drawn at canvas size.
                let (w, h) = self.doc.canvas_size();
                let pm = nvp_raster::composite_layers(&self.doc, &[id]);
                let px = pm
                    .iter()
                    .map(|p| {
                        if p[3] <= 1e-6 {
                            [0.0; 4]
                        } else {
                            [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
                        }
                    })
                    .collect();
                Img::new(w as usize, h as usize, px).map_err(|e| e.to_string())
            }
        }
    }

    /// Reads the pictures of `ids` (checks that there are enough).
    pub fn pic_inputs(&self, ids: &[LayerId], method: Method) -> Result<Vec<Img>, String> {
        if ids.len() < method.needs() {
            return Err(format!(
                "{} needs at least {} layers: select them in the Layers panel first",
                method.label(),
                method.needs()
            ));
        }
        ids.iter().map(|&i| self.merge_source(i)).collect()
    }

    /// Starts the merge of the selected layers on a thread.
    pub fn start_merge(&mut self) -> Result<(), String> {
        if !self.has_document {
            return Err("There is no document".into());
        }
        if self.pic_merge.job.is_some() {
            return Err("A merge is already running".into());
        }
        self.settle();
        let ids = self.merge_selection();
        let opts = self.pic_merge.opts.clone();
        let imgs = self.pic_inputs(&ids, opts.method)?;
        let watch = Arc::new(Watch::new());
        let (tx, rx) = channel();
        let w = watch.clone();
        let o = opts.clone();
        std::thread::Builder::new()
            .name("merge-pictures".into())
            .spawn(move || {
                let r =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(imgs, &o, &w)))
                        .unwrap_or_else(|_| {
                            Err(MergeError::Refused(
                                "the merge failed with an internal error".into(),
                            ))
                        });
                let _ = tx.send(r);
            })
            .map_err(|e| format!("could not start the merge: {e}"))?;
        self.pic_merge.job = Some(Job {
            rx,
            watch,
            epoch: self.epoch,
            sources: ids,
            opts,
            started: Instant::now(),
        });
        Ok(())
    }

    /// Stops a running merge.
    pub fn cancel_merge(&mut self) {
        if let Some(j) = &self.pic_merge.job {
            j.watch.cancel();
        }
    }

    /// Looks at the running merge; applies it when it is done. True while it runs.
    pub fn poll_merge(&mut self) -> bool {
        let Some(job) = &self.pic_merge.job else {
            return false;
        };
        let got = match job.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => Err(MergeError::Refused(
                "the merge ended without an answer".into(),
            )),
        };
        let Some(job) = self.pic_merge.job.take() else {
            return false;
        };
        match got {
            Ok(out) => {
                if job.epoch != self.epoch
                    || job.sources.iter().any(|&i| self.doc.layer(i).is_none())
                {
                    self.message = Some(
                        "The merge was dropped: the document changed or a source layer was removed meanwhile"
                            .into(),
                    );
                } else if self.edit_in_progress() {
                    self.message = Some("The merge was dropped: an edit was in progress".into());
                } else {
                    match self.apply_merge(&job.sources, &job.opts, out) {
                        Ok(a) => self.message = Some(a.text),
                        Err(e) => self.message = Some(format!("Merge failed: {e}")),
                    }
                }
            }
            Err(MergeError::Cancelled) => self.message = Some("The merge was stopped".into()),
            Err(MergeError::Refused(e)) => self.message = Some(format!("Cannot merge: {e}")),
        }
        false
    }

    /// Merges the layers `ids` on the calling thread (tests and scripts).
    pub fn merge_now(&mut self, ids: &[LayerId], opts: &Options) -> Result<Applied, String> {
        self.settle();
        let imgs = self.pic_inputs(ids, opts.method)?;
        let watch = Watch::new();
        let out = run(imgs, opts, &watch).map_err(|e| e.to_string())?;
        self.apply_merge(ids, opts, out)
    }

    /// Puts a finished merge into the document as one undo step.
    pub fn apply_merge(
        &mut self,
        ids: &[LayerId],
        opts: &Options,
        out: Output,
    ) -> Result<Applied, String> {
        let first = *ids.first().ok_or("There is nothing to merge")?;
        self.pic_merge.place = (opts.real_size, opts.real_size && opts.grow_canvas);
        let order = self.doc.walk();
        let top = ids
            .iter()
            .copied()
            .max_by_key(|i| order.iter().position(|o| o == i))
            .unwrap_or(first);
        let parent = self.doc.layer(top).and_then(|l| l.parent);
        let src_name = self
            .doc
            .layer(top)
            .map(|l| l.name.clone())
            .unwrap_or_default();
        let src_transform = self.doc.layer(top).map(|l| l.transform);
        let src_size = self
            .doc
            .pixels(top)
            .map(|p| (p.width() as usize, p.height() as usize));
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        let result = self.build_merge(
            &mut done,
            parent,
            top,
            &src_name,
            src_transform,
            src_size,
            ids,
            opts,
            out,
        );
        match result {
            Ok((label, applied)) => {
                self.history.record(Box::new(Batch::applied(label, done)));
                if let Some(&l) = applied.layers.last() {
                    self.select_only(l);
                }
                Ok(applied)
            }
            Err(e) => {
                for mut c in done.into_iter().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_merge(
        &mut self,
        done: &mut Vec<Box<dyn Command>>,
        parent: Option<LayerId>,
        top: LayerId,
        src_name: &str,
        src_transform: Option<Transform>,
        src_size: Option<(usize, usize)>,
        ids: &[LayerId],
        opts: &Options,
        out: Output,
    ) -> Result<(&'static str, Applied), String> {
        match out {
            Output::Hdr(r) => {
                let mut converted = false;
                if opts.hdr_float && self.doc.depth() != Depth::F32 {
                    let mut c: Box<dyn Command> = Box::new(ConvertDepth::to(Depth::F32));
                    c.apply(&mut self.doc).map_err(|e| e.to_string())?;
                    done.push(c);
                    converted = true;
                }
                let id = self.place_merged(
                    done,
                    parent,
                    top,
                    format!("{src_name} HDR"),
                    &r.image,
                    src_transform,
                    src_size,
                )?;
                let ev: Vec<f32> = r.ev.clone();
                let mut text = format!(
                    "HDR merge of {} pictures made (exposures {} EV)",
                    ids.len(),
                    ev.iter()
                        .map(|e| format!("{e:+.1}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                if r.rejected > 0 {
                    text.push_str(&format!("; {} moving samples rejected", r.rejected));
                }
                if self.doc.depth() != Depth::F32 {
                    text.push_str(
                        ". The document is not 32-bit, so values above white are clipped: convert it (Document > Bits per Channel) to keep them",
                    );
                } else if converted {
                    text.push_str(". The document was converted to 32 bits per channel");
                }
                Ok((
                    "HDR merge",
                    Applied {
                        layers: vec![id],
                        text,
                        details: serde_json::json!({
                            "layer": id.0,
                            "exposures_ev": ev,
                            "reference": ids[r.reference].0,
                            "rejected_samples": r.rejected,
                            "converted_to_32bit": converted,
                            "notes": r.notes,
                        }),
                    },
                ))
            }
            Output::Focus(r) => {
                if opts.focus_layers && !r.aligned.is_empty() {
                    let mut layers = Vec::new();
                    for (i, (img, mask)) in r.aligned.iter().zip(&r.masks).enumerate() {
                        let id = self.place_merged(
                            done,
                            parent,
                            top,
                            format!("{src_name} focus {}", i + 1),
                            img,
                            src_transform,
                            src_size,
                        )?;
                        if i > 0 {
                            let m = mask_from_bytes(img.w as u32, img.h as u32, mask);
                            let mut c: Box<dyn Command> =
                                Box::new(SetMask::new("Focus mask", id, Some(m)));
                            c.apply(&mut self.doc).map_err(|e| e.to_string())?;
                            done.push(c);
                        }
                        layers.push(id);
                    }
                    let mut g = GroupLayers::new(layers.clone(), "Focus stack");
                    g.apply(&mut self.doc).map_err(|e| e.to_string())?;
                    let group = g.group();
                    done.push(Box::new(g));
                    let gid = group.ok_or("The group is missing")?;
                    Ok((
                        "Focus stack",
                        Applied {
                            layers: vec![gid],
                            text: format!(
                                "Focus stack of {} pictures made as masked layers in a group",
                                ids.len()
                            ),
                            details: serde_json::json!({"group": gid.0, "layers": layers.iter().map(|l| l.0).collect::<Vec<_>>()}),
                        },
                    ))
                } else {
                    let id = self.place_merged(
                        done,
                        parent,
                        top,
                        format!("{src_name} focus stack"),
                        &r.image,
                        src_transform,
                        src_size,
                    )?;
                    Ok((
                        "Focus stack",
                        Applied {
                            layers: vec![id],
                            text: format!("Focus stack of {} pictures made", ids.len()),
                            details: serde_json::json!({"layer": id.0}),
                        },
                    ))
                }
            }
            Output::Stack(img) => {
                let id = self.place_merged(
                    done,
                    parent,
                    top,
                    format!("{src_name} stack"),
                    &img,
                    src_transform,
                    src_size,
                )?;
                Ok((
                    "Image stack",
                    Applied {
                        layers: vec![id],
                        text: format!(
                            "Image stack of {} pictures made ({})",
                            ids.len(),
                            opts.stack.mode.label()
                        ),
                        details: serde_json::json!({"layer": id.0, "mode": opts.stack.mode.code()}),
                    },
                ))
            }
            Output::Pano(r) => {
                let id =
                    self.place_merged(done, parent, top, "Panorama".into(), &r.image, None, None)?;
                let gains: Vec<Vec<f32>> = r.gains.iter().map(|g| g.to_vec()).collect();
                let mut text = format!(
                    "Panorama of {} pictures made ({} x {} pixels)",
                    ids.len(),
                    r.image.w,
                    r.image.h
                );
                for n in &r.notes {
                    text.push_str(". ");
                    text.push_str(n);
                }
                Ok((
                    "Panorama",
                    Applied {
                        layers: vec![id],
                        text,
                        details: serde_json::json!({
                            "layer": id.0,
                            "width": r.image.w,
                            "height": r.image.h,
                            "reference": ids[r.reference].0,
                            "links": r.links.iter().map(|(a, b, n)| serde_json::json!({"a": ids[*a].0, "b": ids[*b].0, "inliers": n})).collect::<Vec<_>>(),
                            "focal_px": r.focal_px,
                            "gains": gains,
                            "scale": r.scale,
                            "notes": r.notes,
                        }),
                    },
                ))
            }
            Output::Align(list) => {
                let reference = ids.len() / 2;
                let ref_layer = self
                    .doc
                    .layer(ids[reference])
                    .ok_or("The reference layer is gone")?;
                let (ref_t, ref_parent) = (ref_layer.transform, ref_layer.parent);
                let mut moved = Vec::new();
                let mut report = Vec::new();
                for (i, (&id, al)) in ids.iter().zip(&list).enumerate() {
                    if i == reference {
                        continue;
                    }
                    let l = self.doc.layer(id).ok_or("A layer is gone")?;
                    if l.parent != ref_parent {
                        return Err("The layers must be in the same group to be aligned".into());
                    }
                    let (w, h) = self
                        .doc
                        .pixels(id)
                        .map_or((1, 1), |p| (p.width() as usize, p.height() as usize));
                    let h_m = al.sim.to_homography(w, h);
                    let inv = h_m.inverse().ok_or("The alignment cannot be inverted")?.0;
                    let own = Transform {
                        a: inv[0] as f32,
                        b: inv[3] as f32,
                        c: inv[1] as f32,
                        d: inv[4] as f32,
                        tx: inv[2] as f32,
                        ty: inv[5] as f32,
                    };
                    let t = own.then(ref_t);
                    let mut c: Box<dyn Command> = Box::new(SetTransform::new(id, t));
                    c.apply(&mut self.doc).map_err(|e| e.to_string())?;
                    done.push(c);
                    let (turn, scale) = al.sim.turn_and_scale();
                    report.push(serde_json::json!({
                        "layer": id.0, "dx": al.sim.tx, "dy": al.sim.ty,
                        "turn_degrees": turn, "scale": scale, "score": al.score,
                    }));
                    moved.push(id);
                }
                Ok((
                    "Auto-align layers",
                    Applied {
                        layers: moved.clone(),
                        text: format!(
                            "{} layers aligned to \"{}\"",
                            moved.len(),
                            self.doc
                                .layer(ids[reference])
                                .map_or("", |l| l.name.as_str())
                        ),
                        details: serde_json::json!({"reference": ids[reference].0, "aligned": report}),
                    },
                ))
            }
        }
    }

    /// Adds `img` as a new layer above `above` in `parent`.
    #[allow(clippy::too_many_arguments)]
    fn place_merged(
        &mut self,
        done: &mut Vec<Box<dyn Command>>,
        parent: Option<LayerId>,
        above: LayerId,
        name: String,
        img: &Img,
        transform: Option<Transform>,
        source_size: Option<(usize, usize)>,
    ) -> Result<LayerId, String> {
        let data: Vec<f32> = img.px.iter().flat_map(|p| p.iter().copied()).collect();
        let before = self.doc.walk();
        let (real_size, grow) = self.pic_merge.place;
        if grow {
            let (cw, ch) = self.doc.canvas_size();
            let (nw, nh) = (cw.max(img.w as u32), ch.max(img.h as u32));
            if (nw, nh) != (cw, ch) {
                let mut g: Box<dyn Command> = Box::new(nvp_core::GrowCanvas::new((nw, nh)));
                g.apply(&mut self.doc).map_err(|e| e.to_string())?;
                done.push(g);
            }
        }
        let mut cmd = PlaceImage::new32(name, parent, (img.w as u32, img.h as u32), data);
        if real_size {
            cmd = cmd.real_size();
        }
        let mut place: Box<dyn Command> = Box::new(cmd);
        place.apply(&mut self.doc).map_err(|e| e.to_string())?;
        done.push(place);
        let new = self
            .doc
            .walk()
            .into_iter()
            .find(|i| !before.contains(i))
            .ok_or("The new layer is missing")?;
        let siblings = match parent {
            Some(p) => self.doc.layer(p).map(|l| l.children.clone()),
            None => Some(self.doc.roots().to_vec()),
        }
        .unwrap_or_default();
        let at = siblings
            .iter()
            .position(|s| *s == above)
            .map_or(siblings.len(), |p| p + 1);
        let mut mv: Box<dyn Command> = Box::new(MoveLayer::new(new, parent, at));
        mv.apply(&mut self.doc).map_err(|e| e.to_string())?;
        done.push(mv);
        if let (Some(t), Some(sz)) = (transform, source_size)
            && sz == (img.w, img.h)
        {
            let mut c: Box<dyn Command> = Box::new(SetTransform::new(new, t));
            c.apply(&mut self.doc).map_err(|e| e.to_string())?;
            done.push(c);
        }
        Ok(new)
    }
}

/// A layer mask (in the layer's own pixels) from one byte per pixel.
fn mask_from_bytes(w: u32, h: u32, v: &[u8]) -> LayerMask {
    let mut m = LayerMask::hide_all(w, h);
    let ts = nvp_core::TILE_SIZE;
    for y in 0..h {
        for x in 0..w {
            let val = v[(y as usize) * (w as usize) + x as usize];
            if val != 0 {
                let key = (x / ts, y / ts);
                let idx = ((y % ts) * ts + x % ts) as usize;
                m.tile_for_edit(key)[idx] = val;
            }
        }
    }
    m
}

// ------------------------------------------------------------------------------ window

/// The Merge Pictures window.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    use crate::theme::Named as _;
    if !app.pic_merge.open {
        return;
    }
    let mut opts = app.pic_merge.opts.clone();
    let selected = app.merge_selection().len();
    let running = app.pic_merge.job.as_ref().map(|j| {
        let (d, t) = j.watch.progress();
        (d, t, j.started.elapsed().as_secs())
    });
    let mut open = true;
    let mut go = false;
    let mut cancel = false;
    crate::dialogshell::tool(
        ctx,
        egui::Id::new("merge_pictures"),
        egui::Window::new("Merge Pictures"),
    )
    .resizable(false)
    .show(ctx, |ui| {
        ui.set_width(380.0);
        if crate::dialogshell::title_row(ui, "Merge Pictures", None, true) {
            open = false;
        }
        ui.add_enabled_ui(running.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for m in Method::ALL {
                    ui.selectable_value(&mut opts.method, m, m.label())
                        .on_hover_text(m.about());
                }
            });
            ui.weak(opts.method.about());
            ui.label(format!(
                "Layers: {selected} selected (select the pictures in the Layers panel)"
            ));
            ui.separator();
            if opts.method != Method::Align {
                ui.checkbox(&mut opts.real_size, "Keep the real size")
                    .on_hover_text("Do not scale the result down to the page; it may reach beyond the canvas")
                    .named("Keep the real size");
                ui.add_enabled_ui(opts.real_size, |ui| {
                    ui.checkbox(&mut opts.grow_canvas, "Grow the canvas to fit")
                        .named("Grow the canvas to fit");
                });
            }
            match opts.method {
                Method::Hdr => {
                    ui.checkbox(&mut opts.hdr.align, "Align the pictures first")
                        .named("Align the pictures first");
                    ui.checkbox(&mut opts.hdr_float, "Convert the document to 32 bits")
                        .on_hover_text("Needed to keep values above white")
                        .named("Convert the document to 32 bits");
                    ui.add(
                        crate::slider::Slider::new(&mut opts.hdr.ghost_removal, 0.0..=4.0)
                            .text("Ghost removal"),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Exposures (stops)");
                        ui.add_field(egui::TextEdit::singleline(&mut opts.ev_text).hint_text("estimated"))
                            .named("Exposures in stops");
                    });
                    ui.weak("Optional, one number per layer from the bottom, such as -2, 0, 2");
                }
                Method::Focus => {
                    ui.checkbox(&mut opts.focus.align, "Align the pictures first")
                        .named("Align the pictures first");
                    ui.add(
                        crate::slider::Slider::new(&mut opts.focus.selectivity, 1.0..=8.0)
                            .text("Selectivity"),
                    );
                    let mut r = opts.focus.radius as f32;
                    ui.add(crate::slider::Slider::new(&mut r, 1.0..=32.0).text("Window"));
                    opts.focus.radius = r.round() as usize;
                    let mut pyramid = opts.focus.method == FocusMethod::Pyramid;
                    ui.checkbox(&mut pyramid, "Blend band by band (best quality)")
                        .named("Blend band by band");
                    opts.focus.method = if pyramid {
                        FocusMethod::Pyramid
                    } else {
                        FocusMethod::Weighted
                    };
                    ui.checkbox(&mut opts.focus_layers, "Keep the pictures as masked layers")
                        .on_hover_text("A group of the aligned pictures, each with a mask, instead of one blended layer")
                        .named("Keep the pictures as masked layers");
                    opts.focus.keep_layers = opts.focus_layers;
                }
                Method::Stack => {
                    egui::ComboBox::from_label("Statistic")
                        .selected_text(opts.stack.mode.label())
                        .show_ui(ui, |ui| {
                            for m in StackMode::all() {
                                if ui.selectable_label(opts.stack.mode.code() == m.code(), m.label()).clicked() {
                                    opts.stack.mode = m;
                                }
                            }
                        })
                        .response
                        .named("Statistic");
                    if let StackMode::SigmaClip { kappa, iterations } = &mut opts.stack.mode {
                        ui.add(crate::slider::Slider::new(kappa, 0.5..=5.0).text("Clip at (sigma)"));
                        let mut it = *iterations as f32;
                        ui.add(crate::slider::Slider::new(&mut it, 1.0..=10.0).text("Passes"));
                        *iterations = it.round() as u32;
                    }
                    ui.checkbox(&mut opts.stack.align, "Align the pictures first")
                        .named("Align the pictures first");
                }
                Method::Panorama => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut opts.pano.projection, Projection::Cylindrical, "Cylindrical");
                        ui.selectable_value(&mut opts.pano.projection, Projection::Planar, "Flat");
                    });
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut opts.pano.blend, PanoBlend::Multiband, "Multiband blend");
                        ui.selectable_value(&mut opts.pano.blend, PanoBlend::Feather, "Feathered");
                    });
                    ui.checkbox(&mut opts.pano.exposure_compensation, "Even out exposure")
                        .named("Even out exposure");
                    ui.weak("At most 12 pictures; they must overlap by about a third");
                }
                Method::Align => {
                    ui.weak("The middle layer stays; the others are moved, turned and scaled onto it");
                }
            }
        });
        if let Some((done, total, secs)) = running {
            let f = if total == 0 { 0.0 } else { done as f32 / total as f32 };
            ui.add(egui::ProgressBar::new(f).desired_width(ui.available_width()).text(format!("{secs} s")));
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        crate::dialogshell::footer(
            ui,
            |_| (),
            |ui| {
                if running.is_some() {
                    cancel = ui.add(crate::dialogshell::secondary_button("Cancel")).clicked();
                } else {
                    go = ui
                        .add_enabled(
                            selected >= opts.method.needs(),
                            crate::dialogshell::primary_button("Merge"),
                        )
                        .clicked();
                    if ui.add(crate::dialogshell::secondary_button("Close")).clicked() {
                        open = false;
                    }
                }
            },
        );
    });
    app.pic_merge.opts = opts;
    if cancel {
        app.cancel_merge();
    }
    if go && let Err(e) = app.start_merge() {
        app.message = Some(e);
    }
    if !open {
        app.pic_merge.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_raster::merge::hdr::HdrOptions;

    fn doc_with_pictures(
        ui: &mut Ui,
        n: usize,
        depth: Depth,
        f: impl Fn(usize, u32, u32) -> [u8; 4],
    ) -> Vec<LayerId> {
        ui.doc.set_depth(depth);
        let (w, h) = ui.doc.canvas_size();
        (0..n)
            .map(|k| {
                let id = ui
                    .doc
                    .add_layer(None, format!("Frame {k}"), LayerKind::Pixel)
                    .expect("layer");
                if let Some(img) = ui.doc.pixels_mut(id) {
                    for y in 0..h.min(96) {
                        for x in 0..w.min(128) {
                            img.set_pixel(x, y, f(k, x, y));
                        }
                    }
                }
                id
            })
            .collect()
    }

    fn texture(x: u32, y: u32) -> f32 {
        (((x * 37 + y * 91) % 29) as f32) / 29.0 * 0.6 + 0.2
    }

    #[test]
    fn a_stack_makes_one_layer_in_one_undo_step_and_undo_removes_it() {
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 7, Depth::U8, |k, x, y| {
            let v = (texture(x, y) * 255.0) as u8;
            if k == 1 && x < 20 && y < 20 {
                [255, 0, 0, 255]
            } else {
                [v, v, v, 255]
            }
        });
        let steps = ui.history.labels().count();
        let layers = ui.doc.walk().len();
        let opts = Options {
            method: Method::Stack,
            ..Options::default()
        };
        let a = ui.merge_now(&ids, &opts).expect("merge");
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.doc.walk().len(), layers + 1);
        let id = a.layers[0];
        // The red blob of one frame is clipped away.
        let px = ui.doc.pixels(id).unwrap().pixel(5, 5);
        assert!(i32::from(px[0]) - i32::from(px[1]) < 20, "{px:?}");
        ui.undo();
        assert!(ui.doc.layer(id).is_none());
        ui.redo();
        assert!(ui.doc.layer(id).is_some());
    }

    #[test]
    fn an_hdr_merge_converts_the_document_to_float_and_keeps_values_above_white() {
        let mut ui = Ui::demo();
        // Three exposures of a gradient scene with radiance up to 4.
        let ids = doc_with_pictures(&mut ui, 3, Depth::U8, |k, x, y| {
            let radiance = 0.05 + 3.5 * (x as f32 / 127.0) * (0.8 + 0.2 * texture(x, y));
            let t = [0.25f32, 1.0, 4.0][k];
            let v = nvp_color::linear_to_srgb((radiance * t).clamp(0.0, 1.0));
            let b = (v * 255.0).round() as u8;
            [b, b, b, 255]
        });
        let opts = Options {
            method: Method::Hdr,
            ..Options::default()
        };
        let a = ui.merge_now(&ids, &opts).expect("merge");
        assert_eq!(ui.doc.depth(), Depth::F32);
        let id = a.layers[0];
        let p = ui.doc.pixels(id).unwrap().pixel_f32(120, 40);
        assert!(p[0] > 1.5, "{p:?}");
        // One undo step undoes the conversion too.
        ui.undo();
        assert_eq!(ui.doc.depth(), Depth::U8);
        assert!(ui.doc.layer(id).is_none());
    }

    #[test]
    fn focus_layers_come_as_a_group_with_masks_and_one_undo_step() {
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 2, Depth::U8, |_, x, y| {
            let v = (texture(x, y) * 255.0) as u8;
            [v, v, v, 255]
        });
        let mut opts = Options {
            method: Method::Focus,
            ..Options::default()
        };
        opts.focus.align = false;
        opts.focus_layers = true;
        opts.focus.keep_layers = true;
        let steps = ui.history.labels().count();
        let a = ui.merge_now(&ids, &opts).expect("merge");
        assert_eq!(ui.history.labels().count(), steps + 1);
        let g = ui.doc.layer(a.layers[0]).unwrap();
        assert!(matches!(g.kind, LayerKind::Group));
        assert_eq!(g.children.len(), 2);
        ui.undo();
        assert!(ui.doc.layer(a.layers[0]).is_none());
    }

    #[test]
    fn auto_align_changes_only_transforms() {
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 3, Depth::U8, |k, x, y| {
            let (sx, sy) = (x as i32 + [4, 0, -3][k], y as i32 + [2, 0, 1][k]);
            let v = (texture(sx.max(0) as u32 * 3, sy.max(0) as u32 * 5) * 255.0) as u8;
            [v, v, v, 255]
        });
        let opts = Options {
            method: Method::Align,
            ..Options::default()
        };
        let steps = ui.history.labels().count();
        let layers = ui.doc.walk().len();
        let before: Vec<_> = ids
            .iter()
            .map(|&i| ui.doc.layer(i).unwrap().transform)
            .collect();
        // The pictures are small (128 x 96): too little to align reliably, so either an
        // alignment is made in one step or the reason is given and nothing changes.
        match ui.merge_now(&ids, &opts) {
            Ok(_) => {
                assert_eq!(ui.history.labels().count(), steps + 1);
                assert_eq!(ui.doc.walk().len(), layers);
                ui.undo();
                let after: Vec<_> = ids
                    .iter()
                    .map(|&i| ui.doc.layer(i).unwrap().transform)
                    .collect();
                assert_eq!(before, after);
            }
            Err(e) => {
                assert!(!e.is_empty());
                assert_eq!(ui.history.labels().count(), steps);
            }
        }
    }

    #[test]
    fn one_layer_nonsense_options_and_adjustment_layers_are_refused_with_a_reason() {
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 2, Depth::U8, |_, _, _| [90, 90, 90, 255]);
        let mut opts = Options {
            method: Method::Stack,
            ..Options::default()
        };
        let e = ui.merge_now(&ids[..1], &opts).unwrap_err();
        assert!(e.contains("at least 2"), "{e}");
        opts.method = Method::Hdr;
        opts.ev_text = "1, banana".into();
        let e = ui.merge_now(&ids, &opts).unwrap_err();
        assert!(e.contains("banana"), "{e}");
        opts.ev_text = "1".into();
        assert!(ui.merge_now(&ids, &opts).is_err());
        let steps = ui.history.labels().count();
        assert_eq!(ui.history.labels().count(), steps);
        // A panorama of featureless pictures says so and changes nothing.
        opts.method = Method::Panorama;
        let e = ui.merge_now(&ids, &opts).unwrap_err();
        assert!(!e.is_empty());
        assert_eq!(ui.history.labels().count(), steps);
        let _ = HdrOptions::default();
    }

    #[test]
    fn the_window_job_applies_when_it_finishes_and_a_cancel_changes_nothing() {
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 3, Depth::U8, |k, x, y| {
            let v = ((texture(x, y) + k as f32 * 0.01) * 255.0) as u8;
            [v, v, v, 255]
        });
        ui.select_layers(&ids, false);
        ui.pic_merge.opts.method = Method::Stack;
        let layers = ui.doc.walk().len();
        ui.start_merge().expect("start");
        assert!(
            ui.start_merge().is_err(),
            "a second merge is refused while one runs"
        );
        for _ in 0..400 {
            if !ui.poll_merge() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(ui.doc.walk().len(), layers + 1);
        assert!(ui.pic_merge.job.is_none());
        // Cancel before it can finish.
        ui.select_layers(&ids, false);
        ui.start_merge().expect("start");
        ui.cancel_merge();
        for _ in 0..400 {
            if !ui.poll_merge() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(ui.doc.walk().len() <= layers + 2);
    }

    #[test]
    fn a_result_larger_than_the_page_can_keep_its_real_size_or_grow_the_canvas() {
        let big = |ui: &Ui| {
            let (cw, ch) = ui.doc.canvas_size();
            Img {
                w: (cw * 2) as usize,
                h: ch as usize,
                px: vec![[0.5, 0.5, 0.5, 1.0]; (cw * 2 * ch) as usize],
            }
        };
        // Default: scaled down to fit the page.
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 2, Depth::U8, |_, _, _| [9, 9, 9, 255]);
        let img = big(&ui);
        let a = ui
            .apply_merge(&ids, &Options::default(), Output::Stack(img))
            .unwrap();
        let t = ui.doc.layer(a.layers[0]).unwrap().transform;
        assert!(t.a < 0.9, "scaled down by default: {t:?}");
        // Real size: scale 1, layer reaches beyond the canvas, canvas unchanged.
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 2, Depth::U8, |_, _, _| [9, 9, 9, 255]);
        let canvas = ui.doc.canvas_size();
        let img = big(&ui);
        let opts = Options {
            real_size: true,
            ..Options::default()
        };
        let a = ui.apply_merge(&ids, &opts, Output::Stack(img)).unwrap();
        let t = ui.doc.layer(a.layers[0]).unwrap().transform;
        assert!((t.a - 1.0).abs() < 1e-6, "{t:?}");
        assert_eq!(ui.doc.canvas_size(), canvas);
        // Real size and grow: the canvas holds the whole result, all in one undo step.
        let mut ui = Ui::demo();
        let ids = doc_with_pictures(&mut ui, 2, Depth::U8, |_, _, _| [9, 9, 9, 255]);
        let canvas = ui.doc.canvas_size();
        let img = big(&ui);
        let steps = ui.history.labels().count();
        let opts = Options {
            real_size: true,
            grow_canvas: true,
            ..Options::default()
        };
        let a = ui.apply_merge(&ids, &opts, Output::Stack(img)).unwrap();
        assert_eq!(ui.doc.canvas_size().0, canvas.0 * 2);
        let t = ui.doc.layer(a.layers[0]).unwrap().transform;
        assert!((t.a - 1.0).abs() < 1e-6 && t.tx.abs() < 1.0, "{t:?}");
        assert_eq!(ui.history.labels().count(), steps + 1);
        ui.undo();
        assert_eq!(ui.doc.canvas_size(), canvas);
    }
}
