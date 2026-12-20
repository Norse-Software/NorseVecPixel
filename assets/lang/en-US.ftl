# Norse Vecpixel interface text, English (the source of every message).
#
# Rules for messages: see docs/LOCALISATION.md. In short: one id per piece of text, written
# area-thing (menu-file); an attribute (.tooltip, .description) belongs to the text it explains;
# variables are written { $name } with underscores; a number that must follow the language's
# separators is passed already formatted. English wording changes here, nowhere else.

## Menu bar (the titles of the top-level menus)

menu-file = File
menu-edit = Edit
menu-document = Document
menu-text = Text
menu-vector = Vector
menu-pixel = Pixel
menu-layer = Layer
menu-view = View
menu-window = Window
menu-plugins = Plugins
menu-help = Help
menu-folded = Menu

## Personas (the segmented control at the top)

persona-vector = Vector
    .description = Shapes, pens, text and colour: draw and edit vector artwork.
persona-pixel = Pixel
    .description = Paint, retouch, select and filter pixels.
persona-layout = Layout
    .description = Page layout: text frames that flow, tables, picture frames, pages, master pages and PDF.
persona-effects = Effects
    .description = Motion graphics: animate any property on a timeline, play it back and export frames.

## Language and direction (Preferences)

language-auto = System language
direction-auto = Follow the language
direction-ltr = Left to right
direction-rtl = Right to left

## Preferences

prefs-title = Preferences
prefs-page-general = General
prefs-page-interface = Interface
prefs-page-performance = Performance
prefs-page-recovery = Recovery
prefs-page-folders = Folders
prefs-page-pen = Pen and tablet
prefs-page-agents = Agents
prefs-start-folders = Where the Open and Place windows start the first time, and Save and Export:
prefs-open-from = Open from
prefs-save-to = Save to
prefs-start-note = After that they start where you last were.
prefs-undo-steps = Undo steps
    .tooltip = How many steps Undo can go back in each document
prefs-recent-files = Recent files
prefs-welcome-tour = Show the welcome tour at start
prefs-link-brush = Link brush size across tools
    .tooltip = Brush, Eraser, Clone, Heal and the retouch tools use one size. Off: each tool keeps its own size, like the rest of its brush.
prefs-resampling = Resampling
    .tooltip = How pixels are mixed when a transform is applied for good and when a picture is resized
prefs-own-file-windows = Use the program's own file windows
    .tooltip = Instead of the system's file chooser
prefs-interface-scale = Interface scale
prefs-look = Look
prefs-look-note = System follows the desktop's light or dark setting.
prefs-colours = Colours
prefs-colours-note = High contrast has one set of colours of its own.
prefs-layout = Layout
prefs-text-rendering = Text rendering
    .tooltip = How the letters of menus, panels and buttons are drawn (documents are not affected)
prefs-tooltip-delay = Tooltip delay
prefs-view-note = Rulers, grid and snapping are in the View menu.
prefs-language = Language
    .tooltip = The language of menus, panels and buttons. Documents are not changed.
prefs-direction = Text direction
    .tooltip = Right to left puts the tool column and the panels on the other side and runs rows from the right.
prefs-language-note = A language that is not finished shows English for the missing text.

## New Document

newdoc-title = New Document
newdoc-subtitle-start = Pick up where you left off, or choose a size to begin
newdoc-search = Search sizes
newdoc-search-name = Search
newdoc-custom-size = Custom size
newdoc-orientation = Orientation
newdoc-portrait = Portrait
newdoc-landscape = Landscape
newdoc-units = Units
newdoc-resolution = Resolution
newdoc-page-size = Page size
newdoc-width = Width
newdoc-height = Height
newdoc-keep-proportions = Keep the proportions when one side changes
newdoc-colour-format = Colour format
newdoc-colour-profile = Colour profile
newdoc-transparent = Transparent
newdoc-transparent-name = Transparent background
newdoc-save-size-as = Save this size as
newdoc-preset-name = Preset name
newdoc-save-preset = Save to My Presets
newdoc-create = Create Document
newdoc-cancel = Cancel
newdoc-size-line = { $width } x { $height } px   ({ $megapixels } megapixels)
newdoc-pages-note = Pages, margins and bleed are set up in the Pages panel once the document is open.

## Status bar

status-gpu = GPU: { $name }
status-bits-16 = 16 bit
status-bits-32 = 32 bit
status-hdr-exposure = HDR exposure
    .tooltip = Exposure for looking at the picture; the picture itself is not changed
status-rotation-name = Canvas rotation, click to reset
status-rotation-tip = The view is turned. Click to turn it back to 0°{ $shortcut }
status-agents = Agents { $count }
    .name = Agents
    .tooltip = Agents may control this program. Click to see what they did or to stop them.
status-canvas-too-large = Canvas too large (more than 200 000 px per side)
status-long-canvas = Long canvas: shown at { $percent } of its size, zoom in for every pixel
status-layers-too-large = { $count ->
    [one] { $count } layer is too large to show
   *[other] { $count } layers are too large to show
}
status-gpu-over-budget = GPU memory over the limit
status-mask-view = MASK VIEW
status-navigation-hint = Scroll to pan · Ctrl+scroll to zoom · Middle or right button drags the canvas

## Effects timeline

timeline-empty = Open or create a document to animate it.
timeline-to-start = Go to the start of the work area
timeline-prev-key = Previous key
timeline-prev-frame = Previous frame
timeline-play = Play
timeline-pause = Pause
timeline-play-tip = Play or pause (Space)
timeline-next-frame = Next frame
timeline-next-key = Next key
timeline-to-end = Go to the end of the work area
timeline-frame-prefix = Frame{ " " }
timeline-current-frame = Current frame
timeline-loop = Loop
timeline-loop-name = Loop playback
timeline-autokey = Auto-key
    .tooltip = When on, changing any property at the playhead makes a key
timeline-ease = Ease
timeline-ease-tip = Easy ease the selected keys (F9)
timeline-fps-name = Frames per second
timeline-duration-name = Duration in seconds
timeline-real-fps = { $fps } fps shown
timeline-stop = Stop
timeline-stop-name = Stop writing frames
timeline-writing = Writing frame { $done } of { $total }
timeline-render = Render...
timeline-render-name = Open the render queue
    .tooltip = Videos, animated pictures and picture sequences of the timeline
timeline-add-sound = Add sound...
timeline-add-sound-name = Add a sound file at the playhead
    .tooltip = WAV, FLAC, Ogg Vorbis or MP3; plays with the timeline and goes into videos
timeline-ram-preview = RAM preview
timeline-ram-empty = Keeps frames of the work area on the graphics card so playback shows every frame
timeline-ram-kept = { $count ->
    [one] { $count } frame kept on the graphics card
   *[other] { $count } frames kept on the graphics card
}
timeline-export-frames = Export frames...
timeline-export-frames-name = Export the work area as PNG frames
    .tooltip = Writes every frame of the work area as a numbered PNG file
timeline-more = More...
timeline-more-name = More timeline commands
    .tooltip = Export frames, add a sound and RAM preview (the row is too narrow for them)
timeline-simple = Simple
timeline-pro = Pro
timeline-layout-name = Simple or Pro layout
    .tooltip = Pro adds the graph view
timeline-view-graph = Graph
timeline-view-keys = Keys
