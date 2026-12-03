//! Where the app runs from, and the file swap.
//!
//! An update is installed only when the app runs from an AppImage: the AppImage runtime sets `APPIMAGE` to the file's path. The new file
//! is downloaded next to it as `<file>.new`, made executable, the current file is kept as `<file>.old` (one only, an older one is
//! replaced) and `<file>.new` is renamed over `<file>`. `rename` within one folder is atomic, so `<file>` is always either the old or
//! the new version, never missing or half written. If anything fails before the rename, the app's file is untouched and `.new` is
//! removed.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::{Error, ErrorKind, Result};

/// The variable the AppImage runtime sets to the path of the running AppImage.
pub const APPIMAGE_ENV: &str = "APPIMAGE";

/// What the app runs from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// An AppImage file that can be replaced.
    AppImage(PathBuf),
    /// Anything else (a package, a build from source, an AppImage that cannot be written): why.
    Elsewhere(Error),
}

impl Target {
    /// The running process (`APPIMAGE`).
    pub fn current() -> Target {
        Target::from_env(std::env::var_os(APPIMAGE_ENV))
    }

    /// From a value of `APPIMAGE` (tests).
    pub fn from_env(v: Option<OsString>) -> Target {
        let Some(v) = v.filter(|v| !v.is_empty()) else {
            return Target::Elsewhere(Error::new(
                ErrorKind::NotAppImage,
                "the app does not run from an AppImage (APPIMAGE is not set)",
            ));
        };
        let p = PathBuf::from(v);
        if !p.is_absolute() {
            return Target::Elsewhere(Error::new(
                ErrorKind::NotAppImage,
                format!("APPIMAGE is not an absolute path: {}", p.display()),
            ));
        }
        match writable(&p) {
            Ok(()) => Target::AppImage(p),
            Err(e) => Target::Elsewhere(e),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Target::AppImage(p) => Some(p),
            Target::Elsewhere(_) => None,
        }
    }
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// `<file>.new`
pub fn new_path(p: &Path) -> PathBuf {
    with_suffix(p, ".new")
}

/// `<file>.old`
pub fn old_path(p: &Path) -> PathBuf {
    with_suffix(p, ".old")
}

/// The file is a regular file that is not read-only, and a new file can be made in its folder (tried with a probe file).
pub fn writable(p: &Path) -> Result<()> {
    let meta = std::fs::metadata(p)
        .map_err(|e| Error::new(ErrorKind::NotAppImage, format!("{}: {e}", p.display())))?;
    if !meta.is_file() {
        return Err(Error::new(
            ErrorKind::NotAppImage,
            format!("{} is not a file", p.display()),
        ));
    }
    if meta.permissions().readonly() {
        return Err(Error::new(
            ErrorKind::NotWritable,
            format!("{} is read-only", p.display()),
        ));
    }
    // A name of its own (process id, time, counter), so a probe file left behind by someone else can never stand in for the test.
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let not_writable = |e: std::io::Error| {
        Error::new(
            ErrorKind::NotWritable,
            format!("cannot write next to {}: {e}", p.display()),
        )
    };
    for _ in 0..16 {
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let probe = with_suffix(
            p,
            &format!(".update-probe-{}-{nanos:x}-{n}", std::process::id()),
        );
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
        {
            Ok(f) => {
                drop(f);
                return std::fs::remove_file(&probe).map_err(not_writable);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(not_writable(e)),
        }
    }
    Err(Error::new(
        ErrorKind::NotWritable,
        format!("cannot make a probe file next to {}", p.display()),
    ))
}

/// The permissions the new file gets from the current one: the read, write and execute bits only (never set-user-id, set-group-id
/// or sticky), plus execute for everyone who may read it.
#[cfg(unix)]
pub fn new_mode(current: u32) -> u32 {
    let mode = current & 0o777;
    mode | ((mode & 0o444) >> 2) | 0o100
}

/// Makes `new` executable with the permissions of `target` ([`new_mode`]), keeps `target` as `<target>.old` and renames `new` over
/// `target`. Returns the path of `.old` when it could be kept. `new` must be a plain file (not a link); its permissions are set on the
/// open file, after checking that it is the same file as the name pointed to.
pub fn swap(target: &Path, new: &Path) -> Result<Option<PathBuf>> {
    let fail = |e: Error| {
        let _ = std::fs::remove_file(new);
        e
    };
    let meta = std::fs::metadata(target)
        .map_err(|e| fail(Error::io(&target.display().to_string(), &e)))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let link = std::fs::symlink_metadata(new)
            .map_err(|e| fail(Error::io(&new.display().to_string(), &e)))?;
        if !link.file_type().is_file() {
            return Err(fail(Error::new(
                ErrorKind::NotWritable,
                format!("{} is not a plain file", new.display()),
            )));
        }
        let file = std::fs::File::open(new).map_err(|e| fail(Error::io("open", &e)))?;
        let opened = file.metadata().map_err(|e| fail(Error::io("stat", &e)))?;
        if (opened.dev(), opened.ino()) != (link.dev(), link.ino()) {
            return Err(fail(Error::new(
                ErrorKind::NotWritable,
                format!("{} changed while it was installed", new.display()),
            )));
        }
        file.set_permissions(std::fs::Permissions::from_mode(new_mode(
            meta.permissions().mode(),
        )))
        .map_err(|e| fail(Error::io("chmod", &e)))?;
    }
    #[cfg(not(unix))]
    let _ = meta;
    // The copy of the current file under a temporary name first, so an older `.old` survives until the swap succeeded.
    let old = old_path(target);
    let old_tmp = with_suffix(target, ".old.tmp");
    let _ = std::fs::remove_file(&old_tmp);
    let kept = std::fs::hard_link(target, &old_tmp)
        .or_else(|_| std::fs::copy(target, &old_tmp).map(|_| ()))
        .is_ok();
    if let Err(e) = std::fs::rename(new, target) {
        let _ = std::fs::remove_file(&old_tmp);
        return Err(fail(Error::io(
            &format!("rename to {}", target.display()),
            &e,
        )));
    }
    if kept && std::fs::rename(&old_tmp, &old).is_ok() {
        Ok(Some(old))
    } else {
        let _ = std::fs::remove_file(&old_tmp);
        Ok(None)
    }
}

/// Starts the (new) AppImage as a new process, without the AppImage variables of this one. The caller then quits.
pub fn restart(appimage: &Path) -> Result<()> {
    let mut c = std::process::Command::new(appimage);
    for v in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        c.env_remove(v);
    }
    if let Some(dir) = appimage.parent() {
        c.current_dir(dir);
    }
    c.stdin(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| Error::io(&format!("start {}", appimage.display()), &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, s: &str) {
        std::fs::write(p, s).unwrap();
    }

    #[test]
    fn target_needs_an_absolute_writable_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("App.AppImage");
        assert!(
            matches!(Target::from_env(None), Target::Elsewhere(e) if e.kind == ErrorKind::NotAppImage)
        );
        assert!(matches!(
            Target::from_env(Some("".into())),
            Target::Elsewhere(_)
        ));
        assert!(matches!(
            Target::from_env(Some("rel/App.AppImage".into())),
            Target::Elsewhere(_)
        ));
        assert!(
            matches!(Target::from_env(Some(f.clone().into())), Target::Elsewhere(e) if e.kind == ErrorKind::NotAppImage),
            "missing file"
        );
        write(&f, "v1");
        assert_eq!(
            Target::from_env(Some(f.clone().into())),
            Target::AppImage(f.clone())
        );
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            1,
            "the probe is removed"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
            assert!(
                matches!(Target::from_env(Some(f.clone().into())), Target::Elsewhere(e) if e.kind == ErrorKind::NotWritable)
            );
        }
    }

    #[test]
    fn swap_keeps_one_old_and_makes_the_new_one_executable() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("App.AppImage");
        write(&f, "v1");
        write(&old_path(&f), "v0");
        write(&new_path(&f), "v2");
        let old = swap(&f, &new_path(&f)).unwrap();
        assert_eq!(old, Some(old_path(&f)));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v2");
        assert_eq!(
            std::fs::read_to_string(old_path(&f)).unwrap(),
            "v1",
            "the one before replaces the older .old"
        );
        assert!(!new_path(&f).exists());
        let names: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                std::fs::metadata(&f).unwrap().permissions().mode() & 0o100,
                0,
                "executable"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_old_probe_file_in_a_read_only_folder_does_not_make_it_writable() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("opt");
        std::fs::create_dir(&dir).unwrap();
        let f = dir.join("App.AppImage");
        write(&f, "v1");
        write(&dir.join("App.AppImage.update-probe"), "");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe_dir_writable = std::fs::File::create(dir.join("root-check")).is_ok();
        let r = writable(&f);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if probe_dir_writable {
            return; // running as root: a read-only mode does not stop writes
        }
        assert!(
            matches!(r, Err(ref e) if e.kind == ErrorKind::NotWritable),
            "{r:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_new_file_never_gets_set_user_id_or_sticky_bits() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(new_mode(0o4755), 0o755);
        assert_eq!(new_mode(0o7644), 0o755);
        assert_eq!(new_mode(0o600), 0o700);
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("App.AppImage");
        write(&f, "v1");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o2755)).unwrap();
        write(&new_path(&f), "v2");
        swap(&f, &new_path(&f)).unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode();
        assert_eq!(mode & 0o7000, 0, "{mode:o}");
        assert_eq!(mode & 0o777, 0o755, "{mode:o}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_new_file_is_not_installed() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("App.AppImage");
        write(&f, "v1");
        let other = d.path().join("other");
        write(&other, "evil");
        std::os::unix::fs::symlink(&other, new_path(&f)).unwrap();
        assert!(swap(&f, &new_path(&f)).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v1");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "evil");
    }

    #[test]
    fn a_failed_swap_leaves_the_app_untouched() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("App.AppImage");
        write(&f, "v1");
        // No .new file: chmod fails, nothing changes.
        assert!(swap(&f, &new_path(&f)).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v1");
        assert!(!old_path(&f).exists() && !d.path().join("App.AppImage.old.tmp").exists());
    }
}
