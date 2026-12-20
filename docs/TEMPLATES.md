# Animation templates, Lottie and animated SVG

This page is the reference for animation templates (stable from version 1), the subset of the
Lottie JSON format the program reads and writes, and the animated SVG export.

## Animation templates

A template is an ordinary animated `.nvp` document with one extra entry in its zip archive,
`template.json`, that names its **settings**: the parts a person fills in (texts, pictures,
colours, numbers, a length, on/off switches) and the layers each one drives. Programs that do not
know the entry open the file as a plain document. The format follows the meme templates
(docs/MEMES.md) but is general: a setting may drive several layers and several kinds of part.

```json
{
  "format": "norsevecpixel-template",
  "version": 1,
  "id": "bar-lower-third",
  "name": "Bar lower third",
  "description": "Name and role slide in on a bar at the bottom left.",
  "category": "lower-thirds",
  "tags": ["name", "interview"],
  "size": [1920, 1080],
  "poster": 2.0,
  "params": [
    {"id": "name", "label": "Name", "kind": "text",
     "targets": [{"layer": 4, "what": "text"}], "default": "Ada Example"},
    {"id": "bar", "label": "Bar colour", "kind": "colour",
     "targets": [{"layer": 2, "what": "fill"}], "default": "#1e6b3a"},
    {"id": "length", "label": "Length (seconds)", "kind": "duration",
     "targets": [], "default": 5.0, "min": 1.0, "max": 30.0}
  ]
}
```

| Field | Meaning |
|---|---|
| `format`, `version` | Always `norsevecpixel-template` and `1`. A higher version is refused ("please update"). |
| `id` | Lower-case letters, digits and `-`, at most 40 characters (other characters are dropped). |
| `name`, `description` | Shown in the gallery; at most 80 and 300 characters, no control characters. |
| `category` | `titles`, `lower-thirds`, `transitions`, `logo-reveals`, `social`, `slideshows` or `other` (unknown = `other`). |
| `tags` | Up to 16 ids, for the search. |
| `size` | Canvas size the template was made for (the document's own size wins). |
| `poster` | The moment (seconds) the gallery shows while the preview is not playing. |
| `params` | The settings, at most 32, in the order the form shows them. |

A setting:

| Field | Meaning |
|---|---|
| `id` | What agents use (`template_set_param`); unique (a second one gets `-2`). |
| `label` | What the form shows. |
| `kind` | `text`, `picture`, `colour`, `number`, `duration` or `toggle`. |
| `targets` | Up to 16 `{layer, what}` pairs (below). Every target must fit the kind; a `duration` has none. |
| `default` | Text, `#RRGGBB[AA]`, a number or `true`/`false`, matching the kind (else ignored). |
| `min`, `max` | Range of a `number` or `duration` (durations 0.25 to 600 seconds). |

Targets (`what`) and the kind they belong to:

| `what` | Kind | The layer must be | What a new value does |
|---|---|---|---|
| `text` | text | a text layer | The words are replaced; the look of the first letter is kept and the frame's fit applies. |
| `text_colour` | colour | a text layer | Every letter gets the colour. |
| `fill` | colour | a shape with a solid fill | The fill colour. |
| `stroke` | colour | a shape with a solid outline | The outline colour. |
| `fill_layer` | colour | a solid fill layer | Its colour (and alpha). |
| `picture` | picture | a picture frame | The picture goes into the frame (fitted as the frame says). |
| `visible` | toggle | any layer | Shows or hides it. |
| `prop:<id>` | number | a layer the property applies to | Layer opacity, fill opacity, a live filter or adjustment number (`prop:opacity`, `prop:fill_opacity`, `prop:filter/2` ...). When the property has keys, every key moves by the same amount, so the motion keeps its shape. |

A `duration` setting retimes the whole timeline: every key and the work area are scaled by the
new length divided by the old one.

Reading is careful: the manifest is at most 64 KB, a template file at most 256 MB, texts are
cleaned and cut, numbers that are not finite take their range, unknown kinds and `what`s drop
the target, and when the document is opened every target is checked against the document
(`TemplateManifest::check_against`): a target whose layer is gone or of another kind is left out
with a note, and so is a setting left with no target.

### In the program

The Effects persona's Library opens on **Templates**: a gallery with a search field and category
chips. Each tile is a still of the template's poster moment; under the pointer it plays. A click
makes a new document (a new tab) from the template. While the open document is a template, the
top of the tab shows its settings form: one row per setting (text fields apply when left,
colours, sliders apply when let go, switches, "Choose picture..."), **Export...** (the Render
Queue) and **Save as template...**. Every change is one undo step. **Import...** copies a
template file into the person's folder after checking it. The old animation presets are under
**Presets**.

The person's templates live in `~/.config/norsevecpixel/templates/` (`XDG_CONFIG_HOME`
honoured), one `.nvp` per template, named by its id. Saving a document that has no manifest
makes one: its text layers (top to bottom) and picture frames become settings, and the length
when the document is animated.

The built-in templates (15) are made in code (`crates/nvp-ui/src/animtemplates.rs`): own shapes,
own placeholder pictures drawn by a formula, the interface font; no outside pictures or fonts.

Previews: a worker thread ("template-previews", lower priority) builds each template SMALL (the
long side 192 px; shapes and text are drawn at that size, not shrunk afterwards), poses it at 12
moments and composites it with the CPU compositor; the UI thread only uploads the finished
pictures. Previews are kept in memory (at most 64 templates, oldest dropped) by template id, or
by path and modification time for files.

## Lottie

Lottie is a JSON animation format played by web and app players. Export and import were written
from the published format description; no code of any player or exporter was used. Nothing is
fetched from a file or the network: pictures are only read from `data:` addresses in the file.

| Part | Export | Import |
|---|---|---|
| Canvas, frame rate, in and out points | yes | yes (sizes up to 30000; rates outside 1 to 240 read as 30) |
| Shape layers: paths | yes (each path as `sh`) | `sh`, `rc`, `el`, `sr` (stars and polygons; still) |
| Solid fill and stroke, fill rule, caps, joins, miter, dashes | yes | yes |
| Linear and radial gradients (fill and stroke) | yes | yes (still) |
| Extra fills and strokes (Appearance) | yes, one group each | yes |
| Animated fill/stroke colour, stroke width, dash offset, trim start/end/offset | yes | yes (first fill and stroke of a group) |
| Shape keys (morphing paths) | yes, when every key has the same structure | yes |
| Trim paths, repeater | yes (repeater still) | yes (repeater still) |
| Layer transform: anchor, position (curved motion paths), scale, rotation, skew, opacity | yes, with keys | yes, with keys |
| Hold, linear and eased keys | yes; springs, bounces and back eases are written as one key per frame | yes (both key styles of the format) |
| Groups | as precompositions | precompositions become groups; parenting becomes a wrapper group carrying the parent's transform |
| Solid fill layers, pictures | solid layers; pictures as embedded PNG (up to 16 MP) | yes |
| Text | as shapes (outlines with the program's fonts) | text layers with the font's family name (place approximate) |
| Masks | add mode, inverted, opacity, expansion, animated paths | yes (other modes read as add, with a note) |
| Track mattes | alpha, luma, inverted | yes |
| Blend modes | the shared ones | yes |
| Adjustment and filter layers, effects, 3D, expressions, time remapping, audio | left out with a note | left out with a note |

Import limits: 64 MB per file, 4000 layers, 16 nested precompositions (a precomposition holding
itself is refused), 10000 keys per property, 20000 points per path, 64 MP per picture; numbers
that are not finite are refused.

## Animated SVG

File > Export with an `.svg` name offers **Animate (CSS)** when the document is animated (agents:
`file_export svg_animate: true`). The document is written as it is at the start of the work
area, and each layer whose position, rotation, skew, scale, anchor, opacity or visibility is
animated is wrapped in one group per animated channel. Each group has the value at the start as
an attribute (what players without CSS animation show) and a CSS `@keyframes` rule in a
`<style>` element. Keys map onto keyframes with the same `cubic-bezier` eases the program uses
and `step-end` for held keys; channels with springs, bounces, back eases, steps, curved motion
paths or auto-orient are written as one keyframe per frame. The animation loops when the
timeline loops. Other animated settings (colours, widths, shapes, masks ...) are written as they
are at the start, with a note.
