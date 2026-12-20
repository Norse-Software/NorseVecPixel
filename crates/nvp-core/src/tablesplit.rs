//! Splitting a table whose rows do not fit one frame or page into pieces that continue in the
//! next one, with the header rows repeated on every piece. The cuts fall only between rows that no
//! merged cell crosses. A row taller than the room is kept whole in a piece of its own (and
//! counted in `forced`). The planner is pure: it works from the heights the rows have when drawn.

use std::ops::Range;

use crate::table::TableData;

/// Why a table cannot be split as asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplitError {
    /// No room was given.
    NoRoom,
    /// The frames given are used up with `rows_left` rows still to place.
    NotEnoughRoom { pieces: usize, rows_left: usize },
}

impl std::fmt::Display for SplitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRoom => f.write_str("no height to split into was given"),
            Self::NotEnoughRoom { pieces, rows_left } => write!(
                f,
                "the {pieces} frame(s) hold the table only until {rows_left} row(s) are left; \
                 add frames or give more room"
            ),
        }
    }
}

/// One piece of a split table.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// The rows of the original table it shows (after the repeated header, if any).
    pub rows: Range<usize>,
    /// The header rows are repeated on top of this piece (never true for the first piece, which
    /// has the real header).
    pub repeats_header: bool,
    /// Height the piece takes.
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SplitPlan {
    pub pieces: Vec<Piece>,
    /// Pieces that hold one row taller than the room they were given.
    pub forced: usize,
}

/// The cuts that can be made: `ok[b]` is true when no merged cell crosses the line before row `b`.
fn cut_lines(t: &TableData) -> Vec<bool> {
    let (rows, cols) = (t.rows(), t.cols());
    let mut ok = vec![true; rows + 1];
    for r in 0..rows {
        for c in 0..cols {
            let span = usize::from(t.cells[r * cols + c].row_span);
            let end = (r + span).min(rows + 1);
            for line in ok.iter_mut().take(end).skip(r + 1) {
                *line = false;
            }
        }
    }
    ok
}

/// Plans the pieces. `heights` are the drawn row heights, `limits` the room of each piece in
/// turn; when `repeat_last` is true the last limit is used for every further piece, otherwise
/// running out of limits is an error.
pub fn plan(
    t: &TableData,
    heights: &[f32],
    limits: &[f32],
    repeat_last: bool,
    repeat_header: bool,
) -> Result<SplitPlan, SplitError> {
    let rows = t.rows();
    if limits.is_empty() || heights.len() != rows {
        return Err(SplitError::NoRoom);
    }
    let ok = cut_lines(t);
    let head = usize::from(t.header_rows).min(rows);
    let repeat = repeat_header && head > 0 && head < rows && ok[head];
    let head_h: f32 = heights[..head].iter().sum();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut forced = 0;
    let mut cur = 0usize;
    while cur < rows {
        let k = pieces.len();
        let limit = match limits.get(k) {
            Some(l) => *l,
            None if repeat_last => *limits.last().unwrap_or(&0.0),
            None => {
                return Err(SplitError::NotEnoughRoom {
                    pieces: k,
                    rows_left: rows - cur,
                });
            }
        };
        let limit = if limit.is_finite() { limit } else { 0.0 };
        if k > 4000 {
            break;
        }
        let first_piece = k == 0;
        let base = if !first_piece && repeat { head_h } else { 0.0 };
        // The first piece owns the header; it needs at least one body row beside it.
        let min_end = if first_piece {
            (head + 1).min(rows)
        } else {
            cur + 1
        };
        let mut e = (min_end..=rows).find(|&e| ok[e]).unwrap_or(rows);
        let sum = |from: usize, to: usize| -> f32 { heights[from..to].iter().sum() };
        let mut used = base + sum(cur, e);
        let was_forced = used > limit;
        if !was_forced {
            for n in (e + 1..=rows).filter(|&n| ok[n]) {
                let u = base + sum(cur, n);
                if u > limit {
                    break;
                }
                e = n;
                used = u;
            }
        }
        if was_forced {
            forced += 1;
        }
        pieces.push(Piece {
            rows: cur..e,
            repeats_header: !first_piece && repeat,
            height: used,
        });
        cur = e;
    }
    Ok(SplitPlan { pieces, forced })
}

/// Makes the table of one piece. Formulas are written out as the values they show, because their
/// cell references would point at the wrong rows after the cut.
pub fn piece_table(t: &TableData, piece: &Piece) -> TableData {
    let cols = t.cols();
    let head = usize::from(t.header_rows).min(t.rows());
    let mut rows: Vec<usize> = Vec::new();
    if piece.repeats_header {
        rows.extend(0..head);
    }
    rows.extend(piece.rows.clone());
    let mut out = t.clone();
    out.row_heights = rows.iter().map(|&r| t.row_heights[r]).collect();
    out.cells = rows
        .iter()
        .flat_map(|&r| t.cells[r * cols..(r + 1) * cols].iter().cloned())
        .collect();
    out.header_rows = if piece.repeats_header || piece.rows.start == 0 {
        t.header_rows.min(rows.len() as u16)
    } else {
        0
    };
    for c in &mut out.cells {
        c.formula = None;
        c.merged_into = None;
    }
    out.sanitize();
    out
}

/// How many cells hold a formula (they are frozen when a table is split).
pub fn formula_count(t: &TableData) -> usize {
    t.cells.iter().filter(|c| c.formula.is_some()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: usize) -> TableData {
        let mut t = TableData::new(rows, 2, 100.0, 40.0);
        t.header_rows = 1;
        for r in 0..rows {
            t.cell_mut(r, 0).unwrap().text.text = format!("r{r}");
        }
        t
    }

    fn heights(t: &TableData) -> Vec<f32> {
        t.row_heights.clone()
    }

    #[test]
    fn rows_fill_each_piece_and_the_header_repeats() {
        let t = table(10);
        // Room for 4 rows of 40 per piece.
        let p = plan(&t, &heights(&t), &[160.0], true, true).unwrap();
        let rows: Vec<_> = p.pieces.iter().map(|x| x.rows.clone()).collect();
        // First piece: header + 3 body rows; next ones: repeated header + 3 body rows.
        assert_eq!(rows, vec![0..4, 4..7, 7..10]);
        assert!(!p.pieces[0].repeats_header && p.pieces[1].repeats_header);
        assert_eq!(p.forced, 0);
        let second = piece_table(&t, &p.pieces[1]);
        assert_eq!(second.rows(), 4);
        assert_eq!(second.header_rows, 1);
        assert_eq!(second.cell(0, 0).unwrap().text.text, "r0");
        assert_eq!(second.cell(1, 0).unwrap().text.text, "r4");
        let first = piece_table(&t, &p.pieces[0]);
        assert_eq!(first.rows(), 4);
        // Without repeating, the later pieces are plain bodies.
        let q = plan(&t, &heights(&t), &[160.0], true, false).unwrap();
        let rows: Vec<_> = q.pieces.iter().map(|x| x.rows.clone()).collect();
        assert_eq!(rows, vec![0..4, 4..8, 8..10]);
        assert_eq!(piece_table(&t, &q.pieces[1]).header_rows, 0);
    }

    #[test]
    fn merged_cells_are_never_cut_and_tall_rows_are_kept_whole() {
        let mut t = table(8);
        t.merge(3, 0, 5, 0);
        let p = plan(&t, &heights(&t), &[160.0], true, true).unwrap();
        for piece in &p.pieces {
            assert!(piece.rows.start != 4 && piece.rows.start != 5);
        }
        let cut = piece_table(&t, &p.pieces[0]);
        assert!(cut.cells.iter().all(|c| c.row_span as usize <= cut.rows()));
        let mut tall = table(4);
        tall.row_heights[2] = 500.0;
        let q = plan(&tall, &heights(&tall), &[100.0], true, true).unwrap();
        assert_eq!(q.forced, 1);
        assert!(q.pieces.iter().any(|x| x.rows == (2..3)));
        let all: usize = q.pieces.iter().map(|x| x.rows.len()).sum();
        assert_eq!(all, 4);
    }

    #[test]
    fn frames_that_run_out_are_reported_and_hostile_input_ends() {
        let t = table(10);
        let err = plan(&t, &heights(&t), &[160.0, 160.0], false, true).unwrap_err();
        assert_eq!(
            err,
            SplitError::NotEnoughRoom {
                pieces: 2,
                rows_left: 3
            }
        );
        assert_eq!(
            plan(&t, &heights(&t), &[], true, true),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            plan(&t, &[1.0], &[10.0], true, true),
            Err(SplitError::NoRoom)
        );
        // Zero, negative and not-a-number room: every row still lands somewhere.
        for bad in [0.0, -5.0, f32::NAN] {
            let p = plan(&t, &heights(&t), &[bad], true, true).unwrap();
            assert_eq!(p.pieces.iter().map(|x| x.rows.len()).sum::<usize>(), 10);
        }
        // A big table with a tiny room.
        let big = table(200);
        let start = std::time::Instant::now();
        let p = plan(&big, &heights(&big), &[50.0], true, true).unwrap();
        eprintln!(
            "split plan 200 rows into {} pieces: {:.3} ms",
            p.pieces.len(),
            start.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(p.pieces.len(), 199);
    }

    #[test]
    fn formulas_are_frozen_in_the_pieces() {
        let mut t = table(4);
        t.cell_mut(1, 1).unwrap().text.text = "5".into();
        t.cell_mut(2, 1).unwrap().text.text = "=B2*2".into();
        t.sanitize();
        assert_eq!(formula_count(&t), 1);
        let p = plan(&t, &heights(&t), &[100.0], true, true).unwrap();
        let tables: Vec<_> = p.pieces.iter().map(|x| piece_table(&t, x)).collect();
        assert!(tables.iter().all(|x| formula_count(x) == 0));
        assert!(
            tables
                .iter()
                .any(|x| x.cells.iter().any(|c| c.text.text == "10"))
        );
    }
}
