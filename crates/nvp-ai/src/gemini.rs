//! Google Gemini image models through the Interactions API (`POST <endpoint>/interactions`,
//! the key in the `x-goog-api-key` header): text to image. The address and the model are
//! settings (the model names change often; the default is the one the published image guide
//! names first). The answer is searched for the first picture (`type: image` with base64
//! `data`) wherever it is in the JSON, because the exact layout of an answer is not pinned
//! down in the guide; a text-only answer (a refusal or an explanation) is shown to the user.
//! Written from the published API description; not tried against the live service from here.

use crate::openai::{MAX_PROMPT, decode_base64};
use crate::provider::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Provider,
    ProviderConfig, ProviderInfo, check_endpoint, nearest_ratio_in,
};

pub struct Gemini;

const INFO: ProviderInfo = ProviderInfo {
    id: "gemini",
    name: "Google Gemini",
    actions: &[
        Action::TextToImage,
        Action::DescribeImage,
        Action::EditImage,
    ],
    needs_key: true,
    default_endpoint: "https://generativelanguage.googleapis.com/v1beta",
    default_model: "gemini-nano-banana-2.1",
    default_vision_model: "gemini-3.8-flash",
};

const RATIOS: [(&str, f32); 10] = [
    ("1:1", 1.0),
    ("3:2", 3.0 / 2.0),
    ("2:3", 2.0 / 3.0),
    ("3:4", 3.0 / 4.0),
    ("4:3", 4.0 / 3.0),
    ("4:5", 4.0 / 5.0),
    ("5:4", 5.0 / 4.0),
    ("9:16", 9.0 / 16.0),
    ("16:9", 16.0 / 9.0),
    ("21:9", 21.0 / 9.0),
];

fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

/// The first picture in the answer: an object with `"type": "image"` and base64 `data`, or the
/// older `inlineData.data` form, searched to a limited depth.
fn find_picture(v: &serde_json::Value, depth: u32) -> Option<Vec<u8>> {
    if depth > 8 {
        return None;
    }
    match v {
        serde_json::Value::Object(map) => {
            let is_image = map.get("type").and_then(|t| t.as_str()) == Some("image");
            if is_image
                && let Some(bytes) = map
                    .get("data")
                    .and_then(|d| d.as_str())
                    .and_then(decode_base64)
                    .filter(|b| is_picture(b))
            {
                return Some(bytes);
            }
            if let Some(bytes) = map
                .get("inlineData")
                .or_else(|| map.get("inline_data"))
                .and_then(|i| i.get("data"))
                .and_then(|d| d.as_str())
                .and_then(decode_base64)
                .filter(|b| is_picture(b))
            {
                return Some(bytes);
            }
            map.values().find_map(|x| find_picture(x, depth + 1))
        }
        serde_json::Value::Array(list) => list.iter().find_map(|x| find_picture(x, depth + 1)),
        _ => None,
    }
}

/// All the text the model wrote: the `text` blocks of its output steps (or of the whole answer
/// when no step is marked as the model's), or an `output_text` field.
fn model_words(v: &serde_json::Value) -> String {
    fn texts(v: &serde_json::Value, depth: u32, out: &mut Vec<String>) {
        if depth > 8 {
            return;
        }
        match v {
            serde_json::Value::Object(map) => {
                if map.get("type").and_then(|t| t.as_str()) == Some("text")
                    && let Some(t) = map.get("text").and_then(|t| t.as_str())
                    && !t.trim().is_empty()
                {
                    out.push(t.trim().to_string());
                }
                for x in map.values() {
                    texts(x, depth + 1, out);
                }
            }
            serde_json::Value::Array(list) => list.iter().for_each(|x| texts(x, depth + 1, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    match v.get("steps").and_then(|s| s.as_array()) {
        Some(steps)
            if steps
                .iter()
                .any(|s| s.get("type").and_then(|t| t.as_str()) == Some("model_output")) =>
        {
            for s in steps
                .iter()
                .filter(|s| s.get("type").and_then(|t| t.as_str()) == Some("model_output"))
            {
                texts(s, 0, &mut out);
            }
        }
        _ => texts(v, 0, &mut out),
    }
    if out.is_empty()
        && let Some(t) = v.get("output_text").and_then(|t| t.as_str())
    {
        out.push(t.trim().to_string());
    }
    out.join("\n")
}

/// The first piece of text in the answer (`type: text`), cut short.
fn find_text(v: &serde_json::Value, depth: u32) -> Option<String> {
    if depth > 8 {
        return None;
    }
    match v {
        serde_json::Value::Object(map) => {
            if map.get("type").and_then(|t| t.as_str()) == Some("text")
                && let Some(t) = map.get("text").and_then(|t| t.as_str())
                && !t.trim().is_empty()
            {
                return Some(t.chars().take(200).collect());
            }
            map.values().find_map(|x| find_text(x, depth + 1))
        }
        serde_json::Value::Array(list) => list.iter().find_map(|x| find_text(x, depth + 1)),
        _ => None,
    }
}

impl Provider for Gemini {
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
            use crate::provider::EditKind;
            if e.kind != EditKind::Instruct {
                return Err(AiError::Unsupported(
                    "this service edits by instruction only".into(),
                ));
            }
            let endpoint = check_endpoint(&config.endpoint)?;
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
            if !e.png.starts_with(&[0x89, b'P', b'N', b'G']) {
                return Err(AiError::Invalid("the picture to send is not a PNG".into()));
            }
            let model = config.model.trim();
            if model.is_empty()
                || !model
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(AiError::Invalid(
                    "the model name may only have letters, digits, - _ and .".into(),
                ));
            }
            let body = serde_json::json!({
                "model": model,
                "input": [
                    {"type": "text", "text": prompt},
                    {"type": "image", "mime_type": "image/png",
                     "data": crate::openai::encode_base64(&e.png)},
                ],
                "response_format": {"type": "image", "mime_type": "image/png"},
            });
            let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
            if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
                headers.push(("x-goog-api-key".into(), k.trim().to_string()));
            }
            return Ok(HttpRequest {
                method: Method::Post,
                url: format!("{endpoint}/interactions"),
                headers,
                body: Body::Json(body.to_string()),
            });
        }
        if let AiRequest::DescribeImage { png, question } = request {
            let endpoint = check_endpoint(&config.endpoint)?;
            let question = crate::openai::clean_question(question)?;
            let model = config.vision_model.trim();
            if model.is_empty()
                || !model
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(AiError::Invalid(
                    "the model name may only have letters, digits, - _ and .".into(),
                ));
            }
            let body = serde_json::json!({
                "model": model,
                "input": [
                    {"type": "text", "text": question},
                    {"type": "image", "mime_type": "image/png",
                     "data": crate::openai::encode_base64(png)},
                ],
            });
            let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
            if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
                headers.push(("x-goog-api-key".into(), k.trim().to_string()));
            }
            return Ok(HttpRequest {
                method: Method::Post,
                url: format!("{endpoint}/interactions"),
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
        let endpoint = check_endpoint(&config.endpoint)?;
        let model = config.model.trim();
        if model.is_empty()
            || !model
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(AiError::Invalid(
                "the model name may only have letters, digits, - _ and .".into(),
            ));
        }
        let body = serde_json::json!({
            "model": model,
            "input": [{"type": "text", "text": prompt}],
            "response_format": {
                "type": "image",
                "mime_type": "image/png",
                "aspect_ratio": nearest_ratio_in(&RATIOS, *width, *height),
            },
        });
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
            headers.push(("x-goog-api-key".into(), k.trim().to_string()));
        }
        Ok(HttpRequest {
            method: Method::Post,
            url: format!("{endpoint}/interactions"),
            headers,
            body: Body::Json(body.to_string()),
        })
    }

    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        let v: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|_| AiError::BadAnswer("the answer is not JSON".into()))?;
        if let Some(bytes) = find_picture(&v, 0) {
            return Ok(AiOutput::Image(bytes));
        }
        // Words of the model's own output (asked to look at a picture).
        let words = model_words(&v);
        if !words.is_empty() {
            return Ok(AiOutput::Text(words));
        }
        match find_text(&v, 0) {
            Some(text) => Err(AiError::BadAnswer(format!(
                "no picture came back, the service wrote: {text}"
            ))),
            None => Err(AiError::BadAnswer("no picture in the answer".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{fake::Fake, run};

    fn config() -> ProviderConfig {
        ProviderConfig::defaults(&INFO)
    }

    fn ask() -> AiRequest {
        AiRequest::TextToImage {
            prompt: " a lighthouse at dusk ".into(),
            width: 1920,
            height: 1080,
        }
    }

    /// base64 of the PNG signature plus a few bytes.
    const PNG_B64: &str = "iVBORw0KGgoAAAAN";

    #[test]
    fn the_request_has_the_model_prompt_ratio_and_the_key_in_a_header() {
        let r = Gemini
            .build(&ask(), &config(), Some("AIza-secret"))
            .unwrap();
        assert_eq!(
            r.url,
            "https://generativelanguage.googleapis.com/v1beta/interactions"
        );
        assert!(
            r.headers
                .contains(&("x-goog-api-key".into(), "AIza-secret".into()))
        );
        assert!(!r.url.contains("AIza"), "the key is never in the address");
        let Body::Json(b) = &r.body else { panic!() };
        assert!(!b.contains("AIza-secret"));
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "gemini-nano-banana-2.1");
        assert_eq!(v["input"][0]["type"], "text");
        assert_eq!(v["input"][0]["text"], "a lighthouse at dusk");
        assert_eq!(v["response_format"]["type"], "image");
        assert_eq!(v["response_format"]["aspect_ratio"], "16:9");
        assert!(!format!("{r:?}").contains("AIza-secret"));
    }

    #[test]
    fn bad_input_is_refused_before_anything_is_sent() {
        let c = config();
        let empty = AiRequest::TextToImage {
            prompt: "   ".into(),
            width: 1,
            height: 1,
        };
        assert!(Gemini.build(&empty, &c, Some("k")).is_err());
        let mut odd = c.clone();
        odd.model = "x/../y".into();
        assert!(Gemini.build(&ask(), &odd, Some("k")).is_err());
        odd = c.clone();
        odd.endpoint = "http://example.com/v1beta".into();
        assert!(Gemini.build(&ask(), &odd, Some("k")).is_err());
        let remove = AiRequest::RemoveBackground { png: vec![] };
        assert!(Gemini.build(&remove, &c, Some("k")).is_err());
        assert!(!INFO.actions.contains(&Action::RemoveBackground));
    }

    fn answer(v: serde_json::Value) -> Result<HttpResponse, AiError> {
        Ok(HttpResponse {
            status: 200,
            body: v.to_string().into_bytes(),
        })
    }

    #[test]
    fn the_picture_is_found_wherever_the_answer_keeps_it() {
        for shape in [
            serde_json::json!({"steps": [{"type": "model_output", "content": [
                {"type": "text", "text": "Here you go"},
                {"type": "image", "mime_type": "image/png", "data": PNG_B64}]}]}),
            serde_json::json!({"output_image": {"type": "image", "data": PNG_B64}}),
            serde_json::json!({"candidates": [{"content": {"parts": [
                {"inlineData": {"mimeType": "image/png", "data": PNG_B64}}]}}]}),
        ] {
            let t = Fake::new(vec![answer(shape.clone())]);
            let got = run(&Gemini, &config(), Some("k"), &ask(), &t).unwrap();
            assert!(got.starts_with(&[0x89, b'P', b'N', b'G']), "{shape}");
        }
    }

    #[test]
    fn a_text_only_answer_and_errors_are_explained() {
        let t = Fake::new(vec![answer(serde_json::json!({"steps": [
            {"type": "model_output", "content": [
                {"type": "text", "text": "I cannot make that picture."}]}]}))]);
        let e = run(&Gemini, &config(), Some("k"), &ask(), &t)
            .unwrap_err()
            .to_string();
        assert!(e.contains("I cannot make that picture."), "{e}");
        // Data that is not a picture is not taken for one.
        let t = Fake::new(vec![answer(
            serde_json::json!({"x": {"type": "image", "data": "aGVsbG8="}}),
        )]);
        assert!(matches!(
            run(&Gemini, &config(), Some("k"), &ask(), &t),
            Err(AiError::BadAnswer(_))
        ));
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 400,
            body: br#"{"error":{"code":400,"message":"API key not valid.","status":"INVALID_ARGUMENT"}}"#
                .to_vec(),
        })]);
        let e = run(&Gemini, &config(), Some("AIza-k"), &ask(), &t)
            .unwrap_err()
            .to_string();
        assert!(e.contains("API key not valid."), "{e}");
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 429,
            body: br#"{"error":{"message":"quota"}}"#.to_vec(),
        })]);
        assert_eq!(
            run(&Gemini, &config(), Some("k"), &ask(), &t),
            Err(AiError::Limit("quota".into()))
        );
    }

    #[test]
    fn describing_a_picture_sends_it_with_the_question_and_reads_the_models_words() {
        let ask = AiRequest::DescribeImage {
            png: vec![0x89, b'P', b'N', b'G'],
            question: "Describe it".into(),
        };
        let r = Gemini.build(&ask, &config(), Some("AIza-k")).unwrap();
        assert_eq!(
            r.url,
            "https://generativelanguage.googleapis.com/v1beta/interactions"
        );
        let Body::Json(b) = &r.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "gemini-3.8-flash");
        assert_eq!(v["input"][0]["text"], "Describe it");
        assert_eq!(v["input"][1]["type"], "image");
        assert_eq!(
            v["input"][1]["data"],
            crate::openai::encode_base64(&[0x89, b'P', b'N', b'G'])
        );
        // Only what the model wrote counts, not other steps (such as an echo of the question).
        let t = Fake::new(vec![answer(serde_json::json!({"steps": [
            {"type": "user_input", "content": [{"type": "text", "text": "Describe it"}]},
            {"type": "model_output", "content": [{"type": "text", "text": "A lighthouse."}]}]}))]);
        assert_eq!(
            crate::run::run_text(&Gemini, &config(), Some("k"), &ask, &t).unwrap(),
            "A lighthouse."
        );
        let t = Fake::new(vec![answer(serde_json::json!({"output_text": "Plain."}))]);
        assert_eq!(
            crate::run::run_text(&Gemini, &config(), Some("k"), &ask, &t).unwrap(),
            "Plain."
        );
    }

    #[test]
    fn an_instruction_edit_sends_the_text_and_the_picture_and_gets_a_picture() {
        use crate::provider::{EditKind, EditRequest};
        let e = EditRequest {
            kind: EditKind::Instruct,
            png: vec![0x89, b'P', b'N', b'G'],
            mask: None,
            alpha_mask: None,
            prompt: " make it night ".into(),
            extend: [0; 4],
        };
        let ask = AiRequest::Edit(e.clone());
        let r = Gemini.build(&ask, &config(), Some("k")).unwrap();
        let Body::Json(b) = &r.body else { panic!() };
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "gemini-nano-banana-2.1");
        assert_eq!(v["input"][0]["text"], "make it night");
        assert_eq!(v["input"][1]["type"], "image");
        let t = Fake::new(vec![answer(
            serde_json::json!({"steps": [{"type": "model_output",
            "content": [{"type": "image", "data": PNG_B64}]}]}),
        )]);
        let got = run(&Gemini, &config(), Some("k"), &ask, &t).unwrap();
        assert!(got.starts_with(&[0x89, b'P', b'N', b'G']));
        let mut inpaint = e;
        inpaint.kind = EditKind::Inpaint;
        assert!(
            Gemini
                .build(&AiRequest::Edit(inpaint), &config(), Some("k"))
                .is_err()
        );
    }
}
