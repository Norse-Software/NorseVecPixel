//! Picture previews for the file dialogs. Decoding happens on two background threads so a
//! folder of big photos never stalls the window; a preview appears when it is ready.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use egui::{ColorImage, TextureHandle, TextureOptions};

/// Longest side of a preview in pixels.
const SIDE: u32 = 192;
/// When this many previews are held, the oldest ones are dropped.
const MAX_CACHED: usize = 400;

struct Done {
    path: PathBuf,
    result: Option<nvp_io::Thumbnail>,
}

enum Slot {
    Pending,
    Ready(TextureHandle, (u32, u32)),
    Failed,
}

pub struct Thumbs {
    jobs: mpsc::Sender<PathBuf>,
    done: mpsc::Receiver<Done>,
    cache: HashMap<PathBuf, Slot>,
}

/// Whether a file name looks like something `nvp_io::thumbnail` can preview.
pub fn previewable(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        [
            "png", "jpg", "jpeg", "webp", "tif", "tiff", "gif", "jxl", "svg", "svgz", "nvp", "ora",
            "kra", "xcf", "pdf", "ai", "eps", "epsf", "ps", "dxf",
        ]
        .iter()
        .any(|x| e.eq_ignore_ascii_case(x))
    })
}

/// How many decoder threads the next `Thumbs` starts (a preference, read at startup).
static THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(2);

/// Sets how many decoder threads picture previews use.
pub fn set_threads(n: usize) {
    THREADS.store(n.clamp(1, 8), std::sync::atomic::Ordering::Relaxed);
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let (jobs, job_rx) = mpsc::channel::<PathBuf>();
        let (done_tx, done) = mpsc::channel::<Done>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        for _ in 0..THREADS.load(std::sync::atomic::Ordering::Relaxed).max(1) {
            let (job_rx, done_tx, ctx) = (job_rx.clone(), done_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                // Previews appear when they are ready; the window and the reader processes
                // this thread starts run before it (the processes inherit the lower priority).
                let _ = nvp_raster::lower_thread_priority();
                loop {
                    // Take one job at a time; the lock is released before decoding.
                    let path = match job_rx.lock() {
                        Ok(rx) => rx.recv(),
                        Err(_) => return,
                    };
                    let Ok(path) = path else { return };
                    // A decoder that panics on a hostile file only loses that preview; one that
                    // kills the process is remembered by the crash journal and its file is not
                    // previewed again (`guardio::thumbnail_blocked`).
                    let result = if crate::guardio::thumbnail_blocked(&path) {
                        None
                    } else {
                        crate::guardio::read("thumb.preview", &path, || {
                            nvp_io::thumbnail(&path, SIDE)
                        })
                        .ok()
                    };
                    if done_tx.send(Done { path, result }).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self {
            jobs,
            done,
            cache: HashMap::new(),
        }
    }

    /// The preview of `path` and the picture's own size, once it is ready. The first call for a
    /// file starts the work.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path) -> Option<(TextureHandle, (u32, u32))> {
        while let Ok(done) = self.done.try_recv() {
            let slot = match done.result {
                Some(t) => {
                    let image = ColorImage::from_rgba_unmultiplied(
                        [t.width as usize, t.height as usize],
                        &t.rgba,
                    );
                    let tex = ctx.load_texture(
                        format!("thumb:{}", done.path.display()),
                        image,
                        TextureOptions::LINEAR,
                    );
                    Slot::Ready(tex, t.original)
                }
                None => Slot::Failed,
            };
            self.cache.insert(done.path, slot);
        }
        match self.cache.get(path) {
            Some(Slot::Ready(tex, size)) => Some((tex.clone(), *size)),
            Some(Slot::Pending | Slot::Failed) => None,
            None => {
                if self.cache.len() >= MAX_CACHED {
                    self.cache
                        .retain(|_, s| matches!(s, Slot::Pending | Slot::Failed));
                }
                self.cache.insert(path.to_path_buf(), Slot::Pending);
                let _ = self.jobs.send(path.to_path_buf());
                None
            }
        }
    }

    /// Whether the file is known not to have a preview (it could not be decoded).
    pub fn failed(&self, path: &Path) -> bool {
        matches!(self.cache.get(path), Some(Slot::Failed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_picture_files_are_previewed() {
        for ok in [
            "a.png", "B.JPG", "c.jpeg", "d.webp", "e.tif", "f.TIFF", "g.svg", "h.nvp", "i.ora",
            "j.KRA",
        ] {
            assert!(previewable(Path::new(ok)), "{ok}");
        }
        for no in ["b.psd", "c.txt", "d", "png"] {
            assert!(!previewable(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn a_preview_arrives_from_the_background_and_bad_files_fail_quietly() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("nvp-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let png = dir.join("p.png");
        let px = vec![nvp_color::rgba8_to_linear([1, 2, 3, 255]); 300 * 150];
        nvp_io::write_image_linear(&png, 300, 150, &px).expect("png");
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"nope").expect("bad");

        let mut thumbs = Thumbs::new(&ctx);
        assert!(
            thumbs.get(&ctx, &png).is_none(),
            "not ready on the first call"
        );
        let _ = thumbs.get(&ctx, &bad);
        let mut ready = None;
        for _ in 0..200 {
            ready = thumbs.get(&ctx, &png);
            if ready.is_some() && thumbs.failed(&bad) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (tex, original) = ready.expect("the preview arrives");
        assert_eq!(original, (300, 150));
        assert_eq!(tex.size(), [192, 96]);
        assert!(thumbs.failed(&bad));
        assert!(thumbs.get(&ctx, &bad).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
