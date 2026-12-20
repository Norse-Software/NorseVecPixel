# Flatpak

Manifest: `no.norsesoftware.norsevecpixel.yml` (runtime `org.freedesktop.Platform` 24.08, Rust from the
`rust-stable` SDK extension).

Status: prepared, NOT built. `flatpak-builder` is not installed on the machine where this was written.

## Offline build

Flathub builds have no network, so crates are vendored as sources:

1. Generate the source list from the lock file with the Flatpak cargo generator
   (`flatpak-cargo-generator.py` from the flatpak-builder-tools project):
   `python3 flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json`
2. Build: `flatpak-builder --user --install --force-clean build-dir packaging/flatpak/no.norsesoftware.norsevecpixel.yml`
3. Run: `flatpak run no.norsesoftware.norsevecpixel`

The workspace uses patched crates under `third_party/` (path dependencies); they are part of the `dir` source.
The Rust version of the SDK extension must be at least the one pinned in `tools/podman/Containerfile`.

## Sandbox choices

| Permission | Why |
|---|---|
| wayland, fallback-x11, ipc | window system (Wayland first) |
| dri | Vulkan/GL GPU access |
| xdg-pictures, xdg-documents | usual document folders; everything else goes through the file chooser portal |
| talk secrets | optional AI API keys in the desktop keyring |
| share=network | optional AI services and the manual update check only; remove it for a fully offline build |

## Updater

The program installs updates only when `APPIMAGE` is set (`crates/nvp-update/src/install.rs`, `Target::from_env`).
Inside Flatpak it is not set, so "Check for updates" can report a newer version but installing is refused with
"the app does not run from an AppImage". No source change was needed. Optional polish, not done: hide the Install
button and point to the software centre when `FLATPAK_ID` is set.

## Open items

- The Wayland tablet protocol goes through the Wayland socket; untested in a sandbox.
- Headless modes work inside the sandbox but only see the folders above.
