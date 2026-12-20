# Getting started

Norse Vecpixel is one program for vector, pixel and page-layout work. Everything you draw is a **layer** in a **document**, and every change can be undone.

## First steps

1. Press `Ctrl+N` (File > New) and pick a size from the gallery, or open a file with `Ctrl+O`. You can also drop files on the window.
2. Pick a tool in the column on the left. Hover for a short tip, middle-click for a longer description, press `F1` for the help page of the tool.
3. Draw. The Layers panel on the right lists what you made.
4. Save with `Ctrl+S` (the `.nvp` format keeps layers, text, shapes and snapshots) or export a picture with File > Export.

## Finding things

- Press `Ctrl+K` to open the [command palette](topic:command-palette): type a few letters of any menu item or tool and press Enter.
- The [personas](topic:personas) at the top (Vector, Pixel, Layout and Effects) switch the tools and panels to the kind of work you are doing: Effects adds a timeline for [animation and video](topic:effects-and-animation). For a captioned picture start from New Document, category Meme, see [memes](topic:memes).
- Panels can be dragged around; save arrangements as [workspaces](topic:workspaces).

## Several documents

Every document has a tab at the top. Closing a tab or the program asks about unsaved changes. If the program ever stops unexpectedly, unsaved work is offered back at the next start (see [troubleshooting](topic:troubleshooting)).

## Language and text direction

Preferences > Interface > **Language** changes the language of the menus, panels and buttons at once (documents are not touched). The default is the language of your system; a menu, panel or button that is not translated yet shows English. **Text direction** can follow the language, or force left to right or right to left; right to left swaps the sides of the tool column and the panels and starts the bars at the right edge. Translators: see the localisation guide in the project's docs.

## Updates

Help > Check for Updates… asks GitHub whether a newer version exists; Help > About shows the answer, and a new version is installed only when you press Download and Install (it is checked against a signature first). The program never checks by itself. When your version is more than 60 days old it may ask once whether it may look: **Check now** makes one request to api.github.com without any identifier, **Ask me later** asks again in a week, **Never check automatically** stops the question. The same switch is in Preferences > General.
