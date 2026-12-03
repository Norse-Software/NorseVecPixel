//! The Swatches panel's colour list. Kept in the user's config folder as plain text
//! (`#rrggbb`, one per line); a missing file means the built-in starter palette.

use std::path::PathBuf;

const MAX_SWATCHES: usize = 240;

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

pub struct Swatches {
    colors: Vec<[u8; 3]>,
    file: Option<PathBuf>,
}

impl Swatches {
    /// `$XDG_CONFIG_HOME/norsevecpixel/swatches.txt`, or `~/.config/norsevecpixel/swatches.txt`.
    pub fn default_file() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("swatches.txt"))
    }

    /// Loads from `file`; a missing or unreadable file gives the starter palette. With `None`
    /// the list lives in memory only.
    pub fn load(file: Option<PathBuf>) -> Self {
        let colors = file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| {
                text.lines()
                    .filter_map(parse_hex)
                    .take(MAX_SWATCHES)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| DEFAULTS.to_vec());
        Self { colors, file }
    }

    pub fn colors(&self) -> &[[u8; 3]] {
        &self.colors
    }

    /// Adds a colour at the end unless it is already there. Returns whether it was added.
    pub fn add(&mut self, color: [u8; 3]) -> bool {
        if self.colors.contains(&color) || self.colors.len() >= MAX_SWATCHES {
            return false;
        }
        self.colors.push(color);
        self.save();
        true
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.colors.len() {
            self.colors.remove(index);
            self.save();
        }
    }

    pub fn reset(&mut self) {
        self.colors = DEFAULTS.to_vec();
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self
            .colors
            .iter()
            .map(|c| format!("{}\n", hex(*c)))
            .collect();
        let _ = std::fs::write(file, text);
    }
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn parse_hex(line: &str) -> Option<[u8; 3]> {
    let s = line.trim().strip_prefix('#')?;
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nvp-swatch-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("sub").join("swatches.txt")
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
        let mut s = Swatches::load(None);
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
    fn changes_survive_a_restart_and_damaged_lines_are_skipped() {
        let file = temp_file("persist");
        let mut s = Swatches::load(Some(file.clone()));
        s.add([9, 8, 7]);
        let again = Swatches::load(Some(file.clone()));
        assert_eq!(again.colors().last(), Some(&[9, 8, 7]));

        std::fs::write(&file, "#112233\nnot a colour\n\n#445566\n").expect("write");
        let damaged = Swatches::load(Some(file.clone()));
        assert_eq!(damaged.colors(), [[0x11, 0x22, 0x33], [0x44, 0x55, 0x66]]);
        std::fs::remove_dir_all(file.parent().and_then(|p| p.parent()).expect("dir")).ok();
    }
}
