# Memes: templates, caption looks and fonts

A meme is a picture with words on it. In Norse Vecpixel it is an ordinary document: the picture sits in a picture frame, every caption is a text layer, and nothing is baked in. You can change the words, the font, the colours or the picture at any time, and undo any step.

## The Meme window

Window > Meme (or the Make a meme tile on the start screen) is one short list, top to bottom: **Layouts** (pick one; the list folds away once a meme is under way), **Captions** (one field per box, Tab goes to the next, Edit types on the canvas), **Picture**, and **Export** (Export, Copy meme; for an animated meme the share targets and Export animated). Everything you need less often is under **More**: caption styles, caption animations and the animated sticker, and saving your own template.

## Templates

A template is a finished layout with placeholder art and placeholder words. Choose one in the template gallery (New Document, category Meme), then put your own picture in the picture frame and type over the captions. The built-in templates are layouts only; they hold no famous photographs.

| Template | What it is |
|---|---|
| Top and bottom | One picture, a caption across the top and one across the bottom (square) |
| Top and bottom, wide | The same on a 16:9 page |
| Caption bar above | A white bar with a sentence above the picture |
| Caption bar below | The picture, then a white bar with a sentence |
| Black frame with title | A picture in a thin white frame on black, with a title and a small line |
| Rows: no / yes | Two rows, picture left and words right |
| Two by two grid | Four pictures, each with its own caption |
| Four-step ladder | Four rows that grow from small to big |
| Pair with a title | Two pictures under a title, each with a caption |
| Labels on a picture | One picture with three labels and arrows |
| Speech bubble | A picture with a speech bubble |
| Three-panel strip | A comic strip of three panels with a note on each |
| Before and after | Two pictures with a label in the corner of each |
| Picture with subtitle | A wide picture with a film-style subtitle |

The placeholder pictures are simple flat scenes drawn by the program. Replace them: select a picture frame and use Place, or drop a picture file on the window while the frame is selected. The frame keeps the whole picture, so you can move and zoom it inside the frame and nothing is cut away for good.

## Captions that fit

Every caption box of a template is a fixed text frame with a fit. The words are drawn at the largest size, up to the size the template gives, at which they show whole inside the box without breaking a word; longer words get smaller letters, and the outline of the Classic look stays in proportion. The size you set is kept, so nothing is lost when you edit. Turn the fit off or change its range in the Meme panel.

## Caption looks

A look is a named set of text settings. Choose one in the Meme panel to restyle every caption at once; the words stay.

- **Classic**: heavy white capitals with a black outline (Anton). The outline is 8 percent of the letter size.
- **Condensed**: bold condensed capitals with an outline (Oswald). Fits longer captions.
- **Headline**: tall white capitals with a thin outline (Bebas Neue). Good for titles and labels.
- **Bar**: dark text for a white bar (Oswald), left aligned.
- **Subtitle**: bold white text with a thin outline (Oswald).
- **Comic**: rounded comic lettering (Comic Neue bold).
- **Plain**: dark text without effects (Oswald).

The looks are also in the document's style sheet as paragraph styles named "Meme: Classic" and so on (font, weight, colour and alignment). Classic, Condensed and Headline are meant for capital letters, and the placeholder words of the templates are typed that way; the caption shows the letters you type, so type capitals to keep the look.

## Fonts that ship with the program

These fonts are part of the program, so a meme looks the same on every computer and needs nothing installed:

- Anton
- Oswald (all weights in one file)
- Bebas Neue
- Comic Neue (regular and bold)

They are free fonts under the SIL Open Font License 1.1; the licence texts are in Help > About > Licences. They appear in the font list next to the fonts of your system. They never replace your system's own default fonts.

The widely known heavy meme typeface is a commercial font and is not included. If you have it installed you can use it by name, but a document that names it will look different on a computer without it (the Font Manager lists such fonts as missing).

## Using your own pictures

The program does not download or bundle meme pictures. Use pictures you made or have the right to use. Many photographs of people and many well-known meme pictures are protected, and publishing a person's likeness or using a picture commercially can need permission. The program does not check this for you.

## For agents

Everything above is reachable through the command registry: `text_add` and `text_set` take the font, colour, outline, shadow, alignment and spacing of a look, `text_frame_set` makes a fixed caption box, `meme_fit` and `meme_style_set` fit and restyle captions, `meme_make` builds a meme from a template, `frame_add`, `frame_set` and `frame_set_picture` make and fill a picture frame, and `style_add` and `style_apply` work with the style sheet. In a headless run add `--font-dir` for your own fonts; the fonts above are always available.

## Animating a meme

Open a meme and open **More** in the Meme window: the **Animation** section is there. Click a move and it is put on every caption box in one step (undo takes it back whole):

| Move | What it does |
|---|---|
| Pop in | The caption grows in with a little overshoot and holds. |
| Typewriter | The letters appear one by one. |
| Shake | The caption trembles, round and round. |
| Slide up | The caption rises into place and fades in. |
| Pulse | The caption swells and shrinks, round and round. |
| Wave | The letters bob up and down in a travelling wave. |
| None | Takes the animation off again. |

**Length** is 1 to 6 seconds and **Loop** decides whether the animation plays round and round (the default) or once. Shake, Pulse and Wave end exactly where they began, so a loop has no jump. Preview plays it on the canvas; the keys are ordinary keys and text animators, so the Effects persona shows them on the timeline and every one can be edited. The six animated templates in the Meme window (names ending in a move) come with an animation already on.

**Animated sticker** outlines the selected layer with the die-cut border and makes it pulse, on a square canvas.

**Export animated** (in the main part of the window once there is an animation) writes the animation for a target (chat or X as GIF, Telegram video sticker as WebM, WhatsApp and Discord stickers, plain GIF, WebP, APNG or MP4). See "Share presets and deep frying" for the limits and how they are met. For agents: `meme_animate`, `meme_animated_sticker`, `meme_animations` and `meme_export_animated`.

## Memes from a GIF

Open an animated GIF, APNG or animated WebP (File > Open). It arrives as one layer per frame, named like "Frame 3 (40 ms)". In the Meme window click **Use as animation**: the frame layers become one frame layer on the timeline, the frame rate is the coarsest one that gives every delay a whole number of frames (at most 100 per second), the length is the sum of the delays and it loops. Then click **Add captions to this picture** (or pick a layout: a layout makes a new meme, so use it for still pictures) and type the words; the captions are ordinary text layers above the frames, so they stay on every frame. **Export animated** writes a GIF, WebP, APNG or MP4 that plays at the original speed; with a target that has a byte limit the program lowers size, frames per second and colours until the file fits (frames are only dropped when the limit needs it).

A caption animation (More > Animation) on such a picture keeps the picture's own length.

For agents: `file_open`, `meme_use_as_animation`, `meme_captions_add`, then `meme_caption_set` and `meme_export_animated` (its `max_bytes` replaces the target's size limit).
