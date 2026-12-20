//! Timing of long and heavy timelines (ignored tests, run by hand).

use super::*;
use crate::layer::LayerKind;

fn sec(s: f64) -> Time {
    Time::from_seconds(s)
}

/// A document with `n` layers, each with a position track (curved when `curved`) and an opacity
/// track of `keys` keys spread over `minutes` minutes.
pub(super) fn long_timeline(n: usize, keys: usize, minutes: f64, curved: bool) -> Document {
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut data = AnimData::default();
    let length = minutes * 60.0;
    for i in 0..n {
        let id = doc
            .add_layer(None, format!("l{i}"), LayerKind::Pixel)
            .unwrap();
        data.set_xf_base(id, XfParts::default());
        for p in [Prop::Position, Prop::Opacity] {
            let tr = data.track_mut(id, p).unwrap();
            for k in 0..keys {
                let t = sec(length * k as f64 / keys as f64);
                let v = if p == Prop::Position {
                    [(k % 7) as f64 * 100.0, 500.0 + (i % 50) as f64, 0.0, 0.0]
                } else {
                    [(k % 2) as f64, 0.0, 0.0, 0.0]
                };
                let mut key = Key::new(t, v);
                NamedEase::EasyEase.apply(&mut key);
                if curved && p == Prop::Position {
                    key.tan_out = [40.0, 30.0];
                    key.tan_in = [-40.0, -30.0];
                }
                tr.put(key, false);
            }
        }
    }
    doc.set_anim(Arc::new(data));
    doc
}

/// Long and heavy timelines: pose cost with 1000 layers and 100 000 keys, scrubbing, key list
/// queries and the cost of one key edit:
/// `cargo test --release -p nvp-core pose_cost_long -- --ignored --nocapture`.
#[test]
#[ignore = "timing, run by hand"]
fn pose_cost_long_timelines() {
    for curved in [false, true] {
        let mut doc = long_timeline(1000, 50, 3.0, curved);
        let data = doc.anim_arc();
        let mut report = PoseReport::default();
        pose_into(&mut doc, sec(0.1), &mut report);
        let frames = 400;
        let fps = doc.anim().setup.fps;
        let t0 = std::time::Instant::now();
        let mut worst = 0.0f64;
        for f in 0..frames {
            let t1 = std::time::Instant::now();
            pose_into(&mut doc, fps.frame_time(f), &mut report);
            worst = worst.max(t1.elapsed().as_secs_f64());
        }
        let play = t0.elapsed().as_secs_f64() / frames as f64;
        let t0 = std::time::Instant::now();
        let mut s = 12345u64;
        for _ in 0..frames {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let t = sec((s >> 33) as f64 / (1u64 << 31) as f64 * 180.0);
            pose_into(&mut doc, t, &mut report);
        }
        let scrub = t0.elapsed().as_secs_f64() / frames as f64;
        let t0 = std::time::Instant::now();
        let times = data.key_times(None);
        let keytimes = t0.elapsed().as_secs_f64();
        let t0 = std::time::Instant::now();
        let copy = (*data).clone();
        let clone = t0.elapsed().as_secs_f64();
        let id = data.tracks().next().unwrap().layer;
        let mut edited = data.clone();
        let t0 = std::time::Instant::now();
        {
            let d = Arc::make_mut(&mut edited);
            let tr = d.track_mut(id, Prop::Opacity).unwrap();
            tr.put(Key::new(sec(1.234), [0.5, 0.0, 0.0, 0.0]), false);
        }
        let edit = t0.elapsed().as_secs_f64();
        eprintln!(
            "long timeline curved={curved}: {} keys, pose play mean {:.3} ms worst {:.3} ms, scrub mean {:.3} ms, key_times {:.3} ms ({}), AnimData clone {:.3} ms ({} tracks), one key edit {:.3} ms",
            data.key_count(),
            play * 1000.0,
            worst * 1000.0,
            scrub * 1000.0,
            keytimes * 1000.0,
            times.len(),
            clone * 1000.0,
            copy.track_count(),
            edit * 1000.0
        );
        eprintln!(
            "  a key is {} bytes: an undo step that edits a track of 50 keys holds {} KB, of 10000 keys {} KB",
            std::mem::size_of::<Key>(),
            50 * std::mem::size_of::<Key>() / 1024,
            10_000 * std::mem::size_of::<Key>() / 1024
        );
    }
}
