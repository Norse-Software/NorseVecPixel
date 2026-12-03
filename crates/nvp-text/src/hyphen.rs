//! Hyphenation with Liang's algorithm (the one TeX uses): a word is looked up in a list of
//! patterns such as `hy3ph`; the digits give every gap between letters a number, the highest
//! number among all patterns that match wins, and an odd number means "a hyphen may go here".
//!
//! The pattern data comes from the hyph-utf8 collection (crates/nvp-text/data/hyph, licences in
//! LICENSES.txt there and in the program's notices); the algorithm is implemented here from
//! Liang's thesis (Stanford, 1983).

use std::collections::HashMap;
use std::sync::OnceLock;

use nvp_core::{HyphenOpts, Lang};

struct Dict {
    /// Pattern letters (with `.` for a word edge) -> the numbers between them (one more than
    /// the letters).
    pats: HashMap<String, Vec<u8>>,
    longest: usize,
    /// Words that are hyphenated by hand: lower case word -> break positions in letters.
    words: HashMap<String, Vec<usize>>,
}

fn parse(pat: &str, hyp: &str) -> Dict {
    let mut pats = HashMap::new();
    let mut longest = 0;
    for line in pat.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut letters = String::new();
        let mut nums: Vec<u8> = vec![0];
        for c in line.chars() {
            if let Some(d) = c.to_digit(10) {
                if let Some(last) = nums.last_mut() {
                    *last = d as u8;
                }
            } else {
                letters.push(c);
                nums.push(0);
            }
        }
        longest = longest.max(letters.chars().count());
        pats.insert(letters, nums);
    }
    let mut words = HashMap::new();
    for line in hyp.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut word = String::new();
        let mut at = Vec::new();
        let mut n = 0;
        for c in line.chars() {
            if c == '-' {
                at.push(n);
            } else {
                word.push(c);
                n += 1;
            }
        }
        words.insert(word, at);
    }
    Dict {
        pats,
        longest,
        words,
    }
}

fn dict(lang: Lang) -> &'static Dict {
    static CELLS: [OnceLock<Dict>; 7] = [const { OnceLock::new() }; 7];
    let (i, pat, hyp) = match lang {
        Lang::EnUs => (
            0,
            include_str!("../data/hyph/en-us.pat"),
            include_str!("../data/hyph/en-us.hyp"),
        ),
        Lang::De => (1, include_str!("../data/hyph/de.pat"), ""),
        Lang::Fr => (2, include_str!("../data/hyph/fr.pat"), ""),
        Lang::Es => (3, include_str!("../data/hyph/es.pat"), ""),
        Lang::Nb => (
            4,
            include_str!("../data/hyph/nb.pat"),
            include_str!("../data/hyph/nb.hyp"),
        ),
        Lang::Nn => (
            5,
            include_str!("../data/hyph/nb.pat"),
            include_str!("../data/hyph/nn.hyp"),
        ),
        Lang::Da => (6, include_str!("../data/hyph/da.pat"), ""),
    };
    CELLS[i].get_or_init(|| parse(pat, hyp))
}

/// Where a hyphen may go in `word`, as the number of letters before it (so `[2, 6]` for
/// `hy-phen-ation` is `[2, 6]`), before the limits of the options are applied.
fn raw_points(word: &[char], d: &Dict) -> Vec<usize> {
    let n = word.len();
    let lower: Vec<char> = word
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let key: String = lower.iter().collect();
    if let Some(at) = d.words.get(&key) {
        return at.clone();
    }
    let mut w: Vec<char> = Vec::with_capacity(n + 2);
    w.push('.');
    w.extend(&lower);
    w.push('.');
    let mut levels = vec![0u8; w.len() + 1];
    let mut buf = String::new();
    for start in 0..w.len() {
        buf.clear();
        for &c in w.iter().take(start + d.longest).skip(start) {
            buf.push(c);
            if let Some(nums) = d.pats.get(&buf) {
                for (k, &v) in nums.iter().enumerate() {
                    if levels[start + k] < v {
                        levels[start + k] = v;
                    }
                }
            }
        }
    }
    // A hyphen before letter `i` (1..n) is the level at w index i + 1.
    (1..n).filter(|&i| levels[i + 1] % 2 == 1).collect()
}

/// The hyphenation points of one word as byte offsets into `word`.
pub fn word_breaks(word: &str, lang: Lang, o: &HyphenOpts) -> Vec<usize> {
    let chars: Vec<char> = word.chars().collect();
    let n = chars.len();
    if n < usize::from(o.min_word) || chars.iter().any(|c| !c.is_alphabetic()) {
        return Vec::new();
    }
    let (before, after) = (usize::from(o.before), usize::from(o.after));
    let offsets: Vec<usize> = word.char_indices().map(|(i, _)| i).collect();
    raw_points(&chars, dict(lang))
        .into_iter()
        .filter(|&i| i >= before && n - i >= after)
        .map(|i| offsets[i])
        .collect()
}

/// The hyphenation points of a stretch of text as byte offsets into `text`. With `skip_last`,
/// the last word is left alone (it ends the paragraph).
pub fn text_breaks(text: &str, lang: Lang, o: &HyphenOpts, skip_last: bool) -> Vec<usize> {
    // Words: runs of letters (a digit or underscore stuck to a word keeps it whole).
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if c.is_alphabetic() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take()
            && !(c.is_numeric() || c == '_' || c == '\u{ad}')
        {
            words.push((s, i));
        }
    }
    if let Some(s) = start {
        words.push((s, text.len()));
    }
    if skip_last {
        words.pop();
    }
    let mut out = Vec::new();
    for (s, e) in words {
        // A word right after a digit (`3rd`) is left alone too.
        if text[..s]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_numeric() || c == '_' || c == '\u{ad}')
        {
            continue;
        }
        out.extend(word_breaks(&text[s..e], lang, o).into_iter().map(|b| s + b));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(word: &str, lang: Lang) -> String {
        let o = HyphenOpts {
            min_word: 4,
            before: 2,
            after: 2,
            ..HyphenOpts::default()
        };
        let mut out = String::new();
        let at = word_breaks(word, lang, &o);
        for (i, c) in word.char_indices() {
            if at.contains(&i) {
                out.push('-');
            }
            out.push(c);
        }
        out
    }

    #[test]
    fn known_words_are_hyphenated_as_in_the_dictionaries() {
        assert_eq!(show("hyphenation", Lang::EnUs), "hy-phen-ation");
        assert_eq!(show("typography", Lang::EnUs), "ty-pog-ra-phy");
        assert_eq!(show("Silbentrennung", Lang::De), "Sil-ben-tren-nung");
        assert_eq!(show("Donaudampfschiff", Lang::De), "Do-nau-dampf-schiff");
        assert_eq!(show("skolebygning", Lang::Nb), "skole-byg-ning");
    }

    #[test]
    fn exceptions_win_over_patterns() {
        // From the en-us exception list.
        assert_eq!(show("associate", Lang::EnUs), "as-so-ciate");
        assert_eq!(show("present", Lang::EnUs), "present");
    }

    #[test]
    fn short_words_and_limits_are_respected() {
        let o = HyphenOpts::default();
        assert!(word_breaks("cat", Lang::EnUs, &o).is_empty());
        assert!(word_breaks("water", Lang::EnUs, &o).is_empty()); // under the 6-letter minimum
        let tight = HyphenOpts {
            min_word: 4,
            before: 4,
            after: 4,
            ..o
        };
        // "hy-phen-ation" has no point with four letters on both sides except phen|ation.
        let at = word_breaks("hyphenation", Lang::EnUs, &tight);
        assert_eq!(at, vec![6]);
        // Not a word: digits.
        assert!(word_breaks("hyphen4tion", Lang::EnUs, &o).is_empty());
    }

    #[test]
    fn text_scan_finds_words_and_can_leave_the_last_one() {
        let o = HyphenOpts {
            min_word: 6,
            before: 2,
            after: 2,
            ..HyphenOpts::default()
        };
        let t = "a hyphenation of typography";
        let all = text_breaks(t, Lang::EnUs, &o, false);
        assert!(all.iter().any(|&i| i > 2 && i < 15), "{all:?}");
        assert!(all.iter().any(|&i| i > 18), "{all:?}");
        let skip = text_breaks(t, Lang::EnUs, &o, true);
        assert!(skip.iter().all(|&i| i < 16), "{skip:?}");
        // A word stuck to a digit is not touched.
        assert!(text_breaks("typography2", Lang::EnUs, &o, false).is_empty());
        assert!(text_breaks("2typography", Lang::EnUs, &o, false).is_empty());
        for &i in &all {
            assert!(t.is_char_boundary(i));
        }
    }

    #[test]
    fn every_language_loads() {
        let o = HyphenOpts::default();
        for l in Lang::ALL {
            let _ = word_breaks("Konstantinopel", l, &o);
        }
    }
}
