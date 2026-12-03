//! The installed fonts, read-only: the font directories scanned with `fontdb` (it reads fontconfig's config files),
//! or with the `fontconfig` feature fontconfig's own answer (`fc-list`, `fc-match`), which also knows the user's
//! preferred families for `sans-serif`, `serif`, `monospace` and `emoji`.
//!
//! Nothing here writes: fontconfig's own cache and config are used as they are. The `fc-list` parser is pure (tests
//! feed it text).

// Source: the original engine's `src/text/catalog.rs`. The `fc-list`/`fc-match` commands are behind the `fontconfig`
// feature here; the fontdb scan is the default.

use crate::config::Slant;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The catalog being read on a thread ([`Catalog::prefetch_system`]).
static PREFETCH: std::sync::Mutex<Option<std::thread::JoinHandle<Catalog>>> = std::sync::Mutex::new(None);

/// One face (a file, a face index in a collection, or a named instance of a variable font).
#[derive(Clone, Debug, PartialEq)]
pub struct FaceInfo {
    /// The first (English) family name.
    pub family: String,
    /// All family names fontconfig knows (localised ones too), for matching.
    pub aliases: Vec<String>,
    pub style: String,
    pub path: PathBuf,
    /// Face index in the file (low 16 bits of fontconfig's index).
    pub index: u32,
    /// Named instance of a variable font, 1-based (fontconfig's index >> 16); 0 = the default.
    pub instance: u16,
    /// CSS weight (100..=950). For a variable face, the range it covers.
    pub weight: (u16, u16),
    pub slant: Slant,
    /// fontconfig width: 100 = normal, less is condensed.
    pub width: u16,
    pub mono: bool,
    pub color: bool,
    pub variable: bool,
}

impl FaceInfo {
    pub fn covers_weight(&self, w: u16) -> bool {
        self.weight.0 <= w && w <= self.weight.1
    }
    fn has_family(&self, lower: &str) -> bool {
        self.aliases.iter().any(|a| a.to_lowercase() == lower)
    }
}

/// A family as listed by `fonts list` / `fonts search`.
#[derive(Clone, Debug, PartialEq)]
pub struct FamilyInfo {
    pub name: String,
    pub styles: Vec<String>,
    pub mono: bool,
    pub color: bool,
    pub variable: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub faces: Vec<FaceInfo>,
    /// What fontconfig picks for the generic names (`sans-serif`, `serif`, `monospace`, `emoji`),
    /// best first: this is where the user's fontconfig preferences come in.
    pub generics: BTreeMap<String, Vec<String>>,
}

/// The `fc-list --format` the parser reads.
pub const FC_FORMAT: &str = "%{file}\t%{index}\t%{family}\t%{style}\t%{weight}\t%{slant}\t%{width}\t%{spacing}\t%{color}\t%{variable}\n";
pub const GENERICS: &[&str] = &["sans-serif", "serif", "monospace", "emoji"];

/// fontconfig weight to CSS weight (FcWeightToOpenType).
pub fn fc_weight_to_css(fc: f32) -> u16 {
    const MAP: [(f32, f32); 12] = [
        (0.0, 100.0),
        (40.0, 200.0),
        (50.0, 300.0),
        (55.0, 350.0),
        (75.0, 380.0),
        (80.0, 400.0),
        (100.0, 500.0),
        (180.0, 600.0),
        (200.0, 700.0),
        (205.0, 800.0),
        (210.0, 900.0),
        (215.0, 950.0),
    ];
    if fc <= 0.0 {
        return 100;
    }
    for w in MAP.windows(2) {
        let ((a, x), (b, y)) = (w[0], w[1]);
        if fc <= b {
            return (x + (fc - a) / (b - a) * (y - x)).round() as u16;
        }
    }
    950
}

fn parse_weight(s: &str) -> Option<(u16, u16)> {
    let s = s.trim();
    if let Some(r) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        let mut it = r.split_whitespace().filter_map(|x| x.parse::<f32>().ok());
        let (a, b) = (it.next()?, it.next()?);
        return Some((fc_weight_to_css(a), fc_weight_to_css(b)));
    }
    let w = fc_weight_to_css(s.parse::<f32>().ok()?);
    Some((w, w))
}

fn parse_num_or_range_mid(s: &str, default: u16) -> u16 {
    let s = s.trim();
    if let Some(r) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        // A range (variable width axis): it includes normal if it spans 100.
        let v: Vec<f32> = r.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() == 2 && v[0] <= 100.0 && 100.0 <= v[1] {
            return 100;
        }
        return v.first().map(|x| *x as u16).unwrap_or(default);
    }
    s.parse::<f32>().map(|x| x as u16).unwrap_or(default)
}

/// Font files the renderer can read (outline fonts; no PCF, Type 1 or Speedo).
fn readable(path: &Path) -> bool {
    let e = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(e.as_str(), "ttf" | "otf" | "ttc" | "otc")
}

impl Catalog {
    /// Parses `fc-list --format FC_FORMAT` output. Unreadable formats and broken lines are skipped.
    pub fn parse_fc_list(text: &str) -> Catalog {
        let mut faces = Vec::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 10 {
                continue;
            }
            let path = PathBuf::from(f[0]);
            if !readable(&path) {
                continue;
            }
            let Ok(idx) = f[1].trim().parse::<u32>() else { continue };
            let aliases: Vec<String> = f[2].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let Some(family) = aliases.first().cloned() else { continue };
            let style = f[3].split(',').next().unwrap_or("").trim().to_string();
            let Some(weight) = parse_weight(f[4]) else { continue };
            let slant = match f[5].trim() {
                "100" => Slant::Italic,
                "110" => Slant::Oblique,
                _ => Slant::Normal,
            };
            let width = parse_num_or_range_mid(f[6], 100);
            let mono = matches!(f[7].trim(), "100" | "110");
            let color = f[8].trim().eq_ignore_ascii_case("true");
            let variable = f[9].trim().eq_ignore_ascii_case("true") || f[4].trim().starts_with('[');
            faces.push(FaceInfo {
                family,
                aliases,
                style,
                path,
                index: idx & 0xFFFF,
                instance: (idx >> 16) as u16,
                weight,
                slant,
                width,
                mono,
                color,
                variable,
            });
        }
        faces.sort_by(|a, b| {
            a.family
                .to_lowercase()
                .cmp(&b.family.to_lowercase())
                .then(a.path.cmp(&b.path))
                .then(a.index.cmp(&b.index))
                .then(a.instance.cmp(&b.instance))
        });
        faces.dedup_by(|a, b| a.path == b.path && a.index == b.index && a.instance == b.instance && a.variable == b.variable);
        Catalog { faces, generics: BTreeMap::new() }
    }

    /// Adds the `fc-match -s` answer for a generic name (one family per line).
    pub fn set_generic(&mut self, name: &str, text: &str) {
        let mut v: Vec<String> = Vec::new();
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let fam = l.split(',').next().unwrap_or(l).trim().to_string();
            if !v.contains(&fam) {
                v.push(fam);
            }
            if v.len() >= 8 {
                break;
            }
        }
        self.generics.insert(name.to_string(), v);
    }

    /// The installed fonts: fontconfig's answer with the `fontconfig` feature (about 10 ms with its cache), the
    /// font directories scanned otherwise. Read-only.
    #[cfg(not(feature = "fontconfig"))]
    pub fn system() -> Catalog {
        Catalog::scan_system_dirs()
    }

    /// The installed fonts, from fontconfig (about 10 ms with its cache); the font directories scanned when its
    /// tools are missing. Read-only.
    #[cfg(feature = "fontconfig")]
    pub fn system() -> Catalog {
        let run = |args: &[&str]| -> Option<String> {
            let (cmd, rest) = args.split_first()?;
            let out =
                std::process::Command::new(cmd).args(rest).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        // The five commands run side by side (one after the other they take ~40 ms). The result is the same.
        let (list, generics) = std::thread::scope(|sc| {
            let gs: Vec<_> = GENERICS.iter().map(|g| sc.spawn(move || run(&["fc-match", "-s", "--format", "%{family}\n", g]))).collect();
            let list = run(&["fc-list", "--format", FC_FORMAT]);
            (list, gs.into_iter().map(|h| h.join().ok().flatten()).collect::<Vec<_>>())
        });
        let mut cat = match list {
            Some(t) => Catalog::parse_fc_list(&t),
            None => Catalog::scan_system_dirs(),
        };
        for (g, t) in GENERICS.iter().zip(generics) {
            if let Some(t) = t {
                cat.set_generic(g, &t);
            }
        }
        cat
    }

    /// Starts reading [`Catalog::system`] on a thread now (call it first thing at start). The first font lookup then
    /// takes it ([`Catalog::system_prefetched`]) instead of reading it on the main thread in the middle of the first
    /// frame. Calling it again does nothing.
    pub fn prefetch_system() {
        let mut slot = PREFETCH.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = std::thread::Builder::new().name("norse-textrender-fonts".into()).spawn(Catalog::system).ok();
        }
    }

    /// The prefetched catalog (waits for the thread if it is still running), or [`Catalog::system`] when none was
    /// started or the thread failed. Used once per font system.
    pub fn system_prefetched() -> Catalog {
        let h = PREFETCH.lock().unwrap_or_else(|e| e.into_inner()).take();
        h.and_then(|h| h.join().ok()).unwrap_or_else(Catalog::system)
    }

    /// Scans the font directories fontconfig would (fontdb reads its config).
    pub fn scan_system_dirs() -> Catalog {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Catalog::from_fontdb(&db)
    }

    fn from_fontdb(db: &fontdb::Database) -> Catalog {
        let mut faces = Vec::new();
        for f in db.faces() {
            let fontdb::Source::File(path) = &f.source else { continue };
            if !readable(path) {
                continue;
            }
            let aliases: Vec<String> = f.families.iter().map(|(n, _)| n.clone()).collect();
            let Some(family) = aliases.first().cloned() else { continue };
            let slant = match f.style {
                fontdb::Style::Normal => Slant::Normal,
                fontdb::Style::Italic => Slant::Italic,
                fontdb::Style::Oblique => Slant::Oblique,
            };
            let w = f.weight.0;
            faces.push(FaceInfo {
                family,
                aliases,
                style: f.post_script_name.clone(),
                path: path.clone(),
                index: f.index,
                instance: 0,
                weight: (w, w),
                slant,
                width: 100,
                mono: f.monospaced,
                color: false,
                variable: false,
            });
        }
        Catalog { faces, generics: BTreeMap::new() }
    }

    /// A catalog of just these files (tests and the offline preview).
    pub fn from_files(paths: &[PathBuf]) -> Catalog {
        let mut db = fontdb::Database::new();
        for p in paths {
            let _ = db.load_font_file(p);
        }
        Catalog::from_fontdb(&db)
    }

    pub fn has_family(&self, name: &str) -> bool {
        let l = name.trim().to_lowercase();
        self.faces.iter().any(|f| f.has_family(&l))
    }

    /// The face of `family` closest to `weight` and `slant` (CSS font matching: width first, then
    /// slant, then weight). `None` when the family is not installed.
    pub fn best(&self, family: &str, weight: u16, slant: Slant) -> Option<&FaceInfo> {
        let l = family.trim().to_lowercase();
        let cands: Vec<&FaceInfo> = self.faces.iter().filter(|f| f.has_family(&l)).collect();
        if cands.is_empty() {
            return None;
        }
        let width_d = |f: &FaceInfo| (f.width as i32 - 100).abs();
        let best_w = cands.iter().map(|f| width_d(f)).min().unwrap_or(0);
        let cands: Vec<&FaceInfo> = cands.into_iter().filter(|f| width_d(f) == best_w).collect();
        let slant_rank = |s: Slant| -> i32 {
            match (slant, s) {
                (a, b) if a == b => 0,
                (Slant::Italic, Slant::Oblique) | (Slant::Oblique, Slant::Italic) => 1,
                _ => 2,
            }
        };
        let best_s = cands.iter().map(|f| slant_rank(f.slant)).min().unwrap_or(0);
        let cands: Vec<&FaceInfo> = cands.into_iter().filter(|f| slant_rank(f.slant) == best_s).collect();
        cands.into_iter().min_by_key(|f| (weight_distance(weight, f), f.instance > 0 && f.variable, f.instance))
    }

    /// Every family once, sorted by name.
    pub fn families(&self) -> Vec<FamilyInfo> {
        let mut map: BTreeMap<String, FamilyInfo> = BTreeMap::new();
        for f in &self.faces {
            let e = map.entry(f.family.to_lowercase()).or_insert_with(|| FamilyInfo {
                name: f.family.clone(),
                styles: vec![],
                mono: true,
                color: false,
                variable: false,
            });
            if !f.style.is_empty() && !e.styles.contains(&f.style) {
                e.styles.push(f.style.clone());
            }
            e.mono &= f.mono;
            e.color |= f.color;
            e.variable |= f.variable;
        }
        map.into_values().collect()
    }

    /// Families whose name contains every word of `q` (any case); names starting with `q` first.
    pub fn search(&self, q: &str) -> Vec<FamilyInfo> {
        let q = q.trim().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let mut v: Vec<FamilyInfo> = self
            .families()
            .into_iter()
            .filter(|f| {
                let n = f.name.to_lowercase();
                words.iter().all(|w| n.contains(w))
            })
            .collect();
        v.sort_by_key(|f| (!f.name.to_lowercase().starts_with(&q), f.name.len()));
        v
    }
}

/// How far `want` is from what `f` offers, CSS-style: lighter wanted below 400 searches down
/// first, heavier wanted above 500 searches up first.
fn weight_distance(want: u16, f: &FaceInfo) -> u32 {
    if f.covers_weight(want) {
        return 0;
    }
    let have = if want < f.weight.0 { f.weight.0 } else { f.weight.1 };
    let d = (want as i32 - have as i32).unsigned_abs();
    let wrong_way = if want <= 450 { have > want } else { have < want };
    d + if wrong_way { 1000 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The catalog read on the thread is the one the main thread would have read, and taking it
    // twice falls back to reading it again (one prefetch per start).
    #[test]
    fn the_prefetched_catalog_is_the_system_one() {
        let want = Catalog::system();
        Catalog::prefetch_system();
        assert_eq!(Catalog::system_prefetched(), want);
        assert_eq!(Catalog::system_prefetched(), want, "nothing prefetched: read as before");
    }

    const FC: &str = "\
/usr/share/fonts/apple-fonts/SF-Pro.ttf\t0\tSF Pro\tRegular\t[0 215]\t0\t[30 150]\t\tFalse\tTrue
/usr/share/fonts/apple-fonts/SF-Pro.ttf\t1310720\tSF Pro\tThin\t0\t0\t100\t\tFalse\tFalse
/usr/share/fonts/apple-fonts/SF-Pro.ttf\t589824\tSF Pro\tCompressed Black\t215\t0\t50\t\tFalse\tFalse
/usr/share/fonts/noto/NotoSans-Regular.ttf\t0\tNoto Sans\tRegular\t80\t0\t100\t\tFalse\tFalse
/usr/share/fonts/noto/NotoSans-Bold.ttf\t0\tNoto Sans\tBold\t200\t0\t100\t\tFalse\tFalse
/usr/share/fonts/noto/NotoSans-Italic.ttf\t0\tNoto Sans\tItalic\t80\t100\t100\t\tFalse\tFalse
/usr/share/fonts/TTF/Hack-Regular.ttf\t0\tHack\tRegular\t80\t0\t100\t100\tFalse\tFalse
/usr/share/fonts/noto/NotoColorEmoji.ttf\t0\tNoto Color Emoji\tRegular\t80\t0\t100\t100\tTrue\tFalse
/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc\t2\tNoto Sans CJK SC\tRegular,標準\t80\t0\t100\t\tFalse\tFalse
/usr/share/fonts/misc/6x13.pcf.gz\t0\tFixed\tRegular\t80\t0\t100\t100\tFalse\tFalse
broken line
";

    #[test]
    fn parses_fc_list_and_skips_bitmap_formats() {
        let c = Catalog::parse_fc_list(FC);
        assert_eq!(c.faces.len(), 9);
        assert!(!c.has_family("Fixed"), "pcf is skipped");
        assert!(c.has_family("sf pro") && c.has_family("Noto Sans CJK SC"));
        let v = c.faces.iter().find(|f| f.variable && f.family == "SF Pro").unwrap();
        assert_eq!(v.weight, (100, 950));
        assert_eq!(v.width, 100, "a width range that includes normal counts as normal");
        let thin = c.faces.iter().find(|f| f.style == "Thin").unwrap();
        assert_eq!((thin.index, thin.instance), (0, 20));
        assert!(c.faces.iter().any(|f| f.family == "Hack" && f.mono));
        assert!(c.faces.iter().any(|f| f.family == "Noto Color Emoji" && f.color));
        assert_eq!(c.faces.iter().find(|f| f.family == "Noto Sans CJK SC").unwrap().style, "Regular");
    }

    #[test]
    fn weights_follow_fontconfig() {
        assert_eq!(fc_weight_to_css(80.0), 400);
        assert_eq!(fc_weight_to_css(200.0), 700);
        assert_eq!(fc_weight_to_css(0.0), 100);
        assert_eq!(fc_weight_to_css(180.0), 600);
        assert_eq!(fc_weight_to_css(215.0), 950);
    }

    #[test]
    fn best_face_matches_like_css() {
        let c = Catalog::parse_fc_list(FC);
        let f = c.best("Noto Sans", 700, Slant::Normal).unwrap();
        assert_eq!(f.style, "Bold");
        assert_eq!(c.best("Noto Sans", 400, Slant::Italic).unwrap().style, "Italic");
        // No bold italic: the italic wins over the bold upright (slant before weight).
        assert_eq!(c.best("Noto Sans", 700, Slant::Italic).unwrap().style, "Italic");
        // 600 wanted, 400 and 700 there: heavier first.
        assert_eq!(c.best("Noto Sans", 600, Slant::Normal).unwrap().style, "Bold");
        // 300 wanted: lighter first, else the closest heavier.
        assert_eq!(c.best("Noto Sans", 300, Slant::Normal).unwrap().style, "Regular");
        // The variable SF Pro covers every weight; the compressed instance is never picked.
        let sf = c.best("SF Pro", 600, Slant::Normal).unwrap();
        assert!(sf.variable && sf.instance == 0);
        assert!(c.best("Inter", 400, Slant::Normal).is_none());
    }

    #[test]
    fn families_and_search() {
        let mut c = Catalog::parse_fc_list(FC);
        let fam = c.families();
        assert_eq!(
            fam.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            vec!["Hack", "Noto Color Emoji", "Noto Sans", "Noto Sans CJK SC", "SF Pro"]
        );
        assert_eq!(fam.iter().find(|f| f.name == "Noto Sans").unwrap().styles, vec!["Bold", "Italic", "Regular"]);
        assert!(fam.iter().find(|f| f.name == "Hack").unwrap().mono);
        let s = c.search("noto");
        assert_eq!(s.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["Noto Sans", "Noto Color Emoji", "Noto Sans CJK SC"]);
        assert_eq!(c.search("color emoji").len(), 1);
        assert!(c.search("zzz").is_empty());
        c.set_generic("monospace", "Hack\nDejaVu Sans Mono\nHack\n\n");
        assert_eq!(c.generics["monospace"], vec!["Hack", "DejaVu Sans Mono"]);
    }
}
