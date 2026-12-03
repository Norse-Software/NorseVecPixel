# Text and typography

## Typing

Choose the Text tool (`T`) and click the canvas. You type directly on the page; a window sets font, size, colour and spacing. `Ctrl+B` and `Ctrl+I` format the selected letters. `Esc` or `Ctrl+Enter` finishes; clicking elsewhere also finishes.

To edit existing text, press on it with the Text tool, or double-click it with any other tool: the caret goes where you clicked. Drag to select letters, double-click selects a word, triple-click a line and `Ctrl+A` all of the text.

## The Text window

The top of the window always shows the character settings: font, size, style (bold, italic, underline, strike-through), colour, alignment, letter spacing and line spacing. They never scroll out of view. Below them, tabs hold the settings used less often, one group at a time: Effects (outline and shadow), Paragraph (indents, spacing, lists, tabs, drop caps, hyphenation and the baseline grid), Frame (wrap width, fixed size, columns, insets, vertical alignment, linked frames), Fields (page numbers, title, author, date, footnotes) and OpenType (features of the font).

The size slider runs from 6 to 1000 px with equal steps for equal factors; type up to 2000 px (or as little as 4 px) in the field, or pick a standard size from the list next to it. Letter spacing goes from -20 to 200 px and line spacing from 0.7 to 3.0; both sliders give the usual values (0 px, 1.0 to 1.2) plenty of room.

## Outline and shadow

New text has no outline and no shadow. Switch them on in the Effects tab. The outline has a colour and a width. The shadow has a colour and a direction dial: press or drag on the dial to point the way the shadow falls (0 degrees is to the right, 90 down; Shift snaps to 15 degree steps), or type the angle in the field next to it. Distance, Blur and Opacity are sliders with number fields; the opacity is the alpha of the shadow's colour.

## Text colour

The colour button in the Text window and in the Text tool's options bar opens the full colour picker (wheel, sliders, recent colours, swatches). The `#RRGGBB` field next to it takes a typed or pasted colour code (`Ctrl+V`, or right-click > Paste); a pasted code replaces the old one, and `Enter` applies it. The colour goes to the selected letters, or to all of the text when nothing is selected: then letters that had a colour of their own, or got one from a paragraph or character style, take the new colour too. The button shows the colour of the selected letters, or of the first letter. The canvas follows while you pick; each pick is one undo step, and Cancel in the Text window takes all changes of the editing back.

## Frames

The Text Frame tool (`F`) draws a fixed frame. Frames can have columns, insets and vertical alignment. Link frames with the red plus at the corner of a frame whose text overflows; the story flows on into the next frame. Layers can make text wrap around them (Transform panel).

## Paragraphs and styles

Paragraph settings include alignment, indents, spacing, tabs, drop caps, hyphenation (several languages), widows and orphans, rules and shading. The Text Styles panel stores paragraph and character styles; changing a style updates all text that uses it.

## Fonts

The font list shows each name in its own face, in two parts: Most used (up to ten fonts, the most used first) and All fonts (every installed font). Type to search; Enter takes the first match. OpenType features (ligatures, small caps, stylistic sets) are listed for the font in use. Document > Font Manager shows used and missing fonts and replaces them.

## Long documents

Fields such as page numbers, title and cross references; tables of contents, indexes and footnotes are generated from the text (Text menu). Tables have their own layer and tool. Text can follow a path or fill a shape (Text menu).

See also [export and slices](topic:export-and-slices) for how text ends up in a PDF.
