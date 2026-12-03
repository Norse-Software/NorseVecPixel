//! Text on a path and text in a shape.
//!
//! DESIGN: a text keeps its own flattened copy of the outline it follows (`points`, in the text
//! box's coordinates, whose origin is the box's top-left corner), so the text still draws when
//! the shape layer is deleted, and `nvp-text` needs nothing but the `TextData`. `layer` remembers
//! which shape layer the copy came from, so the program can refresh the copy when that shape
//! moves or changes (a derived picture, not an undo step).

use crate::LayerId;

/// Most points of a stored outline.
pub const MAX_PATH_POINTS: usize = 4000;
/// Most polygons (and points in all of them) of a text shape.
pub const MAX_SHAPE_POLYGONS: usize = 32;
pub const MAX_SHAPE_POINTS: usize = 6000;
/// Coordinates beyond this are refused (a hostile file must not make a huge picture).
const LIMIT: f32 = 40_000.0;

/// Which side of the path the letters stand on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PathSide {
    /// The baseline lies on the path, the letters stand on top of it.
    #[default]
    Above,
    /// The letters hang below the path.
    Below,
}

/// Where along the path the text sits at `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PathAlign {
    /// The text starts at `start`.
    #[default]
    Start,
    /// The middle of the text is at `start`.
    Centre,
    /// The text ends at `start`.
    End,
}

impl PathSide {
    pub fn code(self) -> u8 {
        match self {
            PathSide::Above => 0,
            PathSide::Below => 1,
        }
    }
    pub fn from_code(c: u8) -> Self {
        if c == 1 {
            PathSide::Below
        } else {
            PathSide::Above
        }
    }
}

impl PathAlign {
    pub fn code(self) -> u8 {
        match self {
            PathAlign::Start => 0,
            PathAlign::Centre => 1,
            PathAlign::End => 2,
        }
    }
    pub fn from_code(c: u8) -> Self {
        match c {
            1 => PathAlign::Centre,
            2 => PathAlign::End,
            _ => PathAlign::Start,
        }
    }
}

/// The path a text runs along.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPathSpec {
    /// The shape layer the outline was copied from (may be gone).
    pub layer: Option<LayerId>,
    /// The outline, flattened, in the text box's coordinates.
    pub points: Vec<(f32, f32)>,
    /// The last point joins the first.
    pub closed: bool,
    /// Where the text starts, as a fraction of the path's length (0 = its beginning).
    pub start: f32,
    pub side: PathSide,
    pub align: PathAlign,
    /// Extra space after every letter on top of the text's own letter spacing, in pixels.
    pub spacing: f32,
    /// Run along the path backwards.
    pub flip: bool,
}

impl Default for TextPathSpec {
    fn default() -> Self {
        Self {
            layer: None,
            points: Vec::new(),
            closed: false,
            start: 0.0,
            side: PathSide::Above,
            align: PathAlign::Start,
            spacing: 0.0,
            flip: false,
        }
    }
}

impl TextPathSpec {
    /// Brings every value into range. Returns false when the path is unusable (fewer than two
    /// distinct points); the caller then drops the whole spec.
    pub fn sanitize(&mut self) -> bool {
        self.points.retain(|p| {
            p.0.is_finite() && p.1.is_finite() && p.0.abs() < LIMIT && p.1.abs() < LIMIT
        });
        self.points.truncate(MAX_PATH_POINTS);
        self.points.dedup();
        if self.points.len() < 2 {
            return false;
        }
        self.start = if self.start.is_finite() {
            self.start.clamp(-1.0, 2.0)
        } else {
            0.0
        };
        self.spacing = if self.spacing.is_finite() {
            self.spacing.clamp(-50.0, 500.0)
        } else {
            0.0
        };
        true
    }
}

/// A region text is poured into (text in a shape): polygons in the frame's coordinates (the
/// frame's top-left corner is (0, 0)), filled with the even-odd rule so holes work.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TextShape {
    /// The shape layer the copy came from (may be gone).
    pub layer: Option<LayerId>,
    pub polygons: Vec<Vec<(f32, f32)>>,
}

impl TextShape {
    /// Brings every value into range. Returns false when nothing usable is left.
    pub fn sanitize(&mut self) -> bool {
        self.polygons.truncate(MAX_SHAPE_POLYGONS);
        let mut budget = MAX_SHAPE_POINTS;
        for p in &mut self.polygons {
            p.retain(|v| {
                v.0.is_finite() && v.1.is_finite() && v.0.abs() < LIMIT && v.1.abs() < LIMIT
            });
            p.truncate(budget);
            budget -= p.len();
        }
        self.polygons.retain(|p| p.len() >= 3);
        !self.polygons.is_empty()
    }

    /// The horizontal stretches inside the shape at height `y`, left to right.
    pub fn spans_at(&self, y: f32) -> Vec<(f32, f32)> {
        let mut xs: Vec<f32> = Vec::new();
        for poly in &self.polygons {
            let n = poly.len();
            for i in 0..n {
                let (a, b) = (poly[i], poly[(i + 1) % n]);
                // Half-open rule so a vertex exactly at `y` is counted once.
                if (a.1 <= y) != (b.1 <= y) {
                    let t = (y - a.1) / (b.1 - a.1);
                    xs.push(a.0 + t * (b.0 - a.0));
                }
            }
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        xs.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).collect()
    }

    /// The box around all the polygons: (x0, y0, x1, y1).
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let mut it = self.polygons.iter().flatten();
        let first = it.next()?;
        let mut b = (first.0, first.1, first.0, first.1);
        for p in it {
            b = (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1));
        }
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> TextShape {
        TextShape {
            layer: None,
            polygons: vec![vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]],
        }
    }

    #[test]
    fn spans_cross_the_shape() {
        let s = square();
        assert_eq!(s.spans_at(5.0), vec![(0.0, 10.0)]);
        assert!(s.spans_at(11.0).is_empty());
        assert!(s.spans_at(-1.0).is_empty());
    }

    #[test]
    fn a_hole_splits_the_span() {
        let mut s = square();
        s.polygons
            .push(vec![(4.0, 4.0), (6.0, 4.0), (6.0, 6.0), (4.0, 6.0)]);
        assert_eq!(s.spans_at(5.0), vec![(0.0, 4.0), (6.0, 10.0)]);
    }

    #[test]
    fn hostile_values_are_removed() {
        let mut s = TextShape {
            layer: None,
            polygons: vec![
                vec![(f32::NAN, 0.0), (1.0, 1.0), (2.0, 2.0)],
                vec![(0.0, 0.0), (1e30, 1.0), (2.0, 2.0)],
            ],
        };
        assert!(!s.sanitize());
        let mut p = TextPathSpec {
            points: vec![(0.0, 0.0), (f32::INFINITY, 1.0)],
            start: f32::NAN,
            ..TextPathSpec::default()
        };
        assert!(!p.sanitize());
        let mut p = TextPathSpec {
            points: vec![(0.0, 0.0), (5.0, 0.0)],
            start: f32::NAN,
            spacing: 1e9,
            ..TextPathSpec::default()
        };
        assert!(p.sanitize());
        assert_eq!(p.start, 0.0);
        assert_eq!(p.spacing, 500.0);
    }
}
