//! A nesting check on XML text, made before the text reaches `roxmltree` (and usvg, which reads
//! with it). roxmltree's tokenizer reads each element inside the one around it by recursion, so
//! half a million nested `<g>` elements (a 2 MB file) overflow even a 64 MB stack, and a stack
//! overflow aborts the whole program: no guard can catch it. This scan is a plain loop.

/// Deepest element nesting accepted in an XML file. usvg refuses SVGs nested deeper than 1024
/// levels anyway, and OpenRaster and `.kra` files nest a few levels.
pub(crate) const MAX_XML_DEPTH: u32 = 1100;

pub(crate) const TOO_DEEP: &str = "the file's XML is nested too deeply to be read safely";

/// Whether `text` nests elements deeper than `max`, or might through entities: an entity whose
/// value holds markup (`<`) is counted as too deep, because roxmltree expands such values in
/// place, each up to ten levels inside another, and this scan would have to expand them too.
/// Real files declare entities only for plain text (namespace names in exported SVGs).
pub(crate) fn too_deep(text: &str, max: u32) -> bool {
    let b = text.as_bytes();
    let mut depth = 0u32;
    let mut i = 0;
    // Index just past `pat` at or after `from`, or the end of the text.
    let skip_past = |from: usize, pat: &[u8]| -> usize {
        b[from.min(b.len())..]
            .windows(pat.len())
            .position(|w| w == pat)
            .map_or(b.len(), |p| from + p + pat.len())
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = skip_past(i + 4, b"-->");
        } else if rest.starts_with(b"<![CDATA[") {
            i = skip_past(i + 9, b"]]>");
        } else if rest.starts_with(b"<?") {
            i = skip_past(i + 2, b"?>");
        } else if rest.starts_with(b"<!") {
            // A declaration (DOCTYPE with its internal subset): quoted values are read whole.
            let mut j = i + 2;
            let mut brackets = 0u32;
            while j < b.len() {
                match b[j] {
                    q @ (b'"' | b'\'') => {
                        let end = b[j + 1..]
                            .iter()
                            .position(|&c| c == q)
                            .map_or(b.len(), |p| j + 1 + p);
                        if b[j + 1..end.min(b.len())].contains(&b'<') {
                            return true;
                        }
                        j = end + 1;
                        continue;
                    }
                    b'[' => brackets += 1,
                    b']' => brackets = brackets.saturating_sub(1),
                    b'>' if brackets == 0 => break,
                    _ => {}
                }
                j += 1;
            }
            i = j + 1;
        } else if rest.starts_with(b"</") {
            depth = depth.saturating_sub(1);
            i = skip_past(i + 2, b">");
        } else {
            // A start tag: find its end, stepping over quoted attribute values (`>` may stand
            // in them); `/>` closes it at once.
            let mut j = i + 1;
            let mut closed = false;
            while j < b.len() {
                match b[j] {
                    q @ (b'"' | b'\'') => {
                        j = b[j + 1..]
                            .iter()
                            .position(|&c| c == q)
                            .map_or(b.len(), |p| j + 1 + p);
                    }
                    b'>' => {
                        closed = b[j - 1] == b'/';
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            if !closed {
                depth += 1;
                if depth > max {
                    return true;
                }
            }
            i = j + 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(n: usize) -> String {
        format!(
            "<svg>{}<rect/>{}</svg>",
            "<g a=\">\">".repeat(n),
            "</g>".repeat(n)
        )
    }

    #[test]
    fn depth_is_counted_like_the_parser_sees_it() {
        assert!(!too_deep(&nested(10), 11));
        assert!(too_deep(&nested(11), 11));
        // Self-closing tags, comments, CDATA, processing instructions and a DOCTYPE add nothing.
        let flat = format!(
            "<?xml version=\"1.0\"?><!DOCTYPE svg [<!ENTITY ns \"http://x\">]><svg>{}<!-- <g><g> --><![CDATA[<g><g>]]></svg>",
            "<rect/><g/>".repeat(100)
        );
        assert!(!too_deep(&flat, 2));
        // An entity holding markup might expand to any depth.
        assert!(too_deep(
            "<!DOCTYPE svg [<!ENTITY e \"<g><g></g></g>\">]><svg>&e;</svg>",
            1100
        ));
    }

    #[test]
    fn half_a_million_levels_are_found_without_recursion_and_quickly() {
        let start = std::time::Instant::now();
        assert!(too_deep(&nested(500_000), MAX_XML_DEPTH));
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn broken_text_never_panics() {
        for t in [
            "<",
            "<!",
            "<!--",
            "<g a=\"",
            "<![CDATA[",
            "<?",
            "</",
            "<!DOCTYPE [ '",
            "<g/",
        ] {
            let _ = too_deep(t, 3);
        }
    }
}
