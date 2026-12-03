//! Stability AI (`api.stability.ai`, "Stable Image" v2beta): text to image and remove background.
//! Both are `POST` requests with a `multipart/form-data` body and `Accept: image/*`, so the
//! answer is the picture itself. The address and the model are settings; the model is the name
//! after `generate/` (core, ultra, sd3). Written from the published API description; it has not
//! been tried against the live service from here (no key).

use crate::openai::{MAX_PROMPT, decode_base64};
use crate::provider::{
    Action, AiError, AiOutput, AiRequest, Body, HttpRequest, HttpResponse, Method, Part, Provider,
    ProviderConfig, ProviderInfo, check_endpoint,
};

pub struct Stability;

const INFO: ProviderInfo = ProviderInfo {
    id: "stability",
    name: "Stability AI",
    actions: &[
        Action::TextToImage,
        Action::RemoveBackground,
        Action::Inpaint,
        Action::EraseObject,
        Action::Upscale,
        Action::Outpaint,
    ],
    needs_key: true,
    default_endpoint: "https://api.stability.ai/v2beta/stable-image",
    default_model: "core",
    default_vision_model: "",
};

/// The picture shapes the service accepts.
const RATIOS: [(&str, f32); 9] = [
    ("1:1", 1.0),
    ("16:9", 16.0 / 9.0),
    ("21:9", 21.0 / 9.0),
    ("2:3", 2.0 / 3.0),
    ("3:2", 3.0 / 2.0),
    ("4:5", 4.0 / 5.0),
    ("5:4", 5.0 / 4.0),
    ("9:16", 9.0 / 16.0),
    ("9:21", 9.0 / 21.0),
];

/// The offered aspect ratio closest to `width` : `height`.
pub fn nearest_ratio(width: u32, height: u32) -> &'static str {
    crate::provider::nearest_ratio_in(&RATIOS, width, height)
}

/// The smallest picture the service takes for background removal, and the biggest this program
/// sends (a longer side is reduced first).
pub const MIN_SIDE: u32 = 64;
pub const MAX_SIDE: u32 = 2048;

fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

fn png_part(name: &str, png: &[u8]) -> Result<Part, AiError> {
    if !png.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Err(AiError::Invalid("the picture to send is not a PNG".into()));
    }
    Ok(Part::file(
        name,
        &format!("{name}.png"),
        "image/png",
        png.to_vec(),
    ))
}

/// The address and fields of a picture edit.
fn edit_request(
    endpoint: &str,
    e: &crate::provider::EditRequest,
) -> Result<(String, Vec<Part>), AiError> {
    use crate::provider::EditKind;
    let mut parts = vec![png_part("image", &e.png)?];
    let prompt = e.prompt.trim();
    if prompt.chars().count() > MAX_PROMPT {
        return Err(AiError::Invalid(format!(
            "the text is longer than {MAX_PROMPT} characters"
        )));
    }
    let path = match e.kind {
        EditKind::Inpaint | EditKind::Erase => {
            let mask = e
                .mask
                .as_deref()
                .ok_or_else(|| AiError::Invalid("select the area first".into()))?;
            parts.push(png_part("mask", mask)?);
            if e.kind == EditKind::Inpaint {
                if prompt.is_empty() {
                    return Err(AiError::Invalid(
                        "write what should be there instead".into(),
                    ));
                }
                parts.push(Part::text("prompt", prompt));
                "edit/inpaint"
            } else {
                "edit/erase"
            }
        }
        EditKind::Upscale => "upscale/fast",
        EditKind::Outpaint => {
            if e.extend.iter().all(|v| *v == 0) {
                return Err(AiError::Invalid(
                    "choose how far to extend the picture".into(),
                ));
            }
            for (name, v) in ["left", "right", "up", "down"].iter().zip(e.extend) {
                parts.push(Part::text(name, &v.min(2000).to_string()));
            }
            if !prompt.is_empty() {
                parts.push(Part::text("prompt", prompt));
            }
            "edit/outpaint"
        }
        EditKind::Instruct => {
            return Err(AiError::Unsupported(
                "this service edits by area, not by instruction: select an area and fill it".into(),
            ));
        }
    };
    parts.push(Part::text("output_format", "png"));
    Ok((format!("{endpoint}/{path}"), parts))
}

impl Provider for Stability {
    fn info(&self) -> &ProviderInfo {
        &INFO
    }

    fn build(
        &self,
        request: &AiRequest,
        config: &ProviderConfig,
        key: Option<&str>,
    ) -> Result<HttpRequest, AiError> {
        let endpoint = check_endpoint(&config.endpoint)?;
        let (url, parts) = match request {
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
                if model.is_empty()
                    || !model
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    return Err(AiError::Invalid(
                        "the model name may only have letters, digits, - and _ (core, ultra, sd3)"
                            .into(),
                    ));
                }
                (
                    format!("{endpoint}/generate/{model}"),
                    vec![
                        Part::text("prompt", prompt),
                        Part::text("output_format", "png"),
                        Part::text("aspect_ratio", nearest_ratio(*width, *height)),
                    ],
                )
            }
            AiRequest::Edit(e) => edit_request(endpoint, e)?,
            AiRequest::DescribeImage { .. } => {
                return Err(AiError::Unsupported(
                    "this service makes and edits pictures, it does not describe them".into(),
                ));
            }
            AiRequest::RemoveBackground { png } => {
                if !png.starts_with(&[0x89, b'P', b'N', b'G']) {
                    return Err(AiError::Invalid("the picture to send is not a PNG".into()));
                }
                (
                    format!("{endpoint}/edit/remove-background"),
                    vec![
                        Part::file("image", "layer.png", "image/png", png.clone()),
                        Part::text("output_format", "png"),
                    ],
                )
            }
        };
        let mut headers = vec![("Accept".to_string(), "image/*".to_string())];
        if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
            headers.push(("Authorization".into(), format!("Bearer {}", k.trim())));
        }
        Ok(HttpRequest {
            method: Method::Post,
            url,
            headers,
            body: Body::Multipart(parts),
        })
    }

    fn parse(&self, response: &HttpResponse) -> Result<AiOutput, AiError> {
        if is_picture(&response.body) {
            return Ok(AiOutput::Image(response.body.clone()));
        }
        // Asked for a picture, but some answers come as JSON with the picture in `image`.
        let v: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|_| AiError::BadAnswer("the answer is not a picture".into()))?;
        let bytes = v
            .get("image")
            .and_then(|i| i.as_str())
            .and_then(decode_base64)
            .filter(|b| is_picture(b))
            .ok_or_else(|| AiError::BadAnswer("no picture in the answer".into()))?;
        Ok(AiOutput::Image(bytes))
    }

    fn error_message(&self, body: &[u8]) -> Option<String> {
        let v: serde_json::Value = serde_json::from_slice(body).ok()?;
        let text = match v.get("errors").and_then(|e| e.as_array()) {
            Some(list) => list
                .iter()
                .filter_map(|e| e.as_str())
                .take(3)
                .collect::<Vec<_>>()
                .join("; "),
            None => v
                .get("message")
                .or_else(|| v.get("name"))
                .and_then(|m| m.as_str())?
                .to_string(),
        };
        (!text.is_empty()).then(|| text.chars().take(300).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{fake::Fake, run};

    fn config() -> ProviderConfig {
        ProviderConfig::defaults(&INFO)
    }

    fn fox() -> AiRequest {
        AiRequest::TextToImage {
            prompt: " a red fox ".into(),
            width: 1024,
            height: 1024,
        }
    }

    fn png() -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        v.extend_from_slice(&[7u8; 40]);
        v
    }

    /// The fields of a multipart body: (name, filename, content type, data).
    #[allow(clippy::type_complexity)]
    fn fields(r: &HttpRequest) -> Vec<(String, Option<String>, Option<String>, Vec<u8>)> {
        let (ct, bytes) = r.body.encode_multipart().expect("a multipart body");
        let boundary = ct.split("boundary=").nth(1).unwrap().to_string();
        let text = String::from_utf8_lossy(&bytes).to_string();
        let marker = format!("--{boundary}");
        let mut out = Vec::new();
        for chunk in text.split(&marker).skip(1) {
            if chunk.starts_with("--") {
                break;
            }
            let (head, body) = chunk.split_once("\r\n\r\n").unwrap();
            let name = head
                .split("name=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            let file = head
                .split("filename=\"")
                .nth(1)
                .map(|f| f.split('"').next().unwrap().to_string());
            let ct = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Type: "))
                .map(String::from);
            out.push((
                name.to_string(),
                file,
                ct,
                body.strip_suffix("\r\n").unwrap().as_bytes().to_vec(),
            ));
        }
        out
    }

    #[test]
    fn a_text_to_image_request_is_multipart_with_prompt_ratio_and_key() {
        let r = Stability
            .build(&fox(), &config(), Some("sk-secret"))
            .unwrap();
        assert_eq!(
            r.url,
            "https://api.stability.ai/v2beta/stable-image/generate/core"
        );
        assert!(r.headers.contains(&("Accept".into(), "image/*".into())));
        assert!(
            r.headers
                .contains(&("Authorization".into(), "Bearer sk-secret".into()))
        );
        let f = fields(&r);
        let get = |n: &str| f.iter().find(|x| x.0 == n).map(|x| x.3.clone()).unwrap();
        assert_eq!(get("prompt"), b"a red fox");
        assert_eq!(get("aspect_ratio"), b"1:1");
        assert_eq!(get("output_format"), b"png");
        assert!(f.iter().all(|x| x.1.is_none()), "no files in this request");
        assert!(!format!("{r:?}").contains("sk-secret"));
        // The key is only in a header, never in the body.
        assert!(
            !r.body
                .encode_multipart()
                .unwrap()
                .1
                .windows(9)
                .any(|w| w == b"sk-secret")
        );
    }

    #[test]
    fn a_remove_background_request_carries_the_picture_as_a_file() {
        let r = Stability
            .build(
                &AiRequest::RemoveBackground { png: png() },
                &config(),
                Some("k"),
            )
            .unwrap();
        assert_eq!(
            r.url,
            "https://api.stability.ai/v2beta/stable-image/edit/remove-background"
        );
        let f = fields(&r);
        let image = f.iter().find(|x| x.0 == "image").unwrap();
        assert_eq!(image.1.as_deref(), Some("layer.png"));
        assert_eq!(image.2.as_deref(), Some("image/png"));
        // (The helper reads the body as text, which would damage the PNG signature: look at the
        // raw bytes for the picture itself.)
        let raw = r.body.encode_multipart().unwrap().1;
        assert!(raw.windows(png().len()).any(|w| w == png().as_slice()));
        // Something that is not a PNG is never sent.
        assert!(
            Stability
                .build(
                    &AiRequest::RemoveBackground { png: vec![1, 2, 3] },
                    &config(),
                    Some("k")
                )
                .is_err()
        );
    }

    #[test]
    fn the_nearest_offered_ratio_is_chosen_and_bad_input_refused() {
        assert_eq!(nearest_ratio(1024, 1024), "1:1");
        assert_eq!(nearest_ratio(1920, 1080), "16:9");
        assert_eq!(nearest_ratio(1000, 1500), "2:3");
        assert_eq!(nearest_ratio(500, 2000), "9:21");
        let c = config();
        let empty = AiRequest::TextToImage {
            prompt: "  ".into(),
            width: 1,
            height: 1,
        };
        assert!(Stability.build(&empty, &c, Some("k")).is_err());
        let mut odd = c.clone();
        odd.model = "core/../x".into();
        assert!(Stability.build(&fox(), &odd, Some("k")).is_err());
        odd = c.clone();
        odd.endpoint = "http://example.com/v2beta".into();
        assert!(Stability.build(&fox(), &odd, Some("k")).is_err());
        odd.model = "ultra".into();
        odd.endpoint = "http://127.0.0.1:9/v2beta/stable-image/".into();
        let r = Stability.build(&fox(), &odd, None).unwrap();
        assert_eq!(
            r.url,
            "http://127.0.0.1:9/v2beta/stable-image/generate/ultra"
        );
        assert!(r.headers.iter().all(|(k, _)| k != "Authorization"));
    }

    #[test]
    fn a_boundary_that_is_in_the_data_is_never_used_and_odd_names_are_refused() {
        let nasty = Part::file(
            "image",
            "layer.png",
            "image/png",
            b"----NorseVecpixelBoundary00000000".to_vec(),
        );
        let (ct, bytes) = Body::Multipart(vec![nasty]).encode_multipart().unwrap();
        assert!(!ct.contains("00000000"), "{ct}");
        assert!(bytes.windows(10).any(|w| w == b"Boundary00"));
        let bad = Part::text("a\r\nX-Evil: 1", "v");
        assert!(Body::Multipart(vec![bad]).encode_multipart().is_none());
        let bad_file = Part::file("image", "x\".png", "image/png", vec![]);
        assert!(Body::Multipart(vec![bad_file]).encode_multipart().is_none());
    }

    #[test]
    fn answers_are_pictures_or_json_with_a_picture_and_errors_are_explained() {
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 200,
            body: png(),
        })]);
        assert_eq!(
            run(&Stability, &config(), Some("k"), &fox(), &t).unwrap(),
            png()
        );
        let b64 = "iVBORw0KGgo="; // the PNG signature
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 200,
            body: format!("{{\"image\":\"{b64}\",\"seed\":1}}").into_bytes(),
        })]);
        let got = run(&Stability, &config(), Some("k"), &fox(), &t).unwrap();
        assert!(got.starts_with(&[0x89, b'P', b'N', b'G']));
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 200,
            body: b"<html>".to_vec(),
        })]);
        assert!(matches!(
            run(&Stability, &config(), Some("k"), &fox(), &t),
            Err(AiError::BadAnswer(_))
        ));
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 400,
            body: br#"{"id":"x","name":"bad_request","errors":["prompt: too short","other"]}"#
                .to_vec(),
        })]);
        let e = run(&Stability, &config(), Some("sk-k"), &fox(), &t)
            .unwrap_err()
            .to_string();
        assert!(e.contains("prompt: too short; other"), "{e}");
        let t = Fake::new(vec![Ok(HttpResponse {
            status: 403,
            body: b"{}".to_vec(),
        })]);
        assert_eq!(
            run(&Stability, &config(), Some("k"), &fox(), &t),
            Err(AiError::KeyRefused)
        );
    }

    fn edit(kind: crate::provider::EditKind) -> crate::provider::EditRequest {
        crate::provider::EditRequest {
            kind,
            png: png(),
            mask: Some(png()),
            alpha_mask: None,
            prompt: " a red door ".into(),
            extend: [0, 0, 0, 0],
        }
    }

    #[test]
    fn edits_go_to_the_right_endpoints_with_the_right_fields() {
        use crate::provider::EditKind::*;
        let c = config();
        let build = |e| Stability.build(&AiRequest::Edit(e), &c, Some("k")).unwrap();
        let names = |r: &HttpRequest| fields(r).into_iter().map(|f| f.0).collect::<Vec<_>>();

        let r = build(edit(Inpaint));
        assert!(r.url.ends_with("/edit/inpaint"), "{}", r.url);
        assert_eq!(names(&r), ["image", "mask", "prompt", "output_format"]);
        let prompt = fields(&r).into_iter().find(|f| f.0 == "prompt").unwrap();
        assert_eq!(prompt.3, b"a red door");

        let r = build(edit(Erase));
        assert!(r.url.ends_with("/edit/erase"));
        assert_eq!(names(&r), ["image", "mask", "output_format"]);

        let r = build(edit(Upscale));
        assert!(r.url.ends_with("/upscale/fast"));
        assert_eq!(names(&r), ["image", "output_format"]);

        let mut o = edit(Outpaint);
        o.extend = [100, 0, 50, 5000];
        let r = build(o);
        assert!(r.url.ends_with("/edit/outpaint"));
        let f = fields(&r);
        let get = |n: &str| {
            f.iter()
                .find(|x| x.0 == n)
                .map(|x| String::from_utf8(x.3.clone()).unwrap())
        };
        assert_eq!(get("left").as_deref(), Some("100"));
        assert_eq!(get("up").as_deref(), Some("50"));
        assert_eq!(
            get("down").as_deref(),
            Some("2000"),
            "capped at what the service takes"
        );
    }

    #[test]
    fn edits_that_cannot_be_made_are_refused_before_anything_is_sent() {
        use crate::provider::EditKind::*;
        let c = config();
        let refused = |e| Stability.build(&AiRequest::Edit(e), &c, Some("k")).is_err();
        let mut no_mask = edit(Inpaint);
        no_mask.mask = None;
        assert!(refused(no_mask));
        let mut no_text = edit(Inpaint);
        no_text.prompt = "  ".into();
        assert!(refused(no_text));
        assert!(refused(edit(Outpaint)), "no extension chosen");
        assert!(refused(edit(Instruct)), "this service edits by area");
        let mut bad = edit(Erase);
        bad.png = vec![1, 2, 3];
        assert!(refused(bad));
        assert!(
            INFO.actions.contains(&Action::Upscale) && INFO.actions.contains(&Action::EraseObject)
        );
    }
}
