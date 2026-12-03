//! AI services written as plugins. The plugin never talks to the network: `nvp_ai_build` turns
//! what the user asked for (as JSON) into a description of one HTTP request, the PROGRAM sends
//! it (only to a server the user has allowed for this plugin), and `nvp_ai_parse` turns the
//! answer into a picture or words. Pictures travel as base64 text inside the JSON.
//!
//! `nvp_ai_build(index, ptr, len) -> i64` reads a [`BuildInput`] and answers a [`BuildOutput`];
//! `nvp_ai_parse(index, ptr, len) -> i64` reads a [`ParseInput`] and answers a [`ParseOutput`]
//! (`(len << 32) | ptr`, like the other data calls). `index` is the place of the service in the
//! manifest's `ai_providers`.

use crate::host::{Limits, Plugin, PluginError};
use serde::{Deserialize, Serialize};

/// Largest JSON answer from `nvp_ai_build` / `nvp_ai_parse` that is read.
pub const MAX_AI_JSON: usize = 96 * 1024 * 1024;

/// What the plugin gets for building a request. Its `Debug` shows no key and no picture data.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BuildInput {
    /// One of `manifest::AI_ACTIONS`.
    pub action: String,
    #[serde(default)]
    pub prompt: String,
    /// Wanted size of a new picture.
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// The picture as a PNG file, base64.
    #[serde(default)]
    pub png: Option<String>,
    /// The area to change as a white-on-black PNG, base64.
    #[serde(default)]
    pub mask: Option<String>,
    /// The same area as a PNG whose alpha is 0 where the picture is to be changed, base64.
    #[serde(default)]
    pub alpha_mask: Option<String>,
    /// Pixels to add at the left, right, top and bottom.
    #[serde(default)]
    pub extend: [u32; 4],
    pub endpoint: String,
    pub model: String,
    pub vision_model: String,
    /// The user's key for this service, if it needs one.
    #[serde(default)]
    pub key: Option<String>,
}

/// One field of a multipart body.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PartOut {
    pub name: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    /// Plain text value (use this or `data`).
    #[serde(default)]
    pub text: Option<String>,
    /// A file's bytes, base64.
    #[serde(default)]
    pub data: Option<String>,
}

/// The request the plugin wants sent. `method` is `GET` or `POST`. Its `Debug` shows header
/// names only (a header may carry the key) and no body.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BuildOutput {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// A JSON text body.
    #[serde(default)]
    pub json: Option<String>,
    #[serde(default)]
    pub multipart: Option<Vec<PartOut>>,
    /// Set when the plugin refuses the request (nothing is sent).
    #[serde(default)]
    pub error: Option<String>,
}

impl std::fmt::Debug for BuildInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = |o: &Option<String>| o.as_ref().map(String::len);
        f.debug_struct("BuildInput")
            .field("action", &self.action)
            .field("prompt_chars", &self.prompt.chars().count())
            .field("width", &self.width)
            .field("height", &self.height)
            .field("png_bytes", &len(&self.png))
            .field("mask_bytes", &len(&self.mask))
            .field("alpha_mask_bytes", &len(&self.alpha_mask))
            .field("extend", &self.extend)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("vision_model", &self.vision_model)
            .field("key", &self.key.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

impl std::fmt::Debug for BuildOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(n, _)| n.as_str()).collect();
        f.debug_struct("BuildOutput")
            .field("method", &self.method)
            // Without the query, which may carry a key.
            .field("url", &self.url.split(['?', '#']).next().unwrap_or(""))
            .field("header_names", &names)
            .field("json_bytes", &self.json.as_ref().map(String::len))
            .field("multipart_fields", &self.multipart.as_ref().map(Vec::len))
            .field("error", &self.error)
            .finish()
    }
}

/// What the plugin gets for reading the service's answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ParseInput {
    pub status: u16,
    /// The answer's bytes, base64.
    pub body: String,
}

/// What the plugin found in the answer: exactly one of the fields.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ParseOutput {
    /// A picture file (PNG, JPEG, WebP), base64.
    #[serde(default)]
    pub image: Option<String>,
    /// A picture to fetch (https only).
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Plugin {
    fn ai_index(&self, provider_id: &str) -> Result<usize, PluginError> {
        self.manifest
            .as_ref()
            .and_then(|m| m.ai_providers.iter().position(|p| p.id == provider_id))
            .ok_or_else(|| PluginError::Invalid(format!("no AI service \"{provider_id}\"")))
    }

    /// Asks the plugin for the HTTP request for `input`.
    pub fn ai_build(
        &self,
        provider_id: &str,
        input: &BuildInput,
        limits: &Limits,
    ) -> Result<BuildOutput, PluginError> {
        let index = self.ai_index(provider_id)?;
        let json = serde_json::to_vec(input).map_err(|e| PluginError::Invalid(e.to_string()))?;
        let out = self.call_data("nvp_ai_build", index, &json, limits)?;
        read_json(&out)
    }

    /// Asks the plugin what the answer holds.
    pub fn ai_parse(
        &self,
        provider_id: &str,
        status: u16,
        body: &[u8],
        limits: &Limits,
    ) -> Result<ParseOutput, PluginError> {
        let index = self.ai_index(provider_id)?;
        let input = ParseInput {
            status,
            body: nvp_core::base64::encode(body),
        };
        let json = serde_json::to_vec(&input).map_err(|e| PluginError::Invalid(e.to_string()))?;
        let out = self.call_data("nvp_ai_parse", index, &json, limits)?;
        read_json(&out)
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, PluginError> {
    if bytes.is_empty() {
        return Err(PluginError::Invalid("the plugin gave no answer".into()));
    }
    if bytes.len() > MAX_AI_JSON {
        return Err(PluginError::BadMemory("the answer is too big".into()));
    }
    serde_json::from_slice(bytes)
        .map_err(|e| PluginError::Invalid(format!("the plugin's answer is not valid: {e}")))
}

/// The server name in an `http(s)://` address (lower case, no port, user info or path);
/// `None` for anything that is not a plain address.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    if url.contains('\\') || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    // A bracketed host may only be followed by a port; a port is digits only.
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (inside, after) = stripped.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p),
            None if after.is_empty() => None,
            None => return None,
        };
        (inside, port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if port.is_some_and(|p| {
        p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err()
    }) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let plain = host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'));
    if host.is_empty() || !plain {
        None
    } else {
        Some(host)
    }
}

/// Whether `url`'s server is one of `allowed` (exactly, or a sub-domain of it).
pub fn host_allowed(url: &str, allowed: &[String]) -> bool {
    host_of(url).is_some_and(|h| {
        allowed
            .iter()
            .any(|a| h == *a || h.ends_with(&format!(".{a}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::PluginHost;

    #[test]
    fn debug_output_never_shows_the_key_or_header_values() {
        let input = BuildInput {
            action: "text_to_image".into(),
            png: Some("UElDVFVSRQ==".into()),
            key: Some("sk-secret-key-123".into()),
            ..Default::default()
        };
        let out = BuildOutput {
            method: "GET".into(),
            url: "https://api.example.com/v1/x?key=sk-secret-key-123".into(),
            headers: vec![("x-api-key".into(), "sk-secret-key-123".into())],
            json: Some(r#"{"k":"sk-secret-key-123"}"#.into()),
            ..Default::default()
        };
        for text in [format!("{input:?}"), format!("{out:?}")] {
            assert!(!text.contains("sk-secret-key-123"), "{text}");
            assert!(!text.contains("UElDVFVSRQ"), "{text}");
        }
        assert!(format!("{out:?}").contains("x-api-key"));
    }

    #[test]
    fn hosts_are_read_and_checked_strictly() {
        assert_eq!(
            host_of("https://API.example.com/v1/x?y=1"),
            Some("api.example.com".into())
        );
        assert_eq!(
            host_of("http://localhost:11434/api"),
            Some("localhost".into())
        );
        assert_eq!(host_of("https://user@evil.com/"), None);
        assert_eq!(host_of("ftp://example.com"), None);
        assert_eq!(host_of("https://"), None);
        assert_eq!(host_of("http://[::1]:8080/x"), Some("::1".into()));
        for bad in [
            "http://[::1]evil.com/x",
            "http://[::1]@evil.com/x",
            "https://example.com:443:1/x",
            "https://example.com:x/",
            "https://example.com\\@evil.com/",
            "https://exa mple.com/",
        ] {
            assert_eq!(host_of(bad), None, "{bad}");
        }
        let ok = vec!["example.com".to_string()];
        assert!(host_allowed("https://example.com/a", &ok));
        assert!(host_allowed("https://api.example.com/a", &ok));
        assert!(!host_allowed("https://evilexample.com/a", &ok));
        assert!(!host_allowed("https://example.com.evil.net/a", &ok));
        assert!(!host_allowed("https://example.com@evil.net/a", &ok));
        assert!(!host_allowed("https://other.org/", &[]));
    }

    const BUILD: &str = r#"{"method":"POST","url":"https://api.example.com/v1/make","headers":[["X-Test","1"]],"json":"{\"p\":1}"}"#;
    const PARSE: &str = r#"{"text":"a cat"}"#;

    fn wat() -> String {
        let esc = |s: &str| s.replace('\\', "\\5c").replace('"', "\\22");
        format!(
            r#"(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 65536))
  (data (i32.const 1024) "{b}")
  (data (i32.const 8192) "{p}")
  (func (export "nvp_abi_version") (result i32) i32.const 1)
  (func (export "nvp_alloc") (param $len i32) (result i32)
    (local $p i32)
    global.get $heap local.set $p
    local.get $p local.get $len i32.add global.set $heap
    local.get $p)
  (func (export "nvp_ai_build") (param i32 i32 i32) (result i64)
    i64.const {bl} i64.const 32 i64.shl i64.const 1024 i64.or)
  (func (export "nvp_ai_parse") (param i32 i32 i32) (result i64)
    i64.const {pl} i64.const 32 i64.shl i64.const 8192 i64.or))"#,
            b = esc(BUILD),
            p = esc(PARSE),
            bl = BUILD.len(),
            pl = PARSE.len()
        )
    }

    const MANIFEST: &str = r#"{"format":"norsevecpixel-plugin","manifest_version":1,"id":"ai-test","name":"AI test","version":"1.0","wasm":"plugin.wasm",
      "ai_providers":[{"id":"svc","name":"Test service","actions":["text_to_image","describe_image"],
      "needs_key":true,"default_endpoint":"https://api.example.com/v1","default_model":"m1",
      "hosts":["api.example.com"]}]}"#;

    fn load(manifest: &str) -> (std::path::PathBuf, Plugin) {
        let dir = std::env::temp_dir().join(format!("nvp-plugin-ai-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        std::fs::write(dir.join("plugin.wasm"), wat::parse_str(wat()).unwrap()).unwrap();
        let plugin = PluginHost::new().unwrap().load(&dir);
        (dir, plugin)
    }

    #[test]
    fn an_ai_plugin_builds_requests_and_reads_answers() {
        let (dir, plugin) = load(MANIFEST);
        assert_eq!(plugin.status, crate::Status::Ready, "{:?}", plugin.status);
        let m = plugin.manifest.as_ref().unwrap();
        assert_eq!(m.ai_providers[0].hosts, ["api.example.com"]);
        let input = BuildInput {
            action: "text_to_image".into(),
            prompt: "a cat".into(),
            ..Default::default()
        };
        let out = plugin.ai_build("svc", &input, &Limits::default()).unwrap();
        assert_eq!(out.url, "https://api.example.com/v1/make");
        assert_eq!(out.headers, [("X-Test".to_string(), "1".to_string())]);
        assert_eq!(out.json.as_deref(), Some("{\"p\":1}"));
        let parsed = plugin
            .ai_parse("svc", 200, b"{}", &Limits::default())
            .unwrap();
        assert_eq!(parsed.text.as_deref(), Some("a cat"));
        assert!(plugin.ai_build("nope", &input, &Limits::default()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_manifest_with_ai_services_needs_the_exports_and_sane_values() {
        // A module without the exports is refused.
        let dir = std::env::temp_dir().join(format!("nvp-plugin-ai2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), MANIFEST).unwrap();
        let bare = r#"(module (memory (export "memory") 1)
          (func (export "nvp_abi_version") (result i32) i32.const 1)
          (func (export "nvp_alloc") (param i32) (result i32) i32.const 16))"#;
        std::fs::write(dir.join("plugin.wasm"), wat::parse_str(bare).unwrap()).unwrap();
        let plugin = PluginHost::new().unwrap().load(&dir);
        assert!(
            matches!(plugin.status, crate::Status::Failed(_)),
            "{:?}",
            plugin.status
        );
        let _ = std::fs::remove_dir_all(&dir);

        for bad in [
            MANIFEST.replace("api.example.com\"]", "https://x.com\"]"),
            MANIFEST.replace("\"hosts\":[\"api.example.com\"]", "\"hosts\":[]"),
            MANIFEST.replace("text_to_image", "launch_missiles"),
            MANIFEST.replace(
                "\"actions\":[\"text_to_image\",\"describe_image\"]",
                "\"actions\":[]",
            ),
        ] {
            assert!(crate::Manifest::parse(&bad).is_err(), "{bad}");
        }
        assert!(crate::Manifest::parse(MANIFEST).is_ok());
    }
}
