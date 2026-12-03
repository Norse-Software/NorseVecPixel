//! Selections: a sparse, tiled 8-bit mask (255 = fully selected, 0 = not selected).
//! A missing tile is fully unselected. "No selection at all" is `None` at the document level
//! and means "everything is editable", which is different from an empty mask.

use std::collections::HashMap;

use crate::pixels::{TILE_SIZE, TileKey};

const TILE_LEN: usize = (TILE_SIZE * TILE_SIZE) as usize;

static NEXT_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// One 256x256 block of mask values. Like pixel tiles, every change gives it a new, globally
/// unique version so the GPU side can tell what to re-upload.
#[derive(Clone, Debug)]
struct MaskTile {
    data: Box<[u8]>,
    version: u64,
}

impl MaskTile {
    fn filled(value: u8) -> Self {
        Self {
            data: vec![value; TILE_LEN].into_boxed_slice(),
            version: NEXT_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    fn data_mut(&mut self) -> &mut [u8] {
        self.version = NEXT_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        &mut self.data
    }
}

/// How a new selection combines with the existing one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectOp {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

#[derive(Clone, Debug, Default)]
pub struct TiledMask {
    width: u32,
    height: u32,
    tiles: HashMap<TileKey, MaskTile>,
}

impl TiledMask {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            tiles: HashMap::new(),
        }
    }

    /// Everything selected.
    pub fn all(width: u32, height: u32) -> Self {
        let mut m = Self::new(width, height);
        m.fill_rect(0, 0, width, height, 255);
        m
    }

    /// Axis-aligned rectangle covering pixels `x0..x1` x `y0..y1` (clipped to the image).
    pub fn rect(width: u32, height: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> Self {
        let mut m = Self::new(width, height);
        m.fill_rect(x0, y0, x1, y1, 255);
        m
    }

    /// Ellipse inscribed in the box `x0..x1` x `y0..y1` (image pixels, may be fractional),
    /// with a one-pixel anti-aliased rim.
    pub fn ellipse(width: u32, height: u32, x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        let mut m = Self::new(width, height);
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (rx, ry) = (((x1 - x0) / 2.0).abs(), ((y1 - y0) / 2.0).abs());
        if rx < 0.5 || ry < 0.5 {
            return m;
        }
        let px0 = (cx - rx - 1.0).floor().max(0.0) as u32;
        let py0 = (cy - ry - 1.0).floor().max(0.0) as u32;
        let px1 = ((cx + rx + 1.0).ceil().max(0.0) as u32).min(width);
        let py1 = ((cy + ry + 1.0).ceil().max(0.0) as u32).min(height);
        let rim = rx.min(ry);
        for y in py0..py1 {
            for x in px0..px1 {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let dy = (y as f32 + 0.5 - cy) / ry;
                let d = dx.hypot(dy);
                let cov = (0.5 - (d - 1.0) * rim).clamp(0.0, 1.0);
                if cov > 0.0 {
                    m.set(x, y, (cov * 255.0).round() as u8);
                }
            }
        }
        m
    }

    /// A mask of `width` x `height` pixels whose pixel (x, y) is this mask's pixel
    /// (x + dx, y + dy); what lies outside this mask is 0.
    pub fn shifted(&self, dx: i32, dy: i32, width: u32, height: u32) -> TiledMask {
        let mut out = TiledMask::new(width, height);
        for ((tx, ty), t) in &self.tiles {
            let (ox, oy) = ((tx * TILE_SIZE) as i64, (ty * TILE_SIZE) as i64);
            for j in 0..TILE_SIZE as usize {
                for i in 0..TILE_SIZE as usize {
                    let v = t.data[j * TILE_SIZE as usize + i];
                    if v == 0 {
                        continue;
                    }
                    let (x, y) = (ox + i as i64 - i64::from(dx), oy + j as i64 - i64::from(dy));
                    if x >= 0 && y >= 0 {
                        out.set(x as u32, y as u32, v);
                    }
                }
            }
        }
        out
    }

    /// Gives the mask a new size. Growing only adds empty room; shrinking drops the tiles that
    /// lie completely outside.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        let (cols, rows) = (width.div_ceil(TILE_SIZE), height.div_ceil(TILE_SIZE));
        self.tiles.retain(|&(tx, ty), _| tx < cols && ty < rows);
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn get(&self, x: u32, y: u32) -> u8 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        self.tiles
            .get(&(x / TILE_SIZE, y / TILE_SIZE))
            .map_or(0, |t| {
                t.data[((y % TILE_SIZE) * TILE_SIZE + x % TILE_SIZE) as usize]
            })
    }

    /// Sets a pixel; ignored outside the image. Setting 0 in an absent tile creates nothing.
    pub fn set(&mut self, x: u32, y: u32, value: u8) {
        if x >= self.width || y >= self.height {
            return;
        }
        let key = (x / TILE_SIZE, y / TILE_SIZE);
        if value == 0 && !self.tiles.contains_key(&key) {
            return;
        }
        let tile = self.tiles.entry(key).or_insert_with(|| MaskTile::filled(0));
        tile.data_mut()[((y % TILE_SIZE) * TILE_SIZE + x % TILE_SIZE) as usize] = value;
    }

    pub fn tile(&self, key: TileKey) -> Option<&[u8]> {
        self.tiles.get(&key).map(|t| &t.data[..])
    }

    /// Version of a tile; changes whenever its content changes.
    pub fn tile_version(&self, key: TileKey) -> Option<u64> {
        self.tiles.get(&key).map(|t| t.version)
    }

    /// A copy of a tile's values (for undo).
    pub fn tile_copy(&self, key: TileKey) -> Option<Box<[u8]>> {
        self.tiles.get(&key).map(|t| t.data.clone())
    }

    /// Replaces (or removes, with `None`) a tile; `data` must have `TILE_SIZE`² values.
    pub fn set_tile_data(&mut self, key: TileKey, data: Option<Box<[u8]>>) {
        match data {
            Some(d) if d.len() == TILE_LEN => {
                let mut tile = MaskTile::filled(0);
                tile.data = d;
                self.tiles.insert(key, tile);
            }
            _ => {
                self.tiles.remove(&key);
            }
        }
    }

    /// Mutable access to a tile, created filled with `fill` if absent.
    pub fn tile_mut(&mut self, key: TileKey, fill: u8) -> &mut [u8] {
        self.tiles
            .entry(key)
            .or_insert_with(|| MaskTile::filled(fill))
            .data_mut()
    }

    pub fn tiles(&self) -> impl Iterator<Item = (TileKey, &[u8])> {
        self.tiles.iter().map(|(k, t)| (*k, &t.data[..]))
    }

    pub fn fill_rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, value: u8) {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        for y in y0..y1 {
            for x in x0..x1 {
                self.set(x, y, value);
            }
        }
    }

    /// Bounding box of the non-zero pixels as `(x0, y0, x1, y1)`, end exclusive.
    pub fn bounds(&self) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for (&(tx, ty), tile) in &self.tiles {
            for ly in 0..TILE_SIZE {
                for lx in 0..TILE_SIZE {
                    if tile.data[(ly * TILE_SIZE + lx) as usize] == 0 {
                        continue;
                    }
                    let (x, y) = (tx * TILE_SIZE + lx, ty * TILE_SIZE + ly);
                    if x >= self.width || y >= self.height {
                        continue;
                    }
                    b = Some(match b {
                        None => (x, y, x + 1, y + 1),
                        Some((a, bb, c, d)) => (a.min(x), bb.min(y), c.max(x + 1), d.max(y + 1)),
                    });
                }
            }
        }
        b
    }

    pub fn is_empty(&self) -> bool {
        self.bounds().is_none()
    }

    /// Selected <-> unselected.
    pub fn invert(&mut self) {
        let (cols, rows) = (
            self.width.div_ceil(TILE_SIZE),
            self.height.div_ceil(TILE_SIZE),
        );
        for ty in 0..rows {
            for tx in 0..cols {
                let tile = self
                    .tiles
                    .entry((tx, ty))
                    .or_insert_with(|| MaskTile::filled(0));
                for v in tile.data_mut().iter_mut() {
                    *v = 255 - *v;
                }
            }
        }
    }

    /// Combines `other` into `self` according to `op`.
    pub fn combine(&mut self, other: &TiledMask, op: SelectOp) {
        match op {
            SelectOp::Replace => *self = other.clone(),
            SelectOp::Add => {
                for (&key, src) in &other.tiles {
                    let dst = self.tiles.entry(key).or_insert_with(|| MaskTile::filled(0));
                    for (d, s) in dst.data_mut().iter_mut().zip(src.data.iter()) {
                        *d = (*d).max(*s);
                    }
                }
            }
            SelectOp::Subtract => {
                for (key, dst) in self.tiles.iter_mut() {
                    if let Some(src) = other.tiles.get(key) {
                        for (d, s) in dst.data_mut().iter_mut().zip(src.data.iter()) {
                            *d = ((*d as u32 * (255 - *s as u32) + 127) / 255) as u8;
                        }
                    }
                }
            }
            SelectOp::Intersect => {
                self.tiles.retain(|key, dst| match other.tiles.get(key) {
                    Some(src) => {
                        for (d, s) in dst.data_mut().iter_mut().zip(src.data.iter()) {
                            *d = ((*d as u32 * *s as u32 + 127) / 255) as u8;
                        }
                        true
                    }
                    None => false,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_bounds_and_edges() {
        let m = TiledMask::rect(600, 400, 10, 20, 300, 100);
        assert_eq!(m.bounds(), Some((10, 20, 300, 100)));
        assert_eq!(m.get(10, 20), 255);
        assert_eq!(m.get(299, 99), 255);
        assert_eq!(m.get(300, 99), 0);
        assert_eq!(m.get(9, 20), 0);
        assert_eq!(m.get(1000, 1000), 0);
    }

    #[test]
    fn ellipse_is_round_and_antialiased() {
        let m = TiledMask::ellipse(200, 200, 50.0, 50.0, 150.0, 150.0);
        assert_eq!(m.get(100, 100), 255);
        assert_eq!(m.get(52, 100), 255);
        assert_eq!(m.get(51, 51), 0, "bounding-box corner is outside");
        let rim = m.get(50, 100);
        assert!(rim > 0 && rim < 255, "rim pixel is partial: {rim}");
        assert!(TiledMask::ellipse(10, 10, 5.0, 5.0, 5.2, 5.2).is_empty());
    }

    #[test]
    fn combine_operations() {
        let a = TiledMask::rect(100, 100, 0, 0, 60, 60);
        let b = TiledMask::rect(100, 100, 40, 40, 100, 100);

        let mut add = a.clone();
        add.combine(&b, SelectOp::Add);
        assert_eq!(
            (add.get(10, 10), add.get(90, 90), add.get(70, 10)),
            (255, 255, 0)
        );

        let mut sub = a.clone();
        sub.combine(&b, SelectOp::Subtract);
        assert_eq!((sub.get(10, 10), sub.get(50, 50)), (255, 0));

        let mut int = a.clone();
        int.combine(&b, SelectOp::Intersect);
        assert_eq!(int.bounds(), Some((40, 40, 60, 60)));

        let mut rep = a.clone();
        rep.combine(&b, SelectOp::Replace);
        assert_eq!(rep.get(10, 10), 0);
        assert_eq!(rep.get(90, 90), 255);
    }

    #[test]
    fn invert_swaps_selected_and_unselected_within_the_image() {
        let mut m = TiledMask::rect(300, 300, 0, 0, 100, 100);
        m.invert();
        assert_eq!(m.get(50, 50), 0);
        assert_eq!(m.get(150, 150), 255);
        assert_eq!(m.get(299, 299), 255);
        assert_eq!(
            m.bounds().map(|b| (b.2, b.3)),
            Some((300, 300)),
            "nothing leaks past the image"
        );
        m.invert();
        assert_eq!(m.bounds(), Some((0, 0, 100, 100)));
    }

    #[test]
    fn tile_versions_change_on_every_edit_and_survive_clones() {
        let mut m = TiledMask::new(300, 300);
        assert_eq!(m.tile_version((0, 0)), None);
        m.set(1, 1, 200);
        let v1 = m.tile_version((0, 0)).unwrap();
        let copy = m.clone();
        m.set(2, 2, 100);
        assert_ne!(Some(v1), m.tile_version((0, 0)));
        assert_eq!(Some(v1), copy.tile_version((0, 0)));
        let saved = m.tile_copy((0, 0)).unwrap();
        m.tile_mut((0, 0), 0)[0] = 9;
        m.set_tile_data((0, 0), Some(saved));
        assert_eq!(m.get(0, 0), 0);
        assert_eq!(m.get(2, 2), 100);
        m.set_tile_data((0, 0), None);
        assert!(m.tile((0, 0)).is_none());
    }

    #[test]
    fn all_selects_every_pixel() {
        let m = TiledMask::all(257, 3);
        assert_eq!(m.get(256, 2), 255);
        assert_eq!(m.bounds(), Some((0, 0, 257, 3)));
    }
}
