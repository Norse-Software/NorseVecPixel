use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// The variables ($name) each message (and attribute) of a source uses, by id.
fn variables(src: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in src.lines() {
        let first = line.chars().next();
        if first.is_some_and(|c| c.is_ascii_alphabetic())
            && let Some((id, rest)) = line.split_once('=')
        {
            let id = id.trim().to_string();
            out.entry(id.clone()).or_default();
            current = Some(id);
            collect(rest, out.get_mut(current.as_deref().unwrap_or("")));
        } else if let Some(id) = &current {
            collect(line, out.get_mut(id));
        }
    }
    out
}

fn collect(text: &str, into: Option<&mut BTreeSet<String>>) {
    let Some(set) = into else { return };
    let mut rest = text;
    while let Some(p) = rest.find('$') {
        let name: String = rest[p + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if !name.is_empty() {
            set.insert(name);
        }
        rest = &rest[p + 1..];
    }
}

#[test]
fn every_language_file_parses_without_an_error() {
    for l in &LANGUAGES {
        assert!(
            parse_errors(l.code).is_empty(),
            "{}: {:?}",
            l.code,
            parse_errors(l.code)
        );
    }
}

#[test]
fn norwegian_has_every_message_of_english_with_the_same_variables_and_no_extras() {
    let en: BTreeSet<_> = message_ids("en-US").into_iter().collect();
    let nb: BTreeSet<_> = message_ids("nb").into_iter().collect();
    assert_eq!(
        en.difference(&nb).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "messages English has and Norwegian lacks"
    );
    assert_eq!(
        nb.difference(&en).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "messages Norwegian has and English lacks"
    );
    let (ve, vn) = (
        variables(source("en-US").unwrap()),
        variables(source("nb").unwrap()),
    );
    for (id, vars) in &ve {
        assert_eq!(Some(vars), vn.get(id), "variables of {id}");
    }
}

#[test]
fn a_thread_that_chose_nothing_speaks_english() {
    assert_eq!(current().code, "en-US");
    assert_eq!(tr("menu-file"), "File");
    assert!(!is_rtl());
}

#[test]
fn a_chosen_language_answers_and_a_missing_message_falls_back_to_english_then_the_id() {
    set_language("nb");
    assert_eq!(current().code, "nb");
    assert_eq!(tr("menu-file"), "Fil");
    assert_eq!(tr("persona-layout"), "Oppsett");
    assert_eq!(
        tr_attr("persona-pixel", "description"),
        "Mal, retusjer, merk og filtrer piksler."
    );
    // Not in any file: the id comes back, and it was noted.
    take_missing();
    assert_eq!(tr("no-such-message"), "no-such-message");
    assert_eq!(take_missing(), vec!["no-such-message".to_string()]);
    assert_eq!(
        tr_attr("menu-file", "tooltip"),
        "",
        "no attribute is nothing"
    );
    set_language("en-US");
}

#[test]
fn variables_and_plurals_follow_the_language() {
    set_language("en-US");
    assert_eq!(
        tr!("timeline-writing", done = 3, total = 40),
        "Writing frame 3 of 40"
    );
    assert_eq!(
        tr!("status-layers-too-large", count = 1),
        "1 layer is too large to show"
    );
    assert_eq!(
        tr!("status-layers-too-large", count = 5),
        "5 layers are too large to show"
    );
    set_language("nb");
    assert_eq!(
        tr!("timeline-writing", done = 3, total = 40),
        "Skriver bilde 3 av 40"
    );
    assert_eq!(
        tr!("status-layers-too-large", count = 1),
        "1 lag er for stort til \u{e5} vises"
    );
    assert_eq!(
        tr!("status-layers-too-large", count = 5),
        "5 lag er for store til \u{e5} vises"
    );
    assert_eq!(tr!("status-gpu", name = "Card X"), "GPU: Card X");
    set_language("en-US");
}

#[test]
fn no_message_is_wrapped_in_invisible_isolation_marks() {
    set_language("en-US");
    let t = tr!("status-gpu", name = "x");
    assert!(
        t.chars().all(|c| !matches!(c, '\u{2068}' | '\u{2069}')),
        "{t:?}"
    );
}

#[test]
fn numbers_dates_and_percentages_use_the_languages_separators() {
    set_language("en-US");
    assert_eq!(number(1234567.891, 1), "1,234,567.9");
    assert_eq!(number(-0.04, 1), "0.0", "no minus sign on a zero");
    assert_eq!(number(-12.5, 1), "-12.5");
    assert_eq!(integer(-1234), "-1,234");
    assert_eq!(percent(0.5), "50%");
    assert_eq!(date(2026, 12, 31), "12/31/2026");
    assert_eq!(number(f64::NAN, 2), "-");
    set_language("nb");
    assert_eq!(number(1234567.891, 1), "1\u{a0}234\u{a0}567,9");
    assert_eq!(integer(999), "999");
    assert_eq!(percent(0.5), "50\u{a0}%");
    assert_eq!(date(2026, 12, 31), "31.12.2026");
    set_language("en-US");
}

#[test]
fn requests_resolve_to_the_nearest_language() {
    assert_eq!(resolve("nb").code, "nb");
    assert_eq!(resolve("nb_NO.UTF-8").code, "nb");
    assert_eq!(resolve("no").code, "nb", "Norwegian is Bokm\u{e5}l");
    assert_eq!(resolve("nn-NO").code, "nb");
    assert_eq!(resolve("en-GB").code, "en-US");
    assert_eq!(resolve("de").code, "en-US", "nothing close = English");
    assert_eq!(resolve("de, nb").code, "nb", "the first one that exists");
    assert_eq!(resolve("qps-plocm").code, PSEUDO_CODE);
    assert_eq!(resolve("nonsense !!").code, "en-US");
    assert_eq!(
        resolve("").code,
        "en-US",
        "system detection is off in tests"
    );
    assert_eq!(resolve("auto").code, "en-US");
}

#[test]
fn the_pseudo_language_marks_every_translated_text_and_runs_right_to_left() {
    set_language(PSEUDO_CODE);
    assert!(is_rtl());
    let t = tr("menu-file");
    assert!(t.starts_with('[') && t.ends_with(']'), "{t}");
    assert_ne!(t, "File");
    assert!(tr!("timeline-writing", done = 1, total = 2).contains('\u{f8}'));
    set_language("en-US");
    assert!(!is_rtl());
}

#[test]
fn the_direction_setting_overrides_the_language() {
    set_language("en-US");
    set_direction(Direction::Rtl);
    assert!(is_rtl());
    set_language("nb");
    assert!(is_rtl(), "the setting survives a language change");
    set_direction(Direction::Ltr);
    set_language(PSEUDO_CODE);
    assert!(!is_rtl(), "forced left to right");
    set_direction(Direction::Auto);
    assert!(is_rtl());
    set_language("en-US");
    assert_eq!(Direction::parse("rtl"), Some(Direction::Rtl));
    assert_eq!(Direction::parse("sideways"), None);
}

#[test]
fn texts_without_variables_are_made_once_and_handed_out_again() {
    set_language("nb");
    let a = tr("menu-edit");
    let b = tr("menu-edit");
    assert!(
        std::ptr::eq(a, b),
        "the same string, nothing allocated per call"
    );
    set_language("en-US");
}

#[test]
fn a_different_thread_has_its_own_language() {
    set_language("nb");
    let other = std::thread::spawn(|| tr("menu-file")).join().unwrap_or("");
    assert_eq!(other, "File");
    assert_eq!(tr("menu-file"), "Fil");
    set_language("en-US");
}
