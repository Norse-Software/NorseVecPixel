//! Tests of the guard itself (the panic hook and a real crash across processes are in `tests/`,
//! because a hook is process-wide and a crash needs a process of its own).

use super::*;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-guard-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn redactor() -> Redactor {
    Redactor::new(
        Some("/home/exampleuser".into()),
        Some("exampleuser".into()),
        Some("examplehost".into()),
    )
}

#[test]
fn a_panic_inside_a_guarded_call_becomes_an_error() {
    let g = GuardBuilder::new("t").no_state().start();
    let r: Result<u32, Failed> = g.run(&Call::new("import.svg"), || panic!("bad tag <g>"));
    match r {
        Err(Failed::Panicked { feature, message }) => {
            assert_eq!(feature, "import.svg");
            assert_eq!(message, "bad tag <g>");
        }
        other => panic!("expected a caught panic, got {other:?}"),
    }
    assert_eq!(g.run(&Call::new("import.svg"), || 7), Ok(7));
    // The free function works without any guard.
    assert!(isolate(&Call::new("x"), || panic!("y")).is_err());
}

#[test]
fn a_per_call_feature_keeps_working_after_a_panic() {
    let g = GuardBuilder::new("t").no_state().start();
    let svg = g.feature("import.svg", Policy::PerCall);
    assert!(
        svg.run(Some(&g), Call::new("ignored"), || panic!("one bad file"))
            .is_err()
    );
    assert_eq!(svg.run(Some(&g), Call::new("ignored"), || 3), Ok(3));
    assert!(svg.off_reason().is_none());

    let fx = g.feature("effects", Policy::OffAfterPanic);
    assert!(fx.run(Some(&g), Call::new("x"), || panic!("boom")).is_err());
    assert!(matches!(
        fx.run(Some(&g), Call::new("x"), || 1),
        Err(Failed::Off { .. })
    ));
}

/// Recursion this deep needs far more than the 2 MB a test thread has, but fits the guarded call's
/// 64 MB stack.
#[test]
fn deep_recursion_fits_the_large_stack_of_a_guarded_call() {
    #[inline(never)]
    fn nest(depth: u32) -> u64 {
        let pad = std::hint::black_box([depth as u8; 160]);
        if depth == 0 {
            return u64::from(pad[0]);
        }
        nest(depth - 1) + u64::from(std::hint::black_box(pad)[1] & 1)
    }
    let depth = 120_000;
    let r = isolate(&Call::new("deep"), || nest(std::hint::black_box(depth)));
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn the_journal_finds_a_call_that_never_finished() {
    let dir = temp("journal");
    // A process that cannot be running (the highest possible pid) died while importing a file.
    let gone = 4_194_303;
    journal::write_marker(
        &dir.join("journal"),
        gone,
        "import.svg:0123456789abcdef",
        Some("/work/poster.svg"),
        1_793_534_400_000,
    );
    let g = GuardBuilder::new("t")
        .state_dir(&dir)
        .redactor(redactor())
        .start();
    let crashed = g.crashed();
    assert_eq!(crashed.len(), 1);
    assert_eq!(crashed[0].id, "import.svg:0123456789abcdef");
    assert_eq!(crashed[0].note.as_deref(), Some("/work/poster.svg"));
    assert!(g.crashed_last_time("import.svg:0123456789abcdef"));
    // Read once: the marks are gone from disk, and a record says what was found.
    assert_eq!(std::fs::read_dir(dir.join("journal")).unwrap().count(), 0);
    let recs = read_records(dir.join(LOG_FILE)).unwrap();
    assert!(recs.iter().any(|r| r.ev == "crash.found"));
    assert_eq!(g.take_crashed("import.").len(), 1);
    assert!(g.crashed().is_empty());

    // A finished call leaves nothing behind.
    let path = dir.join("a.svg");
    std::fs::write(&path, b"<svg/>").unwrap();
    assert_eq!(g.run(&Call::file("import.svg", &path), || 1), Ok(1));
    drop(g);
    let again = GuardBuilder::new("t").state_dir(&dir).start();
    assert!(again.crashed().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_crashed_file_path_never_reaches_the_log_or_the_bug_report() {
    let dir = temp("nopath");
    let gone = 4_194_303;
    let note = "/mnt/clients/SecretDeal/Kundeavtale logo.SVG";
    journal::write_marker(
        &dir.join("journal"),
        gone,
        "import.svg:0123456789abcdef",
        Some(note),
        1_793_534_400_000,
    );
    // An older version wrote the note itself into the log: a bug report leaves it out too.
    std::fs::create_dir_all(&dir).unwrap();
    let mut old = Record::new(Category::CRASH, Level::Error, "crash.found", "older record")
        .with_data(
            json::Value::object()
                .with("id", "import.png:1111111111111111")
                .with("note", "/mnt/clients/OldProject/scan.png"),
        );
    old.ts_ms = 1_793_534_400_000;
    std::fs::write(dir.join(LOG_FILE), old.to_line()).unwrap();
    let g = GuardBuilder::new("t")
        .state_dir(&dir)
        .redactor(redactor())
        .start();
    // The program still gets the path (the start-up window and the problem-file list need it).
    assert_eq!(g.crashed()[0].note.as_deref(), Some(note));
    // The lines this start wrote (after the older one).
    let log: String = std::fs::read_to_string(dir.join(LOG_FILE))
        .unwrap()
        .lines()
        .skip(1)
        .collect();
    assert!(log.contains("import.svg:0123456789abcdef"), "{log}");
    let report = g.bug_report(32 * 1024);
    for text in [&log, &report] {
        for part in ["SecretDeal", "Kundeavtale", "/mnt/clients"] {
            assert!(!text.contains(part), "{part} in:\n{text}");
        }
    }
    assert!(report.contains("import.svg:0123456789abcdef"), "{report}");
    assert!(report.contains("\"ext\":\"svg\""), "{report}");
    assert!(!report.contains("OldProject"), "{report}");
    assert!(report.contains("import.png:1111111111111111"), "{report}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_a_short_plain_extension_is_kept_from_a_note() {
    assert_eq!(note_extension("/a/b/logo.svg").as_deref(), Some("svg"));
    assert_eq!(note_extension("C:\\x\\Y.PNG").as_deref(), Some("png"));
    assert_eq!(note_extension("/a/b/noext"), None);
    assert_eq!(note_extension("/a/b/.hidden"), None);
    assert_eq!(note_extension("/a/b/x.secret name"), None);
    assert_eq!(note_extension("/a/b/x.verylongext"), None);
}

#[test]
fn a_feature_that_crashed_the_process_starts_off_only_with_that_policy() {
    let dir = temp("policy");
    journal::write_marker(&dir.join("journal"), 4_194_303, "gpu.detail", None, 1);
    let g = GuardBuilder::new("t").state_dir(&dir).start();
    assert!(
        g.feature("gpu.detail", Policy::OffAfterPanic)
            .off_reason()
            .is_some()
    );
    assert!(
        g.feature("gpu.detail", Policy::PerCall)
            .off_reason()
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn records_are_redacted() {
    let dir = temp("redact");
    let g = GuardBuilder::new("t")
        .state_dir(&dir)
        .redactor(redactor())
        .start();
    g.write(panic::panic_record(
        Some("import.svg"),
        "cannot read /home/exampleuser/Pictures/x.svg on examplehost as exampleuser".into(),
        None,
        None,
    ));
    let text = std::fs::read_to_string(dir.join(LOG_FILE)).unwrap();
    assert!(
        !text.contains("exampleuser") && !text.contains("examplehost"),
        "{text}"
    );
    assert!(
        text.contains("~/Pictures/x.svg on <host> as <user>"),
        "{text}"
    );
    let report = g.bug_report(64 * 1024);
    assert!(report.contains("nvp-guard"));
    assert!(!report.contains("exampleuser"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_crash_log_stays_bounded() {
    let dir = temp("bounded");
    let cap = 16 * 1024;
    let g = GuardBuilder::new("t")
        .state_dir(&dir)
        .max_log_bytes(cap)
        .redactor(Redactor::none())
        .start();
    for i in 0..2000 {
        g.write(panic::panic_record(
            Some("import.psd"),
            format!("panic number {i} {}", "x".repeat(100)),
            None,
            None,
        ));
    }
    let len = std::fs::metadata(dir.join(LOG_FILE)).unwrap().len();
    assert!(len <= cap + recorder::MAX_RECORD_BYTES as u64, "{len}");
    let recs = read_records(dir.join(LOG_FILE)).unwrap();
    assert!(recs.last().unwrap().msg.contains("import.psd"));
    let last = recs.last().unwrap().d.as_ref().unwrap();
    assert!(
        last.get("message")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("1999")
    );
    // One huge record is cut, never written whole.
    g.write(panic::panic_record(None, "y".repeat(100_000), None, None));
    assert!(g.bug_report(4096).len() <= 4096);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_synced_folder_is_never_used_for_the_log() {
    let dir = temp("synced");
    std::fs::create_dir_all(dir.join(".stfolder")).unwrap();
    assert!(is_synced_folder(&dir.join("state/app")));
    let g = GuardBuilder::new("t").state_dir(dir.join("state")).start();
    assert!(g.log_path().is_none());
    g.write(panic::panic_record(None, "x".into(), None, None));
    assert!(!dir.join("state").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_keys_follow_the_file() {
    let dir = temp("keys");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.svg");
    std::fs::write(&a, b"one").unwrap();
    let k1 = file_key(&a);
    assert_eq!(k1, file_key(&a));
    std::fs::write(&a, b"other").unwrap();
    assert_ne!(k1, file_key(&a), "a changed file is another file");
    assert_ne!(file_key(&a), file_key(&dir.join("b.svg")));
    let _ = std::fs::remove_dir_all(&dir);
}
