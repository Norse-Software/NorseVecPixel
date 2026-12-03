//! `nvp-guard`: a trimmed copy of **Norse RustGuard** (MIT OR Apache-2.0, Copyright (c) 2026
//! Norse Software; taken here under MIT, see `LICENSE-MIT` and `README.md`).
//!
//! What it keeps from Norse RustGuard:
//! * **isolation** of a guarded call: [`Guard::run`] / [`isolate`] run a closure on a worker thread
//!   with a large stack ([`DEFAULT_STACK`], 64 MB) under `catch_unwind`, so a panic becomes a normal
//!   [`Failed`] and a deep recursion that would overflow a normal thread's stack has room;
//! * **features** with a policy ([`Feature`], [`Policy`]): `PerCall` (a panic fails only that call;
//!   what file readers want: one bad SVG must not stop SVG import for the next file) or
//!   `OffAfterPanic` (the original rule: the feature stays off for the rest of the run);
//! * the **crash journal** ([`journal`]): a call carrying a key is marked while it runs; when the
//!   process dies there (stack overflow, abort, out-of-memory kill) the next start finds the mark
//!   with its note ([`Guard::crashed`]);
//! * the **panic hook** ([`panic::install_hook`]) writing a bounded, redacted crash log;
//! * **redaction** ([`Redactor`]: home path, user name, host name) and a bounded **bug report**
//!   ([`Guard::bug_report`]).
//!
//! Removed: budgets, sampler thread, quality ladders, watched threads, environment facts, the
//! environment switch, breakers, profiles, the background log writer and the test kit (README.md).

#![forbid(unsafe_code)]

pub mod child;
pub mod journal;
pub mod json;
pub mod panic;
pub mod problems;
pub mod recorder;

pub use journal::Crash;
pub use problems::{Problem, ProblemList};
pub use recorder::{Category, Level, Record, Redactor, read_records};

use std::fmt;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// The version of the guard library this copy was taken from.
pub const GUARD_VERSION: &str = "0.0.1";

/// The stack a guarded call gets unless it asks for another: room for deep recursion in parsers.
pub const DEFAULT_STACK: usize = 64 * 1024 * 1024;

/// The crash log is shortened to half this size when a write takes it past it.
pub const DEFAULT_LOG_BYTES: u64 = 256 * 1024;

/// The file name of the crash log inside the state folder.
pub const LOG_FILE: &str = "crash.log";

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Makes a name safe as a single path component: letters, digits, `.`, `_` and `-` are kept.
fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    match s.as_str() {
        "" | "." | ".." => "app".to_string(),
        _ => s,
    }
}

/// `$XDG_STATE_HOME/<app>` (when absolute), else `~/.local/state/<app>`.
pub fn default_state_dir(app: &str) -> Option<PathBuf> {
    let app = sanitize(app);
    if let Some(x) = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from)
        && x.is_absolute()
    {
        return Some(x.join(app));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    home.is_absolute()
        .then(|| home.join(".local").join("state").join(app))
}

/// True when `dir` or a folder above it is shared by a sync tool (it holds `.stfolder` or `.stignore`).
/// The guard never writes there: a crash log must not travel to other machines.
pub fn is_synced_folder(dir: &Path) -> bool {
    dir.ancestors()
        .any(|a| a.join(".stfolder").exists() || a.join(".stignore").exists())
}

fn hostname() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
}

/// The redaction context of this machine: home folder, user name, host name.
pub fn machine_redactor() -> Redactor {
    let home = std::env::var("HOME").ok().filter(|h| h.len() > 1);
    let user = std::env::var("USER")
        .ok()
        .or_else(|| std::env::var("LOGNAME").ok());
    Redactor::new(home, user, hostname())
}

fn euid() -> Option<u32> {
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// A short, stable key for a file: its path, size and change time hashed (FNV-1a 64). The same file,
/// unchanged, gets the same key; an edited file gets a new one.
pub fn file_key(path: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(path.as_os_str().as_encoded_bytes());
    if let Ok(m) = std::fs::metadata(path) {
        eat(&m.len().to_le_bytes());
        eat(&m.mtime().to_le_bytes());
        eat(&m.mtime_nsec().to_le_bytes());
    }
    format!("{h:016x}")
}

/// Why a guarded call gave no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    /// The call panicked; the panic was caught.
    Panicked {
        /// The guarded feature.
        feature: String,
        /// The panic message (shortened, not redacted).
        message: String,
    },
    /// The feature is switched off (policy [`Policy::OffAfterPanic`]).
    Off {
        /// The guarded feature.
        feature: String,
        /// One sentence.
        reason: String,
    },
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failed::Panicked { message, .. } => {
                write!(f, "the reader stopped on an internal error ({message})")
            }
            Failed::Off { reason, .. } => f.write_str(reason),
        }
    }
}

impl std::error::Error for Failed {}

/// One guarded call: the feature it belongs to, and optionally a journal key and note.
#[derive(Clone, Debug)]
pub struct Call {
    feature: String,
    key: Option<String>,
    note: Option<String>,
    stack: usize,
}

impl Call {
    /// A call of `feature` (for example `import.svg`), with the default stack and no journal mark.
    pub fn new(feature: impl Into<String>) -> Self {
        Call {
            feature: feature.into(),
            key: None,
            note: None,
            stack: DEFAULT_STACK,
        }
    }

    /// Marks the call in the crash journal under `key` while it runs.
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// A note kept with the journal mark (for example the file path), returned in [`Crash::note`].
    #[must_use]
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// The stack size of the worker thread (at least 64 KB).
    #[must_use]
    pub fn stack(mut self, bytes: usize) -> Self {
        self.stack = bytes.max(64 * 1024);
        self
    }

    /// A call for reading the file `path`: key `<feature>:<file_key>`, note = the path.
    pub fn file(feature: impl Into<String>, path: &Path) -> Self {
        let feature = feature.into();
        let key = format!("{feature}:{}", file_key(path));
        Call::new(feature)
            .key(key)
            .note(path.to_string_lossy().into_owned())
    }

    /// The feature name.
    pub fn feature_name(&self) -> &str {
        &self.feature
    }

    /// The journal key, when the call has one.
    pub fn key_text(&self) -> Option<&str> {
        self.key.as_deref()
    }
}

/// Runs `f` as a guarded call through the process-wide guard when there is one ([`set_global`]), else
/// with the same isolation but no journal and no log.
pub fn isolate<T: Send>(call: &Call, f: impl FnOnce() -> T + Send) -> Result<T, Failed> {
    run_call(global(), call, f)
}

fn run_call<T: Send>(
    guard: Option<&Guard>,
    call: &Call,
    f: impl FnOnce() -> T + Send,
) -> Result<T, Failed> {
    let journal = guard.and_then(|g| g.journal.as_ref());
    let slot = match (journal, &call.key) {
        (Some(j), Some(k)) => j.mark(k, call.note.as_deref(), now_ms()).ok(),
        _ => None,
    };
    let feature = call.feature.as_str();
    let job = Mutex::new(Some(f));
    let body = || {
        let _enter = panic::Enter::new(feature);
        let f = lock(&job).take();
        catch_unwind(AssertUnwindSafe(move || f.map(|f| f())))
    };
    let out = std::thread::scope(|s| {
        let spawned = std::thread::Builder::new()
            .name(format!("guard {feature}"))
            .stack_size(call.stack)
            .spawn_scoped(s, body);
        match spawned {
            Ok(h) => h.join().unwrap_or_else(Err),
            // No thread could be made (out of threads or memory): run here, still caught.
            Err(_) => body(),
        }
    });
    if let (Some(j), Some(slot)) = (journal, slot) {
        j.unmark(slot);
    }
    match out {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(Failed::Panicked {
            feature: call.feature.clone(),
            message: "the call was already used".into(),
        }),
        Err(p) => Err(Failed::Panicked {
            feature: call.feature.clone(),
            message: panic::payload_text(p.as_ref()),
        }),
    }
}

/// What a panic inside a [`Feature`] does to the feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Only that call fails; the next call runs normally (file readers).
    PerCall,
    /// The feature is switched off for the rest of the run, and starts off once after it crashed the
    /// process (the original rule).
    OffAfterPanic,
}

/// A named part of the program whose calls are guarded.
#[derive(Debug)]
pub struct Feature {
    id: String,
    policy: Policy,
    off: Mutex<Option<String>>,
}

impl Feature {
    /// The feature's name.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Why it is switched off, when it is.
    pub fn off_reason(&self) -> Option<String> {
        lock(&self.off).clone()
    }

    /// Runs `f` as a guarded call of this feature (the call's own feature name is replaced).
    pub fn run<T: Send>(
        &self,
        guard: Option<&Guard>,
        call: Call,
        f: impl FnOnce() -> T + Send,
    ) -> Result<T, Failed> {
        if let Some(reason) = self.off_reason() {
            return Err(Failed::Off {
                feature: self.id.clone(),
                reason,
            });
        }
        let call = Call {
            feature: self.id.clone(),
            ..call
        };
        let out = run_call(guard, &call, f);
        if matches!(out, Err(Failed::Panicked { .. })) && self.policy == Policy::OffAfterPanic {
            let reason = format!(
                "\"{}\" hit an internal error, so it is switched off for this run.",
                self.id
            );
            if let Some(g) = guard {
                g.write(
                    Record::new(
                        Category::FEATURE,
                        Level::Veto,
                        "feature.off",
                        reason.clone(),
                    )
                    .with_feature(self.id.clone()),
                );
            }
            *lock(&self.off) = Some(reason);
        }
        out
    }
}

/// Sets up a [`Guard`].
#[derive(Clone, Debug)]
pub struct GuardBuilder {
    app: String,
    version: Option<String>,
    dir: Option<PathBuf>,
    default_dir: bool,
    max_log: u64,
    redactor: Option<Redactor>,
}

impl GuardBuilder {
    /// A guard for the program `app` (the state folder is named after it).
    pub fn new(app: impl Into<String>) -> Self {
        GuardBuilder {
            app: app.into(),
            version: None,
            dir: None,
            default_dir: true,
            max_log: DEFAULT_LOG_BYTES,
            redactor: None,
        }
    }

    /// The program's version, written into every record and the bug report.
    #[must_use]
    pub fn version(mut self, v: impl Into<String>) -> Self {
        self.version = Some(v.into());
        self
    }

    /// Keep the crash log and the journal in `dir` instead of the default state folder.
    #[must_use]
    pub fn state_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    /// No state folder at all: no log, no journal (isolation still works).
    #[must_use]
    pub fn no_state(mut self) -> Self {
        self.dir = None;
        self.default_dir = false;
        self
    }

    /// The crash log's size cap (at least 16 KB).
    #[must_use]
    pub fn max_log_bytes(mut self, bytes: u64) -> Self {
        self.max_log = bytes.max(16 * 1024);
        self
    }

    /// Redact with this redactor instead of the machine's own (tests).
    #[must_use]
    pub fn redactor(mut self, r: Redactor) -> Self {
        self.redactor = Some(r);
        self
    }

    /// Starts the guard: reads (and removes) the journal marks left by processes that are gone and
    /// writes one log record for each. Nothing else happens until a call or a panic.
    pub fn start(self) -> Guard {
        let dir = self
            .dir
            .or_else(|| {
                if self.default_dir {
                    default_state_dir(&self.app)
                } else {
                    None
                }
            })
            .filter(|d| !is_synced_folder(d));
        let uid = euid();
        let journal = dir
            .as_ref()
            .map(|d| journal::Journal::new(d.join("journal"), uid));
        let crashed = journal
            .as_ref()
            .map(|j| j.take_crashed())
            .unwrap_or_default();
        let g = Guard {
            app: self.app,
            version: self.version,
            log: dir.as_ref().map(|d| d.join(LOG_FILE)),
            dir,
            uid,
            max_log: self.max_log,
            journal,
            redactor: self.redactor.unwrap_or_else(machine_redactor),
            crashed: Mutex::new(crashed.clone()),
            write_lock: Mutex::new(()),
        };
        for c in &crashed {
            // The note (a file path, a document name) stays in the local journal for the program's own use; the log, which goes
            // into bug reports, only gets the call id (feature + file hash) and at most the file's extension.
            let mut d = json::Value::object().with("id", c.id.clone());
            if let Some(ext) = c.note.as_deref().and_then(note_extension) {
                d.insert("ext", ext);
            }
            g.write(
                Record::new(
                    Category::CRASH,
                    Level::Error,
                    "crash.found",
                    "The program stopped last time inside a guarded call.",
                )
                .with_data(d),
            );
        }
        g
    }
}

/// The extension of the file a journal note names (`svg` for `/a/b/logo.svg`), when it is short plain letters and digits; never
/// the folder or the name.
fn note_extension(note: &str) -> Option<String> {
    let name = note.rsplit(['/', '\\']).next()?;
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty()
        && (1..=8).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then(|| ext.to_ascii_lowercase())
}

/// A crash-log line as it may go into a bug report: a `note` (a file path written by older versions) is taken out of its data.
/// Lines that are not records are kept as they are (they are redacted afterwards like everything else).
fn report_line(line: &str) -> String {
    match recorder::parse_line(line) {
        Some(mut rec) => {
            let had_note = match &mut rec.d {
                Some(json::Value::Object(items)) => {
                    let before = items.len();
                    items.retain(|(k, _)| k != "note");
                    items.len() != before
                }
                _ => false,
            };
            if had_note {
                rec.to_line()
            } else {
                format!("{line}\n")
            }
        }
        None => format!("{line}\n"),
    }
}

/// The guard: crash journal, crash log and the redaction rules of one program.
#[derive(Debug)]
pub struct Guard {
    app: String,
    version: Option<String>,
    dir: Option<PathBuf>,
    log: Option<PathBuf>,
    uid: Option<u32>,
    max_log: u64,
    journal: Option<journal::Journal>,
    redactor: Redactor,
    crashed: Mutex<Vec<Crash>>,
    write_lock: Mutex<()>,
}

impl fmt::Debug for journal::Journal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Journal")
    }
}

impl Guard {
    /// The folder of the crash log and the journal, when there is one.
    pub fn state_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The crash log file, when there is one.
    pub fn log_path(&self) -> Option<&Path> {
        self.log.as_deref()
    }

    /// The redaction rules.
    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// Runs `f` as a guarded call (see the crate text).
    pub fn run<T: Send>(&self, call: &Call, f: impl FnOnce() -> T + Send) -> Result<T, Failed> {
        run_call(Some(self), call, f)
    }

    /// A feature of this program. With [`Policy::OffAfterPanic`] a feature whose id is among the
    /// calls that crashed the last run starts switched off.
    pub fn feature(&self, id: impl Into<String>, policy: Policy) -> Feature {
        let id = id.into();
        let off = (policy == Policy::OffAfterPanic
            && lock(&self.crashed).iter().any(|c| c.id == id))
        .then(|| {
            format!("\"{id}\" stopped the program last time, so it is switched off for this run.")
        });
        Feature {
            id,
            policy,
            off: Mutex::new(off),
        }
    }

    /// The calls that were running when the last run(s) ended without warning (not removed).
    pub fn crashed(&self) -> Vec<Crash> {
        lock(&self.crashed).clone()
    }

    /// Removes and returns the crashed calls whose id starts with `prefix`.
    pub fn take_crashed(&self, prefix: &str) -> Vec<Crash> {
        let mut all = lock(&self.crashed);
        let (taken, kept): (Vec<_>, Vec<_>) = all.drain(..).partition(|c| c.id.starts_with(prefix));
        *all = kept;
        taken
    }

    /// True when a call with exactly this id crashed the last run.
    pub fn crashed_last_time(&self, id: &str) -> bool {
        lock(&self.crashed).iter().any(|c| c.id == id)
    }

    /// Writes one record to the crash log at once (redacted, at most
    /// [`recorder::MAX_RECORD_BYTES`]), then shortens the log when it grew past its cap. Never
    /// panics; a log that cannot be written is skipped.
    pub fn write(&self, mut rec: Record) {
        let Some(path) = &self.log else { return };
        if rec.ts_ms == 0 {
            rec.ts_ms = now_ms();
        }
        rec.app.get_or_insert_with(|| self.app.clone());
        rec.v.get_or_insert(recorder::FORMAT_VERSION);
        rec.pid.get_or_insert_with(std::process::id);
        rec.redact(&self.redactor);
        let line = rec.to_line();
        // A panic inside the writer (it should not happen) must not become a panic in the hook.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _w = lock(&self.write_lock);
            if let Some(dir) = path.parent()
                && recorder::file::ensure_dir(dir, self.uid).is_err()
            {
                return;
            }
            let Ok(mut f) = recorder::file::open_append(path, self.uid) else {
                return;
            };
            if f.write_all(line.as_bytes()).is_err() {
                return;
            }
            let len = f.metadata().map_or(0, |m| m.len());
            drop(f);
            if len > self.max_log {
                let _ = recorder::rotate::rotate(
                    path,
                    self.uid,
                    now_ms(),
                    None,
                    self.max_log,
                    self.max_log / 2,
                );
            }
        }));
    }

    /// A text to attach to a bug report: program, versions, system, and the newest part of the crash
    /// log; redacted, at most `max_bytes` long (at least 1 KB).
    pub fn bug_report(&self, max_bytes: usize) -> String {
        let max_bytes = max_bytes.max(1024);
        let mut head = format!(
            "Program: {} {}\nGuard: nvp-guard {}\n",
            self.app,
            self.version.as_deref().unwrap_or("?"),
            GUARD_VERSION
        );
        if let Ok(k) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
            head.push_str(&format!("Kernel: {}\n", k.trim()));
        }
        head.push_str(&format!(
            "Written: {}\n",
            recorder::time::format_ms(now_ms())
        ));
        let mut log = String::new();
        if let Some(path) = &self.log
            && let Ok(mut f) = std::fs::File::open(path)
        {
            let len = f.metadata().map_or(0, |m| m.len());
            let room = max_bytes.saturating_sub(head.len() + 64) as u64;
            let _ = f.seek(SeekFrom::Start(len.saturating_sub(room)));
            let mut buf = Vec::new();
            let _ = f.take(room).read_to_end(&mut buf);
            let text = String::from_utf8_lossy(&buf);
            // Start at a whole line when the start was cut.
            let text = if len > room {
                text.split_once('\n').map_or("", |(_, rest)| rest)
            } else {
                &text
            };
            log = text.lines().map(report_line).collect();
        }
        let mut out = head;
        if log.is_empty() {
            out.push_str("Crash log: empty\n");
        } else {
            out.push_str("Crash log (newest last):\n");
            out.push_str(&log);
        }
        let mut out = self.redactor.redact(&out);
        if out.len() > max_bytes {
            let mut cut = max_bytes;
            while !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
        }
        out
    }
}

static GLOBAL: OnceLock<Guard> = OnceLock::new();

/// Makes `guard` the process-wide guard (used by [`isolate`] and the panic hook). Only the first call
/// counts; later guards are returned to the caller as `Err`.
pub fn set_global(guard: Guard) -> Result<&'static Guard, Box<Guard>> {
    GLOBAL.set(guard).map_err(Box::new)?;
    match GLOBAL.get() {
        Some(g) => Ok(g),
        None => unreachable!("the guard was just set"),
    }
}

/// The process-wide guard, when one was set.
pub fn global() -> Option<&'static Guard> {
    GLOBAL.get()
}

#[cfg(test)]
mod problems_tests;
#[cfg(test)]
mod tests;
