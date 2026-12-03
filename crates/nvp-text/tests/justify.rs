#![allow(clippy::unwrap_used)]
//! Justification by hand: smallest and largest word spacing, a justified last line and
//! punctuation that hangs into the right margin (bundled DejaVu Sans, so the numbers do not
//! depend on the machine's fonts).

use nvp_core::{LastLine, ParaExtra, ParaFormat, TextAlign, TextData};
use nvp_text::{FontLibrary, Motion, text_layout, text_runs};
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};
use skrifa::raw::FontRef;

const FONT: &[u8] = include_bytes!("fonts/DejaVuSans.ttf");
const SIZE: f32 = 24.0;

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(FONT.to_vec());
    lib
}

fn text(s: &str, width: f32) -> TextData {
    TextData {
        text: s.into(),
        family: "DejaVu Sans".into(),
        size: SIZE,
        box_width: Some(width),
        ..TextData::default()
    }
}

/// The advance of a character in the test font at the test size.
fn adv(ch: char) -> f32 {
    let font = FontRef::new(FONT).unwrap();
    let gid = font.charmap().map(ch).unwrap();
    font.glyph_metrics(Size::new(SIZE), LocationRef::default())
        .advance_width(gid)
        .unwrap()
}

/// One drawn character: (character, left edge, right edge) in box coordinates.
type Glyph = (char, f32, f32);

/// The glyphs of every line, left to right, with the text padding taken away.
fn lines_of(d: &TextData) -> Vec<Vec<Glyph>> {
    let lib = library();
    let pad = nvp_text::padding(d) as f32;
    let runs = text_runs(&lib, d, &[], 0).expect("runs");
    let mut out: Vec<(f32, Vec<Glyph>)> = Vec::new();
    for g in &runs.glyphs {
        let Some(ch) = g.text.chars().next() else {
            continue;
        };
        let x = g.x - pad;
        let glyph = (ch, x, x + adv(ch));
        match out.iter_mut().find(|(y, _)| (*y - g.y).abs() < 1.0) {
            Some((_, l)) => l.push(glyph),
            None => out.push((g.y, vec![glyph])),
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter()
        .map(|(_, mut l)| {
            l.sort_by(|a, b| a.1.total_cmp(&b.1));
            l
        })
        .collect()
}

fn last_visible(l: &[Glyph]) -> Glyph {
    *l.iter().rev().find(|g| !g.0.is_whitespace()).unwrap()
}

/// Right edge of the last visible character of a line.
fn right_edge(l: &[Glyph]) -> f32 {
    last_visible(l).2
}

/// The gaps between words of a line (end of one word to the start of the next).
fn word_gaps(l: &[Glyph]) -> Vec<f32> {
    let words: Vec<&[Glyph]> = l
        .split(|g| g.0.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .map(|w| w[1][0].1 - w[0].last().unwrap().2)
        .collect()
}

fn justified(mut d: TextData, extra: ParaExtra) -> TextData {
    d.align = TextAlign::Justify;
    d.paras = vec![ParaFormat {
        typo: extra,
        ..ParaFormat::default()
    }];
    d.sanitize();
    d
}

const SAMPLE: &str = "Typesetting justified paragraphs well, with gentle gaps, needs a little \
                      care at every line end. Short words help, and so do long, patient, \
                      careful lines, until the very last words.";

fn natural_gap() -> f32 {
    let mut d = text("aa aa", 1000.0);
    d.align = TextAlign::Left;
    word_gaps(&lines_of(&d)[0])[0]
}

#[test]
fn a_justified_last_line_reaches_the_right_edge_too() {
    let width = 300.0;
    let plain = lines_of(&justified(text(SAMPLE, width), ParaExtra::default()));
    let all = lines_of(&justified(
        text(SAMPLE, width),
        ParaExtra {
            last_line: Some(LastLine::Justify),
            ..ParaExtra::default()
        },
    ));
    assert_eq!(plain.len(), all.len());
    let n = all.len();
    assert!(n >= 3);
    assert!(
        right_edge(&plain[n - 1]) < width - 20.0,
        "the last line stays short"
    );
    for (i, l) in all.iter().enumerate() {
        let e = right_edge(l);
        assert!((e - width).abs() < 1.5, "line {i} ends at {e}");
        assert!(l[0].1.abs() < 1.5, "line {i} starts at {}", l[0].1);
    }
}

#[test]
fn word_spacing_stays_inside_the_smallest_and_largest_values() {
    let width = 300.0;
    let natural = natural_gap();
    let lines = lines_of(&justified(
        text(SAMPLE, width),
        ParaExtra {
            word_spacing_min: Some(-3.0),
            word_spacing_max: Some(4.0),
            ..ParaExtra::default()
        },
    ));
    let n = lines.len();
    for (i, l) in lines.iter().enumerate() {
        let gaps = word_gaps(l);
        for g in &gaps {
            assert!(
                *g >= natural - 3.0 - 0.6 && *g <= natural + 4.0 + 0.6,
                "line {i}: gap {g} outside {}..{}",
                natural - 3.0,
                natural + 4.0
            );
        }
        // A line either reaches the edge or has stopped at the largest gap.
        let e = right_edge(l);
        assert!(e <= width + 0.6, "line {i} ends at {e}");
        if i + 1 < n && e < width - 1.5 {
            let widest = gaps.iter().cloned().fold(0.0, f32::max);
            assert!(
                widest > natural + 4.0 - 0.6,
                "line {i} stopped early: {gaps:?}"
            );
        }
    }
    // A tiny largest gap leaves lines short.
    let tight = lines_of(&justified(
        text(SAMPLE, width),
        ParaExtra {
            word_spacing_max: Some(0.5),
            ..ParaExtra::default()
        },
    ));
    let short = tight.iter().filter(|l| right_edge(l) < width - 8.0).count();
    assert!(short >= 2, "{short} short lines");
}

#[test]
fn a_smaller_minimum_lets_lines_take_more_words_and_squeezes_their_gaps() {
    let width = 300.0;
    let base = lines_of(&justified(text(SAMPLE, width), ParaExtra::default()));
    let squeezed = lines_of(&justified(
        text(SAMPLE, width),
        ParaExtra {
            word_spacing_min: Some(-5.0),
            ..ParaExtra::default()
        },
    ));
    assert!(squeezed.len() <= base.len());
    let n = squeezed.len();
    for (i, l) in squeezed.iter().enumerate().take(n - 1) {
        let e = right_edge(l);
        assert!((e - width).abs() < 1.5, "line {i} ends at {e}");
        for g in word_gaps(l) {
            assert!(g >= natural_gap() - 5.0 - 0.6, "line {i}: gap {g}");
        }
    }
    // Only the breaks differ, not the text.
    let flat = |ls: &[Vec<Glyph>]| -> String {
        ls.iter()
            .flatten()
            .map(|g| g.0)
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    assert_eq!(flat(&base), flat(&squeezed));
    // The last line is set with the wanted spacing, not the squeezed one.
    let natural = natural_gap();
    for g in word_gaps(&squeezed[n - 1]) {
        assert!((g - natural).abs() < 1.0, "last line gap {g} vs {natural}");
    }
}

#[test]
fn defaults_still_justify_like_parley_does() {
    // No new setting: the old path, lines end at the edge and the last line stays short.
    let width = 300.0;
    let lines = lines_of(&justified(text(SAMPLE, width), ParaExtra::default()));
    let n = lines.len();
    for l in lines.iter().take(n - 1) {
        assert!((right_edge(l) - width).abs() < 1.5);
    }
    assert!(right_edge(&lines[n - 1]) < width - 20.0);
}

#[test]
fn punctuation_hangs_into_the_right_margin_when_asked() {
    let width = 300.0;
    let mk = |on: bool| {
        justified(
            text(SAMPLE, width),
            ParaExtra {
                optical_right: Some(on),
                ..ParaExtra::default()
            },
        )
    };
    let (off, on) = (lines_of(&mk(false)), lines_of(&mk(true)));
    let mut hung = 0;
    for (i, l) in on.iter().enumerate().take(on.len() - 1) {
        let last = last_visible(l);
        if last.0 == ',' || last.0 == '.' {
            hung += 1;
            // All of the punctuation's width is in the margin.
            assert!(
                (last.1 - width).abs() < 2.0,
                "line {i}: {} .. {}",
                last.1,
                last.2
            );
            assert!(last.2 > width + 2.0);
        } else {
            assert!((last.2 - width).abs() < 1.5, "line {i} ends at {}", last.2);
        }
    }
    assert!(
        hung >= 1,
        "the sample needs a line that ends with punctuation"
    );
    for l in off.iter().take(off.len() - 1) {
        assert!((right_edge(l) - width).abs() < 1.5);
    }
}

#[test]
fn right_aligned_lines_hang_their_closing_punctuation_too() {
    let width = 300.0;
    let mk = |on: bool| {
        let mut d = justified(
            text(SAMPLE, width),
            ParaExtra {
                optical_right: Some(on),
                ..ParaExtra::default()
            },
        );
        d.paras[0].align = Some(TextAlign::Right);
        d
    };
    let (off, on) = (lines_of(&mk(false)), lines_of(&mk(true)));
    let mut moved = 0;
    for (a, b) in off.iter().zip(&on) {
        assert!((right_edge(a) - width).abs() < 1.5);
        let last = last_visible(b);
        if last.0 == ',' || last.0 == '.' {
            moved += 1;
            assert!(right_edge(b) > width + 2.0);
        } else {
            assert!((right_edge(b) - width).abs() < 1.5);
        }
    }
    assert!(moved >= 1);
}

#[test]
fn carets_and_clicks_follow_lines_that_are_stretched_by_hand() {
    let lib = library();
    let d = justified(
        text(SAMPLE, 300.0),
        ParaExtra {
            last_line: Some(LastLine::Justify),
            ..ParaExtra::default()
        },
    );
    let lay = text_layout(&lib, &d).expect("layout");
    let lines = lines_of(&d);
    // The caret before the last letter of the first line ("Typesetting justified") is next to
    // where that letter is drawn (the "fi" is one glyph, so count in the text).
    let at = lay.caret_rect(lay.at_index(20), 0.5).x0;
    let g = last_visible(&lines[0]);
    assert_eq!(g.0, 'd');
    assert!(
        (at - g.1).abs() < 1.5,
        "caret {at} but the letter starts at {}",
        g.1
    );
    // A click on the middle of a letter puts the caret next to that letter.
    for index in [3usize, 20, 40, 60, 90] {
        let a = lay.caret_rect(lay.at_index(index), 0.5);
        let b = lay.caret_rect(lay.at_index(index + 1), 0.5);
        if (a.y0 - b.y0).abs() > 1.0 {
            continue;
        }
        let hit = lay.at_point((a.x0 + b.x0) / 2.0 - 0.2, (a.y0 + a.y1) / 2.0);
        let got = lay.caret_rect(hit, 0.5).x0;
        assert!(
            (got - a.x0).abs() < 1.0 || (got - b.x0).abs() < 1.0,
            "index {index}: caret {got} not at {} or {}",
            a.x0,
            b.x0
        );
    }
    // Line end motion works on the stretched line.
    let end = lay.motion(lay.at_index(0), Motion::LineEnd, false);
    let x = lay.caret_rect(end, 0.5).x0;
    assert!(x > 280.0, "{x}");
}

fn hang_sample(max: Option<f32>) -> Vec<Vec<Glyph>> {
    lines_of(&justified(
        text(SAMPLE, 300.0),
        ParaExtra {
            optical_right: Some(true),
            word_spacing_max: max,
            ..ParaExtra::default()
        },
    ))
}

#[test]
fn the_right_hang_survives_a_largest_word_spacing_that_still_lets_lines_fill() {
    let width = 300.0;
    let (free, capped) = (hang_sample(None), hang_sample(Some(natural_gap() * 3.0)));
    for l in capped.iter().take(capped.len() - 1) {
        let last = last_visible(l);
        let reach = if last.0 == ',' || last.0 == '.' {
            last.1
        } else {
            last.2
        };
        // Every line either fills the box (punctuation hanging outside) or, when the cap
        // stops it, falls short; it never runs past the box edge.
        assert!(reach <= width + 1.5, "{} {} {}", last.0, last.1, last.2);
    }
    // The lines that end in punctuation and still fill hang it exactly as without the cap.
    let hung = |ls: &[Vec<Glyph>]| {
        ls.iter()
            .take(ls.len() - 1)
            .filter(|l| {
                let g = last_visible(l);
                (g.0 == ',' || g.0 == '.') && (g.1 - width).abs() < 2.0 && g.2 > width + 2.0
            })
            .count()
    };
    assert!(hung(&free) >= 1);
    assert!(hung(&capped) >= 1, "the cap took the hang away");
}

#[test]
fn a_largest_word_spacing_under_the_natural_gap_cannot_stretch_so_lines_stay_short() {
    // The largest value never goes below the wanted gap, so the lines get no extra room at
    // all and are ragged: a comma that then ends before the box edge is not a lost hang.
    let width = 300.0;
    let lines = hang_sample(Some(4.0));
    let short = lines
        .iter()
        .take(lines.len() - 1)
        .filter(|l| right_edge(l) < width - 2.0)
        .count();
    assert!(short >= 1, "expected ragged lines");
}
