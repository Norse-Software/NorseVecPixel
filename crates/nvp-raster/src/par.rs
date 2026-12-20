//! Row bands on several threads. Every pixel is a pure function of read-only input, so the
//! result is exactly the same as with one thread.

/// Pictures with fewer pixels than this are done on the calling thread.
const MIN_PARALLEL: usize = 65_536;

/// The number of threads asked for with `set_threads` (0 = as many as the computer has).
static WANTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Sets how many threads the CPU pixel work may use: 0 = automatic ([`default_threads`]: all
/// cores but two), 1 = none besides the caller, any other number exactly that many.
/// Without a call, the environment variable `NVP_THREADS` decides (also 0 = automatic).
pub fn set_threads(n: usize) {
    WANTED.store(n.saturating_add(1), std::sync::atomic::Ordering::Relaxed);
}

fn wanted() -> usize {
    match WANTED.load(std::sync::atomic::Ordering::Relaxed) {
        0 => std::env::var("NVP_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        n => n - 1,
    }
}

/// The cores of this computer.
fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// The automatic thread count for `cores` cores: two are left for the interface thread and the
/// rest of the desktop, never fewer than one thread.
pub fn default_for(cores: usize) -> usize {
    cores.saturating_sub(2).max(1)
}

/// How many threads the pixel work uses when nobody asked for a number: [`default_for`] the
/// cores of this computer.
pub fn default_threads() -> usize {
    default_for(cores())
}

/// The number of threads the pixel work uses now (the setting, or the automatic count).
pub fn threads() -> usize {
    match wanted() {
        0 => default_threads(),
        n => n,
    }
    .clamp(1, 64)
}

/// How many threads to use for `rows` rows holding `len` items, when fewer than `min_len`
/// items are not worth the threads.
fn threads_for(rows: usize, len: usize, min_len: usize) -> usize {
    if len < min_len {
        return 1;
    }
    threads().min(rows.max(1))
}

/// Runs `f(index of the first pixel, pixels)` over bands of whole rows, one thread each.
pub(crate) fn par_chunks<T: Send>(buf: &mut [T], width: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    par_chunks_min(buf, width, MIN_PARALLEL, f);
}

/// Like `par_chunks`, with the size below which the calling thread does everything.
pub(crate) fn par_chunks_min<T: Send>(
    buf: &mut [T],
    width: usize,
    min_len: usize,
    f: impl Fn(usize, &mut [T]) + Sync,
) {
    let rows = buf.len() / width.max(1);
    let threads = threads_for(rows, buf.len(), min_len);
    if threads <= 1 {
        f(0, buf);
        return;
    }
    // Several bands per thread, so a band that is slower (a busy part of the picture) does not
    // leave the other cores waiting; bands are handed out from a shared counter.
    let band_rows = rows.div_ceil(threads * 4).max(1);
    let band = band_rows * width;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bands: Vec<std::sync::Mutex<Option<&mut [T]>>> = buf
        .chunks_mut(band)
        .map(|c| std::sync::Mutex::new(Some(c)))
        .collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(slot) = bands.get(n) else { break };
                    let taken = slot.lock().ok().and_then(|mut g| g.take());
                    if let Some(chunk) = taken {
                        f(n * band, chunk);
                    }
                }
            });
        }
    });
}

/// A new `w` x `h` picture where pixel (x, y) is `f(x, y)`.
pub(crate) fn par_map<T: Send + Default + Clone>(
    w: usize,
    h: usize,
    f: impl Fn(usize, usize) -> T + Sync,
) -> Vec<T> {
    let mut out = vec![T::default(); w * h];
    par_chunks(&mut out, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            *o = f(i % w, i / w);
        }
    });
    out
}

/// `f(0)`, `f(1)`, ... `f(n - 1)`, spread over the threads, in order. For jobs that are big
/// each (a whole column of a picture), so even a few of them are worth threads.
pub(crate) fn par_lines<T: Send + Default + Clone>(
    n: usize,
    f: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let mut out = vec![T::default(); n];
    par_chunks_min(&mut out, 1, 2, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            *o = f(first + j);
        }
    });
    out
}

/// `f(0)`, `f(1)`, ... `f(n - 1)` on several threads, in order. For a handful of independent
/// jobs of any size (no `Default` or `Clone` needed for the results); jobs are handed out from a
/// counter, so a slow one does not hold up the rest. One job, or one thread, runs on the caller.
pub fn par_collect<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = threads_for(n, n, 2);
    if threads <= 1 {
        return (0..n).map(f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<T>>> =
        (0..n).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let v = f(i);
                    if let Ok(mut g) = slots[i].lock() {
                        *g = Some(v);
                    }
                }
            });
        }
    });
    slots
        .into_iter()
        .filter_map(|m| m.into_inner().ok().flatten())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_automatic_count_leaves_two_cores_free_and_never_drops_below_one() {
        assert_eq!(default_for(16), 14);
        assert_eq!(default_for(8), 6);
        assert_eq!(default_for(4), 2);
        assert_eq!(default_for(3), 1);
        assert_eq!(default_for(2), 1);
        assert_eq!(default_for(1), 1);
        assert_eq!(default_for(0), 1);
        assert!(default_threads() >= 1);
        assert!(default_threads() <= cores());
    }
}
