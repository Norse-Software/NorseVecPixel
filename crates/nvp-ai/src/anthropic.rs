//! Anthropic (Claude): describe a picture. `POST <endpoint>/messages` with the key in the
//! `x-api-key` header; the picture goes in as a base64 block next to the question, the answer's
//! text blocks are the description. Claude does not make pictures, so this is the only action.

use crate::openai::{clean_question, encode_base64};
use crate::provider::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Provider,
    ProviderConfig, ProviderInfo, check_endpoint,
};

pub struct Anthropic;

const INFO: ProviderInfo = ProviderInfo {
    id: "anthropic",
    name: "Anthropic (Claude)",
    actions: &[Action::DescribeImage],
    needs_key: true,
    default_endpoint: "https://api.anthropic.com/v1",
    default_model: "",
    default_vision_model: "claude-haiku-4-5-20251001",
};

/// The API version header the Messages API asks for.
const API_VERSION: &str = "2023-06-01";

impl Provider for Anthropic {
    fn info(&self) -> &ProviderInfo {
        &INFO
    }

    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        let AiRequest::DescribeImage { png, question } = request else {
            return Err(AiError::Unsupported(
                "this service only looks at pictures, it does not make them".into(),
            ));
        };
        if !png.starts_with(&[0x89, b'P', b'N', b'G']) {
            return Err(AiError::Invalid("the picture to send is not a PNG".into()));
        }
        let endpoint = check_endpoint(&config.endpoint)?;
        let question = clean_question(question)?;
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
            "max_tokens": 600,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "image", "source": {
                        "type": "base64", "media_type": "image/png",
                        "data": encode_base64(png)}},
                    {"type": "text", "text": question},
                ],
            }],
        });
        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("anthropic-version".to_string(), API_VERSION.to_string()),
        ];
        if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
            headers.push(("x-api-key".into(), k.trim().to_string()));
        }
        Ok(HttpRequest {
            method: Method::Post,
            url: format!("{endpoint}/messages"),
            headers,
            body: Body::Json(body.to_string()),
        })
    }

    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        let v: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|_| AiError::BadAnswer("the answer is not JSON".into()))?;
        let text = v
            .get("content")
            .and_then(|c| c.as_array())
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                    .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        if text.trim().is_empty() {
            return Err(AiError::BadAnswer("the answer has no words".into()));
        }
        Ok(AiOutput::Text(text.trim().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{fake::Fake, run_text};

    fn config() -> ProviderConfig {
        ProviderConfig::defaults(&INFO)
    }

    fn png() -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        v.extend_from_slice(b"xyz");
        v
    }

    fn ask() -> AiRequest {
        AiRequest::DescribeImage {
            png: png(),
            question: " What is this? ".into(),
        }
    }

    #[test]
    fn the_request_carries_the_picture_the_question_and_the_key_in_headers() {
        let r = Anthropic
            .build(&ask(), &config(), Some("sk-ant-secret"))
            .unwrap();
        assert_eq!(r.url, "https://api.anthropic.com/v1/messages");
        assert!(
            r.headers
                .contains(&("x-api-key".into(), "sk-ant-secret".into()))
        );
        assert!(
            r.headers
                .contains(&("anthropic-version".into(), "2023-06-01".into()))
        );
        let Body::Json(b) = &r.body else { panic!() };
        assert!(!b.contains("sk-ant-secret"));
        let v: serde_json::Value = serde_json::from_str(b).unwrap();
        assert_eq!(v["model"], "claude-haiku-4-5-20251001");
        let c = &v["messages"][0]["content"];
        assert_eq!(c[0]["source"]["media_type"], "image/png");
        assert_eq!(c[0]["source"]["data"], encode_base64(&png()));
        assert_eq!(c[1]["text"], "What is this?");
        assert!(!format!("{r:?}").contains("sk-ant-secret"));
    }

    #[test]
    fn bad_input_is_refused_and_pictures_cannot_be_made() {
        let c = config();
        let not_png = AiRequest::DescribeImage {
            png: vec![1, 2, 3],
            question: "x".into(),
        };
        assert!(Anthropic.build(&not_png, &c, Some("k")).is_err());
        let blank = AiRequest::DescribeImage {
            png: png(),
            question: "  ".into(),
        };
        assert!(Anthropic.build(&blank, &c, Some("k")).is_err());
        let make = AiRequest::TextToImage {
            prompt: "fox".into(),
            width: 1,
            height: 1,
        };
        assert!(Anthropic.build(&make, &c, Some("k")).is_err());
        let mut odd = c.clone();
        odd.endpoint = "http://example.com/v1".into();
        assert!(Anthropic.build(&ask(), &odd, Some("k")).is_err());
        odd = c.clone();
        odd.vision_model = String::new();
        assert!(Anthropic.build(&ask(), &odd, Some("k")).is_err());
    }

    #[test]
    fn the_description_is_the_text_blocks_and_errors_are_explained() {
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 200,
            body: br#"{"content":[{"type":"text","text":"A red fox"},{"type":"text","text":"in snow."}]}"#
                .to_vec(),
        })]);
        assert_eq!(
            run_text(&Anthropic, &config(), Some("k"), &ask(), &t).unwrap(),
            "A red fox\nin snow."
        );
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 200,
            body: br#"{"content":[]}"#.to_vec(),
        })]);
        assert!(matches!(
            run_text(&Anthropic, &config(), Some("k"), &ask(), &t),
            Err(AiError::BadAnswer(_))
        ));
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 400,
            body: br#"{"type":"error","error":{"type":"invalid_request_error","message":"image too large"}}"#
                .to_vec(),
        })]);
        let e = run_text(&Anthropic, &config(), Some("k"), &ask(), &t)
            .unwrap_err()
            .to_string();
        assert!(e.contains("image too large"), "{e}");
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 401,
            body: b"{}".to_vec(),
        })]);
        assert_eq!(
            run_text(&Anthropic, &config(), Some("k"), &ask(), &t),
            Err(AiError::KeyRefused)
        );
    }
}
