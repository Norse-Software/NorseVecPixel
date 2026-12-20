# Effects: time, cels, remap, clips and markers

Time in a document is more than the playhead. Layers can have their own clocks, drawings can be exposed frame by frame, groups can be reused as clips, and markers can label moments.

## Frame by frame: cels

A **frame layer** is a group whose children are drawings (cels); only one shows at a time. Make one with Cels > New frame layer. With it selected, the Brush, Eraser and Fill tools paint into the cel that shows at the playhead. `F7` starts a new blank cel, `F6` a copy of the one showing. On the timeline each cel is a block: click it to go there, drag its right edge to change how long it holds (later drawings move along).

**Onion skin** (`Alt+O`) shows faint drawings before (red) and after (green) the current one. Set how many, the strength and the tint in the Frames section of the Inspector; pin a cel to the light table to see it on every frame.

## Layer time

The **Time** section of the Inspector gives a layer, group or clip instance its own clock:

- start (offset) and **speed**, with 50 % playing half as fast;
- **reverse** and **loop** (once, loop, ping-pong) and a length;
- **freeze frame**;
- **time remap**: keys on the layer's own time; "Slow down here" makes an eased speed ramp from the playhead;
- **posterize**: the layer moves in steps of that many frames a second, for a choppy look.

Everything inside a group runs on the group's clock, so slowing a group slows all its children.

## Precomps and clips

A **precomp** is a symbol with its own timeline. Make one from selected layers (Symbols panel or `anim_precomp_make`), place it as often as you like (`anim_precomp_place`) and give each instance its own clock: the same animation can play three times, at different starts and speeds. While a precomp is edited the timeline shows a breadcrumb; Done, or the first crumb, goes back. Instances play their master's animation, so editing the master changes every instance.

## Markers

`M` adds a marker at the playhead; `Shift+J` and `Shift+K` jump between them. The Markers menu renames and recolours them (eight colours), deletes them, and copies them as subtitles (SRT) or as a chapter list. A marker can belong to a layer.

## Hints

- A speed ramp needs at least two remap keys with an ease on the second.
- Sound ignores layer clocks: only the main timeline moves sound, see [audio](topic:effects-audio).
- Each layer's keys are drawn where they play, so a clocked layer's keys sit at the moments they happen on the main timeline.
