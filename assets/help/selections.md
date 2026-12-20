# Selections

A selection limits where brushes, fills, filters and clears act.

The Fill tool (`G`) fills the area of similar colour where you click with the brush colour. On a pixel layer it looks at that layer. With a shape, text, table, picture frame, group or nothing selected, it looks at the picture as you see it (all layers) and fills on a new pixel layer right above the selected one; the new layer and the fill are one undo step. Tolerance and Contiguous are the Magic Wand's.

## Making one

- **Marquee** (rectangle or ellipse), **Lasso** and **Magic Wand** (flood select) are in the Pixel persona.
- Hold `Shift` to add, `Alt` to subtract, `Shift+Alt` to intersect.
- **Quick Selection** (`R`): paint over what you want and the selection grows to the edges around your stroke. Keep painting to add more; hold `Alt` (or press Subtract) to paint away what should not be selected. Each stroke is one undo step. *Sample all layers* looks at the whole picture instead of the selected layer; *Auto-enhance* refines the edge afterwards. The outline follows while you drag (worked out on a smaller copy); the exact one arrives a moment after you let go.
- Edit > Select All (`Ctrl+A`), Deselect (`Ctrl+D`: drops the pixel selection and deselects the layers and nodes; in the Pixel persona a pixel selection is dropped on its own first, so the layer you paint on stays, and the next `Ctrl+D` deselects it), Invert (`Ctrl+Shift+I`).
- `Esc` works in two steps: in any tool but Move (a path being drawn, a crop, text being typed, the Eyedropper, a pick from the Colour panel) the first `Esc` ends what is going on and gives you the Move tool; with the Move tool the next `Esc` deselects everything, as `Ctrl+D` does. A click on empty canvas with the Move tool, or on the empty part of the Layers panel, deselects too.
- Colour Range and Select by Tone pick by colour or brightness over the picture or one layer. Selection from > Layer Opacity, Layer Mask or Shape Outline.

## Changing one

Feather, Grow, Shrink, Border and Refine Edge (smooth, feather, contrast, shift) are in the Edit menu. Transform Selection moves or scales just the outline. [Select and Mask](topic:select-and-mask) (`Ctrl+Alt+R`) refines the edge against the picture, for hair and soft edges, with a live preview.

## Quick mask

Press `Q` to paint the selection with a brush: painted areas show in red. Press `Q` again and the painted result becomes the selection.

**Closed loops fill.** Draw round an area and end back where you started: the inside is filled too, so you can outline a shape instead of colouring it in. While you draw, a ring at the start shows where to end, and once letting go would fill it, the loop is shown dashed. An Eraser loop clears its inside. Dabs, short strokes and scribbles never fill: the stroke must be long and enclose a clear area (judged on screen, so it feels the same at every zoom). Pen pressure and symmetry work as for painting; with symmetry on, every copy of the loop is filled. Switch it off with *Fill closed loops* in the options bar.

**Undo in quick mask** takes back the last stroke, with what its loop filled; when no stroke is left, Undo ends quick mask mode. Leaving quick mask makes the painted result one undo step.

## Keeping a selection

Save Selection stores it as a channel (Channels panel); Load Selection brings it back. Make Shape from Selection traces the outline into an editable shape.

## Using one

Fill Selection (`Alt+Backspace`), clear (`Delete`), copy, add a mask from the selection, or crop to it (Document > Crop to Selection). See [layers and masks](topic:layers-and-masks).
