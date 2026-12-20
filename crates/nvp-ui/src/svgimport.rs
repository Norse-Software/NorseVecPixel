//! Builds the layers of an imported SVG (`nvp_io::svg_shapes::SvgShapes`): shapes as vector
//! layers, groups with their opacity, blend mode, layer mask, live blur or drop-shadow effect,
//! pattern fills as fill layers and rasterised elements as pixel layers.
//!
//! Shared by File > Open and the agent command `layer_add_svg`. Every command is applied as it is
//! made and kept in `Built::done`, so the caller can record them as one undo step (or throw them
//! away); on an error everything done so far is taken back.

use nvp_core::{
    AddFillLayer, AddFilterLayer, AddLayer, Command, FillData, Filter, LayerEffects, LayerId,
    LayerKind, LayerMask, PlaceImage, SetBlendMode, SetEffects, SetMask, SetOpacity, SetTransform,
    TILE_SIZE, Transform,
};
use nvp_io::svg_shapes::{
    SvgAnchor, SvgGroup, SvgInstance, SvgItem, SvgMask, SvgShapes, SvgSymbol, SvgText, SvgTextChunk,
};

use crate::app::Ui;

/// Where the drawing goes: scaled by `k` about its top-left corner, then moved by (`dx`, `dy`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Place {
    pub dx: f32,
    pub dy: f32,
    pub k: f32,
}

impl Place {
    pub const HERE: Place = Place {
        dx: 0.0,
        dy: 0.0,
        k: 1.0,
    };

    pub fn transform(self) -> Transform {
        Transform::scale_about(self.k, self.k, (0.0, 0.0))
            .then(Transform::translate(self.dx, self.dy))
    }
}

impl Place {
    /// The placement as the key a shape drawn ahead was drawn for (`SvgDrawn::place`).
    fn key(self) -> [f32; 3] {
        [self.k, self.dx, self.dy]
    }

    /// Where a drawing of `size` read at scale `k` goes on a canvas of `canvas` pixels:
    /// scaled by `k` and centred (File > Place, drops, pasted files).
    pub(crate) fn centred(size: (u32, u32), k: f32, canvas: (u32, u32)) -> Place {
        let (w, h) = (size.0 as f32, size.1 as f32);
        Place {
            dx: (canvas.0 as f32 - w * k) / 2.0,
            dy: (canvas.1 as f32 - h * k) / 2.0,
            k,
        }
    }
}

/// The window of shape space a new shape layer's picture is drawn in on a canvas of `canvas`
/// pixels (the canvas and a margin; as `Ui::api_new_shape` draws it).
fn shape_clip(canvas: (u32, u32)) -> (i32, i32, i32, i32) {
    let m = crate::vectorui::CLIP_MARGIN;
    (-m, -m, canvas.0 as i32 + m, canvas.1 as i32 + m)
}

/// Draws the pictures of the shapes of `found` for `place` on a canvas of `canvas` pixels ahead
/// of [`Ui::build_svg`], so building only adds the layers. Needs nothing of the program, so it
/// runs on the worker that read the file (`app::load_for_place`), on several threads. The same
/// drawing the builder would make: [`Ui::build_svg`] uses a picture only while the placement
/// and the canvas are the ones it was drawn for. Left out: letter outlines of texts (only used
/// when a font is missing) and the copies of a symbol use that will become an instance.
pub(crate) fn predraw_svg(found: &mut SvgShapes, place: Place, canvas: (u32, u32)) {
    let clip = shape_clip(canvas);
    let mut jobs: Vec<(&mut nvp_io::svg_shapes::SvgShape, Place)> = Vec::new();
    let sizes: Vec<(f32, f32)> = found.symbols.iter().map(|d| d.size).collect();
    collect_shapes(&mut found.items, place, canvas, &sizes, &mut jobs);
    for def in &mut found.symbols {
        collect_shapes(&mut def.items, Place::HERE, canvas, &sizes, &mut jobs);
    }
    let drawn = nvp_raster::par::par_collect(jobs.len(), |i| {
        let (shape, at) = &jobs[i];
        Ui::render_shape(&shape.data.transformed(at.transform()), Some(clip)).ok()
    });
    for ((shape, at), d) in jobs.into_iter().zip(drawn) {
        shape.drawn = d.map(|(data, pixels)| {
            Box::new(nvp_io::svg_shapes::SvgDrawn {
                place: at.key(),
                clip,
                data,
                pixels,
            })
        });
    }
}

/// The shapes `Ui::build_items` would draw for `items`, with their placement.
fn collect_shapes<'a>(
    items: &'a mut [SvgItem],
    place: Place,
    canvas: (u32, u32),
    symbol_sizes: &[(f32, f32)],
    out: &mut Vec<(&'a mut nvp_io::svg_shapes::SvgShape, Place)>,
) {
    for item in items {
        match item {
            SvgItem::Shape(s) => out.push((s, place)),
            SvgItem::Group(g) => collect_shapes(&mut g.children, place, canvas, symbol_sizes, out),
            SvgItem::Instance(i) => {
                // The copies are only built when no symbol can be made (`Ui::svg_symbol`).
                let fits = symbol_sizes.get(i.symbol).is_some_and(|&(w, h)| {
                    w <= canvas.0 as f32 + SHAPE_MARGIN && h <= canvas.1 as f32 + SHAPE_MARGIN
                });
                let at = instance_transform(i.to_page).then(place.transform());
                let usable = at.params().iter().all(|v| v.is_finite()) && at.inverse().is_some();
                if !(fits && usable) {
                    collect_shapes(&mut i.copies, place, canvas, symbol_sizes, out);
                }
            }
            SvgItem::Picture(_) | SvgItem::Fill { .. } | SvgItem::Text(_) => {}
        }
    }
}

/// The transform of a symbol use from its `to_page` numbers.
fn instance_transform(m: [f32; 6]) -> Transform {
    Transform {
        a: m[0],
        b: m[1],
        c: m[2],
        d: m[3],
        tx: m[4],
        ty: m[5],
    }
}

/// The result of building: the commands (already applied), what was made and what to tell.
#[derive(Default)]
pub(crate) struct Built {
    pub done: Vec<Box<dyn Command>>,
    /// The layers made directly under the parent.
    pub top: Vec<LayerId>,
    pub notes: Vec<String>,
    /// The drawing's symbols: still to be made, made (the program's symbol id) or not possible.
    symbols: Vec<SymbolSlot>,
    /// Where the drawing goes (symbol masters are put there).
    root: Option<LayerId>,
    /// Shape layers by SVG element id; `None` when several shapes had that id.
    shape_ids: std::collections::HashMap<String, Option<LayerId>>,
    /// Building a symbol's master (its shapes are not offered to texts on a path).
    in_master: bool,
}

enum SymbolSlot {
    Todo(SvgSymbol),
    Made(u32),
    Failed,
}

/// The margin round the canvas a shape layer's picture is drawn in (`vectorui::CLIP_MARGIN`).
const SHAPE_MARGIN: f32 = 256.0;

impl Ui {
    /// Makes the layers of `found` under `parent`.
    pub(crate) fn build_svg(
        &mut self,
        found: SvgShapes,
        parent: Option<LayerId>,
        place: Place,
    ) -> Result<Built, String> {
        let mut built = Built {
            notes: found.notes,
            symbols: found.symbols.into_iter().map(SymbolSlot::Todo).collect(),
            root: parent,
            ..Built::default()
        };
        let mut top = Vec::new();
        let r = self.build_items(found.items, parent, place, &mut built, &mut top);
        match r {
            Ok(()) => {
                built.top = top;
                Ok(built)
            }
            Err(e) => {
                for c in built.done.iter_mut().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                Err(e)
            }
        }
    }

    /// A new shape layer from a shape drawn ahead ([`predraw_svg`]): applied, not recorded,
    /// exactly as `Ui::api_new_shape` makes it from the shape.
    fn add_drawn_shape(
        &mut self,
        name: &str,
        parent: Option<LayerId>,
        data: nvp_core::VectorData,
        pixels: nvp_core::TiledImage,
    ) -> Result<(nvp_core::AddVectorLayer, LayerId), String> {
        let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
        let mut cmd = nvp_core::AddVectorLayer::new(name, parent, data, pixels, t);
        cmd.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let id = cmd.id().ok_or("the layer was not made")?;
        Ok((cmd, id))
    }

    fn svg_run<C: Command + 'static>(&mut self, mut c: C) -> Result<C, String> {
        c.apply(&mut self.doc).map_err(|e| e.to_string())?;
        Ok(c)
    }

    fn build_items(
        &mut self,
        items: Vec<SvgItem>,
        parent: Option<LayerId>,
        place: Place,
        built: &mut Built,
        made: &mut Vec<LayerId>,
    ) -> Result<(), String> {
        for item in items {
            match item {
                SvgItem::Shape(s) => {
                    let shaped = match s.drawn {
                        // Drawn ahead on the worker for this placement and canvas.
                        Some(d)
                            if d.place == place.key()
                                && d.clip == shape_clip(self.doc.canvas_size()) =>
                        {
                            self.add_drawn_shape(&s.name, parent, d.data, d.pixels)
                        }
                        _ => self.api_new_shape(
                            &s.name,
                            parent,
                            s.data.transformed(place.transform()),
                        ),
                    };
                    match shaped {
                        Ok((cmd, id)) => {
                            built.done.push(Box::new(cmd));
                            made.push(id);
                            if !s.id.is_empty() && !built.in_master {
                                built
                                    .shape_ids
                                    .entry(s.id.clone())
                                    .and_modify(|e| *e = None)
                                    .or_insert(Some(id));
                            }
                            self.svg_look(built, id, s.opacity, s.blend)?;
                        }
                        Err(e) => built
                            .notes
                            .push(format!("The shape '{}' could not be drawn: {e}", s.name)),
                    }
                }
                SvgItem::Picture(p) => {
                    let cmd = PlaceImage::new(&p.name, parent, (p.w, p.h), p.rgba);
                    let cmd = self.svg_run(cmd)?;
                    let Some(id) = cmd.id() else {
                        return Err("a picture layer was not made".into());
                    };
                    built.done.push(Box::new(cmd));
                    let at = match p.to_page {
                        // A picture at its own resolution (PDF import): placed by its matrix.
                        Some(c) => Transform {
                            a: c[0],
                            b: c[1],
                            c: c[2],
                            d: c[3],
                            tx: c[4],
                            ty: c[5],
                        },
                        None => Transform::translate(p.x as f32, p.y as f32),
                    }
                    .then(place.transform());
                    let t = self.svg_run(SetTransform::new(id, at))?;
                    built.done.push(Box::new(t));
                    made.push(id);
                    self.svg_look(built, id, 1.0, p.blend)?;
                }
                SvgItem::Fill { name, fill } => {
                    let cmd =
                        self.svg_run(AddFillLayer::new(parent, name, placed_fill(fill, place)))?;
                    if let Some(id) = cmd.result() {
                        made.push(id);
                    }
                    built.done.push(Box::new(cmd));
                }
                SvgItem::Group(g) => self.build_group(g, parent, place, built, made)?,
                SvgItem::Text(t) => self.build_text(t, parent, place, built, made)?,
                SvgItem::Instance(i) => self.build_instance(i, parent, place, built, made)?,
            }
        }
        Ok(())
    }

    /// The program's symbol for symbol `index` of the drawing, made the first time it is
    /// asked for: a hidden master group (at the drawing's top level) holding the content in the
    /// symbol's own coordinates. `None` = build the instance as copies (the content would not
    /// fit the picture a shape layer is drawn in).
    fn svg_symbol(&mut self, index: usize, built: &mut Built) -> Result<Option<u32>, String> {
        let slot = match built.symbols.get_mut(index) {
            Some(s) => std::mem::replace(s, SymbolSlot::Failed),
            None => return Ok(None),
        };
        let def = match slot {
            SymbolSlot::Made(id) => {
                built.symbols[index] = SymbolSlot::Made(id);
                return Ok(Some(id));
            }
            SymbolSlot::Failed => return Ok(None),
            SymbolSlot::Todo(def) => def,
        };
        let (cw, ch) = self.doc.canvas_size();
        if def.size.0 > cw as f32 + SHAPE_MARGIN || def.size.1 > ch as f32 + SHAPE_MARGIN {
            built.notes.push(format!(
                "The symbol '{}' is larger than the page, so its uses were imported as copies.",
                def.name
            ));
            return Ok(None);
        }
        let cmd = self.svg_run(AddLayer::new(
            built.root,
            format!("{} (symbol)", def.name),
            LayerKind::Group,
        ))?;
        let Some(master) = cmd.id() else {
            return Err("a symbol master was not made".into());
        };
        built.done.push(Box::new(cmd));
        let was = std::mem::replace(&mut built.in_master, true);
        let mut inner = Vec::new();
        let r = self.build_items(def.items, Some(master), Place::HERE, built, &mut inner);
        built.in_master = was;
        r?;
        let cmd = self.svg_run(nvp_core::AdoptSymbol::new(master, &def.name))?;
        let Some(id) = cmd.result() else {
            return Err("a symbol was not made".into());
        };
        built.done.push(Box::new(cmd));
        built.symbols[index] = SymbolSlot::Made(id);
        Ok(Some(id))
    }

    /// One use of a symbol: an instance of the program's symbol, or its copies when no symbol
    /// could be made.
    fn build_instance(
        &mut self,
        inst: SvgInstance,
        parent: Option<LayerId>,
        place: Place,
        built: &mut Built,
        made: &mut Vec<LayerId>,
    ) -> Result<(), String> {
        let at = instance_transform(inst.to_page).then(place.transform());
        let usable = at.params().iter().all(|v| v.is_finite()) && at.inverse().is_some();
        let symbol = if usable {
            self.svg_symbol(inst.symbol, built)?
        } else {
            None
        };
        let Some(symbol) = symbol else {
            return self.build_items(inst.copies, parent, place, built, made);
        };
        let cmd = self.svg_run(nvp_core::PlaceInstance::new(symbol, at).in_parent(parent))?;
        let Some(id) = cmd.instance() else {
            return Err("a symbol instance was not made".into());
        };
        built.done.push(Box::new(cmd));
        made.push(id);
        if self.doc.layer(id).is_some_and(|l| l.name != inst.name) {
            let c = self.svg_run(nvp_core::RenameLayer::new(id, inst.name.clone()))?;
            built.done.push(Box::new(c));
        }
        self.svg_look(built, id, inst.opacity, inst.blend)
    }

    /// Links a text on a path to the shape layer `shape` it follows in the SVG, when the shape's
    /// outline lies where the text's own copy of the path does (the text then follows the shape
    /// when it is edited). Only for open paths of texts that are neither scaled nor turned: the
    /// program lets a text run on round a closed shape, SVG does not. False = left as it was.
    fn link_path_text(
        &self,
        shape: LayerId,
        data: &mut nvp_core::TextData,
        img: &mut nvp_core::TiledImage,
        at: &mut Transform,
    ) -> bool {
        let Some(spec) = data.path.clone() else {
            return false;
        };
        let [a, b, c, d, ..] = at.params();
        if (a - 1.0).abs() > 1e-4 || (d - 1.0).abs() > 1e-4 || b.abs() > 1e-4 || c.abs() > 1e-4 {
            return false;
        }
        let Some((mut linked, t)) = self.path_for(shape, data, Some(&spec)) else {
            return false;
        };
        if linked.closed || !linked.sanitize() {
            return false;
        }
        // On the canvas a point p of the path is at `layer transform (p) + padding` in both.
        let canvas = |t: &Transform, p: (f32, f32)| t.apply(p);
        let ends = |s: &nvp_core::TextPathSpec, t: &Transform| {
            let first = s.points.first().copied().unwrap_or_default();
            let last = s.points.last().copied().unwrap_or_default();
            (canvas(t, first), canvas(t, last))
        };
        let length = |s: &nvp_core::TextPathSpec| -> f32 {
            s.points
                .windows(2)
                .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                .sum()
        };
        let (mine, theirs) = (ends(&spec, at), ends(&linked, &t));
        let close = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).hypot(p.1 - q.1) < 0.5;
        let (l0, l1) = (length(&spec), length(&linked));
        if !close(mine.0, theirs.0) || !close(mine.1, theirs.1) || (l0 - l1).abs() > 0.01 * l0 {
            return false;
        }
        let Some(lib) = self.fonts.get() else {
            return false;
        };
        let mut next = data.clone();
        next.path = Some(linked);
        let frame = nvp_core::FrameData::default();
        let Ok(r) = nvp_text::render_in(lib, &next, Some(&frame)) else {
            return false;
        };
        let mut pic = nvp_core::TiledImage::new(r.width, r.height);
        pic.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        *data = next;
        *img = pic;
        *at = t;
        true
    }

    fn build_group(
        &mut self,
        g: SvgGroup,
        parent: Option<LayerId>,
        place: Place,
        built: &mut Built,
        made: &mut Vec<LayerId>,
    ) -> Result<(), String> {
        let cmd = self.svg_run(AddLayer::new(parent, &g.name, LayerKind::Group))?;
        let Some(gid) = cmd.id() else {
            return Err("a group was not made".into());
        };
        built.done.push(Box::new(cmd));
        made.push(gid);
        let mut inner = Vec::new();
        self.build_items(g.children, Some(gid), place, built, &mut inner)?;
        if let Some(m) = &g.mask {
            let mask = self.svg_layer_mask(m, place);
            let c = self.svg_run(SetMask::new("SVG clip", gid, Some(mask)))?;
            built.done.push(Box::new(c));
        }
        if let Some(sigma) = g.blur {
            let radius = (sigma * place.k).clamp(0.0, 100.0);
            let c = self.svg_run(AddFilterLayer::new(
                Some(gid),
                "Blur",
                Filter::GaussianBlur { radius },
            ))?;
            built.done.push(Box::new(c));
        }
        if let Some(s) = g.shadow {
            let (opacity, size) = (
                s.opacity.clamp(0.0, 1.0),
                (s.size * place.k).clamp(0.0, 100.0),
            );
            let fx = if s.dx == 0.0 && s.dy == 0.0 {
                // No offset: a glow.
                LayerEffects {
                    outer_glow: Some(nvp_core::OuterGlow {
                        color: s.color,
                        opacity,
                        size,
                        spread: 0.0,
                    }),
                    ..LayerEffects::default()
                }
            } else {
                LayerEffects {
                    drop_shadow: Some(Filter::DropShadow {
                        color: s.color,
                        opacity,
                        size,
                        spread: 0.0,
                        dx: (s.dx * place.k).clamp(-200.0, 200.0),
                        dy: (s.dy * place.k).clamp(-200.0, 200.0),
                    }),
                    ..LayerEffects::default()
                }
            };
            let c = self.svg_run(SetEffects::new(gid, Some(fx)))?;
            built.done.push(Box::new(c));
        }
        if let Some(color) = g.overlay {
            let fx = LayerEffects {
                color_overlay: Some(Filter::ColorOverlay {
                    color,
                    opacity: 1.0,
                }),
                ..LayerEffects::default()
            };
            let c = self.svg_run(SetEffects::new(gid, Some(fx)))?;
            built.done.push(Box::new(c));
        }
        self.svg_look(built, gid, g.opacity, g.blend)
    }

    /// Makes text layers of an SVG `<text>` (a group when it has several chunks), or its glyph
    /// outlines when a font it asks for is not installed or the fonts are not loaded yet.
    fn build_text(
        &mut self,
        t: SvgText,
        parent: Option<LayerId>,
        place: Place,
        built: &mut Built,
        made: &mut Vec<LayerId>,
    ) -> Result<(), String> {
        let to_page = Transform {
            a: t.to_page[0],
            b: t.to_page[1],
            c: t.to_page[2],
            d: t.to_page[3],
            tx: t.to_page[4],
            ty: t.to_page[5],
        }
        .then(place.transform());
        let fonts = self.fonts.clone();
        let refs: Vec<Option<String>> = t.chunks.iter().map(|c| c.path_ref.clone()).collect();
        let planned: Result<Vec<_>, String> = match fonts.get() {
            None => Err("the fonts were still being loaded".into()),
            Some(lib) => t
                .chunks
                .into_iter()
                .map(|c| text_layer_of(lib, c, to_page))
                .collect(),
        };
        let planned = match planned {
            Ok(p) => p,
            Err(why) => {
                built.notes.push(format!(
                    "The text '{}' was imported as letter outlines: {why}.",
                    t.name
                ));
                if t.outlines.len() > 1 {
                    return self.build_group(
                        SvgGroup {
                            name: t.name,
                            opacity: 1.0,
                            blend: nvp_core::BlendMode::Normal,
                            mask: None,
                            blur: None,
                            shadow: None,
                            overlay: None,
                            children: t.outlines,
                        },
                        parent,
                        place,
                        built,
                        made,
                    );
                }
                return self.build_items(t.outlines, parent, place, built, made);
            }
        };
        let (into, list) = if planned.len() > 1 {
            let cmd = self.svg_run(AddLayer::new(parent, &t.name, LayerKind::Group))?;
            let Some(gid) = cmd.id() else {
                return Err("a group was not made".into());
            };
            built.done.push(Box::new(cmd));
            made.push(gid);
            (Some(gid), None)
        } else {
            (parent, Some(()))
        };
        for (i, (mut data, mut img, mut at)) in planned.into_iter().enumerate() {
            if let Some(Some(r)) = refs.get(i)
                && data.path.is_some()
                && !built.in_master
            {
                match built.shape_ids.get(r) {
                    Some(Some(shape)) => {
                        if !self.link_path_text(*shape, &mut data, &mut img, &mut at) {
                            built.notes.push(format!(
                                "The text '{}' follows its path but was not linked to the shape \
                                 layer (the text is turned or scaled, or the path is closed).",
                                t.name
                            ));
                        }
                    }
                    Some(None) => {}
                    // The path is not drawn, or comes later in the file.
                    None => {}
                }
            }
            let name = if list.is_some() {
                t.name.clone()
            } else {
                let words: String = data.text.chars().take(30).collect();
                if words.trim().is_empty() {
                    format!("{} {}", t.name, i + 1)
                } else {
                    words
                }
            };
            let cmd = self.svg_run(
                nvp_core::AddTextLayer::new(name, into, data, img)
                    .frame(nvp_core::FrameData::default())
                    .at(at),
            )?;
            let id = cmd.id();
            built.done.push(Box::new(cmd));
            if list.is_some()
                && let Some(id) = id
            {
                made.push(id);
            }
        }
        Ok(())
    }

    fn svg_look(
        &mut self,
        built: &mut Built,
        id: LayerId,
        opacity: f32,
        blend: nvp_core::BlendMode,
    ) -> Result<(), String> {
        if opacity < 0.999 {
            let c = self.svg_run(SetOpacity::new(id, opacity.clamp(0.0, 1.0)))?;
            built.done.push(Box::new(c));
        }
        if blend != nvp_core::BlendMode::Normal {
            let c = self.svg_run(SetBlendMode::new(id, blend))?;
            built.done.push(Box::new(c));
        }
        Ok(())
    }

    /// The mask on the canvas of this document, with the drawing placed as `place` says (nearest
    /// pixel when scaled). Everything outside the mask's rectangle is hidden.
    fn svg_layer_mask(&self, m: &SvgMask, place: Place) -> LayerMask {
        let (cw, ch) = self.doc.canvas_size();
        let mut mask = LayerMask::hide_all(cw, ch);
        // Mask pixels are page pixels times `m.scale`; one canvas pixel covers `k / m.scale` of
        // them, so a mask made at the placement scale is read one to one.
        let k = (place.k / m.scale.max(1e-4)).max(1e-4);
        let x0 = ((m.x as f32 * k + place.dx).floor() as i64).clamp(0, i64::from(cw));
        let y0 = ((m.y as f32 * k + place.dy).floor() as i64).clamp(0, i64::from(ch));
        let x1 = (((m.x + m.w as i32) as f32 * k + place.dx).ceil() as i64).clamp(0, i64::from(cw));
        let y1 = (((m.y + m.h as i32) as f32 * k + place.dy).ceil() as i64).clamp(0, i64::from(ch));
        if x1 <= x0 || y1 <= y0 {
            return mask;
        }
        let ts = i64::from(TILE_SIZE);
        for ty in (y0 / ts)..=((y1 - 1) / ts) {
            for tx in (x0 / ts)..=((x1 - 1) / ts) {
                let tile = mask.tile_for_edit((tx as u32, ty as u32));
                let (ya, yb) = (y0.max(ty * ts), y1.min((ty + 1) * ts));
                let (xa, xb) = (x0.max(tx * ts), x1.min((tx + 1) * ts));
                for y in ya..yb {
                    let sy = ((y as f32 + 0.5 - place.dy) / k).floor() as i64 - i64::from(m.y);
                    if sy < 0 || sy >= i64::from(m.h) {
                        continue;
                    }
                    for x in xa..xb {
                        let sx = ((x as f32 + 0.5 - place.dx) / k).floor() as i64 - i64::from(m.x);
                        if sx < 0 || sx >= i64::from(m.w) {
                            continue;
                        }
                        let v = m.data[(sy as usize) * m.w as usize + sx as usize];
                        tile[((y - ty * ts) * ts + (x - tx * ts)) as usize] = v;
                    }
                }
            }
        }
        mask
    }
}

/// A pattern fill moved and scaled with the drawing.
/// The first of `wanted` that can be drawn: an installed family (any letter case, given back in
/// the library's spelling) or a generic name.
fn installed_family(lib: &nvp_text::FontLibrary, wanted: &[String]) -> Option<String> {
    for w in wanted {
        if matches!(
            w.as_str(),
            "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy"
        ) {
            return Some(w.clone());
        }
        if let Some(f) = lib.families().iter().find(|f| f.eq_ignore_ascii_case(w)) {
            return Some(f.clone());
        }
        // Names written without spaces or with other separators (a PDF's `DejaVuSans` for
        // the family "DejaVu Sans").
        let key = family_key(w);
        if !key.is_empty()
            && let Some(f) = lib.families().iter().find(|f| family_key(f) == key)
        {
            return Some(f.clone());
        }
    }
    None
}

/// A family name with letter case, spaces, hyphens and underscores taken out.
fn family_key(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The text, its picture and the layer transform for one chunk of an SVG text, or why it cannot
/// be one (a font that is not installed).
fn text_layer_of(
    lib: &nvp_text::FontLibrary,
    c: SvgTextChunk,
    to_page: Transform,
) -> Result<(nvp_core::TextData, nvp_core::TiledImage, Transform), String> {
    let mut data = c.data;
    let missing = |list: &[String]| {
        format!(
            "the font {} is not installed",
            list.first().map_or("?", String::as_str)
        )
    };
    let base = c.families.first().cloned().unwrap_or_default();
    data.family = installed_family(lib, &base).ok_or_else(|| missing(&base))?;
    for (span, list) in data.spans.iter_mut().zip(c.families.iter().skip(1)) {
        if span.style.family.is_some() {
            let f = installed_family(lib, list).ok_or_else(|| missing(list))?;
            span.style.family = (f != data.family).then_some(f);
        }
    }
    data.sanitize();
    let frame = nvp_core::FrameData::default();
    let r = nvp_text::render_in(lib, &data, Some(&frame))
        .map_err(|e| format!("the text cannot be drawn ({e})"))?;
    let runs = nvp_text::text_runs(lib, &data, &[], 0)
        .map_err(|e| format!("the text cannot be laid out ({e})"))?;
    let lay = nvp_text::text_layout(lib, &data).ok_or("the text cannot be laid out")?;
    let pad = nvp_text::padding(&data) as f32;
    let baseline = runs.glyphs.first().map_or(data.size, |g| g.y - pad);
    let start = lay.caret_rect(lay.at_index(0), 1.0).x0;
    let end = lay.caret_rect(lay.at_index(data.text.len()), 1.0).x0;
    let advance = (end - start).abs();
    let ax = start
        + match c.anchor {
            SvgAnchor::Start => 0.0,
            SvgAnchor::Middle => advance / 2.0,
            SvgAnchor::End => advance,
        };
    // A text on a path is placed by its box origin (`c.at`); the path places the letters.
    let (ax, baseline) = if data.path.is_some() {
        (0.0, 0.0)
    } else {
        (ax, baseline)
    };
    let k = if c.scale.is_finite() && c.scale > 0.0 {
        c.scale
    } else {
        1.0
    };
    let at = Transform::translate(-pad - ax, -pad - baseline)
        .then(Transform::scale_about(1.0 / k, 1.0 / k, (0.0, 0.0)))
        .then(Transform::translate(c.at.0, c.at.1))
        .then(to_page);
    if !at.params().iter().all(|v| v.is_finite()) || at.inverse().is_none() {
        return Err("its place on the page is not usable".into());
    }
    let mut img = nvp_core::TiledImage::new(r.width, r.height);
    img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
    Ok((data, img, at))
}

fn placed_fill(fill: FillData, place: Place) -> FillData {
    match fill {
        FillData::Pattern {
            source,
            scale,
            angle,
            offset,
        } => FillData::Pattern {
            source,
            scale: scale * place.k,
            angle,
            offset: [
                offset[0] * place.k + place.dx,
                offset[1] * place.k + place.dy,
            ],
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::Document;
    use nvp_io::svg_shapes::SvgStats;

    fn fresh() -> Ui {
        let mut ui = Ui::new();
        ui.saved_revision = ui.doc.revision();
        ui
    }

    /// Opens `text` through File > Open and compares the result with resvg's own render of the
    /// same file. Returns the share of pixels (0..1) that differ by more than `threshold` codes
    /// (on the page over white), and what the import made.
    fn compare(name: &str, text: &str, threshold: i32) -> (f32, SvgStats, Ui) {
        compare_in(fresh(), name, text, threshold)
    }

    /// A Ui with the bundled test font (DejaVu Sans) as its only font.
    fn with_fonts() -> Ui {
        let mut ui = fresh();
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        ui.set_fonts(lib);
        ui
    }

    fn compare_in(mut ui: Ui, name: &str, text: &str, threshold: i32) -> (f32, SvgStats, Ui) {
        let path =
            std::env::temp_dir().join(format!("nvp-svgimport-{}-{name}.svg", std::process::id()));
        std::fs::write(&path, text).expect("write");
        let found = nvp_io::svg_shapes::import_shapes(&path).expect("import");
        let stats = found.stats();
        ui.open_any(&path).expect("open");
        let reference = nvp_io::svg::rasterize(&path, None).expect("reference");
        std::fs::remove_file(&path).ok();
        let (w, h) = ui.doc.canvas_size();
        assert_eq!((w, h), (reference.width, reference.height));
        let composite = nvp_raster::composite_document(&ui.doc);
        if let Some(dir) = std::env::var_os("NVP_SVG_DUMP") {
            let dir = std::path::Path::new(&dir);
            let mut rgba = Vec::new();
            for p in &composite {
                for c in 0..3 {
                    let v = nvp_color::linear_to_srgb(p[c]) * 255.0;
                    rgba.push((v * p[3] + 255.0 * (1.0 - p[3])).round() as u8);
                }
                rgba.push(255);
            }
            for (what, data) in [("mine", rgba), ("resvg", reference.data.clone())] {
                let img = nvp_io::Rgba8Image {
                    width: w,
                    height: h,
                    data,
                    source_profile: None,
                };
                if let Ok(png) = nvp_io::encode_png(&img) {
                    let _ = std::fs::write(dir.join(format!("{name}-{what}.png")), png);
                }
            }
        }
        let mut bad = 0usize;
        let mut total = 0usize;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = composite[y * w as usize + x];
                let i = (y * w as usize + x) * 4;
                let a = f32::from(reference.data[i + 3]) / 255.0;
                let mut worst = 0;
                for c in 0..3 {
                    // Both over white in encoded values, so partly clear pixels compare fairly.
                    let straight = nvp_color::linear_to_srgb(p[c]) * 255.0;
                    let got = (straight * p[3] + 255.0 * (1.0 - p[3])).round() as i32;
                    let want =
                        (f32::from(reference.data[i + c]) * a + 255.0 * (1.0 - a)).round() as i32;
                    worst = worst.max((got - want).abs());
                }
                total += 1;
                if worst > threshold {
                    bad += 1;
                }
            }
        }
        (bad as f32 / total as f32, stats, ui)
    }

    fn text_layers(ui: &Ui) -> Vec<LayerId> {
        ui.doc
            .walk()
            .into_iter()
            .filter(|&id| ui.doc.text(id).is_some())
            .collect()
    }

    /// Whether resvg (system fonts) can draw DejaVu Sans, which the comparisons need.
    fn system_has_dejavu() -> bool {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><text x="2" y="30" font-family="DejaVu Sans" font-size="30">H</text></svg>"#;
        let path =
            std::env::temp_dir().join(format!("nvp-svgimport-dv-{}.svg", std::process::id()));
        std::fs::write(&path, svg).expect("write");
        let ok =
            nvp_io::svg::rasterize(&path, None).is_ok_and(|i| i.data.chunks(4).any(|p| p[3] > 0));
        std::fs::remove_file(&path).ok();
        ok
    }

    #[test]
    fn svg_text_becomes_editable_text_layers_where_resvg_draws_it() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="160">
          <rect width="320" height="160" fill="#ffffff"/>
          <text x="160" y="50" font-family="DejaVu Sans" font-size="28" fill="#c81e1e" text-anchor="middle">Hello <tspan fill="#1e32c8">world</tspan></text>
          <g transform="translate(300 110) rotate(-6)"><text font-family="'DejaVu Sans'" font-size="2" text-anchor="end" transform="scale(10)">Turned</text></g>
          <text x="20" y="145" font-family="NoSuchFont, 'DejaVu Sans', sans-serif" font-size="16"><tspan x="20" y="135">First</tspan><tspan x="20" y="152">Second</tspan></text>
        </svg>"##;
        // Letter edges differ by up to about a hundred levels: the program mixes the
        // anti-aliased edges in linear light (thinner dark letters on white), resvg in encoded
        // values. A letter out of place differs by far more (ink against paper).
        let (bad, stats, ui) = compare_in(with_fonts(), "text", svg, 110);
        assert_eq!(stats.texts, 3, "{:?}", ui.import_notes);
        let ids = text_layers(&ui);
        assert_eq!(ids.len(), 4, "one layer per line: {:?}", ui.import_notes);
        let first = ui.doc.text(ids[0]).unwrap();
        assert_eq!(first.text, "Hello world");
        assert_eq!(first.family, "DejaVu Sans");
        assert_eq!(first.spans.len(), 1);
        assert_eq!(first.spans[0].style.color, Some([30, 50, 200, 255]));
        let words: Vec<String> = ids
            .iter()
            .map(|&i| ui.doc.text(i).unwrap().text.clone())
            .collect();
        assert_eq!(words, ["Hello world", "Turned", "First", "Second"]);
        // The two-line text is a group named by its words.
        let parent = ui.doc.layer(ids[2]).and_then(|l| l.parent);
        assert!(parent.is_some(), "the lines of one text sit in a group");
        if system_has_dejavu() {
            assert!(bad < 0.01, "{bad} of the pixels differ from resvg");
        }
    }

    #[test]
    fn text_with_a_missing_font_or_without_fonts_is_imported_as_outlines() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60">
          <text x="10" y="40" font-family="NoSuchFontAtAll" font-size="28">Hi</text></svg>"##;
        let path =
            std::env::temp_dir().join(format!("nvp-svgimport-{}-nofont.svg", std::process::id()));
        std::fs::write(&path, svg).expect("write");
        let mut ui = with_fonts();
        ui.open_any(&path).expect("open");
        assert!(text_layers(&ui).is_empty());
        assert!(
            ui.import_notes
                .iter()
                .any(|n| n.contains("NoSuchFontAtAll is not installed")),
            "{:?}",
            ui.import_notes
        );
        let mut ui = fresh();
        ui.open_any(&path).expect("open");
        std::fs::remove_file(&path).ok();
        assert!(text_layers(&ui).is_empty());
        assert!(
            ui.import_notes
                .iter()
                .any(|n| n.contains("fonts were still being loaded")),
            "{:?}",
            ui.import_notes
        );
    }

    #[test]
    fn a_start_up_open_waits_for_the_fonts_so_text_stays_text() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60">
          <text x="10" y="40" font-family="DejaVu Sans" font-size="28">Hi</text></svg>"##;
        let path =
            std::env::temp_dir().join(format!("nvp-svgimport-{}-startup.svg", std::process::id()));
        std::fs::write(&path, svg).expect("write");
        let mut ui = fresh();
        // The library arrives a moment after the open was asked for, as on a real start.
        let fonts = ui.fonts.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let mut lib = nvp_text::FontLibrary::empty();
            lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
            let _ = fonts.set(lib);
        });
        ui.open_start_files(
            std::slice::from_ref(&path),
            std::time::Duration::from_secs(10),
        );
        std::fs::remove_file(&path).ok();
        assert!(!text_layers(&ui).is_empty(), "{:?}", ui.import_notes);
        assert!(
            !ui.import_notes
                .iter()
                .any(|n| n.contains("fonts were still being loaded"))
        );
    }

    #[test]
    fn several_start_up_files_open_in_tabs_of_their_own() {
        let dir = std::env::temp_dir().join(format!("nvp-svgimport-{}-tabs", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut paths = Vec::new();
        for (i, colour) in ["#c03030", "#3030c0"].iter().enumerate() {
            let p = dir.join(format!("start {i}.svg"));
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10" fill="{colour}"/></svg>"#
            );
            std::fs::write(&p, svg).expect("write");
            paths.push(p);
        }
        paths.push(dir.join("not there.svg"));
        let mut ui = fresh();
        ui.open_start_files(&paths, std::time::Duration::from_millis(1));
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(ui.docs.len(), 2, "one tab per file that exists");
        let msg = ui.message.clone().unwrap_or_default();
        assert!(msg.contains("not there"), "{msg}");
    }

    #[test]
    fn triangle_markers_become_arrowheads_close_to_resvg() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120">
          <defs><marker id="tri" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker></defs>
          <path d="M30 60 L270 60" stroke="#203080" stroke-width="6" marker-start="url(#tri)" marker-end="url(#tri)"/></svg>"##;
        let (bad, stats, ui) = compare("markers", svg, 40);
        assert_eq!(stats.shapes, 1, "{:?}", ui.import_notes);
        assert!(bad < 0.004, "{bad} of the pixels differ from resvg");
        let id = ui.doc.walk()[0];
        let opts = &ui.doc.vector(id).unwrap().stroke.as_ref().unwrap().opts;
        assert!(opts.arrow_start.is_some() && opts.arrow_end.is_some());
    }

    #[test]
    fn a_compressed_svgz_opens_as_shapes() {
        let svg = CLIP.as_bytes();
        let mut gz = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
        gz.extend(miniz_oxide::deflate::compress_to_vec(svg, 6));
        gz.extend_from_slice(&[0; 8]);
        let path = std::env::temp_dir().join(format!("nvp-svgimport-{}.svgz", std::process::id()));
        std::fs::write(&path, gz).expect("write");
        let mut ui = fresh();
        ui.open_any(&path).expect("open");
        std::fs::remove_file(&path).ok();
        assert_eq!(ui.doc.canvas_size(), (200, 100));
        assert!(ui.doc.walk().iter().any(|&i| ui.doc.vector(i).is_some()));
    }

    const CLIP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
      <defs><clipPath id="c"><circle cx="60" cy="50" r="40"/></clipPath></defs>
      <g clip-path="url(#c)"><rect width="200" height="100" fill="#e22"/>
        <rect x="60" width="140" height="100" fill="#22e"/></g></svg>"##;

    #[test]
    fn a_clip_path_becomes_a_layer_mask() {
        let (bad, stats, ui) = compare("clip", CLIP, 24);
        assert!(bad < 0.01, "{bad} of the pixels differ from resvg");
        assert_eq!((stats.masks, stats.groups, stats.shapes), (1, 1, 2));
        let g = ui.doc.roots()[0];
        assert!(ui.doc.mask(g).is_some(), "the group has a mask");
        assert!(ui.import_notes.is_empty(), "{:?}", ui.import_notes);
    }

    #[test]
    fn a_luminance_mask_with_a_gradient_matches_resvg() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
          <defs><linearGradient id="g"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></linearGradient>
            <mask id="m"><rect width="200" height="100" fill="url(#g)"/></mask></defs>
          <rect width="200" height="100" fill="#0a0" mask="url(#m)"/></svg>"##;
        let (bad, stats, _) = compare("mask", svg, 8);
        assert!(bad < 0.005, "{bad}");
        assert_eq!(stats.masks, 1);
    }

    #[test]
    fn nested_clips_masks_and_transforms_match_resvg() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160">
          <defs>
            <clipPath id="a"><rect x="10" y="10" width="150" height="100" transform="rotate(10 80 60)"/></clipPath>
            <clipPath id="b" clip-path="url(#a)"><circle cx="90" cy="60" r="60"/></clipPath>
            <mask id="m"><circle cx="90" cy="60" r="50" fill="#fff"/><circle cx="90" cy="60" r="20" fill="#000"/></mask>
          </defs>
          <g transform="translate(20 10) scale(1.2)" clip-path="url(#b)">
            <g mask="url(#m)"><rect width="240" height="160" fill="#c60"/></g>
            <rect x="0" y="100" width="240" height="60" fill="#06c"/>
          </g></svg>"##;
        let (bad, stats, _) = compare("nested", svg, 24);
        assert!(bad < 0.01, "{bad}");
        assert!(stats.masks >= 2);
    }

    #[test]
    fn group_opacity_is_kept_as_a_layer_property() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="140">
          <g opacity="0.5"><rect width="70" height="70" fill="#f00"/><rect x="30" y="30" width="70" height="70" fill="#00f"/></g>
          <rect x="0" y="110" width="100" height="20" fill="#0a0" opacity="0.4"/></svg>"##;
        let (bad, stats, ui) = compare("opacity", svg, 4);
        assert!(bad < 0.002, "{bad}");
        assert_eq!(stats.groups, 1, "the pair is one group with opacity 0.5");
        let g = ui.doc.roots()[0];
        assert!((ui.doc.layer(g).expect("layer").opacity - 0.5).abs() < 1e-6);
        let single = ui.doc.roots()[1];
        assert!((ui.doc.layer(single).expect("layer").opacity - 0.4).abs() < 1e-6);
    }

    #[test]
    fn a_pattern_fill_becomes_a_masked_fill_layer() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse">
            <rect width="5" height="5" fill="#f00"/><rect x="5" y="5" width="5" height="5" fill="#00f"/></pattern></defs>
          <rect x="20" y="10" width="150" height="80" rx="20" fill="url(#p)" stroke="#000" stroke-width="3"/>
          <circle cx="100" cy="100" r="15" fill="url(#p)"/></svg>"##;
        let (bad, stats, ui) = compare("pattern", svg, 24);
        assert!(bad < 0.01, "{bad}");
        assert_eq!(stats.fills, 2, "two pattern fills");
        assert_eq!(
            stats.shapes, 1,
            "the stroke of the first rectangle stays a shape"
        );
        assert!(ui.import_notes.is_empty(), "{:?}", ui.import_notes);
    }

    #[test]
    fn a_turned_and_scaled_pattern_is_still_close() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><pattern id="p" width="12" height="12" patternUnits="userSpaceOnUse" patternTransform="rotate(25) scale(1.5)">
            <rect width="6" height="12" fill="#2a2"/><rect x="6" width="6" height="12" fill="#fa2"/></pattern></defs>
          <rect x="10" y="10" width="180" height="100" fill="url(#p)"/></svg>"##;
        let (bad, stats, _) = compare("pattern-turned", svg, 40);
        assert!(bad < 0.06, "{bad}");
        assert_eq!(stats.fills, 1);
    }

    #[test]
    fn a_gaussian_blur_filter_becomes_a_live_blur_layer() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="f" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="4"/></filter></defs>
          <rect x="60" y="30" width="80" height="50" fill="#d22" filter="url(#f)"/></svg>"##;
        let (bad, stats, ui) = compare("blur", svg, 30);
        assert!(bad < 0.01, "{bad}");
        assert_eq!((stats.blurs, stats.pictures), (1, 0));
        let g = ui.doc.roots()[0];
        let kids = &ui.doc.layer(g).expect("group").children;
        assert!(
            kids.iter().any(|&c| ui
                .doc
                .layer(c)
                .is_some_and(|l| l.kind == LayerKind::LiveFilter)),
            "a live filter layer sits in the group"
        );
    }

    #[test]
    fn a_named_plain_group_stays_a_group_layer_with_its_shapes() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">
          <g id="logo"><rect x="10" y="10" width="40" height="30" fill="#e22"/>
            <circle cx="80" cy="40" r="20" fill="#22e"/></g>
          <g id="lonely"><rect x="5" y="60" width="20" height="10" fill="#0a0"/></g></svg>"##;
        let (bad, stats, ui) = compare("named-group", svg, 6);
        // resvg draws edges with tiny-skia's 4 x 4 supersampling (up to ~46 of 255 off the true
        // area on a circle), the program with exact-area edges, so the circle's rim differs by
        // more than 6 codes on about 0.5 % of the pixels (0.0051 measured).
        assert!(bad < 0.008, "{bad}");
        assert_eq!((stats.groups, stats.shapes, stats.pictures), (1, 3, 0));
        let g = ui.doc.roots()[0];
        let layer = ui.doc.layer(g).expect("group");
        assert_eq!(layer.kind, LayerKind::Group);
        assert_eq!(layer.name, "logo");
        assert_eq!(layer.children.len(), 2);
    }

    #[test]
    fn the_usual_glow_filters_become_an_outer_glow_effect() {
        // Blur of the shape merged under the shape, in the shape's one colour.
        let own = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="g" x="-50%" y="-50%" width="200%" height="200%">
            <feGaussianBlur stdDeviation="5" result="b"/>
            <feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
          <g filter="url(#g)"><rect x="60" y="35" width="80" height="40" fill="#f90"/>
            <circle cx="100" cy="55" r="10" fill="#f90"/></g></svg>"##;
        // Flood, composite, blur, merge: an explicit glow colour.
        let flood = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="g" x="-50%" y="-50%" width="200%" height="200%">
            <feFlood flood-color="#00ffcc" flood-opacity="0.8" result="f"/>
            <feComposite in="f" in2="SourceGraphic" operator="in" result="c"/>
            <feGaussianBlur in="c" stdDeviation="6" result="b"/>
            <feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
          <g filter="url(#g)"><rect x="60" y="35" width="80" height="40" fill="#336"/>
            <rect x="70" y="45" width="20" height="10" fill="#d33"/></g></svg>"##;
        for (name, svg) in [("glow-own", own), ("glow-flood", flood)] {
            let (bad, stats, ui) = compare(name, svg, 30);
            assert!(bad < 0.01, "{name}: {bad}");
            assert_eq!((stats.shadows, stats.pictures), (1, 0), "{name}");
            let g = ui.doc.roots()[0];
            let fx = ui.doc.effects(g).expect("effects");
            assert!(
                fx.outer_glow.is_some() && fx.drop_shadow.is_none(),
                "{name}: {fx:?}"
            );
            assert!(ui.import_notes.is_empty(), "{name}: {:?}", ui.import_notes);
        }
    }

    /// A wallpaper-like document: many logos with gradient fills in a group whose glow blurs the alpha
    /// FIRST and colours it with a flood afterwards (no `result` names on most steps). That order
    /// was not recognised, so the whole group became one picture and a single logo could not be
    /// picked with the Move tool (only in the Layers panel, where the picture's group was).
    #[test]
    fn a_blur_first_glow_keeps_every_shape_editable_and_pickable() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="120">
          <defs>
            <linearGradient id="a" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#9cf"/><stop offset="1" stop-color="#17d"/></linearGradient>
            <linearGradient id="b" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#eef"/><stop offset="1" stop-color="#58a"/></linearGradient>
            <filter id="glow" x="-50%" y="-50%" width="200%" height="200%">
              <feGaussianBlur in="SourceAlpha" stdDeviation="4" result="b"/>
              <feFlood flood-color="#7fd8ff" flood-opacity="0.55"/>
              <feComposite in2="b" operator="in" result="g"/>
              <feMerge><feMergeNode in="g"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
          <rect width="240" height="120" fill="#eee"/>
          <g filter="url(#glow)">
            <path d="M40 20 L70 90 L10 90 Z" fill="url(#a)"/>
            <path d="M120 20 L150 90 L90 90 Z" fill="url(#b)"/>
            <path d="M200 20 L230 90 L170 90 Z" fill="url(#a)"/></g></svg>"##;
        // Over a light page: a see-through glow over a DARK one differs because this program mixes
        // in linear light and resvg in encoded values (5 % of the pixels by more than 30 codes on
        // #024).
        let (bad, stats, ui) = compare("glow-blur-first", svg, 30);
        assert!(bad < 0.02, "{bad}");
        assert_eq!(
            (stats.shadows, stats.pictures, stats.shapes),
            (1, 0, 4),
            "{:?}",
            ui.import_notes
        );
        let g = ui.doc.roots()[1];
        let fx = ui.doc.effects(g).expect("effects");
        let glow = fx.outer_glow.expect("an outer glow");
        assert!((glow.opacity - 0.55).abs() < 0.01 && (glow.size - 4.0).abs() < 0.01);
        // The opened file starts with no group selected: the Move tool keeps a selected group
        // when one of its shapes is clicked, so a pre-selected top group made its shapes
        // unclickable.
        assert_eq!(ui.selected, None);
        // A click in the middle of each triangle picks that triangle, not the group or the
        // background.
        let kids = ui.doc.layer(g).expect("group").children.clone();
        for (id, x) in kids.iter().zip([40.0, 120.0, 200.0]) {
            assert_eq!(
                crate::mover::pick_layer_in(&ui.doc, (x, 70.0), None),
                Some(*id)
            );
            assert_eq!(ui.shape_at((x, 70.0), 1.0), Some(*id));
        }
    }

    #[test]
    fn a_glow_of_the_shapes_own_changing_colours_is_a_picture_with_a_note() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="g" x="-50%" y="-50%" width="200%" height="200%">
            <feGaussianBlur stdDeviation="5" result="b"/>
            <feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
          <rect width="200" height="120" fill="#eee"/>
          <g filter="url(#g)"><rect x="60" y="35" width="40" height="40" fill="#f90"/>
            <rect x="100" y="35" width="40" height="40" fill="#09f"/></g></svg>"##;
        let (bad, stats, ui) = compare("glow-colours", svg, 30);
        // The picture is blended in linear light here and in encoded values by resvg.
        assert!(bad < 0.05, "{bad}");
        assert_eq!((stats.pictures, stats.shadows), (1, 0));
        assert!(
            ui.import_notes.iter().any(|n| n.contains("picture")),
            "{:?}",
            ui.import_notes
        );
    }

    #[test]
    fn a_drop_shadow_becomes_a_layer_effect() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="s" x="-50%" y="-50%" width="200%" height="200%">
            <feDropShadow dx="6" dy="8" stdDeviation="3" flood-color="#000" flood-opacity="0.6"/></filter></defs>
          <rect x="40" y="20" width="90" height="60" fill="#3a8" filter="url(#s)"/></svg>"##;
        let (bad, stats, ui) = compare("shadow", svg, 30);
        assert!(bad < 0.01, "{bad}");
        assert_eq!((stats.shadows, stats.pictures), (1, 0));
        let g = ui.doc.roots()[0];
        assert!(ui.doc.effects(g).is_some_and(|e| e.drop_shadow.is_some()));
    }

    #[test]
    fn the_editor_style_shadow_filter_is_recognised() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="s" x="-50%" y="-50%" width="200%" height="200%" color-interpolation-filters="sRGB">
            <feFlood flood-color="#102030" flood-opacity="0.7" result="flood"/>
            <feComposite in="flood" in2="SourceGraphic" operator="in" result="c1"/>
            <feGaussianBlur in="c1" stdDeviation="3" result="blur"/>
            <feOffset dx="5" dy="7" result="offset"/>
            <feComposite in="SourceGraphic" in2="offset" operator="over"/></filter></defs>
          <ellipse cx="90" cy="55" rx="45" ry="30" fill="#e92" filter="url(#s)"/></svg>"##;
        let (bad, stats, _) = compare("shadow2", svg, 30);
        assert!(bad < 0.01, "{bad}");
        assert_eq!((stats.shadows, stats.pictures), (1, 0));
    }

    #[test]
    fn a_filter_that_moves_pixels_is_drawn_as_a_picture_of_that_element() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="h"><feMorphology operator="dilate" radius="3"/></filter></defs>
          <rect width="200" height="120" fill="#eee"/>
          <circle cx="100" cy="60" r="40" fill="#e22" filter="url(#h)"/>
          <rect x="5" y="5" width="30" height="30" fill="#00f"/></svg>"##;
        // The edge pixels of the circle are blended in linear light here and in encoded values by
        // resvg, so only the interior is expected to be exact.
        let (bad, stats, ui) = compare("fallback", svg, 6);
        assert!(bad < 0.02, "{bad}");
        assert_eq!(stats.pictures, 1, "only the filtered circle");
        assert_eq!(stats.shapes, 2, "the other shapes stay shapes");
        assert!(
            ui.import_notes
                .iter()
                .any(|n| n.contains("drawn as a picture")),
            "{:?}",
            ui.import_notes
        );
    }

    /// (editable shapes, shadows, overlays, blurs, pictures, a word the notes must contain)
    type Outcome = (usize, usize, usize, usize, usize, &'static str);

    /// Filter chains in any order, and what happens to chains that cannot be kept live.
    /// Each row is a filter body for a group of two rectangles.
    #[test]
    fn filter_chains_reduce_by_their_graph_not_by_a_fixed_order() {
        let rows: [(&str, &str, Outcome); 12] = [
            (
                "blur-flood-composite-merge",
                r##"<feGaussianBlur in="SourceAlpha" stdDeviation="4" result="b"/>
                    <feFlood flood-color="#3cf" flood-opacity="0.6" result="f"/>
                    <feComposite in="f" in2="b" operator="in" result="g"/>
                    <feMerge><feMergeNode in="g"/><feMergeNode in="SourceGraphic"/></feMerge>"##,
                (2, 1, 0, 0, 0, ""),
            ),
            (
                "flood-first-with-blur-between",
                r##"<feFlood flood-color="#3cf" flood-opacity="0.6" result="f"/>
                    <feGaussianBlur in="SourceAlpha" stdDeviation="4" result="b"/>
                    <feComposite in="f" in2="b" operator="in" result="g"/>
                    <feMerge><feMergeNode in="g"/><feMergeNode in="SourceGraphic"/></feMerge>"##,
                (2, 1, 0, 0, 0, ""),
            ),
            (
                "blur-offset-colour-matrix-merge",
                r##"<feGaussianBlur in="SourceAlpha" stdDeviation="3" result="b"/>
                    <feOffset in="b" dx="5" dy="6" result="o"/>
                    <feColorMatrix in="o" type="matrix" result="c"
                      values="0 0 0 0 0.2  0 0 0 0 0.1  0 0 0 0 0.5  0 0 0 0.7 0"/>
                    <feMerge><feMergeNode in="c"/><feMergeNode in="SourceGraphic"/></feMerge>"##,
                (2, 1, 0, 0, 0, ""),
            ),
            (
                "two-blurs-add-up",
                r##"<feGaussianBlur in="SourceAlpha" stdDeviation="2" result="b1"/>
                    <feGaussianBlur in="b1" stdDeviation="2" result="b2"/>
                    <feFlood flood-color="#f80" result="f"/>
                    <feComposite in="f" in2="b2" operator="in" result="g"/>
                    <feBlend in="SourceGraphic" in2="g" mode="normal"/>"##,
                (2, 1, 0, 0, 0, ""),
            ),
            (
                "colour-overlay",
                r##"<feFlood flood-color="#08c" result="f"/>
                    <feComposite in="f" in2="SourceGraphic" operator="in"/>"##,
                (2, 0, 1, 0, 0, ""),
            ),
            (
                "blur-only-with-named-result",
                r##"<feGaussianBlur in="SourceGraphic" stdDeviation="3" result="b"/>"##,
                (2, 0, 0, 1, 0, ""),
            ),
            (
                "hue-rotate-is-left-out-with-a-note",
                r##"<feColorMatrix type="hueRotate" values="90"/>"##,
                (2, 0, 0, 0, 0, "feColorMatrix"),
            ),
            (
                "component-transfer-is-left-out-with-a-note",
                r##"<feComponentTransfer><feFuncR type="linear" slope="0.5"/></feComponentTransfer>"##,
                (2, 0, 0, 0, 0, "feComponentTransfer"),
            ),
            (
                "glow-in-two-colours-is-left-out-with-a-note",
                r##"<feGaussianBlur in="SourceAlpha" stdDeviation="3" result="b"/>
                    <feFlood flood-color="#f00" result="r"/>
                    <feComposite in="r" in2="b" operator="in" result="rb"/>
                    <feOffset in="b" dx="8" result="o"/>
                    <feFlood flood-color="#00f" result="u"/>
                    <feComposite in="u" in2="o" operator="in" result="ub"/>
                    <feMerge><feMergeNode in="rb"/><feMergeNode in="ub"/><feMergeNode in="SourceGraphic"/></feMerge>"##,
                (2, 0, 0, 0, 0, "feMerge"),
            ),
            (
                "multiply-blend-is-left-out-with-a-note",
                r##"<feFlood flood-color="#c80" result="f"/>
                    <feBlend in="SourceGraphic" in2="f" mode="multiply"/>"##,
                (2, 0, 0, 0, 0, "feBlend"),
            ),
            (
                "turbulence-displacement-stay-a-picture",
                r##"<feTurbulence baseFrequency="0.05" numOctaves="1" result="t"/>
                    <feDisplacementMap in="SourceGraphic" in2="t" scale="6"/>"##,
                (0, 0, 0, 0, 1, "drawn as a picture"),
            ),
            (
                "morphology-stays-a-picture",
                r##"<feMorphology operator="erode" radius="1"/>"##,
                (0, 0, 0, 0, 1, "drawn as a picture"),
            ),
        ];
        for (name, body, (shapes, shadows, overlays, blurs, pictures, note)) in rows {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
                  <defs><filter id="f" x="-50%" y="-50%" width="200%" height="200%">{body}</filter></defs>
                  <rect width="200" height="120" fill="#eee"/>
                  <g filter="url(#f)"><rect x="50" y="30" width="45" height="50" fill="#d33"/>
                    <rect x="105" y="30" width="45" height="50" fill="#d33"/></g></svg>"##
            );
            let (_, stats, ui) = compare(name, &svg, 60);
            // The background rectangle is one more shape in every row.
            assert_eq!(
                (
                    stats.shapes,
                    stats.shadows,
                    stats.overlays,
                    stats.blurs,
                    stats.pictures
                ),
                (shapes + 1, shadows, overlays, blurs, pictures),
                "{name}: {:?}",
                ui.import_notes
            );
            if note.is_empty() {
                assert!(ui.import_notes.is_empty(), "{name}: {:?}", ui.import_notes);
            } else {
                assert!(
                    ui.import_notes.iter().any(|n| n.contains(note)),
                    "{name}: {:?}",
                    ui.import_notes
                );
            }
        }
    }

    #[test]
    fn an_overlay_filter_becomes_a_colour_overlay_effect_close_to_resvg() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
          <defs><filter id="f"><feFlood flood-color="#0a8" result="f"/>
            <feComposite in="f" in2="SourceGraphic" operator="in"/></filter></defs>
          <rect width="200" height="120" fill="#eee"/>
          <g filter="url(#f)"><rect x="50" y="30" width="45" height="50" fill="#d33"/>
            <circle cx="140" cy="55" r="25" fill="#33d"/></g></svg>"##;
        let (bad, stats, ui) = compare("overlay", svg, 8);
        assert!(bad < 0.02, "{bad}");
        assert_eq!(stats.overlays, 1);
        let g = ui.doc.roots()[1];
        assert!(ui.doc.effects(g).is_some_and(|e| e.color_overlay.is_some()));
    }

    #[test]
    fn an_embedded_picture_is_kept_as_a_picture_layer_beside_the_shapes() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40">
          <rect width="40" height="40" fill="#ddd"/>
          <image x="10" y="10" width="20" height="20" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAIElEQVR4nGM4obFARGPBCQ05EQ05BjALyJcD8hlwygAAm4MPUS6TWmYAAAAASUVORK5CYII="/></svg>"##;
        let (bad, stats, _) = compare("image", svg, 6);
        assert!(bad < 0.01, "{bad}");
        assert_eq!((stats.shapes, stats.pictures), (1, 1));
    }

    /// `cargo test -p nvp-ui --lib many_shapes -- --ignored --nocapture`: how long a drawing with
    /// thousands of shapes takes (the cap `MAX_SHAPES` was chosen from this).
    #[test]
    fn gradient_spread_methods_and_dash_offsets_look_like_the_reference_renderer() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160">
          <defs>
            <linearGradient id="lr" gradientUnits="userSpaceOnUse" x1="10" y1="0" x2="50" y2="0" spreadMethod="reflect"><stop offset="0" stop-color="#e22"/><stop offset="1" stop-color="#22e"/></linearGradient>
            <linearGradient id="lp" gradientUnits="userSpaceOnUse" x1="130" y1="0" x2="170" y2="0" spreadMethod="repeat"><stop offset="0" stop-color="#2a2"/><stop offset="1" stop-color="#fc0"/></linearGradient>
            <radialGradient id="rr" gradientUnits="userSpaceOnUse" cx="60" cy="120" r="12" spreadMethod="reflect"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#306"/></radialGradient>
            <radialGradient id="rp" gradientUnits="userSpaceOnUse" cx="180" cy="120" r="12" spreadMethod="repeat"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#036"/></radialGradient>
          </defs>
          <rect x="0" y="0" width="120" height="70" fill="url(#lr)"/>
          <rect x="120" y="0" width="120" height="70" fill="url(#lp)"/>
          <rect x="0" y="80" width="120" height="80" fill="url(#rr)"/>
          <rect x="120" y="80" width="120" height="80" fill="url(#rp)"/>
          <path d="M10 75 H230" stroke="black" stroke-width="3" stroke-dasharray="10 6" stroke-dashoffset="7" fill="none"/>
        </svg>"##;
        let (bad, stats, _) = compare("spread", svg, 6);
        assert!(bad < 0.01, "{bad}");
        assert_eq!(stats.shapes, 5);
        assert_eq!(stats.pictures, 0);
    }

    #[test]
    fn hostile_drawings_import_and_build_without_a_panic_and_keep_the_good_parts() {
        let cases = [
            // resvg panics inside this filter; the circle goes, the rectangles stay.
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
              <defs><filter id="t"><feTurbulence baseFrequency="3e9 3e9" numOctaves="4"/><feColorMatrix type="hueRotate" values="30"/></filter></defs>
              <rect width="100" height="100" fill="#eee"/>
              <circle cx="50" cy="50" r="30" fill="red" filter="url(#t)"/>
              <rect x="5" y="5" width="20" height="20" fill="blue"/></svg>"##,
            // a clip path that points at itself and a mask with a stretched region
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
              <defs><clipPath id="c" clip-path="url(#c)"><rect width="50" height="50"/></clipPath>
              <mask id="m" mask="url(#m)"><rect width="100" height="100" fill="white"/></mask></defs>
              <rect width="80" height="80" fill="green" clip-path="url(#c)" mask="url(#m)"/></svg>"##,
        ];
        for (i, svg) in cases.iter().enumerate() {
            let found = match nvp_io::svg_shapes::import_shapes_from_bytes(svg.as_bytes()) {
                Ok(f) => f,
                Err(_) => continue,
            };
            let mut ui = fresh();
            ui.doc = Document::new(found.size.0, found.size.1, 72.0);
            let built = ui.build_svg(found, None, Place::HERE);
            assert!(built.is_ok(), "case {i}: {:?}", built.err());
            assert!(!ui.doc.roots().is_empty(), "case {i}");
        }
    }

    #[test]
    #[ignore = "a measurement"]
    fn many_shapes_take_this_long_to_import_and_build() {
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1200">"#);
        for i in 0..2900 {
            let (x, y) = ((i % 60) * 26, (i / 60) * 24);
            svg.push_str(&format!(
                r##"<rect x="{x}" y="{y}" width="22" height="20" rx="4" fill="#{:06x}" stroke="#222"/>"##,
                (i * 7919) % 0xffffff
            ));
        }
        svg.push_str("</svg>");
        let t = std::time::Instant::now();
        let found = nvp_io::svg_shapes::import_shapes_from_bytes(svg.as_bytes()).expect("import");
        let parsed = t.elapsed();
        let mut ui = fresh();
        ui.doc = Document::new(found.size.0, found.size.1, 72.0);
        let t = std::time::Instant::now();
        ui.build_svg(found, None, Place::HERE).expect("build");
        eprintln!("import {parsed:?}, build {:?}", t.elapsed());
    }

    /// Prints the layer tree an SVG becomes and what the Move tool picks at the middle of every
    /// shape: `NVP_SVG_SAMPLE=/path/file.svg cargo test -p nvp-ui --lib svg_sample -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "needs a real file named by NVP_SVG_SAMPLE"]
    fn svg_sample_layers_and_picking() {
        let Ok(path) = std::env::var("NVP_SVG_SAMPLE") else {
            return;
        };
        let t = std::time::Instant::now();
        let mut ui = fresh();
        ui.open_any(std::path::Path::new(&path)).expect("open");
        eprintln!("opened in {:?}; notes {:?}", t.elapsed(), ui.import_notes);
        fn dump(doc: &Document, ids: &[LayerId], depth: usize, shown: &mut usize) {
            for &id in ids {
                let l = doc.layer(id).expect("layer");
                if *shown < 40 || l.kind == LayerKind::Group {
                    eprintln!(
                        "{}{:?} '{}' kind {:?} vector {} fx {} children {}",
                        "  ".repeat(depth),
                        id,
                        l.name,
                        l.kind,
                        doc.vector(id).is_some(),
                        doc.effects(id).is_some(),
                        l.children.len()
                    );
                }
                *shown += 1;
                dump(doc, &l.children, depth + 1, shown);
            }
        }
        dump(&ui.doc, ui.doc.roots(), 0, &mut 0);
        // A layer counts as pickable when a click on at least one of its own solid pixels picks
        // it (a layer covered completely by layers above it cannot be clicked, which is right).
        let (mut ok, mut never) = (0, 0);
        for id in ui.doc.walk() {
            if ui.doc.vector(id).is_none() {
                continue;
            }
            let Some(img) = ui.doc.picture(id) else {
                continue;
            };
            let t = ui.doc.effective_transform(id);
            let step = (img.width().max(img.height()) / 24).max(1) as usize;
            let mut found = false;
            let order = ui.doc.walk();
            let rank = |x: LayerId| order.iter().position(|&o| o == x);
            let mut below = 0;
            'scan: for y in (0..img.height()).step_by(step) {
                for x in (0..img.width()).step_by(step) {
                    if img.pixel(x, y)[3] < 128 {
                        continue;
                    }
                    let c = t.apply((x as f32 + 0.5, y as f32 + 0.5));
                    let hit = crate::mover::pick_layer_in(&ui.doc, c, None);
                    if hit == Some(id) {
                        found = true;
                        break 'scan;
                    }
                    // Something drawn BELOW this layer answered: a picking bug.
                    if hit.and_then(rank) < rank(id) {
                        below += 1;
                    }
                }
            }
            if found {
                ok += 1;
            } else {
                never += 1;
                let l = ui.doc.layer(id).expect("layer");
                eprintln!(
                    "never picked: '{}' in {:?}, {below} clicks answered by a layer below it",
                    l.name, l.parent
                );
            }
        }
        eprintln!("pickable: {ok}, never picked: {never}");
    }

    /// A clip path is drawn from the vector at the size it is placed at, so its edge is
    /// anti-aliased there instead of being an enlarged 1x raster (blocks of 4x4 equal values).
    #[test]
    fn a_clip_path_is_drawn_at_the_placement_scale() {
        let place = Place {
            dx: 0.0,
            dy: 0.0,
            k: 4.0,
        };
        // Number of 4x4 blocks of the placed mask that hold more than one value.
        let mixed_blocks = |scale: f32| {
            let found = nvp_io::svg_shapes::import_shapes_from_bytes_at(CLIP.as_bytes(), scale)
                .expect("import");
            let mut ui = fresh();
            ui.doc = Document::new(800, 400, 72.0);
            let built = ui.build_svg(found, None, place).expect("build");
            let mask = ui.doc.mask(built.top[0]).expect("mask");
            // The circle: centre (240, 200), radius 160 on the canvas; its centre is inside.
            assert_eq!(mask.value(240, 200), 255);
            assert_eq!(mask.value(240 + 200, 200), 0);
            let mut n = 0;
            for by in 0..100u32 {
                for bx in 0..200u32 {
                    let v0 = mask.value(bx * 4, by * 4);
                    if (0..16).any(|i| mask.value(bx * 4 + i % 4, by * 4 + i / 4) != v0) {
                        n += 1;
                    }
                }
            }
            n
        };
        assert_eq!(mixed_blocks(1.0), 0, "a 1x mask enlarged by pixel repeat");
        assert!(mixed_blocks(4.0) > 100, "{}", mixed_blocks(4.0));
    }

    #[test]
    fn placing_the_drawing_moves_and_scales_masks() {
        let found = nvp_io::svg_shapes::import_shapes_from_bytes(CLIP.as_bytes()).expect("import");
        let mut ui = fresh();
        ui.doc = Document::new(400, 300, 72.0);
        let place = Place {
            dx: 100.0,
            dy: 50.0,
            k: 2.0,
        };
        let built = ui.build_svg(found, None, place).expect("build");
        assert!(!built.done.is_empty());
        let g = built.top[0];
        let mask = ui.doc.mask(g).expect("mask");
        // The circle (centre 60,50, radius 40) is now centred at (220, 150) with radius 80.
        assert_eq!(mask.value(220, 150), 255);
        assert_eq!(mask.value(220 + 70, 150), 255);
        assert_eq!(mask.value(220 + 90, 150), 0);
        assert_eq!(mask.value(5, 5), 0);
        // Undoing everything leaves an empty document.
        for mut c in built.done.into_iter().rev() {
            c.revert(&mut ui.doc).expect("revert");
        }
        assert!(ui.doc.roots().is_empty());
    }
}
