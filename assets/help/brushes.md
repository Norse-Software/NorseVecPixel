# Brushes and retouching

## Painting

Pick Brush (`B`) or Eraser (`E`). The options bar sets size, hardness, opacity, flow and colour. Strokes respect the active selection and the layer's mask when you edit the mask.

The Brush paints on the selected pixel layer. When something else is selected (a shape, text, table, picture frame, group, adjustment, or nothing), the first stroke makes a new, empty pixel layer right above it, selects it and says so in the status bar; the new layer and the stroke are one undo step. The selected layer is never turned into pixels for painting. The Eraser only works on pixel layers (rasterise a shape or text first from the Layer menu to erase parts of it).

The Brushes panel lists built-in and your own brushes. Brush settings (spacing, jitter, scatter, roundness, angle, a picture tip) are edited in the brush dialog; a changed brush can be saved as a new one. Brush packs use the `.nvpbrush` file format and can be imported and shared.

## Pen tablets

Pressure, tilt and the eraser end of a pen work on Wayland. On X11 the pen's pressure and tilt are read through XInput 2. In the options bar the checkboxes choose whether pressure changes size and flow and whether tilt shapes the dab. Help > Input Monitor shows what the pen and the tablet's pad send if they do not respond.

**Pressure curves** (Edit > Preferences > Pen and tablet, or "Pressure curves..." in the options bar's Pen menu): size and flow each have a curve. Left to right is how hard you press, bottom to top how much of the brush size or paint you get. Click on a curve to add a point (up to six), drag a point to move it, right-click it to remove it; Soft, Straight and Firm start from a common shape. A curve never falls: pressing harder never gives less. Draw on the test pad under the curves to try them; while the pen touches, a mark shows where its pressure lands on each curve.

**Tablet pad**: the buttons, rings, strips and dials on the tablet itself do nothing until you give them a job on the same page. A pad button can run any command that can have a keyboard shortcut (Undo, a tool, Zoom to Fit ...); rings, strips and dials can change the brush size, zoom or turn the view. Press a pad button to see its number on the page.

**Touch**: on a touch screen two fingers move, pinch and turn the view, a quick tap with two fingers undoes and one with three redoes. One finger draws like the mouse; if a second finger lands, what the first one started is taken back. Touch gestures are ignored while a pen is near the tablet, and can be switched off on the Pen and tablet page.

**Pen smoothing** (in the options bar's Pen menu, and in the Pencil's options) takes the wobble of the hand and the noise of the pen out of strokes drawn with a pen. It works on screen, so it feels the same at every zoom, smooths slow careful lines most and hardly delays fast ones; the pen's pressure and tilt are evened out too. 0 % turns it off; it does not change the mouse. For an even steadier line use the Stabiliser in the Brush window.

If straight lines still come out wavy, mostly in one direction: the desktop may spread the tablet over all monitors, so a millimetre of the pen moves the pointer much further across than up and down. Map the tablet to one monitor in the desktop's tablet settings (on Hyprland `input:tablet:output`).

## Retouching tools

- **Clone** and **Heal**: `Alt+click` sets the source, then paint. Heal keeps the texture of the source and the tone of the target.
- **Spot Heal**, **Patch**, **Red Eye**, **Colour Replace**.
- **Dodge**, **Burn**, **Sponge**, **Smudge**, **Blur** and **Sharpen** brushes.
- **Liquify** pushes and swirls pixels: drag over them, then press Enter (or Apply) to keep the result or Esc to throw it away. Push makes the pixels follow the brush (Density 1 drags them along fully). Text, shapes and smart objects are turned into pixels first; on a moved, scaled or turned layer with a selection the transform is applied first. All of it is one undo step.

## Pixel art

For pixel-perfect lines, palettes and dithering see [pixel art and indexed colour](topic:pixel-art).

## 16 and 32 bits

In 16-bit and 32-bit documents brushes keep the fine steps. See [colour and Lab](topic:colour-and-lab) and [performance](topic:performance).
