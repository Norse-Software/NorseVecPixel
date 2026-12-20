# Layers and masks

The Layers panel shows the stack, top first. A click anywhere on a row selects it, `Ctrl+click` adds to the selection and `Shift+click` selects a range. Drag a row to reorder: while you drag, a line with a dot shows where the layer will land (an outline when it goes inside a group); let go and it moves there. Dragging a row of a larger selection moves every selected layer together, in their order, as one undo step. A click on the empty part of the list, below the rows, deselects everything.

The buttons at the bottom of the panel make a new pixel layer (right-click for a vector layer or a group), a new group (with two or more layers selected they go into it, as `Ctrl+G`; otherwise it is empty), duplicate, move up and down, add an adjustment, a live filter or a mask, delete, and find layers by name or colour tag.

Filters, adjustments and layer styles that act on one layer only (made with that layer selected) are listed under it, indented, with a line to it. The layer then has an `fx` mark and a small arrow that folds them away; its eye shows or hides it together with its effects, and dragging it takes them along. Drag a filter or adjustment onto a layer that already has filters or adjustments of its own to add it to them. Filters and adjustments that act on everything below them stay rows of their own.

A text layer is named after the start of its text, and the name follows the text as you type, until you rename the layer yourself.

To rename a layer or group, double-click its name, press `F2`, use Layer > Rename Layer…, the right-click menu or the command palette (`Ctrl+K`, "rename"). The name is selected, so typing replaces it; `Enter` or a click elsewhere keeps it, `Esc` keeps the old name.

Right-click a row (or, with the Move tool, a layer on the canvas) for the layer menu: Rename, Duplicate, Delete, Group and Ungroup, Arrange (Bring to Front, Bring Forward, Send Backward, Send to Back), Hide or Show, Lock or Unlock, Create or Release Clipping Mask, Merge Down, Merge Selected and Rasterise. A right click on a row that is not selected selects it first; on a row of a larger selection the menu acts on all of it. Items that cannot be used are greyed out and say why when you rest the pointer on them.

## Kinds of layers

- **Pixel** layers hold painted pixels. **Groups** hold other layers and are isolated.
- **Shape**, **text**, **table** and **picture frame** layers stay editable until you rasterise them (Layer menu).
- **Adjustment** and **live filter** layers change what is below them and can be edited later. With one ordinary layer selected, a new adjustment is placed in a group with that layer so it affects only that layer. With a selection, the new adjustment or filter gets the selection as its mask (it changes only the selected part) and the selection is dropped; one Undo removes the layer and brings the selection back. Macros record the adjustment itself, not the selection.
- **Shadows / Highlights** (an adjustment) lifts or darkens the dark and the light parts separately; *Tonal width* sets how far into the tones each reaches. A colour counts as light by the middle of its brightness and its brightest channel, so strong bright colours (neon pink, cyan, pure red) are reached by *Highlights* too, not only white and pale ones; mid grey stays as it is.
- **Cutout** (a live filter, or Pixel > Filters to apply it for good) turns the picture into flat pieces of coloured paper. *Number of levels* sets how many brightness bands there are, *Edge simplicity* makes the pieces bigger and their outlines smoother, *Edge fidelity* makes the outlines follow the picture more closely. Each pixel only looks at its neighbourhood, so a piece's colour can change slightly across a large picture.
- **Lens Flare** (a live filter) adds the light of a bright point as a camera lens spreads it: a hot core and glow, a halo ring, rays from the aperture blades, a streak and "ghosts" (reflections shaped like the aperture) on the line from the light through the middle of the picture. Pick a *Style* (Classic, Anamorphic streak, Star burst, Soft sun, Ghost chain, Rainbow halo) for a starting look, then change brightness, size, light colour, ghosts, blades, streak and colour fringes; *Ring strength* fades the halo ring (0 = no ring at all) and *Ring size* makes it smaller or larger; *Seed* (or *Shuffle*) gives the ghosts new places and colours. With the Move tool and the flare layer selected, drag the round handle to move the light (it may lie outside the canvas); the line shows where the ghosts fall. The light is laid on like a screen, so nothing passes white; in a 32-bit document it is added and the core may be brighter than white. On an empty layer the light makes its own transparency, so the flare can sit above everything.
- **Sticker Outline** (a live filter) puts a solid border round the shape of the layers below it, the way a die-cut sticker has a white edge: every pixel whose alpha is at least one half counts as the shape, and the border reaches *Border width* pixels from it (up to 256) in the *Border colour*. A second ring, the *Cut line*, can lie beyond the border in its own colour. Round corners follow the shape (an offset of it); *Hard corners* make square ones. The border is laid behind the picture and its edge is one pixel soft. Cut the subject out first (a mask, Quick Selection, or a background removal), and make room for the border on the canvas: the meme_sticker command puts the outline on a layer and cuts the canvas to the sticker plus a margin of transparent pixels.
- **Fill** layers cover the canvas with a colour, gradient or pattern.
- **Smart objects** keep a picture or a whole document inside a layer.

## Blending

Each layer has opacity, a blend mode, a fill opacity and "blend if" ranges (Layer > Blend Options). *Create Clipping Mask* makes a layer show only where the layer below has pixels. Layer > Layer Effects adds glow, shadow, stroke, bevel, satin and overlays.

**Blend colours in: sRGB or linear light.** Document > Colour Mode sets how this document mixes layers. *sRGB (like most programs)* mixes opacity, masks, blend modes, blurs, layer effects and fill layers on the sRGB values you see, as web browsers, SVG and PDF viewers and most editors do: 50 % black over white is mid grey (code 128), and exported SVG and PDF files look like the canvas. *Linear light* mixes in light the physically correct way: blurs and glows look like light through a lens, and 50 % black over white looks lighter (code 188). New 8-bit and 16-bit documents, and pictures you open, start with sRGB; documents saved before this setting existed keep linear light, so they look as they did. 32-bit documents always blend in linear light. The switch is one undo step and is saved in the .nvp file.

## Masks

A mask hides parts of a layer without erasing them. Add one from the Layers panel or from Pixel > New Mask: reveal all, hide all, or from the current selection. Paint on the mask with white (show) and black (hide); `\` shows the mask itself. *Invert Mask* (`Ctrl+I`) swaps what it shows and hides. *Apply Mask* bakes it into the pixels.

## Handy commands

`Ctrl+J` duplicates, `Ctrl+G` groups, `Ctrl+E` merges down. Layer comps remember visibility and position of layers for several designs in one file. See also [selections](topic:selections) and [free transform](topic:free-transform) (`Ctrl+T`).
