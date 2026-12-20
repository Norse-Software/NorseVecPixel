# Icons

Every icon in the interface is own work of Norse Software, under the program's MIT licence
(recorded in `assets/icons/LICENSES.md`). No third-party icon set is used.

## Interface icons

- **Files:** `assets/icons/glyphs/24/<id>.svg` (24 grid master), `assets/icons/glyphs/16/<id>.svg`
  (16 grid master) and `assets/icons/glyphs/24-active/<id>.svg` (the active form: bodies solid,
  details knocked out). They are written by `python3 -I tools/icons/make_icons.py` from
  `tools/icons/glyphs-24.txt` and `tools/icons/glyphs-16.txt`; never edit the SVG files by hand.
  `make_icons.py --check` fails when a file is out of date.
- **Sources:** each icon is a list of shapes with a role (`line`, `line2`, `faint`, `body`,
  `frame`, `dot`, `ghost`, `hole`, `detail`, `knock`, `cut`, `neg`, `grad`; the header of
  `glyphs-24.txt` explains them). The role decides the paint, so the active form and the
  16 grid master come from the same geometry.
- **Style:** 24 grid with stroke 2, 16 grid with stroke 1.5 on the half-pixel lattice (ends and
  straight edges on x.5); round caps and joins; rectangle corners x 1.2; live area about 3..21
  (24) and 1.5..14.5 (16); bodies are outlines; secondary parts at 50 % opacity, unlit parts at
  32 %; overlaps are cut out with masks, so the icons work on any background. One colour
  (`currentColor`) plus opacity.
- **16 grid masters:** an icon without an entry in `glyphs-16.txt` is derived from its 24 master
  (scale 2/3, points snapped to the lattice). Hand-tuned: eye, eye-off, red-eye, text-on-path,
  new-layer, sharpen-brush, patch, fill, dodge, smudge, quick-select, picture-frame.

## How the program uses them (`crates/nvp-ui/src/icons.rs`)

- `Icon` lists every file (a test fails when a file has no variant or a variant no file);
  `Tool::icon()` maps the tools.
- The master is chosen by PHYSICAL pixels (points x pixels per point, set every frame through
  `icons::set_pixels_per_point`): 18 px or fewer use the 16 grid master, larger ones the 24 grid
  master. The stroke is never thinned.
- `Icon::image(size, tint)` replaces `currentColor` with white and tints the picture;
  `Icon::image_active` gives the active form, which the tool column shows for the chosen tool on
  the neutral selection tile (no accent colour).
- In the high-contrast look the 50 % and 32 % parts are drawn at full strength.

## Adding an icon

1. Add an entry to `tools/icons/glyphs-24.txt` (and, if the derived 16 grid form is weak, to
   `glyphs-16.txt`), then run `python3 -I tools/icons/make_icons.py`.
2. Add a line to the `icons!` list in `icons.rs`.
3. Render the new files (`rsvg-convert`) and look at them at 16, 20, 24 and 30 px.

## File dialog folders ("Aurora")

- **Files:** `assets/icons/own/folder-aurora.svg` (the full folder), `folder-aurora-small.svg`
  (24 physical pixels and below: the thin lower line is left out) and `folder-plain.svg` (the
  high-contrast look: flat, no light). Own drawings on a 48 grid, drawn by hand (no generator).
- **Colours:** the files are written in Frost's dark colours (`#4cc26b` and `#3fb6c8` for the
  two ends of the front's diagonal gradient, `#2c7f8c` for the back). `crates/nvp-ui/src/aurora.rs`
  replaces exactly these three with the colours of the look in use (`folder_ink`: dark looks run
  from `accent_2` into the `aurora` token, light looks from a clear tint of the accent into it,
  high contrast uses the accent), so keep the three placeholders exactly once each (a test checks
  it) when editing the drawings. Every look and size gets its own picture, cached by egui.
- The same module draws the gradient ring round the chosen tile (a mesh: egui has no gradient
  strokes).

## Program icon and wordmark

- **Program icon**: `assets/icons/own/app.svg` (copy: `docs/branding/app-icon.svg`).
  `assets/icon/norsevecpixel.png` is rendered from it:
  `rsvg-convert -w 256 -h 256 assets/icons/own/app.svg -o assets/icon/norsevecpixel.png`.
- **Wordmark**: `assets/branding/`, made by `tools/make_logo.py` (see `docs/branding/README.md`).

The icons are embedded in the binary as SVG and rasterised at the size they are shown, so they
stay sharp at every scale. The licence texts of the fonts are listed in the third-party notices,
reachable under Help > About > Licences.
