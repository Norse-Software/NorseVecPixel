//! Layers. The content itself (pixels, curves, text) lives in separate stores and is
//! linked by id; the layer tree only describes structure and shared properties.

use crate::blend::BlendMode;
use crate::transform::Transform;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    Group,
    Pixel,
    Vector,
    Text,
    /// A smart object: an embedded picture or document, shown through the layer's transform
    /// (see `smart.rs`). Has no pixels of its own.
    Embedded,
    Adjustment,
    LiveFilter,
    Fill,
    Pattern,
    Mask,
}

impl LayerKind {
    pub fn is_container(self) -> bool {
        matches!(self, LayerKind::Group)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub locked: bool,
    /// Whether the layer's mask (if it has one) is applied.
    pub mask_enabled: bool,
    /// 0.0..=1.0
    pub opacity: f32,
    pub blend: BlendMode,
    /// Where the layer's own pixel grid sits in its parent (the canvas or a group): move,
    /// scale, rotate. Only pixel layers and groups use it.
    pub transform: Transform,
    /// A perspective or mesh warp applied to the layer's pixels (pixel layers only); the
    /// picture shown is worked out from the pixels and this, which stay as they are. The layer's
    /// mask, if any, is warped with the picture (folded in by `nvp_raster::display_image`).
    pub warp: Option<crate::warp::Warp>,
    /// Looks that follow the layer's shape (see `effects.rs`).
    pub effects: Option<crate::effects::LayerEffects>,
    /// Clipped to the layer below: only shows where the nearest layer under it that is not
    /// clipped (its base) has something. See `Document::for_render`.
    pub clipped: bool,
    /// How much of the layer's own pixels shows, 0..=1, on top of `opacity`. A layer's styles
    /// (shadows, strokes ...) are not faded by it: `Document::for_render` keeps them at full
    /// strength.
    pub fill_opacity: f32,
    /// Blend ranges ("blend if"), `None` = everything shows.
    pub blend_if: Option<crate::blendif::BlendIf>,
    /// A colour tag for finding layers: 0 = none, 1..=`TAG_NAMES.len()` = `TAG_NAMES[tag - 1]`.
    pub tag: u8,
    /// Groups only: how the children are combined (see `livegroup.rs`); Normal = painted one
    /// over the other.
    pub group_mode: crate::livegroup::GroupMode,
    /// Where a click on the layer leads in an exported PDF: a web address (`https://`,
    /// `http://`, `mailto:`) or `page:N` (page N of the document, from 1). See `links.rs`.
    pub link: Option<String>,
    /// Text layers: the name follows the words (`text::text_layer_name`) every time the text
    /// changes, until somebody renames the layer (`RenameLayer` clears it).
    pub name_from_text: bool,
    /// An animated mask: the recipe the layer's mask is drawn from (see `maskshape.rs`).
    pub mask_shape: Option<Box<crate::maskshape::MaskShape>>,
    /// A track matte: the layer shows only where the layer directly above it shows (see
    /// `maskshape.rs`).
    pub matte: Option<crate::maskshape::MatteMode>,
    /// 3D switch and settings, motion-blur switch, camera or light (see `space3d.rs`); `None`
    /// for a plain 2D layer.
    pub space: Option<Box<crate::space3d::LayerSpace>>,
    /// Puppet pins that bend the picture (pixel layers; see `rig.rs`).
    pub puppet: Option<std::sync::Arc<crate::rig::Puppet>>,
    /// The layer is a bone (groups only; see `rig.rs`).
    pub bone: Option<Box<crate::rig::Bone>>,
    pub parent: Option<LayerId>,
    /// Bottom first (the order they are painted in).
    pub children: Vec<LayerId>,
}

/// Names of the layer colour tags (tag number 1 is the first).
pub const TAG_NAMES: [&str; 7] = ["Red", "Orange", "Yellow", "Green", "Blue", "Violet", "Grey"];

impl Layer {
    pub(crate) fn new(id: LayerId, name: String, kind: LayerKind, parent: Option<LayerId>) -> Self {
        Self {
            id,
            name,
            kind,
            visible: true,
            locked: false,
            mask_enabled: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            transform: Transform::IDENTITY,
            warp: None,
            effects: None,
            clipped: false,
            fill_opacity: 1.0,
            blend_if: None,
            tag: 0,
            group_mode: crate::livegroup::GroupMode::Normal,
            link: None,
            name_from_text: false,
            mask_shape: None,
            matte: None,
            space: None,
            puppet: None,
            bone: None,
            parent,
            children: Vec::new(),
        }
    }
}
