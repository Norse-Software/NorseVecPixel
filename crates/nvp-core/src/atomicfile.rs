//! Writing a file so that it is either the old file or the whole new one, also after a power
//! cut: the bytes go into a temporary file next to the target (`.part-<name>`, so the extension
//! stays last for writers that choose the format by it), the temporary file is flushed to the
//! disk (`fsync`), renamed over the target, and the folder is flushed too. On any failure the
//! temporary file is removed and the old file is left as it was.
//!
//! Plain standard-library file handling; every file writer of the program goes through here.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The temporary file `write_*` uses for `path`: `.part-<name>` in the same folder.
pub fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    path.with_file_name(format!(".part-{name}"))
}

/// Writes `bytes` to `path` atomically.
pub fn write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_with(path, |f| f.write_all(bytes))
}

/// Writes `path` atomically through a writer that gets the open temporary file.
pub fn write_with<E: From<io::Error>>(
    path: &Path,
    f: impl FnOnce(&mut File) -> Result<(), E>,
) -> Result<(), E> {
    write_via(path, |tmp| {
        let mut file = File::create(tmp)?;
        f(&mut file)?;
        file.flush()?;
        Ok(())
    })
}

/// Writes `path` atomically through a writer that needs a path (image encoders that open the
/// file themselves). The writer gets the temporary path and must create the file there.
pub fn write_via<T, E: From<io::Error>>(
    path: &Path,
    f: impl FnOnce(&Path) -> Result<T, E>,
) -> Result<T, E> {
    let tmp = temp_path(path);
    let done = f(&tmp).and_then(|v| {
        commit(&tmp, path)?;
        Ok(v)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Flushes the written temporary file `tmp`, renames it over `path` and flushes the folder
/// (for callers that run the writer themselves, such as the panic-guarded exporters).
pub fn commit(tmp: &Path, path: &Path) -> io::Result<()> {
    File::open(tmp)?.sync_all()?;
    std::fs::rename(tmp, path)?;
    sync_folder(path);
    Ok(())
}

/// Flushes the folder that holds `path`, so the rename itself survives a power cut. Best
/// effort: some file systems cannot open or flush a folder, and the file is written by then.
pub fn sync_folder(path: &Path) {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "nvp-core-atomic-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temporary_file() {
        let d = folder("ok");
        let p = d.join("picture.png");
        std::fs::write(&p, b"old").unwrap();
        write_bytes(&p, b"new contents").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new contents");
        assert!(!temp_path(&p).exists());
        assert_eq!(
            temp_path(&p).file_name().unwrap().to_str().unwrap(),
            ".part-picture.png"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failing_writer_keeps_the_old_file_and_removes_the_half_written_one() {
        let d = folder("fail");
        let p = d.join("doc.nvp");
        std::fs::write(&p, b"old").unwrap();
        let r: Result<(), io::Error> = write_with(&p, |f| {
            f.write_all(b"half")?;
            Err(io::Error::other("disk full"))
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"old");
        assert!(!temp_path(&p).exists(), "the half file was left behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failing_rename_removes_the_temporary_file() {
        let d = folder("rename");
        // The target is a folder that is not empty, so the rename fails.
        let p = d.join("busy");
        std::fs::create_dir_all(p.join("inside")).unwrap();
        assert!(write_bytes(&p, b"x").is_err());
        assert!(!temp_path(&p).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_path_writer_gets_the_temporary_path_with_the_extension_last() {
        let d = folder("via");
        let p = d.join("out.svgz");
        let seen = write_via(&p, |tmp| -> io::Result<PathBuf> {
            std::fs::write(tmp, b"z")?;
            Ok(tmp.to_path_buf())
        })
        .unwrap();
        assert_eq!(seen.extension().unwrap(), "svgz");
        assert_eq!(std::fs::read(&p).unwrap(), b"z");
        let _ = std::fs::remove_dir_all(&d);
    }
}
