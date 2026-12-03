//! Background jobs (`Out::later`): every way they can fail gives an answer that says why.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use super::tests::ui;
use super::{ApiError, Out};
use crate::app::Ui;

fn wait(ui: &mut Ui, mut out: Out, limit: Duration) -> Result<Out, ApiError> {
    let rx = out.later.take().unwrap();
    let watch = out.watch.take();
    ui.api_wait_job("file_export", &rx, watch.as_deref(), Some(limit))
}

#[test]
fn a_job_given_up_at_its_time_limit_is_stopped_so_a_new_try_runs_alone() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut ui = ui();
    let ended = Arc::new(AtomicBool::new(false));
    let flag = ended.clone();
    // Work that would go on for a minute unless told to stop, like a long composite.
    let out = Out::later_watched(move |watch| -> super::value::Finish {
        let start = std::time::Instant::now();
        while !watch.is_cancelled() && start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(5));
        }
        flag.store(true, Ordering::SeqCst);
        super::value::stopped()
    });
    let e = wait(&mut ui, out, Duration::from_millis(150))
        .err()
        .unwrap()
        .0;
    assert!(e.contains("did not finish within"), "{e}");
    let since = std::time::Instant::now();
    while !ended.load(Ordering::SeqCst) {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "the old worker was left running"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_cancelled_export_composite_stops_and_says_so() {
    let mut ui = ui();
    let doc = ui.doc.clone();
    let out = Out::later_watched(move |watch| -> super::value::Finish {
        watch.cancel();
        match nvp_raster::composite_document_watched(&doc, watch) {
            Some(_) => Box::new(|_: &mut Ui| Ok(Out::ok("drawn"))),
            None => super::value::stopped(),
        }
    });
    let e = wait(&mut ui, out, Duration::from_secs(20)).err().unwrap().0;
    assert_eq!(
        e,
        "file_export was stopped before it finished; nothing was changed"
    );
}

#[test]
fn the_job_time_limit_is_read_from_seconds_and_can_be_switched_off() {
    use super::{JOB_TIMEOUT, job_timeout, parse_job_timeout, set_job_timeout};
    assert_eq!(parse_job_timeout("90"), Ok(Some(Duration::from_secs(90))));
    assert_eq!(
        parse_job_timeout(" 7200 "),
        Ok(Some(Duration::from_secs(7200)))
    );
    assert_eq!(parse_job_timeout("0"), Ok(None), "0 = no limit");
    for bad in ["", "ten", "-5", "1.5"] {
        assert!(parse_job_timeout(bad).is_err(), "{bad:?}");
    }
    // The process-wide setting (other tests only ever see limits of at least the default).
    set_job_timeout(Some(Duration::from_secs(3600)));
    assert_eq!(job_timeout(), Some(Duration::from_secs(3600)));
    set_job_timeout(Some(JOB_TIMEOUT));
    assert_eq!(job_timeout(), Some(JOB_TIMEOUT));
}

#[test]
fn a_panic_in_the_worker_is_an_error_that_names_the_command_and_the_panic() {
    let mut ui = ui();
    let out = Out::later(|| -> super::value::Finish { panic!("capacity overflow in a test") });
    let e = wait(&mut ui, out, Duration::from_secs(20)).err().unwrap().0;
    assert!(e.starts_with("file_export failed in the background"), "{e}");
    assert!(e.contains("internal error"), "{e}");
    assert!(e.contains("capacity overflow in a test"), "{e}");
}

#[test]
fn the_works_own_error_comes_through_unchanged() {
    let mut ui = ui();
    let out = Out::later(|| -> super::value::Finish {
        Box::new(|_: &mut Ui| Err(ApiError::new("disk full while writing x.png")))
    });
    let e = wait(&mut ui, out, Duration::from_secs(20)).err().unwrap().0;
    assert_eq!(e, "disk full while writing x.png");
}

#[test]
fn a_job_that_takes_too_long_says_so_and_names_the_limit_and_how_to_raise_it() {
    let mut ui = ui();
    let out = Out::later(|| -> super::value::Finish {
        std::thread::sleep(Duration::from_millis(1500));
        Box::new(|_: &mut Ui| Ok(Out::ok("late")))
    });
    let e = wait(&mut ui, out, Duration::from_millis(100))
        .err()
        .unwrap()
        .0;
    assert!(
        e.starts_with("file_export did not finish within 0 s"),
        "{e}"
    );
    assert!(e.contains("--job-timeout"), "{e}");
    assert!(e.contains("NORSEVECPIXEL_JOB_TIMEOUT"), "{e}");
    assert!(!e.contains("bug"), "a time-out is not a bug: {e}");
}

#[test]
fn a_worker_that_vanishes_without_an_answer_is_told_apart_from_a_time_out() {
    let mut ui = ui();
    let (tx, rx) = std::sync::mpsc::sync_channel::<super::value::Finish>(1);
    drop(tx);
    let e = ui
        .api_wait_job("file_export", &rx, None, Some(Duration::from_secs(5)))
        .err()
        .unwrap()
        .0;
    assert!(e.contains("ended without an answer"), "{e}");
}

#[test]
fn progress_lines_say_how_far_a_long_export_has_come() {
    use super::host::progress_line;
    assert_eq!(
        progress_line("file_export", 40, Some((350, 1400))),
        "norsevecpixel: file_export: 350 of 1400 layers drawn (25 %), 40 s"
    );
    // Before the total is known, or for work without layers.
    assert_eq!(
        progress_line("raw_develop", 12, None),
        "norsevecpixel: raw_develop: still working, 12 s"
    );
    assert_eq!(
        progress_line("file_export", 3, Some((0, 0))),
        "norsevecpixel: file_export: still working, 3 s"
    );
    assert!(progress_line("file_export", 1, Some((9, 5))).contains("5 of 5"));
    // A real composite reports its layers as it goes.
    let ui = ui();
    let watch = nvp_raster::Watch::new();
    nvp_raster::composite_document_watched(&ui.doc, &watch).unwrap();
    let (done, total) = watch.progress();
    assert!(total > 0 && done == total, "{done} of {total}");
}

#[test]
fn a_successful_job_answers_as_before() {
    let mut ui = ui();
    let out = Out::later(|| -> super::value::Finish { Box::new(|_: &mut Ui| Ok(Out::ok("done"))) });
    let out = wait(&mut ui, out, Duration::from_secs(20)).unwrap();
    assert_eq!(out.value["message"], "done");
}
