//! The GPU compositor must agree with the CPU reference (nvp-raster) on every Vulkan adapter,
//! real GPUs and software rasterizers alike. Skipped (with a message) when there is none.

use nvp_core::{BlendMode, BlendSpace, Document, LayerKind};
use nvp_gpu::{Compositor, GpuContext};
use std::borrow::Cow;
use std::cell::Cell;

thread_local! {
    /// The blend space every test document is drawn in: `run_on_all_adapters` runs each test
    /// once per space (see `nvp_core::BlendSpace`), so the GPU must match the CPU in both.
    static SPACE: Cell<BlendSpace> = const { Cell::new(BlendSpace::Linear) };
}

/// `doc` drawn in the blend space of the current run.
fn in_space(doc: &Document) -> Cow<'_, Document> {
    let sp = SPACE.with(Cell::get);
    if doc.colour().blend == sp {
        return Cow::Borrowed(doc);
    }
    let mut d = doc.clone();
    let mut setup = d.colour().clone();
    setup.blend = sp;
    d.set_colour(setup);
    Cow::Owned(d)
}

/// The current run blends on sRGB-encoded values.
fn srgb_run() -> bool {
    SPACE.with(Cell::get).is_encoded()
}

/// Outliers allowed for a filter or blend mode with hard thresholds (band edges, ties, a
/// division by a small value): on encoded working values the half-float work textures round
/// mid tones about twice as coarsely as linear values (half-float steps of 2^-12 at 0.5 against
/// about 2^-13 for the linear value of that tone), so in an sRGB run up to twice as many pixels
/// (and at least 1 in 2000 values) may land on the other side.
fn threshold_flips(outliers: f32) -> f32 {
    if srgb_run() {
        (outliers * 2.0).max(0.0005)
    } else {
        outliers
    }
}

/// A linear channel value as a working value of the current run, and back.
fn to_work(v: f32) -> f32 {
    if srgb_run() {
        nvp_color::linear_to_srgb(v.clamp(0.0, 1.0))
    } else {
        v
    }
}

fn from_work(v: f32) -> f32 {
    if srgb_run() {
        nvp_color::srgb_to_linear(v.clamp(0.0, 1.0))
    } else {
        v
    }
}

/// The CPU reference, in the blend space of the current run.
fn composite_document(doc: &Document) -> Vec<[f32; 4]> {
    nvp_raster::composite_document(&in_space(doc))
}

const W: u32 = 70; // not a multiple of anything convenient, to exercise edge handling
const H: u32 = 45;

/// The GPU works in RGBA16F, so ill-conditioned modes (burn, dodge, divide) amplify the
/// storage error. What matters is what the user sees: after compositing over mid-grey and
/// encoding to sRGB, GPU and CPU must differ by at most this many 8-bit codes.
const MAX_CODE_DIFF: f32 = 1.5;
const MAX_ALPHA_DIFF: f32 = 2e-3;

fn pattern_a(x: u32, y: u32) -> [u8; 4] {
    [
        (x * 255 / (W - 1)) as u8,
        (y * 255 / (H - 1)) as u8,
        ((x + y) * 255 / (W + H - 2)) as u8,
        if x < 10 { 90 } else { 255 },
    ]
}

fn pattern_b(x: u32, y: u32) -> [u8; 4] {
    [
        255 - (y * 255 / (H - 1)) as u8,
        ((x * 7) % 256) as u8,
        ((x * y) % 256) as u8,
        ((x * 255) / (W - 1)) as u8, // alpha ramp from transparent to opaque
    ]
}

fn paint(doc: &mut Document, layer: nvp_core::LayerId, f: fn(u32, u32) -> [u8; 4]) {
    let img = doc.pixels_mut(layer).expect("pixel layer");
    for y in 0..H {
        for x in 0..W {
            img.set_pixel(x, y, f(x, y));
        }
    }
}

/// Colour as shown over mid-grey, in 8-bit sRGB code values (not rounded).
fn shown(p: &[f32; 4]) -> [f32; 3] {
    std::array::from_fn(|i| {
        let over = p[i] * p[3] + 0.5 * (1.0 - p[3]);
        nvp_color::linear_to_srgb(over) * 255.0
    })
}

/// `outliers`: fraction of pixels allowed to exceed the tolerance. Zero for all continuous
/// modes; Hard Mix is a hard threshold, so a rounding difference right at the threshold flips
/// the whole result for that pixel.
fn compare(label: &str, gpu: &[[f32; 4]], cpu: &[[f32; 4]], outliers: f32) {
    compare_with(label, gpu, cpu, outliers, MAX_ALPHA_DIFF, MAX_CODE_DIFF);
}

fn compare_with(
    label: &str,
    gpu: &[[f32; 4]],
    cpu: &[[f32; 4]],
    outliers: f32,
    max_alpha_diff: f32,
    max_code_diff: f32,
) {
    assert_eq!(gpu.len(), cpu.len(), "{label}: size mismatch");
    let mut worst = 0.0f32;
    let mut bad = 0usize;
    let mut first_bad = String::new();
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        let (x, y) = (i as u32 % W, i as u32 / W);
        assert!(
            (g[3] - c[3]).abs() <= max_alpha_diff,
            "{label}: alpha at ({x}, {y}): gpu {} vs cpu {}",
            g[3],
            c[3]
        );
        let (shown_g, shown_c) = (shown(g), shown(c));
        for ch in 0..3 {
            let d = (shown_g[ch] - shown_c[ch]).abs();
            if d > max_code_diff {
                if bad == 0 {
                    first_bad = format!(
                        "pixel ({x}, {y}) channel {ch}: gpu {} vs cpu {} ({d:.2} codes)",
                        shown_g[ch], shown_c[ch]
                    );
                }
                bad += 1;
            } else {
                worst = worst.max(d);
            }
        }
    }
    let limit = (gpu.len() as f32 * 3.0 * outliers) as usize;
    assert!(
        bad <= limit,
        "{label}: {bad} values off (allowed {limit}); first: {first_bad}"
    );
    eprintln!("  {label}: worst diff {worst:.3} codes, {bad} outliers");
}

fn run_on_all_adapters(mut f: impl FnMut(&GpuContext, &mut Compositor)) {
    let contexts = GpuContext::all_vulkan();
    if contexts.is_empty() {
        eprintln!("no Vulkan adapter available: test skipped");
        return;
    }
    for space in [BlendSpace::Linear, BlendSpace::Srgb] {
        SPACE.with(|c| c.set(space));
        for ctx in &contexts {
            eprintln!("adapter: {} (blend colours in: {space:?})", ctx.info);
            let mut comp = Compositor::new(&ctx.device);
            f(ctx, &mut comp);
        }
    }
    SPACE.with(|c| c.set(BlendSpace::Linear));
}

#[test]
fn every_blend_mode_matches_the_cpu_reference() {
    run_on_all_adapters(|ctx, comp| {
        for mode in BlendMode::ALL {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            paint(&mut doc, top, pattern_b);
            let l = doc.layer_mut(top).unwrap();
            l.blend = mode;
            l.opacity = 0.7;

            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let outliers = if mode == BlendMode::HardMix {
                0.02
            } else if matches!(
                mode,
                BlendMode::ColorBurn | BlendMode::ColorDodge | BlendMode::VividLight
            ) {
                threshold_flips(0.0)
            } else {
                0.0
            };
            compare(mode.label(), &gpu, &composite_document(&doc), outliers);
        }
    });
}

#[test]
fn nested_isolated_groups_with_hidden_layers_match() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let bottom = doc.add_layer(None, "bottom", LayerKind::Pixel).unwrap();
        paint(&mut doc, bottom, pattern_a);

        let outer = doc.add_layer(None, "outer", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(outer), "inner", LayerKind::Group)
            .unwrap();
        let p1 = doc.add_layer(Some(inner), "p1", LayerKind::Pixel).unwrap();
        let p2 = doc.add_layer(Some(inner), "p2", LayerKind::Pixel).unwrap();
        let p3 = doc.add_layer(Some(outer), "p3", LayerKind::Pixel).unwrap();
        let hidden = doc.add_layer(None, "hidden", LayerKind::Pixel).unwrap();
        paint(&mut doc, p1, pattern_b);
        paint(&mut doc, p2, pattern_a);
        paint(&mut doc, p3, pattern_b);
        paint(&mut doc, hidden, pattern_a);

        doc.layer_mut(p2).unwrap().blend = BlendMode::Multiply;
        doc.layer_mut(inner).unwrap().opacity = 0.6;
        doc.layer_mut(inner).unwrap().blend = BlendMode::Screen;
        doc.layer_mut(outer).unwrap().opacity = 0.8;
        doc.layer_mut(outer).unwrap().blend = BlendMode::Overlay;
        doc.layer_mut(p3).unwrap().blend = BlendMode::Luminosity;
        doc.layer_mut(hidden).unwrap().visible = false;

        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare("nested groups", &gpu, &composite_document(&doc), 0.0);
    });
}

#[test]
fn edits_and_undo_reach_the_gpu() {
    use nvp_core::{History, PaintStroke, StrokeRecorder};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(600, 300, 72.0); // spans several tiles
        let layer = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let mut history = History::new();

        // First compose: empty canvas.
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let empty = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(empty.iter().all(|p| p[3] == 0.0));

        // Paint something that creates tiles, record it as one stroke.
        let mut rec = StrokeRecorder::new(layer);
        {
            let img = doc.pixels_mut(layer).unwrap();
            for (x, y) in [(5u32, 5u32), (300, 100), (599, 299)] {
                rec.touch(img, (x / 256, y / 256));
                img.set_pixel(x, y, [255, 255, 255, 255]);
            }
        }
        let stroke: PaintStroke = rec.finish(doc.pixels(layer).unwrap()).unwrap();
        history.record(Box::new(stroke));

        let white = |out: &[[f32; 4]], x: u32, y: u32| out[(y * 600 + x) as usize][3] > 0.99;

        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let painted = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(white(&painted, 5, 5) && white(&painted, 300, 100) && white(&painted, 599, 299));

        // Undo removes the tiles; the GPU copy must be cleared, not left stale.
        history.undo(&mut doc).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let undone = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(
            undone.iter().all(|p| p[3] == 0.0),
            "stale pixels after undo"
        );

        history.redo(&mut doc).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let redone = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(white(&redone, 5, 5) && white(&redone, 599, 299));
    });
}

#[test]
fn png_export_of_the_gpu_canvas_matches_the_cpu_reference() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        paint(&mut doc, top, pattern_b);
        doc.layer_mut(top).unwrap().blend = BlendMode::SoftLight;

        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");

        let path = std::env::temp_dir().join(format!("nvp-gpu-export-{}.png", std::process::id()));
        nvp_io::write_png_linear(&path, W, H, &gpu).unwrap();
        let back = nvp_io::read_image(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!((back.width, back.height), (W, H));

        // What was written, read back as linear, must match the CPU reference.
        let file_pixels: Vec<[f32; 4]> = back
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| nvp_color::rgba8_to_linear(*p))
            .collect();
        // A PNG has 8 bits per channel: allow one code of rounding on top of the GPU error.
        compare_with(
            "png export",
            &file_pixels,
            &composite_document(&doc),
            0.0,
            1.5 / 255.0,
            MAX_CODE_DIFF + 1.0,
        );
    });
}

#[test]
fn sparse_layer_textures_grow_and_match_the_cpu_reference() {
    use nvp_core::{History, StrokeRecorder};
    run_on_all_adapters(|ctx, comp| {
        // 3000x2000 canvas: 12 x 8 tiles. Paint one tile far from the origin first.
        let mut doc = Document::new(3000, 2000, 72.0);
        let layer = doc.add_layer(None, "sparse", LayerKind::Pixel).unwrap();
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        doc.layer_mut(layer).unwrap().blend = BlendMode::Multiply;
        doc.layer_mut(layer).unwrap().opacity = 0.9;
        doc.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 3000, 2000, [200, 220, 240, 255]);
        let order_fix = doc.move_layer(bg, None, 0);
        assert!(order_fix.is_ok());

        doc.pixels_mut(layer)
            .unwrap()
            .fill_rect(2600, 1700, 300, 250, [220, 40, 40, 255]);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let small = comp.layer_texture_bytes();
        let full = 3000u64 * 2000 * 4;
        // `bg` is a full-canvas layer; the sparse layer on top must add only a sliver.
        assert!(
            small - full < full / 20,
            "a few-tile layer must not allocate a canvas-sized texture ({small} vs {full})"
        );

        // Paint again near the origin, then at the far corner: the texture has to grow twice.
        let mut history = History::new();
        let mut rec = StrokeRecorder::new(layer);
        {
            let img = doc.pixels_mut(layer).unwrap();
            for (x, y) in [(10u32, 10u32), (1500, 900), (2999, 1999)] {
                rec.touch(img, (x / 256, y / 256));
                img.fill_rect(
                    x.saturating_sub(5),
                    y.saturating_sub(5),
                    10,
                    10,
                    [30, 60, 200, 255],
                );
            }
        }
        history.record(Box::new(rec.finish(doc.pixels(layer).unwrap()).unwrap()));
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert!(comp.layer_texture_bytes() > small, "texture grew");

        // Reading the canvas back at full size is slow for big images; compare a subset
        // of pixels instead of everything.
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let cpu = composite_document(&doc);
        let sample: Vec<usize> = (0..3000 * 2000).step_by(37).collect();
        let g: Vec<_> = sample.iter().map(|&i| gpu[i]).collect();
        let c: Vec<_> = sample.iter().map(|&i| cpu[i]).collect();
        compare_sized("sparse growth", &g, &c);

        // Undo back to the first state: the grown texture stays, but the content is cleared.
        history.undo(&mut doc).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let cpu = composite_document(&doc);
        let g: Vec<_> = sample.iter().map(|&i| gpu[i]).collect();
        let c: Vec<_> = sample.iter().map(|&i| cpu[i]).collect();
        compare_sized("sparse after undo", &g, &c);
    });
}

fn compare_sized(label: &str, gpu: &[[f32; 4]], cpu: &[[f32; 4]]) {
    let mut worst = 0.0f32;
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        assert!(
            (g[3] - c[3]).abs() <= MAX_ALPHA_DIFF,
            "{label}: alpha at sample {i}"
        );
        let (shown_g, shown_c) = (shown(g), shown(c));
        for ch in 0..3 {
            let d = (shown_g[ch] - shown_c[ch]).abs();
            worst = worst.max(d);
            assert!(
                d <= MAX_CODE_DIFF,
                "{label}: sample {i} channel {ch}: {d:.2} codes"
            );
        }
    }
    eprintln!("  {label}: worst diff {worst:.3} codes");
}

#[test]
fn mip_chain_averages_without_bleeding_colour_from_transparent_pixels() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(64, 64, 72.0);
        let l = doc.add_layer(None, "half", LayerKind::Pixel).unwrap();
        // Left half opaque red, right half fully transparent.
        doc.pixels_mut(l)
            .unwrap()
            .fill_rect(0, 0, 32, 64, [255, 0, 0, 255]);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));

        let ((w, h), top) = comp.read_back_level(&ctx.device, &ctx.queue, 6).unwrap();
        assert_eq!((w, h), (1, 1));
        let p = top[0];
        assert!((p[3] - 0.5).abs() < 0.01, "alpha is the average: {}", p[3]);
        assert!(
            (p[0] - 1.0).abs() < 0.01 && p[1] < 0.01 && p[2] < 0.01,
            "colour stays pure red: {p:?}"
        );

        let ((w, _), mid) = comp.read_back_level(&ctx.device, &ctx.queue, 1).unwrap();
        assert_eq!(w, 32);
        assert!(
            mid[0][3] > 0.99 && mid[31][3] < 0.01,
            "level 1 keeps the edge at the middle"
        );
    });
}

#[test]
fn mip_levels_average_in_the_blend_space_like_the_cpu_reference() {
    run_on_all_adapters(|ctx, comp| {
        // A one-pixel black and white checker with a half transparent band and colours.
        let (w, h) = (64u32, 48u32);
        let mut doc = Document::new(w, h, 72.0);
        let l = doc.add_layer(None, "fine", LayerKind::Pixel).unwrap();
        paint(&mut doc, l, |x, y| {
            if y >= 40 {
                [(x * 4) as u8, 200, 30, ((x * 4) % 256) as u8]
            } else if (x + y) % 2 == 0 {
                [255, 255, 255, 255]
            } else if y < 20 {
                [0, 0, 0, 255]
            } else {
                [20, 90, 230, 128]
            }
        });
        let doc = in_space(&doc);
        comp.compose(&ctx.device, &ctx.queue, &doc);
        let cpu = nvp_raster::composite_document(&doc);
        let sp = doc.blend_space();
        for level in 1..=3u32 {
            let ((lw, lh), gpu) = comp
                .read_back_level(&ctx.device, &ctx.queue, level)
                .unwrap();
            let f = 1u32 << level;
            assert_eq!((lw, lh), (w / f, h / f));
            // Box averages of 2^level x 2^level blocks; repeated halving of the encoded
            // values equals one big box average of them, as long as alpha is 1 or a block's
            // alpha is uniform: true for these rows.
            let reference = nvp_raster::crop_resize_in(
                &cpu,
                w,
                h,
                (0, 0, w, h),
                lw,
                lh,
                Default::default(),
                sp,
            )
            .unwrap();
            compare_sized(&format!("mip level {level}"), &gpu, &reference);
        }
        // The checker seen at half size: mid grey 128 in sRGB documents, 188 in linear ones.
        let ((_, _), half) = comp.read_back_level(&ctx.device, &ctx.queue, 1).unwrap();
        let code = (nvp_color::linear_to_srgb(half[2 * 32 + 3][0]) * 255.0).round();
        let want = if srgb_run() { 128.0 } else { 188.0 };
        assert!(
            (code - want).abs() <= 1.0,
            "half-size checker {code} (want {want})"
        );
    });
}

fn set_mask_pixels(
    m: &mut nvp_core::LayerMask,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    f: fn(u32, u32) -> u8,
) {
    for y in y0..y1 {
        for x in x0..x1 {
            let (key, idx) = ((x / 256, y / 256), ((y % 256) * 256 + x % 256) as usize);
            m.tile_for_edit(key)[idx] = f(x, y);
        }
    }
}

#[test]
fn layer_masks_match_the_cpu_reference_through_edits() {
    use nvp_core::LayerMask;
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 600; // three tile columns, two rows
        const CH: u32 = 300;
        let mut doc = Document::new(CW, CH, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        let group = doc.add_layer(None, "group", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(group), "inner", LayerKind::Pixel)
            .unwrap();
        for (id, f) in [
            (base, pattern_a as fn(u32, u32) -> [u8; 4]),
            (top, pattern_b),
            (inner, pattern_a),
        ] {
            let img = doc.pixels_mut(id).unwrap();
            for y in 0..CH {
                for x in 0..CW {
                    img.set_pixel(x, y, f(x % W, y % H));
                }
            }
        }
        doc.layer_mut(top).unwrap().blend = BlendMode::Multiply;
        doc.layer_mut(inner).unwrap().blend = BlendMode::Screen;
        doc.layer_mut(group).unwrap().opacity = 0.8;

        let check = |label: &str, doc: &Document, comp: &mut Compositor| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(doc);
            let step: Vec<usize> = (0..(CW * CH) as usize).step_by(7).collect();
            let g: Vec<_> = step.iter().map(|&i| gpu[i]).collect();
            let c: Vec<_> = step.iter().map(|&i| cpu[i]).collect();
            compare_sized(label, &g, &c);
        };

        check("no masks", &doc, comp);

        // 1. Reveal-all mask with a soft hole spanning a tile border.
        let mut m = LayerMask::reveal_all(CW, CH);
        set_mask_pixels(&mut m, 200, 50, 400, 150, |x, _| {
            ((x - 200) * 255 / 200) as u8
        });
        doc.set_mask(top, Some(m)).unwrap();
        check("reveal-all with a ramp across a tile border", &doc, comp);

        // 2. Painting elsewhere makes the texture grow; untouched tiles must still read 255.
        set_mask_pixels(doc.mask_mut(top).unwrap(), 5, 5, 20, 20, |_, _| 0);
        check("grown mask keeps its default elsewhere", &doc, comp);

        // 3. Hide-all mask with a window.
        let mut m = LayerMask::hide_all(CW, CH);
        set_mask_pixels(&mut m, 300, 100, 500, 250, |_, y| (y - 100) as u8);
        doc.set_mask(top, Some(m)).unwrap();
        check("hide-all with a window", &doc, comp);

        // 4. Mask on a group.
        doc.set_mask(group, Some(LayerMask::hide_all(CW, CH)))
            .unwrap();
        check("hide-all group (nothing of the group shows)", &doc, comp);
        let mut gm = LayerMask::reveal_all(CW, CH);
        set_mask_pixels(&mut gm, 0, 0, 300, 100, |_, _| 90);
        doc.set_mask(group, Some(gm)).unwrap();
        check("group mask with a darker corner", &doc, comp);

        // 5. Inverting flips the default: the whole GPU texture has to be rebuilt.
        doc.mask_mut(top).unwrap().invert();
        check("inverted mask", &doc, comp);

        // 6. Switching the mask off, and removing it.
        doc.layer_mut(top).unwrap().mask_enabled = false;
        check("mask disabled", &doc, comp);
        doc.layer_mut(top).unwrap().mask_enabled = true;
        doc.set_mask(top, None).unwrap();
        check("mask removed", &doc, comp);

        // 7. A stroke on the mask that is undone: the tile it created must be reset to the
        //    default on the GPU, not left holding the stroke.
        use nvp_core::{History, MaskRecorder};
        doc.set_mask(top, Some(LayerMask::reveal_all(CW, CH)))
            .unwrap();
        check("fresh reveal-all mask", &doc, comp);
        let mut history = History::new();
        let mut rec = MaskRecorder::new(top);
        {
            let m = doc.mask_mut(top).unwrap();
            rec.touch(m, (2, 1));
            set_mask_pixels(m, 520, 270, 560, 290, |_, _| 0);
        }
        history.record(Box::new(rec.finish(doc.mask(top).unwrap()).unwrap()));
        check("after the mask stroke", &doc, comp);
        history.undo(&mut doc).unwrap();
        check("after undoing the mask stroke", &doc, comp);
        history.redo(&mut doc).unwrap();
        check("after redoing it", &doc, comp);
    });
}

#[test]
fn every_adjustment_matches_the_cpu_reference() {
    use nvp_core::adjust::MapStop;
    use nvp_core::{Adjustment, LayerMask};
    let cases = [
        Adjustment::BrightnessContrast {
            brightness: 0.15,
            contrast: 0.4,
        },
        Adjustment::BrightnessContrast {
            brightness: -0.2,
            contrast: -0.5,
        },
        Adjustment::Exposure {
            stops: 1.3,
            offset: 0.02,
            gamma: 1.2,
        },
        Adjustment::Exposure {
            stops: -2.0,
            offset: 0.0,
            gamma: 0.8,
        },
        Adjustment::Levels {
            in_black: 0.1,
            in_white: 0.85,
            gamma: 1.6,
            out_black: 0.05,
            out_white: 0.9,
        },
        Adjustment::Levels {
            in_black: 0.0,
            in_white: 1.0,
            gamma: 1.0,
            out_black: 1.0,
            out_white: 0.0,
        },
        Adjustment::HueSaturation {
            hue: 70.0,
            saturation: 0.4,
            lightness: 0.1,
        },
        Adjustment::HueSaturation {
            hue: -150.0,
            saturation: -0.5,
            lightness: -0.3,
        },
        Adjustment::HueSaturation {
            hue: 0.0,
            saturation: 1.0,
            lightness: 0.0,
        },
        Adjustment::BlackAndWhite {
            red: 0.9,
            green: 0.2,
            blue: 0.6,
        },
        Adjustment::Invert,
        Adjustment::Threshold { level: 0.45 },
        Adjustment::Posterize { levels: 5 },
        Adjustment::Posterize { levels: 2 },
        Adjustment::Vibrance {
            vibrance: 0.8,
            saturation: 0.0,
        },
        Adjustment::Vibrance {
            vibrance: -0.6,
            saturation: 0.3,
        },
        Adjustment::ColorBalance {
            shadows: [0.6, -0.3, 0.2],
            midtones: [-0.4, 0.5, 0.7],
            highlights: [0.1, -0.6, -0.5],
            preserve_luminosity: false,
        },
        Adjustment::ColorBalance {
            shadows: [-0.5, 0.2, 0.6],
            midtones: [0.7, 0.1, -0.6],
            highlights: [0.3, 0.8, -0.2],
            preserve_luminosity: true,
        },
        Adjustment::GradientMap {
            stops: vec![
                MapStop {
                    pos: 0.0,
                    color: [0.1, 0.0, 0.3],
                },
                MapStop {
                    pos: 0.3,
                    color: [0.9, 0.2, 0.1],
                },
                MapStop {
                    pos: 0.7,
                    color: [1.0, 0.8, 0.2],
                },
                MapStop {
                    pos: 1.0,
                    color: [0.95, 1.0, 0.9],
                },
            ],
        },
        Adjustment::GradientMap {
            stops: nvp_core::adjust::default_map(),
        },
        Adjustment::ChannelMixer {
            matrix: [[0.2, 0.9, -0.3], [1.1, -0.2, 0.1], [0.0, 0.4, 0.8]],
            constant: [0.05, -0.1, 0.2],
            monochrome: false,
        },
        Adjustment::ChannelMixer {
            matrix: [[0.4, 0.4, 0.3], [0.0; 3], [0.0; 3]],
            constant: [0.02, 0.0, 0.0],
            monochrome: true,
        },
        Adjustment::PhotoFilter {
            color: [0.925, 0.541, 0.0],
            density: 0.6,
            preserve_luminosity: false,
        },
        Adjustment::PhotoFilter {
            color: [0.0, 0.5, 1.0],
            density: 0.9,
            preserve_luminosity: true,
        },
        Adjustment::LabTone {
            l_gain: 0.25,
            a_shift: -0.3,
            b_shift: 0.4,
            chroma: 0.35,
        },
        Adjustment::LabTone {
            l_gain: -0.4,
            a_shift: 0.2,
            b_shift: -0.2,
            chroma: -0.5,
        },
        Adjustment::SelectiveColour {
            ranges: [
                [-0.6, 0.2, 0.0, 0.0],
                [0.0, 0.5, -0.4, 0.1],
                [0.3, -0.5, 0.4, 0.0],
                [0.0, 0.0, 0.5, -0.2],
                [0.4, 0.4, -0.6, 0.0],
                [-0.3, 0.6, 0.0, 0.2],
                [0.0, 0.0, 0.0, -0.4],
                [0.1, -0.1, 0.2, 0.1],
                [0.0, 0.0, 0.0, 0.5],
            ],
            relative: true,
        },
        Adjustment::SelectiveColour {
            ranges: [
                [0.3, 0.0, -0.2, 0.0],
                [0.0, 0.2, 0.0, 0.1],
                [-0.4, 0.3, 0.0, 0.0],
                [0.0, -0.3, 0.2, 0.0],
                [0.0, 0.0, 0.3, 0.0],
                [0.2, -0.2, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.2],
                [0.0, 0.1, 0.1, -0.1],
                [0.1, 0.1, 0.1, -0.3],
            ],
            relative: false,
        },
        Adjustment::ShadowsHighlights {
            shadows: 0.8,
            highlights: -0.7,
            width: 0.6,
        },
        Adjustment::ShadowsHighlights {
            shadows: -0.5,
            highlights: 0.6,
            width: 0.2,
        },
        Adjustment::Curves {
            master: vec![(0.0, 0.0), (0.25, 0.15), (0.75, 0.85), (1.0, 1.0)],
            red: vec![(0.0, 0.1), (1.0, 1.0)],
            green: vec![(0.0, 0.0), (1.0, 1.0)],
            blue: vec![(0.0, 0.0), (0.5, 0.7), (1.0, 0.9)],
        },
        Adjustment::Curves {
            master: vec![(0.0, 1.0), (0.4, 0.2), (0.6, 0.8), (1.0, 0.0)],
            red: vec![(0.0, 0.0), (1.0, 1.0)],
            green: vec![(0.2, 0.0), (0.8, 1.0)],
            blue: vec![(0.5, 0.5)],
        },
        look_up_table(5, [0.0; 3], [1.0; 3], 1.0),
        look_up_table(9, [0.0; 3], [1.0; 3], 0.6),
        look_up_table(17, [0.1, 0.0, 0.2], [0.9, 1.2, 1.0], 1.0),
    ];
    run_on_all_adapters(|ctx, comp| {
        for adj in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            paint(&mut doc, top, pattern_b);
            // The adjustment sits between two layers: it must change `base` and `top`'s
            // result below it, but not anything above.
            let a = doc
                .add_adjustment_layer(None, adj.label(), adj.clone())
                .unwrap();
            doc.layer_mut(a).unwrap().opacity = 0.85;
            let above = doc.add_layer(None, "above", LayerKind::Pixel).unwrap();
            doc.pixels_mut(above)
                .unwrap()
                .fill_rect(0, 0, 8, 8, [20, 200, 60, 255]);

            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            // Hard thresholds (threshold, posterize) can flip a pixel that sits exactly on a
            // boundary because of f16 storage.
            let outliers = if matches!(
                adj,
                Adjustment::Threshold { .. } | Adjustment::Posterize { .. }
            ) {
                0.02
            } else {
                0.0
            };
            compare(adj.label(), &gpu, &composite_document(&doc), outliers);
        }

        // Masks, groups and hidden adjustment layers.
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let adj = doc
            .add_adjustment_layer(
                None,
                "inv",
                Adjustment::HueSaturation {
                    hue: 90.0,
                    saturation: 0.3,
                    lightness: 0.0,
                },
            )
            .unwrap();
        let mut m = LayerMask::hide_all(W, H);
        for y in 10..30 {
            for x in 5..60 {
                m.tile_for_edit((0, 0))[(y * 256 + x) as usize] = ((x - 5) * 255 / 55) as u8;
            }
        }
        doc.set_mask(adj, Some(m)).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        compare("masked adjustment", &gpu, &composite_document(&doc), 0.0);

        let group = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(group), "inner", LayerKind::Pixel)
            .unwrap();
        paint(&mut doc, inner, pattern_b);
        doc.add_adjustment_layer(Some(group), "inside", Adjustment::Invert)
            .unwrap();
        doc.layer_mut(group).unwrap().opacity = 0.7;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu2 = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        compare(
            "adjustment inside a group",
            &gpu2,
            &composite_document(&doc),
            0.0,
        );
        let _ = gpu;

        doc.layer_mut(adj).unwrap().visible = false;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu3 = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        compare("hidden adjustment", &gpu3, &composite_document(&doc), 0.0);

        // Saturated bright colours under Shadows / Highlights at the default width: the
        // tone mixes luma with the brightest channel, so Highlights reaches neon pink.
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let swatches: [[u8; 4]; 6] = [
            [255, 0x44, 0xeb, 255],
            [255, 0x77, 0xcc, 255],
            [0, 255, 255, 255],
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0xff, 0xe8, 0xff, 255],
        ];
        let step = (W / swatches.len() as u32).max(1);
        for (i, c) in swatches.iter().enumerate() {
            doc.pixels_mut(base)
                .unwrap()
                .fill_rect(i as u32 * step, 0, step, H, *c);
        }
        let before = composite_document(&doc);
        doc.add_adjustment_layer(
            None,
            "sh",
            Adjustment::ShadowsHighlights {
                shadows: 0.4,
                highlights: -1.0,
                width: 0.5,
            },
        )
        .unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu4 = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let cpu4 = composite_document(&doc);
        compare("shadows/highlights on saturated colours", &gpu4, &cpu4, 0.0);
        let pink = (H / 2 * W + step / 2) as usize;
        assert!(
            cpu4[pink][0] < before[pink][0] - 0.1,
            "neon pink is darkened: {:?} -> {:?}",
            before[pink],
            cpu4[pink]
        );
    });
}

/// Shadows, inner shades, overlays and strokes follow the alpha of a shape: checked on a shape
/// with soft and half-transparent parts, away from and touching the canvas edge.
#[test]
fn style_filters_match_the_cpu_reference() {
    use nvp_core::Filter;
    let cases = [
        Filter::DropShadow {
            color: [0.0, 0.0, 0.0],
            opacity: 0.7,
            size: 3.0,
            spread: 0.2,
            dx: 5.0,
            dy: 4.0,
        },
        Filter::DropShadow {
            color: [0.9, 0.1, 0.1],
            opacity: 1.0,
            size: 1.5,
            spread: 0.0,
            dx: -7.4,
            dy: 2.5,
        },
        Filter::InnerShade {
            color: [0.0, 0.0, 0.2],
            opacity: 0.8,
            size: 3.0,
            choke: 0.3,
            dx: 3.0,
            dy: -2.0,
        },
        Filter::InnerShade {
            color: [1.0, 1.0, 0.0],
            opacity: 1.0,
            size: 5.0,
            choke: 0.0,
            dx: 0.0,
            dy: 0.0,
        },
        Filter::ColorOverlay {
            color: [0.2, 0.8, 0.4],
            opacity: 0.55,
        },
        Filter::Stroke {
            color: [1.0, 0.5, 0.0],
            opacity: 0.9,
            width: 4.0,
            position: 0,
        },
        Filter::Stroke {
            color: [0.0, 0.0, 1.0],
            opacity: 1.0,
            width: 3.0,
            position: 1,
        },
        Filter::Stroke {
            color: [0.1, 0.1, 0.1],
            opacity: 0.8,
            width: 7.0,
            position: 2,
        },
        Filter::GradientOverlay {
            from: [1.0, 0.2, 0.0],
            to: [0.0, 0.3, 1.0],
            opacity: 0.8,
            angle: 33.0,
            bounds: [10.0, 6.0, 52.0, 44.0],
        },
        Filter::GradientOverlay {
            from: [0.0, 0.0, 0.0],
            to: [1.0, 1.0, 1.0],
            opacity: 1.0,
            angle: 90.0,
            bounds: [0.0; 4],
        },
        Filter::PatternOverlay {
            kind: 0,
            scale: 9.0,
            angle: 30.0,
            opacity: 0.7,
            color_a: [0.0, 0.0, 0.0],
            color_b: [1.0, 1.0, 0.0],
        },
        Filter::PatternOverlay {
            kind: 1,
            scale: 8.0,
            angle: 0.0,
            opacity: 1.0,
            color_a: [0.2, 0.2, 0.2],
            color_b: [0.9, 0.9, 0.9],
        },
        Filter::PatternOverlay {
            kind: 2,
            scale: 7.0,
            angle: 15.0,
            opacity: 0.9,
            color_a: [0.1, 0.0, 0.3],
            color_b: [1.0, 0.6, 0.0],
        },
        Filter::PatternOverlay {
            kind: 3,
            scale: 10.0,
            angle: -20.0,
            opacity: 0.8,
            color_a: [1.0, 1.0, 1.0],
            color_b: [0.0, 0.0, 0.0],
        },
        Filter::Satin {
            color: [0.0, 0.0, 0.0],
            opacity: 0.7,
            size: 4.0,
            spread: 0.3,
            dx: 6.0,
            dy: -5.0,
        },
        Filter::Bevel {
            highlight: [1.0, 1.0, 1.0],
            shadow: [0.0, 0.0, 0.2],
            highlight_opacity: 0.8,
            shadow_opacity: 0.7,
            size: 3.0,
            depth: 2.0,
            dx: 3.0,
            dy: 2.0,
        },
        Filter::Bevel {
            highlight: [1.0, 0.9, 0.5],
            shadow: [0.3, 0.0, 0.0],
            highlight_opacity: 1.0,
            shadow_opacity: 0.5,
            size: 6.0,
            depth: 4.0,
            dx: -4.0,
            dy: -4.0,
        },
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let shape = doc.add_layer(None, "shape", LayerKind::Pixel).unwrap();
            let img = doc.pixels_mut(shape).unwrap();
            img.fill_rect(12, 8, 30, 24, [200, 60, 90, 255]);
            img.fill_rect(30, 20, 20, 14, [40, 120, 220, 140]);
            img.fill_rect(0, 36, 14, 10, [30, 200, 90, 255]);
            img.fill_rect(20, 12, 4, 4, [0, 0, 0, 0]);
            let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                f.label(),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 2.0,
            );
        }
    });
}

#[test]
fn high_pass_emboss_and_distortions_match_the_cpu_reference() {
    use nvp_core::Filter;
    let cases = [
        Filter::HighPass { radius: 0.5 },
        Filter::HighPass { radius: 3.0 },
        Filter::HighPass { radius: 12.0 },
        Filter::Emboss {
            angle: 135.0,
            depth: 1.0,
        },
        Filter::Emboss {
            angle: -20.0,
            depth: 3.5,
        },
        Filter::Ripple {
            amplitude: 4.0,
            wavelength: 23.0,
            phase: 30.0,
            axis: 0,
        },
        Filter::Ripple {
            amplitude: 9.5,
            wavelength: 40.0,
            phase: -100.0,
            axis: 1,
        },
        Filter::Ripple {
            amplitude: 6.0,
            wavelength: 17.0,
            phase: 200.0,
            axis: 2,
        },
        Filter::Twirl {
            angle: 150.0,
            extent: 0.9,
            cx: 0.5,
            cy: 0.5,
        },
        Filter::Twirl {
            angle: -400.0,
            extent: 0.5,
            cx: 0.2,
            cy: 0.7,
        },
        Filter::Spherize {
            amount: 0.8,
            extent: 0.9,
            cx: 0.5,
            cy: 0.5,
        },
        Filter::Spherize {
            amount: -0.7,
            extent: 0.7,
            cx: 0.7,
            cy: 0.3,
        },
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            paint(&mut doc, top, pattern_b);
            // A hole and a half-transparent patch: the filters must treat alpha like the CPU.
            let img = doc.pixels_mut(top).unwrap();
            img.fill_rect(10, 6, 12, 9, [0, 0, 0, 0]);
            img.fill_rect(34, 18, 14, 12, [220, 40, 60, 120]);
            let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                f.label(),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

#[test]
fn local_contrast_and_clarity_match_the_cpu_reference() {
    use nvp_core::Filter;
    let cases = [
        Filter::LocalContrast {
            radius: 3.0,
            amount: 1.0,
            edges: 0.2,
        },
        Filter::LocalContrast {
            radius: 12.0,
            amount: -0.7,
            edges: 0.5,
        },
        Filter::LocalContrast {
            radius: 30.0,
            amount: 2.0,
            edges: 1.0,
        },
        Filter::Clarity {
            radius: 4.0,
            amount: 1.5,
        },
        Filter::Clarity {
            radius: 20.0,
            amount: -0.5,
        },
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            for blocks in [false, true] {
                let mut doc = Document::new(W, H, 72.0);
                let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
                let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
                if blocks {
                    paint(&mut doc, base, blocks_a);
                    paint(&mut doc, top, blocks_b);
                } else {
                    paint(&mut doc, base, pattern_a);
                    paint(&mut doc, top, pattern_b);
                }
                // A hole and a half-transparent patch: alpha must be weighted like the CPU does.
                let img = doc.pixels_mut(top).unwrap();
                img.fill_rect(10, 6, 12, 9, [0, 0, 0, 0]);
                img.fill_rect(34, 18, 14, 12, [220, 40, 60, 120]);
                let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
                doc.layer_mut(id).unwrap().opacity = 0.9;
                comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
                let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
                compare_with(
                    f.label(),
                    &gpu,
                    &composite_document(&doc),
                    0.0,
                    MAX_ALPHA_DIFF * 2.0,
                    MAX_CODE_DIFF * 3.0,
                );
            }
        }
    });
}

#[test]
fn dust_scratches_matches_the_cpu_reference() {
    use nvp_core::Filter;
    let cases = [
        Filter::DustScratches {
            radius: 1,
            threshold: 0.2,
        },
        Filter::DustScratches {
            radius: 2,
            threshold: 0.05,
        },
        Filter::DustScratches {
            radius: 4,
            threshold: 0.0,
        },
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            paint(&mut doc, top, pattern_b);
            // A hole and a half-transparent patch: the filters must treat alpha like the CPU.
            let img = doc.pixels_mut(top).unwrap();
            img.fill_rect(10, 6, 12, 9, [0, 0, 0, 0]);
            img.fill_rect(34, 18, 14, 12, [220, 40, 60, 120]);
            let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                f.label(),
                &gpu,
                &composite_document(&doc),
                threshold_flips(0.0),
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

fn blocks_a(x: u32, y: u32) -> [u8; 4] {
    let b = (x / 7) * 31 + (y / 5) * 17;
    [
        (b * 37 % 256) as u8,
        (b * 91 % 256) as u8,
        (b * 53 % 256) as u8,
        255,
    ]
}

fn blocks_b(x: u32, y: u32) -> [u8; 4] {
    let b = (x / 9) * 13 + (y / 11) * 29 + 5;
    [
        (b * 67 % 256) as u8,
        (b * 29 % 256) as u8,
        (b * 113 % 256) as u8,
        255,
    ]
}

#[test]
fn oil_paint_matches_the_cpu_reference() {
    use nvp_core::Filter;
    // Flat blocks of different colours: quadrant variances are clearly different (smooth
    // gradients and noise would make near-ties that half-float textures may break differently).
    let cases = [
        Filter::OilPaint { radius: 1 },
        Filter::OilPaint { radius: 3 },
        Filter::OilPaint { radius: 6 },
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, blocks_a);
            paint(&mut doc, top, blocks_b);
            let img = doc.pixels_mut(top).unwrap();
            img.fill_rect(10, 6, 12, 9, [0, 0, 0, 0]);
            let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                f.label(),
                &gpu,
                &composite_document(&doc),
                threshold_flips(0.0),
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

/// Rows of period three: dark, bright, fully transparent. Every 3 x 3 disc of an opaque pixel
/// then holds as many dark as bright votes, so the Cutout tie rule decides every pixel.
fn tie_rows(_x: u32, y: u32) -> [u8; 4] {
    match y % 3 {
        0 => [30, 25, 20, 255],
        1 => [235, 230, 240, 255],
        _ => [90, 160, 220, 0],
    }
}

#[test]
fn cutout_matches_the_cpu_reference() {
    use nvp_core::Filter;
    let cut = |levels, simplicity, fidelity| Filter::Cutout {
        levels,
        simplicity,
        fidelity,
    };
    type Picture = fn(u32, u32) -> [u8; 4];
    let blocks: (Picture, Picture) = (blocks_a, blocks_b);
    let ramps: (Picture, Picture) = (pattern_a, pattern_b);
    // Band edges are hard thresholds. The GPU keeps the backdrop and the horizontal blur in half
    // floats, so a pixel whose brightness lies within about 1e-3 of a band edge can land in the
    // other band and, where the region vote is close, change a region colour. Without
    // smoothing, flat blocks keep every pixel far from the edges (no outliers allowed); with
    // smoothing, the blurred block borders and the ramps cross the edges somewhere, so a few
    // pixels (well under one in a hundred) are allowed.
    let cases = [
        (cut(2, 0.0, 1), blocks, 0.0),
        (cut(6, 0.0, 3), blocks, 0.0),
        (cut(4, 2.0, 2), blocks, 0.01),
        (cut(6, 4.5, 3), blocks, 0.01),
        (cut(8, 10.0, 1), blocks, 0.01),
        (cut(3, 7.0, 2), blocks, 0.01),
        (cut(4, 1.0, 2), ramps, 0.02),
        (cut(7, 3.0, 3), ramps, 0.02),
    ];
    run_on_all_adapters(|ctx, comp| {
        for (f, pictures, outliers) in &cases {
            let outliers = *outliers;
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pictures.0);
            paint(&mut doc, top, pictures.1);
            let img = doc.pixels_mut(top).unwrap();
            img.fill_rect(10, 6, 12, 9, [0, 0, 0, 0]);
            img.fill_rect(34, 18, 14, 12, [220, 40, 60, 120]);
            let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("{f:?}"),
                &gpu,
                &composite_document(&doc),
                threshold_flips(outliers),
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
        // Transparent areas in the backdrop: no vote there, alpha kept, ties to the lowest band.
        // Also a transparent hole in a block picture with no layer under it.
        for (f, picture, outliers) in [
            (cut(2, 0.0, 1), tie_rows as Picture, 0.0),
            (cut(5, 0.0, 3), tie_rows as Picture, 0.0),
            (cut(4, 3.0, 2), blocks_b as Picture, 0.01),
        ] {
            let mut doc = Document::new(W, H, 72.0);
            let only = doc.add_layer(None, "only", LayerKind::Pixel).unwrap();
            paint(&mut doc, only, picture);
            doc.pixels_mut(only)
                .unwrap()
                .fill_rect(20, 10, 15, 12, [0, 0, 0, 0]);
            let id = doc.add_filter_layer(None, f.label(), f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 1.0;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            compare_with(
                &format!("{f:?} over transparency"),
                &gpu,
                &cpu,
                threshold_flips(outliers),
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

/// A cube with a strong, uneven look (rotated and bent channels), so a wrong axis order or a
/// wrong corner shows up.
fn look_up_table(size: usize, lo: [f32; 3], hi: [f32; 3], intensity: f32) -> nvp_core::Adjustment {
    let mut lut = nvp_core::Lut3d::identity(size);
    let n = size;
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let (fr, fg, fb) = (
                    r as f32 / (n - 1) as f32,
                    g as f32 / (n - 1) as f32,
                    b as f32 / (n - 1) as f32,
                );
                let i = (r + n * (g + n * b)) * 3;
                lut.data[i] = (fg * 0.8 + fb * 0.2).clamp(0.0, 1.0);
                lut.data[i + 1] = (fr * fr * 0.9 + 0.05).clamp(0.0, 1.0);
                lut.data[i + 2] = (1.0 - fb * 0.7 + fr * 0.3 * fg).clamp(0.0, 1.0);
            }
        }
    }
    lut.domain_min = lo;
    lut.domain_max = hi;
    nvp_core::Adjustment::Lut3D {
        lut: std::sync::Arc::new(lut),
        intensity,
    }
}

#[test]
fn every_live_filter_matches_the_cpu_reference() {
    use nvp_core::{Filter, LayerMask};
    let cases = [
        Filter::GaussianBlur { radius: 0.4 },
        Filter::GaussianBlur { radius: 3.0 },
        Filter::GaussianBlur { radius: 11.5 },
        Filter::MotionBlur {
            length: 15.0,
            angle: 0.0,
        },
        Filter::MotionBlur {
            length: 21.0,
            angle: 90.0,
        },
        Filter::MotionBlur {
            length: 17.0,
            angle: 33.0,
        },
        Filter::MotionBlur {
            length: 12.0,
            angle: -140.0,
        },
        Filter::UnsharpMask {
            radius: 2.0,
            amount: 1.2,
        },
        Filter::UnsharpMask {
            radius: 6.0,
            amount: 3.0,
        },
        Filter::AddNoise {
            amount: 0.5,
            monochrome: true,
            seed: 7,
        },
        Filter::AddNoise {
            amount: 0.3,
            monochrome: false,
            seed: 123_456,
        },
        Filter::LumaToAlpha,
        Filter::ColourTransform {
            from: nvp_core::WorkingSpace::SrgbLinear,
            to: nvp_core::WorkingSpace::AcesCg,
        },
        Filter::ColourTransform {
            from: nvp_core::WorkingSpace::Rec2020Linear,
            to: nvp_core::WorkingSpace::SrgbLinear,
        },
        Filter::Pixelate { size: 2 },
        Filter::Pixelate { size: 7 },
        Filter::Pixelate { size: 64 },
        Filter::Vignette {
            amount: -0.7,
            radius: 0.3,
            softness: 0.9,
        },
        Filter::Vignette {
            amount: 0.6,
            radius: 0.0,
            softness: 0.0,
        },
        Filter::Median { radius: 1 },
        Filter::Median { radius: 3 },
        Filter::Median { radius: 4 },
        Filter::LensBlur { radius: 1.0 },
        Filter::LensBlur { radius: 5.7 },
        Filter::LensBlur { radius: 12.0 },
        Filter::Bloom {
            threshold: 0.5,
            radius: 4.0,
            intensity: 1.0,
        },
        Filter::Bloom {
            threshold: 0.0,
            radius: 9.0,
            intensity: 2.5,
        },
        Filter::Bloom {
            threshold: 0.9,
            radius: 2.0,
            intensity: 3.0,
        },
        Filter::OuterGlow {
            color: [1.0, 0.8, 0.2],
            opacity: 0.9,
            size: 5.0,
            spread: 0.4,
        },
        Filter::OuterGlow {
            color: [0.0, 0.3, 1.0],
            opacity: 1.0,
            size: 2.0,
            spread: 1.0,
        },
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            paint(&mut doc, top, pattern_b);
            let id = doc.add_filter_layer(None, f.label(), *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            let above = doc.add_layer(None, "above", LayerKind::Pixel).unwrap();
            doc.pixels_mut(above)
                .unwrap()
                .fill_rect(0, 0, 8, 8, [20, 200, 60, 255]);

            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            // Unsharp mask multiplies the half-precision storage error.
            let tolerance = if matches!(
                f,
                Filter::UnsharpMask { .. } | Filter::Bloom { .. } | Filter::OuterGlow { .. }
            ) {
                3.0
            } else {
                MAX_CODE_DIFF
            };
            compare_with(
                f.label(),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                tolerance,
            );
        }

        // Mask, group, hidden layer, identity filter.
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let id = doc
            .add_filter_layer(None, "blur", Filter::GaussianBlur { radius: 4.0 })
            .unwrap();
        let mut m = LayerMask::hide_all(W, H);
        for y in 5..35 {
            for x in 10..50 {
                m.tile_for_edit((0, 0))[(y * 256 + x) as usize] = ((x - 10) * 255 / 40) as u8;
            }
        }
        doc.set_mask(id, Some(m)).unwrap();
        let check = |label: &str, doc: &Document, comp: &mut Compositor| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            compare_with(
                label,
                &gpu,
                &composite_document(doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF,
            );
        };
        check("masked filter", &doc, comp);

        let group = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(group), "inner", LayerKind::Pixel)
            .unwrap();
        paint(&mut doc, inner, pattern_b);
        doc.add_filter_layer(
            Some(group),
            "inside",
            Filter::MotionBlur {
                length: 9.0,
                angle: 20.0,
            },
        )
        .unwrap();
        doc.layer_mut(group).unwrap().opacity = 0.6;
        check("filter inside a group", &doc, comp);

        doc.layer_mut(id).unwrap().visible = false;
        check("hidden filter", &doc, comp);
        doc.layer_mut(id).unwrap().visible = true;
        doc.set_filter(id, Filter::Pixelate { size: 1 }).unwrap();
        check("identity filter", &doc, comp);
    });
}

#[test]
fn transformed_layers_and_masks_match_the_cpu_reference() {
    use nvp_core::{LayerMask, Transform};
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 600;
        const CH: u32 = 300;
        let mut doc = Document::new(CW, CH, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        let group = doc.add_layer(None, "group", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(group), "inner", LayerKind::Pixel)
            .unwrap();
        for (id, f) in [
            (base, pattern_a as fn(u32, u32) -> [u8; 4]),
            (top, pattern_b),
            (inner, pattern_a),
        ] {
            let img = doc.pixels_mut(id).unwrap();
            // Painted only in the middle, so edges against transparency are exercised too.
            for y in 60..240 {
                for x in 90..500 {
                    img.set_pixel(x, y, f(x % W, y % H));
                }
            }
        }
        doc.layer_mut(top).unwrap().blend = BlendMode::Multiply;
        doc.layer_mut(inner).unwrap().blend = BlendMode::Screen;
        doc.layer_mut(group).unwrap().opacity = 0.8;

        let check = |label: &str, doc: &Document, comp: &mut Compositor| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(doc);
            let step: Vec<usize> = (0..(CW * CH) as usize).step_by(5).collect();
            let g: Vec<_> = step.iter().map(|&i| gpu[i]).collect();
            let c: Vec<_> = step.iter().map(|&i| cpu[i]).collect();
            compare_sized(label, &g, &c);
            // The transform must actually change something: never compare identical images.
            cpu
        };

        let plain = check("identity", &doc, comp);

        doc.layer_mut(top).unwrap().transform = Transform::translate(37.0, -22.0);
        let moved = check("whole-pixel move", &doc, comp);
        assert_ne!(plain, moved);

        doc.layer_mut(top).unwrap().transform = Transform::translate(10.5, 3.25);
        check("fractional move", &doc, comp);

        doc.layer_mut(top).unwrap().transform = Transform::rotate_about(27.0, (300.0, 150.0));
        let rotated = check("rotation", &doc, comp);
        assert_ne!(moved, rotated);

        doc.layer_mut(top).unwrap().transform = Transform::scale_about(1.7, 0.6, (300.0, 150.0));
        check("scale", &doc, comp);

        doc.layer_mut(top).unwrap().transform = Transform::scale_about(-1.0, 1.0, (300.0, 150.0));
        check("horizontal flip", &doc, comp);

        // A mask moves with its layer.
        doc.layer_mut(top).unwrap().transform = Transform::rotate_about(-15.0, (300.0, 150.0));
        let mut m = LayerMask::reveal_all(CW, CH);
        set_mask_pixels(&mut m, 200, 50, 400, 150, |x, _| {
            ((x - 200) * 255 / 200) as u8
        });
        doc.set_mask(top, Some(m)).unwrap();
        check("mask follows a rotated layer", &doc, comp);

        // A group's transform applies to its children, and to its own mask.
        doc.layer_mut(group).unwrap().transform =
            Transform::rotate_about(12.0, (250.0, 120.0)).then(Transform::translate(20.0, 5.0));
        check("transformed group", &doc, comp);
        let mut gm = LayerMask::reveal_all(CW, CH);
        set_mask_pixels(&mut gm, 0, 0, 300, 100, |_, _| 90);
        doc.set_mask(group, Some(gm)).unwrap();
        check("transformed group with a mask", &doc, comp);
        doc.layer_mut(inner).unwrap().transform = Transform::translate(-31.0, 17.0);
        check("child moved inside a transformed group", &doc, comp);
    });
}

#[test]
fn layers_larger_than_a_cropped_canvas_match_the_cpu_reference() {
    use nvp_core::{Command, CropCanvas, LayerCrop, LayerMask, Transform};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(700, 400, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(id).unwrap();
        for y in 60..300 {
            for x in 420..680 {
                img.set_pixel(x, y, pattern_a(x % W, y % H));
            }
        }
        let mut m = LayerMask::reveal_all(700, 400);
        set_mask_pixels(&mut m, 500, 100, 600, 200, |x, _| (x - 500) as u8 * 2);
        doc.set_mask(id, Some(m)).unwrap();

        // Cut the canvas down to a window of the picture without touching the layer's storage:
        // tiles of the layer now lie entirely outside the canvas.
        let mut crop = CropCanvas::new(
            (150, 110),
            vec![LayerCrop {
                id,
                transform: Some(Transform::translate(-450.0, -80.0)),
                pixels: None,
                mask: None,
            }],
        );
        crop.apply(&mut doc).unwrap();
        let cpu = composite_document(&doc);
        assert!(cpu.iter().any(|p| p[3] > 0.5), "the window shows something");
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare_sized("cropped canvas, oversized layer", &gpu, &cpu);
    });
}

#[test]
fn mask_view_shows_the_mask_as_grey_and_follows_the_layer() {
    use nvp_core::{LayerMask, Transform};
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 600;
        const CH: u32 = 300;
        let mut doc = Document::new(CW, CH, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let mut m = LayerMask::reveal_all(CW, CH);
        set_mask_pixels(&mut m, 100, 50, 300, 150, |x, _| {
            ((x - 100) * 255 / 200) as u8
        });
        doc.set_mask(id, Some(m.clone())).unwrap();

        let grey = |comp: &mut Compositor, x: u32, y: u32| -> f32 {
            let px = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let p = px[(y * CW + x) as usize];
            assert!((p[3] - 1.0).abs() < 1e-3, "the mask view is opaque");
            shown(&p)[0]
        };
        comp.compose_mask_view(&ctx.device, &ctx.queue, &in_space(&doc), id);
        for (x, y) in [
            (10, 10),
            (150, 100),
            (250, 120),
            (299, 149),
            (400, 200),
            (100, 50),
        ] {
            let want = f32::from(m.value(x, y));
            let got = grey(comp, x, y);
            assert!(
                (got - want).abs() <= MAX_CODE_DIFF,
                "({x}, {y}): {got} vs {want}"
            );
        }

        // Move the layer: its mask moves with it.
        doc.layer_mut(id).unwrap().transform = Transform::translate(40.0, 25.0);
        comp.compose_mask_view(&ctx.device, &ctx.queue, &in_space(&doc), id);
        for (x, y) in [(190, 125), (290, 145), (20, 20)] {
            let want = if x < 40 || y < 25 {
                255.0 // outside the moved mask: its default
            } else {
                f32::from(m.value(x - 40, y - 25))
            };
            let got = grey(comp, x, y);
            assert!(
                (got - want).abs() <= MAX_CODE_DIFF,
                "moved ({x}, {y}): {got} vs {want}"
            );
        }

        // A normal compose afterwards shows the document again.
        doc.layer_mut(id).unwrap().transform = Transform::IDENTITY;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let px = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        assert!(px[0][3] < 1e-3, "an empty layer is transparent again");
    });
}

#[test]
fn a_layer_picture_replaced_by_one_of_another_size_still_matches_the_cpu_reference() {
    use nvp_core::TiledImage;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(600, 400, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let picture = |w: u32, h: u32, v: u8| {
            let mut img = TiledImage::new(w, h);
            img.fill_rect(0, 0, w, h, [v, 100, 200, 255]);
            img
        };
        // A wide picture first (several tile columns), then a narrow tall one, then a wide one.
        for (w, h, v) in [
            (1200, 100, 40),
            (200, 900, 90),
            (700, 300, 140),
            (60, 50, 220),
        ] {
            doc.replace_pixels(id, picture(w, h, v)).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            compare_sized(&format!("picture {w}x{h}"), &gpu, &cpu);
        }
    });
}

#[test]
fn reading_a_region_gives_the_same_pixels_as_the_full_read_and_clips_to_the_canvas() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(600, 400, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        paint(&mut doc, id, pattern_a);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let full = comp.read_back(&ctx.device, &ctx.queue).expect("read back");

        // An ordinary rectangle in the middle (not aligned to anything).
        let (rect, px) = comp
            .read_region(&ctx.device, &ctx.queue, 137, 59, 31, 17)
            .expect("region");
        assert_eq!(rect, (137, 59, 31, 17));
        assert_eq!(px.len(), 31 * 17);
        for y in 0..17usize {
            for x in 0..31usize {
                assert_eq!(px[y * 31 + x], full[(59 + y) * 600 + 137 + x], "({x},{y})");
            }
        }
        // One pixel, and a rectangle hanging over the corner: clipped, not an error.
        let (rect, one) = comp
            .read_region(&ctx.device, &ctx.queue, 599, 399, 1, 1)
            .expect("one");
        assert_eq!((rect, one[0]), ((599, 399, 1, 1), full[399 * 600 + 599]));
        let (rect, corner) = comp
            .read_region(&ctx.device, &ctx.queue, -5, 395, 20, 20)
            .expect("clip");
        assert_eq!(rect, (0, 395, 15, 5));
        assert_eq!(corner.len(), 75);
        assert_eq!(corner[0], full[395 * 600]);
        // Entirely outside: nothing.
        assert!(
            comp.read_region(&ctx.device, &ctx.queue, 700, 10, 5, 5)
                .is_none()
        );
        assert!(
            comp.read_region(&ctx.device, &ctx.queue, 10, 10, 0, 5)
                .is_none()
        );
    });
}

fn detail_doc() -> Document {
    use nvp_core::{LayerMask, Transform};
    let (cw, ch) = (120u32, 80u32);
    let mut doc = Document::new(cw, ch, 72.0);
    let base = doc
        .add_layer(None, "base", LayerKind::Pixel)
        .expect("layer");
    let top = doc.add_layer(None, "top", LayerKind::Pixel).expect("layer");
    let group = doc
        .add_layer(None, "group", LayerKind::Group)
        .expect("layer");
    let inner = doc
        .add_layer(Some(group), "inner", LayerKind::Pixel)
        .expect("layer");
    for (id, f) in [
        (base, pattern_a as fn(u32, u32) -> [u8; 4]),
        (top, pattern_b),
        (inner, pattern_a),
    ] {
        let img = doc.pixels_mut(id).expect("layer");
        for y in 10..70 {
            for x in 15..105 {
                img.set_pixel(x, y, f(x % W, y % H));
            }
        }
    }
    doc.layer_mut(top).expect("layer").blend = BlendMode::Multiply;
    doc.layer_mut(inner).expect("layer").blend = BlendMode::Screen;
    doc.layer_mut(group).expect("layer").opacity = 0.8;
    let mut m = LayerMask::reveal_all(cw, ch);
    set_mask_pixels(&mut m, 30, 20, 90, 60, |x, _| ((x - 30) * 255 / 60) as u8);
    doc.set_mask(top, Some(m)).expect("layer");
    doc.layer_mut(group).expect("layer").transform = Transform::translate(7.0, -3.0);
    doc
}

#[test]
fn a_detail_render_through_a_unit_camera_equals_the_normal_render() {
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = detail_doc();
        for (label, top_transform) in [
            ("plain", Transform::IDENTITY),
            ("rotated layer", Transform::rotate_about(20.0, (60.0, 40.0))),
        ] {
            let top = doc.walk()[1];
            doc.layer_mut(top).unwrap().transform = top_transform;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            let (cw, ch) = doc.canvas_size();
            let view = nvp_gpu::DetailView {
                camera: Transform::IDENTITY,
                size: (cw, ch),
                nearest: false,
            };
            assert!(comp.compose_detail(
                &ctx.device,
                &ctx.queue,
                &in_space(&doc),
                view,
                Vec::new()
            ));
            let (size, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
            assert_eq!(size, (cw, ch));
            compare_sized(label, &detail, &normal);
        }
    });
}

#[test]
fn a_magnified_detail_render_shows_each_pixel_as_a_block_and_keeps_blending() {
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        // Without the soft mask of `detail_doc`: masks are smooth data and are sampled
        // bilinearly in a magnified view (see the next test), so they are not blocks.
        let mut doc = detail_doc();
        let top = doc.walk()[1];
        doc.set_mask(top, None).expect("layer");
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let (cw, ch) = doc.canvas_size();
        // Look at the middle of the canvas at 3x, shifted by whole canvas pixels.
        let (ox, oy) = (20u32, 15u32);
        let (tw, th) = (150u32, 90u32);
        let camera = Transform::translate(-(ox as f32), -(oy as f32)).then(Transform::scale_about(
            3.0,
            3.0,
            (0.0, 0.0),
        ));
        let view = nvp_gpu::DetailView {
            camera,
            size: (tw, th),
            nearest: true,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let mut expected = Vec::new();
        for ty in 0..th {
            for tx in 0..tw {
                let (cx, cy) = (ox + tx / 3, oy + ty / 3);
                expected.push(normal[(cy.min(ch - 1) * cw + cx.min(cw - 1)) as usize]);
            }
        }
        compare_sized("3x nearest", &detail, &expected);
    });
}

/// Regression: the Free Transform options bar grew, the canvas widget
/// got shorter, the app cleared the stale detail render and the next one was drawn into the
/// pooled work textures of the OLD size, so the page showed squashed.
#[test]
fn a_detail_render_after_a_cleared_one_of_another_size_uses_the_new_size() {
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        let doc = detail_doc();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let camera =
            Transform::translate(-20.0, -15.0).then(Transform::scale_about(3.0, 3.0, (0.0, 0.0)));
        let big = nvp_gpu::DetailView {
            camera,
            size: (150, 120),
            nearest: true,
        };
        let small = nvp_gpu::DetailView {
            size: (150, 90),
            ..big
        };
        // Larger first, cleared (the view went stale), then the smaller one. Same camera, so the
        // smaller one is the top rows of the larger one.
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), big, Vec::new()));
        let (_, larger) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let expected = larger[..(small.size.0 * small.size.1) as usize].to_vec();
        comp.clear_detail();
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), small, Vec::new()));
        // The presenter samples the texture by the view's size, so it must be exactly that big.
        let (texture, shown) = comp.detail().expect("a detail render");
        assert_eq!((texture.width(), texture.height()), shown.size);
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        compare_sized("smaller after a cleared larger one", &detail, &expected);
    });
}

#[test]
fn a_mask_is_smooth_in_a_magnified_detail_render_while_the_picture_shows_blocks() {
    use nvp_core::{LayerMask, Transform};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(40, 20, 72.0);
        let id = doc.add_layer(None, "px", LayerKind::Pixel).expect("layer");
        let img = doc.pixels_mut(id).expect("layer");
        for y in 0..20 {
            for x in 0..40 {
                img.set_pixel(x, y, [255, 255, 255, 255]);
            }
        }
        // A hard step at x = 10: hidden left of it, shown from it on.
        let mut m = LayerMask::reveal_all(40, 20);
        set_mask_pixels(&mut m, 0, 0, 10, 20, |_, _| 0);
        doc.set_mask(id, Some(m)).expect("layer");
        let view = nvp_gpu::DetailView {
            camera: Transform::scale_about(3.0, 3.0, (0.0, 0.0)),
            size: (120, 60),
            nearest: true,
        };
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let alpha = |tx: usize| detail[30 * 120 + tx][3];
        // Mask pixel centres are at 9.5 (hidden) and 10.5 (shown): the ramp covers target
        // pixels 28.5 .. 31.5, i.e. thirds at 29 and 30.
        assert!(alpha(27) < 0.01 && alpha(32) > 0.99);
        assert!((alpha(29) - 1.0 / 3.0).abs() < 0.03, "got {}", alpha(29));
        assert!((alpha(30) - 2.0 / 3.0).abs() < 0.03, "got {}", alpha(30));
    });
}

#[test]
fn a_layer_shown_smaller_than_its_pixels_is_not_sampled_nearest_in_a_detail_render() {
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(40, 40, 72.0);
        let id = doc.add_layer(None, "px", LayerKind::Pixel).expect("layer");
        let img = doc.pixels_mut(id).expect("layer");
        for y in 0..40 {
            for x in 0..40 {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                img.set_pixel(x, y, [v, v, v, 255]);
            }
        }
        // Net scale 0.5 (the layer is halved, the camera is the identity): minified.
        doc.layer_mut(id).expect("layer").transform = Transform::scale_about(0.5, 0.5, (0.0, 0.0));
        let view = nvp_gpu::DetailView {
            camera: Transform::IDENTITY,
            size: (40, 40),
            nearest: true,
        };
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let p = detail[8 * 40 + 8];
        // Black and white averaged as working values: half way in the run's blend space.
        assert!(
            (p[0] - from_work(0.5)).abs() < 0.05,
            "a checker shrunk to half is grey, not black or white: {}",
            p[0]
        );
    });
}

#[test]
fn a_colour_overlay_in_a_magnified_detail_render_is_the_same_as_at_one_to_one() {
    // The colour overlay works on each pixel alone, so a detail render may show it (the sharp
    // render is no longer refused for it): through a 3x camera every target pixel must be the
    // canvas pixel it covers, as without the overlay.
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = detail_doc();
        // `top` has a soft mask, which a magnified view samples bilinearly (not as blocks).
        let top = doc.walk()[1];
        doc.set_mask(top, None).expect("layer");
        let base = doc.roots()[0];
        doc.set_effects(
            base,
            Some(nvp_core::LayerEffects {
                color_overlay: Some(nvp_core::Filter::ColorOverlay {
                    color: [0.1, 0.8, 0.3],
                    opacity: 0.6,
                }),
                ..Default::default()
            }),
        )
        .expect("effects");
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let (cw, ch) = doc.canvas_size();
        let (ox, oy) = (20u32, 15u32);
        let (tw, th) = (150u32, 90u32);
        let camera = Transform::translate(-(ox as f32), -(oy as f32)).then(Transform::scale_about(
            3.0,
            3.0,
            (0.0, 0.0),
        ));
        let view = nvp_gpu::DetailView {
            camera,
            size: (tw, th),
            nearest: true,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let mut expected = Vec::new();
        for ty in 0..th {
            for tx in 0..tw {
                let (cx, cy) = (ox + tx / 3, oy + ty / 3);
                expected.push(normal[(cy.min(ch - 1) * cw + cx.min(cw - 1)) as usize]);
            }
        }
        compare_sized("3x nearest with a colour overlay", &detail, &expected);
    });
}

/// The normal render `normal` (canvas `cw` x `ch`) enlarged bilinearly (on premultiplied colour)
/// through a camera that scales by `k` about the origin, as `tw` x `th` target pixels.
fn enlarged(normal: &[[f32; 4]], cw: u32, ch: u32, k: f32, tw: u32, th: u32) -> Vec<[f32; 4]> {
    let at = |x: i32, y: i32| {
        let p = normal
            [(y.clamp(0, ch as i32 - 1) as u32 * cw + x.clamp(0, cw as i32 - 1) as u32) as usize];
        [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
    };
    let mut out = Vec::new();
    for ty in 0..th {
        for tx in 0..tw {
            let (cx, cy) = ((tx as f32 + 0.5) / k - 0.5, (ty as f32 + 0.5) / k - 0.5);
            let (x0, y0) = (cx.floor(), cy.floor());
            let (fx, fy) = (cx - x0, cy - y0);
            let (x0, y0) = (x0 as i32, y0 as i32);
            let mut acc = [0.0f32; 4];
            for (dx, dy, w) in [
                (0, 0, (1.0 - fx) * (1.0 - fy)),
                (1, 0, fx * (1.0 - fy)),
                (0, 1, (1.0 - fx) * fy),
                (1, 1, fx * fy),
            ] {
                let p = at(x0 + dx, y0 + dy);
                for c in 0..4 {
                    acc[c] += w * p[c];
                }
            }
            out.push(if acc[3] > 0.0 {
                [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3]]
            } else {
                [0.0; 4]
            });
        }
    }
    out
}

#[test]
fn a_blur_past_its_kernel_limit_draws_only_its_own_group_coarser_in_a_detail_render() {
    // Regression: one blur layer whose radius times the zoom passed
    // the GPU kernel limit refused the sharp render of the whole document. Now the blurred group
    // is drawn at the largest scale the kernel allows and enlarged, and everything else is drawn
    // at the full scale.
    use nvp_core::{Filter, LayerId, Transform};
    let (cw, ch) = (120u32, 100u32);
    let k = 10.0f32;
    let (tw, th) = (1200u32, 1000u32);
    let fill = |doc: &mut Document, id: LayerId, r: (u32, u32, u32, u32), c: [u8; 4]| {
        let img = doc.pixels_mut(id).expect("layer");
        for y in r.1..r.3 {
            for x in r.0..r.2 {
                img.set_pixel(x, y, c);
            }
        }
    };
    let mut doc = Document::new(cw, ch, 72.0);
    let group = doc
        .add_layer(None, "nebula", LayerKind::Group)
        .expect("layer");
    let cloud = doc
        .add_layer(Some(group), "cloud", LayerKind::Pixel)
        .expect("layer");
    fill(&mut doc, cloud, (50, 40, 70, 60), [230, 40, 20, 255]);
    doc.add_filter_layer(Some(group), "blur", Filter::GaussianBlur { radius: 12.0 })
        .expect("layer");
    let logo = doc
        .add_layer(None, "logo", LayerKind::Pixel)
        .expect("layer");
    fill(&mut doc, logo, (90, 10, 100, 20), [255, 255, 255, 255]);
    let view = nvp_gpu::DetailView {
        camera: Transform::scale_about(k, k, (0.0, 0.0)),
        size: (tw, th),
        nearest: true,
    };
    let plan = nvp_gpu::detail_plan(&doc, view).expect("a detail render is possible");
    assert!(plan.is_reduced(), "12 px x 10 passes the kernel limit");
    let coarse = plan.view_for(cloud, view);
    assert_eq!(plan.view_for(logo, view).camera, view.camera);
    run_on_all_adapters(|ctx, comp| {
        // The blurred group alone: the enlarged coarse render must match the 1x render enlarged
        // (the blur is far smoother than either step).
        doc.layer_mut(logo).expect("layer").visible = false;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let ((w, h), detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        assert_eq!((w, h), (tw, th));
        let expected = enlarged(&normal, cw, ch, k, tw, th);
        compare_with("blurred group, coarse", &detail, &expected, 0.0, 0.01, 2.0);

        // A picture of a layer inside the coarse part is made for the coarse view (the program
        // does that through the same plan); placed there it gives the same result.
        let cam = coarse.camera;
        let (x0, y0) = cam.apply((50.0, 40.0));
        let (x1, y1) = cam.apply((70.0, 60.0));
        let (px0, py0) = (x0.floor() as i32, y0.floor() as i32);
        let (pw, ph) = (
            (x1.ceil() as i32 - px0) as u32,
            (y1.ceil() as i32 - py0) as u32,
        );
        let mut rgba = Vec::new();
        for y in 0..ph {
            for x in 0..pw {
                // Coverage of the rectangle per picture pixel (soft edges like a shape's).
                let (gx, gy) = ((px0 + x as i32) as f32, (py0 + y as i32) as f32);
                let cx = (gx + 1.0).min(x1) - gx.max(x0);
                let cy = (gy + 1.0).min(y1) - gy.max(y0);
                let a = (cx.clamp(0.0, 1.0) * cy.clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba.extend([230, 40, 20, a]);
            }
        }
        let picture = nvp_gpu::DetailPicture {
            id: cloud,
            origin: (px0, py0),
            size: (pw, ph),
            rgba,
            pieces: Vec::new(),
        };
        assert!(comp.compose_detail(
            &ctx.device,
            &ctx.queue,
            &in_space(&doc),
            view,
            vec![picture]
        ));
        let (_, with_picture) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        compare_with("coarse picture", &with_picture, &expected, 0.0, 0.01, 2.0);

        // The logo above the group is drawn at the full scale: its pixels are hard 10 x 10
        // blocks, not smeared by the enlargement of the part below.
        doc.layer_mut(logo).expect("layer").visible = true;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let at = |x: u32, y: u32| detail[(y * tw + x) as usize];
        for y in [102u32, 150, 197] {
            assert_eq!(
                at(900, y),
                [1.0, 1.0, 1.0, 1.0],
                "inside the logo's left column"
            );
            assert_eq!(
                at(999, y),
                [1.0, 1.0, 1.0, 1.0],
                "inside the logo's right column"
            );
            assert!(at(899, y)[3] < 0.01, "left of the logo: {:?}", at(899, y));
            assert!(
                at(1000, y)[3] < 0.01,
                "right of the logo: {:?}",
                at(1000, y)
            );
        }

        // The same with the blur at the top level: only the layers up to it are coarse, the
        // logo above it is not.
        let mut flat = Document::new(cw, ch, 72.0);
        let cloud = flat
            .add_layer(None, "cloud", LayerKind::Pixel)
            .expect("layer");
        fill(&mut flat, cloud, (50, 40, 70, 60), [230, 40, 20, 255]);
        flat.add_filter_layer(None, "blur", Filter::GaussianBlur { radius: 12.0 })
            .expect("layer");
        let logo = flat
            .add_layer(None, "logo", LayerKind::Pixel)
            .expect("layer");
        fill(&mut flat, logo, (90, 10, 100, 20), [255, 255, 255, 255]);
        assert!(nvp_gpu::detail_plan(&flat, view).is_some_and(|p| p.is_reduced()));
        comp.compose(&ctx.device, &ctx.queue, &in_space(&flat));
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&flat), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let at = |x: u32, y: u32| detail[(y * tw + x) as usize];
        for y in [102u32, 150, 197] {
            assert_eq!(
                at(900, y),
                [1.0, 1.0, 1.0, 1.0],
                "top level: logo's left column"
            );
            assert!(at(899, y)[3] < 0.01, "top level: left of the logo");
        }
    });
}

/// Largest difference (premultiplied, 0..1) between `a` and `b` over the target pixels `keep`
/// accepts, and where it is.
fn worst_where(
    a: &[[f32; 4]],
    b: &[[f32; 4]],
    tw: u32,
    keep: impl Fn(u32, u32) -> bool,
) -> (f32, (u32, u32)) {
    let mut worst = (0.0f32, (0, 0));
    for (i, (p, q)) in a.iter().zip(b).enumerate() {
        let (x, y) = (i as u32 % tw, i as u32 / tw);
        if !keep(x, y) {
            continue;
        }
        for c in 0..4 {
            let (u, v) = if c == 3 {
                (p[3], q[3])
            } else {
                (p[c] * p[3], q[c] * q[3])
            };
            if (u - v).abs() > worst.0 {
                worst = ((u - v).abs(), (x, y));
            }
        }
    }
    worst
}

#[test]
fn a_glow_past_its_kernel_limit_is_drawn_coarse_behind_a_sharp_layer_in_a_detail_render() {
    // Stars under a big outer glow: above the glow's limit the stars themselves were
    // drawn coarse with it (soft edges). Now only the effects are drawn coarse (effect only) and
    // the layer is drawn at full scale in front of them.
    //
    // Size 99.9 puts the coarse scale at 100 / 99.9 x 0.999 = 1.0, so the coarse effects are the
    // 1x render's and the expected picture away from the shape is the 1x render enlarged.
    use nvp_core::{Filter, LayerEffects, OuterGlow, Transform};
    let (cw, ch) = (200u32, 150u32);
    let k = 2.0f32;
    let (tw, th) = (400u32, 300u32);
    let (x0, y0, x1, y1) = (60u32, 40u32, 140u32, 110u32);
    let mut doc = Document::new(cw, ch, 72.0);
    let shape = doc
        .add_layer(None, "shape", LayerKind::Pixel)
        .expect("layer");
    {
        let img = doc.pixels_mut(shape).expect("layer");
        for y in y0..y1 {
            for x in x0..x1 {
                img.set_pixel(x, y, [255, 0, 0, 255]);
            }
        }
    }
    // A glow and a shadow: the shadow is made from the shape AND the glow, so the effect-only
    // passes must see the shape (the auxiliary texture) to get it right.
    doc.set_effects(
        shape,
        Some(LayerEffects {
            outer_glow: Some(OuterGlow {
                color: [0.0, 0.0, 1.0],
                opacity: 0.6,
                size: 99.9,
                spread: 0.5,
            }),
            drop_shadow: Some(Filter::DropShadow {
                color: [0.0, 1.0, 0.0],
                opacity: 0.8,
                size: 99.9,
                spread: 0.5,
                dx: 20.0,
                dy: 10.0,
            }),
            ..Default::default()
        }),
    )
    .expect("effects");
    let view = nvp_gpu::DetailView {
        camera: Transform::scale_about(k, k, (0.0, 0.0)),
        size: (tw, th),
        nearest: true,
    };
    let plan = nvp_gpu::detail_plan(&doc, view).expect("a detail render is possible");
    assert!(plan.has_split(), "the effects are drawn alone");
    assert_eq!(
        plan.view_for(shape, view).camera,
        view.camera,
        "the shape is sharp"
    );
    let inside = |x: u32, y: u32| {
        let (cx, cy) = (x / 2, y / 2);
        (x0..x1).contains(&cx) && (y0..y1).contains(&cy)
    };
    run_on_all_adapters(|ctx, comp| {
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let ((w, h), detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        assert_eq!((w, h), (tw, th));
        let at = |x: u32, y: u32| detail[(y * tw + x) as usize];
        // Every target pixel of the shape is the shape's own colour, up to its edge: hard 2 x 2
        // blocks, not the enlarged soft edge of a coarse shape.
        let (worst, place) = worst_where(
            &detail,
            &vec![[1.0, 0.0, 0.0, 1.0]; detail.len()],
            tw,
            inside,
        );
        assert!(worst < 2e-3, "inside the shape: {worst} at {place:?}");
        // Right outside the shape there is only glow and shadow: no red from a coarse copy of
        // the shape smeared over the edge.
        for y in [2 * y0 + 3, 150, 2 * y1 - 3] {
            for x in [2 * x0 - 1, 2 * x1] {
                let p = at(x, y);
                assert!(
                    p[0] * p[3] < 2e-3,
                    "red next to the edge at ({x}, {y}): {p:?}"
                );
                assert!(p[3] > 0.3, "the glow is there at ({x}, {y}): {p:?}");
            }
        }
        // Away from the shape the effects are the 1x render's, enlarged.
        let expected = enlarged(&normal, cw, ch, k, tw, th);
        let away = |x: u32, y: u32| {
            let (cx, cy) = (x as f32 / k, y as f32 / k);
            cx < x0 as f32 - 2.0
                || cx > x1 as f32 + 2.0
                || cy < y0 as f32 - 2.0
                || cy > y1 as f32 + 2.0
        };
        let (worst, place) = worst_where(&detail, &expected, tw, away);
        assert!(
            worst < 0.01,
            "glow and shadow away from the shape: {worst} at {place:?}"
        );
    });
}

#[test]
fn a_filter_on_single_canvas_pixels_only_draws_its_own_group_as_the_1x_render() {
    // Before, one visible pixelate (or emboss, median, ...) layer refused the sharp render of
    // the whole page. Now its group is drawn on the canvas pixel grid (as the 1x render does)
    // and enlarged; the layers above it are drawn at full scale.
    use nvp_core::{Filter, LayerId, Transform};
    let (cw, ch) = (120u32, 100u32);
    let k = 6.0f32;
    let (tw, th) = (720u32, 600u32);
    let fill = |doc: &mut Document, id: LayerId, r: (u32, u32, u32, u32), c: [u8; 4]| {
        let img = doc.pixels_mut(id).expect("layer");
        for y in r.1..r.3 {
            for x in r.0..r.2 {
                img.set_pixel(x, y, c);
            }
        }
    };
    let mut doc = Document::new(cw, ch, 72.0);
    let group = doc
        .add_layer(None, "mosaic", LayerKind::Group)
        .expect("layer");
    let cloud = doc
        .add_layer(Some(group), "cloud", LayerKind::Pixel)
        .expect("layer");
    paint(&mut doc, cloud, pattern_a);
    doc.add_filter_layer(Some(group), "pixelate", Filter::Pixelate { size: 7 })
        .expect("layer");
    doc.add_filter_layer(
        Some(group),
        "emboss",
        Filter::default_for("emboss").expect("emboss"),
    )
    .expect("layer");
    let logo = doc
        .add_layer(None, "logo", LayerKind::Pixel)
        .expect("layer");
    fill(&mut doc, logo, (90, 10, 100, 20), [255, 255, 255, 255]);
    // A view moved by parts of a canvas pixel too.
    let camera = Transform::scale_about(k, k, (0.0, 0.0)).then(Transform::translate(3.3, -2.6));
    let view = nvp_gpu::DetailView {
        camera,
        size: (tw, th),
        nearest: true,
    };
    let plan = nvp_gpu::detail_plan(&doc, view).expect("a detail render is possible");
    assert!(nvp_gpu::is_canvas_grid(plan.view_for(cloud, view)));
    assert_eq!(plan.view_for(logo, view).camera, camera);
    run_on_all_adapters(|ctx, comp| {
        doc.layer_mut(logo).expect("layer").visible = false;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        // The 1x render enlarged through the camera (bilinear on premultiplied colour).
        let shifted: Vec<[f32; 4]> = {
            let mut moved = vec![[0.0f32; 4]; (tw * th) as usize];
            let at = |x: i32, y: i32| {
                let p = normal[(y.clamp(0, ch as i32 - 1) as u32 * cw
                    + x.clamp(0, cw as i32 - 1) as u32) as usize];
                // Enlarged as working values (encoded in an sRGB run).
                [
                    to_work(p[0]) * p[3],
                    to_work(p[1]) * p[3],
                    to_work(p[2]) * p[3],
                    p[3],
                ]
            };
            for ty in 0..th {
                for tx in 0..tw {
                    let cx = (tx as f32 + 0.5 - 3.3) / k - 0.5;
                    let cy = (ty as f32 + 0.5 + 2.6) / k - 0.5;
                    let (fx0, fy0) = (cx.floor(), cy.floor());
                    let (fx, fy) = (cx - fx0, cy - fy0);
                    let (ix, iy) = (fx0 as i32, fy0 as i32);
                    let mut acc = [0.0f32; 4];
                    for (dx, dy, w) in [
                        (0, 0, (1.0 - fx) * (1.0 - fy)),
                        (1, 0, fx * (1.0 - fy)),
                        (0, 1, (1.0 - fx) * fy),
                        (1, 1, fx * fy),
                    ] {
                        // Outside the canvas the 1x render has nothing.
                        let (sx, sy) = (ix + dx, iy + dy);
                        if sx < 0 || sy < 0 || sx >= cw as i32 || sy >= ch as i32 {
                            continue;
                        }
                        let p = at(sx, sy);
                        for c in 0..4 {
                            acc[c] += w * p[c];
                        }
                    }
                    moved[(ty * tw + tx) as usize] = if acc[3] > 0.0 {
                        [
                            from_work(acc[0] / acc[3]),
                            from_work(acc[1] / acc[3]),
                            from_work(acc[2] / acc[3]),
                            acc[3],
                        ]
                    } else {
                        [0.0; 4]
                    };
                }
            }
            moved
        };
        let (worst, place) = worst_where(&detail, &shifted, tw, |_, _| true);
        assert!(
            worst < 0.01,
            "pixelated group as the 1x render, enlarged: {worst} at {place:?}"
        );

        // The logo above the group is drawn at full scale: hard 6 x 6 blocks.
        doc.layer_mut(logo).expect("layer").visible = true;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let at = |x: u32, y: u32| detail[(y * tw + x) as usize];
        // Canvas x 90 starts at target 90 x 6 + 3.3 = 543.3: pixel 544 is inside, 542 outside.
        for y in [70u32, 100, 115] {
            assert_eq!(at(544, y), [1.0, 1.0, 1.0, 1.0], "inside the logo at y {y}");
            assert_ne!(
                at(542, y),
                [1.0, 1.0, 1.0, 1.0],
                "left of the logo at y {y}"
            );
        }
    });
}

/// A small pixel-art scene (48 x 36) with every canvas pixel drawn as a `k` x `k` block, and the
/// given layer styles. With `k` = 1 it is the scene, with `k` = 3 the same scene already
/// magnified by nearest-neighbour sampling.
fn style_scene(k: u32, effects: nvp_core::LayerEffects) -> Document {
    let (w, h) = (48u32, 36u32);
    let mut doc = Document::new(w * k, h * k, 72.0);
    let layer = doc.add_layer(None, "art", LayerKind::Pixel).expect("layer");
    let img = doc.pixels_mut(layer).expect("layer");
    for y in 0..h {
        for x in 0..w {
            let px = if (12..34).contains(&x) && (9..26).contains(&y) {
                [(x * 9) as u8, (y * 7) as u8, 200 - x as u8, 255]
            } else if (36..40).contains(&x) && (5..30).contains(&y) {
                [240, 90, 30, 128]
            } else {
                continue;
            };
            for by in 0..k {
                for bx in 0..k {
                    img.set_pixel(x * k + bx, y * k + by, px);
                }
            }
        }
    }
    doc.set_effects(layer, Some(effects)).expect("effects");
    doc
}

/// The layer styles of `style_scene` for scale `k`: the sizes, offsets and widths are what the
/// 1x scene has, times `k`.
fn scaled_styles(which: &str, k: f32) -> nvp_core::LayerEffects {
    use nvp_core::Filter;
    let mut fx = nvp_core::LayerEffects::default();
    match which {
        "drop_shadow" => {
            fx.drop_shadow = Some(Filter::DropShadow {
                color: [0.1, 0.0, 0.3],
                opacity: 0.8,
                size: 2.0 * k,
                spread: 0.2,
                dx: 3.0 * k,
                dy: -2.0 * k,
            })
        }
        "inner_shadow" => {
            fx.inner_shadow = Some(Filter::InnerShade {
                color: [0.0, 0.0, 0.0],
                opacity: 0.7,
                size: 2.0 * k,
                choke: 0.1,
                dx: -2.0 * k,
                dy: 3.0 * k,
            })
        }
        "stroke_outside" | "stroke_inside" | "stroke_centre" => {
            let position = match which {
                "stroke_outside" => 0,
                "stroke_inside" => 1,
                _ => 2,
            };
            fx.stroke = Some(Filter::Stroke {
                color: [1.0, 0.9, 0.0],
                opacity: 0.9,
                width: 2.0 * k,
                position,
            })
        }
        "satin" => {
            fx.satin = Some(Filter::Satin {
                color: [0.0, 0.2, 0.0],
                opacity: 0.8,
                size: 2.0 * k,
                spread: 0.3,
                dx: 3.0 * k,
                dy: 2.0 * k,
            })
        }
        "bevel" => {
            fx.bevel = Some(Filter::Bevel {
                highlight: [1.0, 1.0, 1.0],
                shadow: [0.0, 0.0, 0.2],
                highlight_opacity: 0.8,
                shadow_opacity: 0.8,
                size: 2.0 * k,
                depth: 1.0,
                dx: 2.0 * k,
                dy: 2.0 * k,
            })
        }
        _ => unreachable!(),
    }
    fx
}

const STYLE_CASES: [&str; 7] = [
    "drop_shadow",
    "inner_shadow",
    "stroke_outside",
    "stroke_inside",
    "stroke_centre",
    "satin",
    "bevel",
];

#[test]
fn layer_styles_in_a_magnified_detail_render_equal_the_scaled_scene() {
    // The scene at 1x, looked at through a 3x camera, must equal the scene made 3 times larger
    // with 3 times larger sizes, offsets and widths (the blocks are the same pixels either way).
    use nvp_core::Transform;
    let k = 3u32;
    run_on_all_adapters(|ctx, comp| {
        for case in STYLE_CASES {
            let small = style_scene(1, scaled_styles(case, 1.0));
            let big = style_scene(k, scaled_styles(case, k as f32));
            comp.compose(&ctx.device, &ctx.queue, &in_space(&big));
            let expected = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            let view = nvp_gpu::DetailView {
                camera: Transform::scale_about(k as f32, k as f32, (0.0, 0.0)),
                size: (48 * k, 36 * k),
                nearest: true,
            };
            assert!(comp.compose_detail(
                &ctx.device,
                &ctx.queue,
                &in_space(&small),
                view,
                Vec::new()
            ));
            let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
            compare_sized(&format!("{case} at 3x"), &detail, &expected);
        }
    });
}

#[test]
fn layer_style_offsets_turn_with_the_detail_camera() {
    // A camera that scales by 2 and turns by 90 degrees: the offsets of the styles must turn too.
    use nvp_core::Transform;
    let k = 2u32;
    run_on_all_adapters(|ctx, comp| {
        for case in ["drop_shadow", "inner_shadow", "satin", "bevel"] {
            let small = style_scene(1, scaled_styles(case, 1.0));
            let big = style_scene(k, scaled_styles(case, k as f32));
            comp.compose(&ctx.device, &ctx.queue, &in_space(&big));
            let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            let (bw, bh) = (48 * k, 36 * k);
            // (x, y) -> (-y, x), then moved right by the height so the picture stays in view.
            let camera = Transform::scale_about(k as f32, k as f32, (0.0, 0.0))
                .then(Transform::rotate_about(90.0, (0.0, 0.0)))
                .then(Transform::translate(bh as f32, 0.0));
            let view = nvp_gpu::DetailView {
                camera,
                size: (bh, bw),
                nearest: true,
            };
            assert!(comp.compose_detail(
                &ctx.device,
                &ctx.queue,
                &in_space(&small),
                view,
                Vec::new()
            ));
            let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
            let mut expected = Vec::new();
            for ty in 0..bw {
                for tx in 0..bh {
                    expected.push(normal[((bh - 1 - tx) * bw + ty) as usize]);
                }
            }
            compare_sized(&format!("{case} turned"), &detail, &expected);
        }
    });
}

/// `detail_doc` with a masked invert adjustment on top, and a blur layer of its own.
fn detail_doc_with_effects(blur: bool) -> Document {
    use nvp_core::{Adjustment, Filter, LayerMask};
    let mut doc = detail_doc();
    let (cw, ch) = doc.canvas_size();
    let adj = doc
        .add_adjustment_layer(None, "invert", Adjustment::Invert)
        .expect("layer");
    let mut m = LayerMask::hide_all(cw, ch);
    set_mask_pixels(&mut m, 40, 25, 80, 55, |x, _| ((x - 40) * 255 / 40) as u8);
    doc.set_mask(adj, Some(m)).expect("layer");
    if blur {
        let f = doc
            .add_filter_layer(None, "blur", Filter::GaussianBlur { radius: 2.0 })
            .expect("layer");
        let mut m = LayerMask::hide_all(cw, ch);
        set_mask_pixels(&mut m, 10, 10, 70, 70, |_, _| 255);
        doc.set_mask(f, Some(m)).expect("layer");
    }
    doc
}

#[test]
fn masks_of_adjustment_and_filter_layers_follow_the_detail_camera() {
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        let doc = detail_doc_with_effects(true);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let (cw, ch) = doc.canvas_size();
        let view = nvp_gpu::DetailView {
            camera: Transform::IDENTITY,
            size: (cw, ch),
            nearest: false,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        compare_sized("unit camera with effects", &detail, &normal);

        // At 3x, the masked invert alone is a per-pixel effect: each canvas pixel becomes a
        // block with the same result.
        let mut doc = detail_doc_with_effects(false);
        // `top` has a soft mask, which a magnified view samples bilinearly (not as blocks).
        let top = doc.walk()[1];
        doc.set_mask(top, None).expect("layer");
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let (ox, oy, tw, th) = (20u32, 15u32, 150u32, 90u32);
        let camera = Transform::translate(-(ox as f32), -(oy as f32)).then(Transform::scale_about(
            3.0,
            3.0,
            (0.0, 0.0),
        ));
        let view = nvp_gpu::DetailView {
            camera,
            size: (tw, th),
            nearest: true,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let mut expected = Vec::new();
        for ty in 0..th {
            for tx in 0..tw {
                let (cx, cy) = (ox + tx / 3, oy + ty / 3);
                expected.push(normal[(cy.min(ch - 1) * cw + cx.min(cw - 1)) as usize]);
            }
        }
        compare_sized("3x masked adjustment", &detail, &expected);

        // A blur scales with the camera: the 3x picture is close to the enlarged blurred canvas
        // (not equal: the blur sees blocks instead of pixels).
        let doc = detail_doc_with_effects(true);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let mut sum = 0.0f32;
        for ty in 0..th {
            for tx in 0..tw {
                let (cx, cy) = (ox + tx / 3, oy + ty / 3);
                let want = shown(&normal[(cy.min(ch - 1) * cw + cx.min(cw - 1)) as usize]);
                let got = shown(&detail[(ty * tw + tx) as usize]);
                sum += (0..3).map(|c| (want[c] - got[c]).abs()).sum::<f32>() / 3.0;
            }
        }
        let mean = sum / (tw * th) as f32;
        eprintln!("  3x blur: mean diff {mean:.2} codes");
        assert!(mean < 6.0, "mean diff {mean}");
    });
}

#[test]
fn warped_layers_match_the_cpu_reference() {
    use nvp_core::{Transform, Warp};
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 400;
        const CH: u32 = 300;
        let mut doc = Document::new(CW, CH, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        for (id, f) in [
            (base, pattern_a as fn(u32, u32) -> [u8; 4]),
            (top, pattern_b),
        ] {
            let img = doc.pixels_mut(id).unwrap();
            for y in 50..250 {
                for x in 60..340 {
                    img.set_pixel(x, y, f(x % W, y % H));
                }
            }
        }
        doc.layer_mut(top).unwrap().blend = BlendMode::Multiply;
        let check = |label: &str, doc: &Document, comp: &mut Compositor| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(doc);
            compare_sized(label, &gpu, &cpu);
            cpu
        };
        let plain = check("no warp", &doc, comp);
        let mut persp = Warp::perspective([60, 50, 280, 200]);
        persp.set_handle(1, [300.0, 90.0]);
        persp.set_handle(2, [330.0, 230.0]);
        doc.set_warp(top, Some(persp)).unwrap();
        let a = check("perspective", &doc, comp);
        assert_ne!(plain, a, "the warp must change the picture");
        let mut mesh = Warp::mesh([60, 50, 280, 200], 4, 3);
        mesh.set_handle(5, [190.0, 120.0]);
        mesh.set_handle(2, [250.0, 70.0]);
        doc.set_warp(top, Some(mesh)).unwrap();
        let b = check("mesh", &doc, comp);
        assert_ne!(a, b);
        doc.layer_mut(top).unwrap().transform = Transform::rotate_about(15.0, (200.0, 150.0));
        check("mesh and rotated layer", &doc, comp);
        doc.layer_mut(top).unwrap().transform = Transform::translate(11.0, -7.0);
        check("mesh and moved layer", &doc, comp);
        doc.set_warp(top, None).unwrap();
        doc.layer_mut(top).unwrap().transform = Transform::IDENTITY;
        let back = check("warp removed", &doc, comp);
        assert_eq!(plain, back);
    });
}

#[test]
fn masks_of_warped_layers_bend_with_the_picture_like_the_cpu_reference() {
    use nvp_core::{LayerMask, Transform, Warp};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(400, 300, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        for (id, f) in [
            (base, pattern_a as fn(u32, u32) -> [u8; 4]),
            (top, pattern_b),
        ] {
            let img = doc.pixels_mut(id).unwrap();
            for y in 50..250 {
                for x in 60..340 {
                    let mut p = f(x % W, y % H);
                    p[3] = 255;
                    img.set_pixel(x, y, p);
                }
            }
        }
        // Hide the left third and a soft band: the mask must follow the warp.
        let mut mask = LayerMask::reveal_all(400, 300);
        for y in 0..300 {
            for x in 0..400 {
                let v = if x < 140 {
                    0
                } else {
                    (((x * 3 + y) % 256) as u8).max(40)
                };
                let ts = nvp_core::TILE_SIZE;
                let t = mask.tile_for_edit((x / ts, y / ts));
                t[((y % ts) * ts + x % ts) as usize] = v;
            }
        }
        doc.set_mask(top, Some(mask)).unwrap();
        let mut mesh = Warp::mesh([60, 50, 280, 200], 4, 3);
        mesh.set_handle(5, [190.0, 120.0]);
        mesh.set_handle(2, [250.0, 70.0]);
        let mut persp = Warp::perspective([60, 50, 280, 200]);
        persp.set_handle(1, [300.0, 90.0]);
        let check = |label: &str, doc: &Document, comp: &mut Compositor| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(doc);
            compare_sized(label, &gpu, &cpu);
            cpu
        };
        let unwarped = check("masked, no warp", &doc, comp);
        doc.set_warp(top, Some(persp)).unwrap();
        let a = check("masked perspective", &doc, comp);
        assert_ne!(unwarped, a);
        doc.set_warp(top, Some(mesh)).unwrap();
        check("masked mesh", &doc, comp);
        doc.layer_mut(top).unwrap().transform = Transform::rotate_about(15.0, (200.0, 150.0));
        check("masked mesh and rotated layer", &doc, comp);
        doc.layer_mut(top).unwrap().mask_enabled = false;
        let off = check("mask switched off", &doc, comp);
        doc.layer_mut(top).unwrap().mask_enabled = true;
        let on = check("mask on again", &doc, comp);
        assert_ne!(off, on, "the mask changes the picture");
    });
}

#[test]
fn noise_and_vignette_belong_to_the_canvas_also_in_a_magnified_render() {
    use nvp_core::{Filter, Transform};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = detail_doc();
        doc.add_filter_layer(
            None,
            "noise",
            Filter::AddNoise {
                amount: 0.3,
                monochrome: false,
                seed: 7,
            },
        )
        .expect("layer");
        doc.add_filter_layer(
            None,
            "vignette",
            Filter::Vignette {
                amount: -0.6,
                radius: 0.4,
                softness: 0.5,
            },
        )
        .expect("layer");
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let (cw, ch) = doc.canvas_size();
        // Unit camera: exactly the normal render.
        let unit = nvp_gpu::DetailView {
            camera: Transform::IDENTITY,
            size: (cw, ch),
            nearest: false,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), unit, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        compare_sized("noise and vignette, unit camera", &detail, &normal);
        // 3x: the noise of a canvas pixel fills a block; the vignette is smooth, so the
        // picture is close to the enlarged normal one.
        let (ox, oy, tw, th) = (20u32, 15u32, 150u32, 90u32);
        let camera = Transform::translate(-(ox as f32), -(oy as f32)).then(Transform::scale_about(
            3.0,
            3.0,
            (0.0, 0.0),
        ));
        let view = nvp_gpu::DetailView {
            camera,
            size: (tw, th),
            nearest: true,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let mut sum = 0.0f32;
        let mut worst = 0.0f32;
        for ty in 0..th {
            for tx in 0..tw {
                let (cx, cy) = (ox + tx / 3, oy + ty / 3);
                let want = shown(&normal[(cy.min(ch - 1) * cw + cx.min(cw - 1)) as usize]);
                let got = shown(&detail[(ty * tw + tx) as usize]);
                let d = (0..3).map(|c| (want[c] - got[c]).abs()).sum::<f32>() / 3.0;
                sum += d;
                worst = worst.max(d);
            }
        }
        let mean = sum / (tw * th) as f32;
        eprintln!("  3x noise+vignette: mean diff {mean:.2}, worst {worst:.2} codes");
        assert!(mean < 1.5 && worst < 12.0, "mean {mean}, worst {worst}");
    });
}

#[test]
fn a_detail_picture_replaces_the_pixels_of_its_layer() {
    use nvp_core::Transform;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(40, 30, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let shape = doc.add_layer(None, "shape", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(base).unwrap();
        for y in 0..30 {
            for x in 0..40 {
                img.set_pixel(x, y, [0, 0, 255, 255]);
            }
        }
        // The layer's own pixels are green; the detail picture is red and sharper.
        let img = doc.pixels_mut(shape).unwrap();
        for y in 0..30 {
            for x in 0..40 {
                img.set_pixel(x, y, [0, 255, 0, 255]);
            }
        }
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let view = nvp_gpu::DetailView {
            camera: Transform::scale_about(4.0, 4.0, (0.0, 0.0)),
            size: (160, 120),
            nearest: true,
        };
        let mut rgba = vec![0u8; 20 * 20 * 4];
        for px in rgba.chunks_mut(4) {
            px.copy_from_slice(&[255, 0, 0, 255]);
        }
        let picture = nvp_gpu::DetailPicture {
            id: shape,
            origin: (50, 40),
            size: (20, 20),
            rgba,
            pieces: Vec::new(),
        };
        assert!(comp.compose_detail(
            &ctx.device,
            &ctx.queue,
            &in_space(&doc),
            view,
            vec![picture]
        ));
        let (_, d) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let at = |x: usize, y: usize| d[y * 160 + x];
        let near = |p: [f32; 4], want: [f32; 3]| {
            (0..3).all(|i| (p[i] - want[i]).abs() < 0.01) && (p[3] - 1.0).abs() < 0.01
        };
        assert!(
            near(at(60, 50), [1.0, 0.0, 0.0]),
            "inside the picture: {:?}",
            at(60, 50)
        );
        assert!(
            near(at(10, 10), [0.0, 0.0, 0.0]) || at(10, 10)[2] > 0.9,
            "outside it the layer is transparent, the base shows: {:?}",
            at(10, 10)
        );
        assert!(
            at(10, 10)[1] < 0.01,
            "the layer's own green pixels are not used"
        );
    });
}

#[test]
fn a_texture_budget_lets_go_of_hidden_layers_and_never_of_shown_ones() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(512, 512, 72.0);
        let ids: Vec<_> = (0..3)
            .map(|i| {
                let id = doc
                    .add_layer(None, format!("L{i}"), LayerKind::Pixel)
                    .unwrap();
                doc.pixels_mut(id).unwrap().fill_rect(
                    0,
                    0,
                    512,
                    512,
                    [40 * i as u8 + 20, 90, 200, 255],
                );
                id
            })
            .collect();
        let one = 512u64 * 512 * 4;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert_eq!(comp.layer_texture_bytes(), 3 * one, "no limit: all kept");
        // Hide two layers and allow only one layer's worth: the shown one stays, the hidden go.
        doc.layer_mut(ids[0]).unwrap().visible = false;
        doc.layer_mut(ids[1]).unwrap().visible = false;
        comp.set_texture_budget(one);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert_eq!(comp.layer_texture_bytes(), one);
        assert!(!comp.over_budget());
        // Showing a layer again brings its texture back, even over the limit; the picture is right.
        doc.layer_mut(ids[0]).unwrap().visible = true;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert_eq!(comp.layer_texture_bytes(), 2 * one);
        assert!(
            comp.over_budget(),
            "the shown layers alone are over the limit"
        );
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        compare("budget", &gpu, &composite_document(&doc), 0.0);
        // Lifting the limit keeps hidden layers again.
        comp.set_texture_budget(0);
        doc.layer_mut(ids[0]).unwrap().visible = false;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert_eq!(
            comp.layer_texture_bytes(),
            3 * one,
            "hidden ones are made and kept again"
        );
        assert!(!comp.over_budget());
    });
}

#[test]
fn placed_pictures_of_any_size_compose_without_trouble() {
    use nvp_core::{History, PlaceImage};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(1080, 1080, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        doc.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 1080, 1080, [250, 250, 250, 255]);
        let mut history = History::new();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        // Small, odd, wide, tall, bigger than the canvas, and bigger than many GPUs allow.
        for (w, h) in [
            (1u32, 1u32),
            (3, 2000),
            (2000, 3),
            (257, 513),
            (3000, 4000),
            (17000, 40),
        ] {
            let data = vec![180u8; (w as usize) * (h as usize) * 4];
            history
                .execute(
                    Box::new(PlaceImage::new(format!("p{w}x{h}"), None, (w, h), data)),
                    &mut doc,
                )
                .unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let out = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            assert_eq!(out.len(), 1080 * 1080, "{w}x{h}");
            // Pictures longer than the card allows are no longer left out: the visible tiles show.
            assert_eq!(comp.skipped_layers(), 0, "{w}x{h}");
            // Undo and redo go through the same textures.
            history.undo(&mut doc).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            history.redo(&mut doc).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        }
    });
}

#[test]
fn a_canvas_longer_than_the_gpu_allows_is_shown_as_a_reduced_copy() {
    run_on_all_adapters(|ctx, comp| {
        comp.set_max_side(2048);
        let mut doc = Document::new(6000, 100, 72.0);
        let id = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        // Red on the left half, a blue stripe at the far right.
        let img = doc.pixels_mut(id).unwrap();
        img.fill_rect(0, 0, 3000, 100, [255, 0, 0, 255]);
        img.fill_rect(5800, 0, 200, 100, [0, 0, 255, 255]);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert!(!comp.too_big() && comp.is_proxy());
        assert_eq!(comp.canvas_size(), (6000, 100));
        let (pw, ph) = comp.size();
        assert_eq!(pw, 2048);
        assert!((ph as i32 - 34).abs() <= 1, "{ph}");
        assert!((comp.proxy_scale() - 2048.0 / 6000.0).abs() < 1e-3);
        let out = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        assert_eq!(out.len(), (pw * ph) as usize);
        let at = |x: u32, y: u32| out[(y * pw + x) as usize];
        let (red, none, blue) = (at(100, ph / 2), at(1200, ph / 2), at(pw - 20, ph / 2));
        assert!(red[0] > 0.9 && red[3] > 0.9, "{red:?}");
        assert_eq!(none[3], 0.0, "{none:?}");
        assert!(blue[2] > 0.9 && blue[0] < 0.1, "{blue:?}");
        // The detail render at the real scale still works on such a canvas and shows exact pixels.
        let camera = nvp_core::Transform::translate(-5800.0, 0.0);
        let ok = comp.compose_detail(
            &ctx.device,
            &ctx.queue,
            &in_space(&doc),
            nvp_gpu::DetailView {
                camera,
                size: (200, 100),
                nearest: true,
            },
            Vec::new(),
        );
        assert!(ok);
        let (dsize, dpix) = comp.read_detail(&ctx.device, &ctx.queue).expect("detail");
        assert_eq!(dsize, (200, 100));
        let blue_px = dpix[(50 * 200 + 100) as usize];
        assert!(
            blue_px[2] > 0.99 && blue_px[0] < 0.01 && blue_px[3] > 0.99,
            "{blue_px:?}"
        );
        // The edge of the red half, at the real size: one pixel red, the next one empty.
        let ok = comp.compose_detail(
            &ctx.device,
            &ctx.queue,
            &in_space(&doc),
            nvp_gpu::DetailView {
                camera: nvp_core::Transform::translate(-2950.0, 0.0),
                size: (100, 100),
                nearest: true,
            },
            Vec::new(),
        );
        assert!(ok);
        let (_, edge) = comp.read_detail(&ctx.device, &ctx.queue).expect("detail");
        let row = |x: usize| edge[50 * 100 + x];
        assert!(row(49)[0] > 0.99 && row(49)[3] > 0.99, "{:?}", row(49));
        assert!(row(51)[3] < 0.01, "{:?}", row(51));
        // A normal canvas afterwards works again, and a absurd one is refused.
        let mut small = Document::new(64, 64, 72.0);
        small.add_layer(None, "a", LayerKind::Pixel).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&small));
        assert!(!comp.is_proxy() && comp.result().is_some());
        let silly = Document::new(300_000, 10, 72.0);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&silly));
        assert!(comp.too_big() && comp.result().is_none());
    });
}

#[test]
fn clipped_layers_match_the_cpu_reference() {
    use nvp_core::BlendMode;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let under = doc.add_layer(None, "under", LayerKind::Pixel).unwrap();
        paint(&mut doc, under, pattern_a);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        doc.pixels_mut(base)
            .unwrap()
            .fill_rect(10, 8, 30, 24, [220, 120, 40, 255]);
        doc.pixels_mut(base)
            .unwrap()
            .fill_rect(40, 20, 8, 8, [30, 90, 200, 120]);
        let over = doc.add_layer(None, "over", LayerKind::Pixel).unwrap();
        paint(&mut doc, over, pattern_b);
        doc.layer_mut(over).unwrap().clipped = true;
        let cases = [
            (BlendMode::Normal, 1.0, 1.0, true),
            (BlendMode::Multiply, 0.7, 1.0, true),
            (BlendMode::Screen, 1.0, 0.5, true),
            (BlendMode::Normal, 1.0, 0.6, false),
        ];
        for (i, (blend, opacity, base_opacity, visible)) in cases.into_iter().enumerate() {
            doc.layer_mut(over).unwrap().blend = blend;
            doc.layer_mut(over).unwrap().opacity = opacity;
            doc.layer_mut(base).unwrap().opacity = base_opacity;
            doc.layer_mut(base).unwrap().visible = visible;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("clipped layer {i}"),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 2.0,
            );
        }
    });
}

/// Every layer style at once, on a layer with blend mode, opacity and a transform.
#[test]
fn layers_with_all_styles_match_the_cpu_reference() {
    use nvp_core::{BlendMode, LayerEffects};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let logo = doc.add_layer(None, "logo", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(logo).unwrap();
        img.fill_rect(20, 12, 16, 14, [200, 30, 90, 255]);
        img.fill_rect(40, 28, 8, 8, [20, 160, 240, 200]);
        let mut fx = LayerEffects::default();
        for key in [
            "drop_shadow",
            "inner_shadow",
            "inner_glow",
            "stroke",
            "color_overlay",
            "outer_glow",
            "gradient_overlay",
            "pattern_overlay",
            "satin",
            "bevel",
        ] {
            fx.set_slot(key, LayerEffects::standard(key));
        }
        doc.set_effects(logo, Some(fx)).unwrap();
        let cases = [
            (1.0, BlendMode::Normal, nvp_core::Transform::IDENTITY),
            (0.6, BlendMode::Multiply, nvp_core::Transform::IDENTITY),
            (
                0.9,
                BlendMode::Normal,
                nvp_core::Transform::translate(5.0, 3.0),
            ),
        ];
        for (i, (opacity, blend, t)) in cases.into_iter().enumerate() {
            let l = doc.layer_mut(logo).unwrap();
            l.opacity = opacity;
            l.blend = blend;
            l.transform = t;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("all styles {i}"),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

/// Blend ranges and fill opacity, alone and together with styles, clipping and groups.
#[test]
fn blend_ranges_and_fill_opacity_match_the_cpu_reference() {
    use nvp_core::{BlendIf, BlendMode, LayerEffects};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        paint(&mut doc, top, pattern_b);
        let shape = doc.add_layer(None, "shape", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(shape).unwrap();
        img.fill_rect(14, 8, 28, 22, [220, 90, 40, 255]);
        img.fill_rect(30, 20, 20, 16, [30, 120, 230, 150]);
        let wide = BlendIf {
            this: [20.0, 90.0, 150.0, 230.0],
            under: [0.0, 0.0, 255.0, 255.0],
        };
        let under = BlendIf {
            this: [0.0, 0.0, 255.0, 255.0],
            under: [30.0, 100.0, 160.0, 240.0],
        };
        let both = BlendIf {
            this: [10.0, 70.0, 180.0, 250.0],
            under: [40.0, 90.0, 140.0, 220.0],
        };
        let mut fx = LayerEffects::default();
        for key in ["drop_shadow", "outer_glow", "inner_shadow", "stroke"] {
            fx.set_slot(key, LayerEffects::standard(key));
        }
        let cases: [(Option<BlendIf>, f32, BlendMode, bool, bool); 7] = [
            (Some(wide), 1.0, BlendMode::Normal, false, false),
            (Some(under), 1.0, BlendMode::Normal, false, false),
            (Some(both), 0.7, BlendMode::Multiply, false, false),
            (None, 0.4, BlendMode::Normal, false, false),
            (None, 0.0, BlendMode::Normal, true, false),
            (None, 0.5, BlendMode::Normal, true, false),
            (Some(both), 0.5, BlendMode::Screen, true, true),
        ];
        for (i, (bi, fill, blend, styled, clipped)) in cases.into_iter().enumerate() {
            let l = doc.layer_mut(top).unwrap();
            l.blend_if = bi;
            l.fill_opacity = fill;
            l.blend = blend;
            l.clipped = false;
            let s = doc.layer_mut(shape).unwrap();
            s.blend_if = bi;
            s.fill_opacity = fill;
            s.blend = blend;
            s.clipped = clipped;
            doc.set_effects(shape, styled.then_some(fx)).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("blend options {i}"),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

/// Fill layers: solid, gradients of every shape, built-in and picture patterns, with a mask,
/// opacity and blend mode, over pictures and under others.
#[test]
fn fill_layers_match_the_cpu_reference() {
    use nvp_core::fill::Stop;
    use nvp_core::{BlendMode, FillData, GradientShape, LayerMask, PatternImage};
    let stops = vec![
        Stop {
            pos: 0.1,
            color: [1.0, 0.1, 0.0],
            alpha: 1.0,
        },
        Stop {
            pos: 0.45,
            color: [0.0, 0.8, 0.3],
            alpha: 0.4,
        },
        Stop {
            pos: 0.8,
            color: [0.1, 0.1, 1.0],
            alpha: 1.0,
        },
    ];
    let gradient = |shape, angle, scale, reverse| FillData::Gradient {
        shape,
        angle,
        scale,
        center: [0.4, 0.6],
        reverse,
        stops: stops.clone(),
        seed: 7,
        roughness: 0.6,
    };
    // A 5 x 3 picture with a see-through corner.
    let mut px = Vec::new();
    for i in 0..15u32 {
        px.extend([
            (i * 17) as u8,
            (255 - i * 16) as u8,
            ((i * 53) % 255) as u8,
            if i == 0 { 0 } else { 255 },
        ]);
    }
    let picture = PatternImage::new("test", 5, 3, px).unwrap();
    let cases = vec![
        FillData::Solid {
            color: [0.9, 0.4, 0.1],
            alpha: 0.8,
        },
        gradient(GradientShape::Linear, 33.0, 100.0, false),
        gradient(GradientShape::Linear, 200.0, 60.0, true),
        gradient(GradientShape::Radial, 0.0, 80.0, false),
        gradient(GradientShape::Reflected, -50.0, 120.0, false),
        gradient(GradientShape::Diamond, 20.0, 90.0, true),
        gradient(GradientShape::Angle, 0.0, 100.0, false),
        gradient(GradientShape::Angle, 75.0, 100.0, true),
        gradient(GradientShape::Noise, 0.0, 100.0, false),
        gradient(GradientShape::Noise, 40.0, 50.0, true),
        FillData::pattern(0, [0.1, 0.1, 0.4], [1.0, 0.9, 0.2]),
        FillData::pattern(1, [0.0; 3], [1.0; 3]),
        FillData::pattern(2, [0.2, 0.0, 0.0], [1.0, 0.7, 0.7]),
        FillData::pattern(3, [1.0; 3], [0.0, 0.0, 0.3]),
        FillData::image_pattern(picture.clone()),
        {
            let mut f = FillData::image_pattern(picture);
            if let FillData::Pattern {
                scale,
                angle,
                offset,
                ..
            } = &mut f
            {
                *scale = 3.5;
                *angle = 25.0;
                *offset = [4.0, -7.0];
            }
            f
        },
    ];
    run_on_all_adapters(|ctx, comp| {
        for (i, f) in cases.iter().enumerate() {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            let id = doc.add_fill_layer(None, "fill", f.clone()).unwrap();
            let l = doc.layer_mut(id).unwrap();
            l.opacity = 0.85;
            if i % 3 == 1 {
                l.blend = BlendMode::Multiply;
            }
            if i % 4 == 2 {
                let mut m = LayerMask::hide_all(W, H);
                for y in 5..35 {
                    for x in 10..50 {
                        m.tile_for_edit((0, 0))[(y * 256 + x) as usize] =
                            ((x - 10) * 255 / 40) as u8;
                    }
                }
                doc.set_mask(id, Some(m)).unwrap();
            }
            let above = doc.add_layer(None, "above", LayerKind::Pixel).unwrap();
            doc.pixels_mut(above)
                .unwrap()
                .fill_rect(0, 0, 8, 8, [20, 200, 60, 255]);
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("fill {i}"),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 3.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

#[test]
fn layers_with_effects_match_the_cpu_reference() {
    use nvp_core::{BlendMode, LayerEffects, OuterGlow};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let logo = doc.add_layer(None, "logo", LayerKind::Pixel).unwrap();
        doc.pixels_mut(logo)
            .unwrap()
            .fill_rect(20, 12, 14, 16, [200, 30, 90, 255]);
        doc.pixels_mut(logo)
            .unwrap()
            .fill_rect(40, 30, 6, 6, [20, 160, 240, 200]);
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        paint(&mut doc, top, pattern_b);
        doc.layer_mut(top).unwrap().opacity = 0.4;
        let fx = |opacity: f32, size: f32| LayerEffects {
            outer_glow: Some(OuterGlow {
                color: [0.9, 0.7, 0.1],
                opacity,
                size,
                spread: 0.35,
            }),
            ..Default::default()
        };
        let cases: [(f32, BlendMode, f32, f32, bool); 4] = [
            (1.0, BlendMode::Normal, 0.9, 4.0, true),
            (0.6, BlendMode::Multiply, 1.0, 6.0, true),
            (0.8, BlendMode::Screen, 0.7, 2.0, true),
            (1.0, BlendMode::Normal, 0.9, 4.0, false),
        ];
        for (i, (opacity, blend, glow, size, visible)) in cases.into_iter().enumerate() {
            {
                let l = doc.layer_mut(logo).unwrap();
                l.opacity = opacity;
                l.blend = blend;
                l.visible = visible;
            }
            doc.set_effects(logo, Some(fx(glow, size))).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("layer effects {i}"),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 2.0,
            );
        }
    });
}

/// Tiles in a row are uploaded together in runs of up to 16 (see `write_run`): a layer 18 tiles
/// wide (a run of 16 and one of 2, the last tile cut by the canvas edge), with a hole in the
/// middle and a later edit, must look exactly like the CPU reference.
#[test]
fn wide_layers_uploaded_in_runs_match_the_cpu_reference() {
    run_on_all_adapters(|ctx, comp| {
        let (w, h) = (4500u32, 300u32);
        let mut doc = Document::new(w, h, 72.0);
        let layer = doc.add_layer(None, "wide", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(layer).unwrap();
        for y in (0..h).step_by(7) {
            for x in 0..w {
                img.set_pixel(
                    x,
                    y,
                    [(x % 251) as u8, (y % 241) as u8, (x / 20) as u8, 255],
                );
            }
        }
        // A hole: tiles 5 and 6 of the first tile row are empty again.
        let before = doc.pixels_mut(layer).unwrap().clone();
        let mut holed = nvp_core::TiledImage::new(w, h);
        for (key, tile) in before.tiles() {
            if key.1 == 0 && (key.0 == 5 || key.0 == 6) {
                continue;
            }
            for ty in 0..256 {
                for tx in 0..256 {
                    let (x, y) = (key.0 * 256 + tx, key.1 * 256 + ty);
                    if x < w && y < h {
                        let i = ((ty * 256 + tx) * 4) as usize;
                        let d = tile.data();
                        holed.set_pixel(x, y, [d[i], d[i + 1], d[i + 2], d[i + 3]]);
                    }
                }
            }
        }
        *doc.pixels_mut(layer).unwrap() = holed;

        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare("wide layer", &gpu, &composite_document(&doc), 0.0);

        // Change one pixel in the middle of a run: only that tile is uploaded again.
        doc.pixels_mut(layer)
            .unwrap()
            .set_pixel(1000, 3, [1, 2, 3, 255]);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare(
            "wide layer after an edit",
            &gpu,
            &composite_document(&doc),
            0.0,
        );
    });
}

/// A 16-bit layer (values the 8-bit path cannot hold) must look like the CPU reference on the
/// GPU, also over an 8-bit layer, with a blend mode, and again after the document is converted.
#[test]
fn sixteen_bit_layers_match_the_cpu_reference() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        doc.set_deep(true);
        let top = doc.add_layer(None, "deep", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(top).unwrap();
        for y in 0..H {
            for x in 0..W {
                // Fine steps: 8 sixteen-bit codes per 8-bit code.
                let v = (x * 8 + y * 600) as u16;
                img.set_pixel16(
                    x,
                    y,
                    [v, 65535 - v, v / 2 + 20000, 30000 + (x as u16) * 400],
                );
            }
        }
        let l = doc.layer_mut(top).unwrap();
        l.blend = BlendMode::Multiply;
        l.opacity = 0.8;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare("16-bit layer", &gpu, &composite_document(&doc), 0.0);

        // Down to 8 bits and back up: the textures follow the format.
        doc.set_deep(false);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare(
            "after converting to 8 bits",
            &gpu,
            &composite_document(&doc),
            0.0,
        );
        doc.set_deep(true);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare("and up again", &gpu, &composite_document(&doc), 0.0);
    });
}

/// A floating-point layer holds values above 1 and the GPU must keep them through Normal and
/// Multiply, like the CPU reference (compared in linear light, not as a clipped picture).
#[test]
fn float_layers_keep_values_above_one_like_the_cpu_reference() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        doc.set_depth(nvp_core::Depth::F32);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(base).unwrap();
        for y in 0..H {
            for x in 0..W {
                let v = 0.05 + (x as f32) * 0.2; // up to about 14
                img.set_pixel_f32(x, y, [v, v * 0.5, 0.01 * y as f32, 1.0]);
            }
        }
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(top).unwrap();
        for y in 0..H {
            for x in 0..W {
                img.set_pixel_f32(x, y, [0.5, 1.5, 0.25, (x as f32) / (W as f32)]);
            }
        }
        for (mode, opacity) in [
            (BlendMode::Normal, 1.0),
            (BlendMode::Multiply, 1.0),
            (BlendMode::Normal, 0.5),
        ] {
            let l = doc.layer_mut(top).unwrap();
            l.blend = mode;
            l.opacity = opacity;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            let mut worst = 0.0f32;
            for (g, c) in gpu.iter().zip(&cpu) {
                for k in 0..4 {
                    // Half precision keeps about three digits.
                    let tol = 5e-3 * c[k].abs().max(1.0);
                    worst = worst.max((g[k] - c[k]).abs() / tol);
                }
            }
            assert!(worst <= 1.0, "{mode:?} at {opacity}: worst {worst}");
            assert!(
                cpu.iter().any(|p| p[0] > 1.5),
                "the test really has bright values"
            );
        }
        // An exposure change on a floating-point document may go above white.
        let exp = doc
            .add_layer(None, "exposure", LayerKind::Adjustment)
            .unwrap();
        doc.set_adjustment(
            exp,
            nvp_core::Adjustment::Exposure {
                stops: 2.0,
                offset: 0.0,
                gamma: 1.0,
            },
        )
        .unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        let cpu = composite_document(&doc);
        assert!(cpu.iter().any(|p| p[0] > 20.0), "four times a bright pixel");
        for (g, c) in gpu.iter().zip(&cpu) {
            for k in 0..4 {
                assert!(
                    (g[k] - c[k]).abs() <= 6e-3 * c[k].abs().max(1.0),
                    "exposure: {g:?} vs {c:?}"
                );
            }
        }
        // Back to 8 bits: the layers are clipped to what a screen shows and the GPU follows.
        doc.set_depth(nvp_core::Depth::U8);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare(
            "float converted to 8 bits",
            &gpu,
            &composite_document(&doc),
            0.0,
        );
    });
}

/// A picture longer than the graphics card's texture limit keeps all its pixels: only the tiles
/// that can reach the canvas are put on the GPU, and the result equals the CPU reference when
/// the layer is moved, rotated and given a mask. (The limit is made small to test it.)
#[test]
fn pictures_longer_than_the_texture_limit_show_the_right_part() {
    run_on_all_adapters(|ctx, comp| {
        comp.set_max_side(1024);
        let (cw, ch) = (200u32, 100u32);
        let mut doc = Document::new(cw, ch, 72.0);
        let big = doc.add_layer(None, "huge", LayerKind::Pixel).unwrap();
        // 2000 x 1500 pixels: a pattern that tells every place apart.
        let (iw, ih) = (2000u32, 1500u32);
        let img = doc.pixels_mut(big).unwrap();
        *img = nvp_core::TiledImage::new(iw, ih);
        for y in (0..ih).step_by(3) {
            for x in 0..iw {
                img.set_pixel(
                    x,
                    y,
                    [
                        (x % 251) as u8,
                        (y % 241) as u8,
                        ((x / 8 + y / 8) % 256) as u8,
                        255,
                    ],
                );
            }
        }
        let mut mask = nvp_core::LayerMask::reveal_all(iw, ih);
        mask.tile_for_edit((3, 2))[17] = 40;
        doc.set_mask(big, Some(mask)).unwrap();
        for (label, t) in [
            (
                "moved into view",
                nvp_core::Transform::translate(-700.0, -400.0),
            ),
            (
                "moved elsewhere",
                nvp_core::Transform::translate(-1500.0, -1000.0),
            ),
            (
                "rotated",
                nvp_core::Transform::translate(-900.0, -600.0)
                    .then(nvp_core::Transform::rotate_about(20.0, (100.0, 50.0))),
            ),
            (
                "scaled down",
                nvp_core::Transform::scale_about(0.2, 0.2, (0.0, 0.0)),
            ),
            (
                "off the canvas",
                nvp_core::Transform::translate(5000.0, 0.0),
            ),
        ] {
            doc.layer_mut(big).unwrap().transform = t;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            assert_eq!(comp.skipped_layers(), 0, "{label}");
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare(label, &gpu, &composite_document(&doc), 0.0);
            assert!(
                comp.layer_texture_bytes() <= 4 * 1024 * 1024,
                "{label}: only the visible part is on the GPU ({} bytes)",
                comp.layer_texture_bytes()
            );
        }
    });
}

/// Compares a GPU picture with the CPU reference where a reduced copy (box-averaged) stands in
/// for the full picture: colours within `tol` (linear, straight alpha) except for at most
/// `edge_share` of the pixels (the edges of the layer, where box average and bilinear sampling
/// of the full picture differ most).
fn compare_reduced(label: &str, gpu: &[[f32; 4]], cpu: &[[f32; 4]], tol: f32, edge_share: f32) {
    assert_eq!(gpu.len(), cpu.len(), "{label}: size mismatch");
    let mut bad = 0usize;
    let mut first = String::new();
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        let mut d = (g[3] - c[3]).abs();
        if g[3] > 0.5 && c[3] > 0.5 {
            for ch in 0..3 {
                d = d.max((g[ch] - c[ch]).abs());
            }
        }
        if d > tol {
            if bad == 0 {
                first = format!("pixel {i}: gpu {g:?} vs cpu {c:?}");
            }
            bad += 1;
        }
    }
    let limit = (gpu.len() as f32 * edge_share) as usize;
    assert!(
        bad <= limit,
        "{label}: {bad} pixels differ (limit {limit}); first: {first}"
    );
}

/// A picture longer than the texture limit that is shown whole (scaled down, maybe turned) or
/// through a window wider than a texture: it must show completely (a reduced copy), with its
/// mask, and the detail render must still show its real pixels when zoomed in.
#[test]
fn a_huge_picture_shown_whole_is_not_cut_at_the_texture_limit() {
    fn smooth(iw: u32, ih: u32, x: u32, y: u32) -> [u8; 4] {
        [
            (x * 255 / (iw - 1)) as u8,
            (y * 255 / (ih - 1)) as u8,
            (128 + (x + y) * 100 / (iw + ih)) as u8,
            255,
        ]
    }
    fn picture(iw: u32, ih: u32) -> nvp_core::TiledImage {
        let mut img = nvp_core::TiledImage::new(iw, ih);
        for y in 0..ih {
            for x in 0..iw {
                img.set_pixel(x, y, smooth(iw, ih, x, y));
            }
        }
        img
    }
    fn smooth_mask(iw: u32, ih: u32) -> nvp_core::LayerMask {
        let mut mask = nvp_core::LayerMask::reveal_all(iw, ih);
        for ty in 0..ih.div_ceil(256) {
            for tx in 0..iw.div_ceil(256) {
                let t = mask.tile_for_edit((tx, ty));
                for py in 0..256u32 {
                    for px in 0..256u32 {
                        let x = tx * 256 + px;
                        t[(py * 256 + px) as usize] = (255 - (x.min(iw) * 180 / iw)) as u8;
                    }
                }
            }
        }
        mask
    }
    run_on_all_adapters(|ctx, comp| {
        comp.set_max_side(1024);
        // A 2400 x 2400 picture shown at 150 x 150 on a 200 x 150 canvas.
        let (iw, ih) = (2400u32, 2400u32);
        let mut doc = Document::new(200, 150, 72.0);
        let big = doc.add_layer(None, "huge", LayerKind::Pixel).unwrap();
        *doc.pixels_mut(big).unwrap() = picture(iw, ih);
        let k = 150.0 / iw as f32;
        let fit = nvp_core::Transform::scale_about(k, k, (0.0, 0.0))
            .then(nvp_core::Transform::translate(25.0, 0.0));
        for (label, t, masked) in [
            ("scaled down whole", fit, false),
            ("scaled down whole, masked", fit, true),
            (
                "scaled down and turned, masked",
                fit.then(nvp_core::Transform::rotate_about(25.0, (100.0, 75.0))),
                true,
            ),
        ] {
            doc.layer_mut(big).unwrap().transform = t;
            doc.set_mask(big, masked.then(|| smooth_mask(iw, ih)))
                .unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            // The far corner of the picture is there (it was cut off at 1024 of 2400 pixels).
            if label == "scaled down whole" {
                let far = gpu[(140 * 200 + 168) as usize];
                assert!(far[3] > 0.99 && far[0] > 0.8, "{label}: far corner {far:?}");
            }
            compare_reduced(label, &gpu, &cpu, 0.03, 0.02);
            assert!(
                comp.layer_texture_bytes() <= 4 * 1024 * 1024,
                "{label}: {} bytes on the GPU",
                comp.layer_texture_bytes()
            );
        }

        // Zoomed in, the detail render shows the real pixels: a one-pixel checkerboard near the
        // far corner keeps its pixels instead of the grey of the reduced copy.
        doc.set_mask(big, None).unwrap();
        doc.layer_mut(big).unwrap().transform = fit;
        {
            let img = doc.pixels_mut(big).unwrap();
            for y in 2300..2340u32 {
                for x in 2300..2340u32 {
                    let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                    img.set_pixel(x, y, [v, v, v, 255]);
                }
            }
        }
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        // Layer pixel 2300 is at canvas 25 + 2300 k; 32 view pixels per canvas pixel = 2 per
        // layer pixel.
        let (cx, cy) = (25.0 + 2300.0 * k, 2300.0 * k);
        let ok = comp.compose_detail(
            &ctx.device,
            &ctx.queue,
            &in_space(&doc),
            nvp_gpu::DetailView {
                camera: nvp_core::Transform::translate(-cx, -cy)
                    .then(nvp_core::Transform::scale_about(32.0, 32.0, (0.0, 0.0))),
                size: (64, 64),
                nearest: true,
            },
            Vec::new(),
        );
        assert!(ok);
        let (dsize, dpix) = comp.read_detail(&ctx.device, &ctx.queue).expect("detail");
        assert_eq!(dsize, (64, 64));
        let at = |x: u32, y: u32| dpix[(y * 64 + x) as usize];
        // (2300, 2300) is white, (2301, 2300) black, (2302, 2300) white.
        for (x, white) in [(1u32, true), (3, false), (5, true), (7, false)] {
            let p = at(x, 1);
            assert!(
                if white { p[0] > 0.95 } else { p[0] < 0.05 },
                "detail pixel ({x}, 1): {p:?}"
            );
        }

        // A canvas just under the limit, the picture moved by whole pixels: the window it needs
        // is five tiles wide, one more than the texture holds.
        let (iw, ih) = (1200u32, 200u32);
        let mut doc = Document::new(1000, 100, 72.0);
        let wide = doc.add_layer(None, "wide", LayerKind::Pixel).unwrap();
        *doc.pixels_mut(wide).unwrap() = picture(iw, ih);
        doc.layer_mut(wide).unwrap().transform = nvp_core::Transform::translate(-100.0, -50.0);
        for masked in [false, true] {
            doc.set_mask(wide, masked.then(|| smooth_mask(iw, ih)))
                .unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let far = gpu[(50 * 1000 + 990) as usize];
            // The mask lets about a third through at the right edge.
            let want = if masked { 0.3 } else { 0.99 };
            assert!(
                far[3] > want,
                "whole-pixel move, masked {masked}: right edge {far:?}"
            );
            compare_reduced(
                &format!("whole-pixel move, masked {masked}"),
                &gpu,
                &composite_document(&doc),
                0.03,
                0.01,
            );
        }
    });
}

/// A live group of five children (one masked and faded, one hidden, one with a clipped layer,
/// an adjustment inside) in every group mode, with the group's own mask, opacity, blend mode,
/// clipping, fill opacity and blend ranges.
#[test]
fn live_groups_match_the_cpu_reference() {
    use nvp_core::{Adjustment, BlendIf, BlendMode, GroupMode, LayerMask};
    fn pattern_c(x: u32, y: u32) -> [u8; 4] {
        [
            ((x * 11 + y * 3) % 256) as u8,
            200,
            ((y * 255) / (H - 1)) as u8,
            if (x / 7 + y / 5).is_multiple_of(3) {
                0
            } else {
                200
            },
        ]
    }
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let under = doc.add_layer(None, "under", LayerKind::Pixel).unwrap();
        doc.pixels_mut(under)
            .unwrap()
            .fill_rect(4, 4, 60, 36, [90, 140, 200, 255]);
        let g = doc.add_layer(None, "stack", LayerKind::Group).unwrap();
        let a = doc.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        paint(&mut doc, a, pattern_a);
        let b = doc.add_layer(Some(g), "b", LayerKind::Pixel).unwrap();
        paint(&mut doc, b, pattern_b);
        let c = doc.add_layer(Some(g), "c", LayerKind::Pixel).unwrap();
        paint(&mut doc, c, pattern_c);
        {
            let l = doc.layer_mut(c).unwrap();
            l.opacity = 0.6;
            l.blend = BlendMode::Screen;
        }
        let mut m = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 30, 0, 60, 30, |x, _| (x * 8) as u8);
        doc.set_mask(c, Some(m)).unwrap();
        let clip = doc.add_layer(Some(g), "clip", LayerKind::Pixel).unwrap();
        doc.pixels_mut(clip)
            .unwrap()
            .fill_rect(0, 20, W, 10, [250, 20, 20, 255]);
        doc.layer_mut(clip).unwrap().clipped = true;
        let hidden = doc.add_layer(Some(g), "hidden", LayerKind::Pixel).unwrap();
        doc.pixels_mut(hidden)
            .unwrap()
            .fill_rect(0, 0, W, H, [0, 0, 0, 255]);
        doc.layer_mut(hidden).unwrap().visible = false;
        let d = doc.add_layer(Some(g), "d", LayerKind::Pixel).unwrap();
        doc.pixels_mut(d)
            .unwrap()
            .fill_rect(15, 10, 30, 25, [40, 220, 90, 128]);
        let adj = doc
            .add_adjustment_layer(Some(g), "levels", Adjustment::Invert)
            .unwrap();
        doc.layer_mut(adj).unwrap().opacity = 0.3;

        for mode in GroupMode::ALL {
            doc.layer_mut(g).unwrap().group_mode = mode;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare(
                &format!("live group {}", mode.label()),
                &gpu,
                &composite_document(&doc),
                0.0,
            );
        }

        // The group seen from outside: mask, opacity, blend, clipping, fill, blend ranges.
        doc.layer_mut(g).unwrap().group_mode = GroupMode::Median;
        let mut gm = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut gm, 0, 0, 20, H, |_, y| (y * 5) as u8);
        doc.set_mask(g, Some(gm)).unwrap();
        {
            let l = doc.layer_mut(g).unwrap();
            l.opacity = 0.8;
            l.blend = BlendMode::Multiply;
            l.clipped = true;
            l.fill_opacity = 0.7;
            l.blend_if = Some(BlendIf {
                this: [0.0, 20.0, 230.0, 255.0],
                under: [0.0, 0.0, 255.0, 255.0],
            });
        }
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare(
            "live group from outside",
            &gpu,
            &composite_document(&doc),
            0.0,
        );

        // The magnified render goes through the same passes.
        let view = nvp_gpu::DetailView {
            camera: nvp_core::Transform::IDENTITY,
            size: (W, H),
            nearest: false,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        compare_sized("live group detail", &detail, &gpu);
    });
}

#[test]
fn smart_objects_match_the_cpu_reference() {
    use nvp_core::{Command, LayerMask, SetSmart, SmartObject, Transform, Warp};
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 320;
        const CH: u32 = 240;
        let mut doc = Document::new(CW, CH, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        // An embedded document with two layers and a blend mode inside.
        let mut inner = Document::new(150, 100, 72.0);
        let a = inner.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = inner.add_layer(None, "b", LayerKind::Pixel).unwrap();
        for (id, f) in [(a, pattern_a as fn(u32, u32) -> [u8; 4]), (b, pattern_b)] {
            let img = inner.pixels_mut(id).unwrap();
            for y in 0..90 {
                for x in 10..150 {
                    img.set_pixel(x, y, f(x % W, y % H));
                }
            }
        }
        inner.layer_mut(b).unwrap().blend = BlendMode::Screen;
        let obj = nvp_raster::smart_object("inner", inner).unwrap();
        let smart = doc.add_smart_layer(None, "smart", obj).unwrap();
        let check = |label: &str, doc: &Document, comp: &mut Compositor| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(doc);
            compare_sized(label, &gpu, &cpu);
            cpu
        };
        let plain = check("smart object", &doc, comp);
        doc.layer_mut(smart).unwrap().transform = Transform::translate(40.0, 30.0);
        let moved = check("moved smart object", &doc, comp);
        assert_ne!(plain, moved);
        doc.layer_mut(smart).unwrap().transform = Transform::scale_about(0.4, 0.4, (0.0, 0.0))
            .then(Transform::rotate_about(20.0, (60.0, 40.0)))
            .then(Transform::translate(100.0, 50.0));
        doc.layer_mut(smart).unwrap().opacity = 0.7;
        doc.layer_mut(smart).unwrap().blend = BlendMode::Multiply;
        check("scaled, rotated, multiplied", &doc, comp);
        // A mask in the contents' own grid, then a warp.
        let mut mask = LayerMask::reveal_all(150, 100);
        set_mask_pixels(&mut mask, 0, 0, 60, 100, |x, _| (x * 4) as u8);
        doc.set_mask(smart, Some(mask)).unwrap();
        check("masked", &doc, comp);
        doc.set_mask(smart, None).unwrap();
        let mut w = Warp::perspective([10, 0, 140, 90]);
        w.set_handle(1, [170.0, 20.0]);
        doc.set_warp(smart, Some(w)).unwrap();
        check("warped", &doc, comp);
        doc.set_warp(smart, None).unwrap();
        // New contents reach the GPU (new tiles, another size).
        let mut pic = nvp_core::TiledImage::new(80, 80);
        pic.fill_rect(0, 0, 80, 80, [10, 200, 90, 255]);
        let mut set = SetSmart::new(smart, SmartObject::from_picture("p", pic).unwrap());
        set.apply(&mut doc).unwrap();
        check("replaced contents", &doc, comp);
        // A copy shares the contents and draws the same.
        doc.duplicate_layer(smart).unwrap();
        check("duplicated", &doc, comp);
    });
}

/// Drawn content (shape and text layers) mixes its anti-aliased edges on encoded values
/// (`nvp_core::edges`); the GPU must do the same as the CPU reference with opacity, masks, blend
/// ranges, transforms, groups, layer styles, other blend modes and float documents.
#[test]
fn drawn_layers_blend_their_edges_like_the_cpu_reference() {
    use nvp_core::{BlendIf, LayerEffects, LayerMask, Transform, vector::VectorData};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let group = doc.add_layer(None, "group", LayerKind::Group).unwrap();
        let below = doc
            .add_layer(Some(group), "below", LayerKind::Pixel)
            .unwrap();
        doc.pixels_mut(below)
            .unwrap()
            .fill_rect(30, 5, 30, 30, [250, 240, 230, 255]);
        doc.replace_vector(below, Some(VectorData::default()))
            .unwrap();
        // Every coverage from 0 to 1 (pattern_b's alpha ramp), over white, over colours and over
        // the partly transparent left edge of the base.
        let shape = doc
            .add_layer(Some(group), "shape", LayerKind::Pixel)
            .unwrap();
        paint(&mut doc, shape, pattern_b);
        doc.replace_vector(shape, Some(VectorData::default()))
            .unwrap();
        let check = |doc: &Document, comp: &mut Compositor, label: &str| {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare(label, &gpu, &composite_document(doc), 0.0);
        };
        check(&doc, comp, "edges plain");
        // The rule is really on: without the vector records the picture is another one.
        let mut plain = doc.clone();
        plain.replace_vector(shape, None).unwrap();
        plain.replace_vector(below, None).unwrap();
        let (a, b) = (composite_document(&doc), composite_document(&plain));
        let moved = a
            .iter()
            .zip(&b)
            .filter(|(p, q)| (shown(p)[0] - shown(q)[0]).abs() > 3.0)
            .count();
        if srgb_run() {
            // On encoded values every edge already mixes like a browser: no extra rule.
            assert_eq!(
                moved, 0,
                "the edge rule is off when blending on sRGB values"
            );
        } else {
            assert!(moved > 200, "only {moved} pixels changed by the edge rule");
        }

        doc.layer_mut(shape).unwrap().opacity = 0.6;
        check(&doc, comp, "edges with opacity");
        let mut m = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 0, 0, W, H, |x, _| (x * 255 / W) as u8);
        doc.set_mask(shape, Some(m)).unwrap();
        check(&doc, comp, "edges with a mask");
        doc.layer_mut(shape).unwrap().blend_if = Some(BlendIf {
            this: [0.0, 0.0, 200.0, 255.0],
            under: [20.0, 80.0, 255.0, 255.0],
        });
        check(&doc, comp, "edges with blend ranges");
        doc.layer_mut(shape).unwrap().transform = Transform::rotate_about(17.0, (35.0, 22.0));
        check(&doc, comp, "edges of a turned layer");
        doc.layer_mut(group).unwrap().opacity = 0.7;
        doc.layer_mut(group).unwrap().transform = Transform::translate(3.0, 2.0);
        check(&doc, comp, "edges in a group");
        let mut fx = LayerEffects::default();
        fx.set_slot("drop_shadow", LayerEffects::standard("drop_shadow"));
        doc.set_effects(below, Some(fx)).unwrap();
        check(&doc, comp, "edges with a drop shadow");
        doc.layer_mut(shape).unwrap().blend = BlendMode::Multiply;
        check(&doc, comp, "multiply keeps linear edges");
        doc.layer_mut(shape).unwrap().blend = BlendMode::Normal;
        doc.set_depth(nvp_core::Depth::F32);
        check(&doc, comp, "float document keeps linear edges");
    });
}

/// A picture given as tiles (pieces, some reaching past the picture, one missing) composes
/// exactly like the same picture given whole, also when the same pieces come again at another
/// place (a pan: the compositor keeps their texture).
#[test]
fn a_picture_in_pieces_composes_like_the_whole_picture() {
    use nvp_core::Transform;
    use std::sync::Arc;
    let mut doc = Document::new(60, 40, 72.0);
    let id = doc.add_layer(None, "shape", LayerKind::Pixel).unwrap();
    let k = 4.0f32;
    let view = nvp_gpu::DetailView {
        camera: Transform::scale_about(k, k, (0.0, 0.0)),
        size: (240, 160),
        nearest: true,
    };
    // A 64 px grid of pieces over target pixels 0..192 x 0..128 with a pattern of their own.
    let colour = |x: i32, y: i32| -> [u8; 4] {
        if (x / 7 + y / 5) % 3 == 0 {
            return [0, 0, 0, 0];
        }
        [
            (x * 3) as u8,
            (y * 5) as u8,
            ((x + y) * 2) as u8,
            (100 + (x * y) % 150) as u8,
        ]
    };
    let mut pieces = Vec::new();
    for j in 0..2 {
        for i in 0..3 {
            if (i, j) == (1, 1) {
                continue; // an empty tile: nothing drawn there
            }
            let (x0, y0) = (i * 64, j * 64);
            let mut rgba = Vec::new();
            for y in y0..y0 + 64 {
                for x in x0..x0 + 64 {
                    rgba.extend(colour(x, y));
                }
            }
            pieces.push(nvp_gpu::DetailPiece {
                origin: (x0, y0),
                size: (64, 64),
                rgba: Arc::new(rgba),
            });
        }
    }
    // The picture is cut to (10, 6) .. (180, 120).
    let (px, py, pw, ph) = (10i32, 6i32, 170u32, 114u32);
    let whole_at = |dx: i32, dy: i32| {
        let mut rgba = Vec::new();
        for y in py..py + ph as i32 {
            for x in px..px + pw as i32 {
                let empty = (64..128).contains(&x) && (64..128).contains(&y);
                rgba.extend(if empty { [0, 0, 0, 0] } else { colour(x, y) });
            }
        }
        nvp_gpu::DetailPicture {
            id,
            origin: (px + dx, py + dy),
            size: (pw, ph),
            rgba,
            pieces: Vec::new(),
        }
    };
    let pieces_at = |dx: i32, dy: i32| nvp_gpu::DetailPicture {
        id,
        origin: (px + dx, py + dy),
        size: (pw, ph),
        rgba: Vec::new(),
        pieces: pieces
            .iter()
            .map(|p| nvp_gpu::DetailPiece {
                origin: (p.origin.0 + dx, p.origin.1 + dy),
                ..p.clone()
            })
            .collect(),
    };
    run_on_all_adapters(|ctx, comp| {
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        for (dx, dy) in [(0, 0), (0, 0), (23, -4)] {
            assert!(comp.compose_detail(
                &ctx.device,
                &ctx.queue,
                &in_space(&doc),
                view,
                vec![whole_at(dx, dy)]
            ));
            let (_, want) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
            assert!(comp.compose_detail(
                &ctx.device,
                &ctx.queue,
                &in_space(&doc),
                view,
                vec![pieces_at(dx, dy)]
            ));
            let (_, got) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
            compare_with(
                &format!("pieces moved by {dx},{dy}"),
                &got,
                &want,
                0.0,
                0.0,
                0.0,
            );
            assert!(got.iter().any(|p| p[3] > 0.1), "something drawn");
        }
    });
}

/// The Lens Flare filter (nvp_core::flare, nvp-raster::flare, filter.wgsl case 29): every style,
/// lights on and off the canvas, a transparent backdrop, a mask, a float document where the
/// light passes white, and a magnified detail render that must show the same light.
#[test]
fn lens_flare_matches_the_cpu_reference() {
    use nvp_core::{Filter, LayerMask, LensFlare, Transform};
    let styles = nvp_core::flare::FLARE_STYLES.len() as u32;
    // Big enough on this small canvas that ghosts, rings and rays cover many pixels.
    let flare = |style, x, y| {
        let mut f = LensFlare::preset(style);
        f.x = x;
        f.y = y;
        f.size = 3.0;
        f.blades = if style == 2 { 7 } else { f.blades };
        f.streak = f.streak.max(0.6);
        Filter::LensFlare(f)
    };
    run_on_all_adapters(|ctx, comp| {
        for style in 0..styles {
            for (x, y) in [(0.3, 0.25), (0.85, 0.7), (-0.4, 0.5), (0.5, 0.5)] {
                let f = flare(style, x, y);
                let mut doc = Document::new(W, H, 72.0);
                let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
                let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
                paint(&mut doc, base, pattern_a);
                paint(&mut doc, top, pattern_b);
                let id = doc.add_filter_layer(None, "flare", f).unwrap();
                doc.layer_mut(id).unwrap().opacity = 0.9;
                comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
                let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
                let cpu = composite_document(&doc);
                assert!(
                    cpu.iter()
                        .zip(&composite_without(&doc, id))
                        .any(|(a, b)| a[0] > b[0] + 0.05),
                    "style {style} at ({x}, {y}) lights the picture"
                );
                compare(
                    &format!("flare style {style} at ({x}, {y})"),
                    &gpu,
                    &cpu,
                    0.0,
                );
            }
        }
        // The ring settings: no ring at all, a small strong ring, a big faint one (the rainbow
        // halo style has two rings).
        for (ring, ring_size) in [(0.0, 1.0), (2.5, 0.35), (0.4, 2.0)] {
            let mut f = flare(5, 0.45, 0.4);
            if let Filter::LensFlare(l) = &mut f {
                l.ring = ring;
                l.ring_size = ring_size;
            }
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            doc.add_filter_layer(None, "flare", f).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare(
                &format!("flare ring {ring} size {ring_size}"),
                &gpu,
                &composite_document(&doc),
                0.0,
            );
        }
        // Over nothing: the light makes its own alpha. With a mask: only part of it.
        let mut doc = Document::new(W, H, 72.0);
        let id = doc
            .add_filter_layer(None, "flare", flare(0, 0.4, 0.4))
            .unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        let cpu = composite_document(&doc);
        assert!(cpu.iter().any(|p| p[3] > 0.9) && cpu.iter().any(|p| p[3] < 0.2));
        compare("flare over transparency", &gpu, &cpu, 0.0);
        let mut m = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 10, 5, 60, 40, |x, _| ((x - 10) * 255 / 50) as u8);
        doc.set_mask(id, Some(m)).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare("masked flare", &gpu, &composite_document(&doc), 0.0);

        // A float document: the light is added and the core passes white.
        let mut doc = Document::new(W, H, 72.0);
        doc.set_depth(nvp_core::Depth::F32);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(base).unwrap();
        for y in 0..H {
            for x in 0..W {
                img.set_pixel_f32(x, y, [0.05 + x as f32 * 0.04, 0.3, 0.01 * y as f32, 1.0]);
            }
        }
        let mut f = flare(0, 0.5, 0.45);
        if let Filter::LensFlare(l) = &mut f {
            l.intensity = 3.0;
        }
        doc.add_filter_layer(None, "flare", f).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        let cpu = composite_document(&doc);
        assert!(cpu.iter().any(|p| p[0] > 4.0), "the core is far past white");
        for (g, c) in gpu.iter().zip(&cpu) {
            for k in 0..4 {
                assert!(
                    (g[k] - c[k]).abs() <= 6e-3 * c[k].abs().max(1.0),
                    "float flare: {g:?} vs {c:?}"
                );
            }
        }

        // Magnified 2x so that every even target pixel centre is a canvas pixel centre: the
        // detail render shows the same light there as the normal render.
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        doc.add_filter_layer(None, "flare", flare(4, 0.2, 0.3))
            .unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let view = nvp_gpu::DetailView {
            camera: Transform::scale_about(2.0, 2.0, (0.0, 0.0))
                .then(Transform::translate(-0.5, -0.5)),
            size: (2 * W, 2 * H),
            nearest: true,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (size, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        assert_eq!(size, (2 * W, 2 * H));
        let even: Vec<[f32; 4]> = (0..H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .map(|(x, y)| detail[(2 * y * 2 * W + 2 * x) as usize])
            .collect();
        compare_sized("flare at 2x", &even, &normal);
    });
}

/// A picture for the sticker outline: a disc with a soft edge, a rectangle, a hollow square, a
/// lone pixel and a thin line, on a transparent layer.
fn sticker_shapes(x: u32, y: u32) -> [u8; 4] {
    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
    let disc = ((fx - 18.0).hypot(fy - 20.0) - 9.0).clamp(-0.5, 0.5);
    let disc_alpha = (0.5 - disc).clamp(0.0, 1.0);
    let rect = (22..34).contains(&x) && (30..38).contains(&y);
    let hollow = (45..58).contains(&x)
        && (8..21).contains(&y)
        && !((49..54).contains(&x) && (12..17).contains(&y));
    let lone = x == 62 && y == 38;
    let line = y == 4 && (6..40).contains(&x);
    if rect || hollow || lone || line {
        [200, 60, 40, 255]
    } else if disc_alpha > 0.0 {
        [30, 120, 220, (disc_alpha * 255.0).round() as u8]
    } else {
        [0, 0, 0, 0]
    }
}

/// The sticker outline of the GPU (jump flooding) against the CPU reference (exact distance
/// transform): round and hard corners, one and two rings, several widths, a mask, a see-through
/// layer, empty and one-pixel pictures, and a magnified detail render.
#[test]
fn sticker_outline_matches_the_cpu_reference() {
    use nvp_core::{Filter, LayerMask, Transform, filter::StickerOutline};
    let cases = [
        (3.0, 0.0, 0.0, 0u32),
        (10.0, 0.0, 0.0, 0),
        (10.0, 5.0, 1.0, 0),
        (24.0, 0.0, 0.0, 1),
        (6.0, 6.0, 0.6, 1),
        (40.0, 8.0, 1.0, 0),
        (0.0, 7.0, 1.0, 0),
    ];
    run_on_all_adapters(|ctx, comp| {
        for (width, width2, opacity2, corners) in cases {
            let s = Filter::StickerOutline(StickerOutline {
                color: [1.0, 0.95, 0.8],
                opacity: 0.9,
                width,
                color2: [0.1, 0.1, 0.3],
                opacity2,
                width2,
                corners,
            });
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, |x, y| {
                [(x * 3) as u8, (y * 5) as u8, 90, 255]
            });
            let group = doc.add_layer(None, "cut", LayerKind::Group).unwrap();
            let shapes = doc
                .add_layer(Some(group), "shapes", LayerKind::Pixel)
                .unwrap();
            paint(&mut doc, shapes, sticker_shapes);
            doc.add_filter_layer(Some(group), "sticker", s).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            let plain = {
                let mut d = doc.clone();
                let f = d
                    .walk()
                    .into_iter()
                    .find(|id| d.filter(*id).is_some())
                    .unwrap();
                d.layer_mut(f).unwrap().visible = false;
                composite_document(&d)
            };
            if width > 0.0 || width2 > 0.0 {
                assert!(
                    cpu.iter()
                        .zip(&plain)
                        .any(|(a, b)| (a[3] - b[3]).abs() > 0.5 || (a[0] - b[0]).abs() > 0.2),
                    "the outline shows (width {width})"
                );
            }
            compare(
                &format!("sticker width {width} + {width2}, corners {corners}"),
                &gpu,
                &cpu,
                0.004,
            );
        }

        // On a transparent canvas the outline makes the sticker; a mask and layer opacity apply.
        let s = Filter::StickerOutline(StickerOutline {
            width: 8.0,
            width2: 3.0,
            opacity2: 1.0,
            color2: [0.0, 0.0, 0.0],
            ..StickerOutline::standard()
        });
        let mut doc = Document::new(W, H, 72.0);
        let shapes = doc.add_layer(None, "shapes", LayerKind::Pixel).unwrap();
        paint(&mut doc, shapes, sticker_shapes);
        let id = doc.add_filter_layer(None, "sticker", s).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let cpu = composite_document(&doc);
        assert!(
            cpu.iter().any(|p| p[3] > 0.99 && p[0] > 0.9),
            "white border"
        );
        compare("sticker over transparency", &gpu, &cpu, 0.004);
        let mut m = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 10, 5, 40, 30, |x, _| ((x - 10) * 255 / 40) as u8);
        doc.set_mask(id, Some(m)).unwrap();
        doc.layer_mut(id).unwrap().opacity = 0.7;
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        compare("masked sticker", &gpu, &composite_document(&doc), 0.004);

        // Nothing to outline, and a one-pixel canvas.
        let mut doc = Document::new(W, H, 72.0);
        doc.add_layer(None, "empty", LayerKind::Pixel).unwrap();
        doc.add_filter_layer(None, "sticker", s).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        assert!(gpu.iter().all(|p| p[3] == 0.0), "no shape, no outline");
        let mut one = Document::new(1, 1, 72.0);
        let l = one.add_layer(None, "dot", LayerKind::Pixel).unwrap();
        one.pixels_mut(l).unwrap().set_pixel(0, 0, [255, 0, 0, 255]);
        one.add_filter_layer(None, "sticker", s).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&one));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let cpu = composite_document(&one);
        assert!((gpu[0][0] - cpu[0][0]).abs() < 2e-3 && (gpu[0][3] - 1.0).abs() < 1e-3);

        // Magnified 2x: most of the picture shows the same, the rim of a ring moves by less
        // than a canvas pixel.
        let mut doc = Document::new(W, H, 72.0);
        let shapes = doc.add_layer(None, "shapes", LayerKind::Pixel).unwrap();
        paint(&mut doc, shapes, sticker_shapes);
        let s2 = Filter::StickerOutline(StickerOutline {
            width: 7.0,
            ..StickerOutline::standard()
        });
        doc.add_filter_layer(None, "sticker", s2).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
        let view = nvp_gpu::DetailView {
            camera: Transform::scale_about(2.0, 2.0, (0.0, 0.0))
                .then(Transform::translate(-0.5, -0.5)),
            size: (2 * W, 2 * H),
            nearest: true,
        };
        assert!(comp.compose_detail(&ctx.device, &ctx.queue, &in_space(&doc), view, Vec::new()));
        let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
        let mut off = 0usize;
        for y in 0..H {
            for x in 0..W {
                let d = detail[(2 * y * 2 * W + 2 * x) as usize];
                let n = normal[(y * W + x) as usize];
                if (d[3] - n[3]).abs() > 0.7 {
                    off += 1;
                }
            }
        }
        assert!(
            off * 100 <= 3 * (W * H) as usize,
            "{off} of {} samples differ at 2x",
            W * H
        );
    });
}

/// The composite with layer `hide` hidden.
fn composite_without(doc: &Document, hide: nvp_core::LayerId) -> Vec<[f32; 4]> {
    let mut d = doc.clone();
    d.layer_mut(hide).expect("layer to hide").visible = false;
    composite_document(&d)
}

/// Plain groups (Normal, full opacity, plain children) are drawn straight onto what is below
/// them instead of into a work texture of their own (`nvp_core::passthrough`): the picture is
/// the same as with the group drawn on its own, on the GPU as on the CPU, also for groups of
/// drawn shapes (edges mixed on encoded values) and for nested and moved groups; a group whose
/// children need its own picture (a Multiply child) is still drawn on its own.
#[test]
fn plain_groups_drawn_straight_onto_the_backdrop_match_groups_of_their_own() {
    use nvp_core::{LayerMask, Transform, vector::VectorData};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        // Like a placed SVG file: a group of drawn shapes, partly transparent edges.
        let svg = doc.add_layer(None, "svg", LayerKind::Group).unwrap();
        let patterns: [fn(u32, u32) -> [u8; 4]; 3] = [pattern_b, pattern_a, pattern_b];
        for (i, f) in patterns.into_iter().enumerate() {
            let s = doc
                .add_layer(Some(svg), format!("shape {i}"), LayerKind::Pixel)
                .unwrap();
            paint(&mut doc, s, f);
            doc.replace_vector(s, Some(VectorData::default())).unwrap();
            doc.layer_mut(s).unwrap().transform =
                Transform::rotate_about(11.0 * i as f32, (35.0, 22.0));
        }
        doc.layer_mut(svg).unwrap().transform = Transform::translate(3.0, -2.0);
        // Pictures with opacity and a mask, in a group inside a group.
        let outer = doc.add_layer(None, "outer", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(outer), "inner", LayerKind::Group)
            .unwrap();
        let p1 = doc.add_layer(Some(inner), "p1", LayerKind::Pixel).unwrap();
        let p2 = doc.add_layer(Some(outer), "p2", LayerKind::Pixel).unwrap();
        paint(&mut doc, p1, pattern_b);
        paint(&mut doc, p2, pattern_a);
        doc.layer_mut(p1).unwrap().opacity = 0.55;
        let mut m = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 0, 0, W, H, |x, y| ((x * 3 + y * 5) % 256) as u8);
        doc.set_mask(p2, Some(m)).unwrap();
        doc.layer_mut(p2).unwrap().opacity = 0.7;
        doc.layer_mut(p2).unwrap().transform = Transform::scale_about(0.8, 1.1, (10.0, 5.0));
        assert!(doc.passes_through(svg) && doc.passes_through(outer));

        let check = |doc: &Document, comp: &mut Compositor, label: &str| {
            let d = in_space(doc);
            comp.compose(&ctx.device, &ctx.queue, &d);
            let open = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            comp.set_open_groups(false);
            comp.compose(&ctx.device, &ctx.queue, &d);
            let closed = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            comp.set_open_groups(true);
            compare(
                &format!("{label}: gpu"),
                &open,
                &composite_document(doc),
                0.0,
            );
            compare_with(
                &format!("{label}: open vs own picture"),
                &open,
                &closed,
                0.0,
                2e-3,
                0.6,
            );
        };
        check(&doc, comp, "plain groups");
        // A Multiply child: the group keeps its own picture (and still matches).
        doc.layer_mut(p2).unwrap().blend = BlendMode::Multiply;
        assert!(!doc.passes_through(outer));
        check(&doc, comp, "group with a multiply child");
        // A shape with opacity in a group of shapes keeps the group's own picture.
        let first = doc.layer(svg).unwrap().children[0];
        doc.layer_mut(first).unwrap().opacity = 0.5;
        assert!(!doc.passes_through(svg));
        check(&doc, comp, "shape with opacity");
    });
}

/// Many plain groups (dropped SVG files) need no work texture each: the pool stays at the
/// handful a compose needs.
#[test]
fn many_plain_groups_keep_only_a_few_work_textures() {
    use nvp_core::vector::VectorData;
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        for g in 0..40u32 {
            let group = doc
                .add_layer(None, format!("file {g}"), LayerKind::Group)
                .unwrap();
            for i in 0..4u32 {
                let s = doc
                    .add_layer(Some(group), format!("s{i}"), LayerKind::Pixel)
                    .unwrap();
                doc.pixels_mut(s).unwrap().fill_rect(
                    g + i,
                    i * 3,
                    9,
                    7,
                    [200, 30 * i as u8, 90, 200],
                );
                doc.replace_vector(s, Some(VectorData::default())).unwrap();
            }
        }
        let d = in_space(&doc);
        comp.compose(&ctx.device, &ctx.queue, &d);
        let one = u64::from(W) * u64::from(H) * 8;
        // Two to ping-pong, the result, a decode target and the display copy with its mips.
        assert!(
            comp.work_texture_bytes() <= 6 * one,
            "{} work textures",
            comp.work_texture_bytes() / one
        );
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare("40 plain groups", &gpu, &composite_document(&doc), 0.0);
    });
}

// ------------------------------------------------- gesture frames (kept parts, lower resolution)

/// Gesture frames at full resolution only (the time of a frame never looks slow).
fn never_slow(comp: &mut Compositor) {
    comp.set_interaction_cost_probe(Some(Box::new(|_, _| 0.0)));
}

/// The moves of the frames of a test gesture: whole pixels, a fraction, a scale, a turn.
fn gesture_step(f: usize) -> nvp_core::Transform {
    use nvp_core::Transform;
    match f {
        0 => Transform::translate(2.0, 1.0),
        1 => Transform::translate(5.0, 3.0),
        2 => Transform::translate(4.5, 2.25),
        3 => Transform::scale_about(1.1, 1.1, (30.0, 20.0)).then(Transform::translate(1.0, 1.0)),
        _ => Transform::rotate_about(7.0, (35.0, 22.0)),
    }
}

/// Drags `moving` over five gesture frames (`edit` may change the document before a frame);
/// every frame, and the full compose after the gesture, must match the CPU reference.
fn gesture(
    ctx: &GpuContext,
    comp: &mut Compositor,
    doc: &mut Document,
    moving: &[nvp_core::LayerId],
    label: &str,
    mut edit: impl FnMut(&mut Document, usize),
) -> Vec<nvp_gpu::InteractionReport> {
    never_slow(comp);
    comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
    comp.begin_interaction(moving);
    let starts: Vec<_> = moving
        .iter()
        .map(|&id| doc.layer(id).expect("moving layer").transform)
        .collect();
    let mut reports = Vec::new();
    for f in 0..5 {
        for (&id, &s) in moving.iter().zip(&starts) {
            doc.layer_mut(id).expect("moving layer").transform = s.then(gesture_step(f));
        }
        edit(doc, f);
        comp.compose_interactive(&ctx.device, &ctx.queue, &in_space(doc));
        assert_eq!(comp.shown_scale(), 1.0);
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare(
            &format!("{label}, frame {f}"),
            &gpu,
            &composite_document(doc),
            0.0,
        );
        reports.push(comp.interaction_report().expect("a gesture runs").clone());
    }
    comp.end_interaction();
    assert!(!comp.in_interaction());
    comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
    let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
    compare(
        &format!("{label}, after the gesture"),
        &gpu,
        &composite_document(doc),
        0.0,
    );
    reports
}

fn rect_layer(
    doc: &mut Document,
    parent: Option<nvp_core::LayerId>,
    name: &str,
    (x, y, w, h): (u32, u32, u32, u32),
    rgba: [u8; 4],
) -> nvp_core::LayerId {
    let id = doc
        .add_layer(parent, name, LayerKind::Pixel)
        .expect("layer");
    doc.pixels_mut(id)
        .expect("pixel layer")
        .fill_rect(x, y, w, h, rgba);
    id
}

fn gradient_mask(doc: &mut Document, id: nvp_core::LayerId) {
    let mut m = nvp_core::LayerMask::reveal_all(W, H);
    set_mask_pixels(&mut m, 0, 0, W, H, |x, y| ((x * 3 + y * 2) % 256) as u8);
    doc.set_mask(id, Some(m)).expect("mask");
}

/// After the first frame (which draws them) a frame uses the kept parts and draws them no more.
fn kept_after_the_first(reports: &[nvp_gpu::InteractionReport], parts: usize, label: &str) {
    assert_eq!(reports[0].fallback, None, "{label}: {:?}", reports[0]);
    assert_eq!(reports[0].built_parts, parts, "{label}: {:?}", reports[0]);
    for r in &reports[1..] {
        assert_eq!(r.built_parts, 0, "{label}: {r:?}");
        assert_eq!(r.cached_parts, parts, "{label}: {r:?}");
    }
}

#[test]
fn gesture_frames_with_kept_parts_match_the_full_compose() {
    use nvp_core::{Adjustment, FillData, vector::VectorData};
    run_on_all_adapters(|ctx, comp| {
        // Plain layers: below kept, a run of source-over layers above kept (opacity, mask, a
        // fill layer, a hidden and a locked one in it).
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let l1 = rect_layer(&mut doc, None, "l1", (5, 5, 30, 20), [200, 40, 40, 255]);
        doc.layer_mut(l1).unwrap().opacity = 0.8;
        doc.layer_mut(l1).unwrap().locked = true;
        let x = doc.add_layer(None, "x", LayerKind::Pixel).unwrap();
        paint(&mut doc, x, pattern_b);
        let a1 = rect_layer(&mut doc, None, "a1", (20, 10, 40, 25), [40, 200, 90, 180]);
        doc.layer_mut(a1).unwrap().opacity = 0.6;
        gradient_mask(&mut doc, a1);
        let hidden = rect_layer(&mut doc, None, "hidden", (0, 0, W, H), [255, 0, 255, 255]);
        doc.layer_mut(hidden).unwrap().visible = false;
        doc.add_fill_layer(
            None,
            "fill",
            FillData::Solid {
                color: [0.1, 0.3, 0.9],
                alpha: 0.25,
            },
        )
        .unwrap();
        let a3 = rect_layer(&mut doc, None, "a3", (50, 2, 15, 40), [250, 250, 30, 255]);
        doc.layer_mut(a3).unwrap().locked = true;
        let r = gesture(ctx, comp, &mut doc, &[x], "plain layers", |_, _| {});
        kept_after_the_first(&r, 2, "plain layers");

        // Other blend modes below (kept as they are) and above (the run stops there).
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let s = rect_layer(
            &mut doc,
            None,
            "screen",
            (0, 10, 50, 30),
            [90, 120, 250, 200],
        );
        doc.layer_mut(s).unwrap().blend = BlendMode::Screen;
        let m = doc.add_layer(None, "multiply", LayerKind::Pixel).unwrap();
        paint(&mut doc, m, pattern_b);
        doc.layer_mut(m).unwrap().blend = BlendMode::Multiply;
        let x = rect_layer(&mut doc, None, "x", (10, 10, 30, 20), [240, 120, 20, 230]);
        rect_layer(&mut doc, None, "n1", (30, 0, 20, 45), [20, 20, 220, 150]);
        rect_layer(&mut doc, None, "n2", (0, 30, 70, 10), [20, 220, 20, 120]);
        let o = doc.add_layer(None, "overlay", LayerKind::Pixel).unwrap();
        paint(&mut doc, o, pattern_a);
        doc.layer_mut(o).unwrap().blend = BlendMode::Overlay;
        rect_layer(&mut doc, None, "n3", (5, 5, 10, 10), [250, 250, 250, 255]);
        let r = gesture(ctx, comp, &mut doc, &[x], "blend modes", |_, _| {});
        kept_after_the_first(&r, 2, "blend modes");
        assert_eq!(r[1].live_steps, 3, "x, overlay and n3 every frame");

        // Inside a group with a picture of its own, nested in another one.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let g1 = doc.add_layer(None, "g1", LayerKind::Group).unwrap();
        doc.layer_mut(g1).unwrap().blend = BlendMode::Screen;
        rect_layer(
            &mut doc,
            Some(g1),
            "g1 below",
            (0, 0, 40, 45),
            [60, 60, 200, 255],
        );
        let g2 = doc.add_layer(Some(g1), "g2", LayerKind::Group).unwrap();
        doc.layer_mut(g2).unwrap().opacity = 0.7;
        doc.layer_mut(g2).unwrap().blend = BlendMode::Overlay;
        let k0 = doc.add_layer(Some(g2), "k0", LayerKind::Pixel).unwrap();
        paint(&mut doc, k0, pattern_b);
        let x = rect_layer(
            &mut doc,
            Some(g2),
            "x",
            (10, 10, 30, 20),
            [240, 120, 20, 230],
        );
        rect_layer(
            &mut doc,
            Some(g2),
            "k2",
            (30, 0, 20, 45),
            [20, 20, 220, 150],
        );
        let k3 = rect_layer(
            &mut doc,
            Some(g2),
            "k3",
            (0, 30, 70, 10),
            [20, 220, 20, 255],
        );
        gradient_mask(&mut doc, k3);
        rect_layer(
            &mut doc,
            Some(g1),
            "g1 above",
            (45, 0, 25, 45),
            [200, 200, 20, 255],
        );
        rect_layer(&mut doc, None, "t1", (0, 0, 20, 20), [250, 0, 0, 160]);
        rect_layer(&mut doc, None, "t2", (50, 25, 20, 20), [0, 250, 0, 160]);
        let r = gesture(ctx, comp, &mut doc, &[x], "nested groups", |_, _| {});
        // Top level: below and above; g1: below (one layer above is no run); g2: below, above.
        kept_after_the_first(&r, 5, "nested groups");

        // A plain group around the moving layer opens up: its layers are steps of the top level.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let g = doc.add_layer(None, "plain", LayerKind::Group).unwrap();
        rect_layer(&mut doc, Some(g), "p0", (0, 0, 40, 45), [60, 60, 200, 255]);
        let x = rect_layer(
            &mut doc,
            Some(g),
            "x",
            (10, 10, 30, 20),
            [240, 120, 20, 230],
        );
        rect_layer(&mut doc, Some(g), "p2", (30, 0, 20, 45), [20, 20, 220, 150]);
        rect_layer(&mut doc, None, "t1", (0, 30, 70, 10), [20, 220, 20, 120]);
        let r = gesture(ctx, comp, &mut doc, &[x], "plain group", |_, _| {});
        kept_after_the_first(&r, 2, "plain group");
        // Only x is drawn every frame: the opened group's own marker (and p0) stay kept below.
        assert_eq!(r[1].live_steps, 1, "plain group: {:?}", r[1]);

        // The opened plain group itself moves (a placed SVG file dragged as a whole): its marker
        // step belongs to the moving part, so the part below is still kept between frames.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        rect_layer(&mut doc, None, "b1", (0, 0, 20, 45), [200, 20, 20, 200]);
        let g = doc.add_layer(None, "file", LayerKind::Group).unwrap();
        rect_layer(
            &mut doc,
            Some(g),
            "f0",
            (10, 10, 30, 20),
            [240, 120, 20, 230],
        );
        rect_layer(&mut doc, Some(g), "f1", (20, 5, 20, 30), [20, 20, 220, 150]);
        rect_layer(&mut doc, None, "t1", (0, 30, 70, 10), [20, 220, 20, 120]);
        rect_layer(&mut doc, None, "t2", (40, 0, 30, 20), [250, 250, 0, 160]);
        assert!(doc.passes_through(g));
        let r = gesture(ctx, comp, &mut doc, &[g], "moving plain group", |_, _| {});
        kept_after_the_first(&r, 2, "moving plain group");

        // Clipping: the moving layer as a base with a layer clipped to it, and clipped itself.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let base = rect_layer(&mut doc, None, "base", (10, 8, 30, 24), [220, 120, 40, 255]);
        let c = doc.add_layer(None, "clipped", LayerKind::Pixel).unwrap();
        paint(&mut doc, c, pattern_b);
        doc.layer_mut(c).unwrap().clipped = true;
        doc.layer_mut(c).unwrap().blend = BlendMode::Multiply;
        rect_layer(&mut doc, None, "t1", (0, 30, 70, 10), [20, 220, 20, 120]);
        rect_layer(&mut doc, None, "t2", (0, 0, 20, 20), [250, 0, 0, 160]);
        gesture(ctx, comp, &mut doc, &[base], "moving clip base", |_, _| {});
        gesture(ctx, comp, &mut doc, &[c], "moving clipped layer", |_, _| {});

        // An adjustment right above: nothing above is kept, it acts on the moving layer.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let x = rect_layer(&mut doc, None, "x", (10, 10, 30, 20), [240, 120, 20, 230]);
        doc.add_adjustment_layer(None, "invert", Adjustment::Invert)
            .unwrap();
        rect_layer(&mut doc, None, "n1", (30, 0, 20, 45), [20, 20, 220, 150]);
        rect_layer(&mut doc, None, "n2", (0, 30, 70, 10), [20, 220, 20, 120]);
        let r = gesture(ctx, comp, &mut doc, &[x], "adjustment above", |_, _| {});
        kept_after_the_first(&r, 1, "adjustment above");
        assert_eq!(r[1].live_steps, 4);

        // Edge-blended (drawn) layers above: a run of them is kept and laid over with the edge
        // rule; one with an opacity is not plain and ends the run.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let x = rect_layer(&mut doc, None, "x", (10, 10, 30, 20), [240, 120, 20, 230]);
        for (i, f) in [pattern_b as fn(u32, u32) -> [u8; 4], pattern_a]
            .into_iter()
            .enumerate()
        {
            let s = doc
                .add_layer(None, format!("shape {i}"), LayerKind::Pixel)
                .unwrap();
            paint(&mut doc, s, f);
            doc.replace_vector(s, Some(VectorData::default())).unwrap();
        }
        let faded = doc.add_layer(None, "faded", LayerKind::Pixel).unwrap();
        paint(&mut doc, faded, pattern_b);
        doc.replace_vector(faded, Some(VectorData::default()))
            .unwrap();
        doc.layer_mut(faded).unwrap().opacity = 0.5;
        rect_layer(&mut doc, None, "n", (0, 30, 70, 10), [20, 220, 20, 120]);
        let r = gesture(ctx, comp, &mut doc, &[x], "drawn layers above", |_, _| {});
        kept_after_the_first(&r, 2, "drawn layers above");
        // With the edge rule, x, the faded drawn layer and the last one are drawn every frame;
        // on sRGB values (no edge rule) everything above x is one plain run.
        let edges = in_space(&doc).blends_edges(faded);
        assert_eq!(
            r[1].live_steps,
            if edges { 3 } else { 1 },
            "drawn layers above"
        );

        // A faded drawn layer between two drawn ones: its opacity mixes in linear light after
        // its edges, so it cannot be merged into a kept run (a merged run would mix it all on
        // encoded values). Only one plain drawn layer remains above it: nothing is kept above.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let x = rect_layer(&mut doc, None, "x", (10, 10, 30, 20), [240, 120, 20, 230]);
        let drawn = |doc: &mut Document, name: &str, f: fn(u32, u32) -> [u8; 4]| {
            let s = doc.add_layer(None, name, LayerKind::Pixel).unwrap();
            paint(doc, s, f);
            doc.replace_vector(s, Some(VectorData::default())).unwrap();
            s
        };
        drawn(&mut doc, "ramp", pattern_b);
        let faded = drawn(&mut doc, "faded", pattern_b);
        doc.layer_mut(faded).unwrap().opacity = 0.5;
        drawn(&mut doc, "top", pattern_b);
        let r = gesture(ctx, comp, &mut doc, &[x], "faded drawn layer", |_, _| {});
        if in_space(&doc).blends_edges(faded) {
            kept_after_the_first(&r, 1, "faded drawn layer");
            assert_eq!(r[1].live_steps, 4, "faded drawn layer");
        } else {
            kept_after_the_first(&r, 2, "faded drawn layer");
            assert_eq!(r[1].live_steps, 1, "faded drawn layer");
        }

        // Two moving layers in one list, a layer between them drawn every frame.
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        rect_layer(&mut doc, None, "b1", (0, 0, 20, 45), [200, 20, 20, 200]);
        let x1 = rect_layer(&mut doc, None, "x1", (10, 10, 30, 20), [240, 120, 20, 230]);
        let mid = rect_layer(&mut doc, None, "mid", (20, 5, 30, 30), [20, 20, 220, 150]);
        doc.layer_mut(mid).unwrap().blend = BlendMode::Difference;
        let x2 = doc.add_layer(None, "x2", LayerKind::Pixel).unwrap();
        paint(&mut doc, x2, pattern_b);
        rect_layer(&mut doc, None, "t1", (0, 30, 70, 10), [20, 220, 20, 120]);
        rect_layer(&mut doc, None, "t2", (40, 0, 30, 20), [250, 250, 0, 160]);
        let r = gesture(
            ctx,
            comp,
            &mut doc,
            &[x1, x2],
            "two moving layers",
            |_, _| {},
        );
        kept_after_the_first(&r, 2, "two moving layers");
        assert_eq!(r[1].live_steps, 3);
    });
}

/// A change by another hand during the gesture (pixels or settings of a layer below or above
/// the moving one) draws the kept part again: the frames still match the full compose.
#[test]
fn a_change_outside_the_moving_layers_draws_the_kept_part_again() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let below = rect_layer(&mut doc, None, "below", (5, 5, 30, 20), [200, 40, 40, 255]);
        let x = doc.add_layer(None, "x", LayerKind::Pixel).unwrap();
        paint(&mut doc, x, pattern_b);
        let a1 = rect_layer(&mut doc, None, "a1", (20, 10, 40, 25), [40, 200, 90, 180]);
        let a2 = rect_layer(&mut doc, None, "a2", (50, 2, 15, 40), [250, 250, 30, 255]);
        let r = gesture(ctx, comp, &mut doc, &[x], "changes", |doc, f| match f {
            1 => doc
                .pixels_mut(below)
                .unwrap()
                .fill_rect(30, 20, 20, 20, [10, 10, 250, 255]),
            2 => doc.layer_mut(a1).unwrap().opacity = 0.3,
            3 => doc.layer_mut(bg).unwrap().visible = false,
            4 => {
                doc.layer_mut(a2).unwrap().transform = nvp_core::Transform::translate(-7.0, 3.0);
                gradient_mask(doc, below);
            }
            _ => {}
        });
        assert_eq!(r[1].built_parts, 1, "pixels below changed: {:?}", r[1]);
        assert_eq!(r[2].built_parts, 1, "opacity above changed: {:?}", r[2]);
        assert_eq!(r[3].built_parts, 1, "a layer below hidden: {:?}", r[3]);
        assert_eq!(r[4].built_parts, 2, "both parts changed: {:?}", r[4]);
    });
}

/// Moving layers in different groups, or a smart object in the document: the frames are the
/// plain full compose.
#[test]
fn gestures_the_kept_parts_cannot_serve_are_composed_in_full() {
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        paint(&mut doc, bg, pattern_a);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        doc.layer_mut(g).unwrap().opacity = 0.5;
        let inner = rect_layer(
            &mut doc,
            Some(g),
            "inner",
            (10, 10, 30, 20),
            [240, 120, 20, 230],
        );
        let outer = rect_layer(&mut doc, None, "outer", (30, 0, 20, 45), [20, 20, 220, 150]);
        let r = gesture(
            ctx,
            comp,
            &mut doc,
            &[inner, outer],
            "two groups",
            |_, _| {},
        );
        assert!(
            r.iter()
                .all(|r| r.fallback == Some("moving layers in different groups")
                    && r.cached_parts + r.built_parts == 0)
        );

        let mut inner_doc = Document::new(40, 30, 72.0);
        let a = inner_doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        inner_doc
            .pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 40, 30, [30, 200, 30, 255]);
        let obj = nvp_raster::smart_object("inner", inner_doc).unwrap();
        doc.add_smart_layer(None, "smart", obj).unwrap();
        let r = gesture(ctx, comp, &mut doc, &[outer], "smart object", |_, _| {});
        assert!(r.iter().all(|r| r.fallback == Some("smart object")));
    });
}

/// A document whose frames are cheap stays at full resolution; one whose frames are slow is
/// drawn at a lower resolution while the gesture lasts, and in full again after it.
#[test]
fn slow_gesture_frames_are_drawn_smaller_and_fast_ones_never() {
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 64;
        const CH: u32 = 48;
        let mut doc = Document::new(CW, CH, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        {
            let img = doc.pixels_mut(bg).unwrap();
            for y in 0..CH {
                for x in 0..CW {
                    img.set_pixel(x, y, [(x * 4) as u8, (y * 5) as u8, 120, 255]);
                }
            }
        }
        let x = rect_layer(&mut doc, None, "x", (8, 8, 24, 16), [240, 120, 20, 255]);
        let run = |comp: &mut Compositor, doc: &mut Document, ms_per_pixel: f32| {
            comp.set_interaction_cost_probe(Some(Box::new(move |_, (w, h)| {
                (w * h) as f32 * ms_per_pixel
            })));
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            comp.begin_interaction(&[x]);
            let mut scales = Vec::new();
            for f in 0..12 {
                doc.layer_mut(x).unwrap().transform =
                    nvp_core::Transform::translate(2.0 * f as f32, f as f32);
                comp.compose_interactive(&ctx.device, &ctx.queue, &in_space(doc));
                scales.push(comp.shown_scale());
            }
            scales
        };
        // 3072 pixels: 3 ms at full size.
        let fast = run(comp, &mut doc, 0.001);
        assert!(fast.iter().all(|&s| s == 1.0), "{fast:?}");
        comp.end_interaction();
        // 70 ms at full size, 17.5 at half: half.
        let slow = run(comp, &mut doc, 70.0 / 3072.0);
        assert_eq!(*slow.last().unwrap(), 0.5, "{slow:?}");
        assert!(slow[0] == 1.0 && slow.iter().filter(|&&s| s == 0.5).count() >= 8);
        // The picture shown is half the size, and is the document seen at half its size.
        assert!(comp.read_back(&ctx.device, &ctx.queue).is_none());
        let ((sw, sh), small) = comp.read_shown(&ctx.device, &ctx.queue).unwrap();
        assert_eq!((sw, sh), (CW / 2, CH / 2));
        let full = composite_document(&doc);
        let mut bad = 0;
        for (i, p) in small.iter().enumerate() {
            let (sx, sy) = (i as u32 % sw, i as u32 / sw);
            let mut avg = [0.0f32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let q = full[((2 * sy + dy) * CW + 2 * sx + dx) as usize];
                for c in 0..3 {
                    avg[c] += q[c] * q[3] / 4.0;
                }
                avg[3] += q[3] / 4.0;
            }
            for c in 0..3 {
                avg[c] /= avg[3].max(1e-6);
            }
            let (a, b) = (shown(p), shown(&avg));
            if (0..3).any(|c| (a[c] - b[c]).abs() > 3.0) {
                bad += 1;
            }
        }
        // Only along the moving layer's edges may a reduced sample differ from the average.
        assert!(bad < 60, "{bad} of {} reduced pixels off", small.len());
        // After the gesture: the full picture again, exactly the normal compose.
        comp.end_interaction();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        assert_eq!(comp.shown_scale(), 1.0);
        let gpu = comp
            .read_back(&ctx.device, &ctx.queue)
            .expect("full picture");
        compare_with(
            "after a reduced gesture",
            &gpu,
            &full,
            0.0,
            MAX_ALPHA_DIFF,
            MAX_CODE_DIFF,
        );
    });
}

/// Paints stripes at `k` times the layer's size, as a stand-in for text drawn larger.
struct PatternPainter;

impl nvp_core::sharp::SharpPainter for PatternPainter {
    fn paint(&self, doc: &Document, id: nvp_core::LayerId, k: f32) -> Option<nvp_core::TiledImage> {
        let p = doc.pixels(id)?;
        let w = (p.width() as f32 * k).ceil() as u32;
        let h = (p.height() as f32 * k).ceil() as u32;
        let mut img = nvp_core::TiledImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                // Red stripes three pixels wide (the layer's own pixels have no red).
                let red = if (x / 3) % 2 == 0 { 255 } else { 0 };
                img.set_pixel(x, y, [red, 40, 200, 255]);
            }
        }
        Some(img)
    }
}

#[test]
fn sharper_pictures_of_layers_shown_larger_match_the_cpu_reference() {
    use nvp_core::{ImageFrameData, Transform};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W * 4, H * 4, 72.0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let id = doc.add_layer(Some(g), "frame", LayerKind::Pixel).unwrap();
        let mut own = nvp_core::TiledImage::new(30, 20);
        for y in 0..20 {
            for x in 0..30 {
                own.set_pixel(x, y, [0, 40, 200, if x < 10 { 90 } else { 255 }]);
            }
        }
        doc.replace_pixels(id, own).unwrap();
        doc.replace_imageframe(id, Some(ImageFrameData::empty(30.0, 20.0)))
            .unwrap();
        doc.layer_mut(id).unwrap().transform = Transform::translate(43.5, 42.25);
        doc.layer_mut(g).unwrap().transform = Transform::rotate_about(12.0, (40.0, 40.0))
            .then(Transform::scale_about(3.0, 3.0, (40.0, 40.0)));
        let plain = composite_document(&doc);
        doc.set_sharp_painter(Some(std::sync::Arc::new(PatternPainter)));
        let (k, _) = doc.sharp_picture(id).expect("a sharper picture");
        assert_eq!(k, 4.0);
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        let cpu = composite_document(&doc);
        assert!(
            plain
                .iter()
                .zip(&cpu)
                .any(|(a, b)| (a[0] - b[0]).abs() > 0.05),
            "the sharper picture is what is shown"
        );
        compare("sharper picture", &gpu, &cpu, 0.01);
    });
}

/// Paints `f` into the rectangle `x0..x1, y0..y1` of a pixel layer.
fn paint_rect(
    doc: &mut Document,
    id: nvp_core::LayerId,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    f: fn(u32, u32) -> [u8; 4],
) {
    let img = doc.pixels_mut(id).expect("pixel layer");
    for y in y0..y1 {
        for x in x0..x1 {
            img.set_pixel(x, y, f(x % W, y % H));
        }
    }
}

/// The same document drawn with whole passes only, with bounded passes where they pay and
/// with every pixel layer bounded: the same picture (the shader returns the backdrop outside a
/// picture), equal to the CPU reference and not further from it; small layers are really
/// bounded and a layer off the target is left out. Covers moves, turns, scales, mirrors, masks,
/// clipping, blend ranges, Erase, other blend modes, groups, a magnified and turned detail
/// render and its nearest sampling. The reach itself is checked pixel by pixel against the
/// shader's lookup in `compositor::reach_tests`.
#[test]
fn bounded_passes_draw_the_same_as_whole_passes_and_match_the_cpu_reference() {
    use nvp_core::{BlendIf, LayerMask, Transform};
    use nvp_gpu::BoundedPasses;
    run_on_all_adapters(|ctx, comp| {
        const CW: u32 = 700;
        const CH: u32 = 520;
        let mut doc = Document::new(CW, CH, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint_rect(&mut doc, base, (0, 0, CW, CH), pattern_a);
        // Small pictures in different places of the canvas, each moved another way.
        let mut small = Vec::new();
        for (i, rect) in [
            (300u32, 270u32, 370u32, 330u32),
            (20, 20, 90, 70),
            (600, 400, 690, 510),
            (40, 300, 120, 380),
            (450, 40, 520, 110),
            (260, 20, 330, 60),
            (520, 280, 580, 340),
        ]
        .into_iter()
        .enumerate()
        {
            let id = doc
                .add_layer(None, format!("small {i}"), LayerKind::Pixel)
                .unwrap();
            paint_rect(
                &mut doc,
                id,
                rect,
                if i % 2 == 0 { pattern_b } else { pattern_a },
            );
            small.push(id);
        }
        let l = doc.layer_mut(small[0]).unwrap();
        l.transform = Transform::translate(10.5, -3.25);
        l.opacity = 0.8;
        // Turned and pushed partly off the left edge.
        let l = doc.layer_mut(small[1]).unwrap();
        l.transform =
            Transform::rotate_about(30.0, (55.0, 45.0)).then(Transform::translate(-40.0, 6.0));
        l.blend = BlendMode::Multiply;
        // Clipped to the turned one below (its base is small 1).
        let l = doc.layer_mut(small[2]).unwrap();
        l.transform = Transform::translate(-560.0, -380.0);
        l.clipped = true;
        // Scaled up, mirrored, with a soft mask, in Screen.
        let l = doc.layer_mut(small[3]).unwrap();
        l.transform = Transform::scale_about(-1.7, 1.3, (80.0, 340.0));
        l.blend = BlendMode::Screen;
        let mut m = LayerMask::reveal_all(CW, CH);
        set_mask_pixels(&mut m, 30, 290, 130, 390, |x, y| {
            ((x * 5 + y * 3) % 256) as u8
        });
        doc.set_mask(small[3], Some(m)).unwrap();
        // Wholly off the canvas: left out.
        doc.layer_mut(small[4]).unwrap().transform = Transform::translate(2000.0, 0.0);
        // Erasing a hole into what is below.
        let l = doc.layer_mut(small[5]).unwrap();
        l.blend = BlendMode::Erase;
        l.opacity = 0.6;
        // Blend ranges of its own and of what is below, scaled down.
        let l = doc.layer_mut(small[6]).unwrap();
        l.blend_if = Some(BlendIf {
            this: [10.0, 70.0, 180.0, 250.0],
            under: [40.0, 90.0, 140.0, 220.0],
        });
        l.transform = Transform::scale_about(0.45, 0.6, (550.0, 310.0));
        // A group (not plain: it has an opacity) holding a small turned picture.
        let group = doc.add_layer(None, "group", LayerKind::Group).unwrap();
        doc.layer_mut(group).unwrap().opacity = 0.7;
        let inner = doc
            .add_layer(Some(group), "inner", LayerKind::Pixel)
            .unwrap();
        paint_rect(&mut doc, inner, (330, 200, 420, 260), pattern_b);
        let l = doc.layer_mut(inner).unwrap();
        l.transform = Transform::rotate_about(-50.0, (375.0, 230.0));
        l.blend = BlendMode::Overlay;

        let doc = in_space(&doc).into_owned();
        let draw = |mode: BoundedPasses, comp: &mut Compositor| {
            comp.set_bounded_passes(mode);
            comp.take_bounded_stats();
            comp.compose(&ctx.device, &ctx.queue, &doc);
            let pixels = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            (pixels, comp.take_bounded_stats())
        };
        let (whole, none) = draw(BoundedPasses::Off, comp);
        assert_eq!(none, (0, 0), "no bounded pass when switched off");
        let (auto, (bounded, culled)) = draw(BoundedPasses::Auto, comp);
        assert!(
            bounded >= 6 && culled >= 1,
            "small layers bounded ({bounded}), the far one left out ({culled})"
        );
        let (always, (all, _)) = draw(BoundedPasses::Always, comp);
        assert!(all > bounded, "the canvas-sized base bounded too");
        let sample = |p: &[[f32; 4]]| -> Vec<[f32; 4]> { p.iter().step_by(3).copied().collect() };
        let cpu = composite_document(&doc);
        compare_sized("whole passes vs cpu", &sample(&whole), &sample(&cpu));
        compare_sized("auto vs cpu", &sample(&auto), &sample(&cpu));
        compare_sized("always vs cpu", &sample(&always), &sample(&cpu));
        compare_sized("auto vs whole passes", &auto, &whole);
        compare_sized("always vs whole passes", &always, &whole);
        // A whole pass also rewrites every pixel it does not touch and rounds it to the half
        // float of the work texture again (on some GPUs downwards), so the bounded way is if
        // anything closer to the reference, never further.
        let mean_error = |p: &[[f32; 4]]| -> f64 {
            let mut sum = 0.0f64;
            for (g, c) in p.iter().zip(&cpu) {
                for ch in 0..3 {
                    sum += f64::from((shown(g)[ch] - shown(c)[ch]).abs());
                }
            }
            sum / (p.len() * 3) as f64
        };
        let (e_whole, e_auto, e_always) =
            (mean_error(&whole), mean_error(&auto), mean_error(&always));
        eprintln!(
            "  mean error vs cpu: whole {e_whole:.5}, auto {e_auto:.5}, always {e_always:.5} codes"
        );
        assert!(e_auto <= e_whole + 1e-3 && e_always <= e_whole + 1e-3);

        // A magnified, turned detail render: pixel layers sampled nearest, part of the view off
        // the canvas.
        let camera = Transform::translate(-250.0, -180.0)
            .then(Transform::rotate_about(20.0, (0.0, 0.0)))
            .then(Transform::scale_about(2.5, 2.5, (0.0, 0.0)));
        for nearest in [true, false] {
            let view = nvp_gpu::DetailView {
                camera,
                size: (420, 300),
                nearest,
            };
            let detail = |mode: BoundedPasses, comp: &mut Compositor| {
                comp.set_bounded_passes(mode);
                comp.compose(&ctx.device, &ctx.queue, &doc);
                comp.take_bounded_stats();
                assert!(comp.compose_detail(&ctx.device, &ctx.queue, &doc, view, Vec::new()));
                let stats = comp.take_bounded_stats();
                (comp.read_detail(&ctx.device, &ctx.queue).unwrap().1, stats)
            };
            let (d_whole, _) = detail(BoundedPasses::Off, comp);
            let (d_auto, (b, c)) = detail(BoundedPasses::Auto, comp);
            assert!(b >= 1 && c >= 2, "detail: bounded {b}, left out {c}");
            let (d_always, _) = detail(BoundedPasses::Always, comp);
            compare_sized(
                &format!("detail auto (nearest {nearest})"),
                &d_auto,
                &d_whole,
            );
            compare_sized(
                &format!("detail always (nearest {nearest})"),
                &d_always,
                &d_whole,
            );
        }
        comp.set_bounded_passes(BoundedPasses::Auto);
    });
}

/// Huge layers drawn from reduced copies and windows (a canvas shown as a reduced copy, and its
/// detail render) bound their passes correctly too.
#[test]
fn bounded_passes_of_reduced_copies_and_windows_draw_like_whole_passes() {
    use nvp_core::Transform;
    use nvp_gpu::BoundedPasses;
    run_on_all_adapters(|ctx, comp| {
        comp.set_max_side(512);
        const CW: u32 = 1400;
        const CH: u32 = 900;
        let mut doc = Document::new(CW, CH, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint_rect(&mut doc, base, (0, 0, CW, CH), pattern_a);
        let big = doc.add_layer(None, "big", LayerKind::Pixel).unwrap();
        paint_rect(&mut doc, big, (100, 100, 1300, 800), pattern_b);
        doc.layer_mut(big).unwrap().transform =
            Transform::scale_about(0.3, 0.25, (0.0, 0.0)).then(Transform::translate(700.0, 500.0));
        let spot = doc.add_layer(None, "spot", LayerKind::Pixel).unwrap();
        paint_rect(&mut doc, spot, (1200, 50, 1290, 140), pattern_b);
        doc.layer_mut(spot).unwrap().transform = Transform::rotate_about(15.0, (1245.0, 95.0));
        let doc = in_space(&doc).into_owned();
        let draw = |mode: BoundedPasses, comp: &mut Compositor| {
            comp.set_bounded_passes(mode);
            comp.compose(&ctx.device, &ctx.queue, &doc);
            assert!(comp.is_proxy());
            let view = nvp_gpu::DetailView {
                camera: Transform::translate(-1000.0, -20.0).then(Transform::scale_about(
                    1.5,
                    1.5,
                    (0.0, 0.0),
                )),
                size: (400, 260),
                nearest: true,
            };
            assert!(comp.compose_detail(&ctx.device, &ctx.queue, &doc, view, Vec::new()));
            let detail = comp.read_detail(&ctx.device, &ctx.queue).unwrap().1;
            let shown = comp
                .read_back_level(&ctx.device, &ctx.queue, 0)
                .expect("read back")
                .1;
            (shown, detail)
        };
        let (whole, d_whole) = draw(BoundedPasses::Off, comp);
        let (always, d_always) = draw(BoundedPasses::Always, comp);
        let (auto, d_auto) = draw(BoundedPasses::Auto, comp);
        for (label, a, b) in [
            ("proxy always", &always, &whole),
            ("proxy auto", &auto, &whole),
            ("window always", &d_always, &d_whole),
            ("window auto", &d_auto, &d_whole),
        ] {
            compare_sized(label, a, b);
        }
        comp.set_bounded_passes(BoundedPasses::Auto);
    });
}

/// Golden frames of an animation: the document posed at several times (`anim::document_at`),
/// drawn by the GPU with ONE compositor reused from frame to frame (so only what changed is sent
/// again), must equal the CPU reference of the same frame. Position moves by fractions of a
/// pixel, the layer turns and fades and a blur's radius is animated.
#[test]
fn animated_frames_match_the_cpu_reference() {
    use nvp_core::Filter;
    use nvp_core::anim::{AnimData, Key, NamedEase, Prop, XfParts, document_at};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_a);
        let logo = doc.add_layer(None, "logo", LayerKind::Pixel).unwrap();
        paint(&mut doc, logo, pattern_b);
        let blur = doc
            .add_filter_layer(None, "blur", Filter::GaussianBlur { radius: 0.5 })
            .unwrap();
        let mut data = AnimData::default();
        data.set_xf_base(
            logo,
            XfParts {
                anchor: [35.0, 22.5],
                position: [35.0, 22.5],
                ..XfParts::default()
            },
        );
        let fps = data.setup.fps;
        let key = |data: &mut AnimData, id, p: Prop, f: i64, v: [f64; 4]| {
            let mut k = Key::new(fps.frame_time(f), v);
            NamedEase::EasyEase.apply(&mut k);
            data.track_mut(id, p).unwrap().put(k, false);
        };
        key(&mut data, logo, Prop::Position, 0, [20.3, 22.5, 0.0, 0.0]);
        key(&mut data, logo, Prop::Position, 30, [47.7, 18.25, 0.0, 0.0]);
        key(&mut data, logo, Prop::Rotation, 0, [0.0; 4]);
        key(&mut data, logo, Prop::Rotation, 30, [33.0, 0.0, 0.0, 0.0]);
        key(&mut data, logo, Prop::Opacity, 0, [0.2, 0.0, 0.0, 0.0]);
        key(&mut data, logo, Prop::Opacity, 30, [1.0, 0.0, 0.0, 0.0]);
        key(&mut data, blur, Prop::Filter(0), 0, [0.5, 0.0, 0.0, 0.0]);
        key(&mut data, blur, Prop::Filter(0), 30, [6.0, 0.0, 0.0, 0.0]);
        doc.set_anim(std::sync::Arc::new(data));
        for f in [0, 7, 15, 22, 30, 7] {
            let frame = document_at(&doc, fps.frame_time(f));
            comp.compose(&ctx.device, &ctx.queue, &in_space(&frame));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            compare_with(
                &format!("frame {f}"),
                &gpu,
                &composite_document(&frame),
                0.002,
                MAX_ALPHA_DIFF * 2.0,
                // A turned, faded layer is resampled into a half-float work texture before the
                // blur reads it: one more storage step than the plain filter tests.
                2.0,
            );
        }
    });
}

#[test]
fn track_mattes_match_the_cpu_reference() {
    use nvp_core::MatteMode;
    run_on_all_adapters(|ctx, comp| {
        for mode in MatteMode::ALL {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_b);
            let id = doc.add_layer(None, "layer", LayerKind::Pixel).unwrap();
            paint(&mut doc, id, pattern_a);
            let matte = doc.add_layer(None, "matte", LayerKind::Pixel).unwrap();
            paint(&mut doc, matte, pattern_b);
            {
                let l = doc.layer_mut(id).unwrap();
                l.matte = Some(mode);
                l.opacity = 0.9;
            }
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            compare_with(
                &format!("matte {}", mode.id()),
                &gpu,
                &composite_document(&doc),
                0.0,
                MAX_ALPHA_DIFF * 3.0,
                MAX_CODE_DIFF * 3.0,
            );
        }
    });
}

/// 3D layers seen through a camera (perspective homographies sampled in the blend shader), with
/// a mask, a blend mode, opacity, a light's shade, depth order and depth of field (a blur
/// group), against the CPU reference (`nvp_raster`'s projected layers).
#[test]
fn three_d_layers_and_cameras_match_the_cpu_reference() {
    use nvp_core::space3d::{Camera, LayerSpace, Light, LightKind};
    run_on_all_adapters(|ctx, comp| {
        for (case, light, dof) in [
            ("plain", false, false),
            ("lit", true, false),
            ("dof", false, true),
        ] {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_b);
            let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
            paint(&mut doc, a, pattern_a);
            let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
            paint(&mut doc, b, pattern_b);
            let mut m = nvp_core::LayerMask::reveal_all(W, H);
            set_mask_pixels(&mut m, 10, 5, 40, 30, |x, y| ((x * 9 + y * 5) % 256) as u8);
            doc.set_mask(a, Some(m)).unwrap();
            {
                let l = doc.layer_mut(a).unwrap();
                l.opacity = 0.85;
                l.blend = BlendMode::Multiply;
                l.transform = nvp_core::Transform::scale_about(0.7, 0.7, (35.0, 22.0));
            }
            doc.set_space(
                a,
                Some(LayerSpace {
                    three_d: true,
                    z: 15.0,
                    x_rotation: -25.0,
                    y_rotation: 38.0,
                    ..Default::default()
                }),
            );
            doc.layer_mut(b).unwrap().transform =
                nvp_core::Transform::scale_about(0.5, 0.5, (20.0, 10.0));
            doc.set_space(
                b,
                Some(LayerSpace {
                    three_d: true,
                    z: -12.0,
                    orientation: [10.0, -20.0, 15.0],
                    ..Default::default()
                }),
            );
            let cam = doc.add_layer(None, "camera", LayerKind::Group).unwrap();
            doc.layer_mut(cam).unwrap().transform = nvp_core::Transform::translate(48.0, 15.0);
            let mut c = Camera::for_canvas(W, H);
            c.zoom = 60.0;
            c.target = Some([35.0, 22.5, 10.0]);
            c.dof = dof;
            c.focus = 70.0;
            c.aperture = 8.0;
            doc.set_space(
                cam,
                Some(LayerSpace {
                    z: -60.0,
                    camera: Some(c),
                    ..Default::default()
                }),
            );
            if light {
                let l = doc.add_layer(None, "light", LayerKind::Group).unwrap();
                doc.layer_mut(l).unwrap().transform = nvp_core::Transform::translate(10.0, 5.0);
                let mut li = Light::new(LightKind::Spot, [35.0, 22.0, 0.0]);
                li.colour = [1.0, 0.7, 0.4];
                li.intensity = 1.3;
                li.cone = 120.0;
                doc.set_space(
                    l,
                    Some(LayerSpace {
                        z: -40.0,
                        light: Some(li),
                        ..Default::default()
                    }),
                );
            }
            let d = in_space(&doc).into_owned();
            {
                let r = d.for_render();
                assert!(
                    r.shown_space(a).is_some() && r.shown_space(b).is_some(),
                    "{case}"
                );
            }
            comp.compose(&ctx.device, &ctx.queue, &d);
            let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            compare_with(
                &format!("3d {case}"),
                &gpu,
                &composite_document(&d),
                0.004,
                MAX_ALPHA_DIFF * 2.0,
                2.0,
            );
        }
    });
}

/// Motion blur: a moving, turning layer with a mask, and a 3D layer seen by a moving camera,
/// both averaged over shutter samples in ONE blend pass each, against the CPU reference.
#[test]
fn motion_blur_matches_the_cpu_reference() {
    use nvp_core::anim::{AnimData, Key, Prop, XfParts, document_at};
    use nvp_core::space3d::{Camera, LayerSpace, MotionBlur, field};
    run_on_all_adapters(|ctx, comp| {
        let mut doc = Document::new(W, H, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        paint(&mut doc, base, pattern_b);
        let mover = doc.add_layer(None, "mover", LayerKind::Pixel).unwrap();
        paint(&mut doc, mover, pattern_a);
        let mut m = nvp_core::LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 30, 0, 70, 45, |x, _| (x * 4 % 256) as u8);
        doc.set_mask(mover, Some(m)).unwrap();
        let flat = doc.add_layer(None, "flat3d", LayerKind::Pixel).unwrap();
        paint(&mut doc, flat, pattern_b);
        doc.layer_mut(flat).unwrap().transform =
            nvp_core::Transform::scale_about(0.4, 0.4, (35.0, 22.0));
        let cam = doc.add_layer(None, "camera", LayerKind::Group).unwrap();
        doc.layer_mut(cam).unwrap().transform = nvp_core::Transform::translate(35.0, 22.5);
        let mut data = AnimData::default();
        data.setup.motion_blur = MotionBlur {
            on: true,
            angle: 270.0,
            phase: -135.0,
            samples: 16,
        };
        let fps = data.setup.fps;
        data.set_xf_base(
            mover,
            XfParts {
                anchor: [35.0, 22.5],
                position: [35.0, 22.5],
                scale: [0.6, 0.6],
                ..XfParts::default()
            },
        );
        let key = |data: &mut AnimData, id, p: Prop, f: i64, v: [f64; 4]| {
            data.track_mut(id, p)
                .unwrap()
                .put(Key::new(fps.frame_time(f), v), false);
        };
        key(&mut data, mover, Prop::Position, 0, [10.0, 20.0, 0.0, 0.0]);
        key(&mut data, mover, Prop::Position, 10, [80.0, 26.0, 0.0, 0.0]);
        key(&mut data, mover, Prop::Rotation, 0, [0.0; 4]);
        key(&mut data, mover, Prop::Rotation, 10, [90.0, 0.0, 0.0, 0.0]);
        data.set_xf_base(
            cam,
            XfParts {
                position: [35.0, 22.5],
                ..XfParts::default()
            },
        );
        key(&mut data, cam, Prop::Position, 0, [20.0, 22.5, 0.0, 0.0]);
        key(&mut data, cam, Prop::Position, 10, [60.0, 22.5, 0.0, 0.0]);
        doc.set_space(
            mover,
            Some(LayerSpace {
                motion_blur: true,
                ..Default::default()
            }),
        );
        doc.set_space(
            flat,
            Some(LayerSpace {
                three_d: true,
                motion_blur: true,
                ..Default::default()
            }),
        );
        let mut c = Camera::for_canvas(W, H);
        c.zoom = 60.0;
        c.target = None;
        doc.set_space(
            cam,
            Some(LayerSpace {
                z: -60.0,
                camera: Some(c),
                ..Default::default()
            }),
        );
        key(
            &mut data,
            cam,
            Prop::Space(field::Z),
            0,
            [-60.0, 0.0, 0.0, 0.0],
        );
        key(
            &mut data,
            cam,
            Prop::Space(field::Z),
            10,
            [-40.0, 0.0, 0.0, 0.0],
        );
        doc.set_anim(std::sync::Arc::new(data));
        for f in [3, 5, 8] {
            let frame = document_at(&doc, fps.frame_time(f));
            let d = in_space(&frame).into_owned();
            {
                let r = d.for_render();
                let n = r.shown_space(mover).map_or(0, |s| s.maps.len());
                assert!(n >= 3, "frame {f}: {n} samples");
                let n3 = r.shown_space(flat).map_or(0, |s| s.maps.len());
                assert!(n3 >= 2, "frame {f}: 3D {n3} samples");
            }
            comp.compose(&ctx.device, &ctx.queue, &d);
            let gpu = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            compare_with(
                &format!("motion blur frame {f}"),
                &gpu,
                &composite_document(&d),
                0.004,
                MAX_ALPHA_DIFF * 2.0,
                2.0,
            );
        }
    });
}

/// One library effect with some settings changed from their standard values.
fn fx_with(kind: nvp_core::FxKind, set: &[(&str, f32)]) -> nvp_core::Filter {
    let mut fx = nvp_core::Fx::new(kind);
    for (id, v) in set {
        assert!(fx.set(id, *v), "{} has no setting {id}", kind.id());
    }
    nvp_core::Filter::Fx(fx)
}

/// Cases for every library effect: the standard settings and others that reach the other
/// branches of its shader (styles, shapes, maps, the clock). The number is the share of pixels
/// allowed past the code limit: effects that cut at a hard threshold of a pixel's own
/// brightness or colour (keys, brightness wipe, print dots) can flip a pixel that lies within
/// a half-float step of the threshold (the backdrop is a half-float texture on the GPU).
fn fx_cases() -> Vec<(nvp_core::Filter, f32)> {
    use nvp_core::FxKind::*;
    let mut v = Vec::new();
    let mut add = |k, set: &[(&str, f32)], outliers: f32| v.push((fx_with(k, set), outliers));
    add(Dissolve, &[("progress", 0.45)], 0.0);
    add(
        Dissolve,
        &[
            ("progress", 0.6),
            ("style", 1.0),
            ("size", 5.0),
            ("seed", 3.0),
        ],
        0.0,
    );
    add(
        Dissolve,
        &[
            ("progress", 0.3),
            ("style", 2.0),
            ("size", 9.0),
            ("softness", 0.5),
        ],
        0.0,
    );
    add(
        LinearWipe,
        &[("progress", 0.4), ("angle", 30.0), ("feather", 8.0)],
        0.0,
    );
    add(
        LinearWipe,
        &[("progress", 0.7), ("angle", 200.0), ("feather", 0.0)],
        0.01,
    );
    add(ShapeWipe, &[("progress", 0.5)], 0.0);
    add(
        ShapeWipe,
        &[("progress", 0.4), ("shape", 1.0), ("center_x", 0.2)],
        0.0,
    );
    add(
        ShapeWipe,
        &[("progress", 0.6), ("shape", 2.0), ("feather", 3.0)],
        0.0,
    );
    add(ClockWipe, &[("progress", 0.35), ("start_angle", 45.0)], 0.0);
    add(
        ClockWipe,
        &[("progress", 0.6), ("reverse", 1.0), ("center_y", 0.3)],
        0.0,
    );
    add(Slide, &[("progress", 0.4), ("angle", 0.0)], 0.0);
    add(
        Slide,
        &[("progress", 0.25), ("angle", 120.0), ("distance", 60.0)],
        0.0,
    );
    add(ZoomIn, &[("progress", 0.5)], 0.0);
    add(
        ZoomIn,
        &[
            ("progress", 0.3),
            ("start_scale", 3.0),
            ("fade", 0.0),
            ("center_x", 0.3),
        ],
        0.0,
    );
    add(BlurDissolve, &[("progress", 0.5), ("radius", 8.0)], 0.0);
    add(LumaWipe, &[("progress", 0.5), ("source", 0.0)], 0.01);
    add(
        LumaWipe,
        &[
            ("progress", 0.4),
            ("source", 1.0),
            ("angle", 70.0),
            ("invert", 1.0),
        ],
        0.0,
    );
    add(LumaWipe, &[("progress", 0.6), ("source", 2.0)], 0.0);
    add(
        LumaWipe,
        &[("progress", 0.5), ("source", 3.0), ("scale", 12.0)],
        0.0,
    );
    add(FoldAway, &[("progress", 0.4)], 0.0);
    add(
        FoldAway,
        &[("progress", 0.65), ("angle", 140.0), ("shade", 1.0)],
        0.0,
    );
    add(Ramp, &[], 0.0);
    add(Ramp, &[("shape", 1.0), ("opacity", 0.6)], 0.0);
    add(FourColour, &[], 0.0);
    add(FourColour, &[("blend", 4.0), ("opacity", 0.5)], 0.0);
    add(Checkerboard, &[("size", 6.0), ("angle", 20.0)], 0.0);
    add(Grid, &[("size", 9.0), ("width", 2.0), ("angle", 15.0)], 0.0);
    add(Grid, &[("size", 12.0), ("background_opacity", 0.4)], 0.0);
    add(FractalNoise, &[("scale", 14.0)], 0.0);
    add(
        FractalNoise,
        &[("scale", 9.0), ("style", 1.0), ("evolution", 1.3)],
        0.0,
    );
    add(
        FractalNoise,
        &[
            ("scale", 20.0),
            ("style", 2.0),
            ("detail", 6.0),
            ("speed", 0.7),
            ("clock", 2.0),
        ],
        0.0,
    );
    add(Cells, &[("scale", 11.0)], 0.0);
    add(
        Cells,
        &[("scale", 9.0), ("style", 1.0), ("evolution", 2.0)],
        0.0,
    );
    add(
        Cells,
        &[("scale", 13.0), ("style", 2.0), ("seed", 4.0)],
        0.0,
    );
    add(Rays, &[], 0.0);
    add(
        Rays,
        &[
            ("style", 1.0),
            ("count", 5.0),
            ("rotation", 30.0),
            ("clock", 1.5),
        ],
        0.0,
    );
    add(ChromaKey, &[], 0.01);
    add(ChromaKey, &[("tolerance", 0.12), ("spill", 1.0)], 0.01);
    add(LumaKey, &[("threshold", 0.4)], 0.01);
    add(
        LumaKey,
        &[("threshold", 0.6), ("keep", 1.0), ("softness", 0.3)],
        0.01,
    );
    add(ColourRangeKey, &[], 0.01);
    add(ColourRangeKey, &[("invert", 1.0), ("hue", 60.0)], 0.01);
    add(MatteChoke, &[("softness", 2.0)], 0.0);
    add(MatteChoke, &[("softness", 1.5), ("choke", 0.6)], 0.0);
    add(MatteChoke, &[("softness", 1.0), ("choke", -0.5)], 0.0);
    add(Displace, &[("amount_x", 4.0), ("amount_y", -3.0)], 0.01);
    add(
        Displace,
        &[("source", 1.0), ("amount_x", 5.0), ("scale", 10.0)],
        0.0,
    );
    add(WaveWarp, &[("amplitude", 4.0), ("wavelength", 20.0)], 0.0);
    add(
        WaveWarp,
        &[
            ("amplitude", 3.0),
            ("wavelength", 15.0),
            ("shape", 1.0),
            ("angle", 50.0),
        ],
        0.0,
    );
    add(
        WaveWarp,
        &[("amplitude", 3.0), ("shape", 2.0), ("phase", 90.0)],
        0.01,
    );
    add(RgbSplit, &[("amount", 3.0), ("angle", 30.0)], 0.0);
    add(RgbSplit, &[("amount", 4.0), ("mode", 1.0)], 0.0);
    add(Scanlines, &[("spacing", 3.0)], 0.0);
    add(
        Scanlines,
        &[
            ("spacing", 5.0),
            ("curvature", 0.8),
            ("vignette", 0.7),
            ("roll", 10.0),
            ("clock", 0.5),
        ],
        0.0,
    );
    add(Halftone, &[("size", 5.0)], 0.02);
    add(
        Halftone,
        &[
            ("size", 6.0),
            ("style", 1.0),
            ("colours", 1.0),
            ("angle", 0.0),
        ],
        0.02,
    );
    v
}

#[test]
fn library_effects_match_the_cpu_reference() {
    let cases = fx_cases();
    // Every effect but the particles (their own test below) has at least one case.
    for k in nvp_core::FxKind::all() {
        if k != nvp_core::FxKind::Particles {
            assert!(
                cases
                    .iter()
                    .any(|(f, _)| matches!(f, nvp_core::Filter::Fx(fx) if fx.kind == k)),
                "{} has no case",
                k.id()
            );
        }
    }
    run_on_all_adapters(|ctx, comp| {
        for (f, outliers) in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            // A group holds the top layer and the effect, so transitions reveal the base.
            let g = doc.add_layer(None, "group", LayerKind::Group).unwrap();
            let top = doc.add_layer(Some(g), "top", LayerKind::Pixel).unwrap();
            paint(&mut doc, top, pattern_b);
            let img = doc.pixels_mut(top).unwrap();
            img.fill_rect(10, 6, 12, 9, [0, 0, 0, 0]);
            img.fill_rect(34, 18, 14, 12, [40, 200, 60, 200]);
            let id = doc.add_filter_layer(Some(g), "fx", *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            assert!(
                cpu.iter()
                    .zip(&composite_without(&doc, id))
                    .any(|(a, b)| (0..4).any(|k| (a[k] - b[k]).abs() > 0.02)),
                "{f:?} changes the picture"
            );
            compare_with(
                &format!("{f:?}"),
                &gpu,
                &cpu,
                threshold_flips(*outliers),
                MAX_ALPHA_DIFF * 2.0,
                MAX_CODE_DIFF * 2.0,
            );
        }
    });
}

#[test]
fn library_effects_drawn_from_canvas_points_are_the_same_in_a_magnified_detail_render() {
    use nvp_core::FxKind::*;
    use nvp_core::Transform;
    let cases = [
        fx_with(
            LinearWipe,
            &[("progress", 0.4), ("angle", 30.0), ("feather", 8.0)],
        ),
        fx_with(ShapeWipe, &[("progress", 0.5), ("shape", 2.0)]),
        fx_with(FractalNoise, &[("scale", 14.0)]),
        fx_with(Cells, &[("scale", 11.0), ("style", 1.0)]),
        fx_with(Rays, &[]),
        fx_with(Checkerboard, &[("size", 6.0), ("angle", 20.0)]),
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            doc.add_filter_layer(None, "fx", *f).unwrap();
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let normal = comp.read_back(&ctx.device, &ctx.queue).unwrap();
            let view = nvp_gpu::DetailView {
                camera: Transform::scale_about(2.0, 2.0, (0.0, 0.0))
                    .then(Transform::translate(-0.5, -0.5)),
                size: (2 * W, 2 * H),
                nearest: true,
            };
            assert!(comp.compose_detail(
                &ctx.device,
                &ctx.queue,
                &in_space(&doc),
                view,
                Vec::new()
            ));
            let (_, detail) = comp.read_detail(&ctx.device, &ctx.queue).unwrap();
            let even: Vec<[f32; 4]> = (0..H)
                .flat_map(|y| (0..W).map(move |x| (x, y)))
                .map(|(x, y)| detail[(2 * y * 2 * W + 2 * x) as usize])
                .collect();
            compare_sized(&format!("{f:?} at 2x"), &even, &normal);
        }
    });
}

#[test]
fn particles_match_the_cpu_reference() {
    use nvp_core::FxKind::Particles;
    let cases = [
        fx_with(Particles, &[("clock", 1.5)]),
        fx_with(
            Particles,
            &[
                ("clock", 2.0),
                ("emitter", 1.0),
                ("shape", 1.0),
                ("size_start", 3.0),
                ("gravity", 30.0),
            ],
        ),
        fx_with(
            Particles,
            &[
                ("clock", 3.0),
                ("emitter", 2.0),
                ("shape", 3.0),
                ("size_start", 14.0),
                ("size_end", 10.0),
                ("turbulence", 40.0),
            ],
        ),
        fx_with(
            Particles,
            &[
                ("clock", 1.0),
                ("emitter", 3.0),
                ("shape", 4.0),
                ("speed", 80.0),
                ("rate", 200.0),
            ],
        ),
        fx_with(Particles, &[("clock", 2.5), ("shape", 2.0), ("seed", 9.0)]),
    ];
    run_on_all_adapters(|ctx, comp| {
        for f in &cases {
            let mut doc = Document::new(W, H, 72.0);
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_a);
            let id = doc.add_filter_layer(None, "particles", *f).unwrap();
            doc.layer_mut(id).unwrap().opacity = 0.9;
            comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(&doc);
            assert!(
                cpu.iter()
                    .zip(&composite_without(&doc, id))
                    .any(|(a, b)| (0..3).any(|k| (a[k] - b[k]).abs() > 0.02)),
                "{f:?} draws particles"
            );
            compare(&format!("{f:?}"), &gpu, &cpu, 0.0);
        }
        // Over nothing: the particles make their own alpha.
        let mut doc = Document::new(W, H, 72.0);
        doc.add_filter_layer(None, "particles", cases[1]).unwrap();
        comp.compose(&ctx.device, &ctx.queue, &in_space(&doc));
        let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
        compare(
            "particles over nothing",
            &gpu,
            &composite_document(&doc),
            0.0,
        );
    });
}

/// A puppet layer: the GPU draws the bent mesh as textured triangles from the layer's own
/// pixels; it must match the CPU reference (`nvp_raster::puppet`) plain, moved and turned,
/// masked, with opacity and a blend mode, and over nothing.
#[test]
fn puppet_meshes_match_the_cpu_reference() {
    use nvp_core::rig::{Puppet, PuppetPin};
    use nvp_core::{LayerMask, Transform};
    fn puppet_doc(over_base: bool) -> (Document, nvp_core::LayerId) {
        let mut doc = Document::new(W, H, 72.0);
        if over_base {
            let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
            paint(&mut doc, base, pattern_b);
        }
        let id = doc.add_layer(None, "puppet", LayerKind::Pixel).unwrap();
        let img = doc.pixels_mut(id).unwrap();
        for y in 8..38 {
            for x in 10..60 {
                img.set_pixel(x, y, pattern_a(x, y));
            }
        }
        let img = doc.pixels(id).unwrap().clone();
        let mut p = Puppet::build([10, 8, 50, 30], 5, |x, y| {
            if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
                0
            } else {
                img.pixel(x as u32, y as u32)[3]
            }
        })
        .expect("mesh");
        let mut a = PuppetPin::new(0, [12.0, 22.0]);
        a.pos = [14.0, 25.0];
        let mut b = PuppetPin::new(1, [58.0, 22.0]);
        b.pos = [52.0, 9.0];
        let c = PuppetPin::new(2, [35.0, 30.0]);
        p.pins = vec![a, b, c];
        doc.set_puppet(id, Some(p)).unwrap();
        (doc, id)
    }
    run_on_all_adapters(|ctx, comp| {
        let mut cases: Vec<(&str, Document)> = Vec::new();
        let (doc, _) = puppet_doc(true);
        cases.push(("plain", doc));
        let (mut doc, id) = puppet_doc(true);
        doc.layer_mut(id).unwrap().transform =
            Transform::rotate_about(17.0, (35.0, 22.0)).then(Transform::translate(3.5, -2.25));
        cases.push(("turned and moved", doc));
        let (mut doc, id) = puppet_doc(true);
        let mut m = LayerMask::reveal_all(W, H);
        set_mask_pixels(&mut m, 20, 0, 50, 45, |x, _| ((x - 20) * 255 / 30) as u8);
        doc.set_mask(id, Some(m)).unwrap();
        cases.push(("masked", doc));
        let (mut doc, id) = puppet_doc(true);
        doc.layer_mut(id).unwrap().opacity = 0.6;
        doc.layer_mut(id).unwrap().blend = BlendMode::Multiply;
        cases.push(("opacity and multiply", doc));
        let (doc, _) = puppet_doc(false);
        cases.push(("over nothing", doc));
        for (label, doc) in &cases {
            comp.compose(&ctx.device, &ctx.queue, &in_space(doc));
            let gpu = comp.read_back(&ctx.device, &ctx.queue).expect("read back");
            let cpu = composite_document(doc);
            // Both keep the bent picture as 8-bit codes, and the sample place inside a triangle
            // is interpolated by the card (not bit for bit the CPU's barycentric weights), so a
            // value right at a rounding step may land one 8-bit step apart: alpha may differ by
            // one code. Pixel centres on a shared edge may fall to either triangle.
            compare_with(
                &format!("puppet {label}"),
                &gpu,
                &cpu,
                0.01,
                1.5 / 255.0,
                MAX_CODE_DIFF,
            );
        }
        // The bend is visible: the mesh really moved something.
        let (doc, id) = puppet_doc(true);
        let mut flat = doc.clone();
        flat.set_puppet(id, None).unwrap();
        let (a, b) = (composite_document(&doc), composite_document(&flat));
        assert!(a.iter().zip(&b).any(|(x, y)| (x[0] - y[0]).abs() > 0.05));
    });
}
