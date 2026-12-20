//! The Eyedropper tool: click the canvas to take a colour from the picture.
//!
//! "All layers" reads the composited picture on the GPU (only the few pixels around the pointer,
//! see `VecpixelApp::run_eyedropper`); "Current layer" reads the selected layer's own pixels on the
//! CPU. A drag keeps sampling until the mouse is released. Sampling more than one pixel averages
//! in linear light, weighted by alpha.

use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Stroke};
use nvp_core::{Paint, StrokeStyle};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// How many pixels around the pointer are averaged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SampleSize {
    #[default]
    Point,
    Avg3,
    Avg5,
    Avg11,
    Avg31,
    Avg51,
    Avg101,
}

impl SampleSize {
    pub const ALL: [SampleSize; 7] = [
        SampleSize::Point,
        SampleSize::Avg3,
        SampleSize::Avg5,
        SampleSize::Avg11,
        SampleSize::Avg31,
        SampleSize::Avg51,
        SampleSize::Avg101,
    ];

    /// The side of the square that is averaged, in pixels.
    pub fn side(self) -> u32 {
        match self {
            SampleSize::Point => 1,
            SampleSize::Avg3 => 3,
            SampleSize::Avg5 => 5,
            SampleSize::Avg11 => 11,
            SampleSize::Avg31 => 31,
            SampleSize::Avg51 => 51,
            SampleSize::Avg101 => 101,
        }
    }

    pub fn label(self) -> String {
        match self {
            SampleSize::Point => "Point".into(),
            s => format!("{0} x {0} average", s.side()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SampleFrom {
    /// What you see: all visible layers together.
    #[default]
    AllLayers,
    /// Only the selected layer's own pixels.
    CurrentLayer,
}

/// What the picked colour is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PickTarget {
    /// The paint colour (brush, fill bucket, ...).
    #[default]
    Paint,
    /// The fill of the selected shapes.
    Fill,
    /// The outline of the selected shapes.
    Stroke,
}

impl PickTarget {
    pub const ALL: [PickTarget; 3] = [PickTarget::Paint, PickTarget::Fill, PickTarget::Stroke];

    pub fn label(self) -> &'static str {
        match self {
            PickTarget::Paint => "Paint colour",
            PickTarget::Fill => "Fill of selected shapes",
            PickTarget::Stroke => "Outline of selected shapes",
        }
    }
}

/// Cells (per side) of the magnifier. Odd, so one cell is the pixel under the pointer.
pub const LOUPE_CELLS: u32 = 15;
/// How many picked colours the strip in the options bar remembers.
const RECENT: usize = 12;

/// A sample waiting for the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickRequest {
    pub x: i32,
    pub y: i32,
    /// The mouse is down (or just went up): use the colour. Otherwise it is only a preview.
    pub commit: bool,
    /// The mouse has just been let go (or it was a plain click): the colour is final, so it
    /// goes into the strip of recent colours (and Swatches, when collecting).
    pub finished: bool,
    /// Shift was held: also keep the colour in Swatches.
    pub keep: bool,
    /// The magnifier needs the cells around the pixel too.
    pub want_grid: bool,
}

/// What a sample found: the (averaged) colour, and the pixels around it for the magnifier.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// sRGB, straight alpha.
    pub colour: [u8; 4],
    /// `LOUPE_CELLS` x `LOUPE_CELLS` pixels centred on the pointer, row by row (empty when the
    /// magnifier was not asked for). Spots outside the picture are transparent.
    pub grid: Vec<[u8; 4]>,
}

impl Sample {
    /// A sample without magnifier cells.
    #[cfg(test)]
    pub fn flat(colour: [u8; 4]) -> Self {
        Self {
            colour,
            grid: Vec::new(),
        }
    }

    /// Builds a sample from the composited pixels in `region` (x, y, w, h of the canvas; linear
    /// light, straight alpha) around the pixel (`cx`, `cy`). The square is averaged in the
    /// document's blend space `space` (encoded values in an sRGB-blended document).
    pub fn from_region(
        region: (u32, u32, u32, u32),
        pixels: &[[f32; 4]],
        (cx, cy): (i32, i32),
        side: u32,
        want_grid: bool,
        space: nvp_core::BlendSpace,
    ) -> Option<Self> {
        let (rx, ry, rw, rh) = region;
        let at = |x: i64, y: i64| -> Option<[f32; 4]> {
            let (lx, ly) = (x - i64::from(rx), y - i64::from(ry));
            (lx >= 0 && ly >= 0 && lx < i64::from(rw) && ly < i64::from(rh))
                .then(|| pixels[(ly as usize) * rw as usize + lx as usize])
        };
        let r = i64::from(side / 2);
        let (cx, cy) = (i64::from(cx), i64::from(cy));
        let window = (cy - r..=cy + r)
            .flat_map(|y| (cx - r..=cx + r).map(move |x| (x, y)))
            .filter_map(|(x, y)| at(x, y));
        let colour = nvp_color::average_in(window, space).map(nvp_color::linear_to_rgba8)?;
        let grid = if want_grid {
            let h = i64::from(LOUPE_CELLS / 2);
            (cy - h..=cy + h)
                .flat_map(|y| (cx - h..=cx + h).map(move |x| (x, y)))
                .map(|(x, y)| at(x, y).map_or([0; 4], nvp_color::linear_to_rgba8))
                .collect()
        } else {
            Vec::new()
        };
        Some(Self { colour, grid })
    }
}

/// A one-off pick started from a colour control (see `Eyedropper::panel_pick`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelPick {
    /// The tool to go back to once the colour is picked (or Esc cancels).
    pub back_to: crate::persona::Tool,
    /// Which colour of the panel the pick sets.
    pub target: crate::colorui::ColorTarget,
}

pub struct Eyedropper {
    pub size: SampleSize,
    pub from: SampleFrom,
    pub target: PickTarget,
    pub request: Option<PickRequest>,
    /// What is under the pointer, for the preview and the magnifier.
    pub hover: Option<Sample>,
    /// Show the magnifier next to the pointer.
    pub loupe: bool,
    /// Every pick is also saved in Swatches.
    pub collect: bool,
    /// The colours picked lately, newest first.
    pub recent: Vec<[u8; 3]>,
    /// The dropper was started from the Colour panel (or another colour control): the next
    /// finished pick goes to the panel's fill or stroke (the selected shapes, else the colour of
    /// the next shape and the paint colour), and the tool that was active before comes back.
    pub panel_pick: Option<PanelPick>,
    /// The dropper was started from a text colour control (the Text window or the Text tool's
    /// options bar): the Text tool stays, the canvas picks instead of placing the caret, and the
    /// next finished pick colours the selected letters (or all of the text).
    pub text_pick: bool,
    last_pixel: Option<(i32, i32)>,
    last_hover: Option<Instant>,
}

impl Default for Eyedropper {
    fn default() -> Self {
        Self {
            size: SampleSize::default(),
            from: SampleFrom::default(),
            target: PickTarget::default(),
            request: None,
            hover: None,
            loupe: true,
            collect: false,
            recent: Vec::new(),
            panel_pick: None,
            text_pick: false,
            last_pixel: None,
            last_hover: None,
        }
    }
}

/// The pixel under a screen position, if it is on the canvas.
fn canvas_pixel(app: &Ui, xf: Xf, pos: Pos2) -> Option<(i32, i32)> {
    let (x, y) = xf.to_doc(pos);
    let (w, h) = app.doc.canvas_size();
    let (px, py) = (x.floor() as i32, y.floor() as i32);
    (px >= 0 && py >= 0 && px < w as i32 && py < h as i32).then_some((px, py))
}

impl Ui {
    /// The pixel of the selected layer that sits at canvas pixel (`x`, `y`), if the layer's
    /// picture reaches there.
    fn layer_pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        let id = self.selected?;
        let img = self.doc.picture(id)?;
        let inv = self.doc.effective_transform(id).inverse()?;
        let (lx, ly) = inv.apply((x as f32 + 0.5, y as f32 + 0.5));
        let (lx, ly) = (lx.floor() as i64, ly.floor() as i64);
        (lx >= 0 && ly >= 0 && lx < i64::from(img.width()) && ly < i64::from(img.height()))
            .then(|| img.pixel(lx as u32, ly as u32))
    }

    /// The colour of the selected layer's own pixels around canvas pixel (`x`, `y`).
    pub fn sample_layer(&self, x: i32, y: i32, size: SampleSize) -> Option<[u8; 4]> {
        let id = self.selected?;
        let img = self.doc.picture(id)?;
        let inv = self.doc.effective_transform(id).inverse()?;
        let (lx, ly) = inv.apply((x as f32 + 0.5, y as f32 + 0.5));
        let (cx, cy) = (lx.floor() as i64, ly.floor() as i64);
        let r = i64::from(size.side() / 2);
        let (w, h) = (i64::from(img.width()), i64::from(img.height()));
        if cx < 0 || cy < 0 || cx >= w || cy >= h {
            return None; // the pointer is outside this layer's picture
        }
        let mut pixels = Vec::new();
        for py in (cy - r).max(0)..=(cy + r).min(h - 1) {
            for px in (cx - r).max(0)..=(cx + r).min(w - 1) {
                pixels.push(img.pixel(px as u32, py as u32));
            }
        }
        nvp_color::average_rgba8_in(pixels, self.doc.blend_space())
    }

    /// A sample of the selected layer with the cells around it for the magnifier.
    fn sample_layer_full(&self, req: PickRequest, size: SampleSize) -> Option<Sample> {
        let colour = self.sample_layer(req.x, req.y, size)?;
        let grid = if req.want_grid {
            let h = (LOUPE_CELLS / 2) as i32;
            (-h..=h)
                .flat_map(|dy| (-h..=h).map(move |dx| (dx, dy)))
                .map(|(dx, dy)| self.layer_pixel(req.x + dx, req.y + dy).unwrap_or([0; 4]))
                .collect()
        } else {
            Vec::new()
        };
        Some(Sample { colour, grid })
    }

    /// A colour has been sampled. A preview only updates the readout; a pick is also used.
    pub fn eyedropper_result(&mut self, req: PickRequest, sample: Option<Sample>) {
        if !req.commit {
            self.eyedropper.hover = sample;
            return;
        }
        let Some(sample) = sample.filter(|s| s.colour[3] > 0) else {
            if req.finished {
                self.message = Some("That spot is transparent: there is no colour to pick".into());
            }
            return;
        };
        let c = sample.colour;
        self.eyedropper.hover = Some(sample);
        self.use_picked(c, req.finished);
        if req.finished {
            self.remember_pick(c, req.keep);
        }
    }

    /// Puts a final pick in the strip of recent colours, and in Swatches when asked to.
    fn remember_pick(&mut self, c: [u8; 4], keep: bool) {
        let rgb = [c[0], c[1], c[2]];
        let recent = &mut self.eyedropper.recent;
        recent.retain(|&x| x != rgb);
        recent.insert(0, rgb);
        recent.truncate(RECENT);
        if keep || self.eyedropper.collect {
            self.keep_in_swatches(rgb);
        }
    }

    /// Saves a colour in Swatches and says so.
    pub fn keep_in_swatches(&mut self, rgb: [u8; 3]) {
        let code = hex([rgb[0], rgb[1], rgb[2], 255]);
        let name = self.swatches.active().name.clone();
        self.message = Some(if self.swatches.add(rgb) {
            format!(
                "{code} saved in the palette {name} ({} colours)",
                self.swatches.colors().len()
            )
        } else {
            format!("{code} is already in the palette {name}")
        });
    }

    /// Starts a one-off pick for the Colour panel's `target`: the Eyedropper tool comes up, the
    /// first finished pick sets that colour, and the tool before it comes back.
    pub fn start_panel_pick(&mut self, target: crate::colorui::ColorTarget) {
        use crate::persona::Tool;
        let back_to = match self.eyedropper.panel_pick {
            // A second press of the button while picking keeps the tool to return to.
            Some(p) if self.tool == Tool::Eyedropper => p.back_to,
            _ if self.tool == Tool::Eyedropper => Tool::Move,
            _ => self.tool,
        };
        self.eyedropper.panel_pick = Some(PanelPick { back_to, target });
        self.tool = Tool::Eyedropper;
        self.message = Some("Click the picture to pick a colour (Esc cancels)".into());
    }

    /// Ends a one-off pick of the Colour panel without a colour: the tool before comes back.
    /// Returns whether one was running.
    pub fn cancel_panel_pick(&mut self) -> bool {
        let Some(p) = self.eyedropper.panel_pick.take() else {
            return false;
        };
        if self.tool == crate::persona::Tool::Eyedropper {
            self.tool = p.back_to;
        }
        true
    }

    /// Drops a one-off pick whose tool was changed some other way (a tool key, the column).
    pub fn forget_stale_panel_pick(&mut self) {
        if self.tool != crate::persona::Tool::Eyedropper {
            self.eyedropper.panel_pick = None;
        }
        if self.eyedropper.text_pick
            && self
                .text_colour_now()
                .is_none_or(|_| self.tool != crate::persona::Tool::Text)
        {
            self.eyedropper.text_pick = false;
        }
    }

    /// Starts a one-off pick for the text colour: the Text tool and the text being edited stay,
    /// the next click on the picture gives its colour to the selected letters (or all of the
    /// text, or the selected text layer) as one undo step, and typing goes on afterwards.
    pub fn start_text_pick(&mut self) {
        if self.text_colour_now().is_none() {
            return;
        }
        self.eyedropper.panel_pick = None;
        self.eyedropper.text_pick = true;
        self.tool = crate::persona::Tool::Text;
        self.message = Some("Click the picture to pick the text colour (Esc cancels)".into());
    }

    /// Ends a text colour pick without a colour. Returns whether one was running.
    pub fn cancel_text_pick(&mut self) -> bool {
        std::mem::take(&mut self.eyedropper.text_pick)
    }

    fn use_picked(&mut self, c: [u8; 4], finished: bool) {
        if self.eyedropper.text_pick {
            // Only the click itself counts: one undo step, and the text keeps its opacity.
            if !finished {
                return;
            }
            self.eyedropper.text_pick = false;
            let alpha = self.text_colour_now().map_or(255, |t| t[3]);
            self.end_text_colour();
            self.set_text_colour([c[0], c[1], c[2], alpha]);
            self.end_text_colour();
            return;
        }
        if let Some(p) = self.eyedropper.panel_pick {
            // A pick for the Colour panel: only the click itself counts (one undo step).
            if !finished {
                return;
            }
            self.eyedropper.panel_pick = None;
            // The panel keeps its own opacity: the picked colour only sets red, green, blue.
            let alpha = self.panel_colour(p.target)[3];
            self.set_panel_colour(p.target, [c[0], c[1], c[2], alpha]);
            self.finish_panel_colour([c[0], c[1], c[2]]);
            if self.tool == crate::persona::Tool::Eyedropper {
                self.tool = p.back_to;
            }
            return;
        }
        match self.eyedropper.target {
            PickTarget::Paint => self.brush.color = [c[0], c[1], c[2]],
            target => {
                let shapes = self.selected_shapes();
                if shapes.is_empty() {
                    self.message = Some("Select a shape first to give it this colour".into());
                    return;
                }
                let width = self.vector_style.width;
                self.apply_colour_to_shapes(&shapes, target == PickTarget::Fill, c, width);
            }
        }
    }
}

/// Mouse handling for the Eyedropper tool.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    let pos = ui.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()));
    let pixel = pos.and_then(|p| canvas_pixel(app, xf, p));
    let down = ui.input(|i| i.pointer.primary_down()) && response.is_pointer_button_down_on();
    let released = response.drag_stopped() || response.clicked();
    let shift = ui.input(|i| i.modifiers.shift);
    let (size, from) = (app.eyedropper.size, app.eyedropper.from);

    let Some((x, y)) = pixel else {
        app.eyedropper.hover = None;
        return;
    };
    // Paint colour follows the pointer while dragging; shapes are only changed by the click
    // itself (one undo step), never while the mouse is moving.
    let live = app.eyedropper.target == PickTarget::Paint
        && app.eyedropper.panel_pick.is_none()
        && !app.eyedropper.text_pick;
    let commit = if live { down || released } else { released };
    let moved = app.eyedropper.last_pixel != Some((x, y));
    let due = app
        .eyedropper
        .last_hover
        .is_none_or(|t| t.elapsed() > Duration::from_millis(70));
    if !(commit && (moved || released) || (!commit && moved && due)) {
        return;
    }
    app.eyedropper.last_pixel = Some((x, y));
    app.eyedropper.last_hover = Some(Instant::now());
    let req = PickRequest {
        x,
        y,
        commit,
        finished: released,
        keep: shift,
        want_grid: app.eyedropper.loupe,
    };
    match from {
        SampleFrom::CurrentLayer => {
            let sample = app.sample_layer_full(req, size);
            app.eyedropper_result(req, sample);
        }
        SampleFrom::AllLayers => app.eyedropper.request = Some(req),
    }
    ui.ctx().request_repaint();
}

const CELL: f32 = 9.0;

fn checker(painter: &egui::Painter, r: egui::Rect) {
    painter.rect_filled(r, 0.0, Color32::from_gray(70));
    let half = r.size() / 2.0;
    for (dx, dy) in [(0.0, 0.0), (half.x, half.y)] {
        painter.rect_filled(
            egui::Rect::from_min_size(r.min + egui::vec2(dx, dy), half),
            0.0,
            Color32::from_gray(110),
        );
    }
}

/// The magnifier (or a small colour chip, when the magnifier is off) next to the pointer.
pub fn draw(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf) {
    let (Some(sample), Some(pos)) = (&app.eyedropper.hover, ui.input(|i| i.pointer.hover_pos()))
    else {
        return;
    };
    let c = sample.colour;
    let n = LOUPE_CELLS as usize;
    if !app.eyedropper.loupe || sample.grid.len() != n * n {
        if c[3] > 0 {
            let centre = pos + egui::vec2(20.0, -20.0);
            painter.circle_filled(centre, 13.0, Color32::from_rgb(c[0], c[1], c[2]));
            painter.circle_stroke(centre, 13.0, Stroke::new(2.0, Color32::WHITE));
            painter.circle_stroke(centre, 14.5, Stroke::new(1.0, Color32::BLACK));
        }
        return;
    }
    // Which way the picture is turned does not matter: the cells are canvas pixels, shown
    // upright, so the loupe stays readable on a rotated view.
    let _ = xf;
    let side = CELL * n as f32;
    let area = painter.clip_rect();
    let mut min = pos + egui::vec2(26.0, 26.0);
    if min.x + side > area.right() {
        min.x = pos.x - 26.0 - side;
    }
    if min.y + side + 22.0 > area.bottom() {
        min.y = pos.y - 26.0 - side - 22.0;
    }
    let frame = egui::Rect::from_min_size(min, egui::vec2(side, side));
    painter.rect_filled(frame.expand(3.0), 3.0, Color32::from_gray(25));
    for (i, px) in sample.grid.iter().enumerate() {
        let (cx, cy) = ((i % n) as f32, (i / n) as f32);
        let r = egui::Rect::from_min_size(
            min + egui::vec2(cx * CELL, cy * CELL),
            egui::vec2(CELL, CELL),
        );
        if px[3] < 255 {
            checker(painter, r);
        }
        if px[3] > 0 {
            painter.rect_filled(
                r,
                0.0,
                Color32::from_rgba_unmultiplied(px[0], px[1], px[2], px[3]),
            );
        }
    }
    // The averaged area, then the pixel under the pointer.
    let area_cells = app.eyedropper.size.side().min(LOUPE_CELLS) as f32;
    if area_cells > 1.0 {
        let o = ((n as f32) - area_cells) / 2.0 * CELL;
        let r = egui::Rect::from_min_size(
            min + egui::vec2(o, o),
            egui::vec2(area_cells * CELL, area_cells * CELL),
        );
        painter.rect_stroke(
            r,
            0.0,
            Stroke::new(1.0, Color32::BLACK),
            egui::StrokeKind::Outside,
        );
        painter.rect_stroke(
            r,
            0.0,
            Stroke::new(1.0, Color32::WHITE),
            egui::StrokeKind::Middle,
        );
    }
    let mid = egui::Rect::from_min_size(
        min + egui::vec2((n / 2) as f32 * CELL, (n / 2) as f32 * CELL),
        egui::vec2(CELL, CELL),
    );
    painter.rect_stroke(
        mid,
        0.0,
        Stroke::new(1.0, Color32::BLACK),
        egui::StrokeKind::Outside,
    );
    painter.rect_stroke(
        mid,
        0.0,
        Stroke::new(1.0, Color32::WHITE),
        egui::StrokeKind::Middle,
    );
    painter.rect_stroke(
        frame,
        0.0,
        Stroke::new(1.0, Color32::from_gray(200)),
        egui::StrokeKind::Outside,
    );
    // The colour code under the magnifier.
    let label = if c[3] == 0 {
        "transparent".to_string()
    } else {
        hex(c)
    };
    let text_rect =
        egui::Rect::from_min_size(min + egui::vec2(0.0, side + 5.0), egui::vec2(side, 16.0));
    painter.rect_filled(text_rect, 3.0, Color32::from_black_alpha(190));
    painter.text(
        text_rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::monospace(12.0),
        Color32::WHITE,
    );
}

pub fn hex(c: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// The options bar of the tool.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Sample");
    egui::ComboBox::from_id_salt("eyedropper_size")
        .selected_text(app.eyedropper.size.label())
        .show_ui(ui, |ui| {
            for s in SampleSize::ALL {
                ui.selectable_value(&mut app.eyedropper.size, s, s.label());
            }
        })
        .named("Sample");
    egui::ComboBox::from_id_salt("eyedropper_from")
        .selected_text(match app.eyedropper.from {
            SampleFrom::AllLayers => "All layers",
            SampleFrom::CurrentLayer => "Current layer",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(
                &mut app.eyedropper.from,
                SampleFrom::AllLayers,
                "All layers",
            )
            .on_hover_text("What you see: all visible layers together");
            ui.selectable_value(
                &mut app.eyedropper.from,
                SampleFrom::CurrentLayer,
                "Current layer",
            )
            .on_hover_text("Only the pixels of the selected layer");
        })
        .named("Sample from");
    ui.label("Set");
    egui::ComboBox::from_id_salt("eyedropper_target")
        .selected_text(app.eyedropper.target.label())
        .show_ui(ui, |ui| {
            for t in PickTarget::ALL {
                ui.selectable_value(&mut app.eyedropper.target, t, t.label());
            }
        })
        .named("Set");
    ui.checkbox(&mut app.eyedropper.loupe, "Magnifier")
        .on_hover_text("Shows the pixels around the pointer, enlarged");
    ui.checkbox(&mut app.eyedropper.collect, "Collect")
        .on_hover_text("Saves every picked colour in Swatches (Shift+click saves just one)");
    ui.separator();
    match app.eyedropper.hover.as_ref().map(|s| s.colour) {
        Some(c) if c[3] > 0 => {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 3.0, Color32::from_rgb(c[0], c[1], c[2]));
            ui.painter().rect_stroke(
                rect,
                3.0,
                Stroke::new(1.0, crate::theme::tokens().text_dim),
                egui::StrokeKind::Middle,
            );
            ui.monospace(format!("{}  rgb({}, {}, {})", hex(c), c[0], c[1], c[2]));
            if c[3] < 255 {
                ui.weak(format!("alpha {}", c[3]));
            }
            if ui
                .small_button("Copy")
                .on_hover_text("Copy the colour code")
                .clicked()
            {
                ui.ctx().copy_text(hex(c));
            }
            if ui
                .small_button("Save")
                .on_hover_text("Save this colour in Swatches")
                .clicked()
            {
                app.keep_in_swatches([c[0], c[1], c[2]]);
            }
        }
        _ => {
            crate::menus::tool_hint(
                ui,
                "Click the picture to pick a colour; drag to keep sampling; Shift+click saves it",
            );
        }
    }
    // The colours picked lately: click to use one again, right-click to save it in Swatches.
    let recent = app.eyedropper.recent.clone();
    if !recent.is_empty() {
        ui.separator();
        ui.weak("Picked");
        for rgb in recent {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
            ui.painter()
                .rect_filled(rect, 2.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            ui.painter().rect_stroke(
                rect,
                2.0,
                Stroke::new(1.0, crate::theme::tokens().text_dim),
                egui::StrokeKind::Middle,
            );
            let resp = resp.on_hover_text(format!(
                "{}\nClick: use it again. Right-click: save in Swatches",
                hex([rgb[0], rgb[1], rgb[2], 255])
            ));
            if resp.clicked() {
                app.use_picked([rgb[0], rgb[1], rgb[2], 255], true);
            }
            if resp.secondary_clicked() {
                app.keep_in_swatches(rgb);
            }
        }
    }
}

impl Ui {
    /// Gives the fill (or outline) of every shape in `ids` the colour `c`, as one undo step.
    fn apply_colour_to_shapes(
        &mut self,
        ids: &[nvp_core::LayerId],
        fill: bool,
        c: [u8; 4],
        width: f32,
    ) {
        self.edit_shapes(ids, "Pick colour", move |cur| {
            let mut d = cur.clone();
            if fill {
                d.fill = Some(Paint::Solid(c));
            } else if let Some(s) = &mut d.stroke {
                s.paint = Paint::Solid(c);
            } else {
                d.stroke = Some(StrokeStyle::solid(c, width));
            }
            d
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{LayerKind, Transform};

    fn req(commit: bool, finished: bool) -> PickRequest {
        PickRequest {
            x: 5,
            y: 5,
            commit,
            finished,
            keep: false,
            want_grid: false,
        }
    }

    fn ui_with_picture() -> (Ui, nvp_core::LayerId) {
        let mut ui = Ui::new();
        let id = ui
            .doc
            .add_layer(None, "photo", LayerKind::Pixel)
            .expect("layer");
        let img = ui.doc.pixels_mut(id).expect("pixels");
        img.fill_rect(10, 10, 4, 4, [200, 100, 50, 255]);
        // A 2 x 2 checker of black and white for the averaging tests.
        img.fill_rect(30, 30, 1, 1, [0, 0, 0, 255]);
        img.fill_rect(31, 30, 1, 1, [255, 255, 255, 255]);
        img.fill_rect(30, 31, 1, 1, [255, 255, 255, 255]);
        img.fill_rect(31, 31, 1, 1, [0, 0, 0, 255]);
        ui.select_only(id);
        (ui, id)
    }

    #[test]
    fn the_current_layer_is_sampled_as_a_point_or_an_average_and_follows_its_transform() {
        let (mut ui, id) = ui_with_picture();
        assert_eq!(
            ui.sample_layer(11, 11, SampleSize::Point),
            Some([200, 100, 50, 255])
        );
        assert_eq!(
            ui.sample_layer(11, 11, SampleSize::Avg3),
            Some([200, 100, 50, 255])
        );
        // Transparent pixels are returned as such, not as black.
        assert_eq!(
            ui.sample_layer(200, 200, SampleSize::Point).map(|c| c[3]),
            Some(0)
        );
        // Black and white averaged in linear light.
        let mid = ui.sample_layer(31, 31, SampleSize::Avg3).expect("average");
        assert!(mid[3] > 0 && mid[0] == mid[1] && mid[1] == mid[2]);
        assert!(
            mid[0] > 128,
            "linear averaging is lighter than the plain mean of the codes"
        );
        // An sRGB-blended document averages the codes, like other programs' pickers.
        let mut setup = ui.doc.colour().clone();
        setup.blend = nvp_core::BlendSpace::Srgb;
        ui.doc.set_colour(setup.clone());
        let enc = ui.sample_layer(31, 31, SampleSize::Avg3).expect("average");
        assert!(
            (110..=145).contains(&enc[0]) && enc[0] < mid[0],
            "{enc:?} vs {mid:?}"
        );
        setup.blend = nvp_core::BlendSpace::Linear;
        ui.doc.set_colour(setup);
        // A moved layer is sampled where it is now.
        let t = ui.doc.layer(id).expect("layer").transform;
        ui.doc.layer_mut(id).expect("layer").transform = t.then(Transform::translate(100.0, 40.0));
        assert_eq!(
            ui.sample_layer(111, 51, SampleSize::Point),
            Some([200, 100, 50, 255])
        );
        // The old place is outside the moved picture now.
        assert_eq!(ui.sample_layer(11, 11, SampleSize::Point), None);
        // Outside the layer's picture there is nothing to sample.
        assert_eq!(ui.sample_layer(-500, -500, SampleSize::Point), None);
        // No layer: nothing.
        ui.selected = None;
        assert_eq!(ui.sample_layer(11, 11, SampleSize::Point), None);
    }

    #[test]
    fn the_magnifier_cells_are_the_canvas_pixels_around_the_pointer() {
        let (mut ui, id) = ui_with_picture();
        let mut r = req(false, false);
        r.want_grid = true;
        (r.x, r.y) = (11, 11);
        let s = ui.sample_layer_full(r, SampleSize::Point).expect("sample");
        let n = LOUPE_CELLS as usize;
        assert_eq!(s.grid.len(), n * n);
        // The middle cell is the pixel under the pointer; the picture's corner (10,10) is 1 up and
        // 1 left of it; (9,9) is empty.
        assert_eq!(s.grid[(n / 2) * n + n / 2], [200, 100, 50, 255]);
        assert_eq!(s.grid[(n / 2 - 1) * n + n / 2 - 1], [200, 100, 50, 255]);
        assert_eq!(s.grid[(n / 2 - 2) * n + n / 2 - 2], [0; 4]);
        // Without the magnifier no cells are made.
        r.want_grid = false;
        assert!(
            ui.sample_layer_full(r, SampleSize::Point)
                .expect("sample")
                .grid
                .is_empty()
        );
        // After moving the layer the cells follow it.
        let t = ui.doc.layer(id).expect("layer").transform;
        ui.doc.layer_mut(id).expect("layer").transform = t.then(Transform::translate(50.0, 0.0));
        r.want_grid = true;
        (r.x, r.y) = (61, 11);
        let s = ui.sample_layer_full(r, SampleSize::Point).expect("sample");
        assert_eq!(s.grid[(n / 2) * n + n / 2], [200, 100, 50, 255]);
    }

    #[test]
    fn a_composited_sample_averages_the_square_and_fills_the_cells_clipped_to_the_canvas() {
        // A 20 x 20 region at (100, 50): left half red, right half blue, in linear light.
        let (w, h) = (20u32, 20u32);
        let mut px = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                px.push(if x < 10 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                });
            }
        }
        let region = (100, 50, w, h);
        // A point on the red side, one on the blue side.
        let red = Sample::from_region(
            region,
            &px,
            (105, 60),
            1,
            true,
            nvp_core::BlendSpace::Linear,
        )
        .expect("red");
        assert_eq!(red.colour, [255, 0, 0, 255]);
        let n = LOUPE_CELLS as usize;
        assert_eq!(red.grid.len(), n * n);
        assert_eq!(red.grid[(n / 2) * n + n / 2], [255, 0, 0, 255]);
        // The cell 6 to the right of (105, 60) is x=111: blue. 8 to the left would be x=97,
        // outside the region: transparent.
        assert_eq!(red.grid[(n / 2) * n + n / 2 + 6], [0, 0, 255, 255]);
        assert_eq!(red.grid[(n / 2) * n], [0; 4]);
        let blue = Sample::from_region(
            region,
            &px,
            (112, 60),
            1,
            false,
            nvp_core::BlendSpace::Linear,
        )
        .expect("blue");
        assert_eq!(blue.colour, [0, 0, 255, 255]);
        assert!(blue.grid.is_empty());
        // An average straddling the edge is a mix; one entirely outside gives nothing.
        let mix = Sample::from_region(
            region,
            &px,
            (110, 60),
            5,
            false,
            nvp_core::BlendSpace::Linear,
        )
        .expect("mix");
        assert!(mix.colour[0] > 0 && mix.colour[2] > 0 && mix.colour[1] == 0);
        // Two columns red, three blue: linear light gives red 0.4 (code 170), an sRGB-blended
        // document the code average 0.4 x 255 = 102.
        let enc = Sample::from_region(region, &px, (110, 60), 5, false, nvp_core::BlendSpace::Srgb)
            .expect("mix");
        assert_eq!(mix.colour[0], 170);
        assert_eq!(enc.colour[0], 102);
        assert!(
            Sample::from_region(
                region,
                &px,
                (500, 500),
                3,
                false,
                nvp_core::BlendSpace::Linear
            )
            .is_none()
        );
    }

    #[test]
    fn a_pick_sets_the_paint_colour_but_a_preview_and_a_transparent_spot_do_not() {
        let mut ui = Ui::new();
        ui.brush.color = [1, 2, 3];
        let preview = req(false, false);
        let pick = req(true, true);
        ui.eyedropper_result(preview, Some(Sample::flat([10, 20, 30, 255])));
        assert_eq!(ui.brush.color, [1, 2, 3], "a preview changes nothing");
        assert_eq!(
            ui.eyedropper.hover.as_ref().map(|s| s.colour),
            Some([10, 20, 30, 255])
        );
        assert!(
            ui.eyedropper.recent.is_empty(),
            "previews are not remembered"
        );

        ui.eyedropper_result(pick, Some(Sample::flat([0, 0, 0, 0])));
        assert_eq!(ui.brush.color, [1, 2, 3]);
        assert!(ui.message.as_deref().unwrap_or("").contains("transparent"));
        ui.eyedropper_result(pick, None);
        assert_eq!(ui.brush.color, [1, 2, 3]);

        ui.eyedropper_result(pick, Some(Sample::flat([10, 20, 30, 255])));
        assert_eq!(ui.brush.color, [10, 20, 30]);
        assert_eq!(hex([10, 20, 30, 255]), "#0A141E");
    }

    #[test]
    fn picked_colours_are_remembered_and_can_be_saved_in_swatches() {
        let mut ui = Ui::new();
        let before = ui.swatches.colors().len();
        let pick = |ui: &mut Ui, c: [u8; 3], keep: bool, finished: bool| {
            let mut r = req(true, finished);
            r.keep = keep;
            ui.eyedropper_result(r, Some(Sample::flat([c[0], c[1], c[2], 255])));
        };
        // While dragging nothing is remembered; the final colour is.
        pick(&mut ui, [1, 1, 1], false, false);
        pick(&mut ui, [2, 2, 2], false, false);
        assert!(ui.eyedropper.recent.is_empty());
        pick(&mut ui, [3, 3, 3], false, true);
        pick(&mut ui, [4, 4, 4], false, true);
        pick(&mut ui, [3, 3, 3], false, true);
        assert_eq!(
            ui.eyedropper.recent,
            vec![[3, 3, 3], [4, 4, 4]],
            "newest first, no repeats"
        );
        assert_eq!(ui.swatches.colors().len(), before, "nothing saved so far");

        // Shift+click saves just that one.
        pick(&mut ui, [9, 8, 7], true, true);
        assert_eq!(ui.swatches.colors().len(), before + 1);
        assert!(ui.swatches.colors().contains(&[9, 8, 7]));
        assert!(
            ui.message
                .as_deref()
                .unwrap_or("")
                .contains("saved in the palette")
        );
        pick(&mut ui, [9, 8, 7], true, true);
        assert_eq!(ui.swatches.colors().len(), before + 1, "no duplicates");
        assert!(ui.message.as_deref().unwrap_or("").contains("already"));

        // Collect mode saves every final pick, and only those.
        ui.eyedropper.collect = true;
        pick(&mut ui, [50, 60, 70], false, false);
        pick(&mut ui, [50, 60, 70], false, true);
        pick(&mut ui, [51, 61, 71], false, true);
        assert_eq!(ui.swatches.colors().len(), before + 3);

        // The strip is capped.
        for i in 0..30u8 {
            pick(&mut ui, [i, 100, 100], false, true);
        }
        assert_eq!(ui.eyedropper.recent.len(), RECENT);
        assert_eq!(ui.eyedropper.recent[0], [29, 100, 100]);
        // Using a remembered colour again sets the paint colour.
        ui.use_picked([7, 7, 7, 255], true);
        assert_eq!(ui.brush.color, [7, 7, 7]);
    }

    #[test]
    fn a_pick_can_colour_the_selected_shapes_in_one_undo_step() {
        let mut ui = Ui::new();
        let shape = |ui: &mut Ui, x0: f32| {
            ui.add_shape("s", vec![nvp_vector::rectangle(x0, 10.0, x0 + 30.0, 40.0)]);
            ui.selected.expect("selected")
        };
        let a = shape(&mut ui, 10.0);
        let b = shape(&mut ui, 60.0);
        ui.select_layers(&[a, b], false);
        let steps = ui.history.labels().count();
        let pick = req(true, true);

        ui.eyedropper.target = PickTarget::Fill;
        ui.eyedropper_result(pick, Some(Sample::flat([9, 99, 199, 255])));
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "both shapes in one step"
        );
        for id in [a, b] {
            assert_eq!(
                ui.doc.vector(id).expect("shape").fill,
                Some(Paint::Solid([9, 99, 199, 255]))
            );
        }
        assert_eq!(
            ui.brush.color,
            Ui::new().brush.color,
            "the paint colour is left alone"
        );

        // Outline: turned on with the default width when the shape had none.
        ui.eyedropper.target = PickTarget::Stroke;
        ui.eyedropper_result(pick, Some(Sample::flat([250, 0, 0, 255])));
        let stroke = ui
            .doc
            .vector(a)
            .expect("shape")
            .stroke
            .clone()
            .expect("outline");
        assert_eq!(stroke.paint, Paint::Solid([250, 0, 0, 255]));
        assert_eq!(stroke.width, ui.vector_style.width);
        ui.undo();
        assert!(ui.doc.vector(a).expect("shape").stroke.is_none());

        // Nothing to colour: a message, no change.
        ui.selected = None;
        let steps = ui.history.labels().count();
        ui.eyedropper_result(pick, Some(Sample::flat([1, 1, 1, 255])));
        assert_eq!(ui.history.labels().count(), steps);
        assert!(
            ui.message
                .as_deref()
                .unwrap_or("")
                .contains("Select a shape")
        );
    }

    #[test]
    fn sample_sizes_are_odd_squares() {
        assert_eq!(
            SampleSize::ALL.map(SampleSize::side),
            [1, 3, 5, 11, 31, 51, 101]
        );
        assert!(SampleSize::ALL.iter().all(|s| s.side() % 2 == 1));
        assert_eq!(SampleSize::Point.label(), "Point");
        assert_eq!(SampleSize::Avg11.label(), "11 x 11 average");
        assert_eq!(LOUPE_CELLS % 2, 1);
    }

    /// Runs one egui frame with the pointer at (200, 200) and returns how many shapes `draw` made.
    fn shapes_drawn(app: &Ui) -> usize {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        raw.events
            .push(egui::Event::PointerMoved(Pos2::new(200.0, 200.0)));
        let xf = Xf {
            center: Pos2::new(400.0, 300.0),
            zoom: 1.0,
            rotation: 0.0,
            doc_size: (600.0, 400.0),
        };
        let mut count = 0;
        // The pointer position only shows up from the second frame on.
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let painter = ui.painter().clone();
                draw(&painter, ui, app, xf);
            });
            out.textures_delta.clear();
            count = out.shapes.len();
            raw.events.clear();
        }
        count
    }

    #[test]
    fn the_magnifier_and_the_chip_are_drawn_only_when_there_is_something_under_the_pointer() {
        let mut ui = Ui::new();
        let base = shapes_drawn(&ui);
        // Nothing under the pointer: nothing extra is drawn.
        ui.eyedropper.hover = None;
        assert_eq!(shapes_drawn(&ui), base);

        // A sample with cells and the magnifier on: many shapes (a rectangle per cell and more).
        let cells = (LOUPE_CELLS * LOUPE_CELLS) as usize;
        ui.eyedropper.hover = Some(Sample {
            colour: [10, 20, 30, 255],
            grid: vec![[10, 20, 30, 255]; cells],
        });
        ui.eyedropper.size = SampleSize::Avg5;
        assert!(
            shapes_drawn(&ui) >= base + cells,
            "one shape per cell at least"
        );
        // Transparent cells (a picture edge) add the checker underneath and still do not panic.
        ui.eyedropper.hover = Some(Sample {
            colour: [0, 0, 0, 0],
            grid: vec![[0; 4]; cells],
        });
        assert!(shapes_drawn(&ui) > base);

        // Magnifier off: a small chip instead.
        ui.eyedropper.loupe = false;
        ui.eyedropper.hover = Some(Sample::flat([10, 20, 30, 255]));
        let chip = shapes_drawn(&ui);
        assert!(chip > base && chip < base + 10);
        // A transparent spot has no chip.
        ui.eyedropper.hover = Some(Sample::flat([0, 0, 0, 0]));
        assert_eq!(shapes_drawn(&ui), base);
    }
}
