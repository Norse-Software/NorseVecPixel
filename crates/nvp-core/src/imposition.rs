//! Printer spreads: which page goes where on a sheet. Pure order logic; the PDF writer places the
//! pages (`nvp_pdf::PdfOptions::impose`).
//!
//! Three layouts, each two pages across:
//! * `Spreads` - reading spreads: the first page stands alone on the right, then pairs
//!   (2 3), (4 5) ... as a reader sees them;
//! * `TwoUp` - the pages in order, two to a sheet side;
//! * `Booklet` - saddle stitch: the sheets are folded once and nested, so the outer sheet carries
//!   the last and first pages. The page count is rounded up to a multiple of four with blanks.

/// How the pages are laid out on sheets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImposeKind {
    Spreads,
    TwoUp,
    Booklet,
}

impl ImposeKind {
    pub const ALL: [ImposeKind; 3] = [Self::Spreads, Self::TwoUp, Self::Booklet];

    pub fn id(self) -> &'static str {
        match self {
            Self::Spreads => "spreads",
            Self::TwoUp => "two_up",
            Self::Booklet => "booklet",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Spreads => "Reading spreads",
            Self::TwoUp => "2-up",
            Self::Booklet => "Booklet (saddle stitch)",
        }
    }
}

/// The imposition to write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Imposition {
    pub kind: ImposeKind,
    /// Space between the two pages of a sheet side, in points (0..=200).
    pub gap: f32,
    /// Short fold marks at the top and bottom of the middle.
    pub fold_marks: bool,
}

impl Default for Imposition {
    fn default() -> Self {
        Self {
            kind: ImposeKind::Booklet,
            gap: 0.0,
            fold_marks: true,
        }
    }
}

impl Imposition {
    pub fn sanitized(mut self) -> Self {
        self.gap = if self.gap.is_finite() {
            self.gap.clamp(0.0, 200.0)
        } else {
            0.0
        };
        self
    }
}

/// One side of a sheet: the page (counting from 0) on the left and on the right, `None` = blank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SheetSide {
    pub left: Option<usize>,
    pub right: Option<usize>,
}

/// The most pages that are imposed.
pub const MAX_IMPOSED_PAGES: usize = 20_000;

/// The sheet sides for `pages` pages, in printing order (front, back, front, back ... for a
/// booklet). Pages beyond `MAX_IMPOSED_PAGES` are ignored.
pub fn impose(pages: usize, kind: ImposeKind) -> Vec<SheetSide> {
    let n = pages.min(MAX_IMPOSED_PAGES);
    if n == 0 {
        return Vec::new();
    }
    let page = |i: usize| (i < n).then_some(i);
    match kind {
        ImposeKind::TwoUp => (0..n.div_ceil(2))
            .map(|s| SheetSide {
                left: page(2 * s),
                right: page(2 * s + 1),
            })
            .collect(),
        ImposeKind::Spreads => {
            let mut out = vec![SheetSide {
                left: None,
                right: Some(0),
            }];
            let mut i = 1;
            while i < n {
                out.push(SheetSide {
                    left: page(i),
                    right: page(i + 1),
                });
                i += 2;
            }
            out
        }
        ImposeKind::Booklet => {
            let total = n.div_ceil(4) * 4;
            let mut out = Vec::new();
            for s in 0..total / 4 {
                out.push(SheetSide {
                    left: page(total - 1 - 2 * s),
                    right: page(2 * s),
                });
                out.push(SheetSide {
                    left: page(2 * s + 1),
                    right: page(total - 2 - 2 * s),
                });
            }
            out
        }
    }
}

/// How many sheets of paper a booklet of `pages` pages uses.
pub fn booklet_sheets(pages: usize) -> usize {
    pages.min(MAX_IMPOSED_PAGES).div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(sides: &[SheetSide]) -> Vec<usize> {
        let mut v: Vec<usize> = sides
            .iter()
            .flat_map(|s| [s.left, s.right])
            .flatten()
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn a_booklet_of_eight_pages_nests_its_sheets_in_saddle_stitch_order() {
        let s = impose(8, ImposeKind::Booklet);
        let want = [(7, 0), (1, 6), (5, 2), (3, 4)];
        assert_eq!(s.len(), 4);
        for (side, (l, r)) in s.iter().zip(want) {
            assert_eq!((side.left, side.right), (Some(l), Some(r)));
        }
    }

    #[test]
    fn a_booklet_pads_to_a_multiple_of_four_with_blanks() {
        let s = impose(5, ImposeKind::Booklet);
        assert_eq!(s.len(), 4, "two sheets, front and back");
        assert_eq!(all(&s), vec![0, 1, 2, 3, 4], "every page once");
        assert_eq!(
            (s[0].left, s[0].right),
            (None, Some(0)),
            "blank outer back cover"
        );
        assert_eq!(booklet_sheets(5), 2);
        assert_eq!(booklet_sheets(4), 1);
        assert_eq!(booklet_sheets(0), 0);
    }

    #[test]
    fn every_layout_places_every_page_exactly_once() {
        for kind in ImposeKind::ALL {
            for n in 0..40 {
                let s = impose(n, kind);
                assert_eq!(all(&s), (0..n).collect::<Vec<_>>(), "{kind:?} {n}");
            }
        }
    }

    #[test]
    fn booklet_sides_pair_up_so_a_page_and_its_back_are_neighbours() {
        // Front and back of a sheet: the back's left page is the front's right page + 1.
        for n in 1..50 {
            let s = impose(n, ImposeKind::Booklet);
            for pair in s.chunks(2) {
                let (front, back) = (pair[0], pair[1]);
                if let (Some(fr), Some(bl)) = (front.right, back.left) {
                    assert_eq!(bl, fr + 1);
                }
            }
        }
    }

    #[test]
    fn reading_spreads_start_with_a_lone_right_hand_page() {
        let s = impose(5, ImposeKind::Spreads);
        assert_eq!((s[0].left, s[0].right), (None, Some(0)));
        assert_eq!((s[1].left, s[1].right), (Some(1), Some(2)));
        assert_eq!((s[2].left, s[2].right), (Some(3), Some(4)));
        let t = impose(4, ImposeKind::Spreads);
        assert_eq!((t[2].left, t[2].right), (Some(3), None));
    }

    #[test]
    fn two_up_keeps_the_order_and_a_huge_count_is_capped() {
        let s = impose(3, ImposeKind::TwoUp);
        assert_eq!((s[1].left, s[1].right), (Some(2), None));
        assert!(impose(usize::MAX, ImposeKind::TwoUp).len() <= MAX_IMPOSED_PAGES);
        assert!(impose(0, ImposeKind::Booklet).is_empty());
    }

    #[test]
    fn hostile_gap_values_are_cleaned() {
        let i = Imposition {
            gap: f32::NAN,
            ..Imposition::default()
        };
        assert_eq!(i.sanitized().gap, 0.0);
        let i = Imposition {
            gap: 1e9,
            ..Imposition::default()
        };
        assert_eq!(i.sanitized().gap, 200.0);
        assert_eq!(ImposeKind::from_id("booklet"), Some(ImposeKind::Booklet));
        assert_eq!(ImposeKind::from_id("x"), None);
    }
}
