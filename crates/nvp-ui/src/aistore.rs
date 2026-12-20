//! What the AI window remembers between runs: the history of past requests and the person's
//! own prompt library. Both are small files in the program's configuration folder.
//!
//! No key and no full-size picture is ever written: a history entry holds the service, the
//! model, the kind of request, the text, the time, how it ended and a thumbnail of at most
//! `THUMB_SIDE` pixels. Files are read with hard limits and every field is cleaned, so a
//! damaged or hostile file only loses entries, never breaks the program.

use std::path::PathBuf;

use serde_json::{Value, json};

/// Entries kept in the history (the oldest drop out).
pub const MAX_HISTORY: usize = 50;
/// Saved prompts.
pub const MAX_PROMPTS: usize = 100;
/// The longest prompt, in characters.
pub const MAX_PROMPT_CHARS: usize = 4000;
/// The longest name of a saved prompt.
pub const MAX_NAME_CHARS: usize = 60;
/// The longest side of a history thumbnail.
pub const THUMB_SIDE: u32 = 128;
/// Bigger files are not read at all.
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SHORT: usize = 120;
const MAX_ERROR_CHARS: usize = 300;

/// How a request ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Done,
    Failed(String),
    /// The person stopped waiting; the service may still have worked on it.
    Cancelled,
}

impl Status {
    pub fn word(&self) -> &'static str {
        match self {
            Status::Done => "done",
            Status::Failed(_) => "failed",
            Status::Cancelled => "cancelled",
        }
    }
}

/// A small picture of a result (straight RGBA8).
#[derive(Clone, Debug, PartialEq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Thumb {
    /// A thumbnail of `img`, at most `THUMB_SIDE` on a side.
    pub fn of(img: &nvp_io::Rgba8Image) -> Option<Thumb> {
        if img.width == 0 || img.height == 0 {
            return None;
        }
        let (small, _) = copy_image(img).fit_within(THUMB_SIDE);
        (small.data.len() == small.width as usize * small.height as usize * 4).then_some(Thumb {
            width: small.width,
            height: small.height,
            rgba: small.data,
        })
    }
}

/// A copy of the pixels of a picture (the picture type is not `Clone`).
pub fn copy_image(img: &nvp_io::Rgba8Image) -> nvp_io::Rgba8Image {
    nvp_io::Rgba8Image {
        width: img.width,
        height: img.height,
        data: img.data.clone(),
        source_profile: None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub provider: String,
    pub model: String,
    /// "Picture", "Edit", "Describe" ... as the window words it.
    pub action: String,
    pub prompt: String,
    /// Seconds since 1970.
    pub time: u64,
    pub status: Status,
    pub thumb: Option<Thumb>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedPrompt {
    pub name: String,
    pub text: String,
}

/// The two lists and where they live.
#[derive(Default)]
pub struct Store {
    loaded: bool,
    history: Vec<Entry>,
    prompts: Vec<SavedPrompt>,
    next_id: u64,
    /// Another folder (tests); without one, tests keep everything in memory only.
    pub dir_override: Option<PathBuf>,
}

fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel"))
}

/// Keeps printable characters and cuts to `max` characters. Line breaks become spaces unless
/// `keep_lines`; tabs always become spaces.
pub fn clean(text: &str, max: usize, keep_lines: bool) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\t' || (keep_lines && *c == '\n') || *c == '\n')
        .filter(|c| !is_bidi(*c))
        .map(|c| match c {
            '\t' => ' ',
            '\n' if !keep_lines => ' ',
            c => c,
        })
        .take(max)
        .collect()
}

fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Store {
    fn dir(&self) -> Option<PathBuf> {
        if let Some(d) = &self.dir_override {
            return Some(d.clone());
        }
        if cfg!(test) { None } else { config_dir() }
    }

    fn read(&self, name: &str) -> Option<Value> {
        let path = self.dir()?.join(name);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn write(&self, name: &str, value: &Value) {
        let Some(dir) = self.dir() else { return };
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let path = dir.join(name);
        // Never write through a link.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return;
        }
        let Ok(bytes) = serde_json::to_vec(value) else {
            return;
        };
        let _ = nvp_core::atomicfile::write_bytes(&path, &bytes);
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Some(v) = self.read("ai-history.json") {
            self.history = parse_history(&v);
        }
        if let Some(v) = self.read("ai-prompts.json") {
            self.prompts = parse_prompts(&v);
        }
        self.next_id = self.history.iter().map(|e| e.id).max().map_or(1, |m| m + 1);
    }

    fn save_history(&self) {
        self.write("ai-history.json", &history_json(&self.history));
    }

    fn save_prompts(&self) {
        self.write("ai-prompts.json", &prompts_json(&self.prompts));
    }

    // ---- history ----

    /// Newest first.
    pub fn history(&mut self) -> Vec<Entry> {
        self.ensure_loaded();
        self.history.iter().rev().cloned().collect()
    }

    /// Adds an entry (its `id` is given here) and returns the id.
    pub fn add_entry(&mut self, mut e: Entry) -> u64 {
        self.ensure_loaded();
        e.id = self.next_id;
        self.next_id += 1;
        e.provider = clean(&e.provider, MAX_SHORT, false);
        e.model = clean(&e.model, MAX_SHORT, false);
        e.action = clean(&e.action, MAX_SHORT, false);
        e.prompt = clean(&e.prompt, MAX_PROMPT_CHARS, true);
        if let Status::Failed(m) = &e.status {
            e.status = Status::Failed(clean(m, MAX_ERROR_CHARS, false));
        }
        let id = e.id;
        self.history.push(e);
        while self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.save_history();
        id
    }

    /// Sets how an entry ended and its thumbnail.
    #[cfg(test)]
    pub fn finish_entry(&mut self, id: u64, status: Status, thumb: Option<Thumb>) {
        self.ensure_loaded();
        if let Some(e) = self.history.iter_mut().find(|e| e.id == id) {
            e.status = match status {
                Status::Failed(m) => Status::Failed(clean(&m, MAX_ERROR_CHARS, false)),
                s => s,
            };
            e.thumb = thumb;
            self.save_history();
        }
    }

    pub fn delete_entry(&mut self, id: u64) -> bool {
        self.ensure_loaded();
        let n = self.history.len();
        self.history.retain(|e| e.id != id);
        let gone = self.history.len() != n;
        if gone {
            self.save_history();
        }
        gone
    }

    pub fn clear_history(&mut self) {
        self.ensure_loaded();
        self.history.clear();
        self.save_history();
    }

    // ---- prompts ----

    pub fn prompts(&mut self) -> Vec<SavedPrompt> {
        self.ensure_loaded();
        self.prompts.clone()
    }

    /// Saves a prompt under a name (a name already there, in any case, is replaced).
    pub fn save_prompt(&mut self, name: &str, text: &str) -> Result<(), String> {
        self.ensure_loaded();
        let name = clean(name, MAX_NAME_CHARS, false).trim().to_string();
        if name.is_empty() {
            return Err("Give the prompt a name".into());
        }
        let text = text.trim();
        if text.is_empty() {
            return Err("The prompt is empty".into());
        }
        if text.chars().count() > MAX_PROMPT_CHARS {
            return Err(format!(
                "A prompt can have at most {MAX_PROMPT_CHARS} characters"
            ));
        }
        let text = clean(text, MAX_PROMPT_CHARS, true);
        if let Some(p) = self
            .prompts
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
        {
            p.name = name;
            p.text = text;
        } else {
            if self.prompts.len() >= MAX_PROMPTS {
                return Err(format!("At most {MAX_PROMPTS} prompts can be saved"));
            }
            self.prompts.push(SavedPrompt { name, text });
        }
        self.save_prompts();
        Ok(())
    }

    pub fn rename_prompt(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.ensure_loaded();
        let to = clean(to, MAX_NAME_CHARS, false).trim().to_string();
        if to.is_empty() {
            return Err("Give the prompt a name".into());
        }
        if !from.eq_ignore_ascii_case(&to)
            && self
                .prompts
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&to))
        {
            return Err("A prompt with that name exists already".into());
        }
        let Some(p) = self
            .prompts
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(from))
        else {
            return Err("No prompt has that name".into());
        };
        p.name = to;
        self.save_prompts();
        Ok(())
    }

    pub fn delete_prompt(&mut self, name: &str) -> bool {
        self.ensure_loaded();
        let n = self.prompts.len();
        self.prompts.retain(|p| !p.name.eq_ignore_ascii_case(name));
        let gone = self.prompts.len() != n;
        if gone {
            self.save_prompts();
        }
        gone
    }

    pub fn prompt(&mut self, name: &str) -> Option<SavedPrompt> {
        self.ensure_loaded();
        self.prompts
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .cloned()
    }
}

fn history_json(list: &[Entry]) -> Value {
    let entries: Vec<Value> = list
        .iter()
        .map(|e| {
            let (status, detail) = match &e.status {
                Status::Done => ("done", String::new()),
                Status::Failed(m) => ("failed", m.clone()),
                Status::Cancelled => ("cancelled", String::new()),
            };
            let thumb = e.thumb.as_ref().and_then(|t| {
                let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
                    width: t.width,
                    height: t.height,
                    data: t.rgba.clone(),
                    source_profile: None,
                })
                .ok()?;
                Some(nvp_core::base64::encode(&png))
            });
            json!({
                "id": e.id, "provider": e.provider, "model": e.model, "action": e.action,
                "prompt": e.prompt, "time": e.time, "status": status, "detail": detail,
                "thumb": thumb,
            })
        })
        .collect();
    json!({"format": "norsevecpixel-ai-history", "version": 1, "entries": entries})
}

fn text_of(v: &Value, key: &str, max: usize, keep_lines: bool) -> String {
    clean(
        v.get(key).and_then(Value::as_str).unwrap_or(""),
        max,
        keep_lines,
    )
}

/// Reads a history file's content; anything wrong with an entry drops that entry only.
pub fn parse_history(v: &Value) -> Vec<Entry> {
    let Some(list) = v.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = Vec::new();
    for e in list.iter().take(MAX_HISTORY * 2) {
        let Some(id) = e.get("id").and_then(Value::as_u64) else {
            continue;
        };
        if out.iter().any(|o| o.id == id) {
            continue;
        }
        let status = match e.get("status").and_then(Value::as_str) {
            Some("done") => Status::Done,
            Some("cancelled") => Status::Cancelled,
            Some("failed") => Status::Failed(text_of(e, "detail", MAX_ERROR_CHARS, false)),
            _ => continue,
        };
        let thumb = e
            .get("thumb")
            .and_then(Value::as_str)
            .filter(|s| s.len() < 400_000)
            .and_then(nvp_core::base64::decode)
            .and_then(|b| nvp_io::decode_image_bytes(&b, u64::from(THUMB_SIDE * THUMB_SIDE)).ok())
            .filter(|i| i.width <= THUMB_SIDE && i.height <= THUMB_SIDE)
            .and_then(|i| Thumb::of(&i));
        out.push(Entry {
            id,
            provider: text_of(e, "provider", MAX_SHORT, false),
            model: text_of(e, "model", MAX_SHORT, false),
            action: text_of(e, "action", MAX_SHORT, false),
            prompt: text_of(e, "prompt", MAX_PROMPT_CHARS, true),
            time: e.get("time").and_then(Value::as_u64).unwrap_or(0),
            status,
            thumb,
        });
    }
    let extra = out.len().saturating_sub(MAX_HISTORY);
    out.drain(..extra);
    out
}

fn prompts_json(list: &[SavedPrompt]) -> Value {
    let items: Vec<Value> = list
        .iter()
        .map(|p| json!({"name": p.name, "text": p.text}))
        .collect();
    json!({"format": "norsevecpixel-ai-prompts", "version": 1, "prompts": items})
}

pub fn parse_prompts(v: &Value) -> Vec<SavedPrompt> {
    let Some(list) = v.get("prompts").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<SavedPrompt> = Vec::new();
    for p in list.iter().take(MAX_PROMPTS * 2) {
        let name = text_of(p, "name", MAX_NAME_CHARS, false).trim().to_string();
        let text = text_of(p, "text", MAX_PROMPT_CHARS, true);
        if name.is_empty()
            || text.trim().is_empty()
            || out.iter().any(|o| o.name.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        out.push(SavedPrompt { name, text });
        if out.len() >= MAX_PROMPTS {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(n: u32) -> Entry {
        Entry {
            id: 0,
            provider: "openai".into(),
            model: "m".into(),
            action: "Picture".into(),
            prompt: format!("fox {n}"),
            time: 1000 + u64::from(n),
            status: Status::Done,
            thumb: None,
        }
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvp-aistore-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn store(d: &std::path::Path) -> Store {
        Store {
            dir_override: Some(d.to_path_buf()),
            ..Store::default()
        }
    }

    #[test]
    fn history_is_capped_at_fifty_newest_first_and_survives_a_restart() {
        let d = dir("hist");
        let mut s = store(&d);
        for n in 0..60 {
            s.add_entry(entry(n));
        }
        let h = s.history();
        assert_eq!(h.len(), MAX_HISTORY);
        assert_eq!(h[0].prompt, "fox 59");
        assert_eq!(h.last().unwrap().prompt, "fox 10");
        let mut again = store(&d);
        assert_eq!(again.history().len(), MAX_HISTORY);
        let new = again.add_entry(entry(99));
        assert!(new > h[0].id, "ids are never reused");
        assert!(again.delete_entry(new));
        assert!(!again.delete_entry(new));
        again.clear_history();
        assert!(again.history().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_thumbnail_is_small_and_comes_back() {
        let d = dir("thumb");
        let mut s = store(&d);
        let big = nvp_io::Rgba8Image {
            width: 600,
            height: 300,
            data: vec![200; 600 * 300 * 4],
            source_profile: None,
        };
        let t = Thumb::of(&big).unwrap();
        assert_eq!((t.width, t.height), (128, 64));
        let id = s.add_entry(Entry {
            status: Status::Cancelled,
            ..entry(1)
        });
        s.finish_entry(id, Status::Failed("bad\nthing".into()), Some(t));
        let mut again = store(&d);
        let h = again.history();
        assert_eq!(h[0].thumb.as_ref().unwrap().width, 128);
        assert_eq!(h[0].status, Status::Failed("bad thing".into()));
        let text = std::fs::read_to_string(d.join("ai-history.json")).unwrap();
        assert!(text.len() < 50_000, "{}", text.len());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hostile_files_lose_entries_but_never_break_loading() {
        let d = dir("hostile");
        let huge_thumb = "A".repeat(500_000);
        let text = json!({"entries": [
            {"id": 1, "status": "done", "prompt": "ok\u{0007}\u{202e}x", "thumb": "not base64!!"},
            {"id": 1, "status": "done"},
            {"id": "x", "status": "done"},
            {"id": 3, "status": "weird"},
            {"id": 4, "status": "done", "thumb": huge_thumb},
            {"id": 5, "status": "failed", "detail": "e".repeat(10_000), "prompt": "p".repeat(100_000)},
            5, null, "x"
        ]});
        std::fs::write(d.join("ai-history.json"), text.to_string()).unwrap();
        std::fs::write(d.join("ai-prompts.json"), b"\x00\xff garbage").unwrap();
        let mut s = store(&d);
        let h = s.history();
        assert_eq!(h.len(), 3);
        assert_eq!(h.iter().find(|e| e.id == 1).unwrap().prompt, "okx");
        let five = h.iter().find(|e| e.id == 5).unwrap();
        assert_eq!(five.prompt.chars().count(), MAX_PROMPT_CHARS);
        assert!(matches!(&five.status, Status::Failed(m) if m.chars().count() == MAX_ERROR_CHARS));
        assert!(h.iter().all(|e| e.thumb.is_none()));
        assert!(s.prompts().is_empty());
        // A file that is too big is not read.
        std::fs::write(d.join("ai-prompts.json"), vec![b' '; 9 * 1024 * 1024]).unwrap();
        assert!(store(&d).prompts().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prompts_are_saved_renamed_deleted_and_capped() {
        let d = dir("prompts");
        let mut s = store(&d);
        assert!(s.save_prompt("", "x").is_err());
        assert!(s.save_prompt("a", "   ").is_err());
        assert!(
            s.save_prompt("a", &"x".repeat(MAX_PROMPT_CHARS + 1))
                .is_err()
        );
        s.save_prompt("Fox", "a red fox").unwrap();
        s.save_prompt("fox", "a blue fox").unwrap();
        assert_eq!(s.prompts().len(), 1, "same name in any case replaces");
        assert_eq!(s.prompt("FOX").unwrap().text, "a blue fox");
        s.save_prompt("Owl", "an owl").unwrap();
        assert!(s.rename_prompt("owl", "Fox").is_err());
        s.rename_prompt("owl", "Night owl").unwrap();
        assert!(s.rename_prompt("nope", "x").is_err());
        let mut again = store(&d);
        assert_eq!(again.prompts().len(), 2);
        assert!(again.delete_prompt("night OWL"));
        assert!(!again.delete_prompt("night owl"));
        for n in 0..MAX_PROMPTS + 5 {
            let _ = again.save_prompt(&format!("p{n}"), "t");
        }
        assert_eq!(again.prompts().len(), MAX_PROMPTS);
        assert!(again.save_prompt("one more", "t").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_a_folder_in_tests_nothing_is_written_to_the_real_config() {
        let mut s = Store::default();
        s.add_entry(entry(1));
        s.save_prompt("a", "b").unwrap();
        assert_eq!(s.history().len(), 1);
        assert!(s.dir().is_none());
    }
}
