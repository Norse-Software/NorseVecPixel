//! UI shell: personas (Vector, Pixel, Layout), dockable panels, tools and shortcuts.
//!
//! The UI owns no document logic: every change goes through `nvp_core::Command`.

mod aboutui;
mod aiedit;
mod aiplugin;
mod aistore;
mod aiui;
mod anglewheel;
pub mod animtemplates;
pub mod animui;
pub mod api;
mod app;
mod appearanceui;
mod arrangeui;
mod artboards;
mod audioplay;
mod audioui;
mod aurora;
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
mod datamergeui;
mod datamergewin;
#[cfg(test)]
mod deletegroup_tests;
#[cfg(test)]
mod deselect_tests;
mod detail;
mod detailtiles;
mod dialogshell;
mod docsave;
mod editmenu;
pub mod effectexamples;
#[cfg(test)]
mod effectexamples_tests;
mod effectmask;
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
mod flightui;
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
mod gpulost;
mod gradientui;
#[cfg(test)]
mod groupscale_tests;
mod guardio;
pub mod headless;
mod helpui;
#[cfg(test)]
mod i18n_tests;
mod icons;
mod imageframeui;
mod indexedui;
mod inputmon;
#[cfg(test)]
mod invertmask_tests;
pub mod isolate;
pub mod keymap;
mod keysui;
mod labui;
mod lang;
#[cfg(test)]
mod lasso_tests;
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
mod memeanimshare;
mod memeanimui;
mod memegif;
mod memeshare;
pub mod memestyles;
pub mod memetemplates;
#[cfg(test)]
mod memetemplates_tests;
mod memeui;
mod menus;
mod mergepics;
mod mergeui;
mod modeui;
#[cfg(test)]
mod movefocus_tests;
mod mover;
mod newdoc;
mod padmap;
mod pagesui;
mod paintlayer;
#[cfg(test)]
mod paintlayer_tests;
#[cfg(test)]
mod paintroom_tests;
mod palette;
mod panels;
mod patchui;
mod pathfinderui;
mod pathops2ui;
mod pathopsui;
mod pathtool;
mod pdfimportui;
mod pdfui;
mod pencurve;
mod penmap;
mod pensmooth;
#[cfg(test)]
mod penstroke_tests;
mod pentabletui;
#[cfg(test)]
mod perfstudy_tests;
mod persona;
mod placement;
#[cfg(test)]
mod placement_tests;
mod plugincmd;
mod pluginsui;
#[cfg(test)]
mod pluginv2_tests;
mod portal;
mod prefsui;
mod printui;
#[cfg(test)]
mod qa6_tests;
mod quickloop;
mod quickselui;
mod ramprev;
mod rawui;
mod recent;
mod recentui;
mod recovery;
#[cfg(test)]
mod rename_tests;
pub mod renderqueue;
#[cfg(test)]
mod renderqueue_tests;
mod reportui;
mod resourcesui;
mod rulers;
mod sceneui;
pub mod script;
mod scriptui;
mod selection;
mod selectui;
mod selmask;
mod selmove;
mod service;
mod settings;
#[cfg(test)]
mod sharp_tests;
mod sharpui;
mod shiftline;
pub mod slider;
mod smartui;
mod snap;
mod snapbutton;
mod snapshotsui;
mod statusmsg;
mod stickerui;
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
mod tablefeat;
pub mod tablet;
mod tableui;
mod tabs;
#[cfg(test)]
mod textclick_tests;
mod textpathui;
#[cfg(test)]
mod textpick_tests;
#[cfg(test)]
mod texttyping_tests;
mod textui;
#[cfg(test)]
mod textwindow_tests;
mod theme;
mod thumbs;
mod toolbrush;
mod topbar;
mod touchgest;
mod typoui;
mod uifont;
mod uitext;
mod undoorder;
#[cfg(test)]
mod undoorder_tests;
mod updateui;
mod vectorui;
mod viewaids;
mod viewspin;
#[cfg(test)]
mod viewspin_tests;
mod warpui;
mod welcomeui;
mod workspaces;
mod x11pen;
mod xfbox;
mod xfdeform;
#[cfg(test)]
mod xfrotate_tests;

pub use app::{open_at_start, run};
pub use persona::{Persona, Tool};
