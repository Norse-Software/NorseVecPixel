//! Fields in text (`{title}`, `{page:Introduction}` ...), the document's title and author, and
//! the table of contents: a text layer whose text is made from the headings of the document.
//!
//! A field stays in the stored text as typed; what it shows is worked out when the text is drawn
//! (`Document::rendered_text`), so it is always right for where the layer is and what the
//! document says.

use std::ops::Range;

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::LayerId;
use crate::text::TextData;

/// Longest title or author.
pub const MAX_INFO_CHARS: usize = 200;
/// Most heading styles a table of contents can follow.
pub const MAX_TOC_STYLES: usize = 12;
/// Longest footnote, in bytes.
pub const MAX_NOTE_BYTES: usize = 600;
/// Deepest heading level.
pub const MAX_TOC_LEVEL: u8 = 6;

/// What the document says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocInfo {
    pub title: String,
    pub author: String,
    /// Document variables: `{var:Name}` in text shows the value. At most `MAX_VARIABLES`.
    pub vars: std::collections::BTreeMap<String, String>,
}

/// Most document variables, the longest name and the longest value.
pub const MAX_VARIABLES: usize = 100;
pub const MAX_VAR_NAME_CHARS: usize = 40;
pub const MAX_VAR_VALUE_CHARS: usize = 500;

/// A variable name as stored: letters, digits, space, `_` and `-` only; empty = refused.
pub fn clean_var_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        .take(MAX_VAR_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

impl DocInfo {
    pub fn sanitize(&mut self) {
        for s in [&mut self.title, &mut self.author] {
            *s = s
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_INFO_CHARS)
                .collect();
        }
        let vars = std::mem::take(&mut self.vars);
        for (k, v) in vars.into_iter().take(MAX_VARIABLES * 2) {
            let k = clean_var_name(&k);
            if k.is_empty() || self.vars.len() >= MAX_VARIABLES {
                continue;
            }
            let v: String = v
                .chars()
                .map(|c| if c == '\n' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .take(MAX_VAR_VALUE_CHARS)
                .collect();
            self.vars.insert(k, v);
        }
    }
}

/// Makes a text layer a table of contents: which paragraph styles are headings, and how.
#[derive(Clone, Debug, PartialEq)]
pub struct TocSettings {
    /// Paragraph style id and heading level (1 = top) of each style that makes an entry.
    pub styles: Vec<(u32, u8)>,
    /// A right-aligned page number after each entry.
    pub page_numbers: bool,
    /// Indent of each level below the first, in pixels.
    pub indent: f32,
    /// Width of the column the page numbers end at, in pixels.
    pub number_at: f32,
}

impl Default for TocSettings {
    fn default() -> Self {
        Self {
            styles: Vec::new(),
            page_numbers: true,
            indent: 24.0,
            number_at: 600.0,
        }
    }
}

impl TocSettings {
    pub fn sanitize(&mut self) {
        self.styles.truncate(MAX_TOC_STYLES);
        for (_, level) in &mut self.styles {
            *level = (*level).clamp(1, MAX_TOC_LEVEL);
        }
        self.indent = if self.indent.is_finite() {
            self.indent.clamp(0.0, 400.0)
        } else {
            24.0
        };
        self.number_at = if self.number_at.is_finite() {
            self.number_at.clamp(50.0, 20_000.0)
        } else {
            600.0
        };
    }
}

/// Most terms an index can list, and the longest term.
pub const MAX_INDEX_TERMS: usize = 500;
pub const MAX_INDEX_TERM_CHARS: usize = 80;

/// Makes a text layer an index: the words and phrases to list, and where in the document they
/// are used.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexSettings {
    pub terms: Vec<String>,
    /// Put a bold letter above each group of terms that start with it.
    pub letter_groups: bool,
    /// Width of the index; the page numbers end there.
    pub number_at: f32,
}

impl Default for IndexSettings {
    fn default() -> Self {
        Self {
            terms: Vec::new(),
            letter_groups: true,
            number_at: 400.0,
        }
    }
}

impl IndexSettings {
    pub fn sanitize(&mut self) {
        for t in &mut self.terms {
            *t = t
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_INDEX_TERM_CHARS)
                .collect::<String>()
                .trim()
                .to_string();
        }
        self.terms.retain(|t| !t.is_empty());
        let mut seen = std::collections::HashSet::new();
        self.terms.retain(|t| seen.insert(t.to_lowercase()));
        self.terms.truncate(MAX_INDEX_TERMS);
        self.number_at = if self.number_at.is_finite() {
            self.number_at.clamp(50.0, 20_000.0)
        } else {
            400.0
        };
    }
}

/// A term and the pages it is used on (sorted, each once).
#[derive(Clone, Debug, PartialEq)]
pub struct IndexEntry {
    pub term: String,
    pub pages: Vec<u32>,
}

/// Where whole-word, case-insensitive matches of `term` start in `text` (byte indices).
pub fn find_term(text: &str, term: &str) -> Vec<usize> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let needle: Vec<char> = term.chars().map(low).collect();
    let hay: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    if needle.is_empty() || hay.len() < needle.len() {
        return out;
    }
    for i in 0..=hay.len() - needle.len() {
        if !needle
            .iter()
            .enumerate()
            .all(|(k, &n)| low(hay[i + k].1) == n)
        {
            continue;
        }
        let before = i == 0 || !hay[i - 1].1.is_alphanumeric();
        let after = hay
            .get(i + needle.len())
            .is_none_or(|(_, c)| !c.is_alphanumeric());
        if before && after {
            out.push(hay[i].0);
        }
    }
    out
}

/// Page numbers as an index prints them: `2, 5-7, 9` (runs of three or more are ranges).
pub fn page_list(pages: &[u32], label: &dyn Fn(u32) -> String) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pages.len() {
        let mut j = i;
        while j + 1 < pages.len() && pages[j + 1] == pages[j] + 1 {
            j += 1;
        }
        if j - i >= 2 {
            out.push(format!("{}-{}", label(pages[i]), label(pages[j])));
        } else {
            out.extend(pages[i..=j].iter().map(|&p| label(p)));
        }
        i = j + 1;
    }
    out.join(", ")
}

/// One entry of a table of contents.
#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    pub text: String,
    pub level: u8,
    /// The layer (frame) the paragraph is shown in.
    pub layer: LayerId,
    /// Page number, counting from 1.
    pub page: u32,
}

/// What a field can say.
pub struct FieldValues<'a> {
    /// The page number as it is written (a roman numeral, say).
    pub page: String,
    pub pages: String,
    /// How the page `n` (counting from 1) is written.
    pub label: &'a dyn Fn(u32) -> String,
    pub info: &'a DocInfo,
    pub date: String,
    /// The page of a heading or layer by name.
    pub target: &'a dyn Fn(&str) -> Option<u32>,
    /// The number of the footnote whose `{fn:...}` starts at this byte of the text.
    pub note: &'a dyn Fn(usize) -> Option<u32>,
}

/// `n` in superscript digits.
pub fn superscript(n: u32) -> String {
    n.to_string()
        .chars()
        .map(|c| match c {
            '0' => '\u{2070}',
            '1' => '\u{b9}',
            '2' => '\u{b2}',
            '3' => '\u{b3}',
            d => char::from_u32(0x2070 + d as u32 - '0' as u32).unwrap_or(d),
        })
        .collect()
}

/// The fields in `text`: byte range of `{...}` and what is inside the braces.
pub fn field_tokens(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('{') {
        let start = at + open;
        let Some(close) = text[start..].find('}') else {
            break;
        };
        let end = start + close + 1;
        let inner = &text[start + 1..end - 1];
        let known = matches!(inner, "page" | "pages" | "title" | "author" | "date")
            || inner
                .strip_prefix("page:")
                .is_some_and(|t| !t.trim().is_empty())
            || inner
                .strip_prefix("var:")
                .is_some_and(|t| !t.trim().is_empty())
            || inner
                .strip_prefix("fn:")
                .is_some_and(|t| !t.trim().is_empty());
        if known && !inner.contains('\n') && inner.len() <= MAX_NOTE_BYTES + 3 {
            out.push((start..end, inner));
            at = end;
        } else {
            at = start + 1;
        }
    }
    out
}

impl TextData {
    /// Whether the text has any field (page numbers, title, author, date, references).
    pub fn has_any_fields(&self) -> bool {
        self.text.contains('{') && !field_tokens(&self.text).is_empty()
    }

    /// Replaces every field by what it says (the look of the field is kept). Returns whether
    /// anything changed. A reference to something that does not exist shows `?`.
    pub fn expand_all(&mut self, v: &FieldValues) -> bool {
        let tokens: Vec<(Range<usize>, String)> = field_tokens(&self.text)
            .into_iter()
            .map(|(r, name)| (r, name.to_string()))
            .collect();
        for (range, name) in tokens.iter().rev() {
            let with = match name.as_str() {
                "page" => v.page.clone(),
                "pages" => v.pages.clone(),
                "title" => v.info.title.clone(),
                "author" => v.info.author.clone(),
                "date" => v.date.clone(),
                other if other.starts_with("var:") => v
                    .info
                    .vars
                    .get(other[4..].trim())
                    .cloned()
                    .unwrap_or_else(|| "?".to_string()),
                other if other.starts_with("fn:") => {
                    (v.note)(range.start).map_or_else(|| "?".to_string(), superscript)
                }
                other => other
                    .strip_prefix("page:")
                    .and_then(|t| (v.target)(t.trim()))
                    .map_or_else(|| "?".to_string(), |p| (v.label)(p)),
            };
            self.replace_range(range.clone(), &with);
        }
        !tokens.is_empty()
    }
}

/// Today's date as `YYYY-MM-DD` (UTC).
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    civil_date((secs / 86_400) as i64)
}

/// The date `days` after 1970-01-01.
pub fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// The byte ranges of the paragraphs of `text` (without their line breaks).
pub fn paragraph_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            out.push(start..i);
            start = i + 1;
        }
    }
    out.push(start..text.len());
    out
}

impl Document {
    /// The title and author.
    pub fn info(&self) -> &DocInfo {
        &self.info
    }

    /// Replaces them; returns the old ones. Counts as a change of the document.
    pub fn set_info(&mut self, mut info: DocInfo) -> DocInfo {
        info.sanitize();
        self.revision += 1;
        std::mem::replace(&mut self.info, info)
    }

    /// Whether pages come in facing pairs.
    pub fn facing(&self) -> bool {
        self.facing
    }

    /// Turns facing pages on or off; returns the old setting. Counts as a change.
    pub fn set_facing(&mut self, on: bool) -> bool {
        self.revision += 1;
        std::mem::replace(&mut self.facing, on)
    }

    /// Whether page `index` (counting from 0) is a left-hand page: with facing pages the first
    /// page is on the right, the second on the left, and so on.
    pub fn is_left_page(&self, index: usize) -> bool {
        self.facing && index % 2 == 1
    }

    /// The page number of page `index` (counting from 0) as it is written: restarts and styles
    /// of the sections are followed.
    pub fn page_label(&self, index: usize) -> String {
        let (mut style, mut n) = (crate::artboards::NumStyle::Arabic, 1u32);
        for (k, a) in self.artboards().iter().enumerate() {
            if let Some(s) = a.section {
                style = s.style;
                n = s.start;
            } else if k > 0 {
                n = n.saturating_add(1);
            }
            if k == index {
                return style.format(n);
            }
        }
        // No artboards: one page; beyond the last: keeps counting.
        let k = index.saturating_sub(self.artboards().len().saturating_sub(1));
        style.format(n.saturating_add(k as u32))
    }

    /// The label of page `number` (counting from 1).
    pub fn page_label_of(&self, number: u32) -> String {
        self.page_label(number.saturating_sub(1) as usize)
    }

    /// The page (counting from 1) a layer is on: the artboard its middle is in, or the nearest
    /// one. A document without artboards is one page.
    pub fn page_of_layer(&self, id: LayerId) -> Option<u32> {
        let boards = self.artboards();
        if boards.is_empty() {
            return Some(1);
        }
        let b = self.canvas_bounds(id)?;
        let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
        let mut best = (f32::MAX, 0);
        for (i, a) in boards.iter().enumerate() {
            let r = a.rect();
            let (dx, dy) = (
                (r.x0 - cx).max(cx - r.x1).max(0.0),
                (r.y0 - cy).max(cy - r.y1).max(0.0),
            );
            let d = dx * dx + dy * dy;
            if d < best.0 {
                best = (d, i);
            }
        }
        Some(best.1 as u32 + 1)
    }

    /// The page of the first paragraph whose text is `name`, else of the layer called `name`.
    pub fn page_of_target(&self, name: &str) -> Option<u32> {
        for id in self.walk() {
            let (Some(text), true) = (self.text(id), self.chain_of(id).first() == Some(&id)) else {
                continue;
            };
            if paragraph_ranges(&text.text)
                .iter()
                .any(|r| text.text[r.clone()].trim() == name)
            {
                return self.page_of_layer(id);
            }
        }
        let id = self
            .walk()
            .into_iter()
            .find(|&id| self.layer(id).is_some_and(|l| l.name == name))?;
        self.page_of_layer(id)
    }

    /// `data` (the stored text of layer `id`) as it is to be drawn: styles spelled out and
    /// fields filled in for where the layer is.
    pub fn rendered_text(&self, id: LayerId, data: &TextData) -> TextData {
        self.rendered_text_with(id, data, self.styles())
    }

    /// Like `rendered_text`, under a style sheet that may not be in the document yet.
    pub fn rendered_text_with(
        &self,
        id: LayerId,
        data: &TextData,
        sheet: &crate::StyleSheet,
    ) -> TextData {
        let mut d = data.resolved(sheet);
        if d.has_any_fields() {
            let head = self.chain_of(id).first().copied().unwrap_or(id);
            let v = FieldValues {
                page: self.page_label_of(self.page_of_layer(head).unwrap_or(1)),
                pages: self.artboards().len().max(1).to_string(),
                label: &|n| self.page_label_of(n),
                info: self.info(),
                date: today(),
                target: &|t| self.page_of_target(t),
                note: &|at| self.footnote_number(head, at),
            };
            d.expand_all(&v);
        }
        d
    }

    /// Whether any text in the document has a field.
    pub fn has_fields_anywhere(&self) -> bool {
        self.stories.values().any(|t| t.has_any_fields())
    }

    /// The headings the settings ask for, in reading order: by page, then top to bottom, then
    /// left to right, then paragraph by paragraph. `frame_of` says which frame of a chain
    /// holds a byte of a story (`None`: the first frame).
    pub fn headings(
        &self,
        toc: &TocSettings,
        frame_of: &dyn Fn(LayerId, usize) -> Option<usize>,
    ) -> Vec<Heading> {
        let sheet = self.styles();
        let level_of = |style: Option<u32>| -> Option<u8> {
            let mut at = style;
            for _ in 0..16 {
                let s = at?;
                if let Some((_, l)) = toc.styles.iter().find(|(id, _)| *id == s) {
                    return Some(*l);
                }
                at = sheet.para_style(s).and_then(|p| p.based_on);
            }
            None
        };
        let mut out: Vec<((u32, f32, f32, usize), Heading)> = Vec::new();
        for id in self.walk() {
            let chain = self.chain_of(id);
            if chain.first() != Some(&id) {
                continue;
            }
            let Some(text) = self.text(id) else { continue };
            if text.toc.is_some() {
                continue;
            }
            for (n, r) in paragraph_ranges(&text.text).into_iter().enumerate() {
                let Some(level) = level_of(text.para_format(n).style) else {
                    continue;
                };
                let line = text.text[r.clone()].trim();
                if line.is_empty() {
                    continue;
                }
                let at = frame_of(id, r.start).unwrap_or(0).min(chain.len() - 1);
                let layer = chain[at];
                let b = self.canvas_bounds(layer);
                let page = self.page_of_layer(layer).unwrap_or(1);
                out.push((
                    (page, b.map_or(0.0, |b| b.y0), b.map_or(0.0, |b| b.x0), n),
                    Heading {
                        text: line.to_string(),
                        level,
                        layer,
                        page,
                    },
                ));
            }
        }
        out.sort_by(|a, b| {
            (a.0.0, a.0.3)
                .cmp(&(b.0.0, b.0.3))
                .then(a.0.1.total_cmp(&b.0.1))
                .then(a.0.2.total_cmp(&b.0.2))
        });
        out.into_iter().map(|(_, h)| h).collect()
    }
}

impl Document {
    /// The terms of `index` with the pages they are used on, alphabetical; terms that are not
    /// used are left out. Tables of contents and indexes themselves are not searched.
    pub fn index_entries(
        &self,
        index: &IndexSettings,
        frame_of: &dyn Fn(LayerId, usize) -> Option<usize>,
    ) -> Vec<IndexEntry> {
        let mut found: Vec<IndexEntry> = index
            .terms
            .iter()
            .map(|t| IndexEntry {
                term: t.clone(),
                pages: Vec::new(),
            })
            .collect();
        for id in self.walk() {
            let chain = self.chain_of(id);
            if chain.first() != Some(&id) {
                continue;
            }
            let Some(text) = self.text(id) else { continue };
            if text.toc.is_some() || text.index.is_some() || text.footnote_area {
                continue;
            }
            for e in &mut found {
                for at in find_term(&text.text, &e.term) {
                    let frame = frame_of(id, at).unwrap_or(0).min(chain.len() - 1);
                    if let Some(p) = self.page_of_layer(chain[frame])
                        && !e.pages.contains(&p)
                    {
                        e.pages.push(p);
                    }
                }
            }
        }
        found.retain(|e| !e.pages.is_empty());
        for e in &mut found {
            e.pages.sort_unstable();
        }
        found.sort_by_key(|e| e.term.to_lowercase());
        found
    }
}

/// A footnote in the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Footnote {
    /// The first frame of the story that holds it, and the byte where `{fn:` starts.
    pub head: LayerId,
    pub at: usize,
    pub text: String,
    /// The page of the frame the mark is in.
    pub page: u32,
}

impl Document {
    /// The footnotes of the document in reading order: by the first frame of their story (page,
    /// top to bottom, left to right), then their place in the text. They are numbered 1, 2, 3 ...
    /// in this order. `frame_of` says which frame of a chain holds a byte (for `page` only).
    pub fn footnotes(&self, frame_of: &dyn Fn(LayerId, usize) -> Option<usize>) -> Vec<Footnote> {
        let mut out: Vec<((u32, f32, f32, usize), Footnote)> = Vec::new();
        for id in self.walk() {
            let chain = self.chain_of(id);
            if chain.first() != Some(&id) {
                continue;
            }
            let Some(text) = self.text(id) else { continue };
            if !text.text.contains("{fn:") {
                continue;
            }
            let b = self.canvas_bounds(id);
            let head_page = self.page_of_layer(id).unwrap_or(1);
            for (range, inner) in field_tokens(&text.text) {
                let Some(note) = inner.strip_prefix("fn:") else {
                    continue;
                };
                let at = frame_of(id, range.start).unwrap_or(0).min(chain.len() - 1);
                out.push((
                    (
                        head_page,
                        b.map_or(0.0, |b| b.y0),
                        b.map_or(0.0, |b| b.x0),
                        range.start,
                    ),
                    Footnote {
                        head: id,
                        at: range.start,
                        text: note.trim().to_string(),
                        page: self.page_of_layer(chain[at]).unwrap_or(1),
                    },
                ));
            }
        }
        out.sort_by(|a, b| {
            a.0.0
                .cmp(&b.0.0)
                .then(a.0.1.total_cmp(&b.0.1))
                .then(a.0.2.total_cmp(&b.0.2))
                .then(a.0.3.cmp(&b.0.3))
        });
        out.into_iter().map(|(_, n)| n).collect()
    }

    /// The number of the footnote that starts at byte `at` of the story whose first frame is
    /// `head`.
    pub fn footnote_number(&self, head: LayerId, at: usize) -> Option<u32> {
        self.footnotes(&|_, _| None)
            .iter()
            .position(|n| n.head == head && n.at == at)
            .map(|i| i as u32 + 1)
    }
}

/// Changes the document's title and author.
pub struct SetInfo {
    new: DocInfo,
    old: Option<DocInfo>,
}

impl SetInfo {
    pub fn new(info: DocInfo) -> Self {
        Self {
            new: info,
            old: None,
        }
    }
}

impl Command for SetInfo {
    fn label(&self) -> &str {
        "Document info"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_info(self.new.clone()));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_info(old);
        }
        Ok(())
    }
}

/// Turns facing pages on or off.
pub struct SetFacing {
    new: bool,
    old: Option<bool>,
}

impl SetFacing {
    pub fn new(on: bool) -> Self {
        Self { new: on, old: None }
    }
}

impl Command for SetFacing {
    fn label(&self) -> &str {
        "Facing pages"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_facing(self.new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_facing(old);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values<'a>(info: &'a DocInfo, target: &'a dyn Fn(&str) -> Option<u32>) -> FieldValues<'a> {
        FieldValues {
            page: "3".into(),
            pages: "9".into(),
            label: &|n| n.to_string(),
            info,
            date: "2026-10-07".into(),
            target,
            note: &|_| Some(2),
        }
    }

    #[test]
    fn fields_are_found_and_unknown_braces_are_left_alone() {
        let t = "a {page} of {pages} {nope} {page:Intro} {page:} {";
        let names: Vec<&str> = field_tokens(t).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["page", "pages", "page:Intro"]);
    }

    #[test]
    fn fields_are_filled_in_and_the_look_is_kept() {
        let info = DocInfo {
            title: "Book".into(),
            author: "Ann".into(),
            ..Default::default()
        };
        let find = |t: &str| (t == "Intro").then_some(2);
        let mut d = TextData {
            text: "{title} by {author}, p. {page}/{pages}, see {page:Intro} {page:Gone} {date}"
                .into(),
            ..TextData::default()
        };
        d.apply_style(
            0..7,
            &crate::SpanStyle {
                bold: Some(true),
                ..Default::default()
            },
        );
        assert!(d.has_any_fields());
        assert!(d.expand_all(&values(&info, &find)));
        assert_eq!(d.text, "Book by Ann, p. 3/9, see 2 ? 2026-10-07");
        assert_eq!(d.style_at(2).bold, Some(true));
        assert!(!d.has_any_fields());
    }

    #[test]
    fn footnote_marks_become_superscript_numbers() {
        assert_eq!(superscript(12), "\u{b9}\u{b2}");
        assert_eq!(superscript(907), "\u{2079}\u{2070}\u{2077}");
        let info = DocInfo::default();
        let none = |_: &str| None;
        let mut d = TextData {
            text: "Fact{fn:See the book.} and more{fn:} {fn:Second}".into(),
            ..TextData::default()
        };
        let names: Vec<&str> = field_tokens(&d.text).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["fn:See the book.", "fn:Second"]);
        assert!(d.expand_all(&values(&info, &none)));
        assert_eq!(d.text, "Fact\u{b2} and more{fn:} \u{b2}");
    }

    #[test]
    fn page_labels_follow_sections_and_facing_pages_alternate() {
        use crate::artboards::{NumStyle, PageSection};
        let mut doc = Document::new(100, 100, 72.0);
        assert_eq!(doc.page_label(0), "1");
        let mut list: Vec<crate::Artboard> = (0..6)
            .map(|i| crate::Artboard::new(format!("P{i}"), i * 100, 0, 100, 100))
            .collect();
        doc.set_artboards(list.clone());
        let labels = |d: &Document| (0..6).map(|i| d.page_label(i)).collect::<Vec<_>>();
        assert_eq!(labels(&doc), ["1", "2", "3", "4", "5", "6"]);
        // Roman front matter for the first two pages, then page 1 again from the third.
        list[0].section = Some(PageSection {
            style: NumStyle::LowerRoman,
            start: 1,
        });
        list[2].section = Some(PageSection {
            style: NumStyle::Arabic,
            start: 1,
        });
        doc.set_artboards(list);
        assert_eq!(labels(&doc), ["i", "ii", "1", "2", "3", "4"]);
        assert_eq!(doc.page_label_of(4), "2");
        assert!(!doc.is_left_page(1));
        doc.set_facing(true);
        assert!(!doc.is_left_page(0) && doc.is_left_page(1) && !doc.is_left_page(2));
        let a = crate::Artboard {
            margins: [10, 5, 30, 5],
            ..crate::Artboard::new("x", 0, 0, 100, 100)
        };
        assert_eq!(a.live_area_for(false).x0, 10.0);
        assert_eq!(a.live_area_for(true).x0, 30.0);
        assert_eq!(a.live_area_for(true).x1, 90.0);
    }

    #[test]
    fn dates_are_worked_out_from_days() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(civil_date(20_733), "2026-10-07");
    }

    #[test]
    fn terms_are_found_as_whole_words_in_any_case() {
        let t = "Cat and cats, the CAT. concat cat";
        assert_eq!(find_term(t, "cat"), vec![0, 18, 30]);
        assert_eq!(find_term("a red car", "red car"), vec![2]);
        assert!(find_term("x", "").is_empty());
    }

    #[test]
    fn page_lists_join_runs_of_three() {
        let n = |p: u32| p.to_string();
        assert_eq!(page_list(&[2, 5, 6, 7, 9, 10], &n), "2, 5-7, 9, 10");
        assert_eq!(page_list(&[], &n), "");
        let roman = |p: u32| crate::artboards::NumStyle::LowerRoman.format(p);
        assert_eq!(page_list(&[1, 2, 3], &roman), "i-iii");
    }

    #[test]
    fn paragraphs_split_at_line_breaks() {
        assert_eq!(paragraph_ranges("ab\n\ncd"), vec![0..2, 3..3, 4..6]);
    }
}
