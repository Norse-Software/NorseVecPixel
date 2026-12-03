//! Reading records back. Unknown keys are ignored, unknown levels are read as `WARN`, categories are
//! kept as written, and lines that are not valid records are skipped.

use super::{Category, Level, Record, time};
use crate::json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// Reads one line. `None` when it is not a valid record: not a JSON object, a required field
/// (`ts`, `cat`, `lvl`, `msg`, or their long names) missing, or a timestamp that cannot be read.
pub fn parse_line(line: &str) -> Option<Record> {
    let v = Value::parse(line.trim())?;
    let pick = |a: &str, b: &str| v.get(a).or_else(|| v.get(b));
    let ts_ms = time::parse(pick("ts", "timestamp")?.as_str()?)?;
    let cat = Category::from_text(pick("cat", "category")?.as_str()?);
    let lvl = Level::parse_or_warn(pick("lvl", "level")?.as_str()?);
    let msg = pick("msg", "message")?.as_str()?.to_string();
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Record {
        ts_ms,
        app: text("app"),
        v: v.get("v").and_then(Value::as_u64),
        pid: v
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok()),
        feat: text("feat"),
        txid: text("txid"),
        cat,
        lvl,
        ev: text("ev").unwrap_or_default(),
        scope: text("scope"),
        msg,
        d: pick("d", "data").cloned(),
    })
}

/// Reads every valid record of a log file, oldest first, skipping lines that are not records.
pub fn read_records(path: impl AsRef<Path>) -> std::io::Result<Vec<Record>> {
    let file = std::fs::File::open(path)?;
    let mut out = Vec::new();
    for line in BufReader::new(file).split(b'\n') {
        let line = line?;
        if let Ok(s) = std::str::from_utf8(&line)
            && let Some(r) = parse_line(s)
        {
            out.push(r);
        }
    }
    Ok(out)
}
