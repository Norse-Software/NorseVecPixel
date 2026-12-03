//! The crash journal: while a guarded call runs, a slot in the journal says so. A process that dies
//! there in a way no `catch_unwind` can see (stack overflow, abort, segfault in C code, out-of-memory
//! kill) leaves the slot marked, so the next start knows WHAT it was doing, for example "importing
//! this SVG file".
//!
//! Derived from the original library (`journal.rs`) and adapted:
//! * a slot belongs to one CALL, not to a feature: ids are any text (`import.svg:4f2a...`), a slot is
//!   reused once its call has ended, so two calls with the same id never clear each other's mark;
//! * a slot can carry a NOTE (for example the file path), kept next to the journal in
//!   `<pid>.<slot>.note` (at most [`MAX_NOTE_BYTES`]); notes are local state and NOT redacted, because
//!   the program needs the real path to offer the file again;
//! * the older one-file-per-marker format and `forgive` were left out.
//!
//! One file per process, `<state>/journal/<pid>.journal`, made of fixed 128-byte slots, written in
//! place with `write_at` (one system call):
//!
//! ```text
//! + import.svg:4f2a...<spaces up to byte 112> 01793534400000\n     (inside the call)
//! - import.svg:4f2a...<spaces up to byte 112> 01793534400000\n     (left it)
//! ```
//!
//! Byte 0 is `+` or `-`, bytes 2..112 the id (longer ids are cut at 110 bytes), bytes 113..127 the
//! time in Unix milliseconds. The file is removed when the journal is dropped with no slot marked, and
//! at the next start in any case.

use crate::lock;
use crate::recorder::file;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const SLOT: usize = 128;
const ID_LEN: usize = 110;

/// The longest note kept with a slot; a longer one is cut.
pub const MAX_NOTE_BYTES: usize = 4096;

#[derive(Default)]
struct Open {
    pid: u32,
    file: Option<File>,
    active: Vec<bool>,
}

pub(crate) struct Journal {
    dir: PathBuf,
    uid: Option<u32>,
    open: Mutex<Open>,
}

/// A call that was still marked when its process ended: the process died inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    /// The id the call was marked with.
    pub id: String,
    /// When the call started (Unix milliseconds), when readable.
    pub at_ms: Option<i64>,
    /// The note the call carried, for example the path of the file being read.
    pub note: Option<String>,
}

/// The id as stored in a slot (cut at a character boundary).
pub(crate) fn slot_id(id: &str) -> &str {
    if id.len() <= ID_LEN {
        return id;
    }
    let mut cut = ID_LEN;
    while !id.is_char_boundary(cut) {
        cut -= 1;
    }
    &id[..cut]
}

/// Fills `buf` with a slot (no allocation).
fn encode(buf: &mut [u8; SLOT], active: bool, id: &str, ms: i64) {
    buf.fill(b' ');
    buf[0] = if active { b'+' } else { b'-' };
    let id = slot_id(id).as_bytes();
    buf[2..2 + id.len()].copy_from_slice(id);
    let mut v = u64::try_from(ms).unwrap_or(0);
    for b in buf[113..127].iter_mut().rev() {
        *b = b'0' + (v % 10) as u8;
        v /= 10;
    }
    buf[127] = b'\n';
}

/// The slots marked active in a journal file's content, with their slot numbers.
pub(crate) fn parse_active(data: &[u8]) -> Vec<(usize, Crash)> {
    let mut out = Vec::new();
    for (i, slot) in data.as_chunks::<SLOT>().0.iter().enumerate() {
        if slot[0] != b'+' {
            continue;
        }
        let id = String::from_utf8_lossy(&slot[2..2 + ID_LEN])
            .trim_end()
            .to_string();
        let at_ms = std::str::from_utf8(&slot[113..127])
            .ok()
            .and_then(|t| t.parse().ok());
        if !id.is_empty() {
            out.push((
                i,
                Crash {
                    id,
                    at_ms,
                    note: None,
                },
            ));
        }
    }
    out
}

fn cut_note(note: &str) -> &str {
    if note.len() <= MAX_NOTE_BYTES {
        return note;
    }
    let mut cut = MAX_NOTE_BYTES;
    while !note.is_char_boundary(cut) {
        cut -= 1;
    }
    &note[..cut]
}

/// False only when `/proc/<pid>` is known not to exist. Without a readable `/proc` a process counts
/// as gone, so a crash marker is never ignored for that reason.
pub(crate) fn pid_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

impl Journal {
    pub(crate) fn new(dir: PathBuf, uid: Option<u32>) -> Self {
        Journal {
            dir,
            uid,
            open: Mutex::new(Open::default()),
        }
    }

    fn path(&self, pid: u32) -> PathBuf {
        self.dir.join(format!("{pid}.journal"))
    }

    fn note_path(&self, pid: u32, slot: usize) -> PathBuf {
        self.dir.join(format!("{pid}.{slot}.note"))
    }

    /// Marks a call as running and returns its slot (give it back to [`Journal::unmark`]).
    pub(crate) fn mark(&self, id: &str, note: Option<&str>, now_ms: i64) -> io::Result<usize> {
        let mut o = lock(&self.open);
        let pid = std::process::id();
        if o.pid != pid {
            // First mark, or a forked child: the child gets its own file.
            *o = Open {
                pid,
                ..Open::default()
            };
        }
        if o.file.is_none() {
            file::ensure_dir(&self.dir, self.uid)?;
            let path = self.path(pid);
            let _ = std::fs::remove_file(&path);
            o.file = Some(file::create_new(&path)?);
        }
        let idx = match o.active.iter().position(|a| !*a) {
            Some(i) => i,
            None => {
                o.active.push(false);
                o.active.len() - 1
            }
        };
        // The note first: a crash between the two writes leaves a note without a mark (ignored),
        // never a mark that has lost its note.
        let note_path = self.note_path(pid, idx);
        let _ = std::fs::remove_file(&note_path);
        if let Some(note) = note {
            let mut f = file::create_new(&note_path)?;
            std::io::Write::write_all(&mut f, cut_note(note).as_bytes())?;
        }
        let mut buf = [0u8; SLOT];
        encode(&mut buf, true, id, now_ms);
        if let Some(f) = &o.file {
            f.write_all_at(&buf, (idx * SLOT) as u64)?;
        }
        o.active[idx] = true;
        Ok(idx)
    }

    /// Clears the mark of a slot that [`Journal::mark`] returned.
    pub(crate) fn unmark(&self, idx: usize) {
        let mut o = lock(&self.open);
        if o.pid != std::process::id() || idx >= o.active.len() {
            return;
        }
        if let Some(f) = &o.file {
            let _ = f.write_all_at(b"-", (idx * SLOT) as u64);
        }
        o.active[idx] = false;
        let _ = std::fs::remove_file(self.note_path(o.pid, idx));
    }

    /// Finds marks left by processes that are gone, removes their files, and returns them.
    pub(crate) fn take_crashed(&self) -> Vec<Crash> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let own = std::process::id();
        let mut out: Vec<Crash> = Vec::new();
        let mut notes: Vec<PathBuf> = Vec::new();
        for e in entries.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.ends_with(".note") {
                notes.push(e.path());
                continue;
            }
            let Some(pid) = name
                .strip_suffix(".journal")
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            if pid == own || pid_alive(pid) {
                continue; // another running instance is inside a guarded call right now
            }
            let path = e.path();
            let Some(data) = read_file(&path, self.uid) else {
                continue;
            };
            for (slot, mut c) in parse_active(&data) {
                c.note = read_file(&self.note_path(pid, slot), self.uid)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .filter(|n| !n.is_empty());
                if !out.iter().any(|x| x.id == c.id) {
                    out.push(c);
                }
            }
            let _ = std::fs::remove_file(&path);
        }
        // Notes of processes that are gone (their journal was read above, or never written).
        for n in notes {
            let pid = n
                .file_name()
                .and_then(|f| f.to_str())
                .and_then(|f| f.split('.').next())
                .and_then(|p| p.parse::<u32>().ok());
            if pid.is_some_and(|p| p != own && !pid_alive(p)) {
                let _ = std::fs::remove_file(&n);
            }
        }
        out
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let o = lock(&self.open);
        if o.file.is_some() && o.pid == std::process::id() && !o.active.iter().any(|a| *a) {
            let _ = std::fs::remove_file(self.path(o.pid));
        }
    }
}

fn read_file(path: &Path, uid: Option<u32>) -> Option<Vec<u8>> {
    let mut f = file::open_read(path, uid).ok()?;
    let mut data = Vec::new();
    f.read_to_end(&mut data).ok()?;
    Some(data)
}

/// Writes a journal file of a (made-up, dead) process with one marked call and its note. For tests.
pub fn write_marker(dir: &Path, pid: u32, id: &str, note: Option<&str>, ms: i64) {
    let _ = std::fs::create_dir_all(dir);
    let mut buf = [0u8; SLOT];
    encode(&mut buf, true, id, ms);
    let _ = std::fs::write(dir.join(format!("{pid}.journal")), buf);
    if let Some(n) = note {
        let _ = std::fs::write(dir.join(format!("{pid}.0.note")), n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_round_trip_and_long_ids_are_cut() {
        let mut buf = [0u8; SLOT];
        encode(&mut buf, true, "capture.direct", 1_793_534_400_123);
        assert_eq!(buf[0], b'+');
        assert_eq!(buf[127], b'\n');
        let c = parse_active(&buf);
        assert_eq!(c[0].1.id, "capture.direct");
        assert_eq!(c[0].1.at_ms, Some(1_793_534_400_123));
        encode(&mut buf, false, "capture.direct", 1);
        assert!(parse_active(&buf).is_empty());
        let long = "\u{e4}".repeat(80); // 160 bytes
        encode(&mut buf, true, &long, 1);
        let c = parse_active(&buf);
        assert_eq!(c[0].1.id, slot_id(&long));
        assert_eq!(c[0].1.id.len(), 110);
    }

    #[test]
    fn slots_are_reused_and_two_calls_with_one_id_keep_their_own_marks() {
        let dir = std::env::temp_dir().join(format!("nvp-guard-slots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let j = Journal::new(dir.clone(), None);
        let a = j.mark("import.svg:1", Some("/a.svg"), 5).unwrap();
        let b = j.mark("import.svg:1", Some("/a.svg"), 6).unwrap();
        assert_ne!(a, b);
        j.unmark(a);
        let data = std::fs::read(dir.join(format!("{}.journal", std::process::id()))).unwrap();
        assert_eq!(
            parse_active(&data).len(),
            1,
            "the second call is still marked"
        );
        let c = j.mark("other", None, 7).unwrap();
        assert_eq!(c, a, "a free slot is used again");
        j.unmark(b);
        j.unmark(c);
        drop(j);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "all cleaned up"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_are_cut_at_a_character_boundary() {
        let n = "\u{e5}".repeat(MAX_NOTE_BYTES);
        let cut = cut_note(&n);
        assert!(cut.len() <= MAX_NOTE_BYTES && cut.len() > MAX_NOTE_BYTES - 2);
    }
}
