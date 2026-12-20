# Effects: motion paths

A layer's position can follow a curve instead of a straight line. This page is about drawing that curve on the canvas.

## Showing the path

Select a layer that has two or more Position keys, and pick the Move tool. The path appears on the canvas: a line, a dot for every frame along it, a square for every key and, on selected keys, the handles that bend the line. The Inspector can hide the path (Show path) when it is in the way.

## Editing the path

- Drag a **key square** to move the key in space. The key keeps its place in time.
- Drag a **handle** to bend the path through that key. Handles are mirrored by default so the path stays smooth; hold Alt to move one on its own and make a corner.
- Alt+drag on a key pulls handles out of it.
- Every drag is one undo step.

The dots show the speed along the path: dots close together mean slow, far apart mean fast. Change the speed in the [graph editor](topic:effects-graph), not on the canvas.

## Turn along the path

**Auto-orient** (Inspector, Pro section) turns the layer so that it faces the direction it is travelling, as a car or an arrow would. The rotation property stays free: it adds to the automatic turn, so you can still tilt the layer.

## Shapes along a path

- A shape's outline can **draw on**: the Trim setting (start, end, offset) shows only part of the outline; animate the end from 0 to 1 and the line draws itself. The ready-made preset is called Draw on in the Library.
- The **Repeater** makes copies of a shape with a step in offset, rotation and scale, which is quick for rings and fans.
- A shape can **morph**: change its outline at another frame and the change becomes a shape key. Between keys the outline blends node by node; outlines with different node counts are given matching nodes first.

See also [masks and mattes](topic:effects-masks) for shapes that cut other layers.
