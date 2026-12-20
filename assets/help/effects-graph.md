# Effects: the graph editor

The graph editor shows how a property changes over time as a curve, so you can shape a movement instead of guessing it from keys. Open it with **Pro** in the timeline header and choose Graph.

## Two views

- **Value**: the curve of the number itself. A rising curve is a value that grows.
- **Speed**: how fast the value changes. A flat line is a steady speed; a hill is a move that starts, speeds up and slows down. Easy ease makes a hill.

Switch between them with the Value | Speed buttons. Every number of the property gets its own curve in its own colour (x, y, z, w).

## Editing

- Click a key to select it, Shift+click to add, or drag a box. Selected keys show **handles**.
- Drag a key to change its time and its value in one move. The time lands on whole frames and snaps to the playhead and to other keys.
- Drag a handle to change how the curve arrives at the key and leaves it: a longer handle means a longer, gentler approach. In the Speed view the handles are the speed and the influence directly.
- A drag is live. One undo step is made when you let go.

## Named eases

The **Ease** choice applies a named curve to the selected keys: sine, quad, cubic, quart, expo and circ (each in, out and in-out), anticipate, overshoot, back, spring, spring soft, elastic and bounce. Springs and bounces are made of many small bends, so they are exact at both ends and always settle.

## Copy and paste

Copy keys puts the selected keys on a private clipboard of the timeline. Paste puts them at the playhead on the selected layers, on the same property. This is the quickest way to give a second layer the same move.

## Tips

- If a move looks mechanical, look at its Speed graph: a flat line is the cause. Select the keys and press `F9`.
- If a layer overshoots where you did not want it to, one of the keys has a back or spring ease. Choose Easy ease for that key.
- The same curves are reachable from agents through `anim_ease_set`, see [agents](topic:agent-api).
