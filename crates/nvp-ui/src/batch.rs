//! Batch processing: every picture of a folder goes through a macro and is written to another
//! folder. The work (`run`) knows nothing about the window; the window starts it on a thread and
//! reads the progress from `Shared`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use nvp_core::{Document, LayerKind, MacroStep};
use nvp_io::ExportOptions;

use crate::macrorun::run_steps;

/// What the output files are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    WebP,
    Tiff,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Png, Format::Jpeg, Format::WebP, Format::Tiff];

    pub fn label(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::WebP => "WebP",
            Format::Tiff => "TIFF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::WebP => "webp",
            Format::Tiff => "tif",
        }
    }
}

/// Everything a run needs.
#[derive(Clone, Debug)]
pub struct Job {
    pub input: PathBuf,
    pub output: PathBuf,
    pub steps: Vec<MacroStep>,
    pub format: Format,
    pub jpeg_quality: u8,
    /// Added to the file name before the extension (`photo` -> `photo_web.jpg`).
    pub suffix: String,
    /// Write over files that are already in the output folder (otherwise they are skipped).
    pub overwrite: bool,
}

/// Progress, shared between the worker and the window.
#[derive(Default)]
pub struct Shared {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub written: AtomicUsize,
    pub skipped: AtomicUsize,
    pub cancel: AtomicBool,
    pub finished: AtomicBool,
    /// "name: why" for every file that could not be processed.
    pub failures: Mutex<Vec<String>>,
}

/// File extensions the batch reads.
const READABLE: &[&str] = &["png", "jpg", "jpeg", "webp", "tif", "tiff"];

/// The pictures in `dir` (not in folders below it), sorted by name.
pub fn pictures_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| READABLE.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    found.sort();
    found
}

/// The pictures that are not in the output folder when it lies inside the input folder.
fn is_inside(path: &Path, dir: &Path) -> bool {
    path.parent().is_some_and(|p| p == dir)
}

/// Runs the job; stops early when `shared.cancel` is set. Sets `finished` at the end.
pub fn run(job: &Job, shared: &Shared) {
    let files = pictures_in(&job.input)
        .into_iter()
        .filter(|p| !is_inside(p, &job.output))
        .collect::<Vec<_>>();
    shared.total.store(files.len(), Ordering::SeqCst);
    let mut used: Vec<PathBuf> = Vec::new();
    if let Err(e) = std::fs::create_dir_all(&job.output) {
        fail(shared, "output folder", &e.to_string());
        shared.finished.store(true, Ordering::SeqCst);
        return;
    }
    for file in files {
        if shared.cancel.load(Ordering::SeqCst) {
            break;
        }
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let target = unused_name(job, &file, &mut used);
        if target.exists() && !job.overwrite {
            shared.skipped.fetch_add(1, Ordering::SeqCst);
        } else {
            match process(job, &file, &target) {
                Ok(()) => {
                    shared.written.fetch_add(1, Ordering::SeqCst);
                }
                Err(why) => fail(shared, &name, &why),
            }
        }
        shared.done.fetch_add(1, Ordering::SeqCst);
    }
    shared.finished.store(true, Ordering::SeqCst);
}

fn fail(shared: &Shared, name: &str, why: &str) {
    if let Ok(mut f) = shared.failures.lock() {
        f.push(format!("{name}: {why}"));
    }
}

/// The output path for `file`; two inputs that would get the same name get `-2`, `-3`, ...
fn unused_name(job: &Job, file: &Path, used: &mut Vec<PathBuf>) -> PathBuf {
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "picture".into());
    let ext = job.format.extension();
    let mut n = 1;
    loop {
        let tail = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        let candidate = job.output.join(format!("{stem}{}{tail}.{ext}", job.suffix));
        if !used.contains(&candidate) {
            used.push(candidate.clone());
            return candidate;
        }
        n += 1;
    }
}

/// One picture: read it, run the steps, write the result.
fn process(job: &Job, file: &Path, target: &Path) -> Result<(), String> {
    let img = nvp_io::read_image(file).map_err(|e| e.to_string())?;
    let (img, _) = img.fit_within(nvp_core::macros::MAX_RESIZE_SIDE);
    let mut doc = Document::new(img.width, img.height, 72.0);
    // A picture opened in the program blends like other programs do (see
    // `Ui::blend_like_other_programs`): the batch gives what the same steps give in the window.
    let mut colour = doc.colour().clone();
    colour.blend = nvp_core::BlendSpace::Srgb;
    doc.set_colour(colour);
    let id = doc
        .add_layer(None, "Background", LayerKind::Pixel)
        .map_err(|e| e.to_string())?;
    if let Some(pixels) = doc.pixels_mut(id) {
        pixels.blit_rgba8(0, 0, img.width, img.height, &img.data);
    }
    run_steps(&mut doc, &job.steps).map_err(|e| e.to_string())?;
    let (w, h) = doc.canvas_size();
    let mut pixels = nvp_raster::composite_document(&doc);
    if job.format == Format::Jpeg {
        nvp_raster::flatten_on_in(&mut pixels, [255, 255, 255], doc.blend_space());
    }
    let options = ExportOptions {
        jpeg_quality: job.jpeg_quality.clamp(1, 100),
        blend: doc.blend_space(),
        ..ExportOptions::default()
    };
    // Written to a temporary name first (same extension, so the format is found from it) and
    // renamed, inside a guarded call: a broken run never leaves half a picture under the final
    // name.
    crate::guardio::write_part("export.image", target, |part| {
        nvp_io::write_image_linear_with(part, w, h, &pixels, &options)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Filter, ResizeTo};

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvp-batch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn picture(path: &Path, w: u32, h: u32) {
        let px: Vec<[f32; 4]> = (0..w * h)
            .map(|i| [(i % w) as f32 / w as f32, 0.2, 0.5, 1.0])
            .collect();
        nvp_io::write_png_linear(path, w, h, &px).unwrap();
    }

    fn job(input: &Path, output: &Path, steps: Vec<MacroStep>) -> Job {
        Job {
            input: input.into(),
            output: output.into(),
            steps,
            format: Format::Png,
            jpeg_quality: 90,
            suffix: "_web".into(),
            overwrite: false,
        }
    }

    #[test]
    fn a_folder_is_resized_into_another_and_failures_are_listed() {
        let dir = scratch("a");
        let (input, output) = (dir.join("in"), dir.join("out"));
        std::fs::create_dir_all(&input).unwrap();
        picture(&input.join("one.png"), 80, 40);
        picture(&input.join("two.png"), 20, 60);
        std::fs::write(input.join("broken.png"), b"not a picture").unwrap();
        std::fs::write(input.join("notes.txt"), b"ignored").unwrap();
        let shared = Shared::default();
        let mut j = job(
            &input,
            &output,
            vec![MacroStep::Resize(
                ResizeTo::LongSide(40),
                nvp_core::Resampler::Auto,
            )],
        );
        j.steps.push(MacroStep::Adjust {
            kind: "invert".into(),
            params: nvp_core::Adjustment::default_for("invert")
                .unwrap()
                .params(),
        });
        run(&j, &shared);
        assert!(shared.finished.load(Ordering::SeqCst));
        assert_eq!(shared.total.load(Ordering::SeqCst), 3);
        assert_eq!(shared.written.load(Ordering::SeqCst), 2);
        let failures = shared.failures.lock().unwrap().clone();
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].starts_with("broken.png"));
        let one = nvp_io::read_image(&output.join("one_web.png")).unwrap();
        assert_eq!((one.width, one.height), (40, 20));
        let two = nvp_io::read_image(&output.join("two_web.png")).unwrap();
        assert_eq!((two.width, two.height), (13, 40));
        // No temporary files are left behind.
        let left: Vec<_> = std::fs::read_dir(&output)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_files_are_skipped_unless_overwriting_and_names_do_not_clash() {
        let dir = scratch("b");
        let (input, output) = (dir.join("in"), dir.join("out"));
        std::fs::create_dir_all(&input).unwrap();
        picture(&input.join("a.png"), 8, 8);
        let grey = vec![[0.5f32, 0.5, 0.5, 1.0]; 64];
        nvp_io::write_image_linear(&input.join("a.jpg"), 8, 8, &grey).unwrap();
        let steps = vec![MacroStep::ApplyFilter {
            target: nvp_core::LayerTarget::Top,
            kind: "gaussian_blur".into(),
            params: Filter::GaussianBlur { radius: 1.0 }.params(),
        }];
        let first = Shared::default();
        run(&job(&input, &output, steps.clone()), &first);
        assert_eq!(first.written.load(Ordering::SeqCst), 2);
        assert!(output.join("a_web.png").exists() && output.join("a_web-2.png").exists());
        let again = Shared::default();
        run(&job(&input, &output, steps.clone()), &again);
        assert_eq!(again.skipped.load(Ordering::SeqCst), 2);
        assert_eq!(again.written.load(Ordering::SeqCst), 0);
        let mut over = job(&input, &output, steps);
        over.overwrite = true;
        let third = Shared::default();
        run(&over, &third);
        assert_eq!(third.written.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelling_stops_before_the_next_picture() {
        let dir = scratch("c");
        let (input, output) = (dir.join("in"), dir.join("out"));
        std::fs::create_dir_all(&input).unwrap();
        picture(&input.join("a.png"), 8, 8);
        let shared = Shared::default();
        shared.cancel.store(true, Ordering::SeqCst);
        run(&job(&input, &output, vec![]), &shared);
        assert_eq!(shared.written.load(Ordering::SeqCst), 0);
        assert!(shared.finished.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
