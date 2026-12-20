# Patched crates

`winit` and `egui-winit` exist only until the fixes below are in released versions of the crates;
remove them then. `epaint` is kept on purpose (see its section).

## `egui-winit/` (0.36.2, MIT OR Apache-2.0)

A copy of the published `egui-winit` 0.36.2 with TWO files changed (both carry a "Modified file"
notice at the top). First, `src/clipboard.rs`, taken from
https://github.com/emilk/egui/pull/8657 (not merged yet). With it, egui uses winit's own Wayland
clipboard instead of starting `smithay-clipboard`. Without it, file drops on Wayland (below) break
paste on some Wayland compositors, which serve only the first data device of a client.

Second, an own change in `src/lib.rs` (marked "Norse Vecpixel"): on Ctrl+V with NO text on the clipboard, the
published code returned without any event, so the program never learned that Ctrl+V was pressed
and a copied picture could not be pasted with the keyboard (only Edit > Paste worked). Now the `Key` event goes through in that case (`nvp-ui/src/clipboardui.rs` looks for
it). egui-winit 0.37 does the same job with an image paste event; when the copy is removed,
`clipboardui::events` must keep seeing Ctrl+V with a picture on the clipboard (check by hand: copy
a PNG with `wl-copy --type image/png`, press Ctrl+V on the canvas).

## `winit` (git, `[patch.crates-io]` in the root `Cargo.toml`)

https://github.com/rust-windowing/winit/pull/4729 (not merged yet, branch `wayland-data-device-0.30`
of `crmne/winit`, pinned to commit 17aa519f): file drops and a text clipboard on Wayland for winit
0.30. Reviewed for unexpected code before use (only `libc` for non-blocking pipe reads). The `dpi`
0.1.1 crate in `Cargo.lock` comes from the same git commit (it lives in the winit repository).

Removal: when a winit 0.30.x release contains #4729, remove the `winit` line of
`[patch.crates-io]` in the root `Cargo.toml`; when an egui release contains #8657 (and the Ctrl+V
change above is covered), delete `third_party/egui-winit/` and its `[patch.crates-io]` line. Then
bump the versions and run the tests.

## `epaint/` (0.36.2, MIT OR Apache-2.0)

A copy of the published `epaint` 0.36.2 (egui's painter, which also lays out and rasterises the
interface text) with these changes, all marked "Norse Vecpixel change" (every changed file also
carries a "Modified file" notice at the top):

* `src/text/textrender.rs` (new): the outline glyphs of the interface are rasterised by
  Norse TextRender (`crates/norse-textrender`) instead of `vello_cpu`: the font's own hinting (vertical
  only for most presets; the Sharp preset also fits stems horizontally, inside the same advances,
  so egui's layout never changes), and the coverage mapped through Norse TextRender's blend table
  for the theme's main text colour before it goes into egui's atlas. With Sharp the program turns
  egui's `subpixel_binning` off, so glyphs start on whole pixels.
* `src/image.rs`: `FontColorTransferFunction::TextRender(TextRender { preset, text })` carries the
  choice in the style's text options, so egui starts its font atlas over when it changes, and each
  context keeps its own. The pre-drawn discs in the atlas keep egui's own treatment.
* `src/text/font.rs`: `FontFace::allocate_glyph` tries Norse TextRender first when that variant is
  in force and falls back to the `vello_cpu` path (through the same blend table) for faces or
  glyphs it cannot draw as a coverage mask; `FontFace` keeps the face index for it.
* `src/text/mod.rs`: declares the new module and exports `TextRender` and `TextRenderPreset`.
* `Cargo.toml`: depends on `norse-textrender` by path, without default features.

The licence files are the egui repository's (the published crate carries none). Choose the
renderer in Preferences > Interface > Text rendering (`crates/nvp-ui/src/uitext.rs`); "Toolkit
default" is egui's own rasteriser. When egui is upgraded, copy the new `epaint`, apply the same
changes, and run the `uitext` tests (they compare the two renderers).

## Norse TextRender (`crates/norse-textrender`, MIT OR Apache-2.0)

Not third-party: a Norse Software crate, vendored as its README asks (copied without `tools/`,
`target/`, `.git`). Upstream: the Norse TextRender repository at commit eb627bb. Changes in
the copy: the stray `Cargo.lock` and the `[profile.release]` section are left out (a workspace
member's profiles are ignored); the `[[example]]`/`[[test]]` sections are left out so cargo finds the
targets by itself; some comments were reworded. The crate's tests and examples are not part of this
tree. Its `NOTICE` lists where its code and data come from; that file and `LICENSE-MIT` are
reproduced in `assets/THIRD_PARTY_NOTICES.txt` (`tools/licenses.py`). To update, copy the folder
again and redo those changes.

## egui-winit: X11 WM_CLASS (third own change in `src/lib.rs`)

The app id given by the program (`with_app_id`) is now passed as both name parts (`with_name(app_id, app_id)`), marked "Norse Vecpixel change". winit keeps one name for Wayland (app_id) and X11 (WM_CLASS instance and class); upstream passed an empty instance, so on X11 and XWayland the WM_CLASS instance was empty. Now both match the desktop entry's `StartupWMClass`.

## `oxideav-prores/` (0.1.1, MIT)

The ProRes 4444 encoder of `crates/nvp-video` (cargo feature `prores`). A copy of the published
crate with one fix to the order of the chroma blocks in 4:4:4 macroblocks; `VENDORED.md` in the
folder says what changed and why. Kept on purpose (not a temporary patch); it is excluded from
the workspace so the workspace lints do not touch it.
