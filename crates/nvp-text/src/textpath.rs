//! Text on a path: the glyphs of an ordinary laid out text are moved onto a polyline and turned
//! to its direction. The text is shaped as one straight line first (so shaping, kerning and
//! fallback fonts are unchanged), then every glyph is placed by arc length.

use nvp_core::{PathAlign, PathSide, TextData, TextPathSpec};
use skrifa::outline::OutlinePen;

use crate::layout::Layout;

/// The largest turn between two neighbouring letters, so a sharp corner bends the baseline
/// instead of flinging a letter sideways.
const MAX_TURN: f32 = std::f32::consts::FRAC_PI_3;

/// A polyline with arc-length lookup.
pub struct Poly {
    pts: Vec<(f32, f32)>,
    /// Distance from the start to each point.
    cum: Vec<f32>,
    closed: bool,
}

impl Poly {
    /// `flip` walks the points backwards. `None` for fewer than two distinct points or a path
    /// without length.
    pub fn new(points: &[(f32, f32)], closed: bool, flip: bool) -> Option<Self> {
        let mut pts: Vec<(f32, f32)> = points.to_vec();
        if flip {
            pts.reverse();
        }
        if closed && pts.len() > 2 && pts.first() != pts.last() {
            let first = pts[0];
            pts.push(first);
        }
        let mut cum = Vec::with_capacity(pts.len());
        let mut total = 0.0f32;
        for (i, p) in pts.iter().enumerate() {
            if i > 0 {
                let q = pts[i - 1];
                total += ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
            }
            cum.push(total);
        }
        (pts.len() >= 2 && total > 1e-3).then_some(Self { pts, cum, closed })
    }

    pub fn length(&self) -> f32 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// The point `s` pixels along the path (a closed path wraps, an open one stops at its ends).
    pub fn at(&self, s: f32) -> (f32, f32) {
        let len = self.length();
        let s = if self.closed {
            s.rem_euclid(len)
        } else {
            s.clamp(0.0, len)
        };
        // The segment that holds `s`.
        let i = match self.cum.binary_search_by(|c| c.total_cmp(&s)) {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = self.cum[i + 1] - self.cum[i];
        let t = if seg > 0.0 {
            (s - self.cum[i]) / seg
        } else {
            0.0
        };
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    }
}

impl Poly {
    /// The nearest point of the path to (`x`, `y`): its distance along the path and the signed
    /// distance from the path to the side the letters hang on (positive = "down" for text
    /// running along the path, the same side `slot` drops to).
    pub fn project(&self, x: f32, y: f32) -> (f32, f32) {
        let mut best = (f32::MAX, 0.0f32, 0.0f32);
        for i in 0..self.pts.len() - 1 {
            let (a, b) = (self.pts[i], self.pts[i + 1]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let seg2 = dx * dx + dy * dy;
            if seg2 <= 0.0 {
                continue;
            }
            let t = (((x - a.0) * dx + (y - a.1) * dy) / seg2).clamp(0.0, 1.0);
            let (px, py) = (a.0 + dx * t, a.1 + dy * t);
            let d2 = (x - px).powi(2) + (y - py).powi(2);
            if d2 < best.0 {
                let seg = seg2.sqrt();
                // Down is (-s, c) for a direction (c, s).
                let side = ((x - px) * -dy + (y - py) * dx) / seg;
                best = (d2, self.cum[i] + t * seg, side);
            }
        }
        (best.1, best.2)
    }
}

/// Sends glyph outlines through a turn: the pen gets y-up coordinates around the glyph's origin,
/// so a point (x, y) of the straight glyph lands at `(x*c + y*s, y*c - x*s)`.
pub(crate) struct Turned<'a, P: OutlinePen> {
    pub pen: &'a mut P,
    pub c: f32,
    pub s: f32,
}

impl<P: OutlinePen> Turned<'_, P> {
    fn t(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.c + y * self.s, y * self.c - x * self.s)
    }
}

impl<P: OutlinePen> OutlinePen for Turned<'_, P> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.t(x, y);
        self.pen.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.t(x, y);
        self.pen.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ((x1, y1), (x, y)) = (self.t(x1, y1), self.t(x, y));
        self.pen.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let ((x1, y1), (x2, y2), (x, y)) = (self.t(x1, y1), self.t(x2, y2), self.t(x, y));
        self.pen.curve_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.pen.close();
    }
}

/// Where one glyph goes: its origin and the direction of its baseline.
pub struct Slot {
    pub x: f32,
    pub y: f32,
    pub c: f32,
    pub s: f32,
}

/// The place of a glyph whose advance box starts `a` pixels along the path and is `adv` long,
/// shifted `drop` pixels to the side the letters hang on. `prev` is the angle of the glyph
/// before (to limit the turn).
pub fn slot(poly: &Poly, a: f32, adv: f32, drop: f32, prev: Option<f32>) -> Slot {
    let p = poly.at(a);
    let q = poly.at(a + adv.max(1.0));
    let mut ang = (q.1 - p.1).atan2(q.0 - p.0);
    if let Some(pr) = prev {
        let mut d = ang - pr;
        while d > std::f32::consts::PI {
            d -= std::f32::consts::TAU;
        }
        while d < -std::f32::consts::PI {
            d += std::f32::consts::TAU;
        }
        ang = pr + d.clamp(-MAX_TURN, MAX_TURN);
    }
    let (s, c) = ang.sin_cos();
    // "Down" for text running along (c, s) in a y-down picture is (-s, c).
    Slot {
        x: p.0 - s * drop,
        y: p.1 + c * drop,
        c,
        s,
    }
}

/// Moves the glyphs of the straight `lay` onto the path. Glyphs that do not fit on an open path
/// are dropped and `overflow` is set. The picture size grows to hold the result; the box
/// origin stays where it is.
pub(crate) fn follow(lay: &mut Layout, spec: &TextPathSpec, size: f32) {
    let Some(poly) = Poly::new(&spec.points, spec.closed, spec.flip) else {
        return;
    };
    let len = poly.length();
    lay.rules.clear();
    let glyphs = std::mem::take(&mut lay.glyphs);
    // Group by line: a new line starts when the baseline moves down by a good part of the size.
    let mut lines: Vec<Vec<crate::layout::Placed>> = Vec::new();
    let mut line_y: Vec<f32> = Vec::new();
    for g in glyphs {
        match line_y.last() {
            Some(&y) if (g.y - y).abs() < size * 0.4 => {
                if let Some(l) = lines.last_mut() {
                    l.push(g);
                }
            }
            _ => {
                line_y.push(g.y);
                lines.push(vec![g]);
            }
        }
    }
    let first_y = line_y.first().copied().unwrap_or(0.0);
    let side_drop = match spec.side {
        PathSide::Above => 0.0,
        PathSide::Below => size * 0.8,
    };
    let mut out = Vec::new();
    let mut overflow = lay.overflow;
    let (mut max_x, mut max_y) = (0.0f32, 0.0f32);
    for (line, base) in lines.iter().zip(&line_y) {
        let x0 = line.iter().map(|g| g.x).fold(f32::MAX, f32::min);
        let n = line.len();
        let width = line.iter().map(|g| g.x + g.adv).fold(f32::MIN, f32::max) - x0
            + spec.spacing * n.saturating_sub(1) as f32;
        let from = spec.start * len
            - match spec.align {
                PathAlign::Start => 0.0,
                PathAlign::Centre => width / 2.0,
                PathAlign::End => width,
            };
        let drop = side_drop + (base - first_y);
        let mut prev: Option<f32> = None;
        for (i, g) in line.iter().enumerate() {
            let rel = g.x - x0 + spec.spacing * i as f32;
            let (a, b) = (from + rel, from + rel + g.adv);
            let fits = if spec.closed {
                rel + g.adv <= len + 0.01
            } else {
                a >= -0.01 && b <= len + 0.01
            };
            if !fits {
                overflow = true;
                continue;
            }
            let sl = slot(&poly, a, g.adv, drop, prev);
            prev = Some(sl.s.atan2(sl.c));
            let mut g = *g;
            g.x = sl.x;
            g.y = sl.y;
            g.rot = [sl.c, sl.s];
            max_x = max_x.max(g.x + g.adv.max(size));
            max_y = max_y.max(g.y);
            out.push(g);
        }
    }
    lay.glyphs = out;
    lay.overflow = overflow;
    lay.width = (max_x + size * 1.5).max(1.0);
    lay.height = (max_y + size * 1.5).max(1.0);
}

/// Maps positions of the straight text (as the caret and the selection know them) onto the
/// path, so the editing marks follow the letters. The mapping is approximate: it assumes one
/// line of left-aligned text and takes the baseline at 0.9 of the font size.
pub struct PathMapper {
    poly: Poly,
    spec: TextPathSpec,
    width: f32,
    size: f32,
}

impl PathMapper {
    /// The point of the picture's box coordinates (x along the straight text, y down from its
    /// top) after the text is put on the path.
    pub fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let len = self.poly.length();
        let from = self.spec.start * len
            - match self.spec.align {
                PathAlign::Start => 0.0,
                PathAlign::Centre => self.width / 2.0,
                PathAlign::End => self.width,
            };
        let drop = match self.spec.side {
            PathSide::Above => 0.0,
            PathSide::Below => self.size * 0.8,
        };
        let s = slot(
            &self.poly,
            from + x,
            1.0,
            drop + (y - self.size * 0.9),
            None,
        );
        (s.x, s.y)
    }

    /// The inverse of `map`: the position in the straight text for a point of the picture, by
    /// projecting the point onto the path. A point near no letters still lands on the nearest
    /// place of the path, so a click always finds the closest glyph.
    pub fn unmap(&self, px: f32, py: f32) -> (f32, f32) {
        let len = self.poly.length();
        let from = self.spec.start * len
            - match self.spec.align {
                PathAlign::Start => 0.0,
                PathAlign::Centre => self.width / 2.0,
                PathAlign::End => self.width,
            };
        let drop = match self.spec.side {
            PathSide::Above => 0.0,
            PathSide::Below => self.size * 0.8,
        };
        let (s, d) = self.poly.project(px, py);
        // On a closed path the nearest place may be a lap away from where the text starts.
        let mut x = s - from;
        if self.poly.closed {
            if x < 0.0 {
                x += len;
            }
            if x > self.width + self.size {
                let before = x - len;
                if before.abs() < (x - self.width).abs() {
                    x = before;
                }
            }
        }
        (x, d - drop + self.size * 0.9)
    }
}

/// A mapper for `data`, when its text runs along a path.
pub fn path_mapper(lib: &crate::FontLibrary, data: &TextData) -> Option<PathMapper> {
    let spec = data.path.clone()?;
    let poly = Poly::new(&spec.points, spec.closed, spec.flip)?;
    let mut straight = data.clone();
    straight.path = None;
    straight.sanitize();
    let laid = crate::layout::lay_out(lib, &straight, &[])?;
    let lay = crate::layout::glyphs_of(&laid, 0);
    let first_y = lay.glyphs.first().map_or(0.0, |g| g.y);
    let width = lay
        .glyphs
        .iter()
        .filter(|g| (g.y - first_y).abs() < data.size * 0.4)
        .map(|g| g.x + g.adv)
        .fold(0.0, f32::max);
    Some(PathMapper {
        poly,
        spec,
        width,
        size: data.size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_length_on_a_square() {
        let p = Poly::new(
            &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
            true,
            false,
        )
        .unwrap();
        assert!((p.length() - 40.0).abs() < 1e-4);
        assert_eq!(p.at(5.0), (5.0, 0.0));
        assert_eq!(p.at(15.0), (10.0, 5.0));
        // A closed path wraps.
        let w = p.at(45.0);
        assert!((w.0 - 5.0).abs() < 1e-4 && w.1.abs() < 1e-4);
    }

    #[test]
    fn open_path_stops_at_its_ends() {
        let p = Poly::new(&[(0.0, 0.0), (10.0, 0.0)], false, false).unwrap();
        assert_eq!(p.at(-5.0), (0.0, 0.0));
        assert_eq!(p.at(50.0), (10.0, 0.0));
    }

    #[test]
    fn flip_reverses_the_direction() {
        let p = Poly::new(&[(0.0, 0.0), (10.0, 0.0)], false, true).unwrap();
        assert_eq!(p.at(0.0), (10.0, 0.0));
    }

    #[test]
    fn slots_on_a_straight_line_follow_the_tangent() {
        let p = Poly::new(&[(0.0, 0.0), (100.0, 0.0)], false, false).unwrap();
        let s = slot(&p, 20.0, 10.0, 0.0, None);
        assert_eq!((s.x, s.y), (20.0, 0.0));
        assert!((s.c - 1.0).abs() < 1e-5 && s.s.abs() < 1e-5);
        // Hanging below shifts to +y for text running to the right.
        let s = slot(&p, 20.0, 10.0, 8.0, None);
        assert!((s.y - 8.0).abs() < 1e-4);
    }

    #[test]
    fn slots_on_a_circle_lie_on_it_and_turn_with_it() {
        let (cx, cy, r) = (100.0f32, 100.0f32, 50.0f32);
        let n = 720;
        let pts: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                (cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        let p = Poly::new(&pts, true, false).unwrap();
        for k in 0..20 {
            let a = k as f32 * 12.0;
            let s = slot(&p, a, 8.0, 0.0, None);
            let d = ((s.x - cx).powi(2) + (s.y - cy).powi(2)).sqrt();
            assert!((d - r).abs() < 0.05, "off the circle by {}", d - r);
            // The baseline is perpendicular to the radius, at the middle of the chord.
            let want = (a + 4.0) / r + std::f32::consts::FRAC_PI_2;
            let got = s.s.atan2(s.c);
            let diff = (got - want).rem_euclid(std::f32::consts::TAU);
            let diff = diff.min(std::f32::consts::TAU - diff);
            assert!(diff < 0.02, "angle off by {diff}");
        }
    }

    #[test]
    fn a_sharp_corner_is_bent_not_flung() {
        let p = Poly::new(&[(0.0, 0.0), (50.0, 0.0), (50.0, 50.0)], false, false).unwrap();
        let s = slot(&p, 48.0, 20.0, 0.0, Some(0.0));
        assert!(s.s.atan2(s.c).abs() <= MAX_TURN + 1e-4);
    }
}
