//! Extra channels: named 8-bit masks kept with the document (saved selections, "alpha
//! channels"), and spot channels, which also have an ink colour and a solidity. A channel has the
//! size of the canvas. Channels are made from selections, from the colour of the picture or of
//! a layer, and from other channels (`calculate`); a channel can be loaded back as the selection.

use std::sync::Arc;

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::pixels::TILE_SIZE;
use crate::selection::TiledMask;

/// Most channels a document may hold.
pub const MAX_CHANNELS: usize = 56;

/// The ink of a spot channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// Colour shown for the ink (sRGB).
    pub color: [u8; 3],
    /// How opaque the ink is shown, 0..=100.
    pub solidity: u8,
}

#[derive(Clone, Debug)]
pub struct Channel {
    /// Never reused within a document.
    pub id: u32,
    pub name: String,
    /// `Some`: a spot channel.
    pub spot: Option<Spot>,
    /// Shared, so copies of the list (history, snapshots) are cheap.
    pub mask: Arc<TiledMask>,
}

impl PartialEq for Channel {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
            && self.name == o.name
            && self.spot == o.spot
            && Arc::ptr_eq(&self.mask, &o.mask)
    }
}

pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect::<String>()
        .trim()
        .to_string();
    if s.is_empty() { "Channel".into() } else { s }
}

/// How two channels are combined by `calculate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcOp {
    Multiply,
    Screen,
    Add,
    Subtract,
    Difference,
    Darken,
    Lighten,
}

impl CalcOp {
    pub const ALL: [CalcOp; 7] = [
        CalcOp::Multiply,
        CalcOp::Screen,
        CalcOp::Add,
        CalcOp::Subtract,
        CalcOp::Difference,
        CalcOp::Darken,
        CalcOp::Lighten,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CalcOp::Multiply => "Multiply",
            CalcOp::Screen => "Screen",
            CalcOp::Add => "Add",
            CalcOp::Subtract => "Subtract",
            CalcOp::Difference => "Difference",
            CalcOp::Darken => "Darken",
            CalcOp::Lighten => "Lighten",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            CalcOp::Multiply => "multiply",
            CalcOp::Screen => "screen",
            CalcOp::Add => "add",
            CalcOp::Subtract => "subtract",
            CalcOp::Difference => "difference",
            CalcOp::Darken => "darken",
            CalcOp::Lighten => "lighten",
        }
    }

    pub fn from_code(c: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.code() == c)
    }

    /// The value for two values 0..=255.
    pub fn apply(self, a: u8, b: u8) -> u8 {
        let (x, y) = (u32::from(a), u32::from(b));
        let v = match self {
            CalcOp::Multiply => (x * y + 127) / 255,
            CalcOp::Screen => 255 - ((255 - x) * (255 - y) + 127) / 255,
            CalcOp::Add => (x + y).min(255),
            CalcOp::Subtract => x.saturating_sub(y),
            CalcOp::Difference => x.abs_diff(y),
            CalcOp::Darken => x.min(y),
            CalcOp::Lighten => x.max(y),
        };
        v as u8
    }
}

/// `a` and `b` (each optionally inverted) combined with `op`; both have the size of `a`.
pub fn calculate(
    a: &TiledMask,
    invert_a: bool,
    b: &TiledMask,
    invert_b: bool,
    op: CalcOp,
) -> TiledMask {
    let (w, h) = (a.width(), a.height());
    let mut out = TiledMask::new(w, h);
    let flip = |v: u8, inv: bool| if inv { 255 - v } else { v };
    for ty in 0..h.div_ceil(TILE_SIZE) {
        for tx in 0..w.div_ceil(TILE_SIZE) {
            let (ta, tb) = (a.tile((tx, ty)), b.tile((tx, ty)));
            // Two empty tiles stay empty unless an inversion or the operation fills them.
            let (da, db) = (flip(0, invert_a), flip(0, invert_b));
            if ta.is_none() && tb.is_none() && op.apply(da, db) == 0 {
                continue;
            }
            let mut tile = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize];
            let mut any = false;
            for (i, t) in tile.iter_mut().enumerate() {
                let va = flip(ta.map_or(0, |s| s[i]), invert_a);
                let vb = flip(tb.map_or(0, |s| s[i]), invert_b);
                *t = op.apply(va, vb);
                any |= *t != 0;
            }
            if any {
                out.set_tile_data((tx, ty), Some(tile.into_boxed_slice()));
            }
        }
    }
    // Pixels outside the canvas in edge tiles are never read, so they need no care.
    out
}

impl Document {
    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }

    pub fn channel(&self, id: u32) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// An id for a new channel.
    pub fn next_channel_id(&self) -> u32 {
        self.channels
            .iter()
            .map(|c| c.id)
            .max()
            .map_or(1, |m| m + 1)
    }

    /// Replaces the channels (names cleaned, a limit kept, masks resized to the canvas, ids
    /// unique) and returns the old list.
    /// Brings every channel to the current canvas size after the canvas changed: the channel
    /// picture moves by (`dx`, `dy`) like the cropped picture does (a crop box starting at
    /// (x0, y0) of the old canvas moves it by (x0, y0)). Returns the old list.
    pub fn reframe_channels(&mut self, dx: i32, dy: i32) -> Vec<Channel> {
        let (w, h) = self.canvas_size();
        let new: Vec<Channel> = self
            .channels
            .iter()
            .map(|c| {
                let mut c = c.clone();
                if (dx, dy) != (0, 0) {
                    c.mask = Arc::new(c.mask.shifted(dx, dy, w, h));
                }
                c
            })
            .collect();
        self.set_channels(new)
    }

    pub fn set_channels(&mut self, channels: Vec<Channel>) -> Vec<Channel> {
        self.revision += 1;
        let (w, h) = self.canvas_size();
        let mut out: Vec<Channel> = Vec::new();
        for c in channels.into_iter().take(MAX_CHANNELS) {
            if out.iter().any(|o| o.id == c.id) {
                continue;
            }
            let mut c = c;
            c.name = clean_name(&c.name);
            if let Some(s) = &mut c.spot {
                s.solidity = s.solidity.min(100);
            }
            if c.mask.width() != w || c.mask.height() != h {
                let mut m = (*c.mask).clone();
                m.resize(w, h);
                c.mask = Arc::new(m);
            }
            out.push(c);
        }
        std::mem::replace(&mut self.channels, out)
    }
}

/// Replaces the list of channels (adding, changing or deleting one is one swap).
pub struct SetChannels {
    label: &'static str,
    new: Option<Vec<Channel>>,
    old: Option<Vec<Channel>>,
}

impl SetChannels {
    pub fn new(label: &'static str, channels: Vec<Channel>) -> Self {
        Self {
            label,
            new: Some(channels),
            old: None,
        }
    }
}

impl Command for SetChannels {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_channels(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        self.new = Some(doc.set_channels(old));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: u32, x1: u32) -> TiledMask {
        TiledMask::rect(300, 300, x0, 0, x1, 300)
    }

    #[test]
    fn calculations_combine_values_and_inversions() {
        let a = rect(0, 200);
        let b = rect(100, 300);
        let m = calculate(&a, false, &b, false, CalcOp::Multiply);
        assert_eq!((m.get(50, 5), m.get(150, 5), m.get(250, 5)), (0, 255, 0));
        let s = calculate(&a, false, &b, false, CalcOp::Subtract);
        assert_eq!((s.get(50, 5), s.get(150, 5), s.get(250, 5)), (255, 0, 0));
        let d = calculate(&a, false, &b, false, CalcOp::Difference);
        assert_eq!((d.get(50, 5), d.get(150, 5), d.get(250, 5)), (255, 0, 255));
        // Inverting an empty channel fills the canvas, including tiles that hold nothing.
        let empty = TiledMask::new(300, 300);
        let all = calculate(&empty, true, &empty, false, CalcOp::Lighten);
        assert_eq!((all.get(0, 0), all.get(299, 299)), (255, 255));
        let none = calculate(&empty, false, &empty, false, CalcOp::Add);
        assert!(none.is_empty());
        assert_eq!(CalcOp::Screen.apply(128, 128), 192);
    }

    #[test]
    fn channels_are_cleaned_and_undone() {
        let mut d = Document::new(300, 300, 72.0);
        let ch = |id, name: &str, w| Channel {
            id,
            name: name.into(),
            spot: Some(Spot {
                color: [1, 2, 3],
                solidity: 250,
            }),
            mask: Arc::new(TiledMask::new(w, 100)),
        };
        let mut cmd = SetChannels::new("Add channel", vec![ch(1, "\u{0}", 50), ch(1, "dup", 300)]);
        cmd.apply(&mut d).unwrap();
        assert_eq!(d.channels().len(), 1);
        assert_eq!(d.channels()[0].name, "Channel");
        assert_eq!(d.channels()[0].spot.unwrap().solidity, 100);
        assert_eq!(d.channels()[0].mask.width(), 300, "resized to the canvas");
        assert_eq!(d.next_channel_id(), 2);
        cmd.revert(&mut d).unwrap();
        assert!(d.channels().is_empty());
    }

    #[test]
    fn channels_follow_a_crop_and_a_grown_canvas() {
        use crate::history::{CropCanvas, GrowCanvas};
        let mut d = Document::new(300, 300, 72.0);
        let ch = Channel {
            id: 1,
            name: "c".into(),
            spot: None,
            mask: Arc::new(TiledMask::rect(300, 300, 100, 120, 200, 220)),
        };
        SetChannels::new("Add", vec![ch]).apply(&mut d).unwrap();
        // Crop to the box (50, 60) .. (250, 260): the channel moves by the box origin.
        let mut crop = CropCanvas::new((200, 200), Vec::new()).with_origin(50, 60);
        crop.apply(&mut d).unwrap();
        let m = &d.channels()[0].mask;
        assert_eq!((m.width(), m.height()), (200, 200));
        assert_eq!(m.bounds(), Some((50, 60, 150, 160)));
        assert_eq!(
            (m.get(50, 60), m.get(49, 60), m.get(149, 159)),
            (255, 0, 255)
        );
        crop.revert(&mut d).unwrap();
        let m = &d.channels()[0].mask;
        assert_eq!((m.width(), m.height()), (300, 300));
        assert_eq!(m.bounds(), Some((100, 120, 200, 220)));
        // A crop that cuts the channel in half keeps the half that stays.
        let mut cut = CropCanvas::new((60, 300), Vec::new()).with_origin(150, 0);
        cut.apply(&mut d).unwrap();
        assert_eq!(d.channels()[0].mask.bounds(), Some((0, 120, 50, 220)));
        cut.revert(&mut d).unwrap();
        // Growing: same place, more room, and undo.
        let mut grow = GrowCanvas::new((400, 350));
        grow.apply(&mut d).unwrap();
        let m = &d.channels()[0].mask;
        assert_eq!((m.width(), m.height()), (400, 350));
        assert_eq!(m.bounds(), Some((100, 120, 200, 220)));
        grow.revert(&mut d).unwrap();
        assert_eq!(d.channels()[0].mask.width(), 300);
    }
}
