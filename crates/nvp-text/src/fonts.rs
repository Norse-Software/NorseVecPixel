//! The installed fonts, found and managed by `parley` (`fontique` underneath).

use std::sync::{Mutex, MutexGuard};

use parley::fontique::{Blob, CollectionOptions, GenericFamily};
use parley::{FontContext, LayoutContext};

/// Everything shaping needs, behind one lock: the font collection and the scratch space of the
/// layout engine.
pub(crate) struct Engine {
    pub fcx: FontContext,
    pub lcx: LayoutContext<[u8; 4]>,
}

/// The display fonts the program ships (SIL Open Font License 1.1, unmodified; the licence texts
/// are in `assets/fonts/OFL-*.txt` and in the third-party notices). `(family, file bytes)`, one
/// entry per file: Oswald is one variable file holding every weight.
pub const DISPLAY_FONTS: &[(&str, &[u8])] = &[
    (
        "Anton",
        include_bytes!("../../../assets/fonts/Anton-Regular.ttf"),
    ),
    (
        "Oswald",
        include_bytes!("../../../assets/fonts/Oswald-Variable.ttf"),
    ),
    (
        "Bebas Neue",
        include_bytes!("../../../assets/fonts/BebasNeue-Regular.ttf"),
    ),
    (
        "Comic Neue",
        include_bytes!("../../../assets/fonts/ComicNeue-Regular.ttf"),
    ),
    (
        "Comic Neue",
        include_bytes!("../../../assets/fonts/ComicNeue-Bold.ttf"),
    ),
];

/// All fonts the program can use: the system's, plus any added by hand.
pub struct FontLibrary {
    engine: Mutex<Engine>,
    families: Vec<String>,
    /// Different for every library and every change of its fonts (caches of laid-out text are
    /// keyed by it).
    generation: u64,
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl FontLibrary {
    /// No fonts at all (add some with `add_font_data`).
    pub fn empty() -> Self {
        let mut fcx = FontContext::new();
        fcx.collection = parley::fontique::Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        Self::from_context(fcx)
    }

    /// Loads every font installed on the system (the standard font folders and the user's own).
    /// This can take a moment with thousands of fonts: call it from a background thread.
    pub fn load_system() -> Self {
        let mut lib = Self::from_context(FontContext::new());
        lib.add_display_fonts();
        lib
    }

    /// Adds the display fonts that ship with the program (`DISPLAY_FONTS`, SIL OFL 1.1). They
    /// are registered under their own family names only: they never answer for "sans-serif" or
    /// "serif", so a document that does not ask for them looks as it did before. Returns how
    /// many font files were added.
    pub fn add_display_fonts(&mut self) -> usize {
        let mut added = 0;
        if let Ok(mut e) = self.engine.lock() {
            for (_, bytes) in DISPLAY_FONTS {
                if !e
                    .fcx
                    .collection
                    .register_fonts(Blob::from(bytes.to_vec()), None)
                    .is_empty()
                {
                    added += 1;
                }
            }
        }
        self.refresh();
        added
    }

    fn from_context(fcx: FontContext) -> Self {
        let mut lib = Self {
            engine: Mutex::new(Engine {
                fcx,
                lcx: LayoutContext::new(),
            }),
            families: Vec::new(),
            generation: 0,
        };
        lib.refresh();
        lib
    }

    /// Adds the font files in `dir` (and folders below it, three levels deep, at most 5000
    /// files) without changing which fonts answer for "sans-serif" and "serif". Unreadable
    /// files are skipped. Returns how many files were added.
    pub fn add_font_dir(&mut self, dir: &std::path::Path) -> usize {
        fn walk(dir: &std::path::Path, depth: u32, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                if out.len() >= 5000 {
                    return;
                }
                let path = e.path();
                let Ok(kind) = e.file_type() else { continue };
                if kind.is_dir() && depth > 0 {
                    walk(&path, depth - 1, out);
                } else if kind.is_file()
                    && path.extension().is_some_and(|x| {
                        ["ttf", "otf", "ttc", "otc"]
                            .iter()
                            .any(|f| x.eq_ignore_ascii_case(f))
                    })
                {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, 3, &mut files);
        let mut added = 0;
        if let Ok(mut e) = self.engine.lock() {
            for f in files {
                // Font files can be big; one that cannot be read is simply left out.
                let Ok(len) = std::fs::metadata(&f).map(|m| m.len()) else {
                    continue;
                };
                if len > 100_000_000 {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&f)
                    && !e
                        .fcx
                        .collection
                        .register_fonts(Blob::from(bytes), None)
                        .is_empty()
                {
                    added += 1;
                }
            }
        }
        self.refresh();
        added
    }

    /// Adds one font file's bytes (a collection adds all its faces).
    pub fn add_font_data(&mut self, data: Vec<u8>) {
        if let Ok(mut e) = self.engine.lock() {
            let added = e.fcx.collection.register_fonts(Blob::from(data), None);
            // Without system fonts nothing else answers for the generic names: let the added
            // fonts do it, so an unknown family still draws with something.
            let ids: Vec<_> = added.iter().map(|(id, _)| *id).collect();
            for g in [GenericFamily::SansSerif, GenericFamily::Serif] {
                e.fcx
                    .collection
                    .append_generic_families(g, ids.iter().copied());
            }
        }
        self.refresh();
    }

    fn refresh(&mut self) {
        let mut names: Vec<String> = match self.engine.lock() {
            Ok(mut e) => e
                .fcx
                .collection
                .family_names()
                .map(str::to_string)
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        self.families = names;
        self.generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Changes whenever the fonts of this library change; no two libraries share one.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Family names, sorted without regard to case.
    pub fn families(&self) -> &[String] {
        &self.families
    }

    pub fn is_empty(&self) -> bool {
        self.families.is_empty()
    }

    /// Whether a family of exactly this name exists.
    pub fn has_family(&self, name: &str) -> bool {
        self.families.iter().any(|f| f == name)
    }

    pub(crate) fn engine(&self) -> Option<MutexGuard<'_, Engine>> {
        self.engine.lock().ok()
    }
}
