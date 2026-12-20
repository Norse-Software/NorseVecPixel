//! The thin layer between the program and `nvp-guard` (the crash guard): every file
//! reader the interface calls goes through [`read`], and the start-up window offers the files that
//! were being opened when the program last ended without warning.
//!
//! Rules:
//! * isolation is PER FILE, never per format: a panic in one SVG fails that call only, and the next
//!   SVG is read normally (`nvp_guard::isolate` has no breaker);
//! * the reader runs on a worker thread with a 64 MB stack, so deep nesting has room; the interface
//!   waits for it, as it always did;
//! * each call is marked in the crash journal with the file's key and path while it runs; a process
//!   that dies there (stack overflow, abort, out-of-memory kill) is found at the next start
//!   ([`crashed_imports`]).
//!
//! The agent API wraps its handlers in its own `catch_unwind`; a reader panic is already an ordinary
//! error here, so the two never meet. To remove the guard, make [`read`] call `f` directly and
//! [`crashed_imports`] return nothing.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use nvp_guard::ProblemList;

use crate::app::Ui;

#[cfg(test)]
thread_local! {
    /// A list that tests use instead of the process-wide one (per test thread).
    static TEST_LIST: std::cell::RefCell<Option<ProblemList>> = const { std::cell::RefCell::new(None) };
}

/// The lasting list of files that crashed a guarded call (`nvp_guard::ProblemList`, kept in the
/// guard's state folder). `None` without a process-wide guard (tests, `--version`).
fn with_list<R>(f: impl FnOnce(&mut ProblemList) -> R) -> Option<R> {
    #[cfg(test)]
    if TEST_LIST.with(|t| t.borrow().is_some()) {
        return TEST_LIST.with(|t| t.borrow_mut().as_mut().map(f));
    }
    static LIST: OnceLock<Option<Mutex<ProblemList>>> = OnceLock::new();
    let list = LIST
        .get_or_init(|| nvp_guard::global().map(|g| Mutex::new(ProblemList::load(g.state_dir()))));
    let mut guard = list.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut guard))
}

/// Runs a guarded call that works on the file `path`; the shared body of [`read`] and [`write`].
fn guarded<T: Send, E: std::fmt::Display>(
    feature: &str,
    path: &Path,
    f: impl FnOnce() -> Result<T, E> + Send,
) -> Result<T, String> {
    let call = nvp_guard::Call::file(feature, path);
    match nvp_guard::isolate(&call, || f().map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(failed) => Err(failed.to_string()),
    }
}

/// Runs a file reader as a guarded call of `feature` (for example `import.svg`) for `path`. A panic
/// inside it comes back as an error message; its own error is turned into text. A file that was on
/// the lasting problem list and is read without trouble is taken off it.
pub(crate) fn read<T: Send, E: std::fmt::Display>(
    feature: &str,
    path: &Path,
    f: impl FnOnce() -> Result<T, E> + Send,
) -> Result<T, String> {
    let out = guarded(feature, path, f);
    if out.is_ok() && feature.starts_with("import.") && !feature.ends_with(".picture") {
        forget_file(path);
    }
    out
}

/// Runs an exporter or saver (`export.png`, `export.nvp` ...) as a guarded call for the output file
/// `path`: a panic becomes an error message (the document stays as it was) and a call that kills the
/// process is offered at the next start. The closure must write atomically itself through
/// `nvp_core::atomicfile` (as `.nvp`, PSD, ORA and PDF do); for writers that create the file
/// directly use [`write_part`].
pub(crate) fn write<T: Send, E: std::fmt::Display>(
    feature: &str,
    path: &Path,
    f: impl FnOnce() -> Result<T, E> + Send,
) -> Result<T, String> {
    guarded(feature, path, f)
}

/// The temporary name next to `path` that [`write_part`] writes to (`.part-<name>`: the extension
/// stays last, so a writer that picks its format from it still works).
pub(crate) fn part_name(path: &Path) -> PathBuf {
    nvp_core::atomicfile::temp_path(path)
}

/// Like [`write`] for a writer that creates its file directly: it gets a temporary name next to
/// `path`, which is renamed over `path` only after the writer succeeded. A panic or an error removes
/// the temporary file, so neither a half file nor a damaged older file is left under `path`.
pub(crate) fn write_part<T: Send, E: std::fmt::Display>(
    feature: &str,
    path: &Path,
    f: impl FnOnce(&Path) -> Result<T, E> + Send,
) -> Result<T, String> {
    let tmp = part_name(path);
    let out = guarded(feature, path, || f(&tmp));
    match out {
        // Flushed to the disk before the rename, and the folder after it.
        Ok(v) => match nvp_core::atomicfile::commit(&tmp, path) {
            Ok(()) => Ok(v),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e.to_string())
            }
        },
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Takes `path` off the lasting problem list (every reader entry that matches it as it is now).
fn forget_file(path: &Path) {
    with_list(|l| {
        while let Some(id) = l.find_file("import.", path).map(|p| p.id.clone()) {
            l.remove(&id);
        }
    });
}

/// True when a preview of `path` crashed the program before (the file is unchanged since).
pub(crate) fn thumbnail_blocked(path: &Path) -> bool {
    with_list(|l| l.find_file("thumb.", path).is_some()).unwrap_or(false)
}

/// True when reading `path` crashed the program before and the file is unchanged since.
pub(crate) fn is_known_problem(path: &Path) -> bool {
    with_list(|l| l.find_file("import.", path).is_some()).unwrap_or(false)
}

/// Like [`read`] for data that is not a file (SVG text sent by an agent): the same worker thread
/// and panic isolation, no crash-journal mark because there is no file to offer again.
pub(crate) fn read_data<T: Send, E: std::fmt::Display>(
    feature: &str,
    f: impl FnOnce() -> Result<T, E> + Send,
) -> Result<T, String> {
    let call = nvp_guard::Call::new(feature);
    match nvp_guard::isolate(&call, || f().map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(failed) => Err(failed.to_string()),
    }
}

// ---------------------------------------------------------------------------------------------
// The readers and writers that run in a CHILD PROCESS when isolation is on (`crate::isolate`):
// the one seam for them. Without isolation (unit tests, `NORSEVECPIXEL_ISOLATE=0`) each one is
// the guarded in-process read it always was.

use crate::isolate::{self, Answer, IsoError, Picture};

/// The answer of a child that was not the kind asked for.
fn unexpected() -> IsoError {
    IsoError::Stopped(nvp_guard::child::Stopped::Crashed(
        "it answered with the wrong kind of result".into(),
    ))
}

/// Takes `path` off the problem list after an isolated read that went well.
fn done<T>(path: &Path, r: Result<T, IsoError>) -> Result<T, IsoError> {
    if r.is_ok() {
        forget_file(path);
    }
    r
}

/// Reads a picture: floating point (HDR, 32-bit TIFF, EXR) when `float`, else 16 bits, else 8
/// bits; a float or 16-bit picture with a side above `max_side` is read as the next kind.
pub(crate) fn read_picture(path: &Path, max_side: u32, float: bool) -> Result<Picture, String> {
    if isolate::enabled() {
        let job = format!("picture:{max_side}:{}", if float { "f" } else { "n" });
        let r = isolate::run(&job, path, None).and_then(|a| match a {
            Answer::Float(i) => Ok(Picture::Float(i)),
            Answer::Deep(i) => Ok(Picture::Deep(i)),
            Answer::Plain(i) => Ok(Picture::Plain(i)),
            _ => Err(unexpected()),
        });
        return done(path, r).map_err(String::from);
    }
    let fits = |w: u32, h: u32| w <= max_side && h <= max_side;
    if float
        && let Some(d) = read("import.image", path, || nvp_io::read_image_f32(path))
            .ok()
            .flatten()
            .filter(|d| fits(d.width, d.height))
    {
        return Ok(Picture::Float(d));
    }
    if let Some(d) = read("import.image", path, || nvp_io::read_image16(path))
        .ok()
        .flatten()
        .filter(|d| fits(d.width, d.height))
    {
        return Ok(Picture::Deep(d));
    }
    read("import.image", path, || nvp_io::read_image(path)).map(Picture::Plain)
}

/// An isolated job whose answer is an 8-bit picture.
fn plain(job: &str, path: &Path) -> Result<nvp_io::Rgba8Image, IsoError> {
    let r = isolate::run(job, path, None).and_then(|a| match a {
        Answer::Plain(i) => Ok(i),
        _ => Err(unexpected()),
    });
    done(path, r)
}

/// An SVG drawn as one picture (fitted within `fit` when given).
pub(crate) fn read_svg_picture(
    path: &Path,
    fit: Option<(u32, u32)>,
) -> Result<nvp_io::Rgba8Image, String> {
    if isolate::enabled() {
        let job = match fit {
            Some((w, h)) => format!("svg-picture:{w}x{h}"),
            None => "svg-picture:".to_string(),
        };
        return plain(&job, path).map_err(String::from);
    }
    read("import.svg.picture", path, || {
        nvp_io::svg::rasterize(path, fit)
    })
}

/// An SVG as editable shapes. With isolation the child first reads the file as a PROBE (its
/// result cannot travel); only when that ended normally is it read here.
pub(crate) fn read_svg_shapes(path: &Path) -> Result<nvp_io::svg_shapes::SvgShapes, IsoError> {
    if isolate::enabled() {
        match isolate::run("svg-shapes", path, None)? {
            Answer::Nothing => {}
            _ => return Err(unexpected()),
        }
    }
    read("import.svg", path, || {
        nvp_io::svg_shapes::import_shapes(path)
    })
    .map_err(IsoError::Reader)
}

/// An SVG as editable shapes for placing on a canvas of `fit` pixels, and the scale it will be
/// placed at. The file is parsed once here (the size decides the scale during that parse, see
/// `import_shapes_fitted`); with isolation the child probes it once before, with the same
/// fitted parse. That is the fewest parses the isolation design allows: the shape tree cannot
/// travel from the child.
pub(crate) fn read_svg_shapes_fitted(
    path: &Path,
    fit: (u32, u32),
) -> Result<(nvp_io::svg_shapes::SvgShapes, f32), IsoError> {
    if isolate::enabled() {
        let job = format!("svg-shapes-fit:{}x{}", fit.0, fit.1);
        match isolate::run(&job, path, None)? {
            Answer::Nothing => {}
            _ => return Err(unexpected()),
        }
    }
    read("import.svg", path, || {
        nvp_io::svg_shapes::import_shapes_fitted(path, fit)
    })
    .map_err(IsoError::Reader)
}

/// A PDF (or a PDF-compatible `.ai` file) read as pages of items. With isolation the child
/// first makes the same import as a PROBE (the item tree cannot travel); only when that ended
/// normally is the file read here.
pub(crate) fn read_pdf(
    path: &Path,
    opts: &nvp_io::pdf_import::PdfOptions,
) -> Result<nvp_io::pdf_import::PdfDrawing, IsoError> {
    if isolate::enabled() {
        let job = format!("pdf:{}", isolate::pdf_arg(opts));
        match isolate::run(&job, path, None)? {
            Answer::Notes(_) => {}
            _ => return Err(unexpected()),
        }
    }
    read("import.pdf", path, || {
        nvp_io::pdf_import::import(path, opts)
    })
    .map_err(IsoError::Reader)
}

/// How many pages a PDF has (read in a child process with isolation on).
pub(crate) fn pdf_page_count(path: &Path) -> Result<usize, String> {
    if isolate::enabled() {
        let r = isolate::run("pdf-count", path, None).and_then(|a| match a {
            Answer::Notes(n) => n
                .first()
                .and_then(|v| v.parse().ok())
                .ok_or_else(unexpected),
            _ => Err(unexpected()),
        });
        return r.map_err(String::from);
    }
    read("import.pdf", path, || nvp_io::pdf_import::page_count(path))
}

/// A layered file (`psd`, `ora`, `kra`, `xcf`, or `anim` = an animated GIF/PNG/WebP, one layer per
/// frame) as a document and the things it could not carry over.
pub(crate) fn read_layered(
    kind: &str,
    path: &Path,
) -> Result<(nvp_core::Document, Vec<String>), String> {
    if isolate::enabled() {
        let r = isolate::run(kind, path, None).and_then(|a| match a {
            Answer::Doc(d, w) => Ok((*d, w)),
            _ => Err(unexpected()),
        });
        return done(path, r).map_err(String::from);
    }
    match kind {
        "psd" => {
            read("import.psd", path, || nvp_io::psd::import(path)).map(|i| (i.doc, i.warnings))
        }
        "ora" => read("import.ora", path, || nvp_io::openraster::import(path))
            .map(|i| (i.doc, i.warnings)),
        "anim" => read("import.anim", path, || nvp_io::animation::import(path))
            .map(|i| (i.doc, i.warnings)),
        "xcf" => {
            read("import.xcf", path, || nvp_io::xcf::import(path)).map(|i| (i.doc, i.warnings))
        }
        _ => read("import.kra", path, || nvp_io::kra::import(path)).map(|i| (i.doc, i.warnings)),
    }
}

/// The merged picture of an OpenRaster (`ora`), KRA (`kra`) or XCF (`xcf`, drawn from its layers)
/// file.
pub(crate) fn read_merged(kind: &str, path: &Path) -> Result<nvp_io::Rgba8Image, String> {
    if isolate::enabled() {
        return plain(&format!("{kind}-flat"), path).map_err(String::from);
    }
    if kind == "ora" {
        read("import.ora.picture", path, || {
            nvp_io::openraster::read_flat(path, false)
        })
    } else if kind == "xcf" {
        read("import.xcf.picture", path, || nvp_io::xcf::read_flat(path))
    } else {
        read("import.kra.picture", path, || {
            nvp_io::kra::read_flat(path, false)
        })
    }
}

/// The embedded JPEG preview `jpeg` of the RAW file `path`, decoded. The child finds the
/// preview in the file again by itself.
pub(crate) fn read_raw_preview(path: &Path, jpeg: &[u8]) -> Result<nvp_io::Rgba8Image, String> {
    if isolate::enabled() {
        return plain("raw-preview", path).map_err(String::from);
    }
    read("import.raw.preview", path, || {
        nvp_io::decode_image_bytes(jpeg, 200_000_000)
    })
}

/// Writes `doc` as a layered file (`psd` or `ora`) to `path`. With isolation the document goes
/// to the child as an `.nvp` in a private folder and the child writes the file (atomically, as
/// the writers do: `.part-<name>` then a rename); a child that is stopped leaves the old file
/// untouched and its temporary file is removed here.
pub(crate) fn write_layered(
    kind: &str,
    path: &Path,
    doc: &nvp_core::Document,
) -> Result<Vec<String>, String> {
    if isolate::enabled() {
        let feature = format!("export.{kind}");
        let scratch =
            nvp_guard::child::Scratch::new("norsevecpixel-iso").map_err(|e| e.to_string())?;
        let input = scratch.path().join("document.nvp");
        // Writing our own format is the one step that stays here (it is what saving does).
        write(&feature, path, || nvp_io::nvp::save(&input, doc))?;
        let r = isolate::run(&format!("write-{kind}"), &input, Some(path)).and_then(|a| match a {
            Answer::Notes(n) => Ok(n),
            _ => Err(unexpected()),
        });
        if r.is_err() {
            let _ = std::fs::remove_file(part_name(path));
        }
        return r.map_err(String::from);
    }
    if kind == "psd" {
        write("export.psd", path, || nvp_io::psd::export(path, doc))
    } else {
        write("export.ora", path, || nvp_io::openraster::export(path, doc))
    }
}

/// A file that crashed the program (a reader or a writer), from the lasting problem list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashedImport {
    /// The guarded call (`import.svg`, `import.psd`, `import.svg.picture`, `export.png` ...).
    pub feature: String,
    pub path: PathBuf,
    /// The call's id in the list (`<feature>:<file key>`).
    pub id: String,
}

impl CrashedImport {
    /// Whether the program was writing this file (an export or a save), not reading it.
    pub fn is_export(&self) -> bool {
        self.feature.starts_with("export.")
    }

    /// Whether the file can be opened as a flat picture by another reader instead: an SVG drawn by
    /// the renderer, the merged picture of an OpenRaster or KRA file.
    pub fn can_open_flat(&self) -> bool {
        matches!(
            self.feature.as_str(),
            "import.svg" | "import.ora" | "import.kra" | "import.xcf"
        )
    }
}

/// The files to show in the start-up window: the calls the last run died in (taken from the
/// process-wide guard and added to the lasting list) plus the files still on the list that the
/// person has not skipped. Asked once at start.
pub fn crashed_imports() -> Vec<CrashedImport> {
    let Some(g) = nvp_guard::global() else {
        return Vec::new();
    };
    let mut found = g.take_crashed("import.");
    found.extend(g.take_crashed("export."));
    found.extend(g.take_crashed("thumb."));
    with_list(|l| ingest(l, found)).unwrap_or_default()
}

/// Puts the crashed calls on the list and returns what the start-up window shows. Thumbnail
/// crashes are listed (so the file is not previewed again) but never shown. A writer that died
/// leaves its temporary `.part-` file next to the target: it is removed here.
pub(crate) fn ingest(list: &mut ProblemList, found: Vec<nvp_guard::Crash>) -> Vec<CrashedImport> {
    for c in found {
        let Some(path) = c.note.map(PathBuf::from) else {
            continue;
        };
        if !list.add(&c.id, &path) {
            continue;
        }
        if c.id.starts_with("thumb.") {
            list.acknowledge(&c.id);
        }
        if c.id.starts_with("export.") {
            let _ = std::fs::remove_file(part_name(&path));
        }
    }
    list.unseen(&["import.", "export."])
        .into_iter()
        .map(|p| CrashedImport {
            feature: p.feature().to_string(),
            id: p.id,
            path: p.path,
        })
        .collect()
}

/// Remembers that the person has seen this entry in the start-up window (Skip, Try again).
fn acknowledge(id: &str) {
    with_list(|l| l.acknowledge(id));
}

/// Whether a file can be shown as a flat picture instead (an SVG, an ORA or a KRA file).
fn flat_capable(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["svg", "svgz", "ora", "kra", "xcf"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

impl Ui {
    /// Opens a file as one flat picture with the reader that does not build layers or shapes: the
    /// rasterised SVG, the merged picture of an OpenRaster or KRA file.
    pub fn open_flat(&mut self, path: &Path) -> Result<String, String> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let img = match ext.as_str() {
            "svg" | "svgz" => read_svg_picture(path, None)?,
            "ora" => read_merged("ora", path)?,
            "kra" => read_merged("kra", path)?,
            "xcf" => read_merged("xcf", path)?,
            _ => return Err("this kind of file cannot be opened as a flat picture".into()),
        };
        self.open_image(img);
        self.saved_revision = 0;
        self.import_notes = vec![format!(
            "{} was opened as a flat picture because the program stopped while reading it last \
             time.",
            path.display()
        )];
        self.recent.push(path);
        Ok(format!("Opened {} as a picture", path.display()))
    }

    /// True (and the warning window is asked for) when `path` is on the lasting problem list and
    /// unchanged since, unless the person already chose "Open anyway" for it. Called first thing by
    /// `open_any`, so File > Open, drag and drop, Open Recent and the start-up window all pass here.
    pub(crate) fn known_problem_blocks(&mut self, path: &Path) -> bool {
        if self.problem_ok.as_deref() == Some(path) {
            self.problem_ok = None;
            return false;
        }
        if is_known_problem(path) {
            self.known_problem = Some(path.to_path_buf());
            return true;
        }
        false
    }
}

/// The start-up window "Known problem files": files that stopped the program (reading, or writing
/// an export), and the warning shown when one of them is opened again.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    warning(ctx, app);
    let Some(mut items) = app.crashed_imports.take() else {
        return;
    };
    let mut act: Option<(usize, u8)> = None;
    let title = "A file stopped the program";
    crate::dialogshell::window(ctx, title, title).show(ctx, |ui| {
        crate::dialogshell::title_row(ui, title, None, false);
        ui.label(
            "Norse Vecpixel closed without warning while it was working on these files. \
                 Known problem files:",
        );
        for (i, item) in items.iter().enumerate() {
            ui.separator();
            ui.label(item.path.display().to_string());
            if item.is_export() {
                ui.label(
                    "It was being written. A file with this name may be incomplete; export \
                         it again in another format if it happens again.",
                );
            } else {
                ui.label("It was being opened.");
            }
            ui.horizontal(|ui| {
                if !item.is_export() {
                    if item.can_open_flat() && ui.button("Open as a picture instead").clicked() {
                        act = Some((i, 0));
                    }
                    if ui.button("Try again").clicked() {
                        act = Some((i, 1));
                    }
                }
                if ui.button("Skip").clicked() {
                    act = Some((i, 2));
                }
            });
        }
    });
    if let Some((i, what)) = act {
        let item = items.remove(i);
        acknowledge(&item.id);
        let result = match what {
            0 => Some(app.open_flat(&item.path)),
            1 => {
                app.problem_ok = Some(item.path.clone());
                let r = app.open_any(&item.path);
                app.problem_ok = None;
                Some(r)
            }
            _ => None,
        };
        if let Some(r) = result {
            app.message = Some(r.unwrap_or_else(|e| format!("Cannot open: {e}")));
        }
    }
    if !items.is_empty() {
        app.crashed_imports = Some(items);
    }
}

/// "This file crashed the program before; open anyway?"
fn warning(ctx: &egui::Context, app: &mut Ui) {
    let Some(path) = app.known_problem.clone() else {
        return;
    };
    // 0 = nothing yet, 1 = as a picture, 2 = anyway, 3 = cancel.
    let mut choice = 0u8;
    let title = "This file crashed the program before";
    crate::dialogshell::window(ctx, title, title).show(ctx, |ui| {
        if crate::dialogshell::title_row(ui, title, None, true) {
            choice = 3;
        }
        ui.label(path.display().to_string());
        ui.label(
            "Reading it stopped Norse Vecpixel last time, and the file has not changed since. \
                 Open it anyway?",
        );
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                if flat_capable(&path)
                    && ui
                        .add(crate::dialogshell::primary_button(
                            "Open as a picture instead",
                        ))
                        .clicked()
                {
                    choice = 1;
                }
                if ui
                    .add(crate::dialogshell::secondary_button("Open anyway"))
                    .clicked()
                {
                    choice = 2;
                }
                if ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked()
                {
                    choice = 3;
                }
            },
        );
    });
    if choice == 0 {
        return;
    }
    app.known_problem = None;
    let result = match choice {
        1 => Some(app.open_flat(&path)),
        2 => {
            app.problem_ok = Some(path.clone());
            let r = app.open_any(&path);
            app.problem_ok = None;
            Some(r)
        }
        _ => None,
    };
    if let Some(r) = result {
        app.message = Some(r.unwrap_or_else(|e| format!("Cannot open: {e}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvp-guardio-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_panic_inside_a_reader_becomes_an_error_message() {
        let p = Path::new("/nowhere/bad.svg");
        let r: Result<u8, String> = read("import.svg", p, || -> Result<u8, String> {
            panic!("the parser fell over")
        });
        let e = r.unwrap_err();
        assert!(
            e.contains("internal error") && e.contains("the parser fell over"),
            "{e}"
        );
        // The next file of the same kind is read normally: nothing was switched off.
        assert_eq!(read("import.svg", p, || Ok::<_, String>(5)), Ok(5));
        // The reader's own error is kept as text.
        assert_eq!(
            read("import.svg", p, || Err::<u8, _>("no <svg> element")),
            Err("no <svg> element".to_string())
        );
    }

    #[test]
    fn opening_a_file_whose_reader_panics_leaves_the_program_working() {
        // A real reader that panics is hard to provoke on purpose, so the guarded path is shown
        // with a reader that does: the error reaches the caller as a message.
        let mut ui = Ui::new();
        let dir = temp("open");
        let p = dir.join("x.nvp");
        std::fs::write(&p, b"not a zip").unwrap();
        let e = ui.open_any(&p).unwrap_err();
        assert!(!e.is_empty());
        let r: Result<(), String> = read("import.nvp", &p, || -> Result<(), String> {
            let v: Vec<u8> = Vec::new();
            let _ = v[std::hint::black_box(3)];
            Ok(())
        });
        assert!(r.unwrap_err().contains("internal error"));
        assert!(ui.open_any(&p).is_err(), "still answers after the panic");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unfinished_import_is_offered_once_with_the_right_choices() {
        let dir = temp("journal");
        let svg = dir.join("poster.svg");
        std::fs::write(
            &svg,
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#,
        )
        .unwrap();
        let key = nvp_guard::Call::file("import.svg", &svg)
            .key_text()
            .unwrap()
            .to_string();
        nvp_guard::journal::write_marker(
            &dir.join("state/journal"),
            4_194_303,
            &key,
            Some(&svg.to_string_lossy()),
            1,
        );
        let g = nvp_guard::GuardBuilder::new("t")
            .state_dir(dir.join("state"))
            .start();
        assert!(g.crashed_last_time(&key));
        let mut list = ProblemList::load(Some(&dir.join("state")));
        let found = ingest(&mut list, g.take_crashed("import."));
        assert_eq!(
            found,
            vec![CrashedImport {
                feature: "import.svg".into(),
                path: svg.clone(),
                id: key.clone(),
            }]
        );
        assert!(found[0].can_open_flat());
        assert!(
            !CrashedImport {
                feature: "import.svg.picture".into(),
                path: svg.clone(),
                id: String::new(),
            }
            .can_open_flat(),
            "the flat reader itself crashed: do not offer it again"
        );
        assert!(g.take_crashed("import.").is_empty(), "asked once");
        // The list outlives the journal: a later start shows it again until it is skipped.
        let mut later = ProblemList::load(Some(&dir.join("state")));
        assert_eq!(ingest(&mut later, Vec::new()), found);
        later.acknowledge(&key);
        assert!(ingest(&mut later, Vec::new()).is_empty());
        assert!(
            later.find_file("import.", &svg).is_some(),
            "still listed for the warning on open"
        );

        let mut ui = Ui::new();
        let msg = ui.open_flat(&svg).unwrap();
        assert!(msg.contains("as a picture"));
        assert_eq!(ui.doc.canvas_size(), (20, 10));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_writer_that_panics_leaves_no_half_file_and_keeps_the_old_one() {
        let dir = temp("write");
        let out = dir.join("out.png");
        std::fs::write(&out, b"old good file").unwrap();
        let r: Result<(), String> = write_part("export.image", &out, |tmp| -> Result<(), String> {
            std::fs::write(tmp, b"half a fi").unwrap();
            panic!("the encoder fell over");
        });
        assert!(r.unwrap_err().contains("internal error"));
        assert_eq!(std::fs::read(&out).unwrap(), b"old good file");
        assert!(!part_name(&out).exists(), "the temporary file is removed");
        // An ordinary error does the same.
        let r = write_part("export.image", &out, |tmp| {
            std::fs::write(tmp, b"x").unwrap();
            Err::<(), _>("disk full")
        });
        assert_eq!(r, Err("disk full".to_string()));
        assert!(!part_name(&out).exists());
        assert_eq!(std::fs::read(&out).unwrap(), b"old good file");
        // Success replaces the file; the extension stays last in the temporary name.
        assert!(part_name(&out).to_string_lossy().ends_with(".part-out.png"));
        write_part("export.image", &out, |tmp| {
            assert_eq!(tmp.extension().unwrap(), "png");
            std::fs::write(tmp, b"new")
        })
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"new");
        assert!(!part_name(&out).exists());
        // A panicking saver is an error message too, and the next save works.
        let r: Result<(), String> = write("export.nvp", &out, || -> Result<(), String> {
            panic!("saver")
        });
        assert!(r.is_err());
        assert_eq!(write("export.nvp", &out, || Ok::<_, String>(2)), Ok(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crashed_export_is_offered_without_retry_and_its_part_file_goes() {
        let dir = temp("export");
        let out = dir.join("poster.png");
        std::fs::write(part_name(&out), b"half").unwrap();
        let mut list = ProblemList::load(None);
        let crash = |id: &str, p: &Path| nvp_guard::Crash {
            id: id.into(),
            at_ms: None,
            note: Some(p.to_string_lossy().into_owned()),
        };
        let pic = dir.join("big.tif");
        let shown = ingest(
            &mut list,
            vec![
                crash("export.image:aa", &out),
                crash("thumb.preview:bb", &pic),
            ],
        );
        assert_eq!(shown.len(), 1, "a thumbnail crash is listed, never shown");
        assert!(shown[0].is_export() && !shown[0].can_open_flat());
        assert!(!part_name(&out).exists());
        assert_eq!(list.items().len(), 2);
        assert!(list.unseen(&["thumb."]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_crashed_a_preview_is_not_previewed_again() {
        let dir = temp("thumb");
        let pic = dir.join("big.png");
        std::fs::write(&pic, b"not really").unwrap();
        let mut list = ProblemList::load(None);
        assert!(!thumbnail_blocked(&pic), "no list, nothing blocked");
        let id = format!("thumb.preview:{}", nvp_guard::file_key(&pic));
        list.add(&id, &pic);
        TEST_LIST.with(|t| *t.borrow_mut() = Some(list));
        assert!(thumbnail_blocked(&pic));
        assert!(
            !is_known_problem(&pic),
            "a preview crash does not warn on open"
        );
        std::fs::write(&pic, b"edited, so another file now").unwrap();
        assert!(!thumbnail_blocked(&pic));
        TEST_LIST.with(|t| *t.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_a_known_problem_file_asks_first_and_a_good_open_clears_it() {
        let dir = temp("known");
        let png = dir.join("p.png");
        let px = vec![nvp_color::rgba8_to_linear([9, 8, 7, 255]); 6 * 4];
        nvp_io::write_image_linear(&png, 6, 4, &px).unwrap();
        let id = format!("import.image:{}", nvp_guard::file_key(&png));
        let mut list = ProblemList::load(None);
        list.add(&id, &png);
        TEST_LIST.with(|t| *t.borrow_mut() = Some(list));

        let mut ui = Ui::new();
        let r = ui.open_any(&png);
        assert!(r.is_err(), "the warning comes first");
        assert_eq!(ui.known_problem.as_deref(), Some(png.as_path()));
        let before = ui.doc.canvas_size();
        assert_ne!(before, (6, 4), "nothing was opened yet");

        // "Open anyway": opens, and the file is no longer a known problem.
        ui.known_problem = None;
        ui.problem_ok = Some(png.clone());
        ui.open_any(&png).unwrap();
        assert_eq!(ui.doc.canvas_size(), (6, 4));
        assert!(ui.problem_ok.is_none(), "the permission is used once");
        assert!(!is_known_problem(&png));
        assert_eq!(
            TEST_LIST.with(|t| t.borrow().as_ref().map(|l| l.items().len())),
            Some(0)
        );
        // Opened again later: no warning.
        ui.open_any(&png).unwrap();
        assert!(ui.known_problem.is_none());

        // A file that changed since it crashed is not warned about.
        let mut list = ProblemList::load(None);
        list.add(&id, &png);
        TEST_LIST.with(|t| *t.borrow_mut() = Some(list));
        nvp_io::write_image_linear(&png, 7, 4, &vec![[0.5, 0.5, 0.5, 1.0]; 28]).unwrap();
        assert!(!ui.known_problem_blocks(&png));
        TEST_LIST.with(|t| *t.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
