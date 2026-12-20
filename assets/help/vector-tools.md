# Vector tools

Shapes stay sharp at any zoom because they are redrawn from their paths.

## Selecting and moving in the Vector persona

The Move tool (`V`) picks paths, text, tables and picture frames here (*Vector* in the options bar), so a pixel layer under your paths (a sketch, a background) is never grabbed by accident; choose *All* to pick pixel layers too, or select them in the Layers panel or the Pixel persona.

- A click picks the thing under the pointer; thin lines without a fill can be picked a few points beside their line. A click on empty canvas deselects.
- A drag on something you hit (or on what is selected) moves it.
- A drag where nothing is hit draws a selection band that picks the paths it touches; `Shift` + drag always draws a band and adds to the selection.

## Drawing

- **Shape** (`U`): rectangle, rounded rectangle, ellipse, polygon, star, line. `Shift` keeps proportions, `Alt` draws from the centre.
- **Pen** (`P`): click for a corner, drag for a curve, click the first point to close, `Enter` to finish.
- **Pencil** (`N`): freehand, smoothed into curves.

## Editing

**Node** (`A`) moves points and handles. Double-click an outline to add a point, `Delete` removes one. `Shift` selects several nodes. The options bar joins, breaks, makes corners smooth, reverses, simplifies and offsets paths. **Corner** rounds corners.

**Hiding the outline of one segment.** Select two neighbouring nodes and press **Hide stroke on segment** in the options bar, or right-click a segment and choose it from the menu. The path stays one closed shape with its fill and all its nodes: only the outline of that segment is left out, and the visible parts end with the outline's own cap. While the shape is selected with the Node tool a hidden segment shows as a faint dashed guide (never in the picture or an export). Press **Show stroke on segment** to bring it back. Moving nodes keeps the setting; Simplify, Offset and combining shapes make new paths with the whole outline shown. Dashes, brushes and width profiles start again on each visible part, and an arrowhead is only drawn where the end segment shows its line. SVG and PDF exports write the fill and the visible parts as separate paths, so they look the same. **Shape Builder** merges overlapping pieces by dragging across them.

## Cutting, blending and repeating

**Knife** (`X`): drag a line across shapes to cut them into separate shapes (curves stay curves; `Shift` keeps 15 degree steps). It cuts the selected shapes, or every shape the line crosses when nothing is selected. **Scissors** (`J`): click on an outline to split the path there; a closed path is opened, an open path becomes two shapes. Vector > Blend makes shapes in between two selected shapes (the colours are mixed) and Vector > Repeat makes copies of a shape in a line, round a centre, on a grid or along another shape. All of these replace the originals and are one undo step each.

## Arranging objects along a path

Draw a path (any shape: a star from the Shape tool, a curve from the Pen or Pencil), select the objects to arrange (shapes, text, pictures or groups) and the path, then choose Vector > Arrange Along Path. The window shows the result on the canvas before anything changes; the path is drawn in magenta with a dot at each place.

- **Path or area**: a *Shape layer* (a shape, a compound shape with holes, or a group of shapes: every visible shape in the group counts) or the *Pixel selection*: select an area with the marquee, lasso or wand, select the objects in the Layers panel and fill the area without drawing a shape first. The window starts with the pixel selection when there is one and no selected shape stands out as the path.
- **Along the path**: *Even* spreads exactly the selected objects over the whole length (an open path gets one at each end); *Fixed* puts them a given distance apart (middle to middle). With *Repeat objects until the path is full* the objects are used again (as copies) until the path is full. *Start* moves the first object along the path; *Only part of the path* with *End* uses only that range (on a closed path the range may run past the start point). *Reverse direction* walks it the other way, *Turn with the path* turns each object to the direction of the path, and *Keep upright* turns objects that would stand upside down (the underside of a circle) half round. *Size at start* and *Size at end* make the objects grow or shrink along the range.
- **Fill the shape**: spreads the objects inside a closed path or area, keeping holes empty (the same seed always gives the same result). *Edge*: *Keep inside* keeps every object wholly inside, *Allow overhang* only keeps its middle inside; *Margin* keeps that many pixels free along the outline. *Fixed gap* sets the room between neighbours instead of filling the whole area, and with *Repeat objects until the area is full* the objects are used again (as copies) until the area is full. *No overlap* pushes apart objects that still overlap. The status line warns when the objects are too large for the area.
- *Space by object size* leaves room for each object's own size: along a path the spacing becomes the gap between the objects' edges, inside a shape large and small objects neither overlap nor leave holes. (With *Fit to spacing* all objects get the same size, so it has no effect.)
- *Extra turn* and *Random turn* turn the objects more; *Order* decides which object goes first (layer order, the order you selected them in, by name, by colour or random); *Fit to spacing* sizes each object to the distance between neighbours, *Scale* sizes them all, *Random size* gives each a random size between the two percentages (seeded); *Copy instead of move* leaves the originals; *Afterwards* keeps, hides or deletes the path.
- While the preview shows, the Move tool's frame is hidden (it would show where the objects are in the document, not in the preview).
- **Apply** makes it one undo step; **Cancel** (or closing the window) changes nothing.

Which layer is the path: a selected shape whose name (without its number) differs from all the others, preferably the active layer (the one you Ctrl+clicked last), else the largest selected shape. *Use active layer* in the window picks another one; *Use the selection* takes the objects selected now.

To pick hundreds of look-alike objects, select one and use Layer > Select Similar Layers: *Same Name (without number)* ("Arch white 12" finds every "Arch white ..."), *Same First Word* ("Arch white 12" also finds "Arch cyan 4"), *Same Fill Colour* or *Same Kind*. Then Ctrl+click the path in the Layers panel to add it. The find box of the Layers panel can also select every layer whose name contains a word.

## Combining

Select two or more shapes: Layer > Combine Shapes (union, subtract, intersect, exclude) or Pathfinder. Contour makes offset copies. Text can be turned into shapes (Layer > Convert Text to Shape).

## Look

The Shape, Stroke and Appearance panels set fills (solid, linear or radial gradients, patterns), strokes (solid, linear or radial gradients, patterns; width, caps, joins, dashes, brushes) and several fills or strokes per shape. Snapping to guides, grid, other layers and the canvas helps alignment: the magnet button near the start of the options bar turns it on and off (`Ctrl+Shift+;`), its arrow or a right-click picks what it snaps to (whole pixels, grid, guides, other layers, page edges), and the same switches are in View > Snapping. Hold `Alt` while dragging (also nodes with the Node tool) to skip snapping for that drag. With **To equal spacing** on (View > Snapping), layers dragged with the Move tool also stop where the gap to the neighbours on both sides is the same, or where they repeat the gap of a row next to them; magenta measure lines show the gaps and their size in pixels. Only neighbours that overlap the dragged layers across the direction of the gap count, and with artboards only those on the same artboard. Outline Mode and Pixel Preview are in the View menu.

SVG files open as editable shape layers. See [files and formats](topic:files-and-formats).

**SVG and effects.** Saving as SVG writes live filter layers (Gaussian blur, colour overlay, outer glow, drop shadow, inner shadow/glow) and the matching layer effects, including stroke, gradient overlay, satin and bevel, as real SVG `<filter>` elements (a stroke has square instead of round corners; a filter with a gradient overlay cuts glows left of or above the canvas); anything else (for example pattern overlays, other filters, adjustments) is left out and listed in the notes. When you open an SVG, plain groups stay groups, a blur is a live blur layer, a drop shadow a layer effect, and the usual glow filters (blurred copy merged under the shape) become an outer glow when all shapes in the group have one colour; other filters are drawn as a picture with a note.
