//! Data merge: a table of records fills `{Column}` placeholders in text and the picture frames
//! whose layer name is `{Column}` (the column holds a picture file); one record at a time is
//! previewed in a new tab, and every record can be exported as its own PDF or PNG, or all as one
//! multi-page PDF.
//!
//! The document itself is never changed: each record is made in a copy
//! (`apply_record`), so a thousand records cost a thousand light copies (pixel tiles are shared
//! until text is drawn again).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nvp_core::{Command, DataSource, Document, LayerId, SetImageFrame, SetText, TiledImage};
use nvp_text::FontLibrary;

use crate::app::Ui;

/// What the merge export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeFormat {
    Pdf,
    Png,
}

/// One merge export.
#[derive(Clone, Debug)]
pub struct MergeExport {
    /// A folder for one file per record, or the file for a single PDF.
    pub target: PathBuf,
    pub format: MergeFormat,
    /// One multi-page PDF instead of a file per record (PDF only).
    pub single_pdf: bool,
    /// First and last record to write, counting from 1 (inclusive; 0 = no limit).
    pub first: usize,
    pub last: usize,
    /// File names of one file per record: `{n}` is the record number, `{Column}` a value.
    pub template: String,
    pub overwrite: bool,
}

impl Default for MergeExport {
    fn default() -> Self {
        Self {
            target: PathBuf::new(),
            format: MergeFormat::Pdf,
            single_pdf: false,
            first: 1,
            last: 0,
            template: "{n}".into(),
            overwrite: false,
        }
    }
}

/// What a merge export did.
#[derive(Clone, Debug, Default)]
pub struct MergeReport {
    pub records: usize,
    pub files: Vec<PathBuf>,
    pub notes: Vec<String>,
    pub millis: u128,
}

/// The state of the data merge window and the loaded data.
#[derive(Default)]
pub struct MergeState {
    pub open: bool,
    pub source: Option<Arc<DataSource>>,
    pub path: Option<PathBuf>,
    /// The record shown by the preview (counting from 0).
    pub record: usize,
    pub export: MergeExport,
    pub status: Option<String>,
}

/// Most pictures a record may load (a merge document names few frames; this stops a hostile
/// document with thousands).
const MAX_PICTURES_PER_RECORD: usize = 200;

/// Whether the text of `s` is exactly one placeholder (a picture frame's layer name).
fn whole_placeholder(s: &str) -> Option<String> {
    let t = s.trim();
    let ph = nvp_core::placeholders(t);
    match ph.as_slice() {
        [(r, name)] if r.start == 0 && r.end == t.len() => Some(name.clone()),
        _ => None,
    }
}

/// Fills record `rec` of `src` into `doc`: placeholders in text (the look of each placeholder is
/// kept, the pictures drawn again) and pictures into the frames named `{Column}`. `base` is the
/// folder relative picture paths are read from; `allow` decides whether a picture file may be
/// read at all. What could not be filled is added to `notes`.
pub fn apply_record(
    doc: &mut Document,
    lib: &FontLibrary,
    src: &DataSource,
    rec: usize,
    base: Option<&Path>,
    allow: &dyn Fn(&Path) -> Result<PathBuf, String>,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    if rec >= src.records.len() {
        return Err(format!(
            "There is no record {} (the data has {})",
            rec + 1,
            src.records.len()
        ));
    }
    let mut note = |s: String| {
        if !notes.contains(&s) {
            notes.push(s);
        }
    };
    // Text first: every story that has placeholders.
    let heads: Vec<LayerId> = doc
        .walk()
        .into_iter()
        .filter(|&id| {
            doc.chain_of(id).first() == Some(&id)
                && doc.text(id).is_some_and(|t| t.text.contains('{'))
        })
        .collect();
    for id in heads {
        let Some(old) = doc.text(id).cloned() else {
            continue;
        };
        let found = nvp_core::placeholders(&old.text);
        if found.is_empty() {
            continue;
        }
        let mut new = old.clone();
        for (range, name) in found.iter().rev() {
            match src.value(rec, name) {
                Some(v) => {
                    new.replace_range(range.clone(), v);
                }
                None => note(format!("The data has no column \"{name}\"")),
            }
        }
        if new == old {
            continue;
        }
        let ids = doc.chain_of(id);
        let (frames, _) = doc.chain_frames(id);
        let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
        let shown = doc.rendered_text(id, &new);
        let pictures = nvp_text::render_all(lib, &shown, &refs).map_err(|e| e.to_string())?;
        for (lid, r) in ids.into_iter().zip(pictures) {
            let mut img = TiledImage::new(r.width, r.height);
            img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
            let t = doc
                .layer(lid)
                .map_or(nvp_core::Transform::IDENTITY, |l| l.transform);
            SetText::edit(lid, new.clone(), img, t)
                .apply(doc)
                .map_err(|e| e.to_string())?;
        }
    }
    // Pictures: frames whose layer name is one placeholder.
    let mut loaded = 0;
    let frames: Vec<(LayerId, String)> = doc
        .walk()
        .into_iter()
        .filter(|&id| doc.imageframe(id).is_some())
        .filter_map(|id| {
            let name = doc.layer(id)?.name.clone();
            whole_placeholder(&name).map(|c| (id, c))
        })
        .collect();
    for (id, column) in frames {
        let Some(value) = src.value(rec, &column) else {
            note(format!(
                "The data has no column \"{column}\" (picture frame)"
            ));
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            note(format!(
                "Record {} has no picture in \"{column}\": the frame stays as it is",
                rec + 1
            ));
            continue;
        }
        loaded += 1;
        if loaded > MAX_PICTURES_PER_RECORD {
            note("Too many picture frames in one record: the rest are left empty".into());
            break;
        }
        let mut path = PathBuf::from(value);
        if path.is_relative() {
            match base {
                Some(b) => path = b.join(path),
                None => {
                    note(format!(
                        "\"{value}\" is a relative path and the data file's folder is unknown"
                    ));
                    continue;
                }
            }
        }
        let path = match allow(&path) {
            Ok(p) => p,
            Err(e) => {
                note(e);
                continue;
            }
        };
        let img = match crate::guardio::read("import.image", &path, || nvp_io::read_image(&path)) {
            Ok(i) => i,
            Err(e) => {
                note(format!("Cannot read the picture \"{value}\": {e}"));
                continue;
            }
        };
        let (Some(mut data), Some(t)) = (
            doc.imageframe(id).cloned(),
            doc.layer(id).map(|l| l.transform),
        ) else {
            continue;
        };
        let mut tiled = TiledImage::new(img.width, img.height);
        tiled.blit_rgba8(0, 0, img.width, img.height, &img.data);
        data.picture = Some(Arc::new(tiled));
        data.zoom = 1.0;
        data.offset = (0.0, 0.0);
        data.sanitize();
        let pixels = nvp_raster::render_image_frame(&data);
        SetImageFrame::edit(id, "Merge picture", data, pixels, t)
            .apply(doc)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The file name for record `rec` (0-based) from a template: `{n}` is the number, padded to the
/// width of the record count; `{Column}` is a value; the result is a safe single name.
pub fn record_name(template: &str, src: &DataSource, rec: usize) -> String {
    let width = src.records.len().max(1).to_string().len();
    let n = format!("{:0width$}", rec + 1, width = width);
    let mut out = String::new();
    let mut last = 0;
    let t = if template.trim().is_empty() {
        "{n}"
    } else {
        template
    };
    for (range, name) in nvp_core::placeholders(t) {
        out.push_str(&t[last..range.start]);
        if name == "n" {
            out.push_str(&n);
        } else {
            out.push_str(src.value(rec, &name).unwrap_or(""));
        }
        last = range.end;
    }
    out.push_str(&t[last..]);
    nvp_core::clean_name(&out, &n)
}

impl Ui {
    /// Reads a CSV, TSV or JSON file as the data source (replacing the old one).
    pub fn data_merge_load(&mut self, path: &Path) -> Result<String, String> {
        let src =
            crate::guardio::read("import.data", path, || nvp_io::datasource::read_file(path))?;
        let msg = format!(
            "Loaded {}: {} record{}, {} column{}",
            src.name,
            src.records.len(),
            if src.records.len() == 1 { "" } else { "s" },
            src.columns.len(),
            if src.columns.len() == 1 { "" } else { "s" }
        );
        self.merge.source = Some(Arc::new(src));
        self.merge.path = Some(path.to_path_buf());
        self.merge.record = 0;
        self.merge.status = Some(msg.clone());
        Ok(msg)
    }

    /// Forgets the data source.
    pub fn data_merge_clear(&mut self) {
        self.merge.source = None;
        self.merge.path = None;
        self.merge.record = 0;
    }

    /// The loaded data and the folder pictures are found relative to.
    fn merge_inputs(&self) -> Result<(Arc<DataSource>, Option<PathBuf>), String> {
        let src = self
            .merge
            .source
            .clone()
            .ok_or("Load a data file first (CSV, TSV or JSON)")?;
        let base = self
            .merge
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        Ok((src, base))
    }

    /// The document with record `rec` filled in, and what could not be filled.
    pub fn merged_document(
        &mut self,
        rec: usize,
        allow: &dyn Fn(&Path) -> Result<PathBuf, String>,
    ) -> Result<(Document, Vec<String>), String> {
        self.finish_pending_edits();
        let (src, base) = self.merge_inputs()?;
        let lib = self
            .fonts
            .get()
            .ok_or("The fonts are still loading; try again in a moment")?;
        let mut doc = self.doc.clone();
        let mut notes = Vec::new();
        apply_record(&mut doc, lib, &src, rec, base.as_deref(), allow, &mut notes)?;
        Ok((doc, notes))
    }

    /// Pictures named by the data may be read from anywhere the person's account can read
    /// (they chose the data file); only picture files are read.
    pub(crate) fn merge_allow_any() -> impl Fn(&Path) -> Result<PathBuf, String> {
        |p: &Path| {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if !["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp", "gif"].contains(&ext.as_str())
            {
                return Err(format!("\"{}\" is not a picture file", p.display()));
            }
            p.canonicalize()
                .map_err(|e| format!("Cannot reach the picture \"{}\": {e}", p.display()))
        }
    }

    /// Shows a merged document in a tab of its own (unsaved).
    pub(crate) fn open_merged_tab(&mut self, doc: Document) {
        self.replace_document(doc, None);
    }

    /// Opens record `rec` (counting from 0) filled in as a new, unsaved tab.
    pub fn data_merge_preview(&mut self, rec: usize) -> Result<String, String> {
        let (doc, notes) = self.merged_document(rec, &Self::merge_allow_any())?;
        self.merge.record = rec;
        self.open_merged_tab(doc);
        let mut msg = format!("Showing record {} in a new tab", rec + 1);
        for n in notes {
            msg.push_str(" \u{b7} ");
            msg.push_str(&n);
        }
        Ok(msg)
    }

    /// Writes the merge: a PDF or PNG per record, or one multi-page PDF.
    pub fn data_merge_export(
        &mut self,
        req: &MergeExport,
        allow: &dyn Fn(&Path) -> Result<PathBuf, String>,
    ) -> Result<MergeReport, String> {
        self.finish_pending_edits();
        self.ensure_sharp_painter();
        let started = std::time::Instant::now();
        let (src, base) = self.merge_inputs()?;
        let lib = self
            .fonts
            .get()
            .ok_or("The fonts are still loading; try again in a moment")?;
        let total = src.records.len();
        if total == 0 {
            return Err("The data has no records".into());
        }
        let first = req.first.max(1) - 1;
        let last = if req.last == 0 {
            total
        } else {
            req.last.min(total)
        };
        if first >= last {
            return Err(format!(
                "The record range is empty (the data has {total} records)"
            ));
        }
        if req.single_pdf && req.format != MergeFormat::Pdf {
            return Err("One file for all records is only possible as PDF".into());
        }
        let mut report = MergeReport::default();
        if !req.single_pdf {
            std::fs::create_dir_all(&req.target)
                .map_err(|e| format!("Cannot make the folder: {e}"))?;
        }
        let ext = if req.format == MergeFormat::Pdf {
            "pdf"
        } else {
            "png"
        };
        let mut used: Vec<String> = Vec::new();
        let mut docs: Vec<Document> = Vec::new();
        for rec in first..last {
            let mut doc = self.doc.clone();
            apply_record(
                &mut doc,
                lib,
                &src,
                rec,
                base.as_deref(),
                allow,
                &mut report.notes,
            )?;
            if req.single_pdf {
                docs.push(doc);
                continue;
            }
            let mut stem = record_name(&req.template, &src, rec);
            let mut n = 2;
            while used.contains(&stem.to_lowercase()) {
                stem = format!("{}-{n}", record_name(&req.template, &src, rec));
                n += 1;
            }
            used.push(stem.to_lowercase());
            let path = req.target.join(format!("{stem}.{ext}"));
            if path.exists() && !req.overwrite {
                return Err(format!(
                    "{} exists; allow overwriting to replace it",
                    path.display()
                ));
            }
            match req.format {
                MergeFormat::Pdf => {
                    let opts = &self.pdf_options;
                    crate::guardio::write("export.pdf", &path, || {
                        nvp_pdf::write_pdf(&path, &doc, lib, opts)
                    })?;
                }
                MergeFormat::Png => {
                    let (w, h) = doc.canvas_size();
                    let pixels = nvp_raster::composite_document(&doc);
                    let options = nvp_io::ExportOptions::default();
                    crate::guardio::write_part("export.image", &path, |tmp| {
                        nvp_io::write_image_linear_with(tmp, w, h, &pixels, &options)
                    })?;
                }
            }
            report.files.push(path);
        }
        if req.single_pdf {
            let path = req.target.clone();
            if path.exists() && !req.overwrite {
                return Err(format!(
                    "{} exists; allow overwriting to replace it",
                    path.display()
                ));
            }
            let refs: Vec<&Document> = docs.iter().collect();
            let opts = &self.pdf_options;
            let (bytes, rep) = crate::guardio::write("export.pdf", &path, || {
                nvp_pdf::pdf_bytes_many(&refs, lib, opts)
            })?;
            nvp_core::atomicfile::write_bytes(&path, &bytes).map_err(|e| e.to_string())?;
            for n in rep.notes {
                if !report.notes.contains(&n) {
                    report.notes.push(n);
                }
            }
            report.files.push(path);
        }
        report.records = last - first;
        report.millis = started.elapsed().as_millis();
        Ok(report)
    }
}
