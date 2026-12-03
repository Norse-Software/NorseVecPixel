//! Typography for agents: hyphenation, justification, widows and orphans, the baseline grid,
//! paragraph rules and shading, on text layers and on paragraph styles.

use nvp_core::{
    BaselineGrid, FrameData, HyphenOpts, Lang, LastLine, LayerId, ParaExtra, ParaFormat, ParaRule,
    SetText, TextAlign, TiledImage,
};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const POS: Ty = Ty::Int {
    min: 0,
    max: 10_000_000,
};
const PX: Ty = Ty::Num {
    min: -5000.0,
    max: 5000.0,
};
const LANGS: Ty = Ty::Enum(&["en-us", "de", "fr", "es", "nb", "nn", "da"]);
const LINES: Ty = Ty::Int { min: 1, max: 10 };

/// The settings shared by paragraphs and paragraph styles.
const EXTRA: [Param; 34] = [
    Param::opt(
        "align",
        Ty::Enum(&["left", "center", "right", "justify"]),
        "Alignment of the paragraph.",
    ),
    Param::opt(
        "last_line",
        Ty::Enum(&["left", "centre", "right", "justify"]),
        "How the last line of a justified paragraph is set; justify stretches it to both edges like the other lines.",
    ),
    Param::opt(
        "hyphenate",
        Ty::Bool,
        "Break long words at hyphenation points (patterns of the language).",
    ),
    Param::opt(
        "lang",
        LANGS,
        "Language of the paragraph (picks the hyphenation patterns).",
    ),
    Param::opt(
        "word_spacing",
        PX,
        "Extra space at every space between words, in pixels.",
    ),
    Param::opt(
        "word_spacing_min",
        PX,
        "Justified paragraphs: the narrowest extra word spacing a line may be set with, in pixels on top of the font's space (below word_spacing it lets lines take more words).",
    ),
    Param::opt(
        "word_spacing_max",
        PX,
        "Justified paragraphs: the widest extra word spacing, in pixels; a line that would need more stays short.",
    ),
    Param::opt(
        "letter_spacing",
        PX,
        "Extra space after every letter of the paragraph, in pixels.",
    ),
    Param::opt(
        "widows",
        LINES,
        "Lines that must follow a column or frame break at the top of the next one.",
    ),
    Param::opt(
        "orphans",
        LINES,
        "Lines that must stay at the bottom of a column or frame before a break.",
    ),
    Param::opt(
        "keep_together",
        Ty::Bool,
        "Never split the paragraph over two columns or frames.",
    ),
    Param::opt(
        "keep_with_next",
        Ty::Bool,
        "Keep the last line on the same column as the first line of the next paragraph.",
    ),
    Param::opt(
        "snap_to_grid",
        Ty::Bool,
        "Put the lines on the baseline grid of the frame (text_set_baseline_grid).",
    ),
    Param::opt(
        "optical_margin",
        Ty::Bool,
        "Let opening quotes, brackets and dashes at the start of a line hang into the margin (only as far as there is room left of the text).",
    ),
    Param::opt(
        "optical_right",
        Ty::Bool,
        "Let periods, commas, quotes and dashes at the end of a line hang into the right margin (justified and right-aligned paragraphs).",
    ),
    Param::opt(
        "shading",
        Ty::Color,
        "A colour behind the paragraph; a fully transparent colour removes it.",
    ),
    Param::opt(
        "rule_above_width",
        Ty::Num {
            min: 0.0,
            max: 200.0,
        },
        "Thickness of a line above the paragraph in pixels; 0 removes it.",
    ),
    Param::opt("rule_above_color", Ty::Color, "Colour of the line above."),
    Param::opt(
        "rule_above_offset",
        PX,
        "Distance of the line above from the first line, in pixels.",
    ),
    Param::opt(
        "rule_above_indent_left",
        Ty::Num {
            min: 0.0,
            max: 5000.0,
        },
        "Shorten the line above at the left by this much.",
    ),
    Param::opt(
        "rule_above_indent_right",
        Ty::Num {
            min: 0.0,
            max: 5000.0,
        },
        "Shorten the line above at the right by this much.",
    ),
    Param::opt(
        "rule_below_width",
        Ty::Num {
            min: 0.0,
            max: 200.0,
        },
        "Thickness of a line below the paragraph in pixels; 0 removes it.",
    ),
    Param::opt("rule_below_color", Ty::Color, "Colour of the line below."),
    Param::opt(
        "rule_below_offset",
        PX,
        "Distance of the line below from the last line, in pixels.",
    ),
    Param::opt(
        "rule_below_indent_left",
        Ty::Num {
            min: 0.0,
            max: 5000.0,
        },
        "Shorten the line below at the left by this much.",
    ),
    Param::opt(
        "rule_below_indent_right",
        Ty::Num {
            min: 0.0,
            max: 5000.0,
        },
        "Shorten the line below at the right by this much.",
    ),
    // The next six belong to the whole text, not to a paragraph; they are accepted here as a
    // shortcut (text_set_paragraph only; a style cannot carry them).
    Param::opt(
        "hyphen_min_word",
        Ty::Int { min: 4, max: 40 },
        "Shortest word that is hyphenated, in letters (setting of the whole text).",
    ),
    Param::opt(
        "hyphen_before",
        Ty::Int { min: 1, max: 10 },
        "Letters that stay before a hyphen (setting of the whole text).",
    ),
    Param::opt(
        "hyphen_after",
        Ty::Int { min: 1, max: 10 },
        "Letters that follow a hyphen (setting of the whole text).",
    ),
    Param::opt(
        "hyphen_skip_last_word",
        Ty::Bool,
        "Leave the last word of a paragraph alone (setting of the whole text).",
    ),
    Param::opt(
        "hyphen_zone",
        Ty::Num {
            min: 0.0,
            max: 2000.0,
        },
        "Hyphenation zone in pixels; 0 = always (setting of the whole text).",
    ),
    Param::opt(
        "text_lang",
        LANGS,
        "Language of the whole text, used by paragraphs without their own.",
    ),
    Param::opt(
        "keep_lines",
        Ty::Int { min: 1, max: 10 },
        "Shortcut: sets both widows and orphans.",
    ),
    Param::opt(
        "clear_rules",
        Ty::Bool,
        "Remove both rules and the shading of the paragraphs.",
    ),
];

macro_rules! cat {
    ($first:expr, $rest:expr) => {{
        const FIRST: &[Param] = &$first;
        const SECOND: &[Param] = &$rest;
        const N: usize = FIRST.len() + SECOND.len();
        const OUT: [Param; N] = {
            let mut out = [FIRST[0]; N];
            let mut i = 0;
            while i < FIRST.len() {
                out[i] = FIRST[i];
                i += 1;
            }
            let mut k = 0;
            while k < SECOND.len() {
                out[i] = SECOND[k];
                i += 1;
                k += 1;
            }
            out
        };
        &OUT as &[Param]
    }};
}

const PARAGRAPH: &[Param] = cat!(
    [
        Param::req("layer", Ty::Layer, "A text layer."),
        Param::opt("start", POS, "First letter of the range (default 0)."),
        Param::opt(
            "end",
            POS,
            "One past the last letter (default the end); every paragraph the range touches changes."
        ),
    ],
    EXTRA
);
const STYLE: &[Param] = cat!(
    [Param::req(
        "style",
        Ty::Int {
            min: 0,
            max: 100_000
        },
        "A paragraph style id from style_list."
    )],
    EXTRA
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "text_set_paragraph",
        group: Group::Edit,
        summary: "Set hyphenation, justification, widows and orphans, grid, rules and shading of paragraphs.",
        help: "Every paragraph that the range start..end (letters) touches gets the settings you \
               give; the rest of its settings stay. Hyphenation works on the language (lang, or \
               text_lang for the whole text); words are broken only where the patterns allow and \
               the options (hyphen_*) permit. widows/orphans/keep_* act where text flows from one \
               column or frame to the next. snap_to_grid puts lines on the frame's baseline grid \
               (text_set_baseline_grid). A rule width of 0 removes a rule.",
        params: PARAGRAPH,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_set_paragraph,
    },
    Spec {
        name: "style_set_typography",
        group: Group::Edit,
        summary: "Give a paragraph style hyphenation, justification, widows and orphans, grid, rules or shading.",
        help: "Same settings as text_set_paragraph, stored in the paragraph style so every \
               paragraph that follows it changes. Every text that follows the style is drawn again. \
               One undo step.",
        params: STYLE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: style_set_typography,
    },
    Spec {
        name: "text_set_baseline_grid",
        group: Group::Edit,
        summary: "Give a fixed text frame a baseline grid (or take it off).",
        help: "Paragraphs with snap_to_grid (text_set_paragraph) put their lines on it: the first \
               grid line is first pixels below the top of the text area, then every step pixels. \
               Auto-size frames have no grid effect. The grid is drawn over the canvas while \
               View > Baseline Grid is on.",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer."),
            Param::opt(
                "step",
                Ty::Num {
                    min: BaselineGrid::MIN_STEP as f64,
                    max: 2000.0,
                },
                "Distance between grid lines in pixels (default 20).",
            ),
            Param::opt(
                "first",
                Ty::Num {
                    min: 0.0,
                    max: 10_000.0,
                },
                "Distance of the first grid line from the top of the text area (default 0).",
            ),
            Param::opt("off", Ty::Bool, "true takes the grid off."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_set_baseline_grid,
    },
    Spec {
        name: "text_hyphenate_preview",
        group: Group::Read,
        summary: "Show where a word would be hyphenated.",
        help: "Returns the word with hyphens at the points the patterns of the language allow \
               (and the options permit), and the positions in letters. Nothing changes.",
        params: &[
            Param::req("word", Ty::Str, "One word."),
            Param::opt("lang", LANGS, "Language (default en-us)."),
            Param::opt(
                "min_word",
                Ty::Int { min: 4, max: 40 },
                "Shortest word that is hyphenated (default 6).",
            ),
            Param::opt(
                "before",
                Ty::Int { min: 1, max: 10 },
                "Letters before the hyphen (default 2).",
            ),
            Param::opt(
                "after",
                Ty::Int { min: 1, max: 10 },
                "Letters after the hyphen (default 3).",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: text_hyphenate_preview,
    },
];

fn lang_of(a: &Args, key: &str) -> Result<Option<Lang>, ApiError> {
    a.text(key)
        .map(|c| Lang::from_code(c).ok_or_else(|| ApiError::new(format!("unknown language {c}"))))
        .transpose()
}

fn rule_from(a: &Args, side: &str, old: Option<ParaRule>) -> Option<ParaRule> {
    let key = |s: &str| format!("rule_{side}_{s}");
    let any = ["width", "color", "offset", "indent_left", "indent_right"]
        .iter()
        .any(|s| a.has(&key(s)));
    if !any {
        return None;
    }
    let mut r = old.unwrap_or_default();
    if r.width <= 0.0 {
        r.width = ParaRule::default().width;
    }
    if let Some(v) = a.num(&key("width")) {
        r.width = v as f32;
    }
    if let Some(v) = a.color(&key("color")) {
        r.color = v;
    }
    if let Some(v) = a.num(&key("offset")) {
        r.offset = v as f32;
    }
    if let Some(v) = a.num(&key("indent_left")) {
        r.indent_left = v as f32;
    }
    if let Some(v) = a.num(&key("indent_right")) {
        r.indent_right = v as f32;
    }
    Some(r.tamed())
}

/// The change the arguments ask for.
fn change_from(a: &Args) -> Result<ParaFormat, ApiError> {
    let keep = a.int("keep_lines").map(|v| v as u8);
    let typo = ParaExtra {
        hyphenate: a.flag("hyphenate"),
        lang: lang_of(a, "lang")?,
        last_line: a.text("last_line").map(|t| match t {
            "centre" => LastLine::Centre,
            "right" => LastLine::Right,
            "justify" => LastLine::Justify,
            _ => LastLine::Left,
        }),
        word_spacing: a.num("word_spacing").map(|v| v as f32),
        word_spacing_min: a.num("word_spacing_min").map(|v| v as f32),
        word_spacing_max: a.num("word_spacing_max").map(|v| v as f32),
        letter_spacing: a.num("letter_spacing").map(|v| v as f32),
        widows: a.int("widows").map(|v| v as u8).or(keep),
        orphans: a.int("orphans").map(|v| v as u8).or(keep),
        keep_together: a.flag("keep_together"),
        keep_with_next: a.flag("keep_with_next"),
        snap_to_grid: a.flag("snap_to_grid"),
        rule_above: rule_from(a, "above", None)
            .or(a.flag("clear_rules").and_then(|c| c.then(off_rule))),
        rule_below: rule_from(a, "below", None)
            .or(a.flag("clear_rules").and_then(|c| c.then(off_rule))),
        shading: a.color("shading").or(a
            .flag("clear_rules")
            .and_then(|c| c.then_some([0, 0, 0, 0]))),
        optical_margin: a.flag("optical_margin"),
        optical_right: a.flag("optical_right"),
    };
    Ok(ParaFormat {
        align: a.text("align").map(|t| match t {
            "center" => TextAlign::Center,
            "right" => TextAlign::Right,
            "justify" => TextAlign::Justify,
            _ => TextAlign::Left,
        }),
        typo,
        ..ParaFormat::default()
    })
}

fn off_rule() -> ParaRule {
    ParaRule {
        width: 0.0,
        ..ParaRule::default()
    }
}

/// The options of the whole text the arguments set (`None` when none were given).
fn text_options(a: &Args, data: &mut nvp_core::TextData) -> Result<bool, ApiError> {
    let mut any = false;
    let h: &mut HyphenOpts = &mut data.hyphen;
    if let Some(v) = a.int("hyphen_min_word") {
        h.min_word = v as u8;
        any = true;
    }
    if let Some(v) = a.int("hyphen_before") {
        h.before = v as u8;
        any = true;
    }
    if let Some(v) = a.int("hyphen_after") {
        h.after = v as u8;
        any = true;
    }
    if let Some(v) = a.flag("hyphen_skip_last_word") {
        h.skip_last_word = v;
        any = true;
    }
    if let Some(v) = a.num("hyphen_zone") {
        h.zone = v as f32;
        any = true;
    }
    if let Some(l) = lang_of(a, "text_lang")? {
        data.lang = l;
        any = true;
    }
    data.hyphen = data.hyphen.tamed();
    Ok(any)
}

fn byte_of(text: &str, n: usize) -> usize {
    text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
}

fn text_set_paragraph(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let Some(mut data) = ui.doc.text(id).cloned() else {
        return Err(ApiError::new(format!("layer {} is not a text layer", id.0)));
    };
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    let letters = data.text.chars().count() as i64;
    let start = a.int("start").unwrap_or(0);
    let end = a.int("end").unwrap_or(letters);
    if start > end || end > letters {
        return Err(ApiError::new(format!(
            "the range must satisfy 0 <= start <= end <= {letters} (the text has {letters} letters)"
        )));
    }
    let range = byte_of(&data.text, start as usize)..byte_of(&data.text, end as usize);
    let change = change_from(a)?;
    let options = text_options(a, &mut data)?;
    if change.is_default() && !options {
        return Err(ApiError::new(
            "give at least one setting (hyphenate, align, widows, rule_above_width, snap_to_grid ...)",
        ));
    }
    data.apply_para(range, &change);
    data.sanitize();
    ui.api_run(|ui| ui.apply_text_data(id, data, "Typesetting"))?;
    Ok(Out::ok("set"))
}

fn style_set_typography(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let style = a.int("style").unwrap_or(0) as u32;
    let change = change_from(a)?;
    if change.is_default() {
        return Err(ApiError::new(
            "give at least one setting (hyphenate, align, widows, rule_above_width ...)",
        ));
    }
    let mut sheet = ui.doc.styles().clone();
    let Some(s) = sheet.paras.iter_mut().find(|s| s.id == style) else {
        return Err(ApiError::new(format!(
            "no paragraph style {style}; style_list shows them"
        )));
    };
    let style_id = s.id;
    s.format = s.format.merged(&ParaFormat {
        style: None,
        ..change
    });
    let _ = style_id;
    sheet.sanitize();
    ui.api_run(|ui| ui.commit_styles(sheet))?;
    Ok(Out::ok("set"))
}

fn text_set_baseline_grid(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id: LayerId = a.layer(ui, "layer")?;
    let (mut frame, data) = ui
        .doc
        .text_part(id)
        .ok_or_else(|| ApiError::new(format!("layer {} is not a text layer", id.0)))?;
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    frame.baseline_grid = if a.flag("off").unwrap_or(false) {
        None
    } else {
        let old = frame.baseline_grid.unwrap_or(BaselineGrid {
            first: 0.0,
            step: 20.0,
        });
        Some(
            BaselineGrid {
                first: a.num("first").map_or(old.first, |v| v as f32),
                step: a.num("step").map_or(old.step, |v| v as f32),
            }
            .tamed(),
        )
    };
    ui.api_run(|ui| ui.apply_text_frame(id, frame, data, "Baseline grid"))?;
    Ok(Out::ok("set"))
}

fn text_hyphenate_preview(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let word = a.text("word").unwrap_or("");
    let lang = lang_of(a, "lang")?.unwrap_or(Lang::EnUs);
    let mut o = HyphenOpts::default();
    if let Some(v) = a.int("min_word") {
        o.min_word = v as u8;
    }
    if let Some(v) = a.int("before") {
        o.before = v as u8;
    }
    if let Some(v) = a.int("after") {
        o.after = v as u8;
    }
    let o = o.tamed();
    let at = nvp_text::word_breaks(word, lang, &o);
    let mut shown = String::new();
    let mut letters = Vec::new();
    for (n, (i, c)) in word.char_indices().enumerate() {
        if at.contains(&i) {
            shown.push('-');
            letters.push(n);
        }
        shown.push(c);
    }
    Ok(Out::json(json!({"hyphenated": shown, "points": letters})))
}

impl Ui {
    /// Puts `frame` and `data` on a text layer, drawing the picture again, as one undo step.
    pub(crate) fn apply_text_frame(
        &mut self,
        id: LayerId,
        frame: FrameData,
        data: nvp_core::TextData,
        label: &'static str,
    ) {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let (Some(lib), Some(layer)) = (self.fonts.get(), self.doc.layer(id)) else {
            return;
        };
        let (mut chain, which) = self.doc.chain_frames(id);
        if let Some(f) = chain.get_mut(which) {
            f.baseline_grid = frame.baseline_grid;
        }
        let refs: Vec<&FrameData> = chain.iter().collect();
        let Ok(r) = nvp_text::render_chain(lib, &self.doc.rendered_text(id, &data), &refs, which)
        else {
            return;
        };
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let cmd = SetText::edit_framed(id, data, frame, img, layer.transform);
        self.exec_batch(label, vec![Box::new(cmd)]);
    }
}
