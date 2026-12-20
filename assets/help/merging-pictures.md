# Merging pictures

**Layer > Merge Pictures** combines several pictures of the same scene. Select the pictures as layers in the Layers panel (at least two), pick a method in the window and press Merge. The work runs in the background with a progress bar and a Cancel button; the result is a new layer above the top source layer and is one undo step. The source layers stay as they are.

The pictures are the layers' own pixels. A layer's transform, mask and effects are not applied. HDR merge, focus stack, image stack and auto-align need layers of the same pixel size, as from one camera. A panorama takes any sizes. Each picture takes 16 bytes of memory per pixel while merging, so very large series are refused with a message instead of running out of memory (100 megapixels per picture, 250 in all).

## HDR merge

Merges exposure brackets (the same scene at different exposures) into one **32-bit** layer with values above white. The exposure differences are estimated from the pictures, or you can type the exposures in stops (such as `-2, 0, 2`, one per layer from the bottom). The document is converted to 32 bits per channel in the same undo step, so the highlights are kept; turn that off to keep the document as it is (values above white are then clipped).

- Pixels are weighted by how well exposed they are: clipped and nearly black pixels count almost nothing.
- **Ghost removal** throws out samples that disagree with the others (a person walking through the scene) when three or more pictures cover a pixel. 0 turns it off.
- **Align the pictures first** is for hand-held brackets.

The pictures are treated as linear light after the sRGB decode; no camera response curve is recovered. To look at the result on a normal screen, add an Exposure or Curves adjustment layer, or use the EV box in the status bar.

## Focus stack

Merges pictures focused at different depths into one that is sharp everywhere. Alignment (on by default) handles the small size change and shift between shots. **Selectivity** is how strongly the sharpest picture wins; **Window** is the size of the area the sharpness is judged over. Blending band by band gives the best quality; turn it off for a quick weighted average. **Keep the pictures as masked layers** makes a group of the aligned pictures, each with a mask, so you can paint the masks by hand.

## Image stack

Reduces many pictures of one scene to one. The default, the **sigma-clipped mean**, averages the pictures after throwing out samples far from the average: passers-by, hot pixels and satellite trails disappear while noise is averaged down. The other statistics are the same as the live group modes (median, maximum for star trails, minimum, range, sum, standard deviation, tone blend).

## Panorama

Stitches overlapping pictures (about a third overlap), up to 12 pictures, in any order. The program finds matching points between the pictures, works out how they fit, and blends them. **Cylindrical** keeps horizontal lines of wide panoramas natural; **Flat** suits scenes that are flat or narrow. **Multiband** blends seams softly; **Feathered** is faster. Brightness differences between pictures are evened out. If a picture does not overlap the others enough, or has too little detail (a blank sky), the message names it. If the pictures only slide sideways (no camera turn), the cylinder cannot be worked out and the program uses the flat projection, with a note. Long chains of pictures may drift a little, because the placement is not adjusted all together.

## Auto-align layers

Moves, turns and scales the selected layers so they line up with the middle layer. Only their transforms change, so you can undo it or adjust the layers by hand. It copes with shifts of a good part of the picture, turns up to about 8 degrees and scale changes of a few per cent.

Everything is also available to agents: `merge_hdr`, `merge_focus_stack`, `merge_image_stack`, `merge_panorama` and `layer_auto_align` (see [the agent API](topic:agent-api)). See also [layers and masks](topic:layers-and-masks).

**Keep the real size.** The result is normally scaled down to fit the page when it is larger. Tick **Keep the real size** in the Merge Pictures window to keep every pixel: the layer then reaches beyond the page. With **Grow the canvas to fit** the canvas grows (right and down) so that the whole result is on the page. Agents use `real_size` and `grow_canvas`.
