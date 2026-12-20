# Effects: the template gallery

A template is a finished animation with a short list of **settings**: the words, pictures, colours, numbers and length a person fills in. It is the fastest way to a result: pick, fill in, render.

## Using a template

1. In the Effects persona open the **Library** and choose the **Templates** tab.
2. Browse or search. Categories are titles, lower thirds, transitions, logo reveals, social, slideshows and other. Hover a tile to see it play.
3. Click **Use**. The template opens as a new document in a new tab; your open document is not touched.
4. Fill in the form at the top of the gallery: type text and press Enter or leave the field, pick colours, move the sliders, choose pictures with Choose picture..., switch parts on or off. Each setting is one undo step.
5. Press Space to play, then render with Export... (it opens the render queue).

The built-in templates are drawn by the program itself (own shapes, own placeholder pictures, the interface font), so they carry no one else's artwork. They include two title styles, two lower thirds, a colour wipe, a circle reveal, stripes, two logo reveals, a quote card, a story announcement, a follow card, a ring countdown, a three-picture slideshow and a slow zoom.

## The Length setting

Most templates have a **Length** setting. It scales every key of the template, so a five second title can become eight seconds and the move simply plays slower.

## Making your own

Build any animation, then use **Save as template...** in the gallery. The program looks at the document's texts, picture frames and length and makes a form from them; you can edit the manifest afterwards. Templates are saved to your own folder, `~/.config/norsevecpixel/templates/`, or to a path you choose, and they appear in the gallery. **Import...** adds a template file someone gave you.

A template is an ordinary `.nvp` document with one extra entry, `template.json`, so programs that do not know the entry open it as a plain animation. The format is described in the project's `docs/TEMPLATES.md`.

## Tips

- Names that are too long for the layout will overflow: shorten them, or use the template's text size setting if it has one.
- A picture setting keeps the whole picture, so you can still move it inside its frame afterwards.
- To make a slideshow longer, use the Length setting before you add more pictures.
