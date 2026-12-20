//! The built-in meme templates, compiled into the program.
//!
//! Each template is a `.nvp` document made by the generator in `memetemplates_tests.rs` (own
//! placeholder art, no photographs) with one extra zip entry, `meme.json`, that names the caption
//! boxes and picture slots (`nvp_io::memetemplate` reads them). This module only hands out the bytes.

/// An embedded file as a plain slice (an array reference does not coerce inside a tuple).
const fn slice<const N: usize>(bytes: &'static [u8; N]) -> &'static [u8] {
    bytes
}

macro_rules! files {
    ($($id:literal),* $(,)?) => {
        &[$(($id, slice(include_bytes!(concat!("../../../assets/memes/", $id, ".nvp"))))),*]
    };
}

/// Every shipped template as `(id, .nvp bytes with the meme.json entry)`, in the order the
/// gallery shows them. The gallery (`memeui::TEMPLATE_FILES`) is this table.
pub const TEMPLATE_FILES: &[(&str, &[u8])] = files![
    "top-bottom",
    "top-bottom-wide",
    "caption-bar-above",
    "caption-bar-below",
    "black-frame-title",
    "rows-no-yes",
    "grid-2x2",
    "four-step-ladder",
    "pair-with-title",
    "labelled-picture",
    "speech-bubble",
    "three-panel-strip",
    "before-after",
    "subtitle-bottom",
];

macro_rules! animated_files {
    ($($id:literal),* $(,)?) => {
        &[$(($id, slice(include_bytes!(concat!("../../../assets/memes-animated/", $id, ".nvp"))))),*]
    };
}

/// The shipped ANIMATED templates as `(id, .nvp bytes with the meme.json entry)`: a static
/// layout with an animation on its captions, and an animated sticker. Made by the generator in
/// `memeanimtemplates_tests.rs`; the gallery lists them after the static ones.
pub const ANIMATED_FILES: &[(&str, &[u8])] = animated_files![
    "top-bottom-pop",
    "subtitle-typed",
    "caption-bar-shake",
    "before-after-slide",
    "black-frame-wave",
    "round-sticker-pulse",
];

/// The shipped template with this id.
pub fn builtin(id: &str) -> Option<&'static [u8]> {
    TEMPLATE_FILES
        .iter()
        .chain(ANIMATED_FILES.iter())
        .find(|f| f.0 == id)
        .map(|f| f.1)
}
