//! PROCESS-ISOLATED file readers and writers: a risky reader runs in a child process of the same
//! program (`norsevecpixel --isolated <job> <input> <output> [<target>]`), watched by the parent
//! with a time and a memory limit (`nvp_guard::child`). An out-of-memory kill, an abort or an
//! endless loop then ends the child only; the parent gets an ordinary error message and the
//! person's open documents are untouched. See `docs/ISOLATION.md`.
//!
//! TRANSPORT: the child writes its answer to a file in a private 0700 scratch folder (never a
//! pipe: answers are pictures of up to gigabytes, and a file needs no reader thread while the
//! parent polls the child). The answer is a small binary format of our own (below); layered
//! documents (PSD, OpenRaster, KRA) are carried as an `.nvp` written next to it, the program's
//! own lossless format, so nothing new has to be serialised.
//!
//! The SVG SHAPE import has no serialisable result (its tree holds shapes, texts, symbols ...), so
//! for it the child is a PROBE: it runs the very same import and throws the result away; only when
//! that ended normally does the parent import the file itself. The readers are deterministic, so a
//! file the child read within its limits does not stop the parent.
//!
//! Isolation is ON only when the program set the child program at start ([`use_current_exe`],
//! called by `main` for window and headless runs). Unit tests, which have no such program, read
//! in-process through `guardio` as before. `NORSEVECPIXEL_ISOLATE=0` turns it off;
//! `NORSEVECPIXEL_ISOLATE_SECONDS` and `NORSEVECPIXEL_ISOLATE_MB` change the limits.
//!
//! Answer file: `NVPISO1\n`, a status byte (0 = done, 1 = the reader's own error, followed by its
//! text), then a tag and its data, little endian:
//! * 1 = 8-bit picture: width u32, height u32, profile (flag u8 + string), count u64, bytes;
//! * 2 = 16-bit picture: the same with u16 values; 3 = float picture: width, height, count, f32s;
//! * 4 = nothing (a probe that passed); 5 = document: strings (count u32, then each), the
//!   document is `<output>.nvp`; 6 = notes: strings.
//!
//! Strings are a u32 length + UTF-8. Every size is checked against what is left of the file.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use nvp_core::Document;
use nvp_guard::child::{Limits, Scratch, Stopped};
use nvp_io::{Rgba8Image, Rgba16Image, Rgba32Image};

/// The first bytes of an answer file.
const MAGIC: &[u8; 8] = b"NVPISO1\n";
/// The longest side a picture answer may have.
const MAX_SIDE: u32 = 200_000;

/// The program that runs as the child, when isolation is on.
static CHILD_EXE: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
/// Limits set by a test or by the program (`None` = the standard ones and the environment).
static LIMITS: OnceLock<Mutex<Option<Limits>>> = OnceLock::new();

fn exe_slot() -> &'static Mutex<Option<PathBuf>> {
    CHILD_EXE.get_or_init(|| Mutex::new(None))
}

/// Turns isolation on with this program as the child (`main` does it with its own path), or off.
pub fn set_child_exe(exe: Option<PathBuf>) {
    *exe_slot().lock().unwrap_or_else(|e| e.into_inner()) = exe;
}

/// Turns isolation on with the running program as the child, unless `NORSEVECPIXEL_ISOLATE=0`.
pub fn use_current_exe() {
    if std::env::var("NORSEVECPIXEL_ISOLATE").is_ok_and(|v| v == "0") {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        set_child_exe(Some(exe));
    }
}

/// The child program when isolation is on.
pub(crate) fn child_exe() -> Option<PathBuf> {
    exe_slot().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether readers run in a child process.
pub(crate) fn enabled() -> bool {
    child_exe().is_some()
}

/// Sets the limits of every child run (`None` = standard).
pub fn set_limits(limits: Option<Limits>) {
    *LIMITS
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = limits;
}

/// The limits used now: set ones, else the standard ones changed by the environment.
pub(crate) fn limits() -> Limits {
    if let Some(l) = *LIMITS
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    {
        return l;
    }
    let mut l = Limits::standard();
    if let Some(s) = env_number("NORSEVECPIXEL_ISOLATE_SECONDS") {
        l.time = Duration::from_secs(s.clamp(1, 3600));
    }
    if let Some(mb) = env_number("NORSEVECPIXEL_ISOLATE_MB") {
        l.memory = mb.clamp(64, 1 << 20) << 20;
    }
    l
}

fn env_number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// A picture as the readers give it.
pub(crate) enum Picture {
    Float(Rgba32Image),
    Deep(Rgba16Image),
    Plain(Rgba8Image),
}

/// What a child answered.
pub(crate) enum Answer {
    Plain(Rgba8Image),
    Deep(Rgba16Image),
    Float(Rgba32Image),
    Nothing,
    Doc(Box<Document>, Vec<String>),
    Notes(Vec<String>),
}

/// Why an isolated job gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IsoError {
    /// The reader itself said no (a damaged file ...): its own message.
    Reader(String),
    /// The child was stopped or died.
    Stopped(Stopped),
}

impl std::fmt::Display for IsoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IsoError::Reader(e) => f.write_str(e),
            IsoError::Stopped(s) => s.fmt(f),
        }
    }
}

impl From<IsoError> for String {
    fn from(e: IsoError) -> String {
        e.to_string()
    }
}

impl IsoError {
    /// True when the child ran out of time (trying another reader of the same parser is then
    /// pointless).
    pub(crate) fn is_timeout(&self) -> bool {
        matches!(self, IsoError::Stopped(Stopped::Time(_)))
    }
}

/// Runs `job` on `input` in a child process (with `target` for writers) and returns its answer.
/// Needs isolation to be on.
pub(crate) fn run(job: &str, input: &Path, target: Option<&Path>) -> Result<Answer, IsoError> {
    let exe = child_exe().ok_or_else(|| {
        IsoError::Stopped(Stopped::NotStarted("isolation is not switched on".into()))
    })?;
    let scratch = Scratch::new("norsevecpixel-iso")
        .map_err(|e| IsoError::Stopped(Stopped::NotStarted(e.to_string())))?;
    run_in(&exe, job, input, target, limits(), &scratch)
}

/// [`run`] with an explicit program, limits and scratch folder (tests).
pub(crate) fn run_in(
    exe: &Path,
    job: &str,
    input: &Path,
    target: Option<&Path>,
    limits: Limits,
    scratch: &Scratch,
) -> Result<Answer, IsoError> {
    let out = scratch.path().join("answer.bin");
    let mut args = vec![
        "--isolated".to_string(),
        job.to_string(),
        input.to_string_lossy().into_owned(),
        out.to_string_lossy().into_owned(),
    ];
    if let Some(t) = target {
        args.push(t.to_string_lossy().into_owned());
    }
    let done =
        nvp_guard::child::run(exe, &args, limits, scratch.path()).map_err(IsoError::Stopped)?;
    let bytes = std::fs::read(&out).unwrap_or_default();
    if done.code != 0 || bytes.is_empty() {
        let last = done.stderr.lines().last().unwrap_or("").trim().to_string();
        let why = if done.code == 0 {
            "it gave no answer".to_string()
        } else if last.is_empty() {
            format!("exit code {}", done.code)
        } else {
            format!("exit code {}: {}", done.code, last)
        };
        return Err(IsoError::Stopped(Stopped::Crashed(why)));
    }
    let doc_path = nvp_of(&out);
    decode(&bytes, &doc_path)
}

/// Where a document answer is written: next to the answer file.
fn nvp_of(out: &Path) -> PathBuf {
    out.with_extension("nvp")
}

// ---------------------------------------------------------------------------------------------
// The answer format.

fn put_u32(v: &mut Vec<u8>, n: u32) {
    v.extend_from_slice(&n.to_le_bytes());
}

fn put_str(v: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let b = &b[..b.len().min(1 << 20)];
    put_u32(v, b.len() as u32);
    v.extend_from_slice(b);
}

fn put_strs(v: &mut Vec<u8>, list: &[String]) {
    let list = &list[..list.len().min(10_000)];
    put_u32(v, list.len() as u32);
    for s in list {
        put_str(v, s);
    }
}

fn put_profile(v: &mut Vec<u8>, p: &Option<String>) {
    match p {
        Some(s) => {
            v.push(1);
            put_str(v, s);
        }
        None => v.push(0),
    }
}

/// Encodes a done answer (status 0). Documents are written by the caller to `<output>.nvp`.
pub(crate) fn encode(answer: &Answer) -> Vec<u8> {
    let mut v = MAGIC.to_vec();
    v.push(0);
    match answer {
        Answer::Plain(img) => {
            v.push(1);
            put_u32(&mut v, img.width);
            put_u32(&mut v, img.height);
            put_profile(&mut v, &img.source_profile);
            v.extend_from_slice(&(img.data.len() as u64).to_le_bytes());
            v.extend_from_slice(&img.data);
        }
        Answer::Deep(img) => {
            v.push(2);
            put_u32(&mut v, img.width);
            put_u32(&mut v, img.height);
            put_profile(&mut v, &img.source_profile);
            v.extend_from_slice(&(img.data.len() as u64).to_le_bytes());
            v.reserve(img.data.len() * 2);
            for x in &img.data {
                v.extend_from_slice(&x.to_le_bytes());
            }
        }
        Answer::Float(img) => {
            v.push(3);
            put_u32(&mut v, img.width);
            put_u32(&mut v, img.height);
            v.extend_from_slice(&(img.data.len() as u64).to_le_bytes());
            v.reserve(img.data.len() * 4);
            for x in &img.data {
                v.extend_from_slice(&x.to_le_bytes());
            }
        }
        Answer::Nothing => v.push(4),
        Answer::Doc(_, warnings) => {
            v.push(5);
            put_strs(&mut v, warnings);
        }
        Answer::Notes(notes) => {
            v.push(6);
            put_strs(&mut v, notes);
        }
    }
    v
}

/// Encodes the reader's own error (status 1).
pub(crate) fn encode_error(why: &str) -> Vec<u8> {
    let mut v = MAGIC.to_vec();
    v.push(1);
    v.extend_from_slice(why.as_bytes());
    v
}

/// A bounds-checked reader over an answer.
struct Cursor<'a> {
    b: &'a [u8],
}

fn bad(why: &str) -> IsoError {
    IsoError::Stopped(Stopped::Crashed(format!("its answer is damaged: {why}")))
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], IsoError> {
        if n > self.b.len() {
            return Err(bad("too short"));
        }
        let (a, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(a)
    }

    fn u8(&mut self) -> Result<u8, IsoError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, IsoError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, IsoError> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }

    fn string(&mut self) -> Result<String, IsoError> {
        let n = self.u32()? as usize;
        let b = self.take(n)?;
        String::from_utf8(b.to_vec()).map_err(|_| bad("text is not UTF-8"))
    }

    fn strings(&mut self) -> Result<Vec<String>, IsoError> {
        let n = self.u32()? as usize;
        if n > 10_000 {
            return Err(bad("too many notes"));
        }
        (0..n).map(|_| self.string()).collect()
    }

    fn profile(&mut self) -> Result<Option<String>, IsoError> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.string()?)),
            _ => Err(bad("profile flag")),
        }
    }

    /// Width, height and the value count, checked: count = w x h x 4, sides within the limit,
    /// and `size` bytes per value left in the answer.
    fn picture_head(&mut self, profile: bool, size: usize) -> Result<PicHead, IsoError> {
        let w = self.u32()?;
        let h = self.u32()?;
        let profile = if profile { self.profile()? } else { None };
        let count = self.u64()?;
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return Err(bad("picture size"));
        }
        if count != u64::from(w) * u64::from(h) * 4 {
            return Err(bad("value count does not match the size"));
        }
        if count.saturating_mul(size as u64) != self.b.len() as u64 {
            return Err(bad("picture data length"));
        }
        Ok(PicHead {
            w,
            h,
            profile,
            count: count as usize,
        })
    }
}

struct PicHead {
    w: u32,
    h: u32,
    profile: Option<String>,
    count: usize,
}

/// Decodes an answer; `doc_path` is where a document answer's `.nvp` is.
pub(crate) fn decode(bytes: &[u8], doc_path: &Path) -> Result<Answer, IsoError> {
    let mut c = Cursor { b: bytes };
    if c.take(MAGIC.len())? != MAGIC {
        return Err(bad("not an answer"));
    }
    match c.u8()? {
        0 => {}
        1 => return Err(IsoError::Reader(String::from_utf8_lossy(c.b).into_owned())),
        _ => return Err(bad("status")),
    }
    let answer = match c.u8()? {
        1 => {
            let p = c.picture_head(true, 1)?;
            Answer::Plain(Rgba8Image {
                width: p.w,
                height: p.h,
                data: c.take(p.count)?.to_vec(),
                source_profile: p.profile,
            })
        }
        2 => {
            let p = c.picture_head(true, 2)?;
            let raw = c.take(p.count * 2)?;
            Answer::Deep(Rgba16Image {
                width: p.w,
                height: p.h,
                data: raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .collect(),
                source_profile: p.profile,
            })
        }
        3 => {
            let p = c.picture_head(false, 4)?;
            let raw = c.take(p.count * 4)?;
            Answer::Float(Rgba32Image {
                width: p.w,
                height: p.h,
                data: raw
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect(),
            })
        }
        4 => Answer::Nothing,
        5 => {
            let warnings = c.strings()?;
            let doc = nvp_io::nvp::load(doc_path)
                .map_err(|e| bad(&format!("the document could not be read back: {e}")))?;
            Answer::Doc(Box::new(doc), warnings)
        }
        6 => Answer::Notes(c.strings()?),
        _ => return Err(bad("unknown kind")),
    };
    if !c.b.is_empty() && !matches!(answer, Answer::Plain(_)) {
        return Err(bad("bytes left over"));
    }
    Ok(answer)
}

/// A short, comparable description of an answer: kind, size and a hash of the pixels (for a
/// document: of its composite). For tests that compare the child with an in-process read.
fn describe(a: &Answer) -> String {
    fn fnv(bytes: impl Iterator<Item = u8>) -> u64 {
        bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }
    match a {
        Answer::Plain(i) => format!(
            "plain {}x{} {:?} {:016x}",
            i.width,
            i.height,
            i.source_profile,
            fnv(i.data.iter().copied())
        ),
        Answer::Deep(i) => format!(
            "deep {}x{} {:016x}",
            i.width,
            i.height,
            fnv(i.data.iter().flat_map(|v| v.to_le_bytes()))
        ),
        Answer::Float(i) => format!(
            "float {}x{} {:016x}",
            i.width,
            i.height,
            fnv(i.data.iter().flat_map(|v| v.to_le_bytes()))
        ),
        Answer::Nothing => "nothing".into(),
        Answer::Doc(d, w) => {
            let (cw, ch) = d.canvas_size();
            let px = nvp_raster::composite_document(d);
            format!(
                "document {cw}x{ch} {} layers {:016x} {w:?}",
                d.roots().len(),
                fnv(px
                    .iter()
                    .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())))
            )
        }
        Answer::Notes(n) => format!("notes {n:?}"),
    }
}

/// Runs `job` on `input` in a child process `exe` with `limits` and describes the answer, or
/// gives the error message the person would see. Public for the end-to-end tests of `nvp-app`.
pub fn run_and_describe(
    exe: &Path,
    job: &str,
    input: &Path,
    target: Option<&Path>,
    limits: Limits,
) -> Result<String, String> {
    let scratch = Scratch::new("norsevecpixel-iso").map_err(|e| e.to_string())?;
    run_in(exe, job, input, target, limits, &scratch)
        .map(|a| describe(&a))
        .map_err(String::from)
}

/// The same job read in THIS process (no child), described like [`run_and_describe`].
pub fn describe_in_process(job: &str, input: &Path) -> Result<String, String> {
    let scratch = Scratch::new("norsevecpixel-iso").map_err(|e| e.to_string())?;
    let out = scratch.path().join("answer.bin");
    work(job, input, &out, None).map(|a| describe(&a))
}

/// The job argument of a PDF import: "<all|page from 1>:<dpi>".
pub(crate) fn pdf_arg(o: &nvp_io::pdf_import::PdfOptions) -> String {
    let page = match o.pages {
        nvp_io::pdf_import::PageChoice::All => "all".to_string(),
        nvp_io::pdf_import::PageChoice::One(i) => (i + 1).to_string(),
    };
    format!("{page}:{}", o.dpi)
}

fn pdf_options(arg: &str) -> Option<nvp_io::pdf_import::PdfOptions> {
    let (page, dpi) = arg.split_once(':')?;
    let pages = match page {
        "all" => nvp_io::pdf_import::PageChoice::All,
        n => nvp_io::pdf_import::PageChoice::One(n.parse::<usize>().ok()?.checked_sub(1)?),
    };
    Some(nvp_io::pdf_import::PdfOptions {
        pages,
        dpi: dpi.parse().ok()?,
    })
}

// ---------------------------------------------------------------------------------------------
// The child.

/// What the child runs for a job name. `Err` = the reader's own error text.
fn work(job: &str, input: &Path, out: &Path, target: Option<&Path>) -> Result<Answer, String> {
    let s = |e: nvp_io::IoError| e.to_string();
    let (name, arg) = job.split_once(':').unwrap_or((job, ""));
    match name {
        // A picture: float, else 16-bit, else 8-bit. `arg` = "<max side>:<f|n>" (n = no float).
        "picture" => {
            let (side, float) = arg.split_once(':').unwrap_or((arg, "f"));
            let side: u32 = side.parse().unwrap_or(MAX_SIDE);
            let fits = |w: u32, h: u32| w <= side && h <= side;
            if float != "n"
                && let Ok(Some(d)) = nvp_io::read_image_f32(input)
                && fits(d.width, d.height)
            {
                return Ok(Answer::Float(d));
            }
            if let Ok(Some(d)) = nvp_io::read_image16(input)
                && fits(d.width, d.height)
            {
                return Ok(Answer::Deep(d));
            }
            nvp_io::read_image(input).map(Answer::Plain).map_err(s)
        }
        // An SVG drawn as a picture; `arg` = "<w>x<h>" to fit within, or empty.
        "svg-picture" => {
            let fit = arg
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
            nvp_io::svg::rasterize(input, fit)
                .map(Answer::Plain)
                .map_err(s)
        }
        "svg-shapes" => nvp_io::svg_shapes::import_shapes(input)
            .map(|_| Answer::Nothing)
            .map_err(s),
        // The probe for placing an SVG: the same single fitted parse the program then makes
        // itself (`guardio::read_svg_shapes_fitted`). `arg` = "<w>x<h>" of the canvas.
        "svg-shapes-fit" => {
            let fit = arg
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                .ok_or("the canvas size is missing")?;
            nvp_io::svg_shapes::import_shapes_fitted(input, fit)
                .map(|_| Answer::Nothing)
                .map_err(s)
        }
        // The probe for a PDF import: the same import the program then makes itself
        // (`guardio::read_pdf`). `arg` = "<all|page number from 1>:<dpi>". Answers the page count.
        "pdf" => {
            let opts = pdf_options(arg).ok_or("the PDF options are missing")?;
            nvp_io::pdf_import::import(input, &opts)
                .map(|d| Answer::Notes(vec![d.page_count.to_string()]))
                .map_err(s)
        }
        "pdf-count" => nvp_io::pdf_import::page_count(input)
            .map(|n| Answer::Notes(vec![n.to_string()]))
            .map_err(s),
        "psd" | "ora" | "kra" | "xcf" | "anim" => {
            let (doc, warnings) = match name {
                "psd" => nvp_io::psd::import(input).map(|i| (i.doc, i.warnings)),
                "anim" => nvp_io::animation::import(input).map(|i| (i.doc, i.warnings)),
                "ora" => nvp_io::openraster::import(input).map(|i| (i.doc, i.warnings)),
                "xcf" => nvp_io::xcf::import(input).map(|i| (i.doc, i.warnings)),
                _ => nvp_io::kra::import(input).map(|i| (i.doc, i.warnings)),
            }
            .map_err(s)?;
            nvp_io::nvp::save(&nvp_of(out), &doc).map_err(s)?;
            Ok(Answer::Doc(Box::new(doc), warnings))
        }
        "ora-flat" => nvp_io::openraster::read_flat(input, false)
            .map(Answer::Plain)
            .map_err(s),
        "kra-flat" => nvp_io::kra::read_flat(input, false)
            .map(Answer::Plain)
            .map_err(s),
        "xcf-flat" => nvp_io::xcf::read_flat(input).map(Answer::Plain).map_err(s),
        "raw-preview" => {
            let data = nvp_raw::read_file(input).map_err(|e| e.to_string())?;
            let p = nvp_raw::extract_preview(&data)
                .ok_or_else(|| "the file has no embedded preview".to_string())?;
            nvp_io::decode_image_bytes(&p.jpeg, 200_000_000)
                .map(Answer::Plain)
                .map_err(s)
        }
        // Writers: `input` is the document as an .nvp, `target` the file to write.
        "write-psd" | "write-ora" => {
            let target = target.ok_or_else(|| "no file to write".to_string())?;
            let doc = nvp_io::nvp::load(input).map_err(s)?;
            let notes = if name == "write-psd" {
                nvp_io::psd::export(target, &doc)
            } else {
                nvp_io::openraster::export(target, &doc)
            }
            .map_err(s)?;
            Ok(Answer::Notes(notes))
        }
        // Self tests: what a broken reader does, to show that the parent survives it.
        "selftest-ok" => Ok(Answer::Plain(Rgba8Image {
            width: 1,
            height: 1,
            data: vec![1, 2, 3, 255],
            source_profile: None,
        })),
        "selftest-error" => Err("the self test said no".into()),
        "selftest-panic" => panic!("the self test fell over"),
        "selftest-loop" => loop {
            std::thread::sleep(Duration::from_millis(5));
        },
        "selftest-abort" => std::process::abort(),
        "selftest-alloc" => {
            // Grows by 16 MB steps, every page touched, up to 2 GB, then gives up by itself
            // (so a broken memory check makes the test fail, not the machine).
            let mut held: Vec<Vec<u8>> = Vec::new();
            for _ in 0..128 {
                held.push(vec![7u8; 16 << 20]);
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(Answer::Notes(vec![format!("{} blocks", held.len())]))
        }
        _ => Err(format!("unknown isolated job '{job}'")),
    }
}

/// `norsevecpixel --isolated <job> <input> <output> [<target>]`: runs one job and writes the
/// answer. Exit 0 when an answer was written (also for the reader's own error), 2 for bad
/// arguments, 1 when the answer could not be written. Starts no crash guard (that would use up
/// the marks of the person's last run) and never touches settings, fonts or the display.
pub fn child_main(args: &[String]) -> i32 {
    let (Some(job), Some(input), Some(out)) = (args.first(), args.get(1), args.get(2)) else {
        eprintln!("usage: norsevecpixel --isolated <job> <input> <output> [<target>]");
        return 2;
    };
    let input = PathBuf::from(input);
    let out = PathBuf::from(out);
    let target = args.get(3).map(PathBuf::from);
    let call = nvp_guard::Call::new(format!("isolated.{job}"));
    let result = match nvp_guard::isolate(&call, || work(job, &input, &out, target.as_deref())) {
        Ok(r) => r,
        Err(failed) => Err(failed.to_string()),
    };
    let bytes = match &result {
        Ok(a) => encode(a),
        Err(e) => encode_error(e),
    };
    match std::fs::write(&out, bytes) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("norsevecpixel --isolated: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(a: &Answer) -> Answer {
        decode(&encode(a), Path::new("/nowhere.nvp")).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn answers_travel_unchanged() {
        let img = Rgba8Image {
            width: 2,
            height: 1,
            data: vec![1, 2, 3, 4, 5, 6, 7, 8],
            source_profile: Some("Display P3".into()),
        };
        let Answer::Plain(back) = roundtrip(&Answer::Plain(img)) else {
            panic!()
        };
        assert_eq!((back.width, back.height), (2, 1));
        assert_eq!(back.data, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(back.source_profile.as_deref(), Some("Display P3"));

        let deep = Rgba16Image {
            width: 1,
            height: 2,
            data: vec![0, 1, 65535, 300, 9, 8, 7, 6],
            source_profile: None,
        };
        let Answer::Deep(back) = roundtrip(&Answer::Deep(deep)) else {
            panic!()
        };
        assert_eq!(back.data, vec![0, 1, 65535, 300, 9, 8, 7, 6]);

        let float = Rgba32Image {
            width: 1,
            height: 1,
            data: vec![0.5, 4.25, -1.0, 1.0],
        };
        let Answer::Float(back) = roundtrip(&Answer::Float(float)) else {
            panic!()
        };
        assert_eq!(back.data, vec![0.5, 4.25, -1.0, 1.0]);

        let Answer::Notes(n) = roundtrip(&Answer::Notes(vec!["a".into(), "bé".into()])) else {
            panic!()
        };
        assert_eq!(n, vec!["a".to_string(), "bé".to_string()]);
        assert!(matches!(roundtrip(&Answer::Nothing), Answer::Nothing));
        assert_eq!(
            decode(&encode_error("no <svg> element"), Path::new("/x")).err(),
            Some(IsoError::Reader("no <svg> element".into()))
        );
    }

    #[test]
    fn damaged_answers_are_refused_not_trusted() {
        let img = Rgba8Image {
            width: 4,
            height: 4,
            data: vec![9; 64],
            source_profile: None,
        };
        let good = encode(&Answer::Plain(img));
        // Every cut is refused (none reads past the end or makes a picture of the wrong size).
        for n in 0..good.len() {
            assert!(decode(&good[..n], Path::new("/x")).is_err(), "cut at {n}");
        }
        // A size that does not match the data, a huge size, a wrong magic, a bad status.
        let mut big = good.clone();
        big[10..14].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&big, Path::new("/x")).is_err());
        let mut wide = good.clone();
        wide[10..14].copy_from_slice(&5u32.to_le_bytes());
        assert!(decode(&wide, Path::new("/x")).is_err());
        let mut magic = good.clone();
        magic[0] = b'X';
        assert!(decode(&magic, Path::new("/x")).is_err());
        let mut status = good.clone();
        status[8] = 7;
        assert!(decode(&status, Path::new("/x")).is_err());
        let mut notes = encode(&Answer::Notes(vec!["x".into()]));
        notes.extend_from_slice(b"junk");
        assert!(decode(&notes, Path::new("/x")).is_err());
        // A document answer whose .nvp is missing is an error, not a panic.
        let doc = encode(&Answer::Doc(Box::new(Document::new(4, 4, 72.0)), vec![]));
        assert!(decode(&doc, Path::new("/nowhere/at/all.nvp")).is_err());
    }

    #[test]
    fn the_child_entry_writes_answers_and_reader_errors() {
        let s = Scratch::new("nvp-iso-test").unwrap();
        let out = s.path().join("a.bin");
        let o = out.to_string_lossy().into_owned();
        assert_eq!(
            child_main(&["selftest-ok".into(), "/x".into(), o.clone()]),
            0
        );
        let a = decode(&std::fs::read(&out).unwrap(), Path::new("/x")).ok();
        assert!(matches!(a, Some(Answer::Plain(i)) if i.data == vec![1, 2, 3, 255]));
        assert_eq!(
            child_main(&["selftest-panic".into(), "/x".into(), o.clone()]),
            0
        );
        let e = decode(&std::fs::read(&out).unwrap(), Path::new("/x"))
            .err()
            .unwrap();
        assert!(e.to_string().contains("the self test fell over"), "{e}");
        assert_eq!(child_main(&["what".into(), "/x".into(), o.clone()]), 0);
        assert!(decode(&std::fs::read(&out).unwrap(), Path::new("/x")).is_err());
        assert_eq!(child_main(&["selftest-ok".into()]), 2);
    }

    #[test]
    fn the_child_reads_a_layered_document_into_an_nvp_answer() {
        let s = Scratch::new("nvp-iso-test").unwrap();
        let mut doc = Document::new(8, 6, 72.0);
        let id = doc
            .add_layer(None, "Ink", nvp_core::LayerKind::Pixel)
            .unwrap();
        doc.pixels_mut(id)
            .unwrap()
            .fill_rect(1, 1, 3, 2, [200, 10, 10, 255]);
        let ora = s.path().join("in.ora");
        nvp_io::openraster::export(&ora, &doc).unwrap();
        let out = s.path().join("a.bin");
        let code = child_main(&[
            "ora".into(),
            ora.to_string_lossy().into_owned(),
            out.to_string_lossy().into_owned(),
        ]);
        assert_eq!(code, 0);
        match decode(&std::fs::read(&out).unwrap(), &nvp_of(&out)) {
            Ok(Answer::Doc(d, _)) => {
                assert_eq!(d.canvas_size(), (8, 6));
                let names: Vec<_> = d
                    .roots()
                    .iter()
                    .filter_map(|&r| d.layer(r).map(|l| l.name.clone()))
                    .collect();
                assert!(names.iter().any(|n| n == "Ink"), "{names:?}");
            }
            Ok(_) => panic!("not a document"),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn a_background_open_becomes_the_document_or_a_message_when_ready() {
        use crate::app::{Loaded, OpenJob, Ui};
        let mut ui = Ui::new();
        let before = ui.doc.canvas_size();
        // Still reading: nothing changes, the caller keeps repainting.
        let (tx, rx) = std::sync::mpsc::channel();
        ui.opening = Some(OpenJob {
            path: PathBuf::from("/pictures/p.png"),
            rx,
        });
        assert!(ui.poll_open());
        assert_eq!(ui.doc.canvas_size(), before);
        // A second open while one runs is refused, not queued behind it.
        let e = ui.open_in_background(Path::new("/pictures/q.png"));
        // Without isolation this is an ordinary (synchronous) open of a file that is not there.
        assert!(e.is_err());
        // The child was stopped: a message, the documents as they were.
        tx.send(Err(
            "the reader was stopped: it ran out of time (60 s)".into()
        ))
        .unwrap();
        assert!(!ui.poll_open());
        assert!(ui.opening.is_none());
        assert!(ui.message.as_deref().unwrap().contains("ran out of time"));
        assert_eq!(ui.doc.canvas_size(), before);
        // An answer: it becomes the document.
        let (tx, rx) = std::sync::mpsc::channel();
        ui.opening = Some(OpenJob {
            path: PathBuf::from("/pictures/p.png"),
            rx,
        });
        tx.send(Ok(Loaded::Picture(Picture::Plain(Rgba8Image {
            width: 5,
            height: 3,
            data: vec![200; 60],
            source_profile: None,
        }))))
        .unwrap();
        ui.wait_for_open();
        assert_eq!(ui.doc.canvas_size(), (5, 3));
        assert!(ui.message.as_deref().unwrap().starts_with("Opened"));
        // A reading thread that died without answering is a message too.
        let (tx, rx) = std::sync::mpsc::channel::<Result<Loaded, String>>();
        drop(tx);
        ui.opening = Some(OpenJob {
            path: PathBuf::from("/pictures/p.png"),
            rx,
        });
        assert!(!ui.poll_open());
        assert!(ui.message.as_deref().unwrap().contains("without an answer"));
    }

    #[test]
    fn limits_come_from_the_environment_within_bounds() {
        // Only the parsing (the process-wide limits are not changed by this test).
        assert_eq!(env_number("NORSEVECPIXEL_NO_SUCH_VARIABLE"), None);
        let l = limits();
        assert!(l.time >= Duration::from_secs(1));
    }
}
