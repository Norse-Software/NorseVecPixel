# Branding: Norse Vecpixel

Publisher: Norse Software.

## Wordmark

The house style of Norse Software: the first word in Germania One, the app word
in Manrope at weight 600, 0.92 the size of the first word (measured on the mean of cap height and
x-height), a gap of 0.12 cap heights, letter spacing 0.02 em / 0.01 em, one baseline.
The app word has two colours: "Vec" (vector) in dark green and "pixel" in a
lighter green, laid out as one word.

| File | Background | First word | Vec | pixel |
|---|---|---|---|---|
| `norsevecpixel-logo.svg` | light | `#14213d` (navy) | `#1e6b3a` | `#4cc26b` |
| `norsevecpixel-logo-dark.svg` | dark | `#f2efe6` (cream) | `#3ca55f` | `#7ee095` |

The letters are outlines (no font needed to show the files). Made by `python3 -I tools/make_logo.py`,
which writes the same files to `assets/branding/` (it needs the two OFL font files, found through
`$NORSE_FONTS`) (embedded in the program: About, the welcome
screen, the New Document dialog and, small, the start of the menu bar; the program picks the file for the current light/dark look) and
to this folder.

## Interface font

The program's interface is set in Noto Sans (Regular and Medium, bundled in `assets/fonts/`, SIL
OFL 1.1); 13 px text, 11 px secondary, 16 px headings in Medium.

## Icon

The program icon is four stacked layers in black on a green squircle gradient: `assets/icons/own/app.svg`
(copy: `docs/branding/app-icon.svg`); `assets/icon/norsevecpixel.png` is rendered from it with
`rsvg-convert -w 256 -h 256 assets/icons/own/app.svg -o assets/icon/norsevecpixel.png`.