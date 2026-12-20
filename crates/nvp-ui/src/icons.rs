//! Interface icons: own work (MIT, see assets/icons/LICENSES.md), written by
//! `tools/icons/make_icons.py` into `assets/icons/glyphs/`, embedded in the binary and rasterised
//! by egui_extras (resvg) at the size they are shown, so they stay sharp on HiDPI.
//!
//! Every icon has two masters: one drawn on a 16 grid (used when the icon covers 18 physical
//! pixels or fewer) and one on a 24 grid, plus an "active" form of the 24 master (bodies solid)
//! for the chosen tool. The master is picked by PHYSICAL pixels, so a 20 pt icon on a 1.5x
//! monitor (30 px) uses the 24 master and a 14 pt one on a 1x monitor the 16 master.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use egui::{Color32, Image, Vec2};

use crate::persona::Tool;

/// Which drawing of an icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Master {
    /// The 16 grid master (stroke 1.5 on the half-pixel lattice).
    Small,
    /// The 24 grid master (stroke 2).
    Large,
    /// The 24 grid master with solid bodies: the chosen tool.
    Active,
}

impl Master {
    pub const ALL: [Master; 3] = [Master::Small, Master::Large, Master::Active];

    fn word(self) -> &'static str {
        match self {
            Master::Small => "16",
            Master::Large => "24",
            Master::Active => "active",
        }
    }
}

/// Icons covering this many physical pixels or fewer use the 16 grid master.
pub const SMALL_MASTER_UP_TO: f32 = 18.0;

macro_rules! icons {
    ($($v:ident => $f:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($v,)*
        }

        impl Icon {
            pub const ALL: &'static [Icon] = &[$(Icon::$v,)*];

            /// The file name (without `.svg`) in `assets/icons/glyphs/<master>/`.
            pub fn name(self) -> &'static str {
                match self {
                    $(Icon::$v => $f,)*
                }
            }

            /// The SVG as written by `tools/icons/make_icons.py` (with `currentColor`).
            pub fn source(self, master: Master) -> &'static str {
                match (self, master) {
                    $(
                        (Icon::$v, Master::Small) => {
                            include_str!(concat!("../../../assets/icons/glyphs/16/", $f, ".svg"))
                        }
                        (Icon::$v, Master::Large) => {
                            include_str!(concat!("../../../assets/icons/glyphs/24/", $f, ".svg"))
                        }
                        (Icon::$v, Master::Active) => include_str!(concat!(
                            "../../../assets/icons/glyphs/24-active/",
                            $f,
                            ".svg"
                        )),
                    )*
                }
            }
        }
    };
}

icons! {
    ActualSize => "actual-size",
    Adjustment => "adjustment",
    Apply => "apply",
    Artboard => "artboard",
    BlurBrush => "blur-brush",
    Brush => "brush",
    Burn => "burn",
    CloneStamp => "clone-stamp",
    ColourReplace => "colour-replace",
    Corner => "corner",
    Crop => "crop",
    Delete => "delete",
    Dodge => "dodge",
    Duplicate => "duplicate",
    Eraser => "eraser",
    Eye => "eye",
    EyeOff => "eye-off",
    Eyedropper => "eyedropper",
    File => "file",
    Fill => "fill",
    Fit => "fit",
    FlipH => "flip-horizontal",
    FlipV => "flip-vertical",
    Folder => "folder",
    FolderOpen => "folder-open",
    Fx => "fx",
    Group => "group",
    Hand => "hand",
    Heal => "heal",
    Picture => "image",
    Knife => "knife",
    Lasso => "lasso",
    Liquify => "liquify",
    LiveFilter => "live-filter",
    Lock => "lock",
    LockOpen => "lock-open",
    MagicWand => "magic-wand",
    Magnet => "magnet",
    Magnifier => "magnifier",
    Marquee => "marquee",
    Mask => "mask",
    MeshWarp => "mesh-warp",
    Move => "move",
    MoveDown => "move-down",
    MoveUp => "move-up",
    NewLayer => "new-layer",
    Node => "node",
    Patch => "patch",
    Pen => "pen",
    Pencil => "pencil",
    Perspective => "perspective",
    PictureFrame => "picture-frame",
    Plus => "plus",
    QuickSelect => "quick-select",
    RedEye => "red-eye",
    Reset => "reset",
    Rotate => "rotate",
    Save => "save",
    SaveAs => "save-as",
    Scissors => "scissors",
    PuppetPin => "puppet-pin",
    Bone => "bone",
    Shape => "shape",
    ShapeBuilder => "shape-builder",
    SharpenBrush => "sharpen-brush",
    Slice => "slice",
    Smudge => "smudge",
    Sponge => "sponge",
    SpotHeal => "spot-heal",
    Table => "table",
    Text => "text",
    TextFrame => "text-frame",
    TextOnPath => "text-on-path",
    ZoomIn => "zoom-in",
    ZoomOut => "zoom-out",
}

/// Physical pixels per point of the window, as f32 bits (1.0 until the first frame sets it).
static PIXELS_PER_POINT: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// Tells the icons how many physical pixels a point covers (called once per frame), so they
/// pick the master that suits the real size on screen.
pub fn set_pixels_per_point(ppp: f32) {
    if ppp.is_finite() && ppp > 0.0 {
        PIXELS_PER_POINT.store(ppp.to_bits(), Ordering::Relaxed);
    }
}

pub(crate) fn pixels_per_point() -> f32 {
    f32::from_bits(PIXELS_PER_POINT.load(Ordering::Relaxed))
}

/// The master for an icon `size` points square at `ppp` physical pixels per point.
pub fn master_for(size: f32, ppp: f32, active: bool) -> Master {
    if active {
        Master::Active
    } else if size * ppp <= SMALL_MASTER_UP_TO {
        Master::Small
    } else {
        Master::Large
    }
}

/// The SVG text the program hands to the rasteriser: `currentColor` becomes white (so
/// `Image::tint` can colour it), and in the high-contrast look the quieter parts (50 % and 32 %)
/// are drawn at full strength.
pub fn prepared(source: &str, high_contrast: bool) -> String {
    let mut svg = source.replace("currentColor", "#ffffff");
    if high_contrast {
        for quiet in ["0.5", "0.32"] {
            for attr in ["stroke-opacity", "fill-opacity"] {
                svg = svg.replace(&format!("{attr}=\"{quiet}\""), &format!("{attr}=\"1\""));
            }
        }
    }
    svg
}

impl Icon {
    fn bytes(self, master: Master, high_contrast: bool) -> &'static [u8] {
        type Table = HashMap<(Icon, Master), Vec<u8>>;
        static NORMAL: OnceLock<Table> = OnceLock::new();
        static CONTRAST: OnceLock<Table> = OnceLock::new();
        let make = |hc: bool| -> Table {
            let mut t = HashMap::new();
            for &i in Icon::ALL {
                for m in Master::ALL {
                    t.insert((i, m), prepared(i.source(m), hc).into_bytes());
                }
            }
            t
        };
        let table = if high_contrast {
            CONTRAST.get_or_init(|| make(true))
        } else {
            NORMAL.get_or_init(|| make(false))
        };
        table.get(&(self, master)).map_or(&[], Vec::as_slice)
    }

    fn picture(self, size: f32, tint: Color32, active: bool) -> Image<'static> {
        let master = master_for(size, pixels_per_point(), active);
        let hc = crate::theme::mode() == crate::theme::Mode::HighContrast;
        let uri = format!(
            "bytes://icon/{}-{}{}.svg",
            self.name(),
            master.word(),
            if hc { "-hc" } else { "" }
        );
        Image::from_bytes(uri, self.bytes(master, hc))
            .fit_to_exact_size(Vec2::splat(size))
            .tint(crate::theme::adapt(tint))
    }

    /// An image of this icon, `size` points square, in `tint`.
    pub fn image(self, size: f32, tint: Color32) -> Image<'static> {
        self.picture(size, tint, false)
    }

    /// The active form (solid bodies), for the chosen tool on its neutral selection tile.
    pub fn image_active(self, size: f32, tint: Color32) -> Image<'static> {
        self.picture(size, tint, true)
    }
}

impl Tool {
    pub fn icon(self) -> Icon {
        match self {
            Tool::Move => Icon::Move,
            Tool::Artboard => Icon::Artboard,
            Tool::Node => Icon::Node,
            Tool::Corner => Icon::Corner,
            Tool::Pen => Icon::Pen,
            Tool::Pencil => Icon::Pencil,
            Tool::Shape => Icon::Shape,
            Tool::Text => Icon::Text,
            Tool::Eyedropper => Icon::Eyedropper,
            Tool::Crop => Icon::Crop,
            Tool::Marquee => Icon::Marquee,
            Tool::Lasso => Icon::Lasso,
            Tool::MagicWand => Icon::MagicWand,
            Tool::Brush => Icon::Brush,
            Tool::Eraser => Icon::Eraser,
            Tool::CloneStamp => Icon::CloneStamp,
            Tool::Heal => Icon::Heal,
            Tool::Dodge => Icon::Dodge,
            Tool::Burn => Icon::Burn,
            Tool::Sponge => Icon::Sponge,
            Tool::Smudge => Icon::Smudge,
            Tool::BlurBrush => Icon::BlurBrush,
            Tool::SharpenBrush => Icon::SharpenBrush,
            Tool::RedEye => Icon::RedEye,
            Tool::SpotHeal => Icon::SpotHeal,
            Tool::Patch => Icon::Patch,
            Tool::Liquify => Icon::Liquify,
            Tool::ColourReplace => Icon::ColourReplace,
            Tool::Fill => Icon::Fill,
            Tool::Hand => Icon::Hand,
            Tool::TextFrame => Icon::TextFrame,
            Tool::Table => Icon::Table,
            Tool::PictureFrame => Icon::PictureFrame,
            Tool::ShapeBuilder => Icon::ShapeBuilder,
            Tool::TextOnPath => Icon::TextOnPath,
            Tool::Slice => Icon::Slice,
            Tool::Knife => Icon::Knife,
            Tool::Scissors => Icon::Scissors,
            Tool::Pin => Icon::PuppetPin,
            Tool::Bone => Icon::Bone,
            Tool::QuickSelect => Icon::QuickSelect,
            Tool::Perspective => Icon::Perspective,
            Tool::MeshWarp => Icon::MeshWarp,
        }
    }
}

/// The program's own icon , in its own colours, `size` points square.
pub fn app_icon(size: f32) -> Image<'static> {
    Image::from_bytes(
        "bytes://norsevecpixel-app.svg",
        include_bytes!("../../../assets/icons/own/app.svg").as_slice(),
    )
    .fit_to_exact_size(Vec2::splat(size))
}

/// The "Norse Vecpixel" wordmark (made by `tools/make_logo.py`), `height` points high, in the
/// colours for the current look (light letters on the dark and high-contrast looks; rose and
/// plum letters in the Rose pack, see `rose_wordmark`).
pub fn wordmark(height: f32) -> Image<'static> {
    use crate::theme::{Look, Mode};
    let (uri, bytes): (&str, &'static [u8]) = match (crate::theme::look(), crate::theme::mode()) {
        (Look::Rose, Mode::Light) => ("bytes://norsevecpixel-logo-rose.svg", rose_wordmark(false)),
        (Look::Rose, Mode::Dark) => (
            "bytes://norsevecpixel-logo-rose-dark.svg",
            rose_wordmark(true),
        ),
        (_, Mode::Light) => (
            "bytes://norsevecpixel-logo.svg",
            include_bytes!("../../../assets/branding/norsevecpixel-logo.svg"),
        ),
        _ => (
            "bytes://norsevecpixel-logo-dark.svg",
            include_bytes!("../../../assets/branding/norsevecpixel-logo-dark.svg"),
        ),
    };
    // The files are about 5.6 times as wide as they are high.
    Image::from_bytes(uri, bytes).fit_to_exact_size(Vec2::new(height * WORDMARK_ASPECT, height))
}

/// Width / height of the wordmark files.
pub const WORDMARK_ASPECT: f32 = 872.7 / 155.4;

/// The fill colours of the three words of the Norse Vecpixel wordmark files and what the Rose pack
/// draws instead: deep plum, raspberry and rose on blush; blush white, rose and pale pink on
/// plum. The outlines are the same, only the three fills are swapped (no font is needed).
const ROSE_FILLS_LIGHT: [(&str, &str); 3] = [
    ("#14213d", "#2b1221"),
    ("#1e6b3a", "#9c2560"),
    ("#4cc26b", "#c2457a"),
];
const ROSE_FILLS_DARK: [(&str, &str); 3] = [
    ("#f2efe6", "#f8eef4"),
    ("#3ca55f", "#d9609b"),
    ("#7ee095", "#ffa8cf"),
];

/// The wordmark recoloured for the Rose pack (`dark`: the variant for dark surfaces), made
/// once from the brand files.
fn rose_wordmark(dark: bool) -> &'static [u8] {
    static LIGHT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    static DARK: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let (cell, source, fills): (_, &str, _) = if dark {
        (
            &DARK,
            include_str!("../../../assets/branding/norsevecpixel-logo-dark.svg"),
            &ROSE_FILLS_DARK,
        )
    } else {
        (
            &LIGHT,
            include_str!("../../../assets/branding/norsevecpixel-logo.svg"),
            &ROSE_FILLS_LIGHT,
        )
    };
    cell.get_or_init(|| recolour_svg(source, fills).into_bytes())
        .as_slice()
}

/// `svg` with each `fill="from"` replaced by `fill="to"`.
fn recolour_svg(svg: &str, fills: &[(&str, &str)]) -> String {
    fills.iter().fold(svg.to_string(), |s, (from, to)| {
        s.replace(&format!("fill=\"{from}\""), &format!("fill=\"{to}\""))
    })
}

/// The "Norse RustGuard" wordmark (the crash guard the program is built with, `crates/nvp-guard`;
/// files copied from that project's `branding/` folder with the empty margin cut off), `height`
/// points high, in the colours for the current look.
pub fn rustguard_wordmark(height: f32) -> Image<'static> {
    let (uri, bytes): (&str, &'static [u8]) = match crate::theme::mode() {
        crate::theme::Mode::Light => (
            "bytes://norse-rustguard-logo.svg",
            include_bytes!("../../../assets/branding/norse-rustguard-logo.svg"),
        ),
        _ => (
            "bytes://norse-rustguard-logo-dark.svg",
            include_bytes!("../../../assets/branding/norse-rustguard-logo-dark.svg"),
        ),
    };
    Image::from_bytes(uri, bytes).fit_to_exact_size(Vec2::new(height * RUSTGUARD_ASPECT, height))
}

/// Width / height of the Norse RustGuard wordmark files.
pub const RUSTGUARD_ASPECT: f32 = 1048.0 / 116.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws `svg` at `px` x `px` and returns the alpha of every pixel.
    fn draw(svg: &[u8], px: u32) -> Vec<u8> {
        let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default())
            .expect("the icon parses");
        let mut map = resvg::tiny_skia::Pixmap::new(px, px).expect("pixmap");
        let s = tree.size();
        let t =
            resvg::tiny_skia::Transform::from_scale(px as f32 / s.width(), px as f32 / s.height());
        resvg::render(&tree, t, &mut map.as_mut());
        map.pixels().iter().map(|p| p.alpha()).collect()
    }

    #[test]
    fn every_icon_is_a_usable_svg_without_currentcolor_left() {
        for &icon in Icon::ALL {
            for m in Master::ALL {
                for hc in [false, true] {
                    let text = std::str::from_utf8(icon.bytes(m, hc)).expect("utf-8");
                    assert!(text.contains("<svg"), "{} {m:?} is not an svg", icon.name());
                    assert!(!text.contains("currentColor"), "{} {m:?}", icon.name());
                }
            }
        }
    }

    #[test]
    fn every_icon_parses_and_draws_something_at_16_and_24_px_from_both_masters() {
        for &icon in Icon::ALL {
            for m in Master::ALL {
                for hc in [false, true] {
                    for px in [16, 24] {
                        let alpha = draw(icon.bytes(m, hc), px);
                        let inked = alpha.iter().filter(|&&a| a > 96).count();
                        let n = (px * px) as usize;
                        // Something clearly visible, and not a filled square either.
                        assert!(
                            inked >= n / 25,
                            "{} {m:?} hc={hc} at {px} px draws almost nothing ({inked})",
                            icon.name()
                        );
                        assert!(
                            inked <= n * 3 / 4,
                            "{} {m:?} hc={hc} at {px} px is a blob ({inked})",
                            icon.name()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_master_is_chosen_by_physical_pixels() {
        // 14 pt on a 1x monitor: the 16 grid master; on the 1.5x monitor (21 px) the 24 one.
        assert_eq!(master_for(14.0, 1.0, false), Master::Small);
        assert_eq!(master_for(14.0, 1.5, false), Master::Large);
        // The tool column (20 pt) never uses the 16 master, an 18 px icon does.
        assert_eq!(master_for(20.0, 1.0, false), Master::Large);
        assert_eq!(master_for(12.0, 1.5, false), Master::Small);
        assert_eq!(master_for(12.0, 1.5, true), Master::Active);
        // The stroke is not thinned any more: the masters keep their own weight.
        assert!(
            prepared(Icon::Brush.source(Master::Small), false).contains("stroke-width=\"1.5\"")
        );
        assert!(prepared(Icon::Brush.source(Master::Large), false).contains("stroke-width=\"2\""));
    }

    #[test]
    fn the_masters_are_the_files_the_generator_writes() {
        for &icon in Icon::ALL {
            assert!(
                icon.source(Master::Small).contains("viewBox=\"0 0 16 16\""),
                "{icon:?}"
            );
            assert!(
                icon.source(Master::Large).contains("viewBox=\"0 0 24 24\""),
                "{icon:?}"
            );
            assert!(
                icon.source(Master::Active)
                    .contains("viewBox=\"0 0 24 24\""),
                "{icon:?}"
            );
        }
        // Every file in the folder has a variant (none left behind unused).
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/glyphs/24");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .expect("glyph folder")
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter_map(|n| n.strip_suffix(".svg").map(str::to_string))
            .collect();
        files.sort();
        let mut names: Vec<String> = Icon::ALL.iter().map(|i| i.name().to_string()).collect();
        names.sort();
        assert_eq!(files, names);
    }

    #[test]
    fn high_contrast_draws_the_quiet_parts_at_full_strength() {
        let src = Icon::Artboard.source(Master::Large);
        assert!(src.contains("stroke-opacity=\"0.5\""));
        let hc = prepared(src, true);
        assert!(!hc.contains("-opacity=\"0.5\"") && !hc.contains("-opacity=\"0.32\""));
        let ghost = prepared(Icon::Slice.source(Master::Large), true);
        assert!(!ghost.contains("fill-opacity=\"0.32\""));
        // The normal look keeps the hierarchy.
        assert!(prepared(src, false).contains("stroke-opacity=\"0.5\""));
    }

    #[test]
    fn the_active_form_has_more_ink_than_the_outline_for_solid_tools() {
        for tool in [Tool::Brush, Tool::Eraser, Tool::Move, Tool::Pen, Tool::Text] {
            let icon = tool.icon();
            let ink = |m| {
                draw(icon.bytes(m, false), 30)
                    .iter()
                    .map(|&a| a as u32)
                    .sum::<u32>()
            };
            let (outline, active) = (ink(Master::Large), ink(Master::Active));
            if tool == Tool::Text {
                // Text has no body: the active form is the same drawing.
                assert_eq!(outline, active);
            } else {
                assert!(active > outline, "{tool:?}: {active} <= {outline}");
            }
        }
    }

    /// The Rose wordmark swaps every green (and the navy) of the brand files for rose and plum,
    /// keeps the outlines, reads on the Rose panels, and the Frost/Navy files stay as they are.
    #[test]
    fn the_rose_wordmark_is_recoloured_and_readable() {
        use crate::theme::{Look, Mode, Tokens, contrast};
        let hex = |s: &str| {
            let v = u32::from_str_radix(&s[1..], 16).unwrap_or(0);
            egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
        };
        for (dark, fills, source) in [
            (
                false,
                &ROSE_FILLS_LIGHT,
                include_str!("../../../assets/branding/norsevecpixel-logo.svg"),
            ),
            (
                true,
                &ROSE_FILLS_DARK,
                include_str!("../../../assets/branding/norsevecpixel-logo-dark.svg"),
            ),
        ] {
            let rose = String::from_utf8(rose_wordmark(dark).to_vec()).unwrap_or_default();
            assert_eq!(rose.len(), source.len(), "only the colours change");
            let panel = Tokens::pack(Look::Rose, if dark { Mode::Dark } else { Mode::Light }).panel;
            for (from, to) in fills {
                assert_eq!(
                    source.matches(&format!("fill=\"{from}\"")).count(),
                    1,
                    "{from}"
                );
                assert!(!rose.contains(from), "{from} left in the Rose wordmark");
                assert!(rose.contains(&format!("fill=\"{to}\"")));
                assert!(
                    contrast(hex(to), panel) >= 4.0,
                    "{to} on the Rose panel: {}",
                    contrast(hex(to), panel)
                );
            }
            // No green left: in every fill green is not the largest channel.
            for part in rose.split("fill=\"#").skip(1) {
                let c = hex(&format!("#{}", &part[..6]));
                assert!(c.g() < c.r(), "a green fill {c:?}");
            }
            let tree = resvg::usvg::Tree::from_str(&rose, &resvg::usvg::Options::default());
            assert!(tree.is_ok(), "the recoloured file still parses");
        }
    }

    #[test]
    fn the_wordmark_files_have_the_size_the_program_expects() {
        for text in [
            include_str!("../../../assets/branding/norsevecpixel-logo.svg"),
            include_str!("../../../assets/branding/norsevecpixel-logo-dark.svg"),
        ] {
            let vb = text
                .split("viewBox=\"")
                .nth(1)
                .and_then(|r| r.split('"').next());
            let n: Vec<f32> = vb
                .unwrap_or_default()
                .split(' ')
                .filter_map(|v| v.parse().ok())
                .collect();
            assert_eq!(n.len(), 4);
            assert!((n[2] / n[3] - WORDMARK_ASPECT).abs() < 0.05, "{n:?}");
            assert!(text.contains("<title>Norse Vecpixel logo</title>"));
        }
    }

    #[test]
    fn the_rustguard_wordmark_files_have_the_size_the_program_expects() {
        for text in [
            include_str!("../../../assets/branding/norse-rustguard-logo.svg"),
            include_str!("../../../assets/branding/norse-rustguard-logo-dark.svg"),
        ] {
            let vb = text
                .split("viewBox=\"")
                .nth(1)
                .and_then(|r| r.split('"').next());
            let n: Vec<f32> = vb
                .unwrap_or_default()
                .split(' ')
                .filter_map(|v| v.parse().ok())
                .collect();
            assert_eq!(n.len(), 4);
            assert!((n[2] / n[3] - RUSTGUARD_ASPECT).abs() < 0.01, "{n:?}");
            assert!(text.contains("<title>Norse RustGuard logo</title>"));
        }
    }

    #[test]
    fn every_tool_has_an_icon() {
        for persona in crate::Persona::ALL {
            for &tool in persona.tools() {
                assert!(Icon::ALL.contains(&tool.icon()), "{tool:?}");
            }
        }
        // Every tool, also the ones no persona shows by default, and each its own picture.
        let mut seen = std::collections::HashMap::new();
        for tool in Tool::ALL {
            let icon = tool.icon();
            assert!(Icon::ALL.contains(&icon), "{tool:?}");
            if let Some(other) = seen.insert(icon, tool) {
                panic!("{tool:?} and {other:?} share the icon {}", icon.name());
            }
        }
    }
}
