//! The real network sender, on `ureq` (blocking, TLS by rustls).
//!
//! * Every `https://` request goes through an agent that refuses plain http (`https_only`).
//! * Plain `http://` is sent only to this computer or the local network
//!   ([`crate::provider::is_local_http`], read strictly); any other plain address is refused here
//!   too, whatever the provider built.
//! * No agent follows redirects by itself. A request that carries headers (keys) or a body never
//!   follows one: the 3xx answer comes back as it is. Only a header-less https `GET` (the picture
//!   fetch of an `ImageUrl` answer) follows up to [`MAX_REDIRECTS`] hops, each one https and
//!   accepted by the caller's check ([`Transport::send_following`]; plugins only allow the servers
//!   the user ticked).

use std::time::Duration;

use crate::provider::{AiError, HttpRequest, HttpResponse, Method, is_local_http, parse_url};
use crate::run::Transport;

/// The most an answer may weigh (a picture as base64 text is a few MB).
const MAX_BODY: u64 = 64 * 1024 * 1024;
/// Redirect hops a picture fetch may follow.
pub const MAX_REDIRECTS: usize = 3;

pub struct Network {
    /// Requests to `https://` addresses (https only, no automatic redirects).
    https: ureq::Agent,
    /// Requests to this computer or the local network (plain http is fine, no redirects).
    local: ureq::Agent,
}

/// The address a `Location` header points to, seen from `base`: an absolute `https://`/`http://`
/// address, `//host/...` (same scheme as `base`) or `/path` (same server). Anything else (a
/// relative path, another scheme) gives `None`.
pub fn resolve_location(base: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.starts_with("https://") || location.starts_with("http://") {
        return Some(location.to_string());
    }
    let (scheme, rest) = base.split_once("://")?;
    if let Some(r) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{r}"));
    }
    if location.starts_with('/') {
        let authority = rest.split(['/', '?', '#']).next()?;
        return Some(format!("{scheme}://{authority}{location}"));
    }
    None
}

impl Default for Network {
    fn default() -> Self {
        Self::new()
    }
}

impl Network {
    pub fn new() -> Self {
        let https = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .https_only(true)
            .timeout_global(Some(Duration::from_secs(180)))
            .user_agent("Norse Vecpixel")
            .build()
            .into();
        let local = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(180)))
            .user_agent("Norse Vecpixel")
            .build()
            .into();
        Self { https, local }
    }

    /// The agent for `url`, or an error for an address that is neither https nor local http.
    fn agent_for(&self, url: &str) -> Result<&ureq::Agent, AiError> {
        match parse_url(url) {
            Some(u) if u.https => Ok(&self.https),
            Some(_) if is_local_http(url) => Ok(&self.local),
            _ => Err(AiError::Invalid(
                "refusing to send to an address that is not https (or a server on your own network)"
                    .into(),
            )),
        }
    }

    /// One request, no redirects followed.
    fn send_once(&self, request: &HttpRequest) -> Result<(HttpResponse, Option<String>), AiError> {
        let net = |e: ureq::Error| AiError::Network(e.to_string());
        let agent = self.agent_for(&request.url)?;
        let mut response = match request.method {
            Method::Get => {
                let mut r = agent.get(&request.url);
                for (k, v) in &request.headers {
                    r = r.header(k, v);
                }
                r.call().map_err(net)?
            }
            Method::Post => {
                let mut r = agent.post(&request.url);
                for (k, v) in &request.headers {
                    r = r.header(k, v);
                }
                match &request.body {
                    crate::provider::Body::Json(text) => r.send(text.as_str()).map_err(net)?,
                    crate::provider::Body::None => r.send_empty().map_err(net)?,
                    body @ crate::provider::Body::Multipart(_) => {
                        let (content_type, bytes) = body.encode_multipart().ok_or_else(|| {
                            AiError::Invalid("the request could not be made".into())
                        })?;
                        r.header("Content-Type", content_type)
                            .send(&bytes[..])
                            .map_err(net)?
                    }
                }
            }
        };
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(net)?;
        Ok((HttpResponse { status, body }, location))
    }
}

impl Transport for Network {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, AiError> {
        self.send_following(request, &|u| parse_url(u).is_some_and(|p| p.https))
    }

    fn send_following(
        &self,
        request: &HttpRequest,
        allow: &dyn Fn(&str) -> bool,
    ) -> Result<HttpResponse, AiError> {
        follow(request, allow, |r| self.send_once(r))
    }
}

/// Sends `request` with `once` (one request, its answer and `Location`), following redirects only
/// for a header-less https GET, at most [`MAX_REDIRECTS`] hops, each to an https address `allow`
/// accepts. Any other request gets its 3xx answer back as it is.
fn follow(
    request: &HttpRequest,
    allow: &dyn Fn(&str) -> bool,
    mut once: impl FnMut(&HttpRequest) -> Result<(HttpResponse, Option<String>), AiError>,
) -> Result<HttpResponse, AiError> {
    let followable = request.method == Method::Get
        && request.headers.is_empty()
        && matches!(request.body, crate::provider::Body::None)
        && parse_url(&request.url).is_some_and(|u| u.https);
    let mut current = request.clone();
    for hop in 0..=MAX_REDIRECTS {
        let (response, location) = once(&current)?;
        if !(300..=399).contains(&response.status) || !followable {
            return Ok(response);
        }
        if hop == MAX_REDIRECTS {
            break;
        }
        let next = location
            .and_then(|l| resolve_location(&current.url, &l))
            .ok_or_else(|| AiError::BadAnswer("a redirect without a usable address".into()))?;
        if !parse_url(&next).is_some_and(|u| u.https) || !allow(&next) {
            return Err(AiError::BadAnswer(format!(
                "the picture was redirected to {}, which is not allowed",
                parse_url(&next).map_or_else(|| "an unknown server".into(), |u| u.host)
            )));
        }
        current.url = next;
    }
    Err(AiError::Network("too many redirects".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{AiRequest, ProviderConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A one-answer HTTP server on this computer; gives back what it was sent.
    fn serve_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (status, body) = (status.to_string(), body.to_string());
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            // Read until the whole request (head and the body its length names) has come.
            loop {
                let n = conn.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len = text
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if got.len() >= head_end + 4 + len || n == 0 {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            conn.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&got).to_string()
        });
        (url, handle)
    }

    #[test]
    fn a_picture_request_goes_over_real_http_with_the_key_in_the_header_only() {
        let (url, server) = serve_once("200 OK", r#"{"data":[{"b64_json":"aGVsbG8="}]}"#);
        let provider = crate::openai::OpenAiCompatible;
        let config = ProviderConfig {
            endpoint: format!("{url}/v1"),
            model: "m".into(),
            ..Default::default()
        };
        let request = AiRequest::TextToImage {
            prompt: "a fox".into(),
            width: 512,
            height: 512,
        };
        let bytes = crate::run(
            &provider,
            &config,
            Some("sk-test-key"),
            &request,
            &Network::new(),
        )
        .unwrap();
        assert_eq!(bytes, b"hello");
        let seen = server.join().unwrap();
        assert!(seen.starts_with("POST /v1/images/generations"), "{seen}");
        assert!(
            seen.to_lowercase()
                .contains("authorization: bearer sk-test-key")
        );
        let body = seen.split("\r\n\r\n").nth(1).unwrap();
        assert!(body.contains("a fox") && !body.contains("sk-test-key"));
    }

    #[test]
    fn error_statuses_come_back_as_answers_and_redirects_are_not_followed() {
        let (url, server) = serve_once("401 Unauthorized", r#"{"error":{"message":"no"}}"#);
        let req = HttpRequest {
            method: Method::Post,
            url: format!("{url}/x"),
            headers: vec![],
            body: crate::provider::Body::Json("{}".into()),
        };
        let r = Network::new().send(&req).unwrap();
        assert_eq!(r.status, 401);
        server.join().unwrap();
        // A server that cannot be reached is a network error, not a panic.
        let dead = HttpRequest {
            url: "http://127.0.0.1:9/".into(),
            ..req
        };
        assert!(matches!(
            Network::new().send(&dead),
            Err(AiError::Network(_))
        ));
    }

    #[test]
    fn a_picture_goes_out_as_multipart_over_real_http() {
        let (url, server) = serve_once("200 OK", "{}");
        let provider = crate::stability::Stability;
        let config = ProviderConfig {
            endpoint: format!("{url}/v2beta/stable-image"),
            model: "core".into(),
            ..Default::default()
        };
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        png.extend_from_slice(b"PICTUREDATA");
        let request = AiRequest::RemoveBackground { png };
        // The fake server answers JSON without a picture, so the run ends in "bad answer"; what
        // matters here is what the server saw.
        let result = crate::run(
            &provider,
            &config,
            Some("sk-test-key"),
            &request,
            &Network::new(),
        );
        assert!(matches!(result, Err(AiError::BadAnswer(_))), "{result:?}");
        let seen = server.join().unwrap();
        assert!(
            seen.starts_with("POST /v2beta/stable-image/edit/remove-background"),
            "{seen}"
        );
        let lower = seen.to_lowercase();
        assert!(lower.contains("content-type: multipart/form-data; boundary="));
        assert!(lower.contains("authorization: bearer sk-test-key"));
        assert!(lower.contains("accept: image/*"));
        assert!(seen.contains("name=\"image\"; filename=\"layer.png\""));
        assert!(seen.contains("PICTUREDATA"));
        assert!(seen.contains("name=\"output_format\""));
    }

    fn get(url: &str, headers: Vec<(String, String)>) -> HttpRequest {
        HttpRequest {
            method: Method::Get,
            url: url.into(),
            headers,
            body: crate::provider::Body::None,
        }
    }

    #[test]
    fn a_redirect_is_never_followed_for_a_request_with_a_key() {
        // A local server answers 302 to another address; the request with a key header gets the
        // 302 back and nothing is sent to the other address.
        let (url, server) = serve_once("302 Found", "");
        let req = get(
            &format!("{url}/models"),
            vec![("x-api-key".into(), "sk-secret".into())],
        );
        let r = Network::new().send(&req).unwrap();
        assert_eq!(r.status, 302);
        server.join().unwrap();
        // The same with a picture fetch of a plain local address: not followed either.
        let (url, server) = serve_once("301 Moved Permanently", "");
        let r = Network::new()
            .send_following(&get(&format!("{url}/p.png"), vec![]), &|_| true)
            .unwrap();
        assert_eq!(r.status, 301);
        server.join().unwrap();
    }

    #[test]
    fn plain_http_to_a_server_off_the_local_network_is_refused_before_connecting() {
        for url in [
            "http://example.com/x",
            "http://localhost.attacker.com/x",
            "http://127.0.0.1:80@attacker.com/x",
            "ftp://localhost/x",
        ] {
            let r = Network::new().send(&get(url, vec![]));
            assert!(matches!(r, Err(AiError::Invalid(_))), "{url}: {r:?}");
        }
    }

    fn answer(
        status: u16,
        location: Option<&str>,
    ) -> Result<(HttpResponse, Option<String>), AiError> {
        Ok((
            HttpResponse {
                status,
                body: b"pic".to_vec(),
            },
            location.map(str::to_string),
        ))
    }

    #[test]
    fn a_picture_fetch_follows_only_https_redirects_the_caller_allows() {
        let allowed =
            |u: &str| crate::provider::parse_url(u).is_some_and(|p| p.host == "cdn.ok.com");
        // Allowed hop: followed to the end.
        let mut seen = Vec::new();
        let r = follow(&get("https://api.ok.com/p", vec![]), &allowed, |req| {
            seen.push(req.url.clone());
            if req.url.contains("cdn") {
                answer(200, None)
            } else {
                answer(302, Some("https://cdn.ok.com/p.png"))
            }
        })
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(seen, ["https://api.ok.com/p", "https://cdn.ok.com/p.png"]);
        // A hop to another server, to plain http, or a relative path to it: refused, never sent.
        for to in [
            "https://evil.com/p.png",
            "http://cdn.ok.com/p.png",
            "//evil.com/p.png",
            "https://cdn.ok.com@evil.com/p.png",
        ] {
            let mut sent = Vec::new();
            let r = follow(&get("https://api.ok.com/p", vec![]), &allowed, |req| {
                sent.push(req.url.clone());
                answer(302, Some(to))
            });
            assert!(matches!(r, Err(AiError::BadAnswer(_))), "{to}: {r:?}");
            assert_eq!(sent.len(), 1, "{to}");
        }
        // A request with a key header is not followed at all, whatever the target.
        let r = follow(
            &get(
                "https://api.ok.com/p",
                vec![("x-api-key".into(), "k".into())],
            ),
            &|_| true,
            |_| answer(302, Some("https://cdn.ok.com/p.png")),
        )
        .unwrap();
        assert_eq!(r.status, 302);
        // A loop ends.
        let r = follow(&get("https://cdn.ok.com/a", vec![]), &allowed, |_| {
            answer(302, Some("/a"))
        });
        assert!(matches!(r, Err(AiError::Network(_))), "{r:?}");
    }

    #[test]
    fn locations_are_resolved_against_the_current_address() {
        let b = "https://api.ok.com:8443/v1/x?y";
        assert_eq!(
            resolve_location(b, "/img/p.png").as_deref(),
            Some("https://api.ok.com:8443/img/p.png")
        );
        assert_eq!(
            resolve_location(b, "//cdn.ok.com/p").as_deref(),
            Some("https://cdn.ok.com/p")
        );
        assert_eq!(
            resolve_location(b, "https://x.com/p").as_deref(),
            Some("https://x.com/p")
        );
        assert_eq!(resolve_location(b, "p.png"), None);
        assert_eq!(resolve_location(b, "javascript:x"), None);
    }

    #[test]
    fn a_plain_http_get_on_this_computer_works_but_other_http_addresses_do_not() {
        let (url, server) = serve_once("200 OK", r#"{"models":[]}"#);
        let req = HttpRequest {
            method: Method::Get,
            url: format!("{url}/api/tags"),
            headers: vec![],
            body: crate::provider::Body::None,
        };
        let r = Network::new().send(&req).unwrap();
        assert_eq!(
            (r.status, r.body.as_slice()),
            (200, br#"{"models":[]}"#.as_slice())
        );
        let seen = server.join().unwrap();
        assert!(seen.starts_with("GET /api/tags"), "{seen}");
        // https is still what the picture fetch of a cloud service uses; a plain-http address
        // that is not answering is a network error, not a crash.
        let dead = HttpRequest {
            url: "http://127.0.0.1:9/x".into(),
            ..req
        };
        assert!(matches!(
            Network::new().send(&dead),
            Err(AiError::Network(_))
        ));
    }
}
