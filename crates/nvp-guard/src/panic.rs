//! Panic capture: a hook that writes one record (synchronously, bounded, redacted) and then calls the
//! hook that was installed before it, plus a thread-local note of which guarded call is running so
//! the record names it.
//!
//! Derived from the original library (`panic.rs`); the thread-local stack now holds plain names (no
//! feature cells) and the hook writes through the process-wide guard ([`crate::global`]).

use crate::global;
use crate::json::Value;
use crate::recorder::{Category, Level, Record};
use std::any::Any;
use std::cell::RefCell;
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicBool, Ordering};

thread_local! {
    static CURRENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Marks a guarded call as running on this thread until dropped.
pub(crate) struct Enter(());

impl Enter {
    pub(crate) fn new(feature: &str) -> Self {
        let _ = CURRENT.try_with(|c| {
            if let Ok(mut v) = c.try_borrow_mut() {
                v.push(feature.to_string());
            }
        });
        Enter(())
    }
}

impl Drop for Enter {
    fn drop(&mut self) {
        let _ = CURRENT.try_with(|c| {
            if let Ok(mut v) = c.try_borrow_mut() {
                v.pop();
            }
        });
    }
}

/// The guarded call running on this thread, if any (innermost).
pub fn current_feature() -> Option<String> {
    CURRENT
        .try_with(|c| c.try_borrow().ok().and_then(|v| v.last().cloned()))
        .ok()
        .flatten()
}

/// True when this process already has the guard's panic hook.
pub fn hook_installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// Installs the hook once per process (later calls do nothing and return false). It writes to the
/// process-wide guard set with [`crate::set_global`] (nothing when there is none) and then calls the
/// previous hook, so the usual message on stderr still appears.
pub fn install_hook() -> bool {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return false;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        on_panic(info);
        previous(info);
    }));
    true
}

/// The text of a panic payload (`&str` or `String`), shortened.
pub fn payload_text(p: &(dyn Any + Send)) -> String {
    let s = if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic without a text message".to_string()
    };
    let mut s = s;
    if s.len() > 300 {
        let mut cut = 300;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

/// `src/x.rs` stays as it is; an absolute path keeps only `<crate dir>/src/...`.
pub(crate) fn short_path(file: &str) -> String {
    if !file.starts_with('/') {
        return file.to_string();
    }
    match file.rfind("/src/") {
        Some(i) => {
            let start = file[..i].rfind('/').map_or(0, |j| j + 1);
            file[start..].to_string()
        }
        None => file.rsplit('/').next().unwrap_or(file).to_string(),
    }
}

/// The record the hook writes for a panic.
pub(crate) fn panic_record(
    feature: Option<&str>,
    message: String,
    location: Option<String>,
    thread: Option<&str>,
) -> Record {
    let msg = match feature {
        Some(f) => format!("\"{f}\" hit an internal error (a panic)."),
        None => "The program hit an internal error (a panic).".to_string(),
    };
    let mut rec = Record::new(Category::PANIC, Level::Error, "panic", msg);
    let mut d = Value::object().with("message", message);
    if let Some(l) = location {
        d.insert("location", l);
    }
    if let Some(name) = thread {
        d.insert("thread", name);
    }
    if cfg!(panic = "abort") {
        d.insert("abort", true);
    }
    rec.d = Some(d);
    if let Some(f) = feature {
        rec.feat = Some(f.to_string());
        rec.scope = Some(f.to_string());
    }
    rec
}

fn on_panic(info: &PanicHookInfo<'_>) {
    let Some(guard) = global() else { return };
    let feature = current_feature();
    let location = info
        .location()
        .map(|l| format!("{}:{}", short_path(l.file()), l.line()));
    let rec = panic_record(
        feature.as_deref(),
        payload_text(info.payload()),
        location,
        std::thread::current().name(),
    );
    guard.write(rec);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_shortened() {
        assert_eq!(short_path("src/main.rs"), "src/main.rs");
        assert_eq!(
            short_path("/x/.cargo/registry/src/index-abc/foo-1.0/src/lib.rs"),
            "foo-1.0/src/lib.rs"
        );
        assert_eq!(short_path("/abs/file.rs"), "file.rs");
        let p: Box<dyn Any + Send> = Box::new("boom");
        assert_eq!(payload_text(p.as_ref()), "boom");
        let p: Box<dyn Any + Send> = Box::new(String::from("x").repeat(400));
        assert_eq!(payload_text(p.as_ref()).len(), 300);
        let p: Box<dyn Any + Send> = Box::new(7u8);
        assert_eq!(payload_text(p.as_ref()), "a panic without a text message");
    }
}
