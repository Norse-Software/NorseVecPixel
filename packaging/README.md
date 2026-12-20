# Packaging

Recipes for the public alpha. Nothing here is published or uploaded. `files.txt` is the single install list
(data files below the prefix); every recipe installs the same files, and `bash tools/packaging/check.sh` fails
when a recipe, the desktop file, the metainfo, the mime file or the AppImage builder disagree.

| Target | Files | Status |
|---|---|---|
| AppImage (Ubuntu 22.04 container) | `xtask`, `tools/podman/` | built and run before this work; the primary release format |
| Flatpak | `flatpak/` | manifest written, YAML and lists checked; NOT built (no `flatpak-builder` here) |
| Debian / Ubuntu `.deb` | `deb/build-deb.sh` (from a release binary) | script written; NOT run (no `dpkg-deb`) |
| Fedora `.rpm` | `rpm/norsevecpixel.spec` (from a release binary) | spec written; NOT run (no `rpmbuild`) |
| Arch `PKGBUILD` | `arch/PKGBUILD` | written; untested; source URL is the planned repository |
| Nix flake | `nix/flake.nix` | outline; untested, no hashes |

## Checks that were run

`tools/packaging/check.sh`: list consistency, mime check, XML well-formedness, shell syntax,
`appstreamcli validate --no-net` (passes, one info about a screenshot caption length) and `desktop-file-validate`
(passes). Skipped because the tool is not installed on the machine: `flatpak-builder`, `man`, `rpmspec`,
`namcap`, `nix`, PyYAML. The script runs them when they exist.

## Runtime dependencies (all targets)

A Vulkan loader plus a driver (Mesa, or a vendor driver), fontconfig, and for a window libwayland-client / libxkbcommon
(X11 libraries optional). GPU drivers and the Vulkan loader are deliberately not bundled in any format. `xdg-desktop-portal`
is recommended (system file dialogs; the program falls back to its own).

## Installed files

Binary `bin/norsevecpixel`; desktop file, metainfo, mime XML, 256 px PNG and scalable SVG icons, man page,
licence and third-party notices under `share/` (exact paths in `files.txt`). The man page is `man/norsevecpixel.1`.

## Updates

Self-update only works from an AppImage (`APPIMAGE` must be set); distro and Flatpak builds are updated by the package
manager and the in-program install is refused. No switch was needed (see `flatpak/README.md`).

## Not supported: Windows and macOS

The graphics stack (wgpu) would allow both, but they are out of scope for the alpha: the pen thread uses the Wayland
tablet protocol (X11 XInput2 as the second path), file handling and the keyring, clipboard tools, process isolation
(`prlimit`, `/proc`) and the update installer assume Linux. Questions for the owner before any port: installer format
(MSI/MSIX, dmg/pkg), code-signing certificates and notarisation (cost, who holds the keys), Windows tablet input (Ink/WinTab),
Metal/DX12 testing hardware, and who maintains it.

## Open questions for the owner

Real maintainer contact for package metadata (the `.deb` script takes it from `NVP_MAINTAINER`), the public repository URL (recipes assume
`Norse-Software/NorseVecPixel`), whether to submit to Flathub / distro archives, and whether the Flatpak keeps `--share=network`.
