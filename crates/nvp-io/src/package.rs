//! Writing a package: a document with its fonts and linked files as a folder or a zip file.
//! The entries are named by the caller; every name is checked here, so nothing can be written
//! outside the folder (or with an absolute or `..` name inside the zip).

use std::io::{Cursor, Write};
use std::path::{Component, Path};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// A safe relative entry name (`Fonts/Name.ttf`): no empty parts, no `..`, no absolute path, no
/// control characters or backslashes.
pub fn safe_entry_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 240
        || name.contains('\\')
        || name.contains('\0')
        || name.contains("//")
    {
        return false;
    }
    if name.chars().any(char::is_control) {
        return false;
    }
    Path::new(name)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
        && !name.starts_with('/')
        && !name.ends_with('/')
}

fn check(entries: &[(String, Vec<u8>)]) -> Result<(), String> {
    let mut seen: Vec<String> = Vec::new();
    for (name, _) in entries {
        if !safe_entry_name(name) {
            return Err(format!("\"{name}\" is not a safe name inside a package"));
        }
        let low = name.to_lowercase();
        if seen.contains(&low) {
            return Err(format!("The name \"{name}\" is used twice"));
        }
        seen.push(low);
    }
    Ok(())
}

/// Writes the entries as a stored (uncompressed) zip file, atomically.
pub fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) -> Result<(), String> {
    check(entries)?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(data.len() as u64 > u64::from(u32::MAX) / 2);
        zip.start_file(name.as_str(), options)
            .map_err(|e| e.to_string())?;
        zip.write_all(data).map_err(|e| e.to_string())?;
    }
    let out = zip.finish().map_err(|e| e.to_string())?.into_inner();
    nvp_core::atomicfile::write_bytes(path, &out).map_err(|e| e.to_string())
}

/// Writes the entries into `dir` (made if missing), each file atomically. Refuses to write
/// through a link.
pub fn write_folder(dir: &Path, entries: &[(String, Vec<u8>)]) -> Result<(), String> {
    check(entries)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot make the folder: {e}"))?;
    for (name, data) in entries {
        let target = dir.join(name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if target
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(format!(
                "{} is a link; it is not written through",
                target.display()
            ));
        }
        nvp_core::atomicfile::write_bytes(&target, data).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, Vec<u8>)> {
        vec![
            ("Doc.nvp".into(), b"doc".to_vec()),
            ("Fonts/A.ttf".into(), vec![1, 2, 3]),
        ]
    }

    #[test]
    fn unsafe_names_are_refused() {
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a\\b",
            "a//b",
            "dir/",
            "a\u{0}b",
            "a\nb",
        ] {
            assert!(!safe_entry_name(bad), "{bad:?}");
        }
        assert!(safe_entry_name("Fonts/A.ttf"));
        let mut e = entries();
        e.push(("../evil".into(), vec![]));
        assert!(write_zip(&std::env::temp_dir().join("nvp-never.zip"), &e).is_err());
        let dup = vec![("A".to_string(), vec![]), ("a".to_string(), vec![])];
        assert!(write_folder(&std::env::temp_dir().join("nvp-never"), &dup).is_err());
    }

    #[test]
    fn a_zip_and_a_folder_hold_the_same_bytes() {
        let dir = std::env::temp_dir().join(format!("nvp-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_folder(&dir.join("folder"), &entries()).unwrap();
        assert_eq!(
            std::fs::read(dir.join("folder/Fonts/A.ttf")).unwrap(),
            [1, 2, 3]
        );
        write_zip(&dir.join("p.zip"), &entries()).unwrap();
        let f = std::fs::File::open(dir.join("p.zip")).unwrap();
        let mut z = zip::ZipArchive::new(f).unwrap();
        assert_eq!(z.len(), 2);
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut z.by_name("Fonts/A.ttf").unwrap(), &mut buf).unwrap();
        assert_eq!(buf, [1, 2, 3]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
