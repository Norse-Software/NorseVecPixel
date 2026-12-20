//! Tables in the program: the Table tool (drag out a table, click cells, drag their lines),
//! the options bar (rows, columns, merging, fills, lines, header, text of the selected cells),
//! the cell text window and pasting a table from a spreadsheet. A table is drawn again from its
//! record after every change; many-step changes (dragging a line) are one undo step.

use crate::theme::FieldExt as _;
use egui::Color32;
use nvp_core::{AddTable, LayerId, SetTable, TableData, TiledImage, Transform};
use nvp_text::{TABLE_PAD, TableLayout};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// What the table was like before a drag or a window began.
pub struct TableEdit {
    layer: LayerId,
    data: TableData,
    pixels: TiledImage,
    transform: Transform,
}

/// The selected cells: the table and two corner cells (either way round).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TableSel {
    pub layer: LayerId,
    pub anchor: (usize, usize),
    pub focus: (usize, usize),
}

impl TableSel {
    /// (first row, first column, last row, last column).
    pub fn rect(&self) -> (usize, usize, usize, usize) {
        (
            self.anchor.0.min(self.focus.0),
            self.anchor.1.min(self.focus.1),
            self.anchor.0.max(self.focus.0),
            self.anchor.1.max(self.focus.1),
        )
    }
}

/// A drag with the Table tool.
pub enum TableDrag {
    /// Selecting cells.
    Select,
    /// A new table is being dragged out (canvas corners).
    New((f32, f32), (f32, f32)),
    /// Moving the line before column `index`.
    Col {
        index: usize,
        start: f32,
        before: TableData,
        width: f32,
        inv: Transform,
    },
    /// Moving the line after row `index`.
    Row {
        index: usize,
        start: f32,
        before: TableData,
        height: f32,
        inv: Transform,
    },
}

impl Ui {
    /// The table that is selected, if one is.
    pub fn selected_table(&self) -> Option<LayerId> {
        self.table_sel
            .map(|s| s.layer)
            .filter(|&id| self.doc.table(id).is_some())
    }

    /// Turns a table into plain pixels, so it can be painted on (one undo step).
    pub fn rasterise_table(&mut self, id: LayerId) -> bool {
        if self.doc.table(id).is_none() {
            return false;
        }
        self.commit_table_edit();
        self.exec(SetTable::rasterise(id));
        true
    }

    /// The table's grid as it is drawn now.
    pub fn table_layout_of(&self, id: LayerId) -> Option<TableLayout> {
        nvp_text::table_layout(self.fonts.get()?, self.doc.table(id)?)
    }

    /// The picture and grid of a table record.
    pub(crate) fn table_picture(&self, data: &TableData) -> Option<(TiledImage, TableLayout)> {
        let (r, lay) = nvp_text::render_table(self.fonts.get()?, data).ok()?;
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        Some((img, lay))
    }

    /// A new table of the chosen number of rows and columns, dragged out to `size`, with its top-left
    /// corner at `corner`; it becomes the selected table.
    pub fn add_table(&mut self, corner: (f32, f32), size: (f32, f32)) {
        let (rows, cols) = self.new_table;
        let mut data = TableData::new(
            rows,
            cols,
            (size.0 / cols as f32).max(nvp_core::table::MIN_CELL),
            (size.1 / rows as f32).max(nvp_core::table::MIN_CELL),
        );
        let (family, px) = (self.text_defaults.family.clone(), 36.0);
        for c in &mut data.cells {
            c.text.family = family.clone();
            c.text.size = px;
        }
        self.insert_table(data, corner);
    }

    /// Puts a table on the page with its top-left corner at `corner`.
    pub(crate) fn insert_table(&mut self, data: TableData, corner: (f32, f32)) {
        let Some((pixels, _)) = self.table_picture(&data) else {
            self.message = Some("The fonts are still loading; try again in a moment".into());
            return;
        };
        let parent = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .filter(|l| l.kind.is_container())
            .map(|l| l.id);
        let before = self.doc.walk();
        self.exec(AddTable::new(
            "Table",
            parent,
            data,
            pixels,
            Transform::translate(corner.0.round() - TABLE_PAD, corner.1.round() - TABLE_PAD),
        ));
        if let Some(new) = self.doc.walk().into_iter().find(|i| !before.contains(i)) {
            self.selected = Some(new);
            self.table_sel = Some(TableSel {
                layer: new,
                anchor: (0, 0),
                focus: (0, 0),
            });
        }
    }

    pub fn begin_table_edit(&mut self, id: LayerId) {
        if self.table_edit.as_ref().is_some_and(|e| e.layer == id) {
            return;
        }
        self.commit_table_edit();
        let (Some(data), Some(pixels), Some(layer)) = (
            self.doc.table(id).cloned(),
            self.doc.pixels(id).cloned(),
            self.doc.layer(id),
        ) else {
            return;
        };
        self.table_edit = Some(TableEdit {
            layer: id,
            data,
            pixels,
            transform: layer.transform,
        });
    }

    /// Shows the table with `data` (drawn again), without an undo step.
    pub fn live_table(&mut self, id: LayerId, mut data: TableData) {
        data.sanitize();
        let Some((pixels, _)) = self.table_picture(&data) else {
            return;
        };
        let _ = self.doc.replace_table(id, Some(data));
        let _ = self.doc.replace_pixels(id, pixels);
    }

    /// Ends a change begun with `begin_table_edit`: one undo step, or nothing if nothing changed.
    pub fn commit_table_edit(&mut self) {
        let Some(edit) = self.table_edit.take() else {
            return;
        };
        let id = edit.layer;
        let (Some(now), Some(pixels), Some(layer)) = (
            self.doc.table(id).cloned(),
            self.doc.pixels(id).cloned(),
            self.doc.layer(id),
        ) else {
            return;
        };
        let transform = layer.transform;
        if now == edit.data {
            return;
        }
        let _ = self.doc.replace_table(id, Some(edit.data));
        let _ = self.doc.replace_pixels(id, edit.pixels);
        if let Some(l) = self.doc.layer_mut(id) {
            l.transform = edit.transform;
        }
        self.exec(SetTable::edit(id, "Edit table", now, pixels, transform));
    }

    /// Changes a table with `f`, as one undo step.
    pub fn set_table(&mut self, id: LayerId, f: impl FnOnce(&mut TableData)) {
        self.set_table_as(id, "Edit table", f);
    }

    /// Like `set_table`, with the name the undo step shows.
    pub fn set_table_as(
        &mut self,
        id: LayerId,
        label: &'static str,
        f: impl FnOnce(&mut TableData),
    ) {
        self.commit_table_edit();
        let Some(mut data) = self.doc.table(id).cloned() else {
            return;
        };
        let was = data.clone();
        f(&mut data);
        data.sanitize();
        if data == was {
            return;
        }
        let Some(t) = self.doc.layer(id).map(|l| l.transform) else {
            return;
        };
        let Some((pixels, _)) = self.table_picture(&data) else {
            return;
        };
        self.exec(SetTable::edit(id, label, data, pixels, t));
    }

    /// Changes the origin cells inside the selection (merged cells count once).
    pub fn edit_selected_cells(&mut self, f: impl Fn(&mut nvp_core::Cell)) {
        let Some(sel) = self.table_sel else { return };
        let (r0, c0, r1, c1) = sel.rect();
        self.set_table(sel.layer, |t| {
            for r in r0..=r1 {
                for c in c0..=c1 {
                    let (or, oc) = t.origin(r, c);
                    if let Some(cell) = t.cell_mut(or, oc) {
                        f(cell);
                    }
                }
            }
        });
    }

    /// The topmost table at canvas point `p`: its layer and the point in table coordinates.
    fn table_at(&self, p: (f32, f32)) -> Option<(LayerId, (f32, f32))> {
        let fonts = self.fonts.get()?;
        self.doc.walk().into_iter().rev().find_map(|id| {
            let (t, l) = (self.doc.table(id)?, self.doc.layer(id)?);
            if !l.visible {
                return None;
            }
            let inv = self.doc.effective_transform(id).inverse()?;
            let q = inv.apply(p);
            let q = (q.0 - TABLE_PAD, q.1 - TABLE_PAD);
            let lay = nvp_text::table_layout(fonts, t)?;
            let slack = 6.0;
            (q.0 >= -slack
                && q.1 >= -slack
                && q.0 <= lay.width() + slack
                && q.1 <= lay.height() + slack)
                .then_some((id, q))
        })
    }

    /// Fills a table from pasted text, starting at the selected cell; or makes a new table when
    /// none is selected. Returns whether the text was used.
    pub fn paste_table_text(&mut self, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let multi = text.contains('\t') || text.trim_end().contains('\n');
        if let Some(sel) = self.table_sel.filter(|s| self.doc.table(s.layer).is_some()) {
            let (r0, c0, _, _) = sel.rect();
            let Some(grid) = TableData::from_text(text, 100.0, 40.0).or_else(|| {
                // A single value goes into the selected cells.
                (!multi).then(|| {
                    let mut t = TableData::new(1, 1, 100.0, 40.0);
                    t.cells[0].text.text = text.trim().to_string();
                    t
                })
            }) else {
                return false;
            };
            self.set_table(sel.layer, |t| {
                for r in 0..grid.rows() {
                    for c in 0..grid.cols() {
                        let text = grid
                            .cell(r, c)
                            .map(|x| x.text.text.clone())
                            .unwrap_or_default();
                        let (or, oc) = t.origin(r0 + r, c0 + c);
                        if r0 + r < t.rows()
                            && c0 + c < t.cols()
                            && let Some(cell) = t.cell_mut(or, oc)
                        {
                            cell.text.text = text;
                        }
                    }
                }
            });
            return true;
        }
        let Some(mut data) = TableData::from_text(text, 260.0, 90.0) else {
            return false;
        };
        let (family, px) = (self.text_defaults.family.clone(), 36.0);
        for c in &mut data.cells {
            c.text.family = family.clone();
            c.text.size = px;
        }
        data.header_rows = 1;
        data.header_fill = Some([225, 225, 225, 255]);
        let page = self.pages().first().map(|a| a.rect());
        let corner = page.map_or((100.0, 100.0), |r| (r.x0 + 100.0, r.y0 + 100.0));
        self.insert_table(data, corner);
        true
    }
}

/// Pasting text with the Table tool: into the selected cells, or as a new table.
pub fn paste(ctx: &egui::Context, app: &mut Ui) {
    if app.tool != crate::persona::Tool::Table
        || app.text_session.is_some()
        || app.table_cell_edit.is_some()
    {
        return;
    }
    let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());
    for ev in events {
        if let egui::Event::Paste(text) = ev
            && app.paste_table_text(&text)
        {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
            break;
        }
    }
}

/// Mouse handling for the Table tool.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let p = xf.to_doc(pos);
    let down = ui.input(|i| i.pointer.primary_down());
    let pressed = response.hovered() && ui.input(|i| i.pointer.primary_pressed());
    let released = ui.input(|i| i.pointer.primary_released());
    // A double-click on a cell of the selected table edits its text (checked first: the click
    // that ends a drag selection would otherwise swallow it).
    if response.double_clicked_by(egui::PointerButton::Primary)
        && let Some(sel) = app.table_sel
        && app.selected_table().is_some()
        && let Some((id, q)) = app.table_at(p)
        && id == sel.layer
        && let (Some(lay), Some(t)) = (app.table_layout_of(id), app.doc.table(id))
        && let Some((r, c)) = lay.hit(t, q.0, q.1)
    {
        app.table_drag = None;
        app.open_cell_editor(id, r, c);
        return;
    }
    // A drag in progress.
    if let Some(drag) = app.table_drag.take() {
        let Some(id) = app.selected_table().or(match &drag {
            TableDrag::New(..) => Some(LayerId(0)),
            _ => None,
        }) else {
            return;
        };
        match drag {
            TableDrag::New(a, _) => {
                if released {
                    let (w, h) = ((p.0 - a.0).abs(), (p.1 - a.1).abs());
                    if w >= 20.0 && h >= 20.0 {
                        app.add_table((a.0.min(p.0), a.1.min(p.1)), (w, h));
                    }
                } else {
                    app.table_drag = Some(TableDrag::New(a, p));
                }
            }
            TableDrag::Select => {
                if down {
                    if let Some((_, q)) = app.table_at(p).filter(|(t, _)| *t == id)
                        && let (Some(lay), Some(t)) = (app.table_layout_of(id), app.doc.table(id))
                        && let Some(cell) = lay.hit(t, q.0, q.1)
                        && let Some(sel) = &mut app.table_sel
                    {
                        sel.focus = cell;
                    }
                    app.table_drag = Some(TableDrag::Select);
                }
            }
            TableDrag::Col {
                index,
                start,
                before,
                width,
                inv,
            } => {
                if down {
                    let dx = inv.apply(p).0 - start;
                    let mut d = before.clone();
                    d.col_widths[index] = (width + dx).max(nvp_core::table::MIN_CELL).round();
                    app.begin_table_edit(id);
                    app.live_table(id, d);
                    app.table_drag = Some(TableDrag::Col {
                        index,
                        start,
                        before,
                        width,
                        inv,
                    });
                } else {
                    app.commit_table_edit();
                }
            }
            TableDrag::Row {
                index,
                start,
                before,
                height,
                inv,
            } => {
                if down {
                    let dy = inv.apply(p).1 - start;
                    let mut d = before.clone();
                    d.row_heights[index] = (height + dy).max(nvp_core::table::MIN_CELL).round();
                    app.begin_table_edit(id);
                    app.live_table(id, d);
                    app.table_drag = Some(TableDrag::Row {
                        index,
                        start,
                        before,
                        height,
                        inv,
                    });
                } else {
                    app.commit_table_edit();
                }
            }
        }
        ui.ctx().request_repaint();
        return;
    }
    if !pressed {
        return;
    }
    let tol = 6.0 / xf.zoom;
    if let Some((id, q)) = app.table_at(p) {
        let (Some(lay), Some(t)) = (app.table_layout_of(id), app.doc.table(id).cloned()) else {
            return;
        };
        let Some(inv) = app.doc.effective_transform(id).inverse() else {
            return;
        };
        let select_first = app.selected_table() != Some(id);
        // Near a line of a selected table: move it.
        if !select_first {
            let col = (1..lay.col_x.len())
                .find(|&i| (q.0 - lay.col_x[i]).abs() <= tol && q.1 >= 0.0 && q.1 <= lay.height());
            let row = (1..lay.row_y.len())
                .find(|&i| (q.1 - lay.row_y[i]).abs() <= tol && q.0 >= 0.0 && q.0 <= lay.width());
            if let Some(i) = col {
                app.table_drag = Some(TableDrag::Col {
                    index: i - 1,
                    start: inv.apply(p).0,
                    width: t.col_widths[i - 1],
                    before: t,
                    inv,
                });
                return;
            }
            if let Some(i) = row {
                let actual = lay.row_y[i] - lay.row_y[i - 1];
                app.table_drag = Some(TableDrag::Row {
                    index: i - 1,
                    start: inv.apply(p).1,
                    height: actual,
                    before: t,
                    inv,
                });
                return;
            }
        }
        if let Some(cell) = lay.hit(&t, q.0, q.1) {
            app.selected = Some(id);
            let shift = ui.input(|i| i.modifiers.shift);
            app.table_sel = Some(match app.table_sel.filter(|s| s.layer == id && shift) {
                Some(s) => TableSel { focus: cell, ..s },
                None => TableSel {
                    layer: id,
                    anchor: cell,
                    focus: cell,
                },
            });
            app.table_drag = Some(TableDrag::Select);
        }
        return;
    }
    // Empty canvas: drag out a new table.
    app.table_sel = None;
    app.table_drag = Some(TableDrag::New(p, p));
}

/// The selected cells, the lines of the selected table and the preview of a new table.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let blue = Color32::from_rgb(0x4C, 0x9A, 0xFF);
    if let Some(TableDrag::New(a, b)) = &app.table_drag {
        let pts = [(a.0, a.1), (b.0, a.1), (b.0, b.1), (a.0, b.1)].map(|(x, y)| xf.to_screen(x, y));
        painter.add(egui::Shape::closed_line(
            pts.to_vec(),
            egui::Stroke::new(1.0, blue),
        ));
    }
    let (Some(sel), Some(id)) = (app.table_sel, app.selected_table()) else {
        return;
    };
    let (Some(lay), Some(t)) = (app.table_layout_of(id), app.doc.table(id)) else {
        return;
    };
    let eff = app.doc.effective_transform(id);
    let at = |x: f32, y: f32| {
        let (cx, cy) = eff.apply((x + TABLE_PAD, y + TABLE_PAD));
        xf.to_screen(cx, cy)
    };
    let quad = |(x0, y0, x1, y1): (f32, f32, f32, f32)| {
        vec![at(x0, y0), at(x1, y0), at(x1, y1), at(x0, y1)]
    };
    painter.add(egui::Shape::closed_line(
        quad((0.0, 0.0, lay.width(), lay.height())),
        egui::Stroke::new(1.0, blue),
    ));
    let (r0, c0, r1, c1) = sel.rect();
    for r in r0..=r1 {
        for c in c0..=c1 {
            if t.cell(r, c).is_some_and(|x| x.merged_into.is_some()) {
                continue;
            }
            painter.add(egui::Shape::convex_polygon(
                quad(lay.cell_rect(t, r, c)),
                Color32::from_rgba_unmultiplied(0x4C, 0x9A, 0xFF, 60),
                egui::Stroke::new(1.0, blue),
            ));
        }
    }
}

/// A small window to type the text of one cell.
pub fn cell_window(ctx: &egui::Context, app: &mut Ui) {
    let Some((id, r, c)) = app.table_cell_edit else {
        return;
    };
    let Some(mut text) = app
        .doc
        .table(id)
        .and_then(|t| t.cell(r, c))
        .map(|x| x.formula.clone().unwrap_or_else(|| x.text.text.clone()))
    else {
        app.table_cell_edit = None;
        return;
    };
    let mut done = false;
    let title = format!("Cell {}, {}", r + 1, c + 1);
    crate::dialogshell::floating(ctx, &title, "table_cell_window")
        .resizable(true)
        .show(ctx, |ui| {
            done |= crate::dialogshell::title_row(ui, &title, None, true);
            let r1 = ui.add_field(
                egui::TextEdit::multiline(&mut text)
                    .desired_width(280.0)
                    .desired_rows(4),
            );
            r1.request_focus();
            if r1.changed()
                && let Some(mut d) = app.doc.table(id).cloned()
            {
                if let Some(cell) = d.cell_mut(r, c) {
                    // Typing replaces a formula; a text that starts with "=" is a new one.
                    cell.formula = None;
                    cell.text.text = text.clone();
                }
                app.begin_table_edit(id);
                app.live_table(id, d);
            }
            crate::dialogshell::footer(
                ui,
                |ui| ui.weak("Tab goes to the next cell; start with = for a formula"),
                |ui| done |= ui.add(crate::dialogshell::primary_button("Done")).clicked(),
            );
        });
    // Tab / Shift+Tab move to the next / previous cell; Esc ends.
    let (tab, back, esc) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
            i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if tab || back {
        app.commit_table_edit();
        if let Some(t) = app.doc.table(id) {
            let n = t.rows() * t.cols();
            let i = (r * t.cols() + c) as isize + if tab { 1 } else { -1 };
            if (0..n as isize).contains(&i) {
                let (nr, nc) = (i as usize / t.cols(), i as usize % t.cols());
                let (or, oc) = t.origin(nr, nc);
                app.open_cell_editor(id, or, oc);
            }
        }
        return;
    }
    if done || esc {
        app.commit_table_edit();
        app.table_cell_edit = None;
    }
}

impl Ui {
    pub fn open_cell_editor(&mut self, id: LayerId, r: usize, c: usize) {
        self.commit_table_edit();
        if self.doc.table(id).and_then(|t| t.cell(r, c)).is_some() {
            self.table_cell_edit = Some((id, r, c));
            self.table_sel = Some(TableSel {
                layer: id,
                anchor: (r, c),
                focus: (r, c),
            });
        }
    }
}

/// The options bar of the Table tool.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(sel) = app.table_sel.filter(|s| app.doc.table(s.layer).is_some()) else {
        ui.label("Rows");
        ui.add_field(
            egui::DragValue::new(&mut app.new_table.0).range(1..=nvp_core::MAX_TABLE_ROWS),
        )
        .named("Rows");
        ui.label("Columns");
        ui.add_field(
            egui::DragValue::new(&mut app.new_table.1).range(1..=nvp_core::MAX_TABLE_COLS),
        )
        .named("Columns");
        crate::menus::tool_hint(
            ui,
            "Drag on the page to make a table, or paste text from a spreadsheet (Ctrl+V)",
        );
        return;
    };
    let id = sel.layer;
    let Some(t) = app.doc.table(id).cloned() else {
        return;
    };
    let (r0, c0, r1, c1) = sel.rect();
    let h = t.row_heights.get(r0).copied().unwrap_or(80.0);
    let w = t.col_widths.get(c0).copied().unwrap_or(200.0);
    egui::ComboBox::from_id_salt("table_rows_menu")
        .selected_text("Rows")
        .show_ui(ui, |ui| {
            if ui.button("Insert row above").clicked() {
                app.set_table(id, |d| d.insert_row(r0, h));
                ui.close();
            }
            if ui.button("Insert row below").clicked() {
                app.set_table(id, |d| d.insert_row(r1 + 1, h));
                ui.close();
            }
            if ui.button("Delete row").clicked() {
                app.set_table(id, |d| {
                    for r in (r0..=r1).rev() {
                        d.delete_row(r);
                    }
                });
                app.table_sel = Some(TableSel {
                    layer: id,
                    anchor: (0, 0),
                    focus: (0, 0),
                });
                ui.close();
            }
        });
    egui::ComboBox::from_id_salt("table_cols_menu")
        .selected_text("Columns")
        .show_ui(ui, |ui| {
            if ui.button("Insert column left").clicked() {
                app.set_table(id, |d| d.insert_col(c0, w));
                ui.close();
            }
            if ui.button("Insert column right").clicked() {
                app.set_table(id, |d| d.insert_col(c1 + 1, w));
                ui.close();
            }
            if ui.button("Delete column").clicked() {
                app.set_table(id, |d| {
                    for c in (c0..=c1).rev() {
                        d.delete_col(c);
                    }
                });
                app.table_sel = Some(TableSel {
                    layer: id,
                    anchor: (0, 0),
                    focus: (0, 0),
                });
                ui.close();
            }
        });
    let multi = (r0, c0) != (r1, c1);
    if ui
        .add_enabled(multi, egui::Button::new("Merge"))
        .on_hover_text("Make the selected cells one cell")
        .clicked()
    {
        app.set_table(id, |d| d.merge(r0, c0, r1, c1));
    }
    let merged = t
        .cell(r0, c0)
        .is_some_and(|x| x.row_span > 1 || x.col_span > 1);
    if ui
        .add_enabled(merged, egui::Button::new("Unmerge"))
        .clicked()
    {
        app.set_table(id, |d| d.unmerge(r0, c0));
    }
    feature_menus(ui, app, id, c0);
    ui.separator();
    // Fill of the selected cells.
    let first = t.cell(r0, c0).cloned().unwrap_or_default();
    ui.label("Fill");
    let mut on = first.fill.is_some();
    let mut col = first.fill.unwrap_or([255, 235, 150, 255]);
    let mut changed = ui.checkbox(&mut on, "").named("Fill").changed();
    if on {
        changed |= crate::textui::pick_colour(ui, &mut col);
    }
    if changed {
        app.edit_selected_cells(|c| c.fill = on.then_some(col));
    }
    ui.separator();
    // Lines and header.
    ui.label("Lines");
    let (mut bw, mut bc) = (t.border_width, t.border_color);
    let mut line_changed = ui
        .add_field(egui::DragValue::new(&mut bw).range(0.0..=40.0).speed(0.2))
        .named("Lines")
        .changed();
    line_changed |= crate::textui::pick_colour(ui, &mut bc);
    if line_changed {
        app.set_table(id, |d| {
            d.border_width = bw;
            d.border_color = bc;
        });
    }
    ui.label("Header rows");
    let mut hr = i32::from(t.header_rows);
    if ui
        .add_field(egui::DragValue::new(&mut hr).range(0..=t.rows() as i32))
        .named("Header rows")
        .changed()
    {
        app.set_table(id, |d| {
            d.header_rows = hr.max(0) as u16;
            if d.header_rows > 0 && d.header_fill.is_none() {
                d.header_fill = Some([225, 225, 225, 255]);
            }
        });
    }
    let mut band = t.band_fill.is_some();
    if ui.checkbox(&mut band, "Banding").changed() {
        app.set_table(id, |d| {
            d.band_fill = band.then_some([240, 240, 240, 255]);
        });
    }
    ui.label("Padding");
    let mut pad = t.padding;
    if ui
        .add_field(egui::DragValue::new(&mut pad).range(0.0..=200.0))
        .named("Padding")
        .changed()
    {
        app.set_table(id, |d| d.padding = pad);
    }
    ui.separator();
    // Text of the selected cells.
    ui.label("Text");
    let mut size = first.text.size;
    if ui
        .add_field(
            egui::DragValue::new(&mut size)
                .range(6.0..=500.0)
                .suffix(" px"),
        )
        .named("Text")
        .changed()
    {
        app.edit_selected_cells(|c| c.text.size = size);
    }
    let mut bold = first.text.bold;
    if ui.toggle_value(&mut bold, "B").clicked() {
        app.edit_selected_cells(|c| c.text.bold = bold);
    }
    let mut italic = first.text.italic;
    if ui.toggle_value(&mut italic, "I").clicked() {
        app.edit_selected_cells(|c| c.text.italic = italic);
    }
    let mut tc = first.text.color;
    if crate::textui::text_colour(ui, &mut tc) {
        app.edit_selected_cells(|c| c.text.color = tc);
    }
    for (a, label) in [
        (nvp_core::TextAlign::Left, "Left"),
        (nvp_core::TextAlign::Center, "Centre"),
        (nvp_core::TextAlign::Right, "Right"),
    ] {
        if ui.selectable_label(first.text.align == a, label).clicked() {
            app.edit_selected_cells(|c| c.text.align = a);
        }
    }
    for (v, label) in [
        (nvp_core::VAlign::Top, "Top"),
        (nvp_core::VAlign::Centre, "Middle"),
        (nvp_core::VAlign::Bottom, "Bottom"),
    ] {
        if ui.selectable_label(first.valign == v, label).clicked() {
            app.edit_selected_cells(|c| c.valign = v);
        }
    }
    crate::menus::tool_hint(ui, "Drag a line to resize · double-click a cell to type");
}

/// Table styles, sorting and splitting in the options bar.
fn feature_menus(ui: &mut egui::Ui, app: &mut Ui, id: LayerId, col: usize) {
    let styles: Vec<(u32, String)> = app
        .doc
        .styles()
        .tables
        .iter()
        .map(|s| (s.id, s.name.clone()))
        .collect();
    egui::ComboBox::from_id_salt("table_style_menu")
        .selected_text("Table style")
        .show_ui(ui, |ui| {
            for (sid, name) in &styles {
                ui.horizontal(|ui| {
                    if ui.button(name).clicked() {
                        app.table_style_apply(id, *sid);
                        ui.close();
                    }
                    if ui
                        .small_button("Redefine")
                        .on_hover_text("Make this style match the table")
                        .clicked()
                    {
                        app.table_style_redefine(id, *sid);
                        ui.close();
                    }
                    if ui.small_button("Delete").clicked() {
                        app.table_style_delete(*sid);
                        ui.close();
                    }
                });
            }
            if !styles.is_empty() {
                ui.separator();
            }
            if ui.button("New style from this table").clicked() {
                let name = format!("Table style {}", styles.len() + 1);
                app.table_style_from(id, &name);
                ui.close();
            }
        })
        .response
        .named("Table style");
    egui::ComboBox::from_id_salt("table_sort_menu")
        .selected_text("Sort")
        .show_ui(ui, |ui| {
            if ui.button("Sort column A to Z (small to large)").clicked() {
                app.sort_table(id, col, true);
                ui.close();
            }
            if ui.button("Sort column Z to A (large to small)").clicked() {
                app.sort_table(id, col, false);
                ui.close();
            }
        })
        .response
        .named("Sort");
    let key = egui::Id::new("table_split_height");
    let mut room: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(600.0);
    egui::ComboBox::from_id_salt("table_split_menu")
        .selected_text("Split")
        .show_ui(ui, |ui| {
            ui.label("Room for each piece (px)");
            ui.add_field(egui::DragValue::new(&mut room).range(40.0..=20_000.0))
                .named("Room for each piece");
            if ui
                .button("Split here (header repeats)")
                .on_hover_text("Rows that do not fit continue in new tables beside this one")
                .clicked()
            {
                let spec = crate::tablefeat::SplitSpec {
                    height: Some(room),
                    gap: 40.0,
                    repeat_header: true,
                    ..Default::default()
                };
                match app.split_table(id, &spec) {
                    Ok(r) => {
                        app.message = Some(format!("Split into {} tables", r.layers.len()));
                    }
                    Err(e) => app.message = Some(e),
                }
                ui.close();
            }
        })
        .response
        .named("Split");
    ui.data_mut(|d| d.insert_temp(key, room));
}
