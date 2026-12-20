# Effects: the effects library

The Library's **Effects** tab holds transitions, generators, keys, distortions and a particle emitter. Each one is a live filter layer: it can be changed, keyed and removed at any time, and nothing is baked.

## Adding an effect

Select a layer, open Library > Effects (search by name if you like) and click an effect. It is added as a layer above the selection. A single layer is first put in a group with the effect, so the effect touches only that layer. The settings are under the layer in the Layers panel; **Reset settings** goes back to the standard values. Every number can be keyed in the timeline.

## Transitions

A transition reveals the layers it filters as **Progress** goes from 0 to 1. Key Progress from 0 to 1 over the frames the transition should take.

- Dissolve, Linear Wipe, Iris Wipe, Clock Wipe, Slide In, Zoom In, Blur Dissolve and Fold Away.
- Brightness Wipe: the picture's own brightness, a ramp, a radial ramp or clouds decide the order in which parts appear.

To change from one scene to another: put the two scenes in two groups, one above the other, and put the transition on the top group.

## Generators

Draw over what is below, with their own opacity: Colour Ramp, Four-Point Colour, Checkerboard, Grid, Fractal Clouds, Cells and Rays. Clouds, cells and rays move by themselves with the layer's time (the Speed setting).

## Keys

Make colours transparent: Colour Screen Key (with spill removal), Brightness Key and Colour Range Key. **Matte Choke** grows, shrinks or softens the transparency afterwards.

## Distort and stylise

Displace, Wave Warp, Colour Fringe, Old Screen and Print Dots. Ripple, Glow, Bloom, Pixelate and Lens Flare are in the live filters of the Layers panel.

## The particle emitter

Makes particles at a point, a line, a circle or a box. They fly, fall, wobble, grow and fade, with settings for the rate, the life, the speed, the spread, gravity, size and colour. The same **seed** always gives the same particles, and any frame can be shown without playing the ones before it, so scrubbing and rendering agree.

## Hints

- Seed and Speed are the two settings to try first when a generator looks wrong.
- A transition applied to a group affects everything in it: that is usually what you want.
- Effects follow the layer's time, so a clocked layer ([time](topic:effects-time)) also slows its effects.
- Agents can list and add effects with `effect_list`, `effect_add` and `effect_set`.
