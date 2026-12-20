#![allow(clippy::unwrap_used)]
use super::*;
use std::path::Path;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-gpulost-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn copies(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "nvp"))
        .collect();
    v.sort();
    v
}

/// A program with one changed document and a recorder for notices.
fn dirty_ui(dir: &Path) -> (Ui, Arc<Mutex<Vec<LossNotice>>>) {
    let mut ui = Ui::demo();
    ui.saved_revision = u64::MAX;
    ui.autosave.dir = Some(dir.to_path_buf());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    ui.gpu_notifier = Arc::new(move |n: &LossNotice| s.lock().unwrap().push(n.clone()));
    (ui, seen)
}

#[test]
fn the_first_reason_is_kept_and_the_flag_stays() {
    let w = GpuWatch::default();
    assert!(!w.is_lost());
    w.mark_lost("one");
    w.mark_lost("two");
    assert!(w.is_lost());
    assert_eq!(w.reason().as_deref(), Some("one"));
}

#[test]
fn a_surface_lost_again_and_again_counts_as_a_lost_device() {
    let w = GpuWatch::default();
    let t = Instant::now();
    // Spread out: each burst starts again.
    for i in 0..(SURFACE_LOSSES * 2) {
        assert!(!w.note_surface_lost_at(t + SURFACE_WINDOW * 2 * i));
    }
    assert!(!w.is_lost());
    let t = t + SURFACE_WINDOW * 1000;
    for i in 0..SURFACE_LOSSES - 1 {
        assert!(!w.note_surface_lost_at(t + Duration::from_millis(u64::from(i))));
    }
    assert!(w.note_surface_lost_at(t + Duration::from_secs(1)));
    assert!(w.is_lost());
    assert!(w.reason().unwrap().contains("surface"));
}

#[test]
fn out_of_memory_is_reported_once_until_taken() {
    let w = GpuWatch::default();
    assert!(w.note_out_of_memory());
    assert!(!w.note_out_of_memory());
    assert!(w.take_out_of_memory());
    assert!(!w.take_out_of_memory());
    assert!(w.note_out_of_memory());
}

#[test]
fn the_notice_says_what_was_kept() {
    let (t, b) = notice_text("driver reset", &RecoverySaved::Written(2));
    assert!(t.contains("graphics device"));
    assert!(b.contains("driver reset") && b.contains("2 documents") && b.contains("offered"));
    let (_, b) = notice_text("x", &RecoverySaved::Written(1));
    assert!(b.contains("Your document"));
    let (_, b) = notice_text("x", &RecoverySaved::NoFolder);
    assert!(b.contains("NOT"));
    let (_, b) = notice_text(
        "x",
        &RecoverySaved::Failed {
            written: 1,
            failed: 1,
        },
    );
    assert!(b.contains("NOT"));
    let (_, b) = notice_text("x", &RecoverySaved::NothingUnsaved);
    assert!(b.contains("No work"));
    assert_eq!(
        describe_loss(wgpu::DeviceLostReason::Unknown, " VK_ERROR_DEVICE_LOST "),
        "the graphics device was lost (driver reset, GPU removed or out of memory): \
         VK_ERROR_DEVICE_LOST"
    );
}

#[test]
fn the_notice_command_passes_values_as_arguments() {
    let hostile = "x\"; rm -rf ~; echo \"$(id)";
    let n = LossNotice {
        title: hostile.into(),
        body: "body".into(),
        restart: Some(RestartCmd {
            program: PathBuf::from("/opt/my app/norsevecpixel"),
            after_pid: 42,
        }),
    };
    let c = notice_command(&n);
    assert_eq!(c.get_program(), "sh");
    let args: Vec<_> = c
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[0], "-c");
    assert_eq!(args[1], NOTICE_SCRIPT);
    assert!(!NOTICE_SCRIPT.contains(hostile));
    assert_eq!(
        &args[2..],
        ["/opt/my app/norsevecpixel", hostile, "body", "42"]
    );
    // The restarted program is told which run to wait for, and loses the AppImage variables.
    assert!(NOTICE_SCRIPT.contains(RECOVER_AFTER_VAR));
    assert!(NOTICE_SCRIPT.contains("-u APPDIR"));
    let plain = notice_command(&LossNotice {
        restart: None,
        ..n.clone()
    });
    assert_eq!(plain.get_program(), "notify-send");
    let args: Vec<_> = plain
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args.last().map(String::as_str), Some("body"));
}

#[test]
fn a_lost_device_keeps_the_unsaved_work_once_and_the_end_of_the_run_leaves_it() {
    let dir = temp("lost");
    let (mut ui, seen) = dirty_ui(&dir);
    assert!(!ui.gpu_loss_tick(), "nothing lost yet");
    assert!(copies(&dir).is_empty());
    ui.gpu_watch.mark_lost("driver reset");
    assert!(ui.gpu_loss_tick());
    let files = copies(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let back = nvp_io::nvp::load(&files[0]).unwrap();
    assert_eq!(back.walk().len(), ui.doc.walk().len());
    let lost = ui.gpu_lost.clone().unwrap();
    assert_eq!(lost.saved, RecoverySaved::Written(1));
    assert_eq!(lost.reason, "driver reset");
    {
        let n = seen.lock().unwrap();
        assert_eq!(n.len(), 1);
        assert!(n[0].body.contains("driver reset"));
        assert_eq!(n[0].restart.as_ref().unwrap().after_pid, std::process::id());
    }
    // Later frames: still lost, nothing written or told again.
    std::fs::remove_file(&files[0]).unwrap();
    assert!(ui.gpu_loss_tick());
    assert!(copies(&dir).is_empty());
    assert_eq!(seen.lock().unwrap().len(), 1);
    // The copy is there again for the end of the run, which must keep it.
    let _ = ui.write_recovery_copies(&dir);
    assert_eq!(copies(&dir).len(), 1);
    ui.end_of_run();
    assert_eq!(copies(&dir).len(), 1, "the end of the run kept the copy");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_normal_end_still_removes_the_copies() {
    let dir = temp("normal");
    let (mut ui, _) = dirty_ui(&dir);
    let _ = ui.write_recovery_copies(&dir);
    assert_eq!(copies(&dir).len(), 1);
    ui.end_of_run();
    assert!(copies(&dir).is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_loss_with_nothing_unsaved_or_no_folder_is_still_told() {
    let dir = temp("clean");
    let (mut ui, seen) = dirty_ui(&dir);
    ui.saved_revision = ui.doc.revision();
    ui.gpu_watch.mark_lost("gone");
    assert!(ui.gpu_loss_tick());
    assert_eq!(
        ui.gpu_lost.as_ref().unwrap().saved,
        RecoverySaved::NothingUnsaved
    );
    assert_eq!(seen.lock().unwrap().len(), 1);

    let (mut ui, seen) = dirty_ui(&dir);
    ui.autosave.dir = None;
    ui.gpu_watch.mark_lost("gone");
    assert!(ui.gpu_loss_tick());
    assert_eq!(ui.gpu_lost.as_ref().unwrap().saved, RecoverySaved::NoFolder);
    assert!(seen.lock().unwrap()[0].body.contains("NOT"));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_copy_written_before_is_counted_and_a_missing_one_written_again() {
    let dir = temp("again");
    let (mut ui, _) = dirty_ui(&dir);
    assert_eq!(ui.write_recovery_now(), RecoverySaved::Written(1));
    let files = copies(&dir);
    std::fs::remove_file(&files[0]).unwrap();
    // Same revision, but the file is gone: written again.
    assert_eq!(ui.write_recovery_now(), RecoverySaved::Written(1));
    assert_eq!(copies(&dir).len(), 1);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn an_unwritable_folder_is_reported_as_failed() {
    let dir = temp("unwritable");
    // A file where the folder should be: nothing can be written into it.
    let blocked = dir.join("blocked");
    std::fs::write(&blocked, b"x").unwrap();
    let (mut ui, _) = dirty_ui(&dir);
    ui.autosave.dir = Some(blocked);
    assert_eq!(
        ui.write_recovery_now(),
        RecoverySaved::Failed {
            written: 0,
            failed: 1
        }
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn out_of_memory_writes_the_copies_and_keeps_running() {
    let dir = temp("oom");
    let (mut ui, seen) = dirty_ui(&dir);
    ui.gpu_watch.note_out_of_memory();
    assert!(!ui.gpu_loss_tick(), "the device is still there");
    assert_eq!(copies(&dir).len(), 1);
    assert!(ui.message.as_deref().unwrap().contains("out of memory"));
    assert!(seen.lock().unwrap().is_empty());
    assert!(!ui.keep_recovery);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_panicking_frame_writes_the_copies_before_the_panic_goes_on() {
    let dir = temp("panic");
    let (ui, _) = dirty_ui(&dir);
    let mut ui = Some(ui);
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ui = ui.as_mut().unwrap();
        guarded(ui, |u| u, |_| panic!("a frame went wrong"));
    }));
    assert!(run.is_err(), "the panic goes on");
    assert_eq!(copies(&dir).len(), 1);
    assert!(ui.unwrap().keep_recovery);
    // A frame that does not panic writes nothing.
    let dir2 = temp("nopanic");
    let (mut ui, _) = dirty_ui(&dir2);
    let mut ran = false;
    guarded(&mut ui, |u| u, |_| ran = true);
    assert!(ran && copies(&dir2).is_empty());
    std::fs::remove_dir_all(dir).ok();
    std::fs::remove_dir_all(dir2).ok();
}

/// A real device-lost callback: a device of the software rasteriser (never the real GPU) is
/// destroyed, which fires the same callback a driver reset fires.
#[test]
fn destroying_a_device_fires_the_watch() {
    let all = nvp_gpu::GpuContext::all_vulkan();
    let Some(ctx) = all
        .into_iter()
        .find(|c| c.info.name.to_lowercase().contains("llvmpipe"))
    else {
        eprintln!("no software Vulkan device; skipped");
        return;
    };
    let watch = Arc::new(GpuWatch::default());
    watch_device(&ctx.device, watch.clone(), None);
    assert!(!watch.is_lost());
    ctx.device.destroy();
    let _ = ctx.device.poll(wgpu::PollType::wait_indefinitely());
    assert!(watch.is_lost(), "the callback ran");
    assert!(watch.reason().unwrap().contains("destroyed"));
    // Work on the lost device is reported, not a panic.
    let _ = ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    ctx.queue.submit([]);
}
