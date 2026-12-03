//! AI services that come from plugins. A plugin only describes the request and reads the answer
//! (see `nvp_plugin::ai`); this adapter makes it look like any other `nvp_ai::Provider`, and it is
//! the one place that decides where a request may go: only to servers the user has allowed for
//! that plugin. Nothing is built, and no key is handed over, until at least one is allowed.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use nvp_ai::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Part, Provider,
    ProviderConfig, ProviderInfo,
};
use nvp_plugin::{BuildInput, Limits, Plugin, host_allowed, host_of};

/// The servers the user allowed, per plugin id. Set from the settings.
static APPROVED: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

/// Makes `allowed` (plugin id -> servers) the permissions in force.
pub fn set_approved(allowed: &BTreeMap<String, Vec<String>>) {
    if let Ok(mut g) = APPROVED.lock() {
        *g = Some(
            allowed
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
    }
}

fn approved(plugin_id: &str) -> Vec<String> {
    APPROVED
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(plugin_id).cloned()))
        .unwrap_or_default()
}

/// The id a plugin's service has in the program (settings, key store).
pub fn provider_id(plugin_id: &str, id: &str) -> String {
    format!("plugin.{plugin_id}.{id}")
}

/// For the id of a plugin's service (`plugin.<plugin>.<service>`): the servers the user allowed
/// that plugin to reach (what the confirmation window shows, because the plugin picks the address
/// only after Send). `None` for a service that is not a plugin's.
pub(crate) fn allowed_hosts_of(provider_id: &str) -> Option<Vec<String>> {
    let rest = provider_id.strip_prefix("plugin.")?;
    let (plugin, _) = rest.split_once('.')?;
    Some(approved(plugin))
}

fn action_of(name: &str) -> Option<Action> {
    Some(match name {
        "text_to_image" => Action::TextToImage,
        "remove_background" => Action::RemoveBackground,
        "describe_image" => Action::DescribeImage,
        "edit_image" => Action::EditImage,
        "inpaint" => Action::Inpaint,
        "erase_object" => Action::EraseObject,
        "upscale" => Action::Upscale,
        "outpaint" => Action::Outpaint,
        _ => return None,
    })
}

fn action_name(a: Action) -> &'static str {
    match a {
        Action::TextToImage => "text_to_image",
        Action::RemoveBackground => "remove_background",
        Action::DescribeImage => "describe_image",
        Action::EditImage => "edit_image",
        Action::Inpaint => "inpaint",
        Action::EraseObject => "erase_object",
        Action::Upscale => "upscale",
        Action::Outpaint => "outpaint",
    }
}

/// Text that lives as long as the program (the info of a provider wants `'static`; a plugin
/// reload leaks a few short strings, which is fine for the handful of services there can be).
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

pub struct PluginAi {
    plugin: Arc<Plugin>,
    local_id: String,
    plugin_id: String,
    info: ProviderInfo,
}

impl PluginAi {
    fn new(plugin: &Arc<Plugin>) -> Vec<PluginAi> {
        let Some(m) = plugin.manifest.as_ref().filter(|_| plugin.is_ready()) else {
            return Vec::new();
        };
        m.ai_providers
            .iter()
            .filter_map(|d| {
                let id = provider_id(&m.id, &d.id);
                // The id is used in the settings file, where names are cut at 40 characters.
                if id.len() > 40 {
                    return None;
                }
                let actions: Vec<Action> = d.actions.iter().filter_map(|a| action_of(a)).collect();
                Some(PluginAi {
                    plugin: plugin.clone(),
                    local_id: d.id.clone(),
                    plugin_id: m.id.clone(),
                    info: ProviderInfo {
                        id: leak(id),
                        name: leak(format!("{} (plugin)", d.name)),
                        actions: Vec::leak(actions),
                        needs_key: d.needs_key,
                        default_endpoint: leak(d.default_endpoint.clone()),
                        default_model: leak(d.default_model.clone()),
                        default_vision_model: leak(d.default_vision_model.clone()),
                    },
                })
            })
            .collect()
    }

    /// The servers this plugin said it contacts.
    fn declared(&self) -> Vec<String> {
        self.plugin
            .manifest
            .as_ref()
            .and_then(|m| m.ai_providers.iter().find(|p| p.id == self.local_id))
            .map(|p| p.hosts.clone())
            .unwrap_or_default()
    }
}

fn b64(bytes: &[u8]) -> String {
    nvp_core::base64::encode(bytes)
}

fn from_plugin(e: nvp_plugin::PluginError) -> AiError {
    AiError::Invalid(format!("the plugin failed: {e}"))
}

/// A header name and value that may be written into a request.
fn header_ok(name: &str, value: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 60
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        && !matches!(
            lower.as_str(),
            "host" | "content-length" | "transfer-encoding" | "connection" | "content-type"
        )
        && value.len() <= 4000
        && !value.chars().any(|c| c.is_control())
}

impl Provider for PluginAi {
    fn info(&self) -> &ProviderInfo {
        &self.info
    }

    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        let allowed = approved(&self.plugin_id);
        if allowed.is_empty() {
            return Err(AiError::Invalid(format!(
                "this plugin may not use the network yet: allow {} in the Plugins window",
                self.declared().join(", ")
            )));
        }
        let mut input = BuildInput {
            action: action_name(request.action()).into(),
            endpoint: config.endpoint.clone(),
            model: config.model.clone(),
            vision_model: config.vision_model.clone(),
            key: key.map(str::to_string),
            ..Default::default()
        };
        match request {
            AiRequest::TextToImage {
                prompt,
                width,
                height,
            } => {
                input.prompt = prompt.clone();
                input.width = *width;
                input.height = *height;
            }
            AiRequest::RemoveBackground { png } => input.png = Some(b64(png)),
            AiRequest::DescribeImage { png, question } => {
                input.png = Some(b64(png));
                input.prompt = question.clone();
            }
            AiRequest::Edit(e) => {
                input.png = Some(b64(&e.png));
                input.mask = e.mask.as_deref().map(b64);
                input.alpha_mask = e.alpha_mask.as_deref().map(b64);
                input.prompt = e.prompt.clone();
                input.extend = e.extend;
            }
        }
        let out = self
            .plugin
            .ai_build(&self.local_id, &input, &Limits::for_import())
            .map_err(from_plugin)?;
        if let Some(why) = out.error {
            return Err(AiError::Invalid(why.chars().take(300).collect()));
        }
        let url = out.url.trim().to_string();
        let local = host_of(&url).is_some_and(|h| h == "localhost" || h == "127.0.0.1");
        if !(url.starts_with("https://") || (local && url.starts_with("http://"))) {
            return Err(AiError::Invalid(
                "the plugin asked for an address that is not https".into(),
            ));
        }
        if !host_allowed(&url, &allowed) {
            return Err(AiError::Invalid(format!(
                "the plugin asked for {}, which you have not allowed",
                host_of(&url).unwrap_or_else(|| "an unknown server".into())
            )));
        }
        let method = match out.method.to_ascii_uppercase().as_str() {
            "GET" => Method::Get,
            "POST" | "" => Method::Post,
            other => {
                return Err(AiError::Invalid(format!(
                    "the plugin asked for method {other}"
                )));
            }
        };
        if out.headers.len() > 20 {
            return Err(AiError::Invalid(
                "the plugin asked for too many headers".into(),
            ));
        }
        for (n, v) in &out.headers {
            if !header_ok(n, v) {
                return Err(AiError::Invalid(format!(
                    "the header \"{n}\" is not allowed"
                )));
            }
        }
        let body = match (out.json, out.multipart) {
            (Some(_), Some(_)) => {
                return Err(AiError::Invalid("the plugin gave two kinds of body".into()));
            }
            (Some(j), None) => Body::Json(j),
            (None, Some(parts)) => {
                if parts.len() > 20 {
                    return Err(AiError::Invalid(
                        "the plugin gave too many form fields".into(),
                    ));
                }
                let mut v = Vec::new();
                for p in parts {
                    let data = match (&p.text, &p.data) {
                        (Some(t), None) => t.clone().into_bytes(),
                        (None, Some(d)) => nvp_core::base64::decode(d).ok_or_else(|| {
                            AiError::Invalid("a form field is not valid base64".into())
                        })?,
                        _ => {
                            return Err(AiError::Invalid(
                                "a form field needs `text` or `data`".into(),
                            ));
                        }
                    };
                    v.push(Part {
                        name: p.name,
                        filename: p.filename,
                        content_type: p.content_type,
                        data,
                    });
                }
                Body::Multipart(v)
            }
            (None, None) => Body::None,
        };
        Ok(HttpRequest {
            method,
            url,
            headers: out.headers,
            body,
        })
    }

    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        let out = self
            .plugin
            .ai_parse(
                &self.local_id,
                response.status,
                &response.body,
                &Limits::for_import(),
            )
            .map_err(from_plugin)?;
        if let Some(why) = out.error {
            return Err(AiError::BadAnswer(why.chars().take(300).collect()));
        }
        match (out.image, out.image_url, out.text) {
            (Some(i), None, None) => nvp_core::base64::decode(&i)
                .map(AiOutput::Image)
                .ok_or_else(|| AiError::BadAnswer("the picture is not valid base64".into())),
            (None, Some(u), None) => {
                if !u.starts_with("https://") || !host_allowed(&u, &approved(&self.plugin_id)) {
                    return Err(AiError::BadAnswer(
                        "the plugin pointed to a picture on a server you have not allowed".into(),
                    ));
                }
                Ok(AiOutput::ImageUrl(u))
            }
            (None, None, Some(t)) => Ok(AiOutput::Text(t)),
            _ => Err(AiError::BadAnswer(
                "the plugin must give exactly one of image, image_url or text".into(),
            )),
        }
    }

    /// A redirect of the picture fetch is followed only to an https server the user allowed for
    /// this plugin, like the first address.
    fn redirect_allowed(&self, url: &str) -> bool {
        url.starts_with("https://") && host_allowed(url, &approved(&self.plugin_id))
    }
}

/// Makes the AI services of `plugins` available to the AI windows.
pub fn register(plugins: &[Arc<Plugin>]) {
    let list: Vec<Arc<dyn Provider>> = plugins
        .iter()
        .flat_map(PluginAi::new)
        .map(|p| Arc::new(p) as Arc<dyn Provider>)
        .collect();
    nvp_ai::set_extra_providers(list);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_plugin::PluginHost;

    /// The permissions are global, so the tests that set them take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn plugin(tag: &str, build: &str, parse: &str) -> Arc<Plugin> {
        let esc = |s: &str| s.replace('\\', "\\5c").replace('"', "\\22");
        let wat = format!(
            r#"(module (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 65536))
  (data (i32.const 1024) "{b}") (data (i32.const 8192) "{p}")
  (func (export "nvp_abi_version") (result i32) i32.const 1)
  (func (export "nvp_alloc") (param $len i32) (result i32) (local $p i32)
    global.get $heap local.set $p
    local.get $p local.get $len i32.add global.set $heap local.get $p)
  (func (export "nvp_ai_build") (param i32 i32 i32) (result i64)
    i64.const {bl} i64.const 32 i64.shl i64.const 1024 i64.or)
  (func (export "nvp_ai_parse") (param i32 i32 i32) (result i64)
    i64.const {pl} i64.const 32 i64.shl i64.const 8192 i64.or))"#,
            b = esc(build),
            p = esc(parse),
            bl = build.len(),
            pl = parse.len()
        );
        let dir = std::env::temp_dir().join(format!("nvp-aiplugin-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"format":"norsevecpixel-plugin","manifest_version":1,"id":"ai-{tag}","name":"T","version":"1","wasm":"plugin.wasm",
                "ai_providers":[{{"id":"svc","name":"Svc","actions":["text_to_image"],"needs_key":true,
                "default_endpoint":"https://api.example.com","default_model":"m","hosts":["api.example.com"]}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("plugin.wasm"), wat::parse_str(wat).unwrap()).unwrap();
        let p = PluginHost::new().unwrap().load(&dir);
        assert!(p.is_ready(), "{:?}", p.status);
        let _ = std::fs::remove_dir_all(&dir);
        Arc::new(p)
    }

    fn ask(p: &PluginAi) -> Result<HttpRequest, AiError> {
        p.build(
            &AiRequest::TextToImage {
                prompt: "a cat".into(),
                width: 512,
                height: 512,
            },
            &ProviderConfig::defaults(p.info()),
            Some("secret-key"),
        )
    }

    #[test]
    fn a_plugin_service_only_reaches_servers_the_user_allowed() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let good = r#"{"method":"POST","url":"https://api.example.com/v1/x","headers":[["Authorization","Bearer k"]],"json":"{}"}"#;
        let p = plugin("a", good, r#"{"text":"hi"}"#);
        let ai = PluginAi::new(&p).pop().unwrap();
        assert_eq!(ai.info().id, "plugin.ai-a.svc");
        let mk = |h: &[&str]| {
            let mut m = BTreeMap::new();
            m.insert(
                "ai-a".to_string(),
                h.iter().map(|s| s.to_string()).collect(),
            );
            set_approved(&m);
        };
        mk(&[]);
        let e = ask(&ai).unwrap_err().to_string();
        assert!(e.contains("may not use the network"), "{e}");
        mk(&["other.org"]);
        assert!(ask(&ai).unwrap_err().to_string().contains("not allowed"));
        mk(&["api.example.com"]);
        let r = ask(&ai).unwrap();
        assert_eq!(r.url, "https://api.example.com/v1/x");
        assert_eq!(r.body, Body::Json("{}".into()));
        // The answer is read by the plugin.
        let out = ai
            .parse(&HttpResponse {
                status: 200,
                body: b"{}".to_vec(),
            })
            .unwrap();
        assert_eq!(out, AiOutput::Text("hi".into()));
        set_approved(&BTreeMap::new());
    }

    #[test]
    fn a_plugin_cannot_send_somewhere_else_or_with_odd_headers() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let cases = [
            (r#"{"url":"https://evil.com/x","json":"{}"}"#, "not allowed"),
            (
                r#"{"url":"http://api.example.com/x","json":"{}"}"#,
                "not https",
            ),
            (
                r#"{"url":"https://api.example.com@evil.com/x","json":"{}"}"#,
                "not allowed",
            ),
            (
                r#"{"url":"https://api.example.com/x","headers":[["Host","evil.com"]],"json":"{}"}"#,
                "not allowed",
            ),
            (
                r#"{"url":"https://api.example.com/x","method":"DELETE"}"#,
                "method",
            ),
            (r#"{"error":"no way"}"#, "no way"),
        ];
        for (i, (build, want)) in cases.iter().enumerate() {
            let tag = format!("b{i}");
            let p = plugin(&tag, build, r#"{}"#);
            let ai = PluginAi::new(&p).pop().unwrap();
            let mut m = BTreeMap::new();
            m.insert(format!("ai-{tag}"), vec!["api.example.com".to_string()]);
            set_approved(&m);
            let e = ask(&ai).unwrap_err().to_string();
            assert!(e.contains(want), "{build}: {e}");
        }
        // A picture address on another server is refused too.
        let p = plugin("c", r#"{}"#, r#"{"image_url":"https://evil.com/p.png"}"#);
        let ai = PluginAi::new(&p).pop().unwrap();
        let mut m = BTreeMap::new();
        m.insert("ai-c".to_string(), vec!["api.example.com".to_string()]);
        set_approved(&m);
        assert!(
            ai.parse(&HttpResponse {
                status: 200,
                body: vec![]
            })
            .is_err()
        );
        set_approved(&BTreeMap::new());
    }

    /// A picture address that redirects is followed only to an https server the user allowed,
    /// and the confirmation window can name exactly those servers.
    #[test]
    fn redirects_reach_only_the_allowed_servers_and_the_hosts_can_be_shown() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let p = plugin("r", r#"{}"#, r#"{}"#);
        let ai = PluginAi::new(&p).pop().unwrap();
        set_approved(&BTreeMap::new());
        assert!(!ai.redirect_allowed("https://api.example.com/p.png"));
        assert_eq!(allowed_hosts_of("plugin.ai-r.svc"), Some(Vec::new()));
        let mut m = BTreeMap::new();
        m.insert("ai-r".to_string(), vec!["example.com".to_string()]);
        set_approved(&m);
        assert!(ai.redirect_allowed("https://api.example.com/p.png"));
        assert!(!ai.redirect_allowed("http://api.example.com/p.png"));
        assert!(!ai.redirect_allowed("https://evil.com/p.png"));
        assert!(!ai.redirect_allowed("https://example.com@evil.com/p.png"));
        assert_eq!(
            allowed_hosts_of("plugin.ai-r.svc"),
            Some(vec!["example.com".to_string()])
        );
        assert_eq!(allowed_hosts_of("openai"), None);
        set_approved(&BTreeMap::new());
    }
}
