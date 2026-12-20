# Vendored: oxideav-prores 0.1.1

Source: crates.io `oxideav-prores` 0.1.1, MIT (see `LICENSE`, copyright the OxideAV authors).
Only `src/` is kept (no tests, benches or profile data), and `Cargo.toml` is reduced to what the
build needs. The folder is excluded from the workspace (`exclude` in the root `Cargo.toml`), so
clippy and rustfmt of the workspace do not touch it. It is used by `crates/nvp-video` behind the
cargo feature `prores`.

## Change made (found by decoding the output with ffmpeg)

**4:4:4 chroma block order inside a macroblock.** The encoder and the decoder laid the four Cb
(and Cr) blocks of a 16x16 macroblock out in raster order (TL, TR, BL, BR), like luma. Streams of
the format's owner, and ffmpeg's decoder, use column order for the chroma blocks of 4444 (TL, BL,
TR, BR: two 8x16 columns, the same as 4:2:2 chroma extended to a second column). With the upstream
order, a picture with a vertical colour edge came out with the left/right chroma blocks swapped
in every second block row (wrong colours around sharp edges; luma was right). The fix is one
array in `src/encoder.rs` and one in `src/decoder.rs` (`chroma_offsets` for `ChromaFormat::Y444`).
The regression test is `prores_4444_with_alpha_and_pcm_sound_reads_back` in
`crates/nvp-video/src/tests.rs` (it decodes the file with ffmpeg when ffmpeg is installed).

Report this upstream if it is still open when you update the crate.
