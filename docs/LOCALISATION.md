# Translating Norse Vecpixel

The interface text lives in Fluent files, one per language, in `assets/lang/`:

| File | Language |
|---|---|
| `en-US.ftl` | English: the source. Every message starts here. |
| `nb.ftl` | Norwegian (Bokmal). Used for the codes `nb`, `no` and `nn`. |
| (built in) `qps-plocm` | A test language: English with accents, in brackets, laid out right to left. |

A language is added by making its file, adding one entry to `LANGUAGES` in `crates/nvp-i18n/src/lib.rs`
(code, its own name, whether it is written right to left, its number and date shape) and running
the checks below. No other code changes: the language chooser in Preferences > Interface lists
`LANGUAGES`.

## How a message looks

```
menu-file = File

persona-pixel = Pixel
    .description = Paint, retouch, select and filter pixels.

timeline-writing = Writing frame { $done } of { $total }

status-layers-too-large = { $count ->
    [one] { $count } layer is too large to show
   *[other] { $count } layers are too large to show
}
```

* The id (`menu-file`) is the same in every language and is never translated. It is written
  `area-thing`, lower case, with dashes.
* Text after `=` is what you translate. An **attribute** (`.description`, `.tooltip`, `.name`)
  belongs to the message above it: a button and its tooltip stay together.
* `{ $name }` is a **variable**. Keep it exactly (the name is fixed by the program), and move it to
  where your language wants it. A translation must use the same variables as the English message;
  the check script and a test fail otherwise.
* A **plural** is a `select` on the number. English has `one` and `other`; write the categories your
  language needs (Fluent knows the rules of each language). The `*` marks the default branch and
  must stay on one branch.
* Numbers that are shown to the person (sizes, percentages, megapixels) arrive already formatted
  with your language's separators; do not format them again.
* Lines that start with `#` are comments for translators. `##` starts a group.
* A message that is missing from your file shows in English. Translate in any order.
* Keep keyboard letters and file words as they are (`F9`, `PNG`, `WAV`), and keep a trailing
  `...` where English has one: it means "opens a window".
* The same text is used as the **accessibility name** of many controls (what a screen reader says),
  so a translation is read aloud; keep it short and plain.

Special case: `timeline-frame-prefix = Frame{ " " }` ends with a space. Fluent drops a space at the end
of a line unless it is written as `{ " " }`.

## Checks

```
python3 tools/i18n/check.py             # errors: unknown ids, wrong variables, duplicates
python3 tools/i18n/check.py --strict    # also: untranslated and unused messages
python3 tools/i18n/check.py --list-missing nb
cargo test -p nvp-i18n                  # files parse; nb has every English id and variable
```

The script finds ids used in the Rust code that English does not define, messages in a translation
that English lacks, and variables that differ. It lists English messages no source file mentions
(unused) and the messages a language still lacks. A message that the code builds from a table of ids
counts as used when the id is written as a string literal somewhere under `crates/`.

## Trying a language

* In the program: Preferences > Interface > Language. The change is immediate.
* From a shell: `NORSEVECPIXEL_LANG=nb norsevecpixel` (the variable wins over the setting; `auto`
  means the system language). `NORSEVECPIXEL_LANG=qps-plocm` runs the pseudo language: everything
  that went through the message layer shows accents inside `[ ]`, so plain English text on screen is
  text that has not been moved to a message yet. The pseudo language also runs right to left.
* `settings.txt`: `language=nb` (empty or absent = the system language) and
  `ui_direction=auto|ltr|rtl`.

## Right to left

The direction follows the language (`qps-plocm` is right to left) unless Preferences > Interface >
Text direction forces left to right or right to left. When the interface is mirrored:

* the tool column and the panels swap sides (the person's own side choice is turned over, not lost);
* the menu bar, the top bar of the floating layout, the document state, and the status bar run from
  the right;
* the floating layout's cards follow the same swap.

What is **not** done: the text engine of the interface draws each label as one left-to-right run (it
does not reorder mixed right-to-left and left-to-right text, and the bundled interface font has no
Arabic or Hebrew letters), and individual panels and dialogs still lay their rows out left to right.
Mirroring those is done panel by panel: use `crate::lang::start_layout()` / `end_layout()` in place
of a fixed `Layout::left_to_right` / `right_to_left` when a row belongs to the reading start or end.

## For programmers

```rust
nvp_i18n::tr("menu-file")                           // &'static str, made once per language
nvp_i18n::tr!("timeline-writing", done = 3, total = 40)  // String, variables
nvp_i18n::tr_attr("persona-pixel", "description")   // one attribute
nvp_i18n::number(1234.5, 1)  nvp_i18n::date(2026, 12, 31)  nvp_i18n::percent(0.5)
nvp_i18n::is_rtl()
```

* The language is kept **per thread**: the interface thread sets it each frame from the settings
  (`lang::sync`), a thread that never chose one speaks English, and tests that pick a language cannot
  disturb each other. Text made on worker threads is English for now.
* Put the English text in `en-US.ftl`, not in the code, and use the message id wherever the text is
  shown **and** wherever the control gets its accessibility name (`.named(tr(..))`), so names follow
  the language. Stable words used as keys (settings values, API names, `Persona::label`, the English
  menu titles that `menus::top_menu` maps with `lang::menu_title`) stay English; show them through a
  `display_*` function.
* Do not build sentences from pieces: one message per sentence, with variables.
* A hard-coded test of English text must run with the language fixed to English (the default).
* `tools/i18n/check.py` runs in the checks listed in the project's "Quick testing" section.
