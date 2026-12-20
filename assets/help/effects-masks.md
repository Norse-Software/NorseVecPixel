# Effects: masks and mattes

Two tools hide parts of a layer over time: an animated **mask** (a shape that cuts the layer) and a **track matte** (another layer that decides what shows).

## Animated masks

Select a layer and open the Inspector's **Pro** section.

- **Rectangle mask** and **Ellipse mask** make a mask in the shape of the layer's box. The layer's mask is now derived from that shape.
- The mask has **feather** (soft edge), **expansion** (grow or shrink), **opacity** and **Invert**. Each is an animatable property.
- **Key mask shape** keys the outline of the mask at the playhead. Change the mask's path at another frame and the change becomes a key; between keys the shape morphs. This is how a reveal that follows a curved shape is made.
- **Remove** takes the mask away and keeps the layer as it was.

A mask made this way is derived from its shape and is not painted. See [layers and masks](topic:layers-and-masks) for ordinary painted masks.

## Track mattes

A track matte uses the layer directly **above** as the matte.

| Mode | Shows the layer where the matte is... |
|---|---|
| Alpha | opaque |
| Alpha inverted | transparent |
| Luma | bright |
| Luma inverted | dark |

Choose it in the Pro section of the Inspector (Track matte). The matte layer is used up: it is not drawn on its own. Turn the matte off to see that layer again.

Typical uses: a moving shape as a window that shows a picture; text as a matte so that a gradient or a photo shows through its letters; a soft luma matte for a vignette.

## Tips

- Put the matte layer exactly above the layer it cuts. If nothing shows, check the order in the Layers panel.
- Both a mask and a matte can be animated: the matte layer is an ordinary layer with its own keys.
- A luma matte works on brightness, so a grey matte makes the layer half see-through where it is mid grey.
- For heavy scenes prefer the alpha matte; the luma one needs an extra pass.
