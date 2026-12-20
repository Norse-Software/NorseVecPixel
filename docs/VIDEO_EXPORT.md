# Video export, the render queue and timeline sound

This page describes how the timeline of the Effects persona becomes a file, which formats are
built in and why some are not, how sound gets into a video, and how playback stays smooth.

## Formats

| Format | Name (API) | Alpha | Sound | Encoder |
|---|---|---|---|---|
| PNG sequence | `png-seq` | yes | `.wav` beside | built in (png crate), 8 or 16 bit |
| TIFF sequence | `tiff-seq` | yes | `.wav` beside | built in, 8 or 16 bit |
| OpenEXR sequence | `exr-seq` | yes | `.wav` beside | built in, linear float (16-bit half from the GPU path) |
| Animated GIF | `gif` | 1-bit | `.wav` beside | built in (gif crate, NeuQuant per frame on worker threads) |
| Animated PNG | `apng` | yes | `.wav` beside | built in (png crate) |
| Animated WebP | `webp-anim` | yes | `.wav` beside | built in, lossless VP8L, changed rectangles only |
| ProRes 4444 (.mov) | `prores4444` | yes (16 or 8 bit) | yes (PCM) | built in (vendored pure-Rust writer, feature `prores`) |
| AV1 in MP4 | `mp4-av1` | no | through the system's ffmpeg, else `.wav` beside | rav1e, or the graphics card's AV1 encoder |
| AV1 in WebM | `webm-av1` | yes | through the system's ffmpeg, else `.wav` beside | rav1e (two streams) |
| AV1 in Matroska | `mkv-av1` | yes | yes (PCM) | rav1e (two streams) |
| VP9 in WebM | `webm-vp9` | yes | yes (Opus) | the system's ffmpeg with libvpx only |
| H.264 in MP4 | `mp4-h264` | no | yes (AAC) | the graphics card's encoder or the system's ffmpeg only |
| HEVC in MP4 | `mp4-hevc` | no | yes (AAC) | the graphics card's encoder or the system's ffmpeg only |
| FFV1 in Matroska | `mkv-ffv1` | yes | yes | the system's ffmpeg only |

`nvp_video::format_available` says per format whether this machine can write it and, if not,
why; the render queue greys such formats out with that reason.

### AV1 with alpha

AV1 has no alpha plane. WebM and Matroska carry alpha the way VP9 alpha is carried: a second
AV1 stream (full range, its luma is the alpha) travels with each frame as `BlockAdditional`
with `BlockAddID` 1 in a `BlockGroup`, and the track says `AlphaMode` 1 and
`MaxBlockAdditionID` 1. Players that ignore block additions show the colour stream; players
that read them (browsers that already do so for VP9) get the transparency. Few players show
AV1 alpha today, so for a transparent video meant for other programs ProRes 4444 is the safe
choice, and for the web VP9 WebM through the system's ffmpeg.

### ProRes 4444

Written by a pure-Rust encoder vendored in `third_party/oxideav-prores` (MIT, written from the
public SMPTE RDD 36 document; one fix to the chroma order is noted in its `VENDORED.md`). It is
a cargo feature (`prores`, on by default) so a build can leave it out. ProRes is a name and a
format of another company; its licensing program covers products that carry its name and
certified decoders. This program writes the published bitstream and calls the format by its
technical name in the format list; whether to ship it in a given product is a decision for the
publisher, which the feature switch leaves open.

### Patent-encumbered codecs are never shipped

H.264, H.265 (HEVC) and AAC are covered by patent pools. The program contains no encoder for
them. They are offered only:

* through the graphics card's own encoder (NVIDIA NVENC), reached at run time through the
  driver's `libnvidia-encode.so.1`, which comes with the driver, never with the program
  (cargo feature `nvenc`; the function table is filled from the published SDK header, MIT);
* through an `ffmpeg` executable the person installed themselves (`NORSEVECPIXEL_FFMPEG`
  names another one), found on `PATH` at run time and never bundled.

When neither is there the formats are greyed out with the reason. AV1, VP9, Opus, PNG, GIF,
WebP, FFV1 and PCM sound are royalty-free.

## Review of a pure-Rust codec collection

A published collection of pure-Rust audio and video crates (a "craft" library set, dual MIT OR
Apache-2.0) was reviewed for use here:

* **Licence:** fine (MIT OR Apache-2.0).
* **Patents:** its H.264, HEVC and AAC encoders would bring the patent exposure above into the
  program itself, so they can never be used. Its VP9, AV1 and Opus parts are royalty-free.
* **Decision:** not adopted now. It is a young monorepo of a few hundred crates at version
  0.1, only reachable as a git dependency, without a patent statement and without a release
  history; the royalty-free parts it offers are already covered here (rav1e for AV1, the
  system's ffmpeg for VP9 and Opus). Its VP9 encoder may be worth another look once it is
  published as a versioned crate, because a built-in VP9 encoder would give WebM with alpha
  without ffmpeg.

## Performance

* **Frames on the GPU.** A queued job composes its frames with its own compositor on the
  program's graphics device. The document is posed in place for each frame (`pose_into`), so
  layers that do not move keep their textures on the card. A frame is turned into sRGB RGBA8
  by one shader pass and copied into one of three staging buffers (`nvp_gpu::FrameReader`),
  whose map is requested at once; the next frames are composed while earlier ones are copied
  back. Nothing is allocated per frame.
* **Pipelined encoders.** `nvp_video::pipeline` keeps the frame source on one thread,
  colour conversion and per-frame compression (ProRes slices, GIF palettes, PNG files) on a
  pool of workers, and the muxer in order on the export thread, with a fixed pool of frame
  and result buffers.
* **NVENC-friendly.** With the graphics card's encoder the frames go from the read-back
  straight into the encoder's input buffers; no extra copies.
* Headless runs (no graphics device) draw frames with the reference renderer, which gives the
  same picture on every machine and is slower.

The ignored test `perf_video` in `nvp-ui` measures it
(`cargo test -p nvp-ui --release perf_video -- --ignored --nocapture`): compose plus read-back
alone, and each built-in encoder, at 1080p and 4K.

## Sound

Sound files (WAV, FLAC, Ogg Vorbis, MP3; pure-Rust decoders: own WAV reader, claxon, lewton,
nanomp3) are kept inside the `.nvp` as they came (`audio/<id>.<ext>` entries) with where they
play on the timeline, an offset into the sound, a length, a gain and a mute switch. The
timeline shows each clip as a waveform row; dragging a clip moves it (one undo step).

The clips are mixed at 48 kHz stereo by `nvp_video::audio::mix` (Catmull-Rom resampling, a pure
function of the clips and the range), so playback and export hold the same samples. ProRes MOV
and Matroska store the mix as PCM; WebM and MP4 get it through the system's ffmpeg (Opus or
AAC) when there is one; otherwise a `.wav` of the same length is written beside the file.

Playback of sound needs the system sound library and is built only with the cargo feature
`audio-playback` (cpal). The sound follows the playhead: it starts from the playhead when
playback starts, and starts again from the playhead when the picture and the sound drift more
than two frames apart (a jump, a dropped frame, an edit of the sound).

## RAM preview

While the timeline plays, each frame the window composes is kept on the graphics card as an
RGBA8 texture, and a worker with its own compositor fills the rest of the work area in the
background. Kept frames are shown by decoding them into the display (well under a millisecond),
so playback runs at full speed whatever the document holds. The kept frames belong to one
state of the document (tab, history step, animation generation, canvas size); any change, also
a live drag that has no history step yet, drops them. The budget is 2 GB of graphics memory
(258 frames at 1080p, 64 at 4K). The timeline's "RAM preview" switch turns it off.

## The render queue

File > Render Queue (and "Render..." in the timeline): choose a format, the frames (work area
or the whole timeline) and the folder; "More formats and settings" shows every format, the
quality and the transparency switch. Jobs run one after the other on a worker thread with
progress, frames per second, time left and Cancel. Each job keeps a copy of the document made
when it was added. Agents use `render_queue_add`, `render_queue_list`, `render_queue_cancel`
and `video_export`; headless runs take a list of jobs with `--render-queue jobs.json`.
