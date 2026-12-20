# Effects and animation

The Effects persona animates the document: any layer can move, turn, scale and fade over time, and the settings of live filters, adjustments, layer effects, shape colours and text can change from frame to frame. Nothing about the layers themselves changes: animation is a set of keys on top of the document, saved in the `.nvp` file.

## The Effects pages

- [Your first five minutes](topic:effects-first-minutes): make a first animation from nothing.
- [The timeline and its keys](topic:effects-timeline): every control and every key.
- [The graph editor](topic:effects-graph): shape a move as a curve.
- [Motion paths](topic:effects-motion-paths): curved movement, auto-orient, draw-on and shape morphs.
- [Masks and mattes](topic:effects-masks): animated masks and track mattes.
- [Text animators](topic:effects-text-animators): letters, words and lines that move one after another.
- [Time](topic:effects-time): cels, layer clocks, remap, precomps and markers.
- [The template gallery](topic:effects-templates): finished animations with a short form.
- [The effects library](topic:effects-library): transitions, generators, keys, distortions and particles.
- [3D layers, cameras and motion blur](topic:effects-3d)
- [Puppet pins, bones and modifiers](topic:effects-rigging)
- [Render queue and video export](topic:effects-render)
- [Sound](topic:effects-audio)
- [Lottie and animated SVG](topic:effects-lottie)
- [Animated memes and stickers](topic:effects-memes)
- [Expressions](topic:effects-expressions): formulas such as wiggle, loops and links between properties.
- [Example projects](topic:effects-examples): ten small animations to open and take apart.

## The layout

- **Viewer**: the canvas shows the frame at the playhead.
- **Timeline** (along the bottom): the time ruler with the playhead and the work area, then one row per layer. The triangle in front of a layer opens its properties. Each property has a stopwatch (animate it) and a diamond (add or remove a key at the playhead). Keys are shown on the lane to the right; drag them to move them in time, Shift+click to select several.
- **Inspector**: the animatable properties of the selected layer with their numbers, stopwatches and key buttons.
- **Library**: ready-made animations (glide in, pop in, fade out), pictures to place and live effects to add.

Pro (at the right of the timeline header) adds the graph view: value and speed curves for every number, a library of named eases (sine, quad, cubic, back, spring, elastic, bounce ...), copy and paste of keys, and handles for the shape of a motion path on the canvas.

## Making an animation

1. Put the playhead where the movement starts and press the stopwatch of a property, such as Position. That makes the first key.
2. Move the playhead to a later frame.
3. Change the property: drag the layer with the Move tool, type a number in the Inspector, or change a filter setting. Because the property is animated, the change becomes a key at the playhead.

With **Auto-key** on, any property you change gets a key, also ones that were not animated yet. Every change is one undo step, keys included. Moving the playhead is never an undo step and does not count as a change to the document.

## Keys and easing

A key arrives and leaves either straight (linear), held (the value jumps at the next key) or eased. Select keys and press `F9` (or Ease in the timeline header) for an easy ease: the value starts and stops softly. Position keys follow a curved path when their keys have handles.

## Drawing frame by frame

A frame layer is a group whose children are drawings (cels); only one shows at a time. Make one
with Cels > New frame layer in the timeline (or turn a selected group into one from the Frames
section of the Inspector). With a frame layer selected, the Brush, Eraser and Fill tools paint
into the cel that shows at the playhead. F7 starts a new blank cel at the playhead, F6 a copy of
the one that shows. On the timeline each cel is a block: click it to go there, drag its right
edge to change how long it holds (later drawings move along).

Onion skin (Alt+O) shows faint drawings before (red) and after (green) the current one; set how
many, their strength and tint in the Frames section. Pin a cel to the light table to see it on
every frame while you trace.

## Layer time and precomps

The Time section of the Inspector gives a layer, group or precomp instance its own clock: where
it starts, its speed (50 % plays half as fast), backwards, looping, a freeze frame, or time remap
keys. "Slow down here" makes an eased speed ramp from the playhead. Everything inside a group
runs on the group's clock.

A precomp is a symbol with its own timeline: select layers and make one through the agent
commands or the Symbols panel, then give each instance its own clock. While a precomp is edited,
the timeline shows a breadcrumb; Done (or the first crumb) goes back.

## The effects library

Library > Effects lists the effects by category (Transitions, Generate, Keying, Distort, Stylise, Particles) with a search box. A click adds the effect as a live filter layer above the selected layer (a single layer is put in a group with it first, so the effect only touches that layer). Its settings are under the layer in the Layers panel, with Reset settings to go back to the standard values; every number can be keyed in the timeline.

- Transitions reveal the layers they filter as **Progress** goes from 0 to 1: key Progress from 0 to 1 over the frames the transition should take. Dissolve, Linear Wipe, Iris Wipe, Clock Wipe, Slide In, Zoom In, Blur Dissolve, Brightness Wipe (the picture's own brightness, a ramp, a radial ramp or clouds decide the order) and Fold Away.
- Generators draw over what is below with their own opacity: Colour Ramp, Four-Point Colour, Checkerboard, Grid, Fractal Clouds, Cells and Rays. Clouds, cells and rays move by themselves with the layer's time (Speed).
- Keys make colours transparent: Colour Screen Key (with spill removal), Brightness Key and Colour Range Key; Matte Choke grows, shrinks or softens the transparency afterwards. A track matte (layer settings) uses another layer as the matte.
- Distort and stylise: Displace, Wave Warp, Colour Fringe, Old Screen and Print Dots. Ripple, Glow, Bloom, Pixelate and Lens Flare are among the live filters of the Layers panel.
- The Particle Emitter makes particles at a point, a line, a circle or a box. They fly, fall, wobble, grow and fade; the same seed always gives the same particles, and any frame can be shown without playing the ones before it.

Layer time (Inspector or the agent command `anim_remap`) has **posterize**: the layer's own time moves in steps of that many frames per second, for a choppy look; freeze holds one frame.

## Markers

M adds a marker at the playhead (on the selected layer when "New markers on the selected layer"
is on). Shift+J and Shift+K jump to the previous and next marker. The Markers menu renames,
recolours and deletes them and copies them as subtitles (SRT) or a chapter list.

## Keyboard

In the Effects persona: `Space` plays and pauses, `,` and `.` step one frame, `J` and `K` go to the previous and next key, `Home` and `End` to the ends of the work area. `P`, `S`, `R`, `T`, `A` show only position, scale, rotation, opacity or anchor point of the selected layers (Shift adds one more), `U` shows the animated properties and `O` every property. `Alt+Shift` with one of those letters adds or removes a key. `Delete` removes the selected keys. Every key can be changed in Edit > Keyboard Shortcuts (group "Timeline").

## Playing and exporting

Playback keeps time: when a frame takes too long, frames are skipped rather than slowing down, and the frame rate shown is reported in the header. Set the frame rate, the length and Loop in the timeline header; drag the ends of the bar under the ruler to set the work area.

Export frames (timeline header) writes every frame of the work area as numbered PNG files into a folder you pick. For video, animated pictures and sequences in other formats use **Render...** in the timeline or File > Render Queue: pick a format (PNG, TIFF or OpenEXR sequence, animated GIF, APNG or WebP, ProRes 4444, AV1 in MP4, WebM or Matroska; H.264 and HEVC only when your graphics card or an `ffmpeg` you installed can write them), the frames and a folder, and add the job to the queue; jobs run one after the other with progress and Cancel. Sound files added with Add sound... are mixed into the file where the format can hold them. While the timeline plays, a RAM preview keeps the drawn frames on the graphics card so a replay runs at full speed (turn it off with the RAM preview switch).

The frames are drawn by the same compositor as the viewer, and the picture of a frame is the same on every computer. Agents can do the same through the commands `anim_set`, `anim_get`, `anim_apply`, `render_frames`, `anim_export_frames`, `render_queue_add` and `video_export`, see [agents](topic:agent-api).

Not yet there: video clips as layers. Expressions have their own page: [Expressions](topic:effects-expressions).
