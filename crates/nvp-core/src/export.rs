//! What a document exports and how: presets (format, scale, quality, background), slices (named
//! rectangles on the canvas) and which presets go with which source (slices, pages, the whole
//! picture, the selected layers). It is saved with the document so a project keeps its export
//! setup. The writing itself is done by the UI and `nvp-io`; this module only holds and cleans
//! the settings.

use crate::document::{DocError, Document};
use crate::history::Command;

pub const MAX_SLICES: usize = 200;
pub const MAX_PRESETS: usize = 30;
pub const MAX_NAME: usize = 64;
pub const MIN_SCALE: f32 = 0.05;
pub const MAX_SCALE: f32 = 16.0;
/// The biggest side of an exported picture.
pub const MAX_OUTPUT_SIDE: u32 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutFormat {
    Png,
    Jpeg,
    WebP,
    Tiff,
    Svg,
    Pdf,
}

impl OutFormat {
    pub const ALL: [OutFormat; 6] = [
        OutFormat::Png,
        OutFormat::Jpeg,
        OutFormat::WebP,
        OutFormat::Tiff,
        OutFormat::Svg,
        OutFormat::Pdf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OutFormat::Png => "PNG",
            OutFormat::Jpeg => "JPEG",
            OutFormat::WebP => "WebP",
            OutFormat::Tiff => "TIFF",
            OutFormat::Svg => "SVG",
            OutFormat::Pdf => "PDF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            OutFormat::Png => "png",
            OutFormat::Jpeg => "jpg",
            OutFormat::WebP => "webp",
            OutFormat::Tiff => "tif",
            OutFormat::Svg => "svg",
            OutFormat::Pdf => "pdf",
        }
    }

    /// Pictures made of pixels (the others are written as drawings and only for whole pages).
    pub fn is_raster(self) -> bool {
        !matches!(self, OutFormat::Svg | OutFormat::Pdf)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportPreset {
    pub id: u32,
    pub name: String,
    pub format: OutFormat,
    /// Size of the picture relative to the canvas, `MIN_SCALE..=MAX_SCALE`.
    pub scale: f32,
    /// 1..=100; JPEG only.
    pub jpeg_quality: u8,
    /// Colour profile by its label ("sRGB", "Display P3", "Adobe RGB"); the UI maps it.
    pub profile: String,
    /// A colour put behind transparent areas; `None` keeps the transparency (JPEG gets white).
    pub background: Option<[u8; 3]>,
    /// Added to the file name, for example `@2x`: letters, digits and `@ _ - .` only.
    pub suffix: String,
}

impl ExportPreset {
    pub fn new(id: u32, name: &str, format: OutFormat, scale: f32, suffix: &str) -> Self {
        Self {
            id,
            name: name.to_string(),
            format,
            scale,
            jpeg_quality: 90,
            profile: "sRGB".to_string(),
            background: None,
            suffix: suffix.to_string(),
        }
    }
}

/// A named rectangle of the canvas to save as its own picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// The presets this slice is saved with.
    pub presets: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportSetup {
    pub presets: Vec<ExportPreset>,
    pub slices: Vec<Slice>,
    /// Presets used for every page (artboard).
    pub pages: Vec<u32>,
    /// Presets used for the whole picture.
    pub whole: Vec<u32>,
    /// Presets used for each selected layer or group.
    pub layers: Vec<u32>,
    /// How files are named: `{doc}`, `{name}` (the slice, page or layer) and `{suffix}` of the
    /// preset; the extension is added.
    pub template: String,
    /// The folder last used.
    pub folder: String,
    /// Ids are never reused within a setup.
    next_id: u32,
}

pub const DEFAULT_TEMPLATE: &str = "{name}{suffix}";

impl Default for ExportSetup {
    fn default() -> Self {
        Self {
            presets: vec![
                ExportPreset::new(1, "PNG", OutFormat::Png, 1.0, ""),
                ExportPreset::new(2, "PNG 2x", OutFormat::Png, 2.0, "@2x"),
                ExportPreset::new(3, "JPEG", OutFormat::Jpeg, 1.0, ""),
            ],
            slices: Vec::new(),
            pages: vec![1],
            whole: vec![1],
            layers: vec![1],
            template: DEFAULT_TEMPLATE.to_string(),
            folder: String::new(),
            next_id: 4,
        }
    }
}

/// A name that is safe in a file name: no path separators or control characters, not empty.
pub fn clean_name(s: &str, fallback: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .take(MAX_NAME)
        .collect();
    let t = t.trim().trim_matches('.').trim().to_string();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t
    }
}

impl ExportSetup {
    pub fn preset(&self, id: u32) -> Option<&ExportPreset> {
        self.presets.iter().find(|p| p.id == id)
    }

    pub fn slice(&self, id: u32) -> Option<&Slice> {
        self.slices.iter().find(|s| s.id == id)
    }

    /// Adds a preset and returns its id (`None` at the limit).
    pub fn add_preset(&mut self, mut p: ExportPreset) -> Option<u32> {
        if self.presets.len() >= MAX_PRESETS {
            return None;
        }
        p.id = self.next_id;
        // Ids are never reused: once the last one is taken nothing more is added.
        self.next_id = self.next_id.checked_add(1)?;
        let id = p.id;
        self.presets.push(p);
        Some(id)
    }

    /// Adds a slice and returns its id (`None` at the limit).
    pub fn add_slice(&mut self, name: &str, x: i32, y: i32, w: u32, h: u32) -> Option<u32> {
        if self.slices.len() >= MAX_SLICES {
            return None;
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1)?;
        let first = self.pages.first().copied().into_iter().collect();
        self.slices.push(Slice {
            id,
            name: name.to_string(),
            x,
            y,
            width: w,
            height: h,
            presets: first,
        });
        Some(id)
    }

    /// Removes a preset everywhere.
    pub fn remove_preset(&mut self, id: u32) {
        self.presets.retain(|p| p.id != id);
        self.pages.retain(|p| *p != id);
        self.whole.retain(|p| *p != id);
        self.layers.retain(|p| *p != id);
        for s in &mut self.slices {
            s.presets.retain(|p| *p != id);
        }
    }

    /// Repairs a setup from a file or from editing: limits, safe names, known preset ids.
    pub fn sanitize(&mut self) {
        self.presets.truncate(MAX_PRESETS);
        let mut seen = std::collections::HashSet::new();
        self.presets.retain(|p| seen.insert(p.id));
        for p in &mut self.presets {
            p.name = clean_name(&p.name, "Preset");
            p.scale = if p.scale.is_finite() {
                p.scale.clamp(MIN_SCALE, MAX_SCALE)
            } else {
                1.0
            };
            p.jpeg_quality = p.jpeg_quality.clamp(1, 100);
            if !matches!(p.profile.as_str(), "sRGB" | "Display P3" | "Adobe RGB") {
                p.profile = "sRGB".into();
            }
            p.suffix = p
                .suffix
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '_' | '-' | '.'))
                .take(16)
                .collect();
        }
        self.slices.truncate(MAX_SLICES);
        let mut seen = std::collections::HashSet::new();
        self.slices.retain(|s| seen.insert(s.id));
        let known: std::collections::HashSet<u32> = self.presets.iter().map(|p| p.id).collect();
        for s in &mut self.slices {
            s.name = clean_name(&s.name, "Slice");
            s.width = s.width.clamp(1, MAX_OUTPUT_SIDE);
            s.height = s.height.clamp(1, MAX_OUTPUT_SIDE);
            s.x = s.x.clamp(-1_000_000, 1_000_000);
            s.y = s.y.clamp(-1_000_000, 1_000_000);
            s.presets.retain(|p| known.contains(p));
            s.presets.dedup();
        }
        for list in [&mut self.pages, &mut self.whole, &mut self.layers] {
            list.retain(|p| known.contains(p));
            list.dedup();
        }
        if self.template.trim().is_empty() || self.template.chars().count() > 100 {
            self.template = DEFAULT_TEMPLATE.to_string();
        }
        self.template = self.template.chars().filter(|c| !c.is_control()).collect();
        self.folder = self
            .folder
            .chars()
            .filter(|c| !c.is_control())
            .take(1000)
            .collect();
        let max = self
            .presets
            .iter()
            .map(|p| p.id)
            .chain(self.slices.iter().map(|s| s.id))
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(max.saturating_add(1));
    }

    /// The file name (without extension) for `name` made with preset `p`.
    pub fn file_stem(&self, doc: &str, name: &str, p: &ExportPreset) -> String {
        let t = self
            .template
            .replace("{doc}", &clean_name(doc, "document"))
            .replace("{name}", &clean_name(name, "export"))
            .replace("{suffix}", &p.suffix);
        clean_name(&t, "export")
    }

    /// The raw counter, for saving.
    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    /// Sets the id counter (when loading) and cleans the setup.
    pub fn with_next_id(mut self, next_id: u32) -> Self {
        self.next_id = next_id;
        self.sanitize();
        self
    }
}

impl Document {
    pub fn export_setup(&self) -> &ExportSetup {
        &self.export
    }

    /// Replaces the export setup (cleaned); counts as a change of the document.
    pub fn set_export_setup(&mut self, mut setup: ExportSetup) -> ExportSetup {
        setup.sanitize();
        self.revision += 1;
        std::mem::replace(&mut self.export, setup)
    }
}

/// Swaps in a new export setup: one undo step.
pub struct SetExportSetup {
    new: ExportSetup,
    old: Option<ExportSetup>,
}

impl SetExportSetup {
    pub fn new(new: ExportSetup) -> Self {
        Self { new, old: None }
    }
}

impl Command for SetExportSetup {
    fn label(&self) -> &str {
        "Change export settings"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_export_setup(self.new.clone()));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_export_setup(old);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_possible_id_from_a_file_does_not_overflow() {
        let mut s = ExportSetup::default();
        s.slices.push(Slice {
            id: u32::MAX,
            name: "x".into(),
            x: 0,
            y: 0,
            width: 10,
            height: 10,
            presets: Vec::new(),
        });
        s.sanitize();
        assert_eq!(s.next_id, u32::MAX);
        // No id is left to give: adding refuses instead of wrapping round.
        assert_eq!(s.add_slice("y", 0, 0, 5, 5), None);
    }

    #[test]
    fn names_are_made_safe_and_the_template_fills_in() {
        assert_eq!(clean_name("../etc/passwd", "x"), "_etc_passwd");
        assert_eq!(clean_name("  ..  ", "fallback"), "fallback");
        let s = ExportSetup::default();
        let p = s.preset(2).unwrap();
        assert_eq!(s.file_stem("My doc", "Logo/1", p), "Logo_1@2x");
        let mut t = s.clone();
        t.template = "{doc}-{name}{suffix}".into();
        assert_eq!(t.file_stem("a", "b", p), "a-b@2x");
    }

    #[test]
    fn sanitize_repairs_hostile_setups() {
        let mut s = ExportSetup::default();
        s.presets[0].scale = f32::NAN;
        s.presets[1].scale = 1e9;
        s.presets[2].suffix = "../x y".into();
        s.presets[2].profile = "nonsense".into();
        let id = s.add_slice("a/b", 0, 0, 0, 5).unwrap();
        s.slices[0].presets = vec![1, 99, 1];
        s.pages = vec![42];
        s.template = String::new();
        s.sanitize();
        assert_eq!(s.presets[0].scale, 1.0);
        assert_eq!(s.presets[1].scale, MAX_SCALE);
        assert_eq!(s.presets[2].suffix, "..xy");
        assert_eq!(s.presets[2].profile, "sRGB");
        assert_eq!(s.slice(id).unwrap().name, "a_b");
        assert_eq!(s.slice(id).unwrap().width, 1);
        assert_eq!(s.slice(id).unwrap().presets, vec![1]);
        assert!(s.pages.is_empty());
        assert_eq!(s.template, DEFAULT_TEMPLATE);
    }

    #[test]
    fn removing_a_preset_takes_it_off_every_source_and_ids_are_not_reused() {
        let mut s = ExportSetup::default();
        let slice = s.add_slice("s", 0, 0, 10, 10).unwrap();
        s.slices[0].presets = vec![1, 2];
        s.remove_preset(2);
        assert_eq!(s.slice(slice).unwrap().presets, vec![1]);
        let new = s
            .add_preset(ExportPreset::new(0, "x", OutFormat::WebP, 1.0, ""))
            .unwrap();
        assert!(new > slice, "ids keep counting up");
    }

    #[test]
    fn the_command_swaps_and_undoes() {
        let mut doc = Document::new(10, 10, 72.0);
        let mut s = doc.export_setup().clone();
        s.add_slice("hero", 1, 2, 3, 4);
        let mut h = crate::History::new();
        h.execute(Box::new(SetExportSetup::new(s)), &mut doc)
            .unwrap();
        assert_eq!(doc.export_setup().slices.len(), 1);
        h.undo(&mut doc).unwrap();
        assert!(doc.export_setup().slices.is_empty());
    }
}
