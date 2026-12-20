//! Memes from animated pictures: turn the frame layers of an opened GIF, APNG or animated WebP
//! into a timeline, and put caption boxes on any open document. Reference: docs/MEMES.md,
//! "Memes from animated pictures".

use nvp_core::meme::CaptionStyle;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

static STYLE_IDS: &[&str] = &[
    "classic",
    "condensed",
    "headline",
    "bar",
    "subtitle",
    "comic",
    "plain",
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "meme_use_as_animation",
        group: Group::Edit,
        summary: "Turn the frame layers of an opened GIF, APNG or animated WebP into a timeline.",
        help: "file_open puts an animated picture in as one layer per frame, named like \
               'Frame 3 (40 ms)'. This makes them a frame layer called Animation (a group of \
               cels with an exposure sheet) and sets the timeline so every frame shows for its \
               own delay: the frame rate is the coarsest one that gives every delay a whole \
               number of frames (at most 100 per second; a delay of 0 counts as 100 ms), the \
               length is the sum of the delays and it loops. After that captions added with \
               meme_captions_add stay on every frame and meme_export_animated plays the picture \
               at its own speed. One undo step. Answers the group, the frames, the frame rate and \
               the length in seconds.",
        params: &[],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_use_as_animation,
    },
    Spec {
        name: "meme_captions_add",
        group: Group::Edit,
        summary: "Put caption boxes (top and bottom) on the open document and make it a meme.",
        help: "For a picture or an opened animation that is no meme yet. Adds two caption boxes \
               named top and bottom (fixed text frames that fit their words, above all layers) \
               in `style` (default classic) and sets the words from captions (first = top, \
               second = bottom; empty boxes show a greyed hint). After this meme_caption_set, \
               meme_style_set and meme_animate work on the document. Refused when the document \
               already has caption boxes. One undo step. Answers the box ids.",
        params: &[
            Param::opt(
                "captions",
                Ty::Strings,
                "One or two captions: top, then bottom.",
            ),
            Param::opt(
                "style",
                Ty::Enum(STYLE_IDS),
                "Caption style. Default classic.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_captions_add,
    },
];

fn meme_use_as_animation(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let mut made = None;
    let mut failed = None;
    ui.api_run(|ui| match ui.meme_use_as_animation() {
        Ok(c) => made = Some(c),
        Err(e) => failed = Some(e),
    })
    .or_else(|e| if failed.is_some() { Ok(()) } else { Err(e) })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    let c = made.ok_or_else(|| ApiError::new("nothing was made"))?;
    Ok(Out::json(json!({
        "ok": true,
        "group": c.group.0,
        "frames": c.frames,
        "fps": (c.fps * 100.0).round() / 100.0,
        "seconds": (c.seconds * 1000.0).round() / 1000.0,
    })))
}

fn meme_captions_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let texts: Vec<String> = a
        .strings("captions")
        .unwrap_or_default()
        .into_iter()
        .map(str::to_string)
        .collect();
    if texts
        .iter()
        .any(|t| t.chars().count() > nvp_core::MAX_TEXT_CHARS)
    {
        return Err(ApiError::new("a caption is far too long"));
    }
    let style = a
        .text("style")
        .unwrap_or(CaptionStyle::ALL[0].id)
        .to_string();
    let mut ids = Vec::new();
    let mut failed = None;
    ui.api_run(|ui| match ui.meme_add_captions(&texts, &style) {
        Ok(v) => ids = v,
        Err(e) => failed = Some(e),
    })
    .or_else(|e| if failed.is_some() { Ok(()) } else { Err(e) })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    Ok(Out::json(json!({"ok": true, "boxes": ids, "style": style})))
}
