//! All network access of the crate: plain GET requests with a generic User-Agent ([`USER_AGENT`]), no cookies, no tokens, no other
//! headers than `Accept`. HTTPS only. Plain HTTP to the loopback address is accepted only when the caller allows it ([`Plain`]):
//! the crate does that only for a [`crate::Feed::Url`] in tests and debug builds (a local test server), never for GitHub.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::{Error, ErrorKind, Result};

/// The User-Agent of every request: the same for every app and version, so it says nothing about the person.
pub const USER_AGENT: &str = "norse-vecpixel-update";

/// The largest download accepted (an AppImage).
pub const MAX_DOWNLOAD: u64 = 4 << 30;

/// Whether plain HTTP to the loopback address may be used for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plain {
    /// HTTPS only (production, and every address that came from GitHub).
    Refused,
    /// Plain HTTP to `127.0.0.1`, `localhost` or `[::1]` too (a local test server).
    Loopback,
}

/// Whether `url` is plain HTTP to exactly `127.0.0.1`, `localhost` or `[::1]`, with an optional numeric port. The authority is read
/// strictly: user info (`@`), backslashes, anything after `]` but a port, empty or non-numeric ports and every other host are refused,
/// so `http://127.0.0.1:80@example.org/` or `http://[::1]@example.org/` are not loopback addresses.
pub fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    if url.contains('\\') || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let (host, port) = if let Some(h) = authority.strip_prefix('[') {
        let Some((inside, after)) = h.split_once(']') else {
            return false;
        };
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p),
            None if after.is_empty() => None,
            None => return false,
        };
        if inside != "::1" {
            return false;
        }
        (inside, port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    let port_ok = port.is_none_or(|p| {
        !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok()
    });
    port_ok && matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn plain_ok(url: &str, plain: Plain) -> bool {
    plain == Plain::Loopback && is_loopback_http(url)
}

fn check_scheme(url: &str, plain: Plain) -> Result<()> {
    if url.starts_with("https://") || plain_ok(url, plain) {
        Ok(())
    } else {
        Err(Error::new(
            ErrorKind::BadResponse,
            format!("refusing a non-HTTPS address: {url}"),
        ))
    }
}

/// A fresh agent per request (nothing is kept between requests). Redirects from an HTTPS address stay on HTTPS; a plain loopback
/// request follows no redirect at all.
fn agent(url: &str, plain: Plain, per_read: Duration) -> ureq::Agent {
    let loopback = plain_ok(url, plain);
    let cfg = ureq::Agent::config_builder()
        .https_only(!loopback)
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(per_read))
        .max_redirects(if loopback { 0 } else { 8 })
        .build();
    ureq::Agent::new_with_config(cfg)
}

fn map_err(url: &str, e: ureq::Error) -> Error {
    match e {
        ureq::Error::StatusCode(404) => {
            Error::new(ErrorKind::NoRelease, format!("{url}: not found (404)"))
        }
        // GitHub's API answers 403 (or 429) with a "rate limit exceeded" text when one address asks too often.
        ureq::Error::StatusCode(c @ (403 | 429)) => Error::new(
            ErrorKind::RateLimited,
            format!("{url}: HTTP {c} (too many requests)"),
        ),
        ureq::Error::StatusCode(c) => Error::new(ErrorKind::Http, format!("{url}: HTTP {c}")),
        ureq::Error::BodyExceedsLimit(n) => Error::new(
            ErrorKind::BadResponse,
            format!("{url}: answer larger than {n} bytes"),
        ),
        ureq::Error::BadUri(s) => {
            Error::new(ErrorKind::BadResponse, format!("{url}: bad address {s}"))
        }
        other => Error::new(ErrorKind::Network, format!("{url}: {other}")),
    }
}

/// GET `url` and read at most `limit` bytes. `accept` is the `Accept` header.
pub fn get_bytes(url: &str, plain: Plain, accept: &str, limit: u64) -> Result<Vec<u8>> {
    check_scheme(url, plain)?;
    let mut resp = agent(url, plain, Duration::from_secs(30))
        .get(url)
        .header("Accept", accept)
        .call()
        .map_err(|e| map_err(url, e))?;
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| map_err(url, e))
}

/// GET `url` as text.
pub fn get_text(url: &str, plain: Plain, limit: u64) -> Result<String> {
    let b = get_bytes(
        url,
        plain,
        "application/octet-stream, text/plain, */*",
        limit,
    )?;
    String::from_utf8(b)
        .map_err(|_| Error::new(ErrorKind::BadResponse, format!("{url}: not UTF-8 text")))
}

/// Progress of a download: bytes so far and the expected total.
pub type Progress<'a> = &'a (dyn Fn(u64, u64) + Sync);

/// Downloads `url` into the new file `dest` (made with `create_new` and mode 0600; an old file of that name is removed first), at
/// most `size` bytes when `size > 0` (a size above [`MAX_DOWNLOAD`] is refused before any request), and returns its SHA-256 (hex).
/// The file is removed again on any error or when `cancel` becomes true.
pub fn download(
    url: &str,
    plain: Plain,
    dest: &Path,
    size: u64,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<String> {
    check_scheme(url, plain)?;
    if size > MAX_DOWNLOAD {
        return Err(Error::new(
            ErrorKind::BadResponse,
            format!("{url}: the release names a file of {size} bytes, more than {MAX_DOWNLOAD}"),
        ));
    }
    let _ = std::fs::remove_file(dest);
    let result = download_inner(url, plain, dest, size, progress, cancel);
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

fn download_inner(
    url: &str,
    plain: Plain,
    dest: &Path,
    size: u64,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<String> {
    // One byte over the expected size, so a body of exactly `size` bytes is read to its end (and a longer one fails below).
    let limit = if size > 0 {
        size.saturating_add(1)
    } else {
        MAX_DOWNLOAD
    };
    let resp = agent(url, plain, Duration::from_secs(60))
        .get(url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|e| map_err(url, e))?;
    let total = if size > 0 {
        size
    } else {
        resp.body().content_length().unwrap_or(0)
    };
    let mut reader = resp.into_body().into_with_config().limit(limit).reader();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = opts
        .open(dest)
        .map_err(|e| Error::io(&dest.display().to_string(), &e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    progress(0, total);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::new(ErrorKind::Cancelled, "download cancelled"));
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::new(ErrorKind::Network, format!("{url}: {e}"))),
        };
        let chunk = buf.get(..n).unwrap_or_default();
        hasher.update(chunk);
        out.write_all(chunk)
            .map_err(|e| Error::io(&dest.display().to_string(), &e))?;
        done += n as u64;
        progress(done, total.max(done));
    }
    if size > 0 && done != size {
        return Err(Error::new(
            ErrorKind::Network,
            format!("{url}: got {done} of {size} bytes"),
        ));
    }
    out.sync_all()
        .map_err(|e| Error::io(&dest.display().to_string(), &e))?;
    Ok(crate::sums::hex(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_to_loopback() {
        assert!(is_loopback_http("http://127.0.0.1:8080/x"));
        assert!(is_loopback_http("http://localhost/x"));
        assert!(is_loopback_http("http://[::1]:9/x"));
        assert!(!is_loopback_http("http://example.org/x"));
        assert!(!is_loopback_http("http://127.0.0.1.example.org/x"));
        assert!(!is_loopback_http("https://127.0.0.1/x"));
        assert!(is_loopback_http("http://127.0.0.1"));
        let p = Plain::Loopback;
        assert!(check_scheme("https://api.github.com/x", p).is_ok());
        assert!(check_scheme("http://127.0.0.1:9/x", p).is_ok());
        assert!(check_scheme("http://example.org/", p).is_err());
        assert!(check_scheme("ftp://127.0.0.1/", p).is_err());
    }

    #[test]
    fn user_info_and_other_tricks_are_not_loopback() {
        for url in [
            "http://127.0.0.1:80@evil.example/app",
            "http://[::1]@evil.example/app",
            "http://localhost@evil.example/",
            "http://user:pw@127.0.0.1/x",
            "http://[::1]evil.example/x",
            "http://[::1]:80@evil.example/x",
            "http://[::2]/x",
            "http://127.0.0.1:/x",
            "http://127.0.0.1:80x/x",
            "http://127.0.0.1:99999/x",
            "http://127.0.0.1:1:2/x",
            "http://127.0.0.1\\@evil.example/x",
            "http://localhost./x",
            "http://127.0.0.2/x",
            "http:// 127.0.0.1/x",
        ] {
            assert!(!is_loopback_http(url), "{url}");
            assert!(check_scheme(url, Plain::Loopback).is_err(), "{url}");
        }
    }

    #[test]
    fn without_permission_even_the_loopback_address_needs_https() {
        assert!(check_scheme("http://127.0.0.1:9/x", Plain::Refused).is_err());
        assert!(check_scheme("http://localhost/x", Plain::Refused).is_err());
        assert!(check_scheme("https://api.github.com/x", Plain::Refused).is_ok());
    }

    #[test]
    fn a_download_larger_than_the_cap_is_refused_before_any_request() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("x.new");
        let none = |_: u64, _: u64| {};
        for size in [MAX_DOWNLOAD + 1, u64::MAX] {
            let e = download(
                "http://127.0.0.1:9/x",
                Plain::Loopback,
                &dest,
                size,
                &none,
                &AtomicBool::new(false),
            )
            .unwrap_err();
            assert_eq!(e.kind, ErrorKind::BadResponse, "{e}");
            assert!(!dest.exists());
        }
    }
}
