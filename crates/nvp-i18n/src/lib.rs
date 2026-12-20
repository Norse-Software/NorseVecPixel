//! Interface localisation for Norse Vecpixel.
//!
//! Text lives in Fluent files (`assets/lang/<code>.ftl`, English is the source) and is looked up
//! by message id: `tr!("menu-file")`, `tr!("status-layers", count = 3)`. A language that lacks a
//! message falls back to English, and English falls back to the id itself, so an unfinished
//! translation never leaves a hole in the interface.
//!
//! The active language is kept per THREAD (the interface thread sets it from the settings), so
//! tests that use different languages cannot disturb each other and a thread that never chose one
//! shows English. Text made on worker threads is English for now.
//!
//! Beside messages the crate has small number and date formats (`number`, `date`, `percent`) and
//! the text direction (`is_rtl`) that the layout code reads to mirror the interface. See
//! `docs/LOCALISATION.md`.

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use unic_langid::LanguageIdentifier;

/// The language everything falls back to, and the source of every message.
pub const DEFAULT_CODE: &str = "en-US";
/// A test language: English made to look different (accents, brackets) and laid out right to
/// left, to find text that is not translated and layouts that do not mirror.
pub const PSEUDO_CODE: &str = "qps-plocm";
/// The environment variable that forces a language (a code like `nb`, or `auto`).
pub const ENV: &str = "NORSEVECPIXEL_LANG";

/// One language the interface can speak.
#[derive(Debug)]
pub struct Language {
    /// The BCP 47 code, as written in `settings.txt` and the file name.
    pub code: &'static str,
    /// The name of the language in itself, for the language chooser.
    pub name: &'static str,
    /// Written right to left.
    pub rtl: bool,
    /// The Fluent source; `None` for the pseudo language, which is made from English.
    source: Option<&'static str>,
    /// Decimal and group separators and the date shape.
    format: Format,
}

#[derive(Debug)]
struct Format {
    decimal: &'static str,
    group: &'static str,
    /// Space before a percent sign.
    percent_gap: &'static str,
    date: DateShape,
}

#[derive(Debug, Clone, Copy)]
enum DateShape {
    /// 12/31/2026
    MonthDayYear,
    /// 31.12.2026
    DayMonthYearDots,
    /// 2026-12-31
    Iso,
}

/// Every language of the chooser, English first.
pub static LANGUAGES: [Language; 3] = [
    Language {
        code: DEFAULT_CODE,
        name: "English",
        rtl: false,
        source: Some(include_str!("../../../assets/lang/en-US.ftl")),
        format: Format {
            decimal: ".",
            group: ",",
            percent_gap: "",
            date: DateShape::MonthDayYear,
        },
    },
    Language {
        code: "nb",
        name: "Norsk bokm\u{e5}l",
        rtl: false,
        source: Some(include_str!("../../../assets/lang/nb.ftl")),
        format: Format {
            decimal: ",",
            group: "\u{a0}",
            percent_gap: "\u{a0}",
            date: DateShape::DayMonthYearDots,
        },
    },
    Language {
        code: PSEUDO_CODE,
        name: "Pseudo (right to left)",
        rtl: true,
        source: None,
        format: Format {
            decimal: ".",
            group: ",",
            percent_gap: "",
            date: DateShape::Iso,
        },
    },
];

/// The text direction setting: follow the language, or force one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Auto,
    Ltr,
    Rtl,
}

impl Direction {
    pub const ALL: [Direction; 3] = [Direction::Auto, Direction::Ltr, Direction::Rtl];

    /// The word in `settings.txt`.
    pub fn key(self) -> &'static str {
        match self {
            Direction::Auto => "auto",
            Direction::Ltr => "ltr",
            Direction::Rtl => "rtl",
        }
    }

    pub fn parse(s: &str) -> Option<Direction> {
        Direction::ALL.into_iter().find(|d| d.key() == s.trim())
    }

    /// The message id of its name in the chooser.
    pub fn message(self) -> &'static str {
        match self {
            Direction::Auto => "direction-auto",
            Direction::Ltr => "direction-ltr",
            Direction::Rtl => "direction-rtl",
        }
    }
}

struct Loaded {
    lang: &'static Language,
    bundle: FluentBundle<FluentResource>,
}

struct Active {
    /// The chosen language first, then English.
    chain: Vec<Arc<Loaded>>,
    direction: Direction,
}

thread_local! {
    static ACTIVE: RefCell<Option<Arc<Active>>> = const { RefCell::new(None) };
    /// Messages without variables, made once per language and kept (leaked on purpose: a few
    /// hundred short strings, so `tr` can hand out `&'static str` and nothing is allocated per
    /// frame).
    static INTERNED: RefCell<HashMap<&'static str, HashMap<String, &'static str>>> =
        RefCell::new(HashMap::new());
    static MISSING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

static SYSTEM_DETECTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lets "auto" look at the system's language (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`). Off
/// until the program calls it at start, so tests never depend on the machine they run on.
pub fn enable_system_detection() {
    SYSTEM_DETECTION.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn language_of(code: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.code == code)
}

fn english() -> &'static Language {
    &LANGUAGES[0]
}

/// The message source of a language (for tools and tests).
pub fn source(code: &str) -> Option<&'static str> {
    language_of(code).and_then(|l| l.source)
}

/// Turns a system value (`nb_NO.UTF-8`, `en_US@euro`) into a language tag.
fn tag_from_system(raw: &str) -> Option<LanguageIdentifier> {
    let base = raw.split(['.', '@']).next().unwrap_or("").trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    base.replace('_', "-").parse().ok()
}

/// The languages the system asks for, best first.
fn system_languages() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(v) = std::env::var("LANGUAGE") {
        out.extend(v.split(':').map(str::to_string));
    }
    for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k) {
            out.push(v);
        }
    }
    out
}

/// Which language answers a request: a code (`nb`, `nb-NO`, `en-GB`), a list separated by
/// commas or colons, or "" / "auto" for the system's. The nearest available language wins;
/// Norwegian "no" and "nn" are read as Bokm\u{e5}l; nothing close = English.
pub fn resolve(requested: &str) -> &'static Language {
    let requested = requested.trim();
    let mut wanted: Vec<String> = Vec::new();
    if requested.is_empty() || requested.eq_ignore_ascii_case("auto") {
        if SYSTEM_DETECTION.load(std::sync::atomic::Ordering::Relaxed) {
            wanted = system_languages();
        }
    } else {
        wanted.extend(
            requested
                .split([',', ':'])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        );
    }
    let requested_ids: Vec<LanguageIdentifier> = wanted
        .iter()
        .filter_map(|w| tag_from_system(w))
        .map(|mut id| {
            // Norwegian has two written standards and one macro code; there is one translation.
            if matches!(id.language.as_str(), "no" | "nn") {
                id.language = "nb".parse().unwrap_or(id.language);
            }
            id
        })
        .collect();
    // The first requested language that an available one matches: the whole tag first, then the
    // language alone (`en-GB` finds `en-US`).
    for want in &requested_ids {
        if let Some(l) = LANGUAGES.iter().find(|l| *want == l.code) {
            return l;
        }
        let lang = want.language.as_str();
        if let Some(l) = LANGUAGES
            .iter()
            .find(|l| l.code.split('-').next() == Some(lang))
        {
            return l;
        }
    }
    english()
}

fn loaded_cache() -> &'static Mutex<HashMap<&'static str, Arc<Loaded>>> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, Arc<Loaded>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load(lang: &'static Language) -> Arc<Loaded> {
    let mut cache = loaded_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(l) = cache.get(lang.code) {
        return l.clone();
    }
    let id: LanguageIdentifier = lang.code.parse().unwrap_or_default();
    let mut bundle = FluentBundle::new_concurrent(vec![id]);
    // The isolation marks Fluent puts round variables are invisible controls that the interface
    // font draws as boxes.
    bundle.set_use_isolating(false);
    let text = lang.source.or(english().source).unwrap_or("");
    // A damaged line only loses that message (the parser keeps the rest).
    let res = match FluentResource::try_new(text.to_string()) {
        Ok(r) => r,
        Err((r, _)) => r,
    };
    let _ = bundle.add_resource(res);
    let l = Arc::new(Loaded { lang, bundle });
    cache.insert(lang.code, l.clone());
    l
}

fn build_active(lang: &'static Language, direction: Direction) -> Arc<Active> {
    let mut chain = vec![load(lang)];
    if lang.code != DEFAULT_CODE {
        chain.push(load(english()));
    }
    Arc::new(Active { chain, direction })
}

fn active() -> Arc<Active> {
    ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        a.get_or_insert_with(|| build_active(english(), Direction::Auto))
            .clone()
    })
}

/// Chooses this thread's language from a request (see `resolve`); the environment variable
/// `NORSEVECPIXEL_LANG` wins over `requested`. Returns the language now in use.
pub fn set_language(requested: &str) -> &'static Language {
    let env = std::env::var(ENV).unwrap_or_default();
    let want = if env.trim().is_empty() {
        requested
    } else {
        env.as_str()
    };
    let lang = resolve(want);
    let direction = active().direction;
    ACTIVE.with(|a| *a.borrow_mut() = Some(build_active(lang, direction)));
    lang
}

/// Sets the text direction setting of this thread.
pub fn set_direction(direction: Direction) {
    let lang = current();
    ACTIVE.with(|a| *a.borrow_mut() = Some(build_active(lang, direction)));
}

/// The language in use on this thread.
pub fn current() -> &'static Language {
    active().chain[0].lang
}

/// The direction setting in use.
pub fn direction() -> Direction {
    active().direction
}

/// Whether the interface is laid out right to left (the setting, else the language's own).
pub fn is_rtl() -> bool {
    let a = active();
    match a.direction {
        Direction::Auto => a.chain[0].lang.rtl,
        Direction::Ltr => false,
        Direction::Rtl => true,
    }
}

/// A value for a message variable.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Num(f64),
    Text(String),
}

macro_rules! arg_from_number {
    ($($t:ty),*) => { $(impl From<$t> for Arg { fn from(v: $t) -> Arg { Arg::Num(v as f64) } })* };
}
arg_from_number!(i32, i64, u32, u64, usize, f32, f64);

impl From<&str> for Arg {
    fn from(v: &str) -> Arg {
        Arg::Text(v.to_string())
    }
}
impl From<String> for Arg {
    fn from(v: String) -> Arg {
        Arg::Text(v)
    }
}
impl From<&String> for Arg {
    fn from(v: &String) -> Arg {
        Arg::Text(v.clone())
    }
}

/// English letters turned into look-alikes with accents, in brackets, 30 % longer: text that
/// went through `tr` shows up, text that did not is plain.
fn pseudo(s: &str) -> String {
    let mut out = String::from("[");
    for c in s.chars() {
        out.push(match c {
            'a' => '\u{e5}',
            'e' => '\u{e9}',
            'i' => '\u{ee}',
            'o' => '\u{f8}',
            'u' => '\u{fc}',
            'c' => '\u{e7}',
            'n' => '\u{f1}',
            'A' => '\u{c5}',
            'E' => '\u{c9}',
            'I' => '\u{ce}',
            'O' => '\u{d8}',
            'U' => '\u{dc}',
            other => other,
        });
    }
    let extra = s.chars().count() / 3;
    out.extend(std::iter::repeat_n('~', extra));
    out.push(']');
    out
}

fn format_in(
    active: &Active,
    id: &str,
    attribute: Option<&str>,
    args: &[(&str, Arg)],
) -> Option<String> {
    let mut fargs = FluentArgs::new();
    for (k, v) in args {
        match v {
            Arg::Num(n) => fargs.set(*k, FluentValue::from(*n)),
            Arg::Text(t) => fargs.set(*k, FluentValue::from(t.clone())),
        }
    }
    for (rank, loaded) in active.chain.iter().enumerate() {
        let Some(msg) = loaded.bundle.get_message(id) else {
            continue;
        };
        let pattern = match attribute {
            Some(a) => msg.get_attribute(a).map(|at| at.value()),
            None => msg.value(),
        };
        let Some(pattern) = pattern else { continue };
        let mut errors = Vec::new();
        let text = loaded
            .bundle
            .format_pattern(pattern, Some(&fargs), &mut errors)
            .into_owned();
        if rank > 0 {
            note_missing(id);
        }
        let text = if active.chain[0].lang.code == PSEUDO_CODE {
            pseudo(&text)
        } else {
            text
        };
        return Some(text);
    }
    note_missing(id);
    None
}

fn note_missing(id: &str) {
    MISSING.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() < 1000 && !m.iter().any(|x| x == id) {
            m.push(id.to_string());
        }
    });
}

/// The ids this thread asked for that the chosen language lacks (they were answered by English
/// or by the id itself). Takes the list, so a test can assert it is empty.
pub fn take_missing() -> Vec<String> {
    MISSING.with(|m| std::mem::take(&mut *m.borrow_mut()))
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// The text of a message without variables. Cheap after the first call per language: the text
/// is made once and kept, so an interface may call it every frame.
pub fn tr(id: &str) -> &'static str {
    let a = active();
    let code = a.chain[0].lang.code;
    INTERNED.with(|c| {
        let mut c = c.borrow_mut();
        let per = c.entry(code).or_default();
        if let Some(s) = per.get(id) {
            return *s;
        }
        let text = format_in(&a, id, None, &[]).unwrap_or_else(|| id.to_string());
        let s = leak(text);
        per.insert(id.to_string(), s);
        s
    })
}

/// The text of a message that has variables (or a plural). Made each call.
pub fn tr_args(id: &str, args: &[(&str, Arg)]) -> String {
    format_in(&active(), id, None, args).unwrap_or_else(|| id.to_string())
}

/// One attribute of a message (`menu-file` with `.tooltip`): the same id carries the label and
/// its tooltip, so the two stay together in the translation. No attribute = "".
pub fn tr_attr(id: &str, attribute: &str) -> &'static str {
    let key = format!("{id}.{attribute}");
    let a = active();
    let code = a.chain[0].lang.code;
    INTERNED.with(|c| {
        let mut c = c.borrow_mut();
        let per = c.entry(code).or_default();
        if let Some(s) = per.get(&key) {
            return *s;
        }
        let text = format_in(&a, id, Some(attribute), &[]).unwrap_or_default();
        let s = leak(text);
        per.insert(key, s);
        s
    })
}

/// `tr!("id")` is the text of a message; `tr!("id", name = value, ...)` fills its variables.
#[macro_export]
macro_rules! tr {
    ($id:expr) => {
        $crate::tr($id)
    };
    ($id:expr, $($key:ident = $value:expr),+ $(,)?) => {
        $crate::tr_args($id, &[ $( (stringify!($key), $crate::Arg::from($value)) ),+ ])
    };
}

fn group(digits: &str, sep: &str) -> String {
    let n = digits.len();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (n - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(c);
    }
    out
}

/// A number with the language's separators: 1234.5 with one decimal is `1,234.5` in English and
/// `1 234,5` (a no-break space) in Norwegian.
pub fn number(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return "-".to_string();
    }
    let f = &active().chain[0].lang.format;
    let text = format!("{:.*}", decimals.min(12), value.abs());
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    if value < 0.0 && text.chars().any(|c| c != '0' && c != '.') {
        out.push('-');
    }
    out.push_str(&group(int, f.group));
    if !frac.is_empty() {
        out.push_str(f.decimal);
        out.push_str(frac);
    }
    out
}

/// A whole number with the language's group separator.
pub fn integer(value: i64) -> String {
    let f = &active().chain[0].lang.format;
    let g = group(&value.unsigned_abs().to_string(), f.group);
    if value < 0 { format!("-{g}") } else { g }
}

/// A fraction (0.5) as a percentage, in the language's way: `50%` or `50 %`.
pub fn percent(fraction: f64) -> String {
    let f = &active().chain[0].lang.format;
    format!("{}{}%", number(fraction * 100.0, 0), f.percent_gap)
}

/// A calendar date in the language's order: `12/31/2026`, `31.12.2026`, `2026-12-31`.
pub fn date(year: i32, month: u32, day: u32) -> String {
    match active().chain[0].lang.format.date {
        DateShape::MonthDayYear => format!("{month}/{day}/{year}"),
        DateShape::DayMonthYearDots => format!("{day}.{month}.{year}"),
        DateShape::Iso => format!("{year:04}-{month:02}-{day:02}"),
    }
}

/// Every message id (and `id.attribute`) of a language, for tools and tests.
pub fn message_ids(code: &str) -> Vec<String> {
    let Some(src) = source(code) else {
        return Vec::new();
    };
    let res = match FluentResource::try_new(src.to_string()) {
        Ok(r) => r,
        Err((r, _)) => r,
    };
    let mut out = Vec::new();
    for entry in res.entries() {
        if let fluent_syntax::ast::Entry::Message(m) = entry {
            out.push(m.id.name.to_string());
            for a in &m.attributes {
                out.push(format!("{}.{}", m.id.name, a.id.name));
            }
        }
    }
    out
}

/// The syntax errors of a language file (empty = clean).
pub fn parse_errors(code: &str) -> Vec<String> {
    let Some(src) = source(code) else {
        return Vec::new();
    };
    match FluentResource::try_new(src.to_string()) {
        Ok(_) => Vec::new(),
        Err((_, errs)) => errs.iter().map(|e| format!("{e:?}")).collect(),
    }
}

#[cfg(test)]
mod tests;
