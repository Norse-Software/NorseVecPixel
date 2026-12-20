# Effects: 3D layers, cameras and motion blur

Any flat layer can be turned and placed in 3D space, seen through a camera, lit and blurred along its motion. The layers stay flat pictures: this is a 2.5D scene, not a modelling program.

## 3D layers

Select a layer and open the Inspector's Pro section. Switch **3D layer** on. Now there are three more numbers: **Z position** (positive is away from the viewer), **X rotation** and **Y rotation**, plus an orientation. The ordinary rotation stays the turn in the layer's own plane. All of them have stopwatches, so a card can flip or fly in from the distance.

3D layers that stand next to each other in the layer list are drawn from far to near. A layer at Z 0 with no camera looks exactly as it did in 2D.

## Cameras

**Add camera** makes a camera layer (an empty group; the topmost visible one is used). Without settings it sits in front of the canvas centre looking at it, so nothing changes until you move it. Animate its position, its **point of interest** (the camera looks at it), its **zoom** and, for depth of field, its **focus** distance and **aperture**. An orbit is a camera whose position moves on a circle with the point of interest in the middle.

**Depth of field** blurs 3D layers according to how far they are from the focus distance. The aperture is the blur of a layer twice as far as the focus.

## Lights

**Add light** makes an ambient, parallel, point or spot light with colour, intensity and, for spots, a cone and feather. A 3D layer takes light when **Takes light** is on. Without any light layers nothing is shaded.

## Motion blur

Switch on **Motion blur** on a layer, and on the comp (the Motion blur switch in the Pro section, with shutter angle, phase and samples). A moving layer is then blurred along its movement over the time the shutter is open: 180 degrees means half a frame, a phase of -90 centres it on the frame. A layer that hardly moves gets few samples, one that stands still none, so the cost follows the motion.

## Cost

Everything here is drawn on the graphics card in the same pass as ordinary blending. 3D layers cost little more than 2D ones; motion blur costs about the number of samples; depth of field adds a blur per layer. If playback gets slow, lower the samples or switch motion blur off while you work and on for the render.

## Not included

Layers do not intersect each other (they are sorted, not depth-tested), there are no shadows, and there is no extrusion of text or shapes.

Agents: `layer_3d`, `camera_add`, `camera_set`, `light_add`, `light_set`, `motion_blur_set` and `scene_get`, see [agents](topic:agent-api).
