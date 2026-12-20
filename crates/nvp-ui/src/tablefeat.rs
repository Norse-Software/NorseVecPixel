//! Table styles, sorting, formulas and splitting a table over frames: the `Ui` side. The rules live
//! in `nvp_core` (`tablestyle`, `tablesort`, `tablecalc`, `tablesplit`); this file draws the
//! results (a changed table is drawn again by `set_table`) and records one undo step for each.

use nvp_core::tablesplit::{self, SplitError};
use nvp_core::{AddTable, LayerId, SetStyles, SetTable, TableData, TableStyle};
use nvp_text::TABLE_PAD;

use crate::app::Ui;

/// Where the pieces of a split table go.
#[derive(Clone, Debug, Default)]
pub struct SplitSpec {
    /// Frames the table flows through, in order: the first is the frame the table sits in (it
    /// only gives its room), each of the others receives the next piece at its top-left corner.
    pub frames: Vec<LayerId>,
    /// Room of every piece when there are no frames (pieces go side by side, `gap` apart).
    pub height: Option<f32>,
    pub gap: f32,
    pub repeat_header: bool,
}

/// What a split did.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitReport {
    /// Layers of the pieces, the original first.
    pub layers: Vec<LayerId>,
    /// Pieces that hold a row taller than their room.
    pub forced: usize,
    /// Formulas written out as values.
    pub frozen_formulas: usize,
}

impl Ui {
    // ---- table styles ----

    /// Saves the look of a table as a new table style; returns its id.
    pub fn table_style_from(&mut self, layer: LayerId, name: &str) -> Option<u32> {
        let style = TableStyle::from_table(name, self.doc.table(layer)?);
        let mut sheet = self.doc.styles().clone();
        let id = sheet.add_table_style(style);
        if id.is_none() {
            self.message = Some("The document has too many table styles".into());
            return None;
        }
        self.exec(SetStyles::new(sheet));
        id
    }

    /// Makes the style of the table's look (Redefine).
    pub fn table_style_redefine(&mut self, layer: LayerId, id: u32) -> bool {
        let Some(t) = self.doc.table(layer) else {
            return false;
        };
        let from = TableStyle::from_table("", t);
        let mut sheet = self.doc.styles().clone();
        if sheet.table_style(id).is_none() {
            self.message = Some("That table style does not exist".into());
            return false;
        }
        sheet.redefine_table_style(id, &from);
        self.exec(SetStyles::new(sheet));
        true
    }

    pub fn table_style_rename(&mut self, id: u32, name: &str) -> bool {
        let mut sheet = self.doc.styles().clone();
        sheet.rename_table_style(id, name);
        if &sheet == self.doc.styles() {
            return false;
        }
        self.exec(SetStyles::new(sheet));
        true
    }

    pub fn table_style_delete(&mut self, id: u32) -> bool {
        let mut sheet = self.doc.styles().clone();
        sheet.remove_table_style(id);
        if &sheet == self.doc.styles() {
            return false;
        }
        self.exec(SetStyles::new(sheet));
        true
    }

    /// Applies a table style to a table (one undo step).
    pub fn table_style_apply(&mut self, layer: LayerId, id: u32) -> bool {
        let Some(style) = self.doc.styles().table_style(id).cloned() else {
            self.message = Some("That table style does not exist".into());
            return false;
        };
        if self.doc.table(layer).is_none() {
            self.message = Some("That layer is not a table".into());
            return false;
        }
        self.set_table_as(layer, "Apply table style", |t| style.apply(t));
        true
    }

    // ---- sorting ----

    /// Sorts the rows below the header by column `col` (one undo step).
    pub fn sort_table(&mut self, layer: LayerId, col: usize, ascending: bool) -> bool {
        let Some(t) = self.doc.table(layer) else {
            self.message = Some("That layer is not a table".into());
            return false;
        };
        let mut probe = t.clone();
        if let Err(e) = probe.sort_rows(col, ascending) {
            self.message = Some(format!("Cannot sort: {e}"));
            return false;
        }
        self.set_table_as(layer, "Sort table", |t| {
            let _ = t.sort_rows(col, ascending);
        });
        true
    }

    // ---- formulas ----

    /// Puts a formula in a cell, or (`None`) takes it out and keeps the value (one undo step).
    pub fn set_cell_formula(
        &mut self,
        layer: LayerId,
        r: usize,
        c: usize,
        formula: Option<&str>,
    ) -> bool {
        let Some(t) = self.doc.table(layer) else {
            self.message = Some("That layer is not a table".into());
            return false;
        };
        if t.cell(r, c).is_none() {
            self.message = Some("That cell is not in the table".into());
            return false;
        }
        self.set_table_as(layer, "Table formula", |t| t.set_formula(r, c, formula));
        true
    }

    // ---- splitting ----

    /// Splits a table whose rows do not fit into pieces, as one undo step: the original keeps the
    /// first rows, each further piece is a new table layer (header rows repeated). This is done
    /// once; the pieces are separate tables afterwards (no live reflow).
    pub fn split_table(&mut self, layer: LayerId, spec: &SplitSpec) -> Result<SplitReport, String> {
        self.commit_table_edit();
        let data = self
            .doc
            .table(layer)
            .cloned()
            .ok_or("that layer is not a table")?;
        let lay = self
            .table_layout_of(layer)
            .ok_or("the fonts are still loading; try again in a moment")?;
        let heights: Vec<f32> = lay.row_y.windows(2).map(|w| w[1] - w[0]).collect();
        let eff = self.doc.effective_transform(layer);
        let top_left = eff.apply((TABLE_PAD, TABLE_PAD));
        // Room of each piece and where the later ones start.
        let mut limits: Vec<f32> = Vec::new();
        let mut starts: Vec<(f32, f32)> = Vec::new();
        let repeat_last;
        if spec.frames.is_empty() {
            let h = spec
                .height
                .filter(|h| h.is_finite() && *h > 0.0)
                .ok_or("give the frames the table flows through, or a height for every piece")?;
            limits.push(h);
            repeat_last = true;
        } else {
            repeat_last = false;
            for (i, f) in spec.frames.iter().enumerate() {
                let b = self
                    .doc
                    .canvas_bounds(*f)
                    .ok_or("a frame in the list is not a layer with content")?;
                if i == 0 {
                    let room = if top_left.1 >= b.y0 && top_left.1 < b.y1 {
                        b.y1 - top_left.1
                    } else {
                        b.height()
                    };
                    limits.push(room);
                } else {
                    limits.push(b.height());
                    starts.push((b.x0, b.y0));
                }
            }
        }
        let plan = tablesplit::plan(&data, &heights, &limits, repeat_last, spec.repeat_header)
            .map_err(|e: SplitError| e.to_string())?;
        if plan.pieces.len() < 2 {
            return Err("the whole table fits; nothing to split".into());
        }
        if plan.pieces.len() > 60 {
            return Err(format!(
                "that would make {} pieces; give more room",
                plan.pieces.len()
            ));
        }
        let own = self
            .doc
            .layer(layer)
            .map(|l| (l.transform, l.parent, l.name.clone()))
            .ok_or("that layer is gone")?;
        let parent_inv = own
            .1
            .map(|p| self.doc.effective_transform(p))
            .and_then(|t| t.inverse());
        let frozen = tablesplit::formula_count(&data);
        let mut commands: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        let first = tablesplit::piece_table(&data, &plan.pieces[0]);
        let (pixels, _) = self
            .table_picture(&first)
            .ok_or("the table could not be drawn")?;
        commands.push(Box::new(SetTable::edit(
            layer,
            "Split table",
            first,
            pixels,
            own.0,
        )));
        let mut x_cursor = top_left.0;
        let width = lay.width();
        for (k, piece) in plan.pieces.iter().enumerate().skip(1) {
            let table: TableData = tablesplit::piece_table(&data, piece);
            let (pix, _) = self
                .table_picture(&table)
                .ok_or("the table could not be drawn")?;
            let at = if spec.frames.is_empty() {
                x_cursor += width + spec.gap.clamp(0.0, 10_000.0);
                (x_cursor, top_left.1)
            } else {
                starts.get(k - 1).copied().unwrap_or((x_cursor, top_left.1))
            };
            let mut t = own.0;
            // Move the piece so its top-left corner lands on `at` (in the parent's space).
            let (dx, dy) = match parent_inv {
                Some(inv) => {
                    let a = inv.apply(at);
                    let b = inv.apply(top_left);
                    (a.0 - b.0, a.1 - b.1)
                }
                None => (at.0 - top_left.0, at.1 - top_left.1),
            };
            t.tx += dx;
            t.ty += dy;
            commands.push(Box::new(AddTable::new(
                format!("{} ({})", own.2, k + 1),
                own.1,
                table,
                pix,
                t,
            )));
        }
        let before = self.doc.walk();
        self.exec_batch("Split table", commands);
        let mut layers = vec![layer];
        layers.extend(self.doc.walk().into_iter().filter(|i| !before.contains(i)));
        Ok(SplitReport {
            layers,
            forced: plan.forced,
            frozen_formulas: frozen,
        })
    }
}
