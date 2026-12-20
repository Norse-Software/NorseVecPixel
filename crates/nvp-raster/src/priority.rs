//! Lower scheduling priority for background threads, so work the person is not waiting for
//! (sharp redraws, file previews, size estimates) gives way to the interface thread and to
//! other programs.
//!
//! On Linux the nice value is a property of each THREAD, and a thread starts with the nice value
//! of the thread that made it. So a background worker lowers itself once when it starts, and
//! every helper thread it starts later (the row bands of `par`, an isolated reader process it
//! runs) is lowered too, while the same helpers started from the interface thread keep normal
//! priority.
//!
//! The workspace forbids `unsafe` and the standard library has no call for the nice value, so the
//! thread asks the system's `renice` program (util-linux, busybox) to change its own thread id,
//! which it reads from `/proc/thread-self/stat`. This costs one short process start (about a
//! millisecond) per worker, once. Without `renice` or `/proc` nothing changes and the worker runs
//! at normal priority, as before. Raising the nice value needs no special rights.

/// How many steps lower than the thread that starts it a background worker runs (nice 0 -> 10).
/// A nice difference of 10 gives the normal thread about ten times the processor time when both
/// want it; with nothing else running the worker still gets a whole core.
pub const BACKGROUND_NICE_STEP: i32 = 10;

/// The highest nice value Linux has.
const NICE_MAX: i32 = 19;

/// Lowers the priority of the calling thread by [`BACKGROUND_NICE_STEP`] (and of every thread
/// or process it starts afterwards). Returns the thread's new nice value, or `None` when the
/// system did not allow it or has no way to (then the thread keeps its priority). Setting the
/// environment variable `NORSEVECPIXEL_BACKGROUND_PRIORITY=normal` turns this off.
pub fn lower_this_thread() -> Option<i32> {
    if std::env::var("NORSEVECPIXEL_BACKGROUND_PRIORITY").is_ok_and(|v| v == "normal") {
        return None;
    }
    let (tid, before) = this_thread()?;
    let target = (before + BACKGROUND_NICE_STEP).min(NICE_MAX);
    if target <= before {
        return Some(before);
    }
    let status = std::process::Command::new("renice")
        // With POSIXLY_CORRECT set, util-linux reads `-n` as a step instead of a value.
        .env_remove("POSIXLY_CORRECT")
        .args(["-n", &target.to_string(), "-p", &tid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    let (_, after) = this_thread()?;
    (after > before).then_some(after)
}

/// The nice value of the calling thread, when the system tells it.
pub fn this_thread_nice() -> Option<i32> {
    this_thread().map(|(_, nice)| nice)
}

/// The calling thread's id and nice value from `/proc/thread-self/stat`.
fn this_thread() -> Option<(u32, i32)> {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
    parse_stat(&stat)
}

/// Thread id and nice value out of a `/proc/<pid>/task/<tid>/stat` line. The name in brackets
/// may hold spaces and brackets itself, so the fields are counted after its LAST `)`.
fn parse_stat(stat: &str) -> Option<(u32, i32)> {
    let tid = stat.split_whitespace().next()?.parse().ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    // After the name: state (field 3) ... priority (18), nice (19).
    let nice = rest.split_whitespace().nth(16)?.parse().ok()?;
    Some((tid, nice))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stat_line_is_read_after_the_last_bracket() {
        let line = "4242 (a (b) c) S 1 2 3 0 -1 4194560 10 0 0 0 5 6 0 0 30 10 1 0 100 0 0";
        assert_eq!(parse_stat(line), Some((4242, 10)));
        assert_eq!(parse_stat("garbage"), None);
        assert_eq!(parse_stat(""), None);
        assert_eq!(parse_stat("12 (x) S 1"), None);
    }

    #[test]
    fn a_background_thread_runs_lower_and_its_helpers_follow_it() {
        let Some(main) = this_thread_nice() else {
            return; // no /proc: nothing to check
        };
        let (worker, helper) = std::thread::spawn(|| {
            let lowered = lower_this_thread();
            let helper = std::thread::spawn(this_thread_nice).join().ok().flatten();
            (lowered, helper)
        })
        .join()
        .unwrap_or((None, None));
        if main >= NICE_MAX {
            return; // already as low as it goes
        }
        let has_renice = std::process::Command::new("renice")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let Some(worker) = worker else {
            // Without renice the thread stays as it was (the documented fallback).
            assert!(
                !has_renice,
                "renice is installed but the worker was not lowered"
            );
            return;
        };
        assert_eq!(worker, (main + BACKGROUND_NICE_STEP).min(NICE_MAX));
        assert_eq!(
            helper,
            Some(worker),
            "threads started by the worker inherit it"
        );
        // The thread that asked is untouched.
        assert_eq!(this_thread_nice(), Some(main));
    }
}
