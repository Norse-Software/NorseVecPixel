/// Starts the crash guard (`nvp-guard`): a redacted, bounded crash
/// log and a crash journal in `$XDG_STATE_HOME/norsevecpixel/` (`~/.local/state/...`; never in a
/// synced folder), and the panic hook. Headless runs keep theirs in a `headless` folder below, so
/// a crash of an agent's process is never offered to the person at the next window start.
/// Commands that only print or pass messages (`--version`, `--gpu-info`, `--mcp-stdio`) start
/// none: starting a guard reads (and uses up) the marks of a run that died.
fn start_guard(headless: bool) {
    let mut b = nvp_guard::GuardBuilder::new("norsevecpixel").version(env!("CARGO_PKG_VERSION"));
    if headless && let Some(dir) = nvp_guard::default_state_dir("norsevecpixel") {
        b = b.state_dir(dir.join("headless"));
    }
    if nvp_guard::set_global(b.start()).is_ok() {
        nvp_guard::panic::install_hook();
    }
}

/// What a window start was asked for on the command line.
#[derive(Debug, PartialEq)]
struct WindowStart {
    demo: bool,
    /// Files to open, each in a tab of its own (desktop launchers pass several through `%F`).
    files: Vec<std::path::PathBuf>,
    /// Arguments that named no file; reported, the rest still opens.
    missing: Vec<String>,
}

/// Reads the arguments of a window start: `--demo`, file paths, and `--` before paths that start
/// with `-`. An unknown flag is an error; a path that is no file is left out and reported, and
/// only when nothing at all is left to open is that an error too.
fn window_args(args: &[String], is_file: impl Fn(&str) -> bool) -> Result<WindowStart, String> {
    let mut start = WindowStart {
        demo: false,
        files: Vec::new(),
        missing: Vec::new(),
    };
    let mut only_paths = false;
    for a in args {
        if !only_paths && a == "--" {
            only_paths = true;
        } else if !only_paths && a == "--demo" {
            start.demo = true;
        } else if !only_paths && a.starts_with('-') && a.len() > 1 {
            return Err(format!("unknown flag: {a} (see norsevecpixel --help)"));
        } else if is_file(a) {
            start.files.push(std::path::PathBuf::from(a));
        } else {
            start.missing.push(a.clone());
        }
    }
    if start.files.is_empty() && !start.missing.is_empty() {
        let list = start.missing.join(", ");
        return Err(format!("file not found: {list}"));
    }
    Ok(start)
}

/// Why the window could not start, for the explanation.
#[derive(Debug, Clone, Copy, PartialEq)]
enum StartFailure {
    /// No usable GPU through Vulkan (or the graphics library failed).
    Gpu,
    /// No connection to the display (Wayland or X11).
    Display,
    Other,
}

fn start_failure_kind(e: &eframe::Error) -> StartFailure {
    match e {
        eframe::Error::Wgpu(_) => StartFailure::Gpu,
        eframe::Error::Winit(_) | eframe::Error::WinitEventLoop(_) => StartFailure::Display,
        _ => StartFailure::Other,
    }
}

/// The explanation shown when the window does not start, with what to try next.
fn start_failure_message(kind: StartFailure, detail: &str) -> String {
    let mut m = String::from("Norse Vecpixel could not start its window.\n");
    m.push_str(&format!("Reason: {detail}\n\n"));
    match kind {
        StartFailure::Gpu => m.push_str(
            "The program draws with the GPU through Vulkan and found no usable Vulkan driver.\n\
             - Install the Vulkan driver for your GPU: mesa-vulkan-drivers (Debian, Ubuntu, \
             Fedora), vulkan-radeon / vulkan-intel / nvidia-utils (Arch), \
             and the Vulkan loader (libvulkan1 / vulkan-loader).\n\
             - Run `norsevecpixel --gpu-info` to list the GPUs Vulkan can see.\n\
             - Without a GPU driver, Mesa's software Vulkan (lavapipe, part of the Mesa Vulkan \
             drivers) also works, slower: VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json norsevecpixel\n",
        ),
        StartFailure::Display => m.push_str(
            "The program found no display to open a window on.\n\
             - Start it from a desktop session (Wayland or X11).\n\
             - If one of the two fails, try the other: NORSEVECPIXEL_BACKEND=x11 norsevecpixel \
             or NORSEVECPIXEL_BACKEND=wayland norsevecpixel\n\
             - For work without a window, see norsevecpixel --help (--render, --run, --mcp).\n",
        ),
        StartFailure::Other => m.push_str(
            "- Run `norsevecpixel --gpu-info` to check the GPU.\n\
             - Try the other display backend: NORSEVECPIXEL_BACKEND=x11 or NORSEVECPIXEL_BACKEND=wayland\n",
        ),
    }
    m.push_str("More help: Troubleshooting in the README.");
    m
}

/// Prints the explanation and, when nobody sees stderr (started from a menu), shows a
/// notification as well (best effort: `notify-send` may be missing).
fn report_start_failure(e: &eframe::Error) -> ! {
    use std::io::IsTerminal;
    let msg = start_failure_message(start_failure_kind(e), &e.to_string());
    eprintln!("{msg}");
    if !std::io::stderr().is_terminal() {
        let short = msg.lines().take(4).collect::<Vec<_>>().join("\n");
        let _ = std::process::Command::new("notify-send")
            .args([
                "--app-name=Norse Vecpixel",
                "Norse Vecpixel did not start",
                &short,
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    std::process::exit(1);
}

/// Starts the window and explains a failure instead of a bare error.
fn run_window(demo: bool) -> eframe::Result {
    match nvp_ui::run(demo) {
        Ok(()) => Ok(()),
        Err(e) => report_start_failure(&e),
    }
}

fn main() -> eframe::Result {
    let arg = std::env::args().nth(1);
    // A child process that runs one risky file reader or writer for the program (see
    // nvp_ui::isolate and docs/ISOLATION.md). It starts no guard, window, GPU or settings.
    if arg.as_deref() == Some("--isolated") {
        let rest: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(nvp_ui::isolate::child_main(&rest));
    }
    // Headless modes (`--mcp`, `--mcp-socket`, `--run`, `--render`) and `--help` never start a
    // window, a GPU or a display connection: see nvp_ui::headless and docs/HEADLESS.md.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| nvp_ui::headless::is_headless_flag(a)) {
        start_guard(true);
        nvp_ui::isolate::use_current_exe();
        std::process::exit(nvp_ui::headless::main(&args));
    }
    match arg.as_deref() {
        Some("--gpu-info") => {
            let adapters = nvp_gpu::list_adapters();
            if adapters.is_empty() {
                eprintln!("No GPU found (no Vulkan driver?)");
                std::process::exit(1);
            }
            for a in adapters {
                println!("{a}");
            }
            Ok(())
        }
        Some("--mcp-stdio") => {
            // For agents: passes their MCP messages to a program that is ALREADY RUNNING with a
            // window (not the headless `--mcp`, which is a program of its own).
            match nvp_mcp::find_socket() {
                Ok((socket, token)) => {
                    let stdin = std::io::BufReader::new(std::io::stdin());
                    if let Err(e) = nvp_mcp::bridge(&socket, &token, stdin, std::io::stdout()) {
                        eprintln!("norsevecpixel --mcp-stdio: {e}");
                        std::process::exit(1);
                    }
                    Ok(())
                }
                Err(e) => {
                    eprintln!("norsevecpixel --mcp-stdio: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("--version") => {
            println!("norsevecpixel {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            let start = match window_args(&args, |p| std::path::Path::new(p).is_file()) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("norsevecpixel: {e}");
                    std::process::exit(2);
                }
            };
            for m in &start.missing {
                eprintln!("norsevecpixel: file not found: {m} (skipped)");
            }
            start_guard(false);
            nvp_ui::isolate::use_current_exe();
            if !start.files.is_empty() {
                nvp_ui::open_at_start(start.files);
            }
            run_window(start.demo)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }
    fn exists(p: &str) -> bool {
        p.ends_with(".png") && !p.starts_with("gone")
    }

    #[test]
    fn several_files_from_a_launcher_all_open() {
        let s = window_args(&args(&["a.png", "b c.png", "d.png"]), exists).unwrap();
        assert_eq!(s.files.len(), 3);
        assert!(!s.demo && s.missing.is_empty());
        assert!(window_args(&[], exists).unwrap().files.is_empty());
        assert!(window_args(&args(&["--demo"]), exists).unwrap().demo);
    }

    #[test]
    fn a_missing_file_is_named_as_such_not_as_a_flag() {
        let e = window_args(&args(&["gone.png"]), exists).unwrap_err();
        assert_eq!(e, "file not found: gone.png");
        let s = window_args(&args(&["a.png", "gone.png"]), exists).unwrap();
        assert_eq!(s.files.len(), 1);
        assert_eq!(s.missing, vec!["gone.png".to_string()]);
        let e = window_args(&args(&["--bogus", "a.png"]), exists).unwrap_err();
        assert!(e.starts_with("unknown flag: --bogus"), "{e}");
        // After `--` a name that starts with '-' is a path.
        let e = window_args(&args(&["--", "-x"]), exists).unwrap_err();
        assert_eq!(e, "file not found: -x");
        let s = window_args(&args(&["--", "-x.png"]), exists).unwrap();
        assert_eq!(s.files, vec![std::path::PathBuf::from("-x.png")]);
    }

    #[test]
    fn a_gpu_failure_explains_drivers_gpu_info_and_software_vulkan() {
        let m = start_failure_message(StartFailure::Gpu, "no suitable adapter");
        assert!(m.contains("no suitable adapter"));
        assert!(m.contains("mesa-vulkan-drivers"));
        assert!(m.contains("--gpu-info"));
        assert!(m.contains("lvp_icd"));
        let m = start_failure_message(StartFailure::Display, "no display");
        assert!(m.contains("NORSEVECPIXEL_BACKEND=x11"));
        assert!(m.contains("NORSEVECPIXEL_BACKEND=wayland"));
        let m = start_failure_message(StartFailure::Other, "x");
        assert!(m.contains("--gpu-info"));
    }
}
