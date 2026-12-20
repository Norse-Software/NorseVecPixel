//! Document: pages/artboards, a layer tree stored in an arena (ids are never reused) and
//! the pixel data of pixel layers.

use std::collections::HashMap;
use std::fmt;

use crate::adjust::Adjustment;
use crate::fill::FillData;
use crate::filter::Filter;
use crate::frame::FrameData;
use crate::imageframe::ImageFrameData;
use crate::layer::{Layer, LayerId, LayerKind};
use crate::mask::LayerMask;
use crate::pixels::{Depth, TiledImage};
use crate::selection::TiledMask;
use crate::table::TableData;
use crate::text::TextData;
use crate::transform::{Rect, Transform};
use crate::vector::VectorData;
use crate::wrap::TextWrap;

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub name: String,
    pub width_px: u32,
    pub height_px: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocError {
    NoSuchLayer(LayerId),
    NotAContainer(LayerId),
    SlotTaken(LayerId),
    /// A layer cannot be moved into itself or one of its own descendants.
    WouldCycle(LayerId),
    /// Data given to `Document::from_parts` is inconsistent (for example a damaged file).
    Invalid(String),
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocError::NoSuchLayer(id) => write!(f, "layer {} does not exist", id.0),
            DocError::NotAContainer(id) => write!(f, "layer {} cannot contain other layers", id.0),
            DocError::SlotTaken(id) => write!(f, "id {} is already in use", id.0),
            DocError::Invalid(why) => write!(f, "invalid document: {why}"),
            DocError::WouldCycle(id) => {
                write!(f, "layer {} cannot be moved into its own subtree", id.0)
            }
        }
    }
}

impl std::error::Error for DocError {}

/// A removed layer with its subtree and pixel data, kept so the removal can be undone.
#[derive(Clone, Debug)]
pub struct Removed {
    pub layers: Vec<Layer>,
    pub index: usize,
    pixels: Vec<(LayerId, TiledImage)>,
    masks: Vec<(LayerId, LayerMask)>,
    adjustments: Vec<(LayerId, Adjustment)>,
    filters: Vec<(LayerId, Filter)>,
    fills: Vec<(LayerId, FillData)>,
    texts: Vec<(LayerId, TextPart)>,
    wraps: Vec<(LayerId, TextWrap)>,
    imageframes: Vec<(LayerId, ImageFrameData)>,
    tables: Vec<(LayerId, TableData)>,
    vectors: Vec<(LayerId, VectorData)>,
    smart: Vec<(LayerId, crate::smart::SmartObject)>,
}

/// One layer with everything it holds, for copying.
#[derive(Clone, Debug)]
struct Piece {
    layer: Layer,
    pixels: Option<TiledImage>,
    mask: Option<LayerMask>,
    adjustment: Option<Adjustment>,
    filter: Option<Filter>,
    fill: Option<FillData>,
    text: Option<TextPart>,
    wrap: Option<TextWrap>,
    imageframe: Option<ImageFrameData>,
    table: Option<TableData>,
    vector: Option<VectorData>,
    smart: Option<crate::smart::SmartObject>,
}

/// Layers taken out of a document to be pasted into the same or another one: a tree stored as a
/// list (a layer's parent comes before it; `None` = top level of the clip).
#[derive(Clone, Debug, Default)]
pub struct Clip {
    nodes: Vec<(Piece, Option<usize>)>,
}

impl Clip {
    /// A clip of one pixel layer named `name` with these pixels.
    pub fn from_pixels(name: &str, pixels: TiledImage) -> Self {
        let layer = Layer::new(LayerId(0), name.to_string(), LayerKind::Pixel, None);
        Self {
            nodes: vec![(
                Piece {
                    layer,
                    pixels: Some(pixels),
                    mask: None,
                    adjustment: None,
                    filter: None,
                    fill: None,
                    text: None,
                    wrap: None,
                    imageframe: None,
                    table: None,
                    vector: None,
                    smart: None,
                },
                None,
            )],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// How many top-level layers there are.
    pub fn top_level(&self) -> usize {
        self.nodes.iter().filter(|(_, p)| p.is_none()).count()
    }
}

/// A text layer's frame and the story it shows, taken out or put in together.
pub type TextPart = (FrameData, TextData);

/// What the layers of a document hold, by layer id. Used to rebuild a document from a file.
#[derive(Default)]
pub struct Contents {
    pub pixels: HashMap<LayerId, TiledImage>,
    pub masks: HashMap<LayerId, LayerMask>,
    pub adjustments: HashMap<LayerId, Adjustment>,
    pub filters: HashMap<LayerId, Filter>,
    pub fills: HashMap<LayerId, FillData>,
    /// The text of each text layer, and how each is framed (a text layer without a frame is an
    /// auto-size one: older files).
    pub texts: HashMap<LayerId, TextData>,
    pub frames: HashMap<LayerId, FrameData>,
    pub wraps: HashMap<LayerId, TextWrap>,
    pub imageframes: HashMap<LayerId, ImageFrameData>,
    pub tables: HashMap<LayerId, TableData>,
    pub vectors: HashMap<LayerId, VectorData>,
    /// Smart objects (see `smart.rs`).
    pub smart: HashMap<LayerId, crate::smart::SmartObject>,
}

#[derive(Clone, Debug)]
pub struct Document {
    pub dpi: f64,
    pub pages: Vec<Page>,
    pub(crate) layers: Vec<Option<Layer>>,
    roots: Vec<LayerId>,
    pub(crate) pixels: HashMap<LayerId, TiledImage>,
    /// Bits per channel of the pixels; new pixel layers get it (see `pixels.rs`).
    depth: Depth,
    /// Colour mode, print profile and proof settings (see `colour.rs`).
    pub(crate) colour: crate::colour::ColorSetup,
    masks: HashMap<LayerId, LayerMask>,
    /// What each adjustment layer does.
    adjustments: HashMap<LayerId, Adjustment>,
    /// What each live filter layer does.
    filters: HashMap<LayerId, Filter>,
    /// What each fill layer fills with.
    pub(crate) fills: HashMap<LayerId, FillData>,
    /// The stories: the texts that frames show.
    pub(crate) stories: HashMap<u32, TextData>,
    next_story: u32,
    /// The text layers: how each is framed and which story it shows.
    frames: HashMap<LayerId, FrameData>,
    /// Layers that text wraps around.
    wraps: HashMap<LayerId, TextWrap>,
    /// Picture frames.
    imageframes: HashMap<LayerId, ImageFrameData>,
    /// Tables.
    tables: HashMap<LayerId, TableData>,
    /// The shape behind a vector layer (a pixel layer whose pixels are the rendered shape).
    vectors: HashMap<LayerId, VectorData>,
    /// The contents of smart object layers (see `smart.rs`).
    pub(crate) smart: HashMap<LayerId, crate::smart::SmartObject>,
    /// `None` = no selection (everything is editable).
    selection: Option<TiledMask>,
    selection_revision: u64,
    /// Ruler guides (saved with the document, not part of the picture).
    guides: Vec<crate::guides::Guide>,
    /// Layer comps (see `comps.rs`).
    pub(crate) comps: Vec<crate::comps::Comp>,
    /// Overrides of symbol instances (see `overrides.rs`).
    pub(crate) overrides: Vec<crate::overrides::InstanceOverride>,
    /// Global colours and colour groups (see `colourbook.rs`).
    pub(crate) colour_book: crate::colourbook::ColourBook,
    /// Indexed-colour palette (see `palette.rs`).
    pub(crate) palette: crate::palette::Palette,
    /// Extra channels (saved selections, spot channels; see `channels.rs`).
    pub(crate) channels: Vec<crate::channels::Channel>,
    /// Title and author.
    pub(crate) info: crate::fields::DocInfo,
    /// Pages come in facing pairs (the first page is a right-hand page).
    pub(crate) facing: bool,
    /// Named copies of the whole document.
    pub(crate) snapshots: Vec<crate::snapshots::Snapshot>,
    /// A small picture of the document, saved in the file for file lists (not a change).
    pub(crate) preview: Option<crate::snapshots::Thumb>,
    /// Pages of different sizes on the shared canvas (empty = the whole canvas is one page).
    artboards: Vec<crate::artboards::Artboard>,
    /// Symbols: the master group of each (see `symbols.rs`).
    symbols: Vec<crate::symbols::Symbol>,
    /// Which groups are instances of which symbol.
    instances: std::collections::BTreeMap<LayerId, u32>,
    next_symbol: u32,
    /// Named text styles (paragraph and character styles) that text layers refer to.
    styles: crate::styles::StyleSheet,
    pub(crate) revision: u64,
    /// Worked-out pictures of warped layers (see `warp.rs`).
    shown: crate::warp::ShownCache,
    /// Sharper pictures of text, tables and picture frames shown larger (see `sharp.rs`).
    pub(crate) sharp: crate::sharp::SharpPictures,
    /// Only in the copy made by `for_render`: the group that draws a layer with effects.
    pub(crate) render_wrap: HashMap<LayerId, LayerId>,
    /// What is exported and how (presets, slices).
    pub(crate) export: crate::export::ExportSetup,
    /// The camera RAW file this document was developed from (see `develop.rs`).
    pub(crate) develop: Option<crate::develop::DevelopSource>,
    /// The meme manifest: which text layers are caption boxes and which picture frames take
    /// pictures (see `meme.rs`). Not an undo step; saved as `meme.json`.
    pub(crate) meme: Option<crate::meme::MemeManifest>,
    /// The animation template manifest: the settings of the form and what they drive (see
    /// `template.rs`). Not an undo step; saved as `template.json`.
    pub(crate) template: Option<crate::template::TemplateManifest>,
    /// Animation: tracks of properties over time (see `anim`). Shared, so copies are cheap.
    pub(crate) anim: std::sync::Arc<crate::anim::AnimData>,
    /// Draws animated shapes and text again (installed by the program; see `anim::pose`).
    pub(crate) anim_painter: Option<std::sync::Arc<dyn crate::anim::AnimPainter>>,
}

impl Document {
    pub fn new(width_px: u32, height_px: u32, dpi: f64) -> Self {
        Self {
            dpi,
            pages: vec![Page {
                name: "Page 1".into(),
                width_px,
                height_px,
            }],
            layers: Vec::new(),
            roots: Vec::new(),
            pixels: HashMap::new(),
            depth: Depth::U8,
            colour: Default::default(),
            masks: HashMap::new(),
            adjustments: HashMap::new(),
            filters: HashMap::new(),
            fills: HashMap::new(),
            stories: HashMap::new(),
            next_story: 1,
            frames: HashMap::new(),
            wraps: HashMap::new(),
            imageframes: HashMap::new(),
            tables: HashMap::new(),
            vectors: HashMap::new(),
            smart: HashMap::new(),
            selection: None,
            selection_revision: 0,
            guides: Vec::new(),
            comps: Vec::new(),
            colour_book: Default::default(),
            palette: Default::default(),
            overrides: Vec::new(),
            channels: Vec::new(),
            info: crate::fields::DocInfo::default(),
            facing: false,
            develop: None,
            meme: None,
            template: None,
            snapshots: Vec::new(),
            preview: None,
            artboards: Vec::new(),
            symbols: Vec::new(),
            instances: std::collections::BTreeMap::new(),
            next_symbol: 1,
            styles: Default::default(),
            revision: 0,
            shown: Default::default(),
            sharp: Default::default(),
            render_wrap: HashMap::new(),
            export: Default::default(),
            anim: Default::default(),
            anim_painter: None,
        }
    }

    /// What the renderers should draw: the document itself, or when layers have effects, a copy
    /// in which each such layer is wrapped in a group (taking over its blend mode, opacity and
    /// visibility) together with a live filter layer that makes the effect. The copy has the
    /// same revision and the same ids for the real layers, so texture and picture caches fit.
    pub fn for_render(&self) -> std::borrow::Cow<'_, Document> {
        let wrapped: Vec<LayerId> = self
            .layers
            .iter()
            .flatten()
            .filter(|l| l.effects.as_ref().is_some_and(|e| !e.is_identity()))
            .map(|l| l.id)
            .collect();
        let has_clips = self.layers.iter().flatten().any(|l| l.clipped);
        let has_mattes = self
            .layers
            .iter()
            .flatten()
            .any(|l| l.matte.is_some() && self.matte_layer(l.id).is_some());
        // Fill opacity below 1 on layers without effects is plain extra opacity.
        let faded: Vec<LayerId> = self
            .layers
            .iter()
            .flatten()
            .filter(|l| {
                l.fill_opacity < 1.0
                    && !wrapped.contains(&l.id)
                    && !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
            })
            .map(|l| l.id)
            .collect();
        if wrapped.is_empty()
            && !has_clips
            && !has_mattes
            && faded.is_empty()
            && self.smart.is_empty()
            && !self.has_space()
        {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut d = self.clone();
        // Smart objects are drawn as pixel layers holding their picture (see `smart.rs`).
        d.expand_smart_for_render();
        d.shown = self.shown.share();
        d.sharp = self.share_sharp();
        // 3D layers, motion blur, cameras and lights first: the depth order and the depth of
        // field groups are in place before mattes, clips and effects wrap layers.
        if self.has_space() {
            d.resolve_space();
        }
        if has_mattes {
            d.build_mattes();
        }
        if has_clips {
            d.group_clip_runs();
        }
        for id in wrapped {
            d.wrap_for_effects(id);
        }
        for id in faded {
            if let Some(l) = d.layers[id.0 as usize].as_mut() {
                l.opacity *= l.fill_opacity;
            }
        }
        d.revision = self.revision;
        std::borrow::Cow::Owned(d)
    }

    /// Puts every base layer and the clipped layers above it into a group of their own (the
    /// group takes the base's blend mode, opacity and visibility), so the renderers can draw
    /// the clipped layers "atop" the group's own picture. A clipped layer without a base (the
    /// lowest of its list, or above an adjustment or filter layer) is just an ordinary layer.
    fn group_clip_runs(&mut self) {
        let mut lists: Vec<Option<LayerId>> = vec![None];
        lists.extend(
            self.layers
                .iter()
                .flatten()
                .filter(|l| l.kind == LayerKind::Group)
                .map(|l| Some(l.id)),
        );
        for parent in lists {
            let siblings: Vec<LayerId> = match parent {
                None => self.roots.clone(),
                Some(p) => self
                    .layer(p)
                    .map(|l| l.children.clone())
                    .unwrap_or_default(),
            };
            // A clipped layer first in its list has no base: it is one itself.
            let first = match parent {
                None => self.roots.first().copied(),
                Some(p) => self.layer(p).and_then(|l| l.children.first().copied()),
            };
            if let Some(f) = first
                && let Some(l) = self.layers[f.0 as usize].as_mut()
            {
                l.clipped = false;
            }

            let mut i = 0;
            while i < siblings.len() {
                let base = siblings[i];
                let usable = self.layer(base).is_some_and(|l| {
                    !l.clipped && !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                });
                let mut j = i + 1;
                while usable && j < siblings.len() && self.is_clipped(siblings[j]) {
                    j += 1;
                }
                if usable && j > i + 1 {
                    self.group_run(parent, &siblings[i..j]);
                } else if !usable {
                    // Clipped layers above a base that cannot be clipped to: ordinary layers.
                    while j < siblings.len() && self.is_clipped(siblings[j]) {
                        if let Some(l) = self.layers[siblings[j].0 as usize].as_mut() {
                            l.clipped = false;
                        }
                        j += 1;
                    }
                }
                i = j.max(i + 1);
            }
        }
    }

    fn is_clipped(&self, id: LayerId) -> bool {
        self.layer(id).is_some_and(|l| l.clipped)
    }

    fn group_run(&mut self, parent: Option<LayerId>, run: &[LayerId]) {
        let base = run[0];
        let Some(b) = self.layer(base).cloned() else {
            return;
        };
        let Ok(group) = self.add_layer(parent, b.name.clone(), LayerKind::Group) else {
            return;
        };
        let siblings = self.siblings_mut(parent);
        siblings.pop();
        if let Some(at) = siblings.iter().position(|&c| c == base) {
            siblings[at] = group;
            // The clipped layers leave the list; the group holds them now.
            siblings.retain(|c| !run[1..].contains(c));
        }
        if let Some(g) = self.layers[group.0 as usize].as_mut() {
            g.visible = b.visible;
            g.opacity = b.opacity;
            g.blend = b.blend;
            g.blend_if = b.blend_if;
            g.children = run.to_vec();
        }
        for &id in run {
            if let Some(l) = self.layers[id.0 as usize].as_mut() {
                l.parent = Some(group);
            }
        }
        if let Some(l) = self.layers[base.0 as usize].as_mut() {
            l.visible = true;
            l.opacity = 1.0;
            l.blend = crate::BlendMode::Normal;
            l.blend_if = None;
        }
    }

    /// The layer to draw for `id` in `for_render`'s copy: the wrapping group when the layer has
    /// effects, else the layer itself.
    pub fn render_id(&self, rendered: &Document, id: LayerId) -> LayerId {
        let synthetic = |p: LayerId| p.0 as usize >= self.layers.len();
        let mut cur = id;
        if let Some(&g) = rendered.render_wrap.get(&id) {
            cur = g;
        }
        // A base layer with clipped layers above it is drawn through the group holding them.
        if let Some(p) = rendered.layer(cur).and_then(|l| l.parent)
            && synthetic(p)
            && rendered.layer(cur).is_some_and(|l| !l.clipped)
            && rendered
                .layer(p)
                .is_some_and(|g| g.children.first() == Some(&cur) && g.children.len() > 1)
        {
            return p;
        }
        cur
    }

    fn wrap_for_effects(&mut self, id: LayerId) {
        let Some(layer) = self.layer(id).cloned() else {
            return;
        };
        let Some(effects) = layer.effects else { return };
        let parent = layer.parent;
        let Ok(group) = self.add_layer(parent, layer.name.clone(), LayerKind::Group) else {
            return;
        };
        self.render_wrap.insert(id, group);
        // The group takes the layer's place in its parent's list.
        let siblings = self.siblings_mut(parent);
        siblings.pop();
        if let Some(at) = siblings.iter().position(|&c| c == id) {
            siblings[at] = group;
        }
        if let Some(g) = self.layers[group.0 as usize].as_mut() {
            g.visible = layer.visible;
            g.opacity = layer.opacity;
            g.blend = layer.blend;
            g.clipped = layer.clipped;
            g.blend_if = layer.blend_if;
            g.children = vec![id];
        }
        if let Some(l) = self.layers[id.0 as usize].as_mut() {
            l.parent = Some(group);
            l.visible = true;
            l.opacity = 1.0;
            l.blend = crate::BlendMode::Normal;
            l.clipped = false;
            l.blend_if = None;
            l.effects = None;
        }
        // In the order the effects are applied (see `effects::SLOTS`).
        let mut filters = effects.filters();
        for (_, filter) in &mut filters {
            // A gradient spans the layer's own bounds on the canvas.
            if let Filter::GradientOverlay { bounds, .. } = filter
                && let Some(r) = self.canvas_bounds(id)
            {
                *bounds = [r.x0, r.y0, r.x1, r.y1];
            }
        }
        if layer.fill_opacity >= 1.0 {
            for (key, filter) in filters {
                let _ = self.add_filter_layer(Some(group), key.replace('_', " "), filter);
            }
            return;
        }
        // Fill opacity below 1: the layer's own pixels and the effects inside the shape are
        // faded, the effects outside it (glow, shadow, outer stroke) are made from the full
        // shape and lie behind, with the shape itself knocked out of them.
        let outside = |key: &str, f: &Filter| {
            matches!(key, "outer_glow" | "drop_shadow")
                || matches!(f, Filter::Stroke { position: 0, .. })
        };
        let make_group = |d: &mut Document, name: &str| {
            let g = d.add_layer(Some(group), name, LayerKind::Group).ok()?;
            if let Some(l) = d.layers[g.0 as usize].as_mut() {
                l.children.clear();
            }
            Some(g)
        };
        let (Some(under), Some(over)) = (
            make_group(self, "outside effects"),
            make_group(self, "inside"),
        ) else {
            return;
        };
        if let Some(g) = self.layers[group.0 as usize].as_mut() {
            g.children = vec![under, over];
        }
        if let Some(g) = self.layers[over.0 as usize].as_mut() {
            g.opacity = layer.fill_opacity;
            g.children = vec![id];
        }
        if let Some(g) = self.layers[under.0 as usize].as_mut() {
            g.children = vec![id];
        }
        if let Some(l) = self.layers[id.0 as usize].as_mut() {
            l.parent = Some(over);
        }
        for (key, filter) in &filters {
            let target = if outside(key, filter) { under } else { over };
            let _ = self.add_filter_layer(Some(target), key.replace('_', " "), *filter);
        }
        // A copy of the shape, erasing itself from the outside effects.
        if let Ok(knock) = self.add_layer(Some(under), "knock out", LayerKind::Group)
            && let Some(l) = self.layers[knock.0 as usize].as_mut()
        {
            l.blend = crate::BlendMode::Erase;
            l.children = vec![id];
        }
    }

    /// The document's text styles.
    pub fn styles(&self) -> &crate::styles::StyleSheet {
        &self.styles
    }

    /// Replaces the style sheet and returns the old one. Counts as a change of the document.
    pub fn set_styles(&mut self, sheet: crate::styles::StyleSheet) -> crate::styles::StyleSheet {
        self.revision += 1;
        std::mem::replace(&mut self.styles, sheet)
    }

    /// Installs a sheet read from a file (made safe first); not an edit.
    pub fn load_styles(&mut self, mut sheet: crate::styles::StyleSheet) {
        sheet.sanitize();
        self.styles = sheet;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Size of the first page, which is the size of the canvas for now.
    pub fn canvas_size(&self) -> (u32, u32) {
        self.pages
            .first()
            .map_or((0, 0), |p| (p.width_px, p.height_px))
    }

    /// Every layer slot in id order; `None` marks an id that was deleted. Used by file saving
    /// so that ids survive a save/load round trip.
    pub fn layer_slots(&self) -> &[Option<Layer>] {
        &self.layers
    }

    /// Rebuilds a document from saved parts and checks that they are consistent: ids match
    /// their slots, parents and children agree, every layer is reachable exactly once, only
    /// groups have children. Pixel layers without saved pixels get an empty image.
    pub fn from_parts(
        dpi: f64,
        pages: Vec<Page>,
        layers: Vec<Option<Layer>>,
        roots: Vec<LayerId>,
        contents: Contents,
    ) -> Result<Self, DocError> {
        let Contents {
            mut pixels,
            mut masks,
            mut adjustments,
            mut filters,
            mut fills,
            mut texts,
            frames: mut frame_recs,
            wraps: mut wrap_recs,
            imageframes: mut imageframe_recs,
            tables: mut table_recs,
            mut vectors,
            smart,
        } = contents;
        let bad = |why: &str| Err(DocError::Invalid(why.to_string()));
        if pages.is_empty() {
            return bad("no pages");
        }
        let live = layers.iter().flatten().count();
        let mut seen = vec![false; layers.len()];
        let mut stack: Vec<(LayerId, Option<LayerId>)> =
            roots.iter().rev().map(|&r| (r, None)).collect();
        let mut reached = 0usize;
        while let Some((id, parent)) = stack.pop() {
            let Some(Some(layer)) = layers.get(id.0 as usize) else {
                return bad("a layer refers to a missing layer");
            };
            if layer.id != id {
                return bad("a layer id does not match its position");
            }
            if layer.parent != parent {
                return bad("a layer's parent does not match the tree");
            }
            if std::mem::replace(&mut seen[id.0 as usize], true) {
                return bad("a layer appears twice in the tree");
            }
            reached += 1;
            if !layer.children.is_empty() && !layer.kind.is_container() {
                return bad("a layer that is not a group has children");
            }
            for &c in layer.children.iter().rev() {
                stack.push((c, Some(id)));
            }
        }
        if reached != live {
            return bad("some layers are not part of the tree");
        }
        let (w, h) = (pages[0].width_px, pages[0].height_px);
        for slot in layers.iter().flatten() {
            if slot.kind == LayerKind::Pixel {
                pixels
                    .entry(slot.id)
                    .or_insert_with(|| TiledImage::new(w, h));
            }
        }
        pixels.retain(|id, _| {
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Pixel)
        });
        masks.retain(|id, _| {
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| {
                    matches!(
                        l.kind,
                        LayerKind::Pixel
                            | LayerKind::Embedded
                            | LayerKind::Group
                            | LayerKind::Adjustment
                            | LayerKind::LiveFilter
                            | LayerKind::Fill
                    )
                })
        });
        // Every adjustment layer needs a setting; anything stored for other layers is dropped.
        adjustments.retain(|id, _| {
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Adjustment)
        });
        // Text only belongs to pixel layers; anything else is dropped (and cleaned).
        texts.retain(|id, _| {
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Pixel)
        });
        for t in texts.values_mut() {
            t.sanitize();
        }
        // Every text layer is a frame with a story of its own (older files had no frames).
        let mut stories = HashMap::new();
        let mut frames = HashMap::new();
        let mut next_story = 1;
        let mut ids: Vec<LayerId> = texts.keys().copied().collect();
        ids.sort();
        let mut story_of_head: HashMap<u32, u32> = HashMap::new();
        for id in ids {
            if let Some(data) = texts.remove(&id) {
                let mut frame = frame_recs.remove(&id).unwrap_or_default();
                frame.sanitize();
                frame.story = next_story;
                stories.insert(next_story, data);
                frames.insert(id, frame);
                story_of_head.insert(id.0, next_story);
                next_story += 1;
            }
        }
        // Frames that carry no text of their own continue the story of the text layer whose id
        // their `story` field names (the later frames of a chain).
        let mut followers: Vec<(LayerId, FrameData)> = frame_recs.drain().collect();
        followers.sort_by_key(|(id, _)| *id);
        for (id, mut frame) in followers {
            let is_pixel = layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Pixel);
            if let (true, Some(&story)) = (is_pixel, story_of_head.get(&frame.story)) {
                frame.sanitize();
                frame.auto_size = false;
                frame.story = story;
                frames.insert(id, frame);
            }
        }
        // Tables: plain pixel layers only.
        table_recs.retain(|id, t| {
            t.sanitize();
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Pixel)
                && !frames.contains_key(id)
                && !imageframe_recs.contains_key(id)
        });
        // Picture frames: only plain pixel layers (not text, not shapes) can be one.
        imageframe_recs.retain(|id, f| {
            f.sanitize();
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Pixel)
                && !frames.contains_key(id)
        });
        // Text wrap settings of layers that exist.
        wrap_recs.retain(|id, w| {
            w.sanitize();
            layers.get(id.0 as usize).is_some_and(Option::is_some)
        });
        // The same for shapes; a layer cannot be both text and a shape.
        vectors.retain(|id, _| {
            !frames.contains_key(id)
                && !imageframe_recs.contains_key(id)
                && layers
                    .get(id.0 as usize)
                    .and_then(Option::as_ref)
                    .is_some_and(|l| l.kind == LayerKind::Pixel)
        });
        for v in vectors.values_mut() {
            v.sanitize();
        }
        filters.retain(|id, _| {
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::LiveFilter)
        });
        fills.retain(|id, _| {
            layers
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|l| l.kind == LayerKind::Fill)
        });
        let fills: HashMap<LayerId, FillData> =
            fills.into_iter().map(|(k, v)| (k, v.sanitized())).collect();
        let mut fills = fills;
        for slot in layers.iter().flatten() {
            if slot.kind == LayerKind::Fill {
                fills
                    .entry(slot.id)
                    .or_insert_with(|| FillData::solid([0.5; 3]));
            }
            if slot.kind == LayerKind::LiveFilter {
                filters
                    .entry(slot.id)
                    .or_insert(Filter::GaussianBlur { radius: 0.0 });
            }
            if slot.kind == LayerKind::Adjustment {
                adjustments
                    .entry(slot.id)
                    .or_insert(Adjustment::BrightnessContrast {
                        brightness: 0.0,
                        contrast: 0.0,
                    });
            }
        }
        let depth = if pixels.values().any(TiledImage::is_float) {
            Depth::F32
        } else if pixels.values().any(TiledImage::is_deep) {
            Depth::U16
        } else {
            Depth::U8
        };
        Ok(Self {
            dpi,
            pages,
            layers,
            roots,
            pixels,
            depth,
            colour: Default::default(),
            masks,
            adjustments,
            filters,
            fills,
            stories,
            next_story,
            frames,
            wraps: wrap_recs,
            imageframes: imageframe_recs,
            tables: table_recs,
            vectors,
            smart: HashMap::new(),
            selection: None,
            selection_revision: 0,
            guides: Vec::new(),
            comps: Vec::new(),
            colour_book: Default::default(),
            palette: Default::default(),
            overrides: Vec::new(),
            channels: Vec::new(),
            info: crate::fields::DocInfo::default(),
            facing: false,
            develop: None,
            meme: None,
            template: None,
            snapshots: Vec::new(),
            preview: None,
            artboards: Vec::new(),
            symbols: Vec::new(),
            instances: std::collections::BTreeMap::new(),
            next_symbol: 1,
            styles: Default::default(),
            revision: 1,
            export: Default::default(),
            shown: Default::default(),
            sharp: Default::default(),
            render_wrap: HashMap::new(),
            anim: Default::default(),
            anim_painter: None,
        })
        .map(|mut doc: Self| {
            doc.load_smart(smart);
            doc
        })
    }

    // ----- symbols -----

    pub fn symbols(&self) -> &[crate::symbols::Symbol] {
        &self.symbols
    }

    pub fn symbol(&self, id: u32) -> Option<&crate::symbols::Symbol> {
        self.symbols.iter().find(|s| s.id == id)
    }

    /// The master group of a symbol, if it still exists as a group (it can be missing while a
    /// deletion of it is undone).
    pub fn symbol_master(&self, id: u32) -> Option<LayerId> {
        let m = self.symbol(id)?.master;
        (self.layer(m)?.kind == LayerKind::Group).then_some(m)
    }

    /// The symbol a group is an instance of.
    pub fn instance_symbol(&self, layer: LayerId) -> Option<u32> {
        let id = *self.instances.get(&layer)?;
        let alive = self
            .layer(layer)
            .is_some_and(|l| l.kind == LayerKind::Group);
        (alive && self.symbol(id).is_some()).then_some(id)
    }

    /// Every registered instance group and its symbol, written into `out` (cleared; no
    /// allocation once it has room). Instances whose group is gone are left out.
    pub fn instance_pairs(&self, out: &mut Vec<(LayerId, u32)>) {
        out.clear();
        for (&l, &s) in &self.instances {
            if self.layer(l).is_some_and(|x| x.kind == LayerKind::Group) {
                out.push((l, s));
            }
        }
    }

    /// The instances of a symbol that exist, in layer order.
    pub fn instances_of(&self, symbol: u32) -> Vec<LayerId> {
        self.walk()
            .into_iter()
            .filter(|&l| self.instance_symbol(l) == Some(symbol))
            .collect()
    }

    /// Registers a new symbol whose master is the group `master`.
    pub fn add_symbol(&mut self, name: &str, master: LayerId) -> Result<u32, DocError> {
        if self
            .layer(master)
            .is_none_or(|l| l.kind != LayerKind::Group)
        {
            return Err(DocError::NotAContainer(master));
        }
        if self.symbols.len() >= crate::symbols::MAX_SYMBOLS {
            return Err(DocError::Invalid("too many symbols".into()));
        }
        self.revision += 1;
        let id = self.next_symbol;
        self.next_symbol += 1;
        self.symbols.push(crate::symbols::Symbol {
            id,
            name: crate::symbols::clean_name(name),
            master,
            page_origin: None,
        });
        Ok(id)
    }

    /// Makes a symbol a page master made on the page at `origin` (or an ordinary symbol again).
    pub fn set_symbol_page(&mut self, id: u32, origin: Option<(i32, i32)>) {
        if let Some(s) = self.symbols.iter_mut().find(|s| s.id == id) {
            s.page_origin = origin;
            self.revision += 1;
        }
    }

    /// Puts a removed symbol back under its own id (undo).
    pub fn restore_symbol(&mut self, symbol: crate::symbols::Symbol) {
        self.revision += 1;
        self.next_symbol = self.next_symbol.max(symbol.id + 1);
        self.symbols.retain(|s| s.id != symbol.id);
        self.symbols.push(symbol);
        self.symbols.sort_by_key(|s| s.id);
    }

    /// Removes a symbol. Layers that were its instances stop being instances.
    pub fn remove_symbol(&mut self, id: u32) -> Option<crate::symbols::Symbol> {
        let at = self.symbols.iter().position(|s| s.id == id)?;
        self.revision += 1;
        self.instances.retain(|_, s| *s != id);
        Some(self.symbols.remove(at))
    }

    /// Makes `layer` an instance of `symbol` (or not one, with `None`); returns what it was.
    pub fn set_instance(&mut self, layer: LayerId, symbol: Option<u32>) -> Option<u32> {
        self.revision += 1;
        match symbol {
            Some(s) => self.instances.insert(layer, s),
            None => self.instances.remove(&layer),
        }
    }

    /// Renames a symbol; returns the old name.
    pub fn rename_symbol(&mut self, id: u32, name: &str) -> Option<String> {
        let s = self.symbols.iter_mut().find(|s| s.id == id)?;
        self.revision += 1;
        Some(std::mem::replace(
            &mut s.name,
            crate::symbols::clean_name(name),
        ))
    }

    /// Every (instance group, symbol) pair, for saving.
    pub fn instance_list(&self) -> Vec<(LayerId, u32)> {
        self.instances.iter().map(|(l, s)| (*l, *s)).collect()
    }

    /// Takes symbols and instances from a file: only those that make sense are kept (a master
    /// or instance must be an existing group, an instance needs its symbol).
    pub fn load_symbols(
        &mut self,
        symbols: Vec<crate::symbols::Symbol>,
        instances: Vec<(LayerId, u32)>,
    ) {
        self.revision += 1;
        self.symbols.clear();
        self.instances.clear();
        for s in symbols {
            let ok = self
                .layer(s.master)
                .is_some_and(|l| l.kind == LayerKind::Group)
                && !self.symbols.iter().any(|x| x.id == s.id)
                && self.symbols.len() < crate::symbols::MAX_SYMBOLS;
            if ok {
                self.next_symbol = self.next_symbol.max(s.id.saturating_add(1));
                self.symbols.push(crate::symbols::Symbol {
                    name: crate::symbols::clean_name(&s.name),
                    ..s
                });
            }
        }
        for (layer, sid) in instances {
            let ok = self
                .layer(layer)
                .is_some_and(|l| l.kind == LayerKind::Group)
                && self.symbols.iter().any(|s| s.id == sid)
                && self.symbols.iter().all(|s| s.master != layer);
            if ok {
                self.instances.insert(layer, sid);
            }
        }
    }

    /// The artboards (empty when the whole canvas is one page).
    pub fn artboards(&self) -> &[crate::artboards::Artboard] {
        &self.artboards
    }

    /// Replaces the artboards (unusable ones are dropped) and returns the old list. The canvas
    /// is not changed here: whoever makes room for an artboard grows it in the same step.
    pub fn set_artboards(
        &mut self,
        list: Vec<crate::artboards::Artboard>,
    ) -> Vec<crate::artboards::Artboard> {
        self.revision += 1;
        std::mem::replace(&mut self.artboards, crate::artboards::sanitize(&list))
    }

    /// The ruler guides.
    pub fn guides(&self) -> &[crate::guides::Guide] {
        &self.guides
    }

    /// Replaces the guides (unusable ones are dropped) and returns the old list. Counts as a
    /// change of the document, so it can be saved and undone.
    pub fn set_guides(&mut self, guides: Vec<crate::guides::Guide>) -> Vec<crate::guides::Guide> {
        self.revision += 1;
        std::mem::replace(&mut self.guides, crate::guides::sanitize(&guides))
    }

    pub fn roots(&self) -> &[LayerId] {
        &self.roots
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(id.0 as usize)?.as_ref()
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.revision += 1;
        self.layers.get_mut(id.0 as usize)?.as_mut()
    }

    /// The warp of a layer, if it has one.
    pub fn warp(&self, id: LayerId) -> Option<&crate::warp::Warp> {
        self.layer(id)?.warp.as_ref()
    }

    /// Sets (or with `None` removes) the warp of a pixel layer; returns the old one. A warp
    /// that cannot be used is refused.
    pub fn set_warp(
        &mut self,
        id: LayerId,
        warp: Option<crate::warp::Warp>,
    ) -> Result<Option<crate::warp::Warp>, DocError> {
        let layer = self.layer(id).ok_or(DocError::NoSuchLayer(id))?;
        if !matches!(layer.kind, LayerKind::Pixel | LayerKind::Embedded) {
            return Err(DocError::Invalid(
                "only a pixel layer or a smart object can be warped".into(),
            ));
        }
        let warp = match warp {
            Some(mut w) => {
                if !w.sanitize() {
                    return Err(DocError::Invalid("that warp cannot be used".into()));
                }
                Some(w)
            }
            None => None,
        };
        let layer = self.layer_mut(id).ok_or(DocError::NoSuchLayer(id))?;
        Ok(std::mem::replace(&mut layer.warp, warp))
    }

    /// The cache of worked-out warped pictures.
    pub fn shown_cache(&self) -> &crate::warp::ShownCache {
        &self.shown
    }

    /// The transform from the grid of the picture a layer SHOWS to the canvas: for a warped
    /// layer that picture starts at the warp's frame, otherwise it is the layer's own pixels.
    pub fn display_transform(&self, id: LayerId) -> Transform {
        // A sharp picture drawn `k` times larger in the layer's grid (see `sharp.rs`), or a
        // warp's frame offset.
        self.display_pre(id).then(self.effective_transform(id))
    }

    /// Pixel data of a pixel layer.
    pub fn pixels(&self, id: LayerId) -> Option<&TiledImage> {
        self.pixels.get(&id)
    }

    /// The transform that takes the layer's own pixel grid all the way to the canvas: its own
    /// transform, then those of the groups around it. Adjustment and filter layers are never
    /// transformed (they act on the canvas), so they always get the identity.
    pub fn effective_transform(&self, id: LayerId) -> Transform {
        let Some(layer) = self.layer(id) else {
            return Transform::IDENTITY;
        };
        if matches!(
            layer.kind,
            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill
        ) {
            return Transform::IDENTITY;
        }
        let mut t = layer.transform;
        let mut parent = layer.parent;
        while let Some(p) = parent {
            let Some(group) = self.layer(p) else { break };
            t = t.then(group.transform);
            parent = group.parent;
        }
        t
    }

    /// The area a layer's content occupies in its own coordinates: the opaque part of a pixel
    /// layer, or what a group's children cover (each in the group's coordinates). `None` when
    /// there is nothing to show.
    pub fn content_rect(&self, id: LayerId) -> Option<Rect> {
        let layer = self.layer(id)?;
        match layer.kind {
            LayerKind::Pixel | LayerKind::Embedded => {
                let (x0, y0, x1, y1) = self.picture(id)?.content_bounds()?;
                Some(Rect {
                    x0: x0 as f32,
                    y0: y0 as f32,
                    x1: x1 as f32,
                    y1: y1 as f32,
                })
            }
            LayerKind::Group => layer
                .children
                .iter()
                .filter_map(|&c| {
                    let child = self.layer(c)?;
                    Some(self.content_rect(c)?.transformed_bounds(child.transform))
                })
                .reduce(Rect::union),
            _ => None,
        }
    }

    /// Where a layer's content lands on the canvas: its bounding box.
    pub fn canvas_bounds(&self, id: LayerId) -> Option<Rect> {
        Some(
            self.content_rect(id)?
                .transformed_bounds(self.effective_transform(id)),
        )
    }

    /// What an adjustment layer does.
    pub fn adjustment(&self, id: LayerId) -> Option<&Adjustment> {
        self.adjustments.get(&id)
    }

    /// Changes what an adjustment layer does; returns the previous setting.
    pub fn set_adjustment(
        &mut self,
        id: LayerId,
        adjustment: Adjustment,
    ) -> Result<Adjustment, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Adjustment {
            return Err(DocError::Invalid("not an adjustment layer".into()));
        }
        self.revision += 1;
        Ok(self
            .adjustments
            .insert(id, adjustment)
            .unwrap_or(Adjustment::Invert))
    }

    /// The text behind a text layer (the story its frame shows), if this layer is one.
    pub fn text(&self, id: LayerId) -> Option<&TextData> {
        self.frames
            .get(&id)
            .and_then(|f| self.stories.get(&f.story))
    }

    /// How a text layer is framed, if this layer is a text layer.
    pub fn frame(&self, id: LayerId) -> Option<&FrameData> {
        self.frames.get(&id)
    }

    /// A text layer's frame and story together, as copies.
    pub fn text_part(&self, id: LayerId) -> Option<TextPart> {
        Some((self.frame(id)?.clone(), self.text(id)?.clone()))
    }

    /// Makes `id` a text layer with this frame and story, or (with `None`) turns it back into a
    /// plain pixel layer; returns what it was before. Only pixel layers can hold text.
    pub fn put_text_part(
        &mut self,
        id: LayerId,
        part: Option<TextPart>,
    ) -> Result<Option<TextPart>, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Pixel
            || (part.is_some()
                && (self.vectors.contains_key(&id)
                    || self.imageframes.contains_key(&id)
                    || self.tables.contains_key(&id)))
        {
            return Err(DocError::Invalid(
                "only a pixel layer that is not a shape can hold text".into(),
            ));
        }
        self.revision += 1;
        let old = self.text_part(id);
        if let Some(f) = self.frames.remove(&id) {
            self.drop_story_if_unused(f.story);
        }
        if let Some((mut frame, mut data)) = part {
            data.sanitize();
            frame.sanitize();
            frame.obstacles.clear();
            // A story that other frames show is changed in place; otherwise this frame gets the
            // story id it names (so undo brings back the same id), or a new one.
            if frame.story == 0 {
                frame.story = self.new_story_id();
            }
            self.next_story = self.next_story.max(frame.story + 1);
            self.stories.insert(frame.story, data);
            self.frames.insert(id, frame);
        }
        Ok(old)
    }

    /// A story id nobody has used yet.
    pub fn new_story_id(&mut self) -> u32 {
        let id = self.next_story;
        self.next_story += 1;
        id
    }

    fn drop_story_if_unused(&mut self, story: u32) {
        if !self.frames.values().any(|f| f.story == story) {
            self.stories.remove(&story);
        }
    }

    /// The frames that show `story`, in the order the text flows through them.
    pub fn story_frames(&self, story: u32) -> Vec<LayerId> {
        let mut v: Vec<(u32, LayerId)> = self
            .frames
            .iter()
            .filter(|(_, f)| f.story == story)
            .map(|(id, f)| (f.seq, *id))
            .collect();
        v.sort();
        v.into_iter().map(|(_, id)| id).collect()
    }

    /// The frames in the chain that frame `id` belongs to (just `id` when it is not linked).
    pub fn chain_of(&self, id: LayerId) -> Vec<LayerId> {
        self.frames
            .get(&id)
            .map_or_else(Vec::new, |f| self.story_frames(f.story))
    }

    /// The frame records of the chain `id` belongs to, in flow order, and the place of `id` in
    /// it (what the text engine needs to lay the story out).
    pub fn chain_frames(&self, id: LayerId) -> (Vec<FrameData>, usize) {
        let ids = self.chain_of(id);
        let which = ids.iter().position(|&i| i == id).unwrap_or(0);
        (
            ids.iter()
                .filter_map(|&i| {
                    let mut f = self.frames.get(&i)?.clone();
                    f.obstacles = self.obstacles_for(i);
                    Some(f)
                })
                .collect(),
            which,
        )
    }

    /// The text wrap setting of a layer, if text wraps around it.
    pub fn wrap(&self, id: LayerId) -> Option<TextWrap> {
        self.wraps.get(&id).copied()
    }

    /// Turns text wrap around a layer on or off (or changes it); returns the old setting.
    pub fn set_wrap(
        &mut self,
        id: LayerId,
        wrap: Option<TextWrap>,
    ) -> Result<Option<TextWrap>, DocError> {
        self.layer(id).ok_or(DocError::NoSuchLayer(id))?;
        self.revision += 1;
        Ok(match wrap {
            Some(mut w) => {
                w.sanitize();
                self.wraps.insert(id, w)
            }
            None => self.wraps.remove(&id),
        })
    }

    /// Whether any layer makes text wrap around it.
    pub fn has_wraps(&self) -> bool {
        !self.wraps.is_empty()
    }

    /// The boxes that the text of frame layer `frame` has to go around, in the frame's own
    /// coordinates (its text box's top-left corner is (0, 0)), margins included. These are the
    /// bounding boxes of the visible layers with a wrap setting, except the frames of the same
    /// story and frames that grow with their text (a frame is its frame box, so two frames that
    /// wrap around each other cannot chase each other).
    pub fn obstacles_for(&self, frame: LayerId) -> Vec<crate::Rect> {
        let (Some(f), Some(story)) = (self.frames.get(&frame), self.text(frame)) else {
            return Vec::new();
        };
        let Some(inv) = self.effective_transform(frame).inverse() else {
            return Vec::new();
        };
        let pad = story.padding() as f32;
        let mut out = Vec::new();
        for (&id, wrap) in &self.wraps {
            if id == frame || !self.layer(id).is_some_and(|l| l.visible) {
                continue;
            }
            let rect = match self.frames.get(&id) {
                Some(o) if o.story == f.story || o.auto_size => continue,
                Some(o) => {
                    // The box of a fixed frame: its picture less the room around the text.
                    let Some(os) = self.text(id) else { continue };
                    let p = os.padding() as f32;
                    crate::Rect {
                        x0: p,
                        y0: p,
                        x1: p + o.width,
                        y1: p + o.height,
                    }
                    .transformed_bounds(self.effective_transform(id))
                }
                None => match self.canvas_bounds(id) {
                    Some(r) => r,
                    None => continue,
                },
            };
            let m = wrap.margin;
            let grown = crate::Rect {
                x0: rect.x0 - m,
                y0: rect.y0 - m,
                x1: rect.x1 + m,
                y1: rect.y1 + m,
            };
            let local = grown.transformed_bounds(inv);
            out.push(crate::Rect {
                x0: local.x0 - pad,
                y0: local.y0 - pad,
                x1: local.x1 - pad,
                y1: local.y1 - pad,
            });
        }
        // The same order every time (a map has none), so layouts are repeatable.
        out.sort_by(|a, b| {
            (a.y0, a.x0, a.y1, a.x1)
                .partial_cmp(&(b.y0, b.x0, b.y1, b.x1))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out.truncate(64);
        out
    }

    /// The story with this id, if any.
    pub fn story(&self, id: u32) -> Option<&TextData> {
        self.stories.get(&id)
    }

    /// Sets frame records and stories exactly as given (`None` removes a story): the one
    /// primitive that linking and unlinking frames are made of, so undo is exact.
    pub fn set_frames_and_stories(
        &mut self,
        frames: &[(LayerId, FrameData)],
        stories: &[(u32, Option<TextData>)],
    ) {
        self.revision += 1;
        for (id, mut f) in frames.iter().cloned() {
            f.sanitize();
            f.obstacles.clear();
            self.frames.insert(id, f);
        }
        for (id, s) in stories {
            match s {
                Some(d) => {
                    let mut d = d.clone();
                    d.sanitize();
                    self.next_story = self.next_story.max(id + 1);
                    self.stories.insert(*id, d);
                }
                None => {
                    self.stories.remove(id);
                }
            }
        }
    }

    /// Makes `id` a text layer with `data` (an auto-size frame if it was not one), or (with
    /// `None`) turns it back into a plain pixel layer; returns the text it had before. Only pixel
    /// layers can hold text. The frame of a text layer is kept.
    pub fn replace_text(
        &mut self,
        id: LayerId,
        data: Option<TextData>,
    ) -> Result<Option<TextData>, DocError> {
        let Some(mut d) = data else {
            return Ok(self.put_text_part(id, None)?.map(|p| p.1));
        };
        if let Some(story) = self.frames.get(&id).map(|f| f.story) {
            // The same story, new text.
            self.revision += 1;
            d.sanitize();
            return Ok(self.stories.insert(story, d));
        }
        Ok(self
            .put_text_part(id, Some((FrameData::default(), d)))?
            .map(|p| p.1))
    }

    /// Changes how text layer `id` is framed (the story stays); returns the old frame.
    pub fn set_frame(&mut self, id: LayerId, mut frame: FrameData) -> Result<FrameData, DocError> {
        let cur = self
            .frames
            .get_mut(&id)
            .ok_or_else(|| DocError::Invalid("not a text layer".into()))?;
        frame.sanitize();
        frame.obstacles.clear();
        frame.story = cur.story;
        self.revision += 1;
        Ok(std::mem::replace(cur, frame))
    }

    /// The shape behind a vector layer, if this layer is one.
    pub fn vector(&self, id: LayerId) -> Option<&VectorData> {
        self.vectors.get(&id)
    }

    /// Makes `id` a vector layer with `data`, or (with `None`) turns it back into a plain pixel
    /// layer; returns what it was before. Only pixel layers that are not text can hold a shape.
    pub fn replace_vector(
        &mut self,
        id: LayerId,
        data: Option<VectorData>,
    ) -> Result<Option<VectorData>, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Pixel
            || (data.is_some()
                && (self.frames.contains_key(&id)
                    || self.imageframes.contains_key(&id)
                    || self.tables.contains_key(&id)))
        {
            return Err(DocError::Invalid(
                "only a pixel layer that is not text can hold a shape".into(),
            ));
        }
        self.revision += 1;
        Ok(match data {
            Some(mut d) => {
                d.sanitize();
                self.vectors.insert(id, d)
            }
            None => self.vectors.remove(&id),
        })
    }

    /// The picture frame record of a layer, if it is a picture frame.
    pub fn imageframe(&self, id: LayerId) -> Option<&ImageFrameData> {
        self.imageframes.get(&id)
    }

    /// The table record of a layer, if it is a table.
    pub fn table(&self, id: LayerId) -> Option<&TableData> {
        self.tables.get(&id)
    }

    /// Makes `id` a table with `data`, or (with `None`) a plain pixel layer again; returns what
    /// it was before. Only plain pixel layers (not text, shapes or picture frames) can be one.
    pub fn replace_table(
        &mut self,
        id: LayerId,
        data: Option<TableData>,
    ) -> Result<Option<TableData>, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Pixel
            || (data.is_some()
                && (self.frames.contains_key(&id)
                    || self.vectors.contains_key(&id)
                    || self.imageframes.contains_key(&id)))
        {
            return Err(DocError::Invalid(
                "only a plain pixel layer can be a table".into(),
            ));
        }
        self.revision += 1;
        Ok(match data {
            Some(mut d) => {
                d.sanitize();
                self.tables.insert(id, d)
            }
            None => self.tables.remove(&id),
        })
    }

    /// Makes `id` a picture frame with `data`, or (with `None`) a plain pixel layer again;
    /// returns what it was before. Only pixel layers that are not text or shapes can be one.
    pub fn replace_imageframe(
        &mut self,
        id: LayerId,
        data: Option<ImageFrameData>,
    ) -> Result<Option<ImageFrameData>, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Pixel
            || (data.is_some()
                && (self.frames.contains_key(&id)
                    || self.vectors.contains_key(&id)
                    || self.tables.contains_key(&id)))
        {
            return Err(DocError::Invalid(
                "only a pixel layer that is not text or a shape can be a picture frame".into(),
            ));
        }
        self.revision += 1;
        Ok(match data {
            Some(mut d) => {
                d.sanitize();
                self.imageframes.insert(id, d)
            }
            None => self.imageframes.remove(&id),
        })
    }

    /// Replaces a layer's pixel image as a whole (used when text is re-rendered).
    pub fn replace_pixels(
        &mut self,
        id: LayerId,
        image: TiledImage,
    ) -> Result<TiledImage, DocError> {
        let slot = self.pixels.get_mut(&id).ok_or(DocError::NoSuchLayer(id))?;
        self.revision += 1;
        Ok(std::mem::replace(slot, image))
    }

    /// What a live filter layer does.
    pub fn filter(&self, id: LayerId) -> Option<&Filter> {
        self.filters.get(&id)
    }

    /// The live filter layers whose effect moves by itself over time (`Filter::has_clock`),
    /// into `out` (cleared first; kept by the caller so posing allocates nothing).
    pub fn clock_filters(&self, out: &mut Vec<LayerId>) {
        out.clear();
        out.extend(
            self.filters
                .iter()
                .filter(|(_, f)| f.has_clock())
                .map(|(id, _)| *id),
        );
        out.sort_unstable();
    }

    /// Writes the layer's own time (seconds) into a clocked effect; true when it changed. Not an
    /// edit: the animation does it for every frame.
    pub fn set_filter_clock(&mut self, id: LayerId, seconds: f32) -> bool {
        let changed = self
            .filters
            .get_mut(&id)
            .is_some_and(|f| f.set_clock(seconds));
        if changed {
            self.revision += 1;
        }
        changed
    }

    /// Changes what a live filter layer does; returns the previous setting.
    pub fn set_filter(&mut self, id: LayerId, filter: Filter) -> Result<Filter, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::LiveFilter {
            return Err(DocError::Invalid("not a live filter layer".into()));
        }
        if filter.is_cpu_only() {
            return Err(DocError::Invalid(format!(
                "{} cannot be a live filter layer; apply it to a layer instead",
                filter.label()
            )));
        }
        self.revision += 1;
        Ok(self
            .filters
            .insert(id, filter)
            .unwrap_or(Filter::GaussianBlur { radius: 0.0 }))
    }

    /// Adds a live filter layer on top of `parent` (or at root level).
    pub fn add_filter_layer(
        &mut self,
        parent: Option<LayerId>,
        name: impl Into<String>,
        filter: Filter,
    ) -> Result<LayerId, DocError> {
        if filter.is_cpu_only() {
            return Err(DocError::Invalid(format!(
                "{} cannot be a live filter layer; apply it to a layer instead",
                filter.label()
            )));
        }
        let id = self.add_layer(parent, name, LayerKind::LiveFilter)?;
        self.filters.insert(id, filter);
        Ok(id)
    }

    /// Adds an adjustment layer on top of `parent` (or at root level).
    pub fn add_adjustment_layer(
        &mut self,
        parent: Option<LayerId>,
        name: impl Into<String>,
        adjustment: Adjustment,
    ) -> Result<LayerId, DocError> {
        let id = self.add_layer(parent, name, LayerKind::Adjustment)?;
        self.adjustments.insert(id, adjustment);
        Ok(id)
    }

    /// The layer's mask, if it has one.
    pub fn mask(&self, id: LayerId) -> Option<&LayerMask> {
        self.masks.get(&id)
    }

    pub fn mask_mut(&mut self, id: LayerId) -> Option<&mut LayerMask> {
        self.revision += 1;
        self.masks.get_mut(&id)
    }

    /// A layer's mask for editing, together with the selection that limits the edit.
    pub fn mask_and_selection(
        &mut self,
        id: LayerId,
    ) -> Option<(&mut LayerMask, Option<&TiledMask>)> {
        self.revision += 1;
        let mask = self.masks.get_mut(&id)?;
        Some((mask, self.selection.as_ref()))
    }

    /// Sets, replaces or (with `None`) removes a layer's mask; returns the previous one.
    /// Only pixel layers and groups can have masks.
    pub fn set_mask(
        &mut self,
        id: LayerId,
        mask: Option<LayerMask>,
    ) -> Result<Option<LayerMask>, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if !matches!(
            kind,
            LayerKind::Pixel
                | LayerKind::Embedded
                | LayerKind::Group
                | LayerKind::Adjustment
                | LayerKind::LiveFilter
                | LayerKind::Fill
        ) {
            return Err(DocError::Invalid(
                "masks are only supported on pixel, smart object, fill, group, adjustment and \
                 filter layers"
                    .into(),
            ));
        }
        self.revision += 1;
        Ok(match mask {
            Some(m) => self.masks.insert(id, m),
            None => self.masks.remove(&id),
        })
    }

    pub fn selection(&self) -> Option<&TiledMask> {
        self.selection.as_ref()
    }

    /// Replaces the selection. `None` removes it.
    pub fn set_selection(&mut self, selection: Option<TiledMask>) {
        self.revision += 1;
        self.selection_revision += 1;
        self.selection = selection;
    }

    /// Increases whenever the selection is replaced (for caching its outline).
    pub fn selection_revision(&self) -> u64 {
        self.selection_revision
    }

    /// A layer's pixels for editing, together with the selection that limits the edit.
    pub fn pixels_and_selection(
        &mut self,
        id: LayerId,
    ) -> Option<(&mut TiledImage, Option<&TiledMask>)> {
        self.revision += 1;
        let img = self.pixels.get_mut(&id)?;
        Some((img, self.selection.as_ref()))
    }

    pub fn pixels_mut(&mut self, id: LayerId) -> Option<&mut TiledImage> {
        self.revision += 1;
        self.pixels.get_mut(&id)
    }

    /// Whether the document works with 16 bits per channel.
    pub fn is_deep(&self) -> bool {
        self.depth == Depth::U16
    }

    /// Whether the document works in 32-bit floating point (HDR).
    pub fn is_float(&self) -> bool {
        self.depth == Depth::F32
    }

    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// Switches the document between 8 and 16 bits per channel (see `set_depth`).
    pub fn set_deep(&mut self, deep: bool) {
        self.set_depth(if deep { Depth::U16 } else { Depth::U8 });
    }

    /// Switches the document to another number of bits per channel and converts every pixel
    /// layer (up is lossless; down rounds, and from float clamps to what a screen shows). Counts
    /// as a change of the document. Use the `ConvertDepth` command from the program so it can
    /// be undone.
    pub fn set_depth(&mut self, depth: Depth) {
        self.revision += 1;
        self.depth = depth;
        for img in self.pixels.values_mut() {
            img.set_depth(depth);
        }
    }

    /// Adds a new layer on top of `parent` (or at root level). Pixel layers start empty.
    pub fn add_layer(
        &mut self,
        parent: Option<LayerId>,
        name: impl Into<String>,
        kind: LayerKind,
    ) -> Result<LayerId, DocError> {
        self.check_container(parent)?;
        self.revision += 1;
        let id = LayerId(self.layers.len() as u32);
        self.layers
            .push(Some(Layer::new(id, name.into(), kind, parent)));
        self.siblings_mut(parent).push(id);
        if kind == LayerKind::Pixel {
            let (w, h) = self.canvas_size();
            self.pixels.insert(
                id,
                match self.depth {
                    Depth::U8 => TiledImage::new(w, h),
                    Depth::U16 => TiledImage::new_deep(w, h),
                    Depth::F32 => TiledImage::new_float(w, h),
                },
            );
        }
        Ok(id)
    }

    /// Removes the layer and everything below it. Give the result to `restore` to undo.
    pub fn remove_layer(&mut self, id: LayerId) -> Result<Removed, DocError> {
        let parent = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.parent;
        self.revision += 1;
        let siblings = self.siblings_mut(parent);
        let index = siblings.iter().position(|&c| c == id).unwrap_or(0);
        siblings.retain(|&c| c != id);
        let mut layers = Vec::new();
        let mut pixels = Vec::new();
        let mut masks = Vec::new();
        let mut adjustments = Vec::new();
        let mut filters = Vec::new();
        let mut fills = Vec::new();
        let mut texts = Vec::new();
        let mut wraps = Vec::new();
        let mut imageframes = Vec::new();
        let mut tables = Vec::new();
        let mut vectors = Vec::new();
        let mut smart = Vec::new();
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            if let Some(layer) = self.layers[cur.0 as usize].take() {
                stack.extend(layer.children.iter().copied());
                if let Some(img) = self.pixels.remove(&layer.id) {
                    pixels.push((layer.id, img));
                }
                if let Some(mask) = self.masks.remove(&layer.id) {
                    masks.push((layer.id, mask));
                }
                if let Some(adj) = self.adjustments.remove(&layer.id) {
                    adjustments.push((layer.id, adj));
                }
                if let Some(f) = self.filters.remove(&layer.id) {
                    filters.push((layer.id, f));
                }
                if let Some(f) = self.fills.remove(&layer.id) {
                    fills.push((layer.id, f));
                }
                if let Some(f) = self.frames.remove(&layer.id)
                    && let Some(t) = self.stories.get(&f.story).cloned()
                {
                    self.drop_story_if_unused(f.story);
                    texts.push((layer.id, (f, t)));
                }
                if let Some(t) = self.tables.remove(&layer.id) {
                    tables.push((layer.id, t));
                }
                if let Some(f) = self.imageframes.remove(&layer.id) {
                    imageframes.push((layer.id, f));
                }
                if let Some(w) = self.wraps.remove(&layer.id) {
                    wraps.push((layer.id, w));
                }
                if let Some(v) = self.vectors.remove(&layer.id) {
                    vectors.push((layer.id, v));
                }
                if let Some(o) = self.smart.remove(&layer.id) {
                    smart.push((layer.id, o));
                }
                layers.push(layer);
            }
        }
        Ok(Removed {
            layers,
            index,
            pixels,
            masks,
            adjustments,
            filters,
            fills,
            texts,
            wraps,
            imageframes,
            tables,
            vectors,
            smart,
        })
    }

    /// Puts a removed layer and its subtree back with the same ids and in the same place.
    pub fn restore(&mut self, removed: Removed) -> Result<(), DocError> {
        let Some(root) = removed.layers.first() else {
            return Ok(());
        };
        let (root_id, parent) = (root.id, root.parent);
        if let Some(l) = removed.layers.iter().find(|l| {
            self.layers
                .get(l.id.0 as usize)
                .is_some_and(Option::is_some)
        }) {
            return Err(DocError::SlotTaken(l.id));
        }
        self.check_container(parent)?;
        self.revision += 1;
        for layer in removed.layers {
            let idx = layer.id.0 as usize;
            if self.layers.len() <= idx {
                self.layers.resize(idx + 1, None);
            }
            self.layers[idx] = Some(layer);
        }
        self.pixels.extend(removed.pixels);
        self.masks.extend(removed.masks);
        self.adjustments.extend(removed.adjustments);
        self.filters.extend(removed.filters);
        self.fills.extend(removed.fills);
        for (id, (frame, data)) in removed.texts {
            // The story may still be shown by other frames of its chain: keep that one.
            self.next_story = self.next_story.max(frame.story + 1);
            self.stories.entry(frame.story).or_insert(data);
            self.frames.insert(id, frame);
        }
        self.wraps.extend(removed.wraps);
        self.imageframes.extend(removed.imageframes);
        self.tables.extend(removed.tables);
        self.vectors.extend(removed.vectors);
        self.smart.extend(removed.smart);
        let siblings = self.siblings_mut(parent);
        let at = removed.index.min(siblings.len());
        siblings.insert(at, root_id);
        Ok(())
    }

    /// Moves a layer (with its subtree) to `index` among the children of `parent`.
    /// Returns where it was, so the move can be undone.
    pub fn move_layer(
        &mut self,
        id: LayerId,
        parent: Option<LayerId>,
        index: usize,
    ) -> Result<(Option<LayerId>, usize), DocError> {
        let old_parent = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.parent;
        self.check_container(parent)?;
        let mut cur = parent;
        while let Some(c) = cur {
            if c == id {
                return Err(DocError::WouldCycle(id));
            }
            cur = self.layer(c).and_then(|l| l.parent);
        }
        self.revision += 1;
        let old_siblings = self.siblings_mut(old_parent);
        let old_index = old_siblings.iter().position(|&c| c == id).unwrap_or(0);
        old_siblings.remove(old_index);
        if let Some(l) = self.layer_mut(id) {
            l.parent = parent;
        }
        let siblings = self.siblings_mut(parent);
        let at = index.min(siblings.len());
        siblings.insert(at, id);
        Ok((old_parent, old_index))
    }

    /// Copies a layer and everything below it (pixels included) and places the copy directly
    /// above the original. Returns the id of the copy's root.
    pub fn duplicate_layer(&mut self, id: LayerId) -> Result<LayerId, DocError> {
        let parent = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.parent;
        self.revision += 1;
        let new_root = self.copy_subtree(id, parent);
        if let Some(l) = self.layer_mut(new_root) {
            l.name.push_str(" copy");
        }
        // `copy_subtree` appended the copy; move it to just above the original.
        let siblings = self.siblings_mut(parent);
        siblings.retain(|&c| c != new_root);
        let at = siblings
            .iter()
            .position(|&c| c == id)
            .map_or(siblings.len(), |p| p + 1);
        siblings.insert(at, new_root);
        Ok(new_root)
    }

    fn copy_subtree(&mut self, id: LayerId, parent: Option<LayerId>) -> LayerId {
        let piece = self.gather(id).expect("layer exists");
        let children = piece.layer.children.clone();
        let new_id = self.put_piece(&piece, parent);
        for child in children {
            self.copy_subtree(child, Some(new_id));
        }
        new_id
    }

    /// Everything one layer holds (not its children), to be copied somewhere.
    fn gather(&self, id: LayerId) -> Option<Piece> {
        Some(Piece {
            layer: self.layer(id)?.clone(),
            pixels: self.pixels.get(&id).cloned(),
            mask: self.masks.get(&id).cloned(),
            adjustment: self.adjustments.get(&id).cloned(),
            filter: self.filters.get(&id).cloned(),
            fill: self.fills.get(&id).cloned(),
            text: self.text_part(id),
            wrap: self.wraps.get(&id).copied(),
            imageframe: self.imageframes.get(&id).cloned(),
            table: self.tables.get(&id).cloned(),
            vector: self.vectors.get(&id).cloned(),
            smart: self.smart.get(&id).cloned(),
        })
    }

    /// Adds a copy of `piece` as a new layer last in `parent` (no children): its id.
    fn put_piece(&mut self, piece: &Piece, parent: Option<LayerId>) -> LayerId {
        let new_id = LayerId(self.layers.len() as u32);
        let mut copy = piece.layer.clone();
        copy.id = new_id;
        copy.parent = parent;
        copy.children = Vec::new();
        self.layers.push(Some(copy));
        self.siblings_mut(parent).push(new_id);
        if let Some(img) = &piece.pixels {
            self.pixels.insert(new_id, img.clone());
        }
        if let Some(mask) = &piece.mask {
            self.masks.insert(new_id, mask.clone());
        }
        if let Some(adj) = &piece.adjustment {
            self.adjustments.insert(new_id, adj.clone());
        }
        if let Some(f) = &piece.filter {
            self.filters.insert(new_id, *f);
        }
        if let Some(f) = &piece.fill {
            self.fills.insert(new_id, f.clone());
        }
        if let Some((frame, data)) = &piece.text {
            // A copy of a frame is a frame of its own, not another link in the chain.
            let mut frame = frame.clone();
            frame.story = self.next_story;
            frame.seq = 0;
            self.next_story += 1;
            self.stories.insert(frame.story, data.clone());
            self.frames.insert(new_id, frame);
        }
        if let Some(w) = piece.wrap {
            self.wraps.insert(new_id, w);
        }
        if let Some(f) = &piece.imageframe {
            self.imageframes.insert(new_id, f.clone());
        }
        if let Some(t) = &piece.table {
            self.tables.insert(new_id, t.clone());
        }
        if let Some(v) = &piece.vector {
            self.vectors.insert(new_id, v.clone());
        }
        if let Some(o) = &piece.smart {
            self.smart.insert(new_id, o.clone());
        }
        new_id
    }

    /// Copies of the layers `ids` (with everything below them), for pasting into this or
    /// another document. A layer inside another layer of the list comes along with that one only.
    pub fn clip_layers(&self, ids: &[LayerId]) -> Clip {
        let mut clip = Clip::default();
        for &id in ids {
            let mut up = self.layer(id).and_then(|l| l.parent);
            let mut inside = false;
            while let Some(p) = up {
                if ids.contains(&p) {
                    inside = true;
                    break;
                }
                up = self.layer(p).and_then(|l| l.parent);
            }
            if !inside {
                self.clip_node(id, None, &mut clip);
            }
        }
        clip
    }

    fn clip_node(&self, id: LayerId, parent: Option<usize>, clip: &mut Clip) {
        let Some(piece) = self.gather(id) else { return };
        let children = piece.layer.children.clone();
        clip.nodes.push((piece, parent));
        let at = clip.nodes.len() - 1;
        for c in children {
            self.clip_node(c, Some(at), clip);
        }
    }

    /// Adds the layers of `clip` as new layers last in `parent` (which must be a group, or
    /// `None`); returns the new top-level layers.
    pub fn paste_clip(&mut self, clip: &Clip, parent: Option<LayerId>) -> Vec<LayerId> {
        self.revision += 1;
        let mut new_ids: Vec<LayerId> = Vec::new();
        let mut roots = Vec::new();
        for (piece, up) in &clip.nodes {
            let at = match up {
                Some(i) => new_ids.get(*i).copied(),
                None => parent,
            };
            let id = self.put_piece(piece, at);
            if up.is_none() {
                roots.push(id);
            }
            new_ids.push(id);
        }
        roots
    }

    /// All layers, depth first, bottom first.
    pub fn walk(&self) -> Vec<LayerId> {
        let mut out = Vec::new();
        for &root in &self.roots {
            self.walk_from(root, &mut out);
        }
        out
    }

    fn walk_from(&self, id: LayerId, out: &mut Vec<LayerId>) {
        out.push(id);
        if let Some(layer) = self.layer(id) {
            for &c in &layer.children {
                self.walk_from(c, out);
            }
        }
    }

    /// Checks that layers can be put inside `parent` (a group) or at the top (`None`).
    pub fn check_container_pub(&self, parent: Option<LayerId>) -> Result<(), DocError> {
        self.check_container(parent)
    }

    fn check_container(&self, parent: Option<LayerId>) -> Result<(), DocError> {
        match parent {
            None => Ok(()),
            Some(p) => {
                let l = self.layer(p).ok_or(DocError::NoSuchLayer(p))?;
                if l.kind.is_container() {
                    Ok(())
                } else {
                    Err(DocError::NotAContainer(p))
                }
            }
        }
    }

    pub(crate) fn siblings_mut(&mut self, parent: Option<LayerId>) -> &mut Vec<LayerId> {
        match parent {
            None => &mut self.roots,
            // Callers have already validated that the parent exists.
            Some(p) => {
                &mut self.layers[p.0 as usize]
                    .as_mut()
                    .expect("parent validated")
                    .children
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nesting_and_walk_order() {
        let mut d = Document::new(100, 100, 72.0);
        let g = d.add_layer(None, "group", LayerKind::Group).unwrap();
        let a = d.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let b = d.add_layer(Some(g), "b", LayerKind::Vector).unwrap();
        let top = d.add_layer(None, "top", LayerKind::Text).unwrap();
        assert_eq!(d.walk(), vec![g, a, b, top]);
    }

    #[test]
    fn only_groups_hold_children() {
        let mut d = Document::new(10, 10, 72.0);
        let p = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        assert_eq!(
            d.add_layer(Some(p), "x", LayerKind::Pixel),
            Err(DocError::NotAContainer(p))
        );
        assert_eq!(
            d.add_layer(Some(LayerId(99)), "x", LayerKind::Pixel),
            Err(DocError::NoSuchLayer(LayerId(99)))
        );
    }

    #[test]
    fn removing_group_removes_subtree_and_ids_are_not_reused() {
        let mut d = Document::new(10, 10, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let a = d.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let removed = d.remove_layer(g).unwrap();
        assert_eq!(removed.layers.len(), 2);
        assert!(d.layer(g).is_none() && d.layer(a).is_none());
        assert!(d.roots().is_empty());
        let n = d.add_layer(None, "new", LayerKind::Pixel).unwrap();
        assert!(n != g && n != a);
    }

    #[test]
    fn restore_puts_subtree_back_in_place() {
        let mut d = Document::new(10, 10, 72.0);
        let first = d.add_layer(None, "f", LayerKind::Pixel).unwrap();
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let a = d.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let last = d.add_layer(None, "l", LayerKind::Pixel).unwrap();
        d.pixels_mut(a).unwrap().set_pixel(1, 1, [5, 6, 7, 8]);
        let removed = d.remove_layer(g).unwrap();
        assert_eq!(d.roots(), &[first, last]);
        assert!(d.pixels(a).is_none());
        d.restore(removed).unwrap();
        assert_eq!(d.roots(), &[first, g, last]);
        assert_eq!(d.walk(), vec![first, g, a, last]);
        assert_eq!(d.pixels(a).unwrap().pixel(1, 1), [5, 6, 7, 8]);
    }

    #[test]
    fn move_layer_reorders_reparents_and_refuses_cycles() {
        let mut d = Document::new(10, 10, 72.0);
        let a = d.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = d.add_layer(None, "b", LayerKind::Pixel).unwrap();
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = d.add_layer(Some(g), "inner", LayerKind::Group).unwrap();

        assert_eq!(d.move_layer(a, None, 1).unwrap(), (None, 0));
        assert_eq!(d.roots(), &[b, a, g]);
        assert_eq!(d.move_layer(a, Some(g), 0).unwrap(), (None, 1));
        assert_eq!(d.roots(), &[b, g]);
        assert_eq!(d.layer(g).unwrap().children, vec![a, inner]);
        assert_eq!(d.layer(a).unwrap().parent, Some(g));

        assert_eq!(
            d.move_layer(g, Some(inner), 0),
            Err(DocError::WouldCycle(g))
        );
        assert_eq!(d.move_layer(g, Some(g), 0), Err(DocError::WouldCycle(g)));
        assert_eq!(d.move_layer(b, Some(a), 0), Err(DocError::NotAContainer(a)));
    }

    #[test]
    fn duplicate_copies_subtree_and_pixels_above_the_original() {
        let mut d = Document::new(10, 10, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let p = d.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
        let top = d.add_layer(None, "top", LayerKind::Pixel).unwrap();
        d.pixels_mut(p).unwrap().set_pixel(2, 2, [9, 8, 7, 255]);

        let copy = d.duplicate_layer(g).unwrap();
        assert_eq!(d.roots(), &[g, copy, top]);
        assert_eq!(d.layer(copy).unwrap().name, "g copy");
        let copy_child = d.layer(copy).unwrap().children[0];
        assert_ne!(copy_child, p);
        assert_eq!(d.layer(copy_child).unwrap().parent, Some(copy));
        assert_eq!(d.pixels(copy_child).unwrap().pixel(2, 2), [9, 8, 7, 255]);

        // The copy is independent.
        d.pixels_mut(copy_child)
            .unwrap()
            .set_pixel(2, 2, [1, 1, 1, 1]);
        assert_eq!(d.pixels(p).unwrap().pixel(2, 2), [9, 8, 7, 255]);
    }

    #[test]
    fn from_parts_rebuilds_a_document_and_rejects_inconsistent_data() {
        let mut d = Document::new(64, 64, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let a = d.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let dead = d.add_layer(None, "dead", LayerKind::Pixel).unwrap();
        d.remove_layer(dead).unwrap();
        d.pixels_mut(a).unwrap().set_pixel(3, 3, [1, 2, 3, 4]);
        let slots = d.layer_slots().to_vec();
        let build = |pages: Vec<Page>, layers: Vec<Option<Layer>>, roots: Vec<LayerId>| {
            Document::from_parts(72.0, pages, layers, roots, Contents::default())
        };

        let rebuilt = build(d.pages.clone(), slots.clone(), d.roots().to_vec()).unwrap();
        assert_eq!(rebuilt.walk(), vec![g, a]);
        assert!(
            rebuilt.pixels(a).is_some(),
            "pixel layers get an (empty) image"
        );
        assert!(rebuilt.layer(dead).is_none());

        // Damaged inputs are errors, never panics.
        let mut wrong_parent = slots.clone();
        wrong_parent[a.0 as usize].as_mut().unwrap().parent = None;
        assert!(build(d.pages.clone(), wrong_parent, vec![g]).is_err());
        assert!(build(d.pages.clone(), slots.clone(), vec![g, g]).is_err());
        assert!(build(d.pages.clone(), slots.clone(), vec![]).is_err());
        assert!(build(d.pages.clone(), slots.clone(), vec![LayerId(99)]).is_err());
        assert!(build(vec![], slots, vec![g]).is_err());
    }

    #[test]
    fn effect_layers_get_their_settings_back_when_rebuilt() {
        let mut d = Document::new(64, 64, 72.0);
        let adj = d
            .add_adjustment_layer(None, "adj", Adjustment::Invert)
            .unwrap();
        let blur = d
            .add_filter_layer(None, "blur", Filter::GaussianBlur { radius: 3.0 })
            .unwrap();
        // Missing settings fall back to harmless defaults; settings of other layers are dropped.
        let mut c = Contents::default();
        c.filters.insert(blur, Filter::Pixelate { size: 8 });
        c.filters.insert(adj, Filter::Pixelate { size: 8 });
        let r = Document::from_parts(
            72.0,
            d.pages.clone(),
            d.layer_slots().to_vec(),
            d.roots().to_vec(),
            c,
        )
        .unwrap();
        assert_eq!(r.filter(blur), Some(&Filter::Pixelate { size: 8 }));
        assert!(r.filter(adj).is_none());
        assert!(r.adjustment(adj).is_some());
    }

    #[test]
    fn effective_transforms_compose_through_groups_and_bounds_follow() {
        let mut d = Document::new(200, 200, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let p = d.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
        let adj = d
            .add_adjustment_layer(Some(g), "a", crate::Adjustment::Invert)
            .unwrap();
        d.pixels_mut(p)
            .unwrap()
            .fill_rect(10, 20, 30, 40, [1, 2, 3, 255]);

        assert_eq!(d.effective_transform(p), Transform::IDENTITY);
        assert_eq!(
            d.content_rect(p),
            Some(Rect {
                x0: 10.0,
                y0: 20.0,
                x1: 40.0,
                y1: 60.0
            })
        );
        assert_eq!(
            d.content_rect(g),
            d.content_rect(p),
            "a group covers its children"
        );

        d.layer_mut(p).unwrap().transform = Transform::translate(5.0, 0.0);
        d.layer_mut(g).unwrap().transform = Transform::translate(100.0, 7.0);
        d.layer_mut(adj).unwrap().transform = Transform::translate(1.0, 1.0);
        assert_eq!(d.effective_transform(p), Transform::translate(105.0, 7.0));
        assert_eq!(d.effective_transform(g), Transform::translate(100.0, 7.0));
        assert_eq!(
            d.effective_transform(adj),
            Transform::IDENTITY,
            "adjustments never move"
        );
        assert_eq!(
            d.canvas_bounds(p),
            Some(Rect {
                x0: 115.0,
                y0: 27.0,
                x1: 145.0,
                y1: 67.0
            })
        );
        assert_eq!(
            d.canvas_bounds(g),
            Some(Rect {
                x0: 115.0,
                y0: 27.0,
                x1: 145.0,
                y1: 67.0
            })
        );
        assert_eq!(d.content_rect(adj), None);
        assert_eq!(d.effective_transform(LayerId(99)), Transform::IDENTITY);
        let empty = d.add_layer(None, "empty", LayerKind::Pixel).unwrap();
        assert_eq!(d.canvas_bounds(empty), None);
    }

    #[test]
    fn revision_grows_on_every_mutation_path() {
        let mut d = Document::new(10, 10, 72.0);
        let r0 = d.revision();
        let a = d.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let r1 = d.revision();
        assert!(r1 > r0);
        let _ = d.layer(a);
        let _ = d.pixels(a);
        assert_eq!(d.revision(), r1, "reads must not bump the revision");
        d.layer_mut(a).unwrap().opacity = 0.5;
        let r2 = d.revision();
        assert!(r2 > r1);
        d.pixels_mut(a).unwrap().set_pixel(0, 0, [1; 4]);
        let r3 = d.revision();
        assert!(r3 > r2);
        let removed = d.remove_layer(a).unwrap();
        let r4 = d.revision();
        assert!(r4 > r3);
        d.restore(removed).unwrap();
        assert!(d.revision() > r4);
    }

    #[test]
    fn pixel_layers_get_canvas_sized_images() {
        let mut d = Document::new(300, 200, 72.0);
        let p = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let v = d.add_layer(None, "v", LayerKind::Vector).unwrap();
        assert_eq!(
            d.pixels(p).map(|i| (i.width(), i.height())),
            Some((300, 200))
        );
        assert!(d.pixels(v).is_none());
    }
}

#[cfg(test)]
mod clip_tests {
    use super::*;
    use crate::history::{History, PasteLayers};
    use crate::{LayerKind, TextData};

    #[test]
    fn layers_are_copied_into_another_document_with_their_content_and_pasting_can_be_undone() {
        let mut a = Document::new(200, 100, 72.0);
        let group = a.add_layer(None, "Group", LayerKind::Group).unwrap();
        let inner = a.add_layer(Some(group), "Inner", LayerKind::Pixel).unwrap();
        a.pixels_mut(inner)
            .unwrap()
            .fill_rect(0, 0, 10, 10, [9, 8, 7, 255]);
        let text = a.add_layer(None, "Words", LayerKind::Pixel).unwrap();
        a.put_text_part(
            text,
            Some((
                crate::FrameData::default(),
                TextData {
                    text: "hello".into(),
                    ..TextData::default()
                },
            )),
        )
        .unwrap();
        // Selecting a group and a layer inside it copies the group once.
        let clip = a.clip_layers(&[group, inner, text]);
        assert_eq!(clip.top_level(), 2);

        let mut b = Document::new(50, 50, 72.0);
        b.add_layer(None, "Own", LayerKind::Pixel).unwrap();
        let mut h = History::new();
        let paste = PasteLayers::new(clip, None);
        h.execute(Box::new(paste), &mut b).unwrap();
        assert_eq!(b.roots().len(), 3);
        let g = b.roots()[1];
        assert_eq!(b.layer(g).unwrap().name, "Group");
        let child = b.layer(g).unwrap().children[0];
        assert_eq!(b.pixels(child).unwrap().pixel(1, 1), [9, 8, 7, 255]);
        assert_eq!(b.text(b.roots()[2]).unwrap().text, "hello");
        // The original is untouched, and a second paste gives separate layers.
        assert_eq!(a.roots().len(), 2);
        h.undo(&mut b).unwrap();
        assert_eq!(b.roots().len(), 1);
        h.redo(&mut b).unwrap();
        assert_eq!(b.roots().len(), 3);
        assert_eq!(
            b.pixels(b.layer(b.roots()[1]).unwrap().children[0])
                .unwrap()
                .pixel(1, 1),
            [9, 8, 7, 255]
        );
    }
}
