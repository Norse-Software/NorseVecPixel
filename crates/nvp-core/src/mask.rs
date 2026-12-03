//! Layer masks: an 8-bit value per canvas pixel that scales the layer's opacity
//! (255 = fully visible, 0 = hidden). Sparse like everything else: a tile that does not exist
//! has the mask's `default` value, so "reveal all" and "hide all" masks cost no memory until
//! somebody paints on them.

use std::collections::HashMap;

use crate::pixels::{TILE_SIZE, TileKey};
use crate::selection::TiledMask;

#[derive(Clone, Debug)]
pub struct LayerMask {
    default: u8,
    data: TiledMask,
}

impl LayerMask {
    /// A mask that shows everything (until painted on).
    pub fn reveal_all(width: u32, height: u32) -> Self {
        Self {
            default: 255,
            data: TiledMask::new(width, height),
        }
    }

    /// A mask that hides everything (until painted on).
    pub fn hide_all(width: u32, height: u32) -> Self {
        Self {
            default: 0,
            data: TiledMask::new(width, height),
        }
    }

    /// Shows what is selected and hides the rest.
    pub fn from_selection(selection: &TiledMask) -> Self {
        Self {
            default: 0,
            data: selection.clone(),
        }
    }

    /// Gives the mask a new size (see `TiledMask::resize`); areas without tiles keep showing
    /// the mask's default.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.data.resize(width, height);
    }

    pub fn width(&self) -> u32 {
        self.data.width()
    }

    pub fn height(&self) -> u32 {
        self.data.height()
    }

    /// The value of every pixel in a tile that does not exist.
    pub fn default_value(&self) -> u8 {
        self.default
    }

    pub fn value(&self, x: u32, y: u32) -> u8 {
        if x >= self.width() || y >= self.height() {
            return self.default;
        }
        match self.data.tile((x / TILE_SIZE, y / TILE_SIZE)) {
            Some(t) => t[((y % TILE_SIZE) * TILE_SIZE + x % TILE_SIZE) as usize],
            None => self.default,
        }
    }

    pub fn tile(&self, key: TileKey) -> Option<&[u8]> {
        self.data.tile(key)
    }

    pub fn tile_version(&self, key: TileKey) -> Option<u64> {
        self.data.tile_version(key)
    }

    pub fn tiles(&self) -> impl Iterator<Item = (TileKey, &[u8])> {
        self.data.tiles()
    }

    pub fn tile_copy(&self, key: TileKey) -> Option<Box<[u8]>> {
        self.data.tile_copy(key)
    }

    /// Replaces (or removes, with `None`) a tile. Used by undo/redo.
    pub fn set_tile_data(&mut self, key: TileKey, data: Option<Box<[u8]>>) {
        self.data.set_tile_data(key, data);
    }

    /// Mutable values of a tile; a missing tile is created filled with the default.
    pub fn tile_for_edit(&mut self, key: TileKey) -> &mut [u8] {
        let fill = self.default;
        self.data.tile_mut(key, fill)
    }

    /// Visible <-> hidden.
    pub fn invert(&mut self) {
        let fill = self.default;
        let keys: Vec<_> = self.data.tiles().map(|(k, _)| k).collect();
        for key in keys {
            for v in self.data.tile_mut(key, fill).iter_mut() {
                *v = 255 - *v;
            }
        }
        self.default = 255 - self.default;
    }

    /// A copy `width` x `height` pixels big whose tile (tx, ty) is this mask's tile
    /// (tx - left, ty - top), with the same default (see `TiledImage::shifted_tiles`).
    pub fn shifted_tiles(&self, left: u32, top: u32, width: u32, height: u32) -> LayerMask {
        let mut data = TiledMask::new(width, height);
        let (cols, rows) = (width.div_ceil(TILE_SIZE), height.div_ceil(TILE_SIZE));
        for ((tx, ty), t) in self.data.tiles() {
            let (Some(nx), Some(ny)) = (tx.checked_add(left), ty.checked_add(top)) else {
                continue;
            };
            if nx < cols && ny < rows {
                data.set_tile_data((nx, ny), Some(t.to_vec().into_boxed_slice()));
            }
        }
        LayerMask {
            default: self.default,
            data,
        }
    }
}

/// Remembers the original content of the mask tiles a brush stroke touches, for undo.
/// Call `touch` BEFORE changing a tile.
pub struct MaskRecorder {
    layer: crate::LayerId,
    before: HashMap<TileKey, Option<Box<[u8]>>>,
}

impl MaskRecorder {
    pub fn new(layer: crate::LayerId) -> Self {
        Self {
            layer,
            before: HashMap::new(),
        }
    }

    pub fn layer(&self) -> crate::LayerId {
        self.layer
    }

    pub fn touch(&mut self, mask: &LayerMask, key: TileKey) {
        self.before
            .entry(key)
            .or_insert_with(|| mask.tile_copy(key));
    }

    /// Builds the undo record from the final mask. `None` if nothing was touched.
    pub fn finish(self, mask: &LayerMask) -> Option<crate::history::MaskStroke> {
        if self.before.is_empty() {
            return None;
        }
        let mut before: Vec<_> = self.before.into_iter().collect();
        before.sort_by_key(|(k, _)| *k);
        let after = before
            .iter()
            .map(|(k, _)| (*k, mask.tile_copy(*k)))
            .collect();
        Some(crate::history::MaskStroke::new(self.layer, before, after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_apply_to_missing_tiles_and_outside_the_image() {
        let reveal = LayerMask::reveal_all(600, 400);
        assert_eq!(reveal.value(10, 10), 255);
        assert_eq!(reveal.value(5000, 5000), 255);
        let hide = LayerMask::hide_all(600, 400);
        assert_eq!((hide.value(10, 10), hide.tile((0, 0)).is_none()), (0, true));
    }

    #[test]
    fn editing_a_missing_tile_starts_from_the_default() {
        let mut m = LayerMask::reveal_all(600, 400);
        m.tile_for_edit((1, 0))[5] = 7;
        assert_eq!(m.value(256 + 5, 0), 7);
        assert_eq!(
            m.value(256 + 6, 0),
            255,
            "rest of the tile keeps the default"
        );
        assert_eq!(m.value(10, 10), 255, "other tiles untouched");
    }

    #[test]
    fn from_selection_shows_only_the_selected_area() {
        let sel = TiledMask::rect(300, 300, 100, 100, 200, 200);
        let m = LayerMask::from_selection(&sel);
        assert_eq!(
            (m.value(150, 150), m.value(50, 50), m.value(250, 250)),
            (255, 0, 0)
        );
    }

    #[test]
    fn invert_flips_values_and_the_default() {
        let mut m = LayerMask::reveal_all(300, 300);
        m.tile_for_edit((0, 0))[0] = 0;
        m.invert();
        assert_eq!(m.default_value(), 0);
        assert_eq!(m.value(0, 0), 255);
        assert_eq!(m.value(1, 0), 0);
        assert_eq!(m.value(280, 280), 0, "missing tiles follow the new default");
        m.invert();
        assert_eq!(
            (m.value(0, 0), m.value(1, 0), m.default_value()),
            (0, 255, 255)
        );
    }
}
