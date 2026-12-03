//! Links on layers: a click on the layer in an exported PDF opens a web address or goes to a
//! page of the document. The program itself only keeps the text (`Layer::link`); the PDF writer
//! turns it into a link annotation over the layer's area.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::LayerId;

/// The longest link kept.
pub const MAX_LINK_LEN: usize = 2000;
/// The highest page number a page link may name.
pub const MAX_LINK_PAGE: u32 = 100_000;

/// What a link leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// A web or mail address (`https://`, `http://` or `mailto:`), plain ASCII.
    Web(String),
    /// A page of the document, counted from 1.
    Page(u32),
}

impl Link {
    /// Reads a stored link; `None` for anything `clean_link` would refuse.
    pub fn parse(text: &str) -> Option<Link> {
        match clean_link(text) {
            Ok(Some(s)) => match s.strip_prefix("page:") {
                Some(n) => n.parse().ok().map(Link::Page),
                None => Some(Link::Web(s)),
            },
            _ => None,
        }
    }
}

/// Checks and tidies a link typed by a person or an agent: `Ok(None)` for an empty one (no
/// link), the text to keep, or why it cannot be used. Accepted: `https://...`, `http://...`,
/// `mailto:...` (printable ASCII without spaces; percent-encode anything else) and `page:N`.
pub fn clean_link(text: &str) -> Result<Option<String>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.len() > MAX_LINK_LEN {
        return Err(format!("a link may be at most {MAX_LINK_LEN} characters"));
    }
    let lower = t.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix("page:") {
        let n: u32 = n
            .trim()
            .parse()
            .map_err(|_| "a page link is page:N with N a page number from 1".to_string())?;
        if n == 0 || n > MAX_LINK_PAGE {
            return Err("a page link is page:N with N a page number from 1".into());
        }
        return Ok(Some(format!("page:{n}")));
    }
    let scheme_ok = ["https://", "http://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p) && lower.len() > p.len());
    if !scheme_ok {
        return Err("a link starts with https://, http:// or mailto:, or is page:N".into());
    }
    if !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(
            "a link may only hold printable ASCII without spaces (percent-encode the rest)".into(),
        );
    }
    Ok(Some(t.to_string()))
}

impl Document {
    /// The layer's link, if it has one.
    pub fn link(&self, id: LayerId) -> Option<&str> {
        self.layer(id).and_then(|l| l.link.as_deref())
    }
}

/// Sets or removes a layer's link (the text is cleaned by `clean_link` first; a link it refuses
/// makes the command fail).
pub struct SetLink {
    id: LayerId,
    new: Option<String>,
    old: Option<Option<String>>,
}

impl SetLink {
    pub fn new(id: LayerId, link: Option<String>) -> Self {
        Self {
            id,
            new: link,
            old: None,
        }
    }
}

impl Command for SetLink {
    fn label(&self) -> &str {
        "Set link"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let clean = match &self.new {
            None => None,
            Some(t) => clean_link(t).map_err(DocError::Invalid)?,
        };
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        self.old = Some(std::mem::replace(&mut l.link, clean));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().unwrap_or(None);
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        l.link = old;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_checked_and_tidied() {
        assert_eq!(clean_link("  "), Ok(None));
        assert_eq!(
            clean_link(" https://example.org/a?b=1 "),
            Ok(Some("https://example.org/a?b=1".into()))
        );
        assert_eq!(clean_link("PAGE: 3"), Ok(Some("page:3".into())));
        assert!(clean_link("page:0").is_err());
        assert!(clean_link("javascript:alert(1)").is_err());
        assert!(clean_link("file:///etc/passwd").is_err());
        assert!(clean_link("https://exa mple.org").is_err());
        assert!(clean_link("https://").is_err());
        assert!(clean_link(&format!("https://{}", "a".repeat(3000))).is_err());
        assert_eq!(Link::parse("page:12"), Some(Link::Page(12)));
        assert_eq!(
            Link::parse("mailto:a@b.c"),
            Some(Link::Web("mailto:a@b.c".into()))
        );
    }

    #[test]
    fn set_link_undoes_and_refuses_bad_links() {
        let mut doc = Document::new(10, 10, 72.0);
        let id = doc
            .add_layer(None, "a", crate::layer::LayerKind::Pixel)
            .unwrap();
        let mut c = SetLink::new(id, Some("https://example.org".into()));
        c.apply(&mut doc).unwrap();
        assert_eq!(doc.link(id), Some("https://example.org"));
        c.revert(&mut doc).unwrap();
        assert_eq!(doc.link(id), None);
        let mut bad = SetLink::new(id, Some("ftp://x".into()));
        assert!(bad.apply(&mut doc).is_err());
    }
}
