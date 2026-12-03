//! Channels: the colour channels of the picture (to look at one at a time), and extra channels
//! kept with the document: saved selections ("alpha channels") and spot channels. Channels can
//! be made from selections, from the colours of the picture or of a layer, and from each other
//! (Calculations), and loaded back as the selection.

use crate::theme::FieldExt as _;
use std::sync::Arc;

use nvp_core::{CalcOp, Channel, LayerId, SelectOp, SetChannels, Spot, TiledMask, calculate};

use crate::app::Ui;
use crate::theme::Named;

/// A colour of the picture turned into a grey channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PicChan {
    Red,
    Green,
    Blue,
    Luminosity,
    Transparency,
}

impl PicChan {
    pub const ALL: [PicChan; 5] = [
        PicChan::Red,
        PicChan::Green,
        PicChan::Blue,
        PicChan::Luminosity,
        PicChan::Transparency,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PicChan::Red => "Red",
            PicChan::Green => "Green",
            PicChan::Blue => "Blue",
            PicChan::Luminosity => "Luminosity",
            PicChan::Transparency => "Transparency",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            PicChan::Red => "red",
            PicChan::Green => "green",
            PicChan::Blue => "blue",
            PicChan::Luminosity => "luminosity",
            PicChan::Transparency => "transparency",
        }
    }

    pub fn from_code(c: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.code() == c)
    }

    /// The channel value (0..=255) of a linear, straight-alpha pixel.
    fn value(self, p: [f32; 4]) -> u8 {
        let enc = |v: f32| nvp_color::linear_to_srgb(v.clamp(0.0, 1.0));
        let v = match self {
            PicChan::Red => enc(p[0]),
            PicChan::Green => enc(p[1]),
            PicChan::Blue => enc(p[2]),
            PicChan::Luminosity => 0.2126 * enc(p[0]) + 0.7152 * enc(p[1]) + 0.0722 * enc(p[2]),
            PicChan::Transparency => p[3].clamp(0.0, 1.0),
        };
        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    }
}

/// Where a channel comes from in a calculation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Channel(u32),
    Selection,
    Picture(PicChan),
    Layer(LayerId, PicChan),
}

/// What happens with the result of a calculation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    NewChannel,
    Selection,
}

pub struct Calc {
    pub a: Source,
    pub invert_a: bool,
    pub b: Source,
    pub invert_b: bool,
    pub op: CalcOp,
    pub into: Dest,
}

impl Default for Calc {
    fn default() -> Self {
        Self {
            a: Source::Picture(PicChan::Luminosity),
            invert_a: false,
            b: Source::Selection,
            invert_b: false,
            op: CalcOp::Multiply,
            into: Dest::NewChannel,
        }
    }
}

#[derive(Default)]
pub struct State {
    pub selected: Option<u32>,
    pub name: String,
    pub calc_open: bool,
    pub calc: Calc,
    /// The channel shown over the canvas as a coloured overlay.
    pub shown: Option<u32>,
    pub overlay: crate::selectui::Overlay,
}

/// A mask of the canvas size from a value per pixel, built tile by tile.
fn mask_from(w: u32, h: u32, f: impl Fn(usize) -> u8) -> TiledMask {
    use nvp_core::pixels::TILE_SIZE;
    let mut m = TiledMask::new(w, h);
    for ty in 0..h.div_ceil(TILE_SIZE) {
        for tx in 0..w.div_ceil(TILE_SIZE) {
            let mut tile = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize];
            let mut any = false;
            for y in 0..TILE_SIZE.min(h - ty * TILE_SIZE) {
                for x in 0..TILE_SIZE.min(w - tx * TILE_SIZE) {
                    let (px, py) = (tx * TILE_SIZE + x, ty * TILE_SIZE + y);
                    let v = f((py * w + px) as usize);
                    tile[(y * TILE_SIZE + x) as usize] = v;
                    any |= v != 0;
                }
            }
            if any {
                m.set_tile_data((tx, ty), Some(tile.into_boxed_slice()));
            }
        }
    }
    m
}

impl Ui {
    /// Shows channel `id` over the canvas (`None`: none). Only a channel that exists counts.
    pub fn show_channel(&mut self, id: Option<u32>) {
        self.channels_ui.shown = id.filter(|i| self.doc.channels().iter().any(|c| c.id == *i));
    }

    /// The channel `kind` of the whole picture (or of one layer) as a mask.
    pub fn picture_channel(&self, kind: PicChan, layer: Option<LayerId>) -> TiledMask {
        let (w, h) = self.doc.canvas_size();
        let pixels = match layer {
            Some(id) => nvp_raster::composite_layers(&self.doc, &[id]),
            None => nvp_raster::composite_document(&self.doc),
        };
        mask_from(w, h, |i| pixels.get(i).map_or(0, |p| kind.value(*p)))
    }

    /// The mask a source stands for, the size of the canvas.
    pub fn channel_source(&self, s: Source) -> Result<TiledMask, String> {
        let (w, h) = self.doc.canvas_size();
        let mut m = match s {
            Source::Channel(id) => (*self
                .doc
                .channel(id)
                .ok_or_else(|| format!("There is no channel {id}"))?
                .mask)
                .clone(),
            Source::Selection => self
                .doc
                .selection()
                .cloned()
                .unwrap_or_else(|| TiledMask::new(w, h)),
            Source::Picture(k) => self.picture_channel(k, None),
            Source::Layer(id, k) => {
                if self.doc.layer(id).is_none() {
                    return Err("That layer is gone".into());
                }
                self.picture_channel(k, Some(id))
            }
        };
        if m.width() != w || m.height() != h {
            m.resize(w, h);
        }
        Ok(m)
    }

    fn add_channel_mask(&mut self, name: &str, mask: TiledMask, spot: Option<Spot>) -> Option<u32> {
        if self.doc.channels().len() >= nvp_core::MAX_CHANNELS {
            self.message = Some(format!(
                "A document keeps at most {} channels",
                nvp_core::MAX_CHANNELS
            ));
            return None;
        }
        let id = self.doc.next_channel_id();
        let mut list = self.doc.channels().to_vec();
        list.push(Channel {
            id,
            name: if name.trim().is_empty() {
                format!("Channel {id}")
            } else {
                name.to_string()
            },
            spot,
            mask: Arc::new(mask),
        });
        self.exec(SetChannels::new("Add channel", list));
        self.channels_ui.selected = Some(id);
        Some(id)
    }

    /// Keeps the selection as a channel.
    pub fn selection_to_channel(&mut self, name: &str) -> Option<u32> {
        if !self.has_document {
            return None;
        }
        let Some(sel) = self.doc.selection().cloned() else {
            self.message = Some("Make a selection first".into());
            return None;
        };
        self.add_channel_mask(name, sel, None)
    }

    /// A new channel from a colour of the picture (or one layer).
    pub fn picture_to_channel(
        &mut self,
        kind: PicChan,
        layer: Option<LayerId>,
        name: &str,
    ) -> Option<u32> {
        if !self.has_document {
            return None;
        }
        self.settle();
        let m = self.picture_channel(kind, layer);
        let name = if name.trim().is_empty() {
            kind.label().to_string()
        } else {
            name.to_string()
        };
        self.add_channel_mask(&name, m, None)
    }

    /// Adds an empty spot channel.
    pub fn add_spot_channel(&mut self, name: &str, color: [u8; 3], solidity: u8) -> Option<u32> {
        if !self.has_document {
            return None;
        }
        let (w, h) = self.doc.canvas_size();
        self.add_channel_mask(name, TiledMask::new(w, h), Some(Spot { color, solidity }))
    }

    /// Makes channel `id` the selection (combined with the old one by `op`).
    pub fn channel_to_selection(&mut self, id: u32, op: SelectOp) {
        let mask = match self.channel_source(Source::Channel(id)) {
            Ok(m) => m,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        self.set_selection_combined(mask, op);
    }

    /// Replaces the selection with `mask`, or combines it with the one there.
    fn set_selection_combined(&mut self, mask: TiledMask, op: SelectOp) {
        let (w, h) = self.doc.canvas_size();
        let mut base = self
            .doc
            .selection()
            .cloned()
            .unwrap_or_else(|| TiledMask::new(w, h));
        base.combine(&mask, op);
        let new = (!base.is_empty()).then_some(base);
        self.exec(nvp_core::SetSelection::new("Load channel", new));
    }

    /// Changes one channel's mask, name or spot as one undo step.
    fn edit_channel(&mut self, id: u32, label: &'static str, f: impl FnOnce(&mut Channel)) {
        let mut list = self.doc.channels().to_vec();
        if let Some(c) = list.iter_mut().find(|c| c.id == id) {
            f(c);
            self.exec(SetChannels::new(label, list));
        }
    }

    pub fn delete_channel(&mut self, id: u32) {
        let mut list = self.doc.channels().to_vec();
        list.retain(|c| c.id != id);
        if list.len() != self.doc.channels().len() {
            self.exec(SetChannels::new("Delete channel", list));
            if self.channels_ui.selected == Some(id) {
                self.channels_ui.selected = None;
            }
        }
    }

    pub fn rename_channel(&mut self, id: u32, name: &str) {
        if self.doc.channel(id).is_some_and(|c| c.name != name.trim()) {
            self.edit_channel(id, "Rename channel", |c| {
                c.name = nvp_core::channels::clean_name(name)
            });
        }
    }

    pub fn invert_channel(&mut self, id: u32) {
        let Ok(mut m) = self.channel_source(Source::Channel(id)) else {
            return;
        };
        // `invert` fills tiles that are missing too.
        m.invert();
        self.edit_channel(id, "Invert channel", |c| c.mask = Arc::new(m));
    }

    /// Sets (or, with `None`, takes away) the ink of a channel.
    pub fn set_channel_spot(&mut self, id: u32, spot: Option<Spot>) {
        if self.doc.channel(id).is_some_and(|c| c.spot != spot) {
            self.edit_channel(id, "Channel ink", |c| c.spot = spot);
        }
    }

    /// Combines two sources. The result becomes a new channel or the selection.
    pub fn run_calculation(&mut self, c: &Calc, name: &str) -> Result<(), String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        self.settle();
        let a = self.channel_source(c.a)?;
        let b = self.channel_source(c.b)?;
        let r = calculate(&a, c.invert_a, &b, c.invert_b, c.op);
        match c.into {
            Dest::NewChannel => {
                let name = if name.trim().is_empty() {
                    c.op.label().to_string()
                } else {
                    name.to_string()
                };
                self.add_channel_mask(&name, r, None)
                    .map(|_| ())
                    .ok_or_else(|| self.message.clone().unwrap_or_default())
            }
            Dest::Selection => {
                self.set_selection_combined(r, SelectOp::Replace);
                Ok(())
            }
        }
    }
}

fn source_label(app: &Ui, s: Source) -> String {
    match s {
        Source::Channel(id) => app
            .doc
            .channel(id)
            .map_or("(gone)".to_string(), |c| c.name.clone()),
        Source::Selection => "Selection".into(),
        Source::Picture(k) => format!("Picture: {}", k.label()),
        Source::Layer(id, k) => format!(
            "Layer \"{}\": {}",
            app.doc.layer(id).map_or("?", |l| l.name.as_str()),
            k.label()
        ),
    }
}

fn source_combo(ui: &mut egui::Ui, app: &Ui, id: &str, value: &mut Source) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(source_label(app, *value))
        .width(200.0)
        .show_ui(ui, |ui| {
            for k in PicChan::ALL {
                ui.selectable_value(value, Source::Picture(k), format!("Picture: {}", k.label()));
            }
            if let Some(l) = app.selected {
                for k in PicChan::ALL {
                    ui.selectable_value(
                        value,
                        Source::Layer(l, k),
                        format!("Selected layer: {}", k.label()),
                    );
                }
            }
            ui.selectable_value(value, Source::Selection, "Selection");
            for c in app.doc.channels() {
                ui.selectable_value(value, Source::Channel(c.id), format!("Channel: {}", c.name));
            }
        });
}

/// The Channels panel.
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    if !app.has_document {
        ui.add_space(8.0);
        ui.weak("No document");
        return;
    }
    // Wrapped: seven views do not fit one row of a narrow dock, and a row wider than the dock
    // pushed the buttons below past its edge.
    ui.horizontal_wrapped(|ui| {
        let all = app.channel_view.is_none();
        if ui.selectable_label(all, "RGB").clicked() {
            app.channel_view = None;
        }
        for (i, n) in ["Red", "Green", "Blue", "Lab L", "Lab a", "Lab b"]
            .into_iter()
            .enumerate()
        {
            if ui
                .selectable_label(app.channel_view == Some(i as u8), n)
                .on_hover_text("Look at this colour channel as grey (the picture is not changed)")
                .clicked()
            {
                app.channel_view = Some(i as u8);
            }
        }
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("From selection")
            .on_hover_text("Keep the selection as a channel")
            .clicked()
        {
            let name = std::mem::take(&mut app.channels_ui.name);
            app.selection_to_channel(&name);
        }
        if ui
            .button("From picture")
            .on_hover_text("A channel from the luminosity of the picture")
            .clicked()
        {
            let name = std::mem::take(&mut app.channels_ui.name);
            app.picture_to_channel(PicChan::Luminosity, None, &name);
        }
        if ui
            .button("Spot channel")
            .on_hover_text("An empty channel with an ink colour")
            .clicked()
        {
            let name = std::mem::take(&mut app.channels_ui.name);
            app.add_spot_channel(&name, [212, 175, 55], 100);
        }
        if ui.button("Calculations...").clicked() {
            app.channels_ui.calc_open = true;
        }
    });
    ui.add_field(
        egui::TextEdit::singleline(&mut app.channels_ui.name)
            .hint_text("name for the next channel")
            .desired_width(f32::INFINITY),
    )
    .named("Name for the next channel");
    ui.separator();
    if app.doc.channels().is_empty() {
        ui.weak("No extra channels yet.");
    }
    let mut action: Option<(u32, &'static str, SelectOp)> = None;
    let mut rename: Option<(u32, String)> = None;
    let mut spot: Option<(u32, Option<Spot>)> = None;
    let list: Vec<(u32, String, Option<Spot>)> = app
        .doc
        .channels()
        .iter()
        .map(|c| (c.id, c.name.clone(), c.spot))
        .collect();
    for (id, name, sp) in list {
        let selected = app.channels_ui.selected == Some(id);
        ui.horizontal(|ui| {
            if let Some(s) = sp {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    r,
                    2.0,
                    egui::Color32::from_rgb(s.color[0], s.color[1], s.color[2]),
                );
            }
            if ui.selectable_label(selected, &name).clicked() {
                app.channels_ui.selected = Some(id);
            }
            let mut show = app.channels_ui.shown == Some(id);
            if ui
                .checkbox(&mut show, "Show")
                .on_hover_text("Lay this channel over the canvas as a coloured film")
                .named(&format!("Show channel {name}"))
                .changed()
            {
                app.show_channel(show.then_some(id));
            }
        });
        if selected {
            ui.horizontal_wrapped(|ui| {
                ui.menu_button("Load as selection", |ui| {
                    for (label, op) in [
                        ("Replace", SelectOp::Replace),
                        ("Add to selection", SelectOp::Add),
                        ("Subtract from selection", SelectOp::Subtract),
                        ("Intersect with selection", SelectOp::Intersect),
                    ] {
                        if ui.button(label).clicked() {
                            action = Some((id, "load", op));
                            ui.close();
                        }
                    }
                });
                if ui.button("Invert").clicked() {
                    action = Some((id, "invert", SelectOp::Replace));
                }
                if ui.button("Delete").clicked() {
                    action = Some((id, "delete", SelectOp::Replace));
                }
            });
            let mut n = name.clone();
            if ui
                .add_field(egui::TextEdit::singleline(&mut n).desired_width(160.0))
                .named("Channel name")
                .lost_focus()
                && n != name
            {
                rename = Some((id, n));
            }
            let mut is_spot = sp.is_some();
            if ui.checkbox(&mut is_spot, "Spot channel").changed() {
                spot = Some((
                    id,
                    is_spot.then_some(Spot {
                        color: [212, 175, 55],
                        solidity: 100,
                    }),
                ));
            }
            if let Some(mut s) = sp {
                let mut changed = false;
                changed |= crate::colorui::colour_popup_rgb(ui, "Ink colour", &mut s.color).changed;
                let mut sol = i32::from(s.solidity);
                changed |= ui
                    .add(crate::slider::Slider::new(&mut sol, 0..=100).text("Solidity %"))
                    .named("Solidity")
                    .changed();
                s.solidity = sol as u8;
                if changed {
                    spot = Some((id, Some(s)));
                }
            }
        }
    }
    match action {
        Some((id, "load", op)) => app.channel_to_selection(id, op),
        Some((id, "invert", _)) => app.invert_channel(id),
        Some((id, "delete", _)) => app.delete_channel(id),
        _ => {}
    }
    if let Some((id, name)) = rename {
        app.rename_channel(id, &name);
    }
    if let Some((id, s)) = spot {
        app.set_channel_spot(id, s);
    }
}

/// The Calculations window.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.channels_ui.calc_open {
        return;
    }
    let mut open = true;
    let mut run = false;
    let mut calc = std::mem::take(&mut app.channels_ui.calc);
    let win_id = egui::Id::new("Channel Calculations");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Channel Calculations"))
        .default_width(380.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Channel Calculations", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                ui.label("First");
                source_combo(ui, app, "calc_a", &mut calc.a);
                ui.checkbox(&mut calc.invert_a, "Invert")
                    .named("Invert first");
            });
            ui.horizontal(|ui| {
                ui.label("Second");
                source_combo(ui, app, "calc_b", &mut calc.b);
                ui.checkbox(&mut calc.invert_b, "Invert")
                    .named("Invert second");
            });
            ui.horizontal(|ui| {
                ui.label("Blending");
                egui::ComboBox::from_id_salt("calc_op")
                    .selected_text(calc.op.label())
                    .show_ui(ui, |ui| {
                        for o in CalcOp::ALL {
                            ui.selectable_value(&mut calc.op, o, o.label());
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Result");
                ui.selectable_value(&mut calc.into, Dest::NewChannel, "New channel");
                ui.selectable_value(&mut calc.into, Dest::Selection, "Selection");
            });
            run = crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    ui.add(crate::dialogshell::primary_button("Calculate"))
                        .clicked()
                },
            )
            .1;
        });
    if run {
        let name = app.channels_ui.name.clone();
        match app.run_calculation(&calc, &name) {
            Ok(()) => app.channels_ui.name.clear(),
            Err(e) => app.message = Some(e),
        }
    }
    app.channels_ui.calc = calc;
    app.channels_ui.calc_open = open;
}
