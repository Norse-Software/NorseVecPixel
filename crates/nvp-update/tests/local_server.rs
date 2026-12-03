//! The whole update against a small HTTP server in the test (std::net::TcpListener on 127.0.0.1) that serves a fake GitHub release
//! with a real signature made by a test key: the good path, a wrong signature, a wrong checksum, no newer version, a network error,
//! not an AppImage, no trusted key, the background job, and that the requests carry nothing but the generic User-Agent.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use nvp_update::{
    Config, ErrorKind, Feed, Job, Phase, Relation, Target, TrustedKeys, check, install, keys, sums,
};
use serde_json::json;

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;
/// Path and headers of each request.
type Seen = Mutex<Vec<(String, Vec<(String, String)>)>>;

struct Server {
    base: String,
    routes: Routes,
    /// Header names and the User-Agent of every request.
    seen: Arc<Seen>,
}

fn serve(conn: TcpStream, routes: &Routes, seen: &Seen) {
    let mut r = BufReader::new(conn.try_clone().unwrap());
    let mut first = String::new();
    if r.read_line(&mut first).is_err() {
        return;
    }
    let path = first.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut headers = Vec::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" {
            break;
        }
        if let Some((k, v)) = l.trim_end().split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
    seen.lock().unwrap().push((path.clone(), headers));
    let body = routes.lock().unwrap().get(&path).cloned();
    let mut w = conn;
    let _ = match body {
        Some(b) => {
            let _ = write!(
                w,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                b.len()
            );
            w.write_all(&b)
        }
        None => {
            w.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        }
    };
}

impl Server {
    fn start() -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let routes: Routes = Arc::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (r2, s2) = (routes.clone(), seen.clone());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                serve(c, &r2, &s2);
            }
        });
        Server {
            base: format!("http://127.0.0.1:{port}"),
            routes,
            seen,
        }
    }

    fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_owned(), body.into());
    }

    fn feed(&self) -> Feed {
        Feed::Url(format!("{}/repos/org/app", self.base))
    }
}

const NAME: &str = "NorseVecpixel-0.2.0-x86_64.AppImage";
const NEW: &[u8] = b"#!/bin/sh\necho new version 0.2.0\n";

/// A throwaway key made inside the test (never a real release key).
struct TestKey(SigningKey);

impl TestKey {
    fn public_line(&self) -> String {
        keys::public_line("test-release", &self.0.verifying_key())
    }

    /// The text of `SHA256SUMS.sig` for `data`.
    fn sign(&self, data: &[u8]) -> String {
        keys::signature_line("test-release", &self.0.sign(data).to_bytes())
    }
}

fn test_key(seed: u8) -> TestKey {
    TestKey(SigningKey::from_bytes(&[seed; 32]))
}

/// Publishes release `tag` with the AppImage `NEW`, its SHA256SUMS (hash `sum_of`) signed by `signer`.
fn publish(s: &Server, tag: &str, signer: &TestKey, sum_of: &[u8]) {
    let hash = {
        let d = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(d.path(), sum_of).unwrap();
        sums::file_sha256(d.path()).unwrap()
    };
    let sums_text = sums::line(&hash, NAME);
    s.put("/dl/app", NEW);
    s.put("/dl/sums", sums_text.clone());
    s.put("/dl/sig", signer.sign(sums_text.as_bytes()));
    let rel = json!({"tag_name": tag, "name": "Example X", "body": "## Changes\n- **Faster** start", "html_url": format!("{}/page", s.base),
        "draft": false, "prerelease": false, "assets": [
            {"name": NAME, "browser_download_url": format!("{}/dl/app", s.base), "size": NEW.len()},
            {"name": "SHA256SUMS", "browser_download_url": format!("{}/dl/sums", s.base), "size": sums_text.len()},
            {"name": "SHA256SUMS.sig", "browser_download_url": format!("{}/dl/sig", s.base), "size": 10}]});
    s.put("/repos/org/app/releases/latest", rel.to_string());
}

fn config(s: &Server, trusted: &TestKey) -> Config {
    Config {
        current_version: "0.1.0".into(),
        feed: s.feed(),
        asset_pattern: nvp_update::ASSET_PATTERN.into(),
        keys: TrustedKeys::parse(&trusted.public_line()).unwrap(),
        prerelease: false,
    }
}

fn app_file(dir: &Path) -> PathBuf {
    let f = dir.join("NorseVecpixel-0.1.0-x86_64.AppImage");
    std::fs::write(&f, b"old version 0.1.0").unwrap();
    f
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

fn no_progress(_: u64, _: u64) {}

#[test]
fn the_good_path_installs_and_keeps_the_old_version() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.2.0", &key, NEW);
    let cfg = config(&s, &key);
    let c = check(&cfg).unwrap();
    assert_eq!(c.relation, Relation::Newer);
    assert!(c.update_available());
    assert_eq!(c.release.version, "0.2.0");
    assert_eq!(c.to_json()["release"]["notes"], "Changes\n• Faster start");
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let target = Target::from_env(Some(f.clone().into()));
    let seen = Mutex::new(Vec::new());
    let progress = |done: u64, total: u64| seen.lock().unwrap().push((done, total));
    let done = install(
        &cfg,
        &c.release,
        &target,
        false,
        &progress,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(done.path, f);
    assert_eq!(done.key, "test-release");
    assert_eq!(std::fs::read(&f).unwrap(), NEW);
    assert_eq!(
        std::fs::read(done.old.unwrap()).unwrap(),
        b"old version 0.1.0"
    );
    assert_eq!(
        names(d.path()),
        [
            "NorseVecpixel-0.1.0-x86_64.AppImage",
            "NorseVecpixel-0.1.0-x86_64.AppImage.old"
        ]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o111,
            0
        );
    }
    assert_eq!(
        seen.lock().unwrap().last(),
        Some(&(NEW.len() as u64, NEW.len() as u64))
    );

    // Nothing but the generic User-Agent and Accept: no cookies, tokens, versions or machine data.
    for (path, headers) in s.seen.lock().unwrap().iter() {
        for (k, v) in headers {
            assert!(
                matches!(
                    k.as_str(),
                    "host" | "user-agent" | "accept" | "accept-encoding" | "connection"
                ),
                "{path}: header {k}: {v}"
            );
            if k == "user-agent" {
                assert_eq!(v, "norse-vecpixel-update");
            }
        }
    }
}

fn untouched(dir: &Path, f: &Path) {
    assert_eq!(std::fs::read(f).unwrap(), b"old version 0.1.0");
    assert_eq!(
        names(dir),
        ["NorseVecpixel-0.1.0-x86_64.AppImage"],
        "no .new or .old left"
    );
}

#[test]
fn a_signature_by_another_key_is_refused() {
    let s = Server::start();
    publish(&s, "v0.2.0", &test_key(2), NEW);
    let cfg = config(&s, &test_key(1));
    let c = check(&cfg).unwrap();
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::BadSignature, "{e}");
    untouched(d.path(), &f);
}

#[test]
fn a_wrong_checksum_is_refused_and_the_download_removed() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.2.0", &key, b"something else");
    let cfg = config(&s, &key);
    let c = check(&cfg).unwrap();
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Checksum, "{e}");
    untouched(d.path(), &f);
}

#[test]
fn the_same_or_an_older_version_is_not_installed() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.1.0", &key, NEW);
    let cfg = config(&s, &key);
    let c = check(&cfg).unwrap();
    assert_eq!(c.relation, Relation::Same);
    assert!(!c.update_available());
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotNewer);
    untouched(d.path(), &f);
    publish(&s, "v0.0.9", &key, NEW);
    assert_eq!(check(&cfg).unwrap().relation, Relation::Older);
}

#[test]
fn network_errors_and_missing_releases_are_clean_errors() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let key = test_key(1);
    let mut cfg = config(&Server::start(), &key);
    cfg.feed = Feed::Url(format!("http://127.0.0.1:{port}/repos/org/app"));
    assert_eq!(check(&cfg).unwrap_err().kind, ErrorKind::Network);
    let empty = Server::start();
    cfg.feed = empty.feed();
    assert_eq!(
        check(&cfg).unwrap_err().kind,
        ErrorKind::NoRelease,
        "404 on /releases/latest"
    );
    empty.put("/repos/org/app/releases/latest", "not json");
    assert_eq!(check(&cfg).unwrap_err().kind, ErrorKind::BadResponse);
    cfg.feed = Feed::Url("http://example.invalid/repos/org/app".into());
    assert_eq!(
        check(&cfg).unwrap_err().kind,
        ErrorKind::BadResponse,
        "plain HTTP only to loopback"
    );
}

#[test]
fn outside_an_appimage_or_without_keys_nothing_is_installed() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.2.0", &key, NEW);
    let mut cfg = config(&s, &key);
    let c = check(&cfg).unwrap();
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(None),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotAppImage);
    cfg.keys = TrustedKeys::new();
    assert!(!cfg.can_install());
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoTrustedKeys);
    untouched(d.path(), &f);
}

fn wait(job: &Job, done: impl Fn(&Phase) -> bool) -> Phase {
    for _ in 0..500 {
        let p = job.phase();
        if done(&p) {
            return p;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the job did not finish: {:?}", job.phase());
}

#[test]
fn the_background_job_checks_and_installs() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.2.0", &key, NEW);
    let cfg = config(&s, &key);
    let job = Job::new();
    let pings = Arc::new(Mutex::new(0));
    let p2 = pings.clone();
    assert!(job.start_check(cfg.clone(), move || *p2.lock().unwrap() += 1));
    let p = wait(&job, |p| !p.busy());
    let release = p.available().cloned().expect("a newer release");
    assert!(*pings.lock().unwrap() >= 1);
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    assert!(job.start_install(
        cfg,
        release,
        Target::from_env(Some(f.clone().into())),
        || {}
    ));
    match wait(&job, |p| !p.busy()) {
        Phase::Installed(i) => assert_eq!(i.version, "0.2.0"),
        other => panic!("{other:?}"),
    }
    assert_eq!(std::fs::read(&f).unwrap(), NEW);
    // Cancel turns a running job into «cancelled» at once.
    job.set_phase(Phase::Checking);
    job.cancel();
    assert!(matches!(job.phase(), Phase::Failed(e) if e.kind == ErrorKind::Cancelled));
}

#[test]
fn a_sums_file_changed_after_signing_is_refused() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.2.0", &key, NEW);
    // Someone swaps the AppImage and its line in SHA256SUMS but cannot sign the new list.
    let evil = b"#!/bin/sh\necho evil\n";
    let hash = {
        let d = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(d.path(), evil).unwrap();
        sums::file_sha256(d.path()).unwrap()
    };
    s.put("/dl/app", evil.to_vec());
    s.put("/dl/sums", sums::line(&hash, NAME));
    let cfg = config(&s, &key);
    let c = check(&cfg).unwrap();
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::BadSignature, "{e}");
    untouched(d.path(), &f);
}

/// Publishes release `tag` whose AppImage asset is called `asset_name`, with a SHA256SUMS that names `signed_name` (the hash of
/// `NEW`), really signed by `signer`.
fn publish_named(s: &Server, tag: &str, signer: &TestKey, asset_name: &str, signed_name: &str) {
    let hash = {
        let d = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(d.path(), NEW).unwrap();
        sums::file_sha256(d.path()).unwrap()
    };
    let sums_text = sums::line(&hash, signed_name);
    s.put("/dl/app", NEW);
    s.put("/dl/sums", sums_text.clone());
    s.put("/dl/sig", signer.sign(sums_text.as_bytes()));
    let rel = json!({"tag_name": tag, "html_url": format!("{}/page", s.base), "draft": false, "prerelease": false, "assets": [
            {"name": asset_name, "browser_download_url": format!("{}/dl/app", s.base), "size": NEW.len()},
            {"name": "SHA256SUMS", "browser_download_url": format!("{}/dl/sums", s.base), "size": sums_text.len()},
            {"name": "SHA256SUMS.sig", "browser_download_url": format!("{}/dl/sig", s.base), "size": 10}]});
    s.put("/repos/org/app/releases/latest", rel.to_string());
}

#[test]
fn an_old_signed_release_under_a_fake_high_tag_is_refused() {
    let s = Server::start();
    let key = test_key(1);
    let mut cfg = config(&s, &key);
    cfg.current_version = "0.1.5".into();
    // The genuine, signed 0.1.0 files, re-published under the tag v99.0.0.
    let old = "NorseVecpixel-0.1.0-x86_64.AppImage";
    publish_named(&s, "v99.0.0", &key, old, old);
    let c = check(&cfg).unwrap();
    assert_eq!(
        c.relation,
        Relation::Newer,
        "the unsigned tag claims 99.0.0"
    );
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoAsset, "{e}");
    untouched(d.path(), &f);

    // The same old file renamed to the new version's name: the signed list does not name it.
    publish_named(
        &s,
        "v99.0.0",
        &key,
        "NorseVecpixel-99.0.0-x86_64.AppImage",
        old,
    );
    let c = check(&cfg).unwrap();
    let e = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Checksum, "{e}");
    untouched(d.path(), &f);

    // Correctly named and signed for 99.0.0: installed (the binding does not block real releases).
    let new = "NorseVecpixel-99.0.0-x86_64.AppImage";
    publish_named(&s, "v99.0.0", &key, new, new);
    let c = check(&cfg).unwrap();
    let done = install(
        &cfg,
        &c.release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(done.version, "99.0.0");
}

#[test]
fn a_github_feed_never_fetches_plain_http_even_from_the_loopback_address() {
    let s = Server::start();
    let key = test_key(1);
    publish(&s, "v0.2.0", &key, NEW);
    let local = config(&s, &key);
    let release = check(&local).unwrap().release;
    // The same release (download addresses on http://127.0.0.1) as if a GitHub answer had named them.
    let mut cfg = local.clone();
    cfg.feed = Feed::github("org", "app");
    let d = tempfile::tempdir().unwrap();
    let f = app_file(d.path());
    let before = s.seen.lock().unwrap().len();
    let e = install(
        &cfg,
        &release,
        &Target::from_env(Some(f.clone().into())),
        false,
        &no_progress,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::BadResponse, "{e}");
    assert_eq!(s.seen.lock().unwrap().len(), before, "no request was made");
    untouched(d.path(), &f);
}

#[test]
fn an_alpha_finds_a_newer_pre_release_in_the_list() {
    let s = Server::start();
    let key = test_key(1);
    let rel = |tag: &str, pre: bool| {
        json!({"tag_name": tag, "html_url": format!("{}/{tag}", s.base), "draft": false, "prerelease": pre,
               "assets": [{"name": format!("NorseVecpixel-{}-x86_64.AppImage", tag.trim_start_matches('v')),
                           "browser_download_url": format!("{}/dl/app", s.base), "size": 1}]})
    };
    s.put(
        "/repos/org/app/releases?per_page=30",
        json!([
            rel("v26.11.1-alpha", true),
            rel("v26.11.2-alpha", true),
            rel("v26.9.1", false)
        ])
        .to_string(),
    );
    let mut cfg = config(&s, &key);
    cfg.current_version = "26.11.1-alpha".into();
    cfg.prerelease = true;
    let c = check(&cfg).unwrap();
    assert_eq!(c.release.version, "26.11.2-alpha");
    assert_eq!(c.relation, Relation::Newer);
    cfg.current_version = "26.11.2-alpha".into();
    assert_eq!(check(&cfg).unwrap().relation, Relation::Same, "up to date");
}

/// A server that answers every request with one status (GitHub's rate limit is 403 or 429).
fn status_server(status: &'static str) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                line.clear();
            }
            let mut w = c;
            let body = r#"{"message":"API rate limit exceeded"}"#;
            let _ = write!(
                w,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://127.0.0.1:{port}/repos/org/app")
}

#[test]
fn a_rate_limit_is_its_own_error_and_other_statuses_are_http_errors() {
    let key = test_key(1);
    let mut cfg = config(&Server::start(), &key);
    for (status, kind) in [
        ("403 Forbidden", ErrorKind::RateLimited),
        ("429 Too Many Requests", ErrorKind::RateLimited),
        ("500 Internal Server Error", ErrorKind::Http),
    ] {
        cfg.feed = Feed::Url(status_server(status));
        assert_eq!(check(&cfg).unwrap_err().kind, kind, "{status}");
    }
}

#[test]
fn a_check_sends_no_version_and_no_identifier() {
    let s = Server::start();
    let key = test_key(1);
    let mut cfg = config(&s, &key);
    cfg.current_version = "7.3.9".into();
    let _ = check(&cfg);
    let seen = s.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "one request");
    let (path, headers) = &seen[0];
    assert_eq!(path, "/repos/org/app/releases/latest");
    for (k, v) in headers {
        assert!(
            [
                "host",
                "user-agent",
                "accept",
                "accept-encoding",
                "connection"
            ]
            .contains(&k.as_str()),
            "unexpected header {k}"
        );
        assert!(!v.contains("7.3.9"), "{k}: {v}");
    }
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "user-agent" && v == nvp_update::net::USER_AGENT)
    );
}
