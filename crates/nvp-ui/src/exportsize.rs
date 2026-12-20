//! The estimated file size of a picture export, worked out off the UI thread.
//!
//! METHOD. The estimate runs the real writer (`nvp_io::write_image_linear_with`, the same call
//! File > Export makes) into a private temporary folder and measures the file, so every option
//! (format, quality, profile, bits, indexed colour, greyscale/CMYK) counts exactly as it will.
//! Encoding is bounded: at most [`MAX_ESTIMATE_PIXELS`] pixels are written per estimate.
//!
//! * A target picture of at most that many pixels is made in full (the same resampling and
//!   background as the export: [`prepare`]) and written: the estimate is the size of the real
//!   file (`Method::Exact`), as long as the source is the full-size composite.
//! * A bigger target is SAMPLED: a grid of blocks of 128 x 128 target pixels, spread evenly over
//!   the picture and each resampled from its own part of the source at the target scale (so the
//!   detail per pixel is what the real file has), is written as one mosaic. The bytes per pixel
//!   of that mosaic, without the fixed part every file has (header, tables, embedded profile:
//!   measured by writing a 1 x 1 picture with the same options), times the number of target
//!   pixels give the estimate (`Method::Sampled`). On the test pictures (noisy, flat, and a
//!   flat picture with one noisy patch and a striped band) it landed within 2 % of the real
//!   file for JPEG, PNG and WebP; the tests allow a third, since a picture whose detail sits
//!   between the sample blocks can fool it.
//! * The source is the composite read back from the GPU, at most 4096 pixels on its long side
//!   (a smaller mip level for bigger canvases). When it is smaller than the canvas the result is
//!   marked `Method::Reduced` (detail finer than the source cannot be counted).
//!
//! The worker keeps only the newest request: one that is overtaken stops between steps and
//! answers nothing (generation stamps, as `detailtiles::Worker`).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use nvp_core::BlendSpace;
use nvp_io::{ExportFormat, ExportOptions};

/// The most pixels one estimate writes (about one megapixel).
pub const MAX_ESTIMATE_PIXELS: u64 = 1 << 20;
/// The side of a sample block, in target pixels (a multiple of the 16-pixel JPEG blocks).
pub const SAMPLE_BLOCK: u32 = 128;
/// The longest side of the source picture read back for estimates.
pub const MAX_SOURCE_SIDE: u32 = 4096;

/// The picture estimates are made from: the composite (linear light, straight alpha), possibly a
/// reduced copy of a canvas of `canvas` pixels.
#[derive(Debug)]
pub struct Source {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 4]>,
    pub canvas: (u32, u32),
}

impl Source {
    /// True when this is the canvas at its own size.
    pub fn is_full(&self) -> bool {
        (self.width, self.height) == self.canvas
    }
}

/// What to estimate: the file `format` with `options`, of the source made `target` pixels big,
/// put on `background` (sRGB) first when that is set.
#[derive(Clone, Debug)]
pub struct Request {
    pub source: Arc<Source>,
    pub format: ExportFormat,
    pub options: ExportOptions,
    pub target: (u32, u32),
    pub background: Option<[u8; 3]>,
}

/// How an estimate was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// The whole file was written: this is its size.
    Exact,
    /// The whole picture was written, but from a reduced copy of a big canvas.
    Reduced,
    /// Worked out from samples of the picture.
    Sampled,
}

/// An estimated file size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub bytes: u64,
    pub method: Method,
    /// How many pixels were written to find it (never more than about `MAX_ESTIMATE_PIXELS`).
    pub encoded_pixels: u64,
}

/// The best JPEG quality under a size limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub quality: u8,
    pub estimate: Estimate,
    /// False when even the lowest quality tried is over the limit.
    pub fits: bool,
}

/// The lowest quality the size search goes down to: below it pictures look broken.
pub const FIT_LOWEST_QUALITY: u8 = 30;

/// File extension that makes `nvp_io` write `format`.
pub fn extension(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Png => "png",
        ExportFormat::Jpeg => "jpg",
        ExportFormat::WebP => "webp",
        ExportFormat::Tiff => "tif",
        ExportFormat::Hdr => "hdr",
        ExportFormat::Exr => "exr",
        ExportFormat::Gif => "gif",
        ExportFormat::Avif => "avif",
        ExportFormat::Jxl => "jxl",
    }
}

/// The picture as it is written: resized to `target` (box average when shrinking, bilinear when
/// enlarging: `nvp_raster::crop_resize`) and put on `background` when that is set. The export
/// and the estimate both use this, so an exact estimate is the real file. Works in linear light;
/// `prepare_in` follows a document's blend space (what the program itself uses).
#[cfg(test)]
pub fn prepare(
    pixels: Vec<[f32; 4]>,
    width: u32,
    height: u32,
    target: (u32, u32),
    background: Option<[u8; 3]>,
) -> (u32, u32, Vec<[f32; 4]>) {
    prepare_in(
        pixels,
        width,
        height,
        target,
        background,
        BlendSpace::Linear,
    )
}

/// `prepare` in the document's blend space `space`: an sRGB-blended document is shrunk and put
/// on its background on encoded values, like other programs (and its own canvas) do.
pub fn prepare_in(
    pixels: Vec<[f32; 4]>,
    width: u32,
    height: u32,
    target: (u32, u32),
    background: Option<[u8; 3]>,
    space: BlendSpace,
) -> (u32, u32, Vec<[f32; 4]>) {
    let (tw, th) = (target.0.max(1), target.1.max(1));
    let mut out = if (tw, th) == (width, height) {
        pixels
    } else {
        match nvp_raster::crop_resize_in(
            &pixels,
            width,
            height,
            (0, 0, width, height),
            tw,
            th,
            nvp_core::Resampler::Auto,
            space,
        ) {
            Some(p) => p,
            None => return finish(pixels, width, height, background, space),
        }
    };
    if let Some(bg) = background {
        nvp_raster::flatten_on_in(&mut out, bg, space);
    }
    (tw, th, out)
}

fn finish(
    mut pixels: Vec<[f32; 4]>,
    width: u32,
    height: u32,
    background: Option<[u8; 3]>,
    space: BlendSpace,
) -> (u32, u32, Vec<[f32; 4]>) {
    if let Some(bg) = background {
        nvp_raster::flatten_on_in(&mut pixels, bg, space);
    }
    (width, height, pixels)
}

/// Writes a picture into `scratch` with the real writer and returns the file's size.
fn written_size(
    scratch: &Path,
    format: ExportFormat,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    options: &ExportOptions,
) -> Result<u64, String> {
    let path = scratch.join(format!("estimate.{}", extension(format)));
    nvp_io::write_image_linear_with(&path, width, height, pixels, options)
        .map_err(|e| e.to_string())?;
    let size = std::fs::metadata(&path)
        .map(|m| m.len())
        .map_err(|e| e.to_string());
    std::fs::remove_file(&path).ok();
    size
}

/// A block of the target picture: x, y, width, height.
pub type Block = (u32, u32, u32, u32);

/// The blocks a big target is sampled with, in target pixels, laid out as `columns` x `rows`, at
/// most `MAX_ESTIMATE_PIXELS` together.
pub fn sample_blocks(target: (u32, u32)) -> (u32, u32, Vec<Block>) {
    let (tw, th) = (target.0.max(1), target.1.max(1));
    let (bw, bh) = (SAMPLE_BLOCK.min(tw), SAMPLE_BLOCK.min(th));
    let mut cols = (tw / bw).clamp(1, 16);
    let mut rows = (th / bh).clamp(1, 16);
    let block = u64::from(bw) * u64::from(bh);
    while u64::from(cols) * u64::from(rows) * block > MAX_ESTIMATE_PIXELS {
        if cols >= rows && cols > 1 {
            cols -= 1;
        } else if rows > 1 {
            rows -= 1;
        } else {
            break;
        }
    }
    let mut blocks = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            // The middle of each grid cell.
            let cx = ((f64::from(c) + 0.5) * f64::from(tw) / f64::from(cols)) as i64;
            let cy = ((f64::from(r) + 0.5) * f64::from(th) / f64::from(rows)) as i64;
            let x = (cx - i64::from(bw / 2)).clamp(0, i64::from(tw - bw)) as u32;
            let y = (cy - i64::from(bh / 2)).clamp(0, i64::from(th - bh)) as u32;
            blocks.push((x, y, bw, bh));
        }
    }
    (cols, rows, blocks)
}

/// Makes the estimate. `stop` is asked between the steps; when it says so, `None`.
pub fn estimate(
    req: &Request,
    scratch: &Path,
    stop: &dyn Fn() -> bool,
) -> Option<Result<Estimate, String>> {
    let src = &req.source;
    let (tw, th) = (req.target.0.max(1), req.target.1.max(1));
    let total = u64::from(tw) * u64::from(th);
    if src.pixels.len() != src.width as usize * src.height as usize || src.width == 0 {
        return Some(Err("no picture to estimate".into()));
    }
    if total <= MAX_ESTIMATE_PIXELS {
        let (w, h, px) = prepare_in(
            src.pixels.clone(),
            src.width,
            src.height,
            (tw, th),
            req.background,
            req.options.blend,
        );
        if stop() {
            return None;
        }
        let bytes = written_size(scratch, req.format, w, h, &px, &req.options);
        // A reduced source only loses detail when the target is bigger than it.
        let method = if src.is_full() || (tw <= src.width && th <= src.height) {
            Method::Exact
        } else {
            Method::Reduced
        };
        return Some(bytes.map(|bytes| Estimate {
            bytes,
            method,
            encoded_pixels: total,
        }));
    }
    // Sampled: the blocks, each from its own part of the source at the target scale.
    let (cols, rows, blocks) = sample_blocks((tw, th));
    let (bw, bh) = (blocks[0].2, blocks[0].3);
    let (mw, mh) = (cols * bw, rows * bh);
    let mut mosaic = vec![[0.0f32; 4]; mw as usize * mh as usize];
    let (kx, ky) = (
        f64::from(src.width) / f64::from(tw),
        f64::from(src.height) / f64::from(th),
    );
    for (i, &(x, y, w, h)) in blocks.iter().enumerate() {
        if stop() {
            return None;
        }
        let sx = (f64::from(x) * kx).floor() as i32;
        let sy = (f64::from(y) * ky).floor() as i32;
        let sw = ((f64::from(w) * kx).round() as u32).max(1);
        let sh = ((f64::from(h) * ky).round() as u32).max(1);
        let Some(part) = nvp_raster::crop_resize_in(
            &src.pixels,
            src.width,
            src.height,
            (sx, sy, sw, sh),
            w,
            h,
            nvp_core::Resampler::Auto,
            req.options.blend,
        ) else {
            continue;
        };
        let (ox, oy) = ((i as u32 % cols) * bw, (i as u32 / cols) * bh);
        for row in 0..h {
            let from = (row * w) as usize;
            let to = ((oy + row) * mw + ox) as usize;
            mosaic[to..to + w as usize].copy_from_slice(&part[from..from + w as usize]);
        }
    }
    if let Some(bg) = req.background {
        nvp_raster::flatten_on_in(&mut mosaic, bg, req.options.blend);
    }
    if stop() {
        return None;
    }
    let sampled = match written_size(scratch, req.format, mw, mh, &mosaic, &req.options) {
        Ok(n) => n,
        Err(e) => return Some(Err(e)),
    };
    // The fixed part of every file: what a one-pixel picture with the same options takes.
    let fixed = written_size(scratch, req.format, 1, 1, &mosaic[..1], &req.options).unwrap_or(0);
    let per_pixel = sampled.saturating_sub(fixed) as f64 / f64::from(mw * mh);
    let bytes = fixed + (per_pixel * total as f64).round() as u64;
    Some(Ok(Estimate {
        bytes,
        method: Method::Sampled,
        encoded_pixels: u64::from(mw * mh) + 1,
    }))
}

/// The result of a byte-limit search over one setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The best setting tried: the largest value whose file is at most the limit, or the
    /// lowest value when none fits.
    pub value: u16,
    pub estimate: Estimate,
    /// False when even the lowest value is over the limit.
    pub fits: bool,
}

/// The generic byte-limit search: finds the largest `value` in `lowest..=start` for which
/// `probe(value)` (an estimate or a real file size) is at most `limit` bytes. The size is
/// assumed to grow with the value (JPEG quality, palette colours); the search is a binary one
/// and asks at most `2 + log2(start - lowest)` times. `probe` answers `None` when the work was
/// stopped, then so does this.
pub fn fit_under(
    limit: u64,
    lowest: u16,
    start: u16,
    probe: &mut dyn FnMut(u16) -> Option<Result<Estimate, String>>,
) -> Option<Result<Found, String>> {
    let lowest = lowest.min(start);
    let top = match probe(start)? {
        Ok(e) => e,
        Err(e) => return Some(Err(e)),
    };
    if top.bytes <= limit {
        return Some(Ok(Found {
            value: start,
            estimate: top,
            fits: true,
        }));
    }
    let low = match probe(lowest)? {
        Ok(e) => e,
        Err(e) => return Some(Err(e)),
    };
    if low.bytes > limit || lowest == start {
        return Some(Ok(Found {
            value: lowest,
            estimate: low,
            fits: false,
        }));
    }
    // `lo` fits, `hi` does not.
    let (mut lo, mut lo_est, mut hi) = (lowest, low, start);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        match probe(mid)? {
            Ok(e) if e.bytes <= limit => (lo, lo_est) = (mid, e),
            Ok(_) => hi = mid,
            Err(e) => return Some(Err(e)),
        }
    }
    Some(Ok(Found {
        value: lo,
        estimate: lo_est,
        fits: true,
    }))
}

/// Searches the highest JPEG quality (at most `start`, at least [`FIT_LOWEST_QUALITY`]) whose file
/// is at most `limit` bytes. Each step is an ordinary estimate.
pub fn fit_quality(
    req: &Request,
    limit: u64,
    start: u8,
    scratch: &Path,
    stop: &dyn Fn() -> bool,
) -> Option<Result<Fit, String>> {
    let start = start.clamp(FIT_LOWEST_QUALITY, 100);
    let mut probe = |q: u16| {
        let mut r = req.clone();
        r.options.jpeg_quality = q as u8;
        estimate(&r, scratch, stop)
    };
    let found = fit_under(
        limit,
        u16::from(FIT_LOWEST_QUALITY),
        u16::from(start),
        &mut probe,
    )?;
    Some(found.map(|f| Fit {
        quality: f.value as u8,
        estimate: f.estimate,
        fits: f.fits,
    }))
}

/// The lowest palette size the colour search goes down to.
pub const FIT_LOWEST_COLOURS: u16 = 8;

/// Searches the most colours (at most `start`, at least [`FIT_LOWEST_COLOURS`]) for which an
/// indexed PNG of the request is at most `limit` bytes. The request's format must be PNG.
#[cfg_attr(not(test), allow(dead_code))]
pub fn fit_colours(
    req: &Request,
    limit: u64,
    start: u16,
    scratch: &Path,
    stop: &dyn Fn() -> bool,
) -> Option<Result<Found, String>> {
    let start = start.clamp(FIT_LOWEST_COLOURS, 256);
    let mut probe = |n: u16| {
        let mut r = req.clone();
        r.options.indexed = Some(nvp_io::IndexedExport {
            colours: usize::from(n),
            ..Default::default()
        });
        estimate(&r, scratch, stop)
    };
    fit_under(limit, FIT_LOWEST_COLOURS, start, &mut probe)
}

/// A job for the worker.
enum Job {
    Estimate(u64, Request),
    Fit(u64, Request, u64, u8),
}

/// What the worker answers.
#[derive(Clone, Debug)]
pub enum Answer {
    Estimate(u64, Result<Estimate, String>),
    Fit(u64, Result<Fit, String>),
}

/// The thread that makes estimates. Dropping it ends the thread (it does not wait for it).
pub struct Worker {
    tx: Sender<Job>,
    rx: Receiver<Answer>,
    latest_estimate: Arc<AtomicU64>,
    latest_fit: Arc<AtomicU64>,
    next: u64,
}

impl Worker {
    /// Starts the thread; `notify` is called after every answer (a repaint of the window).
    pub fn start(notify: Option<Box<dyn Fn() + Send>>) -> Worker {
        let (tx, jobs) = channel::<Job>();
        let (answers, rx) = channel::<Answer>();
        let latest_estimate = Arc::new(AtomicU64::new(0));
        let latest_fit = Arc::new(AtomicU64::new(0));
        let (le, lf) = (latest_estimate.clone(), latest_fit.clone());
        let spawned = std::thread::Builder::new()
            .name("export-estimate".into())
            .spawn(move || {
                // An estimate nobody waits for: give way to the window and the export itself.
                let _ = nvp_raster::lower_thread_priority();
                let Ok(scratch) = nvp_guard::child::Scratch::new("norsevecpixel-estimate") else {
                    return;
                };
                while let Ok(first) = jobs.recv() {
                    // Only the newest request of each kind counts.
                    let (mut est, mut fit) = (None, None);
                    let mut take = |j: Job| match j {
                        Job::Estimate(..) => est = Some(j),
                        Job::Fit(..) => fit = Some(j),
                    };
                    take(first);
                    while let Ok(more) = jobs.try_recv() {
                        take(more);
                    }
                    let send = |a: Answer| {
                        if answers.send(a).is_ok()
                            && let Some(n) = &notify
                        {
                            n();
                        }
                    };
                    if let Some(Job::Fit(g, req, limit, start)) = fit {
                        let stop = || lf.load(Ordering::Relaxed) != g;
                        if let Some(r) = fit_quality(&req, limit, start, scratch.path(), &stop) {
                            send(Answer::Fit(g, r));
                        }
                    }
                    if let Some(Job::Estimate(g, req)) = est {
                        let stop = || le.load(Ordering::Relaxed) != g;
                        if let Some(r) = estimate(&req, scratch.path(), &stop) {
                            send(Answer::Estimate(g, r));
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            eprintln!("could not start the export estimate thread: {e}");
        }
        Worker {
            tx,
            rx,
            latest_estimate,
            latest_fit,
            next: 0,
        }
    }

    /// Asks for an estimate; older estimates still running stop. Returns its generation.
    pub fn estimate(&mut self, req: Request) -> u64 {
        self.next += 1;
        self.latest_estimate.store(self.next, Ordering::Relaxed);
        self.tx.send(Job::Estimate(self.next, req)).ok();
        self.next
    }

    /// Asks for the best JPEG quality under `limit` bytes, starting at `start`.
    pub fn fit(&mut self, req: Request, limit: u64, start: u8) -> u64 {
        self.next += 1;
        self.latest_fit.store(self.next, Ordering::Relaxed);
        self.tx.send(Job::Fit(self.next, req, limit, start)).ok();
        self.next
    }

    /// The answers that arrived, newest generations only.
    pub fn poll(&self) -> Vec<Answer> {
        let mut out = Vec::new();
        while let Ok(a) = self.rx.try_recv() {
            if self.is_current(&a) {
                out.push(a);
            }
        }
        out
    }

    /// Waits up to `limit` for the next current answer (tests).
    #[cfg(test)]
    pub fn wait(&self, limit: std::time::Duration) -> Option<Answer> {
        let end = std::time::Instant::now() + limit;
        loop {
            let left = end.checked_duration_since(std::time::Instant::now())?;
            match self.rx.recv_timeout(left) {
                Ok(a) if self.is_current(&a) => return Some(a),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    fn is_current(&self, a: &Answer) -> bool {
        match a {
            Answer::Estimate(g, _) => *g == self.latest_estimate.load(Ordering::Relaxed),
            Answer::Fit(g, _) => *g == self.latest_fit.load(Ordering::Relaxed),
        }
    }
}

/// `1.2 MB`, `640 KB`, `512 bytes` (decimal units, as file managers and upload limits count).
pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if bytes < 1000 {
        format!("{bytes} bytes")
    } else if b < 1e6 {
        format!("{:.0} KB", b / 1e3)
    } else if b < 1e9 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.2} GB", b / 1e9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A photo-like picture: a smooth gradient with seeded noise.
    pub(crate) fn photo(w: u32, h: u32, noise: f32) -> Vec<[f32; 4]> {
        let mut seed = 0x9E37_79B9u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) - 0.5
        };
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                let c = |v: f32| v.clamp(0.0, 1.0);
                [
                    c(fx * 0.8 + 0.1),
                    c(fy * 0.6 + 0.2),
                    c((fx + fy) * 0.4),
                    1.0,
                ]
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|p| {
                let n = rnd() * noise;
                [
                    (p[0] + n).clamp(0.0, 1.0),
                    (p[1] + n).clamp(0.0, 1.0),
                    (p[2] - n).clamp(0.0, 1.0),
                    1.0,
                ]
            })
            .collect()
    }

    fn source(w: u32, h: u32, noise: f32) -> Arc<Source> {
        Arc::new(Source {
            width: w,
            height: h,
            pixels: photo(w, h, noise),
            canvas: (w, h),
        })
    }

    fn scratch() -> nvp_guard::child::Scratch {
        nvp_guard::child::Scratch::new("nvp-estimate-test").unwrap()
    }

    fn real_size(req: &Request, dir: &Path) -> u64 {
        let (w, h, px) = prepare(
            req.source.pixels.clone(),
            req.source.width,
            req.source.height,
            req.target,
            req.background,
        );
        let path = dir.join(format!("real.{}", extension(req.format)));
        nvp_io::write_image_linear_with(&path, w, h, &px, &req.options).unwrap();
        std::fs::metadata(&path).unwrap().len()
    }

    fn req(src: &Arc<Source>, format: ExportFormat, target: (u32, u32), q: u8) -> Request {
        Request {
            source: src.clone(),
            format,
            options: ExportOptions {
                jpeg_quality: q,
                ..Default::default()
            },
            target,
            background: (format == ExportFormat::Jpeg).then_some([255, 255, 255]),
        }
    }

    #[test]
    fn a_small_picture_is_estimated_by_its_real_file() {
        let s = scratch();
        let src = source(300, 200, 0.1);
        for (format, target) in [
            (ExportFormat::Png, (300, 200)),
            (ExportFormat::Jpeg, (150, 100)),
            (ExportFormat::WebP, (300, 200)),
            (ExportFormat::Tiff, (600, 400)),
        ] {
            let r = req(&src, format, target, 80);
            let e = estimate(&r, s.path(), &|| false).unwrap().unwrap();
            assert_eq!(e.method, Method::Exact, "{format:?}");
            assert_eq!(e.bytes, real_size(&r, s.path()), "{format:?}: exact");
            assert_eq!(e.encoded_pixels, u64::from(target.0) * u64::from(target.1));
        }
    }

    #[test]
    fn jpeg_estimates_grow_with_the_quality() {
        let s = scratch();
        let src = source(640, 360, 0.15);
        let mut last = 0;
        for q in [10, 30, 50, 70, 85, 95, 100] {
            let e = estimate(
                &req(&src, ExportFormat::Jpeg, (640, 360), q),
                s.path(),
                &|| false,
            )
            .unwrap()
            .unwrap();
            assert!(e.bytes > last, "quality {q}: {} after {last}", e.bytes);
            last = e.bytes;
        }
        // Sampled estimates of a big target grow too.
        let big = source(2400, 1600, 0.15);
        let mut last = 0;
        for q in [20, 60, 90] {
            let e = estimate(
                &req(&big, ExportFormat::Jpeg, (2400, 1600), q),
                s.path(),
                &|| false,
            )
            .unwrap()
            .unwrap();
            assert_eq!(e.method, Method::Sampled);
            assert!(e.bytes > last, "quality {q}");
            last = e.bytes;
        }
    }

    #[test]
    fn big_pictures_are_sampled_with_bounded_work_and_land_near_the_real_file() {
        let s = scratch();
        for (noise, format) in [
            (0.12, ExportFormat::Jpeg),
            (0.12, ExportFormat::Png),
            (0.0, ExportFormat::Png),
            (0.05, ExportFormat::WebP),
        ] {
            let src = source(2000, 1300, noise);
            let r = req(&src, format, (2000, 1300), 85);
            let e = estimate(&r, s.path(), &|| false).unwrap().unwrap();
            assert_eq!(e.method, Method::Sampled);
            assert!(
                e.encoded_pixels <= MAX_ESTIMATE_PIXELS + 1,
                "{} pixels written",
                e.encoded_pixels
            );
            let real = real_size(&r, s.path()) as f64;
            let ratio = e.bytes as f64 / real;
            eprintln!("{format:?} noise {noise}: estimate / real = {ratio:.3}");
            assert!(
                (0.67..=1.5).contains(&ratio),
                "{format:?} noise {noise}: estimate {} real {real} ({ratio:.2})",
                e.bytes
            );
        }
    }

    #[test]
    fn uneven_pictures_are_estimated_within_a_third() {
        // Flat colour with a noisy patch and a sharp-edged band: the detail is not spread evenly.
        let s = scratch();
        let (w, h) = (2200, 1400);
        let noisy = photo(w, h, 0.3);
        let pixels: Vec<[f32; 4]> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .zip(noisy)
            .map(|((x, y), n)| {
                if (300..900).contains(&x) && (200..700).contains(&y) {
                    n
                } else if (y / 37) % 2 == 0 && x > 1500 {
                    [0.9, 0.1, 0.1, 1.0]
                } else {
                    [0.2, 0.3, 0.4, 1.0]
                }
            })
            .collect();
        let src = Arc::new(Source {
            width: w,
            height: h,
            pixels,
            canvas: (w, h),
        });
        for format in [ExportFormat::Jpeg, ExportFormat::Png, ExportFormat::WebP] {
            let r = req(&src, format, (w, h), 85);
            let e = estimate(&r, s.path(), &|| false).unwrap().unwrap();
            let ratio = e.bytes as f64 / real_size(&r, s.path()) as f64;
            eprintln!("uneven {format:?}: estimate / real = {ratio:.3}");
            assert!((0.67..=1.5).contains(&ratio), "{format:?}: {ratio:.2}");
        }
    }

    #[test]
    fn sample_blocks_stay_inside_the_picture_and_within_the_budget() {
        for target in [(1, 1), (20000, 60), (60, 20000), (5000, 5000), (1300, 1000)] {
            let (cols, rows, blocks) = sample_blocks(target);
            assert_eq!(blocks.len() as u32, cols * rows);
            let area: u64 = blocks.iter().map(|b| u64::from(b.2) * u64::from(b.3)).sum();
            assert!(area <= MAX_ESTIMATE_PIXELS, "{target:?}: {area}");
            for &(x, y, w, h) in &blocks {
                assert!(x + w <= target.0 && y + h <= target.1, "{target:?}");
            }
        }
    }

    #[test]
    fn a_stopped_estimate_answers_nothing_and_a_reduced_source_is_marked() {
        let s = scratch();
        let src = source(400, 300, 0.1);
        let r = req(&src, ExportFormat::Png, (400, 300), 90);
        assert!(estimate(&r, s.path(), &|| true).is_none());
        // A reduced copy of a 1600 x 1200 canvas, made bigger again: marked as such.
        let reduced = Arc::new(Source {
            canvas: (1600, 1200),
            ..Source {
                width: 400,
                height: 300,
                pixels: photo(400, 300, 0.1),
                canvas: (400, 300),
            }
        });
        let e = estimate(
            &req(&reduced, ExportFormat::Png, (800, 600), 90),
            s.path(),
            &|| false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(e.method, Method::Reduced);
        let e = estimate(
            &req(&reduced, ExportFormat::Png, (200, 150), 90),
            s.path(),
            &|| false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            e.method,
            Method::Exact,
            "smaller than the copy: nothing is missing"
        );
    }

    #[test]
    fn the_quality_search_finds_the_best_quality_under_the_limit() {
        let s = scratch();
        let src = source(1280, 720, 0.2);
        let r = req(&src, ExportFormat::Jpeg, (1280, 720), 92);
        let full = estimate(&r, s.path(), &|| false).unwrap().unwrap().bytes;
        let limit = full * 6 / 10;
        let fit = fit_quality(&r, limit, 92, s.path(), &|| false)
            .unwrap()
            .unwrap();
        assert!(fit.fits && fit.estimate.bytes <= limit, "{fit:?}");
        assert!(fit.quality < 92);
        // One step higher is over the limit.
        let mut up = r.clone();
        up.options.jpeg_quality = fit.quality + 1;
        assert!(estimate(&up, s.path(), &|| false).unwrap().unwrap().bytes > limit);
        // A generous limit keeps the start; an impossible one says it does not fit.
        let easy = fit_quality(&r, full * 2, 92, s.path(), &|| false)
            .unwrap()
            .unwrap();
        assert_eq!((easy.quality, easy.fits), (92, true));
        let hard = fit_quality(&r, 1000, 92, s.path(), &|| false)
            .unwrap()
            .unwrap();
        assert_eq!((hard.quality, hard.fits), (FIT_LOWEST_QUALITY, false));
    }

    fn fake(bytes: u64) -> Option<Result<Estimate, String>> {
        Some(Ok(Estimate {
            bytes,
            method: Method::Exact,
            encoded_pixels: 1,
        }))
    }

    #[test]
    fn the_generic_search_finds_the_largest_value_that_fits_in_few_probes() {
        for limit in [0u64, 99, 100, 2500, 9999, 10_000, 99_999] {
            let mut asked = 0;
            let mut probe = |v: u16| {
                asked += 1;
                fake(u64::from(v) * 100)
            };
            let f = fit_under(limit, 8, 100, &mut probe).unwrap().unwrap();
            let want = (limit / 100).clamp(8, 100) as u16;
            assert_eq!(f.value, want, "limit {limit}");
            assert_eq!(f.fits, limit >= 800, "limit {limit}");
            assert!(asked <= 10, "{asked} probes for limit {limit}");
        }
        // Stopped work answers nothing; a failing encoder is an error; a one-value range works.
        assert!(fit_under(5, 1, 9, &mut |_| None).is_none());
        assert!(
            fit_under(5, 1, 9, &mut |_| Some(Err("no".into())))
                .unwrap()
                .is_err()
        );
        let one = fit_under(5, 9, 3, &mut |v| fake(u64::from(v)))
            .unwrap()
            .unwrap();
        assert_eq!((one.value, one.fits), (3, true));
    }

    #[test]
    fn the_colour_search_shrinks_an_indexed_png_under_the_limit() {
        let s = scratch();
        let src = source(256, 256, 0.3);
        let r = req(&src, ExportFormat::Png, (256, 256), 92);
        let mut full = r.clone();
        full.options.indexed = Some(nvp_io::IndexedExport::default());
        let big = estimate(&full, s.path(), &|| false).unwrap().unwrap().bytes;
        let limit = big * 7 / 10;
        let f = fit_colours(&r, limit, 256, s.path(), &|| false)
            .unwrap()
            .unwrap();
        assert!(
            f.fits && f.estimate.bytes <= limit && f.value < 256,
            "{f:?}"
        );
        let hard = fit_colours(&r, 50, 256, s.path(), &|| false)
            .unwrap()
            .unwrap();
        assert_eq!((hard.value, hard.fits), (FIT_LOWEST_COLOURS, false));
    }

    #[test]
    fn the_worker_answers_only_the_newest_request() {
        let mut w = Worker::start(None);
        let src = source(300, 200, 0.1);
        let old = w.estimate(req(&src, ExportFormat::Png, (300, 200), 90));
        let new = w.estimate(req(&src, ExportFormat::Jpeg, (300, 200), 50));
        assert!(new > old);
        match w.wait(std::time::Duration::from_secs(20)) {
            Some(Answer::Estimate(g, Ok(e))) => {
                assert_eq!(g, new);
                assert_eq!(e.method, Method::Exact);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            w.poll().is_empty(),
            "the old request answered nothing current"
        );
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(640_000), "640 KB");
        assert_eq!(human_size(1_234_567), "1.2 MB");
        assert_eq!(human_size(9_005_951), "9.0 MB");
    }
}
