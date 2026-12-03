//! The system's own file dialog, through the xdg-desktop-portal FileChooser (D-Bus). The dialog
//! is drawn by the desktop environment, so it looks like every other program's, with the user's
//! places, bookmarks and icons. It runs on a background thread; when no portal answers, the
//! program falls back to its own dialog (`filebrowser.rs`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";

/// What to ask the user for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub save: bool,
    pub title: String,
    /// Lower-case extensions to offer; empty means any file.
    pub extensions: Vec<String>,
    /// Added to a saved file's name when the user typed none.
    pub default_ext: Option<String>,
    /// The file name proposed when saving.
    pub name: String,
    /// The folder the dialog starts in.
    pub folder: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Chosen(PathBuf),
    Cancelled,
    /// No portal could be used (none running, or it failed): use the built-in dialog.
    Unavailable(String),
}

/// Starts the dialog; the answer arrives on the returned channel, and the window is asked to
/// repaint so the answer is picked up at once.
pub fn spawn(request: Request, ctx: egui::Context) -> mpsc::Receiver<Outcome> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(|| ask(&request))
            .unwrap_or_else(|_| Outcome::Unavailable("the file dialog crashed".into()));
        let _ = tx.send(outcome);
        ctx.request_repaint();
    });
    rx
}

/// The Request object's path for a call from the connection `unique_name` with `token`
/// (the portal specification: the sender with ':' dropped and '.' made '_').
fn request_path(unique_name: &str, token: &str) -> String {
    let sender: String = unique_name
        .trim_start_matches(':')
        .chars()
        .map(|c| if c == '.' { '_' } else { c })
        .collect();
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

/// File name patterns for the dialog's filter: each extension in lower and upper case, since the
/// portal matches case-sensitively.
fn filter_patterns(extensions: &[String]) -> Vec<(u32, String)> {
    extensions
        .iter()
        .flat_map(|e| {
            [
                (0u32, format!("*.{e}")),
                (0u32, format!("*.{}", e.to_uppercase())),
            ]
        })
        .collect()
}

/// `file:///home/me/My%20Pic.png` -> `/home/me/My Pic.png`. Only local `file:` addresses count.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // An optional host ("localhost") comes before the first slash of the path.
    let path = &rest[rest.find('/')?..];
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    // Linux file names are bytes, not text: a name in an old 8-bit encoding is kept as it is.
    use std::os::unix::ffi::OsStringExt;
    (!out.contains(&0)).then(|| PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// The start folder for the portal: its own bytes, NUL-terminated (a lossy text copy would
/// name another folder when the name is not UTF-8).
fn folder_bytes(folder: &std::path::Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = folder.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes
}

impl crate::app::Ui {
    /// Stops waiting for the system's file dialog (it may never answer when the desktop's portal
    /// has no working back end). With `use_builtin` the same request opens in the program's own
    /// dialog, which is then used for the rest of the session. A late answer of the abandoned
    /// system dialog is dropped.
    pub fn cancel_portal_wait(&mut self, use_builtin: bool) {
        let Some((action, _rx)) = self.portal_wait.take() else {
            return;
        };
        self.message = None;
        if use_builtin {
            self.use_portal = false;
            self.ask_for_path(action);
            self.message = Some("Using the built-in file dialog for this session".into());
        } else {
            self.after_save = None;
        }
    }
}

/// While the program waits for the system's file dialog: a small bar at the bottom of the window
/// with Cancel and "Use built-in dialog", so a portal that never answers cannot block every file
/// dialog for the rest of the session.
pub fn waiting_bar(ctx: &egui::Context, ui: &mut crate::app::Ui) {
    if ui.portal_wait.is_none() {
        return;
    }
    let mut choice = None;
    egui::Area::new(egui::Id::new("portal_waiting_bar"))
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -48.0])
        .order(egui::Order::Foreground)
        .show(ctx, |area| {
            egui::Frame::popup(area.style()).show(area, |row| {
                row.horizontal(|row| {
                    row.label("Waiting for the system file dialog...");
                    if row.button("Cancel").clicked() {
                        choice = Some(false);
                    }
                    if row.button("Use built-in dialog").clicked() {
                        choice = Some(true);
                    }
                });
            });
        });
    if let Some(use_builtin) = choice {
        ui.cancel_portal_wait(use_builtin);
    }
}

fn unavailable(e: impl std::fmt::Display) -> Outcome {
    Outcome::Unavailable(e.to_string())
}

/// What an answer from the portal means. 0 is a choice (read from the answer), 1 is the user
/// cancelling. Some desktops answer 2 ("ended some other way") when the dialog window is closed
/// with its close button, so a 2 that comes after the dialog has been up for a while counts as
/// cancelling too; only an immediate failure (or any other code) means the portal cannot be
/// used. The built-in dialog must never open after the user has seen and closed the system one.
fn classify(code: u32, shown_for: std::time::Duration) -> Option<Outcome> {
    match code {
        0 => None,
        1 => Some(Outcome::Cancelled),
        2 if shown_for >= std::time::Duration::from_millis(500) => Some(Outcome::Cancelled),
        n => Some(unavailable(format!("the portal answered {n}"))),
    }
}

fn ask(request: &Request) -> Outcome {
    let conn = match Connection::session() {
        Ok(c) => c,
        Err(e) => return unavailable(e),
    };
    let Some(unique) = conn.unique_name().map(|n| n.to_string()) else {
        return unavailable("no D-Bus name");
    };
    let token = format!("nvp{}", std::process::id());
    let expected = request_path(&unique, &token);
    let Ok(expected_path) = ObjectPath::try_from(expected.as_str()) else {
        return unavailable("bad request path");
    };

    // Listen before asking, so the answer cannot be missed.
    let request_proxy = match Proxy::new(
        &conn,
        SERVICE,
        expected_path,
        "org.freedesktop.portal.Request",
    ) {
        Ok(p) => p,
        Err(e) => return unavailable(e),
    };
    let mut answers = match request_proxy.receive_signal("Response") {
        Ok(a) => a,
        Err(e) => return unavailable(e),
    };

    let desktop = match Proxy::new(
        &conn,
        SERVICE,
        DESKTOP_PATH,
        "org.freedesktop.portal.FileChooser",
    ) {
        Ok(p) => p,
        Err(e) => return unavailable(e),
    };

    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("modal", Value::from(true));
    if !request.extensions.is_empty() {
        let name = if request.save {
            "Picture formats"
        } else {
            "Supported files"
        };
        let filters = vec![(name.to_string(), filter_patterns(&request.extensions))];
        options.insert("filters", Value::new(filters));
    }
    if request.save {
        options.insert("current_name", Value::from(request.name.as_str()));
    }
    // The start folder is a NUL-terminated byte string.
    options.insert("current_folder", Value::new(folder_bytes(&request.folder)));

    let method = if request.save { "SaveFile" } else { "OpenFile" };
    let asked_at = std::time::Instant::now();
    let reply: Result<OwnedObjectPath, _> =
        desktop.call(method, &("", request.title.as_str(), options));
    let handle = match reply {
        Ok(h) => h,
        Err(e) => return unavailable(e),
    };
    // Portals older than 0.9 pick their own request path; then the signal went elsewhere.
    if handle.as_str() != expected {
        return unavailable("the portal is too old to use");
    }

    let Some(message) = answers.next() else {
        return unavailable("the portal closed without an answer");
    };
    let body = message.body();
    let Ok((code, results)) = body.deserialize::<(u32, HashMap<String, OwnedValue>)>() else {
        return unavailable("unreadable answer from the portal");
    };
    if let Some(outcome) = classify(code, asked_at.elapsed()) {
        return outcome;
    }
    let first = results.get("uris").and_then(|v| match &**v {
        Value::Array(items) => items.iter().find_map(|i| match i {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        }),
        _ => None,
    });
    let Some(mut path) = first.as_deref().and_then(uri_to_path) else {
        return Outcome::Cancelled;
    };
    if request.save
        && path.extension().is_none()
        && let Some(ext) = &request.default_ext
    {
        path.set_extension(ext);
    }
    Outcome::Chosen(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_paths_follow_the_portal_rules() {
        assert_eq!(
            request_path(":1.234", "nvp42"),
            "/org/freedesktop/portal/desktop/request/1_234/nvp42"
        );
    }

    #[test]
    fn file_addresses_become_paths() {
        assert_eq!(
            uri_to_path("file:///home/me/My%20Pic%C3%A9.png"),
            Some(PathBuf::from("/home/me/My Picé.png"))
        );
        assert_eq!(
            uri_to_path("file://localhost/tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
        assert_eq!(uri_to_path("https://example.com/a.png"), None);
        assert_eq!(uri_to_path("file:///bad%zz"), None);
        assert_eq!(uri_to_path("file:///cut%2"), None);
        assert_eq!(uri_to_path("file:///nul%00byte"), None);
        assert_eq!(uri_to_path("file://nopath"), None);
        // Linux file names are bytes: a name in an old 8-bit encoding is still a file.
        use std::os::unix::ffi::OsStrExt;
        let p = uri_to_path("file:///tmp/caf%E9%20.png").expect("a non-UTF-8 name is a path");
        assert_eq!(p.as_os_str().as_bytes(), b"/tmp/caf\xe9 .png");
    }

    #[test]
    fn the_start_folder_is_sent_as_its_own_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let folder = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/home/me/caf\xe9"));
        assert_eq!(folder_bytes(&folder), b"/home/me/caf\xe9\0");
    }

    #[test]
    fn waiting_for_the_system_dialog_can_be_cancelled_or_handed_to_the_built_in_one() {
        use crate::app::{FileAction, Ui};
        // Cancel: nothing is open afterwards and the system dialog stays the one to use.
        let mut ui = Ui::new();
        ui.use_portal = true;
        let (_tx, rx) = mpsc::channel();
        ui.portal_wait = Some((FileAction::Open, rx));
        ui.cancel_portal_wait(false);
        assert!(ui.portal_wait.is_none() && ui.dialog.is_none());
        assert!(ui.use_portal);
        // Use built-in: the same action opens in the program's own dialog, from now on.
        let (tx, rx) = mpsc::channel();
        ui.portal_wait = Some((FileAction::Place, rx));
        ui.cancel_portal_wait(true);
        assert!(ui.portal_wait.is_none() && !ui.use_portal);
        assert_eq!(ui.dialog.as_ref().map(|(a, _)| *a), Some(FileAction::Place));
        // A late answer of the abandoned system dialog goes nowhere and changes nothing.
        let _ = tx.send(Outcome::Chosen("/tmp/late.png".into()));
        ui.poll_portal();
        assert_eq!(ui.dialog.as_ref().map(|(a, _)| *a), Some(FileAction::Place));
        // Nothing to cancel: nothing happens.
        let mut ui = Ui::new();
        ui.cancel_portal_wait(true);
        assert!(ui.dialog.is_none() && ui.use_portal == Ui::new().use_portal);
    }

    #[test]
    fn filters_cover_both_cases() {
        let p = filter_patterns(&["png".to_string(), "nvp".to_string()]);
        let names: Vec<&str> = p.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["*.png", "*.PNG", "*.nvp", "*.NVP"]);
        assert!(filter_patterns(&[]).is_empty());
    }

    #[test]
    fn closing_the_system_dialog_is_a_cancel_and_never_a_reason_to_open_ours() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        assert_eq!(
            classify(0, ms(10)),
            None,
            "a choice is read from the answer"
        );
        assert_eq!(classify(1, ms(10)), Some(Outcome::Cancelled));
        assert_eq!(
            classify(1, Duration::from_secs(30)),
            Some(Outcome::Cancelled)
        );
        // Code 2 after the dialog had been up: the user closed it.
        assert_eq!(
            classify(2, Duration::from_secs(4)),
            Some(Outcome::Cancelled)
        );
        // Code 2 at once: the portal could not show anything.
        assert!(matches!(classify(2, ms(40)), Some(Outcome::Unavailable(_))));
        assert!(matches!(
            classify(7, Duration::from_secs(9)),
            Some(Outcome::Unavailable(_))
        ));
    }
}
