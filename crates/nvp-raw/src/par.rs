//! Row-band multithreading for the develop pipeline (std scoped threads, no dependencies).
//!
//! Every output pixel is a pure function of read-only input, so results do not depend on the
//! number of threads.

use std::sync::atomic::{AtomicUsize, Ordering};

static THREADS: AtomicUsize = AtomicUsize::new(0);

/// Below this many items the calling thread does everything.
const MIN_ITEMS: usize = 1 << 16;

/// Sets how many threads the develop pipeline may use (0 = automatic: all cores but two, at
/// least one; the same rule as the program's other pixel work).
pub fn set_threads(n: usize) {
    THREADS.store(n, Ordering::Relaxed);
}

fn threads() -> usize {
    match THREADS.load(Ordering::Relaxed) {
        0 => automatic(std::thread::available_parallelism().map_or(1, |n| n.get())),
        n => n,
    }
}

/// Two cores are left for the interface thread and the desktop, never fewer than one thread.
fn automatic(cores: usize) -> usize {
    cores.saturating_sub(2).max(1)
}

/// Runs `f(row index, row)` over all rows of `buf` (rows of `row_len` items) on several threads.
pub fn rows<T: Send>(buf: &mut [T], row_len: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if row_len == 0 || buf.is_empty() {
        return;
    }
    let n_rows = buf.len() / row_len;
    let t = threads().min(n_rows.max(1));
    if t <= 1 || buf.len() < MIN_ITEMS {
        for (y, row) in buf.chunks_mut(row_len).enumerate() {
            f(y, row);
        }
        return;
    }
    // Bands of whole rows handed out from a counter (four bands per thread).
    let band_rows = n_rows.div_ceil(t * 4).max(1);
    let bands: Vec<(usize, &mut [T])> = buf
        .chunks_mut(band_rows * row_len)
        .enumerate()
        .map(|(i, b)| (i * band_rows, b))
        .collect();
    let next = AtomicUsize::new(0);
    type Slot<'a, T> = std::sync::Mutex<Option<(usize, &'a mut [T])>>;
    let bands: Vec<Slot<T>> = bands
        .into_iter()
        .map(|b| std::sync::Mutex::new(Some(b)))
        .collect();
    std::thread::scope(|s| {
        for _ in 0..t {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(slot) = bands.get(i) else { break };
                    let taken = slot.lock().ok().and_then(|mut g| g.take());
                    if let Some((y0, band)) = taken {
                        for (k, row) in band.chunks_mut(row_len).enumerate() {
                            f(y0 + k, row);
                        }
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_automatic_count_leaves_two_cores_free() {
        assert_eq!(super::automatic(16), 14);
        assert_eq!(super::automatic(2), 1);
        assert_eq!(super::automatic(1), 1);
    }
}
