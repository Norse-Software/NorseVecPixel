# Colour and Lab

## Working space

Documents are always sRGB. Pictures with another embedded profile are converted when opened. Bit depth is a property of the document: 8, 16 or 32-bit floating point (Document > Bits per Channel). 32-bit documents keep values above white; the status bar then shows an exposure box for viewing only.

## Neutral surround

Colour decisions are best made on a neutral surround: the area round the page is a neutral grey in every colour pack (Frost, Navy, Rose), dark and light, so the interface colours do not bias what you see in your picture.

## Colour mode

Document > Colour Mode picks the output intent: RGB, Grey, CMYK with an ICC profile, or Lab. The pixels stay RGB; the view and the export follow the mode. No CMYK profile comes with the program: choose a `.icc` file of your printer or press. Lab shows the picture as it is (Lab holds all of sRGB) and makes the Colour panel use Lab sliders; a Lab document is exported as RGB. View > Proof Colours simulates a device and Gamut Warning marks colours it cannot reproduce. A monitor profile can be applied to the view. The same window has **Blend colours in** (sRGB or linear light), see [Layers and masks](topic:layers-and-masks).

## Panels

The Colour panel has a wheel, sliders in HSL, HSV, RGB and CMYK, hex, and Lab and LCh fields with a Delta E readout against a reference colour. Lab values outside sRGB are marked. Swatches keeps palettes and recent colours.

## Colour buttons and codes

Every colour in the program (text, shapes, layer effects such as Outer Glow or Drop Shadow, live filters, adjustments, fill layers) has the same colour button: a click opens the full picker with the wheel, boxes, sliders, tints, opacity where it applies, recent colours, your swatches and a palette, and an always shown `#RRGGBB` field. The change shows on the canvas while you pick and becomes one undo step when the picker closes, when you press `Enter` in the code field or click a swatch.

Clicking a code field selects its code, so typing replaces it. A pasted colour code (`#RRGGBB`, `RRGGBB` or `#RGB`, also inside other text such as `color: #12ab34;`) always replaces the whole old code, wherever the caret was.

Right-click any text field (also a code field and a number being typed) for **Cut**, **Copy**, **Paste** and **Select All**. Paste takes the same clipboard as `Ctrl+V`.

## Picking

The Eyedropper averages a square of pixels in linear light and can read the whole picture or one layer. Shift+click stores the colour in the Swatches. The dropper button of the Colour panel picks one colour for the panel's fill or stroke (the selected shapes get it as one undo step) and then gives the tool you had back; Esc cancels it and gives you the Move tool.

## Adjustments

Adjustment layers include levels, curves, hue, colour balance, gradient map, channel mixer, selective colour and look-up tables (`.cube`). They work on displayed values; Exposure on a 32-bit document may exceed white.

See [files and formats](topic:files-and-formats) for profiles on export.
