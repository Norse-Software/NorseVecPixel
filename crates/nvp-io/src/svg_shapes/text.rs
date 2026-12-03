//! SVG `<text>` as editable text (import) and text layers as `<text>` (export).
//!
//! IMPORT: usvg has already laid the text out (its glyph outlines are the fallback), but it also
//! keeps the text chunks with their spans. A chunk that only uses what a Vecpixel text layer can
//! hold (one line, solid fill, no stroke, no per-letter positions or turns, no baseline shifts,
//! one letter spacing) becomes an [`SvgTextChunk`]: the text, its look as a `TextData` (spans
//! for the parts that differ), the point its baseline is anchored at and the `text-anchor`. A
//! text whose only chunk runs along ONE `<textPath>` (one path of one part) becomes a text on a
//! path (`TextData::path`, see [`path_spec`]). Whether the fonts are installed is decided by the
//! program when it builds the layer (it has the font library); it falls back to the outlines
//! then.
//!
//! EXPORT: [`write_text`] writes a text layer as `<text xml:space="preserve">` with one `<tspan>`
//! per laid-out line at the position the program's own layout put it (so wrapping, alignment and
//! line spacing come out as drawn) and nested `<tspan>`s for parts with their own look; a text on
//! a path is `<text><textPath>` ([`write_path_text`]).

use std::fmt::Write as _;

use nvp_core::{SpanStyle, TextAlign, TextData, TextSpan};
use resvg::usvg;

use super::{Affine, SvgItem, escape, num};

/// Where a line's anchor point is (SVG `text-anchor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAnchor {
    Start,
    Middle,
    End,
}

/// One chunk of an SVG text (a line placed by its own `x`/`y`).
pub struct SvgTextChunk {
    /// The words and their look, in the text's own units (`origin` is (0, 0); the program puts
    /// the layer where `at` says). `family` is the first of `families[0]`.
    pub data: TextData,
    /// The font families the SVG asks for: one list for the layer (index 0) and one per span of
    /// `data.spans` (index 1..), in the order given; generic names are `serif`, `sans-serif`,
    /// `monospace`, `cursive`, `fantasy`.
    pub families: Vec<Vec<String>>,
    /// The point on the first baseline the anchor refers to, in the text's own units (before
    /// `scale`).
    pub at: (f32, f32),
    pub anchor: SvgAnchor,
    /// `data` is set at this multiple of the SVG size (so the letters are drawn at about the size
    /// they show on the page); the layer is scaled by `1 / scale` again.
    pub scale: f32,
    /// For text on a path: the id of the element the `<textPath>` follows (the program links
    /// the text to that shape layer when the path is imported as one).
    pub path_ref: Option<String>,
}

impl SvgTextChunk {
    /// The same chunk (for telling symbol instances apart; `path_ref` does not count).
    pub(crate) fn same(&self, o: &SvgTextChunk) -> bool {
        self.data == o.data
            && self.families == o.families
            && self.at == o.at
            && self.anchor == o.anchor
            && self.scale == o.scale
    }
}

/// A `<text>` element.
pub struct SvgText {
    pub name: String,
    pub chunks: Vec<SvgTextChunk>,
    /// From the text's own units to the page: `[sx, ky, kx, sy, tx, ty]`.
    pub to_page: [f32; 6],
    /// The glyph outlines usvg made, used when the text cannot be set with the program's fonts.
    pub outlines: Vec<SvgItem>,
}

fn family_name(f: &usvg::FontFamily) -> String {
    match f {
        usvg::FontFamily::Serif => "serif".into(),
        usvg::FontFamily::SansSerif => "sans-serif".into(),
        usvg::FontFamily::Cursive => "cursive".into(),
        usvg::FontFamily::Fantasy => "fantasy".into(),
        usvg::FontFamily::Monospace => "monospace".into(),
        usvg::FontFamily::Named(s) => s.chars().filter(|c| !c.is_control()).take(120).collect(),
    }
}

/// The look of one usvg span, or why it cannot be a text layer's.
struct Look {
    style: SpanStyle,
    families: Vec<String>,
    letter_spacing: f32,
}

fn look_of(s: &usvg::TextSpan) -> Result<Look, &'static str> {
    if !s.is_visible() {
        return Err("hidden parts");
    }
    if s.stroke().is_some() {
        return Err("letters with an outline");
    }
    let fill = s.fill().ok_or("letters without a fill")?;
    let usvg::Paint::Color(c) = fill.paint() else {
        return Err("letters painted with a gradient or pattern");
    };
    if s.baseline_shift()
        .iter()
        .any(|b| *b != usvg::BaselineShift::Baseline)
    {
        return Err("raised or lowered letters (baseline-shift)");
    }
    if !matches!(
        s.dominant_baseline(),
        usvg::DominantBaseline::Auto | usvg::DominantBaseline::Alphabetic
    ) || !matches!(
        s.alignment_baseline(),
        usvg::AlignmentBaseline::Auto
            | usvg::AlignmentBaseline::Baseline
            | usvg::AlignmentBaseline::Alphabetic
    ) {
        return Err("another baseline than the alphabetic one");
    }
    if s.small_caps() {
        return Err("small capitals");
    }
    if s.word_spacing().abs() > 1e-3 || s.text_length().is_some() {
        return Err("word spacing or a forced text length");
    }
    let d = s.decoration();
    if d.overline().is_some() {
        return Err("an overline");
    }
    let size = s.font_size().get();
    let font = s.font();
    let a = (fill.opacity().get().clamp(0.0, 1.0) * 255.0).round() as u8;
    Ok(Look {
        style: SpanStyle {
            bold: Some(font.weight() >= 600),
            italic: Some(font.style() != usvg::FontStyle::Normal),
            color: Some([c.red, c.green, c.blue, a]),
            size: Some(size),
            family: font.families().first().map(family_name),
            underline: Some(d.underline().is_some()),
            strike: Some(d.line_through().is_some()),
            ..SpanStyle::default()
        },
        families: font.families().iter().map(family_name).collect(),
        letter_spacing: s.letter_spacing(),
    })
}

/// Text sizes a layer can hold.
const MIN_SIZE: f32 = 4.0;
const MAX_SIZE: f32 = 2000.0;

/// The chunks of `t`, or why it must stay outlines. `to_page` is the map from the text's units
/// to the page (only its scale is used, to choose the size the letters are set at).
pub(super) fn chunks_of(
    t: &usvg::Text,
    to_page: &Affine,
    attrs: Option<crate::svg_prescan::TextPathAttrs>,
) -> Result<Vec<SvgTextChunk>, &'static str> {
    let attrs = attrs.unwrap_or_default();
    if attrs.stretch {
        return Err("letters stretched along their path (method=\"stretch\")");
    }
    if attrs.odd {
        return Err("a text path with an unknown side, method or spacing");
    }
    if t.writing_mode() != usvg::WritingMode::LeftToRight {
        return Err("vertical text");
    }
    if t.rotate().iter().any(|r| r.abs() > 1e-4) {
        return Err("turned letters (rotate)");
    }
    if t.dx().iter().chain(t.dy()).any(|d| d.abs() > 1e-4) {
        return Err("letters moved one by one (dx, dy)");
    }
    let page_scale = super::stretch(to_page);
    let mut out = Vec::new();
    let on_path = t
        .chunks()
        .iter()
        .any(|c| matches!(c.text_flow(), usvg::TextFlow::Path(_)));
    if on_path && t.chunks().iter().filter(|c| !c.text().is_empty()).count() > 1 {
        return Err("text on a path mixed with other text or several paths");
    }
    for (i, ch) in t.chunks().iter().enumerate() {
        let (x, y) = match (ch.x(), ch.y()) {
            // Along a path `x` moves the text along it; resvg ignores `y` there.
            _ if on_path => (ch.x().unwrap_or(0.0), 0.0),
            (Some(x), Some(y)) => (x, y),
            (x, y) if i == 0 => (x.unwrap_or(0.0), y.unwrap_or(0.0)),
            _ => return Err("parts that continue where the last one ended"),
        };
        if !(x.is_finite() && y.is_finite()) {
            return Err("a position that is not a number");
        }
        let text = ch.text();
        if text.is_empty() {
            continue;
        }
        if text.chars().any(char::is_control) {
            return Err("line breaks or tabs inside the text");
        }
        if text.chars().count() > nvp_core::text::MAX_TEXT_CHARS {
            return Err("a very long text");
        }
        let spans = ch.spans();
        if spans.is_empty() {
            return Err("a text without a style");
        }
        // The spans must cover the text, in order, on character boundaries.
        let mut pos = 0;
        for s in spans {
            if s.start() != pos
                || s.end() <= s.start()
                || s.end() > text.len()
                || !text.is_char_boundary(s.end())
            {
                return Err("parts of the text that are not drawn");
            }
            pos = s.end();
        }
        if pos != text.len() {
            return Err("parts of the text that are not drawn");
        }
        if spans.len() > nvp_core::text::MAX_SPANS {
            return Err("too many differently styled parts");
        }
        let looks = spans.iter().map(look_of).collect::<Result<Vec<_>, _>>()?;
        let spacing = looks[0].letter_spacing;
        if looks
            .iter()
            .any(|l| (l.letter_spacing - spacing).abs() > 1e-3)
        {
            return Err("letter spacing that changes inside the text");
        }
        // Sizes in SVG units; the letters are set at about the size they show on the page.
        let (lo, hi) = looks.iter().fold((f32::MAX, 0.0f32), |(lo, hi), l| {
            let s = l.style.size.unwrap_or(16.0);
            (lo.min(s), hi.max(s))
        });
        let mut k = if page_scale.is_finite() && page_scale > 1e-6 {
            page_scale
        } else {
            1.0
        };
        if lo * k < MIN_SIZE {
            k = MIN_SIZE / lo;
        }
        if hi * k > MAX_SIZE {
            k = MAX_SIZE / hi;
        }
        if !(k.is_finite() && lo * k >= MIN_SIZE * 0.999 && hi * k <= MAX_SIZE * 1.001) {
            return Err("letter sizes too far apart or out of range");
        }
        let spacing = spacing * k;
        if !(-20.0..=200.0).contains(&spacing) {
            return Err("letter spacing out of range");
        }
        let base = &looks[0].style;
        let mut data = TextData {
            text: text.to_string(),
            family: base.family.clone().unwrap_or_else(|| "serif".into()),
            bold: base.bold.unwrap_or(false),
            italic: base.italic.unwrap_or(false),
            size: base.size.unwrap_or(16.0) * k,
            color: base.color.unwrap_or([0, 0, 0, 255]),
            align: TextAlign::Left,
            letter_spacing: spacing,
            ..TextData::default()
        };
        let mut families = vec![looks[0].families.clone()];
        for (s, l) in spans.iter().zip(&looks) {
            let st = &l.style;
            let differ = |a: &Option<bool>, b: bool| a.filter(|v| *v != b);
            let style = SpanStyle {
                bold: differ(&st.bold, data.bold),
                italic: differ(&st.italic, data.italic),
                color: st.color.filter(|c| *c != data.color),
                size: st
                    .size
                    .map(|v| v * k)
                    .filter(|v| (v - data.size).abs() > 1e-3),
                family: st.family.clone().filter(|f| *f != data.family),
                underline: st.underline.filter(|u| *u),
                strike: st.strike.filter(|u| *u),
                ..SpanStyle::default()
            };
            if style != SpanStyle::default() {
                data.spans.push(TextSpan {
                    start: s.start(),
                    end: s.end(),
                    style,
                });
                families.push(l.families.clone());
            }
        }
        // A look that every span sets (underline of the whole text) belongs to the layer, but
        // `TextData` has no layer-wide underline: it stays a span over everything.
        let anchor = match ch.anchor() {
            usvg::TextAnchor::Start => SvgAnchor::Start,
            usvg::TextAnchor::Middle => SvgAnchor::Middle,
            usvg::TextAnchor::End => SvgAnchor::End,
        };
        if let usvg::TextFlow::Path(tp) = ch.text_flow() {
            // The box origin, in the text's units; the letters follow `data.path`.
            let at = path_spec(
                &mut data,
                &tp,
                x + tp.start_offset(),
                anchor,
                k,
                attrs.right,
            )?;
            out.push(SvgTextChunk {
                data,
                families,
                at,
                anchor: SvgAnchor::Start,
                scale: k,
                path_ref: Some(tp.id().to_string()),
            });
            continue;
        }
        out.push(SvgTextChunk {
            data,
            families,
            at: (x, y),
            anchor,
            scale: k,
            path_ref: None,
        });
    }
    if out.is_empty() {
        return Err("no letters");
    }
    Ok(out)
}

/// Most points one curve of a followed path is flattened into.
const CURVE_STEPS: f32 = 32.0;
/// Most points of a followed path before it is thinned.
const MAX_FLAT_POINTS: usize = 20_000;

/// Puts the path `tp` (text units) into `data.path` as the program's text-on-path: flattened,
/// in the text box's units (`k` times the text units), moved so it lies well inside the box,
/// starting `offset` text units along it with the chunk's anchor as the alignment. Returns where
/// the box's origin is, in text units. The path is kept OPEN even when it is closed (the closing
/// segment becomes its last part): SVG does not let text run on past the end of a closed path,
/// the program would.
fn path_spec(
    data: &mut TextData,
    tp: &usvg::TextPath,
    offset: f32,
    anchor: SvgAnchor,
    k: f32,
    right: bool,
) -> Result<(f32, f32), &'static str> {
    use usvg::tiny_skia_path::PathSegment as S;
    if data
        .spans
        .iter()
        .any(|s| s.style.underline == Some(true) || s.style.strike == Some(true))
    {
        return Err("underlined or struck-through letters on a path");
    }
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let (mut moves, mut done) = (0, false);
    let mut last = (0.0f32, 0.0f32);
    let steps = |ctrl: &[(f32, f32)]| -> usize {
        let l: f32 = ctrl
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .sum();
        (l * k / 3.0).ceil().clamp(2.0, CURVE_STEPS) as usize
    };
    for seg in tp.path().segments() {
        if done {
            return Err("text on a path of several parts");
        }
        match seg {
            S::MoveTo(p) => {
                moves += 1;
                if moves > 1 {
                    return Err("text on a path of several parts");
                }
                last = (p.x, p.y);
                pts.push(last);
            }
            S::LineTo(p) => {
                last = (p.x, p.y);
                pts.push(last);
            }
            S::QuadTo(c, p) => {
                let (c, p) = ((c.x, c.y), (p.x, p.y));
                let n = steps(&[last, c, p]);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    pts.push((
                        u * u * last.0 + 2.0 * u * t * c.0 + t * t * p.0,
                        u * u * last.1 + 2.0 * u * t * c.1 + t * t * p.1,
                    ));
                }
                last = p;
            }
            S::CubicTo(c1, c2, p) => {
                let (c1, c2, p) = ((c1.x, c1.y), (c2.x, c2.y), (p.x, p.y));
                let n = steps(&[last, c1, c2, p]);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    pts.push((
                        a * last.0 + b * c1.0 + c * c2.0 + d * p.0,
                        a * last.1 + b * c1.1 + c * c2.1 + d * p.1,
                    ));
                }
                last = p;
            }
            S::Close => {
                if let Some(&first) = pts.first() {
                    pts.push(first);
                }
                done = true;
            }
        }
        if pts.len() > MAX_FLAT_POINTS {
            return Err("text on a very detailed path");
        }
    }
    let mut pts: Vec<(f32, f32)> = pts.into_iter().map(|p| (p.0 * k, p.1 * k)).collect();
    if pts
        .iter()
        .any(|p| !(p.0.is_finite() && p.1.is_finite() && p.0.abs() < 1e7 && p.1.abs() < 1e7))
    {
        return Err("text on a path that is out of range");
    }
    pts.dedup();
    let max = nvp_core::textpath::MAX_PATH_POINTS;
    if pts.len() > max {
        let step = pts.len().div_ceil(max - 1);
        let end = pts[pts.len() - 1];
        pts = pts.into_iter().step_by(step).collect();
        if pts.last() != Some(&end) {
            pts.push(end);
        }
    }
    let len: f32 = pts
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    if pts.len() < 2 || len.is_nan() || len <= 1e-3 {
        return Err("text on a path without length");
    }
    let (x0, y0) = pts
        .iter()
        .fold((f32::MAX, f32::MAX), |(a, b), p| (a.min(p.0), b.min(p.1)));
    // Room around the line for the letters standing on it (as the program's own tool does).
    let m = (data.size * 1.5).ceil() + 2.0;
    let b0 = (x0.floor() - m, y0.floor() - m);
    for p in &mut pts {
        *p = (p.0 - b0.0, p.1 - b0.1);
    }
    if pts.iter().any(|p| p.0 >= 39_000.0 || p.1 >= 39_000.0) {
        return Err("text on a path too large to follow");
    }
    let start = offset * k / len;
    if !(-1.0..=2.0).contains(&start) {
        return Err("text that starts far off its path");
    }
    let mut spec = nvp_core::TextPathSpec {
        points: pts,
        start,
        align: match anchor {
            SvgAnchor::Start => nvp_core::PathAlign::Start,
            SvgAnchor::Middle => nvp_core::PathAlign::Centre,
            SvgAnchor::End => nvp_core::PathAlign::End,
        },
        // `side="right"` runs the text along the path backwards (SVG 2: "effectively reverses
        // the path"); the start offset is then measured from the other end, as `flip` does.
        flip: right,
        ..nvp_core::TextPathSpec::default()
    };
    if !spec.sanitize() {
        return Err("text on a path without length");
    }
    data.path = Some(spec);
    Ok((b0.0 / k, b0.1 / k))
}

// ------------------------------------------------------------------------------ export

/// One laid-out line of a text layer: the byte range of the stored text it shows and where its
/// first letter's pen position is (layer pixels, on the baseline).
#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub range: std::ops::Range<usize>,
    pub x: f32,
    pub y: f32,
}

/// The lines of a text as the program lays them out (`data` already resolved: styles and
/// fields filled in). `None` = the letters cannot be found again in the text (a hyphen added at
/// a line end, a letter replaced by the shaper ...) or there is no font: the layer is then
/// written as a picture.
pub(super) fn text_lines(lib: &nvp_text::FontLibrary, data: &TextData) -> Option<Vec<TextLine>> {
    let runs = nvp_text::text_runs(lib, data, &[], 0).ok()?;
    let text = &data.text;
    let mut lines: Vec<TextLine> = Vec::new();
    let mut cursor = 0usize;
    let mut last_y = f32::NAN;
    for g in &runs.glyphs {
        if g.text.is_empty() {
            continue;
        }
        let found = cursor + text.get(cursor..)?.find(g.text.as_str())?;
        // Only white space (or soft hyphens) may be skipped between letters.
        if !text[cursor..found]
            .chars()
            .all(|c| c.is_whitespace() || c == '\u{ad}')
        {
            return None;
        }
        let end = found + g.text.len();
        if lines.is_empty() || (g.y - last_y).abs() > 0.5 {
            lines.push(TextLine {
                range: found..end,
                x: g.x,
                y: g.y,
            });
        } else if let Some(l) = lines.last_mut() {
            l.range.end = end;
        }
        last_y = g.y;
        cursor = end;
    }
    (!lines.is_empty()).then_some(lines)
}

/// Why a text layer is written as a picture instead of `<text>`, if it is.
pub(super) fn cannot_write(
    doc: &nvp_core::Document,
    id: nvp_core::LayerId,
) -> Option<&'static str> {
    let data = doc.text(id)?;
    if doc.chain_of(id).len() > 1 {
        return Some("it flows through linked frames");
    }
    if doc.frame(id).is_some_and(|f| !f.auto_size) {
        return Some("it sits in a fixed frame");
    }
    if data.outline.is_some() || data.shadow.is_some() {
        return Some("it has an outline or a shadow");
    }
    if let Some(p) = &data.path {
        if p.side == nvp_core::PathSide::Below {
            return Some("its letters hang below its path");
        }
        if data.text.contains('\n') {
            return Some("it runs along a path in several lines");
        }
        if data.box_width.is_some() {
            return Some("it runs along a path with a wrap width");
        }
    }
    if data.toc.is_some() || data.index.is_some() || data.footnote_area {
        return Some("it is a table of contents, an index or a footnote area");
    }
    if !data.features.is_empty() || data.spans.iter().any(|s| s.style.features.is_some()) {
        return Some("it uses OpenType settings");
    }
    if data.align == TextAlign::Justify || !data.paras.is_empty() {
        return Some("it has paragraph settings SVG cannot keep (justified, indents, tabs ...)");
    }
    if data.text.contains('\t') {
        return Some("it holds tabs");
    }
    // Right-to-left letters are laid out by bidi rules on both sides; a line written from its
    // first letter's position would not land where the program put it.
    if data
        .text
        .chars()
        .any(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF))
    {
        return Some("it holds right-to-left letters");
    }
    None
}

fn style_attrs(st: &SpanStyle, base: &TextData) -> String {
    let mut a = String::new();
    if let Some(f) = &st.family
        && *f != base.family
    {
        let _ = write!(a, " font-family=\"{}\"", escape(&css_family(f)));
    }
    if let Some(s) = st.size
        && (s - base.size).abs() > 1e-3
    {
        let _ = write!(a, " font-size=\"{}\"", num(s));
    }
    if let Some(b) = st.bold
        && b != base.bold
    {
        a.push_str(if b {
            " font-weight=\"bold\""
        } else {
            " font-weight=\"normal\""
        });
    }
    if let Some(i) = st.italic
        && i != base.italic
    {
        a.push_str(if i {
            " font-style=\"italic\""
        } else {
            " font-style=\"normal\""
        });
    }
    if let Some(c) = st.color
        && c != base.color
    {
        let _ = write!(a, " fill=\"#{:02x}{:02x}{:02x}\"", c[0], c[1], c[2]);
        if c[3] < 255 {
            let _ = write!(a, " fill-opacity=\"{}\"", num(f32::from(c[3]) / 255.0));
        }
    }
    let under = st.underline.unwrap_or(false);
    let strike = st.strike.unwrap_or(false);
    if under || strike {
        let _ = write!(
            a,
            " text-decoration=\"{}\"",
            match (under, strike) {
                (true, true) => "underline line-through",
                (true, false) => "underline",
                _ => "line-through",
            }
        );
    }
    a
}

/// A family name as CSS wants it: generic names bare, others quoted.
fn css_family(f: &str) -> String {
    match f {
        "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" => f.to_string(),
        _ => format!("'{}'", f.replace(['\'', '\\'], "")),
    }
}

/// The `<text>` element of a text layer (`t` = the layer's transform), or `None` when it is
/// written as a picture.
pub(super) fn write_text(
    data: &TextData,
    t: nvp_core::Transform,
    lines: &[TextLine],
    attrs: &str,
    title: &str,
) -> Option<String> {
    let mut s = text_open(data, t, data.letter_spacing, attrs, title);
    for line in lines {
        let _ = write!(s, "<tspan x=\"{}\" y=\"{}\">", num(line.x), num(line.y));
        pieces(data, line.range.clone(), &mut s)?;
        s.push_str("</tspan>");
    }
    s.push_str("</text>\n");
    Some(s)
}

/// The opening `<text ...>` tag with the layer's look and its `<title>`; `spacing` = the letter
/// spacing to write, `extra` = more attributes.
fn text_open(
    data: &TextData,
    t: nvp_core::Transform,
    spacing: f32,
    extra: &str,
    title: &str,
) -> String {
    let mut s = String::new();
    let c = data.color;
    let _ = write!(
        s,
        "<text xml:space=\"preserve\" transform=\"{}\" font-family=\"{}\" font-size=\"{}\"{}{} fill=\"#{:02x}{:02x}{:02x}\"",
        super::matrix(t),
        escape(&css_family(&data.family)),
        num(data.size),
        if data.bold {
            " font-weight=\"bold\""
        } else {
            ""
        },
        if data.italic {
            " font-style=\"italic\""
        } else {
            ""
        },
        c[0],
        c[1],
        c[2],
    );
    if c[3] < 255 {
        let _ = write!(s, " fill-opacity=\"{}\"", num(f32::from(c[3]) / 255.0));
    }
    if spacing.abs() > 1e-3 {
        let _ = write!(s, " letter-spacing=\"{}\"", num(spacing));
    }
    let _ = write!(s, "{extra}><title>{title}</title>");
    s
}

/// The letters of `range` with a nested `<tspan>` for every part that has its own look.
fn pieces(data: &TextData, r: std::ops::Range<usize>, s: &mut String) -> Option<()> {
    let text = &data.text;
    if r.start > r.end || r.end > text.len() || !text.is_char_boundary(r.start) {
        return None;
    }
    // Cut the range at every span edge inside it.
    let mut cuts = vec![r.start, r.end];
    for sp in &data.spans {
        for e in [sp.start, sp.end] {
            if e > r.start && e < r.end {
                cuts.push(e);
            }
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let piece = text.get(a..b)?;
        let st = data
            .spans
            .iter()
            .find(|sp| sp.start <= a && b <= sp.end)
            .map(|sp| style_attrs(&sp.style, data))
            .unwrap_or_default();
        if st.is_empty() {
            s.push_str(&escape(piece));
        } else {
            let _ = write!(s, "<tspan{st}>{}</tspan>", escape(piece));
        }
    }
    Some(())
}

/// A text that runs along a path as `<text><textPath>` (`cannot_write` has already refused what
/// does not fit). The path is written from the text's own copy of the outline (what the program
/// follows) into `defs` with the id `id`, in the layer's picture pixels (the text box sits at
/// the padding in the picture), so the text keeps its place whether or not the shape it came
/// from is in the file.
///
/// The program places a letter at the start of its advance with the baseline along the chord to
/// its end; SVG places the middle of the advance on the path, turned to the direction there. On
/// gentle curves the two agree to a fraction of a pixel. A closed path is written three times
/// round, starting a whole lap in, because the program lets the text run on past the start
/// point of a closed path and SVG does not.
pub(super) fn write_path_text(
    data: &TextData,
    t: nvp_core::Transform,
    attrs: &str,
    title: &str,
    defs: &mut String,
    id: &str,
) -> Option<String> {
    let spec = data.path.as_ref()?;
    let pad = data.padding() as f32;
    let mut pts: Vec<(f32, f32)> = spec.points.iter().map(|p| (p.0 + pad, p.1 + pad)).collect();
    if spec.flip {
        pts.reverse();
    }
    if pts.len() < 2 {
        return None;
    }
    let closed = spec.closed && pts.len() > 2;
    let mut ring = pts.clone();
    if closed {
        ring.push(pts[0]);
    }
    let len: f32 = ring
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    if !(len > 1e-3 && len.is_finite()) {
        return None;
    }
    let mut d = String::new();
    let laps = if closed { 3 } else { 1 };
    for lap in 0..laps {
        for (i, p) in pts.iter().enumerate() {
            let cmd = if lap == 0 && i == 0 { 'M' } else { 'L' };
            let _ = write!(d, "{cmd}{} {} ", num(p.0), num(p.1));
        }
    }
    if closed {
        let _ = write!(d, "L{} {}", num(pts[0].0), num(pts[0].1));
    }
    let offset = if closed {
        spec.start.rem_euclid(1.0) * len + len
    } else {
        spec.start * len
    };
    let _ = write!(defs, "<path id=\"{id}\" d=\"{}\"/>", d.trim_end());
    let anchor = match spec.align {
        nvp_core::PathAlign::Start => "",
        nvp_core::PathAlign::Centre => " text-anchor=\"middle\"",
        nvp_core::PathAlign::End => " text-anchor=\"end\"",
    };
    let extra = format!("{anchor}{attrs}");
    let mut s = text_open(data, t, data.letter_spacing + spec.spacing, &extra, title);
    let _ = write!(
        s,
        "<textPath href=\"#{id}\" startOffset=\"{}\">",
        num(offset)
    );
    pieces(data, 0..data.text.len(), &mut s)?;
    s.push_str("</textPath></text>\n");
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::super::tests::svg_vs_composite;
    use super::super::{SvgOptions, import_shapes_from_bytes, to_svg, to_svg_fonts};
    use super::*;
    use nvp_core::{AddTextLayer, Command, Document, FrameData, TextShadow, TiledImage, Transform};

    fn lib() -> nvp_text::FontLibrary {
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        lib
    }

    fn text_doc(lib: &nvp_text::FontLibrary, data: TextData, at: Transform) -> Document {
        let mut doc = Document::new(360, 160, 72.0);
        let r = nvp_text::render_in(lib, &data, Some(&FrameData::default())).unwrap();
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let pad = data.padding() as f32;
        AddTextLayer::new("Words", None, data, img)
            .at(Transform::translate(-pad, -pad).then(at))
            .apply(&mut doc)
            .unwrap();
        doc
    }

    fn words() -> TextData {
        TextData {
            text: "Hello world".into(),
            family: "DejaVu Sans".into(),
            size: 36.0,
            color: [200, 30, 30, 255],
            spans: vec![TextSpan {
                start: 6,
                end: 11,
                style: SpanStyle {
                    color: Some([30, 50, 200, 255]),
                    underline: Some(true),
                    ..SpanStyle::default()
                },
            }],
            ..TextData::default()
        }
    }

    /// Whether the system has the font resvg needs to draw the comparison (it reads the
    /// system fonts, not the test font).
    fn system_has_dejavu() -> bool {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><text x="2" y="30" font-family="DejaVu Sans" font-size="30">H</text></svg>"#;
        let path = std::env::temp_dir().join(format!("nvp-dejavu-{}.svg", std::process::id()));
        std::fs::write(&path, svg).unwrap();
        let ok =
            crate::svg::rasterize(&path, None).is_ok_and(|i| i.data.chunks(4).any(|p| p[3] > 0));
        std::fs::remove_file(&path).ok();
        ok
    }

    fn texts_of(found: &super::super::SvgShapes) -> Vec<&SvgText> {
        found
            .items
            .iter()
            .filter_map(|i| match i {
                SvgItem::Text(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn text_layers_are_written_as_text_that_resvg_draws_like_the_program() {
        let lib = lib();
        // (name, text, where, largest mean difference). Measured: plain or spaced letters
        // 0.005, centred lines 0.02, two turned lines 0.82 (the program shows the turned picture
        // resampled, resvg draws the outlines turned), an underline 0.87 (resvg places and sizes
        // it from the font's tables, the program's layout slightly differently).
        let cases = [
            (
                "plain",
                TextData {
                    spans: Vec::new(),
                    letter_spacing: 1.5,
                    ..words()
                },
                Transform::translate(30.0, 40.0),
                0.05,
            ),
            ("one line", words(), Transform::translate(30.0, 40.0), 1.2),
            (
                "turned and centred over two lines",
                TextData {
                    text: "Centred words\non two lines".into(),
                    align: TextAlign::Center,
                    size: 24.0,
                    letter_spacing: 1.5,
                    spans: Vec::new(),
                    ..words()
                },
                Transform::rotate_about(-8.0, (0.0, 0.0)).then(Transform::translate(60.0, 50.0)),
                1.0,
            ),
            (
                "wrapped",
                TextData {
                    text: "one two three four five six seven".into(),
                    box_width: Some(160.0),
                    size: 20.0,
                    spans: Vec::new(),
                    ..words()
                },
                Transform::translate(20.0, 10.0),
                0.05,
            ),
        ];
        let dejavu = system_has_dejavu();
        for (name, data, at, limit) in cases {
            let doc = text_doc(&lib, data.clone(), at);
            let (svg, notes) = to_svg_fonts(&doc, &SvgOptions::default(), Some(&lib));
            assert!(notes.is_empty(), "{name}: {notes:?}");
            assert!(
                svg.contains("<text") && !svg.contains("<image"),
                "{name}: {svg}"
            );
            let lines = data
                .text
                .lines()
                .count()
                .max(if data.box_width.is_some() { 2 } else { 1 });
            assert!(svg.matches("<tspan x=").count() >= lines, "{name}: {svg}");
            if data.spans.is_empty() {
                assert!(!svg.contains("text-decoration"), "{name}");
            } else {
                assert!(
                    svg.contains("text-decoration=\"underline\""),
                    "{name}: {svg}"
                );
                assert!(svg.contains(">world</tspan>"), "{name}: {svg}");
            }
            if dejavu {
                let (mean, max) = svg_vs_composite(&doc, &svg);
                eprintln!("{name}: mean {mean:.3}, max {max:.0}");
                assert!(mean < limit, "{name}: mean difference {mean}, max {max}");
            } else {
                eprintln!("DejaVu Sans is not installed: the resvg comparison is skipped");
            }
            // The text comes back as text.
            let back = import_shapes_from_bytes(svg.as_bytes()).unwrap();
            let texts = texts_of(&back);
            assert_eq!(texts.len(), 1, "{name}: {:?}", back.notes);
            let chunks = &texts[0].chunks;
            assert!(chunks.len() >= lines, "{name}");
            assert_eq!(chunks[0].families[0], vec!["DejaVu Sans".to_string()]);
            assert_eq!(texts[0].name, "Words");
        }
    }

    #[test]
    fn text_with_what_svg_text_cannot_hold_is_a_picture_with_a_note() {
        let lib = lib();
        let shadow = TextData {
            shadow: Some(TextShadow {
                color: [0, 0, 0, 128],
                dx: 3.0,
                dy: 3.0,
                blur: 2.0,
            }),
            ..words()
        };
        for (data, word) in [
            (shadow, "shadow"),
            (
                TextData {
                    align: TextAlign::Justify,
                    ..words()
                },
                "justified",
            ),
            (
                TextData {
                    text: "\u{5e9}\u{5dc}\u{5d5}\u{5dd} world".into(),
                    spans: Vec::new(),
                    ..words()
                },
                "right-to-left",
            ),
        ] {
            let doc = text_doc(&lib, data, Transform::translate(10.0, 10.0));
            let (svg, notes) = to_svg_fonts(&doc, &SvgOptions::default(), Some(&lib));
            assert!(svg.contains("<image") && !svg.contains("<text"), "{word}");
            assert!(
                notes.iter().any(|n| n.contains("written as a picture")),
                "{word}: {notes:?}"
            );
        }
        // Without fonts every text layer is a picture, and the note says why.
        let doc = text_doc(&lib, words(), Transform::IDENTITY);
        let (svg, notes) = to_svg(&doc);
        assert!(svg.contains("<image"));
        assert!(notes.iter().any(|n| n.contains("no fonts")), "{notes:?}");
    }

    #[test]
    fn svg_text_becomes_chunks_with_their_look_or_stays_outlines_with_the_reason() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200">
          <text id="t1" x="15" y="6" font-family="NoSuchFont, 'DejaVu Sans', sans-serif" font-size="2" fill="#c81e1e" text-anchor="middle" transform="scale(10)">Hi <tspan font-weight="bold" fill="#1e32c8" text-decoration="line-through">there</tspan></text>
          <text x="10" y="150" font-size="20"><tspan x="10" y="150">First</tspan><tspan x="10" y="175" font-style="italic">Second</tspan></text>
          <text x="10" y="190" rotate="15">Turned</text>
          <text x="10" y="190" stroke="#000">Outlined</text>
        </svg>"##;
        let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
        let texts = texts_of(&found);
        assert_eq!(texts.len(), 2, "{:?}", found.notes);
        let a = texts[0];
        assert_eq!(a.name, "t1");
        assert_eq!(a.chunks.len(), 1);
        let c = &a.chunks[0];
        assert_eq!(c.data.text, "Hi there");
        assert_eq!(c.anchor, SvgAnchor::Middle);
        assert_eq!(c.at, (15.0, 6.0));
        // Two units at ten times: the letters are set at 20 px and scaled back by the layer.
        assert!((c.scale - 10.0).abs() < 1e-3, "{}", c.scale);
        assert!((c.data.size - 20.0).abs() < 1e-3);
        assert_eq!(c.data.color, [200, 30, 30, 255]);
        assert_eq!(
            c.families[0],
            vec![
                "NoSuchFont".to_string(),
                "DejaVu Sans".into(),
                "sans-serif".into()
            ]
        );
        assert_eq!(c.data.spans.len(), 1);
        let sp = &c.data.spans[0];
        assert_eq!((sp.start, sp.end), (3, 8));
        assert_eq!(sp.style.bold, Some(true));
        assert_eq!(sp.style.strike, Some(true));
        assert_eq!(sp.style.color, Some([30, 50, 200, 255]));
        let b = texts[1];
        assert_eq!(b.chunks.len(), 2);
        assert_eq!(b.chunks[1].data.text, "Second");
        assert!(b.chunks[1].data.italic);
        assert_eq!(b.chunks[1].at, (10.0, 175.0));
        // Text without a font family asks for the generic serif face.
        assert_eq!(b.chunks[0].families[0], vec!["serif".to_string()]);
        for why in ["turned letters", "letters with an outline"] {
            assert!(
                found.notes.iter().any(|n| n.contains(why)),
                "{why}: {:?}",
                found.notes
            );
        }
    }

    /// Points of a circle arc (centre, radius, from and to in degrees, y down).
    fn arc(c: (f32, f32), r: f32, from: f32, to: f32, n: usize) -> Vec<(f32, f32)> {
        (0..=n)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                (c.0 + r * a.cos(), c.1 + r * a.sin())
            })
            .collect()
    }

    fn path_words(text: &str, spec: nvp_core::TextPathSpec, size: f32) -> TextData {
        TextData {
            text: text.into(),
            family: "DejaVu Sans".into(),
            size,
            color: [30, 60, 160, 255],
            path: Some(spec),
            ..TextData::default()
        }
    }

    #[test]
    fn text_on_a_path_is_written_as_text_path_and_comes_back_on_its_path() {
        use nvp_core::{PathAlign, TextPathSpec};
        let lib = lib();
        let open = TextPathSpec {
            points: arc((180.0, 230.0), 180.0, -150.0, -30.0, 120),
            start: 0.08,
            ..TextPathSpec::default()
        };
        let mut circle = arc((180.0, 80.0), 60.0, 0.0, 360.0, 180);
        circle.pop();
        let closed = TextPathSpec {
            points: circle,
            closed: true,
            start: 0.75,
            align: PathAlign::Centre,
            spacing: 1.0,
            ..TextPathSpec::default()
        };
        // Measured: open arc 0.55 and circle 0.26 mean levels (the program sets a letter along
        // the chord from the start of its advance, SVG turns it about the middle).
        let cases = [
            ("arc", path_words("Along the curve", open, 28.0), 0.9),
            ("circle", path_words("Round and round", closed, 16.0), 0.6),
        ];
        let dejavu = system_has_dejavu();
        for (name, data, limit) in cases {
            let doc = text_doc(&lib, data.clone(), Transform::IDENTITY);
            let (svg, notes) = to_svg_fonts(&doc, &SvgOptions::default(), Some(&lib));
            assert!(notes.is_empty(), "{name}: {notes:?}");
            assert!(
                svg.contains("<textPath href=\"#tp") && !svg.contains("<image"),
                "{name}: {svg}"
            );
            if dejavu {
                let (mean, max) = svg_vs_composite(&doc, &svg);
                eprintln!("{name}: mean {mean:.3}, max {max:.0}");
                assert!(mean < limit, "{name}: mean difference {mean}, max {max}");
            } else {
                eprintln!("DejaVu Sans is not installed: the resvg comparison is skipped");
            }
            let back = import_shapes_from_bytes(svg.as_bytes()).unwrap();
            let texts = texts_of(&back);
            assert_eq!(texts.len(), 1, "{name}: {:?}", back.notes);
            let c = &texts[0].chunks[0];
            assert_eq!(c.data.text, data.text, "{name}");
            let spec = c.data.path.as_ref().expect("on a path");
            let want = data.path.as_ref().unwrap();
            assert_eq!(spec.align, want.align, "{name}");
            assert!(!spec.closed, "SVG text never runs past the end");
            // The point the text starts at is the same place on the page.
            let pt = |s: &TextPathSpec, at: (f32, f32), k: f32| {
                let mut pts = s.points.clone();
                if s.closed {
                    pts.push(pts[0]);
                }
                let len: f32 = pts
                    .windows(2)
                    .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                    .sum();
                let mut want = s.start.rem_euclid(1.0) * len;
                let mut p = pts[0];
                for w in pts.windows(2) {
                    let l = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                    if want <= l {
                        let t = want / l.max(1e-6);
                        p = (
                            w[0].0 + (w[1].0 - w[0].0) * t,
                            w[0].1 + (w[1].1 - w[0].1) * t,
                        );
                        break;
                    }
                    want -= l;
                }
                ((p.0 / k) + at.0, (p.1 / k) + at.1)
            };
            let a = pt(spec, c.at, c.scale);
            // From the text's units to the page (the `<text transform>`).
            let m = texts[0].to_page;
            let a = (
                m[0] * a.0 + m[2] * a.1 + m[4],
                m[1] * a.0 + m[3] * a.1 + m[5],
            );
            let b = pt(want, (0.0, 0.0), 1.0);
            assert!(
                (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0,
                "{name}: {a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn text_on_paths_svg_cannot_hold_is_a_picture_and_odd_text_paths_stay_outlines() {
        use nvp_core::{PathSide, TextPathSpec};
        let lib = lib();
        let below = TextPathSpec {
            points: arc((180.0, 230.0), 180.0, -150.0, -30.0, 60),
            side: PathSide::Below,
            ..TextPathSpec::default()
        };
        let doc = text_doc(
            &lib,
            path_words("Hanging", below, 20.0),
            Transform::IDENTITY,
        );
        let (svg, notes) = to_svg_fonts(&doc, &SvgOptions::default(), Some(&lib));
        assert!(svg.contains("<image") && !svg.contains("<textPath"));
        assert!(
            notes.iter().any(|n| n.contains("below its path")),
            "{notes:?}"
        );
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200">
          <defs><path id="p" d="M20 100 Q150 0 280 100"/><path id="two" d="M10 10 L90 10 M10 50 L90 50"/></defs>
          <text font-size="20"><textPath href="#p" startOffset="10%">Simple text</textPath></text>
          <text font-size="20">Before <textPath href="#p">and along</textPath></text>
          <text font-size="20"><textPath href="#two">Two parts</textPath></text>
          <text font-size="20"><textPath href="#p" text-decoration="underline">Lined</textPath></text>
        </svg>"##;
        let found = import_shapes_from_bytes(svg.as_bytes()).unwrap();
        let texts = texts_of(&found);
        assert_eq!(texts.len(), 1, "{:?}", found.notes);
        let spec = texts[0].chunks[0].data.path.as_ref().unwrap();
        assert!((spec.start - 0.1).abs() < 0.01, "{}", spec.start);
        for why in ["mixed with other text", "several parts", "underlined"] {
            assert!(
                found.notes.iter().any(|n| n.contains(why)),
                "{why}: {:?}",
                found.notes
            );
        }
    }

    #[test]
    fn hostile_text_layers_never_break_the_writer() {
        let lib = lib();
        for text in [
            "a\u{0}b<&>\"'",
            "\u{202e}mixed \u{5d0} rtl",
            "soft\u{ad}hyphen and ligatures ffi fl",
            "",
            "   ",
            "e\u{301}\u{301}\u{301} combining",
        ] {
            let mut data = TextData {
                text: text.into(),
                ..words()
            };
            data.spans.clear();
            data.sanitize();
            let doc = text_doc(&lib, data, Transform::IDENTITY);
            let (svg, _) = to_svg_fonts(&doc, &SvgOptions::default(), Some(&lib));
            assert!(roxmltree::Document::parse(&svg).is_ok(), "{text:?}: {svg}");
        }
    }
}
