//! Text frames. A text layer is a FRAME: a pixel layer whose pixels are the text, plus a
//! `FrameData` record that says how the text is fitted into the layer, and a story (the text
//! itself, see `Document::stories`) that the frame shows. Frames that grow with their text
//! (`auto_size`) are what used to be plain text layers; a fixed frame has a size, insets and a
//! vertical alignment, and text that does not fit is not drawn (it overflows).

/// Where the text sits in a fixed frame when it does not fill it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Top,
    Centre,
    Bottom,
    /// The space left over is spread between the paragraphs.
    Justify,
}

/// Smallest and largest side of a fixed frame, in pixels.
pub const MIN_FRAME: f32 = 8.0;
pub const MAX_FRAME: f32 = 20_000.0;
/// Most columns a frame can have.
pub const MAX_COLUMNS: u8 = 8;

/// How a text layer is a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameData {
    /// The story shown (set by the document; whatever is given is replaced).
    pub story: u32,
    /// The frame is as big as its text (the text's own `box_width` decides the wrapping).
    pub auto_size: bool,
    /// The size of a fixed frame (not used while `auto_size`).
    pub width: f32,
    pub height: f32,
    /// Space between the frame's edge and its text: left, top, right, bottom (fixed frames).
    pub insets: [f32; 4],
    pub v_align: VAlign,
    /// Columns the text flows through, left to right (fixed frames; 1..=`MAX_COLUMNS`).
    pub columns: u8,
    /// Space between two columns.
    pub gutter: f32,
    /// Place in the chain of frames that show the same story (the text flows from the lowest
    /// number to the highest; equal numbers go by layer id).
    pub seq: u32,
    /// Lines of paragraphs that snap to the grid sit on this grid (fixed frames).
    pub baseline_grid: Option<crate::typeset::BaselineGrid>,
    /// Where other layers that text wraps around are, in this frame's own coordinates (the
    /// frame's top-left corner is (0, 0)). Not stored: the document works it out when a frame
    /// is laid out (`Document::chain_frames`).
    pub obstacles: Vec<crate::Rect>,
    /// The text is poured into this shape instead of the whole box (polygons in the frame's
    /// own coordinates); text outside it is not drawn.
    pub shape: Option<crate::textpath::TextShape>,
}

impl Default for FrameData {
    fn default() -> Self {
        Self {
            story: 0,
            auto_size: true,
            width: 400.0,
            height: 300.0,
            insets: [0.0; 4],
            v_align: VAlign::Top,
            columns: 1,
            gutter: 24.0,
            seq: 0,
            baseline_grid: None,
            obstacles: Vec::new(),
            shape: None,
        }
    }
}

impl FrameData {
    /// A fixed frame of the given size.
    pub fn fixed(width: f32, height: f32) -> Self {
        let mut f = Self {
            auto_size: false,
            width,
            height,
            ..Self::default()
        };
        f.sanitize();
        f
    }

    /// Brings every value into range, so a file or a field can never make a frame the renderer
    /// cannot handle.
    pub fn sanitize(&mut self) {
        let tame = |v: f32, lo: f32, hi: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        self.obstacles.truncate(64);
        self.baseline_grid = self.baseline_grid.map(crate::typeset::BaselineGrid::tamed);
        if self.shape.as_mut().is_some_and(|s| !s.sanitize()) {
            self.shape = None;
        }
        self.columns = self.columns.clamp(1, MAX_COLUMNS);
        self.gutter = tame(self.gutter, 0.0, 2000.0, 24.0);
        self.width = tame(self.width, MIN_FRAME, MAX_FRAME, 400.0);
        self.height = tame(self.height, MIN_FRAME, MAX_FRAME, 300.0);
        for i in &mut self.insets {
            *i = tame(*i, 0.0, 2000.0, 0.0);
        }
        // The text area keeps at least a pixel.
        let room = |size: f32, a: &mut f32, b: &mut f32| {
            let over = *a + *b - (size - 1.0);
            if over > 0.0 {
                let take = over / 2.0;
                *a = (*a - take).max(0.0);
                *b = (*b - take).max(0.0);
            }
        };
        let (w, h) = (self.width, self.height);
        let [l, t, r, b] = &mut self.insets;
        room(w, l, r);
        room(h, t, b);
    }

    /// The size of the area the text is laid out in.
    pub fn inner(&self) -> (f32, f32) {
        (
            (self.width - self.insets[0] - self.insets[2]).max(1.0),
            (self.height - self.insets[1] - self.insets[3]).max(1.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_tamed_and_keep_room_for_text() {
        let mut f = FrameData {
            width: f32::NAN,
            height: 1.0e9,
            insets: [f32::NAN, -4.0, 1.0e9, 5.0],
            ..FrameData::default()
        };
        f.sanitize();
        assert_eq!((f.width, f.height), (400.0, MAX_FRAME));
        assert_eq!(f.insets[0], 0.0);
        assert_eq!(f.insets[1], 0.0);
        let (iw, ih) = f.inner();
        assert!(iw >= 1.0 && ih >= 1.0);
        let mut small = FrameData::fixed(20.0, 20.0);
        small.insets = [30.0, 0.0, 30.0, 0.0];
        small.sanitize();
        assert!(small.inner().0 >= 1.0);
        assert!(FrameData::default().auto_size && !FrameData::fixed(50.0, 50.0).auto_size);
    }
}
