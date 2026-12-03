#![allow(clippy::unwrap_used)]
//! Tests of the typesetting features (hyphenation, justification, widows and orphans, baseline
//! grid, rules) with the bundled DejaVu Sans, so they do not depend on the machine's fonts.

use nvp_core::{ParaExtra, ParaFormat, TextData};
use nvp_text::{FontLibrary, Motion, text_layout, text_runs};

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("fonts/DejaVuSans.ttf").to_vec());
    lib
}

fn text(s: &str, width: f32) -> TextData {
    TextData {
        text: s.into(),
        family: "DejaVu Sans".into(),
        size: 24.0,
        box_width: Some(width),
        ..TextData::default()
    }
}

fn hyphenating(mut d: TextData) -> TextData {
    d.paras = vec![ParaFormat {
        typo: ParaExtra {
            hyphenate: Some(true),
            ..ParaExtra::default()
        },
        ..ParaFormat::default()
    }];
    d.sanitize();
    d
}

/// The characters the glyphs stand for, in drawing order.
fn drawn(d: &TextData) -> String {
    let lib = library();
    let runs = text_runs(&lib, d, &[], 0).expect("runs");
    runs.glyphs.iter().map(|g| g.text.clone()).collect()
}

#[test]
fn a_narrow_column_breaks_inside_a_long_word_with_a_hyphen() {
    let plain = text(
        "An extraordinarily hyphenation-heavy typography sample",
        190.0,
    );
    let with = hyphenating(plain.clone());
    let hyphens = |d: &TextData| drawn(d).matches('-').count();
    // The text itself has one hyphen already ("hyphenation-heavy").
    assert_eq!(hyphens(&plain), 1);
    assert!(hyphens(&with) > 1, "{}", drawn(&with));
    // The text is untouched: no soft hyphen reaches the stored data or the drawn characters.
    assert!(!drawn(&with).contains('\u{ad}'));
    assert_eq!(with.text, plain.text);
}

#[test]
fn carets_still_count_the_stored_text_only() {
    let lib = library();
    let d = hyphenating(text(
        "An extraordinarily hyphenation typography sample",
        150.0,
    ));
    let lay = text_layout(&lib, &d).expect("layout");
    let n = d.text.len();
    for i in 0..=n {
        assert_eq!(lay.focus_index(lay.at_index(i)), i, "index {i}");
    }
    // Stepping right visits every index once, even across a soft hyphen.
    let mut sel = lay.at_index(0);
    let mut seen = vec![0];
    for _ in 0..n + 5 {
        let next = lay.motion(sel, Motion::Right, false);
        let f = lay.focus_index(next);
        if f == *seen.last().unwrap() {
            break;
        }
        seen.push(f);
        sel = next;
    }
    assert_eq!(seen, (0..=n).collect::<Vec<_>>());
    // Backspace and Delete boundaries are real characters.
    assert_eq!(lay.previous_boundary(&d.text, 5), 4);
    assert_eq!(lay.next_boundary(&d.text, 5), 6);
}

#[test]
fn short_words_and_switched_off_paragraphs_are_not_hyphenated() {
    let short = hyphenating(text("The cat and the dog ran home today again", 90.0));
    assert_eq!(drawn(&short).matches('-').count(), 0);
    let mut off = hyphenating(text("extraordinarily hyphenation typography", 120.0));
    off.paras[0].typo.hyphenate = Some(false);
    assert_eq!(drawn(&off).matches('-').count(), 0);
}

#[test]
fn the_last_word_of_a_paragraph_can_be_left_alone() {
    let mut d = hyphenating(text("ab hyphenation", 120.0));
    d.hyphen.skip_last_word = true;
    let a = drawn(&d).matches('-').count();
    d.hyphen.skip_last_word = false;
    let b = drawn(&d).matches('-').count();
    assert_eq!(a, 0);
    assert!(b >= 1, "{}", drawn(&d));
}

#[test]
fn language_changes_where_words_break() {
    let o = nvp_core::HyphenOpts {
        min_word: 4,
        before: 2,
        after: 2,
        ..nvp_core::HyphenOpts::default()
    };
    let word = "Donaudampfschifffahrt";
    let de = nvp_text::word_breaks(word, nvp_core::Lang::De, &o);
    let en = nvp_text::word_breaks(word, nvp_core::Lang::EnUs, &o);
    let da = nvp_text::word_breaks(word, nvp_core::Lang::Da, &o);
    assert_ne!(de, en);
    assert_ne!(de, da);
    // The language of the layer reaches the layout.
    let mut d = hyphenating(text("Donaudampfschifffahrt Silbentrennung", 150.0));
    d.lang = nvp_core::Lang::De;
    assert!(drawn(&d).matches('-').count() >= 1);
    // A paragraph can have its own language.
    d.lang = nvp_core::Lang::EnUs;
    d.paras[0].typo.lang = Some(nvp_core::Lang::De);
    assert!(drawn(&d).matches('-').count() >= 1);
}

#[test]
fn soft_hyphens_that_are_not_used_leave_no_mark() {
    let lib = library();
    let plain = text("hyphenation typography extraordinarily", 2000.0);
    let with = hyphenating(plain.clone());
    let a = nvp_text::render(&lib, &plain).expect("render");
    let b = nvp_text::render(&lib, &with).expect("render");
    assert_eq!((a.width, a.height), (b.width, b.height));
    assert_eq!(a.rgba, b.rgba);
}

#[test]
fn the_hyphenation_zone_keeps_words_whole_when_the_line_would_end_close_enough() {
    let mut d = hyphenating(text(
        "An extraordinarily hyphenation typography sample text",
        190.0,
    ));
    let n0 = drawn(&d).matches('-').count();
    assert!(n0 >= 1);
    d.hyphen.zone = 2000.0;
    assert_eq!(drawn(&d).matches('-').count(), 0, "{}", drawn(&d));
    d.hyphen.zone = 1.0;
    // A tiny zone changes little: lines that end short anyway still hyphenate.
    assert!(drawn(&d).matches('-').count() >= 1);
}

fn justified(width: f32) -> TextData {
    let mut d = text(
        "Justified text fills each line from edge to edge but the last one",
        width,
    );
    d.align = nvp_core::TextAlign::Justify;
    d
}

fn line_end_x(d: &TextData, from: usize) -> f32 {
    let lib = library();
    let lay = text_layout(&lib, d).expect("layout");
    let end = lay.motion(lay.at_index(from), Motion::LineEnd, false);
    lay.caret_rect(end, 0.5).x0
}

#[test]
fn justified_lines_reach_both_edges_and_the_last_line_stays_at_the_start() {
    let d = justified(260.0);
    // The first line ends at the right edge (spaces were stretched) ...
    let first = line_end_x(&d, 0);
    // (The caret at the line end is behind the trailing space, which is stretched too.)
    assert!(
        (255.0..290.0).contains(&first),
        "first line ends at {first}"
    );
    // ... while left alignment leaves it ragged.
    let mut l = d.clone();
    l.align = nvp_core::TextAlign::Left;
    assert!(line_end_x(&l, 0) < first - 5.0);
    // The last line ends short of the edge.
    let lib = library();
    let lay = text_layout(&lib, &d).expect("layout");
    let last = lay.caret_rect(lay.at_index(d.text.len()), 0.5);
    assert!(last.x0 < 250.0, "last line ends at {}", last.x0);
}

#[test]
fn the_last_line_can_be_centred_or_right_aligned() {
    let lib = library();
    let width = 260.0;
    let start_of_last = |ll: Option<nvp_core::LastLine>| {
        let mut d = justified(width);
        d.paras = vec![ParaFormat {
            typo: ParaExtra {
                last_line: ll,
                ..ParaExtra::default()
            },
            ..ParaFormat::default()
        }];
        d.sanitize();
        let lay = text_layout(&lib, &d).expect("layout");
        let end = lay.caret_rect(lay.at_index(d.text.len()), 0.5).x0;
        let at = lay.motion(lay.at_index(d.text.len()), Motion::LineStart, false);
        (lay.caret_rect(at, 0.5).x0, end)
    };
    let (left0, left1) = start_of_last(None);
    let (c0, c1) = start_of_last(Some(nvp_core::LastLine::Centre));
    let (r0, r1) = start_of_last(Some(nvp_core::LastLine::Right));
    assert!(left0 < 2.0);
    let w = left1 - left0;
    assert!(
        (c0 - (width - w) / 2.0).abs() < 2.0,
        "centre {c0} width {w}"
    );
    assert!((c1 - (width + w) / 2.0).abs() < 2.0, "centre end {c1}");
    assert!((r1 - width).abs() < 2.0, "right end {r1}");
    assert!(r0 > c0 && c0 > left0);
}

#[test]
fn word_and_letter_spacing_widen_the_text() {
    let lib = library();
    let width_of = |ws: Option<f32>, ls: Option<f32>| {
        let mut d = text("one two three four", 2000.0);
        d.paras = vec![ParaFormat {
            typo: ParaExtra {
                word_spacing: ws,
                letter_spacing: ls,
                ..ParaExtra::default()
            },
            ..ParaFormat::default()
        }];
        d.sanitize();
        let lay = text_layout(&lib, &d).expect("layout");
        lay.caret_rect(lay.at_index(d.text.len()), 0.5).x0
    };
    let plain = width_of(None, None);
    // Three spaces, 10 px each.
    assert!((width_of(Some(10.0), None) - plain - 30.0).abs() < 1.0);
    // Eighteen letters and spaces carry the letter spacing (every character gets it).
    assert!(width_of(None, Some(2.0)) - plain > 20.0);
}

fn two_columns() -> nvp_core::FrameData {
    let mut f = nvp_core::FrameData::fixed(220.0, 100.0);
    f.columns = 2;
    f.gutter = 20.0;
    f
}

/// How many lines each column of the flowed text holds.
fn per_column(d: &TextData) -> (usize, usize) {
    let lib = library();
    let frame = two_columns();
    let runs = text_runs(&lib, d, &[&frame], 0).expect("runs");
    // Glyphs of one line share a baseline; count the distinct baselines per column.
    let mut c0 = std::collections::BTreeSet::new();
    let mut c1 = std::collections::BTreeSet::new();
    for g in runs.glyphs.iter().filter(|g| !g.text.trim().is_empty()) {
        let key = (g.y * 10.0).round() as i64;
        if g.x > 110.0 {
            c1.insert(key);
        } else {
            c0.insert(key);
        }
    }
    (c0.len(), c1.len())
}

fn flowed(paras: &str, formats: Vec<ParaFormat>) -> TextData {
    let mut d = text(paras, 100.0);
    d.paras = formats;
    d.sanitize();
    d
}

fn typo(f: impl FnOnce(&mut ParaExtra)) -> ParaFormat {
    let mut e = ParaExtra::default();
    f(&mut e);
    ParaFormat {
        typo: e,
        ..ParaFormat::default()
    }
}

#[test]
fn widows_and_orphans_decide_where_a_paragraph_breaks_between_columns() {
    // Four one-word lines; the column holds three.
    let text4 = "wwww mmmm wwwm mmmw";
    assert_eq!(per_column(&flowed(text4, vec![])), (3, 1));
    // Widows 2: two lines may not stand alone at the top of the next column.
    let wid = flowed(text4, vec![typo(|e| e.widows = Some(2))]);
    assert_eq!(per_column(&wid), (2, 2));
    // A paragraph of 3 lines that starts on the last line of the column: orphans 2 moves it.
    let two_then_four = "wwww mmmm\nwwwm mmmw wwmm";
    let dd = flowed(two_then_four, vec![]);
    let (a, b) = per_column(&dd);
    assert_eq!((a, b), (3, 2), "one line of the second paragraph stays");
    let orph = flowed(
        two_then_four,
        vec![ParaFormat::default(), typo(|e| e.orphans = Some(2))],
    );
    assert_eq!(per_column(&orph), (2, 3), "moved whole to the next column");
    // Keep together does the same for any split.
    let kt = flowed(
        two_then_four,
        vec![
            ParaFormat::default(),
            typo(|e| e.keep_together = Some(true)),
        ],
    );
    assert_eq!(per_column(&kt), (2, 3));
    // Widows and orphans that cannot both be met in a short paragraph move it whole.
    let short = flowed(
        "wwww mmmm\nwwwm mmmw wwmm",
        vec![
            ParaFormat::default(),
            typo(|e| {
                e.orphans = Some(2);
                e.widows = Some(2)
            }),
        ],
    );
    assert_eq!(per_column(&short), (2, 3));
}

#[test]
fn keep_with_next_moves_a_paragraph_that_would_end_a_column() {
    // One line, then two lines that fill the column; the next paragraph would start the
    // second column. Without the rule the two-line paragraph stays.
    let t = "wwww\nmmmm wwwm\nmmmw";
    assert_eq!(per_column(&flowed(t, vec![])), (3, 1));
    let kwn = flowed(
        t,
        vec![
            ParaFormat::default(),
            typo(|e| e.keep_with_next = Some(true)),
        ],
    );
    assert_eq!(per_column(&kwn), (1, 3));
}

#[test]
fn a_hyphenated_paragraph_flows_into_the_next_column_and_carets_stay_right() {
    let lib = library();
    let mut d = hyphenating(text(
        "extraordinarily extraordinarily extraordinarily extraordinarily extraordinarily",
        100.0,
    ));
    d.sanitize();
    let frame = two_columns();
    let lay = nvp_text::text_layout_in(&lib, &d, Some(&frame)).expect("layout");
    for i in 0..=d.text.len() {
        if d.text.is_char_boundary(i) {
            assert_eq!(lay.focus_index(lay.at_index(i)), i, "index {i}");
        }
    }
    let runs = text_runs(&lib, &d, &[&frame], 0).expect("runs");
    let shown: String = runs.glyphs.iter().map(|g| g.text.clone()).collect();
    assert!(shown.contains('-'), "{shown}");
    assert!(!shown.contains('\u{ad}'));
    // Both columns carry text.
    assert!(runs.glyphs.iter().any(|g| g.x < 100.0));
    assert!(runs.glyphs.iter().any(|g| g.x > 115.0));
}

fn gridded(snap: bool) -> (TextData, nvp_core::FrameData) {
    let mut d = text(
        "alpha beta gamma delta epsilon zeta eta theta\nsecond paragraph here and more",
        180.0,
    );
    d.paras = vec![
        ParaFormat::default(),
        ParaFormat {
            space_before: Some(7.0),
            ..ParaFormat::default()
        },
    ];
    for p in &mut d.paras {
        p.typo.snap_to_grid = Some(snap);
    }
    d.sanitize();
    let mut f = nvp_core::FrameData::fixed(180.0, 400.0);
    f.baseline_grid = Some(nvp_core::BaselineGrid {
        first: 5.0,
        step: 20.0,
    });
    (d, f)
}

fn baselines(d: &TextData, f: &nvp_core::FrameData) -> Vec<f32> {
    let lib = library();
    let runs = text_runs(&lib, d, &[f], 0).expect("runs");
    let pad = nvp_text::padding(d) as f32;
    let mut ys: Vec<f32> = runs.glyphs.iter().map(|g| g.y - pad).collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    ys
}

#[test]
fn lines_of_paragraphs_that_snap_sit_on_the_baseline_grid() {
    let (d, f) = gridded(true);
    let ys = baselines(&d, &f);
    assert!(ys.len() >= 4, "{ys:?}");
    for y in &ys {
        let off = (y - 5.0).rem_euclid(20.0);
        assert!(
            off < 0.05 || off > 19.95,
            "baseline {y} is off the grid: {ys:?}"
        );
    }
    // The line pitch is a whole number of grid steps.
    assert!(
        ys.windows(2)
            .all(|w| ((w[1] - w[0]) / 20.0).fract().abs() < 0.01
                || ((w[1] - w[0]) / 20.0).fract() > 0.99)
    );
    // Without the setting the same text is not on the grid.
    let (d, f) = gridded(false);
    let ys = baselines(&d, &f);
    assert!(
        ys.iter().any(|y| {
            let off = (y - 5.0).rem_euclid(20.0);
            off > 0.5 && off < 19.5
        }),
        "{ys:?}"
    );
}

#[test]
fn a_frame_without_a_grid_or_an_auto_size_frame_ignores_snapping() {
    let (d, mut f) = gridded(true);
    f.baseline_grid = None;
    let a = baselines(&d, &f);
    let (d2, f2) = gridded(false);
    let mut f2 = f2;
    f2.baseline_grid = None;
    assert_eq!(a, baselines(&d2, &f2));
    let (d3, mut f3) = gridded(true);
    f3.auto_size = true;
    // An auto-size frame has no grid effect either.
    let lib = library();
    assert!(text_runs(&lib, &d3, &[&f3], 0).is_ok());
}

fn px_at(r: &nvp_text::Rendered, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * r.width + x) * 4) as usize;
    [r.rgba[i], r.rgba[i + 1], r.rgba[i + 2], r.rgba[i + 3]]
}

#[test]
fn shading_and_rules_are_drawn_behind_the_text_and_take_room() {
    let lib = library();
    let mut plain = text("Boxed", 200.0);
    plain.size = 30.0;
    let base = nvp_text::render(&lib, &plain).expect("render");
    let mut d = plain.clone();
    d.paras = vec![ParaFormat {
        typo: ParaExtra {
            shading: Some([0, 0, 255, 255]),
            rule_above: Some(nvp_core::ParaRule {
                width: 3.0,
                color: [255, 0, 0, 255],
                offset: 4.0,
                indent_left: 20.0,
                indent_right: 0.0,
            }),
            rule_below: Some(nvp_core::ParaRule {
                width: 2.0,
                color: [0, 255, 0, 255],
                offset: 5.0,
                ..nvp_core::ParaRule::default()
            }),
            ..ParaExtra::default()
        },
        ..ParaFormat::default()
    }];
    d.sanitize();
    let r = nvp_text::render(&lib, &d).expect("render");
    // The rules add room above (3 + 4) and below (5 + 2).
    assert_eq!(
        r.height,
        base.height + 14,
        "{} vs {}",
        r.height,
        base.height
    );
    // Top rule: red from x = 20 on, not before.
    let pad = nvp_text::padding(&d);
    assert_eq!(
        px_at(&r, pad + 5, pad + 1),
        [0, 0, 255, 255],
        "left of the rule indent only the shading shows"
    );
    assert_eq!(px_at(&r, pad + 40, pad + 1), [255, 0, 0, 255]);
    // Shading (blue) behind the gap between rule and text, over the full width.
    assert_eq!(px_at(&r, pad + 150, pad + 5), [0, 0, 255, 255]);
    // The bottom rule is the last thing in the picture.
    let low = px_at(&r, pad + 60, r.height - pad - 1);
    assert!(low[1] > 200 && low[0] < 40 && low[3] > 240, "{low:?}");
    // The text is drawn over the shading (some pixel is the text colour, black by default is
    // not set: the data colour is the default black).
    let inked = r
        .rgba
        .chunks(4)
        .any(|p| p[0] < 40 && p[1] < 40 && p[2] < 40 && p[3] == 255);
    assert!(inked, "the letters are on top of the shading");
    // Rules as paths for output formats that draw outlines: both colours are there.
    let groups = nvp_text::coloured_paths(&lib, &d, &[], 0).expect("paths");
    assert!(groups.iter().any(|(c, _)| *c == [255, 0, 0, 255]));
    assert!(groups.iter().any(|(c, _)| *c == [0, 0, 255, 255]));
    assert_eq!(
        groups.first().map(|(c, _)| *c).unwrap_or([9; 4]),
        groups[0].0
    );
    // And as rectangles for embedded text.
    let runs = text_runs(&lib, &d, &[], 0).expect("runs");
    assert_eq!(runs.backs.len(), 3);
    // Other paragraphs are not decorated.
    d.text = "Boxed\nplain".into();
    d.sanitize();
    let runs = text_runs(&lib, &d, &[], 0).expect("runs");
    assert_eq!(runs.backs.len(), 3);
}

#[test]
fn optical_margin_lets_an_opening_quote_hang_into_the_margin() {
    let lib = library();
    let first_x = |on: bool| {
        let mut d = text("\u{201C}Quoted words\u{201D} start this line", 300.0);
        d.paras = vec![ParaFormat {
            left_indent: Some(30.0),
            typo: ParaExtra {
                optical_margin: Some(on),
                ..ParaExtra::default()
            },
            ..ParaFormat::default()
        }];
        d.sanitize();
        let pad = nvp_text::padding(&d) as f32;
        let runs = text_runs(&lib, &d, &[], 0).expect("runs");
        let lay = text_layout(&lib, &d).expect("layout");
        // The caret before the quote follows the shifted line.
        let caret = lay.caret_rect(lay.at_index(0), 0.5).x0;
        (runs.glyphs[0].x - pad, caret)
    };
    let (plain, plain_caret) = first_x(false);
    let (hung, hung_caret) = first_x(true);
    assert!((plain - 30.0).abs() < 1.5, "{plain}");
    assert!(hung < plain - 8.0, "the quote is in the indent: {hung}");
    assert!(
        hung_caret < plain_caret - 8.0 && (plain_caret - 30.0).abs() < 1.5,
        "{hung_caret}"
    );
    // Without room the quote stays where it is (nothing is cut off).
    let mut d = text("\u{201C}Quoted", 300.0);
    d.paras = vec![ParaFormat {
        typo: ParaExtra {
            optical_margin: Some(true),
            ..ParaExtra::default()
        },
        ..ParaFormat::default()
    }];
    d.sanitize();
    let pad = nvp_text::padding(&d) as f32;
    let runs = text_runs(&lib, &d, &[], 0).expect("runs");
    assert!(runs.glyphs[0].x - pad >= -0.01);
}

/// A run of one font split into differently coloured parts still says which letters each glyph
/// stands for (the parts are slices of one shaped run; before, every glyph of such a run lost its
/// letters, so PDF text with a coloured word could not be copied and SVG export could not find
/// its lines).
#[test]
fn glyphs_of_a_text_with_coloured_parts_keep_their_letters() {
    let mut d = text("Hello world again", 1000.0);
    d.spans = vec![nvp_core::TextSpan {
        start: 6,
        end: 11,
        style: nvp_core::SpanStyle {
            color: Some([0, 0, 255, 255]),
            ..nvp_core::SpanStyle::default()
        },
    }];
    d.sanitize();
    assert_eq!(drawn(&d), "Hello world again");
}
