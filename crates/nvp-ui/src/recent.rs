//! The "Open Recent" list: the last few files, kept in the user's config folder as plain text
//! (one path per line). Nothing else is stored and nothing leaves the machine.

use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 30;

pub struct Recent {
    /// How many are kept (at most `MAX_RECENT`).
    keep: usize,
    paths: Vec<PathBuf>,
    file: Option<PathBuf>,
}

impl Recent {
    /// Where the list lives: `$XDG_CONFIG_HOME/norsevecpixel/recent.txt`, or
    /// `~/.config/norsevecpixel/recent.txt`.
    pub fn default_file() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("norsevecpixel").join("recent.txt"))
    }

    /// Loads the list from `file` (missing or unreadable means empty). With `None` the list is
    /// kept in memory only.
    pub fn load(file: Option<PathBuf>) -> Self {
        let paths = file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| {
                text.lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(PathBuf::from)
                    .take(MAX_RECENT)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            keep: 10,
            paths,
            file,
        }
    }

    /// Sets how many files are remembered (1 to 30); the list is cut at once.
    pub fn set_keep(&mut self, keep: usize) {
        self.keep = keep.clamp(1, MAX_RECENT);
        if self.paths.len() > self.keep {
            self.paths.truncate(self.keep);
            self.save();
        }
    }

    /// Newest first.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Moves `path` to the front (adding it if new) and saves. Saving is best effort: a
    /// read-only home folder must not stop anyone from working.
    pub fn push(&mut self, path: &Path) {
        self.paths.retain(|p| p != path);
        self.paths.insert(0, path.to_path_buf());
        self.paths.truncate(self.keep);
        self.save();
    }

    pub fn clear(&mut self) {
        self.paths.clear();
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self
            .paths
            .iter()
            .map(|p| format!("{}\n", p.display()))
            .collect();
        let _ = std::fs::write(file, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nvp-recent-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("nested").join("recent.txt")
    }

    #[test]
    fn newest_first_without_duplicates_and_capped() {
        let mut r = Recent::load(None);
        r.set_keep(MAX_RECENT);
        for i in 0..35 {
            r.push(Path::new(&format!("/f/{i}.nvp")));
        }
        assert_eq!(r.paths().len(), MAX_RECENT);
        assert_eq!(r.paths()[0], Path::new("/f/34.nvp"));
        r.set_keep(3);
        assert_eq!(r.paths().len(), 3);
        r.set_keep(MAX_RECENT);
        r.push(Path::new("/f/10.nvp"));
        assert_eq!(r.paths()[0], Path::new("/f/10.nvp"));
        assert_eq!(
            r.paths()
                .iter()
                .filter(|p| **p == Path::new("/f/10.nvp"))
                .count(),
            1
        );
        r.clear();
        assert!(r.paths().is_empty());
    }

    #[test]
    fn survives_a_restart_and_creates_its_folder() {
        let file = temp_file("persist");
        let mut r = Recent::load(Some(file.clone()));
        assert!(r.paths().is_empty(), "no file yet");
        r.push(Path::new("/a/one.nvp"));
        r.push(Path::new("/b/two with spaces.psd"));
        let again = Recent::load(Some(file.clone()));
        assert_eq!(
            again.paths(),
            [
                PathBuf::from("/b/two with spaces.psd"),
                PathBuf::from("/a/one.nvp")
            ]
        );
        std::fs::remove_dir_all(file.parent().and_then(Path::parent).expect("dir")).ok();
    }

    #[test]
    fn an_unwritable_location_is_not_an_error() {
        let mut r = Recent::load(Some(PathBuf::from(
            "/proc/definitely/not/writable/recent.txt",
        )));
        r.push(Path::new("/a.nvp")); // must not panic
        assert_eq!(r.paths().len(), 1);
    }
}
