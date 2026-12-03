# Contributing to Norse Vecpixel

Thank you for helping. Norse Vecpixel is a modular graphics editor for Linux written in Rust. This
file explains how to build it, how to check your change and what we expect.

## Licence

The project is under the MIT licence (see `LICENSE`). By sending a contribution you agree that it is
published under the same licence.

**Do not copy code from GPL, LGPL, AGPL or other copyleft projects**, and do not copy code from
closed-source programs. Implement from specifications, papers and permissively licensed code (MIT,
BSD, Apache-2.0, Zlib, ISC). Write down where each non-trivial algorithm comes from in
`docs/PROVENANCE.md`.

## Reporting problems and requesting features

Use the issue forms on GitHub (bug report or feature request); questions and early ideas go to the
Discussions. In the program, **Help > Report a Problem…** and **Help > Request a Feature…** show a
text with the version, system, desktop and graphics card: read it, edit it, press **Copy report**
and paste it into the issue. Nothing is sent from the program. Never paste file paths, file names or
documents you do not want to share. Search the existing issues first, and send security problems
through `SECURITY.md`, not through a public issue.

## Building

You need a recent stable Rust toolchain and the development packages for Wayland/X11, xkbcommon,
Vulkan headers, fontconfig and freetype. On Ubuntu 22.04:

```
sudo apt-get install build-essential cmake pkg-config libwayland-dev libxkbcommon-dev \
  libx11-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxi-dev \
  libxcursor-dev libxrandr-dev libxinerama-dev libvulkan-dev libfontconfig1-dev libfreetype6-dev
```

```
cargo build            # the program
cargo run              # run it
cargo run -- --demo    # start with a small pre-painted document
cargo run -- --gpu-info
```

Release AppImages are built in a container so they run on many distributions:
`bash tools/podman/build-appimage.sh` (see the header of that script).

## Checks to run before you send a change

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python3 tools/licenses.py --check
python3 tools/check_mime.py
bash tools/test-deliver.sh
bash tools/integration/test-install.sh
```

Some tests compare the GPU result with the CPU reference and need a Vulkan device; a software
driver (llvmpipe) is enough.

## Code style

* Rust 2024 edition, formatted with `cargo fmt`, no clippy warnings.
* `unsafe` is denied in the workspace; an exception needs a comment that justifies it.
* No `unwrap()` in library code (tests may use it).
* Everything in the project is English: code, comments, UI strings, documentation, commit messages.
* A new filter or blend mode needs a CPU reference, a GPU shader and a test that compares the two.
* A new feature that a person can reach through the interface should also be reachable through the
  agent API (a command in the registry with a test that calls it by name).
* Every edit of a document is a command with undo and redo.

## Adding a dependency

Only add mature, maintained crates with a permissive licence, and say why in the pull request.
After changing `Cargo.toml`, run `python3 tools/licenses.py`: it fails when a crate cannot be used
under a permissive licence, and it rewrites `docs/THIRD_PARTY_LICENSES.md` and
`assets/THIRD_PARTY_NOTICES.txt`. Commit both files with the change.

## Pull requests

Keep a pull request focused on one thing, describe what changed and why, and mention how you tested
it. Small, reviewable changes are merged faster than large ones. Please also read
`CODE_OF_CONDUCT.md`. Security problems go through `SECURITY.md`, not through public issues.
