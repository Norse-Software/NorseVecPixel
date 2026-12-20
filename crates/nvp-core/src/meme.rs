//! Meme templates and caption styles. A meme template is an ordinary document plus a small
//! manifest (`MemeManifest`) that says which text layers are the caption boxes (in the order
//! Tab walks through them) and which picture frames take the pictures. The manifest travels as
//! `meme.json` inside the `.nvp` file (see `nvp_io::memetemplate` and docs/MEMES.md); readers
//! that do not know it ignore it. Caption styles (`CaptionStyle`) are named looks that restyle
//! every caption at once and stay editable afterwards (they only change the text layers).

use crate::{LayerId, TextFit, TextOutline};

/// Format name and version written into `meme.json`.
pub const MEME_FORMAT: &str = "norsevecpixel-meme";
pub const MEME_VERSION: u32 = 1;
/// Limits of a manifest (anything above is refused by the reader).
pub const MAX_MEME_BOXES: usize = 32;
pub const MAX_MEME_SLOTS: usize = 16;
pub const MAX_MEME_TAGS: usize = 16;
/// Longest id, name, tag and placeholder, in characters.
pub const MAX_MEME_ID: usize = 40;
pub const MAX_MEME_NAME: usize = 80;
pub const MAX_MEME_TAG: usize = 32;
pub const MAX_MEME_PLACEHOLDER: usize = 200;

/// What a caption box is for (it decides nothing in the program yet, beyond what the panel
/// shows; templates use it to tell setup and punchline apart from small labels).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BoxRole {
    #[default]
    Caption,
    /// A small tag placed on a part of the picture.
    Label,
    /// A title (for example over a black frame).
    Title,
}

impl BoxRole {
    pub const ALL: [BoxRole; 3] = [Self::Caption, Self::Label, Self::Title];

    pub fn id(self) -> &'static str {
        match self {
            Self::Caption => "caption",
            Self::Label => "label",
            Self::Title => "title",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.id() == s)
    }
}

/// One caption box: a text layer of the template.
#[derive(Clone, Debug, PartialEq)]
pub struct MemeBox {
    /// Short name used by agents and the panel ("top", "bottom", "left").
    pub id: String,
    pub layer: LayerId,
    pub role: BoxRole,
    /// Tab order (lowest first).
    pub order: u32,
    /// Shown greyed while the box is empty.
    pub placeholder: String,
}

/// One picture slot: a picture frame of the template.
#[derive(Clone, Debug, PartialEq)]
pub struct MemeSlot {
    pub id: String,
    pub layer: LayerId,
}

/// The manifest of a template.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MemeManifest {
    pub id: String,
    pub name: String,
    pub tags: Vec<String>,
    /// Canvas size the template was made for.
    pub size: (u32, u32),
    /// Id of the caption style the template starts with (`CaptionStyle::by_id`).
    pub style: String,
    /// Sorted by `order`.
    pub boxes: Vec<MemeBox>,
    pub slots: Vec<MemeSlot>,
}

/// Turns any text into an id: lower-case ASCII letters, digits and '-' only, at most
/// `MAX_MEME_ID` characters; empty when nothing usable is left.
pub fn clean_id(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() >= MAX_MEME_ID {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if (c == '-' || c == '_' || c == ' ') && !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// A name or placeholder without control or direction-changing characters, cut to `max`.
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

impl MemeManifest {
    /// Brings everything into range: ids cleaned and unique, texts cut, limits kept, boxes
    /// sorted by their order (ties by position). Returns false when nothing usable is left (no
    /// box and no slot).
    pub fn sanitize(&mut self) -> bool {
        self.id = clean_id(&self.id);
        self.name = clean_text(&self.name, MAX_MEME_NAME);
        if self.name.is_empty() {
            self.name = if self.id.is_empty() {
                "Meme".into()
            } else {
                self.id.clone()
            };
        }
        let mut tags: Vec<String> = Vec::new();
        for t in &self.tags {
            let t = clean_id(t);
            let t: String = t.chars().take(MAX_MEME_TAG).collect();
            if !t.is_empty() && !tags.contains(&t) && tags.len() < MAX_MEME_TAGS {
                tags.push(t);
            }
        }
        self.tags = tags;
        self.style = clean_id(&self.style);
        if CaptionStyle::by_id(&self.style).is_none() {
            self.style = CaptionStyle::ALL[0].id.into();
        }
        self.size = (self.size.0.clamp(1, 30_000), self.size.1.clamp(1, 30_000));
        self.boxes.truncate(MAX_MEME_BOXES);
        self.slots.truncate(MAX_MEME_SLOTS);
        let mut used: Vec<String> = Vec::new();
        let mut layers: Vec<LayerId> = Vec::new();
        let unique = |id: &str, fallback: String, used: &mut Vec<String>| {
            let mut base = clean_id(id);
            if base.is_empty() {
                base = fallback;
            }
            let mut id = base.clone();
            let mut n = 2;
            while used.contains(&id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            used.push(id.clone());
            id
        };
        let mut boxes = Vec::new();
        for (i, b) in self.boxes.iter().enumerate() {
            if layers.contains(&b.layer) {
                continue;
            }
            layers.push(b.layer);
            let mut b = b.clone();
            b.id = unique(&b.id, format!("box-{}", i + 1), &mut used);
            b.placeholder = clean_text(&b.placeholder, MAX_MEME_PLACEHOLDER);
            boxes.push(b);
        }
        boxes.sort_by_key(|b| b.order);
        self.boxes = boxes;
        let mut slots = Vec::new();
        for (i, s) in self.slots.iter().enumerate() {
            if layers.contains(&s.layer) {
                continue;
            }
            layers.push(s.layer);
            let mut s = s.clone();
            s.id = unique(&s.id, format!("picture-{}", i + 1), &mut used);
            slots.push(s);
        }
        self.slots = slots;
        if self.id.is_empty() {
            self.id = clean_id(&self.name);
        }
        if self.id.is_empty() {
            self.id = "meme".into();
        }
        !(self.boxes.is_empty() && self.slots.is_empty())
    }

    /// The box with this id.
    pub fn caption(&self, id: &str) -> Option<&MemeBox> {
        self.boxes.iter().find(|b| b.id == id)
    }
}

impl crate::Document {
    /// The meme manifest of the document (`None` for an ordinary document).
    pub fn meme(&self) -> Option<&MemeManifest> {
        self.meme.as_ref()
    }

    /// Sets or clears the meme manifest (not an undo step; it only names layers).
    pub fn set_meme(&mut self, meme: Option<MemeManifest>) {
        self.meme = meme;
    }

    /// The caption boxes of the manifest whose layers still are text layers, in Tab order.
    pub fn meme_boxes(&self) -> Vec<MemeBox> {
        self.meme
            .as_ref()
            .map(|m| {
                m.boxes
                    .iter()
                    .filter(|b| self.text(b.layer).is_some())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The picture slots of the manifest whose layers still are picture frames.
    pub fn meme_slots(&self) -> Vec<MemeSlot> {
        self.meme
            .as_ref()
            .map(|m| {
                m.slots
                    .iter()
                    .filter(|s| self.imageframe(s.layer).is_some())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// How a caption style aligns its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleAlign {
    Left,
    Centre,
}

/// A named caption look. Applying it sets the text layer's font, colour, outline, alignment and
/// the frame's fit; the words are kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaptionStyle {
    pub id: &'static str,
    pub name: &'static str,
    /// Font families in the order they are tried (the first installed one is used; the program
    /// falls back to its sans-serif when none is).
    pub families: &'static [&'static str],
    pub bold: bool,
    /// Text colour, RGBA.
    pub color: [u8; 4],
    /// Outline colour and its width as a share of the drawn size.
    pub outline: Option<([u8; 4], f32)>,
    pub align: StyleAlign,
    /// Size range of the fit.
    pub min_size: f32,
    pub max_size: f32,
}

impl CaptionStyle {
    /// Built-in styles, the first is the default.
    pub const ALL: [CaptionStyle; 7] = [
        CaptionStyle {
            id: "classic",
            name: "Classic",
            families: &["Anton", "Oswald", "sans-serif"],
            bold: false,
            color: [255, 255, 255, 255],
            outline: Some(([0, 0, 0, 255], 0.08)),
            align: StyleAlign::Centre,
            min_size: 14.0,
            max_size: 140.0,
        },
        CaptionStyle {
            id: "condensed",
            name: "Condensed",
            families: &["Oswald", "sans-serif"],
            bold: true,
            color: [255, 255, 255, 255],
            outline: Some(([0, 0, 0, 255], 0.07)),
            align: StyleAlign::Centre,
            min_size: 14.0,
            max_size: 120.0,
        },
        CaptionStyle {
            id: "headline",
            name: "Headline",
            families: &["Bebas Neue", "Anton", "sans-serif"],
            bold: false,
            color: [255, 255, 255, 255],
            outline: Some(([0, 0, 0, 255], 0.04)),
            align: StyleAlign::Centre,
            min_size: 14.0,
            max_size: 140.0,
        },
        CaptionStyle {
            id: "bar",
            name: "Bar",
            families: &["Oswald", "sans-serif"],
            bold: false,
            color: [16, 16, 16, 255],
            outline: None,
            align: StyleAlign::Left,
            min_size: 12.0,
            max_size: 64.0,
        },
        CaptionStyle {
            id: "subtitle",
            name: "Subtitle",
            families: &["Oswald", "sans-serif"],
            bold: true,
            color: [255, 255, 255, 255],
            outline: Some(([0, 0, 0, 255], 0.06)),
            align: StyleAlign::Centre,
            min_size: 12.0,
            max_size: 56.0,
        },
        CaptionStyle {
            id: "comic",
            name: "Comic",
            families: &["Comic Neue", "sans-serif"],
            bold: true,
            color: [20, 20, 20, 255],
            outline: None,
            align: StyleAlign::Centre,
            min_size: 10.0,
            max_size: 72.0,
        },
        CaptionStyle {
            id: "plain",
            name: "Plain",
            families: &["Oswald", "sans-serif"],
            bold: false,
            color: [0, 0, 0, 255],
            outline: None,
            align: StyleAlign::Centre,
            min_size: 10.0,
            max_size: 96.0,
        },
    ];

    pub fn by_id(id: &str) -> Option<&'static CaptionStyle> {
        Self::ALL.iter().find(|s| s.id == id)
    }

    /// The fit this style gives a caption box.
    pub fn fit(&self) -> TextFit {
        TextFit {
            min_size: self.min_size,
            max_size: self.max_size,
            max_lines: 0,
            outline_ratio: self.outline.map(|(_, r)| r),
        }
    }

    /// Puts the style on `data` (font, colour, outline, alignment); `family` is the family the
    /// caller found installed (the first of `families` it knows), the words stay. Parts of the
    /// text with their own colour or font lose them, so the whole caption takes the style.
    pub fn apply(&self, data: &mut crate::TextData, family: &str) {
        data.family = family.to_string();
        data.bold = self.bold;
        data.italic = false;
        data.color = self.color;
        data.size = self.max_size;
        data.outline = self.outline.map(|(color, ratio)| TextOutline {
            color,
            width: (ratio * self.max_size).max(0.5),
        });
        data.align = match self.align {
            StyleAlign::Left => crate::TextAlign::Left,
            StyleAlign::Centre => crate::TextAlign::Center,
        };
        for sp in &mut data.spans {
            sp.style.color = None;
            sp.style.family = None;
            sp.style.size = None;
        }
        data.spans
            .retain(|s| s.style != crate::SpanStyle::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(id: &str, layer: u32, order: u32) -> MemeBox {
        MemeBox {
            id: id.into(),
            layer: LayerId(layer),
            role: BoxRole::Caption,
            order,
            placeholder: "TOP\u{202e} TEXT\n".into(),
        }
    }

    #[test]
    fn ids_and_texts_are_cleaned() {
        assert_eq!(clean_id("Top Text!/../x"), "top-textx");
        assert_eq!(clean_id("   "), "");
        assert_eq!(clean_id(&"a".repeat(500)).len(), MAX_MEME_ID);
        assert_eq!(clean_text("a\u{202e}b\u{0}c", 10), "abc");
    }

    #[test]
    fn a_manifest_is_made_usable_or_refused() {
        let mut m = MemeManifest {
            id: "".into(),
            name: "Two rows".into(),
            tags: vec!["Classic".into(), "classic".into(), "".into()],
            size: (0, u32::MAX),
            style: "nope".into(),
            boxes: vec![bx("top", 3, 1), bx("top", 4, 0), bx("x", 3, 2)],
            slots: vec![MemeSlot {
                id: "top".into(),
                layer: LayerId(5),
            }],
        };
        assert!(m.sanitize());
        assert_eq!(m.id, "two-rows");
        assert_eq!(m.tags, vec!["classic".to_string()]);
        assert_eq!(m.style, "classic");
        assert_eq!(m.size.0, 1);
        // The box on layer 3 twice: the second is dropped; sorted by order.
        assert_eq!(m.boxes.len(), 2);
        assert_eq!(m.boxes[0].layer, LayerId(4));
        assert_eq!(m.boxes[0].id, "top-2");
        assert_eq!(m.boxes[1].placeholder, "TOP TEXT");
        assert_eq!(m.slots[0].id, "top-3");
        let mut empty = MemeManifest::default();
        assert!(!empty.sanitize());
    }

    #[test]
    fn styles_restyle_the_whole_caption() {
        let mut d = crate::TextData {
            text: "hello there".into(),
            ..Default::default()
        };
        d.apply_style(
            0..5,
            &crate::SpanStyle {
                color: Some([1, 2, 3, 255]),
                bold: Some(true),
                ..Default::default()
            },
        );
        let s = CaptionStyle::by_id("classic").unwrap();
        s.apply(&mut d, "Anton");
        assert_eq!(d.family, "Anton");
        assert_eq!(d.color, [255, 255, 255, 255]);
        assert!(d.outline.is_some());
        assert_eq!(d.spans.len(), 1);
        assert_eq!(d.spans[0].style.color, None);
        assert_eq!(s.fit().outline_ratio, Some(0.08));
        for st in CaptionStyle::ALL {
            assert_eq!(clean_id(st.id), st.id);
            assert!(st.fit().tamed() == st.fit());
        }
    }
}
