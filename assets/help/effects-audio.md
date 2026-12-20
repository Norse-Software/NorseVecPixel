# Effects: sound

A document can hold sound clips. They play with the timeline and are mixed into rendered video.

## Adding sound

Use **Add sound...** in the timeline. WAV, FLAC, Ogg Vorbis and MP3 files are read. The clip appears as a row with its waveform. Files can be up to an hour long and eight channels; larger ones are refused with a message.

## Working with clips

- Drag a clip along the timeline to move where it starts. Each drag is one undo step.
- Each clip has a gain in decibels and a mute switch, and a start offset and a length that trim it.
- Sound belongs to the **main timeline**. Layer clocks, speed and remap do not change it ([time](topic:effects-time)).
- The clips are stored inside the `.nvp` file, so the project is one file.

## Playing

Sound playback is a build option: when your copy was made without it, the timeline plays silently and the clips are still mixed into renders. When it is on, the sound restarts from the playhead if it drifts by more than two frames.

## In renders

The mix is 48 kHz stereo. ProRes and Matroska files carry it as PCM. For WebM and MP4 the program needs your own `ffmpeg` to add the sound track; without it a `.wav` is written beside the video, ready to drop into an editor.

## Markers as a score

Put a marker on every beat of a piece of music (`M` while it plays), then use the markers as snap points when you place keys. Shift+J and Shift+K jump between them.
