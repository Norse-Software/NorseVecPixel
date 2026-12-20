# Tips for performance

- **Bit depth costs memory.** 16-bit uses twice and 32-bit four times the memory of 8-bit. Use them when you need the range.
- **Huge canvases** (larger than the graphics card's texture limit) are shown as a reduced copy; the status bar says so. Zooming in shows the real pixels.
- **Texture limit**: Preferences > Performance can cap how much graphics memory hidden layers may use.
- **Processor threads** for the CPU work (export, filters) are set in Preferences > Performance. The default (0, "automatic") uses all cores but two, so the window, the desktop and other programs stay quick while the program works; type a number to use exactly that many (for example all of them when nothing else runs).
- **Background work** that you do not wait for (the sharp redraw of a zoomed view, previews in the file windows, the file size estimate in the Export window) runs at a lower priority, so it gives way to the window and to other programs and uses the free cores when nothing else needs them.
- **Undo steps**: Preferences lowers or raises how many are kept per document.
- **Live filters** such as large blurs, median and lens blur are heavier than adjustments. When a document gets slow, hide or merge heavy filter layers (Layer > Merge) or apply them for good from Pixel > Filters.
- **Autosave** runs on the interface thread; for very large documents choose a longer interval.
- **Sharp zoom**: a document that contains a few filters (pixelate, median, lens blur) shows enlarged pixels instead of sharp vectors at high zoom. A Cutout layer stays sharp only up to a zoom where its region disc (1 + edge simplicity pixels) reaches 16 screen pixels. A Lens Flare layer is worked out for every screen pixel, so it looks the same at any zoom. A Sticker Outline layer stays sharp until its border, magnified, would be wider than about 2000 screen pixels; its cost grows with the logarithm of the width, so a 256 pixel border is only a few passes more than a 16 pixel one.
- Close unused tabs: every open document keeps its history in memory.

See also [troubleshooting](topic:troubleshooting).
