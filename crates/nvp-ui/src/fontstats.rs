//! How often each font was used, kept between runs in `fonts.txt` in the config folder (one
//! `count<TAB>family` per line), so the font list can show the ones used most at the top.

use std::path::PathBuf;

fn file() -> Option<PathBuf> {
    Some(crate::recent::Recent::default_file()?.with_file_name("fonts.txt"))
}

/// Reads the counts, most used first. Missing or damaged lines are skipped.
pub fn parse(text: &str) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = text
        .lines()
        .filter_map(|l| {
            let (n, f) = l.split_once('\t')?;
            let f = f.trim();
            (!f.is_empty() && f.len() <= 120 && !f.chars().any(char::is_control))
                .then(|| Some((f.to_string(), n.trim().parse::<u32>().ok()?)))
                .flatten()
        })
        .collect();
    out.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    out.dedup_by(|a, b| a.0 == b.0);
    out.truncate(200);
    out
}

pub fn to_text(stats: &[(String, u32)]) -> String {
    stats.iter().map(|(f, n)| format!("{n}\t{f}\n")).collect()
}

pub fn load() -> Vec<(String, u32)> {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

/// Saves the counts (best effort: a read-only home folder must not stop anyone from working).
pub fn save(stats: &[(String, u32)]) {
    let Some(file) = file() else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = file.with_extension("txt.tmp");
    if std::fs::write(&tmp, to_text(stats)).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_round_trip_most_used_first_and_bad_lines_are_skipped() {
        let stats = vec![("Lato".to_string(), 9), ("Fira Sans".to_string(), 2)];
        assert_eq!(parse(&to_text(&stats)), stats);
        let t = "3\tA\nnonsense\n\tB\nx\tC\n10\tD\n";
        assert_eq!(parse(t), vec![("D".to_string(), 10), ("A".to_string(), 3)]);
    }
}
