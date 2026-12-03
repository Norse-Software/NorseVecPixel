# Export and slices

## Quick export

File > Export asks for a file name, then opens the **Export** window. The plain choices come first:

- **Quick presets.** *YouTube Thumbnail* picks JPEG at 1280 x 720 and searches the highest quality that stays under YouTube's 2 MB limit; the line under the presets says what it found (and warns when the canvas is not 16:9, because the picture is then stretched). *Web (small file)* makes the long side at most 1920 pixels: JPEG at quality 80, or WebP when the picture has transparent parts. *Original / Print* writes the full canvas without loss: PNG (TIFF for CMYK documents), 16 bits when the document has them.
- **Format** with a line on what each one is best for. JPEG: photos, YouTube thumbnails and small files, no transparency. PNG: graphics with sharp edges, text or a transparent background (larger files). WebP: smaller than PNG, keeps transparency (saved without loss). TIFF: print and archiving. PDF: documents and print, sharp text and shapes. SVG: logos and icons that stay sharp at any size. OpenEXR and Radiance HDR: 32-bit floating point.
- **Size** in pixels (keep the ratio or not) or as a **Scale** in percent. Smaller pictures make smaller files.
- **Quality** (JPEG): higher keeps more detail, lower makes a smaller file.
- **Transparency / Background**: formats with transparency keep it unless you switch it off; JPEG and Radiance HDR always put see-through parts on the background colour.

The card on the right shows the picture, its size in pixels and the **estimated file size**, which updates as you change the format, the size or the quality. For pictures up to about one megapixel the program writes the real file in the background and measures it, so the number is exact. Bigger pictures are estimated from 128 x 128 samples spread over the picture (within a few percent on the test pictures; a picture whose detail sits between the samples can be off by more). Very large canvases are estimated from a reduced copy (the card says so). PDF and SVG sizes depend on their text, shapes and pictures and are not estimated. Sizes are counted in decimal units (1 MB = 1,000,000 bytes), as upload limits are.

The **Advanced** section (closed at first) holds the technical choices: colour profile, colour mode (RGB, greyscale, CMYK for TIFF), 16-bit and 32-bit samples, indexed colour (PNG), the PDF standard, colour, output profile, picture resolution and preflight, and the SVG options (embedded pictures, decimals, hidden layers). PSD and OpenRaster files keep their layers and are written without this window.

The window only sets up this one file; the presets of the Export persona below are separate.

## Artboards

Artboards are pages inside one document. File > Export Artboards saves each as its own picture (PNG, JPEG, WebP or TIFF, scaled by the Scale of the Export window). Export PDF writes each page as a PDF page with live text and shapes, with bleed and crop marks if asked.

## Slices and presets

In the **Export** persona the Slice tool draws rectangles on the canvas. The Export panel holds presets (format, scale, quality, suffix) and applies them to slices, pages, the whole picture or chosen layers. Scales above 1x are drawn sharp from the vector data.

File names come from a template with the document, slice and preset names.

## Printing

File > Print sends a PDF to a CUPS printer with copies, page range, paper size and scaling.

See [files and formats](topic:files-and-formats).
