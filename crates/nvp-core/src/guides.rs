//! Ruler guides: straight lines across the page that tools snap to. They belong to the
//! document and are saved with it, but never show up in the picture or in exports.

/// Most guides a document may hold (a damaged file cannot make it more).
pub const MAX_GUIDES: usize = 200;
/// Guides further from the page than this are dropped (keeps coordinates sane).
const LIMIT: f32 = 1.0e6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    /// A horizontal guide has a fixed y; a vertical one a fixed x.
    pub horizontal: bool,
    /// Position in canvas pixels.
    pub pos: f32,
}

impl Guide {
    pub fn horizontal(y: f32) -> Self {
        Self {
            horizontal: true,
            pos: y,
        }
    }

    pub fn vertical(x: f32) -> Self {
        Self {
            horizontal: false,
            pos: x,
        }
    }
}

/// The guides that are usable: finite and not absurdly far away, no two the same, at most
/// `MAX_GUIDES`.
pub fn sanitize(guides: &[Guide]) -> Vec<Guide> {
    let mut out: Vec<Guide> = Vec::new();
    for g in guides {
        if g.pos.is_finite() && g.pos.abs() <= LIMIT && !out.contains(g) {
            out.push(*g);
        }
    }
    out.truncate(MAX_GUIDES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_guides_are_dropped_and_the_list_is_capped() {
        let guides = [
            Guide::vertical(10.0),
            Guide::vertical(10.0),
            Guide::horizontal(10.0),
            Guide::vertical(f32::NAN),
            Guide::horizontal(f32::INFINITY),
            Guide::vertical(5.0e6),
            Guide::horizontal(-20.5),
        ];
        assert_eq!(
            sanitize(&guides),
            vec![
                Guide::vertical(10.0),
                Guide::horizontal(10.0),
                Guide::horizontal(-20.5)
            ]
        );
        let many: Vec<Guide> = (0..MAX_GUIDES + 50)
            .map(|i| Guide::vertical(i as f32))
            .collect();
        assert_eq!(sanitize(&many).len(), MAX_GUIDES);
    }
}
