//! The frame pipeline: one source thread makes frames in order, worker threads convert them
//! (colour conversion, intra-frame encoding, quantising, compressing) in parallel, and the
//! calling thread hands the results to the (serial) encoder or muxer in frame order.
//!
//! Nothing is allocated per frame here: a fixed set of frame buffers and of result buffers goes
//! round (`pool` of each), so the source fills a buffer a worker has just given back and the
//! consumer returns each result buffer after use. The source runs ahead of the encoder by at
//! most the pool size, which bounds memory. Every wait has a short time-out and looks at the
//! stop flag, so an error or a cancel anywhere ends all threads without a deadlock.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::error::{VideoError, VideoResult};
use crate::{Frame, FrameSource};

const TICK: Duration = Duration::from_millis(20);

/// Worker threads for `jobs` (0 = all cores but one, at least one).
pub fn resolve_jobs(jobs: usize) -> usize {
    if jobs > 0 {
        return jobs;
    }
    std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .saturating_sub(1)
        .max(1)
}

pub fn is_cancelled(c: &Option<Arc<AtomicBool>>) -> bool {
    c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
}

/// Waits for a message, giving up when `stop` is set. `None` = stopped or closed.
fn wait<T>(rx: &Receiver<T>, stop: &AtomicBool) -> Option<T> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        match rx.recv_timeout(TICK) {
            Ok(v) => return Some(v),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn give<T>(tx: &SyncSender<T>, v: T) {
    // The pools are as large as the number of buffers, so this never blocks.
    let _ = tx.try_send(v);
}

type Done<T> = (u64, VideoResult<T>);

/// Runs `count` frames through `source` -> `convert` (on `jobs` threads) -> `consume` (here, in
/// order). `T` is the reusable result of a conversion; `convert` fills it, `consume` uses it.
#[allow(clippy::too_many_arguments)]
pub fn run<T, C, U>(
    count: u64,
    jobs: usize,
    cancel: &Option<Arc<AtomicBool>>,
    source: &mut dyn FrameSource,
    (width, height, linear): (u32, u32, bool),
    convert: C,
    mut consume: U,
) -> VideoResult<()>
where
    T: Send + Default,
    C: Fn(u64, &Frame, &mut T) -> VideoResult<()> + Sync,
    U: FnMut(u64, &mut T) -> VideoResult<()>,
{
    if count == 0 {
        return Ok(());
    }
    let jobs = resolve_jobs(jobs).min(count as usize).max(1);
    let buffers = jobs + 2 + source.lookahead();
    let stop = AtomicBool::new(false);
    let (free_frames_tx, free_frames_rx) = sync_channel::<Frame>(buffers);
    for _ in 0..buffers {
        give(&free_frames_tx, Frame::new(width, height, linear));
    }
    let (free_out_tx, free_out_rx) = sync_channel::<T>(buffers);
    for _ in 0..buffers {
        give(&free_out_tx, T::default());
    }
    let free_out_rx = Mutex::new(free_out_rx);
    let (work_tx, work_rx) = sync_channel::<(u64, Frame)>(buffers);
    let work_rx = Mutex::new(work_rx);
    let (done_tx, done_rx) = sync_channel::<Done<T>>(buffers * 2);
    let failed: Mutex<Option<VideoError>> = Mutex::new(None);
    let fail = |e: VideoError| {
        if let Ok(mut f) = failed.lock() {
            f.get_or_insert(e);
        }
        stop.store(true, Ordering::Relaxed);
    };
    std::thread::scope(|sc| {
        // The source, in order.
        {
            let (stop, fail, free_frames_rx) = (&stop, &fail, free_frames_rx);
            sc.spawn(move || {
                for i in 0..count {
                    if is_cancelled(cancel) {
                        fail(VideoError::Cancelled);
                        return;
                    }
                    let Some(mut f) = wait(&free_frames_rx, stop) else {
                        return;
                    };
                    if let Err(message) = source.render(i, &mut f) {
                        fail(VideoError::Frame { frame: i, message });
                        return;
                    }
                    if f.width != width
                        || f.height != height
                        || f.rgba.len() != width as usize * height as usize * 4
                    {
                        fail(VideoError::SizeMismatch {
                            frame: i,
                            got_w: f.width,
                            got_h: f.height,
                            want_w: width,
                            want_h: height,
                        });
                        return;
                    }
                    if work_tx.send((i, f)).is_err() {
                        return;
                    }
                }
            });
        }
        // The converters.
        for _ in 0..jobs {
            let (stop, work_rx, free_out_rx, free_frames_tx, done_tx, convert) = (
                &stop,
                &work_rx,
                &free_out_rx,
                free_frames_tx.clone(),
                done_tx.clone(),
                &convert,
            );
            sc.spawn(move || {
                loop {
                    // The result buffer first, then the frame: frames leave the queue in order
                    // only to workers that can finish them, so the consumer never waits for a
                    // frame stuck behind results it cannot take yet.
                    let out = {
                        let Ok(rx) = free_out_rx.lock() else { return };
                        wait(&rx, stop)
                    };
                    let Some(mut out) = out else { return };
                    let job = {
                        let Ok(rx) = work_rx.lock() else { return };
                        wait(&rx, stop)
                    };
                    let Some((i, frame)) = job else { return };
                    let r = convert(i, &frame, &mut out);
                    give(&free_frames_tx, frame);
                    if done_tx.send((i, r.map(|()| out))).is_err() {
                        return;
                    }
                }
            });
        }
        drop(done_tx);
        drop(free_frames_tx);
        // The consumer, in frame order.
        let mut next = 0u64;
        let mut waiting: BTreeMap<u64, T> = BTreeMap::new();
        while next < count {
            if is_cancelled(cancel) {
                fail(VideoError::Cancelled);
                break;
            }
            let Some((i, r)) = wait(&done_rx, &stop) else {
                break;
            };
            match r {
                Ok(t) => {
                    waiting.insert(i, t);
                }
                Err(e) => {
                    fail(e);
                    break;
                }
            }
            while let Some(mut t) = waiting.remove(&next) {
                if let Err(e) = consume(next, &mut t) {
                    fail(e);
                    break;
                }
                give(&free_out_tx, t);
                next += 1;
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        let first = failed.lock().ok().and_then(|mut f| f.take());
        match first {
            Some(e) => Err(e),
            None if next < count => Err(if is_cancelled(cancel) {
                VideoError::Cancelled
            } else {
                VideoError::Encoder("frame production stopped early".into())
            }),
            None => Ok(()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Counter {
        fail_at: Option<u64>,
    }

    impl FrameSource for Counter {
        fn render(&mut self, i: u64, out: &mut Frame) -> Result<(), String> {
            if Some(i) == self.fail_at {
                return Err("boom".into());
            }
            out.rgba[0] = i as u8;
            Ok(())
        }
    }

    #[test]
    fn delivers_in_order_with_a_fixed_set_of_buffers() {
        let mut seen = Vec::new();
        let mut src = Counter { fail_at: None };
        let ptrs = Mutex::new(std::collections::HashSet::new());
        run(
            300,
            4,
            &None,
            &mut src,
            (8, 8, false),
            |i, f: &Frame, out: &mut Vec<u8>| {
                if let Ok(mut p) = ptrs.lock() {
                    p.insert(f.rgba.as_ptr() as usize);
                }
                out.clear();
                out.push(f.rgba[0]);
                out.push(i as u8);
                Ok(())
            },
            |i, v| {
                assert_eq!(v[0], i as u8);
                seen.push(i);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen, (0..300).collect::<Vec<_>>());
        assert!(
            ptrs.lock().unwrap().len() <= 4 + 2,
            "frame buffers are reused"
        );
    }

    #[test]
    fn errors_and_cancels_stop_every_thread() {
        let mut src = Counter { fail_at: Some(7) };
        let r = run(
            100,
            2,
            &None,
            &mut src,
            (4, 4, false),
            |_, _, _: &mut u8| Ok(()),
            |_, _| Ok(()),
        );
        assert!(matches!(r, Err(VideoError::Frame { frame: 7, .. })));
        let mut src = Counter { fail_at: None };
        let r = run(
            100,
            3,
            &None,
            &mut src,
            (4, 4, false),
            |i, _, _: &mut u8| {
                if i == 50 {
                    Err(VideoError::Invalid("x".into()))
                } else {
                    Ok(())
                }
            },
            |_, _| Ok(()),
        );
        assert!(matches!(r, Err(VideoError::Invalid(_))));
        let c = Some(Arc::new(AtomicBool::new(false)));
        let c2 = c.clone();
        let mut src = Counter { fail_at: None };
        let r = run(
            10_000,
            2,
            &c,
            &mut src,
            (4, 4, false),
            |_, _, _: &mut u8| Ok(()),
            |i, _| {
                if let (3, Some(c)) = (i, &c2) {
                    c.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
        );
        assert!(matches!(r, Err(VideoError::Cancelled)));
    }
}
