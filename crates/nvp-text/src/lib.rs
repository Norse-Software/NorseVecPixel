//! Text: finding the fonts installed on the system, shaping and laying out a string, and drawing
//! it to pixels (with outline and drop shadow). The same code makes the picture for the screen
//! and for export, so they always match.

mod animate;
mod edit;
mod fit;
mod fonts;
mod hyphen;
mod layout;
mod render;
mod table;
mod textpath;
mod textshape;

pub use edit::{
    Motion, Rect, Selection, TextLayout, text_layout, text_layout_chain, text_layout_in,
};
pub use fit::{clear_fit_cache, fitted, fitted_size};
pub use fonts::{DISPLAY_FONTS, FontLibrary};
pub use hyphen::{text_breaks, word_breaks};
pub use layout::supported_features_for as supported_features;
pub use render::{
    Rendered, TextError, TextFont, TextGlyph, TextRuns, ViewPicture, coloured_paths, outline_paths,
    padding, render, render_all, render_chain, render_in, render_in_view, text_runs,
};
pub use table::{TABLE_PAD, TableLayout, render_table, render_table_in_view, table_layout};
pub use textpath::{PathMapper, path_mapper};
