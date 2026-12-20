# Keyboard shortcuts

Edit > Keyboard Shortcuts lists every action that can have a key. Click a key, press the new combination (`Esc` cancels). A key belongs to one action: taking it removes it from the previous owner, and the window says so.

## Standard keys

- Tools: `V` Move, `C` Crop, `M` Marquee, `L` Lasso, `W` Wand, `B` Brush, `E` Eraser, `S` Clone, `G` Fill, `U` Shape, `P` Pen, `A` Node, `N` Pencil, `T` Text, `I` Eyedropper, `H` Hand, `O` Artboard, `K` Slice, `F` Text Frame.
- `Ctrl+K` command palette, `F1` help for the current tool.
- `Ctrl+Z` / `Ctrl+Shift+Z` undo and redo, `Ctrl+J` duplicate layer, `Ctrl+G` group, `Ctrl+E` merge down, `Ctrl+I` invert the layer mask (while typing text it stays italic).
- `Ctrl+0` fit, `Ctrl+1` actual size, `Tab` hides all panels.
- `Ctrl+Shift+;` turns snapping on or off (also the magnet button of the options bar).
- `Ctrl+Left` / `Ctrl+Right` turn the view 15 degrees, `Ctrl+Up` is Reset Canvas Rotation.

## Turning the view while you draw

Hold `R` (or `Shift+Space`) and drag on the canvas with the mouse or pen: the view turns about the middle of the canvas, like a sheet of paper, and nothing is drawn while you do it. Let go of the key and the tool you were using is back. Hold `Shift` (with `R`) or `Ctrl` to turn in 15 degree steps. A short press of `R` without dragging still picks the Quick Selection tool (when the key is let go). While the view is turned the status bar shows the angle (for example 42°); click it to turn the view back to 0.

## Straight lines with Shift

With the **Brush**, **Eraser** or **Pencil**, draw or click once, then hold `Shift` and click somewhere else: a straight line is drawn from where the last stroke ended to the click. While `Shift` is held the line to come is shown from that end to the pointer. Hold `Shift+Ctrl` to keep the line to 15 degree steps (straight across, straight up and down, 45 degrees, ...). Each line is one undo step and the next `Shift`+click goes on from its end, so a row of clicks draws a straight-edged path. Dragging after the `Shift`+click goes on drawing freehand from there. With the Brush and Eraser the line continues the last stroke on the same layer (or mask); with the Pencil it becomes a straight vector path.

## Saving a set

The window has **Export set** and **Import set** buttons. An exported file lists only the keys that differ from the standard, so it can be shared or kept as a backup. Importing replaces your current keys. Copy, Cut, Paste and Delete keep fixed keys.

Agents can do the same with `shortcuts_export` and `shortcuts_import` (see [agent API](topic:agent-api)).
