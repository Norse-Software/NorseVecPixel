//! Data sources for the data merge: CSV, TSV (and other single-character delimiters) and JSON.
//!
//! Written for this program from RFC 4180 (CSV) and RFC 8259 (JSON). Everything is bounded:
//! file size, record count, column count and value size (`nvp_core::datamerge`), and a damaged
//! or hostile file is an error message, never a panic.

use std::path::Path;

use nvp_core::DataSource;
use nvp_core::datamerge::{MAX_COLUMNS, MAX_RECORDS};

/// Largest data file read.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// What the file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Delimited text; the delimiter is found from the header line when `None`.
    Delimited(Option<char>),
    Json,
}

/// Reads a data source from a file; the format follows the extension (`.json`, `.tsv`, else
/// delimited text with the delimiter found from the header).
pub fn read_file(path: &Path) -> Result<DataSource, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read the data file: {e}"))?;
    if !meta.is_file() {
        return Err("The data source is not a file".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "The data file is too large ({} MB; the limit is {} MB)",
            meta.len() / (1024 * 1024),
            MAX_FILE_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read the data file: {e}"))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = match ext.as_str() {
        "json" => Format::Json,
        "tsv" | "tab" => Format::Delimited(Some('\t')),
        _ => Format::Delimited(None),
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data")
        .to_string();
    parse_bytes(&name, &bytes, format)
}

/// The text of the bytes: UTF-8 (a leading byte order mark dropped), else Latin-1.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Parses `bytes` as `format`.
pub fn parse_bytes(name: &str, bytes: &[u8], format: Format) -> Result<DataSource, String> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("The data is too large".into());
    }
    let text = decode(bytes);
    match format {
        Format::Json => crate::datajson::parse_json(name, &text),
        Format::Delimited(d) => {
            let rows = parse_delimited(&text, d)?;
            DataSource::from_rows(name, rows)
        }
    }
}

/// The delimiter the header line most likely uses: the most frequent of `,` `;` tab outside
/// quotes (comma on a tie or when none occurs).
pub fn sniff_delimiter(text: &str) -> char {
    let mut counts = [0usize; 3];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' | '\r' if !quoted => break,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            _ => {}
        }
    }
    let best = counts.iter().enumerate().max_by_key(|(i, n)| (**n, 3 - *i));
    match best {
        Some((_, 0)) | None => ',',
        Some((0, _)) => ',',
        Some((1, _)) => ';',
        Some(_) => '\t',
    }
}

/// RFC 4180 rows: quoted cells may hold the delimiter, line breaks and doubled quotes; lines
/// end with LF, CRLF or CR. An unterminated quote is an error. More than `MAX_RECORDS + 1`
/// rows or `MAX_COLUMNS` cells in a row stop the read with an error.
pub fn parse_delimited(text: &str, delimiter: Option<char>) -> Result<Vec<Vec<String>>, String> {
    let delim = delimiter.unwrap_or_else(|| sniff_delimiter(text));
    if delim == '"' || delim == '\n' || delim == '\r' {
        return Err("That delimiter cannot be used".into());
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut chars = text.chars().peekable();
    let end_row = |rows: &mut Vec<Vec<String>>, row: &mut Vec<String>| -> Result<(), String> {
        rows.push(std::mem::take(row));
        if rows.len() > MAX_RECORDS + 1 {
            return Err(format!("Too many records (more than {MAX_RECORDS})"));
        }
        Ok(())
    };
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() && !was_quoted => {
                quoted = true;
                was_quoted = true;
            }
            c if c == delim => {
                row.push(std::mem::take(&mut cell));
                was_quoted = false;
                if row.len() > MAX_COLUMNS {
                    return Err(format!("Too many columns (more than {MAX_COLUMNS})"));
                }
            }
            '\n' | '\r' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut cell));
                was_quoted = false;
                end_row(&mut rows, &mut row)?;
            }
            c => cell.push(c),
        }
    }
    if quoted {
        return Err("A quoted value is never closed (a missing \")".into());
    }
    if !cell.is_empty() || !row.is_empty() || was_quoted {
        row.push(cell);
        end_row(&mut rows, &mut row)?;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_handles_quotes_embedded_breaks_and_line_ends() {
        let t = "Name,Note\r\n\"Smith, Ann\",\"said \"\"hi\"\"\nthen left\"\nBo,plain\r";
        let d = parse_bytes("t", t.as_bytes(), Format::Delimited(None)).unwrap();
        assert_eq!(d.columns, ["Name", "Note"]);
        assert_eq!(d.records[0], ["Smith, Ann", "said \"hi\"\nthen left"]);
        assert_eq!(d.records[1], ["Bo", "plain"]);
    }

    #[test]
    fn the_delimiter_is_found_from_the_header() {
        assert_eq!(sniff_delimiter("a;b;c\n1,2,3"), ';');
        assert_eq!(sniff_delimiter("a\tb\tc"), '\t');
        assert_eq!(sniff_delimiter("\"a,b,c\";x"), ';');
        assert_eq!(sniff_delimiter("single"), ',');
        let d = parse_bytes("t", b"a;b\n1;2\n", Format::Delimited(None)).unwrap();
        assert_eq!(d.records[0], ["1", "2"]);
        let t = parse_bytes("t", b"a\tb\n1\t2\n", Format::Delimited(Some('\t'))).unwrap();
        assert_eq!(t.columns, ["a", "b"]);
    }

    #[test]
    fn a_byte_order_mark_and_latin_1_text_are_read() {
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(b"Name\nAnn\n");
        assert_eq!(
            parse_bytes("t", &b, Format::Delimited(None))
                .unwrap()
                .columns,
            ["Name"]
        );
        let l1 = parse_bytes("t", b"Name\nJos\xe9\n", Format::Delimited(None)).unwrap();
        assert_eq!(l1.records[0][0], "Jos\u{e9}");
    }

    #[test]
    fn an_unterminated_quote_and_hostile_shapes_are_errors() {
        assert!(parse_bytes("t", b"a,b\n\"oops,1\n", Format::Delimited(None)).is_err());
        assert!(parse_delimited("a", Some('"')).is_err());
        let wide = (0..300)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        assert!(parse_bytes("t", wide.as_bytes(), Format::Delimited(None)).is_err());
        assert!(parse_bytes("t", b"", Format::Delimited(None)).is_err());
        // Only blank lines: one nameless column and no records.
        let blank = parse_bytes("t", b"\n\n\n", Format::Delimited(None)).unwrap();
        assert!(blank.records.is_empty());
    }

    #[test]
    fn too_many_records_stop_the_read() {
        let mut t = String::from("a\n");
        for i in 0..(MAX_RECORDS + 5) {
            t.push_str(&i.to_string());
            t.push('\n');
        }
        let e = parse_bytes("t", t.as_bytes(), Format::Delimited(None)).unwrap_err();
        assert!(e.contains("Too many records"), "{e}");
    }

    #[test]
    fn random_garbage_never_panics() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let alphabet = b"ab,;\t\"\r\n{}[]:0 \xff\xfe";
        for _ in 0..400 {
            let len = (next() % 200) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                .collect();
            for f in [
                Format::Delimited(None),
                Format::Json,
                Format::Delimited(Some('\t')),
            ] {
                let _ = parse_bytes("g", &bytes, f);
            }
        }
    }

    #[test]
    fn json_records_become_columns_in_first_seen_order() {
        let j =
            r#"[{"name":"Ann","age":30,"tags":["a","b"]},{"name":"Bo","extra":true,"age":null}]"#;
        let d = crate::datajson::parse_json("t", j).unwrap();
        assert_eq!(d.columns, ["name", "age", "tags", "extra"]);
        assert_eq!(d.records[0], ["Ann", "30", "[\"a\",\"b\"]", ""]);
        assert_eq!(d.records[1], ["Bo", "", "", "true"]);
        let nested = crate::datajson::parse_json("t", r#"{"people":[{"n":"x"}]}"#).unwrap();
        assert_eq!(nested.records[0], ["x"]);
        let arrays = crate::datajson::parse_json("t", r#"[["a","b"],[1,2]]"#).unwrap();
        assert_eq!(arrays.records[0], ["1", "2"]);
    }

    #[test]
    fn hostile_json_is_an_error() {
        for bad in [
            "",
            "null",
            "42",
            "{}",
            "[1,2]",
            "[{\"a\":1},3]",
            "[[\"a\"],{}]",
            "{\"a\":[1],\"b\":[2]}",
        ] {
            assert!(crate::datajson::parse_json("t", bad).is_err(), "{bad}");
        }
        let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
        assert!(crate::datajson::parse_json("t", &deep).is_err());
    }

    #[test]
    fn a_file_is_read_by_extension_and_a_missing_one_is_an_error() {
        let dir = std::env::temp_dir().join(format!("nvp-ds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.tsv");
        std::fs::write(&p, "x\ty\n1\t2\n").unwrap();
        assert_eq!(read_file(&p).unwrap().records[0], ["1", "2"]);
        let j = dir.join("a.json");
        std::fs::write(&j, "[{\"k\":\"v\"}]").unwrap();
        assert_eq!(read_file(&j).unwrap().columns, ["k"]);
        assert!(read_file(&dir.join("none.csv")).is_err());
        assert!(read_file(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
