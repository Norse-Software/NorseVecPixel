//! What a text layer holds. The layer itself is an ordinary pixel layer whose pixels are the
//! rendered text (so it is composited, moved, masked and filtered like any other); this record is
//! what makes it editable text. The renderer is in `nvp-text`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    /// Both edges straight (the last line is set by `ParaExtra::last_line`).
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextOutline {
    /// Visible width outside the letters, in pixels.
    pub width: f32,
    pub color: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextShadow {
    pub dx: f32,
    pub dy: f32,
    /// Blur radius in pixels.
    pub blur: f32,
    pub color: [u8; 4],
}

/// An OpenType feature setting: a four-letter tag (`liga`, `smcp`, `onum`, `ss01` ...) and its
/// value (0 = off, 1 = on, higher for features with alternatives).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feature {
    pub tag: [u8; 4],
    pub value: u16,
}

impl Feature {
    pub fn new(tag: &str, value: u16) -> Option<Feature> {
        let b = tag.as_bytes();
        (b.len() == 4 && b.iter().all(|c| c.is_ascii_alphanumeric())).then(|| Feature {
            tag: [b[0], b[1], b[2], b[3]],
            value,
        })
    }

    pub fn tag_str(&self) -> String {
        self.tag.iter().map(|&c| c as char).collect()
    }
}

/// Most feature settings a text or a span keeps.
pub const MAX_FEATURES: usize = 32;

/// `base` with `over` laid on top: a tag set in both takes the value from `over`.
pub fn merge_features(base: &[Feature], over: &[Feature]) -> Vec<Feature> {
    let mut out: Vec<Feature> = base.to_vec();
    for f in over {
        match out.iter_mut().find(|o| o.tag == f.tag) {
            Some(o) => o.value = f.value,
            None => out.push(*f),
        }
    }
    out
}

/// Most characters of the text a text layer's automatic name takes (before "...").
pub const AUTO_NAME_CHARS: usize = 28;

/// The name a text layer gets from its words (see `Layer::name_from_text`): the start of the
/// text with line breaks, tabs and runs of spaces as one space, at most `AUTO_NAME_CHARS`
/// characters (cut after a whole word when one ends late enough, then "..."), or "Text" when
/// there are no words.
pub fn text_layer_name(text: &str) -> String {
    let mut words = String::new();
    for w in text.split_whitespace() {
        let w: String = w.chars().filter(|c| !c.is_control()).collect();
        if w.is_empty() {
            continue;
        }
        if !words.is_empty() {
            words.push(' ');
        }
        words.push_str(&w);
        if words.chars().count() > AUTO_NAME_CHARS {
            break;
        }
    }
    if words.is_empty() {
        return "Text".into();
    }
    if words.chars().count() <= AUTO_NAME_CHARS {
        return words;
    }
    let cut: String = words.chars().take(AUTO_NAME_CHARS).collect();
    let at_word_end = words.chars().nth(AUTO_NAME_CHARS) == Some(' ');
    // Keep whole words when that still leaves most of the room used.
    let short = match cut.rfind(' ') {
        _ if at_word_end => cut.as_str(),
        Some(at) if cut[..at].chars().count() >= AUTO_NAME_CHARS / 2 => &cut[..at],
        _ => cut.as_str(),
    };
    format!("{}...", short.trim_end())
}

fn clean_features(list: &mut Vec<Feature>) {
    list.retain(|f| f.tag.iter().all(u8::is_ascii_alphanumeric));
    let mut seen: Vec<Feature> = Vec::new();
    for f in list.drain(..) {
        match seen.iter_mut().find(|o| o.tag == f.tag) {
            Some(o) => o.value = f.value,
            None => seen.push(f),
        }
    }
    seen.truncate(MAX_FEATURES);
    seen.sort_by_key(|f| f.tag);
    *list = seen;
}

/// How a tab stop lines the text after it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TabKind {
    /// The text after the tab starts at the stop.
    #[default]
    Left,
    /// The text after the tab (up to the next tab or the end of the line) is centred on the stop.
    Centre,
    /// The text after the tab ends at the stop.
    Right,
    /// The text after the tab lines up so that its decimal point is at the stop.
    Decimal,
}

/// One tab stop: where, measured from the left edge of the text box, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabStop {
    pub pos: f32,
    pub kind: TabKind,
}

/// Most tab stops a paragraph has.
pub const MAX_TABS: usize = 8;

/// The tab stops of a paragraph (a small fixed list so that `ParaFormat` stays `Copy`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabStops {
    len: u8,
    stops: [TabStop; MAX_TABS],
}

impl Default for TabStops {
    fn default() -> Self {
        Self {
            len: 0,
            stops: [TabStop {
                pos: 0.0,
                kind: TabKind::Left,
            }; MAX_TABS],
        }
    }
}

impl TabStops {
    /// The stops in order, nonsense dropped, at most `MAX_TABS`.
    pub fn new(list: &[TabStop]) -> Self {
        let mut v: Vec<TabStop> = list
            .iter()
            .filter(|t| t.pos.is_finite() && t.pos >= 0.0)
            .map(|t| TabStop {
                pos: t.pos.min(20_000.0),
                kind: t.kind,
            })
            .collect();
        v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        v.dedup_by(|a, b| (a.pos - b.pos).abs() < 0.5);
        v.truncate(MAX_TABS);
        let mut out = Self {
            len: v.len() as u8,
            ..Self::default()
        };
        out.stops[..v.len()].copy_from_slice(&v);
        out
    }

    pub fn as_slice(&self) -> &[TabStop] {
        &self.stops[..usize::from(self.len)]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// A large first letter that sinks into the first lines of a paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropCap {
    /// How many lines tall the letter is (2 to 8).
    pub lines: u8,
    /// How many characters are set large (1 to 4).
    pub chars: u8,
}

/// Deepest list level.
pub const MAX_LIST_LEVEL: u8 = 5;

/// What marks the items of a list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListKind {
    /// A dot (the shape changes with the level).
    #[default]
    Bullet,
    /// 1. 2. 3.
    Decimal,
    /// a. b. c.
    LowerAlpha,
    /// A. B. C.
    UpperAlpha,
    /// i. ii. iii.
    LowerRoman,
    /// I. II. III.
    UpperRoman,
}

impl ListKind {
    pub const ALL: [ListKind; 6] = [
        ListKind::Bullet,
        ListKind::Decimal,
        ListKind::LowerAlpha,
        ListKind::UpperAlpha,
        ListKind::LowerRoman,
        ListKind::UpperRoman,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ListKind::Bullet => "Bullets",
            ListKind::Decimal => "1. 2. 3.",
            ListKind::LowerAlpha => "a. b. c.",
            ListKind::UpperAlpha => "A. B. C.",
            ListKind::LowerRoman => "i. ii. iii.",
            ListKind::UpperRoman => "I. II. III.",
        }
    }

    /// A number for files.
    pub fn code(self) -> u8 {
        Self::ALL.iter().position(|k| *k == self).unwrap_or(0) as u8
    }

    pub fn from_code(code: u8) -> Self {
        Self::ALL
            .get(usize::from(code))
            .copied()
            .unwrap_or_default()
    }

    /// The marker of item `n` (counted from 1) at `level`.
    pub fn marker(self, n: u32, level: u8) -> String {
        match self {
            ListKind::Bullet => [
                "\u{2022}", "\u{2013}", "\u{25AA}", "\u{25E6}", "\u{2022}", "\u{2013}",
            ][usize::from(level) % 6]
                .to_string(),
            ListKind::Decimal => format!("{n}."),
            ListKind::LowerAlpha => format!("{}.", alpha(n, false)),
            ListKind::UpperAlpha => format!("{}.", alpha(n, true)),
            ListKind::LowerRoman => format!("{}.", roman(n).to_lowercase()),
            ListKind::UpperRoman => format!("{}.", roman(n)),
        }
    }
}

/// a, b, ... z, aa, ab ...
fn alpha(mut n: u32, upper: bool) -> String {
    let base = if upper { b'A' } else { b'a' };
    let mut out = Vec::new();
    n = n.max(1);
    while n > 0 {
        n -= 1;
        out.push(base + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8_lossy(&out).into_owned()
}

/// I, II, III, IV ... (numbers above 3999 are written as plain digits).
fn roman(n: u32) -> String {
    if !(1..4000).contains(&n) {
        return n.to_string();
    }
    let mut n = n;
    let mut out = String::new();
    for (v, s) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// A paragraph that is an item of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListFormat {
    pub kind: ListKind,
    /// 0 is the outermost list.
    pub level: u8,
}

/// How one paragraph (the text between two line breaks) is set; `None` keeps the layer's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParaFormat {
    pub align: Option<TextAlign>,
    /// Extra space before the first line, in pixels (on top of the left indent).
    /// A negative value hangs the first line out to the left of the others.
    pub first_indent: Option<f32>,
    /// Space left of every line.
    pub left_indent: Option<f32>,
    /// Space right of every line.
    pub right_indent: Option<f32>,
    pub space_before: Option<f32>,
    pub space_after: Option<f32>,
    /// Multiplier of the font's natural line height.
    pub line_spacing: Option<f32>,
    /// Tab stops (`Some` of an empty list: only the default stops, whatever a style says).
    pub tabs: Option<TabStops>,
    /// A large first letter.
    pub drop_cap: Option<DropCap>,
    /// The paragraph is an item of a list (the marker is worked out, not typed).
    pub list: Option<ListFormat>,
    /// The paragraph style (`StyleSheet`) this paragraph follows; its settings come first.
    pub style: Option<u32>,
    /// Hyphenation, justification, widows, grid, rules and shading (see `typeset`).
    pub typo: crate::typeset::ParaExtra,
}

impl ParaFormat {
    pub fn is_default(&self) -> bool {
        *self == ParaFormat::default()
    }

    /// `self` with every value `over` sets replaced.
    pub fn merged(&self, over: &ParaFormat) -> ParaFormat {
        ParaFormat {
            align: over.align.or(self.align),
            first_indent: over.first_indent.or(self.first_indent),
            left_indent: over.left_indent.or(self.left_indent),
            right_indent: over.right_indent.or(self.right_indent),
            space_before: over.space_before.or(self.space_before),
            space_after: over.space_after.or(self.space_after),
            line_spacing: over.line_spacing.or(self.line_spacing),
            tabs: over.tabs.or(self.tabs),
            drop_cap: over.drop_cap.or(self.drop_cap),
            list: over.list.or(self.list),
            style: over.style.or(self.style),
            typo: self.typo.merged(&over.typo),
        }
    }

    pub(crate) fn tame(&mut self) {
        let t = |v: &mut Option<f32>, lo: f32, hi: f32| {
            if let Some(x) = v {
                *x = tame(*x, lo, hi, 0.0);
            }
        };
        t(&mut self.first_indent, -5000.0, 5000.0);
        t(&mut self.left_indent, 0.0, 5000.0);
        t(&mut self.right_indent, 0.0, 5000.0);
        t(&mut self.space_before, 0.0, 5000.0);
        t(&mut self.space_after, 0.0, 5000.0);
        if let Some(l) = &mut self.line_spacing {
            *l = tame(*l, 0.5, 4.0, 1.0);
        }
        if let Some(t) = &mut self.tabs {
            *t = TabStops::new(t.as_slice());
        }
        if let Some(d) = &mut self.drop_cap {
            d.lines = d.lines.clamp(2, 8);
            d.chars = d.chars.clamp(1, 4);
        }
        if let Some(l) = &mut self.list {
            l.level = l.level.min(MAX_LIST_LEVEL);
        }
        self.typo.tame();
    }
}

/// What a part of the text changes from the layer's own style; `None` keeps the layer's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpanStyle {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub color: Option<[u8; 4]>,
    /// Font size in pixels.
    pub size: Option<f32>,
    pub family: Option<String>,
    /// OpenType settings that differ from the layer's (a tag set here wins over the layer's).
    pub features: Option<Vec<Feature>>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    /// The character style (`StyleSheet`) this part follows; its settings come first.
    pub style: Option<u32>,
}

impl SpanStyle {
    /// Brings every value into range.
    pub(crate) fn tame(&mut self) {
        if let Some(size) = &mut self.size {
            *size = tame(*size, 4.0, 2000.0, 64.0);
        }
        if let Some(f) = &mut self.family {
            f.retain(|c| !c.is_control());
            f.truncate(f.char_indices().nth(120).map_or(f.len(), |(i, _)| i));
            if f.trim().is_empty() {
                self.family = None;
            }
        }
        if let Some(f) = &mut self.features {
            clean_features(f);
            if f.is_empty() {
                self.features = None;
            }
        }
    }

    pub fn is_default(&self) -> bool {
        *self == SpanStyle::default()
    }

    /// `self` with every value `over` sets replaced.
    pub fn merged(&self, over: &SpanStyle) -> SpanStyle {
        SpanStyle {
            bold: over.bold.or(self.bold),
            italic: over.italic.or(self.italic),
            color: over.color.or(self.color),
            size: over.size.or(self.size),
            family: over.family.clone().or_else(|| self.family.clone()),
            features: match (&self.features, &over.features) {
                (Some(a), Some(b)) => Some(merge_features(a, b)),
                (a, b) => b.clone().or_else(|| a.clone()),
            },
            underline: over.underline.or(self.underline),
            strike: over.strike.or(self.strike),
            style: over.style.or(self.style),
        }
    }
}

/// A run of the text (byte range, on character boundaries) with its own style. Spans never
/// overlap and are kept in order.
#[derive(Clone, Debug, PartialEq)]
pub struct TextSpan {
    pub start: usize,
    pub end: usize,
    pub style: SpanStyle,
}

/// Most spans a text keeps.
pub const MAX_SPANS: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub struct TextData {
    pub text: String,
    /// Font family name as the system lists it.
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    /// Font size in pixels.
    pub size: f32,
    /// sRGB colour with alpha, straight.
    pub color: [u8; 4],
    pub align: TextAlign,
    /// Multiplier of the font's natural line height.
    pub line_spacing: f32,
    /// Extra space after every letter, in pixels.
    pub letter_spacing: f32,
    /// Width at which lines wrap; `None` = only explicit line breaks.
    pub box_width: Option<f32>,
    pub outline: Option<TextOutline>,
    pub shadow: Option<TextShadow>,
    /// Top-left of the text box in the layer's own pixels.
    pub origin: (f32, f32),
    /// Parts of the text that look different from the rest (bold word, red letters ...).
    pub spans: Vec<TextSpan>,
    /// OpenType settings for the whole text (small capitals, old-style figures ...).
    pub features: Vec<Feature>,
    /// How each paragraph is set. Empty while no paragraph has its own settings; otherwise one
    /// entry per paragraph (`paragraph_count`).
    pub paras: Vec<ParaFormat>,
    /// Set on a table of contents: the text is made from the document's headings.
    pub toc: Option<crate::fields::TocSettings>,
    /// Set on an index: the text is made from where the listed terms are used.
    pub index: Option<crate::fields::IndexSettings>,
    /// Set on a footnote area: the text is the notes of the page the layer is on.
    pub footnote_area: bool,
    /// The language of the text (hyphenation patterns); a paragraph can set its own.
    pub lang: crate::typeset::Lang,
    /// How words are hyphenated in paragraphs that hyphenate.
    pub hyphen: crate::typeset::HyphenOpts,
    /// The text runs along this path (see `textpath`).
    pub path: Option<crate::textpath::TextPathSpec>,
    /// Per-letter animators (range selectors), applied in order (see `textanim.rs`).
    pub animators: Vec<crate::textanim::TextAnimator>,
}

/// Longest text accepted, in characters.
pub const MAX_TEXT_CHARS: usize = 20_000;

impl Default for TextData {
    fn default() -> Self {
        Self {
            text: String::new(),
            family: "sans-serif".into(),
            bold: false,
            italic: false,
            size: 64.0,
            color: [0, 0, 0, 255],
            align: TextAlign::Left,
            line_spacing: 1.0,
            letter_spacing: 0.0,
            box_width: None,
            outline: None,
            shadow: None,
            origin: (0.0, 0.0),
            spans: Vec::new(),
            features: Vec::new(),
            paras: Vec::new(),
            toc: None,
            index: None,
            footnote_area: false,
            lang: crate::typeset::Lang::EnUs,
            hyphen: crate::typeset::HyphenOpts::default(),
            path: None,
            animators: Vec::new(),
        }
    }
}

fn tame(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

impl TextData {
    /// How much room is left around the text on every side for the outline and the shadow, in
    /// whole pixels: the text box's own top-left corner is at (`padding`, `padding`) in the
    /// layer's picture.
    pub fn padding(&self) -> u32 {
        let outline = self.outline.map_or(0.0, |o| o.width);
        let shadow = self
            .shadow
            .map_or(0.0, |s| s.dx.abs().max(s.dy.abs()) + s.blur * 2.0);
        let own = (outline + shadow + 2.0).ceil() as u32;
        if self.animators.is_empty() {
            own
        } else {
            // Room for letters the animators move, scale or blur (fixed, so the picture does
            // not move when their settings are animated).
            own.max(crate::textanim::ANIMATOR_PADDING)
        }
    }

    /// Brings every value into range, so a file or a slider can never produce text the renderer
    /// cannot handle.
    pub fn sanitize(&mut self) {
        let d = Self::default();
        let before = self.text.len();
        if self.text.chars().count() > MAX_TEXT_CHARS {
            self.text = self.text.chars().take(MAX_TEXT_CHARS).collect();
        }
        self.text
            .retain(|c| c == '\n' || c == '\t' || !c.is_control());
        if self.text.len() != before {
            // Characters were removed, so the spans' positions no longer fit.
            self.spans.clear();
        }
        clean_features(&mut self.features);
        self.animators.truncate(crate::textanim::MAX_ANIMATORS);
        for a in &mut self.animators {
            *a = a.cleaned();
        }
        self.hyphen = self.hyphen.tamed();
        if self.path.as_mut().is_some_and(|p| !p.sanitize()) {
            self.path = None;
        }
        if let Some(t) = &mut self.toc {
            t.sanitize();
        }
        if let Some(t) = &mut self.index {
            t.sanitize();
        }
        self.sanitize_paras();
        self.sanitize_spans();
        self.family = self
            .family
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        if self.family.trim().is_empty() {
            self.family = d.family;
        }
        self.size = tame(self.size, 4.0, 2000.0, d.size);
        self.line_spacing = tame(self.line_spacing, 0.5, 4.0, d.line_spacing);
        self.letter_spacing = tame(self.letter_spacing, -20.0, 200.0, 0.0);
        self.box_width = self
            .box_width
            .and_then(|w| w.is_finite().then(|| w.clamp(10.0, 20_000.0)));
        if let Some(o) = &mut self.outline {
            o.width = tame(o.width, 0.5, 200.0, 2.0);
        }
        if let Some(s) = &mut self.shadow {
            s.dx = tame(s.dx, -500.0, 500.0, 0.0);
            s.dy = tame(s.dy, -500.0, 500.0, 0.0);
            s.blur = tame(s.blur, 0.0, 200.0, 0.0);
        }
        self.origin = (
            tame(self.origin.0, -1.0e5, 1.0e5, 0.0),
            tame(self.origin.1, -1.0e5, 1.0e5, 0.0),
        );
    }
}

impl TextData {
    /// How many paragraphs the text has: the line breaks plus one.
    pub fn paragraph_count(&self) -> usize {
        self.text.matches('\n').count() + 1
    }

    /// The paragraph that holds byte `index` (a line break belongs to the paragraph it ends).
    pub fn paragraph_at(&self, index: usize) -> usize {
        let end = index.min(self.text.len());
        self.text.as_bytes()[..end]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
    }

    /// The settings of paragraph `i` (plain when it has none).
    pub fn para_format(&self, i: usize) -> ParaFormat {
        self.paras.get(i).copied().unwrap_or_default()
    }

    /// Brings `paras` to one entry per paragraph, or to none at all when every paragraph is plain.
    fn sanitize_paras(&mut self) {
        let count = self.paragraph_count();
        for p in &mut self.paras {
            p.tame();
        }
        if self.paras.iter().all(ParaFormat::is_default) {
            self.paras.clear();
        } else {
            self.paras.resize(count, ParaFormat::default());
        }
    }

    /// Gives the paragraphs touched by `range` (the one at a bare caret) the settings `change`
    /// sets, keeping the rest of what they have.
    pub fn apply_para(&mut self, range: std::ops::Range<usize>, change: &ParaFormat) {
        if change.is_default() {
            return;
        }
        let count = self.paragraph_count();
        let (a, b) = (self.paragraph_at(range.start), self.paragraph_at(range.end));
        self.paras.resize(count, ParaFormat::default());
        for para in self.paras.iter_mut().take(b.min(count - 1) + 1).skip(a) {
            *para = para.merged(change);
        }
        self.sanitize_paras();
    }

    /// Gives `range` exactly the look `new` (the old look there is dropped, not merged).
    pub fn replace_style(&mut self, range: std::ops::Range<usize>, new: &SpanStyle) {
        let range = range.start.min(self.text.len())..range.end.min(self.text.len());
        if range.is_empty() {
            return;
        }
        let mut out = Vec::new();
        for sp in std::mem::take(&mut self.spans) {
            if sp.end <= range.start || sp.start >= range.end {
                out.push(sp);
                continue;
            }
            if sp.start < range.start {
                out.push(TextSpan {
                    start: sp.start,
                    end: range.start,
                    style: sp.style.clone(),
                });
            }
            if sp.end > range.end {
                out.push(TextSpan {
                    start: range.end,
                    end: sp.end,
                    style: sp.style,
                });
            }
        }
        out.push(TextSpan {
            start: range.start,
            end: range.end,
            style: new.clone(),
        });
        out.sort_by_key(|s| s.start);
        self.spans = out;
        self.sanitize_spans();
    }

    /// Makes `range` follow character style `style` (or none), dropping the direct formatting
    /// that was there.
    pub fn set_char_style(&mut self, range: std::ops::Range<usize>, style: Option<u32>) {
        self.replace_style(
            range,
            &SpanStyle {
                style,
                ..SpanStyle::default()
            },
        );
    }

    /// Takes away the direct formatting of `range` but keeps the character styles on it.
    pub fn clear_char_overrides(&mut self, range: std::ops::Range<usize>) {
        let range = range.start.min(self.text.len())..range.end.min(self.text.len());
        let mut pieces: Vec<(std::ops::Range<usize>, Option<u32>)> = Vec::new();
        for sp in &self.spans {
            let (a, b) = (sp.start.max(range.start), sp.end.min(range.end));
            if a < b {
                pieces.push((a..b, sp.style.style));
            }
        }
        // Plain stretches inside the range have nothing to clear.
        for (r, style) in pieces {
            self.replace_style(
                r,
                &SpanStyle {
                    style,
                    ..SpanStyle::default()
                },
            );
        }
    }

    /// Makes the paragraphs touched by `range` follow paragraph style `style` (or none), dropping
    /// their own settings.
    pub fn set_para_style(&mut self, range: std::ops::Range<usize>, style: Option<u32>) {
        let count = self.paragraph_count();
        let (a, b) = (self.paragraph_at(range.start), self.paragraph_at(range.end));
        self.paras.resize(count, ParaFormat::default());
        for para in self.paras.iter_mut().take(b.min(count - 1) + 1).skip(a) {
            *para = ParaFormat {
                style,
                ..ParaFormat::default()
            };
        }
        self.sanitize_paras();
    }

    /// Forgets that anything follows style `id` (the style is gone).
    pub fn drop_style(&mut self, id: u32) {
        for p in &mut self.paras {
            if p.style == Some(id) {
                p.style = None;
            }
        }
        for sp in &mut self.spans {
            if sp.style.style == Some(id) {
                sp.style.style = None;
            }
        }
        self.sanitize_paras();
        self.sanitize_spans();
    }

    /// Whether any paragraph or part of the text follows a style.
    pub fn uses_styles(&self) -> bool {
        self.paras.iter().any(|p| p.style.is_some())
            || self.spans.iter().any(|s| s.style.style.is_some())
    }

    /// The text with every style spelled out: what the renderer is given. Order, last wins: the
    /// layer's own look, the paragraph style (and what it is based on), the character style of a
    /// part, then the direct settings of the paragraph and of the part.
    pub fn resolved(&self, sheet: &crate::styles::StyleSheet) -> TextData {
        if !self.uses_styles() {
            return self.clone();
        }
        let mut out = TextData {
            spans: Vec::new(),
            paras: Vec::new(),
            ..self.clone()
        };
        let mut start = 0;
        for (i, line) in self.text.split('\n').enumerate() {
            let range = start..start + line.len();
            start = range.end + 1;
            let own = self.para_format(i);
            let (from_style, look) = own
                .style
                .map(|id| sheet.resolve_para(id))
                .unwrap_or_default();
            out.paras
                .push(from_style.merged(&ParaFormat { style: None, ..own }));
            if !look.is_default() {
                out.apply_style(range, &look);
            }
        }
        out.sanitize_paras();
        for sp in &self.spans {
            let from_style = sp
                .style
                .style
                .map(|id| sheet.resolve_char(id))
                .unwrap_or_default();
            let look = from_style.merged(&SpanStyle {
                style: None,
                ..sp.style.clone()
            });
            out.apply_style(sp.start..sp.end, &look);
        }
        out
    }

    /// Takes the drop cap off the paragraphs touched by `range` (an own setting of "none").
    pub fn remove_drop_cap(&mut self, range: std::ops::Range<usize>) {
        if self.paras.is_empty() {
            return;
        }
        let (a, b) = (self.paragraph_at(range.start), self.paragraph_at(range.end));
        for p in a..=b.min(self.paras.len() - 1) {
            self.paras[p].drop_cap = None;
        }
        self.sanitize_paras();
    }

    /// Takes the list marking off the paragraphs touched by `range` (an own setting of "none").
    pub fn remove_list(&mut self, range: std::ops::Range<usize>) {
        if self.paras.is_empty() {
            return;
        }
        let (a, b) = (self.paragraph_at(range.start), self.paragraph_at(range.end));
        for p in a..=b.min(self.paras.len() - 1) {
            self.paras[p].list = None;
        }
        self.sanitize_paras();
    }

    /// The marker of every paragraph (`None` for those that are not list items): numbers count on
    /// from item to item of the same kind at the same level, and start again after a break in the
    /// list or when the kind changes; an item at a deeper level starts its own count.
    pub fn list_markers(&self) -> Vec<Option<String>> {
        let n = self.paragraph_count();
        let mut counts = [0u32; MAX_LIST_LEVEL as usize + 1];
        let mut active: [Option<ListKind>; MAX_LIST_LEVEL as usize + 1] = Default::default();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let Some(l) = self.para_format(i).list else {
                active = Default::default();
                out.push(None);
                continue;
            };
            let lvl = usize::from(l.level.min(MAX_LIST_LEVEL));
            for d in lvl + 1..active.len() {
                active[d] = None;
                counts[d] = 0;
            }
            if active[lvl] == Some(l.kind) {
                counts[lvl] += 1;
            } else {
                active[lvl] = Some(l.kind);
                counts[lvl] = 1;
            }
            out.push(Some(l.kind.marker(counts[lvl], l.level)));
        }
        out
    }

    /// Takes away every own setting of the paragraphs touched by `range`.
    pub fn clear_para(&mut self, range: std::ops::Range<usize>) {
        if self.paras.is_empty() {
            return;
        }
        let (a, b) = (self.paragraph_at(range.start), self.paragraph_at(range.end));
        for p in a..=b.min(self.paras.len() - 1) {
            self.paras[p] = ParaFormat::default();
        }
        self.sanitize_paras();
    }

    /// Puts the spans in order, inside the text, on character boundaries, without overlap and
    /// with sane values; drops empty and plain ones and merges neighbours that look the same.
    fn sanitize_spans(&mut self) {
        let len = self.text.len();
        let mut spans = std::mem::take(&mut self.spans);
        spans.truncate(MAX_SPANS);
        spans.sort_by_key(|s| s.start);
        let boundary_down = |text: &str, mut i: usize| {
            i = i.min(text.len());
            while i > 0 && !text.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let mut out: Vec<TextSpan> = Vec::new();
        let mut floor = 0;
        for mut sp in spans {
            sp.start = boundary_down(&self.text, sp.start.max(floor));
            sp.end = boundary_down(&self.text, sp.end.min(len));
            sp.style.tame();
            if sp.end <= sp.start || sp.style.is_default() {
                continue;
            }
            floor = sp.end;
            match out.last_mut() {
                Some(last) if last.end == sp.start && last.style == sp.style => last.end = sp.end,
                _ => out.push(sp),
            }
        }
        self.spans = out;
    }

    /// The look of the character at byte `index`: the layer's own style with the span over it.
    pub fn style_at(&self, index: usize) -> SpanStyle {
        let own = SpanStyle {
            bold: Some(self.bold),
            italic: Some(self.italic),
            color: Some(self.color),
            size: Some(self.size),
            family: Some(self.family.clone()),
            features: Some(self.features.clone()),
            underline: Some(false),
            strike: Some(false),
            style: None,
        };
        match self
            .spans
            .iter()
            .find(|s| s.start <= index && index < s.end)
        {
            Some(s) => own.merged(&s.style),
            None => own,
        }
    }

    /// Gives `range` the values `change` sets, keeping the rest of what is there.
    pub fn apply_style(&mut self, range: std::ops::Range<usize>, change: &SpanStyle) {
        let range = range.start.min(self.text.len())..range.end.min(self.text.len());
        if range.is_empty() || change.is_default() {
            return;
        }
        let piece = |start, end, style: SpanStyle| TextSpan { start, end, style };
        let mut out = Vec::new();
        let mut cursor = range.start;
        for sp in std::mem::take(&mut self.spans) {
            if sp.end <= range.start || sp.start >= range.end {
                out.push(sp);
                continue;
            }
            if sp.start < range.start {
                out.push(piece(sp.start, range.start, sp.style.clone()));
            }
            let (a, b) = (sp.start.max(range.start), sp.end.min(range.end));
            if cursor < a {
                out.push(piece(cursor, a, change.clone()));
            }
            out.push(piece(a, b, sp.style.merged(change)));
            cursor = b;
            if sp.end > range.end {
                out.push(piece(range.end, sp.end, sp.style));
            }
        }
        if cursor < range.end {
            out.push(piece(cursor, range.end, change.clone()));
        }
        self.spans = out;
        self.sanitize_spans();
    }

    /// Replaces `range` of the text with `with`. The new text looks like the character before it
    /// (or after it, at the very start), and spans move or shrink to follow the edit.
    /// Whether the text has page number fields (`{page}`, `{pages}`).
    pub fn has_fields(&self) -> bool {
        self.text.contains("{page}") || self.text.contains("{pages}")
    }

    /// Replaces the page number fields by the numbers (the look of the field is kept): `{page}`
    /// by `page`, `{pages}` by `pages`. Returns whether anything changed.
    pub fn expand_fields(&mut self, page: &str, pages: &str) -> bool {
        let mut changed = false;
        for (field, with) in [("{pages}", pages), ("{page}", page)] {
            let with = with.to_string();
            let mut at = 0;
            while let Some(found) = self.text[at..].find(field) {
                let start = at + found;
                self.replace_range(start..start + field.len(), &with);
                at = start + with.len();
                changed = true;
            }
        }
        changed
    }

    pub fn replace_range(&mut self, range: std::ops::Range<usize>, with: &str) {
        let range = range.start.min(self.text.len())..range.end.min(self.text.len());
        // Typing over a selection takes the look of its first character; typing at a caret, the
        // look of the character before it (or after it at the very start).
        let inherit = if !range.is_empty() || range.start == 0 {
            self.spans
                .iter()
                .find(|s| s.start <= range.start && range.start < s.end)
        } else {
            self.spans
                .iter()
                .find(|s| s.start < range.start && range.start <= s.end)
        }
        .map(|s| s.style.clone())
        .unwrap_or_default();
        let (removed, added) = (range.end - range.start, with.len());
        let shift = |i: usize| i - removed + added;
        let mut spans = Vec::new();
        for sp in std::mem::take(&mut self.spans) {
            if sp.end <= range.start {
                spans.push(sp);
            } else if sp.start >= range.end {
                spans.push(TextSpan {
                    start: shift(sp.start),
                    end: shift(sp.end),
                    ..sp
                });
            } else {
                let start = sp.start.min(range.start);
                let end = if sp.end > range.end {
                    shift(sp.end)
                } else {
                    range.start
                };
                if end > start {
                    spans.push(TextSpan { start, end, ..sp });
                }
            }
        }
        // Line breaks taken out and put in: a new line break splits a paragraph, and both halves
        // keep its settings; taking one out joins two paragraphs, the first one's settings win.
        if !self.paras.is_empty() {
            let first = self.paragraph_at(range.start);
            let gone = self.text[range.clone()].matches('\n').count();
            let new = with.matches('\n').count();
            let mine = self.para_format(first);
            let mut paras = self.paras[..=first.min(self.paras.len() - 1)].to_vec();
            paras.extend(std::iter::repeat_n(mine, new));
            if first + gone + 1 < self.paras.len() {
                paras.extend_from_slice(&self.paras[first + gone + 1..]);
            }
            self.paras = paras;
        }
        self.text.replace_range(range.clone(), with);
        self.spans = spans;
        self.sanitize_spans();
        if added > 0 {
            self.apply_style(range.start..range.start + added, &inherit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_layer_is_named_after_the_start_of_its_words() {
        assert_eq!(text_layer_name("Hello"), "Hello");
        assert_eq!(text_layer_name("  Hello \n\n\t world  "), "Hello world");
        assert_eq!(text_layer_name(""), "Text");
        assert_eq!(text_layer_name(" \n\t "), "Text");
        assert_eq!(text_layer_name("\u{7}"), "Text");
        // Long text: cut after a whole word, then "...".
        let long = "The quick brown fox jumps over the lazy dog";
        let name = text_layer_name(long);
        assert_eq!(name, "The quick brown fox jumps...");
        assert!(name.chars().count() <= AUTO_NAME_CHARS + 3);
        // One very long word: cut inside it, on a character boundary.
        let word = "\u{e9}\u{fc}\u{df}".repeat(20);
        let name = text_layer_name(&word);
        assert_eq!(name.chars().count(), AUTO_NAME_CHARS + 3);
        assert!(name.ends_with("..."));
        // Exactly the limit: kept whole.
        let exact = "a".repeat(AUTO_NAME_CHARS);
        assert_eq!(text_layer_name(&exact), exact);
    }

    #[test]
    fn sanitize_tames_hostile_values() {
        let mut t = TextData {
            text: "a\u{0}b\nc\u{7}".repeat(3),
            family: "\u{1}".into(),
            size: f32::NAN,
            line_spacing: 99.0,
            letter_spacing: -1.0e9,
            box_width: Some(f32::INFINITY),
            outline: Some(TextOutline {
                width: -4.0,
                color: [1, 2, 3, 4],
            }),
            shadow: Some(TextShadow {
                dx: 1.0e9,
                dy: f32::NAN,
                blur: -3.0,
                color: [0; 4],
            }),
            origin: (f32::NAN, 1.0e12),
            ..TextData::default()
        };
        t.sanitize();
        assert_eq!(t.text, "ab\ncab\ncab\nc");
        assert_eq!(t.family, "sans-serif");
        assert_eq!(t.size, 64.0);
        assert_eq!((t.line_spacing, t.letter_spacing), (4.0, -20.0));
        assert_eq!(t.box_width, None);
        assert_eq!(t.outline.map(|o| o.width), Some(0.5));
        let s = t.shadow.expect("shadow");
        assert_eq!((s.dx, s.dy, s.blur), (500.0, 0.0, 0.0));
        assert_eq!(t.origin, (0.0, 1.0e5));
        let mut long = TextData {
            text: "x".repeat(MAX_TEXT_CHARS + 50),
            ..TextData::default()
        };
        long.sanitize();
        assert_eq!(long.text.chars().count(), MAX_TEXT_CHARS);
    }

    type Row = (usize, usize, Option<bool>, Option<[u8; 4]>);

    fn spans(t: &TextData) -> Vec<Row> {
        t.spans
            .iter()
            .map(|s| (s.start, s.end, s.style.bold, s.style.color))
            .collect()
    }

    fn bold() -> SpanStyle {
        SpanStyle {
            bold: Some(true),
            ..SpanStyle::default()
        }
    }

    fn red() -> SpanStyle {
        SpanStyle {
            color: Some([255, 0, 0, 255]),
            ..SpanStyle::default()
        }
    }

    #[test]
    fn styles_apply_to_ranges_merge_and_split() {
        let mut t = TextData {
            text: "hello brave world".into(),
            ..TextData::default()
        };
        t.apply_style(6..11, &bold());
        assert_eq!(spans(&t), [(6, 11, Some(true), None)]);
        // Red over part of the bold word and some plain text: three pieces, bold kept inside.
        t.apply_style(3..8, &red());
        assert_eq!(
            spans(&t),
            [
                (3, 6, None, Some([255, 0, 0, 255])),
                (6, 8, Some(true), Some([255, 0, 0, 255])),
                (8, 11, Some(true), None),
            ]
        );
        // The same bold again changes nothing; bold off over everything clears the bold.
        t.apply_style(6..11, &bold());
        let off = SpanStyle {
            bold: Some(false),
            ..SpanStyle::default()
        };
        t.apply_style(0..17, &off);
        assert!(t.spans.iter().all(|s| s.style.bold == Some(false)));
        assert_eq!(t.style_at(7).bold, Some(false));
        assert_eq!(t.style_at(7).color, Some([255, 0, 0, 255]));
        assert_eq!(
            t.style_at(12).color,
            Some([0, 0, 0, 255]),
            "the layer's own colour"
        );
        // Neighbours that end up alike are one span.
        let mut u = TextData {
            text: "abcdef".into(),
            ..TextData::default()
        };
        u.apply_style(0..3, &bold());
        u.apply_style(3..6, &bold());
        assert_eq!(spans(&u), [(0, 6, Some(true), None)]);
    }

    #[test]
    fn editing_the_text_moves_the_spans_and_new_text_takes_the_look_before_it() {
        let mut t = TextData {
            text: "ab cd ef".into(),
            ..TextData::default()
        };
        t.apply_style(3..5, &bold()); // "cd"
        // Typing before the span moves it.
        t.replace_range(0..0, "XX");
        assert_eq!(spans(&t), [(5, 7, Some(true), None)]);
        // Typing at the end of the bold word continues the bold; at its start it does not.
        t.replace_range(7..7, "!");
        assert_eq!(spans(&t), [(5, 8, Some(true), None)]);
        t.replace_range(5..5, "_");
        assert_eq!(spans(&t), [(6, 9, Some(true), None)]);
        assert_eq!(t.text, "XXab _cd! ef");
        // Deleting inside shrinks it; deleting all of it removes it; typing over it keeps its look.
        t.replace_range(7..8, "");
        assert_eq!(spans(&t), [(6, 8, Some(true), None)]);
        t.replace_range(6..8, "Q");
        assert_eq!(spans(&t), [(6, 7, Some(true), None)]);
        t.replace_range(6..7, "");
        assert!(t.spans.is_empty());
        // A delete across the start of a span cuts it.
        let mut u = TextData {
            text: "0123456789".into(),
            ..TextData::default()
        };
        u.apply_style(4..8, &bold());
        u.replace_range(2..6, "");
        assert_eq!(u.text, "016789");
        assert_eq!(spans(&u), [(2, 4, Some(true), None)]);
    }

    #[test]
    fn feature_settings_merge_by_tag_and_are_cleaned() {
        let f = |t: &str, v| Feature::new(t, v).expect("tag");
        assert!(Feature::new("lig", 1).is_none() && Feature::new("li ga", 1).is_none());
        let merged = merge_features(&[f("liga", 1), f("smcp", 1)], &[f("smcp", 0), f("onum", 1)]);
        assert_eq!(merged, [f("liga", 1), f("smcp", 0), f("onum", 1)]);

        let mut t = TextData {
            text: "abcdef".into(),
            features: vec![f("smcp", 1), f("liga", 0), f("smcp", 0)],
            ..TextData::default()
        };
        t.apply_style(
            1..3,
            &SpanStyle {
                features: Some(vec![f("onum", 1)]),
                ..SpanStyle::default()
            },
        );
        t.apply_style(
            2..4,
            &SpanStyle {
                features: Some(vec![f("onum", 0), f("ss01", 1)]),
                ..SpanStyle::default()
            },
        );
        t.sanitize();
        // The layer's list is sorted and has one value per tag.
        assert_eq!(t.features, [f("liga", 0), f("smcp", 0)]);
        // Over "b" only onum; over "c" the later change wins; the layer's own are always there.
        let at = |i| t.style_at(i).features.expect("features");
        assert_eq!(at(1), [f("liga", 0), f("smcp", 0), f("onum", 1)]);
        assert_eq!(
            at(2),
            [f("liga", 0), f("smcp", 0), f("onum", 0), f("ss01", 1)]
        );
        assert_eq!(at(5), [f("liga", 0), f("smcp", 0)]);
        // A span that sets an empty list is a plain span.
        t.spans[0].style.features = Some(Vec::new());
        t.sanitize();
        assert!(
            t.spans
                .iter()
                .all(|s| s.style.features.as_ref().is_none_or(|f| !f.is_empty()))
        );
    }

    fn indent(v: f32) -> ParaFormat {
        ParaFormat {
            left_indent: Some(v),
            ..ParaFormat::default()
        }
    }

    fn lefts(t: &TextData) -> Vec<Option<f32>> {
        (0..t.paragraph_count())
            .map(|i| t.para_format(i).left_indent)
            .collect()
    }

    #[test]
    fn paragraph_settings_follow_line_breaks_being_typed_and_deleted() {
        let mut t = TextData {
            text: "one\ntwo\nthree".into(),
            ..TextData::default()
        };
        assert_eq!(
            (
                t.paragraph_count(),
                t.paragraph_at(0),
                t.paragraph_at(4),
                t.paragraph_at(9)
            ),
            (3, 0, 1, 2)
        );
        assert!(t.paras.is_empty(), "nothing set: nothing stored");
        // Format the middle paragraph (a caret in it), then a range over the last two.
        t.apply_para(5..5, &indent(10.0));
        assert_eq!(lefts(&t), [None, Some(10.0), None]);
        t.apply_para(
            5..12,
            &ParaFormat {
                space_after: Some(4.0),
                ..Default::default()
            },
        );
        assert_eq!(t.para_format(1).space_after, Some(4.0));
        assert_eq!(t.para_format(2).space_after, Some(4.0));
        assert_eq!(t.para_format(0).space_after, None);

        // A line break typed inside "two" splits it: both halves keep the indent.
        t.replace_range(6..6, "\n");
        assert_eq!(t.text, "one\ntw\no\nthree");
        assert_eq!(lefts(&t), [None, Some(10.0), Some(10.0), None]);
        // Deleting that break joins them again, the first one's settings win.
        t.replace_range(6..7, "");
        assert_eq!(lefts(&t), [None, Some(10.0), None]);
        // Deleting the break between "one" and "two": the paragraph of "one" wins, so no indent.
        t.replace_range(3..4, "");
        assert_eq!(t.text, "onetwo\nthree");
        assert_eq!(lefts(&t), [None, None]);
        // Many breaks pasted at once; a replace that drops several breaks.
        t.apply_para(0..0, &indent(3.0));
        t.replace_range(2..2, "a\nb\nc");
        assert_eq!(lefts(&t), [Some(3.0), Some(3.0), Some(3.0), None]);
        t.replace_range(1..7, "");
        assert_eq!(t.paragraph_count(), t.paras.len());
        // Clearing makes the paragraphs plain, and when all are plain nothing is stored.
        t.clear_para(0..t.text.len());
        assert!(t.paras.is_empty());
    }

    #[test]
    fn paragraph_values_are_tamed_and_the_list_always_fits() {
        let mut t = TextData {
            text: "a\nb".into(),
            paras: vec![
                ParaFormat {
                    left_indent: Some(f32::NAN),
                    space_before: Some(-5.0),
                    line_spacing: Some(99.0),
                    ..ParaFormat::default()
                };
                7
            ],
            ..TextData::default()
        };
        t.sanitize();
        assert_eq!(t.paras.len(), 2, "one per paragraph");
        assert_eq!(t.paras[0].left_indent, Some(0.0));
        assert_eq!(t.paras[0].space_before, Some(0.0));
        assert_eq!(t.paras[0].line_spacing, Some(4.0));
        let mut short = TextData {
            text: "a\nb\nc".into(),
            paras: vec![indent(1.0)],
            ..TextData::default()
        };
        short.sanitize();
        assert_eq!(short.paras.len(), 3);
    }

    #[test]
    fn tab_stops_drop_caps_and_marks_are_tamed_merged_and_removable() {
        let stop = |pos: f32, kind| TabStop { pos, kind };
        let t = TabStops::new(&[
            stop(300.0, TabKind::Right),
            stop(f32::NAN, TabKind::Left),
            stop(-5.0, TabKind::Left),
            stop(100.0, TabKind::Centre),
            stop(100.2, TabKind::Left),
        ]);
        assert_eq!(
            t.as_slice(),
            [stop(100.0, TabKind::Centre), stop(300.0, TabKind::Right)],
            "sorted, nonsense and doubles gone"
        );
        let many: Vec<TabStop> = (0..20)
            .map(|i| stop(i as f32 * 10.0, TabKind::Left))
            .collect();
        assert_eq!(TabStops::new(&many).as_slice().len(), MAX_TABS);
        assert!(TabStops::default().is_empty());

        let mut t = TextData {
            text: "Once upon\na time".into(),
            paras: vec![
                ParaFormat {
                    drop_cap: Some(DropCap {
                        lines: 99,
                        chars: 0,
                    }),
                    first_indent: Some(-30.0),
                    ..ParaFormat::default()
                },
                ParaFormat {
                    tabs: Some(TabStops::new(&[stop(50.0, TabKind::Decimal)])),
                    ..ParaFormat::default()
                },
            ],
            ..TextData::default()
        };
        t.sanitize();
        assert_eq!(t.paras[0].drop_cap, Some(DropCap { lines: 8, chars: 1 }));
        assert_eq!(
            t.paras[0].first_indent,
            Some(-30.0),
            "a hanging indent is allowed"
        );
        // Merging: a paragraph's own tabs replace the style's; an empty list means "default stops".
        let styled = ParaFormat {
            tabs: Some(TabStops::new(&[stop(80.0, TabKind::Left)])),
            ..ParaFormat::default()
        };
        let own = ParaFormat {
            tabs: Some(TabStops::default()),
            ..ParaFormat::default()
        };
        assert!(styled.merged(&own).tabs.expect("tabs").is_empty());
        t.remove_drop_cap(0..0);
        assert_eq!(t.paras[0].drop_cap, None);
        // Underline and strike-through merge like the other marks and are kept per part.
        let u = SpanStyle {
            underline: Some(true),
            ..SpanStyle::default()
        };
        let s = SpanStyle {
            strike: Some(true),
            ..SpanStyle::default()
        };
        let mut x = TextData {
            text: "abcdef".into(),
            ..TextData::default()
        };
        x.apply_style(0..4, &u);
        x.apply_style(2..6, &s);
        assert_eq!(x.style_at(1).underline, Some(true));
        assert_eq!(
            (x.style_at(3).underline, x.style_at(3).strike),
            (Some(true), Some(true))
        );
        assert_eq!(
            (x.style_at(5).underline, x.style_at(5).strike),
            (Some(false), Some(true))
        );
    }

    #[test]
    fn list_markers_count_nest_and_restart() {
        let item = |kind, level| ParaFormat {
            list: Some(ListFormat { kind, level }),
            ..ParaFormat::default()
        };
        let mut d = TextData {
            text: "a\nb\nc\nd\ne\nf\ng\nh\ni".into(),
            ..TextData::default()
        };
        d.paras = vec![
            item(ListKind::Decimal, 0),    // 1.
            item(ListKind::Decimal, 0),    // 2.
            item(ListKind::LowerAlpha, 1), //   a.
            item(ListKind::LowerAlpha, 1), //   b.
            item(ListKind::Decimal, 0),    // 3.  (the nested count starts again below)
            item(ListKind::LowerAlpha, 1), //   a.
            ParaFormat::default(),         // a break in the list
            item(ListKind::Decimal, 0),    // 1.
            item(ListKind::Bullet, 0),     // a bullet
        ];
        let m = d.list_markers();
        let got: Vec<String> = m.into_iter().map(|m| m.unwrap_or_default()).collect();
        assert_eq!(
            got,
            ["1.", "2.", "a.", "b.", "3.", "a.", "", "1.", "\u{2022}"]
        );
        assert_eq!(ListKind::LowerRoman.marker(4, 0), "iv.");
        assert_eq!(ListKind::UpperRoman.marker(1994, 0), "MCMXCIV.");
        assert_eq!(ListKind::UpperAlpha.marker(28, 0), "AB.");
        assert_eq!(
            ListKind::from_code(ListKind::UpperAlpha.code()),
            ListKind::UpperAlpha
        );
        // Taking the list off a paragraph.
        d.remove_list(0..0);
        assert!(d.para_format(0).list.is_none());
    }

    #[test]
    fn page_number_fields_become_numbers_and_keep_their_look() {
        let mut d = TextData {
            text: "Page {page} of {pages}".into(),
            ..TextData::default()
        };
        d.spans = vec![TextSpan {
            start: 5,
            end: 11,
            style: SpanStyle {
                bold: Some(true),
                ..Default::default()
            },
        }];
        assert!(d.has_fields());
        assert!(d.expand_fields("3", "12"));
        assert_eq!(d.text, "Page 3 of 12");
        assert!(!d.has_fields());
        assert_eq!(
            d.style_at(5).bold,
            Some(true),
            "the number is bold like the field"
        );
        assert_eq!(d.style_at(0).bold, Some(false));
        assert!(!d.expand_fields("4", "12"), "nothing left to change");
    }

    #[test]
    fn hostile_spans_are_tamed() {
        let mut t = TextData {
            text: "h\u{e5}llo wor\u{f8}ld".into(),
            spans: vec![
                TextSpan {
                    start: 5,
                    end: 2,
                    style: bold(),
                },
                TextSpan {
                    start: 2,
                    end: 400,
                    style: red(),
                },
                TextSpan {
                    start: 1,
                    end: 3,
                    style: SpanStyle {
                        size: Some(f32::NAN),
                        ..SpanStyle::default()
                    },
                },
                TextSpan {
                    start: 6,
                    end: 9,
                    style: SpanStyle::default(),
                },
            ],
            ..TextData::default()
        };
        t.sanitize();
        for w in t.spans.windows(2) {
            assert!(w[0].end <= w[1].start);
        }
        for s in &t.spans {
            assert!(s.start < s.end && s.end <= t.text.len());
            assert!(t.text.is_char_boundary(s.start) && t.text.is_char_boundary(s.end));
            assert!(!s.style.is_default());
        }
        // Removing a control character shifts bytes: the spans are dropped rather than left wrong.
        let mut c = TextData {
            text: "a\u{7}bc".into(),
            spans: vec![TextSpan {
                start: 2,
                end: 4,
                style: bold(),
            }],
            ..TextData::default()
        };
        c.sanitize();
        assert!(c.spans.is_empty());
    }

    use crate::history::{
        AddTextLayer, CropCanvas, DuplicateLayer, History, LayerCrop, RemoveLayer, SetText,
    };
    use crate::{Document, LayerKind, TiledImage};

    fn image(w: u32, h: u32, v: u8) -> TiledImage {
        let mut img = TiledImage::new(w, h);
        img.fill_rect(0, 0, w, h, [v, v, v, 255]);
        img
    }

    fn data(text: &str) -> TextData {
        TextData {
            text: text.into(),
            ..TextData::default()
        }
    }

    #[test]
    fn text_layers_add_edit_rasterise_with_undo() {
        let mut doc = Document::new(100, 50, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(AddTextLayer::new(
                "Title",
                None,
                data("Hello"),
                image(30, 10, 1),
            )),
            &mut doc,
        )
        .unwrap();
        let id = doc.roots()[0];
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Pixel);
        assert_eq!(doc.text(id).unwrap().text, "Hello");
        assert_eq!(doc.pixels(id).unwrap().pixel(0, 0), [1, 1, 1, 255]);
        assert!(
            doc.layer(id).unwrap().transform.is_identity(),
            "the old position is back"
        );

        h.execute(
            Box::new(SetText::edit(
                id,
                data("Bye"),
                image(20, 10, 2),
                crate::Transform::translate(5.0, 6.0),
            )),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.text(id).unwrap().text, "Bye");
        assert_eq!(doc.pixels(id).unwrap().width(), 20);
        assert_eq!(
            doc.layer(id).unwrap().transform,
            crate::Transform::translate(5.0, 6.0)
        );

        h.execute(Box::new(SetText::rasterise(id)), &mut doc)
            .unwrap();
        assert!(doc.text(id).is_none(), "now plain pixels");
        assert_eq!(
            doc.pixels(id).unwrap().pixel(0, 0),
            [2, 2, 2, 255],
            "pixels kept"
        );

        h.undo(&mut doc).unwrap();
        assert_eq!(doc.text(id).unwrap().text, "Bye");
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.text(id).unwrap().text, "Hello");
        assert_eq!(doc.pixels(id).unwrap().pixel(0, 0), [1, 1, 1, 255]);
        assert!(
            doc.layer(id).unwrap().transform.is_identity(),
            "the old position is back"
        );
        h.redo(&mut doc).unwrap();
        h.redo(&mut doc).unwrap();
        assert!(doc.text(id).is_none());
        h.undo(&mut doc).unwrap();
        h.undo(&mut doc).unwrap();
        h.undo(&mut doc).unwrap();
        assert!(
            doc.layer(id).is_none(),
            "the layer itself goes away on the last undo"
        );
        h.redo(&mut doc).unwrap();
        assert_eq!(
            doc.text(id).unwrap().text,
            "Hello",
            "and comes back with its text"
        );
    }

    #[test]
    fn text_follows_duplicates_and_removal_and_only_pixel_layers_hold_it() {
        let mut doc = Document::new(100, 50, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(AddTextLayer::new(
                "T",
                None,
                data("Copy me"),
                image(10, 10, 3),
            )),
            &mut doc,
        )
        .unwrap();
        let id = doc.roots()[0];
        h.execute(Box::new(DuplicateLayer::new(id)), &mut doc)
            .unwrap();
        let copy = *doc.roots().last().unwrap();
        assert_ne!(copy, id);
        assert_eq!(doc.text(copy), doc.text(id));
        h.execute(Box::new(RemoveLayer::new(id)), &mut doc).unwrap();
        assert!(doc.text(id).is_none());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.text(id).unwrap().text, "Copy me");

        let group = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        assert!(doc.replace_text(group, Some(data("no"))).is_err());
        assert!(doc.replace_text(LayerId(999), None).is_err());
    }

    use crate::LayerId;

    #[test]
    fn a_crop_turns_text_into_pixels_and_undo_brings_it_back() {
        let mut doc = Document::new(100, 50, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(AddTextLayer::new("T", None, data("Crop"), image(10, 10, 4))),
            &mut doc,
        )
        .unwrap();
        let id = doc.roots()[0];
        let cut = CropCanvas::new(
            (60, 30),
            vec![LayerCrop {
                id,
                transform: Some(crate::Transform::IDENTITY),
                pixels: Some(image(60, 30, 9)),
                mask: None,
            }],
        );
        h.execute(Box::new(cut), &mut doc).unwrap();
        assert!(
            doc.text(id).is_none(),
            "re-cut pixels are no longer the rendered text"
        );
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.text(id).unwrap().text, "Crop");
        assert_eq!(doc.pixels(id).unwrap().pixel(0, 0), [4, 4, 4, 255]);
    }
}
