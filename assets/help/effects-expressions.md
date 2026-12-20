# Effects: expressions

An expression is a short formula that works out a property's value at every frame. The keys come first, then the expression: inside it, `value` is what the keys give at this frame, so `value + [10, 0]` moves a keyed layer 10 pixels to the right.

## Giving a property an expression

- **Alt-click the stopwatch** of a property in the Inspector, or click the **=** button at the end of its row. The property gets the expression `value` (it shows its keys, nothing changes) and the expression editor opens.
- Type the expression and press **Apply**. Mistakes show under the text with their line and column while you type; nothing is applied until the text is correct.
- The **On** switch turns the expression off without losing it. **Remove** takes it away; the keys stay.
- Every change is one undo step.

A property an expression drives is not keyed when you drag its number: the next frame sets it again.

## The pick-whip

Drag the **@** at the end of a row (or the **@ Pick-whip** handle of the editor) onto the name of another property in the Inspector. The expression gets a link such as `layer("Logo").position`. The editor stays open while you select another layer, so you can link to properties of any layer.

## Examples

- Wiggle: `wiggle(2, 30)` shakes the value about 2 times a second by up to 30. `wiggle(1, [0, 40])` shakes only up and down.
- Follow another layer: `layer("Leader").position + [60, 0]` stays 60 pixels to the right of the leader.
- Follow with a delay: `layer("Leader").position.valueAtTime(time - 0.2)` follows the leader a fifth of a second late, also when the leader is moved by an expression of its own.
- Loop: `loopOut("cycle")` repeats the keys after the last one; `"pingpong"` plays them back and forth, `"offset"` keeps adding the change of one cycle, `"continue"` goes on at the last key's speed. `loopIn` does the same before the first key.
- Link two properties: on Rotation, `layer("Wheel").rotation * 2` turns twice as fast as the wheel.
- Turn by itself: `time * 90` turns a quarter turn every second.
- Pulse: `value * (1 + 0.1 * sin(time * 6))` on Scale.
- Fade in over the first second: `linear(time, 0, 1, 0, 1)` on Opacity.
- A row of layers: `layer(index + 1).position + [0, 40]` puts each layer 40 pixels under the one below it in the Layers panel.
- Random but steady: `seedRandom(index); random(100, 300)` gives every layer its own number that does not change.

## The language

Numbers, lists of 2 to 4 numbers (`[x, y]`), `+ - * / %`, `**` for powers, comparisons, `&&`, `||`, `!`, `c ? a : b`, `let name = ...`, and `if (c) { ... } else { ... }`. Lines or `;` separate statements; the value is the last one's. Lists add and multiply element by element, and a number goes with every element.

Names: `value`, `time` (seconds), `frame`, `fps`, `duration`, `index` and `count` (this layer's place in its list, 1 = top, and how many layers the list has), `thisLayer`, `thisLayer.parent`, `layer("Name")`, `layer(3)`, `layer(index + 1)`, and on a layer `.position`, `.anchor`, `.scale`, `.rotation`, `.skew`, `.opacity`, `.fillOpacity` or `.prop("filter/0")` for any other property. A property also has `.valueAtTime(t)`, `.numKeys`, `.key(n)` and `.keyTime(n)`. `comp.width`, `comp.height`, `comp.duration` and `comp.numLayers` describe the document.

Functions: `wiggle`, `loopOut`, `loopIn`, `linear`, `ease`, `easeIn`, `easeOut`, `noise`, `random`, `seedRandom`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sqrt`, `pow`, `exp`, `log`, `abs`, `floor`, `ceil`, `round`, `sign`, `fract`, `mod`, `min`, `max`, `clamp`, `lerp`, `smoothstep`, `hypot`, `add`, `sub`, `mul`, `div`, `length`, `normalize`, `dot`, `cross`, `rotate`, `hslToRgb`, `rgb`, `degreesToRadians` and `radiansToDegrees`.

Units are the program's own: opacity from 0 to 1, scale 1 = 100 %, rotation in degrees, colours as four numbers from 0 to 1.

## Where expressions apply

- **Motion blur**: a blurred layer (and the camera) is placed by its expressions at every moment the shutter is open, so a wiggling layer is smeared along the path it really takes. A layer that shakes back and forth within one frame gets as many samples as the length of that path needs.
- **Precomps** (symbol instances): each instance works out the master's expressions on its own clock. Inside an instance `time` is the instance's own time, `layer("Name")` finds the layer inside the master first and only then a layer of the document, and `thisLayer` is the layer's copy in that instance. An instance inside an instance has its own clock as well.
- **Other layers' values at other times**: `valueAtTime(t)` on another layer's property gives what that property's own expression makes at that time. `key(n)` of another property with an expression gives its value at that key's time after its expression; `keyTime(n)` and `numKeys` are about the keys themselves. Your own property's `valueAtTime` and `key(n)` read its keys.
- **Graph editor and motion path**: a property with an expression shows a dashed curve (and the selected layer a dashed path on the canvas) of the values the expression makes. The keys keep their solid curve and stay what you drag.

Limits: `valueAtTime` follows expressions that read other expressions at other times four levels deep (deeper ones read keys), and inside such a look back every layer is read at that same time, without the clocks of its groups. Layers outside a precomp's master are read with their values in the document at the current frame.

## When an expression is off

A mistake in the text, a layer that is not there (renamed or deleted), a property that reads itself through other expressions (a cycle) or a failure at a frame (a division by zero) switches the expression off: the property shows its keys. The **=** turns red in the Inspector and in the timeline, and the tooltip says why. The rest of the document keeps working.

## Always the same

An expression has no clock, no files and no network. Random numbers come from seeds, so a frame always looks the same, in the program, in every export and on every computer. There are no loops or functions of your own, and a step count stops anything that runs too long.
