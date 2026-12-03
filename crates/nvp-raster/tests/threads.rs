//! Using many cores must not change a single value: the same picture comes out with one
//! thread and with all of them.
#![allow(clippy::unwrap_used)]

use nvp_core::{
    Adjustment, BlendMode, Document, Filter, LayerKind, LayerMask, TiledMask, Transform,
};

fn doc() -> Document {
    let (w, h) = (700u32, 500u32); // over the size where threads start
    let mut doc = Document::new(w, h, 72.0);
    for n in 0..4u32 {
        let id = doc
            .add_layer(None, format!("L{n}"), LayerKind::Pixel)
            .unwrap();
        let img = doc.pixels_mut(id).unwrap();
        for y in 0..h {
            for x in 0..w {
                if (x * 3 + y * 5 + n * 17) % 11 > 2 {
                    img.set_pixel(
                        x,
                        y,
                        [
                            (x % 251) as u8,
                            (y % 241) as u8,
                            (n * 60) as u8,
                            100 + (x % 150) as u8,
                        ],
                    );
                }
            }
        }
        let l = doc.layer_mut(id).unwrap();
        if n % 2 == 1 {
            l.blend = BlendMode::Multiply;
            l.transform = Transform::rotate_about(7.0 * n as f32, (350.0, 250.0));
        } else {
            l.transform = Transform::translate(13.0, -9.0);
        }
        if n == 2 {
            let mut m = LayerMask::reveal_all(w, h);
            m.tile_for_edit((0, 0))[50 * 256 + 50] = 10;
            doc.set_mask(id, Some(m)).unwrap();
        }
    }
    let f = doc.add_layer(None, "blur", LayerKind::LiveFilter).unwrap();
    doc.set_filter(f, Filter::GaussianBlur { radius: 4.0 })
        .unwrap();
    let a = doc.add_layer(None, "adj", LayerKind::Adjustment).unwrap();
    doc.set_adjustment(a, Adjustment::Invert).unwrap();
    doc
}

#[test]
fn one_thread_and_many_threads_give_identical_results() {
    let d = doc();
    let (w, h) = (700usize, 500usize);
    let src: Vec<[f32; 4]> = (0..w * h)
        .map(|i| {
            [
                (i % 97) as f32 / 97.0,
                (i % 53) as f32 / 53.0,
                (i % 31) as f32 / 31.0,
                0.5 + (i % 7) as f32 / 14.0,
            ]
        })
        .collect();
    let filters = [
        Filter::GaussianBlur { radius: 6.0 },
        Filter::MotionBlur {
            length: 9.0,
            angle: 30.0,
        },
        Filter::Median { radius: 2 },
        Filter::LensBlur { radius: 4.0 },
        Filter::AddNoise {
            amount: 0.5,
            monochrome: false,
            seed: 3,
        },
        Filter::Pixelate { size: 6 },
        Filter::Vignette {
            amount: -0.5,
            radius: 0.4,
            softness: 0.5,
        },
        Filter::OuterGlow {
            color: [1.0, 0.5, 0.0],
            opacity: 0.8,
            size: 5.0,
            spread: 0.3,
        },
    ];
    let mut sel = TiledMask::new(700, 500);
    for y in 100..400 {
        for x in 100..600 {
            sel.set(x, y, 255);
        }
    }
    let run = || {
        let composite = nvp_raster::composite_document(&d);
        let filtered: Vec<_> = filters
            .iter()
            .map(|f| nvp_raster::apply_filter(f, &src, w, h))
            .collect();
        let feathered = nvp_raster::feather(&sel, 9);
        let grown = nvp_raster::grow_shrink(&sel, 5);
        let scaled = nvp_raster::crop_resize(&src, 700, 500, (10, 10, 600, 400), 300, 200).unwrap();
        let big = nvp_raster::crop_resize(&src, 700, 500, (0, 0, 700, 500), 1000, 800).unwrap();
        let mask_of = |m: &TiledMask| {
            (0..500u32)
                .flat_map(|y| (0..700u32).map(move |x| (x, y)))
                .map(|(x, y)| m.get(x, y))
                .collect::<Vec<u8>>()
        };
        (
            composite,
            filtered,
            mask_of(&feathered),
            mask_of(&grown),
            scaled,
            big,
        )
    };
    nvp_raster::set_threads(1);
    let one = run();
    nvp_raster::set_threads(0);
    let many = run();
    nvp_raster::set_threads(5);
    let five = run();
    assert!(one == many, "all cores differ from one");
    assert!(one == five, "five threads differ from one");
}
