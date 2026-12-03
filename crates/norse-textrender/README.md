# Norse TextRender

Norse TextRender improves text rendering on Linux. It is a small Rust crate that turns font outlines into glyph
bitmaps that are sharper at small sizes and keep the same weight on light and dark backgrounds:

* **Native hinting** through skrifa: the font's own instructions, vertical only, so the spacing of the text does not
  change; the autohinter for fonts without instructions. Also slight, medium, full and none.
* **Blend tables**: coverage is corrected for the text colour (a gamma row and an "enhanced contrast" curve that
  tapers off for light text) when blending, one table load per pixel. The atlases keep raw coverage, so one atlas
  serves every colour, on a CPU and on a GPU.
* **Stem darkening** at small sizes (the Soft preset), synthetic bold and italic.
* **Subpixel (LCD) text** in RGB, BGR, VRGB and VBGR, with FreeType's light or default filter, only where it is safe
  (an opaque background); greyscale otherwise. The screen's order is the caller's to say: the crate never reads EDID
  or guesses.
* **Quarter-pixel positioning**, a **glyph cache** with shelf-packed atlases (and dirty rows for a GPU mirror),
  **idle prefetch** of ASCII and Latin-1, and colour glyphs (COLR v0/v1, CBDT, sbix).
* Optional **font system and shaping**: fallback chains per script, font roles and overrides, the installed fonts,
  harfrust shaping, bidi, line breaking and grapheme clusters, measuring, eliding and wrapping.

Nothing panics on bad input: broken fonts, sizes that are no sizes, empty strings and buffers that do not match
their stride come back as an `Error` or draw nothing. There is no `unsafe` code in the default build.

## Presets

| Preset | Hinting | Blend (gamma, contrast, LCD contrast, taper) | Other |
|---|---|---|---|
| `Balanced` (default) | native | 2.0, 1.0, 1.0, 1.0 | light LCD filter, subpixel from the screen |
| `Crisp` | native | 1.8, 1.0, 0.5, 0.75 | lighter, sharper |
| `Soft` | none | 2.2, 0, 0, 0.75 | stem darkening, greyscale |
| `Linux` | slight | straight blend | FreeType's default filter: what Linux toolkits draw with fontconfig's usual settings, for comparison |
| `Custom` | the caller's `RenderOpts` | | |

`Preset::parse("balanced")` and `Preset::key()` give the names for a settings file.

## Vendoring

Each program that uses it keeps its own copy. To use the crate, **copy the folder** into the app's repo
(for example `crates/textrender/` or `vendor/norse-textrender/`), without `tools/` and `target/`:

```sh
rsync -a --exclude target --exclude tools --exclude .git <path-to-norse-textrender>/ vendor/norse-textrender/
```

and depend on it by path:

```toml
norse-textrender = { path = "vendor/norse-textrender", default-features = false }           # rasteriser only
norse-textrender = { path = "vendor/norse-textrender" }                                     # with the font system
```

The copy carries its own lints (`[lints]` in `Cargo.toml`), `rustfmt.toml` and `clippy.toml`, so it builds the same
inside a workspace with stricter settings. Record the upstream commit you copied in the app (its `NOTICE` or
`ATTRIBUTION`); to update, copy again.

Features:

| Feature | Default | What |
|---|---|---|
| `shaping` | yes | `FontSystem`, `Catalog`, `FontConfig`, shaping (harfrust, unicode-bidi, unicode-script, icu_segmenter, fontdb) |
| `color` | yes | colour glyphs: COLR painted with tiny-skia, PNG strikes decoded with `image` |
| `mmap` | no | map font files instead of reading them (the only `unsafe`; worth it for big CJK collections and the font system's last-resort scan) |
| `fontconfig` | no | the catalog asks `fc-list`/`fc-match` (knows the user's preferred families); otherwise fontdb scans the font directories |

## API

### Rasteriser (always built)

```rust
use norse_textrender::{coverage, gamma, Face, GlyphCache, GlyphId, Preset, RenderOpts, Subpixel};

let mut face = Face::open("/usr/share/fonts/noto/NotoSans-Regular.ttf".as_ref(), 0)?;   // or from_static / from_vec / load
let opts = RenderOpts::preset(Preset::Balanced);
let gid = face.glyph_id('g').unwrap_or(GlyphId::new(0));

// One glyph: em size in px, the pen's fraction of a pixel. Raster { bitmap: Mask | Lcd | Color, w, h, xoff, yoff, advance }
let r = face.rasterise(gid, 13.0, &RenderOpts { subpixel: Subpixel::Rgb, ..opts }, 0.25)?;

// For a program with its own atlas that tints coverage with the text colour (egui, a GPU text shader):
// grey coverage already mapped through the colour's blend table.
let lut = gamma::gray_lut([30, 30, 30, 255], opts.blend.as_ref());
let mask = coverage(&mut face, gid, 13.0, &opts, 0.5, Some(&lut))?;

// A cache of glyphs in atlases (sizes quantised to quarter units; `with_em_scale` for other units).
let mut cache = GlyphCache::new();
let g = cache.glyph(&mut face, 0, gid.to_u32(), 13.0, 2, &opts);       // Glyph { ax, ay, w, h, xoff, yoff, advance, kind }
let (pixels, width, height, bpp) = cache.atlas_data(false);           // A8 atlas; take_atlas_dirty() for uploads
cache.prefetch(&mut face, 0, &[36, 37, 38], 13.0, 4, &opts, std::time::Duration::from_millis(1));
```

`blend::blit` draws placed glyphs from a cache into a premultiplied RGBA buffer of sRGB bytes through a colour's
`gamma::Luts`. `gamma::correct`, `correct_u8` and `shader_params` give the same correction for a GPU shader.

The blend tables assume the final blend happens on sRGB-encoded values (a CPU buffer of bytes, or a GPU
framebuffer that is not an sRGB format), which is what Linux toolkits do. On an sRGB framebuffer, which blends in
linear light, use the `Linux` preset's straight blend instead.

### Font system (`shaping`)

```rust
use norse_textrender::{FontConfig, FontSystem, Preset, RenderOpts, Subpixel};

let mut fonts = FontSystem::new();                     // reads the installed fonts when it needs them
let mut cfg = FontConfig::default();
cfg.render = RenderOpts::preset(Preset::Balanced);
fonts.set_config(cfg);
fonts.set_screen_subpixel(Subpixel::Rgb);              // what the caller knows about the screen
let w = fonts.measure("Settings", 17.7, false);        // layout px (line height); em = px · LAYOUT_EM
fonts.blit(&mut rgba, stride, (0, 0, width, height), "Settings", 4.0, 20.0, 17.7, false, [236, 239, 244, 255])?;
let lines = fonts.wrap("A long paragraph …", 17.7, false, 300.0);
while fonts.prefetch_step(std::time::Duration::from_millis(1)) {}   // in idle time only
```

Also: `place` (glyph quads for a GPU painter), `elide`, `shape_glyphs`, `family_for`, `in_use`, `set_part` and
`set_scope` (font roles and overrides per part and widget), `set_lcd_allowed` (say no inside faded or scaled
layers), `atlas_data`/`take_atlas_dirty`/`color_bitmap` (GPU mirror), `prefetch_seed`/`prefetch_stats`,
`set_builtin_chain` (fixed font files, nothing enumerated), `set_classic` (the look before hinting and blend tables,
for comparisons), `check` and `has_font`.

## Health

* `GlyphCache::stats()` (glyphs, bytes, rasterised, refused, full) and `FontSystem::prefetch_stats()`,
  `lut_stats()`, `shape_cache_stats()`, `atlas_bytes()` are cheap counters for a status or health page.
* Glyphs too large for an atlas draw as nothing (the advance is kept); a cache over 256 MiB takes no new glyphs and
  the font system starts it over between draws. The prefetch stops at 12 MiB of atlas.
* Fonts whose hinting programs ask for huge zones (over 1024 twilight points or 4096 stack values) are drawn
  unhinted, so a hostile font cannot make the interpreter crawl.

## Tests

```sh
cargo test -p norse-textrender               # unit tests
```

Tests that need installed fonts (Noto Sans, DejaVu) skip what is missing.

## Licence

MIT OR Apache-2.0. See `NOTICE` for where the code comes from.
