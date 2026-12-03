//! Ollama, a model server on this computer (or the local network): `http://localhost:11434`.
//! Describing pictures goes through `POST /api/chat` with the picture in `images` (a vision
//! model such as llama3.2-vision, llava or qwen2.5vl). Text to image goes through the
//! experimental `POST /api/generate` of the image models Ollama has begun to offer; the picture
//! is looked for in the answer wherever it is (any long base64 text that decodes to a picture).
//! `GET /api/tags` lists the installed models. No key is used. Written from the published
//! descriptions; not tried against a running server from here.

use crate::openai::{MAX_PROMPT, clean_question, decode_base64, encode_base64};
use crate::provider::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Provider,
    ProviderConfig, ProviderInfo, check_local_endpoint,
};

pub struct Ollama;

const INFO: ProviderInfo = ProviderInfo {
    id: "ollama",
    name: "Ollama (on this computer)",
    actions: &[Action::DescribeImage, Action::TextToImage],
    needs_key: false,
    default_endpoint: "http://localhost:11434",
    default_model: "x/z-image-turbo",
    default_vision_model: "llama3.2-vision",
};

fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

/// A model name, as Ollama writes them (`llama3.2-vision:latest`, `x/z-image-turbo`).
fn model_ok(m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 100
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
}

/// The first string anywhere in the JSON that is a long base64 text of a picture.
fn find_base64_picture(v: &serde_json::Value, depth: u32) -> Option<Vec<u8>> {
    if depth > 6 {
        return None;
    }
    match v {
        serde_json::Value::String(s) if s.len() > 100 => decode_base64(s).filter(|b| is_picture(b)),
        serde_json::Value::Array(list) => {
            list.iter().find_map(|x| find_base64_picture(x, depth + 1))
        }
        serde_json::Value::Object(map) => {
            map.values().find_map(|x| find_base64_picture(x, depth + 1))
        }
        _ => None,
    }
}

impl Provider for Ollama {
    fn info(&self) -> &ProviderInfo {
        &INFO
    }

    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        _key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        let endpoint = check_local_endpoint(&config.endpoint)?;
        let (path, body) = match request {
            AiRequest::DescribeImage { png, question } => {
                let question = clean_question(question)?;
                let model = config.vision_model.trim();
                if !model_ok(model) {
                    return Err(AiError::Invalid(
                        "choose a model for looking at pictures".into(),
                    ));
                }
                (
                    "/api/chat",
                    serde_json::json!({
                        "model": model,
                        "stream": false,
                        "messages": [{
                            "role": "user",
                            "content": question,
                            "images": [encode_base64(png)],
                        }],
                    }),
                )
            }
            AiRequest::TextToImage {
                prompt,
                width,
                height,
            } => {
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
                let model = config.model.trim();
                if !model_ok(model) {
                    return Err(AiError::Invalid(
                        "choose a model that makes pictures".into(),
                    ));
                }
                (
                    "/api/generate",
                    serde_json::json!({
                        "model": model,
                        "prompt": prompt,
                        "stream": false,
                        "width": width,
                        "height": height,
                    }),
                )
            }
            AiRequest::RemoveBackground { .. } | AiRequest::Edit(_) => {
                return Err(AiError::Unsupported(
                    "this service cannot change pictures".into(),
                ));
            }
        };
        Ok(HttpRequest {
            method: Method::Post,
            url: format!("{endpoint}{path}"),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Body::Json(body.to_string()),
        })
    }

    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        let v: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|_| AiError::BadAnswer("the answer is not JSON".into()))?;
        if let Some(text) = v.pointer("/message/content").and_then(|t| t.as_str())
            && !text.trim().is_empty()
        {
            return Ok(AiOutput::Text(text.trim().to_string()));
        }
        if let Some(bytes) = find_base64_picture(&v, 0) {
            return Ok(AiOutput::Image(bytes));
        }
        Err(AiError::BadAnswer(
            "no picture or words in the answer".into(),
        ))
    }

    fn models_request(&self, config: &ProviderConfig, _key: Option<&str>) -> Option<HttpRequest> {
        let endpoint = check_local_endpoint(&config.endpoint).ok()?;
        Some(HttpRequest {
            method: Method::Get,
            url: format!("{endpoint}/api/tags"),
            headers: Vec::new(),
            body: Body::None,
        })
    }

    fn parse_models(&self, response: &HttpResponse) -> Vec<String> {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&response.body) else {
            return Vec::new();
        };
        v.get("models")
            .and_then(|m| m.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|m| m.get("name").and_then(|n| n.as_str()))
                    .filter(|n| model_ok(n))
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{fake::Fake, list_models, run, run_text};

    fn config() -> ProviderConfig {
        ProviderConfig::defaults(&INFO)
    }

    fn png() -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        v.extend_from_slice(&[9u8; 120]);
        v
    }

    fn ok(v: serde_json::Value) -> Result<HttpResponse, AiError> {
        Ok(HttpResponse {
            status: 200,
            body: v.to_string().into_bytes(),
        })
    }

    #[test]
    fn describing_uses_the_chat_endpoint_with_the_picture_in_images_and_needs_no_key() {
        let ask = AiRequest::DescribeImage {
            png: png(),
            question: " What is it? ".into(),
        };
        let r = Ollama.build(&ask, &config(), None).unwrap();
        assert_eq!(r.url, "http://localhost:11434/api/chat");
        assert!(r.headers.iter().all(|(k, _)| k != "Authorization"));
        let Body::Json(b) = &r.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "llama3.2-vision");
        assert_eq!(v["stream"], false);
        assert_eq!(v["messages"][0]["content"], "What is it?");
        assert_eq!(v["messages"][0]["images"][0], encode_base64(&png()));
        let t = Fake::new(vec![ok(
            serde_json::json!({"message": {"role": "assistant", "content": "A cat."}, "done": true}),
        )]);
        assert_eq!(
            run_text(&Ollama, &config(), None, &ask, &t).unwrap(),
            "A cat."
        );
    }

    #[test]
    fn a_picture_is_found_in_the_answer_wherever_it_is() {
        let ask = AiRequest::TextToImage {
            prompt: "a fox".into(),
            width: 512,
            height: 512,
        };
        let r = Ollama.build(&ask, &config(), None).unwrap();
        assert_eq!(r.url, "http://localhost:11434/api/generate");
        let Body::Json(b) = &r.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(
            (v["model"].as_str(), v["width"].as_u64()),
            (Some("x/z-image-turbo"), Some(512))
        );
        for shape in [
            serde_json::json!({"model": "m", "image": encode_base64(&png()), "done": true}),
            serde_json::json!({"images": [encode_base64(&png())]}),
        ] {
            let t = Fake::new(vec![ok(shape)]);
            assert_eq!(run(&Ollama, &config(), None, &ask, &t).unwrap(), png());
        }
        let t = Fake::new(vec![ok(serde_json::json!({"response": "", "done": true}))]);
        assert!(run(&Ollama, &config(), None, &ask, &t).is_err());
    }

    #[test]
    fn models_are_listed_and_odd_names_or_addresses_refused() {
        let t = Fake::new(vec![ok(serde_json::json!({"models": [
            {"name": "llava:latest"}, {"name": "x/z-image-turbo"}, {"name": "bad name!"}, {"name": "llava:latest"}]}))]);
        assert_eq!(
            list_models(&Ollama, &config(), None, &t).unwrap(),
            ["llava:latest", "x/z-image-turbo"]
        );
        let mut odd = config();
        odd.vision_model = "x; rm".into();
        let ask = AiRequest::DescribeImage {
            png: png(),
            question: "q".into(),
        };
        assert!(Ollama.build(&ask, &odd, None).is_err());
        odd = config();
        odd.endpoint = "http://example.com:11434".into();
        assert!(Ollama.build(&ask, &odd, None).is_err());
        odd.endpoint = "http://192.168.1.20:11434/".into();
        let r = Ollama.build(&ask, &odd, None).unwrap();
        assert_eq!(r.url, "http://192.168.1.20:11434/api/chat");
        let remove = AiRequest::RemoveBackground { png: png() };
        assert!(Ollama.build(&remove, &config(), None).is_err());
    }
}
