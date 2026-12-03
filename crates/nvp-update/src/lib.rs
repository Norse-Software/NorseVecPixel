//! Self-update of the Norse Vecpixel AppImage from GitHub Releases. The signing tool is not part
//! of this crate: the program only verifies.
//!
//! Nothing happens on its own: a check is one request, made only when the person pressed «Check for Updates», and an install only after
//! a second, explicit choice.
//!
//! * **Check** ([`check`]): `GET <api>/repos/<owner>/<repo>/releases/latest` (or `/releases` for pre-releases) with the User-Agent
//!   [`net::USER_AGENT`] and no other data, then the version of the release is compared with the running one ([`Version`]).
//! * **Install** ([`install`]): only when the app runs from a writable AppImage ([`Target`]) and the build trusts at least one release key
//!   ([`TrustedKeys`]). The release must carry `SHA256SUMS` and `SHA256SUMS.sig` (Ed25519 over `SHA256SUMS`). The signature is checked
//!   first, then the AppImage is downloaded to `<file>.new` while its SHA-256 is computed, compared with `SHA256SUMS`, and swapped in
//!   atomically (`<file>.old` keeps the version before). Every failure leaves the installed file as it was.
//! * [`Job`] runs both on a background thread for a GUI (progress, cancel).
//!
//! [`Config`] names the repository, the file name pattern, the version and the keys; [`Config::vecpixel`] is the program's own. All
//! network code of the update check is here (`net.rs`).
#![forbid(unsafe_code)]

pub mod error;
pub mod install;
pub mod job;
pub mod keys;
pub mod net;
pub mod release;
pub mod remind;
pub mod sums;
pub mod version;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value as Json, json};

pub use error::{Error, ErrorKind, Result};
pub use install::Target;
pub use job::{Job, Phase};
pub use keys::TrustedKeys;
pub use release::{Asset, Release, plain_notes};
pub use version::Version;

/// The GitHub API.
pub const GITHUB_API: &str = "https://api.github.com";
/// Largest release description accepted from the API.
const MAX_API: u64 = 2 << 20;
const MAX_SUMS: u64 = 256 << 10;
const MAX_SIG: u64 = 16 << 10;

/// Where releases are listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Feed {
    /// `https://api.github.com/repos/<owner>/<repo>` (production).
    GitHub { owner: String, repo: String },
    /// Another server with the same API under this base URL (`<base>/releases/latest`), for tests against a local server. HTTPS, or
    /// plain HTTP to the loopback address only. An app offers this only in debug builds.
    Url(String),
}

impl Feed {
    pub fn github(owner: &str, repo: &str) -> Feed {
        Feed::GitHub {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
        }
    }

    fn base(&self) -> String {
        match self {
            Feed::GitHub { owner, repo } => format!("{GITHUB_API}/repos/{owner}/{repo}"),
            Feed::Url(u) => u.trim_end_matches('/').to_owned(),
        }
    }

    /// The web page with the newest release (opened in the browser when the app cannot update itself).
    pub fn page(&self) -> String {
        match self {
            Feed::GitHub { owner, repo } => {
                format!("https://github.com/{owner}/{repo}/releases/latest")
            }
            Feed::Url(u) => u.clone(),
        }
    }
}

/// What an app tells the updater.
#[derive(Clone, Debug)]
pub struct Config {
    /// The running version (`0.1.0`, `26.11.1-alpha`).
    pub current_version: String,
    pub feed: Feed,
    /// The AppImage's file name in a release, `*` for any text: `NorseX-*-x86_64.AppImage`.
    pub asset_pattern: String,
    /// Keys whose signature on `SHA256SUMS` is accepted. Empty: nothing is installed.
    pub keys: TrustedKeys,
    /// Also offer pre-releases (reads `/releases` instead of `/releases/latest`, which leaves them out).
    pub prerelease: bool,
}

/// The GitHub organisation that publishes Norse Vecpixel.
pub const OWNER: &str = "Norse-Software";
/// The repository of the releases.
pub const REPO: &str = "NorseVecPixel";
/// The AppImage of a release (`NorseVecpixel-26.11.1-alpha-x86_64.AppImage`).
pub const ASSET_PATTERN: &str = "NorseVecpixel-*-x86_64.AppImage";

impl Config {
    /// The program's own settings: its repository, its AppImage name and the keys built into this version (`release-keys.txt`).
    /// A pre-release (`26.11.1-alpha`) also looks at pre-releases, because GitHub's `/releases/latest` leaves them out; a final
    /// version only at final releases.
    pub fn vecpixel(current_version: &str) -> Config {
        Config {
            current_version: current_version.to_owned(),
            feed: Feed::github(OWNER, REPO),
            asset_pattern: ASSET_PATTERN.to_owned(),
            keys: TrustedKeys::embedded().clone(),
            prerelease: Version::parse(current_version).is_some_and(|v| v.is_prerelease()),
        }
    }

    /// Whether this build can install at all (it trusts a key). The app can still check and open the release page without one.
    pub fn can_install(&self) -> bool {
        !self.keys.is_empty()
    }

    /// Whether plain HTTP to the loopback address may be used: only for a [`Feed::Url`] (a local test server), and only in tests
    /// and debug builds. A release build, and every GitHub feed, is HTTPS only, also for the download addresses in the answer.
    pub fn plain(&self) -> net::Plain {
        if cfg!(any(test, debug_assertions)) && matches!(self.feed, Feed::Url(_)) {
            net::Plain::Loopback
        } else {
            net::Plain::Refused
        }
    }

    /// The file name the AppImage of `version` must have: the pattern with its one `*` replaced by the version
    /// (`NorseVecpixel-26.12.1-x86_64.AppImage`). `None` when the pattern does not have exactly one `*`.
    pub fn asset_name(&self, version: &str) -> Option<String> {
        let (before, after) = self.asset_pattern.split_once('*')?;
        if after.contains('*') {
            return None;
        }
        Some(format!("{before}{version}{after}"))
    }

    /// The version named by an AppImage file name (the part the pattern's `*` stands for), when it is a version.
    pub fn version_of_asset(&self, name: &str) -> Option<Version> {
        let (before, after) = self.asset_pattern.split_once('*')?;
        let v = name.strip_prefix(before)?.strip_suffix(after)?;
        Version::parse(v)
    }
}

/// How the newest release relates to the running version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Newer,
    Same,
    Older,
}

impl Relation {
    pub fn code(self) -> &'static str {
        match self {
            Relation::Newer => "newer",
            Relation::Same => "same",
            Relation::Older => "older",
        }
    }
}

/// The answer of [`check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub current: String,
    pub release: Release,
    pub relation: Relation,
}

impl Check {
    pub fn update_available(&self) -> bool {
        self.relation == Relation::Newer
    }

    pub fn to_json(&self) -> Json {
        json!({"current": self.current, "latest": self.release.version, "relation": self.relation.code(),
               "update_available": self.update_available(), "release": self.release.to_json(1200)})
    }
}

fn relation(current: &str, latest: &str) -> Result<Relation> {
    let c = Version::parse(current).ok_or_else(|| {
        Error::new(
            ErrorKind::BadResponse,
            format!("the running version `{current}` is not a version"),
        )
    })?;
    let l = Version::parse(latest).ok_or_else(|| {
        Error::new(
            ErrorKind::BadResponse,
            format!("`{latest}` is not a version"),
        )
    })?;
    Ok(match l.cmp(&c) {
        std::cmp::Ordering::Greater => Relation::Newer,
        std::cmp::Ordering::Equal => Relation::Same,
        std::cmp::Ordering::Less => Relation::Older,
    })
}

/// One request for the newest release. Changes nothing.
pub fn check(cfg: &Config) -> Result<Check> {
    let base = cfg.feed.base();
    let release = if cfg.prerelease {
        let body = net::get_bytes(
            &format!("{base}/releases?per_page=30"),
            cfg.plain(),
            "application/vnd.github+json",
            MAX_API,
        )?;
        Release::parse_list(&body, &cfg.asset_pattern, true)?
    } else {
        let body = net::get_bytes(
            &format!("{base}/releases/latest"),
            cfg.plain(),
            "application/vnd.github+json",
            MAX_API,
        )?;
        Release::parse_latest(&body, &cfg.asset_pattern)?
    };
    let relation = relation(&cfg.current_version, &release.version)?;
    Ok(Check {
        current: cfg.current_version.clone(),
        release,
        relation,
    })
}

/// What [`install`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The AppImage, now the new version (start it to use it).
    pub path: PathBuf,
    /// The version before, kept here (`<file>.old`), if it could be kept.
    pub old: Option<PathBuf>,
    pub version: String,
    /// The id of the key that signed the release.
    pub key: String,
}

impl Installed {
    pub fn to_json(&self) -> Json {
        json!({"installed": true, "path": self.path, "old": self.old, "version": self.version, "key": self.key, "restart_needed": true})
    }
}

/// The AppImages being replaced right now in this process (one install per file at a time).
static BUSY: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

struct BusyGuard(PathBuf);

impl BusyGuard {
    fn take(path: &std::path::Path) -> Result<BusyGuard> {
        let mut b = BUSY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if b.iter().any(|p| p == path) {
            return Err(Error::new(
                ErrorKind::Busy,
                "an update of this file is already being installed",
            ));
        }
        b.push(path.to_path_buf());
        Ok(BusyGuard(path.to_path_buf()))
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|p| *p != self.0);
    }
}

/// The AppImage of `release` must be named for exactly the release's version (`NorseVecpixel-<version>-x86_64.AppImage`), so the
/// signed line in `SHA256SUMS` that names it also names the version. The tag comes from the unsigned API answer; the file name in
/// the signed list is what binds the download to a version.
fn bound_asset_name(cfg: &Config, release: &Release, asset: &Asset) -> Result<String> {
    let want = cfg.asset_name(&release.version).ok_or_else(|| {
        Error::new(
            ErrorKind::NoAsset,
            format!(
                "the file name pattern {} must have exactly one *",
                cfg.asset_pattern
            ),
        )
    })?;
    if asset.name != want {
        return Err(Error::new(
            ErrorKind::NoAsset,
            format!(
                "the release {} carries {}, but its AppImage must be named {want}",
                release.version, asset.name
            ),
        ));
    }
    Ok(want)
}

/// Fetches `SHA256SUMS` and its signature, checks the signature and returns the expected hash of `asset` and the signing key.
/// The asset must be named for the release's version ([`Config::asset_name`]), and the signed list must hold a line for exactly
/// that name.
pub fn verified_hash(cfg: &Config, release: &Release, asset: &Asset) -> Result<(String, String)> {
    let name = bound_asset_name(cfg, release, asset)?;
    let (Some(sums), Some(sig)) = (&release.sums, &release.sig) else {
        return Err(Error::new(
            ErrorKind::NoAsset,
            "the release has no SHA256SUMS and SHA256SUMS.sig",
        ));
    };
    let sums_text = net::get_text(&sums.url, cfg.plain(), MAX_SUMS)?;
    let sig_text = net::get_text(&sig.url, cfg.plain(), MAX_SIG)?;
    let key = cfg.keys.verify(sums_text.as_bytes(), &sig_text)?;
    let hash = sums::expected(&sums_text, &name)?;
    Ok((hash, key))
}

/// Downloads, verifies and installs `release` over `target` (see the crate docs). `allow_downgrade` permits a release that is not
/// newer. `progress(done, total)` is called while downloading; setting `cancel` stops before the swap.
pub fn install(
    cfg: &Config,
    release: &Release,
    target: &Target,
    allow_downgrade: bool,
    progress: net::Progress<'_>,
    cancel: &AtomicBool,
) -> Result<Installed> {
    let path = match target {
        Target::AppImage(p) => p.clone(),
        Target::Elsewhere(e) => return Err(e.clone()),
    };
    if !cfg.can_install() {
        return Err(Error::new(
            ErrorKind::NoTrustedKeys,
            "this build trusts no release key, so it installs nothing; download the release by hand",
        ));
    }
    if relation(&cfg.current_version, &release.version)? != Relation::Newer && !allow_downgrade {
        return Err(Error::new(
            ErrorKind::NotNewer,
            format!(
                "{} is not newer than {}",
                release.version, cfg.current_version
            ),
        ));
    }
    let asset = release.asset.clone().ok_or_else(|| {
        Error::new(
            ErrorKind::NoAsset,
            format!("the release has no file named like {}", cfg.asset_pattern),
        )
    })?;
    let _busy = BusyGuard::take(&path)?;
    install::writable(&path)?;
    let (expected, key) = verified_hash(cfg, release, &asset)?;
    // The version named in the signed list (through the file name) must be newer than the running one, whatever the tag says.
    let signed = cfg.version_of_asset(&asset.name).ok_or_else(|| {
        Error::new(
            ErrorKind::NoAsset,
            format!("{} does not name a version", asset.name),
        )
    })?;
    let running = Version::parse(&cfg.current_version).ok_or_else(|| {
        Error::new(
            ErrorKind::BadResponse,
            format!(
                "the running version `{}` is not a version",
                cfg.current_version
            ),
        )
    })?;
    if signed <= running && !allow_downgrade {
        return Err(Error::new(
            ErrorKind::NotNewer,
            format!(
                "the signed file is version {signed}, not newer than {}",
                cfg.current_version
            ),
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::new(ErrorKind::Cancelled, "cancelled"));
    }
    let new = install::new_path(&path);
    let got = net::download(&asset.url, cfg.plain(), &new, asset.size, progress, cancel)?;
    if got != expected {
        let _ = std::fs::remove_file(&new);
        return Err(Error::new(
            ErrorKind::Checksum,
            format!("{} does not match SHA256SUMS", asset.name),
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&new);
        return Err(Error::new(ErrorKind::Cancelled, "cancelled"));
    }
    let old = install::swap(&path, &new)?;
    Ok(Installed {
        path,
        old,
        version: release.version.clone(),
        key,
    })
}

/// JSON for an error (`ok: false`, `code`, `error`).
pub fn error_json(e: &Error) -> Json {
    json!({"ok": false, "code": e.kind.code(), "error": e.detail})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feeds_and_relations() {
        let g = Feed::github("Org", "App");
        assert_eq!(g.base(), "https://api.github.com/repos/Org/App");
        assert_eq!(g.page(), "https://github.com/Org/App/releases/latest");
        assert_eq!(
            Feed::Url("http://127.0.0.1:9/repos/o/r/".into()).base(),
            "http://127.0.0.1:9/repos/o/r"
        );
        assert_eq!(relation("0.1.0", "0.1.1").unwrap(), Relation::Newer);
        assert_eq!(
            relation("26.11.1-alpha", "26.11.1").unwrap(),
            Relation::Newer
        );
        assert_eq!(
            relation("26.11.1", "26.11.1-alpha").unwrap(),
            Relation::Older
        );
        assert_eq!(relation("v1.0", "1.0.0").unwrap(), Relation::Same);
        assert!(relation("dev", "1.0").is_err());
    }

    #[test]
    fn the_program_config_names_its_repository_and_trusts_the_release_key() {
        let c = Config::vecpixel("26.11.1-alpha");
        assert_eq!(
            c.feed.page(),
            "https://github.com/Norse-Software/NorseVecPixel/releases/latest"
        );
        assert!(release::glob(
            &c.asset_pattern,
            "NorseVecpixel-26.11.1-alpha-x86_64.AppImage"
        ));
        assert!(c.prerelease, "an alpha looks at pre-releases too");
        assert!(!Config::vecpixel("26.11.1").prerelease);
        assert!(
            c.can_install(),
            "release-keys.txt holds the public release key"
        );
        assert!(c.keys.ids().any(|id| id == "norse-2026-11"));
    }

    #[test]
    fn the_asset_name_binds_the_version_and_plain_http_is_for_local_feeds_only() {
        let mut c = Config::vecpixel("26.11.1-alpha");
        assert_eq!(
            c.asset_name("26.12.1").as_deref(),
            Some("NorseVecpixel-26.12.1-x86_64.AppImage")
        );
        assert_eq!(
            c.version_of_asset("NorseVecpixel-26.11.1-alpha-x86_64.AppImage"),
            Version::parse("26.11.1-alpha")
        );
        assert_eq!(c.version_of_asset("NorseVecpixel-x-x86_64.AppImage"), None);
        assert_eq!(c.plain(), net::Plain::Refused, "GitHub is HTTPS only");
        c.feed = Feed::Url("http://127.0.0.1:9/repos/o/r".into());
        assert_eq!(c.plain(), net::Plain::Loopback, "a local test feed");
        c.asset_pattern = "A-*-*.AppImage".into();
        assert_eq!(c.asset_name("1.0"), None);
    }

    #[test]
    fn an_old_signed_file_under_a_new_tag_is_refused_before_any_request() {
        // A GitHub feed whose (compromised) answer names version 99 but carries the AppImage of an older release.
        let cfg = Config::vecpixel("26.11.1-alpha");
        let asset = |name: &str| Asset {
            name: name.into(),
            url: "https://example.invalid/a".into(),
            size: 1,
        };
        let release = Release {
            version: "99.0.0".into(),
            tag: "v99.0.0".into(),
            name: String::new(),
            notes: String::new(),
            page_url: String::new(),
            prerelease: false,
            asset: None,
            sums: None,
            sig: None,
        };
        let old = asset("NorseVecpixel-26.11.1-alpha-x86_64.AppImage");
        let e = verified_hash(&cfg, &release, &old).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NoAsset, "{e}");
        assert!(
            e.detail.contains("NorseVecpixel-99.0.0-x86_64.AppImage"),
            "{e}"
        );
    }
}
