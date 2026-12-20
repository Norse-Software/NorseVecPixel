# Norse Vecpixel 26.12.4-alpha: release notes

This is an alpha. It is the largest step since the first public alpha, 26.11.1-alpha. The lists
below say what you can use now, what is known to be rough, and what has not been tried by a person.

## What is new

### Since the last notes

- The desktop entry and AppStream name are now **VecPixel**.
- iPhone ProRAW (DNG) files develop at the right brightness: the file's own tone map (ProfileGainTableMap) is read. Develop starts such files with noise reduction on and gentler sharpening, and opening a DNG no longer shows the New Document window first.

### The Effects persona (motion graphics)

- A fourth persona with a timeline along the bottom: a ruler with a work area and playhead, one row
  per layer, stopwatches and key diamonds, auto-key, familiar keys (Space, `,` `.`, `J` `K`, `P` `S`
  `R` `T` `A`, `F9`). Edits at the playhead become keys; moving the playhead is not an undo step.
- A graph editor (value and speed), a library of named eases (back, spring, bounce and more),
  curved motion paths with handles on the canvas, auto-orient.
- Shape animation (trim paths, repeaters, path morph), animated masks and track mattes, per-letter
  text animators, frame-by-frame cels with onion skin, layer time (speed, reverse, loop, freeze,
  remap), precomp clips and markers.
- 3D layers, cameras (with depth of field), four kinds of lights and motion blur.
- 15 built-in animation templates and a template gallery, ten example animations
  (`examples/effects`), File > Open Example.
- An effects library: transitions, generators, keys, distortions and a particle emitter.
- A render queue and video export: PNG, TIFF and EXR sequences, animated GIF, APNG and WebP,
  ProRes 4444 with alpha, AV1 in MP4, WebM and Matroska. Timeline sound (WAV, FLAC, Ogg Vorbis,
  MP3) is mixed into the file. H.264 and HEVC only through your graphics card's encoder or an
  `ffmpeg` you installed.
- RAM preview as a rolling window, playback that skips frames instead of slowing down.
- Lottie JSON export and import, animated SVG export.
- 15 help topics for the persona.

### Memes and stickers

Meme templates (14 layouts), captions that shrink to fit, seven caption looks with bundled display
fonts, a Meme window, sticker outlines, share presets with a file size search, Copy Meme and deep
fry.

### Photo, colour and documents

- Merge Pictures: HDR, focus stack, image stack, panorama, auto-align.
- Scene colour for 32-bit documents: working spaces, view transforms, colour transform filter.
- Import: PDF (editable), EPS, PostScript, `.ai` without a PDF part, ASCII DXF, layered .kra files, .xcf
  files, animated GIF, APNG and WebP, JPEG XL. Export: AVIF, JPEG XL, animated formats.
- Data merge, document variables, preflight, printer sheets and Package for layout work; table
  styles, sorting and formulas.
- Print PDF: CMYK and grey output, PDF/X-1a, PDF/X-4, PDF/A-2b mechanics, spot colours, overprint.

### Automation and interface

- Scripts (JSON, with variables, loops and conditions) and plugin interface version 2 with
  permissions you tick per plugin.
- Interface localisation groundwork (Norwegian Bokmal, a mirrored right-to-left layout).
- Pen pressure curves, tablet pad jobs, touch gestures, X11 pen support.
- Faster compositing with many layers, sharper text, tables and frames when scaled, equal-spacing
  snapping, recovery copies when the graphics device is lost.
- Packaging recipes for Flatpak, deb, rpm, Arch and Nix (not built).

## Known limits

- Linux only, AppImage for x86_64. Tested on NVIDIA and on software Vulkan; AMD and Intel GPUs have
  not been tried.
- No expressions or modifiers in animations yet; video clips cannot be placed as layers (sound can).
- 3D layers are flat pictures in 3D space: one shade per layer, no shadows, hit tests and the Move
  tool frame use the 2D transform.
- A cylindrical panorama of pictures that only slide sideways collapses to about one picture wide.
- Local AI models are not a goal (AI uses your own keys through services and MCP).
- Meme share presets and sticker sizes are defaults that you should check against current rules.
- PDF/X and PDF/A files follow our reading of the standards; no independent validator was run.
- Many features were checked by tests and scripted input only; the list below names what was not
  looked at by a person.

## Not verified

- Real mouse, pen and touch use of the newest features (timeline drags, graph handles, camera and
  3D handles, template gallery previews, render queue window, Scripts window, Meme window).
- Playback of rendered files in other players: AV1 with alpha, ProRes 4444, WebM, animated WebP.
  Lottie and animated SVG in other players and browsers.
- Sound playback on real devices (the playback feature is off by default).
- Any `.xcf`, `.kra` with float or CMYK data, EPS, `.ai` and DXF file made by another program;
  real camera DNG files; real photographs for Merge Pictures.
- Other GPUs, other distributions, the Flatpak, deb, rpm, Arch and Nix recipes, the AppImage on
  systems other than the build machine.
- The look of the examples and templates as judged by people; translations by a native speaker.
