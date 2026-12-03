//! Autosave to the document's own file: the "Autosave" switch at the right end of the menu bar.
//!
//! Not the crash-recovery copies of `recovery.rs` (those go to a folder of their own every few
//! minutes and stay as they are). This one writes the open `.nvp` itself, the same way Ctrl+S
//! does (`Ui::save_nvp`: `.tmp` file, then renamed), about [`DELAY`] after the last change, and
//! never while an edit is half done (a stroke, a drag, a text being typed, a live slider ...). It
//! needs a file: the switch is disabled until the document has been saved once as `.nvp`.
//!
//! The state belongs to the document (it moves with its tab) and is remembered per file path in
//! the settings (`autosave_paths=`), so opening the file again turns it back on.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::Ui;

/// How long after the last change the document is saved.
pub const DELAY: Duration = Duration::from_secs(5);

/// Why autosave cannot be turned on for a document without a file.
pub const NEEDS_FILE: &str = "Save the document once to turn on autosave";

/// What the last autosave did, for the text next to the switch.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SaveStatus {
    /// Nothing to tell.
    #[default]
    Idle,
    /// The save is due and happens on the next frame (so "Saving..." is shown once).
    Saving,
    /// Saved at this local time ("12:34").
    Saved(String),
    /// The last try failed (the switch stays on; the next change tries again).
    Failed(String),
}

/// The autosave state of one document.
#[derive(Clone, Debug, Default)]
pub struct DocAutosave {
    /// The switch.
    pub on: bool,
    /// The revision seen last frame, to notice changes.
    seen: Option<u64>,
    /// When the document last changed.
    changed_at: Option<Instant>,
    pub status: SaveStatus,
    /// The time of the last save of this document in this session (by Ctrl+S or autosave).
    pub last_saved: Option<String>,
}

/// The local time of day as "HH:MM".
pub fn clock() -> String {
    // The C library knows the time zone; std does not.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (h, m) = local_hm(now).unwrap_or(((now / 3600) % 24, (now / 60) % 60));
    format!("{h:02}:{m:02}")
}

/// Hours and minutes of `secs` (since 1970) in the local zone, with the offset read from the
/// zoneinfo file `/etc/localtime` (no C call, no extra crate). `None`: use UTC.
fn local_hm(secs: u64) -> Option<(u64, u64)> {
    let offset = local_offset_seconds(secs)?;
    let t = secs as i64 + offset;
    let day = t.rem_euclid(86_400);
    Some(((day / 3600) as u64, ((day / 60) % 60) as u64))
}

/// The UTC offset in force at `secs`, from the TZif file `/etc/localtime` (version 1 data block,
/// enough for a clock). `None` when it cannot be read.
fn local_offset_seconds(secs: u64) -> Option<i64> {
    let data = std::fs::read("/etc/localtime").ok()?;
    tzif_offset(&data, secs as i64)
}

/// The offset in a TZif file at `t` (seconds since 1970).
pub(crate) fn tzif_offset(data: &[u8], t: i64) -> Option<i64> {
    if data.len() < 44 || &data[..4] != b"TZif" {
        return None;
    }
    let be = |i: usize| -> Option<u32> {
        data.get(i..i + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let isutcnt = be(20)? as usize;
    let isstdcnt = be(24)? as usize;
    let leapcnt = be(28)? as usize;
    let timecnt = be(32)? as usize;
    let typecnt = be(36)? as usize;
    let _charcnt = be(40)? as usize;
    let _ = (isutcnt, isstdcnt, leapcnt);
    let times = 44;
    let idx = times + timecnt * 4;
    let types = idx + timecnt;
    if typecnt == 0 || data.len() < types + typecnt * 6 {
        return None;
    }
    // The last transition at or before t; before the first one, the first type.
    let mut ty = 0usize;
    for i in 0..timecnt {
        let at = be(times + i * 4)? as i32 as i64;
        if at <= t {
            ty = *data.get(idx + i)? as usize;
        } else {
            break;
        }
    }
    if ty >= typecnt {
        return None;
    }
    let o = types + ty * 6;
    Some(i64::from(be(o)? as i32))
}

/// Whether autosave can be used for a document saved at `path`: it must be our own format.
pub fn eligible_path(path: Option<&Path>) -> bool {
    path.and_then(|p| p.extension())
        .is_some_and(|e| e.eq_ignore_ascii_case("nvp"))
}

impl Ui {
    /// Whether the open document can be autosaved (it has a `.nvp` file of its own).
    pub fn autosave_eligible(&self) -> bool {
        self.has_document && eligible_path(self.current_path.as_deref())
    }

    /// Turns autosave of the open document on or off. Refused, with the reason, while the
    /// document has no `.nvp` file. Remembered per file in the settings.
    pub fn set_doc_autosave(&mut self, on: bool) -> Result<(), String> {
        if !self.has_document {
            return Err("There is no document".into());
        }
        if on && !self.autosave_eligible() {
            return Err(format!(
                "{NEEDS_FILE} (File > Save As..., as a .nvp file); autosave writes to that file"
            ));
        }
        self.doc_autosave.on = on;
        self.doc_autosave.status = SaveStatus::Idle;
        // A change made before the switch went on is saved after the usual pause.
        self.doc_autosave.changed_at = self.is_dirty().then(Instant::now);
        if let Some(path) = self.current_path.clone() {
            self.remember_autosave(&path, on);
        }
        Ok(())
    }

    /// Records in the settings whether the file at `path` is autosaved.
    pub(crate) fn remember_autosave(&mut self, path: &Path, on: bool) {
        // One path per line in settings.txt: a name with a line break cannot be kept.
        if path.to_string_lossy().chars().any(char::is_control) {
            return;
        }
        let list = &mut self.settings.autosave_paths;
        let before = list.clone();
        list.retain(|p| p != path);
        if on {
            list.insert(0, path.to_path_buf());
            list.truncate(crate::settings::MAX_AUTOSAVE_PATHS);
        }
        if *list != before {
            self.settings.save(self.settings_file.as_deref());
        }
    }

    /// The autosave state for a document just opened from (or first saved to) `path`.
    pub(crate) fn autosave_for_path(&self, path: Option<&PathBuf>) -> DocAutosave {
        let on = path.is_some_and(|p| {
            eligible_path(Some(p)) && self.settings.autosave_paths.iter().any(|q| q == p)
        });
        DocAutosave {
            on,
            ..DocAutosave::default()
        }
    }

    /// Whether an edit is half done: a save now would catch it in the middle (or, for symbol
    /// editing, saving would have to finish it, which is an undo step of its own).
    pub fn edit_in_progress(&self) -> bool {
        self.stroke.is_some()
            || self.mask_stroke.is_some()
            || self.move_drag.is_some()
            || self.text_session.is_some()
            || !self.vector_edit.is_empty()
            || self.sel_move.is_some()
            || self.sel_xf.is_some()
            || self.free_xf.is_some()
            || self.page_draft.is_some()
            || self.table_drag.is_some()
            || self.table_cell_edit.is_some()
            || self.table_edit.is_some()
            || self.image_drag.is_some()
            || self.image_new.is_some()
            || self.image_edit.is_some()
            || self.adj_edit.is_some()
            || self.filter_edit.is_some()
            || self.xform_edit.is_some()
            || self.fill_edit.is_some()
            || self.fx_edit.is_some()
            || self.blend_edit.is_some()
            || self.wrap_edit.is_some()
            || self.pen.is_some()
            || self.shape_drag.is_some()
            || self.frame_drag.is_some()
            || self.marquee_drag.is_some()
            || !self.lasso_points.is_empty()
            || self.pencil.is_some()
            || self.guide_drag.is_some()
            || self.artboard_drag.is_some()
            || self.slice_drag.is_some()
            || self.crop_drag.is_some()
            || self.warp_drag.is_some()
            || self.grad_drag.is_some()
            || self.fill_grad_drag.is_some()
            || self.flare_drag.is_some()
            || self.rubber.is_some()
            || self.node_band.is_some()
            || self.layer_drag.is_some()
            || self.liquify.is_some()
            || self.quick_mask.is_some()
            || self.symbol_edit.is_some()
            || self.export_draft.is_some()
            || self.api.tx.is_some()
    }

    /// Called every frame (`pointer_down`: a mouse button or the pen is down). Returns true when
    /// the open document should be saved NOW; the caller then calls [`Ui::autosave_now`] (after
    /// refreshing the preview, as Ctrl+S does).
    pub fn doc_autosave_tick(&mut self, now: Instant, pointer_down: bool) -> bool {
        if !self.has_document {
            return false;
        }
        let revision = self.doc.revision();
        let a = &mut self.doc_autosave;
        if a.seen != Some(revision) {
            if a.seen.is_some() {
                a.changed_at = Some(now);
                if matches!(a.status, SaveStatus::Saved(_)) {
                    a.status = SaveStatus::Idle;
                }
            }
            a.seen = Some(revision);
        }
        if !a.on {
            return false;
        }
        let dirty = self.is_dirty();
        let eligible = self.autosave_eligible();
        let busy = pointer_down || self.edit_in_progress();
        let a = &mut self.doc_autosave;
        if a.status == SaveStatus::Saving {
            if busy || !dirty || !eligible {
                // Something started in the frame that showed "Saving...": wait again.
                a.status = SaveStatus::Idle;
                return false;
            }
            return true;
        }
        if !dirty || !eligible {
            return false;
        }
        let since = a
            .changed_at
            .map_or(DELAY, |t| now.saturating_duration_since(t));
        if since >= DELAY && !busy {
            // Shown for one frame, then saved.
            a.status = SaveStatus::Saving;
        }
        false
    }

    /// When the next frame should come to keep the autosave going (`None`: nothing pending).
    pub fn doc_autosave_wake(&self, now: Instant) -> Option<Duration> {
        let a = &self.doc_autosave;
        if !a.on || !self.is_dirty() {
            return None;
        }
        if a.status == SaveStatus::Saving {
            return Some(Duration::ZERO);
        }
        let since = a
            .changed_at
            .map_or(DELAY, |t| now.saturating_duration_since(t));
        Some(DELAY.saturating_sub(since).max(Duration::from_millis(250)))
    }

    /// Saves the open document to its own file, as Ctrl+S does, without a dialog and without an
    /// undo step. On failure the switch stays on and the reason is shown next to it.
    pub fn autosave_now(&mut self) {
        let Some(path) = self.current_path.clone().filter(|p| eligible_path(Some(p))) else {
            self.doc_autosave.status = SaveStatus::Idle;
            return;
        };
        // `save_nvp` would finish a symbol edit (an undo step); the tick never gets here then.
        match self.save_nvp(path) {
            Ok(_) => {
                let t = clock();
                self.doc_autosave.status = SaveStatus::Saved(t.clone());
                self.doc_autosave.last_saved = Some(t);
            }
            Err(e) => self.doc_autosave.status = SaveStatus::Failed(e),
        }
        self.doc_autosave.changed_at = None;
    }

    /// The text next to the switch: "name.nvp · Saved 12:34" and the like.
    pub fn doc_state_text(&self) -> (String, String) {
        if !self.has_document {
            return (String::new(), String::new());
        }
        let name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(
                || "Untitled".to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
        let a = &self.doc_autosave;
        let state = match &a.status {
            SaveStatus::Saving => "Saving...".to_string(),
            SaveStatus::Failed(e) => format!("Autosave failed: {e}"),
            SaveStatus::Saved(t) if !self.is_dirty() => format!("Saved {t}"),
            _ if self.current_path.is_none() => "Not saved".to_string(),
            _ if self.is_dirty() && a.on => "Edited, saving soon".to_string(),
            _ if self.is_dirty() => "Edited".to_string(),
            _ => a
                .last_saved
                .as_ref()
                .map_or_else(String::new, |t| format!("Saved {t}")),
        };
        (name, state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::Document;

    /// A document saved once as `.nvp` in a fresh folder, with settings that go to a file there.
    fn saved_doc(tag: &str) -> (Ui, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("nvp-autosave-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ui = Ui::new();
        ui.settings_file = Some(dir.join("settings.txt"));
        ui.create_document(Document::new(40, 30, 72.0));
        let path = dir.join("picture.nvp");
        ui.save_nvp(path.clone()).unwrap();
        (ui, path, dir)
    }

    fn change(ui: &mut Ui) {
        ui.add_layer(nvp_core::LayerKind::Pixel);
    }

    #[test]
    fn autosave_needs_a_file_of_our_own() {
        let mut ui = Ui::new();
        ui.create_document(Document::new(10, 10, 72.0));
        assert!(!ui.autosave_eligible());
        let e = ui.set_doc_autosave(true).unwrap_err();
        assert!(e.contains("Save the document once"), "{e}");
        assert!(!ui.doc_autosave.on);
        // A picture opened from a PNG has no file of ours until it is saved as .nvp.
        assert!(!eligible_path(Some(Path::new("/tmp/a.png"))));
        assert!(!eligible_path(Some(Path::new("/tmp/a.psd"))));
        assert!(eligible_path(Some(Path::new("/tmp/a.NVP"))));
        // Turning it off is always allowed.
        assert!(ui.set_doc_autosave(false).is_ok());
    }

    #[test]
    fn a_change_is_saved_after_the_pause_and_not_during_a_stroke() {
        let (mut ui, path, dir) = saved_doc("debounce");
        ui.set_doc_autosave(true).unwrap();
        let t0 = Instant::now();
        assert!(!ui.doc_autosave_tick(t0, false));
        change(&mut ui);
        assert!(ui.is_dirty());
        assert!(
            !ui.doc_autosave_tick(t0, false),
            "a change starts the pause"
        );
        assert!(!ui.doc_autosave_tick(t0 + Duration::from_secs(3), false));
        assert_eq!(ui.doc_autosave.status, SaveStatus::Idle);
        // The pause is over, but a button is down (a drag): wait.
        let late = t0 + Duration::from_secs(6);
        assert!(!ui.doc_autosave_tick(late, true));
        assert_eq!(ui.doc_autosave.status, SaveStatus::Idle);
        // A half-done edit (a live slider drag) also waits.
        ui.adj_edit = Some((nvp_core::LayerId(1), nvp_core::Adjustment::Invert));
        assert!(!ui.doc_autosave_tick(late, false));
        ui.adj_edit = None;
        // Now: one frame shows "Saving...", the next saves.
        assert!(!ui.doc_autosave_tick(late, false));
        assert_eq!(ui.doc_state_text().1, "Saving...");
        // A button pressed in that very frame puts it off again.
        assert!(!ui.doc_autosave_tick(late, true));
        assert_ne!(ui.doc_autosave.status, SaveStatus::Saving);
        assert!(!ui.doc_autosave_tick(late, false));
        assert!(ui.doc_autosave_tick(late, false));
        let history = ui.history.len();
        ui.autosave_now();
        assert!(!ui.is_dirty(), "the dirty mark goes");
        assert!(!ui.title().starts_with('●'));
        assert_eq!(ui.history.len(), history, "no undo step");
        assert!(matches!(ui.doc_autosave.status, SaveStatus::Saved(_)));
        assert!(ui.doc_state_text().1.starts_with("Saved "));
        let back = nvp_io::nvp::load(&path).unwrap();
        assert_eq!(back.walk().len(), ui.doc.walk().len());
        // Nothing more to do until the next change.
        assert!(!ui.doc_autosave_tick(late + DELAY * 2, false));
        assert!(ui.doc_autosave_wake(late).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_is_saved_while_the_switch_is_off() {
        let (mut ui, _path, dir) = saved_doc("off");
        let t0 = Instant::now();
        ui.doc_autosave_tick(t0, false);
        change(&mut ui);
        for s in 0..20 {
            assert!(!ui.doc_autosave_tick(t0 + Duration::from_secs(s), false));
        }
        assert!(ui.is_dirty());
        assert_eq!(ui.doc_state_text().1, "Edited");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_autosaved_file_is_the_same_as_a_ctrl_s_file() {
        let (mut ui, path, dir) = saved_doc("same");
        change(&mut ui);
        let by_hand = dir.join("by-hand.nvp");
        nvp_io::nvp::save(&by_hand, &ui.doc).unwrap();
        ui.set_doc_autosave(true).unwrap();
        ui.doc_autosave.status = SaveStatus::Saving;
        ui.autosave_now();
        let a = nvp_io::nvp::load(&path).unwrap();
        let b = nvp_io::nvp::load(&by_hand).unwrap();
        assert_eq!(a.walk(), b.walk());
        assert_eq!(a.canvas_size(), b.canvas_size());
        for id in a.walk() {
            assert_eq!(a.layer(id).map(|l| &l.name), b.layer(id).map(|l| &l.name));
        }
        // Same writer, same document: the archives are the same apart from zip timestamps.
        let (x, y) = (
            std::fs::read(&path).unwrap(),
            std::fs::read(&by_hand).unwrap(),
        );
        assert_eq!(x.len(), y.len());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_autosave_says_so_and_stays_on() {
        let (mut ui, _path, dir) = saved_doc("fail");
        ui.set_doc_autosave(true).unwrap();
        change(&mut ui);
        // The folder is gone: the save cannot be written.
        let gone = dir.join("no-such-folder").join("x.nvp");
        ui.current_path = Some(gone);
        ui.autosave_now();
        assert!(matches!(ui.doc_autosave.status, SaveStatus::Failed(_)));
        assert!(ui.doc_autosave.on);
        assert!(ui.doc_state_text().1.starts_with("Autosave failed"));
        assert!(ui.is_dirty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_choice_is_remembered_per_file() {
        let (mut ui, path, dir) = saved_doc("remember");
        ui.set_doc_autosave(true).unwrap();
        let text = std::fs::read_to_string(dir.join("settings.txt")).unwrap();
        assert!(
            text.contains(&format!("autosave_path={}", path.display())),
            "{text}"
        );
        // Opening the file again (in a fresh program with these settings) turns it back on.
        let mut again = Ui::new();
        again.settings = crate::settings::Settings::load(Some(&dir.join("settings.txt")));
        assert!(again.open_any(&path).is_ok());
        assert!(again.doc_autosave.on);
        // Another file is not affected.
        let other = dir.join("other.nvp");
        nvp_io::nvp::save(&other, &Document::new(5, 5, 72.0)).unwrap();
        assert!(again.open_any(&other).is_ok());
        assert!(!again.doc_autosave.on);
        // The switch follows the tab.
        again.switch_to(again.active - 1);
        assert_eq!(again.current_path.as_ref(), Some(&path));
        assert!(again.doc_autosave.on);
        // Off is remembered too.
        ui.set_doc_autosave(false).unwrap();
        let text = std::fs::read_to_string(dir.join("settings.txt")).unwrap();
        assert!(!text.contains("autosave_path="), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_clock_reads_a_time_zone_file() {
        // A minimal TZif v1 file: no transitions, one type at UTC+1.
        let mut f = b"TZif2".to_vec();
        f.resize(20, 0);
        for n in [0u32, 0, 0, 0, 1, 4] {
            f.extend_from_slice(&n.to_be_bytes());
        }
        f.extend_from_slice(&3600i32.to_be_bytes());
        f.extend_from_slice(&[0, 0]);
        f.extend_from_slice(b"CET\0");
        assert_eq!(tzif_offset(&f, 0), Some(3600));
        assert_eq!(tzif_offset(b"nonsense", 0), None);
        let c = clock();
        assert_eq!(c.len(), 5);
        assert_eq!(&c[2..3], ":");
    }
}
