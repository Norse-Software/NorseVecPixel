//! Text on a path and text in a shape: attaching a text layer to a shape layer,
//! the window that edits the settings, and keeping the text in step with its shape.
//!
//! A text keeps its own flattened copy of the outline (`TextData::path`, `FrameData::shape`),
//! cut so that the outline's box is the text box. While the text is attached to a live shape
//! layer it is LOCKED to it: when the shape moves, changes or is transformed (or an undo does
//! that), `resync_path_text` copies the outline again, puts the text layer on a whole-pixel
//! position that fits it and draws the picture again. That is derived data, not an undo step.

use nvp_core::{
    FrameData, LayerId, PathAlign, PathSide, SetText, TextData, TextPathSpec, TextShape,
    TiledImage, Transform,
};

use crate::app::Ui;
use crate::theme::Named;

/// Two outline coordinates closer than this are the same.
const SAME: f32 = 0.01;

/// What a text layer held before a live edit (a slider being dragged), so the drag becomes one
/// undo step.
pub struct PathEdit {
    layer: LayerId,
    data: TextData,
    frame: FrameData,
    pixels: TiledImage,
    transform: Transform,
}

/// The settings that can be given when attaching a text to a path.
#[derive(Clone, Copy, Debug, Default)]
pub struct PathOptions {
    pub start: Option<f32>,
    pub side: Option<PathSide>,
    pub align: Option<PathAlign>,
    pub spacing: Option<f32>,
    pub flip: Option<bool>,
}

type Outline = (bool, Vec<(f32, f32)>);

/// What Text on Path says with only a text selected.
const TEXT_ONLY: &str = "Text on Path needs a line too: also select a path or shape drawn with \
     the Pencil, Pen or Shape tool (Ctrl+click it in the Layers panel), or use the Text on Path \
     tool and click a line";
/// What Text on Path says with nothing it can use selected.
const NOTHING: &str = "Text on Path: select a path or shape drawn with the Pencil, Pen or Shape \
     tool (and a text layer to run along it, or none to write new text)";

fn length(pts: &[(f32, f32)]) -> f32 {
    pts.windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum()
}

/// At most `max` of the points, evenly thinned, keeping the first and the last.
fn thin(pts: Vec<(f32, f32)>, max: usize) -> Vec<(f32, f32)> {
    if pts.len() <= max {
        return pts;
    }
    let step = pts.len().div_ceil(max);
    let last = pts.last().copied();
    let mut out: Vec<(f32, f32)> = pts.into_iter().step_by(step).collect();
    if let (Some(l), Some(o)) = (last, out.last())
        && *o != l
    {
        out.push(l);
    }
    out
}

fn bounds<'a>(pts: impl Iterator<Item = &'a (f32, f32)>) -> Option<(f32, f32, f32, f32)> {
    let mut b: Option<(f32, f32, f32, f32)> = None;
    for p in pts {
        b = Some(match b {
            None => (p.0, p.1, p.0, p.1),
            Some(b) => (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)),
        });
    }
    b
}

fn near(a: &[(f32, f32)], b: &[(f32, f32)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(p, q)| (p.0 - q.0).abs() < SAME && (p.1 - q.1).abs() < SAME)
}

fn same_transform(a: Transform, b: Transform) -> bool {
    [
        a.a - b.a,
        a.b - b.b,
        a.c - b.c,
        a.d - b.d,
        a.tx - b.tx,
        a.ty - b.ty,
    ]
    .iter()
    .all(|d| d.abs() < SAME)
}

impl Ui {
    /// The outlines of a shape layer on the canvas (closed flag and points per subpath).
    pub fn shape_outlines(&self, shape: LayerId) -> Option<Vec<Outline>> {
        let v = self.doc.vector(shape)?;
        let to_canvas = Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32))
            .then(self.doc.effective_transform(shape));
        Some(
            nvp_vector::flatten(v)
                .into_iter()
                .map(|(closed, pts)| {
                    (
                        closed,
                        pts.into_iter().map(|p| to_canvas.apply(p)).collect(),
                    )
                })
                .filter(|(_, pts): &Outline| pts.len() >= 2)
                .collect(),
        )
    }

    /// Whether `id` is a layer a text can follow or fill.
    pub fn is_text_shape(&self, id: LayerId) -> bool {
        self.doc.vector(id).is_some_and(|v| !v.paths.is_empty())
    }

    /// Shape layers a text can be attached to, with their names.
    pub fn text_shapes(&self) -> Vec<(LayerId, String)> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| self.is_text_shape(id))
            .filter_map(|id| Some((id, self.doc.layer(id)?.name.clone())))
            .collect()
    }

    /// What a text on `shape` should hold: the path (settings from `base`) and the layer
    /// transform that puts the text box where the copy expects it.
    pub(crate) fn path_for(
        &self,
        shape: LayerId,
        data: &TextData,
        base: Option<&TextPathSpec>,
    ) -> Option<(TextPathSpec, Transform)> {
        let outlines = self.shape_outlines(shape)?;
        // The longest subpath: a text follows one line.
        let (closed, pts) = outlines
            .into_iter()
            .max_by(|a, b| length(&a.1).total_cmp(&length(&b.1)))?;
        let (x0, y0, ..) = bounds(pts.iter())?;
        // Room around the line for the letters standing on it.
        let m = (data.size * 1.5).ceil() + 2.0;
        let b0 = (x0.floor() - m, y0.floor() - m);
        let pad = data.padding() as f32;
        let points = thin(
            pts.into_iter().map(|p| (p.0 - b0.0, p.1 - b0.1)).collect(),
            nvp_core::textpath::MAX_PATH_POINTS,
        );
        let mut spec = base.cloned().unwrap_or_default();
        spec.layer = Some(shape);
        spec.points = points;
        spec.closed = closed;
        Some((spec, Transform::translate(b0.0 - pad, b0.1 - pad)))
    }

    /// What a frame poured into `shape` should hold: the polygons, the frame size and the
    /// layer transform.
    fn shape_for(
        &self,
        shape: LayerId,
        data: &TextData,
    ) -> Option<(TextShape, (f32, f32), Transform)> {
        let outlines = self.shape_outlines(shape)?;
        let (x0, y0, x1, y1) = bounds(outlines.iter().flat_map(|(_, p)| p.iter()))?;
        let b0 = (x0.floor(), y0.floor());
        let size = ((x1.ceil() - b0.0).max(1.0), (y1.ceil() - b0.1).max(1.0));
        let pad = data.padding() as f32;
        let mut polygons: Vec<Vec<(f32, f32)>> = outlines
            .into_iter()
            .filter(|(_, p)| p.len() >= 3)
            .map(|(_, p)| p.into_iter().map(|q| (q.0 - b0.0, q.1 - b0.1)).collect())
            .collect();
        let mut budget = nvp_core::textpath::MAX_SHAPE_POINTS;
        for p in &mut polygons {
            let keep = (budget / 2).max(3);
            *p = thin(std::mem::take(p), keep);
            budget = budget.saturating_sub(p.len());
        }
        Some((
            TextShape {
                layer: Some(shape),
                polygons,
            },
            size,
            Transform::translate(b0.0 - pad, b0.1 - pad),
        ))
    }

    /// Draws `data` in `frame` and returns the picture.
    fn text_picture(
        &self,
        id: LayerId,
        data: &TextData,
        frame: &FrameData,
    ) -> Result<TiledImage, String> {
        let lib = self
            .fonts
            .get()
            .ok_or_else(|| "The fonts are still loading: try again in a moment".to_string())?;
        let r = nvp_text::render_in(lib, &self.doc.rendered_text(id, data), Some(frame))
            .map_err(|e| format!("The text cannot be drawn: {e}"))?;
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        Ok(img)
    }

    /// Writes a text layer's new state straight into the document (no undo step).
    fn put_text_state(
        &mut self,
        id: LayerId,
        data: TextData,
        frame: FrameData,
        pixels: TiledImage,
        transform: Transform,
    ) {
        let _ = self.doc.replace_pixels(id, pixels);
        if let Some(l) = self.doc.layer_mut(id) {
            l.transform = transform;
        }
        let _ = self.doc.set_frame(id, frame);
        let _ = self.doc.replace_text(id, Some(data));
    }

    /// Changes a text layer's text, frame and position, drawing the picture again. `live` edits
    /// (a slider being dragged) go straight into the document and become one undo step when
    /// `finish_path_edit` is called; the others are an undo step each.
    fn commit_text_state(
        &mut self,
        id: LayerId,
        mut data: TextData,
        mut frame: FrameData,
        transform: Transform,
        label: &'static str,
        live: bool,
    ) -> Result<(), String> {
        data.sanitize();
        frame.sanitize();
        let pixels = self.text_picture(id, &data, &frame)?;
        if live {
            if self.tp_edit.as_ref().is_none_or(|e| e.layer != id) {
                self.tp_edit = self.snapshot_text(id);
            }
            self.put_text_state(id, data, frame, pixels, transform);
        } else {
            self.exec(SetText::edit_framed(id, data, frame, pixels, transform).labelled(label));
        }
        Ok(())
    }

    fn snapshot_text(&self, id: LayerId) -> Option<PathEdit> {
        let (frame, data) = self.doc.text_part(id)?;
        Some(PathEdit {
            layer: id,
            data,
            frame,
            pixels: self.doc.pixels(id)?.clone(),
            transform: self.doc.layer(id)?.transform,
        })
    }

    /// Ends a live edit: what the layer holds now becomes ONE undo step.
    pub fn finish_path_edit(&mut self) {
        let Some(before) = self.tp_edit.take() else {
            return;
        };
        let id = before.layer;
        let Some(now) = self.snapshot_text(id) else {
            return;
        };
        if now.data == before.data
            && now.frame == before.frame
            && same_transform(now.transform, before.transform)
        {
            return;
        }
        self.put_text_state(
            id,
            before.data,
            before.frame,
            before.pixels,
            before.transform,
        );
        self.exec(
            SetText::edit_framed(id, now.data, now.frame, now.pixels, now.transform)
                .labelled("Text path settings"),
        );
    }

    /// The text layer to work on: it must be an unlocked text frame that is not linked.
    fn path_target(&mut self, id: LayerId) -> Result<LayerId, String> {
        let id = self
            .settle_frame(id)
            .ok_or_else(|| "Select a text layer first".to_string())?;
        if self.doc.layer(id).is_some_and(|l| l.locked) {
            return Err("The text layer is locked".into());
        }
        if self.doc.chain_of(id).len() > 1 {
            return Err("This text frame is linked to others: unlink it first".into());
        }
        Ok(id)
    }

    /// Makes the text on layer `text` run along the shape layer `shape`.
    pub fn attach_text_path(
        &mut self,
        text: LayerId,
        shape: LayerId,
        opts: PathOptions,
    ) -> Result<(), String> {
        let text = self.path_target(text)?;
        if text == shape || !self.is_text_shape(shape) {
            return Err(
                "Pick a shape layer (a rectangle, ellipse, pen path ...) to run along".into(),
            );
        }
        let (frame, mut data) = self
            .doc
            .text_part(text)
            .ok_or_else(|| "Select a text layer first".to_string())?;
        let mut base = data.path.clone().unwrap_or_default();
        if let Some(v) = opts.start {
            base.start = v;
        }
        if let Some(v) = opts.side {
            base.side = v;
        }
        if let Some(v) = opts.align {
            base.align = v;
        }
        if let Some(v) = opts.spacing {
            base.spacing = v;
        }
        if let Some(v) = opts.flip {
            base.flip = v;
        }
        data.path = None;
        let (spec, transform) = self
            .path_for(shape, &data, Some(&base))
            .ok_or_else(|| "That shape has no line to run along".to_string())?;
        data.path = Some(spec);
        if data.path.as_mut().is_some_and(|p| !p.sanitize()) {
            return Err("That shape has no line to run along".into());
        }
        let outlines = self.shape_outlines(shape).map_or(0, |o| o.len());
        self.commit_text_state(text, data, frame, transform, "Text on path", false)?;
        if outlines > 1 {
            self.message = Some(format!(
                "The shape has {outlines} outlines; the text follows the longest one"
            ));
        }
        Ok(())
    }

    /// Changes the settings of a text that already runs along a path. `live` is for sliders.
    pub fn set_text_path(
        &mut self,
        text: LayerId,
        live: bool,
        change: impl FnOnce(&mut TextPathSpec),
    ) -> Result<(), String> {
        let (frame, mut data) = self
            .doc
            .text_part(text)
            .ok_or_else(|| "Select a text layer first".to_string())?;
        let Some(p) = data.path.as_mut() else {
            return Err("This text does not run along a path".into());
        };
        change(p);
        let transform = self
            .doc
            .layer(text)
            .map_or(Transform::IDENTITY, |l| l.transform);
        self.commit_text_state(text, data, frame, transform, "Text path settings", live)
    }

    /// Lets the text go straight again; it keeps its place.
    pub fn detach_text_path(&mut self, text: LayerId) -> Result<(), String> {
        let text = self.path_target(text)?;
        let (frame, mut data) = self
            .doc
            .text_part(text)
            .ok_or_else(|| "Select a text layer first".to_string())?;
        if data.path.take().is_none() {
            return Err("This text does not run along a path".into());
        }
        let transform = self
            .doc
            .layer(text)
            .map_or(Transform::IDENTITY, |l| l.transform);
        self.commit_text_state(text, data, frame, transform, "Detach text from path", false)
    }

    /// Pours the text of layer `text` into the shape layer `shape`: the frame takes the box of
    /// the shape and the text is laid out inside its outline.
    pub fn fit_text_to_shape(&mut self, text: LayerId, shape: LayerId) -> Result<(), String> {
        let text = self.path_target(text)?;
        if text == shape || !self.is_text_shape(shape) {
            return Err("Pick a shape layer to pour the text into".into());
        }
        let (mut frame, mut data) = self
            .doc
            .text_part(text)
            .ok_or_else(|| "Select a text layer first".to_string())?;
        let (region, (w, h), transform) = self
            .shape_for(shape, &data)
            .ok_or_else(|| "That shape has no inside".to_string())?;
        if region.polygons.is_empty() {
            return Err("That shape has no inside (it needs a closed outline)".into());
        }
        frame.auto_size = false;
        frame.width = w;
        frame.height = h;
        frame.shape = Some(region);
        // A text cannot both follow a line and fill a shape.
        data.path = None;
        data.box_width = None;
        self.commit_text_state(text, data, frame, transform, "Text in shape", false)
    }

    /// Lets the text fill its whole frame again.
    pub fn release_text_shape(&mut self, text: LayerId) -> Result<(), String> {
        let text = self.path_target(text)?;
        let (mut frame, data) = self
            .doc
            .text_part(text)
            .ok_or_else(|| "Select a text layer first".to_string())?;
        if frame.shape.take().is_none() {
            return Err("This text is not poured into a shape".into());
        }
        let transform = self
            .doc
            .layer(text)
            .map_or(Transform::IDENTITY, |l| l.transform);
        self.commit_text_state(
            text,
            data,
            frame,
            transform,
            "Release text from shape",
            false,
        )
    }

    /// Keeps texts that follow a shape in step with it: after the shape moved, was edited or
    /// transformed (also by an undo) the outline copy, the position and the picture are made
    /// again. Not an undo step: the pictures are derived from the shape.
    pub fn resync_path_text(&mut self) {
        if !self.has_document || self.text_session.is_some() || self.tp_edit.is_some() {
            return;
        }
        let key = (self.epoch, self.doc.revision());
        if self.path_synced == Some(key) {
            return;
        }
        let followers: Vec<LayerId> = self
            .doc
            .walk()
            .into_iter()
            .filter(|&id| {
                self.doc
                    .text(id)
                    .is_some_and(|t| t.path.as_ref().is_some_and(|p| p.layer.is_some()))
                    || self
                        .doc
                        .frame(id)
                        .is_some_and(|f| f.shape.as_ref().is_some_and(|s| s.layer.is_some()))
            })
            .collect();
        for id in followers {
            let Some((mut frame, mut data)) = self.doc.text_part(id) else {
                continue;
            };
            let Some(current) = self.doc.layer(id).map(|l| l.transform) else {
                continue;
            };
            let mut transform = current;
            let mut changed = false;
            if let Some(old) = data.path.clone()
                && let Some(shape) = old.layer.filter(|&s| self.is_text_shape(s))
                && let Some((mut spec, t)) = self.path_for(shape, &data, Some(&old))
                && spec.sanitize()
                && (!near(&spec.points, &old.points)
                    || spec.closed != old.closed
                    || !same_transform(t, current))
            {
                data.path = Some(spec);
                transform = t;
                changed = true;
            }
            if let Some(old) = frame.shape.clone()
                && let Some(shape) = old.layer.filter(|&s| self.is_text_shape(s))
                && let Some((region, (w, h), t)) = self.shape_for(shape, &data)
                && (region != old
                    || (frame.width - w).abs() > SAME
                    || (frame.height - h).abs() > SAME
                    || !same_transform(t, current))
            {
                frame.shape = Some(region);
                frame.width = w;
                frame.height = h;
                transform = t;
                changed = true;
            }
            if !changed {
                continue;
            }
            data.sanitize();
            frame.sanitize();
            match self.text_picture(id, &data, &frame) {
                Ok(img) => self.put_text_state(id, data, frame, img, transform),
                // Fonts still loading: try again next frame.
                Err(_) => return,
            }
        }
        self.path_synced = Some((self.epoch, self.doc.revision()));
    }

    /// Opens the Text on Path window.
    pub fn open_text_path(&mut self) {
        self.tp_open = true;
    }

    /// The text layer the window works on: the selected one, when it is text.
    fn path_window_target(&self) -> Option<LayerId> {
        self.selected.filter(|&id| self.doc.text(id).is_some())
    }

    /// Menu helper: attaches the selected text to the selected shape (select both).
    pub fn attach_selected_text_to_selected_shape(&mut self) {
        self.text_on_selected_path();
    }

    /// Text on Path with whatever is selected, never silently doing nothing: a text and a line
    /// or shape together = the text runs along it (one undo step); a line or shape alone (drawn
    /// with the Pencil, Pen or Shape tool, open or closed) = new text is started on it, typed at
    /// once with the Text on Path tool (one undo step when it is finished); a text alone or
    /// nothing = a message that says what is missing.
    pub fn text_on_selected_path(&mut self) {
        let sel = self.selection();
        let text = sel.iter().copied().find(|&i| self.doc.text(i).is_some());
        let shape = sel
            .iter()
            .rev()
            .copied()
            .find(|&i| Some(i) != text && self.is_text_shape(i));
        let result = match (text, shape) {
            (Some(text), Some(shape)) => self
                .attach_text_path(text, shape, PathOptions::default())
                .map(|()| {
                    if self.message.is_none() {
                        self.message = Some("The text now runs along the path".into());
                    }
                }),
            (None, Some(shape)) => self.write_text_on_path(shape),
            (Some(_), None) => Err(TEXT_ONLY.into()),
            (None, None) => Err(NOTHING.into()),
        };
        if let Err(e) = result {
            self.message = Some(e);
        }
    }

    /// Starts new text on the line of `shape` (its longest outline, from its start), with the
    /// Text on Path tool, ready to type.
    pub fn write_text_on_path(&mut self, shape: LayerId) -> Result<(), String> {
        if !self.is_text_shape(shape) {
            return Err(NOTHING.into());
        }
        let (closed, line) = self
            .shape_outlines(shape)
            .and_then(|o| {
                o.into_iter()
                    .max_by(|a, b| length(&a.1).total_cmp(&length(&b.1)))
            })
            .ok_or_else(|| "That shape has no line to run along".to_string())?;
        let at = line[0];
        let hit = crate::pathtool::PathHit {
            shape,
            at,
            frac: 0.0,
            line,
            closed,
        };
        if self
            .persona_tools(self.persona)
            .contains(&crate::persona::Tool::TextOnPath)
        {
            self.tool = crate::persona::Tool::TextOnPath;
        }
        self.begin_path_text(&hit)?;
        self.message = Some("Type the text along the path; Esc finishes it".into());
        Ok(())
    }

    /// Menu helper: pours the selected text into the selected shape.
    pub fn fit_selected_text_to_selected_shape(&mut self) {
        let sel = self.selection();
        let text = sel.iter().copied().find(|&i| self.doc.text(i).is_some());
        let shape = sel.iter().copied().find(|&i| self.is_text_shape(i));
        let (Some(text), Some(shape)) = (text, shape) else {
            self.message = Some(
                "Select a text layer and a shape layer together (Ctrl+click in the Layers panel)"
                    .into(),
            );
            return;
        };
        if let Err(e) = self.fit_text_to_shape(text, shape) {
            self.message = Some(e);
        }
    }
}

/// The "Text on path" entry beside the line options (dashes, dots, brush) of the Stroke and
/// Shape panels, for a selected shape. Returns whether it was clicked; the caller then calls
/// `Ui::text_on_selected_path` once it is done with the panel.
pub fn line_option(ui: &mut egui::Ui) -> bool {
    ui.selectable_label(false, "Text on path")
        .on_hover_text(
            "Write text along this line (select a text layer too to run that text along it)",
        )
        .named("Text on path")
        .clicked()
}

/// A drop-down of the shape layers; returns the one picked.
fn shape_picker(
    ui: &mut egui::Ui,
    shapes: &[(LayerId, String)],
    picked: &mut Option<LayerId>,
    label: &str,
) {
    let shown = picked
        .and_then(|p| shapes.iter().find(|s| s.0 == p))
        .map_or("Choose a shape", |s| s.1.as_str())
        .to_string();
    egui::ComboBox::from_id_salt(label)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (id, name) in shapes {
                ui.selectable_value(picked, Some(*id), name);
            }
        })
        .named(label);
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.tp_open {
        return;
    }
    let mut open = true;
    crate::dialogshell::floating(ctx, "Text on Path", "Text on Path")
        .default_width(320.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Text on Path", None, true) {
                open = false;
            }
            let Some(id) = app.path_window_target() else {
                // No text selected: offer to write new text on a selected line or shape.
                let shape = app
                    .selection()
                    .into_iter()
                    .rev()
                    .find(|&i| app.is_text_shape(i));
                match shape {
                    Some(shape) => {
                        let name = app
                            .doc
                            .layer(shape)
                            .map(|l| l.name.clone())
                            .unwrap_or_default();
                        ui.weak(format!(
                            "\"{name}\" is selected. Write new text along it, or also select a \
                             text layer to run that one along it."
                        ));
                        if ui.button("Write text along the selected path").clicked()
                            && let Err(e) = app.write_text_on_path(shape)
                        {
                            app.message = Some(e);
                        }
                    }
                    None => {
                        ui.weak(
                            "Select a path or shape (drawn with the Pencil, Pen or Shape tool) \
                             to write text along it, or a text layer to run it along a shape \
                             or pour it into one.",
                        );
                    }
                }
                return;
            };
            let (frame, data) = match app.doc.text_part(id) {
                Some(p) => p,
                None => return,
            };
            let shapes = app.text_shapes();
            ui.label(
                egui::RichText::new(
                    app.doc
                        .layer(id)
                        .map(|l| l.name.clone())
                        .unwrap_or_default(),
                )
                .strong(),
            );
            ui.separator();
            ui.label("Text on a path");
            let mut error: Option<String> = None;
            if let Some(p) = data.path.clone() {
                let from = p.layer.and_then(|l| app.doc.layer(l)).map_or(
                    "a shape that is gone (its outline is kept)".to_string(),
                    |l| format!("the shape \"{}\"", l.name),
                );
                ui.weak(format!("Runs along {from}. The text moves with the shape."));
                let mut start = p.start * 100.0;
                let r = ui
                    .add(crate::slider::Slider::new(&mut start, -100.0..=200.0).text("Start %"))
                    .named("Start along the path");
                let started = r.changed();
                let mut finished = r.drag_stopped() || (r.lost_focus() && !r.dragged());
                let mut side = p.side;
                egui::ComboBox::from_id_salt("tp_side")
                    .selected_text(match side {
                        PathSide::Above => "Above the path",
                        PathSide::Below => "Below the path",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut side, PathSide::Above, "Above the path");
                        ui.selectable_value(&mut side, PathSide::Below, "Below the path");
                    })
                    .named("Side of the path");
                let mut align = p.align;
                egui::ComboBox::from_id_salt("tp_align")
                    .selected_text(match align {
                        PathAlign::Start => "Starts at the offset",
                        PathAlign::Centre => "Centred on the offset",
                        PathAlign::End => "Ends at the offset",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut align, PathAlign::Start, "Starts at the offset");
                        ui.selectable_value(&mut align, PathAlign::Centre, "Centred on the offset");
                        ui.selectable_value(&mut align, PathAlign::End, "Ends at the offset");
                    })
                    .named("Alignment along the path");
                let mut spacing = p.spacing;
                let r = ui
                    .add(
                        crate::slider::Slider::new(&mut spacing, -20.0..=100.0)
                            .text("Letter space"),
                    )
                    .named("Extra letter space on the path");
                let spaced = r.changed();
                finished |= r.drag_stopped() || (r.lost_focus() && !r.dragged());
                let mut flip = p.flip;
                ui.checkbox(&mut flip, "Run backwards")
                    .named("Run backwards along the path");
                let discrete = side != p.side || align != p.align || flip != p.flip;
                if started || spaced || discrete {
                    let r = app.set_text_path(id, !discrete, |q| {
                        q.start = start / 100.0;
                        q.side = side;
                        q.align = align;
                        q.spacing = spacing;
                        q.flip = flip;
                    });
                    if let Err(e) = r {
                        error = Some(e);
                    }
                    if discrete {
                        app.finish_path_edit();
                    }
                }
                if finished {
                    app.finish_path_edit();
                }
                if ui.button("Detach from path").clicked()
                    && let Err(e) = app.detach_text_path(id)
                {
                    error = Some(e);
                }
                if let Some(p) = &p.layer.filter(|l| app.doc.layer(*l).is_some())
                    && ui.button("Select the shape").clicked()
                {
                    app.select_only(*p);
                }
            } else {
                ui.weak("Pick a shape; the letters follow its outline.");
                let mut picked = app.tp_pick;
                shape_picker(ui, &shapes, &mut picked, "Shape to run along");
                app.tp_pick = picked;
                if ui
                    .add_enabled(picked.is_some(), egui::Button::new("Run along this shape"))
                    .clicked()
                    && let Some(s) = picked
                    && let Err(e) = app.attach_text_path(id, s, PathOptions::default())
                {
                    error = Some(e);
                }
            }
            ui.separator();
            ui.label("Text in a shape");
            if let Some(s) = &frame.shape {
                let from = s.layer.and_then(|l| app.doc.layer(l)).map_or(
                    "a shape that is gone (its outline is kept)".to_string(),
                    |l| format!("the shape \"{}\"", l.name),
                );
                ui.weak(format!("Poured into {from}. Text outside it is not shown."));
                if ui.button("Release from shape").clicked()
                    && let Err(e) = app.release_text_shape(id)
                {
                    error = Some(e);
                }
            } else {
                ui.weak("Pick a closed shape; the text fills its inside.");
                let mut picked = app.tp_pick_fill;
                shape_picker(ui, &shapes, &mut picked, "Shape to fill");
                app.tp_pick_fill = picked;
                if ui
                    .add_enabled(picked.is_some(), egui::Button::new("Pour into this shape"))
                    .clicked()
                    && let Some(s) = picked
                    && let Err(e) = app.fit_text_to_shape(id, s)
                {
                    error = Some(e);
                }
            }
            if let Some(e) = error {
                app.message = Some(e);
            }
        });
    app.tp_open = open;
    if !open {
        app.finish_path_edit();
    }
}

/// A document with a text layer and an ellipse, the text selected and the window open (for the
/// accessibility tests of the windows).
#[cfg(test)]
pub fn open_for_test(app: &mut Ui, attached: bool) {
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    app.set_fonts(lib);
    app.settings.agents_enabled = true;
    app.settings.agents_groups = crate::api::ALL_GROUPS;
    let shape = app
        .api_dispatch(
            "shape_add",
            serde_json::json!({"kind": "ellipse", "rect": [50, 50, 200, 120]}),
        )
        .unwrap();
    let text = app
        .api_dispatch(
            "text_add",
            serde_json::json!({"text": "Hello", "font": "DejaVu Sans"}),
        )
        .unwrap();
    let id = LayerId(text.value["layer"].as_u64().unwrap() as u32);
    if attached {
        let s = LayerId(shape.value["layer"].as_u64().unwrap() as u32);
        app.attach_text_path(id, s, PathOptions::default()).unwrap();
    }
    app.select_only(id);
    app.tp_open = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(app: &mut Ui) -> (LayerId, LayerId) {
        open_for_test(app, true);
        let text = app.selected.unwrap();
        let shape = app.text_shapes().last().unwrap().0;
        (text, shape)
    }

    #[test]
    fn dragging_a_setting_is_one_undo_step() {
        let mut app = Ui::demo();
        let (text, _) = ids(&mut app);
        let steps = app.history.len();
        for v in [0.1, 0.2, 0.3, 0.4] {
            app.set_text_path(text, true, |p| p.start = v).unwrap();
        }
        assert_eq!(app.history.len(), steps, "live edits are not steps");
        assert!((app.doc.text(text).unwrap().path.as_ref().unwrap().start - 0.4).abs() < 1e-6);
        app.finish_path_edit();
        assert_eq!(app.history.len(), steps + 1);
        app.undo();
        assert!(
            app.doc
                .text(text)
                .unwrap()
                .path
                .as_ref()
                .unwrap()
                .start
                .abs()
                < 1e-6
        );
        app.redo();
        assert!((app.doc.text(text).unwrap().path.as_ref().unwrap().start - 0.4).abs() < 1e-6);
    }

    #[test]
    fn a_deleted_shape_leaves_the_text_on_its_copy_of_the_outline() {
        let mut app = Ui::demo();
        let (text, shape) = ids(&mut app);
        let points = app.doc.text(text).unwrap().path.clone().unwrap().points;
        app.exec(nvp_core::RemoveLayer::new(shape));
        app.resync_wrapped_text();
        let after = app.doc.text(text).unwrap().path.clone().unwrap();
        assert_eq!(after.points, points);
        assert_eq!(after.layer, Some(shape), "the link stays, the copy is used");
    }

    #[test]
    fn the_text_snaps_back_to_its_shape_when_moved_by_hand() {
        let mut app = Ui::demo();
        let (text, _) = ids(&mut app);
        let home = app.doc.layer(text).unwrap().transform;
        app.doc.layer_mut(text).unwrap().transform = Transform::translate(500.0, 500.0);
        app.resync_wrapped_text();
        assert!(same_transform(app.doc.layer(text).unwrap().transform, home));
    }

    #[test]
    fn linked_or_locked_texts_are_refused() {
        let mut app = Ui::demo();
        let (text, shape) = ids(&mut app);
        app.detach_text_path(text).unwrap();
        app.doc.layer_mut(text).unwrap().locked = true;
        assert!(
            app.attach_text_path(text, shape, PathOptions::default())
                .is_err()
        );
        assert!(
            app.attach_text_path(shape, shape, PathOptions::default())
                .is_err()
        );
    }

    /// A document with the test font, nothing selected.
    fn with_fonts() -> Ui {
        let mut app = Ui::new();
        app.doc = nvp_core::Document::new(600, 400, 72.0);
        app.has_document = true;
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        app.set_fonts(lib);
        app.persona = crate::persona::Persona::Vector;
        app.tool = crate::persona::Tool::Move;
        app.settings.agents_enabled = true;
        app.settings.agents_groups = crate::api::ALL_GROUPS;
        app
    }

    /// The kinds of line a person draws: a Pencil stroke (fitted curve, open and closed), a
    /// Pen path of corners, a Pencil stroke made with pen pressure (a filled outline), a
    /// rectangle from the Shape tool.
    fn lines() -> Vec<(&'static str, nvp_core::SubPath)> {
        let wave: Vec<(f32, f32)> = (0..60)
            .map(|i| {
                let x = 40.0 + i as f32 * 8.0;
                (x, 200.0 + 40.0 * (x / 50.0).sin())
            })
            .collect();
        let ring: Vec<(f32, f32)> = (0..=48)
            .map(|i| {
                let a = i as f32 / 48.0 * std::f32::consts::TAU;
                (300.0 + 120.0 * a.cos(), 200.0 + 80.0 * a.sin())
            })
            .collect();
        let mut ring_nodes = nvp_vector::fit_curve(&ring, 0.6);
        ring_nodes.pop();
        let half = vec![6.0; wave.len()];
        let pressed = nvp_vector::variable_width_outline(&wave, &half);
        vec![
            (
                "Pencil",
                nvp_core::SubPath {
                    nodes: nvp_vector::fit_curve(&wave, 0.6),
                    closed: false,
                },
            ),
            (
                "Pencil closed",
                nvp_core::SubPath {
                    nodes: ring_nodes,
                    closed: true,
                },
            ),
            (
                "Pen",
                nvp_core::SubPath {
                    nodes: [(50.0, 300.0), (200.0, 120.0), (420.0, 320.0)]
                        .iter()
                        .map(|&(x, y)| nvp_core::Node::corner(x, y))
                        .collect(),
                    closed: false,
                },
            ),
            (
                "Pencil pressure",
                nvp_core::SubPath {
                    nodes: nvp_vector::fit_curve(&pressed, 0.6),
                    closed: true,
                },
            ),
            ("Rectangle", nvp_vector::rectangle(60.0, 60.0, 500.0, 300.0)),
        ]
    }

    #[test]
    fn a_selected_line_alone_starts_new_text_along_it_as_one_undo_step() {
        for (name, path) in lines() {
            let mut app = with_fonts();
            app.add_shape(name, vec![path]);
            let shape = app.selected.expect("the line is selected");
            app.history = nvp_core::History::new();
            app.text_on_selected_path();
            assert!(
                app.text_session.is_some(),
                "{name}: typing starts at once ({:?})",
                app.message
            );
            assert_eq!(app.tool, crate::persona::Tool::TextOnPath, "{name}");
            app.text_edit(crate::textui::EditOp::Insert("Along the line".into()));
            app.finish_text(true);
            assert_eq!(app.history.len(), 1, "{name}: one undo step");
            let text = app.selected.expect("the text is selected");
            let t = app.doc.text(text).expect("a text layer");
            assert_eq!(t.text, "Along the line");
            let p = t.path.as_ref().expect("on the path");
            assert_eq!(p.layer, Some(shape), "{name}");
            let drawn = app
                .doc
                .pixels(text)
                .is_some_and(|px| px.content_bounds().is_some());
            assert!(drawn, "{name}: the letters show");
            app.undo();
            assert!(app.doc.text(text).is_none(), "{name}");
        }
    }

    #[test]
    fn a_text_and_a_line_selected_together_run_along_it_in_one_step() {
        for (name, path) in lines() {
            let mut app = with_fonts();
            app.add_shape(name, vec![path]);
            let shape = app.selected.unwrap();
            let r = app
                .api_dispatch(
                    "text_add",
                    serde_json::json!({"text": "Hello", "font": "DejaVu Sans"}),
                )
                .unwrap();
            let text = LayerId(r.value["layer"].as_u64().unwrap() as u32);
            app.select_only(text);
            app.toggle_selected(shape);
            let steps = app.history.len();
            app.text_on_selected_path();
            assert_eq!(app.history.len(), steps + 1, "{name}: {:?}", app.message);
            let p = app.doc.text(text).and_then(|t| t.path.clone());
            assert_eq!(p.and_then(|p| p.layer), Some(shape), "{name}");
        }
    }

    #[test]
    fn a_text_alone_or_nothing_says_what_is_missing() {
        let mut app = with_fonts();
        app.text_on_selected_path();
        let m = app.message.take().expect("a message");
        assert!(m.contains("Pencil, Pen or Shape"), "{m}");
        let r = app
            .api_dispatch("text_add", serde_json::json!({"text": "Hi"}))
            .unwrap();
        let text = LayerId(r.value["layer"].as_u64().unwrap() as u32);
        app.select_only(text);
        let steps = app.history.len();
        app.text_on_selected_path();
        let m = app.message.take().expect("a message");
        assert!(m.contains("needs a line"), "{m}");
        assert_eq!(app.history.len(), steps, "nothing changed");
        assert!(app.text_session.is_none());
    }
}
