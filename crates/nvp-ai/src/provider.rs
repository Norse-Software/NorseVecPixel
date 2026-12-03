//! What a provider is and the plain data that goes in and out of it.

/// What an AI action can do (the UI only offers what the provider supports).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    TextToImage,
    RemoveBackground,
    /// A picture goes in, words come out.
    DescribeImage,
    /// A picture and an instruction go in, a changed picture comes out.
    EditImage,
    /// Fill an area (a mask) with something new.
    Inpaint,
    /// Take away what is inside a mask.
    EraseObject,
    /// A bigger picture with more detail.
    Upscale,
    /// Make the picture bigger by drawing on beyond its edges.
    Outpaint,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::TextToImage => "Text to image",
            Action::RemoveBackground => "Remove background",
            Action::DescribeImage => "Describe image",
            Action::EditImage => "Edit image",
            Action::Inpaint => "Fill area",
            Action::EraseObject => "Erase area",
            Action::Upscale => "Upscale",
            Action::Outpaint => "Extend picture",
        }
    }
}

/// What the program shows about a provider.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderInfo {
    /// Stable name used in settings and for the key (`openai`).
    pub id: &'static str,
    pub name: &'static str,
    pub actions: &'static [Action],
    /// A local server needs no key.
    pub needs_key: bool,
    pub default_endpoint: &'static str,
    pub default_model: &'static str,
    /// The model used to look at pictures (empty when the provider cannot).
    pub default_vision_model: &'static str,
}

/// Where and with which model a provider is used; the user can change both.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderConfig {
    pub endpoint: String,
    /// The model that makes pictures.
    pub model: String,
    /// The model that looks at a picture and writes about it.
    pub vision_model: String,
    /// The text of a workflow file the user chose (ComfyUI), if any.
    pub workflow: Option<String>,
}

impl ProviderConfig {
    pub fn defaults(info: &ProviderInfo) -> Self {
        Self {
            endpoint: info.default_endpoint.into(),
            model: info.default_model.into(),
            vision_model: info.default_vision_model.into(),
            workflow: None,
        }
    }
}

/// Which kind of change a picture edit asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Instruct,
    Inpaint,
    Erase,
    Upscale,
    Outpaint,
}

impl EditKind {
    pub fn action(self) -> Action {
        match self {
            EditKind::Instruct => Action::EditImage,
            EditKind::Inpaint => Action::Inpaint,
            EditKind::Erase => Action::EraseObject,
            EditKind::Upscale => Action::Upscale,
            EditKind::Outpaint => Action::Outpaint,
        }
    }
}

/// A change to a picture. The pictures are PNG files.
#[derive(Clone, PartialEq)]
pub struct EditRequest {
    pub kind: EditKind,
    pub png: Vec<u8>,
    /// White = the part to change (fill, erase), black = keep.
    pub mask: Option<Vec<u8>>,
    /// The same area as a PNG whose alpha is 0 where the picture is to be changed (what some
    /// services want instead of a white-on-black mask).
    pub alpha_mask: Option<Vec<u8>>,
    pub prompt: String,
    /// Pixels to add at the left, right, top and bottom (outpaint).
    pub extend: [u32; 4],
}

// No picture bytes in a log.
impl std::fmt::Debug for EditRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "EditRequest {{ {:?}, {} bytes }}",
            self.kind,
            self.png.len()
        )
    }
}

/// What the user asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum AiRequest {
    TextToImage {
        prompt: String,
        /// Pixels, square sides the provider accepts (for example 1024).
        width: u32,
        height: u32,
    },
    RemoveBackground {
        /// The layer as a PNG file.
        png: Vec<u8>,
    },
    /// A change to a picture.
    Edit(EditRequest),
    /// Words about a picture.
    DescribeImage {
        /// The picture as a PNG file.
        png: Vec<u8>,
        /// What to write about it.
        question: String,
    },
}

impl AiRequest {
    pub fn action(&self) -> Action {
        match self {
            AiRequest::TextToImage { .. } => Action::TextToImage,
            AiRequest::RemoveBackground { .. } => Action::RemoveBackground,
            AiRequest::DescribeImage { .. } => Action::DescribeImage,
            AiRequest::Edit(e) => e.kind.action(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// One field of a `multipart/form-data` body.
#[derive(Clone, PartialEq)]
pub struct Part {
    pub name: String,
    /// Set for a file.
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

impl Part {
    pub fn text(name: &str, value: &str) -> Self {
        Self {
            name: name.into(),
            filename: None,
            content_type: None,
            data: value.as_bytes().to_vec(),
        }
    }

    pub fn file(name: &str, filename: &str, content_type: &str, data: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            filename: Some(filename.into()),
            content_type: Some(content_type.into()),
            data,
        }
    }
}

// The bytes of a picture would fill a log: say how many there are instead.
impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Part {{ {}: {} bytes }}", self.name, self.data.len())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    None,
    Json(String),
    Multipart(Vec<Part>),
}

/// Only letters, digits and `_ - .` may be in a field or file name that goes into a header line.
fn header_safe(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl Body {
    /// The `Content-Type` and the bytes of a multipart body (`None` for the other kinds, or for
    /// a name that could not be put in a header safely).
    pub fn encode_multipart(&self) -> Option<(String, Vec<u8>)> {
        let Body::Multipart(parts) = self else {
            return None;
        };
        let mut n = 0u32;
        let boundary = loop {
            let b = format!("----NorseVecpixelBoundary{n:08x}");
            if parts
                .iter()
                .all(|p| !p.data.windows(b.len()).any(|w| w == b.as_bytes()))
            {
                break b;
            }
            n += 1;
        };
        let mut out = Vec::new();
        for p in parts {
            if !header_safe(&p.name) || p.filename.as_deref().is_some_and(|f| !header_safe(f)) {
                return None;
            }
            out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            let mut disposition = format!("Content-Disposition: form-data; name=\"{}\"", p.name);
            if let Some(f) = &p.filename {
                disposition.push_str(&format!("; filename=\"{f}\""));
            }
            out.extend_from_slice(disposition.as_bytes());
            out.extend_from_slice(b"\r\n");
            if let Some(ct) = p.content_type.as_deref() {
                if ct.chars().any(|c| c.is_control()) {
                    return None;
                }
                out.extend_from_slice(format!("Content-Type: {ct}\r\n").as_bytes());
            }
            out.extend_from_slice(b"\r\n");
            out.extend_from_slice(&p.data);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        Some((format!("multipart/form-data; boundary={boundary}"), out))
    }
}

/// The ratio in `ratios` (name, width / height) closest to `width` : `height`.
pub fn nearest_ratio_in(ratios: &[(&'static str, f32)], width: u32, height: u32) -> &'static str {
    let want = width.max(1) as f32 / height.max(1) as f32;
    ratios
        .iter()
        .min_by(|a, b| (a.1 / want).ln().abs().total_cmp(&(b.1 / want).ln().abs()))
        .map_or("1:1", |r| r.0)
}

/// Like `check_endpoint`, for servers the user runs himself: a plain `http://` address on this
/// computer or on the local network (10.x, 192.168.x, 172.16-31.x, `.local`) is accepted too.
pub fn check_local_endpoint(endpoint: &str) -> Result<&str, AiError> {
    let e = endpoint.trim().trim_end_matches('/');
    if let Ok(ok) = check_endpoint(e) {
        return Ok(ok);
    }
    if parse_url(e).is_some_and(|u| !u.https && is_private_host(&u.host)) {
        Ok(e)
    } else {
        Err(AiError::Invalid(
            "the address must be https://, or a server on this computer or your own network".into(),
        ))
    }
}

/// The address a provider is asked to use: https, or a server on this computer.
pub fn check_endpoint(endpoint: &str) -> Result<&str, AiError> {
    let e = endpoint.trim().trim_end_matches('/');
    if parse_url(e).is_some_and(|u| u.https || is_loopback_host(&u.host)) {
        Ok(e)
    } else {
        Err(AiError::Invalid(
            "the address must start with https:// (or be a server on this computer)".into(),
        ))
    }
}

/// The parts of an address that decide where a request goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlParts {
    /// `https://` (else `http://`).
    pub https: bool,
    /// The host, lower case, without brackets (`::1` for `[::1]`).
    pub host: String,
    pub port: Option<u16>,
}

/// Reads the scheme and authority of `url` strictly: only `http://` and `https://`; no user info (`@`), no backslash, no white space
/// or control characters anywhere; a bracketed IPv6 host may only be followed by a port; a port is 1-5 digits that fit 16 bits; the
/// host is letters, digits, `-` and `.`. `None` for anything else, so `http://localhost.example.com` names the host
/// `localhost.example.com` and `http://127.0.0.1:80@example.com` is refused.
pub fn parse_url(url: &str) -> Option<UrlParts> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else {
        (false, url.strip_prefix("http://")?)
    };
    if url.contains('\\') || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(h) = authority.strip_prefix('[') {
        let (inside, after) = h.split_once(']')?;
        if inside.is_empty() || !inside.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
            return None;
        }
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p),
            None if after.is_empty() => None,
            None => return None,
        };
        (inside, port)
    } else {
        let (h, p) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if h.is_empty()
            || !h
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return None;
        }
        (h, p)
    };
    let port = match port {
        None => None,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            Some(p.parse::<u16>().ok()?)
        }
        Some(_) => return None,
    };
    Some(UrlParts {
        https,
        host: host.to_ascii_lowercase(),
        port,
    })
}

/// This computer: exactly `localhost`, `127.0.0.1` or `::1`.
pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// This computer or the local network: the loopback hosts, 10.x, 192.168.x, 172.16-31.x (four numbers each 0-255), or a name ending
/// in `.local`.
pub fn is_private_host(host: &str) -> bool {
    if is_loopback_host(host) {
        return true;
    }
    if host.len() > ".local".len() && host.ends_with(".local") && !host.starts_with('.') {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let mut o = [0u8; 4];
    for (slot, p) in o.iter_mut().zip(&parts) {
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        match p.parse::<u8>() {
            Ok(v) => *slot = v,
            Err(_) => return false,
        }
    }
    o[0] == 10 || (o[0] == 192 && o[1] == 168) || (o[0] == 172 && (16..=31).contains(&o[1]))
}

/// Plain `http://` to a server on this computer or the local network ([`is_private_host`]), read strictly ([`parse_url`]).
pub fn is_local_http(url: &str) -> bool {
    parse_url(url).is_some_and(|u| !u.https && is_private_host(&u.host))
}

/// A request ready to be sent. The key is inside `headers`, so this must never be logged.
#[derive(Clone, PartialEq)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

// No `Debug` that would print the headers (and with them the key).
impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HttpRequest {{ {:?} {} }}", self.method, self.url)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// What a provider answered.
#[derive(Clone, Debug, PartialEq)]
pub enum AiOutput {
    /// A picture file (PNG, JPEG or WebP).
    Image(Vec<u8>),
    /// A picture to be fetched (a second, key-less request).
    ImageUrl(String),
    /// Words (for `DescribeImage`).
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum AiError {
    /// The provider cannot do this.
    Unsupported(String),
    /// Something is missing or wrong in what was asked for (empty text, no key, bad address).
    Invalid(String),
    /// The network or the server could not be reached.
    Network(String),
    /// The key was refused (401/403).
    KeyRefused,
    /// Too many requests or no credit left (429).
    Limit(String),
    /// The provider answered with an error.
    Provider { status: u16, message: String },
    /// The answer was not what was expected.
    BadAnswer(String),
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::Unsupported(s) | AiError::Invalid(s) => write!(f, "{s}"),
            AiError::Network(s) => write!(f, "could not reach the service: {s}"),
            AiError::KeyRefused => write!(f, "the service did not accept the key"),
            AiError::Limit(s) => write!(f, "limit reached: {s}"),
            AiError::Provider { status, message } => {
                write!(f, "the service said {status}: {message}")
            }
            AiError::BadAnswer(s) => write!(f, "unexpected answer from the service: {s}"),
        }
    }
}

impl std::error::Error for AiError {}

/// A service the program can ask. Providers only turn requests into HTTP and answers into
/// pictures; they never send anything themselves.
pub trait Provider: Send + Sync {
    fn info(&self) -> &ProviderInfo;

    /// The HTTP request for `request`. `key` is `None` for providers that need none.
    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
    ) -> Result<HttpRequest, AiError>;

    /// The picture in an answer that came back with a success status.
    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError>;

    /// The request that asks which models are installed, for services that can say.
    fn models_request(&self, _config: &ProviderConfig, _key: Option<&str>) -> Option<HttpRequest> {
        None
    }

    /// The model names in the answer to `models_request`.
    fn parse_models(&self, _response: &HttpResponse) -> Vec<String> {
        Vec::new()
    }

    /// For services that need several requests (start a job, wait, fetch the result): runs the
    /// whole thing and returns `Some(answer)`; `None` (the default) means one request and one
    /// answer, which `run_any` handles with `build` and `parse`.
    fn run_flow(
        &self,
        _request: &AiRequest,
        _config: &ProviderConfig,
        _key: Option<&str>,
        _transport: &dyn crate::run::Transport,
    ) -> Option<Result<crate::run::Answer, AiError>> {
        None
    }

    /// The service's own words for an error answer, if the body holds them.
    fn error_message(&self, body: &[u8]) -> Option<String> {
        let v: serde_json::Value = serde_json::from_slice(body).ok()?;
        let m = v
            .pointer("/error/message")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("error"))?
            .as_str()?;
        Some(m.chars().take(300).collect())
    }

    /// Whether the picture fetch may follow a redirect to `url` (an `ImageUrl` answer whose server sends the picture elsewhere).
    /// Only https is ever followed; a provider that limits where it may connect (plugins) narrows it further.
    fn redirect_allowed(&self, url: &str) -> bool {
        parse_url(url).is_some_and(|u| u.https)
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn https_and_this_computer_are_accepted() {
        for ok in [
            "https://api.openai.com/v1",
            "https://api.example.com:8443/v1/",
            "http://localhost:11434",
            "http://127.0.0.1:8188",
            "http://[::1]:8080/x",
            "http://localhost",
        ] {
            assert!(check_endpoint(ok).is_ok(), "{ok}");
            assert!(check_local_endpoint(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn hosts_that_only_start_like_this_computer_and_user_info_tricks_are_refused() {
        for bad in [
            "http://localhost.attacker.com/v1",
            "http://127.0.0.1.attacker.com/v1",
            "http://localhost@attacker.com/v1",
            "http://127.0.0.1:80@attacker.com/v1",
            "http://192.168.1.1:80@attacker.com",
            "http://[::1]@attacker.com/",
            "http://[::1]attacker.com/",
            "http://localhost\\@attacker.com/",
            "http://127.0.0.1:99999/",
            "http://127.0.0.1:/",
            "http://127.0.0.1:8a/",
            "http://example.com/v1",
            "http:// localhost/",
            "ftp://localhost/",
            "https://user@api.example.com/",
        ] {
            assert!(check_endpoint(bad).is_err(), "{bad}");
            assert!(check_local_endpoint(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_local_network_is_read_by_whole_numbers_and_names() {
        for ok in [
            "http://192.168.1.20:11434",
            "http://10.0.0.5",
            "http://172.20.1.1:8188/",
            "http://studio.local:8188",
        ] {
            assert!(check_local_endpoint(ok).is_ok(), "{ok}");
            assert!(
                check_endpoint(ok).is_err(),
                "{ok}: only https or this computer"
            );
        }
        for bad in [
            "http://192.168.1.20.attacker.com",
            "http://10.0.0.5.nip.io",
            "http://172.32.0.1",
            "http://192.168.1.256",
            "http://192.168.1",
            "http://.local",
            "http://evil.com/.local",
            "http://local",
        ] {
            assert!(check_local_endpoint(bad).is_err(), "{bad}");
        }
        assert!(is_local_http("http://10.1.2.3:9/x"));
        assert!(!is_local_http("https://10.1.2.3/x"));
        assert!(!is_local_http("http://10.1.2.3@evil.com/x"));
    }
}
