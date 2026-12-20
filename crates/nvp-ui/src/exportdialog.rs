//! The File > Export window (also File > Export Artboards).
//!
//! The plain choices come first: quick presets, Format (with a line on what each format is best
//! for), Size, Quality and Background. A preview card shows the picture, its size in pixels and
//! the LIVE estimated file size (`exportsize`: worked out on a worker thread from the real
//! writer, never on the UI thread). The technical options (colour profile, colour mode, bits per
//! channel, indexed colour, the PDF standard and profile, SVG precision) sit under a collapsed
//! "Advanced" section.
//!
//! The window's choices only change how File > Export writes this one file; the Export panel's
//! presets (`nvp_core::ExportSetup`) and the agent API's `file_export` are separate.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nvp_io::{ExportFormat, ExportOptions, Output};

use crate::app::{FileAction, Ui};
use crate::dialogshell;
use crate::exportsize::{self, Answer, Estimate, Method, Source, Worker};
use crate::theme::{self, FieldExt as _, Named as _};

/// The width of the window's content.
pub const DIALOG_WIDTH: f32 = 680.0;
/// The width of the label column on the left of each row.
const LABEL_WIDTH: f32 = 92.0;
/// The width of the preview card on the right.
const PREVIEW_WIDTH: f32 = 224.0;
/// The box the preview picture is fitted into.
const PREVIEW_BOX: egui::Vec2 = egui::vec2(200.0, 140.0);
/// The longest side a picture can be exported at.
pub const MAX_EXPORT_SIDE: u32 = 32_768;
/// An estimate is asked for once the settings were still this long ...
const SETTLE: Duration = Duration::from_millis(120);
/// ... or at the latest this often while they keep changing (a dragged slider).
const REFRESH: Duration = Duration::from_millis(400);
/// YouTube's limit for thumbnails (2 MB, counted in decimal so it holds either way).
pub const YOUTUBE_LIMIT: u64 = 2_000_000;
/// YouTube's recommended thumbnail size.
pub const YOUTUBE_SIZE: (u32, u32) = (1280, 720);
/// The quality the YouTube size search starts from.
const YOUTUBE_START_QUALITY: u8 = 92;
/// "Web (small file)": the longest side is made at most this long ...
pub const WEB_LONG_SIDE: u32 = 1920;
/// ... and photos are saved as JPEG at this quality.
pub const WEB_QUALITY: u8 = 80;

/// The formats the window offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogFormat {
    Png,
    Jpeg,
    WebP,
    Tiff,
    Pdf,
    Svg,
    Exr,
    Hdr,
    Gif,
    Avif,
    Jxl,
}

impl DialogFormat {
    pub const ALL: [DialogFormat; 11] = [
        DialogFormat::Png,
        DialogFormat::Jpeg,
        DialogFormat::WebP,
        DialogFormat::Tiff,
        DialogFormat::Pdf,
        DialogFormat::Svg,
        DialogFormat::Exr,
        DialogFormat::Hdr,
        DialogFormat::Gif,
        DialogFormat::Avif,
        DialogFormat::Jxl,
    ];
    /// The common formats, shown as a segmented control; the others are under "More".
    pub const COMMON: [DialogFormat; 4] = DialogFormat::PICTURES;
    /// The formats under "More".
    pub const RARE: [DialogFormat; 7] = [
        DialogFormat::Gif,
        DialogFormat::Avif,
        DialogFormat::Jxl,
        DialogFormat::Pdf,
        DialogFormat::Svg,
        DialogFormat::Exr,
        DialogFormat::Hdr,
    ];
    /// The formats Export Artboards can write (one picture per artboard).
    pub const PICTURES: [DialogFormat; 4] = [
        DialogFormat::Png,
        DialogFormat::Jpeg,
        DialogFormat::WebP,
        DialogFormat::Tiff,
    ];

    pub fn of_path(path: &Path) -> Option<DialogFormat> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" => DialogFormat::Png,
            "jpg" | "jpeg" => DialogFormat::Jpeg,
            "webp" => DialogFormat::WebP,
            "tif" | "tiff" => DialogFormat::Tiff,
            "pdf" => DialogFormat::Pdf,
            "svg" | "svgz" => DialogFormat::Svg,
            "exr" => DialogFormat::Exr,
            "hdr" => DialogFormat::Hdr,
            "gif" => DialogFormat::Gif,
            "avif" => DialogFormat::Avif,
            "jxl" => DialogFormat::Jxl,
            _ => return None,
        })
    }

    pub fn extension(self) -> &'static str {
        match self {
            DialogFormat::Png => "png",
            DialogFormat::Jpeg => "jpg",
            DialogFormat::WebP => "webp",
            DialogFormat::Tiff => "tif",
            DialogFormat::Pdf => "pdf",
            DialogFormat::Svg => "svg",
            DialogFormat::Exr => "exr",
            DialogFormat::Hdr => "hdr",
            DialogFormat::Gif => "gif",
            DialogFormat::Avif => "avif",
            DialogFormat::Jxl => "jxl",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DialogFormat::Png => "PNG",
            DialogFormat::Jpeg => "JPEG (JPG)",
            DialogFormat::WebP => "WebP",
            DialogFormat::Tiff => "TIFF",
            DialogFormat::Pdf => "PDF",
            DialogFormat::Svg => "SVG",
            DialogFormat::Exr => "OpenEXR",
            DialogFormat::Hdr => "Radiance HDR",
            DialogFormat::Gif => "GIF (also animated)",
            DialogFormat::Avif => "AVIF",
            DialogFormat::Jxl => "JPEG XL",
        }
    }

    /// The short name on a segment of the Format control.
    pub fn short_label(self) -> &'static str {
        match self {
            DialogFormat::Jpeg => "JPEG",
            f => f.label(),
        }
    }

    /// What the format is best for, in one or two plain sentences.
    pub fn guide(self) -> &'static str {
        match self {
            DialogFormat::Png => {
                "Best for graphics with sharp edges, text or a transparent background. Every pixel is kept, so files are larger."
            }
            DialogFormat::Jpeg => {
                "Best for photos, YouTube thumbnails and small files. No transparency: see-through parts get the background colour."
            }
            DialogFormat::WebP => {
                "Modern web format: smaller files than PNG and support for transparency. Saved without loss, so photos stay larger than JPEG."
            }
            DialogFormat::Tiff => {
                "Best for print and archiving: no loss, 16 bits and CMYK possible. Large files, not meant for the web."
            }
            DialogFormat::Pdf => {
                "Best for documents and print: every page in one file, text and shapes stay sharp at any zoom."
            }
            DialogFormat::Svg => {
                "Best for logos, icons and web graphics that must stay sharp at any size. Shapes and text stay editable."
            }
            DialogFormat::Exr => {
                "For visual effects and HDR work: 32-bit floating point with transparency. Very large files."
            }
            DialogFormat::Hdr => {
                "For HDR lighting such as environment maps: 32-bit floating point, no transparency."
            }
            DialogFormat::Gif => {
                "For simple animations and old programs: at most 256 colours per frame, pixels are either see-through or not. Can play the layers as an animation."
            }
            DialogFormat::Avif => {
                "Modern web format with very small files for photos, transparency kept. Saved with some loss; older programs cannot open it."
            }
            DialogFormat::Jxl => {
                "Modern format saved without loss, 8 or 16 bits, transparency kept. Smaller than PNG for photos; not every program opens it yet."
            }
        }
    }

    /// The picture writer's format (`None` for PDF and SVG, which have their own writers).
    pub fn picture(self) -> Option<ExportFormat> {
        Some(match self {
            DialogFormat::Png => ExportFormat::Png,
            DialogFormat::Jpeg => ExportFormat::Jpeg,
            DialogFormat::WebP => ExportFormat::WebP,
            DialogFormat::Tiff => ExportFormat::Tiff,
            DialogFormat::Exr => ExportFormat::Exr,
            DialogFormat::Hdr => ExportFormat::Hdr,
            DialogFormat::Gif => ExportFormat::Gif,
            DialogFormat::Avif => ExportFormat::Avif,
            DialogFormat::Jxl => ExportFormat::Jxl,
            DialogFormat::Pdf | DialogFormat::Svg => return None,
        })
    }

    /// Can the file keep transparent parts?
    pub fn has_alpha(self) -> bool {
        !matches!(self, DialogFormat::Jpeg | DialogFormat::Hdr)
    }
}

/// The quick presets at the top of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickPreset {
    YouTube,
    Web,
    Original,
}

impl QuickPreset {
    pub const ALL: [QuickPreset; 3] = [
        QuickPreset::YouTube,
        QuickPreset::Web,
        QuickPreset::Original,
    ];

    pub fn label(self) -> &'static str {
        match self {
            QuickPreset::YouTube => "YouTube Thumbnail (JPG, 1280 x 720, under 2 MB)",
            QuickPreset::Web => "Web (small file)",
            QuickPreset::Original => "Original / Print (full quality)",
        }
    }

    /// The short name on the preset's chip (`label` and `tip` say the rest, as its tooltip).
    pub fn chip_label(self) -> &'static str {
        match self {
            QuickPreset::YouTube => "YouTube thumbnail",
            QuickPreset::Web => "Web",
            QuickPreset::Original => "Original / Print",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            QuickPreset::YouTube => {
                "JPEG at 1280 x 720 pixels; the highest quality that stays under YouTube's 2 MB limit is found for you"
            }
            QuickPreset::Web => {
                "At most 1920 pixels on the long side: JPEG for pictures without transparency, WebP when transparent parts must stay"
            }
            QuickPreset::Original => {
                "The full canvas size without any loss: PNG (TIFF for CMYK documents), 16 bits when the document has them"
            }
        }
    }
}

/// A line under the presets: what a preset did (or why it could not).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub warning: bool,
}

/// What an estimate depends on: when any of it changes, a new one is asked for.
#[derive(Clone, Debug, PartialEq)]
struct EstKey {
    format: ExportFormat,
    options: ExportOptions,
    target: (u32, u32),
    background: Option<[u8; 3]>,
    source: usize,
}

/// The state of the export window.
pub struct ExportUi {
    /// The canvas size the window was opened for (the size choices are relative to it).
    pub canvas: (u32, u32),
    /// The picture's size in the file.
    pub width: u32,
    pub height: u32,
    pub keep_ratio: bool,
    /// Formats with transparency keep it (else they are put on `background`).
    pub keep_transparency: bool,
    /// sRGB colour for formats without transparency, or when it is not kept.
    pub background: [u8; 3],
    /// The Advanced section is open (closed when the window opens).
    pub advanced: bool,
    /// The preset last chosen, while nothing was changed by hand after it.
    pub preset: Option<QuickPreset>,
    pub note: Option<Note>,
    /// The composite the estimates are made from, and the (epoch, revision) it is of.
    pub source: Option<Arc<Source>>,
    pub source_key: Option<(u64, u64)>,
    /// A small picture for the preview card (sRGB with alpha).
    pub preview: Option<egui::TextureHandle>,
    /// The estimate on show; `calculating` while a newer one is on its way.
    pub shown: Option<Result<Estimate, String>>,
    pub calculating: bool,
    worker: Option<Worker>,
    key: Option<EstKey>,
    changed: Option<Instant>,
    sent: Option<Instant>,
    sent_key: Option<EstKey>,
    /// A size limit to search the JPEG quality for once the picture is there.
    fit_wanted: Option<u64>,
    pub fit_running: bool,
    /// Where the window's top settled (from the top of the screen's content), and how many
    /// frames it has been shown: after the first frames it stays there, so a format whose
    /// settings make the window taller or shorter does not move it.
    top: Option<f32>,
    shown_frames: u8,
}

impl Default for ExportUi {
    fn default() -> Self {
        ExportUi::for_canvas((1, 1))
    }
}

impl ExportUi {
    /// A fresh window for a canvas: full size, keep transparency, white background.
    pub fn for_canvas(canvas: (u32, u32)) -> ExportUi {
        let canvas = (canvas.0.max(1), canvas.1.max(1));
        ExportUi {
            canvas,
            width: canvas.0,
            height: canvas.1,
            keep_ratio: true,
            keep_transparency: true,
            background: [255, 255, 255],
            advanced: false,
            preset: None,
            note: None,
            source: None,
            source_key: None,
            preview: None,
            shown: None,
            calculating: false,
            worker: None,
            key: None,
            changed: None,
            sent: None,
            sent_key: None,
            fit_wanted: None,
            fit_running: false,
            top: None,
            shown_frames: 0,
        }
    }

    /// The size to write for a canvas of `canvas` pixels (the full size when the window was set
    /// up for another canvas).
    pub fn target(&self, canvas: (u32, u32)) -> (u32, u32) {
        if canvas == self.canvas {
            (self.width.max(1), self.height.max(1))
        } else {
            canvas
        }
    }

    /// The width relative to the canvas (1 = the canvas size).
    pub fn scale(&self) -> f64 {
        f64::from(self.width) / f64::from(self.canvas.0)
    }

    fn clamp_side(v: f64) -> u32 {
        (v.round() as i64).clamp(1, i64::from(MAX_EXPORT_SIDE)) as u32
    }

    pub fn set_width(&mut self, w: u32) {
        self.width = w.clamp(1, MAX_EXPORT_SIDE);
        if self.keep_ratio {
            self.height = Self::clamp_side(
                f64::from(self.width) * f64::from(self.canvas.1) / f64::from(self.canvas.0),
            );
        }
    }

    pub fn set_height(&mut self, h: u32) {
        self.height = h.clamp(1, MAX_EXPORT_SIDE);
        if self.keep_ratio {
            self.width = Self::clamp_side(
                f64::from(self.height) * f64::from(self.canvas.0) / f64::from(self.canvas.1),
            );
        }
    }

    /// Both sides `scale` times the canvas (keeps the canvas's proportions).
    pub fn set_scale(&mut self, scale: f64) {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self.width = Self::clamp_side(f64::from(self.canvas.0) * s);
        self.height = Self::clamp_side(f64::from(self.canvas.1) * s);
    }

    /// Stops the estimate work and lets go of the picture (the window closed). The size and
    /// background stay: the export that follows uses them.
    pub fn stop_work(&mut self) {
        self.worker = None;
        self.source = None;
        self.source_key = None;
        self.preview = None;
        self.key = None;
        self.sent_key = None;
        self.fit_wanted = None;
        self.fit_running = false;
        self.calculating = false;
    }

    /// Settings were changed by hand: the preset no longer describes them.
    fn edited(&mut self) {
        self.preset = None;
        self.note = None;
        self.fit_wanted = None;
    }

    /// Does the picture have transparent parts? (Only known once the picture was read.)
    pub fn has_transparency(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|s| s.pixels.iter().any(|p| p[3] < 0.999))
    }
}

impl Ui {
    /// The size in pixels the open export writes.
    pub fn export_target(&self) -> (u32, u32) {
        self.export_ui.target(self.doc.canvas_size())
    }

    /// The colour a picture for `path` is put on first, if any: always for formats without
    /// transparency, and when "Keep transparency" is off.
    pub fn export_background(&self, path: &Path) -> Option<[u8; 3]> {
        let f = DialogFormat::of_path(path)?;
        (!f.has_alpha() || !self.export_ui.keep_transparency).then_some(self.export_ui.background)
    }

    /// The writer's options for `path`: indexed colour (PNG only) with the palette and dither as
    /// they are now.
    pub fn export_options_for(&self, path: &Path) -> ExportOptions {
        let mut options = self.export_options.clone();
        // Only GIF and PNG (as APNG) play the layers as an animation.
        if !matches!(
            ExportFormat::from_path(path),
            Some(ExportFormat::Gif | ExportFormat::Png)
        ) {
            options.animation = None;
        }
        if ExportFormat::from_path(path) != Some(ExportFormat::Png) {
            options.indexed = None;
        } else if let Some(ix) = &mut options.indexed {
            ix.palette = (!self.doc.palette().is_empty()).then(|| self.doc.palette().clone());
            ix.dither = self.indexed.settings.dither();
        }
        // A 32-bit document's pictures are written as its view shows them.
        options.display = self.doc.scene_view();
        options
    }

    /// Switches the open export window to another format (the file name keeps its folder and
    /// name, the extension changes).
    pub fn set_export_format(&mut self, format: DialogFormat) {
        let Some(path) = self.export_dialog.clone() else {
            return;
        };
        if DialogFormat::of_path(&path) == Some(format) {
            return;
        }
        let new = path.with_extension(format.extension());
        self.export_ext = Some(format.extension());
        if format == DialogFormat::Pdf {
            self.prepare_pdf_options(&new);
        }
        self.export_dialog = Some(new);
    }

    /// The format of the open export window.
    pub fn export_format(&self) -> Option<DialogFormat> {
        self.export_dialog
            .as_deref()
            .and_then(DialogFormat::of_path)
    }

    /// Sets up the window for one of the quick presets.
    pub fn apply_quick_preset(&mut self, preset: QuickPreset) {
        let canvas = self.doc.canvas_size();
        let st = &mut self.export_ui;
        st.canvas = (canvas.0.max(1), canvas.1.max(1));
        let plain = |o: &mut ExportOptions| {
            o.profile = nvp_color::icc::Profile::Srgb;
            o.custom = None;
            o.indexed = None;
            o.sixteen_bit = false;
            o.float32 = false;
        };
        let mut note = None;
        let format = match preset {
            QuickPreset::YouTube => {
                plain(&mut self.export_options);
                self.export_options.output = Output::Rgb;
                self.export_options.jpeg_quality = YOUTUBE_START_QUALITY;
                st.keep_ratio = false;
                (st.width, st.height) = YOUTUBE_SIZE;
                st.fit_wanted = Some(YOUTUBE_LIMIT);
                DialogFormat::Jpeg
            }
            QuickPreset::Web => {
                plain(&mut self.export_options);
                self.export_options.output = Output::Rgb;
                st.keep_ratio = true;
                let long = st.canvas.0.max(st.canvas.1);
                st.set_scale(if long > WEB_LONG_SIDE {
                    f64::from(WEB_LONG_SIDE) / f64::from(long)
                } else {
                    1.0
                });
                if st.has_transparency() {
                    st.keep_transparency = true;
                    note = Some(Note {
                        text: "The picture has transparent parts, so it is saved as WebP, which keeps them."
                            .into(),
                        warning: false,
                    });
                    DialogFormat::WebP
                } else {
                    self.export_options.jpeg_quality = WEB_QUALITY;
                    note = Some(Note {
                        text: format!(
                            "JPEG at quality {WEB_QUALITY}, at most {WEB_LONG_SIDE} pixels on the long side."
                        ),
                        warning: false,
                    });
                    DialogFormat::Jpeg
                }
            }
            QuickPreset::Original => {
                self.export_options.indexed = None;
                self.export_options.float32 = false;
                self.export_options.sixteen_bit = self.doc.is_deep() || self.doc.is_float();
                st.keep_ratio = true;
                st.set_scale(1.0);
                st.keep_transparency = true;
                let cmyk = matches!(self.export_options.output, Output::Cmyk { .. });
                note = Some(Note {
                    text: format!(
                        "Full size ({} x {} pixels), nothing lost{}.",
                        st.canvas.0,
                        st.canvas.1,
                        if self.export_options.sixteen_bit {
                            ", 16 bits per channel"
                        } else {
                            ""
                        }
                    ),
                    warning: false,
                });
                if cmyk {
                    DialogFormat::Tiff
                } else {
                    DialogFormat::Png
                }
            }
        };
        if preset == QuickPreset::YouTube {
            note = Some(Note {
                text: "Finding the best quality under 2 MB…".into(),
                warning: false,
            });
        }
        let st = &mut self.export_ui;
        st.preset = Some(preset);
        st.note = note;
        if preset != QuickPreset::YouTube {
            st.fit_wanted = None;
        }
        let artboards = self.export_all_artboards;
        if !(artboards && !DialogFormat::PICTURES.contains(&format)) {
            self.set_export_format(format);
        }
    }

    /// Hands the window the composite its estimates are made from (and a small picture for the
    /// preview card). The app reads it from the GPU; tests make it with the CPU compositor.
    pub fn set_export_source(
        &mut self,
        key: (u64, u64),
        source: Source,
        preview: Option<egui::TextureHandle>,
    ) {
        let st = &mut self.export_ui;
        st.source = Some(Arc::new(source));
        st.source_key = Some(key);
        if preview.is_some() {
            st.preview = preview;
        }
    }

    /// The estimate request for the window as it is now (`None` for PDF and SVG, or before the
    /// picture was read).
    fn export_estimate_request(&self) -> Option<exportsize::Request> {
        let path = self.export_dialog.as_deref()?;
        let format = DialogFormat::of_path(path)?.picture()?;
        // An animation's size depends on all its frames: no estimate from one picture.
        if self.export_options_for(path).animation.is_some() {
            return None;
        }
        let source = self.export_ui.source.clone()?;
        Some(exportsize::Request {
            source,
            format,
            options: self.export_options_for(path),
            target: self.export_target(),
            background: self.export_background(path),
        })
    }

    /// Keeps the estimate up to date: asks the worker for a new one once the settings were still
    /// for a moment (or every `REFRESH` while they keep changing), takes in its answers, and
    /// starts the preset's quality search. Never waits for the worker.
    pub fn export_estimate_tick(&mut self, ctx: Option<&egui::Context>) {
        let req = self.export_estimate_request();
        let now = Instant::now();
        let st = &mut self.export_ui;
        if st.worker.is_none() && req.is_some() {
            let notify: Option<Box<dyn Fn() + Send>> = ctx.map(|c| {
                let c = c.clone();
                Box::new(move || c.request_repaint()) as Box<dyn Fn() + Send>
            });
            st.worker = Some(Worker::start(notify));
        }
        if let Some(req) = &req {
            let key = EstKey {
                format: req.format,
                options: req.options.clone(),
                target: req.target,
                background: req.background,
                source: Arc::as_ptr(&req.source) as usize,
            };
            if st.key.as_ref() != Some(&key) {
                st.key = Some(key);
                st.changed = Some(now);
            }
            let waiting = st.sent_key != st.key;
            if waiting {
                st.calculating = true;
                let still = st.changed.is_none_or(|t| now - t >= SETTLE);
                let overdue = st.sent.is_none_or(|t| now - t >= REFRESH);
                // The first estimate goes out at once.
                if still || overdue || st.sent_key.is_none() {
                    if let Some(w) = &mut st.worker {
                        w.estimate(req.clone());
                    }
                    st.sent = Some(now);
                    st.sent_key = st.key.clone();
                } else if let Some(c) = ctx {
                    c.request_repaint_after(SETTLE);
                }
            }
            if let Some(limit) = st.fit_wanted.take() {
                let mut jpeg = req.clone();
                jpeg.format = ExportFormat::Jpeg;
                jpeg.background = Some(st.background);
                if let Some(w) = &mut st.worker {
                    w.fit(jpeg, limit, YOUTUBE_START_QUALITY);
                    st.fit_running = true;
                }
            }
        }
        let answers = st.worker.as_ref().map(Worker::poll).unwrap_or_default();
        for a in answers {
            self.take_estimate_answer(a);
        }
    }

    fn take_estimate_answer(&mut self, answer: Answer) {
        match answer {
            Answer::Estimate(_, r) => {
                let st = &mut self.export_ui;
                st.shown = Some(r);
                st.calculating = false;
            }
            Answer::Fit(_, r) => {
                self.export_ui.fit_running = false;
                if self.export_ui.preset != Some(QuickPreset::YouTube) {
                    return;
                }
                let canvas = self.export_ui.canvas;
                let stretched = (f64::from(canvas.0) / f64::from(canvas.1) - 16.0 / 9.0).abs()
                    > 0.01 * 16.0 / 9.0;
                let stretch = if stretched {
                    " The canvas is not 16:9, so the picture is stretched: crop it to 16:9 first (Document > Crop to Ratio) to avoid that."
                } else {
                    ""
                };
                self.export_ui.note = Some(match r {
                    Ok(fit) => {
                        self.export_options.jpeg_quality = fit.quality;
                        let size = exportsize::human_size(fit.estimate.bytes);
                        if fit.fits {
                            Note {
                                text: format!(
                                    "Quality {}: about {size}, under YouTube's 2 MB limit.{stretch}",
                                    fit.quality
                                ),
                                warning: stretched,
                            }
                        } else {
                            Note {
                                text: format!(
                                    "Even at quality {} the file is about {size}, over YouTube's 2 MB limit.{stretch}",
                                    fit.quality
                                ),
                                warning: true,
                            }
                        }
                    }
                    Err(e) => Note {
                        text: format!("The size could not be worked out: {e}"),
                        warning: true,
                    },
                });
            }
        }
    }

    /// Waits (tests only) until the estimate and any quality search are answered.
    #[cfg(test)]
    pub(crate) fn wait_for_export_estimate(&mut self) {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            self.export_estimate_tick(None);
            let st = &self.export_ui;
            let done = !st.calculating && !st.fit_running && st.fit_wanted.is_none();
            if done && st.shown.is_some() {
                return;
            }
            assert!(Instant::now() < end, "the estimate never came");
            let got = self
                .export_ui
                .worker
                .as_ref()
                .and_then(|w| w.wait(Duration::from_millis(50)));
            if let Some(a) = got {
                self.take_estimate_answer(a);
            }
        }
    }

    /// Closes the export window without exporting.
    pub fn cancel_export_dialog(&mut self) {
        self.export_dialog = None;
        self.export_all_artboards = false;
        self.export_ui.stop_work();
    }
}

/// One row: the label in a fixed column on the left, then the controls.
fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(LABEL_WIDTH, theme::CONTROL),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(LABEL_WIDTH);
                ui.label(label);
            },
        );
        add(ui)
    })
    .inner
}

/// A dim line of text under a row's controls, wrapped to the column.
fn hint(ui: &mut egui::Ui, text: &str) {
    // Close under the row it explains: the row's gap is taken back, and the hint is indented
    // to the controls (a frame, so it has no row height of its own).
    ui.add_space(-theme::SPACE_SM);
    let indent = LABEL_WIDTH + ui.spacing().item_spacing.x;
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: indent as i8,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(theme::TEXT_SMALL)
                        .color(theme::tokens().text_dim),
                )
                .wrap(),
            );
        });
}

fn checker(painter: &egui::Painter, r: egui::Rect) {
    let t = theme::tokens();
    painter.rect_filled(r, 0.0, egui::Color32::from_gray(200));
    let cell = 8.0;
    let (nx, ny) = (
        (r.width() / cell).ceil() as i32,
        (r.height() / cell).ceil() as i32,
    );
    for y in 0..ny {
        for x in 0..nx {
            if (x + y) % 2 == 0 {
                let min = r.min + egui::vec2(x as f32 * cell, y as f32 * cell);
                let c = egui::Rect::from_min_size(min, egui::vec2(cell, cell)).intersect(r);
                painter.rect_filled(c, 0.0, egui::Color32::from_gray(240));
            }
        }
    }
    painter.rect_stroke(
        r,
        0.0,
        egui::Stroke::new(1.0, t.hairline),
        egui::StrokeKind::Outside,
    );
}

/// The preview card: the picture, its size and the estimated file size.
fn preview_card(ui: &mut egui::Ui, app: &Ui, format: DialogFormat, artboards: bool) {
    let t = theme::tokens();
    theme::card_frame()
        .inner_margin(egui::Margin::same(theme::SPACE_LG as i8))
        .show(ui, |ui| {
            ui.set_width(PREVIEW_WIDTH - 2.0 * theme::SPACE_LG - 2.0);
            let st = &app.export_ui;
            let canvas = app.doc.canvas_size();
            let (tw, th) = match format.picture() {
                Some(_) => app.export_target(),
                None => canvas,
            };
            // The picture, in the proportions it is written with.
            let k = (PREVIEW_BOX.x / tw as f32).min(PREVIEW_BOX.y / th as f32);
            let size = egui::vec2((tw as f32 * k).max(4.0), (th as f32 * k).max(4.0));
            let (outer, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), PREVIEW_BOX.y),
                egui::Sense::hover(),
            );
            let r = egui::Rect::from_center_size(outer.center(), size);
            let painter = ui.painter();
            // The picture lies on a well, like a print on a table.
            painter.rect_filled(outer, f32::from(theme::RADIUS), t.well);
            match app
                .export_dialog
                .as_deref()
                .and_then(|p| app.export_background(p))
            {
                Some(bg) if format.picture().is_some() => {
                    painter.rect_filled(r, 0.0, egui::Color32::from_rgb(bg[0], bg[1], bg[2]));
                }
                _ => checker(painter, r),
            }
            if let Some(tex) = &st.preview {
                painter.image(
                    tex.id(),
                    r,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
            ui.add_space(theme::SPACE_MD);
            let medium = crate::uifont::medium(ui.ctx(), theme::TEXT_TITLE);
            match format.picture() {
                Some(_) if artboards => {
                    ui.label(format!(
                        "{} artboards at {:.0} %",
                        app.pages().len(),
                        st.scale() * 100.0
                    ));
                }
                Some(_) => {
                    ui.label(egui::RichText::new(format!("{tw} x {th} px")).font(medium.clone()));
                }
                None => {
                    ui.label(egui::RichText::new(format!("{tw} x {th} px")).font(medium.clone()));
                    ui.weak(match format {
                        DialogFormat::Pdf => pages_text(app.pages().len()),
                        _ => "Vector: sharp at any size".into(),
                    });
                }
            }
            ui.add_space(theme::SPACE_SM);
            ui.label(
                egui::RichText::new(if artboards {
                    "Estimated size (all files)"
                } else {
                    "Estimated size"
                })
                .size(theme::TEXT_SMALL)
                .color(t.text_dim),
            );
            let (value, caption) = estimate_text(app, format, artboards);
            ui.label(
                egui::RichText::new(value)
                    .font(crate::uifont::medium(ui.ctx(), theme::TEXT_HEADING + 4.0))
                    .color(t.text),
            );
            if !caption.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(caption)
                            .size(theme::TEXT_CAPTION)
                            .color(t.text_dim),
                    )
                    .wrap(),
                );
            }
        });
}

fn pages_text(n: usize) -> String {
    format!("{n} page{}", if n == 1 { "" } else { "s" })
}

/// The share of the canvas the artboards cover (Export Artboards writes only those parts).
fn artboard_share(app: &Ui) -> f64 {
    let (cw, ch) = app.doc.canvas_size();
    let area: f64 = app
        .pages()
        .iter()
        .map(|a| {
            let x0 = a.x.clamp(0, cw as i32);
            let y0 = a.y.clamp(0, ch as i32);
            let x1 = (a.x + a.width as i32).clamp(0, cw as i32);
            let y1 = (a.y + a.height as i32).clamp(0, ch as i32);
            f64::from((x1 - x0).max(0)) * f64::from((y1 - y0).max(0))
        })
        .sum();
    (area / (f64::from(cw.max(1)) * f64::from(ch.max(1)))).clamp(0.0, 4.0)
}

/// What the card says about the size: the value ("~1.2 MB", "Calculating…") and how it was
/// found.
pub fn estimate_text(app: &Ui, format: DialogFormat, artboards: bool) -> (String, String) {
    if format.picture().is_none() {
        return (
            "Not available".into(),
            "The size of a PDF or SVG depends on its text, shapes and pictures; it is known once the file is written."
                .into(),
        );
    }
    if !artboards
        && app
            .export_dialog
            .as_deref()
            .is_some_and(|p| app.export_options_for(p).animation.is_some())
    {
        return (
            "Not available".into(),
            "An animation's size depends on all its frames; it is known once the file is written."
                .into(),
        );
    }
    let st = &app.export_ui;
    let busy = if st.calculating { "Updating…" } else { "" };
    match &st.shown {
        None => ("Calculating…".into(), String::new()),
        Some(Err(e)) => ("Not available".into(), e.clone()),
        Some(Ok(e)) => {
            let bytes = if artboards {
                (e.bytes as f64 * artboard_share(app)).round() as u64
            } else {
                e.bytes
            };
            let how = match (e.method, artboards) {
                (_, true) => "roughly, from the whole canvas",
                (Method::Exact, _) => "measured by writing the file",
                (Method::Reduced, _) => "from a reduced copy of the canvas: may be higher",
                (Method::Sampled, _) => "worked out from samples of the picture",
            };
            let caption = if busy.is_empty() {
                how.to_string()
            } else {
                busy.to_string()
            };
            (format!("~{}", exportsize::human_size(bytes)), caption)
        }
    }
}

/// The technical options of a picture format.
fn picture_advanced(ui: &mut egui::Ui, app: &mut Ui, format: DialogFormat) {
    row(ui, "Colour profile", |ui| {
        egui::ComboBox::from_id_salt("export_profile")
            .selected_text(match &app.export_options.custom {
                Some(c) => c.name.clone(),
                None => app.export_options.profile.label().to_string(),
            })
            .show_ui(ui, |ui| {
                for p in nvp_color::icc::Profile::ALL {
                    let picked =
                        app.export_options.custom.is_none() && app.export_options.profile == p;
                    if ui.selectable_label(picked, p.label()).clicked() {
                        app.export_options.profile = p;
                        app.export_options.custom = None;
                    }
                }
            })
            .named("Colour profile");
        if ui.button("From file…").clicked() {
            app.ask_for_path(FileAction::ProfileFile);
        }
    });
    hint(
        ui,
        "The colours are converted to this profile, and the profile is stored in the file.",
    );
    let colour = app.doc.colour().clone();
    row(ui, "Colour", |ui| {
        let shown = match &app.export_options.output {
            Output::Rgb => "RGB",
            Output::Gray => "Greyscale",
            Output::Cmyk { .. } => "CMYK (TIFF only)",
        };
        egui::ComboBox::from_id_salt("export_colour")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                if ui.selectable_label(shown == "RGB", "RGB").clicked() {
                    app.export_options.output = Output::Rgb;
                }
                if ui
                    .selectable_label(shown == "Greyscale", "Greyscale")
                    .clicked()
                {
                    app.export_options.output = Output::Gray;
                }
                if let Some(p) = &colour.cmyk
                    && ui
                        .selectable_label(shown.starts_with("CMYK"), "CMYK (TIFF only)")
                        .on_hover_text(format!("Print profile: {}", p.name))
                        .clicked()
                {
                    app.export_options.output = Output::Cmyk {
                        icc: p.bytes.clone(),
                        intent: colour.intent,
                    };
                }
            })
            .named("Export colour mode");
    });
    match format {
        DialogFormat::Exr => hint(
            ui,
            "OpenEXR: 32-bit floating point, linear light, with transparency.",
        ),
        DialogFormat::Hdr => hint(
            ui,
            "Radiance HDR: 32-bit floating point, linear light, no transparency.",
        ),
        _ => {}
    }
    let can_32 = format == DialogFormat::Tiff;
    let can_16 = matches!(
        format,
        DialogFormat::Png | DialogFormat::Tiff | DialogFormat::Jxl
    );
    if can_16 || can_32 {
        row(ui, "Bits", |ui| {
            ui.vertical(|ui| {
                if can_32 {
                    ui.checkbox(
                        &mut app.export_options.float32,
                        "32-bit floating point (linear light, values above white kept)",
                    );
                }
                if can_16 && !(can_32 && app.export_options.float32) {
                    ui.checkbox(&mut app.export_options.sixteen_bit, "16 bits per channel");
                }
            });
        });
        if can_16 && !(can_32 && app.export_options.float32) {
            hint(
                ui,
                "Keeps the fine steps of a 16-bit document; many programs open these files, some only read 8 bits.",
            );
        }
    }
    if format == DialogFormat::Png {
        row(ui, "Palette", |ui| {
            let mut on = app.export_options.indexed.is_some();
            if ui
                .checkbox(&mut on, "Indexed colour (8-bit palette)")
                .on_hover_text(
                    "A palette PNG with a transparency table, mapped onto the document palette",
                )
                .changed()
            {
                app.export_options.indexed = on.then(Default::default);
            }
        });
        if app.export_options.indexed.is_some() {
            let n = app.doc.palette().len();
            hint(
                ui,
                &if n == 0 {
                    "The document has no palette: 256 colours are cut from the picture. The dither of the Palette panel is used.".to_string()
                } else {
                    format!(
                        "Uses the document palette ({n} colours) and the dither of the Palette panel."
                    )
                },
            );
        }
    }
}

fn svg_advanced(ui: &mut egui::Ui, app: &mut Ui) {
    row(ui, "Pictures", |ui| {
        ui.checkbox(
            &mut app.svg_options.embed_pictures,
            "Embed pixel layers as pictures",
        );
    });
    hint(
        ui,
        "Off: pixel layers are left out of the file (shapes and text are kept).",
    );
    row(ui, "Decimals", |ui| {
        let mut d = u32::from(app.svg_options.decimals);
        ui.add(crate::slider::Slider::new(&mut d, 0..=6))
            .named("Decimals");
        app.svg_options.decimals = d as u8;
    });
    hint(ui, "Fewer digits make a smaller file but round the shapes.");
    row(ui, "Hidden layers", |ui| {
        ui.checkbox(&mut app.svg_options.include_hidden, "Include hidden layers");
    });
    hint(ui, "They are written marked as not displayed.");
    if !app.doc.anim().is_empty() {
        row(ui, "Animation", |ui| {
            ui.checkbox(&mut app.svg_options.animate, "Animate (CSS)");
        });
        hint(
            ui,
            "Moves, turns, scales, fades and shows layers as on the timeline; other animated \
             settings are written as they are at the start.",
        );
    }
}

/// The window. Shown while `Ui::export_dialog` holds a file name.
pub fn dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(path) = app.export_dialog.clone() else {
        return;
    };
    let artboards = app.export_all_artboards;
    let format = DialogFormat::of_path(&path).unwrap_or(DialogFormat::Png);
    app.export_estimate_tick(Some(ctx));
    let issues = if format == DialogFormat::Pdf {
        app.pdf_check_now()
    } else {
        Vec::new()
    };
    let blocked = issues
        .iter()
        .any(|i| i.severity == nvp_pdf::Severity::Error);
    let (mut ok, mut cancel, mut pick_profile) = (false, false, false);
    // The body scrolls when the screen is too low for it; the title and footer stay in view.
    let max_body = (ctx.content_rect().height() - dialogshell::CHROME - 48.0).max(160.0);
    let title = if artboards {
        "Export Artboards"
    } else {
        "Export"
    };
    let mut window = dialogshell::window(ctx, title, "export_window");
    if let Some(top) = app.export_ui.top {
        window = window.anchor(egui::Align2::CENTER_TOP, [0.0, top]);
    }
    let shown = window.show(ctx, |ui| {
        ui.set_width(DIALOG_WIDTH);
        ui.spacing_mut().item_spacing.y = theme::SPACE_MD;
        ui.spacing_mut().interact_size.y = theme::CONTROL;
        if dialogshell::title_row(ui, title, None, true) {
            cancel = true;
        }
        egui::ScrollArea::vertical()
            .id_salt("export_body")
            .max_height(max_body)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                body(ui, app, format, artboards, &issues, &mut pick_profile);
            });
        // Footer: where the file goes, and the buttons.
        dialogshell::footer(
            ui,
            |ui| {
                let t = theme::tokens();
                ui.add(crate::icons::Icon::Folder.image(16.0, t.text_dim));
                let what = if artboards {
                    format!("One file per artboard, next to {}", path.display())
                } else {
                    format!("Saves to {}", path.display())
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(what)
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                    )
                    .truncate(),
                )
                .on_hover_text(path.display().to_string());
            },
            |ui| {
                let enabled = !(format == DialogFormat::Pdf && blocked);
                ok = ui
                    .add_enabled(enabled, dialogshell::primary_button("Export"))
                    .on_disabled_hover_text("The preflight found errors: see Advanced")
                    .clicked();
                cancel |= ui.add(dialogshell::secondary_button("Cancel")).clicked();
            },
        );
    });
    // The first frames find the window's size (centred); then its top stays where it is.
    if app.export_ui.top.is_none()
        && let Some(r) = &shown
    {
        app.export_ui.shown_frames = app.export_ui.shown_frames.saturating_add(1);
        if app.export_ui.shown_frames >= 3 {
            app.export_ui.top = Some(r.response.rect.top() - ctx.content_rect().top());
        }
    }
    if crate::dialogshell::escape_pressed(ctx) {
        cancel = true;
    }
    if pick_profile {
        app.choose_profile_for(crate::modeui::ProfileFor::PdfOutput);
    }
    if ok {
        finish(app, &path, format, artboards);
    } else if cancel {
        app.cancel_export_dialog();
    }
}

/// Export was pressed: the file is written on the next frame (where the GPU picture is read).
fn finish(app: &mut Ui, path: &Path, format: DialogFormat, artboards: bool) {
    app.export_dialog = None;
    app.export_ext = Some(format.extension());
    app.export_all_artboards = false;
    app.export_ui.stop_work();
    let action = match format {
        DialogFormat::Pdf => {
            app.finish_text(true);
            FileAction::ExportPdf
        }
        _ if artboards => FileAction::ExportArtboards,
        _ => FileAction::Export,
    };
    app.pending_file = Some((action, PathBuf::from(path)));
}

fn body(
    ui: &mut egui::Ui,
    app: &mut Ui,
    format: DialogFormat,
    artboards: bool,
    issues: &[nvp_pdf::Issue],
    pick_profile: &mut bool,
) {
    // Quick presets: a caption, then one chip each (the chosen one has an accent edge).
    dialogshell::group_caption(ui, "Quick presets");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::SPACE_MD;
        for p in QuickPreset::ALL {
            let on = app.export_ui.preset == Some(p);
            if ui
                .add(dialogshell::chip(p.chip_label(), on))
                .on_hover_text(format!("{}: {}", p.label(), p.tip()))
                .clicked()
            {
                app.apply_quick_preset(p);
            }
        }
    });
    if let Some(note) = app.export_ui.note.clone() {
        let t = theme::tokens();
        ui.add(
            egui::Label::new(egui::RichText::new(note.text).color(if note.warning {
                t.warning
            } else {
                t.text_dim
            }))
            .wrap(),
        );
    }
    ui.add_space(theme::SPACE_SM);
    let left = DIALOG_WIDTH - PREVIEW_WIDTH - theme::SPACE_XL;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(left);
            basics(ui, app, format, artboards, issues);
        });
        ui.add_space(theme::SPACE_XL - ui.spacing().item_spacing.x);
        ui.vertical(|ui| {
            ui.set_width(PREVIEW_WIDTH);
            preview_card(ui, app, format, artboards);
        });
    });
    ui.add_space(theme::SPACE_SM);
    let (rule, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rule, 0.0, theme::tokens().hairline);
    // "Advanced" and, dim beside it, what is inside.
    let inside = match format {
        DialogFormat::Pdf => "Standard, colour, output profile, preflight",
        DialogFormat::Svg => "Pictures, decimals, hidden layers",
        DialogFormat::Png => "Colour profile, colour mode, bit depth, palette",
        DialogFormat::Tiff => "Colour profile, colour mode, bit depth",
        _ => "Colour profile, colour mode",
    };
    let mut head = egui::text::LayoutJob::default();
    let font = crate::uifont::medium(ui.ctx(), theme::TEXT_BODY);
    head.append(
        "Advanced",
        0.0,
        egui::TextFormat::simple(font, theme::tokens().text),
    );
    head.append(
        inside,
        theme::SPACE_MD,
        egui::TextFormat::simple(
            egui::FontId::proportional(theme::TEXT_SMALL),
            theme::tokens().text_dim,
        ),
    );
    let shown = egui::CollapsingHeader::new(head)
        .id_salt("export_advanced")
        .open(Some(app.export_ui.advanced))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = theme::SPACE_SM;
            match format {
                DialogFormat::Pdf => {
                    egui::Grid::new("export_pdf_advanced")
                        .num_columns(2)
                        .spacing([theme::SPACE_MD, theme::SPACE_SM])
                        .show(ui, |ui| crate::pdfui::advanced_rows(ui, app, pick_profile));
                    ui.add_space(theme::SPACE_SM);
                    ui.strong("Preflight");
                    crate::pdfui::preflight_list(ui, app, issues);
                }
                DialogFormat::Svg => svg_advanced(ui, app),
                f => picture_advanced(ui, app, f),
            }
        });
    if shown.header_response.clicked() {
        app.export_ui.advanced = !app.export_ui.advanced;
    }
}

/// The plain choices: format, size, quality, background (PDF: title and author).
fn basics(
    ui: &mut egui::Ui,
    app: &mut Ui,
    format: DialogFormat,
    artboards: bool,
    issues: &[nvp_pdf::Issue],
) {
    let mut chosen = format;
    row(ui, "Format", |ui| {
        format_control(ui, &mut chosen, artboards);
    });
    if chosen != format {
        app.export_ui.edited();
        app.set_export_format(chosen);
    }
    hint(ui, chosen.guide());
    match chosen {
        DialogFormat::Pdf => {
            egui::Grid::new("export_pdf_basics")
                .num_columns(2)
                .min_col_width(LABEL_WIDTH)
                .spacing([theme::SPACE_MD, theme::SPACE_SM])
                .show(ui, |ui| crate::pdfui::title_rows(ui, app));
            let errors = issues
                .iter()
                .filter(|i| i.severity == nvp_pdf::Severity::Error)
                .count();
            let notes = issues.len() - errors;
            if errors > 0 {
                ui.colored_label(
                    theme::tokens().danger,
                    format!(
                        "The preflight found {errors} error{}: see Advanced.",
                        if errors == 1 { "" } else { "s" }
                    ),
                );
            } else if notes > 0 {
                hint(
                    ui,
                    &format!(
                        "The preflight has {notes} note{} (see Advanced).",
                        if notes == 1 { "" } else { "s" }
                    ),
                );
            }
        }
        DialogFormat::Svg => {
            hint(
                ui,
                "The page size is the canvas size; shapes and text are written as they are.",
            );
        }
        f => {
            if !artboards {
                animation_row(ui, app, f);
            }
            if app.export_options.animation.is_some()
                && matches!(f, DialogFormat::Gif | DialogFormat::Png)
                && !artboards
            {
                return;
            }
            size_rows(ui, app, artboards);
            quality_row(ui, app, f);
            background_row(ui, app, f);
        }
    }
}

/// The Format control: the four common formats as a segmented control, the rare ones in a
/// "More" drop-down beside it (Export Artboards offers only the common ones).
fn format_control(ui: &mut egui::Ui, chosen: &mut DialogFormat, artboards: bool) {
    let t = theme::tokens();
    let track = crate::menus::segmented_track(ui, |ui| {
        for f in DialogFormat::COMMON {
            let on = *chosen == f;
            let text =
                egui::RichText::new(f.short_label()).color(if on { t.text } else { t.text_dim });
            let text = if on {
                text.font(crate::uifont::medium(ui.ctx(), theme::TEXT_LABEL))
            } else {
                text
            };
            if ui
                .add(crate::menus::segment(text, on, 52.0))
                .on_hover_text(f.guide())
                .clicked()
            {
                *chosen = f;
            }
        }
    });
    track.response.named("Format");
    if artboards {
        return;
    }
    let rare = DialogFormat::RARE.contains(chosen);
    let shown = if rare { chosen.label() } else { "More" };
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = theme::CONTROL_LG;
        egui::ComboBox::from_id_salt("export_format_more")
            .width(if rare { 118.0 } else { 70.0 })
            .selected_text(egui::RichText::new(shown).color(if rare { t.text } else { t.text_dim }))
            .show_ui(ui, |ui| {
                for f in DialogFormat::RARE {
                    ui.selectable_value(chosen, f, f.label())
                        .on_hover_text(f.guide());
                }
            })
            .response
            .named("More formats");
    });
}

fn size_rows(ui: &mut egui::Ui, app: &mut Ui, artboards: bool) {
    let canvas = app.doc.canvas_size();
    let st = &mut app.export_ui;
    if st.canvas != (canvas.0.max(1), canvas.1.max(1)) {
        *st = ExportUi {
            worker: st.worker.take(),
            source: st.source.take(),
            source_key: st.source_key,
            preview: st.preview.take(),
            ..ExportUi::for_canvas(canvas)
        };
    }
    if !artboards {
        row(ui, "Size", |ui| {
            let (mut w, mut h) = (st.width, st.height);
            let rw = ui
                .add_field(
                    egui::DragValue::new(&mut w)
                        .range(1..=MAX_EXPORT_SIDE)
                        .speed(1.0),
                )
                .named("Width");
            ui.label("x");
            let rh = ui
                .add_field(
                    egui::DragValue::new(&mut h)
                        .range(1..=MAX_EXPORT_SIDE)
                        .speed(1.0),
                )
                .named("Height");
            ui.label("px");
            if rw.changed() {
                st.edited();
                st.set_width(w);
            } else if rh.changed() {
                st.edited();
                st.set_height(h);
            }
            if ui
                .checkbox(&mut st.keep_ratio, "Keep ratio")
                .on_hover_text("Changing one side changes the other in proportion")
                .changed()
            {
                st.edited();
                if st.keep_ratio {
                    let w = st.width;
                    st.set_width(w);
                }
            }
        });
    }
    row(ui, "Scale", |ui| {
        let mut pct = st.scale() * 100.0;
        let r = ui
            .add_field(
                egui::DragValue::new(&mut pct)
                    .range(1.0..=1600.0)
                    .speed(1.0)
                    .max_decimals(1)
                    .suffix(" %"),
            )
            .named("Scale");
        if r.changed() {
            st.edited();
            st.keep_ratio = true;
            st.set_scale(pct / 100.0);
        }
        let full = (st.width, st.height) == st.canvas;
        if ui
            .add_enabled(!full, egui::Button::new("Original size"))
            .on_hover_text(format!("{} x {} pixels", st.canvas.0, st.canvas.1))
            .clicked()
        {
            st.edited();
            st.keep_ratio = true;
            st.set_scale(1.0);
        }
    });
    if artboards {
        hint(ui, "Every artboard is scaled by this.");
    } else {
        hint(
            ui,
            &format!(
                "The canvas is {} x {} pixels. Smaller pictures make smaller files.",
                canvas.0, canvas.1
            ),
        );
    }
}

/// GIF and PNG: write the visible top-level layers as the frames of an animation (PNG as APNG),
/// with the delay for frames whose layer name has none and how often it plays.
fn animation_row(ui: &mut egui::Ui, app: &mut Ui, format: DialogFormat) {
    if !matches!(format, DialogFormat::Gif | DialogFormat::Png) {
        return;
    }
    let frames = nvp_io::animation::frame_layers(&app.doc).len();
    row(ui, "Animation", |ui| {
        let mut on = app.export_options.animation.is_some();
        if ui
            .checkbox(&mut on, "Play the layers as frames")
            .on_hover_text(
                "Every visible top-level layer is one frame, the bottom layer first. PNG files become animated PNG (APNG).",
            )
            .changed()
        {
            app.export_ui.edited();
            app.export_options.animation = on.then(Default::default);
        }
    });
    let Some(anim) = &mut app.export_options.animation else {
        return;
    };
    row(ui, "Frame delay", |ui| {
        ui.add_field(
            egui::DragValue::new(&mut anim.delay_ms)
                .range(10..=nvp_io::animation::MAX_DELAY_MS)
                .speed(5.0)
                .suffix(" ms"),
        )
        .named("Frame delay");
        ui.label("plays");
        let mut loops = u32::from(anim.loops);
        ui.add_field(egui::DragValue::new(&mut loops).range(0..=1000).speed(0.2))
            .named("Times played");
        anim.loops = loops.min(u32::from(u16::MAX)) as u16;
        ui.weak(if anim.loops == 0 {
            "(forever)"
        } else {
            "times"
        });
    });
    hint(
        ui,
        &format!(
            "{frames} frame{} at the canvas size. A layer named with a delay such as \"(80 ms)\" keeps it (opened animations name their layers so); the others get the delay above.",
            if frames == 1 { "" } else { "s" }
        ),
    );
}

fn quality_row(ui: &mut egui::Ui, app: &mut Ui, format: DialogFormat) {
    match format {
        DialogFormat::Jpeg | DialogFormat::Avif => {
            row(ui, "Quality", |ui| {
                let mut q = u32::from(app.export_options.jpeg_quality);
                let r = ui
                    .add(crate::slider::Slider::new(&mut q, 1..=100).width(160.0))
                    .named("Quality");
                if r.changed() {
                    app.export_ui.edited();
                }
                app.export_options.jpeg_quality = q.clamp(1, 100) as u8;
            });
            hint(
                ui,
                "Higher keeps more detail; lower makes a smaller file. 80 to 92 suits most photos.",
            );
        }
        DialogFormat::Exr | DialogFormat::Hdr => {
            row(ui, "Quality", |ui| {
                ui.weak("Floating point: every value is kept");
            });
        }
        DialogFormat::Gif => {
            row(ui, "Quality", |ui| {
                ui.weak("At most 256 colours per frame");
            });
        }
        _ => {
            row(ui, "Quality", |ui| {
                ui.weak("Lossless: every pixel is kept");
            });
        }
    }
}

/// The background colour: the program's colour button (with the full picker) and its hex
/// field. Returns whether the colour changed.
fn background_colour(ui: &mut egui::Ui, rgb: &mut [u8; 3]) -> bool {
    let mut c = rgb.map(|v| f32::from(v) / 255.0);
    let picked = crate::colorui::colour_row_srgb(ui, "Background colour", &mut c);
    let new = crate::colorui::srgb_to_u8(c);
    let changed = picked.changed && new != *rgb;
    *rgb = new;
    changed
}

fn background_row(ui: &mut egui::Ui, app: &mut Ui, format: DialogFormat) {
    let st = &mut app.export_ui;
    if format.has_alpha() {
        row(ui, "Transparency", |ui| {
            if ui
                .checkbox(&mut st.keep_transparency, "Keep transparency")
                .changed()
            {
                st.edited();
            }
            if !st.keep_transparency {
                ui.label("on");
                if background_colour(ui, &mut st.background) {
                    st.edited();
                }
            }
        });
    } else {
        row(ui, "Background", |ui| {
            if background_colour(ui, &mut st.background) {
                st.edited();
            }
        });
        hint(
            ui,
            &format!(
                "{} has no transparency: see-through parts get this colour.",
                format.label()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document opened in the export window with its composite as the estimate's picture.
    fn opened(name: &str) -> (Ui, PathBuf) {
        let mut ui = Ui::demo();
        // The demo has text; its picture must not change between the source and the export.
        ui.wait_for_fonts(std::time::Duration::from_secs(20));
        let dir = std::env::temp_dir().join(format!("nvp-exportdialog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        ui.file_chosen(FileAction::Export, path.clone());
        give_source(&mut ui);
        (ui, path)
    }

    fn give_source(ui: &mut Ui) {
        let (w, h) = ui.doc.canvas_size();
        let pixels = nvp_raster::composite_document(&ui.doc);
        let key = (ui.epoch, ui.doc.revision());
        ui.set_export_source(
            key,
            Source {
                width: w,
                height: h,
                pixels,
                canvas: (w, h),
            },
            None,
        );
    }

    /// Runs the window in a context of the given size; returns the window's rectangle.
    fn show(ui: &mut Ui, size: egui::Vec2) -> egui::Rect {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |e| dialog(&e.ctx().clone(), ui));
            out.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(egui::Id::new("export_window")))
            .expect("the window was shown")
    }

    #[test]
    fn the_window_is_roomy_and_the_advanced_options_start_closed() {
        let (mut ui, _) = opened("roomy.png");
        assert!(
            !ui.export_ui.advanced,
            "Advanced is closed when the window opens"
        );
        let r = show(&mut ui, egui::vec2(1400.0, 900.0));
        assert!(r.width() >= DIALOG_WIDTH, "{r:?}");
        assert!(r.height() >= 320.0, "{r:?}");
        // Nothing technical is on show: no colour profile, no 16-bit switch.
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        let mut labels = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |e| dialog(&e.ctx().clone(), &mut ui));
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                labels = update
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_string))
                    .collect();
            }
        }
        assert!(labels.iter().any(|l| l == "Format"), "{labels:?}");
        assert!(
            labels.iter().any(|l| l.contains("Estimated size")),
            "{labels:?}"
        );
        assert!(!labels.iter().any(|l| l == "Colour profile"), "{labels:?}");
        assert!(!labels.iter().any(|l| l.contains("16 bits")), "{labels:?}");
        // Opened, the profile is there.
        ui.export_ui.advanced = true;
        let mut labels = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |e| dialog(&e.ctx().clone(), &mut ui));
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                labels = update
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().map(str::to_string))
                    .collect();
            }
        }
        assert!(labels.iter().any(|l| l == "Colour profile"), "{labels:?}");
        // In a low window the body scrolls: the window stays inside it.
        let low = show(&mut ui, egui::vec2(1000.0, 560.0));
        assert!(low.bottom() <= 560.5, "{low:?}");
    }

    #[test]
    fn the_estimate_follows_format_size_and_quality() {
        let (mut ui, _) = opened("live.jpg");
        // Small enough to be written whole (the exact path).
        let (cw, ch) = ui.doc.canvas_size();
        let fit = (0.8e6 / (f64::from(cw) * f64::from(ch))).sqrt().min(1.0);
        ui.export_ui.set_scale(fit);
        ui.export_options.jpeg_quality = 90;
        ui.wait_for_export_estimate();
        let Some(Ok(high)) = ui.export_ui.shown.clone() else {
            panic!("{:?}", ui.export_ui.shown)
        };
        assert_eq!(
            high.method,
            Method::Exact,
            "the demo is small: the real file"
        );
        // Lower quality: smaller file.
        ui.export_options.jpeg_quality = 30;
        ui.wait_for_export_estimate();
        let Some(Ok(low)) = ui.export_ui.shown.clone() else {
            panic!()
        };
        assert!(low.bytes < high.bytes, "{} < {}", low.bytes, high.bytes);
        // Half the size: smaller still.
        ui.export_ui.set_scale(fit / 2.0);
        ui.wait_for_export_estimate();
        let Some(Ok(half)) = ui.export_ui.shown.clone() else {
            panic!()
        };
        assert!(half.bytes < low.bytes);
        // PNG of the same: the estimate is the file the export writes.
        ui.set_export_format(DialogFormat::Png);
        ui.wait_for_export_estimate();
        let Some(Ok(png)) = ui.export_ui.shown.clone() else {
            panic!()
        };
        assert_eq!(png.method, Method::Exact);
        let path = ui.export_dialog.clone().unwrap();
        let (cw, ch) = ui.doc.canvas_size();
        let (w, h, px) = exportsize::prepare(
            nvp_raster::composite_document(&ui.doc),
            cw,
            ch,
            ui.export_target(),
            ui.export_background(&path),
        );
        nvp_io::write_image_linear_with(&path, w, h, &px, &ui.export_options_for(&path)).unwrap();
        // Not to the byte: the embedded colour profile carries the time it was made, so two
        // writes a second apart can compress a little differently.
        let written = std::fs::metadata(&path).unwrap().len();
        assert!(png.bytes.abs_diff(written) <= 16, "{} {written}", png.bytes);
        std::fs::remove_file(&path).ok();
        // PDF and SVG say the size is not known in advance.
        ui.set_export_format(DialogFormat::Svg);
        assert_eq!(
            estimate_text(&ui, DialogFormat::Svg, false).0,
            "Not available"
        );
    }

    #[test]
    fn the_youtube_preset_fits_the_size_limit_and_says_so() {
        let (mut ui, _) = opened("thumb.png");
        ui.apply_quick_preset(QuickPreset::YouTube);
        assert_eq!(ui.export_format(), Some(DialogFormat::Jpeg));
        assert!(
            ui.export_dialog
                .as_deref()
                .is_some_and(|p| p.extension().is_some_and(|e| e == "jpg"))
        );
        assert_eq!(ui.export_target(), YOUTUBE_SIZE);
        ui.wait_for_export_estimate();
        let note = ui.export_ui.note.clone().unwrap();
        assert!(note.text.starts_with("Quality "), "{note:?}");
        assert!(note.text.contains("under YouTube's 2 MB limit"), "{note:?}");
        let Some(Ok(e)) = ui.export_ui.shown.clone() else {
            panic!()
        };
        assert!(e.bytes <= YOUTUBE_LIMIT);
        assert_eq!(ui.export_ui.preset, Some(QuickPreset::YouTube));
        // A change by hand ends the preset.
        ui.export_ui.edited();
        assert_eq!(ui.export_ui.preset, None);
    }

    #[test]
    fn the_web_and_original_presets_pick_their_format_and_size() {
        let (mut ui, _) = opened("web.png");
        let canvas = ui.doc.canvas_size();
        ui.apply_quick_preset(QuickPreset::Web);
        let want = if ui.export_ui.has_transparency() {
            DialogFormat::WebP
        } else {
            DialogFormat::Jpeg
        };
        assert_eq!(ui.export_format(), Some(want));
        let (w, h) = ui.export_target();
        assert!(w.max(h) <= WEB_LONG_SIDE || (w, h) == canvas, "{w} x {h}");
        ui.apply_quick_preset(QuickPreset::Original);
        assert_eq!(ui.export_format(), Some(DialogFormat::Png));
        assert_eq!(ui.export_target(), canvas);
        assert!(ui.export_ui.keep_transparency);
        // A big canvas is brought down to 1920 on its long side for the web.
        let mut st = ExportUi::for_canvas((4000, 3000));
        st.set_scale(f64::from(WEB_LONG_SIDE) / 4000.0);
        assert_eq!((st.width, st.height), (1920, 1440));
    }

    #[test]
    fn sizes_keep_their_ratio_and_the_backgrounds_follow_the_format() {
        let mut st = ExportUi::for_canvas((1000, 500));
        st.set_width(400);
        assert_eq!((st.width, st.height), (400, 200));
        st.keep_ratio = false;
        st.set_height(300);
        assert_eq!((st.width, st.height), (400, 300));
        st.set_scale(2.0);
        assert_eq!((st.width, st.height), (2000, 1000));
        st.set_width(u32::MAX);
        assert_eq!(st.width, MAX_EXPORT_SIDE);
        // A window set up for another canvas writes the canvas size.
        assert_eq!(st.target((640, 480)), (640, 480));
        let (mut ui, path) = opened("bg.png");
        assert_eq!(ui.export_background(&path), None, "PNG keeps transparency");
        ui.export_ui.keep_transparency = false;
        ui.export_ui.background = [10, 20, 30];
        assert_eq!(ui.export_background(&path), Some([10, 20, 30]));
        assert_eq!(
            ui.export_background(&path.with_extension("jpg")),
            Some([10, 20, 30]),
            "JPEG always gets the background"
        );
        // Closing the window lets go of the work but keeps the size for the export.
        ui.export_ui.set_scale(0.5);
        let target = ui.export_target();
        ui.cancel_export_dialog();
        assert!(ui.export_ui.source.is_none());
        assert_eq!(ui.export_target(), target);
    }

    /// Switching PNG to JPEG (the Quality row appears) does not move the window: its top stays
    /// where it settled. The next File > Export suggests the chosen format's extension.
    #[test]
    fn a_format_change_keeps_the_window_in_place_and_the_next_name_follows_it() {
        let (mut ui, _) = opened("steady.png");
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 1000.0),
            )),
            ..Default::default()
        };
        let run = |ui: &mut Ui| {
            for _ in 0..5 {
                let mut out = ctx.run_ui(raw.clone(), |e| dialog(&e.ctx().clone(), ui));
                out.textures_delta.clear();
            }
            ctx.memory(|m| m.area_rect(egui::Id::new("export_window")))
                .expect("the window was shown")
        };
        let before = run(&mut ui);
        ui.set_export_format(DialogFormat::Jpeg);
        let after = run(&mut ui);
        assert!(
            (after.top() - before.top()).abs() < 0.5,
            "the window moved from {before:?} to {after:?}"
        );
        assert_eq!(ui.export_ext, Some("jpg"));
    }

    #[test]
    fn format_changes_rename_the_file_and_artboards_only_offer_pictures() {
        let (mut ui, path) = opened("pic.png");
        ui.set_export_format(DialogFormat::Pdf);
        assert_eq!(
            ui.export_dialog.as_deref(),
            Some(path.with_extension("pdf").as_path())
        );
        assert!(
            !ui.pdf_options.title.is_empty(),
            "the PDF title is filled in"
        );
        ui.set_export_format(DialogFormat::Tiff);
        assert_eq!(ui.export_format(), Some(DialogFormat::Tiff));
        assert!(!DialogFormat::PICTURES.contains(&DialogFormat::Pdf));
        for f in DialogFormat::ALL {
            let p = PathBuf::from(format!("x.{}", f.extension()));
            assert_eq!(DialogFormat::of_path(&p), Some(f));
            assert!(!f.guide().is_empty());
        }
    }

    #[test]
    fn gif_and_png_offer_the_layers_as_an_animation_and_other_formats_drop_it() {
        let (mut ui, path) = opened("anim.png");
        ui.set_export_format(DialogFormat::Gif);
        assert!(DialogFormat::RARE.contains(&DialogFormat::Gif));
        assert!(DialogFormat::RARE.contains(&DialogFormat::Avif));
        assert!(DialogFormat::RARE.contains(&DialogFormat::Jxl));
        ui.export_options.animation = Some(Default::default());
        let gif = path.with_extension("gif");
        assert!(ui.export_options_for(&gif).animation.is_some());
        assert!(
            ui.export_options_for(&path).animation.is_some(),
            "PNG = APNG"
        );
        assert!(
            ui.export_options_for(&path.with_extension("jpg"))
                .animation
                .is_none()
        );
        // No estimate from one picture for an animation; the window draws without trouble.
        let (value, _) = estimate_text(&ui, DialogFormat::Gif, false);
        assert_eq!(value, "Not available");
        show(&mut ui, egui::vec2(1280.0, 800.0));
        ui.set_export_format(DialogFormat::Avif);
        ui.export_options.animation = None;
        show(&mut ui, egui::vec2(1280.0, 800.0));
    }
}
