//! Sorting the rows of a table by one column. Numbers sort as numbers, dates as dates, anything
//! else as text (case-insensitive, with digits inside text compared as numbers, so "item 2"
//! comes before "item 10"); empty cells always go last. Header rows stay where they are. The sort
//! is stable, a whole row (cells, fills, minimum height) moves together.
//!
//! Formulas travel with their row as written: references are not rewritten, so a formula that
//! points at a cell keeps pointing at that place, not at the cell it used to point at.

use std::cmp::Ordering;

use crate::table::TableData;
use crate::tablecalc::parse_number;

/// Why a table cannot be sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortError {
    NoSuchColumn,
    /// The rows being sorted contain merged cells.
    Merged,
    /// Fewer than two rows below the header.
    NothingToSort,
}

impl std::fmt::Display for SortError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoSuchColumn => "the table has no such column",
            Self::Merged => "rows with merged cells cannot be sorted; unmerge them first",
            Self::NothingToSort => "there are fewer than two rows below the header",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Key {
    Empty,
    Num(f64),
    /// Days since 0000-03-01 (any fixed origin works).
    Date(i64),
    Text(String),
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

/// `2026-12-11`, `2026/12/11` or `11.12.2026` as a day number.
pub fn parse_date(text: &str) -> Option<i64> {
    let t = text.trim();
    let sep = ['-', '/', '.']
        .into_iter()
        .find(|s| t.matches(*s).count() == 2)?;
    let parts: Vec<&str> = t.split(sep).collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || p.len() > 4 || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let n: Vec<i64> = parts.iter().filter_map(|p| p.parse().ok()).collect();
    let (y, m, d) = if parts[0].len() == 4 && sep != '.' {
        (n[0], n[1], n[2])
    } else if parts[2].len() == 4 && sep == '.' {
        (n[2], n[1], n[0])
    } else {
        return None;
    };
    ((1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m)).then(|| days_from_civil(y, m, d))
}

fn key_of(text: &str) -> Key {
    let t = text.trim();
    if t.is_empty() {
        return Key::Empty;
    }
    if let Some(n) = parse_number(t) {
        return Key::Num(n);
    }
    if let Some(d) = parse_date(t) {
        return Key::Date(d);
    }
    Key::Text(t.to_lowercase())
}

/// Text order where runs of digits compare as numbers.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s.trim_start_matches('0').to_string()
                };
                let (u, v) = (take(&mut x), take(&mut y));
                let o = u.len().cmp(&v.len()).then_with(|| u.cmp(&v));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(p), Some(q)) => {
                if p != q {
                    return p.cmp(&q);
                }
                x.next();
                y.next();
            }
        }
    }
}

fn rank(k: &Key) -> u8 {
    match k {
        Key::Num(_) => 0,
        Key::Date(_) => 1,
        Key::Text(_) => 2,
        Key::Empty => 3,
    }
}

fn compare(a: &Key, b: &Key) -> Ordering {
    match (a, b) {
        (Key::Num(x), Key::Num(y)) => x.total_cmp(y),
        (Key::Date(x), Key::Date(y)) => x.cmp(y),
        (Key::Text(x), Key::Text(y)) => natural(x, y),
        _ => rank(a).cmp(&rank(b)),
    }
}

impl TableData {
    /// Sorts the rows below the header by `col`. Returns the new order as the old row numbers.
    pub fn sort_rows(&mut self, col: usize, ascending: bool) -> Result<Vec<usize>, SortError> {
        let (rows, cols) = (self.rows(), self.cols());
        if col >= cols {
            return Err(SortError::NoSuchColumn);
        }
        let first = usize::from(self.header_rows).min(rows);
        if rows - first < 2 {
            return Err(SortError::NothingToSort);
        }
        // Merged cells anywhere in the header would reach into the body only through a span.
        let merged_in_body = (first..rows).any(|r| {
            (0..cols).any(|c| {
                let x = &self.cells[r * cols + c];
                x.row_span > 1 || x.col_span > 1 || x.merged_into.is_some()
            })
        });
        let spans_into_body = (0..first)
            .any(|r| (0..cols).any(|c| r + usize::from(self.cells[r * cols + c].row_span) > first));
        if merged_in_body || spans_into_body {
            return Err(SortError::Merged);
        }
        let keys: Vec<Key> = (first..rows)
            .map(|r| key_of(&self.cells[r * cols + col].text.text))
            .collect();
        let mut order: Vec<usize> = (0..keys.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (&keys[a], &keys[b]);
            match (x, y) {
                (Key::Empty, Key::Empty) => Ordering::Equal,
                (Key::Empty, _) => Ordering::Greater,
                (_, Key::Empty) => Ordering::Less,
                _ => {
                    let o = compare(x, y);
                    if ascending { o } else { o.reverse() }
                }
            }
        });
        let old_cells = self.cells[first * cols..].to_vec();
        let old_heights = self.row_heights[first..].to_vec();
        for (new, &old) in order.iter().enumerate() {
            self.row_heights[first + new] = old_heights[old];
            for c in 0..cols {
                self.cells[(first + new) * cols + c] = old_cells[old * cols + c].clone();
            }
        }
        self.sanitize();
        Ok(order.into_iter().map(|o| o + first).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(t: &TableData, c: usize) -> Vec<String> {
        (0..t.rows())
            .map(|r| t.cell(r, c).unwrap().text.text.clone())
            .collect()
    }

    fn table(rows: &[&[&str]]) -> TableData {
        let mut t = TableData::new(rows.len(), rows[0].len(), 100.0, 40.0);
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                t.cell_mut(r, c).unwrap().text.text = (*v).to_string();
            }
        }
        t
    }

    #[test]
    fn numbers_sort_as_numbers_and_the_header_stays() {
        let mut t = table(&[
            &["n", "x"],
            &["10", "a"],
            &["9", "b"],
            &["", "c"],
            &["1,500", "d"],
        ]);
        t.header_rows = 1;
        let order = t.sort_rows(0, true).unwrap();
        assert_eq!(col(&t, 0), ["n", "9", "10", "1,500", ""]);
        assert_eq!(col(&t, 1), ["x", "b", "a", "d", "c"]);
        assert_eq!(order, [2, 1, 4, 3]);
        t.sort_rows(0, false).unwrap();
        // Descending still puts the empty cell last.
        assert_eq!(col(&t, 0), ["n", "1,500", "10", "9", ""]);
    }

    #[test]
    fn dates_and_text_sort_in_their_own_way_and_ties_keep_their_order() {
        let mut d = table(&[
            &["2026-12-01"],
            &["2025/03/09"],
            &["31.01.2026"],
            &["2026-02-30"],
        ]);
        d.sort_rows(0, true).unwrap();
        // 30 February is not a date, so it is text and goes after the dates.
        assert_eq!(
            col(&d, 0),
            ["2025/03/09", "31.01.2026", "2026-12-01", "2026-02-30"]
        );
        let mut t = table(&[
            &["item 10", "1"],
            &["Item 2", "2"],
            &["item 2", "3"],
            &["Apple", "4"],
        ]);
        t.sort_rows(0, true).unwrap();
        assert_eq!(col(&t, 0), ["Apple", "Item 2", "item 2", "item 10"]);
        // The two "item 2" rows kept their order (stable).
        assert_eq!(col(&t, 1), ["4", "2", "3", "1"]);
    }

    #[test]
    fn row_heights_and_fills_move_with_their_row() {
        let mut t = table(&[&["b"], &["a"]]);
        t.row_heights = vec![50.0, 90.0];
        t.cell_mut(1, 0).unwrap().fill = Some([1, 2, 3, 255]);
        t.sort_rows(0, true).unwrap();
        assert_eq!(t.row_heights, [90.0, 50.0]);
        assert_eq!(t.cell(0, 0).unwrap().fill, Some([1, 2, 3, 255]));
    }

    #[test]
    fn refusals_leave_the_table_alone() {
        let mut t = table(&[&["b", "x"], &["a", "y"], &["c", "z"]]);
        assert_eq!(t.sort_rows(5, true), Err(SortError::NoSuchColumn));
        t.merge(1, 0, 2, 0);
        let before = t.clone();
        assert_eq!(t.sort_rows(0, true), Err(SortError::Merged));
        assert_eq!(t, before);
        let mut one = table(&[&["a"], &["b"]]);
        one.header_rows = 1;
        assert_eq!(one.sort_rows(0, true), Err(SortError::NothingToSort));
    }

    #[test]
    fn formulas_travel_with_their_row_and_recalculate() {
        let mut t = table(&[&["3", "=A1*2"], &["1", "=A2*2"], &["2", "=A3*2"]]);
        t.sanitize();
        t.sort_rows(0, true).unwrap();
        // The formulas keep pointing at the places they were written for.
        assert_eq!(col(&t, 0), ["1", "2", "3"]);
        assert_eq!(col(&t, 1), ["4", "6", "2"]);
        assert_eq!(t.cell(0, 1).unwrap().formula.as_deref(), Some("=A2*2"));
    }

    #[test]
    fn a_big_table_sorts_quickly() {
        let mut t = TableData::new(200, 40, 50.0, 20.0);
        for r in 0..200 {
            t.cell_mut(r, 3).unwrap().text.text = format!("{}", (r * 7919) % 200);
        }
        let start = std::time::Instant::now();
        t.sort_rows(3, true).unwrap();
        eprintln!("sort 200x40: {:.3} ms", start.elapsed().as_secs_f64() * 1e3);
        assert_eq!(t.cell(0, 3).unwrap().text.text, "0");
        assert_eq!(t.cell(199, 3).unwrap().text.text, "199");
    }
}
