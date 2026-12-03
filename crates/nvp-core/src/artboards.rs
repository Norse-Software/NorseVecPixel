//! Artboards: several pages of different sizes in one document. They are rectangles on the one
//! shared canvas (the canvas is at least as big as all of them together); layers live in canvas
//! coordinates and belong to an artboard by lying inside it. Each artboard is exported on its
//! own. A document without artboards behaves as before: the whole canvas is the one page.

use crate::transform::Rect;

/// Most artboards a document may hold.
pub const MAX_ARTBOARDS: usize = 64;
/// Longest side of an artboard (the same limit as the canvas).
pub const MAX_SIDE: u32 = 30_000;
/// Largest bleed.
pub const MAX_BLEED: u32 = 1000;
const NAME_LIMIT: usize = 80;
const COORD: i32 = 1_000_000;

/// How page numbers are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NumStyle {
    #[default]
    Arabic,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
}

impl NumStyle {
    pub const ALL: [NumStyle; 5] = [
        NumStyle::Arabic,
        NumStyle::LowerRoman,
        NumStyle::UpperRoman,
        NumStyle::LowerAlpha,
        NumStyle::UpperAlpha,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NumStyle::Arabic => "1, 2, 3",
            NumStyle::LowerRoman => "i, ii, iii",
            NumStyle::UpperRoman => "I, II, III",
            NumStyle::LowerAlpha => "a, b, c",
            NumStyle::UpperAlpha => "A, B, C",
        }
    }

    /// `n` (1 or more) written in this style. Numbers roman numerals cannot show (0, 4000 and
    /// more) are written with digits.
    pub fn format(self, n: u32) -> String {
        match self {
            NumStyle::Arabic => n.to_string(),
            NumStyle::LowerRoman => roman(n).map_or_else(|| n.to_string(), |s| s.to_lowercase()),
            NumStyle::UpperRoman => roman(n).unwrap_or_else(|| n.to_string()),
            NumStyle::LowerAlpha | NumStyle::UpperAlpha => {
                if n == 0 {
                    return "0".into();
                }
                // a ... z, aa ... zz, ...: bijective base 26.
                let base = if self == NumStyle::LowerAlpha {
                    b'a'
                } else {
                    b'A'
                };
                let (mut k, mut out) = (n, Vec::new());
                while k > 0 {
                    k -= 1;
                    out.push(base + (k % 26) as u8);
                    k /= 26;
                }
                out.reverse();
                String::from_utf8(out).unwrap_or_default()
            }
        }
    }
}

fn roman(n: u32) -> Option<String> {
    if n == 0 || n >= 4000 {
        return None;
    }
    let table = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let (mut n, mut out) = (n, String::new());
    for (v, s) in table {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    Some(out)
}

/// A page where the numbering starts anew, in its own style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageSection {
    pub style: NumStyle,
    pub start: u32,
}

/// Largest number a section may start at.
pub const MAX_SECTION_START: u32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artboard {
    pub name: String,
    /// Top-left corner on the canvas.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Page margins (where text and pictures should stay inside): left, top, right, bottom.
    pub margins: [u32; 4],
    /// How far past every edge the page's content goes when it is printed.
    pub bleed: u32,
    /// The page master that is on this page: the symbol and the instance group that holds its
    /// copies on this page (so the choice follows the page when pages are reordered).
    pub master: Option<(u32, crate::LayerId)>,
    /// Numbering starts again here (the pages after it count on from it). `None`: this page
    /// counts on from the one before; the first page without it is number 1.
    pub section: Option<PageSection>,
}

impl Artboard {
    pub fn new(name: impl Into<String>, x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            name: name.into(),
            x,
            y,
            width,
            height,
            margins: [0; 4],
            bleed: 0,
            master: None,
            section: None,
        }
    }

    /// The area inside the margins, as a rectangle in canvas pixels.
    pub fn live_area(&self) -> Rect {
        self.live_area_for(false)
    }

    /// The same for a page in a facing pair: the margins are then inside, top, outside, bottom,
    /// so on a left-hand page (`left`) the inside margin is on the right.
    pub fn live_area_for(&self, left: bool) -> Rect {
        let r = self.rect();
        let (l, rt) = if left {
            (self.margins[2], self.margins[0])
        } else {
            (self.margins[0], self.margins[2])
        };
        Rect {
            x0: r.x0 + l as f32,
            y0: r.y0 + self.margins[1] as f32,
            x1: r.x1 - rt as f32,
            y1: r.y1 - self.margins[3] as f32,
        }
    }

    /// The artboard as a rectangle in canvas pixels.
    pub fn rect(&self) -> Rect {
        Rect {
            x0: self.x as f32,
            y0: self.y as f32,
            x1: self.x as f32 + self.width as f32,
            y1: self.y as f32 + self.height as f32,
        }
    }

    pub fn contains(&self, p: (f32, f32)) -> bool {
        let r = self.rect();
        p.0 >= r.x0 && p.0 < r.x1 && p.1 >= r.y0 && p.1 < r.y1
    }

    /// Right and bottom edge.
    pub fn far_corner(&self) -> (i64, i64) {
        (
            i64::from(self.x) + i64::from(self.width),
            i64::from(self.y) + i64::from(self.height),
        )
    }
}

#[cfg(test)]
mod numbering_tests {
    use super::NumStyle::*;

    #[test]
    fn numbers_are_written_in_every_style() {
        assert_eq!(LowerRoman.format(4), "iv");
        assert_eq!(UpperRoman.format(1994), "MCMXCIV");
        assert_eq!(UpperRoman.format(4000), "4000");
        assert_eq!(LowerAlpha.format(26), "z");
        assert_eq!(LowerAlpha.format(27), "aa");
        assert_eq!(UpperAlpha.format(52), "AZ");
        assert_eq!(Arabic.format(0), "0");
    }
}

/// The artboards that are usable: a sane size and place, a name (a default one if it was empty
/// or too long is cut), at most `MAX_ARTBOARDS`.
pub fn sanitize(list: &[Artboard]) -> Vec<Artboard> {
    let mut out = Vec::new();
    for (i, a) in list.iter().enumerate() {
        if a.width == 0
            || a.height == 0
            || a.width > MAX_SIDE
            || a.height > MAX_SIDE
            || a.x.abs() > COORD
            || a.y.abs() > COORD
        {
            continue;
        }
        let name: String = a
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(NAME_LIMIT)
            .collect();
        let name = name.trim().to_string();
        // Margins leave room for something between them; a bleed is a sane distance.
        let mut margins = a.margins;
        for (lo, hi, side) in [(0, 2, a.width), (1, 3, a.height)] {
            let room = side.saturating_sub(1);
            margins[lo] = margins[lo].min(room / 2);
            margins[hi] = margins[hi].min(room - margins[lo]);
        }
        out.push(Artboard {
            name: if name.is_empty() {
                format!("Artboard {}", i + 1)
            } else {
                name
            },
            margins,
            bleed: a.bleed.min(MAX_BLEED),
            section: a.section.map(|s| PageSection {
                start: s.start.clamp(1, MAX_SECTION_START),
                ..s
            }),
            ..a.clone()
        });
    }
    out.truncate(MAX_ARTBOARDS);
    out
}

/// The canvas size that holds every artboard, at least `min` big (right and bottom edges only:
/// the canvas always starts at 0, 0).
pub fn canvas_needed(list: &[Artboard], min: (u32, u32)) -> (u32, u32) {
    let mut size = (i64::from(min.0), i64::from(min.1));
    for a in list {
        let (r, b) = a.far_corner();
        size.0 = size.0.max(r);
        size.1 = size.1.max(b);
    }
    (
        size.0.clamp(1, i64::from(MAX_SIDE)) as u32,
        size.1.clamp(1, i64::from(MAX_SIDE)) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_artboards_are_dropped_and_names_are_cleaned() {
        let list = vec![
            Artboard::new("  Poster  ", 0, 0, 800, 600),
            Artboard::new("", 900, 0, 100, 100),
            Artboard::new("zero", 0, 0, 0, 10),
            Artboard::new("huge", 0, 0, MAX_SIDE + 1, 10),
            Artboard::new("far", 5_000_000, 0, 10, 10),
            Artboard::new("tab\tand\nnewline", 0, 700, 10, 10),
            Artboard::new("x".repeat(500), 0, 800, 10, 10),
        ];
        let clean = sanitize(&list);
        let names: Vec<&str> = clean.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(clean.len(), 4);
        assert_eq!(names[0], "Poster");
        assert_eq!(names[1], "Artboard 2", "an empty name gets a default");
        assert_eq!(names[2], "tabandnewline");
        assert_eq!(clean[3].name.chars().count(), 80);
        let many: Vec<Artboard> = (0..100).map(|i| Artboard::new("a", i, 0, 10, 10)).collect();
        assert_eq!(sanitize(&many).len(), MAX_ARTBOARDS);
    }

    #[test]
    fn margins_and_bleed_are_kept_sane() {
        let mut a = Artboard::new("p", 0, 0, 100, 50);
        a.margins = [80, 40, 80, 40];
        a.bleed = 5_000;
        let clean = sanitize(&[a]);
        let m = clean[0].margins;
        assert!(m[0] + m[2] < 100 && m[1] + m[3] < 50, "{m:?}");
        assert_eq!(clean[0].bleed, MAX_BLEED);
        let live = clean[0].live_area();
        assert!(live.x1 > live.x0 && live.y1 > live.y0);
    }

    #[test]
    fn the_canvas_grows_to_hold_every_artboard_and_never_shrinks_below_the_minimum() {
        let list = vec![
            Artboard::new("a", 0, 0, 800, 600),
            Artboard::new("b", 900, 100, 400, 300),
        ];
        assert_eq!(canvas_needed(&list, (500, 500)), (1300, 600));
        assert_eq!(canvas_needed(&list, (2000, 2000)), (2000, 2000));
        assert_eq!(canvas_needed(&[], (640, 480)), (640, 480));
        let far = vec![Artboard::new("c", 900_000, 0, 30_000, 10)];
        assert_eq!(canvas_needed(&far, (1, 1)).0, MAX_SIDE, "capped");
    }

    #[test]
    fn rectangles_and_hit_tests() {
        let a = Artboard::new("a", 10, 20, 100, 50);
        let r = a.rect();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (10.0, 20.0, 110.0, 70.0));
        assert!(a.contains((10.0, 20.0)) && a.contains((109.9, 69.9)));
        assert!(!a.contains((110.0, 30.0)) && !a.contains((9.9, 30.0)));
        assert_eq!(a.far_corner(), (110, 70));
    }
}
