# Effects: puppet pins, bones and modifiers

Characters and soft things are animated by bending their picture, by turning bones, and by letting properties move by themselves.

## Puppet pins

Pick the **Puppet Pin** tool and select a picture, shape or text layer. Click on the picture to put a pin: the first click lays a mesh of small triangles over what the layer shows. Put pins on the parts that should stay or move (a head, a hand, the feet), then drag one: the picture follows and stays as rigid as it can round the other pins, so it bends instead of stretching. Alt+click takes a pin away.

Every pin is an animatable property (**Pin 1**, **Pin 2** ... in the Inspector). Press its stopwatch and drag the pin at different frames to make keys, like any other property.

In the Inspector's Pro section, **Mesh cell size** sets how fine the mesh is (smaller bends more smoothly and costs more). A selected pin has a **stiffness** (how strongly it holds against the others) and a **reach** (how far it pulls; 0 means the whole picture). **Apply** makes the bent picture the layer's pixels; **Remove** takes the puppet off and shows the picture as it was.

## Bones

Pick the **Bone** tool and drag from a joint to the tip to draw a bone. With a bone selected, drag from its tip to draw the next bone of a chain. A bone is a group: layers moved into it turn with it, and so do the bones inside it. Animate a bone by its rotation (the joint is where it turns).

A bone inside another bone can use **inverse kinematics**: switch **IK** on and the pair turns so that the tip reaches the IK target (a cross on the canvas, animatable as **IK Target**). **Bend clockwise** chooses which way the middle joint bends.

## Pins and meshes that follow bones

A pin can follow a bone: choose the bone under the pin's settings. **Skin to bones** lets the whole mesh follow every bone, each point by how near it is to each bone, so an arm drawn as one picture bends at the elbow when the bones turn. Free pins still pull on top of a skin.

## Modifiers

Every animated property can get **modifiers**, which move it by themselves after its keys: **Wiggle** (seeded smooth noise: frequency, amplitude, octaves, seed, roughness), **Spring** (an overshoot that settles after each key: frequency, decay), **Delay** (the same motion later), **Smooth** (an average over a time window), **Loop** and **Ping-pong** (repeat after the last key, optionally also before the first) and **Clamp** (keep between a lowest and a highest value). They are worked out from the time alone, so any frame looks the same whenever it is drawn, and editing a value at the playhead keys only what the keys give (the modifier's part is not baked in).

## Cost

The bent mesh is drawn on the graphics card from the layer's own pixels, one pass per puppet. Bending follows the pins with a closed formula per mesh point, so it costs about the number of points times the number of pins.

## Not included

Painted weights, pins that pull on depth (overlap order), bones that stretch, and IK chains longer than two bones are not built. A shape or text that is drawn again with a new size keeps its mesh where it was.
