//! The presenter's view table (soft proof, greyscale, gamut warning, HDR exposure) draws what the
//! table says, checked by drawing into a small picture and reading it back.
#![allow(clippy::unwrap_used)]

use nvp_core::{Document, LayerKind};
use nvp_gpu::{Compositor, GpuContext, PresentParams, Presenter};

const SIDE: u32 = 64;

/// Draws a 16 x 16 document filled with `rgba` (linear values for a float document), through the
/// presenter with the given table and exposure, and returns the middle pixel (8-bit).
fn shown(
    ctx: &GpuContext,
    float: bool,
    rgba: [f32; 4],
    lut: Option<(u32, Vec<[f32; 4]>)>,
    gamut: bool,
    exposure: f32,
) -> [u8; 4] {
    let mut doc = Document::new(16, 16, 72.0);
    if float {
        doc.set_depth(nvp_core::Depth::F32);
    }
    let id = doc.add_layer(None, "fill", LayerKind::Pixel).unwrap();
    let img = doc.pixels_mut(id).unwrap();
    for y in 0..16 {
        for x in 0..16 {
            img.set_pixel_f32(x, y, rgba);
        }
    }
    let mut presenter = Presenter::new(&ctx.device, wgpu::TextureFormat::Rgba8Unorm);
    presenter.set_view_lut(
        &ctx.device,
        &ctx.queue,
        lut.as_ref().map(|(n, d)| (*n, d.as_slice())),
        gamut,
    );
    let params = PresentParams {
        center_px: [SIDE as f32 / 2.0, SIDE as f32 / 2.0],
        rotation: 0.0,
        scale: 4.0,
        cell_px: 8.0,
        exposure_ev: exposure,
    };
    let data = present(ctx, &doc, &mut presenter, params);
    let at = ((SIDE / 2 * SIDE + SIDE / 2) * 4) as usize;
    [data[at], data[at + 1], data[at + 2], data[at + 3]]
}

/// Composites `doc`, draws it through `presenter` into a `SIDE` x `SIDE` RGBA8 picture and
/// returns its bytes.
fn present(
    ctx: &GpuContext,
    doc: &Document,
    presenter: &mut Presenter,
    params: PresentParams,
) -> Vec<u8> {
    let mut comp = Compositor::new(&ctx.device);
    comp.compose(&ctx.device, &ctx.queue, doc);
    presenter.prepare(
        &ctx.device,
        comp.result().expect("composed"),
        doc.canvas_size(),
        params,
        None,
    );
    let target = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("target"),
        size: wgpu::Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut encoder = ctx.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present test"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        presenter.draw(&mut pass);
    }
    let row = SIDE * 4;
    let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row * SIDE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(SIDE),
            },
        },
        wgpu::Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        },
    );
    ctx.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
    slice.get_mapped_range().unwrap().to_vec()
}

/// An identity-like 2x2x2 table where every colour is turned into `to`, flagged or not.
fn constant(to: [f32; 3], flag: f32) -> (u32, Vec<[f32; 4]>) {
    (2, vec![[to[0], to[1], to[2], flag]; 8])
}

#[test]
fn the_view_table_exposure_and_gamut_warning_reach_the_screen() {
    let contexts = GpuContext::all_vulkan();
    if contexts.is_empty() {
        eprintln!("no Vulkan adapter available: test skipped");
        return;
    }
    for ctx in &contexts {
        eprintln!("adapter: {}", ctx.info);
        let red = [1.0, 0.0, 0.0, 1.0];
        // No table: red stays red.
        let plain = shown(ctx, false, red, None, false, 0.0);
        assert!(plain[0] > 250 && plain[1] < 5 && plain[2] < 5, "{plain:?}");
        // A table that turns everything into mid grey (0.5 encoded = 128).
        let grey = shown(ctx, false, red, Some(constant([0.5; 3], 0.0)), false, 0.0);
        for c in 0..3 {
            assert!((i32::from(grey[c]) - 128).abs() <= 2, "{grey:?}");
        }
        // The same table, flagged as out of gamut: with the warning on the colour is mixed
        // towards the warning grey, with it off it is not.
        let flagged = constant([0.0, 0.0, 1.0], 1.0);
        let off = shown(ctx, false, red, Some(flagged.clone()), false, 0.0);
        assert!(off[2] > 250 && off[0] < 5, "{off:?}");
        let on = shown(ctx, false, red, Some(flagged), true, 0.0);
        assert!(on[0] > 60 && on[2] < 250, "marked: {on:?}");
        // HDR exposure: a float pixel at 0.1 (linear) is dark at 0 EV and brighter at +3 EV.
        let dim = [0.1, 0.1, 0.1, 1.0];
        let a = shown(ctx, true, dim, None, false, 0.0);
        let b = shown(ctx, true, dim, None, false, 3.0);
        assert!(b[0] > a[0] + 40, "{a:?} -> {b:?}");
        // 8 stops: 0.1 * 256 is far above white.
        let c = shown(ctx, true, dim, None, false, 8.0);
        assert_eq!(c[0], 255);
    }
}

fn srgb_decode(v: f32) -> f32 {
    nvp_core::pixels::srgb_decode(v)
}

#[test]
fn edges_over_transparency_have_no_dark_fringe_and_100_percent_is_pixel_exact() {
    let contexts = GpuContext::all_vulkan();
    if contexts.is_empty() {
        eprintln!("no Vulkan adapter available: test skipped");
        return;
    }
    for ctx in &contexts {
        eprintln!("adapter: {}", ctx.info);
        let mut presenter = Presenter::new(&ctx.device, wgpu::TextureFormat::Rgba8Unorm);
        // 1. A white half page next to a half-transparent blue half, seen at 150 % so that
        //    screen pixel x = 32 samples exactly between the last white and the first blue pixel.
        let mut doc = Document::new(8, 8, 72.0);
        let id = doc.add_layer(None, "white", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(id).unwrap();
        img.fill_rect(0, 0, 4, 8, [255, 255, 255, 255]);
        img.fill_rect(4, 0, 4, 8, [40, 128, 255, 128]);
        let params = PresentParams {
            center_px: [32.5, 32.5],
            rotation: 0.0,
            scale: 1.5,
            // One checker cell over the whole target: a known grey behind the picture.
            cell_px: 1000.0,
            exposure_ev: 0.0,
        };
        let data = present(ctx, &doc, &mut presenter, params);
        let at = ((32 * SIDE + 32) * 4) as usize;
        // The premultiplied average (colour 0.5 x white + 0.5 x blue x a2, alpha 0.5 + 0.5 x a2)
        // over the checker's light grey. A filter on straight alpha mixes the colours first and
        // so gets the edge wrong (darker where the transparent side is darker).
        let grey = srgb_decode(0.902);
        let a2 = 128.0 / 255.0;
        let alpha = 0.5 + 0.5 * a2;
        for (ch, code) in [40.0f32, 128.0, 255.0].into_iter().enumerate() {
            let blue = srgb_decode(code / 255.0);
            let pm = 0.5 + 0.5 * blue * a2;
            let want = nvp_core::pixels::srgb_encode(pm + (1.0 - alpha) * grey) * 255.0;
            let mixed = 0.5 * (1.0 + blue) * alpha;
            let straight = nvp_core::pixels::srgb_encode(mixed + (1.0 - alpha) * grey) * 255.0;
            let got = f32::from(data[at + ch]);
            eprintln!(
                "  edge over transparency {ch}: {got} (premultiplied {want:.1}, straight {straight:.1})"
            );
            assert!((got - want).abs() <= 2.0, "channel {ch}: {got} vs {want}");
        }
        // The same edge at 50 % through the mip levels (trilinear by hand): no darker than the
        // two colours it mixes.
        let params = PresentParams {
            scale: 0.75,
            ..params
        };
        let data = present(ctx, &doc, &mut presenter, params);
        // The page covers screen x 29.5..35.5; behind it the target stays black.
        let lowest = (30..35)
            .map(|x| data[((32 * SIDE + x) * 4) as usize])
            .min()
            .unwrap();
        // Nothing darker than the half-transparent blue's red over the grey.
        let floor =
            nvp_core::pixels::srgb_encode(srgb_decode(40.0 / 255.0) * a2 + (1.0 - a2) * grey)
                * 255.0;
        assert!(
            f32::from(lowest) >= floor - 2.0,
            "dark fringe: {lowest} < {floor}"
        );

        // 2. A one pixel black column on white at 100 % with the page centre half a pixel off:
        //    the snapped centre puts it on exactly one screen pixel, at full strength.
        let mut doc = Document::new(8, 8, 72.0);
        let id = doc.add_layer(None, "page", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(id).unwrap();
        img.fill_rect(0, 0, 8, 8, [255, 255, 255, 255]);
        img.fill_rect(4, 0, 1, 8, [0, 0, 0, 255]);
        let center = nvp_gpu::snap_center([32.5, 32.25], (8, 8), 1.0, 0.0);
        assert!((center[0] - 32.5).abs() <= 0.5 && (center[1] - 32.25).abs() <= 0.5);
        assert_eq!((center[0] - 4.0).fract(), 0.0, "{center:?}");
        assert_eq!((center[1] - 4.0).fract(), 0.0, "{center:?}");
        let params = PresentParams {
            center_px: center,
            scale: 1.0,
            ..params
        };
        let data = present(ctx, &doc, &mut presenter, params);
        let col = (center[0] - 4.0) as u32 + 4;
        let px = |x: u32| data[((32 * SIDE + x) * 4) as usize];
        eprintln!(
            "  100 %: {:?}",
            (col - 2..col + 3).map(px).collect::<Vec<_>>()
        );
        assert!(
            px(col) <= 2,
            "the line is not at full strength: {}",
            px(col)
        );
        assert!(px(col - 1) >= 253 && px(col + 1) >= 253);
        // Even a caller that did not snap gets whole texels at 100 % (no half-strength pair).
        let params = PresentParams {
            center_px: [32.5, 32.25],
            ..params
        };
        let data = present(ctx, &doc, &mut presenter, params);
        let row: Vec<u8> = (29..36)
            .map(|x| data[((32 * SIDE + x) * 4) as usize])
            .collect();
        assert!(
            row.iter().all(|&v| v <= 2 || v >= 253) && row.contains(&0),
            "smeared: {row:?}"
        );
        // Any other view is left alone.
        assert_eq!(
            nvp_gpu::snap_center([32.5, 32.25], (8, 8), 1.5, 0.0),
            [32.5, 32.25]
        );
        assert_eq!(
            nvp_gpu::snap_center([32.5, 32.25], (8, 8), 1.0, 0.3),
            [32.5, 32.25]
        );
        let turned = nvp_gpu::snap_center([32.5, 32.25], (7, 8), 1.0, std::f32::consts::TAU);
        assert_eq!(turned, [32.5, 32.0]);
    }
}

#[test]
fn a_fine_checker_zoomed_out_is_mid_grey_in_an_srgb_blended_document() {
    let contexts = GpuContext::all_vulkan();
    if contexts.is_empty() {
        eprintln!("no Vulkan adapter available: test skipped");
        return;
    }
    for ctx in &contexts {
        eprintln!("adapter: {}", ctx.info);
        for space in [nvp_core::BlendSpace::Linear, nvp_core::BlendSpace::Srgb] {
            let mut doc = Document::new(256, 256, 72.0);
            let mut setup = doc.colour().clone();
            setup.blend = space;
            doc.set_colour(setup);
            let id = doc.add_layer(None, "checker", LayerKind::Pixel).unwrap();
            let img = doc.pixels_mut(id).unwrap();
            for y in 0..256 {
                for x in 0..256 {
                    let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                    img.set_pixel(x, y, [v, v, v, 255]);
                }
            }
            let mut presenter = Presenter::new(&ctx.device, wgpu::TextureFormat::Rgba8Unorm);
            // What the canvas does: filter like the composite was blended.
            presenter.set_encoded_filtering(space.is_encoded());
            // A whole mip level (25 %), a zoom between levels (37 %) and one between level 0
            // and 1 (70 %): mixing texels of the checker in every case.
            for scale in [0.25f32, 0.37, 0.7] {
                let params = PresentParams {
                    center_px: [SIDE as f32 / 2.0, SIDE as f32 / 2.0],
                    rotation: 0.0,
                    scale,
                    cell_px: 8.0,
                    exposure_ev: 0.0,
                };
                let data = present(ctx, &doc, &mut presenter, params);
                // Between whole levels the bilinear weights depend on where a screen pixel
                // falls on the texels: average a row of screen pixels (all inside the page).
                let row: Vec<f32> = (20..44)
                    .map(|x| f32::from(data[((SIDE / 2 * SIDE + x) * 4) as usize]))
                    .collect();
                let got = row.iter().sum::<f32>() / row.len() as f32;
                eprintln!("  {space:?} at {scale}: mean {got:.1}");
                if space.is_encoded() {
                    // Encoded mixing: any weights average to the plain mean of the codes.
                    assert!((got - 128.0).abs() <= 4.0, "{space:?} at {scale}: {got}");
                } else {
                    // Linear-light mixing is clearly lighter (188 for an even mix).
                    assert!(got > 170.0, "{space:?} at {scale}: {got}");
                }
            }
        }
    }
}

/// Scene colours that half floats hold exactly (the composite is RGBA16F): dark, mid, bright
/// and far above white, saturated and grey.
const SCENE_COLOURS: [[f32; 3]; 6] = [
    [0.1875, 0.1875, 0.1875],
    [0.75, 0.1875, 0.03125],
    [0.03125, 0.5, 0.25],
    [6.0, 2.5, 0.5],
    [0.0, 0.0, 0.0],
    [40.0, 40.0, 40.0],
];

fn float_doc(rgb: [f32; 3]) -> Document {
    let mut doc = Document::new(16, 16, 72.0);
    doc.set_depth(nvp_core::Depth::F32);
    let id = doc.add_layer(None, "fill", LayerKind::Pixel).unwrap();
    let img = doc.pixels_mut(id).unwrap();
    for y in 0..16 {
        for x in 0..16 {
            img.set_pixel_f32(x, y, [rgb[0], rgb[1], rgb[2], 1.0]);
        }
    }
    doc
}

/// Every view transform drawn by the presenter equals the CPU reference
/// (`SceneView::encode(.., true)`), for every working space, with exposure and gamma, on every
/// adapter.
#[test]
fn view_transforms_on_the_screen_match_the_cpu_reference() {
    use nvp_core::{SceneSetup, ViewSettings, ViewTransform, WorkingSpace};
    let contexts = GpuContext::all_vulkan();
    if contexts.is_empty() {
        eprintln!("no Vulkan adapter available: test skipped");
        return;
    }
    for ctx in &contexts {
        eprintln!("adapter: {}", ctx.info);
        let mut presenter = Presenter::new(&ctx.device, wgpu::TextureFormat::Rgba8Unorm);
        let params = PresentParams {
            center_px: [SIDE as f32 / 2.0, SIDE as f32 / 2.0],
            rotation: 0.0,
            scale: 4.0,
            cell_px: 8.0,
            exposure_ev: 0.0,
        };
        let mut worst = 0i32;
        for transform in ViewTransform::ALL {
            for working in WorkingSpace::ALL {
                for (exposure, gamma) in [(0.0, 1.0), (-1.0, 1.0), (1.5, 1.6)] {
                    let setup = SceneSetup {
                        working,
                        view: ViewSettings {
                            transform,
                            exposure,
                            gamma,
                        },
                    };
                    let view = setup.view();
                    presenter.set_scene_view(&ctx.device, Some(view));
                    for rgb in SCENE_COLOURS {
                        let doc = float_doc(rgb);
                        let data = present(ctx, &doc, &mut presenter, params);
                        let at = ((SIDE / 2 * SIDE + SIDE / 2) * 4) as usize;
                        let want = view.encode(rgb, true);
                        for c in 0..3 {
                            let w = (want[c].clamp(0.0, 1.0) * 255.0).round() as i32;
                            let d = (i32::from(data[at + c]) - w).abs();
                            worst = worst.max(d);
                            assert!(
                                d <= 2,
                                "{transform:?} {working:?} ev {exposure} gamma {gamma} \
                                 {rgb:?}: channel {c} {} vs {w}",
                                data[at + c]
                            );
                        }
                    }
                }
            }
        }
        eprintln!("worst difference {worst} codes");
        // A plain view changes nothing: the same bytes as no view at all.
        let doc = float_doc([0.75, 0.1875, 0.03125]);
        presenter.set_scene_view(&ctx.device, None);
        let a = present(ctx, &doc, &mut presenter, params);
        presenter.set_scene_view(&ctx.device, Some(SceneSetup::default().view()));
        let b = present(ctx, &doc, &mut presenter, params);
        assert_eq!(a, b);
    }
}

/// Video frames of a float document go through its view transform (file values: PQ is the
/// HDR10 signal) and equal the CPU reference.
#[test]
fn video_frames_through_a_view_transform_match_the_cpu_reference() {
    use nvp_core::{SceneSetup, ViewSettings, ViewTransform, WorkingSpace};
    let contexts = GpuContext::all_vulkan();
    if contexts.is_empty() {
        eprintln!("no Vulkan adapter available: test skipped");
        return;
    }
    for ctx in &contexts {
        eprintln!("adapter: {}", ctx.info);
        for transform in ViewTransform::ALL {
            let view = SceneSetup {
                working: WorkingSpace::AcesCg,
                view: ViewSettings {
                    transform,
                    exposure: 0.5,
                    gamma: 1.0,
                },
            }
            .view();
            for rgb in SCENE_COLOURS {
                let doc = float_doc(rgb);
                let mut comp = Compositor::new(&ctx.device);
                comp.compose(&ctx.device, &ctx.queue, &doc);
                let mut reader = nvp_gpu::FrameReader::new(&ctx.device, (16, 16), 1, false);
                reader.set_scene_view(&ctx.device, Some(view));
                assert!(reader.submit(&ctx.device, &ctx.queue, &comp, 0));
                let mut rgba = vec![0u8; 16 * 16 * 4];
                reader
                    .fetch(&ctx.device, 0, &mut rgba, &mut [])
                    .expect("frame");
                let want = view.encode(rgb, false);
                let at = (8 * 16 + 8) * 4;
                for c in 0..3 {
                    let w = (want[c].clamp(0.0, 1.0) * 255.0).round() as i32;
                    assert!(
                        (i32::from(rgba[at + c]) - w).abs() <= 2,
                        "{transform:?} {rgb:?}: {} vs {w}",
                        rgba[at + c]
                    );
                }
            }
        }
    }
}

/// The view transform in the presenter costs (next to) nothing: draw time of a 1080p and a 4K
/// frame with and without it. Run with `cargo test --release -p nvp-gpu --test present --
/// --ignored --nocapture view_transform_cost`.
#[test]
#[ignore = "timing"]
fn view_transform_cost() {
    use nvp_core::{SceneSetup, ViewSettings, ViewTransform, WorkingSpace};
    let contexts = GpuContext::all_vulkan();
    for ctx in contexts.iter().take(1) {
        eprintln!("adapter: {}", ctx.info);
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let mut doc = Document::new(w, h, 72.0);
            doc.set_depth(nvp_core::Depth::F32);
            let id = doc.add_layer(None, "fill", LayerKind::Pixel).unwrap();
            doc.pixels_mut(id)
                .unwrap()
                .fill_rect(0, 0, w, h, [200, 120, 60, 255]);
            let mut comp = Compositor::new(&ctx.device);
            comp.compose(&ctx.device, &ctx.queue, &doc);
            let target = ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("target"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = target.create_view(&Default::default());
            let mut presenter = Presenter::new(&ctx.device, wgpu::TextureFormat::Rgba8Unorm);
            let params = PresentParams {
                center_px: [w as f32 / 2.0, h as f32 / 2.0],
                rotation: 0.0,
                scale: 1.0,
                cell_px: 12.0,
                exposure_ev: 0.0,
            };
            let mut cases: Vec<(String, Option<nvp_core::SceneView>)> = vec![("none".into(), None)];
            for t in ViewTransform::ALL {
                let v = SceneSetup {
                    working: WorkingSpace::AcesCg,
                    view: ViewSettings {
                        transform: t,
                        exposure: 0.5,
                        gamma: 1.0,
                    },
                }
                .view();
                cases.push((t.code().into(), Some(v)));
            }
            for (name, scene) in cases {
                presenter.set_scene_view(&ctx.device, scene);
                let mut best = f64::MAX;
                for _ in 0..30 {
                    presenter.prepare(&ctx.device, comp.result().unwrap(), (w, h), params, None);
                    let start = std::time::Instant::now();
                    let mut encoder = ctx.device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: None,
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        presenter.draw(&mut pass);
                    }
                    ctx.queue.submit([encoder.finish()]);
                    ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok();
                    best = best.min(start.elapsed().as_secs_f64() * 1000.0);
                }
                eprintln!("{w}x{h} view {name}: {best:.3} ms (draw + wait, best of 30)");
            }
        }
    }
}
