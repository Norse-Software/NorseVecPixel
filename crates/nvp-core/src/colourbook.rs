//! Colours that belong to a document: global colours (edit one, every shape that took its
//! colour from it follows) and colour groups (named lists of colours to recolour artwork with).
//!
//! A shape keeps its colour as an ordinary RGB value and only remembers which global colour it
//! came from (`VectorData::global_fill/global_stroke`), so renderers and older programs need
//! nothing. The link is followed only while the shape still has the global colour's old value.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::vector::{Paint, StrokeStyle, VectorData};

pub const MAX_GLOBALS: usize = 200;
pub const MAX_GROUPS: usize = 50;
pub const MAX_GROUP_COLOURS: usize = 64;
const NAME_LIMIT: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct GlobalColour {
    /// Never reused within a document.
    pub id: u32,
    pub name: String,
    pub rgb: [u8; 3],
    /// A spot colour: printed with its own ink, named like the colour. `None` = a process colour
    /// (made of CMYK inks or shown as RGB). Only the PDF export does anything with it.
    pub spot: Option<SpotInk>,
}

/// What a spot ink looks like when it cannot be printed as its own ink (proofs, screens): the
/// alternate colour of the PDF Separation colour space.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct SpotInk {
    /// The ink as CMYK amounts 0..=1 (as given by the ink maker). `None` = worked out from the
    /// colour's RGB through the output profile.
    pub cmyk: Option<[f32; 4]>,
}

impl SpotInk {
    /// Values brought into range (non-finite amounts become 0).
    pub fn cleaned(self) -> Self {
        Self {
            cmyk: self.cmyk.map(|c| {
                c.map(|v| {
                    if v.is_finite() {
                        v.clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                })
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColourGroup {
    pub id: u32,
    pub name: String,
    pub colours: Vec<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ColourBook {
    pub globals: Vec<GlobalColour>,
    pub groups: Vec<ColourGroup>,
    /// The next id to hand out (kept so ids are not reused after a delete).
    pub next_id: u32,
}

fn clean_name(name: &str, fallback: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_LIMIT)
        .collect();
    let s = s.trim();
    if s.is_empty() {
        fallback.into()
    } else {
        s.into()
    }
}

impl ColourBook {
    pub fn is_empty(&self) -> bool {
        self.globals.is_empty() && self.groups.is_empty()
    }

    pub fn global(&self, id: u32) -> Option<&GlobalColour> {
        self.globals.iter().find(|g| g.id == id)
    }

    pub fn group(&self, id: u32) -> Option<&ColourGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// Adds a global colour; `None` when the limit is reached.
    pub fn add_global(&mut self, name: &str, rgb: [u8; 3]) -> Option<u32> {
        if self.globals.len() >= MAX_GLOBALS {
            return None;
        }
        let id = self.take_id();
        self.globals.push(GlobalColour {
            id,
            name: clean_name(name, "Global colour"),
            rgb,
            spot: None,
        });
        Some(id)
    }

    pub fn add_group(&mut self, name: &str, colours: Vec<[u8; 3]>) -> Option<u32> {
        if self.groups.len() >= MAX_GROUPS {
            return None;
        }
        let id = self.take_id();
        let mut colours = colours;
        colours.truncate(MAX_GROUP_COLOURS);
        self.groups.push(ColourGroup {
            id,
            name: clean_name(name, "Colour group"),
            colours,
        });
        Some(id)
    }

    /// Repairs a book from a file or a caller: limits, clean names, unique ids, `next_id` above
    /// every id.
    pub fn sanitize(&mut self) {
        self.globals.truncate(MAX_GLOBALS);
        self.groups.truncate(MAX_GROUPS);
        let mut seen = std::collections::HashSet::new();
        self.globals.retain(|g| g.id != 0 && seen.insert(g.id));
        self.groups.retain(|g| g.id != 0 && seen.insert(g.id));
        for g in &mut self.globals {
            g.name = clean_name(&g.name, "Global colour");
            g.spot = g.spot.map(SpotInk::cleaned);
        }
        for g in &mut self.groups {
            g.name = clean_name(&g.name, "Colour group");
            g.colours.truncate(MAX_GROUP_COLOURS);
        }
        let top = seen.iter().copied().max().unwrap_or(0);
        self.next_id = self.next_id.max(top + 1).max(1);
    }
}

fn rgb_of(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}

fn with_rgb(p: &mut Paint, rgb: [u8; 3]) {
    if let Paint::Solid(c) = p {
        *c = [rgb[0], rgb[1], rgb[2], c[3]];
    }
}

fn follows(p: &Option<Paint>, old: [u8; 3]) -> bool {
    matches!(p, Some(Paint::Solid(c)) if rgb_of(*c) == old)
}

fn stroke_follows(s: &Option<StrokeStyle>, old: [u8; 3]) -> bool {
    matches!(s, Some(StrokeStyle { paint: Paint::Solid(c), .. }) if rgb_of(*c) == old)
}

/// `data` after global colour `id` changed from `old` to `new`, or `None` when nothing in it
/// follows that colour. Only a solid fill or stroke that still has the old value follows; the
/// alpha stays.
pub fn follow_global(data: &VectorData, id: u32, old: [u8; 3], new: [u8; 3]) -> Option<VectorData> {
    let fill = data.global_fill == Some(id) && follows(&data.fill, old);
    let stroke = data.global_stroke == Some(id) && stroke_follows(&data.stroke, old);
    if !fill && !stroke {
        return None;
    }
    let mut out = data.clone();
    if fill && let Some(p) = &mut out.fill {
        with_rgb(p, new);
    }
    if stroke && let Some(s) = &mut out.stroke {
        with_rgb(&mut s.paint, new);
    }
    Some(out)
}

/// `data` with the fill (and/or stroke) set to global colour `g` and linked to it.
pub fn apply_global(data: &VectorData, g: &GlobalColour, fill: bool, stroke: bool) -> VectorData {
    let mut out = data.clone();
    if fill {
        let alpha = match &out.fill {
            Some(Paint::Solid(c)) => c[3],
            _ => 255,
        };
        out.fill = Some(Paint::Solid([g.rgb[0], g.rgb[1], g.rgb[2], alpha]));
        out.global_fill = Some(g.id);
    }
    if stroke {
        match &mut out.stroke {
            Some(s) => {
                let alpha = match &s.paint {
                    Paint::Solid(c) => c[3],
                    _ => 255,
                };
                s.paint = Paint::Solid([g.rgb[0], g.rgb[1], g.rgb[2], alpha]);
            }
            None => {
                out.stroke = Some(StrokeStyle::solid([g.rgb[0], g.rgb[1], g.rgb[2], 255], 1.0));
            }
        }
        out.global_stroke = Some(g.id);
    }
    out
}

impl Document {
    pub fn colour_book(&self) -> &ColourBook {
        &self.colour_book
    }

    /// Replaces the book (sanitised) and returns the old one. Counts as a change.
    pub fn set_colour_book(&mut self, mut book: ColourBook) -> ColourBook {
        book.sanitize();
        self.revision += 1;
        std::mem::replace(&mut self.colour_book, book)
    }
}

/// Swaps the document's colour book (adding, editing or deleting a global colour or a group is
/// one swap).
pub struct SetColourBook {
    label: String,
    new: Option<ColourBook>,
    old: Option<ColourBook>,
}

impl SetColourBook {
    pub fn new(label: impl Into<String>, book: ColourBook) -> Self {
        Self {
            label: label.into(),
            new: Some(book),
            old: None,
        }
    }
}

impl Command for SetColourBook {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_colour_book(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        self.new = Some(doc.set_colour_book(old));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_not_reused_and_hostile_books_are_repaired() {
        let mut b = ColourBook::default();
        let a = b.add_global("  Red\n", [255, 0, 0]).unwrap();
        b.globals.clear();
        let c = b.add_global("", [0, 0, 255]).unwrap();
        assert_ne!(a, c);
        assert_eq!(b.globals[0].name, "Global colour");
        let mut bad = ColourBook {
            globals: vec![
                GlobalColour {
                    id: 5,
                    name: "x".into(),
                    rgb: [1, 2, 3],
                    spot: None,
                },
                GlobalColour {
                    id: 5,
                    name: "dup".into(),
                    rgb: [1, 2, 3],
                    spot: None,
                },
                GlobalColour {
                    id: 0,
                    name: "zero".into(),
                    rgb: [1, 2, 3],
                    spot: None,
                },
            ],
            groups: vec![ColourGroup {
                id: 5,
                name: "clash".into(),
                colours: vec![[0; 3]; 500],
            }],
            next_id: 0,
        };
        bad.sanitize();
        assert_eq!(bad.globals.len(), 1);
        assert!(bad.groups.is_empty());
        assert!(bad.next_id > 5);
    }

    #[test]
    fn a_shape_follows_its_global_colour_only_while_it_still_has_the_old_value() {
        let mut d = VectorData::default();
        let g = GlobalColour {
            id: 3,
            name: "g".into(),
            rgb: [10, 20, 30],
            spot: None,
        };
        d = apply_global(&d, &g, true, true);
        assert_eq!(d.global_fill, Some(3));
        let moved = follow_global(&d, 3, [10, 20, 30], [200, 100, 50]).unwrap();
        assert_eq!(moved.fill, Some(Paint::Solid([200, 100, 50, 255])));
        assert_eq!(
            moved.stroke.as_ref().map(|s| s.paint.clone()),
            Some(Paint::Solid([200, 100, 50, 255]))
        );
        // The user gave the fill another colour meanwhile: it no longer follows.
        d.fill = Some(Paint::Solid([1, 1, 1, 128]));
        d.stroke = None;
        d.global_stroke = None;
        assert!(follow_global(&d, 3, [10, 20, 30], [0, 0, 0]).is_none());
        // Alpha stays.
        d.fill = Some(Paint::Solid([10, 20, 30, 128]));
        let f = follow_global(&d, 3, [10, 20, 30], [9, 9, 9]).unwrap();
        assert_eq!(f.fill, Some(Paint::Solid([9, 9, 9, 128])));
    }

    #[test]
    fn the_command_swaps_the_book_and_undoes() {
        let mut doc = Document::new(8, 8, 72.0);
        let mut b = ColourBook::default();
        b.add_global("a", [1, 2, 3]);
        let mut cmd = SetColourBook::new("Add global colour", b.clone());
        cmd.apply(&mut doc).unwrap();
        assert_eq!(doc.colour_book().globals.len(), 1);
        cmd.revert(&mut doc).unwrap();
        assert!(doc.colour_book().is_empty());
        cmd.apply(&mut doc).unwrap();
        assert_eq!(doc.colour_book().globals[0].rgb, [1, 2, 3]);
    }
}
