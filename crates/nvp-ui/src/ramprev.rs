//! RAM preview: frames of the work area kept on the graphics card, so playback shows every frame
//! at full speed whatever the document holds.
//!
//! A frame is kept as an RGBA8 texture (`nvp_gpu::frame_texture`, half the memory of a composed
//! picture, no mip levels) and shown by decoding it into the compositor's display
//! (`Compositor::show_frame`, well under a millisecond). Frames come from two places: every
//! frame the window composes while it plays is kept, and a worker thread with its own
//! compositor on the same device fills the frames AHEAD of the playhead in the background.
//!
//! The budget holds a window of frames, not the whole work area: a long comp (minutes at 30
//! frames a second is many times the budget) is cached as a rolling window that starts at the
//! playhead. The filler composes the frames after the playhead (a loop wraps to its start)
//! faster than they are shown, and when the budget is full the frame that plays last, which is
//! the one just behind the playhead, goes first.
//!
//! The kept frames belong to one state of the document: (tab, place in the history, animation
//! generation, canvas size). Any change drops them all; a change made without a history step
//! (a live drag) is seen because the document's revision moved since it was last posed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eframe::wgpu;
use nvp_core::Document;
use nvp_core::anim::{PoseReport, pose_into};

use crate::app::Ui;
use crate::renderqueue::GpuShare;

/// What the kept frames were made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheKey {
    pub epoch: u64,
    pub state: u64,
    pub generation: u64,
    pub size: (u32, u32),
}

/// Frames a budget of `bytes` holds at `size`.
pub fn frames_within(bytes: u64, (w, h): (u32, u32)) -> usize {
    let per = u64::from(w) * u64::from(h) * 4;
    bytes.checked_div(per).unwrap_or(0) as usize
}

/// The part of the work area the cache serves: first and last frame, whether it loops, and how
/// many frames the budget holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub first: i64,
    pub last: i64,
    pub looping: bool,
    pub cap: usize,
}

impl Span {
    fn count(&self) -> i64 {
        (self.last - self.first + 1).max(1)
    }

    /// How many frames of play order lie between the playhead and frame `g`: 0 for the playhead
    /// itself, large for a frame just behind it, `i64::MAX` for a frame outside the work area.
    pub fn ahead(&self, head: i64, g: i64) -> i64 {
        if g < self.first || g > self.last {
            return i64::MAX;
        }
        let head = head.clamp(self.first, self.last);
        if self.looping {
            (g - head).rem_euclid(self.count())
        } else if g >= head {
            g - head
        } else {
            // Behind the playhead without a loop: it does not come back soon.
            self.count() + (head - g)
        }
    }

    /// The frames to have, nearest the playhead first: at most `cap`, to the end of the work
    /// area (a loop goes on at its start).
    pub fn window(&self, head: i64) -> impl Iterator<Item = i64> + use<> {
        let head = head.clamp(self.first, self.last.max(self.first));
        let n = self.count();
        let take = if self.looping {
            n.min(self.cap as i64)
        } else {
            (self.last - head + 1).min(self.cap as i64)
        };
        let (first, looping) = (self.first, self.looping);
        (0..take.max(0)).map(move |k| {
            if looping {
                first + (head - first + k).rem_euclid(n)
            } else {
                head + k
            }
        })
    }
}

/// The frame to make next: the first of the window the cache does not have.
pub fn next_missing(span: &Span, head: i64, has: impl Fn(i64) -> bool) -> Option<i64> {
    span.window(head).find(|&f| !has(f))
}

/// The kept frame to give up for frame `new`, `None` when `new` is no better than any kept one
/// (it would only push out a frame that plays sooner).
pub fn victim(span: &Span, head: i64, new: i64, kept: impl Iterator<Item = i64>) -> Option<i64> {
    let worst = kept.max_by_key(|&g| span.ahead(head, g))?;
    (span.ahead(head, worst) > span.ahead(head, new)).then_some(worst)
}

type Frames = Arc<Mutex<HashMap<i64, wgpu::Texture>>>;

/// What `RamPreview::put` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Put {
    Kept,
    /// Kept, and a frame that plays later went out.
    Replaced,
    /// Not kept: the cache is full of frames that play sooner, or the filler was told to stop.
    Refused,
}

/// The background thread that makes frames ahead of the playhead.
struct Filler {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    #[cfg_attr(not(test), allow(dead_code))]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Filler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The kept frames and the background filler.
pub struct RamPreview {
    pub enabled: bool,
    /// Memory for kept frames (MB).
    pub budget_mb: u32,
    key: Option<CacheKey>,
    frames: Frames,
    /// The playhead frame, for the filler (it reads it before each frame it makes).
    head: Arc<AtomicI64>,
    /// Whether playback runs: the filler then waits for the playhead instead of ending.
    playing: Arc<AtomicBool>,
    filler: Option<Filler>,
    pipes: Option<Arc<nvp_gpu::FramePipes>>,
    /// Frames shown from the cache since playback started (for the status).
    pub hits: u64,
    /// A paint stroke on one cel just made a new history state: (cel, tab, that state). When
    /// the cache key changes to exactly that state, only the frames showing the cel go.
    pending_cel: Option<(nvp_core::LayerId, u64, u64)>,
    /// Frames dropped by per-cel invalidation since the cache was made (for tests and the
    /// status).
    pub cel_drops: u64,
    /// Frames the window composed that gave up a frame playing later.
    pub evictions: u64,
}

impl Default for RamPreview {
    fn default() -> Self {
        RamPreview {
            enabled: true,
            budget_mb: 2048,
            key: None,
            frames: Arc::default(),
            head: Arc::default(),
            playing: Arc::default(),
            filler: None,
            pipes: None,
            hits: 0,
            pending_cel: None,
            cel_drops: 0,
            evictions: 0,
        }
    }
}

fn lock(frames: &Frames) -> MutexGuard<'_, HashMap<i64, wgpu::Texture>> {
    frames.lock().unwrap_or_else(|e| e.into_inner())
}

impl RamPreview {
    pub fn len(&self) -> usize {
        lock(&self.frames).len()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.frames).is_empty()
    }

    pub fn has(&self, frame: i64) -> bool {
        lock(&self.frames).contains_key(&frame)
    }

    /// Stops the filler and waits until it has ended (it is never waited for in the window;
    /// tests use it before the graphics device goes away).
    #[cfg(test)]
    fn stop_and_wait(&mut self) {
        if let Some(mut f) = self.filler.take() {
            f.stop.store(true, Ordering::Relaxed);
            if let Some(t) = f.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// Drops every kept frame and stops the filler.
    pub fn clear(&mut self) {
        // The filler holds the old map: it can no longer put a frame of the old state in.
        self.filler = None;
        self.frames = Arc::default();
        self.key = None;
    }

    fn pipes(&mut self, device: &wgpu::Device) -> Arc<nvp_gpu::FramePipes> {
        self.pipes
            .get_or_insert_with(|| Arc::new(nvp_gpu::FramePipes::new(device)))
            .clone()
    }

    fn capacity(&self, size: (u32, u32)) -> usize {
        frames_within(u64::from(self.budget_mb) << 20, size)
    }

    /// Puts frame `f` in, giving up the frame that plays last when the budget is full.
    fn put(
        frames: &Frames,
        span: &Span,
        head: i64,
        stop: &AtomicBool,
        f: i64,
        tex: wgpu::Texture,
    ) -> Put {
        let mut map = lock(frames);
        // Checked under the lock: a filler told to stop cannot add a frame of an old state after
        // the owner removed frames.
        if stop.load(Ordering::Relaxed) {
            return Put::Refused;
        }
        let mut replaced = false;
        if map.len() >= span.cap && !map.contains_key(&f) {
            let Some(v) = victim(span, head, f, map.keys().copied()) else {
                return Put::Refused;
            };
            map.remove(&v);
            replaced = true;
        }
        map.insert(f, tex);
        if replaced { Put::Replaced } else { Put::Kept }
    }
}

impl Ui {
    /// The work area as the cache serves it.
    fn ram_span(&self, size: (u32, u32)) -> Span {
        let s = self.doc.anim().setup;
        let (first, last) = s.work_frames();
        Span {
            first,
            last,
            looping: s.loop_play,
            cap: self.ram_preview.capacity(size),
        }
    }

    /// The state the kept frames must belong to, or `None` when frames must not be kept now
    /// (no animation, another view of the document, a change since the last pose).
    pub fn ram_preview_key(&self) -> Option<CacheKey> {
        if !self.has_document || !self.ram_preview.enabled || self.doc.anim().is_empty() {
            return None;
        }
        if self.display_differs()
            || self.viewed_mask().is_some()
            || self.doc.revision() != self.anim.posed_rev
        {
            return None;
        }
        Some(CacheKey {
            epoch: self.epoch,
            state: self.history.state_id(),
            generation: self.doc.anim().generation(),
            size: self.doc.canvas_size(),
        })
    }

    /// Keeps the cache in step with the document and starts the filler. Called every frame by
    /// the window.
    pub fn ram_preview_tick(&mut self, ctx: &egui::Context) {
        let key = self.ram_preview_key();
        // Right after a stroke on a cel the document waits for its pose (no key): the kept
        // frames wait too (they are not shown meanwhile, `ram_preview_frame` checks the key).
        if key.is_none() && self.ram_preview.pending_cel.is_some() && self.ram_preview.key.is_some()
        {
            return;
        }
        let head = self.anim_frame();
        self.ram_preview.head.store(head, Ordering::Relaxed);
        self.ram_preview
            .playing
            .store(self.anim.playing, Ordering::Relaxed);
        let changed = key != self.ram_preview.key;
        if changed {
            if !self.ram_preview_drop_cel_frames(key) {
                self.ram_preview.clear();
            }
            self.ram_preview.key = key;
        }
        if self
            .ram_preview
            .filler
            .as_ref()
            .is_some_and(|f| f.done.load(Ordering::Relaxed))
        {
            self.ram_preview.filler = None;
        }
        // Start the filler when the state changed, or when playback has come to frames it has
        // not made (it stops when the window ahead is complete).
        if let (Some(k), Some(gpu)) = (key, self.gpu_share.clone())
            && self.ram_preview.filler.is_none()
            && (changed || self.anim.playing)
        {
            self.ram_preview_fill(k, gpu);
        }
        if self.ram_preview.filler.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn ram_preview_fill(&mut self, key: CacheKey, gpu: GpuShare) {
        let span = self.ram_span(key.size);
        if span.cap == 0 || span.last < span.first {
            return;
        }
        let head = self.anim_frame();
        {
            let map = lock(&self.ram_preview.frames);
            if next_missing(&span, head, |f| map.contains_key(&f)).is_none() {
                return;
            }
        }
        let doc = self.doc.clone();
        let pipes = self.ram_preview.pipes(&gpu.device);
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let job = FillJob {
            gpu,
            doc,
            span,
            pipes,
            frames: self.ram_preview.frames.clone(),
            head: self.ram_preview.head.clone(),
            playing: self.ram_preview.playing.clone(),
            stop: stop.clone(),
        };
        let finished = done.clone();
        let spawned = std::thread::Builder::new()
            .name("ram-preview".into())
            .spawn(move || {
                fill(job);
                finished.store(true, Ordering::Relaxed);
            });
        if let Ok(thread) = spawned {
            self.ram_preview.filler = Some(Filler {
                stop,
                done,
                thread: Some(thread),
            });
        }
    }

    /// Notes that a paint stroke on `layer` made the newest history state (`canvas.rs`). When
    /// `layer` is a cel, the next cache change to that state drops only the frames showing it.
    pub fn ram_preview_note_cel_edit(&mut self, layer: nvp_core::LayerId) {
        self.ram_preview.pending_cel = self
            .frame_layer_of(layer)
            .filter(|&f| f != layer)
            .map(|_| (layer, self.epoch, self.history.state_id()));
    }

    /// Per-cel invalidation: when the only change from the kept frames' state to `new` is the
    /// noted paint stroke on one cel, drops the frames that show that cel and keeps the others
    /// (the filler makes the dropped ones again). False when everything must go.
    fn ram_preview_drop_cel_frames(&mut self, new: Option<CacheKey>) -> bool {
        let Some((cel, epoch, state)) = self.ram_preview.pending_cel.take() else {
            return false;
        };
        let (Some(old), Some(new)) = (self.ram_preview.key, new) else {
            return false;
        };
        if old.epoch != new.epoch
            || old.generation != new.generation
            || old.size != new.size
            || new.epoch != epoch
            || new.state != state
        {
            return false;
        }
        let Some(f) = self.frame_layer_of(cel) else {
            return false;
        };
        // A frame layer inside a symbol master plays in clips: its frames are everywhere.
        let mut up = Some(f);
        while let Some(l) = up {
            if self.doc.symbols().iter().any(|s| s.master == l) {
                return false;
            }
            up = self.doc.layer(l).and_then(|x| x.parent);
        }
        let Some(sheet) = self.doc.anim().cel_sheet(f) else {
            return false;
        };
        let anim = self.doc.anim();
        let fps = anim.setup.fps;
        // The filler of the old state must not hand in frames of it any more: stop it first
        // (it checks under the lock), then remove.
        self.ram_preview.filler = None;
        let mut map = lock(&self.ram_preview.frames);
        let mut gone = Vec::new();
        for &frame in map.keys() {
            let lt = nvp_core::anim::local_time(&self.doc, anim, f, fps.frame_time(frame));
            if sheet.exposed_at(lt) == Some(cel) {
                gone.push(frame);
            }
        }
        for g in &gone {
            map.remove(g);
        }
        self.ram_preview.cel_drops += gone.len() as u64;
        true
    }

    /// The kept frame for the playhead, when the cache is for the document as it is now.
    pub fn ram_preview_frame(&mut self) -> Option<(wgpu::Texture, Arc<nvp_gpu::FramePipes>)> {
        let key = self.ram_preview_key()?;
        if Some(key) != self.ram_preview.key {
            return None;
        }
        let f = self.anim_frame();
        let t = lock(&self.ram_preview.frames).get(&f)?.clone();
        let pipes = self.ram_preview.pipes.clone()?;
        self.ram_preview.hits += 1;
        Some((t, pipes))
    }

    /// Keeps the frame the window just composed (when the cache is for this state and the frame
    /// plays before one it holds).
    pub fn ram_preview_keep(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &nvp_gpu::Compositor,
    ) {
        let Some(key) = self.ram_preview_key() else {
            return;
        };
        if Some(key) != self.ram_preview.key {
            return;
        }
        let f = self.anim_frame();
        let span = self.ram_span(key.size);
        {
            let map = lock(&self.ram_preview.frames);
            if map.contains_key(&f) || span.cap == 0 {
                return;
            }
            // A full cache of frames that play sooner has no room for this one (the frame at
            // the playhead always has).
            if map.len() >= span.cap && victim(&span, f, f, map.keys().copied()).is_none() {
                return;
            }
        }
        let pipes = self.ram_preview.pipes(device);
        let tex = nvp_gpu::frame_texture(device, key.size);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("keep frame"),
        });
        if compositor.encode_frame(device, &mut enc, &pipes, &tex) {
            queue.submit([enc.finish()]);
            let never = AtomicBool::new(false);
            let put = RamPreview::put(&self.ram_preview.frames, &span, f, &never, f, tex);
            if put == Put::Replaced {
                self.ram_preview.evictions += 1;
            }
        }
    }
}

/// What the filler thread needs.
struct FillJob {
    gpu: GpuShare,
    doc: Document,
    span: Span,
    pipes: Arc<nvp_gpu::FramePipes>,
    frames: Frames,
    head: Arc<AtomicI64>,
    playing: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

/// The background filler: composes the frames after the playhead one after the other into kept
/// textures, until the window ahead is complete or it is told to stop.
fn fill(job: FillJob) {
    let FillJob {
        gpu,
        mut doc,
        span,
        pipes,
        frames,
        head,
        playing,
        stop,
    } = job;
    let mut compositor = nvp_gpu::Compositor::new(&gpu.device);
    let mut report = PoseReport::default();
    let fps = doc.anim().setup.fps;
    let size = doc.canvas_size();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let at = head.load(Ordering::Relaxed);
        let next = {
            let map = lock(&frames);
            next_missing(&span, at, |f| map.contains_key(&f))
        };
        let Some(f) = next else {
            // The window ahead is complete: wait for the playhead to move while playing.
            if playing.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(4));
                continue;
            }
            return;
        };
        pose_into(&mut doc, fps.frame_time(f), &mut report);
        compositor.compose(&gpu.device, &gpu.queue, &doc);
        let tex = nvp_gpu::frame_texture(&gpu.device, size);
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ram preview"),
            });
        if !compositor.encode_frame(&gpu.device, &mut enc, &pipes, &tex) {
            return;
        }
        gpu.queue.submit([enc.finish()]);
        let at = head.load(Ordering::Relaxed);
        if RamPreview::put(&frames, &span, at, &stop, f, tex) == Put::Refused {
            if stop.load(Ordering::Relaxed) || !playing.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_says_how_many_frames_are_kept() {
        assert_eq!(frames_within(2048 << 20, (1920, 1080)), 258);
        assert_eq!(frames_within(2048 << 20, (3840, 2160)), 64);
        assert_eq!(frames_within(100, (0, 10)), 0);
    }

    fn span(first: i64, last: i64, looping: bool, cap: usize) -> Span {
        Span {
            first,
            last,
            looping,
            cap,
        }
    }

    #[test]
    fn the_window_starts_at_the_playhead_and_wraps_in_a_loop() {
        let s = span(0, 9, true, 4);
        assert_eq!(s.window(8).collect::<Vec<_>>(), vec![8, 9, 0, 1]);
        let s = span(0, 9, false, 4);
        assert_eq!(s.window(8).collect::<Vec<_>>(), vec![8, 9]);
        assert_eq!(s.window(2).collect::<Vec<_>>(), vec![2, 3, 4, 5]);
        // A budget larger than the work area serves all of it, once.
        let s = span(3, 6, true, 100);
        assert_eq!(s.window(5).collect::<Vec<_>>(), vec![5, 6, 3, 4]);
        // A playhead outside the work area starts at its nearest end.
        let s = span(3, 6, false, 100);
        assert_eq!(s.window(0).collect::<Vec<_>>(), vec![3, 4, 5, 6]);
        assert_eq!(span(0, 9, true, 0).window(2).count(), 0);
    }

    #[test]
    fn the_frame_that_plays_last_goes_first_and_a_later_frame_never_pushes_out_a_sooner_one() {
        let s = span(0, 99, true, 4);
        // Playhead at 50: kept 48..=51; frame 49 (just behind) plays last.
        assert_eq!(victim(&s, 50, 52, [48, 49, 50, 51].into_iter()), Some(49));
        // Frame 49 plays after every kept one (and 48 only a frame earlier than it, so for a
        // frame as late as 49 itself nothing is worth giving up).
        assert_eq!(victim(&s, 50, 49, [48, 49, 50, 51].into_iter()), None);
        assert_eq!(victim(&s, 50, 40, [48, 49, 50, 51].into_iter()), Some(49));
        // Without a loop the frames behind the playhead go before the ones ahead.
        let s = span(0, 99, false, 4);
        assert_eq!(victim(&s, 50, 54, [10, 50, 51, 52].into_iter()), Some(10));
        // A frame behind the playhead without a loop does not push out any that is coming.
        assert_eq!(victim(&s, 50, 3, [50, 51, 52, 53].into_iter()), None);
        assert_eq!(next_missing(&s, 50, |f| f < 52), Some(52));
        assert_eq!(next_missing(&s, 50, |_| true), None);
    }

    #[test]
    fn a_long_play_keeps_a_rolling_window_ahead_of_the_playhead() {
        // A comp 20 times the budget: simulate a filler that is always ahead and a playhead that
        // moves one frame a step; the cache holds exactly the next `cap` frames each time.
        let s = span(0, 399, true, 20);
        let mut kept: std::collections::BTreeSet<i64> = Default::default();
        for head in 0..400 {
            while let Some(f) = next_missing(&s, head, |f| kept.contains(&f)) {
                if kept.len() >= s.cap {
                    let v = victim(&s, head, f, kept.iter().copied()).expect("room");
                    kept.remove(&v);
                }
                kept.insert(f);
            }
            assert_eq!(kept.len(), 20);
            assert!(kept.contains(&head), "frame {head} is kept when it plays");
        }
    }

    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let mut all = nvp_gpu::GpuContext::all_vulkan();
        if all.is_empty() {
            return None;
        }
        let c = all.swap_remove(0);
        Some((c.device, c.queue))
    }

    /// Frames 0-4 show cel 1, 5-9 cel 2, 10-19 cel 3; every frame is kept.
    fn cels_kept(device: &wgpu::Device) -> (Ui, [nvp_core::LayerId; 3]) {
        let mut ui = Ui::new();
        ui.create_document(nvp_core::Document::new(32, 32, 72.0));
        let mut s = ui.doc.anim().setup;
        s.fps = nvp_core::anim::Fps { num: 10, den: 1 };
        s.duration = nvp_core::anim::Time::from_seconds(2.0);
        s.work_end = s.duration;
        ui.anim_set_setup(s);
        let f = ui.anim_make_frame_layer(None, 1).unwrap();
        let c1 = ui.doc.layer(f).unwrap().children[0];
        ui.anim_go_to_frame(5);
        let c2 = ui.anim_new_cel_in(f, false).unwrap();
        ui.anim_go_to_frame(10);
        let c3 = ui.anim_new_cel_in(f, false).unwrap();
        ui.anim_go_to_frame(0);
        ui.anim_force_pose();
        let key = ui.ram_preview_key().expect("frames are kept");
        ui.ram_preview.key = Some(key);
        for i in 0..20 {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            lock(&ui.ram_preview.frames).insert(i, t);
        }
        (ui, [c1, c2, c3])
    }

    #[test]
    fn a_stroke_on_one_cel_drops_only_the_frames_that_show_it() {
        let Some((device, _queue)) = device() else {
            eprintln!("no Vulkan adapter: skipped");
            return;
        };
        let ctx = egui::Context::default();
        let (mut ui, [_, c2, _]) = cels_kept(&device);
        // A change of the cel's pixels, noted the way `canvas::finish_stroke` does it.
        ui.exec(nvp_core::SetOpacity::new(c2, 0.9));
        ui.ram_preview_note_cel_edit(c2);
        // Before the pose there is no key: nothing is dropped yet.
        ui.ram_preview_tick(&ctx);
        assert_eq!(ui.ram_preview.len(), 20);
        ui.anim_force_pose();
        ui.ram_preview_tick(&ctx);
        let mut kept: Vec<i64> = lock(&ui.ram_preview.frames).keys().copied().collect();
        kept.sort_unstable();
        let want: Vec<i64> = (0..5).chain(10..20).collect();
        assert_eq!(kept, want, "only frames 5-9 showed cel 2");
        assert_eq!(ui.ram_preview.cel_drops, 5);
        assert_eq!(ui.ram_preview.key, ui.ram_preview_key());
        // Any other change drops everything.
        ui.exec(nvp_core::SetOpacity::new(c2, 0.8));
        ui.anim_force_pose();
        ui.ram_preview_tick(&ctx);
        assert!(ui.ram_preview.is_empty());
    }

    #[test]
    fn kept_frames_belong_to_one_state_of_the_document() {
        let mut ui = Ui::demo();
        // No animation: nothing is kept.
        assert!(ui.ram_preview_key().is_none());
        let id = ui.doc.roots()[0];
        let mut a = (*ui.doc.anim_arc()).clone();
        a.set_xf_base(id, nvp_core::anim::XfParts::default());
        let t = a.track_mut(id, nvp_core::anim::Prop::Position).unwrap();
        t.put(
            nvp_core::anim::Key::new(nvp_core::anim::Time::ZERO, [0.0; 4]),
            false,
        );
        t.put(
            nvp_core::anim::Key::new(
                nvp_core::anim::Time::from_seconds(1.0),
                [10.0, 0.0, 0.0, 0.0],
            ),
            false,
        );
        ui.anim_commit("test", a);
        ui.anim_force_pose();
        let k = ui
            .ram_preview_key()
            .expect("an animated document keeps frames");
        // A live change without a history step: the frames are no longer for this document.
        ui.doc.layer_mut(id).unwrap().opacity = 0.5;
        assert!(ui.ram_preview_key().is_none());
        ui.anim_force_pose();
        assert_eq!(ui.ram_preview_key(), Some(k));
        // An undo step: another state.
        ui.undo();
        ui.anim_force_pose();
        assert_ne!(ui.ram_preview_key(), Some(k));
    }

    /// A 100 frame loop shown through a budget of 7 frames: the filler keeps the frames after the
    /// playhead, the playhead frame is always there, and the cache never holds more than its
    /// budget (real device; skipped without one).
    #[test]
    fn a_comp_longer_than_the_budget_is_cached_as_a_rolling_window_ahead_of_the_playhead() {
        let Some((device, queue)) = device() else {
            eprintln!("no Vulkan adapter: skipped");
            return;
        };
        let ctx = egui::Context::default();
        let mut doc = nvp_core::Document::new(256, 144, 72.0);
        let id = doc
            .add_layer(None, "box", nvp_core::LayerKind::Pixel)
            .unwrap();
        doc.pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 40, 40, [255, 0, 0, 255]);
        let mut ui = Ui::new();
        ui.create_document(doc);
        ui.gpu_share = Some(crate::renderqueue::share_of(&device, &queue));
        let mut s = ui.doc.anim().setup;
        s.fps = nvp_core::anim::Fps { num: 10, den: 1 };
        s.duration = nvp_core::anim::Time::from_seconds(10.0);
        s.work_end = s.duration;
        s.loop_play = true;
        ui.anim_set_setup(s);
        let mut a = (*ui.doc.anim_arc()).clone();
        a.set_xf_base(id, nvp_core::anim::XfParts::default());
        let t = a.track_mut(id, nvp_core::anim::Prop::Position).unwrap();
        for (sec, x) in [(0.0, 0.0), (9.9, 200.0)] {
            t.put(
                nvp_core::anim::Key::new(
                    nvp_core::anim::Time::from_seconds(sec),
                    [x, 0.0, 0.0, 0.0],
                ),
                false,
            );
        }
        ui.anim_commit("move", a);
        ui.ram_preview.budget_mb = 1;
        let cap = ui.ram_preview.capacity((256, 144));
        assert_eq!(cap, 7, "7 frames of 256 x 144 in 1 MB");
        ui.anim.playing = true;
        for head in 0..100 {
            ui.anim_go_to_frame(head);
            ui.ram_preview_tick(&ctx);
            // Wait for the filler to have made the window ahead (at most a few seconds).
            let span = ui.ram_span((256, 144));
            let t0 = std::time::Instant::now();
            loop {
                let missing = span.window(head).any(|f| !ui.ram_preview.has(f));
                if !missing {
                    break;
                }
                assert!(t0.elapsed().as_secs() < 20, "the filler is too slow");
                std::thread::sleep(std::time::Duration::from_millis(2));
                ui.ram_preview_tick(&ctx);
            }
            assert!(ui.ram_preview.len() <= cap, "the budget holds");
            assert!(ui.ram_preview.has(head), "frame {head} is kept");
        }
        // It is the window ahead that is held, so the playhead always found its frame in the
        // cache; stop the filler before the device goes.
        ui.ram_preview.stop_and_wait();
    }

    /// Playback of a long comp through the RAM preview, in real time, on every adapter: how
    /// many of the frames shown came from the cache (3 minutes at 30 fps, 1080p, the default
    /// budget of 2 GB = 258 frames, 12 s of playback from the start):
    /// `cargo test --release -p nvp-ui ramprev::tests::long_comp -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing, run by hand"]
    fn long_comp_playback_hits() {
        for c in nvp_gpu::GpuContext::all_vulkan() {
            let ctx = egui::Context::default();
            let mut doc = nvp_core::Document::new(1920, 1080, 72.0);
            let mut ids = Vec::new();
            for i in 0..60 {
                let id = doc
                    .add_layer(None, format!("l{i}"), nvp_core::LayerKind::Pixel)
                    .unwrap();
                doc.pixels_mut(id).unwrap().fill_rect(
                    (i * 29) % 1700,
                    (i * 17) % 900,
                    200,
                    120,
                    [200, 40 + i as u8, 90, 255],
                );
                ids.push(id);
            }
            let mut ui = Ui::new();
            ui.create_document(doc);
            ui.gpu_share = Some(crate::renderqueue::share_of(&c.device, &c.queue));
            let mut s = ui.doc.anim().setup;
            s.fps = nvp_core::anim::Fps { num: 30, den: 1 };
            s.duration = nvp_core::anim::Time::from_seconds(180.0);
            s.work_end = s.duration;
            s.loop_play = true;
            ui.anim_set_setup(s);
            let mut a = (*ui.doc.anim_arc()).clone();
            for id in ids.iter().take(10) {
                a.set_xf_base(*id, nvp_core::anim::XfParts::default());
                let t = a.track_mut(*id, nvp_core::anim::Prop::Position).unwrap();
                for (sec, x) in [(0.0, 0.0), (179.9, 900.0)] {
                    t.put(
                        nvp_core::anim::Key::new(
                            nvp_core::anim::Time::from_seconds(sec),
                            [x, 0.0, 0.0, 0.0],
                        ),
                        false,
                    );
                }
            }
            ui.anim_commit("move", a);
            ui.anim.playing = true;
            ui.anim_go_to_frame(0);
            let t0 = std::time::Instant::now();
            let (mut hits, mut shown) = (0u32, 0u32);
            let mut first_miss = None;
            for n in 0..360i64 {
                // The window shows this frame at its time, whatever the cache holds.
                let due = std::time::Duration::from_secs_f64(n as f64 / 30.0);
                while t0.elapsed() < due {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                ui.anim_go_to_frame(n);
                ui.ram_preview_tick(&ctx);
                shown += 1;
                if ui.ram_preview_frame().is_some() {
                    hits += 1;
                } else if first_miss.is_none() {
                    first_miss = Some(n);
                }
            }
            eprintln!(
                "{}: {hits} of {shown} frames from the cache ({} kept, first miss at frame {first_miss:?})",
                c.info.name,
                ui.ram_preview.len()
            );
            ui.ram_preview.stop_and_wait();
            ui.ram_preview.clear();
        }
    }
}
