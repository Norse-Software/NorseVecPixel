//! Tables. A table is a pixel layer whose pixels are the drawn table, plus a `TableData` record:
//! the grid (column widths, minimum row heights), the cells (their text and look, merged
//! cells), and the lines, fills, header and banding. Row heights grow with the text in them when
//! the table is laid out; the record keeps only the minimum.

use crate::document::{DocError, Document, Removed};
use crate::frame::VAlign;
use crate::history::Command;
use crate::layer::{LayerId, LayerKind};
use crate::pixels::TiledImage;
use crate::text::TextData;
use crate::transform::Transform;

pub const MAX_TABLE_ROWS: usize = 200;
pub const MAX_TABLE_COLS: usize = 40;
/// Smallest column width and row height.
pub const MIN_CELL: f32 = 8.0;
pub const MAX_CELL: f32 = 10_000.0;

/// One cell of the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// What it says and the look of the letters (one look for the whole cell).
    pub text: TextData,
    pub fill: Option<[u8; 4]>,
    pub valign: VAlign,
    /// How many rows and columns this cell covers (1 for an ordinary cell).
    pub row_span: u16,
    pub col_span: u16,
    /// The cell that covers this one, when it is part of a merged cell.
    pub merged_into: Option<(u16, u16)>,
    /// The formula this cell shows the value of (`=SUM(A1:A3)`); its text is the value.
    pub formula: Option<String>,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: TextData {
                size: 32.0,
                ..TextData::default()
            },
            fill: None,
            valign: VAlign::Top,
            row_span: 1,
            col_span: 1,
            merged_into: None,
            formula: None,
        }
    }
}

/// A table.
#[derive(Clone, Debug, PartialEq)]
pub struct TableData {
    pub col_widths: Vec<f32>,
    /// Minimum heights; a row is taller when its text needs it.
    pub row_heights: Vec<f32>,
    /// Row by row, `rows * cols` of them.
    pub cells: Vec<Cell>,
    /// Width of every line of the grid (0: no lines) and their colour.
    pub border_width: f32,
    pub border_color: [u8; 4],
    /// Space between a cell's edge and its text.
    pub padding: f32,
    /// The first rows are a header (filled with `header_fill`).
    pub header_rows: u16,
    pub header_fill: Option<[u8; 4]>,
    /// Every second row below the header gets this fill.
    pub band_fill: Option<[u8; 4]>,
}

impl TableData {
    /// An empty table of `rows` x `cols` cells of the given size.
    pub fn new(rows: usize, cols: usize, col_width: f32, row_height: f32) -> Self {
        let (rows, cols) = (rows.clamp(1, MAX_TABLE_ROWS), cols.clamp(1, MAX_TABLE_COLS));
        let mut t = Self {
            col_widths: vec![col_width; cols],
            row_heights: vec![row_height; rows],
            cells: vec![Cell::default(); rows * cols],
            border_width: 2.0,
            border_color: [0, 0, 0, 255],
            padding: 8.0,
            header_rows: 0,
            header_fill: None,
            band_fill: None,
        };
        t.sanitize();
        t
    }

    /// A table from text: a line per row, cells separated by tabs (or, when there are no tabs,
    /// by semicolons or commas). Quoted cells ("a, b") keep their separators.
    pub fn from_text(text: &str, col_width: f32, row_height: f32) -> Option<Self> {
        let lines: Vec<&str> = text
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return None;
        }
        let sep = if text.contains('\t') {
            '\t'
        } else if text.contains(';') {
            ';'
        } else {
            ','
        };
        let rows: Vec<Vec<String>> = lines.iter().map(|l| split_line(l, sep)).collect();
        let cols = rows.iter().map(Vec::len).max().unwrap_or(1);
        // A single value is not a table.
        if rows.len() == 1 && cols == 1 {
            return None;
        }
        let mut t = Self::new(rows.len(), cols, col_width, row_height);
        let (r, c) = (t.rows(), t.cols());
        for (ri, row) in rows.iter().take(r).enumerate() {
            for (ci, v) in row.iter().take(c).enumerate() {
                t.cells[ri * c + ci].text.text = v.clone();
            }
        }
        Some(t)
    }

    pub fn rows(&self) -> usize {
        self.row_heights.len()
    }

    pub fn cols(&self) -> usize {
        self.col_widths.len()
    }

    pub fn cell(&self, r: usize, c: usize) -> Option<&Cell> {
        (r < self.rows() && c < self.cols()).then(|| &self.cells[r * self.cols() + c])
    }

    pub fn cell_mut(&mut self, r: usize, c: usize) -> Option<&mut Cell> {
        let cols = self.cols();
        (r < self.rows() && c < cols).then(|| &mut self.cells[r * cols + c])
    }

    /// The cell that shows the content at (`r`, `c`): the cell itself, or the merged cell that
    /// covers it.
    pub fn origin(&self, r: usize, c: usize) -> (usize, usize) {
        match self.cell(r, c).and_then(|x| x.merged_into) {
            Some((a, b)) => (usize::from(a), usize::from(b)),
            None => (r, c),
        }
    }

    /// Brings everything into range and makes the cell list match the grid; repairs merges.
    pub fn sanitize(&mut self) {
        self.col_widths.truncate(MAX_TABLE_COLS);
        self.row_heights.truncate(MAX_TABLE_ROWS);
        if self.col_widths.is_empty() {
            self.col_widths.push(200.0);
        }
        if self.row_heights.is_empty() {
            self.row_heights.push(80.0);
        }
        let tame = |v: &mut f32, lo: f32, hi: f32, fallback: f32| {
            *v = if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            };
        };
        for w in &mut self.col_widths {
            tame(w, MIN_CELL, MAX_CELL, 200.0);
        }
        for h in &mut self.row_heights {
            tame(h, MIN_CELL, MAX_CELL, 80.0);
        }
        tame(&mut self.border_width, 0.0, 100.0, 2.0);
        tame(&mut self.padding, 0.0, 500.0, 8.0);
        let (rows, cols) = (self.rows(), self.cols());
        self.cells.resize_with(rows * cols, Cell::default);
        self.header_rows = self.header_rows.min(rows as u16);
        for c in &mut self.cells {
            c.text.sanitize();
            c.text.box_width = None;
            c.row_span = c.row_span.max(1);
            c.col_span = c.col_span.max(1);
        }
        self.fix_merges();
        self.recalc();
    }

    /// Makes the merged cells consistent: a span stays inside the grid and does not run over
    /// another merged cell; every covered cell points at its origin and holds no text.
    pub fn fix_merges(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        for c in &mut self.cells {
            c.merged_into = None;
        }
        for r in 0..rows {
            for c in 0..cols {
                if self.cells[r * cols + c].merged_into.is_some() {
                    continue;
                }
                let (mut rs, mut cs) = (
                    usize::from(self.cells[r * cols + c].row_span).min(rows - r),
                    usize::from(self.cells[r * cols + c].col_span).min(cols - c),
                );
                // Shrink until the rectangle is free of other merged cells and covered cells.
                'fit: loop {
                    for rr in r..r + rs {
                        for cc in c..c + cs {
                            if (rr, cc) == (r, c) {
                                continue;
                            }
                            let other = &self.cells[rr * cols + cc];
                            if other.merged_into.is_some()
                                || other.row_span > 1
                                || other.col_span > 1
                            {
                                if rs > 1 {
                                    rs -= 1;
                                } else {
                                    cs -= 1;
                                }
                                continue 'fit;
                            }
                        }
                    }
                    break;
                }
                self.cells[r * cols + c].row_span = rs as u16;
                self.cells[r * cols + c].col_span = cs as u16;
                for rr in r..r + rs {
                    for cc in c..c + cs {
                        if (rr, cc) != (r, c) {
                            let cell = &mut self.cells[rr * cols + cc];
                            cell.merged_into = Some((r as u16, c as u16));
                            cell.text.text.clear();
                            cell.formula = None;
                            cell.row_span = 1;
                            cell.col_span = 1;
                        }
                    }
                }
            }
        }
    }

    /// Makes the cells from (`r0`, `c0`) to (`r1`, `c1`) one cell (the top-left one keeps its
    /// text; text of the others is dropped).
    pub fn merge(&mut self, r0: usize, c0: usize, r1: usize, c1: usize) {
        let (ra, rb, ca, cb) = (r0.min(r1), r0.max(r1), c0.min(c1), c0.max(c1));
        if rb >= self.rows() || cb >= self.cols() || (ra == rb && ca == cb) {
            return;
        }
        // Whatever merged cells the rectangle touches are taken apart first.
        for r in ra..=rb {
            for c in ca..=cb {
                let (or, oc) = self.origin(r, c);
                self.unmerge(or, oc);
            }
        }
        if let Some(cell) = self.cell_mut(ra, ca) {
            cell.row_span = (rb - ra + 1) as u16;
            cell.col_span = (cb - ca + 1) as u16;
        }
        self.fix_merges();
    }

    /// Takes the merged cell at (`r`, `c`) apart.
    pub fn unmerge(&mut self, r: usize, c: usize) {
        let (or, oc) = self.origin(r, c);
        if let Some(cell) = self.cell_mut(or, oc) {
            cell.row_span = 1;
            cell.col_span = 1;
        }
        self.fix_merges();
    }

    /// Undoes every merge that crosses the line before row `at` (or, for columns, `at`).
    fn unmerge_across(&mut self, rows: bool, at: usize) {
        let (nr, nc) = (self.rows(), self.cols());
        for r in 0..nr {
            for c in 0..nc {
                let cell = &self.cells[r * nc + c];
                let crosses = if rows {
                    cell.row_span > 1 && r < at && at < r + usize::from(cell.row_span)
                } else {
                    cell.col_span > 1 && c < at && at < c + usize::from(cell.col_span)
                };
                if crosses {
                    self.cells[r * nc + c].row_span = 1;
                    self.cells[r * nc + c].col_span = 1;
                }
            }
        }
        self.fix_merges();
    }

    /// Adds an empty row before row `at` (`at == rows()` adds one at the end).
    pub fn insert_row(&mut self, at: usize, height: f32) {
        if self.rows() >= MAX_TABLE_ROWS {
            return;
        }
        let at = at.min(self.rows());
        self.unmerge_across(true, at);
        let cols = self.cols();
        self.row_heights.insert(at, height);
        for _ in 0..cols {
            self.cells.insert(at * cols, Cell::default());
        }
        // The new cells were put one after another at the same index: that is the row.
        self.sanitize();
    }

    pub fn insert_col(&mut self, at: usize, width: f32) {
        if self.cols() >= MAX_TABLE_COLS {
            return;
        }
        let at = at.min(self.cols());
        self.unmerge_across(false, at);
        let (rows, cols) = (self.rows(), self.cols());
        self.col_widths.insert(at, width);
        for r in (0..rows).rev() {
            self.cells.insert(r * cols + at, Cell::default());
        }
        self.sanitize();
    }

    pub fn delete_row(&mut self, at: usize) {
        if self.rows() <= 1 || at >= self.rows() {
            return;
        }
        self.unmerge_across(true, at);
        self.unmerge_across(true, at + 1);
        let cols = self.cols();
        self.row_heights.remove(at);
        self.cells.drain(at * cols..(at + 1) * cols);
        self.sanitize();
    }

    pub fn delete_col(&mut self, at: usize) {
        if self.cols() <= 1 || at >= self.cols() {
            return;
        }
        self.unmerge_across(false, at);
        self.unmerge_across(false, at + 1);
        let (rows, cols) = (self.rows(), self.cols());
        self.col_widths.remove(at);
        for r in (0..rows).rev() {
            self.cells.remove(r * cols + at);
        }
        self.sanitize();
    }

    /// The fill a cell shows: its own, or the header's, or the band's.
    pub fn fill_of(&self, r: usize, c: usize) -> Option<[u8; 4]> {
        let (or, oc) = self.origin(r, c);
        let cell = self.cell(or, oc)?;
        cell.fill.or_else(|| {
            if or < usize::from(self.header_rows) {
                self.header_fill
            } else if (or - usize::from(self.header_rows)) % 2 == 1 {
                self.band_fill
            } else {
                None
            }
        })
    }
}

/// One line of delimited text split into cells (quotes keep separators inside a cell).
fn split_line(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => out.push(std::mem::take(&mut cur).trim().to_string()),
            c => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Adds a new table layer.
pub struct AddTable {
    name: String,
    parent: Option<LayerId>,
    data: TableData,
    pixels: Option<TiledImage>,
    transform: Transform,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddTable {
    pub fn new(
        name: impl Into<String>,
        parent: Option<LayerId>,
        data: TableData,
        pixels: TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            name: name.into(),
            parent,
            data,
            pixels: Some(pixels),
            transform,
            id: None,
            stash: None,
        }
    }

    pub fn id(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for AddTable {
    fn label(&self) -> &str {
        "Add table"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(removed) = self.stash.take() {
            return doc.restore(removed);
        }
        let pixels = self
            .pixels
            .take()
            .ok_or_else(|| DocError::Invalid("table already added".into()))?;
        let id = doc.add_layer(self.parent, self.name.clone(), LayerKind::Pixel)?;
        self.id = Some(id);
        doc.replace_pixels(id, pixels)?;
        doc.replace_table(id, Some(self.data.clone()))?;
        if let Some(l) = doc.layer_mut(id) {
            l.transform = self.transform;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Changes a table: the new record with the pixels drawn from it, or (rasterise) drops the record
/// and keeps the pixels.
pub struct SetTable {
    label: &'static str,
    layer: LayerId,
    new: Option<TableChange>,
    old: Option<TableChange>,
}

#[derive(Default)]
struct TableChange {
    data: Option<TableData>,
    pixels: Option<TiledImage>,
    transform: Option<Transform>,
}

impl SetTable {
    pub fn edit(
        layer: LayerId,
        label: &'static str,
        data: TableData,
        pixels: TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            label,
            layer,
            new: Some(TableChange {
                data: Some(data),
                pixels: Some(pixels),
                transform: Some(transform),
            }),
            old: None,
        }
    }

    pub fn rasterise(layer: LayerId) -> Self {
        Self {
            label: "Rasterise table",
            layer,
            new: Some(TableChange::default()),
            old: None,
        }
    }

    fn swap(
        doc: &mut Document,
        layer: LayerId,
        change: TableChange,
    ) -> Result<TableChange, DocError> {
        if doc.layer(layer).is_none() {
            return Err(DocError::NoSuchLayer(layer));
        }
        let pixels = match change.pixels {
            Some(p) => Some(doc.replace_pixels(layer, p)?),
            None => None,
        };
        let transform = match (change.transform, doc.layer_mut(layer)) {
            (Some(t), Some(l)) => Some(std::mem::replace(&mut l.transform, t)),
            _ => None,
        };
        let data = doc.replace_table(layer, change.data)?;
        Ok(TableChange {
            data,
            pixels,
            transform,
        })
    }
}

impl Command for SetTable {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(Self::swap(doc, self.layer, change)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self.old.take().expect("revert without apply");
        self.new = Some(Self::swap(doc, self.layer, change)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labelled(rows: usize, cols: usize) -> TableData {
        let mut t = TableData::new(rows, cols, 100.0, 40.0);
        for r in 0..rows {
            for c in 0..cols {
                t.cell_mut(r, c).unwrap().text.text = format!("{r}{c}");
            }
        }
        t
    }

    fn texts(t: &TableData) -> Vec<String> {
        t.cells.iter().map(|c| c.text.text.clone()).collect()
    }

    #[test]
    fn rows_and_columns_are_inserted_and_deleted_in_place() {
        let mut t = labelled(2, 3);
        t.insert_row(1, 50.0);
        assert_eq!((t.rows(), t.cols()), (3, 3));
        assert_eq!(texts(&t), ["00", "01", "02", "", "", "", "10", "11", "12"]);
        assert_eq!(t.row_heights, [40.0, 50.0, 40.0]);
        t.insert_col(0, 70.0);
        assert_eq!(texts(&t)[..4], ["", "00", "01", "02"]);
        assert_eq!(t.col_widths[0], 70.0);
        t.delete_col(0);
        t.delete_row(1);
        assert_eq!(texts(&t), ["00", "01", "02", "10", "11", "12"]);
        // The last row and column cannot go.
        let mut one = labelled(1, 1);
        one.delete_row(0);
        one.delete_col(0);
        assert_eq!((one.rows(), one.cols()), (1, 1));
    }

    #[test]
    fn merged_cells_cover_others_and_come_apart_again() {
        let mut t = labelled(3, 3);
        t.merge(0, 0, 1, 1);
        let o = t.cell(0, 0).unwrap();
        assert_eq!((o.row_span, o.col_span, o.text.text.as_str()), (2, 2, "00"));
        assert_eq!(t.cell(1, 1).unwrap().merged_into, Some((0, 0)));
        assert_eq!(t.cell(1, 1).unwrap().text.text, "");
        assert_eq!(t.origin(1, 0), (0, 0));
        assert_eq!(t.origin(2, 2), (2, 2));
        // Merging over a merged cell takes the old one apart first.
        t.merge(1, 1, 2, 2);
        assert_eq!(t.cell(0, 0).unwrap().row_span, 1);
        assert_eq!(t.cell(1, 1).unwrap().row_span, 2);
        // Inserting a row through a merged cell unmerges it.
        t.insert_row(2, 40.0);
        assert!(t.cells.iter().all(|c| c.row_span == 1 && c.col_span == 1));
        // Hostile spans are repaired.
        let mut bad = labelled(2, 2);
        bad.cells[0].row_span = 50;
        bad.cells[0].col_span = 50;
        bad.cells[3].row_span = 2;
        bad.sanitize();
        assert!(bad.cells[0].row_span <= 2 && bad.cells[0].col_span <= 2);
        assert_eq!(
            bad.cell(1, 1).unwrap().row_span.max(1),
            bad.cell(1, 1).unwrap().row_span
        );
    }

    #[test]
    fn tables_come_from_pasted_text() {
        let t = TableData::from_text("a\tb\tc\n1\t2\n", 100.0, 40.0).unwrap();
        assert_eq!((t.rows(), t.cols()), (2, 3));
        assert_eq!(t.cell(1, 1).unwrap().text.text, "2");
        assert_eq!(t.cell(1, 2).unwrap().text.text, "");
        let csv = TableData::from_text("name,\"x, y\"\n1,2\n", 100.0, 40.0).unwrap();
        assert_eq!(csv.cell(0, 1).unwrap().text.text, "x, y");
        assert_eq!(csv.cols(), 2);
        assert!(TableData::from_text("just one value", 100.0, 40.0).is_none());
        assert!(TableData::from_text("", 100.0, 40.0).is_none());
    }

    #[test]
    fn header_and_band_fills_follow_the_rows() {
        let mut t = labelled(4, 1);
        t.header_rows = 1;
        t.header_fill = Some([1, 1, 1, 255]);
        t.band_fill = Some([2, 2, 2, 255]);
        t.cell_mut(3, 0).unwrap().fill = Some([9, 9, 9, 255]);
        let fills: Vec<_> = (0..4).map(|r| t.fill_of(r, 0)).collect();
        assert_eq!(
            fills,
            [
                Some([1, 1, 1, 255]),
                None,
                Some([2, 2, 2, 255]),
                Some([9, 9, 9, 255])
            ]
        );
    }
}
