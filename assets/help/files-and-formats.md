# Files and formats

## Native

`.nvp` is the program's own format: layers, masks, text, shapes, styles, pages, snapshots and colour setup in one file. Saving is atomic, so a crash while saving does not damage the old file.

## Opening and placing

- PNG, JPEG, WebP, TIFF (also 16 and 32 bits), BMP, Radiance HDR and OpenEXR open as pictures; embedded colour profiles are converted to sRGB.
- **PSD** opens with layers, groups, masks, blend modes, many adjustments and effects; anything that cannot be mapped arrives as a picture and an Import Notes window lists it. PSD can also be written.
- **SVG** and compressed **SVGZ** open as editable shapes (gradients, groups, clip paths and masks are supported; unsupported filters are drawn as pictures). Both can be written too.
- **OpenRaster** (`.ora`, written by several painting programs) opens with its layers, groups, opacity, visibility and blend modes; it can be written too (File > Export).
- **`.kra`** files open with their paint layers, groups, opacity, visibility, blend modes and transparency masks (RGB with 8 or 16 bits per channel). Vector, filter, clone and file layers and other colour models are not read; an Import Notes window lists what was left out. A file in an unreadable colour model opens as its merged picture.
- **`.xcf`** files open with their layers, groups, opacity, visibility, blend modes and layer masks (RGB, grey and indexed images, 8, 16 and 32 bits per channel and floating point; versions up to 11). Channels, paths, text parameters and layer effects are not read: text layers arrive as pictures.
- **JPEG XL** (`.jxl`) opens as a picture, with 16 bits per channel when the file has more than 8 (only the first frame of an animated file). It can be written too, without loss.
- **AVIF** can be written (File > Export, under More) but not opened: the program has no AV1 decoder of its own. Convert AVIF files to PNG or WebP to open them.
- **Animations**: an animated **GIF**, animated **PNG** (APNG) or animated **WebP** opens with one layer per frame. The first frame is the bottom layer, and each layer is named with how long its frame is shown, such as "Frame 3 (80 ms)". At most 1000 frames are read, and fewer when the frames of a large animation would together pass 200 million pixels (an Import Notes window says so). A still GIF opens as one layer. Placing an animated file adds only its first frame.
- **PDF** opens with one artboard per page (the Import PDF window asks whether to take all pages or one, and at which resolution; at most 300 pages at once). Paths become editable shapes with their fills, strokes, dashes and gradients; clip paths become layer masks; text becomes text layers when the font it uses is installed, otherwise its letter outlines are kept as shapes so it still looks the same; pictures become pixel layers at their own resolution. Fonts inside a PDF are only used for those outlines: they are never installed or written anywhere. Repeating patterns, soft masks and some colour blends are simplified, and the Import Notes window says where. Edit the layers and write a new PDF with File > Export PDF. Encrypted (password protected) PDFs are refused: save an unprotected copy first. Files saved by a vector program with PDF compatibility (often `.ai`) open the same way.

- **EPS, PostScript and `.ai` files without PDF compatibility** are read by a small, restricted PostScript interpreter: paths, fills, strokes, dashes, clip paths, axial and radial blends, gray, RGB and CMYK colours and simple text lines become editable layers on one page (the size comes from the file's bounding box). Nothing in the file can touch your disk: file and system commands are skipped and listed in the Import Notes window, and the interpreter stops after a fixed number of steps or amount of memory. Pictures inside the file, embedded fonts, patterns and spot colours are not imported (spot colours become greys); text uses installed fonts and its widths are estimated, so check it after opening.
- **DXF** (ASCII, from CAD programs) opens as editable shapes: lines, polylines with arcs, circles, arcs, ellipses, splines, solids, text and multi-line text, blocks (also nested and in arrays) and dimensions. Each layer of the drawing becomes a group; colours, line weights and dashes follow the drawing; the drawing's units set its size (a drawing without units is one pixel per unit and is fitted if that would be tiny or huge). A layer with many lines is merged into a few shapes per colour and width so a big map stays usable. Hatches, images, 3D solids and binary DXF files are not imported.
- **Camera RAW**: see [RAW develop](topic:raw-develop).
- Plugins can add more formats (Window > Plugins).

## Writing animations

File > Export with **GIF** or **PNG** chosen has an "Animation" box: "Play the layers as frames" writes every visible top-level layer as one frame, the bottom layer first (adjustment and filter layers are left out; a group is one frame). A layer whose name holds a delay such as "(80 ms)" keeps it, which is how opened animations come back unchanged; the others get the Frame delay chosen in the window. "Plays" sets how often it runs (0 = forever). A GIF has at most 256 colours per frame and pixels that are either see-through or not; a PNG becomes an animated PNG with full colour and transparency (programs that do not know APNG show the first frame). Animations are written at the canvas size; the size and background settings of the window are for still pictures. Animated WebP files can be opened but not written.

File > Place (also dropping a file on an open document, or pasting copied files) adds the file to the current document: an SVG as one group of editable shapes named after the file, other files as a picture layer. A placed file always goes on top of everything at the top level of the Layers panel, never into the selected group, and is selected afterwards, so placing several files in a row gives layers side by side. With a picture frame selected, a picture goes into the frame instead. Each placed file is one undo step.

Placed files are read in the background, so the window keeps working while a large drawing or many dropped files are read. When it takes more than a moment, a small "Placing files" card shows how many are in, which file is being read, and a Cancel button: Cancel stops after the file being read, and what is already placed stays (Undo takes it back one file at a time). Files go in in the order they were given. Nothing is put in while you are in the middle of an edit (a brush stroke, a drag, typing text); it waits until the edit ends. If you switch to another tab or close the document before the files are in, placing stops and the status bar says how many were placed, so nothing ever lands in another document.

## Pictures on the clipboard

Ctrl+V (or Edit > Paste) with a picture copied in another program (PNG, JPEG, WebP, TIFF or BMP) adds a layer called "Pasted image". Edit > Paste as New Document opens it as a new document. Copy and Cut also offer the selected pixels, or the picture of the selected layers, to other programs as a PNG.

Drawings travel as vectors. Ctrl+V with an SVG drawing copied in another program (a vector program, for example) adds it as editable shapes in one group; the same goes for SVG files copied in a file manager, and for a web page copied from a browser that holds an inline `<svg>` or a picture embedded in the page. The status bar says what was pasted and as what. When only shape, text and table layers are selected, Copy and Cut offer them to other programs as SVG, so they paste as vectors there. A clipboard can hold only one kind of data at a time, so a copy of vector layers is SVG only: if a program cannot take SVG, turn off Edit > Copy vector layers as SVG and copies are always a PNG picture. A selection that also holds pixel layers is always copied as a picture.

This needs the `wl-clipboard` package on Wayland (`wl-paste`, `wl-copy`) or `xclip` on X11. Without it, only layers can be copied between windows of this program. The clipboard holds one kind of data at a time, so after a Copy the clipboard has the picture; pasting it back here still gives you the layers.

## Recent files

File > Open Recent. The start screen shows cards with previews.

## Dialogs

The program's own file dialog, which shows thumbnails, is used unless you pick another one; View > File Dialogs (or Preferences > General) switches to the system file dialog, and the choice is remembered.

In the program's own dialog:

- **Grid and List** (above the files) switch between tiles (folders with the number of items in them, pictures as thumbnails, files with their size) and a list with sizes and a large preview of the chosen picture. The dialog remembers the choice until the program closes.
- **One click** chooses a folder or a file (its name goes into the Name box); **two clicks** open a folder or the file. A name too long for its tile is shortened with "..." and shown whole when you point at it.
- **Keyboard** (when no text box has the cursor): the arrow keys move the choice, Home and End go to the first and last entry, Enter opens the chosen folder or file, Backspace (or Alt+Up) goes to the parent folder, Esc closes the dialog.
- **The path** above the files can be typed into; `~` stands for your home folder. Press Enter to go there. **Places** at the left lead to your home folder and its usual folders.
- **Hidden** shows files and folders whose names start with a dot.

## Settings and data

Settings, shortcuts, workspaces, brushes, patterns, macros and plugins live under `~/.config/norsevecpixel/`.
