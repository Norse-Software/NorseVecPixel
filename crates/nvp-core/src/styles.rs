//! Text styles: named looks that text layers refer to. A paragraph style sets how a paragraph is
//! laid out and what its letters look like; a character style sets the look of a part of the
//! text. A style may be based on another of its kind and then only says what differs.
//!
//! The sheet belongs to the document. Text refers to a style by its id (`ParaFormat::style`,
//! `SpanStyle::style`), and `TextData::resolved` spells everything out for the renderer.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::text::{ParaFormat, SpanStyle};

/// Most styles of each kind a document keeps.
pub const MAX_STYLES: usize = 200;
/// Longest chain of "based on" followed.
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub struct CharStyle {
    pub id: u32,
    pub name: String,
    pub based_on: Option<u32>,
    pub look: SpanStyle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParaStyle {
    pub id: u32,
    pub name: String,
    pub based_on: Option<u32>,
    /// Indents, space, alignment and line spacing.
    pub format: ParaFormat,
    /// The look of the letters in the paragraph.
    pub look: SpanStyle,
}

/// All styles of a document. Ids are shared by both kinds and never reused within a sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSheet {
    pub chars: Vec<CharStyle>,
    pub paras: Vec<ParaStyle>,
    /// Named looks for whole tables (see `tablestyle`).
    pub tables: Vec<crate::tablestyle::TableStyle>,
    next_id: u32,
}

/// A name that is safe to show and save.
pub fn clean_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
    let s = s.trim().to_string();
    if s.is_empty() { "Style".to_string() } else { s }
}

impl StyleSheet {
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty() && self.paras.is_empty() && self.tables.is_empty()
    }

    pub(crate) fn take_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn char_style(&self, id: u32) -> Option<&CharStyle> {
        self.chars.iter().find(|s| s.id == id)
    }

    pub fn para_style(&self, id: u32) -> Option<&ParaStyle> {
        self.paras.iter().find(|s| s.id == id)
    }

    /// Adds a character style and returns its id (`None` when the sheet is full).
    pub fn add_char(&mut self, name: &str, look: SpanStyle, based_on: Option<u32>) -> Option<u32> {
        if self.chars.len() >= MAX_STYLES {
            return None;
        }
        let id = self.take_id();
        self.chars.push(CharStyle {
            id,
            name: self.unique_name(name),
            based_on: based_on.filter(|b| self.char_style(*b).is_some()),
            look: SpanStyle {
                style: None,
                ..look
            },
        });
        Some(id)
    }

    pub fn add_para(
        &mut self,
        name: &str,
        format: ParaFormat,
        look: SpanStyle,
        based_on: Option<u32>,
    ) -> Option<u32> {
        if self.paras.len() >= MAX_STYLES {
            return None;
        }
        let id = self.take_id();
        self.paras.push(ParaStyle {
            id,
            name: self.unique_name(name),
            based_on: based_on.filter(|b| self.para_style(*b).is_some()),
            format: ParaFormat {
                style: None,
                ..format
            },
            look: SpanStyle {
                style: None,
                ..look
            },
        });
        Some(id)
    }

    /// `name`, with a number added when another style already has it.
    fn unique_name(&self, name: &str) -> String {
        let base = clean_name(name);
        let taken = |n: &str| {
            self.chars.iter().any(|s| s.name == n) || self.paras.iter().any(|s| s.name == n)
        };
        let mut n = base.clone();
        let mut k = 2;
        while taken(&n) {
            n = format!("{base} {k}");
            k += 1;
        }
        n
    }

    pub fn rename(&mut self, id: u32, name: &str) {
        let new = clean_name(name);
        let clash = self
            .chars
            .iter()
            .map(|s| (s.id, &s.name))
            .chain(self.paras.iter().map(|s| (s.id, &s.name)))
            .any(|(i, n)| i != id && *n == new);
        let new = if clash { self.unique_name(&new) } else { new };
        if let Some(s) = self.chars.iter_mut().find(|s| s.id == id) {
            s.name = new;
        } else if let Some(s) = self.paras.iter_mut().find(|s| s.id == id) {
            s.name = new;
        }
    }

    /// Removes a style; styles based on it become independent of it.
    pub fn remove(&mut self, id: u32) {
        self.chars.retain(|s| s.id != id);
        self.paras.retain(|s| s.id != id);
        for s in &mut self.chars {
            if s.based_on == Some(id) {
                s.based_on = None;
            }
        }
        for s in &mut self.paras {
            if s.based_on == Some(id) {
                s.based_on = None;
            }
        }
    }

    /// Whether basing style `id` on `parent` would make a loop (or `parent` is `id` itself).
    pub fn would_loop(&self, id: u32, parent: u32) -> bool {
        let mut cur = Some(parent);
        for _ in 0..=MAX_DEPTH {
            match cur {
                None => return false,
                Some(c) if c == id => return true,
                Some(c) => {
                    cur = self
                        .char_style(c)
                        .map(|s| s.based_on)
                        .or_else(|| self.para_style(c).map(|s| s.based_on))
                        .flatten();
                }
            }
        }
        true
    }

    /// Sets what style `id` is based on (ignored when it would make a loop or the parent is of
    /// the other kind).
    pub fn set_based_on(&mut self, id: u32, parent: Option<u32>) {
        if let Some(p) = parent
            && (self.would_loop(id, p)
                || (self.char_style(id).is_some() && self.char_style(p).is_none())
                || (self.para_style(id).is_some() && self.para_style(p).is_none()))
        {
            return;
        }
        if let Some(s) = self.chars.iter_mut().find(|s| s.id == id) {
            s.based_on = parent;
        } else if let Some(s) = self.paras.iter_mut().find(|s| s.id == id) {
            s.based_on = parent;
        }
    }

    /// The look of character style `id` with everything it is based on spelled out. An unknown
    /// id gives a plain look.
    pub fn resolve_char(&self, id: u32) -> SpanStyle {
        let mut chain = Vec::new();
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some(s) = self.char_style(c) else { break };
            if chain.len() >= MAX_DEPTH || chain.contains(&c) {
                break;
            }
            chain.push(c);
            cur = s.based_on;
        }
        chain
            .iter()
            .rev()
            .filter_map(|c| self.char_style(*c))
            .fold(SpanStyle::default(), |acc, s| acc.merged(&s.look))
    }

    /// The settings and letter look of paragraph style `id`, everything it is based on included.
    pub fn resolve_para(&self, id: u32) -> (ParaFormat, SpanStyle) {
        let mut chain = Vec::new();
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some(s) = self.para_style(c) else { break };
            if chain.len() >= MAX_DEPTH || chain.contains(&c) {
                break;
            }
            chain.push(c);
            cur = s.based_on;
        }
        chain.iter().rev().filter_map(|c| self.para_style(*c)).fold(
            (ParaFormat::default(), SpanStyle::default()),
            |(f, l), s| (f.merged(&s.format), l.merged(&s.look)),
        )
    }

    /// Brings a sheet that came from a file into a safe shape: bounded, unique ids, tidy names,
    /// loops in "based on" cut, values in range.
    pub fn sanitize(&mut self) {
        self.chars.truncate(MAX_STYLES);
        self.paras.truncate(MAX_STYLES);
        self.tables.truncate(MAX_STYLES);
        let mut seen: Vec<u32> = Vec::new();
        self.chars.retain(|s| {
            let fresh = s.id != 0 && !seen.contains(&s.id);
            seen.push(s.id);
            fresh
        });
        self.paras.retain(|s| {
            let fresh = s.id != 0 && !seen.contains(&s.id);
            seen.push(s.id);
            fresh
        });
        self.tables.retain(|s| {
            let fresh = s.id != 0 && !seen.contains(&s.id);
            seen.push(s.id);
            fresh
        });
        for s in &mut self.tables {
            s.sanitize();
        }
        for s in &mut self.chars {
            s.name = clean_name(&s.name);
            s.look.style = None;
            s.look.tame();
        }
        for s in &mut self.paras {
            s.name = clean_name(&s.name);
            s.look.style = None;
            s.look.tame();
            s.format.style = None;
            s.format.tame();
        }
        let char_ids: Vec<u32> = self.chars.iter().map(|s| s.id).collect();
        let para_ids: Vec<u32> = self.paras.iter().map(|s| s.id).collect();
        for s in &mut self.chars {
            s.based_on = s.based_on.filter(|b| char_ids.contains(b) && *b != s.id);
        }
        for s in &mut self.paras {
            s.based_on = s.based_on.filter(|b| para_ids.contains(b) && *b != s.id);
        }
        // Cut every loop where it closes.
        for i in 0..self.chars.len() {
            let (id, parent) = (self.chars[i].id, self.chars[i].based_on);
            if let Some(p) = parent {
                self.chars[i].based_on = None;
                if !self.would_loop(id, p) {
                    self.chars[i].based_on = Some(p);
                }
            }
        }
        for i in 0..self.paras.len() {
            let (id, parent) = (self.paras[i].id, self.paras[i].based_on);
            if let Some(p) = parent {
                self.paras[i].based_on = None;
                if !self.would_loop(id, p) {
                    self.paras[i].based_on = Some(p);
                }
            }
        }
        self.next_id = seen.into_iter().max().unwrap_or(0).max(self.next_id);
    }
}

/// Replaces the document's style sheet (undoable).
pub struct SetStyles {
    new: StyleSheet,
    old: Option<StyleSheet>,
}

impl SetStyles {
    pub fn new(sheet: StyleSheet) -> Self {
        Self {
            new: sheet,
            old: None,
        }
    }
}

impl Command for SetStyles {
    fn label(&self) -> &str {
        "Change text styles"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_styles(self.new.clone()));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_styles(old);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::text::{TextAlign, TextData};

    fn look(bold: bool, color: [u8; 4]) -> SpanStyle {
        SpanStyle {
            bold: Some(bold),
            color: Some(color),
            ..SpanStyle::default()
        }
    }

    #[test]
    fn styles_inherit_from_the_one_they_are_based_on_and_loops_are_refused() {
        let mut sheet = StyleSheet::default();
        let body = sheet
            .add_para(
                "Body",
                ParaFormat {
                    left_indent: Some(10.0),
                    line_spacing: Some(1.4),
                    ..ParaFormat::default()
                },
                SpanStyle {
                    size: Some(20.0),
                    ..SpanStyle::default()
                },
                None,
            )
            .expect("room");
        let quote = sheet
            .add_para(
                "Quote",
                ParaFormat {
                    left_indent: Some(40.0),
                    align: Some(TextAlign::Right),
                    ..ParaFormat::default()
                },
                SpanStyle {
                    italic: Some(true),
                    ..SpanStyle::default()
                },
                Some(body),
            )
            .expect("room");
        let (f, l) = sheet.resolve_para(quote);
        assert_eq!(f.left_indent, Some(40.0), "the quote's own value wins");
        assert_eq!(f.line_spacing, Some(1.4), "the rest comes from Body");
        assert_eq!((l.size, l.italic), (Some(20.0), Some(true)));

        // Basing Body on Quote would close a loop; so would basing it on itself.
        sheet.set_based_on(body, Some(quote));
        assert_eq!(sheet.para_style(body).expect("body").based_on, None);
        sheet.set_based_on(body, Some(body));
        assert_eq!(sheet.para_style(body).expect("body").based_on, None);
        // A paragraph style cannot be based on a character style.
        let accent = sheet
            .add_char("Accent", look(true, [200, 0, 0, 255]), None)
            .expect("room");
        sheet.set_based_on(quote, Some(accent));
        assert_eq!(sheet.para_style(quote).expect("quote").based_on, Some(body));

        // Names are kept unique, and cleaned.
        let again = sheet
            .add_char("Accent", SpanStyle::default(), None)
            .expect("room");
        assert_eq!(sheet.char_style(again).expect("style").name, "Accent 2");
        sheet.rename(again, "  \u{7}Em\u{0}phasis ");
        assert_eq!(sheet.char_style(again).expect("style").name, "Emphasis");
        assert_eq!(clean_name(" \u{1} "), "Style");

        // Removing a style frees the ones based on it; unknown ids resolve to nothing.
        sheet.remove(body);
        assert_eq!(sheet.para_style(quote).expect("quote").based_on, None);
        assert_eq!(
            sheet.resolve_para(body),
            (ParaFormat::default(), SpanStyle::default())
        );
        assert_eq!(sheet.resolve_char(999), SpanStyle::default());
    }

    #[test]
    fn a_damaged_sheet_from_a_file_is_made_safe() {
        let mut sheet = StyleSheet::default();
        let mk = |id, based| CharStyle {
            id,
            name: "\u{7}".into(),
            based_on: based,
            look: SpanStyle {
                size: Some(f32::NAN),
                style: Some(3),
                ..SpanStyle::default()
            },
        };
        // Ids 0 and a duplicate, a loop 2 -> 3 -> 2, a style based on itself, one on nothing.
        sheet.chars = vec![
            mk(0, None),
            mk(1, Some(1)),
            mk(2, Some(3)),
            mk(3, Some(2)),
            mk(3, None),
            mk(5, Some(77)),
        ];
        sheet.sanitize();
        let ids: Vec<u32> = sheet.chars.iter().map(|s| s.id).collect();
        assert_eq!(ids, [1, 2, 3, 5]);
        assert!(
            sheet
                .chars
                .iter()
                .all(|s| s.name == "Style" && s.look.style.is_none())
        );
        assert_eq!(sheet.chars[0].based_on, None);
        assert_eq!(sheet.chars[3].based_on, None);
        // The loop is cut somewhere: resolving it terminates and no style is its own ancestor.
        let _ = sheet.resolve_char(2);
        assert!(!(sheet.chars[1].based_on == Some(3) && sheet.chars[2].based_on == Some(2)));
        assert_eq!(sheet.chars[0].look.size, Some(64.0));
        // New styles get ids above everything seen.
        let id = sheet
            .add_char("x", SpanStyle::default(), None)
            .expect("room");
        assert!(id > 5);
    }

    #[test]
    fn text_is_spelled_out_with_styles_below_direct_formatting() {
        let mut sheet = StyleSheet::default();
        let head = sheet
            .add_para(
                "Head",
                ParaFormat {
                    space_after: Some(8.0),
                    left_indent: Some(5.0),
                    ..ParaFormat::default()
                },
                look(true, [10, 20, 30, 255]),
                None,
            )
            .expect("room");
        let red = sheet
            .add_char("Red", look(false, [255, 0, 0, 255]), None)
            .expect("room");

        let mut t = TextData {
            text: "Title\nbody text here".into(),
            ..TextData::default()
        };
        assert!(!t.uses_styles());
        // The first paragraph follows Head; "text" in the second follows Red, and "here" is
        // coloured by hand (a direct setting beats the style).
        t.set_para_style(0..0, Some(head));
        t.set_char_style(11..15, Some(red));
        t.apply_style(
            16..20,
            &SpanStyle {
                color: Some([0, 255, 0, 255]),
                ..SpanStyle::default()
            },
        );
        assert!(t.uses_styles());
        // Direct paragraph settings beat the paragraph style.
        t.apply_para(
            0..0,
            &ParaFormat {
                left_indent: Some(99.0),
                ..ParaFormat::default()
            },
        );
        let r = t.resolved(&sheet);
        assert!(!r.uses_styles(), "everything is spelled out");
        assert_eq!(r.text, t.text);
        assert_eq!(r.para_format(0).left_indent, Some(99.0));
        assert_eq!(r.para_format(0).space_after, Some(8.0));
        assert_eq!(r.para_format(1), ParaFormat::default());
        assert_eq!(r.style_at(2).bold, Some(true), "paragraph style look");
        assert_eq!(r.style_at(2).color, Some([10, 20, 30, 255]));
        assert_eq!(r.style_at(12).bold, Some(false), "character style");
        assert_eq!(r.style_at(12).color, Some([255, 0, 0, 255]));
        assert_eq!(
            r.style_at(17).color,
            Some([0, 255, 0, 255]),
            "direct beats style"
        );
        assert_eq!(
            r.style_at(7).color,
            Some([0, 0, 0, 255]),
            "plain text keeps the layer's"
        );

        // Applying a character style drops the direct formatting that was on the part.
        t.set_char_style(16..20, Some(red));
        assert_eq!(
            t.resolved(&sheet).style_at(17).color,
            Some([255, 0, 0, 255])
        );
        // Clearing direct formatting keeps the style; a style that is gone is simply ignored.
        t.apply_style(11..15, &look(true, [1, 2, 3, 255]));
        t.clear_char_overrides(11..15);
        assert_eq!(
            t.resolved(&sheet).style_at(12).color,
            Some([255, 0, 0, 255])
        );
        let mut gone = sheet.clone();
        gone.remove(red);
        assert_eq!(t.resolved(&gone).style_at(12).color, Some([0, 0, 0, 255]));
        t.drop_style(red);
        t.drop_style(head);
        assert!(!t.uses_styles() && t.spans.is_empty());
        assert_eq!(t.paras.len(), 2, "the direct indent is still there");
    }

    #[test]
    fn the_style_sheet_changes_with_undo_and_counts_as_a_change() {
        let mut doc = crate::Document::new(10, 10, 72.0);
        let mut h = History::new();
        let r0 = doc.revision();
        let mut sheet = StyleSheet::default();
        sheet
            .add_char("A", SpanStyle::default(), None)
            .expect("room");
        h.execute(Box::new(SetStyles::new(sheet.clone())), &mut doc)
            .expect("set");
        assert_eq!(doc.styles(), &sheet);
        assert!(doc.revision() > r0);
        h.undo(&mut doc).expect("undo");
        assert!(doc.styles().is_empty());
        h.redo(&mut doc).expect("redo");
        assert_eq!(doc.styles().chars.len(), 1);
        // A sheet loaded from a file is sanitised and is not an edit.
        let r1 = doc.revision();
        let bad = StyleSheet {
            chars: vec![CharStyle {
                id: 0,
                name: "x".into(),
                based_on: None,
                look: SpanStyle::default(),
            }],
            ..StyleSheet::default()
        };
        doc.load_styles(bad);
        assert!(doc.styles().chars.is_empty());
        assert_eq!(doc.revision(), r1);
    }
}
