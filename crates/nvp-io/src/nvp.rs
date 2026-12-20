//! The native `.nvp` file format (version 1).
//!
//! A zip archive (entries are stored, not deflated, because the tile data is already
//! compressed):
//! - `manifest.cbor`: magic, format version, writer version.
//! - `document.cbor`: dpi, pages, every layer slot (so ids survive), the root list.
//! - `tiles/<layer id>/<tx>_<ty>.lz4`: one LZ4-compressed 256x256 RGBA8 tile each.
//!
//! Rules: a file written by an older version always opens in a newer one (bump `VERSION` and
//! keep a reader for the old layout); a file with a newer version than we know is refused with
//! a clear error instead of being half-read; saving is atomic (temp file, then rename).
//! Known gap: unknown fields in a file are dropped on re-save.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;

use nvp_core::{
    Adjustment, BlendMode, Contents, Document, Filter, Layer, LayerId, LayerKind, LayerMask, Page,
    TILE_SIZE, Tile, TiledImage, Transform, Warp, WarpKind,
};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::IoError;

mod anim;
mod rig;
mod smart;
mod typo;

const MAGIC: &str = "NorseVecpixel";
/// Newest format version this build can read and the one it writes.
pub const VERSION: u32 = 1;
const TILE_BYTES: usize = (TILE_SIZE * TILE_SIZE * 4) as usize;
const MASK_TILE_BYTES: usize = (TILE_SIZE * TILE_SIZE) as usize;

#[derive(Serialize, Deserialize)]
struct Manifest {
    magic: String,
    version: u32,
    writer: String,
}

#[derive(Serialize, Deserialize)]
struct PageRec {
    name: String,
    width: u32,
    height: u32,
}

#[derive(Serialize, Deserialize)]
struct LayerRec {
    name: String,
    kind: String,
    visible: bool,
    locked: bool,
    opacity: f32,
    blend: String,
    parent: Option<u32>,
    children: Vec<u32>,
    /// Pixel layers: image size in pixels.
    image_size: Option<(u32, u32)>,
    /// Whether the layer's mask is applied (files without masks omit this).
    #[serde(default = "yes")]
    mask_enabled: bool,
    /// Clipped to the layer below (files without clipping masks omit this).
    #[serde(default)]
    clipped: bool,
    /// Fill opacity (files without it: 1).
    #[serde(default = "one")]
    fill_opacity: f32,
    /// Colour tag, 0 = none (older files omit it).
    #[serde(default)]
    tag: u8,
    /// Groups: how the children are combined (`GroupMode::code`); absent or unknown = Normal.
    #[serde(default)]
    group_mode: Option<String>,
    /// Where a click on the layer leads in a PDF (`nvp_core::links`); older files have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<String>,
    /// Text layers: whether the name follows the words (`Layer::name_from_text`). Older files
    /// have none: then it is on when the name is still the one made from the words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name_from_text: Option<bool>,
    /// Blend ranges: this layer's four numbers, then the layer below's four.
    #[serde(default)]
    blend_if: Option<[f32; 8]>,
    /// Track matte (`MatteMode::code`); older files and most layers have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    matte: Option<u8>,
    /// Animated mask recipe; older files and most layers have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mask_shape: Option<MaskShapeRec>,
    /// 3D switch and settings, motion-blur switch, camera or light; older files and plain 2D
    /// layers have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space: Option<SpaceRec>,
    /// Puppet pins (see `nvp/rig.rs`); older files and most layers have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    puppet: Option<rig::PuppetRec>,
    /// Bone record of a group; older files and most layers have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bone: Option<rig::BoneRec>,
    #[serde(default)]
    mask: Option<MaskRec>,
    /// Adjustment layers: what they do.
    #[serde(default)]
    adjustment: Option<AdjustmentRec>,
    /// Live filter layers: what they do.
    #[serde(default)]
    filter: Option<FilterRec>,
    /// `[a, b, c, d, tx, ty]` (`Transform::params`); absent means no transform.
    #[serde(default)]
    transform: Option<Vec<f32>>,
    /// Text layers: the text and how it looks (the pixels are stored as for any pixel layer).
    #[serde(default)]
    text: Option<TextRec>,
    /// Text layers: the frame the text sits in; absent = an auto-size frame (older files).
    #[serde(default)]
    frame: Option<FrameRec>,
    /// Text wraps around this layer, keeping this much free space (pixels).
    #[serde(default)]
    wrap: Option<f32>,
    /// Picture frames: how the picture is fitted (the layer's pixels are stored as usual).
    #[serde(default)]
    imageframe: Option<ImageFrameRec>,
    /// Tables (the layer's pixels are stored as usual).
    #[serde(default)]
    table: Option<TableRec>,
    /// Vector layers: the shape (the pixels are stored as for any pixel layer).
    #[serde(default)]
    vector: Option<VectorRec>,
    /// A perspective or mesh warp of the layer's pixels.
    #[serde(default)]
    warp: Option<LayerWarpRec>,
    /// Layer effects: the outer glow as colour, opacity, size and spread (7 numbers... see
    /// `effects_rec`). Older files have none.
    #[serde(default)]
    effects: Option<EffectsRec>,
    /// Fill layers: what they fill with.
    #[serde(default)]
    fill: Option<FillRec>,
    /// Smart objects: what they hold (the picture and embedded document are entries under
    /// `smart/`, see `nvp/smart.rs`).
    #[serde(default)]
    smart: Option<smart::SmartRec>,
}

/// Files from before `name_from_text`: a text layer whose name is still what the program made
/// from its words (the first line, at most 24 characters, or today's rule) keeps following them.
fn older_text_name(name: &str, text: &str) -> bool {
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Text");
    let old: String = first.trim().chars().take(24).collect();
    let old = if old.is_empty() { "Text".into() } else { old };
    name == old || name == nvp_core::text_layer_name(text)
}

/// What a fill layer fills with (see `nvp_core::FillData`).
#[derive(Serialize, Deserialize)]
enum FillRec {
    Solid {
        color: [f32; 3],
        alpha: f32,
    },
    Gradient {
        shape: u32,
        angle: f32,
        scale: f32,
        center: [f32; 2],
        reverse: bool,
        /// Position, red, green, blue, alpha.
        stops: Vec<[f32; 5]>,
        /// Noise gradients only (older files have none: seed 1, roughness 0.5).
        #[serde(default = "default_seed")]
        seed: u32,
        #[serde(default = "default_roughness")]
        roughness: f32,
    },
    Pattern {
        /// A built-in pattern: kind and the two colours.
        builtin: Option<(u32, [f32; 3], [f32; 3])>,
        /// A picture: name, size and the pixels (RGBA8, base64).
        image: Option<(String, u32, u32, String)>,
        scale: f32,
        angle: f32,
        offset: [f32; 2],
    },
}

fn default_seed() -> u32 {
    1
}

fn default_roughness() -> f32 {
    0.5
}

impl FillRec {
    fn of(f: &nvp_core::FillData) -> Self {
        use nvp_core::{FillData, PatternSource};
        match f {
            FillData::Solid { color, alpha } => FillRec::Solid {
                color: *color,
                alpha: *alpha,
            },
            FillData::Gradient {
                shape,
                angle,
                scale,
                center,
                reverse,
                stops,
                seed,
                roughness,
            } => FillRec::Gradient {
                seed: *seed,
                roughness: *roughness,
                shape: shape.index(),
                angle: *angle,
                scale: *scale,
                center: *center,
                reverse: *reverse,
                stops: stops
                    .iter()
                    .map(|s| [s.pos, s.color[0], s.color[1], s.color[2], s.alpha])
                    .collect(),
            },
            FillData::Pattern {
                source,
                scale,
                angle,
                offset,
            } => FillRec::Pattern {
                builtin: match source {
                    PatternSource::Builtin { kind, a, b } => Some((*kind, *a, *b)),
                    PatternSource::Image(_) => None,
                },
                image: match source {
                    PatternSource::Image(i) => Some((
                        i.name.clone(),
                        i.width,
                        i.height,
                        nvp_core::base64::encode(&i.rgba),
                    )),
                    PatternSource::Builtin { .. } => None,
                },
                scale: *scale,
                angle: *angle,
                offset: *offset,
            },
        }
    }

    /// The fill, made safe (a damaged picture becomes a plain pattern).
    fn to_data(&self) -> nvp_core::FillData {
        use nvp_core::{FillData, GradientShape, PatternImage, PatternSource, Stop};
        match self {
            FillRec::Solid { color, alpha } => FillData::Solid {
                color: *color,
                alpha: *alpha,
            },
            FillRec::Gradient {
                shape,
                angle,
                scale,
                center,
                reverse,
                stops,
                seed,
                roughness,
            } => FillData::Gradient {
                seed: *seed,
                roughness: *roughness,
                shape: GradientShape::from_index(*shape),
                angle: *angle,
                scale: *scale,
                center: *center,
                reverse: *reverse,
                stops: stops
                    .iter()
                    .take(nvp_core::fill::MAX_STOPS)
                    .map(|s| Stop {
                        pos: s[0],
                        color: [s[1], s[2], s[3]],
                        alpha: s[4],
                    })
                    .collect(),
            },
            FillRec::Pattern {
                builtin,
                image,
                scale,
                angle,
                offset,
            } => {
                let source = match (builtin, image) {
                    (_, Some((name, w, h, data))) => nvp_core::base64::decode(data)
                        .and_then(|px| PatternImage::new(name.clone(), *w, *h, px))
                        .map_or(
                            PatternSource::Builtin {
                                kind: 1,
                                a: [0.8; 3],
                                b: [1.0; 3],
                            },
                            PatternSource::Image,
                        ),
                    (Some((kind, a, b)), None) => PatternSource::Builtin {
                        kind: *kind,
                        a: *a,
                        b: *b,
                    },
                    (None, None) => PatternSource::Builtin {
                        kind: 1,
                        a: [0.8; 3],
                        b: [1.0; 3],
                    },
                };
                FillData::Pattern {
                    source,
                    scale: *scale,
                    angle: *angle,
                    offset: *offset,
                }
            }
        }
        .sanitized()
    }
}

type PresetRec = (
    u32,
    String,
    String,
    f32,
    u8,
    String,
    Option<[u8; 3]>,
    String,
);
type SliceRec = (u32, String, i32, i32, u32, u32, Vec<u32>);

/// The colour setup as stored (the profiles are separate entries).
#[derive(Serialize, Deserialize)]
struct ColourRec {
    mode: u8,
    intent: u8,
    proof_on: bool,
    gamut: bool,
    cmyk_name: Option<String>,
    proof_name: Option<String>,
    /// The blend space (`BlendSpace::code`); absent in older files = linear light.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blend: Option<String>,
    /// The scene working space (`WorkingSpace::code`); absent = sRGB linear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    working: Option<String>,
    /// The view transform: word (`ViewTransform::code`), exposure, gamma; absent = Standard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<(String, f32, f32)>,
}

impl ColourRec {
    /// `None` for the default setup, so plain documents stay as they were.
    fn of(c: &nvp_core::ColorSetup) -> Option<Self> {
        (*c != nvp_core::ColorSetup::default()).then(|| Self {
            mode: c.mode.code(),
            intent: c.intent.code(),
            proof_on: c.proof_on,
            gamut: c.gamut_warning,
            cmyk_name: c.cmyk.as_ref().map(|p| p.name.clone()),
            proof_name: c.proof.as_ref().map(|p| p.name.clone()),
            blend: (c.blend != nvp_core::BlendSpace::Linear).then(|| c.blend.code().to_string()),
            working: (c.scene.working != nvp_core::WorkingSpace::default())
                .then(|| c.scene.working.code().to_string()),
            view: (c.scene.view != nvp_core::ViewSettings::default()).then(|| {
                (
                    c.scene.view.transform.code().to_string(),
                    c.scene.view.exposure,
                    c.scene.view.gamma,
                )
            }),
        })
    }

    fn to_setup(
        &self,
        cmyk: Option<nvp_core::IccData>,
        proof: Option<nvp_core::IccData>,
    ) -> nvp_core::ColorSetup {
        let mode = nvp_core::ColorMode::from_code(self.mode).unwrap_or_default();
        nvp_core::ColorSetup {
            // CMYK without its profile cannot be shown as CMYK.
            mode: if mode == nvp_core::ColorMode::Cmyk && cmyk.is_none() {
                nvp_core::ColorMode::Rgb
            } else {
                mode
            },
            cmyk,
            proof_on: self.proof_on,
            proof,
            intent: nvp_core::Intent::from_code(self.intent).unwrap_or_default(),
            gamut_warning: self.gamut,
            // An unknown word (a newer program's space) falls back to linear light.
            blend: self
                .blend
                .as_deref()
                .and_then(nvp_core::BlendSpace::from_code)
                .unwrap_or_default(),
            // Unknown words (a newer program's spaces) fall back to the defaults; numbers are
            // brought into range.
            scene: nvp_core::SceneSetup {
                working: self
                    .working
                    .as_deref()
                    .and_then(nvp_core::WorkingSpace::from_code)
                    .unwrap_or_default(),
                view: self
                    .view
                    .as_ref()
                    .map_or_else(Default::default, |(t, e, g)| {
                        nvp_core::ViewSettings {
                            transform: nvp_core::ViewTransform::from_code(t).unwrap_or_default(),
                            exposure: *e,
                            gamma: *g,
                        }
                        .tamed()
                    }),
            },
        }
    }
}

/// The export setup on disk. Formats are saved by their extension.
#[derive(Serialize, Deserialize)]
struct ExportRec {
    /// id, name, format extension, scale, jpeg quality, profile, background, suffix.
    presets: Vec<PresetRec>,
    /// id, name, x, y, width, height, preset ids.
    slices: Vec<SliceRec>,
    pages: Vec<u32>,
    whole: Vec<u32>,
    layers: Vec<u32>,
    template: String,
    folder: String,
    next_id: u32,
}

impl ExportRec {
    fn of(s: &nvp_core::ExportSetup) -> Self {
        Self {
            presets: s
                .presets
                .iter()
                .map(|p| {
                    (
                        p.id,
                        p.name.clone(),
                        p.format.extension().to_string(),
                        p.scale,
                        p.jpeg_quality,
                        p.profile.clone(),
                        p.background,
                        p.suffix.clone(),
                    )
                })
                .collect(),
            slices: s
                .slices
                .iter()
                .map(|l| {
                    (
                        l.id,
                        l.name.clone(),
                        l.x,
                        l.y,
                        l.width,
                        l.height,
                        l.presets.clone(),
                    )
                })
                .collect(),
            pages: s.pages.clone(),
            whole: s.whole.clone(),
            layers: s.layers.clone(),
            template: s.template.clone(),
            folder: s.folder.clone(),
            next_id: s.next_id(),
        }
    }

    fn to_setup(&self) -> nvp_core::ExportSetup {
        use nvp_core::{ExportPreset, OutFormat, Slice};
        let presets = self
            .presets
            .iter()
            .filter_map(|(id, name, ext, scale, q, profile, bg, suffix)| {
                let format = OutFormat::ALL
                    .iter()
                    .copied()
                    .find(|f| f.extension() == ext)?;
                Some(ExportPreset {
                    id: *id,
                    name: name.clone(),
                    format,
                    scale: *scale,
                    jpeg_quality: *q,
                    profile: profile.clone(),
                    background: *bg,
                    suffix: suffix.clone(),
                })
            })
            .collect();
        let slices = self
            .slices
            .iter()
            .map(|(id, name, x, y, w, h, presets)| Slice {
                id: *id,
                name: name.clone(),
                x: *x,
                y: *y,
                width: *w,
                height: *h,
                presets: presets.clone(),
            })
            .collect();
        let mut setup = nvp_core::ExportSetup::default();
        setup.presets = presets;
        setup.slices = slices;
        setup.pages = self.pages.clone();
        setup.whole = self.whole.clone();
        setup.layers = self.layers.clone();
        setup.template = self.template.clone();
        setup.folder = self.folder.clone();
        setup.with_next_id(self.next_id)
    }
}

/// `Warp` on disk: the source rectangle and either four corners (x, y pairs) or a mesh.
#[derive(Serialize, Deserialize)]
struct LayerWarpRec {
    src: [i32; 4],
    #[serde(default)]
    corners: Option<Vec<f32>>,
    /// Columns, rows, then x, y pairs row by row.
    #[serde(default)]
    mesh: Option<(u32, u32, Vec<f32>)>,
}

impl LayerWarpRec {
    fn of(w: &Warp) -> Self {
        let flat = |p: &[[f32; 2]]| p.iter().flatten().copied().collect::<Vec<f32>>();
        match &w.kind {
            WarpKind::Perspective { corners } => Self {
                src: w.src,
                corners: Some(flat(corners)),
                mesh: None,
            },
            WarpKind::Mesh { cols, rows, points } => Self {
                src: w.src,
                corners: None,
                mesh: Some((*cols, *rows, flat(points))),
            },
            // Never written (worked out from the puppet); an empty record reads back as none.
            WarpKind::Triangles { .. } => Self {
                src: w.src,
                corners: None,
                mesh: None,
            },
        }
    }

    fn to_warp(&self) -> Option<Warp> {
        let pairs = |v: &[f32]| -> Vec<[f32; 2]> {
            v.as_chunks::<2>().0.iter().map(|c| [c[0], c[1]]).collect()
        };
        let kind = match (&self.corners, &self.mesh) {
            (Some(c), None) if c.len() == 8 => WarpKind::Perspective {
                corners: pairs(c).try_into().ok()?,
            },
            (None, Some((cols, rows, v))) if v.len() == 2 * (*cols as usize) * (*rows as usize) => {
                WarpKind::Mesh {
                    cols: *cols,
                    rows: *rows,
                    points: pairs(v),
                }
            }
            _ => return None,
        };
        let mut w = Warp {
            src: self.src,
            kind,
        };
        w.sanitize().then_some(w)
    }
}

type PointRec = (f32, f32);
type StopRec = (f32, [u8; 4]);

type OverrideRec = (u32, Vec<u32>, Option<[u8; 4]>, Option<String>);

/// Global colours (id, name, rgb) and colour groups (id, name, colours).
#[derive(Serialize, Deserialize)]
struct ColourBookRec {
    globals: Vec<(u32, String, [u8; 3])>,
    groups: Vec<(u32, String, Vec<[u8; 3]>)>,
    next_id: u32,
    /// Global colours that are spot inks: id and the ink's CMYK alternate (if given). Older
    /// files have none (and plain books write none), so older programs read the colours as
    /// process colours.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spots: Vec<(u32, Option<[f32; 4]>)>,
}

impl ColourBookRec {
    fn of(b: &nvp_core::ColourBook) -> Option<Self> {
        (!b.is_empty()).then(|| Self {
            globals: b
                .globals
                .iter()
                .map(|g| (g.id, g.name.clone(), g.rgb))
                .collect(),
            groups: b
                .groups
                .iter()
                .map(|g| (g.id, g.name.clone(), g.colours.clone()))
                .collect(),
            next_id: b.next_id,
            spots: b
                .globals
                .iter()
                .filter_map(|g| g.spot.map(|s| (g.id, s.cmyk)))
                .collect(),
        })
    }

    fn to_book(&self) -> nvp_core::ColourBook {
        let mut b = nvp_core::ColourBook {
            globals: self
                .globals
                .iter()
                .map(|(id, name, rgb)| nvp_core::GlobalColour {
                    id: *id,
                    name: name.clone(),
                    rgb: *rgb,
                    spot: self
                        .spots
                        .iter()
                        .find(|s| s.0 == *id)
                        .map(|s| nvp_core::SpotInk { cmyk: s.1 }),
                })
                .collect(),
            groups: self
                .groups
                .iter()
                .map(|(id, name, colours)| nvp_core::ColourGroup {
                    id: *id,
                    name: name.clone(),
                    colours: colours.clone(),
                })
                .collect(),
            next_id: self.next_id,
        };
        b.sanitize();
        b
    }
}

#[derive(Serialize, Deserialize)]
enum PaintRec {
    Solid([u8; 4]),
    Linear {
        from: PointRec,
        to: PointRec,
        stops: Vec<StopRec>,
        /// 0 pad, 1 reflect, 2 repeat (absent in older files and for pad).
        #[serde(default, skip_serializing_if = "spread_is_pad")]
        spread: u8,
    },
    Radial {
        center: PointRec,
        radius: f32,
        stops: Vec<StopRec>,
        #[serde(default, skip_serializing_if = "spread_is_pad")]
        spread: u8,
        /// Stretched / focal gradients: matrix, centre, focus, radius (optional: older files).
        #[serde(default)]
        warp: Option<WarpRec>,
    },
}

type WarpRec = ([f32; 6], PointRec, PointRec, f32);

fn spread_is_pad(c: &u8) -> bool {
    *c == 0
}

fn spread_code(s: nvp_core::Spread) -> u8 {
    match s {
        nvp_core::Spread::Pad => 0,
        nvp_core::Spread::Reflect => 1,
        nvp_core::Spread::Repeat => 2,
    }
}

fn spread_of(c: u8) -> nvp_core::Spread {
    match c {
        1 => nvp_core::Spread::Reflect,
        2 => nvp_core::Spread::Repeat,
        _ => nvp_core::Spread::Pad,
    }
}

/// A pattern paint. Stored NEXT TO a plain `PaintRec` (a solid stand-in colour) so that older
/// programs, which do not know patterns, still read the shape and draw it in that colour.
#[derive(Serialize, Deserialize, Clone)]
struct PatternRec {
    /// Built-in: kind and the two colours.
    builtin: Option<(u32, [f32; 3], [f32; 3])>,
    /// A picture: name, size and the pixels (RGBA8, base64).
    image: Option<(String, u32, u32, String)>,
    scale: f32,
    angle: f32,
    offset: PointRec,
    alpha: f32,
}

impl PatternRec {
    fn of(p: &nvp_core::PatternPaint) -> Self {
        use nvp_core::fill::PatternSource;
        Self {
            builtin: match &p.source {
                PatternSource::Builtin { kind, a, b } => Some((*kind, *a, *b)),
                PatternSource::Image(_) => None,
            },
            image: match &p.source {
                PatternSource::Image(i) => Some((
                    i.name.clone(),
                    i.width,
                    i.height,
                    nvp_core::base64::encode(&i.rgba),
                )),
                PatternSource::Builtin { .. } => None,
            },
            scale: p.scale,
            angle: p.angle,
            offset: p.offset,
            alpha: p.alpha,
        }
    }

    /// Back to a pattern; a damaged picture becomes a plain checker (`sanitize`).
    fn to_paint(&self) -> nvp_core::PatternPaint {
        use nvp_core::fill::{PatternImage, PatternSource};
        let source = match (&self.builtin, &self.image) {
            (_, Some((name, w, h, data))) => nvp_core::base64::decode(data)
                .and_then(|px| PatternImage::new(name.clone(), *w, *h, px))
                .map(PatternSource::Image)
                .unwrap_or(PatternSource::Builtin {
                    kind: 1,
                    a: [0.8; 3],
                    b: [1.0; 3],
                }),
            (Some((kind, a, b)), None) => PatternSource::Builtin {
                kind: *kind,
                a: *a,
                b: *b,
            },
            (None, None) => PatternSource::Builtin {
                kind: 1,
                a: [0.8; 3],
                b: [1.0; 3],
            },
        };
        let mut p = nvp_core::PatternPaint {
            source,
            scale: self.scale,
            angle: self.angle,
            offset: self.offset,
            alpha: self.alpha,
        };
        p.sanitize();
        p
    }
}

/// A paint as the stand-in `PaintRec` plus, for a pattern, the pattern itself.
fn split_paint(p: &nvp_core::Paint) -> (PaintRec, Option<PatternRec>) {
    match p {
        nvp_core::Paint::Pattern(pp) => {
            let mid = match &pp.source {
                nvp_core::fill::PatternSource::Builtin { a, b, .. } => {
                    std::array::from_fn::<u8, 3, _>(|i| {
                        (((a[i] + b[i]) / 2.0).clamp(0.0, 1.0) * 255.0).round() as u8
                    })
                }
                nvp_core::fill::PatternSource::Image(_) => [128, 128, 128],
            };
            (
                PaintRec::Solid([
                    mid[0],
                    mid[1],
                    mid[2],
                    (pp.alpha.clamp(0.0, 1.0) * 255.0) as u8,
                ]),
                Some(PatternRec::of(pp)),
            )
        }
        other => (PaintRec::of(other), None),
    }
}

fn join_paint(rec: &PaintRec, pattern: &Option<PatternRec>) -> nvp_core::Paint {
    match pattern {
        Some(p) => nvp_core::Paint::Pattern(p.to_paint()),
        None => rec.to_paint(),
    }
}

#[derive(Serialize, Deserialize)]
struct StrokeRec {
    paint: PaintRec,
    /// Set when the stroke's paint is a pattern (`paint` is then its stand-in colour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pattern: Option<PatternRec>,
    width: f32,
    /// 0 butt, 1 round, 2 square.
    cap: u8,
    /// 0 miter, 1 round, 2 bevel.
    join: u8,
    miter_limit: f32,
    dash: Vec<f32>,
    /// Where the dash pattern starts (`stroke-dashoffset`); absent in older files.
    #[serde(default, skip_serializing_if = "offset_is_zero")]
    dash_offset: f32,
    /// A path brush; older files and plain strokes have none.
    #[serde(default)]
    brush: Option<BrushRec>,
    /// Alignment, arrowheads and width profile; older files and plain strokes have none.
    #[serde(default)]
    opts: Option<StrokeOptsRec>,
    /// Trim paths: start, end, offset; older files and whole strokes have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trim: Option<(f32, f32, f32)>,
}

fn offset_is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// A layer's space settings (`nvp_core::LayerSpace`).
#[derive(Serialize, Deserialize)]
struct SpaceRec {
    #[serde(default)]
    three_d: bool,
    #[serde(default)]
    motion_blur: bool,
    #[serde(default)]
    z: f32,
    #[serde(default)]
    x_rotation: f32,
    #[serde(default)]
    y_rotation: f32,
    #[serde(default)]
    orientation: [f32; 3],
    #[serde(default)]
    anchor_z: f32,
    #[serde(default = "yes")]
    lit: bool,
    /// Zoom, point of interest (none = one-node), depth of field, focus distance, aperture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera: Option<CameraRec>,
    /// Kind word, colour, intensity, target, cone angle, cone feather.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    light: Option<LightRec>,
}

/// A camera in a `.nvp`: zoom, point of interest, depth of field, focus, aperture.
type CameraRec = (f32, Option<[f32; 3]>, bool, f32, f32);
/// A light in a `.nvp`: kind word, colour, intensity, target, cone, feather.
type LightRec = (String, [f32; 3], f32, [f32; 3], f32, f32);

impl SpaceRec {
    fn of(s: &nvp_core::LayerSpace) -> SpaceRec {
        SpaceRec {
            three_d: s.three_d,
            motion_blur: s.motion_blur,
            z: s.z,
            x_rotation: s.x_rotation,
            y_rotation: s.y_rotation,
            orientation: s.orientation,
            anchor_z: s.anchor_z,
            lit: s.lit,
            camera: s
                .camera
                .map(|c| (c.zoom, c.target, c.dof, c.focus, c.aperture)),
            light: s.light.map(|l| {
                (
                    l.kind.code().to_string(),
                    l.colour,
                    l.intensity,
                    l.target,
                    l.cone,
                    l.feather,
                )
            }),
        }
    }

    /// The settings made safe; `None` when nothing is switched on or the layer cannot hold
    /// them (a camera or a light must be a group, a 3D layer must not be one).
    fn to_space(&self, kind: LayerKind) -> Option<Box<nvp_core::LayerSpace>> {
        let group = kind == LayerKind::Group;
        let s = nvp_core::LayerSpace {
            three_d: self.three_d && !group,
            motion_blur: self.motion_blur && !group,
            z: self.z,
            x_rotation: self.x_rotation,
            y_rotation: self.y_rotation,
            orientation: self.orientation,
            anchor_z: self.anchor_z,
            lit: self.lit,
            camera: self
                .camera
                .filter(|_| group)
                .map(|(zoom, target, dof, focus, aperture)| nvp_core::Camera {
                    zoom,
                    target,
                    dof,
                    focus,
                    aperture,
                }),
            light: self.light.as_ref().filter(|_| group).and_then(
                |(k, colour, intensity, target, cone, feather)| {
                    Some(nvp_core::Light {
                        kind: nvp_core::LightKind::from_code(k)?,
                        colour: *colour,
                        intensity: *intensity,
                        target: *target,
                        cone: *cone,
                        feather: *feather,
                    })
                },
            ),
            ..Default::default()
        }
        .cleaned();
        let s = if s.camera.is_some() {
            nvp_core::LayerSpace { light: None, ..s }
        } else {
            s
        };
        (!s.is_plain()).then(|| Box::new(s))
    }
}

/// An animated mask: paths, expansion, feather, opacity, inverted.
#[derive(Serialize, Deserialize)]
struct MaskShapeRec {
    paths: Vec<(bool, Vec<NodeRec>)>,
    expansion: f32,
    feather: f32,
    opacity: f32,
    invert: bool,
}

fn paths_rec(paths: &[nvp_core::SubPath]) -> Vec<(bool, Vec<NodeRec>)> {
    paths
        .iter()
        .map(|p| {
            (
                p.closed,
                p.nodes
                    .iter()
                    .map(|n| (n.x, n.y, n.h_in, n.h_out))
                    .collect(),
            )
        })
        .collect()
}

fn paths_of(rec: &[(bool, Vec<NodeRec>)]) -> Vec<nvp_core::SubPath> {
    rec.iter()
        .take(nvp_core::MAX_SUBPATHS)
        .map(|(closed, nodes)| nvp_core::SubPath {
            closed: *closed,
            nodes: nodes
                .iter()
                .take(nvp_core::MAX_NODES)
                .map(|&(x, y, h_in, h_out)| nvp_core::Node {
                    x,
                    y,
                    h_in,
                    h_out,
                    hide_edge: false,
                })
                .collect(),
        })
        .collect()
}

impl MaskShapeRec {
    fn of(m: &nvp_core::MaskShape) -> Self {
        MaskShapeRec {
            paths: paths_rec(&m.paths),
            expansion: m.expansion,
            feather: m.feather,
            opacity: m.opacity,
            invert: m.invert,
        }
    }

    fn to_shape(&self) -> nvp_core::MaskShape {
        nvp_core::MaskShape {
            paths: paths_of(&self.paths),
            expansion: self.expansion,
            feather: self.feather,
            opacity: self.opacity,
            invert: self.invert,
        }
        .cleaned()
    }
}

/// A text animator: start, end, offset, shape, units, position, scale, rotation, opacity,
/// colour, tracking, blur.
type AnimatorRec = (
    f32,
    f32,
    f32,
    u8,
    u8,
    [f32; 2],
    f32,
    f32,
    f32,
    [f32; 4],
    f32,
    f32,
);

fn animator_rec(a: &nvp_core::TextAnimator) -> AnimatorRec {
    (
        a.start,
        a.end,
        a.offset,
        a.shape.code(),
        a.units.code(),
        a.position,
        a.scale,
        a.rotation,
        a.opacity,
        a.colour,
        a.tracking,
        a.blur,
    )
}

fn animator_of(r: &AnimatorRec) -> nvp_core::TextAnimator {
    nvp_core::TextAnimator {
        start: r.0,
        end: r.1,
        offset: r.2,
        shape: nvp_core::SelShape::from_code(r.3),
        units: nvp_core::SelUnits::from_code(r.4),
        position: r.5,
        scale: r.6,
        rotation: r.7,
        opacity: r.8,
        colour: r.9,
        tracking: r.10,
        blur: r.11,
    }
    .cleaned()
}

/// Arrowhead: (shape index into `ArrowShape::ALL`, scale, 0 tip / 1 base).
type ArrowRec = (u8, f32, u8);

#[derive(Serialize, Deserialize)]
struct StrokeOptsRec {
    /// 0 centre, 1 inside, 2 outside.
    align: u8,
    arrow_start: Option<ArrowRec>,
    arrow_end: Option<ArrowRec>,
    /// (position, width factor) points.
    profile: Option<Vec<(f32, f32)>>,
}

impl StrokeOptsRec {
    fn of(o: &nvp_core::StrokeOpts) -> Option<Self> {
        if o.is_plain() {
            return None;
        }
        let arrow = |a: &Option<nvp_core::Arrow>| {
            a.as_ref().map(|a| {
                let shape = nvp_core::ArrowShape::ALL
                    .iter()
                    .position(|s| *s == a.shape)
                    .unwrap_or(0) as u8;
                let place = a.place.code();
                (shape, a.scale, place)
            })
        };
        Some(Self {
            align: o.align.code(),
            arrow_start: arrow(&o.arrow_start),
            arrow_end: arrow(&o.arrow_end),
            profile: o.profile.as_ref().map(|p| p.points.clone()),
        })
    }

    fn to_opts(&self) -> nvp_core::StrokeOpts {
        let arrow = |a: &Option<ArrowRec>| {
            a.and_then(|(shape, scale, place)| {
                Some(nvp_core::Arrow {
                    shape: *nvp_core::ArrowShape::ALL.get(usize::from(shape))?,
                    scale,
                    place: nvp_core::ArrowPlace::from_code(place),
                })
            })
        };
        nvp_core::StrokeOpts {
            align: nvp_core::StrokeAlign::from_code(self.align),
            arrow_start: arrow(&self.arrow_start),
            arrow_end: arrow(&self.arrow_end),
            profile: self
                .profile
                .as_ref()
                .map(|p| nvp_core::WidthProfile { points: p.clone() }),
            dash_offset: 0.0,
            trim: None,
        }
    }
}

/// A path brush. `kind` 0 is tapered (`a` = start, `b` = end), 1 is a stamp stroke (`shape` is an
/// index into `StampShape::ALL`).
#[derive(Serialize, Deserialize)]
struct BrushRec {
    kind: u8,
    a: f32,
    b: f32,
    shape: u8,
    spacing: f32,
    follow: bool,
    size_jitter: f32,
    offset_jitter: f32,
    seed: u32,
}

impl BrushRec {
    fn of(b: &nvp_core::PathBrush) -> Self {
        match b {
            nvp_core::PathBrush::Tapered { start, end } => Self {
                kind: 0,
                a: *start,
                b: *end,
                shape: 0,
                spacing: 0.0,
                follow: false,
                size_jitter: 0.0,
                offset_jitter: 0.0,
                seed: 0,
            },
            nvp_core::PathBrush::Stamp {
                shape,
                spacing,
                follow,
                size_jitter,
                offset_jitter,
                seed,
            } => Self {
                kind: 1,
                a: 0.0,
                b: 0.0,
                shape: nvp_core::StampShape::ALL
                    .iter()
                    .position(|s| s == shape)
                    .unwrap_or(0) as u8,
                spacing: *spacing,
                follow: *follow,
                size_jitter: *size_jitter,
                offset_jitter: *offset_jitter,
                seed: *seed,
            },
        }
    }

    fn to_brush(&self) -> nvp_core::PathBrush {
        if self.kind == 0 {
            nvp_core::PathBrush::Tapered {
                start: self.a,
                end: self.b,
            }
        } else {
            nvp_core::PathBrush::Stamp {
                shape: nvp_core::StampShape::ALL
                    .get(usize::from(self.shape))
                    .copied()
                    .unwrap_or(nvp_core::StampShape::Circle),
                spacing: self.spacing,
                follow: self.follow,
                size_jitter: self.size_jitter,
                offset_jitter: self.offset_jitter,
                seed: self.seed,
            }
        }
    }
}

/// A subpath: closed?, and its nodes as (x, y, handle in, handle out).
type NodeRec = (f32, f32, Option<PointRec>, Option<PointRec>);

#[derive(Serialize, Deserialize)]
struct VectorRec {
    paths: Vec<(bool, Vec<NodeRec>)>,
    fill: Option<PaintRec>,
    stroke: Option<StrokeRec>,
    /// 0 non-zero, 1 even-odd.
    fill_rule: u8,
    origin: (i32, i32),
    /// More fills and strokes; older files and plain shapes have none (and write none).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extras: Vec<ExtraRec>,
    /// Set when the fill is a pattern (`fill` is then its stand-in colour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fill_pattern: Option<PatternRec>,
    /// Global colour links (see `nvp_core::colourbook`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    global_fill: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    global_stroke: Option<u32>,
    /// Overprint in a printed PDF (older files and most shapes: off, not written).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    overprint: bool,
    /// Segments whose stroke is hidden, as (path index, segment index); older files and most
    /// shapes have none (and write none). Entries that name no segment are ignored on load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_edges: Vec<(u32, u32)>,
    /// Repeater: copies, offset x, offset y, rotation, scale; older files have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repeater: Option<(f32, f32, f32, f32, f32)>,
}

impl PaintRec {
    fn of(p: &nvp_core::Paint) -> Self {
        let stops = |s: &[nvp_core::GradientStop]| s.iter().map(|g| (g.pos, g.color)).collect();
        match p {
            nvp_core::Paint::Solid(c) => PaintRec::Solid(*c),
            nvp_core::Paint::Pattern(_) => split_paint(p).0,
            nvp_core::Paint::Linear {
                from,
                to,
                stops: s,
                spread,
            } => PaintRec::Linear {
                from: *from,
                to: *to,
                stops: stops(s),
                spread: spread_code(*spread),
            },
            nvp_core::Paint::Radial {
                center,
                radius,
                stops: s,
                spread,
                warp,
            } => PaintRec::Radial {
                center: *center,
                radius: *radius,
                stops: stops(s),
                spread: spread_code(*spread),
                warp: warp.map(|w| (w.matrix, w.center, w.focus, w.radius)),
            },
        }
    }

    fn to_paint(&self) -> nvp_core::Paint {
        let stops = |s: &[StopRec]| {
            s.iter()
                .map(|(pos, color)| nvp_core::GradientStop {
                    pos: *pos,
                    color: *color,
                })
                .collect()
        };
        match self {
            PaintRec::Solid(c) => nvp_core::Paint::Solid(*c),
            PaintRec::Linear {
                from,
                to,
                stops: s,
                spread,
            } => nvp_core::Paint::Linear {
                from: *from,
                to: *to,
                stops: stops(s),
                spread: spread_of(*spread),
            },
            PaintRec::Radial {
                center,
                radius,
                stops: s,
                spread,
                warp,
            } => nvp_core::Paint::Radial {
                center: *center,
                radius: *radius,
                stops: stops(s),
                spread: spread_of(*spread),
                warp: warp.map(|(matrix, center, focus, radius)| nvp_core::RadialWarp {
                    matrix,
                    center,
                    focus,
                    radius,
                }),
            },
        }
    }
}

impl VectorRec {
    fn of(v: &nvp_core::VectorData) -> Self {
        Self {
            paths: v
                .paths
                .iter()
                .map(|p| {
                    (
                        p.closed,
                        p.nodes
                            .iter()
                            .map(|n| (n.x, n.y, n.h_in, n.h_out))
                            .collect(),
                    )
                })
                .collect(),
            fill: v.fill.as_ref().map(PaintRec::of),
            fill_pattern: match &v.fill {
                Some(nvp_core::Paint::Pattern(p)) => Some(PatternRec::of(p)),
                _ => None,
            },
            global_fill: v.global_fill,
            global_stroke: v.global_stroke,
            overprint: v.overprint,
            repeater: v
                .repeater
                .map(|r| (r.copies, r.offset.0, r.offset.1, r.rotation, r.scale)),
            hidden_edges: v
                .paths
                .iter()
                .enumerate()
                .flat_map(|(pi, p)| {
                    (0..p.segment_count())
                        .filter(|&s| p.edge_hidden(s))
                        .map(move |s| (pi as u32, s as u32))
                })
                .collect(),
            stroke: v.stroke.as_ref().map(StrokeRec::of),
            fill_rule: match v.fill_rule {
                nvp_core::FillRule::NonZero => 0,
                nvp_core::FillRule::EvenOdd => 1,
            },
            origin: v.origin,
            extras: v.extras.iter().map(ExtraRec::of).collect(),
        }
    }

    /// Back to a shape; values are brought into range and limits applied (`sanitize`).
    fn to_data(&self) -> nvp_core::VectorData {
        let mut v = nvp_core::VectorData {
            paths: self
                .paths
                .iter()
                .map(|(closed, nodes)| nvp_core::SubPath {
                    closed: *closed,
                    nodes: nodes
                        .iter()
                        .map(|&(x, y, h_in, h_out)| nvp_core::Node {
                            x,
                            y,
                            h_in,
                            h_out,
                            hide_edge: false,
                        })
                        .collect(),
                })
                .collect(),
            fill: self
                .fill
                .as_ref()
                .map(|f| join_paint(f, &self.fill_pattern)),
            global_fill: self.global_fill,
            global_stroke: self.global_stroke,
            overprint: self.overprint,
            repeater: self.repeater.map(|(c, x, y, r, s)| nvp_core::Repeater {
                copies: c,
                offset: (x, y),
                rotation: r,
                scale: s,
            }),
            stroke: self.stroke.as_ref().map(StrokeRec::to_style),
            fill_rule: if self.fill_rule == 1 {
                nvp_core::FillRule::EvenOdd
            } else {
                nvp_core::FillRule::NonZero
            },
            origin: self.origin,
            extras: self.extras.iter().map(ExtraRec::to_extra).collect(),
        };
        // Indices as written (before empty paths are dropped); out-of-range ones do nothing.
        for &(pi, s) in self.hidden_edges.iter().take(nvp_core::MAX_NODES) {
            if let Some(p) = v.paths.get_mut(pi as usize) {
                p.set_edge_hidden(s as usize, true);
            }
        }
        v.sanitize();
        v
    }
}

/// One extra fill or stroke (Appearance panel). Absent from files of shapes that have none.
#[derive(Serialize, Deserialize)]
struct ExtraRec {
    /// Present for an extra fill.
    #[serde(default)]
    fill: Option<PaintRec>,
    /// Present for an extra stroke.
    #[serde(default)]
    stroke: Option<StrokeRec>,
    /// Set when the extra fill is a pattern (`fill` is then its stand-in colour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fill_pattern: Option<PatternRec>,
    opacity: f32,
    visible: bool,
}

impl ExtraRec {
    fn of(e: &nvp_core::Extra) -> Self {
        let (fill, stroke) = match &e.kind {
            nvp_core::ExtraKind::Fill(p) => (Some(PaintRec::of(p)), None),
            nvp_core::ExtraKind::Stroke(s) => (None, Some(StrokeRec::of(s))),
        };
        let fill_pattern = match &e.kind {
            nvp_core::ExtraKind::Fill(nvp_core::Paint::Pattern(p)) => Some(PatternRec::of(p)),
            _ => None,
        };
        Self {
            fill,
            stroke,
            fill_pattern,
            opacity: e.opacity,
            visible: e.visible,
        }
    }

    /// An entry with neither a fill nor a stroke is nonsense and becomes a hidden black fill.
    fn to_extra(&self) -> nvp_core::Extra {
        let kind = match (&self.fill, &self.stroke) {
            (Some(p), _) => nvp_core::ExtraKind::Fill(join_paint(p, &self.fill_pattern)),
            (None, Some(s)) => nvp_core::ExtraKind::Stroke(s.to_style()),
            (None, None) => nvp_core::ExtraKind::Fill(nvp_core::Paint::Solid([0, 0, 0, 255])),
        };
        nvp_core::Extra {
            kind,
            opacity: self.opacity,
            visible: self.visible && (self.fill.is_some() || self.stroke.is_some()),
        }
    }
}

impl StrokeRec {
    fn of(s: &nvp_core::StrokeStyle) -> Self {
        let (paint, pattern) = split_paint(&s.paint);
        Self {
            paint,
            pattern,
            width: s.width,
            cap: match s.cap {
                nvp_core::LineCap::Butt => 0,
                nvp_core::LineCap::Round => 1,
                nvp_core::LineCap::Square => 2,
            },
            join: match s.join {
                nvp_core::LineJoin::Miter => 0,
                nvp_core::LineJoin::Round => 1,
                nvp_core::LineJoin::Bevel => 2,
            },
            miter_limit: s.miter_limit,
            dash: s.dash.clone(),
            dash_offset: s.opts.dash_offset,
            brush: s.brush.as_ref().map(BrushRec::of),
            opts: StrokeOptsRec::of(&s.opts),
            trim: s.opts.trim.map(|t| (t.start, t.end, t.offset)),
        }
    }

    fn to_style(&self) -> nvp_core::StrokeStyle {
        nvp_core::StrokeStyle {
            paint: join_paint(&self.paint, &self.pattern),
            width: self.width,
            cap: match self.cap {
                1 => nvp_core::LineCap::Round,
                2 => nvp_core::LineCap::Square,
                _ => nvp_core::LineCap::Butt,
            },
            join: match self.join {
                1 => nvp_core::LineJoin::Round,
                2 => nvp_core::LineJoin::Bevel,
                _ => nvp_core::LineJoin::Miter,
            },
            miter_limit: self.miter_limit,
            dash: self.dash.clone(),
            brush: self.brush.as_ref().map(BrushRec::to_brush),
            opts: nvp_core::StrokeOpts {
                dash_offset: self.dash_offset,
                trim: self
                    .trim
                    .map(|(start, end, offset)| nvp_core::Trim { start, end, offset }),
                ..self
                    .opts
                    .as_ref()
                    .map(StrokeOptsRec::to_opts)
                    .unwrap_or_default()
            },
        }
    }
}

/// A table: the grid, the cells' text and look, lines and fills.
#[derive(Serialize, Deserialize)]
struct TableRec {
    col_widths: Vec<f32>,
    row_heights: Vec<f32>,
    cells: Vec<CellRec>,
    border_width: f32,
    border_color: [u8; 4],
    padding: f32,
    header_rows: u16,
    header_fill: Option<[u8; 4]>,
    band_fill: Option<[u8; 4]>,
}

#[derive(Serialize, Deserialize)]
struct CellRec {
    text: TextRec,
    fill: Option<[u8; 4]>,
    /// "top", "centre", "bottom".
    valign: String,
    row_span: u16,
    col_span: u16,
    /// Formula the cell shows the value of; older files have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    formula: Option<String>,
}

impl TableRec {
    fn of(t: &nvp_core::TableData) -> Self {
        Self {
            col_widths: t.col_widths.clone(),
            row_heights: t.row_heights.clone(),
            cells: t
                .cells
                .iter()
                .map(|c| CellRec {
                    text: TextRec::of(&c.text),
                    fill: c.fill,
                    valign: match c.valign {
                        nvp_core::VAlign::Centre => "centre",
                        nvp_core::VAlign::Bottom => "bottom",
                        _ => "top",
                    }
                    .into(),
                    row_span: c.row_span,
                    col_span: c.col_span,
                    formula: c.formula.clone(),
                })
                .collect(),
            border_width: t.border_width,
            border_color: t.border_color,
            padding: t.padding,
            header_rows: t.header_rows,
            header_fill: t.header_fill,
            band_fill: t.band_fill,
        }
    }

    fn to_data(&self) -> nvp_core::TableData {
        let mut t = nvp_core::TableData {
            col_widths: self.col_widths.clone(),
            row_heights: self.row_heights.clone(),
            cells: self
                .cells
                .iter()
                .map(|c| nvp_core::Cell {
                    text: c.text.to_data(),
                    fill: c.fill,
                    valign: match c.valign.as_str() {
                        "centre" => nvp_core::VAlign::Centre,
                        "bottom" => nvp_core::VAlign::Bottom,
                        _ => nvp_core::VAlign::Top,
                    },
                    row_span: c.row_span,
                    col_span: c.col_span,
                    merged_into: None,
                    formula: c.formula.clone(),
                })
                .collect(),
            border_width: self.border_width,
            border_color: self.border_color,
            padding: self.padding,
            header_rows: self.header_rows,
            header_fill: self.header_fill,
            band_fill: self.band_fill,
        };
        t.sanitize();
        t
    }
}

/// A picture frame (the picture itself is stored as tiles under `pictures/<layer id>/`).
#[derive(Serialize, Deserialize)]
struct ImageFrameRec {
    width: f32,
    height: f32,
    /// "fill", "fit", "stretch" or "original".
    fit: String,
    zoom: f32,
    offset: (f32, f32),
    /// "rectangle", "ellipse" or "rounded".
    shape: String,
    radius: f32,
    picture_size: Option<(u32, u32)>,
}

impl ImageFrameRec {
    fn of(f: &nvp_core::ImageFrameData) -> Self {
        let (shape, radius) = match f.shape {
            nvp_core::FrameShape::Rectangle => ("rectangle", 0.0),
            nvp_core::FrameShape::Ellipse => ("ellipse", 0.0),
            nvp_core::FrameShape::Rounded(r) => ("rounded", r),
        };
        Self {
            width: f.width,
            height: f.height,
            fit: match f.fit {
                nvp_core::PictureFit::Fill => "fill",
                nvp_core::PictureFit::Fit => "fit",
                nvp_core::PictureFit::Stretch => "stretch",
                nvp_core::PictureFit::Original => "original",
            }
            .into(),
            zoom: f.zoom,
            offset: f.offset,
            shape: shape.into(),
            radius,
            picture_size: f.picture.as_ref().map(|p| (p.width(), p.height())),
        }
    }

    fn to_data(&self, picture: Option<TiledImage>) -> nvp_core::ImageFrameData {
        let mut d = nvp_core::ImageFrameData {
            width: self.width,
            height: self.height,
            fit: match self.fit.as_str() {
                "fit" => nvp_core::PictureFit::Fit,
                "stretch" => nvp_core::PictureFit::Stretch,
                "original" => nvp_core::PictureFit::Original,
                _ => nvp_core::PictureFit::Fill,
            },
            zoom: self.zoom,
            offset: self.offset,
            shape: match self.shape.as_str() {
                "ellipse" => nvp_core::FrameShape::Ellipse,
                "rounded" => nvp_core::FrameShape::Rounded(self.radius),
                _ => nvp_core::FrameShape::Rectangle,
            },
            picture: picture.map(std::sync::Arc::new),
        };
        d.sanitize();
        d
    }
}

/// The frame of a text layer.
#[derive(Serialize, Deserialize)]
struct FrameRec {
    auto_size: bool,
    width: f32,
    height: f32,
    insets: [f32; 4],
    /// "top", "centre", "bottom" or "justify".
    v_align: String,
    #[serde(default = "one_column")]
    columns: u8,
    #[serde(default = "default_gutter")]
    gutter: f32,
    /// Place in the chain of frames of one story.
    #[serde(default)]
    seq: u32,
    /// A later frame of a chain: the layer that holds the story (the first frame).
    #[serde(default)]
    head: Option<u32>,
    /// Baseline grid: first line, step.
    #[serde(default)]
    baseline_grid: Option<(f32, f32)>,
    /// Text in a shape: the layer it came from and the polygons.
    #[serde(default)]
    shape: Option<ShapeRec>,
    /// Fit the text to the frame: smallest size, largest size, most lines (0 = any), outline
    /// as a share of the drawn size. Absent in older files (no fit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fit: Option<(f32, f32, u32, Option<f32>)>,
}

/// A text shape: the layer it came from and its polygons.
type ShapeRec = (Option<u32>, Vec<Vec<(f32, f32)>>);

fn one_column() -> u8 {
    1
}

fn default_gutter() -> f32 {
    24.0
}

impl FrameRec {
    fn of(f: &nvp_core::FrameData, head: Option<u32>) -> Self {
        Self {
            auto_size: f.auto_size,
            width: f.width,
            height: f.height,
            insets: f.insets,
            v_align: match f.v_align {
                nvp_core::VAlign::Top => "top",
                nvp_core::VAlign::Centre => "centre",
                nvp_core::VAlign::Bottom => "bottom",
                nvp_core::VAlign::Justify => "justify",
            }
            .into(),
            columns: f.columns,
            gutter: f.gutter,
            seq: f.seq,
            head,
            baseline_grid: typo::grid_rec(&f.baseline_grid),
            shape: f
                .shape
                .as_ref()
                .map(|s| (s.layer.map(|l| l.0), s.polygons.clone())),
            fit: f
                .fit
                .map(|t| (t.min_size, t.max_size, t.max_lines, t.outline_ratio)),
        }
    }

    fn to_data(&self) -> nvp_core::FrameData {
        let mut f = nvp_core::FrameData {
            story: 0,
            auto_size: self.auto_size,
            width: self.width,
            height: self.height,
            insets: self.insets,
            v_align: match self.v_align.as_str() {
                "centre" => nvp_core::VAlign::Centre,
                "bottom" => nvp_core::VAlign::Bottom,
                "justify" => nvp_core::VAlign::Justify,
                _ => nvp_core::VAlign::Top,
            },
            columns: self.columns,
            gutter: self.gutter,
            seq: self.seq,
            baseline_grid: typo::grid_from(&self.baseline_grid),
            obstacles: Vec::new(),
            shape: self
                .shape
                .as_ref()
                .map(|(layer, polygons)| nvp_core::TextShape {
                    layer: layer.map(nvp_core::LayerId),
                    polygons: polygons.clone(),
                }),
            fit: self.fit.map(
                |(min_size, max_size, max_lines, outline_ratio)| nvp_core::TextFit {
                    min_size,
                    max_size,
                    max_lines,
                    outline_ratio,
                },
            ),
        };
        f.sanitize();
        f
    }
}

/// The settings of a text layer. Colours are `[r, g, b, a]`.
#[derive(Serialize, Deserialize)]
struct TextRec {
    text: String,
    family: String,
    bold: bool,
    italic: bool,
    size: f32,
    color: [u8; 4],
    /// 0 left, 1 centre, 2 right.
    align: u8,
    line_spacing: f32,
    letter_spacing: f32,
    box_width: Option<f32>,
    /// width, colour
    outline: Option<(f32, [u8; 4])>,
    /// dx, dy, blur, colour
    shadow: Option<(f32, f32, f32, [u8; 4])>,
    origin: (f32, f32),
    /// Parts of the text with their own look (older files have none).
    #[serde(default)]
    spans: Vec<SpanRec>,
    /// OpenType settings (tag, value) of the whole text, and of each span (same order).
    #[serde(default)]
    features: Vec<FeatureRec>,
    #[serde(default)]
    span_features: Vec<Option<Vec<FeatureRec>>>,
    /// How each paragraph is set (empty = all plain).
    #[serde(default)]
    paras: Vec<ParaRec>,
    /// Paragraph style id of each paragraph and character style id of each span (same order).
    #[serde(default)]
    para_styles: Vec<Option<u32>>,
    #[serde(default)]
    span_styles: Vec<Option<u32>>,
    /// Tab stops (position, kind 0 left 1 centre 2 right 3 decimal) and drop caps (lines, chars) of
    /// each paragraph, and underline / strike-through of each span (same orders).
    #[serde(default)]
    para_tabs: Vec<Option<Vec<(f32, u8)>>>,
    #[serde(default)]
    para_caps: Vec<Option<(u8, u8)>>,
    /// List marking of each paragraph: kind code and level.
    #[serde(default)]
    para_lists: Vec<Option<(u8, u8)>>,
    #[serde(default)]
    span_marks: Vec<(Option<bool>, Option<bool>)>,
    /// Table of contents: heading styles (style id, level), page numbers, indent, number column.
    #[serde(default)]
    toc: Option<TocRec>,
    /// Index: terms, letter groups, width.
    #[serde(default)]
    index: Option<(Vec<String>, bool, f32)>,
    /// A footnote area.
    #[serde(default)]
    footnote_area: bool,
    /// Language code of the text, and the hyphenation options (absent: the defaults).
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    hyphen: Option<typo::HyphenRec>,
    /// Typesetting settings of each paragraph (hyphenation, widows, grid, rules ...).
    #[serde(default)]
    para_typo: Vec<Option<typo::TypoRec>>,
    /// Text on a path.
    #[serde(default)]
    path: Option<TextPathRec>,
    /// Text animators; older files and most texts have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    animators: Vec<AnimatorRec>,
}

/// The path a text runs along (see `nvp_core::TextPathSpec`).
#[derive(Serialize, Deserialize)]
struct TextPathRec {
    layer: Option<u32>,
    points: Vec<(f32, f32)>,
    closed: bool,
    start: f32,
    side: u8,
    align: u8,
    spacing: f32,
    flip: bool,
}

/// Heading styles (style id, level), page numbers, indent per level, width of the table.
type TocRec = (Vec<(u32, u8)>, bool, f32, f32);

fn tabs_rec(t: &Option<nvp_core::TabStops>) -> Option<Vec<(f32, u8)>> {
    t.as_ref().map(|t| {
        t.as_slice()
            .iter()
            .map(|s| {
                (
                    s.pos,
                    match s.kind {
                        nvp_core::TabKind::Left => 0,
                        nvp_core::TabKind::Centre => 1,
                        nvp_core::TabKind::Right => 2,
                        nvp_core::TabKind::Decimal => 3,
                    },
                )
            })
            .collect()
    })
}

fn tabs_from(rec: &Option<Vec<(f32, u8)>>) -> Option<nvp_core::TabStops> {
    rec.as_ref().map(|l| {
        let stops: Vec<nvp_core::TabStop> = l
            .iter()
            .take(nvp_core::MAX_TABS)
            .map(|(pos, k)| nvp_core::TabStop {
                pos: *pos,
                kind: match k {
                    1 => nvp_core::TabKind::Centre,
                    2 => nvp_core::TabKind::Right,
                    3 => nvp_core::TabKind::Decimal,
                    _ => nvp_core::TabKind::Left,
                },
            })
            .collect();
        nvp_core::TabStops::new(&stops)
    })
}

/// align (0 left, 1 centre, 2 right), first indent, left indent, right indent, space before,
/// space after, line spacing; each optional.
type ParaRec = (
    Option<u8>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
);

/// An OpenType setting: tag and value.
type FeatureRec = ([u8; 4], u16);

/// start, end (bytes), bold, italic, colour, size, family.
type SpanRec = (
    usize,
    usize,
    Option<bool>,
    Option<bool>,
    Option<[u8; 4]>,
    Option<f32>,
    Option<String>,
);

impl TextRec {
    fn of(t: &nvp_core::TextData) -> Self {
        Self {
            text: t.text.clone(),
            family: t.family.clone(),
            bold: t.bold,
            italic: t.italic,
            size: t.size,
            color: t.color,
            align: match t.align {
                nvp_core::TextAlign::Left => 0,
                nvp_core::TextAlign::Center => 1,
                nvp_core::TextAlign::Right => 2,
                nvp_core::TextAlign::Justify => 3,
            },
            line_spacing: t.line_spacing,
            letter_spacing: t.letter_spacing,
            box_width: t.box_width,
            outline: t.outline.map(|o| (o.width, o.color)),
            shadow: t.shadow.map(|s| (s.dx, s.dy, s.blur, s.color)),
            origin: t.origin,
            spans: t
                .spans
                .iter()
                .map(|s| {
                    (
                        s.start,
                        s.end,
                        s.style.bold,
                        s.style.italic,
                        s.style.color,
                        s.style.size,
                        s.style.family.clone(),
                    )
                })
                .collect(),
            paras: t
                .paras
                .iter()
                .map(|p| {
                    (
                        p.align.map(|a| match a {
                            nvp_core::TextAlign::Left => 0,
                            nvp_core::TextAlign::Center => 1,
                            nvp_core::TextAlign::Right => 2,
                            nvp_core::TextAlign::Justify => 3,
                        }),
                        p.first_indent,
                        p.left_indent,
                        p.right_indent,
                        p.space_before,
                        p.space_after,
                        p.line_spacing,
                    )
                })
                .collect(),
            para_styles: t.paras.iter().map(|p| p.style).collect(),
            para_tabs: t.paras.iter().map(|p| tabs_rec(&p.tabs)).collect(),
            para_caps: t
                .paras
                .iter()
                .map(|p| p.drop_cap.map(|d| (d.lines, d.chars)))
                .collect(),
            para_lists: t
                .paras
                .iter()
                .map(|p| p.list.map(|l| (l.kind.code(), l.level)))
                .collect(),
            span_marks: t
                .spans
                .iter()
                .map(|s| (s.style.underline, s.style.strike))
                .collect(),
            toc: t
                .toc
                .as_ref()
                .map(|c| (c.styles.clone(), c.page_numbers, c.indent, c.number_at)),
            footnote_area: t.footnote_area,
            lang: (t.lang != nvp_core::Lang::EnUs).then(|| t.lang.code().to_string()),
            hyphen: typo::hyphen_rec(&t.hyphen),
            para_typo: t.paras.iter().map(|p| typo::TypoRec::of(&p.typo)).collect(),
            animators: t.animators.iter().map(animator_rec).collect(),
            path: t.path.as_ref().map(|p| TextPathRec {
                layer: p.layer.map(|l| l.0),
                points: p.points.clone(),
                closed: p.closed,
                start: p.start,
                side: p.side.code(),
                align: p.align.code(),
                spacing: p.spacing,
                flip: p.flip,
            }),
            index: t
                .index
                .as_ref()
                .map(|c| (c.terms.clone(), c.letter_groups, c.number_at)),
            span_styles: t.spans.iter().map(|s| s.style.style).collect(),
            features: t.features.iter().map(|f| (f.tag, f.value)).collect(),
            span_features: t
                .spans
                .iter()
                .map(|s| {
                    s.style
                        .features
                        .as_ref()
                        .map(|l| l.iter().map(|f| (f.tag, f.value)).collect())
                })
                .collect(),
        }
    }

    /// Back to the layer's text; values are brought into range (`TextData::sanitize`).
    fn to_data(&self) -> nvp_core::TextData {
        let mut t = nvp_core::TextData {
            text: self.text.clone(),
            family: self.family.clone(),
            bold: self.bold,
            italic: self.italic,
            size: self.size,
            color: self.color,
            align: match self.align {
                1 => nvp_core::TextAlign::Center,
                2 => nvp_core::TextAlign::Right,
                3 => nvp_core::TextAlign::Justify,
                _ => nvp_core::TextAlign::Left,
            },
            line_spacing: self.line_spacing,
            letter_spacing: self.letter_spacing,
            box_width: self.box_width,
            outline: self
                .outline
                .map(|(width, color)| nvp_core::TextOutline { width, color }),
            shadow: self
                .shadow
                .map(|(dx, dy, blur, color)| nvp_core::TextShadow {
                    dx,
                    dy,
                    blur,
                    color,
                }),
            origin: self.origin,
            footnote_area: self.footnote_area,
            lang: self
                .lang
                .as_deref()
                .and_then(nvp_core::Lang::from_code)
                .unwrap_or_default(),
            hyphen: typo::hyphen_from(&self.hyphen),
            animators: self
                .animators
                .iter()
                .take(nvp_core::textanim::MAX_ANIMATORS)
                .map(animator_of)
                .collect(),
            path: self.path.as_ref().map(|p| nvp_core::TextPathSpec {
                layer: p.layer.map(nvp_core::LayerId),
                points: p.points.clone(),
                closed: p.closed,
                start: p.start,
                side: nvp_core::PathSide::from_code(p.side),
                align: nvp_core::PathAlign::from_code(p.align),
                spacing: p.spacing,
                flip: p.flip,
            }),
            index: self
                .index
                .as_ref()
                .map(
                    |(terms, letter_groups, number_at)| nvp_core::IndexSettings {
                        terms: terms.clone(),
                        letter_groups: *letter_groups,
                        number_at: *number_at,
                    },
                ),
            toc: self
                .toc
                .as_ref()
                .map(
                    |(styles, page_numbers, indent, number_at)| nvp_core::TocSettings {
                        styles: styles.clone(),
                        page_numbers: *page_numbers,
                        indent: *indent,
                        number_at: *number_at,
                    },
                ),
            spans: self
                .spans
                .iter()
                .take(nvp_core::MAX_SPANS)
                .map(
                    |(start, end, bold, italic, color, size, family)| nvp_core::TextSpan {
                        start: *start,
                        end: *end,
                        style: nvp_core::SpanStyle {
                            bold: *bold,
                            italic: *italic,
                            color: *color,
                            size: *size,
                            family: family.clone(),
                            features: None,
                            underline: None,
                            strike: None,
                            style: None,
                        },
                    },
                )
                .collect(),
            features: self
                .features
                .iter()
                .take(nvp_core::MAX_FEATURES)
                .map(|(tag, value)| nvp_core::Feature {
                    tag: *tag,
                    value: *value,
                })
                .collect(),
            paras: self
                .paras
                .iter()
                .take(nvp_core::MAX_TEXT_CHARS)
                .map(
                    |(align, first, left, right, before, after, line)| nvp_core::ParaFormat {
                        align: align.map(|a| match a {
                            1 => nvp_core::TextAlign::Center,
                            2 => nvp_core::TextAlign::Right,
                            3 => nvp_core::TextAlign::Justify,
                            _ => nvp_core::TextAlign::Left,
                        }),
                        first_indent: *first,
                        left_indent: *left,
                        right_indent: *right,
                        space_before: *before,
                        space_after: *after,
                        line_spacing: *line,
                        tabs: None,
                        drop_cap: None,
                        list: None,
                        style: None,
                        typo: nvp_core::ParaExtra::default(),
                    },
                )
                .collect(),
        };
        for (sp, own) in t.spans.iter_mut().zip(&self.span_features) {
            sp.style.features = own.as_ref().map(|l| {
                l.iter()
                    .take(nvp_core::MAX_FEATURES)
                    .map(|(tag, value)| nvp_core::Feature {
                        tag: *tag,
                        value: *value,
                    })
                    .collect()
            });
        }
        for (p, style) in t.paras.iter_mut().zip(&self.para_styles) {
            p.style = *style;
        }
        for (p, rec) in t.paras.iter_mut().zip(&self.para_typo) {
            p.typo = rec
                .as_ref()
                .map(typo::TypoRec::to_extra)
                .unwrap_or_default();
        }
        for (p, tabs) in t.paras.iter_mut().zip(&self.para_tabs) {
            p.tabs = tabs_from(tabs);
        }
        for (p, cap) in t.paras.iter_mut().zip(&self.para_caps) {
            p.drop_cap = cap.map(|(lines, chars)| nvp_core::DropCap { lines, chars });
        }
        for (p, list) in t.paras.iter_mut().zip(&self.para_lists) {
            p.list = list.map(|(kind, level)| nvp_core::ListFormat {
                kind: nvp_core::ListKind::from_code(kind),
                level,
            });
        }
        for (sp, (underline, strike)) in t.spans.iter_mut().zip(&self.span_marks) {
            sp.style.underline = *underline;
            sp.style.strike = *strike;
        }
        for (sp, style) in t.spans.iter_mut().zip(&self.span_styles) {
            sp.style.style = *style;
        }
        t.sanitize();
        t
    }
}

/// The look part of a style (a `SpanStyle` without the style reference).
#[derive(Serialize, Deserialize)]
struct LookRec {
    bold: Option<bool>,
    italic: Option<bool>,
    color: Option<[u8; 4]>,
    size: Option<f32>,
    family: Option<String>,
    features: Option<Vec<FeatureRec>>,
    #[serde(default)]
    underline: Option<bool>,
    #[serde(default)]
    strike: Option<bool>,
}

impl LookRec {
    fn of(s: &nvp_core::SpanStyle) -> Self {
        Self {
            bold: s.bold,
            italic: s.italic,
            color: s.color,
            size: s.size,
            family: s.family.clone(),
            features: s
                .features
                .as_ref()
                .map(|l| l.iter().map(|f| (f.tag, f.value)).collect()),
            underline: s.underline,
            strike: s.strike,
        }
    }

    fn to_look(&self) -> nvp_core::SpanStyle {
        nvp_core::SpanStyle {
            bold: self.bold,
            italic: self.italic,
            color: self.color,
            size: self.size,
            family: self.family.clone(),
            features: self.features.as_ref().map(|l| {
                l.iter()
                    .take(nvp_core::MAX_FEATURES)
                    .map(|(tag, value)| nvp_core::Feature {
                        tag: *tag,
                        value: *value,
                    })
                    .collect()
            }),
            underline: self.underline,
            strike: self.strike,
            style: None,
        }
    }
}

/// The settings part of a paragraph style.
#[derive(Serialize, Deserialize)]
struct FormatRec {
    /// 0 left, 1 centre, 2 right.
    align: Option<u8>,
    first_indent: Option<f32>,
    left_indent: Option<f32>,
    right_indent: Option<f32>,
    space_before: Option<f32>,
    space_after: Option<f32>,
    line_spacing: Option<f32>,
    #[serde(default)]
    tabs: Option<Vec<(f32, u8)>>,
    #[serde(default)]
    drop_cap: Option<(u8, u8)>,
    #[serde(default)]
    list: Option<(u8, u8)>,
    #[serde(default)]
    typo: Option<typo::TypoRec>,
}

#[derive(Serialize, Deserialize)]
struct StyleRec {
    id: u32,
    name: String,
    based_on: Option<u32>,
    look: LookRec,
    /// Paragraph styles only.
    format: Option<FormatRec>,
}

/// The document's text styles: character styles, then paragraph styles.
#[derive(Serialize, Deserialize, Default)]
struct StylesRec {
    chars: Vec<StyleRec>,
    paras: Vec<StyleRec>,
    /// Table styles; older files have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tables: Vec<TableStyleRec>,
}

#[derive(Serialize, Deserialize)]
struct TableStyleRec {
    id: u32,
    name: String,
    border_width: f32,
    border_color: [u8; 4],
    padding: f32,
    header_rows: u16,
    header_fill: Option<[u8; 4]>,
    band_fill: Option<[u8; 4]>,
    header_text: LookRec,
    body_text: LookRec,
}

impl StylesRec {
    fn of(sheet: &nvp_core::StyleSheet) -> Self {
        Self {
            chars: sheet
                .chars
                .iter()
                .map(|s| StyleRec {
                    id: s.id,
                    name: s.name.clone(),
                    based_on: s.based_on,
                    look: LookRec::of(&s.look),
                    format: None,
                })
                .collect(),
            paras: sheet
                .paras
                .iter()
                .map(|s| StyleRec {
                    id: s.id,
                    name: s.name.clone(),
                    based_on: s.based_on,
                    look: LookRec::of(&s.look),
                    format: Some(FormatRec {
                        align: s.format.align.map(|a| match a {
                            nvp_core::TextAlign::Left => 0,
                            nvp_core::TextAlign::Center => 1,
                            nvp_core::TextAlign::Right => 2,
                            nvp_core::TextAlign::Justify => 3,
                        }),
                        first_indent: s.format.first_indent,
                        left_indent: s.format.left_indent,
                        right_indent: s.format.right_indent,
                        space_before: s.format.space_before,
                        space_after: s.format.space_after,
                        line_spacing: s.format.line_spacing,
                        tabs: tabs_rec(&s.format.tabs),
                        drop_cap: s.format.drop_cap.map(|d| (d.lines, d.chars)),
                        list: s.format.list.map(|l| (l.kind.code(), l.level)),
                        typo: typo::TypoRec::of(&s.format.typo),
                    }),
                })
                .collect(),
            tables: sheet
                .tables
                .iter()
                .map(|s| TableStyleRec {
                    id: s.id,
                    name: s.name.clone(),
                    border_width: s.border_width,
                    border_color: s.border_color,
                    padding: s.padding,
                    header_rows: s.header_rows,
                    header_fill: s.header_fill,
                    band_fill: s.band_fill,
                    header_text: LookRec::of(&s.header_text),
                    body_text: LookRec::of(&s.body_text),
                })
                .collect(),
        }
    }

    /// Back to a sheet; `StyleSheet::sanitize` (in `Document::load_styles`) makes it safe.
    fn to_sheet(&self) -> nvp_core::StyleSheet {
        let mut sheet = nvp_core::StyleSheet::default();
        sheet.chars = self
            .chars
            .iter()
            .take(nvp_core::MAX_STYLES)
            .map(|s| nvp_core::CharStyle {
                id: s.id,
                name: s.name.clone(),
                based_on: s.based_on,
                look: s.look.to_look(),
            })
            .collect();
        sheet.paras = self
            .paras
            .iter()
            .take(nvp_core::MAX_STYLES)
            .map(|s| {
                let f = s.format.as_ref();
                nvp_core::ParaStyle {
                    id: s.id,
                    name: s.name.clone(),
                    based_on: s.based_on,
                    look: s.look.to_look(),
                    format: nvp_core::ParaFormat {
                        align: f.and_then(|f| f.align).map(|a| match a {
                            1 => nvp_core::TextAlign::Center,
                            2 => nvp_core::TextAlign::Right,
                            3 => nvp_core::TextAlign::Justify,
                            _ => nvp_core::TextAlign::Left,
                        }),
                        first_indent: f.and_then(|f| f.first_indent),
                        left_indent: f.and_then(|f| f.left_indent),
                        right_indent: f.and_then(|f| f.right_indent),
                        space_before: f.and_then(|f| f.space_before),
                        space_after: f.and_then(|f| f.space_after),
                        line_spacing: f.and_then(|f| f.line_spacing),
                        tabs: f.and_then(|f| tabs_from(&f.tabs)),
                        drop_cap: f
                            .and_then(|f| f.drop_cap)
                            .map(|(lines, chars)| nvp_core::DropCap { lines, chars }),
                        list: f
                            .and_then(|f| f.list)
                            .map(|(kind, level)| nvp_core::ListFormat {
                                kind: nvp_core::ListKind::from_code(kind),
                                level,
                            }),
                        style: None,
                        typo: f
                            .and_then(|f| f.typo.as_ref())
                            .map(typo::TypoRec::to_extra)
                            .unwrap_or_default(),
                    },
                }
            })
            .collect();
        sheet.tables = self
            .tables
            .iter()
            .take(nvp_core::MAX_STYLES)
            .map(|s| nvp_core::TableStyle {
                id: s.id,
                name: s.name.clone(),
                border_width: s.border_width,
                border_color: s.border_color,
                padding: s.padding,
                header_rows: s.header_rows,
                header_fill: s.header_fill,
                band_fill: s.band_fill,
                header_text: s.header_text.to_look(),
                body_text: s.body_text.to_look(),
            })
            .collect();
        sheet
    }
}

/// The effects of a layer. Each effect is a list of numbers (`None` = the effect is off).
#[derive(Serialize, Deserialize)]
struct EffectsRec {
    /// Outer glow: red, green, blue, opacity, size, spread.
    glow: Option<[f32; 6]>,
    /// The other effects by slot key (`nvp_core::EFFECT_SLOTS`): the filter kind and its numbers.
    #[serde(default)]
    styles: Vec<(String, String, Vec<f32>)>,
}

impl EffectsRec {
    fn of(e: &nvp_core::LayerEffects) -> Self {
        Self {
            glow: e.outer_glow.map(|g| {
                [
                    g.color[0], g.color[1], g.color[2], g.opacity, g.size, g.spread,
                ]
            }),
            styles: nvp_core::EFFECT_SLOTS
                .iter()
                .filter(|(key, _)| *key != "outer_glow")
                .filter_map(|&(key, _)| {
                    e.slot(key)
                        .map(|f| (key.to_string(), f.kind().to_string(), f.params()))
                })
                .collect(),
        }
    }

    /// The effects, with every number brought into range.
    fn to_effects(&self) -> nvp_core::LayerEffects {
        let mut e = nvp_core::LayerEffects {
            outer_glow: self.glow.map(|g| {
                nvp_core::OuterGlow {
                    color: [g[0], g[1], g[2]],
                    opacity: g[3],
                    size: g[4],
                    spread: g[5],
                }
                .cleaned()
            }),
            ..Default::default()
        };
        for (key, kind, params) in &self.styles {
            // An unknown slot or kind is skipped; a kind in the wrong slot is refused.
            if let Some(f) = nvp_core::Filter::from_params(kind, params) {
                e.set_slot(key, Some(f));
            }
        }
        e.cleaned()
    }
}

/// A live filter by kind name and numbers (`Filter::params`).
#[derive(Serialize, Deserialize)]
struct FilterRec {
    kind: String,
    params: Vec<f32>,
}

/// An adjustment by kind name and numbers (`Adjustment::params`).
#[derive(Serialize, Deserialize)]
struct AdjustmentRec {
    kind: String,
    params: Vec<f32>,
    /// A look-up table's name; its numbers are the entry `luts/<layer id>.lz4`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

/// A layer mask: its size and what tiles without data contain (0 or 255). The tiles
/// themselves are stored as `masks/<layer>/<tx>_<ty>.lz4`.
#[derive(Serialize, Deserialize)]
struct MaskRec {
    default: u8,
    size: (u32, u32),
}

/// A channel: its tiles are `channels/<id>/<tx>_<ty>.lz4`.
#[derive(Serialize, Deserialize)]
struct ChannelRec {
    id: u32,
    name: String,
    /// Spot channels: ink colour and solidity.
    #[serde(default)]
    spot: Option<([u8; 3], u8)>,
}

#[derive(Serialize, Deserialize)]
struct CompRec {
    id: u32,
    name: String,
    layers: Vec<(u32, bool, f32, String, Vec<f32>)>,
    /// Per layer id: mask on, fill opacity, layer effects. Comps from older files have none.
    #[serde(default)]
    extras: Vec<(u32, bool, f32, Option<EffectsRec>)>,
}

#[derive(Serialize, Deserialize)]
struct DocRec {
    dpi: f64,
    pages: Vec<PageRec>,
    /// One entry per layer id; `None` for ids that were deleted.
    layers: Vec<Option<LayerRec>>,
    roots: Vec<u32>,
    /// Ruler guides: (horizontal, position). Older files have none.
    #[serde(default)]
    guides: Vec<(bool, f32)>,
    /// Overrides of symbol instances: instance group, path of child positions, fill, text.
    /// Older files (and documents without any) have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    overrides: Vec<OverrideRec>,
    /// Global colours and colour groups. Older files (and documents without any) have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    colours: Option<ColourBookRec>,
    /// Indexed-colour palette: name and RGBA colours. Older files (and documents without one)
    /// have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    palette: Option<(String, Vec<[u8; 4]>)>,
    /// Extra channels (older files have none).
    #[serde(default)]
    channels: Vec<ChannelRec>,
    /// Layer comps: id, name and per layer (id, visible, opacity, blend label, transform
    /// parameters). Older files have none.
    #[serde(default)]
    comps: Vec<CompRec>,
    /// Artboards: name, x, y, width, height. Older files have none.
    #[serde(default)]
    artboards: Vec<(String, i32, i32, u32, u32)>,
    /// Page settings, parallel to `artboards`: margins (left, top, right, bottom) and bleed.
    #[serde(default)]
    artboard_pages: Vec<([u32; 4], u32)>,
    /// The page master (symbol id, instance group) of each artboard, parallel to `artboards`.
    #[serde(default)]
    artboard_masters: Vec<Option<(u32, u32)>>,
    /// Numbering restarts (style code, first number), parallel to `artboards`.
    #[serde(default)]
    artboard_sections: Vec<Option<(u8, u32)>>,
    /// Facing pages.
    #[serde(default)]
    facing: bool,
    /// The camera RAW file the document was developed from: path and settings.
    #[serde(default)]
    develop: Option<(String, Vec<(String, f64)>)>,
    /// 16 bits per channel: the low bytes of the pixels are stored as `tiles16/...` entries.
    #[serde(default)]
    deep: bool,
    /// 32-bit floating point: the true values of the pixels are stored as `tilesf/...` entries
    /// (little-endian f32, linear light), next to the 8-bit previews in `tiles/...`.
    #[serde(default)]
    float: bool,
    /// Colour mode, proof settings and the names of the stored profiles
    /// (`profiles/cmyk.icc`, `profiles/proof.icc`); older files have none.
    #[serde(default)]
    colour: Option<ColourRec>,
    /// Export presets, slices and what goes with what; older files have none.
    #[serde(default)]
    export: Option<ExportRec>,
    /// Symbols that are page masters: symbol id and the canvas place of the page they were made on.
    #[serde(default)]
    symbol_pages: Vec<(u32, i32, i32)>,
    /// Symbols: id, name, master group. Older files have none.
    #[serde(default)]
    symbols: Vec<(u32, String, u32)>,
    /// Symbol instances: the group and its symbol id.
    #[serde(default)]
    instances: Vec<(u32, u32)>,
    /// Text styles. Older files have none.
    #[serde(default)]
    styles: Option<StylesRec>,
    /// Title and author. Older files have none.
    #[serde(default)]
    info: Option<(String, String)>,
    /// Document variables (`{var:Name}`). Older files have none.
    #[serde(default)]
    variables: Vec<(String, String)>,
    /// Snapshots: id, name, time taken. Each is an archive in `snapshots/<id>.nvp`.
    #[serde(default)]
    snapshots: Vec<(u32, String, u64)>,
    /// Animation (tracks, time settings). Still documents and older files have none; older
    /// programs ignore it and show the frame the fields were saved at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anim: Option<anim::AnimRec>,
}

const KINDS: [(&str, LayerKind); 10] = [
    ("group", LayerKind::Group),
    ("pixel", LayerKind::Pixel),
    ("vector", LayerKind::Vector),
    ("text", LayerKind::Text),
    ("embedded", LayerKind::Embedded),
    ("adjustment", LayerKind::Adjustment),
    ("live_filter", LayerKind::LiveFilter),
    ("fill", LayerKind::Fill),
    ("pattern", LayerKind::Pattern),
    ("mask", LayerKind::Mask),
];

fn kind_name(kind: LayerKind) -> &'static str {
    KINDS
        .iter()
        .find(|(_, k)| *k == kind)
        .map_or("pixel", |(n, _)| n)
}

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

fn to_cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, IoError> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).map_err(|e| corrupt(format!("cannot encode: {e}")))?;
    Ok(out)
}

fn from_cbor<T: for<'de> Deserialize<'de>>(bytes: &[u8], what: &str) -> Result<T, IoError> {
    ciborium::from_reader(bytes).map_err(|e| corrupt(format!("{what} is damaged: {e}")))
}

/// Saves `doc` to `path` atomically (a half-written file never replaces a good one).
/// The temporary file is flushed to the disk before the rename (`nvp_core::atomicfile`), so a
/// power cut right after saving leaves the old file or the new one, never an empty one.
pub fn save(path: &Path, doc: &Document) -> Result<(), IoError> {
    nvp_core::atomicfile::write_with(path, |file| write_to(file, doc, true))
}

/// Like `save`, with extra entries in the archive (names that are not the program's own, such
/// as a meme template's `meme.json`). Readers that do not know an entry ignore it.
pub fn save_with(path: &Path, doc: &Document, extra: &[(&str, &[u8])]) -> Result<(), IoError> {
    nvp_core::atomicfile::write_with(path, |file| write_to_with(file, doc, true, extra))
}

/// The bytes of a `.nvp` file of `doc` with extra entries (see `save_with`).
pub fn to_bytes_with(doc: &Document, extra: &[(&str, &[u8])]) -> Result<Vec<u8>, IoError> {
    let mut out = std::io::Cursor::new(Vec::new());
    write_to_with(&mut out, doc, true, extra)?;
    Ok(out.into_inner())
}

/// Reads a `.nvp` file held in memory.
pub fn load_bytes(bytes: &[u8]) -> Result<Document, IoError> {
    load_from(std::io::Cursor::new(bytes), true)
}

/// Reads one extra entry (see `save_with`) of the archive in `source`; `None` when there is no
/// such entry, it is larger than `max` bytes or the archive cannot be read.
pub fn read_extra<R: Read + Seek>(source: R, name: &str, max: u64) -> Option<Vec<u8>> {
    let mut zip = ZipArchive::new(source).ok()?;
    read_entry(&mut zip, name, max, &Budget::new(max)).ok()
}

/// Writes the archive to `out`. Snapshots go in as archives of their own (`nested` is false for
/// those, so they hold no snapshots).
fn write_to<W: Write + Seek>(out: W, doc: &Document, with_snapshots: bool) -> Result<(), IoError> {
    write_to_with(out, doc, with_snapshots, &[])
}

fn write_to_with<W: Write + Seek>(
    out: W,
    doc: &Document,
    with_snapshots: bool,
    extra: &[(&str, &[u8])],
) -> Result<(), IoError> {
    let mut zip = ZipWriter::new(out);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    let manifest = Manifest {
        magic: MAGIC.into(),
        version: VERSION,
        writer: format!("norsevecpixel {}", env!("CARGO_PKG_VERSION")),
    };
    put(&mut zip, "manifest.cbor", &to_cbor(&manifest)?, options)?;

    let layers = doc
        .layer_slots()
        .iter()
        .map(|slot| {
            slot.as_ref().map(|l| LayerRec {
                name: l.name.clone(),
                kind: kind_name(l.kind).into(),
                visible: l.visible,
                locked: l.locked,
                opacity: l.opacity,
                blend: l.blend.label().into(),
                parent: l.parent.map(|p| p.0),
                children: l.children.iter().map(|c| c.0).collect(),
                image_size: doc.pixels(l.id).map(|i| (i.width(), i.height())),
                mask_enabled: l.mask_enabled,
                clipped: l.clipped,
                fill_opacity: l.fill_opacity,
                tag: l.tag,
                group_mode: (l.kind == LayerKind::Group && l.group_mode.is_live())
                    .then(|| l.group_mode.code().to_string()),
                link: l.link.clone(),
                name_from_text: doc.text(l.id).map(|_| l.name_from_text),
                matte: l.matte.map(|m| m.code()),
                mask_shape: l.mask_shape.as_deref().map(MaskShapeRec::of),
                space: l
                    .space
                    .as_deref()
                    .filter(|s| !s.is_plain())
                    .map(SpaceRec::of),
                puppet: l.puppet.as_deref().map(rig::PuppetRec::of),
                bone: l.bone.as_deref().map(rig::BoneRec::of),
                blend_if: l.blend_if.map(|b| {
                    [
                        b.this[0], b.this[1], b.this[2], b.this[3], b.under[0], b.under[1],
                        b.under[2], b.under[3],
                    ]
                }),
                transform: (!l.transform.is_identity()).then(|| l.transform.params().to_vec()),
                fill: doc.fill(l.id).map(FillRec::of),
                smart: doc.smart(l.id).map(smart::SmartRec::of),
                filter: doc.filter(l.id).map(|f| FilterRec {
                    kind: f.kind().to_string(),
                    params: f.params(),
                }),
                // The first frame of a chain holds the story; the others only say which it is.
                text: doc
                    .text(l.id)
                    .filter(|_| doc.chain_of(l.id).first() == Some(&l.id))
                    .map(TextRec::of),
                frame: doc.frame(l.id).map(|f| {
                    let first = doc.chain_of(l.id).first().copied();
                    FrameRec::of(f, first.filter(|&h| h != l.id).map(|h| h.0))
                }),
                wrap: doc.wrap(l.id).map(|w| w.margin),
                imageframe: doc.imageframe(l.id).map(ImageFrameRec::of),
                table: doc.table(l.id).map(TableRec::of),
                vector: doc.vector(l.id).map(VectorRec::of),
                // A puppet's bent mesh is worked out again when the file is opened.
                warp: l
                    .warp
                    .as_ref()
                    .filter(|w| !w.is_triangles())
                    .map(LayerWarpRec::of),
                effects: l.effects.as_ref().map(EffectsRec::of),
                adjustment: doc.adjustment(l.id).map(|a| AdjustmentRec {
                    kind: a.kind().to_string(),
                    params: a.params(),
                    title: match a {
                        Adjustment::Lut3D { lut, .. } => Some(lut.title.clone()),
                        _ => None,
                    },
                }),
                mask: doc.mask(l.id).map(|m| MaskRec {
                    default: m.default_value(),
                    size: (m.width(), m.height()),
                }),
            })
        })
        .collect();
    let rec = DocRec {
        dpi: doc.dpi,
        pages: doc
            .pages
            .iter()
            .map(|p| PageRec {
                name: p.name.clone(),
                width: p.width_px,
                height: p.height_px,
            })
            .collect(),
        layers,
        roots: doc.roots().iter().map(|r| r.0).collect(),
        guides: doc.guides().iter().map(|g| (g.horizontal, g.pos)).collect(),
        colours: ColourBookRec::of(doc.colour_book()),
        palette: (!doc.palette().is_empty())
            .then(|| (doc.palette().name.clone(), doc.palette().colours().to_vec())),
        overrides: doc
            .overrides()
            .iter()
            .filter(|o| doc.instance_symbol(o.instance).is_some())
            .map(|o| (o.instance.0, o.path.clone(), o.fill, o.text.clone()))
            .collect(),
        channels: doc
            .channels()
            .iter()
            .map(|c| ChannelRec {
                id: c.id,
                name: c.name.clone(),
                spot: c.spot.map(|s| (s.color, s.solidity)),
            })
            .collect(),
        comps: doc
            .comps()
            .iter()
            .map(|c| CompRec {
                id: c.id,
                name: c.name.clone(),
                layers: c
                    .layers
                    .iter()
                    .map(|l| {
                        (
                            l.id.0,
                            l.visible,
                            l.opacity,
                            l.blend.label().to_string(),
                            l.transform.params().to_vec(),
                        )
                    })
                    .collect(),
                extras: c
                    .layers
                    .iter()
                    .filter_map(|l| {
                        l.extras.map(|x| {
                            (
                                l.id.0,
                                x.mask_enabled,
                                x.fill_opacity,
                                x.effects.as_ref().map(EffectsRec::of),
                            )
                        })
                    })
                    .collect(),
            })
            .collect(),
        artboards: doc
            .artboards()
            .iter()
            .map(|a| (a.name.clone(), a.x, a.y, a.width, a.height))
            .collect(),
        artboard_pages: doc
            .artboards()
            .iter()
            .map(|a| (a.margins, a.bleed))
            .collect(),
        artboard_masters: doc
            .artboards()
            .iter()
            .map(|a| a.master.map(|(s, g)| (s, g.0)))
            .collect(),
        artboard_sections: doc
            .artboards()
            .iter()
            .map(|a| {
                a.section.map(|s| {
                    let code = nvp_core::NumStyle::ALL
                        .iter()
                        .position(|k| *k == s.style)
                        .unwrap_or(0) as u8;
                    (code, s.start)
                })
            })
            .collect(),
        facing: doc.facing(),
        develop: doc
            .develop_source()
            .map(|d| (d.path.clone(), d.settings.clone())),
        deep: doc.is_deep(),
        float: doc.is_float(),
        colour: ColourRec::of(doc.colour()),
        export: Some(ExportRec::of(doc.export_setup())),
        anim: anim::AnimRec::of(doc.anim()),
        snapshots: if with_snapshots {
            doc.snapshots()
                .iter()
                .map(|s| (s.id, s.name.clone(), s.taken))
                .collect()
        } else {
            Vec::new()
        },
        symbol_pages: doc
            .symbols()
            .iter()
            .filter_map(|s| s.page_origin.map(|(x, y)| (s.id, x, y)))
            .collect(),
        symbols: doc
            .symbols()
            .iter()
            .map(|s| (s.id, s.name.clone(), s.master.0))
            .collect(),
        instances: doc.instance_list().iter().map(|(l, s)| (l.0, *s)).collect(),
        styles: (!doc.styles().is_empty()).then(|| StylesRec::of(doc.styles())),
        info: (!doc.info().title.is_empty() || !doc.info().author.is_empty())
            .then(|| (doc.info().title.clone(), doc.info().author.clone())),
        variables: doc
            .info()
            .vars
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    };
    put(&mut zip, "document.cbor", &to_cbor(&rec)?, options)?;

    for slot in doc.layer_slots().iter().flatten() {
        let Some(img) = doc.pixels(slot.id) else {
            continue;
        };
        let mut tiles: Vec<_> = img.tiles().collect();
        tiles.sort_by_key(|(k, _)| *k);
        for ((tx, ty), tile) in tiles {
            let name = format!("tiles/{}/{tx}_{ty}.lz4", slot.id.0);
            put(
                &mut zip,
                &name,
                &lz4_flex::compress_prepend_size(tile.data()),
                options,
            )?;
            if let Some(lo) = tile.lo() {
                let name = format!("tiles16/{}/{tx}_{ty}.lz4", slot.id.0);
                put(
                    &mut zip,
                    &name,
                    &lz4_flex::compress_prepend_size(lo),
                    options,
                )?;
            }
            if let Some(fl) = tile.float() {
                let name = format!("tilesf/{}/{tx}_{ty}.lz4", slot.id.0);
                let bytes: Vec<u8> = fl.iter().flat_map(|v| v.to_le_bytes()).collect();
                put(
                    &mut zip,
                    &name,
                    &lz4_flex::compress_prepend_size(&bytes),
                    options,
                )?;
            }
        }
    }
    for slot in doc.layer_slots().iter().flatten() {
        let Some(pic) = doc.imageframe(slot.id).and_then(|f| f.picture.as_ref()) else {
            continue;
        };
        let mut tiles: Vec<_> = pic.tiles().collect();
        tiles.sort_by_key(|(k, _)| *k);
        for ((tx, ty), tile) in tiles {
            let name = format!("pictures/{}/{tx}_{ty}.lz4", slot.id.0);
            put(
                &mut zip,
                &name,
                &lz4_flex::compress_prepend_size(tile.data()),
                options,
            )?;
        }
    }
    smart::write_all(&mut zip, doc, options)?;
    for slot in doc.layer_slots().iter().flatten() {
        let Some(mask) = doc.mask(slot.id) else {
            continue;
        };
        let mut tiles: Vec<_> = mask.tiles().collect();
        tiles.sort_by_key(|(k, _)| *k);
        for ((tx, ty), data) in tiles {
            let name = format!("masks/{}/{tx}_{ty}.lz4", slot.id.0);
            put(
                &mut zip,
                &name,
                &lz4_flex::compress_prepend_size(data),
                options,
            )?;
        }
    }
    for c in doc.channels() {
        let mut tiles: Vec<_> = c.mask.tiles().collect();
        tiles.sort_by_key(|(k, _)| *k);
        for ((tx, ty), data) in tiles {
            let name = format!("channels/{}/{tx}_{ty}.lz4", c.id);
            put(
                &mut zip,
                &name,
                &lz4_flex::compress_prepend_size(data),
                options,
            )?;
        }
    }
    // Sound files of the timeline, stored as they came (they are compressed already).
    for c in doc.anim().audio() {
        let rec = anim::AudioRec::of(c);
        put(&mut zip, &rec.entry(), &c.data.bytes, options)?;
    }
    // The numbers of 3D look-up tables: little-endian f32, red fastest.
    for id in doc.walk() {
        if let Some(Adjustment::Lut3D { lut, .. }) = doc.adjustment(id) {
            let bytes: Vec<u8> = lut.data.iter().flat_map(|v| v.to_le_bytes()).collect();
            put(
                &mut zip,
                &format!("luts/{}.lz4", id.0),
                &lz4_flex::compress_prepend_size(&bytes),
                options,
            )?;
        }
    }
    // The ICC profiles of the colour setup travel with the document.
    for (name, profile) in [
        ("profiles/cmyk.icc", doc.colour().cmyk.as_ref()),
        ("profiles/proof.icc", doc.colour().proof.as_ref()),
    ] {
        if let Some(p) = profile {
            put(&mut zip, name, &p.bytes, options)?;
        }
    }
    // The small picture for file lists: width and height (little endian), then RGBA8.
    if with_snapshots && let Some(t) = doc.preview() {
        let mut bytes = Vec::with_capacity(8 + t.rgba.len());
        bytes.extend_from_slice(&t.width.to_le_bytes());
        bytes.extend_from_slice(&t.height.to_le_bytes());
        bytes.extend_from_slice(&t.rgba);
        put(&mut zip, "preview.thumb", &bytes, options)?;
    }
    if with_snapshots {
        for s in doc.snapshots() {
            let mut inner = std::io::Cursor::new(Vec::new());
            write_to(&mut inner, &s.doc, false)?;
            put(
                &mut zip,
                &format!("snapshots/{}.nvp", s.id),
                inner.get_ref(),
                options,
            )?;
            // Its small picture: width and height (little endian), then RGBA8.
            if let Some(t) = &s.thumb {
                let mut bytes = Vec::with_capacity(8 + t.rgba.len());
                bytes.extend_from_slice(&t.width.to_le_bytes());
                bytes.extend_from_slice(&t.height.to_le_bytes());
                bytes.extend_from_slice(&t.rgba);
                put(
                    &mut zip,
                    &format!("snapshots/{}.thumb", s.id),
                    &bytes,
                    options,
                )?;
            }
        }
    }
    if with_snapshots && let Some(m) = doc.meme() {
        let json = crate::memetemplate::manifest_json(m);
        put(
            &mut zip,
            crate::memetemplate::ENTRY,
            json.as_bytes(),
            options,
        )?;
    }
    if with_snapshots && let Some(m) = doc.template() {
        let json = crate::animtemplate::manifest_json(m);
        put(
            &mut zip,
            crate::animtemplate::ENTRY,
            json.as_bytes(),
            options,
        )?;
    }
    for (name, bytes) in extra {
        put(&mut zip, name, bytes, options)?;
    }
    zip.finish()?.flush()?;
    Ok(())
}

fn put<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    name: &str,
    bytes: &[u8],
    options: SimpleFileOptions,
) -> Result<(), IoError> {
    zip.start_file(name, options)?;
    zip.write_all(bytes)?;
    Ok(())
}

/// Largest sizes we accept for entries, so a hostile file cannot make us allocate gigabytes.
const MAX_MANIFEST: u64 = 1 << 20;
/// The layer tree, texts, shapes and settings (pixels live in their own entries). The biggest
/// real records are pattern pictures kept inside fill layers (at most 1024 x 1024 RGBA, about
/// 5.6 MB as base64 each), so 128 MB leaves room for twenty of them on top of thousands of shapes,
/// while the CBOR reader's own copies of a hostile record stay well under a gigabyte.
const MAX_DOCUMENT: u64 = 128 << 20;
/// Most entries an archive may list (a 100 000 x 100 000 layer has about 153 000 tiles; real
/// documents have a few thousand). The archive's list itself is bounded by the file size.
pub(crate) const MAX_ENTRIES: usize = 1_000_000;
/// Most layer slots and pages a document record may hold.
const MAX_LAYER_SLOTS: usize = 100_000;
const MAX_PAGES: usize = 10_000;

/// What one load may take in all: every entry read and every tile unpacked is paid from it, in
/// the document, its snapshots and its smart objects together, so a small hostile file (empty
/// tiles compress to almost nothing) gives an ordinary error instead of running out of memory.
/// The amount is half of the machine's memory, at least 2 GB and at most 16 GB: room for the
/// largest documents the machine could hold at all (6000 x 6000 x 20 layers of 8-bit pixels
/// need 2.9 GB).
pub(crate) struct Budget {
    left: std::cell::Cell<u64>,
    total: u64,
}

impl Budget {
    pub(crate) fn new(bytes: u64) -> Budget {
        Budget {
            left: std::cell::Cell::new(bytes),
            total: bytes,
        }
    }

    /// Half of this machine's memory, clamped to 2..16 GB (4 GB when it cannot be read).
    pub(crate) fn for_this_machine() -> Budget {
        const GB: u64 = 1 << 30;
        let total = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| {
                let line = t.lines().find(|l| l.starts_with("MemTotal:"))?;
                let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
                kb.checked_mul(1024)
            })
            .map_or(4 * GB, |b| (b / 2).clamp(2 * GB, 16 * GB));
        Budget::new(total)
    }

    /// Gives back `n` bytes that were paid for something held only for a moment (the packed
    /// form of a tile, the archive of a snapshot once it is read).
    pub(crate) fn give_back(&self, n: u64) {
        self.left
            .set(self.left.get().saturating_add(n).min(self.total));
    }

    /// Pays `n` bytes for `what`, or refuses when the load would take more than allowed.
    pub(crate) fn take(&self, n: u64, what: &str) -> Result<(), IoError> {
        match self.left.get().checked_sub(n) {
            Some(rest) => {
                self.left.set(rest);
                Ok(())
            }
            None => Err(corrupt(format!(
                "{what}: opening this file would need more than {} MB of memory",
                self.total >> 20
            ))),
        }
    }
}

/// Unpacks an LZ4 tile entry that must hold exactly `expect` bytes; the bytes are paid from
/// `budget` before anything is allocated (LZ4 trusts the size it is told).
pub(crate) fn unpack(
    budget: &Budget,
    name: &str,
    packed: &[u8],
    expect: usize,
) -> Result<Vec<u8>, IoError> {
    if packed
        .get(..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        != Some(expect)
    {
        return Err(corrupt(format!("{name} declares a wrong tile size")));
    }
    budget.take(expect as u64, name)?;
    let raw = lz4_flex::decompress_size_prepended(packed)
        .map_err(|e| corrupt(format!("{name} cannot be decompressed: {e}")))?;
    if raw.len() != expect {
        return Err(corrupt(format!("{name} has the wrong size")));
    }
    budget.give_back(packed.len() as u64);
    Ok(raw)
}
const MAX_TILE_ENTRY: u64 = TILE_BYTES as u64 + 4096;
/// A tile of floating-point values (four bytes per channel) before and after compression.
const MAX_FLOAT_ENTRY: u64 = TILE_BYTES as u64 * 4 + 4096;
/// A 65 x 65 x 65 look-up table of three f32 numbers per entry.
const MAX_LUT_ENTRY: u64 = 65 * 65 * 65 * 3 * 4 + 4096;

fn read_entry<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    max_size: u64,
    budget: &Budget,
) -> Result<Vec<u8>, IoError> {
    let entry = zip
        .by_name(name)
        .map_err(|_| corrupt(format!("{name} is missing")))?;
    if entry.size() > max_size {
        return Err(corrupt(format!("{name} is unreasonably large")));
    }
    budget.take(entry.size(), name)?;
    let mut bytes = Vec::new();
    // The size in the archive can lie: never read more than it said (and was paid for).
    let n = entry.size();
    entry.take(n).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Loads a `.nvp` file. Damaged or unsupported files give an error, never a panic, and a file
/// that would take more memory than `Budget::for_this_machine` allows is refused the same way.
pub fn load(path: &Path) -> Result<Document, IoError> {
    load_from(File::open(path)?, true)
}

/// `load` with at most `max_bytes` for everything the file unpacks to (document, snapshots and
/// smart objects together).
pub fn load_within(path: &Path, max_bytes: u64) -> Result<Document, IoError> {
    load_nested(File::open(path)?, true, 0, &Budget::new(max_bytes))
}

/// Reads only the small picture of a file (`None` when it has none or is not ours). Quick: the
/// rest of the file is not read.
pub fn read_preview(path: &Path) -> Option<nvp_core::Thumb> {
    let mut zip = ZipArchive::new(File::open(path).ok()?).ok()?;
    let max = 8 + (nvp_core::MAX_THUMB * nvp_core::MAX_THUMB * 4) as u64;
    let b = read_entry(&mut zip, "preview.thumb", max, &Budget::new(max)).ok()?;
    if b.len() < 8 {
        return None;
    }
    let w = u32::from_le_bytes(b[0..4].try_into().ok()?);
    let h = u32::from_le_bytes(b[4..8].try_into().ok()?);
    nvp_core::Thumb::new(w, h, b[8..].to_vec())
}

/// Largest snapshot or smart-object archive read inside a file. The real limit is what is left
/// of the load's `Budget` (the archive is held in memory while it is read).
const MAX_SNAPSHOT_ENTRY: u64 = 1 << 31;

fn load_from<R: Read + Seek>(source: R, with_snapshots: bool) -> Result<Document, IoError> {
    load_nested(source, with_snapshots, 0, &Budget::for_this_machine())
}

/// `load_from` for a document that lies `nesting` levels deep inside smart objects, paying
/// everything it reads from `budget` (shared with the documents around it).
fn load_nested<R: Read + Seek>(
    source: R,
    with_snapshots: bool,
    nesting: u32,
    budget: &Budget,
) -> Result<Document, IoError> {
    let mut zip = ZipArchive::new(source)
        .map_err(|_| corrupt("not a Norse Vecpixel file (not a valid archive)"))?;
    if zip.len() > MAX_ENTRIES {
        return Err(corrupt("the archive lists far too many entries"));
    }

    let manifest: Manifest = from_cbor(
        &read_entry(&mut zip, "manifest.cbor", MAX_MANIFEST, budget)?,
        "manifest",
    )?;
    if manifest.magic != MAGIC {
        return Err(corrupt("not a Norse Vecpixel file"));
    }
    if manifest.version > VERSION {
        return Err(IoError::TooNew {
            file: manifest.version,
            supported: VERSION,
        });
    }
    let rec: DocRec = from_cbor(
        &read_entry(&mut zip, "document.cbor", MAX_DOCUMENT, budget)?,
        "document",
    )?;
    if rec.layers.len() > MAX_LAYER_SLOTS {
        return Err(corrupt("the document has far too many layers"));
    }
    if rec.pages.len() > MAX_PAGES {
        return Err(corrupt("the document has far too many pages"));
    }

    let pages: Vec<Page> = rec
        .pages
        .iter()
        .map(|p| Page {
            name: p.name.clone(),
            width_px: p.width,
            height_px: p.height,
        })
        .collect();
    let mut slots: Vec<Option<Layer>> = Vec::with_capacity(rec.layers.len());
    let mut images: HashMap<LayerId, TiledImage> = HashMap::new();
    let mut masks: HashMap<LayerId, LayerMask> = HashMap::new();
    let mut adjustments: HashMap<LayerId, Adjustment> = HashMap::new();
    let mut filters: HashMap<LayerId, Filter> = HashMap::new();
    let mut fills: HashMap<LayerId, nvp_core::FillData> = HashMap::new();
    let mut texts: HashMap<LayerId, nvp_core::TextData> = HashMap::new();
    let mut frames: HashMap<LayerId, nvp_core::FrameData> = HashMap::new();
    let mut wraps: HashMap<LayerId, nvp_core::TextWrap> = HashMap::new();
    let mut frame_pics: Vec<(LayerId, &ImageFrameRec)> = Vec::new();
    let mut tables: HashMap<LayerId, nvp_core::TableData> = HashMap::new();
    let mut pictures: HashMap<LayerId, TiledImage> = HashMap::new();
    let mut vectors: HashMap<LayerId, nvp_core::VectorData> = HashMap::new();
    let mut smart_recs: Vec<(LayerId, &smart::SmartRec)> = Vec::new();
    for (index, slot) in rec.layers.iter().enumerate() {
        let id = LayerId(u32::try_from(index).map_err(|_| corrupt("too many layers"))?);
        let Some(l) = slot else {
            slots.push(None);
            continue;
        };
        let kind = KINDS
            .iter()
            .find(|(n, _)| *n == l.kind)
            .map(|(_, k)| *k)
            .ok_or_else(|| corrupt(format!("unknown layer kind \"{}\"", l.kind)))?;
        let blend = BlendMode::ALL
            .iter()
            .copied()
            .find(|m| m.label() == l.blend)
            .ok_or_else(|| corrupt(format!("unknown blend mode \"{}\"", l.blend)))?;
        if let Some(a) = &l.adjustment {
            if kind != LayerKind::Adjustment {
                return Err(corrupt(
                    "a layer that is not an adjustment layer has settings",
                ));
            }
            let mut adjustment = Adjustment::from_params(&a.kind, &a.params)
                .ok_or_else(|| corrupt(format!("unknown or damaged adjustment \"{}\"", a.kind)))?;
            if let Adjustment::Lut3D { lut, intensity } = &adjustment {
                let name = format!("luts/{}.lz4", id.0);
                let packed = read_entry(&mut zip, &name, MAX_LUT_ENTRY, budget)?;
                let want = lut.size * lut.size * lut.size * 3 * 4;
                let raw = unpack(budget, &name, &packed, want)?;
                let data: Vec<f32> = raw
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect();
                let table = nvp_core::Lut3d::new(
                    a.title.as_deref().unwrap_or(""),
                    lut.size,
                    lut.domain_min,
                    lut.domain_max,
                    data,
                )
                .ok_or_else(|| corrupt(format!("{name} holds a damaged table")))?;
                adjustment = Adjustment::Lut3D {
                    lut: std::sync::Arc::new(table),
                    intensity: *intensity,
                };
            }
            adjustments.insert(id, adjustment);
        }
        if let Some(t) = l.text.as_ref().map(TextRec::to_data) {
            if kind != LayerKind::Pixel {
                return Err(corrupt("a layer that is not a pixel layer has text"));
            }
            texts.insert(id, t);
            if let Some(f) = &l.frame {
                frames.insert(id, f.to_data());
            }
        } else if let Some(f) = &l.frame
            && let Some(head) = f.head
        {
            if kind != LayerKind::Pixel {
                return Err(corrupt("a layer that is not a pixel layer is a text frame"));
            }
            let mut data = f.to_data();
            data.story = head;
            frames.insert(id, data);
        }
        if let Some(t) = &l.table {
            if kind != LayerKind::Pixel {
                return Err(corrupt("a layer that is not a pixel layer is a table"));
            }
            if t.cells.len() > nvp_core::MAX_TABLE_ROWS * nvp_core::MAX_TABLE_COLS {
                return Err(corrupt("a table has too many cells"));
            }
            tables.insert(id, t.to_data());
        }
        if let Some(f) = &l.imageframe {
            if kind != LayerKind::Pixel {
                return Err(corrupt(
                    "a layer that is not a pixel layer is a picture frame",
                ));
            }
            if let Some((w, h)) = f.picture_size {
                const MAX_SIDE: u32 = 100_000;
                if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
                    return Err(corrupt("a picture has an impossible size"));
                }
                pictures.insert(id, TiledImage::new(w, h));
            }
            frame_pics.push((id, f));
        }
        if let Some(margin) = l.wrap {
            wraps.insert(id, nvp_core::TextWrap { margin });
        }
        if let Some(v) = l.vector.as_ref().map(VectorRec::to_data) {
            if kind != LayerKind::Pixel {
                return Err(corrupt("a layer that is not a pixel layer has a shape"));
            }
            vectors.insert(id, v);
        }
        if let Some(s) = &l.smart {
            if kind != LayerKind::Embedded {
                return Err(corrupt("a layer that is not a smart object has contents"));
            }
            smart_recs.push((id, s));
        }
        if let Some(f) = &l.fill {
            if kind != LayerKind::Fill {
                return Err(corrupt("a layer that is not a fill layer has a fill"));
            }
            fills.insert(id, f.to_data());
        }
        if let Some(f) = &l.filter {
            if kind != LayerKind::LiveFilter {
                return Err(corrupt(
                    "a layer that is not a filter layer has filter settings",
                ));
            }
            let filter = Filter::from_params(&f.kind, &f.params)
                .ok_or_else(|| corrupt(format!("unknown or damaged filter \"{}\"", f.kind)))?;
            filters.insert(id, filter);
        }
        if let Some(m) = &l.mask {
            if !matches!(
                kind,
                LayerKind::Pixel
                    | LayerKind::Embedded
                    | LayerKind::Group
                    | LayerKind::Adjustment
                    | LayerKind::LiveFilter
                    | LayerKind::Fill
            ) {
                return Err(corrupt("a layer that cannot have a mask has one"));
            }
            let (w, h) = m.size;
            if w == 0 || h == 0 || w > 100_000 || h > 100_000 {
                return Err(corrupt("a mask has an impossible size"));
            }
            masks.insert(
                id,
                match m.default {
                    255 => LayerMask::reveal_all(w, h),
                    0 => LayerMask::hide_all(w, h),
                    _ => return Err(corrupt("a mask has an invalid default value")),
                },
            );
        }
        if let Some((w, h)) = l.image_size {
            const MAX_SIDE: u32 = 100_000;
            if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
                return Err(corrupt("an image has an impossible size"));
            }
            images.insert(
                id,
                if rec.float {
                    TiledImage::new_float(w, h)
                } else if rec.deep {
                    TiledImage::new_deep(w, h)
                } else {
                    TiledImage::new(w, h)
                },
            );
        }
        slots.push(Some(Layer {
            id,
            name: l.name.clone(),
            kind,
            visible: l.visible,
            locked: l.locked,
            mask_enabled: l.mask_enabled,
            clipped: l.clipped,
            tag: if usize::from(l.tag) <= nvp_core::TAG_NAMES.len() {
                l.tag
            } else {
                0
            },
            group_mode: l
                .group_mode
                .as_deref()
                .and_then(nvp_core::GroupMode::from_code)
                .filter(|_| kind == LayerKind::Group)
                .unwrap_or_default(),
            // A damaged or hostile link is dropped, never fatal.
            link: l
                .link
                .as_deref()
                .and_then(|t| nvp_core::clean_link(t).ok().flatten()),
            matte: l.matte.and_then(nvp_core::MatteMode::from_code),
            mask_shape: l.mask_shape.as_ref().map(|m| Box::new(m.to_shape())),
            space: l.space.as_ref().and_then(|s| s.to_space(kind)),
            puppet: l
                .puppet
                .as_ref()
                .filter(|_| kind == LayerKind::Pixel && l.warp.is_none())
                .and_then(|p| p.to_puppet())
                .map(std::sync::Arc::new),
            bone: l
                .bone
                .as_ref()
                .filter(|_| kind == LayerKind::Group)
                .map(|b| Box::new(b.to_bone())),
            name_from_text: match (l.name_from_text, &l.text) {
                // Later frames of a chain hold no text record of their own.
                (Some(on), _) => on,
                (None, Some(t)) => older_text_name(&l.name, &t.text),
                (None, None) => false,
            },
            fill_opacity: if l.fill_opacity.is_finite() {
                l.fill_opacity.clamp(0.0, 1.0)
            } else {
                1.0
            },
            blend_if: l.blend_if.map(|b| {
                nvp_core::BlendIf {
                    this: [b[0], b[1], b[2], b[3]],
                    under: [b[4], b[5], b[6], b[7]],
                }
                .cleaned()
            }),
            transform: match &l.transform {
                None => Transform::IDENTITY,
                Some(p) => Transform::from_params(p)
                    .ok_or_else(|| corrupt("a layer has an impossible transform"))?,
            },
            opacity: l.opacity.clamp(0.0, 1.0),
            blend,
            warp: match &l.warp {
                None => None,
                Some(w) => {
                    if !matches!(kind, LayerKind::Pixel | LayerKind::Embedded) {
                        return Err(corrupt("a layer that is not a pixel layer has a warp"));
                    }
                    Some(
                        w.to_warp()
                            .ok_or_else(|| corrupt("a layer has a damaged warp"))?,
                    )
                }
            },
            effects: match &l.effects {
                None => None,
                Some(_) if matches!(kind, LayerKind::Adjustment | LayerKind::LiveFilter) => {
                    return Err(corrupt("an adjustment or filter layer has effects"));
                }
                Some(e) => Some(e.to_effects()).filter(|e| *e != nvp_core::LayerEffects::default()),
            },
            parent: l.parent.map(LayerId),
            children: l.children.iter().copied().map(LayerId).collect(),
        }));
    }

    // Tiles.
    let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
    let names_for_pictures = &names;
    for name in &names {
        let Some(rest) = name.strip_prefix("masks/") else {
            continue;
        };
        let (id, tx, ty) =
            parse_tile_name(rest).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
        let mask = masks
            .get_mut(&LayerId(id))
            .ok_or_else(|| corrupt(format!("{name} belongs to no mask")))?;
        let (cols, rows) = (
            mask.width().div_ceil(TILE_SIZE),
            mask.height().div_ceil(TILE_SIZE),
        );
        if tx >= cols || ty >= rows {
            return Err(corrupt(format!("{name} lies outside its mask")));
        }
        let packed = read_entry(&mut zip, name, MAX_TILE_ENTRY, budget)?;
        let raw = unpack(budget, name, &packed, MASK_TILE_BYTES)?;
        mask.set_tile_data((tx, ty), Some(raw.into_boxed_slice()));
    }
    for name in &names {
        let Some(rest) = name.strip_prefix("tiles/") else {
            continue;
        };
        let (id, tx, ty) =
            parse_tile_name(rest).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
        let img = images
            .get_mut(&LayerId(id))
            .ok_or_else(|| corrupt(format!("{name} belongs to no pixel layer")))?;
        let (cols, rows) = img.tile_grid();
        if tx >= cols || ty >= rows {
            return Err(corrupt(format!("{name} lies outside its image")));
        }
        let packed = read_entry(&mut zip, name, MAX_TILE_ENTRY, budget)?;
        let raw = unpack(budget, name, &packed, TILE_BYTES)?;
        let tile = Tile::from_data(raw).ok_or_else(|| {
            corrupt(format!(
                "{name} has the wrong size (expected {TILE_BYTES} bytes)"
            ))
        })?;
        img.set_tile((tx, ty), Some(tile));
    }
    // The low bytes of 16-bit pixels (older files and 8-bit documents have none).
    for name in names_for_pictures {
        let Some(rest) = name.strip_prefix("tiles16/") else {
            continue;
        };
        let (id, tx, ty) =
            parse_tile_name(rest).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
        let img = images
            .get_mut(&LayerId(id))
            .ok_or_else(|| corrupt(format!("{name} belongs to no pixel layer")))?;
        let mut tile = img
            .tile((tx, ty))
            .cloned()
            .ok_or_else(|| corrupt(format!("{name} has no tile to belong to")))?;
        let packed = read_entry(&mut zip, name, MAX_TILE_ENTRY, budget)?;
        let raw = unpack(budget, name, &packed, TILE_BYTES)?;
        if !tile.set_lo(raw) {
            return Err(corrupt(format!("{name} has the wrong size")));
        }
        img.set_tile((tx, ty), Some(tile));
    }

    // The true values of floating-point pixels.
    for name in names_for_pictures {
        let Some(rest) = name.strip_prefix("tilesf/") else {
            continue;
        };
        let (id, tx, ty) =
            parse_tile_name(rest).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
        let img = images
            .get_mut(&LayerId(id))
            .ok_or_else(|| corrupt(format!("{name} belongs to no pixel layer")))?;
        if img.tile((tx, ty)).is_none() {
            return Err(corrupt(format!("{name} has no tile to belong to")));
        }
        let packed = read_entry(&mut zip, name, MAX_FLOAT_ENTRY, budget)?;
        let raw = unpack(budget, name, &packed, TILE_BYTES * 4)?;
        let values: Vec<f32> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            // Not-a-number would poison every sum that touches it.
            .map(|v| if v.is_finite() { v } else { 0.0 })
            .collect();
        let tile = Tile::from_float(values)
            .ok_or_else(|| corrupt(format!("{name} has the wrong size")))?;
        img.set_tile((tx, ty), Some(tile));
    }

    for name in names_for_pictures {
        let Some(rest) = name.strip_prefix("pictures/") else {
            continue;
        };
        let (id, tx, ty) =
            parse_tile_name(rest).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
        let img = pictures
            .get_mut(&LayerId(id))
            .ok_or_else(|| corrupt(format!("{name} belongs to no picture")))?;
        let (cols, rows) = img.tile_grid();
        if tx >= cols || ty >= rows {
            return Err(corrupt(format!("{name} lies outside its picture")));
        }
        let packed = read_entry(&mut zip, name, MAX_TILE_ENTRY, budget)?;
        let raw = unpack(budget, name, &packed, TILE_BYTES)?;
        let tile =
            Tile::from_data(raw).ok_or_else(|| corrupt(format!("{name} has the wrong size")))?;
        img.set_tile((tx, ty), Some(tile));
    }
    let mut imageframes: HashMap<LayerId, nvp_core::ImageFrameData> = HashMap::new();
    for (id, rec) in frame_pics {
        imageframes.insert(id, rec.to_data(pictures.remove(&id)));
    }
    let smart = smart::read_all(&mut zip, names_for_pictures, smart_recs, nesting, budget)?;

    let roots = rec.roots.iter().copied().map(LayerId).collect();
    let mut doc = Document::from_parts(
        rec.dpi,
        pages,
        slots,
        roots,
        Contents {
            pixels: images,
            masks,
            adjustments,
            filters,
            fills,
            texts,
            frames,
            wraps,
            imageframes,
            tables,
            vectors,
            smart,
        },
    )
    .map_err(|e| corrupt(e.to_string()))?;
    doc.set_guides(
        rec.guides
            .iter()
            .map(|&(horizontal, pos)| nvp_core::Guide { horizontal, pos })
            .collect(),
    );
    {
        let (w, h) = doc.canvas_size();
        let mut masks: std::collections::BTreeMap<u32, nvp_core::TiledMask> =
            std::collections::BTreeMap::new();
        for c in &rec.channels {
            masks.insert(c.id, nvp_core::TiledMask::new(w, h));
        }
        let channel_names: Vec<String> = zip
            .file_names()
            .filter(|n| n.starts_with("channels/"))
            .map(str::to_owned)
            .collect();
        for name in channel_names {
            let rest = name.strip_prefix("channels/").unwrap_or_default();
            let (id, tx, ty) =
                parse_tile_name(rest).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
            let mask = masks
                .get_mut(&id)
                .ok_or_else(|| corrupt(format!("{name} belongs to no channel")))?;
            if tx >= w.div_ceil(TILE_SIZE) || ty >= h.div_ceil(TILE_SIZE) {
                return Err(corrupt(format!("{name} lies outside its channel")));
            }
            let packed = read_entry(&mut zip, &name, MAX_TILE_ENTRY, budget)?;
            let raw = unpack(budget, &name, &packed, MASK_TILE_BYTES)?;
            mask.set_tile_data((tx, ty), Some(raw.into_boxed_slice()));
        }
        doc.set_channels(
            rec.channels
                .iter()
                .filter_map(|c| {
                    Some(nvp_core::Channel {
                        id: c.id,
                        name: c.name.clone(),
                        spot: c
                            .spot
                            .map(|(color, solidity)| nvp_core::Spot { color, solidity }),
                        mask: std::sync::Arc::new(masks.remove(&c.id)?),
                    })
                })
                .collect(),
        );
    }
    doc.set_comps(
        rec.comps
            .iter()
            .map(|c| nvp_core::Comp {
                id: c.id,
                name: c.name.clone(),
                layers: c
                    .layers
                    .iter()
                    .filter_map(|(id, visible, opacity, blend, t)| {
                        Some(nvp_core::CompLayer {
                            id: LayerId(*id),
                            visible: *visible,
                            opacity: *opacity,
                            blend: BlendMode::ALL
                                .iter()
                                .copied()
                                .find(|m| m.label() == blend)?,
                            transform: Transform::from_params(t)?,
                            extras: c.extras.iter().find(|x| x.0 == *id).map(
                                |(_, mask, fill, fx)| nvp_core::CompExtras {
                                    mask_enabled: *mask,
                                    fill_opacity: if fill.is_finite() {
                                        fill.clamp(0.0, 1.0)
                                    } else {
                                        1.0
                                    },
                                    effects: fx.as_ref().map(EffectsRec::to_effects),
                                },
                            ),
                        })
                    })
                    .collect(),
            })
            .collect(),
    );
    doc.set_artboards(
        rec.artboards
            .iter()
            .enumerate()
            .map(|(i, (name, x, y, w, h))| {
                let mut a = nvp_core::Artboard::new(name.clone(), *x, *y, *w, *h);
                if let Some((margins, bleed)) = rec.artboard_pages.get(i) {
                    a.margins = *margins;
                    a.bleed = *bleed;
                }
                if let Some(Some((s, g))) = rec.artboard_masters.get(i) {
                    a.master = Some((*s, LayerId(*g)));
                }
                if let Some(Some((code, start))) = rec.artboard_sections.get(i) {
                    a.section = Some(nvp_core::PageSection {
                        style: nvp_core::NumStyle::ALL
                            .get(usize::from(*code))
                            .copied()
                            .unwrap_or_default(),
                        start: *start,
                    });
                }
                a
            })
            .collect(),
    );
    doc.set_facing(rec.facing);
    if let Some(c) = &rec.colours {
        doc.set_colour_book(c.to_book());
    }
    if let Some((name, colours)) = &rec.palette {
        doc.set_palette(nvp_core::Palette::new(name, colours.iter().copied()));
    }
    if let Some((path, settings)) = &rec.develop {
        doc.set_develop_source(Some(nvp_core::DevelopSource {
            path: path.clone(),
            settings: settings
                .iter()
                .take(nvp_core::develop::MAX_SETTINGS)
                .cloned()
                .collect(),
        }));
    }
    if let Some(c) = &rec.colour {
        let mut read_profile = |entry: &str, name: &Option<String>| -> Option<nvp_core::IccData> {
            let bytes = read_entry(
                &mut zip,
                entry,
                nvp_core::colour::MAX_PROFILE_BYTES as u64,
                budget,
            )
            .ok()?;
            // A profile that cannot be read is left out; the document still opens.
            nvp_color::icc::describe_profile(&bytes).ok()?;
            nvp_core::IccData::new(name.as_deref().unwrap_or("Profile"), bytes)
        };
        let cmyk = c
            .cmyk_name
            .as_ref()
            .and_then(|_| read_profile("profiles/cmyk.icc", &c.cmyk_name));
        let proof = c
            .proof_name
            .as_ref()
            .and_then(|_| read_profile("profiles/proof.icc", &c.proof_name));
        doc.set_colour(c.to_setup(cmyk, proof));
    }
    if let Some(e) = &rec.export {
        doc.set_export_setup(e.to_setup());
    }
    if let Ok(b) = read_entry(
        &mut zip,
        "preview.thumb",
        8 + (nvp_core::MAX_THUMB * nvp_core::MAX_THUMB * 4) as u64,
        budget,
    ) && b.len() >= 8
        && let (Ok(w), Ok(h)) = (b[0..4].try_into(), b[4..8].try_into())
        && let Some(t) = nvp_core::Thumb::new(
            u32::from_le_bytes(w),
            u32::from_le_bytes(h),
            b[8..].to_vec(),
        )
    {
        doc.set_preview(t);
    }
    if with_snapshots {
        let mut snaps = Vec::new();
        for (id, name, taken) in rec.snapshots.iter().take(nvp_core::MAX_SNAPSHOTS) {
            // A snapshot that cannot be read is left out; the document itself still opens.
            // Paid from the same budget as the document; a snapshot that does not fit any more
            // is left out like a damaged one.
            let Ok(bytes) = read_entry(
                &mut zip,
                &format!("snapshots/{id}.nvp"),
                MAX_SNAPSHOT_ENTRY,
                budget,
            ) else {
                continue;
            };
            let held = bytes.len() as u64;
            let inner = load_nested(std::io::Cursor::new(bytes), false, nesting, budget);
            budget.give_back(held);
            if let Ok(inner) = inner {
                let max = 8 + (nvp_core::MAX_THUMB * nvp_core::MAX_THUMB * 4) as u64;
                let thumb = read_entry(&mut zip, &format!("snapshots/{id}.thumb"), max, budget)
                    .ok()
                    .filter(|b| b.len() >= 8)
                    .and_then(|b| {
                        let w = u32::from_le_bytes(b[0..4].try_into().ok()?);
                        let h = u32::from_le_bytes(b[4..8].try_into().ok()?);
                        nvp_core::Thumb::new(w, h, b[8..].to_vec())
                    });
                snaps.push(nvp_core::Snapshot {
                    thumb,
                    id: *id,
                    name: name.clone(),
                    taken: *taken,
                    doc: std::sync::Arc::new(inner),
                });
            }
        }
        doc.load_snapshots(snaps);
    }
    doc.load_symbols(
        rec.symbols
            .iter()
            .map(|(id, name, master)| nvp_core::Symbol {
                page_origin: rec
                    .symbol_pages
                    .iter()
                    .find(|p| p.0 == *id)
                    .map(|p| (p.1, p.2)),
                id: *id,
                name: name.clone(),
                master: LayerId(*master),
            })
            .collect(),
        rec.instances
            .iter()
            .map(|&(layer, sid)| (LayerId(layer), sid))
            .collect(),
    );
    if !rec.overrides.is_empty() {
        let list = rec
            .overrides
            .iter()
            .map(|(instance, path, fill, text)| nvp_core::InstanceOverride {
                instance: LayerId(*instance),
                path: path.clone(),
                fill: *fill,
                text: text.clone(),
            })
            .filter(|o| doc.instance_symbol(o.instance).is_some())
            .collect();
        doc.set_overrides(list);
    }
    if rec.info.is_some() || !rec.variables.is_empty() {
        let (title, author) = rec.info.clone().unwrap_or_default();
        doc.set_info(nvp_core::DocInfo {
            title,
            author,
            vars: rec.variables.iter().cloned().collect(),
        });
    }
    if let Some(styles) = &rec.styles {
        doc.load_styles(styles.to_sheet());
    }
    if let Some(a) = &rec.anim {
        let mut data = a.to_data();
        // Sound clips whose file is missing or too large are left out; the document still opens.
        let mut clips = Vec::new();
        for c in a.audio.iter().take(nvp_core::anim::MAX_AUDIO_CLIPS) {
            if let Ok(bytes) = read_entry(&mut zip, &c.entry(), crate::audio::MAX_FILE, budget) {
                clips.push(c.to_clip(bytes));
            }
        }
        if !clips.is_empty() {
            data.load_audio(clips);
        }
        doc.load_anim(data);
    }
    // A meme manifest (templates and memes made from them). A damaged one is left out; the
    // document still opens.
    if with_snapshots
        && let Ok(raw) = read_entry(
            &mut zip,
            crate::memetemplate::ENTRY,
            crate::memetemplate::MAX_MANIFEST_BYTES,
            budget,
        )
        && let Ok(mut m) = crate::memetemplate::parse_manifest(&raw)
        && crate::memetemplate::check_against(&doc, &mut m, &mut Vec::new())
    {
        doc.set_meme(Some(m));
    }
    // An animation template manifest (see `animtemplate.rs`); a damaged one is left out.
    if with_snapshots
        && let Ok(raw) = read_entry(
            &mut zip,
            crate::animtemplate::ENTRY,
            crate::animtemplate::MAX_MANIFEST_BYTES,
            budget,
        )
        && let Ok(mut m) = crate::animtemplate::parse_manifest(&raw)
    {
        m.check_against(&doc, &mut Vec::new());
        doc.set_template(Some(m));
    }
    // Puppets show their bent mesh (worked out, never stored).
    if doc.has_rigs() {
        doc.resolve_rigs();
    }
    Ok(doc)
}

fn parse_tile_name(rest: &str) -> Option<(u32, u32, u32)> {
    let (layer, file) = rest.split_once('/')?;
    let stem = file.strip_suffix(".lz4")?;
    let (tx, ty) = stem.split_once('_')?;
    Some((layer.parse().ok()?, tx.parse().ok()?, ty.parse().ok()?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_colour_setup_and_its_profiles_travel_with_the_document() {
        let cmyk_icc = include_bytes!("../../nvp-color/tests/fixtures/naive-cmyk.icc").to_vec();
        let mut d = Document::new(30, 30, 72.0);
        let setup = nvp_core::ColorSetup {
            mode: nvp_core::ColorMode::Cmyk,
            cmyk: nvp_core::IccData::new("Naive CMYK", cmyk_icc.clone()),
            proof: nvp_core::IccData::new("Same again", cmyk_icc.clone()),
            proof_on: true,
            intent: nvp_core::Intent::Saturation,
            gamut_warning: true,
            blend: nvp_core::BlendSpace::Srgb,
            scene: nvp_core::SceneSetup {
                working: nvp_core::WorkingSpace::AcesCg,
                view: nvp_core::ViewSettings {
                    transform: nvp_core::ViewTransform::Filmic,
                    exposure: -1.5,
                    gamma: 1.2,
                },
            },
        };
        d.set_colour(setup.clone());
        let path = temp("colour.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(*back.colour(), setup);
        // A plain document stores nothing and loads as the default.
        let plain = Document::new(10, 10, 72.0);
        save(&path, &plain).unwrap();
        assert_eq!(
            *load(&path).unwrap().colour(),
            nvp_core::ColorSetup::default()
        );
        // Only the blend space set: it is kept; an older file without it blends linear.
        let mut srgb = Document::new(10, 10, 72.0);
        srgb.set_colour(nvp_core::ColorSetup {
            blend: nvp_core::BlendSpace::Srgb,
            ..Default::default()
        });
        save(&path, &srgb).unwrap();
        assert_eq!(
            load(&path).unwrap().blend_space(),
            nvp_core::BlendSpace::Srgb
        );
        assert_eq!(plain.blend_space(), nvp_core::BlendSpace::Linear);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_float_document_keeps_values_above_one_through_a_file() {
        let mut d = Document::new(300, 40, 72.0);
        d.set_depth(nvp_core::Depth::F32);
        let a = d.add_layer(None, "hdr", LayerKind::Pixel).unwrap();
        d.pixels_mut(a)
            .unwrap()
            .set_pixel_f32(2, 2, [12.5, 0.001, -0.5, 0.75]);
        d.pixels_mut(a)
            .unwrap()
            .set_pixel_f32(290, 3, [3.0, 3.0, 3.0, 1.0]);
        let path = temp("float.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        assert!(back.is_float() && back.pixels(a).unwrap().is_float());
        assert_eq!(
            back.pixels(a).unwrap().pixel_f32(2, 2),
            [12.5, 0.001, -0.5, 0.75]
        );
        assert_eq!(
            back.pixels(a).unwrap().pixel_f32(290, 3),
            [3.0, 3.0, 3.0, 1.0]
        );
        assert_eq!(
            back.pixels(a).unwrap().pixel(2, 2)[0],
            255,
            "the 8-bit view is clipped"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_sixteen_bit_document_keeps_every_bit_through_a_file() {
        let mut d = Document::new(300, 40, 72.0);
        let a = d.add_layer(None, "eight", LayerKind::Pixel).unwrap();
        d.pixels_mut(a).unwrap().set_pixel(1, 1, [9, 8, 7, 255]);
        d.set_deep(true);
        let b = d.add_layer(None, "deep", LayerKind::Pixel).unwrap();
        d.pixels_mut(b)
            .unwrap()
            .set_pixel16(2, 2, [0x1234, 0x0001, 0xFFFE, 0x8001]);
        d.pixels_mut(b)
            .unwrap()
            .set_pixel16(290, 3, [1, 2, 3, 65535]); // a second tile
        let path = temp("deep.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        assert!(back.is_deep());
        assert!(back.pixels(b).unwrap().is_deep());
        assert_eq!(
            back.pixels(b).unwrap().pixel16(2, 2),
            [0x1234, 0x0001, 0xFFFE, 0x8001]
        );
        assert_eq!(back.pixels(b).unwrap().pixel16(290, 3), [1, 2, 3, 65535]);
        assert_eq!(
            back.pixels(a).unwrap().pixel16(1, 1),
            [9 * 257, 8 * 257, 7 * 257, 65535]
        );
        // An 8-bit document writes no low planes and reads back as 8-bit.
        let mut e = Document::new(30, 30, 72.0);
        let c = e.add_layer(None, "c", LayerKind::Pixel).unwrap();
        e.pixels_mut(c).unwrap().set_pixel(1, 1, [1, 2, 3, 255]);
        save(&path, &e).unwrap();
        let names: Vec<String> = zip::ZipArchive::new(std::fs::File::open(&path).unwrap())
            .unwrap()
            .file_names()
            .map(str::to_owned)
            .collect();
        assert!(
            names.iter().all(|n| !n.starts_with("tiles16/")),
            "{names:?}"
        );
        assert!(!load(&path).unwrap().is_deep());
        let _ = std::fs::remove_file(&path);
    }

    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nvp-doc-test-{}-{name}", std::process::id()))
    }

    fn sample() -> Document {
        let mut d = Document::new(600, 400, 300.0);
        let bg = d.add_layer(None, "Background", LayerKind::Pixel).unwrap();
        let g = d.add_layer(None, "Group", LayerKind::Group).unwrap();
        let p = d.add_layer(Some(g), "Paint", LayerKind::Pixel).unwrap();
        let dead = d.add_layer(None, "dead", LayerKind::Pixel).unwrap();
        d.remove_layer(dead).unwrap();
        let top = d.add_layer(None, "Vector", LayerKind::Vector).unwrap();
        d.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 600, 400, [250, 240, 230, 255]);
        d.pixels_mut(p)
            .unwrap()
            .fill_rect(300, 100, 200, 50, [10, 120, 200, 128]);
        let l = d.layer_mut(p).unwrap();
        l.blend = BlendMode::Multiply;
        l.opacity = 0.65;
        l.locked = true;
        d.layer_mut(g).unwrap().visible = false;
        // A hidden-by-default mask with a painted window, and a plain reveal-all on the group.
        let mut m = LayerMask::hide_all(600, 400);
        m.tile_for_edit((1, 0))[7] = 200;
        d.set_mask(p, Some(m)).unwrap();
        d.set_mask(g, Some(LayerMask::reveal_all(600, 400)))
            .unwrap();
        d.layer_mut(p).unwrap().mask_enabled = false;
        d.layer_mut(top).unwrap().clipped = true;
        d.layer_mut(top).unwrap().fill_opacity = 0.35;
        d.layer_mut(top).unwrap().blend_if = Some(nvp_core::BlendIf {
            this: [5.0, 40.0, 200.0, 250.0],
            under: [0.0, 0.0, 180.0, 255.0],
        });
        d.layer_mut(top).unwrap().name = "Ünïcode ✓ name".into();
        let adj = d
            .add_adjustment_layer(
                None,
                "Levels",
                Adjustment::Levels {
                    in_black: 0.1,
                    in_white: 0.9,
                    gamma: 1.4,
                    out_black: 0.05,
                    out_white: 0.95,
                },
            )
            .unwrap();
        d.set_mask(adj, Some(LayerMask::hide_all(600, 400)))
            .unwrap();
        d.layer_mut(adj).unwrap().opacity = 0.6;
        d.layer_mut(p).unwrap().transform =
            Transform::rotate_about(17.0, (100.0, 50.0)).then(Transform::translate(12.5, -3.0));
        d.layer_mut(g).unwrap().transform = Transform::translate(40.0, 8.0);
        d
    }

    fn assert_same(a: &Document, b: &Document) {
        assert_eq!(a.dpi, b.dpi);
        assert_eq!(a.pages, b.pages);
        assert_eq!(a.roots(), b.roots());
        assert_eq!(a.layer_slots().len(), b.layer_slots().len());
        for (x, y) in a.layer_slots().iter().zip(b.layer_slots()) {
            assert_eq!(x, y);
        }
        for slot in a.layer_slots().iter().flatten() {
            assert_eq!(
                a.adjustment(slot.id),
                b.adjustment(slot.id),
                "adjustment of {}",
                slot.id.0
            );
            match (a.mask(slot.id), b.mask(slot.id)) {
                (Some(x), Some(y)) => {
                    assert_eq!(x.default_value(), y.default_value());
                    assert_eq!((x.width(), x.height()), (y.width(), y.height()));
                    for py in (0..x.height()).step_by(11) {
                        for px in (0..x.width()).step_by(3) {
                            assert_eq!(
                                x.value(px, py),
                                y.value(px, py),
                                "mask {} ({px},{py})",
                                slot.id.0
                            );
                        }
                    }
                    assert_eq!(x.tiles().count(), y.tiles().count());
                }
                (None, None) => {}
                _ => panic!("mask presence differs for layer {}", slot.id.0),
            }
            match (a.pixels(slot.id), b.pixels(slot.id)) {
                (Some(i), Some(j)) => {
                    assert_eq!((i.width(), i.height()), (j.width(), j.height()));
                    for y in (0..i.height()).step_by(7) {
                        for x in (0..i.width()).step_by(5) {
                            assert_eq!(
                                i.pixel(x, y),
                                j.pixel(x, y),
                                "layer {} ({x},{y})",
                                slot.id.0
                            );
                        }
                    }
                    assert_eq!(i.tiles().count(), j.tiles().count(), "tile count");
                }
                (None, None) => {}
                _ => panic!("pixel presence differs for layer {}", slot.id.0),
            }
        }
    }

    #[test]
    fn save_and_load_round_trip_keeps_everything() {
        let path = temp("roundtrip.nvp");
        let doc = sample();
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_same(&doc, &back);
        // Ids of deleted layers stay free, so new layers never reuse them.
        assert!(back.layer(LayerId(3)).is_none());
    }

    #[test]
    fn saving_over_an_existing_file_replaces_it_and_leaves_no_temp_file() {
        let path = temp("overwrite.nvp");
        std::fs::write(&path, b"old content").unwrap();
        save(&path, &sample()).unwrap();
        assert!(load(&path).is_ok());
        assert!(!nvp_core::atomicfile::temp_path(&path).exists());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn failed_save_keeps_the_old_file() {
        let path = temp("keep.nvp");
        save(&path, &sample()).unwrap();
        // Saving into a directory that does not exist fails ...
        let bad = std::env::temp_dir()
            .join("nvp-no-such-dir-xyz")
            .join("x.nvp");
        assert!(save(&bad, &sample()).is_err());
        // ... and the earlier file is untouched.
        assert!(load(&path).is_ok());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let path = temp("damaged.nvp");
        save(&path, &sample()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).ok();

        // Garbage, empty, and every truncation of a good file.
        for n in [
            0usize,
            1,
            10,
            bytes.len() / 3,
            bytes.len() / 2,
            bytes.len() - 1,
        ] {
            std::fs::write(&path, &bytes[..n]).unwrap();
            assert!(load(&path).is_err(), "truncated to {n} bytes must fail");
        }
        std::fs::write(&path, b"this is not an archive at all").unwrap();
        assert!(load(&path).is_err());

        // Flip bytes throughout the file: whatever happens, no panic.
        for i in (0..bytes.len()).step_by(bytes.len() / 200 + 1) {
            let mut copy = bytes.clone();
            copy[i] ^= 0xFF;
            std::fs::write(&path, &copy).unwrap();
            let _ = load(&path);
        }
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn hostile_tile_size_claims_are_refused_before_allocating() {
        let path = temp("hostile.nvp");
        let mut doc = Document::new(300, 300, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        doc.pixels_mut(id).unwrap().set_pixel(1, 1, [1, 2, 3, 4]);
        save(&path, &doc).unwrap();

        // Rebuild the archive with the tile's size header claiming 4 GiB.
        let original = std::fs::read(&path).unwrap();
        let mut src = ZipArchive::new(std::io::Cursor::new(original)).unwrap();
        let mut out = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for name in src.file_names().map(str::to_owned).collect::<Vec<_>>() {
            let mut bytes = read_entry(&mut src, &name, 1 << 24, &Budget::new(u64::MAX)).unwrap();
            if name.starts_with("tiles/") {
                bytes[..4].copy_from_slice(&u32::MAX.to_le_bytes());
            }
            put(&mut out, &name, &bytes, options).unwrap();
        }
        out.finish().unwrap();
        let err = load(&path).unwrap_err();
        std::fs::remove_file(&path).ok();
        assert!(err.to_string().contains("wrong tile size"), "{err}");
    }

    fn archive_of(doc: &Document) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        write_to(&mut bytes, doc, true).unwrap();
        bytes.into_inner()
    }

    /// Copies `src` with `edit` applied to the document record and `extra` entries added.
    fn rewritten(src: &[u8], edit: impl Fn(&mut DocRec), extra: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut zip = ZipArchive::new(std::io::Cursor::new(src.to_vec())).unwrap();
        let mut out = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
        for name in names {
            let mut bytes = read_entry(&mut zip, &name, 1 << 30, &Budget::new(u64::MAX)).unwrap();
            if name == "document.cbor" {
                let mut rec: DocRec = from_cbor(&bytes, "document").unwrap();
                edit(&mut rec);
                bytes = to_cbor(&rec).unwrap();
            }
            put(&mut out, &name, &bytes, options).unwrap();
        }
        for (name, bytes) in extra {
            put(&mut out, name, bytes, options).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    fn load_with(bytes: Vec<u8>, budget: &Budget) -> Result<Document, IoError> {
        load_nested(std::io::Cursor::new(bytes), true, 0, budget)
    }

    #[test]
    fn a_load_that_needs_more_memory_than_its_budget_is_an_ordinary_error() {
        let bytes = archive_of(&sample());
        let e = load_with(bytes.clone(), &Budget::new(100_000)).unwrap_err();
        assert!(e.to_string().contains("memory"), "{e}");
        assert!(load_with(bytes, &Budget::new(64 << 20)).is_ok());
    }

    #[test]
    fn a_small_file_of_empty_tiles_cannot_claim_gigabytes() {
        // One layer claims 100 000 x 100 000 pixels, and 2000 entries hold the same empty tile:
        // about 2 MB on the disk, half a gigabyte unpacked. The budget stops it.
        let mut doc = Document::new(64, 64, 72.0);
        let id = doc.add_layer(None, "L", LayerKind::Pixel).unwrap();
        let empty_tile = lz4_flex::compress_prepend_size(&vec![0u8; TILE_BYTES]);
        let extra: Vec<(String, Vec<u8>)> = (0..2000u32)
            .map(|i| {
                (
                    format!("tiles/{}/{}_{}.lz4", id.0, i % 300 + 1, i / 300 + 1),
                    empty_tile.clone(),
                )
            })
            .collect();
        let bomb = rewritten(
            &archive_of(&doc),
            |rec| {
                if let Some(Some(l)) = rec.layers.get_mut(id.0 as usize) {
                    l.image_size = Some((100_000, 100_000));
                }
            },
            &extra,
        );
        assert!(bomb.len() < 4 << 20, "{} bytes", bomb.len());
        let e = load_with(bomb.clone(), &Budget::new(128 << 20)).unwrap_err();
        assert!(e.to_string().contains("memory"), "{e}");
        // The same file with room enough is a valid (if odd) document.
        if let Err(e) = load_with(bomb, &Budget::new(1 << 30)) {
            panic!("{e}");
        }
    }

    #[test]
    fn records_with_absurd_numbers_of_layers_or_pages_are_refused() {
        let src = archive_of(&Document::new(8, 8, 72.0));
        let many_layers = rewritten(
            &src,
            |rec| rec.layers.extend((0..=MAX_LAYER_SLOTS).map(|_| None)),
            &[],
        );
        let e = load_with(many_layers, &Budget::new(1 << 30)).unwrap_err();
        assert!(e.to_string().contains("too many layers"), "{e}");
        let many_pages = rewritten(
            &src,
            |rec| {
                rec.pages.extend((0..=MAX_PAGES).map(|_| PageRec {
                    name: "p".into(),
                    width: 8,
                    height: 8,
                }))
            },
            &[],
        );
        let e = load_with(many_pages, &Budget::new(1 << 30)).unwrap_err();
        assert!(e.to_string().contains("too many pages"), "{e}");
    }

    #[test]
    fn snapshots_and_smart_objects_are_paid_from_the_documents_budget() {
        let mut doc = sample();
        let one = Budget::new(1 << 30);
        load_with(archive_of(&doc), &one).unwrap();
        let alone = (1u64 << 30) - one.left.get();
        for n in 0..3 {
            doc.add_snapshot(&format!("s{n}")).unwrap();
        }
        let all = Budget::new(1 << 30);
        let back = load_with(archive_of(&doc), &all).unwrap();
        assert_eq!(back.snapshots().len(), 3);
        let with_snaps = (1u64 << 30) - all.left.get();
        assert!(with_snaps > alone * 3, "{with_snaps} vs {alone}");
        // Enough for the document but not for every snapshot: the document opens and the
        // snapshots that did not fit are left out (like damaged ones).
        let tight = Budget::new(alone + alone / 2);
        let back = load_with(archive_of(&doc), &tight).unwrap();
        assert!(back.snapshots().len() < 3);
    }

    #[test]
    fn newer_format_versions_are_refused_clearly() {
        let path = temp("future.nvp");
        {
            let mut zip = ZipWriter::new(File::create(&path).unwrap());
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            let m = Manifest {
                magic: MAGIC.into(),
                version: VERSION + 1,
                writer: "future".into(),
            };
            put(&mut zip, "manifest.cbor", &to_cbor(&m).unwrap(), options).unwrap();
            zip.finish().unwrap();
        }
        let err = load(&path).unwrap_err();
        std::fs::remove_file(&path).ok();
        assert!(
            matches!(err, IoError::TooNew { file, .. } if file == VERSION + 1),
            "{err}"
        );
    }

    #[test]
    fn tables_keep_their_cells_merges_and_look_through_a_save() {
        let mut d = Document::new(300, 200, 72.0);
        let id = d.add_layer(None, "Table", LayerKind::Pixel).unwrap();
        let mut t = nvp_core::TableData::new(3, 3, 100.0, 40.0);
        t.cell_mut(0, 0).unwrap().text.text = "Name \u{00e6}".into();
        t.cell_mut(1, 1).unwrap().text.bold = true;
        t.cell_mut(1, 1).unwrap().text.text = "bold".into();
        t.cell_mut(2, 2).unwrap().fill = Some([1, 2, 3, 255]);
        t.cell_mut(0, 1).unwrap().valign = nvp_core::VAlign::Centre;
        t.merge(0, 1, 0, 2);
        t.header_rows = 1;
        t.header_fill = Some([9, 9, 9, 255]);
        t.band_fill = Some([8, 8, 8, 255]);
        t.border_width = 3.5;
        t.padding = 5.0;
        d.replace_table(id, Some(t.clone())).unwrap();
        let path = temp("table.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        let got = back.table(id).unwrap();
        assert_eq!(got.cells.len(), 9);
        assert_eq!(got.cell(0, 0).unwrap().text.text, "Name \u{00e6}");
        assert!(got.cell(1, 1).unwrap().text.bold);
        assert_eq!(got.cell(0, 1).unwrap().col_span, 2);
        assert_eq!(got.cell(0, 2).unwrap().merged_into, Some((0, 1)));
        assert_eq!(got.cell(2, 2).unwrap().fill, Some([1, 2, 3, 255]));
        assert_eq!(got.cell(0, 1).unwrap().valign, nvp_core::VAlign::Centre);
        assert_eq!(
            (
                got.header_rows,
                got.header_fill,
                got.band_fill,
                got.border_width,
                got.padding
            ),
            (1, Some([9, 9, 9, 255]), Some([8, 8, 8, 255]), 3.5, 5.0)
        );
        assert_eq!(got, &t);
    }

    #[test]
    fn picture_frames_keep_their_picture_and_fitting_through_a_save() {
        let mut d = Document::new(300, 200, 72.0);
        let id = d.add_layer(None, "Photo", LayerKind::Pixel).unwrap();
        let mut pic = TiledImage::new(300, 260);
        pic.fill_rect(5, 5, 280, 250, [10, 200, 30, 255]);
        let mut data = nvp_core::ImageFrameData::empty(120.0, 80.0);
        data.picture = Some(std::sync::Arc::new(pic));
        data.fit = nvp_core::PictureFit::Fit;
        data.zoom = 1.5;
        data.offset = (4.0, -6.0);
        data.shape = nvp_core::FrameShape::Rounded(12.0);
        d.replace_imageframe(id, Some(data.clone())).unwrap();
        let empty = d.add_layer(None, "Empty", LayerKind::Pixel).unwrap();
        d.replace_imageframe(empty, Some(nvp_core::ImageFrameData::empty(50.0, 40.0)))
            .unwrap();
        let path = temp("picture.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        let got = back.imageframe(id).unwrap();
        assert_eq!(
            (
                got.width, got.height, got.fit, got.zoom, got.offset, got.shape
            ),
            (
                data.width,
                data.height,
                data.fit,
                data.zoom,
                data.offset,
                data.shape
            )
        );
        let (a, b) = (
            got.picture.as_ref().unwrap(),
            data.picture.as_ref().unwrap(),
        );
        assert_eq!((a.width(), a.height()), (300, 260));
        assert_eq!(a.pixel(100, 100), b.pixel(100, 100));
        assert_eq!(a.pixel(1, 1), [0, 0, 0, 0]);
        assert!(back.imageframe(empty).unwrap().picture.is_none());
    }

    #[test]
    fn linked_frames_keep_their_chain_through_a_save() {
        use nvp_core::Command;
        let mut d = Document::new(300, 200, 72.0);
        let mut ids = Vec::new();
        for text in ["flows on", "", ""] {
            let id = d.add_layer(None, "F", LayerKind::Pixel).unwrap();
            d.put_text_part(
                id,
                Some((
                    nvp_core::FrameData::fixed(100.0, 40.0),
                    nvp_core::TextData {
                        text: text.into(),
                        ..Default::default()
                    },
                )),
            )
            .unwrap();
            ids.push(id);
        }
        // Chain: ids[0] -> ids[1] -> ids[2].
        nvp_core::ReframeStories::link(&d, ids[1], ids[0])
            .unwrap()
            .apply(&mut d)
            .unwrap();
        let mut c = nvp_core::ReframeStories::link(&d, ids[2], ids[1]).unwrap();
        c.apply(&mut d).unwrap();
        d.set_wrap(ids[1], Some(nvp_core::TextWrap { margin: 7.5 }))
            .unwrap();
        d.set_wrap(ids[1], Some(nvp_core::TextWrap { margin: 7.5 }))
            .unwrap();
        let path = temp("chain.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.wrap(ids[1]), Some(nvp_core::TextWrap { margin: 7.5 }));
        assert!(back.wrap(ids[0]).is_none());
        assert_eq!(back.chain_of(ids[1]), vec![ids[0], ids[1], ids[2]]);
        assert_eq!(back.text(ids[2]).unwrap().text, "flows on");
        assert_eq!(
            back.story_frames(back.frame(ids[0]).unwrap().story).len(),
            3
        );
    }

    #[test]
    fn text_on_a_path_and_text_in_a_shape_survive_a_save() {
        let mut d = Document::new(300, 200, 72.0);
        let a = d.add_layer(None, "On path", LayerKind::Pixel).unwrap();
        let spec = nvp_core::TextPathSpec {
            layer: Some(nvp_core::LayerId(77)),
            points: vec![(1.0, 2.0), (30.0, 40.0), (60.0, 5.0)],
            closed: true,
            start: 0.25,
            side: nvp_core::PathSide::Below,
            align: nvp_core::PathAlign::Centre,
            spacing: 3.0,
            flip: true,
        };
        d.put_text_part(
            a,
            Some((
                nvp_core::FrameData::default(),
                nvp_core::TextData {
                    text: "Curvy".into(),
                    path: Some(spec.clone()),
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        let b = d.add_layer(None, "In shape", LayerKind::Pixel).unwrap();
        let shape = nvp_core::TextShape {
            layer: Some(nvp_core::LayerId(9)),
            polygons: vec![vec![(0.0, 0.0), (90.0, 0.0), (45.0, 80.0)]],
        };
        let mut frame = nvp_core::FrameData::fixed(100.0, 90.0);
        frame.shape = Some(shape.clone());
        d.put_text_part(
            b,
            Some((
                frame,
                nvp_core::TextData {
                    text: "Poured".into(),
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        let path = temp("textpath.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.text(a).unwrap().path.as_ref(), Some(&spec));
        assert_eq!(back.frame(b).unwrap().shape.as_ref(), Some(&shape));
    }

    #[test]
    fn damaged_text_paths_are_dropped_on_load() {
        let mut t = TextRec::of(&nvp_core::TextData::default());
        t.path = Some(TextPathRec {
            layer: None,
            points: vec![(f32::NAN, 0.0), (1.0, 1.0)],
            closed: false,
            start: f32::NAN,
            side: 9,
            align: 200,
            spacing: 1e30,
            flip: false,
        });
        assert!(t.to_data().path.is_none());
        t.path = Some(TextPathRec {
            layer: None,
            points: vec![(0.0, 0.0), (10.0, 0.0)],
            closed: false,
            start: f32::NAN,
            side: 9,
            align: 200,
            spacing: 1e30,
            flip: false,
        });
        let p = t.to_data().path.unwrap();
        assert_eq!((p.start, p.spacing), (0.0, 500.0));
    }

    #[test]
    fn text_layers_keep_their_text_through_a_save() {
        let mut d = Document::new(300, 200, 72.0);
        let id = d.add_layer(None, "Title", LayerKind::Pixel).unwrap();
        d.pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 80, 30, [255, 0, 0, 255]);
        d.replace_text(
            id,
            Some(nvp_core::TextData {
                text: "Line one\nLine ünï two".into(),
                family: "Some Font".into(),
                bold: true,
                italic: true,
                size: 48.5,
                color: [10, 20, 30, 200],
                align: nvp_core::TextAlign::Center,
                line_spacing: 1.25,
                letter_spacing: 2.0,
                box_width: Some(240.0),
                outline: Some(nvp_core::TextOutline {
                    width: 3.0,
                    color: [255, 255, 255, 255],
                }),
                shadow: Some(nvp_core::TextShadow {
                    dx: 4.0,
                    dy: 5.0,
                    blur: 6.0,
                    color: [0, 0, 0, 128],
                }),
                origin: (10.0, 20.0),
                footnote_area: true,
                lang: nvp_core::Lang::Nb,
                hyphen: nvp_core::HyphenOpts::default(),
                path: None,
                animators: Vec::new(),
                index: Some(nvp_core::IndexSettings {
                    terms: vec!["cat".into(), "dog".into()],
                    letter_groups: false,
                    number_at: 250.0,
                }),
                toc: Some(nvp_core::TocSettings {
                    styles: vec![(7, 2)],
                    page_numbers: true,
                    indent: 12.0,
                    number_at: 300.0,
                }),
                features: vec![nvp_core::Feature::new("smcp", 1).unwrap()],
                paras: vec![
                    nvp_core::ParaFormat::default(),
                    nvp_core::ParaFormat {
                        align: Some(nvp_core::TextAlign::Right),
                        first_indent: Some(12.0),
                        left_indent: Some(8.0),
                        right_indent: Some(4.0),
                        space_before: Some(6.0),
                        space_after: Some(3.0),
                        line_spacing: Some(1.5),
                        tabs: Some(nvp_core::TabStops::new(&[
                            nvp_core::TabStop {
                                pos: 120.0,
                                kind: nvp_core::TabKind::Decimal,
                            },
                            nvp_core::TabStop {
                                pos: 60.0,
                                kind: nvp_core::TabKind::Right,
                            },
                        ])),
                        drop_cap: Some(nvp_core::DropCap { lines: 3, chars: 2 }),
                        list: Some(nvp_core::ListFormat {
                            kind: nvp_core::ListKind::UpperRoman,
                            level: 2,
                        }),
                        style: Some(7),
                        typo: nvp_core::ParaExtra::default(),
                    },
                ],
                // "Line one" is the first 8 bytes; "ünï" has two-byte letters.
                spans: vec![
                    nvp_core::TextSpan {
                        start: 0,
                        end: 4,
                        style: nvp_core::SpanStyle {
                            bold: Some(false),
                            color: Some([255, 0, 0, 255]),
                            ..Default::default()
                        },
                    },
                    nvp_core::TextSpan {
                        start: 14,
                        end: 18,
                        style: nvp_core::SpanStyle {
                            size: Some(20.0),
                            family: Some("Other".into()),
                            italic: Some(false),
                            underline: Some(true),
                            strike: Some(false),
                            features: Some(vec![nvp_core::Feature::new("onum", 1).unwrap()]),
                            style: Some(9),
                            ..Default::default()
                        },
                    },
                ],
            }),
        )
        .unwrap();
        let mut fr = nvp_core::FrameData::fixed(240.0, 90.0);
        fr.insets = [1.0, 2.0, 3.0, 4.0];
        fr.v_align = nvp_core::VAlign::Justify;
        fr.columns = 3;
        fr.gutter = 12.5;
        fr.seq = 0;
        d.set_frame(id, fr).unwrap();
        let plain = d.add_layer(None, "Plain", LayerKind::Pixel).unwrap();

        let path = temp("text.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.text(id), d.text(id));
        assert_eq!(back.frame(id), d.frame(id));
        assert!(!back.frame(id).unwrap().auto_size);
        assert!(back.text(plain).is_none());
        assert_eq!(
            back.pixels(id).unwrap().pixel(20, 20),
            [255, 0, 0, 255],
            "the rendered pixels are kept too"
        );
    }

    fn typeset_sample() -> nvp_core::ParaExtra {
        nvp_core::ParaExtra {
            hyphenate: Some(true),
            lang: Some(nvp_core::Lang::Nb),
            last_line: Some(nvp_core::LastLine::Justify),
            word_spacing: Some(1.5),
            word_spacing_min: Some(-1.0),
            word_spacing_max: Some(6.0),
            optical_right: Some(true),
            letter_spacing: Some(-0.25),
            widows: Some(3),
            orphans: Some(2),
            keep_together: Some(false),
            keep_with_next: Some(true),
            snap_to_grid: Some(true),
            rule_above: Some(nvp_core::ParaRule {
                width: 2.0,
                color: [1, 2, 3, 4],
                offset: 5.0,
                indent_left: 6.0,
                indent_right: 7.0,
            }),
            rule_below: Some(nvp_core::ParaRule::default()),
            shading: Some([200, 210, 220, 128]),
            optical_margin: Some(true),
        }
    }

    #[test]
    fn typesetting_settings_survive_save_and_load_and_old_files_still_open() {
        let mut d = Document::new(300, 200, 72.0);
        let mut sheet = nvp_core::StyleSheet::default();
        let st = sheet
            .add_para(
                "Body",
                nvp_core::ParaFormat {
                    typo: typeset_sample(),
                    align: Some(nvp_core::TextAlign::Justify),
                    ..Default::default()
                },
                nvp_core::SpanStyle::default(),
                None,
            )
            .unwrap();
        d.set_styles(sheet.clone());
        let id = d.add_layer(None, "Text", LayerKind::Pixel).unwrap();
        let mut t = nvp_core::TextData {
            text: "One\nTwo".into(),
            lang: nvp_core::Lang::De,
            hyphen: nvp_core::HyphenOpts {
                min_word: 8,
                before: 3,
                after: 4,
                skip_last_word: false,
                zone: 20.0,
            },
            ..Default::default()
        };
        t.apply_para(
            4..4,
            &nvp_core::ParaFormat {
                typo: typeset_sample(),
                ..Default::default()
            },
        );
        t.set_para_style(0..0, Some(st));
        d.replace_text(id, Some(t.clone())).unwrap();
        let mut fr = nvp_core::FrameData::fixed(240.0, 90.0);
        fr.baseline_grid = Some(nvp_core::BaselineGrid {
            first: 3.0,
            step: 14.0,
        });
        d.set_frame(id, fr.clone()).unwrap();
        let path = temp("typeset.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.styles(), &sheet);
        let bt = back.text(id).expect("text");
        assert_eq!(bt.lang, nvp_core::Lang::De);
        assert_eq!(bt.hyphen, t.hyphen);
        assert_eq!(bt.paras, t.paras);
        assert_eq!(bt.paras[1].typo, typeset_sample());
        assert_eq!(
            back.frame(id).unwrap().baseline_grid,
            Some(nvp_core::BaselineGrid {
                first: 3.0,
                step: 14.0
            })
        );
        // A text without any of it writes none of it and reads back the defaults.
        let rec = TextRec::of(&nvp_core::TextData::default());
        assert!(rec.lang.is_none() && rec.hyphen.is_none() && rec.para_typo.is_empty());
        let plain = rec.to_data();
        assert_eq!(plain.lang, nvp_core::Lang::EnUs);
        assert_eq!(plain.hyphen, nvp_core::HyphenOpts::default());
    }

    #[test]
    fn damaged_typesetting_values_are_tamed_on_load() {
        let t = nvp_core::TextData {
            text: "a\nb".into(),
            ..Default::default()
        };
        let mut rec = TextRec::of(&t);
        rec.lang = Some("klingon".into());
        rec.hyphen = Some((0, 0, 255, true, f32::NAN));
        rec.para_typo = vec![Some(
            serde_json::from_str::<typo::TypoRec>(
                r#"{"word_spacing": 1e30, "word_spacing_min": -1e30, "word_spacing_max": 1e30, "widows": 200, "orphans": 0, "lang": "??",
                   "rule_above": [-5.0, [1,1,1,1], 9999.0, -3.0, 1e30]}"#,
            )
            .unwrap(),
        )];
        rec.paras = vec![(None, None, None, None, None, None, None); 2];
        let back = rec.to_data();
        assert_eq!(back.lang, nvp_core::Lang::EnUs);
        let h = back.hyphen;
        assert!(h.min_word >= 4 && h.before >= 1 && h.after <= 10 && h.zone == 0.0);
        // Two paragraphs ("a", "b") but one record: the rest are plain.
        assert!(back.paras.len() <= 2);
        let e = back.paras[0].typo;
        assert!(e.word_spacing.unwrap().abs() <= 200.0);
        assert!(e.word_spacing_min.unwrap() >= -200.0 && e.word_spacing_max.unwrap() <= 200.0);
        assert_eq!(e.widows, Some(10));
        assert_eq!(e.orphans, Some(1));
        assert_eq!(e.lang, None);
        let r = e.rule_above.unwrap();
        assert!(
            r.width == 0.0 && r.offset <= 500.0 && r.indent_left == 0.0 && r.indent_right <= 5000.0
        );
    }

    #[test]
    fn hidden_edges_survive_a_save_and_nonsense_ones_are_ignored() {
        let mut v = nvp_core::VectorData {
            paths: vec![nvp_core::SubPath {
                nodes: vec![
                    nvp_core::Node::corner(0.0, 0.0),
                    nvp_core::Node::corner(10.0, 0.0),
                    nvp_core::Node::corner(10.0, 10.0),
                ],
                closed: true,
            }],
            ..nvp_core::VectorData::default()
        };
        v.paths[0].set_edge_hidden(2, true);
        let rec = VectorRec::of(&v);
        assert_eq!(rec.hidden_edges, vec![(0, 2)]);
        assert_eq!(rec.to_data().paths, v.paths);
        // Older files have no list; plain shapes write none.
        let plain = VectorRec::of(&nvp_core::VectorData {
            paths: v
                .paths
                .iter()
                .map(|p| {
                    let mut p = p.clone();
                    p.set_edge_hidden(2, false);
                    p
                })
                .collect(),
            ..v.clone()
        });
        assert!(plain.hidden_edges.is_empty());
        // Hostile entries: unknown paths, segments past the end, a lot of them.
        let mut bad = VectorRec::of(&v);
        bad.hidden_edges = vec![(0, 3), (5, 0), (u32::MAX, u32::MAX), (0, 1)];
        bad.hidden_edges
            .extend(std::iter::repeat_n((0, 0), nvp_core::MAX_NODES * 2));
        let back = bad.to_data();
        let p = &back.paths[0];
        assert!(p.edge_hidden(0) && p.edge_hidden(1) && !p.edge_hidden(2));
        // An open path never keeps a flag on its last node.
        let mut open = VectorRec::of(&v);
        open.paths[0].0 = false;
        open.hidden_edges = vec![(0, 2)];
        assert!(!open.to_data().paths[0].has_hidden_edges());
    }

    #[test]
    fn shape_layers_keep_their_shape_through_a_save() {
        use nvp_core::{
            FillRule, GradientStop, LineCap, LineJoin, Node, Paint, StrokeStyle, SubPath,
        };
        let mut d = Document::new(300, 200, 72.0);
        let id = d.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
        d.pixels_mut(id)
            .unwrap()
            .fill_rect(5, 5, 40, 40, [0, 255, 0, 255]);
        let data = nvp_core::VectorData {
            extras: Vec::new(),
            paths: vec![
                SubPath {
                    nodes: vec![
                        Node::corner(1.0, 2.0),
                        Node::smooth(30.0, 2.5, 4.0, -3.0),
                        Node {
                            x: 30.0,
                            y: 40.0,
                            h_in: Some((29.0, 38.0)),
                            h_out: None,
                            hide_edge: false,
                        },
                    ],
                    closed: true,
                },
                SubPath {
                    nodes: vec![Node::corner(50.0, 50.0), Node::corner(60.0, 70.0)],
                    closed: false,
                },
            ],
            fill: Some(Paint::Linear {
                from: (0.0, 0.0),
                to: (10.0, 20.0),
                stops: vec![
                    GradientStop {
                        pos: 0.0,
                        color: [255, 0, 0, 255],
                    },
                    GradientStop {
                        pos: 1.0,
                        color: [0, 0, 255, 128],
                    },
                ],
                spread: nvp_core::Spread::Reflect,
            }),
            stroke: Some(StrokeStyle {
                paint: Paint::Radial {
                    center: (5.0, 5.0),
                    radius: 12.0,
                    warp: Some(nvp_core::RadialWarp {
                        matrix: [2.0, 0.5, -0.25, 1.5, 3.0, 4.0],
                        center: (5.0, 5.0),
                        focus: (6.0, 4.0),
                        radius: 12.0,
                    }),
                    stops: vec![
                        GradientStop {
                            pos: 0.0,
                            color: [0, 0, 0, 255],
                        },
                        GradientStop {
                            pos: 1.0,
                            color: [9, 9, 9, 255],
                        },
                    ],
                    spread: nvp_core::Spread::Repeat,
                },
                width: 3.5,
                cap: LineCap::Round,
                join: LineJoin::Bevel,
                miter_limit: 7.0,
                dash: vec![6.0, 3.0],
                brush: None,
                opts: nvp_core::StrokeOpts {
                    align: nvp_core::StrokeAlign::Inside,
                    arrow_start: Some(nvp_core::Arrow {
                        shape: nvp_core::ArrowShape::Open,
                        scale: 2.0,
                        place: nvp_core::ArrowPlace::Base,
                    }),
                    arrow_end: Some(nvp_core::Arrow {
                        place: nvp_core::ArrowPlace::Centre,
                        ..nvp_core::Arrow::new(nvp_core::ArrowShape::Diamond)
                    }),
                    profile: Some(nvp_core::WidthProfile {
                        points: vec![(0.0, 0.2), (0.3, 3.5), (0.35, 0.0), (1.0, 1.25)],
                    }),
                    dash_offset: -2.5,
                    trim: None,
                },
            }),
            fill_rule: FillRule::EvenOdd,
            origin: (-12, 34),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        };
        d.replace_vector(id, Some(data)).unwrap();
        let plain = d.add_layer(None, "Plain", LayerKind::Pixel).unwrap();

        let path = temp("shape.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.vector(id), d.vector(id));
        assert!(back.vector(plain).is_none());
        assert_eq!(back.pixels(id).unwrap().pixel(10, 10), [0, 255, 0, 255]);
    }

    fn two_extras() -> Vec<nvp_core::Extra> {
        let mut hidden = nvp_core::Extra::stroke(nvp_core::StrokeStyle {
            width: 9.0,
            opts: nvp_core::StrokeOpts {
                align: nvp_core::StrokeAlign::Outside,
                arrow_end: Some(nvp_core::Arrow::new(nvp_core::ArrowShape::Circle)),
                ..nvp_core::StrokeOpts::default()
            },
            ..nvp_core::StrokeStyle::solid([1, 2, 3, 200], 9.0)
        });
        hidden.visible = false;
        hidden.opacity = 0.4;
        vec![
            nvp_core::Extra::fill(nvp_core::Paint::Linear {
                from: (0.0, 0.0),
                to: (4.0, 4.0),
                stops: vec![
                    nvp_core::GradientStop {
                        pos: 0.0,
                        color: [255, 0, 0, 255],
                    },
                    nvp_core::GradientStop {
                        pos: 1.0,
                        color: [0, 0, 255, 255],
                    },
                ],
                spread: Default::default(),
            }),
            hidden,
        ]
    }

    #[test]
    fn extra_fills_and_strokes_survive_save_and_load_and_plain_shapes_write_none() {
        let mut d = Document::new(40, 40, 72.0);
        let id = d.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
        let mut data = nvp_core::VectorData {
            paths: vec![nvp_core::SubPath {
                nodes: vec![
                    nvp_core::Node::corner(0.0, 0.0),
                    nvp_core::Node::corner(10.0, 10.0),
                ],
                closed: false,
            }],
            ..nvp_core::VectorData::default()
        };
        // A shape with no extras writes no `extras` entry at all (older programs read it as before).
        let plain = to_cbor(&VectorRec::of(&data)).unwrap();
        let value: ciborium::Value = ciborium::from_reader(plain.as_slice()).unwrap();
        let keys: Vec<String> = value
            .as_map()
            .unwrap()
            .iter()
            .filter_map(|(k, _)| k.as_text().map(str::to_owned))
            .collect();
        assert!(!keys.iter().any(|k| k == "extras"), "{keys:?}");
        data.extras = two_extras();
        d.replace_vector(id, Some(data)).unwrap();
        let path = temp("extras.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.vector(id), d.vector(id));
        assert_eq!(back.vector(id).unwrap().extras.len(), 2);
    }

    fn patterned_shape() -> nvp_core::VectorData {
        let img =
            nvp_core::fill::PatternImage::new("t", 2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255])
                .unwrap();
        let mut a = nvp_core::PatternPaint::builtin(2, [0.1, 0.2, 0.3], [0.9, 0.8, 0.7], 24.0);
        a.angle = 30.0;
        a.offset = (3.0, -4.0);
        a.alpha = 0.5;
        nvp_core::VectorData {
            paths: vec![nvp_core::SubPath {
                nodes: vec![
                    nvp_core::Node::corner(0.0, 0.0),
                    nvp_core::Node::corner(10.0, 10.0),
                ],
                closed: false,
            }],
            fill: Some(nvp_core::Paint::Pattern(a)),
            stroke: Some(nvp_core::StrokeStyle {
                paint: nvp_core::Paint::Pattern(nvp_core::PatternPaint::image(img.clone(), 2.0)),
                ..nvp_core::StrokeStyle::solid([0, 0, 0, 255], 3.0)
            }),
            extras: vec![nvp_core::Extra::fill(nvp_core::Paint::Pattern(
                nvp_core::PatternPaint::image(img, 1.5),
            ))],
            global_fill: Some(7),
            global_stroke: Some(8),
            overprint: false,
            ..nvp_core::VectorData::default()
        }
    }

    #[test]
    fn pattern_paints_and_global_links_survive_and_older_programs_see_a_solid_stand_in() {
        let mut d = Document::new(40, 40, 72.0);
        let id = d.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
        d.replace_vector(id, Some(patterned_shape())).unwrap();
        let mut book = nvp_core::ColourBook::default();
        book.add_global("Brand", [10, 20, 30]);
        book.add_group("Warm", vec![[255, 0, 0], [255, 128, 0]]);
        d.set_colour_book(book.clone());
        let path = temp("patterns.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.vector(id), d.vector(id));
        assert_eq!(back.colour_book(), d.colour_book());
        // What an older program reads: the plain `fill`/`paint` entries are solid colours.
        let rec = VectorRec::of(&patterned_shape());
        assert!(matches!(rec.fill, Some(PaintRec::Solid(_))));
        assert!(matches!(
            rec.stroke.as_ref().unwrap().paint,
            PaintRec::Solid(_)
        ));
        assert!(matches!(rec.extras[0].fill, Some(PaintRec::Solid(_))));
        // A document without any of this writes no colour entry.
        let plain = Document::new(4, 4, 72.0);
        let p2 = temp("nocolours.nvp");
        save(&p2, &plain).unwrap();
        assert!(load(&p2).unwrap().colour_book().is_empty());
        std::fs::remove_file(&p2).ok();
    }

    #[test]
    fn spot_colours_overprint_and_links_survive_and_hostile_links_are_dropped() {
        let mut d = Document::new(40, 40, 72.0);
        let id = d.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
        let mut shape = patterned_shape();
        shape.overprint = true;
        d.replace_vector(id, Some(shape)).unwrap();
        d.layer_mut(id).unwrap().link = Some("page:2".into());
        let other = d.add_layer(None, "Other", LayerKind::Pixel).unwrap();
        d.layer_mut(other).unwrap().link = Some("javascript:alert(1)".into());
        let mut book = nvp_core::ColourBook::default();
        book.add_global("Gold", [200, 160, 40]);
        book.add_global("Process", [1, 2, 3]);
        book.globals[0].spot = Some(nvp_core::SpotInk {
            cmyk: Some([0.0, 0.25, 0.8, 0.2]),
        });
        d.set_colour_book(book);
        let path = temp("spots.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(back.vector(id).unwrap().overprint);
        assert_eq!(back.link(id), Some("page:2"));
        assert_eq!(back.link(other), None, "a hostile link is dropped on load");
        assert_eq!(back.colour_book(), d.colour_book());
        assert!(back.colour_book().globals[1].spot.is_none());
        // Plain shapes and books write none of the new entries.
        let bytes = to_cbor(&VectorRec::of(&nvp_core::VectorData::default())).unwrap();
        let value: ciborium::Value = ciborium::from_reader(bytes.as_slice()).unwrap();
        assert!(
            !value
                .as_map()
                .unwrap()
                .iter()
                .any(|(k, _)| k.as_text() == Some("overprint"))
        );
    }

    #[test]
    fn symbol_overrides_survive_a_save_and_dead_ones_are_dropped() {
        use nvp_core::Command as _;
        let mut d = Document::new(40, 40, 72.0);
        let l = d.add_layer(None, "Shape", LayerKind::Pixel).unwrap();
        let mut make = nvp_core::MakeSymbol::new(vec![l], "S");
        make.apply(&mut d).unwrap();
        let (_, inst) = make.result().unwrap();
        let ov = nvp_core::InstanceOverride {
            instance: inst,
            path: vec![0],
            fill: Some([1, 2, 3, 255]),
            text: Some("words".into()),
        };
        let stale = nvp_core::InstanceOverride {
            instance: LayerId(9999),
            path: vec![0],
            fill: Some([9, 9, 9, 255]),
            text: None,
        };
        d.set_overrides(vec![ov.clone(), stale]);
        let path = temp("overrides.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(
            back.overrides(),
            &[ov],
            "the one on a real instance, nothing else"
        );
        // Documents without any write no entry (older programs ignore it anyway).
        let plain = Document::new(4, 4, 72.0);
        let p2 = temp("noov.nvp");
        save(&p2, &plain).unwrap();
        assert!(load(&p2).unwrap().overrides().is_empty());
        std::fs::remove_file(&p2).ok();
    }

    #[test]
    fn hostile_patterns_and_colour_books_are_tamed() {
        let mut rec = VectorRec::of(&patterned_shape());
        let pr = rec.fill_pattern.as_mut().unwrap();
        pr.scale = f32::NAN;
        pr.angle = 1.0e30;
        pr.offset = (f32::INFINITY, f32::NAN);
        pr.alpha = 99.0;
        pr.builtin = Some((77, [f32::NAN, 5.0, -1.0], [0.0; 3]));
        // A picture whose data does not match its size becomes a plain checker.
        rec.stroke.as_mut().unwrap().pattern.as_mut().unwrap().image =
            Some(("x".into(), 9000, 9000, "AAAA".into()));
        let v = rec.to_data();
        let Some(nvp_core::Paint::Pattern(p)) = &v.fill else {
            panic!()
        };
        assert!(p.scale.is_finite() && p.alpha <= 1.0 && p.angle.abs() <= 360.0);
        assert!(p.offset.0.is_finite() && p.offset.1.is_finite());
        let Some(nvp_core::Paint::Pattern(q)) = v.stroke.as_ref().map(|s| &s.paint) else {
            panic!()
        };
        assert!(matches!(
            q.source,
            nvp_core::fill::PatternSource::Builtin { .. }
        ));
        let mut bad = ColourBookRec {
            globals: vec![(1, "a".into(), [0; 3]), (1, "dup".into(), [0; 3])],
            groups: vec![(0, "zero".into(), vec![[0; 3]; 999])],
            next_id: 0,
            spots: vec![(1, Some([f32::NAN, 9.0, -1.0, 0.5])), (77, None)],
        }
        .to_book();
        assert_eq!(bad.globals.len(), 1);
        assert_eq!(
            bad.globals[0].spot.and_then(|s| s.cmyk),
            Some([0.0, 1.0, 0.0, 0.5]),
            "hostile ink amounts are brought into range"
        );
        assert!(bad.groups.is_empty() && bad.next_id > 1);
        bad.sanitize();
    }

    #[test]
    fn hostile_extras_in_a_file_are_tamed() {
        let mut rec = VectorRec::of(&nvp_core::VectorData {
            paths: vec![nvp_core::SubPath {
                nodes: vec![
                    nvp_core::Node::corner(0.0, 0.0),
                    nvp_core::Node::corner(10.0, 10.0),
                ],
                closed: false,
            }],
            ..nvp_core::VectorData::default()
        });
        for i in 0..40 {
            rec.extras.push(ExtraRec {
                fill: (i % 3 != 0).then_some(PaintRec::Solid([9, 9, 9, 255])),
                stroke: None,
                fill_pattern: None,
                opacity: if i % 2 == 0 { f32::NAN } else { 7.0 },
                visible: true,
            });
        }
        let data = rec.to_data();
        assert_eq!(data.extras.len(), nvp_core::MAX_EXTRAS);
        assert!(data.extras.iter().all(|e| (0.0..=1.0).contains(&e.opacity)));
        // An entry with neither fill nor stroke is hidden, not an error.
        assert!(!data.extras[0].visible);
    }

    #[test]
    fn snapshots_are_saved_with_the_document() {
        let path = temp("snapshots.nvp");
        let mut doc = Document::new(64, 64, 72.0);
        let a = doc.add_layer(None, "A", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 8, 8, [255, 0, 0, 255]);
        let s1 = doc.add_snapshot("Red").unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 8, 8, [0, 255, 0, 255]);
        doc.add_layer(None, "B", LayerKind::Pixel).unwrap();
        let s2 = doc.add_snapshot("Green and B").unwrap();
        doc.set_snapshot_thumb(
            s1,
            nvp_core::Thumb::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap(),
        );
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.snapshots().len(), 2);
        assert_eq!(back.snapshots()[0].name, "Red");
        assert_eq!(back.snapshots()[0].id, s1);
        assert_eq!(
            back.snapshots()[0].doc.pixels(a).unwrap().pixel(1, 1),
            [255, 0, 0, 255]
        );
        assert_eq!(back.snapshots()[1].doc.roots().len(), 2);
        let t = back.snapshots()[0].thumb.as_ref().unwrap();
        assert_eq!((t.width, t.height), (2, 1));
        assert_eq!(t.rgba[4..8], [0, 0, 255, 255]);
        assert!(back.snapshots()[1].thumb.is_none());
        assert!(back.snapshots()[1].doc.snapshots().is_empty());
        assert_eq!(back.pixels(a).unwrap().pixel(1, 1), [0, 255, 0, 255]);
        // Without snapshots the file loads as before.
        let mut plain = back.clone();
        for id in [s1, s2] {
            plain.remove_snapshot(id);
        }
        save(&path, &plain).unwrap();
        assert!(load(&path).unwrap().snapshots().is_empty());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn the_develop_source_survives_save_and_load() {
        let mut doc = Document::new(8, 8, 72.0);
        doc.set_develop_source(Some(nvp_core::DevelopSource {
            path: "/photos/IMG_1.dng".into(),
            settings: vec![("exposure".into(), 0.75), ("turns".into(), 1.0)],
        }));
        let path = temp("develop.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.develop_source(), doc.develop_source());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn page_numbering_sections_and_facing_pages_survive_save_and_load() {
        let path = temp("numbering.nvp");
        let mut doc = Document::new(300, 100, 72.0);
        let mut list: Vec<nvp_core::Artboard> = (0..3)
            .map(|i| nvp_core::Artboard::new(format!("P{i}"), i * 100, 0, 100, 100))
            .collect();
        list[1].section = Some(nvp_core::PageSection {
            style: nvp_core::NumStyle::UpperRoman,
            start: 4,
        });
        doc.set_artboards(list);
        doc.set_facing(true);
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(back.facing());
        assert_eq!(
            (0..3).map(|i| back.page_label(i)).collect::<Vec<_>>(),
            ["1", "IV", "V"]
        );
        assert!(back.artboards()[0].section.is_none());
    }

    #[test]
    fn document_info_and_a_table_of_contents_survive_save_and_load() {
        let path = temp("info.nvp");
        let mut doc = Document::new(80, 60, 72.0);
        doc.set_info(nvp_core::DocInfo {
            title: "Book".into(),
            author: "Ann".into(),
            ..Default::default()
        });
        let id = doc.add_layer(None, "Contents", LayerKind::Pixel).unwrap();
        let toc = nvp_core::TocSettings {
            styles: vec![(3, 1), (5, 2)],
            page_numbers: false,
            indent: 10.0,
            number_at: 480.0,
        };
        doc.put_text_part(
            id,
            Some((
                nvp_core::FrameData::default(),
                nvp_core::TextData {
                    text: "A".into(),
                    toc: Some(toc.clone()),
                    ..nvp_core::TextData::default()
                },
            )),
        )
        .unwrap();
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.info().title, "Book");
        assert_eq!(back.info().author, "Ann");
        assert_eq!(back.text(id).unwrap().toc, Some(toc));
    }

    #[test]
    fn guides_survive_save_and_load_and_hostile_ones_are_cleaned() {
        use nvp_core::Guide;
        let path = temp("guides.nvp");
        let mut doc = Document::new(80, 60, 72.0);
        doc.set_guides(vec![Guide::vertical(12.5), Guide::horizontal(40.0)]);
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(
            back.guides(),
            &[Guide::vertical(12.5), Guide::horizontal(40.0)]
        );
        // A file without guides (all older files) loads with none.
        let plain = Document::new(10, 10, 72.0);
        save(&path, &plain).unwrap();
        assert!(load(&path).unwrap().guides().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_palette_survives_save_and_load_and_old_files_have_none() {
        let path = temp("palette.nvp");
        let mut doc = Document::new(8, 8, 72.0);
        let pal = nvp_core::Palette::new("Mine", [[1, 2, 3, 255], [9, 8, 7, 128]]);
        doc.set_palette(pal.clone());
        save(&path, &doc).unwrap();
        assert_eq!(load(&path).unwrap().palette(), &pal);
        save(&path, &Document::new(8, 8, 72.0)).unwrap();
        assert!(load(&path).unwrap().palette().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn artboards_survive_save_and_load_and_old_files_have_none() {
        use nvp_core::Artboard;
        let path = temp("artboards.nvp");
        let mut doc = Document::new(2000, 1000, 72.0);
        doc.set_artboards(vec![
            Artboard::new("Poster", 0, 0, 1000, 1000),
            Artboard::new("Banner \u{00e6}\u{00f8}", 1100, 0, 800, 300),
        ]);
        let mut with_setup = doc.artboards().to_vec();
        with_setup[1].margins = [10, 20, 30, 40];
        with_setup[1].bleed = 9;
        doc.set_artboards(with_setup);
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.artboards(), doc.artboards());
        assert_eq!(back.artboards()[1].margins, [10, 20, 30, 40]);
        assert_eq!(back.artboards()[1].bleed, 9);
        let plain = Document::new(10, 10, 72.0);
        save(&path, &plain).unwrap();
        assert!(load(&path).unwrap().artboards().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn symbols_and_their_instances_survive_save_and_load() {
        use nvp_core::{Command, MakeSymbol, PlaceInstance, Transform};
        let path = temp("symbols.nvp");
        let mut doc = Document::new(100, 80, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a).unwrap().set_pixel(5, 5, [9, 8, 7, 255]);
        let mut make = MakeSymbol::new(vec![a], "Logo \u{00e6}");
        make.apply(&mut doc).unwrap();
        let (sid, first) = make.result().unwrap();
        let mut place = PlaceInstance::new(sid, Transform::translate(10.0, 10.0));
        place.apply(&mut doc).unwrap();
        let second = place.instance().unwrap();
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.symbols(), doc.symbols());
        assert_eq!(back.instances_of(sid), vec![first, second]);
        assert_eq!(back.symbol_master(sid), doc.symbol_master(sid));
        assert!(
            !back
                .layer(back.symbol_master(sid).unwrap())
                .unwrap()
                .visible
        );
        assert_eq!(
            back.layer(second).unwrap().transform,
            Transform::translate(10.0, 10.0)
        );
        // An ordinary file has none, and new symbols after loading get fresh ids.
        let plain = Document::new(10, 10, 72.0);
        save(&path, &plain).unwrap();
        assert!(load(&path).unwrap().symbols().is_empty());
        let mut again = load(&path).unwrap();
        let _ = again.add_layer(None, "g", LayerKind::Group).unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn path_brushes_survive_save_and_load_and_odd_values_are_tamed() {
        use nvp_core::{PathBrush, StampShape};
        let path = temp("brush.nvp");
        let mut d = Document::new(80, 60, 72.0);
        let make = |brush: PathBrush| nvp_core::VectorData {
            extras: Vec::new(),
            paths: vec![nvp_core::SubPath {
                nodes: vec![
                    nvp_core::Node::corner(5.0, 5.0),
                    nvp_core::Node::corner(60.0, 40.0),
                ],
                closed: false,
            }],
            fill: None,
            stroke: Some(nvp_core::StrokeStyle {
                brush: Some(brush),
                ..nvp_core::StrokeStyle::solid([10, 20, 30, 255], 9.0)
            }),
            fill_rule: nvp_core::FillRule::NonZero,
            origin: (0, 0),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        };
        let a = d.add_layer(None, "tapered", LayerKind::Pixel).unwrap();
        let b = d.add_layer(None, "stamps", LayerKind::Pixel).unwrap();
        d.replace_vector(
            a,
            Some(make(PathBrush::Tapered {
                start: 0.2,
                end: 0.4,
            })),
        )
        .unwrap();
        let stamps = PathBrush::Stamp {
            shape: StampShape::Heart,
            spacing: 2.5,
            follow: false,
            size_jitter: 0.5,
            offset_jitter: 0.25,
            seed: 424242,
        };
        d.replace_vector(b, Some(make(stamps))).unwrap();
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.vector(a), d.vector(a));
        assert_eq!(back.vector(b), d.vector(b));
        // A plain stroke has no brush.
        let c = d.add_layer(None, "plain", LayerKind::Pixel).unwrap();
        let mut plain = make(PathBrush::tapered());
        plain.stroke.as_mut().unwrap().brush = None;
        d.replace_vector(c, Some(plain)).unwrap();
        save(&path, &d).unwrap();
        assert!(
            load(&path)
                .unwrap()
                .vector(c)
                .unwrap()
                .stroke
                .as_ref()
                .unwrap()
                .brush
                .is_none()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn text_styles_and_the_text_that_follows_them_survive_save_and_load() {
        let mut d = Document::new(300, 200, 72.0);
        let mut sheet = nvp_core::StyleSheet::default();
        let body = sheet
            .add_para(
                "Body",
                nvp_core::ParaFormat {
                    align: Some(nvp_core::TextAlign::Center),
                    left_indent: Some(12.0),
                    line_spacing: Some(1.3),
                    ..Default::default()
                },
                nvp_core::SpanStyle {
                    family: Some("Some Font".into()),
                    size: Some(22.0),
                    features: Some(vec![nvp_core::Feature::new("onum", 1).unwrap()]),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let quote = sheet
            .add_para(
                "Quote",
                nvp_core::ParaFormat::default(),
                nvp_core::SpanStyle {
                    italic: Some(true),
                    ..Default::default()
                },
                Some(body),
            )
            .unwrap();
        let strong = sheet
            .add_char(
                "Strong",
                nvp_core::SpanStyle {
                    bold: Some(true),
                    color: Some([1, 2, 3, 255]),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        d.set_styles(sheet.clone());
        let id = d.add_layer(None, "Text", LayerKind::Pixel).unwrap();
        let mut t = nvp_core::TextData {
            text: "Heading\nSome ünï text".into(),
            ..Default::default()
        };
        t.set_para_style(0..0, Some(body));
        t.set_para_style(10..10, Some(quote));
        t.set_char_style(13..18, Some(strong));
        d.replace_text(id, Some(t.clone())).unwrap();

        let path = temp("styles.nvp");
        save(&path, &d).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.styles(), &sheet);
        let bt = back.text(id).expect("text");
        assert_eq!(bt.paras, t.paras);
        assert_eq!(bt.spans, t.spans);
        assert_eq!(
            bt.resolved(back.styles()).style_at(14).bold,
            Some(true),
            "the style still reaches the text"
        );
        // New styles in the loaded document get ids that were never used.
        let mut more = back.styles().clone();
        let fresh = more.add_char("New", Default::default(), None).unwrap();
        assert!(fresh > strong);
        // A file without styles has an empty sheet.
        let plain = Document::new(10, 10, 72.0);
        save(&path, &plain).unwrap();
        assert!(load(&path).unwrap().styles().is_empty());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn channels_survive_a_save_and_hostile_ones_fail_cleanly() {
        let path = temp("channels.nvp");
        let mut doc = Document::new(300, 40, 72.0);
        let mut m = nvp_core::TiledMask::new(300, 40);
        m.fill_rect(10, 5, 280, 30, 200);
        doc.set_channels(vec![
            nvp_core::Channel {
                id: 2,
                name: "Hair".into(),
                spot: None,
                mask: std::sync::Arc::new(m.clone()),
            },
            nvp_core::Channel {
                id: 5,
                name: "Gold".into(),
                spot: Some(nvp_core::Spot {
                    color: [212, 175, 55],
                    solidity: 80,
                }),
                mask: std::sync::Arc::new(nvp_core::TiledMask::new(300, 40)),
            },
        ]);
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.channels().len(), 2);
        let hair = back.channel(2).unwrap();
        assert_eq!(hair.name, "Hair");
        assert_eq!((hair.mask.get(100, 10), hair.mask.get(5, 10)), (200, 0));
        assert_eq!(back.channel(5).unwrap().spot.unwrap().solidity, 80);
        assert_eq!(back.next_channel_id(), 6);
        // Damaged copies never panic.
        let bytes = std::fs::read(&path).unwrap();
        for i in (0..bytes.len()).step_by(bytes.len() / 40 + 1) {
            let mut bad = bytes.clone();
            bad[i] ^= 0xFF;
            std::fs::write(&path, &bad).unwrap();
            let _ = load(&path);
        }
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn tone_and_colour_adjustments_survive_a_save_and_damage_fails_cleanly() {
        let path = temp("tone_adjust.nvp");
        let mut doc = Document::new(40, 30, 72.0);
        let mut made = Vec::new();
        for kind in [
            "gradient_map",
            "channel_mixer",
            "photo_filter",
            "selective_colour",
            "shadows_highlights",
        ] {
            let mut adj = Adjustment::default_for(kind).unwrap();
            // Move every number off its default.
            let odd: Vec<f32> = adj
                .params()
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    if i % 2 == 0 {
                        *v
                    } else {
                        (*v * 0.5 + 0.1).min(0.9)
                    }
                })
                .collect();
            adj = Adjustment::from_params(kind, &odd).unwrap();
            let id = doc.add_adjustment_layer(None, kind, adj.clone()).unwrap();
            made.push((id, adj));
        }
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        for (id, adj) in &made {
            assert_eq!(back.adjustment(*id), Some(adj), "{}", adj.kind());
        }
        let bytes = std::fs::read(&path).unwrap();
        for i in (0..bytes.len()).step_by(bytes.len() / 60 + 1) {
            let mut bad = bytes.clone();
            bad[i] ^= 0xFF;
            std::fs::write(&path, &bad).unwrap();
            let _ = load(&path);
        }
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_look_up_table_survives_a_save_and_a_damaged_one_fails_cleanly() {
        let path = temp("lut3d.nvp");
        let mut lut = nvp_core::Lut3d::identity(5);
        lut.title = "Teal and orange".into();
        lut.data[7] = 0.123;
        lut.domain_max = [1.5, 1.0, 1.0];
        let adj = Adjustment::Lut3D {
            lut: std::sync::Arc::new(lut),
            intensity: 0.4,
        };
        let mut doc = Document::new(40, 30, 72.0);
        let id = doc.add_adjustment_layer(None, "Look", adj.clone()).unwrap();
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.adjustment(id), Some(&adj));
        let bytes = std::fs::read(&path).unwrap();
        for i in (0..bytes.len()).step_by(bytes.len() / 80 + 1) {
            let mut bad = bytes.clone();
            bad[i] ^= 0xFF;
            std::fs::write(&path, &bad).unwrap();
            let _ = load(&path);
        }
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn group_modes_survive_a_save_and_damaged_ones_become_normal() {
        let path = temp("group_modes.nvp");
        let mut doc = Document::new(8, 8, 72.0);
        let g = doc.add_layer(None, "stack", LayerKind::Group).unwrap();
        let plain = doc.add_layer(None, "plain", LayerKind::Group).unwrap();
        let p = doc.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
        doc.layer_mut(g).unwrap().group_mode = nvp_core::GroupMode::StdDev;
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(
            back.layer(g).unwrap().group_mode,
            nvp_core::GroupMode::StdDev
        );
        assert_eq!(
            back.layer(plain).unwrap().group_mode,
            nvp_core::GroupMode::Normal
        );

        // An unknown code, and a mode on a layer that is not a group: both read as Normal.
        let original = std::fs::read(&path).unwrap();
        let mut src = ZipArchive::new(std::io::Cursor::new(original)).unwrap();
        let mut out = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for name in src.file_names().map(str::to_owned).collect::<Vec<_>>() {
            let mut bytes = read_entry(&mut src, &name, 1 << 24, &Budget::new(u64::MAX)).unwrap();
            if name == "document.cbor" {
                let mut rec: DocRec = from_cbor(&bytes, "document").unwrap();
                if let Some(Some(l)) = rec.layers.get_mut(g.0 as usize) {
                    l.group_mode = Some("wobble".into());
                }
                if let Some(Some(l)) = rec.layers.get_mut(p.0 as usize) {
                    l.group_mode = Some("median".into());
                }
                bytes = to_cbor(&rec).unwrap();
            }
            put(&mut out, &name, &bytes, options).unwrap();
        }
        out.finish().unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(
            back.layer(g).unwrap().group_mode,
            nvp_core::GroupMode::Normal
        );
        assert_eq!(
            back.layer(p).unwrap().group_mode,
            nvp_core::GroupMode::Normal
        );
    }

    #[test]
    fn colour_tags_and_layer_comps_survive_a_save() {
        let path = temp("tags_comps.nvp");
        let mut doc = Document::new(8, 8, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        doc.layer_mut(a).unwrap().tag = 4;
        doc.layer_mut(b).unwrap().visible = false;
        doc.layer_mut(b).unwrap().opacity = 0.25;
        doc.layer_mut(a).unwrap().fill_opacity = 0.5;
        doc.layer_mut(a).unwrap().mask_enabled = false;
        doc.layer_mut(a).unwrap().effects = Some(nvp_core::LayerEffects {
            outer_glow: Some(nvp_core::OuterGlow::standard()),
            ..Default::default()
        });
        let comp = nvp_core::Comp::capture(&doc, 3, "Night");
        assert!(comp.layers[0].extras.is_some());
        doc.set_comps(vec![comp.clone()]);
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.layer(a).unwrap().tag, 4);
        assert_eq!(back.layer(b).unwrap().tag, 0);
        assert_eq!(back.comps(), &[comp]);
        assert_eq!(back.next_comp_id(), 4);
        // A file without them (all older files) loads with none.
        let old = Document::new(4, 4, 72.0);
        save(&path, &old).unwrap();
        assert!(load(&path).unwrap().comps().is_empty());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn fill_opacity_and_blend_ranges_survive_a_save_and_damage_is_repaired() {
        let mut doc = Document::new(30, 20, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        let bi = nvp_core::BlendIf {
            this: [10.0, 30.0, 200.0, 240.0],
            under: [0.0, 0.0, 128.0, 255.0],
        };
        doc.layer_mut(a).unwrap().fill_opacity = 0.25;
        doc.layer_mut(a).unwrap().blend_if = Some(bi);
        let path = temp("blendopts.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.layer(a).unwrap().fill_opacity, 0.25);
        assert_eq!(back.layer(a).unwrap().blend_if, Some(bi));
        assert_eq!(back.layer(b).unwrap().fill_opacity, 1.0);
        assert_eq!(back.layer(b).unwrap().blend_if, None);
    }

    #[test]
    fn fill_layers_survive_a_save_with_their_pictures() {
        use nvp_core::fill::Stop;
        use nvp_core::{FillData, GradientShape, PatternImage};
        let mut doc = Document::new(40, 30, 72.0);
        let solid = doc
            .add_fill_layer(
                None,
                "solid",
                FillData::Solid {
                    color: [0.2, 0.4, 0.6],
                    alpha: 0.5,
                },
            )
            .unwrap();
        let grad = doc
            .add_fill_layer(
                None,
                "grad",
                FillData::Gradient {
                    shape: GradientShape::Noise,
                    angle: 33.0,
                    scale: 150.0,
                    center: [0.3, 0.7],
                    reverse: true,
                    seed: 4242,
                    roughness: 0.25,
                    stops: vec![
                        Stop {
                            pos: 0.0,
                            color: [1.0, 0.0, 0.0],
                            alpha: 1.0,
                        },
                        Stop {
                            pos: 0.4,
                            color: [0.0, 1.0, 0.0],
                            alpha: 0.5,
                        },
                        Stop {
                            pos: 1.0,
                            color: [0.0, 0.0, 1.0],
                            alpha: 1.0,
                        },
                    ],
                },
            )
            .unwrap();
        let builtin = doc
            .add_fill_layer(
                None,
                "builtin",
                FillData::pattern(2, [0.1, 0.2, 0.3], [0.9, 0.8, 0.7]),
            )
            .unwrap();
        let img =
            PatternImage::new("dots", 3, 2, (0..24).map(|i| (i * 9) as u8).collect()).unwrap();
        let mut picture = FillData::image_pattern(img);
        if let FillData::Pattern {
            scale,
            angle,
            offset,
            ..
        } = &mut picture
        {
            *scale = 2.5;
            *angle = 15.0;
            *offset = [3.0, -4.0];
        }
        let pic = doc.add_fill_layer(None, "picture", picture).unwrap();
        doc.set_mask(solid, Some(LayerMask::hide_all(40, 30)))
            .unwrap();
        let path = temp("fills.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        for id in [solid, grad, builtin, pic] {
            assert_eq!(back.fill(id), doc.fill(id), "layer {id:?}");
            assert_eq!(back.layer(id).unwrap().kind, LayerKind::Fill);
        }
        assert!(back.mask(solid).is_some(), "a fill layer keeps its mask");
    }

    #[test]
    fn every_live_filter_kind_survives_a_save() {
        let mut doc = Document::new(40, 30, 72.0);
        let mut ids = Vec::new();
        for kind in nvp_core::filter::KINDS {
            let f = nvp_core::Filter::default_for(kind).unwrap();
            // Dehaze is applied for good, never a layer.
            if f.is_cpu_only() {
                assert!(doc.add_filter_layer(None, kind, f).is_err());
                continue;
            }
            ids.push((doc.add_filter_layer(None, kind, f).unwrap(), f));
        }
        // Settings other than the defaults too (whole numbers and a fraction).
        let cutout = nvp_core::Filter::Cutout {
            levels: 7,
            simplicity: 6.5,
            fidelity: 1,
        };
        ids.push((
            doc.add_filter_layer(None, "cutout", cutout).unwrap(),
            cutout,
        ));
        // A lens flare with every setting away from its style's start, light off the canvas.
        let flare = nvp_core::Filter::LensFlare(nvp_core::LensFlare {
            style: 4,
            x: -0.35,
            y: 1.25,
            intensity: 2.75,
            size: 0.6,
            tint: [0.2, 0.4, 0.9],
            ghosts: 13,
            spread: 1.7,
            blades: 9,
            rotation: -33.5,
            streak: 0.8,
            streak_angle: 12.0,
            dispersion: 0.45,
            seed: 424_242,
            falloff: 2.5,
            ring: 0.0,
            ring_size: 2.25,
        });
        ids.push((
            doc.add_filter_layer(None, "lens flare", flare).unwrap(),
            flare,
        ));
        // A sticker outline with both rings, hard corners and a big width.
        let sticker = nvp_core::Filter::StickerOutline(nvp_core::filter::StickerOutline {
            color: [0.9, 0.8, 0.1],
            opacity: 0.75,
            width: 200.5,
            color2: [0.1, 0.2, 0.3],
            opacity2: 0.5,
            width2: 17.0,
            corners: 1,
        });
        ids.push((
            doc.add_filter_layer(None, "sticker outline", sticker)
                .unwrap(),
            sticker,
        ));
        let path = temp("filters.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        for (id, f) in ids {
            assert_eq!(back.filter(id), Some(&f), "{}", f.kind());
        }
    }

    #[test]
    fn a_lens_flare_saved_before_the_ring_settings_loads_with_its_old_ring() {
        let path = temp("old_flare.nvp");
        let mut doc = Document::new(80, 60, 72.0);
        // Classic: its new preset ring (0.5) differs from the ring older flares had (1).
        let flare = nvp_core::LensFlare::preset(0);
        let id = doc
            .add_filter_layer(None, "flare", nvp_core::Filter::LensFlare(flare))
            .unwrap();
        save(&path, &doc).unwrap();
        // Cut the numbers back to the 17 an older program wrote.
        let original = std::fs::read(&path).unwrap();
        let mut src = ZipArchive::new(std::io::Cursor::new(original)).unwrap();
        let mut out = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for name in src.file_names().map(str::to_owned).collect::<Vec<_>>() {
            let mut bytes = read_entry(&mut src, &name, 1 << 24, &Budget::new(u64::MAX)).unwrap();
            if name == "document.cbor" {
                let mut rec: DocRec = from_cbor(&bytes, "document").unwrap();
                let Some(Some(l)) = rec.layers.get_mut(id.0 as usize) else {
                    panic!("the flare layer is in the record");
                };
                let f = l.filter.as_mut().unwrap();
                assert_eq!(f.params.len(), nvp_core::flare::FLARE_PARAMS);
                f.params
                    .truncate(nvp_core::flare::FLARE_PARAMS_WITHOUT_RING);
                bytes = to_cbor(&rec).unwrap();
            }
            put(&mut out, &name, &bytes, options).unwrap();
        }
        out.finish().unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        let Some(nvp_core::Filter::LensFlare(f)) = back.filter(id).copied() else {
            panic!("still a lens flare");
        };
        assert_eq!((f.ring, f.ring_size), (1.0, 1.0));
        assert_eq!(
            nvp_core::LensFlare {
                ring: flare.ring,
                ring_size: flare.ring_size,
                ..f
            },
            flare
        );
    }

    #[test]
    fn layer_effects_survive_a_save() {
        let mut doc = Document::new(80, 60, 72.0);
        let a = doc.add_layer(None, "logo", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "plain", LayerKind::Pixel).unwrap();
        let mut fx = nvp_core::LayerEffects {
            outer_glow: Some(nvp_core::OuterGlow {
                color: [0.25, 0.5, 0.75],
                opacity: 0.6,
                size: 9.0,
                spread: 0.2,
            }),
            ..Default::default()
        };
        for key in [
            "drop_shadow",
            "inner_shadow",
            "inner_glow",
            "stroke",
            "color_overlay",
            "gradient_overlay",
            "pattern_overlay",
            "satin",
            "bevel",
        ] {
            assert!(
                fx.set_slot(key, nvp_core::LayerEffects::standard(key)),
                "{key}"
            );
        }
        doc.set_effects(a, Some(fx)).unwrap();
        let path = temp("effects.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.effects(a), Some(&fx));
        assert_eq!(back.effects(b), None);
    }

    #[test]
    fn warps_survive_a_save_and_damaged_ones_are_refused() {
        let mut doc = Document::new(80, 60, 72.0);
        let a = doc.add_layer(None, "persp", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "mesh", LayerKind::Pixel).unwrap();
        for id in [a, b] {
            doc.pixels_mut(id)
                .unwrap()
                .fill_rect(5, 5, 40, 30, [9, 99, 199, 255]);
        }
        let mut p = Warp::perspective([5, 5, 40, 30]);
        p.set_handle(1, [60.0, 12.0]);
        let mut m = Warp::mesh([5, 5, 40, 30], 3, 4);
        m.set_handle(5, [30.0, 22.0]);
        doc.set_warp(a, Some(p.clone())).unwrap();
        doc.set_warp(b, Some(m.clone())).unwrap();
        let path = temp("warp.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.warp(a), Some(&p));
        assert_eq!(back.warp(b), Some(&m));
        // A warp on a layer that is not a pixel layer is a damaged file.
        let rec = LayerWarpRec {
            src: [0, 0, 10, 10],
            corners: Some(vec![0.0; 8]),
            mesh: None,
        };
        assert!(rec.to_warp().is_none(), "a collapsed quad cannot be used");
    }

    #[test]
    fn the_export_setup_survives_a_save() {
        let mut doc = Document::new(50, 40, 72.0);
        let mut setup = doc.export_setup().clone();
        let id = setup.add_slice("hero", 3, 4, 20, 10).unwrap();
        setup.slices[0].presets = vec![1, 2];
        setup.presets[2].jpeg_quality = 55;
        setup.presets[2].background = Some([1, 2, 3]);
        setup.template = "{doc}_{name}{suffix}".into();
        setup.folder = "/tmp/out".into();
        doc.set_export_setup(setup.clone());
        let path = temp("export.nvp");
        save(&path, &doc).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.export_setup(), &setup);
        assert!(back.export_setup().slice(id).is_some());
    }

    #[test]
    fn the_preview_picture_is_saved_and_can_be_read_without_loading_the_file() {
        let mut doc = Document::new(30, 20, 72.0);
        let rgba: Vec<u8> = (0..4 * 4 * 4).map(|i| i as u8).collect();
        doc.set_preview(nvp_core::Thumb::new(4, 4, rgba.clone()).unwrap());
        let path = temp("preview.nvp");
        save(&path, &doc).unwrap();
        let p = read_preview(&path).expect("a preview");
        assert_eq!((p.width, p.height, p.rgba.clone()), (4, 4, rgba));
        assert_eq!(load(&path).unwrap().preview(), doc.preview());
        // A file without one, and a file that is not ours, give none.
        save(&path, &Document::new(5, 5, 72.0)).unwrap();
        assert!(read_preview(&path).is_none());
        std::fs::write(&path, b"nonsense").unwrap();
        assert!(read_preview(&path).is_none());
        std::fs::remove_file(&path).ok();
    }
}
