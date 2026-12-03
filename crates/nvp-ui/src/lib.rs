//! UI shell: personas (Vector, Pixel, Layout, Export), dockable panels, tools and shortcuts.
//!
//! The UI owns no document logic: every change goes through `nvp_core::Command`.

mod aboutui;
mod aiedit;
mod aiplugin;
mod aiui;
mod anglewheel;
pub mod api;
mod app;
mod appearanceui;
mod arrangeui;
mod artboards;
mod batch;
mod blendui;
mod brushlib;
mod brushui;
mod builderui;
mod canvas;
mod channelsui;
mod clipboardui;
mod colorui;
mod colourbookui;
#[cfg(test)]
mod colourfield_tests;
mod colourpanel;
mod compsui;
mod crop;
mod curve_editor;
#[cfg(test)]
mod deselect_tests;
mod detail;
mod detailtiles;
mod dialogshell;
mod docsave;
mod editmenu;
mod effectsui;
#[cfg(test)]
mod esc_tests;
mod exportdialog;
mod exportsize;
pub mod exportui;
mod extraops;
mod eyedropper;
mod fieldsui;
mod filebrowser;
mod fillhandles;
mod fillui;
mod flarehandle;
mod floating;
#[cfg(test)]
mod floating_tests;
mod focusring;
mod fontmgrui;
mod fontsize;
mod fontstats;
mod framesui;
mod freexf;
mod freqsepui;
mod gradientui;
mod guardio;
pub mod headless;
mod helpui;
mod icons;
mod imageframeui;
mod indexedui;
mod inputmon;
pub mod isolate;
pub mod keymap;
mod keysui;
mod labui;
mod layermenu;
#[cfg(test)]
mod layerpanel_tests;
mod layertree;
mod layout;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod liquify_tests;
mod liquifyui;
mod livegroupui;
mod lutui;
mod macrorun;
mod macrosui;
mod menus;
mod mergeui;
mod modeui;
#[cfg(test)]
mod movefocus_tests;
mod mover;
mod newdoc;
mod pagesui;
#[cfg(test)]
mod paintroom_tests;
mod palette;
mod panels;
mod patchui;
mod pathfinderui;
mod pathops2ui;
mod pathopsui;
mod pathtool;
mod pdfui;
mod penmap;
mod pensmooth;
#[cfg(test)]
mod penstroke_tests;
#[cfg(test)]
mod perfstudy_tests;
mod persona;
mod plugincmd;
mod pluginsui;
mod portal;
mod prefsui;
mod printui;
mod quickselui;
mod rawui;
mod recent;
mod recentui;
mod recovery;
#[cfg(test)]
mod rename_tests;
mod reportui;
mod resourcesui;
mod rulers;
mod selection;
mod selectui;
mod selmask;
mod selmove;
mod service;
mod settings;
mod shiftline;
pub mod slider;
mod smartui;
mod snap;
mod snapbutton;
mod snapshotsui;
mod statusmsg;
mod strokeui;
mod stylesui;
mod svgimport;
#[cfg(test)]
mod svgmarkers_tests;
#[cfg(test)]
mod svgsymbols_tests;
mod swatches;
mod symboloverrides;
mod symbolsui;
mod symmetryui;
mod sysclip;
pub mod tablet;
mod tableui;
mod tabs;
#[cfg(test)]
mod textclick_tests;
mod textpathui;
mod textui;
#[cfg(test)]
mod textwindow_tests;
mod theme;
mod thumbs;
mod toolbrush;
mod topbar;
mod typoui;
mod uifont;
mod uitext;
mod updateui;
mod vectorui;
mod viewaids;
mod viewspin;
#[cfg(test)]
mod viewspin_tests;
mod warpui;
mod workspaces;
mod xfbox;
mod xfdeform;
#[cfg(test)]
mod xfrotate_tests;

pub use app::{open_at_start, run};
pub use persona::{Persona, Tool};
