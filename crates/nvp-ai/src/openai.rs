//! OpenAI-compatible image generation: `POST <endpoint>/images/generations`. Many services and
//! local servers use the same format, so the address and the model are settings.

use crate::provider::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Provider,
    ProviderConfig, ProviderInfo,
};

pub struct OpenAiCompatible;

const INFO: ProviderInfo = ProviderInfo {
    id: "openai",
    name: "OpenAI-compatible",
    actions: &[
        Action::TextToImage,
        Action::DescribeImage,
        Action::EditImage,
        Action::Inpaint,
    ],
    needs_key: true,
    default_endpoint: "https://api.openai.com/v1",
    default_model: "gpt-image-1",
    default_vision_model: "gpt-4o-mini",
};

/// The longest prompt that is sent (characters).
pub const MAX_PROMPT: usize = 4000;

impl Provider for OpenAiCompatible {
    fn info(&self) -> &ProviderInfo {
        &INFO
    }

    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        if let AiRequest::Edit(e) = request {
            use crate::provider::{EditKind, Part};
            let endpoint = crate::provider::check_endpoint(&config.endpoint)?;
            let prompt = e.prompt.trim();
            if prompt.is_empty() {
                return Err(AiError::Invalid(
                    "write what the picture should become".into(),
                ));
            }
            if prompt.chars().count() > MAX_PROMPT {
                return Err(AiError::Invalid(format!(
                    "the text is longer than {MAX_PROMPT} characters"
                )));
            }
            if !matches!(e.kind, EditKind::Instruct | EditKind::Inpaint) {
                return Err(AiError::Unsupported(
                    "this service edits by instruction or by filling an area".into(),
                ));
            }
            let model = config.model.trim();
            if model.is_empty() {
                return Err(AiError::Invalid("no model is chosen".into()));
            }
            if !e.png.starts_with(&[0x89, b'P', b'N', b'G']) {
                return Err(AiError::Invalid("the picture to send is not a PNG".into()));
            }
            let mut parts = vec![
                Part::file("image", "image.png", "image/png", e.png.clone()),
                Part::text("prompt", prompt),
                Part::text("model", model),
                Part::text("n", "1"),
            ];
            if e.kind == EditKind::Inpaint {
                let mask = e
                    .alpha_mask
                    .as_ref()
                    .filter(|m| m.starts_with(&[0x89, b'P', b'N', b'G']))
                    .ok_or_else(|| AiError::Invalid("select the area first".into()))?;
                parts.push(Part::file("mask", "mask.png", "image/png", mask.clone()));
            }
            let mut headers = Vec::new();
            if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
                headers.push(("Authorization".into(), format!("Bearer {}", k.trim())));
            }
            return Ok(HttpRequest {
                method: Method::Post,
                url: format!("{endpoint}/images/edits"),
                headers,
                body: Body::Multipart(parts),
            });
        }
        if let AiRequest::DescribeImage { png, question } = request {
            let endpoint = crate::provider::check_endpoint(&config.endpoint)?;
            let question = clean_question(question)?;
            let model = config.vision_model.trim();
            if model.is_empty() {
                return Err(AiError::Invalid(
                    "no model for looking at pictures is chosen".into(),
                ));
            }
            let body = serde_json::json!({
                "model": model,
                "max_tokens": 600,
                "messages": [{
                    "role": "user",
                    "content": [
                        {"type": "text", "text": question},
                        {"type": "image_url", "image_url": {
                            "url": format!("data:image/png;base64,{}", encode_base64(png))}},
                    ],
                }],
            });
            let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
            if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
                headers.push(("Authorization".into(), format!("Bearer {}", k.trim())));
            }
            return Ok(HttpRequest {
                method: Method::Post,
                url: format!("{endpoint}/chat/completions"),
                headers,
                body: Body::Json(body.to_string()),
            });
        }
        let AiRequest::TextToImage {
            prompt,
            width,
            height,
        } = request
        else {
            return Err(AiError::Unsupported(
                "this service is only used for text to image and describing pictures".into(),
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
        let endpoint = crate::provider::check_endpoint(&config.endpoint)?;
        if config.model.trim().is_empty() {
            return Err(AiError::Invalid("no model is chosen".into()));
        }
        let body = serde_json::json!({
            "model": config.model.trim(),
            "prompt": prompt,
            "n": 1,
            "size": format!("{width}x{height}"),
        });
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
            headers.push(("Authorization".into(), format!("Bearer {}", k.trim())));
        }
        Ok(HttpRequest {
            method: Method::Post,
            url: format!("{endpoint}/images/generations"),
            headers,
            body: Body::Json(body.to_string()),
        })
    }

    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        let v: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|_| AiError::BadAnswer("the answer is not JSON".into()))?;
        // A chat answer (describing a picture): the words of the first choice.
        if let Some(msg) = v.pointer("/choices/0/message/content") {
            let text = match msg {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Array(parts) => parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            return if text.trim().is_empty() {
                Err(AiError::BadAnswer("the answer has no words".into()))
            } else {
                Ok(AiOutput::Text(text.trim().to_string()))
            };
        }
        let first = v
            .pointer("/data/0")
            .ok_or_else(|| AiError::BadAnswer("no picture in the answer".into()))?;
        if let Some(b64) = first.get("b64_json").and_then(|x| x.as_str()) {
            let bytes = decode_base64(b64)
                .ok_or_else(|| AiError::BadAnswer("the picture data is damaged".into()))?;
            return Ok(AiOutput::Image(bytes));
        }
        if let Some(url) = first.get("url").and_then(|x| x.as_str()) {
            if !url.starts_with("https://") {
                return Err(AiError::BadAnswer(
                    "the picture address is not https".into(),
                ));
            }
            return Ok(AiOutput::ImageUrl(url.to_string()));
        }
        Err(AiError::BadAnswer("no picture in the answer".into()))
    }
}

/// Standard base64 with padding.
pub fn encode_base64(bytes: &[u8]) -> String {
    nvp_core::base64::encode(bytes)
}

/// What a vision model is asked: the question, kept to a sane length.
pub const MAX_QUESTION: usize = 2000;

/// The question as sent, or why it cannot be.
pub fn clean_question(q: &str) -> Result<&str, AiError> {
    let q = q.trim();
    if q.is_empty() {
        return Err(AiError::Invalid(
            "write what you want to know about the picture".into(),
        ));
    }
    if q.chars().count() > MAX_QUESTION {
        return Err(AiError::Invalid(format!(
            "the question is longer than {MAX_QUESTION} characters"
        )));
    }
    Ok(q)
}

/// Standard base64 (with or without padding, whitespace ignored). `None` for anything else.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    nvp_core::base64::decode(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{fake::Fake, run};

    fn config() -> ProviderConfig {
        ProviderConfig::defaults(&INFO)
    }

    fn ask(prompt: &str) -> AiRequest {
        AiRequest::TextToImage {
            prompt: prompt.into(),
            width: 1024,
            height: 1024,
        }
    }

    fn json(status: u16, v: serde_json::Value) -> Result<HttpResponse, AiError> {
        Ok(HttpResponse {
            status,
            body: v.to_string().into_bytes(),
        })
    }

    #[test]
    fn the_request_has_the_model_prompt_size_and_key() {
        let r = OpenAiCompatible
            .build(&ask(" a red fox "), &config(), Some("sk-secret"))
            .unwrap();
        assert_eq!(r.url, "https://api.openai.com/v1/images/generations");
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer sk-secret")
        );
        let Body::Json(b) = &r.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "gpt-image-1");
        assert_eq!(v["prompt"], "a red fox");
        assert_eq!(v["size"], "1024x1024");
        // The key never shows in a debug print of the request.
        assert!(!format!("{r:?}").contains("sk-secret"));
    }

    #[test]
    fn bad_input_is_refused_before_anything_is_sent() {
        let c = config();
        assert!(OpenAiCompatible.build(&ask("   "), &c, Some("k")).is_err());
        assert!(
            OpenAiCompatible
                .build(&ask(&"x".repeat(MAX_PROMPT + 1)), &c, Some("k"))
                .is_err()
        );
        let mut plain = c.clone();
        plain.endpoint = "http://example.com/v1".into();
        assert!(
            OpenAiCompatible
                .build(&ask("fox"), &plain, Some("k"))
                .is_err()
        );
        plain.endpoint = "http://localhost:1234/v1/".into();
        let r = OpenAiCompatible.build(&ask("fox"), &plain, None).unwrap();
        assert_eq!(r.url, "http://localhost:1234/v1/images/generations");
        assert!(r.headers.iter().all(|(k, _)| k != "Authorization"));
        let remove = AiRequest::RemoveBackground { png: vec![] };
        assert!(OpenAiCompatible.build(&remove, &c, Some("k")).is_err());
    }

    #[test]
    fn base64_is_decoded() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_base64("aGV s\nbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("").unwrap(), b"");
        assert!(decode_base64("aG*V").is_none());
    }

    #[test]
    fn a_picture_comes_back_as_bytes_or_through_a_second_fetch() {
        let t = Fake::new(vec![json(
            200,
            serde_json::json!({"data": [{"b64_json": "aGVsbG8="}]}),
        )]);
        let bytes = run(&OpenAiCompatible, &config(), Some("k"), &ask("fox"), &t).unwrap();
        assert_eq!(bytes, b"hello");

        let t = Fake::new(vec![
            json(
                200,
                serde_json::json!({"data": [{"url": "https://cdn.example/x.png"}]}),
            ),
            Ok(HttpResponse {
                status: 200,
                body: b"PNGDATA".to_vec(),
            }),
        ]);
        let bytes = run(&OpenAiCompatible, &config(), Some("k"), &ask("fox"), &t).unwrap();
        assert_eq!(bytes, b"PNGDATA");
        let sent = t.sent.lock().unwrap();
        assert_eq!(sent[1].method, Method::Get);
        assert!(
            sent[1].headers.is_empty(),
            "the key is not sent to the picture host"
        );
    }

    #[test]
    fn errors_are_explained_and_the_key_never_appears() {
        let key = "sk-very-secret";
        let cfg = config();
        let t = Fake::new(vec![json(
            401,
            serde_json::json!({"error": {"message": "bad key"}}),
        )]);
        assert_eq!(
            run(&OpenAiCompatible, &cfg, Some(key), &ask("fox"), &t),
            Err(AiError::KeyRefused)
        );
        let t = Fake::new(vec![json(
            429,
            serde_json::json!({"error": {"message": "slow down"}}),
        )]);
        assert_eq!(
            run(&OpenAiCompatible, &cfg, Some(key), &ask("fox"), &t),
            Err(AiError::Limit("slow down".into()))
        );
        let t = Fake::new(vec![json(
            400,
            serde_json::json!({"error": {"message": format!("invalid {key} given")}}),
        )]);
        let e = run(&OpenAiCompatible, &cfg, Some(key), &ask("fox"), &t).unwrap_err();
        assert!(!e.to_string().contains(key), "{e}");
        let t = Fake::new(vec![Err(AiError::Network(format!("failed for {key}")))]);
        let e = run(&OpenAiCompatible, &cfg, Some(key), &ask("fox"), &t).unwrap_err();
        assert!(!e.to_string().contains(key), "{e}");
        // No key saved: nothing is sent.
        let t = Fake::new(vec![]);
        assert!(run(&OpenAiCompatible, &cfg, None, &ask("fox"), &t).is_err());
        assert!(t.sent.lock().unwrap().is_empty());
        // Not JSON, or no picture in it.
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 200,
            body: b"<html>".to_vec(),
        })]);
        assert!(matches!(
            run(&OpenAiCompatible, &cfg, Some(key), &ask("fox"), &t),
            Err(AiError::BadAnswer(_))
        ));
    }

    #[test]
    fn base64_is_encoded_and_round_trips() {
        assert_eq!(encode_base64(b"hello"), "aGVsbG8=");
        assert_eq!(encode_base64(b"hell"), "aGVsbA==");
        assert_eq!(encode_base64(b""), "");
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(decode_base64(&encode_base64(&all)).unwrap(), all);
    }

    #[test]
    fn describing_a_picture_uses_the_chat_endpoint_with_a_data_address_and_reads_the_words() {
        let ask = AiRequest::DescribeImage {
            png: vec![0x89, b'P', b'N', b'G'],
            question: " What is it? ".into(),
        };
        let r = OpenAiCompatible
            .build(&ask, &config(), Some("sk-secret"))
            .unwrap();
        assert_eq!(r.url, "https://api.openai.com/v1/chat/completions");
        let Body::Json(b) = &r.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "gpt-4o-mini");
        let c = &v["messages"][0]["content"];
        assert_eq!(c[0]["text"], "What is it?");
        assert_eq!(
            c[1]["image_url"]["url"],
            format!(
                "data:image/png;base64,{}",
                encode_base64(&[0x89, b'P', b'N', b'G'])
            )
        );
        let t = Fake::new(vec![json(
            200,
            serde_json::json!({"choices": [{"message": {"content": " A fox. "}}]}),
        )]);
        let words =
            crate::run::run_text(&OpenAiCompatible, &config(), Some("k"), &ask, &t).unwrap();
        assert_eq!(words, "A fox.");
        let empty = Fake::new(vec![json(
            200,
            serde_json::json!({"choices": [{"message": {"content": ""}}]}),
        )]);
        assert!(
            crate::run::run_text(&OpenAiCompatible, &config(), Some("k"), &ask, &empty).is_err()
        );
    }

    #[test]
    fn edits_go_to_the_edits_endpoint_as_a_form_with_the_mask_as_alpha() {
        use crate::provider::{EditKind, EditRequest};
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let e = EditRequest {
            kind: EditKind::Inpaint,
            png: png.clone(),
            mask: Some(vec![0x89, b'P', b'N', b'G', 9]),
            alpha_mask: Some(vec![0x89, b'P', b'N', b'G', 7]),
            prompt: " a hat ".into(),
            extend: [0; 4],
        };
        let r = OpenAiCompatible
            .build(&AiRequest::Edit(e.clone()), &config(), Some("sk-secret"))
            .unwrap();
        assert_eq!(r.url, "https://api.openai.com/v1/images/edits");
        assert!(
            r.headers.iter().all(|(k, _)| k != "Content-Type"),
            "the form sets its own"
        );
        let (ct, body) = r.body.encode_multipart().unwrap();
        assert!(ct.starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        for field in [
            "name=\"image\"",
            "name=\"mask\"",
            "name=\"prompt\"",
            "name=\"model\"",
        ] {
            assert!(text.contains(field), "{field}");
        }
        assert!(
            body.windows(5).any(|w| w == [0x89, b'P', b'N', b'G', 7]),
            "the alpha mask is sent"
        );
        assert!(
            !body.windows(5).any(|w| w == [0x89, b'P', b'N', b'G', 9]),
            "not the white one"
        );
        assert!(!text.contains("sk-secret"));
        // An instruction edit has no mask; other kinds and empty text are refused.
        let mut plain = e.clone();
        plain.kind = EditKind::Instruct;
        plain.alpha_mask = None;
        assert!(
            OpenAiCompatible
                .build(&AiRequest::Edit(plain), &config(), Some("k"))
                .is_ok()
        );
        let mut no_mask = e.clone();
        no_mask.alpha_mask = None;
        assert!(
            OpenAiCompatible
                .build(&AiRequest::Edit(no_mask), &config(), Some("k"))
                .is_err()
        );
        let mut up = e.clone();
        up.kind = EditKind::Upscale;
        assert!(
            OpenAiCompatible
                .build(&AiRequest::Edit(up), &config(), Some("k"))
                .is_err()
        );
        let mut blank = e;
        blank.prompt = " ".into();
        assert!(
            OpenAiCompatible
                .build(&AiRequest::Edit(blank), &config(), Some("k"))
                .is_err()
        );
    }
}
