# Share presets and deep frying

Share presets turn the picture into a file that fits a chat, a post or a sticker pack. They are used by the agent commands `meme_export` and `meme_batch` (list them with `meme_targets`); **Edit > Copy Meme** puts the whole picture on the system clipboard as PNG, ready to paste into a chat.

| Target | What it writes |
|---|---|
| Chat | JPEG, long side at most 2048 px, the highest quality that stays under 1 MB |
| X post | JPEG, long side at most 4096 px, under 5 MB |
| Telegram sticker | PNG, long side exactly 512 px, transparent background |
| WhatsApp sticker | 512 x 512 on transparent padding, under 100 KB (see below) |
| Discord sticker | PNG, exactly 320 x 320, under 512 KB |
| Original | The whole canvas as PNG |

**The figures are defaults, not promises.** The Chat and X limits are not taken from a service's own rules and are marked unconfirmed in `meme_targets` (`confirmed: false`). The sticker figures follow the services' published sticker rules when this was written; services change them, so check the current rules before relying on them.

**WhatsApp wants a lossy WebP.** The program can only write lossless WebP, so for WhatsApp it writes a palette-quantised PNG of the right size and byte limit and says so in the result. Convert it to WebP with another tool.

## How the byte limit is met

One search serves every target: it looks for the highest JPEG quality, or the most palette colours of an indexed PNG, whose file is still under the limit, and reports what it chose ("quality 71", "64 colours"). When even the lowest setting is too big the result says so (`fits: false`) instead of pretending.

## Deep frying

`meme_deep_fry` (strength 1 to 10) boosts colour and contrast and re-encodes the pixels of a layer as JPEG over and over, for good, as one undo step. The same look can be added to an export with `deep_fry` on `meme_export` and `meme_batch`, which leaves the document alone. It is deterministic: the same picture and strength always give the same result.

## Batches

`meme_batch` fills named text layers with rows of captions and writes one file per row (`meme-001.png`, `meme-002.png` ...), then puts the document back as it was. It works in the headless program too.

## Animated targets

`meme_export_animated` (and **Export animated...** in the Meme window) writes an animated meme or sticker. List the targets with `meme_animations`.

| Target | What it writes |
|---|---|
| Chat | Animated GIF, long side at most 480 px, under 5 MB (a default, unconfirmed) |
| X post | Animated GIF, long side at most 720 px, under 15 MB |
| Telegram video sticker | WebM VP9 with transparency, long side exactly 512 px, under 256 KB, at most 3 s, at most 30 frames per second (needs the system's ffmpeg) |
| WhatsApp animated sticker | Animated WebP, exactly 512 x 512, under 500 KB (see below) |
| Discord sticker | Animated PNG, exactly 320 x 320, under 512 KB |
| GIF, WebP, APNG | The whole canvas, at most 1080 px, no limit |
| Video (MP4) | H.264 when the graphics card or the system's ffmpeg has an encoder, else AV1 |

**The figures are defaults.** The chat figures, the WhatsApp length and rate and the Discord length are not from a service's own rules and are marked unconfirmed (`confirmed: false`). Check the current rules before relying on them.

**WhatsApp wants a lossy WebP.** The animated WebP the program writes is lossless; it is made smaller with fewer colour steps, fewer frames per second and a smaller picture where the size is free, and the result says so. If the service refuses it, convert it with another tool.

**How the limit is met.** The frames are composed once and kept at the target's size. The search then tries settings from the smallest to the best (picture size, frames per second, colour steps; quality for video) and keeps the best one whose file is under the limit, reporting what it chose ("60 % size, 15 frames per second, 128 colour steps"). Sticker sizes never change: only the rate, the colours or the quality do. An animation longer than a target's longest length is cut. When even the lowest setting is too big the result says so (`fits: false`).
