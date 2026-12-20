//! Benchmarks for documents with many layers (many placed pictures, many SVG shapes).
//! Slow, machine dependent and memory hungry, so every test is ignored. Run one at a time:
//!
//! `NVP_PERF_DIR=<scratch folder> cargo test --release -p nvp-ui perfstudy -- --ignored --nocapture --test-threads=1`
//!
//! Each test prints lines starting with `PERF` (min / median of repeated runs). Nothing here
//! changes how the program works; it drives the same functions a frame of the program calls.

#![allow(clippy::unwrap_used)]

use crate::app::Ui;
use eframe::wgpu;
use nvp_core::{Command, Document, History, LayerId, LayerKind, Transform};
use nvp_gpu::{Compositor, DetailView, GpuContext};
use std::time::{Duration, Instant};

fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        })
        .map_or(0, |kb| kb / 1024)
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

/// min / median in milliseconds.
fn mm(v: &[Duration]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    let mut s: Vec<f64> = v.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    s.sort_by(f64::total_cmp);
    format!("{:.2}/{:.2}", s[0], s[s.len() / 2])
}

/// The first real GPU (not a software rasteriser), else whatever there is.
fn gpu() -> GpuContext {
    let mut all = GpuContext::all_vulkan();
    let pick = all
        .iter()
        .position(|c| !c.info.name.to_lowercase().contains("llvmpipe"))
        .unwrap_or(0);
    let ctx = all.swap_remove(pick);
    println!("PERF adapter {} | load {}", ctx.info.name, load());
    ctx
}

fn wait(ctx: &GpuContext) {
    let _ = ctx.device.poll(wgpu::PollType::wait_indefinitely());
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f32) / (1u64 << 31) as f32
    }
}

/// `n` placed pictures of `pw` x `ph` pixels (a soft photo-like pattern), each shown at about a
/// sixth of the canvas width at a random place, as File > Place leaves them.
fn photo_doc(canvas: (u32, u32), n: usize, (pw, ph): (u32, u32)) -> Document {
    let mut doc = Document::new(canvas.0, canvas.1, 72.0);
    let mut rng = Lcg(7);
    let mut data = vec![0u8; (pw * ph * 4) as usize];
    for i in 0..n {
        let tint = (i * 37 % 255) as u8;
        for y in 0..ph {
            for x in 0..pw {
                let o = ((y * pw + x) * 4) as usize;
                data[o] = (x * 255 / pw) as u8;
                data[o + 1] = (y * 255 / ph) as u8;
                data[o + 2] = tint;
                data[o + 3] = 255;
            }
        }
        let mut cmd = nvp_core::PlaceImage::new(format!("Photo {i}"), None, (pw, ph), data.clone());
        cmd.apply(&mut doc).unwrap();
        let id = *doc.walk().last().unwrap();
        let k = canvas.0 as f32 / 6.0 / pw as f32;
        let x = rng.next() * canvas.0 as f32 * 0.85;
        let y = rng.next() * canvas.1 as f32 * 0.85;
        doc.layer_mut(id).unwrap().transform =
            Transform::scale_about(k, k, (0.0, 0.0)).then(Transform::translate(x, y));
    }
    doc
}

/// A view of the canvas magnified `scale` times around its middle, `size` target pixels.
fn view_at(canvas: (u32, u32), scale: f32, size: (u32, u32)) -> DetailView {
    let (cx, cy) = (canvas.0 as f32 / 2.0, canvas.1 as f32 / 2.0);
    let camera = Transform::scale_about(scale, scale, (0.0, 0.0)).then(Transform::translate(
        size.0 as f32 / 2.0 - cx * scale,
        size.1 as f32 / 2.0 - cy * scale,
    ));
    crate::detailtiles::quantised(DetailView {
        camera,
        size,
        nearest: true,
    })
}

#[derive(Default)]
struct FrameTimes {
    mutate: Vec<Duration>,
    for_render: Vec<Duration>,
    compose_cpu: Vec<Duration>,
    compose_gpu: Vec<Duration>,
    supported: Vec<Duration>,
    collect: Vec<Duration>,
    tiles: Vec<Duration>,
    detail_cpu: Vec<Duration>,
    detail_gpu: Vec<Duration>,
    drawn: Vec<usize>,
}

impl FrameTimes {
    fn print(&self, what: &str) {
        let total: Vec<Duration> = (0..self.compose_cpu.len())
            .map(|i| {
                self.mutate[i]
                    + self.compose_cpu[i]
                    + self.compose_gpu[i]
                    + self.supported.get(i).copied().unwrap_or_default()
                    + self.collect.get(i).copied().unwrap_or_default()
                    + self.tiles.get(i).copied().unwrap_or_default()
                    + self.detail_cpu.get(i).copied().unwrap_or_default()
                    + self.detail_gpu.get(i).copied().unwrap_or_default()
            })
            .collect();
        println!(
            "PERF {what}: frame total {} | mutate {} | for_render {} | compose cpu {} gpu {} | detail supported() {} collect {} tiles {} (drawn med {}) compose cpu {} gpu {} (ms min/med)",
            mm(&total),
            mm(&self.mutate),
            mm(&self.for_render),
            mm(&self.compose_cpu),
            mm(&self.compose_gpu),
            mm(&self.supported),
            mm(&self.collect),
            mm(&self.tiles),
            {
                let mut d = self.drawn.clone();
                d.sort_unstable();
                d.get(d.len() / 2).copied().unwrap_or(0)
            },
            mm(&self.detail_cpu),
            mm(&self.detail_gpu),
        );
    }
}

/// What one frame of a drag costs the program: the dragged layers' transforms change (as
/// `mover::input` does), the canvas is composed again, and when `detail` is given the sharp
/// render is collected, drawn (the worker's part, timed here on this thread) and composed.
#[allow(clippy::too_many_arguments)]
fn drag_frames(
    ctx: &GpuContext,
    comp: &mut Compositor,
    doc: &mut Document,
    ids: &[LayerId],
    frames: usize,
    scale_too: bool,
    detail: Option<DetailView>,
    cache: &mut crate::detailtiles::TileCache,
) -> FrameTimes {
    let starts: Vec<Transform> = ids
        .iter()
        .map(|&id| doc.layer(id).unwrap().transform)
        .collect();
    let mut memo = crate::detailtiles::Memo::default();
    let mut t = FrameTimes::default();
    for f in 0..frames {
        let s = Instant::now();
        for (&id, &start) in ids.iter().zip(&starts) {
            let step = Transform::translate(3.0 * f as f32, 2.0 * f as f32);
            let new = if scale_too {
                let k = 1.0 + 0.01 * f as f32;
                start
                    .then(Transform::scale_about(k, k, (0.0, 0.0)))
                    .then(step)
            } else {
                start.then(step)
            };
            doc.layer_mut(id).unwrap().transform = new;
        }
        t.mutate.push(s.elapsed());
        let s = Instant::now();
        drop(doc.for_render());
        t.for_render.push(s.elapsed());
        let s = Instant::now();
        comp.compose(&ctx.device, &ctx.queue, doc);
        t.compose_cpu.push(s.elapsed());
        let s = Instant::now();
        wait(ctx);
        t.compose_gpu.push(s.elapsed());
        if let Some(view) = detail {
            let s = Instant::now();
            std::hint::black_box(
                crate::detail::supported(doc, 1.5) && crate::detail::worth_it(doc),
            );
            t.supported.push(s.elapsed());
            let s = Instant::now();
            let layers = crate::detailtiles::collect(
                doc,
                view,
                false,
                &mut memo,
                (0, doc.revision(), false, None, 0),
            );
            t.collect.push(s.elapsed());
            let s = Instant::now();
            let req = crate::detailtiles::Request {
                view,
                layers,
                fonts: None,
                outline: false,
            };
            let (pictures, stats) = cache.render(&req, &|| false).unwrap();
            t.tiles.push(s.elapsed());
            t.drawn.push(stats.drawn);
            let s = Instant::now();
            comp.compose_detail(&ctx.device, &ctx.queue, doc, view, pictures);
            t.detail_cpu.push(s.elapsed());
            let s = Instant::now();
            wait(ctx);
            t.detail_gpu.push(s.elapsed());
        }
    }
    t
}

/// Placed pictures: cost of the first compose (uploads) and of every frame of a drag, by layer
/// count and canvas size.
#[test]
#[ignore]
fn perfstudy_placed_pictures() {
    let ctx = gpu();
    type Case = ((u32, u32), usize, (u32, u32));
    let cases: &[Case] = &[
        ((3840, 2160), 20, (816, 612)),
        ((3840, 2160), 100, (816, 612)),
        ((3840, 2160), 300, (816, 612)),
        ((3840, 2160), 1000, (816, 612)),
        ((1920, 1080), 300, (816, 612)),
        ((7680, 4320), 300, (816, 612)),
        ((3840, 2160), 100, (1632, 1224)),
        ((3840, 2160), 30, (4000, 3000)),
    ];
    for &(canvas, n, pic) in cases {
        let rss0 = rss_mb();
        let s = Instant::now();
        let mut doc = photo_doc(canvas, n, pic);
        let built = s.elapsed();
        let rss_doc = rss_mb();
        let mut comp = Compositor::new(&ctx.device);
        let s = Instant::now();
        comp.compose(&ctx.device, &ctx.queue, &doc);
        wait(&ctx);
        let cold = s.elapsed();
        let ids = doc.walk();
        let mut cache = crate::detailtiles::TileCache::new(crate::detailtiles::KEEP_BYTES);
        println!(
            "PERF pictures canvas {}x{} n {n} picture {}x{} ({:.1} MP): build {:?}, first compose (upload) {:?}, layer tex {} MB, work tex {} MB, rss doc +{} MB total {} MB",
            canvas.0,
            canvas.1,
            pic.0,
            pic.1,
            f64::from(pic.0 * pic.1) / 1e6,
            built,
            cold,
            comp.layer_texture_bytes() >> 20,
            comp.work_texture_bytes() >> 20,
            rss_doc.saturating_sub(rss0),
            rss_mb()
        );
        let one = [*ids.last().unwrap()];
        drag_frames(&ctx, &mut comp, &mut doc, &one, 15, false, None, &mut cache).print(&format!(
            "pictures {}x{} n {n} drag one",
            canvas.0, canvas.1
        ));
        let many: Vec<LayerId> = ids.iter().copied().step_by(4).take(250).collect();
        drag_frames(
            &ctx, &mut comp, &mut doc, &many, 10, false, None, &mut cache,
        )
        .print(&format!(
            "pictures {}x{} n {n} drag {} selected",
            canvas.0,
            canvas.1,
            many.len()
        ));
        drag_frames(&ctx, &mut comp, &mut doc, &one, 10, true, None, &mut cache).print(&format!(
            "pictures {}x{} n {n} scale one",
            canvas.0, canvas.1
        ));
        // The magnified sharp render is only made for vector content, but its compose is the
        // same walk over every layer; timed once for comparison.
        let view = view_at(canvas, 1.5, (2400, 1500));
        let mut v = Vec::new();
        for _ in 0..5 {
            let s = Instant::now();
            comp.compose_detail(&ctx.device, &ctx.queue, &doc, view, Vec::new());
            wait(&ctx);
            v.push(s.elapsed());
        }
        println!(
            "PERF pictures {}x{} n {n} compose_detail 2400x1500 alone {}",
            canvas.0,
            canvas.1,
            mm(&v)
        );
        drop(comp);
        drop(doc);
    }
}

// ------------------------------------------------------------------------------------- SVG

fn svg_icon(seed: u64, paths: usize) -> String {
    let mut rng = Lcg(seed);
    let mut s = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">"#,
    );
    for i in 0..paths {
        let (x, y) = (20.0 + rng.next() * 200.0, 20.0 + rng.next() * 200.0);
        let r = 8.0 + rng.next() * 30.0;
        let col = format!(
            "#{:02x}{:02x}{:02x}",
            (rng.next() * 255.0) as u8,
            (rng.next() * 255.0) as u8,
            (rng.next() * 255.0) as u8
        );
        if i % 2 == 0 {
            s += &format!(
                r##"<path d="M{x:.1},{:.1} C{:.1},{:.1} {:.1},{:.1} {:.1},{y:.1} S{:.1},{:.1} {x:.1},{:.1} Z" fill="{col}" stroke="#202020" stroke-width="2"/>"##,
                y - r,
                x + r,
                y - r,
                x + r,
                y + r,
                x + r,
                x + r * 0.2,
                y + r * 1.3,
                y - r
            );
        } else {
            s += &format!(r#"<circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}" fill="{col}"/>"#);
        }
    }
    s += "</svg>";
    s
}

/// A wallpaper-like drawing: `n` small logo shapes in two glow groups (blur-first glow, as common
/// wallpaper drawings), a gradient background and some big curves.
fn svg_wallpaper(n: usize) -> String {
    let mut rng = Lcg(99);
    let mut s = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="3840" height="2160" viewBox="0 0 3840 2160">
<defs><linearGradient id="bg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#081028"/><stop offset="1" stop-color="#1c3a70"/></linearGradient>
<filter id="glow" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur in="SourceAlpha" stdDeviation="6" result="b"/><feFlood flood-color="#5fb0ff"/><feComposite in2="b" operator="in" result="g"/><feMerge><feMergeNode in="g"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
<rect width="3840" height="2160" fill="url(#bg)"/>"##,
    );
    for k in 0..6 {
        s += &format!(
            r##"<path d="M0,{} C1200,{} 2600,{} 3840,{}" fill="none" stroke="#3a6fd0" stroke-width="{}" stroke-opacity="0.5"/>"##,
            300 + k * 300,
            100 + k * 280,
            700 + k * 220,
            400 + k * 250,
            6 + k * 3
        );
    }
    for g in 0..2 {
        s += r#"<g filter="url(#glow)">"#;
        for _ in 0..n / 2 {
            let (x, y) = (rng.next() * 3800.0, rng.next() * 2120.0);
            let r = 6.0 + rng.next() * (10.0 + 10.0 * g as f32);
            s += &format!(
                r##"<path d="M{x:.1},{:.1} L{:.1},{:.1} L{:.1},{:.1} Z M{x:.1},{:.1} L{:.1},{:.1} L{:.1},{:.1} Z" fill="#cfe6ff" fill-rule="evenodd"/>"##,
                y - r,
                x + r * 0.8,
                y + r,
                x - r * 0.8,
                y + r,
                y + r * 0.2,
                x + r * 0.3,
                y + r * 0.8,
                x - r * 0.3,
                y + r * 0.8
            );
        }
        s += "</g>";
    }
    s += "</svg>";
    s
}

fn perf_dir() -> std::path::PathBuf {
    let d = std::path::PathBuf::from(
        std::env::var("NVP_PERF_DIR").expect("set NVP_PERF_DIR to a scratch folder"),
    );
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fresh_ui(canvas: (u32, u32)) -> Ui {
    let mut app = Ui::new();
    app.doc = Document::new(canvas.0, canvas.1, 72.0);
    app.history = History::new();
    app.has_document = true;
    app.selected = None;
    app
}

fn shape_ids(doc: &Document) -> Vec<LayerId> {
    doc.walk()
        .into_iter()
        .filter(|&id| doc.vector(id).is_some())
        .collect()
}

/// SVG files dropped on the canvas: import time, layer count and memory, then the frame cost
/// of dragging with the sharp (magnified) render on.
#[test]
#[ignore]
fn perfstudy_svg_placed() {
    let dir = perf_dir();
    let ctx = gpu();
    let canvas = (3840, 2160);
    for (label, files, paths) in [
        ("icon-8", 20usize, 8usize),
        ("icon-8", 100, 8),
        ("icon-8", 300, 8),
        ("icon-60", 50, 60),
        ("wallpaper-1400", 1, 1400),
        ("wallpaper-1400", 3, 1400),
    ] {
        let mut app = fresh_ui(canvas);
        let rss0 = rss_mb();
        let mut each = Vec::new();
        for i in 0..files {
            let path = dir.join(format!("{label}-{i}.svg"));
            if !path.exists() {
                let text = if label.starts_with("wallpaper") {
                    svg_wallpaper(paths)
                } else {
                    svg_icon(i as u64 + 1, paths)
                };
                std::fs::write(&path, text).unwrap();
            }
            // Dropped files land in the top level (nothing selected).
            app.selected = None;
            let s = Instant::now();
            app.place_file(&path).unwrap();
            each.push(s.elapsed());
        }
        let layers = app.doc.walk().len();
        let shapes = shape_ids(&app.doc);
        let rss1 = rss_mb();
        let s = Instant::now();
        let r = app.doc.for_render();
        let fr = s.elapsed();
        let copied = matches!(r, std::borrow::Cow::Owned(_));
        drop(r);
        println!(
            "PERF svg {label} x{files}: place per file {} ms, layers {layers} ({} shapes), rss +{} MB, for_render {:?} (copies the document: {copied}), undo steps {}",
            mm(&each),
            shapes.len(),
            rss1.saturating_sub(rss0),
            fr,
            app.history.len()
        );
        let mut comp = Compositor::new(&ctx.device);
        let s = Instant::now();
        comp.compose(&ctx.device, &ctx.queue, &app.doc);
        wait(&ctx);
        println!(
            "PERF svg {label} x{files}: first compose {:?}, layer tex {} MB, work tex {} MB",
            s.elapsed(),
            comp.layer_texture_bytes() >> 20,
            comp.work_texture_bytes() >> 20
        );
        let mut cache = crate::detailtiles::TileCache::new(crate::detailtiles::KEEP_BYTES);
        let view = view_at(canvas, 1.5, (2400, 1500));
        let sharp = crate::detail::worth_it(&app.doc) && crate::detail::supported(&app.doc, 1.5);
        // Warm the tile cache as a still view would.
        let _ = drag_frames(
            &ctx,
            &mut comp,
            &mut app.doc,
            &[],
            1,
            false,
            sharp.then_some(view),
            &mut cache,
        );
        let roots: Vec<LayerId> = app.doc.roots().to_vec();
        let top_group = *roots.last().unwrap();
        drag_frames(
            &ctx,
            &mut comp,
            &mut app.doc,
            &[top_group],
            10,
            false,
            sharp.then_some(view),
            &mut cache,
        )
        .print(&format!(
            "svg {label} x{files} drag one placed group (sharp {sharp})"
        ));
        println!(
            "PERF svg {label} x{files}: work tex after drag frames {} MB",
            comp.work_texture_bytes() >> 20
        );
        drag_frames(
            &ctx,
            &mut comp,
            &mut app.doc,
            &[*shapes.last().unwrap()],
            10,
            true,
            sharp.then_some(view),
            &mut cache,
        )
        .print(&format!("svg {label} x{files} scale one shape"));
        let many: Vec<LayerId> = shapes.iter().copied().step_by(2).take(300).collect();
        drag_frames(
            &ctx,
            &mut comp,
            &mut app.doc,
            &many,
            6,
            false,
            sharp.then_some(view),
            &mut cache,
        )
        .print(&format!(
            "svg {label} x{files} drag {} selected shapes",
            many.len()
        ));
        // Release of that multi-selection drag: the shapes' new places are baked into their
        // paths and drawn again at canvas resolution (mover::finish).
        let starts: Vec<(LayerId, Transform)> = many
            .iter()
            .map(|&id| (id, app.doc.layer(id).unwrap().transform))
            .collect();
        let s = Instant::now();
        let commands: Vec<Box<dyn Command>> = starts
            .iter()
            .filter_map(|&(id, t)| {
                app.transform_command(id, t.then(Transform::translate(5.0, 5.0)))
            })
            .collect();
        let made = s.elapsed();
        let s = Instant::now();
        app.exec_batch("Move layers", commands);
        println!(
            "PERF svg {label} x{files}: release of {} shapes: bake commands {:?}, exec {:?}",
            starts.len(),
            made,
            s.elapsed()
        );
        // The frame of the multi-selection (Move tool), made again on every revision.
        app.select_layers(&many, false);
        let s = Instant::now();
        let _ = crate::freexf::selection_frame(&mut app);
        let sel_frame = s.elapsed();
        let s = Instant::now();
        let _ = app.doc.canvas_bounds(top_group);
        println!(
            "PERF svg {label} x{files}: selection frame of {} layers {:?}, canvas_bounds(top group) {:?}",
            many.len(),
            sel_frame,
            s.elapsed()
        );
        // Free Transform of that selection: start, 10 live steps, commit.
        let s = Instant::now();
        let ok = app
            .begin_free_transform(Some(crate::freexf::XfTarget::Layers(many.clone())))
            .is_ok();
        let begin = s.elapsed();
        let mut steps = Vec::new();
        for f in 1..=10 {
            let s = Instant::now();
            let k = 1.0 + 0.02 * f as f32;
            app.set_free_transform(Transform::scale_about(k, k, (1900.0, 1000.0)));
            comp.compose(&ctx.device, &ctx.queue, &app.doc);
            wait(&ctx);
            steps.push(s.elapsed());
        }
        let s = Instant::now();
        let committed = ok && app.commit_free_transform().is_ok();
        println!(
            "PERF svg {label} x{files}: free transform of {} layers: begin {begin:?}, live step (incl. compose) {}, commit {:?} ({committed})",
            many.len(),
            mm(&steps),
            s.elapsed()
        );
        // Saving (Ctrl+S and autosave run on the UI thread).
        let s = Instant::now();
        nvp_io::nvp::save(&dir.join(format!("{label}-{files}.nvp")), &app.doc).unwrap();
        println!(
            "PERF svg {label} x{files}: save .nvp {:?} | rss {} MB | load {}",
            s.elapsed(),
            rss_mb(),
            load()
        );
    }
}

/// The Layers panel with many rows: CPU time of one frame (layout + tessellation).
#[test]
#[ignore]
fn perfstudy_layers_panel() {
    for n in [20usize, 100, 300, 1000, 3000] {
        let mut app = fresh_ui((1920, 1080));
        for i in 0..n {
            app.doc
                .add_layer(None, format!("Layer {i}"), LayerKind::Pixel)
                .unwrap();
        }
        let top = *app.doc.walk().last().unwrap();
        app.select_only(top);
        let ctx = egui::Context::default();
        let mut times = Vec::new();
        for f in 0..30 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 900.0),
                )),
                time: Some(f as f64 / 60.0),
                ..Default::default()
            };
            let s = Instant::now();
            let out = ctx.run_ui(raw, |u| {
                egui::CentralPanel::default().show(u, |u| crate::panels::layers_body(u, &mut app));
            });
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            std::hint::black_box(prims.len());
            times.push(s.elapsed());
        }
        println!("PERF layers panel {n} rows: frame {}", mm(&times[5..]));
    }
}

/// Saving a document of placed pictures (Ctrl+S, autosave and crash recovery write on the UI
/// thread).
#[test]
#[ignore]
fn perfstudy_save_pictures() {
    let dir = perf_dir();
    for (n, pic) in [(100usize, (816u32, 612u32)), (30, (4000, 3000))] {
        let doc = photo_doc((3840, 2160), n, pic);
        let path = dir.join(format!("pictures-{n}.nvp"));
        let s = Instant::now();
        nvp_io::nvp::save(&path, &doc).unwrap();
        let took = s.elapsed();
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        let s = Instant::now();
        let back = nvp_io::nvp::load(&path).unwrap();
        println!(
            "PERF save {n} pictures {}x{}: save {took:?} ({} MB on disk), load {:?} ({} layers)",
            pic.0,
            pic.1,
            size >> 20,
            s.elapsed(),
            back.walk().len()
        );
        let _ = std::fs::remove_file(&path);
    }
}

/// The Move tool's frames of a multi-selection, as `mover::draw_frame` makes them every frame
/// that is painted (one outline per selected layer through `content_rect_cached`, which keeps
/// one layer only, then the box round them all, kept per document revision).
#[test]
#[ignore]
fn perfstudy_selection_frames() {
    for (n, pic, sel) in [
        (100usize, (816u32, 612u32), 25usize),
        (100, (816, 612), 100),
        (100, (1632, 1224), 50),
        (30, (4000, 3000), 10),
    ] {
        let mut app = fresh_ui((3840, 2160));
        app.doc = photo_doc((3840, 2160), n, pic);
        let ids = app.doc.walk();
        let chosen: Vec<LayerId> = ids.iter().copied().take(sel).collect();
        app.select_layers(&chosen, false);
        let mut still = Vec::new();
        let mut moving = Vec::new();
        for f in 0..6 {
            if f >= 3 {
                // During a drag every frame is a new revision.
                let id = chosen[0];
                let t = app.doc.layer(id).unwrap().transform;
                app.doc.layer_mut(id).unwrap().transform = t.then(Transform::translate(1.0, 0.0));
            }
            let s = Instant::now();
            for id in app.selection() {
                std::hint::black_box(app.content_rect_cached(id));
            }
            std::hint::black_box(crate::freexf::selection_frame(&mut app));
            if f >= 3 {
                moving.push(s.elapsed());
            } else {
                still.push(s.elapsed());
            }
        }
        let s = Instant::now();
        std::hint::black_box(app.build_snap_targets(&chosen[..1]));
        println!(
            "PERF snap targets at drag start ({n} pictures of {}x{}): {:?}",
            pic.0,
            pic.1,
            s.elapsed()
        );
        println!(
            "PERF selection frames: {n} pictures of {}x{}, {sel} selected: per painted frame still {} ms, while dragging {} ms",
            pic.0,
            pic.1,
            mm(&still),
            mm(&moving)
        );
    }
}

fn vram_mb() -> String {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("nvidia-smi")
        .args([
            "--query-compute-apps=pid,used_memory",
            "--format=csv,noheader",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    out.lines()
        .find(|l| l.split(',').next().map(str::trim) == Some(pid.as_str()))
        .and_then(|l| l.split(',').nth(1))
        .map_or("?".into(), |m| m.trim().to_string())
}

/// GPU memory while SVG files are placed one by one and the canvas is composed after each, as
/// the program does.
#[test]
#[ignore]
fn perfstudy_vram_while_placing() {
    let dir = perf_dir();
    let ctx = gpu();
    let mut app = fresh_ui((3840, 2160));
    let mut comp = Compositor::new(&ctx.device);
    comp.compose(&ctx.device, &ctx.queue, &app.doc);
    wait(&ctx);
    println!("PERF vram empty doc: {}", vram_mb());
    for i in 0..40 {
        let path = dir.join(format!("icon-8-{i}.svg"));
        if !path.exists() {
            std::fs::write(&path, svg_icon(i as u64 + 1, 8)).unwrap();
        }
        app.selected = None;
        app.place_file(&path).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &app.doc);
        wait(&ctx);
        if i % 10 == 9 {
            println!(
                "PERF vram after {} icon files: nvidia-smi {} | work tex {} MB | layer tex {} MB",
                i + 1,
                vram_mb(),
                comp.work_texture_bytes() >> 20,
                comp.layer_texture_bytes() >> 20
            );
        }
    }
}

// ----------------------------------------------------------------------- gesture frames (R2/R6)

/// One drag of `ids` over `frames` frames, composed in full each frame (`interactive` false) or
/// as gesture frames that keep what is below and above (`interactive` true). Returns the time
/// per frame (compose plus waiting for the card) and the scale of the last frame.
fn gesture_frames(
    ctx: &GpuContext,
    comp: &mut Compositor,
    doc: &mut Document,
    ids: &[LayerId],
    frames: usize,
    interactive: bool,
) -> (Vec<Duration>, f32, Option<nvp_gpu::InteractionReport>, u64) {
    let starts: Vec<Transform> = ids
        .iter()
        .map(|&id| doc.layer(id).unwrap().transform)
        .collect();
    comp.compose(&ctx.device, &ctx.queue, doc);
    wait(ctx);
    if interactive {
        comp.begin_interaction(ids);
    }
    let mut times = Vec::new();
    let mut kept = 0;
    for f in 0..frames {
        for (&id, &start) in ids.iter().zip(&starts) {
            doc.layer_mut(id).unwrap().transform =
                start.then(Transform::translate(3.0 * f as f32, 2.0 * f as f32));
        }
        let s = Instant::now();
        if interactive {
            comp.compose_interactive(&ctx.device, &ctx.queue, doc);
        } else {
            comp.compose(&ctx.device, &ctx.queue, doc);
        }
        wait(ctx);
        times.push(s.elapsed());
        kept = kept.max(comp.interaction_cache_bytes());
    }
    let scale = comp.shown_scale();
    let report = comp.interaction_report().cloned();
    comp.end_interaction();
    for (&id, &start) in ids.iter().zip(&starts) {
        doc.layer_mut(id).unwrap().transform = start;
    }
    comp.compose(&ctx.device, &ctx.queue, doc);
    wait(ctx);
    (times, scale, report, kept)
}

/// Frames of a drag (top layer and a middle one) composed in full and as gesture frames, on the
/// documents of the study: placed photos, placed icon SVGs, one big wallpaper SVG.
#[test]
#[ignore]
fn perfstudy_interaction() {
    let dir = perf_dir();
    let ctx = gpu();
    let canvas = (3840, 2160);
    let mut docs: Vec<(String, Document)> = vec![
        (
            "100 photos 2 MP".into(),
            photo_doc(canvas, 100, (1632, 1224)),
        ),
        (
            "300 pictures 0.5 MP".into(),
            photo_doc(canvas, 300, (816, 612)),
        ),
    ];
    for (label, files, paths) in [("icon-8", 100usize, 8usize), ("wallpaper-1400", 1, 1400)] {
        let mut app = fresh_ui(canvas);
        for i in 0..files {
            let path = dir.join(format!("{label}-{i}.svg"));
            if !path.exists() {
                let text = if label.starts_with("wallpaper") {
                    svg_wallpaper(paths)
                } else {
                    svg_icon(i as u64 + 1, paths)
                };
                std::fs::write(&path, text).unwrap();
            }
            app.selected = None;
            app.place_file(&path).unwrap();
        }
        let doc = std::mem::replace(&mut app.doc, Document::new(1, 1, 72.0));
        docs.push((format!("svg {label} x{files}"), doc));
    }
    for (label, mut doc) in docs {
        let mut comp = Compositor::new(&ctx.device);
        comp.compose(&ctx.device, &ctx.queue, &doc);
        wait(&ctx);
        let roots = doc.roots().to_vec();
        // The wallpaper is one group: drag a shape inside it.
        let (top, middle) = if roots.len() > 2 {
            (*roots.last().unwrap(), roots[roots.len() / 2])
        } else {
            let shapes = shape_ids(&doc);
            (*shapes.last().unwrap(), shapes[shapes.len() / 2])
        };
        for (which, id) in [("top", top), ("middle", middle)] {
            let (full, _, _, _) = gesture_frames(&ctx, &mut comp, &mut doc, &[id], 20, false);
            let work_full = comp.work_texture_bytes();
            let (fast, scale, report, kept) =
                gesture_frames(&ctx, &mut comp, &mut doc, &[id], 20, true);
            let steady = &fast[2..];
            println!(
                "PERF interaction {label} drag {which}: full compose {} ms | gesture frames {} ms (first {:.2} ms) | last scale {scale} | {report:?} | kept parts {} MB, work tex {} MB (full only {} MB), layer tex {} MB | load {}",
                mm(&full),
                mm(steady),
                fast[0].as_secs_f64() * 1000.0,
                kept >> 20,
                comp.work_texture_bytes() >> 20,
                work_full >> 20,
                comp.layer_texture_bytes() >> 20,
                load()
            );
        }
    }
}

/// R10: files dropped in the window are read on a worker and put in one per frame. Measures the
/// UI-thread time of every frame (`poll_placing`) while 100 icon SVGs and 3 wallpaper SVGs are
/// placed in the background, against placing the same files synchronously.
#[test]
#[ignore]
fn perfstudy_background_drop() {
    let dir = perf_dir();
    let canvas = (3840, 2160);
    for (label, files, paths) in [("icon-8", 100usize, 8usize), ("wallpaper-1400", 3, 1400)] {
        let list: Vec<std::path::PathBuf> = (0..files)
            .map(|i| {
                let path = dir.join(format!("{label}-{i}.svg"));
                if !path.exists() {
                    let text = if label.starts_with("wallpaper") {
                        svg_wallpaper(paths)
                    } else {
                        svg_icon(i as u64 + 1, paths)
                    };
                    std::fs::write(&path, text).unwrap();
                }
                path
            })
            .collect();
        let mut sync = fresh_ui(canvas);
        let s = Instant::now();
        let mut each = Vec::new();
        for p in &list {
            let t = Instant::now();
            sync.place_file(p).unwrap();
            each.push(t.elapsed());
        }
        let sync_total = s.elapsed();
        let mut app = fresh_ui(canvas);
        app.place_async = true;
        let s = Instant::now();
        let t = Instant::now();
        app.place_files(list.clone(), false, false);
        let mut frames = vec![t.elapsed()];
        loop {
            let t = Instant::now();
            let more = app.poll_placing();
            frames.push(t.elapsed());
            if !more {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        let total = s.elapsed();
        let worst = frames.iter().max().copied().unwrap_or_default();
        assert_eq!(app.doc.walk().len(), sync.doc.walk().len());
        println!(
            "PERF background-drop {label} x{files}: sync per file {} ms (total {:.0} ms on the \
             UI thread) | background frames {} ms min/median, worst {:.2} ms, {} frames, total \
             {:.0} ms | load {}",
            mm(&each),
            sync_total.as_secs_f64() * 1000.0,
            mm(&frames),
            worst.as_secs_f64() * 1000.0,
            frames.len(),
            total.as_secs_f64() * 1000.0,
            load()
        );
    }
}
