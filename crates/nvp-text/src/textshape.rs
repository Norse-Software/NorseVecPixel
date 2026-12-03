//! Text in a shape: a frame whose text area is the inside of a closed shape.
//!
//! The line breaker already knows how to keep lines out of boxes (text wrap, `Wrap` in
//! `layout.rs`). Here the same machinery is used the other way round: the part of the frame
//! that lies OUTSIDE the shape is cut into thin horizontal bands, each band becomes an obstacle
//! per stretch of outside, and the free gap a line finds is the inside of the shape at the
//! line's height.

use nvp_core::{FrameData, Rect};

/// Most obstacles one shape may add.
const MAX_RECTS: usize = 3000;

/// The obstacle boxes (frame coordinates) that cover everything of a `width` x `height` box
/// outside `shape`, sliced into bands of about `step` pixels.
pub(crate) fn outside_rects(
    shape: &nvp_core::TextShape,
    width: f32,
    height: f32,
    step: f32,
) -> Vec<Rect> {
    let mut step = step.max(1.0);
    // Few enough bands that the rectangle count stays bounded.
    let spans_max = shape.polygons.iter().map(Vec::len).sum::<usize>().max(2) as f32;
    let bands_fit = (MAX_RECTS as f32 / (spans_max / 2.0 + 1.0)).max(4.0);
    if height / step > bands_fit {
        step = height / bands_fit;
    }
    let mut out = Vec::new();
    let mut y = 0.0f32;
    while y < height {
        let y1 = (y + step).min(height);
        // The inside of the whole band: what is inside at both edges and in the middle.
        let mut inside = shape.spans_at(y + 0.01);
        for probe in [(y + y1) * 0.5, y1 - 0.01] {
            inside = intersect(&inside, &shape.spans_at(probe));
        }
        let mut x = 0.0f32;
        for (a, b) in inside {
            let (a, b) = (a.clamp(0.0, width), b.clamp(0.0, width));
            if a > x {
                out.push(Rect {
                    x0: x,
                    y0: y,
                    x1: a,
                    y1,
                });
            }
            x = x.max(b);
        }
        if x < width {
            out.push(Rect {
                x0: x,
                y0: y,
                x1: width,
                y1,
            });
        }
        y = y1;
    }
    out
}

fn intersect(a: &[(f32, f32)], b: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for &(a0, a1) in a {
        for &(b0, b1) in b {
            let (lo, hi) = (a0.max(b0), a1.min(b1));
            if hi > lo {
                out.push((lo, hi));
            }
        }
    }
    out.sort_by(|p, q| p.0.total_cmp(&q.0));
    out
}

/// Copies of `frames` in which every frame that has a shape also has the outside of it as
/// obstacles; `None` when no frame has a shape.
pub(crate) fn with_obstacles(frames: &[&FrameData], line_h: f32) -> Option<Vec<FrameData>> {
    if !frames.iter().any(|f| f.shape.is_some() && !f.auto_size) {
        return None;
    }
    Some(
        frames
            .iter()
            .map(|f| {
                let mut f = (*f).clone();
                if let (Some(shape), false) = (&f.shape, f.auto_size) {
                    let rects = outside_rects(shape, f.width, f.height, line_h / 3.0);
                    f.obstacles.extend(rects);
                }
                f
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::TextShape;

    fn diamond() -> TextShape {
        TextShape {
            layer: None,
            polygons: vec![vec![
                (100.0, 0.0),
                (200.0, 100.0),
                (100.0, 200.0),
                (0.0, 100.0),
            ]],
        }
    }

    #[test]
    fn corners_of_a_diamond_are_outside() {
        let rects = outside_rects(&diamond(), 200.0, 200.0, 10.0);
        let covered = |x: f32, y: f32| {
            rects
                .iter()
                .any(|r| x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1)
        };
        assert!(covered(5.0, 5.0));
        assert!(covered(195.0, 195.0));
        assert!(!covered(100.0, 100.0));
        assert!(!covered(60.0, 100.0));
    }

    #[test]
    fn rectangle_count_is_bounded() {
        let rects = outside_rects(&diamond(), 200.0, 200.0, 0.001);
        assert!(rects.len() <= MAX_RECTS + 100);
    }
}
