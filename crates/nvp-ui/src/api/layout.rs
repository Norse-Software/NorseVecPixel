//! Layout objects: picture frames and tables.

use nvp_core::{FrameShape, LayerId, PictureFit};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LAYER: Param = Param::req("layer", Ty::Layer, "The frame or table layer.");

pub static SPECS: &[Spec] = &[
    Spec {
        name: "frame_add",
        group: Group::Edit,
        summary: "Add an empty picture frame.",
        help: "Fill it with frame_set_picture. A frame crops its picture to a rectangle, \
               ellipse or rounded rectangle and keeps the full picture inside.",
        params: &[
            Param::req(
                "rect",
                Ty::Rect,
                "Rectangle [x, y, width, height] on the canvas.",
            ),
            Param::opt("parent", Ty::Layer, "A group to put it in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: frame_add,
    },
    Spec {
        name: "frame_set",
        group: Group::Edit,
        summary: "Change how a picture frame shows its picture.",
        help: "fit: fill (cover), fit (inside), stretch, original. zoom is on top of fit; \
               offset moves the picture inside the frame; shape rectangle, ellipse or rounded \
               (with radius); width and height resize the frame.",
        params: &[
            LAYER,
            Param::opt(
                "fit",
                Ty::Enum(&["fill", "fit", "stretch", "original"]),
                "How the picture fills the frame.",
            ),
            Param::opt(
                "zoom",
                Ty::Num {
                    min: 0.05,
                    max: 50.0,
                },
                "Extra zoom of the picture.",
            ),
            Param::opt(
                "offset_x",
                Ty::Num {
                    min: -20000.0,
                    max: 20000.0,
                },
                "Picture offset from the centre, pixels.",
            ),
            Param::opt(
                "offset_y",
                Ty::Num {
                    min: -20000.0,
                    max: 20000.0,
                },
                "Picture offset from the centre, pixels.",
            ),
            Param::opt(
                "shape",
                Ty::Enum(&["rectangle", "ellipse", "rounded"]),
                "Outline of the frame.",
            ),
            Param::opt(
                "radius",
                Ty::Num {
                    min: 0.0,
                    max: 5000.0,
                },
                "Corner radius for rounded.",
            ),
            Param::opt(
                "width",
                Ty::Num {
                    min: 1.0,
                    max: 20000.0,
                },
                "Frame width in pixels.",
            ),
            Param::opt(
                "height",
                Ty::Num {
                    min: 1.0,
                    max: 20000.0,
                },
                "Frame height in pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: frame_set,
    },
    Spec {
        name: "frame_set_picture",
        group: Group::Files,
        summary: "Put a picture file into a picture frame.",
        help: "The path must be inside an allowed folder (file_folders).",
        params: &[
            LAYER,
            Param::req(
                "path",
                Ty::Str,
                "Absolute path of a PNG, JPEG, WebP or TIFF file.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: frame_set_picture,
    },
    Spec {
        name: "table_add",
        group: Group::Edit,
        summary: "Add a table.",
        help: "Give rows and columns for an empty table, or text (tab, comma or semicolon \
               separated, one line per row) to make one from data; then the first row is a \
               header.",
        params: &[
            Param::req(
                "rect",
                Ty::Rect,
                "Rectangle [x, y, width, height] on the canvas.",
            ),
            Param::opt("rows", Ty::Int { min: 1, max: 200 }, "Number of rows."),
            Param::opt("columns", Ty::Int { min: 1, max: 50 }, "Number of columns."),
            Param::opt("text", Ty::Str, "Table content, one line per row."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_add,
    },
    Spec {
        name: "table_describe",
        group: Group::Read,
        summary: "Read a table: size, settings and the text of every cell.",
        help: "",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: table_describe,
    },
    Spec {
        name: "table_set",
        group: Group::Edit,
        summary: "Change a table's lines, padding, header and banding.",
        help: "Colours are #rrggbb or #rrggbbaa; \"none\" removes a fill.",
        params: &[
            LAYER,
            Param::opt(
                "border_width",
                Ty::Num {
                    min: 0.0,
                    max: 50.0,
                },
                "Width of the grid lines (0 = none).",
            ),
            Param::opt("border_color", Ty::Color, "Colour of the grid lines."),
            Param::opt(
                "padding",
                Ty::Num {
                    min: 0.0,
                    max: 200.0,
                },
                "Space between a cell's edge and its text.",
            ),
            Param::opt(
                "header_rows",
                Ty::Int { min: 0, max: 20 },
                "How many first rows are a header.",
            ),
            Param::opt("header_fill", Ty::Str, "Header colour or \"none\"."),
            Param::opt(
                "band_fill",
                Ty::Str,
                "Colour of every second row or \"none\".",
            ),
            Param::opt(
                "col_widths",
                Ty::Numbers,
                "Width of every column in pixels (one number per column), as dragging the \
                 column lines does.",
            ),
            Param::opt(
                "row_heights",
                Ty::Numbers,
                "Smallest height of every row in pixels (one per row); rows still grow with \
                 their text.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_set,
    },
    Spec {
        name: "table_set_cell",
        group: Group::Edit,
        summary: "Change one cell: its text, look and fill.",
        help: "Rows and columns count from 0. A merged cell is addressed by its top-left cell.",
        params: &[
            LAYER,
            Param::req("row", Ty::Int { min: 0, max: 199 }, "Row."),
            Param::req("column", Ty::Int { min: 0, max: 49 }, "Column."),
            Param::opt("text", Ty::Str, "New text."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 1.0,
                    max: 1000.0,
                },
                "Text size in pixels.",
            ),
            Param::opt("bold", Ty::Bool, "Bold text."),
            Param::opt("italic", Ty::Bool, "Italic text."),
            Param::opt("color", Ty::Color, "Text colour."),
            Param::opt("fill", Ty::Str, "Cell colour or \"none\"."),
            Param::opt(
                "valign",
                Ty::Enum(&["top", "centre", "bottom"]),
                "Where the text sits vertically in the cell.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_set_cell,
    },
    Spec {
        name: "table_edit",
        group: Group::Edit,
        summary: "Insert or delete a row or column, or merge and unmerge cells.",
        help: "insert_row / insert_column add a line before the given index (index = count \
               appends); delete_row / delete_column remove one; merge joins the cells from \
               (row, column) to (row2, column2); unmerge splits the merged cell at (row, column).",
        params: &[
            LAYER,
            Param::req(
                "op",
                Ty::Enum(&[
                    "insert_row",
                    "insert_column",
                    "delete_row",
                    "delete_column",
                    "merge",
                    "unmerge",
                ]),
                "What to do.",
            ),
            Param::opt("row", Ty::Int { min: 0, max: 200 }, "Row index."),
            Param::opt("column", Ty::Int { min: 0, max: 50 }, "Column index."),
            Param::opt("row2", Ty::Int { min: 0, max: 199 }, "Last row of a merge."),
            Param::opt(
                "column2",
                Ty::Int { min: 0, max: 49 },
                "Last column of a merge.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_edit,
    },
    Spec {
        name: "table_style_list",
        group: Group::Read,
        summary: "List the table styles of the document.",
        help: "A table style is a named look (lines, padding, header and banding fills, text \
               look of header and body cells) that table_style_apply puts on a table.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: table_style_list,
    },
    Spec {
        name: "table_style_save",
        group: Group::Edit,
        summary: "Make a table style from the look of a table.",
        help: "Copies the lines, padding, header rows and fills, and the text look of the first \
               header and body cell. Returns the style id for table_style_apply.",
        params: &[
            LAYER,
            Param::req("name", Ty::Str, "Name of the style (made unique if taken)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_style_save,
    },
    Spec {
        name: "table_style_apply",
        group: Group::Edit,
        summary: "Apply a table style to a table.",
        help: "Sets lines, padding, header rows, fills and the text look of every cell. Single \
               cell fills are reset; the text and the grid are kept. One undo step.",
        params: &[
            LAYER,
            Param::req(
                "style",
                Ty::Str,
                "Style id (from table_style_list) or its name.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_style_apply,
    },
    Spec {
        name: "table_style_delete",
        group: Group::Edit,
        summary: "Delete a table style (tables keep the look they got from it).",
        help: "",
        params: &[Param::req(
            "style",
            Ty::Str,
            "Style id (from table_style_list) or its name.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: table_style_delete,
    },
    Spec {
        name: "table_sort",
        group: Group::Edit,
        summary: "Sort the rows of a table by one column.",
        help: "Numbers sort as numbers, dates (2026-12-11, 11.12.2026) as dates, other text \
               alphabetically with digits compared as numbers; empty cells go last. Header rows \
               stay on top. Refused for rows with merged cells. Formulas move with their row \
               and keep their references as written.",
        params: &[
            LAYER,
            Param::req(
                "column",
                Ty::Int { min: 0, max: 49 },
                "Column to sort by (from 0).",
            ),
            Param::opt("descending", Ty::Bool, "Largest first. Default false."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_sort,
    },
    Spec {
        name: "table_formula",
        group: Group::Edit,
        summary: "Put a formula in a table cell, or take it out.",
        help: "Formulas: numbers, cell references (B2, ranges B2:B9), + - * / and brackets, and \
               SUM, AVERAGE, MIN, MAX, COUNT, ROUND(x, places), ABS. The cell shows the value; \
               errors show as #REF!, #DIV/0!, #CYCLE!, #VALUE!, #NAME? or #ERROR!. An empty \
               formula removes it and keeps the value as text.",
        params: &[
            LAYER,
            Param::req("row", Ty::Int { min: 0, max: 199 }, "Row (from 0)."),
            Param::req("column", Ty::Int { min: 0, max: 49 }, "Column (from 0)."),
            Param::req(
                "formula",
                Ty::Str,
                "For example =SUM(B2:B9); empty removes it.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_formula,
    },
    Spec {
        name: "table_split",
        group: Group::Edit,
        summary: "Split a table whose rows do not fit into pieces that continue in new tables.",
        help: "Give `frames` (layers, in order; the first is the frame the table sits in and \
               only gives its room, each other one receives the next piece at its top-left \
               corner) or a `height` for every piece (pieces then go side by side, `gap` apart). \
               The header rows repeat on every piece unless repeat_header is false. Cuts fall \
               between rows only, never through a merged cell; formulas are written out as \
               values. One undo step; the pieces are separate tables afterwards.",
        params: &[
            LAYER,
            Param::opt("frames", Ty::Layers, "Frames to flow through."),
            Param::opt(
                "height",
                Ty::Num {
                    min: 20.0,
                    max: 100000.0,
                },
                "Room of every piece when no frames are given.",
            ),
            Param::opt(
                "gap",
                Ty::Num {
                    min: 0.0,
                    max: 10000.0,
                },
                "Space between pieces placed side by side. Default 40.",
            ),
            Param::opt(
                "repeat_header",
                Ty::Bool,
                "Repeat the header rows. Default true.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: table_split,
    },
];

fn layer(ui: &Ui, a: &Args) -> Result<LayerId, ApiError> {
    a.layer(ui, "layer")
}

type Point = (f32, f32);

fn corner_size(a: &Args) -> Result<(Point, Point), ApiError> {
    let r = a
        .rect("rect")
        .ok_or_else(|| ApiError::new("rect is required"))?;
    if r[2] < 1.0 || r[3] < 1.0 {
        return Err(ApiError::new("the width and height must be at least 1"));
    }
    Ok(((r[0] as f32, r[1] as f32), (r[2] as f32, r[3] as f32)))
}

fn select_parent(ui: &mut Ui, a: &Args) -> Result<(), ApiError> {
    ui.selected = None;
    if let Some(v) = a.value("parent") {
        let p = super::value::resolve_layer(ui, v)?;
        if !ui.doc.layer(p).is_some_and(|l| l.kind.is_container()) {
            return Err(ApiError::new("parent must be a group"));
        }
        ui.select_only(p);
    }
    Ok(())
}

fn frame_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (c, s) = corner_size(a)?;
    select_parent(ui, a)?;
    ui.api_run(|ui| ui.add_image_frame(c, s))?;
    let id = ui
        .selected
        .ok_or_else(|| ApiError::new("the frame was not made"))?;
    Ok(Out::json(json!({"layer": id.0})))
}

fn frame_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    if ui.doc.imageframe(id).is_none() {
        return Err(ApiError::new("that layer is not a picture frame"));
    }
    let fit = a.text("fit").map(|f| match f {
        "fit" => PictureFit::Fit,
        "stretch" => PictureFit::Stretch,
        "original" => PictureFit::Original,
        _ => PictureFit::Fill,
    });
    let shape = a.text("shape").map(|s| match s {
        "ellipse" => FrameShape::Ellipse,
        "rounded" => FrameShape::Rounded(a.num("radius").unwrap_or(30.0) as f32),
        _ => FrameShape::Rectangle,
    });
    let (zoom, ox, oy) = (a.num("zoom"), a.num("offset_x"), a.num("offset_y"));
    let (w, h) = (a.num("width"), a.num("height"));
    ui.api_run(|ui| {
        ui.set_image_frame(id, |d| {
            if let Some(f) = fit {
                d.fit = f;
            }
            if let Some(s) = shape {
                d.shape = s;
            }
            if let Some(z) = zoom {
                d.zoom = z as f32;
            }
            if let Some(x) = ox {
                d.offset.0 = x as f32;
            }
            if let Some(y) = oy {
                d.offset.1 = y as f32;
            }
            if let Some(w) = w {
                d.width = w as f32;
            }
            if let Some(h) = h {
                d.height = h as f32;
            }
        })
    })?;
    Ok(Out::ok("changed"))
}

fn frame_set_picture(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    if ui.doc.imageframe(id).is_none() {
        return Err(ApiError::new("that layer is not a picture frame"));
    }
    let path = super::files::check_path(ui, a.text("path").unwrap_or(""), true)?;
    let img = nvp_io::read_image(&path).map_err(|e| ApiError::new(e.to_string()))?;
    let (img, _) = img.fit_within(ui.gpu_max_side);
    ui.api_run(|ui| ui.fill_image_frame(id, img))?;
    Ok(Out::ok("picture set"))
}

fn table_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (c, s) = corner_size(a)?;
    select_parent(ui, a)?;
    ui.table_sel = None;
    if let Some(text) = a.text("text") {
        let mut data = nvp_core::TableData::from_text(text, s.0, 60.0)
            .ok_or_else(|| ApiError::new("the text has no cells"))?;
        let cols = data.cols().max(1) as f32;
        for w in &mut data.col_widths {
            *w = (s.0 / cols).max(nvp_core::table::MIN_CELL);
        }
        let (family, px) = (ui.text_defaults.family.clone(), 36.0);
        for cell in &mut data.cells {
            cell.text.family = family.clone();
            cell.text.size = px;
        }
        data.header_rows = 1;
        data.header_fill = Some([225, 225, 225, 255]);
        ui.api_run(|ui| ui.insert_table(data, c))?;
    } else {
        ui.new_table = (
            a.int("rows").unwrap_or(3) as usize,
            a.int("columns").unwrap_or(3) as usize,
        );
        ui.api_run(|ui| ui.add_table(c, s))?;
    }
    let id = ui
        .selected
        .ok_or_else(|| ApiError::new("the table was not made; are the fonts loaded yet?"))?;
    Ok(Out::json(json!({"layer": id.0})))
}

fn table_of(ui: &Ui, id: LayerId) -> Result<&nvp_core::TableData, ApiError> {
    ui.doc
        .table(id)
        .ok_or_else(|| ApiError::new("that layer is not a table"))
}

fn table_describe(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    let t = table_of(ui, id)?;
    let cells: Vec<Vec<String>> = (0..t.rows())
        .map(|r| {
            (0..t.cols())
                .map(|c| {
                    t.cell(r, c)
                        .map(|x| x.text.text.clone())
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();
    let formulas: Vec<_> = (0..t.rows())
        .flat_map(|r| (0..t.cols()).map(move |c| (r, c)))
        .filter_map(|(r, c)| {
            let f = t.cell(r, c)?.formula.as_ref()?;
            Some(json!({"row": r, "column": c, "formula": f}))
        })
        .collect();
    Ok(Out::json(json!({
        "rows": t.rows(),
        "columns": t.cols(),
        "header_rows": t.header_rows,
        "border_width": t.border_width,
        "padding": t.padding,
        "cells": cells,
        "formulas": formulas,
    })))
}

fn fill_arg(a: &Args, name: &str) -> Result<Option<Option<[u8; 4]>>, ApiError> {
    match a.text(name) {
        None => Ok(None),
        Some("none") => Ok(Some(None)),
        Some(_) => a
            .color(name)
            .map(|c| Some(Some(c)))
            .ok_or_else(|| ApiError::new(format!("{name} must be #rrggbb, #rrggbbaa or \"none\""))),
    }
}

fn table_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    table_of(ui, id)?;
    let header = fill_arg(a, "header_fill")?;
    let band = fill_arg(a, "band_fill")?;
    let (bw, bc, pad, hr) = (
        a.num("border_width"),
        a.color("border_color"),
        a.num("padding"),
        a.int("header_rows"),
    );
    let (rows, cols) = {
        let t = table_of(ui, id)?;
        (t.rows(), t.cols())
    };
    let sizes = |key: &str, n: usize| -> Result<Option<Vec<f32>>, ApiError> {
        let Some(v) = a.numbers(key) else {
            return Ok(None);
        };
        if v.len() != n
            || v.iter()
                .any(|x| !x.is_finite() || *x < 4.0 || *x > 20_000.0)
        {
            return Err(ApiError::new(format!(
                "{key} needs {n} numbers from 4 to 20000"
            )));
        }
        Ok(Some(v.iter().map(|x| *x as f32).collect()))
    };
    let widths = sizes("col_widths", cols)?;
    let heights = sizes("row_heights", rows)?;
    ui.api_run(|ui| {
        ui.set_table(id, |t| {
            if let Some(w) = widths {
                t.col_widths = w;
            }
            if let Some(h) = heights {
                t.row_heights = h;
            }
            if let Some(v) = bw {
                t.border_width = v as f32;
            }
            if let Some(c) = bc {
                t.border_color = c;
            }
            if let Some(v) = pad {
                t.padding = v as f32;
            }
            if let Some(v) = hr {
                t.header_rows = v as u16;
            }
            if let Some(h) = header {
                t.header_fill = h;
            }
            if let Some(b) = band {
                t.band_fill = b;
            }
        })
    })?;
    Ok(Out::ok("changed"))
}

fn table_set_cell(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    let t = table_of(ui, id)?;
    let (r, c) = (
        a.int("row").unwrap_or(0) as usize,
        a.int("column").unwrap_or(0) as usize,
    );
    if r >= t.rows() || c >= t.cols() {
        return Err(ApiError::new(format!(
            "the table has {} rows and {} columns (counting from 0)",
            t.rows(),
            t.cols()
        )));
    }
    let fill = fill_arg(a, "fill")?;
    let text = a.text("text").map(str::to_string);
    let (size, bold, italic, color) = (
        a.num("size"),
        a.flag("bold"),
        a.flag("italic"),
        a.color("color"),
    );
    let valign = a.text("valign").map(|v| match v {
        "centre" => nvp_core::VAlign::Centre,
        "bottom" => nvp_core::VAlign::Bottom,
        _ => nvp_core::VAlign::Top,
    });
    ui.api_run(|ui| {
        ui.set_table(id, |t| {
            let (or, oc) = t.origin(r, c);
            if let Some(cell) = t.cell_mut(or, oc) {
                if let Some(v) = valign {
                    cell.valign = v;
                }
                if let Some(s) = text {
                    cell.text.text = s;
                }
                if let Some(v) = size {
                    cell.text.size = v as f32;
                }
                if let Some(v) = bold {
                    cell.text.bold = v;
                }
                if let Some(v) = italic {
                    cell.text.italic = v;
                }
                if let Some(v) = color {
                    cell.text.color = v;
                }
                if let Some(f) = fill {
                    cell.fill = f;
                }
            }
        })
    })?;
    Ok(Out::ok("changed"))
}

fn table_edit(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    let (rows, cols) = {
        let t = table_of(ui, id)?;
        (t.rows(), t.cols())
    };
    let op = a.text("op").unwrap_or("").to_string();
    let r = a.int("row").unwrap_or(0) as usize;
    let c = a.int("column").unwrap_or(0) as usize;
    let r2 = a.int("row2").map_or(r, |v| v as usize);
    let c2 = a.int("column2").map_or(c, |v| v as usize);
    let bad = match op.as_str() {
        "insert_row" => r > rows || rows >= nvp_core::table::MAX_TABLE_ROWS,
        "insert_column" => c > cols || cols >= nvp_core::table::MAX_TABLE_COLS,
        "delete_row" => r >= rows || rows == 1,
        "delete_column" => c >= cols || cols == 1,
        "merge" => r2 >= rows || c2 >= cols || r2 < r || c2 < c || (r == r2 && c == c2),
        "unmerge" => r >= rows || c >= cols,
        _ => true,
    };
    if bad {
        return Err(ApiError::new(format!(
            "{op} does not fit a table of {rows} rows and {cols} columns"
        )));
    }
    ui.api_run(|ui| {
        ui.set_table(id, |t| match op.as_str() {
            "insert_row" => t.insert_row(r, 60.0),
            "insert_column" => t.insert_col(c, 200.0),
            "delete_row" => t.delete_row(r),
            "delete_column" => t.delete_col(c),
            "merge" => t.merge(r, c, r2, c2),
            _ => t.unmerge(r, c),
        })
    })?;
    Ok(Out::ok("done"))
}

/// A style named by id or by name.
fn style_arg(ui: &Ui, a: &Args) -> Result<u32, ApiError> {
    let key = a.text("style").unwrap_or("").trim();
    let sheet = ui.doc.styles();
    if let Ok(n) = key.parse::<u32>()
        && sheet.table_style(n).is_some()
    {
        return Ok(n);
    }
    sheet
        .table_style_named(key)
        .map(|s| s.id)
        .ok_or_else(|| ApiError::new(format!("no table style \"{key}\"; see table_style_list")))
}

fn table_style_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .doc
        .styles()
        .tables
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "name": s.name,
                "header_rows": s.header_rows,
                "border_width": s.border_width,
                "padding": s.padding,
            })
        })
        .collect();
    Ok(Out::json(json!({ "styles": list })))
}

fn table_style_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    table_of(ui, id)?;
    let name = a.text("name").unwrap_or("Table style").to_string();
    let mut made = None;
    ui.api_run(|ui| made = ui.table_style_from(id, &name))?;
    let sid = made.ok_or_else(|| ApiError::new("the style was not made"))?;
    Ok(Out::json(json!({ "style": sid })))
}

fn table_style_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    table_of(ui, id)?;
    let sid = style_arg(ui, a)?;
    ui.api_run(|ui| {
        ui.table_style_apply(id, sid);
    })?;
    Ok(Out::ok("applied"))
}

fn table_style_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let sid = style_arg(ui, a)?;
    ui.api_run(|ui| {
        ui.table_style_delete(sid);
    })?;
    Ok(Out::ok("deleted"))
}

fn table_sort(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    table_of(ui, id)?;
    let col = a.int("column").unwrap_or(0) as usize;
    let desc = a.flag("descending").unwrap_or(false);
    ui.api_run(|ui| {
        ui.sort_table(id, col, !desc);
    })?;
    Ok(Out::ok("sorted"))
}

fn table_formula(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    let t = table_of(ui, id)?;
    let (r, c) = (
        a.int("row").unwrap_or(0) as usize,
        a.int("column").unwrap_or(0) as usize,
    );
    if r >= t.rows() || c >= t.cols() {
        return Err(ApiError::new(format!(
            "the table has {} rows and {} columns (counting from 0)",
            t.rows(),
            t.cols()
        )));
    }
    let f = a.text("formula").unwrap_or("").trim().to_string();
    if f.chars().count() > nvp_core::tablecalc::MAX_FORMULA_LEN {
        return Err(ApiError::new(format!(
            "a formula may have at most {} characters",
            nvp_core::tablecalc::MAX_FORMULA_LEN
        )));
    }
    ui.api_run(|ui| {
        ui.set_cell_formula(id, r, c, (!f.is_empty()).then_some(f.as_str()));
    })?;
    let shown = ui
        .doc
        .table(id)
        .and_then(|t| t.cell(r, c))
        .map(|x| x.text.text.clone())
        .unwrap_or_default();
    Ok(Out::json(json!({ "value": shown })))
}

fn table_split(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = layer(ui, a)?;
    table_of(ui, id)?;
    let frames = if a.has("frames") {
        a.layers(ui, "frames")?
    } else {
        Vec::new()
    };
    let spec = crate::tablefeat::SplitSpec {
        frames,
        height: a.num("height").map(|h| h as f32),
        gap: a.num("gap").unwrap_or(40.0) as f32,
        repeat_header: a.flag("repeat_header").unwrap_or(true),
    };
    let mut report = None;
    let mut error = None;
    ui.api_run(|ui| match ui.split_table(id, &spec) {
        Ok(r) => report = Some(r),
        Err(e) => error = Some(e),
    })?;
    if let Some(e) = error {
        return Err(ApiError::new(e));
    }
    let r = report.ok_or_else(|| ApiError::new("the table was not split"))?;
    Ok(Out::json(json!({
        "layers": r.layers.iter().map(|l| l.0).collect::<Vec<_>>(),
        "pieces": r.layers.len(),
        "too_tall_rows": r.forced,
        "formulas_written_as_values": r.frozen_formulas,
    })))
}
