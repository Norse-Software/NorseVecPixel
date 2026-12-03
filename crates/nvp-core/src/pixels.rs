//! Sparse, tiled pixel storage.
//!
//! Layout: RGBA8, straight (non-premultiplied) alpha, colour channels sRGB-encoded.
//! A missing tile is fully transparent, so empty layers cost no memory.
//!
//! 16 bits per channel ("deep" images): the same bytes are the HIGH byte of each 16-bit value and
//! a second plane of the same size, `Tile::lo`, holds the LOW byte. So everything that only knows
//! 8-bit (`data()`, `pixel()`) keeps working on a deep image and sees the value rounded down to 8
//! bits; code that knows about depth reads and writes both planes (`pixel16`, `set_pixel16`).
//! A tile without a low plane stands for an exactly widened 8-bit tile (`v * 257`), so old
//! tiles mix freely with deep ones. An 8-bit writer that changes only `data_mut()` leaves the old
//! low byte behind, a difference of at most one 8-bit step at those pixels.
//!
//! Every mutation of a tile gets a new, globally unique `version`. The GPU side compares
//! versions to know which tiles must be re-uploaded (also after undo/redo).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::layer::LayerId;

pub const TILE_SIZE: u32 = 256;
const TILE_BYTES: usize = (TILE_SIZE * TILE_SIZE * 4) as usize;

/// Tile coordinates (column, row), in units of `TILE_SIZE` pixels.
pub type TileKey = (u32, u32);

/// How many bits a pixel channel has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Depth {
    /// 8 bits, sRGB-encoded.
    #[default]
    U8,
    /// 16 bits, sRGB-encoded (see the module comment).
    U16,
    /// 32-bit floating point, LINEAR light, values may be above 1 (HDR); alpha 0..=1.
    F32,
}

/// sRGB-encoded value to linear light (no clamping of the result's range for in-range input).
pub fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light to sRGB-encoded value; the input is clamped to 0..=1.
pub fn srgb_encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// The linear value of an 8-bit sRGB code.
pub fn decode8(v: u8) -> f32 {
    static T: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| srgb_decode(i as f32 / 255.0)))[v as usize]
}

/// The 8-bit sRGB code of a linear value (clamped to what a screen shows).
pub fn encode8(v: f32) -> u8 {
    (srgb_encode(v) * 255.0).round() as u8
}

/// A float pixel (linear, straight alpha) as the 8-bit preview that old code sees.
pub fn preview_of(px: [f32; 4]) -> [u8; 4] {
    [
        encode8(px[0]),
        encode8(px[1]),
        encode8(px[2]),
        (px[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

/// The box of the pixels whose 8-bit alpha is not 0 among the first `w` x `h` pixels of a
/// tile's RGBA bytes.
fn scan_alpha(data: &[u8], w: u32, h: u32) -> Option<LocalBounds> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for ly in 0..h {
        let row = &data[(ly * TILE_SIZE * 4) as usize..((ly * TILE_SIZE + w) * 4) as usize];
        let Some(first) = row.as_chunks::<4>().0.iter().position(|p| p[3] != 0) else {
            continue;
        };
        let last = row
            .as_chunks::<4>()
            .0
            .iter()
            .rposition(|p| p[3] != 0)
            .unwrap_or(first);
        x0 = x0.min(first as u32);
        x1 = x1.max(last as u32 + 1);
        y0 = y0.min(ly);
        y1 = ly + 1;
    }
    (x1 > 0).then_some((x0 as u16, y0 as u16, x1 as u16, y1 as u16))
}

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub struct Tile {
    /// Shared between clones until one of them is changed (snapshots cost almost nothing).
    data: std::sync::Arc<Vec<u8>>,
    /// The low bytes of 16-bit values (see the module comment); `None` for an 8-bit tile.
    lo: Option<std::sync::Arc<Vec<u8>>>,
    /// The true values of a floating-point tile (RGBA f32, linear, straight alpha); `data` is
    /// then the 8-bit preview of them. `None` unless the tile is a float tile.
    fl: Option<std::sync::Arc<Vec<f32>>>,
    version: u64,
    /// The box of the pixels with some opacity (by the 8-bit alpha), found once per version:
    /// selection frames, snapping and handles ask for it every frame. Cleared by `bump`.
    bounds: std::sync::OnceLock<Option<LocalBounds>>,
}

/// `(x0, y0, x1, y1)` inside one tile, end exclusive.
type LocalBounds = (u16, u16, u16, u16);

impl Tile {
    /// A new version: the content is about to change.
    fn bump(&mut self) {
        self.version = next_version();
        self.bounds = std::sync::OnceLock::new();
    }

    /// The box of the pixels with some opacity among the first `limit_x` x `limit_y` pixels
    /// of the tile (the part inside the image), or `None`.
    fn alpha_bounds(&self, limit_x: u32, limit_y: u32) -> Option<LocalBounds> {
        let whole = *self
            .bounds
            .get_or_init(|| scan_alpha(&self.data, TILE_SIZE, TILE_SIZE));
        match whole {
            None => None,
            // The usual case: nothing lies past the image edge, so the whole-tile box is it.
            Some(b) if u32::from(b.2) <= limit_x && u32::from(b.3) <= limit_y => Some(b),
            // Pixels past the image edge (an image made smaller): scan the part inside.
            Some(_) => scan_alpha(&self.data, limit_x, limit_y),
        }
    }
    pub fn transparent() -> Self {
        Self {
            data: std::sync::Arc::new(vec![0u8; TILE_BYTES]),
            lo: None,
            fl: None,
            version: next_version(),
            bounds: std::sync::OnceLock::new(),
        }
    }

    /// A transparent tile that has a low plane (for 16-bit images).
    pub fn transparent_deep() -> Self {
        Self {
            data: std::sync::Arc::new(vec![0u8; TILE_BYTES]),
            lo: Some(std::sync::Arc::new(vec![0u8; TILE_BYTES])),
            fl: None,
            version: next_version(),
            bounds: std::sync::OnceLock::new(),
        }
    }

    /// Builds a deep tile from the two planes; `None` unless both have exactly `TILE_SIZE`² pixels.
    pub fn from_planes(hi: Vec<u8>, lo: Vec<u8>) -> Option<Self> {
        (hi.len() == TILE_BYTES && lo.len() == TILE_BYTES).then(|| Self {
            data: std::sync::Arc::new(hi),
            lo: Some(std::sync::Arc::new(lo)),
            fl: None,
            version: next_version(),
            bounds: std::sync::OnceLock::new(),
        })
    }

    /// Gives the tile a low plane (read from a file); `false` unless it has exactly the right size.
    pub fn set_lo(&mut self, lo: Vec<u8>) -> bool {
        if lo.len() != TILE_BYTES {
            return false;
        }
        self.lo = Some(std::sync::Arc::new(lo));
        self.bump();
        true
    }

    /// The low bytes of the 16-bit values, if this is a deep tile.
    pub fn lo(&self) -> Option<&[u8]> {
        self.lo.as_deref().map(Vec::as_slice)
    }

    pub fn is_deep(&self) -> bool {
        self.lo.is_some()
    }

    /// A transparent floating-point tile.
    pub fn transparent_float() -> Self {
        Self {
            data: std::sync::Arc::new(vec![0u8; TILE_BYTES]),
            lo: None,
            fl: Some(std::sync::Arc::new(vec![0.0; TILE_BYTES])),
            version: next_version(),
            bounds: std::sync::OnceLock::new(),
        }
    }

    /// Builds a float tile from RGBA f32 values (linear, straight alpha), `TILE_SIZE`² pixels.
    pub fn from_float(fl: Vec<f32>) -> Option<Self> {
        if fl.len() != TILE_BYTES {
            return None;
        }
        let mut data = vec![0u8; TILE_BYTES];
        for (d, f) in data
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(fl.as_chunks::<4>().0)
        {
            *d = preview_of(*f);
        }
        Some(Self {
            data: std::sync::Arc::new(data),
            lo: None,
            fl: Some(std::sync::Arc::new(fl)),
            version: next_version(),
            bounds: std::sync::OnceLock::new(),
        })
    }

    /// The true values of a float tile.
    pub fn float(&self) -> Option<&[f32]> {
        self.fl.as_deref().map(Vec::as_slice)
    }

    pub fn is_float(&self) -> bool {
        self.fl.is_some()
    }

    /// The preview bytes and the float values for writing (the floats are made from what the
    /// tile shows first when there are none). The caller keeps both in step (`preview_of`).
    /// Bumps the version.
    pub fn float_planes_mut(&mut self) -> (&mut [u8], &mut [f32]) {
        self.bump();
        if self.fl.is_none() {
            let fl = self.to_float_values();
            self.fl = Some(std::sync::Arc::new(fl));
            self.lo = None;
        }
        let data = std::sync::Arc::make_mut(&mut self.data);
        let fl = self.fl.as_mut().map(std::sync::Arc::make_mut);
        match fl {
            Some(fl) => (data.as_mut_slice(), fl.as_mut_slice()),
            None => (data.as_mut_slice(), &mut []),
        }
    }

    /// What this tile shows, as linear float RGBA (an 8-bit or 16-bit tile is decoded).
    fn to_float_values(&self) -> Vec<f32> {
        if let Some(fl) = &self.fl {
            return fl.to_vec();
        }
        let mut out = vec![0.0f32; TILE_BYTES];
        for (i, o) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let at = i * 4;
            *o = match &self.lo {
                Some(lo) => {
                    let v = |c: usize| {
                        f32::from(u16::from(self.data[at + c]) << 8 | u16::from(lo[at + c]))
                    };
                    [
                        srgb_decode(v(0) / 65535.0),
                        srgb_decode(v(1) / 65535.0),
                        srgb_decode(v(2) / 65535.0),
                        v(3) / 65535.0,
                    ]
                }
                None => [
                    decode8(self.data[at]),
                    decode8(self.data[at + 1]),
                    decode8(self.data[at + 2]),
                    f32::from(self.data[at + 3]) / 255.0,
                ],
            };
        }
        out
    }

    /// Makes the tile a float tile without changing what it shows.
    pub fn widen_to_float(&mut self) {
        if self.fl.is_none() {
            let fl = self.to_float_values();
            self.fl = Some(std::sync::Arc::new(fl));
            self.lo = None;
            self.bump();
        }
    }

    /// Makes a float tile a 16-bit one (values clamped to what a screen shows, rounded).
    fn float_to_16(&mut self) {
        let Some(fl) = self.fl.take() else { return };
        let mut hi = vec![0u8; TILE_BYTES];
        let mut lo = vec![0u8; TILE_BYTES];
        for (i, f) in fl.as_chunks::<4>().0.iter().enumerate() {
            let enc = [
                srgb_encode(f[0]),
                srgb_encode(f[1]),
                srgb_encode(f[2]),
                f[3].clamp(0.0, 1.0),
            ];
            for c in 0..4 {
                let v = (enc[c] * 65535.0).round() as u16;
                hi[i * 4 + c] = (v >> 8) as u8;
                lo[i * 4 + c] = v as u8;
            }
        }
        self.data = std::sync::Arc::new(hi);
        self.lo = Some(std::sync::Arc::new(lo));
        self.bump();
    }

    /// Both planes for writing (the low plane is made from the high one first when there is none,
    /// exactly widening the 8-bit values). Bumps the version.
    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8]) {
        self.bump();
        self.fl = None;
        let hi = std::sync::Arc::make_mut(&mut self.data);
        let lo = std::sync::Arc::make_mut(
            self.lo
                .get_or_insert_with(|| std::sync::Arc::new(hi.clone())),
        );
        (hi.as_mut_slice(), lo.as_mut_slice())
    }

    /// Makes the tile 8-bit again: the value rounded to the nearest 8-bit one (a 16-bit value
    /// `v` becomes `(v + 128) / 257`). Does nothing for an 8-bit tile.
    pub fn flatten_to_8(&mut self) {
        if self.fl.take().is_some() {
            // A float tile: its preview already is the 8-bit picture.
            self.bump();
            return;
        }
        let Some(lo) = self.lo.take() else { return };
        let data = std::sync::Arc::make_mut(&mut self.data);
        for (h, l) in data.iter_mut().zip(lo.iter()) {
            let v = u32::from(*h) * 256 + u32::from(*l);
            *h = ((v + 128) / 257) as u8;
        }
        self.bump();
    }

    /// Makes the tile deep without changing what it shows: the low byte repeats the high one.
    pub fn widen_to_16(&mut self) {
        if self.fl.is_some() {
            self.float_to_16();
            return;
        }
        if self.lo.is_none() {
            self.lo = Some(self.data.clone());
            self.bump();
        }
    }

    /// Builds a tile from RGBA8 bytes; `None` unless there are exactly `TILE_SIZE`² pixels.
    pub fn from_data(data: Vec<u8>) -> Option<Self> {
        (data.len() == TILE_BYTES).then(|| Self {
            data: std::sync::Arc::new(data),
            lo: None,
            fl: None,
            version: next_version(),
            bounds: std::sync::OnceLock::new(),
        })
    }

    /// RGBA8 bytes, row-major, `TILE_SIZE` x `TILE_SIZE`.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Mutable access. Bumps the version, since the caller is about to change the content.
    pub fn data_mut(&mut self) -> &mut [u8] {
        self.bump();
        // Code that only knows 8 bits changes the preview: the float values are no longer true.
        self.fl = None;
        std::sync::Arc::make_mut(&mut self.data).as_mut_slice()
    }

    pub fn version(&self) -> u64 {
        self.version
    }
}

#[derive(Clone, Debug, Default)]
pub struct TiledImage {
    width: u32,
    height: u32,
    tiles: HashMap<TileKey, Tile>,
    /// New tiles get a low plane (16 bits) or float values (32-bit float).
    depth: Depth,
}

impl TiledImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            tiles: HashMap::new(),
            depth: Depth::U8,
        }
    }

    /// An empty 16-bit image.
    pub fn new_deep(width: u32, height: u32) -> Self {
        Self {
            depth: Depth::U16,
            ..Self::new(width, height)
        }
    }

    /// An empty 32-bit floating-point image (linear light, values may exceed 1).
    pub fn new_float(width: u32, height: u32) -> Self {
        Self {
            depth: Depth::F32,
            ..Self::new(width, height)
        }
    }

    /// Whether this is a 16-bit image (new tiles are made with a low plane).
    pub fn is_deep(&self) -> bool {
        self.depth == Depth::U16
    }

    /// Whether this is a 32-bit floating-point image.
    pub fn is_float(&self) -> bool {
        self.depth == Depth::F32
    }

    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// Changes between 8 and 16 bits. 8 -> 16 is lossless (every value widened exactly); 16 -> 8
    /// rounds every value to the nearest 8-bit one.
    pub fn set_deep(&mut self, deep: bool) {
        self.set_depth(if deep { Depth::U16 } else { Depth::U8 });
    }

    /// Changes the number of bits. Up is lossless; down rounds (and for float -> 8/16 clamps to
    /// what a screen shows: values above 1 are lost).
    pub fn set_depth(&mut self, depth: Depth) {
        self.depth = depth;
        for t in self.tiles.values_mut() {
            match depth {
                Depth::U8 => t.flatten_to_8(),
                Depth::U16 => t.widen_to_16(),
                Depth::F32 => t.widen_to_float(),
            }
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Gives the image a new size. Growing only adds empty room; shrinking drops the tiles
    /// that lie completely outside.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        let (cols, rows) = self.tile_grid();
        self.tiles.retain(|&(tx, ty), _| tx < cols && ty < rows);
    }

    /// A copy `width` x `height` pixels big whose tile (tx, ty) is this image's tile
    /// (tx - left, ty - top): the content moves right and down by whole tiles. The moved tiles
    /// share their pixels with this image but get new versions (they sit somewhere else now).
    /// Tiles that end up outside the new size are dropped.
    pub fn shifted_tiles(&self, left: u32, top: u32, width: u32, height: u32) -> TiledImage {
        let mut out = TiledImage {
            width,
            height,
            tiles: HashMap::new(),
            depth: self.depth,
        };
        let (cols, rows) = out.tile_grid();
        for (&(tx, ty), tile) in &self.tiles {
            let (Some(nx), Some(ny)) = (tx.checked_add(left), ty.checked_add(top)) else {
                continue;
            };
            if nx < cols && ny < rows {
                let mut t = tile.clone();
                t.version = next_version();
                out.tiles.insert((nx, ny), t);
            }
        }
        out
    }

    /// Number of tile columns and rows needed to cover the image.
    pub fn tile_grid(&self) -> (u32, u32) {
        (
            self.width.div_ceil(TILE_SIZE),
            self.height.div_ceil(TILE_SIZE),
        )
    }

    pub fn tile(&self, key: TileKey) -> Option<&Tile> {
        self.tiles.get(&key)
    }

    pub fn tiles(&self) -> impl Iterator<Item = (TileKey, &Tile)> {
        self.tiles.iter().map(|(k, t)| (*k, t))
    }

    /// Replaces (or removes, with `None`) a tile. Used by undo/redo.
    pub fn set_tile(&mut self, key: TileKey, tile: Option<Tile>) {
        match tile {
            Some(t) => {
                self.tiles.insert(key, t);
            }
            None => {
                self.tiles.remove(&key);
            }
        }
    }

    /// The tile at `key`, created transparent if absent.
    pub fn tile_mut(&mut self, key: TileKey) -> &mut Tile {
        let depth = self.depth;
        self.tiles.entry(key).or_insert_with(|| match depth {
            Depth::U8 => Tile::transparent(),
            Depth::U16 => Tile::transparent_deep(),
            Depth::F32 => Tile::transparent_float(),
        })
    }

    /// The smallest rectangle `(x0, y0, x1, y1)` (end exclusive) containing every pixel with
    /// some opacity, or `None` for an empty image.
    /// Each tile's box is found once per tile version and kept with the tile, so asking again
    /// costs one look per tile, not one per pixel.
    pub fn content_bounds(&self) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for (&(tx, ty), tile) in &self.tiles {
            let (ox, oy) = (tx * TILE_SIZE, ty * TILE_SIZE);
            if ox >= self.width || oy >= self.height {
                continue;
            }
            let limit_x = (self.width - ox).min(TILE_SIZE);
            let limit_y = (self.height - oy).min(TILE_SIZE);
            let Some((x0, y0, x1, y1)) = tile.alpha_bounds(limit_x, limit_y) else {
                continue;
            };
            let r = (
                ox + u32::from(x0),
                oy + u32::from(y0),
                ox + u32::from(x1),
                oy + u32::from(y1),
            );
            b = Some(match b {
                None => r,
                Some((a, bb, c, d)) => (a.min(r.0), bb.min(r.1), c.max(r.2), d.max(r.3)),
            });
        }
        b
    }

    /// Pixel at (x, y); transparent outside the image or in absent tiles.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let key = (x / TILE_SIZE, y / TILE_SIZE);
        let Some(tile) = self.tiles.get(&key) else {
            return [0; 4];
        };
        let i = (((y % TILE_SIZE) * TILE_SIZE + (x % TILE_SIZE)) * 4) as usize;
        [
            tile.data[i],
            tile.data[i + 1],
            tile.data[i + 2],
            tile.data[i + 3],
        ]
    }

    /// Overwrites a pixel (no blending). Ignored outside the image. On a 16-bit or float image
    /// the 8-bit value is widened exactly.
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let depth = self.depth;
        let tile = self.tile_mut((x / TILE_SIZE, y / TILE_SIZE));
        let i = (((y % TILE_SIZE) * TILE_SIZE + (x % TILE_SIZE)) * 4) as usize;
        put8(tile, depth, i, &rgba);
    }

    /// Pixel at (x, y) with 16 bits per channel, sRGB-encoded (an 8-bit tile gives `v * 257`, a
    /// float tile is encoded and clamped).
    pub fn pixel16(&self, x: u32, y: u32) -> [u16; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let Some(tile) = self.tiles.get(&(x / TILE_SIZE, y / TILE_SIZE)) else {
            return [0; 4];
        };
        let i = (((y % TILE_SIZE) * TILE_SIZE + (x % TILE_SIZE)) * 4) as usize;
        if let Some(fl) = &tile.fl {
            let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
            return [
                q(srgb_encode(fl[i])),
                q(srgb_encode(fl[i + 1])),
                q(srgb_encode(fl[i + 2])),
                q(fl[i + 3]),
            ];
        }
        std::array::from_fn(|c| {
            let hi = u16::from(tile.data[i + c]);
            match &tile.lo {
                Some(lo) => hi << 8 | u16::from(lo[i + c]),
                None => hi * 257,
            }
        })
    }

    /// Overwrites a pixel with 16-bit values (no blending). On an 8-bit image the values are
    /// rounded to 8 bits. Ignored outside the image.
    pub fn set_pixel16(&mut self, x: u32, y: u32, rgba: [u16; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        match self.depth {
            Depth::U8 => {
                self.set_pixel(x, y, rgba.map(|v| ((u32::from(v) + 128) / 257) as u8));
            }
            Depth::F32 => {
                let f = |v: u16| f32::from(v) / 65535.0;
                self.set_pixel_f32(
                    x,
                    y,
                    [
                        srgb_decode(f(rgba[0])),
                        srgb_decode(f(rgba[1])),
                        srgb_decode(f(rgba[2])),
                        f(rgba[3]),
                    ],
                );
            }
            Depth::U16 => {
                let tile = self.tile_mut((x / TILE_SIZE, y / TILE_SIZE));
                let i = (((y % TILE_SIZE) * TILE_SIZE + (x % TILE_SIZE)) * 4) as usize;
                let (hi, lo) = tile.planes_mut();
                for c in 0..4 {
                    hi[i + c] = (rgba[c] >> 8) as u8;
                    lo[i + c] = rgba[c] as u8;
                }
            }
        }
    }

    /// Pixel at (x, y) as linear light, straight alpha (what the compositor works with): 8-bit
    /// and 16-bit values are decoded, a float tile gives its true values (which may exceed 1).
    pub fn pixel_f32(&self, x: u32, y: u32) -> [f32; 4] {
        if x >= self.width || y >= self.height {
            return [0.0; 4];
        }
        let Some(tile) = self.tiles.get(&(x / TILE_SIZE, y / TILE_SIZE)) else {
            return [0.0; 4];
        };
        let i = (((y % TILE_SIZE) * TILE_SIZE + (x % TILE_SIZE)) * 4) as usize;
        if let Some(fl) = &tile.fl {
            return [fl[i], fl[i + 1], fl[i + 2], fl[i + 3]];
        }
        if let Some(lo) = &tile.lo {
            let v = |c: usize| {
                f32::from(u16::from(tile.data[i + c]) << 8 | u16::from(lo[i + c])) / 65535.0
            };
            return [
                srgb_decode(v(0)),
                srgb_decode(v(1)),
                srgb_decode(v(2)),
                v(3),
            ];
        }
        [
            decode8(tile.data[i]),
            decode8(tile.data[i + 1]),
            decode8(tile.data[i + 2]),
            f32::from(tile.data[i + 3]) / 255.0,
        ]
    }

    /// Overwrites a pixel with linear float values (no blending). A float image keeps them as
    /// they are; a 16-bit or 8-bit image gets them encoded and rounded (values outside 0..=1 are
    /// clamped). Ignored outside the image.
    pub fn set_pixel_f32(&mut self, x: u32, y: u32, rgba: [f32; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        match self.depth {
            Depth::F32 => {
                let rgba = [rgba[0], rgba[1], rgba[2], rgba[3].clamp(0.0, 1.0)];
                let tile = self.tile_mut((x / TILE_SIZE, y / TILE_SIZE));
                let i = (((y % TILE_SIZE) * TILE_SIZE + (x % TILE_SIZE)) * 4) as usize;
                let (data, fl) = tile.float_planes_mut();
                data[i..i + 4].copy_from_slice(&preview_of(rgba));
                fl[i..i + 4].copy_from_slice(&rgba);
            }
            Depth::U16 => {
                let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
                self.set_pixel16(
                    x,
                    y,
                    [
                        q(srgb_encode(rgba[0])),
                        q(srgb_encode(rgba[1])),
                        q(srgb_encode(rgba[2])),
                        q(rgba[3]),
                    ],
                );
            }
            Depth::U8 => self.set_pixel(x, y, preview_of(rgba)),
        }
    }

    /// Copies an RGBA8 block (`w` x `h`, row-major, straight alpha, sRGB colour) into the image
    /// with its top-left corner at (x, y). Parts outside the image are ignored; fully
    /// transparent source pixels do not create tiles.
    pub fn blit_rgba8(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        if data.len() < (w as usize) * (h as usize) * 4 {
            return;
        }
        let x1 = u64::from(x) + u64::from(w);
        let x1 = x1.min(u64::from(self.width)) as u32;
        for sy in 0..h {
            let py = y.saturating_add(sy);
            if py >= self.height {
                break;
            }
            let mut px = x;
            while px < x1 {
                // The part of this row that lies in one tile.
                let end = ((px / TILE_SIZE + 1) * TILE_SIZE).min(x1);
                let n = (end - px) as usize;
                let src_at = ((sy * w + (px - x)) * 4) as usize;
                let src = &data[src_at..src_at + n * 4];
                let key = (px / TILE_SIZE, py / TILE_SIZE);
                // Fully transparent pixels do not create tiles.
                if self.tile(key).is_some() || src.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
                    let dst_at = (((py % TILE_SIZE) * TILE_SIZE + (px % TILE_SIZE)) * 4) as usize;
                    let depth = self.depth;
                    put8(self.tile_mut(key), depth, dst_at, src);
                }
                px = end;
            }
        }
    }

    /// Copies an RGBA16 block (`w` x `h`, row-major, straight alpha, sRGB colour) into the image
    /// like `blit_rgba8`. On an 8-bit image the values are rounded to 8 bits.
    pub fn blit_rgba16(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[u16]) {
        if data.len() < (w as usize) * (h as usize) * 4 {
            return;
        }
        for sy in 0..h {
            let py = y.saturating_add(sy);
            if py >= self.height {
                break;
            }
            for sx in 0..w {
                let px = x.saturating_add(sx);
                if px >= self.width {
                    break;
                }
                let i = ((sy * w + sx) * 4) as usize;
                let v = [data[i], data[i + 1], data[i + 2], data[i + 3]];
                if v[3] != 0 || self.tile((px / TILE_SIZE, py / TILE_SIZE)).is_some() {
                    self.set_pixel16(px, py, v);
                }
            }
        }
    }

    /// Copies a block of linear float RGBA (straight alpha) into the image like `blit_rgba8`.
    pub fn blit_rgba32f(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[f32]) {
        if data.len() < (w as usize) * (h as usize) * 4 {
            return;
        }
        for sy in 0..h {
            let py = y.saturating_add(sy);
            if py >= self.height {
                break;
            }
            for sx in 0..w {
                let px = x.saturating_add(sx);
                if px >= self.width {
                    break;
                }
                let i = ((sy * w + sx) * 4) as usize;
                let v = [data[i], data[i + 1], data[i + 2], data[i + 3]];
                if v[3] > 0.0 || self.tile((px / TILE_SIZE, py / TILE_SIZE)).is_some() {
                    self.set_pixel_f32(px, py, v);
                }
            }
        }
    }

    /// Overwrites a rectangle with one colour (no blending), clipped to the image.
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgba: [u8; 4]) {
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        for py in y..y1 {
            let mut px = x;
            while px < x1 {
                let end = ((px / TILE_SIZE + 1) * TILE_SIZE).min(x1);
                let at = (((py % TILE_SIZE) * TILE_SIZE + (px % TILE_SIZE)) * 4) as usize;
                let n = (end - px) as usize;
                let depth = self.depth;
                let tile = self.tile_mut((px / TILE_SIZE, py / TILE_SIZE));
                if depth == Depth::U8 && !tile.is_deep() && !tile.is_float() {
                    for p in tile.data_mut()[at..at + n * 4].as_chunks_mut::<4>().0 {
                        *p = rgba;
                    }
                } else {
                    let row: Vec<u8> = rgba.iter().copied().cycle().take(n * 4).collect();
                    put8(tile, depth, at, &row);
                }
                px = end;
            }
        }
    }
}

/// Writes 8-bit RGBA bytes (`src`, a whole number of pixels) at byte offset `at` of a tile,
/// keeping the planes of a 16-bit or float tile consistent (the value is widened exactly).
fn put8(tile: &mut Tile, depth: Depth, at: usize, src: &[u8]) {
    if depth == Depth::F32 || tile.is_float() {
        let (data, fl) = tile.float_planes_mut();
        data[at..at + src.len()].copy_from_slice(src);
        for (k, p) in src.as_chunks::<4>().0.iter().enumerate() {
            let o = at + k * 4;
            fl[o] = decode8(p[0]);
            fl[o + 1] = decode8(p[1]);
            fl[o + 2] = decode8(p[2]);
            fl[o + 3] = f32::from(p[3]) / 255.0;
        }
    } else if depth == Depth::U16 || tile.is_deep() {
        let (hi, lo) = tile.planes_mut();
        hi[at..at + src.len()].copy_from_slice(src);
        lo[at..at + src.len()].copy_from_slice(src);
    } else {
        tile.data_mut()[at..at + src.len()].copy_from_slice(src);
    }
}

/// Collects the original content of every tile a brush stroke touches, so the stroke can be
/// undone. Call `touch` BEFORE changing a tile.
pub struct StrokeRecorder {
    layer: LayerId,
    before: HashMap<TileKey, Option<Tile>>,
}

impl StrokeRecorder {
    pub fn new(layer: LayerId) -> Self {
        Self {
            layer,
            before: HashMap::new(),
        }
    }

    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn touch(&mut self, image: &TiledImage, key: TileKey) {
        self.before
            .entry(key)
            .or_insert_with(|| image.tile(key).cloned());
    }

    /// The tile as it was before the stroke: `None` if the stroke has not touched it yet,
    /// `Some(None)` if it did not exist.
    pub fn original(&self, key: TileKey) -> Option<Option<&Tile>> {
        self.before.get(&key).map(Option::as_ref)
    }

    /// Builds the undo record from the final image state. `None` if nothing was touched, or if
    /// every touched tile still holds what it held before (a stroke wholly outside the
    /// selection), so such a stroke makes no empty undo step.
    pub fn finish(self, image: &TiledImage) -> Option<crate::history::PaintStroke> {
        let unchanged = |key: &TileKey, old: &Option<Tile>| match (old, image.tile(*key)) {
            (None, None) => true,
            // A tile made for the stroke that stayed empty.
            (None, Some(b)) => {
                b.data.iter().all(|&v| v == 0)
                    && b.lo.as_ref().is_none_or(|l| l.iter().all(|&v| v == 0))
                    && b.fl.as_ref().is_none_or(|f| f.iter().all(|&v| v == 0.0))
            }
            (Some(a), Some(b)) => {
                a.version == b.version || (a.data == b.data && a.lo == b.lo && a.fl == b.fl)
            }
            _ => false,
        };
        if self.before.iter().all(|(k, old)| unchanged(k, old)) {
            return None;
        }
        let mut before: Vec<_> = self.before.into_iter().collect();
        before.sort_by_key(|(k, _)| *k);
        let after = before
            .iter()
            .map(|(k, _)| (*k, image.tile(*k).cloned()))
            .collect();
        Some(crate::history::PaintStroke::new(self.layer, before, after))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stroke_that_changed_no_pixel_makes_no_undo_step() {
        let layer = crate::LayerId(1);
        let mut img = TiledImage::new(300, 20);
        img.set_pixel(5, 5, [10, 20, 30, 255]);
        // Touched (an existing tile, and a new one left empty) but nothing painted.
        let mut rec = StrokeRecorder::new(layer);
        rec.touch(&img, (0, 0));
        rec.touch(&img, (1, 0));
        img.tile_mut((0, 0));
        img.tile_mut((1, 0));
        assert!(rec.finish(&img).is_none());
        // One pixel really changed: a step.
        let mut rec = StrokeRecorder::new(layer);
        rec.touch(&img, (0, 0));
        img.set_pixel(6, 5, [1, 2, 3, 255]);
        assert!(rec.finish(&img).is_some());
    }

    #[test]
    fn float_pixels_keep_values_above_one_and_show_a_clamped_preview() {
        let mut img = TiledImage::new_float(300, 20);
        img.set_pixel_f32(5, 5, [4.0, 0.5, -0.25, 0.75]);
        assert_eq!(img.pixel_f32(5, 5), [4.0, 0.5, -0.25, 0.75]);
        // What 8-bit code sees: clamped and encoded.
        assert_eq!(img.pixel(5, 5), [255, encode8(0.5), 0, 191]);
        // A second tile, a block write, and an 8-bit write that widens exactly.
        img.blit_rgba32f(255, 1, 2, 1, &[2.0, 2.0, 2.0, 1.0, 0.1, 0.2, 0.3, 1.0]);
        assert_eq!(img.pixel_f32(255, 1)[0], 2.0);
        assert_eq!(img.pixel_f32(256, 1), [0.1, 0.2, 0.3, 1.0]);
        img.set_pixel(7, 7, [128, 64, 0, 255]);
        assert_eq!(img.pixel_f32(7, 7), [decode8(128), decode8(64), 0.0, 1.0]);
        // A raw 8-bit write (data_mut) makes the tile what it shows.
        let tile = img.tile_mut((0, 0));
        tile.data_mut()[(5 * 256 + 5) * 4] = 10;
        assert!(!img.tile((0, 0)).unwrap().is_float());
        assert_eq!(img.pixel_f32(5, 5)[0], decode8(10));
    }

    #[test]
    fn changing_between_all_three_depths_is_lossless_upwards_and_clamps_downwards() {
        let mut img = TiledImage::new(40, 40);
        img.set_pixel(1, 1, [200, 100, 50, 255]);
        img.set_depth(Depth::F32);
        assert!(img.is_float() && img.tiles().all(|(_, t)| t.is_float()));
        assert_eq!(
            img.pixel_f32(1, 1),
            [decode8(200), decode8(100), decode8(50), 1.0]
        );
        img.set_pixel_f32(2, 2, [3.0, 0.2, 0.2, 1.0]);
        // Float -> 16 bits clamps the 3.0; the 8-bit picture stays the same.
        let mut deep = img.clone();
        deep.set_depth(Depth::U16);
        assert!(deep.is_deep());
        assert_eq!(deep.pixel16(2, 2)[0], 65535);
        assert_eq!(deep.pixel(1, 1), [200, 100, 50, 255]);
        let mut low = img.clone();
        low.set_depth(Depth::U8);
        assert_eq!(low.pixel(2, 2)[0], 255);
        assert_eq!(low.pixel(1, 1), [200, 100, 50, 255]);
        assert!(low.tiles().all(|(_, t)| !t.is_float() && !t.is_deep()));
        // 16 -> float decodes exactly.
        let mut d = TiledImage::new_deep(10, 10);
        d.set_pixel16(1, 1, [0x1234, 0x8000, 0xFFFF, 0xFFFF]);
        d.set_depth(Depth::F32);
        let f = d.pixel_f32(1, 1);
        assert!((f[0] - srgb_decode(0x1234 as f32 / 65535.0)).abs() < 1e-7);
        assert_eq!(f[3], 1.0);
    }

    #[test]
    fn sixteen_bit_pixels_keep_their_low_byte_and_eight_bit_code_sees_the_high_one() {
        let mut img = TiledImage::new_deep(300, 20);
        img.set_pixel16(5, 5, [0x1234, 0xFFFF, 0x0001, 0x8001]);
        assert_eq!(img.pixel16(5, 5), [0x1234, 0xFFFF, 0x0001, 0x8001]);
        assert_eq!(img.pixel(5, 5), [0x12, 0xFF, 0x00, 0x80], "high bytes");
        // An 8-bit write widens exactly.
        img.set_pixel(6, 5, [10, 20, 30, 255]);
        assert_eq!(img.pixel16(6, 5), [2570, 5140, 7710, 65535]);
        // Tiles beyond the first are deep too; a block keeps its 16-bit values.
        img.blit_rgba16(250, 2, 2, 1, &[1, 2, 3, 65535, 258, 513, 65534, 65535]);
        assert_eq!(img.pixel16(251, 2), [258, 513, 65534, 65535]);
        assert!(img.tiles().all(|(_, t)| t.is_deep()));
        // Going down to 8 bits rounds, going up again is exact.
        let mut low = img.clone();
        low.set_deep(false);
        assert!(!low.is_deep() && low.tiles().all(|(_, t)| !t.is_deep()));
        assert_eq!(low.pixel(5, 5), [0x12, 0xFF, 0x00, 0x80]);
        assert_eq!(low.pixel(251, 2), [1, 2, 255, 255]);
        low.set_deep(true);
        assert_eq!(low.pixel16(6, 5), [2570, 5140, 7710, 65535]);
        // An 8-bit image accepts 16-bit input rounded.
        let mut eight = TiledImage::new(10, 10);
        eight.set_pixel16(1, 1, [257, 128, 129, 65535]);
        assert_eq!(eight.pixel(1, 1), [1, 0, 1, 255]);
        // An old 8-bit tile read as 16-bit is v * 257.
        let mut old = TiledImage::new(10, 10);
        old.set_pixel(0, 0, [255, 1, 0, 255]);
        assert_eq!(old.pixel16(0, 0), [65535, 257, 0, 65535]);
        // fill_rect and blit_rgba8 on a deep image widen exactly.
        let mut d = TiledImage::new_deep(40, 40);
        d.fill_rect(0, 0, 4, 4, [7, 8, 9, 255]);
        assert_eq!(d.pixel16(3, 3), [1799, 2056, 2313, 65535]);
    }

    #[test]
    fn fill_and_blit_across_tile_borders_match_pixel_by_pixel() {
        let mut a = TiledImage::new(600, 300);
        a.fill_rect(250, 250, 20, 30, [1, 2, 3, 255]);
        a.fill_rect(590, 0, 50, 4, [9, 9, 9, 255]); // runs off the right edge
        let mut b = TiledImage::new(600, 300);
        for y in 250..280 {
            for x in 250..270 {
                b.set_pixel(x, y, [1, 2, 3, 255]);
            }
        }
        for y in 0..4 {
            for x in 590..600 {
                b.set_pixel(x, y, [9, 9, 9, 255]);
            }
        }
        for y in 0..300 {
            for x in 0..600 {
                assert_eq!(a.pixel(x, y), b.pixel(x, y), "{x},{y}");
            }
        }
        // A block with a transparent left half over two tiles, partly off the image.
        let (w, h) = (40u32, 3u32);
        let data: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                if i % w < 20 {
                    [0, 0, 0, 0]
                } else {
                    [5, 6, 7, 255]
                }
            })
            .collect();
        let mut c = TiledImage::new(300, 300);
        c.blit_rgba8(236, 100, w, h, &data);
        assert_eq!(c.pixel(240, 100), [0, 0, 0, 0]);
        assert_eq!(c.pixel(256, 101), [5, 6, 7, 255]);
        assert_eq!(c.pixel(275, 102), [5, 6, 7, 255]);
        let mut d = TiledImage::new(300, 300);
        d.blit_rgba8(290, 299, w, h, &data); // mostly outside: no panic
        let mut e = TiledImage::new(300, 300);
        e.blit_rgba8(0, 0, 4, 1, &[0; 16]);
        assert_eq!(e.tiles().count(), 0, "transparent pixels make no tile");
    }

    use super::*;

    #[test]
    fn sparse_until_written() {
        let mut img = TiledImage::new(1000, 600);
        assert_eq!(img.tiles().count(), 0);
        assert_eq!(img.pixel(10, 10), [0; 4]);
        img.set_pixel(300, 10, [1, 2, 3, 4]);
        assert_eq!(img.tiles().count(), 1);
        assert_eq!(img.pixel(300, 10), [1, 2, 3, 4]);
        assert_eq!(img.tile_grid(), (4, 3));
    }

    #[test]
    fn content_bounds_ignore_transparent_pixels_and_empty_tiles() {
        let mut img = TiledImage::new(700, 400);
        assert_eq!(img.content_bounds(), None);
        img.set_pixel(300, 10, [9, 9, 9, 0]); // creates a tile, but is fully transparent
        assert_eq!(img.content_bounds(), None);
        img.set_pixel(300, 10, [9, 9, 9, 1]);
        img.set_pixel(5, 390, [1, 2, 3, 255]);
        assert_eq!(img.content_bounds(), Some((5, 10, 301, 391)));
    }

    /// The box the old code found by looking at every pixel.
    fn bounds_by_every_pixel(img: &TiledImage) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for y in 0..img.height() {
            for x in 0..img.width() {
                if img.pixel(x, y)[3] != 0 {
                    b = Some(match b {
                        None => (x, y, x + 1, y + 1),
                        Some((a, c, d, e)) => (a.min(x), c.min(y), d.max(x + 1), e.max(y + 1)),
                    });
                }
            }
        }
        b
    }

    /// Timing of a first (cold) and a repeated look at the bounds of a sparse picture, against
    /// the look at every pixel. `cargo test --release -p nvp-core content_bounds_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn content_bounds_timing() {
        let mut img = TiledImage::new(3840, 2160);
        for i in 0..400u32 {
            img.fill_rect((i * 97) % 3800, (i * 53) % 2100, 30, 20, [9, 9, 9, 255]);
        }
        let t = std::time::Instant::now();
        let every = bounds_by_every_pixel(&img);
        let slow = t.elapsed();
        let t = std::time::Instant::now();
        let cold = img.content_bounds();
        let first = t.elapsed();
        let t = std::time::Instant::now();
        let warm = img.content_bounds();
        let again = t.elapsed();
        assert_eq!(every, cold);
        assert_eq!(cold, warm);
        println!(
            "TIMING bounds of {} tiles: every pixel {slow:?}, first {first:?}, again {again:?}",
            img.tiles.len()
        );
    }

    #[test]
    fn kept_content_bounds_follow_every_kind_of_edit() {
        let mut seed = 12345u64;
        let mut rnd = |n: u32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % u64::from(n)) as u32
        };
        let mut img = TiledImage::new(600, 530);
        for step in 0..200 {
            let (x, y) = (rnd(600), rnd(530));
            match step % 6 {
                0 => img.set_pixel(x, y, [1, 2, 3, 1 + rnd(255) as u8]),
                1 => img.set_pixel(x, y, [0; 4]),
                2 => img.fill_rect(x, y, rnd(80), rnd(80), [9, 9, 9, 200]),
                3 => img.fill_rect(x, y, rnd(300), rnd(300), [0; 4]),
                4 => {
                    let key = (x / TILE_SIZE, y / TILE_SIZE);
                    let d = img.tile_mut(key).data_mut();
                    let at = ((rnd(TILE_SIZE) * TILE_SIZE + rnd(TILE_SIZE)) * 4 + 3) as usize;
                    d[at] = d[at].wrapping_add(1);
                }
                _ => {
                    // Undo puts back an older tile (its kept box goes with it).
                    let key = (x / TILE_SIZE, y / TILE_SIZE);
                    let old = img.tile(key).cloned();
                    img.fill_rect(x, y, 40, 40, [5, 5, 5, 255]);
                    assert_eq!(img.content_bounds(), bounds_by_every_pixel(&img));
                    img.set_tile(key, old);
                }
            }
            assert_eq!(
                img.content_bounds(),
                bounds_by_every_pixel(&img),
                "step {step}"
            );
            if step == 100 {
                // Made smaller with paint left past the new edge, then the depth changed.
                img.resize(410, 300);
                img.set_depth(Depth::U16);
            }
        }
    }

    #[test]
    fn writes_outside_the_image_are_ignored() {
        let mut img = TiledImage::new(10, 10);
        img.set_pixel(10, 0, [9; 4]);
        img.fill_rect(5, 5, 100, 100, [7; 4]);
        assert_eq!(img.pixel(9, 9), [7; 4]);
        assert_eq!(img.pixel(10, 10), [0; 4]);
    }

    #[test]
    fn blit_copies_clips_and_skips_transparent_tiles() {
        let mut img = TiledImage::new(300, 300);
        // 2x2 block: opaque red, transparent, transparent, opaque blue.
        let block = [
            255, 0, 0, 255, 0, 0, 0, 0, //
            0, 0, 0, 0, 0, 0, 255, 255,
        ];
        img.blit_rgba8(10, 10, 2, 2, &block);
        assert_eq!(img.pixel(10, 10), [255, 0, 0, 255]);
        assert_eq!(img.pixel(11, 11), [0, 0, 255, 255]);
        assert_eq!(img.pixel(11, 10), [0; 4]);

        // A fully transparent block in an empty tile creates nothing.
        let mut empty = TiledImage::new(300, 300);
        empty.blit_rgba8(280, 280, 2, 2, &[0u8; 16]);
        assert_eq!(empty.tiles().count(), 0);

        // Partly outside: only the inside part is copied, no panic.
        let mut edge = TiledImage::new(10, 10);
        edge.blit_rgba8(9, 9, 2, 2, &[7u8; 16]);
        assert_eq!(edge.pixel(9, 9), [7; 4]);
    }

    #[test]
    fn mutation_changes_version_but_clone_keeps_it() {
        let mut img = TiledImage::new(256, 256);
        img.set_pixel(0, 0, [1; 4]);
        let v1 = img.tile((0, 0)).map(Tile::version);
        let copy = img.tile((0, 0)).cloned();
        img.set_pixel(1, 0, [2; 4]);
        assert_ne!(v1, img.tile((0, 0)).map(Tile::version));
        assert_eq!(v1, copy.map(|t| t.version()));
    }
}
