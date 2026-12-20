# Effects: example projects

Ten small animations come with the program. Open one with **File > Open Example**, switch to the Effects persona (the example does this for you) and press Space. Each is a normal document: select a layer, open its row in the timeline and see how it was made. Nothing in them is locked, so change anything and use Undo to get back.

| Example | What it shows | Read about it |
|---|---|---|
| Title animation | A spring-pop title, a growing ring and a gliding subtitle | [timeline](topic:effects-timeline) |
| Lower third | A bar that slides in with easy ease, text that glides in after it, a fade out at the end | [first five minutes](topic:effects-first-minutes) |
| Logo reveal | Draw-on outline, a spinning star with a glow, letters that rise in | [motion paths](topic:effects-motion-paths) |
| Text animators | Two animators with a keyed offset: letters, then words | [text animators](topic:effects-text-animators) |
| Shape morph | Three shape keys and an animated colour | [motion paths](topic:effects-motion-paths) |
| Camera orbit | 3D cards, a moving camera and motion blur | [3D and cameras](topic:effects-3d) |
| Particles | A line emitter and its seed | [effects library](topic:effects-library) |
| Scene transition | A wipe whose Progress goes from 0 to 1 | [effects library](topic:effects-library) |
| Meme animation | Pop-in captions over a slowly pushing picture | [animated memes](topic:effects-memes) |
| Slideshow | Slide transitions between three drawn pictures | [templates](topic:effects-templates) |

## Using them

- To turn one into your own, change the texts and colours, then File > Save As.
- To render one, use Render... in the timeline ([render queue](topic:effects-render)).
- The files are plain `.nvp` documents, so you can also open them with File > Open from the `examples/effects` folder of the source.

## Making your own examples

Examples are built by an ordinary agent script: a few registry commands per layer (`shape_add`, `text_add`, `anim_set`, `anim_apply`, `effect_add` ...). The same commands are described in [agents](topic:agent-api).
