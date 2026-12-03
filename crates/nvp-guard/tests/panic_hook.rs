//! The panic hook of the process-wide guard. Runs in its own test binary (its own process), because a
//! panic hook is process-wide. Adapted from the original library's `tests/panic_hook.rs`.

#![allow(clippy::unwrap_used)]

use nvp_guard::{Call, GuardBuilder, Level, Redactor, read_records};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn the_hook_writes_one_redacted_record_per_panic_and_calls_the_previous_hook() {
    let dir = std::env::temp_dir().join(format!("nvp-guard-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = Arc::clone(&calls);
    std::panic::set_hook(Box::new(move |_| {
        c2.fetch_add(1, Ordering::SeqCst);
    }));
    let g = GuardBuilder::new("hooktest")
        .version("1.2.3")
        .state_dir(&dir)
        .redactor(Redactor::new(
            Some("/home/exampleuser".into()),
            Some("exampleuser".into()),
            None,
        ))
        .start();
    let g = nvp_guard::set_global(g).unwrap();
    assert!(nvp_guard::panic::install_hook());
    assert!(!nvp_guard::panic::install_hook(), "only once");

    // A panic outside any guarded call, on a named thread.
    let r = std::thread::Builder::new()
        .name("worker".into())
        .spawn(|| panic!("worker failed reading /home/exampleuser/notes.txt"))
        .unwrap()
        .join();
    assert!(r.is_err());
    // A panic inside a guarded call.
    assert!(nvp_guard::isolate(&Call::new("import.svg"), || panic!("bad image")).is_err());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "the previous hook still runs"
    );

    let recs = read_records(g.log_path().unwrap()).unwrap();
    let panics: Vec<_> = recs.iter().filter(|r| r.ev == "panic").collect();
    assert_eq!(panics.len(), 2, "{recs:?}");
    assert!(
        panics
            .iter()
            .all(|r| r.lvl == Level::Error && r.cat.as_str() == "PANIC")
    );
    let worker = panics.iter().find(|r| r.feat.is_none()).unwrap();
    let d = worker.d.as_ref().unwrap();
    assert_eq!(d.get("thread").and_then(|t| t.as_str()), Some("worker"));
    assert_eq!(
        d.get("message").and_then(|t| t.as_str()),
        Some("worker failed reading ~/notes.txt")
    );
    let loc = d.get("location").and_then(|t| t.as_str()).unwrap();
    assert!(loc.contains("tests/panic_hook.rs:"), "{loc}");
    let svg = panics.iter().find(|r| r.feat.is_some()).unwrap();
    assert_eq!(svg.feat.as_deref(), Some("import.svg"));
    assert_eq!(svg.app.as_deref(), Some("hooktest"));
    assert!(g.bug_report(8192).contains("hooktest 1.2.3"));
    let _ = std::fs::remove_dir_all(&dir);
}
