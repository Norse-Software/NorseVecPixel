//! A small, bounded, lasting list of files that crashed a guarded call ("known problem files").
//!
//! The crash journal only reports a crash once (the next start takes the marks away). This list keeps
//! the files longer, so the program can warn when one of them is opened again, and can leave a file
//! out of thumbnailing for good. It is a plain text file in the guard's state folder (never in a
//! synced folder: the state folder itself is refused by [`crate::is_synced_folder`]), one entry per
//! line:
//!
//! ```text
//! <call id> TAB <acknowledged 0|1> TAB <path>
//! ```
//!
//! The call id is the journal id, `<feature>:<file key>`; the file key hashes path, size and change
//! time ([`crate::file_key`]), so an entry only matches the file while it is unchanged. At most
//! [`MAX_ENTRIES`] are kept (the oldest go first). A path with a tab or line break is not recorded.

use std::path::{Path, PathBuf};

/// The most entries kept.
pub const MAX_ENTRIES: usize = 50;

/// The file name inside the state folder.
pub const FILE_NAME: &str = "problem-files.txt";

/// One file that crashed a guarded call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The journal id: `<feature>:<file key>`.
    pub id: String,
    /// The person has seen it in the start-up window and chosen Skip (it stays listed so opening
    /// the file still warns, but the window does not show it again).
    pub acknowledged: bool,
    /// The file.
    pub path: PathBuf,
}

impl Problem {
    /// The guarded feature (`import.svg`, `export.png`, `thumb.preview` ...).
    pub fn feature(&self) -> &str {
        self.id.split(':').next().unwrap_or_default()
    }
}

/// The list and the file it lives in.
#[derive(Clone, Debug, Default)]
pub struct ProblemList {
    file: Option<PathBuf>,
    items: Vec<Problem>,
}

impl ProblemList {
    /// Reads the list kept in `state_dir` (an unreadable or damaged file counts as empty; bad lines
    /// are skipped). `None` as the folder gives a list that is never saved.
    pub fn load(state_dir: Option<&Path>) -> Self {
        let file = state_dir.map(|d| d.join(FILE_NAME));
        let mut items = Vec::new();
        if let Some(text) = file.as_deref().and_then(|f| std::fs::read(f).ok()) {
            for line in String::from_utf8_lossy(&text).lines() {
                let mut p = line.splitn(3, '\t');
                let (Some(id), Some(ack), Some(path)) = (p.next(), p.next(), p.next()) else {
                    continue;
                };
                if id.is_empty() || path.is_empty() || !matches!(ack, "0" | "1") {
                    continue;
                }
                items.push(Problem {
                    id: id.to_string(),
                    acknowledged: ack == "1",
                    path: PathBuf::from(path),
                });
            }
        }
        let skip = items.len().saturating_sub(MAX_ENTRIES);
        items.drain(..skip);
        ProblemList { file, items }
    }

    /// All entries, oldest first.
    pub fn items(&self) -> &[Problem] {
        &self.items
    }

    /// Records a crash of call `id` on `path`. The same id moves to the end and is unacknowledged
    /// again; the oldest entries are dropped beyond [`MAX_ENTRIES`]. Returns false (nothing
    /// recorded) for a path that cannot be written to the line format.
    pub fn add(&mut self, id: &str, path: &Path) -> bool {
        let text = path.to_string_lossy();
        if id.is_empty() || id.contains(['\t', '\n', '\r']) || text.contains(['\t', '\n', '\r']) {
            return false;
        }
        self.items.retain(|p| p.id != id);
        self.items.push(Problem {
            id: id.to_string(),
            acknowledged: false,
            path: path.to_path_buf(),
        });
        let skip = self.items.len().saturating_sub(MAX_ENTRIES);
        self.items.drain(..skip);
        self.save();
        true
    }

    /// Removes the entry with this id. Returns whether there was one.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|p| p.id != id);
        let changed = self.items.len() != before;
        if changed {
            self.save();
        }
        changed
    }

    /// Marks the entry as seen in the start-up window.
    pub fn acknowledge(&mut self, id: &str) {
        let mut changed = false;
        for p in self
            .items
            .iter_mut()
            .filter(|p| p.id == id && !p.acknowledged)
        {
            p.acknowledged = true;
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    /// The entry of a reader (`feature_prefix`, for example `import.`) for the file `path` exactly as
    /// it is now (same path, size and change time), if there is one.
    pub fn find_file(&self, feature_prefix: &str, path: &Path) -> Option<&Problem> {
        let key = crate::file_key(path);
        self.items
            .iter()
            .find(|p| p.feature().starts_with(feature_prefix) && p.id.ends_with(&format!(":{key}")))
    }

    /// Entries not yet acknowledged whose feature starts with one of `prefixes`.
    pub fn unseen(&self, prefixes: &[&str]) -> Vec<Problem> {
        self.items
            .iter()
            .filter(|p| !p.acknowledged && prefixes.iter().any(|x| p.feature().starts_with(x)))
            .cloned()
            .collect()
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let mut text = String::new();
        for p in &self.items {
            text.push_str(&format!(
                "{}\t{}\t{}\n",
                p.id,
                u8::from(p.acknowledged),
                p.path.to_string_lossy()
            ));
        }
        if let Some(dir) = file.parent()
            && std::fs::create_dir_all(dir).is_err()
        {
            return;
        }
        // Atomic like every other file the program keeps: a crash never leaves half a list.
        let tmp = file.with_extension("txt.tmp");
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, file).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}
