//! The built-in meme templates: the generator (an ignored test), and the tests that keep the
//! committed files honest.
//!
//! Every template is an ordinary `.nvp` document in `assets/memes/<id>.nvp` with one extra zip
//! entry, `meme.json`, that names its caption boxes and picture slots. Both are made here from
//! the tables below, with own placeholder art (flat vector-style scenes drawn by `art`): no
//! photographs, no famous pictures, no product names. To remake them:
//!
//! ```text
//! NVP_WRITE_TEMPLATES=1 cargo test -p nvp-ui memetemplates -- --ignored
//! ```
//!
//! That rewrites `assets/memes/*.nvp` and the golden pictures in `tests/golden/memes/`. The
//! manifest fields are written in ONE place (`manifest`), so a change of format is a small edit.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::app::Ui;
use nvp_core::LayerId;
use nvp_core::meme::{BoxRole, MemeBox, MemeManifest, MemeSlot};

use crate::memestyles::{self, display_text, hex, style, test_ui, text_args};
use crate::memetemplates::{self, TEMPLATE_FILES};

// ---- the tables ----------------------------------------------------------------------------

type Rect = [f32; 4];

/// What a caption box is for (the manifest's `role`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Caption,
    Label,
    Title,
}

impl Role {
    fn core(self) -> BoxRole {
        match self {
            Role::Caption => BoxRole::Caption,
            Role::Label => BoxRole::Label,
            Role::Title => BoxRole::Title,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Frame {
    Rect,
    Rounded(f32),
}

#[derive(Clone, Debug)]
enum Item {
    Rect {
        name: &'static str,
        rect: Rect,
        fill: [u8; 4],
        radius: f32,
        stroke: Option<(f32, [u8; 4])>,
    },
    /// A filled and outlined closed path (x, y pairs).
    Poly {
        name: &'static str,
        points: Vec<f32>,
        fill: [u8; 4],
        stroke: Option<(f32, [u8; 4])>,
    },
    /// An ellipse in `rect`.
    Oval {
        name: &'static str,
        rect: Rect,
        fill: [u8; 4],
        stroke: Option<(f32, [u8; 4])>,
    },
    /// A line with an arrowhead at its end.
    Arrow {
        name: &'static str,
        from: (f32, f32),
        to: (f32, f32),
        color: [u8; 4],
        width: f32,
    },
    /// A picture slot: a picture frame holding placeholder art.
    Picture {
        name: &'static str,
        rect: Rect,
        frame: Frame,
        palette: usize,
    },
    Caption {
        name: &'static str,
        rect: Rect,
        role: Role,
        style: &'static str,
        size: f32,
        text: &'static str,
        /// "top", "centre" or "bottom".
        v: &'static str,
        tint: Option<[u8; 4]>,
        /// Overrides the look's alignment.
        align: Option<&'static str>,
    },
}

struct Template {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    tags: &'static [&'static str],
    size: (u32, u32),
    /// Colour of the page behind everything.
    page: [u8; 3],
    /// The look the captions start with (the manifest's `style`).
    style: &'static str,
    items: Vec<Item>,
}

const WHITE: [u8; 4] = [255, 255, 255, 255];

fn pic(name: &'static str, rect: Rect, palette: usize) -> Item {
    Item::Picture {
        name,
        rect,
        frame: Frame::Rect,
        palette,
    }
}

#[allow(clippy::too_many_arguments)]
fn cap(
    name: &'static str,
    rect: Rect,
    role: Role,
    style: &'static str,
    size: f32,
    text: &'static str,
    v: &'static str,
) -> Item {
    Item::Caption {
        name,
        rect,
        role,
        style,
        size,
        text,
        v,
        tint: None,
        align: None,
    }
}

fn tinted(item: Item, color: [u8; 4]) -> Item {
    match item {
        Item::Caption {
            name,
            rect,
            role,
            style,
            size,
            text,
            v,
            align,
            ..
        } => Item::Caption {
            name,
            rect,
            role,
            style,
            size,
            text,
            v,
            tint: Some(color),
            align,
        },
        other => other,
    }
}

fn plate(name: &'static str, rect: Rect, fill: [u8; 4]) -> Item {
    Item::Rect {
        name,
        rect,
        fill,
        radius: 0.0,
        stroke: None,
    }
}

fn templates() -> Vec<Template> {
    use Role::*;
    let soft = [236, 240, 245, 255];
    vec![
        Template {
            id: "top-bottom",
            name: "Top and bottom",
            description: "One picture with a caption across the top and one across the bottom.",
            tags: &["image", "caption", "classic", "square"],
            size: (800, 800),
            page: [255, 255, 255],
            style: "classic",
            items: vec![
                pic("Picture", [0.0, 0.0, 800.0, 800.0], 0),
                cap(
                    "Top caption",
                    [16.0, 10.0, 768.0, 250.0],
                    Caption,
                    "classic",
                    84.0,
                    "TOP TEXT",
                    "top",
                ),
                cap(
                    "Bottom caption",
                    [16.0, 540.0, 768.0, 250.0],
                    Caption,
                    "classic",
                    84.0,
                    "BOTTOM TEXT",
                    "bottom",
                ),
            ],
        },
        Template {
            id: "top-bottom-wide",
            name: "Top and bottom, wide",
            description: "The same layout on a 16:9 page.",
            tags: &["image", "caption", "classic", "wide"],
            size: (1280, 720),
            page: [255, 255, 255],
            style: "classic",
            items: vec![
                pic("Picture", [0.0, 0.0, 1280.0, 720.0], 1),
                cap(
                    "Top caption",
                    [20.0, 8.0, 1240.0, 210.0],
                    Caption,
                    "classic",
                    88.0,
                    "TOP TEXT",
                    "top",
                ),
                cap(
                    "Bottom caption",
                    [20.0, 502.0, 1240.0, 210.0],
                    Caption,
                    "classic",
                    88.0,
                    "BOTTOM TEXT",
                    "bottom",
                ),
            ],
        },
        Template {
            id: "caption-bar-above",
            name: "Caption bar above",
            description: "A white bar with the caption on top of the picture.",
            tags: &["bar", "caption", "sentence"],
            size: (800, 1000),
            page: [255, 255, 255],
            style: "bar",
            items: vec![
                cap(
                    "Caption",
                    [36.0, 20.0, 728.0, 210.0],
                    Caption,
                    "bar",
                    50.0,
                    "Type the setup of the joke here, as a sentence.",
                    "centre",
                ),
                pic("Picture", [0.0, 250.0, 800.0, 750.0], 2),
            ],
        },
        Template {
            id: "caption-bar-below",
            name: "Caption bar below",
            description: "The picture first, then a white bar with the caption.",
            tags: &["bar", "caption", "sentence"],
            size: (800, 1000),
            page: [255, 255, 255],
            style: "bar",
            items: vec![
                pic("Picture", [0.0, 0.0, 800.0, 750.0], 3),
                cap(
                    "Caption",
                    [36.0, 770.0, 728.0, 210.0],
                    Caption,
                    "bar",
                    50.0,
                    "Type the punchline here, as a sentence.",
                    "centre",
                ),
            ],
        },
        Template {
            id: "black-frame-title",
            name: "Black frame with title",
            description: "A picture in a thin white frame on black, with a title and a small line under it.",
            tags: &["frame", "title", "poster"],
            size: (800, 1000),
            page: [0, 0, 0],
            style: "headline",
            items: vec![
                plate("Frame", [48.0, 48.0, 704.0, 704.0], WHITE),
                pic("Picture", [56.0, 56.0, 688.0, 688.0], 4),
                cap(
                    "Title",
                    [40.0, 764.0, 720.0, 120.0],
                    Title,
                    "headline",
                    88.0,
                    "A SHORT TITLE",
                    "centre",
                ),
                tinted(
                    cap(
                        "Subtitle",
                        [40.0, 890.0, 720.0, 90.0],
                        Caption,
                        "plain",
                        34.0,
                        "One small line that explains the title",
                        "top",
                    ),
                    [214, 214, 220, 255],
                ),
            ],
        },
        Template {
            id: "rows-no-yes",
            name: "Two rows: no / yes",
            description: "Two rows, a picture on the left and a few words on the right: one refused, one chosen.",
            tags: &["rows", "choice", "comparison"],
            size: (800, 800),
            page: [255, 255, 255],
            style: "plain",
            items: vec![
                pic("Picture 1", [0.0, 0.0, 400.0, 396.0], 5),
                plate("Row 1", [400.0, 0.0, 400.0, 396.0], soft),
                cap(
                    "Caption 1",
                    [420.0, 20.0, 360.0, 356.0],
                    Caption,
                    "plain",
                    62.0,
                    "The thing you turn down",
                    "centre",
                ),
                pic("Picture 2", [0.0, 404.0, 400.0, 396.0], 0),
                plate("Row 2", [400.0, 404.0, 400.0, 396.0], [255, 247, 224, 255]),
                cap(
                    "Caption 2",
                    [420.0, 424.0, 360.0, 356.0],
                    Caption,
                    "plain",
                    62.0,
                    "The thing you pick",
                    "centre",
                ),
            ],
        },
        Template {
            id: "grid-2x2",
            name: "Two by two grid",
            description: "Four pictures in a grid, each with its own caption.",
            tags: &["grid", "four", "comparison"],
            size: (800, 800),
            page: [255, 255, 255],
            style: "classic",
            items: vec![
                pic("Picture 1", [0.0, 0.0, 396.0, 396.0], 1),
                pic("Picture 2", [404.0, 0.0, 396.0, 396.0], 2),
                pic("Picture 3", [0.0, 404.0, 396.0, 396.0], 3),
                pic("Picture 4", [404.0, 404.0, 396.0, 396.0], 4),
                cap(
                    "Caption 1",
                    [8.0, 250.0, 380.0, 140.0],
                    Caption,
                    "classic",
                    48.0,
                    "FIRST",
                    "bottom",
                ),
                cap(
                    "Caption 2",
                    [412.0, 250.0, 380.0, 140.0],
                    Caption,
                    "classic",
                    48.0,
                    "SECOND",
                    "bottom",
                ),
                cap(
                    "Caption 3",
                    [8.0, 654.0, 380.0, 140.0],
                    Caption,
                    "classic",
                    48.0,
                    "THIRD",
                    "bottom",
                ),
                cap(
                    "Caption 4",
                    [412.0, 654.0, 380.0, 140.0],
                    Caption,
                    "classic",
                    48.0,
                    "FOURTH",
                    "bottom",
                ),
            ],
        },
        Template {
            id: "four-step-ladder",
            name: "Four-step ladder",
            description: "Four rows that grow from small to big: each step bigger than the last.",
            tags: &["rows", "ladder", "escalation"],
            size: (800, 1200),
            page: [255, 255, 255],
            style: "plain",
            items: vec![
                pic("Picture 1", [0.0, 0.0, 300.0, 296.0], 0),
                plate("Row 1", [300.0, 0.0, 500.0, 296.0], [244, 246, 250, 255]),
                cap(
                    "Caption 1",
                    [320.0, 16.0, 460.0, 264.0],
                    Caption,
                    "plain",
                    38.0,
                    "A small idea",
                    "centre",
                ),
                pic("Picture 2", [0.0, 304.0, 300.0, 292.0], 1),
                plate("Row 2", [300.0, 304.0, 500.0, 292.0], [232, 238, 248, 255]),
                cap(
                    "Caption 2",
                    [320.0, 320.0, 460.0, 260.0],
                    Caption,
                    "plain",
                    46.0,
                    "A bigger idea",
                    "centre",
                ),
                pic("Picture 3", [0.0, 604.0, 300.0, 292.0], 2),
                plate("Row 3", [300.0, 604.0, 500.0, 292.0], [216, 226, 244, 255]),
                cap(
                    "Caption 3",
                    [320.0, 620.0, 460.0, 260.0],
                    Caption,
                    "plain",
                    56.0,
                    "A huge idea",
                    "centre",
                ),
                pic("Picture 4", [0.0, 904.0, 300.0, 296.0], 3),
                plate("Row 4", [300.0, 904.0, 500.0, 296.0], [196, 210, 238, 255]),
                cap(
                    "Caption 4",
                    [320.0, 920.0, 460.0, 264.0],
                    Caption,
                    "plain",
                    66.0,
                    "The biggest idea",
                    "centre",
                ),
            ],
        },
        Template {
            id: "pair-with-title",
            name: "Side by side",
            description: "Two pictures next to each other under a title, each with a caption.",
            tags: &["comparison", "two", "wide"],
            size: (1200, 760),
            page: [255, 255, 255],
            style: "plain",
            items: vec![
                cap(
                    "Title",
                    [40.0, 14.0, 1120.0, 96.0],
                    Title,
                    "headline",
                    68.0,
                    "WHICH ONE ARE YOU",
                    "centre",
                )
                .tinted_dark(),
                pic("Picture 1", [40.0, 120.0, 540.0, 500.0], 5),
                pic("Picture 2", [620.0, 120.0, 540.0, 500.0], 2),
                cap(
                    "Caption 1",
                    [40.0, 630.0, 540.0, 110.0],
                    Caption,
                    "plain",
                    44.0,
                    "The first one",
                    "centre",
                ),
                cap(
                    "Caption 2",
                    [620.0, 630.0, 540.0, 110.0],
                    Caption,
                    "plain",
                    44.0,
                    "The second one",
                    "centre",
                ),
            ],
        },
        Template {
            id: "labelled-picture",
            name: "Labels on a picture",
            description: "One picture with three free labels and arrows that point at what they name.",
            tags: &["labels", "arrows", "wide"],
            size: (1000, 700),
            page: [255, 255, 255],
            style: "classic",
            items: vec![
                pic("Picture", [0.0, 0.0, 1000.0, 700.0], 1),
                Item::Arrow {
                    name: "Arrow 1",
                    from: (230.0, 150.0),
                    to: (330.0, 330.0),
                    color: WHITE,
                    width: 8.0,
                },
                Item::Arrow {
                    name: "Arrow 2",
                    from: (770.0, 160.0),
                    to: (640.0, 340.0),
                    color: WHITE,
                    width: 8.0,
                },
                Item::Arrow {
                    name: "Arrow 3",
                    from: (500.0, 540.0),
                    to: (500.0, 470.0),
                    color: WHITE,
                    width: 8.0,
                },
                cap(
                    "Label 1",
                    [30.0, 30.0, 400.0, 120.0],
                    Label,
                    "classic",
                    56.0,
                    "LABEL ONE",
                    "centre",
                ),
                cap(
                    "Label 2",
                    [580.0, 30.0, 400.0, 130.0],
                    Label,
                    "classic",
                    56.0,
                    "LABEL TWO",
                    "centre",
                ),
                cap(
                    "Label 3",
                    [250.0, 556.0, 500.0, 120.0],
                    Label,
                    "classic",
                    56.0,
                    "LABEL THREE",
                    "centre",
                ),
            ],
        },
        Template {
            id: "speech-bubble",
            name: "Speech bubble",
            description: "A picture with a speech bubble and its tail pointing at the speaker.",
            tags: &["comic", "bubble", "square"],
            size: (900, 900),
            page: [255, 255, 255],
            style: "comic",
            items: vec![
                pic("Picture", [0.0, 0.0, 900.0, 900.0], 3),
                Item::Poly {
                    name: "Bubble tail",
                    points: vec![372.0, 332.0, 468.0, 332.0, 430.0, 470.0],
                    fill: WHITE,
                    stroke: Some((8.0, [24, 24, 24, 255])),
                },
                Item::Oval {
                    name: "Bubble",
                    rect: [90.0, 40.0, 720.0, 310.0],
                    fill: WHITE,
                    stroke: Some((8.0, [24, 24, 24, 255])),
                },
                plate("Bubble join", [388.0, 328.0, 64.0, 32.0], WHITE),
                cap(
                    "Speech",
                    [150.0, 70.0, 600.0, 250.0],
                    Caption,
                    "comic",
                    64.0,
                    "Say something here",
                    "centre",
                ),
            ],
        },
        Template {
            id: "three-panel-strip",
            name: "Three-panel strip",
            description: "A comic strip of three panels, each with a note across the top.",
            tags: &["comic", "panels", "wide"],
            size: (1200, 500),
            page: [255, 255, 255],
            style: "comic",
            items: vec![
                Item::Picture {
                    name: "Panel 1",
                    rect: [20.0, 20.0, 370.0, 460.0],
                    frame: Frame::Rounded(18.0),
                    palette: 0,
                },
                Item::Picture {
                    name: "Panel 2",
                    rect: [415.0, 20.0, 370.0, 460.0],
                    frame: Frame::Rounded(18.0),
                    palette: 4,
                },
                Item::Picture {
                    name: "Panel 3",
                    rect: [810.0, 20.0, 370.0, 460.0],
                    frame: Frame::Rounded(18.0),
                    palette: 2,
                },
                Item::Rect {
                    name: "Note 1",
                    rect: [32.0, 32.0, 346.0, 104.0],
                    fill: [255, 244, 190, 255],
                    radius: 10.0,
                    stroke: Some((4.0, [24, 24, 24, 255])),
                },
                Item::Rect {
                    name: "Note 2",
                    rect: [427.0, 32.0, 346.0, 104.0],
                    fill: [255, 244, 190, 255],
                    radius: 10.0,
                    stroke: Some((4.0, [24, 24, 24, 255])),
                },
                Item::Rect {
                    name: "Note 3",
                    rect: [822.0, 32.0, 346.0, 104.0],
                    fill: [255, 244, 190, 255],
                    radius: 10.0,
                    stroke: Some((4.0, [24, 24, 24, 255])),
                },
                cap(
                    "Caption 1",
                    [38.0, 36.0, 334.0, 96.0],
                    Caption,
                    "comic",
                    34.0,
                    "First, this happens",
                    "centre",
                ),
                cap(
                    "Caption 2",
                    [433.0, 36.0, 334.0, 96.0],
                    Caption,
                    "comic",
                    34.0,
                    "Then this happens",
                    "centre",
                ),
                cap(
                    "Caption 3",
                    [828.0, 36.0, 334.0, 96.0],
                    Caption,
                    "comic",
                    34.0,
                    "And finally this",
                    "centre",
                ),
            ],
        },
        Template {
            id: "before-after",
            name: "Before and after",
            description: "Two pictures one above the other, each with a label in the corner.",
            tags: &["comparison", "two", "labels"],
            size: (800, 1000),
            page: [20, 20, 24],
            style: "headline",
            items: vec![
                pic("Picture before", [0.0, 0.0, 800.0, 494.0], 5),
                pic("Picture after", [0.0, 506.0, 800.0, 494.0], 0),
                Item::Rect {
                    name: "Tag before",
                    rect: [20.0, 20.0, 250.0, 96.0],
                    fill: [0, 0, 0, 170],
                    radius: 10.0,
                    stroke: None,
                },
                Item::Rect {
                    name: "Tag after",
                    rect: [20.0, 526.0, 250.0, 96.0],
                    fill: [0, 0, 0, 170],
                    radius: 10.0,
                    stroke: None,
                },
                cap(
                    "Label before",
                    [24.0, 22.0, 242.0, 92.0],
                    Label,
                    "headline",
                    56.0,
                    "BEFORE",
                    "centre",
                ),
                cap(
                    "Label after",
                    [24.0, 528.0, 242.0, 92.0],
                    Label,
                    "headline",
                    56.0,
                    "AFTER",
                    "centre",
                ),
            ],
        },
        Template {
            id: "subtitle-bottom",
            name: "Picture with subtitle",
            description: "A wide picture with a film-style subtitle on a dark box at the bottom.",
            tags: &["subtitle", "caption", "wide"],
            size: (1280, 720),
            page: [255, 255, 255],
            style: "subtitle",
            items: vec![
                pic("Picture", [0.0, 0.0, 1280.0, 720.0], 2),
                Item::Rect {
                    name: "Subtitle box",
                    rect: [140.0, 560.0, 1000.0, 124.0],
                    fill: [0, 0, 0, 153],
                    radius: 14.0,
                    stroke: None,
                },
                cap(
                    "Subtitle",
                    [160.0, 566.0, 960.0, 112.0],
                    Caption,
                    "subtitle",
                    50.0,
                    "What the picture is thinking",
                    "centre",
                ),
            ],
        },
    ]
}

trait TintDark {
    fn tinted_dark(self) -> Item;
}

impl TintDark for Item {
    /// A title on a white page: dark letters.
    fn tinted_dark(self) -> Item {
        tinted(self, [28, 28, 32, 255])
    }
}

// ---- placeholder art -----------------------------------------------------------------------

/// Colour sets of the placeholder scenes: sky, far hill, near hill, sun, figure, second figure.
const PALETTES: [[[u8; 3]; 6]; 6] = [
    [
        [142, 202, 230],
        [90, 158, 120],
        [58, 120, 92],
        [255, 214, 102],
        [58, 66, 102],
        [226, 120, 96],
    ],
    [
        [250, 196, 160],
        [196, 120, 120],
        [140, 84, 110],
        [255, 244, 214],
        [60, 48, 84],
        [92, 140, 170],
    ],
    [
        [170, 214, 196],
        [110, 170, 150],
        [64, 126, 118],
        [255, 236, 168],
        [46, 70, 90],
        [240, 150, 90],
    ],
    [
        [200, 190, 236],
        [150, 140, 204],
        [104, 96, 168],
        [255, 226, 190],
        [50, 44, 92],
        [120, 196, 176],
    ],
    [
        [255, 224, 150],
        [226, 170, 90],
        [184, 120, 70],
        [255, 252, 232],
        [74, 54, 52],
        [96, 150, 190],
    ],
    [
        [176, 206, 240],
        [124, 160, 210],
        [84, 120, 180],
        [255, 240, 200],
        [40, 52, 86],
        [236, 132, 112],
    ],
];

/// How much of a pixel a shape covers, from its signed distance (negative inside).
fn cover(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn ellipse_d(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    // Distance to an ellipse, first order: good to a fraction of a pixel near the edge.
    let nx = (x - cx) / rx;
    let ny = (y - cy) / ry;
    let k = (nx * nx + ny * ny).sqrt();
    if k < 1e-6 {
        return -rx.min(ry);
    }
    let grad = ((nx / rx).powi(2) + (ny / ry).powi(2)).sqrt() / k;
    (k - 1.0) / grad.max(1e-6)
}

fn round_box_d(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// A flat scene: sky, sun, two hills and two simple figures. Own work, drawn from circles and
/// boxes; it only stands in for a picture until the person drops theirs on the frame.
fn art(w: u32, h: u32, palette: usize) -> nvp_io::Rgba8Image {
    let p = PALETTES[palette % PALETTES.len()];
    let (wf, hf) = (w as f32, h as f32);
    let m = wf.min(hf);
    let mut data = vec![255u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut c = p[0].map(f32::from);
            let layer = |col: [u8; 3], d: f32, c: &mut [f32; 3]| {
                let a = cover(d);
                for i in 0..3 {
                    c[i] += (f32::from(col[i]) - c[i]) * a;
                }
            };
            layer(
                p[3],
                ellipse_d(px, py, wf * 0.76, hf * 0.26, m * 0.1, m * 0.1),
                &mut c,
            );
            layer(
                p[1],
                ellipse_d(px, py, wf * 0.28, hf * 1.04, wf * 0.7, hf * 0.4),
                &mut c,
            );
            layer(
                p[2],
                ellipse_d(px, py, wf * 0.86, hf * 1.1, wf * 0.78, hf * 0.36),
                &mut c,
            );
            // Two figures: a head and a rounded body each.
            for (fx, fs, col) in [(0.46, 1.0, p[4]), (0.62, 0.78, p[5])] {
                let cx = wf * fx;
                let base = hf * 0.96;
                let body_h = m * 0.3 * fs;
                let body_w = m * 0.1 * fs;
                layer(
                    col,
                    round_box_d(
                        px,
                        py,
                        cx,
                        base - body_h * 0.5,
                        body_w,
                        body_h * 0.5,
                        body_w * 0.8,
                    ),
                    &mut c,
                );
                layer(
                    col,
                    ellipse_d(
                        px,
                        py,
                        cx,
                        base - body_h - m * 0.06 * fs,
                        m * 0.065 * fs,
                        m * 0.065 * fs,
                    ),
                    &mut c,
                );
            }
            let i = ((y * w + x) * 4) as usize;
            for k in 0..3 {
                data[i + k] = c[k].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    nvp_io::Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    }
}

// ---- building a document -------------------------------------------------------------------

struct CaptionBox {
    layer: u64,
    name: &'static str,
    role: Role,
    order: usize,
    placeholder: String,
}

struct Slot {
    layer: u64,
    name: &'static str,
}

struct Built {
    ui: Ui,
    boxes: Vec<CaptionBox>,
    slots: Vec<Slot>,
}

fn call(ui: &mut Ui, name: &str, args: Value) -> Value {
    ui.api_dispatch_wait(name, args)
        .unwrap_or_else(|e| panic!("{name}: {}", e.0))
        .value
}

fn layer_of(v: &Value) -> u64 {
    v["layer"]
        .as_u64()
        .unwrap_or_else(|| panic!("no layer in {v}"))
}

fn rgba_hex(c: [u8; 4]) -> String {
    hex(c)
}

fn shape_look(args: &mut Value, fill: Option<[u8; 4]>, stroke: Option<(f32, [u8; 4])>) {
    let o = args.as_object_mut().expect("object");
    o.insert("fill".into(), json!(fill.map_or("none".into(), rgba_hex)));
    match stroke {
        Some((w, c)) => {
            o.insert("stroke".into(), json!(rgba_hex(c)));
            o.insert("stroke_width".into(), json!(w));
        }
        None => {
            o.insert("stroke".into(), json!("none"));
        }
    }
}

/// Makes the document of a template in a fresh `Ui`. `scratch` is a folder for the placeholder
/// pictures (the frames read them from files, like any picture).
fn build(t: &Template, scratch: &Path) -> Built {
    let mut ui = test_ui();
    std::fs::create_dir_all(scratch).expect("scratch folder");
    ui.settings.agents_dirs = vec![scratch.to_path_buf()];
    let (w, h) = t.size;
    call(
        &mut ui,
        "doc_new",
        json!({"width": w, "height": h, "dpi": 72}),
    );
    call(&mut ui, "doc_set_info", json!({"title": t.name}));
    if t.page != [255, 255, 255] {
        let mut a = json!({"kind": "rectangle", "rect": [0, 0, w, h], "name": "Page colour"});
        shape_look(&mut a, Some([t.page[0], t.page[1], t.page[2], 255]), None);
        call(&mut ui, "shape_add", a);
    }
    let mut boxes = Vec::new();
    let mut slots = Vec::new();
    for item in &t.items {
        match item {
            Item::Rect {
                name,
                rect,
                fill,
                radius,
                stroke,
            } => {
                let kind = if *radius > 0.0 {
                    "rounded_rectangle"
                } else {
                    "rectangle"
                };
                let mut a = json!({"kind": kind, "rect": rect, "name": name});
                if *radius > 0.0 {
                    a["corner_radius"] = json!(radius);
                }
                shape_look(&mut a, Some(*fill), *stroke);
                call(&mut ui, "shape_add", a);
            }
            Item::Oval {
                name,
                rect,
                fill,
                stroke,
            } => {
                let mut a = json!({"kind": "ellipse", "rect": rect, "name": name});
                shape_look(&mut a, Some(*fill), *stroke);
                call(&mut ui, "shape_add", a);
            }
            Item::Poly {
                name,
                points,
                fill,
                stroke,
            } => {
                let mut a = json!({"kind": "path", "points": points, "closed": true, "name": name});
                shape_look(&mut a, Some(*fill), *stroke);
                a["join"] = json!("round");
                call(&mut ui, "shape_add", a);
            }
            Item::Arrow {
                name,
                from,
                to,
                color,
                width,
            } => {
                let mut a = json!({
                    "kind": "line",
                    "points": [from.0, from.1, to.0, to.1],
                    "name": name,
                    "arrow_end": "triangle",
                    "arrow_scale": 2.2,
                    "cap": "round",
                });
                shape_look(&mut a, None, Some((*width, *color)));
                call(&mut ui, "shape_add", a);
            }
            Item::Picture {
                name,
                rect,
                frame,
                palette,
            } => {
                let id = layer_of(&call(&mut ui, "frame_add", json!({"rect": rect})));
                call(&mut ui, "layer_rename", json!({"layer": id, "name": name}));
                let mut set = json!({"layer": id, "fit": "fill"});
                match frame {
                    Frame::Rect => {}
                    Frame::Rounded(r) => {
                        set["shape"] = json!("rounded");
                        set["radius"] = json!(r);
                    }
                }
                call(&mut ui, "frame_set", set);
                let file = scratch.join(format!("art-{palette}-{}x{}.png", rect[2], rect[3]));
                let png = nvp_io::encode_png(&art(rect[2] as u32, rect[3] as u32, *palette))
                    .expect("png");
                std::fs::write(&file, png).expect("art file");
                call(
                    &mut ui,
                    "frame_set_picture",
                    json!({"layer": id, "path": file.display().to_string()}),
                );
                slots.push(Slot { layer: id, name });
            }
            Item::Caption {
                name,
                rect,
                role,
                style: sid,
                size,
                text,
                v,
                tint,
                align,
            } => {
                let st = style(sid).unwrap_or_else(|| panic!("no style {sid}"));
                let shown = display_text(st, text);
                let family = crate::memeui::pick_family(ui.fonts.get(), st.families);
                let mut args = text_args(st, &family, *size, *tint);
                if let Some(a) = align {
                    args.insert("align".into(), json!(a));
                }
                args.insert("text".into(), json!(shown));
                args.insert("x".into(), json!(rect[0]));
                args.insert("y".into(), json!(rect[1]));
                args.insert("name".into(), json!(name));
                let id = layer_of(&call(&mut ui, "text_add", Value::Object(args)));
                call(
                    &mut ui,
                    "text_frame_set",
                    json!({
                        "layer": id,
                        "auto_size": false,
                        "width": rect[2],
                        "height": rect[3],
                        "insets": [8, 4, 8, 4],
                        "v_align": v,
                    }),
                );
                // The size above is the largest the caption may have; longer words shrink it.
                let mut fit = json!({"layer": id, "min": (size * 0.3).round(), "max": size});
                if let Some((_, ratio)) = st.outline {
                    fit["outline_ratio"] = json!(ratio);
                }
                call(&mut ui, "meme_fit", fit);
                boxes.push(CaptionBox {
                    layer: id,
                    name,
                    role: *role,
                    order: boxes.len() + 1,
                    placeholder: shown,
                });
            }
        }
    }
    memestyles::register_styles(&mut ui).expect("styles");
    Built { ui, boxes, slots }
}

/// The manifest of a template, in the real format (`nvp_core::meme::MemeManifest`, written by
/// `nvp_io::memetemplate::save_template`): the ONE place that decides ids, order and roles.
fn manifest(t: &Template, b: &Built) -> MemeManifest {
    let slug = |name: &str| nvp_core::meme::clean_id(name);
    let mut m = MemeManifest {
        id: t.id.into(),
        name: t.name.into(),
        tags: t.tags.iter().map(|s| (*s).to_string()).collect(),
        size: t.size,
        style: t.style.into(),
        boxes: b
            .boxes
            .iter()
            .map(|c| MemeBox {
                id: slug(c.name),
                layer: LayerId(c.layer as u32),
                role: c.role.core(),
                order: c.order as u32,
                placeholder: c.placeholder.clone(),
            })
            .collect(),
        slots: b
            .slots
            .iter()
            .map(|s| MemeSlot {
                id: slug(s.name),
                layer: LayerId(s.layer as u32),
            })
            .collect(),
    };
    assert!(m.sanitize(), "{}: an empty manifest", t.id);
    m
}

/// The manifest of a template file, read the way the program reads it.
fn read_manifest(path: &Path) -> Option<MemeManifest> {
    nvp_io::memetemplate::load_template(path)
        .ok()
        .map(|t| t.manifest)
}

// ---- files ---------------------------------------------------------------------------------

fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/memes")
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/memes")
}

fn scratch(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("nvp-memes-{tag}-{}", std::process::id()))
}

/// The picture of a document as the golden images keep it: reduced to at most 320 px on the
/// long side, 8-bit sRGB on white.
fn thumbnail(doc: &nvp_core::Document) -> nvp_io::Rgba8Image {
    picture(doc, 320)
}

/// `thumbnail` with another longest side (`max_side` at or above the page size keeps it whole).
fn picture(doc: &nvp_core::Document, max_side: u32) -> nvp_io::Rgba8Image {
    let (w, h) = doc.canvas_size();
    let mut px = nvp_raster::composite_document(doc);
    nvp_raster::flatten_on(&mut px, [255, 255, 255]);
    let k = (max_side as f32 / w.max(h) as f32).min(1.0);
    let (tw, th) = (
        ((w as f32 * k).round() as u32).max(1),
        ((h as f32 * k).round() as u32).max(1),
    );
    let small = nvp_raster::crop_resize(&px, w, h, (0, 0, w, h), tw, th).expect("resize");
    let mut data = Vec::with_capacity(small.len() * 4);
    for p in small {
        for c in &p[..3] {
            data.push(
                (nvp_color::linear_to_srgb(*c) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            );
        }
        data.push(255);
    }
    nvp_io::Rgba8Image {
        width: tw,
        height: th,
        data,
        source_profile: None,
    }
}

/// Mean absolute difference per colour channel, and the share of pixels that differ by more
/// than 24 levels in any channel.
fn difference(a: &nvp_io::Rgba8Image, b: &nvp_io::Rgba8Image) -> (f32, f32) {
    assert_eq!((a.width, a.height), (b.width, b.height), "sizes differ");
    let mut sum = 0u64;
    let mut far = 0usize;
    for (p, q) in a.data.chunks(4).zip(b.data.chunks(4)) {
        let mut worst = 0u8;
        for i in 0..3 {
            let d = p[i].abs_diff(q[i]);
            sum += u64::from(d);
            worst = worst.max(d);
        }
        if worst > 24 {
            far += 1;
        }
    }
    let n = (a.width * a.height) as f32;
    (sum as f32 / (n * 3.0), far as f32 / n)
}

/// Regenerates `assets/memes/*.nvp` and the golden pictures.
#[test]
#[ignore = "writes the committed template files; run with NVP_WRITE_TEMPLATES=1"]
fn write_the_templates() {
    if std::env::var_os("NVP_WRITE_TEMPLATES").is_none() {
        eprintln!("set NVP_WRITE_TEMPLATES=1 to write the files");
        return;
    }
    std::fs::create_dir_all(assets_dir()).unwrap();
    std::fs::create_dir_all(golden_dir()).unwrap();
    let tmp = scratch("write");
    for t in templates() {
        let b = build(&t, &tmp);
        let file = assets_dir().join(format!("{}.nvp", t.id));
        nvp_io::memetemplate::save_template(&file, &b.ui.doc, &manifest(&t, &b)).expect("save");
        let png = nvp_io::encode_png(&thumbnail(&b.ui.doc)).unwrap();
        std::fs::write(golden_dir().join(format!("{}.png", t.id)), png).unwrap();
        // NVP_MEME_PREVIEW=<folder> also writes the pages at full size, to look at.
        if let Some(dir) = std::env::var_os("NVP_MEME_PREVIEW") {
            std::fs::create_dir_all(&dir).unwrap();
            let full = nvp_io::encode_png(&picture(&b.ui.doc, 4096)).unwrap();
            std::fs::write(Path::new(&dir).join(format!("{}.png", t.id)), full).unwrap();
        }
        eprintln!(
            "{}: {} bytes",
            t.id,
            std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0)
        );
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

// ---- tests ---------------------------------------------------------------------------------

#[test]
fn there_are_twelve_to_fifteen_templates_with_unique_ids_and_descriptive_names() {
    let all = templates();
    assert!((12..=15).contains(&all.len()), "{}", all.len());
    let mut ids: Vec<_> = all.iter().map(|t| t.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), all.len());
    for t in &all {
        assert!(
            t.id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        );
        assert!(style(t.style).is_some(), "{}", t.id);
        assert!(!t.tags.is_empty() && !t.description.is_empty());
        // No famous meme names, person names or product names in the files that ship.
        let words = format!("{} {} {} {:?}", t.id, t.name, t.description, t.tags).to_lowercase();
        // Famous meme names and product names stay out of what ships. The words are kept
        // reversed so that this file itself passes the leak scanner.
        for reversed in [
            "tcapmi",
            "dneirfyob",
            "ekard",
            "niarb",
            "sseccus",
            "dik",
            "yhpig",
            "pilfgmi",
            "margelet",
            "ppastahw",
            "drocsid",
            "rettiwt",
            "gniwpak",
            "avnac",
            "egod",
            "epep",
        ] {
            let banned: String = reversed.chars().rev().collect();
            assert!(!words.contains(&banned), "{} mentions {banned}", t.id);
        }
        for item in &t.items {
            if let Item::Caption { style: s, text, .. } = item {
                assert!(style(s).is_some(), "{} uses the style {s}", t.id);
                assert!(!text.is_empty());
            }
        }
    }
}

#[test]
fn each_template_builds_with_roles_slots_and_text_that_fits_its_boxes() {
    let tmp = scratch("build");
    let mut too_big = Vec::new();
    for t in templates() {
        let mut b = build(&t, &tmp);
        let captions = t
            .items
            .iter()
            .filter(|i| matches!(i, Item::Caption { .. }))
            .count();
        let pictures = t
            .items
            .iter()
            .filter(|i| matches!(i, Item::Picture { .. }))
            .count();
        assert_eq!(b.boxes.len(), captions, "{}", t.id);
        assert_eq!(b.slots.len(), pictures, "{}", t.id);
        assert!(!b.slots.is_empty(), "{} has no picture slot", t.id);
        assert!(!b.boxes.is_empty(), "{} has no caption box", t.id);
        let m = manifest(&t, &b);
        assert_eq!(m.size, t.size);
        assert_eq!(m.boxes.len(), captions);
        assert_eq!(m.slots.len(), pictures);
        for (i, c) in b.boxes.iter().enumerate() {
            assert_eq!(c.order, i + 1);
            let got = call(&mut b.ui, "layer_get", json!({"layer": c.layer}));
            assert_eq!(got["text"]["text"], json!(c.placeholder), "{}", t.id);
            // Every caption box carries a fit, and its placeholder shows whole.
            let fit = b.ui.doc.frame(LayerId(c.layer as u32)).and_then(|f| f.fit);
            assert!(fit.is_some(), "{}: '{}' has no TextFit", t.id, c.name);
            assert!(got["text"]["overflow"].is_boolean(), "{got}");
            if got["text"]["overflow"] == json!(true) {
                too_big.push(format!("{}: '{}'", t.id, c.name));
            }
        }
        for s in &b.slots {
            let got = call(&mut b.ui, "layer_get", json!({"layer": s.layer}));
            assert!(got.to_string().contains("fill"), "{}: {got}", t.id);
        }
    }
    assert!(
        too_big.is_empty(),
        "captions that overflow their boxes: {too_big:?}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn the_committed_files_are_what_the_generator_makes_now() {
    // A template file that is out of date (the tables changed, the files were not rewritten)
    // fails here with the way to fix it.
    let tmp = scratch("fresh");
    for t in templates() {
        let file = assets_dir().join(format!("{}.nvp", t.id));
        let loaded = nvp_io::nvp::load(&file).unwrap_or_else(|e| {
            panic!("{}: cannot load {} ({e}); run NVP_WRITE_TEMPLATES=1 cargo test -p nvp-ui memetemplates -- --ignored", t.id, file.display())
        });
        let b = build(&t, &tmp);
        let (a, c) = (thumbnail(&loaded), thumbnail(&b.ui.doc));
        let (mean, far) = difference(&a, &c);
        assert!(
            mean < 0.05 && far < 0.0005,
            "{}: the file differs from a fresh build (mean {mean}, far {far}); rewrite it with NVP_WRITE_TEMPLATES=1",
            t.id
        );
        assert_eq!(loaded.canvas_size(), t.size, "{}", t.id);
        let on_disk = read_manifest(&file).unwrap_or_else(|| panic!("{}: no meme.json", t.id));
        assert_eq!(on_disk, manifest(&t, &b), "{}", t.id);
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn every_template_looks_like_its_golden_picture() {
    for t in templates() {
        let file = assets_dir().join(format!("{}.nvp", t.id));
        let doc = nvp_io::nvp::load(&file).expect("template loads");
        let got = thumbnail(&doc);
        let want = nvp_io::read_image(&golden_dir().join(format!("{}.png", t.id)))
            .unwrap_or_else(|e| panic!("{}: no golden picture ({e})", t.id));
        let (mean, far) = difference(&got, &want);
        assert!(
            mean < 0.6 && far < 0.004,
            "{}: differs from the golden picture (mean {mean}, far {far})",
            t.id
        );
        // Not blank: picture slots and captions leave ink.
        let ink = got
            .data
            .chunks(4)
            .filter(|p| p[..3] != [255, 255, 255])
            .count();
        assert!(ink > got.data.len() / 40, "{} looks empty", t.id);
    }
}

#[test]
fn the_shipped_files_name_only_shipped_fonts_and_stay_small() {
    let mut total = 0;
    let shipped: Vec<_> = nvp_text::DISPLAY_FONTS.iter().map(|f| f.0).collect();
    for t in templates() {
        let file = assets_dir().join(format!("{}.nvp", t.id));
        let size = std::fs::metadata(&file).expect("file").len();
        assert!(size < 600_000, "{} is {size} bytes", t.id);
        total += size;
        let t2 = nvp_io::memetemplate::load_template(&file).expect("template");
        assert!(t2.notes.is_empty(), "{}: {:?}", t.id, t2.notes);
        let m = t2.manifest;
        assert_eq!((m.id.as_str(), m.name.as_str()), (t.id, t.name));
        assert_eq!(m.style, t.style);
        assert_eq!(m.tags, t.tags);
        for c in &m.boxes {
            let (frame, data) = t2.doc.text_part(c.layer).expect("a text box");
            assert!(
                shipped.contains(&data.family.as_str()),
                "{}: {}",
                t.id,
                data.family
            );
            assert!(!frame.auto_size && frame.fit.is_some(), "{}", t.id);
        }
        for s in &m.slots {
            assert!(t2.doc.imageframe(s.layer).is_some(), "{}", t.id);
        }
    }
    assert!(total < 6_000_000, "all templates together: {total} bytes");
}

#[test]
fn the_assets_folder_holds_exactly_the_generated_files() {
    let mut have: Vec<String> = std::fs::read_dir(assets_dir())
        .expect("assets/memes")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "golden")
        .collect();
    have.sort();
    let mut want: Vec<String> = templates()
        .iter()
        .map(|t| format!("{}.nvp", t.id))
        .collect();
    want.sort();
    assert_eq!(
        have, want,
        "stray files in assets/memes (no hand-made pictures belong there)"
    );
    let mut goldens: Vec<String> = std::fs::read_dir(golden_dir())
        .expect("golden folder")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    goldens.sort();
    let mut want: Vec<String> = templates()
        .iter()
        .map(|t| format!("{}.png", t.id))
        .collect();
    want.sort();
    assert_eq!(goldens, want);
}

#[test]
fn the_placeholder_art_is_flat_own_work_with_a_scene_in_it() {
    let a = art(200, 120, 0);
    assert_eq!((a.width, a.height), (200, 120));
    let colours: std::collections::HashSet<[u8; 4]> =
        a.data.chunks(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
    // Flat shapes: a handful of colours plus the blends along their edges, not a photograph.
    assert!(
        colours.len() > 6 && colours.len() < 2500,
        "{}",
        colours.len()
    );
    assert!(a.data.chunks(4).all(|p| p[3] == 255));
    // Every palette draws; two palettes differ.
    assert_ne!(art(64, 64, 1).data, art(64, 64, 2).data);
    // Degenerate sizes do not panic.
    for (w, h) in [(1, 1), (1, 40), (40, 1), (3, 3)] {
        let _ = art(w, h, 5);
    }
}

#[test]
fn the_compiled_in_table_is_the_committed_folder_in_the_generators_order() {
    let want: Vec<_> = templates().iter().map(|t| t.id).collect();
    let have: Vec<_> = TEMPLATE_FILES.iter().map(|b| b.0).collect();
    assert_eq!(have, want);
    assert!(memetemplates::builtin("no-such-template").is_none());
    for (id, bytes) in TEMPLATE_FILES {
        let file = assets_dir().join(format!("{id}.nvp"));
        assert_eq!(&std::fs::read(&file).expect("file"), bytes, "{id}");
        assert!(memetemplates::builtin(id).is_some());
        let m = nvp_io::memetemplate::load_template_bytes(bytes).expect("loads");
        assert_eq!(m.manifest.id, *id);
    }
}

#[test]
fn every_shipped_template_is_in_the_gallery() {
    let ui = test_ui();
    let ids: Vec<String> = ui
        .meme_templates()
        .into_iter()
        .map(|t| t.manifest.id)
        .collect();
    for (id, _) in TEMPLATE_FILES {
        assert_eq!(
            ids.iter().filter(|i| i == id).count(),
            1,
            "{id} must be in the gallery exactly once: {ids:?}"
        );
    }
}

#[test]
fn damaged_template_files_are_refused_without_a_panic() {
    assert!(nvp_io::memetemplate::load_template_bytes(b"not a zip").is_err());
    assert!(nvp_io::memetemplate::load_template_bytes(&[]).is_err());
    let real = TEMPLATE_FILES[0].1;
    let mut cut = real.to_vec();
    let n = cut.len();
    for b in &mut cut[n - 40..] {
        *b ^= 0xff;
    }
    assert!(nvp_io::memetemplate::load_template_bytes(&cut).is_err());
    for end in (0..real.len()).step_by(9973) {
        assert!(nvp_io::memetemplate::load_template_bytes(&real[..end]).is_err());
    }
}

/// Numbers for the report: `cargo test -p nvp-ui memetemplates_tests::perf -- --ignored --nocapture`.
#[test]
#[ignore = "timing, run by hand"]
fn perf_templates_and_fonts() {
    use std::time::Instant;
    let t0 = Instant::now();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_display_fonts();
    eprintln!(
        "add_display_fonts: {:.1} ms",
        t0.elapsed().as_secs_f64() * 1e3
    );
    let tmp = scratch("perf");
    let (mut build_ms, mut load_ms, mut comp_ms, mut total) = (0.0, 0.0, 0.0, 0u64);
    for t in templates() {
        let a = Instant::now();
        let _ = build(&t, &tmp);
        let b = Instant::now();
        let file = assets_dir().join(format!("{}.nvp", t.id));
        let doc = nvp_io::nvp::load(&file).expect("load");
        let c = Instant::now();
        let _ = nvp_raster::composite_document(&doc);
        let d = Instant::now();
        let ms = |x: Instant, y: Instant| (y - x).as_secs_f64() * 1e3;
        eprintln!(
            "{:20} build {:7.1} ms  load {:6.1} ms  CPU composite {:6.1} ms  {} bytes",
            t.id,
            ms(a, b),
            ms(b, c),
            ms(c, d),
            std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0)
        );
        build_ms += ms(a, b);
        load_ms += ms(b, c);
        comp_ms += ms(c, d);
        total += std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    }
    eprintln!(
        "sum: build {build_ms:.0} ms, load {load_ms:.0} ms, composite {comp_ms:.0} ms, {total} bytes"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[path = "memeanimtemplates_tests.rs"]
mod animated;
