//! Build tasks. Usage: `cargo xtask appimage`.
//! std only, no dependencies.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let task = args.next();
    let result = match task.as_deref() {
        Some("appimage") => {
            // Every build also goes to dist/; `--install-to <dir>` adds a second copy in <dir> (else NVP_RELEASES_DIR, if set).
            let rest: Vec<String> = args.collect();
            let (install_to, deliver) = match rest.iter().map(String::as_str).collect::<Vec<_>>()[..]
            {
                [] => (None, true),
                ["--no-deliver"] => (None, false),
                ["--install-to", dir] => (Some(PathBuf::from(dir)), true),
                _ => return usage(),
            };
            appimage(install_to, deliver)
        }
        _ => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: cargo xtask appimage [--install-to <dir> | --no-deliver]");
    ExitCode::FAILURE
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

/// Looks for appimagetool: $APPIMAGETOOL, then tools/bin/, then PATH.
fn find_appimagetool(root: &Path) -> Option<PathBuf> {
    if let Some(p) = env::var_os("APPIMAGETOOL")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Some(p);
    }
    let local = root.join("tools/bin/appimagetool");
    if local.is_file() {
        return Some(local);
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|d| d.join("appimagetool"))
            .find(|p| p.is_file())
    })
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("could not start {cmd:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{cmd:?} failed: {status}"))
    }
}

fn appimage(install_to: Option<PathBuf>, deliver_it: bool) -> Result<(), String> {
    let root = root();
    if env::var_os("NVP_IN_CONTAINER").is_none() {
        eprintln!(
            "xtask: NOTE: this is a HOST build (new glibc). Fine for quick tests, but it must not be \
             shipped. Release AppImages: tools/podman/build-appimage.sh"
        );
    }
    // cargo may put its output elsewhere (the Podman build sets CARGO_TARGET_DIR)
    let target = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let tool = find_appimagetool(&root).ok_or(
        "appimagetool not found. Set APPIMAGETOOL=/path/to/appimagetool, \
         put it in tools/bin/, or put it on PATH",
    )?;

    run(Command::new("cargo")
        .args(["build", "--release", "-p", "nvp-app"])
        .current_dir(&root))?;

    let dist = root.join("dist");
    let app_dir = dist.join("NorseVecpixel.AppDir");
    if app_dir.exists() {
        fs::remove_dir_all(&app_dir).map_err(|e| e.to_string())?;
    }
    let bin_dir = app_dir.join("usr/bin");
    fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;

    let bin = bin_dir.join("norsevecpixel");
    fs::copy(target.join("release/norsevecpixel"), &bin).map_err(|e| e.to_string())?;
    populate_app_dir(&root, &app_dir)?;

    let out = dist.join("NorseVecpixel-x86_64.AppImage");
    run(Command::new(&tool)
        .env("ARCH", "x86_64")
        .arg(&app_dir)
        .arg(&out))?;
    println!("done: {}", out.display());
    if !deliver_it {
        return Ok(());
    }
    // dist/ and, if given, a second folder (NVP_RELEASES_DIR, or --install-to <dir>), versioned name, via the shell helper
    let mut deliver = Command::new("bash");
    deliver
        .arg(root.join("tools/deliver-appimage.sh"))
        .arg(&out)
        .arg("NorseVecpixel");
    if let Some(dir) = install_to {
        deliver.env("NVP_RELEASES_DIR", dir);
    }
    run(&mut deliver)?;
    Ok(())
}

/// The app id is also the Wayland app_id, the X11 WM_CLASS, the .desktop name and the icon name.
const APP_ID: &str = "no.norsesoftware.norsevecpixel";

/// The desktop entry as it goes into the AppImage. `TryExec=norsevecpixel` is dropped: inside an
/// AppImage the program is not on PATH, and integrators (AppImageLauncher, Gear Lever) rewrite
/// only `Exec=`, so a kept `TryExec` would hide the entry from every menu. The entry installed by
/// tools/integration/install.sh keeps it (with an absolute path).
fn appimage_desktop_entry(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if line.starts_with("TryExec=") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Everything in the AppDir except the program itself (`usr/bin/norsevecpixel`): the desktop
/// entry and icon at the top (appimagetool needs them there) and the usual XDG places under
/// `usr/share` (applications, hicolor icons, metainfo, mime, doc), so integrators find them.
fn populate_app_dir(root: &Path, app_dir: &Path) -> Result<(), String> {
    let copy = |from: &Path, to: &Path| -> Result<(), String> {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", from.display()))
    };
    let write = |to: &Path, text: &str| -> Result<(), String> {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(to, text).map_err(|e| format!("{}: {e}", to.display()))
    };

    let desktop_src = root.join(format!("assets/{APP_ID}.desktop"));
    let desktop =
        fs::read_to_string(&desktop_src).map_err(|e| format!("{}: {e}", desktop_src.display()))?;
    let desktop = appimage_desktop_entry(&desktop);
    write(&app_dir.join(format!("{APP_ID}.desktop")), &desktop)?;
    write(
        &app_dir.join(format!("usr/share/applications/{APP_ID}.desktop")),
        &desktop,
    )?;

    let png = root.join("assets/icon/norsevecpixel.png");
    copy(&png, &app_dir.join(format!("{APP_ID}.png")))?;
    copy(
        &png,
        &app_dir.join(format!("usr/share/icons/hicolor/256x256/apps/{APP_ID}.png")),
    )?;
    copy(
        &root.join("assets/icons/own/app.svg"),
        &app_dir.join(format!(
            "usr/share/icons/hicolor/scalable/apps/{APP_ID}.svg"
        )),
    )?;
    let meta_dir = app_dir.join("usr/share/metainfo");
    fs::create_dir_all(&meta_dir).map_err(|e| e.to_string())?;
    fs::copy(
        root.join(format!("assets/{APP_ID}.metainfo.xml")),
        meta_dir.join(format!("{APP_ID}.metainfo.xml")),
    )
    .map_err(|e| e.to_string())?;

    // The document type (.nvp) for shared-mime-info, so file managers know the files.
    let mime_dir = app_dir.join("usr/share/mime/packages");
    fs::create_dir_all(&mime_dir).map_err(|e| e.to_string())?;
    fs::copy(
        root.join(format!("assets/{APP_ID}.mime.xml")),
        mime_dir.join(format!("{APP_ID}.xml")),
    )
    .map_err(|e| e.to_string())?;

    // The licence and the notices of everything the program is built from travel with it (they
    // are also inside the program: Help > About > Licences).
    let doc_dir = app_dir.join("usr/share/doc/norsevecpixel");
    fs::create_dir_all(&doc_dir).map_err(|e| e.to_string())?;
    for (from, to) in [
        ("LICENSE", "LICENSE"),
        ("assets/THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_NOTICES.txt"),
    ] {
        fs::copy(root.join(from), doc_dir.join(to)).map_err(|e| format!("{from}: {e}"))?;
    }

    // GPU drivers, the Vulkan loader and windowing libraries are deliberately NOT bundled:
    // they must come from the host, otherwise GPU acceleration breaks on other machines.
    let apprun = app_dir.join("AppRun");
    fs::write(
        &apprun,
        "#!/bin/sh\nHERE=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"$HERE/usr/bin/norsevecpixel\" \"$@\"\n",
    )
    .map_err(|e| e.to_string())?;
    fs::set_permissions(&apprun, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_appimage_entry_has_no_try_exec_but_the_source_entry_keeps_it() {
        let src = fs::read_to_string(root().join(format!("assets/{APP_ID}.desktop"))).unwrap();
        // install.sh rewrites this line to an absolute path for its own entry.
        assert!(src.lines().any(|l| l == "TryExec=norsevecpixel"));
        let packed = appimage_desktop_entry(&src);
        assert!(!packed.lines().any(|l| l.starts_with("TryExec=")));
        assert!(packed.lines().any(|l| l == "Exec=norsevecpixel %F"));
        assert_eq!(packed.lines().count(), src.lines().count() - 1);
    }

    #[test]
    fn the_app_dir_has_the_xdg_layout_integrators_look_for() {
        let dir = env::temp_dir().join(format!("nvp-xtask-appdir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        populate_app_dir(&root(), &dir).unwrap();
        for path in [
            format!("{APP_ID}.desktop"),
            format!("{APP_ID}.png"),
            format!("usr/share/applications/{APP_ID}.desktop"),
            format!("usr/share/icons/hicolor/256x256/apps/{APP_ID}.png"),
            format!("usr/share/icons/hicolor/scalable/apps/{APP_ID}.svg"),
            format!("usr/share/metainfo/{APP_ID}.metainfo.xml"),
            format!("usr/share/mime/packages/{APP_ID}.xml"),
            "usr/share/doc/norsevecpixel/LICENSE".to_string(),
            "usr/share/doc/norsevecpixel/THIRD_PARTY_NOTICES.txt".to_string(),
            "AppRun".to_string(),
        ] {
            assert!(dir.join(&path).is_file(), "missing {path}");
        }
        for entry in [
            dir.join(format!("{APP_ID}.desktop")),
            dir.join(format!("usr/share/applications/{APP_ID}.desktop")),
        ] {
            let text = fs::read_to_string(&entry).unwrap();
            assert!(!text.contains("TryExec="), "{}", entry.display());
        }
        let mode = fs::metadata(dir.join("AppRun"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
        fs::remove_dir_all(&dir).unwrap();
    }
}
