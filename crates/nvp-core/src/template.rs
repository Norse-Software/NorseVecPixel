//! Animation templates: an ordinary (animated) document plus a manifest that names the few
//! settings a person fills in (texts, pictures, colours, numbers, the length, on/off switches)
//! and which layer properties each of them drives. The manifest travels as `template.json`
//! inside the `.nvp` file (see `nvp_io::animtemplate` and docs/TEMPLATES.md); readers that do
//! not know it open the file as a plain document.
//!
//! The current value of a setting is never stored twice: it is read from the document (the
//! text of the first target layer, its colour, the timeline length ...), so undo, the Layers
//! panel and the form always agree. The manifest only holds names, defaults and ranges.

use crate::{Document, LayerId, LayerKind};

/// Format name and version written into `template.json`.
pub const TEMPLATE_FORMAT: &str = "norsevecpixel-template";
pub const TEMPLATE_VERSION: u32 = 1;
/// Limits of a manifest (anything above is cut by `sanitize`).
pub const MAX_PARAMS: usize = 32;
pub const MAX_TARGETS: usize = 16;
pub const MAX_TAGS: usize = 16;
pub const MAX_ID: usize = 40;
pub const MAX_NAME: usize = 80;
pub const MAX_DESCRIPTION: usize = 300;
pub const MAX_TAG: usize = 32;
/// Longest text a text setting's default may have.
pub const MAX_DEFAULT_TEXT: usize = 400;
/// Shortest and longest length a duration setting allows, in seconds.
pub const MIN_DURATION: f64 = 0.25;
pub const MAX_DURATION: f64 = 600.0;

/// The gallery's sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, PartialOrd, Ord)]
pub enum Category {
    #[default]
    Titles,
    LowerThirds,
    Transitions,
    LogoReveals,
    Social,
    Slideshows,
    Other,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Titles,
        Category::LowerThirds,
        Category::Transitions,
        Category::LogoReveals,
        Category::Social,
        Category::Slideshows,
        Category::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Category::Titles => "titles",
            Category::LowerThirds => "lower-thirds",
            Category::Transitions => "transitions",
            Category::LogoReveals => "logo-reveals",
            Category::Social => "social",
            Category::Slideshows => "slideshows",
            Category::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Titles => "Titles",
            Category::LowerThirds => "Lower thirds",
            Category::Transitions => "Transitions",
            Category::LogoReveals => "Logo reveals",
            Category::Social => "Social",
            Category::Slideshows => "Slideshows",
            Category::Other => "Other",
        }
    }

    pub fn from_id(s: &str) -> Option<Category> {
        let s = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL.into_iter().find(|c| c.id() == s)
    }
}

/// What kind of value a setting takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// Words of one or more text layers.
    Text,
    /// A picture put into one or more picture frames.
    Picture,
    /// A colour of shapes, text or solid fill layers.
    Colour,
    /// A number of a layer property (opacity, stroke width, a filter setting ...).
    Number,
    /// The length of the whole animation in seconds (every key is moved with it).
    Duration,
    /// Shows or hides layers.
    Toggle,
}

impl ParamKind {
    pub const ALL: [ParamKind; 6] = [
        ParamKind::Text,
        ParamKind::Picture,
        ParamKind::Colour,
        ParamKind::Number,
        ParamKind::Duration,
        ParamKind::Toggle,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ParamKind::Text => "text",
            ParamKind::Picture => "picture",
            ParamKind::Colour => "colour",
            ParamKind::Number => "number",
            ParamKind::Duration => "duration",
            ParamKind::Toggle => "toggle",
        }
    }

    pub fn from_id(s: &str) -> Option<ParamKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "color" => Some(ParamKind::Colour),
            "bool" | "switch" => Some(ParamKind::Toggle),
            "image" => Some(ParamKind::Picture),
            other => Self::ALL.into_iter().find(|k| k.id() == other),
        }
    }
}

/// Which part of a layer a target drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetWhat {
    /// The words of a text layer.
    Text,
    /// The picture of a picture frame.
    Picture,
    /// The solid fill of a shape.
    Fill,
    /// The solid stroke of a shape.
    Stroke,
    /// The colour of a text layer (every letter).
    TextColour,
    /// The colour of a solid fill layer.
    FillLayer,
    /// Whether the layer shows.
    Visible,
    /// A number property (see `anim::Prop::parse`; `Prop::Opacity` = layer opacity ...).
    Prop(crate::anim::Prop),
}

impl TargetWhat {
    pub fn id(self) -> String {
        match self {
            TargetWhat::Text => "text".into(),
            TargetWhat::Picture => "picture".into(),
            TargetWhat::Fill => "fill".into(),
            TargetWhat::Stroke => "stroke".into(),
            TargetWhat::TextColour => "text_colour".into(),
            TargetWhat::FillLayer => "fill_layer".into(),
            TargetWhat::Visible => "visible".into(),
            TargetWhat::Prop(p) => format!("prop:{}", p.id()),
        }
    }

    pub fn parse(s: &str) -> Option<TargetWhat> {
        let s = s.trim();
        Some(match s {
            "text" => TargetWhat::Text,
            "picture" | "image" => TargetWhat::Picture,
            "fill" => TargetWhat::Fill,
            "stroke" => TargetWhat::Stroke,
            "text_colour" | "text_color" => TargetWhat::TextColour,
            "fill_layer" => TargetWhat::FillLayer,
            "visible" => TargetWhat::Visible,
            _ => TargetWhat::Prop(crate::anim::Prop::parse(s.strip_prefix("prop:")?)?),
        })
    }

    /// The kind of setting this target belongs to.
    pub fn kind(self) -> ParamKind {
        match self {
            TargetWhat::Text => ParamKind::Text,
            TargetWhat::Picture => ParamKind::Picture,
            TargetWhat::Fill
            | TargetWhat::Stroke
            | TargetWhat::TextColour
            | TargetWhat::FillLayer => ParamKind::Colour,
            TargetWhat::Visible => ParamKind::Toggle,
            TargetWhat::Prop(_) => ParamKind::Number,
        }
    }

    /// Whether layer `id` of `doc` has this part.
    pub fn fits(self, doc: &Document, id: LayerId) -> bool {
        let Some(layer) = doc.layer(id) else {
            return false;
        };
        match self {
            TargetWhat::Text | TargetWhat::TextColour => doc.text(id).is_some(),
            TargetWhat::Picture => doc.imageframe(id).is_some(),
            TargetWhat::Fill => doc
                .vector(id)
                .is_some_and(|v| matches!(v.fill, Some(crate::Paint::Solid(_)))),
            TargetWhat::Stroke => doc
                .vector(id)
                .and_then(|v| v.stroke.as_ref())
                .is_some_and(|s| matches!(s.paint, crate::Paint::Solid(_))),
            TargetWhat::FillLayer => {
                layer.kind == LayerKind::Fill
                    && matches!(doc.fill(id), Some(crate::fill::FillData::Solid { .. }))
            }
            TargetWhat::Visible => true,
            TargetWhat::Prop(p) => {
                p.dims() == 1
                    && !p.is_transform()
                    && p != crate::anim::Prop::Visible
                    && crate::anim::prop::applies(doc, id, p)
            }
        }
    }
}

/// One layer part a setting drives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamTarget {
    pub layer: LayerId,
    pub what: TargetWhat,
}

/// A default value.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamDefault {
    None,
    Text(String),
    Colour([u8; 4]),
    Number(f64),
    Bool(bool),
}

/// One setting of the form.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateParam {
    /// Short name agents use ("title", "accent", "length").
    pub id: String,
    /// What the form shows.
    pub label: String,
    pub kind: ParamKind,
    /// Empty only for `Duration` (it drives the whole timeline).
    pub targets: Vec<ParamTarget>,
    pub default: ParamDefault,
    /// Range of a number or duration (ignored otherwise).
    pub min: f64,
    pub max: f64,
}

impl TemplateParam {
    /// A setting with an empty range and no default.
    pub fn new(id: &str, label: &str, kind: ParamKind, targets: Vec<ParamTarget>) -> Self {
        let (min, max) = match kind {
            ParamKind::Duration => (MIN_DURATION, 60.0),
            ParamKind::Number => (0.0, 1.0),
            _ => (0.0, 0.0),
        };
        TemplateParam {
            id: id.into(),
            label: label.into(),
            kind,
            targets,
            default: ParamDefault::None,
            min,
            max,
        }
    }

    pub fn with_default(mut self, d: ParamDefault) -> Self {
        self.default = d;
        self
    }

    pub fn with_range(mut self, min: f64, max: f64) -> Self {
        self.min = min;
        self.max = max;
        self
    }
}

/// The manifest of an animation template.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TemplateManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: Category,
    pub tags: Vec<String>,
    /// Canvas size the template was made for.
    pub size: (u32, u32),
    /// The moment the gallery shows as its still picture, in seconds.
    pub poster: f64,
    pub params: Vec<TemplateParam>,
}

/// Turns any text into an id: lower-case ASCII letters, digits and '-' only, at most
/// `MAX_ID` characters; empty when nothing usable is left.
pub fn clean_id(s: &str) -> String {
    crate::meme::clean_id(s).chars().take(MAX_ID).collect()
}

/// A name or label without control or direction-changing characters, cut to `max`.
pub fn clean_text(s: &str, max: usize) -> String {
    crate::meme::clean_text(s, max)
}

fn fin(x: f64, or: f64) -> f64 {
    if x.is_finite() { x } else { or }
}

impl TemplateManifest {
    /// Brings everything into range: ids cleaned and unique, texts cut, limits kept, ranges
    /// ordered. Returns false when the manifest has no usable id or name.
    pub fn sanitize(&mut self) -> bool {
        self.id = clean_id(&self.id);
        self.name = clean_text(&self.name, MAX_NAME);
        if self.id.is_empty() {
            self.id = clean_id(&self.name);
        }
        self.description = clean_text(&self.description, MAX_DESCRIPTION);
        let mut tags: Vec<String> = Vec::new();
        for t in &self.tags {
            let t: String = clean_id(t).chars().take(MAX_TAG).collect();
            if !t.is_empty() && !tags.contains(&t) && tags.len() < MAX_TAGS {
                tags.push(t);
            }
        }
        self.tags = tags;
        self.size = (self.size.0.min(100_000), self.size.1.min(100_000));
        self.poster = fin(self.poster, 0.0).clamp(0.0, MAX_DURATION);
        self.params.truncate(MAX_PARAMS);
        let mut seen: Vec<String> = Vec::new();
        for p in &mut self.params {
            let mut id = clean_id(&p.id);
            if id.is_empty() {
                id = clean_id(&p.label);
            }
            if id.is_empty() {
                id = "setting".into();
            }
            let base = id.clone();
            let mut n = 2;
            while seen.contains(&id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            seen.push(id.clone());
            p.id = id;
            p.label = clean_text(&p.label, MAX_NAME);
            if p.label.is_empty() {
                p.label = p.id.clone();
            }
            p.targets.truncate(MAX_TARGETS);
            let kind = p.kind;
            p.targets.retain(|t| t.what.kind() == kind);
            let (lo, hi) = match kind {
                ParamKind::Duration => (MIN_DURATION, MAX_DURATION),
                _ => (-1e7, 1e7),
            };
            let (a, b) = (fin(p.min, lo).clamp(lo, hi), fin(p.max, hi).clamp(lo, hi));
            (p.min, p.max) = if a <= b { (a, b) } else { (b, a) };
            p.default = match std::mem::replace(&mut p.default, ParamDefault::None) {
                ParamDefault::Text(t) if kind == ParamKind::Text => {
                    ParamDefault::Text(t.chars().take(MAX_DEFAULT_TEXT).collect())
                }
                ParamDefault::Colour(c) if kind == ParamKind::Colour => ParamDefault::Colour(c),
                ParamDefault::Number(x)
                    if matches!(kind, ParamKind::Number | ParamKind::Duration) =>
                {
                    ParamDefault::Number(fin(x, p.min).clamp(p.min, p.max))
                }
                ParamDefault::Bool(b) if kind == ParamKind::Toggle => ParamDefault::Bool(b),
                _ => ParamDefault::None,
            };
        }
        !self.id.is_empty() && !self.name.is_empty()
    }

    /// Drops targets whose layer is missing or of the wrong kind, then settings left without a
    /// target (a duration needs none). Notes say what went and why.
    pub fn check_against(&mut self, doc: &Document, notes: &mut Vec<String>) {
        for p in &mut self.params {
            let before = p.targets.len();
            p.targets.retain(|t| t.what.fits(doc, t.layer));
            if p.targets.len() < before {
                notes.push(format!(
                    "Setting '{}': {} target(s) left out (the layer is gone or of another kind).",
                    p.label,
                    before - p.targets.len()
                ));
            }
        }
        self.params.retain(|p| {
            let keep = p.kind == ParamKind::Duration || !p.targets.is_empty();
            if !keep {
                notes.push(format!(
                    "Setting '{}' was left out: it drives nothing in the document.",
                    p.label
                ));
            }
            keep
        });
    }

    pub fn param(&self, id: &str) -> Option<&TemplateParam> {
        self.params
            .iter()
            .find(|p| p.id == id || p.label.eq_ignore_ascii_case(id))
    }
}

impl Document {
    /// The animation template manifest (see `template.rs`).
    pub fn template(&self) -> Option<&TemplateManifest> {
        self.template.as_ref()
    }

    /// Sets or clears the template manifest (not an undo step; it only names settings).
    pub fn set_template(&mut self, m: Option<TemplateManifest>) {
        self.template = m;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Prop;

    #[test]
    fn sanitize_cleans_ids_ranges_and_mismatched_targets() {
        let mut m = TemplateManifest {
            id: "  My Title!! ".into(),
            name: "My title\u{202e}".into(),
            tags: vec!["Bold".into(), "bold".into(), "".into()],
            poster: f64::NAN,
            params: vec![
                TemplateParam::new(
                    "Title",
                    "Title",
                    ParamKind::Text,
                    vec![ParamTarget {
                        layer: LayerId(1),
                        what: TargetWhat::Fill,
                    }],
                ),
                TemplateParam::new("title", "Again", ParamKind::Duration, vec![])
                    .with_range(1e9, -5.0)
                    .with_default(ParamDefault::Number(f64::INFINITY)),
                TemplateParam::new(
                    "x",
                    "X",
                    ParamKind::Number,
                    vec![ParamTarget {
                        layer: LayerId(2),
                        what: TargetWhat::Prop(Prop::Opacity),
                    }],
                )
                .with_default(ParamDefault::Text("no".into())),
            ],
            ..Default::default()
        };
        assert!(m.sanitize());
        assert_eq!(m.id, "my-title");
        assert_eq!(m.name, "My title");
        assert_eq!(m.tags, vec!["bold".to_string()]);
        assert_eq!(m.poster, 0.0);
        assert!(
            m.params[0].targets.is_empty(),
            "a fill target is no text target"
        );
        assert_eq!(m.params[1].id, "title-2");
        assert_eq!(
            (m.params[1].min, m.params[1].max),
            (MIN_DURATION, MAX_DURATION)
        );
        assert_eq!(m.params[1].default, ParamDefault::Number(MIN_DURATION));
        assert_eq!(m.params[2].default, ParamDefault::None);
    }

    #[test]
    fn targets_and_kinds_round_trip_through_their_words() {
        for w in [
            TargetWhat::Text,
            TargetWhat::Picture,
            TargetWhat::Fill,
            TargetWhat::Stroke,
            TargetWhat::TextColour,
            TargetWhat::FillLayer,
            TargetWhat::Visible,
            TargetWhat::Prop(Prop::Opacity),
            TargetWhat::Prop(Prop::ShapeStrokeWidth),
        ] {
            assert_eq!(TargetWhat::parse(&w.id()), Some(w));
        }
        for k in ParamKind::ALL {
            assert_eq!(ParamKind::from_id(k.id()), Some(k));
        }
        for c in Category::ALL {
            assert_eq!(Category::from_id(c.id()), Some(c));
        }
        assert_eq!(TargetWhat::parse("prop:nothing"), None);
    }

    #[test]
    fn settings_without_layers_are_dropped_with_a_note() {
        let doc = Document::new(100, 100, 72.0);
        let mut m = TemplateManifest {
            id: "a".into(),
            name: "A".into(),
            params: vec![
                TemplateParam::new(
                    "t",
                    "T",
                    ParamKind::Text,
                    vec![ParamTarget {
                        layer: LayerId(77),
                        what: TargetWhat::Text,
                    }],
                ),
                TemplateParam::new("len", "Length", ParamKind::Duration, vec![]),
            ],
            ..Default::default()
        };
        let mut notes = Vec::new();
        m.check_against(&doc, &mut notes);
        assert_eq!(m.params.len(), 1);
        assert_eq!(m.params[0].kind, ParamKind::Duration);
        assert_eq!(notes.len(), 2);
    }
}
