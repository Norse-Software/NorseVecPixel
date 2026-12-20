//! Table styles: named looks for whole tables, kept in the document's style sheet. A style says
//! how the lines look, how much room the cells have, how many rows are the header, the fills of
//! the header and of every second body row, and the look of the letters in header and body cells.
//! Applying one is a one-click change of a table; it copies the values (a table does not stay
//! linked to its style) and resets the fills and letter looks of single cells so the style shows
//! everywhere.

use crate::styles::{MAX_STYLES, StyleSheet, clean_name};
use crate::table::TableData;
use crate::text::{SpanStyle, TextData};

/// A named look for a table.
#[derive(Clone, Debug, PartialEq)]
pub struct TableStyle {
    pub id: u32,
    pub name: String,
    pub border_width: f32,
    pub border_color: [u8; 4],
    pub padding: f32,
    pub header_rows: u16,
    pub header_fill: Option<[u8; 4]>,
    pub band_fill: Option<[u8; 4]>,
    /// The letters of header cells and of the other cells (only the set fields change a cell).
    pub header_text: SpanStyle,
    pub body_text: SpanStyle,
}

/// Sets the fields `look` names on all of `text`.
fn apply_look(text: &mut TextData, look: &SpanStyle) {
    if let Some(v) = look.bold {
        text.bold = v;
    }
    if let Some(v) = look.italic {
        text.italic = v;
    }
    if let Some(v) = look.color {
        text.color = v;
    }
    if let Some(v) = look.size {
        text.size = v;
    }
    if let Some(v) = &look.family {
        text.family = v.clone();
    }
    // Letters with a look of their own would hide the cell's.
    text.spans.clear();
}

/// The fields of a cell's text a style cares about.
fn look_of(text: &TextData) -> SpanStyle {
    SpanStyle {
        bold: Some(text.bold),
        italic: Some(text.italic),
        color: Some(text.color),
        size: Some(text.size),
        family: (!text.family.is_empty()).then(|| text.family.clone()),
        ..SpanStyle::default()
    }
}

impl TableStyle {
    /// A style that matches how `t` looks now.
    pub fn from_table(name: &str, t: &TableData) -> Self {
        let header = (t.header_rows > 0).then(|| t.cell(0, 0)).flatten();
        let body = t.cell(usize::from(t.header_rows).min(t.rows() - 1), 0);
        let body_look = body.map(|c| look_of(&c.text)).unwrap_or_default();
        Self {
            id: 0,
            name: clean_name(name),
            border_width: t.border_width,
            border_color: t.border_color,
            padding: t.padding,
            header_rows: t.header_rows,
            header_fill: t.header_fill,
            band_fill: t.band_fill,
            header_text: header.map_or_else(|| body_look.clone(), |c| look_of(&c.text)),
            body_text: body_look,
        }
    }

    /// Brings every value into range.
    pub fn sanitize(&mut self) {
        self.name = clean_name(&self.name);
        let fix = |v: &mut f32, lo: f32, hi: f32, fb: f32| {
            *v = if v.is_finite() { v.clamp(lo, hi) } else { fb };
        };
        fix(&mut self.border_width, 0.0, 100.0, 2.0);
        fix(&mut self.padding, 0.0, 500.0, 8.0);
        self.header_rows = self.header_rows.min(crate::table::MAX_TABLE_ROWS as u16);
        for l in [&mut self.header_text, &mut self.body_text] {
            l.style = None;
            l.features = None;
            l.tame();
        }
    }

    /// Applies the style to a table.
    pub fn apply(&self, t: &mut TableData) {
        t.border_width = self.border_width;
        t.border_color = self.border_color;
        t.padding = self.padding;
        t.header_rows = self.header_rows.min(t.rows() as u16);
        t.header_fill = self.header_fill;
        t.band_fill = self.band_fill;
        let header = usize::from(t.header_rows);
        let cols = t.cols();
        for (i, cell) in t.cells.iter_mut().enumerate() {
            cell.fill = None;
            let look = if i / cols < header {
                &self.header_text
            } else {
                &self.body_text
            };
            apply_look(&mut cell.text, look);
        }
        t.sanitize();
    }
}

impl StyleSheet {
    pub fn table_style(&self, id: u32) -> Option<&TableStyle> {
        self.tables.iter().find(|s| s.id == id)
    }

    pub fn table_style_named(&self, name: &str) -> Option<&TableStyle> {
        self.tables.iter().find(|s| s.name == name)
    }

    fn unique_table_name(&self, name: &str) -> String {
        let base = clean_name(name);
        let mut n = base.clone();
        let mut k = 2;
        while self.tables.iter().any(|s| s.name == n) {
            n = format!("{base} {k}");
            k += 1;
        }
        n
    }

    /// Adds a table style and returns its id (`None` when the sheet is full).
    pub fn add_table_style(&mut self, mut style: TableStyle) -> Option<u32> {
        if self.tables.len() >= MAX_STYLES {
            return None;
        }
        style.sanitize();
        style.name = self.unique_table_name(&style.name);
        style.id = self.take_id();
        let id = style.id;
        self.tables.push(style);
        Some(id)
    }

    pub fn remove_table_style(&mut self, id: u32) {
        self.tables.retain(|s| s.id != id);
    }

    pub fn rename_table_style(&mut self, id: u32, name: &str) {
        let new = clean_name(name);
        if self.tables.iter().any(|s| s.id != id && s.name == new) {
            return;
        }
        if let Some(s) = self.tables.iter_mut().find(|s| s.id == id) {
            s.name = new;
        }
    }

    /// Replaces a style's values (name and id stay).
    pub fn redefine_table_style(&mut self, id: u32, from: &TableStyle) {
        if let Some(s) = self.tables.iter_mut().find(|s| s.id == id) {
            let (id, name) = (s.id, s.name.clone());
            *s = from.clone();
            s.id = id;
            s.name = name;
            s.sanitize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled() -> TableData {
        let mut t = TableData::new(4, 2, 100.0, 40.0);
        t.header_rows = 1;
        t.header_fill = Some([10, 20, 30, 255]);
        t.band_fill = Some([200, 200, 200, 255]);
        t.border_width = 4.0;
        t.border_color = [9, 9, 9, 255];
        t.padding = 12.0;
        for c in 0..2 {
            let h = &mut t.cell_mut(0, c).unwrap().text;
            h.bold = true;
            h.color = [255, 255, 255, 255];
            h.size = 40.0;
        }
        t
    }

    #[test]
    fn a_style_made_from_a_table_restyles_another_with_one_call() {
        let source = styled();
        let style = TableStyle::from_table("Report", &source);
        assert_eq!(style.header_text.bold, Some(true));
        assert_eq!(style.body_text.bold, Some(false));
        let mut sheet = StyleSheet::default();
        let id = sheet.add_table_style(style).unwrap();
        // Same name again gets a number; ids are not reused after a removal.
        let id2 = sheet
            .add_table_style(TableStyle::from_table("Report", &source))
            .unwrap();
        assert_eq!(sheet.table_style(id2).unwrap().name, "Report 2");
        sheet.remove_table_style(id2);
        let id3 = sheet
            .add_table_style(TableStyle::from_table("x", &source))
            .unwrap();
        assert!(id3 > id2 && id2 > id);

        let mut other = TableData::new(5, 3, 90.0, 30.0);
        other.cell_mut(2, 1).unwrap().fill = Some([1, 1, 1, 255]);
        other.cell_mut(2, 1).unwrap().text.text = "keep me".into();
        sheet.table_style(id).unwrap().apply(&mut other);
        assert_eq!(other.header_rows, 1);
        assert_eq!(other.header_fill, Some([10, 20, 30, 255]));
        assert_eq!(other.border_width, 4.0);
        assert!(other.cell(0, 2).unwrap().text.bold);
        assert_eq!(other.cell(0, 2).unwrap().text.size, 40.0);
        assert!(!other.cell(1, 0).unwrap().text.bold);
        // Single-cell fills are reset, text is kept, the grid is not touched.
        assert_eq!(other.cell(2, 1).unwrap().fill, None);
        assert_eq!(other.cell(2, 1).unwrap().text.text, "keep me");
        assert_eq!((other.rows(), other.cols()), (5, 3));
    }

    #[test]
    fn hostile_styles_are_tamed() {
        let mut s = TableStyle::from_table("x", &styled());
        s.border_width = f32::NAN;
        s.padding = 1e30;
        s.header_rows = 60000;
        s.body_text.size = Some(f32::INFINITY);
        s.name = "\u{0}\u{7}".into();
        s.sanitize();
        assert_eq!(s.border_width, 2.0);
        assert_eq!(s.padding, 500.0);
        assert!(s.header_rows <= 200);
        assert_eq!(s.body_text.size, Some(64.0));
        assert_eq!(s.name, "Style");
        let mut t = TableData::new(2, 2, 100.0, 40.0);
        s.apply(&mut t);
        assert!(t.header_rows <= 2);
    }

    #[test]
    fn rename_refuses_a_taken_name_and_redefine_keeps_identity() {
        let mut sheet = StyleSheet::default();
        let a = sheet
            .add_table_style(TableStyle::from_table("A", &styled()))
            .unwrap();
        let b = sheet
            .add_table_style(TableStyle::from_table("B", &styled()))
            .unwrap();
        sheet.rename_table_style(b, "A");
        assert_eq!(sheet.table_style(b).unwrap().name, "B");
        let mut plain = TableStyle::from_table("zzz", &TableData::new(2, 2, 10.0, 10.0));
        plain.id = 999;
        sheet.redefine_table_style(a, &plain);
        let s = sheet.table_style(a).unwrap();
        assert_eq!((s.id, s.name.as_str(), s.header_rows), (a, "A", 0));
    }
}
