# Effects: render queue and video export

An animation leaves the program as a sequence of pictures, an animated picture or a video. Everything goes through the **render queue**.

## Starting a render

- **Render...** in the timeline header, or File > Render Queue, opens the window.
- Pick a **format**, the frames (the work area, the whole length or a range), a file or folder, and add the job to the queue. Jobs run one after the other with progress, an estimate of the time left and Cancel. A job keeps its own copy of the document, so you can go on editing.
- The window is simple by default; **More formats and settings** shows the rest.

## Formats

| Format | Good for |
|---|---|
| PNG, TIFF or OpenEXR sequence | Moving the frames to another program; EXR keeps values above white |
| Animated GIF, APNG, WebP | Short loops for web pages and chats |
| ProRes 4444 | Editing, with an alpha channel |
| AV1 in MP4, WebM or Matroska | Small files for the web; WebM and Matroska can carry alpha |
| VP9 with alpha, FFV1 (lossless) | When you have an `ffmpeg` installed |
| H.264 and HEVC | Only when your graphics card can write them, or an `ffmpeg` you installed can; the program never builds these in itself |

The window tells you why a format is greyed out.

## Speed

Frames are composited on the graphics card and read back in a ring of buffers, then encoded by a pool of worker threads, so the card and the processor work at the same time. A still picture sequence is limited by disk speed; the built-in AV1 encoder is the slowest option and is the limit for AV1 renders. A hardware encoder (H.264, HEVC or AV1 on your card) is much faster.

## Sound

Sound clips on the timeline are mixed into the file where the format can hold them, see [audio](topic:effects-audio). Where it cannot, a `.wav` is written beside the file.

## Other ways out

- **Export frames** in the timeline header writes the work area as numbered PNG files into a folder.
- File > Export Lottie... and the animated SVG option write vector animations, see [Lottie and animated SVG](topic:effects-lottie).
- Headless: `norsevecpixel --render-queue jobs.json` renders a list of jobs without a window, and agents use `render_queue_add` and `video_export`.

## If a render looks different from the viewer

It should not: the render uses the same compositor and the same pose. If you see a difference, it is a bug; please report it with the document (Help > Report a Problem).
