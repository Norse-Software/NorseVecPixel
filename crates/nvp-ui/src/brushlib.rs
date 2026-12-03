//! The brush library: built-in brushes, the user's own brushes (one `.nvpbrush` file each in the
//! config folder), conversion between presets and what the painting code uses, and the
//! stroke previews shown in the Brushes panel.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nvp_io::brushes::{BrushPreset, BrushSettings, TextureImage, TipImage};
use nvp_raster::{Brush, BrushStyle, StrokePath, Tip};

/// Category of the user's own brushes.
pub const MY_BRUSHES: &str = "My Brushes";
/// Category given to brushes imported from a file that does not name one.
pub const IMPORTED: &str = "Imported";
/// Most brushes kept in the user's folder.
const MAX_USER: usize = 400;

/// Where a brush comes from. Built-in brushes cannot be changed or deleted.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BrushRef {
    Builtin(usize),
    /// The file stem in the brush folder.
    User(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserBrush {
    pub id: String,
    pub preset: BrushPreset,
}

pub struct BrushLibrary {
    builtin: Vec<BrushPreset>,
    user: Vec<UserBrush>,
    dir: Option<PathBuf>,
}

// ---------- procedural tips for the built-in textured brushes ----------

fn hash(x: u32, y: u32, seed: u32) -> f32 {
    nvp_core::filter::noise_unit(x, y, 7, seed)
}

/// Rough chalk grain: bright specks in a soft round shape.
fn grain_tip() -> TipImage {
    let side = 64u32;
    let mut data = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = (x as f32 - 31.5, y as f32 - 31.5);
            let edge = (1.0 - (dx.hypot(dy) / 32.0)).clamp(0.0, 1.0).sqrt();
            // Two noise octaves make the grain.
            let n = 0.6 * hash(x, y, 11) + 0.4 * hash(x / 2, y / 2, 12);
            let v = if n > 0.35 { edge } else { edge * 0.15 };
            data.push((v * 255.0) as u8);
        }
    }
    TipImage { side, data }
}

/// A scatter of small dots inside the dab.
fn dots_tip() -> TipImage {
    let side = 64usize;
    let mut data = vec![0u8; side * side];
    for n in 0..9u32 {
        let cx = 8.0 + hash(n, 1, 21) * 48.0;
        let cy = 8.0 + hash(n, 2, 21) * 48.0;
        let r = 2.0 + hash(n, 3, 21) * 4.0;
        for y in 0..side {
            for x in 0..side {
                let d = (x as f32 - cx).hypot(y as f32 - cy);
                let v = ((r + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                data[y * side + x] = data[y * side + x].max(v);
            }
        }
    }
    TipImage {
        side: side as u32,
        data,
    }
}

/// A long, streaky smudge, like a side of charcoal.
fn streak_tip() -> TipImage {
    let side = 64u32;
    let mut data = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = ((x as f32 - 31.5) / 32.0, (y as f32 - 31.5) / 32.0);
            let shape = (1.0 - (dx * dx + dy * dy)).clamp(0.0, 1.0);
            // Streaks run along x: the noise depends mostly on the row.
            let n = 0.75 * hash(0, y, 31) + 0.25 * hash(x / 3, y, 32);
            data.push((shape.sqrt() * (0.25 + 0.75 * n) * 255.0) as u8);
        }
    }
    TipImage { side, data }
}

/// Smooth noise that repeats every `period` cells (value noise on a wrapping lattice).
fn tiling_noise(x: f32, y: f32, period: u32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let (sx, sy) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
    let at = |i: f32, j: f32| {
        let (i, j) = (
            (i as i64).rem_euclid(i64::from(period)),
            (j as i64).rem_euclid(i64::from(period)),
        );
        hash(i as u32, j as u32, seed)
    };
    let top = at(x0, y0) * (1.0 - sx) + at(x0 + 1.0, y0) * sx;
    let bottom = at(x0, y0 + 1.0) * (1.0 - sx) + at(x0 + 1.0, y0 + 1.0) * sx;
    top * (1.0 - sy) + bottom * sy
}

/// Rough watercolour paper: several octaves of tiling noise, 128 px, repeats without seams.
pub fn paper_texture() -> TextureImage {
    let side = 128u32;
    let mut data = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let mut v = 0.0;
            let mut weight = 0.0;
            for (k, period) in [4u32, 8, 16, 32, 64].into_iter().enumerate() {
                let f = period as f32 / side as f32;
                let w = 1.0 / (k as f32 + 1.0);
                v += w * tiling_noise(x as f32 * f, y as f32 * f, period, 40 + k as u32);
                weight += w;
            }
            let v = (v / weight - 0.5) * 2.2 + 0.5;
            data.push((v.clamp(0.0, 1.0) * 255.0) as u8);
        }
    }
    TextureImage {
        name: "Paper".into(),
        width: side,
        height: side,
        data,
    }
}

/// A coarse canvas weave, 32 px, repeats without seams.
pub fn canvas_texture() -> TextureImage {
    let side = 32u32;
    let mut data = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let (u, v) = (x as f32 / side as f32, y as f32 / side as f32);
            let warp = (u * std::f32::consts::TAU * 4.0).sin();
            let weft = (v * std::f32::consts::TAU * 4.0).sin();
            let over = if (x / 4 + y / 4) % 2 == 0 { warp } else { weft };
            let n = hash(x, y, 77) * 0.25;
            data.push(((0.55 + 0.3 * over + n - 0.12).clamp(0.0, 1.0) * 255.0) as u8);
        }
    }
    TextureImage {
        name: "Canvas".into(),
        width: side,
        height: side,
        data,
    }
}

/// Short bristle marks for the dual brush: a few thin streaks.
fn bristle_tip() -> TipImage {
    let side = 32u32;
    let mut data = vec![0u8; (side * side) as usize];
    for n in 0..7u32 {
        let cy = 4.0 + hash(n, 5, 61) * 24.0;
        let len = 10.0 + hash(n, 6, 61) * 14.0;
        let cx = 16.0;
        for y in 0..side {
            for x in 0..side {
                let (dx, dy) = ((x as f32 - cx) / len, y as f32 - cy);
                let v = (1.0 - dx * dx).max(0.0) * (1.2 - dy.abs()).clamp(0.0, 1.0);
                let i = (y * side + x) as usize;
                data[i] = data[i].max((v * 255.0) as u8);
            }
        }
    }
    TipImage { side, data }
}

fn builtin_brushes() -> Vec<BrushPreset> {
    let s = |size: f32, hardness: f32, opacity: f32, flow: f32, spacing: f32| BrushSettings {
        size,
        hardness,
        opacity,
        flow,
        spacing,
        ..BrushSettings::default()
    };
    let mut out = vec![
        BrushPreset::new("Hard Round", "Basic", s(24.0, 1.0, 1.0, 1.0, 0.1)),
        BrushPreset::new("Soft Round", "Basic", s(40.0, 0.2, 1.0, 1.0, 0.1)),
        BrushPreset::new("Airbrush", "Basic", s(80.0, 0.0, 1.0, 0.12, 0.05)),
        BrushPreset::new(
            "Flat Marker",
            "Basic",
            BrushSettings {
                roundness: 0.3,
                angle: 40.0,
                ..s(36.0, 1.0, 0.9, 1.0, 0.08)
            },
        ),
        BrushPreset::new("Pencil", "Pencils", s(5.0, 0.85, 1.0, 0.55, 0.05)),
        BrushPreset::new(
            "Soft Pencil",
            "Pencils",
            BrushSettings {
                size_jitter: 0.15,
                flow_jitter: 0.3,
                ..s(9.0, 0.5, 1.0, 0.4, 0.06)
            },
        ),
        BrushPreset::new("Fine Liner", "Inks", s(3.0, 1.0, 1.0, 1.0, 0.04)),
        BrushPreset::new(
            "Calligraphy Nib",
            "Inks",
            BrushSettings {
                roundness: 0.18,
                angle: 35.0,
                ..s(16.0, 1.0, 1.0, 1.0, 0.04)
            },
        ),
    ];
    let mut chalk = BrushPreset::new("Chalk", "Textures", s(48.0, 0.5, 1.0, 0.85, 0.12));
    chalk.tip = Some(grain_tip());
    let mut speckle = BrushPreset::new(
        "Speckle",
        "Textures",
        BrushSettings {
            size_jitter: 0.5,
            scatter: 0.6,
            ..s(60.0, 1.0, 1.0, 1.0, 0.45)
        },
    );
    speckle.tip = Some(dots_tip());
    let mut charcoal = BrushPreset::new(
        "Charcoal",
        "Textures",
        BrushSettings {
            roundness: 0.5,
            angle: -20.0,
            flow_jitter: 0.25,
            ..s(56.0, 1.0, 1.0, 0.7, 0.1)
        },
    );
    charcoal.tip = Some(streak_tip());
    // Engine v2: charcoal bites into a paper grain.
    charcoal.settings.texture = Some(nvp_io::brushes::TextureSettings {
        mode: "height".into(),
        depth: 0.7,
        scale: 1.0,
        rotation: 0.0,
        invert: false,
        each_dab: true,
    });
    charcoal.texture = Some(paper_texture());
    let mut watercolour = BrushPreset::new(
        "Watercolour",
        "Wet Media",
        BrushSettings {
            wet_edges: 0.8,
            texture: Some(nvp_io::brushes::TextureSettings {
                mode: "multiply".into(),
                depth: 0.35,
                scale: 1.5,
                rotation: 0.0,
                invert: false,
                each_dab: false,
            }),
            ..s(60.0, 0.0, 0.6, 0.5, 0.08)
        },
    );
    watercolour.texture = Some(paper_texture());
    let mut mixer = BrushPreset::new(
        "Mixer Round",
        "Wet Media",
        BrushSettings {
            mixer: Some(nvp_io::brushes::MixerSettings {
                wet: 0.5,
                load: 0.6,
                mix: 0.6,
                clean: true,
            }),
            ..s(36.0, 0.5, 1.0, 0.8, 0.08)
        },
    );
    mixer.texture = None;
    let mut oil = BrushPreset::new(
        "Canvas Oil",
        "Wet Media",
        BrushSettings {
            mixer: Some(nvp_io::brushes::MixerSettings {
                wet: 0.35,
                load: 0.85,
                mix: 0.4,
                clean: true,
            }),
            texture: Some(nvp_io::brushes::TextureSettings {
                mode: "subtract".into(),
                depth: 0.3,
                scale: 1.0,
                rotation: 0.0,
                invert: false,
                each_dab: true,
            }),
            ..s(44.0, 0.7, 1.0, 0.9, 0.06)
        },
    );
    oil.texture = Some(canvas_texture());
    let mut bristle = BrushPreset::new(
        "Dual Bristle",
        "Bristles",
        BrushSettings {
            dual: Some(nvp_io::brushes::DualSettings {
                mode: "multiply".into(),
                size: 0.6,
                spacing: 0.25,
                scatter: 0.6,
                hardness: 0.9,
            }),
            ..s(40.0, 0.7, 1.0, 0.9, 0.06)
        },
    );
    bristle.dual_tip = Some(bristle_tip());
    let steady = BrushPreset::new(
        "Steady Ink",
        "Inks",
        BrushSettings {
            stabiliser: "rope".into(),
            stabiliser_strength: 0.5,
            ..s(6.0, 1.0, 1.0, 1.0, 0.04)
        },
    );
    out.extend([
        chalk,
        speckle,
        charcoal,
        watercolour,
        mixer,
        oil,
        bristle,
        steady,
    ]);
    for b in &mut out {
        b.author = "Norse Vecpixel".into();
        b.licence = "Part of the program".into();
    }
    out
}

// ---------- conversion between presets and the painting code ----------

/// The dab and layout settings a preset stands for. The colour is not part of a brush.
pub fn to_brush(settings: &BrushSettings, color: [u8; 3]) -> Brush {
    Brush {
        radius: (settings.size / 2.0).max(0.5),
        hardness: settings.hardness,
        opacity: settings.opacity,
        color,
        erase: false,
        roundness: settings.roundness,
        angle: settings.angle,
        flow: settings.flow,
    }
}

fn tip_of(t: Option<&TipImage>) -> Option<Arc<Tip>> {
    t.and_then(|t| Tip::new(t.side, t.data.clone()))
        .map(Arc::new)
}

fn tip_image(t: &Option<Arc<Tip>>) -> Option<TipImage> {
    t.as_ref().map(|t| TipImage {
        side: t.side(),
        data: t.data().to_vec(),
    })
}

/// The stroke settings (layout, shape, engine v2 parts) of a preset.
pub fn style_of(preset: &BrushPreset) -> BrushStyle {
    let s = &preset.settings;
    let texture = s.texture.as_ref().and_then(|t| {
        let img = preset.texture.as_ref()?;
        let pattern = nvp_raster::TexturePattern::new(
            img.name.clone(),
            img.width,
            img.height,
            img.data.clone(),
        )?;
        Some(
            nvp_raster::BrushTexture {
                pattern: Arc::new(pattern),
                mode: nvp_raster::TextureMode::from_code(&t.mode).unwrap_or_default(),
                depth: t.depth,
                scale: t.scale,
                rotation: t.rotation,
                invert: t.invert,
                each_dab: t.each_dab,
            }
            .sanitized(),
        )
    });
    let dual = s.dual.as_ref().map(|d| {
        nvp_raster::DualBrush {
            tip: tip_of(preset.dual_tip.as_ref()),
            mode: nvp_raster::DualMode::from_code(&d.mode).unwrap_or_default(),
            size: d.size,
            spacing: d.spacing,
            scatter: d.scatter,
            hardness: d.hardness,
        }
        .sanitized()
    });
    let mixer = s.mixer.as_ref().map(|m| {
        nvp_raster::Mixer {
            wet: m.wet,
            load: m.load,
            mix: m.mix,
            clean: m.clean,
        }
        .sanitized()
    });
    BrushStyle {
        spacing: s.spacing,
        size_jitter: s.size_jitter,
        flow_jitter: s.flow_jitter,
        scatter: s.scatter,
        tip: tip_of(preset.tip.as_ref()),
        stabiliser: nvp_raster::Stabiliser {
            mode: nvp_raster::StabMode::from_code(&s.stabiliser).unwrap_or_default(),
            strength: s.stabiliser_strength,
        }
        .sanitized(),
        wet_edges: s.wet_edges.clamp(0.0, 1.0),
        texture,
        dual,
        mixer,
    }
}

/// The preset (unnamed) for a live brush and style: the reverse of `to_brush` / `style_of`.
pub fn preset_of(brush: &Brush, style: &BrushStyle) -> BrushPreset {
    let texture = style
        .texture
        .as_ref()
        .map(|t| nvp_io::brushes::TextureSettings {
            mode: t.mode.code().into(),
            depth: t.depth,
            scale: t.scale,
            rotation: t.rotation,
            invert: t.invert,
            each_dab: t.each_dab,
        });
    let dual = style.dual.as_ref().map(|d| nvp_io::brushes::DualSettings {
        mode: d.mode.code().into(),
        size: d.size,
        spacing: d.spacing,
        scatter: d.scatter,
        hardness: d.hardness,
    });
    let mixer = style.mixer.map(|m| nvp_io::brushes::MixerSettings {
        wet: m.wet,
        load: m.load,
        mix: m.mix,
        clean: m.clean,
    });
    let mut settings = BrushSettings {
        size: brush.radius * 2.0,
        hardness: brush.hardness,
        opacity: brush.opacity,
        flow: brush.flow,
        roundness: brush.roundness,
        angle: brush.angle,
        spacing: style.spacing,
        size_jitter: style.size_jitter,
        flow_jitter: style.flow_jitter,
        scatter: style.scatter,
        stabiliser: style.stabiliser.mode.code().into(),
        stabiliser_strength: style.stabiliser.strength,
        wet_edges: style.wet_edges,
        texture,
        dual,
        mixer,
    };
    settings.sanitize();
    let mut preset = BrushPreset::new("", "", settings);
    preset.tip = tip_image(&style.tip);
    preset.dual_tip = style.dual.as_ref().and_then(|d| tip_image(&d.tip));
    preset.texture = style.texture.as_ref().map(|t| TextureImage {
        name: t.pattern.name.clone(),
        width: t.pattern.width(),
        height: t.pattern.height(),
        data: t.pattern.data().to_vec(),
    });
    preset
}

// ---------- previews ----------

/// A wavy stroke painted with a brush: RGBA8, light on transparent, for the panel and dialog.
/// It goes through the same engine as painting (texture, dual tip, wet edges, stabiliser,
/// mixer); a mixer brush paints over three colour bands so the mixing shows.
pub fn preview_stroke(preset: &BrushPreset, width: u32, height: u32) -> Vec<u8> {
    let mut img = nvp_core::TiledImage::new(width, height);
    let mut rec = nvp_core::StrokeRecorder::new(nvp_core::LayerId(0));
    let settings = &preset.settings;
    let mut brush = to_brush(settings, [236, 236, 236]);
    if settings.mixer.is_some() {
        let band = (width / 3).max(1);
        for (i, c) in [[200, 60, 50], [60, 120, 210], [230, 200, 60]]
            .iter()
            .enumerate()
        {
            let x = band * i as u32;
            img.fill_rect(x, height / 4, band, height / 2, [c[0], c[1], c[2], 255]);
        }
    }
    // The preview shows the character of the brush, not its real size.
    let room = (height as f32 * 0.42).max(2.0);
    brush.radius = brush.radius.min(room);
    let mut path = StrokePath::with_style(style_of(preset));
    let (w, h) = (width as f32, height as f32);
    let steps = 80;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = brush.radius + t * (w - 2.0 * brush.radius).max(1.0);
        let y = h / 2.0 + (t * std::f32::consts::TAU).sin() * (h * 0.22);
        path.add_point(&mut img, &mut rec, &brush, None, x, y);
    }
    path.end(&mut img, &mut rec, &brush, None);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let o = ((y * width + x) * 4) as usize;
            out[o..o + 4].copy_from_slice(&img.pixel(x, y));
        }
    }
    out
}

// ---------- the library ----------

fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    let s: String = s.chars().take(40).collect();
    if s.is_empty() { "brush".into() } else { s }
}

impl BrushLibrary {
    /// `~/.config/norsevecpixel/brushes`.
    pub fn default_dir() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("brushes"))
    }

    /// Loads the user's brushes from `dir`; with `None` they live in memory only. Files that
    /// cannot be read are skipped.
    pub fn load(dir: Option<PathBuf>) -> Self {
        Self::load_with(dir, &[])
    }

    /// Like `load`, and the brushes of the `extra` folders are listed too (saving always writes to
    /// `dir`).
    pub fn load_with(dir: Option<PathBuf>, extra: &[PathBuf]) -> Self {
        let mut user = Vec::new();
        for folder in dir.iter().chain(extra) {
            let Ok(entries) = std::fs::read_dir(folder) else {
                continue;
            };
            let mut files: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "nvpbrush"))
                .collect();
            files.sort();
            for path in files.into_iter().take(MAX_USER) {
                let (Some(id), Ok(mut brushes)) = (
                    path.file_stem().map(|s| s.to_string_lossy().into_owned()),
                    nvp_io::brushes::read_brushes(&path),
                ) else {
                    continue;
                };
                // A name that is already taken (by an earlier folder) is skipped.
                if user.len() < MAX_USER
                    && !user.iter().any(|u: &UserBrush| u.id == id)
                    && let Some(preset) = brushes.drain(..).next()
                {
                    user.push(UserBrush { id, preset });
                }
            }
        }
        Self {
            builtin: builtin_brushes(),
            user,
            dir,
        }
    }

    #[cfg(test)]
    pub fn builtin(&self) -> &[BrushPreset] {
        &self.builtin
    }

    pub fn user(&self) -> &[UserBrush] {
        &self.user
    }

    pub fn get(&self, r: &BrushRef) -> Option<&BrushPreset> {
        match r {
            BrushRef::Builtin(i) => self.builtin.get(*i),
            BrushRef::User(id) => self.user.iter().find(|u| &u.id == id).map(|u| &u.preset),
        }
    }

    /// Every category, in display order: the built-in ones, then the user's.
    pub fn categories(&self) -> Vec<String> {
        let mut cats: Vec<String> = Vec::new();
        for p in self
            .builtin
            .iter()
            .chain(self.user.iter().map(|u| &u.preset))
        {
            let c = if p.category.is_empty() {
                IMPORTED
            } else {
                &p.category
            };
            if !cats.iter().any(|x| x == c) {
                cats.push(c.to_string());
            }
        }
        cats
    }

    /// Every brush as (reference, preset), built-ins first.
    pub fn all(&self) -> Vec<(BrushRef, &BrushPreset)> {
        let mut out: Vec<(BrushRef, &BrushPreset)> = self
            .builtin
            .iter()
            .enumerate()
            .map(|(i, p)| (BrushRef::Builtin(i), p))
            .collect();
        out.extend(
            self.user
                .iter()
                .map(|u| (BrushRef::User(u.id.clone()), &u.preset)),
        );
        out
    }

    fn file_for(&self, id: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{id}.nvpbrush")))
    }

    fn write(&self, id: &str, preset: &BrushPreset) -> Result<(), String> {
        let Some(path) = self.file_for(id) else {
            return Ok(()); // memory only
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        nvp_io::brushes::write_brushes(&path, std::slice::from_ref(preset))
            .map_err(|e| e.to_string())
    }

    fn fresh_id(&self, name: &str) -> String {
        let base = slug(name);
        let mut id = base.clone();
        let mut n = 2;
        while self.user.iter().any(|u| u.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }

    /// Saves `preset` as a new brush of the user's. The brush it was made from is untouched.
    pub fn add(&mut self, mut preset: BrushPreset) -> Result<String, String> {
        if self.user.len() >= MAX_USER {
            return Err(format!(
                "You can keep at most {MAX_USER} brushes of your own"
            ));
        }
        preset.name = nvp_io::brushes::clean_text(&preset.name, "Brush");
        if preset.category.trim().is_empty() {
            preset.category = MY_BRUSHES.into();
        }
        preset.settings.sanitize();
        let id = self.fresh_id(&preset.name);
        self.write(&id, &preset)?;
        self.user.push(UserBrush {
            id: id.clone(),
            preset,
        });
        Ok(id)
    }

    /// Replaces the user brush `id` with `preset` (Save, as opposed to Save As).
    pub fn overwrite(&mut self, id: &str, mut preset: BrushPreset) -> Result<(), String> {
        let Some(slot) = self.user.iter().position(|u| u.id == id) else {
            return Err("That brush is not one of your own".into());
        };
        preset.name = nvp_io::brushes::clean_text(&preset.name, "Brush");
        preset.settings.sanitize();
        self.write(id, &preset)?;
        self.user[slot].preset = preset;
        Ok(())
    }

    pub fn delete(&mut self, id: &str) {
        self.user.retain(|u| u.id != id);
        if let Some(path) = self.file_for(id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Imports every brush of a `.nvpbrush` file as brushes of the user's. Returns their ids.
    pub fn import(&mut self, path: &Path) -> Result<Vec<String>, String> {
        let brushes = nvp_io::brushes::read_brushes(path).map_err(|e| e.to_string())?;
        let mut ids = Vec::new();
        for mut b in brushes {
            if b.category.is_empty() {
                b.category = IMPORTED.into();
            }
            ids.push(self.add(b)?);
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("nvp-brushlib-{}-{name}", std::process::id()))
    }

    #[test]
    fn built_in_brushes_are_valid_and_distinct() {
        let lib = BrushLibrary::load(None);
        assert!(lib.builtin().len() >= 10);
        let mut names = std::collections::HashSet::new();
        for b in lib.builtin() {
            assert!(names.insert(b.name.clone()), "{} twice", b.name);
            let mut s = b.settings.clone();
            s.sanitize();
            assert_eq!(s, b.settings, "{} has out-of-range values", b.name);
            if let Some(t) = &b.tip {
                assert!(Tip::new(t.side, t.data.clone()).is_some(), "{}", b.name);
            }
        }
        for want in ["Basic", "Pencils", "Inks", "Textures"] {
            assert!(lib.categories().iter().any(|c| c == want), "{want}");
        }
    }

    #[test]
    fn presets_and_live_brushes_convert_both_ways() {
        let lib = BrushLibrary::load(None);
        for b in lib.builtin() {
            let brush = to_brush(&b.settings, [1, 2, 3]);
            let style = style_of(b);
            let back = preset_of(&brush, &style);
            assert_eq!(back.settings, b.settings, "{}", b.name);
            assert_eq!(back.tip, b.tip, "{}", b.name);
            assert_eq!(back.dual_tip, b.dual_tip, "{}", b.name);
            assert_eq!(back.texture, b.texture, "{}", b.name);
            assert_eq!(brush.color, [1, 2, 3]);
        }
    }

    #[test]
    fn engine_v2_presets_show_off_each_part() {
        let lib = BrushLibrary::load(None);
        let get = |name: &str| style_of(lib.builtin().iter().find(|b| b.name == name).unwrap());
        assert!(get("Watercolour").wet_edges > 0.0 && get("Watercolour").buffered());
        assert!(get("Charcoal").texture.as_ref().is_some_and(|t| t.each_dab));
        assert!(
            get("Dual Bristle")
                .dual
                .as_ref()
                .is_some_and(|d| d.tip.is_some())
        );
        assert!(get("Mixer Round").mixer.is_some());
        assert!(get("Steady Ink").stabiliser.active());
        // The built-in textures repeat without a seam: the first and last rows and columns
        // are neighbours like any other pair.
        for t in [paper_texture(), canvas_texture()] {
            let w = t.width as usize;
            let px = |x: usize, y: usize| i32::from(t.data[y * w + x]);
            let inner: i32 = (0..w).map(|y| (px(1, y) - px(0, y)).abs()).sum();
            let wrap: i32 = (0..w).map(|y| (px(0, y) - px(w - 1, y)).abs()).sum();
            assert!(wrap < inner * 3 + 64, "{}: {wrap} vs {inner}", t.name);
        }
    }

    #[test]
    fn previews_show_a_stroke_and_differ_between_brushes() {
        let lib = BrushLibrary::load(None);
        let render = |name: &str| {
            let b = lib.builtin().iter().find(|b| b.name == name).unwrap();
            preview_stroke(b, 160, 36)
        };
        let hard = render("Hard Round");
        let chalk = render("Chalk");
        assert_eq!(hard.len(), 160 * 36 * 4);
        assert!(
            hard.chunks(4).filter(|p| p[3] > 0).count() > 200,
            "something is drawn"
        );
        assert_ne!(hard, chalk);
        assert_eq!(hard, render("Hard Round"), "previews are deterministic");
        // The engine v2 brushes preview through the same engine and look different.
        let all: Vec<Vec<u8>> = ["Watercolour", "Mixer Round", "Dual Bristle", "Canvas Oil"]
            .iter()
            .map(|n| render(n))
            .collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.chunks(4).filter(|p| p[3] > 0).count() > 100);
            assert_ne!(a, &hard);
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn save_as_makes_a_new_brush_and_save_overwrites_only_that_one() {
        let dir = temp_dir("saves");
        let mut lib = BrushLibrary::load(Some(dir.clone()));
        let base = lib.builtin()[0].clone();
        let base_before = lib.builtin().to_vec();

        // Save As from a built-in brush: a new user brush; the built-in is unchanged.
        let mut mine = base.clone();
        mine.name = "My Hard".into();
        mine.category = MY_BRUSHES.into(); // what the Save As button does
        mine.settings.size = 50.0;
        let id = lib.add(mine.clone()).unwrap();
        assert_eq!(lib.builtin(), base_before.as_slice());
        assert_eq!(
            lib.get(&BrushRef::User(id.clone())).unwrap().settings.size,
            50.0
        );
        assert_eq!(
            lib.get(&BrushRef::User(id.clone())).unwrap().category,
            MY_BRUSHES
        );

        // A second Save As with the same name does not replace the first.
        let id2 = lib.add(mine.clone()).unwrap();
        assert_ne!(id, id2);
        assert_eq!(lib.user().len(), 2);

        // Save overwrites exactly that brush, on disk too.
        let mut changed = mine.clone();
        changed.settings.hardness = 0.1;
        lib.overwrite(&id, changed).unwrap();
        assert_eq!(
            lib.get(&BrushRef::User(id.clone()))
                .unwrap()
                .settings
                .hardness,
            0.1
        );
        assert_eq!(
            lib.get(&BrushRef::User(id2.clone()))
                .unwrap()
                .settings
                .hardness,
            1.0
        );
        let reloaded = BrushLibrary::load(Some(dir.clone()));
        assert_eq!(reloaded.user().len(), 2);
        assert_eq!(
            reloaded
                .get(&BrushRef::User(id.clone()))
                .unwrap()
                .settings
                .hardness,
            0.1
        );
        assert!(lib.overwrite("nope", mine).is_err());

        lib.delete(&id2);
        assert_eq!(BrushLibrary::load(Some(dir.clone())).user().len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn brushes_can_be_exported_and_imported_by_someone_else() {
        let dir_a = temp_dir("alice");
        let dir_b = temp_dir("bob");
        let mut alice = BrushLibrary::load(Some(dir_a.clone()));
        let mut chalk = alice
            .builtin()
            .iter()
            .find(|b| b.name == "Chalk")
            .unwrap()
            .clone();
        chalk.name = "Alice's Chalk".into();
        chalk.author = "Alice".into();
        let id = alice.add(chalk.clone()).unwrap();

        let shared = dir_a.join("share.nvpbrush");
        nvp_io::brushes::write_brushes(&shared, &[alice.get(&BrushRef::User(id)).unwrap().clone()])
            .unwrap();

        let mut bob = BrushLibrary::load(Some(dir_b.clone()));
        let ids = bob.import(&shared).unwrap();
        assert_eq!(ids.len(), 1);
        let got = bob.get(&BrushRef::User(ids[0].clone())).unwrap();
        assert_eq!(got.name, "Alice's Chalk");
        assert_eq!(got.author, "Alice");
        assert_eq!(got.tip, chalk.tip);
        assert_eq!(
            BrushLibrary::load(Some(dir_b.clone())).user().len(),
            1,
            "kept on disk"
        );

        std::fs::write(dir_a.join("junk.nvpbrush"), b"junk").unwrap();
        assert!(bob.import(&dir_a.join("junk.nvpbrush")).is_err());
        assert_eq!(bob.user().len(), 1);
        // Junk files in the brush folder are skipped, not fatal.
        std::fs::write(dir_b.join("junk.nvpbrush"), b"junk").unwrap();
        assert_eq!(BrushLibrary::load(Some(dir_b.clone())).user().len(), 1);
        std::fs::remove_dir_all(dir_a).ok();
        std::fs::remove_dir_all(dir_b).ok();
    }

    #[test]
    fn ids_come_from_names_but_never_contain_path_characters() {
        assert_eq!(slug("My Brush!"), "my-brush");
        assert_eq!(slug("../../etc/passwd"), "etc-passwd");
        assert_eq!(slug("   "), "brush");
        assert!(slug(&"x".repeat(200)).len() <= 40);
    }
}
