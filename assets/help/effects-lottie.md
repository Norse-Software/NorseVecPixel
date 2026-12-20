# Effects: Lottie and animated SVG

Two vector formats keep an animation sharp and small: Lottie JSON (played by web and mobile libraries) and SVG with animation rules (played by browsers).

## Export Lottie

File > Export Lottie... writes the work area as a Lottie file. These are written natively: shape layers with paths, solid and gradient fills and strokes, dashes, trim and repeater, shape keys, animated colours and widths, transforms with keys, opacity, visibility (as in and out points), masks, track mattes, groups as precompositions, solid layers, pictures (embedded as PNG) and text (as shapes). Springs, bounces and back eases are baked into a key per frame. Things Lottie cannot hold, such as live filters, 3D layers and blend modes outside a small set, are left out and listed in a note after the export.

## Import Lottie

File > Import Lottie... opens a Lottie file as an animated document: shapes, rectangles, ellipses and stars, their fills and strokes, transforms, parenting, precompositions and text become ordinary layers with keys. Pictures must be embedded; links to files are not followed. Files that are too big or too deeply nested are refused (at most 4000 layers and 64 MB).

## Animated SVG

In the SVG export window switch on **Animate (CSS)**. The document is written at the start of the work area, with one wrapper group per animated property (position, rotation, skew, scale, anchor, opacity, visibility) and a CSS `@keyframes` rule for each. Eases become `cubic-bezier` curves and holds become steps; springs and curved paths get a keyframe per frame. Other animated settings are written at their start values, with a note.

## Which one?

- Use **Lottie** for apps and web pages that already load a Lottie player.
- Use **animated SVG** for a plain web page without scripts.
- Use **video or GIF** for everything else, see [render queue](topic:effects-render).

## Checking the result

Export, then open the file in the player you will use. The program checks its own files against its own drawing (round trips of the built-in templates differ by about a tenth of a level), but players differ in small details.
