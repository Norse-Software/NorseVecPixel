# Effects examples

Small animated `.nvp` documents for the Effects persona. Open one with **File > Open Example** (or **File > Open**), switch to the Effects persona and press Space. Every picture in them is drawn by the program itself from shapes, gradients and text in the bundled display fonts; nothing is copied from elsewhere. Each is 1280 x 720 (the meme is 800 x 800) at 24 frames a second and under 1 MB.

The pages [Effects and animation](../../assets/help/effects-and-animation.md) and [Your first five minutes](../../assets/help/effects-first-minutes.md) explain the controls the examples use.

| Document | What to look at |
|---|---|
| `title-animation.nvp` | A title that springs in over a growing ring, with a subtitle that glides in. |
| `lower-third.nvp` | A name bar slides in from the left, name and role glide in after it, then everything fades out. |
| `logo-reveal.nvp` | A ring draws itself, a star spins and pops in with a glow, and the word rises letter by letter. |
| `text-animators.nvp` | Two text animators: letters rise in one after another, and words turn in one by one. |
| `shape-morph.nvp` | One shape morphs between a blob and a star with three shape keys, and changes colour. |
| `camera-orbit.nvp` | Four 3D cards at different depths seen by a camera that sweeps across, with motion blur. |
| `particles.nvp` | A line emitter throws sparks upwards behind a title that pops in. |
| `scene-transition.nvp` | A linear wipe takes the picture from one scene to the next; the Progress setting is keyed. |
| `meme-animation.nvp` | A meme whose two captions spring in one after another over a slowly pushing picture. |
| `slideshow.nvp` | Three drawn pictures slide over one another, each with a caption. |

They are made by an ignored test, so they can be regenerated:

```text
NVP_WRITE_EXAMPLES=1 cargo test -p nvp-ui effectexamples -- --ignored
```
