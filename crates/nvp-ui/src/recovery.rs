//! Crash recovery: every few minutes a copy of each document with unsaved changes is written to
//! the recovery folder (`~/.local/share/norsevecpixel/recovery`). A copy is removed when its
//! document is saved, closed or the program ends normally; what is left after a crash is offered
//! at the next start.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::Ui;

/// A document that was open when the program stopped without being saved.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryItem {
    /// The recovery copy (`<pid>-<n>.nvp`).
    pub file: PathBuf,
    /// The file the document had been saved to, if it had.
    pub original: Option<PathBuf>,
    /// A name to show.
    pub name: String,
    /// When the copy was written, as seconds since 1970.
    pub written: u64,
    /// Size of the recovery copy in bytes.
    pub bytes: u64,
}

/// Copies older than this count as stale for "Discard older than a day".
pub const STALE_AFTER: u64 = 24 * 60 * 60;

/// Splits `items` into those written within `max_age` seconds before `now` (kept) and the older
/// ones. Pure; nothing is deleted here.
pub fn split_stale(
    items: Vec<RecoveryItem>,
    now: u64,
    max_age: u64,
) -> (Vec<RecoveryItem>, Vec<RecoveryItem>) {
    items
        .into_iter()
        .partition(|i| now.saturating_sub(i.written) <= max_age)
}

/// "5 min", "3 h", "2 days" for an age in seconds.
pub fn age_text(secs: u64) -> String {
    match secs {
        0..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

/// `$XDG_DATA_HOME/norsevecpixel/recovery`, or `~/.local/share/norsevecpixel/recovery`.
pub fn default_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("norsevecpixel").join("recovery"))
}

fn file_for(dir: &Path, pid: u32, id: u32) -> PathBuf {
    dir.join(format!("{pid}-{id}.nvp"))
}

fn note_for(file: &Path) -> PathBuf {
    file.with_extension("txt")
}

/// Whether a program with this process number is running.
fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Removes a recovery copy and its note.
pub fn remove(file: &Path) {
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(note_for(file));
}

/// The copies left by programs that are no longer running, oldest first.
pub fn pending(dir: &Path, my_pid: u32) -> Vec<RecoveryItem> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.filter_map(Result::ok) {
        let file = e.path();
        if file.extension().is_none_or(|x| x != "nvp") {
            continue;
        }
        let pid: Option<u32> = file
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split('-').next())
            .and_then(|p| p.parse().ok());
        match pid {
            Some(p) if p == my_pid || alive(p) => continue,
            Some(_) => {}
            None => continue,
        }
        let note = std::fs::read_to_string(note_for(&file)).unwrap_or_default();
        let mut lines = note.lines();
        let original = lines.next().filter(|l| !l.is_empty()).map(PathBuf::from);
        let name = lines
            .next()
            .filter(|l| !l.is_empty())
            .map_or_else(|| "Untitled".to_string(), str::to_string);
        let bytes = e.metadata().map_or(0, |m| m.len());
        let written = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        out.push(RecoveryItem {
            file,
            original,
            name,
            written,
            bytes,
        });
    }
    out.sort_by_key(|i| i.written);
    out
}

/// What one pass of [`Ui::write_recovery_copies`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CopyCount {
    /// Documents with unsaved changes.
    pub dirty: usize,
    /// Of those, the ones whose copy could not be written.
    pub failed: usize,
}

/// The state kept by the autosave.
#[derive(Default)]
pub struct Autosave {
    pub dir: Option<PathBuf>,
    last: Option<Instant>,
    next_id: u32,
    /// The revision of each document (by its recovery id) that was last written.
    written: HashMap<u32, u64>,
}

impl Autosave {
    fn fresh_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }
}

impl Ui {
    /// Writes recovery copies of the documents with unsaved changes when the interval is up,
    /// and removes the copies of documents that are saved or closed. Called every frame.
    pub fn autosave_tick(&mut self, ctx: &egui::Context) {
        let minutes = self.settings.autosave_minutes;
        let Some(dir) = self.autosave.dir.clone() else {
            return;
        };
        if minutes == 0 || !self.has_document {
            return;
        }
        let interval = Duration::from_secs(u64::from(minutes) * 60);
        let due = self.autosave.last.is_none_or(|t| t.elapsed() >= interval);
        if !due {
            ctx.request_repaint_after(Duration::from_secs(30));
            return;
        }
        // Never in the middle of a stroke or a drag: the copy would be half a step.
        if self.stroke.is_some()
            || self.mask_stroke.is_some()
            || self.move_drag.is_some()
            || self.free_xf.is_some()
        {
            ctx.request_repaint_after(Duration::from_secs(2));
            return;
        }
        self.autosave.last = Some(Instant::now());
        let _ = self.write_recovery_copies(&dir);
    }

    /// One pass of the autosave (also used by tests and after a lost graphics device). Returns
    /// how many documents had unsaved changes and how many of those could not be written.
    pub(crate) fn write_recovery_copies(&mut self, dir: &Path) -> CopyCount {
        let mut count = CopyCount::default();
        let _ = std::fs::create_dir_all(dir);
        let pid = std::process::id();
        let mut live: Vec<u32> = Vec::new();
        for i in 0..self.docs.len() {
            let active = i == self.active;
            let (dirty, revision, name, original) = if active {
                (
                    self.is_dirty(),
                    self.doc.revision(),
                    self.tab_info(i).0,
                    self.current_path.clone(),
                )
            } else {
                match self.docs[i].saved.as_ref() {
                    Some(t) => (
                        t.doc.revision() != t.saved_revision,
                        t.doc.revision(),
                        self.tab_info(i).0,
                        t.current_path.clone(),
                    ),
                    None => continue,
                }
            };
            let mut id = if active {
                self.recovery_id
            } else {
                self.docs[i].saved.as_ref().map_or(0, |t| t.recovery_id)
            };
            if id == 0 {
                id = self.autosave.fresh_id();
                if active {
                    self.recovery_id = id;
                } else if let Some(t) = self.docs[i].saved.as_mut() {
                    t.recovery_id = id;
                }
            }
            live.push(id);
            let file = file_for(dir, pid, id);
            if !dirty {
                remove(&file);
                self.autosave.written.remove(&id);
                continue;
            }
            count.dirty += 1;
            if self.autosave.written.get(&id) == Some(&revision) && file.is_file() {
                continue;
            }
            let doc = if active {
                Some(&self.doc)
            } else {
                self.docs[i].saved.as_ref().map(|t| &t.doc)
            };
            let Some(doc) = doc else {
                count.failed += 1;
                continue;
            };
            if nvp_io::nvp::save(&file, doc).is_err() {
                count.failed += 1;
            } else {
                let note = format!(
                    "{}\n{}\n",
                    original
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    name
                );
                let _ = std::fs::write(note_for(&file), note);
                self.autosave.written.insert(id, revision);
            }
        }
        // Copies of documents that are not open any more.
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.filter_map(Result::ok) {
                let file = e.path();
                let mine = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.split_once('-'))
                    .and_then(|(p, n)| Some((p.parse::<u32>().ok()?, n.parse::<u32>().ok()?)));
                if file.extension().is_some_and(|x| x == "nvp")
                    && let Some((p, n)) = mine
                    && p == pid
                    && !live.contains(&n)
                {
                    remove(&file);
                }
            }
        }
        count
    }

    /// Removes the recovery copy of the open document (it is being closed).
    pub(crate) fn drop_recovery_copy(&mut self, id: u32) {
        if id == 0 {
            return;
        }
        if let Some(dir) = &self.autosave.dir {
            remove(&file_for(dir, std::process::id(), id));
        }
        self.autosave.written.remove(&id);
    }

    /// Removes this run's recovery copies (the program ends normally).
    pub fn clear_recovery(&mut self) {
        let Some(dir) = self.autosave.dir.clone() else {
            return;
        };
        let pid = std::process::id();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.filter_map(Result::ok) {
                let file = e.path();
                let own = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with(&format!("{pid}-")));
                if own && file.extension().is_some_and(|x| x == "nvp") {
                    remove(&file);
                }
            }
        }
    }

    /// Opens the recovered documents (each in its own tab, with unsaved changes) and removes
    /// their copies.
    pub fn restore_recovery(&mut self, items: &[RecoveryItem]) {
        for item in items {
            match crate::guardio::read("import.nvp", &item.file, || nvp_io::nvp::load(&item.file)) {
                Ok(doc) => {
                    self.restore_document(doc, item.original.clone());
                    remove(&item.file);
                }
                Err(e) => {
                    self.message = Some(format!("Cannot recover {}: {e}", item.name));
                }
            }
        }
    }
}

/// The window that offers the documents left by a crash.
pub fn dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(items) = app.recovery_dialog.take() else {
        return;
    };
    let (mut restore, mut discard, mut stale) = (false, false, false);
    crate::dialogshell::window(ctx, "Recover unsaved work", "Recover unsaved work").show(
        ctx,
        |ui| {
            crate::dialogshell::title_row(ui, "Recover unsaved work", None, false);
            ui.label("Norse Vecpixel did not close normally. These documents had unsaved changes:");
            for i in &items {
                let when = i.written;
                let ago = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs())
                    .saturating_sub(when);
                ui.label(format!(
                    "{}   ({} ago, {:.1} MB){}",
                    i.name,
                    age_text(ago),
                    i.bytes as f64 / 1_048_576.0,
                    i.original
                        .as_ref()
                        .map(|p| format!("   from {}", p.display()))
                        .unwrap_or_default()
                ));
            }
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    restore = ui
                        .add(crate::dialogshell::primary_button("Recover all"))
                        .clicked();
                    discard = ui
                        .add(crate::dialogshell::secondary_button("Discard all"))
                        .clicked();
                    stale = ui
                        .add(crate::dialogshell::secondary_button(
                            "Discard older than a day",
                        ))
                        .on_hover_text("Removes only the copies written more than 24 hours ago")
                        .clicked();
                },
            );
        },
    );
    if restore {
        app.restore_recovery(&items);
    } else if discard {
        for i in &items {
            remove(&i.file);
        }
    } else if stale {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let (kept, old) = split_stale(items, now, STALE_AFTER);
        for i in &old {
            remove(&i.file);
        }
        if !kept.is_empty() {
            app.recovery_dialog = Some(kept);
        }
    } else {
        app.recovery_dialog = Some(items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("nvp-recovery-{}-{name}", std::process::id()))
    }

    #[test]
    fn copies_of_programs_that_are_gone_are_offered_and_live_ones_are_not() {
        let dir = temp("pending");
        std::fs::create_dir_all(&dir).unwrap();
        // A process number that cannot be running: the highest possible.
        let gone = 4_194_303u32;
        std::fs::write(dir.join(format!("{gone}-1.nvp")), b"x").unwrap();
        std::fs::write(
            dir.join(format!("{gone}-1.txt")),
            "/work/poster.nvp\nposter.nvp\n",
        )
        .unwrap();
        std::fs::write(dir.join(format!("{gone}-2.nvp")), b"x").unwrap();
        std::fs::write(dir.join(format!("{}-1.nvp", std::process::id())), b"x").unwrap();
        std::fs::write(dir.join("notes.nvp"), b"x").unwrap();
        let items = pending(&dir, std::process::id());
        assert_eq!(items.len(), 2, "{items:?}");
        let one = items.iter().find(|i| i.name == "poster.nvp").unwrap();
        assert_eq!(one.original, Some(PathBuf::from("/work/poster.nvp")));
        let two = items.iter().find(|i| i.name == "Untitled").unwrap();
        assert_eq!(two.original, None);
        remove(&one.file);
        assert!(!one.file.exists() && !note_for(&one.file).exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stale_copies_are_split_off_by_age_and_nothing_is_deleted_by_the_split() {
        let dir = temp("stale");
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |n: &str, written: u64| {
            let file = dir.join(n);
            std::fs::write(&file, b"x").unwrap();
            RecoveryItem {
                file,
                original: None,
                name: n.into(),
                written,
                bytes: 1,
            }
        };
        let now = 1_000_000;
        let items = vec![
            mk("old.nvp", now - 3 * STALE_AFTER),
            mk("new.nvp", now - 60),
        ];
        let (kept, old) = split_stale(items, now, STALE_AFTER);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "new.nvp");
        assert_eq!(old.len(), 1);
        assert!(old[0].file.exists());
        assert_eq!(age_text(300), "5 min");
        assert_eq!(age_text(7200), "2 h");
        assert_eq!(age_text(3 * 86_400), "3 days");
        std::fs::remove_dir_all(dir).ok();
    }
}
