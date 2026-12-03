//! Longer text work: styles on part of a text, replacing a font everywhere, and the generated
//! text of a book (table of contents, index, footnotes).

use nvp_core::{LayerId, SpanStyle};
use serde_json::json;

use super::selecting::with_selection;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const POS: Ty = Ty::Int {
    min: 0,
    max: 10_000_000,
};

pub static SPECS: &[Spec] = &[
    Spec {
        name: "text_set_range_style",
        group: Group::Edit,
        summary: "Change the look of part of a text: bold, size, colour, a style ...",
        help: "start and end count letters (not bytes) from 0; end is the first letter NOT \
               changed. Only what you give changes. char_style puts a character style on the \
               letters, para_style a paragraph style on every paragraph the range touches \
               (style ids from style_list; they replace the direct formatting there).",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer."),
            Param::req("start", POS, "First letter."),
            Param::req("end", POS, "One past the last letter."),
            Param::opt("bold", Ty::Bool, "Bold face."),
            Param::opt("italic", Ty::Bool, "Italic face."),
            Param::opt("underline", Ty::Bool, "Underline."),
            Param::opt("strike", Ty::Bool, "Strike-through."),
            Param::opt("color", Ty::Color, "Text colour."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 4.0,
                    max: 2000.0,
                },
                "Font size in pixels.",
            ),
            Param::opt("font", Ty::Str, "A font family name from font_list."),
            Param::opt(
                "char_style",
                Ty::Int {
                    min: 0,
                    max: 100_000,
                },
                "A character style id.",
            ),
            Param::opt(
                "para_style",
                Ty::Int {
                    min: 0,
                    max: 100_000,
                },
                "A paragraph style id.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_set_range_style,
    },
    Spec {
        name: "text_replace_font",
        group: Group::Edit,
        summary: "Use another font family everywhere the document uses one.",
        help: "Changes text layers, parts of texts and styles; every picture is drawn again. \
               to must be an installed family (font_list). One undo step.",
        params: &[
            Param::req("from", Ty::Str, "The family the document uses now."),
            Param::req("to", Ty::Str, "The family to use instead."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_replace_font,
    },
    Spec {
        name: "toc_insert",
        group: Group::Edit,
        summary: "Add a table of contents made from the paragraph styles used as headings.",
        help: "Needs paragraph styles (style_add) applied to the headings. It goes on the page of \
               near (default the first page). Refresh it later with toc_update. Returns the layer.",
        params: &[Param::opt(
            "near",
            Ty::Layer,
            "A layer on the page to put it on.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: toc_insert,
    },
    Spec {
        name: "toc_update",
        group: Group::Edit,
        summary: "Make the text of the table(s) of contents again from the headings.",
        help: "Without layer every table of contents is updated. The other settings change the \
               table given by layer: page_numbers, indent per level and number_at (the width of \
               the column the numbers end at).",
        params: &[
            Param::opt("layer", Ty::Layer, "One table of contents (default all)."),
            Param::opt("page_numbers", Ty::Bool, "Show page numbers."),
            Param::opt(
                "indent",
                Ty::Num {
                    min: 0.0,
                    max: 500.0,
                },
                "Indent per level in pixels.",
            ),
            Param::opt(
                "number_at",
                Ty::Num {
                    min: 50.0,
                    max: 5000.0,
                },
                "Width where the page numbers end, in pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: toc_update,
    },
    Spec {
        name: "index_insert",
        group: Group::Edit,
        summary: "Add an index (a list of terms with the pages they are on).",
        help: "Give the terms to list; more can be added with index_add_term. It goes on the page \
               of near. Returns the layer.",
        params: &[
            Param::opt("terms", Ty::Strings, "The words or phrases to index."),
            Param::opt("near", Ty::Layer, "A layer on the page to put it on."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: index_insert,
    },
    Spec {
        name: "index_add_term",
        group: Group::Edit,
        summary: "Add a term to an index and update it.",
        help: "Whole-word, case-insensitive matches in all text layers give the pages.",
        params: &[
            Param::req("term", Ty::Str, "The word or phrase."),
            Param::opt("layer", Ty::Layer, "The index (default the first one)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: index_add_term,
    },
    Spec {
        name: "index_update",
        group: Group::Edit,
        summary: "Find the index terms again and list their pages; can also replace the terms.",
        help: "Without layer every index is updated. terms replaces the whole list of the index \
               given by layer; letter_groups and number_at change its look.",
        params: &[
            Param::opt("layer", Ty::Layer, "One index (default all)."),
            Param::opt("terms", Ty::Strings, "The full new list of terms."),
            Param::opt(
                "letter_groups",
                Ty::Bool,
                "A bold letter above each group of terms.",
            ),
            Param::opt(
                "number_at",
                Ty::Num {
                    min: 50.0,
                    max: 5000.0,
                },
                "Width where the page numbers end, in pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: index_update,
    },
    Spec {
        name: "footnote_area_set",
        group: Group::Edit,
        summary: "Make a text frame the footnote area of its page, or a plain text again.",
        help: "Footnotes are written {fn:note text} inside the text. The area lists the notes of \
               the page it is on; refresh it with footnotes_update.",
        params: &[
            Param::req("layer", Ty::Layer, "A text layer."),
            Param::req("on", Ty::Bool, "true = footnote area."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: footnote_area_set,
    },
    Spec {
        name: "footnotes_update",
        group: Group::Edit,
        summary: "Write the footnotes into the footnote areas again.",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: footnotes_update,
    },
];

fn text_layer(ui: &Ui, id: LayerId) -> Result<(), ApiError> {
    if ui.doc.text(id).is_none() {
        return Err(ApiError::new(format!("layer {} is not a text layer", id.0)));
    }
    Ok(())
}

/// Byte offset of letter `n` (the end of the text for a number past it).
fn byte_of(text: &str, n: usize) -> usize {
    text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
}

fn text_set_range_style(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    text_layer(ui, id)?;
    let (start, end) = (a.int("start").unwrap_or(0), a.int("end").unwrap_or(0));
    let mut data = ui.doc.text(id).cloned().unwrap_or_default();
    let letters = data.text.chars().count() as i64;
    if start >= end || end > letters {
        return Err(ApiError::new(format!(
            "the range must satisfy 0 <= start < end <= {letters} (the text has {letters} letters)"
        )));
    }
    let range = byte_of(&data.text, start as usize)..byte_of(&data.text, end as usize);
    let sheet = ui.doc.styles();
    let char_style = a.int("char_style").map(|v| v as u32);
    let para_style = a.int("para_style").map(|v| v as u32);
    if let Some(s) = char_style
        && sheet.char_style(s).is_none()
    {
        return Err(ApiError::new(format!(
            "no character style {s}; style_list shows them"
        )));
    }
    if let Some(s) = para_style
        && sheet.para_style(s).is_none()
    {
        return Err(ApiError::new(format!(
            "no paragraph style {s}; style_list shows them"
        )));
    }
    if let Some(f) = a.text("font")
        && let Some(lib) = ui.fonts.get()
        && !lib.has_family(f)
    {
        return Err(ApiError::new(format!(
            "no font family \"{f}\"; font_list shows the installed ones"
        )));
    }
    let direct = SpanStyle {
        bold: a.flag("bold"),
        italic: a.flag("italic"),
        underline: a.flag("underline"),
        strike: a.flag("strike"),
        color: a.color("color"),
        size: a.num("size").map(|v| v as f32),
        family: a.text("font").map(str::to_string),
        ..SpanStyle::default()
    };
    if direct.is_default() && char_style.is_none() && para_style.is_none() {
        return Err(ApiError::new(
            "give at least one thing to change (bold, italic, color, size, font, char_style ...)",
        ));
    }
    if let Some(s) = para_style {
        data.set_para_style(range.clone(), Some(s));
    }
    if let Some(s) = char_style {
        data.set_char_style(range.clone(), Some(s));
    }
    data.apply_style(range, &direct);
    ui.api_run(|ui| ui.apply_text_data(id, data, "Style part of text"))?;
    Ok(Out::ok("styled"))
}

fn text_replace_font(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (from, to) = (a.text("from").unwrap_or(""), a.text("to").unwrap_or(""));
    if let Some(lib) = ui.fonts.get()
        && !lib.has_family(to)
    {
        return Err(ApiError::new(format!(
            "no font family \"{to}\"; font_list shows the installed ones"
        )));
    }
    let before = ui.history.len();
    ui.api_run(|ui| ui.replace_font(from, to))?;
    if ui.history.len() == before {
        return Err(ApiError::new(format!(
            "nothing in the document uses the font \"{from}\""
        )));
    }
    Ok(Out::ok("replaced"))
}

/// "Already up to date" is a success for an update command.
fn current(r: Result<(), ApiError>) -> Result<(), ApiError> {
    match r {
        Err(e) if e.0.contains("up to date") => Ok(()),
        other => other,
    }
}

/// The layers that exist now and did not before.
fn new_since(ui: &Ui, before: &[LayerId]) -> Vec<LayerId> {
    ui.doc
        .walk()
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect()
}

fn made(ui: &Ui, before: &[LayerId], what: &str) -> Result<Out, ApiError> {
    match new_since(ui, before).first() {
        Some(id) => Ok(Out::json(json!({"ok": true, "layer": id.0}))),
        None => Err(ApiError::new(format!("the {what} was not made"))),
    }
}

fn near_ids(ui: &Ui, a: &Args) -> Result<Vec<LayerId>, ApiError> {
    if a.has("near") {
        Ok(vec![a.layer(ui, "near")?])
    } else {
        Ok(Vec::new())
    }
}

fn toc_insert(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let near = near_ids(ui, a)?;
    let before = ui.doc.walk();
    with_selection(ui, &near, |ui| {
        if near.is_empty() {
            ui.selected = None;
        }
        ui.api_run(Ui::insert_toc)
    })?;
    made(ui, &before, "table of contents")
}

fn toc_update(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let only = if a.has("layer") {
        let id = a.layer(ui, "layer")?;
        if !ui.doc.text(id).is_some_and(|t| t.toc.is_some()) {
            return Err(ApiError::new(format!(
                "layer {} is not a table of contents",
                id.0
            )));
        }
        Some(id)
    } else {
        None
    };
    if ui.toc_layers().is_empty() {
        return Err(ApiError::new(
            "the document has no table of contents: toc_insert makes one",
        ));
    }
    let settings = only.and_then(|id| {
        let mut s = ui.doc.text(id)?.toc.clone()?;
        let mut changed = false;
        if let Some(v) = a.flag("page_numbers") {
            s.page_numbers = v;
            changed = true;
        }
        if let Some(v) = a.num("indent") {
            s.indent = v as f32;
            changed = true;
        }
        if let Some(v) = a.num("number_at") {
            s.number_at = v as f32;
            changed = true;
        }
        changed.then_some(s)
    });
    current(ui.api_run(|ui| ui.update_tocs(only, settings)))?;
    Ok(Out::ok("updated"))
}

fn terms_of(a: &Args) -> Option<Vec<String>> {
    a.strings("terms")
        .map(|v| v.into_iter().map(str::to_string).collect())
}

fn index_insert(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let near = near_ids(ui, a)?;
    let before = ui.doc.walk();
    with_selection(ui, &near, |ui| {
        if near.is_empty() {
            ui.selected = None;
        }
        let r = ui.api_run(Ui::insert_index);
        // The menu opens the settings window next; an agent does not need it.
        ui.index_dialog = None;
        r
    })?;
    let out = made(ui, &before, "index")?;
    let id = new_since(ui, &before).first().copied();
    if let (Some(id), Some(terms)) = (id, terms_of(a))
        && let Some(mut s) = ui.doc.text(id).and_then(|t| t.index.clone())
    {
        s.terms = terms;
        s.sanitize();
        ui.api_run(|ui| ui.update_indexes(Some(id), Some(s)))?;
    }
    Ok(out)
}

fn index_add_term(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let term = a.text("term").unwrap_or("").to_string();
    if term.trim().is_empty() {
        return Err(ApiError::new("the term is empty"));
    }
    let ids = if a.has("layer") {
        vec![a.layer(ui, "layer")?]
    } else {
        Vec::new()
    };
    with_selection(ui, &ids, |ui| {
        if ids.is_empty() {
            ui.selected = None;
        }
        ui.api_run(|ui| ui.add_index_term(&term))
    })?;
    Ok(Out::ok("added"))
}

fn index_update(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if ui.index_layers().is_empty() {
        return Err(ApiError::new(
            "the document has no index: index_insert makes one",
        ));
    }
    let only = if a.has("layer") {
        let id = a.layer(ui, "layer")?;
        if !ui.doc.text(id).is_some_and(|t| t.index.is_some()) {
            return Err(ApiError::new(format!("layer {} is not an index", id.0)));
        }
        Some(id)
    } else {
        None
    };
    let settings = only.and_then(|id| {
        let mut s = ui.doc.text(id)?.index.clone()?;
        let mut changed = false;
        if let Some(t) = terms_of(a) {
            s.terms = t;
            changed = true;
        }
        if let Some(v) = a.flag("letter_groups") {
            s.letter_groups = v;
            changed = true;
        }
        if let Some(v) = a.num("number_at") {
            s.number_at = v as f32;
            changed = true;
        }
        s.sanitize();
        changed.then_some(s)
    });
    current(ui.api_run(|ui| ui.update_indexes(only, settings)))?;
    Ok(Out::ok("updated"))
}

fn footnote_area_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    text_layer(ui, id)?;
    let on = a.flag("on").unwrap_or(true);
    let now = ui.doc.text(id).is_some_and(|t| t.footnote_area);
    if now != on {
        with_selection(ui, &[id], |ui| ui.api_run(Ui::toggle_footnote_area))?;
    }
    Ok(Out::ok(if on { "footnote area" } else { "plain text" }))
}

fn footnotes_update(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    if ui.footnote_areas().is_empty() {
        return Err(ApiError::new(
            "the document has no footnote area: footnote_area_set makes one",
        ));
    }
    current(ui.api_run(Ui::update_footnotes))?;
    Ok(Out::ok("updated"))
}
