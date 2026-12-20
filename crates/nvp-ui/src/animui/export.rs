//! Exporting the timeline as a numbered PNG sequence through the ordinary picture writer.
//!
//! Each frame is `document_at(t)` drawn by the CPU reference compositor (exact and the same on
//! every machine, so a sequence made in the window and one made headless by an agent match byte
//! for byte), then written like File > Export writes a picture (`guardio::write_part`: a
//! half-written file never takes a frame's name).

use std::path::{Path, PathBuf};

use nvp_core::Document;
use nvp_core::anim::document_at;

/// Frames to export (both included).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportRange {
    pub first: i64,
    pub last: i64,
}

impl ExportRange {
    /// The work area of `doc`.
    pub fn work_area(doc: &Document) -> ExportRange {
        let (first, last) = doc.anim().setup.work_frames();
        ExportRange { first, last }
    }

    /// The range made to fit the timeline (`None` when nothing of it is on the timeline).
    pub fn clamped(self, doc: &Document) -> Option<ExportRange> {
        let n = doc.anim().setup.frame_count();
        let first = self.first.max(0);
        let last = self.last.min(n - 1);
        (first <= last).then_some(ExportRange { first, last })
    }

    pub fn len(&self) -> usize {
        (self.last - self.first + 1).max(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Most frames one export writes.
pub const MAX_EXPORT_FRAMES: usize = 100_000;

/// `stem_00012.png`: five digits (more when the frame number needs them).
pub fn frame_file_name(stem: &str, frame: i64) -> String {
    format!("{stem}_{frame:05}.png")
}

/// A file name part made safe: letters, digits, `-`, `_` and spaces; never empty.
pub fn clean_stem(stem: &str) -> String {
    let s: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .take(80)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() { "frame".into() } else { s }
}

/// Writes the frames of `range` into `dir` as `stem_NNNNN.png`. `stop` is asked before every
/// frame (true = give up); `progress(done, total)` after each. Returns the files written.
pub fn export_png_sequence(
    doc: &Document,
    dir: &Path,
    stem: &str,
    range: ExportRange,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
) -> Result<Vec<PathBuf>, String> {
    let range = range
        .clamped(doc)
        .ok_or("the range lies outside the timeline")?;
    if range.len() > MAX_EXPORT_FRAMES {
        return Err(format!("at most {MAX_EXPORT_FRAMES} frames per export"));
    }
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let stem = clean_stem(stem);
    let fps = doc.anim().setup.fps;
    let (w, h) = doc.canvas_size();
    let options = nvp_io::ExportOptions::default();
    let mut out = Vec::with_capacity(range.len());
    let total = range.len();
    for (i, f) in (range.first..=range.last).enumerate() {
        if stop() {
            return Err(format!("stopped after {i} of {total} frames"));
        }
        let frame = document_at(doc, fps.frame_time(f));
        let pixels = nvp_raster::composite_document(&frame);
        let path = dir.join(frame_file_name(&stem, f));
        crate::guardio::write_part("export.image", &path, |tmp| {
            nvp_io::write_image_linear_with(tmp, w, h, &pixels, &options)
        })?;
        out.push(path);
        progress(i + 1, total);
    }
    Ok(out)
}

/// The picture of one frame (CPU reference, sRGB 8-bit RGBA, straight alpha).
pub fn frame_rgba(doc: &Document, frame: i64) -> nvp_io::Rgba8Image {
    let t = doc.anim().setup.fps.frame_time(frame);
    let posed = document_at(doc, t);
    let (w, h) = posed.canvas_size();
    let pixels = nvp_raster::composite_document(&posed);
    let mut data = Vec::with_capacity(pixels.len() * 4);
    for p in &pixels {
        data.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
    }
    nvp_io::Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    }
}

/// A PNG sequence being written on a worker thread.
#[derive(Debug)]
pub struct ExportJob {
    pub done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub total: usize,
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub result: std::sync::mpsc::Receiver<Result<Vec<PathBuf>, String>>,
}

impl crate::app::Ui {
    /// Writes the work area as PNG frames into `dir` on a worker thread.
    pub fn anim_start_export(&mut self, dir: PathBuf) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::{Arc, mpsc};
        if self.anim.export.is_some() {
            self.message = Some("Frames are already being written".into());
            return;
        }
        let range = ExportRange::work_area(&self.doc);
        self.ensure_sharp_painter();
        let doc = self.doc.clone();
        let stem = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or_else(|| "frame".to_string(), |s| s.to_string_lossy().into_owned());
        let done = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (d2, s2) = (done.clone(), stop.clone());
        let spawned = std::thread::Builder::new()
            .name("frame-export".into())
            .spawn(move || {
                let r = export_png_sequence(
                    &doc,
                    &dir,
                    &stem,
                    range,
                    &|| s2.load(Ordering::Relaxed),
                    &|n, _| d2.store(n, Ordering::Relaxed),
                );
                let _ = tx.send(r);
            });
        if spawned.is_err() {
            self.message = Some("Could not start the frame export".into());
            return;
        }
        self.anim.export = Some(ExportJob {
            done,
            total: range.len(),
            stop,
            result: rx,
        });
    }

    /// Picks up a finished frame export and keeps the window drawing while one runs.
    pub fn anim_poll_export(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.anim.export else {
            return;
        };
        match job.result.try_recv() {
            Ok(r) => {
                self.message = Some(match r {
                    Ok(files) => format!("Wrote {} frames", files.len()),
                    Err(e) => format!("Frame export: {e}"),
                });
                self.anim.export = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.message = Some("Frame export stopped unexpectedly".into());
                self.anim.export = None;
            }
        }
    }
}
