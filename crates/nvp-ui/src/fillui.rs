//! Fill layers and the pattern library: Layer > New Fill Layer, the Fill Layer window (colour,
//! gradient stops, pattern settings) and the patterns that can be picked there.
//! Edits are live while a slider is dragged and become one undo step when it is let go.

use crate::theme::FieldExt as _;
use std::collections::HashMap;
use std::path::PathBuf;

use nvp_core::fill::{MAX_PATTERN_SIDE, MAX_STOPS, Stop, gradient_at};
use nvp_core::{
    AddFillLayer, FillData, GradientShape, LayerId, LayerKind, PatternImage, PatternSource, SetFill,
};

use crate::app::Ui;
use crate::theme::Named;

/// Most pictures the pattern folder may hold.
const MAX_USER_PATTERNS: usize = 200;

/// The pictures that can be used as patterns: the built-in ones and those in
/// `~/.config/norsevecpixel/patterns` (PNG files).
#[derive(Default)]
pub struct PatternLib {
    loaded: bool,
    pub items: Vec<PatternItem>,
    textures: HashMap<usize, egui::TextureHandle>,
    /// Another folder for the user's patterns (tests).
    pub dir_override: Option<PathBuf>,
}

pub struct PatternItem {
    pub image: PatternImage,
    /// The file of a user pattern (built-in ones have none).
    pub file: Option<PathBuf>,
}

fn pattern_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel").join("patterns"))
}

/// A small picture from a rule: `f(x, y)` gives sRGB straight RGBA.
fn make(name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> PatternImage {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            px.extend(f(x, y));
        }
    }
    PatternImage::new(name, w, h, px).expect("built-in pattern sizes are fine")
}

/// The patterns that come with the program (own work: simple rules, no pictures from
/// elsewhere).
pub fn builtin_patterns() -> Vec<PatternImage> {
    let cream = [238, 232, 218, 255];
    let ink = [52, 58, 78, 255];
    vec![
        make("Dots", 16, 16, |x, y| {
            let (dx, dy) = (x as f32 - 7.5, y as f32 - 7.5);
            if dx.hypot(dy) < 3.5 { ink } else { cream }
        }),
        make("Diagonal lines", 12, 12, |x, y| {
            if (x + y) % 12 < 2 { ink } else { cream }
        }),
        make("Checks", 16, 16, |x, y| {
            if (x / 8 + y / 8) % 2 == 0 { ink } else { cream }
        }),
        make("Bricks", 32, 16, |x, y| {
            let row = y / 8;
            let shift = if row % 2 == 0 { 0 } else { 16 };
            if y % 8 == 0 || (x + shift) % 32 == 0 {
                [150, 140, 128, 255]
            } else {
                [196, 98, 72, 255]
            }
        }),
        make("Weave", 16, 16, |x, y| {
            let over = (x / 4 + y / 4) % 2 == 0;
            let shade = if over {
                70 + (y % 4) * 14
            } else {
                70 + (x % 4) * 14
            };
            let v = (shade as u8).saturating_add(60);
            [v, v.saturating_sub(10), v.saturating_sub(30), 255]
        }),
        make("Grain", 32, 32, |x, y| {
            let h = nvp_core::filter::noise_hash(x, y, 3, 11) >> 24;
            let v = 200 + (h % 40) as u8;
            [v, v, v.saturating_sub(8), 255]
        }),
        make("Waves", 24, 12, |x, y| {
            let wave = 6.0 + 3.0 * ((x as f32) / 24.0 * std::f32::consts::TAU).sin();
            if (y as f32 - wave).abs() < 1.5 {
                ink
            } else {
                cream
            }
        }),
        make("Crosses", 16, 16, |x, y| {
            if (x % 16 == 8 && (5..=11).contains(&y)) || (y % 16 == 8 && (5..=11).contains(&x)) {
                ink
            } else {
                cream
            }
        }),
    ]
}

impl PatternLib {
    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.items = builtin_patterns()
            .into_iter()
            .map(|image| PatternItem { image, file: None })
            .collect();
        let Some(dir) = self.dir_override.clone().or_else(pattern_dir) else {
            return;
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
            })
            .collect();
        files.sort();
        for path in files.into_iter().take(MAX_USER_PATTERNS) {
            if let Some(image) = load_pattern_file(&path) {
                self.items.push(PatternItem {
                    image,
                    file: Some(path),
                });
            }
        }
    }

    /// Adds a picture to the library, saving it as a PNG file.
    pub fn add(&mut self, image: PatternImage) -> Result<(), String> {
        self.ensure_loaded();
        if self.items.iter().filter(|i| i.file.is_some()).count() >= MAX_USER_PATTERNS {
            return Err("The pattern folder is full".into());
        }
        let dir = self
            .dir_override
            .clone()
            .or_else(pattern_dir)
            .ok_or("There is no place to keep patterns")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stem: String = image
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .chars()
            .take(40)
            .collect();
        let stem = if stem.is_empty() {
            "pattern".into()
        } else {
            stem
        };
        let mut path = dir.join(format!("{stem}.png"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{stem}-{n}.png"));
            n += 1;
        }
        let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
            width: image.width,
            height: image.height,
            data: (*image.rgba).clone(),
            source_profile: None,
        })
        .map_err(|e| e.to_string())?;
        std::fs::write(&path, png).map_err(|e| e.to_string())?;
        self.items.push(PatternItem {
            image,
            file: Some(path),
        });
        Ok(())
    }

    /// Removes a user pattern (and its file).
    pub fn remove(&mut self, index: usize) {
        if self.items.get(index).is_some_and(|i| i.file.is_some()) {
            if let Some(f) = &self.items[index].file {
                let _ = std::fs::remove_file(f);
            }
            self.items.remove(index);
            self.textures.clear();
        }
    }

    pub(crate) fn texture(&mut self, ctx: &egui::Context, index: usize) -> Option<egui::TextureId> {
        let item = self.items.get(index)?;
        let handle = self.textures.entry(index).or_insert_with(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [item.image.width as usize, item.image.height as usize],
                &item.image.rgba,
            );
            ctx.load_texture("pattern", image, egui::TextureOptions::NEAREST)
        });
        Some(handle.id())
    }
}

fn load_pattern_file(path: &std::path::Path) -> Option<PatternImage> {
    let bytes = std::fs::read(path).ok()?;
    pattern_from_bytes(&path.file_stem()?.to_string_lossy(), &bytes).ok()
}

/// A pattern from the bytes of a picture file (reduced to the pattern size limit).
pub fn pattern_from_bytes(name: &str, bytes: &[u8]) -> Result<PatternImage, String> {
    let img = nvp_io::decode_image_bytes(bytes, u64::from(MAX_PATTERN_SIDE) * 4096)
        .map_err(|e| e.to_string())?;
    let img = if img.width > MAX_PATTERN_SIDE || img.height > MAX_PATTERN_SIDE {
        img.fit_within(MAX_PATTERN_SIDE).0
    } else {
        img
    };
    PatternImage::new(name, img.width, img.height, img.data)
        .ok_or_else(|| "That picture cannot be used as a pattern".to_string())
}

impl Ui {
    /// The selected layer, when it is a fill layer.
    pub fn fill_target(&self) -> Option<LayerId> {
        let id = self.selected?;
        (self.doc.layer(id)?.kind == LayerKind::Fill).then_some(id)
    }

    /// Makes a fill layer on top (in the selected group, or next to the selected layer) and
    /// opens its window.
    pub fn new_fill_layer(&mut self, name: &str, fill: FillData) {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        let parent = self.selected.and_then(|id| {
            let l = self.doc.layer(id)?;
            if l.kind.is_container() {
                Some(l.id)
            } else {
                l.parent
            }
        });
        let mut cmd = AddFillLayer::new(parent, name, fill);
        use nvp_core::Command as _;
        if let Err(e) = cmd.apply(&mut self.doc) {
            self.message = Some(format!("Could not add the fill layer: {e}"));
            return;
        }
        let id = cmd.result();
        self.history.record(Box::new(cmd));
        if let Some(id) = id {
            self.select_only(id);
        }
        self.fill_open = true;
    }

    pub fn open_fill_options(&mut self) {
        if self.fill_target().is_none() {
            self.message = Some("Select a fill layer first".into());
            return;
        }
        self.fill_open = true;
    }

    /// Ends a drag: the layer gets its old fill back and one undo step is recorded.
    pub(crate) fn finish_fill_edit(&mut self) {
        let Some((id, old)) = self.fill_edit.take() else {
            return;
        };
        let Some(now) = self.doc.fill(id).cloned() else {
            return;
        };
        if now != old {
            let _ = self.doc.set_fill(id, old);
            self.exec(SetFill::new(id, now));
        }
    }

    /// Adds the picture in a file to the pattern library.
    pub fn add_pattern_file(&mut self, path: &std::path::Path) -> Result<String, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "pattern".into());
        let image = pattern_from_bytes(&name, &bytes)?;
        self.patterns.add(image)?;
        Ok(format!("Added the pattern {name}"))
    }

    /// Makes a pattern of what the selected pixel layer holds (its content, at most 1024 px).
    pub fn add_pattern_from_layer(&mut self) {
        let Some(id) = self.selected else {
            self.message = Some("Select a pixel layer with a picture first".into());
            return;
        };
        let (Some(img), Some(layer)) = (self.doc.pixels(id), self.doc.layer(id)) else {
            self.message = Some("Select a pixel layer with a picture first".into());
            return;
        };
        let Some((x0, y0, x1, y1)) = img.content_bounds() else {
            self.message = Some("The layer is empty".into());
            return;
        };
        let (w, h) = (x1 - x0, y1 - y0);
        if w > MAX_PATTERN_SIDE || h > MAX_PATTERN_SIDE {
            self.message = Some(format!(
                "The picture is too big for a pattern (at most {MAX_PATTERN_SIDE} px)"
            ));
            return;
        }
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                px.extend(img.pixel(x, y));
            }
        }
        let name = layer.name.clone();
        self.message = Some(match PatternImage::new(&name, w, h, px) {
            Some(p) => match self.patterns.add(p) {
                Ok(()) => format!("Added the pattern {name}"),
                Err(e) => e,
            },
            None => "That picture cannot be used as a pattern".into(),
        });
    }
}

fn stop_row(ui: &mut egui::Ui, i: usize, s: &mut Stop, can_remove: bool) -> (bool, bool, bool) {
    let (mut changed, mut finished, mut remove) = (false, false, false);
    ui.horizontal(|ui| {
        let r = ui
            .add_field(
                egui::DragValue::new(&mut s.pos)
                    .update_while_editing(false)
                    .range(0.0..=1.0)
                    .speed(0.005)
                    .fixed_decimals(2),
            )
            .named(&format!("Stop {} position", i + 1));
        changed |= r.changed();
        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
        let c =
            crate::colorui::colour_row_srgb(ui, &format!("Stop {} colour", i + 1), &mut s.color);
        changed |= c.changed;
        finished |= c.finished;
        let a = ui
            .add(crate::slider::Slider::new(&mut s.alpha, 0.0..=1.0).text("alpha"))
            .named(&format!("Stop {} alpha", i + 1));
        changed |= a.changed();
        finished |= a.drag_stopped() || (a.changed() && !a.dragged());
        if ui
            .add_enabled(can_remove, egui::Button::new("Remove"))
            .clicked()
        {
            remove = true;
        }
    });
    (changed, finished, remove)
}

/// A bar showing the gradient.
fn gradient_bar(ui: &mut egui::Ui, stops: &[Stop]) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(320.0), 18.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let n = 64;
    for i in 0..n {
        let t = (i as f32 + 0.5) / n as f32;
        let c = gradient_at(stops, t);
        let e = |v: f32| (nvp_color::linear_to_srgb(v) * 255.0).round() as u8;
        // Over a grey so that see-through stops show.
        let over = |v: u8| (f32::from(v) * c[3] + 128.0 * (1.0 - c[3])).round() as u8;
        let col = egui::Color32::from_rgb(over(e(c[0])), over(e(c[1])), over(e(c[2])));
        let x0 = rect.left() + rect.width() * i as f32 / n as f32;
        let x1 = rect.left() + rect.width() * (i + 1) as f32 / n as f32;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x0, rect.top()),
                egui::pos2(x1 + 0.5, rect.bottom()),
            ),
            0.0,
            col,
        );
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.fill_open {
        return;
    }
    let mut open = true;
    let win_id = egui::Id::new("Fill Layer");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Fill Layer"))
        .default_width(360.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Fill Layer", None, true) {
                open = false;
            }
            let Some(id) = app.fill_target() else {
                ui.weak("Select a fill layer to change what it fills with.");
                return;
            };
            let Some(current) = app.doc.fill(id).cloned() else {
                return;
            };
            let mut f = current.clone();
            let (mut changed, mut finished) = (false, false);
            ui.label(egui::RichText::new(app.doc.layer(id).map(|l| l.name.clone()).unwrap_or_default()).strong());
            // What kind of fill.
            let kind = match &f {
                FillData::Solid { .. } => 0,
                FillData::Gradient { .. } => 1,
                FillData::Pattern { .. } => 2,
            };
            let mut picked = kind;
            ui.horizontal(|ui| {
                for (i, name) in ["Solid colour", "Gradient", "Pattern"].iter().enumerate() {
                    ui.selectable_value(&mut picked, i, *name);
                }
            });
            if picked != kind {
                f = match picked {
                    0 => FillData::solid([0.5, 0.5, 0.5]),
                    1 => FillData::gradient([0.1, 0.1, 0.5], [0.95, 0.6, 0.2]),
                    _ => FillData::pattern(1, [0.2; 3], [0.9; 3]),
                };
                changed = true;
                finished = true;
            }
            ui.separator();
            match &mut f {
                FillData::Solid { color, alpha } => {
                    ui.horizontal(|ui| {
                        ui.label("Colour");
                        let c = crate::colorui::colour_row_srgb(ui, "Fill colour", color);
                        changed |= c.changed;
                        finished |= c.finished;
                    });
                    let r = ui
                        .add(crate::slider::Slider::new(alpha, 0.0..=1.0).text("Alpha"))
                        .named("Alpha");
                    changed |= r.changed();
                    finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                }
                FillData::Gradient {
                    shape,
                    angle,
                    scale,
                    center,
                    reverse,
                    stops,
                    seed,
                    roughness,
                } => {
                    gradient_bar(ui, stops);
                    let mut message = None;
                    if let Some(new) = crate::gradientui::chooser(
                        ui,
                        &mut app.gradient_presets,
                        stops,
                        &mut message,
                    ) {
                        *stops = new;
                        changed = true;
                        finished = true;
                    }
                    if message.is_some() {
                        app.message = message;
                    }
                    ui.horizontal_wrapped(|ui| {
                        for s in GradientShape::ALL {
                            let r = ui.selectable_value(shape, s, s.label());
                            changed |= r.changed();
                            finished |= r.changed();
                        }
                    });
                    for (label, v, range) in [
                        ("Angle", &mut *angle, -180.0..=180.0),
                        ("Scale", &mut *scale, 10.0..=1000.0),
                    ] {
                        let r = ui.add(crate::slider::Slider::new(v, range).text(label)).named(label);
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                    }
                    if *shape == GradientShape::Noise {
                        let r = ui
                            .add(crate::slider::Slider::new(roughness, 0.0..=1.0).text("Roughness"))
                            .named("Roughness");
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                        let r = ui
                            .add_field(egui::DragValue::new(seed).update_while_editing(false).range(0..=1_000_000).prefix("Seed "))
                            .named("Seed");
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                        if ui.button("New seed").clicked() {
                            *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345)
                                % 1_000_000;
                            changed = true;
                            finished = true;
                        }
                    }
                    let [cx, cy] = center;
                    for (label, v) in [("Centre X", cx), ("Centre Y", cy)] {
                        let r = ui.add(crate::slider::Slider::new(v, 0.0..=1.0).text(label)).named(label);
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                    }
                    let r = ui.checkbox(reverse, "Reverse");
                    changed |= r.changed();
                    finished |= r.changed();
                    ui.separator();
                    ui.strong("Colour stops");
                    let mut remove = None;
                    let many = stops.len() > 2;
                    for (i, s) in stops.iter_mut().enumerate() {
                        let (c, fi, rm) = stop_row(ui, i, s, many);
                        changed |= c;
                        finished |= fi;
                        if rm {
                            remove = Some(i);
                        }
                    }
                    if let Some(i) = remove {
                        stops.remove(i);
                        changed = true;
                        finished = true;
                    }
                    if stops.len() < MAX_STOPS && ui.button("Add a stop").clicked() {
                        // Between the widest gap, with the colour the gradient has there.
                        let mut best = (0.0f32, 0.5f32);
                        for w in stops.windows(2) {
                            if w[1].pos - w[0].pos > best.0 {
                                best = (w[1].pos - w[0].pos, (w[0].pos + w[1].pos) / 2.0);
                            }
                        }
                        let c = gradient_at(stops, best.1);
                        let e = |v: f32| nvp_color::linear_to_srgb(v);
                        stops.push(Stop {
                            pos: best.1,
                            color: [e(c[0]), e(c[1]), e(c[2])],
                            alpha: c[3],
                        });
                        stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
                        changed = true;
                        finished = true;
                    }
                }
                FillData::Pattern {
                    source,
                    scale,
                    angle,
                    offset,
                } => {
                    app.patterns.ensure_loaded();
                    let is_image = matches!(source, PatternSource::Image(_));
                    if let PatternSource::Builtin { kind, a, b } = source {
                        ui.horizontal(|ui| {
                            for (v, name) in [(0, "Stripes"), (1, "Checks"), (2, "Dots"), (3, "Grid")] {
                                let r = ui.selectable_value(kind, v, name);
                                changed |= r.changed();
                                finished |= r.changed();
                            }
                        });
                        for (name, c) in [("First colour", a), ("Second colour", b)] {
                            ui.horizontal(|ui| {
                                ui.label(name);
                                let p = crate::colorui::colour_row_srgb(ui, name, c);
                                changed |= p.changed;
                                finished |= p.finished;
                            });
                        }
                    }
                    let (label, range) = if is_image {
                        ("Enlarge", 0.05..=16.0)
                    } else {
                        ("Repeat length", 2.0..=200.0)
                    };
                    for (label, v, range) in [
                        (label, &mut *scale, range),
                        ("Angle", &mut *angle, -180.0..=180.0),
                    ] {
                        let r = ui.add(crate::slider::Slider::new(v, range).text(label)).named(label);
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                    }
                    let [ox, oy] = offset;
                    for (label, v) in [("Move X", ox), ("Move Y", oy)] {
                        let r = ui
                            .add(crate::slider::Slider::new(v, -2000.0..=2000.0).text(label))
                            .named(label);
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                    }
                    ui.separator();
                    ui.strong("Pattern library");
                    let mut chosen = None;
                    let mut delete = None;
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for i in 0..app.patterns.items.len() {
                                let Some(tex) = app.patterns.texture(ui.ctx(), i) else {
                                    continue;
                                };
                                let item = &app.patterns.items[i];
                                let mine = matches!(source, PatternSource::Image(img) if img.rgba == item.image.rgba && img.width == item.image.width);
                                let r = ui
                                    .add(egui::Button::image(
                                        egui::Image::new((tex, egui::vec2(44.0, 44.0))),
                                    ).selected(mine))
                                    .on_hover_text(item.image.name.clone())
                                    .named(&format!("Pattern {}", item.image.name));
                                if r.clicked() {
                                    chosen = Some(item.image.clone());
                                }
                                if item.file.is_some() {
                                    r.context_menu(|ui| {
                                        if ui.button("Delete this pattern").clicked() {
                                            delete = Some(i);
                                            ui.close();
                                        }
                                    });
                                }
                            }
                        });
                    });
                    ui.weak("Right-click one of your own patterns to delete it.");
                    ui.horizontal(|ui| {
                        if ui.button("Add from a file...").clicked() {
                            app.ask_for_path(crate::app::FileAction::AddPattern);
                        }
                        if ui.button("Add from the selected layer").clicked() {
                            app.add_pattern_from_layer();
                        }
                    });
                    if let Some(img) = chosen {
                        *source = PatternSource::Image(img);
                        *scale = 1.0;
                        changed = true;
                        finished = true;
                    }
                    if let Some(i) = delete {
                        app.patterns.remove(i);
                    }
                }
            }
            if changed {
                let f = f.sanitized();
                if f != current {
                    if app.fill_edit.as_ref().is_some_and(|(e, _)| *e != id) {
                        app.finish_fill_edit();
                    }
                    if app.fill_edit.is_none() {
                        app.fill_edit = Some((id, current));
                    }
                    let _ = app.doc.set_fill(id, f);
                }
            }
            if finished {
                app.finish_fill_edit();
            }
        });
    app.fill_open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_patterns_are_valid_and_different() {
        let all = builtin_patterns();
        assert!(all.len() >= 8);
        for (i, a) in all.iter().enumerate() {
            assert_eq!(a.rgba.len(), (a.width * a.height * 4) as usize);
            assert!(!a.name.is_empty());
            for b in &all[i + 1..] {
                assert!(
                    a.rgba != b.rgba || a.width != b.width,
                    "{} = {}",
                    a.name,
                    b.name
                );
            }
        }
    }

    #[test]
    fn a_fill_layer_is_made_edited_and_undone_in_single_steps() {
        let mut ui = Ui::demo();
        let steps = ui.history.labels().count();
        ui.new_fill_layer("Colour", FillData::solid([1.0, 0.0, 0.0]));
        assert_eq!(ui.history.labels().count(), steps + 1);
        let id = ui.fill_target().expect("the new layer is selected");
        // A drag: live changes, one step at the end.
        let old = ui.doc.fill(id).cloned().unwrap();
        ui.fill_edit = Some((id, old));
        ui.doc
            .set_fill(id, FillData::solid([0.0, 1.0, 0.0]))
            .unwrap();
        ui.doc
            .set_fill(id, FillData::solid([0.0, 0.0, 1.0]))
            .unwrap();
        assert_eq!(ui.history.labels().count(), steps + 1);
        ui.finish_fill_edit();
        assert_eq!(ui.history.labels().count(), steps + 2);
        assert!(matches!(ui.doc.fill(id), Some(FillData::Solid { color, .. }) if color[2] == 1.0));
        ui.undo();
        assert!(matches!(ui.doc.fill(id), Some(FillData::Solid { color, .. }) if color[0] == 1.0));
        ui.undo();
        assert!(ui.doc.layer(id).is_none());
    }

    #[test]
    fn a_pattern_from_a_layer_has_the_size_of_its_content() {
        let mut ui = Ui::demo();
        let id = ui.doc.add_layer(None, "Swatch", LayerKind::Pixel).unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(10, 12, 6, 4, [200, 30, 30, 255]);
        ui.select_only(id);
        // Keep the user's real pattern folder out of the test.
        let dir = std::env::temp_dir().join(format!("nvp-patterns-{}", std::process::id()));
        ui.patterns.dir_override = Some(dir.clone());
        ui.add_pattern_from_layer();
        let item = ui.patterns.items.last().expect("added");
        assert_eq!((item.image.width, item.image.height), (6, 4));
        assert!(item.file.as_ref().is_some_and(|f| f.exists()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
