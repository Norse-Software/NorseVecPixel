//! AI services: the plugin describes the request, the program sends it (only to servers the
//! user allowed) and hands the answer back for reading. Pictures are base64 text.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct BuildInput {
    /// `text_to_image`, `remove_background`, `describe_image`, `edit_image`, `inpaint`,
    /// `erase_object`, `upscale` or `outpaint`.
    pub action: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// The picture as a PNG file, base64.
    #[serde(default)]
    pub png: Option<String>,
    #[serde(default)]
    pub mask: Option<String>,
    #[serde(default)]
    pub alpha_mask: Option<String>,
    /// Pixels to add left, right, top, bottom.
    #[serde(default)]
    pub extend: [u32; 4],
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub vision_model: String,
    /// The user's key, for a service whose manifest says `needs_key`.
    #[serde(default)]
    pub key: Option<String>,
}

/// One field of a form body.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Part {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// A text value (use this or `data`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// A file's bytes, base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// The request to send.
#[derive(Clone, Debug, Default, Serialize)]
pub struct BuildOutput {
    /// `GET` or `POST`.
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// A JSON body as text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multipart: Option<Vec<Part>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BuildOutput {
    pub fn error(why: &str) -> Self {
        Self {
            error: Some(why.into()),
            ..Default::default()
        }
    }

    /// A POST with a JSON body.
    pub fn post_json(url: &str, headers: Vec<(String, String)>, body: &serde_json::Value) -> Self {
        Self {
            method: "POST".into(),
            url: url.into(),
            headers,
            json: Some(body.to_string()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ParseInput {
    pub status: u16,
    /// The answer's bytes, base64.
    pub body: String,
}

impl ParseInput {
    /// The answer's bytes.
    pub fn bytes(&self) -> Option<Vec<u8>> {
        base64_decode(&self.body)
    }

    /// The answer as JSON.
    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.bytes()?).ok()
    }
}

/// What the answer holds: exactly one of the fields.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ParseOutput {
    /// A picture file (PNG, JPEG, WebP), base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// An https address of a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ParseOutput {
    pub fn error(why: &str) -> Self {
        Self {
            error: Some(why.into()),
            ..Default::default()
        }
    }

    pub fn text(t: &str) -> Self {
        Self {
            text: Some(t.into()),
            ..Default::default()
        }
    }

    pub fn image_bytes(bytes: &[u8]) -> Self {
        Self {
            image: Some(base64_encode(bytes)),
            ..Default::default()
        }
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for n in 0..9 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 5) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&data)).unwrap(), data);
        }
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert!(base64_decode("a$b").is_none());
    }
}
