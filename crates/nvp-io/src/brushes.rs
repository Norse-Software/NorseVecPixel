//! Brush presets and the `.nvpbrush` file: a zip holding `brushes.json` (settings, names, author,
//! licence) and the brushes' tip pictures as `tips/<n>.png`. One file can hold a single brush
//! or a whole set. Files come from other people, so reading is strict about sizes and counts,
//! takes every number through `sanitize`, and never follows a name or path found in the file.

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::IoError;

const FORMAT: &str = "nvpbrush";
/// Version 2 (brush engine v2) added the stabiliser, wet edges, texture, dual tip and mixer;
/// all optional. A file whose brushes use none of them is still written as version 1, so
/// older programs can read it.
const VERSION: u32 = 2;
/// Largest `.nvpbrush` file, brushes per file, tip picture side and entry sizes we accept.
pub const MAX_FILE: u64 = 32 << 20;
pub const MAX_BRUSHES: usize = 200;
pub const MAX_TIP_SIDE: u32 = 512;
/// Largest brush texture picture side.
pub const MAX_TEXTURE_SIDE: u32 = 1024;
const MAX_JSON: u64 = 2 << 20;
const MAX_TIP_ENTRY: u64 = 2 << 20;
const MAX_TEXTURE_ENTRY: u64 = 4 << 20;
const MAX_TEXT: usize = 80;

/// What a dab and a stroke of a brush look like. Ranges are noted in `sanitize`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrushSettings {
    pub size: f32,
    pub hardness: f32,
    pub opacity: f32,
    pub flow: f32,
    pub roundness: f32,
    pub angle: f32,
    pub spacing: f32,
    pub size_jitter: f32,
    pub flow_jitter: f32,
    pub scatter: f32,
    /// Stabiliser: "off", "rope" or "smooth" (version 2).
    #[serde(skip_serializing_if = "is_off")]
    pub stabiliser: String,
    /// 0..=1.
    #[serde(skip_serializing_if = "is_zero")]
    pub stabiliser_strength: f32,
    /// 0..=1 (version 2).
    #[serde(skip_serializing_if = "is_zero")]
    pub wet_edges: f32,
    /// How the texture picture is used (the picture itself is `BrushPreset::texture`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<TextureSettings>,
    /// The second tip's settings (its picture is `BrushPreset::dual_tip`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dual: Option<DualSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mixer: Option<MixerSettings>,
}

fn is_off(s: &str) -> bool {
    s.is_empty() || s == "off"
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// Texture settings of a brush.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextureSettings {
    /// "multiply", "subtract" or "height".
    pub mode: String,
    pub depth: f32,
    pub scale: f32,
    pub rotation: f32,
    pub invert: bool,
    pub each_dab: bool,
}

impl Default for TextureSettings {
    fn default() -> Self {
        Self {
            mode: "multiply".into(),
            depth: 0.6,
            scale: 1.0,
            rotation: 0.0,
            invert: false,
            each_dab: true,
        }
    }
}

/// Dual-tip settings of a brush.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DualSettings {
    /// "multiply", "subtract" or "overlay".
    pub mode: String,
    pub size: f32,
    pub spacing: f32,
    pub scatter: f32,
    pub hardness: f32,
}

impl Default for DualSettings {
    fn default() -> Self {
        Self {
            mode: "multiply".into(),
            size: 0.3,
            spacing: 0.5,
            scatter: 1.0,
            hardness: 0.6,
        }
    }
}

/// Mixer settings of a brush.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixerSettings {
    pub wet: f32,
    pub load: f32,
    pub mix: f32,
    pub clean: bool,
}

impl Default for MixerSettings {
    fn default() -> Self {
        Self {
            wet: 0.5,
            load: 0.7,
            mix: 0.5,
            clean: true,
        }
    }
}

/// A word from a file that must be one of `allowed`; anything else becomes the first.
fn one_of(s: &mut String, allowed: &[&str]) {
    if !allowed.contains(&s.as_str()) {
        *s = allowed[0].to_string();
    }
}

impl TextureSettings {
    pub fn sanitize(&mut self) {
        let d = Self::default();
        one_of(&mut self.mode, &["multiply", "subtract", "height"]);
        self.depth = tame(self.depth, 0.0, 1.0, d.depth);
        self.scale = tame(self.scale, 0.1, 10.0, d.scale);
        self.rotation = tame(self.rotation, -360.0, 360.0, d.rotation);
    }
}

impl DualSettings {
    pub fn sanitize(&mut self) {
        let d = Self::default();
        one_of(&mut self.mode, &["multiply", "subtract", "overlay"]);
        self.size = tame(self.size, 0.05, 2.0, d.size);
        self.spacing = tame(self.spacing, 0.05, 3.0, d.spacing);
        self.scatter = tame(self.scatter, 0.0, 4.0, d.scatter);
        self.hardness = tame(self.hardness, 0.0, 1.0, d.hardness);
    }
}

impl MixerSettings {
    pub fn sanitize(&mut self) {
        let d = Self::default();
        self.wet = tame(self.wet, 0.0, 1.0, d.wet);
        self.load = tame(self.load, 0.0, 1.0, d.load);
        self.mix = tame(self.mix, 0.0, 1.0, d.mix);
    }
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self {
            size: 24.0,
            hardness: 0.8,
            opacity: 1.0,
            flow: 1.0,
            roundness: 1.0,
            angle: 0.0,
            spacing: 0.15,
            size_jitter: 0.0,
            flow_jitter: 0.0,
            scatter: 0.0,
            stabiliser: "off".into(),
            stabiliser_strength: 0.0,
            wet_edges: 0.0,
            texture: None,
            dual: None,
            mixer: None,
        }
    }
}

fn tame(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

impl BrushSettings {
    /// Brings every value into its range; unusable numbers become the default.
    pub fn sanitize(&mut self) {
        let d = Self::default();
        self.size = tame(self.size, 1.0, 1000.0, d.size);
        self.hardness = tame(self.hardness, 0.0, 1.0, d.hardness);
        self.opacity = tame(self.opacity, 0.01, 1.0, d.opacity);
        self.flow = tame(self.flow, 0.01, 1.0, d.flow);
        self.roundness = tame(self.roundness, 0.05, 1.0, d.roundness);
        self.angle = tame(self.angle, -360.0, 360.0, d.angle);
        self.spacing = tame(self.spacing, 0.01, 3.0, d.spacing);
        self.size_jitter = tame(self.size_jitter, 0.0, 1.0, d.size_jitter);
        self.flow_jitter = tame(self.flow_jitter, 0.0, 1.0, d.flow_jitter);
        self.scatter = tame(self.scatter, 0.0, 2.0, d.scatter);
        one_of(&mut self.stabiliser, &["off", "rope", "smooth"]);
        self.stabiliser_strength = tame(self.stabiliser_strength, 0.0, 1.0, 0.0);
        self.wet_edges = tame(self.wet_edges, 0.0, 1.0, 0.0);
        if let Some(t) = &mut self.texture {
            t.sanitize();
        }
        if let Some(t) = &mut self.dual {
            t.sanitize();
        }
        if let Some(t) = &mut self.mixer {
            t.sanitize();
        }
    }

    /// Whether anything of version 2 is used.
    fn uses_v2(&self) -> bool {
        !is_off(&self.stabiliser)
            || self.wet_edges != 0.0
            || self.texture.is_some()
            || self.dual.is_some()
            || self.mixer.is_some()
    }
}

/// A dab shape: `side * side` values, 255 = full paint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TipImage {
    pub side: u32,
    pub data: Vec<u8>,
}

/// A brush texture picture: `width * height` grey values, 255 = paint passes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureImage {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BrushPreset {
    pub name: String,
    pub category: String,
    pub author: String,
    pub licence: String,
    pub settings: BrushSettings,
    pub tip: Option<TipImage>,
    /// The second tip of a dual brush (`settings.dual`); `None` = round.
    pub dual_tip: Option<TipImage>,
    /// The texture picture (`settings.texture`); a texture without one is ignored.
    pub texture: Option<TextureImage>,
}

impl BrushPreset {
    pub fn new(
        name: impl Into<String>,
        category: impl Into<String>,
        settings: BrushSettings,
    ) -> Self {
        Self {
            name: name.into(),
            category: category.into(),
            author: String::new(),
            licence: String::new(),
            settings,
            tip: None,
            dual_tip: None,
            texture: None,
        }
    }
}

/// A name or label from a file: control characters removed, trimmed, cut to a sane length.
pub fn clean_text(text: &str, fallback: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT)
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

#[derive(Serialize, Deserialize)]
struct FileRec {
    format: String,
    version: u32,
    brushes: Vec<BrushRec>,
}

#[derive(Serialize, Deserialize)]
struct BrushRec {
    name: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    licence: String,
    #[serde(default)]
    settings: BrushSettings,
    /// Index of the tip picture (`tips/<n>.png`), if the brush has one.
    #[serde(default)]
    tip: Option<usize>,
    /// Index of the second tip's picture, also in `tips/` (version 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dual_tip: Option<usize>,
    /// Index of the texture picture (`textures/<n>.png`) and its name (version 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    texture: Option<usize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    texture_name: String,
}

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Writes `brushes` to `path` (atomically).
pub fn write_brushes(path: &Path, brushes: &[BrushPreset]) -> Result<(), IoError> {
    if brushes.is_empty() || brushes.len() > MAX_BRUSHES {
        return Err(corrupt(format!(
            "a brush file holds 1 to {MAX_BRUSHES} brushes"
        )));
    }
    nvp_core::atomicfile::write_with(path, |file| write_zip(file, brushes))
}

fn write_zip(file: &mut File, brushes: &[BrushPreset]) -> Result<(), IoError> {
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut tips = Vec::new();
    let mut textures = Vec::new();
    let mut recs = Vec::new();
    let grey_png = |w: u32, h: u32, data: &[u8]| -> Result<Vec<u8>, IoError> {
        let img = image::GrayImage::from_raw(w, h, data.to_vec())
            .ok_or_else(|| corrupt("a brush picture has the wrong size"))?;
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        Ok(png)
    };
    let mut v2 = false;
    for b in brushes {
        let mut tip_index = |t: &Option<TipImage>| -> Result<Option<usize>, IoError> {
            match t {
                Some(t) => {
                    tips.push(grey_png(t.side, t.side, &t.data)?);
                    Ok(Some(tips.len() - 1))
                }
                None => Ok(None),
            }
        };
        let tip = tip_index(&b.tip)?;
        let dual_tip = tip_index(&b.dual_tip)?;
        let texture = match &b.texture {
            Some(t) => {
                textures.push(grey_png(t.width, t.height, &t.data)?);
                Some(textures.len() - 1)
            }
            None => None,
        };
        v2 |= b.settings.uses_v2() || dual_tip.is_some() || texture.is_some();
        recs.push(BrushRec {
            name: b.name.clone(),
            category: b.category.clone(),
            author: b.author.clone(),
            licence: b.licence.clone(),
            settings: b.settings.clone(),
            tip,
            dual_tip,
            texture,
            texture_name: b
                .texture
                .as_ref()
                .map(|t| t.name.clone())
                .unwrap_or_default(),
        });
    }
    let file = FileRec {
        format: FORMAT.into(),
        version: if v2 { VERSION } else { 1 },
        brushes: recs,
    };
    zip.start_file("brushes.json", options)?;
    zip.write_all(
        &serde_json::to_vec_pretty(&file).map_err(|e| corrupt(format!("cannot encode: {e}")))?,
    )?;
    for (i, png) in tips.iter().enumerate() {
        zip.start_file(format!("tips/{i}.png"), options)?;
        zip.write_all(png)?;
    }
    for (i, png) in textures.iter().enumerate() {
        zip.start_file(format!("textures/{i}.png"), options)?;
        zip.write_all(png)?;
    }
    zip.finish()?.flush()?;
    Ok(())
}

fn read_entry<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    max: u64,
) -> Result<Vec<u8>, IoError> {
    let entry = zip
        .by_name(name)
        .map_err(|_| corrupt(format!("{name} is missing")))?;
    if entry.size() > max {
        return Err(corrupt(format!("{name} is unreasonably large")));
    }
    let mut bytes = Vec::new();
    entry.take(max).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Reads a `.nvpbrush` file. Everything in it is checked and brought into range.
pub fn read_brushes(path: &Path) -> Result<Vec<BrushPreset>, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(corrupt("the brush file is too large"));
    }
    let mut zip = ZipArchive::new(File::open(path)?)
        .map_err(|_| corrupt("not a Norse Vecpixel brush file"))?;
    let json = read_entry(&mut zip, "brushes.json", MAX_JSON)?;
    let file: FileRec = serde_json::from_slice(&json)
        .map_err(|e| corrupt(format!("the brush list is damaged: {e}")))?;
    if file.format != FORMAT {
        return Err(corrupt("not a Norse Vecpixel brush file"));
    }
    if file.version > VERSION {
        return Err(corrupt(format!(
            "this brush file is from a newer version of the program (format {})",
            file.version
        )));
    }
    if file.brushes.is_empty() || file.brushes.len() > MAX_BRUSHES {
        return Err(corrupt(format!(
            "a brush file holds 1 to {MAX_BRUSHES} brushes"
        )));
    }
    let mut out = Vec::new();
    for rec in file.brushes {
        let mut settings = rec.settings;
        settings.sanitize();
        // A tip that cannot be read costs that brush its tip, not the whole file.
        let mut tip_at = |n: Option<usize>| {
            n.filter(|n| *n < 2 * MAX_BRUSHES)
                .and_then(|n| read_entry(&mut zip, &format!("tips/{n}.png"), MAX_TIP_ENTRY).ok())
                .and_then(|png| decode_tip(&png))
        };
        let tip = tip_at(rec.tip);
        let dual_tip = tip_at(rec.dual_tip).filter(|_| settings.dual.is_some());
        let texture = rec
            .texture
            .filter(|n| *n < MAX_BRUSHES && settings.texture.is_some())
            .and_then(|n| {
                read_entry(&mut zip, &format!("textures/{n}.png"), MAX_TEXTURE_ENTRY).ok()
            })
            .and_then(|png| decode_texture(&png, &rec.texture_name));
        // A texture setting without a readable picture means nothing: drop it.
        if texture.is_none() {
            settings.texture = None;
        }
        out.push(BrushPreset {
            name: clean_text(&rec.name, "Imported brush"),
            category: clean_text(&rec.category, ""),
            author: clean_text(&rec.author, ""),
            licence: clean_text(&rec.licence, ""),
            settings,
            tip,
            dual_tip,
            texture,
        });
    }
    Ok(out)
}

/// A stored tip picture: greyscale PNG, white = paint, at most `MAX_TIP_SIDE` square.
fn decode_tip(png: &[u8]) -> Option<TipImage> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_TIP_SIDE);
    limits.max_image_height = Some(MAX_TIP_SIDE);
    limits.max_alloc = Some(16 << 20);
    reader.limits(limits);
    let img = reader.decode().ok()?.into_luma8();
    (img.width() == img.height() && img.width() >= 2).then(|| TipImage {
        side: img.width(),
        data: img.into_raw(),
    })
}

/// A stored texture picture: greyscale PNG, at most `MAX_TEXTURE_SIDE` on each side.
fn decode_texture(png: &[u8], name: &str) -> Option<TextureImage> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_SIDE);
    limits.max_image_height = Some(MAX_TEXTURE_SIDE);
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    let img = reader.decode().ok()?.into_luma8();
    (img.width() >= 1 && img.height() >= 1).then(|| TextureImage {
        name: clean_text(name, "Texture"),
        width: img.width(),
        height: img.height(),
        data: img.into_raw(),
    })
}

/// Makes a tip from an ordinary picture (`rgba` is `width * height * 4` bytes): where the
/// picture has transparency, its alpha is the shape; otherwise dark is paint and light is not.
/// The result is square (the picture is stretched to fit) and at most `MAX_TIP_SIDE`.
pub fn tip_from_picture(width: u32, height: u32, rgba: &[u8]) -> Option<TipImage> {
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return None;
    }
    let has_alpha = rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255);
    let grey: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            if has_alpha {
                p[3]
            } else {
                let l = (u32::from(p[0]) * 2126 + u32::from(p[1]) * 7152 + u32::from(p[2]) * 722)
                    / 10_000;
                255 - l.min(255) as u8
            }
        })
        .collect();
    let img = image::GrayImage::from_raw(width, height, grey)?;
    let side = width.max(height).clamp(2, MAX_TIP_SIDE);
    let img = if (width, height) == (side, side) {
        img
    } else {
        image::imageops::resize(&img, side, side, image::imageops::FilterType::Triangle)
    };
    Some(TipImage {
        side,
        data: img.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nvp-brush-test-{}-{name}", std::process::id()))
    }

    fn sample() -> Vec<BrushPreset> {
        let mut chalk = BrushPreset::new(
            "Chalk",
            "Textures",
            BrushSettings {
                size: 40.0,
                hardness: 0.3,
                spacing: 0.4,
                scatter: 0.2,
                ..Default::default()
            },
        );
        chalk.author = "Author".into();
        chalk.licence = "CC0".into();
        chalk.tip = Some(TipImage {
            side: 8,
            data: (0..64).map(|i| (i * 4) as u8).collect(),
        });
        vec![
            BrushPreset::new("Plain", "Basic", BrushSettings::default()),
            chalk,
        ]
    }

    #[test]
    fn brushes_round_trip_through_a_file() {
        let path = temp("round.nvpbrush");
        let brushes = sample();
        write_brushes(&path, &brushes).unwrap();
        let back = read_brushes(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back, brushes);
    }

    #[test]
    fn numbers_and_text_from_a_file_are_tamed() {
        let mut s = BrushSettings {
            size: f32::NAN,
            hardness: 50.0,
            opacity: -3.0,
            flow: 0.0,
            roundness: 0.0,
            angle: f32::INFINITY,
            spacing: 1e9,
            size_jitter: 9.0,
            flow_jitter: -1.0,
            scatter: 99.0,
            ..BrushSettings::default()
        };
        s.sanitize();
        let d = BrushSettings::default();
        assert_eq!(s.size, d.size);
        assert_eq!(s.hardness, 1.0);
        assert_eq!(s.opacity, 0.01);
        assert_eq!(s.flow, 0.01);
        assert_eq!(s.roundness, 0.05);
        assert_eq!(s.angle, d.angle);
        assert_eq!(
            (s.spacing, s.size_jitter, s.flow_jitter, s.scatter),
            (3.0, 1.0, 0.0, 2.0)
        );
        assert_eq!(clean_text("  a\u{0}b\nc  ", "x"), "abc");
        assert_eq!(clean_text("\u{7}  ", "fallback"), "fallback");
        assert_eq!(clean_text(&"é".repeat(500), "x").chars().count(), MAX_TEXT);
    }

    fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn hostile_and_damaged_files_are_errors_not_crashes() {
        let path = temp("bad.nvpbrush");
        std::fs::write(&path, b"not a zip").unwrap();
        assert!(read_brushes(&path).is_err());
        zip_with(&path, &[("other.txt", b"x")]);
        assert!(read_brushes(&path).is_err(), "no brushes.json");
        zip_with(&path, &[("brushes.json", b"{ nope")]);
        assert!(read_brushes(&path).is_err());
        zip_with(
            &path,
            &[(
                "brushes.json",
                br#"{"format":"other","version":1,"brushes":[]}"#,
            )],
        );
        assert!(read_brushes(&path).is_err(), "wrong format");
        zip_with(
            &path,
            &[(
                "brushes.json",
                br#"{"format":"nvpbrush","version":99,"brushes":[{"name":"x"}]}"#,
            )],
        );
        assert!(
            read_brushes(&path)
                .unwrap_err()
                .to_string()
                .contains("newer")
        );
        zip_with(
            &path,
            &[(
                "brushes.json",
                br#"{"format":"nvpbrush","version":1,"brushes":[]}"#,
            )],
        );
        assert!(read_brushes(&path).is_err(), "empty list");

        // Wild numbers and a tip that is not a picture: the brush survives without the tip.
        zip_with(
            &path,
            &[
                (
                    "brushes.json",
                    br#"{"format":"nvpbrush","version":1,"brushes":[{"name":"  \u0007Wild ","settings":{"size":1e30,"spacing":-4},"tip":0}]}"#,
                ),
                ("tips/0.png", b"garbage"),
            ],
        );
        let b = read_brushes(&path).unwrap();
        assert_eq!(b[0].name, "Wild");
        assert_eq!(b[0].settings.size, 1000.0);
        assert_eq!(b[0].settings.spacing, 0.01);
        assert!(b[0].tip.is_none());

        // A path-like tip index cannot reach anything: only `tips/<number>.png` is ever read.
        zip_with(
            &path,
            &[(
                "brushes.json",
                br#"{"format":"nvpbrush","version":1,"brushes":[{"name":"x","tip":123456789}]}"#,
            )],
        );
        assert!(read_brushes(&path).unwrap()[0].tip.is_none());

        // Too many brushes.
        let many = format!(
            r#"{{"format":"nvpbrush","version":1,"brushes":[{}]}}"#,
            vec![r#"{"name":"b"}"#; MAX_BRUSHES + 1].join(",")
        );
        zip_with(&path, &[("brushes.json", many.as_bytes())]);
        assert!(read_brushes(&path).is_err());
        std::fs::remove_file(&path).ok();
        assert!(read_brushes(&temp("absent.nvpbrush")).is_err());
    }

    fn engine_v2_brush() -> BrushPreset {
        let mut b = BrushPreset::new(
            "Watery",
            "Wet",
            BrushSettings {
                stabiliser: "rope".into(),
                stabiliser_strength: 0.4,
                wet_edges: 0.7,
                texture: Some(TextureSettings {
                    mode: "height".into(),
                    depth: 0.8,
                    scale: 2.5,
                    rotation: 30.0,
                    invert: true,
                    each_dab: false,
                }),
                dual: Some(DualSettings {
                    mode: "overlay".into(),
                    ..DualSettings::default()
                }),
                mixer: Some(MixerSettings {
                    wet: 0.2,
                    load: 0.9,
                    mix: 0.4,
                    clean: false,
                }),
                ..BrushSettings::default()
            },
        );
        b.tip = Some(TipImage {
            side: 4,
            data: (0..16).map(|i| (i * 16) as u8).collect(),
        });
        b.dual_tip = Some(TipImage {
            side: 2,
            data: vec![255, 0, 0, 255],
        });
        b.texture = Some(TextureImage {
            name: "Paper".into(),
            width: 3,
            height: 2,
            data: vec![0, 50, 100, 150, 200, 250],
        });
        b
    }

    fn version_of(path: &Path) -> u32 {
        let mut zip = ZipArchive::new(File::open(path).unwrap()).unwrap();
        let json = read_entry(&mut zip, "brushes.json", MAX_JSON).unwrap();
        serde_json::from_slice::<FileRec>(&json).unwrap().version
    }

    #[test]
    fn engine_v2_brushes_round_trip_and_plain_ones_stay_version_1() {
        let path = temp("v2.nvpbrush");
        let brushes = vec![engine_v2_brush(), sample().remove(1)];
        write_brushes(&path, &brushes).unwrap();
        assert_eq!(version_of(&path), 2);
        let back = read_brushes(&path).unwrap();
        assert_eq!(back, brushes);
        // Brushes without anything new are written as version 1 for older programs.
        write_brushes(&path, &sample()).unwrap();
        assert_eq!(version_of(&path), 1);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn hostile_engine_v2_values_are_tamed_and_bad_pictures_dropped() {
        let path = temp("badv2.nvpbrush");
        let json = br#"{"format":"nvpbrush","version":2,"brushes":[{"name":"x",
            "settings":{"stabiliser":"../../etc","stabiliser_strength":1e9,"wet_edges":-5,
              "texture":{"mode":"evil","depth":"NaN","scale":1e30,"rotation":-1e9},
              "dual":{"mode":"x","size":0,"spacing":99,"scatter":-1,"hardness":7},
              "mixer":{"wet":3,"load":-2,"mix":1e40}},
            "dual_tip":0,"texture":0,"texture_name":"\u0007Grain"}]}"#;
        // A string where a number belongs makes the list unreadable: an error, not a crash.
        zip_with(&path, &[("brushes.json", json)]);
        assert!(read_brushes(&path).is_err());
        let json = br#"{"format":"nvpbrush","version":2,"brushes":[{"name":"x",
            "settings":{"stabiliser":"../../etc","stabiliser_strength":1e9,"wet_edges":-5,
              "texture":{"mode":"evil","depth":-1,"scale":1e30,"rotation":-1e9},
              "dual":{"mode":"x","size":0,"spacing":99,"scatter":-1,"hardness":7},
              "mixer":{"wet":3,"load":-2,"mix":1e30}},
            "dual_tip":0,"texture":0,"texture_name":"\u0007Grain"}]}"#;
        let mut tex = Vec::new();
        image::GrayImage::from_pixel(5, 3, image::Luma([90]))
            .write_to(&mut std::io::Cursor::new(&mut tex), image::ImageFormat::Png)
            .unwrap();
        zip_with(
            &path,
            &[
                ("brushes.json", json),
                ("tips/0.png", b"not a png"),
                ("textures/0.png", &tex),
            ],
        );
        let b = read_brushes(&path).unwrap().remove(0);
        let s = &b.settings;
        assert_eq!((s.stabiliser.as_str(), s.stabiliser_strength), ("off", 1.0));
        assert_eq!(s.wet_edges, 0.0);
        let t = s.texture.as_ref().unwrap();
        assert_eq!(
            (t.mode.as_str(), t.depth, t.scale, t.rotation),
            ("multiply", 0.0, 10.0, -360.0)
        );
        let d = s.dual.as_ref().unwrap();
        assert_eq!(
            (d.mode.as_str(), d.size, d.spacing, d.scatter, d.hardness),
            ("multiply", 0.05, 3.0, 0.0, 1.0)
        );
        let m = s.mixer.as_ref().unwrap();
        assert_eq!((m.wet, m.load, m.mix), (1.0, 0.0, 1.0));
        assert!(b.dual_tip.is_none(), "garbage tip dropped");
        let t = b.texture.unwrap();
        assert_eq!((t.name.as_str(), t.width, t.height), ("Grain", 5, 3));

        // A texture setting whose picture is missing or too big is dropped with it.
        let mut big = Vec::new();
        image::GrayImage::from_pixel(MAX_TEXTURE_SIDE + 1, 2, image::Luma([90]))
            .write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png)
            .unwrap();
        let json = br#"{"format":"nvpbrush","version":2,"brushes":[
            {"name":"a","settings":{"texture":{}},"texture":0},
            {"name":"b","settings":{"texture":{}},"texture":7},
            {"name":"c","settings":{},"texture":0}]}"#;
        zip_with(&path, &[("brushes.json", json), ("textures/0.png", &big)]);
        let b = read_brushes(&path).unwrap();
        std::fs::remove_file(&path).ok();
        for x in &b {
            assert!(
                x.texture.is_none() && x.settings.texture.is_none(),
                "{}",
                x.name
            );
        }
    }

    #[test]
    fn oversized_tips_are_dropped() {
        let path = temp("bigtip.nvpbrush");
        let big =
            image::GrayImage::from_pixel(MAX_TIP_SIDE + 1, MAX_TIP_SIDE + 1, image::Luma([255]));
        let mut png = Vec::new();
        big.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let nonsquare = image::GrayImage::from_pixel(8, 4, image::Luma([255]));
        let mut png2 = Vec::new();
        nonsquare
            .write_to(
                &mut std::io::Cursor::new(&mut png2),
                image::ImageFormat::Png,
            )
            .unwrap();
        zip_with(
            &path,
            &[
                ("brushes.json", br#"{"format":"nvpbrush","version":1,"brushes":[{"name":"a","tip":0},{"name":"b","tip":1}]}"#),
                ("tips/0.png", &png),
                ("tips/1.png", &png2),
            ],
        );
        let b = read_brushes(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(b[0].tip.is_none(), "too big");
        assert!(b[1].tip.is_none(), "not square");
    }

    #[test]
    fn tips_from_pictures_use_alpha_or_darkness() {
        // Opaque picture: dark = paint.
        let mut px = Vec::new();
        for v in [0u8, 255] {
            px.extend_from_slice(&[v, v, v, 255]);
        }
        px.extend_from_slice(&[0, 0, 0, 255, 255, 255, 255, 255]);
        let tip = tip_from_picture(2, 2, &px).unwrap();
        assert_eq!(tip.data, vec![255, 0, 255, 0]);
        // With transparency, alpha is the shape whatever the colour.
        let px = [
            200, 10, 10, 255, 200, 10, 10, 0, 200, 10, 10, 128, 200, 10, 10, 0,
        ];
        assert_eq!(
            tip_from_picture(2, 2, &px).unwrap().data,
            vec![255, 0, 128, 0]
        );
        // Non-square pictures are stretched to a square; wrong data is refused.
        let wide = vec![0u8; 8 * 2 * 4];
        let t = tip_from_picture(8, 2, &wide).unwrap();
        assert_eq!((t.side, t.data.len()), (8, 64));
        assert!(tip_from_picture(2, 2, &[0; 3]).is_none());
        assert!(tip_from_picture(0, 2, &[]).is_none());
    }
}
