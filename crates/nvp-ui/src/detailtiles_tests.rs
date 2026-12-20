use super::*;
use nvp_core::{LayerKind, Node, SubPath, TextData, VectorData};
use std::sync::OnceLock;

fn fonts() -> crate::textui::Fonts {
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    let cell = OnceLock::new();
    let _ = cell.set(lib);
    Arc::new(cell)
}

fn shape(points: &[(f32, f32)], colour: [u8; 4]) -> VectorData {
    VectorData {
        paths: vec![SubPath {
            nodes: points.iter().map(|&(x, y)| Node::corner(x, y)).collect(),
            closed: true,
        }],
        fill: Some(nvp_core::Paint::Solid(colour)),
        stroke: None,
        fill_rule: nvp_core::FillRule::NonZero,
        origin: (0, 0),
        extras: Vec::new(),
        global_fill: None,
        global_stroke: None,
        overprint: false,
        repeater: None,
    }
}

/// A page with a big turned shape, small triangles, a stroked shape, a moved layer and a text.
fn scene() -> (Document, Vec<LayerId>) {
    let mut doc = Document::new(1200, 900, 72.0);
    let mut ids = Vec::new();
    let big = doc.add_layer(None, "big", LayerKind::Pixel).unwrap();
    doc.replace_vector(
        big,
        Some(shape(
            &[(40.0, 60.0), (1100.0, 120.0), (900.0, 850.0), (80.0, 700.0)],
            [30, 90, 200, 255],
        )),
    )
    .unwrap();
    ids.push(big);
    for i in 0..30 {
        let id = doc.add_layer(None, "tri", LayerKind::Pixel).unwrap();
        let (x, y) = ((i % 6) as f32 * 180.0 + 20.0, (i / 6) as f32 * 160.0 + 30.0);
        doc.replace_vector(
            id,
            Some(shape(
                &[(x, y), (x + 120.5, y + 13.25), (x + 47.0, y + 131.0)],
                [200, (i * 8) as u8, 40, 230],
            )),
        )
        .unwrap();
        ids.push(id);
    }
    let stroked = doc.add_layer(None, "stroked", LayerKind::Pixel).unwrap();
    let mut s = shape(
        &[(300.0, 300.0), (700.0, 340.0), (520.0, 640.0)],
        [0, 0, 0, 0],
    );
    s.fill = None;
    s.stroke = Some(nvp_core::StrokeStyle::solid([0, 0, 0, 255], 9.0));
    doc.replace_vector(stroked, Some(s)).unwrap();
    doc.layer_mut(stroked).unwrap().transform =
        Transform::rotate_about(13.0, (500.0, 450.0)).then(Transform::translate(7.5, -3.25));
    ids.push(stroked);
    let text = doc.add_layer(None, "text", LayerKind::Pixel).unwrap();
    doc.replace_text(
        text,
        Some(TextData {
            text: "Tiles keep the letters sharp".into(),
            family: "DejaVu Sans".into(),
            size: 40.0,
            color: [10, 10, 10, 255],
            ..TextData::default()
        }),
    )
    .unwrap();
    doc.layer_mut(text).unwrap().transform = Transform::translate(150.0, 400.0);
    ids.push(text);
    (doc, ids)
}

fn view_at(scale: f32, turn: f32, pan: (f32, f32), size: (u32, u32)) -> DetailView {
    quantised(DetailView {
        camera: Transform::scale_about(scale, scale, (0.0, 0.0))
            .then(Transform::rotate_about(turn, (0.0, 0.0)))
            .then(Transform::translate(pan.0, pan.1)),
        size,
        nearest: true,
    })
}

fn request(doc: &Document, view: DetailView, f: &crate::textui::Fonts) -> Request {
    let mut memo = Memo::default();
    Request {
        view,
        layers: collect(
            doc,
            view,
            true,
            &mut memo,
            (0, doc.revision(), false, None, 0),
        ),
        fonts: Some(f.clone()),
        outline: false,
    }
}

/// A picture laid into a `size` view, RGBA, transparent where it has nothing.
fn laid(p: &DetailPicture, size: (u32, u32)) -> Vec<u8> {
    let mut out = vec![0u8; (size.0 * size.1 * 4) as usize];
    let mut put = |origin: (i32, i32), w: u32, h: u32, rgba: &[u8], cut: (i32, i32, i32, i32)| {
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let (cx, cy) = (origin.0 + x, origin.1 + y);
                if cx < cut.0 || cy < cut.1 || cx >= cut.2 || cy >= cut.3 {
                    continue;
                }
                if cx < 0 || cy < 0 || cx >= size.0 as i32 || cy >= size.1 as i32 {
                    continue;
                }
                let s = ((y * w as i32 + x) * 4) as usize;
                let d = ((cy * size.0 as i32 + cx) * 4) as usize;
                out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
            }
        }
    };
    let cut = (
        p.origin.0,
        p.origin.1,
        p.origin.0 + p.size.0 as i32,
        p.origin.1 + p.size.1 as i32,
    );
    if p.pieces.is_empty() {
        put(p.origin, p.size.0, p.size.1, &p.rgba, cut);
    } else {
        for piece in &p.pieces {
            put(piece.origin, piece.size.0, piece.size.1, &piece.rgba, cut);
        }
    }
    out
}

/// Largest difference of premultiplied colour or alpha between the two sets of pictures, layer
/// by layer (straight colour of a nearly transparent edge pixel only says how it was rounded).
fn worst(a: &[DetailPicture], b: &[DetailPicture], size: (u32, u32)) -> u8 {
    assert_eq!(a.len(), b.len(), "same layers");
    let pm = |p: &[u8], c: usize| (u32::from(p[c]) * u32::from(p[3]) + 127) / 255;
    let mut worst = 0u32;
    for pa in a {
        let pb = b.iter().find(|p| p.id == pa.id).expect("same layer");
        let (la, lb) = (laid(pa, size), laid(pb, size));
        for (x, y) in la.chunks(4).zip(lb.chunks(4)) {
            worst = worst.max(u32::from(x[3].abs_diff(y[3])));
            for c in 0..3 {
                worst = worst.max(pm(x, c).abs_diff(pm(y, c)));
            }
        }
    }
    worst as u8
}

#[test]
fn a_camera_moved_by_whole_pixels_keeps_its_grid() {
    let c = view_at(3.7, 0.0, (1000.3333, -20.6667), (100, 100)).camera;
    let (g, s) = split_camera(c);
    assert!(g.tx >= 0.0 && g.tx < 1.0 && g.ty >= 0.0 && g.ty < 1.0);
    assert_eq!((g.tx + s.0 as f32, g.ty + s.1 as f32), (c.tx, c.ty));
    // The same view moved by whole pixels, with the offset worked out in f32 differently.
    for dx in [1.0f32, 37.0, 513.0, -2048.0] {
        let moved = Transform {
            tx: (1000.3333 + dx) * 1.0,
            ..c
        };
        let (g2, s2) = split_camera(moved);
        assert_eq!(g2, g, "the grid stays for a move of {dx}");
        assert_eq!(s2.0, s.0 + dx as i32);
    }
    // A fraction that rounds up to a whole pixel.
    let (g, s) = split_camera(Transform::translate(4.9999, 0.0));
    assert_eq!((g.tx, s.0), (0.0, 5));
}

#[test]
fn the_view_centre_lands_on_whole_pixels_except_where_100_percent_snaps_the_corner() {
    assert_eq!(
        crate::detail::snap_view_center([10.4, 20.6], (7, 8), 2.5, 0.3),
        [10.0, 21.0]
    );
    // Exactly 100 %: the page corner is put on a whole pixel instead (7 px wide: x.5).
    let c = crate::detail::snap_view_center([32.2, 32.25], (7, 8), 1.0, 0.0);
    assert_eq!(c, nvp_gpu::snap_center([32.2, 32.25], (7, 8), 1.0, 0.0));
    assert_eq!(c, [32.5, 32.0]);
}

#[test]
fn tiled_pictures_are_the_pictures_of_the_whole_view() {
    let f = fonts();
    let (doc, _) = scene();
    for (scale, turn) in [(1.5f32, 0.0f32), (3.7, 0.0), (6.0, 10.0)] {
        let view = view_at(scale, turn, (-700.25, -300.5), (1500, 1100));
        let mut cache = TileCache::new(KEEP_BYTES);
        let (tiled, stats) = cache.render(&request(&doc, view, &f), &|| false).unwrap();
        assert!(stats.drawn > 0 && stats.reused == 0);
        let whole = crate::detail::pictures(&doc, &view, f.get());
        let w = worst(&tiled, &whole, view.size);
        assert!(w <= 2, "scale {scale} turn {turn}: worst difference {w}");
    }
}

#[test]
fn a_pan_draws_only_the_tiles_that_came_into_view() {
    let f = fonts();
    let (doc, _) = scene();
    let size = (1500, 1100);
    let mut cache = TileCache::new(KEEP_BYTES);
    let first = view_at(4.0, 0.0, (-600.4, -500.7), size);
    let (_, a) = cache.render(&request(&doc, first, &f), &|| false).unwrap();
    // The same view again: everything from the cache.
    let (_, again) = cache.render(&request(&doc, first, &f), &|| false).unwrap();
    assert_eq!(again.drawn, 0);
    assert_eq!(again.reused, a.drawn);
    // Moved 300 px to the left by whole pixels.
    let moved = view_at(4.0, 0.0, (-900.4, -500.7), size);
    assert_eq!(split_camera(moved.camera).0, split_camera(first.camera).0);
    let (pics, b) = cache.render(&request(&doc, moved, &f), &|| false).unwrap();
    assert!(b.reused > 0, "{b:?}");
    assert!(
        b.drawn * 3 < a.drawn,
        "a 300 px pan draws one column of tiles, not the view: {b:?} vs {a:?}"
    );
    // And the reused tiles land right.
    let fresh = TileCache::new(KEEP_BYTES)
        .render(&request(&doc, moved, &f), &|| false)
        .unwrap()
        .0;
    assert_eq!(worst(&pics, &fresh, size), 0);
}

#[test]
fn an_edit_draws_only_the_layer_that_changed() {
    let f = fonts();
    let (mut doc, ids) = scene();
    let view = view_at(2.0, 0.0, (-100.0, -100.0), (1600, 1200));
    let mut cache = TileCache::new(KEEP_BYTES);
    let mut memo = Memo::default();
    let req = |doc: &Document, memo: &mut Memo| Request {
        view,
        layers: collect(doc, view, true, memo, (0, doc.revision(), false, None, 0)),
        fonts: Some(f.clone()),
        outline: false,
    };
    let (_, a) = cache.render(&req(&doc, &mut memo), &|| false).unwrap();
    // One small triangle moves.
    let id = ids[5];
    doc.layer_mut(id).unwrap().transform = Transform::translate(3.0, 2.0);
    let (pics, b) = cache.render(&req(&doc, &mut memo), &|| false).unwrap();
    let r = request(&doc, view, &f);
    let tiles_of_it = tiles_of(
        &prepare(
            r.layers.iter().find(|j| j.id == id).unwrap(),
            split_camera(view.camera).0,
            false,
            f.get(),
        ),
        view.size,
        split_camera(view.camera).1,
    )
    .len();
    assert_eq!(b.drawn, tiles_of_it, "{b:?} of {a:?}");
    let whole = crate::detail::pictures(&doc, &view, f.get());
    assert!(worst(&pics, &whole, view.size) <= 2);
}

#[test]
fn the_cache_stays_within_its_budget_and_still_answers_in_full() {
    let f = fonts();
    let (doc, _) = scene();
    let budget = 3 * 1024 * 1024;
    let mut cache = TileCache::new(budget);
    for (i, scale) in [2.0f32, 3.0, 5.0, 8.0].into_iter().enumerate() {
        let view = view_at(scale, 0.0, (-(i as f32) * 400.0, -200.0), (1800, 1200));
        let (pics, stats) = cache.render(&request(&doc, view, &f), &|| false).unwrap();
        assert!(cache.bytes() <= budget, "{} > {budget}", cache.bytes());
        assert_eq!(stats.bytes, cache.bytes());
        let whole = crate::detail::pictures(&doc, &view, f.get());
        assert!(worst(&pics, &whole, view.size) <= 2);
    }
}

#[test]
fn a_stopped_request_draws_nothing_more_and_answers_nothing() {
    let f = fonts();
    let (doc, _) = scene();
    let view = view_at(3.0, 0.0, (0.0, 0.0), (1200, 900));
    let mut cache = TileCache::new(KEEP_BYTES);
    assert!(cache.render(&request(&doc, view, &f), &|| true).is_none());
    assert_eq!(cache.bytes(), 0);
}

/// A renderer that says when it starts and waits for a go before it answers with the request's
/// view size as its only "picture".
fn gated() -> (RenderFn, mpsc::Receiver<(u32, u32)>, mpsc::Sender<()>) {
    let (started, starts) = mpsc::channel();
    let (go, gate) = mpsc::channel::<()>();
    let render: RenderFn = Box::new(move |req, _cancelled| {
        let _ = started.send(req.view.size);
        let _ = gate.recv();
        Some((
            Vec::new(),
            Stats {
                drawn: req.view.size.0 as usize,
                ..Stats::default()
            },
        ))
    });
    (render, starts, go)
}

fn bare(size: (u32, u32)) -> Request {
    Request {
        view: DetailView {
            camera: Transform::IDENTITY,
            size,
            nearest: true,
        },
        layers: Vec::new(),
        fonts: None,
        outline: false,
    }
}

#[test]
fn a_result_for_an_older_request_is_never_shown() {
    let (render, starts, go) = gated();
    let mut w = Worker::with_renderer(render, None);
    let a = w.request(bare((10, 10)));
    // The worker is drawing A when B is asked for.
    assert_eq!(starts.recv_timeout(Duration::from_secs(5)), Ok((10, 10)));
    let b = w.request(bare((20, 20)));
    assert!(b > a);
    go.send(()).unwrap();
    // A's answer arrives but is dropped.
    assert!(w.wait(Duration::from_millis(300)).is_none());
    assert_eq!(starts.recv_timeout(Duration::from_secs(5)), Ok((20, 20)));
    go.send(()).unwrap();
    let d = w.wait(Duration::from_secs(5)).expect("B's answer");
    assert_eq!((d.generation, d.view.size), (b, (20, 20)));
    // After a cancel nothing in flight is shown.
    w.request(bare((30, 30)));
    assert_eq!(starts.recv_timeout(Duration::from_secs(5)), Ok((30, 30)));
    w.cancel();
    go.send(()).unwrap();
    assert!(w.wait(Duration::from_millis(300)).is_none());
}

#[test]
fn the_worker_answers_in_the_background_with_the_cached_pictures() {
    let f = fonts();
    let (doc, _) = scene();
    let view = view_at(4.0, 0.0, (-500.0, -300.0), (1500, 1000));
    let (rang, ring) = mpsc::channel();
    let notify: Notify = Arc::new(move || {
        let _ = rang.send(());
    });
    let mut w = Worker::new(KEEP_BYTES, Some(notify));
    let generation = w.request(request(&doc, view, &f));
    // Nothing waits for it here; it arrives later and says so.
    ring.recv_timeout(Duration::from_secs(20))
        .expect("notified");
    let d = w.poll().expect("ready after the notice");
    assert_eq!(d.generation, generation);
    let whole = crate::detail::pictures(&doc, &view, f.get());
    assert!(worst(&d.pictures, &whole, view.size) <= 2);
    // The same view again comes from the cache.
    w.request(request(&doc, view, &f));
    let d = w.wait(Duration::from_secs(20)).expect("again");
    assert_eq!(d.stats.drawn, 0);
}
