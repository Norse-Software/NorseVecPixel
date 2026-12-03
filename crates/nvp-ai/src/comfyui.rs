//! ComfyUI, a node-based image server run on this computer (`http://127.0.0.1:8188`): text to
//! image. A request is a job: `POST /prompt` queues a workflow (a graph of nodes in ComfyUI's
//! API format), `GET /history/<id>` is asked until the job has finished, and `GET /view?...`
//! fetches the picture it saved. The built-in workflow is the plain one (checkpoint, two text
//! encoders, empty latent, sampler, decoder, save); a workflow file saved from ComfyUI with
//! "Save (API Format)" can be used instead, with these words in its texts and numbers replaced:
//! `%PROMPT%`, `%MODEL%`, `%SEED%`, `%WIDTH%`, `%HEIGHT%`. No key is used. The model is the name
//! of an installed checkpoint (the "Find models" button asks ComfyUI for them). Written from
//! the published description of the API; not tried against a running ComfyUI from here.

use std::time::Duration;

use crate::openai::MAX_PROMPT;
use crate::provider::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Provider,
    ProviderConfig, ProviderInfo, check_local_endpoint,
};
use crate::run::{Answer, Transport};

pub struct ComfyUi {
    /// How long to wait between two looks at the job.
    pub poll: Duration,
    /// How many looks at most (then it is given up).
    pub max_polls: u32,
}

impl Default for ComfyUi {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(700),
            max_polls: 700,
        }
    }
}

const INFO: ProviderInfo = ProviderInfo {
    id: "comfyui",
    name: "ComfyUI (on this computer)",
    actions: &[Action::TextToImage],
    needs_key: false,
    default_endpoint: "http://127.0.0.1:8188",
    default_model: "",
    default_vision_model: "",
};

/// The biggest workflow file that is used.
pub const MAX_WORKFLOW_BYTES: usize = 1024 * 1024;

fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

/// `text` with everything outside letters, digits and `-_.~` written as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The plain text-to-image workflow.
fn built_in(prompt: &str, model: &str, seed: u64, w: u32, h: u32) -> serde_json::Value {
    serde_json::json!({
        "3": {"class_type": "KSampler", "inputs": {
            "seed": seed, "steps": 20, "cfg": 7.0, "sampler_name": "euler",
            "scheduler": "normal", "denoise": 1.0,
            "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0],
            "latent_image": ["5", 0]}},
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": model}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": w, "height": h, "batch_size": 1}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": prompt, "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry, low quality, watermark", "clip": ["4", 1]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "Norse Vecpixel", "images": ["8", 0]}},
    })
}

/// A workflow file's graph with the placeholders filled in.
fn from_file(
    text: &str,
    prompt: &str,
    model: &str,
    seed: u64,
    w: u32,
    h: u32,
) -> Result<serde_json::Value, AiError> {
    if text.len() > MAX_WORKFLOW_BYTES {
        return Err(AiError::Invalid("the workflow file is too big".into()));
    }
    let mut v: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| AiError::Invalid("the workflow file is not JSON".into()))?;
    let is_graph = v.as_object().is_some_and(|m| {
        !m.is_empty()
            && m.values()
                .all(|n| n.get("class_type").is_some_and(|c| c.is_string()))
    });
    if !is_graph {
        return Err(AiError::Invalid(
            "the workflow must be saved in ComfyUI's API format (Save (API Format))".into(),
        ));
    }
    fn walk(v: &mut serde_json::Value, p: &str, m: &str, seed: u64, w: u32, h: u32, depth: u32) {
        if depth > 12 {
            return;
        }
        match v {
            serde_json::Value::String(s) => match s.as_str() {
                "%SEED%" => *v = seed.into(),
                "%WIDTH%" => *v = w.into(),
                "%HEIGHT%" => *v = h.into(),
                _ => {
                    if s.contains('%') {
                        *s = s
                            .replace("%PROMPT%", p)
                            .replace("%MODEL%", m)
                            .replace("%SEED%", &seed.to_string())
                            .replace("%WIDTH%", &w.to_string())
                            .replace("%HEIGHT%", &h.to_string());
                    }
                }
            },
            serde_json::Value::Array(list) => list
                .iter_mut()
                .for_each(|x| walk(x, p, m, seed, w, h, depth + 1)),
            serde_json::Value::Object(map) => map
                .values_mut()
                .for_each(|x| walk(x, p, m, seed, w, h, depth + 1)),
            _ => {}
        }
    }
    walk(&mut v, prompt, model, seed, w, h, 0);
    Ok(v)
}

/// Whether `text` can be used as a workflow file (right size, JSON, API format).
pub fn check_workflow(text: &str) -> Result<(), AiError> {
    from_file(text, "x", "x", 1, 64, 64).map(|_| ())
}

/// A seed that differs from run to run.
fn fresh_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64)
        % 4_294_967_296
}

impl ComfyUi {
    /// The first request: queue the job.
    fn queue(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        seed: u64,
    ) -> Result<(HttpRequest, String), AiError> {
        let AiRequest::TextToImage {
            prompt,
            width,
            height,
        } = request
        else {
            return Err(AiError::Unsupported(
                "this service only makes pictures from text".into(),
            ));
        };
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err(AiError::Invalid(
                "write what the picture should show".into(),
            ));
        }
        if prompt.chars().count() > MAX_PROMPT {
            return Err(AiError::Invalid(format!(
                "the text is longer than {MAX_PROMPT} characters"
            )));
        }
        let endpoint = check_local_endpoint(&config.endpoint)?.to_string();
        let model = config.model.trim();
        let (w, h) = ((*width).clamp(64, 4096), (*height).clamp(64, 4096));
        let graph = match config.workflow.as_deref() {
            Some(file) => from_file(file, prompt, model, seed, w, h)?,
            None => {
                if model.is_empty() || model.len() > 200 || model.chars().any(|c| c.is_control()) {
                    return Err(AiError::Invalid(
                        "choose a checkpoint: press \"Find models\" and pick one".into(),
                    ));
                }
                built_in(prompt, model, seed, w, h)
            }
        };
        let body = serde_json::json!({"prompt": graph, "client_id": "norsevecpixel"});
        Ok((
            HttpRequest {
                method: Method::Post,
                url: format!("{endpoint}/prompt"),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: Body::Json(body.to_string()),
            },
            endpoint,
        ))
    }
}

/// What ComfyUI says is wrong with a job it refused.
fn queue_error(body: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return "no details".into();
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = v.pointer("/error/message").and_then(|m| m.as_str()) {
        parts.push(m.to_string());
    }
    if let Some(d) = v.pointer("/error/details").and_then(|m| m.as_str())
        && !d.is_empty()
    {
        parts.push(d.to_string());
    }
    if let Some(nodes) = v.get("node_errors").and_then(|n| n.as_object()) {
        for n in nodes.values().take(2) {
            if let Some(errs) = n.get("errors").and_then(|e| e.as_array()) {
                for e in errs.iter().take(2) {
                    if let Some(m) = e.get("message").and_then(|m| m.as_str()) {
                        let extra = e.get("details").and_then(|d| d.as_str()).unwrap_or("");
                        parts.push(format!("{m} {extra}").trim().to_string());
                    }
                }
            }
        }
    }
    if parts.is_empty() {
        "no details".into()
    } else {
        parts.join("; ").chars().take(300).collect()
    }
}

impl Provider for ComfyUi {
    fn info(&self) -> &ProviderInfo {
        &INFO
    }

    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        _key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        self.queue(request, config, fresh_seed()).map(|(r, _)| r)
    }

    fn parse(&self, _response: &HttpResponse) -> Result<AiOutput, AiError> {
        Err(AiError::BadAnswer(
            "this service answers in several steps".into(),
        ))
    }

    fn run_flow(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        _key: Option<&str>,
        transport: &dyn Transport,
    ) -> Option<Result<Answer, AiError>> {
        Some(self.flow(request, config, transport))
    }

    fn models_request(&self, config: &ProviderConfig, _key: Option<&str>) -> Option<HttpRequest> {
        let endpoint = check_local_endpoint(&config.endpoint).ok()?;
        Some(HttpRequest {
            method: Method::Get,
            url: format!("{endpoint}/object_info/CheckpointLoaderSimple"),
            headers: Vec::new(),
            body: Body::None,
        })
    }

    fn parse_models(&self, response: &HttpResponse) -> Vec<String> {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&response.body) else {
            return Vec::new();
        };
        v.pointer("/CheckpointLoaderSimple/input/required/ckpt_name/0")
            .and_then(|l| l.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|n| n.as_str())
                    .filter(|n| {
                        !n.is_empty() && n.len() <= 200 && !n.chars().any(|c| c.is_control())
                    })
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl ComfyUi {
    fn flow(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        transport: &dyn Transport,
    ) -> Result<Answer, AiError> {
        let (queue, endpoint) = self.queue(request, config, fresh_seed())?;
        let answer = transport.send(&queue)?;
        if !(200..=299).contains(&answer.status) {
            return Err(AiError::Provider {
                status: answer.status,
                message: queue_error(&answer.body),
            });
        }
        let id = serde_json::from_slice::<serde_json::Value>(&answer.body)
            .ok()
            .and_then(|v| {
                v.get("prompt_id")
                    .and_then(|i| i.as_str())
                    .map(String::from)
            })
            .filter(|i| !i.is_empty() && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            .ok_or_else(|| AiError::BadAnswer("ComfyUI did not name the job".into()))?;
        let get = |url: String| HttpRequest {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: Body::None,
        };
        for _ in 0..self.max_polls {
            let h = transport.send(&get(format!("{endpoint}/history/{id}")))?;
            if (200..=299).contains(&h.status)
                && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&h.body)
                && let Some(entry) = v.get(&id)
            {
                if entry.pointer("/status/status_str").and_then(|s| s.as_str()) == Some("error") {
                    return Err(AiError::Provider {
                        status: 500,
                        message: "ComfyUI stopped the job with an error (see its window)".into(),
                    });
                }
                if let Some(file) = first_output(entry) {
                    let url = format!(
                        "{endpoint}/view?filename={}&subfolder={}&type={}",
                        percent_encode(&file.0),
                        percent_encode(&file.1),
                        percent_encode(&file.2)
                    );
                    let picture = transport.send(&get(url))?;
                    if !(200..=299).contains(&picture.status) || !is_picture(&picture.body) {
                        return Err(AiError::BadAnswer(
                            "the picture could not be fetched from ComfyUI".into(),
                        ));
                    }
                    return Ok(Answer::Image(picture.body));
                }
            }
            std::thread::sleep(self.poll);
        }
        Err(AiError::Network(
            "ComfyUI took too long (the job may still be running in its window)".into(),
        ))
    }
}

/// (file name, subfolder, type) of the first picture a finished job saved.
fn first_output(entry: &serde_json::Value) -> Option<(String, String, String)> {
    let outputs = entry.get("outputs")?.as_object()?;
    let mut found: Vec<(String, String, String)> = Vec::new();
    for node in outputs.values() {
        for img in node.get("images").and_then(|i| i.as_array())? {
            let name = img.get("filename")?.as_str()?.to_string();
            let sub = img.get("subfolder").and_then(|s| s.as_str()).unwrap_or("");
            let kind = img.get("type").and_then(|s| s.as_str()).unwrap_or("output");
            found.push((name, sub.to_string(), kind.to_string()));
        }
    }
    // A saved picture is better than a preview.
    found
        .iter()
        .find(|f| f.2 == "output")
        .or_else(|| found.first())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{fake::Fake, list_models, run};

    fn quick() -> ComfyUi {
        ComfyUi {
            poll: Duration::ZERO,
            max_polls: 5,
        }
    }

    fn config() -> ProviderConfig {
        ProviderConfig {
            model: "sd_xl_base.safetensors".into(),
            ..ProviderConfig::defaults(&INFO)
        }
    }

    fn ask() -> AiRequest {
        AiRequest::TextToImage {
            prompt: " a red fox ".into(),
            width: 1024,
            height: 768,
        }
    }

    fn ok(v: serde_json::Value) -> Result<HttpResponse, AiError> {
        Ok(HttpResponse {
            status: 200,
            body: v.to_string().into_bytes(),
        })
    }

    fn png() -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        v.extend_from_slice(&[1u8; 20]);
        v
    }

    #[test]
    fn the_built_in_workflow_has_the_model_prompt_and_size() {
        let (req, endpoint) = quick().queue(&ask(), &config(), 42).unwrap();
        assert_eq!(endpoint, "http://127.0.0.1:8188");
        assert_eq!(req.url, "http://127.0.0.1:8188/prompt");
        let Body::Json(b) = &req.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        let g = &v["prompt"];
        assert_eq!(g["4"]["inputs"]["ckpt_name"], "sd_xl_base.safetensors");
        assert_eq!(g["6"]["inputs"]["text"], "a red fox");
        assert_eq!(g["5"]["inputs"]["width"], 1024);
        assert_eq!(g["5"]["inputs"]["height"], 768);
        assert_eq!(g["3"]["inputs"]["seed"], 42);
        // No model chosen: the user is told what to do and nothing is sent.
        let mut none = config();
        none.model = String::new();
        let e = quick().queue(&ask(), &none, 1).unwrap_err().to_string();
        assert!(e.contains("Find models"), "{e}");
    }

    #[test]
    fn a_workflow_file_gets_its_placeholders_filled_and_wrong_files_are_refused() {
        let file = r#"{
          "1": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "%MODEL%"}},
          "2": {"class_type": "CLIPTextEncode", "inputs": {"text": "photo of %PROMPT%, sharp"}},
          "3": {"class_type": "EmptyLatentImage", "inputs": {"width": "%WIDTH%", "height": "%HEIGHT%"}},
          "4": {"class_type": "KSampler", "inputs": {"seed": "%SEED%"}}
        }"#;
        let mut c = config();
        c.workflow = Some(file.into());
        let (req, _) = quick().queue(&ask(), &c, 7).unwrap();
        let Body::Json(b) = &req.body else { panic!() };
        let g: serde_json::Value = serde_json::from_str(b).unwrap();
        let g = &g["prompt"];
        assert_eq!(g["1"]["inputs"]["ckpt_name"], "sd_xl_base.safetensors");
        assert_eq!(g["2"]["inputs"]["text"], "photo of a red fox, sharp");
        assert_eq!(
            (
                g["3"]["inputs"]["width"].as_u64(),
                g["3"]["inputs"]["height"].as_u64()
            ),
            (Some(1024), Some(768))
        );
        assert_eq!(g["4"]["inputs"]["seed"], 7);
        for bad in [
            "not json",
            "[]",
            "{}",
            r#"{"1": {"inputs": {}}}"#,
            r#"{"nodes": [], "links": []}"#,
        ] {
            c.workflow = Some(bad.into());
            assert!(quick().queue(&ask(), &c, 7).is_err(), "{bad}");
        }
        c.workflow = Some("x".repeat(MAX_WORKFLOW_BYTES + 1));
        assert!(quick().queue(&ask(), &c, 7).is_err());
    }

    #[test]
    fn a_job_is_queued_waited_for_and_its_picture_fetched() {
        let done = serde_json::json!({"job-1": {"status": {"status_str": "success"},
            "outputs": {"9": {"images": [
                {"filename": "tmp preview.png", "subfolder": "", "type": "temp"},
                {"filename": "NorseVecpixel_00001_.png", "subfolder": "my dir", "type": "output"}]}}}});
        let t = Fake::new(vec![
            ok(serde_json::json!({"prompt_id": "job-1", "number": 1, "node_errors": {}})),
            ok(serde_json::json!({})),
            ok(serde_json::json!({})),
            ok(done),
            Ok(HttpResponse {
                status: 200,
                body: png(),
            }),
        ]);
        let got = run(&quick(), &config(), None, &ask(), &t).unwrap();
        assert_eq!(got, png());
        let sent = t.sent.lock().unwrap();
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[1].url, "http://127.0.0.1:8188/history/job-1");
        assert_eq!(
            sent[4].url,
            "http://127.0.0.1:8188/view?filename=NorseVecpixel_00001_.png&subfolder=my%20dir&type=output"
        );
    }

    #[test]
    fn refusals_failures_and_waiting_too_long_are_explained() {
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 400,
            body: br#"{"error":{"message":"Prompt outputs failed validation","details":""},
                "node_errors":{"4":{"errors":[{"message":"Value not in list","details":"ckpt_name: 'x' not in [...]"}]}}}"#
                .to_vec(),
        })]);
        let e = run(&quick(), &config(), None, &ask(), &t)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("Prompt outputs failed validation") && e.contains("Value not in list"),
            "{e}"
        );
        let t = Fake::new(vec![
            ok(serde_json::json!({"prompt_id": "j"})),
            ok(serde_json::json!({"j": {"status": {"status_str": "error"}, "outputs": {}}})),
        ]);
        assert!(run(&quick(), &config(), None, &ask(), &t).is_err());
        let mut answers = vec![ok(serde_json::json!({"prompt_id": "j"}))];
        answers.extend((0..5).map(|_| ok(serde_json::json!({}))));
        let e = run(&quick(), &config(), None, &ask(), &Fake::new(answers))
            .unwrap_err()
            .to_string();
        assert!(e.contains("too long"), "{e}");
        // A job name that is not plain is never put in an address.
        let t = Fake::new(vec![ok(serde_json::json!({"prompt_id": "../x?y"}))]);
        assert!(run(&quick(), &config(), None, &ask(), &t).is_err());
    }

    #[test]
    fn the_installed_checkpoints_are_listed() {
        let t = Fake::new(vec![ok(
            serde_json::json!({"CheckpointLoaderSimple": {"input": {"required": {
            "ckpt_name": [["b.safetensors", "a.safetensors"], {"tooltip": "x"}]}}}}),
        )]);
        assert_eq!(
            list_models(&quick(), &config(), None, &t).unwrap(),
            ["a.safetensors", "b.safetensors"]
        );
        assert_eq!(percent_encode("a b/ü"), "a%20b%2F%C3%BC");
    }
}
