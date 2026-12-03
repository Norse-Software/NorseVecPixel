//! Typesetting settings of a paragraph beyond the basic ones in `ParaFormat`: hyphenation and
//! language, justification, widows and orphans, the baseline grid, rules and shading, optical
//! margins. They live in one small `Copy` struct (`ParaExtra`, field `ParaFormat::typo`) so a
//! paragraph style carries them like every other paragraph setting. `None` keeps the layer's
//! (or the style's) value.

/// The language of a text, which picks the hyphenation patterns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    EnUs,
    De,
    Fr,
    Es,
    /// Norwegian Bokmal.
    Nb,
    /// Norwegian Nynorsk.
    Nn,
    Da,
}

impl Lang {
    pub const ALL: [Lang; 7] = [
        Lang::EnUs,
        Lang::De,
        Lang::Fr,
        Lang::Es,
        Lang::Nb,
        Lang::Nn,
        Lang::Da,
    ];

    /// The code that is saved and used by agents (`en-us`, `de`, `nb` ...).
    pub fn code(self) -> &'static str {
        match self {
            Lang::EnUs => "en-us",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Nb => "nb",
            Lang::Nn => "nn",
            Lang::Da => "da",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        let c = code.trim().to_ascii_lowercase().replace('_', "-");
        Lang::ALL
            .into_iter()
            .find(|l| l.code() == c)
            .or(match c.as_str() {
                "en" | "en-gb" | "en-ca" => Some(Lang::EnUs),
                "de-de" | "de-at" | "de-ch" => Some(Lang::De),
                "fr-fr" | "fr-ca" => Some(Lang::Fr),
                "es-es" | "es-mx" => Some(Lang::Es),
                "no" | "nb-no" => Some(Lang::Nb),
                "nn-no" => Some(Lang::Nn),
                "da-dk" => Some(Lang::Da),
                _ => None,
            })
    }

    /// What people read in a menu.
    pub fn label(self) -> &'static str {
        match self {
            Lang::EnUs => "English",
            Lang::De => "German",
            Lang::Fr => "French",
            Lang::Es => "Spanish",
            Lang::Nb => "Norwegian (Bokmal)",
            Lang::Nn => "Norwegian (Nynorsk)",
            Lang::Da => "Danish",
        }
    }
}

/// How words are hyphenated in a whole text (the per-paragraph switch is `ParaExtra::hyphenate`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HyphenOpts {
    /// Shortest word that is hyphenated, in letters.
    pub min_word: u8,
    /// Letters that must stay before the hyphen.
    pub before: u8,
    /// Letters that must follow the hyphen.
    pub after: u8,
    /// Leave the last word of a paragraph alone.
    pub skip_last_word: bool,
    /// Hyphenation zone in pixels: a word is only hyphenated when breaking before it would leave
    /// a gap wider than this at the end of the line. 0 = always.
    pub zone: f32,
}

impl Default for HyphenOpts {
    fn default() -> Self {
        Self {
            min_word: 6,
            before: 2,
            after: 3,
            skip_last_word: true,
            zone: 0.0,
        }
    }
}

impl HyphenOpts {
    pub fn tamed(mut self) -> Self {
        self.min_word = self.min_word.clamp(4, 40);
        self.before = self.before.clamp(1, 10);
        self.after = self.after.clamp(1, 10);
        self.zone = if self.zone.is_finite() {
            self.zone.clamp(0.0, 2000.0)
        } else {
            0.0
        };
        self
    }
}

/// How the last line of a justified paragraph is set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LastLine {
    #[default]
    Left,
    Centre,
    Right,
    /// Stretched to both edges like every other line ("justify all").
    Justify,
}

impl LastLine {
    pub fn code(self) -> u8 {
        match self {
            LastLine::Left => 0,
            LastLine::Centre => 1,
            LastLine::Right => 2,
            LastLine::Justify => 3,
        }
    }

    pub fn from_code(c: u8) -> Self {
        match c {
            1 => LastLine::Centre,
            2 => LastLine::Right,
            3 => LastLine::Justify,
            _ => LastLine::Left,
        }
    }
}

/// A line above or below a paragraph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParaRule {
    /// Thickness in pixels; 0 = no rule.
    pub width: f32,
    /// sRGB colour with alpha.
    pub color: [u8; 4],
    /// Distance from the paragraph's text (above: up from the first line; below: down from the
    /// last line), in pixels.
    pub offset: f32,
    /// Shortening of the line at the left and right, in pixels.
    pub indent_left: f32,
    pub indent_right: f32,
}

impl Default for ParaRule {
    fn default() -> Self {
        Self {
            width: 1.0,
            color: [0, 0, 0, 255],
            offset: 4.0,
            indent_left: 0.0,
            indent_right: 0.0,
        }
    }
}

impl ParaRule {
    /// Everything times `k` (a view at another scale).
    pub fn scale(&mut self, k: f32) {
        self.width *= k;
        self.offset *= k;
        self.indent_left *= k;
        self.indent_right *= k;
    }

    pub fn tamed(mut self) -> Self {
        let f = |v: f32, lo: f32, hi: f32, d: f32| {
            if v.is_finite() { v.clamp(lo, hi) } else { d }
        };
        // A width of 0 is an explicit "no rule" (a paragraph that switches off a style's rule).
        self.width = if self.width <= 0.0 {
            0.0
        } else {
            f(self.width, 0.25, 200.0, 1.0)
        };
        self.offset = f(self.offset, -500.0, 500.0, 4.0);
        self.indent_left = f(self.indent_left, 0.0, 5000.0, 0.0);
        self.indent_right = f(self.indent_right, 0.0, 5000.0, 0.0);
        self
    }
}

/// The typesetting settings of one paragraph (all `None`: nothing set).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParaExtra {
    /// Break long words at hyphenation points.
    pub hyphenate: Option<bool>,
    /// Language of the paragraph (hyphenation patterns); the layer's when `None`.
    pub lang: Option<Lang>,
    /// How the last line is set when the paragraph is justified.
    pub last_line: Option<LastLine>,
    /// Extra space added to every space between words, in pixels (may be negative).
    pub word_spacing: Option<f32>,
    /// Extra space after every letter, in pixels, on top of the layer's letter spacing.
    pub letter_spacing: Option<f32>,
    /// The paragraph keeps at least this many lines at the top of a column or frame when it
    /// continues from the one before (widows).
    pub widows: Option<u8>,
    /// ... and this many at the bottom before it goes on in the next one (orphans).
    pub orphans: Option<u8>,
    /// Never split the paragraph over two columns or frames.
    pub keep_together: Option<bool>,
    /// Keep the last line of this paragraph on the same column as the first of the next.
    pub keep_with_next: Option<bool>,
    /// Lines sit on the frame's baseline grid.
    pub snap_to_grid: Option<bool>,
    pub rule_above: Option<ParaRule>,
    pub rule_below: Option<ParaRule>,
    /// A colour behind the paragraph (straight sRGB with alpha; alpha 0 = none).
    pub shading: Option<[u8; 4]>,
    /// Let punctuation at the line starts hang a little into the left margin.
    pub optical_margin: Option<bool>,
    /// Let punctuation at the line ends hang into the right margin (justified and right-aligned
    /// text).
    pub optical_right: Option<bool>,
    /// Justified text: the narrowest extra word spacing a line may be set with, in pixels on top
    /// of the font's space (like `word_spacing`; below `word_spacing` it lets lines take more
    /// words). `None` = `word_spacing`.
    pub word_spacing_min: Option<f32>,
    /// ... and the widest. A line that would need more stays short. `None` = no limit.
    pub word_spacing_max: Option<f32>,
}

impl ParaExtra {
    pub fn is_default(&self) -> bool {
        *self == ParaExtra::default()
    }

    /// `self` with every value `over` sets replaced.
    pub fn merged(&self, over: &ParaExtra) -> ParaExtra {
        ParaExtra {
            hyphenate: over.hyphenate.or(self.hyphenate),
            lang: over.lang.or(self.lang),
            last_line: over.last_line.or(self.last_line),
            word_spacing: over.word_spacing.or(self.word_spacing),
            letter_spacing: over.letter_spacing.or(self.letter_spacing),
            widows: over.widows.or(self.widows),
            orphans: over.orphans.or(self.orphans),
            keep_together: over.keep_together.or(self.keep_together),
            keep_with_next: over.keep_with_next.or(self.keep_with_next),
            snap_to_grid: over.snap_to_grid.or(self.snap_to_grid),
            rule_above: over.rule_above.or(self.rule_above),
            rule_below: over.rule_below.or(self.rule_below),
            shading: over.shading.or(self.shading),
            optical_margin: over.optical_margin.or(self.optical_margin),
            optical_right: over.optical_right.or(self.optical_right),
            word_spacing_min: over.word_spacing_min.or(self.word_spacing_min),
            word_spacing_max: over.word_spacing_max.or(self.word_spacing_max),
        }
    }

    /// Every length times `k` (a view at another scale).
    pub fn scale(&mut self, k: f32) {
        for v in [
            &mut self.word_spacing,
            &mut self.letter_spacing,
            &mut self.word_spacing_min,
            &mut self.word_spacing_max,
        ]
        .into_iter()
        .flatten()
        {
            *v *= k;
        }
        for r in [&mut self.rule_above, &mut self.rule_below]
            .into_iter()
            .flatten()
        {
            r.scale(k);
        }
    }

    /// Brings every value into range.
    pub fn tame(&mut self) {
        let f = |v: &mut Option<f32>| {
            if let Some(x) = v {
                *x = if x.is_finite() {
                    x.clamp(-200.0, 200.0)
                } else {
                    0.0
                };
            }
        };
        f(&mut self.word_spacing);
        f(&mut self.letter_spacing);
        f(&mut self.word_spacing_min);
        f(&mut self.word_spacing_max);
        for n in [&mut self.widows, &mut self.orphans].into_iter().flatten() {
            *n = (*n).clamp(1, 10);
        }
        self.rule_above = self.rule_above.map(ParaRule::tamed);
        self.rule_below = self.rule_below.map(ParaRule::tamed);
    }
}

/// Lines of a frame snap to a grid of this step, the first line at `first`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BaselineGrid {
    /// Distance of the first grid line from the top of the frame's text area, in pixels.
    pub first: f32,
    /// Distance between grid lines, in pixels.
    pub step: f32,
}

impl BaselineGrid {
    pub const MIN_STEP: f32 = 2.0;

    /// Both distances times `k` (a view at another scale).
    pub fn scaled(self, k: f32) -> Self {
        Self {
            first: self.first * k,
            step: self.step * k,
        }
    }

    pub fn tamed(mut self) -> Self {
        self.first = if self.first.is_finite() {
            self.first.clamp(0.0, 10_000.0)
        } else {
            0.0
        };
        self.step = if self.step.is_finite() {
            self.step.clamp(Self::MIN_STEP, 2000.0)
        } else {
            12.0
        };
        self
    }

    /// The first grid line at or below `y`.
    pub fn snap_down(&self, y: f32) -> f32 {
        if y <= self.first {
            return self.first;
        }
        let n = ((y - self.first) / self.step - 1.0e-4).ceil();
        self.first + n * self.step
    }
}
