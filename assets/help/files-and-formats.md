# Files and formats

## Native

`.nvp` is the program's own format: layers, masks, text, shapes, styles, pages, snapshots and colour setup in one file. Saving is atomic, so a crash while saving does not damage the old file.

## Opening and placing

- PNG, JPEG, WebP, TIFF (also 16 and 32 bits), BMP, Radiance HDR and OpenEXR open as pictures; embedded colour profiles are converted to sRGB.
- **PSD** opens with layers, groups, masks, blend modes, many adjustments and effects; anything that cannot be mapped arrives as a picture and an Import Notes window lists it. PSD can also be written.
- **SVG** and compressed **SVGZ** open as editable shapes (gradients, groups, clip paths and masks are supported; unsupported filters are drawn as pictures). Both can be written too.
- **OpenRaster** (`.ora`, written by several painting programs) opens with its layers, groups, opacity, visibility and blend modes; it can be written too (File > Export).
- **`.kra`** files open as one flat picture (the merged image inside the file); their own layers are not read.
- **Camera RAW**: see [RAW develop](topic:raw-develop).
- Plugins can add more formats (Window > Plugins).

File > Place (also dropping a file on an open document, or pasting copied files) adds the file to the current document: an SVG as one group of editable shapes named after the file, other files as a picture layer. A placed file always goes on top of everything at the top level of the Layers panel, never into the selected group, and is selected afterwards, so placing several files in a row gives layers side by side. With a picture frame selected, a picture goes into the frame instead. Each placed file is one undo step.

## Pictures on the clipboard

Ctrl+V (or Edit > Paste) with a picture copied in another program (PNG, JPEG, WebP, TIFF or BMP) adds a layer called "Pasted image". Edit > Paste as New Document opens it as a new document. Copy and Cut also offer the selected pixels, or the picture of the selected layers, to other programs as a PNG.

This needs the `wl-clipboard` package on Wayland (`wl-paste`, `wl-copy`) or `xclip` on X11. Without it, only layers can be copied between windows of this program. The clipboard holds one kind of data at a time, so after a Copy the clipboard has the picture; pasting it back here still gives you the layers.

## Recent files

File > Open Recent. The start screen shows cards with previews.

## Dialogs

The system file dialog is used when available; View > File Dialogs switches to the built-in one, which shows thumbnails.

## Settings and data

Settings, shortcuts, workspaces, brushes, patterns, macros and plugins live under `~/.config/norsevecpixel/`.
