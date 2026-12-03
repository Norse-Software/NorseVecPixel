# Pixel art and indexed colour

## The Palette panel

Open it from Window > Palette. A document can hold a palette of up to 256 colours. Click a swatch to paint with it. Add the current paint colour, replace or remove the selected entry, or move it left and right. Every change is one undo step.

A palette comes from:

- a **built-in** list (Black and white, Grey 4, Grey 16, RGBI 16, Dusk 16, Web 216, RGB 3-3-2),
- **From the picture** or **From the layer**: the program cuts the colours that best stand for the pixels (median cut). The same picture always gives the same palette,
- a file: **Open palette** reads a text list of hex colours (`#rrggbb`, one per line, `;` starts a comment) or a PNG strip with one colour per pixel. **Save palette** writes either form.

An entry with alpha below 255 is kept; an entry with alpha 0 is the transparent colour of an indexed PNG.

## Quantise

**Quantise layer** and **Quantise document** change the pixels for good so that they use only palette colours. If the document has no palette yet, one is cut from the same pixels first. Choose how rounding is spread:

- **None** takes the nearest colour,
- **Floyd-Steinberg** spreads the rounding error to the neighbours,
- **Ordered (Bayer)** uses a fixed 2x2, 4x4 or 8x8 pattern, which stays steady between frames and compresses well.

Strength 0 is the same as no dithering. A layer is changed only inside the selection. To keep the original, duplicate the layer first or use Edit > Undo.

## Pixel-perfect strokes

Switch on **Pixel perfect** in the Brush or Eraser options bar (or in the Palette panel). The stroke then paints on whole pixels, one pixel at a time, and leaves out the inner corner of an L-shaped turn, so a hand-drawn line is one pixel thick everywhere. Use a hard brush of size 1.

## Whole-pixel zoom

At 340 % some pixels are three screen pixels wide and some four, which looks uneven. View > Zoom to Whole Pixels (or **Snap zoom** in the Palette panel) goes to the nearest even scale: 100 %, 200 %, 300 % and so on, or 50 %, 33 % below 100 %.

## Indexed PNG export

File > Export to a `.png` with the indexed option writes an 8-bit palette file (1, 2, 4 or 8 bits per pixel, depending on the number of colours) with a transparency table when the palette has alpha. It uses the document palette, or cuts one from the picture. Agents do the same through `file_export` with `indexed: true`.

See also [brushes and retouching](topic:brushes) and [files and formats](topic:files-and-formats).
