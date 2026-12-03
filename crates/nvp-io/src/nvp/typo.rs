//! How the typesetting settings of a paragraph (`nvp_core::ParaExtra`), the hyphenation options
//! and the baseline grid are stored in a `.nvp` file. Every field is optional, so older files
//! (without them) load and newer files keep loading in older programs that skip them.

use nvp_core::{BaselineGrid, HyphenOpts, Lang, LastLine, ParaExtra, ParaRule};
use serde::{Deserialize, Serialize};

/// A rule above or below a paragraph: width, colour, offset, indent left, indent right.
type RuleRec = (f32, [u8; 4], f32, f32, f32);

fn rule_rec(r: &Option<ParaRule>) -> Option<RuleRec> {
    r.map(|r| (r.width, r.color, r.offset, r.indent_left, r.indent_right))
}

fn rule_from(r: &Option<RuleRec>) -> Option<ParaRule> {
    r.map(|(width, color, offset, indent_left, indent_right)| {
        ParaRule {
            width,
            color,
            offset,
            indent_left,
            indent_right,
        }
        .tamed()
    })
}

/// The typesetting settings of one paragraph or paragraph style.
#[derive(Serialize, Deserialize, Default, Clone)]
pub(super) struct TypoRec {
    #[serde(default)]
    hyphenate: Option<bool>,
    /// Language code (`en-us`, `de` ...).
    #[serde(default)]
    lang: Option<String>,
    /// 0 left, 1 centre, 2 right, 3 justify.
    #[serde(default)]
    last_line: Option<u8>,
    #[serde(default)]
    word_spacing: Option<f32>,
    #[serde(default)]
    letter_spacing: Option<f32>,
    #[serde(default)]
    widows: Option<u8>,
    #[serde(default)]
    orphans: Option<u8>,
    #[serde(default)]
    keep_together: Option<bool>,
    #[serde(default)]
    keep_with_next: Option<bool>,
    #[serde(default)]
    snap_to_grid: Option<bool>,
    #[serde(default)]
    rule_above: Option<RuleRec>,
    #[serde(default)]
    rule_below: Option<RuleRec>,
    #[serde(default)]
    shading: Option<[u8; 4]>,
    #[serde(default)]
    optical_margin: Option<bool>,
    #[serde(default)]
    optical_right: Option<bool>,
    #[serde(default)]
    word_spacing_min: Option<f32>,
    #[serde(default)]
    word_spacing_max: Option<f32>,
}

impl TypoRec {
    /// `None` when nothing is set (so plain paragraphs add nothing to the file).
    pub(super) fn of(e: &ParaExtra) -> Option<Self> {
        if e.is_default() {
            return None;
        }
        Some(Self {
            hyphenate: e.hyphenate,
            lang: e.lang.map(|l| l.code().to_string()),
            last_line: e.last_line.map(LastLine::code),
            word_spacing: e.word_spacing,
            letter_spacing: e.letter_spacing,
            widows: e.widows,
            orphans: e.orphans,
            keep_together: e.keep_together,
            keep_with_next: e.keep_with_next,
            snap_to_grid: e.snap_to_grid,
            rule_above: rule_rec(&e.rule_above),
            rule_below: rule_rec(&e.rule_below),
            shading: e.shading,
            optical_margin: e.optical_margin,
            optical_right: e.optical_right,
            word_spacing_min: e.word_spacing_min,
            word_spacing_max: e.word_spacing_max,
        })
    }

    /// Back to the settings; the caller's `sanitize` makes them safe, but numbers are tamed here
    /// too so a damaged value never leaves this function.
    pub(super) fn to_extra(&self) -> ParaExtra {
        let mut e = ParaExtra {
            hyphenate: self.hyphenate,
            lang: self.lang.as_deref().and_then(Lang::from_code),
            last_line: self.last_line.map(LastLine::from_code),
            word_spacing: self.word_spacing,
            letter_spacing: self.letter_spacing,
            widows: self.widows,
            orphans: self.orphans,
            keep_together: self.keep_together,
            keep_with_next: self.keep_with_next,
            snap_to_grid: self.snap_to_grid,
            rule_above: rule_from(&self.rule_above),
            rule_below: rule_from(&self.rule_below),
            shading: self.shading,
            optical_margin: self.optical_margin,
            optical_right: self.optical_right,
            word_spacing_min: self.word_spacing_min,
            word_spacing_max: self.word_spacing_max,
        };
        e.tame();
        e
    }
}

/// Min word, before, after, skip last word, zone.
pub(super) type HyphenRec = (u8, u8, u8, bool, f32);

pub(super) fn hyphen_rec(h: &HyphenOpts) -> Option<HyphenRec> {
    (*h != HyphenOpts::default()).then_some((
        h.min_word,
        h.before,
        h.after,
        h.skip_last_word,
        h.zone,
    ))
}

pub(super) fn hyphen_from(h: &Option<HyphenRec>) -> HyphenOpts {
    h.map_or_else(
        HyphenOpts::default,
        |(min_word, before, after, skip_last_word, zone)| {
            HyphenOpts {
                min_word,
                before,
                after,
                skip_last_word,
                zone,
            }
            .tamed()
        },
    )
}

pub(super) fn grid_rec(g: &Option<BaselineGrid>) -> Option<(f32, f32)> {
    g.map(|g| (g.first, g.step))
}

pub(super) fn grid_from(g: &Option<(f32, f32)>) -> Option<BaselineGrid> {
    g.map(|(first, step)| BaselineGrid { first, step }.tamed())
}
