//! Running risky work in a CHILD PROCESS with limits, so that what no thread guard can stop (an
//! out-of-memory kill, an abort, an endless loop) ends the child only and comes back to the caller
//! as an ordinary error.
//!
//! The parent starts the child, watches it every [`POLL`] and kills it when
//! * it runs longer than [`Limits::time`] (wall clock), or
//! * its resident memory (`VmRSS` in `/proc/<pid>/status`) grows above [`Limits::memory`].
//!
//! When `prlimit` (util-linux) is found the child is also started through it with `--core=0` (an
//! abort writes no core file) and `--cpu=<time + 30 s>` (a child whose parent died stops by
//! itself). An address-space limit (`RLIMIT_AS`) is NOT used on purpose: a Rust program with many
//! threads reserves far more address space than it uses (stacks, malloc arenas), so a limit that
//! is safe for real files would not stop anything the RSS check does not stop already. No `libc`,
//! no `unsafe`: only `std::process` and `/proc`.
//!
//! The child's stdout is discarded and its stderr goes to a file (read back bounded), so a chatty
//! child can never block on a full pipe. The environment is cleared except for a few harmless
//! variables: no display, no session bus, no desktop variables reach it.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How often the parent looks at the child.
pub const POLL: Duration = Duration::from_millis(20);

/// Environment variables passed on to the child (everything else is cleared).
const KEEP_ENV: &[&str] = &[
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "NVP_THREADS",
    "XDG_CACHE_HOME",
];

/// The limits of one child run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Wall-clock time before the child is killed.
    pub time: Duration,
    /// Resident memory (bytes) above which the child is killed.
    pub memory: u64,
}

impl Limits {
    /// 60 seconds and half of the machine's memory, at least 2 GB and at most 12 GB.
    pub fn standard() -> Limits {
        let half = total_memory().map_or(4 << 30, |m| m / 2);
        Limits {
            time: Duration::from_secs(60),
            memory: half.clamp(2 << 30, 12 << 30),
        }
    }
}

/// Why a child run did not end normally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// It ran longer than the time limit and was killed.
    Time(Duration),
    /// It used more memory than allowed (killed by us, by the system, or an allocation failed).
    Memory(u64),
    /// It died some other way: a signal, or an exit code the caller did not expect.
    Crashed(String),
    /// It could not be started at all.
    NotStarted(String),
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stopped::Time(t) => write!(
                f,
                "the reader was stopped: it ran out of time ({} s)",
                t.as_secs()
            ),
            Stopped::Memory(m) => write!(
                f,
                "the reader was stopped: it ran out of memory (limit {} MB)",
                m >> 20
            ),
            Stopped::Crashed(why) => write!(f, "the reader was stopped: it crashed ({why})"),
            Stopped::NotStarted(why) => write!(f, "the reader could not be started ({why})"),
        }
    }
}

/// How a child run ended when it was not stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    /// The exit code (the child ended by itself).
    pub code: i32,
    /// The highest resident memory seen, in bytes.
    pub peak: u64,
    /// How long it ran.
    pub took: Duration,
    /// The end of what it wrote to stderr (at most 4 KB).
    pub stderr: String,
}

/// Total memory of the machine in bytes (`MemTotal` of `/proc/meminfo`).
pub fn total_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    kb_field(&text, "MemTotal:").map(|kb| kb * 1024)
}

/// The resident memory of process `pid` in bytes, `None` when it is gone.
pub fn resident(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    kb_field(&text, "VmRSS:").map(|kb| kb * 1024)
}

/// Reads a `Name:   1234 kB` line.
fn kb_field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with(name))?;
    line[name.len()..].split_whitespace().next()?.parse().ok()
}

/// `prlimit` on the search path, found once.
fn prlimit() -> Option<&'static Path> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let path = std::env::var_os("PATH")?;
            std::env::split_paths(&path)
                .map(|d| d.join("prlimit"))
                .find(|p| p.is_file())
        })
        .as_deref()
}

/// The command that starts `exe args` with the limits that the system can enforce for us.
fn command(exe: &Path, args: &[String], limits: Limits) -> Command {
    let mut cmd = match prlimit() {
        Some(p) => {
            let mut c = Command::new(p);
            let cpu = limits.time.as_secs() + 30;
            c.arg("--core=0")
                .arg(format!("--cpu={cpu}"))
                .arg("--")
                .arg(exe);
            c
        }
        None => Command::new(exe),
    };
    cmd.args(args);
    cmd.env_clear();
    for k in KEEP_ENV {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd
}

/// The last `max` bytes of a file as text (lossy). Only those bytes are read, so a child that
/// wrote gigabytes to its stderr costs the parent no more than `max` bytes of memory.
fn tail(path: &Path, max: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let from = len.saturating_sub(max as u64);
    if f.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::with_capacity(max.min(len as usize));
    let _ = f.take(max as u64).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// Runs `exe args` as a child with `limits` and waits for it. `scratch` is a private folder for
/// the child's stderr. A child that ends by itself is `Ok` with its exit code; one that was killed,
/// died of a signal or failed to allocate is `Err` with the reason.
pub fn run(
    exe: &Path,
    args: &[String],
    limits: Limits,
    scratch: &Path,
) -> Result<Finished, Stopped> {
    let err_path = scratch.join("stderr.txt");
    let err_file =
        std::fs::File::create(&err_path).map_err(|e| Stopped::NotStarted(e.to_string()))?;
    let start = Instant::now();
    let mut child = command(exe, args, limits)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .map_err(|e| Stopped::NotStarted(format!("{}: {e}", exe.display())))?;
    let pid = child.id();
    let mut peak = 0u64;
    let status: ExitStatus = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Stopped::Crashed(e.to_string()));
            }
        }
        if let Some(rss) = resident(pid) {
            peak = peak.max(rss);
            if rss > limits.memory {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Stopped::Memory(limits.memory));
            }
        }
        if start.elapsed() > limits.time {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Stopped::Time(limits.time));
        }
        std::thread::sleep(POLL);
    };
    let stderr = tail(&err_path, 4096);
    classify(status, stderr, peak, start.elapsed(), limits)
}

/// Sorts an ended child into finished / stopped.
fn classify(
    status: ExitStatus,
    stderr: String,
    peak: u64,
    took: Duration,
    limits: Limits,
) -> Result<Finished, Stopped> {
    use std::os::unix::process::ExitStatusExt;
    let out_of_memory = stderr.contains("memory allocation of") || stderr.contains("out of memory");
    if let Some(code) = status.code() {
        // Rust aborts on a failed allocation with SIGABRT, but `prlimit` or a shell in between
        // may turn a signal into 128 + n.
        if code > 128 && out_of_memory {
            return Err(Stopped::Memory(limits.memory));
        }
        return Ok(Finished {
            code,
            peak,
            took,
            stderr,
        });
    }
    let sig = status.signal().unwrap_or(0);
    if out_of_memory || sig == 9 {
        // SIGKILL that we did not send: the system's out-of-memory killer.
        return Err(Stopped::Memory(limits.memory));
    }
    if sig == 24 {
        return Err(Stopped::Time(limits.time));
    }
    let name = match sig {
        6 => "abort".to_string(),
        11 => "segmentation fault".to_string(),
        4 => "illegal instruction".to_string(),
        7 => "bus error".to_string(),
        n => format!("signal {n}"),
    };
    let last = stderr.lines().last().unwrap_or("").trim();
    Err(Stopped::Crashed(if last.is_empty() {
        name
    } else {
        format!("{name}: {}", last.chars().take(200).collect::<String>())
    }))
}

/// A private folder for one child run (mode 0700 in the temporary folder), removed when dropped.
pub struct Scratch {
    path: PathBuf,
}

impl Scratch {
    /// Makes a new folder `<tmp>/<prefix>-<pid>-<n>`.
    pub fn new(prefix: &str) -> std::io::Result<Scratch> {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        for _ in 0..100 {
            let n = N.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("{prefix}-{}-{n}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Scratch { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::other("no free scratch folder name"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, limits: Limits) -> Result<Finished, Stopped> {
        let s = Scratch::new("nvp-guard-child-test").unwrap();
        run(
            Path::new("/bin/sh"),
            &["-c".to_string(), script.to_string()],
            limits,
            s.path(),
        )
    }

    fn quick() -> Limits {
        Limits {
            time: Duration::from_millis(600),
            memory: 1 << 30,
        }
    }

    #[test]
    fn the_tail_of_a_huge_stderr_reads_only_its_end() {
        let s = Scratch::new("nvp-guard-tail-test").unwrap();
        let p = s.path().join("stderr.txt");
        // A sparse 256 MB file (no disk used) with a last line: only the end is read.
        let f = std::fs::File::create(&p).unwrap();
        f.set_len(256 << 20).unwrap();
        drop(f);
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            f.write_all(b"\nthe last words").unwrap();
        }
        let t = tail(&p, 64);
        assert!(t.ends_with("the last words"), "{t:?}");
        assert!(t.len() <= 64 * 3, "{}", t.len());
        assert_eq!(tail(&s.path().join("missing"), 64), "");
        std::fs::write(&p, "short").unwrap();
        assert_eq!(tail(&p, 4096), "short");
    }

    #[test]
    fn a_child_that_ends_gives_its_code_and_stderr() {
        let f = sh("echo hello >&2; exit 3", quick()).unwrap();
        assert_eq!(f.code, 3);
        assert_eq!(f.stderr, "hello");
    }

    #[test]
    fn an_endless_child_is_killed_at_the_time_limit() {
        let t = Instant::now();
        let r = sh("while :; do :; done", quick());
        assert_eq!(r, Err(Stopped::Time(Duration::from_millis(600))));
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(r.unwrap_err().to_string().contains("out of time"));
    }

    #[test]
    fn an_aborting_child_is_reported_as_a_crash() {
        let r = sh("echo 'it broke' >&2; kill -ABRT $$", quick()).unwrap_err();
        match r {
            Stopped::Crashed(why) => assert!(why.contains("abort") && why.contains("it broke")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failed_allocation_counts_as_out_of_memory() {
        let r = sh(
            "echo 'memory allocation of 99999999999 bytes failed' >&2; kill -ABRT $$",
            quick(),
        );
        assert_eq!(r, Err(Stopped::Memory(1 << 30)));
    }

    #[test]
    fn a_child_that_grows_too_big_is_killed() {
        // The shell doubles a string in its own memory until the 64 MB limit stops it (it would
        // reach 1 GB after 30 rounds and then end by itself, so without the check this fails).
        let limits = Limits {
            time: Duration::from_secs(30),
            memory: 64 << 20,
        };
        let r = sh(
            "x=aaaaaaaa; i=0; while [ $i -lt 27 ]; do x=\"$x$x\"; i=$((i+1)); done; exit 0",
            limits,
        );
        assert_eq!(r, Err(Stopped::Memory(64 << 20)));
    }

    #[test]
    fn the_environment_does_not_reach_the_child() {
        // A variable of this process that is not on the keep list is not passed on.
        let f = sh(
            "test -z \"$WAYLAND_DISPLAY$DISPLAY$DBUS_SESSION_BUS_ADDRESS\" || exit 9",
            quick(),
        )
        .unwrap();
        assert_eq!(f.code, 0);
    }

    #[test]
    fn a_missing_program_is_not_started() {
        let s = Scratch::new("nvp-guard-child-test").unwrap();
        let r = run(Path::new("/no/such/program"), &[], quick(), s.path());
        // With prlimit in between, prlimit starts and then fails to exec (exit code 1 or so).
        match r {
            Err(Stopped::NotStarted(_)) => {}
            Ok(f) => assert_ne!(f.code, 0),
            Err(e) => panic!("{e:?}"),
        }
    }

    #[test]
    fn meminfo_fields_are_read() {
        assert_eq!(
            kb_field("MemTotal:       32000 kB\nVmRSS:  12 kB\n", "VmRSS:"),
            Some(12)
        );
        assert_eq!(kb_field("nothing", "VmRSS:"), None);
        let l = Limits::standard();
        assert!(l.memory >= 2 << 30 && l.memory <= 12 << 30);
    }

    #[test]
    fn a_scratch_folder_is_private_and_goes_away() {
        use std::os::unix::fs::PermissionsExt;
        let p = {
            let s = Scratch::new("nvp-guard-child-test").unwrap();
            let mode = std::fs::metadata(s.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            s.path().to_path_buf()
        };
        assert!(!p.exists());
    }
}
