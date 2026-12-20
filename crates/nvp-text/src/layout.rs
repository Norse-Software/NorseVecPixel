//! Shaping and line breaking with `parley`: OpenType shaping, bidirectional text, fallback fonts
//! for characters the chosen font lacks, and wrapping.

use nvp_core::{TextAlign, TextData};
use parley::fontique::GenericFamily;
use parley::{
    Alignment, AlignmentOptions, FontData, FontFamily, FontFamilyName, FontFeatures, FontStyle,
    FontWeight, LineHeight, OverflowWrap, PositionedLayoutItem, StyleProperty,
};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::FontRef;
use skrifa::raw::types::F2Dot14;
use skrifa::{GlyphId, MetadataProvider};

use crate::fonts::FontLibrary;

/// The face one run of glyphs was shaped with.
pub(crate) struct RunFont {
    pub(crate) data: FontData,
    pub(crate) size: f32,
    pub(crate) coords: Vec<F2Dot14>,
}

/// One glyph, positioned relative to the top-left of the text box. `y` is the baseline.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed {
    pub font: usize,
    pub color: [u8; 4],
    pub id: u32,
    pub x: f32,
    pub y: f32,
    /// The characters this glyph stands for (a range of `Layout::chars`); `None` for a glyph
    /// that is the continuation of a cluster.
    pub text: Option<(u32, u32)>,
    /// How far the pen advances after this glyph.
    pub adv: f32,
    /// Direction of the glyph's baseline as (cos, sin) in box coordinates (y pointing down);
    /// (1, 0) except for text on a path.
    pub rot: [f32; 2],
}

/// A thin filled rectangle (underline, strike-through) in box coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rule {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color: [u8; 4],
}

pub(crate) struct Layout {
    pub glyphs: Vec<Placed>,
    pub rules: Vec<Rule>,
    /// Shading and paragraph rules, drawn behind the letters.
    pub backs: Vec<Rule>,
    pub fonts: Vec<RunFont>,
    /// The characters the glyphs stand for, see `Placed::text`.
    pub chars: String,
    /// Size of the laid out text in pixels.
    pub width: f32,
    pub height: f32,
    /// Some text does not fit into the frame.
    pub overflow: bool,
}

impl Layout {
    /// Sends the outline of `glyph` to `pen`, in pixels, y pointing up, origin at the glyph's
    /// pen position. A glyph without an outline (a space) draws nothing.
    pub fn outline(&self, glyph: &Placed, pen: &mut impl OutlinePen) {
        let Some(font) = self.fonts.get(glyph.font) else {
            return;
        };
        let Ok(file) = FontRef::from_index(font.data.data.data(), font.data.index) else {
            return;
        };
        let Some(outline) = file.outline_glyphs().get(GlyphId::new(glyph.id)) else {
            return;
        };
        let location = LocationRef::new(&font.coords);
        let settings = DrawSettings::unhinted(Size::new(font.size), location);
        if glyph.rot == [1.0, 0.0] {
            let _ = outline.draw(settings, pen);
        } else {
            let mut turned = crate::textpath::Turned {
                pen,
                c: glyph.rot[0],
                s: glyph.rot[1],
            };
            let _ = outline.draw(settings, &mut turned);
        }
    }
}

/// Feature settings in the CSS form parley reads: `"liga" 1, "smcp" 1`.
fn features_css(list: &[nvp_core::Feature]) -> String {
    list.iter()
        .map(|f| format!("\"{}\" {}", f.tag_str(), f.value))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The OpenType features the font used for byte `index` of the text offers (substitution and
/// positioning tags), or `None` when the text cannot be laid out.
pub(crate) fn supported_features(
    lib: &FontLibrary,
    data: &TextData,
    index: usize,
) -> Option<Vec<[u8; 4]>> {
    use skrifa::raw::TableProvider;
    let laid = lay_out(lib, data, &[])?;
    // The paragraph the index is in, and the index inside it.
    let p = laid
        .paras
        .iter()
        .find(|p| index <= p.range.end)
        .or(laid.paras.last())?;
    let index = p.fwd(index.saturating_sub(p.range.start));
    let mut found = None;
    'outer: for line in p.lay.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let r = run.run().text_range();
            if found.is_none() || (r.start <= index && index < r.end) {
                found = Some(run.run().font().clone());
                if r.start <= index && index < r.end {
                    break 'outer;
                }
            }
        }
    }
    let font = found?;
    let file = FontRef::from_index(font.data.data(), font.index).ok()?;
    let mut tags: Vec<[u8; 4]> = Vec::new();
    if let Ok(gsub) = file.gsub()
        && let Ok(list) = gsub.feature_list()
    {
        tags.extend(
            list.feature_records()
                .iter()
                .map(|r| r.feature_tag().to_be_bytes()),
        );
    }
    if let Ok(gpos) = file.gpos()
        && let Ok(list) = gpos.feature_list()
    {
        tags.extend(
            list.feature_records()
                .iter()
                .map(|r| r.feature_tag().to_be_bytes()),
        );
    }
    tags.sort();
    tags.dedup();
    Some(tags)
}

fn generic(name: &str) -> Option<GenericFamily> {
    match name.trim().to_lowercase().as_str() {
        "serif" => Some(GenericFamily::Serif),
        "monospace" => Some(GenericFamily::Monospace),
        "cursive" => Some(GenericFamily::Cursive),
        "fantasy" => Some(GenericFamily::Fantasy),
        "sans-serif" | "" => Some(GenericFamily::SansSerif),
        _ => None,
    }
}

/// One piece of the text, shaped, wrapped and aligned, and where it sits in the text box. A
/// paragraph is one piece, or two with a drop cap (the big letters and the rest).
pub(crate) struct Para {
    pub lay: parley::Layout<[u8; 4]>,
    /// Its bytes in the whole text, without the line break that ends it.
    pub range: std::ops::Range<usize>,
    /// Top-left of the piece in the box (the left indent is in `x`).
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// The piece goes on where the one before it stopped (no line break between them).
    pub joined: bool,
    /// Which frame of the chain the piece is in (its coordinates are inside that frame).
    pub frame: usize,
    /// The piece goes on in the next column where the one before it stopped (a paragraph that
    /// was cut at a column break): like `joined`, but a line of its own.
    pub cont: bool,
    /// The bullet or number in front of the first line (a list item).
    pub marker: Option<Marker>,
    /// How far each line was moved right when it was broken (beside a drop cap); parley's cursor
    /// geometry does not include that, so the editing code adds it. Empty: no line moved.
    pub line_dx: Vec<f32>,
    /// Soft hyphens in the shaped copy of the piece: byte positions in the stored text of the
    /// piece (ascending). Indices into `lay` are shifted by two bytes for each; `fwd`/`back`
    /// translate.
    pub shy: Vec<usize>,
    /// How far the last line was moved right (the last line of a justified paragraph set
    /// centred or right); like `line_dx`, it is not in parley's geometry.
    pub last_dx: f32,
    /// How far each line was moved left to let punctuation at its start hang into the margin
    /// (optical margin alignment); empty when no line moved.
    pub hang: Vec<f32>,
    /// Own justification of the piece (word spacing limits, justified last line, hanging
    /// punctuation on the right); nothing in the default case.
    pub just: Just,
}

/// What a piece set with its own justification needs to remember.
#[derive(Default)]
pub(crate) struct Just {
    /// How much of the width of the last character of each line hangs into the right margin
    /// (computed for justified and right-aligned pieces; empty when none does).
    pub rhang: Vec<f32>,
    /// Extra width added to every counted space of each line (see `space_ends`); empty when no
    /// line got any.
    pub gaps: Vec<f32>,
    /// Set when the piece is justified by `justify_lines` instead of by parley.
    pub own: Option<OwnSpec>,
}

/// The word spacing rules of a piece that is justified by `justify_lines`. The piece is shaped
/// with the smallest word spacing, so every line fits at that spacing; the lines are then
/// widened to the box with extra gaps.
#[derive(Clone, Copy)]
pub(crate) struct OwnSpec {
    /// Added to the gaps of a line that is not stretched (the last line): the difference
    /// between the wanted and the smallest word spacing.
    pub rest: f32,
    /// The most a gap may grow beyond the smallest spacing.
    pub max_extra: f32,
    /// The last line is stretched too.
    pub stretch_last: bool,
    /// The last line of the piece ends the paragraph (a piece cut off at a column break does
    /// not).
    pub ends_paragraph: bool,
    pub last_line: nvp_core::LastLine,
}

impl Para {
    /// Index into `lay` of the piece-local stored index `i`.
    pub(crate) fn fwd(&self, i: usize) -> usize {
        shy_fwd(&self.shy, i)
    }

    /// Piece-local stored index of the index `j` into `lay`.
    pub(crate) fn back(&self, j: usize) -> usize {
        shy_back(&self.shy, j)
    }
}

/// The marker of a list item, laid out on its own (it is not part of the text).
pub(crate) struct Marker {
    pub lay: parley::Layout<[u8; 4]>,
    /// How far left of the paragraph's text the marker starts (negative).
    pub dx: f32,
    /// Baseline of its (only) line.
    pub baseline: f32,
    /// The text of the marker.
    pub text: String,
}

/// All the paragraphs of a text, stacked.
pub(crate) struct Laid {
    pub paras: Vec<Para>,
    /// The whole text (tabs changed to spaces), which the pieces' ranges point into.
    pub text: String,
    /// Size of each frame of the chain (one entry when there is no chain).
    pub sizes: Vec<(f32, f32)>,
    /// In a fixed frame: lines that end below this height are not shown (one entry per frame).
    pub clips: Vec<Option<f32>>,
    /// Some text does not fit into the (fixed) frame and is not shown.
    pub overflow: bool,
    /// Shading and paragraph rules with the frame they are in.
    pub backs: Vec<(usize, Rule)>,
}

fn family_list(name: &str) -> [FontFamilyName<'_>; 2] {
    let chosen = match generic(name) {
        Some(g) => FontFamilyName::Generic(g),
        None => FontFamilyName::named(name),
    };
    [chosen, FontFamilyName::Generic(GenericFamily::SansSerif)]
}

/// How one piece is shaped.
struct Shape<'a> {
    data: &'a TextData,
    /// The whole text with every tab changed to a space (same length).
    text: &'a str,
    range: std::ops::Range<usize>,
    line_spacing: f32,
    /// A first-line indent (or, hanging, an indent of the other lines).
    indent: Option<(f32, bool)>,
    /// Tabs as (index in the piece, width of the gap).
    tabs: &'a [(usize, f32)],
    /// Draw at this size instead (drop cap letters): the sizes of spans are ignored.
    size: Option<f32>,
    /// Soft hyphens to put into the shaped copy of the piece, as byte positions in the piece
    /// (ascending). They only exist in the layout, never in the stored text.
    shy: &'a [usize],
    /// Extra space at every space between words, and after every letter, in pixels.
    word_gap: f32,
    letter_gap: f32,
    /// Every line is exactly this tall (the baseline grid), instead of `line_spacing` times
    /// the font's own height.
    line_abs: Option<f32>,
}

/// The soft hyphen, U+00AD, which is two bytes long in UTF-8.
const SHY: &str = "\u{ad}";
const SHY_LEN: usize = 2;

/// `s` with a soft hyphen put in front of each byte position in `at` (ascending).
fn with_shy(s: &str, at: &[usize]) -> String {
    let mut out = String::with_capacity(s.len() + at.len() * SHY_LEN);
    let mut last = 0;
    for &q in at {
        if q < last || q > s.len() || !s.is_char_boundary(q) {
            continue;
        }
        out.push_str(&s[last..q]);
        out.push_str(SHY);
        last = q;
    }
    out.push_str(&s[last..]);
    out
}

/// Layout byte position of the stored position `i` (after a soft hyphen put there).
pub(crate) fn shy_fwd(shy: &[usize], i: usize) -> usize {
    i + SHY_LEN * shy.iter().filter(|&&q| q <= i).count()
}

/// Stored byte position of the layout position `j`.
pub(crate) fn shy_back(shy: &[usize], j: usize) -> usize {
    let mut n = 0;
    for (k, &q) in shy.iter().enumerate() {
        if q + SHY_LEN * k < j {
            n += 1;
        }
    }
    j - SHY_LEN * n
}

/// Layout position of the stored position `i` for the start or end of a span (before a soft
/// hyphen put there, so the hyphen takes the look of the text that follows).
fn shy_fwd_start(shy: &[usize], i: usize) -> usize {
    i + SHY_LEN * shy.iter().filter(|&&q| q < i).count()
}

/// Whether the layout range `a..b` is exactly one soft hyphen.
fn is_shy_range(shy: &[usize], r: &std::ops::Range<usize>) -> bool {
    r.end == r.start + SHY_LEN
        && shy
            .iter()
            .enumerate()
            .any(|(k, &q)| q + SHY_LEN * k == r.start)
}

/// Shapes a piece with the layer's look and the spans over it. Not yet broken into lines.
fn shape(engine: &mut crate::fonts::Engine, p: &Shape) -> parley::Layout<[u8; 4]> {
    let (data, range) = (p.data, p.range.clone());
    let owned;
    let slice: &str = if p.shy.is_empty() {
        &p.text[range.clone()]
    } else {
        owned = with_shy(&p.text[range.clone()], p.shy);
        &owned
    };
    let mut builder = engine
        .lcx
        .ranged_builder(&mut engine.fcx, slice, 1.0, false);
    builder.push_default(StyleProperty::FontSize(p.size.unwrap_or(data.size)));
    // The chosen family first, then the generic sans-serif, so an unknown name still draws.
    let list = family_list(&data.family);
    builder.push_default(StyleProperty::FontFamily(FontFamily::from(&list[..])));
    // A word wider than the box is broken inside rather than overflowing.
    builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
    if data.bold {
        builder.push_default(StyleProperty::FontWeight(FontWeight::BOLD));
    }
    if data.italic {
        builder.push_default(StyleProperty::FontStyle(FontStyle::Italic));
    }
    builder.push_default(StyleProperty::LetterSpacing(
        data.letter_spacing + p.letter_gap,
    ));
    if p.word_gap != 0.0 {
        builder.push_default(StyleProperty::WordSpacing(p.word_gap));
    }
    builder.push_default(StyleProperty::Brush(data.color));
    if !data.features.is_empty() {
        builder.push_default(StyleProperty::FontFeatures(FontFeatures::from(
            features_css(&data.features).as_str(),
        )));
    }
    builder.push_default(StyleProperty::LineHeight(match p.line_abs {
        Some(h) => LineHeight::Absolute(h),
        None => LineHeight::MetricsRelative(p.line_spacing),
    }));
    for &(at, width) in p.tabs {
        builder.push_inline_box(parley::InlineBox {
            id: at as u64,
            kind: parley::InlineBoxKind::InFlow,
            index: at,
            width,
            height: 0.0,
        });
    }
    // Parts of the text with a look of their own, cut to this piece.
    for sp in &data.spans {
        let (start, end) = (sp.start.max(range.start), sp.end.min(range.end));
        if end <= start || !p.text.is_char_boundary(start) || !p.text.is_char_boundary(end) {
            continue;
        }
        let r = shy_fwd_start(p.shy, start - range.start)..shy_fwd_start(p.shy, end - range.start);
        if let Some(b) = sp.style.bold {
            let w = if b {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            };
            builder.push(StyleProperty::FontWeight(w), r.clone());
        }
        if let Some(i) = sp.style.italic {
            let st = if i {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            };
            builder.push(StyleProperty::FontStyle(st), r.clone());
        }
        if let Some(c) = sp.style.color {
            builder.push(StyleProperty::Brush(c), r.clone());
        }
        if let (Some(size), None) = (sp.style.size, p.size) {
            builder.push(StyleProperty::FontSize(size), r.clone());
        }
        if let Some(u) = sp.style.underline {
            builder.push(StyleProperty::Underline(u), r.clone());
        }
        if let Some(st) = sp.style.strike {
            builder.push(StyleProperty::Strikethrough(st), r.clone());
        }
        if let Some(own) = &sp.style.features {
            let all = nvp_core::merge_features(&data.features, own);
            builder.push(
                StyleProperty::FontFeatures(FontFeatures::from(features_css(&all).as_str())),
                r.clone(),
            );
        }
        if let Some(name) = &sp.style.family {
            let list = family_list(name);
            builder.push(StyleProperty::FontFamily(FontFamily::from(&list[..])), r);
        }
    }
    let mut lay = builder.build(slice);
    if let Some((amount, hanging)) = p.indent {
        lay.set_text_indent(
            amount,
            parley::IndentOptions {
                each_line: false,
                hanging,
            },
        );
    }
    lay
}

/// Breaks `lay` into lines at `width` (`None`: only at line breaks). With a drop cap the first
/// `cap_lines` lines start `cap_dx` further right and are that much narrower.
fn break_lines(lay: &mut parley::Layout<[u8; 4]>, width: Option<f32>, cap: Option<(usize, f32)>) {
    let Some((lines, dx)) = cap else {
        lay.break_all_lines(width);
        return;
    };
    let w = width.unwrap_or(1.0e9);
    let mut b = lay.break_lines();
    b.state_mut().set_layout_max_advance(w);
    let mut n = 0;
    loop {
        let (x, avail) = if n < lines {
            (dx, (w - dx).max(1.0))
        } else {
            (0.0, w)
        };
        b.state_mut().set_line_x(x);
        b.state_mut().set_line_max_advance(avail);
        if b.break_next().is_none() {
            break;
        }
        n += 1;
    }
    b.finish();
}

/// How much of its width a character at the start of a line hangs into the margin (opening
/// quotes and brackets entirely, hyphens and dashes by half), 0 for other characters.
fn hang_fraction(c: char) -> f32 {
    match c {
        '"' | '\'' | '\u{2018}' | '\u{201C}' | '\u{201A}' | '\u{201E}' | '\u{AB}' | '\u{BB}'
        | '(' | '[' | '{' => 1.0,
        '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' => 0.5,
        _ => 0.0,
    }
}

/// For each line of `lay` how far to move it left so that a hanging character at its start sits
/// in the margin; empty when no line has one. `text` is the stored text of the piece.
fn hang_shifts(lay: &parley::Layout<[u8; 4]>, text: &str, shy: &[usize]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut any = false;
    for line in lay.lines() {
        let mut shift = 0.0;
        'find: for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            if run.run().is_rtl() {
                break;
            }
            if let Some(c) = run.run().visual_clusters().next() {
                let r = c.text_range();
                let ch = text
                    .get(shy_back(shy, r.start)..)
                    .and_then(|t| t.chars().next());
                shift = -ch.map_or(0.0, hang_fraction) * c.advance();
                break 'find;
            }
        }
        any |= shift != 0.0;
        out.push(shift);
    }
    if any { out } else { Vec::new() }
}

/// How far the last line of a paragraph moves right when it is set centred or right in a box
/// `width` wide (a justified paragraph leaves its last line at the start otherwise).
fn last_line_shift(lay: &parley::Layout<[u8; 4]>, width: f32, how: nvp_core::LastLine) -> f32 {
    let Some(line) = lay.lines().last() else {
        return 0.0;
    };
    let m = line.metrics();
    let free = (width - (m.offset + m.advance - m.trailing_whitespace)).max(0.0);
    match how {
        nvp_core::LastLine::Left | nvp_core::LastLine::Justify => 0.0,
        nvp_core::LastLine::Centre => free / 2.0,
        nvp_core::LastLine::Right => free,
    }
}

/// How much of its width a character at the end of a line hangs into the right margin.
fn hang_fraction_end(c: char) -> f32 {
    match c {
        '.' | ',' | '"' | '\'' | '\u{2019}' | '\u{201D}' | '\u{201A}' | '\u{201E}' => 1.0,
        '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' | ';' | ':' | '!' | '?' | ')' | ']' | '}'
        | '\u{AB}' | '\u{BB}' => 0.5,
        _ => 0.0,
    }
}

/// For each line of `lay` how much of the width of its last character hangs out of the right
/// edge (periods, commas, closing quotes fully, dashes and the like by half); empty when no line
/// has one. A line that ends at a soft hyphen (the hyphen is drawn after the layout) has none.
fn trail_hangs(lay: &parley::Layout<[u8; 4]>, text: &str, shy: &[usize]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut any = false;
    for line in lay.lines() {
        let mut last: Option<(Option<char>, f32, bool, bool)> = None;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let rtl = run.run().is_rtl();
            for c in run.run().visual_clusters() {
                if c.is_space_or_nbsp() {
                    continue;
                }
                let r = c.text_range();
                let ch = text
                    .get(shy_back(shy, r.start)..shy_back(shy, r.end))
                    .and_then(|t| t.chars().next_back());
                last = Some((ch, c.advance(), rtl, is_shy_range(shy, &r)));
            }
        }
        let h = match last {
            Some((Some(ch), adv, false, false)) => hang_fraction_end(ch) * adv,
            _ => 0.0,
        };
        any |= h != 0.0;
        out.push(h);
    }
    if any { out } else { Vec::new() }
}

/// Where each space of `line` that can take extra width ends, in layout coordinates, left to
/// right (the spaces that hang at the end of the line do not count).
pub(crate) fn space_ends(line: &parley::Line<'_, [u8; 4]>) -> Vec<f32> {
    let m = line.metrics();
    let limit = m.offset + m.advance - m.trailing_whitespace + 0.01;
    let mut out = Vec::new();
    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(run) = item else {
            continue;
        };
        let mut x = run.offset();
        for c in run.run().visual_clusters() {
            x += c.advance();
            if c.is_space_or_nbsp() && x <= limit {
                out.push(x);
            }
        }
    }
    out
}

/// How far the text at layout position `x` of a line is moved right by `gap` per space before
/// it.
pub(crate) fn stretch_before(ends: &[f32], gap: f32, x: f32) -> f32 {
    gap * ends.iter().filter(|e| **e <= x + 0.01).count() as f32
}

/// The alignment parley is asked for: pieces justified by hand are only started at the left (an
/// RTL piece stays with parley).
fn aligned(
    s: &ParaSpec,
    range: &std::ops::Range<usize>,
    lay: &parley::Layout<[u8; 4]>,
    alignment: Alignment,
) -> Alignment {
    if s.own_spec(range, true).is_some() && !lay.is_rtl() {
        Alignment::Start
    } else {
        alignment
    }
}

/// The room above and below a paragraph that its rules take (the line, and the gap to the text).
fn rule_room(t: &nvp_core::ParaExtra) -> (f32, f32) {
    let room = |r: &Option<nvp_core::ParaRule>| {
        r.filter(|r| r.width > 0.0)
            .map_or(0.0, |r| r.width + r.offset.max(0.0))
    };
    (room(&t.rule_above), room(&t.rule_below))
}

/// Shading and paragraph rules as rectangles in the coordinates of each piece's frame, after the
/// pieces got their final places.
fn decorations(
    paras: &[Para],
    piece_para: &[usize],
    specs: &[ParaSpec],
    clips: &[Option<f32>],
) -> Vec<(usize, Rule)> {
    let mut out = Vec::new();
    for (idx, p) in paras.iter().enumerate() {
        let typo = specs[piece_para[idx]].fmt.typo;
        let shading = typo.shading.filter(|c| c[3] > 0);
        let above = typo.rule_above.filter(|r| r.width > 0.0);
        let below = typo.rule_below.filter(|r| r.width > 0.0);
        if shading.is_none() && above.is_none() && below.is_none() {
            continue;
        }
        // The big letters of a drop cap are part of the text beside them.
        if paras.get(idx + 1).is_some_and(|n| n.joined) {
            continue;
        }
        let same = |k: usize| piece_para.get(k) == Some(&piece_para[idx]);
        let first = idx == 0 || !same(idx - 1) || p.joined;
        let last = !same(idx + 1);
        let (above_h, below_h) = rule_room(&typo);
        let clip = clips.get(p.frame).copied().flatten();
        let (x0, x1) = (p.x, p.x + p.width);
        let mut y0 = (p.y - if first { above_h } else { 0.0 }).max(0.0);
        let mut y1 = p.y + p.height + if last { below_h } else { 0.0 };
        if let Some(c) = clip {
            y1 = y1.min(c);
            y0 = y0.min(c);
        }
        let mut push = |x0: f32, y0: f32, x1: f32, y1: f32, color: [u8; 4]| {
            if x1 > x0 && y1 > y0 {
                out.push((
                    p.frame,
                    Rule {
                        x0,
                        y0,
                        x1,
                        y1,
                        color,
                    },
                ));
            }
        };
        if let Some(c) = shading {
            push(x0, y0, x1, y1, c);
        }
        if let (Some(r), true) = (above, first) {
            let top = (p.y - above_h).max(0.0);
            push(
                x0 + r.indent_left,
                top,
                x1 - r.indent_right,
                (top + r.width).min(clip.unwrap_or(f32::MAX)),
                r.color,
            );
        }
        if let (Some(r), true) = (below, last) {
            let top = p.y + p.height + r.offset.max(0.0);
            push(
                x0 + r.indent_left,
                top,
                x1 - r.indent_right,
                (top + r.width).min(clip.unwrap_or(f32::MAX)),
                r.color,
            );
        }
    }
    out
}

/// How far a piece whose top is at `top` must move down so that the baseline of its first line
/// is on the baseline grid.
fn grid_shift(lay: &parley::Layout<[u8; 4]>, top: f32, g: &nvp_core::BaselineGrid) -> f32 {
    let b = lay.get(0).map_or(0.0, |l| l.metrics().baseline);
    g.snap_down(top + b) - (top + b)
}

fn geometry_x(
    lay: &parley::Layout<[u8; 4]>,
    index: usize,
    affinity: parley::layout::Affinity,
) -> (f32, f32) {
    let b = parley::editing::Cursor::from_byte_index(lay, index, affinity).geometry(lay, 0.0);
    (b.x0 as f32, b.y0 as f32)
}

/// The width each tab's gap needs so that the text after it meets its tab stop. `widths` are the
/// widths the layout `lay` was shaped with. `x0` is where the piece starts in the text box (stops
/// are measured from the box's left edge).
fn tab_gaps(
    lay: &parley::Layout<[u8; 4]>,
    slice: &str,
    tabs: &[usize],
    widths: &[f32],
    stops: &[nvp_core::TabStop],
    x0: f32,
    interval: f32,
) -> Vec<f32> {
    use parley::layout::Affinity::{Downstream, Upstream};
    let len = slice.len();
    let mut out = Vec::with_capacity(tabs.len());
    for (k, &i) in tabs.iter().enumerate() {
        let (before, y_before) = geometry_x(lay, i, Upstream);
        let (after, y_after) = if i + 1 >= len {
            geometry_x(lay, len, Upstream)
        } else {
            geometry_x(lay, i + 1, Downstream)
        };
        if (y_before - y_after).abs() > 0.5 {
            // The tab ended up at the end of a line: nothing to line up.
            out.push(0.0);
            continue;
        }
        let free = after - widths[k];
        // The text after the tab, up to the next tab: its width and, for decimal stops, where the
        // point is.
        let end = tabs.get(k + 1).copied().unwrap_or(len);
        let (seg_end, y_end) = geometry_x(lay, end.min(len), Upstream);
        let seg_w = if (y_end - y_after).abs() < 0.5 {
            (seg_end - after).max(0.0)
        } else {
            0.0
        };
        let point = slice[(i + 1).min(len)..end.min(len)]
            .find(['.', ','])
            .map(|d| i + 1 + d);
        let mut candidates: Vec<nvp_core::TabStop> = stops
            .iter()
            .filter(|s| s.pos - x0 > before + 0.5)
            .copied()
            .collect();
        if candidates.is_empty() {
            // Beyond the last stop: the default grid.
            let mut pos = ((before + x0) / interval).floor() * interval + interval;
            for _ in 0..4 {
                if pos - x0 > before + 0.5 {
                    candidates.push(nvp_core::TabStop {
                        pos,
                        kind: nvp_core::TabKind::Left,
                    });
                }
                pos += interval;
            }
        }
        let mut gap = 0.0;
        for s in &candidates {
            let at = s.pos - x0;
            let target = match s.kind {
                nvp_core::TabKind::Left => at,
                nvp_core::TabKind::Right => at - seg_w,
                nvp_core::TabKind::Centre => at - seg_w / 2.0,
                nvp_core::TabKind::Decimal => match point {
                    Some(d) => at - (geometry_x(lay, d, Downstream).0 - after),
                    None => at - seg_w,
                },
            };
            if target >= free {
                gap = target - free;
                break;
            }
        }
        out.push(gap);
    }
    out
}

/// Boxes that lines must keep out of, in the coordinates of the piece being laid out.
struct Wrap<'a> {
    rects: &'a [nvp_core::Rect],
    /// About how tall a line is (to see which boxes a line would run into).
    line_h: f32,
    /// A line is not started in a gap narrower than this.
    min_w: f32,
}

/// The widest stretch of `0..width` at heights `y..y + h` that no box covers: (x, width).
fn widest_gap(width: f32, y: f32, h: f32, rects: &[nvp_core::Rect]) -> (f32, f32) {
    let mut gaps = vec![(0.0f32, width)];
    for r in rects.iter().filter(|r| r.y0 < y + h && r.y1 > y) {
        let mut next = Vec::with_capacity(gaps.len() + 1);
        for (a, b) in gaps {
            if r.x1 <= a || r.x0 >= b {
                next.push((a, b));
                continue;
            }
            if r.x0 > a {
                next.push((a, r.x0));
            }
            if r.x1 < b {
                next.push((r.x1, b));
            }
        }
        gaps = next;
    }
    gaps.into_iter()
        .map(|(a, b)| (a, b - a))
        .fold((0.0, 0.0), |best, g| if g.1 > best.1 { g } else { best })
}

/// Breaks `lay` into lines at `width`, each in the widest gap between the boxes at its height; a
/// line that finds no gap wide enough starts below the box that is in the way. Returns how far
/// each line starts from the left.
fn break_wrapped(lay: &mut parley::Layout<[u8; 4]>, width: f32, wrap: &Wrap) -> Vec<f32> {
    let min_w = wrap.min_w.min(width * 0.5).max(1.0);
    let mut dxs = Vec::new();
    let mut b = lay.break_lines();
    b.state_mut().set_layout_max_advance(width);
    // A box can only be skipped so many times; after that the text goes where it is.
    let mut budget = 200usize + 4 * wrap.rects.len();
    loop {
        let y = b.committed_y() as f32;
        let (x, avail) = widest_gap(width, y, wrap.line_h, wrap.rects);
        if avail < min_w && budget > 0 {
            budget -= 1;
            // Below the nearest box edge under this line.
            let below = wrap
                .rects
                .iter()
                .filter(|r| r.y0 < y + wrap.line_h && r.y1 > y)
                .map(|r| r.y1)
                .fold(f32::MAX, f32::min);
            if below < f32::MAX && below > y {
                b.state_mut().set_line_y(f64::from(below));
                continue;
            }
        }
        let (x, avail) = if avail < min_w {
            (0.0, width)
        } else {
            (x, avail)
        };
        b.state_mut().set_line_x(x);
        b.state_mut().set_line_max_advance(avail.min(width));
        if b.break_next().is_none() {
            break;
        }
        dxs.push(x);
    }
    b.finish();
    dxs
}

/// Everything needed to lay out one paragraph.
struct ParaSpec<'a> {
    data: &'a TextData,
    text: &'a str,
    range: std::ops::Range<usize>,
    fmt: nvp_core::ParaFormat,
    left: f32,
    right: f32,
    /// The baseline grid of the frame, when the paragraph snaps to it.
    grid: Option<nvp_core::BaselineGrid>,
    /// The line height that fits the grid (a multiple of its step).
    line_abs: Option<f32>,
    /// No obstacle shortens any line, so the lines of a piece all have the same room.
    plain: bool,
}

impl ParaSpec<'_> {
    fn alignment(&self) -> Alignment {
        match self.fmt.align.unwrap_or(self.data.align) {
            TextAlign::Left => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::Right => Alignment::End,
            TextAlign::Justify => Alignment::Justify,
        }
    }

    /// The word spacing the paragraph wants: the font's space plus this (pixels).
    fn wanted_word_gap(&self) -> f32 {
        self.fmt.typo.word_spacing.unwrap_or(0.0)
    }

    /// Set when the piece `range` is justified by `justify_lines` (smallest and largest word
    /// spacing, a justified last line, punctuation hanging on the right) instead of by parley,
    /// which spreads the spare room evenly over the spaces and leaves the last line alone.
    /// Not for text with tabs, obstacles or a drop cap, and `width` must be known.
    fn own_spec(&self, range: &std::ops::Range<usize>, width: bool) -> Option<OwnSpec> {
        let t = &self.fmt.typo;
        if !self.plain
            || !width
            || self.fmt.drop_cap.is_some()
            || self.alignment() != Alignment::Justify
        {
            return None;
        }
        let wanted = t.word_spacing_min.is_some()
            || t.word_spacing_max.is_some()
            || t.last_line == Some(nvp_core::LastLine::Justify)
            || t.optical_right == Some(true);
        if !wanted || self.data.text.get(range.clone())?.contains('\t') {
            return None;
        }
        let want = self.wanted_word_gap();
        let min = t.word_spacing_min.unwrap_or(want).min(want);
        // A largest value under the wanted gap counts as the wanted gap: no stretching, so
        // lines stay short and have nothing to hang (not a lost optical margin).
        let max = t.word_spacing_max.unwrap_or(f32::MAX).max(want);
        Some(OwnSpec {
            rest: want - min,
            max_extra: (max - min).max(0.0),
            stretch_last: t.last_line == Some(nvp_core::LastLine::Justify),
            ends_paragraph: true,
            last_line: t.last_line.unwrap_or(nvp_core::LastLine::Left),
        })
    }

    /// The word gap to shape the piece with: the smallest one when it is justified by hand.
    fn shaping_word_gap(&self, range: &std::ops::Range<usize>, width: bool) -> f32 {
        let want = self.wanted_word_gap();
        match self.own_spec(range, width) {
            Some(o) => want - o.rest,
            None => want,
        }
    }

    fn start_x(&self) -> f32 {
        let first = self.fmt.first_indent.unwrap_or(0.0);
        if first < 0.0 {
            (self.left + first).max(0.0)
        } else {
            self.left
        }
    }

    /// The first-line indent as parley wants it: an indent of the first line, or (hanging) of all
    /// the other lines.
    fn indent(&self) -> Option<(f32, bool)> {
        let first = self.fmt.first_indent.unwrap_or(0.0);
        if first > 0.0 {
            Some((first, false))
        } else if first < 0.0 {
            let hang = self.left - self.start_x();
            (hang > 0.0).then_some((hang, true))
        } else {
            None
        }
    }

    fn line_spacing(&self) -> f32 {
        self.fmt.line_spacing.unwrap_or(self.data.line_spacing)
    }

    /// Where the tabs of this paragraph are (indices in the paragraph).
    fn tab_indices(&self) -> Vec<usize> {
        self.data.text[self.range.clone()]
            .char_indices()
            .filter(|(_, c)| *c == '\t')
            .map(|(i, _)| i)
            .collect()
    }

    /// Where this paragraph may be hyphenated in `range` (positions in the range).
    fn hyphen_points(&self, range: &std::ops::Range<usize>) -> Vec<usize> {
        if !self.fmt.typo.hyphenate.unwrap_or(false) {
            return Vec::new();
        }
        let slice = &self.text[range.clone()];
        let lang = self.fmt.typo.lang.unwrap_or(self.data.lang);
        let skip_last = self.data.hyphen.skip_last_word && range.end == self.range.end;
        let mut pts = crate::hyphen::text_breaks(slice, lang, &self.data.hyphen, skip_last);
        // A piece that goes on in the middle of a word (a line cut at a hyphen) does not
        // hyphenate that rest of the word again.
        if range.start > self.range.start
            && self.text[..range.start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphabetic)
        {
            let word_end = slice
                .char_indices()
                .find(|(_, c)| !c.is_alphabetic())
                .map_or(slice.len(), |(i, _)| i);
            pts.retain(|&p| p > word_end);
        }
        pts
    }

    /// Hyphenation with a zone: a word is only broken where the line would otherwise end more
    /// than `zone` pixels short. Lays out with all points, drops the points of the words whose
    /// line could have ended well at the word before, and lays out again (a few rounds, since
    /// dropping a break moves later ones).
    fn apply_zone(
        &self,
        engine: &mut crate::fonts::Engine,
        width: Option<f32>,
        range: std::ops::Range<usize>,
        continued: bool,
        wrap: Option<&Wrap>,
        mut points: Vec<usize>,
    ) -> (parley::Layout<[u8; 4]>, Vec<f32>, Vec<usize>) {
        let zone = self.data.hyphen.zone;
        let avail = width.unwrap_or(f32::MAX);
        let slice = &self.text[range.clone()];
        let mut round = 0;
        loop {
            let (lay, dxs, shy) = self.lay_out(
                engine,
                width,
                range.clone(),
                continued,
                wrap,
                Some(points.clone()),
            );
            round += 1;
            if round >= 4 || shy.is_empty() {
                return (lay, dxs, shy);
            }
            let mut drop_words: Vec<(usize, usize)> = Vec::new();
            let lines = lay.lines().count();
            for (n, line) in lay.lines().enumerate() {
                if n + 1 == lines {
                    continue;
                }
                let end = line.text_range().end;
                if end < SHY_LEN || !is_shy_range(&shy, &(end - SHY_LEN..end)) {
                    continue;
                }
                // The word that is broken here, in stored positions.
                let at = shy_back(&shy, end);
                let ws = slice[..at]
                    .char_indices()
                    .rev()
                    .find(|(_, c)| !c.is_alphabetic())
                    .map_or(0, |(i, c)| i + c.len_utf8());
                let we = slice[at..]
                    .char_indices()
                    .find(|(_, c)| !c.is_alphabetic())
                    .map_or(slice.len(), |(i, _)| at + i);
                // Where the line would end if the word moved down: at the start of the word
                // (when the word starts on this line).
                let (x, y) = geometry_x(
                    &lay,
                    shy_fwd(&shy, ws),
                    parley::layout::Affinity::Downstream,
                );
                let m = line.metrics();
                if y + 0.5 < m.block_min_coord || y >= m.block_max_coord || ws == 0 {
                    continue;
                }
                if avail - x <= zone {
                    drop_words.push((ws, we));
                }
            }
            if drop_words.is_empty() {
                return (lay, dxs, shy);
            }
            points.retain(|p| !drop_words.iter().any(|(a, b)| p > a && p < b));
        }
    }

    /// The paragraph shaped and broken at `width`, with its tabs lined up, and the soft hyphens
    /// put into the shaped copy. `forced` replaces the hyphenation points that would be
    /// worked out (a piece cut off at a hyphen keeps the points of the whole).
    fn lay_out(
        &self,
        engine: &mut crate::fonts::Engine,
        width: Option<f32>,
        range: std::ops::Range<usize>,
        continued: bool,
        wrap: Option<&Wrap>,
        forced: Option<Vec<usize>>,
    ) -> (parley::Layout<[u8; 4]>, Vec<f32>, Vec<usize>) {
        let start_x = if continued { self.left } else { self.start_x() };
        let tabs: Vec<usize> = self
            .tab_indices()
            .into_iter()
            .map(|i| i + self.range.start)
            .filter(|i| range.contains(i))
            .map(|i| i - range.start)
            .collect();
        let stops: Vec<nvp_core::TabStop> = self
            .fmt
            .tabs
            .map(|t| t.as_slice().to_vec())
            .unwrap_or_default();
        let interval = (self.data.size * 2.0).max(16.0);
        let mut widths = vec![0.0f32; tabs.len()];
        let slice = &self.text[range.clone()];
        // Hyphenation: not together with tabs (their gaps are measured in stored positions).
        let zone = self.data.hyphen.zone;
        let shy = match forced {
            Some(f) => f,
            None if tabs.is_empty() && width.is_some() => {
                let all = self.hyphen_points(&range);
                if zone > 0.0 && !all.is_empty() {
                    return self.apply_zone(engine, width, range, continued, wrap, all);
                }
                all
            }
            None => Vec::new(),
        };
        let mut result = None;
        for pass in 0..5 {
            let boxes: Vec<(usize, f32)> =
                tabs.iter().copied().zip(widths.iter().copied()).collect();
            let mut lay = shape(
                engine,
                &Shape {
                    data: self.data,
                    text: self.text,
                    range: range.clone(),
                    line_spacing: self.line_spacing(),
                    indent: if continued { None } else { self.indent() },
                    tabs: &boxes,
                    size: None,
                    shy: &shy,
                    word_gap: self.shaping_word_gap(&range, width.is_some()),
                    letter_gap: self.fmt.typo.letter_spacing.unwrap_or(0.0),
                    line_abs: self.line_abs,
                },
            );
            let dxs = match (width, wrap) {
                (Some(w), Some(wr)) if !wr.rects.is_empty() => break_wrapped(&mut lay, w, wr),
                _ => {
                    lay.break_all_lines(width);
                    Vec::new()
                }
            };
            let next = tab_gaps(&lay, slice, &tabs, &widths, &stops, start_x, interval);
            let settled = next.iter().zip(&widths).all(|(a, b)| (a - b).abs() < 0.5);
            result = Some((lay, dxs, shy.clone()));
            if tabs.is_empty() || settled || pass == 4 {
                break;
            }
            widths = next;
        }
        result.expect("at least one pass")
    }
}

/// Lays `data.text` out paragraph by paragraph: shaped, wrapped to the box (less the paragraph's
/// indents), aligned, and stacked with the space before and after each. A tab is a gap up to the
/// next tab stop.
pub(crate) fn lay_out(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
) -> Option<Laid> {
    if lib.is_empty() {
        return None;
    }
    // Frames that pour the text into a shape keep it out of the rest of the box.
    let shaped = crate::textshape::with_obstacles(frames, data.size * 1.3);
    let shaped_refs: Vec<&nvp_core::FrameData>;
    let frames = match &shaped {
        Some(v) => {
            shaped_refs = v.iter().collect();
            &shaped_refs[..]
        }
        None => frames,
    };
    let mut guard = lib.engine()?;
    let engine = &mut *guard;
    // Tabs are shaped as spaces (the same length) with a gap box in front of them.
    let text = data.text.replace('\t', " ");
    let mut ranges = Vec::new();
    let mut start = 0;
    for part in text.split('\n') {
        ranges.push(start..start + part.len());
        start += part.len() + 1;
    }
    // List items: the marker is laid out on its own, to the left of the text, which is moved in
    // by the level and the width of the marker.
    let list_markers = data.list_markers();
    let mut markers: Vec<Option<Marker>> = Vec::new();
    let mut specs: Vec<ParaSpec> = Vec::new();
    for (i, r) in ranges.iter().enumerate() {
        let mut fmt = data.para_format(i);
        let mut left = fmt.left_indent.unwrap_or(0.0);
        let mut marker = None;
        let cap = fmt.drop_cap.is_some() && !r.is_empty();
        if let (Some(Some(label)), Some(list), false) = (list_markers.get(i), fmt.list, cap) {
            // The marker looks like the first letter of the item.
            let st = data.style_at(r.start.min(data.text.len()));
            let mut mdata = TextData {
                text: label.clone(),
                spans: Vec::new(),
                paras: Vec::new(),
                bold: st.bold.unwrap_or(data.bold),
                italic: st.italic.unwrap_or(data.italic),
                color: st.color.unwrap_or(data.color),
                size: st.size.unwrap_or(data.size),
                family: st.family.clone().unwrap_or_else(|| data.family.clone()),
                ..data.clone()
            };
            mdata.features = data.features.clone();
            let mut lay = shape(
                engine,
                &Shape {
                    data: &mdata,
                    text: label,
                    range: 0..label.len(),
                    line_spacing: 1.0,
                    indent: None,
                    tabs: &[],
                    size: None,
                    shy: &[],
                    word_gap: 0.0,
                    letter_gap: 0.0,
                    line_abs: None,
                },
            );
            lay.break_all_lines(None);
            let w = lay.full_width();
            let baseline = lay.get(0).map_or(mdata.size, |l| l.metrics().baseline);
            let step = data.size * 1.6;
            let gap = data.size * 0.4;
            left += f32::from(list.level) * step + step.max(w + gap);
            fmt.first_indent = None;
            marker = Some(Marker {
                lay,
                dx: -(gap + w),
                baseline,
                text: label.clone(),
            });
        }
        let grid = frames
            .first()
            .filter(|f| !f.auto_size)
            .and_then(|f| f.baseline_grid)
            .filter(|_| fmt.typo.snap_to_grid.unwrap_or(false) && !cap);
        let mut spec = ParaSpec {
            data,
            text: &text,
            range: r.clone(),
            fmt,
            left,
            right: fmt.right_indent.unwrap_or(0.0),
            grid,
            line_abs: None,
            plain: !frames.iter().any(|f| !f.obstacles.is_empty()),
        };
        if let Some(g) = grid {
            // The lines get a height that is a multiple of the grid step: measure one line.
            let mut probe = shape(
                engine,
                &Shape {
                    data,
                    text: &text,
                    range: r.clone(),
                    line_spacing: spec.line_spacing(),
                    indent: None,
                    tabs: &[],
                    size: None,
                    shy: &[],
                    word_gap: 0.0,
                    letter_gap: 0.0,
                    line_abs: None,
                },
            );
            probe.break_all_lines(None);
            let natural = probe
                .get(0)
                .map_or(data.size * 1.2, |l| l.metrics().line_height);
            spec.line_abs = Some(((natural / g.step - 0.001).ceil().max(1.0)) * g.step);
        }
        specs.push(spec);
        markers.push(marker);
    }
    // The box: as given, or as wide as the widest paragraph is on one line.
    let [il, it, ir, ib] = frames.first().map_or([0.0; 4], |f| f.insets);
    let fixed = frames.first().copied().filter(|f| !f.auto_size);
    let box_width = fixed.map(|f| (f.width - il - ir).max(1.0));
    let box_width = box_width.or(data.box_width).unwrap_or_else(|| {
        specs
            .iter()
            .map(|s| {
                let lay = s
                    .lay_out(engine, None, s.range.clone(), false, None, None)
                    .0;
                lay.full_width() + s.start_x() + s.right
            })
            .fold(1.0, f32::max)
    });
    // Regions: the places the text flows through, one after the other: the columns of each
    // frame of the chain (a frame that grows with its text has just one, as wide as the box). A
    // paragraph that does not fit is cut at a line.
    struct Region {
        frame: usize,
        x: f32,
        w: f32,
        h: f32,
    }
    let mut regions: Vec<Region> = Vec::new();
    if fixed.is_some() {
        for (k, f) in frames.iter().enumerate() {
            let [l, t, r, b] = f.insets;
            let inner_w = (f.width - l - r).max(1.0);
            let mut cols = usize::from(f.columns).max(1);
            while cols > 1 && (inner_w - f.gutter * (cols - 1) as f32) / (cols as f32) < 20.0 {
                cols -= 1;
            }
            let colw = (inner_w - f.gutter * (cols - 1) as f32) / cols as f32;
            let h = (f.height - t - b).max(1.0);
            for c in 0..cols {
                regions.push(Region {
                    frame: k,
                    x: c as f32 * (colw + f.gutter),
                    w: colw,
                    h,
                });
            }
        }
    } else {
        regions.push(Region {
            frame: 0,
            x: 0.0,
            w: box_width,
            h: f32::MAX,
        });
    }
    // Boxes that text goes around, from the frame's coordinates into those of a piece whose
    // top-left corner is at (`piece_x`, `top`) in its frame's text area.
    let piece_rects = |frame: usize, piece_x: f32, top: f32| -> Vec<nvp_core::Rect> {
        let Some(f) = frames.get(frame) else {
            return Vec::new();
        };
        f.obstacles
            .iter()
            .map(|r| nvp_core::Rect {
                x0: r.x0 - f.insets[0] - piece_x,
                y0: r.y0 - f.insets[1] - top,
                x1: r.x1 - f.insets[0] - piece_x,
                y1: r.y1 - f.insets[1] - top,
            })
            .collect()
    };
    let wrap_line_h = |s: &ParaSpec| data.size * 1.3 * s.line_spacing();
    let wrap_min_w = (data.size * 4.0).max(48.0);
    // Per-line offsets only matter when some line was moved.
    let moved = |dxs: Vec<f32>| -> Vec<f32> {
        if dxs.iter().any(|d| *d != 0.0) {
            dxs
        } else {
            Vec::new()
        }
    };
    let mut col = 0usize;
    let mut paras = Vec::new();
    let mut piece_para: Vec<usize> = Vec::new();
    let mut y = 0.0;
    let last = specs.len() - 1;
    for (i, s) in specs.iter().enumerate() {
        let x = regions[col].x + s.start_x();
        let width = (regions[col].w - s.start_x() - s.right).max(1.0);
        let alignment = s.alignment();
        if i > 0 {
            y += s.fmt.space_before.unwrap_or(0.0);
        }
        // A rule above or below the paragraph takes room of its own.
        let (above_h, below_h) = rule_room(&s.fmt.typo);
        let top = y + above_h;
        let mut pieces: Vec<Para> = Vec::new();
        let cap = s.fmt.drop_cap.filter(|_| !s.range.is_empty());
        if let Some(dc) = cap {
            // The big letters, and the rest of the paragraph beside them.
            let chars: usize = s.text[s.range.clone()]
                .chars()
                .take(usize::from(dc.chars))
                .map(char::len_utf8)
                .sum();
            let cap_range = s.range.start..s.range.start + chars;
            let body_range = cap_range.end..s.range.end;
            let lines = usize::from(dc.lines);
            // A body layout to learn the line height, then the letters sized to span the lines.
            let probe = shape(
                engine,
                &Shape {
                    data,
                    text: &text,
                    range: s.range.clone(),
                    line_spacing: s.line_spacing(),
                    indent: None,
                    tabs: &[],
                    size: None,
                    shy: &[],
                    word_gap: 0.0,
                    letter_gap: 0.0,
                    line_abs: None,
                },
            );
            let (line_h, ascent) = {
                let mut p = probe;
                p.break_all_lines(None);
                p.get(0).map_or((data.size * 1.2, data.size), |l| {
                    (l.metrics().line_height, l.metrics().baseline)
                })
            };
            let cap_size = ((lines as f32 - 1.0) * line_h + 0.72 * data.size) / 0.72;
            let mut cap_lay = shape(
                engine,
                &Shape {
                    data,
                    text: &text,
                    range: cap_range.clone(),
                    line_spacing: 0.8,
                    indent: None,
                    tabs: &[],
                    size: Some(cap_size),
                    shy: &[],
                    word_gap: 0.0,
                    letter_gap: 0.0,
                    line_abs: None,
                },
            );
            cap_lay.break_all_lines(None);
            cap_lay.align(Alignment::Start, AlignmentOptions::default());
            let cap_w = cap_lay.full_width();
            let cap_baseline = cap_lay.get(0).map_or(cap_size, |l| l.metrics().baseline);
            let cap_h = cap_lay.height();
            let gap = data.size * 0.12;
            let mut body = shape(
                engine,
                &Shape {
                    data,
                    text: &text,
                    range: body_range.clone(),
                    line_spacing: s.line_spacing(),
                    indent: None,
                    tabs: &[],
                    size: None,
                    shy: &[],
                    word_gap: 0.0,
                    letter_gap: 0.0,
                    line_abs: None,
                },
            );
            break_lines(&mut body, Some(width), Some((lines, cap_w + gap)));
            body.align(alignment, AlignmentOptions::default());
            let body_h = body.height();
            // The letters' baseline sits on the baseline of the last line they span.
            // (The letters' box may start above the paragraph: only the ink has to be inside.)
            let cap_top = ascent + (lines as f32 - 1.0) * line_h - cap_baseline;
            let total = body_h.max(cap_top + cap_h).max(line_h * lines as f32);
            pieces.push(Para {
                lay: cap_lay,
                range: cap_range,
                x,
                y: top + cap_top,
                width: cap_w,
                height: cap_h,
                joined: false,
                frame: regions[col].frame,
                cont: false,
                marker: None,
                line_dx: Vec::new(),
                shy: Vec::new(),
                last_dx: 0.0,
                hang: Vec::new(),
                just: Just::default(),
            });
            pieces.push(Para {
                lay: body,
                range: body_range,
                x,
                y: top,
                width,
                height: total,
                joined: true,
                frame: regions[col].frame,
                cont: false,
                marker: None,
                line_dx: (0..lines).map(|_| cap_w + gap).collect(),
                shy: Vec::new(),
                last_dx: 0.0,
                hang: Vec::new(),
                just: Just::default(),
            });
            y = top + total;
        } else if regions.len() > 1 {
            let mut range = s.range.clone();
            let mut continued = false;
            let mut top = top;
            loop {
                let x = regions[col].x + if continued { s.left } else { s.start_x() };
                let width = (regions[col].w - (x - regions[col].x) - s.right).max(1.0);
                let rects = piece_rects(regions[col].frame, x, top);
                let wrap = Wrap {
                    rects: &rects,
                    line_h: wrap_line_h(s),
                    min_w: wrap_min_w,
                };
                let wrap = (!rects.is_empty()).then_some(&wrap);
                let (mut lay, dxs, shy) =
                    s.lay_out(engine, Some(width), range.clone(), continued, wrap, None);
                lay.align(
                    aligned(s, &range, &lay, alignment),
                    AlignmentOptions::default(),
                );
                if let Some(g) = &s.grid {
                    top += grid_shift(&lay, top, g);
                }
                let room = regions[col].h - top;
                let total = lay.lines().count();
                let mut fit = lay
                    .lines()
                    .take_while(|l| l.metrics().block_max_coord <= room + 0.01)
                    .count();
                // Paragraph flow rules: a paragraph that starts in this region can move whole to
                // the next one; one that already goes on from the one before cannot.
                let typo = &s.fmt.typo;
                let movable = top > 0.0 && !continued && col + 1 < regions.len();
                if movable {
                    // Keep with next: the last line must have room for the first line of the
                    // next paragraph below it.
                    let next_line = wrap_line_h(s) + s.fmt.space_after.unwrap_or(0.0);
                    if fit >= total
                        && typo.keep_with_next.unwrap_or(false)
                        && i < last
                        && room - lay.height() < next_line
                    {
                        col += 1;
                        top = 0.0;
                        continue;
                    }
                    if fit < total
                        && (typo.keep_together.unwrap_or(false)
                            || fit < usize::from(typo.orphans.unwrap_or(1)))
                    {
                        col += 1;
                        top = 0.0;
                        continue;
                    }
                }
                if fit < total && col + 1 < regions.len() {
                    // Widows: do not leave fewer than `w` lines for the next region.
                    let w = usize::from(typo.widows.unwrap_or(1)).max(1);
                    let o = usize::from(typo.orphans.unwrap_or(1)).max(1);
                    if total - fit < w {
                        if total >= o + w {
                            fit = total - w;
                        } else if movable {
                            col += 1;
                            top = 0.0;
                            continue;
                        }
                    }
                }
                if fit >= total || col + 1 >= regions.len() {
                    // Everything fits, or this is the last column (the rest is overflow).
                    let height = lay.height();
                    pieces.push(Para {
                        lay,
                        range: range.clone(),
                        x,
                        y: top,
                        width,
                        height,
                        joined: false,
                        frame: regions[col].frame,
                        cont: continued,
                        marker: None,
                        line_dx: moved(dxs.clone()),
                        shy: shy.clone(),
                        last_dx: 0.0,
                        hang: Vec::new(),
                        just: Just::default(),
                    });
                    y = top + height;
                    break;
                }
                if fit == 0 {
                    if top > 0.0 {
                        col += 1;
                        top = 0.0;
                        continue;
                    }
                    fit = 1; // a line taller than the column: show it anyway
                }
                let line_start = lay.get(fit).map(|l| l.text_range().start);
                let cut =
                    range.start + line_start.map_or(range.end - range.start, |j| shy_back(&shy, j));
                // The line before the cut ends at a soft hyphen: the hyphen is drawn there.
                let hyphen_cut = line_start
                    .is_some_and(|j| j >= SHY_LEN && is_shy_range(&shy, &(j - SHY_LEN..j)));
                if cut <= range.start || cut >= range.end {
                    let height = lay.height();
                    pieces.push(Para {
                        lay,
                        range: range.clone(),
                        x,
                        y: top,
                        width,
                        height,
                        joined: false,
                        frame: regions[col].frame,
                        cont: continued,
                        marker: None,
                        line_dx: moved(dxs),
                        shy: shy.clone(),
                        last_dx: 0.0,
                        hang: Vec::new(),
                        just: Just::default(),
                    });
                    y = top + height;
                    break;
                }
                // The piece ends at the last letter of its last line: the space after it stays in
                // the gap (laid out alone, a trailing space can push the last word onto a line
                // of its own).
                let head_end = range.start + s.text[range.start..cut].trim_end().len();
                let head_end = if head_end > range.start {
                    head_end
                } else {
                    cut
                };
                let head_shy: Vec<usize> = shy
                    .iter()
                    .copied()
                    .filter(|&q| range.start + q < head_end)
                    .chain(hyphen_cut.then_some(head_end - range.start))
                    .collect();
                let (mut head, head_dxs, head_shy) = s.lay_out(
                    engine,
                    Some(width),
                    range.start..head_end,
                    continued,
                    wrap,
                    Some(head_shy),
                );
                head.align(
                    aligned(s, &(range.start..head_end), &head, alignment),
                    AlignmentOptions::default(),
                );
                let height = head.height();
                pieces.push(Para {
                    lay: head,
                    range: range.start..head_end,
                    x,
                    y: top,
                    width,
                    height,
                    joined: false,
                    frame: regions[col].frame,
                    cont: continued,
                    marker: None,
                    line_dx: moved(head_dxs),
                    shy: head_shy,
                    last_dx: 0.0,
                    hang: Vec::new(),
                    just: Just::default(),
                });
                range = cut..range.end;
                continued = true;
                col += 1;
                top = 0.0;
            }
        } else {
            let rects = piece_rects(regions[col].frame, x, top);
            let wrap = Wrap {
                rects: &rects,
                line_h: wrap_line_h(s),
                min_w: wrap_min_w,
            };
            let wrap = (!rects.is_empty()).then_some(&wrap);
            let (mut lay, dxs, shy) =
                s.lay_out(engine, Some(width), s.range.clone(), false, wrap, None);
            lay.align(
                aligned(s, &s.range, &lay, alignment),
                AlignmentOptions::default(),
            );
            let top = match &s.grid {
                Some(g) => top + grid_shift(&lay, top, g),
                None => top,
            };
            let height = lay.height();
            pieces.push(Para {
                lay,
                range: s.range.clone(),
                x,
                y: top,
                width,
                height,
                joined: false,
                frame: regions[col].frame,
                cont: false,
                marker: None,
                line_dx: moved(dxs),
                shy,
                last_dx: 0.0,
                hang: Vec::new(),
                just: Just::default(),
            });
            y = top + height;
        }
        // Optical margin: punctuation at the start of a line hangs into the margin.
        if s.fmt.typo.optical_margin.unwrap_or(false)
            && pieces.len() == 1
            && let Some(p) = pieces.last_mut()
        {
            p.hang = hang_shifts(&p.lay, &text[p.range.clone()], &p.shy);
        }
        // Hanging punctuation on the right, and pieces justified by hand.
        if cap.is_none() {
            let count = pieces.len();
            for (n, p) in pieces.iter_mut().enumerate() {
                if s.fmt.typo.optical_right.unwrap_or(false)
                    && matches!(alignment, Alignment::Justify | Alignment::End)
                {
                    p.just.rhang = trail_hangs(&p.lay, &text[p.range.clone()], &p.shy);
                }
                if !p.lay.is_rtl()
                    && let Some(mut o) = s.own_spec(&p.range, true)
                {
                    o.ends_paragraph = n + 1 == count;
                    p.just.own = Some(o);
                }
            }
        }
        // The last line of a justified paragraph: centred or right if asked.
        if alignment == Alignment::Justify
            && pieces.len() == 1
            && pieces[0].just.own.is_none()
            && let Some(ll) = s.fmt.typo.last_line
            && let Some(p) = pieces.last_mut()
        {
            p.last_dx = last_line_shift(&p.lay, p.width, ll);
        }
        if let (Some(m), Some(first)) = (markers[i].take(), pieces.first_mut()) {
            first.marker = Some(m);
        }
        piece_para.extend(pieces.iter().map(|_| i));
        paras.extend(pieces);
        y += below_h;
        if i < last {
            y += s.fmt.space_after.unwrap_or(0.0);
        }
    }
    // Where the text sits in its frame: the insets, and the vertical alignment (only a fixed
    // frame of one column has spare room; text that is too tall starts at the top).
    let (mut base, mut per_gap) = (0.0, 0.0);
    if let Some(f) = fixed
        && regions.len() == 1
        && !frames.iter().any(|f| !f.obstacles.is_empty())
        && f.baseline_grid.is_none()
    {
        let inner = (f.height - it - ib).max(1.0);
        let spare = (inner - y).max(0.0);
        match f.v_align {
            nvp_core::VAlign::Top => {}
            nvp_core::VAlign::Centre => base = spare / 2.0,
            nvp_core::VAlign::Bottom => base = spare,
            nvp_core::VAlign::Justify => {
                if last > 0 {
                    per_gap = spare / last as f32;
                }
            }
        }
    }
    let clips: Vec<Option<f32>> = if frames.is_empty() {
        vec![None]
    } else {
        frames
            .iter()
            .map(|f| {
                (!f.auto_size)
                    .then(|| f.insets[1] + (f.height - f.insets[1] - f.insets[3]).max(1.0))
            })
            .collect()
    };
    for (p, &i) in paras.iter_mut().zip(&piece_para) {
        let ins = frames.get(p.frame).map_or([0.0; 4], |f| f.insets);
        p.x += ins[0];
        // Punctuation only hangs as far as there is room left of the text.
        for h in &mut p.hang {
            *h = h.max(-p.x);
        }
        if specs[i].alignment() == Alignment::End && !p.just.rhang.is_empty() {
            // Right-aligned lines move out by what hangs.
            p.hang.resize(p.lay.len(), 0.0);
            for (h, r) in p.hang.iter_mut().zip(&p.just.rhang) {
                *h += r;
            }
        }
        justify_lines(p);
        p.y += ins[1] + base + per_gap * i as f32;
    }
    let overflow = paras.iter().any(|p| {
        clips
            .get(p.frame)
            .copied()
            .flatten()
            .is_some_and(|c| p.lay.lines().any(|l| line_hidden(p, &l, c)))
    });
    let sizes: Vec<(f32, f32)> = if frames.is_empty() {
        vec![(box_width, y)]
    } else {
        frames
            .iter()
            .map(|f| {
                if f.auto_size {
                    (
                        box_width + f.insets[0] + f.insets[2],
                        y + f.insets[1] + f.insets[3],
                    )
                } else {
                    (f.width, f.height)
                }
            })
            .collect()
    };
    let backs = decorations(&paras, &piece_para, &specs, &clips);
    Some(Laid {
        paras,
        text,
        sizes,
        clips,
        overflow,
        backs,
    })
}

/// Whether `line` of `para` ends below `clip` (it does not fit its frame and is not shown).
pub(crate) fn line_hidden(para: &Para, line: &parley::Line<'_, [u8; 4]>, clip: f32) -> bool {
    para.y + line.metrics().block_max_coord > clip + 0.01
}

/// Lays `data.text` out, or `None` when the engine is unavailable.
pub(crate) fn layout(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
) -> Option<Layout> {
    let laid = lay_out(lib, data, frames)?;
    let mut lay = glyphs_of(&laid, which);
    if let Some(path) = &data.path {
        crate::textpath::follow(&mut lay, path, data.size);
    }
    crate::animate::apply(&mut lay, data);
    Some(lay)
}

/// The glyphs and rules of frame `which` of a laid out chain.
/// Puts the glyphs and rules of the lines of `lay` (laid out at `px`, `py`) into the lists.
/// What `emit_layout` collects.
#[derive(Default)]
struct Emit {
    fonts: Vec<RunFont>,
    glyphs: Vec<Placed>,
    rules: Vec<Rule>,
    chars: String,
}

fn emit_layout(
    lay: &parley::Layout<[u8; 4]>,
    px: f32,
    py: f32,
    hidden: &dyn Fn(&parley::Line<'_, [u8; 4]>) -> bool,
    text: &str,
    // The soft hyphens of the piece and how far its last line was moved right.
    (shy, last_dx, hang, gaps): (&[usize], f32, &[f32], &[f32]),
    out: &mut Emit,
) {
    let Emit {
        fonts,
        glyphs,
        rules,
        chars,
    } = out;
    let line_count = lay.len();
    for (line_no, line) in lay.lines().enumerate() {
        if hidden(&line) {
            continue;
        }
        // The last line of a justified paragraph may be set centred or right.
        let px = if line_no + 1 == line_count {
            px + last_dx
        } else {
            px
        } + hang.get(line_no).copied().unwrap_or(0.0);
        // Extra width of the spaces of a line set by `justify_lines`.
        let gap = gaps.get(line_no).copied().unwrap_or(0.0);
        let ends = if gap != 0.0 {
            space_ends(&line)
        } else {
            Vec::new()
        };
        let moved = |x: f32| stretch_before(&ends, gap, x);
        // Where a hyphen is drawn when the line ends at a soft hyphen: (font, x, baseline, colour).
        let mut hyphen: Option<(usize, f32, f32, [u8; 4])> = None;
        // A shaped run in several colours or styles comes as several glyph runs, each a slice
        // of the run's glyphs: (the run's text, glyphs of it already seen on this line).
        let mut slice: Option<(std::ops::Range<usize>, usize)> = None;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let r = run.run();
            let font = r.font();
            let index = fonts
                .iter()
                .position(|f| {
                    f.data.data.id() == font.data.id()
                        && f.data.index == font.index
                        && f.size == r.font_size()
                        && f.coords
                            .iter()
                            .map(|c| c.to_bits())
                            .eq(r.normalized_coords().iter().copied())
                })
                .unwrap_or_else(|| {
                    fonts.push(RunFont {
                        data: font.clone(),
                        size: r.font_size(),
                        coords: r
                            .normalized_coords()
                            .iter()
                            .map(|&c| F2Dot14::from_bits(c))
                            .collect(),
                    });
                    fonts.len() - 1
                });
            // The characters of each glyph: walk the clusters along with the glyphs. A cluster
            // without glyphs (the rest of a ligature) adds its letters to the glyph before it.
            let mut cluster_text: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
            for c in r.visual_clusters() {
                cluster_text.push((c.glyphs().count(), c.text_range()));
            }
            let ends_in_shy = !shy.is_empty()
                && !r.is_rtl()
                && cluster_text
                    .last()
                    .is_some_and(|(_, range)| is_shy_range(shy, range));
            let mut x = run.offset();
            let first = glyphs.len();
            for g in run.glyphs() {
                glyphs.push(Placed {
                    font: index,
                    color: run.style().brush,
                    id: g.id,
                    x: px + x + g.x + moved(x),
                    y: py + run.baseline() - g.y,
                    text: None,
                    adv: g.advance,
                    rot: [1.0, 0.0],
                });
                x += g.advance;
            }
            let count = glyphs.len() - first;
            let skip = match &slice {
                Some((range, seen)) if *range == r.text_range() => *seen,
                _ => 0,
            };
            slice = Some((r.text_range(), skip + count));
            if skip + count <= cluster_text.iter().map(|c| c.0).sum::<usize>() {
                // `at` counts the run's glyphs; only those of this slice get letters.
                let mut at = 0usize;
                let mut open: Option<usize> = None;
                let mut pending: Vec<(usize, String)> = Vec::new();
                for (n, range) in &cluster_text {
                    let s = text
                        .get(shy_back(shy, range.start)..shy_back(shy, range.end))
                        .unwrap_or("");
                    if *n == 0 {
                        if let Some(o) = open {
                            pending.push((o, s.to_string()));
                        }
                        continue;
                    }
                    if (skip..skip + count).contains(&at) {
                        let g = first + at - skip;
                        pending.push((g, s.to_string()));
                        open = Some(g);
                    } else {
                        open = None;
                    }
                    at += n;
                }
                // Glyphs of one glyph text in order; extra letters of a ligature follow.
                let mut by_glyph: Vec<(usize, String)> = Vec::new();
                for (g, s) in pending {
                    match by_glyph.iter_mut().find(|(i, _)| *i == g) {
                        Some((_, t)) => t.push_str(&s),
                        None => by_glyph.push((g, s)),
                    }
                }
                for (g, s) in by_glyph {
                    let start = chars.len() as u32;
                    chars.push_str(&s);
                    glyphs[g].text = Some((start, chars.len() as u32));
                }
            }
            hyphen = ends_in_shy.then(|| {
                (
                    index,
                    px + x + moved(x),
                    py + run.baseline(),
                    run.style().brush,
                )
            });
            // Underline and strike-through: a rule along the whole run.
            let m = r.metrics();
            let style = run.style();
            for (deco, offset, size) in [
                (&style.underline, m.underline_offset, m.underline_size),
                (
                    &style.strikethrough,
                    m.strikethrough_offset,
                    m.strikethrough_size,
                ),
            ] {
                let Some(d) = deco else { continue };
                let (off, thick) = (d.offset.unwrap_or(offset), d.size.unwrap_or(size));
                let top = py + run.baseline() - off;
                rules.push(Rule {
                    x0: px + run.offset() + moved(run.offset()),
                    x1: px + run.offset() + run.advance() + moved(run.offset() + run.advance()),
                    y0: top,
                    y1: top + thick.max(1.0),
                    // The rule takes the colour of its letters.
                    color: run.style().brush,
                });
            }
        }
        // A line that ends at a soft hyphen gets a visible hyphen after its last letter.
        if let Some((font, x, y, color)) = hyphen
            && let Some(id) = fonts.get(font).and_then(hyphen_glyph)
        {
            let start = chars.len() as u32;
            chars.push('-');
            glyphs.push(Placed {
                font,
                color,
                id,
                x,
                y,
                text: Some((start, chars.len() as u32)),
                adv: 0.0,
                rot: [1.0, 0.0],
            });
        }
    }
}

/// Justifies the lines of a piece that `own_spec` took: every line is widened to the box with
/// extra width on its spaces, but by no more than the largest word spacing allows (a line that
/// would need more stays short). The last line gets only the gap that the wanted word spacing
/// asks for, unless it is justified too; it may be centred or right instead. Punctuation that
/// hangs at either end counts as room.
fn justify_lines(p: &mut Para) {
    let Some(o) = p.just.own else {
        return;
    };
    let count = p.lay.len();
    let mut gaps = vec![0.0f32; count];
    let mut last_dx = 0.0;
    for (li, line) in p.lay.lines().enumerate() {
        let m = line.metrics();
        let ends = space_ends(&line);
        let line_end = m.offset + m.advance - m.trailing_whitespace;
        let hung = -p.hang.get(li).copied().unwrap_or(0.0).min(0.0)
            + p.just.rhang.get(li).copied().unwrap_or(0.0);
        let free = p.width - line_end + hung;
        let last_like = line.break_reason() == parley::layout::BreakReason::Explicit
            || (line.break_reason() == parley::layout::BreakReason::None && o.ends_paragraph);
        let n = ends.len();
        let gap = if last_like && !o.stretch_last {
            o.rest
        } else if n > 0 && free > 0.0 {
            (free / n as f32).clamp(0.0, o.max_extra)
        } else {
            0.0
        };
        gaps[li] = gap;
        if last_like && !o.stretch_last && li + 1 == count {
            let free = (p.width - line_end - gap * n as f32).max(0.0);
            last_dx = match o.last_line {
                nvp_core::LastLine::Centre => free / 2.0,
                nvp_core::LastLine::Right => free,
                _ => 0.0,
            };
        }
    }
    if gaps.iter().any(|g| *g != 0.0) {
        p.just.gaps = gaps;
    }
    p.last_dx = last_dx;
}

/// The glyph of the hyphen-minus in a font, if it has one.
fn hyphen_glyph(font: &RunFont) -> Option<u32> {
    let file = FontRef::from_index(font.data.data.data(), font.data.index).ok()?;
    file.charmap().map('-').map(|g| g.to_u32())
}

pub(crate) fn glyphs_of(laid: &Laid, which: usize) -> Layout {
    let (width, height) = laid.sizes.get(which).copied().unwrap_or(laid.sizes[0]);
    let clip = laid.clips.get(which).copied().flatten();
    let mut out = Emit::default();
    for para in laid.paras.iter().filter(|p| p.frame == which) {
        let hidden = |l: &parley::Line<'_, [u8; 4]>| clip.is_some_and(|c| line_hidden(para, l, c));
        emit_layout(
            &para.lay,
            para.x,
            para.y,
            &hidden,
            laid.text.get(para.range.clone()).unwrap_or(""),
            (&para.shy, para.last_dx, &para.hang, &para.just.gaps),
            &mut out,
        );
        // The marker of a list item, on the baseline of the first line.
        if let (Some(m), Some(first)) = (&para.marker, para.lay.lines().next())
            && !hidden(&first)
        {
            let dy = first.metrics().baseline - m.baseline;
            emit_layout(
                &m.lay,
                para.x + m.dx,
                para.y + dy,
                &|_| false,
                &m.text,
                (&[], 0.0, &[], &[]),
                &mut out,
            );
        }
    }
    let Emit {
        fonts,
        glyphs,
        rules,
        chars,
    } = out;
    let backs = laid
        .backs
        .iter()
        .filter(|(f, _)| *f == which)
        .map(|(_, r)| *r)
        .collect();
    Layout {
        glyphs,
        rules,
        backs,
        fonts,
        chars,
        width: width.max(1.0),
        height: height.max(1.0),
        overflow: laid.overflow,
    }
}

/// The OpenType features offered by the font that draws byte `index` of `data.text`.
pub fn supported_features_for(
    lib: &FontLibrary,
    data: &TextData,
    index: usize,
) -> Option<Vec<[u8; 4]>> {
    supported_features(lib, data, index)
}
