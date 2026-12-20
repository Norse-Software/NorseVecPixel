//! SVG import as a picture: the file is rendered to pixels (resvg) and becomes an ordinary
//! pixel layer. Editable shapes are made by the separate shape importer in `svg_shapes`; this module is used
//! where a flat picture is wanted (placing, thumbnails, fallbacks).
//!
//! The file is untrusted input, so: size limits on the file and on the rendered image,
//! gzip-compressed files (.svgz) are inflated with a hard limit on the inflated size (a
//! decompression bomb stops at the limit), and links to other files on disk are not followed
//! (only images embedded in the SVG itself are drawn).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use resvg::{tiny_skia, usvg};

use crate::{IoError, Rgba8Image};

/// Largest SVG file we read.
const MAX_FILE_BYTES: u64 = 64 << 20;
/// Largest side of the rendered image; bigger drawings are scaled down.
pub const MAX_SIDE: u32 = 16_384;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

fn options() -> usvg::Options<'static> {
    usvg::Options {
        fontdb: fonts(),
        // Text without a `font-family` asks for the generic serif face (usvg's default is the
        // name "Times New Roman", which an import cannot tell from a family the file names).
        font_family: "serif".into(),
        // Embedded (data:) images are checked first (`embedded_image`); links to files on disk
        // are not followed.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, data, opts| {
                if embedded_image(mime, &data) {
                    (usvg::ImageHrefResolver::default_data_resolver())(mime, data, opts)
                } else {
                    None
                }
            }),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    }
}

/// Longest side and most pixels of a picture embedded in an SVG (`data:` link). resvg decodes
/// such a picture whole when it draws it, so a small PNG whose header claims 100 000 x 100 000
/// pixels would ask for 40 GB.
const MAX_EMBEDDED_SIDE: u32 = 16_384;
const MAX_EMBEDDED_PIXELS: u64 = 64_000_000;

/// Whether a picture embedded in an SVG may be handed to usvg's own reader. A raster picture
/// must state a size within `MAX_EMBEDDED_SIDE`/`MAX_EMBEDDED_PIXELS` in its header (read without
/// decoding). An embedded SVG gets the same refusals as the file around it (`precheck_doc`):
/// usvg reads it with its own reader, so a link to such a picture would otherwise carry a file
/// past every check made on the outer file (an arc that never ends, links in a circle, `<use>`
/// copies of copies). The embedded SVG may not embed pictures itself (usvg's rule).
fn embedded_image(mime: &str, data: &[u8]) -> bool {
    let svg = |data: &[u8]| {
        std::str::from_utf8(data).is_ok_and(|text| {
            !crate::xmldepth::too_deep(text, crate::xmldepth::MAX_XML_DEPTH)
                && roxmltree::Document::parse_with_options(text, xml_options())
                    .is_ok_and(|doc| precheck_doc(&doc).is_none())
        })
    };
    match mime {
        "image/svg+xml" => svg(data),
        "image/jpg" | "image/jpeg" | "image/png" | "image/gif" | "image/webp" | "text/plain" => {
            match picture_size(data) {
                Some((w, h)) => {
                    w <= MAX_EMBEDDED_SIDE
                        && h <= MAX_EMBEDDED_SIDE
                        && u64::from(w) * u64::from(h) <= MAX_EMBEDDED_PIXELS
                }
                // `text/plain` that is not a known picture is read by usvg as an SVG.
                None => mime == "text/plain" && svg(data),
            }
        }
        _ => false,
    }
}

/// The size a PNG, JPEG, WebP or GIF states in its header; `None` when it is none of those or
/// the header cannot be read.
fn picture_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        let w = u16::from_le_bytes([*data.get(6)?, *data.get(7)?]);
        let h = u16::from_le_bytes([*data.get(8)?, *data.get(9)?]);
        return Some((w.into(), h.into()));
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    match reader.format()? {
        image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP => {
            reader.into_dimensions().ok()
        }
        _ => None,
    }
}

/// Runs `f` (parsing or drawing an untrusted SVG with usvg/resvg) and turns a panic inside those
/// libraries into an error, so a hostile file can never take the program down. Found by the
/// grammar fuzz test: resvg 0.45 overflows an `i32` in `feTurbulence` for a huge
/// `baseFrequency` (a panic wherever overflow checks are on).
pub(crate) fn guarded<T>(f: impl FnOnce() -> Result<T, IoError>) -> Result<T, IoError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(corrupt("the SVG made the drawing library fail")))
}

/// Most work the filters of one drawing may cost when resvg draws them, in units of about one
/// nanosecond (so about ten seconds). resvg's `feMorphology` visits `(2 rx) x (2 ry)` pixels for
/// every pixel of the filter region at about 10 ns each: a radius of 40 on a 480 px region took
/// 15 s and a radius of 400 seven minutes before this cap existed.
pub(crate) const MAX_FILTER_WORK: f64 = 1.0e10;

/// Largest side (page pixels) of a filter region resvg is asked to draw.
const MAX_FILTER_SIDE: f64 = 1.0e6;

/// About how much work (see `MAX_FILTER_WORK`) drawing `f` costs when `ts` maps the element's
/// user space to page pixels. Only the primitives whose cost grows with a setting are weighed by
/// it; every other one counts 10 per pixel.
///
/// The full map matters, not one scale: resvg makes its picture of the BOUNDING BOX of the region
/// as mapped, so a stretch along one axis (`scale(1e7 1e-7)`, which has determinant 1) or a turn
/// of a long thin region gives a huge picture (found by the grammar fuzz test: a 20 PB
/// allocation in `feFlood` that aborted the program).
pub(crate) fn filter_work(f: &usvg::filter::Filter, ts: &usvg::Transform) -> f64 {
    use usvg::filter::Kind;
    let r = f.rect();
    let (rw, rh) = (f64::from(r.width()), f64::from(r.height()));
    let (sx, kx, ky, sy) = (
        f64::from(ts.sx).abs(),
        f64::from(ts.kx).abs(),
        f64::from(ts.ky).abs(),
        f64::from(ts.sy).abs(),
    );
    // resvg handles a filter region of absurd size badly (a panic in tiny-skia, an aborting
    // allocation, or minutes of work for turbulence + displacement on a 10^11 px region), whatever
    // part of it is on the page: such a filter is not drawn at all.
    let (bw, bh) = (rw * sx + rh * kx, rw * ky + rh * sy);
    if !(bw.is_finite() && bh.is_finite() && bw <= MAX_FILTER_SIDE && bh <= MAX_FILTER_SIDE) {
        return f64::INFINITY;
    }
    // resvg works on the WHOLE filter region, also what lies off the page.
    let (w, h) = (bw.max(1.0), bh.max(1.0));
    let area = w * h;
    // How resvg scales lengths given in user units (its `ts.get_scale()`).
    let (lx, ly) = (sx.hypot(ky), kx.hypot(sy));
    f.primitives()
        .iter()
        .map(|p| match p.kind() {
            Kind::Morphology(m) => {
                let cx = (2.0 * (f64::from(m.radius_x().get()) * lx).ceil()).clamp(1.0, w);
                let cy = (2.0 * (f64::from(m.radius_y().get()) * ly).ceil()).clamp(1.0, h);
                area * cx * cy * 10.0
            }
            Kind::ConvolveMatrix(c) => {
                area * f64::from(c.matrix().columns()) * f64::from(c.matrix().rows()) * 10.0
            }
            Kind::Turbulence(t) => area * 40.0 * f64::from(t.num_octaves().max(1)),
            _ => area * 10.0,
        })
        .sum()
}

/// What drawing every filter in `n` (also inside its clip paths, masks and patterns) costs, when
/// `ts` maps the node's PARENT space to page pixels. Stops counting past the cap.
pub(crate) fn node_filter_work(n: &usvg::Node, ts: &usvg::Transform) -> f64 {
    let mut sum = 0.0;
    node_work(n, ts, 0, &mut sum);
    sum
}

fn group_work(g: &usvg::Group, ts: &usvg::Transform, depth: u32, sum: &mut f64) {
    if depth > 64 || *sum > MAX_FILTER_WORK {
        return;
    }
    let ts = ts.pre_concat(g.transform());
    for f in g.filters() {
        *sum += filter_work(f, &ts);
    }
    let mut clip = g.clip_path();
    while let Some(c) = clip {
        group_work(c.root(), &ts, depth + 1, sum);
        clip = c.clip_path();
    }
    let mut mask = g.mask();
    while let Some(m) = mask {
        group_work(m.root(), &ts, depth + 1, sum);
        mask = m.mask();
    }
    for n in g.children() {
        node_work(n, &ts, depth + 1, sum);
    }
}

/// Largest pattern tile (pixels) resvg may be asked to make. resvg makes a picture of ONE tile at
/// the full drawing scale with no limit of its own, and a failed allocation aborts the program
/// (found by the grammar fuzz test: a 290 GB tile). Bigger tiles make the work infinite, so the
/// element is not drawn.
const MAX_PATTERN_TILE: f64 = 40_000_000.0;

fn node_work(n: &usvg::Node, ts: &usvg::Transform, depth: u32, sum: &mut f64) {
    match n {
        usvg::Node::Group(c) => group_work(c, ts, depth, sum),
        usvg::Node::Path(p) => {
            let paints = [p.fill().map(|f| f.paint()), p.stroke().map(|s| s.paint())];
            for paint in paints.into_iter().flatten() {
                if let usvg::Paint::Pattern(pat) = paint {
                    // resvg: the tile is drawn at the scale of `ts * pattern transform`.
                    let t = ts.pre_concat(pat.transform());
                    let (sx, sy) = (t.sx.hypot(t.ky), t.kx.hypot(t.sy));
                    let r = pat.rect();
                    let tile = f64::from(r.width())
                        * f64::from(sx)
                        * f64::from(r.height())
                        * f64::from(sy);
                    if !(tile.is_finite() && tile <= MAX_PATTERN_TILE) || depth > 64 {
                        *sum = f64::INFINITY;
                        return;
                    }
                    *sum += tile * 10.0;
                    group_work(
                        pat.root(),
                        &usvg::Transform::from_scale(sx, sy),
                        depth + 1,
                        sum,
                    );
                }
            }
        }
        // The glyph groups of text; pictures are not weighed.
        _ => n.subroots(|s| group_work(s, ts, depth + 1, sum)),
    }
}

/// `node_filter_work` for a whole drawing drawn at `k` page pixels per user unit.
pub(crate) fn tree_filter_work(tree: &usvg::Tree, k: f32) -> f64 {
    let mut sum = 0.0;
    group_work(tree.root(), &usvg::Transform::from_scale(k, k), 0, &mut sum);
    sum
}

/// Natural size of the drawing in pixels (at 96 dpi), without rendering it.
pub fn natural_size(path: &Path) -> Result<(f32, f32), IoError> {
    let tree = guarded(|| parse(path))?;
    let s = tree.size();
    Ok((s.width(), s.height()))
}

pub(crate) fn parse(path: &Path) -> Result<usvg::Tree, IoError> {
    parse_named(path).map(|(t, _)| t)
}

/// Like `parse`, also returning the layer names found in the file (`<title>`, `inkscape:label`),
/// by element id.
pub(crate) fn parse_named(path: &Path) -> Result<(usvg::Tree, Labels), IoError> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_FILE_BYTES {
        return Err(corrupt("the SVG file is too large"));
    }
    parse_bytes_named(&std::fs::read(path)?)
}

/// Reads SVG text or bytes (the same limits and refusals as for a file).
#[cfg(test)]
pub(crate) fn parse_bytes(data: &[u8]) -> Result<usvg::Tree, IoError> {
    parse_bytes_named(data).map(|(t, _)| t)
}

/// What the pre-pass found by element id: layer names and arrowheads from markers.
#[derive(Default)]
pub(crate) struct Labels {
    pub names: std::collections::HashMap<String, String>,
    pub arrows: std::collections::HashMap<String, crate::svg_prescan::MarkerArrows>,
    /// Elements with markers that stay separate shapes.
    pub other_markers: usize,
    /// `<use>` id -> the `<symbol>` id it shows.
    pub symbol_uses: std::collections::HashMap<String, String>,
    /// `<symbol>` id -> its name.
    pub symbol_names: std::collections::HashMap<String, String>,
    /// `<text>` id -> its `<textPath>` attributes usvg does not read.
    pub text_paths: std::collections::HashMap<String, crate::svg_prescan::TextPathAttrs>,
}

impl Labels {
    pub fn get(&self, id: &str) -> Option<&String> {
        self.names.get(id)
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread started parsing an SVG (tests count parses with it).
    pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn parse_bytes_named(data: &[u8]) -> Result<(usvg::Tree, Labels), IoError> {
    #[cfg(test)]
    PARSES.with(|n| n.set(n.get() + 1));
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(corrupt("the SVG is too large"));
    }
    let inflated;
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        inflated = gunzip(data)?;
        if inflated.starts_with(&[0x1f, 0x8b]) {
            return Err(corrupt("the compressed SVG (.svgz) is compressed twice"));
        }
        &inflated[..]
    } else {
        data
    };
    let mut names = crate::svg_prescan::Names::default();
    let text = std::str::from_utf8(data);
    // Before roxmltree or usvg see the text: both read nested elements by recursion.
    if text.is_ok_and(|t| crate::xmldepth::too_deep(t, crate::xmldepth::MAX_XML_DEPTH)) {
        return Err(corrupt(crate::xmldepth::TOO_DEEP));
    }
    if let Ok(text) = text
        && let Ok(doc) = roxmltree::Document::parse_with_options(text, xml_options())
    {
        if let Some(why) = precheck_doc(&doc) {
            return Err(corrupt(why));
        }
        names = crate::svg_prescan::name_pass(text, &doc);
    }
    let patched = names.patched.take();
    let bytes = patched.as_deref().map_or(data, str::as_bytes);
    let tree = usvg::Tree::from_data(bytes, &options())
        .map_err(|e| corrupt(format!("cannot read the SVG: {e}")))?;
    Ok((
        tree,
        Labels {
            names: names.labels,
            arrows: names.arrows,
            other_markers: names.other_markers,
            symbol_uses: names.symbol_uses,
            symbol_names: names.symbol_names,
            text_paths: names.text_paths,
        },
    ))
}

/// Inflates a gzip stream (an `.svgz` file) to at most `MAX_FILE_BYTES`. The header is read by
/// hand (RFC 1952: fixed ten bytes, then the optional extra field, name, comment and header
/// checksum the flags announce); the deflate data after it is inflated by `miniz_oxide` with a
/// hard output limit, so a decompression bomb stops at the limit instead of filling the memory.
/// The trailer (CRC-32, size) is not checked: the XML parser refuses damaged text anyway.
pub(crate) fn gunzip(data: &[u8]) -> Result<Vec<u8>, IoError> {
    const BAD: &str = "the compressed SVG (.svgz) is damaged";
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err(corrupt(BAD));
    }
    let flags = data[3];
    if flags & 0xe0 != 0 {
        return Err(corrupt(BAD));
    }
    let mut at = 10usize;
    if flags & 4 != 0 {
        let n = data
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
            .ok_or_else(|| corrupt(BAD))?;
        at += 2 + n;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            let end = data
                .get(at..)
                .and_then(|rest| rest.iter().position(|&b| b == 0))
                .ok_or_else(|| corrupt(BAD))?;
            at += end + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    let body = data.get(at..).ok_or_else(|| corrupt(BAD))?;
    let limit = MAX_FILE_BYTES as usize;
    miniz_oxide::inflate::decompress_to_vec_with_limit(body, limit).map_err(|e| {
        if e.status == miniz_oxide::inflate::TINFLStatus::HasMoreOutput {
            corrupt("the compressed SVG (.svgz) inflates to more than 64 MB")
        } else {
            corrupt(BAD)
        }
    })
}

/// Packs `data` as a gzip stream (RFC 1952: the fixed ten-byte header with no optional fields,
/// the raw deflate data made by `miniz_oxide`, then the CRC-32 and the length modulo 2^32, both
/// little endian), as `.svgz` files hold it.
pub fn gzip_bytes(data: &[u8]) -> Vec<u8> {
    // Header: magic, deflate, no flags, no time, no extra flags, operating system "unknown".
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 9));
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// The CRC-32 of RFC 1952 (reflected polynomial 0xEDB88320, start and end inverted), from a
/// 256-entry table made on first use.
fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, slot) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    });
    let mut c = !0u32;
    for &b in data {
        c = table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

fn xml_options<'a>() -> roxmltree::ParsingOptions<'a> {
    roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    }
}

/// Largest number (in absolute value) an SVG may contain. usvg turns an arc into curves by its
/// length, so an arc with a radius near the `f32` limit never finishes (found by the grammar
/// fuzz test: `A641 3.4e38 ...` hung parsing; a radius of 1e30 took 3 s). Real drawings stay
/// far below this.
const MAX_NUMBER: f64 = 1e15;

/// Whether an attribute value or text of the SVG holds a number beyond `MAX_NUMBER` (or one that
/// is not finite). Links (`href`, where embedded pictures live) are skipped, and so are hex
/// colours and names (a number must not follow a letter, digit, `#` or `_`). When the text is
/// not even XML, usvg will refuse it anyway.
#[cfg(test)]
fn has_absurd_numbers(data: &[u8]) -> bool {
    precheck(data) == Some(ABSURD)
}

const ABSURD: &str = "the SVG holds numbers too large to draw (beyond a million billion)";
const CIRCLE: &str = "the SVG has links (href) that go round in a circle";
const TWO_LINKS: &str = "an element of the SVG has two different links (href and xlink:href)";

/// Refusals made on the plain XML before usvg reads it, for files on which usvg itself would
/// never finish: a number beyond `MAX_NUMBER`, and `href` links that run into a circle (usvg
/// follows a gradient's links looking for an attribute and loops forever when the chain enters
/// a circle that does not include the first element: `a -> b -> c -> b`; found by the grammar
/// fuzz test). `None` = nothing found (also when the text is not XML: usvg refuses it then).
#[cfg(test)]
fn precheck(data: &[u8]) -> Option<&'static str> {
    let text = std::str::from_utf8(data).ok()?;
    if crate::xmldepth::too_deep(text, crate::xmldepth::MAX_XML_DEPTH) {
        return Some(crate::xmldepth::TOO_DEEP);
    }
    let doc = roxmltree::Document::parse_with_options(text, xml_options()).ok()?;
    precheck_doc(&doc)
}

fn precheck_doc(doc: &roxmltree::Document) -> Option<&'static str> {
    let absurd = doc.descendants().any(|n| {
        n.attributes()
            .filter(|a| a.name() != "href")
            .any(|a| absurd_in(a.value(), a.name() == "d"))
            || (n.is_text() && n.text().is_some_and(|t| absurd_in(t, false)))
    });
    if absurd {
        return Some(ABSURD);
    }
    if let Some(why) = crate::svg_prescan::expansion_problem(doc) {
        return Some(why);
    }
    if crate::svg_prescan::text_path_too_large(doc) {
        return Some(crate::svg_prescan::TEXT_PATH_SIZE);
    }
    // Every element's link target, by id (`href` in any namespace: `xlink:href` too). An element
    // may carry both `href` and `xlink:href`; usvg reads them as one attribute and keeps one of
    // the two, so when they differ the file is refused rather than guessing which one usvg takes
    // (a circle behind the other link would hang it).
    let mut link: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let mut targets = n
            .attributes()
            .filter(|a| a.name() == "href")
            .map(|a| a.value());
        let first = targets.next();
        if targets.any(|t| Some(t) != first) {
            return Some(TWO_LINKS);
        }
        if let (Some(id), Some(to)) = (n.attribute("id"), first.and_then(|v| v.strip_prefix('#'))) {
            link.entry(id).or_insert(to);
        }
    }
    // Each element has at most one link, so walking from every start and stopping at an element
    // an earlier walk already cleared visits each element about once.
    let mut cleared: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for &start in link.keys() {
        let mut path = std::collections::HashSet::new();
        let mut at = start;
        loop {
            if cleared.contains(at) {
                break;
            }
            if !path.insert(at) {
                return Some(CIRCLE);
            }
            match link.get(at) {
                Some(&next) => at = next,
                None => break,
            }
        }
        cleared.extend(path);
    }
    None
}

/// `path`: the text is path data, where a command letter may stand right before a number.
fn absurd_in(s: &str, path: bool) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    // Where the last number ended: path data may run numbers together ("1.5.5e40").
    let mut ended = usize::MAX;
    while i < b.len() {
        let c = b[i];
        let starts =
            c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit));
        let after_word = i > 0
            && ended != i
            && (b[i - 1].is_ascii_digit()
                || (!path && b[i - 1].is_ascii_alphabetic())
                || matches!(b[i - 1], b'#' | b'_' | b'.'));
        if !starts || after_word {
            i += 1;
            continue;
        }
        let start = i;
        let mut dot = false;
        while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b'.' && !dot)) {
            dot |= b[i] == b'.';
            i += 1;
        }
        if i < b.len() && matches!(b[i], b'e' | b'E') {
            let mut j = i + 1;
            if j < b.len() && matches!(b[j], b'+' | b'-') {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_digit() {
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                i = j;
            }
        }
        if let Ok(v) = s[start..i].parse::<f64>()
            && !(v.is_finite() && v.abs() <= MAX_NUMBER)
        {
            return true;
        }
        ended = i;
    }
    false
}

/// Renders the SVG at its natural size. With `fit_within`, a drawing larger than that box is
/// scaled down to fit (never up). Always at most `MAX_SIDE` on either side.
pub fn rasterize(path: &Path, fit_within: Option<(u32, u32)>) -> Result<Rgba8Image, IoError> {
    guarded(|| rasterize_unguarded(path, fit_within))
}

fn rasterize_unguarded(path: &Path, fit_within: Option<(u32, u32)>) -> Result<Rgba8Image, IoError> {
    let tree = parse(path)?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return Err(corrupt("the SVG has no usable size"));
    }
    let mut scale = 1.0f32;
    if let Some((bw, bh)) = fit_within {
        scale = scale.min(bw as f32 / w).min(bh as f32 / h);
    }
    scale = scale.min(MAX_SIDE as f32 / w).min(MAX_SIDE as f32 / h);
    let (pw, ph) = (
        ((w * scale).round() as u32).max(1),
        ((h * scale).round() as u32).max(1),
    );
    if tree_filter_work(&tree, scale) > MAX_FILTER_WORK {
        return Err(corrupt(
            "the filters of the SVG would take too long to draw",
        ));
    }
    let mut pixmap =
        tiny_skia::Pixmap::new(pw, ph).ok_or_else(|| corrupt("the SVG is too large"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(pw as f32 / w, ph as f32 / h),
        &mut pixmap.as_mut(),
    );

    // tiny-skia stores premultiplied alpha; our layers use straight alpha.
    let mut data = pixmap.take();
    for px in data.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Ok(Rgba8Image {
        width: pw,
        height: ph,
        data,
        source_profile: None, // SVG colours are sRGB by definition
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg_file(name: &str, text: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("nvp-svg-test-{}-{name}", std::process::id()));
        std::fs::write(&path, text).expect("write");
        path
    }

    const SAMPLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
        <rect x="0" y="0" width="50" height="50" fill="#ff0000"/>
        <rect x="50" y="0" width="50" height="50" fill="#0000ff" fill-opacity="0.5"/>
    </svg>"##;

    #[test]
    fn renders_shapes_with_straight_alpha_and_the_natural_size() {
        let path = svg_file("sample.svg", SAMPLE);
        assert_eq!(natural_size(&path).expect("size"), (100.0, 50.0));
        let img = rasterize(&path, None).expect("render");
        std::fs::remove_file(&path).ok();
        assert_eq!((img.width, img.height), (100, 50));
        let px = |x: usize, y: usize| &img.data[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4];
        assert_eq!(px(10, 10), &[255, 0, 0, 255], "opaque red");
        let blue = px(75, 25);
        assert!(
            (i32::from(blue[3]) - 128).abs() <= 1,
            "half transparent: {blue:?}"
        );
        assert!(
            blue[0] <= 1 && blue[1] <= 1 && blue[2] >= 254,
            "colour is straight, not premultiplied: {blue:?}"
        );
    }

    #[test]
    fn large_drawings_are_scaled_down_to_fit_but_small_ones_are_not_scaled_up() {
        let path = svg_file("fit.svg", SAMPLE);
        let fitted = rasterize(&path, Some((50, 50))).expect("render");
        assert_eq!((fitted.width, fitted.height), (50, 25), "aspect ratio kept");
        let roomy = rasterize(&path, Some((1000, 1000))).expect("render");
        assert_eq!((roomy.width, roomy.height), (100, 50), "never scaled up");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn absurd_sizes_are_capped() {
        let path = svg_file(
            "huge.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000000" height="500000"><rect width="10" height="10"/></svg>"#,
        );
        let img = rasterize(&path, None).expect("render");
        std::fs::remove_file(&path).ok();
        assert!(img.width <= MAX_SIDE && img.height <= MAX_SIDE);
        assert_eq!(img.width, MAX_SIDE, "scaled so the longer side fits");
    }

    #[test]
    fn links_to_local_files_are_not_followed() {
        // Write a real PNG next to the SVG and link to it by path: it must not be drawn.
        let png =
            std::env::temp_dir().join(format!("nvp-svg-test-{}-secret.png", std::process::id()));
        crate::write_png_linear(&png, 1, 1, &[[1.0, 0.0, 0.0, 1.0]]).expect("png");
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="{}" width="10" height="10"/></svg>"#,
            png.display()
        );
        let path = svg_file("link.svg", &text);
        let img = rasterize(&path, None).expect("render");
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(&png).ok();
        assert!(
            img.data.as_chunks::<4>().0.iter().all(|p| p[3] == 0),
            "nothing was drawn"
        );
    }

    #[test]
    fn embedded_images_are_drawn() {
        // A 1x1 red PNG as a data URI.
        let png =
            std::env::temp_dir().join(format!("nvp-svg-test-{}-embed.png", std::process::id()));
        crate::write_png_linear(&png, 1, 1, &[[1.0, 0.0, 0.0, 1.0]]).expect("png");
        let bytes = std::fs::read(&png).expect("read");
        std::fs::remove_file(&png).ok();
        let b64 = base64_encode(&bytes);
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/png;base64,{b64}" width="4" height="4"/></svg>"#
        );
        let path = svg_file("embed.svg", &text);
        let img = rasterize(&path, None).expect("render");
        std::fs::remove_file(&path).ok();
        assert_eq!(&img.data[..4], &[255, 0, 0, 255]);
    }

    fn images_in(g: &usvg::Group) -> usize {
        g.children()
            .iter()
            .map(|n| match n {
                usvg::Node::Image(_) => 1,
                usvg::Node::Group(c) => images_in(c),
                _ => 0,
            })
            .sum()
    }

    fn with_image(mime: &str, data: &[u8]) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:{mime};base64,{}" width="4" height="4"/></svg>"#,
            base64_encode(data)
        )
    }

    #[test]
    fn embedded_pictures_get_the_same_checks_as_the_file() {
        let fine = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>"#;
        let tree = parse_bytes(with_image("image/svg+xml", fine.as_bytes()).as_bytes()).unwrap();
        assert_eq!(images_in(tree.root()), 1, "a harmless embedded SVG is kept");
        // An embedded SVG with what the outer file would be refused for (numbers beyond the cap
        // here; an arc of radius 1e38 hangs usvg) is left out, not read by usvg's own reader.
        let absurd = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="1e20" height="4"/></svg>"#;
        for mime in ["image/svg+xml", "text/plain"] {
            let tree = parse_bytes(with_image(mime, absurd.as_bytes()).as_bytes()).unwrap();
            assert_eq!(images_in(tree.root()), 0, "{mime}");
        }
        // A picture whose header claims more pixels than allowed is never decoded.
        let small = crate::tests::png_header_only(64, 64, 8);
        let tree = parse_bytes(with_image("image/png", &small).as_bytes()).unwrap();
        assert_eq!(images_in(tree.root()), 1);
        for (w, h) in [(100_000, 100_000), (20_000, 10), (9000, 9000)] {
            let big = crate::tests::png_header_only(w, h, 8);
            for mime in ["image/png", "text/plain", "image/jpeg"] {
                let tree = parse_bytes(with_image(mime, &big).as_bytes()).unwrap();
                assert_eq!(images_in(tree.root()), 0, "{w} x {h} as {mime}");
            }
        }
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0, 0, 0]);
        let tree = parse_bytes(with_image("image/gif", &gif).as_bytes()).unwrap();
        assert_eq!(images_in(tree.root()), 0, "a 65535 x 65535 GIF");
    }

    #[test]
    fn a_second_link_on_an_element_cannot_hide_a_circle() {
        // usvg reads `href` and `xlink:href` as one attribute (the later one wins); the circle
        // check must see both, whichever usvg takes.
        for (first, second) in [("#z", "#b"), ("#b", "#z")] {
            let text = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs>
                <linearGradient id="a" href="{first}" xlink:href="{second}"/>
                <linearGradient id="b" href="#c"/><linearGradient id="c" href="#b"/>
                <linearGradient id="z"/></defs></svg>"##
            );
            assert_eq!(
                precheck(text.as_bytes()),
                Some(TWO_LINKS),
                "{first} {second}"
            );
        }
        let same = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs>
            <linearGradient id="a" href="#z" xlink:href="#z"/><linearGradient id="z"/></defs></svg>"##;
        assert_eq!(precheck(same.as_bytes()), None);
    }

    #[test]
    fn nesting_deeper_than_usvg_reads_is_refused_before_any_walk() {
        let deep = |n: usize| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg">{}<rect/>{}</svg>"#,
                "<g>".repeat(n),
                "</g>".repeat(n)
            )
        };
        assert_eq!(precheck(deep(1000).as_bytes()), None);
        // Half a million levels would overflow the stack of the recursive pre-pass walks.
        // (roxmltree's own tokenizer recursed until the stack overflowed and the program aborted.)
        assert_eq!(
            precheck(deep(500_000).as_bytes()),
            Some(crate::xmldepth::TOO_DEEP)
        );
        assert!(parse_bytes(deep(500_000).as_bytes()).is_err());
        // `<use>` chains count too: each copy is one level more for usvg.
        let mut chain =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><defs><g id="u0"><rect/></g>"#);
        for i in 1..3000 {
            chain.push_str(&format!(r##"<g id="u{i}"><use href="#u{}"/></g>"##, i - 1));
        }
        chain.push_str(r##"</defs><use href="#u2999"/></svg>"##);
        assert_eq!(
            precheck(chain.as_bytes()),
            Some(crate::svg_prescan::TOO_DEEP)
        );
    }

    /// A gzip stream as `gzip` writes it (header with a file name, deflate data, trailer).
    pub(crate) fn gzip(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 3];
        out.extend_from_slice(b"drawing.svg\0");
        out.extend(miniz_oxide::deflate::compress_to_vec(data, 6));
        out.extend_from_slice(&[0; 8]);
        out
    }

    #[test]
    fn the_gzip_writer_makes_standard_streams_that_read_back() {
        // The check value of the CRC-32 used by gzip (RFC 1952 / ISO 3309).
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        let text = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".repeat(50);
        let packed = gzip_bytes(&text);
        assert_eq!(&packed[..4], &[0x1f, 0x8b, 8, 0]);
        assert!(packed.len() < text.len() / 4);
        assert_eq!(gunzip(&packed).unwrap(), text);
        let n = packed.len();
        assert_eq!(packed[n - 8..n - 4], crc32(&text).to_le_bytes());
        assert_eq!(packed[n - 4..], (text.len() as u32).to_le_bytes());
        // Python's gzip module reads it too, when it is there.
        let file = std::env::temp_dir().join(format!("nvp-gzip-{}.svgz", std::process::id()));
        std::fs::write(&file, &packed).unwrap();
        if let Ok(out) = std::process::Command::new("python3")
            .args([
                "-I",
                "-c",
                "import gzip,sys; sys.stdout.buffer.write(gzip.open(sys.argv[1]).read())",
            ])
            .arg(&file)
            .output()
            && out.status.success()
        {
            assert_eq!(out.stdout, text);
        }
        std::fs::remove_file(&file).ok();
        assert_eq!(gunzip(&gzip_bytes(b"")).unwrap(), b"");
    }

    #[test]
    fn compressed_svgz_files_open_and_bombs_stop_at_the_limit() {
        let text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#ff0000"/></svg>"##;
        let file = svg_file("packed.svgz", "");
        std::fs::write(&file, gzip(text.as_bytes())).expect("write");
        let img = rasterize(&file, None).expect("svgz opens");
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(&img.data[..4], &[255, 0, 0, 255]);
        // 80 MB of spaces packs into about 80 KB and must stop at the 64 MB limit.
        let mut bomb = b"<svg xmlns=\"http://www.w3.org/2000/svg\">".to_vec();
        bomb.extend(std::iter::repeat_n(b' ', 80 << 20));
        bomb.extend_from_slice(b"</svg>");
        let packed = gzip(&bomb);
        assert!(packed.len() < 1 << 20);
        let Err(err) = parse_bytes(&packed) else {
            panic!("bomb not refused");
        };
        assert!(err.to_string().contains("64 MB"), "{err}");
        // Twice compressed, truncated headers and garbage after the magic are refused.
        assert!(parse_bytes(&gzip(&gzip(text.as_bytes()))).is_err());
        for cut in [3usize, 10, 14, 20] {
            let g = gzip(text.as_bytes());
            assert!(parse_bytes(&g[..cut.min(g.len())]).is_err(), "cut {cut}");
        }
        assert!(
            parse_bytes(&[
                0x1f, 0x8b, 8, 0xff, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8
            ])
            .is_err()
        );
        std::fs::remove_file(&file).ok();
    }

    #[test]
    fn broken_compressed_and_oversized_inputs_are_errors() {
        let bad = svg_file("bad.svg", "<svg><not closed");
        assert!(rasterize(&bad, None).is_err());
        std::fs::write(&bad, [0x1f, 0x8b, 8, 0, 0, 0, 0, 0]).expect("write");
        let err = rasterize(&bad, None).err().expect("broken gzip refused");
        assert!(err.to_string().contains("compressed"), "{err}");
        let empty = svg_file(
            "empty.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"/>"#,
        );
        assert!(rasterize(&empty, None).is_err());
        assert!(rasterize(&bad.with_extension("missing"), None).is_err());
        std::fs::remove_file(&bad).ok();
        std::fs::remove_file(&empty).ok();
    }

    #[test]
    fn absurdly_large_numbers_are_found_and_ordinary_ones_are_not() {
        for bad in [
            "M0 0 A641 3.4e38 147 1 0 605.5 -19.75",
            "M1.5.5e40 2",
            "M0 0L2e20 1",
        ] {
            assert!(absurd_in(bad, true), "{bad}");
        }
        for bad in ["1e999", "scale(10000000000000000)", "3.4e38"] {
            assert!(absurd_in(bad, false), "{bad}");
        }
        for fine in [
            "#1e4400",
            "g1e99",
            "M0 0 L1e9 -1e9",
            "1.5e2.5e3",
            "url(#p1e40)",
            "",
            "e40",
        ] {
            assert!(!absurd_in(fine, false), "{fine}");
        }
        // An arc this large hung usvg; it is refused at once now. Embedded data is not read.
        let arc = br##"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50"><path d="M0 0 A641 3.4e38 147 1 0 605.5 -19.75" fill="#000"/></svg>"##;
        let start = std::time::Instant::now();
        assert!(parse_bytes(arc).is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        let data = br##"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="5"><image href="data:image/png;base64,AA+1e99/" width="5" height="5"/><rect width="5" height="5"/></svg>"##;
        assert!(!has_absurd_numbers(data));
    }

    /// usvg looped forever on `p5 -> p2 -> p3 -> p2` (a chain that runs into a circle).
    #[test]
    fn links_that_run_into_a_circle_are_refused_at_once() {
        let looping = br##"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50"><defs>
          <linearGradient id="p2" spreadMethod="reflect" href="#p3" x1="625.5"><stop offset="0" stop-color="red"/></linearGradient>
          <linearGradient id="p3" spreadMethod="repeat" href="#p2" x1="-9.75" x2="730.25"><stop offset="1" stop-color="blue"/></linearGradient>
          <linearGradient id="p5" spreadMethod="reflect" href="#p2" x1="482"><stop offset="0.5" stop-color="red"/></linearGradient></defs>
          <path d="M671 -244 C679 1e9 14 380 49 90" fill="none" stroke="url(#p5)" stroke-width="23"/></svg>"##;
        let start = std::time::Instant::now();
        let Err(err) = parse_bytes(looping) else {
            panic!("refused")
        };
        assert!(err.to_string().contains("circle"), "{err}");
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        // A long chain without a circle is fine.
        let mut chain = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50"><defs><linearGradient id="g0"><stop offset="0" stop-color="red"/></linearGradient>"#,
        );
        for i in 1..200 {
            chain.push_str(&format!(
                r##"<linearGradient id="g{i}" xlink:href="#g{}" xmlns:xlink="http://www.w3.org/1999/xlink"/>"##,
                i - 1
            ));
        }
        chain.push_str(r##"</defs><rect width="9" height="9" fill="url(#g199)"/></svg>"##);
        assert_eq!(precheck(chain.as_bytes()), None);
    }

    /// Standard base64, enough for the test above.
    fn base64_encode(data: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |a, (i, b)| a | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
}
