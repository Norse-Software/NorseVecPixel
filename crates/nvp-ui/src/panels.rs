//! Dockable panels on the right: the tab names and the code that draws each panel.

use crate::theme::FieldExt as _;
use egui::{RichText, Ui as EguiUi};
use egui_dock::TabViewer;
use nvp_core::{
    Adjustment, BlendMode, Filter, LayerId, LayerKind, RenameLayer, SetAdjustment, SetBlendMode,
    SetFilter, SetLocked, SetOpacity, SetVisible,
};

use crate::app::Ui;
use crate::icons::Icon;
use crate::theme::Named;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Tab {
    Color,
    Swatches,
    Stroke,
    Appearance,
    Layers,
    Channels,
    Transform,
    Navigator,
    History,
    Histogram,
    Brushes,
    Shape,
    Artboards,
    Symbols,
    Styles,
    Export,
    Palette,
}

impl Tab {
    /// Every panel, in the order the Window menu lists them.
    pub const ALL: [Tab; 17] = [
        Tab::Layers,
        Tab::Brushes,
        Tab::Color,
        Tab::Swatches,
        Tab::Palette,
        Tab::Stroke,
        Tab::Appearance,
        Tab::Histogram,
        Tab::Channels,
        Tab::Transform,
        Tab::Shape,
        Tab::Artboards,
        Tab::Symbols,
        Tab::Styles,
        Tab::Export,
        Tab::Navigator,
        Tab::History,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tab::Color => "Colour",
            Tab::Swatches => "Swatches",
            Tab::Stroke => "Stroke",
            Tab::Appearance => "Appearance",
            Tab::Layers => "Layers",
            Tab::Channels => "Channels",
            Tab::Transform => "Transform",
            Tab::Navigator => "Navigator",
            Tab::Histogram => "Histogram",
            Tab::History => "History",
            Tab::Brushes => "Brushes",
            Tab::Shape => "Shape",
            Tab::Artboards => "Pages",
            Tab::Symbols => "Symbols",
            Tab::Styles => "Text Styles",
            Tab::Export => "Export",
            Tab::Palette => "Palette",
        }
    }
}

pub struct PanelViewer<'a> {
    pub ui: &'a mut Ui,
}

impl TabViewer for PanelViewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(("panel", *tab))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        crate::layout::tab_title(*tab).into()
    }

    /// The tab's right-click menu: closing lives here and in the Window menu.
    fn context_menu(&mut self, ui: &mut EguiUi, tab: &mut Tab, _path: egui_dock::NodePath) {
        if ui.button("Close Panel").clicked() {
            self.ui.panel_request = Some(crate::layout::PanelRequest::Toggle(*tab));
            ui.close();
        }
        if ui.button("Close Group").clicked() {
            self.ui.panel_request = Some(crate::layout::PanelRequest::CloseGroupOf(*tab));
            ui.close();
        }
    }

    fn ui(&mut self, ui: &mut EguiUi, tab: &mut Tab) {
        // The content is laid out in a scope so its own height can be measured: the dock gives
        // each group the height its open panel needs (`layout::fit_groups`).
        // The body scrolls here, not in egui_dock's own scroll area: that one is made in a
        // fresh `Ui` with the global style, and the dock's bars must show at rest
        // (`theme::dock_scroll_style`), so a body that is too short never looks cut off.
        let tab = *tab;
        ui.spacing_mut().scroll = crate::theme::dock_scroll_style();
        // Layers scrolls its list itself, above its fixed toolbar strip.
        if tab == Tab::Layers {
            let used = layers_body(ui, self.ui);
            crate::layout::note_need(ui.ctx(), tab, used);
            return;
        }
        let used = egui::ScrollArea::vertical()
            .id_salt(("panel_body", tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let rect = ui.scope(|ui| self.panel(ui, tab)).response.rect;
                // How wide the content came out (tests: nothing may stick out of the dock).
                #[cfg(test)]
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::new(("panel_content_width", tab)), rect.width())
                });
                rect.height()
            })
            .inner;
        crate::layout::note_need(ui.ctx(), tab, used);
    }

    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false]
    }

    /// Remembers where each tab title is, for the chosen tab's underline
    /// (`layout::tab_underlines`).
    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        // Its place (for the underline) and a click or Enter on it (a folded group opens).
        crate::layout::note_tab_response(response, *tab);
        // A title shortened for a crowded strip says its whole name on hover.
        if crate::layout::tab_title(*tab) != tab.name() {
            let _ = response.clone().on_hover_text(tab.name());
        }
    }
}

impl PanelViewer<'_> {
    fn panel(&mut self, ui: &mut EguiUi, mut tab: Tab) {
        let tab = &mut tab;
        match tab {
            Tab::Color => crate::colorui::color_panel(ui, self.ui),
            Tab::Swatches => crate::colorui::swatches_panel(ui, self.ui),
            Tab::Stroke => crate::colorui::stroke_panel(ui, self.ui),
            Tab::Appearance => crate::colorui::appearance_panel(ui, self.ui),
            Tab::Layers => layers(ui, self.ui),
            Tab::History => history(ui, self.ui),
            Tab::Navigator => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| navigator(ui, self.ui))
                    .inner
            }
            Tab::Transform => transform(ui, self.ui),
            Tab::Histogram => histogram(ui, self.ui),
            Tab::Brushes => crate::brushui::panel(ui, self.ui),
            Tab::Shape => crate::vectorui::panel(ui, self.ui),
            Tab::Artboards => crate::artboards::panel(ui, self.ui),
            Tab::Symbols => crate::symbolsui::panel(ui, self.ui),
            Tab::Styles => crate::stylesui::panel(ui, self.ui),
            Tab::Export => crate::exportui::panel(ui, self.ui),
            Tab::Channels => crate::channelsui::panel(ui, self.ui),
            Tab::Palette => crate::indexedui::panel(ui, self.ui),
        }
    }
}

fn histogram(ui: &mut EguiUi, app: &mut Ui) {
    use egui::{Color32, Pos2, Sense, Stroke, Vec2};
    use nvp_raster::histogram::{BINS, LUMA};

    app.histogram_seen = Some(std::time::Instant::now());
    ui.horizontal(|ui| {
        for (i, name) in ["R", "G", "B", "Lum", "RGB"].into_iter().enumerate() {
            ui.selectable_value(&mut app.histogram_channel, i, name);
        }
    });
    let Some((_, h)) = &app.histogram else {
        ui.add_space(8.0);
        ui.weak("Reading the picture...");
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        return;
    };
    let (response, painter) =
        ui.allocate_painter(Vec2::new(ui.available_width(), 110.0), Sense::hover());
    let rect = response.rect;
    let tk = crate::theme::tokens();
    painter.rect_filled(rect, 2.0, tk.well);
    // Red, green and blue read on the dark well and on the white one (a little deeper there).
    let light = crate::theme::mode() == crate::theme::Mode::Light;
    let colours = if light {
        [
            Color32::from_rgb(0xD0, 0x30, 0x30),
            Color32::from_rgb(0x20, 0x98, 0x30),
            Color32::from_rgb(0x30, 0x50, 0xE0),
            tk.text,
        ]
    } else {
        [
            Color32::from_rgb(0xFF, 0x50, 0x50),
            Color32::from_rgb(0x50, 0xE0, 0x50),
            Color32::from_rgb(0x60, 0x80, 0xFF),
            tk.text,
        ]
    };
    let channels: Vec<usize> = if app.histogram_channel == 4 {
        vec![0, 1, 2]
    } else {
        vec![app.histogram_channel]
    };
    // A square-root scale keeps small features visible next to tall spikes.
    let peak = channels
        .iter()
        .map(|&c| h.peak(c))
        .fold(0.0f32, f32::max)
        .max(1e-6)
        .sqrt();
    let step = rect.width() / (BINS - 1) as f32;
    for &c in &channels {
        let outline: Vec<Pos2> = h.bins[c]
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let y = rect.bottom() - (n.sqrt() / peak) * (rect.height() - 4.0);
                Pos2::new(rect.left() + i as f32 * step, y)
            })
            .collect();
        let fill = colours[c].gamma_multiply(if channels.len() > 1 { 0.35 } else { 0.55 });
        painter.add(egui::Shape::line(outline, Stroke::new(1.0, colours[c])));
        // Fill as vertical bars: a polygon with a ragged top is not convex.
        for (i, n) in h.bins[c].iter().enumerate() {
            if *n > 0.0 {
                let x = rect.left() + i as f32 * step;
                let y = rect.bottom() - (n.sqrt() / peak) * (rect.height() - 4.0);
                painter.line_segment(
                    [Pos2::new(x, rect.bottom()), Pos2::new(x, y)],
                    Stroke::new(step.max(1.0), fill),
                );
            }
        }
    }
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, tk.hairline),
        egui::StrokeKind::Inside,
    );
    if h.weight <= 0.0 {
        ui.weak("The picture is empty.");
        return;
    }
    let c = if app.histogram_channel == 4 {
        LUMA
    } else {
        app.histogram_channel
    };
    ui.weak(format!(
        "Mean {:.0} · shadows clipped {:.1} % · highlights clipped {:.1} %",
        h.mean(c),
        h.share_below(c, 1) * 100.0,
        h.share_above(c, 1) * 100.0
    ));
}

fn transform(ui: &mut EguiUi, app: &mut Ui) {
    use crate::app::TransformOp;
    use nvp_core::transform::edit;

    // While Free Transform runs the panel shows its numbers (one source of truth).
    let free = app.free_xf.as_ref().is_some_and(|f| !f.implicit);
    // The panel changes its height between the two: the dock fits its group again.
    let mode_key = egui::Id::new("transform_panel_free");
    if ui.data(|d| d.get_temp::<bool>(mode_key)) != Some(free) {
        ui.data_mut(|d| d.insert_temp(mode_key, free));
        crate::layout::reset_need(ui.ctx(), Tab::Transform);
    }
    if free {
        crate::freexf::panel(ui, app);
        return;
    }
    // Two numbers share a row: in a narrow dock they get narrower, never wider than the dock.
    let pair = pair_width(ui);
    let selected = app.selected.filter(|&id| {
        app.doc
            .layer(id)
            .is_some_and(|l| !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter))
    });
    let content = selected.and_then(|id| app.content_rect_cached(id));
    let (Some(id), Some(content), Some(t)) = (
        selected,
        content,
        selected.and_then(|id| app.doc.layer(id).map(|l| l.transform)),
    ) else {
        // The same rows, greyed: the panel keeps its height whatever is selected, so the
        // groups of the dock (and the Layers toolbar above this group) never move when the
        // selection changes.
        let hint = "Select a layer with content to transform it.";
        ui.add_enabled_ui(false, |ui| {
            let blank = |ui: &mut EguiUi, (label, name): (&str, &str), width: f32| {
                let mut v = 0.0f32;
                pair_field(
                    ui,
                    (label, name),
                    width,
                    egui::DragValue::new(&mut v).custom_formatter(|_, _| String::new()),
                )
            };
            ui.horizontal(|ui| {
                blank(ui, ("X", "X"), pair);
                ui.add_space(4.0);
                blank(ui, ("Y", "Y"), pair);
            });
            ui.horizontal(|ui| {
                blank(ui, ("W", "Width"), pair);
                ui.add_space(4.0);
                blank(ui, ("H", "Height"), pair);
            });
            ui.horizontal_wrapped(|ui| {
                blank(ui, ("R", "Rotation"), TRANSFORM_ANGLE);
                ui.spacing_mut().item_spacing.x = 1.0;
                ui.spacing_mut().button_padding = egui::vec2(4.0, 4.0);
                ui.add_space(3.0);
                for (icon, label) in [
                    (Icon::FlipH, "Flip horizontally"),
                    (Icon::FlipV, "Flip vertically"),
                    (Icon::Rotate, "Rotate 90 degrees"),
                    (Icon::Reset, "Reset the transform"),
                    (
                        Icon::Apply,
                        "Apply: bake the transform into the layer's pixels",
                    ),
                ] {
                    icon_button(ui, icon, label, false);
                }
            });
            egui::CollapsingHeader::new("Text wrap and link")
                .id_salt("transform_more_none")
                .open(Some(false))
                .show(ui, |_| {});
        })
        .response
        .on_disabled_hover_text(hint);
        return;
    };
    let (mut x, mut y) = edit::position(t, content);
    let (mut w, mut h) = edit::size(t, content);
    let mut rot = t.rotation_degrees();
    let mut flags = [false; 5];
    let mut active = false;
    // Two numbers to a row (X and Y, width and height), then the angle next to the turn and
    // flip buttons: three rows instead of six, so the group needs no scrolling.
    let mut field = |ui: &mut EguiUi,
                     (label, name): (&str, &str),
                     v: &mut f32,
                     speed: f64,
                     suffix: &str,
                     i: usize| {
        let width = if i == 4 { TRANSFORM_ANGLE } else { pair };
        let r = pair_field(
            ui,
            (label, name),
            width,
            egui::DragValue::new(v).speed(speed).suffix(suffix),
        );
        flags[i] = r.changed();
        active |= r.dragged() || r.has_focus();
    };
    ui.horizontal(|ui| {
        field(ui, ("X", "X"), &mut x, 1.0, " px", 0);
        ui.add_space(4.0);
        field(ui, ("Y", "Y"), &mut y, 1.0, " px", 1);
    });
    ui.horizontal(|ui| {
        field(ui, ("W", "Width"), &mut w, 1.0, " px", 2);
        ui.add_space(4.0);
        field(ui, ("H", "Height"), &mut h, 1.0, " px", 3);
    });
    let mut op = None;
    let mut apply = false;
    ui.horizontal_wrapped(|ui| {
        field(ui, ("R", "Rotation"), &mut rot, 0.5, "°", 4);
        ui.spacing_mut().item_spacing.x = 1.0;
        ui.spacing_mut().button_padding = egui::vec2(4.0, 4.0);
        ui.add_space(3.0);
        for (icon, label, o) in [
            (
                Icon::FlipH,
                "Flip horizontally",
                TransformOp::FlipHorizontal,
            ),
            (Icon::FlipV, "Flip vertically", TransformOp::FlipVertical),
            (Icon::Rotate, "Rotate 90 degrees", TransformOp::Rotate(90.0)),
            (Icon::Reset, "Reset the transform", TransformOp::Reset),
        ] {
            if icon_button(ui, icon, label, true).clicked() {
                op = Some(o);
            }
        }
        apply = icon_button(
            ui,
            Icon::Apply,
            "Apply: bake the transform into the layer's pixels",
            true,
        )
        .clicked();
    });
    let locked = app.doc.layer(id).is_some_and(|l| l.locked);
    if flags.iter().any(|&f| f) && !locked {
        let mut new = t;
        if flags[2] || flags[3] {
            new = edit::with_size(new, content, w, h);
        }
        if flags[4] {
            new = edit::with_rotation(new, content, rot);
        }
        if flags[0] || flags[1] {
            let (cx, cy) = edit::position(new, content);
            new = edit::with_position(
                new,
                content,
                if flags[0] { x } else { cx },
                if flags[1] { y } else { cy },
            );
        }
        if app.xform_edit.is_none() {
            app.xform_edit = Some((id, t));
        }
        if let Some(l) = app.doc.layer_mut(id) {
            l.transform = new;
        }
    }
    // One undo step for a whole drag or typed value.
    if !active {
        app.commit_xform_edit();
    }
    if let Some(op) = op {
        app.transform_op(op);
    }
    if apply {
        app.apply_transform();
    }
    // Text wrap and the PDF link are used now and then: folded away unless one is set.
    let set = app.doc.wrap(id).is_some() || app.doc.link(id).is_some_and(|l| !l.is_empty());
    egui::CollapsingHeader::new("Text wrap and link")
        .id_salt(("transform_more", id.0))
        .default_open(set)
        .show(ui, |ui| {
            wrap_controls(ui, app, id);
            crate::pdfui::link_row(ui, app, id);
        });
}

/// One number of a Transform-style panel: a short dim label (`label`, e.g. "X") and a field
/// `width` wide that screen readers call `name`. Two of them share a row of the dock.
pub(crate) fn pair_field(
    ui: &mut EguiUi,
    (label, name): (&str, &str),
    width: f32,
    value: egui::DragValue<'_>,
) -> egui::Response {
    let (r, _) = ui.allocate_exact_size(egui::vec2(TRANSFORM_LABEL, 20.0), egui::Sense::hover());
    ui.painter().text(
        r.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        crate::theme::tokens().text_dim,
    );
    crate::theme::label_as(
        ui.add_sized(
            egui::vec2(width, crate::theme::CONTROL),
            |ui: &mut EguiUi| ui.add_field(value),
        ),
        name,
    )
}

/// Width of the short label in front of a Transform panel number.
pub(crate) const TRANSFORM_LABEL: f32 = 14.0;
/// Width of a Transform panel number field (two share a row) when the dock has room for it.
const TRANSFORM_FIELD: f32 = 96.0;
/// The least width of a Transform panel number field (a narrow dock): about six digits.
const TRANSFORM_FIELD_MIN: f32 = 52.0;

/// The width of each of two `pair_field`s that share a row of `ui`: `TRANSFORM_FIELD`, or less
/// so the row fits a narrow dock (the docked panel's least width left the Y and H fields cut).
pub(crate) fn pair_width(ui: &EguiUi) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    // Label, field, 4 pt of space, label, field: four gaps between them.
    let room = ui.available_width() - 2.0 * TRANSFORM_LABEL - 4.0 - 4.0 * gap;
    (room / 2.0)
        .floor()
        .clamp(TRANSFORM_FIELD_MIN, TRANSFORM_FIELD)
}
/// Width of the angle field, which shares its row with five buttons.
const TRANSFORM_ANGLE: f32 = 64.0;

/// "Text wraps around this layer" and the space kept around it.
fn wrap_controls(ui: &mut EguiUi, app: &mut Ui, id: LayerId) {
    use nvp_core::{MAX_WRAP_MARGIN, SetWrap, TextWrap};
    let before = app.doc.wrap(id);
    let mut on = before.is_some();
    let mut margin = before.map_or(TextWrap::default().margin, |w| w.margin);
    let mut active = false;
    let mut toggled = false;
    ui.horizontal(|ui| {
        toggled = ui.checkbox(&mut on, "Text wraps around").changed();
        ui.add_enabled_ui(on, |ui| {
            let r = ui.add_field(
                egui::DragValue::new(&mut margin)
                    .range(0.0..=MAX_WRAP_MARGIN)
                    .suffix(" px"),
            );
            let r = crate::theme::label_as(r, "Text wrap margin");
            active = r.dragged() || r.has_focus();
            if r.changed() {
                if app.wrap_edit.is_none() {
                    app.wrap_edit = Some((id, before));
                }
                let _ = app.doc.set_wrap(id, Some(TextWrap { margin }));
            }
        });
    });
    if toggled {
        app.exec(SetWrap::new(id, on.then_some(TextWrap { margin })));
    }
    // One undo step for a whole drag or typed value.
    if !active {
        app.commit_wrap_edit();
    }
}

/// The whole document in miniature with the visible part outlined; click or drag in it to move
/// the view there.
fn navigator_thumbnail(ui: &mut EguiUi, app: &mut Ui) {
    use crate::canvas::Xf;
    use egui::{Color32, Pos2, Sense, Stroke, Vec2};

    app.navigator_seen = Some(std::time::Instant::now());
    let Some((_, tex, (dw, dh))) = &app.navigator else {
        ui.weak("Reading the picture...");
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        return;
    };
    let (dw, dh) = (*dw as f32, *dh as f32);
    let width = ui.available_width().clamp(60.0, 320.0);
    let height = (width * dh / dw).clamp(20.0, 240.0);
    let width = height * dw / dh;
    let (response, painter) =
        ui.allocate_painter(Vec2::new(width, height), Sense::click_and_drag());
    let rect = response.rect;
    painter.image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
    // Document pixels <-> this thumbnail.
    let to_thumb =
        |x: f32, y: f32| Pos2::new(rect.left() + x / dw * width, rect.top() + y / dh * height);
    // The view, as the same mapping the canvas uses with the screen origin at the canvas centre.
    let xf = Xf {
        center: Pos2::new(app.view.pan.x, app.view.pan.y),
        zoom: app.view.zoom,
        rotation: app.view.rotation,
        doc_size: (dw, dh),
    };
    let half = app.view.canvas_size / 2.0;
    let outline: Vec<Pos2> = [
        (-half.x, -half.y),
        (half.x, -half.y),
        (half.x, half.y),
        (-half.x, half.y),
    ]
    .iter()
    .map(|&(x, y)| {
        let (px, py) = xf.to_doc(Pos2::new(x, y));
        to_thumb(px.clamp(-dw, 2.0 * dw), py.clamp(-dh, 2.0 * dh))
    })
    .collect();
    painter.with_clip_rect(rect).add(egui::Shape::closed_line(
        outline,
        Stroke::new(1.5, Color32::from_rgb(0xFF, 0x50, 0x50)),
    ));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, crate::theme::tokens().hairline),
        egui::StrokeKind::Inside,
    );
    if (response.dragged() || response.clicked())
        && let Some(p) = response.interact_pointer_pos()
    {
        // Put the document point under the pointer at the middle of the canvas.
        let doc = (
            ((p.x - rect.left()) / width * dw).clamp(0.0, dw),
            ((p.y - rect.top()) / height * dh).clamp(0.0, dh),
        );
        app.view.pan = xf.pan_to_centre(doc);
    }
}

fn navigator(ui: &mut EguiUi, app: &mut Ui) {
    use crate::canvas::ViewCmd;
    ui.horizontal_wrapped(|ui| {
        for (icon, label, cmd) in [
            (Icon::Fit, "Fit to window", ViewCmd::FitToWindow),
            (Icon::ActualSize, "Actual size (100 %)", ViewCmd::ActualSize),
            (Icon::ZoomIn, "Zoom in", ViewCmd::ZoomIn),
            (Icon::ZoomOut, "Zoom out", ViewCmd::ZoomOut),
        ] {
            if icon_button(ui, icon, label, true).clicked() {
                app.view.pending = Some(cmd);
            }
        }
    });
    ui.label(format!("Zoom: {} %", app.view.zoom_percent()));
    navigator_thumbnail(ui, app);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Rotation");
        let mut degrees = app.view.rotation_degrees();
        if degrees > 180.0 {
            degrees -= 360.0;
        }
        let slider = ui
            .add(crate::slider::Slider::new(&mut degrees, -180.0..=180.0).suffix("°"))
            .named("Rotation");
        if crate::theme::label_as(slider, "Rotation").changed() {
            app.view.rotation = degrees.to_radians().rem_euclid(std::f32::consts::TAU);
        }
        if ui.button("Reset").clicked() {
            app.view.pending = Some(ViewCmd::ResetRotation);
        }
    });
}

fn layers(ui: &mut EguiUi, app: &mut Ui) {
    ui.vertical(|ui| layers_body(ui, app));
}

/// Shows `text` to the left of `response` while it is hovered. The panels sit on the right of
/// the window, so a tooltip on the left covers the canvas instead of the neighbouring buttons.
pub fn tip_left(ui: &EguiUi, response: &egui::Response, text: &str) {
    crate::theme::named(response.clone(), text);
    let still = ui.input(|i| i.pointer.time_since_last_movement() > 0.25);
    if !response.hovered() {
        return;
    }
    if !still {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    egui::Area::new(egui::Id::new(("tip_left", response.id)))
        .order(egui::Order::Tooltip)
        .fixed_pos(egui::pos2(
            response.rect.left() - 6.0,
            response.rect.center().y,
        ))
        .pivot(egui::Align2::RIGHT_CENTER)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(text);
            });
        });
}

/// Side of the square icon buttons of a panel toolbar.
const TOOL_BUTTON: f32 = crate::theme::CONTROL;

/// A square icon button with a tooltip on its left.
fn icon_button(ui: &mut EguiUi, icon: Icon, tooltip: &str, enabled: bool) -> egui::Response {
    sized_button(ui, icon, tooltip, enabled, TOOL_BUTTON)
}

/// `icon_button` with a square `side` points big.
fn sized_button(
    ui: &mut EguiUi,
    icon: Icon,
    tooltip: &str,
    enabled: bool,
    side: f32,
) -> egui::Response {
    let t = crate::theme::tokens();
    let tint = if enabled { t.text } else { t.text_disabled };
    // Frameless at rest: a fill shows on hover only.
    let button = egui::Button::image(icon.image(16.0, tint))
        .min_size(egui::vec2(side, side))
        .frame_when_inactive(false);
    let r = ui.add_enabled(enabled, button);
    tip_left(ui, &r, tooltip);
    r
}

/// An icon button `side` points square that opens a menu, with a tooltip on its left while the
/// menu is closed (an open menu is not covered by its own tooltip).
fn sized_menu(
    ui: &mut EguiUi,
    icon: Icon,
    tooltip: &str,
    side: f32,
    content: impl FnOnce(&mut EguiUi),
) {
    let button = egui::Button::image(icon.image(16.0, crate::theme::tokens().text))
        .min_size(egui::vec2(side, side))
        .frame_when_inactive(false);
    let (r, open) = egui::containers::menu::MenuButton::from_button(button).ui(ui, content);
    if open.is_some() {
        crate::theme::named(r, tooltip);
    } else {
        tip_left(ui, &r, tooltip);
    }
}

/// A hairline between clusters of a panel toolbar.
fn toolbar_gap(ui: &mut EguiUi) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(TOOLBAR_GAP, 16.0), egui::Sense::hover());
    ui.painter().vline(
        r.center().x,
        r.y_range(),
        egui::Stroke::new(1.0, crate::theme::tokens().hairline),
    );
}

/// One small mark on a row of the layer list ("fx", "clip", "M", a live group's mode): 16 pt
/// high, the `raised` fill, medium-weight text in the dim colour. `on` marks a chosen state
/// (the mask being painted on), `faded` a turned-off one.
pub(crate) fn badge(
    ui: &mut EguiUi,
    text: &str,
    on: bool,
    faded: bool,
    sense: egui::Sense,
) -> egui::Response {
    let t = crate::theme::tokens();
    let colour = if faded {
        t.text_disabled
    } else if on {
        t.text
    } else {
        t.text_dim
    };
    let font = crate::uifont::medium(ui.ctx(), 10.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, colour);
    let size = egui::vec2((galley.size().x + 8.0).max(16.0), 16.0);
    let (rect, r) = ui.allocate_exact_size(size, sense);
    let fill = if on || (r.hovered() && sense.senses_click()) {
        t.hover
    } else {
        t.raised
    };
    let painter = ui.painter();
    painter.rect_filled(rect, crate::theme::RADIUS, fill);
    if on {
        painter.rect_stroke(
            rect,
            crate::theme::RADIUS,
            egui::Stroke::new(1.0, t.text_dim),
            egui::StrokeKind::Inside,
        );
    }
    painter.galley(rect.center() - galley.size() / 2.0, galley, colour);
    let kind = if sense.senses_click() {
        egui::WidgetType::Button
    } else {
        egui::WidgetType::Label
    };
    r.widget_info(|| egui::WidgetInfo::labeled(kind, true, text));
    r
}

/// The Layers panel: the selected layer's settings and the list scroll, the toolbar (new,
/// duplicate, order, kinds of layer, delete, find) is a fixed strip under them, as in other
/// editors. Returns the height the whole panel needs (for the dock's fitting).
pub(crate) fn layers_body(ui: &mut EguiUi, app: &mut Ui) -> f32 {
    let mut need = 0.0;
    let mut width = 0.0f32;
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        // Laid out first, from the bottom: the toolbar, with a hairline in the gap above it
        // (a separator would take a row's worth of height from the list in low windows).
        let strip = ui.scope(|ui| layers_toolbar(ui, app)).response.rect;
        width = width.max(strip.width());
        #[cfg(test)]
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new("test_layers_toolbar"), strip));
        let gap = ui.spacing().item_spacing.y;
        let y = strip.top() - gap / 2.0;
        ui.painter().hline(
            ui.max_rect().x_range(),
            y,
            egui::Stroke::new(1.0, crate::theme::tokens().hairline),
        );
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            // The selected layer's blend mode and opacity stay above the list, so scrolling
            // the list never takes them away.
            let mut head_h = 0.0;
            if app.selected.is_some() {
                let head = ui.scope(|ui| layers_head(ui, app)).response.rect;
                let sep = ui.separator().rect;
                width = width.max(head.width());
                head_h = sep.bottom() - head.top() + gap;
            }
            let out = egui::ScrollArea::vertical()
                .id_salt("layers_list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let r = ui.scope(|ui| layers_list(ui, app));
                    (r.response.rect, r.inner)
                });
            let (list, beyond) = out.inner;
            width = width.max(list.width());
            // A click on the empty part of the list, below the rows, deselects everything (as
            // a click on empty canvas does).
            let view = out.inner_rect;
            let empty = egui::Rect::from_min_max(
                egui::pos2(view.left(), list.bottom().max(view.top())),
                view.max,
            );
            if empty.height() >= 4.0 && app.has_document {
                let r = ui.interact(
                    empty,
                    egui::Id::new("layers_list_empty"),
                    egui::Sense::click(),
                );
                if r.clicked() && app.layer_drag.is_none() {
                    app.deselect_all();
                }
                crate::theme::named(r, "Empty part of the layer list (click to deselect)");
            }
            #[cfg(test)]
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new("test_layer_list_view"), out.inner_rect));
            // A curve box made smaller to fit the view counts at its full size.
            let shrunk: f32 = ui
                .data(|d| d.get_temp(egui::Id::new(SETTINGS_SHRUNK)))
                .unwrap_or(0.0);
            need = head_h + list.height() + shrunk + strip.height() + gap;
            crate::layout::note_keep_need(ui.ctx(), need - beyond);
        });
    });
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(("panel_content_width", Tab::Layers)), width));
    need
}

/// How many points the curve box of the selected Curves layer was made smaller than its full
/// size this frame, to fit the list's view (egui temp data, set by `adjustment_controls`).
const SETTINGS_SHRUNK: &str = "layers_settings_shrunk";

/// The Layers panel's toolbar: one row at the usual panel width (the buttons touch: they have
/// no frame at rest). In a narrower dock the buttons shrink to `TOOLBAR_MIN` and, below that,
/// the row splits in two, so no button is ever cut off at the edge. It also keeps whether the
/// find row is open.
fn layers_toolbar(ui: &mut EguiUi, app: &mut Ui) {
    let filtering = !app.layer_filter.trim().is_empty() || app.layer_filter_tag.is_some();
    let find_key = egui::Id::new("layers_find_open");
    let mut find_open: bool = ui.data(|d| d.get_temp(find_key)).unwrap_or(false);
    // Ten buttons and three gaps.
    let gaps = 3.0 * TOOLBAR_GAP;
    let side = ((ui.available_width() - gaps) / 10.0)
        .floor()
        .min(TOOL_BUTTON);
    let style = |ui: &mut EguiUi| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // 16 pt icons in squares (the usual button padding would make them 32 wide).
        ui.spacing_mut().button_padding = egui::vec2(4.0, 4.0);
    };
    if side >= TOOLBAR_MIN {
        ui.horizontal(|ui| {
            style(ui);
            toolbar_make(ui, app, side);
            toolbar_gap(ui);
            toolbar_kinds(ui, app, side, &mut find_open, filtering);
        });
    } else {
        // Two rows; the panel lays out from the bottom, so the lower row comes first.
        let side = TOOLBAR_MIN;
        ui.horizontal(|ui| {
            style(ui);
            toolbar_kinds(ui, app, side, &mut find_open, filtering);
        });
        ui.horizontal(|ui| {
            style(ui);
            toolbar_make(ui, app, side);
        });
    }
    ui.data_mut(|d| d.insert_temp(find_key, find_open));
}

/// Width of a hairline gap between clusters of a panel toolbar.
const TOOLBAR_GAP: f32 = 5.0;
/// The least side of a Layers toolbar button (the 16 pt icon and its padding).
pub(crate) const TOOLBAR_MIN: f32 = 24.0;

/// The first part of the Layers toolbar: new layer, new group, duplicate, move up and down.
fn toolbar_make(ui: &mut EguiUi, app: &mut Ui, side: f32) {
    let has = app.selected.is_some();
    // "+" makes a pixel layer at once; right-click offers the other kinds.
    let plus = sized_button(
        ui,
        Icon::NewLayer,
        "New pixel layer (right-click for more)",
        true,
        side,
    );
    if plus.clicked() {
        app.add_layer(LayerKind::Pixel);
    }
    plus.context_menu(|ui| {
        for (label, kind) in [
            ("Pixel Layer", LayerKind::Pixel),
            ("Vector Layer", LayerKind::Vector),
            ("Group", LayerKind::Group),
        ] {
            if ui.button(label).clicked() {
                app.add_layer(kind);
                ui.close();
            }
        }
    });
    // A new group: the selected layers go into it when two or more are selected (Ctrl+G),
    // else it is empty (Layer > New Group).
    if sized_button(
        ui,
        Icon::Group,
        "New group (groups the selected layers when there are several)",
        app.has_document,
        side,
    )
    .clicked()
    {
        app.new_group_from_panel();
    }
    if sized_button(ui, Icon::Duplicate, "Duplicate layer", has, side).clicked() {
        app.duplicate_selected();
    }
    toolbar_gap(ui);
    if sized_button(ui, Icon::MoveUp, "Move layer up", has, side).clicked() {
        app.move_selected(1);
    }
    if sized_button(ui, Icon::MoveDown, "Move layer down", has, side).clicked() {
        app.move_selected(-1);
    }
}

/// The second part of the Layers toolbar: adjustment, filter and mask menus, delete, find.
fn toolbar_kinds(ui: &mut EguiUi, app: &mut Ui, side: f32, find_open: &mut bool, filtering: bool) {
    let has = app.selected.is_some();
    sized_menu(ui, Icon::Adjustment, "New adjustment layer", side, |ui| {
        crate::menus::adjustment_items(ui, app)
    });
    sized_menu(ui, Icon::LiveFilter, "New live filter layer", side, |ui| {
        crate::menus::filter_items(ui, app)
    });
    sized_menu(ui, Icon::Mask, "Layer mask", side, |ui| {
        crate::menus::mask_items(ui, app)
    });
    toolbar_gap(ui);
    if sized_button(ui, Icon::Delete, "Delete layer (Del)", has, side).clicked() {
        app.delete_selected_layer();
    }
    // The find row shows while it is asked for or while it filters; the rest of the time
    // its height goes to the list.
    let t = crate::theme::tokens();
    let open = *find_open || filtering;
    let button = egui::Button::image(Icon::Magnifier.image(16.0, t.text))
        .min_size(egui::vec2(side, side))
        .frame_when_inactive(open)
        .selected(open);
    let r = ui.add(button);
    if r.clicked() {
        *find_open = !open;
        if !*find_open {
            app.layer_filter.clear();
            app.layer_filter_tag = None;
        } else {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("layers_find_focus"), true));
        }
    }
    // No tip while the find row shows: the rounded tip to the left of the button looked
    // like a second find field above the real one.
    if *find_open || filtering {
        crate::theme::named(r, "Find layers by name or colour tag");
    } else {
        tip_left(ui, &r, "Find layers by name or colour tag");
    }
}

/// The fixed top of the Layers panel, above the scrolling list: Edit layer / Edit mask, the
/// selected layer's blend mode and opacity, and a group's mode. It never scrolls away with the
/// list. Draws nothing without a selection.
///
/// An adjustment or filter layer has no blend mode, so its Layer / Mask choice shares the row
/// with the opacity: its settings (a Curves box above all) sit in the list's view under this
/// head, and a row of its own took the room the curve box needs in low windows (a new
/// adjustment takes the selection as its mask, so masked ones are common).
fn layers_head(ui: &mut EguiUi, app: &mut Ui) {
    let masked = app.selected.is_some_and(|id| app.doc.mask(id).is_some());
    let effect = app
        .selected
        .and_then(|id| app.doc.layer(id))
        .is_some_and(|l| matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter));
    if masked && !effect {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut app.edit_mask, false, "Edit layer");
            ui.selectable_value(&mut app.edit_mask, true, "Edit mask");
        });
    }
    if let Some(sel) = app.selected.and_then(|id| app.doc.layer(id)) {
        let (id, kind) = (sel.id, sel.kind);
        // A layer with its own effects shows the look of the group that holds them: that group
        // took over the layer's blend mode and opacity when it was made.
        let look = crate::layertree::look_target(&app.doc, id);
        let (opacity, blend) = app
            .doc
            .layer(look)
            .map_or((sel.opacity, sel.blend), |l| (l.opacity, l.blend));
        if masked && effect {
            ui.horizontal(|ui| {
                edit_target_pair(ui, app);
                opacity_slider(ui, app, look, opacity);
            });
            return;
        }
        // Adjustment and filter layers act on what is below them: no blend mode.
        let blend =
            (!matches!(kind, LayerKind::Adjustment | LayerKind::LiveFilter)).then_some(blend);
        look_row(ui, app, look, blend, opacity);
        if kind == LayerKind::Group {
            let mode = sel_group_mode(app, id);
            crate::livegroupui::group_mode_row(ui, app, id, mode);
        }
    }
}

/// The scrolling part of the Layers panel: an adjustment's or filter's settings, the find row
/// (while the toolbar's find toggle is on or a filter is set) and the list.
/// Returns the height of the rows past the first `layout::KEEP_LAYER_ROWS`.
fn layers_list(ui: &mut EguiUi, app: &mut Ui) -> f32 {
    let filtering = !app.layer_filter.trim().is_empty() || app.layer_filter_tag.is_some();
    let find_open: bool = ui
        .data(|d| d.get_temp(egui::Id::new("layers_find_open")))
        .unwrap_or(false);
    let find_focus = egui::Id::new("layers_find_focus");
    ui.data_mut(|d| d.remove_temp::<f32>(egui::Id::new(SETTINGS_SHRUNK)));
    // The settings of the selected adjustment or filter, in the same scroll area as the list.
    // Right after a click on a row they stay as they were for the double-click time (see
    // `hold_settings`), so the rows do not jump under the pointer between the two clicks of a
    // double-click (a rename).
    let shown_for = match ui.data(|d| d.get_temp::<SettingsHold>(egui::Id::new(SETTINGS_HOLD))) {
        Some(hold) if ui.input(|i| i.time) < hold.until => {
            let left = hold.until - ui.input(|i| i.time);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.0)));
            hold.shown
        }
        Some(_) => {
            ui.data_mut(|d| d.remove_temp::<SettingsHold>(egui::Id::new(SETTINGS_HOLD)));
            app.selected
        }
        None => app.selected,
    };
    let mut settings = None;
    let mut drawn_for = None;
    if let Some(sel) = shown_for.and_then(|id| app.doc.layer(id)) {
        let (id, kind) = (sel.id, sel.kind);
        if matches!(kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
            drawn_for = Some(id);
        }
    }
    ui.data_mut(|d| d.insert_temp(egui::Id::new(SETTINGS_FOR), drawn_for));
    // The settings are drawn right under the layer's row (see the row loop below): above the
    // list they made it jump to its top when an adjustment was added low in a long list.
    let spacing = ui.spacing().item_spacing;

    // Find: a name part and/or a colour tag. Layers that do not match are dimmed.
    if find_open || filtering {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let t = crate::theme::tokens();
            crate::theme::combo_field(ui, |ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 16.0), egui::Sense::hover());
                Icon::Magnifier.image(14.0, t.text_faint).paint_at(
                    ui,
                    egui::Rect::from_center_size(r.center(), egui::vec2(14.0, 14.0)),
                );
                let r = ui
                    .add(
                        egui::TextEdit::singleline(&mut app.layer_filter)
                            .hint_text("Find layers")
                            .frame(egui::Frame::NONE)
                            .desired_width(110.0),
                    )
                    .named("Find layers");
                if ui.data_mut(|d| d.remove_temp::<bool>(find_focus)).is_some() {
                    r.request_focus();
                }
            });
            let label = app.layer_filter_tag.map_or("Any tag".to_string(), |tag| {
                nvp_core::TAG_NAMES[usize::from(tag - 1)].to_string()
            });
            let button = egui::Button::new("")
                .min_size(egui::vec2(TOOL_BUTTON, TOOL_BUTTON))
                .frame_when_inactive(false);
            let (r, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                if ui
                    .selectable_label(app.layer_filter_tag.is_none(), "Any tag")
                    .clicked()
                {
                    app.layer_filter_tag = None;
                    ui.close();
                }
                for (i, name) in nvp_core::TAG_NAMES.iter().enumerate() {
                    let tag = Some((i + 1) as u8);
                    if ui
                        .selectable_label(app.layer_filter_tag == tag, *name)
                        .clicked()
                    {
                        app.layer_filter_tag = tag;
                        ui.close();
                    }
                }
            });
            // A dot in the tag's colour, or a ring for "any tag".
            let dot = r.rect.center();
            match app.layer_filter_tag {
                Some(tag) => {
                    ui.painter()
                        .circle_filled(dot, 5.0, crate::mergeui::tag_color(tag));
                }
                None => {
                    ui.painter()
                        .circle_stroke(dot, 5.0, egui::Stroke::new(1.5, t.text_dim));
                }
            }
            crate::theme::named(r, "Tag filter").on_hover_text(format!("Colour tag: {label}"));
            if filtering {
                let found = app.find_layers(&app.layer_filter, app.layer_filter_tag);
                if ui
                    .button(format!("Select {}", found.len()))
                    .on_hover_text("Select every layer that matches")
                    .clicked()
                    && !found.is_empty()
                {
                    app.select_layers(&found, false);
                }
            }
        });
    }
    let matches: Vec<LayerId> = if filtering {
        app.find_layers(&app.layer_filter, app.layer_filter_tag)
    } else {
        Vec::new()
    };

    // Topmost layer first; a layer's own effects under it (see `layertree`).
    let tree = crate::layertree::rows(&app.doc, &app.fx_collapsed);
    let mut placed: Vec<(crate::layertree::Row, egui::Rect)> = Vec::with_capacity(tree.len());
    #[cfg(test)]
    let mut drawn_rows = 0usize;
    ui.scope(|ui| {
        // Rows touch, so there is no gap where a click or a drop finds nothing.
        ui.spacing_mut().item_spacing.y = 0.0;
        // Text in a row must never take the row's clicks and drags (for selecting letters).
        ui.style_mut().interaction.selectable_labels = false;
        // Only the rows in view (and a little round it) are laid out; the others only take
        // their height, so a list of thousands of layers costs what its visible rows cost. Every
        // row's place is still known (`placed`), for drops, scrolling and the dock's fitting.
        let mut lazy = LazyRows::new(ui);
        for row in tree {
            let height = row_height(&row);
            let rect = if lazy.must_draw(ui, app, &row, height) {
                lazy.catch_up(ui);
                #[cfg(test)]
                {
                    drawn_rows += 1;
                }
                let rect = layer_row(ui, app, &row, filtering, &matches);
                lazy.drew(rect);
                rect
            } else {
                lazy.skip(height)
            };
            placed.push((row, rect));
            if settings.is_none()
                && drawn_for == Some(row.id)
                && let Some(kind) = app.doc.layer(row.id).map(|l| l.kind)
            {
                let id = row.id;
                // The settings under the row: laid out while in view (or before their height
                // is known), else they only take the height they had when last drawn.
                let kept: Option<(f32, f32)> =
                    ui.data(|d| d.get_temp(egui::Id::new((SETTINGS_KEPT, id))));
                if let Some((h, shrunk)) = kept
                    && !lazy.in_view(h)
                {
                    if shrunk > 0.0 {
                        ui.data_mut(|d| d.insert_temp(egui::Id::new(SETTINGS_SHRUNK), shrunk));
                    }
                    settings = Some(lazy.skip(h));
                    continue;
                }
                lazy.catch_up(ui);
                let r = ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = spacing;
                    ui.style_mut().interaction.selectable_labels = true;
                    egui::Frame::NONE
                        .inner_margin(egui::Margin {
                            left: 8,
                            right: 2,
                            top: 6,
                            bottom: 2,
                        })
                        .show(ui, |ui| {
                            if kind == LayerKind::Adjustment {
                                adjustment_controls(ui, app, id);
                            } else {
                                filter_controls(ui, app, id);
                            }
                        });
                    ui.separator();
                });
                let rect = r.response.rect;
                let shrunk: f32 = ui
                    .data(|d| d.get_temp(egui::Id::new(SETTINGS_SHRUNK)))
                    .unwrap_or(0.0);
                ui.data_mut(|d| {
                    d.insert_temp(egui::Id::new((SETTINGS_KEPT, id)), (rect.height(), shrunk))
                });
                lazy.drew(rect);
                settings = Some(rect);
            }
        }
        lazy.catch_up(ui);
    });
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        d.insert_temp(egui::Id::new("test_layer_settings"), settings);
        d.insert_temp(egui::Id::new("test_layer_rows_drawn"), drawn_rows);
    });
    scroll_to_new_selection(ui, app, &placed, settings);
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        let rows: Vec<(LayerId, &'static str, egui::Rect)> = placed
            .iter()
            .map(|(r, rect)| (r.id, r.tag(), *rect))
            .collect();
        d.insert_temp(egui::Id::new("test_layer_rows"), rows);
    });
    layer_drag(ui, app, &placed);
    // The height of the rows past the ones the dock keeps showing.
    placed
        .iter()
        .skip(crate::layout::KEEP_LAYER_ROWS)
        .map(|(_, r)| r.height())
        .sum()
}

/// When the selected layer changed since the last frame (a new layer or group made from the
/// toolbar, a menu or a key, a layer picked on the canvas), the list scrolls so its row shows;
/// so it does for a few frames after the dock was laid out anew (a layout switch, Reset Panel
/// Layout, a workspace: `layout::reveal_selected_layer`), where the list starts at a new scroll
/// position. Not while the pointer is over the list: a row clicked there is already in view,
/// and the list must not move under the pointer between the press and the release.
///
/// The scroll is the least that shows the row: rows already in view never move the list (a new
/// adjustment low in a long list used to throw the list back to its top). The settings of a
/// selected adjustment or filter (`settings`) sit right under its row: they are scrolled into
/// view together with the row, and when both do not fit, the row goes to the top of the view
/// with the settings under it (the curve box fits itself to what is left).
///
/// The scroll is checked again for `SETTLE_FRAMES` frames: the settings and the list's view
/// still change size in the frames after a new layer (the curve box fits itself to the view,
/// the dock fits the groups), and a single scroll in the first frame left the bottom of a
/// curve box under the toolbar.
fn scroll_to_new_selection(
    ui: &mut EguiUi,
    app: &Ui,
    placed: &[(crate::layertree::Row, egui::Rect)],
    settings: Option<egui::Rect>,
) {
    let key = egui::Id::new("layers_list_seen_selection");
    let settle = egui::Id::new("layers_list_settle");
    let seen: Option<Option<LayerId>> = ui.data(|d| d.get_temp(key));
    let reveal = crate::layout::take_reveal(ui.ctx());
    // Frames of settling left, and frames to wait for the last scroll to land.
    let (left, wait): (u32, u32) = ui.data(|d| d.get_temp(settle)).unwrap_or((0, 0));
    let fresh = seen != Some(app.selected) || reveal;
    if !fresh && left == 0 {
        return;
    }
    ui.data_mut(|d| d.insert_temp(key, app.selected));
    // The first frame of the panel keeps the list where it was.
    if seen.is_none() && !reveal {
        return;
    }
    // The pointer over the list: a row clicked there is in view, and the list must not move
    // under the pointer (this also ends the settling once the person reaches for the list).
    if ui.rect_contains_pointer(ui.clip_rect()) {
        ui.data_mut(|d| d.remove_temp::<(u32, u32)>(settle));
        return;
    }
    let (left, wait) = if fresh {
        (SETTLE_FRAMES, 0)
    } else {
        (left - 1, wait.saturating_sub(1))
    };
    ui.ctx().request_repaint();
    // A scroll asked for shows a frame later: the rectangles of the frame in between are still
    // the old ones, and a second scroll from them would go twice as far.
    let mut scrolled = false;
    if (fresh || wait == 0)
        && let Some(id) = app.selected
        && let Some((_, rect)) = placed.iter().find(|(row, _)| row.id == id)
    {
        let view = ui.clip_rect();
        let shown = |r: egui::Rect| view.expand(0.5).contains_rect(r);
        let none = egui::style::ScrollAnimation::none();
        match settings {
            Some(below) => {
                // The row and its settings under it: the least scroll that shows both (none
                // when they are in view), else the row at the top of the view.
                let both = below.union(*rect);
                if both.height() <= view.height() {
                    if !shown(both) {
                        ui.scroll_to_rect_animation(both, None, none);
                        scrolled = true;
                    }
                } else if (both.top() - view.top()).abs() > 0.5 {
                    ui.scroll_to_rect_animation(both, Some(egui::Align::TOP), none);
                    scrolled = true;
                }
            }
            None => {
                if !shown(*rect) {
                    ui.scroll_to_rect_animation(*rect, None, none);
                    scrolled = true;
                }
            }
        }
    }
    let wait = if scrolled { SCROLL_LAG } else { wait };
    ui.data_mut(|d| {
        if left > 0 {
            d.insert_temp(settle, (left, wait));
        } else {
            d.remove_temp::<(u32, u32)>(settle);
        }
    });
}

/// The height and the shrinking of the settings under a layer's row when they were last drawn
/// (egui temp data, keyed with the layer), so they can take their place unseen.
const SETTINGS_KEPT: &str = "layers_settings_kept";

/// How the curve box is used: a line under it, or its tooltip in a low view.
const CURVE_HINT: &str = "Click to add · drag to move · right-click, Delete or drag out to remove";

/// Points round the list's view in which rows are still laid out, so a row that scrolls in
/// during a frame (a wheel step, the auto-scroll of a drag) is already there.
const LAZY_MARGIN: f32 = 2.0 * ROW_H;

/// The height of a row of the list, known without laying it out.
fn row_height(row: &crate::layertree::Row) -> f32 {
    if row.connector().is_some() {
        EFFECT_ROW_H
    } else {
        ROW_H
    }
}

/// Lays out only the rows of the layer list that are in view. A row out of view takes its
/// height as empty space (the gaps of several are one `add_space`), and its rectangle is
/// worked out from where it would be, the same rectangle `layer_row` would give it.
struct LazyRows {
    /// Where the next row starts.
    y: f32,
    /// Height of the rows passed since the last one laid out, not yet given to the layout.
    pending: f32,
    left: f32,
    width: f32,
    /// The part of the list in view, with `LAZY_MARGIN` round it.
    view: egui::Rangef,
    /// Some popup is open (only then is the menu of a row out of view looked for).
    popups: bool,
}

impl LazyRows {
    fn new(ui: &EguiUi) -> Self {
        let clip = ui.clip_rect();
        Self {
            y: ui.cursor().top(),
            pending: 0.0,
            left: ui.cursor().left(),
            width: ui.available_width().max(140.0),
            view: egui::Rangef::new(clip.top() - LAZY_MARGIN, clip.bottom() + LAZY_MARGIN),
            popups: egui::Popup::is_any_open(ui.ctx()),
        }
    }

    /// Whether something `height` tall at the current place is in view.
    fn in_view(&self, height: f32) -> bool {
        self.y + height >= self.view.min && self.y <= self.view.max
    }

    /// Whether `row` has to be laid out: it is in view, or it holds something that lives only
    /// while its row is drawn (the press of a click or drag, the rename field, its menu).
    fn must_draw(&self, ui: &EguiUi, app: &Ui, row: &crate::layertree::Row, height: f32) -> bool {
        if self.in_view(height) {
            return true;
        }
        let row_id = egui::Id::new(("layer_row", row.id, row.tag()));
        app.layer_drag.is_some_and(|p| p.row == row_id)
            || (row.connector().is_none()
                && app.renaming.as_ref().is_some_and(|(id, _)| *id == row.id))
            || (self.popups && egui::Popup::is_id_open(ui.ctx(), row_id.with("popup")))
    }

    /// Gives the layout the height of the rows passed unseen, before something is laid out.
    fn catch_up(&mut self, ui: &mut EguiUi) {
        if self.pending > 0.0 {
            ui.add_space(self.pending);
            self.pending = 0.0;
        }
    }

    /// A row passed unseen: its rectangle.
    fn skip(&mut self, height: f32) -> egui::Rect {
        let rect = egui::Rect::from_min_size(
            egui::pos2(self.left, self.y),
            egui::vec2(self.width, height),
        );
        self.y += height;
        self.pending += height;
        rect
    }

    /// Something was laid out and ends at the bottom of `rect`.
    fn drew(&mut self, rect: egui::Rect) {
        self.y = rect.bottom();
    }
}

/// The layer whose settings the list drew above its rows this frame (egui temp data).
const SETTINGS_FOR: &str = "layers_settings_for";
/// A hold on the settings above the list after a click on a row (egui temp data).
const SETTINGS_HOLD: &str = "layers_settings_hold";

/// The settings above the list keep showing `shown` (a layer, or none) until `until`.
#[derive(Clone, Copy, Debug, Default)]
struct SettingsHold {
    until: f64,
    shown: Option<LayerId>,
}

/// After a click that selected a row: the settings above the list stay as they are for the
/// double-click time, so a second click lands on the same row (a click on a filter row used to
/// open its settings above the list at once, the rows jumped down and the second click of a
/// double-click hit another row). A hold that is still running is not made longer.
fn hold_settings(ui: &EguiUi) {
    let now = ui.input(|i| i.time);
    let delay = ui.ctx().options(|o| o.input_options.max_double_click_delay);
    let key = egui::Id::new(SETTINGS_HOLD);
    if ui
        .data(|d| d.get_temp::<SettingsHold>(key))
        .is_some_and(|h| now < h.until)
    {
        return;
    }
    let shown: Option<LayerId> = ui
        .data(|d| d.get_temp(egui::Id::new(SETTINGS_FOR)))
        .flatten();
    ui.data_mut(|d| {
        d.insert_temp(
            key,
            SettingsHold {
                until: now + delay + 0.05,
                shown,
            },
        )
    });
    ui.ctx().request_repaint();
}

/// Frames a scroll of the list takes to show in the rectangles of its rows.
const SCROLL_LAG: u32 = 2;

/// Frames in which the list checks again that a newly selected layer (and its settings) are in
/// view (see `scroll_to_new_selection`).
const SETTLE_FRAMES: u32 = 8;

/// Width of the label column in front of a filter's sliders.
const FILTER_LABEL: f32 = 104.0;

/// Height of a row of the layer list.
const ROW_H: f32 = crate::theme::ROW;
/// Height of the row of an effect or layer style under its layer.
const EFFECT_ROW_H: f32 = 24.0;
/// Side of the tile that shows a layer's kind.
const KIND_TILE: f32 = 22.0;

/// The picture on a layer's kind tile.
fn kind_icon(doc: &nvp_core::Document, id: LayerId, kind: LayerKind, open: bool) -> Icon {
    match kind {
        LayerKind::Group if open => Icon::FolderOpen,
        LayerKind::Group => Icon::Folder,
        LayerKind::Adjustment => Icon::Adjustment,
        LayerKind::LiveFilter => Icon::LiveFilter,
        LayerKind::Fill | LayerKind::Pattern => Icon::Fill,
        LayerKind::Mask => Icon::Mask,
        LayerKind::Text => Icon::Text,
        _ if doc.text(id).is_some() => Icon::Text,
        _ if doc.table(id).is_some() => Icon::Table,
        _ if doc.imageframe(id).is_some() => Icon::PictureFrame,
        LayerKind::Vector => Icon::Shape,
        _ if doc.vector(id).is_some() => Icon::Shape,
        _ => Icon::Picture,
    }
}
/// How far (points) the pointer must move with the button down before a row is dragged.
const DRAG_START: f32 = 4.0;

/// A press on a row of the layer list (see `layer_drag`).
#[derive(Clone, Copy, Debug)]
pub struct LayerPress {
    /// The row pressed (its egui id).
    row: egui::Id,
    /// The layer a click selects: the row's layer.
    layer: LayerId,
    /// What a drag moves (a layer with its own effects moves with them); `None` for a row that
    /// is not dragged.
    subject: Option<LayerId>,
    /// A layer-style row: a click opens the Layer Effects window.
    style: bool,
    origin: egui::Pos2,
    /// The pointer moved far enough: a drag, not a click.
    dragging: bool,
}

/// What a click on a row does: select the layer (Ctrl adds or removes it, Shift selects a
/// range), or, on a layer-style row, select its layer and open the effects.
fn row_clicked(app: &mut Ui, id: LayerId, style: bool, mods: egui::Modifiers) {
    // Text being typed into another layer is finished first, or the next letters would still
    // go there while this layer shows as selected.
    if app.text_session.as_ref().is_some_and(|s| s.layer != id) {
        app.finish_text(true);
    }
    if app.doc.layer(id).is_none() {
        return;
    }
    if style {
        app.select_only(id);
        app.open_effects();
    } else if mods.command {
        app.toggle_selected(id);
    } else if mods.shift {
        app.select_range_to(id);
    } else {
        app.select_only(id);
    }
}

fn style_label(key: &str) -> &'static str {
    crate::effectsui::LABELS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or("Effect", |(_, l)| *l)
}

/// The small arrow that folds a layer's effects away (pointing down when they show).
fn fold_arrow(painter: &egui::Painter, centre: egui::Pos2, open: bool, color: egui::Color32) {
    let s = 3.5;
    let points = if open {
        vec![
            centre + egui::vec2(-s, -s * 0.6),
            centre + egui::vec2(s, -s * 0.6),
            centre + egui::vec2(0.0, s * 0.8),
        ]
    } else {
        vec![
            centre + egui::vec2(-s * 0.6, -s),
            centre + egui::vec2(s * 0.8, 0.0),
            centre + egui::vec2(-s * 0.6, s),
        ]
    };
    painter.add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}

/// One row of the layer list. The whole row is one target for clicks and drags (handled with
/// `layer_drag`); the eye, fold arrow, lock and badges are drawn on top of it and take their
/// own clicks. Returns the row's rectangle.
fn layer_row(
    ui: &mut EguiUi,
    app: &mut Ui,
    row: &crate::layertree::Row,
    filtering: bool,
    matches: &[LayerId],
) -> egui::Rect {
    use crate::layertree::{INDENT, RowKind};
    use egui::{Align, Layout, Sense, Stroke, UiBuilder, pos2, vec2};
    // The buttons on a row also sense drags: egui gives a press to the topmost widget that
    // senses clicks AND to the topmost one that senses drags, so a click-only button would let
    // the row under it start a press (and select) too.
    let own = Sense::click_and_drag();
    let t = crate::theme::tokens();
    let width = ui.available_width().max(140.0);
    let effect_row = row.connector().is_some();
    let height = if effect_row { EFFECT_ROW_H } else { ROW_H };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let id = row.id;
    let Some(layer) = app.doc.layer(id) else {
        return rect;
    };
    let (name, kind, locked, clipped, tag) = (
        layer.name.clone(),
        layer.kind,
        layer.locked,
        layer.clipped,
        layer.tag,
    );
    // A layer with its own effects is shown, hidden and selected together with their group.
    let look = match row.kind {
        RowKind::Owner {
            wrapper: Some(w), ..
        } => w,
        _ => id,
    };
    let visible = app.doc.layer(look).is_some_and(|l| l.visible);
    let style_key = match row.kind {
        RowKind::Style { key, .. } => Some(key),
        _ => None,
    };
    let row_id = egui::Id::new(("layer_row", id, row.tag()));
    // Registered before the buttons on the row, so those are on top and keep their clicks.
    let resp = ui.interact(rect, row_id, Sense::click_and_drag());
    let selected = style_key.is_none()
        && !app.edit_mask
        && (app.is_selected(id) || (look != id && app.is_selected(look)));
    let label = style_key.map_or_else(|| name.clone(), |k| style_label(k).to_string());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &label)
    });
    let pressed = app.layer_drag.is_some_and(|p| p.row == row_id);
    let fill = if selected {
        t.selection
    } else if resp.hovered() || pressed {
        t.hover
    } else {
        egui::Color32::TRANSPARENT
    };
    if fill != egui::Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, crate::theme::RADIUS, fill);
    }
    if selected {
        // The accent mark of the selection, inside the row (the body's margin is clipped).
        crate::menus::selected_mark(ui.painter(), rect.with_min_x(rect.left() + 6.0));
    }
    // The lock and the text button show on the selected row, under the pointer, and when on.
    let hot = selected || pressed || ui.rect_contains_pointer(rect);
    // A press starts what becomes a click or a drag (`layer_drag` tells them apart and also
    // finishes it), independent of how long the button is held or a little jitter.
    if resp.is_pointer_button_down_on()
        && app.layer_drag.is_none()
        && ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary))
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        app.layer_drag = Some(LayerPress {
            row: row_id,
            layer: id,
            subject: row.subject(),
            style: style_key.is_some(),
            origin,
            dragging: false,
        });
    } else if resp.clicked() && app.layer_drag.is_none() {
        // Pressed and let go between two frames.
        let mods = ui.input(|i| i.modifiers);
        row_clicked(app, id, style_key.is_some(), mods);
        hold_settings(ui);
    }
    if resp.double_clicked() && style_key.is_none() {
        app.open_rename(id, false);
    }
    // The right-click menu: an unselected row is selected first, so the menu acts on it.
    // Selecting can add rows above the list (Edit layer / Edit mask) and push this row down, so
    // the menu is kept where it was opened on the ROW, not on the screen.
    let menu_at = row_id.with("menu_at");
    if resp.secondary_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            ui.data_mut(|d| d.insert_temp(menu_at, p - rect.min));
        }
        if style_key.is_some() {
            app.select_only(id);
        } else {
            app.select_for_menu(id);
        }
    }
    let mut menu = egui::Popup::context_menu(&resp);
    if let Some(off) = ui.data(|d| d.get_temp::<egui::Vec2>(menu_at)) {
        menu = menu.at_position(rect.min + off);
    }
    menu.show(|ui| crate::layermenu::layer_menu(ui, app, style_key.is_some(), true));

    // The row's own drawing area (it does not move the list's layout).
    let mut cui = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let painter = cui.painter().clone();
    let cy = rect.center().y;
    let mut x = rect.left() + 4.0 + row.depth as f32 * INDENT;
    let line = Stroke::new(1.0, t.text_disabled);
    if let Some(last) = row.connector() {
        // From the fold arrow of the layer above down to this row.
        let cx = x - INDENT + 6.0;
        let bottom = if last { cy } else { rect.bottom() };
        painter.line_segment([pos2(cx, rect.top()), pos2(cx, bottom)], line);
        painter.line_segment([pos2(cx, cy), pos2(x - 1.0, cy)], line);
    }
    if matches!(row.kind, RowKind::Plain | RowKind::Owner { .. }) {
        if let RowKind::Owner { open, count, .. } = row.kind {
            let arrow = egui::Rect::from_center_size(pos2(x + 6.0, cy), vec2(14.0, height));
            let r = cui.interact(arrow, egui::Id::new(("layer_fx_fold", id)), own);
            let what = if open { "Hide" } else { "Show" };
            let r = crate::theme::named(r, &format!("{what} the effects of {name}")).on_hover_text(
                format!(
                    "{what} the {count} effect{} on this layer only",
                    if count == 1 { "" } else { "s" }
                ),
            );
            let tint = if r.hovered() { t.text } else { t.text_dim };
            fold_arrow(&painter, pos2(x + 6.0, cy), open, tint);
            if open {
                painter.line_segment(
                    [pos2(x + 6.0, cy + 6.0), pos2(x + 6.0, rect.bottom())],
                    line,
                );
            }
            if r.clicked() && !app.fx_collapsed.remove(&id) {
                app.fx_collapsed.insert(id);
            }
        } else if kind == LayerKind::Group {
            // A group folds its layers away (the same list of folded rows).
            let open = !app.fx_collapsed.contains(&id);
            let arrow = egui::Rect::from_center_size(pos2(x + 6.0, cy), vec2(14.0, height));
            let r = cui.interact(arrow, egui::Id::new(("layer_group_fold", id)), own);
            let what = if open { "Close" } else { "Open" };
            let r = crate::theme::named(r, &format!("{what} the group {name}")).on_hover_text(
                if open {
                    "Hide the layers in this group"
                } else {
                    "Show the layers in this group"
                },
            );
            let tint = if r.hovered() { t.text } else { t.text_dim };
            fold_arrow(&painter, pos2(x + 6.0, cy), open, tint);
            if r.clicked() && !app.fx_collapsed.remove(&id) {
                app.fx_collapsed.insert(id);
            }
        }
        x += 14.0;
    }
    if style_key.is_none() {
        let eye = if visible { Icon::Eye } else { Icon::EyeOff };
        let tint = if visible { t.text } else { t.text_disabled };
        let at = egui::Rect::from_center_size(pos2(x + 9.0, cy), vec2(20.0, 20.0));
        let r = cui.put(
            at,
            egui::Button::image(eye.image(15.0, tint))
                .frame(false)
                .sense(own),
        );
        if crate::theme::named(r, "Show or hide the layer")
            .on_hover_text("Show/hide")
            .clicked()
        {
            app.exec(SetVisible::new(look, !visible));
        }
    }
    x += 22.0;
    if tag > 0 {
        let r = egui::Rect::from_center_size(pos2(x + 2.0, cy), vec2(5.0, 14.0));
        painter.rect_filled(r, 2.0, crate::mergeui::tag_color(tag));
        x += 8.0;
    }
    if effect_row {
        // Effects and layer styles under their layer: a small dim picture, no tile.
        let icon = match (style_key, kind) {
            (None, LayerKind::Adjustment) => Icon::Adjustment,
            (None, LayerKind::LiveFilter) => Icon::LiveFilter,
            _ => Icon::Fx,
        };
        let r = egui::Rect::from_center_size(pos2(x + 7.0, cy), vec2(14.0, 14.0));
        icon.image(13.0, t.text_dim).paint_at(&cui, r);
        x += 18.0;
    } else {
        // Every layer shows its kind on a small tile (groups a folder, open or closed).
        let open = !app.fx_collapsed.contains(&id);
        let tile =
            egui::Rect::from_min_size(pos2(x, cy - KIND_TILE / 2.0), vec2(KIND_TILE, KIND_TILE));
        let tile_fill = if selected { t.panel } else { t.raised };
        painter.rect_filled(tile, crate::theme::RADIUS, tile_fill);
        let r = egui::Rect::from_center_size(tile.center(), vec2(14.0, 14.0));
        kind_icon(&app.doc, id, kind, open)
            .image(14.0, t.text_dim)
            .paint_at(&cui, r);
        x += KIND_TILE + 6.0;
    }

    // Marks and buttons at the right end.
    let mut right = cui.new_child(
        UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(rect.right() - 4.0, rect.bottom()),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 4.0;
    let mut any = false;
    if style_key.is_none() {
        any = true;
        if locked || hot {
            let (icon, tint) = if locked {
                (Icon::Lock, t.text)
            } else {
                (Icon::LockOpen, t.text_disabled)
            };
            let lock = egui::Button::image(icon.image(15.0, tint))
                .frame(false)
                .sense(own);
            if crate::theme::named(right.add(lock), "Lock the layer")
                .on_hover_text("Lock (no painting)")
                .clicked()
            {
                app.exec(SetLocked::new(id, !locked));
            }
        }
        if hot && app.doc.text(id).is_some() {
            let edit = egui::Button::image(Icon::Text.image(15.0, t.text_dim))
                .frame(false)
                .sense(own);
            let r = right.add(edit);
            tip_left(&right, &r, "Edit text");
            if r.clicked() {
                app.tool = crate::persona::Tool::Text;
                app.begin_text(Some(id), (0.0, 0.0));
            }
        }
        if let RowKind::Owner { count, .. } = row.kind {
            badge(&mut right, "fx", false, false, Sense::hover()).on_hover_text(format!(
                "{count} effect{} on this layer only",
                if count == 1 { "" } else { "s" }
            ));
        }
        if clipped {
            badge(&mut right, "clip", false, false, Sense::hover())
                .on_hover_text("Clipped to the layer below");
        }
        crate::livegroupui::badge(&mut right, sel_group_mode(app, look));
        if app.doc.mask(id).is_some() {
            let editing = app.selected == Some(id) && app.edit_mask;
            let enabled = app.doc.layer(id).is_some_and(|l| l.mask_enabled);
            // A disabled mask shows its mark faded.
            let mark = badge(&mut right, "M", editing, !enabled, own);
            let r = crate::theme::named(mark, "Layer mask");
            if r.on_hover_text(if enabled {
                "Layer mask: click to paint on it"
            } else {
                "Layer mask (turned off): click to paint on it"
            })
            .clicked()
            {
                app.selected = Some(id);
                app.edit_mask = true;
            }
        }
        if let Some(s) = app.doc.smart(id) {
            let (w, h) = s.native_size();
            badge(&mut right, "SO", false, false, Sense::hover()).on_hover_text(format!(
                "Smart object ({} {w} x {h} px). Layer > Smart Object > Edit Contents to change \
                 it",
                s.kind_name()
            ));
        }
        if let Some(sym) = app.doc.instance_symbol(id) {
            let who = app
                .doc
                .symbol(sym)
                .map_or(String::new(), |s| s.name.clone());
            badge(&mut right, "S", false, false, Sense::hover()).on_hover_text(format!(
                "Instance of the symbol \"{who}\". Edit the symbol to change all instances"
            ));
        }
    }
    let name_right = if any {
        right.min_rect().left() - 4.0
    } else {
        rect.right() - 4.0
    };
    let name_rect = egui::Rect::from_min_max(
        pos2(x, rect.top() + 2.0),
        pos2(name_right.max(x + 20.0), rect.bottom() - 2.0),
    );

    if style_key.is_none()
        && let Some((rid, text)) = app.renaming.as_mut()
        && *rid == id
    {
        let chars = text.chars().count();
        // A fixed id: the field keeps the keyboard even when the rows around it change.
        let field_id = egui::Id::new(("layer-rename-field", id));
        let edit = crate::theme::with_field_look(&mut cui, |ui| {
            // The field fills the name's room; its text sits in the middle of the row like
            // the painted name it replaces.
            ui.put(
                name_rect,
                egui::TextEdit::singleline(text)
                    .id(field_id)
                    .vertical_align(Align::Center),
            )
        });
        crate::theme::field_focus_edge(&cui, &edit);
        let edit = crate::theme::label_as(edit, "Layer name");
        let (frame_nr, clicking) = (
            cui.ctx().cumulative_frame_nr(),
            cui.input(|i| i.pointer.any_pressed() || i.pointer.any_click()),
        );
        let key = egui::Id::new(("layer-rename-opened", id));
        let opened: Option<RenameOpen> = cui.data(|d| d.get_temp(key));
        let mut state = opened.unwrap_or(RenameOpen {
            frame: frame_nr,
            armed: false,
        });
        // The whole name is selected when the field opens, so typing replaces it (and again
        // while the field is new and egui took the keyboard away, which drops the selection).
        if opened.is_none() || (!state.armed && !edit.has_focus() && *text == name) {
            let mut st = egui::TextEdit::load_state(cui.ctx(), field_id).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(chars),
            )));
            st.store(cui.ctx(), field_id);
        }
        // The field usually opens in the frame of a click outside it (the second click of a
        // double-click on the row, a menu item): egui then takes the keyboard away from the new
        // field at the end of that frame. Until a frame without a click has passed, the field
        // asks for the keyboard again every frame and a lost focus does not end the rename;
        // after that (armed), a click elsewhere keeps the new name.
        let armed = state.armed;
        if !armed {
            if frame_nr > state.frame && !clicking && edit.has_focus() {
                state.armed = true;
            }
            edit.request_focus();
            cui.ctx().request_repaint();
        }
        cui.data_mut(|d| d.insert_temp(key, state));
        let enter = cui.input(|i| i.key_pressed(egui::Key::Enter));
        let cancel = cui.input(|i| i.key_pressed(egui::Key::Escape));
        let elsewhere = armed && !edit.has_focus() && !cancel;
        let done = enter || (armed && edit.lost_focus()) || elsewhere;
        if done || cancel {
            cui.data_mut(|d| d.remove::<RenameOpen>(key));
        }
        if done && !cancel {
            let new_name = text.trim().to_string();
            if !new_name.is_empty() && new_name != name {
                app.exec(RenameLayer::new(id, new_name));
            }
        }
        if done || cancel {
            app.renaming = None;
        }
    } else {
        // A layer that does not match the search is dimmed, a group too.
        let dimmed = filtering && !matches.contains(&id) && !matches.contains(&look);
        let text = match (style_key, kind) {
            (Some(_), _) => RichText::new(label.clone()).italics().color(t.text_dim),
            _ if dimmed => RichText::new(name.clone()).color(t.text_disabled),
            (None, LayerKind::Group) => RichText::new(name.clone()).strong().color(t.text),
            _ => RichText::new(name.clone()).color(t.text),
        };
        let galley = egui::WidgetText::from(text).into_galley(
            &cui,
            Some(egui::TextWrapMode::Truncate),
            name_rect.width(),
            egui::TextStyle::Body,
        );
        let at = pos2(name_rect.left(), cy - galley.size().y / 2.0);
        painter
            .with_clip_rect(name_rect.expand(1.0))
            .galley(at, galley, t.text);
    }
    rect
}

/// When the name field of a row was opened, and whether it has had a frame without a click
/// since (`armed`): only then does a lost keyboard end the rename.
#[derive(Clone, Copy, Debug)]
struct RenameOpen {
    frame: u64,
    armed: bool,
}

/// Carries out a press on a row of the list: once the pointer moved `DRAG_START` points it is
/// a drag (a line with a dot shows where the layer will land, or an outline when it goes
/// inside a group or among a layer's own effects), and on release the layer moves there; let
/// go in place (however long the button was held, with a little jitter) it is a click that
/// selects the row's layer.
fn layer_drag(ui: &mut EguiUi, app: &mut Ui, rows: &[(crate::layertree::Row, egui::Rect)]) {
    let Some(mut press) = app.layer_drag else {
        return;
    };
    let (pointer, down, released, mods) = ui.input(|i| {
        (
            i.pointer.interact_pos().or(i.pointer.latest_pos()),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.pointer.primary_released(),
            i.modifiers,
        )
    });
    if !down && !released {
        // The release was missed (the pointer left the window): forget the press.
        app.layer_drag = None;
        return;
    }
    if !press.dragging
        && press.subject.is_some()
        && pointer.is_some_and(|p| p.distance(press.origin) > DRAG_START)
    {
        press.dragging = true;
        app.layer_drag = Some(press);
    }
    let subject = press
        .subject
        .filter(|&s| press.dragging && app.doc.layer(s).is_some());
    let (left, right, top, bottom) = rows.iter().fold(
        (f32::MAX, f32::MIN, f32::MAX, f32::MIN),
        |(l, r, t, b), (_, rect)| {
            (
                l.min(rect.left()),
                r.max(rect.right()),
                t.min(rect.top()),
                b.max(rect.bottom()),
            )
        },
    );
    let over_list = pointer.is_some_and(|p| p.x >= left - 24.0 && p.x <= right + 24.0);
    // A row of a larger selection drags the whole selection along (in its order).
    let moving: Vec<LayerId> =
        subject.map_or_else(Vec::new, |s| app.layers_to_drag(press.layer, s));
    let spot = match (subject, pointer) {
        (Some(_), Some(p)) if over_list => {
            crate::layertree::drop_spot_many(&app.doc, &moving, rows, p.y)
        }
        _ => None,
    };
    if let (Some(s), Some(p)) = (subject, pointer) {
        let t = crate::theme::tokens();
        let painter = ui.painter();
        match spot {
            Some(spot) => {
                let boxed = spot.into.and_then(|g| {
                    rows.iter()
                        .find(|(r, _)| r.id == g && r.connector().is_none())
                        .map(|(_, rect)| *rect)
                });
                if let Some(r) = boxed {
                    painter.rect_stroke(
                        r.shrink(1.0),
                        3.0,
                        egui::Stroke::new(2.0, t.accent),
                        egui::StrokeKind::Inside,
                    );
                } else {
                    let dot = egui::pos2(spot.line_x + 4.0, spot.line_y);
                    painter.line_segment(
                        [
                            egui::pos2(dot.x + 3.5, spot.line_y),
                            egui::pos2(right - 2.0, spot.line_y),
                        ],
                        egui::Stroke::new(2.0, t.accent),
                    );
                    painter.circle(dot, 3.5, t.panel, egui::Stroke::new(1.5, t.accent));
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            None => ui.ctx().set_cursor_icon(egui::CursorIcon::NoDrop),
        }
        // The name follows the pointer, so it is clear what is being moved.
        let name = app
            .doc
            .layer(press.layer)
            .or_else(|| app.doc.layer(s))
            .map_or(String::new(), |l| l.name.clone());
        let name = if moving.len() > 1 {
            format!("{name} and {} more", moving.len() - 1)
        } else {
            name
        };
        egui::Area::new(egui::Id::new("layer_drag_name"))
            .order(egui::Order::Tooltip)
            .fixed_pos(p + egui::vec2(14.0, 6.0))
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(name);
                });
            });
        // Near the top or bottom of the visible list, it scrolls.
        let clip = ui.clip_rect();
        if p.y < clip.top() + 20.0 && p.y > clip.top() - 60.0 {
            ui.scroll_with_delta(egui::vec2(0.0, 6.0));
        } else if p.y > clip.bottom() - 20.0 && p.y < clip.bottom() + 60.0 {
            ui.scroll_with_delta(egui::vec2(0.0, -6.0));
        }
        ui.ctx().request_repaint();
    }
    if released {
        app.layer_drag = None;
        match (subject, spot) {
            (Some(_), Some(spot)) => {
                // All the dragged layers in one undo step, in their order.
                app.move_layers_to(&moving, spot.parent, spot.index);
                if moving.len() > 1 {
                    // The selection stays; the pressed row becomes the active layer.
                    let mut keep = app.selection();
                    keep.retain(|&id| id != press.layer);
                    keep.push(press.layer);
                    app.select_layers(&keep, false);
                } else {
                    app.select_only(press.layer);
                }
            }
            // Dropped where it cannot go but still over the list (on itself, say): the click
            // it probably was.
            (Some(_), None) => {
                let in_list = pointer
                    .is_some_and(|p| over_list && p.y >= top - ROW_H && p.y <= bottom + ROW_H);
                if in_list {
                    row_clicked(app, press.layer, press.style, mods);
                    hold_settings(ui);
                }
            }
            (None, _) => {
                row_clicked(app, press.layer, press.style, mods);
                hold_settings(ui);
            }
        }
    }
}

/// Sliders for the selected adjustment layer. The layer changes live while a slider is dragged;
/// the whole drag is recorded as one undo step when it ends.
fn adjustment_controls(ui: &mut EguiUi, app: &mut Ui, id: LayerId) {
    let Some(live) = app.doc.adjustment(id).cloned() else {
        return;
    };
    let mut cur = live.clone();
    let (mut changed, mut finished) = (false, false);
    // Where the settings start: the curve box is sized from what is left in view below it.
    let top = ui.cursor().top();
    // Curves puts its heading on the row of its channel choice: the box needs the height.
    if !matches!(live, Adjustment::Curves { .. }) {
        ui.label(RichText::new(live.label()).strong());
    }

    let mut slider =
        |ui: &mut EguiUi, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>| {
            let r = ui.add(crate::slider::Slider::new(v, range).text(label));
            changed |= r.changed();
            finished |= r.drag_stopped() || (r.changed() && !r.dragged());
        };
    match &mut cur {
        Adjustment::BrightnessContrast {
            brightness,
            contrast,
        } => {
            slider(ui, "Brightness", brightness, -1.0..=1.0);
            slider(ui, "Contrast", contrast, -1.0..=1.0);
        }
        Adjustment::Exposure {
            stops,
            offset,
            gamma,
        } => {
            slider(ui, "Exposure (stops)", stops, -5.0..=5.0);
            slider(ui, "Offset", offset, -0.5..=0.5);
            slider(ui, "Gamma", gamma, 0.1..=4.0);
        }
        Adjustment::Levels {
            in_black,
            in_white,
            gamma,
            out_black,
            out_white,
        } => {
            slider(ui, "Input black", in_black, 0.0..=1.0);
            slider(ui, "Input white", in_white, 0.0..=1.0);
            slider(ui, "Gamma", gamma, 0.1..=10.0);
            slider(ui, "Output black", out_black, 0.0..=1.0);
            slider(ui, "Output white", out_white, 0.0..=1.0);
        }
        Adjustment::HueSaturation {
            hue,
            saturation,
            lightness,
        } => {
            slider(ui, "Hue", hue, -180.0..=180.0);
            slider(ui, "Saturation", saturation, -1.0..=1.0);
            slider(ui, "Lightness", lightness, -1.0..=1.0);
        }
        Adjustment::BlackAndWhite { red, green, blue } => {
            slider(ui, "Red", red, 0.0..=2.0);
            slider(ui, "Green", green, 0.0..=2.0);
            slider(ui, "Blue", blue, 0.0..=2.0);
        }
        Adjustment::Invert => {
            ui.weak("Nothing to set: inverts the colours below.");
        }
        Adjustment::Threshold { level } => slider(ui, "Level", level, 0.0..=1.0),
        Adjustment::Posterize { levels } => {
            let mut v = *levels as f32;
            slider(ui, "Levels", &mut v, 2.0..=64.0);
            *levels = v.round() as u32;
        }
        Adjustment::Vibrance {
            vibrance,
            saturation,
        } => {
            slider(ui, "Vibrance", vibrance, -1.0..=1.0);
            slider(ui, "Saturation", saturation, -1.0..=1.0);
        }
        Adjustment::Lut3D { lut, intensity } => {
            ui.label(format!(
                "{} ({} x {} x {})",
                if lut.title.is_empty() {
                    "Look-up table"
                } else {
                    lut.title.as_str()
                },
                lut.size,
                lut.size,
                lut.size
            ));
            slider(ui, "Intensity", intensity, 0.0..=1.0);
        }
        Adjustment::GradientMap { stops } => {
            let n = stops.len();
            let mut remove = None;
            for i in 0..n {
                let lo = if i == 0 { 0.0 } else { stops[i - 1].pos };
                let hi = if i + 1 == n { 1.0 } else { stops[i + 1].pos };
                let s = &mut stops[i];
                ui.horizontal(|ui| {
                    let r = ui
                        .add_field(
                            egui::DragValue::new(&mut s.pos)
                                .update_while_editing(false)
                                .range(lo..=hi)
                                .speed(0.005)
                                .fixed_decimals(2),
                        )
                        .named(&format!("Stop {} position", i + 1));
                    changed |= r.changed();
                    finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                    let c = crate::colorui::colour_row_srgb(
                        ui,
                        &format!("Stop {} colour", i + 1),
                        &mut s.color,
                    );
                    changed |= c.changed;
                    finished |= c.finished;
                    if ui.add_enabled(n > 2, egui::Button::new("Remove")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                stops.remove(i);
                changed = true;
                finished = true;
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        stops.len() < nvp_core::adjust::MAX_MAP_STOPS,
                        egui::Button::new("Add stop"),
                    )
                    .clicked()
                {
                    // Into the widest gap, with the colour the map has there.
                    let k = (0..stops.len() - 1)
                        .max_by(|&a, &b| {
                            (stops[a + 1].pos - stops[a].pos)
                                .total_cmp(&(stops[b + 1].pos - stops[b].pos))
                        })
                        .unwrap_or(0);
                    let pos = (stops[k].pos + stops[k + 1].pos) / 2.0;
                    let color = nvp_core::adjust::map_color(stops, pos);
                    stops.insert(k + 1, nvp_core::adjust::MapStop { pos, color });
                    changed = true;
                    finished = true;
                }
                if ui.button("Reverse").clicked() {
                    stops.reverse();
                    for s in stops.iter_mut() {
                        s.pos = 1.0 - s.pos;
                    }
                    changed = true;
                    finished = true;
                }
            });
        }
        Adjustment::ChannelMixer {
            matrix,
            constant,
            monochrome,
        } => {
            let mono_changed = ui.checkbox(monochrome, "Monochrome").changed();
            let key = egui::Id::new("channel_mixer_output");
            let mut out: usize = ui.data(|d| d.get_temp(key)).unwrap_or(0);
            if *monochrome {
                out = 0;
            } else {
                ui.horizontal(|ui| {
                    ui.label("Output channel");
                    for (i, name) in ["Red", "Green", "Blue"].into_iter().enumerate() {
                        ui.selectable_value(&mut out, i, name);
                    }
                });
            }
            ui.data_mut(|d| d.insert_temp(key, out));
            slider(ui, "From red", &mut matrix[out][0], -2.0..=2.0);
            slider(ui, "From green", &mut matrix[out][1], -2.0..=2.0);
            slider(ui, "From blue", &mut matrix[out][2], -2.0..=2.0);
            slider(ui, "Constant", &mut constant[out], -1.0..=1.0);
            changed |= mono_changed;
            finished |= mono_changed;
        }
        Adjustment::PhotoFilter {
            color,
            density,
            preserve_luminosity,
        } => {
            slider(ui, "Density", density, 0.0..=1.0);
            colour_row(ui, "Filter colour", color, &mut changed, &mut finished);
            let r = ui.checkbox(preserve_luminosity, "Preserve luminosity");
            changed |= r.changed();
            finished |= r.changed();
        }
        Adjustment::SelectiveColour { ranges, relative } => {
            let key = egui::Id::new("selective_colour_range");
            let mut pick: usize = ui.data(|d| d.get_temp(key)).unwrap_or(0);
            ui.horizontal_wrapped(|ui| {
                for (i, name) in nvp_core::adjust::RANGE_NAMES.into_iter().enumerate() {
                    ui.selectable_value(&mut pick, i, name);
                }
            });
            pick = pick.min(8);
            ui.data_mut(|d| d.insert_temp(key, pick));
            let r = &mut ranges[pick];
            slider(ui, "Cyan", &mut r[0], -1.0..=1.0);
            slider(ui, "Magenta", &mut r[1], -1.0..=1.0);
            slider(ui, "Yellow", &mut r[2], -1.0..=1.0);
            slider(ui, "Black", &mut r[3], -1.0..=1.0);
            let c = ui.checkbox(relative, "Relative (a share of the ink there is)");
            changed |= c.changed();
            finished |= c.changed();
        }
        Adjustment::LabTone {
            l_gain,
            a_shift,
            b_shift,
            chroma,
        } => {
            slider(ui, "Lightness gain (L)", l_gain, -1.0..=1.0);
            slider(ui, "Green - Red shift (a)", a_shift, -1.0..=1.0);
            slider(ui, "Blue - Yellow shift (b)", b_shift, -1.0..=1.0);
            slider(ui, "Chroma", chroma, -1.0..=1.0);
        }
        Adjustment::ShadowsHighlights {
            shadows,
            highlights,
            width,
        } => {
            slider(ui, "Shadows", shadows, -1.0..=1.0);
            slider(ui, "Highlights", highlights, -1.0..=1.0);
            slider(ui, "Tonal width", width, 0.05..=1.0);
        }
        Adjustment::ColorBalance {
            shadows,
            midtones,
            highlights,
            preserve_luminosity,
        } => {
            let tone = &mut app.balance_tone;
            ui.horizontal(|ui| {
                for (i, name) in ["Shadows", "Midtones", "Highlights"]
                    .into_iter()
                    .enumerate()
                {
                    ui.selectable_value(tone, i, name);
                }
            });
            let v = match *tone {
                0 => shadows,
                1 => midtones,
                _ => highlights,
            };
            slider(ui, "Cyan - Red", &mut v[0], -1.0..=1.0);
            slider(ui, "Magenta - Green", &mut v[1], -1.0..=1.0);
            slider(ui, "Yellow - Blue", &mut v[2], -1.0..=1.0);
            let r = ui.checkbox(preserve_luminosity, "Preserve luminosity");
            changed |= r.changed();
            finished |= r.changed();
        }
        Adjustment::Curves {
            master,
            red,
            green,
            blue,
        } => {
            let channel = &mut app.curve_channel;
            ui.horizontal(|ui| {
                ui.label(RichText::new(live.label()).strong());
                ui.add_space(crate::theme::SPACE_SM);
                for (i, name) in ["RGB", "R", "G", "B"].into_iter().enumerate() {
                    ui.selectable_value(channel, i, name);
                }
            });
            let [r_ink, g_ink, b_ink] = crate::theme::channel_inks();
            let (curve, tint) = match *channel {
                1 => (red, r_ink),
                2 => (green, g_ink),
                3 => (blue, b_ink),
                // The master curve in the text colour: a fixed light grey vanished in the light
                // looks' pale well.
                _ => (master, crate::theme::tokens().text),
            };
            // The box, the hint and Reset under it, and the new layer's row under the
            // settings, all in view when the list's view is tall enough: the box gives way
            // (down to its least side) instead of being cut by the toolbar.
            let gap = ui.spacing().item_spacing.y;
            let line = ui.spacing().interact_size.y;
            let below = 2.0 * line + 4.0 * gap + ROW_H + 2.0;
            // The height of the list's view (not where the box sits in it: the list scrolls).
            let mut room = ui.clip_rect().height() - (ui.cursor().top() - top) - below;
            // In a low view the hint line under the box becomes the box's tooltip, so the box
            // keeps more of its size (a docked 1280 x 720 window cut it by 20-25 points).
            let hint_line = room >= crate::curve_editor::MIN_SIDE;
            if !hint_line {
                room += line + gap;
            }
            let width = ui.available_width();
            let side = crate::curve_editor::box_side(width, room);
            // The panel still asks the dock for the box at its full size.
            let full = crate::curve_editor::box_side(width, f32::INFINITY);
            ui.data_mut(|d| d.insert_temp(egui::Id::new(SETTINGS_SHRUNK), full - side));
            let edit = crate::curve_editor::curve_editor(
                ui,
                curve,
                tint,
                side,
                (!hint_line).then_some(CURVE_HINT),
            );
            changed |= edit.changed;
            finished |= edit.finished;
            if hint_line {
                ui.weak(CURVE_HINT);
            }
        }
    }
    if ui.button("Reset").clicked()
        && let Some(neutral) = Adjustment::default_for(live.kind())
    {
        cur = neutral;
        changed = true;
        finished = true;
    }

    if changed && cur != live {
        if app.adj_edit.as_ref().is_some_and(|(e, _)| *e != id) {
            app.commit_adj_edit();
        }
        if app.adj_edit.is_none() {
            app.adj_edit = Some((id, live));
        }
        let _ = app.doc.set_adjustment(id, cur.clone());
    }
    if finished {
        app.commit_adj_edit();
    }
}

impl Ui {
    /// Records the live Transform panel change still waiting (a drag or a typed value) as one
    /// undo step.
    pub(crate) fn commit_xform_edit(&mut self) {
        let Some((edited, before)) = self.xform_edit.take() else {
            return;
        };
        let now = self.doc.layer(edited).map(|l| l.transform);
        if let Some(now) = now
            && now != before
        {
            if let Some(l) = self.doc.layer_mut(edited) {
                l.transform = before;
            }
            self.exec_transform(edited, now);
        }
    }

    /// Records the live text wrap margin change still waiting as one undo step.
    pub(crate) fn commit_wrap_edit(&mut self) {
        let Some((edited, was)) = self.wrap_edit.take() else {
            return;
        };
        let now = self.doc.wrap(edited);
        if now != was {
            let _ = self.doc.set_wrap(edited, was);
            self.exec(nvp_core::SetWrap::new(edited, now));
        }
    }

    /// Records the live adjustment change still waiting as one undo step.
    pub(crate) fn commit_adj_edit(&mut self) {
        let Some((id, before)) = self.adj_edit.take() else {
            return;
        };
        let Some(now) = self.doc.adjustment(id).cloned() else {
            return;
        };
        if before != now {
            // Put the old setting back so the command records the real before/after.
            let _ = self.doc.set_adjustment(id, before);
            self.exec(SetAdjustment::new(id, now));
        }
    }

    /// Records the live filter change still waiting as one undo step.
    pub(crate) fn commit_filter_edit(&mut self) {
        let Some((id, before)) = self.filter_edit.take() else {
            return;
        };
        let Some(now) = self.doc.filter(id).cloned() else {
            return;
        };
        if before != now {
            let _ = self.doc.set_filter(id, before);
            self.exec(SetFilter::new(id, now));
        }
    }
}

/// The controls of a library effect, made from its table (`nvp_core::fxlib::LIBRARY`): a slider
/// per number, a drop-down per choice, a box per switch and a colour row per colour; the clock
/// is written by the animation and never shown. Returns (changed, finished) like
/// `filter_sliders`.
pub fn fx_controls(ui: &mut EguiUi, fx: &mut nvp_core::Fx) -> (bool, bool) {
    use nvp_core::fxlib::PKind;
    let (mut changed, mut finished) = (false, false);
    let kind = fx.kind;
    for (slot, spec) in nvp_core::Fx::shown_params(kind) {
        match spec.kind {
            PKind::Num { min, max, .. } | PKind::Int { min, max, .. } => {
                let mut v = fx.p[slot];
                let mut s = crate::slider::Slider::new(&mut v, min..=max)
                    .text(spec.label)
                    .label_first(FILTER_LABEL);
                if matches!(spec.kind, PKind::Int { .. }) {
                    s = s.integer();
                }
                let r = ui.add(s);
                if r.changed() {
                    fx.p[slot] = spec.tame(v, 0);
                    changed = true;
                }
                finished |= r.drag_stopped() || (r.changed() && !r.dragged());
            }
            PKind::Choice { options, .. } => {
                let mut i = (fx.p[slot].max(0.0) as usize).min(options.len() - 1);
                ui.horizontal(|ui| {
                    filter_label(ui, spec.label);
                    let r = egui::ComboBox::from_id_salt(("fx_choice", kind.id(), slot))
                        .selected_text(options[i])
                        .show_ui(ui, |ui| {
                            let mut picked = false;
                            for (n, o) in options.iter().enumerate() {
                                picked |= ui.selectable_value(&mut i, n, *o).changed();
                            }
                            picked
                        });
                    crate::theme::label_as(r.response, spec.label);
                    if r.inner == Some(true) {
                        fx.p[slot] = i as f32;
                        changed = true;
                        finished = true;
                    }
                });
            }
            PKind::Switch { .. } => {
                let mut on = fx.p[slot] >= 0.5;
                if ui.checkbox(&mut on, spec.label).changed() {
                    fx.p[slot] = if on { 1.0 } else { 0.0 };
                    changed = true;
                    finished = true;
                }
            }
            PKind::Colour { .. } => {
                let mut c = [fx.p[slot], fx.p[slot + 1], fx.p[slot + 2]];
                let (mut ch, mut fin) = (false, false);
                colour_row(ui, spec.label, &mut c, &mut ch, &mut fin);
                if ch {
                    for (j, v) in c.iter().enumerate() {
                        fx.p[slot + j] = spec.tame(*v, j);
                    }
                }
                changed |= ch;
                finished |= fin;
            }
            PKind::Clock => {}
        }
    }
    if ui
        .button("Reset settings")
        .on_hover_text("Puts every setting of this effect back to its standard value")
        .clicked()
    {
        let clock = nvp_core::Fx::clock_slot(kind).map(|c| fx.p[c]);
        *fx = nvp_core::Fx::new(kind);
        if let (Some(c), Some(t)) = (nvp_core::Fx::clock_slot(kind), clock) {
            fx.p[c] = t;
        }
        changed = true;
        finished = true;
    }
    (changed, finished)
}

/// Sliders for the selected live filter layer; the same live-then-one-undo-step behaviour as
/// `adjustment_controls`.
/// The sliders for one filter's settings. Returns (changed, finished): `finished` is when an
/// undo step should be recorded (a drag ended or a one-shot change was made).
/// One colour setting of a filter, layer effect or adjustment: its label, then the shared
/// colour button (full picker with hex field, live while picking) and the hex field. The pick
/// becomes one undo step when it ends (the popup closes, Enter, a swatch). `label` is also the
/// screen-reader name of the button.
fn colour_row(
    ui: &mut EguiUi,
    label: &str,
    color: &mut [f32; 3],
    changed: &mut bool,
    finished: &mut bool,
) {
    ui.horizontal(|ui| {
        filter_label(ui, label);
        let p = crate::colorui::colour_row_srgb(ui, label, color);
        *changed |= p.changed;
        *finished |= p.finished;
    });
}

/// The label cell in front of a filter setting that is not a slider (colour, seed, style): the
/// same left-aligned `FILTER_LABEL` wide cell as `Slider::label_first`, so every control of a
/// filter starts at the same place (`add_sized` centred the label, which did not line up).
fn filter_label(ui: &mut EguiUi, label: &str) {
    let h = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        egui::vec2(FILTER_LABEL, h),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(FILTER_LABEL);
            ui.add(egui::Label::new(label).truncate())
        },
    );
}

pub fn filter_sliders(ui: &mut EguiUi, cur: &mut Filter) -> (bool, bool) {
    let (mut changed, mut finished) = (false, false);
    let mut slider =
        |ui: &mut EguiUi, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>| {
            let r = ui.add(
                crate::slider::Slider::new(v, range)
                    .text(label)
                    .label_first(FILTER_LABEL),
            );
            changed |= r.changed();
            finished |= r.drag_stopped() || (r.changed() && !r.dragged());
        };
    match cur {
        Filter::GaussianBlur { radius } => slider(ui, "Radius", radius, 0.0..=100.0),
        Filter::MotionBlur { length, angle } => {
            slider(ui, "Length", length, 0.0..=200.0);
            slider(ui, "Angle", angle, -180.0..=180.0);
        }
        Filter::UnsharpMask { radius, amount } => {
            slider(ui, "Radius", radius, 0.1..=50.0);
            slider(ui, "Amount", amount, 0.0..=5.0);
        }
        Filter::AddNoise {
            amount,
            monochrome,
            seed,
        } => {
            slider(ui, "Amount", amount, 0.0..=1.0);
            let r = ui.checkbox(monochrome, "Monochrome");
            changed |= r.changed();
            finished |= r.changed();
            ui.horizontal(|ui| {
                filter_label(ui, "Seed");
                let r = ui
                    .add_field(
                        egui::DragValue::new(seed)
                            .update_while_editing(false)
                            .range(0..=1_000_000),
                    )
                    .named("Seed");
                changed |= r.changed();
                finished |= r.drag_stopped() || (r.changed() && !r.dragged());
            });
        }
        Filter::Pixelate { size } => {
            let mut v = *size as f32;
            slider(ui, "Block size", &mut v, 1.0..=64.0);
            *size = v.round() as u32;
        }
        Filter::Vignette {
            amount,
            radius,
            softness,
        } => {
            slider(ui, "Amount", amount, -1.0..=1.0);
            slider(ui, "Radius", radius, 0.0..=1.5);
            slider(ui, "Softness", softness, 0.0..=1.5);
        }
        Filter::Median { radius } => {
            let mut v = *radius as f32;
            slider(ui, "Radius", &mut v, 0.0..=4.0);
            *radius = v.round() as u32;
        }
        Filter::LensBlur { radius } => slider(ui, "Radius", radius, 0.0..=16.0),
        Filter::DustScratches { radius, threshold } => {
            let mut v = *radius as f32;
            slider(ui, "Radius", &mut v, 0.0..=4.0);
            *radius = v.round() as u32;
            slider(ui, "Threshold", threshold, 0.0..=1.0);
        }
        Filter::OilPaint { radius } => {
            let mut v = *radius as f32;
            slider(ui, "Radius", &mut v, 0.0..=6.0);
            *radius = v.round() as u32;
        }
        Filter::LocalContrast {
            radius,
            amount,
            edges,
        } => {
            slider(ui, "Radius", radius, 0.5..=100.0);
            slider(ui, "Amount", amount, -1.0..=3.0);
            slider(ui, "Edge protection width", edges, 0.02..=1.0);
        }
        Filter::Clarity { radius, amount } => {
            slider(ui, "Radius", radius, 0.5..=100.0);
            slider(ui, "Amount", amount, -1.0..=3.0);
        }
        Filter::Cutout {
            levels,
            simplicity,
            fidelity,
        } => {
            let mut v = *levels as f32;
            slider(ui, "Number of levels", &mut v, 2.0..=8.0);
            *levels = v.round() as u32;
            slider(ui, "Edge simplicity", simplicity, 0.0..=10.0);
            let mut v = *fidelity as f32;
            slider(ui, "Edge fidelity", &mut v, 1.0..=3.0);
            *fidelity = v.round() as u32;
        }
        Filter::LensFlare(f) => {
            use nvp_core::flare::{FLARE_STYLE_LABELS, LensFlare};
            // Controls other than sliders report here (the slider closure holds the flags).
            let (mut ch, mut fin) = (false, false);
            ui.horizontal(|ui| {
                filter_label(ui, "Style");
                let mut style = f.style;
                egui::ComboBox::from_id_salt("lens flare style")
                    .selected_text(FLARE_STYLE_LABELS[(style as usize).min(5)])
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for (i, name) in FLARE_STYLE_LABELS.iter().enumerate() {
                            ui.selectable_value(&mut style, i as u32, *name);
                        }
                    })
                    .response
                    .named("Flare style")
                    .on_hover_text(
                        "Choosing a style sets every setting below to that style's starting \
                         look; the light stays where it is.",
                    );
                if style != f.style {
                    // A style is a starting look: its own settings, the light kept in place.
                    *f = LensFlare {
                        x: f.x,
                        y: f.y,
                        ..LensFlare::preset(style)
                    };
                    ch = true;
                    fin = true;
                }
            });
            let mut x = f.x * 100.0;
            slider(ui, "Light X (% of width)", &mut x, -100.0..=200.0);
            f.x = x / 100.0;
            let mut y = f.y * 100.0;
            slider(ui, "Light Y (% of height)", &mut y, -100.0..=200.0);
            f.y = y / 100.0;
            slider(ui, "Brightness", &mut f.intensity, 0.0..=4.0);
            slider(ui, "Size", &mut f.size, 0.1..=5.0);
            colour_row(ui, "Light colour", &mut f.tint, &mut ch, &mut fin);
            let mut v = f.ghosts as f32;
            slider(ui, "Ghosts", &mut v, 0.0..=16.0);
            f.ghosts = v.round() as u32;
            slider(ui, "Ghost spread", &mut f.spread, 0.0..=2.0);
            let mut v = f.blades as f32;
            slider(ui, "Aperture blades (0 = round)", &mut v, 0.0..=12.0);
            let blades = v.round() as u32;
            f.blades = if blades < 3 { 0 } else { blades };
            slider(ui, "Aperture rotation", &mut f.rotation, -180.0..=180.0);
            slider(ui, "Streak length", &mut f.streak, 0.0..=2.0);
            slider(ui, "Streak angle", &mut f.streak_angle, -180.0..=180.0);
            slider(ui, "Colour fringes", &mut f.dispersion, 0.0..=1.0);
            slider(ui, "Glow falloff", &mut f.falloff, 0.5..=4.0);
            slider(
                ui,
                "Ring strength",
                &mut f.ring,
                0.0..=nvp_core::flare::MAX_FLARE_RING,
            );
            slider(
                ui,
                "Ring size",
                &mut f.ring_size,
                nvp_core::flare::MIN_FLARE_RING_SIZE..=nvp_core::flare::MAX_FLARE_RING_SIZE,
            );
            ui.horizontal(|ui| {
                filter_label(ui, "Seed");
                let r = ui
                    .add_field(
                        egui::DragValue::new(&mut f.seed)
                            .update_while_editing(false)
                            .range(0..=1_000_000),
                    )
                    .named("Flare seed");
                ch |= r.changed();
                fin |= r.drag_stopped() || (r.changed() && !r.dragged());
                if ui
                    .button("Shuffle")
                    .on_hover_text("New places, sizes and colours for the ghosts")
                    .clicked()
                {
                    f.seed = (f.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345)) % 1_000_000;
                    ch = true;
                    fin = true;
                }
            });
            ui.weak("Move tool: drag the light's handle on the canvas.");
            changed |= ch;
            finished |= fin;
        }
        Filter::StickerOutline(st) => {
            // Controls other than sliders report here (the slider closure holds the flags).
            let (mut ch, mut fin) = (false, false);
            slider(
                ui,
                "Border width",
                &mut st.width,
                0.0..=nvp_core::filter::MAX_STICKER,
            );
            slider(ui, "Border opacity", &mut st.opacity, 0.0..=1.0);
            colour_row(ui, "Border colour", &mut st.color, &mut ch, &mut fin);
            slider(
                ui,
                "Cut line width",
                &mut st.width2,
                0.0..=nvp_core::filter::MAX_STICKER,
            );
            slider(ui, "Cut line opacity", &mut st.opacity2, 0.0..=1.0);
            colour_row(ui, "Cut line colour", &mut st.color2, &mut ch, &mut fin);
            let mut hard = st.corners == 1;
            let r = ui
                .checkbox(&mut hard, "Hard corners")
                .on_hover_text("Square corners instead of rounded ones");
            if r.changed() {
                st.corners = u32::from(hard);
                ch = true;
                fin = true;
            }
            changed |= ch;
            finished |= fin;
        }
        // The effects library: controls made from its table.
        Filter::Fx(fx) => {
            let (ch, fin) = fx_controls(ui, fx);
            changed |= ch;
            finished |= fin;
        }
        // Turns brightness into transparency; nothing to set.
        Filter::LumaToAlpha => {}
        // Between two linear working spaces (scene colour of 32-bit documents).
        Filter::ColourTransform { from, to } => {
            for (label, space) in [("From", from), ("To", to)] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    let r = egui::ComboBox::from_id_salt(("colour_transform", label))
                        .selected_text(space.label())
                        .show_ui(ui, |ui| {
                            let mut picked = false;
                            for w in nvp_core::WorkingSpace::ALL {
                                picked |= ui.selectable_value(space, w, w.label()).changed();
                            }
                            picked
                        });
                    crate::theme::named(
                        r.response,
                        &format!("Colour transform {} space", label.to_lowercase()),
                    );
                    if r.inner == Some(true) {
                        changed = true;
                        finished = true;
                    }
                });
            }
        }
        Filter::Dehaze {
            strength,
            patch,
            auto_light,
            light,
        } => {
            slider(ui, "Strength", strength, 0.0..=1.0);
            let mut v = *patch as f32;
            slider(ui, "Patch radius", &mut v, 1.0..=15.0);
            *patch = v.round() as u32;
            let r = ui.checkbox(auto_light, "Estimate the atmospheric light");
            changed |= r.changed();
            finished |= r.changed();
            if !*auto_light {
                colour_row(ui, "Light colour", light, &mut changed, &mut finished);
            }
        }
        Filter::Bloom {
            threshold,
            radius,
            intensity,
        } => {
            slider(ui, "Threshold", threshold, 0.0..=1.0);
            slider(ui, "Spread", radius, 0.0..=50.0);
            slider(ui, "Intensity", intensity, 0.0..=3.0);
        }
        Filter::OuterGlow {
            color,
            opacity,
            size,
            spread,
        } => {
            slider(ui, "Opacity", opacity, 0.0..=1.0);
            slider(ui, "Size", size, 0.0..=100.0);
            slider(ui, "Spread", spread, 0.0..=1.0);
            colour_row(ui, "Glow colour", color, &mut changed, &mut finished);
        }
        Filter::GradientOverlay {
            from,
            to,
            opacity,
            angle,
            ..
        } => {
            slider(ui, "Opacity", opacity, 0.0..=1.0);
            slider(ui, "Angle", angle, -180.0..=180.0);
            colour_row(ui, "From colour", from, &mut changed, &mut finished);
            colour_row(ui, "To colour", to, &mut changed, &mut finished);
        }
        Filter::PatternOverlay {
            kind,
            scale,
            angle,
            opacity,
            color_a,
            color_b,
        } => {
            slider(ui, "Opacity", opacity, 0.0..=1.0);
            slider(ui, "Scale", scale, 2.0..=200.0);
            slider(ui, "Angle", angle, -180.0..=180.0);
            ui.horizontal(|ui| {
                for (value, name) in [(0, "Stripes"), (1, "Checks"), (2, "Dots"), (3, "Grid")] {
                    let r = ui.selectable_value(kind, value, name);
                    changed |= r.changed();
                    finished |= r.changed();
                }
            });
            colour_row(ui, "First colour", color_a, &mut changed, &mut finished);
            colour_row(ui, "Second colour", color_b, &mut changed, &mut finished);
        }
        Filter::HighPass { radius } => slider(ui, "Radius", radius, 0.1..=100.0),
        Filter::Emboss { angle, depth } => {
            slider(ui, "Angle", angle, -180.0..=180.0);
            slider(ui, "Depth", depth, 0.0..=5.0);
        }
        Filter::Ripple {
            amplitude,
            wavelength,
            phase,
            axis,
        } => {
            slider(ui, "Amplitude", amplitude, 0.0..=100.0);
            slider(ui, "Wavelength", wavelength, 4.0..=500.0);
            slider(ui, "Phase", phase, -360.0..=360.0);
            ui.horizontal(|ui| {
                for (value, name) in [(0, "Both"), (1, "Sideways"), (2, "Up and down")] {
                    let r = ui.selectable_value(axis, value, name);
                    changed |= r.changed();
                    finished |= r.changed();
                }
            });
        }
        Filter::Twirl {
            angle,
            extent,
            cx,
            cy,
        } => {
            slider(ui, "Angle", angle, -720.0..=720.0);
            slider(ui, "Size", extent, 0.05..=1.5);
            slider(ui, "Centre X", cx, 0.0..=1.0);
            slider(ui, "Centre Y", cy, 0.0..=1.0);
        }
        Filter::Spherize {
            amount,
            extent,
            cx,
            cy,
        } => {
            slider(ui, "Amount", amount, -1.0..=1.0);
            slider(ui, "Size", extent, 0.05..=1.5);
            slider(ui, "Centre X", cx, 0.0..=1.0);
            slider(ui, "Centre Y", cy, 0.0..=1.0);
        }
        Filter::Bevel {
            highlight,
            shadow,
            highlight_opacity,
            shadow_opacity,
            size,
            depth,
            dx,
            dy,
        } => {
            slider(ui, "Light opacity", highlight_opacity, 0.0..=1.0);
            slider(ui, "Shadow opacity", shadow_opacity, 0.0..=1.0);
            slider(ui, "Size", size, 0.0..=100.0);
            slider(ui, "Depth", depth, 0.0..=5.0);
            slider(ui, "Light X", dx, -200.0..=200.0);
            slider(ui, "Light Y", dy, -200.0..=200.0);
            colour_row(ui, "Light colour", highlight, &mut changed, &mut finished);
            colour_row(ui, "Shadow colour", shadow, &mut changed, &mut finished);
        }
        Filter::DropShadow {
            color,
            opacity,
            size,
            spread,
            dx,
            dy,
        }
        | Filter::Satin {
            color,
            opacity,
            size,
            spread,
            dx,
            dy,
        }
        | Filter::InnerShade {
            color,
            opacity,
            size,
            choke: spread,
            dx,
            dy,
        } => {
            slider(ui, "Opacity", opacity, 0.0..=1.0);
            slider(ui, "Size", size, 0.0..=100.0);
            slider(ui, "Spread", spread, 0.0..=1.0);
            slider(ui, "Offset X", dx, -200.0..=200.0);
            slider(ui, "Offset Y", dy, -200.0..=200.0);
            colour_row(ui, "Colour", color, &mut changed, &mut finished);
        }
        Filter::ColorOverlay { color, opacity } => {
            slider(ui, "Opacity", opacity, 0.0..=1.0);
            colour_row(ui, "Colour", color, &mut changed, &mut finished);
        }
        Filter::Stroke {
            color,
            opacity,
            width,
            position,
        } => {
            slider(ui, "Opacity", opacity, 0.0..=1.0);
            slider(ui, "Width", width, 0.0..=16.0);
            ui.horizontal(|ui| {
                for (value, name) in [(0, "Outside"), (1, "Inside"), (2, "Centre")] {
                    let r = ui.selectable_value(position, value, name);
                    changed |= r.changed();
                    finished |= r.changed();
                }
            });
            colour_row(ui, "Colour", color, &mut changed, &mut finished);
        }
    }
    (changed, finished)
}

fn filter_controls(ui: &mut EguiUi, app: &mut Ui, id: LayerId) {
    let Some(live) = app.doc.filter(id).cloned() else {
        return;
    };
    let mut cur = live;
    let (mut changed, mut finished) = (false, false);
    ui.label(RichText::new(live.label()).strong());

    let (c, f) = filter_sliders(ui, &mut cur);
    changed |= c;
    finished |= f;
    if ui.button("Reset").clicked()
        && let Some(neutral) = Filter::default_for(live.kind())
    {
        cur = neutral;
        changed = true;
        finished = true;
    }

    if changed && cur != live {
        if app.filter_edit.as_ref().is_some_and(|(e, _)| *e != id) {
            app.commit_filter_edit();
        }
        if app.filter_edit.is_none() {
            app.filter_edit = Some((id, live));
        }
        let _ = app.doc.set_filter(id, cur);
    }
    if finished {
        app.commit_filter_edit();
    }
}

fn sel_group_mode(app: &Ui, id: LayerId) -> nvp_core::GroupMode {
    app.doc.layer(id).map(|l| l.group_mode).unwrap_or_default()
}

/// The blend mode and the opacity of the selected layer, on one row (their names are in the
/// tooltips and for screen readers).
/// The short Layer / Mask choice of `layers_head` (named "Edit layer" / "Edit mask" for screen
/// readers and in their tips, as the full-width row is).
fn edit_target_pair(ui: &mut EguiUi, app: &mut Ui) {
    for (mask, short, name) in [(false, "Layer", "Edit layer"), (true, "Mask", "Edit mask")] {
        let r = ui.selectable_value(&mut app.edit_mask, mask, short);
        crate::theme::label_as(r, name).on_hover_text(name);
    }
}

fn look_row(ui: &mut EguiUi, app: &mut Ui, id: LayerId, blend: Option<BlendMode>, opacity: f32) {
    ui.horizontal(|ui| {
        if let Some(current) = blend {
            blend_mode_combo(ui, app, id, current);
        }
        opacity_slider(ui, app, id, opacity);
    });
}

fn blend_mode_combo(ui: &mut EguiUi, app: &mut Ui, id: LayerId, current: BlendMode) {
    let mut chosen = None;
    let combo = egui::ComboBox::from_id_salt("blend_mode")
        .selected_text(current.label())
        .width(104.0)
        .show_ui(ui, |ui| {
            for mode in BlendMode::ALL {
                if ui.selectable_label(mode == current, mode.label()).clicked() {
                    chosen = Some(mode);
                }
            }
        });
    crate::theme::label_as(combo.response, "Blend mode").on_hover_text("Blend mode");
    if let Some(mode) = chosen {
        app.exec(SetBlendMode::new(id, mode));
    }
}

/// The slider changes the layer live while dragging, and records ONE undo step when released.
fn opacity_slider(ui: &mut EguiUi, app: &mut Ui, id: LayerId, current: f32) {
    {
        let key = egui::Id::new(("opacity_start", id));
        let mut percent = current * 100.0;
        // The track takes what the row leaves next to its number field.
        let track = (ui.available_width()
            - crate::slider::FIELD_WIDTH
            - 2.0 * ui.spacing().item_spacing.x
            - 4.0)
            .clamp(48.0, 220.0);
        let r = crate::theme::label_as(
            ui.add(
                crate::slider::Slider::new(&mut percent, 0.0..=100.0)
                    .suffix(" %")
                    // Whole per cent unless the layer has a fraction: without a limit the
                    // field picked its decimals from the track's width, so the same 100 %
                    // read "100.0 %" in a wider or narrower panel.
                    .max_decimals(1)
                    .trim_decimals()
                    .width(track),
            ),
            "Opacity",
        )
        .on_hover_text("Opacity");
        if r.drag_started() || (r.changed() && !r.dragged() && !r.drag_stopped()) {
            ui.memory_mut(|m| m.data.insert_temp(key, current));
        }
        if r.changed()
            && let Some(layer) = app.doc.layer_mut(id)
        {
            layer.opacity = percent / 100.0;
        }
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            let start: f32 = ui.memory(|m| m.data.get_temp(key)).unwrap_or(current);
            if (start - percent / 100.0).abs() > f32::EPSILON {
                // Put the old value back so the command records the real before/after.
                if let Some(layer) = app.doc.layer_mut(id) {
                    layer.opacity = start;
                }
                app.exec(SetOpacity::new(id, percent / 100.0));
            }
        }
    }
}

fn history(ui: &mut EguiUi, app: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.button("Undo").clicked() {
            app.undo();
        }
        if ui.button("Redo").clicked() {
            app.redo();
        }
    });
    ui.separator();
    // The dock group's own scroll area scrolls the list.
    for (i, label) in app.history.labels().enumerate() {
        ui.label(format!("{}. {label}", i + 1));
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;
    use nvp_core::{Document, History};

    /// Bottom to top: a, b, c, d (plain pixel layers), and a blur that belongs to `a` alone,
    /// put there the way the program does it.
    fn app() -> (Ui, [LayerId; 4]) {
        let mut app = Ui::new();
        app.doc = Document::new(64, 64, 72.0);
        app.history = History::new();
        let a = app.doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = app.doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        let c = app.doc.add_layer(None, "c", LayerKind::Pixel).unwrap();
        let d = app.doc.add_layer(None, "d", LayerKind::Pixel).unwrap();
        app.select_only(a);
        app.add_filter("gaussian_blur");
        app.select_only(d);
        app.history = History::new();
        (app, [a, b, c, d])
    }

    fn frame(ctx: &egui::Context, app: &mut Ui, events: Vec<egui::Event>, time: f64) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 900.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            egui::CentralPanel::default().show(u, |u| layers_body(u, app));
        });
        out.textures_delta.clear();
    }

    fn rows(ctx: &egui::Context) -> Vec<(LayerId, &'static str, egui::Rect)> {
        ctx.data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
            .expect("the list was drawn")
    }

    fn row_of(ctx: &egui::Context, id: LayerId) -> egui::Rect {
        rows(ctx)
            .into_iter()
            .find(|(i, tag, _)| *i == id && (*tag == "plain" || *tag == "owner"))
            .expect("a row for the layer")
            .2
    }

    #[test]
    fn a_rename_ends_with_enter_and_with_a_click_elsewhere() {
        let key = |k| egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let (mut app, [_, b, ..]) = app();
        let ctx = egui::Context::default();
        let mut t = 0.0;
        frame(&ctx, &mut app, vec![], t);
        app.renaming = Some((b, "b2".to_string()));
        for _ in 0..3 {
            t += 0.1;
            frame(&ctx, &mut app, vec![], t);
        }
        assert!(
            app.renaming.is_some(),
            "the field stays open while it has focus"
        );
        t += 0.1;
        frame(&ctx, &mut app, vec![key(egui::Key::Enter)], t);
        assert!(app.renaming.is_none(), "Enter ends the rename");
        assert_eq!(
            app.doc.layer(b).map(|l| l.name.clone()).as_deref(),
            Some("b2")
        );
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Presses at `from`, moves through `path` (one frame each) and lets go at the last point.
    fn gesture(
        ctx: &egui::Context,
        app: &mut Ui,
        from: egui::Pos2,
        path: &[egui::Pos2],
        t: &mut f64,
    ) {
        let press = vec![egui::Event::PointerMoved(from), button(from, true)];
        frame(ctx, app, press, *t);
        for &p in path {
            *t += 0.05;
            frame(ctx, app, vec![egui::Event::PointerMoved(p)], *t);
        }
        *t += 0.05;
        let end = path.last().copied().unwrap_or(from);
        frame(ctx, app, vec![button(end, false)], *t);
        *t += 0.05;
        frame(ctx, app, vec![], *t);
    }

    /// Layer rows are 30 pt and the effect rows under them 24 pt; a folded group hides its
    /// layers, opened again it shows them.
    #[test]
    fn rows_are_thirty_points_and_a_group_folds_its_layers() {
        let (ctx, mut app, [a, ..], mut t) = start();
        let all = rows(&ctx);
        assert!(all.iter().any(|(id, tag, _)| *id == a && *tag == "owner"));
        for (id, tag, rect) in &all {
            let want = if *tag == "plain" || *tag == "owner" {
                ROW_H
            } else {
                EFFECT_ROW_H
            };
            assert!((rect.height() - want).abs() < 0.01, "{id:?} {tag}");
        }
        let g = app.doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = app
            .doc
            .add_layer(Some(g), "inner", LayerKind::Pixel)
            .unwrap();
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        assert!(rows(&ctx).iter().any(|(id, _, _)| *id == inner));
        // A click on the group's fold arrow (at the left of its row) folds it.
        let row = row_of(&ctx, g);
        let arrow = egui::pos2(row.left() + 4.0 + 6.0, row.center().y);
        gesture(&ctx, &mut app, arrow, &[], &mut t);
        assert!(app.fx_collapsed.contains(&g));
        assert!(!rows(&ctx).iter().any(|(id, _, _)| *id == inner));
        gesture(&ctx, &mut app, arrow, &[], &mut t);
        assert!(rows(&ctx).iter().any(|(id, _, _)| *id == inner));
    }

    /// The toolbar stays one row in a panel 270 pt wide: delete sits beside the mask button.
    #[test]
    fn the_layer_toolbar_is_one_row_at_the_usual_panel_width() {
        let (mut app, _) = app();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut tops = std::collections::HashMap::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                // Icons have no size in a test (no image loaders): 16 pt of padding on each side
                // stands in for the program's 8 pt round a 16 pt icon, 32 pt in all.
                ui.spacing_mut().button_padding = egui::vec2(16.0, 3.0);
                ui.allocate_ui(egui::vec2(270.0, 600.0), |ui| layers_body(ui, &mut app));
            });
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                for (_, node) in &update.nodes {
                    if let (Some(label), Some(b)) = (node.label(), node.bounds()) {
                        tops.insert(label.to_string(), b.y0);
                    }
                }
            }
        }
        let first = tops.get("New pixel layer (right-click for more)");
        let last = tops.get("Delete layer (Del)");
        assert!(first.is_some() && first == last, "{first:?} {last:?}");
        // The toolbar is a strip at the bottom of the panel, under the look row and the list.
        let top = *first.unwrap();
        assert!(top > 520.0, "the toolbar sits at the bottom ({top})");
        let opacity = tops.get("Opacity").copied().expect("the opacity slider");
        assert!(opacity < 100.0, "the look row stays on top ({opacity})");
        let lowest = rows(&ctx).iter().map(|r| r.2.bottom()).fold(0.0, f32::max);
        assert!(
            f64::from(lowest) <= top,
            "rows {lowest} above the toolbar {top}"
        );
    }

    /// The opacity number reads the same in every panel width and for every kind of layer:
    /// whole per cent ("100 %"), with a decimal only when the layer has one ("37.5 %"). It used
    /// to take its decimals from the track's width, so a filter layer (no blend mode beside it,
    /// a longer track) or a wider card showed "100.0 %".
    #[test]
    fn the_opacity_number_shows_whole_per_cent_at_any_width_and_for_any_layer() {
        let (mut app, [a, .., d]) = app();
        app.select_only(a);
        app.add_filter("gaussian_blur");
        let filter = app.selected.expect("the filter layer");
        assert_ne!(filter, a);
        let shown = |app: &mut Ui, width: f32| -> String {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut value = None;
            for _ in 0..3 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                    ui.allocate_ui(egui::vec2(width, 600.0), |ui| {
                        ui.set_max_width(width);
                        layers_body(ui, app)
                    });
                });
                out.textures_delta.clear();
                if let Some(update) = out.platform_output.accesskit_update {
                    value = update
                        .nodes
                        .iter()
                        .filter_map(|(_, n)| n.value().map(str::to_string))
                        .find(|v| v.ends_with(" %"));
                }
            }
            value.expect("the opacity number")
        };
        for width in [180.0, 270.0, 330.0, 480.0] {
            for id in [d, filter] {
                app.select_only(id);
                app.doc.layer_mut(id).unwrap().opacity = 1.0;
                assert_eq!(shown(&mut app, width), "100 %", "{width} {id:?}");
                app.doc.layer_mut(id).unwrap().opacity = 0.375;
                assert_eq!(shown(&mut app, width), "37.5 %", "{width} {id:?}");
            }
        }
    }

    /// Typing "50" into the opacity number and pressing Enter is ONE undo step that goes back
    /// to 100 % (it used to apply and record "5" first); a drag of the number stays one step.
    #[test]
    fn a_typed_opacity_is_one_undo_step_and_a_drag_of_the_number_too() {
        use crate::colourfield_tests::{Rig, key};
        let (mut app, [.., d]) = app();
        let mut rig = Rig::new();
        fn draw(app: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
            move |u: &mut egui::Ui| {
                egui::CentralPanel::default().show(u, |u| layers_body(u, app));
            }
        }
        rig.frame(vec![], &mut draw(&mut app));
        rig.frame(vec![], &mut draw(&mut app));
        let track = rig.find("Opacity");
        let field = egui::pos2(
            track.right() + 8.0 + crate::slider::FIELD_WIDTH / 2.0,
            track.center().y,
        );
        rig.click(field, &mut draw(&mut app));
        for text in ["5", "0"] {
            rig.frame(vec![egui::Event::Text(text.into())], &mut draw(&mut app));
            assert!(
                (app.doc.layer(d).unwrap().opacity - 1.0).abs() < 1e-6,
                "nothing is applied while the field has the keyboard"
            );
            assert_eq!(app.history.labels().count(), 0, "no step while typing");
        }
        rig.frame(
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            &mut draw(&mut app),
        );
        rig.frame(vec![], &mut draw(&mut app));
        assert!((app.doc.layer(d).unwrap().opacity - 0.5).abs() < 1e-6);
        assert_eq!(
            app.history.labels().count(),
            1,
            "one step for the typed value"
        );
        app.undo();
        assert!(
            (app.doc.layer(d).unwrap().opacity - 1.0).abs() < 1e-6,
            "one Ctrl+Z goes back to 100 %"
        );

        // A drag of the number: live while dragging, one step when let go.
        app.history = History::new();
        let press = |p, pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        rig.frame(vec![egui::Event::PointerMoved(field)], &mut draw(&mut app));
        rig.frame(vec![press(field, true)], &mut draw(&mut app));
        let mut p = field;
        for _ in 0..4 {
            p.x -= 6.0;
            rig.frame(vec![egui::Event::PointerMoved(p)], &mut draw(&mut app));
        }
        assert_eq!(app.history.labels().count(), 0, "no step while dragging");
        rig.frame(vec![press(p, false)], &mut draw(&mut app));
        rig.frame(vec![], &mut draw(&mut app));
        assert!(
            app.doc.layer(d).unwrap().opacity < 0.99,
            "the drag changed it"
        );
        assert_eq!(app.history.labels().count(), 1, "one step for the drag");
    }

    fn start() -> (egui::Context, Ui, [LayerId; 4], f64) {
        let (mut app, ids) = app();
        let ctx = egui::Context::default();
        let mut t = 0.0;
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![], t);
            t += 0.05;
        }
        (ctx, app, ids, t)
    }

    #[test]
    fn a_click_anywhere_on_a_row_selects_it_slow_jittery_or_quick() {
        let (ctx, mut app, [a, b, c, _], mut t) = start();
        // At the right part of the row, away from the name.
        let r = row_of(&ctx, b);
        let p = egui::pos2(r.right() - 60.0, r.center().y);
        gesture(&ctx, &mut app, p, &[], &mut t);
        assert_eq!(
            app.selected,
            Some(b),
            "a quick click on the empty part of the row"
        );
        // Held for more than a second (too long for an egui click).
        let r = row_of(&ctx, c);
        let p = r.center();
        let press = vec![egui::Event::PointerMoved(p), button(p, true)];
        frame(&ctx, &mut app, press, t);
        t += 1.5;
        frame(&ctx, &mut app, vec![], t);
        frame(&ctx, &mut app, vec![button(p, false)], t + 0.05);
        t += 0.1;
        assert_eq!(app.selected, Some(c), "a slow click");
        // A pen that wobbles 3 points, or even slides 8 points along its own row.
        let r = row_of(&ctx, a);
        let p = egui::pos2(r.center().x - 30.0, r.center().y);
        let wobble = [p + egui::vec2(2.0, 1.0), p + egui::vec2(3.0, 0.0)];
        gesture(&ctx, &mut app, p, &wobble, &mut t);
        assert_eq!(app.selected, Some(a), "a jittery click");
        let r = row_of(&ctx, b);
        let p = egui::pos2(r.center().x - 30.0, r.center().y - 2.0);
        gesture(&ctx, &mut app, p, &[p + egui::vec2(8.0, 3.0)], &mut t);
        assert_eq!(app.selected, Some(b), "a click that slid along its own row");
        assert_eq!(app.history.labels().count(), 0, "nothing moved");
    }

    #[test]
    fn a_drag_moves_the_layer_at_the_first_try_as_one_step() {
        let (ctx, mut app, [a, b, c, d], mut t) = start();
        // `d` (top) dragged down onto the lower half of `b`: below `b`.
        let from = row_of(&ctx, d).center();
        let to_row = row_of(&ctx, b);
        let to = egui::pos2(to_row.center().x, to_row.top() + to_row.height() * 0.8);
        let mid = egui::pos2(from.x, (from.y + to.y) / 2.0);
        let path = [from + egui::vec2(0.0, 5.0), mid, to];
        gesture(&ctx, &mut app, from, &path, &mut t);
        let roots = app.doc.roots().to_vec();
        let at = |id| roots.iter().position(|&r| r == id).unwrap();
        assert_eq!(at(d) + 1, at(b), "d is right below b now");
        assert!(at(c) > at(b));
        assert_eq!(app.history.labels().count(), 1);
        assert_eq!(app.selected, Some(d));
        // `a` with its blur dragged to the top: the blur goes along, still `a`'s own.
        let wrap = app
            .doc
            .layer(a)
            .unwrap()
            .parent
            .expect("a sits in its effect group");
        let from = row_of(&ctx, a).center();
        let top = rows(&ctx)[0].2;
        let to = egui::pos2(top.center().x, top.top() + 3.0);
        let path = [from - egui::vec2(0.0, 6.0), to];
        gesture(&ctx, &mut app, from, &path, &mut t);
        assert_eq!(app.doc.roots().last(), Some(&wrap));
        assert_eq!(app.doc.layer(a).unwrap().parent, Some(wrap));
        assert_eq!(app.history.labels().count(), 2);
        assert_eq!(app.selected, Some(a));
    }

    #[test]
    fn the_eye_and_the_fold_arrow_keep_their_own_clicks() {
        let (ctx, mut app, [a, b, ..], mut t) = start();
        app.select_only(b);
        let wrap = app.doc.layer(a).unwrap().parent.unwrap();
        let r = row_of(&ctx, a);
        // The fold arrow sits at the left of the row (depth 0), the eye after it.
        let arrow = egui::pos2(r.left() + 4.0 + 6.0, r.center().y);
        let rows_before = rows(&ctx).len();
        gesture(&ctx, &mut app, arrow, &[], &mut t);
        assert!(app.fx_collapsed.contains(&a));
        assert_eq!(
            rows(&ctx).len(),
            rows_before - 1,
            "the blur row is folded away"
        );
        assert_eq!(app.selected, Some(b), "folding does not select");
        let eye = egui::pos2(r.left() + 4.0 + 14.0 + 9.0, r.center().y);
        gesture(&ctx, &mut app, eye, &[], &mut t);
        assert!(
            !app.doc.layer(wrap).unwrap().visible,
            "the eye hides a with its blur"
        );
        assert!(app.doc.layer(a).unwrap().visible);
        assert_eq!(app.selected, Some(b));
    }

    #[test]
    fn the_panel_sets_the_look_of_a_layer_with_effects_on_their_group() {
        let (_, app, [a, ..], _) = start();
        let wrap = app.doc.layer(a).unwrap().parent.unwrap();
        assert_eq!(crate::layertree::look_target(&app.doc, a), wrap);
    }

    /// One frame with AccessKit on: every named node and the middle of its bounds.
    fn frame_names(
        ctx: &egui::Context,
        app: &mut Ui,
        events: Vec<egui::Event>,
        time: f64,
    ) -> std::collections::HashMap<String, egui::Pos2> {
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 900.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            egui::CentralPanel::default().show(u, |u| layers_body(u, app));
        });
        out.textures_delta.clear();
        let mut names = std::collections::HashMap::new();
        if let Some(update) = out.platform_output.accesskit_update {
            for (_, node) in &update.nodes {
                if let (Some(label), Some(b)) = (node.label(), node.bounds()) {
                    names.insert(
                        label.to_string(),
                        egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32),
                    );
                }
            }
        }
        names
    }

    fn secondary(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The characters selected in the field that has the keyboard.
    fn focused_field(ctx: &egui::Context) -> Option<(usize, usize)> {
        let id = ctx.memory(|m| m.focused())?;
        let state = egui::TextEdit::load_state(ctx, id)?;
        let r = state.cursor.char_range()?;
        let (a, b) = (r.primary.index.0, r.secondary.index.0);
        Some((a.min(b), a.max(b)))
    }

    /// A double-click on a layer's name opens a field with the whole name selected and
    /// the keyboard in it; typing replaces the name, Enter keeps it as one undo step, and the
    /// field stays open over the following frames until then.
    #[test]
    fn a_double_click_on_the_name_renames_the_layer_in_one_step() {
        let (ctx, mut app, [_, b, ..], mut t) = start();
        let r = row_of(&ctx, b);
        let p = egui::pos2(r.left() + 70.0, r.center().y);
        gesture(&ctx, &mut app, p, &[], &mut t);
        gesture(&ctx, &mut app, p, &[], &mut t);
        assert_eq!(
            app.renaming.as_ref().map(|r| r.0),
            Some(b),
            "double-click opens it"
        );
        for _ in 0..3 {
            t += 0.05;
            frame(&ctx, &mut app, vec![], t);
        }
        assert!(app.renaming.is_some(), "the field stays open");
        assert_eq!(
            focused_field(&ctx),
            Some((0, 1)),
            "the whole name is selected"
        );
        t += 0.05;
        frame(&ctx, &mut app, vec![egui::Event::Text("Sky".into())], t);
        t += 0.05;
        frame(&ctx, &mut app, vec![key(egui::Key::Enter)], t);
        assert!(app.renaming.is_none());
        assert_eq!(app.doc.layer(b).unwrap().name, "Sky");
        assert_eq!(app.history.labels().count(), 1, "one undo step");
        app.undo();
        assert_eq!(app.doc.layer(b).unwrap().name, "b");
    }

    /// A double-click on a filter row that is not selected renames it: the first click selects
    /// it, but its settings do not open above the list until the double-click time has passed,
    /// so the rows stay put and the second click lands on the same row. After that the
    /// settings show as usual.
    #[test]
    fn a_double_click_on_an_unselected_filter_row_renames_it() {
        let (ctx, mut app, [a, ..], mut t) = start();
        let (blur, row) = rows(&ctx)
            .into_iter()
            .find(|(_, tag, _)| *tag == "effect")
            .map(|(id, _, r)| (id, r))
            .expect("the blur row under a");
        assert_ne!(blur, a);
        assert_ne!(app.selected, Some(blur));
        let p = egui::pos2(row.left() + 90.0, row.center().y);
        gesture(&ctx, &mut app, p, &[], &mut t);
        assert_eq!(app.selected, Some(blur), "the first click selects it");
        assert!(
            (row_of_any(&ctx, blur).top() - row.top()).abs() < 0.5,
            "the row did not move between the clicks"
        );
        gesture(&ctx, &mut app, p, &[], &mut t);
        assert_eq!(
            app.renaming.as_ref().map(|r| r.0),
            Some(blur),
            "the double-click opens the name field on the filter row"
        );
        t += 0.05;
        frame(&ctx, &mut app, vec![key(egui::Key::Escape)], t);
        // Once the double-click time is over, the settings open above the list.
        t += 1.0;
        frame(&ctx, &mut app, vec![], t);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let settings: Option<egui::Rect> = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_settings")))
            .flatten();
        assert!(
            settings.is_some(),
            "the blur's settings show after the hold"
        );
    }

    fn row_of_any(ctx: &egui::Context, id: LayerId) -> egui::Rect {
        rows(ctx)
            .into_iter()
            .find(|(i, _, _)| *i == id)
            .expect("a row for the layer")
            .2
    }

    /// The rename field's text sits in the middle of its row, like the painted name.
    #[test]
    fn the_rename_field_text_is_centred_in_the_row() {
        let (ctx, mut app, [_, b, ..], mut t) = start();
        app.renaming = Some((b, "Renamed".to_string()));
        let mut centre = None;
        for _ in 0..3 {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 900.0),
                )),
                time: Some(t),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |u| {
                egui::CentralPanel::default().show(u, |u| layers_body(u, &mut app));
            });
            out.textures_delta.clear();
            centre = out.shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Text(s) if s.galley.text() == "Renamed" => {
                    Some(s.pos.y + s.galley.rect.center().y)
                }
                _ => None,
            });
        }
        let centre = centre.expect("the field's text");
        let row = row_of(&ctx, b);
        assert!(
            (centre - row.center().y).abs() <= 1.5,
            "text centre {centre} vs row centre {}",
            row.center().y
        );
    }

    /// Esc gives the old name back; F2 (through its action) opens the field for the selected
    /// layer.
    #[test]
    fn esc_cancels_a_rename_and_f2_starts_one() {
        let (ctx, mut app, [_, _, c, _], mut t) = start();
        app.select_only(c);
        app.run_action(crate::keymap::Action::RenameLayer);
        assert_eq!(app.renaming.as_ref().map(|r| r.0), Some(c));
        for _ in 0..2 {
            t += 0.05;
            frame(&ctx, &mut app, vec![], t);
        }
        assert_eq!(focused_field(&ctx), Some((0, 1)));
        t += 0.05;
        frame(&ctx, &mut app, vec![egui::Event::Text("zzz".into())], t);
        t += 0.05;
        frame(&ctx, &mut app, vec![key(egui::Key::Escape)], t);
        assert!(app.renaming.is_none());
        assert_eq!(app.doc.layer(c).unwrap().name, "c");
        assert_eq!(app.history.labels().count(), 0);
        assert_eq!(
            crate::keymap::Action::RenameLayer.default_shortcut(),
            Some(crate::keymap::Shortcut::key(egui::Key::F2))
        );
    }

    fn right_click(ctx: &egui::Context, app: &mut Ui, p: egui::Pos2, t: &mut f64) {
        *t += 0.05;
        let press = vec![egui::Event::PointerMoved(p), secondary(p, true)];
        frame(ctx, app, press, *t);
        *t += 0.05;
        frame(ctx, app, vec![secondary(p, false)], *t);
    }

    /// 4.8: a right click on a row that is not selected selects it and opens the layer menu;
    /// its items have names, Rename opens the field and Delete removes the selected layers.
    #[test]
    fn a_right_click_selects_the_row_and_opens_the_layer_menu() {
        let (ctx, mut app, [_, b, c, d], mut t) = start();
        assert_eq!(app.selected, Some(d));
        let r = row_of(&ctx, b);
        right_click(
            &ctx,
            &mut app,
            egui::pos2(r.right() - 60.0, r.center().y),
            &mut t,
        );
        assert_eq!(app.selected, Some(b), "the right click selected the row");
        t += 0.05;
        let names = frame_names(&ctx, &mut app, vec![], t);
        for want in [
            "Rename Layer…",
            "Duplicate Layer",
            "Delete Layer",
            "Group Selection",
            "Ungroup",
            "Arrange",
            "Hide Layer",
            "Lock Layer",
            "Create Clipping Mask",
            "Merge Down",
            "Merge Selected",
            "Rasterise",
        ] {
            assert!(
                names
                    .keys()
                    .any(|k| k == want || k.starts_with(&format!("{want} "))),
                "{want} in {:?}",
                names.keys()
            );
        }
        gesture(&ctx, &mut app, names["Rename Layer… F2"], &[], &mut t);
        assert_eq!(app.renaming.as_ref().map(|r| r.0), Some(b));
        t += 0.05;
        frame(&ctx, &mut app, vec![key(egui::Key::Escape)], t);
        assert!(app.renaming.is_none());
        // A right click on a row of a multi-selection keeps the selection.
        app.select_only(c);
        app.toggle_selected(d);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let r = row_of(&ctx, c);
        right_click(
            &ctx,
            &mut app,
            egui::pos2(r.right() - 60.0, r.center().y),
            &mut t,
        );
        assert!(
            app.is_selected(c) && app.is_selected(d),
            "the selection stays"
        );
        t += 0.05;
        let names = frame_names(&ctx, &mut app, vec![], t);
        gesture(&ctx, &mut app, names["Delete Layer Delete"], &[], &mut t);
        assert!(
            app.doc.layer(c).is_none() && app.doc.layer(d).is_none(),
            "both deleted"
        );
        assert_eq!(app.history.labels().count(), 1, "one undo step");
    }

    /// The children of the top level, bottom first.
    fn roots(app: &Ui) -> Vec<LayerId> {
        app.doc.roots().to_vec()
    }

    /// Dragging one row of a larger selection into a group moves every selected layer
    /// there, in their order, as one undo step; undo puts them all back.
    #[test]
    fn dragging_a_row_of_a_selection_into_a_group_moves_the_whole_selection() {
        let (ctx, mut app, [a, b, c, d], mut t) = start();
        let wrap = app
            .doc
            .layer(a)
            .and_then(|l| l.parent)
            .expect("a's blur group");
        let g = app.doc.add_layer(None, "g", LayerKind::Group).unwrap();
        app.history = History::new();
        app.select_layers(&[b, d], false);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let before = roots(&app);
        assert_eq!(before, vec![wrap, b, c, d, g]);
        let from = row_of(&ctx, b).center();
        let into = row_of(&ctx, g);
        let to = egui::pos2(into.center().x, into.top() + into.height() * 0.7);
        gesture(
            &ctx,
            &mut app,
            from,
            &[from + egui::vec2(0.0, -8.0), to],
            &mut t,
        );
        assert_eq!(
            app.doc.layer(g).map(|l| l.children.clone()),
            Some(vec![b, d]),
            "both selected layers went into the group, b still under d"
        );
        assert_eq!(roots(&app), vec![wrap, c, g], "c stayed where it was");
        assert_eq!(app.history.labels().count(), 1, "one undo step");
        assert!(
            app.is_selected(b) && app.is_selected(d),
            "the selection stays"
        );
        assert_eq!(app.selected, Some(b), "the dragged row is the active layer");
        app.undo();
        assert_eq!(roots(&app), before, "one undo puts every layer back");
    }

    /// A selection dragged up or down the list lands together, in its order, wherever the row
    /// is dropped (here below everything); a layer with its own effects moves with them.
    #[test]
    fn a_selection_dragged_down_the_list_lands_together_in_its_order() {
        let (ctx, mut app, [a, b, c, d], mut t) = start();
        let wrap = app
            .doc
            .layer(a)
            .and_then(|l| l.parent)
            .expect("a's blur group");
        app.select_layers(&[b, d], false);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let from = row_of(&ctx, d).center();
        let last = rows(&ctx).iter().map(|r| r.2.bottom()).fold(0.0, f32::max);
        let to = egui::pos2(from.x, last + 6.0);
        gesture(
            &ctx,
            &mut app,
            from,
            &[from + egui::vec2(0.0, 8.0), to],
            &mut t,
        );
        assert_eq!(roots(&app), vec![b, d, wrap, c], "b and d at the bottom");
        assert_eq!(app.history.labels().count(), 1);

        // Up again, above c: a with its blur and b move together over it.
        app.undo();
        app.history = History::new();
        app.select_layers(&[a, b], false);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let from = row_of(&ctx, b).center();
        let above_d = row_of(&ctx, d);
        let to = egui::pos2(from.x, above_d.top() + 3.0);
        gesture(
            &ctx,
            &mut app,
            from,
            &[from + egui::vec2(0.0, -8.0), to],
            &mut t,
        );
        assert_eq!(
            roots(&app),
            vec![c, d, wrap, b],
            "the blur group came along"
        );
        assert_eq!(
            app.doc.layer(a).and_then(|l| l.parent),
            Some(wrap),
            "a stays with its blur"
        );
        assert_eq!(app.history.labels().count(), 1, "one undo step");
    }

    /// A row that is not part of the selection still drags alone (and selects only itself).
    #[test]
    fn a_row_outside_the_selection_drags_alone() {
        let (ctx, mut app, [a, b, c, d], mut t) = start();
        let wrap = app
            .doc
            .layer(a)
            .and_then(|l| l.parent)
            .expect("a's blur group");
        app.select_layers(&[c, d], false);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let from = row_of(&ctx, b).center();
        let top = row_of(&ctx, d);
        let to = egui::pos2(from.x, top.top() + 3.0);
        gesture(
            &ctx,
            &mut app,
            from,
            &[from + egui::vec2(0.0, -8.0), to],
            &mut t,
        );
        assert_eq!(roots(&app), vec![wrap, c, d, b]);
        assert_eq!(app.selection(), vec![b]);
    }

    /// A click on the empty part of the list, below the rows, deselects the layers.
    #[test]
    fn a_click_below_the_rows_deselects_the_layers() {
        let (ctx, mut app, [_, b, c, _], mut t) = start();
        app.select_layers(&[b, c], false);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        let last = rows(&ctx).iter().map(|r| r.2.bottom()).fold(0.0, f32::max);
        let p = egui::pos2(100.0, last + 40.0);
        gesture(&ctx, &mut app, p, &[], &mut t);
        assert!(app.selection().is_empty(), "nothing is selected any more");
    }

    /// A list of `n` pixel layers named L0 (bottom) to L(n-1) (top), the top one selected, after
    /// a few frames.
    fn long_list(n: usize) -> (egui::Context, Ui, Vec<LayerId>, f64) {
        let mut app = Ui::new();
        app.doc = Document::new(64, 64, 72.0);
        app.history = History::new();
        let ids: Vec<LayerId> = (0..n)
            .map(|i| {
                app.doc
                    .add_layer(None, format!("L{i}"), LayerKind::Pixel)
                    .unwrap()
            })
            .collect();
        app.select_only(ids[n - 1]);
        let ctx = egui::Context::default();
        let mut t = 0.0;
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![], t);
            t += 0.05;
        }
        (ctx, app, ids, t)
    }

    fn drawn(ctx: &egui::Context) -> usize {
        ctx.data(|d| d.get_temp(egui::Id::new("test_layer_rows_drawn")))
            .expect("the list was drawn")
    }

    fn view(ctx: &egui::Context) -> egui::Rect {
        ctx.data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
            .expect("the list was drawn")
    }

    /// Of a long list only the rows in view are laid out, yet every row has its place: the
    /// rectangles follow each other without a gap, as when all were laid out. Screen readers
    /// hear the rows in view.
    #[test]
    fn a_long_list_lays_out_only_the_rows_in_view() {
        let (ctx, mut app, ids, mut t) = long_list(300);
        let all = rows(&ctx);
        assert_eq!(all.len(), 300, "every row has a place");
        for pair in all.windows(2) {
            assert!((pair[1].2.top() - pair[0].2.bottom()).abs() < 0.01);
            assert!((pair[1].2.height() - ROW_H).abs() < 0.01);
            assert!((pair[1].2.width() - pair[0].2.width()).abs() < 0.01);
        }
        let n = drawn(&ctx);
        assert!(n > 10 && n < 40, "{n} rows laid out");
        let full = 300.0 * ROW_H;
        assert!((all[299].2.bottom() - all[0].2.top() - full).abs() < 0.5);
        ctx.enable_accesskit();
        let mut labels = Vec::new();
        t += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 900.0),
            )),
            time: Some(t),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            egui::CentralPanel::default().show(u, |u| layers_body(u, &mut app));
        });
        out.textures_delta.clear();
        for (_, node) in &out
            .platform_output
            .accesskit_update
            .expect("an update")
            .nodes
        {
            if let Some(label) = node.label() {
                labels.push(label.to_string());
            }
        }
        assert!(labels.iter().any(|l| l == "L299"), "the top row is named");
        assert!(labels.iter().any(|l| l == "L285"), "a row in view is named");
        assert!(
            !labels.iter().any(|l| l == "L0"),
            "a row far out of view is not built"
        );
        assert!(app.doc.layer(ids[0]).is_some());
    }

    /// A layer selected far down the list (on the canvas, say) scrolls into view by the least
    /// amount, is laid out there and takes clicks like any row.
    #[test]
    fn a_layer_far_down_the_list_scrolls_into_view_and_takes_a_click() {
        let (ctx, mut app, ids, mut t) = long_list(300);
        app.select_only(ids[3]);
        for _ in 0..12 {
            t += 0.05;
            frame(&ctx, &mut app, vec![], t);
        }
        let shown = view(&ctx);
        let row = row_of(&ctx, ids[3]);
        assert!(shown.expand(0.5).contains_rect(row), "{row:?} in {shown:?}");
        assert!(
            (row.bottom() - shown.bottom()).abs() < 8.0,
            "the least scroll: the row near the bottom of the view ({row:?}, {shown:?})"
        );
        assert!(drawn(&ctx) < 40);
        let above = row_of(&ctx, ids[4]).center();
        gesture(
            &ctx,
            &mut app,
            above,
            &[above + egui::vec2(2.0, 1.0)],
            &mut t,
        );
        assert_eq!(app.selection(), vec![ids[4]], "a click selects the row");
        assert_eq!(
            row_of(&ctx, ids[4]).center(),
            above,
            "the list did not move"
        );
    }

    /// A row dragged to the bottom edge of the view scrolls the list until it is far out of
    /// view; it keeps its press all the while (it is laid out though not in view) and lands
    /// where it was let go, in one undo step.
    #[test]
    fn a_drag_held_at_the_edge_keeps_its_row_while_the_list_scrolls_away() {
        let (ctx, mut app, ids, mut t) = long_list(300);
        let top = ids[299];
        let from = row_of(&ctx, top).center();
        let edge = egui::pos2(from.x, view(&ctx).bottom() - 6.0);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(from), button(from, true)],
            t,
        );
        t += 0.05;
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(from + egui::vec2(0.0, 8.0))],
            t,
        );
        for _ in 0..200 {
            t += 0.05;
            frame(&ctx, &mut app, vec![egui::Event::PointerMoved(edge)], t);
        }
        assert!(
            app.layer_drag.is_some_and(|p| p.dragging),
            "the press lives on"
        );
        assert!(
            row_of(&ctx, top).bottom() < view(&ctx).top() - 300.0,
            "the dragged row scrolled far out of view"
        );
        t += 0.05;
        frame(&ctx, &mut app, vec![button(edge, false)], t);
        t += 0.05;
        frame(&ctx, &mut app, vec![], t);
        assert!(app.layer_drag.is_none());
        let roots = roots(&app);
        let at = roots.iter().position(|&id| id == top).expect("still there");
        assert!(
            at < 280 && at > 0,
            "the layer moved down the list (index {at})"
        );
        assert_eq!(app.history.labels().count(), 1, "one undo step");
        assert_eq!(app.selection(), vec![top]);
    }

    /// The settings of the selected filter, drawn under its row, keep their height when the
    /// list is scrolled away from them: nothing below them moves up.
    #[test]
    fn settings_out_of_view_keep_their_place() {
        let (ctx, mut app, ids, mut t) = long_list(300);
        app.add_filter("gaussian_blur");
        assert_ne!(app.selected, Some(ids[299]));
        for _ in 0..6 {
            t += 0.05;
            frame(&ctx, &mut app, vec![], t);
        }
        let extent = |ctx: &egui::Context| {
            let all = rows(ctx);
            all.last().unwrap().2.bottom() - all[0].2.top()
        };
        let settings = |ctx: &egui::Context| -> egui::Rect {
            ctx.data(|d| d.get_temp::<Option<egui::Rect>>(egui::Id::new("test_layer_settings")))
                .flatten()
                .expect("settings under the filter row")
        };
        let before = extent(&ctx);
        let tall = settings(&ctx).height();
        assert!(tall > ROW_H, "the settings are drawn ({tall})");
        let over = view(&ctx).center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -4000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(over), wheel],
            t,
        );
        for _ in 0..20 {
            t += 0.05;
            frame(&ctx, &mut app, vec![], t);
        }
        let away = settings(&ctx);
        assert!(
            away.bottom() < view(&ctx).top() - 1000.0,
            "the settings scrolled far out of view ({away:?})"
        );
        assert!(
            (away.height() - tall).abs() < 0.5,
            "{} vs {tall}",
            away.height()
        );
        assert!(
            (extent(&ctx) - before).abs() < 0.5,
            "{} vs {before}",
            extent(&ctx)
        );
        assert!(drawn(&ctx) < 40);
    }
}
