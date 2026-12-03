# Select and Mask

Select and Mask refines the edge of a selection against the picture: hair, fur and soft edges come out partly selected instead of cut along a hard line.

## Starting

Make a rough selection (Marquee, Lasso, Magic Wand, Colour Range ...), then choose Edit > Select and Mask... (`Ctrl+Alt+R`). A panel opens on the right and the canvas shows a preview. Nothing changes in the document until you press OK.

## Seeing the result

- **Overlay**: a coloured cover over what is not selected (pick colour and opacity).
- **On black**, **On white**: the selected part over black or white.
- **On transparent**: what is not selected is cut away.
- **Marching ants**: the outline of the result.
- **Black and white (mask)**: the mask itself.
- **Show edge** shows the result only inside the edge band; **Show original** (`P`) shows the picture as it is.

On a big picture the preview is first worked out at a reduced size; the full-size result follows a moment after you let go of a slider.

## Edge detection

- **Radius**: how wide a band around the selection's edge is looked at. Inside the band each pixel gets the amount of selection its colour says, learned from the clearly selected and clearly unselected pixels around it.
- **Smart radius**: narrows the band where the picture has a hard edge and keeps it wide where the edge is soft or full of fine detail.
- **Quality**: *Fast* learns colour to selection from the clearly selected and unselected pixels around each band pixel (live while you drag). *High quality* then solves the whole band at once (closed-form matting): every small neighbourhood of the band follows its own colours, so single hairs and fur come out much finer, but it takes longer (up to several seconds on a wide band of a big photo; the preview shows the reduced result meanwhile).
- **Sample all layers**: off looks at the selected layer alone.

## Brushes

- **Refine edge**: paint over hair or fur to add it to the band (hold `Alt` to take the band away there).
- **Refine hair**: brush along the selection's edge where hair or fur sticks out. The band widens there by the brush radius on both sides of the edge, following the edge (the faint outer circle shows how far along it one dab reaches). Hold `Alt` to take that band away. Use it together with **High quality**.
- **Quick selection**: drag over a region of the picture to add it to the rough selection, as with the Quick Selection tool; `Alt`+drag takes a region away. The region is found when you let go.
- **Add** and **Subtract** change the rough selection the result starts from.

The brushes change only what the result starts from; the document changes once, when you press OK.

## Global refinements

Smooth, Feather, Contrast and Shift edge act on the result, in that order (as in [Refine Edge](topic:selections)).

## Output

- **Decontaminate colours** takes the background's colour out of the edge pixels. It makes new pixels, so it only works with the new layer and new document outputs.
- **Output to**: Selection, Layer mask (on the selected layer), New layer, New layer with layer mask, New document, New document with layer mask.

`Enter` or OK applies (one undo step), `Esc` or Cancel leaves without changes. Agents use the `selection_select_and_mask` command.
