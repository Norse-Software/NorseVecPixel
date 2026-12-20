//! Composites the layer tree on the GPU.
//!
//! Every pixel layer has a texture that covers only the tiles it actually uses (the bounding
//! box of its present tiles), RGBA8, sRGB-encoded; the shader decodes it with the exact
//! curve. The texture grows when the layer grows (never shrinks, to avoid thrashing). Dirty
//! tiles are uploaded by comparing tile versions.
//!
//! Layers are blended one by one into a linear RGBA16F work texture, ping-ponging between
//! two textures; a small pixel layer is drawn in place over its own rectangle only, and one
//! that cannot reach the target is left out (`BoundedPasses`). Groups are isolated: their children are composited into their own pair of
//! textures first, then blended as one layer. The finished canvas is copied into a display
//! texture with a full mip chain, which the presenter samples when zoomed out.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::BufferInit;

mod frames;
mod interaction;
pub use frames::{FramePipes, FrameReader, frame_texture};
pub use interaction::{AdaptiveRes, INTERACTION_FRAME_BUDGET_MS, InteractionReport};
use nvp_core::{Adjustment, Document, Filter, LayerId, LayerKind, TILE_SIZE, Transform};

/// The longest side of a canvas the compositor accepts at all.
const MAX_CANVAS_SIDE: u32 = 200_000;

/// The memory idle work textures may keep between two composes (bytes). Small canvases keep
/// many (making one is cheap but not free), big ones only `KEEP_WORK_TEXTURES`.
const IDLE_WORK_BYTES: u64 = 192 << 20;
/// Work textures always kept between two composes, whatever their size.
const KEEP_WORK_TEXTURES: usize = 2;

pub(crate) const WORK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// 16-bit layers are held as half floats (the work textures are half floats too).
const DEEP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Added to a blend pass's mode number: the layer is clipped to what is already below it.
const CLIP_BIT: u32 = 0x100;

/// Added to a blend pass's mode number: drawn content whose edges are mixed on encoded values
/// (`nvp_core::edges`).
const EDGE_BIT: u32 = 0x200;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    mode: u32,
    opacity: f32,
    src_is_srgb: u32,
    nearest: u32,
    src_origin: [i32; 2],
    src_size: [i32; 2],
    mask_origin: [i32; 2],
    mask_size: [i32; 2],
    mask_default: f32,
    mask_enabled: u32,
    src_xform: u32,
    mask_xform: u32,
    inv0: [f32; 4],
    inv1: [f32; 4],
    src_k: f32,
    pad_a: f32,
    /// 1 = `EDGE_BIT` (the shader's `edges`).
    pad_b: f32,
    /// 1 = an sRGB-blended document (`Compositor::encoded`): blend ranges read encoded values.
    encoded: f32,
    /// Blend ranges (see `nvp_core::BlendIf`): the layer's own, then what is below it.
    bi_this: [f32; 4],
    bi_under: [f32; 4],
    /// Texels of the mask texture per layer pixel (1, or 1/2^n for a reduced copy).
    mask_k: f32,
    pad_c: f32,
    pad_d: f32,
    pad_e: f32,
}

/// No blend ranges: everything shows.
const OPEN_BLEND_IF: [f32; 8] = [0.0, 0.0, 255.0, 255.0, 0.0, 0.0, 255.0, 255.0];

/// The blend ranges of a layer as the shader wants them (the open range when it has none).
fn blend_if_floats(layer: &nvp_core::Layer) -> [f32; 8] {
    let b = layer.blend_if.unwrap_or_default();
    [
        b.this[0], b.this[1], b.this[2], b.this[3], b.under[0], b.under[1], b.under[2], b.under[3],
    ]
}

fn shifted(p: Placement, by: (i32, i32)) -> Placement {
    Placement {
        origin: (
            p.origin.0.saturating_add(by.0),
            p.origin.1.saturating_add(by.1),
        ),
        size: p.size,
    }
}

/// Width and height in pixels.
pub type Size = (u32, u32);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct AdjustParams {
    kind: u32,
    opacity: f32,
    mask_enabled: u32,
    hdr: u32,
    mask_origin: [i32; 2],
    mask_size: [i32; 2],
    mask_default: f32,
    /// 1 = an sRGB-blended document: the backdrop holds encoded values.
    encoded: u32,
    pad2: u32,
    pad3: u32,
    p0: [f32; 4],
    p1: [f32; 4],
    p2: [f32; 4],
    /// Target pixel -> canvas point (a, b, c, d) and (tx, ty, 0, 0): where a mask is looked up.
    mxf0: [f32; 4],
    mxf1: [f32; 4],
    /// Baked curves (see `Adjustment::lut`); zeros for other kinds.
    lut: [[f32; 4]; nvp_core::adjust::LUT_SIZE],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FilterParams {
    kind: u32,
    opacity: f32,
    mask_enabled: u32,
    taps: u32,
    mask_origin: [i32; 2],
    mask_size: [i32; 2],
    mask_default: f32,
    /// 1: draw only the behind effect (`detailplan::is_behind_effect`); the layers it acts on
    /// are the auxiliary texture.
    effect_only: u32,
    /// 1 in a 32-bit float document: light-making filters (lens flare) may pass white.
    hdr: u32,
    /// 1 = an sRGB-blended document: working values are encoded (see `nvp_raster::space`).
    encoded: u32,
    size: [i32; 2],
    dir: [f32; 2],
    p0: [f32; 4],
    p1: [f32; 4],
    /// Target pixel -> canvas point (a, b, c, d) and (tx, ty, 0, 0): where a mask is looked up.
    mxf0: [f32; 4],
    mxf1: [f32; 4],
    /// The canvas size (x, y).
    canvas: [f32; 4],
    /// The filter's settings 8..12.
    p2: [f32; 4],
}

/// Floats in the filter kernel uniform: 151 vec4s, enough for a blur radius of 100
/// (3 sigma = 300 taps each side, 601 weights).
const KERNEL_FLOATS: usize = 604;

/// Where a source texture sits on the canvas, and how big it is.
#[derive(Clone, Copy)]
pub(crate) struct Placement {
    origin: (i32, i32),
    size: (i32, i32),
}

/// A texture that covers only the tiles of a layer (or mask) that exist, growing as needed.
struct SparseTex {
    texture: wgpu::Texture,
    /// Tile coordinates of the top-left tile the texture covers.
    origin_tile: (u32, u32),
    /// Number of tile columns and rows covered.
    grid: (u32, u32),
    /// Texture size in pixels (clipped at the canvas edge).
    size: (u32, u32),
    /// Version of each tile as last uploaded.
    uploaded: HashMap<(u32, u32), u64>,
    /// Value of every byte in areas without a tile (0 for pixels, the default for masks).
    fill: u8,
    /// The texture format and its bytes per pixel (RGBA8 for 8-bit layers, RGBA16F for 16-bit).
    format: wgpu::TextureFormat,
    bytes_per_pixel: u32,
    /// The texture holds LINEAR values (a floating-point layer), not sRGB-encoded ones.
    linear: bool,
    /// Texels per layer pixel: 1 for a layer's own tiles, 1/2^n for a reduced copy of a huge layer.
    k: f32,
    /// The size of the picture (or mask) this texture was made for. When that changes (text
    /// re-rendered at another size, a picture replaced), the texture is rebuilt from scratch.
    extent: Size,
    /// Changes (to a number never used before) whenever the texture is made or anything is
    /// written into it: what a cached part of an interaction frame was drawn from.
    content_gen: u64,
}

/// A number no texture content had before (see `SparseTex::content_gen`).
fn next_gen() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl SparseTex {
    fn placement(&self) -> Placement {
        Placement {
            origin: (
                (self.origin_tile.0 * TILE_SIZE) as i32,
                (self.origin_tile.1 * TILE_SIZE) as i32,
            ),
            size: (self.size.0 as i32, self.size.1 as i32),
        }
    }
}

/// An inclusive range of tiles `(tx0, ty0, tx1, ty1)`.
type TileRange = (u32, u32, u32, u32);

/// How a picture longer than the GPU's texture limit is put on the GPU for one target: made `f`
/// times smaller (`f` = 1: its own pixels), and only the tiles of that (reduced) picture in the
/// range. `None` when no part of it can show.
///
/// `f` is the smallest power of two for which the tiles that can reach the target fit one
/// texture, so a picture shown whole and smaller than its pixels (a big photo placed on a small
/// canvas) shows completely instead of being cut at the limit. `f` is at most `largest` (a power
/// of two, at most `TILE_SIZE`).
fn plan_window(
    to_target: Transform,
    target: Size,
    size: Size,
    max_side: u32,
    largest: u32,
) -> Option<(u32, TileRange)> {
    let cap = (max_side / TILE_SIZE).max(1);
    let mut f = 1u32;
    loop {
        let reduced = (size.0.div_ceil(f), size.1.div_ceil(f));
        let to = if f == 1 {
            to_target
        } else {
            Transform::scale_about(f as f32, f as f32, (0.0, 0.0)).then(to_target)
        };
        let (a, b, c, d) = tiles_reaching(to, target, reduced)?;
        if (c - a < cap && d - b < cap) || f >= largest.min(TILE_SIZE) {
            // At the largest reduction a window that still does not fit is cut at the far edge
            // (a thin strip of that edge stays empty).
            return Some((f, (a, b, c.min(a + cap - 1), d.min(b + cap - 1))));
        }
        f *= 2;
    }
}

/// The tiles of a picture of `size` pixels that can show on a canvas of `canvas` pixels when the
/// picture is placed by `to_canvas` (inclusive tile ranges `(tx0, ty0, tx1, ty1)`); `None` when
/// none can. A margin of two pixels leaves room for smooth sampling.
fn tiles_reaching(to_canvas: Transform, canvas: Size, size: Size) -> Option<TileRange> {
    let inverse = to_canvas.inverse()?;
    let corners = [
        (0.0, 0.0),
        (canvas.0 as f32, 0.0),
        (0.0, canvas.1 as f32),
        (canvas.0 as f32, canvas.1 as f32),
    ];
    let mut lo = (f32::MAX, f32::MAX);
    let mut hi = (f32::MIN, f32::MIN);
    for c in corners {
        let (x, y) = inverse.apply(c);
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
    }
    if !(lo.0.is_finite() && lo.1.is_finite() && hi.0.is_finite() && hi.1.is_finite()) {
        return None;
    }
    let (x0, y0) = ((lo.0 - 2.0).max(0.0), (lo.1 - 2.0).max(0.0));
    let (x1, y1) = (
        (hi.0 + 2.0).min(size.0 as f32),
        (hi.1 + 2.0).min(size.1 as f32),
    );
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let ts = TILE_SIZE as f32;
    let (tx0, ty0) = ((x0 / ts) as u32, (y0 / ts) as u32);
    let (tx1, ty1) = (
        ((x1 - 1.0).max(0.0) / ts) as u32,
        ((y1 - 1.0).max(0.0) / ts) as u32,
    );
    Some((tx0, ty0, tx1, ty1))
}

/// A reduced copy of a layer mask longer than a texture can be: every `f` x `f` block is one
/// value (the mean; areas without a tile count as the mask's default). Only the tiles that
/// changed are worked out again.
struct ReducedMask {
    f: u32,
    size: Size,
    default: u8,
    /// Reduced tiles with a version number of their own.
    tiles: HashMap<(u32, u32), (u64, Vec<u8>)>,
    /// The version of every source tile as last seen.
    seen: HashMap<(u32, u32), u64>,
}

impl ReducedMask {
    fn new(f: u32, size: Size, default: u8) -> Self {
        Self {
            f,
            size,
            default,
            tiles: HashMap::new(),
            seen: HashMap::new(),
        }
    }

    fn update(&mut self, mask: &nvp_core::LayerMask, f: u32) {
        let size = (mask.width().div_ceil(f), mask.height().div_ceil(f));
        if self.f != f || self.size != size || self.default != mask.default_value() {
            *self = Self::new(f, size, mask.default_value());
        }
        let mut dirty: HashSet<(u32, u32)> = HashSet::new();
        for (key, _) in mask.tiles() {
            let v = mask.tile_version(key).unwrap_or(0);
            if self.seen.get(&key) != Some(&v) {
                self.seen.insert(key, v);
                dirty.insert((key.0 / f, key.1 / f));
            }
        }
        let gone: Vec<_> = self
            .seen
            .keys()
            .filter(|k| mask.tile(**k).is_none())
            .copied()
            .collect();
        for key in gone {
            self.seen.remove(&key);
            dirty.insert((key.0 / f, key.1 / f));
        }
        let ts = TILE_SIZE as usize;
        let block = ts / f as usize;
        let n = f * f;
        for rk in dirty {
            let mut out = vec![self.default; ts * ts];
            let mut any = false;
            for sy in 0..f {
                for sx in 0..f {
                    let Some(data) = mask.tile((rk.0 * f + sx, rk.1 * f + sy)) else {
                        continue;
                    };
                    any = true;
                    for oy in 0..block {
                        for ox in 0..block {
                            let mut sum = 0u32;
                            for dy in 0..f as usize {
                                let row = (oy * f as usize + dy) * ts + ox * f as usize;
                                for v in &data[row..row + f as usize] {
                                    sum += u32::from(*v);
                                }
                            }
                            let o = (sy as usize * block + oy) * ts + sx as usize * block + ox;
                            out[o] = ((sum + n / 2) / n) as u8;
                        }
                    }
                }
            }
            if any {
                self.tiles.insert(rk, (next_gen(), out));
            } else {
                self.tiles.remove(&rk);
            }
        }
    }
}

/// A reduced copy of a layer picture that is longer than a texture can be, kept on the processor:
/// every `f` x `f` block of the layer is one pixel (colour averaged with its alpha as weight).
/// Only the tiles that changed are worked out again.
struct Reduced {
    f: u32,
    image: nvp_core::TiledImage,
    /// The version of every source tile as last seen.
    seen: HashMap<(u32, u32), u64>,
}

impl Reduced {
    fn new(f: u32, size: Size) -> Self {
        Self {
            f,
            image: nvp_core::TiledImage::new(size.0.div_ceil(f), size.1.div_ceil(f)),
            seen: HashMap::new(),
        }
    }

    /// Brings the copy in line with `img` (made `f` times smaller).
    fn update(&mut self, img: &nvp_core::TiledImage, f: u32) {
        let size = (img.width().div_ceil(f), img.height().div_ceil(f));
        if self.f != f || (self.image.width(), self.image.height()) != size {
            *self = Self::new(f, (img.width(), img.height()));
        }
        let mut dirty: HashSet<(u32, u32)> = HashSet::new();
        for (key, tile) in img.tiles() {
            if self.seen.get(&key) != Some(&tile.version()) {
                self.seen.insert(key, tile.version());
                dirty.insert((key.0 / f, key.1 / f));
            }
        }
        let gone: Vec<_> = self
            .seen
            .keys()
            .filter(|k| img.tile(**k).is_none())
            .copied()
            .collect();
        for key in gone {
            self.seen.remove(&key);
            dirty.insert((key.0 / f, key.1 / f));
        }
        let block = (TILE_SIZE / f) as usize;
        let ts = TILE_SIZE as usize;
        for rk in dirty {
            let mut out = vec![0u8; ts * ts * 4];
            let mut any = false;
            for sy in 0..f {
                for sx in 0..f {
                    let Some(tile) = img.tile((rk.0 * f + sx, rk.1 * f + sy)) else {
                        continue;
                    };
                    any = true;
                    let data = tile.data();
                    for oy in 0..block {
                        for ox in 0..block {
                            let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
                            for dy in 0..f as usize {
                                for dx in 0..f as usize {
                                    let i =
                                        ((oy * f as usize + dy) * ts + ox * f as usize + dx) * 4;
                                    let w = u32::from(data[i + 3]);
                                    r += u32::from(data[i]) * w;
                                    g += u32::from(data[i + 1]) * w;
                                    b += u32::from(data[i + 2]) * w;
                                    a += w;
                                }
                            }
                            if a == 0 {
                                continue;
                            }
                            let n = f * f;
                            let o =
                                (((sy as usize) * block + oy) * ts + (sx as usize) * block + ox)
                                    * 4;
                            out[o] = (r / a) as u8;
                            out[o + 1] = (g / a) as u8;
                            out[o + 2] = (b / a) as u8;
                            out[o + 3] = ((a + n / 2) / n) as u8;
                        }
                    }
                }
            }
            self.image.set_tile(
                rk,
                if any {
                    nvp_core::Tile::from_data(out)
                } else {
                    None
                },
            );
        }
    }
}

/// What `sync_sparse` needs to know about one tile: key, version, the 8-bit bytes, and what a
/// 16-bit or floating-point tile adds to them.
type TileRef<'a> = ((u32, u32), u64, &'a [u8], Extra<'a>);

/// The extra planes of a tile beyond its 8-bit bytes.
#[derive(Clone, Copy)]
enum Extra<'a> {
    None,
    /// The low bytes of 16-bit values.
    Lo(&'a [u8]),
    /// The true linear values of a floating-point tile.
    Float(&'a [f32]),
}

/// A floating-point tile as RGBA half floats (little endian); values are cut to what a half float
/// holds, NaN becomes 0. A tile without float values (an 8-bit tile in a float picture) is
/// decoded from its bytes.
fn float_to_half(hi: &[u8], fl: Option<&[f32]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(hi.len() * 2);
    for (i, &h) in hi.iter().enumerate() {
        let v = match fl {
            Some(fl) => fl[i],
            None if i % 4 == 3 => f32::from(h) / 255.0,
            None => nvp_core::decode8(h),
        };
        let v = if v.is_nan() {
            0.0
        } else {
            v.clamp(-65504.0, 65504.0)
        };
        out.extend_from_slice(&f16_bits(v).to_le_bytes());
    }
    out
}

/// Half-precision bits of every 16-bit value `v / 65535` (made once).
fn half_table() -> &'static [u16] {
    static T: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        (0..=65535u32)
            .map(|v| f16_bits(v as f32 / 65535.0))
            .collect()
    })
}

/// The nearest half-precision float (ties to even) for a finite `f`.
pub(crate) fn f16_bits(f: f32) -> u16 {
    let b = f.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xFF) as i32 - 127 + 15;
    let man = b & 0x007F_FFFF;
    if exp >= 31 {
        return sign | 0x7C00;
    }
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = man | 0x0080_0000;
        let shift = (14 - exp) as u32;
        let mut half = (m >> shift) as u16;
        let rem = m & ((1 << shift) - 1);
        let halfway = 1 << (shift - 1);
        if rem > halfway || (rem == halfway && half & 1 == 1) {
            half += 1;
        }
        return sign | half;
    }
    let mut half = ((exp as u16) << 10) | (man >> 13) as u16;
    let rem = man & 0x1FFF;
    if rem > 0x1000 || (rem == 0x1000 && half & 1 == 1) {
        half += 1;
    }
    sign | half
}

/// A 16-bit tile (high bytes, low bytes if any) as RGBA half floats, little endian: the encoded
/// value divided by 65535. A tile without a low plane is a widened 8-bit tile.
fn tile_to_half(hi: &[u8], lo: Option<&[u8]>) -> Vec<u8> {
    let table = half_table();
    let mut out = Vec::with_capacity(hi.len() * 2);
    for (i, &h) in hi.iter().enumerate() {
        let l = lo.map_or(h, |l| l[i]);
        let v = usize::from(h) << 8 | usize::from(l);
        out.extend_from_slice(&table[v].to_le_bytes());
    }
    out
}

/// Brings `slot` in line with `tiles`: allocates or grows the texture, uploads changed tiles,
/// clears tiles that went away. `bytes_per_pixel` is 4 for RGBA8 layers and 1 for masks;
/// `fill` is what tile-less areas must read as.
#[allow(clippy::too_many_arguments)]
fn sync_sparse(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    canvas: Size,
    slot: &mut Option<SparseTex>,
    tiles: &[TileRef<'_>],
    format: wgpu::TextureFormat,
    bytes_per_pixel: u32,
    linear: bool,
    fill: u8,
    limit: Option<u32>,
) {
    // Bounding box (in tiles) of the tiles that exist.
    let mut bbox: Option<(u32, u32, u32, u32)> = None;
    for &((tx, ty), _, _, _) in tiles {
        bbox = Some(match bbox {
            None => (tx, ty, tx, ty),
            Some((a, b, c, d)) => (a.min(tx), b.min(ty), c.max(tx), d.max(ty)),
        });
    }
    let Some((mut x0, mut y0, mut x1, mut y1)) = bbox else {
        *slot = None; // nothing to show: frees the memory
        return;
    };
    // A changed fill value (an inverted mask), or a picture of another size, invalidates
    // everything on the GPU.
    if slot.as_ref().is_some_and(|t| {
        t.fill != fill || t.extent != canvas || t.format != format || t.linear != linear
    }) {
        *slot = None;
    }
    if let Some(old) = slot.as_ref() {
        let (ux0, uy0) = (x0.min(old.origin_tile.0), y0.min(old.origin_tile.1));
        let ux1 = x1.max(old.origin_tile.0 + old.grid.0 - 1);
        let uy1 = y1.max(old.origin_tile.1 + old.grid.1 - 1);
        // A texture that would grow past the GPU's limit starts again from the tiles wanted now.
        let too_long = limit
            .is_some_and(|l| (ux1 - ux0 + 1) * TILE_SIZE > l || (uy1 - uy0 + 1) * TILE_SIZE > l);
        if too_long {
            *slot = None;
        } else {
            (x0, y0, x1, y1) = (ux0, uy0, ux1, uy1);
        }
    }
    let grid = (x1 - x0 + 1, y1 - y0 + 1);
    let needs_new = slot
        .as_ref()
        .is_none_or(|t| t.origin_tile != (x0, y0) || t.grid != grid);
    if needs_new {
        let size = (
            (grid.0 * TILE_SIZE).min(canvas.0 - x0 * TILE_SIZE),
            (grid.1 * TILE_SIZE).min(canvas.1 - y0 * TILE_SIZE),
        );
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sparse"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        // Everything below is submitted right away: `queue.write_texture` calls made later
        // take effect before any later submission, so a copy recorded in the compose encoder
        // would overwrite tiles that were just re-uploaded.
        let mut encoder = device.create_command_encoder(&Default::default());
        if fill != 0 {
            let view = texture.create_view(&Default::default());
            let v = f64::from(fill) / 255.0;
            let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fill"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: v,
                            g: v,
                            b: v,
                            a: v,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        let mut uploaded = HashMap::new();
        if let Some(old) = slot.take() {
            encoder.copy_texture_to_texture(
                old.texture.as_image_copy(),
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: (old.origin_tile.0 - x0) * TILE_SIZE,
                        y: (old.origin_tile.1 - y0) * TILE_SIZE,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: old.size.0,
                    height: old.size.1,
                    depth_or_array_layers: 1,
                },
            );
            uploaded = old.uploaded;
        }
        queue.submit([encoder.finish()]);
        *slot = Some(SparseTex {
            texture,
            origin_tile: (x0, y0),
            grid,
            size,
            uploaded,
            fill,
            format,
            bytes_per_pixel,
            linear,
            k: 1.0,
            extent: canvas,
            content_gen: next_gen(),
        });
    }

    let Some(st) = slot.as_mut() else { return };
    // Tiles that changed or appeared. Neighbours in a row go up together: one big copy is far
    // cheaper than one per tile (opening a big document uploads thousands).
    let mut dirty: Vec<TileRef<'_>> = tiles
        .iter()
        .filter(|(key, version, _, _)| st.uploaded.get(key) != Some(version))
        .copied()
        .collect();
    dirty.sort_by_key(|&((tx, ty), _, _, _)| (ty, tx));
    if !dirty.is_empty() {
        st.content_gen = next_gen();
    }
    let deep = format == wgpu::TextureFormat::Rgba16Float;
    let mut i = 0;
    while i < dirty.len() {
        let ((tx, ty), _, _, _) = dirty[i];
        let mut n = 1;
        while i + n < dirty.len() && dirty[i + n].0 == (tx + n as u32, ty) && n < MAX_RUN {
            n += 1;
        }
        let halves: Vec<Vec<u8>> = if deep {
            dirty[i..i + n]
                .iter()
                .map(|d| match d.3 {
                    Extra::Lo(lo) => tile_to_half(d.2, Some(lo)),
                    Extra::Float(fl) => float_to_half(d.2, Some(fl)),
                    Extra::None if linear => float_to_half(d.2, None),
                    Extra::None => tile_to_half(d.2, None),
                })
                .collect()
        } else {
            Vec::new()
        };
        let run: Vec<&[u8]> = if deep {
            halves.iter().map(Vec::as_slice).collect()
        } else {
            dirty[i..i + n].iter().map(|d| d.2).collect()
        };
        write_run(queue, st, (tx, ty), &run, bytes_per_pixel);
        for &(key, version, _, _) in &dirty[i..i + n] {
            st.uploaded.insert(key, version);
        }
        i += n;
    }
    // Tiles that disappeared (undo of a stroke that created them): reset them on the GPU.
    let present: HashSet<_> = tiles.iter().map(|t| t.0).collect();
    let gone: Vec<_> = st
        .uploaded
        .keys()
        .filter(|k| !present.contains(*k))
        .copied()
        .collect();
    if !gone.is_empty() {
        st.content_gen = next_gen();
        let blank = vec![fill; (TILE_SIZE * TILE_SIZE * bytes_per_pixel) as usize];
        for key in gone {
            write_tile(queue, st, key, &blank, bytes_per_pixel);
            st.uploaded.remove(&key);
        }
    }
}

/// How a blend pass reads its source.
struct Source<'a> {
    view: &'a wgpu::TextureView,
    placement: Placement,
    srgb: bool,
    /// The source is a layer's own picture (it is placed through the layer's transform), not
    /// the result of a group.
    layer: bool,
    /// Texels of the texture per layer pixel (1, or 1/2^n for a reduced copy of a huge layer).
    k: f32,
    /// The texture is already in target pixels (placed by `placement` only), even though the
    /// layer has a transform for its mask: a detail picture drawn at the view's scale.
    direct: bool,
}

/// How a blend pass applies a layer mask.
struct MaskUse {
    enabled: bool,
    default: f32,
    placement: Placement,
    view: Option<wgpu::TextureView>,
    /// The layer's effective transform when it is more than a whole-pixel move (the mask is
    /// then sampled bilinearly); a whole-pixel move is folded into `placement`.
    general: bool,
    /// Texels of the mask texture per layer pixel (1, or 1/2^n for a reduced copy).
    k: f32,
}

impl MaskUse {
    fn off() -> Self {
        Self {
            enabled: false,
            default: 1.0,
            placement: Placement {
                origin: (0, 0),
                size: (0, 0),
            },
            view: None,
            general: false,
            k: 1.0,
        }
    }
}

/// How a layer's own pixel grid maps onto the canvas in a blend pass.
#[derive(Clone, Copy)]
struct Place {
    /// Whole-pixel move applied to the texture placements (fast path).
    shift: (i32, i32),
    /// Inverse matrix (canvas -> layer) when the transform is not a whole-pixel move.
    inverse: Option<Transform>,
    /// A 3D or motion-blurred layer (`nvp_core::space3d`): sampled through these maps instead.
    space: Option<SpaceUse>,
}

/// The samples of a 3D or motion-blurred layer in a blend pass: target -> layer homographies
/// for the shader and the layer -> target maps they undo (for the pass's reach).
#[derive(Clone, Copy)]
struct SpaceUse {
    count: usize,
    shade: [f32; 3],
    /// Rows x, y, w of each target -> layer map as the shader wants them (vec4 each).
    rows: [[f32; 4]; 3 * nvp_core::space3d::MAX_BLUR_SAMPLES],
    forward: [nvp_core::Homography; nvp_core::space3d::MAX_BLUR_SAMPLES],
}

impl SpaceUse {
    /// The samples of `shown` seen through `camera` (canvas -> target; `None` = the canvas).
    fn of(shown: &nvp_core::space3d::Shown, camera: Option<Transform>) -> Option<SpaceUse> {
        let mut u = SpaceUse {
            count: 0,
            shade: shown.shade,
            rows: [[0.0; 4]; 3 * nvp_core::space3d::MAX_BLUR_SAMPLES],
            forward: [nvp_core::Homography::IDENTITY; nvp_core::space3d::MAX_BLUR_SAMPLES],
        };
        for m in shown.maps.iter().take(nvp_core::space3d::MAX_BLUR_SAMPLES) {
            let fwd = match camera {
                Some(c) => m.then(nvp_core::Homography::from_affine(c)),
                None => *m,
            };
            let Some(inv) = fwd.inverse() else { continue };
            let k = u.count;
            let v = inv.to_f32();
            u.rows[3 * k] = [v[0], v[1], v[2], 0.0];
            u.rows[3 * k + 1] = [v[3], v[4], v[5], 0.0];
            u.rows[3 * k + 2] = [v[6], v[7], v[8], 0.0];
            u.forward[k] = fwd;
            u.count += 1;
        }
        (u.count > 0).then_some(u)
    }

    /// The uniform the blend shader reads (`Space` in blend.wgsl).
    fn uniform(&self) -> [[f32; 4]; SPACE_VEC4S] {
        let mut out = [[0.0f32; 4]; SPACE_VEC4S];
        out[0] = [
            self.count as f32,
            self.shade[0],
            self.shade[1],
            self.shade[2],
        ];
        out[1..].copy_from_slice(&self.rows);
        out
    }

    /// The target pixels the layer's picture (texels at `placement`, `k` per layer pixel) can
    /// reach through any of the samples: like `layer_reach` for a homography.
    fn reach(&self, placement: Placement, k: f32, target: Size) -> Reach {
        let whole = Reach::Rect(0, 0, target.0, target.1);
        let k = f64::from(k);
        if target.0 == 0 || target.1 == 0 || placement.size.0 <= 0 || placement.size.1 <= 0 {
            return Reach::Nothing;
        }
        if !(k.is_finite() && k > 0.0) {
            return whole;
        }
        let r = (
            (f64::from(placement.origin.0) - 0.5) / k,
            (f64::from(placement.origin.1) - 0.5) / k,
            (f64::from(placement.origin.0) + f64::from(placement.size.0) + 0.5) / k,
            (f64::from(placement.origin.1) + f64::from(placement.size.1) + 0.5) / k,
        );
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for m in &self.forward[..self.count] {
            let Some(b) = m.bounds_of(r) else {
                return whole;
            };
            x0 = x0.min(b.0);
            y0 = y0.min(b.1);
            x1 = x1.max(b.2);
            y1 = y1.max(b.3);
        }
        let lim = 4.0e9;
        let px = |v: f64| v.clamp(-lim, lim) as i64;
        let (x0, y0, x1, y1) = (
            (px((x0 - 0.5).floor()) - 2).max(0),
            (px((y0 - 0.5).floor()) - 2).max(0),
            (px((x1 - 0.5).ceil()) + 3).min(i64::from(target.0)),
            (px((y1 - 0.5).ceil()) + 3).min(i64::from(target.1)),
        );
        if x1 <= x0 || y1 <= y0 {
            return Reach::Nothing;
        }
        Reach::Rect(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
    }
}

/// vec4s in the blend shader's `Space` uniform: the head and three rows per sample.
const SPACE_VEC4S: usize = 1 + 3 * nvp_core::space3d::MAX_BLUR_SAMPLES;

impl Place {
    const NONE: Place = Place {
        shift: (0, 0),
        inverse: None,
        space: None,
    };

    fn of(doc: &Document, id: LayerId) -> Place {
        let eff = doc.display_transform(id);
        if let Some(shift) = eff.integer_translation() {
            return Place {
                shift,
                inverse: None,
                space: None,
            };
        }
        match eff.inverse() {
            Some(inv) => Place {
                shift: (0, 0),
                inverse: Some(inv),
                space: None,
            },
            // A collapsed layer shows nothing: sample far away from its texture.
            None => Place {
                shift: (i32::MAX / 2, 0),
                inverse: None,
                space: None,
            },
        }
    }
}

/// How the canvas is seen in a detail render: `camera` maps canvas points to pixels of the
/// target texture.
#[derive(Clone, Copy, Debug)]
pub struct DetailView {
    pub camera: Transform,
    pub size: Size,
    /// Layers made of pixels are sampled nearest-neighbour (the pixel grid shows when zoomed in)
    /// instead of smoothed.
    pub nearest: bool,
}

/// A layer drawn afresh at the view's scale (a shape or text), as straight sRGB RGBA8 covering
/// `size` target pixels from `origin`. It replaces the layer's own pixels in the detail render.
///
/// The pixels are either `rgba` (the whole picture) or, when `pieces` is not empty, those pieces
/// laid into a picture of `size` that is transparent elsewhere (`rgba` is then not used). Pieces
/// are tiles of a tiled detail render, shared with its cache; parts of a piece outside the
/// picture are left out.
#[derive(Clone)]
pub struct DetailPicture {
    pub id: LayerId,
    pub origin: (i32, i32),
    pub size: Size,
    pub rgba: Vec<u8>,
    pub pieces: Vec<DetailPiece>,
}

/// Part of a [`DetailPicture`]: straight sRGB RGBA8 covering `size` target pixels from `origin`
/// (target pixels, like the picture's own origin).
#[derive(Clone, Debug)]
pub struct DetailPiece {
    pub origin: (i32, i32),
    pub size: Size,
    pub rgba: std::sync::Arc<Vec<u8>>,
}

impl DetailPicture {
    /// Bytes of picture data it holds (pieces shared with a cache count fully).
    pub fn bytes(&self) -> usize {
        self.rgba.len() + self.pieces.iter().map(|p| p.rgba.len()).sum::<usize>()
    }
}

/// Writes the parts of `pieces` that lie inside the picture at `origin` of `size` into
/// `texture` (a picture of that size); pieces with a wrong byte count are left out.
fn write_pieces(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    origin: (i32, i32),
    size: Size,
    pieces: &[DetailPiece],
) {
    let (px0, py0) = (i64::from(origin.0), i64::from(origin.1));
    let (px1, py1) = (px0 + i64::from(size.0), py0 + i64::from(size.1));
    for piece in pieces {
        let (w, h) = (i64::from(piece.size.0), i64::from(piece.size.1));
        if w == 0 || h == 0 || piece.rgba.len() as i64 != w * h * 4 {
            continue;
        }
        let (x0, y0) = (i64::from(piece.origin.0), i64::from(piece.origin.1));
        let (ix0, iy0) = (x0.max(px0), y0.max(py0));
        let (ix1, iy1) = ((x0 + w).min(px1), (y0 + h).min(py1));
        if ix1 <= ix0 || iy1 <= iy0 {
            continue;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: (ix0 - px0) as u32,
                    y: (iy0 - py0) as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &piece.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: (((iy0 - y0) * w + (ix0 - x0)) * 4) as u64,
                bytes_per_row: Some((w * 4) as u32),
                rows_per_image: Some(h as u32),
            },
            wgpu::Extent3d {
                width: (ix1 - ix0) as u32,
                height: (iy1 - iy0) as u32,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// What a tiled detail picture was made of: its size and every piece (shared pixels) with its
/// place relative to the picture.
struct PiecesKey {
    size: Size,
    pieces: Vec<PlacedPiece>,
}

/// A piece's pixels, its place relative to its picture and its size.
type PlacedPiece = (std::sync::Arc<Vec<u8>>, (i32, i32), Size);

impl PiecesKey {
    fn of(p: &DetailPicture) -> Self {
        Self {
            size: p.size,
            pieces: p
                .pieces
                .iter()
                .map(|q| {
                    (
                        q.rgba.clone(),
                        (q.origin.0 - p.origin.0, q.origin.1 - p.origin.1),
                        q.size,
                    )
                })
                .collect(),
        }
    }

    fn same(&self, o: &Self) -> bool {
        self.size == o.size
            && self.pieces.len() == o.pieces.len()
            && self
                .pieces
                .iter()
                .zip(&o.pieces)
                .all(|(a, b)| std::sync::Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1 && a.2 == b.2)
    }
}

struct UploadedPicture {
    texture: wgpu::Texture,
    origin: (i32, i32),
    size: Size,
}

struct DetailCtx {
    /// The size of the canvas itself (the compositor's `size` is the render's during a detail render).
    canvas: Size,
    camera: Transform,
    nearest: bool,
    pictures: HashMap<LayerId, UploadedPicture>,
    /// The render of the view (shows real pixels of huge layers) rather than the reduced copy
    /// of a canvas that is too long for a texture.
    view: bool,
    /// Layer lists whose bottom part is drawn coarser (`detailplan`): the key is the group
    /// whose children they are (`None` = the top level), the value how that part is drawn.
    lists: HashMap<Option<LayerId>, crate::detailplan::Cut>,
}

struct DetailTarget {
    texture: wgpu::Texture,
    view: DetailView,
}

pub struct Compositor {
    blend: wgpu::RenderPipeline,
    blend_layout: wgpu::BindGroupLayout,
    mip: wgpu::RenderPipeline,
    /// The mip pass of an sRGB-blended document: averages encoded values (`mip.wgsl` `fs_srgb`).
    mip_srgb: wgpu::RenderPipeline,
    /// Encoded -> linear, for the composite of an sRGB-blended document (`mip.wgsl` `fs_decode`).
    decode: wgpu::RenderPipeline,
    mip_layout: wgpu::BindGroupLayout,
    adjust: wgpu::RenderPipeline,
    adjust_layout: wgpu::BindGroupLayout,
    /// The passes of each filter kind, specialised for that kind (see `FilterPipes`).
    filter_pipes: FilterPipes,
    filter_layout: wgpu::BindGroupLayout,
    /// A zero kernel for filters that read none (so a pass needs no buffer of its own for it).
    zero_kernel: wgpu::Buffer,
    /// The blend shader's `Space` uniform for ordinary layers (no samples).
    zero_space: wgpu::Buffer,
    /// Combines the children of live groups.
    stack: crate::stack::StackPipeline,
    /// Distance field of the sticker outline filter.
    sticker: crate::sticker::StickerPipeline,
    /// Instanced draw of the particle emitter.
    particles: crate::particles::ParticlePipeline,
    /// Draws the bent meshes of puppets (see `puppet.rs`).
    puppet: crate::puppet::PuppetPipeline,
    size: (u32, u32),
    layer_textures: HashMap<LayerId, SparseTex>,
    mask_textures: HashMap<LayerId, SparseTex>,
    texture_budget: u64,
    over_budget: bool,
    /// Longest side of a texture this GPU can make.
    max_side: u32,
    /// The canvas is longer than `max_side` on some side: nothing is composed.
    too_big: bool,
    /// Layers left out because their picture is longer than `max_side`.
    skipped_layers: usize,
    /// 1x1 stand-in bound when a layer has no mask texture.
    dummy_mask: wgpu::Texture,
    /// 1x1x1 stand-in bound when an adjustment has no 3D look-up table.
    dummy_cube: wgpu::Texture,
    /// The document being drawn is floating point (HDR).
    hdr: bool,
    /// The document being drawn blends on sRGB-encoded values (`Document::blend_space`): work
    /// textures hold encoded values, layer textures are used as stored, and the result is
    /// decoded to linear light once at the end (`decoded`).
    encoded: bool,
    pool: Vec<wgpu::Texture>,
    display: Option<wgpu::Texture>,
    composed: bool,
    /// Work textures of the detail view's size (kept apart from `pool`, which has the canvas size).
    detail_pool: Vec<wgpu::Texture>,
    /// The textures of the tiled pictures of the last detail render, with what they hold.
    piece_textures: HashMap<LayerId, (PiecesKey, wgpu::Texture)>,
    /// The last detail render, ready to be shown.
    detail: Option<DetailTarget>,
    /// Set only while a detail render is being made.
    detail_ctx: Option<DetailCtx>,
    /// Work textures of the coarse parts of a detail render, by size (kept between renders only
    /// for the sizes the last render used).
    coarse_pools: HashMap<Size, Vec<wgpu::Texture>>,
    coarse_used: HashSet<Size>,
    /// Reduced copies of layers longer than a texture (for a canvas shown as a reduced copy).
    reduced: HashMap<LayerId, Reduced>,
    /// Reduced copies of masks longer than a texture whose visible part does not fit one.
    reduced_masks: HashMap<LayerId, ReducedMask>,
    /// Reduced copies of huge layers for the detail render (their own factor).
    detail_reduced: HashMap<LayerId, Reduced>,
    /// For the detail render of such a canvas: the visible tiles of the huge layers at full
    /// size, and which layers are huge.
    detail_layer_textures: HashMap<LayerId, SparseTex>,
    detail_huge: HashSet<LayerId>,
    /// The document's canvas, and whether the picture shown is a reduced copy of it.
    canvas: Size,
    proxy: bool,
    /// Plain groups are drawn straight onto what is below them (always, except in tests that
    /// compare with the group drawn as a picture of its own).
    open_groups: bool,
    /// A gesture (drag, scale, Free Transform) in progress: what its frames keep between them
    /// (`interaction.rs`).
    interaction: Option<interaction::Interaction>,
    /// Work textures of a frame composed at a lower resolution during a gesture.
    small_pool: Vec<wgpu::Texture>,
    /// The displayed picture's size relative to `size` (below 1 only for a gesture frame made
    /// at a lower resolution; read-backs refuse such a picture).
    display_scale: f32,
    /// Drawing passes recorded since the last reset (for the cost of a gesture frame).
    passes: AtomicUsize,
    /// Tests: stands in for the GPU time of a gesture frame, from its passes and target size.
    cost_probe: Option<interaction::CostProbe>,
    /// When a pixel layer is drawn only over the part of the target it can reach
    /// (`BoundedPasses`).
    bounded_mode: BoundedPasses,
    /// Pixel layers drawn over a part of the target only, and layers left out because they
    /// cannot reach the target, since the last `take_bounded_stats`.
    bounded: AtomicUsize,
    culled: AtomicUsize,
}

/// When a pixel layer's blend pass is drawn only over the rectangle of the target its picture
/// can reach (see `layer_reach`): the part of the backdrop under it is copied aside, the pass
/// reads that copy and writes into the backdrop texture itself, everything outside stays as it
/// was. Outside the picture the blend shader returns the backdrop (a transparent source changes
/// nothing in any blend mode, with or without clipping, mask, blend ranges or edge rule), so
/// the result is the same as a pass over the whole target; a layer that cannot reach the target
/// at all is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundedPasses {
    /// Every pass covers the whole target, nothing is left out (the old way; for tests).
    Off,
    /// Bounded when the rectangle is at most half of the target (else a whole pass is cheaper
    /// than copy + pass), layers outside the target left out. The default.
    Auto,
    /// Every pixel layer bounded, however big its rectangle (for tests).
    Always,
}

impl BoundedPasses {
    /// The default, or what `NVP_BOUNDED_PASSES` (`off`, `auto`, `always`) asks for (a test and
    /// debugging switch).
    fn from_env() -> Self {
        match std::env::var("NVP_BOUNDED_PASSES").as_deref() {
            Ok("off") => Self::Off,
            Ok("always") => Self::Always,
            _ => Self::Auto,
        }
    }
}

/// What part of the target a layer's picture can change in a blend pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// None of it.
    Nothing,
    /// The rectangle (x, y, width, height) of target pixels, never empty and inside the target.
    Rect(u32, u32, u32, u32),
}

/// The target pixels a source picture placed at `placement` (texels; the texture is transparent
/// outside it) can change, in a target of `target` pixels. `inverse` maps target pixel centres
/// to layer points (pixel centres at half numbers) when the source is sampled through it
/// (`transformed`), `k` is texels per layer pixel; otherwise the picture lands texel for pixel at
/// `placement`. A bilinear lookup reads the texels next to a point, so the picture can reach up
/// to a texel beyond its edge; one more target pixel is added round a transformed picture for
/// rounding. A transform that cannot be followed gives the whole target.
pub(crate) fn layer_reach(
    placement: Placement,
    k: f32,
    inverse: Option<Transform>,
    transformed: bool,
    target: Size,
) -> Reach {
    let (tw, th) = (i64::from(target.0), i64::from(target.1));
    let whole = Reach::Rect(0, 0, target.0, target.1);
    if tw == 0 || th == 0 || placement.size.0 <= 0 || placement.size.1 <= 0 {
        return Reach::Nothing;
    }
    let (x0, y0, x1, y1) = match (transformed, inverse) {
        (false, _) => {
            let (ox, oy) = (i64::from(placement.origin.0), i64::from(placement.origin.1));
            (
                ox,
                oy,
                ox + i64::from(placement.size.0),
                oy + i64::from(placement.size.1),
            )
        }
        (true, None) => return whole,
        (true, Some(inv)) => {
            let Some(fwd) = inv.inverse() else {
                return whole;
            };
            let k = f64::from(k);
            if !(k.is_finite() && k > 0.0) {
                return whole;
            }
            // Layer points whose bilinear lookup touches a texel of the picture.
            let lx0 = (f64::from(placement.origin.0) - 0.5) / k;
            let ly0 = (f64::from(placement.origin.1) - 0.5) / k;
            let lx1 = (f64::from(placement.origin.0) + f64::from(placement.size.0) + 0.5) / k;
            let ly1 = (f64::from(placement.origin.1) + f64::from(placement.size.1) + 0.5) / k;
            let (a, b, c, d) = (
                f64::from(fwd.a),
                f64::from(fwd.b),
                f64::from(fwd.c),
                f64::from(fwd.d),
            );
            let (tx, ty) = (f64::from(fwd.tx), f64::from(fwd.ty));
            let (mut cx0, mut cy0, mut cx1, mut cy1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for (lx, ly) in [(lx0, ly0), (lx1, ly0), (lx0, ly1), (lx1, ly1)] {
                let (cx, cy) = (a * lx + c * ly + tx, b * lx + d * ly + ty);
                cx0 = cx0.min(cx);
                cy0 = cy0.min(cy);
                cx1 = cx1.max(cx);
                cy1 = cy1.max(cy);
            }
            if !(cx0.is_finite() && cy0.is_finite() && cx1.is_finite() && cy1.is_finite()) {
                return whole;
            }
            // Pixels whose centre (p + 0.5) lies in that box, and one more round it.
            let lim = 4.0e9;
            let px = |v: f64| v.clamp(-lim, lim) as i64;
            (
                px((cx0 - 0.5).floor()) - 1,
                px((cy0 - 0.5).floor()) - 1,
                px((cx1 - 0.5).ceil()) + 2,
                px((cy1 - 0.5).ceil()) + 2,
            )
        }
    };
    let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(tw), y1.min(th));
    if x1 <= x0 || y1 <= y0 {
        return Reach::Nothing;
    }
    Reach::Rect(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
}

/// How many idle work textures of `size` are kept between two composes (see `trim_pool`).
fn idle_textures_kept(size: Size) -> usize {
    let one = (u64::from(size.0) * u64::from(size.1) * 8).max(1);
    usize::try_from(IDLE_WORK_BYTES / one)
        .unwrap_or(usize::MAX)
        .max(KEEP_WORK_TEXTURES)
}

/// Puts a 3D look-up table into a half-float 3D texture (one buffer copy, rows padded to 256
/// bytes as the API wants).
fn upload_cube(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    lut: &nvp_core::Lut3d,
) -> wgpu::Texture {
    let n = lut.size as u32;
    let row = n as usize * 8;
    let padded = row.div_ceil(256) * 256;
    let mut data = vec![0u8; padded * lut.size * lut.size];
    for (i, t) in lut.texels().iter().enumerate() {
        let (r, rest) = (i % lut.size, i / lut.size);
        let at = rest * padded + r * 8;
        for (k, v) in t.iter().enumerate() {
            data[at + k * 2..at + k * 2 + 2].copy_from_slice(&f16_bits(*v).to_le_bytes());
        }
    }
    let buffer = device.buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("look-up table upload"),
        contents: &data,
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    let extent = wgpu::Extent3d {
        width: n,
        height: n,
        depth_or_array_layers: n,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("look-up table"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded as u32),
                rows_per_image: Some(n),
            },
        },
        texture.as_image_copy(),
        extent,
    );
    texture
}

pub(crate) fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(crate) fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    fullscreen_pipeline_at(device, label, shader, layout, "fs")
}

fn fullscreen_pipeline_at(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    fragment_entry: &str,
) -> wgpu::RenderPipeline {
    fullscreen_pipeline_with(device, label, shader, layout, fragment_entry, &[])
}

/// The passes of the live filter shader (`filter.wgsl`), one set per filter kind: the shader's
/// `KIND` is a pipeline-overridable constant, so each kind's pipelines hold only that kind's code.
/// Made the first time a kind is drawn and kept for the life of the compositor (a few dozen kinds
/// at most); nothing is made per frame.
pub(crate) struct FilterPipes {
    shader: wgpu::ShaderModule,
    /// kind -> (fs_h, fs_mid, fs_final); the first two only for kinds that use them.
    made: HashMap<u32, KindPipes>,
}

#[derive(Clone)]
struct KindPipes {
    h: Option<wgpu::RenderPipeline>,
    mid: Option<wgpu::RenderPipeline>,
    last: wgpu::RenderPipeline,
}

impl FilterPipes {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            shader: device.create_shader_module(wgpu::include_wgsl!("shaders/filter.wgsl")),
            made: HashMap::new(),
        }
    }

    /// The pipelines of `kind`, with the first passes when `passes` asks for them (made now when
    /// they do not exist yet).
    fn get(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        kind: u32,
        passes: u32,
    ) -> &KindPipes {
        let shader = &self.shader;
        let make = |entry: &str| {
            fullscreen_pipeline_with(
                device,
                &format!("filter {entry} {kind}"),
                shader,
                layout,
                entry,
                &[("KIND", f64::from(kind))],
            )
        };
        let pipes = self.made.entry(kind).or_insert_with(|| KindPipes {
            h: None,
            mid: None,
            last: make("fs_final"),
        });
        if passes >= 2 && pipes.h.is_none() {
            pipes.h = Some(make("fs_h"));
        }
        if passes >= 3 && pipes.mid.is_none() {
            pipes.mid = Some(make("fs_mid"));
        }
        pipes
    }
}

fn fullscreen_pipeline_with(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    fragment_entry: &str,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format: WORK_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl Compositor {
    pub fn new(device: &wgpu::Device) -> Self {
        let blend_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/blend.wgsl"));
        let blend_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blend"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                texture_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let blend = fullscreen_pipeline(device, "blend", &blend_shader, &blend_layout);
        let zero_space = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("no blend space"),
            contents: bytemuck::cast_slice(&[[0.0f32; 4]; SPACE_VEC4S]),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let mip_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/mip.wgsl"));
        let mip_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mip"),
            entries: &[texture_entry(0)],
        });
        let mip = fullscreen_pipeline(device, "mip", &mip_shader, &mip_layout);
        let mip_srgb =
            fullscreen_pipeline_at(device, "mip srgb", &mip_shader, &mip_layout, "fs_srgb");
        let decode =
            fullscreen_pipeline_at(device, "decode", &mip_shader, &mip_layout, "fs_decode");

        let adjust_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/adjust.wgsl"));
        let adjust_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("adjust"),
            entries: &[
                texture_entry(0),
                texture_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // The cube of a 3D look-up table (a 1 x 1 x 1 stand-in for other kinds).
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let adjust = fullscreen_pipeline(device, "adjust", &adjust_shader, &adjust_layout);

        let uniform_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let filter_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("filter"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                uniform_entry(2),
                texture_entry(3),
                uniform_entry(4),
                texture_entry(5),
            ],
        });
        let zero_kernel = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("zero filter kernel"),
            contents: bytemuck::cast_slice(&[0.0f32; KERNEL_FLOATS]),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        Self {
            blend,
            blend_layout,
            mip,
            mip_srgb,
            decode,
            mip_layout,
            adjust,
            adjust_layout,
            filter_pipes: FilterPipes::new(device),
            filter_layout,
            zero_kernel,
            zero_space,
            stack: crate::stack::StackPipeline::new(device),
            sticker: crate::sticker::StickerPipeline::new(device),
            particles: crate::particles::ParticlePipeline::new(device),
            puppet: crate::puppet::PuppetPipeline::new(device),
            size: (0, 0),
            layer_textures: HashMap::new(),
            mask_textures: HashMap::new(),
            texture_budget: 0,
            over_budget: false,
            max_side: device.limits().max_texture_dimension_2d,
            too_big: false,
            skipped_layers: 0,
            dummy_mask: device.create_texture(&wgpu::TextureDescriptor {
                label: Some("dummy mask"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: MASK_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }),
            dummy_cube: device.create_texture(&wgpu::TextureDescriptor {
                label: Some("dummy cube"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }),
            hdr: false,
            encoded: false,
            pool: Vec::new(),
            display: None,
            composed: false,
            detail_pool: Vec::new(),
            piece_textures: HashMap::new(),
            detail: None,
            detail_ctx: None,
            coarse_pools: HashMap::new(),
            coarse_used: HashSet::new(),
            reduced: HashMap::new(),
            reduced_masks: HashMap::new(),
            detail_reduced: HashMap::new(),
            detail_layer_textures: HashMap::new(),
            detail_huge: HashSet::new(),
            canvas: (0, 0),
            proxy: false,
            open_groups: true,
            interaction: None,
            small_pool: Vec::new(),
            display_scale: 1.0,
            passes: AtomicUsize::new(0),
            cost_probe: None,
            bounded_mode: BoundedPasses::from_env(),
            bounded: AtomicUsize::new(0),
            culled: AtomicUsize::new(0),
        }
    }

    /// When pixel layers are drawn only over the part of the target they can reach (see
    /// `BoundedPasses`; `Auto` by default).
    pub fn set_bounded_passes(&mut self, mode: BoundedPasses) {
        self.bounded_mode = mode;
    }

    /// Bytes of the sticker outline's distance-field textures (two 16-bit integer pairs; kept
    /// between uses unless the target is bigger than 16 megapixels).
    pub fn sticker_texture_bytes(&self) -> u64 {
        self.sticker.bytes()
    }

    /// Pixel layers drawn over a part of the target only, and layers left out because they
    /// could not reach it, since the last call (for tests and measurements).
    pub fn take_bounded_stats(&self) -> (usize, usize) {
        (
            self.bounded.swap(0, Ordering::Relaxed),
            self.culled.swap(0, Ordering::Relaxed),
        )
    }

    /// Whether plain groups are drawn straight onto what is below them (`nvp_core::passthrough`;
    /// on by default). Off draws every group as a picture of its own: for tests.
    pub fn set_open_groups(&mut self, open: bool) {
        self.open_groups = open;
    }

    /// True when the last composite was of an sRGB-blended document: its mip levels average
    /// encoded values, and the presenter should filter on encoded values too
    /// (`Presenter::set_encoded_filtering`).
    pub fn blends_encoded(&self) -> bool {
        self.encoded
    }

    /// The composited canvas: linear RGBA16F, straight alpha, with a full mip chain.
    /// `None` before the first `compose`.
    pub fn result(&self) -> Option<&wgpu::Texture> {
        self.display.as_ref().filter(|_| self.composed)
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Bytes of GPU memory held by layer textures (for diagnostics and tests).
    pub fn layer_texture_bytes(&self) -> u64 {
        let bytes = |m: &HashMap<LayerId, SparseTex>| -> u64 {
            m.values()
                .map(|t| u64::from(t.size.0) * u64::from(t.size.1) * u64::from(t.bytes_per_pixel))
                .sum()
        };
        bytes(&self.layer_textures)
            + bytes(&self.mask_textures)
            + bytes(&self.detail_layer_textures)
    }

    /// Bytes of GPU memory held by the work textures, the displayed picture (with its mip
    /// levels) and the detail view's textures (for diagnostics and tests).
    pub fn work_texture_bytes(&self) -> u64 {
        let one = |t: &wgpu::Texture| -> u64 {
            let (w, h) = (u64::from(t.width()), u64::from(t.height()));
            let mut total = 0;
            for level in 0..t.mip_level_count() {
                total += (w >> level).max(1) * (h >> level).max(1) * 8;
            }
            total
        };
        self.pool.iter().map(one).sum::<u64>()
            + self.detail_pool.iter().map(one).sum::<u64>()
            + self.small_pool.iter().map(one).sum::<u64>()
            + self.display.as_ref().map_or(0, one)
            + self.interaction_cache_bytes()
    }

    /// Brings GPU state in line with the document and re-renders the canvas.
    pub fn compose(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, doc: &Document) {
        // Layers with effects are drawn as groups with a filter (see `Document::for_render`).
        let shown = doc.for_render();
        let doc = &*shown;
        let canvas = doc.canvas_size();
        self.canvas = canvas;
        if canvas.0 == 0 || canvas.1 == 0 {
            return;
        }
        // A canvas longer than a texture may be is shown as a reduced "proxy" picture, made
        // through a camera like the detail render; zoomed in, the detail render (made at the
        // view's own scale) shows the real pixels.
        let longest = canvas.0.max(canvas.1);
        let proxy = longest > self.max_side;
        let size = if proxy {
            let k = self.max_side as f32 / longest as f32;
            (
                ((canvas.0 as f32 * k).floor() as u32).clamp(1, self.max_side),
                ((canvas.1 as f32 * k).floor() as u32).clamp(1, self.max_side),
            )
        } else {
            canvas
        };
        self.proxy = proxy;
        if size != self.size {
            self.layer_textures.clear();
            self.mask_textures.clear();
            self.pool.clear();
            self.display = None;
            self.size = size;
        }
        // Beyond this the picture is refused whatever the card (sums in 32 bits, tile counts).
        self.too_big = longest > MAX_CANVAS_SIDE;
        if self.too_big {
            self.composed = false;
            self.display = None;
            return;
        }
        self.sync_layer_textures(device, queue, doc);
        if proxy {
            let camera = Transform::scale_about(
                size.0 as f32 / canvas.0 as f32,
                size.1 as f32 / canvas.1 as f32,
                (0.0, 0.0),
            );
            self.detail_ctx = Some(DetailCtx {
                canvas,
                camera,
                nearest: false,
                pictures: HashMap::new(),
                view: false,
                lists: HashMap::new(),
            });
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("compose"),
        });

        let work = self.render_list(device, &mut encoder, doc, doc.roots());
        self.detail_ctx = None;
        let work = self.decoded(device, &mut encoder, work);
        self.update_display(device, &mut encoder, &work);
        self.display_scale = 1.0;
        self.pool.push(work);
        queue.submit([encoder.finish()]);
        self.trim_pool();
        self.composed = true;
    }

    /// Whether the picture shown is a reduced copy of a canvas longer than the card's texture
    /// limit (see `compose`); `size()` is then the copy's size, `canvas_size()` the real one.
    pub fn is_proxy(&self) -> bool {
        self.proxy
    }

    /// The canvas of the document composed last (the picture's own size; `size()` is smaller
    /// when the canvas is too long for a texture).
    pub fn canvas_size(&self) -> (u32, u32) {
        self.canvas
    }

    /// How much smaller the displayed picture is than the canvas (1 = the same size).
    pub fn proxy_scale(&self) -> f32 {
        if self.canvas.0 == 0 {
            1.0
        } else {
            self.size.0 as f32 / self.canvas.0 as f32
        }
    }

    /// Idle work textures are kept between two composes only up to `IDLE_WORK_BYTES` (at least
    /// `KEEP_WORK_TEXTURES`): nested groups need more while they are drawn, and a document with
    /// many of them must not keep a gigabyte of idle memory. (A 3840 x 2160 work texture is
    /// 66.4 MB; a fixed cut-off at 64 MiB used to keep every one at exactly 4K.)
    fn trim_pool(&mut self) {
        let keep = idle_textures_kept(self.size);
        self.pool.truncate(keep);
        let keep = idle_textures_kept(
            self.detail_pool
                .first()
                .map_or((0, 0), |t| (t.width(), t.height())),
        );
        self.detail_pool.truncate(keep);
    }

    /// Like `compose`, but shows the mask of layer `id` as a grey picture (white = shown,
    /// black = hidden) instead of the document. Used to inspect and touch up a mask.
    pub fn compose_mask_view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        id: LayerId,
    ) {
        let shown = doc.for_render();
        let doc = &*shown;
        let size = doc.canvas_size();
        self.canvas = size;
        self.proxy = false;
        if size != self.size {
            self.layer_textures.clear();
            self.mask_textures.clear();
            self.pool.clear();
            self.display = None;
            self.size = size;
        }
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        self.too_big = size.0 > self.max_side || size.1 > self.max_side;
        if self.too_big {
            self.composed = false;
            self.display = None;
            return;
        }
        self.sync_layer_textures(device, queue, doc);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("compose mask view"),
        });
        let (a, b) = (self.acquire(device), self.acquire(device));
        clear(&mut encoder, &a);
        let place = self.place_of(doc, id);
        let mut mask = self.mask_for(doc, id, place);
        mask.enabled = true;
        // The blend pass needs some source texture; the mask-view mode never reads it.
        let view = a.create_view(&Default::default());
        let src = Source {
            view: &view,
            placement: Placement {
                origin: (0, 0),
                size: (0, 0),
            },
            srgb: false,
            layer: false,
            k: 1.0,
            direct: false,
        };
        self.blend_pass(
            device,
            &mut encoder,
            &a,
            &src,
            &b,
            255,
            1.0,
            &mask,
            place,
            &OPEN_BLEND_IF,
        );
        self.update_display(device, &mut encoder, &b);
        self.pool.push(a);
        self.pool.push(b);
        queue.submit([encoder.finish()]);
        self.composed = true;
    }

    fn sync_layer_textures(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, doc: &Document) {
        // A floating-point document: an exposure adjustment may take values above white.
        self.hdr = doc.is_float();
        self.encoded = doc.blend_space().is_encoded();
        // A compose begins: the particle buffer's ranges are free again.
        self.particles.begin(queue);
        self.puppet.begin(queue);
        // Layers that are shown come first: they must have their textures. Hidden ones are kept
        // (so showing them again is instant) only while the texture budget allows.
        let hidden = |id: LayerId| -> bool {
            let mut at = Some(id);
            while let Some(l) = at.and_then(|i| doc.layer(i)) {
                if !l.visible {
                    return true;
                }
                at = l.parent;
            }
            false
        };
        let mut ids = doc.walk();
        ids.sort_by_key(|&id| hidden(id));
        // Where a layer's pixels land in the picture composed: the canvas, or the reduced copy
        // of a canvas longer than a texture.
        let to_proxy = Transform::scale_about(
            self.size.0 as f32 / self.canvas.0.max(1) as f32,
            self.size.1 as f32 / self.canvas.1.max(1) as f32,
            (0.0, 0.0),
        );
        let proxy = self.proxy;
        let to_target = |id: LayerId| {
            let t = doc.display_transform(id);
            if proxy { t.then(to_proxy) } else { t }
        };
        let mut reduced_now: HashSet<LayerId> = HashSet::new();
        let mut reduced_masks_now: HashSet<LayerId> = HashSet::new();
        let mut old_layers = std::mem::take(&mut self.layer_textures);
        let mut old_masks = std::mem::take(&mut self.mask_textures);
        for id in ids {
            let Some(layer) = doc.layer(id) else { continue };
            if self.texture_budget > 0
                && hidden(id)
                && self.layer_texture_bytes() >= self.texture_budget
            {
                continue;
            }

            // A puppet's bent mesh is drawn on the GPU from the layer's own pixels.
            let shown = (layer.kind == LayerKind::Pixel)
                .then(|| {
                    if is_puppet(doc, id) {
                        doc.picture(id).map(nvp_raster::warp::Display::Own)
                    } else {
                        nvp_raster::display_image(doc, id)
                    }
                })
                .flatten();
            if let Some(img) = shown.as_ref().map(|d| d.image()) {
                let huge = img.width() > self.max_side || img.height() > self.max_side;
                // A picture longer than the GPU's texture limit shows only the tiles that can
                // reach the canvas; when those do not fit one texture (the picture is shown
                // whole and smaller than its pixels), a reduced copy is shown instead.
                let plan = if huge {
                    plan_window(
                        to_target(id),
                        self.size,
                        (img.width(), img.height()),
                        self.max_side,
                        TILE_SIZE,
                    )
                } else {
                    Some((1, (0, 0, u32::MAX, u32::MAX)))
                };
                let in_window = |(tx, ty): (u32, u32)| {
                    plan.is_some_and(|(_, (a, b, c, d))| {
                        (a..=c).contains(&tx) && (b..=d).contains(&ty)
                    })
                };
                if let Some((f, _)) = plan.filter(|(f, _)| *f > 1) {
                    let reduced = self
                        .reduced
                        .entry(id)
                        .or_insert_with(|| Reduced::new(f, (img.width(), img.height())));
                    reduced.update(img, f);
                    reduced_now.insert(id);
                    let tiles: Vec<TileRef<'_>> = reduced
                        .image
                        .tiles()
                        .filter(|(key, _)| in_window(*key))
                        .map(|(key, t)| (key, t.version(), t.data(), Extra::None))
                        .collect();
                    let extent = (reduced.image.width(), reduced.image.height());
                    let mut slot = old_layers.remove(&id);
                    sync_sparse(
                        device,
                        queue,
                        extent,
                        &mut slot,
                        &tiles,
                        LAYER_FORMAT,
                        4,
                        false,
                        0,
                        Some(self.max_side),
                    );
                    if let Some(mut t) = slot {
                        t.k = 1.0 / f as f32;
                        self.layer_textures.insert(id, t);
                    }
                } else {
                    let tiles: Vec<TileRef<'_>> = img
                        .tiles()
                        .filter(|(key, _)| in_window(*key))
                        .map(|(key, t)| {
                            let extra = match (t.float(), t.lo()) {
                                (Some(fl), _) => Extra::Float(fl),
                                (None, Some(lo)) => Extra::Lo(lo),
                                (None, None) => Extra::None,
                            };
                            (key, t.version(), t.data(), extra)
                        })
                        .collect();
                    let (format, bpp) = if img.is_deep() || img.is_float() {
                        (DEEP_FORMAT, 8)
                    } else {
                        (LAYER_FORMAT, 4)
                    };
                    let linear = img.is_float();
                    let mut slot = old_layers.remove(&id);
                    // Sized by the layer's own storage, which can differ from the canvas after a
                    // crop.
                    let extent = (img.width(), img.height());
                    let limit = huge.then_some(self.max_side);
                    sync_sparse(
                        device, queue, extent, &mut slot, &tiles, format, bpp, linear, 0, limit,
                    );
                    if let Some(mut t) = slot {
                        t.k = 1.0;
                        self.layer_textures.insert(id, t);
                    }
                }
            }

            if let Some(mask) = doc.mask(id) {
                // A mask longer than the texture limit is cut to the tiles that can show. Masks
                // of pixel layers and groups (drawn by the blend pass, which knows reduced
                // masks) are reduced when those tiles do not fit one texture; the masks of
                // adjustment and filter layers are not (their passes read masks on the canvas
                // grid), so those keep the tiles that fit and are cut at the far edge.
                let mask_huge = mask.width() > self.max_side || mask.height() > self.max_side;
                let can_reduce = matches!(layer.kind, LayerKind::Pixel | LayerKind::Group);
                let plan = if mask_huge {
                    plan_window(
                        to_target(id),
                        self.size,
                        (mask.width(), mask.height()),
                        self.max_side,
                        if can_reduce { TILE_SIZE } else { 1 },
                    )
                } else {
                    Some((1, (0, 0, u32::MAX, u32::MAX)))
                };
                let in_window = |(tx, ty): (u32, u32)| {
                    plan.is_some_and(|(_, (a, b, c, d))| {
                        (a..=c).contains(&tx) && (b..=d).contains(&ty)
                    })
                };
                let mut slot = old_masks.remove(&id);
                let f = plan.map_or(1, |(f, _)| f);
                if f > 1 {
                    let reduced = self
                        .reduced_masks
                        .entry(id)
                        .or_insert_with(|| ReducedMask::new(f, (0, 0), mask.default_value()));
                    reduced.update(mask, f);
                    reduced_masks_now.insert(id);
                    let tiles: Vec<TileRef<'_>> = reduced
                        .tiles
                        .iter()
                        .filter(|(key, _)| in_window(**key))
                        .map(|(key, (v, data))| (*key, *v, data.as_slice(), Extra::None))
                        .collect();
                    sync_sparse(
                        device,
                        queue,
                        reduced.size,
                        &mut slot,
                        &tiles,
                        MASK_FORMAT,
                        1,
                        false,
                        mask.default_value(),
                        Some(self.max_side),
                    );
                } else {
                    let tiles: Vec<TileRef<'_>> = mask
                        .tiles()
                        .filter(|(key, _)| in_window(*key))
                        .map(|(key, data)| {
                            (key, mask.tile_version(key).unwrap_or(0), data, Extra::None)
                        })
                        .collect();
                    sync_sparse(
                        device,
                        queue,
                        (mask.width(), mask.height()),
                        &mut slot,
                        &tiles,
                        MASK_FORMAT,
                        1,
                        false,
                        mask.default_value(),
                        mask_huge.then_some(self.max_side),
                    );
                }
                if let Some(mut t) = slot {
                    t.k = 1.0 / f as f32;
                    self.mask_textures.insert(id, t);
                }
            }
        }
        // Reduced copies of layers that are gone or no longer reduced are let go.
        self.reduced.retain(|id, _| reduced_now.contains(id));
        self.reduced_masks
            .retain(|id, _| reduced_masks_now.contains(id));
        self.skipped_layers = 0;
        self.over_budget =
            self.texture_budget > 0 && self.layer_texture_bytes() > self.texture_budget;
    }

    /// For a detail render: the tiles of the layers longer than a texture that the view can
    /// reach, at full size, or from a reduced copy when the view shows more of such a layer
    /// than one texture holds.
    fn sync_detail_windows(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        view: DetailView,
    ) {
        self.detail_huge.clear();
        let mut old = std::mem::take(&mut self.detail_layer_textures);
        let mut reduced_now: HashSet<LayerId> = HashSet::new();
        for id in doc.walk() {
            let Some(layer) = doc.layer(id) else { continue };
            if layer.kind != LayerKind::Pixel || !layer.visible || is_puppet(doc, id) {
                continue;
            }
            let Some(shown) = nvp_raster::display_image(doc, id) else {
                continue;
            };
            let img = shown.image();
            if img.width() <= self.max_side && img.height() <= self.max_side {
                continue;
            }
            self.detail_huge.insert(id);
            let plan = plan_window(
                doc.display_transform(id).then(view.camera),
                view.size,
                (img.width(), img.height()),
                self.max_side,
                TILE_SIZE,
            );
            let in_window = |(tx, ty): (u32, u32)| {
                plan.is_some_and(|(_, (a, b, c, d))| (a..=c).contains(&tx) && (b..=d).contains(&ty))
            };
            let mut slot = old.remove(&id);
            let f = plan.map_or(1, |(f, _)| f);
            if f > 1 {
                let reduced = self
                    .detail_reduced
                    .entry(id)
                    .or_insert_with(|| Reduced::new(f, (img.width(), img.height())));
                reduced.update(img, f);
                reduced_now.insert(id);
                let tiles: Vec<TileRef<'_>> = reduced
                    .image
                    .tiles()
                    .filter(|(key, _)| in_window(*key))
                    .map(|(key, t)| (key, t.version(), t.data(), Extra::None))
                    .collect();
                sync_sparse(
                    device,
                    queue,
                    (reduced.image.width(), reduced.image.height()),
                    &mut slot,
                    &tiles,
                    LAYER_FORMAT,
                    4,
                    false,
                    0,
                    Some(self.max_side),
                );
            } else {
                let tiles: Vec<TileRef<'_>> = img
                    .tiles()
                    .filter(|(key, _)| in_window(*key))
                    .map(|(key, t)| {
                        let extra = match (t.float(), t.lo()) {
                            (Some(fl), _) => Extra::Float(fl),
                            (None, Some(lo)) => Extra::Lo(lo),
                            (None, None) => Extra::None,
                        };
                        (key, t.version(), t.data(), extra)
                    })
                    .collect();
                let (format, bpp) = if img.is_deep() || img.is_float() {
                    (DEEP_FORMAT, 8)
                } else {
                    (LAYER_FORMAT, 4)
                };
                sync_sparse(
                    device,
                    queue,
                    (img.width(), img.height()),
                    &mut slot,
                    &tiles,
                    format,
                    bpp,
                    img.is_float(),
                    0,
                    Some(self.max_side),
                );
            }
            if let Some(mut t) = slot {
                t.k = 1.0 / f as f32;
                self.detail_layer_textures.insert(id, t);
            }
        }
        self.detail_reduced.retain(|id, _| reduced_now.contains(id));
    }

    /// Limits the GPU memory the layer textures may hold, in bytes (0 = no limit). Over the limit
    /// the textures of hidden layers are let go (and made again when they are shown); textures
    /// of shown layers are always kept.
    pub fn set_texture_budget(&mut self, bytes: u64) {
        self.texture_budget = bytes;
    }

    /// The longest side of a texture this GPU can make (pictures and canvases longer than this
    /// cannot be shown).
    pub fn max_side(&self) -> u32 {
        self.max_side
    }

    /// Pretends the graphics card's texture limit is `side` (for tests of pictures longer than it).
    pub fn set_max_side(&mut self, side: u32) {
        self.max_side = side.max(TILE_SIZE);
    }

    /// The canvas is longer than the GPU allows: nothing was composed.
    pub fn too_big(&self) -> bool {
        self.too_big
    }

    /// How many layers were left out because their picture is longer than the GPU allows.
    pub fn skipped_layers(&self) -> usize {
        self.skipped_layers
    }

    /// Whether the shown layers alone need more texture memory than the limit allows.
    pub fn over_budget(&self) -> bool {
        self.over_budget
    }

    /// Where layer `id` lands in the texture being drawn: the canvas for a normal render, the
    /// camera's target for a detail render (then always through the general transform).
    fn place_of(&self, doc: &Document, id: LayerId) -> Place {
        let camera = self.detail_ctx.as_ref().map(|d| d.camera);
        // A 3D or motion-blurred layer: its samples (always the general path).
        if let Some(shown) = doc.shown_space(id)
            && let Some(space) = SpaceUse::of(shown, camera)
        {
            return Place {
                shift: (0, 0),
                inverse: Some(Transform::IDENTITY),
                space: Some(space),
            };
        }
        match camera {
            None => {
                let place = Place::of(doc, id);
                // A reduced copy (of the picture or of its mask) is only sampled through the
                // general path, which knows texels per layer pixel.
                let reduced = |t: Option<&SparseTex>| t.is_some_and(|t| t.k != 1.0);
                if place.inverse.is_none()
                    && place.shift.0 != i32::MAX / 2
                    && (reduced(self.layer_textures.get(&id))
                        || reduced(self.mask_textures.get(&id)))
                    && let Some(inverse) = doc.display_transform(id).inverse()
                {
                    return Place {
                        shift: (0, 0),
                        inverse: Some(inverse),
                        space: None,
                    };
                }
                place
            }
            Some(camera) => match doc.display_transform(id).then(camera).inverse() {
                Some(inverse) => Place {
                    shift: (0, 0),
                    inverse: Some(inverse),
                    space: None,
                },
                None => Place {
                    shift: (i32::MAX / 2, 0),
                    inverse: None,
                    space: None,
                },
            },
        }
    }

    /// Renders the document as seen through `view` into a texture of its own, for the presenter
    /// to show instead of the magnified canvas. `pictures` replace the pixels of the layers they
    /// name (shapes and text drawn at the view's scale; a layer under a filter that passes its
    /// GPU limit at this scale is drawn for the coarser view `detail_plan` gives it). The caller
    /// must not ask for a detail render of a document `detail_plan` refuses (filters that work
    /// on single canvas pixels). Needs `compose` to have run for this document.
    pub fn compose_detail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        view: DetailView,
        pictures: Vec<DetailPicture>,
    ) -> bool {
        if !self.composed || view.size.0 == 0 || view.size.1 == 0 {
            return false;
        }
        let shown = doc.for_render();
        let doc = &*shown;
        self.sync_layer_textures(device, queue, doc);
        self.sync_detail_windows(device, queue, doc, view);
        let mut uploaded = HashMap::new();
        let mut kept = std::mem::take(&mut self.piece_textures);
        for p in pictures {
            let whole = p.pieces.is_empty();
            if p.size.0 == 0
                || p.size.1 == 0
                || (whole && p.rgba.len() != (p.size.0 * p.size.1 * 4) as usize)
            {
                continue;
            }
            // A tiled picture made of the same tiles in the same places as last time (a pan, an
            // edit of another layer) keeps its texture.
            let key = (!whole).then(|| PiecesKey::of(&p));
            if let Some(k) = &key
                && let Some((old, texture)) = kept.remove(&p.id)
                && old.same(k)
            {
                self.piece_textures.insert(p.id, (old, texture.clone()));
                uploaded.insert(
                    p.id,
                    UploadedPicture {
                        texture,
                        origin: p.origin,
                        size: p.size,
                    },
                );
                continue;
            }
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("detail picture"),
                size: wgpu::Extent3d {
                    width: p.size.0,
                    height: p.size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LAYER_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            if whole {
                queue.write_texture(
                    texture.as_image_copy(),
                    &p.rgba,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(p.size.0 * 4),
                        rows_per_image: Some(p.size.1),
                    },
                    wgpu::Extent3d {
                        width: p.size.0,
                        height: p.size.1,
                        depth_or_array_layers: 1,
                    },
                );
            } else {
                // A new texture reads as transparent where nothing is written (wgpu clears
                // what was never initialised).
                write_pieces(queue, &texture, p.origin, p.size, &p.pieces);
            }
            if let Some(k) = key {
                self.piece_textures.insert(p.id, (k, texture.clone()));
            }
            uploaded.insert(
                p.id,
                UploadedPicture {
                    texture,
                    origin: p.origin,
                    size: p.size,
                },
            );
        }
        if let Some(old) = self.detail.take() {
            self.detail_pool.push(old.texture);
        }
        // Work textures of another target size (also ones a `clear_detail` put back after the
        // canvas widget was resized) would be drawn into at the wrong size.
        self.detail_pool
            .retain(|t| (t.width(), t.height()) == view.size);
        // Parts under a filter that passes its GPU limit at this scale are drawn coarser; the
        // caller made the shapes' pictures for the same plan (`detail_plan`).
        let lists = crate::detailplan::plan_of_render(doc, view)
            .map(|p| p.lists)
            .unwrap_or_default();
        // A part drawn on the canvas pixel grid needs a texture as big as the canvas.
        if lists
            .values()
            .any(|c| c.small.size.0.max(c.small.size.1) > self.max_side)
        {
            return false;
        }
        let canvas_pool = std::mem::replace(&mut self.pool, std::mem::take(&mut self.detail_pool));
        let display_size = std::mem::replace(&mut self.size, view.size);
        self.detail_ctx = Some(DetailCtx {
            canvas: self.canvas,
            camera: view.camera,
            nearest: view.nearest,
            pictures: uploaded,
            view: true,
            lists,
        });
        self.coarse_used.clear();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("compose detail"),
        });
        let work = self.render_children(device, &mut encoder, doc, None, doc.roots());
        let work = self.decoded(device, &mut encoder, work);
        queue.submit([encoder.finish()]);

        let used = std::mem::take(&mut self.coarse_used);
        self.coarse_pools.retain(|size, _| used.contains(size));
        self.detail_ctx = None;
        self.size = display_size;
        self.detail_pool = std::mem::replace(&mut self.pool, canvas_pool);
        self.detail = Some(DetailTarget {
            texture: work,
            view,
        });
        self.trim_pool();
        true
    }

    /// The last detail render and the camera it was made with, if any.
    pub fn detail(&self) -> Option<(&wgpu::Texture, DetailView)> {
        self.detail.as_ref().map(|d| (&d.texture, d.view))
    }

    /// Forgets the detail render (the document changed, or the view no longer needs one).
    pub fn clear_detail(&mut self) {
        if let Some(d) = self.detail.take() {
            self.detail_pool.push(d.texture);
        }
    }

    fn acquire(&mut self, device: &wgpu::Device) -> wgpu::Texture {
        self.pool.pop().unwrap_or_else(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("work"),
                size: wgpu::Extent3d {
                    width: self.size.0,
                    height: self.size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: WORK_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        })
    }

    /// Composites `ids` (bottom first) onto a transparent backdrop and returns the result.
    fn render_list(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        ids: &[LayerId],
    ) -> wgpu::Texture {
        let a = self.acquire(device);
        clear(encoder, &a);
        self.render_onto(device, encoder, doc, ids, a)
    }

    /// The children `ids` of group `parent` (`None`: the top level) composited onto a transparent
    /// backdrop. In a detail render, when the plan says so, the bottom part of the list up to a
    /// filter that passes its GPU limit at this scale is drawn coarser and enlarged.
    fn render_children(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        parent: Option<LayerId>,
        ids: &[LayerId],
    ) -> wgpu::Texture {
        let cut = self
            .detail_ctx
            .as_ref()
            .and_then(|d| d.lists.get(&parent).copied())
            .filter(|c| c.last < ids.len());
        let Some(cut) = cut else {
            return self.render_list(device, encoder, doc, ids);
        };
        let k = cut.last;
        let out = match cut.split {
            None => {
                let (small, small_size) = self.coarse(device, encoder, cut.small, |c, d, e| {
                    c.render_list(d, e, doc, &ids[..=k])
                });
                let backdrop = self.acquire(device);
                clear(encoder, &backdrop);
                let out = self.acquire(device);
                self.enlarge(
                    device,
                    encoder,
                    &small,
                    small_size,
                    cut.to_small,
                    &backdrop,
                    &out,
                );
                self.pool.push(backdrop);
                self.coarse_pools.entry(small_size).or_default().push(small);
                out
            }
            Some(s) => {
                // The layers the behind effects act on, at full scale (sharp) ...
                let layers = self.render_list(device, encoder, doc, &ids[..s]);
                // ... the effects alone, coarse ...
                let (effects, small_size) = self.coarse(device, encoder, cut.small, |c, d, e| {
                    c.effects_only(d, e, doc, &ids[s..=k], &layers, cut.to_small)
                });
                let clear_t = self.acquire(device);
                clear(encoder, &clear_t);
                let behind = self.acquire(device);
                self.enlarge(
                    device,
                    encoder,
                    &effects,
                    small_size,
                    cut.to_small,
                    &clear_t,
                    &behind,
                );
                self.coarse_pools
                    .entry(small_size)
                    .or_default()
                    .push(effects);
                // ... enlarged and laid behind the layers (the filters' own "over").
                let view = layers.create_view(&Default::default());
                let src = Source {
                    view: &view,
                    placement: Placement {
                        origin: (0, 0),
                        size: (self.size.0 as i32, self.size.1 as i32),
                    },
                    srgb: false,
                    layer: false,
                    k: 1.0,
                    direct: false,
                };
                self.blend_pass(
                    device,
                    encoder,
                    &behind,
                    &src,
                    &clear_t,
                    nvp_core::BlendMode::Normal.index(),
                    1.0,
                    &MaskUse::off(),
                    Place::NONE,
                    &OPEN_BLEND_IF,
                );
                self.pool.push(layers);
                self.pool.push(behind);
                clear_t
            }
        };
        self.render_onto(device, encoder, doc, &ids[k + 1..], out)
    }

    /// The behind effects `ids` (visible live filters, `detailplan::is_behind_effect`) drawn
    /// alone in the current (coarse) target: `layers` (a full-size render of what they act on;
    /// `to_small` maps its pixels to this target) is reduced to this target first and is the
    /// auxiliary texture of the "effect only" passes.
    fn effects_only(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        ids: &[LayerId],
        layers: &wgpu::Texture,
        to_small: Transform,
    ) -> wgpu::Texture {
        let start = self.acquire(device);
        clear(encoder, &start);
        let aux = self.acquire(device);
        let view = layers.create_view(&Default::default());
        let src = Source {
            view: &view,
            placement: Placement {
                origin: (0, 0),
                size: (layers.width() as i32, layers.height() as i32),
            },
            srgb: false,
            layer: true,
            k: 1.0,
            direct: false,
        };
        // A reduction of a composite, not a layer's pixels: always the smooth filter.
        let nearest = self
            .detail_ctx
            .as_mut()
            .map(|d| std::mem::replace(&mut d.nearest, false));
        self.blend_pass(
            device,
            encoder,
            &start,
            &src,
            &aux,
            nvp_core::BlendMode::Normal.index(),
            1.0,
            &MaskUse::off(),
            Place {
                shift: (0, 0),
                inverse: Some(to_small.inverse().unwrap_or(Transform::IDENTITY)),
                space: None,
            },
            &OPEN_BLEND_IF,
        );
        if let (Some(d), Some(n)) = (self.detail_ctx.as_mut(), nearest) {
            d.nearest = n;
        }
        let mut a = start;
        let mut b = self.acquire(device);
        for &id in ids {
            let Some(layer) = doc.layer(id) else { continue };
            if !layer.visible || layer.kind != LayerKind::LiveFilter {
                continue;
            }
            let Some(filter) = doc.filter(id).copied() else {
                continue;
            };
            if filter.is_identity() {
                continue;
            }
            let mask = self.mask_for(doc, id, Place::NONE);
            self.filter_pass_with(
                device,
                encoder,
                &a,
                &b,
                &filter,
                layer.opacity,
                &mask,
                Some(&aux),
            );
            std::mem::swap(&mut a, &mut b);
        }
        self.pool.push(b);
        self.pool.push(aux);
        a
    }

    /// Runs `draw` with the detail render seen through `small` (camera, target size and work
    /// textures) and returns what it drew with that size.
    fn coarse(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        small: DetailView,
        draw: impl FnOnce(&mut Self, &wgpu::Device, &mut wgpu::CommandEncoder) -> wgpu::Texture,
    ) -> (wgpu::Texture, Size) {
        let Some(ctx) = self.detail_ctx.as_mut() else {
            let t = draw(self, device, encoder);
            return (t, self.size);
        };
        let full_camera = ctx.camera;
        ctx.camera = small.camera;
        let full_size = std::mem::replace(&mut self.size, small.size);
        self.coarse_used.insert(small.size);
        let pool = self.coarse_pools.remove(&small.size).unwrap_or_default();
        let full_pool = std::mem::replace(&mut self.pool, pool);
        let texture = draw(self, device, encoder);
        let pool = std::mem::replace(&mut self.pool, full_pool);
        self.coarse_pools
            .entry(small.size)
            .or_default()
            .extend(pool);
        self.size = full_size;
        if let Some(ctx) = self.detail_ctx.as_mut() {
            ctx.camera = full_camera;
        }
        (texture, small.size)
    }

    /// Draws `small` (a coarse part of size `small_size`; `to_small` maps the current target's
    /// pixels to its texels) enlarged with the bilinear filter over `backdrop` into `out`, both
    /// of the current size.
    #[allow(clippy::too_many_arguments)]
    fn enlarge(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        small: &wgpu::Texture,
        small_size: Size,
        to_small: Transform,
        backdrop: &wgpu::Texture,
        out: &wgpu::Texture,
    ) {
        let view = small.create_view(&Default::default());
        let src = Source {
            view: &view,
            placement: Placement {
                origin: (0, 0),
                size: (small_size.0 as i32, small_size.1 as i32),
            },
            srgb: false,
            layer: true,
            k: 1.0,
            direct: false,
        };
        let place = Place {
            shift: (0, 0),
            inverse: Some(to_small),
            space: None,
        };
        // An enlarged composite, not a layer's pixels: always the smooth filter.
        let nearest = self
            .detail_ctx
            .as_mut()
            .map(|d| std::mem::replace(&mut d.nearest, false));
        self.blend_pass(
            device,
            encoder,
            backdrop,
            &src,
            out,
            nvp_core::BlendMode::Normal.index(),
            1.0,
            &MaskUse::off(),
            place,
            &OPEN_BLEND_IF,
        );
        if let (Some(d), Some(n)) = (self.detail_ctx.as_mut(), nearest) {
            d.nearest = n;
        }
    }

    /// A live group (see `nvp_core::livegroup`): each stacked child drawn alone into a work
    /// texture of its own, the pictures combined by the stack pass, then the group's adjustment
    /// and filter layers applied to that.
    fn render_stack(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        id: LayerId,
    ) -> wgpu::Texture {
        let mode = doc
            .layer(id)
            .map_or(nvp_core::GroupMode::Normal, |l| l.group_mode);
        let (stacked, after) = doc.stack_members(id);
        let pictures: Vec<wgpu::Texture> = stacked
            .iter()
            .map(|&c| self.render_list(device, encoder, doc, &[c]))
            .collect();
        let combined = self.acquire(device);
        self.stack.pass(
            device,
            encoder,
            &pictures,
            &combined,
            mode,
            &self.dummy_mask,
        );
        self.pool.extend(pictures);
        self.render_onto(device, encoder, doc, &after, combined)
    }

    /// Composites `ids` (bottom first) onto `start` and returns the result.
    fn render_onto(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        ids: &[LayerId],
        start: wgpu::Texture,
    ) -> wgpu::Texture {
        let steps = self.steps_of(doc, ids);
        self.render_steps(device, encoder, doc, &steps, start)
    }

    /// The steps that draw `ids`. Plain groups are drawn straight onto what is below them
    /// (`nvp_core::passthrough`): no work texture and no extra pass of their own. A group the
    /// detail plan cuts (a part drawn coarser) keeps its own picture.
    fn steps_of(&self, doc: &Document, ids: &[LayerId]) -> Vec<nvp_core::DrawStep> {
        let cuts = self.detail_ctx.as_ref().map(|d| &d.lists);
        let open = self.open_groups;
        doc.draw_steps(ids, &|g| {
            open && cuts.is_none_or(|l| !l.contains_key(&Some(g)))
        })
    }

    /// Draws `steps` (from `steps_of`) onto `start` and returns the result.
    fn render_steps(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        steps: &[nvp_core::DrawStep],
        start: wgpu::Texture,
    ) -> wgpu::Texture {
        let canvas = Placement {
            origin: (0, 0),
            size: (self.size.0 as i32, self.size.1 as i32),
        };
        let mut a = start;
        let mut b = self.acquire(device);
        for &step in steps {
            let nvp_core::DrawStep::Layer(id) = step else {
                continue;
            };
            let Some(layer) = doc.layer(id) else { continue };
            if !layer.visible {
                continue;
            }
            let (mode, opacity) = (
                layer.blend.index()
                    | if layer.clipped { CLIP_BIT } else { 0 }
                    | if doc.blends_edges(id) { EDGE_BIT } else { 0 },
                layer.opacity,
            );
            match layer.kind {
                LayerKind::Pixel if is_puppet(doc, id) && doc.shown_space(id).is_none() => {
                    if let Some((made, rect)) = self.puppet_picture(device, encoder, doc, id) {
                        let view = made.create_view(&Default::default());
                        let src = Source {
                            view: &view,
                            placement: canvas,
                            srgb: false,
                            layer: false,
                            k: 1.0,
                            direct: false,
                        };
                        let total = u64::from(self.size.0) * u64::from(self.size.1);
                        let bounded = Some(rect).filter(|&(_, _, w, h)| match self.bounded_mode {
                            BoundedPasses::Always => true,
                            BoundedPasses::Auto => u64::from(w) * u64::from(h) * 2 <= total,
                            BoundedPasses::Off => false,
                        });
                        match bounded {
                            Some((x, y, w, h)) => {
                                let at = wgpu::Origin3d { x, y, z: 0 };
                                encoder.copy_texture_to_texture(
                                    wgpu::TexelCopyTextureInfo {
                                        texture: &a,
                                        mip_level: 0,
                                        origin: at,
                                        aspect: wgpu::TextureAspect::All,
                                    },
                                    wgpu::TexelCopyTextureInfo {
                                        texture: &b,
                                        mip_level: 0,
                                        origin: at,
                                        aspect: wgpu::TextureAspect::All,
                                    },
                                    wgpu::Extent3d {
                                        width: w,
                                        height: h,
                                        depth_or_array_layers: 1,
                                    },
                                );
                                self.blend_pass_in(
                                    device,
                                    encoder,
                                    &b,
                                    &src,
                                    &a,
                                    mode,
                                    opacity,
                                    &MaskUse::off(),
                                    Place::NONE,
                                    &blend_if_floats(layer),
                                    Some((x, y, w, h)),
                                );
                                self.bounded.fetch_add(1, Ordering::Relaxed);
                            }
                            None => {
                                self.blend_pass(
                                    device,
                                    encoder,
                                    &a,
                                    &src,
                                    &b,
                                    mode,
                                    opacity,
                                    &MaskUse::off(),
                                    Place::NONE,
                                    &blend_if_floats(layer),
                                );
                                std::mem::swap(&mut a, &mut b);
                            }
                        }
                        self.pool.push(made);
                    } else {
                        self.culled.fetch_add(1, Ordering::Relaxed);
                    }
                }
                LayerKind::Pixel => {
                    let place = self.place_of(doc, id);
                    // A 3D or blurred layer is drawn from its own pixels (a picture made for
                    // the flat layer would not fit its perspective).
                    let picture = self
                        .detail_ctx
                        .as_ref()
                        .filter(|_| place.space.is_none())
                        .and_then(|d| d.pictures.get(&id))
                        .map(|p| {
                            (
                                p.texture.create_view(&Default::default()),
                                Placement {
                                    origin: p.origin,
                                    size: (p.size.0 as i32, p.size.1 as i32),
                                },
                            )
                        });
                    let lt_view;
                    let src = if let Some((view, placement)) = &picture {
                        Source {
                            view,
                            placement: *placement,
                            srgb: true,
                            layer: true,
                            k: 1.0,
                            direct: true,
                        }
                    } else {
                        let in_view_detail = self.detail_ctx.as_ref().is_some_and(|d| d.view)
                            && self.detail_huge.contains(&id);
                        let Some(lt) = (if in_view_detail {
                            self.detail_layer_textures.get(&id)
                        } else {
                            self.layer_textures.get(&id)
                        }) else {
                            continue;
                        };
                        lt_view = lt.texture.create_view(&Default::default());
                        Source {
                            view: &lt_view,
                            placement: shifted(lt.placement(), place.shift),
                            srgb: !lt.linear,
                            layer: true,
                            k: lt.k,
                            direct: false,
                        }
                    };
                    let mask = self.mask_for(doc, id, place);
                    let reach = if self.bounded_mode == BoundedPasses::Off {
                        Reach::Rect(0, 0, self.size.0, self.size.1)
                    } else if let Some(sp) = &place.space {
                        sp.reach(src.placement, src.k, self.size)
                    } else {
                        layer_reach(
                            src.placement,
                            src.k,
                            place.inverse,
                            place.inverse.is_some() && !src.direct,
                            self.size,
                        )
                    };
                    let rect = match reach {
                        Reach::Nothing => {
                            self.culled.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        Reach::Rect(x, y, w, h) => {
                            let area = u64::from(w) * u64::from(h);
                            let total = u64::from(self.size.0) * u64::from(self.size.1);
                            match self.bounded_mode {
                                BoundedPasses::Always => Some((x, y, w, h)),
                                BoundedPasses::Auto if area * 2 <= total => Some((x, y, w, h)),
                                _ => None,
                            }
                        }
                    };
                    match rect {
                        Some(r) => {
                            // The backdrop under the rectangle is copied aside and the pass
                            // writes into `a` itself; the rest of `a` already is the result.
                            let (x, y, w, h) = r;
                            let at = wgpu::Origin3d { x, y, z: 0 };
                            encoder.copy_texture_to_texture(
                                wgpu::TexelCopyTextureInfo {
                                    texture: &a,
                                    mip_level: 0,
                                    origin: at,
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::TexelCopyTextureInfo {
                                    texture: &b,
                                    mip_level: 0,
                                    origin: at,
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::Extent3d {
                                    width: w,
                                    height: h,
                                    depth_or_array_layers: 1,
                                },
                            );
                            self.blend_pass_in(
                                device,
                                encoder,
                                &b,
                                &src,
                                &a,
                                mode,
                                opacity,
                                &mask,
                                place,
                                &blend_if_floats(layer),
                                Some(r),
                            );
                            self.bounded.fetch_add(1, Ordering::Relaxed);
                        }
                        None => {
                            self.blend_pass(
                                device,
                                encoder,
                                &a,
                                &src,
                                &b,
                                mode,
                                opacity,
                                &mask,
                                place,
                                &blend_if_floats(layer),
                            );
                            std::mem::swap(&mut a, &mut b);
                        }
                    }
                }
                LayerKind::Group => {
                    let group = if layer.group_mode.is_live() {
                        self.render_stack(device, encoder, doc, id)
                    } else {
                        self.render_children(device, encoder, doc, Some(id), &layer.children)
                    };
                    self.blend_group(device, encoder, doc, id, &group, &a, &b);
                    std::mem::swap(&mut a, &mut b);
                    self.pool.push(group);
                }
                LayerKind::Fill => {
                    let Some(fill) = doc.fill(id) else { continue };
                    let made = self.acquire(device);
                    self.fill_pass(device, encoder, &made, fill);
                    let view = made.create_view(&Default::default());
                    let src = Source {
                        view: &view,
                        placement: canvas,
                        srgb: false,
                        layer: false,
                        k: 1.0,
                        direct: false,
                    };
                    let place = self.place_of(doc, id);
                    let mask = self.mask_for(doc, id, place);
                    self.blend_pass(
                        device,
                        encoder,
                        &a,
                        &src,
                        &b,
                        mode,
                        opacity,
                        &mask,
                        place,
                        &blend_if_floats(layer),
                    );
                    std::mem::swap(&mut a, &mut b);
                    self.pool.push(made);
                }
                LayerKind::Adjustment => {
                    let Some(adj) = doc.adjustment(id) else {
                        continue;
                    };
                    let mask = self.mask_for(doc, id, Place::NONE);
                    self.adjust_pass(device, encoder, &a, &b, adj, opacity, &mask);
                    std::mem::swap(&mut a, &mut b);
                }
                LayerKind::LiveFilter => {
                    let Some(filter) = doc.filter(id) else {
                        continue;
                    };
                    if filter.is_identity() {
                        continue;
                    }
                    let mask = self.mask_for(doc, id, Place::NONE);
                    self.filter_pass(device, encoder, &a, &b, filter, opacity, &mask);
                    std::mem::swap(&mut a, &mut b);
                }
                // Other layer kinds have no pixel content yet.
                _ => {}
            }
        }
        self.pool.push(b);
        a
    }

    /// Draws the bent mesh of puppet layer `id` into a fresh work texture (the caller blends it
    /// and gives it back to the pool), with the target rectangle it can reach; `None` when the
    /// layer has no texture or the mesh misses the target.
    fn puppet_picture(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        id: LayerId,
    ) -> Option<(wgpu::Texture, (u32, u32, u32, u32))> {
        let layer = doc.layer(id)?;
        let nvp_core::WarpKind::Triangles { rest, posed, tris } = &layer.warp.as_ref()?.kind else {
            return None;
        };
        let camera = self.detail_ctx.as_ref().map(|d| d.camera);
        let to_target = match camera {
            Some(c) => doc.effective_transform(id).then(c),
            None => doc.effective_transform(id),
        };
        let rect = crate::puppet::mesh_reach(posed, to_target, self.size)?;
        let lt = self.layer_textures.get(&id)?;
        let lt_view = lt.texture.create_view(&Default::default());
        let pl = lt.placement();
        let mask_tex = doc
            .mask(id)
            .filter(|_| layer.mask_enabled)
            .and_then(|m| Some((m, self.mask_textures.get(&id)?)));
        let mask_view = mask_tex.map(|(_, t)| t.texture.create_view(&Default::default()));
        let mask = match (mask_tex, &mask_view) {
            (Some((m, t)), Some(v)) => {
                let mp = t.placement();
                Some((
                    v,
                    mp.origin,
                    mp.size,
                    t.k,
                    f32::from(m.default_value()) / 255.0,
                ))
            }
            _ => None,
        };
        let src = crate::puppet::MeshSource {
            view: &lt_view,
            origin: pl.origin,
            size: pl.size,
            k: lt.k,
            srgb: !lt.linear && !self.encoded,
            linear_work: !self.encoded,
            mask,
        };
        let made = self.acquire(device);
        let view = made.create_view(&Default::default());
        self.passes.fetch_add(1, Ordering::Relaxed);
        let size = self.size;
        self.puppet.draw(
            device, encoder, &view, size, to_target, rest, posed, tris, &src,
        );
        Some((made, rect))
    }

    /// Blends `group` (the picture of group `id`, from its children) onto `a` into `out` with
    /// the group's own blend mode, opacity, mask and blend ranges.
    #[allow(clippy::too_many_arguments)]
    fn blend_group(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        id: LayerId,
        group: &wgpu::Texture,
        a: &wgpu::Texture,
        out: &wgpu::Texture,
    ) {
        let Some(layer) = doc.layer(id) else { return };
        let mode = layer.blend.index()
            | if layer.clipped { CLIP_BIT } else { 0 }
            | if doc.blends_edges(id) { EDGE_BIT } else { 0 };
        let view = group.create_view(&Default::default());
        let src = Source {
            view: &view,
            placement: Placement {
                origin: (0, 0),
                size: (self.size.0 as i32, self.size.1 as i32),
            },
            srgb: false,
            layer: false,
            k: 1.0,
            direct: false,
        };
        // The children already carry the group's transform; only its mask moves.
        let place = self.place_of(doc, id);
        let mask = self.mask_for(doc, id, place);
        self.blend_pass(
            device,
            encoder,
            a,
            &src,
            out,
            mode,
            layer.opacity,
            &mask,
            place,
            &blend_if_floats(layer),
        );
    }

    /// Scale and turn (radians) of the camera of the detail render being made; (1, 0) otherwise.
    fn detail_scaling(&self) -> (f32, f32) {
        match self.detail_ctx.as_ref().map(|d| d.camera) {
            Some(c) => (c.a.hypot(c.b), c.b.atan2(c.a)),
            None => (1.0, 0.0),
        }
    }

    /// A displacement in canvas pixels as it appears in the target of the detail render being
    /// made (the camera's linear part); the identity outside one. The offset is rounded to whole
    /// canvas pixels first, as the normal render does, so a magnified shadow lands where the
    /// 1x one does, scaled.
    fn detail_vector(&self, dx: f32, dy: f32) -> (f32, f32) {
        let (dx, dy) = ((dx + 0.5).floor(), (dy + 0.5).floor());
        match self.detail_ctx.as_ref().map(|d| d.camera) {
            Some(c) => (c.a * dx + c.c * dy, c.b * dx + c.d * dy),
            None => (dx, dy),
        }
    }

    /// The matrix (a, b, c, d) and offset (tx, ty) that take a target pixel centre to the canvas
    /// point a mask is looked up at: the identity except in a detail render.
    fn mask_lookup(&self) -> ([f32; 4], [f32; 4]) {
        match self.detail_ctx.as_ref().map(|d| d.camera) {
            Some(c) => {
                let det = c.a * c.d - c.b * c.c;
                if det.abs() < 1e-12 {
                    return ([1.0, 0.0, 0.0, 1.0], [0.0; 4]);
                }
                let (ia, ib, ic, id) = (c.d / det, -c.b / det, -c.c / det, c.a / det);
                let tx = -(ia * c.tx + ic * c.ty);
                let ty = -(ib * c.tx + id * c.ty);
                ([ia, ib, ic, id], [tx, ty, 0.0, 0.0])
            }
            None => ([1.0, 0.0, 0.0, 1.0], [0.0; 4]),
        }
    }

    /// The mask to apply to layer `id` in a blend pass (disabled if it has none).
    fn mask_for(&self, doc: &Document, id: LayerId, place: Place) -> MaskUse {
        // A warped layer's mask is already in its picture (`nvp_raster::display_image`).
        let enabled = doc
            .layer(id)
            .is_some_and(|l| l.mask_enabled && l.warp.is_none());
        match doc.mask(id).filter(|_| enabled) {
            None => MaskUse::off(),
            Some(m) => {
                let tex = self.mask_textures.get(&id);
                MaskUse {
                    enabled: true,
                    default: f32::from(m.default_value()) / 255.0,
                    placement: shifted(
                        tex.map(SparseTex::placement).unwrap_or(Placement {
                            origin: (0, 0),
                            size: (0, 0),
                        }),
                        place.shift,
                    ),
                    view: tex.map(|t| t.texture.create_view(&Default::default())),
                    general: place.inverse.is_some(),
                    k: tex.map_or(1.0, |t| t.k),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn blend_pass(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::Texture,
        src: &Source<'_>,
        out: &wgpu::Texture,
        mode: u32,
        opacity: f32,
        mask: &MaskUse,
        place: Place,
        blend_if: &[f32; 8],
    ) {
        self.blend_pass_in(
            device, encoder, backdrop, src, out, mode, opacity, mask, place, blend_if, None,
        );
    }

    /// `blend_pass`, but with `scissor` (x, y, width, height) only that rectangle of `out` is
    /// drawn and the rest of it is kept as it was (`out` must not be `backdrop`).
    #[allow(clippy::too_many_arguments)]
    fn blend_pass_in(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::Texture,
        src: &Source<'_>,
        out: &wgpu::Texture,
        mode: u32,
        opacity: f32,
        mask: &MaskUse,
        place: Place,
        blend_if: &[f32; 8],
        scissor: Option<(u32, u32, u32, u32)>,
    ) {
        self.passes.fetch_add(1, Ordering::Relaxed);
        let inv = place.inverse;
        let params = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("blend params"),
            contents: bytemuck::bytes_of(&Params {
                mode: mode & 0xFF,
                opacity,
                src_is_srgb: u32::from(src.srgb && !self.encoded),
                // Nearest-neighbour only where one layer pixel covers more than one target pixel
                // (|det| of canvas -> layer < 1); a layer shown smaller than its pixels keeps
                // the bilinear filter, else it aliases.
                nearest: u32::from(
                    self.detail_ctx.as_ref().is_some_and(|d| d.nearest)
                        && inv.is_none_or(|t| (t.a * t.d - t.b * t.c).abs() < 1.0),
                ),
                src_origin: [src.placement.origin.0, src.placement.origin.1],
                src_size: [src.placement.size.0, src.placement.size.1],
                mask_origin: [mask.placement.origin.0, mask.placement.origin.1],
                mask_size: [mask.placement.size.0, mask.placement.size.1],
                mask_default: mask.default,
                mask_enabled: u32::from(mask.enabled),
                src_xform: u32::from(inv.is_some() && src.layer && !src.direct),
                mask_xform: u32::from(mask.general),
                inv0: inv.map_or([0.0; 4], |t| [t.a, t.c, t.tx, 0.0]),
                inv1: inv.map_or([0.0; 4], |t| [t.b, t.d, t.ty, 0.0]),
                src_k: src.k,
                pad_a: if mode & CLIP_BIT != 0 { 1.0 } else { 0.0 },
                pad_b: if mode & EDGE_BIT != 0 { 1.0 } else { 0.0 },
                encoded: if self.encoded { 1.0 } else { 0.0 },
                bi_this: [blend_if[0], blend_if[1], blend_if[2], blend_if[3]],
                bi_under: [blend_if[4], blend_if[5], blend_if[6], blend_if[7]],
                mask_k: mask.k,
                pad_c: 0.0,
                pad_d: 0.0,
                pad_e: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let backdrop_view = backdrop.create_view(&Default::default());
        let dummy_view = self.dummy_mask.create_view(&Default::default());
        let mask_view = mask.view.as_ref().unwrap_or(&dummy_view);
        // Only a 3D or motion-blurred layer needs its own samples; the rest share a zero block.
        let own_space = place.space.map(|s| {
            device.buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("blend space"),
                contents: bytemuck::cast_slice(&s.uniform()),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        });
        let space_buffer = own_space.as_ref().unwrap_or(&self.zero_space);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blend"),
            layout: &self.blend_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: space_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&backdrop_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(mask_view),
                },
            ],
        });
        let out_view = out.create_view(&Default::default());
        let mut pass = match scissor {
            None => begin_pass(encoder, &out_view, "blend"),
            Some(_) => begin_pass_keeping(encoder, &out_view, "blend part"),
        };
        if let Some((x, y, w, h)) = scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(&self.blend);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draws the picture of a fill layer into `out` (the whole target, straight alpha).
    fn fill_pass(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        out: &wgpu::Texture,
        fill: &nvp_core::FillData,
    ) {
        self.passes.fetch_add(1, Ordering::Relaxed);
        // A solid fill is one colour everywhere: the target is cleared to it (the filter shader
        // would do the same per pixel at the cost of a full pass of that large shader).
        if let nvp_core::FillData::Solid { color, alpha } = fill {
            let ch = |c: f32| {
                let v = f64::from(c.clamp(0.0, 1.0));
                if self.encoded {
                    v
                } else if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            let view = out.create_view(&Default::default());
            let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("solid fill"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: ch(color[0]),
                            g: ch(color[1]),
                            b: ch(color[2]),
                            a: f64::from(alpha.clamp(0.0, 1.0)),
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return;
        }
        use nvp_core::fill::stop_floats;
        use nvp_core::{FillData, PatternSource};
        let mut kernel = vec![0.0f32; KERNEL_FLOATS];
        let mut p = [0.0f32; 12];
        let mut picture = None;
        let kind = match fill {
            FillData::Solid { color, alpha } => {
                p[..4].copy_from_slice(&[color[0], color[1], color[2], *alpha]);
                100
            }
            FillData::Gradient {
                shape,
                angle,
                scale,
                center,
                reverse,
                stops,
                seed,
                roughness,
            } => {
                p[..4].copy_from_slice(&[
                    shape.index() as f32,
                    *angle,
                    *scale,
                    if *reverse { 1.0 } else { 0.0 },
                ]);
                p[4] = center[0];
                p[5] = center[1];
                p[6] = *seed as f32;
                p[7] = *roughness;
                for (slot, v) in kernel.iter_mut().zip(stop_floats(stops)) {
                    *slot = v;
                }
                101
            }
            FillData::Pattern {
                source: PatternSource::Builtin { kind, a, b },
                scale,
                angle,
                offset,
            } => {
                p[..3].copy_from_slice(&[*kind as f32, *scale, *angle]);
                p[4..7].copy_from_slice(a);
                p[7] = offset[0];
                p[8..11].copy_from_slice(b);
                p[11] = offset[1];
                102
            }
            FillData::Pattern {
                source: PatternSource::Image(img),
                scale,
                angle,
                offset,
            } => {
                p[..4].copy_from_slice(&[*scale, *angle, offset[0], offset[1]]);
                p[4] = img.width as f32;
                p[5] = img.height as f32;
                picture = Some(img.clone());
                103
            }
        };
        let (mxf0, mxf1) = self.mask_lookup();
        let params = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fill params"),
            contents: bytemuck::bytes_of(&FilterParams {
                kind,
                opacity: 1.0,
                mask_enabled: 0,
                taps: 0,
                mask_origin: [0, 0],
                mask_size: [0, 0],
                mask_default: 1.0,
                effect_only: 0,
                hdr: 0,
                encoded: u32::from(self.encoded),
                size: [self.size.0 as i32, self.size.1 as i32],
                dir: [0.0; 2],
                p0: [p[0], p[1], p[2], p[3]],
                p1: [p[4], p[5], p[6], p[7]],
                mxf0,
                mxf1,
                canvas: {
                    let (cw, ch) = self.detail_ctx.as_ref().map_or(self.size, |d| d.canvas);
                    [cw as f32, ch as f32, 0.0, 0.0]
                },
                p2: [p[8], p[9], p[10], p[11]],
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let kernel_buffer = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fill stops"),
            contents: bytemuck::cast_slice(&kernel),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let dummy_view = self.dummy_mask.create_view(&Default::default());
        // A picture pattern: the picture goes into a texture of its own (copied through a
        // buffer, whose rows must be a multiple of 256 bytes long).
        let picture_texture = picture.map(|img| {
            let (w, h) = (img.width, img.height);
            let row = (w * 4) as usize;
            let padded = row.div_ceil(256) * 256;
            let mut data = vec![0u8; padded * h as usize];
            for y in 0..h as usize {
                data[y * padded..y * padded + row]
                    .copy_from_slice(&img.rgba[y * row..(y + 1) * row]);
            }
            let buffer = device.buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("pattern upload"),
                contents: &data,
                usage: wgpu::BufferUsages::COPY_SRC,
            });
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("pattern"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded as u32),
                        rows_per_image: Some(h),
                    },
                },
                tex.as_image_copy(),
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            tex
        });
        let picture_view = picture_texture
            .as_ref()
            .map(|t| t.create_view(&Default::default()));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fill"),
            layout: &self.filter_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&dummy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        picture_view.as_ref().unwrap_or(&dummy_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&dummy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: kernel_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&dummy_view),
                },
            ],
        });
        let out_view = out.create_view(&Default::default());
        let pipe = &self
            .filter_pipes
            .get(device, &self.filter_layout, kind, 1)
            .last;
        let mut pass = begin_pass(encoder, &out_view, "fill");
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Applies a live filter to `backdrop`, writing the result to `out`. Blur-like filters use a
    /// temporary texture for the horizontal pass (`fs_h`); three-pass filters (Cutout) also run
    /// `fs_mid` from that texture into a second one, which `fs_final` then reads.
    #[allow(clippy::too_many_arguments)]
    fn filter_pass(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::Texture,
        out: &wgpu::Texture,
        filter: &Filter,
        opacity: f32,
        mask: &MaskUse,
    ) {
        self.filter_pass_with(device, encoder, backdrop, out, filter, opacity, mask, None);
    }

    /// `filter_pass`; with `aux`, a behind effect in "effect only" mode: `backdrop` holds the
    /// effects drawn so far (nothing at first), `aux` the layers they act on, and `out` gets the
    /// effects alone, so that `aux` over `out` is what the normal pass makes of `aux` over
    /// `backdrop`.
    #[allow(clippy::too_many_arguments)]
    fn filter_pass_with(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::Texture,
        out: &wgpu::Texture,
        filter: &Filter,
        opacity: f32,
        mask: &MaskUse,
        aux: Option<&wgpu::Texture>,
    ) {
        self.passes.fetch_add(2, Ordering::Relaxed);
        let kind = nvp_core::filter::KINDS
            .iter()
            .position(|k| *k == filter.kind())
            .unwrap_or(0) as u32;
        let mut p = [0.0f32; 12];
        for (slot, v) in p.iter_mut().zip(filter.params()) {
            *slot = v;
        }
        let (mxf0, mxf1) = self.mask_lookup();
        // In a detail render the target is magnified: lengths in canvas pixels grow with it and
        // directions turn with the camera.
        let (scale, turn) = self.detail_scaling();
        // Offsets of shadows, inner shades, satin and bevel follow the camera too.
        let offset_at = match filter {
            Filter::DropShadow { .. } | Filter::InnerShade { .. } | Filter::Satin { .. } => {
                Some((6, 7))
            }
            Filter::Bevel { .. } => Some((10, 11)),
            _ => None,
        };
        if let Some((ix, iy)) = offset_at {
            (p[ix], p[iy]) = self.detail_vector(p[ix], p[iy]);
        }
        let mut kernel = vec![0.0f32; KERNEL_FLOATS];
        let mut dir = [0.0f32; 2];
        // How many passes the filter runs: 1 = `fs_final` alone, 2 = `fs_h` first, 3 = `fs_h`,
        // `fs_mid`, then `fs_final`.
        let (taps, passes) = match *filter {
            Filter::GaussianBlur { radius }
            | Filter::UnsharpMask { radius, .. }
            | Filter::Bloom { radius, .. }
            | Filter::OuterGlow { size: radius, .. }
            | Filter::DropShadow { size: radius, .. }
            | Filter::InnerShade { size: radius, .. }
            | Filter::Satin { size: radius, .. }
            | Filter::Bevel { size: radius, .. }
            | Filter::HighPass { radius }
            | Filter::LocalContrast { radius, .. }
            | Filter::Clarity { radius, .. } => {
                let k = nvp_core::filter::gaussian_kernel(radius * scale);
                for (slot, v) in kernel.iter_mut().zip(&k) {
                    *slot = *v;
                }
                ((k.len() / 2) as u32, 2)
            }
            Filter::MotionBlur { length, angle } => {
                let (dy, dx) = (angle.to_radians() + turn).sin_cos();
                dir = [dx, dy];
                ((length * scale / 2.0).floor() as u32, 1)
            }
            Filter::Pixelate { size } => (size, 2),
            Filter::Median { radius }
            | Filter::DustScratches { radius, .. }
            | Filter::OilPaint { radius } => (radius, 1),
            Filter::LensBlur { radius } => (radius.floor() as u32, 1),
            Filter::Stroke { width, .. } => (
                (width * scale)
                    .floor()
                    .clamp(0.0, nvp_core::filter::MAX_STROKE_DETAIL) as u32,
                1,
            ),
            Filter::Cutout { simplicity, .. } => {
                let k = nvp_core::filter::gaussian_kernel(
                    nvp_core::filter::cutout_blur_sigma(simplicity) * scale,
                );
                for (slot, v) in kernel.iter_mut().zip(&k) {
                    *slot = *v;
                }
                // The region disc and the Kuwahara window grow with a magnified render.
                let region = nvp_core::filter::cutout_region_radius(simplicity) as f32 * scale;
                p[3] = (region + 0.5)
                    .floor()
                    .min(nvp_core::filter::MAX_CUTOUT_REGION as f32);
                p[4] = (scale + 0.5)
                    .floor()
                    .clamp(1.0, nvp_core::filter::MAX_CUTOUT_REGION as f32);
                ((k.len() / 2) as u32, 3)
            }
            Filter::LensFlare(flare) => {
                // The flare's light elements, in canvas pixels (the shader finds the canvas point
                // of each target pixel through the camera, so the flare is the same at any zoom).
                let (cw, ch) = self.detail_ctx.as_ref().map_or(self.size, |d| d.canvas);
                let list = nvp_core::flare::encode(&flare.elements((cw as f32, ch as f32)));
                for (slot, v) in kernel.iter_mut().zip(&list) {
                    *slot = *v;
                }
                (0, 1)
            }
            // The distance field is made by its own passes (`sticker.rs`) into the first
            // temporary texture; the final pass colours the rings.
            Filter::StickerOutline(_) => (0, 2),
            // The effects library: the settings go into the kernel buffer (in table order),
            // except for the two blur-based effects, whose kernel is the Gaussian (settings in
            // p0); the particles are drawn by their own pipeline into the first temporary.
            Filter::Fx(fx) => {
                use nvp_core::FxKind;
                match fx.kind {
                    FxKind::BlurDissolve | FxKind::MatteChoke => {
                        let sigma = if fx.kind == FxKind::BlurDissolve {
                            (1.0 - fx.get("progress")) * fx.get("radius")
                        } else {
                            fx.get("softness")
                        };
                        let k = nvp_core::filter::gaussian_kernel(sigma * scale);
                        for (slot, v) in kernel.iter_mut().zip(&k) {
                            *slot = *v;
                        }
                        ((k.len() / 2) as u32, 2)
                    }
                    FxKind::Particles => (0, 2),
                    _ => {
                        for (slot, v) in kernel.iter_mut().zip(fx.params()) {
                            *slot = v;
                        }
                        (0, 1)
                    }
                }
            }
            Filter::ColourTransform { from, to } => {
                // The 3x3 matrix, row by row, in the kernel buffer.
                let m = nvp_core::scene::convert_matrix(from, to);
                for (slot, v) in kernel.iter_mut().zip(m.iter().flatten()) {
                    *slot = *v;
                }
                (0, 1)
            }
            Filter::AddNoise { .. }
            | Filter::Vignette { .. }
            | Filter::ColorOverlay { .. }
            | Filter::LumaToAlpha
            | Filter::GradientOverlay { .. }
            | Filter::PatternOverlay { .. }
            | Filter::Emboss { .. }
            | Filter::Ripple { .. }
            | Filter::Twirl { .. }
            | Filter::Spherize { .. }
            // Dehaze is CPU only (`Filter::is_cpu_only`) and never reaches a live layer.
            | Filter::Dehaze { .. } => (0, 1),
        };
        let params = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("filter params"),
            contents: bytemuck::bytes_of(&FilterParams {
                kind,
                opacity,
                mask_enabled: u32::from(mask.enabled),
                taps,
                mask_origin: [mask.placement.origin.0, mask.placement.origin.1],
                mask_size: [mask.placement.size.0, mask.placement.size.1],
                mask_default: mask.default,
                effect_only: u32::from(aux.is_some()),
                hdr: u32::from(self.hdr),
                encoded: u32::from(self.encoded),
                size: [self.size.0 as i32, self.size.1 as i32],
                dir,
                p0: [p[0], p[1], p[2], p[3]],
                p1: [p[4], p[5], p[6], p[7]],
                p2: [p[8], p[9], p[10], p[11]],
                mxf0,
                mxf1,
                canvas: {
                    let (cw, ch) = self.detail_ctx.as_ref().map_or(self.size, |d| d.canvas);
                    [cw as f32, ch as f32, 0.0, 0.0]
                },
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        // Filters without a kernel share the zero one (no buffer made for them).
        let own_kernel = kernel.iter().any(|v| *v != 0.0).then(|| {
            device.buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("filter kernel"),
                contents: bytemuck::cast_slice(&kernel),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        });
        // (Buffers and pipelines are shared handles: cloning them copies no GPU data.)
        let kernel_buffer = own_kernel.unwrap_or_else(|| self.zero_kernel.clone());
        let pipes = self
            .filter_pipes
            .get(device, &self.filter_layout, kind, passes)
            .clone();
        if matches!(filter, Filter::StickerOutline(_)) {
            let size = self.size;
            self.sticker.prepare(device, size);
        }
        let temp = (passes >= 2).then(|| self.acquire(device));
        let temp2 = (passes >= 3).then(|| self.acquire(device));
        let backdrop_view = backdrop.create_view(&Default::default());
        let dummy_view = self.dummy_mask.create_view(&Default::default());
        let mask_view = mask.view.as_ref().unwrap_or(&dummy_view);
        let temp_view = temp.as_ref().map(|t| t.create_view(&Default::default()));
        let temp2_view = temp2.as_ref().map(|t| t.create_view(&Default::default()));
        let aux_own = aux.map(|t| t.create_view(&Default::default()));
        let aux_view = aux_own.as_ref().unwrap_or(&dummy_view);
        let bind_group = |label: &str, t: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.filter_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&backdrop_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(t),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(mask_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: kernel_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(aux_view),
                    },
                ],
            })
        };

        if let (Filter::Fx(fx), Some(tv)) = (filter, &temp_view)
            && fx.kind == nvp_core::FxKind::Particles
        {
            let canvas = self.detail_ctx.as_ref().map_or(self.size, |d| d.canvas);
            let (size, encoded) = (self.size, self.encoded);
            self.particles
                .draw(device, encoder, tv, fx, canvas, size, encoded);
        } else if let (Filter::StickerOutline(s), Some(tv)) = (filter, &temp_view) {
            self.sticker.field(
                device,
                encoder,
                &backdrop_view,
                aux_view,
                tv,
                self.size,
                s,
                scale,
                aux.is_some(),
            );
        } else if let Some(tv) = &temp_view {
            let first = bind_group("filter h", &dummy_view);
            let mut pass = begin_pass(encoder, tv, "filter h");
            pass.set_pipeline(pipes.h.as_ref().unwrap_or(&pipes.last));
            pass.set_bind_group(0, &first, &[]);
            pass.draw(0..3, 0..1);
        }
        if let (Some(t1), Some(t2)) = (&temp_view, &temp2_view) {
            let middle = bind_group("filter mid", t1);
            let mut pass = begin_pass(encoder, t2, "filter mid");
            pass.set_pipeline(pipes.mid.as_ref().unwrap_or(&pipes.last));
            pass.set_bind_group(0, &middle, &[]);
            pass.draw(0..3, 0..1);
        }
        let last = temp2_view.as_ref().or(temp_view.as_ref());
        let second = bind_group("filter final", last.unwrap_or(&dummy_view));
        let out_view = out.create_view(&Default::default());
        {
            let mut pass = begin_pass(encoder, &out_view, "filter final");
            pass.set_pipeline(&pipes.last);
            pass.set_bind_group(0, &second, &[]);
            pass.draw(0..3, 0..1);
        }
        for t in [temp, temp2].into_iter().flatten() {
            self.pool.push(t);
        }
        self.sticker.release_if_big();
    }

    /// Applies an adjustment layer to `backdrop`, writing the result to `out`.
    #[allow(clippy::too_many_arguments)]
    fn adjust_pass(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::Texture,
        out: &wgpu::Texture,
        adjustment: &Adjustment,
        opacity: f32,
        mask: &MaskUse,
    ) {
        self.passes.fetch_add(1, Ordering::Relaxed);
        let (mxf0, mxf1) = self.mask_lookup();
        let kind = nvp_core::adjust::KINDS
            .iter()
            .position(|k| *k == adjustment.kind())
            .unwrap_or(0) as u32;
        let mut p = [0.0f32; 12];
        let mut lut = [[0.0f32; 4]; nvp_core::adjust::LUT_SIZE];
        if let Some(baked) = adjustment.lut() {
            lut.copy_from_slice(&baked);
        } else {
            let all = adjustment.params();
            for (slot, v) in p.iter_mut().zip(&all) {
                *slot = *v;
            }
            // Kinds with many numbers (gradient map, selective colour ...) read all of them from
            // the table's memory, which only curves use otherwise.
            for (i, v) in all.iter().take(nvp_core::adjust::LUT_SIZE * 4).enumerate() {
                lut[i / 4][i % 4] = *v;
            }
        }
        let params = device.buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("adjust params"),
            contents: bytemuck::bytes_of(&AdjustParams {
                kind,
                opacity,
                mask_enabled: u32::from(mask.enabled),
                hdr: u32::from(self.hdr),
                mask_origin: [mask.placement.origin.0, mask.placement.origin.1],
                mask_size: [mask.placement.size.0, mask.placement.size.1],
                mask_default: mask.default,
                encoded: u32::from(self.encoded),
                pad2: 0,
                pad3: 0,
                p0: [p[0], p[1], p[2], p[3]],
                p1: [p[4], p[5], p[6], p[7]],
                p2: [p[8], p[9], p[10], p[11]],
                mxf0,
                mxf1,
                lut,
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let backdrop_view = backdrop.create_view(&Default::default());
        let dummy_view = self.dummy_mask.create_view(&Default::default());
        let mask_view = mask.view.as_ref().unwrap_or(&dummy_view);
        let cube = match adjustment {
            Adjustment::Lut3D { lut, .. } => Some(upload_cube(device, encoder, lut)),
            _ => None,
        };
        let cube_view = cube
            .as_ref()
            .unwrap_or(&self.dummy_cube)
            .create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("adjust"),
            layout: &self.adjust_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&backdrop_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&cube_view),
                },
            ],
        });
        let out_view = out.create_view(&Default::default());
        let mut pass = begin_pass(encoder, &out_view, "adjust");
        pass.set_pipeline(&self.adjust);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Copies the finished canvas into the display texture and builds its mip chain.
    /// `work` in linear light: as it is, or decoded into a fresh work texture (the old one goes
    /// back to the pool) when the document blends on encoded values.
    fn decoded(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        work: wgpu::Texture,
    ) -> wgpu::Texture {
        if !self.encoded {
            return work;
        }
        let out = self.acquire(device);
        let src = work.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("decode"),
            layout: &self.mip_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&src),
            }],
        });
        {
            let dst = out.create_view(&Default::default());
            let mut pass = begin_pass(encoder, &dst, "decode");
            pass.set_pipeline(&self.decode);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.pool.push(work);
        out
    }

    fn update_display(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        work: &wgpu::Texture,
    ) {
        let (w, h) = self.size;
        let levels = w.max(h).ilog2() + 1;
        // A gesture frame made at a lower resolution has a display of its own size.
        if self
            .display
            .as_ref()
            .is_some_and(|d| (d.width(), d.height()) != (w, h))
        {
            self.display = None;
        }
        let display = self.display.get_or_insert_with(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("display"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: WORK_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        });
        encoder.copy_texture_to_texture(
            work.as_image_copy(),
            display.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        for level in 1..levels {
            let src = display.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level - 1,
                mip_level_count: Some(1),
                ..Default::default()
            });
            let dst = display.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mip"),
                layout: &self.mip_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src),
                }],
            });
            let mut pass = begin_pass(encoder, &dst, "mip");
            // Zoomed out, an sRGB-blended document shrinks on encoded values like other programs.
            pass.set_pipeline(if self.encoded {
                &self.mip_srgb
            } else {
                &self.mip
            });
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Copies the composited canvas back to the CPU as linear RGBA f32 (straight alpha).
    /// Slow; meant for tests and export.
    pub fn read_back(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<[f32; 4]>> {
        self.read_back_level(device, queue, 0)
            .map(|(_, pixels)| pixels)
    }

    /// Like `read_back`, but for mip level `level` (0 = full size). Returns the level's size.
    pub fn read_back_level(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        level: u32,
    ) -> Option<(Size, Vec<[f32; 4]>)> {
        let (w, h) = ((self.size.0 >> level).max(1), (self.size.1 >> level).max(1));
        let pixels = self.read_rect(device, queue, level, (0, 0), (w, h))?;
        Some(((w, h), pixels))
    }

    /// Reads only the rectangle at (`x`, `y`) of size (`w`, `h`) from the full-size composite
    /// (linear RGBA f32, straight alpha), clipped to the canvas. Returns the rectangle that was
    /// read, in canvas pixels, with its pixels; cheap enough to call on every click.
    pub fn read_region(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        x: i64,
        y: i64,
        w: u32,
        h: u32,
    ) -> Option<(Region, Vec<[f32; 4]>)> {
        // On a reduced copy of a long canvas the area is cut from the copy.
        let (x, y, w, h) = if self.proxy {
            let k = self.proxy_scale();
            (
                (x as f32 * k).floor() as i64,
                (y as f32 * k).floor() as i64,
                ((w as f32 * k).ceil() as u32).max(1),
                ((h as f32 * k).ceil() as u32).max(1),
            )
        } else {
            (x, y, w, h)
        };
        let x0 = x.clamp(0, i64::from(self.size.0)) as u32;
        let y0 = y.clamp(0, i64::from(self.size.1)) as u32;
        let x1 = (x + i64::from(w)).clamp(0, i64::from(self.size.0)) as u32;
        let y1 = (y + i64::from(h)).clamp(0, i64::from(self.size.1)) as u32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let pixels = self.read_rect(device, queue, 0, (x0, y0), (x1 - x0, y1 - y0))?;
        Some(((x0, y0, x1 - x0, y1 - y0), pixels))
    }

    fn read_rect(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        level: u32,
        (ox, oy): (u32, u32),
        (w, h): (u32, u32),
    ) -> Option<Vec<[f32; 4]>> {
        // A gesture frame at a lower resolution is not the canvas: nothing to read.
        if self.display_scale != 1.0 {
            return None;
        }
        let texture = self.result()?;
        read_texture(device, queue, texture, level, (ox, oy), (w, h))
    }

    /// Reads the last detail render back (linear RGBA f32, straight alpha). For tests.
    pub fn read_detail(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<(Size, Vec<[f32; 4]>)> {
        let d = self.detail.as_ref()?;
        let pixels = read_texture(device, queue, &d.texture, 0, (0, 0), d.view.size)?;
        Some((d.view.size, pixels))
    }
}

fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    level: u32,
    (ox, oy): (u32, u32),
    (w, h): (u32, u32),
) -> Option<Vec<[f32; 4]>> {
    {
        if level >= texture.mip_level_count() {
            return None;
        }
        let bytes_per_pixel = 8u32;
        let unpadded = w * bytes_per_pixel;
        let padded = unpadded.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d { x: ox, y: oy, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = slice.get_mapped_range().ok()?;
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in 0..h as usize {
            let row = &data[y * padded as usize..][..unpadded as usize];
            for px in row.as_chunks::<8>().0 {
                let c = |i: usize| half::f16::from_le_bytes([px[i * 2], px[i * 2 + 1]]).to_f32();
                out.push([c(0), c(1), c(2), c(3)]);
            }
        }
        Some(out)
    }
}

/// Whether layer `id` shows a puppet's bent mesh (drawn by the mesh pass, see `puppet.rs`).
fn is_puppet(doc: &Document, id: LayerId) -> bool {
    doc.layer(id)
        .and_then(|l| l.warp.as_ref())
        .is_some_and(|w| w.is_triangles())
}

/// A rectangle of the canvas in pixels: x, y, width, height.
pub type Region = (u32, u32, u32, u32);

/// Starts a render pass that clears `view` to transparent and draws into it.
pub(crate) fn begin_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &str,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Like `begin_pass`, but the target keeps what it holds (for a pass drawn over a part of it).
fn begin_pass_keeping<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &str,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn clear(encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
    let view = texture.create_view(&Default::default());
    let _ = begin_pass(encoder, &view, "clear");
}

/// Uploads one tile into a sparse texture, clipped to the texture's size.
/// The most tiles uploaded in one copy (a row of 16 tiles of 4 bytes is 16 MB).
const MAX_RUN: usize = 16;

/// Uploads tiles that sit side by side in one row (`first` is the left one) with one copy.
fn write_run(
    queue: &wgpu::Queue,
    st: &SparseTex,
    first: (u32, u32),
    run: &[&[u8]],
    bytes_per_pixel: u32,
) {
    if run.len() == 1 {
        write_tile(queue, st, first, run[0], bytes_per_pixel);
        return;
    }
    let (Some(tx), Some(ty)) = (
        first.0.checked_sub(st.origin_tile.0),
        first.1.checked_sub(st.origin_tile.1),
    ) else {
        return;
    };
    let (x0, y0) = (tx * TILE_SIZE, ty * TILE_SIZE);
    if x0 >= st.size.0 || y0 >= st.size.1 {
        return;
    }
    let row = (TILE_SIZE * bytes_per_pixel) as usize;
    let stride = row * run.len();
    let mut band = vec![0u8; stride * TILE_SIZE as usize];
    for (j, data) in run.iter().enumerate() {
        for r in 0..TILE_SIZE as usize {
            let (Some(src), Some(dst)) = (
                data.get(r * row..(r + 1) * row),
                band.get_mut(r * stride + j * row..r * stride + (j + 1) * row),
            ) else {
                return;
            };
            dst.copy_from_slice(src);
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &st.texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &band,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(stride as u32),
            rows_per_image: Some(TILE_SIZE),
        },
        wgpu::Extent3d {
            width: (TILE_SIZE * run.len() as u32).min(st.size.0 - x0),
            height: TILE_SIZE.min(st.size.1 - y0),
            depth_or_array_layers: 1,
        },
    );
}

fn write_tile(
    queue: &wgpu::Queue,
    st: &SparseTex,
    key: (u32, u32),
    data: &[u8],
    bytes_per_pixel: u32,
) {
    let (Some(tx), Some(ty)) = (
        key.0.checked_sub(st.origin_tile.0),
        key.1.checked_sub(st.origin_tile.1),
    ) else {
        return;
    };
    let (x0, y0) = (tx * TILE_SIZE, ty * TILE_SIZE);
    if x0 >= st.size.0 || y0 >= st.size.1 {
        return;
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &st.texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(TILE_SIZE * bytes_per_pixel),
            rows_per_image: Some(TILE_SIZE),
        },
        wgpu::Extent3d {
            width: TILE_SIZE.min(st.size.0 - x0),
            height: TILE_SIZE.min(st.size.1 - y0),
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod half_tests {
    use super::*;

    /// Half-precision bits back to a float (for checking only).
    fn from_bits(h: u16) -> f32 {
        let (s, e, m) = (
            (h >> 15) & 1,
            i32::from((h >> 10) & 31),
            f32::from(h & 1023),
        );
        let sign = if s == 1 { -1.0 } else { 1.0 };
        match e {
            0 => sign * m * 2f32.powi(-24),
            31 => sign * f32::INFINITY,
            _ => sign * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
        }
    }

    #[test]
    fn half_floats_are_the_nearest_value() {
        assert_eq!(f16_bits(0.0), 0);
        assert_eq!(f16_bits(1.0), 0x3C00);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(2.0f32.powi(-24)), 1, "the smallest subnormal");
        for v in (0..=65535u32).step_by(7).chain([1, 2, 3, 65534, 65535]) {
            let f = v as f32 / 65535.0;
            let h = from_bits(f16_bits(f));
            // Within half a step of the half-precision grid: 2^-11 of the value, or the
            // smallest step near zero.
            assert!(
                (h - f).abs() <= f * 2f32.powi(-11) + 2f32.powi(-25),
                "{v}: {f} -> {h}"
            );
        }
        assert_eq!(half_table().len(), 65536);
        assert_eq!(half_table()[65535], 0x3C00);
    }
}

#[cfg(test)]
mod trim_tests {
    use super::*;

    #[test]
    fn idle_work_textures_are_kept_by_size_not_by_a_fixed_cut() {
        // A 4K work texture (66 MB) keeps 3 (199 MB) ...
        assert_eq!(idle_textures_kept((3840, 2160)), 3);
        // ... a full HD one fits 12 into the budget, a small one many.
        assert_eq!(idle_textures_kept((1920, 1080)), 12);
        assert!(idle_textures_kept((256, 256)) > 100);
        // Never fewer than the minimum, also for absurd sizes.
        assert_eq!(idle_textures_kept((30000, 30000)), KEEP_WORK_TEXTURES);
        assert!(idle_textures_kept((0, 0)) >= KEEP_WORK_TEXTURES);
    }
}

#[cfg(test)]
mod reach_tests {
    use super::*;

    /// Whether the blend shader's lookup at target pixel `p` can read a texel of the picture
    /// (the shader's `layer_pos` and bilinear or nearest lookup, done in f64).
    fn shader_touches(p: (i64, i64), pl: Placement, k: f32, inv: Transform, nearest: bool) -> bool {
        let (cx, cy) = (p.0 as f64 + 0.5, p.1 as f64 + 0.5);
        let sx = f64::from(inv.a) * cx + f64::from(inv.c) * cy + f64::from(inv.tx) - 0.5;
        let sy = f64::from(inv.b) * cx + f64::from(inv.d) * cy + f64::from(inv.ty) - 0.5;
        let k = f64::from(k);
        let (ssx, ssy) = ((sx + 0.5) * k - 0.5, (sy + 0.5) * k - 0.5);
        let inside = |tx: i64, ty: i64| {
            tx >= i64::from(pl.origin.0)
                && ty >= i64::from(pl.origin.1)
                && tx < i64::from(pl.origin.0) + i64::from(pl.size.0)
                && ty < i64::from(pl.origin.1) + i64::from(pl.size.1)
        };
        if nearest {
            return inside((ssx + 0.5).floor() as i64, (ssy + 0.5).floor() as i64);
        }
        let (x0, y0) = (ssx.floor() as i64, ssy.floor() as i64);
        inside(x0, y0) || inside(x0 + 1, y0) || inside(x0, y0 + 1) || inside(x0 + 1, y0 + 1)
    }

    fn contains(r: Reach, p: (i64, i64)) -> bool {
        match r {
            Reach::Nothing => false,
            Reach::Rect(x, y, w, h) => {
                p.0 >= i64::from(x)
                    && p.1 >= i64::from(y)
                    && p.0 < i64::from(x) + i64::from(w)
                    && p.1 < i64::from(y) + i64::from(h)
            }
        }
    }

    /// Every target pixel at which the shader can read the picture lies in the reach, for moves,
    /// turns, scales, mirrors and reduced copies; and the reach is not much bigger than needed.
    #[test]
    fn the_reach_holds_every_pixel_the_shader_can_draw() {
        let target = (160u32, 120u32);
        let mut seed = 0x9e37_79b9_u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f32 / 10_000.0
        };
        let mut drawn_total = 0usize;
        for case in 0..200 {
            // Every fourth picture small and much magnified (a texel 2..8 target pixels wide),
            // where a reach off by a texel shows; the others 0.3..2 target pixels per texel.
            let big = case % 4 == 3;
            let (o, n) = if big { (5.0, 12.0) } else { (30.0, 50.0) };
            let pl = Placement {
                origin: ((rnd() * o) as i32, (rnd() * o) as i32),
                size: (1 + (rnd() * n) as i32, 1 + (rnd() * n) as i32),
            };
            let k = [1.0, 0.5, 0.25][case % 3];
            let s = if big {
                (2.0 + rnd() * 6.0) * k
            } else {
                (0.3 + rnd() * 1.7) * k
            };
            let flip = if case % 5 == 0 { -1.0 } else { 1.0 };
            let to_target = Transform::scale_about(s * flip, s * (0.6 + rnd()), (0.0, 0.0))
                .then(Transform::rotate_about(rnd() * 360.0, (0.0, 0.0)))
                .then(Transform::translate(
                    rnd() * 240.0 - 60.0,
                    rnd() * 200.0 - 50.0,
                ));
            let inv = to_target.inverse().unwrap();
            let reach = layer_reach(pl, k, Some(inv), true, target);
            let mut drawn = 0usize;
            let (mut bx0, mut by0, mut bx1, mut by1) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
            // Off the target too, for the box of the whole picture.
            let (tw, th) = (i64::from(target.0), i64::from(target.1));
            for y in -400..th + 400 {
                for x in -400..tw + 400 {
                    for nearest in [false, true] {
                        if shader_touches((x, y), pl, k, inv, nearest) {
                            let on = x >= 0 && y >= 0 && x < tw && y < th;
                            assert!(
                                !on || contains(reach, (x, y)),
                                "case {case}: pixel ({x}, {y}) drawn outside {reach:?}"
                            );
                            drawn += usize::from(on);
                            (bx0, by0) = (bx0.min(x), by0.min(y));
                            (bx1, by1) = (bx1.max(x + 1), by1.max(y + 1));
                        }
                    }
                }
            }
            drawn_total += drawn;
            if drawn == 0 {
                continue;
            }
            let (bx0, by0, bx1, by1) = (bx0.max(0), by0.max(0), bx1.min(tw), by1.min(th));
            // Not much bigger than the box of what is drawn: at most about a texel (as large as
            // it shows on the target) and the rounding pixels on each side.
            if let Reach::Rect(x, y, w, h) = reach {
                let texel = (1.6 * s / k * 1.5).ceil() as i64 + 4;
                let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
                assert!(
                    bx0 - x <= texel
                        && by0 - y <= texel
                        && x + w - bx1 <= texel
                        && y + h - by1 <= texel,
                    "case {case}: {reach:?} for drawn box {bx0} {by0} {bx1} {by1}"
                );
            }
        }
        assert!(drawn_total > 0);
    }

    #[test]
    fn untransformed_pictures_reach_their_own_rectangle_cut_to_the_target() {
        let t = (100, 80);
        let pl = |x, y, w, h| Placement {
            origin: (x, y),
            size: (w, h),
        };
        assert_eq!(
            layer_reach(pl(10, 20, 30, 5), 1.0, None, false, t),
            Reach::Rect(10, 20, 30, 5)
        );
        assert_eq!(
            layer_reach(pl(-10, -20, 30, 25), 1.0, None, false, t),
            Reach::Rect(0, 0, 20, 5)
        );
        assert_eq!(
            layer_reach(pl(90, 70, 30, 25), 1.0, None, false, t),
            Reach::Rect(90, 70, 10, 10)
        );
        assert_eq!(
            layer_reach(pl(100, 0, 5, 5), 1.0, None, false, t),
            Reach::Nothing
        );
        assert_eq!(
            layer_reach(pl(-5, 0, 5, 5), 1.0, None, false, t),
            Reach::Nothing
        );
        assert_eq!(
            layer_reach(pl(0, 0, 0, 5), 1.0, None, false, t),
            Reach::Nothing
        );
        // A collapsed layer's far-away placement.
        assert_eq!(
            layer_reach(pl(i32::MAX / 2, 0, 50, 50), 1.0, None, false, t),
            Reach::Nothing
        );
        // A picture sampled through a transform that cannot be followed: everything.
        assert_eq!(
            layer_reach(pl(0, 0, 5, 5), 1.0, None, true, t),
            Reach::Rect(0, 0, 100, 80)
        );
        // Far off the target through a huge move: nothing, and no overflow.
        let far = Transform::translate(1.0e12, 3.0).inverse().unwrap();
        assert_eq!(
            layer_reach(pl(0, 0, 5, 5), 1.0, Some(far), true, t),
            Reach::Nothing
        );
    }
}
