//! The colour panels: Color (wheel, sliders, boxes or tints, with hex, opacity, harmonies),
//! Swatches (recent colours, palettes, search), Stroke and Appearance.
//!
//! The panels edit one of two things, chosen with the Fill / Stroke indicator: the FILL colour
//! (also the paint colour of the pixel tools) or the STROKE colour. With shapes selected the
//! change goes to them (one undo step per drag); without, to the colours the next shape and the
//! brush use.

use crate::theme::FieldExt as _;
use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};

use crate::app::Ui;
use crate::theme::Named;
use crate::vectorui::VectorStyle;

// ------------------------------------------------------------------------------ colour maths

/// RGB 0..=255 to hue (0..360), saturation and lightness (0..1).
pub fn rgb_to_hsl(c: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h * 60.0, s.clamp(0.0, 1.0), l]
}

pub fn hsl_to_rgb(hsl: [f32; 3]) -> [u8; 3] {
    let h = hsl[0].rem_euclid(360.0) / 60.0;
    let (s, l) = (hsl[1].clamp(0.0, 1.0), hsl[2].clamp(0.0, 1.0));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// RGB to hue (0..360), saturation and value (0..1).
pub fn rgb_to_hsv(c: [u8; 3]) -> [f32; 3] {
    let hsl = rgb_to_hsl(c);
    let max = c.iter().copied().max().unwrap_or(0) as f32 / 255.0;
    let min = c.iter().copied().min().unwrap_or(0) as f32 / 255.0;
    let s = if max <= 0.0 { 0.0 } else { (max - min) / max };
    [hsl[0], s, max]
}

pub fn hsv_to_rgb(hsv: [f32; 3]) -> [u8; 3] {
    let (h, s, v) = (
        hsv[0].rem_euclid(360.0),
        hsv[1].clamp(0.0, 1.0),
        hsv[2].clamp(0.0, 1.0),
    );
    let l = v * (1.0 - s / 2.0);
    let sl = if l <= 0.0 || l >= 1.0 {
        0.0
    } else {
        (v - l) / l.min(1.0 - l)
    };
    hsl_to_rgb([h, sl, l])
}

/// RGB to cyan, magenta, yellow and black, each 0..1 (a plain conversion: no printing profile).
pub fn rgb_to_cmyk(c: [u8; 3]) -> [f32; 4] {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
    let k = 1.0 - r.max(g).max(b);
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [
        (1.0 - r - k) / (1.0 - k),
        (1.0 - g - k) / (1.0 - k),
        (1.0 - b - k) / (1.0 - k),
        k,
    ]
}

pub fn cmyk_to_rgb(c: [f32; 4]) -> [u8; 3] {
    let k = c[3].clamp(0.0, 1.0);
    [0, 1, 2].map(|i| ((1.0 - c[i].clamp(0.0, 1.0)) * (1.0 - k) * 255.0).round() as u8)
}

/// How the colours of a harmony are found from the chosen one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harmony {
    Complementary,
    SplitComplementary,
    Analogous,
    AccentedAnalogic,
    Triadic,
    Tetradic,
    Square,
    Tints,
    Shades,
    Tones,
}

impl Harmony {
    pub const ALL: [Harmony; 10] = [
        Harmony::Complementary,
        Harmony::SplitComplementary,
        Harmony::Analogous,
        Harmony::AccentedAnalogic,
        Harmony::Triadic,
        Harmony::Tetradic,
        Harmony::Square,
        Harmony::Tints,
        Harmony::Shades,
        Harmony::Tones,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Harmony::Complementary => "Complementary",
            Harmony::SplitComplementary => "Split Complementary",
            Harmony::Analogous => "Analogous",
            Harmony::AccentedAnalogic => "Accented Analogic",
            Harmony::Triadic => "Triadic",
            Harmony::Tetradic => "Tetradic",
            Harmony::Square => "Square",
            Harmony::Tints => "Tints",
            Harmony::Shades => "Shades",
            Harmony::Tones => "Tones",
        }
    }

    /// The colours, the chosen one first.
    pub fn colours(self, base: [u8; 3]) -> Vec<[u8; 3]> {
        let [h, s, l] = rgb_to_hsl(base);
        let turn = |deg: f32| hsl_to_rgb([h + deg, s, l]);
        let mix = |to: [u8; 3], t: f32| {
            [0, 1, 2].map(|i| {
                (f32::from(base[i]) + (f32::from(to[i]) - f32::from(base[i])) * t).round() as u8
            })
        };
        let steps = |to: [u8; 3]| (0..7).map(|i| mix(to, i as f32 / 6.0)).collect::<Vec<_>>();
        match self {
            Harmony::Complementary => vec![base, turn(180.0)],
            Harmony::SplitComplementary => vec![base, turn(150.0), turn(210.0)],
            Harmony::Analogous => vec![turn(-30.0), base, turn(30.0)],
            Harmony::AccentedAnalogic => vec![base, turn(-30.0), turn(30.0), turn(180.0)],
            Harmony::Triadic => vec![base, turn(120.0), turn(240.0)],
            Harmony::Tetradic => vec![base, turn(60.0), turn(180.0), turn(240.0)],
            Harmony::Square => vec![base, turn(90.0), turn(180.0), turn(270.0)],
            Harmony::Tints => steps([255, 255, 255]),
            Harmony::Shades => steps([0, 0, 0]),
            Harmony::Tones => {
                let grey = (0.299 * f32::from(base[0])
                    + 0.587 * f32::from(base[1])
                    + 0.114 * f32::from(base[2]))
                .round() as u8;
                steps([grey; 3])
            }
        }
    }
}

/// `#RRGGBB` or `RRGGBB` (also three digits) to a colour.
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    let digits: Vec<u8> = t
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<Vec<_>>>()?;
    match digits.len() {
        6 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
        ]),
        3 => Some([digits[0] * 17, digits[1] * 17, digits[2] * 17]),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------ state

/// What the colour panels edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorTarget {
    #[default]
    Fill,
    Stroke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorMode {
    Wheel,
    #[default]
    Sliders,
    Boxes,
    Tint,
}

impl ColorMode {
    pub const ALL: [ColorMode; 4] = [
        ColorMode::Wheel,
        ColorMode::Sliders,
        ColorMode::Boxes,
        ColorMode::Tint,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorMode::Wheel => "Wheel",
            ColorMode::Sliders => "Sliders",
            ColorMode::Boxes => "Boxes",
            ColorMode::Tint => "Tint",
        }
    }
}

/// The colour model the sliders show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorModel {
    #[default]
    Hsl,
    Hsv,
    Rgb,
    Cmyk,
    Lab,
    Lch,
}

impl ColorModel {
    pub const ALL: [ColorModel; 6] = [
        ColorModel::Hsl,
        ColorModel::Hsv,
        ColorModel::Rgb,
        ColorModel::Cmyk,
        ColorModel::Lab,
        ColorModel::Lch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorModel::Hsl => "HSL",
            ColorModel::Hsv => "HSV",
            ColorModel::Rgb => "RGB",
            ColorModel::Cmyk => "CMYK",
            ColorModel::Lab => "Lab",
            ColorModel::Lch => "LCh",
        }
    }
}

/// How many recent colours are kept.
pub const RECENT_COLOURS: usize = 16;

impl Ui {
    /// The colour the panels show for `target`: the active selected shape's, else the colour the
    /// next shape (or the brush) will get. RGBA, alpha 255 = fully opaque.
    pub fn panel_colour(&mut self, target: ColorTarget) -> [u8; 4] {
        if let Some(id) = self.selected_shapes().last().copied()
            && let Some(data) = self.doc.vector(id)
        {
            let style = VectorStyle::of(data);
            return match target {
                ColorTarget::Fill => style.fill,
                ColorTarget::Stroke => style.stroke,
            };
        }
        match target {
            ColorTarget::Fill => {
                let [r, g, b] = self.brush.color;
                // The paint colour of the pixel tools carries its opacity.
                let a = if self.vector_tool_active() {
                    self.vector_style.fill[3]
                } else {
                    (self.brush.opacity * 255.0).round() as u8
                };
                [r, g, b, a]
            }
            ColorTarget::Stroke => self.vector_style.stroke,
        }
    }

    /// Whether the active tool makes shapes (so the opacity belongs to the shape's colour).
    fn vector_tool_active(&self) -> bool {
        use crate::persona::Tool;
        matches!(
            self.tool,
            Tool::Shape | Tool::Pen | Tool::Pencil | Tool::Node | Tool::Corner
        )
    }

    /// Gives `target` the colour `rgba`: the selected shapes (live, see `finish`), the style of
    /// the next shape and, for the fill, the paint colour of the pixel tools.
    pub fn set_panel_colour(&mut self, target: ColorTarget, rgba: [u8; 4]) {
        let shapes = self.selected_shapes();
        if let Some(id) = shapes.last().copied()
            && let Some(data) = self.doc.vector(id).cloned()
        {
            let old = VectorStyle::of(&data);
            let mut new = old.clone();
            match target {
                ColorTarget::Fill => {
                    new.fill = rgba;
                    new.fill_on = true;
                }
                ColorTarget::Stroke => {
                    new.stroke = rgba;
                    new.stroke_on = true;
                }
            }
            if new != old {
                self.restyle_selected(&old, &new);
            }
        }
        match target {
            ColorTarget::Fill => {
                self.vector_style.fill = rgba;
                self.brush.color = [rgba[0], rgba[1], rgba[2]];
                if !self.vector_tool_active() && self.selected_shapes().is_empty() {
                    self.brush.opacity = (f32::from(rgba[3]) / 255.0).max(0.01);
                }
            }
            ColorTarget::Stroke => self.vector_style.stroke = rgba,
        }
    }

    /// Ends a colour change: one undo step for the shapes, and the colour is remembered.
    pub fn finish_panel_colour(&mut self, rgb: [u8; 3]) {
        if !self.vector_edit.is_empty() {
            self.commit_vector_edit("Edit colour");
        }
        self.remember_colour(rgb);
    }

    pub fn remember_colour(&mut self, rgb: [u8; 3]) {
        self.recent_colours.retain(|c| *c != rgb);
        self.recent_colours.insert(0, rgb);
        self.recent_colours.truncate(RECENT_COLOURS);
    }

    /// Whether a colour change is still going on (a mouse button or a text field is busy).
    fn colour_busy(ctx: &egui::Context) -> bool {
        ctx.input(|i| i.pointer.any_down()) || ctx.memory(|m| m.focused().is_some())
    }
}

// ------------------------------------------------------------------------------ model memory

/// The numbers of a colour model (HSV, HSL, CMYK) as the picker last set them, with the 8-bit
/// colour they made. The colour itself is kept as 0..=255 codes, and working the model's numbers
/// out again from those codes every frame loses them: a grey or black has no hue, a very dark
/// colour only has a few codes left, so its hue and saturation come back rounded. Dragging the
/// saturation of a blue to 0 and back used to give red, dragging a colour into the dark and out
/// again shifted its hue, and the number fields of dark colours could not be stepped (each step
/// rounded back). The kept numbers are used as long as the colour is still exactly the one
/// they made; any other change of the colour (a swatch, the hex field, undo) starts afresh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ModelMemory {
    rgb: [u8; 3],
    coords: [f32; 4],
}

impl ModelMemory {
    /// The numbers to work with for `rgb`: the kept ones when they still make exactly `rgb`,
    /// otherwise `derive(rgb)`.
    pub(crate) fn coords(
        kept: Option<Self>,
        rgb: [u8; 3],
        derive: impl FnOnce([u8; 3]) -> [f32; 4],
    ) -> [f32; 4] {
        match kept {
            Some(k) if k.rgb == rgb => k.coords,
            _ => derive(rgb),
        }
    }

    fn id(ui: &egui::Ui, model: &'static str) -> egui::Id {
        ui.id().with(("nvp_colour_model_memory", model))
    }

    fn load(ui: &egui::Ui, model: &'static str) -> Option<Self> {
        ui.data(|d| d.get_temp(Self::id(ui, model)))
    }

    fn store(ui: &egui::Ui, model: &'static str, rgb: [u8; 3], coords: [f32; 4]) {
        let id = Self::id(ui, model);
        ui.data_mut(|d| d.insert_temp(id, Self { rgb, coords }));
    }
}

fn hsv4(c: [u8; 3]) -> [f32; 4] {
    let h = rgb_to_hsv(c);
    [h[0], h[1], h[2], 0.0]
}

fn hsl4(c: [u8; 3]) -> [f32; 4] {
    let h = rgb_to_hsl(c);
    [h[0], h[1], h[2], 0.0]
}

fn three(c: [f32; 4]) -> [f32; 3] {
    [c[0], c[1], c[2]]
}

fn four(c: [f32; 3]) -> [f32; 4] {
    [c[0], c[1], c[2], 0.0]
}

// ------------------------------------------------------------------------------------- parts

pub(crate) fn to32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// A slider whose track shows `colour_at(t)` for t in 0..=1. Returns whether it changed.
pub(crate) fn track_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    width: f32,
    colour_at: &dyn Fn(f32) -> Color32,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::click_and_drag());
    // The knob's centre runs from one radius in to one radius in, so the knob stays inside.
    const KNOB: f32 = 7.0;
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + KNOB + 1.0, rect.center().y - 5.0),
        Pos2::new(rect.right() - KNOB - 1.0, rect.center().y + 5.0),
    );
    // A checkerboard behind the colours, so a track that fades to transparent (opacity) still
    // shows where it runs, also on the black panel of the high contrast look.
    let hc = crate::theme::mode() == crate::theme::Mode::HighContrast;
    let t = crate::theme::tokens();
    let (light, dark) = if hc {
        (Color32::from_gray(150), Color32::from_gray(70))
    } else {
        (t.raised, t.input)
    };
    ui.painter().rect_filled(track, 3.0, dark);
    const CELL: f32 = 5.0;
    let painter = ui.painter().with_clip_rect(track.intersect(ui.clip_rect()));
    let (cols, rows) = (
        (track.width() / CELL).ceil() as usize,
        (track.height() / CELL).ceil() as usize,
    );
    for row in 0..rows {
        for col in (row % 2..cols).step_by(2) {
            let min = track.min + Vec2::new(col as f32 * CELL, row as f32 * CELL);
            painter.rect_filled(Rect::from_min_size(min, Vec2::splat(CELL)), 0.0, light);
        }
    }
    let mut mesh = egui::Mesh::default();
    const N: usize = 24;
    for i in 0..=N {
        let t = i as f32 / N as f32;
        let x = egui::lerp(track.left()..=track.right(), t);
        let c = colour_at(t);
        mesh.colored_vertex(Pos2::new(x, track.top()), c);
        mesh.colored_vertex(Pos2::new(x, track.bottom()), c);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().rect_stroke(
        track,
        3.0,
        if hc {
            Stroke::new(2.0, t.text)
        } else {
            Stroke::new(1.0, t.field_edge)
        },
        egui::StrokeKind::Outside,
    );
    let mut changed = false;
    if (response.dragged() || response.clicked())
        && let Some(p) = response.interact_pointer_pos()
    {
        let t = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
        if (t - *value).abs() > f32::EPSILON {
            *value = t;
            changed = true;
        }
    }
    let x = egui::lerp(track.left()..=track.right(), value.clamp(0.0, 1.0));
    ui.painter()
        .circle_filled(Pos2::new(x, rect.center().y), KNOB, Color32::from_gray(235));
    ui.painter().circle_stroke(
        Pos2::new(x, rect.center().y),
        KNOB,
        Stroke::new(1.5, Color32::from_gray(40)),
    );
    changed
}

/// Whether a press `d` points from the wheel's centre belongs to the hue ring (else the
/// triangle).
fn is_on_ring(d: f32, inner: f32, tri_r: f32) -> bool {
    d > (inner + tri_r) / 2.0 + 2.0 || d > inner
}

/// The ring of hues with a triangle of saturation and value inside it.
fn wheel(ui: &mut egui::Ui, hsv: &mut [f32; 3]) -> bool {
    let side = ui.available_width().clamp(120.0, 200.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
    let centre = rect.center();
    let outer = side / 2.0 - 2.0;
    let inner = outer * 0.76;
    let tri_r = inner * 0.94;
    let angle = |h: f32| -h.to_radians();
    let at = |r: f32, a: f32| centre + Vec2::new(a.cos(), a.sin()) * r;
    let painter = ui.painter();
    // Hue ring.
    let mut ring = egui::Mesh::default();
    const SEG: usize = 90;
    for i in 0..=SEG {
        let h = i as f32 / SEG as f32 * 360.0;
        let c = to32(hsv_to_rgb([h, 1.0, 1.0]));
        ring.colored_vertex(at(outer, angle(h)), c);
        ring.colored_vertex(at(inner, angle(h)), c);
        if i > 0 {
            let k = (i * 2) as u32;
            ring.add_triangle(k - 2, k - 1, k);
            ring.add_triangle(k - 1, k + 1, k);
        }
    }
    painter.add(egui::Shape::mesh(ring));
    // The triangle: pure hue, white and black at its corners.
    let a = angle(hsv[0]);
    let p_hue = at(tri_r, a);
    let p_white = at(tri_r, a + std::f32::consts::TAU / 3.0);
    let p_black = at(tri_r, a - std::f32::consts::TAU / 3.0);
    let mut tri = egui::Mesh::default();
    tri.colored_vertex(p_hue, to32(hsv_to_rgb([hsv[0], 1.0, 1.0])));
    tri.colored_vertex(p_white, Color32::WHITE);
    tri.colored_vertex(p_black, Color32::BLACK);
    tri.add_triangle(0, 1, 2);
    painter.add(egui::Shape::mesh(tri));
    // Where the colour is.
    let (wh, ww, wb) = (hsv[1] * hsv[2], (1.0 - hsv[1]) * hsv[2], 1.0 - hsv[2]);
    let dot = Pos2::new(
        wh * p_hue.x + ww * p_white.x + wb * p_black.x,
        wh * p_hue.y + ww * p_white.y + wb * p_black.y,
    );
    let hue_dot = at((outer + inner) / 2.0, a);
    for (p, r) in [(dot, 6.0), (hue_dot, 6.0)] {
        painter.circle_stroke(p, r, Stroke::new(2.0, Color32::WHITE));
        painter.circle_stroke(p, r + 1.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
    }
    // Pointer: which part a drag belongs to is decided by where the button went down. (Deciding
    // it on `drag_started`/`clicked` left the first frames of a press to the part of the last
    // gesture, so a press on the ring first moved the colour to the triangle's edge: a click
    // on the ring lost the saturation and value.)
    let mut changed = false;
    if let Some(p) = response.interact_pointer_pos() {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
        let on_ring = is_on_ring((origin - centre).length(), inner, tri_r);
        if on_ring {
            let v = p - centre;
            let h = (-v.y.atan2(v.x)).to_degrees().rem_euclid(360.0);
            if (h - hsv[0]).abs() > 0.01 {
                hsv[0] = h;
                changed = true;
            }
        } else {
            // Barycentric position in the triangle, kept inside it.
            let (v0, v1, v2) = (p_hue, p_white, p_black);
            let d = (v1.y - v2.y) * (v0.x - v2.x) + (v2.x - v1.x) * (v0.y - v2.y);
            if d.abs() > 1e-6 {
                let mut wh = ((v1.y - v2.y) * (p.x - v2.x) + (v2.x - v1.x) * (p.y - v2.y)) / d;
                let mut ww = ((v2.y - v0.y) * (p.x - v2.x) + (v0.x - v2.x) * (p.y - v2.y)) / d;
                wh = wh.clamp(0.0, 1.0);
                ww = ww.clamp(0.0, 1.0);
                if wh + ww > 1.0 {
                    let s = wh + ww;
                    wh /= s;
                    ww /= s;
                }
                let v = (wh + ww).clamp(0.0, 1.0);
                let s = if v > 1e-6 {
                    (wh / v).clamp(0.0, 1.0)
                } else {
                    hsv[1]
                };
                if (s - hsv[1]).abs() > 1e-4 || (v - hsv[2]).abs() > 1e-4 {
                    hsv[1] = s;
                    hsv[2] = v;
                    changed = true;
                }
            }
        }
    }
    changed
}

/// A box of saturation (across) and value (up) with a hue strip under it.
fn boxes(ui: &mut egui::Ui, hsv: &mut [f32; 3]) -> bool {
    let width = ui.available_width().min(260.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, width * 0.6), Sense::click_and_drag());
    let hue = hsv[0];
    let mut mesh = egui::Mesh::default();
    const N: usize = 12;
    for yi in 0..=N {
        let v = 1.0 - yi as f32 / N as f32;
        for xi in 0..=N {
            let s = xi as f32 / N as f32;
            let p = Pos2::new(
                egui::lerp(rect.left()..=rect.right(), s),
                egui::lerp(rect.top()..=rect.bottom(), 1.0 - v),
            );
            mesh.colored_vertex(p, to32(hsv_to_rgb([hue, s, v])));
        }
    }
    for yi in 0..N {
        for xi in 0..N {
            let i = (yi * (N + 1) + xi) as u32;
            let w = (N + 1) as u32;
            mesh.add_triangle(i, i + 1, i + w);
            mesh.add_triangle(i + 1, i + w + 1, i + w);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    let dot = Pos2::new(
        egui::lerp(rect.left()..=rect.right(), hsv[1]),
        egui::lerp(rect.top()..=rect.bottom(), 1.0 - hsv[2]),
    );
    ui.painter()
        .circle_stroke(dot, 6.0, Stroke::new(2.0, Color32::WHITE));
    ui.painter()
        .circle_stroke(dot, 7.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
    let mut changed = false;
    if (response.dragged() || response.clicked())
        && let Some(p) = response.interact_pointer_pos()
    {
        let s = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let v = 1.0 - ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        if (s - hsv[1]).abs() > 1e-4 || (v - hsv[2]).abs() > 1e-4 {
            hsv[1] = s;
            hsv[2] = v;
            changed = true;
        }
    }
    let mut t = hsv[0] / 360.0;
    if track_slider(ui, &mut t, width, &|t| {
        to32(hsv_to_rgb([t * 360.0, 1.0, 1.0]))
    }) {
        hsv[0] = t * 360.0;
        changed = true;
    }
    changed
}

/// Hues to pick from and sliders for how light or dark.
fn tints(ui: &mut egui::Ui, rgb: &mut [u8; 3]) -> bool {
    let mut changed = false;
    let [h, s, l] = three(ModelMemory::coords(
        ModelMemory::load(ui, "hsl"),
        *rgb,
        hsl4,
    ));
    let mut set = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(3.0);
        for i in 0..12 {
            let c = hsl_to_rgb([i as f32 * 30.0, 1.0, 0.5]);
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
            ui.painter().rect_filled(r, 4.0, to32(c));
            if resp.clicked() {
                set = Some([i as f32 * 30.0, 1.0, 0.5]);
            }
        }
    });
    let mut lightness = l;
    ui.label("Tint (lighter) and shade (darker)");
    if track_slider(ui, &mut lightness, ui.available_width().min(260.0), &|t| {
        to32(hsl_to_rgb([h, s.max(0.0), t]))
    }) {
        set = Some([h, s, lightness]);
    }
    let mut sat = s;
    ui.label("Saturation");
    if track_slider(ui, &mut sat, ui.available_width().min(260.0), &|t| {
        to32(hsl_to_rgb([h, t, l]))
    }) {
        set = Some([h, sat, l]);
    }
    if let Some(hsl) = set {
        *rgb = hsl_to_rgb(hsl);
        ModelMemory::store(ui, "hsl", *rgb, four(hsl));
        changed = true;
    }
    changed
}

/// Sliders with numbers for the chosen colour model.
fn sliders(ui: &mut egui::Ui, model: ColorModel, rgb: &mut [u8; 3], reference: [u8; 3]) -> bool {
    let mut changed = false;
    let width = (ui.available_width() - 70.0).clamp(80.0, 220.0);
    // (label, value 0..1, number scale, track colours)
    match model {
        ColorModel::Hsl | ColorModel::Hsv => {
            let hsl = model == ColorModel::Hsl;
            let memory = if hsl { "hsl" } else { "hsv" };
            let mut c = three(ModelMemory::coords(
                ModelMemory::load(ui, memory),
                *rgb,
                if hsl { hsl4 } else { hsv4 },
            ));
            let to_rgb = |c: [f32; 3]| if hsl { hsl_to_rgb(c) } else { hsv_to_rgb(c) };
            let names = if hsl {
                ["H", "S", "L"]
            } else {
                ["H", "S", "V"]
            };
            let original = c;
            for i in 0..3 {
                ui.horizontal(|ui| {
                    ui.add_sized([14.0, 18.0], egui::Label::new(names[i]));
                    let scale = if i == 0 { 360.0 } else { 100.0 };
                    let mut t = c[i] / if i == 0 { 360.0 } else { 1.0 };
                    let base = c;
                    let track = move |t: f32| {
                        // What the colour would be at this point of the track; the hue track
                        // is the whole rainbow so it can be seen on black or grey too.
                        let mut x = base;
                        x[i] = t * if i == 0 { 360.0 } else { 1.0 };
                        if i == 0 {
                            x[1] = 1.0;
                            x[2] = if hsl { 0.5 } else { 1.0 };
                        } else if i == 1 {
                            x[2] = if hsl { 0.5 } else { base[2].max(0.6) };
                        } else if !hsl {
                            x[1] = base[1].max(0.3);
                        }
                        to32(to_rgb(x))
                    };
                    if track_slider(ui, &mut t, width, &track) {
                        c[i] = t * if i == 0 { 360.0 } else { 1.0 };
                    }
                    let mut n = (t * scale).round();
                    if crate::theme::label_as(
                        ui.add_field(egui::DragValue::new(&mut n).range(0.0..=scale).speed(1.0)),
                        names[i],
                    )
                    .changed()
                    {
                        c[i] = n / scale * if i == 0 { 360.0 } else { 1.0 };
                    }
                });
            }
            if c != original {
                *rgb = to_rgb(c);
                ModelMemory::store(ui, memory, *rgb, four(c));
                changed = true;
            }
        }
        ColorModel::Rgb => {
            let mut c = *rgb;
            for (i, name) in ["R", "G", "B"].into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized([14.0, 18.0], egui::Label::new(name));
                    let mut t = f32::from(c[i]) / 255.0;
                    let base = c;
                    let track = move |t: f32| {
                        let mut x = base;
                        x[i] = (t * 255.0).round() as u8;
                        to32(x)
                    };
                    if track_slider(ui, &mut t, width, &track) {
                        c[i] = (t * 255.0).round() as u8;
                    }
                    let mut n = u32::from(c[i]);
                    if crate::theme::label_as(
                        ui.add_field(egui::DragValue::new(&mut n).range(0..=255)),
                        name,
                    )
                    .changed()
                    {
                        c[i] = n as u8;
                    }
                });
            }
            if c != *rgb {
                *rgb = c;
                changed = true;
            }
        }
        ColorModel::Lab | ColorModel::Lch => {
            changed = crate::labui::sliders(ui, model == ColorModel::Lch, rgb, reference);
        }
        ColorModel::Cmyk => {
            let mut c = ModelMemory::coords(ModelMemory::load(ui, "cmyk"), *rgb, rgb_to_cmyk);
            let original = c;
            for (i, name) in ["C", "M", "Y", "K"].into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized([14.0, 18.0], egui::Label::new(name));
                    let base = c;
                    let track = move |t: f32| {
                        let mut x = base;
                        x[i] = t;
                        to32(cmyk_to_rgb(x))
                    };
                    let mut t = c[i];
                    if track_slider(ui, &mut t, width, &track) {
                        c[i] = t;
                    }
                    let mut n = (c[i] * 100.0).round();
                    if crate::theme::label_as(
                        ui.add_field(egui::DragValue::new(&mut n).range(0.0..=100.0)),
                        name,
                    )
                    .changed()
                    {
                        c[i] = n / 100.0;
                    }
                });
            }
            if c != original {
                *rgb = cmyk_to_rgb(c);
                ModelMemory::store(ui, "cmyk", *rgb, c);
                changed = true;
            }
        }
    }
    changed
}

/// The edge of a fill/stroke marker: always the text colour of the look, so a dark swatch
/// (a black stroke on a navy panel) keeps a ring that stands out from the background.
pub(crate) fn marker_edge(t: &crate::theme::Tokens) -> Color32 {
    t.text
}

/// A second line just inside a marker's edge, in the panel colour, for a swatch too close to
/// the edge to show where it ends (a black square under the dark edge of a light look, a white
/// one under the light edge of a dark look). `None` when the swatch already stands out.
pub(crate) fn marker_inner_line(t: &crate::theme::Tokens, swatch: Color32) -> Option<Color32> {
    (crate::theme::contrast(swatch, marker_edge(t)) < 3.0).then_some(t.panel)
}

/// The panel-coloured gap kept round the marker in front, so the one behind never touches it.
pub(crate) const MARKER_GAP: f32 = 2.5;
const _: () = assert!(MARKER_GAP >= 2.0, "a visible gap between the markers");

/// The Fill / Stroke indicator: two squares, the chosen one in front on a plate. Returns the
/// target if one was clicked.
fn indicator(
    ui: &mut egui::Ui,
    fill: [u8; 4],
    stroke: [u8; 4],
    target: ColorTarget,
) -> Option<ColorTarget> {
    // One control row high (two 24 pt squares overlapping), so the panel's first row holds the
    // indicator, the buttons and the colour code side by side.
    let (rect, response) = ui.allocate_exact_size(Vec2::new(40.0, 34.0), Sense::click());
    let back = Rect::from_min_size(rect.min + Vec2::new(15.0, 9.0), Vec2::splat(24.0));
    let front = Rect::from_min_size(rect.min + Vec2::new(1.0, 1.0), Vec2::splat(24.0));
    let tokens = crate::theme::tokens();
    let draw = |ui: &egui::Ui, r: Rect, c: [u8; 4], ring: bool, on: bool| {
        let colour = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 255);
        let radius = if ring { 12.0 } else { 4.0 };
        let edge = Stroke::new(if on { 2.0 } else { 1.5 }, marker_edge(&tokens));
        // The gap may not spill onto the neighbouring controls.
        let painter = ui.painter().with_clip_rect(rect.expand(2.0));
        if on {
            // The gap: the marker in front stands clear of the one behind, so a black fill and
            // a black stroke no longer run together into one shape.
            painter.rect_filled(
                r.expand(edge.width + MARKER_GAP),
                radius + edge.width + MARKER_GAP,
                ui.visuals().panel_fill,
            );
        }
        painter.rect_filled(r, radius, colour);
        if ring {
            painter.rect_filled(r.shrink(6.5), 5.5, ui.visuals().panel_fill);
        }
        if let Some(line) = marker_inner_line(&tokens, colour) {
            painter.rect_stroke(r, radius, Stroke::new(1.0, line), egui::StrokeKind::Inside);
        }
        painter.rect_stroke(r, radius, edge, egui::StrokeKind::Outside);
    };
    // The one that is not chosen is behind.
    match target {
        ColorTarget::Fill => {
            draw(ui, back, stroke, true, false);
            draw(ui, front, fill, false, true);
        }
        ColorTarget::Stroke => {
            draw(ui, front, fill, false, false);
            draw(ui, back, stroke, true, true);
        }
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        return Some(if back.contains(p) && !front.contains(p) {
            ColorTarget::Stroke
        } else {
            ColorTarget::Fill
        });
    }
    None
}

/// What a colour control did this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Picked {
    /// The colour changed (live: also while a slider is dragged).
    pub changed: bool,
    /// The pick ended this frame (Enter or leaving the hex field, a swatch clicked): a change
    /// made so far can become one undo step.
    pub finished: bool,
}

impl Picked {
    fn or(self, other: Picked) -> Picked {
        Picked {
            changed: self.changed || other.changed,
            finished: self.finished || other.finished,
        }
    }
}

/// Whether nothing is being picked right now: no mouse button held and no text field busy. A
/// live colour change ends (becomes one undo step) the first frame this is true.
pub(crate) fn colour_idle(ctx: &egui::Context) -> bool {
    !Ui::colour_busy(ctx)
}

/// The last run of exactly six hex digits in `text` as a colour: what a paste over (or into)
/// an old code means, e.g. `#000000#12AB34` or `colour: 12ab34;`.
pub(crate) fn last_code(text: &str) -> Option<[u8; 3]> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = None;
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_hexdigit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i - start == 6 {
                found = parse_hex(&chars[start..i].iter().collect::<String>());
            }
        } else {
            i += 1;
        }
    }
    found
}

/// The colour a paste of `text` means: a whole code (`#RRGGBB`, `RRGGBB`, `#RGB`), or the last
/// run of six hex digits inside other text.
pub(crate) fn pasted_code(text: &str) -> Option<[u8; 3]> {
    parse_hex(text.trim()).or_else(|| last_code(text))
}

/// Selects all of the hex field's text.
fn select_all(ui: &egui::Ui, edit: egui::Id, chars: usize) {
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit) {
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(chars),
            )));
        state.store(ui.ctx(), edit);
    }
}

/// The hex field: `#RRGGBB`, always shown. Clicking it selects the code, so typing replaces it,
/// and a pasted colour code (Ctrl+V or the right-click menu's Paste) always replaces the whole
/// value, wherever the caret was. A full six-digit code (typed or pasted, also inside other
/// text) is used at once; Enter or leaving the field also takes a three-digit code, and ends
/// the pick. Anything that is not a colour is put back to the colour's own code.
pub(crate) fn hex_field(ui: &mut egui::Ui, id: egui::Id, rgb: &mut [u8; 3]) -> Picked {
    let edit = id.with("edit");
    let focused = ui.memory(|m| m.has_focus(edit));
    let mut text: String = if focused {
        ui.data(|d| d.get_temp(id.with("text")))
            .unwrap_or_else(|| crate::swatches::hex(*rgb))
    } else {
        crate::swatches::hex(*rgb)
    };
    // A colour code pasted while the field has the keyboard replaces the old code (the field
    // inserts it at the caret, which could leave `#FFFFFF#FF0000` or `#FFFFFFFF0000`).
    let pasted = if focused {
        ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::Paste(s) => pasted_code(s),
                _ => None,
            })
        })
    } else {
        None
    };
    let shown = egui::TextEdit::singleline(&mut text)
        .id(edit)
        // Narrower in a narrow row, so the code stays on the row it belongs to.
        .desired_width((ui.available_width() - 12.0).clamp(HEX_TEXT_MIN, 70.0))
        .hint_text("#RRGGBB")
        .show(ui);
    let r = crate::theme::label_as(shown.response.response, "Hex colour").on_hover_text(
        "Colour code #RRGGBB: type or paste (Ctrl+V or right-click > Paste), Enter applies",
    );
    // Clicking into the field selects the whole code, also when the hand moves a little while
    // the button is down (egui would turn that into a selection from the pointer).
    let grab = id.with("grab");
    let pointer = ui.input(|i| (i.pointer.any_down(), i.pointer.interact_pos()));
    if r.gained_focus() {
        select_all(ui, edit, text.chars().count());
        let at = if pointer.0 { pointer.1 } else { None };
        ui.data_mut(|d| d.insert_temp(grab, at));
    } else if r.has_focus() {
        let at: Option<egui::Pos2> = ui.data(|d| d.get_temp(grab)).flatten();
        match (at, pointer) {
            (Some(start), (true, Some(now))) if start.distance(now) < 6.0 => {
                select_all(ui, edit, text.chars().count());
            }
            (Some(_), _) => {
                ui.data_mut(|d| d.insert_temp::<Option<egui::Pos2>>(grab, None));
            }
            _ => {}
        }
    }
    let mut out = Picked::default();
    let code = if let Some(c) = pasted {
        Some(c)
    } else if r.changed() {
        last_code(&text)
    } else if r.lost_focus() {
        parse_hex(&text).or_else(|| last_code(&text))
    } else {
        None
    };
    if let Some(c) = code {
        if r.changed() || pasted.is_some() {
            text = crate::swatches::hex(c);
        }
        if pasted.is_some() && r.has_focus() {
            // Selected again: the next paste replaces this code too.
            select_all(ui, edit, text.chars().count());
        }
        if c != *rgb {
            *rgb = c;
            out.changed = true;
        }
    }
    ui.data_mut(|d| d.insert_temp(id.with("text"), text));
    out.finished = r.lost_focus();
    out
}

/// The picture part of the colour picker: the wheel, the boxes, the tints or the sliders of
/// `model` (HSL, HSV, RGB, CMYK, Lab, LCh), as `mode` says. Returns whether `rgb` changed.
/// `reference` is the colour Delta E is measured against (Lab sliders).
pub(crate) fn picker_body(
    ui: &mut egui::Ui,
    mode: ColorMode,
    model: ColorModel,
    rgb: &mut [u8; 3],
    reference: [u8; 3],
) -> bool {
    let mut changed = false;
    // The wheel's and the boxes' own numbers while the colour is still the one they made
    // (`ModelMemory`), so dark and grey colours keep their hue and saturation.
    let memory = ModelMemory::load(ui, "hsv");
    let remembered = memory.is_some_and(|m| m.rgb == *rgb);
    let mut hsv = three(ModelMemory::coords(memory, *rgb, hsv4));
    // A grey chosen elsewhere has no hue: keep the last one, so a drag does not jump.
    let kept: Option<f32> = ui.data(|d| d.get_temp(ui.id().with("hue")));
    if !remembered
        && (hsv[1] < 1e-3 || hsv[2] < 1e-3)
        && let Some(h) = kept
    {
        hsv[0] = h;
    }
    let before = hsv;
    match mode {
        ColorMode::Wheel => {
            if wheel(ui, &mut hsv) {
                *rgb = hsv_to_rgb(hsv);
                ModelMemory::store(ui, "hsv", *rgb, four(hsv));
                changed = true;
            }
        }
        ColorMode::Boxes => {
            if boxes(ui, &mut hsv) {
                *rgb = hsv_to_rgb(hsv);
                ModelMemory::store(ui, "hsv", *rgb, four(hsv));
                changed = true;
            }
        }
        ColorMode::Sliders => {
            if sliders(ui, model, rgb, reference) {
                changed = true;
            }
        }
        ColorMode::Tint => {
            if tints(ui, rgb) {
                changed = true;
            }
        }
    }
    if hsv != before {
        ui.data_mut(|d| d.insert_temp(ui.id().with("hue"), hsv[0]));
    }
    changed
}

/// The recent colours and the user's swatches, for colour pickers that have no `Ui` at hand.
/// `Ui::publish_picker_extras` puts them in the egui memory every frame.
#[derive(Clone, Default)]
pub(crate) struct PickerExtras {
    pub recent: Vec<[u8; 3]>,
    pub swatches: Vec<[u8; 3]>,
    /// The name of the chosen own palette (`swatches` are its colours).
    pub swatches_name: String,
}

fn extras_id() -> egui::Id {
    egui::Id::new("nvp_colour_picker_extras")
}

/// Colours finished in a popup picker, waiting to become recent colours.
fn picked_id() -> egui::Id {
    egui::Id::new("nvp_colour_picker_picked")
}

impl Ui {
    /// Shares the recent colours and swatches with the popup pickers, and takes the colours
    /// they finished into the recent list. Called once a frame.
    pub fn publish_picker_extras(&mut self, ctx: &egui::Context) {
        let picked: Option<Vec<[u8; 3]>> = ctx.data_mut(|d| d.remove_temp(picked_id()));
        for c in picked.into_iter().flatten() {
            self.remember_colour(c);
        }
        let extras = PickerExtras {
            recent: self.recent_colours.clone(),
            swatches: self.swatches.colors().to_vec(),
            swatches_name: self.swatches.active().name.clone(),
        };
        ctx.data_mut(|d| d.insert_temp(extras_id(), extras));
    }
}

/// A colour button that opens the full colour picker in a popup: the wheel, the sliders (HSL,
/// HSV, RGB, CMYK, Lab, LCh), boxes and tints of the Colour panel, an always shown hex field, the
/// opacity (with `alpha`), the recent colours, the swatches and a palette. `name` is what screen
/// readers call the button. Live: `changed` comes every frame something moves.
pub(crate) fn colour_popup(
    ui: &mut egui::Ui,
    name: &str,
    rgba: &mut [u8; 4],
    alpha: bool,
) -> Picked {
    let id = ui.auto_id_with(("colour_popup", name));
    let popup_id = id.with("popup");
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let size = ui.spacing().interact_size;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let colour = Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]);
    egui::color_picker::show_color_at(ui.painter(), colour, rect.shrink(1.0));
    let ring = if open || response.hovered() {
        crate::theme::tokens().accent
    } else {
        crate::theme::tokens().hairline
    };
    ui.painter()
        .rect_stroke(rect, 2.0, Stroke::new(1.0, ring), egui::StrokeKind::Inside);
    let rgb_now = [rgba[0], rgba[1], rgba[2]];
    let response = crate::theme::named(response, name).on_hover_text(format!(
        "{name} {}: click for the colour picker",
        crate::swatches::hex(rgb_now)
    ));
    let mut out = Picked::default();
    egui::Popup::menu(&response)
        .id(popup_id)
        .close_behavior(crate::editmenu::popup_close(
            ui.ctx(),
            egui::PopupCloseBehavior::CloseOnClickOutside,
        ))
        .show(|ui| {
            out = popup_body(ui, id, rgba, alpha);
        });
    // Closing the popup ends the pick too.
    if open && !egui::Popup::is_id_open(ui.ctx(), popup_id) {
        out.finished = true;
    }
    if out.finished {
        let c = [rgba[0], rgba[1], rgba[2]];
        ui.ctx().data_mut(|d| {
            let list: &mut Vec<[u8; 3]> = d.get_temp_mut_or_default(picked_id());
            if !list.contains(&c) {
                list.push(c);
            }
        });
    }
    out
}

/// A colour button with the full picker and the hex field beside it: the control for every
/// text colour.
pub(crate) fn colour_row(ui: &mut egui::Ui, name: &str, rgba: &mut [u8; 4]) -> Picked {
    colour_row_with(ui, name, rgba, true)
}

/// Whether no colour (or other live) pick is going on: nothing held, no field busy and no
/// popup open. A live change still waiting to become an undo step can be recorded then.
pub(crate) fn pick_settled(ctx: &egui::Context) -> bool {
    colour_idle(ctx) && !egui::Popup::is_any_open(ctx) && !crate::editmenu::is_open(ctx)
}

/// sRGB numbers 0..=1 as codes 0..=255 (rounded; out-of-range numbers are clamped).
pub(crate) fn srgb_to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The colour control for settings kept as sRGB numbers 0..=1, as shown on screen (layer
/// effects, live filters, adjustments, fill layers): the colour button with the full picker
/// and the hex field beside it. `name` is what screen readers call the button. The numbers
/// only change when the colour does, so a setting that was never touched keeps its precision.
pub(crate) fn colour_row_srgb(ui: &mut egui::Ui, name: &str, rgb: &mut [f32; 3]) -> Picked {
    let c = srgb_to_u8(*rgb);
    let mut rgba = [c[0], c[1], c[2], 255];
    let picked = colour_row_with(ui, name, &mut rgba, false);
    if picked.changed && rgba[..3] != c {
        *rgb = [rgba[0], rgba[1], rgba[2]].map(|v| f32::from(v) / 255.0);
    }
    picked
}

/// The colour button with the full picker (hex field inside it) for an opaque sRGB colour.
pub(crate) fn colour_popup_rgb(ui: &mut egui::Ui, name: &str, rgb: &mut [u8; 3]) -> Picked {
    let mut rgba = [rgb[0], rgb[1], rgb[2], 255];
    let picked = colour_popup(ui, name, &mut rgba, false);
    rgb.copy_from_slice(&rgba[..3]);
    picked
}

/// `colour_row`, with or without the opacity in the popup.
fn colour_row_with(ui: &mut egui::Ui, name: &str, rgba: &mut [u8; 4], alpha: bool) -> Picked {
    let a = colour_popup(ui, name, rgba, alpha);
    let mut rgb = [rgba[0], rgba[1], rgba[2]];
    let id = ui.auto_id_with(("colour_hex", name));
    let b = hex_field(ui, id, &mut rgb);
    if b.changed {
        rgba[..3].copy_from_slice(&rgb);
    }
    a.or(b)
}

/// What the popup picker shows.
fn popup_body(ui: &mut egui::Ui, id: egui::Id, rgba: &mut [u8; 4], alpha: bool) -> Picked {
    ui.set_width(250.0);
    let mode_id = egui::Id::new("nvp_colour_popup_mode");
    let model_id = egui::Id::new("nvp_colour_popup_model");
    let mut mode: ColorMode = ui.data(|d| d.get_temp(mode_id)).unwrap_or(ColorMode::Wheel);
    let mut model: ColorModel = ui.data(|d| d.get_temp(model_id)).unwrap_or_default();
    let mut rgb = [rgba[0], rgba[1], rgba[2]];
    let start = rgb;
    let mut out = Picked::default();
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(36.0, 22.0), Sense::hover());
        egui::color_picker::show_color_at(
            ui.painter(),
            Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], rgba[3]),
            r,
        );
        out = out.or(hex_field(ui, id.with("hex"), &mut rgb));
        if ui
            .button("Copy")
            .on_hover_text("Copy the colour code")
            .clicked()
        {
            ui.ctx().copy_text(crate::swatches::hex(rgb));
        }
    });
    ui.horizontal_wrapped(|ui| {
        for m in ColorMode::ALL {
            if ui.selectable_label(mode == m, m.label()).clicked() {
                mode = m;
            }
        }
    });
    if mode == ColorMode::Sliders {
        ui.horizontal_wrapped(|ui| {
            for m in ColorModel::ALL {
                if ui.selectable_label(model == m, m.label()).clicked() {
                    model = m;
                }
            }
        });
    }
    ui.data_mut(|d| {
        d.insert_temp(mode_id, mode);
        d.insert_temp(model_id, model);
    });
    ui.add_space(4.0);
    if picker_body(ui, mode, model, &mut rgb, start) {
        out.changed = true;
    }
    if alpha {
        ui.horizontal(|ui| {
            ui.label("Opacity");
            let mut t = f32::from(rgba[3]) / 255.0;
            let solid = to32(rgb);
            if track_slider(ui, &mut t, 120.0, &|t| {
                let a = (t * 255.0).round() as u8;
                Color32::from_rgba_unmultiplied(solid.r(), solid.g(), solid.b(), a.max(40))
            }) {
                rgba[3] = (t * 255.0).round() as u8;
                out.changed = true;
            }
            let mut pct = (t * 100.0).round();
            if crate::theme::label_as(
                ui.add_field(
                    egui::DragValue::new(&mut pct)
                        .range(0.0..=100.0)
                        .suffix(" %"),
                ),
                "Opacity",
            )
            .changed()
            {
                rgba[3] = (pct / 100.0 * 255.0).round() as u8;
                out.changed = true;
            }
        });
    }
    let extras: PickerExtras = ui.data(|d| d.get_temp(extras_id())).unwrap_or_default();
    let mut clicked: Option<[u8; 3]> = None;
    let mut row = |ui: &mut egui::Ui, title: &str, colours: &[[u8; 3]]| {
        if colours.is_empty() {
            return;
        }
        ui.add_space(4.0);
        ui.weak(title);
        let columns = 15usize;
        ui.spacing_mut().item_spacing = Vec2::splat(2.0);
        for chunk in colours.chunks(columns) {
            ui.horizontal(|ui| {
                for c in chunk {
                    if swatch(ui, *c, 14.0)
                        .on_hover_text(crate::swatches::hex(*c))
                        .clicked()
                    {
                        clicked = Some(*c);
                    }
                }
            });
        }
    };
    row(ui, "Recent", &extras.recent);
    let own_title = if extras.swatches_name.is_empty() {
        "My swatches".to_string()
    } else {
        extras.swatches_name.clone()
    };
    row(ui, &own_title, &extras.swatches);
    egui::CollapsingHeader::new("Palette")
        .id_salt(id.with("palette"))
        .default_open(false)
        .show(ui, |ui| {
            row(ui, "Colours", &palette("Colors"));
            row(ui, "Greys", &palette("Greys"));
        });
    if let Some(c) = clicked {
        rgb = c;
        out.changed = true;
        out.finished = true;
    }
    if rgb != start {
        rgba[..3].copy_from_slice(&rgb);
        out.changed = true;
    }
    out
}

/// The Colour panel.
pub fn color_panel(ui: &mut egui::Ui, app: &mut Ui) {
    let target = app.color_target;
    let fill = app.panel_colour(ColorTarget::Fill);
    let stroke = app.panel_colour(ColorTarget::Stroke);
    let current = if target == ColorTarget::Fill {
        fill
    } else {
        stroke
    };
    let mut rgb = [current[0], current[1], current[2]];
    // The colour Delta E is measured against: the last picked one, else the other of fill and
    // stroke.
    let other = if target == ColorTarget::Fill {
        stroke
    } else {
        fill
    };
    let reference = app
        .eyedropper
        .recent
        .first()
        .copied()
        .unwrap_or([other[0], other[1], other[2]]);
    let mut alpha = current[3];
    let mut changed = false;
    let mut finished = false;
    ui.vertical(|ui| {
        // In a low dock the rows close up, so the panel shows whole next to five layer rows.
        if crate::layout::is_low(ui.ctx()) {
            ui.spacing_mut().item_spacing.y = 3.0;
        }
        // One row: fill/stroke, swap, pick, menu, then the colour code (on a row of its own
        // when the dock is too narrow for the whole code beside the buttons).
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(t) = indicator(ui, fill, stroke, target) {
                app.color_target = t;
            }
            // Swap fill and stroke. Square icon buttons, so the row with the colour code fits
            // the dock down to about 240 pt.
            if glyph_button(ui, "Swap the fill and the stroke colour", paint_swap).clicked() {
                app.set_panel_colour(ColorTarget::Fill, stroke);
                app.set_panel_colour(ColorTarget::Stroke, fill);
                app.finish_panel_colour([stroke[0], stroke[1], stroke[2]]);
            }
            if crate::theme::named(
                ui.add(
                    egui::Button::image(
                        crate::icons::Icon::Eyedropper.image(16.0, crate::theme::tokens().text),
                    )
                    .min_size(Vec2::splat(crate::theme::CONTROL)),
                ),
                "Pick a colour from the picture",
            )
            .on_hover_text("Pick a colour from the picture")
            .clicked()
            {
                app.start_panel_pick(target);
            }
            menu_button(ui, app, rgb);
            if ui.available_width() < HEX_FIELD_WIDTH {
                ui.end_row();
            }
            let id = ui.id().with("hex");
            let picked = hex_field(ui, id, &mut rgb);
            changed |= picked.changed;
            finished |= picked.finished && picked.changed;
        });
        if picker_body(ui, app.color_mode, app.color_model, &mut rgb, reference) {
            changed = true;
        }
        ui.horizontal(|ui| {
            ui.label("Opacity");
            let mut t = f32::from(alpha) / 255.0;
            let transparent = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], 0);
            let solid = to32(rgb);
            let _ = transparent;
            if track_slider(
                ui,
                &mut t,
                (ui.available_width() - OPACITY_FIELD - 2.0 * ui.spacing().item_spacing.x)
                    .clamp(60.0, 200.0),
                &|t| {
                    let a = (t * 255.0).round() as u8;
                    Color32::from_rgba_unmultiplied(solid.r(), solid.g(), solid.b(), a.max(40))
                },
            ) {
                alpha = (t * 255.0).round() as u8;
                changed = true;
            }
            let mut pct = (t * 100.0).round();
            if crate::theme::label_as(
                ui.add_sized(
                    Vec2::new(OPACITY_FIELD, crate::theme::CONTROL),
                    |ui: &mut egui::Ui| {
                        ui.add_field(
                            egui::DragValue::new(&mut pct)
                                .range(0.0..=100.0)
                                .suffix(" %"),
                        )
                    },
                ),
                "Opacity",
            )
            .changed()
            {
                alpha = (pct / 100.0 * 255.0).round() as u8;
                changed = true;
                finished = true;
            }
        });
    });
    if changed {
        app.set_panel_colour(app.color_target, [rgb[0], rgb[1], rgb[2], alpha]);
    }
    if finished || (!changed && !Ui::colour_busy(ui.ctx()) && !app.vector_edit.is_empty()) {
        app.finish_panel_colour(rgb);
    } else if !changed && !Ui::colour_busy(ui.ctx()) && app.pending_recent == Some(rgb) {
        app.pending_recent = None;
    }
    if changed {
        app.pending_recent = Some(rgb);
    } else if !Ui::colour_busy(ui.ctx())
        && let Some(c) = app.pending_recent.take()
    {
        app.remember_colour(c);
    }
}

/// The least width the text of a colour code field gets: the whole `#RRGGBB` (a narrower field
/// showed `#0000` in the docked panel at its least width).
const HEX_TEXT_MIN: f32 = 66.0;
/// The room the Colour panel's colour code needs beside its buttons (the text, its frame and the
/// space before it); with less it goes to the next row.
const HEX_FIELD_WIDTH: f32 = 70.0 + 12.0;

/// Width of the opacity number of the Colour panel.
const OPACITY_FIELD: f32 = 52.0;

/// The menu of the panel: view, copy, swatches, harmonies, model, panels.
fn menu_button(ui: &mut egui::Ui, app: &mut Ui, rgb: [u8; 3]) {
    let button = egui::Button::new("").min_size(Vec2::splat(crate::theme::CONTROL));
    let (r, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
        for m in ColorMode::ALL {
            if ui
                .selectable_label(app.color_mode == m, m.label())
                .clicked()
            {
                app.color_mode = m;
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Copy Colour to Clipboard as Hex").clicked() {
            ui.ctx().copy_text(crate::swatches::hex(rgb));
            ui.close();
        }
        ui.separator();
        if ui.button("Add Colour to Swatches").clicked() {
            app.swatches.add(rgb);
            app.message = Some(format!(
                "Colour added to the palette {}",
                app.swatches.active().name
            ));
            ui.close();
        }
        ui.menu_button("Add Harmony to Swatches", |ui| {
            for h in Harmony::ALL {
                let colours = h.colours(rgb);
                ui.label(h.label());
                let r = ui
                    .horizontal(|ui| {
                        for c in &colours {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                            ui.painter().rect_filled(rect, 3.0, to32(*c));
                        }
                    })
                    .response
                    .interact(Sense::click());
                if r.clicked() {
                    for c in colours {
                        app.swatches.add(c);
                    }
                    app.message = Some(format!(
                        "{} added to the palette {}",
                        h.label(),
                        app.swatches.active().name
                    ));
                    ui.close();
                }
                ui.add_space(2.0);
            }
        });
        ui.separator();
        ui.menu_button("Advanced", |ui| {
            ui.label("Colour model of the sliders");
            for m in ColorModel::ALL {
                if ui
                    .selectable_label(app.color_model == m, m.label())
                    .clicked()
                {
                    app.color_model = m;
                    app.color_mode = ColorMode::Sliders;
                    ui.close();
                }
            }
        });
        ui.menu_button("Panels…", |ui| {
            for tab in crate::panels::Tab::ALL {
                let open = app.open_panels.contains(&tab);
                if ui.selectable_label(open, tab.name()).clicked() {
                    app.panel_request = Some(if open {
                        crate::layout::PanelRequest::Toggle(tab)
                    } else {
                        crate::layout::PanelRequest::Show(tab)
                    });
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.button("Close").clicked() {
            app.panel_request = Some(crate::layout::PanelRequest::Toggle(
                crate::panels::Tab::Color,
            ));
            ui.close();
        }
        if ui.button("Close Panel Group").clicked() {
            app.panel_request = Some(crate::layout::PanelRequest::CloseGroupOf(
                crate::panels::Tab::Color,
            ));
            ui.close();
        }
    });
    let colour = ui.style().interact(&r).fg_stroke.color;
    paint_dots(ui.painter(), r.rect, colour);
    crate::theme::named(r, "Colour panel menu").on_hover_text("View, copy, swatches, harmonies");
}

/// A square button one control high whose picture `paint` draws (for marks the icon set does
/// not have). `name` is its tooltip and what screen readers call it.
fn glyph_button(
    ui: &mut egui::Ui,
    name: &str,
    paint: fn(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let r = ui.add(egui::Button::new("").min_size(Vec2::splat(crate::theme::CONTROL)));
    let colour = ui.style().interact(&r).fg_stroke.color;
    paint(ui.painter(), r.rect, colour);
    crate::theme::named(r, name).on_hover_text(name)
}

/// Two arrows the opposite way: swap.
fn paint_swap(p: &egui::Painter, rect: Rect, colour: Color32) {
    let c = rect.center();
    let s = egui::Stroke::new(1.5, colour);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([c + Vec2::new(a.0, a.1), c + Vec2::new(b.0, b.1)], s);
    };
    line((-6.0, -3.0), (6.0, -3.0));
    line((6.0, -3.0), (3.0, -6.0));
    line((6.0, -3.0), (3.0, 0.0));
    line((6.0, 3.0), (-6.0, 3.0));
    line((-6.0, 3.0), (-3.0, 0.0));
    line((-6.0, 3.0), (-3.0, 6.0));
}

/// Three dots in a row: a menu.
fn paint_dots(p: &egui::Painter, rect: Rect, colour: Color32) {
    for dx in [-5.0, 0.0, 5.0] {
        p.circle_filled(rect.center() + Vec2::new(dx, 0.0), 1.6, colour);
    }
}

// ----------------------------------------------------------------------------- the swatches

/// The built-in palettes the Swatches panel offers besides the person's own.
pub const PALETTES: [&str; 3] = ["Colors", "Greys", "Pastels"];

/// `Ui::palette` when the panel shows the person's chosen palette (`Ui::swatches`).
pub const OWN_PALETTE: &str = "My Swatches";

/// The colours of a built-in palette, row by row.
pub fn palette(name: &str) -> Vec<[u8; 3]> {
    match name {
        "Colors" => {
            let mut v = Vec::new();
            for row in 0..9 {
                for col in 0..15 {
                    let h = col as f32 * 24.0;
                    let s = 1.0 - row as f32 * 0.07;
                    let val = 1.0 - row as f32 * 0.07;
                    v.push(hsv_to_rgb([h, s, val]));
                }
            }
            v
        }
        "Greys" => (0..16).map(|i| [(i * 17) as u8; 3]).collect(),
        "Pastels" => {
            let mut v = Vec::new();
            for row in 0..4 {
                for col in 0..15 {
                    v.push(hsv_to_rgb([
                        col as f32 * 24.0,
                        0.18 + row as f32 * 0.1,
                        1.0,
                    ]));
                }
            }
            v
        }
        _ => Vec::new(),
    }
}

/// The Swatches panel.
pub fn swatches_panel(ui: &mut egui::Ui, app: &mut Ui) {
    let mut picked: Option<[u8; 3]> = None;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            let target = app.color_target;
            let cur = app.panel_colour(target);
            let (r, _) = ui.allocate_exact_size(Vec2::new(30.0, 20.0), Sense::hover());
            ui.painter()
                .rect_filled(r, 4.0, to32([cur[0], cur[1], cur[2]]));
            ui.label(match target {
                ColorTarget::Fill => "Fill",
                ColorTarget::Stroke => "Stroke",
            });
            if ui.button("Switch").clicked() {
                app.color_target = match target {
                    ColorTarget::Fill => ColorTarget::Stroke,
                    ColorTarget::Stroke => ColorTarget::Fill,
                };
            }
        });
        ui.add_space(4.0);
        ui.label("Recent");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(3.0);
            if app.recent_colours.is_empty() {
                ui.weak("Colours you use show up here");
            }
            for c in app.recent_colours.clone() {
                if swatch(ui, c, 18.0).clicked() {
                    picked = Some(c);
                }
            }
        });
        ui.add_space(6.0);
        own_palette_controls(ui, app);
        ui.add_space(4.0);
        let needle = app
            .swatch_search
            .trim()
            .trim_start_matches('#')
            .to_lowercase();
        let own = app.palette == OWN_PALETTE;
        let colours: Vec<[u8; 3]> = if own {
            app.swatches.colors().to_vec()
        } else {
            palette(&app.palette)
        };
        let mut remove = None;
        let columns = 15usize;
        let cell = ((ui.available_width() - 2.0 * (columns as f32 - 1.0)) / columns as f32)
            .floor()
            .clamp(10.0, 24.0);
        let shown: Vec<(usize, [u8; 3])> = colours
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, c)| {
                needle.is_empty()
                    || crate::swatches::hex(*c)
                        .trim_start_matches('#')
                        .to_lowercase()
                        .contains(&needle)
            })
            .collect();
        ui.spacing_mut().item_spacing = Vec2::splat(2.0);
        for row in shown.chunks(columns) {
            ui.horizontal(|ui| {
                for (i, c) in row {
                    let r = swatch(ui, *c, cell).on_hover_text(crate::swatches::hex(*c));
                    if r.clicked() {
                        picked = Some(*c);
                    }
                    if own {
                        let i = *i;
                        r.context_menu(|ui| {
                            if ui.button("Remove").clicked() {
                                remove = Some(i);
                                ui.close();
                            }
                        });
                    }
                }
            });
        }
        if let Some(i) = remove {
            app.swatches.remove(i);
        }
        ui.add_space(6.0);
        crate::theme::label_as(
            ui.add_field(
                egui::TextEdit::singleline(&mut app.swatch_search)
                    .hint_text("Search by colour code")
                    .desired_width(ui.available_width().min(220.0)),
            ),
            "Search swatches",
        );
        ui.add_space(6.0);
        if let Some(c) = crate::colourpanel::document_colours(ui, app) {
            picked = Some(c);
        }
    });
    if let Some(c) = picked {
        let a = app.panel_colour(app.color_target)[3];
        app.set_panel_colour(app.color_target, [c[0], c[1], c[2], a]);
        app.finish_panel_colour(c);
    }
}

/// The palette chooser (built-in palettes, then the person's own) and, for an own palette, its
/// name and the buttons to add a colour and to make, copy, delete or reset palettes.
fn own_palette_controls(ui: &mut egui::Ui, app: &mut Ui) {
    let own = app.palette == OWN_PALETTE;
    let shown = if own {
        app.swatches.active().name.clone()
    } else {
        app.palette.clone()
    };
    let mut choose_own: Option<usize> = None;
    let combo = egui::ComboBox::from_id_salt("palette_choice")
        .selected_text(shown)
        .width(ui.available_width().min(220.0))
        .show_ui(ui, |ui| {
            for p in PALETTES {
                ui.selectable_value(&mut app.palette, p.to_string(), p);
            }
            ui.separator();
            ui.weak("My palettes");
            let active = app.swatches.active_index();
            for (i, p) in app.swatches.palettes().iter().enumerate() {
                if ui
                    .selectable_label(own && i == active, &p.name)
                    .on_hover_text(format!("{} colours", p.colors.len()))
                    .clicked()
                {
                    choose_own = Some(i);
                }
            }
        });
    crate::theme::label_as(combo.response, "Palette");
    if let Some(i) = choose_own {
        app.palette = OWN_PALETTE.into();
        app.select_swatch_palette(i);
    }
    if app.palette != OWN_PALETTE {
        if ui
            .button("My palettes")
            .on_hover_text("Show your own palettes, kept for every document")
            .clicked()
        {
            app.palette = OWN_PALETTE.into();
        }
        return;
    }
    let index = app.swatches.active_index();
    let name_key = ui.id().with("own_palette_name");
    let current = app.swatches.active().name.clone();
    let mut name: String = ui
        .data_mut(|d| d.get_temp::<(usize, String, String)>(name_key))
        .filter(|(i, was, _)| *i == index && *was == current)
        .map(|(_, _, typed)| typed)
        .unwrap_or_else(|| current.clone());
    let mut result: Option<Result<(), String>> = None;
    ui.horizontal(|ui| {
        ui.label("Name");
        let r = ui
            .add_field(egui::TextEdit::singleline(&mut name).desired_width(140.0))
            .named("Palette name");
        if r.lost_focus() && name != current {
            result = Some(app.rename_swatch_palette(index, &name).map(|_| ()));
            ui.data_mut(|d| d.remove_temp::<(usize, String, String)>(name_key));
        } else {
            ui.data_mut(|d| d.insert_temp(name_key, (index, current.clone(), name.clone())));
        }
    });
    let confirm_key = ui.id().with("own_palette_delete");
    let confirming = ui.data(|d| d.get_temp::<usize>(confirm_key)) == Some(index);
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Add")
            .on_hover_text("Add the current colour to this palette")
            .clicked()
        {
            let c = app.panel_colour(app.color_target);
            app.swatches.add([c[0], c[1], c[2]]);
        }
        if ui
            .button("New")
            .on_hover_text("Make a new, empty palette")
            .clicked()
        {
            result = Some(app.new_swatch_palette().map(|_| ()));
        }
        if ui
            .button("Duplicate")
            .on_hover_text("Copy this palette")
            .clicked()
        {
            result = Some(app.duplicate_swatch_palette(index).map(|_| ()));
        }
        let last = app.swatches.palettes().len() <= 1;
        if ui
            .add_enabled(!last, egui::Button::new("Delete"))
            .on_hover_text("Delete this palette")
            .on_disabled_hover_text("The last palette cannot be deleted")
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(confirm_key, index));
        }
        if ui
            .button("Reset")
            .on_hover_text("Give this palette the starter colours")
            .clicked()
        {
            app.swatches.reset();
        }
    });
    if confirming {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Delete {current} for good?"));
            if ui.button("Delete palette").clicked() {
                result = Some(app.delete_swatch_palette(index));
                ui.data_mut(|d| d.remove_temp::<usize>(confirm_key));
            }
            if ui.button("Keep").clicked() {
                ui.data_mut(|d| d.remove_temp::<usize>(confirm_key));
            }
        });
    }
    if let Some(Err(e)) = result {
        app.message = Some(e);
    }
}

pub(crate) fn swatch(ui: &mut egui::Ui, c: [u8; 3], size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    ui.painter().rect_filled(rect, 2.0, to32(c));
    if response.hovered() {
        ui.painter().rect_stroke(
            rect,
            2.0,
            Stroke::new(1.5, Color32::WHITE),
            egui::StrokeKind::Outside,
        );
    }
    response
}

// ------------------------------------------------------------------------ stroke, appearance

/// What the stroke / appearance panels edit: the look of the active selected shape, else the look
/// the next shape gets.
fn look_in_use(app: &mut Ui) -> (VectorStyle, bool) {
    if let Some(id) = app.selected_shapes().last().copied()
        && let Some(d) = app.doc.vector(id)
    {
        return (VectorStyle::of(d), true);
    }
    (app.vector_style.clone(), false)
}

/// Puts a changed look on the selected shapes (live) and on the next-shape style.
fn apply_look(app: &mut Ui, old: &VectorStyle, new: &VectorStyle, on_shapes: bool) {
    if on_shapes {
        app.restyle_selected(old, new);
    }
    app.vector_style.stroke_on = new.stroke_on;
    app.vector_style.stroke = new.stroke;
    app.vector_style.width = new.width;
    app.vector_style.cap = new.cap;
    app.vector_style.join = new.join;
    app.vector_style.brush = new.brush.clone();
    app.vector_style.fill_on = new.fill_on;
}

fn end_look_edit(ui: &egui::Ui, app: &mut Ui, changed: bool, finished: bool) {
    let busy = Ui::colour_busy(ui.ctx());
    if finished || (!changed && !busy && !app.vector_edit.is_empty()) {
        app.commit_vector_edit("Edit stroke");
    }
}

/// The Stroke panel.
pub fn stroke_panel(ui: &mut egui::Ui, app: &mut Ui) {
    use nvp_core::{LineCap, LineJoin};
    let (original, on_shapes) = look_in_use(app);
    let mut style = original.clone();
    let mut finished = false;
    let shapes = app.selected_shapes();
    let dashed = shapes
        .last()
        .and_then(|id| app.doc.vector(*id))
        .and_then(|d| d.stroke.as_ref())
        .is_some_and(|s| !s.dash.is_empty());
    let mut text_on_path = false;
    ui.vertical(|ui| {
        if !on_shapes {
            ui.weak("The next shape you draw. Select a shape to change it.");
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Style");
            let kind = if !style.stroke_on {
                0
            } else if style.brush.is_some() {
                4
            } else if dashed {
                2
            } else {
                1
            };
            for (k, label) in [
                (0, "None"),
                (1, "Solid"),
                (2, "Dashed"),
                (3, "Dotted"),
                (4, "Brush"),
            ] {
                let selected = kind == k || (k == 3 && false);
                if ui.selectable_label(selected, label).clicked() {
                    match k {
                        0 => style.stroke_on = false,
                        1 => {
                            style.stroke_on = true;
                            style.brush = None;
                            set_dash(app, &shapes, Dash::Solid);
                        }
                        2 | 3 => {
                            style.stroke_on = true;
                            style.brush = None;
                            set_dash(
                                app,
                                &shapes,
                                if k == 2 { Dash::Dashed } else { Dash::Dotted },
                            );
                        }
                        _ => {
                            style.stroke_on = true;
                            if style.brush.is_none() {
                                style.brush = Some(nvp_core::PathBrush::tapered());
                            }
                        }
                    }
                    finished = true;
                }
            }
            if on_shapes {
                text_on_path = crate::textpathui::line_option(ui);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Width");
            let mut w = style.width;
            crate::theme::label_as(
                ui.add(
                    crate::slider::Slider::new(&mut w, 0.0..=100.0)
                        .logarithmic(true)
                        .suffix(" px"),
                ),
                "Stroke width",
            );
            if (w - style.width).abs() > f32::EPSILON {
                style.width = w;
                style.stroke_on = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Cap");
            for (cap, name) in [
                (LineCap::Round, "Round"),
                (LineCap::Butt, "Flat"),
                (LineCap::Square, "Square"),
            ] {
                if ui.selectable_label(style.cap == cap, name).clicked() {
                    style.cap = cap;
                    finished = true;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Join");
            for (join, name) in [
                (LineJoin::Round, "Round"),
                (LineJoin::Miter, "Sharp"),
                (LineJoin::Bevel, "Cut"),
            ] {
                if ui.selectable_label(style.join == join, name).clicked() {
                    style.join = join;
                    finished = true;
                }
            }
        });
        if on_shapes {
            let miter = shapes
                .last()
                .and_then(|id| app.doc.vector(*id))
                .and_then(|d| d.stroke.as_ref())
                .map_or(4.0, |s| s.miter_limit);
            let mut m = miter;
            ui.horizontal(|ui| {
                ui.label("Miter");
                ui.add_field(egui::DragValue::new(&mut m).range(1.0..=20.0).speed(0.05))
                    .named("Miter");
            });
            if (m - miter).abs() > 1e-4 {
                app.edit_shapes(&shapes, "Edit stroke", |cur| {
                    let mut d = cur.clone();
                    if let Some(s) = &mut d.stroke {
                        s.miter_limit = m;
                    }
                    d
                });
            }
        }
        if on_shapes && style.stroke_on && style.brush.is_none() {
            let (dash, width) = shapes
                .last()
                .and_then(|id| app.doc.vector(*id))
                .and_then(|d| d.stroke.as_ref())
                .map_or((Vec::new(), 1.0), |s| (s.dash.clone(), s.width));
            if let Some(edit) = crate::strokeui::dash_editor(ui, &dash, width) {
                crate::vectorui::apply_dash_edit(app, &shapes, &edit, "Edit stroke");
            }
            if dashed {
                crate::strokeui::dash_offset_row(ui, &mut style.opts);
            }
        }
        if on_shapes && style.stroke_on && stroke_paint_row(ui, app, &shapes) {
            finished = true;
        }
        if style.stroke_on && style.brush.is_some() {
            ui.separator();
            let mut changed = false;
            changed |= crate::vectorui::brush_combo(ui, "stroke_panel_brush", &mut style.brush);
            changed |= crate::vectorui::brush_params(ui, &mut style.brush);
            if changed {
                finished = false;
            }
        }
        if style.stroke_on {
            ui.separator();
            let e = crate::strokeui::controls(ui, &mut style.opts, &style.brush);
            if e.changed && e.discrete {
                finished = true;
            }
        }
    });
    let changed = style != original;
    if changed {
        apply_look(app, &original, &style, on_shapes);
    }
    end_look_edit(ui, app, changed, finished && changed);
    if text_on_path {
        app.text_on_selected_path();
    }
}

/// The "Paint" rows of the Stroke panel: Solid, Linear, Radial or Pattern for the outline of
/// every selected shape. A switch is one undo step; gradient stops, spread and pattern settings
/// are live while dragging and end as one step. Returns true when a discrete change was made
/// (the caller then ends the edit).
fn stroke_paint_row(ui: &mut egui::Ui, app: &mut Ui, shapes: &[nvp_core::LayerId]) -> bool {
    use crate::vectorui::FillKind;
    use nvp_core::Paint;
    let Some(current) = shapes
        .last()
        .and_then(|id| app.doc.vector(*id))
        .and_then(|d| d.stroke.as_ref())
        .map(|s| s.paint.clone())
    else {
        return false;
    };
    let kind_of = |p: &Paint| match p {
        Paint::Solid(_) => FillKind::Solid,
        Paint::Linear { .. } => FillKind::Linear,
        Paint::Radial { .. } => FillKind::Radial,
        Paint::Pattern(_) => FillKind::Pattern,
    };
    let kind = kind_of(&current);
    let mut switched = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("Paint");
        for (k, name) in [
            (FillKind::Solid, "Solid"),
            (FillKind::Linear, "Linear"),
            (FillKind::Radial, "Radial"),
            (FillKind::Pattern, "Pattern"),
        ] {
            if ui.selectable_label(kind == k, name).clicked() && kind != k {
                switched = Some(k);
            }
        }
    });
    if let Some(k) = switched {
        app.edit_shapes(shapes, "Edit stroke", |cur| {
            let mut d = cur.clone();
            let b = nvp_vector::bounds(cur).unwrap_or(nvp_core::Rect {
                x0: 0.0,
                y0: 0.0,
                x1: 100.0,
                y1: 100.0,
            });
            if let Some(s) = &mut d.stroke {
                s.paint = crate::vectorui::paint_of_kind(&s.paint, k, b);
            }
            d
        });
        return true;
    }
    if let Paint::Pattern(pp) = &current
        && let Some((new, discrete)) = crate::vectorui::pattern_panel(ui, pp, &mut app.patterns)
    {
        app.edit_shapes_live(shapes, |cur| {
            let mut d = cur.clone();
            if let Some(s) = &mut d.stroke {
                s.paint = Paint::Pattern(new.clone());
            }
            d
        });
        if discrete {
            app.commit_vector_edit("Edit stroke");
            return true;
        }
    }
    if let Paint::Linear { stops, spread, .. } | Paint::Radial { stops, spread, .. } = &current {
        if let Some(sp) = crate::vectorui::spread_row(ui, *spread) {
            app.edit_shapes(shapes, "Edit stroke", |cur| {
                let mut d = cur.clone();
                if let Some(s) = &mut d.stroke
                    && let Paint::Linear { spread, .. } | Paint::Radial { spread, .. } =
                        &mut s.paint
                {
                    *spread = sp;
                }
                d
            });
            return true;
        }
        let mut message = None;
        let edited =
            crate::vectorui::stop_editor(ui, stops, &mut app.gradient_presets, &mut message);
        if message.is_some() {
            app.message = message;
        }
        if let Some((new, discrete)) = edited {
            app.edit_shapes_live(shapes, |cur| {
                let mut d = cur.clone();
                if let Some(s) = &mut d.stroke
                    && let Paint::Linear { stops, .. } | Paint::Radial { stops, .. } = &mut s.paint
                {
                    stops.clone_from(&new);
                }
                d
            });
            if discrete {
                app.commit_vector_edit("Edit stroke");
                return true;
            }
        }
        ui.weak("The gradient runs over the shape's box; drag its square handles with the Node tool, or use shape_set_gradient");
    }
    false
}

#[derive(Clone, Copy)]
enum Dash {
    Solid,
    Dashed,
    Dotted,
}

fn set_dash(app: &mut Ui, shapes: &[nvp_core::LayerId], kind: Dash) {
    if shapes.is_empty() {
        return;
    }
    app.edit_shapes(shapes, "Edit stroke", |cur| {
        let mut d = cur.clone();
        if let Some(s) = &mut d.stroke {
            s.dash = match kind {
                Dash::Solid => Vec::new(),
                Dash::Dashed => vec![s.width.max(1.0) * 2.0, s.width.max(1.0) * 2.0],
                Dash::Dotted => vec![0.01, s.width.max(1.0) * 2.0],
            };
            if matches!(kind, Dash::Dotted) {
                s.cap = nvp_core::LineCap::Round;
            }
        }
        d
    });
}

/// The Appearance panel: the fill and the stroke of the shape as two rows.
pub fn appearance_panel(ui: &mut egui::Ui, app: &mut Ui) {
    let (original, on_shapes) = look_in_use(app);
    let mut style = original.clone();
    let mut finished = false;
    if !on_shapes {
        ui.weak("The next shape you draw. Select a shape to change it.");
    }
    let target = app.color_target;
    let mut pick = None;
    let mut row =
        |ui: &mut egui::Ui, on: &mut bool, colour: [u8; 4], text: String, which: ColorTarget| {
            let selected = target == which;
            let shown = format!("Show {text}");
            ui.horizontal(|ui| {
                let fill = if selected {
                    crate::theme::selection()
                } else {
                    ui.visuals().widgets.inactive.bg_fill
                };
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width() - 34.0, 34.0),
                    Sense::click(),
                );
                ui.painter().rect_filled(rect, 6.0, fill);
                let sw = Rect::from_min_size(rect.min + Vec2::new(8.0, 5.0), Vec2::splat(24.0));
                ui.painter()
                    .rect_filled(sw, 12.0, to32([colour[0], colour[1], colour[2]]));
                ui.painter().text(
                    Pos2::new(sw.right() + 10.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(13.0),
                    crate::theme::text_on(fill),
                );
                if response.clicked() {
                    pick = Some(which);
                }
                if crate::theme::label_as(ui.checkbox(on, ""), &shown)
                    .on_hover_text("Show or hide")
                    .changed()
                {
                    finished = true;
                }
            });
        };
    let stroke_text = format!(
        "Stroke: {:.1} px{}",
        style.width,
        if style.brush.is_some() { ", brush" } else { "" }
    );
    let (mut stroke_on, mut fill_on) = (style.stroke_on, style.fill_on);
    row(
        ui,
        &mut stroke_on,
        style.stroke,
        stroke_text,
        ColorTarget::Stroke,
    );
    row(
        ui,
        &mut fill_on,
        style.fill,
        "Fill: Solid".to_string(),
        ColorTarget::Fill,
    );
    style.stroke_on = stroke_on;
    style.fill_on = fill_on;
    if let Some(t) = pick {
        app.color_target = t;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!style.stroke_on, egui::Button::new("Add Stroke"))
            .clicked()
        {
            style.stroke_on = true;
            finished = true;
        }
        if ui
            .add_enabled(!style.fill_on, egui::Button::new("Add Fill"))
            .clicked()
        {
            style.fill_on = true;
            finished = true;
        }
        let which = app.color_target;
        let can_delete = match which {
            ColorTarget::Stroke => style.stroke_on,
            ColorTarget::Fill => style.fill_on,
        };
        if ui
            .add_enabled(can_delete, egui::Button::new("Delete"))
            .on_hover_text("Remove the chosen row")
            .clicked()
        {
            match which {
                ColorTarget::Stroke => style.stroke_on = false,
                ColorTarget::Fill => style.fill_on = false,
            }
            finished = true;
        }
    });
    let changed = style != original;
    if changed {
        apply_look(app, &original, &style, on_shapes);
    }
    let extras = if on_shapes {
        crate::appearanceui::extras_editor(ui, app)
    } else {
        Default::default()
    };
    end_look_edit(
        ui,
        app,
        changed || extras.changed,
        (finished && changed) || extras.discrete,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In every look a fill/stroke marker shows where it ends: either the swatch stands out
    /// from the edge line by itself, or the panel-coloured inner line does (against both the
    /// swatch and the edge). Black, white and mid grey swatches, the usual worst cases.
    #[test]
    fn every_marker_swatch_shows_its_edge_in_every_look() {
        use crate::theme::{Look, Mode, Tokens, contrast};
        let looks = [
            (Look::Frost, Mode::Dark),
            (Look::Frost, Mode::Light),
            (Look::Navy, Mode::Dark),
            (Look::Navy, Mode::Light),
            (Look::Rose, Mode::Dark),
            (Look::Rose, Mode::Light),
            (Look::Frost, Mode::HighContrast),
        ];
        for (pack, mode) in looks {
            let t = Tokens::pack(pack, mode);
            let edge = marker_edge(&t);
            for swatch in [
                Color32::BLACK,
                Color32::WHITE,
                Color32::from_gray(128),
                t.text,
                t.panel,
            ] {
                match marker_inner_line(&t, swatch) {
                    None => assert!(
                        contrast(swatch, edge) >= 3.0,
                        "{pack:?} {mode:?} {swatch:?}"
                    ),
                    Some(line) => {
                        assert!(
                            contrast(line, edge) >= 3.0,
                            "{pack:?} {mode:?} inner line vs edge"
                        );
                        // A swatch equal to the panel needs no line against itself: the edge
                        // outside already carries it.
                        if swatch != t.panel {
                            assert!(
                                contrast(line, swatch) >= 1.5,
                                "{pack:?} {mode:?} inner line vs {swatch:?}"
                            );
                        }
                    }
                }
            }
            // A black fill in a light look is exactly the case that ran together.
            if mode == Mode::Light {
                assert!(marker_inner_line(&t, Color32::BLACK).is_some());
            }
        }
    }

    /// Runs the wheel over a few frames: press at `at`, hold for two frames, let go. Returns
    /// the colour afterwards and the wheel's rectangle.
    fn press_wheel(hsv: [f32; 3], at: impl Fn(egui::Rect) -> Pos2) -> [f32; 3] {
        let ctx = egui::Context::default();
        let mut hsv = hsv;
        let mut rect = egui::Rect::NOTHING;
        let screen = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 400.0));
        let frame = |events: Vec<egui::Event>, hsv: &mut [f32; 3], rect: &mut egui::Rect| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |u| {
                egui::CentralPanel::default().show(u, |ui| {
                    ui.set_width(200.0);
                    let top = ui.cursor().min;
                    wheel(ui, hsv);
                    *rect = egui::Rect::from_min_size(top, Vec2::splat(200.0));
                });
            });
            out.textures_delta.clear();
        };
        frame(Vec::new(), &mut hsv, &mut rect);
        let p = at(rect);
        let button = |pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(p)], &mut hsv, &mut rect);
        frame(vec![button(true)], &mut hsv, &mut rect);
        frame(Vec::new(), &mut hsv, &mut rect);
        frame(vec![button(false)], &mut hsv, &mut rect);
        frame(Vec::new(), &mut hsv, &mut rect);
        hsv
    }

    #[test]
    fn a_click_on_the_hue_ring_keeps_saturation_and_value() {
        // A press on the right of the ring (hue about 0) with a pale blue chosen.
        let start = [210.0, 0.2, 0.8];
        let after = press_wheel(start, |r| {
            r.center() + Vec2::new(r.width() / 2.0 - 12.0, 0.0)
        });
        assert!(after[0] < 10.0 || after[0] > 350.0, "hue {after:?}");
        assert!(
            (after[1] - 0.2).abs() < 1e-4 && (after[2] - 0.8).abs() < 1e-4,
            "{after:?}"
        );
        // A press in the triangle still sets saturation and value and keeps the hue.
        let after = press_wheel(start, |r| r.center());
        assert!((after[0] - 210.0).abs() < 1e-3, "{after:?}");
        assert!((after[1] - 0.2).abs() > 1e-3 || (after[2] - 0.8).abs() > 1e-3);
    }

    #[test]
    fn colours_survive_the_round_trips_between_models() {
        for c in [
            [0, 0, 0],
            [255, 255, 255],
            [200, 30, 90],
            [12, 200, 255],
            [128, 128, 128],
            [255, 0, 0],
        ] {
            let back = hsl_to_rgb(rgb_to_hsl(c));
            assert!(
                back.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 1),
                "hsl {c:?} {back:?}"
            );
            let back = hsv_to_rgb(rgb_to_hsv(c));
            assert!(
                back.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 1),
                "hsv {c:?} {back:?}"
            );
            let back = cmyk_to_rgb(rgb_to_cmyk(c));
            assert!(
                back.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 1),
                "cmyk {c:?} {back:?}"
            );
        }
        assert_eq!(rgb_to_hsl([255, 0, 0]), [0.0, 1.0, 0.5]);
        assert_eq!(rgb_to_hsv([0, 0, 255]), [240.0, 1.0, 1.0]);
        assert_eq!(rgb_to_cmyk([0, 0, 0]), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn harmonies_turn_the_hue_by_the_usual_angles() {
        let red = [255, 0, 0];
        let c = Harmony::Complementary.colours(red);
        assert_eq!(c[0], red);
        assert_eq!(c[1], [0, 255, 255]);
        let t = Harmony::Triadic.colours(red);
        assert_eq!(t, vec![red, [0, 255, 0], [0, 0, 255]]);
        assert_eq!(Harmony::Square.colours(red).len(), 4);
        assert_eq!(Harmony::Analogous.colours(red).len(), 3);
        let tints = Harmony::Tints.colours([100, 50, 200]);
        assert_eq!(tints.len(), 7);
        assert_eq!(tints[0], [100, 50, 200]);
        assert_eq!(tints[6], [255, 255, 255]);
        assert_eq!(Harmony::Shades.colours([100, 50, 200])[6], [0, 0, 0]);
        let tones = Harmony::Tones.colours([255, 0, 0]);
        assert_eq!(tones[6][0], tones[6][1], "tones end on grey");
    }

    #[test]
    fn hex_is_read_with_or_without_a_hash_and_in_short_form() {
        assert_eq!(parse_hex("#FF8000"), Some([255, 128, 0]));
        assert_eq!(parse_hex("ff8000"), Some([255, 128, 0]));
        assert_eq!(parse_hex(" #f80 "), Some([255, 136, 0]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("gg0000"), None);
    }

    #[test]
    fn palettes_have_colours_and_the_default_is_the_big_grid() {
        assert_eq!(palette("Colors").len(), 15 * 9);
        assert_eq!(palette("Greys").len(), 16);
        assert!(palette(OWN_PALETTE).is_empty(), "those are the user's own");
    }

    /// One frame of a picker drag as `sliders` / `picker_body` / `tints` do it: the numbers for
    /// the current colour, one of them changed, the colour made from them, the memory updated.
    /// `remember` off = the old behaviour (numbers worked out from the 8-bit colour every frame).
    fn drag(
        kept: &mut Option<ModelMemory>,
        rgb: &mut [u8; 3],
        model: &str,
        remember: bool,
        edit: impl FnOnce(&mut [f32; 4]),
    ) {
        let derive = match model {
            "hsl" => hsl4,
            "hsv" => hsv4,
            _ => rgb_to_cmyk,
        };
        let mut c = ModelMemory::coords(if remember { *kept } else { None }, *rgb, derive);
        edit(&mut c);
        *rgb = match model {
            "hsl" => hsl_to_rgb(three(c)),
            "hsv" => hsv_to_rgb(three(c)),
            _ => cmyk_to_rgb(c),
        };
        *kept = Some(ModelMemory {
            rgb: *rgb,
            coords: c,
        });
    }

    #[test]
    fn a_colour_dragged_through_grey_or_black_keeps_its_hue_and_saturation() {
        for remember in [true, false] {
            // HSL saturation of a blue down to 0 (grey) and back up.
            let start = hsl_to_rgb([210.0, 0.8, 0.5]);
            let (mut rgb, mut kept) = (start, None);
            drag(&mut kept, &mut rgb, "hsl", remember, |c| c[1] = 0.0);
            assert_eq!(rgb[0], rgb[2], "grey in between");
            drag(&mut kept, &mut rgb, "hsl", remember, |c| c[1] = 0.8);
            if remember {
                assert_eq!(rgb, start, "blue again");
            } else {
                // What the picker did before: the grey has hue 0, so the colour came back red.
                assert!(rgb[0] > rgb[2], "{rgb:?}");
            }
            // HSV value of a teal down into the near-black and back up.
            let start = hsv_to_rgb([187.0, 0.62, 0.9]);
            let (mut rgb, mut kept) = (start, None);
            drag(&mut kept, &mut rgb, "hsv", remember, |c| c[2] = 0.02);
            drag(&mut kept, &mut rgb, "hsv", remember, |c| c[2] = 0.9);
            if remember {
                assert_eq!(rgb, start);
            } else {
                assert_ne!(rgb, start, "the hue and saturation drifted");
            }
            // CMYK black up to 100 % and back: the inks are kept.
            let start = cmyk_to_rgb([0.1, 0.7, 0.9, 0.2]);
            let black = rgb_to_cmyk(start)[3];
            let (mut rgb, mut kept) = (start, None);
            drag(&mut kept, &mut rgb, "cmyk", remember, |c| c[3] = 1.0);
            assert_eq!(rgb, [0, 0, 0]);
            drag(&mut kept, &mut rgb, "cmyk", remember, |c| c[3] = black);
            assert_eq!(rgb == start, remember, "{rgb:?} {start:?}");
        }
    }

    #[test]
    fn the_numbers_of_a_dark_colour_can_be_stepped() {
        // The S number field of a very dark colour, one step at a time (what a DragValue does).
        for remember in [true, false] {
            let (mut rgb, mut kept) = (hsv_to_rgb([200.0, 0.5, 0.06]), None);
            // What the field shows first: the saturation of the 8-bit colour.
            let first = (rgb_to_hsv(rgb)[1] * 100.0).round();
            let want = (first + 10.0) / 100.0;
            for _ in 0..10 {
                drag(&mut kept, &mut rgb, "hsv", remember, |c| {
                    c[1] = ((c[1] * 100.0).round() + 1.0) / 100.0;
                });
            }
            let s = ModelMemory::coords(if remember { kept } else { None }, rgb, hsv4)[1];
            if remember {
                assert!(
                    (s - want).abs() < 1e-4,
                    "ten steps of 1 % from {first} %: {s}"
                );
            } else {
                // Before: every step was rounded away by the 15 codes left for this colour.
                assert!((s - want).abs() > 0.02, "{s} {want}");
            }
        }
    }

    #[test]
    fn the_kept_numbers_are_dropped_when_the_colour_changes_elsewhere() {
        let mut kept = None;
        let mut rgb = hsl_to_rgb([120.0, 0.5, 0.5]);
        drag(&mut kept, &mut rgb, "hsl", true, |c| c[1] = 0.0);
        // A swatch, the hex field or undo put another colour in: its own numbers are used.
        let other = [200, 40, 40];
        assert_eq!(ModelMemory::coords(kept, other, hsl4), hsl4(other));
    }
}
