//! Tables: how big the rows are, and drawing a table to a picture. Row heights grow with the
//! text in their cells; the record only keeps the least a row may have.

use nvp_core::{FrameData, TableData};
use tiny_skia::{Color, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};

use crate::fonts::FontLibrary;
use crate::render::{Rendered, TextError, render_in};

/// Room around the table in its picture, for the outer lines.
pub const TABLE_PAD: f32 = 4.0;
const MAX_SIDE: f32 = 16_384.0;
const MAX_PIXELS: f64 = 64_000_000.0;

/// Where the columns and rows are, from the table's top-left corner.
#[derive(Clone, Debug, PartialEq)]
pub struct TableLayout {
    /// Left edge of every column and the right edge of the last (`cols + 1` numbers).
    pub col_x: Vec<f32>,
    /// Top edge of every row and the bottom edge of the last.
    pub row_y: Vec<f32>,
}

impl TableLayout {
    pub fn width(&self) -> f32 {
        self.col_x.last().copied().unwrap_or(0.0)
    }

    pub fn height(&self) -> f32 {
        self.row_y.last().copied().unwrap_or(0.0)
    }

    /// The rectangle of the cell at (`r`, `c`), or of the merged cell that covers it:
    /// (left, top, right, bottom).
    pub fn cell_rect(&self, t: &TableData, r: usize, c: usize) -> (f32, f32, f32, f32) {
        let (or, oc) = t.origin(r, c);
        let (rs, cs) = t.cell(or, oc).map_or((1, 1), |x| {
            (usize::from(x.row_span), usize::from(x.col_span))
        });
        let (r1, c1) = ((or + rs).min(t.rows()), (oc + cs).min(t.cols()));
        (
            self.col_x[oc],
            self.row_y[or],
            self.col_x[c1],
            self.row_y[r1],
        )
    }

    /// The cell at table point (`x`, `y`), as its merged cell's origin.
    pub fn hit(&self, t: &TableData, x: f32, y: f32) -> Option<(usize, usize)> {
        if x < 0.0 || y < 0.0 || x >= self.width() || y >= self.height() {
            return None;
        }
        let c = self.col_x.partition_point(|&v| v <= x).saturating_sub(1);
        let r = self.row_y.partition_point(|&v| v <= y).saturating_sub(1);
        Some(t.origin(r.min(t.rows() - 1), c.min(t.cols() - 1)))
    }
}

/// The height a cell's text needs at `width` (0 for no text).
fn text_height(lib: &FontLibrary, text: &nvp_core::TextData, width: f32) -> f32 {
    if text.text.is_empty() {
        return 0.0;
    }
    let mut d = text.clone();
    d.box_width = Some(width.max(1.0));
    crate::layout::lay_out(lib, &d, &[]).map_or(0.0, |l| l.sizes[0].1)
}

/// The grid of a table with the row heights its text needs.
pub fn table_layout(lib: &FontLibrary, t: &TableData) -> Option<TableLayout> {
    if lib.is_empty() {
        return None;
    }
    let mut col_x = vec![0.0f32];
    for w in &t.col_widths {
        col_x.push(col_x[col_x.len() - 1] + w);
    }
    let mut heights = t.row_heights.clone();
    let pad2 = 2.0 * t.padding;
    // Single-row cells first, then the cells that span rows (the last row they cover gives way).
    for pass in 0..2 {
        for r in 0..t.rows() {
            for c in 0..t.cols() {
                let Some(cell) = t.cell(r, c) else { continue };
                if cell.merged_into.is_some() {
                    continue;
                }
                let spans_rows = cell.row_span > 1;
                if spans_rows != (pass == 1) {
                    continue;
                }
                let c1 = (c + usize::from(cell.col_span)).min(t.cols());
                let width = col_x[c1] - col_x[c] - pad2;
                let need = text_height(lib, &cell.text, width) + pad2;
                let r1 = (r + usize::from(cell.row_span)).min(t.rows());
                let have: f32 = heights[r..r1].iter().sum();
                if need > have {
                    heights[r1 - 1] += need - have;
                }
            }
        }
    }
    let mut row_y = vec![0.0f32];
    for h in &heights {
        row_y.push(row_y[row_y.len() - 1] + h);
    }
    Some(TableLayout { col_x, row_y })
}

fn colour(c: [u8; 4]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

/// Draws the table: fills, the text of every cell, and the lines. The table's top-left corner is
/// at (`TABLE_PAD`, `TABLE_PAD`) in the picture.
pub fn render_table(
    lib: &FontLibrary,
    t: &TableData,
) -> Result<(Rendered, TableLayout), TextError> {
    let lay = table_layout(lib, t).ok_or(TextError::NoFont)?;
    let (w, h) = (
        (lay.width() + 2.0 * TABLE_PAD).ceil(),
        (lay.height() + 2.0 * TABLE_PAD).ceil(),
    );
    if w > MAX_SIDE || h > MAX_SIDE || f64::from(w) * f64::from(h) > MAX_PIXELS {
        return Err(TextError::TooBig);
    }
    let mut canvas = Pixmap::new(w as u32, h as u32).ok_or(TextError::TooBig)?;
    let off = TABLE_PAD;
    // Fills.
    for r in 0..t.rows() {
        for c in 0..t.cols() {
            if t.cell(r, c).is_none_or(|x| x.merged_into.is_some()) {
                continue;
            }
            let Some(fill) = t.fill_of(r, c) else {
                continue;
            };
            let (x0, y0, x1, y1) = lay.cell_rect(t, r, c);
            if let Some(rect) = tiny_skia::Rect::from_ltrb(x0 + off, y0 + off, x1 + off, y1 + off) {
                let mut p = Paint::default();
                p.set_color(colour(fill));
                canvas.fill_rect(rect, &p, Transform::identity(), None);
            }
        }
    }
    // Text.
    for r in 0..t.rows() {
        for c in 0..t.cols() {
            let Some(cell) = t.cell(r, c) else { continue };
            if cell.merged_into.is_some() || cell.text.text.is_empty() {
                continue;
            }
            let (x0, y0, x1, y1) = lay.cell_rect(t, r, c);
            let (cw, ch) = (
                (x1 - x0 - 2.0 * t.padding).max(1.0),
                (y1 - y0 - 2.0 * t.padding).max(1.0),
            );
            let mut frame = FrameData::fixed(cw, ch);
            frame.v_align = cell.valign;
            let Ok(pic) = render_in(lib, &cell.text, Some(&frame)) else {
                continue;
            };
            let Some(mut src) = Pixmap::new(pic.width, pic.height) else {
                continue;
            };
            for (dst, px) in src.pixels_mut().iter_mut().zip(pic.rgba.as_chunks::<4>().0) {
                *dst = tiny_skia::ColorU8::from_rgba(px[0], px[1], px[2], px[3]).premultiply();
            }
            // The picture has room around the text for outline and shadow.
            let pad = cell.text.padding() as f32;
            canvas.draw_pixmap(
                (x0 + t.padding - pad + off).round() as i32,
                (y0 + t.padding - pad + off).round() as i32,
                src.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }
    // Lines: the edges of every cell, each once.
    if t.border_width > 0.0 {
        let mut seen: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mut pb = PathBuilder::new();
        for r in 0..t.rows() {
            for c in 0..t.cols() {
                if t.cell(r, c).is_none_or(|x| x.merged_into.is_some()) {
                    continue;
                }
                let (x0, y0, x1, y1) = lay.cell_rect(t, r, c);
                for (ax, ay, bx, by) in [
                    (x0, y0, x1, y0),
                    (x1, y0, x1, y1),
                    (x0, y1, x1, y1),
                    (x0, y0, x0, y1),
                ] {
                    let key = (
                        ax.round() as i32,
                        ay.round() as i32,
                        bx.round() as i32,
                        by.round() as i32,
                    );
                    if !seen.contains(&key) {
                        seen.push(key);
                        pb.move_to(ax + off, ay + off);
                        pb.line_to(bx + off, by + off);
                    }
                }
            }
        }
        if let Some(path) = pb.finish() {
            let mut p = Paint::default();
            p.set_color(colour(t.border_color));
            p.anti_alias = true;
            let stroke = Stroke {
                width: t.border_width,
                line_cap: LineCap::Square,
                ..Stroke::default()
            };
            canvas.stroke_path(&path, &p, &stroke, Transform::identity(), None);
        }
    }
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in canvas.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok((
        Rendered {
            width: w as u32,
            height: h as u32,
            rgba,
            overflow: false,
        },
        lay,
    ))
}

/// Draws the table at the scale of a view, so fills, lines and the text of the cells stay sharp
/// when the page is magnified. `layer_to_target` maps the table's own picture pixels (the table's
/// corner is at (`TABLE_PAD`, `TABLE_PAD`)) to pixels of a `target`-sized render. Returns `None`
/// when no part of the table lands inside the target. Only the part inside the target is drawn.
pub fn render_table_in_view(
    lib: &FontLibrary,
    t: &TableData,
    layer_to_target: nvp_core::Transform,
    target: (u32, u32),
) -> Result<Option<crate::render::ViewPicture>, TextError> {
    let lay = table_layout(lib, t).ok_or(TextError::NoFont)?;
    let s = layer_to_target.determinant().abs().sqrt();
    if !s.is_finite() || s <= 0.0 {
        return Ok(None);
    }
    let off = TABLE_PAD;
    let (w, h) = (lay.width() + 2.0 * off, lay.height() + 2.0 * off);
    let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|p| layer_to_target.apply(p));
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let (bx0, by0) = (
        (x0.floor() as i64 - 1).max(0),
        (y0.floor() as i64 - 1).max(0),
    );
    let (bx1, by1) = (
        (x1.ceil() as i64 + 1).min(i64::from(target.0)),
        (y1.ceil() as i64 + 1).min(i64::from(target.1)),
    );
    if bx1 <= bx0 || by1 <= by0 || !x0.is_finite() || !y0.is_finite() {
        return Ok(None);
    }
    let (bw, bh) = ((bx1 - bx0) as u32, (by1 - by0) as u32);
    let mut canvas = Pixmap::new(bw, bh).ok_or(TextError::TooBig)?;
    let local = layer_to_target.then(nvp_core::Transform::translate(-(bx0 as f32), -(by0 as f32)));
    let ts = Transform::from_row(local.a, local.b, local.c, local.d, local.tx, local.ty);
    // Fills.
    for r in 0..t.rows() {
        for c in 0..t.cols() {
            if t.cell(r, c).is_none_or(|x| x.merged_into.is_some()) {
                continue;
            }
            let Some(fill) = t.fill_of(r, c) else {
                continue;
            };
            let (cx0, cy0, cx1, cy1) = lay.cell_rect(t, r, c);
            if let Some(rect) =
                tiny_skia::Rect::from_ltrb(cx0 + off, cy0 + off, cx1 + off, cy1 + off)
            {
                let mut p = Paint::default();
                p.set_color(colour(fill));
                p.anti_alias = true;
                canvas.fill_path(
                    &PathBuilder::from_rect(rect),
                    &p,
                    tiny_skia::FillRule::Winding,
                    ts,
                    None,
                );
            }
        }
    }
    // The text of every cell, drawn at the view's scale in a fixed frame.
    for r in 0..t.rows() {
        for c in 0..t.cols() {
            let Some(cell) = t.cell(r, c) else { continue };
            if cell.merged_into.is_some() || cell.text.text.is_empty() {
                continue;
            }
            let (cx0, cy0, cx1, cy1) = lay.cell_rect(t, r, c);
            let (cw, ch) = (
                (cx1 - cx0 - 2.0 * t.padding).max(1.0),
                (cy1 - cy0 - 2.0 * t.padding).max(1.0),
            );
            let mut frame = FrameData::fixed(cw, ch);
            frame.v_align = cell.valign;
            let pad = cell.text.padding() as f32;
            let cell_to_target = nvp_core::Transform::translate(
                cx0 + t.padding - pad + off,
                cy0 + t.padding - pad + off,
            )
            .then(layer_to_target);
            let Ok(Some(pic)) = crate::render::render_in_view(
                lib,
                &cell.text,
                &[&frame],
                0,
                cell_to_target,
                target,
            ) else {
                continue;
            };
            let Some(mut src) = Pixmap::new(pic.width, pic.height) else {
                continue;
            };
            for (dst, px) in src.pixels_mut().iter_mut().zip(pic.rgba.as_chunks::<4>().0) {
                *dst = tiny_skia::ColorU8::from_rgba(px[0], px[1], px[2], px[3]).premultiply();
            }
            canvas.draw_pixmap(
                pic.origin.0 - bx0 as i32,
                pic.origin.1 - by0 as i32,
                src.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }
    // Lines: the edges of every cell, each once.
    if t.border_width > 0.0 {
        let mut seen: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mut pb = PathBuilder::new();
        for r in 0..t.rows() {
            for c in 0..t.cols() {
                if t.cell(r, c).is_none_or(|x| x.merged_into.is_some()) {
                    continue;
                }
                let (cx0, cy0, cx1, cy1) = lay.cell_rect(t, r, c);
                for (ax, ay, bx, by) in [
                    (cx0, cy0, cx1, cy0),
                    (cx1, cy0, cx1, cy1),
                    (cx0, cy1, cx1, cy1),
                    (cx0, cy0, cx0, cy1),
                ] {
                    let key = (
                        ax.round() as i32,
                        ay.round() as i32,
                        bx.round() as i32,
                        by.round() as i32,
                    );
                    if !seen.contains(&key) {
                        seen.push(key);
                        pb.move_to(ax + off, ay + off);
                        pb.line_to(bx + off, by + off);
                    }
                }
            }
        }
        if let Some(path) = pb.finish() {
            let mut p = Paint::default();
            p.set_color(colour(t.border_color));
            p.anti_alias = true;
            let stroke = Stroke {
                width: t.border_width,
                line_cap: LineCap::Square,
                ..Stroke::default()
            };
            canvas.stroke_path(&path, &p, &stroke, ts, None);
        }
    }
    let mut rgba = Vec::with_capacity((bw as usize) * (bh as usize) * 4);
    for px in canvas.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok(Some(crate::render::ViewPicture {
        origin: (bx0 as i32, by0 as i32),
        width: bw,
        height: bh,
        rgba,
    }))
}
