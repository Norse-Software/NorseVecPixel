//! The crash journal across processes: a child process dies inside a guarded call in a way
//! `catch_unwind` cannot see (an abort, a stack overflow), and the next start finds the call with its
//! note. Adapted from the original library's `tests/crash_journal.rs`.

#![allow(clippy::unwrap_used)]

use nvp_guard::{Call, GuardBuilder, Redactor};
use std::path::Path;
use std::process::{Command, Stdio};

const CHILD: &str = "NVP_GUARD_CRASH_CHILD";
const HOW: &str = "NVP_GUARD_CRASH_HOW";
const TEST: &str = "a_call_that_kills_the_process_is_found_at_the_next_start";

fn guard(dir: &Path) -> nvp_guard::Guard {
    GuardBuilder::new("crashtest")
        .state_dir(dir)
        .redactor(Redactor::none())
        .start()
}

#[inline(never)]
#[allow(unconditional_recursion)]
fn forever(n: u64) -> u64 {
    let pad = std::hint::black_box([n as u8; 256]);
    forever(n + 1) + u64::from(std::hint::black_box(pad)[0])
}

fn run_child(dir: &Path, how: &str) {
    let exe = std::env::current_exe().unwrap();
    let args = ["--exact", TEST, "--test-threads=1"];
    // `ulimit -c 0` keeps the crash from writing a core dump.
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg("ulimit -c 0 2>/dev/null; exec \"$0\" \"$@\"")
        .arg(&exe)
        .args(args)
        .env(CHILD, dir)
        .env(HOW, how)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "the child must have died ({how})");
}

#[test]
fn a_call_that_kills_the_process_is_found_at_the_next_start() {
    if let Some(dir) = std::env::var_os(CHILD) {
        let g = guard(Path::new(&dir));
        let file = Path::new(&dir).join("deep.svg");
        let _ = std::fs::write(&file, b"<svg/>");
        // The export features are journaled the same way as the readers.
        let feature = if std::env::var(HOW).as_deref() == Ok("overflow") {
            "export.png"
        } else {
            "import.svg"
        };
        let call = Call::file(feature, &file).stack(256 * 1024);
        let _ = g.run(&call, || {
            if std::env::var(HOW).as_deref() == Ok("overflow") {
                // A stack overflow is an abort with a signal: no unwinding, no catch.
                std::hint::black_box(forever(0));
            }
            std::process::abort();
        });
        unreachable!("the child dies inside the call");
    }

    for how in ["abort", "overflow"] {
        let dir =
            std::env::temp_dir().join(format!("nvp-guard-crash-{}-{how}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        run_child(&dir, how);
        assert_eq!(
            std::fs::read_dir(dir.join("journal")).unwrap().count(),
            2,
            "the journal and its note survived the crash ({how})"
        );
        let g = guard(&dir);
        let crashed = g.crashed();
        assert_eq!(crashed.len(), 1, "{how}: {crashed:?}");
        let feature = if how == "overflow" {
            "export.png"
        } else {
            "import.svg"
        };
        assert!(crashed[0].id.starts_with(&format!("{feature}:")));
        let file = dir.join("deep.svg");
        assert_eq!(crashed[0].note.as_deref(), Some(&*file.to_string_lossy()));
        assert_eq!(
            crashed[0].id,
            Call::file(feature, &file).key_text().unwrap()
        );
        // The program keeps the file in the lasting list; a new run still knows it.
        let mut list = nvp_guard::ProblemList::load(Some(&dir));
        assert!(list.add(&crashed[0].id, &file));
        assert_eq!(nvp_guard::ProblemList::load(Some(&dir)).items().len(), 1);
        assert_eq!(std::fs::read_dir(dir.join("journal")).unwrap().count(), 0);
        drop(g);
        // The run after that starts clean.
        assert!(guard(&dir).crashed().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
