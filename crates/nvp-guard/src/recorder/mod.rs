//! The crash log: one JSON object per line (JSONL), bounded, redacted, readable by people.
//!
//! Derived from the original library's flight recorder and trimmed: the background writer thread, the
//! queue, the log profiles and the shared-contract category mapping are gone. Every record is written
//! synchronously with one `write` (records are rare here: panics and crashes found at start), then
//! the file is shortened by [`rotate`] when it grew past its cap.
//!
//! A record looks like this (format `v1`):
//!
//! ```json
//! {"ts":"2026-11-01T12:03:04.512Z","app":"norsevecpixel","v":1,"pid":4242,"feat":"import.svg","cat":"PANIC","lvl":"ERROR","ev":"panic","msg":"\"import.svg\" hit an internal error (a panic).","d":{"message":"..."}}
//! ```

pub(crate) mod file;
mod read;
mod redact;
pub(crate) mod rotate;
pub(crate) mod time;

pub use read::{parse_line, read_records};
pub use redact::{Redactor, sensitive};

use crate::json::{Value, write_str};
use std::borrow::Cow;
use std::fmt;

/// The current record format version (`v`).
pub const FORMAT_VERSION: u64 = 1;

/// A record line is written with one `write` and stays under this size; a bigger record loses its
/// data first, then its message is shortened.
pub const MAX_RECORD_BYTES: usize = 4000;

/// How serious a record is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    /// Something worth knowing; nothing is wrong.
    Info,
    /// Something is not as it should be.
    Warn,
    /// Part of the program was switched off or stopped.
    Veto,
    /// Something failed.
    Error,
}

impl Level {
    /// The level as written in a record.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Veto => "VETO",
            Level::Error => "ERROR",
        }
    }

    /// Reads a level, trimmed and case-insensitive, with the usual aliases (`WARNING`, `BLOCKED`, ...).
    pub fn parse(s: &str) -> Option<Level> {
        let t = s.trim().to_ascii_uppercase();
        Some(match t.as_str() {
            "INFO" => Level::Info,
            "WARN" | "WARNING" | "HOLD" | "HELD" | "RESCUE" | "HEALED" => Level::Warn,
            "VETO" | "BLOCKED" => Level::Veto,
            "ERROR" | "ERR" | "FAIL" | "FAILED" => Level::Error,
            _ => return None,
        })
    }

    /// Reads a level; an unknown level is read as `WARN` (shown, never hidden).
    pub fn parse_or_warn(s: &str) -> Level {
        Self::parse(s).unwrap_or(Level::Warn)
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a record is about. Categories are open: `Category::new("IMPORT")`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Category(Cow<'static, str>);

impl Category {
    /// A feature (a guarded part of the program) changed state.
    pub const FEATURE: Category = Category::new("FEATURE");
    /// A panic.
    pub const PANIC: Category = Category::new("PANIC");
    /// A crash found in the journal at start.
    pub const CRASH: Category = Category::new("CRASH");
    /// The guard itself and everything else.
    pub const SYSTEM: Category = Category::new("SYSTEM");
    /// Notes from the program.
    pub const APP: Category = Category::new("APP");

    /// A category with this name (use upper case).
    pub const fn new(name: &'static str) -> Self {
        Category(Cow::Borrowed(name))
    }

    /// The name as written in a record.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn from_text(s: &str) -> Self {
        Category(Cow::Owned(s.trim().to_ascii_uppercase()))
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One record.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// Time in milliseconds since the Unix epoch (UTC).
    pub ts_ms: i64,
    /// The program that wrote it.
    pub app: Option<String>,
    /// Format version.
    pub v: Option<u64>,
    /// Process id of the writer.
    pub pid: Option<u32>,
    /// The feature it is about.
    pub feat: Option<String>,
    /// A transaction id, when the writer groups records.
    pub txid: Option<String>,
    /// Category, as written (upper case).
    pub cat: Category,
    /// Level.
    pub lvl: Level,
    /// A stable event id, for example `panic`.
    pub ev: String,
    /// The scope it applies to.
    pub scope: Option<String>,
    /// One sentence for a person.
    pub msg: String,
    /// Extra data.
    pub d: Option<Value>,
}

impl Record {
    /// A record with the required fields; time 0 and no optional fields.
    pub fn new(cat: Category, lvl: Level, ev: impl Into<String>, msg: impl Into<String>) -> Self {
        Record {
            ts_ms: 0,
            app: None,
            v: None,
            pid: None,
            feat: None,
            txid: None,
            cat,
            lvl,
            ev: ev.into(),
            scope: None,
            msg: msg.into(),
            d: None,
        }
    }

    /// The feature the record is about (`feat`).
    #[must_use]
    pub fn with_feature(mut self, id: impl Into<String>) -> Self {
        self.feat = Some(id.into());
        self
    }

    /// The scope the record applies to (`scope`).
    #[must_use]
    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Extra data (`d`), normally an object. Strings in it are redacted like the message. When the
    /// line would grow past [`MAX_RECORD_BYTES`] the data is replaced by `{"truncated":true}`.
    #[must_use]
    pub fn with_data(mut self, d: Value) -> Self {
        self.d = Some(d);
        self
    }

    /// The time as RFC 3339 UTC with milliseconds.
    pub fn timestamp(&self) -> String {
        time::format_ms(self.ts_ms)
    }

    /// The JSONL line with its newline, at most [`MAX_RECORD_BYTES`] long.
    pub fn to_line(&self) -> String {
        let line = self.encode();
        if line.len() <= MAX_RECORD_BYTES {
            return line;
        }
        let mut r = self.clone();
        r.d = Some(Value::object().with("truncated", true));
        for s in [&mut r.scope, &mut r.feat, &mut r.txid, &mut r.app]
            .into_iter()
            .flatten()
        {
            truncate(s, 200);
        }
        if r.ev.len() > 200 {
            r.ev = "oversized".into();
        }
        truncate(&mut r.msg, 1000);
        let line = r.encode();
        if line.len() <= MAX_RECORD_BYTES {
            return line;
        }
        // Only escapes can still make it too long (for example a message of control characters).
        truncate(&mut r.msg, 200);
        r.encode()
    }

    fn encode(&self) -> String {
        let mut o = String::with_capacity(256);
        o.push_str("{\"ts\":");
        write_str(&mut o, &self.timestamp());
        let opt = |o: &mut String, k: &str, v: &Option<String>| {
            if let Some(v) = v {
                o.push_str(",\"");
                o.push_str(k);
                o.push_str("\":");
                write_str(o, v);
            }
        };
        opt(&mut o, "app", &self.app);
        if let Some(v) = self.v {
            o.push_str(&format!(",\"v\":{v}"));
        }
        if let Some(p) = self.pid {
            o.push_str(&format!(",\"pid\":{p}"));
        }
        opt(&mut o, "feat", &self.feat);
        opt(&mut o, "txid", &self.txid);
        o.push_str(",\"cat\":");
        write_str(&mut o, self.cat.as_str());
        o.push_str(",\"lvl\":");
        write_str(&mut o, self.lvl.as_str());
        if !self.ev.is_empty() {
            o.push_str(",\"ev\":");
            write_str(&mut o, &self.ev);
        }
        opt(&mut o, "scope", &self.scope);
        o.push_str(",\"msg\":");
        write_str(&mut o, &self.msg);
        if let Some(d) = &self.d {
            o.push_str(",\"d\":");
            d.write_to(&mut o);
        }
        o.push_str("}\n");
        o
    }

    /// Applies the redactor to the message, the feature, the scope and every string inside `d`.
    pub(crate) fn redact(&mut self, r: &Redactor) {
        self.msg = r.redact(&self.msg);
        if let Some(s) = &mut self.scope {
            *s = r.redact(s);
        }
        if let Some(s) = &mut self.feat {
            *s = r.redact(s);
        }
        if let Some(d) = &mut self.d {
            d.map_strings(&|s| r.redact(s));
        }
    }
}

fn truncate(s: &mut String, max: usize) {
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
}
