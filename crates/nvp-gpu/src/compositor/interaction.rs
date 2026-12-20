//! Frames of a gesture: what stays the same while layers are dragged, scaled or transformed is
//! drawn once and kept, and a frame that is still too slow is drawn at a lower resolution.
//!
//! CACHED PARTS. While layers X move (`Compositor::begin_interaction`), every frame draws the
//! same layer lists as `compose`, except that in X's own list (and in the list of every group
//! around X that keeps a picture of its own) two parts are kept between frames as work textures
//! (RGBA16F, the format every composite is made in):
//!
//! * BELOW: the steps below the lowest moving step, drawn onto a transparent backdrop. A frame
//!   copies it and goes on from there, so it is exactly what `compose` draws up to that point.
//! * ABOVE: the run of steps right above the highest moving step that only lay pictures over
//!   what is below them ("source over": Normal blend, not clipped, no blend ranges, pixel, fill
//!   or ordinary groups; edge-blended layers only with opacity 1 and no mask, and not mixed with
//!   other layers). Source over is associative, so that run drawn alone and laid over the
//!   moving layers gives the same picture as drawing it step by step, up to the rounding of the
//!   half floats. At least two shown steps, else nothing is gained. Everything above that run
//!   (adjustments, filters, other blend modes, clipped layers, live groups) is drawn every
//!   frame, onto the real backdrop.
//!
//! The marker step of an opened plain group (`DrawStep::Opened`) belongs to the moving part when
//! the group itself (or a group around it) moves, never when it only holds a moving layer.
//!
//! A kept part is used only while every layer in it (and in the groups inside it) is the same
//! as when it was drawn: the `Entry` of each (look, place, kind settings, and a generation
//! number of its GPU textures that changes on every upload) must be equal. Anything else
//! (an edit by another hand, an undo, a new canvas size, another resolution) draws it again.
//! Moving layers in more than one group, smart objects, a canvas shown as a reduced copy, a
//! first compose or a texture budget that is already exceeded give the plain full compose.
//!
//! LOWER RESOLUTION. The time of a gesture frame is measured now and then (the GPU waited for;
//! frames that draw kept parts again are not counted) and `AdaptiveRes` decides the scale: full
//! as long as a frame fits `INTERACTION_FRAME_BUDGET_MS`, else 1/2 or 1/4 (through the camera of
//! the reduced canvas copy, like a canvas longer than a texture), back up only when the higher
//! scale fits well inside the budget. `end_interaction` and the next `compose` give the full
//! picture again; read-backs refuse a reduced frame.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use nvp_core::{BlendMode, Document, DrawStep, LayerId, LayerKind, Transform};

use super::{
    Compositor, DetailCtx, EDGE_BIT, MaskUse, OPEN_BLEND_IF, Place, Placement, Size, Source, clear,
};

/// A gesture frame should take at most this long (milliseconds); a slower one is drawn at a
/// lower resolution (`AdaptiveRes`).
pub const INTERACTION_FRAME_BUDGET_MS: f32 = 30.0;

/// Going back to a higher resolution needs the estimate there to be at most this share of the
/// budget, so the scale does not flip between two frames.
const RECOVER_SHARE: f32 = 0.6;

/// The scales a gesture frame may be drawn at, highest first.
const SCALES: [f32; 3] = [1.0, 0.5, 0.25];

/// One measured frame in this many (waiting for the GPU costs the frame its overlap with the
/// next one).
const MEASURE_EVERY: u32 = 6;

/// Tests: stands in for the GPU time (ms) of a gesture frame from its drawing passes and the
/// size of its target.
pub(super) type CostProbe = Box<dyn FnMut(usize, Size) -> f32 + Send + Sync>;

/// Chooses the resolution of gesture frames from what they cost. The CPU part of a frame
/// (encoding) does not depend on the resolution, the GPU part goes with the number of pixels.
#[derive(Clone, Debug)]
pub struct AdaptiveRes {
    cpu_ms: f32,
    /// The GPU time of a frame at full resolution (smoothed), once measured.
    gpu_full_ms: Option<f32>,
    scale: f32,
}

impl Default for AdaptiveRes {
    fn default() -> Self {
        Self::new()
    }
}

impl AdaptiveRes {
    pub fn new() -> Self {
        Self {
            cpu_ms: 0.0,
            gpu_full_ms: None,
            scale: 1.0,
        }
    }

    /// The scale to draw the next frame at (1, 1/2 or 1/4).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The expected time of a frame at scale `s`, once a frame was measured.
    pub fn estimate(&self, s: f32) -> Option<f32> {
        self.gpu_full_ms.map(|g| self.cpu_ms + g * s * s)
    }

    /// A frame drawn at `at_scale` took `cpu_ms` on this thread and `gpu_ms` on the GPU.
    pub fn record(&mut self, cpu_ms: f32, gpu_ms: f32, at_scale: f32) {
        if !(cpu_ms.is_finite() && gpu_ms.is_finite() && at_scale > 0.0) {
            return;
        }
        let full = gpu_ms.max(0.0) / (at_scale * at_scale);
        let (cpu_ms, full) = match self.gpu_full_ms {
            None => (cpu_ms.max(0.0), full),
            Some(g) => (
                0.5 * self.cpu_ms + 0.5 * cpu_ms.max(0.0),
                0.5 * g + 0.5 * full,
            ),
        };
        self.cpu_ms = cpu_ms;
        self.gpu_full_ms = Some(full);
        self.decide();
    }

    fn decide(&mut self) {
        let Some(g) = self.gpu_full_ms else { return };
        let est = |s: f32| self.cpu_ms + g * s * s;
        let now = self.scale;
        if est(now) > INTERACTION_FRAME_BUDGET_MS {
            // Lower only when the pixels are a real part of the cost: a frame slow on this
            // thread does not get faster at a lower resolution.
            if g * now * now < 0.5 * est(now) {
                return;
            }
            let lower = SCALES.iter().copied().filter(|&s| s < now);
            self.scale = lower
                .clone()
                .find(|&s| est(s) <= INTERACTION_FRAME_BUDGET_MS)
                .or_else(|| lower.min_by(f32::total_cmp))
                .unwrap_or(now);
        } else if now < 1.0 {
            let up = (now * 2.0).min(1.0);
            if est(up) <= INTERACTION_FRAME_BUDGET_MS * RECOVER_SHARE {
                self.scale = up;
            }
        }
    }
}

/// What the last gesture frame did (for tests and diagnostics).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InteractionReport {
    /// The scale it was drawn at (1 = full resolution).
    pub scale: f32,
    /// Kept parts used as they were.
    pub cached_parts: usize,
    /// Kept parts drawn (again) in this frame.
    pub built_parts: usize,
    /// Steps drawn one by one in the lists that have kept parts.
    pub live_steps: usize,
    /// Why no parts were kept: the frame was the plain full compose.
    pub fallback: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Part {
    Below,
    Above,
}

/// Everything about one layer that its part of the picture depends on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    id: LayerId,
    kind: LayerKind,
    visible: bool,
    opacity: f32,
    blend: BlendMode,
    clipped: bool,
    fill_opacity: f32,
    blend_if: Option<nvp_core::BlendIf>,
    mask_enabled: bool,
    group_mode: nvp_core::GroupMode,
    effects: Option<nvp_core::LayerEffects>,
    children: Vec<LayerId>,
    transform: Transform,
    edges: bool,
    mask_default: Option<u8>,
    content_gen: u64,
    mask_gen: u64,
    adjust: Option<nvp_core::Adjustment>,
    filter: Option<nvp_core::Filter>,
    fill: Option<nvp_core::FillData>,
    space: Option<nvp_core::space3d::Shown>,
}

pub(super) struct Cached {
    size: Size,
    /// The document's float and blend-space flags it was drawn with.
    space: (bool, bool),
    steps: Vec<DrawStep>,
    sig: Vec<Entry>,
    edge: bool,
    texture: wgpu::Texture,
}

pub(super) struct Interaction {
    moving: Vec<LayerId>,
    caches: HashMap<(Option<LayerId>, Part), Cached>,
    used: HashSet<(Option<LayerId>, Part)>,
    adaptive: AdaptiveRes,
    /// Frames since the last measured one.
    unmeasured: u32,
    report: InteractionReport,
}

impl Interaction {
    fn new(moving: Vec<LayerId>) -> Self {
        Self {
            moving,
            caches: HashMap::new(),
            used: HashSet::new(),
            adaptive: AdaptiveRes::new(),
            unmeasured: MEASURE_EVERY,
            report: InteractionReport::default(),
        }
    }

    fn cache_bytes(&self) -> u64 {
        self.caches
            .values()
            .map(|c| u64::from(c.size.0) * u64::from(c.size.1) * 8)
            .sum()
    }
}

/// A kept part, or one drawn for this frame only (no room under the texture budget).
enum PartTex {
    Kept(wgpu::Texture),
    Fresh(wgpu::Texture),
}

/// Which layers of the (render) document a frame draws every time.
struct Hot {
    moving: HashSet<LayerId>,
    /// Groups around a moving layer.
    holders: HashSet<LayerId>,
}

impl Hot {
    /// `id` is a moving layer or inside one.
    fn moves(&self, doc: &Document, id: LayerId) -> bool {
        let mut at = Some(id);
        let mut depth = 0;
        while let Some(i) = at {
            if self.moving.contains(&i) {
                return true;
            }
            depth += 1;
            if depth > 256 {
                return false;
            }
            at = doc.layer(i).and_then(|l| l.parent);
        }
        false
    }

    fn is_hot(&self, doc: &Document, id: LayerId) -> bool {
        self.holders.contains(&id) || self.moves(doc, id)
    }
}

/// The run of steps at the start of `rest` that only lay pictures over what is below them (see
/// the module comment): its end, whether it is edge-blended, and how many steps in it show.
fn plain_run(doc: &Document, rest: &[DrawStep]) -> (usize, bool, usize) {
    let mut edge: Option<bool> = None;
    let mut shown = 0;
    for (i, step) in rest.iter().enumerate() {
        let DrawStep::Layer(id) = *step else { continue };
        let Some(l) = doc.layer(id) else { continue };
        if !l.visible {
            continue;
        }
        let kind_ok = matches!(l.kind, LayerKind::Pixel | LayerKind::Fill)
            || (l.kind == LayerKind::Group && !l.group_mode.is_live());
        let e = doc.blends_edges(id);
        let masked = l.mask_enabled && doc.mask(id).is_some();
        let plain = kind_ok
            && l.blend == BlendMode::Normal
            && !l.clipped
            && l.blend_if.is_none_or(|b| b.is_open())
            && (!e || (l.opacity == 1.0 && l.fill_opacity == 1.0 && !masked))
            && edge.is_none_or(|x| x == e);
        if !plain {
            return (i, edge.unwrap_or(false), shown);
        }
        edge = Some(e);
        shown += 1;
    }
    (rest.len(), edge.unwrap_or(false), shown)
}

impl Compositor {
    /// Starts (or keeps) a gesture on `moving`: the frames composed with `compose_interactive`
    /// keep what does not change (see `interaction.rs`). The same set again keeps the kept parts.
    pub fn begin_interaction(&mut self, moving: &[LayerId]) {
        let mut m = moving.to_vec();
        m.sort_unstable();
        m.dedup();
        if self.interaction.as_ref().is_some_and(|i| i.moving == m) {
            return;
        }
        self.end_interaction();
        self.interaction = Some(Interaction::new(m));
    }

    /// Ends the gesture: the kept parts are let go. The caller composes once more with `compose`
    /// for the full picture.
    pub fn end_interaction(&mut self) {
        if let Some(i) = self.interaction.take() {
            for c in i.caches.into_values() {
                if c.size == self.size {
                    self.pool.push(c.texture);
                }
            }
            self.small_pool.clear();
            self.trim_pool();
        }
    }

    /// Whether a gesture is going on (`begin_interaction` without `end_interaction`).
    pub fn in_interaction(&self) -> bool {
        self.interaction.is_some()
    }

    /// What the last gesture frame did.
    pub fn interaction_report(&self) -> Option<&InteractionReport> {
        self.interaction.as_ref().map(|i| &i.report)
    }

    /// The resolution of the picture shown relative to the canvas composite: below 1 only for a
    /// gesture frame drawn at a lower resolution.
    pub fn shown_scale(&self) -> f32 {
        self.display_scale
    }

    /// Reads the picture shown back, at whatever resolution it was drawn (a gesture frame may
    /// be smaller than the canvas). For tests.
    pub fn read_shown(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<(Size, Vec<[f32; 4]>)> {
        let t = self.result()?;
        let size = (t.width(), t.height());
        Some((
            size,
            super::read_texture(device, queue, t, 0, (0, 0), size)?,
        ))
    }

    /// Bytes of GPU memory held by the kept parts of the gesture.
    pub fn interaction_cache_bytes(&self) -> u64 {
        self.interaction
            .as_ref()
            .map_or(0, Interaction::cache_bytes)
    }

    /// Tests: the cost of a gesture frame (all of it counted as GPU time) is taken from
    /// `probe(passes, target size)` instead of being measured.
    pub fn set_interaction_cost_probe(
        &mut self,
        probe: Option<Box<dyn FnMut(usize, Size) -> f32 + Send + Sync>>,
    ) {
        self.cost_probe = probe;
    }

    /// Why the frames of this gesture cannot keep parts, if they cannot.
    fn interaction_fallback(&self, doc: &Document, moving: &[LayerId]) -> Option<&'static str> {
        if moving.is_empty() {
            return Some("nothing moves");
        }
        let mut parent = None;
        for (i, &m) in moving.iter().enumerate() {
            let Some(l) = doc.layer(m) else {
                return Some("a moving layer is gone");
            };
            if i == 0 {
                parent = Some(l.parent);
            } else if parent != Some(l.parent) {
                return Some("moving layers in different groups");
            }
        }
        if doc
            .walk()
            .into_iter()
            .any(|id| doc.layer(id).is_some_and(|l| l.kind == LayerKind::Embedded))
        {
            return Some("smart object");
        }
        if self.over_budget {
            return Some("over the texture budget");
        }
        None
    }

    /// One frame of a gesture: like `compose`, but parts that do not move are kept between
    /// frames, and a frame that is too slow is drawn at a lower resolution (see the module
    /// comment). Without `begin_interaction` it is `compose`.
    pub fn compose_interactive(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
    ) {
        let Some(mut inter) = self.interaction.take() else {
            self.compose(device, queue, doc);
            return;
        };
        let fallback = self.interaction_fallback(doc, &inter.moving);
        let shown = doc.for_render();
        let rdoc = &*shown;
        let canvas = rdoc.canvas_size();
        let longest = canvas.0.max(canvas.1);
        if canvas.0 == 0
            || canvas.1 == 0
            || longest > self.max_side
            || canvas != self.size
            || !self.composed
            || self.detail_ctx.is_some()
        {
            // A first compose, a new canvas size or a canvas shown as a reduced copy: the
            // plain compose sorts it out.
            for c in std::mem::take(&mut inter.caches).into_values() {
                if c.size == self.size {
                    self.pool.push(c.texture);
                }
            }
            self.compose(device, queue, doc);
            inter.report = InteractionReport {
                scale: 1.0,
                fallback: Some("canvas"),
                ..Default::default()
            };
            self.interaction = Some(inter);
            return;
        }
        self.sync_layer_textures(device, queue, rdoc);
        let scale = inter.adaptive.scale();
        let target = if scale < 1.0 {
            (
                ((canvas.0 as f32 * scale).round() as u32).max(1),
                ((canvas.1 as f32 * scale).round() as u32).max(1),
            )
        } else {
            canvas
        };
        // Parts kept at another resolution are of no use now.
        let stale: Vec<_> = inter
            .caches
            .iter()
            .filter(|(_, c)| c.size != target)
            .map(|(k, _)| *k)
            .collect();
        for k in stale {
            if let Some(c) = inter.caches.remove(&k)
                && c.size == self.size
            {
                self.pool.push(c.texture);
            }
        }
        let started = Instant::now();
        self.passes.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("compose gesture frame"),
        });
        let reduced = scale < 1.0;
        let full_size = self.size;
        let full_pool = if reduced {
            self.size = target;
            self.detail_ctx = Some(DetailCtx {
                canvas,
                camera: Transform::scale_about(
                    target.0 as f32 / canvas.0 as f32,
                    target.1 as f32 / canvas.1 as f32,
                    (0.0, 0.0),
                ),
                nearest: false,
                pictures: HashMap::new(),
                view: false,
                lists: HashMap::new(),
            });
            Some(std::mem::replace(
                &mut self.pool,
                std::mem::take(&mut self.small_pool),
            ))
        } else {
            None
        };
        let mut report = InteractionReport {
            scale,
            fallback,
            ..Default::default()
        };
        inter.used.clear();
        let work = if fallback.is_none() {
            let mut holders = HashSet::new();
            for &m in &inter.moving {
                let mut at = rdoc.layer(m).and_then(|l| l.parent);
                while let Some(p) = at {
                    if !holders.insert(p) {
                        break;
                    }
                    at = rdoc.layer(p).and_then(|l| l.parent);
                }
            }
            let hot = Hot {
                moving: inter.moving.iter().copied().collect(),
                holders,
            };
            let roots = rdoc.roots().to_vec();
            self.render_cached(
                device,
                &mut encoder,
                rdoc,
                &mut inter,
                &mut report,
                &hot,
                None,
                &roots,
                0,
            )
        } else {
            let roots = rdoc.roots().to_vec();
            self.render_list(device, &mut encoder, rdoc, &roots)
        };
        // Kept parts no list asked for any more (the document's structure changed).
        let unused: Vec<_> = inter
            .caches
            .keys()
            .filter(|k| !inter.used.contains(*k))
            .copied()
            .collect();
        for k in unused {
            if let Some(c) = inter.caches.remove(&k) {
                self.pool.push(c.texture);
            }
        }
        self.detail_ctx = None;
        let work = self.decoded(device, &mut encoder, work);
        self.update_display(device, &mut encoder, &work);
        self.pool.push(work);
        queue.submit([encoder.finish()]);
        if let Some(pool) = full_pool {
            self.small_pool = std::mem::replace(&mut self.pool, pool);
            self.size = full_size;
        } else {
            self.small_pool.clear();
        }
        self.display_scale = scale;
        self.composed = true;
        let cpu_ms = started.elapsed().as_secs_f32() * 1000.0;
        // The cost of a frame that only draws the moving layers decides the resolution; frames
        // that draw kept parts again are not typical.
        if report.built_parts == 0 {
            inter.unmeasured += 1;
            let passes = self.passes.load(std::sync::atomic::Ordering::Relaxed);
            // A test probe stands in for the whole frame (the time on this thread depends on
            // how busy the machine is).
            let cost = if let Some(probe) = self.cost_probe.as_mut() {
                Some((0.0, probe(passes, target)))
            } else if inter.unmeasured >= MEASURE_EVERY {
                let t = Instant::now();
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                Some((cpu_ms, t.elapsed().as_secs_f32() * 1000.0))
            } else {
                None
            };
            if let Some((cpu, gpu)) = cost {
                inter.unmeasured = 0;
                inter.adaptive.record(cpu, gpu, scale);
            }
        }
        inter.report = report;
        self.trim_pool();
        self.interaction = Some(inter);
    }

    /// The children `ids` of `parent` with the kept parts of this gesture (see the module
    /// comment); like `render_list`.
    #[allow(clippy::too_many_arguments)]
    fn render_cached(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        inter: &mut Interaction,
        report: &mut InteractionReport,
        hot: &Hot,
        parent: Option<LayerId>,
        ids: &[LayerId],
        depth: usize,
    ) -> wgpu::Texture {
        let steps = self.steps_of(doc, ids);
        let hot_at: Vec<usize> = steps
            .iter()
            .enumerate()
            // An opened moving group's marker is hot too: it comes before its children, and the
            // kept part below must not hold it (its transform changes every frame).
            // (A marker of an opened group that only holds a moving layer stays where it is.)
            .filter(|(_, s)| match s {
                DrawStep::Layer(id) => hot.is_hot(doc, *id),
                DrawStep::Opened(id) => hot.moves(doc, *id),
            })
            .map(|(i, _)| i)
            .collect();
        let (Some(&first), Some(&last)) = (hot_at.first(), hot_at.last()) else {
            let start = self.acquire(device);
            clear(encoder, &start);
            return self.render_steps(device, encoder, doc, &steps, start);
        };
        let start = if first == 0 {
            let t = self.acquire(device);
            clear(encoder, &t);
            t
        } else {
            match self.cached_part(
                device,
                encoder,
                doc,
                inter,
                report,
                (parent, Part::Below),
                &steps[..first],
                false,
            ) {
                PartTex::Kept(kept) => {
                    let t = self.acquire(device);
                    encoder.copy_texture_to_texture(
                        kept.as_image_copy(),
                        t.as_image_copy(),
                        wgpu::Extent3d {
                            width: self.size.0,
                            height: self.size.1,
                            depth_or_array_layers: 1,
                        },
                    );
                    t
                }
                PartTex::Fresh(t) => t,
            }
        };
        // One group around the moving layers that keeps a picture of its own: its children get
        // kept parts as well.
        let holder = match steps[first] {
            DrawStep::Layer(g)
                if first == last
                    && depth < 32
                    && hot.holders.contains(&g)
                    && !hot.moves(doc, g)
                    && doc.layer(g).is_some_and(|l| {
                        l.visible && l.kind == LayerKind::Group && !l.group_mode.is_live()
                    }) =>
            {
                Some(g)
            }
            _ => None,
        };
        let mut a = if let Some(g) = holder {
            let children = doc.layer(g).map(|l| l.children.clone()).unwrap_or_default();
            let inner = self.render_cached(
                device,
                encoder,
                doc,
                inter,
                report,
                hot,
                Some(g),
                &children,
                depth + 1,
            );
            let out = self.acquire(device);
            self.blend_group(device, encoder, doc, g, &inner, &start, &out);
            self.pool.push(inner);
            self.pool.push(start);
            out
        } else {
            report.live_steps += last + 1 - first;
            self.render_steps(device, encoder, doc, &steps[first..=last], start)
        };
        let rest = &steps[last + 1..];
        let (end, edge, shown) = plain_run(doc, rest);
        if shown >= 2 {
            let over = self.cached_part(
                device,
                encoder,
                doc,
                inter,
                report,
                (parent, Part::Above),
                &rest[..end],
                edge,
            );
            let (PartTex::Kept(t) | PartTex::Fresh(t)) = &over;
            a = self.lay_over(device, encoder, t, a, edge);
            if let PartTex::Fresh(t) = over {
                self.pool.push(t);
            }
            report.live_steps += rest.len() - end;
            self.render_steps(device, encoder, doc, &rest[end..], a)
        } else {
            report.live_steps += rest.len();
            self.render_steps(device, encoder, doc, rest, a)
        }
    }

    /// The kept part `key` for `steps`, drawn again when anything in it changed.
    #[allow(clippy::too_many_arguments)]
    fn cached_part(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        inter: &mut Interaction,
        report: &mut InteractionReport,
        key: (Option<LayerId>, Part),
        steps: &[DrawStep],
        edge: bool,
    ) -> PartTex {
        inter.used.insert(key);
        let sig = self.signature(doc, steps);
        let space = (self.hdr, self.encoded);
        if let Some(c) = inter.caches.get(&key)
            && c.size == self.size
            && c.space == space
            && c.edge == edge
            && c.steps == steps
            && c.sig == sig
        {
            report.cached_parts += 1;
            return PartTex::Kept(c.texture.clone());
        }
        if let Some(old) = inter.caches.remove(&key)
            && old.size == self.size
        {
            self.pool.push(old.texture);
        }
        let start = self.acquire(device);
        clear(encoder, &start);
        let texture = self.render_steps(device, encoder, doc, steps, start);
        report.built_parts += 1;
        let one = u64::from(self.size.0) * u64::from(self.size.1) * 8;
        let room = self.texture_budget == 0
            || self.layer_texture_bytes() + inter.cache_bytes() + one <= self.texture_budget;
        if !room {
            return PartTex::Fresh(texture);
        }
        inter.caches.insert(
            key,
            Cached {
                size: self.size,
                space,
                steps: steps.to_vec(),
                sig,
                edge,
                texture: texture.clone(),
            },
        );
        PartTex::Kept(texture)
    }

    /// `over` (a kept run of source-over steps) laid over `a`.
    fn lay_over(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        over: &wgpu::Texture,
        a: wgpu::Texture,
        edge: bool,
    ) -> wgpu::Texture {
        let b = self.acquire(device);
        let view = over.create_view(&Default::default());
        let src = Source {
            view: &view,
            placement: Placement {
                origin: (0, 0),
                size: (self.size.0 as i32, self.size.1 as i32),
            },
            srgb: false,
            layer: false,
            k: 1.0,
            direct: false,
        };
        let mode = BlendMode::Normal.index() | if edge { EDGE_BIT } else { 0 };
        self.blend_pass(
            device,
            encoder,
            &a,
            &src,
            &b,
            mode,
            1.0,
            &MaskUse::off(),
            Place::NONE,
            &OPEN_BLEND_IF,
        );
        self.pool.push(a);
        b
    }

    /// What the picture of `steps` depends on, layer by layer (groups with all they hold).
    fn signature(&self, doc: &Document, steps: &[DrawStep]) -> Vec<Entry> {
        let mut out = Vec::with_capacity(steps.len());
        for step in steps {
            match *step {
                DrawStep::Opened(g) => self.push_entry(doc, g, &mut out, false),
                DrawStep::Layer(id) => self.push_entry(doc, id, &mut out, true),
            }
        }
        out
    }

    fn push_entry(&self, doc: &Document, id: LayerId, out: &mut Vec<Entry>, deep: bool) {
        let Some(l) = doc.layer(id) else { return };
        out.push(Entry {
            id,
            kind: l.kind,
            visible: l.visible,
            opacity: l.opacity,
            blend: l.blend,
            clipped: l.clipped,
            fill_opacity: l.fill_opacity,
            blend_if: l.blend_if,
            mask_enabled: l.mask_enabled,
            group_mode: l.group_mode,
            effects: l.effects,
            children: l.children.clone(),
            transform: doc.display_transform(id),
            edges: doc.blends_edges(id),
            mask_default: doc.mask(id).map(|m| m.default_value()),
            content_gen: self.layer_textures.get(&id).map_or(0, |t| t.content_gen),
            mask_gen: self.mask_textures.get(&id).map_or(0, |t| t.content_gen),
            adjust: doc.adjustment(id).cloned(),
            filter: doc.filter(id).copied(),
            fill: doc.fill(id).cloned(),
            space: doc.shown_space(id).cloned(),
        });
        if deep && out.len() < 1_000_000 {
            for &c in &l.children {
                self.push_entry(doc, c, out, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(a: &mut AdaptiveRes, cpu: f32, gpu_full: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|_| {
                let s = a.scale();
                a.record(cpu, gpu_full * s * s, s);
                a.scale()
            })
            .collect()
    }

    #[test]
    fn a_fast_document_stays_at_full_resolution() {
        let mut a = AdaptiveRes::new();
        assert!(settle(&mut a, 2.0, 12.0, 50).iter().all(|&s| s == 1.0));
        // Right at the budget: still full.
        let mut a = AdaptiveRes::new();
        assert!(
            settle(&mut a, 0.0, INTERACTION_FRAME_BUDGET_MS, 50)
                .iter()
                .all(|&s| s == 1.0)
        );
    }

    #[test]
    fn a_slow_document_goes_to_half_or_a_quarter_and_stays_there() {
        let mut a = AdaptiveRes::new();
        let seen = settle(&mut a, 1.0, 80.0, 40);
        assert_eq!(seen[0], 0.5, "80 ms at full is 21 ms at half");
        assert!(seen.iter().all(|&s| s == 0.5), "no flicker: {seen:?}");
        let mut a = AdaptiveRes::new();
        let seen = settle(&mut a, 1.0, 300.0, 40);
        assert_eq!(*seen.last().unwrap(), 0.25);
        assert!(seen.windows(2).all(|w| w[1] <= w[0]), "{seen:?}");
    }

    #[test]
    fn the_scale_comes_back_only_well_inside_the_budget() {
        let mut a = AdaptiveRes::new();
        settle(&mut a, 0.0, 80.0, 10);
        assert_eq!(a.scale(), 0.5);
        // 26 ms at full would fit the budget but not the recovery share: stays at half.
        settle(&mut a, 0.0, 26.0, 30);
        assert_eq!(a.scale(), 0.5);
        settle(&mut a, 0.0, 10.0, 30);
        assert_eq!(a.scale(), 1.0);
    }

    #[test]
    fn a_frame_slow_on_the_processor_is_not_drawn_smaller() {
        let mut a = AdaptiveRes::new();
        assert!(settle(&mut a, 60.0, 5.0, 20).iter().all(|&s| s == 1.0));
    }

    #[test]
    fn nonsense_measurements_change_nothing() {
        let mut a = AdaptiveRes::new();
        a.record(f32::NAN, 100.0, 1.0);
        a.record(1.0, f32::INFINITY, 1.0);
        a.record(1.0, 100.0, 0.0);
        assert_eq!(a.scale(), 1.0);
        assert_eq!(a.estimate(1.0), None);
    }
}
