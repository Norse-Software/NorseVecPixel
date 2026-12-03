//! `SHA256SUMS` as `sha256sum` writes it: `<64 hex>  <name>` (or `<64 hex> *<name>` in binary mode), one file per line.

use sha2::{Digest, Sha256};

use crate::error::{Error, ErrorKind, Result};

/// The expected SHA-256 of `name` (lower-case hex). Paths in the file are compared by their last component, so `dist/X.AppImage`
/// also matches `X.AppImage`.
pub fn expected(sums: &str, name: &str) -> Result<String> {
    let mut found: Option<String> = None;
    for line in sums.lines() {
        let line = line.trim_end_matches('\r');
        let Some((hash, rest)) = line.split_once(' ') else {
            continue;
        };
        let file = rest
            .strip_prefix(' ')
            .or_else(|| rest.strip_prefix('*'))
            .unwrap_or(rest);
        let base = file.rsplit('/').next().unwrap_or(file);
        if base != name {
            continue;
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::new(
                ErrorKind::Checksum,
                format!("SHA256SUMS: bad hash for {name}"),
            ));
        }
        let h = hash.to_ascii_lowercase();
        if found.as_ref().is_some_and(|f| *f != h) {
            return Err(Error::new(
                ErrorKind::Checksum,
                format!("SHA256SUMS lists {name} twice with different hashes"),
            ));
        }
        found = Some(h);
    }
    found.ok_or_else(|| {
        Error::new(
            ErrorKind::Checksum,
            format!("SHA256SUMS has no line for {name}"),
        )
    })
}

/// Lower-case hex of a finished hash.
pub fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 of a file (hex).
pub fn file_sha256(path: &std::path::Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()))
}

/// One line in `sha256sum` text format.
pub fn line(hash: &str, name: &str) -> String {
    format!("{hash}  {name}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0";

    #[test]
    fn finds_the_line_in_both_modes() {
        let sums = format!(
            "{}  NorseX-1-x86_64.AppImage\n{} *dist/other.AppImage\r\n",
            H,
            H.to_uppercase()
        );
        assert_eq!(expected(&sums, "NorseX-1-x86_64.AppImage").unwrap(), H);
        assert_eq!(expected(&sums, "other.AppImage").unwrap(), H);
        assert_eq!(
            expected(&sums, "missing").unwrap_err().kind,
            ErrorKind::Checksum
        );
        assert_eq!(
            expected("abc  x\n", "x").unwrap_err().kind,
            ErrorKind::Checksum
        );
        let twice = format!("{H}  x\n{}  x\n", "0".repeat(64));
        assert!(expected(&twice, "x").is_err());
    }
}
