//! Data merge: a table of records (from a CSV, TSV or JSON file) and the `{Column}` placeholders
//! in the document's text and picture frames that take their values from one record.
//!
//! This module is the pure part: the data model, the cleaning rules and the placeholder search.
//! Reading the files is `nvp_io::datasource`; applying a record to a document is the merge in
//! the program (`nvp-ui/src/datamerge.rs`), because redrawing text needs the fonts.

use std::ops::Range;

/// Most records a data source holds.
pub const MAX_RECORDS: usize = 100_000;
/// Most columns.
pub const MAX_COLUMNS: usize = 256;
/// Longest value, in bytes (longer ones are cut on a character boundary).
pub const MAX_VALUE_BYTES: usize = 20_000;
/// Longest column name, in characters.
pub const MAX_NAME_CHARS: usize = 60;

/// The names a `{...}` field can already have: a column must not be called one of these (it
/// would never be reached), so such columns are renamed with a trailing underscore.
pub const BUILT_IN_FIELDS: [&str; 5] = ["page", "pages", "title", "author", "date"];

/// A table: named columns and records of values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataSource {
    /// Where it came from (a file name), for messages.
    pub name: String,
    pub columns: Vec<String>,
    /// Each record has exactly `columns.len()` values.
    pub records: Vec<Vec<String>>,
}

/// Turns a header cell into a usable column name: control characters, braces and line breaks
/// removed, trimmed, cut at `MAX_NAME_CHARS`; an empty result is `column N`; a name a field
/// already has gets an underscore.
pub fn clean_column(raw: &str, position: usize) -> String {
    let mut s: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '{' && *c != '}')
        .take(MAX_NAME_CHARS * 2)
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    if s.is_empty() {
        s = format!("column {}", position + 1);
    }
    let low = s.to_lowercase();
    if BUILT_IN_FIELDS.contains(&low.as_str())
        || low.starts_with("page:")
        || low.starts_with("fn:")
        || low.starts_with("var:")
    {
        s.push('_');
    }
    s
}

/// A value as the merge uses it: line breaks as `\n`, other control characters dropped, tabs
/// as spaces, cut at `MAX_VALUE_BYTES`.
pub fn clean_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_VALUE_BYTES));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let c = match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    continue;
                }
                '\n'
            }
            '\t' => ' ',
            c if c.is_control() && c != '\n' => continue,
            // Bidi controls change the order of what follows them.
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' => continue,
            c => c,
        };
        if out.len() + c.len_utf8() > MAX_VALUE_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

impl DataSource {
    /// Builds a table from raw cells: the first row is the header. Short rows are padded, long
    /// rows cut, duplicate column names get `_2`, `_3` ...; limits are enforced by an error.
    pub fn from_rows(name: &str, rows: Vec<Vec<String>>) -> Result<DataSource, String> {
        let mut it = rows.into_iter();
        let Some(head) = it.next() else {
            return Err("The data has no header row".into());
        };
        if head.len() > MAX_COLUMNS {
            return Err(format!("Too many columns (more than {MAX_COLUMNS})"));
        }
        let mut columns: Vec<String> = Vec::new();
        for (i, h) in head.iter().enumerate() {
            let base = clean_column(h, i);
            let mut n = 2;
            let mut name = base.clone();
            while columns.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                name = format!("{base}_{n}");
                n += 1;
            }
            columns.push(name);
        }
        if columns.is_empty() {
            return Err("The data has no columns".into());
        }
        let mut records = Vec::new();
        for row in it {
            if row.len() == 1 && row[0].trim().is_empty() {
                // A blank line.
                continue;
            }
            if records.len() >= MAX_RECORDS {
                return Err(format!("Too many records (more than {MAX_RECORDS})"));
            }
            let mut rec: Vec<String> = row.iter().map(|v| clean_value(v)).collect();
            rec.resize(columns.len(), String::new());
            records.push(rec);
        }
        Ok(DataSource {
            name: name.chars().filter(|c| !c.is_control()).take(120).collect(),
            columns,
            records,
        })
    }

    /// The index of a column by name (exact, else ignoring case).
    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == name).or_else(|| {
            self.columns
                .iter()
                .position(|c| c.eq_ignore_ascii_case(name))
        })
    }

    /// The value of `column` in record `n` (counting from 0).
    pub fn value(&self, n: usize, column: &str) -> Option<&str> {
        let c = self.column(column)?;
        self.records.get(n)?.get(c).map(String::as_str)
    }
}

/// Whether `inner` (the text between braces) is a field the document already knows.
fn is_known_field(inner: &str) -> bool {
    BUILT_IN_FIELDS.contains(&inner)
        || ["page:", "fn:", "var:"]
            .iter()
            .any(|p| inner.starts_with(p))
}

/// The `{Name}` placeholders of a text that are not built-in fields: byte range and the name
/// between the braces. Names may hold spaces; nested or unclosed braces are not placeholders.
pub fn placeholders(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('{') {
        let start = at + open;
        let Some(close) = text[start + 1..].find(['}', '{', '\n']) else {
            break;
        };
        let end = start + 1 + close;
        if text.as_bytes()[end] != b'}' {
            at = end;
            continue;
        }
        let inner = &text[start + 1..end];
        let name = inner.trim();
        if !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && !is_known_field(name) {
            out.push((start..end + 1, name.to_string()));
        }
        at = end + 1;
    }
    out
}

/// The text with each placeholder that names a column replaced by the record's value; the
/// names that match no column are returned too (they stay in the text as typed).
pub fn substitute(text: &str, source: &DataSource, record: usize) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut missing = Vec::new();
    let mut last = 0;
    for (range, name) in placeholders(text) {
        out.push_str(&text[last..range.start]);
        match source.value(record, &name) {
            Some(v) => out.push_str(v),
            None => {
                if !missing.contains(&name) {
                    missing.push(name.clone());
                }
                out.push_str(&text[range.clone()]);
            }
        }
        last = range.end;
    }
    out.push_str(&text[last..]);
    (out, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|r| r.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    #[test]
    fn a_table_cleans_its_header_and_pads_short_rows() {
        let d = DataSource::from_rows(
            "t",
            rows(&[
                &["Name", "name", "", "Page", "A{b}"],
                &["Ann", "x"],
                &[""],
                &["Bo", "y", "z", "1", "2", "extra"],
            ]),
        )
        .expect("table");
        assert_eq!(d.columns, ["Name", "name_2", "column 3", "Page_", "Ab"]);
        assert_eq!(d.records.len(), 2, "blank line skipped");
        assert_eq!(d.records[0], ["Ann", "x", "", "", ""]);
        assert_eq!(d.records[1].len(), 5, "long row cut");
    }

    #[test]
    fn placeholders_skip_built_in_fields_and_broken_braces() {
        let t = "Dear {First name}, {page} of {pages}: {title} {var:x} {oops {Real} {} {unclosed";
        let names: Vec<String> = placeholders(t).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["First name", "Real"]);
    }

    #[test]
    fn substitution_fills_known_columns_and_reports_the_rest() {
        let d = DataSource::from_rows("t", rows(&[&["Name", "City"], &["Ann", "Oslo"]])).unwrap();
        let (s, missing) = substitute("{Name} lives in {city}; {Phone}", &d, 0);
        assert_eq!(s, "Ann lives in Oslo; {Phone}");
        assert_eq!(missing, ["Phone"]);
        let (s, _) = substitute("{Name}", &d, 9);
        assert_eq!(s, "{Name}", "no such record: left as typed");
    }

    #[test]
    fn values_lose_control_and_bidi_characters_and_are_capped() {
        assert_eq!(clean_value("a\r\nb\rc\td\u{0}e\u{202e}f"), "a\nb\nc def");
        let long = "x".repeat(MAX_VALUE_BYTES * 2);
        assert_eq!(clean_value(&long).len(), MAX_VALUE_BYTES);
        let mb = "\u{e9}".repeat(MAX_VALUE_BYTES);
        assert!(clean_value(&mb).len() <= MAX_VALUE_BYTES);
    }

    #[test]
    fn hostile_tables_are_refused_not_crashed() {
        assert!(DataSource::from_rows("t", Vec::new()).is_err());
        let wide: Vec<String> = (0..MAX_COLUMNS + 1).map(|i| i.to_string()).collect();
        assert!(DataSource::from_rows("t", vec![wide]).is_err());
        let mut many = vec![vec!["a".to_string()]];
        many.extend((0..MAX_RECORDS + 1).map(|i| vec![i.to_string()]));
        assert!(DataSource::from_rows("t", many).is_err());
    }
}
