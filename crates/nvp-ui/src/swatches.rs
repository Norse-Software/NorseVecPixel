//! The person's own swatch palettes: named colour lists kept in the config folder, so the same
//! palettes are there in every document and project.
//!
//! Each palette is one small text file `~/.config/norsevecpixel/swatch-palettes/<slug>.txt`:
//!
//! ```text
//! # Norse Vecpixel swatch palette
//! name=Autumn
//! #aa3311
//! #ffcc00
//! ```
//!
//! The file name (the slug) is made by the program from letters and digits only, never from a
//! path the person typed; renaming a palette changes only the `name=` line. Files are written
//! atomically (`nvp_core::atomicfile`). Files that are too big, not text, or not named like a
//! slug are left alone and not listed.
//!
//! Older versions kept ONE list in `swatches.txt` next to the folder. When the folder holds no
//! palette, that list becomes the first palette ("My Swatches"); `swatches.txt` itself is never
//! changed or removed. With neither, the first palette is the built-in starter palette. There is
//! always at least one palette. Which one is chosen is remembered in the settings
//! (`swatch_palette=<slug>`).

use std::path::{Path, PathBuf};

use crate::app::Ui;

/// Most colours in one palette.
pub const MAX_SWATCHES: usize = 240;
/// Most palettes kept.
pub const MAX_PALETTES: usize = 100;
/// Longest palette name, in characters.
pub const MAX_NAME: usize = 60;
/// Longest slug (file name stem).
const MAX_SLUG: usize = 40;
/// Largest palette file read.
const MAX_FILE: u64 = 64 * 1024;
/// Most folder entries looked at when listing palettes.
const MAX_ENTRIES: usize = 2000;
/// The name of the first palette made from the old single list or the starter palette.
pub const FIRST_NAME: &str = "My Swatches";
const HEADER: &str = "# Norse Vecpixel swatch palette";

/// A neutral starter palette: greys, the usual hues, a few earth and pastel tones.
const DEFAULTS: &[[u8; 3]] = &[
    [0, 0, 0],
    [64, 64, 64],
    [128, 128, 128],
    [192, 192, 192],
    [255, 255, 255],
    [220, 40, 40],
    [240, 130, 40],
    [245, 205, 50],
    [90, 180, 70],
    [30, 150, 140],
    [40, 120, 220],
    [90, 70, 200],
    [190, 70, 190],
    [235, 100, 150],
    [120, 75, 45],
    [200, 160, 110],
    [250, 215, 215],
    [253, 236, 190],
    [215, 240, 205],
    [200, 225, 250],
];

/// One named palette.
#[derive(Clone, Debug, PartialEq)]
pub struct SwatchPalette {
    pub name: String,
    pub colors: Vec<[u8; 3]>,
    slug: String,
}

impl SwatchPalette {
    /// The file name stem; stable when the palette is renamed.
    pub fn slug(&self) -> &str {
        &self.slug
    }

    fn to_text(&self) -> String {
        let mut s = format!("{HEADER}\nname={}\n", self.name);
        for c in &self.colors {
            s.push_str(&hex(*c));
            s.push('\n');
        }
        s
    }

    /// Reads a palette file's text. `None` when it is not a palette (no usable colour list and
    /// no name line).
    fn parse(text: &str, slug: &str) -> Option<Self> {
        let mut name = None;
        let mut colors = Vec::new();
        let mut any = false;
        for line in text.lines() {
            if let Some(n) = line.trim().strip_prefix("name=") {
                if name.is_none() {
                    name = clean_name(n);
                }
                any = true;
            } else if let Some(c) = parse_hex(line) {
                any = true;
                if !colors.contains(&c) && colors.len() < MAX_SWATCHES {
                    colors.push(c);
                }
            }
        }
        if !any {
            return None;
        }
        Some(Self {
            name: name.unwrap_or_else(|| slug.to_string()),
            colors,
            slug: slug.to_string(),
        })
    }
}

/// The name as kept: no control characters, trimmed, at most `MAX_NAME` characters. `None` when
/// nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_string();
    (!n.is_empty()).then_some(n)
}

/// The slug for a name: lower-case ASCII letters and digits, runs of anything else become one
/// `-`; "palette" when the name has no ASCII letter or digit.
fn slug_of(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
            if out.len() >= MAX_SLUG {
                break;
            }
        } else {
            dash = true;
        }
    }
    if out.is_empty() {
        "palette".into()
    } else {
        out
    }
}

/// Whether a file stem is a slug the program could have made (so other files are never read).
fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SLUG + 6
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// All the person's palettes and the chosen one.
pub struct Swatches {
    palettes: Vec<SwatchPalette>,
    active: usize,
    /// The folder the palettes are kept in; `None` = in memory only (tests, headless runs
    /// without a config folder).
    dir: Option<PathBuf>,
}

impl Swatches {
    /// `$XDG_CONFIG_HOME/norsevecpixel/swatches.txt`: the single list of older versions.
    pub fn default_file() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("swatches.txt"))
    }

    /// `$XDG_CONFIG_HOME/norsevecpixel/swatch-palettes`.
    pub fn default_dir() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("swatch-palettes"))
    }

    /// One palette with the starter colours, kept in memory only.
    pub fn in_memory() -> Self {
        Self::load(None, None)
    }

    /// Reads the palettes in `dir`. When it holds none, the first palette is made from `legacy`
    /// (the old `swatches.txt`) or from the starter colours, and written into `dir`.
    pub fn load(dir: Option<PathBuf>, legacy: Option<PathBuf>) -> Self {
        let mut palettes = dir.as_deref().map(read_folder).unwrap_or_default();
        let mut made_first = false;
        if palettes.is_empty() {
            let colors = legacy
                .as_deref()
                .and_then(read_small)
                .map(|text| {
                    let mut v: Vec<[u8; 3]> = Vec::new();
                    for c in text.lines().filter_map(parse_hex) {
                        if !v.contains(&c) && v.len() < MAX_SWATCHES {
                            v.push(c);
                        }
                    }
                    v
                })
                .unwrap_or_else(|| DEFAULTS.to_vec());
            palettes.push(SwatchPalette {
                name: FIRST_NAME.into(),
                colors,
                slug: String::new(),
            });
            made_first = true;
        }
        let mut s = Self {
            palettes,
            active: 0,
            dir,
        };
        if made_first {
            s.palettes[0].slug = s.free_slug(FIRST_NAME);
            let _ = s.write(0);
        }
        s.sort_keeping();
        s
    }

    pub fn palettes(&self) -> &[SwatchPalette] {
        &self.palettes
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &SwatchPalette {
        &self.palettes[self.active]
    }

    /// The colours of the chosen palette.
    pub fn colors(&self) -> &[[u8; 3]] {
        &self.active().colors
    }

    /// The palette called `name` (case and surrounding spaces do not matter).
    pub fn find(&self, name: &str) -> Option<usize> {
        let n = name.trim().to_lowercase();
        self.palettes
            .iter()
            .position(|p| p.name.to_lowercase() == n)
    }

    /// Chooses palette `index`. Returns whether it exists.
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.palettes.len() {
            self.active = index;
            true
        } else {
            false
        }
    }

    /// Chooses the palette with this slug, if there is one.
    pub fn select_slug(&mut self, slug: &str) -> bool {
        match self.palettes.iter().position(|p| p.slug == slug) {
            Some(i) => self.select(i),
            None => false,
        }
    }

    /// Adds a colour at the end of the chosen palette unless it is already there.
    pub fn add(&mut self, color: [u8; 3]) -> bool {
        self.add_to(self.active, color)
    }

    /// Adds a colour at the end of palette `index` unless it is already there or full.
    pub fn add_to(&mut self, index: usize, color: [u8; 3]) -> bool {
        let Some(p) = self.palettes.get_mut(index) else {
            return false;
        };
        if p.colors.contains(&color) || p.colors.len() >= MAX_SWATCHES {
            return false;
        }
        p.colors.push(color);
        let _ = self.write(index);
        true
    }

    /// Removes colour `at` of the chosen palette.
    pub fn remove(&mut self, at: usize) {
        self.remove_from(self.active, at);
    }

    /// Removes colour `at` of palette `index`. Returns whether something was removed.
    pub fn remove_from(&mut self, index: usize, at: usize) -> bool {
        let Some(p) = self.palettes.get_mut(index) else {
            return false;
        };
        if at >= p.colors.len() {
            return false;
        }
        p.colors.remove(at);
        let _ = self.write(index);
        true
    }

    /// Gives the chosen palette the starter colours.
    pub fn reset(&mut self) {
        self.palettes[self.active].colors = DEFAULTS.to_vec();
        let _ = self.write(self.active);
    }

    /// A name not used by another palette: `base`, else `base 2`, `base 3` ...
    pub fn unique_name(&self, base: &str) -> String {
        let base = clean_name(base).unwrap_or_else(|| "Palette".into());
        if self.find(&base).is_none() {
            return base;
        }
        let stem: String = base.chars().take(MAX_NAME - 5).collect();
        (2..)
            .map(|n| format!("{stem} {n}"))
            .find(|n| self.find(n).is_none())
            .unwrap_or(base)
    }

    /// Makes a new palette (the name must not be taken). Returns its index; it is not chosen.
    pub fn create(&mut self, name: &str, colors: Vec<[u8; 3]>) -> Result<usize, String> {
        let name = clean_name(name).ok_or("A palette needs a name")?;
        if self.find(&name).is_some() {
            return Err(format!("There is already a palette called {name}"));
        }
        if self.palettes.len() >= MAX_PALETTES {
            return Err(format!("At most {MAX_PALETTES} palettes can be kept"));
        }
        let mut list: Vec<[u8; 3]> = Vec::new();
        for c in colors {
            if !list.contains(&c) && list.len() < MAX_SWATCHES {
                list.push(c);
            }
        }
        let slug = self.free_slug(&name);
        self.palettes.push(SwatchPalette {
            name,
            colors: list,
            slug: slug.clone(),
        });
        let index = self.palettes.len() - 1;
        if let Err(e) = self.write(index) {
            self.palettes.pop();
            return Err(e);
        }
        self.sort_keeping();
        Ok(self.index_of_slug(&slug))
    }

    /// Renames palette `index`. Returns its new index.
    pub fn rename(&mut self, index: usize, name: &str) -> Result<usize, String> {
        let name = clean_name(name).ok_or("A palette needs a name")?;
        let Some(p) = self.palettes.get(index) else {
            return Err("No such palette".into());
        };
        if p.name == name {
            return Ok(index);
        }
        if self.find(&name).is_some_and(|i| i != index) {
            return Err(format!("There is already a palette called {name}"));
        }
        let old = std::mem::replace(&mut self.palettes[index].name, name);
        if let Err(e) = self.write(index) {
            self.palettes[index].name = old;
            return Err(e);
        }
        let slug = self.palettes[index].slug.clone();
        self.sort_keeping();
        Ok(self.index_of_slug(&slug))
    }

    /// Copies palette `index` as "<name> copy". Returns the copy's index.
    pub fn duplicate(&mut self, index: usize) -> Result<usize, String> {
        let p = self.palettes.get(index).ok_or("No such palette")?.clone();
        let name = self.unique_name(&format!("{} copy", p.name));
        self.create(&name, p.colors)
    }

    /// Deletes palette `index` and its file. The last palette cannot be deleted.
    pub fn delete(&mut self, index: usize) -> Result<(), String> {
        if index >= self.palettes.len() {
            return Err("No such palette".into());
        }
        if self.palettes.len() == 1 {
            return Err("The last palette cannot be deleted".into());
        }
        if let Some(dir) = &self.dir {
            let file = dir.join(format!("{}.txt", self.palettes[index].slug));
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("Could not delete the palette: {e}")),
            }
        }
        let active_slug = self.palettes[self.active].slug.clone();
        self.palettes.remove(index);
        self.active = self
            .palettes
            .iter()
            .position(|p| p.slug == active_slug)
            .unwrap_or(index.min(self.palettes.len() - 1));
        Ok(())
    }

    /// Writes palette `index` to its file (nothing in memory-only mode).
    fn write(&self, index: usize) -> Result<(), String> {
        let (Some(dir), Some(p)) = (&self.dir, self.palettes.get(index)) else {
            return Ok(());
        };
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the palette: {e}"))?;
        nvp_core::atomicfile::write_bytes(
            &dir.join(format!("{}.txt", p.slug)),
            p.to_text().as_bytes(),
        )
        .map_err(|e| format!("Could not save the palette: {e}"))
    }

    /// A slug for `name` that no palette and no file in the folder uses.
    fn free_slug(&self, name: &str) -> String {
        let base = slug_of(name);
        let taken = |s: &str| {
            self.palettes.iter().any(|p| p.slug == s)
                || self
                    .dir
                    .as_deref()
                    .is_some_and(|d| d.join(format!("{s}.txt")).symlink_metadata().is_ok())
        };
        if !taken(&base) {
            return base;
        }
        (2..100_000)
            .map(|n| format!("{base}-{n}"))
            .find(|s| !taken(s))
            .unwrap_or(base)
    }

    fn index_of_slug(&self, slug: &str) -> usize {
        self.palettes
            .iter()
            .position(|p| p.slug == slug)
            .unwrap_or(0)
    }

    /// Sorts by name and keeps the chosen palette chosen.
    fn sort_keeping(&mut self) {
        let active = self.palettes.get(self.active).map(|p| p.slug.clone());
        self.palettes.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.slug.cmp(&b.slug))
        });
        self.active = active.map(|s| self.index_of_slug(&s)).unwrap_or(0);
    }
}

/// A small regular file's text, or `None` (missing, a link, too big, not UTF-8).
fn read_small(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The palettes in a folder; anything that is not a palette file is skipped, duplicate names
/// get a number.
fn read_folder(dir: &Path) -> Vec<SwatchPalette> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<SwatchPalette> = Vec::new();
    let mut names: Vec<(String, PathBuf)> = entries
        .take(MAX_ENTRIES)
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".txt")?;
            is_slug(stem).then(|| (stem.to_string(), e.path()))
        })
        .collect();
    names.sort();
    for (stem, path) in names {
        if found.len() >= MAX_PALETTES {
            break;
        }
        let Some(mut p) = read_small(&path).and_then(|t| SwatchPalette::parse(&t, &stem)) else {
            continue;
        };
        if found
            .iter()
            .any(|q| q.name.to_lowercase() == p.name.to_lowercase())
        {
            let stem_name: String = p.name.chars().take(MAX_NAME - 5).collect();
            if let Some(n) = (2..1000).map(|n| format!("{stem_name} {n}")).find(|n| {
                !found
                    .iter()
                    .any(|q| q.name.to_lowercase() == n.to_lowercase())
            }) {
                p.name = n;
            }
        }
        found.push(p);
    }
    found
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub(crate) fn parse_hex(line: &str) -> Option<[u8; 3]> {
    let s = line.trim().strip_prefix('#')?;
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

impl Ui {
    /// Remembers the chosen swatch palette in the settings.
    fn remember_swatch_palette(&mut self) {
        let slug = self.swatches.active().slug().to_string();
        if self.settings.swatch_palette != slug {
            self.settings.swatch_palette = slug;
            self.settings.save(self.settings_file.as_deref());
        }
    }

    /// Chooses swatch palette `index`, remembers it and shows it in the Swatches panel.
    pub fn select_swatch_palette(&mut self, index: usize) -> bool {
        let ok = self.swatches.select(index);
        if ok {
            self.palette = crate::colorui::OWN_PALETTE.into();
            self.remember_swatch_palette();
        }
        ok
    }

    /// Makes a new empty palette called "New palette" (or the next free number) and chooses it.
    pub fn new_swatch_palette(&mut self) -> Result<usize, String> {
        let name = self.swatches.unique_name("New palette");
        let i = self.swatches.create(&name, Vec::new())?;
        self.select_swatch_palette(i);
        Ok(i)
    }

    /// Renames palette `index`.
    pub fn rename_swatch_palette(&mut self, index: usize, name: &str) -> Result<usize, String> {
        let i = self.swatches.rename(index, name)?;
        self.remember_swatch_palette();
        Ok(i)
    }

    /// Copies palette `index` and chooses the copy.
    pub fn duplicate_swatch_palette(&mut self, index: usize) -> Result<usize, String> {
        let i = self.swatches.duplicate(index)?;
        self.select_swatch_palette(i);
        Ok(i)
    }

    /// Deletes palette `index` (never the last one).
    pub fn delete_swatch_palette(&mut self, index: usize) -> Result<(), String> {
        self.swatches.delete(index)?;
        self.remember_swatch_palette();
        Ok(())
    }

    /// Saves the document's colour group `group` as a new global palette with the group's name
    /// (a number is added when the name is taken) and chooses it.
    pub fn palette_from_colour_group(&mut self, group: u32) -> Result<usize, String> {
        let grp = self
            .doc
            .colour_book()
            .groups
            .iter()
            .find(|g| g.id == group)
            .cloned()
            .ok_or("No such colour group")?;
        let name = self.swatches.unique_name(&grp.name);
        let i = self.swatches.create(&name, grp.colours)?;
        self.select_swatch_palette(i);
        self.message = Some(format!("Saved the colour group as the palette {name}"));
        Ok(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nvp-swatch-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        for c in [[0, 0, 0], [255, 255, 255], [1, 2, 3], [171, 205, 239]] {
            assert_eq!(parse_hex(&hex(c)), Some(c));
        }
        assert_eq!(parse_hex("  #FFa500 \n"), Some([255, 165, 0]));
        for bad in ["", "ff0000", "#ff00", "#gg0000", "#ff00000", "#ééé", "red"] {
            assert_eq!(parse_hex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn starts_with_the_palette_adds_without_duplicates_and_removes() {
        let mut s = Swatches::in_memory();
        assert_eq!(s.palettes().len(), 1);
        assert_eq!(s.active().name, FIRST_NAME);
        let n = s.colors().len();
        assert!(n >= 10);
        assert!(!s.add(DEFAULTS[0]), "already there");
        assert!(s.add([1, 2, 3]));
        assert_eq!(s.colors().len(), n + 1);
        s.remove(n);
        assert_eq!(s.colors().len(), n);
        s.remove(10_000); // out of range: ignored
        s.reset();
        assert_eq!(s.colors(), DEFAULTS);
    }

    #[test]
    fn the_old_single_list_becomes_the_first_palette_and_is_left_alone() {
        let root = temp_dir("migrate");
        let legacy = root.join("swatches.txt");
        let old = "#112233\nnot a colour\n\n#445566\n#112233\n";
        std::fs::write(&legacy, old).expect("write");
        let dir = root.join("swatch-palettes");
        let s = Swatches::load(Some(dir.clone()), Some(legacy.clone()));
        assert_eq!(s.palettes().len(), 1);
        assert_eq!(s.active().name, FIRST_NAME);
        assert_eq!(s.colors(), [[0x11, 0x22, 0x33], [0x44, 0x55, 0x66]]);
        assert_eq!(std::fs::read_to_string(&legacy).expect("read"), old);
        assert!(dir.join("my-swatches.txt").is_file());

        // A second start reads the folder, not the old list again.
        std::fs::write(&legacy, "#ffffff\n").expect("write");
        let again = Swatches::load(Some(dir.clone()), Some(legacy.clone()));
        assert_eq!(again.colors(), [[0x11, 0x22, 0x33], [0x44, 0x55, 0x66]]);

        // Without the old list the starter palette is used.
        let empty = temp_dir("migrate-none");
        let fresh = Swatches::load(Some(empty.join("p")), Some(empty.join("swatches.txt")));
        assert_eq!(fresh.colors(), DEFAULTS);
        std::fs::remove_dir_all(root).ok();
        std::fs::remove_dir_all(empty).ok();
    }

    #[test]
    fn palettes_are_made_renamed_copied_and_deleted_and_survive_a_restart() {
        let root = temp_dir("lifecycle");
        let dir = root.join("p");
        let mut s = Swatches::load(Some(dir.clone()), None);
        let a = s
            .create("Autumn", vec![[1, 2, 3], [1, 2, 3], [4, 5, 6]])
            .expect("make");
        assert_eq!(s.palettes()[a].colors, [[1, 2, 3], [4, 5, 6]], "no doubles");
        assert!(s.create("autumn ", vec![]).is_err(), "names are unique");
        assert!(s.create(" \n\t", vec![]).is_err(), "a name is needed");
        let a = s.rename(a, "Zebra / ../../etc").expect("rename");
        assert_eq!(s.palettes()[a].name, "Zebra / ../../etc");
        assert_eq!(s.palettes()[a].slug(), "autumn", "the file keeps its name");
        let c = s.duplicate(a).expect("copy");
        assert_eq!(s.palettes()[c].name, "Zebra / ../../etc copy");
        assert!(s.select(c));
        assert!(s.add([9, 9, 9]));
        let names = |s: &Swatches| {
            s.palettes()
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };
        let before = names(&s);

        let again = Swatches::load(Some(dir.clone()), None);
        assert_eq!(names(&again), before);
        let copy = again.find("zebra / ../../etc COPY").expect("found");
        assert_eq!(again.palettes()[copy].colors.last(), Some(&[9, 9, 9]));

        // Only files in the folder, named by slugs.
        for e in std::fs::read_dir(&dir).expect("dir").flatten() {
            let n = e.file_name().into_string().expect("utf8");
            assert!(is_slug(n.strip_suffix(".txt").expect("txt")), "{n}");
        }

        let n = s.palettes().len();
        for _ in 0..n - 1 {
            s.delete(0).expect("delete");
        }
        assert_eq!(s.palettes().len(), 1);
        assert!(s.delete(0).is_err(), "the last palette stays");
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 1);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn hostile_files_are_skipped_and_never_overwritten() {
        let root = temp_dir("hostile");
        let dir = root.join("p");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("my-swatches.txt"), vec![b'#'; 200_000]).expect("big");
        std::fs::write(dir.join("Bad Name.txt"), "name=X\n#ffffff\n").expect("bad");
        std::fs::write(dir.join("binary.txt"), [0xff, 0xfe, 0x00, 0x01]).expect("bin");
        std::fs::write(dir.join("empty.txt"), "").expect("empty");
        std::fs::write(dir.join("notes.md"), "#ffffff\n").expect("md");
        std::fs::write(dir.join("dup-a.txt"), "name=Same\n#010101\n").expect("a");
        std::fs::write(dir.join("dup-b.txt"), "name=same\n#020202\n").expect("b");
        let many: String = (0..1000).map(|i| format!("#{:06x}\n", i)).collect();
        std::fs::write(
            dir.join("many.txt"),
            format!("name=\u{7}Many\u{1b}\n{many}"),
        )
        .expect("m");
        let s = Swatches::load(Some(dir.clone()), None);
        let names: Vec<&str> = s.palettes().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Many", "Same", "same 2"]);
        let m = s.find("many").expect("many");
        assert_eq!(s.palettes()[m].colors.len(), MAX_SWATCHES);
        assert_eq!(
            std::fs::metadata(dir.join("my-swatches.txt"))
                .expect("big")
                .len(),
            200_000,
            "left alone"
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_folder_of_only_hostile_files_still_gives_a_palette_in_a_free_file() {
        let root = temp_dir("hostile-only");
        let dir = root.join("p");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("my-swatches.txt"), vec![0u8; 100_000]).expect("big");
        let s = Swatches::load(Some(dir.clone()), None);
        assert_eq!(s.palettes().len(), 1);
        assert_eq!(s.active().slug(), "my-swatches-2");
        assert_eq!(
            std::fs::metadata(dir.join("my-swatches.txt"))
                .expect("big")
                .len(),
            100_000
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn names_are_cleaned_and_slugs_are_safe() {
        assert_eq!(clean_name("  a\u{0}b\n "), Some("ab".into()));
        assert_eq!(clean_name("\n\t"), None);
        assert_eq!(
            clean_name(&"x".repeat(500)).map(|n| n.len()),
            Some(MAX_NAME)
        );
        assert_eq!(slug_of("../../etc/passwd"), "etc-passwd");
        assert_eq!(slug_of("Bl\u{e5} h\u{f8}st"), "bl-h-st");
        assert_eq!(slug_of("\u{c6}\u{d8}\u{c5}"), "palette");
        assert!(slug_of(&"a".repeat(500)).len() <= MAX_SLUG);
        let mut s = Swatches::in_memory();
        for i in 0..MAX_PALETTES - 1 {
            s.create(&format!("P{i}"), vec![]).expect("room");
        }
        assert!(s.create("One too many", vec![]).is_err());
        assert_eq!(s.unique_name(FIRST_NAME), "My Swatches 2");
    }

    /// Palettes belong to the program, not to a document: one made while a document is open is
    /// there in a new document, in another tab, and after a restart.
    #[test]
    fn palettes_made_in_one_document_show_in_a_new_document_and_after_a_restart() {
        let root = temp_dir("across-documents");
        let dir = root.join("p");
        let mut ui = Ui::new();
        ui.swatches = Swatches::load(Some(dir.clone()), None);
        let i = ui
            .swatches
            .create("Brand colours", vec![[10, 20, 30], [40, 50, 60]])
            .expect("create");
        ui.select_swatch_palette(i);

        // A new document in a new tab.
        ui.replace_document(nvp_core::Document::new(100, 100, 72.0), None);
        let found = ui.swatches.find("Brand colours").expect("still there");
        assert_eq!(ui.swatches.palettes()[found].colors.len(), 2);
        assert_eq!(ui.swatches.active().name, "Brand colours");

        // After a restart.
        let again = Swatches::load(Some(dir), None);
        let found = again.find("Brand colours").expect("on disk");
        assert_eq!(
            again.palettes()[found].colors,
            vec![[10, 20, 30], [40, 50, 60]]
        );
        std::fs::remove_dir_all(root).ok();
    }
}
