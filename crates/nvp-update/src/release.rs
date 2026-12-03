//! A release as the GitHub Releases API describes it (`GET /repos/<owner>/<repo>/releases/latest` or `/releases`), and the pieces of it
//! that matter here: the version (from the tag), the notes, the page, the AppImage for this app and the two checksum files.

use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::error::{Error, ErrorKind, Result};
use crate::version::Version;

/// The checksum list in a release.
pub const SUMS_NAME: &str = "SHA256SUMS";
/// Its signature.
pub const SIG_NAME: &str = "SHA256SUMS.sig";

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// The version from the tag (`v0.1.0-alpha.2` gives `0.1.0-alpha.2`).
    pub version: String,
    pub tag: String,
    /// The title of the release (may be empty).
    pub name: String,
    /// The release notes as written (Markdown); see [`plain_notes`].
    pub notes: String,
    /// The web page of the release.
    pub page_url: String,
    pub prerelease: bool,
    /// The AppImage that matches the app's file name pattern.
    pub asset: Option<Asset>,
    pub sums: Option<Asset>,
    pub sig: Option<Asset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

/// `*` matches any run of characters (also none); everything else must match exactly.
pub fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
        return false;
    };
    if parts.len() == 1 {
        return pattern == name;
    }
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = name.get(first.len()..name.len() - last.len()).unwrap_or("");
    for mid in parts.iter().skip(1).take(parts.len().saturating_sub(2)) {
        match rest.find(mid) {
            Some(i) => rest = rest.get(i + mid.len()..).unwrap_or(""),
            None => return false,
        }
    }
    true
}

impl Release {
    fn from_api(r: ApiRelease, pattern: &str) -> Option<Release> {
        let version = Version::parse(&r.tag_name)?.to_string();
        let find = |pred: &dyn Fn(&str) -> bool| {
            r.assets.iter().find(|a| pred(&a.name)).map(|a| Asset {
                name: a.name.clone(),
                url: a.browser_download_url.clone(),
                size: a.size,
            })
        };
        Some(Release {
            version,
            asset: find(&|n| glob(pattern, n)),
            sums: find(&|n| n == SUMS_NAME),
            sig: find(&|n| n == SIG_NAME),
            tag: r.tag_name,
            name: r.name.unwrap_or_default(),
            notes: r.body.unwrap_or_default(),
            page_url: r.html_url,
            prerelease: r.prerelease,
        })
    }

    /// One release object (`/releases/latest`).
    pub fn parse_latest(json: &[u8], pattern: &str) -> Result<Release> {
        let r: ApiRelease = serde_json::from_slice(json)
            .map_err(|e| Error::new(ErrorKind::BadResponse, format!("release: {e}")))?;
        if r.draft {
            return Err(Error::new(
                ErrorKind::NoRelease,
                "the latest release is a draft",
            ));
        }
        let tag = r.tag_name.clone();
        Release::from_api(r, pattern).ok_or_else(|| {
            Error::new(
                ErrorKind::BadResponse,
                format!("the release tag `{tag}` is not a version"),
            )
        })
    }

    /// A list of releases (`/releases`): the highest version that is not a draft (pre-releases only when `prerelease`).
    pub fn parse_list(json: &[u8], pattern: &str, prerelease: bool) -> Result<Release> {
        let list: Vec<ApiRelease> = serde_json::from_slice(json)
            .map_err(|e| Error::new(ErrorKind::BadResponse, format!("releases: {e}")))?;
        let mut best: Option<(Version, Release)> = None;
        for r in list {
            if r.draft || (r.prerelease && !prerelease) {
                continue;
            }
            let Some(rel) = Release::from_api(r, pattern) else {
                continue;
            };
            let Some(v) = Version::parse(&rel.version) else {
                continue;
            };
            if best.as_ref().is_none_or(|(b, _)| v > *b) {
                best = Some((v, rel));
            }
        }
        best.map(|(_, r)| r).ok_or_else(|| {
            Error::new(
                ErrorKind::NoRelease,
                "the repository has no published release",
            )
        })
    }

    /// The fields agents and the CLI see.
    pub fn to_json(&self, notes_chars: usize) -> Json {
        json!({
            "version": self.version,
            "tag": self.tag,
            "name": self.name,
            "notes": plain_notes(&self.notes, notes_chars),
            "page_url": self.page_url,
            "prerelease": self.prerelease,
            "asset": self.asset.as_ref().map(|a| json!({"name": a.name, "size": a.size})),
            "signed": self.sums.is_some() && self.sig.is_some(),
        })
    }
}

/// Release notes as short plain text: Markdown headings, emphasis, code marks, images and HTML comments removed, links kept as their text,
/// list items as `• `, blank lines squeezed, at most `max_chars` characters (cut at a word, with `…`).
pub fn plain_notes(md: &str, max_chars: usize) -> String {
    let mut text = String::new();
    let mut in_comment = false;
    let mut blank = false;
    for raw in md.lines() {
        let mut line = raw.trim_end().to_owned();
        if in_comment {
            match line.find("-->") {
                Some(i) => {
                    line = line.get(i + 3..).unwrap_or("").to_owned();
                    in_comment = false;
                }
                None => continue,
            }
        }
        while let Some(i) = line.find("<!--") {
            match line.get(i..).and_then(|r| r.find("-->")) {
                Some(j) => line.replace_range(i..i + j + 3, ""),
                None => {
                    line.truncate(i);
                    in_comment = true;
                }
            }
        }
        let t = line.trim_start();
        if t.starts_with("```") {
            continue;
        }
        let t = t.trim_start_matches('#').trim_start();
        let t = if let Some(rest) = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.strip_prefix("+ "))
        {
            format!("• {rest}")
        } else {
            t.to_owned()
        };
        let t = strip_inline(&t);
        if t.trim().is_empty() {
            if !text.is_empty() {
                blank = true;
            }
            continue;
        }
        if blank {
            text.push('\n');
            blank = false;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(t.trim());
    }
    if text.chars().count() <= max_chars {
        return text;
    }
    let cut: String = text.chars().take(max_chars).collect();
    let cut = match cut.rfind([' ', '\n']) {
        Some(i) if i > max_chars / 2 => cut.get(..i).unwrap_or("").to_owned(),
        _ => cut,
    };
    format!("{}…", cut.trim_end())
}

/// `![alt](url)` → nothing, `[text](url)` → `text`, `**`, `__`, `*`, `_` (around words) and `` ` `` removed.
fn strip_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let image = c == '!' && chars.get(i + 1) == Some(&'[');
        if c == '[' || image {
            let start = if image { i + 2 } else { i + 1 };
            if let Some(close) = chars
                .iter()
                .skip(start)
                .position(|&x| x == ']')
                .map(|p| p + start)
                && chars.get(close + 1) == Some(&'(')
                && let Some(end) = chars
                    .iter()
                    .skip(close + 2)
                    .position(|&x| x == ')')
                    .map(|p| p + close + 2)
            {
                if !image {
                    out.extend(chars.get(start..close).unwrap_or_default());
                }
                i = end + 1;
                continue;
            }
        }
        match c {
            '`' => {}
            '*' | '_' => {
                let prev = i.checked_sub(1).and_then(|p| chars.get(p)).copied();
                let next = chars.get(i + 1).copied();
                let inside_word = prev.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric);
                if inside_word {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_app_files() {
        let p = "NorseX-*-x86_64.AppImage";
        assert!(glob(p, "NorseX-0.1.0-x86_64.AppImage"));
        assert!(glob(p, "NorseX-26.11.1-alpha-x86_64.AppImage"));
        assert!(!glob(p, "NorseX-0.1.0-aarch64.AppImage"));
        assert!(!glob(p, "NorseY-0.1.0-x86_64.AppImage"));
        assert!(!glob(p, "NorseX-x86_64.AppImage.zsync"));
        assert!(glob("a*b*c", "a-b-c") && !glob("a*b*c", "a-c"));
        assert!(glob("exact", "exact") && !glob("exact", "exact2"));
    }

    fn api(tag: &str, pre: bool, draft: bool) -> Json {
        json!({"tag_name": tag, "name": format!("Release {tag}"), "body": "## New\n- **Faster** export", "html_url": format!("https://example.org/{tag}"),
               "draft": draft, "prerelease": pre,
               "assets": [{"name": format!("NorseX-{}-x86_64.AppImage", tag.trim_start_matches('v')), "browser_download_url": "https://example.org/a", "size": 10},
                          {"name": "SHA256SUMS", "browser_download_url": "https://example.org/s", "size": 1},
                          {"name": "SHA256SUMS.sig", "browser_download_url": "https://example.org/g", "size": 1}]})
    }

    #[test]
    fn reads_latest_and_lists() {
        let r = Release::parse_latest(
            api("v0.2.0", false, false).to_string().as_bytes(),
            "NorseX-*-x86_64.AppImage",
        )
        .unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(
            r.asset.as_ref().unwrap().name,
            "NorseX-0.2.0-x86_64.AppImage"
        );
        assert!(r.sums.is_some() && r.sig.is_some());
        assert_eq!(r.to_json(500)["notes"], "New\n• Faster export");
        let list = json!([
            api("v0.2.0", false, false),
            api("v0.3.0-alpha.1", true, false),
            api("v9.0.0", false, true),
            api("nightly", false, false)
        ]);
        let l = list.to_string();
        assert_eq!(
            Release::parse_list(l.as_bytes(), "NorseX-*", false)
                .unwrap()
                .version,
            "0.2.0"
        );
        assert_eq!(
            Release::parse_list(l.as_bytes(), "NorseX-*", true)
                .unwrap()
                .version,
            "0.3.0-alpha.1"
        );
        assert_eq!(
            Release::parse_list(b"[]", "x", true).unwrap_err().kind,
            ErrorKind::NoRelease
        );
        assert_eq!(
            Release::parse_latest(b"{}", "x").unwrap_err().kind,
            ErrorKind::BadResponse
        );
        assert_eq!(
            Release::parse_latest(api("v1.0.0", false, true).to_string().as_bytes(), "x")
                .unwrap_err()
                .kind,
            ErrorKind::NoRelease
        );
    }

    #[test]
    fn notes_become_short_plain_text() {
        let md = "# Example X 1.2\n\n<!-- internal -->Intro with [a link](https://x.org) and `code`.\n\n\n* one_two\n* __two__\n\n```\nlet x = 1;\n```\n![logo](l.png)\n";
        assert_eq!(
            plain_notes(md, 1000),
            "Example X 1.2\n\nIntro with a link and code.\n\n• one_two\n• two\n\nlet x = 1;"
        );
        let long = "word ".repeat(100);
        let short = plain_notes(&long, 40);
        assert!(
            short.ends_with('…') && short.chars().count() <= 41,
            "{short}"
        );
        assert_eq!(plain_notes("<!-- a\nb -->\nText", 100), "Text");
    }
}
