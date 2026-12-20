//! Pictures on the system clipboard: paste a picture copied in another program, and offer a
//! copied selection or layer to other programs.
//!
//! MECHANISM. winit 0.30 (also the patched one, see `third_party/NOTICE.md`) and egui only know
//! TEXT on the clipboard, so pictures go through the command line tools of the desktop, each run
//! with a time limit and a size limit, never through a shell:
//! * Wayland: `wl-paste --list-types`, `wl-paste --no-newline --type <mime>` and
//!   `wl-copy --type image/png` (package `wl-clipboard`);
//! * X11: `xclip -selection clipboard -t TARGETS -o`, `xclip ... -t <mime> -o` and
//!   `xclip -selection clipboard -t image/png -i` (package `xclip`).
//!
//! Without such a tool nothing changes: layers still copy and paste between windows through the
//! marker text. The tools can offer only ONE kind of data at a time, so a Copy that works puts the
//! picture on the clipboard INSTEAD of the marker text; the program recognises its own picture by a
//! hash (`Ui::clip_image_hash`, and `clipboard.hash` next to the shared clip file for other windows)
//! and then pastes the layers, not the picture. The bytes that come in are decoded by the normal
//! file readers under `guardio` isolation.
//!
//! VECTOR. A clipboard tool offers ONE type per call (`wl-copy` and `xclip -i` take one `--type`,
//! checked against `wl-copy --help`), so a Copy cannot offer SVG and PNG together. When only shape,
//! text and table layers (and groups of them) are selected and the setting `clipboard_vector` is on
//! (Edit > Copy vector layers as SVG, on by default), the copy is `image/svg+xml`, written by the
//! SVG writer for those layers alone, so other vector programs paste editable vectors; anything
//! else, or the setting off, copies a PNG. A paste takes `image/svg+xml` (editable shapes through
//! the shape import), a picture, or a web page (`text/html`) that holds an inline `<svg>` or an
//! `<img src="data:...">`; file lists with SVG files already place shapes.
//!
//! Agents never read the user's clipboard: there is no registry command for any of this.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use nvp_io::Rgba8Image;

use crate::app::Ui;

/// The most bytes read from the clipboard.
pub const MAX_BYTES: usize = 256 * 1024 * 1024;
/// How long a clipboard tool may take.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Copies of pictures above this many pixels are not offered (the layers still copy).
const MAX_COPY_PIXELS: u64 = 100_000_000;
/// The vector type: pasted as editable shapes, offered for copies of vector layers.
pub const SVG_TYPE: &str = "image/svg+xml";
/// The web page type, read only for a picture inside it (never when a picture type is offered).
const HTML_TYPE: &str = "text/html";
/// Web pages bigger than this are not searched for a picture.
const MAX_HTML: usize = 64 * 1024 * 1024;
/// Picture formats, most wanted first.
pub const PICTURE_TYPES: [&str; 8] = [
    SVG_TYPE,
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/tiff",
    "image/bmp",
    "image/x-bmp",
    "image/x-ms-bmp",
];

/// Something that can list, read and write pictures on the system clipboard.
pub trait ClipBackend: Send + Sync {
    /// Whether a clipboard tool exists at all.
    fn available(&self) -> bool;
    /// The data types the clipboard offers now.
    fn types(&self) -> Result<Vec<String>, String>;
    /// The bytes of one type (at most [`MAX_BYTES`]).
    fn read(&self, mime: &str) -> Result<Vec<u8>, String>;
    /// Puts a picture on the clipboard and keeps it there.
    fn write_image(&self, mime: &str, bytes: &[u8]) -> Result<(), String>;
}

/// No clipboard tool: the default, and what tests and headless runs use.
pub struct NoClipboard;

impl ClipBackend for NoClipboard {
    fn available(&self) -> bool {
        false
    }
    fn types(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn read(&self, _: &str) -> Result<Vec<u8>, String> {
        Err("no clipboard tool".into())
    }
    fn write_image(&self, _: &str, _: &[u8]) -> Result<(), String> {
        Err("no clipboard tool".into())
    }
}

/// The command line tools of the running desktop.
pub struct ToolClipboard {
    kind: Tool,
    /// Where to find the tools instead of `PATH` (tests with fake tools only).
    dir: Option<std::path::PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Wayland,
    X11,
}

impl ToolClipboard {
    /// The tools that fit the session, or `None` when there are none.
    pub fn detect() -> Option<Self> {
        let have = |name: &str| {
            std::env::var_os("PATH")
                .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        };
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        if wayland && have("wl-paste") && have("wl-copy") {
            Some(Self {
                kind: Tool::Wayland,
                dir: None,
            })
        } else if x11 && have("xclip") {
            Some(Self {
                kind: Tool::X11,
                dir: None,
            })
        } else {
            None
        }
    }
}

impl ToolClipboard {
    /// The program to start for a tool name.
    fn prog(&self, name: &str) -> String {
        match &self.dir {
            Some(d) => d.join(name).display().to_string(),
            None => name.to_string(),
        }
    }
}

impl ClipBackend for ToolClipboard {
    fn available(&self) -> bool {
        true
    }

    fn types(&self) -> Result<Vec<String>, String> {
        let out = match self.kind {
            Tool::Wayland => run(&self.prog("wl-paste"), &["--list-types"], None, 64 * 1024)?,
            Tool::X11 => run(
                &self.prog("xclip"),
                &["-selection", "clipboard", "-t", "TARGETS", "-o"],
                None,
                64 * 1024,
            )?,
        };
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect())
    }

    fn read(&self, mime: &str) -> Result<Vec<u8>, String> {
        if !readable(mime) {
            return Err("not a picture type".into());
        }
        match self.kind {
            Tool::Wayland => run(
                &self.prog("wl-paste"),
                &["--no-newline", "--type", mime],
                None,
                MAX_BYTES,
            ),
            Tool::X11 => run(
                &self.prog("xclip"),
                &["-selection", "clipboard", "-t", mime, "-o"],
                None,
                MAX_BYTES,
            ),
        }
    }

    fn write_image(&self, mime: &str, bytes: &[u8]) -> Result<(), String> {
        if mime != "image/png" && mime != SVG_TYPE {
            return Err("only PNG and SVG are offered".into());
        }
        match self.kind {
            Tool::Wayland => {
                run(&self.prog("wl-copy"), &["--type", mime], Some(bytes), 1024).map(|_| ())
            }
            // xclip stays in the background to serve the data; its output is closed below.
            Tool::X11 => run(
                &self.prog("xclip"),
                &["-selection", "clipboard", "-t", mime, "-i"],
                Some(bytes),
                1024,
            )
            .map(|_| ()),
        }
    }
}

/// Runs a tool without a shell. Input goes to its standard input; at most `limit` bytes of output
/// are kept (more is an error); after `TIMEOUT` the tool is killed.
fn run(
    program: &str,
    args: &[&str],
    input: Option<&[u8]>,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        // A tool that serves the clipboard in the background (wl-copy) keeps its output open.
        .stdout(if input.is_some() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let writer = input.map(|bytes| {
        let mut stdin = child.stdin.take();
        let data = bytes.to_vec();
        std::thread::spawn(move || {
            if let Some(s) = stdin.as_mut() {
                let _ = s.write_all(&data);
            }
            // Dropping stdin closes it, which ends the input.
        })
    });
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(limit as u64 + 1).read_to_end(&mut buf);
        }
        buf
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(format!("{program}: {e}")),
        }
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    // A tool that forked a server (wl-copy) leaves its output pipe open in the child; do not wait
    // for the reader then.
    let out = if status.is_some_and(|s| s.success()) || start.elapsed() < TIMEOUT {
        reader.join().unwrap_or_default()
    } else {
        Vec::new()
    };
    match status {
        None => Err(format!("{program} took too long")),
        Some(s) if !s.success() => Err(format!("{program} found nothing to paste")),
        Some(_) if out.len() > limit => Err("the clipboard picture is too big".into()),
        Some(_) => Ok(out),
    }
}

/// The picture format to ask for, if the offered types hold a picture.
pub fn pick_type(offered: &[String]) -> Option<String> {
    PICTURE_TYPES
        .iter()
        .find(|t| offered.iter().any(|o| o.eq_ignore_ascii_case(t)))
        .map(|t| t.to_string())
}

/// File extension for a picture MIME type.
pub fn extension_of(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/tiff" => "tif",
        SVG_TYPE => "svg",
        _ => "bmp",
    }
}

/// FNV-1a, stable between runs and between windows.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// What a clipboard read job brings back.
pub enum Fetched {
    /// The clipboard holds no picture.
    Nothing,
    Picture {
        mime: String,
        bytes: Vec<u8>,
        /// Found inside a web page (`text/html`) rather than offered as a picture.
        from_html: bool,
    },
    /// Picture files copied in a file manager (already checked: regular files of a placeable type).
    Files(Vec<std::path::PathBuf>),
}

/// Extensions of files that a pasted file list may place.
const FILE_PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp", "svg", "svgz",
];
/// At most this many files are taken from one paste.
const MAX_PASTED_FILES: usize = 20;
/// The list types file managers offer.
const FILE_LIST_TYPES: [&str; 2] = ["text/uri-list", "x-special/gnome-copied-files"];

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Decodes `%XX` escapes; a broken escape or a NUL byte refuses the whole text.
fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let (h, l) = (hex(*b.get(i + 1)?)?, hex(*b.get(i + 2)?)?);
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    (!out.contains(&0)).then_some(out)
}

/// The clipboard types the program reads: pictures and lists of copied files (anything else
/// is never fetched). The file lists were refused here before, so copied files only pasted
/// with the fake clipboard of the tests.
fn readable(mime: &str) -> bool {
    !mime.contains(char::is_whitespace)
        && (mime.starts_with("image/")
            || mime.eq_ignore_ascii_case(HTML_TYPE)
            || FILE_LIST_TYPES.iter().any(|k| k.eq_ignore_ascii_case(mime)))
}

/// The local picture files named by a `text/uri-list` (or `x-special/gnome-copied-files`) text.
/// Only absolute `file://` paths on this computer that are regular files with a placeable
/// extension survive; comments, the gnome `copy`/`cut` line, directories, missing files and
/// other kinds of files are dropped.
pub fn picture_files_of(list: &str) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut out = Vec::new();
    for line in list.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix("file://") else {
            continue;
        };
        // "file:///path" or "file://localhost/path"; any other host is not this computer.
        let path = match rest.find('/') {
            Some(0) => rest,
            Some(n) if rest[..n].eq_ignore_ascii_case("localhost") => &rest[n..],
            _ => continue,
        };
        let Some(bytes) = percent_decode(path) else {
            continue;
        };
        let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(bytes));
        let placeable = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| FILE_PICTURES.iter().any(|x| x.eq_ignore_ascii_case(e)));
        let regular = std::fs::metadata(&path).is_ok_and(|m| m.is_file());
        if placeable && regular && !out.contains(&path) {
            out.push(path);
            if out.len() >= MAX_PASTED_FILES {
                break;
            }
        }
    }
    out
}

/// Whether `bytes` look like an SVG drawing: an `<svg` tag early in the text.
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(64 * 1024)];
    String::from_utf8_lossy(head)
        .to_ascii_lowercase()
        .contains("<svg")
}

/// The picture inside a web page copied from a browser: the first inline `<svg>...</svg>` or
/// `<img src="data:image/...">` (base64 or percent-encoded), whichever comes first. Returns the
/// MIME type and the bytes; `None` when there is none, it is not a type the program reads, or it
/// is too big. Nothing in the page is run or followed, and a link to an address is never fetched.
pub fn html_picture(html: &[u8]) -> Option<(String, Vec<u8>)> {
    if html.len() > MAX_HTML {
        return None;
    }
    let text = String::from_utf8_lossy(html);
    let lower = text.to_ascii_lowercase();
    let svg_at = lower.find("<svg").filter(|&i| {
        // `<svg` must be a whole tag name.
        lower[i + 4..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/')
    });
    let mut from = 0;
    let mut img_found = None;
    while let Some(rel) = lower[from..].find("<img") {
        let start = from + rel;
        from = start + 4;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        if let Some(p) = data_picture(&text[start..end]) {
            img_found = Some((start, p));
            break;
        }
    }
    match (svg_at, img_found) {
        (Some(s), img) if img.as_ref().is_none_or(|(i, _)| s < *i) => {
            let end = lower[s..].rfind("</svg>").map(|e| s + e + 6)?;
            let mut svg = text[s..end].to_string();
            if !svg.contains("xmlns=") {
                svg.insert_str(4, " xmlns=\"http://www.w3.org/2000/svg\"");
            }
            Some((SVG_TYPE.to_string(), svg.into_bytes()))
        }
        (_, Some((_, p))) => Some(p),
        _ => None,
    }
}

/// The picture of an `src="data:..."` attribute inside one tag.
fn data_picture(tag: &str) -> Option<(String, Vec<u8>)> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find("src=")? + 4;
    let rest = &tag[at..];
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let body = &rest[1..];
    let value = &body[..body.find(quote)?];
    let value = value.trim();
    if !value.get(..11)?.eq_ignore_ascii_case("data:image/") {
        return None;
    }
    let (head, data) = value[5..].split_once(',')?;
    let mut parts = head.split(';');
    let mime = parts.next()?.to_ascii_lowercase();
    let base64 = parts.any(|p| p.eq_ignore_ascii_case("base64"));
    if !PICTURE_TYPES.contains(&mime.as_str()) {
        return None;
    }
    let bytes = if base64 {
        nvp_core::base64::decode(data)?
    } else {
        percent_decode(data)?
    };
    (!bytes.is_empty() && bytes.len() <= MAX_BYTES).then_some((mime, bytes))
}

/// The SVG text of `ids` (shape, text and table layers and groups of only those), made by the SVG
/// writer from a copy of the document in which nothing else shows; `None` when something else
/// is selected, nothing is, or the layers draw nothing.
pub fn svg_of_layers(
    doc: &nvp_core::Document,
    ids: &[nvp_core::LayerId],
    fonts: Option<&nvp_text::FontLibrary>,
) -> Option<String> {
    use nvp_core::LayerKind;
    fn vector_only(doc: &nvp_core::Document, id: nvp_core::LayerId) -> bool {
        let Some(l) = doc.layer(id) else { return false };
        match l.kind {
            LayerKind::Group => {
                !l.children.is_empty() && l.children.iter().all(|c| vector_only(doc, *c))
            }
            _ => doc.vector(id).is_some() || doc.text(id).is_some() || doc.table(id).is_some(),
        }
    }
    fn mark(doc: &nvp_core::Document, id: nvp_core::LayerId, keep: &mut Vec<nvp_core::LayerId>) {
        keep.push(id);
        if let Some(l) = doc.layer(id) {
            for c in &l.children {
                mark(doc, *c, keep);
            }
        }
    }
    if ids.is_empty() || !ids.iter().all(|id| vector_only(doc, *id)) {
        return None;
    }
    // Everything the chosen layers sit in must show, so their groups are kept visible.
    let mut keep = Vec::new();
    for id in ids {
        mark(doc, *id, &mut keep);
        let mut up = doc.layer(*id).and_then(|l| l.parent);
        while let Some(p) = up {
            keep.push(p);
            up = doc.layer(p).and_then(|l| l.parent);
        }
    }
    let mut shown = doc.clone();
    for id in doc.walk() {
        if let Some(l) = shown.layer_mut(id) {
            l.visible = keep.contains(&id);
        }
    }
    let (svg, _notes) =
        nvp_io::svg_shapes::to_svg_fonts(&shown, &nvp_io::svg_shapes::SvgOptions::default(), fonts);
    let draws = ["<path", "<text", "<image", "<rect", "<circle", "<ellipse"]
        .iter()
        .any(|t| svg.contains(t));
    (draws && svg.len() <= MAX_BYTES).then_some(svg)
}

/// A clipboard read in progress (it runs on a thread; the window keeps drawing).
pub struct ClipJob {
    rx: Receiver<Result<Fetched, String>>,
    new_document: bool,
}

/// The picture of the pixels `ids` look like on their own, cut to what is drawn: sRGB colour,
/// straight alpha.
pub fn picture_of_layers(
    doc: &nvp_core::Document,
    ids: &[nvp_core::LayerId],
) -> Option<Rgba8Image> {
    let (cw, ch) = doc.canvas_size();
    if u64::from(cw) * u64::from(ch) > MAX_COPY_PIXELS {
        return None;
    }
    let mut shown = doc.clone();
    for id in ids {
        if let Some(l) = shown.layer_mut(*id) {
            l.visible = true;
        }
    }
    let alone = nvp_raster::composite_layers(&shown, ids);
    let straight: Vec<[u8; 4]> = alone
        .iter()
        .map(|q| {
            if q[3] <= 1e-6 {
                [0; 4]
            } else {
                nvp_color::linear_to_rgba8([q[0] / q[3], q[1] / q[3], q[2] / q[3], q[3]])
            }
        })
        .collect();
    let (mut x0, mut y0, mut x1, mut y1) = (cw, ch, 0u32, 0u32);
    for y in 0..ch {
        for x in 0..cw {
            if straight[(y * cw + x) as usize][3] > 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            data.extend_from_slice(&straight[(y * cw + x) as usize]);
        }
    }
    Some(Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    })
}

/// The pixels of `img` inside the box (x0, y0, x1, y1), weighted by a selection.
pub fn picture_of_selection(
    img: &nvp_core::TiledImage,
    sel: &nvp_core::TiledMask,
) -> Option<Rgba8Image> {
    let (x0, y0, x1, y1) = sel.bounds()?;
    let (x1, y1) = (x1.min(img.width()), y1.min(img.height()));
    if x1 <= x0 || y1 <= y0 || u64::from(x1 - x0) * u64::from(y1 - y0) > MAX_COPY_PIXELS {
        return None;
    }
    let mut data = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.pixel(x, y);
            let a = u32::from(p[3]) * u32::from(sel.get(x, y)) / 255;
            data.extend_from_slice(&[p[0], p[1], p[2], a as u8]);
        }
    }
    Some(Rgba8Image {
        width: x1 - x0,
        height: y1 - y0,
        data,
        source_profile: None,
    })
}

impl Ui {
    /// Offers a copied picture to other programs. Returns true when the clipboard now holds it
    /// (then the marker text must not be put there: it would replace the picture).
    pub(crate) fn offer_picture(&mut self, img: Option<Rgba8Image>) -> bool {
        if !self.clip_backend.available() {
            return false;
        }
        let Some(img) = img else { return false };
        let Ok(png) = nvp_io::encode_png(&img) else {
            return false;
        };
        if png.len() > MAX_BYTES || self.clip_backend.write_image("image/png", &png).is_err() {
            return false;
        }
        let hash = hash_bytes(&png);
        self.clip_image_hash = Some(hash);
        self.write_hash_file(hash);
        true
    }

    /// Offers copied vector layers as SVG text. Returns true when the clipboard now holds it.
    pub(crate) fn offer_svg(&mut self, svg: Option<String>) -> bool {
        if !self.clip_backend.available() {
            return false;
        }
        let Some(svg) = svg else { return false };
        if svg.len() > MAX_BYTES
            || self
                .clip_backend
                .write_image(SVG_TYPE, svg.as_bytes())
                .is_err()
        {
            return false;
        }
        let hash = hash_bytes(svg.as_bytes());
        self.clip_image_hash = Some(hash);
        self.write_hash_file(hash);
        true
    }

    fn hash_file() -> Option<std::path::PathBuf> {
        crate::clipboardui::clip_file().map(|f| f.with_file_name("clipboard.hash"))
    }

    fn write_hash_file(&self, hash: u64) {
        if self.settings_file.is_none() {
            return;
        }
        if let Some(f) = Self::hash_file() {
            let _ = std::fs::write(f, hash.to_string());
        }
    }

    /// Whether a clipboard picture is the one this program (or another window of it) put there.
    fn is_own_picture(&self, bytes: &[u8]) -> bool {
        let h = hash_bytes(bytes);
        if self.clip_image_hash == Some(h) {
            return true;
        }
        if self.settings_file.is_none() {
            return false;
        }
        Self::hash_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| t.trim().parse::<u64>().ok())
            == Some(h)
    }

    /// Edit > Paste and Ctrl+V: a picture from another program becomes a layer; otherwise the
    /// layers copied in this program are pasted.
    pub fn paste_from_clipboard(&mut self) {
        self.start_clip_job(false);
    }

    /// Edit > Paste as New Document: the picture on the clipboard becomes a new document.
    pub fn paste_as_new_document(&mut self) {
        if !self.clip_backend.available() {
            self.message =
                Some("Pasting a picture needs wl-clipboard (Wayland) or xclip (X11)".into());
            return;
        }
        self.start_clip_job(true);
    }

    fn start_clip_job(&mut self, new_document: bool) {
        if self.clip_job.is_some() {
            return;
        }
        if !self.clip_backend.available() {
            self.paste_layers();
            return;
        }
        if !new_document && !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        let backend: Arc<dyn ClipBackend> = Arc::clone(&self.clip_backend);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let got = backend.types().and_then(|t| match pick_type(&t) {
                None => {
                    // No picture offered: files copied in a file manager?
                    for kind in FILE_LIST_TYPES {
                        if t.iter().any(|o| o.eq_ignore_ascii_case(kind))
                            && let Ok(bytes) = backend.read(kind)
                        {
                            let files = picture_files_of(&String::from_utf8_lossy(&bytes));
                            if !files.is_empty() {
                                return Ok(Fetched::Files(files));
                            }
                        }
                    }
                    // A web page with a picture inside (copied from a browser)?
                    if t.iter().any(|o| o.eq_ignore_ascii_case(HTML_TYPE))
                        && let Ok(html) = backend.read(HTML_TYPE)
                        && let Some((mime, bytes)) = html_picture(&html)
                    {
                        return Ok(Fetched::Picture {
                            mime,
                            bytes,
                            from_html: true,
                        });
                    }
                    Ok(Fetched::Nothing)
                }
                Some(mime) => backend.read(&mime).map(|bytes| Fetched::Picture {
                    mime,
                    bytes,
                    from_html: false,
                }),
            });
            let _ = tx.send(got);
        });
        self.clip_job = Some(ClipJob { rx, new_document });
        if let Some(ctx) = &self.egui_ctx {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// Finishes a clipboard read when it is done (called every frame).
    pub fn clip_tick(&mut self) {
        let Some(job) = &self.clip_job else { return };
        let done = match job.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if let Some(ctx) = &self.egui_ctx {
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
                return;
            }
            Err(_) => Err("the clipboard could not be read".into()),
        };
        let new_document = job.new_document;
        self.clip_job = None;
        match done {
            Ok(Fetched::Picture {
                mime,
                bytes,
                from_html,
            }) => {
                if !new_document && self.is_own_picture(&bytes) {
                    self.paste_layers();
                } else {
                    self.paste_picture(&mime, &bytes, new_document);
                    if from_html && let Some(m) = self.message.take() {
                        self.message = Some(format!("{m} (found in a web page)"));
                    }
                }
            }
            Ok(Fetched::Files(files)) => self.paste_files(&files, new_document),
            Ok(Fetched::Nothing) => {
                if new_document {
                    self.message = Some("The clipboard holds no picture".into());
                } else {
                    self.paste_layers();
                }
            }
            Err(why) => {
                if new_document {
                    self.message = Some(format!("The clipboard could not be read: {why}"));
                } else {
                    self.paste_layers();
                }
            }
        }
    }

    /// Places each pasted file as a layer (or opens the first as a new document).
    pub(crate) fn paste_files(&mut self, files: &[std::path::PathBuf], new_document: bool) {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        if new_document {
            if let Some(first) = files.first() {
                self.message = Some(match self.open_any(first) {
                    Ok(m) => m,
                    Err(why) => format!("The file could not be opened: {why}"),
                });
            }
            return;
        }
        // In the background when the window runs (`placement.rs`): one undo step per file, in
        // order; the job says how it went.
        self.place_files(files.to_vec(), false, true);
    }

    /// Makes the picture a layer "Pasted image", or a new document.
    pub(crate) fn paste_picture(&mut self, mime: &str, bytes: &[u8], new_document: bool) {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            self.message = Some("The clipboard picture is empty or too big".into());
            return;
        }
        if mime == SVG_TYPE && !looks_like_svg(bytes) {
            self.message = Some("The clipboard holds SVG data that is not a drawing".into());
            return;
        }
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        // The readers take files: the bytes go to a private folder (0700, its own per paste, so
        // two pastes never share it) for the moment of reading; it is removed when dropped.
        let scratch = match nvp_guard::child::Scratch::new("norsevecpixel-paste") {
            Ok(s) => s,
            Err(e) => {
                self.message = Some(format!("The picture could not be pasted: {e}"));
                return;
            }
        };
        let dir = scratch.path();
        let file = dir.join(format!("Pasted image.{}", extension_of(mime)));
        let result = std::fs::write(&file, bytes)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                if new_document {
                    self.open_pasted(&file)
                } else {
                    // place_file names the temporary file; say what came in instead.
                    self.place_file(&file).map(|m| {
                        let name = file.display().to_string();
                        if mime == SVG_TYPE && m.ends_with("as shapes") {
                            "Pasted SVG as editable shapes".to_string()
                        } else if mime == SVG_TYPE {
                            m.replacen("Placed ", "Pasted SVG ", 1).replace(&name, "")
                        } else {
                            let kind = extension_of(mime).to_uppercase();
                            m.replacen("Placed ", "Pasted ", 1)
                                .replace(&name, &format!("{kind} picture as a layer"))
                        }
                    })
                }
            });
        drop(scratch);
        self.message = Some(match result {
            Ok(m) => m,
            Err(why) => format!("The picture could not be pasted: {why}"),
        });
    }

    fn open_pasted(&mut self, file: &std::path::Path) -> Result<String, String> {
        use crate::isolate::Picture;
        if file.extension().is_some_and(|e| e == "svg") {
            // Opened like File > Open: editable shapes, a picture when the shapes are refused.
            self.open_any(file)?;
            return Ok("Pasted SVG as a new document".into());
        }
        match crate::guardio::read_picture(file, crate::app::MAX_PICTURE_SIDE, false)? {
            Picture::Deep(deep) => self.open_image16(deep),
            Picture::Plain(img) => self.open_image(img),
            Picture::Float(_) => return Err("a floating-point picture was not asked for".into()),
        }
        Ok("Pasted image as a new document".into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A clipboard in memory.
    pub struct Fake {
        pub held: Mutex<Vec<(String, Vec<u8>)>>,
    }

    impl Fake {
        pub fn with(mime: &str, bytes: Vec<u8>) -> Arc<Self> {
            Arc::new(Self {
                held: Mutex::new(vec![(mime.to_string(), bytes)]),
            })
        }
    }

    impl ClipBackend for Fake {
        fn available(&self) -> bool {
            true
        }
        fn types(&self) -> Result<Vec<String>, String> {
            Ok(self
                .held
                .lock()
                .unwrap()
                .iter()
                .map(|(m, _)| m.clone())
                .collect())
        }
        fn read(&self, mime: &str) -> Result<Vec<u8>, String> {
            self.held
                .lock()
                .unwrap()
                .iter()
                .find(|(m, _)| m == mime)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| "none".to_string())
        }
        fn write_image(&self, mime: &str, bytes: &[u8]) -> Result<(), String> {
            *self.held.lock().unwrap() = vec![(mime.to_string(), bytes.to_vec())];
            Ok(())
        }
    }

    fn png(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        let mut data = Vec::new();
        for _ in 0..w * h {
            data.extend_from_slice(&px);
        }
        nvp_io::encode_png(&Rgba8Image {
            width: w,
            height: h,
            data,
            source_profile: None,
        })
        .unwrap()
    }

    fn wait(ui: &mut Ui) {
        for _ in 0..400 {
            ui.clip_tick();
            if ui.clip_job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("clipboard job never finished");
    }

    fn ui_with(fake: Arc<Fake>) -> Ui {
        let mut ui = Ui::demo();
        ui.clip_backend = fake;
        ui
    }

    #[test]
    fn copied_picture_files_are_placed_and_everything_else_is_ignored() {
        let dir = std::env::temp_dir().join(format!("nvp-clipfiles-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub dir.png")).unwrap();
        std::fs::write(dir.join("a b.png"), png(3, 2, [9, 8, 7, 255])).unwrap();
        std::fs::write(dir.join("c%d.png"), png(2, 2, [1, 2, 3, 255])).unwrap();
        std::fs::write(dir.join("notes.txt"), b"hello").unwrap();
        let d = dir.display().to_string();
        let list = format!(
            "# comment\nfile://{d}/a%20b.png\r\nfile://localhost{d}/c%25d.png\nfile://{d}/notes.txt\n\
             file://{d}/missing.png\nfile://{d}/sub%20dir.png\nfile://otherhost{d}/a%20b.png\n\
             file://{d}/bad%zz.png\nhttps://example.org/x.png\n"
        );
        let files = picture_files_of(&list);
        assert_eq!(files, vec![dir.join("a b.png"), dir.join("c%d.png")]);
        // The gnome flavour starts with copy/cut and is read the same way.
        let gnome = format!("copy\nfile://{d}/a%20b.png");
        assert_eq!(picture_files_of(&gnome).len(), 1);

        let fake = Fake::with("text/uri-list", list.into_bytes());
        let mut ui = ui_with(fake);
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before + 2, "{:?}", ui.message);
        // A list with nothing placeable falls back to the layer clipboard path (no new layers).
        let fake = Fake::with(
            "text/uri-list",
            format!("file://{d}/notes.txt\n").into_bytes(),
        );
        let mut ui = ui_with(fake);
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before);
        std::fs::remove_dir_all(dir).ok();
    }

    /// A file manager puts the `file://` list on the
    /// clipboard as text too, so egui reports a TEXT paste and no Ctrl+V key; the copied
    /// pictures were never placed.
    #[test]
    fn ctrl_v_of_copied_picture_files_arriving_as_text_places_them() {
        let dir = std::env::temp_dir().join(format!("nvp-cliptext-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("p.png"), png(3, 2, [9, 8, 7, 255])).unwrap();
        let list = format!("file://{}/p.png\r\n", dir.display());
        let fake = Fake::with("text/uri-list", list.clone().into_bytes());
        let mut ui = ui_with(fake);
        let before = ui.doc.walk().len();
        let ctx = egui::Context::default();
        let feed = |ui: &mut Ui, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |u| crate::clipboardui::events(u.ctx(), ui));
            out.textures_delta.clear();
        };
        // Other text is left alone (it belongs to text tools and the Table tool).
        feed(&mut ui, vec![egui::Event::Paste("hello".into())]);
        assert!(ui.clip_job.is_none());
        feed(&mut ui, vec![egui::Event::Paste(list)]);
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before + 1, "{:?}", ui.message);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_real_clipboard_reads_pictures_and_file_lists_only() {
        assert!(readable("image/png"));
        assert!(readable("text/uri-list"));
        assert!(readable("x-special/gnome-copied-files"));
        assert!(!readable("text/plain"));
        // A web page is read only to find a picture inside it.
        assert!(readable("text/html"));
        assert!(!readable("image/png --help"));
    }

    #[test]
    fn type_choice_prefers_png_and_ignores_text() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pick_type(&t(&["text/plain", "image/bmp", "image/png"])).as_deref(),
            Some("image/png")
        );
        assert_eq!(
            pick_type(&t(&["IMAGE/JPEG"])).as_deref(),
            Some("image/jpeg")
        );
        assert_eq!(pick_type(&t(&["text/plain", "text/html"])), None);
        assert_eq!(extension_of("image/x-ms-bmp"), "bmp");
        // An editable drawing beats its picture.
        assert_eq!(
            pick_type(&t(&["image/png", "image/svg+xml"])).as_deref(),
            Some(SVG_TYPE)
        );
        assert_eq!(extension_of(SVG_TYPE), "svg");
    }

    #[test]
    fn a_picture_on_the_clipboard_becomes_a_pasted_layer() {
        let fake = Fake::with("image/png", png(7, 5, [200, 10, 20, 255]));
        let mut ui = ui_with(fake);
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before + 1);
        let id = ui.selected.expect("the new layer is selected");
        assert_eq!(ui.doc.layer(id).unwrap().name, "Pasted image");
        assert_eq!(ui.doc.pixels(id).unwrap().pixel(0, 0), [200, 10, 20, 255]);
        // One undo step.
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before);
    }

    #[test]
    fn a_jpeg_or_bmp_is_read_too_and_junk_is_refused() {
        // A 4 x 4, 24-bit BMP written by hand (pixels are blue, green, red).
        let mut bmp = Vec::new();
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54u32 + 48).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&4i32.to_le_bytes());
        bmp.extend_from_slice(&4i32.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        for _ in 0..16 {
            bmp.extend_from_slice(&[200, 9, 9]);
        }
        let mut ui = ui_with(Fake::with("image/bmp", bmp));
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before + 1);

        let mut ui = ui_with(Fake::with("image/png", b"not a picture".to_vec()));
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before);
        assert!(
            ui.message
                .as_deref()
                .unwrap_or("")
                .contains("could not be pasted")
        );
    }

    #[test]
    fn text_only_clipboard_falls_back_to_the_layer_clipboard() {
        let fake = Arc::new(Fake {
            held: Mutex::new(vec![("text/plain".into(), b"hello".to_vec())]),
        });
        let mut ui = ui_with(fake);
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.message.as_deref(), Some("Nothing has been copied"));
    }

    #[test]
    fn paste_as_new_document_opens_a_tab_of_the_picture_size() {
        let fake = Fake::with("image/png", png(11, 6, [1, 2, 3, 255]));
        let mut ui = ui_with(fake);
        let tabs = ui.docs.len();
        ui.paste_as_new_document();
        wait(&mut ui);
        assert_eq!(ui.doc.canvas_size(), (11, 6));
        assert_eq!(ui.docs.len(), tabs + 1);
    }

    #[test]
    fn copy_offers_the_selection_as_a_picture_and_paste_takes_the_layers_back() {
        let fake = Fake::with("text/plain", Vec::new());
        let mut ui = ui_with(fake.clone());
        ui.doc = nvp_core::Document::new(64, 64, 72.0);
        let id = ui
            .doc
            .add_layer(None, "Red", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 20, 8, [255, 0, 0, 128]);
        ui.selected = Some(id);
        let mut sel = nvp_core::TiledMask::new(ui.doc.canvas_size().0, ui.doc.canvas_size().1);
        sel.fill_rect(12, 12, 16, 15, 255);
        ui.doc.set_selection(Some(sel));
        ui.copy_layers(false);
        let held = fake.held.lock().unwrap().clone();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].0, "image/png");
        let back = nvp_io::decode_image_bytes(&held[0].1, 1_000_000).unwrap();
        assert_eq!((back.width, back.height), (4, 3));
        // Straight alpha: the colour stays full red, alpha is the layer's.
        assert_eq!(&back.data[..4], &[255, 0, 0, 128]);
        // Our own picture is recognised: Ctrl+V pastes layers, not the picture.
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before + 1);
        let n = ui.selected.unwrap();
        assert_ne!(ui.doc.layer(n).unwrap().name, "Pasted image");
    }

    #[test]
    fn copying_a_whole_layer_offers_it_cut_to_its_pixels() {
        let fake = Fake::with("text/plain", Vec::new());
        let mut ui = ui_with(fake.clone());
        ui.doc = nvp_core::Document::new(64, 64, 72.0);
        let id = ui
            .doc
            .add_layer(None, "Blue", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(5, 6, 9, 4, [0, 0, 255, 255]);
        ui.selected = Some(id);
        ui.copy_layers(false);
        let held = fake.held.lock().unwrap().clone();
        let back = nvp_io::decode_image_bytes(&held[0].1, 100_000_000).unwrap();
        assert_eq!((back.width, back.height), (9, 4));
        assert_eq!(&back.data[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn a_failing_backend_keeps_the_marker_text_path() {
        struct Broken;
        impl ClipBackend for Broken {
            fn available(&self) -> bool {
                true
            }
            fn types(&self) -> Result<Vec<String>, String> {
                Err("down".into())
            }
            fn read(&self, _: &str) -> Result<Vec<u8>, String> {
                Err("down".into())
            }
            fn write_image(&self, _: &str, _: &[u8]) -> Result<(), String> {
                Err("down".into())
            }
        }
        let mut ui = Ui::demo();
        ui.clip_backend = Arc::new(Broken);
        let id = ui
            .doc
            .add_layer(None, "A", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(0, 0, 3, 3, [1, 1, 1, 255]);
        ui.selected = Some(id);
        ui.copy_layers(false);
        assert!(ui.layer_clip.is_some());
        assert!(ui.clip_image_hash.is_none());
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(
            ui.doc.walk().len(),
            before + 1,
            "falls back to the layer clip"
        );
    }

    const RECT_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"30\" \
        viewBox=\"0 0 40 30\"><rect x=\"4\" y=\"3\" width=\"20\" height=\"12\" fill=\"#ff0000\"/>\
        <circle cx=\"30\" cy=\"20\" r=\"6\" fill=\"#0000ff\"/></svg>";

    fn shape_count(ui: &Ui) -> usize {
        ui.doc
            .walk()
            .into_iter()
            .filter(|id| ui.doc.vector(*id).is_some())
            .count()
    }

    #[test]
    fn an_svg_on_the_clipboard_becomes_editable_shapes() {
        let mut ui = ui_with(Fake::with(SVG_TYPE, RECT_SVG.as_bytes().to_vec()));
        let before = shape_count(&ui);
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(shape_count(&ui), before + 2, "{:?}", ui.message);
        assert_eq!(ui.message.as_deref(), Some("Pasted SVG as editable shapes"));
        ui.undo();
        assert_eq!(shape_count(&ui), before, "one undo step");
        // As a new document too.
        let mut ui = ui_with(Fake::with(SVG_TYPE, RECT_SVG.as_bytes().to_vec()));
        let tabs = ui.docs.len();
        ui.paste_as_new_document();
        wait(&mut ui);
        assert_eq!(ui.docs.len(), tabs + 1);
        assert_eq!(shape_count(&ui), 2, "{:?}", ui.message);
    }

    #[test]
    fn a_list_of_svg_files_places_shapes_too() {
        let dir = std::env::temp_dir().join(format!("nvp-clipsvg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("icon.svg"), RECT_SVG).unwrap();
        let list = format!("file://{}/icon.svg\n", dir.display());
        let mut ui = ui_with(Fake::with("text/uri-list", list.into_bytes()));
        let before = shape_count(&ui);
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(shape_count(&ui), before + 2, "{:?}", ui.message);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_web_page_with_a_picture_inside_is_pasted() {
        let b64 = nvp_core::base64::encode(&png(5, 4, [10, 200, 30, 255]));
        let page = format!(
            "<html><body><p>hi</p><IMG alt=\"x\" src=\"data:image/png;base64,{b64}\"></body></html>"
        );
        let mut ui = ui_with(Fake::with("text/html", page.into_bytes()));
        let before = ui.doc.walk().len();
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(ui.doc.walk().len(), before + 1, "{:?}", ui.message);
        let id = ui.selected.unwrap();
        assert_eq!(ui.doc.pixels(id).unwrap().pixel(0, 0), [10, 200, 30, 255]);
        assert!(
            ui.message
                .as_deref()
                .unwrap()
                .contains("found in a web page")
        );
        // An inline <svg> (no namespace written, as browsers do) becomes shapes.
        let page = "<meta charset=utf-8><div><svg width=\"20\" height=\"20\"><rect width=\"10\" \
                    height=\"10\" fill=\"red\"/></svg></div>";
        let mut ui = ui_with(Fake::with("text/html", page.as_bytes().to_vec()));
        let before = shape_count(&ui);
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(shape_count(&ui), before + 1, "{:?}", ui.message);
        // A percent-encoded SVG in an <img> works as well.
        let enc = "%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2210%22%20height%3D%2210%22%3E%3Crect%20width%3D%225%22%20height%3D%225%22%2F%3E%3C%2Fsvg%3E";
        let got = html_picture(format!("<img src='data:image/svg+xml,{enc}'>").as_bytes());
        assert_eq!(got.as_ref().map(|g| g.0.as_str()), Some(SVG_TYPE));
    }

    #[test]
    fn hostile_web_pages_and_svg_data_are_refused_without_harm() {
        // Pages with nothing usable.
        for page in [
            "<img src=\"https://example.org/a.png\">",
            "<img src=\"data:image/png;base64,@@@@\">",
            "<img src=\"data:image/png;base64,\">",
            "<img src=\"data:text/html;base64,PGI+\">",
            "<img src=\"data:image/png;base64",
            "<img src=",
            "<svgx><b>",
            "<svg",
            "<img src=\"data:image/png,%zz\">",
            "",
        ] {
            assert!(html_picture(page.as_bytes()).is_none(), "{page}");
        }
        // Binary junk and deep nesting do not panic.
        let junk: Vec<u8> = (0..70_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let _ = html_picture(&junk);
        let deep = "<div>".repeat(200_000) + "<svg></svg>";
        let _ = html_picture(deep.as_bytes());
        // Too big a page is not searched.
        assert!(html_picture(&vec![b'a'; MAX_HTML + 1]).is_none());

        // Hostile SVG data: not a drawing, a use bomb, absurd numbers, broken XML.
        let bomb = {
            let mut s = String::from(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"10\" height=\"10\"><defs>",
            );
            s.push_str("<g id=\"l0\"><rect width=\"1\" height=\"1\"/></g>");
            for i in 1..40 {
                s.push_str(&format!(
                    "<g id=\"l{i}\"><use xlink:href=\"#l{}\"/><use xlink:href=\"#l{}\"/></g>",
                    i - 1,
                    i - 1
                ));
            }
            s.push_str("</defs><use xlink:href=\"#l39\"/></svg>");
            s
        };
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("not svg", b"<html>no drawing here</html>".to_vec()),
            ("bomb", bomb.into_bytes()),
            (
                "numbers",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1e300\" height=\"1e300\"><path d=\"M0 0 A1e38 1e38 0 1 1 5 5\"/></svg>".to_vec(),
            ),
            (
                "broken",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect".to_vec(),
            ),
        ];
        for (name, bytes) in cases {
            let mut ui = ui_with(Fake::with(SVG_TYPE, bytes));
            let layers = ui.doc.walk().len();
            ui.paste_from_clipboard();
            wait(&mut ui);
            // Either refused with a message and nothing added, or (a drawing the importer can
            // shrug off) added without harm; never a panic or a hang.
            let msg = ui.message.clone().unwrap_or_default();
            if ui.doc.walk().len() == layers {
                assert!(
                    msg.contains("not be pasted") || msg.contains("not a drawing"),
                    "{name}: {msg}"
                );
            }
        }
        // A huge paste is refused before anything is written.
        let mut ui = Ui::demo();
        let before = ui.doc.walk().len();
        ui.paste_picture(SVG_TYPE, &vec![b' '; MAX_BYTES + 1], false);
        assert_eq!(ui.doc.walk().len(), before);
        assert!(ui.message.as_deref().unwrap().contains("too big"));
    }

    fn vector_ui(fake: Arc<Fake>) -> Ui {
        let mut ui = ui_with(fake);
        ui.doc = nvp_core::Document::new(64, 64, 72.0);
        ui.add_shape("Box", vec![nvp_vector::rectangle(8.0, 8.0, 40.0, 30.0)]);
        ui
    }

    #[test]
    fn copying_vector_layers_offers_svg_and_pasting_it_back_gives_the_layers() {
        let fake = Fake::with("text/plain", Vec::new());
        let mut ui = vector_ui(fake.clone());
        assert_eq!(shape_count(&ui), 1);
        ui.copy_layers(false);
        let held = fake.held.lock().unwrap().clone();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].0, SVG_TYPE);
        let text = String::from_utf8(held[0].1.clone()).unwrap();
        assert!(text.contains("<svg") && text.contains("<path"), "{text}");
        assert!(ui.message.as_deref().unwrap().contains("as SVG"));
        // Own data is recognised: the layers come back, not shapes from the SVG.
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(shape_count(&ui), 2);
        assert_ne!(ui.message.as_deref(), Some("Pasted SVG as editable shapes"));
        // Another program's copy of the same SVG is taken as shapes.
        let mut other = vector_ui(fake.clone());
        *fake.held.lock().unwrap() = vec![(SVG_TYPE.to_string(), held[0].1.clone())];
        other.paste_from_clipboard();
        wait(&mut other);
        assert_eq!(shape_count(&other), 2, "{:?}", other.message);
    }

    #[test]
    fn only_vector_selections_go_out_as_svg() {
        // The setting off: a picture.
        let fake = Fake::with("text/plain", Vec::new());
        let mut ui = vector_ui(fake.clone());
        ui.settings.clipboard_vector = false;
        ui.copy_layers(false);
        assert_eq!(fake.held.lock().unwrap()[0].0, "image/png");
        // A pixel layer: a picture.
        let fake = Fake::with("text/plain", Vec::new());
        let mut ui = vector_ui(fake.clone());
        let shape = ui.selected.unwrap();
        let px = ui
            .doc
            .add_layer(None, "Px", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(px)
            .unwrap()
            .fill_rect(1, 1, 4, 4, [0, 0, 0, 255]);
        ui.selected = Some(px);
        ui.copy_layers(false);
        assert_eq!(fake.held.lock().unwrap()[0].0, "image/png");
        // Both selected: still a picture (one type, and the pixels would be lost).
        ui.select_layers(&[shape, px], false);
        ui.copy_layers(false);
        assert_eq!(fake.held.lock().unwrap()[0].0, "image/png");
        // Only the chosen shape is in the SVG, not the others.
        let fake = Fake::with("text/plain", Vec::new());
        let mut ui = vector_ui(fake.clone());
        ui.add_shape("Other", vec![nvp_vector::rectangle(1.0, 1.0, 5.0, 5.0)]);
        ui.copy_layers(false);
        let svg = String::from_utf8(fake.held.lock().unwrap()[0].1.clone()).unwrap();
        assert_eq!(svg.matches("<path").count(), 1, "{svg}");
    }

    /// A shell script that behaves like `xclip` with a folder as the clipboard.
    fn fake_xclip(dir: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        let script = "#!/bin/sh\n\
            store=\"$(dirname \"$0\")/store\"\n\
            mode=; target=\n\
            while [ $# -gt 0 ]; do case \"$1\" in -o) mode=o;; -i) mode=i;; -t) shift; target=\"$1\";; esac; shift; done\n\
            mkdir -p \"$store\"\n\
            file=\"$store/$(echo \"$target\" | sed 's/\\//__/')\"\n\
            if [ \"$mode\" = o ]; then\n\
              if [ \"$target\" = TARGETS ]; then ls \"$store\" | sed 's/__/\\//'; else cat \"$file\" || exit 1; fi\n\
            else rm -f \"$store\"/*; cat > \"$file\"; fi\n";
        let path = dir.join("xclip");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_xclip_branch_works_against_a_fake_xclip() {
        let dir = std::env::temp_dir().join(format!("nvp-fakexclip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        fake_xclip(&dir);
        let tool = ToolClipboard {
            kind: Tool::X11,
            dir: Some(dir.clone()),
        };
        // A freshly written script may be briefly busy while other tests start processes.
        let mut types = tool.types();
        for _ in 0..20 {
            if types.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            types = tool.types();
        }
        assert_eq!(types.unwrap(), Vec::<String>::new());
        tool.write_image(SVG_TYPE, RECT_SVG.as_bytes()).unwrap();
        assert_eq!(tool.types().unwrap(), vec![SVG_TYPE.to_string()]);
        assert_eq!(tool.read(SVG_TYPE).unwrap(), RECT_SVG.as_bytes());
        assert!(tool.read("text/plain").is_err(), "only pictures are read");
        assert!(tool.write_image("text/plain", b"x").is_err());
        // Through the program: paste the SVG, then copy shapes out and read them back.
        let mut ui = Ui::demo();
        ui.clip_backend = Arc::new(tool);
        let before = shape_count(&ui);
        ui.paste_from_clipboard();
        wait(&mut ui);
        assert_eq!(shape_count(&ui), before + 2, "{:?}", ui.message);
        ui.copy_layers(false);
        let again = ui.clip_backend.types().unwrap();
        assert_eq!(again, vec![SVG_TYPE.to_string()]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn tool_runner_limits_output_and_time() {
        assert_eq!(run("echo", &["hi"], None, 100).unwrap(), b"hi\n");
        assert!(run("echo", &["0123456789"], None, 3).is_err());
        assert!(run("cat", &[], Some(b"abc"), 100).is_ok());
        assert!(run("false", &[], None, 10).is_err());
        assert!(run("/nonexistent/tool", &[], None, 10).is_err());
    }
}
