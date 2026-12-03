//! Work done on the plain XML of an SVG before usvg reads it (usvg resolves `<use>` and drops
//! `<title>` and `inkscape:label`, so both are handled here):
//!
//! * [`expansion_too_large`] counts the elements the drawing grows to once every `<use>` is
//!   expanded and refuses a "billion laughs" file at once, before usvg builds the tree;
//! * [`name_pass`] finds the layer names (`<title>` child, then `inkscape:label`, then `id`) and
//!   gives every named element without an `id` a private one, so the name can be found again on
//!   the usvg node (usvg keeps ids).

use std::collections::{HashMap, HashSet};

use roxmltree::{Document, Node, NodeId};

mod markers;
pub(crate) use markers::{MarkerArrow, MarkerArrows, MarkerFill};

/// Most elements a drawing may expand to when every `<use>` is replaced by a copy of its target.
/// Real drawings stay far below (the 3 MB test wallpaper has about 10 000); usvg itself stops at
/// about a million nodes, and 100 000 copies already cost it half a second, so this is generous
/// but bounded.
pub(crate) const MAX_EXPANDED_ELEMENTS: u64 = 250_000;

/// Longest layer name taken from a file (in characters).
pub(crate) const MAX_NAME_CHARS: usize = 80;

pub(crate) const EXPANSION: &str =
    "the SVG expands to far too many elements (<use> copies of copies) to be read safely";

/// Elements that draw nothing where they stand (they only take part when something refers to
/// them).
const NOT_DRAWN: &[&str] = &[
    "defs",
    "clipPath",
    "mask",
    "pattern",
    "marker",
    "linearGradient",
    "radialGradient",
    "filter",
    "style",
    "symbol",
    "title",
    "desc",
    "metadata",
    "script",
    "font",
    "font-face",
    "cursor",
    "view",
    "animate",
    "set",
];

/// Deepest nesting the pre-pass walks follow, counting both child elements and `<use>` links.
/// usvg refuses a drawing nested deeper than 1024 levels (each `<use>` counting one more), so
/// nothing a real drawing needs is lost; the slack covers the difference in how the two count.
/// The walks below are recursive. Element nesting alone is capped before the text is even parsed
/// (`xmldepth`, the same number); this cap adds the `<use>` links, so a chain of thousands of
/// `<use>` copies of copies cannot overflow the stack either.
pub(crate) const MAX_DEPTH: u32 = crate::xmldepth::MAX_XML_DEPTH;

pub(crate) const TOO_DEEP: &str =
    "the SVG is nested too deeply (<use> copies inside each other) to be read";

fn href<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attributes()
        .find(|a| a.name() == "href")
        .and_then(|a| a.value().strip_prefix('#'))
}

struct Counter<'a, 'i> {
    by_id: HashMap<&'a str, Node<'a, 'i>>,
    /// Elements and nesting height (levels below, `<use>` links included) of each element
    /// counted as used.
    memo: HashMap<NodeId, (u64, u32)>,
    busy: HashSet<NodeId>,
    /// Set when a walk went deeper than [`MAX_DEPTH`]; the walk stops going down there.
    deep: bool,
    /// Height of the element `cost` last returned for.
    height: u32,
}

impl<'a, 'i> Counter<'a, 'i> {
    /// Elements `n` produces. `forced`: it is being used by a `<use>`, so even a `<symbol>` or
    /// a `<defs>` child draws. `depth`: how deep `n` stands (elements and links above it).
    fn cost(&mut self, n: Node<'a, 'i>, forced: bool, depth: u32) -> u64 {
        self.height = 0;
        if !n.is_element() {
            return 0;
        }
        if depth > MAX_DEPTH {
            self.deep = true;
            return 0;
        }
        let tag = n.tag_name().name();
        if !forced && NOT_DRAWN.contains(&tag) {
            return 0;
        }
        if forced {
            if let Some(&(c, h)) = self.memo.get(&n.id()) {
                if depth.saturating_add(h) > MAX_DEPTH {
                    self.deep = true;
                }
                self.height = h;
                return c;
            }
            if !self.busy.insert(n.id()) {
                // A `<use>` of its own ancestor: usvg drops it.
                return 0;
            }
        }
        let mut total = 1u64;
        let mut height = 0u32;
        if tag == "use" {
            if let Some(&target) = href(n).and_then(|id| self.by_id.get(id)) {
                total = total.saturating_add(self.cost(target, true, depth + 1));
                height = self.height + 1;
            }
        } else if !matches!(
            tag,
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "image"
        ) {
            for c in n.children() {
                total = total.saturating_add(self.cost(c, false, depth + 1));
                height = height.max(self.height + 1);
                if total > MAX_EXPANDED_ELEMENTS.saturating_mul(4) || self.deep {
                    break;
                }
            }
        }
        if forced {
            self.busy.remove(&n.id());
            self.memo.insert(n.id(), (total, height));
        }
        self.height = height;
        total
    }
}

/// Whether the drawing in `doc` expands to more than [`MAX_EXPANDED_ELEMENTS`] elements.
#[cfg(test)]
pub(crate) fn expansion_too_large(doc: &Document) -> bool {
    expansion_problem(doc) == Some(EXPANSION)
}

/// Why the drawing in `doc` cannot be expanded safely: more than [`MAX_EXPANDED_ELEMENTS`]
/// elements ([`EXPANSION`]), or nesting through `<use>` links deeper than [`MAX_DEPTH`]
/// ([`TOO_DEEP`]). Element nesting alone must be checked first ([`nested_too_deep`]).
pub(crate) fn expansion_problem(doc: &Document) -> Option<&'static str> {
    let mut by_id = HashMap::new();
    for n in doc.descendants().filter(Node::is_element) {
        if let Some(id) = n.attribute("id") {
            by_id.entry(id).or_insert(n);
        }
    }
    let mut c = Counter {
        by_id,
        memo: HashMap::new(),
        busy: HashSet::new(),
        deep: false,
        height: 0,
    };
    let total = c.cost(doc.root_element(), false, 0);
    if c.deep {
        Some(TOO_DEEP)
    } else if total > MAX_EXPANDED_ELEMENTS {
        Some(EXPANSION)
    } else {
        None
    }
}

/// Largest size, in page units, of a path that text follows (its extent times the scale the text
/// is drawn at). usvg finds each letter's place on the path with kurbo's `inv_arclen`, whose
/// search stops at `0.5 / (scale * segment length)`; below about 10^-16 that interval can no longer
/// shrink in floating point, so the search never ends (a rect 9 * 10^14 wide, or a `<use>` chain
/// reaching that scale, hung usvg; found by the grammar fuzz test), and further down it overflows.
/// Real drawings stay near 10^4.
pub(crate) const MAX_TEXT_PATH_SIZE: f64 = 1.0e9;

pub(crate) const TEXT_PATH_SIZE: &str = "the SVG has text on a path that is far too large (or drawn at a far too large scale) to lay out";

/// How much a `transform` attribute can enlarge: the longer of its two column vectors. A value
/// that does not parse is ignored (usvg ignores it too).
fn transform_scale(n: Node) -> f64 {
    let Some(v) = n.attribute("transform") else {
        return 1.0;
    };
    match v.parse::<svgtypes::Transform>() {
        Ok(t) => t.a.hypot(t.b).max(t.c.hypot(t.d)),
        Err(_) => 1.0,
    }
}

/// How much a `viewBox` placed in a box of `w` by `h` (the element's own `width`/`height`, or
/// those of the `<use>` showing a symbol) can enlarge. Missing or relative sizes count as 1.
fn viewbox_scale(n: Node, w: Option<&str>, h: Option<&str>) -> f64 {
    let Some(vb) = n.attribute("viewBox") else {
        return 1.0;
    };
    let nums: Vec<f64> = vb
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    let [_, _, vw, vh] = nums[..] else {
        return 1.0;
    };
    let side = |s: Option<&str>, v: f64| match s.and_then(|s| s.trim().parse::<f64>().ok()) {
        Some(s) if v > 0.0 && s.is_finite() => (s / v).abs(),
        _ => 1.0,
    };
    side(w, vw).max(side(h, vh))
}

/// The largest coordinate magnitude of a shape's geometry (path data, points, position, size
/// and radii) times its own transform's scale: an upper bound of half its extent. 0 for anything
/// that is not a shape.
fn shape_extent(n: Node) -> f64 {
    let mut m = 0.0f64;
    let mut put = |v: f64| {
        m = m.max(if v.is_finite() {
            v.abs()
        } else {
            f64::INFINITY
        });
    };
    for a in n.attributes() {
        match a.name() {
            "d" => {
                for seg in svgtypes::SimplifyingPathParser::from(a.value()) {
                    let Ok(seg) = seg else { break };
                    match seg {
                        svgtypes::SimplePathSegment::MoveTo { x, y }
                        | svgtypes::SimplePathSegment::LineTo { x, y } => {
                            put(x);
                            put(y);
                        }
                        svgtypes::SimplePathSegment::Quadratic { x1, y1, x, y } => {
                            for v in [x1, y1, x, y] {
                                put(v);
                            }
                        }
                        svgtypes::SimplePathSegment::CurveTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        } => {
                            for v in [x1, y1, x2, y2, x, y] {
                                put(v);
                            }
                        }
                        svgtypes::SimplePathSegment::ClosePath => {}
                    }
                }
            }
            "points" => {
                for (x, y) in svgtypes::PointsParser::from(a.value()) {
                    put(x);
                    put(y);
                }
            }
            "x" | "y" | "width" | "height" | "r" | "rx" | "ry" | "cx" | "cy" | "x1" | "y1"
            | "x2" | "y2" => {
                if let Ok(v) = a.value().parse::<svgtypes::Number>() {
                    // A box reaches as far as its corner plus its size.
                    put(2.0 * v.0);
                }
            }
            _ => {}
        }
    }
    m * transform_scale(n)
}

struct PathScale<'a, 'i> {
    by_id: HashMap<&'a str, Node<'a, 'i>>,
    /// Largest [`shape_extent`] among the elements with each id (usvg may pick another of
    /// several elements sharing an id than the first).
    extent: HashMap<&'a str, f64>,
    memo: HashMap<NodeId, f64>,
    busy: HashSet<NodeId>,
}

impl<'a, 'i> PathScale<'a, 'i> {
    /// Largest size, in the coordinates `n` is placed in, of a path followed by a `<textPath>`
    /// inside `n` (or `n` itself); 0 when there is none. `shown_as`: the `<use>` showing `n`.
    fn of(&mut self, n: Node<'a, 'i>, shown_as: Option<Node<'a, 'i>>, depth: u32) -> f64 {
        if !n.is_element() {
            return 0.0;
        }
        if depth > MAX_DEPTH {
            // `expansion_problem` refuses such drawings first; this only keeps the stack safe.
            return f64::INFINITY;
        }
        let tag = n.tag_name().name();
        if tag == "textPath" {
            let linked = href(n).and_then(|id| self.extent.get(id)).copied();
            // SVG 2 also lets the path data stand on the `<textPath>` itself.
            return linked.unwrap_or(0.0).max(shape_extent(n)).max(1.0);
        }
        // A symbol's size depends on the `<use>` showing it; everything else is the same each time.
        let memo = shown_as.is_none() || tag != "symbol";
        if let Some(&s) = self.memo.get(&n.id()).filter(|_| memo) {
            return s;
        }
        if !self.busy.insert(n.id()) {
            // A `<use>` of its own ancestor: usvg drops it.
            return 0.0;
        }
        let mut inner = 0.0f64;
        if tag == "use" {
            if let Some(&target) = href(n).and_then(|id| self.by_id.get(id)) {
                inner = self.of(target, Some(n), depth + 1);
            }
        } else {
            for c in n.children() {
                inner = inner.max(self.of(c, None, depth + 1));
            }
        }
        self.busy.remove(&n.id());
        let mut s = inner;
        if s > 0.0 {
            let (w, h) = match (tag, shown_as) {
                ("symbol", Some(u)) => (u.attribute("width"), u.attribute("height")),
                _ => (n.attribute("width"), n.attribute("height")),
            };
            s *= transform_scale(n);
            if matches!(tag, "svg" | "symbol") {
                s *= viewbox_scale(n, w, h);
            }
            if s.is_nan() {
                s = f64::INFINITY;
            }
        }
        if memo {
            self.memo.insert(n.id(), s);
        }
        s
    }
}

/// Whether text on a path in `doc` follows a path larger than [`MAX_TEXT_PATH_SIZE`] once the
/// transforms, nested viewports and `<use>` copies above the text are applied.
pub(crate) fn text_path_too_large(doc: &Document) -> bool {
    if !doc
        .descendants()
        .any(|n| n.is_element() && n.tag_name().name() == "textPath")
    {
        return false;
    }
    let mut by_id = HashMap::new();
    let mut extent: HashMap<&str, f64> = HashMap::new();
    for n in doc.descendants().filter(Node::is_element) {
        if let Some(id) = n.attribute("id") {
            by_id.entry(id).or_insert(n);
            let e = shape_extent(n);
            let at = extent.entry(id).or_insert(0.0);
            *at = at.max(e);
        }
    }
    let mut p = PathScale {
        by_id,
        extent,
        memo: HashMap::new(),
        busy: HashSet::new(),
    };
    // Never NaN: `shape_extent` turns non-finite numbers into infinity and `of` does too.
    p.of(doc.root_element(), None, 0) > MAX_TEXT_PATH_SIZE
}

/// A layer name made safe: control characters dropped, white space collapsed, at most
/// [`MAX_NAME_CHARS`] characters. `None` when nothing is left.
pub(crate) fn clean_label(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
        if out.chars().count() >= MAX_NAME_CHARS {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

const INKSCAPE: &str = "http://www.inkscape.org/namespaces/inkscape";

/// Elements that become layers.
fn names_a_layer(tag: &str) -> bool {
    matches!(
        tag,
        "g" | "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "text"
            | "image"
            | "use"
            | "svg"
    )
}

/// The name an element asks for: its `<title>` child, else its `inkscape:label`.
fn label_of(n: Node) -> Option<String> {
    let title = n
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "title")
        .and_then(|t| {
            let mut s = String::new();
            for d in t.descendants().filter(Node::is_text) {
                s.push_str(d.text().unwrap_or(""));
            }
            clean_label(&s)
        });
    title.or_else(|| {
        n.attribute((INKSCAPE, "label"))
            .or_else(|| n.attribute("inkscape:label"))
            .and_then(clean_label)
    })
}

/// What [`name_pass`] found.
#[derive(Default)]
pub(crate) struct Names {
    /// Element id -> the name to show (title or label; ids alone are not listed).
    pub labels: HashMap<String, String>,
    /// Element id -> the arrowheads its markers map onto (see `markers`).
    pub arrows: HashMap<String, MarkerArrows>,
    /// Elements whose markers do not map onto arrowheads (usvg draws them as shapes).
    pub other_markers: usize,
    /// `<use>` element id -> the id of the `<symbol>` it shows (only uses that point straight at
    /// a symbol).
    pub symbol_uses: HashMap<String, String>,
    /// `<symbol>` id -> its name (title or label, else the id).
    pub symbol_names: HashMap<String, String>,
    /// `<text>` element id -> what its `<textPath>` asks for beyond what usvg reads.
    pub text_paths: HashMap<String, TextPathAttrs>,
    /// The text with private ids added to named elements that had none; `None` = unchanged.
    pub patched: Option<String>,
}

/// The `<textPath>` attributes usvg does not read (SVG 2 `side`, `method`, `spacing`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextPathAttrs {
    /// `side="right"`: the letters run along the path backwards, on its other side.
    pub right: bool,
    /// `method="stretch"`: the letters are bent along the path (Vecpixel cannot draw that).
    pub stretch: bool,
    /// An unknown value in any of the three.
    pub odd: bool,
}

fn text_path_attrs(text: Node) -> Option<TextPathAttrs> {
    let tp = text
        .descendants()
        .find(|d| d.is_element() && d.tag_name().name() == "textPath")?;
    let mut a = TextPathAttrs::default();
    match tp.attribute("side").map(str::trim) {
        None | Some("left") => {}
        Some("right") => a.right = true,
        Some(_) => a.odd = true,
    }
    match tp.attribute("method").map(str::trim) {
        None | Some("align") => {}
        Some("stretch") => a.stretch = true,
        Some(_) => a.odd = true,
    }
    // `spacing` lets a renderer adjust the glyph spacing on curves ("auto") or not ("exact");
    // neither resvg nor the program adjust it, so both draw the same.
    match tp.attribute("spacing").map(str::trim) {
        None | Some("auto") | Some("exact") => {}
        Some(_) => a.odd = true,
    }
    (a != TextPathAttrs::default()).then_some(a)
}

/// Prefix of the ids made for unnamed-by-id elements.
const PRIVATE: &str = "nvp-label-";

/// Finds the labels of `doc` (parsed from `text`). Giving an element an id never changes how it
/// draws.
pub(crate) fn name_pass(text: &str, doc: &Document) -> Names {
    let mut names = Names::default();
    let mut inserts: Vec<(usize, String)> = Vec::new();
    let sheet = markers::has_style_sheet(doc);
    let mut by_id: Option<HashMap<&str, Node>> = None;
    for n in doc.descendants().filter(Node::is_element) {
        if !names_a_layer(n.tag_name().name()) {
            continue;
        }
        let arrows = match markers::arrows_of(doc, n, sheet) {
            Some(Ok(a)) => Some(a),
            Some(Err(())) => {
                names.other_markers += 1;
                None
            }
            None => None,
        };
        let label = label_of(n);
        let tag = n.tag_name().name();
        // A `<use>` of a `<symbol>` may become an instance of a Vecpixel symbol.
        let symbol = (tag == "use")
            .then(|| href(n))
            .flatten()
            .and_then(|target| {
                let by_id = by_id.get_or_insert_with(|| {
                    doc.descendants()
                        .filter(Node::is_element)
                        .filter_map(|e| Some((e.attribute("id")?, e)))
                        .collect::<HashMap<_, _>>()
                });
                let s = by_id.get(target)?;
                (s.tag_name().name() == "symbol").then_some(*s)
            });
        let text_path = (tag == "text").then(|| text_path_attrs(n)).flatten();
        if label.is_none() && arrows.is_none() && symbol.is_none() && text_path.is_none() {
            continue;
        }
        let id = match n.attribute("id") {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => {
                let id = format!("{PRIVATE}{}", inserts.len());
                // Right after the element name in the start tag.
                let start = n.range().start;
                let bytes = text.as_bytes();
                let mut at = start + 1;
                while at < bytes.len()
                    && !matches!(bytes[at], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')
                {
                    at += 1;
                }
                inserts.push((at, format!(" id=\"{id}\"")));
                id
            }
        };
        if let Some(a) = arrows {
            names.arrows.entry(id.clone()).or_insert(a);
        }
        if let Some(sym) = symbol
            && let Some(sid) = sym.attribute("id")
        {
            names
                .symbol_names
                .entry(sid.to_string())
                .or_insert_with(|| label_of(sym).unwrap_or_else(|| sid.to_string()));
            names
                .symbol_uses
                .entry(id.clone())
                .or_insert(sid.to_string());
        }
        if let Some(a) = text_path {
            names.text_paths.entry(id.clone()).or_insert(a);
        }
        if let Some(label) = label {
            names.labels.entry(id).or_insert(label);
        }
    }
    if !inserts.is_empty() {
        inserts.sort_by_key(|i| i.0);
        let mut out = String::with_capacity(text.len() + inserts.len() * 24);
        let mut last = 0;
        for (at, s) in &inserts {
            out.push_str(&text[last..*at]);
            out.push_str(s);
            last = *at;
        }
        out.push_str(&text[last..]);
        names.patched = Some(out);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(s: &str) -> Document<'_> {
        Document::parse_with_options(
            s,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn labels_come_from_title_then_label_and_ids_are_added_where_missing() {
        let t = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape">
          <g inkscape:label="Layer A"><title>Group title</title><rect id="r1"><title> Red   box </title></rect></g>
          <path d="M0 0"/><circle inkscape:label="Dot" id="c"/>
          <path d="M1 1"><title>Plain</title></path></svg>"#;
        let d = doc(t);
        let n = name_pass(t, &d);
        assert_eq!(n.labels.get("r1").map(String::as_str), Some("Red box"));
        assert_eq!(n.labels.get("c").map(String::as_str), Some("Dot"));
        let values: Vec<&str> = n.labels.values().map(String::as_str).collect();
        assert!(values.contains(&"Group title"), "{values:?}");
        assert!(values.contains(&"Plain"));
        assert!(!values.contains(&"Layer A"), "title beats label");
        let patched = n.patched.expect("ids added");
        assert!(patched.contains("<g id=\"nvp-label-0\""), "{patched}");
        assert!(roxmltree::Document::parse(&patched).is_ok());
        assert_eq!(patched.matches(PRIVATE).count(), 2);
    }

    #[test]
    fn labels_are_cleaned() {
        assert_eq!(clean_label("  a\u{0}b\n\tc  ").as_deref(), Some("ab c"));
        assert_eq!(clean_label("\u{7}\n"), None);
        let long = "x".repeat(500);
        assert_eq!(clean_label(&long).unwrap().chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn use_copies_of_copies_are_counted_without_building_them() {
        let mut s =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg"><defs><g id="l0"><rect/></g>"#);
        for d in 1..=9 {
            s.push_str(&format!("<g id=\"l{d}\">"));
            for _ in 0..10 {
                s.push_str(&format!("<use href=\"#l{}\"/>", d - 1));
            }
            s.push_str("</g>");
        }
        s.push_str("</defs><use href=\"#l9\"/></svg>");
        assert!(expansion_too_large(&doc(&s)));
        let ok = r##"<svg xmlns="http://www.w3.org/2000/svg"><defs><g id="a"><rect/></g></defs><use href="#a"/><use href="#a"/><g id="a2"><use href="#a2"/></g></svg>"##;
        assert!(!expansion_too_large(&doc(ok)));
    }

    #[test]
    fn text_on_a_path_too_large_is_found_through_copies_and_viewports() {
        // The path reaches 30 units from the origin.
        let svg = |defs: &str, body: &str| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><path id="p" d="M0 0 C10 10 20 0 30 30"/>{defs}</defs>{body}</svg>"##
            )
        };
        let text = r##"<text><textPath href="#p">on a path</textPath></text>"##;
        let too_large = |s: &str| text_path_too_large(&doc(s));
        assert!(!too_large(&svg("", text)));
        // Scales multiply along the chain of `<use>` copies: 30 x 10^5 x 10^4 = 3 x 10^10.
        let copies = svg(
            &format!(r#"<g id="t" transform="scale(1e5)">{text}</g>"#),
            r##"<use href="#t" transform="matrix(0 1e4 -1 0 0 0)"/>"##,
        );
        assert!(too_large(&copies));
        let fine = svg(
            &format!(r#"<g id="t" transform="scale(10)">{text}</g>"#),
            r##"<use href="#t" transform="scale(100)"/>"##,
        );
        assert!(!too_large(&fine));
        // A tiny viewBox in a big viewport, and a symbol shown big by its `<use>`.
        let viewport = svg(
            "",
            &format!(r#"<svg width="1e9" height="10" viewBox="0 0 1 1">{text}</svg>"#),
        );
        assert!(too_large(&viewport));
        let symbol = svg(
            &format!(r#"<symbol id="s" viewBox="0 0 1e-7 1e-7">{text}</symbol>"#),
            r##"<use href="#s" width="100" height="100"/>"##,
        );
        assert!(too_large(&symbol));
        // A path that is itself huge (the case that hung usvg), also when it shares its id.
        let huge = svg(
            r#"<rect id="r" width="10" height="10"/><rect id="r" width="9e14" height="10"/>"#,
            r##"<text><textPath href="#r">on a path</textPath></text>"##,
        );
        assert!(too_large(&huge));
        // A huge scale over anything but text on a path is no reason, and a loop of copies ends.
        let shapes = svg(
            "",
            r#"<g transform="scale(1e12)"><rect width="1" height="1"/></g>"#,
        );
        assert!(!too_large(&shapes));
        let looped = svg(
            "",
            &format!(r##"<g id="a" transform="scale(1e12)"><use href="#a"/></g>{text}"##),
        );
        assert!(!too_large(&looped));
    }
}
