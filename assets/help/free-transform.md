# Free Transform

Free Transform puts one frame around what you want to change: the selected layer, several selected layers (they change together about one pivot), a group (it is transformed as a whole), or, with a selection tool active, the selection outline.

## Starting and finishing

- `Ctrl+T` or Layer > Transform > Free Transform (also in the Edit menu) starts it. Press `Ctrl+T` again or `Enter`, click **Commit** or double-click inside the frame to finish: the whole change is **one undo step**.
- `Esc`, **Cancel** or `Ctrl+Z` puts everything back as it was.
- `Ctrl+Shift+T` (Transform Again) repeats the last committed transform on what is selected now, about the same place of its box: a quick way to step and repeat.

## Gestures

- Drag **inside** the frame to move it (it snaps to guides and other layers when snapping is on).
- Drag a **corner** to scale with the proportions kept; hold `Shift` to stretch freely. A **side** handle scales one way.
- Hold `Alt` while scaling to scale about the pivot instead of the opposite side. Inside Free Transform `Alt` does not switch snapping off.
- `Ctrl` + drag a **side** handle slants (skews) the frame along that side; with `Alt` about the pivot.
- Drag the **rotation knob** (the round knob on a short stalk above the middle of the top side; it turns with the frame) or anywhere **outside** the frame to turn it about the pivot. Where a press would turn the frame the pointer becomes a curved double arrow, and while you turn a small label next to the pointer shows the angle (for example 37.5°). Hold `Shift` for 15 degree steps or `Shift+Ctrl` for 45 degree steps; the steps are angles of the frame (0, 15, 30 ...), not of the drag. The square in the middle of the top side still scales.
- The **pivot** is the small circle with a cross. Drag it anywhere (while it sits in the middle of the frame a plain drag from there moves the frame; hold `Ctrl` to take the pivot), or click one of the nine squares of the reference grid in the options bar to put it on a corner, a side or the middle.
- The arrow keys move the frame by one pixel (`Shift`: ten).

## Numbers

The options bar and the Transform panel show the same numbers while Free Transform runs: X and Y (where the pivot is on the canvas), Width, Height, Rotation and Skew. Tick *Keep ratio* to change width and height together.

Shapes stay sharp: the change is worked into their paths. Text stays editable text. Pixel layers keep the transform and are only resampled when you apply it later, unless you tick **Resample pixels**: then plain pixel layers get new pixels at once, with the chosen **Interpolation**.

## Distort, Perspective and Warp

The **Mode** buttons in the options bar switch the frame to another kind of change (Layer > Transform > Distort, Perspective and Warp start Free Transform in that mode):

- **Distort**: drag any corner where you like; a side handle moves its two corners together; drag inside to move. In the Free mode, `Ctrl` + drag a **corner** does the same and switches to Distort.
- **Perspective**: dragging a corner slides it along one side and the other corner of that side slides the opposite way, as if the picture were seen at an angle (`Ctrl` moves a single corner). In the Free mode, `Ctrl+Alt+Shift` + drag a corner starts it.
- **Warp**: a smooth grid of points. Pick a **preset** (Arc, Arc Lower, Arc Upper, Arch, Bulge, Shell Lower, Shell Upper, Flag, Wave, Fish, Rise, Fisheye, Inflate, Squeeze, Twist) and set **Bend**, **Horizontal** and **Vertical** distortion in percent, or drag the points yourself (the preset becomes Custom; *Columns* and *Rows* set the grid size).

The four corners must keep a convex shape: a corner pulled across another side is not accepted. What happens on Commit:

- pixel layers and smart objects get a **warp** that can still be changed (click with the Perspective or Mesh Warp tool, or Ctrl+T, Warp) and is made permanent with **Apply** in those tools' options bar;
- shapes are bent and stay sharp;
- **text becomes a shape** first (in the same undo step), since letters cannot bend as editable text;
- the selection outline is bent with the selection tools;
- a **group** is bent child by child: every pixel layer, smart object, shape and text inside it (also in nested groups) gets the bend in its own grid, in one undo step. The group's own transform stays; adjustment and filter layers inside keep acting on the result. A group with a layer mask, blend ranges or a live group mode is refused, and so is a group holding a child that already has a warp (apply or reset that warp first);
- a **layer mask** of a pixel layer bends with its picture (Apply makes the mask part of the pixels). A shape or text layer with a mask is refused (apply or delete the mask first);
- picture frames, tables and fill layers are refused with a message.

The Perspective and Mesh Warp tools open Free Transform in Perspective or Warp mode on the selected layers. Transform Again repeats only Free (move, scale, turn, skew) changes.

## The Move tool

The Move tool shows the same frame around the selection, with the same rotation knob. Dragging its handles scales and (with `Ctrl` on a side) skews; dragging the knob, or pressing just outside a corner (the pointer shows the curved turn arrow there), turns the layer about its middle, with the angle shown next to the pointer and `Shift` / `Shift+Ctrl` for 15 / 45 degree steps. Each drag is one undo step; with several layers selected one frame goes around them all and they turn together. Use `Ctrl+T` for numbers, the pivot and Enter/Esc. See also [layers and masks](topic:layers-and-masks).
