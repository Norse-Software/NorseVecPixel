//! `manifest.json`: what a plugin is and what it offers. Everything in it is checked: a plugin
//! file is somebody else's text.

use serde::Deserialize;

const FORMAT: &str = "norsevecpixel-plugin";
/// The newest manifest layout this program reads (1 and 2 are read; 2 adds `permissions` and
/// the `reads` of commands).
pub const MANIFEST_VERSION: u32 = 2;
/// The command groups a plugin may ask for (looking is always allowed). AI services and
/// preferences are never handed to a plugin.
pub const PERMISSIONS: [&str; 3] = ["edit", "view", "files"];
/// What a command can ask to be given besides the document summary.
pub const READS: [&str; 3] = ["pixels", "selection", "contents"];
/// A manifest is small; anything bigger is not one.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_FILTERS: usize = 32;
pub const MAX_PARAMS: usize = 16;
pub const MAX_CHOICES: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    /// A number between `min` and `max`.
    Float {
        min: f32,
        max: f32,
        default: f32,
    },
    /// A whole number.
    Int {
        min: i32,
        max: i32,
        default: i32,
    },
    On {
        default: bool,
    },
    /// One of a list, given to the plugin as its position (0, 1, ...).
    Choice {
        options: Vec<String>,
        default: usize,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamDecl {
    pub id: String,
    pub label: String,
    pub kind: ParamKind,
}

impl ParamDecl {
    /// The value the plugin starts with.
    pub fn default_value(&self) -> f32 {
        match &self.kind {
            ParamKind::Float { default, .. } => *default,
            ParamKind::Int { default, .. } => *default as f32,
            ParamKind::On { default } => f32::from(u8::from(*default)),
            ParamKind::Choice { default, .. } => *default as f32,
        }
    }

    /// `value` brought into the allowed range (what the plugin is given).
    pub fn clamp(&self, value: f32) -> f32 {
        let v = if value.is_finite() {
            value
        } else {
            self.default_value()
        };
        match &self.kind {
            ParamKind::Float { min, max, .. } => v.clamp(*min, *max),
            ParamKind::Int { min, max, .. } => v.round().clamp(*min as f32, *max as f32),
            ParamKind::On { .. } => f32::from(u8::from(v >= 0.5)),
            ParamKind::Choice { options, .. } => v.round().clamp(0.0, (options.len() - 1) as f32),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilterDecl {
    pub id: String,
    pub name: String,
    pub description: String,
    pub params: Vec<ParamDecl>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    /// The module's file name inside the plugin folder.
    pub wasm: String,
    pub filters: Vec<FilterDecl>,
    pub commands: Vec<CommandDecl>,
    pub formats: Vec<FormatDecl>,
    pub ai_providers: Vec<AiProviderDecl>,
    /// 1 or 2.
    pub manifest_version: u32,
    /// Command groups (from `PERMISSIONS`) the plugin's commands want to call registry commands
    /// of. Nothing is granted until the user ticks it.
    pub permissions: Vec<String>,
}

impl Manifest {
    /// True when the plugin uses something of interface version 2 (permissions or reads), so
    /// its module must speak version 2.
    pub fn needs_v2(&self) -> bool {
        !self.permissions.is_empty() || self.commands.iter().any(|c| !c.reads.is_empty())
    }
}

/// The AI actions a plugin may provide (the names used in the manifest and in the messages).
pub const AI_ACTIONS: [&str; 8] = [
    "text_to_image",
    "remove_background",
    "describe_image",
    "edit_image",
    "inpaint",
    "erase_object",
    "upscale",
    "outpaint",
];

/// An AI service a plugin offers. The plugin only PREPARES requests and READS answers; the
/// program sends them, and only to `hosts` the user has allowed.
#[derive(Clone, Debug, PartialEq)]
pub struct AiProviderDecl {
    pub id: String,
    pub name: String,
    pub description: String,
    pub actions: Vec<String>,
    pub needs_key: bool,
    pub default_endpoint: String,
    pub default_model: String,
    pub default_vision_model: String,
    /// The servers (host names, no scheme or port) the plugin wants to contact.
    pub hosts: Vec<String>,
}

/// A host name as it may be written in a manifest: lower-case letters, digits, dots and dashes.
pub fn valid_host(h: &str) -> bool {
    let ok_chars = h
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-'));
    ok_chars
        && !h.is_empty()
        && h.len() <= 100
        && !h.starts_with(['.', '-'])
        && !h.ends_with(['.', '-'])
        && !h.contains("..")
}

/// A file format a plugin reads and/or writes (a picture: one image per file).
#[derive(Clone, Debug, PartialEq)]
pub struct FormatDecl {
    pub id: String,
    pub name: String,
    pub description: String,
    /// File name endings without the dot, lower case.
    pub extensions: Vec<String>,
    pub import: bool,
    pub export: bool,
    /// Settings of the export (given to the plugin like a filter's).
    pub params: Vec<ParamDecl>,
}

/// A menu command: like a filter it has settings, but it works on the document, not on pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandDecl {
    pub id: String,
    pub name: String,
    pub description: String,
    pub params: Vec<ParamDecl>,
    /// What the command is given besides the document summary (from `READS`).
    pub reads: Vec<String>,
}

#[derive(Deserialize)]
struct Raw {
    format: String,
    manifest_version: u32,
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    wasm: String,
    #[serde(default)]
    filters: Vec<RawFilter>,
    #[serde(default)]
    commands: Vec<RawFilter>,
    #[serde(default)]
    formats: Vec<RawFormat>,
    #[serde(default)]
    ai_providers: Vec<RawAiProvider>,
    #[serde(default)]
    permissions: Vec<String>,
}

#[derive(Deserialize)]
struct RawAiProvider {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    actions: Vec<String>,
    #[serde(default)]
    needs_key: bool,
    #[serde(default)]
    default_endpoint: String,
    #[serde(default)]
    default_model: String,
    #[serde(default)]
    default_vision_model: String,
    hosts: Vec<String>,
}

#[derive(Deserialize)]
struct RawFormat {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    extensions: Vec<String>,
    #[serde(default)]
    import: bool,
    #[serde(default)]
    export: bool,
    #[serde(default)]
    params: Vec<RawParam>,
}

#[derive(Deserialize)]
struct RawFilter {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    params: Vec<RawParam>,
    #[serde(default)]
    reads: Vec<String>,
}

#[derive(Deserialize)]
struct RawParam {
    id: String,
    label: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    default: Option<f64>,
    #[serde(default)]
    options: Vec<String>,
}

fn short_text(s: &str, what: &str, max: usize) -> Result<String, String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > max || t.chars().any(|c| c.is_control()) {
        return Err(format!(
            "{what} must be 1 to {max} characters without control characters"
        ));
    }
    Ok(t.to_string())
}

fn optional_text(s: &str, what: &str, max: usize) -> Result<String, String> {
    let t = s.trim();
    if t.chars().count() > max || t.chars().any(|c| c.is_control() && c != '\n') {
        return Err(format!("{what} is too long or has control characters"));
    }
    Ok(t.to_string())
}

fn ident(s: &str, what: &str) -> Result<String, String> {
    let ok = !s.is_empty()
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if ok {
        Ok(s.to_string())
    } else {
        Err(format!(
            "{what} \"{s}\" must be 1 to 40 of a-z, 0-9, - and _"
        ))
    }
}

/// The settings of a filter or command, checked.
fn parse_params(raw: Vec<RawParam>) -> Result<Vec<ParamDecl>, String> {
    if raw.len() > MAX_PARAMS {
        return Err(format!("an action may have at most {MAX_PARAMS} settings"));
    }
    let mut params: Vec<ParamDecl> = Vec::new();
    for p in raw {
        let pid = ident(&p.id, "a setting id")?;
        if params.iter().any(|x| x.id == pid) {
            return Err(format!("two settings have the id \"{pid}\""));
        }
        let finite = |v: Option<f64>, d: f64| -> Result<f64, String> {
            let v = v.unwrap_or(d);
            if v.is_finite() {
                Ok(v)
            } else {
                Err("a number in the manifest is not finite".into())
            }
        };
        let kind = match p.kind.as_str() {
            "float" => {
                let (min, max) = (finite(p.min, 0.0)? as f32, finite(p.max, 1.0)? as f32);
                if min >= max {
                    return Err(format!("setting \"{pid}\": min must be below max"));
                }
                let default = (finite(p.default, f64::from(min))? as f32).clamp(min, max);
                ParamKind::Float { min, max, default }
            }
            "int" => {
                let (min, max) = (
                    finite(p.min, 0.0)?.round() as i32,
                    finite(p.max, 100.0)?.round() as i32,
                );
                if min >= max {
                    return Err(format!("setting \"{pid}\": min must be below max"));
                }
                let default = (finite(p.default, f64::from(min))?.round() as i32).clamp(min, max);
                ParamKind::Int { min, max, default }
            }
            "bool" => ParamKind::On {
                default: finite(p.default, 0.0)? >= 0.5,
            },
            "choice" => {
                if p.options.is_empty() || p.options.len() > MAX_CHOICES {
                    return Err(format!("setting \"{pid}\": 1 to {MAX_CHOICES} options"));
                }
                let options = p
                    .options
                    .iter()
                    .map(|o| short_text(o, "an option", 60))
                    .collect::<Result<Vec<_>, _>>()?;
                let default =
                    (finite(p.default, 0.0)?.round().max(0.0) as usize).min(options.len() - 1);
                ParamKind::Choice { options, default }
            }
            other => {
                return Err(format!("setting \"{pid}\": unknown type \"{other}\""));
            }
        };
        params.push(ParamDecl {
            id: pid,
            label: short_text(&p.label, "a setting label", 60)?,
            kind,
        });
    }
    Ok(params)
}

impl Manifest {
    /// Reads and checks a manifest.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err("the manifest is too big".into());
        }
        let raw: Raw = serde_json::from_str(text).map_err(|e| format!("not a manifest: {e}"))?;
        if raw.format != FORMAT {
            return Err("not a Norse Vecpixel plugin manifest".into());
        }
        if !(1..=MANIFEST_VERSION).contains(&raw.manifest_version) {
            return Err(format!(
                "the manifest is version {}, this program reads versions 1 to {MANIFEST_VERSION}",
                raw.manifest_version
            ));
        }
        let v2 = raw.manifest_version >= 2;
        if !v2 && (!raw.permissions.is_empty() || raw.commands.iter().any(|c| !c.reads.is_empty()))
        {
            return Err("\"permissions\" and \"reads\" need \"manifest_version\": 2".into());
        }
        if raw.filters.iter().any(|f| !f.reads.is_empty()) {
            return Err("\"reads\" belongs to commands, not to filters".into());
        }
        let mut permissions: Vec<String> = Vec::new();
        for p in &raw.permissions {
            let p = p.trim().to_ascii_lowercase();
            if !PERMISSIONS.contains(&p.as_str()) {
                return Err(format!(
                    "\"{p}\" is not a permission a plugin can ask for (only {})",
                    PERMISSIONS.join(", ")
                ));
            }
            if !permissions.contains(&p) {
                permissions.push(p);
            }
        }
        let wasm = raw.wasm.trim().to_string();
        let file_ok = wasm.len() <= 80
            && wasm.ends_with(".wasm")
            && !wasm.starts_with('.')
            && wasm
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !file_ok {
            return Err("\"wasm\" must be a plain file name ending in .wasm".into());
        }
        if raw.filters.len() > MAX_FILTERS {
            return Err(format!("a plugin may have at most {MAX_FILTERS} filters"));
        }
        let mut filters: Vec<FilterDecl> = Vec::new();
        for f in raw.filters {
            let id = ident(&f.id, "a filter id")?;
            if filters.iter().any(|x| x.id == id) {
                return Err(format!("two filters have the id \"{id}\""));
            }
            let params = parse_params(f.params)?;
            filters.push(FilterDecl {
                id,
                name: short_text(&f.name, "a filter name", 60)?,
                description: optional_text(&f.description, "a description", 300)?,
                params,
            });
        }
        if raw.commands.len() > MAX_FILTERS {
            return Err(format!("a plugin may have at most {MAX_FILTERS} commands"));
        }
        let mut commands: Vec<CommandDecl> = Vec::new();
        for c in raw.commands {
            let id = ident(&c.id, "a command id")?;
            if commands.iter().any(|x| x.id == id) {
                return Err(format!("two commands have the id \"{id}\""));
            }
            let mut reads: Vec<String> = Vec::new();
            for r in &c.reads {
                if !READS.contains(&r.as_str()) {
                    return Err(format!(
                        "command \"{id}\": \"{r}\" cannot be read (only {})",
                        READS.join(", ")
                    ));
                }
                if !reads.contains(r) {
                    reads.push(r.clone());
                }
            }
            commands.push(CommandDecl {
                id,
                name: short_text(&c.name, "a command name", 60)?,
                description: optional_text(&c.description, "a description", 300)?,
                params: parse_params(c.params)?,
                reads,
            });
        }
        if raw.formats.len() > MAX_FILTERS {
            return Err(format!(
                "a plugin may have at most {MAX_FILTERS} file formats"
            ));
        }
        let mut formats: Vec<FormatDecl> = Vec::new();
        for f in raw.formats {
            let id = ident(&f.id, "a format id")?;
            if formats.iter().any(|x| x.id == id) {
                return Err(format!("two formats have the id \"{id}\""));
            }
            if !f.import && !f.export {
                return Err(format!("format \"{id}\" neither imports nor exports"));
            }
            if f.extensions.is_empty() || f.extensions.len() > 8 {
                return Err(format!("format \"{id}\" needs 1 to 8 file extensions"));
            }
            let mut extensions: Vec<String> = Vec::new();
            for e in &f.extensions {
                let e = e.trim().trim_start_matches('.').to_ascii_lowercase();
                let ok = !e.is_empty()
                    && e.len() <= 10
                    && e.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
                if !ok {
                    return Err(format!(
                        "\"{e}\" is not a file extension (letters and digits)"
                    ));
                }
                if !extensions.contains(&e) {
                    extensions.push(e);
                }
            }
            formats.push(FormatDecl {
                id,
                name: short_text(&f.name, "a format name", 60)?,
                description: optional_text(&f.description, "a description", 300)?,
                extensions,
                import: f.import,
                export: f.export,
                params: parse_params(f.params)?,
            });
        }
        if raw.ai_providers.len() > 8 {
            return Err("a plugin may offer at most 8 AI services".into());
        }
        let mut ai_providers: Vec<AiProviderDecl> = Vec::new();
        for p in raw.ai_providers {
            let id = ident(&p.id, "an AI service id")?;
            if ai_providers.iter().any(|x| x.id == id) {
                return Err(format!("two AI services have the id \"{id}\""));
            }
            if p.actions.is_empty() || p.actions.len() > AI_ACTIONS.len() {
                return Err(format!(
                    "AI service \"{id}\" needs 1 to {} actions",
                    AI_ACTIONS.len()
                ));
            }
            let mut actions: Vec<String> = Vec::new();
            for a in &p.actions {
                if !AI_ACTIONS.contains(&a.as_str()) {
                    return Err(format!("AI service \"{id}\": unknown action \"{a}\""));
                }
                if !actions.contains(a) {
                    actions.push(a.clone());
                }
            }
            if p.hosts.is_empty() || p.hosts.len() > 8 {
                return Err(format!(
                    "AI service \"{id}\" must name 1 to 8 servers it contacts"
                ));
            }
            let mut hosts: Vec<String> = Vec::new();
            for h in &p.hosts {
                let h = h.trim().to_ascii_lowercase();
                if !valid_host(&h) {
                    return Err(format!("\"{h}\" is not a server name"));
                }
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            let model = |m: &str, what: &str| -> Result<String, String> {
                let m = m.trim();
                if m.len() > 100 || m.chars().any(|c| c.is_control()) {
                    return Err(format!("{what} is not valid"));
                }
                Ok(m.to_string())
            };
            let endpoint = p.default_endpoint.trim().to_string();
            if endpoint.len() > 300 || endpoint.chars().any(|c| c.is_control()) {
                return Err("the default address is not valid".into());
            }
            ai_providers.push(AiProviderDecl {
                id,
                name: short_text(&p.name, "an AI service name", 60)?,
                description: optional_text(&p.description, "a description", 300)?,
                actions,
                needs_key: p.needs_key,
                default_endpoint: endpoint,
                default_model: model(&p.default_model, "the default model")?,
                default_vision_model: model(
                    &p.default_vision_model,
                    "the default model for looking",
                )?,
                hosts,
            });
        }
        Ok(Manifest {
            id: ident(&raw.id, "the plugin id")?,
            name: short_text(&raw.name, "the plugin name", 60)?,
            version: short_text(&raw.version, "the version", 30)?,
            description: optional_text(&raw.description, "the description", 600)?,
            author: optional_text(&raw.author, "the author", 100)?,
            wasm,
            filters,
            commands,
            formats,
            ai_providers,
            manifest_version: raw.manifest_version,
            permissions,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_example_plugins_of_the_sdk_have_valid_manifests() {
        let warm = include_str!("../../../sdk/examples/warm-tint/manifest.json");
        let m = Manifest::parse(warm).unwrap();
        assert_eq!((m.filters.len(), m.commands.len()), (1, 0));
        let number = include_str!("../../../sdk/examples/number-layers/manifest.json");
        let m = Manifest::parse(number).unwrap();
        assert_eq!((m.filters.len(), m.commands.len()), (0, 1));
        let ring = include_str!("../../../sdk/examples/star-ring/manifest.json");
        let m = Manifest::parse(ring).unwrap();
        assert_eq!(m.permissions, vec!["edit".to_string()]);
        assert!(m.needs_v2());
    }

    use super::*;

    const GOOD: &str = r#"{
      "format": "norsevecpixel-plugin", "manifest_version": 1,
      "id": "warm-tint", "name": "Warm Tint", "version": "1.0.0",
      "description": "Adds a warm tone.", "author": "Author", "wasm": "warm.wasm",
      "filters": [{"id": "warm", "name": "Warm", "params": [
        {"id": "amount", "label": "Amount", "type": "float", "min": 0, "max": 2, "default": 0.5},
        {"id": "steps", "label": "Steps", "type": "int", "min": 1, "max": 9, "default": 3},
        {"id": "keep", "label": "Keep alpha", "type": "bool", "default": 1},
        {"id": "mode", "label": "Mode", "type": "choice", "options": ["soft", "hard"], "default": 1}]}]
    }"#;

    #[test]
    fn a_good_manifest_is_read_and_its_settings_know_their_limits() {
        let m = Manifest::parse(GOOD).unwrap();
        assert_eq!((m.id.as_str(), m.wasm.as_str()), ("warm-tint", "warm.wasm"));
        let p = &m.filters[0].params;
        assert_eq!(p.len(), 4);
        assert_eq!(
            (
                p[0].default_value(),
                p[1].default_value(),
                p[2].default_value(),
                p[3].default_value()
            ),
            (0.5, 3.0, 1.0, 1.0)
        );
        // Values from the window are put into range before the plugin sees them.
        assert_eq!(p[0].clamp(9.0), 2.0);
        assert_eq!(p[0].clamp(f32::NAN), 0.5);
        assert_eq!(p[1].clamp(4.6), 5.0);
        assert_eq!(p[2].clamp(0.4), 0.0);
        assert_eq!(p[3].clamp(7.0), 1.0);
    }

    #[test]
    fn manifests_that_are_not_trustworthy_are_refused() {
        let with = |from: &str, to: &str| GOOD.replace(from, to);
        for (bad, why) in [
            (
                with("\"wasm\": \"warm.wasm\"", "\"wasm\": \"../warm.wasm\""),
                "path",
            ),
            (
                with("\"wasm\": \"warm.wasm\"", "\"wasm\": \"sub/warm.wasm\""),
                "folder",
            ),
            (
                with("\"wasm\": \"warm.wasm\"", "\"wasm\": \"warm.exe\""),
                "extension",
            ),
            (with("\"id\": \"warm-tint\"", "\"id\": \"Warm Tint\""), "id"),
            (
                with("\"manifest_version\": 1", "\"manifest_version\": 3"),
                "version",
            ),
            (with("norsevecpixel-plugin", "other"), "format"),
            (
                with("\"min\": 0, \"max\": 2", "\"min\": 2, \"max\": 0"),
                "range",
            ),
            (with("\"type\": \"bool\"", "\"type\": \"colour\""), "type"),
            (
                with("\"options\": [\"soft\", \"hard\"]", "\"options\": []"),
                "options",
            ),
            ("not json".to_string(), "json"),
            ("x".repeat(MAX_MANIFEST_BYTES + 1), "size"),
        ] {
            assert!(Manifest::parse(&bad).is_err(), "{why}");
        }
        // Too many settings and two filters with one id.
        let many: Vec<String> = (0..=MAX_PARAMS)
            .map(|i| format!(r#"{{"id":"p{i}","label":"P","type":"bool"}}"#))
            .collect();
        let big = with(
            r#""params": [
        {"id": "amount""#,
            &format!(
                r#""params": [{},
        {{"id": "amount""#,
                many.join(",")
            ),
        );
        assert!(Manifest::parse(&big).is_err());
        let twice = with(
            r#""filters": [{"id": "warm", "name": "Warm", "params": ["#,
            r#""filters": [{"id": "warm", "name": "A"}, {"id": "warm", "name": "Warm", "params": ["#,
        );
        assert!(Manifest::parse(&twice).is_err());
    }

    const SECOND_VERSION_JSON: &str = r#"{
      "format": "norsevecpixel-plugin", "manifest_version": 2,
      "id": "grid", "name": "Grid", "version": "2.0", "wasm": "g.wasm",
      "permissions": ["edit", "view", "edit"],
      "commands": [{"id": "make", "name": "Make a grid", "reads": ["pixels", "contents"]}]
    }"#;

    #[test]
    fn a_version_2_manifest_declares_permissions_and_reads() {
        let m = Manifest::parse(SECOND_VERSION_JSON).unwrap();
        assert_eq!(m.manifest_version, 2);
        assert_eq!(m.permissions, vec!["edit", "view"], "duplicates dropped");
        assert_eq!(m.commands[0].reads, vec!["pixels", "contents"]);
        assert!(m.needs_v2());
        // A version 1 manifest still reads, and needs no version 2 module.
        let v1 = Manifest::parse(GOOD).unwrap();
        assert!(!v1.needs_v2() && v1.permissions.is_empty());
        for (bad, why) in [
            (
                SECOND_VERSION_JSON.replace("\"view\"", "\"settings\""),
                "settings is never given",
            ),
            (
                SECOND_VERSION_JSON.replace("\"view\"", "\"ai\""),
                "ai is never given",
            ),
            (
                SECOND_VERSION_JSON.replace("\"contents\"", "\"files\""),
                "unknown read",
            ),
            (
                SECOND_VERSION_JSON.replace("\"manifest_version\": 2", "\"manifest_version\": 1"),
                "v2 fields in a v1 manifest",
            ),
            (
                SECOND_VERSION_JSON.replace("\"commands\"", "\"filters\""),
                "reads on a filter",
            ),
        ] {
            assert!(Manifest::parse(&bad).is_err(), "{why}");
        }
    }
}
