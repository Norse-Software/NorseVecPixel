# Effects: the timeline and its keys

The timeline lives along the bottom of the Effects persona. This page lists what is in it and every key that works there. For a first walk through see [your first five minutes](topic:effects-first-minutes).

## What you see

- **Header**: transport buttons (go to start, step back, play, step forward, go to end), the current time, the frame rate, the length, the Loop switch, Auto-key, Ease, Export frames, Render..., the Simple / Pro switch, and the RAM preview switch.
- **Ruler**: time in seconds and frames. The playhead is the thin vertical line; drag in the ruler to move it. The bar under the ruler is the **work area**: drag its ends to set the part that plays and is exported.
- **Layer rows**: one per layer, in layer order. The triangle opens the layer's properties. Each property row has a **stopwatch** (turn animation on or off) and a **diamond** (add or remove a key at the playhead). The lane on the right shows keys as diamonds.

## Keys

- Click a key to select it, Shift+click to add to the selection, or drag a box round several.
- Drag selected keys to move them in time. They land on whole frames and snap to the playhead and to other keys.
- Double-click a key to open its values. `Delete` removes the selected keys.
- A key can leave and arrive in three ways: **linear** (a straight change), **hold** (the value jumps at the next key) and **eased**. Press `F9` for an easy ease on the selected keys, or choose Ease in the header for the other named ones.
- With **Auto-key** on, a property you change gets a key even if it was not animated yet. With it off, only animated properties get keys.

## Keys on the keyboard

These work only in the Effects persona, and only when no text field has the keyboard. Every one can be changed in Edit > Keyboard Shortcuts (group "Timeline").

| Key | Does |
|---|---|
| `Space` | Play and pause |
| `,` and `.` | One frame back and forward |
| `Home` and `End` | Start and end of the work area |
| `J` and `K` | Previous and next key of the selected layers |
| `P` `S` `R` `T` `A` | Show only position, scale, rotation, opacity or anchor point of the selected layers; Shift adds one more |
| `U` | Show only the animated properties |
| `O` | Show every property |
| `Alt+Shift` + one of `P S R T A` | Add or remove a key for that property at the playhead |
| `F9` | Easy ease on the selected keys |
| `M` | Add a marker at the playhead |
| `Shift+J`, `Shift+K` | Previous and next marker |
| `F7`, `F6` | New blank cel, copy of the cel that shows (frame layers) |
| `Alt+O` | Onion skin |
| `Delete` | Delete selected keys |

## Playback

Playback keeps time: when a frame takes too long, frames are skipped rather than slowing down. While the timeline plays the moving layers are redrawn on their own and the rest is kept, so even a busy scene plays smoothly. The **RAM preview** switch keeps drawn frames on the graphics card so a second pass runs at full speed; any change to the document drops them.

## Simple and Pro

Simple is the default: keys, eases, templates and the Library. **Pro** adds the graph view ([graph editor](topic:effects-graph)), the Inspector's Pro section (masks, mattes, text animators, 3D) and the longer ease list.
