//! Reading `.cube` 3D look-up tables (the text format used for grading looks): `TITLE`,
//! `LUT_3D_SIZE`, `DOMAIN_MIN`, `DOMAIN_MAX` and one line of three numbers per entry, red
//! varying fastest. Only 3D tables are read; a 1D table (`LUT_1D_SIZE`) is refused with a
//! reason. The limits are strict so a hostile file cannot make us allocate or loop for long.

use std::path::Path;

use nvp_core::Lut3d;
use nvp_core::lut3d::MAX_LUT_SIZE;

use crate::IoError;

/// Largest file we read (a 65 cube is about 8 MB of text).
pub const MAX_CUBE_BYTES: u64 = 24 << 20;

/// Parses the text of a `.cube` file.
pub fn parse_cube(text: &str) -> Result<Lut3d, IoError> {
    let bad = |why: String| IoError::Corrupt(format!("cube file: {why}"));
    let mut title = String::new();
    let mut size: Option<usize> = None;
    let mut dmin = [0.0f32; 3];
    let mut dmax = [1.0f32; 3];
    let mut data: Vec<f32> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let first = line.chars().next().unwrap_or(' ');
        if first.is_ascii_alphabetic() {
            let (key, rest) = line
                .split_once(char::is_whitespace)
                .map_or((line, ""), |(k, r)| (k, r.trim()));
            match key {
                "TITLE" => title = rest.trim_matches('"').to_string(),
                "LUT_3D_SIZE" => {
                    let s: usize = rest
                        .parse()
                        .map_err(|_| bad(format!("line {}: LUT_3D_SIZE is not a number", n + 1)))?;
                    if !(2..=MAX_LUT_SIZE).contains(&s) {
                        return Err(bad(format!(
                            "LUT_3D_SIZE {s} is outside 2 to {MAX_LUT_SIZE}"
                        )));
                    }
                    if size.replace(s).is_some() {
                        return Err(bad("LUT_3D_SIZE appears twice".into()));
                    }
                    data.reserve(s * s * s * 3);
                }
                "LUT_1D_SIZE" => {
                    return Err(bad(
                        "this is a 1D table; only 3D tables (LUT_3D_SIZE) can be used".into(),
                    ));
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let v = three(rest)
                        .ok_or_else(|| bad(format!("line {}: {key} needs three numbers", n + 1)))?;
                    if key == "DOMAIN_MIN" {
                        dmin = v;
                    } else {
                        dmax = v;
                    }
                }
                // Other keywords (input range hints and the like) do not change the colours.
                _ => {}
            }
            continue;
        }
        let Some(s) = size else {
            return Err(bad(format!("line {}: data before LUT_3D_SIZE", n + 1)));
        };
        if data.len() >= s * s * s * 3 {
            return Err(bad("more data lines than LUT_3D_SIZE says".into()));
        }
        let v =
            three(line).ok_or_else(|| bad(format!("line {}: expected three numbers", n + 1)))?;
        data.extend(v);
    }
    let size = size.ok_or_else(|| bad("LUT_3D_SIZE is missing".into()))?;
    if data.len() != size * size * size * 3 {
        return Err(bad(format!(
            "{} entries found, {} expected",
            data.len() / 3,
            size * size * size
        )));
    }
    Lut3d::new(&title, size, dmin, dmax, data)
        .ok_or_else(|| bad("a number is not finite or the domain is empty".into()))
}

/// Exactly three finite numbers separated by spaces.
fn three(text: &str) -> Option<[f32; 3]> {
    let mut it = text.split_whitespace();
    let v = [
        it.next()?.parse::<f32>().ok()?,
        it.next()?.parse::<f32>().ok()?,
        it.next()?.parse::<f32>().ok()?,
    ];
    (it.next().is_none() && v.iter().all(|x| x.is_finite())).then_some(v)
}

/// Reads a `.cube` file (at most `MAX_CUBE_BYTES`).
pub fn read_cube(path: &Path) -> Result<Lut3d, IoError> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_CUBE_BYTES {
        return Err(IoError::Corrupt("cube file is unreasonably large".into()));
    }
    let bytes = std::fs::read(path)?;
    parse_cube(&String::from_utf8_lossy(&bytes))
}

/// Writes a table as `.cube` text (used by tests and for sharing looks).
pub fn to_cube(lut: &Lut3d) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    if !lut.title.is_empty() {
        let _ = writeln!(s, "TITLE \"{}\"", lut.title.replace('"', "'"));
    }
    let _ = writeln!(s, "LUT_3D_SIZE {}", lut.size);
    let _ = writeln!(
        s,
        "DOMAIN_MIN {} {} {}",
        lut.domain_min[0], lut.domain_min[1], lut.domain_min[2]
    );
    let _ = writeln!(
        s,
        "DOMAIN_MAX {} {} {}",
        lut.domain_max[0], lut.domain_max[1], lut.domain_max[2]
    );
    for c in lut.data.as_chunks::<3>().0.iter() {
        let _ = writeln!(s, "{} {} {}", c[0], c[1], c[2]);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_table_reads_back_the_same() {
        let mut lut = Lut3d::identity(4);
        lut.title = "Warm \"look\"".into();
        lut.data[10] = 0.123_456_79;
        let back = parse_cube(&to_cube(&lut)).unwrap();
        assert_eq!(back.size, 4);
        assert_eq!(back.title, "Warm 'look'");
        assert_eq!(back.data, lut.data);
    }

    #[test]
    fn comments_blank_lines_domain_and_unknown_keywords_are_handled() {
        let mut text = String::from(
            "# made by hand\n\nTITLE \"T\"\nLUT_IN_VIDEO_RANGE\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\n",
        );
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    text.push_str(&format!("{r}.0 {g}.0 {b}.0 \n"));
                }
            }
        }
        let l = parse_cube(&text).unwrap();
        assert_eq!(l.domain_max, [2.0; 3]);
        assert_eq!(l.title, "T");
        assert_eq!(l.data.len(), 24);
    }

    #[test]
    fn bad_files_are_refused_with_a_reason() {
        let eight = "0 0 0\n".repeat(8);
        for (text, why) in [
            ("".to_string(), "LUT_3D_SIZE is missing"),
            ("LUT_1D_SIZE 4\n".to_string(), "1D"),
            ("LUT_3D_SIZE 1\n".to_string(), "outside"),
            ("LUT_3D_SIZE 66\n".to_string(), "outside"),
            ("LUT_3D_SIZE x\n".to_string(), "not a number"),
            (format!("0 0 0\nLUT_3D_SIZE 2\n{eight}"), "before"),
            (format!("LUT_3D_SIZE 2\n{eight}0 0 0\n"), "more data"),
            (
                format!("LUT_3D_SIZE 2\n{}", "0 0 0\n".repeat(7)),
                "expected",
            ),
            (format!("LUT_3D_SIZE 2\n0 0\n{eight}"), "three numbers"),
            (
                format!("LUT_3D_SIZE 2\n0 0 nan\n{}", "0 0 0\n".repeat(7)),
                "three numbers",
            ),
            (
                format!("LUT_3D_SIZE 2\nDOMAIN_MAX 0 0 0\n{eight}"),
                "domain",
            ),
            (format!("LUT_3D_SIZE 2\nLUT_3D_SIZE 2\n{eight}"), "twice"),
        ] {
            let e = parse_cube(&text).unwrap_err().to_string();
            assert!(e.contains(why), "{text:?}: {e}");
        }
    }

    #[test]
    fn a_huge_file_is_refused_before_it_is_read() {
        let path = std::env::temp_dir().join(format!("nvp-big-{}.cube", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(MAX_CUBE_BYTES + 1).unwrap();
        assert!(read_cube(&path).is_err());
        std::fs::remove_file(&path).ok();
    }
}
