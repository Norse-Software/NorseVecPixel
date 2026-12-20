//! How long compositing takes and how much GPU memory it holds for a big document. Slow and
//! machine dependent, so ignored: `cargo test -p nvp-gpu --test perf -- --ignored --nocapture`

#![allow(clippy::unwrap_used)]

use nvp_core::{BlendMode, Document, LayerKind};
use nvp_gpu::{Compositor, GpuContext};
use std::time::Instant;

fn big(side: u32, layers: u32, groups: bool) -> Document {
    let mut doc = Document::new(side, side, 72.0);
    let mut parent = None;
    for n in 0..layers {
        if groups && n % 5 == 0 {
            parent = Some(
                doc.add_layer(None, format!("G{n}"), LayerKind::Group)
                    .unwrap(),
            );
        }
        let id = doc
            .add_layer(parent, format!("L{n}"), LayerKind::Pixel)
            .unwrap();
        if n % 3 == 1 {
            doc.layer_mut(id).unwrap().blend = BlendMode::Multiply;
        }
        let img = doc.pixels_mut(id).unwrap();
        for y in (0..side / 2).step_by(64) {
            for x in (0..side).step_by(64) {
                img.fill_rect(
                    x,
                    y + n * 8,
                    60,
                    60,
                    [(x / 9) as u8, (y / 7) as u8, (n * 11) as u8, 200],
                );
            }
        }
    }
    doc
}

#[test]
#[ignore]
fn a_big_document_composes_quickly_and_within_memory() {
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for (side, layers, groups) in [(4000, 20, false), (6000, 20, true)] {
            let mut doc = big(side, layers, groups);
            let mut comp = Compositor::new(&ctx.device);
            let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            let t = Instant::now();
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            let cold = t.elapsed();
            // A small edit on the top layer, then compose again.
            let top = doc.walk().last().copied().unwrap();
            doc.pixels_mut(top)
                .unwrap()
                .fill_rect(10, 10, 50, 50, [255, 0, 0, 255]);
            let t = Instant::now();
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            let warm = t.elapsed();
            println!(
                "{side}x{side}, {layers} layers{}: first {cold:?}, after an edit {warm:?}; layer textures {} MB, work textures {} MB",
                if groups { " in groups" } else { "" },
                comp.layer_texture_bytes() >> 20,
                comp.work_texture_bytes() >> 20
            );
        }
    }
}

/// Playback of an animation at 1920 x 1080: 100 picture layers, of which `moving` are animated
/// (position, rotation, opacity). Each frame poses the live document in place (as the window
/// does) and composes it, once in full and once with the moving-layer compose that keeps what
/// does not move (`begin_interaction`). Prints mean and worst frame times.
#[test]
#[ignore]
fn animation_playback_frame_times_at_1080p() {
    use nvp_core::anim::{AnimData, Key, NamedEase, PoseReport, Prop, XfParts, pose_into};
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for moving in [5usize, 20, 100] {
            let mut doc = Document::new(1920, 1080, 72.0);
            let mut ids = Vec::new();
            for n in 0..100u32 {
                let id = doc
                    .add_layer(None, format!("P{n}"), LayerKind::Pixel)
                    .unwrap();
                let img = doc.pixels_mut(id).unwrap();
                let (x, y) = ((n * 173) % 1600, (n * 97) % 800);
                img.fill_rect(x, y, 300, 220, [(n * 7) as u8, (n * 13) as u8, 120, 230]);
                ids.push(id);
            }
            let mut data = AnimData::default();
            let fps = data.setup.fps;
            for (i, &id) in ids.iter().take(moving).enumerate() {
                data.set_xf_base(id, XfParts::default());
                for (p, a, b) in [
                    (Prop::Position, [0.0, 0.0], [300.0 + i as f64, 120.0]),
                    (Prop::Rotation, [0.0, 0.0], [25.0, 0.0]),
                    (Prop::Opacity, [1.0, 0.0], [0.3, 0.0]),
                ] {
                    let tr = data.track_mut(id, p).unwrap();
                    for (f, v) in [(0, a), (60, b), (120, a)] {
                        let mut k = Key::new(fps.frame_time(f), [v[0], v[1], 0.0, 0.0]);
                        NamedEase::EasyEase.apply(&mut k);
                        tr.put(k, false);
                    }
                }
            }
            doc.set_anim(std::sync::Arc::new(data));
            let mut report = PoseReport::default();
            let mut comp = Compositor::new(&ctx.device);
            let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            pose_into(&mut doc, fps.frame_time(0), &mut report);
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            for interactive in [false, true] {
                if interactive {
                    comp.begin_interaction(&ids[..moving]);
                }
                let (mut sum, mut worst, mut pose_sum) = (0.0f64, 0.0f64, 0.0f64);
                let frames = 120;
                for f in 0..frames {
                    let t = Instant::now();
                    pose_into(&mut doc, fps.frame_time(f), &mut report);
                    pose_sum += t.elapsed().as_secs_f64();
                    if interactive {
                        comp.compose_interactive(&ctx.device, &ctx.queue, &doc);
                    } else {
                        comp.compose(&ctx.device, &ctx.queue, &doc);
                    }
                    wait();
                    let e = t.elapsed().as_secs_f64();
                    sum += e;
                    worst = worst.max(e);
                }
                if interactive {
                    comp.end_interaction();
                }
                println!(
                    "1920x1080, 100 layers, {moving} moving, {}: mean {:.2} ms, worst {:.2} ms (pose {:.3} ms); layer textures {} MB, work textures {} MB",
                    if interactive {
                        "moving-layer compose"
                    } else {
                        "full compose"
                    },
                    sum * 1000.0 / frames as f64,
                    worst * 1000.0,
                    pose_sum * 1000.0 / frames as f64,
                    comp.layer_texture_bytes() >> 20,
                    comp.work_texture_bytes() >> 20
                );
            }
        }
    }
}

/// Playback of the Pro features at 1920 x 1080: 100 layers, all moving with bounce and
/// spring eases along curved paths with auto-orient, half of them shown through track mattes
/// (alpha and luma) of the layer above. Each frame poses and composes in full.
#[test]
#[ignore]
fn pro_animation_playback_at_1080p() {
    use nvp_core::anim::{AnimData, EaseDir, EaseShape, Key, PoseReport, Prop, XfParts, pose_into};
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for (label, mode) in [
            ("no mattes", None),
            ("50 alpha mattes", Some(nvp_core::MatteMode::Alpha)),
            ("50 luma mattes", Some(nvp_core::MatteMode::Luma)),
        ] {
            let mut doc = Document::new(1920, 1080, 72.0);
            let mut ids = Vec::new();
            for n in 0..100u32 {
                let id = doc
                    .add_layer(None, format!("P{n}"), LayerKind::Pixel)
                    .unwrap();
                let img = doc.pixels_mut(id).unwrap();
                let (x, y) = ((n * 173) % 1600, (n * 97) % 800);
                img.fill_rect(x, y, 300, 220, [(n * 7) as u8, (n * 13) as u8, 120, 230]);
                ids.push(id);
            }
            for (i, &id) in ids.iter().enumerate() {
                if i % 2 == 0
                    && let Some(l) = doc.layer_mut(id)
                {
                    l.matte = mode;
                }
            }
            let mut data = AnimData::default();
            let fps = data.setup.fps;
            for (i, &id) in ids.iter().enumerate() {
                data.set_xf_base(id, XfParts::default());
                data.set_orient(id, true);
                for (p, a, b, shape) in [
                    (
                        Prop::Position,
                        [0.0, 0.0],
                        [300.0 + i as f64, 120.0],
                        EaseShape::Bounce {
                            bounces: 3.0,
                            restitution: 0.5,
                            dir: EaseDir::Out,
                        },
                    ),
                    (
                        Prop::Opacity,
                        [1.0, 0.0],
                        [0.3, 0.0],
                        EaseShape::Spring {
                            frequency: 3.0,
                            damping: 0.3,
                            dir: EaseDir::Out,
                        },
                    ),
                ] {
                    let tr = data.track_mut(id, p).unwrap();
                    for (f, v) in [(0, a), (60, b), (120, a)] {
                        let mut k = Key::new(fps.frame_time(f), [v[0], v[1], 0.0, 0.0]);
                        k.shape = shape;
                        k.tan_out = [50.0, 90.0];
                        tr.put(k, false);
                    }
                }
            }
            doc.set_anim(std::sync::Arc::new(data));
            let mut report = PoseReport::default();
            let mut comp = Compositor::new(&ctx.device);
            let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            pose_into(&mut doc, fps.frame_time(0), &mut report);
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            let (mut sum, mut worst, mut pose_sum) = (0.0f64, 0.0f64, 0.0f64);
            let frames = 30;
            let mut build = 0.0f64;
            let mut encode = 0.0f64;
            for f in 0..frames {
                let t = Instant::now();
                pose_into(&mut doc, fps.frame_time(f), &mut report);
                pose_sum += t.elapsed().as_secs_f64();
                let b = Instant::now();
                let _ = doc.for_render();
                build += b.elapsed().as_secs_f64();
                let c = Instant::now();
                comp.compose(&ctx.device, &ctx.queue, &doc);
                encode += c.elapsed().as_secs_f64();
                wait();
                let e = t.elapsed().as_secs_f64();
                sum += e;
                worst = worst.max(e);
            }
            println!(
                "1920x1080, 100 layers moving (bounce, spring, orient, curved), {label}: mean {:.2} ms, worst {:.2} ms (pose {:.3} ms, render copy {:.3} ms, compose call {:.2} ms)",
                sum * 1000.0 / frames as f64,
                worst * 1000.0,
                pose_sum * 1000.0 / frames as f64,
                build * 1000.0 / frames as f64,
                encode * 1000.0 / frames as f64,
            );
        }
    }
}

/// The sticker outline at 4K: jump-flood passes for rings of 16, 64 and 256 pixels (and a second
/// ring), timed as compose + wait, with the memory of the distance field.
#[test]
#[ignore]
fn sticker_outline_at_4k() {
    use nvp_core::{Filter, filter::StickerOutline};
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        let (w, h) = (3840u32, 2160u32);
        let mut doc = Document::new(w, h, 72.0);
        let group = doc.add_layer(None, "cut", LayerKind::Group).unwrap();
        let shapes = doc
            .add_layer(Some(group), "shapes", LayerKind::Pixel)
            .unwrap();
        let img = doc.pixels_mut(shapes).unwrap();
        for k in 0..40u32 {
            let (cx, cy) = (150 + (k % 10) * 370, 200 + (k / 10) * 500);
            img.fill_rect(
                cx,
                cy,
                160 + (k * 7) % 90,
                140 + (k * 11) % 120,
                [200, 60, 40, 255],
            );
        }
        let filter = doc
            .add_filter_layer(
                Some(group),
                "sticker",
                Filter::StickerOutline(StickerOutline::standard()),
            )
            .unwrap();
        let mut comp = Compositor::new(&ctx.device);
        let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
        comp.compose(&ctx.device, &ctx.queue, &doc);
        wait();
        let off = {
            let mut d = doc.clone();
            d.layer_mut(filter).unwrap().visible = false;
            let mut best = f64::MAX;
            for _ in 0..5 {
                let t = Instant::now();
                comp.compose(&ctx.device, &ctx.queue, &d);
                wait();
                best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            }
            best
        };
        println!("4K compose without the outline: {off:.2} ms");
        for name in ["outer_glow", "gaussian_blur"] {
            doc.set_filter(filter, Filter::default_for(name).unwrap())
                .unwrap();
            let mut best = f64::MAX;
            for _ in 0..5 {
                let t = Instant::now();
                comp.compose(&ctx.device, &ctx.queue, &doc);
                wait();
                best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            }
            println!("4K reference, {name}: compose {best:.2} ms");
        }
        for (width, width2) in [
            (1.0, 0.0),
            (16.0, 0.0),
            (64.0, 0.0),
            (256.0, 0.0),
            (256.0, 64.0),
        ] {
            doc.set_filter(
                filter,
                Filter::StickerOutline(StickerOutline {
                    width,
                    width2,
                    opacity2: 1.0,
                    ..StickerOutline::standard()
                }),
            )
            .unwrap();
            let mut best = f64::MAX;
            for _ in 0..5 {
                let t = Instant::now();
                comp.compose(&ctx.device, &ctx.queue, &doc);
                wait();
                best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            }
            println!(
                "4K sticker outline width {width} + {width2}: compose {best:.2} ms (outline alone about {:.2} ms), field textures {} MB",
                best - off,
                comp.sticker_texture_bytes() >> 20
            );
        }
    }
}

/// What one matte costs on the GPU, split up: 50 solid fill layers, 50 nested groups with an Erase
/// blend, 50 "luma to alpha" filter layers, each at 1080p, timed as compose + wait.
#[test]
#[ignore]
fn matte_parts_at_1080p() {
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for part in ["fill layers", "erase groups", "luma to alpha filters"] {
            let mut doc = Document::new(1920, 1080, 72.0);
            for n in 0..50u32 {
                match part {
                    "fill layers" => {
                        let f = doc
                            .add_fill_layer(
                                None,
                                format!("F{n}"),
                                nvp_core::FillData::Solid {
                                    color: [1.0, 1.0, 1.0],
                                    alpha: 0.01,
                                },
                            )
                            .unwrap();
                        let _ = f;
                    }
                    "erase groups" => {
                        let g = doc
                            .add_layer(None, format!("G{n}"), LayerKind::Group)
                            .unwrap();
                        let p = doc
                            .add_layer(Some(g), format!("P{n}"), LayerKind::Pixel)
                            .unwrap();
                        doc.pixels_mut(p).unwrap().fill_rect(
                            n * 10,
                            n * 5,
                            300,
                            200,
                            [9, 9, 9, 255],
                        );
                        if n % 2 == 1 {
                            doc.layer_mut(g).unwrap().blend = nvp_core::BlendMode::Erase;
                        }
                    }
                    _ => {
                        let _ = doc.add_filter_layer(
                            None,
                            format!("L{n}"),
                            nvp_core::Filter::LumaToAlpha,
                        );
                    }
                }
            }
            let mut comp = Compositor::new(&ctx.device);
            let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            comp.compose(&ctx.device, &ctx.queue, &doc);
            wait();
            let frames = 20;
            let mut sum = 0.0f64;
            for _ in 0..frames {
                let t = Instant::now();
                comp.compose(&ctx.device, &ctx.queue, &doc);
                wait();
                sum += t.elapsed().as_secs_f64();
            }
            println!(
                "1920x1080, 50 {part}: mean {:.2} ms",
                sum * 1000.0 / frames as f64
            );
        }
    }
}

/// A document of `w` x `h` with one picture layer (blocks of colour) in a group (when `grouped`)
/// followed by a filter layer of `kind` in the same list.
fn filter_doc(
    w: u32,
    h: u32,
    filter: nvp_core::Filter,
    grouped: bool,
) -> (Document, nvp_core::LayerId) {
    let mut doc = Document::new(w, h, 72.0);
    let parent = grouped.then(|| doc.add_layer(None, "group", LayerKind::Group).unwrap());
    let pic = doc.add_layer(parent, "picture", LayerKind::Pixel).unwrap();
    let img = doc.pixels_mut(pic).unwrap();
    for y in (0..h).step_by(97) {
        for x in (0..w).step_by(83) {
            img.fill_rect(
                x,
                y,
                70,
                80,
                [(x / 13) as u8, (y / 9) as u8, ((x + y) / 17) as u8, 230],
            );
        }
    }
    let f = doc.add_filter_layer(parent, "filter", filter).unwrap();
    (doc, f)
}

/// Best of `n` composes (compose + wait for the GPU), in milliseconds.
fn best_compose(ctx: &GpuContext, comp: &mut Compositor, doc: &Document, n: usize) -> f64 {
    let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
    comp.compose(&ctx.device, &ctx.queue, doc);
    wait();
    let mut best = f64::MAX;
    for _ in 0..n {
        let t = Instant::now();
        comp.compose(&ctx.device, &ctx.queue, doc);
        wait();
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    best
}

/// What one live filter layer costs on top of the compose without it: at 1080p on the top level
/// and at 4K inside a group (where the group needs a picture of its own). Prints the compose with
/// the filter hidden, with it shown, and the difference.
#[test]
#[ignore]
fn live_filter_costs() {
    let kinds = [
        "luma_to_alpha",
        "color_overlay",
        "vignette",
        "add_noise",
        "gaussian_blur",
        "outer_glow",
        "median",
        "dust_scratches",
        "cutout",
    ];
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for (w, h, grouped) in [(1920u32, 1080u32, false), (3840, 2160, true)] {
            let filters = kinds
                .iter()
                .map(|k| (k.to_string(), nvp_core::Filter::default_for(k).unwrap()))
                .chain([(
                    "median r4".to_string(),
                    nvp_core::Filter::Median { radius: 4 },
                )]);
            for (kind, filter) in filters {
                let (mut doc, f) = filter_doc(w, h, filter, grouped);
                let mut comp = Compositor::new(&ctx.device);
                let on = best_compose(&ctx, &mut comp, &doc, 7);
                doc.layer_mut(f).unwrap().visible = false;
                let off = best_compose(&ctx, &mut comp, &doc, 7);
                println!(
                    "{w}x{h}{} {kind:>15}: hidden {off:6.2} ms, shown {on:6.2} ms, filter {:6.2} ms",
                    if grouped { " in a group" } else { "" },
                    on - off
                );
            }
        }
    }
}

/// Motion blur and 3D playback: 100 layers of which 20 move (and turn); measured unblurred
/// (baseline), with motion blur at 5 and 16 samples, all 100 layers in 3D under an orbiting
/// camera, and 3D with motion blur. Each frame poses and composes in full (wait included), at
/// 1920 x 1080 and 3840 x 2160 (software adapters: 1080p only). Prints mean and worst ms.
#[test]
#[ignore]
fn motion_blur_and_3d_playback_costs() {
    use nvp_core::anim::{AnimData, Key, PoseReport, Prop, XfParts, pose_into};
    use nvp_core::space3d::{Camera, LayerSpace, MotionBlur};
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        let software =
            ctx.info.to_string().contains("llvmpipe") || ctx.info.to_string().contains("lavapipe");
        let sizes: &[(u32, u32)] = if software {
            &[(1920, 1080)]
        } else {
            &[(1920, 1080), (3840, 2160)]
        };
        for &(w, h) in sizes {
            for (label, samples, three_d) in [
                ("no blur (baseline)", 0u32, false),
                ("motion blur 5 samples", 5, false),
                ("motion blur 16 samples", 16, false),
                ("3D, orbiting camera", 0, true),
                ("3D + motion blur 16", 16, true),
            ] {
                let mut doc = Document::new(w, h, 72.0);
                let mut ids = Vec::new();
                let (sx, sy) = (w / 1920, h / 1080);
                for n in 0..100u32 {
                    let id = doc
                        .add_layer(None, format!("P{n}"), LayerKind::Pixel)
                        .unwrap();
                    let img = doc.pixels_mut(id).unwrap();
                    let (x, y) = (((n * 173) % 1600) * sx, ((n * 97) % 800) * sy);
                    img.fill_rect(
                        x,
                        y,
                        300 * sx,
                        220 * sy,
                        [(n * 7) as u8, (n * 13) as u8, 120, 230],
                    );
                    ids.push(id);
                }
                let mut data = AnimData::default();
                let fps = data.setup.fps;
                data.setup.motion_blur = MotionBlur {
                    on: samples > 0,
                    angle: 180.0,
                    phase: -90.0,
                    samples: samples.max(2),
                };
                for (i, &id) in ids.iter().take(20).enumerate() {
                    data.set_xf_base(id, XfParts::default());
                    for (p, a, b) in [
                        (Prop::Position, [0.0, 0.0], [600.0 + i as f64, 240.0]),
                        (Prop::Rotation, [0.0, 0.0], [45.0, 0.0]),
                    ] {
                        let tr = data.track_mut(id, p).unwrap();
                        for (f, v) in [(0, a), (60, b), (120, a)] {
                            tr.put(Key::new(fps.frame_time(f), [v[0], v[1], 0.0, 0.0]), false);
                        }
                    }
                }
                if three_d {
                    let cam = doc.add_layer(None, "camera", LayerKind::Group).unwrap();
                    data.set_xf_base(
                        cam,
                        XfParts {
                            position: [w as f64 / 2.0, h as f64 / 2.0],
                            ..XfParts::default()
                        },
                    );
                    let tr = data.track_mut(cam, Prop::Position).unwrap();
                    for (f, x) in [(0, 0.3), (60, 0.7), (120, 0.3)] {
                        tr.put(
                            Key::new(fps.frame_time(f), [w as f64 * x, h as f64 / 2.0, 0.0, 0.0]),
                            false,
                        );
                    }
                    let c = Camera::for_canvas(w, h);
                    doc.set_space(
                        cam,
                        Some(LayerSpace {
                            z: -c.zoom,
                            camera: Some(c),
                            ..Default::default()
                        }),
                    );
                }
                for (i, &id) in ids.iter().enumerate() {
                    if samples > 0 || three_d {
                        doc.set_space(
                            id,
                            Some(LayerSpace {
                                three_d,
                                motion_blur: samples > 0,
                                z: if three_d {
                                    (i as f32 - 50.0) * 6.0
                                } else {
                                    0.0
                                },
                                y_rotation: if three_d { (i % 7) as f32 * 5.0 } else { 0.0 },
                                ..Default::default()
                            }),
                        );
                    }
                }
                doc.set_anim(std::sync::Arc::new(data));
                let mut report = PoseReport::default();
                let mut comp = Compositor::new(&ctx.device);
                let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
                pose_into(&mut doc, fps.frame_time(0), &mut report);
                comp.compose(&ctx.device, &ctx.queue, &doc);
                wait();
                let frames = if software { 10 } else { 60 };
                let (mut sum, mut worst, mut pose_sum) = (0.0f64, 0.0f64, 0.0f64);
                for f in 1..=frames {
                    let t = Instant::now();
                    pose_into(&mut doc, fps.frame_time(f), &mut report);
                    pose_sum += t.elapsed().as_secs_f64();
                    comp.compose(&ctx.device, &ctx.queue, &doc);
                    wait();
                    let e = t.elapsed().as_secs_f64();
                    sum += e;
                    worst = worst.max(e);
                }
                println!(
                    "{w}x{h}, 100 layers, 20 moving, {label}: mean {:.2} ms, worst {:.2} ms (pose {:.3} ms); work textures {} MB",
                    sum * 1000.0 / frames as f64,
                    worst * 1000.0,
                    pose_sum * 1000.0 / frames as f64,
                    comp.work_texture_bytes() >> 20
                );
            }
        }
    }
}

/// What each library effect costs (compose with it shown minus hidden) at 1080p and 4K, and
/// the particle emitter at 50 000 particles (simulation on the processor, upload and draw).
#[test]
#[ignore]
fn library_effect_costs() {
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            for kind in nvp_core::FxKind::all() {
                let mut fx = nvp_core::Fx::new(kind);
                fx.set("progress", 0.5);
                fx.set("clock", 2.0);
                let (mut doc, f) = filter_doc(w, h, nvp_core::Filter::Fx(fx), false);
                let mut comp = Compositor::new(&ctx.device);
                let on = best_compose(&ctx, &mut comp, &doc, 7);
                doc.layer_mut(f).unwrap().visible = false;
                let off = best_compose(&ctx, &mut comp, &doc, 7);
                println!(
                    "{w}x{h} {:>18}: hidden {off:6.2} ms, shown {on:6.2} ms, effect {:6.2} ms",
                    kind.id(),
                    on - off
                );
            }
            // 50 000 particles alive: rate x lifetime, at a time past the first lifetime.
            let mut fx = nvp_core::Fx::new(nvp_core::FxKind::Particles);
            fx.set("rate", 25_000.0);
            fx.set("lifetime", 2.0);
            fx.set("size_start", 4.0);
            fx.set("size_end", 2.0);
            fx.set("clock", 5.0);
            let mut list = Vec::new();
            let t = Instant::now();
            nvp_core::particles::simulate(&fx, (w as f32, h as f32), &mut list);
            let sim = t.elapsed().as_secs_f64() * 1000.0;
            let (mut doc, f) = filter_doc(w, h, nvp_core::Filter::Fx(fx), false);
            let mut comp = Compositor::new(&ctx.device);
            let on = best_compose(&ctx, &mut comp, &doc, 7);
            doc.layer_mut(f).unwrap().visible = false;
            let off = best_compose(&ctx, &mut comp, &doc, 7);
            println!(
                "{w}x{h} {} particles: simulate {sim:6.2} ms, compose with them {:6.2} ms more",
                list.len(),
                on - off
            );
        }
    }
}

/// Draw cost of a puppet layer whose mesh has 5000 triangles, at 1080p and 4K: full compose +
/// wait with the mesh bent differently every frame, against the same layer without a puppet.
#[test]
#[ignore]
fn puppet_mesh_draw_cost() {
    use nvp_core::rig::{Puppet, PuppetPin};
    for ctx in GpuContext::all_vulkan() {
        println!("adapter: {}", ctx.info);
        for (w, h, side, cell) in [(1920u32, 1080u32, 1000u32, 20u32), (3840, 2160, 2000, 40)] {
            let mut doc = Document::new(w, h, 72.0);
            let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
            doc.pixels_mut(bg)
                .unwrap()
                .fill_rect(0, 0, w, h, [30, 40, 60, 255]);
            let id = doc.add_layer(None, "art", LayerKind::Pixel).unwrap();
            let (x0, y0) = ((w - side) / 2, (h - side) / 2);
            {
                let img = doc.pixels_mut(id).unwrap();
                for k in 0..16u32 {
                    let c = [(k * 40 % 255) as u8, 120, (255 - k * 13 % 255) as u8, 255];
                    img.fill_rect(x0, y0 + k * side / 16, side, side / 16, c);
                }
            }
            let plain = doc.clone();
            let img = doc.pixels(id).unwrap().clone();
            let mut p = Puppet::build(
                [x0 as i32, y0 as i32, side as i32, side as i32],
                cell,
                |x, y| {
                    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                        0
                    } else {
                        img.pixel(x as u32, y as u32)[3]
                    }
                },
            )
            .unwrap();
            let s = side as f32;
            let (fx, fy) = (x0 as f32, y0 as f32);
            p.pins = vec![
                PuppetPin::new(0, [fx + 5.0, fy + 5.0]),
                PuppetPin::new(1, [fx + s - 5.0, fy + 5.0]),
                PuppetPin::new(2, [fx + s * 0.5, fy + s - 5.0]),
            ];
            println!("  {w} x {h}: {} triangles", p.tris.len());
            let mut comp = Compositor::new(&ctx.device);
            let wait = || ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            let time = |comp: &mut Compositor, doc: &Document| {
                comp.compose(&ctx.device, &ctx.queue, doc);
                wait();
                let t = Instant::now();
                comp.compose(&ctx.device, &ctx.queue, doc);
                wait();
                t.elapsed().as_secs_f64() * 1000.0
            };
            let mut base = f64::MAX;
            for _ in 0..10 {
                let mut d = plain.clone();
                let bump = d.pixels_mut(id).unwrap();
                bump.set_pixel(x0, y0, [1, 2, 3, 255]);
                base = base.min(time(&mut comp, &d));
            }
            let mut best = f64::MAX;
            let mut sum = 0.0;
            let n = 30;
            for f in 0..n {
                let mut q = p.clone();
                q.pins[2].pos = [fx + s * 0.5 + f as f32 * 3.0, fy + s - 5.0 - f as f32 * 4.0];
                doc.set_puppet(id, Some(q)).unwrap();
                let ms = time(&mut comp, &doc);
                best = best.min(ms);
                sum += ms;
            }
            println!(
                "  {w} x {h}: plain layer compose {base:.3} ms, puppet {best:.3} ms best, {:.3} ms mean",
                sum / n as f64
            );
        }
    }
}
