<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/norsevecpixel-logo-dark.svg">
    <img src="assets/branding/norsevecpixel-logo.svg" alt="Norse Vecpixel" height="72">
  </picture>
</p>

<p align="center">
  <b>Vector, pixel and layout work in one GPU-accelerated editor for Linux.</b><br>
  Written in Rust. MIT licensed. Made by Norse Software.<br>
  <sub>Version 26.12.4-alpha</sub>
</p>

![The Norse Vecpixel window in the floating layout and the dark Rose look: a festival poster with an aurora made of blurred vector ribbons, a glowing moon, mountain ridges and a title with a gradient overlay and outer glow fills the canvas, while the tools, the options bar, the Colour, Layers and Transform panels and the document tab float over it as cards.](docs/media/hero-rose-dark.png)

## Why Norse Vecpixel

- **One document, four ways of working.** Switch between the Vector, Pixel, Layout and Effects
  personas without converting anything: shapes, text, pictures, tables, live filters and
  animation keys live side by side in the same layer tree.
- **Non-destructive by default.** Layer styles, adjustment layers, live filter layers, masks,
  smart objects, warps and fill layers are settings you can change later, not baked pixels.
- **Sharp at every zoom.** Shapes and text are drawn again for the screen at the zoom you look at,
  so a curve is as crisp at 3000 % as at 100 %.
- **Deep colour.** 8, 16 and 32-bit floating point documents, ICC colour management, soft
  proofing, CMYK output and print-ready PDF.
- **Motion and memes too.** Animate any layer on a timeline and render it to video through a
  queue, or make a captioned meme or sticker from a template: both are ordinary documents, so
  nothing is baked.
- **Built to be automated.** Every feature is a named command: an agent can drive the running
  program over MCP, and a headless mode renders and edits documents on servers and in CI.
- **Yours.** No account, no telemetry, no background network traffic. AI features are optional and
  use your own keys.

## Two layouts, three colour looks

The window comes in two layouts: **Docked** (bars and panels beside the canvas, the standard) and
**Floating**, where the canvas fills the window and the tools, options, panels and document tabs
float over it as cards, with one top bar for the menus, personas and command search. The colour
looks are **Frost** (the standard), **Navy** and **Rose**, each with a dark and a light mode, plus
a high-contrast look. Choose them in **Edit > Preferences > Interface** (Layout and Colours).
The pictures in this file show the floating layout in Rose and Navy.

<table>
  <tr>
    <th width="50%">Rose</th>
    <th width="50%">Navy</th>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/hero-rose-dark.png" width="100%" alt="The poster in the floating layout with the dark Rose look: deep plum cards with rose accents."></td>
    <td width="50%"><img src="docs/media/hero-navy-dark.png" width="100%" alt="The poster in the floating layout with the dark Navy look: deep navy cards with green accents."></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/hero-rose-light.png" width="100%" alt="The poster in the floating layout with the light Rose look: blush cards with raspberry accents and plum text."></td>
    <td width="50%"><img src="docs/media/hero-navy-light.png" width="100%" alt="The poster in the floating layout with the light Navy look: warm cream cards with navy text and green accents."></td>
  </tr>
</table>

## See it move

| Drag many layers at once | Zoom without pixels |
|---|---|
| ![The stars and the moon of the poster, 141 layers, are dragged together with the Move tool in a loop across the sky and back, in the dark Rose look.](docs/media/hero-drag-rose.gif) | ![The view zooms from 100 % to 3000 % into a vector ornament whose curves and tiny text stay razor sharp, then back out, in the dark Rose look.](docs/media/hero-zoom-rose.gif) |
| **Free Transform** | **Arrange along a path** |
| ![The poster title in a Free Transform session in the dark Navy look: its frame turns, grows, slants and comes back while the title stays live text with its glow and gradient.](docs/media/hero-transform-navy.gif) | ![Forty coloured shapes flow along the outline of a star, then fill its inside with random sizes and no overlaps, in the dark Navy look.](docs/media/hero-arrange-navy.gif) |

## Feature tour

### Layers and live effects

![Four cards on a dark backdrop: a gold star with bevel, glow and drop shadow, three circles in Screen blend mode, neon text with stroke and outer glow, and a picture with a masked live Cutout filter.](docs/media/effects-rose.png)

- 25 blend modes, layer masks, clipping masks, blend ranges and fill opacity.
- Ten layer styles that follow the layer's shape: colour, gradient and pattern overlay, satin,
  inner glow, inner shadow, bevel, stroke, outer glow and drop shadow.
- 29 live filter layers (blurs, sharpening, noise, distortions, local contrast, clarity, cutout,
  lens flare, the layer styles themselves ...; Dehaze is applied to a layer for good) and 18 adjustment layers (levels, curves,
  hue/saturation, colour balance, gradient map, channel mixer, selective colour, 3D LUTs from
  `.cube` files, Lab tone ...). Each one can act on a single layer or on everything below it.
- Groups with live statistics modes (mean, median, maximum ...), smart objects that keep their
  source at full resolution, layer comps, colour tags, stored channels and spot channels.
- Everything is drawn on the GPU (wgpu on Vulkan) and checked against a processor reference
  compositor, which also makes the exported files.

### Vector

![The same ornament side by side at 100 % and at 2000 %: at 2000 % the edges of the petals, their thin outlines and a ring of text 2.6 pixels high are still sharp.](docs/media/zoom.png)

- Pen, Pencil (curve fitting), Node, Corner and Shape tools; boolean operations, Shape Builder,
  pathfinder, offset, simplify, Knife and Scissors, blends and repeats.
- Strokes with dashes, arrowheads, inside/outside alignment, width profiles and path brushes;
  linear, radial and pattern paints on fills and strokes; several fills and strokes per shape.
- Symbols with overrides, global colours, Recolour Artwork, artboards, guides, grids and snapping.
- Arrange Along Path: put objects on any outline, or spread them inside a shape by their sizes.
- Free Transform with distort, perspective and 15 warp presets that bend shapes and keep them
  vectors.

![A ribbon badge in a Free Transform session in Warp mode: the Flag preset bends the band, the tails and the outlined words, with the warp grid and its handles on the canvas and the warp settings in the options bar.](docs/media/warp-navy.png)

### Pixel and retouching

![A seed head with hundreds of fine strands: on the left the original picture, on the right the result of Select and Mask as a new layer with a mask on a new backdrop, with the strands kept and the old background gone.](docs/media/select-and-mask-rose.png)

- Brush engine with stabiliser, symmetry, wet edges, paper textures, dual tips and a mixer brush;
  pen pressure and tilt from graphics tablets on Wayland.
- Clone, Heal, Spot Heal, Patch, Liquify, Dodge, Burn, Sponge, Smudge, Red Eye and Colour Replace.
- Selections: marquee, lasso, magic wand, colour range, Quick Selection (graph cut) and Select and
  Mask with closed-form matting for hair and fur, colour decontamination and six outputs.
- Dehaze, frequency separation, indexed palettes with dithering and a pixel-perfect pencil mode for
  pixel art.

### Colour and HDR

![A 32-bit floating point sunset with a live lens flare and a curves adjustment layer selected: the curve editor is in the Layers panel, the Histogram panel beside the Colour panel shows the picture, and the status bar shows 32 bit and the exposure box.](docs/media/hdr-navy.png)

- 8 and 16 bits per channel (16 is the default for new documents) and 32-bit floating point with
  values above white, viewed through an exposure control; OpenEXR and Radiance HDR in and out.
- A per-document choice of how colours blend: on sRGB values, like web browsers and most editors
  (the default for new 8 and 16-bit documents and for opened pictures), or in linear light
  (always for 32-bit documents).
- **Scene colour** for 32-bit documents: working spaces (sRGB linear, ACEScg, Rec. 2020 linear),
  view transforms (Standard, Filmic, Rec. 709, and a PQ preview) on the screen and in picture and
  video export, and a colour transform filter. The view is not an undo step. No external
  colour-config files are read.
- ICC profiles on import and export, greyscale, CMYK and Lab colour modes as output intents, soft
  proofing with a gamut warning, a monitor profile, Lab and LCh pickers with Delta E.

### Typography and layout

![A magazine page in the light Rose look, in the Layout persona: a rounded picture frame, a justified, hyphenated two-column story that wraps around a round badge and continues in a linked frame below the picture, text running around the badge, and a table with a header row and banded rows.](docs/media/layout-rose-light.png)

<details>
<summary>The same page in the light Navy look</summary>

![The magazine page in the light Navy look: warm cream cards with navy text around the same picture frame, story, badge and table.](docs/media/layout-navy-light.png)

</details>

- A complete text engine: bidirectional text, OpenType features, fallback fonts, per-word styles,
  paragraph and character styles, tabs, drop caps, lists and hyphenation in seven languages.
- Text frames with columns, linked frames, text wrap around objects, text on a path and text
  poured into a shape.
- Tables, picture frames, pages with master pages, facing pages and numbering sections, fields,
  tables of contents, indexes and footnotes.
- **Data merge**: one document plus a CSV, TSV or JSON file makes one page, PDF or PNG per record
  (`{Column}` placeholders in text and in picture-frame names), or one multi-page PDF. Document
  variables (`{var:Name}`) work beside the page fields.
- A **preflight** window lists missing fonts, low-resolution pictures, overset text, missing bleed
  and colour problems, with a click to the layer. **Printer sheets** (2-up, saddle-stitch booklet)
  are written as vector pages, and **Package** collects the document, the fonts whose licences allow
  it, the pictures and a report into a folder or zip.

### Motion graphics (the Effects persona)

![The Effects persona in the floating layout and the Navy look: the viewer shows a title that has sprung in, a glowing ring and three dots, with the timeline along the bottom (transport, frame rate, a ruler with the work area and layer rows with keys) and the Inspector and Library at the right.](docs/media/effects-timeline-navy.png)

![Three seconds of the same piece in a loop: a ring grows and fades in, the title springs up, the subtitle glides in and three dots pop in one after the other.](docs/media/hero-motion-navy.gif)

- A timeline along the bottom with a ruler, a playhead and a work area, one row per layer, a
  stopwatch and a key diamond per property. Familiar keys: Space plays, `,` and `.` step a frame,
  `J` and `K` jump between keys, `P`, `S`, `R`, `T` and `A` show one property, `F9` is an easy
  ease. The Inspector and Library keep the first steps simple (ready-made animations such as glide
  in, pop in, bounce in, spring pop, draw on and typewriter).
- Anything can have keys: position, scale, rotation, opacity, the settings of live filters,
  adjustments and layer effects, shape colours, trim and repeater values, mask shapes and text
  sizes and colours. Per-letter text animators, track mattes, animated masks, path morphing and
  auto-orient along a motion path are there too.
- A graph editor (Pro) with value and speed views, a library of more than 25 named eases (back, spring,
  bounce ...) and curved motion paths with handles on the canvas.
- Frame-by-frame drawing with cels and onion skin, a clock of its own per layer or group (speed,
  reverse, loop, freeze, time remap), precomps and markers.
- Playback keeps time by skipping frames, and a RAM preview keeps drawn frames in memory as a
  rolling window that is filled in the background.
- Keys are saved in the `.nvp` file; moving the playhead is never an undo step.

![A 3D scene in the Effects persona and the Navy look: five coloured cards turned in 3D space seen through an orbiting camera, with the Inspector at the right.](docs/media/effects-3d-navy.png)

- **3D layers, cameras and lights.** Any layer can be turned and placed in 3D space and is seen
  through a camera layer (position, point of interest, zoom, depth of field); ambient, parallel,
  point and spot lights shade layers that take light. A layer at depth zero looks exactly as in 2D.
  **Motion blur** (shutter angle and phase, up to 16 samples) works for 2D and 3D layers.

![The Library's template gallery beside a title made from the Clean title template in the Effects persona and the Navy look.](docs/media/effects-templates-navy.png)

- **Animation templates.** A gallery of 15 built-in templates (titles, lower thirds, wipes, logo
  reveals, a quote, a countdown, a slideshow) with settings for text, colours, pictures and length;
  save your own document as a template. Ten small example animations are in
  [examples/effects](examples/effects/README.md).

![A title with clouds, a wave warp, a particle emitter and an old-screen effect from the effects library, in the Effects persona and the Rose look.](docs/media/effects-library-rose.png)

- **Effects library.** Transitions (dissolve, wipes, slide, zoom, fold away), generators (colour
  ramp, clouds, cells, rays, grids), keys (colour screen, brightness, colour range, matte choke),
  distortions (displace, wave warp, colour fringe, old screen, print dots) and a particle emitter
  that is simulated from a seed, so it plays back the same every time. They are live filter layers
  you can key like any other setting.
- **Lottie and animated SVG.** Export and import Lottie JSON (shapes, gradients, trim, masks,
  mattes, text as shapes) and export an animated SVG with CSS keyframes. Only the program's own
  files have been tried against these, not other players.
- **Sound and video.** Sound clips sit on the timeline with waveforms and are mixed into the file
  you render; see Output below.

### Memes and stickers

![A meme made from the Top and bottom template in the Layout persona: placeholder art in a picture frame and two heavy capital captions with a black outline that shrink to fit their boxes.](docs/media/meme-rose.png)

![The Meme window beside a meme in the Navy look: layout buttons, one field per caption, the caption look chips and a button to save the document as a template.](docs/media/meme-window-navy.png)

- New Document (category Meme) offers 14 layouts (top and bottom, caption bars, grids, a four-step ladder,
  labels, a speech bubble, a comic strip, before and after, subtitles). They are layouts with
  simple placeholder art: you bring the pictures.
- Captions are fixed text frames that **shrink to fit**: the words are drawn at the largest size at
  which they show whole without breaking a word, and the outline stays in proportion. Seven caption
  looks (Classic, Condensed, Headline, Bar, Subtitle, Comic, Plain) restyle every caption at once;
  the fonts for them (Anton, Oswald, Bebas Neue, Comic Neue, all under the SIL Open Font Licence)
  are part of the program.
- A **Sticker outline** live filter adds a die-cut border (two rings, round or hard corners) behind
  any layer.
- **Share presets** write the picture the way a chat, a social network or a sticker pack expects it
  and search for the best quality under the file size limit; Copy Meme puts it on the clipboard.
  The numbers in the presets are defaults you should check against the service's current rules
  (see [docs/MEMES.md](docs/MEMES.md)).

### Photo and RAW

- **Merge Pictures** (Layer menu): HDR from exposure brackets with ghost removal, focus stacking,
  image stacks (mean, median, sigma-clipped and more), panoramas (flat or cylindrical) and
  automatic alignment of layers. Tried with generated pictures; few real photographs have been
  through it.
- A RAW develop window for DNG files (white balance, exposure, filmic tone curve, highlight
  reconstruction, noise reduction, sharpening, lens vignetting, straighten and crop) that develops
  into a 16-bit or 32-bit document and remembers its settings for a re-develop.
- Other camera RAW files open through the picture embedded in them, with the camera data.

### Output

![The Export window over the poster with JPEG chosen: quick presets for a YouTube thumbnail, the web and print, format, size, scale, a quality slider and the background colour, and a preview card with the estimated file size.](docs/media/export-navy.png)

- **PDF** with embedded, subset fonts and selectable text, vector shapes, gradients and patterns;
  RGB, grey or CMYK; PDF/X-1a, PDF/X-4 and PDF/A-2b with a preflight list, spot colours, overprint,
  bleed, crop marks and links.
- **SVG** in and out with editable shapes, groups, text, symbols, markers, masks and filters
  (`.svgz` too).
- **PSD** read and write with layers, groups, masks, clipping and styles; **OpenRaster** read and
  write; `.kra` (with its paint layers, groups and masks) and `.xcf` files open with their layers.
- **PDF** also opens, with one artboard per page and editable shapes, text and clip masks.
  **EPS**, PostScript and `.ai` files without a PDF part (a restricted interpreter that cannot touch
  your files) and ASCII **DXF** drawings open as editable shapes. Animated GIF, APNG and WebP open
  with one layer per frame; JPEG XL opens and saves.
- PNG (also indexed), JPEG, WebP, AVIF (write only), TIFF (8, 16, 32-bit and CMYK), EXR and HDR.
- **Video and animation** (File > Render Queue, or Render in the timeline): PNG, TIFF and EXR
  sequences, animated GIF, APNG and WebP, ProRes 4444 with alpha, and AV1 in MP4, WebM or Matroska
  (alpha in WebM and Matroska is carried as a second stream that few players show yet). Timeline
  sound (WAV, FLAC, Ogg Vorbis, MP3) is mixed into the file. H.264 and HEVC are never built in:
  they work only through the graphics card's own encoder or an `ffmpeg` you installed. See
  [docs/VIDEO_EXPORT.md](docs/VIDEO_EXPORT.md).
- An Export panel (Window > Export) with slices, presets (format, scale, suffix) and one-click export of
  everything; artboards export to separate files.

### Automation

**Agent API (MCP).** More than 300 named commands cover what the menus and tools do. Switch it on in
**Edit > Preferences > Agents**, then give an MCP client:

```json
{"mcpServers": {"norsevecpixel": {"command": "/path/to/norsevecpixel", "args": ["--mcp-stdio"]}}}
```

Every change an agent makes appears live on the canvas and is one undo step; permission groups,
allowed folders and confirmations for AI requests stay in your hands. The pictures in this file
were made that way (see [tools/readme-media.sh](tools/readme-media.sh)).

**Headless mode.** The same commands without a window, display or GPU:

```sh
norsevecpixel --mcp --allow-dir /work                 # MCP server on stdin/stdout
norsevecpixel --run steps.json --allow-dir /work      # a list of commands
norsevecpixel --render poster.nvp poster.pdf          # convert any document
```

**Scripts.** Window > Plugins > Scripts runs small JSON scripts (variables, loops, conditions and
any named command) as one undo step, with a Stop button and limits on time and memory. Scripts and
plugins may only use the command groups you tick.

**Plugins.** Sandboxed WebAssembly plugins add pixel filters, menu commands, file formats and AI
services; they have no direct file or network access. Plugin interface version 2 lets a command read
pixels, the selection and layer contents and answer with named commands, under permissions you
tick per plugin. AI-provider plugins can send requests only through
the program, and only to hosts you have allowed. A Rust SDK with examples is in [sdk/](sdk/).

**Macros and batch.** Record macros, share them as files and run them over a folder of pictures.

### Privacy and safety

- No telemetry and no account. The only network request the program makes on its own behalf is
  the update check, and only when you ask for it: **Help > Check for Updates…**, or **Check now**
  when a version more than 60 days old asks whether it may look (one request to api.github.com
  without any identifier; **Never check automatically** turns the question off). Updates are
  verified with a signature and installed only when you choose to
  ([docs/UPDATES.md](docs/UPDATES.md)).
- AI features (image generation, edits, background removal, picture descriptions) work with the
  service you choose and your own key, show exactly what will be sent, and send nothing until you
  confirm. Keys are kept in the system keyring.
- Risky file readers run in a separate, limited process, so a damaged or hostile file cannot take
  your open documents down with it ([docs/ISOLATION.md](docs/ISOLATION.md)). Crash-recovery copies
  and per-document autosave protect your work.
- Internal errors in file readers are caught and logged (the log is redacted and bounded, and
  Help > About can copy a crash report). This is done by a trimmed copy of Norse RustGuard, also
  by Norse Software.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/branding/norse-rustguard-logo-dark.svg">
  <img src="assets/branding/norse-rustguard-logo.svg" alt="Built with Norse RustGuard" height="24">
</picture>

## Status: alpha

**The 26.12 alphas are the first public releases. Expect rough edges.** The feature list is long and
most of it is covered by automated tests (including GPU output compared pixel by pixel with the
reference compositor), but much of it has seen little use with a real mouse, pen and real-world
files yet.

What is **checked**: automated tests cover the document model, file readers and writers (including
damaged and hostile files), the colour maths, the animation model and every renderer against the
reference compositor. The pictures and GIFs in this file are made by driving the real program in a
headless window session. What is **not**: the newest features (the Effects timeline, the render
queue, memes, data merge and the new import formats) have been driven with scripted input but have
had little use by people with a real mouse and pen, and none of the video files has been played in
many players.

Some measured numbers (release build, an NVIDIA RTX 5080, from the project's own notes; your machine
will differ): playback of a 1080p document with 100 layers composes a frame in about 3.3 ms, or
0.4 to 3 ms when only some layers move; the render queue composes and reads back about 2400 frames per second of
1080p on the card (about 190 as ProRes 4444, about 66 as GIF, 1160 as PNG files, about
10 as AV1 with the built-in encoder). Live filters cost 0.03 to 0.04 ms a pass at 1080p for the simple
kinds.

Known limits in this release:

- Linux only. Packaged as an AppImage for x86_64. The interface is in English; a Norwegian
  translation and a mirrored right-to-left layout exist as groundwork, so many strings are still
  English.
- Tested on NVIDIA and on software Vulkan (llvmpipe); AMD and Intel GPUs have not been tried.
- AV1 with alpha, the ProRes writer and sound playback have not been checked in other players or on
  other sound devices. Graphics-card video encoders have been tried on one card only.
- Animations have no expressions yet, and video clips cannot be placed as layers on the
  timeline (sound can). 3D layers are flat pictures in 3D space (one shade per layer, no shadows). Fresh PDF/EPS/DXF imports cover the common cases, not every feature of those formats.
- The meme share presets and sticker sizes are defaults from published rules that change; check
  them before you rely on them.
- PDF/X and PDF/A files follow our reading of the standards; they have not been validated by an
  independent checker yet.
- The RAW develop has been tested with generated DNG files; few real camera DNGs have been through
  it. Proprietary RAW formats show only their embedded preview.
- Graphics tablets work on Wayland compositors with the tablet protocol; X11 pen support, pad
  buttons and touch gestures exist but have not been tried on real hardware.
- Packaging: only the AppImage is built. Recipes for Flatpak, deb, rpm, Arch and Nix are in
  [packaging/](packaging/README.md) and pass a consistency check, but none has been built yet.
- File formats can change before 1.0; we aim to keep older `.nvp` files opening, but cannot promise it yet.

Bug reports and files that do not open are very welcome (see Contributing).

## Install

**AppImage.** Download `NorseVecpixel-26.12.4-alpha-x86_64.AppImage` and `SHA256SUMS` from the
[Releases](https://github.com/Norse-Software/NorseVecPixel/releases) page into one folder, then:

```sh
sha256sum -c --ignore-missing SHA256SUMS   # must print "NorseVecpixel-...AppImage: OK"
chmod +x NorseVecpixel-26.12.4-alpha-x86_64.AppImage
./NorseVecpixel-26.12.4-alpha-x86_64.AppImage
```

`sha256sum -c` compares the file you downloaded with the checksum published next to it, so a broken
or swapped download is caught before it runs. (The program's own update check also verifies the
Ed25519 signature on `SHA256SUMS`; see [docs/UPDATES.md](docs/UPDATES.md).)

**Requirements.** x86-64 Linux with glibc 2.35 or newer (Ubuntu 22.04 and newer, Debian 12 and
newer, current Fedora, Arch, openSUSE Tumbleweed; not openSUSE Leap 15, RHEL/Rocky/Alma 9 or
Slackware 15), fontconfig, and a GPU with a Vulkan driver (Mesa, or the vendor's driver). Mounting
the AppImage needs FUSE 2 (see below).

> **No FUSE 2? Troubleshooting**
>
> - *"dlopen(): error loading libfuse.so.2"* or *"AppImages require FUSE to run"*: install FUSE 2
>   (Debian/Ubuntu 22.04: `libfuse2`, Ubuntu 24.04 and Debian 13: `libfuse2t64`, Fedora: `fuse-libs`,
>   Arch: `fuse2`), or run without FUSE, which unpacks the AppImage at every start (slower start,
>   same program): `APPIMAGE_EXTRACT_AND_RUN=1 ./NorseVecpixel-*.AppImage` or
>   `./NorseVecpixel-*.AppImage --appimage-extract-and-run`. In containers and sandboxes without
>   `/dev/fuse` this is the only way.
> - *The window does not open, or the program says it found no Vulkan driver*: run
>   `./NorseVecpixel-*.AppImage --gpu-info` to list the GPUs Vulkan can see, and install the Vulkan
>   driver for your GPU (`mesa-vulkan-drivers` on Debian, Ubuntu and Fedora; `vulkan-radeon`,
>   `vulkan-intel` or `nvidia-utils` on Arch).
> - *Wayland or X11 trouble* (no window, wrong scaling, no drag and drop): choose the display
>   backend yourself with `NORSEVECPIXEL_BACKEND=x11` or `NORSEVECPIXEL_BACKEND=wayland`.
> - *Copying and pasting pictures* (not text) uses the desktop's clipboard tools: install
>   `wl-clipboard` on Wayland or `xclip` on X11. Text works without them.
> - *AI keys*: they are kept in the desktop's keyring (Secret Service: GNOME Keyring, KWallet);
>   without one they last for the session only.

**Desktop integration.** The AppImage runs as it is. To add the program to your desktop's
application menu and "Open with" lists, put the AppImage in a folder and run the install script
from a source checkout, naming that folder:

```sh
bash tools/integration/install.sh --releases ~/Applications   # the folder that holds the AppImage
```

It writes only for your user: a starter in `~/.local/bin` (it runs the newest AppImage in that
folder, and falls back to unpacking when FUSE 2 is missing), the desktop file, icons and the file
type definition under `$XDG_DATA_HOME` (`~/.local/share`). `tools/integration/uninstall.sh`
removes it again. `--dry-run` shows what would happen. `--make-default` also makes the program the
default application for pictures (PNG, JPEG, WebP, TIFF, SVG, SVGZ, PSD, EXR, HDR, ORA, KRA and
`.nvp`); those choices are written to `mimeapps.list` in `$XDG_CONFIG_HOME` (`~/.config`), where
`uninstall.sh` takes only its own entries out again.

**From source.** Install a recent stable Rust toolchain and the development packages listed in
[CONTRIBUTING.md](CONTRIBUTING.md), then:

```sh
cargo run --release              # build and start the program
cargo run --release -- --demo    # start with a small pre-painted document
cargo test --workspace           # unit tests and GPU-vs-CPU tests
cargo xtask appimage             # an AppImage for local use (needs appimagetool)
bash tools/podman/build-appimage.sh   # the release AppImage, built in an Ubuntu 22.04 container
```

## Documentation

- [Agent API commands](docs/API.md) and [headless mode](docs/HEADLESS.md)
- [Plugins](docs/PLUGINS.md) and the [plugin SDK](sdk/)
- [Video export, the render queue and timeline sound](docs/VIDEO_EXPORT.md)
- [Memes: template format, caption fit and looks](docs/MEMES.md)
- [Animation templates](docs/TEMPLATES.md)
- [Release notes for 26.12.4-alpha](docs/RELEASE_NOTES_26.12.4-alpha.md)
- [Translating the interface](docs/LOCALISATION.md)
- [Updates and versions](docs/UPDATES.md)
- [Process-isolated file readers](docs/ISOLATION.md)
- [Where the algorithms come from](docs/PROVENANCE.md)
- [Example documents](examples/README.md)
- [Icons](docs/ICONS.md) and [branding](docs/branding/README.md)

The program has a built-in help (F1 or **Help**), a command palette (Ctrl+K) and a short welcome
tour.

## Reporting problems and requesting features

- Found a bug? Open a [bug report](https://github.com/Norse-Software/NorseVecPixel/issues/new/choose).
  In the program, **Help > Report a Problem…** shows a report with the version, system and graphics
  card that you can read, edit and copy into the issue. Nothing is sent from the program, and the
  report never holds file names, folders or your documents.
- Missing something? **Help > Request a Feature…** does the same for a
  [feature request](https://github.com/Norse-Software/NorseVecPixel/issues/new/choose); questions and
  early ideas are welcome in the [Discussions](https://github.com/Norse-Software/NorseVecPixel/discussions).
- Security problems never go into a public issue: see [SECURITY.md](SECURITY.md).

## Contributing, security and licence

- Contributions are welcome: read [CONTRIBUTING.md](CONTRIBUTING.md) and the
  [code of conduct](CODE_OF_CONDUCT.md). Please do not copy code from copyleft projects.
- Report security problems privately as described in [SECURITY.md](SECURITY.md).
- Licence: [MIT](LICENSE), copyright Norse Software. The licences of the libraries it is built
  from are in [docs/THIRD_PARTY_LICENSES.md](docs/THIRD_PARTY_LICENSES.md) and, with their full
  texts, in [assets/THIRD_PARTY_NOTICES.txt](assets/THIRD_PARTY_NOTICES.txt) (also under
  **Help > About > Licences**). The interface font is Noto Sans (SIL Open Font Licence). One
  exception to "permissive only": the window library compiles bindings generated from one
  LGPL-2.1-or-later KDE Wayland protocol description; see the exception section of
  [docs/THIRD_PARTY_LICENSES.md](docs/THIRD_PARTY_LICENSES.md).

## Versioning

Versions are `YEAR.MONTH.N` with an optional tag: `26.12.4-alpha` is the fourth release of
December 2026, an alpha. Releases are tagged `v26.12.4-alpha`. The version is set in one place,
`Cargo.toml`.
