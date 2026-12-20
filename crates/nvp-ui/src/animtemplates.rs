//! Animation templates: the built-in ones (own art, made in code), the person's own `.nvp`
//! templates, the gallery's moving previews (drawn on a worker thread, kept in memory), making a
//! document from a template and the form that changes its settings (each change one undo step).
//! Format: docs/TEMPLATES.md (`nvp_core::template`, `nvp_io::animtemplate`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use nvp_core::anim::{
    AnimData, EaseDir, EaseShape, Key, NamedEase, Prop, SetAnim, Time, Track, XfParts,
};
use nvp_core::template::{
    Category, ParamDefault, ParamKind, ParamTarget, TargetWhat, TemplateManifest, TemplateParam,
};
use nvp_core::{
    AddImageFrame, AddTextLayer, AddVectorLayer, Command, Document, FillData, FrameData,
    FrameShape, ImageFrameData, LayerId, Paint, StrokeStyle, SubPath, TextAlign, TextData,
    TiledImage, Transform, VAlign, VectorData,
};

use crate::app::Ui;
use crate::textui::Fonts;

/// Long side of a gallery preview, in pixels.
pub const PREVIEW_SIDE: u32 = 192;
/// Pictures of a moving preview (spread over the template's length).
pub const PREVIEW_FRAMES: usize = 12;
/// Most previews kept (each is about `PREVIEW_SIDE`^2 x 4 x `PREVIEW_FRAMES` bytes, 1.7 MB).
const MAX_PREVIEWS: usize = 64;

/// Where a template comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Builtin(usize),
    File(PathBuf),
}

/// A template in the gallery.
#[derive(Clone, Debug)]
pub struct TemplateInfo {
    pub manifest: TemplateManifest,
    pub source: Source,
    /// Length in seconds.
    pub seconds: f64,
}

impl TemplateInfo {
    /// The key of its preview (a file's key changes when the file does).
    pub fn key(&self) -> String {
        match &self.source {
            Source::Builtin(_) => format!("builtin:{}", self.manifest.id),
            Source::File(p) => {
                let stamp = std::fs::metadata(p)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_millis());
                format!("file:{}:{stamp}", p.display())
            }
        }
    }
}

/// A moving preview: `frames` pictures of `w` x `h` RGBA (straight alpha, sRGB).
#[derive(Clone, Debug)]
pub struct Preview {
    pub w: u32,
    pub h: u32,
    pub frames: Vec<Vec<u8>>,
    /// Time the worker took to make it, in milliseconds.
    pub ms: f64,
}

struct Job {
    key: String,
    info: TemplateInfo,
}

struct Worker {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<(String, Option<Preview>)>,
}

/// The gallery's state (part of `Ui`).
#[derive(Default)]
pub struct State {
    pub search: String,
    pub category: Option<Category>,
    /// Previews made, by key, with their textures once uploaded.
    previews: HashMap<String, (Preview, Vec<egui::TextureHandle>)>,
    /// Keys asked for and not answered yet.
    waiting: HashSet<String>,
    worker: Option<Worker>,
    /// Order the previews were made in (the oldest goes first when there are too many).
    order: Vec<String>,
    /// Folder of the person's templates instead of the config folder (tests).
    pub dir_override: Option<PathBuf>,
    /// Text being typed into a text setting, by setting id (applied when the field is left).
    drafts: HashMap<String, String>,
    /// The picture setting a file dialog was opened for.
    pub picture_for: Option<String>,
    /// Name for "Save as template".
    pub save_name: String,
}

impl State {
    /// How many previews are made and kept.
    pub fn previews_made(&self) -> usize {
        self.previews.len()
    }

    /// The made preview of `key`.
    pub fn preview(&self, key: &str) -> Option<&Preview> {
        self.previews.get(key).map(|(p, _)| p)
    }
}

/// The folder of the person's templates (`~/.config/norsevecpixel/templates`).
pub fn user_dir(state: &State) -> Option<PathBuf> {
    if let Some(d) = &state.dir_override {
        return Some(d.clone());
    }
    if cfg!(test) {
        return None;
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel").join("templates"))
}

// ---------------------------------------------------------------------------------------------
// Building templates in code.

/// One built-in template.
pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: Category,
    pub tags: &'static [&'static str],
    pub size: (u32, u32),
    pub seconds: f64,
    pub poster: f64,
    build: fn(&mut Builder),
}

/// Makes the document of a template; every size is given for the template's own size and
/// multiplied by `k` (previews are built small, not shrunk afterwards).
pub struct Builder<'a> {
    pub doc: Document,
    anim: AnimData,
    k: f32,
    lib: Option<&'a nvp_text::FontLibrary>,
    /// Anchor (content space) and position (canvas) of each placed layer.
    place: HashMap<LayerId, ([f64; 2], [f64; 2])>,
    params: Vec<TemplateParam>,
    family: String,
}

fn secs(t: f64) -> Time {
    Time::from_seconds(t)
}

/// A key with an easy ease on both sides.
fn eased(t: f64, v: [f64; 2]) -> Key {
    let mut k = Key::new(secs(t), [v[0], v[1], 0.0, 0.0]);
    NamedEase::EasyEase.apply(&mut k);
    k
}

/// A key that overshoots on the way to the next one.
fn overshoot(t: f64, v: [f64; 2]) -> Key {
    let mut k = eased(t, v);
    k.shape = EaseShape::Back {
        amount: 1.70158,
        dir: EaseDir::Out,
    };
    k
}

/// A key that springs into the next one.
fn springy(t: f64, v: [f64; 2]) -> Key {
    let mut k = eased(t, v);
    k.shape = EaseShape::Spring {
        frequency: 3.0,
        damping: 0.45,
        dir: EaseDir::Out,
    };
    k
}

fn hex(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]
}

impl<'a> Builder<'a> {
    fn new(w: u32, h: u32, seconds: f64, k: f32, lib: Option<&'a nvp_text::FontLibrary>) -> Self {
        let cw = ((w as f32 * k).round() as u32).max(8);
        let ch = ((h as f32 * k).round() as u32).max(8);
        let mut anim = AnimData::default();
        anim.setup.duration = secs(seconds);
        anim.setup.work_start = Time::ZERO;
        anim.setup.work_end = secs(seconds);
        anim.setup.loop_play = true;
        Builder {
            doc: Document::new(cw, ch, 72.0),
            anim,
            k,
            lib,
            place: HashMap::new(),
            params: Vec::new(),
            family: crate::memeui::pick_family(
                lib,
                &["Inter", "Noto Sans", "DejaVu Sans", "sans-serif"],
            ),
        }
    }

    fn s(&self, v: f32) -> f32 {
        v * self.k
    }

    /// A solid background (a fill layer).
    fn background(&mut self, c: u32) -> Option<LayerId> {
        let c = hex(c);
        let rgb = [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0);
        self.doc
            .add_fill_layer(None, "Background", FillData::solid(rgb))
            .ok()
    }

    fn shape(
        &mut self,
        name: &str,
        path: SubPath,
        fill: Option<u32>,
        stroke: Option<(u32, f32)>,
    ) -> Option<LayerId> {
        let data = VectorData {
            paths: vec![path],
            fill: fill.map(|c| Paint::Solid(hex(c))),
            stroke: stroke.map(|(c, w)| StrokeStyle::solid(hex(c), self.s(w))),
            ..VectorData::default()
        };
        let bounds = nvp_vector::bounds(&data);
        let mut c =
            AddVectorLayer::new(name, None, data, TiledImage::new(1, 1), Transform::IDENTITY);
        c.apply(&mut self.doc).ok()?;
        let id = c.id()?;
        if let Some(r) = bounds {
            let m = [f64::from(r.x0 + r.x1) / 2.0, f64::from(r.y0 + r.y1) / 2.0];
            self.place.insert(id, (m, m));
        }
        Some(id)
    }

    /// A rectangle (corner radius `r`) of the template's units.
    #[allow(clippy::too_many_arguments)]
    fn rect(
        &mut self,
        name: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill: u32,
    ) -> Option<LayerId> {
        let (x, y, w, h, r) = (self.s(x), self.s(y), self.s(w), self.s(h), self.s(r));
        let p = if r > 0.0 {
            nvp_vector::rounded_rectangle(x, y, x + w, y + h, r)
        } else {
            nvp_vector::rectangle(x, y, x + w, y + h)
        };
        self.shape(name, p, Some(fill), None)
    }

    #[allow(clippy::too_many_arguments)]
    fn ellipse(
        &mut self,
        name: &str,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        fill: Option<u32>,
        stroke: Option<(u32, f32)>,
    ) -> Option<LayerId> {
        let p = nvp_vector::ellipse(self.s(cx), self.s(cy), self.s(rx), self.s(ry));
        self.shape(name, p, fill, stroke)
    }

    /// A text in a fixed frame (`x`, `y`, `w`, `h`), the words fitted to the frame.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        name: &str,
        words: &str,
        size: f32,
        bold: bool,
        colour: u32,
        frame: [f32; 4],
        align: TextAlign,
    ) -> Option<LayerId> {
        let data = TextData {
            text: words.into(),
            family: self.family.clone(),
            bold,
            size: self.s(size).max(1.0),
            color: hex(colour),
            align,
            ..TextData::default()
        };
        let (x, y, w, h) = (
            self.s(frame[0]),
            self.s(frame[1]),
            self.s(frame[2]).max(8.0),
            self.s(frame[3]).max(8.0),
        );
        let mut fd = FrameData::fixed(w, h);
        fd.v_align = VAlign::Centre;
        fd.fit = Some(nvp_core::TextFit {
            min_size: (data.size * 0.3).max(1.0),
            max_size: data.size,
            max_lines: 0,
            outline_ratio: None,
        });
        let pad = nvp_text::padding(&data) as f32;
        let img = crate::memeui::caption_picture(self.lib, None, None, &data, &fd);
        let mut c = AddTextLayer::new(name, None, data, img)
            .frame(fd)
            .at(Transform::translate(x - pad, y - pad));
        c.apply(&mut self.doc).ok()?;
        let id = c.id()?;
        self.place.insert(
            id,
            (
                [f64::from(pad + w / 2.0), f64::from(pad + h / 2.0)],
                [f64::from(x + w / 2.0), f64::from(y + h / 2.0)],
            ),
        );
        Some(id)
    }

    /// A picture frame holding one of the own placeholder pictures (`hue` 0..1).
    fn picture(
        &mut self,
        name: &str,
        frame: [f32; 4],
        shape: FrameShape,
        hue: f32,
    ) -> Option<LayerId> {
        let (x, y, w, h) = (
            self.s(frame[0]),
            self.s(frame[1]),
            self.s(frame[2]).max(4.0),
            self.s(frame[3]).max(4.0),
        );
        let mut data = ImageFrameData::empty(w, h);
        data.shape = match shape {
            FrameShape::Rounded(r) => FrameShape::Rounded(self.s(r)),
            s => s,
        };
        data.picture = Some(Arc::new(placeholder(w.ceil() as u32, h.ceil() as u32, hue)));
        data.sanitize();
        let pixels = nvp_raster::render_image_frame(&data);
        let mut c = AddImageFrame::new(name, None, data, pixels, Transform::translate(x, y));
        c.apply(&mut self.doc).ok()?;
        let id = c.id()?;
        self.place.insert(
            id,
            (
                [f64::from(w / 2.0), f64::from(h / 2.0)],
                [f64::from(x + w / 2.0), f64::from(y + h / 2.0)],
            ),
        );
        Some(id)
    }

    /// Animates transform channel `prop` of `id` (keys in the template's units for position,
    /// as they are for the others).
    fn xf(&mut self, id: Option<LayerId>, prop: Prop, mut keys: Vec<Key>) {
        let Some(id) = id else { return };
        let Some(&(anchor, position)) = self.place.get(&id) else {
            return;
        };
        if self.anim.xf_base(id).is_none() {
            self.anim.set_xf_base(
                id,
                XfParts {
                    anchor,
                    position,
                    ..XfParts::default()
                },
            );
        }
        if prop == Prop::Position {
            let k = f64::from(self.k);
            for key in &mut keys {
                key.v[0] = position[0] + key.v[0] * k;
                key.v[1] = position[1] + key.v[1] * k;
            }
        }
        let mut t = Track::new(id, prop);
        t.keys = keys;
        self.anim.put_track(t);
    }

    /// Slides `id` in from `from` (an offset in template units) between `t0` and `t1`.
    fn slide_in(&mut self, id: Option<LayerId>, t0: f64, t1: f64, from: [f64; 2]) {
        self.xf(
            id,
            Prop::Position,
            vec![eased(t0, from), eased(t1, [0.0, 0.0])],
        );
    }

    /// Opacity keys.
    fn fade(&mut self, id: Option<LayerId>, keys: &[(f64, f64)]) {
        let Some(id) = id else { return };
        let mut t = Track::new(id, Prop::Opacity);
        t.keys = keys.iter().map(|&(s, v)| eased(s, [v, 0.0])).collect();
        self.anim.put_track(t);
    }

    fn scale(&mut self, id: Option<LayerId>, keys: Vec<Key>) {
        self.xf(id, Prop::Scale, keys);
    }

    fn param(&mut self, p: TemplateParam) {
        self.params.push(p);
    }

    fn text_param(&mut self, id: &str, label: &str, layer: Option<LayerId>, default: &str) {
        if let Some(l) = layer {
            self.param(
                TemplateParam::new(
                    id,
                    label,
                    ParamKind::Text,
                    vec![target(l, TargetWhat::Text)],
                )
                .with_default(ParamDefault::Text(default.into())),
            );
        }
    }

    fn colour_param(
        &mut self,
        id: &str,
        label: &str,
        layers: &[(Option<LayerId>, TargetWhat)],
        default: u32,
    ) {
        let targets: Vec<ParamTarget> = layers
            .iter()
            .filter_map(|(l, w)| l.map(|l| target(l, *w)))
            .collect();
        if !targets.is_empty() {
            self.param(
                TemplateParam::new(id, label, ParamKind::Colour, targets)
                    .with_default(ParamDefault::Colour(hex(default))),
            );
        }
    }

    fn picture_param(&mut self, id: &str, label: &str, layer: Option<LayerId>) {
        if let Some(l) = layer {
            self.param(TemplateParam::new(
                id,
                label,
                ParamKind::Picture,
                vec![target(l, TargetWhat::Picture)],
            ));
        }
    }

    fn toggle_param(&mut self, id: &str, label: &str, layers: &[Option<LayerId>]) {
        let targets: Vec<ParamTarget> = layers
            .iter()
            .flatten()
            .map(|&l| target(l, TargetWhat::Visible))
            .collect();
        if !targets.is_empty() {
            self.param(
                TemplateParam::new(id, label, ParamKind::Toggle, targets)
                    .with_default(ParamDefault::Bool(true)),
            );
        }
    }

    fn duration_param(&mut self, seconds: f64) {
        self.param(
            TemplateParam::new(
                "length",
                "Length (seconds)",
                ParamKind::Duration,
                Vec::new(),
            )
            .with_range(1.0, 30.0)
            .with_default(ParamDefault::Number(seconds)),
        );
    }

    fn finish(mut self, b: &Builtin, fonts: Option<&Fonts>) -> Document {
        let mut m = TemplateManifest {
            id: b.id.into(),
            name: b.name.into(),
            description: b.description.into(),
            category: b.category,
            tags: b.tags.iter().map(|t| (*t).to_string()).collect(),
            size: b.size,
            poster: b.poster,
            params: std::mem::take(&mut self.params),
        };
        m.sanitize();
        let mut doc = self.doc;
        doc.load_anim(self.anim);
        let mut notes = Vec::new();
        m.check_against(&doc, &mut notes);
        doc.set_template(Some(m));
        if let Some(f) = fonts {
            let painter = Arc::new(crate::sharpui::FontPainter::new(f.clone()));
            let shapes: Vec<LayerId> = doc
                .walk()
                .into_iter()
                .filter(|&id| doc.vector(id).is_some() || doc.text(id).is_some())
                .collect();
            nvp_core::anim::AnimPainter::repaint(painter.as_ref(), &mut doc, &shapes);
            nvp_core::anim::install_painter(&mut doc, painter);
        } else {
            let painter = Arc::new(crate::sharpui::FontPainter::new(Arc::default()));
            let shapes: Vec<LayerId> = doc
                .walk()
                .into_iter()
                .filter(|&id| doc.vector(id).is_some())
                .collect();
            nvp_core::anim::AnimPainter::repaint(painter.as_ref(), &mut doc, &shapes);
        }
        nvp_core::anim::pose(&mut doc, Time::ZERO);
        doc
    }
}

fn target(layer: LayerId, what: TargetWhat) -> ParamTarget {
    ParamTarget { layer, what }
}

/// An own placeholder picture: a soft two-colour gradient with a few round light spots, `hue`
/// 0..1 choosing the colours.
pub fn placeholder(w: u32, h: u32, hue: f32) -> TiledImage {
    let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
    let hsv = |h: f32, s: f32, v: f32| -> [f32; 3] {
        let h = (h.rem_euclid(1.0)) * 6.0;
        let c = v * s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        [r + v - c, g + v - c, b + v - c]
    };
    let a = hsv(hue, 0.55, 0.85);
    let b = hsv(hue + 0.12, 0.7, 0.35);
    let spots = [
        (0.25f32, 0.3f32, 0.18f32),
        (0.7, 0.62, 0.26),
        (0.45, 0.8, 0.12),
    ];
    let mut img = TiledImage::new(w, h);
    let mut row = vec![0u8; w as usize * 4];
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let t = (u * 0.4 + v * 0.6).clamp(0.0, 1.0);
            let mut c = [0.0f32; 3];
            for i in 0..3 {
                c[i] = a[i] * (1.0 - t) + b[i] * t;
            }
            for (sx, sy, r) in spots {
                let d = ((u - sx).powi(2) + ((v - sy) * h as f32 / w as f32).powi(2)).sqrt();
                let glow = (1.0 - d / r).clamp(0.0, 1.0).powi(2) * 0.35;
                for ch in &mut c {
                    *ch += (1.0 - *ch) * glow;
                }
            }
            let o = x as usize * 4;
            row[o] = (c[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            row[o + 1] = (c[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            row[o + 2] = (c[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            row[o + 3] = 255;
        }
        img.blit_rgba8(0, y, w, 1, &row);
    }
    img
}

// --- The built-in templates (own designs). -------------------------------------------------

const HD: (u32, u32) = (1920, 1080);
const SQUARE: (u32, u32) = (1080, 1080);
const TALL: (u32, u32) = (1080, 1920);

fn clean_title(b: &mut Builder) {
    let bg = b.background(0x101622);
    let accent = b.rect("Accent line", 760.0, 600.0, 400.0, 8.0, 4.0, 0x4cc26b);
    let title = b.text(
        "Title",
        "Your title here",
        120.0,
        true,
        0xffffff,
        [160.0, 380.0, 1600.0, 200.0],
        TextAlign::Center,
    );
    let sub = b.text(
        "Subtitle",
        "A line that says more",
        48.0,
        false,
        0xb9c3d6,
        [360.0, 640.0, 1200.0, 90.0],
        TextAlign::Center,
    );
    b.slide_in(title, 0.2, 1.0, [0.0, 60.0]);
    b.fade(title, &[(0.2, 0.0), (1.0, 1.0)]);
    b.scale(accent, vec![eased(0.6, [0.0, 1.0]), eased(1.3, [1.0, 1.0])]);
    b.slide_in(sub, 0.8, 1.6, [0.0, 40.0]);
    b.fade(sub, &[(0.8, 0.0), (1.6, 1.0)]);
    b.text_param("title", "Title", title, "Your title here");
    b.text_param("subtitle", "Subtitle", sub, "A line that says more");
    b.colour_param(
        "accent",
        "Accent colour",
        &[(accent, TargetWhat::Fill)],
        0x4cc26b,
    );
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0x101622,
    );
    b.duration_param(4.0);
}

fn impact_title(b: &mut Builder) {
    b.background(0xf4efe6);
    let bar = b.rect("Bar", 0.0, 420.0, 1920.0, 240.0, 0.0, 0xe0412f);
    let title = b.text(
        "Title",
        "BIG NEWS",
        170.0,
        true,
        0xffffff,
        [160.0, 430.0, 1600.0, 220.0],
        TextAlign::Center,
    );
    b.scale(bar, vec![eased(0.0, [1.0, 0.0]), eased(0.5, [1.0, 1.0])]);
    b.scale(
        title,
        vec![overshoot(0.4, [0.2, 0.2]), eased(1.0, [1.0, 1.0])],
    );
    b.fade(title, &[(0.4, 0.0), (0.6, 1.0)]);
    b.text_param("title", "Title", title, "BIG NEWS");
    b.colour_param("bar", "Bar colour", &[(bar, TargetWhat::Fill)], 0xe0412f);
    b.colour_param(
        "text-colour",
        "Text colour",
        &[(title, TargetWhat::TextColour)],
        0xffffff,
    );
    b.duration_param(3.0);
}

fn bar_lower_third(b: &mut Builder) {
    let bar = b.rect("Bar", 120.0, 820.0, 760.0, 120.0, 6.0, 0x1e6b3a);
    let tab = b.rect("Tab", 120.0, 820.0, 16.0, 120.0, 0.0, 0x7ee095);
    let name = b.text(
        "Name",
        "Ada Example",
        56.0,
        true,
        0xffffff,
        [160.0, 828.0, 700.0, 64.0],
        TextAlign::Left,
    );
    let role = b.text(
        "Role",
        "Guest speaker",
        34.0,
        false,
        0xd8f5df,
        [160.0, 888.0, 700.0, 44.0],
        TextAlign::Left,
    );
    b.slide_in(bar, 0.0, 0.6, [-900.0, 0.0]);
    b.slide_in(tab, 0.0, 0.5, [-900.0, 0.0]);
    b.slide_in(name, 0.3, 0.9, [-200.0, 0.0]);
    b.fade(name, &[(0.3, 0.0), (0.9, 1.0)]);
    b.fade(role, &[(0.6, 0.0), (1.2, 1.0)]);
    b.text_param("name", "Name", name, "Ada Example");
    b.text_param("role", "Role", role, "Guest speaker");
    b.colour_param("bar", "Bar colour", &[(bar, TargetWhat::Fill)], 0x1e6b3a);
    b.colour_param("accent", "Accent", &[(tab, TargetWhat::Fill)], 0x7ee095);
    b.duration_param(5.0);
}

fn pill_lower_third(b: &mut Builder) {
    let pill = b.rect("Pill", 100.0, 860.0, 640.0, 96.0, 48.0, 0xffffff);
    let dot = b.ellipse("Dot", 148.0, 908.0, 22.0, 22.0, Some(0xe0412f), None);
    let label = b.text(
        "Label",
        "Live from the studio",
        40.0,
        true,
        0x15181f,
        [190.0, 868.0, 540.0, 80.0],
        TextAlign::Left,
    );
    b.scale(
        pill,
        vec![overshoot(0.0, [0.0, 1.0]), eased(0.6, [1.0, 1.0])],
    );
    b.scale(dot, vec![springy(0.4, [0.0, 0.0]), eased(1.0, [1.0, 1.0])]);
    b.fade(label, &[(0.5, 0.0), (1.0, 1.0)]);
    b.text_param("label", "Label", label, "Live from the studio");
    b.colour_param("pill", "Pill colour", &[(pill, TargetWhat::Fill)], 0xffffff);
    b.colour_param("dot", "Dot colour", &[(dot, TargetWhat::Fill)], 0xe0412f);
    b.toggle_param("show-dot", "Show the dot", &[dot]);
    b.duration_param(4.0);
}

fn colour_wipe(b: &mut Builder) {
    let a = b.rect("Panel A", 0.0, 0.0, 1920.0, 1080.0, 0.0, 0x3ca55f);
    let c = b.rect("Panel B", 0.0, 0.0, 1920.0, 1080.0, 0.0, 0x101622);
    b.xf(
        a,
        Prop::Position,
        vec![
            eased(0.0, [-1920.0, 0.0]),
            eased(0.6, [0.0, 0.0]),
            eased(1.0, [0.0, 0.0]),
            eased(1.6, [1920.0, 0.0]),
        ],
    );
    b.xf(
        c,
        Prop::Position,
        vec![
            eased(0.2, [-1920.0, 0.0]),
            eased(0.8, [0.0, 0.0]),
            eased(1.2, [0.0, 0.0]),
            eased(1.8, [1920.0, 0.0]),
        ],
    );
    b.colour_param("first", "First colour", &[(a, TargetWhat::Fill)], 0x3ca55f);
    b.colour_param(
        "second",
        "Second colour",
        &[(c, TargetWhat::Fill)],
        0x101622,
    );
    b.duration_param(2.0);
}

fn circle_reveal(b: &mut Builder) {
    let disc = b.ellipse("Circle", 960.0, 540.0, 1150.0, 1150.0, Some(0xf2efe6), None);
    let ring = b.ellipse(
        "Ring",
        960.0,
        540.0,
        300.0,
        300.0,
        None,
        Some((0x3ca55f, 18.0)),
    );
    b.scale(disc, vec![eased(0.0, [0.0, 0.0]), eased(1.2, [1.0, 1.0])]);
    b.scale(ring, vec![eased(0.0, [0.2, 0.2]), eased(1.0, [3.0, 3.0])]);
    b.fade(ring, &[(0.0, 1.0), (1.0, 0.0)]);
    b.colour_param(
        "colour",
        "Circle colour",
        &[(disc, TargetWhat::Fill)],
        0xf2efe6,
    );
    b.colour_param(
        "ring",
        "Ring colour",
        &[(ring, TargetWhat::Stroke)],
        0x3ca55f,
    );
    b.duration_param(1.5);
}

fn stripes(b: &mut Builder) {
    let colours = [0x1e6b3a, 0x3ca55f, 0x7ee095];
    let mut ids = Vec::new();
    for (i, c) in colours.iter().enumerate() {
        let id = b.rect(
            &format!("Stripe {}", i + 1),
            0.0,
            360.0 * i as f32,
            1920.0,
            360.0,
            0.0,
            *c,
        );
        let d = 0.12 * i as f64;
        b.xf(
            id,
            Prop::Position,
            vec![
                eased(d, [2000.0, 0.0]),
                eased(d + 0.5, [0.0, 0.0]),
                eased(d + 0.9, [0.0, 0.0]),
                eased(d + 1.4, [-2000.0, 0.0]),
            ],
        );
        ids.push(id);
    }
    b.colour_param(
        "top",
        "Top stripe",
        &[(ids[0], TargetWhat::Fill)],
        colours[0],
    );
    b.colour_param(
        "middle",
        "Middle stripe",
        &[(ids[1], TargetWhat::Fill)],
        colours[1],
    );
    b.colour_param(
        "bottom",
        "Bottom stripe",
        &[(ids[2], TargetWhat::Fill)],
        colours[2],
    );
    b.duration_param(2.0);
}

fn logo_pop(b: &mut Builder) {
    let bg = b.background(0x15181f);
    let ring = b.ellipse(
        "Ring",
        960.0,
        470.0,
        230.0,
        230.0,
        None,
        Some((0x4cc26b, 10.0)),
    );
    let logo = b.picture(
        "Logo",
        [760.0, 270.0, 400.0, 400.0],
        FrameShape::Ellipse,
        0.36,
    );
    let name = b.text(
        "Name",
        "Your brand",
        72.0,
        true,
        0xffffff,
        [460.0, 760.0, 1000.0, 110.0],
        TextAlign::Center,
    );
    b.scale(logo, vec![springy(0.2, [0.0, 0.0]), eased(1.2, [1.0, 1.0])]);
    b.scale(ring, vec![eased(0.4, [0.6, 0.6]), eased(1.4, [1.3, 1.3])]);
    b.fade(ring, &[(0.4, 1.0), (1.4, 0.0)]);
    b.slide_in(name, 1.0, 1.6, [0.0, 50.0]);
    b.fade(name, &[(1.0, 0.0), (1.6, 1.0)]);
    b.picture_param("logo", "Logo", logo);
    b.text_param("name", "Name", name, "Your brand");
    b.colour_param(
        "ring",
        "Ring colour",
        &[(ring, TargetWhat::Stroke)],
        0x4cc26b,
    );
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0x15181f,
    );
    b.duration_param(3.0);
}

fn logo_spin(b: &mut Builder) {
    let bg = b.background(0xf2efe6);
    let logo = b.picture(
        "Logo",
        [710.0, 290.0, 500.0, 500.0],
        FrameShape::Rounded(60.0),
        0.58,
    );
    b.xf(
        logo,
        Prop::Rotation,
        vec![eased(0.0, [-180.0, 0.0]), eased(1.2, [0.0, 0.0])],
    );
    b.scale(logo, vec![eased(0.0, [0.3, 0.3]), eased(1.2, [1.0, 1.0])]);
    b.fade(logo, &[(0.0, 0.0), (0.6, 1.0)]);
    b.picture_param("logo", "Logo", logo);
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0xf2efe6,
    );
    b.duration_param(2.5);
}

fn square_quote(b: &mut Builder) {
    let bg = b.background(0x1e6b3a);
    let mark = b.text(
        "Quote mark",
        "\u{201c}",
        260.0,
        true,
        0x7ee095,
        [90.0, 90.0, 300.0, 260.0],
        TextAlign::Left,
    );
    let quote = b.text(
        "Quote",
        "Make the thing you wish existed.",
        78.0,
        true,
        0xffffff,
        [120.0, 340.0, 840.0, 420.0],
        TextAlign::Left,
    );
    let who = b.text(
        "Author",
        "\u{2014} A. Maker",
        40.0,
        false,
        0xd8f5df,
        [120.0, 820.0, 840.0, 70.0],
        TextAlign::Left,
    );
    b.fade(mark, &[(0.0, 0.0), (0.5, 1.0)]);
    b.slide_in(quote, 0.3, 1.1, [0.0, 50.0]);
    b.fade(quote, &[(0.3, 0.0), (1.1, 1.0)]);
    b.fade(who, &[(1.0, 0.0), (1.6, 1.0)]);
    b.text_param("quote", "Quote", quote, "Make the thing you wish existed.");
    b.text_param("author", "Author", who, "\u{2014} A. Maker");
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0x1e6b3a,
    );
    b.duration_param(6.0);
}

fn story_announce(b: &mut Builder) {
    let bg = b.background(0x101622);
    let pic = b.picture(
        "Picture",
        [80.0, 160.0, 920.0, 920.0],
        FrameShape::Rounded(40.0),
        0.08,
    );
    let head = b.text(
        "Headline",
        "New drop this Friday",
        96.0,
        true,
        0xffffff,
        [80.0, 1160.0, 920.0, 300.0],
        TextAlign::Center,
    );
    let button = b.rect("Button", 290.0, 1560.0, 500.0, 120.0, 60.0, 0x4cc26b);
    let label = b.text(
        "Button text",
        "Swipe up",
        48.0,
        true,
        0x101622,
        [290.0, 1570.0, 500.0, 100.0],
        TextAlign::Center,
    );
    b.scale(pic, vec![eased(0.0, [1.15, 1.15]), eased(5.0, [1.0, 1.0])]);
    b.slide_in(head, 0.3, 1.0, [0.0, 80.0]);
    b.fade(head, &[(0.3, 0.0), (1.0, 1.0)]);
    b.scale(
        button,
        vec![overshoot(1.0, [0.0, 0.0]), eased(1.5, [1.0, 1.0])],
    );
    b.fade(label, &[(1.3, 0.0), (1.6, 1.0)]);
    b.picture_param("picture", "Picture", pic);
    b.text_param("headline", "Headline", head, "New drop this Friday");
    b.text_param("button", "Button text", label, "Swipe up");
    b.colour_param(
        "button-colour",
        "Button colour",
        &[(button, TargetWhat::Fill)],
        0x4cc26b,
    );
    b.toggle_param("show-button", "Show the button", &[button, label]);
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0x101622,
    );
    b.duration_param(5.0);
}

fn subscribe_badge(b: &mut Builder) {
    let card = b.rect("Card", 240.0, 380.0, 600.0, 320.0, 40.0, 0xffffff);
    let heart = b.ellipse("Badge", 540.0, 470.0, 50.0, 50.0, Some(0xe0412f), None);
    let line = b.text(
        "Call to action",
        "Follow for more",
        64.0,
        true,
        0x15181f,
        [270.0, 540.0, 540.0, 120.0],
        TextAlign::Center,
    );
    b.scale(
        card,
        vec![overshoot(0.0, [0.0, 0.0]), eased(0.5, [1.0, 1.0])],
    );
    b.scale(
        heart,
        vec![
            springy(0.4, [0.0, 0.0]),
            eased(1.2, [1.0, 1.0]),
            eased(1.6, [1.2, 1.2]),
            eased(1.9, [1.0, 1.0]),
        ],
    );
    b.fade(line, &[(0.5, 0.0), (0.9, 1.0)]);
    b.text_param("call", "Call to action", line, "Follow for more");
    b.colour_param(
        "badge",
        "Badge colour",
        &[(heart, TargetWhat::Fill)],
        0xe0412f,
    );
    b.colour_param("card", "Card colour", &[(card, TargetWhat::Fill)], 0xffffff);
    b.duration_param(3.0);
}

fn three_pictures(b: &mut Builder) {
    let bg = b.background(0x0d0f14);
    let mut pics = Vec::new();
    for i in 0..3 {
        pics.push(b.picture(
            &format!("Picture {}", i + 1),
            [0.0, 0.0, 1920.0, 1080.0],
            FrameShape::Rectangle,
            0.12 + 0.3 * i as f32,
        ));
    }
    for (i, p) in pics.iter().enumerate() {
        let t = 3.0 * i as f64;
        let mut keys = vec![(t, 0.0), (t + 0.6, 1.0)];
        if i < 2 {
            keys.push((t + 3.0, 1.0));
            keys.push((t + 3.6, 0.0));
        }
        b.fade(*p, &keys);
        b.scale(*p, vec![eased(t, [1.0, 1.0]), eased(t + 3.6, [1.08, 1.08])]);
    }
    let caption = b.text(
        "Caption",
        "Summer, in three pictures",
        56.0,
        true,
        0xffffff,
        [160.0, 900.0, 1600.0, 110.0],
        TextAlign::Center,
    );
    b.fade(caption, &[(0.5, 0.0), (1.2, 1.0)]);
    for (i, p) in pics.iter().enumerate() {
        b.picture_param(
            &format!("picture-{}", i + 1),
            &format!("Picture {}", i + 1),
            *p,
        );
    }
    b.text_param("caption", "Caption", caption, "Summer, in three pictures");
    b.toggle_param("show-caption", "Show the caption", &[caption]);
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0x0d0f14,
    );
    b.duration_param(9.0);
}

fn slow_zoom(b: &mut Builder) {
    let pic = b.picture(
        "Picture",
        [0.0, 0.0, 1920.0, 1080.0],
        FrameShape::Rectangle,
        0.7,
    );
    let band = b.rect("Band", 0.0, 860.0, 1920.0, 220.0, 0.0, 0x101622);
    let caption = b.text(
        "Caption",
        "A place worth seeing",
        64.0,
        true,
        0xffffff,
        [120.0, 880.0, 1680.0, 120.0],
        TextAlign::Left,
    );
    b.scale(pic, vec![eased(0.0, [1.0, 1.0]), eased(6.0, [1.18, 1.18])]);
    b.xf(
        pic,
        Prop::Position,
        vec![eased(0.0, [0.0, 0.0]), eased(6.0, [-80.0, -30.0])],
    );
    b.fade(band, &[(0.0, 0.0), (0.8, 0.8)]);
    b.slide_in(caption, 0.5, 1.3, [-120.0, 0.0]);
    b.fade(caption, &[(0.5, 0.0), (1.3, 1.0)]);
    b.picture_param("picture", "Picture", pic);
    b.text_param("caption", "Caption", caption, "A place worth seeing");
    b.duration_param(6.0);
}

fn countdown(b: &mut Builder) {
    let bg = b.background(0x15181f);
    let ring = b.ellipse(
        "Ring",
        540.0,
        540.0,
        300.0,
        300.0,
        None,
        Some((0x4cc26b, 24.0)),
    );
    let number = b.text(
        "Text",
        "Soon",
        160.0,
        true,
        0xffffff,
        [190.0, 390.0, 700.0, 300.0],
        TextAlign::Center,
    );
    if let Some(r) = ring {
        let mut t = Track::new(r, Prop::TrimEnd);
        t.keys = vec![eased(0.0, [0.0, 0.0]), eased(2.5, [1.0, 0.0])];
        b.anim.put_track(t);
    }
    b.scale(
        number,
        vec![overshoot(0.3, [0.5, 0.5]), eased(0.9, [1.0, 1.0])],
    );
    b.fade(number, &[(0.3, 0.0), (0.7, 1.0)]);
    b.text_param("text", "Text", number, "Soon");
    b.colour_param(
        "ring",
        "Ring colour",
        &[(ring, TargetWhat::Stroke)],
        0x4cc26b,
    );
    b.colour_param(
        "background",
        "Background",
        &[(bg, TargetWhat::FillLayer)],
        0x15181f,
    );
    b.duration_param(3.0);
}

/// The built-in templates.
pub const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "clean-title",
        name: "Clean title",
        description: "A title and a subtitle rise into place over a dark page.",
        category: Category::Titles,
        tags: &["minimal", "dark"],
        size: HD,
        seconds: 4.0,
        poster: 2.0,
        build: clean_title,
    },
    Builtin {
        id: "impact-title",
        name: "Impact title",
        description: "A colour bar opens and a bold word springs out of it.",
        category: Category::Titles,
        tags: &["bold", "news"],
        size: HD,
        seconds: 3.0,
        poster: 1.5,
        build: impact_title,
    },
    Builtin {
        id: "bar-lower-third",
        name: "Bar lower third",
        description: "Name and role slide in on a bar at the bottom left.",
        category: Category::LowerThirds,
        tags: &["name", "interview"],
        size: HD,
        seconds: 5.0,
        poster: 2.0,
        build: bar_lower_third,
    },
    Builtin {
        id: "pill-lower-third",
        name: "Pill label",
        description: "A round label pops up with a blinking dot.",
        category: Category::LowerThirds,
        tags: &["live", "label"],
        size: HD,
        seconds: 4.0,
        poster: 2.0,
        build: pill_lower_third,
    },
    Builtin {
        id: "colour-wipe",
        name: "Colour wipe",
        description: "Two colour panels sweep across the picture.",
        category: Category::Transitions,
        tags: &["wipe"],
        size: HD,
        seconds: 2.0,
        poster: 0.9,
        build: colour_wipe,
    },
    Builtin {
        id: "circle-reveal",
        name: "Circle reveal",
        description: "A circle grows from the middle with a ring that spreads out.",
        category: Category::Transitions,
        tags: &["circle"],
        size: HD,
        seconds: 1.5,
        poster: 0.6,
        build: circle_reveal,
    },
    Builtin {
        id: "stripes",
        name: "Stripes",
        description: "Three stripes cross the picture one after another.",
        category: Category::Transitions,
        tags: &["stripes", "wipe"],
        size: HD,
        seconds: 2.0,
        poster: 0.8,
        build: stripes,
    },
    Builtin {
        id: "logo-pop",
        name: "Logo pop",
        description: "The logo springs out of a ring and the name rises under it.",
        category: Category::LogoReveals,
        tags: &["logo", "brand"],
        size: HD,
        seconds: 3.0,
        poster: 2.0,
        build: logo_pop,
    },
    Builtin {
        id: "logo-spin",
        name: "Logo spin",
        description: "The logo turns and grows into place.",
        category: Category::LogoReveals,
        tags: &["logo"],
        size: HD,
        seconds: 2.5,
        poster: 1.6,
        build: logo_spin,
    },
    Builtin {
        id: "square-quote",
        name: "Square quote",
        description: "A quote and its author fade in on a square post.",
        category: Category::Social,
        tags: &["quote", "square"],
        size: SQUARE,
        seconds: 6.0,
        poster: 2.5,
        build: square_quote,
    },
    Builtin {
        id: "story-announce",
        name: "Story announcement",
        description: "A tall story with a picture, a headline and a button.",
        category: Category::Social,
        tags: &["story", "vertical"],
        size: TALL,
        seconds: 5.0,
        poster: 2.0,
        build: story_announce,
    },
    Builtin {
        id: "follow-card",
        name: "Follow card",
        description: "A card with a badge that pops twice.",
        category: Category::Social,
        tags: &["follow", "square"],
        size: SQUARE,
        seconds: 3.0,
        poster: 1.4,
        build: subscribe_badge,
    },
    Builtin {
        id: "countdown-ring",
        name: "Ring countdown",
        description: "A ring draws itself round a short word.",
        category: Category::Social,
        tags: &["countdown", "square"],
        size: SQUARE,
        seconds: 3.0,
        poster: 1.5,
        build: countdown,
    },
    Builtin {
        id: "three-pictures",
        name: "Three pictures",
        description: "Three pictures cross-fade with a slow zoom and a caption.",
        category: Category::Slideshows,
        tags: &["photos", "slideshow"],
        size: HD,
        seconds: 9.0,
        poster: 1.5,
        build: three_pictures,
    },
    Builtin {
        id: "slow-zoom",
        name: "Slow zoom",
        description: "One picture drifts and zooms slowly under a caption band.",
        category: Category::Slideshows,
        tags: &["photo"],
        size: HD,
        seconds: 6.0,
        poster: 2.0,
        build: slow_zoom,
    },
];

/// The document of built-in template `i` at scale `k` (1 = its own size).
pub fn build_builtin(i: usize, k: f32, fonts: Option<&Fonts>) -> Option<Document> {
    let b = BUILTINS.get(i)?;
    let lib = fonts.and_then(|f| f.get());
    let mut builder = Builder::new(b.size.0, b.size.1, b.seconds, k, lib);
    (b.build)(&mut builder);
    Some(builder.finish(b, fonts))
}

/// The manifests of the built-in templates (built once, without fonts).
fn builtin_infos() -> &'static [TemplateInfo] {
    static INFOS: std::sync::OnceLock<Vec<TemplateInfo>> = std::sync::OnceLock::new();
    INFOS.get_or_init(|| {
        BUILTINS
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let doc = build_builtin(i, 0.05, None)?;
                Some(TemplateInfo {
                    manifest: doc.template()?.clone(),
                    source: Source::Builtin(i),
                    seconds: b.seconds,
                })
            })
            .collect()
    })
}

// ---------------------------------------------------------------------------------------------
// Previews.

/// The composite of `doc` as sRGB RGBA bytes (straight alpha).
fn rgba8_of(doc: &Document) -> Vec<u8> {
    let px = nvp_raster::composite_document(doc);
    let mut out = Vec::with_capacity(px.len() * 4);
    // Linear light, premultiplied: straight sRGB for the textures.
    for p in px {
        let a = p[3].clamp(0.0, 1.0);
        for &ch in &p[..3] {
            let v = if a > 0.0 { (ch / a).max(0.0) } else { 0.0 };
            out.push((nvp_color::linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8);
        }
        out.push((a * 255.0).round() as u8);
    }
    out
}

/// Box-averages an RGBA picture to fit `side` on its long side.
fn shrink(rgba: &[u8], w: u32, h: u32, side: u32) -> (u32, u32, Vec<u8>) {
    let f = (w.max(h) as f32 / side as f32).max(1.0);
    let (nw, nh) = (
        ((w as f32 / f).round() as u32).max(1),
        ((h as f32 / f).round() as u32).max(1),
    );
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        let (y0, y1) = ((y * h / nh), ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = ((x * w / nw), ((x + 1) * w / nw).max(x * w / nw + 1));
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    let o = ((sy * w + sx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += u32::from(rgba[o + c]);
                    }
                    n += 1;
                }
            }
            let o = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (acc[c] / n.max(1)) as u8;
            }
        }
    }
    (nw, nh, out)
}

/// Makes the moving preview of a template (`frames` pictures over its length). Pure: runs on
/// the preview worker; also used by tests and the timing test.
pub fn make_preview(
    info: &TemplateInfo,
    fonts: Option<&Fonts>,
    side: u32,
    frames: usize,
) -> Option<Preview> {
    let started = std::time::Instant::now();
    let mut doc = match &info.source {
        Source::Builtin(i) => {
            let b = BUILTINS.get(*i)?;
            let k = side as f32 / b.size.0.max(b.size.1) as f32;
            build_builtin(*i, k, fonts)?
        }
        Source::File(p) => {
            let mut d = nvp_io::animtemplate::load_template(p).ok()?.doc;
            if let Some(f) = fonts {
                let painter = Arc::new(crate::sharpui::FontPainter::new(f.clone()));
                nvp_core::anim::install_painter(&mut d, painter);
            }
            d
        }
    };
    let s = doc.anim().setup;
    let span = (s.work_end.0 - s.work_start.0).max(1);
    let n = frames.max(1);
    let mut out = Vec::with_capacity(n);
    let (mut pw, mut ph) = (0, 0);
    for f in 0..n {
        let t = Time(s.work_start.0 + span * (f as i64) / n as i64);
        nvp_core::anim::pose(&mut doc, t);
        let (w, h) = doc.canvas_size();
        let rgba = rgba8_of(&doc);
        let (nw, nh, small) = if w.max(h) > side {
            shrink(&rgba, w, h, side)
        } else {
            (w, h, rgba)
        };
        pw = nw;
        ph = nh;
        out.push(small);
    }
    Some(Preview {
        w: pw,
        h: ph,
        frames: out,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

fn start_worker(fonts: Fonts, ctx: Option<egui::Context>) -> Worker {
    let (jobs, rx) = mpsc::channel::<Job>();
    let (tx, done) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("template-previews".into())
        .spawn(move || {
            nvp_raster::lower_thread_priority();
            while let Ok(job) = rx.recv() {
                let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    make_preview(&job.info, Some(&fonts), PREVIEW_SIDE, PREVIEW_FRAMES)
                }))
                .ok()
                .flatten();
                if tx.send((job.key, p)).is_err() {
                    break;
                }
                if let Some(c) = &ctx {
                    c.request_repaint();
                }
            }
        });
    Worker { jobs, done }
}

// ---------------------------------------------------------------------------------------------
// Values and settings.

/// A value for one setting.
pub enum ParamValue {
    Text(String),
    Picture(nvp_io::Rgba8Image),
    Colour([u8; 4]),
    Number(f64),
    Bool(bool),
}

/// A value from text (pictures come as files and are read by the caller).
pub fn parse_value(kind: ParamKind, s: &str) -> Result<ParamValue, String> {
    let s2 = s.trim();
    Ok(match kind {
        ParamKind::Text => ParamValue::Text(s.chars().take(nvp_core::MAX_TEXT_CHARS).collect()),
        ParamKind::Colour => ParamValue::Colour(
            nvp_io::animtemplate::parse_hex(s2)
                .ok_or_else(|| format!("'{s2}' is no colour; write #RRGGBB"))?,
        ),
        ParamKind::Number | ParamKind::Duration => ParamValue::Number(
            s2.parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(|| format!("'{s2}' is no number"))?,
        ),
        ParamKind::Toggle => ParamValue::Bool(match s2.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true,
            "0" | "false" | "off" | "no" => false,
            _ => return Err(format!("'{s2}' is not on or off")),
        }),
        ParamKind::Picture => return Err("a picture setting takes a file".into()),
    })
}

/// The value a setting shows now (from its first target).
pub fn current_value(doc: &Document, p: &TemplateParam) -> Option<ParamValue> {
    if p.kind == ParamKind::Duration {
        let s = doc.anim().setup;
        return Some(ParamValue::Number(
            s.duration.0 as f64 / nvp_core::anim::FLICKS as f64,
        ));
    }
    let t = p.targets.first()?;
    Some(match t.what {
        TargetWhat::Text => ParamValue::Text(doc.text(t.layer)?.text.clone()),
        TargetWhat::TextColour => ParamValue::Colour(doc.text(t.layer)?.color),
        TargetWhat::Fill => match doc.vector(t.layer)?.fill {
            Some(Paint::Solid(c)) => ParamValue::Colour(c),
            _ => return None,
        },
        TargetWhat::Stroke => match doc.vector(t.layer)?.stroke.as_ref()?.paint {
            Paint::Solid(c) => ParamValue::Colour(c),
            _ => return None,
        },
        TargetWhat::FillLayer => match doc.fill(t.layer)? {
            FillData::Solid { color, alpha } => ParamValue::Colour([
                (color[0] * 255.0).round() as u8,
                (color[1] * 255.0).round() as u8,
                (color[2] * 255.0).round() as u8,
                (alpha * 255.0).round() as u8,
            ]),
            _ => return None,
        },
        TargetWhat::Visible => ParamValue::Bool(doc.layer(t.layer)?.visible),
        TargetWhat::Picture => return None,
        TargetWhat::Prop(prop) => {
            ParamValue::Number(nvp_core::anim::prop::read(doc, t.layer, prop)?[0])
        }
    })
}

/// Every key time of `anim` scaled by `f` (the length of the timeline too).
pub fn retimed(anim: &AnimData, f: f64) -> AnimData {
    let mut a = anim.clone();
    let scale = |t: Time| Time((t.0 as f64 * f).round() as i64);
    let tracks: Vec<Track> = a.tracks().cloned().collect();
    for mut t in tracks {
        for k in &mut t.keys {
            k.t = scale(k.t);
        }
        a.put_track(t);
    }
    let shapes: Vec<_> = a.shape_tracks().cloned().collect();
    for mut s in shapes {
        for k in &mut s.keys {
            k.t = scale(k.t);
        }
        a.put_shape_track(s);
    }
    a.setup.duration = scale(a.setup.duration);
    a.setup.work_start = scale(a.setup.work_start);
    a.setup.work_end = scale(a.setup.work_end);
    a.setup = a.setup.cleaned();
    a
}

/// The commands that give setting `p` of `doc` the value `v` (applied in order, one undo
/// step together).
pub fn param_commands(
    doc: &Document,
    lib: Option<&nvp_text::FontLibrary>,
    p: &TemplateParam,
    v: &ParamValue,
) -> Result<Vec<Box<dyn Command>>, String> {
    let mut out: Vec<Box<dyn Command>> = Vec::new();
    match (p.kind, v) {
        (ParamKind::Duration, ParamValue::Number(s)) => {
            let s = s.clamp(p.min, p.max);
            let old = doc.anim().setup.duration.0 as f64 / nvp_core::anim::FLICKS as f64;
            if old > 0.0 && (s - old).abs() > 1e-6 {
                out.push(Box::new(SetAnim::new(
                    "Template length",
                    retimed(doc.anim(), s / old),
                )));
            }
            return Ok(out);
        }
        (ParamKind::Text, ParamValue::Text(_))
        | (ParamKind::Colour, ParamValue::Colour(_))
        | (ParamKind::Number, ParamValue::Number(_))
        | (ParamKind::Toggle, ParamValue::Bool(_))
        | (ParamKind::Picture, ParamValue::Picture(_)) => {}
        _ => return Err(format!("'{}' takes another kind of value", p.label)),
    }
    let mut anim: Option<AnimData> = None;
    for t in &p.targets {
        let id = t.layer;
        let layer_t = doc
            .layer(id)
            .map(|l| l.transform)
            .ok_or("a layer of the template is gone")?;
        match (t.what, v) {
            (TargetWhat::Text, ParamValue::Text(_))
            | (TargetWhat::TextColour, ParamValue::Colour(_))
                if doc.text(id).is_some() =>
            {
                let mut data = doc.text(id).cloned().unwrap_or_default();
                match v {
                    ParamValue::Text(s) => {
                        let all = 0..data.text.len();
                        data.replace_range(all, s);
                    }
                    ParamValue::Colour(c) => {
                        crate::textui::colour_everywhere(&mut data, *c, doc.styles())
                    }
                    _ => {}
                }
                let frame = doc.frame(id).cloned();
                let img = match (lib, &frame) {
                    (Some(l), Some(f)) => {
                        let shown = doc.rendered_text(id, &data);
                        nvp_text::render_all(l, &shown, &[f])
                            .ok()
                            .and_then(|mut v| (!v.is_empty()).then(|| v.remove(0)))
                            .map(|r| {
                                let mut img = TiledImage::new(r.width.max(1), r.height.max(1));
                                img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
                                img
                            })
                    }
                    _ => None,
                }
                .or_else(|| doc.pixels(id).cloned())
                .unwrap_or_else(|| TiledImage::new(1, 1));
                out.push(Box::new(nvp_core::SetText::edit(id, data, img, layer_t)));
            }
            (TargetWhat::Fill | TargetWhat::Stroke, ParamValue::Colour(c)) => {
                let Some(mut data) = doc.vector(id).cloned() else {
                    continue;
                };
                if t.what == TargetWhat::Fill {
                    data.fill = Some(Paint::Solid(*c));
                } else if let Some(s) = data.stroke.as_mut() {
                    s.paint = Paint::Solid(*c);
                }
                let old = data.origin;
                let (new, img) = Ui::render_shape(&data, None)?;
                let moved = Transform::translate(
                    (new.origin.0 - old.0) as f32,
                    (new.origin.1 - old.1) as f32,
                )
                .then(layer_t);
                out.push(Box::new(nvp_core::SetVector::edit(
                    id,
                    "Template colour",
                    new,
                    img,
                    moved,
                )));
            }
            (TargetWhat::FillLayer, ParamValue::Colour(c)) => {
                let rgb = [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0);
                out.push(Box::new(nvp_core::SetFill::new(
                    id,
                    FillData::Solid {
                        color: rgb,
                        alpha: f32::from(c[3]) / 255.0,
                    },
                )));
            }
            (TargetWhat::Visible, ParamValue::Bool(b)) => {
                out.push(Box::new(nvp_core::SetVisible::new(id, *b)));
            }
            (TargetWhat::Picture, ParamValue::Picture(img)) => {
                let Some(mut data) = doc.imageframe(id).cloned() else {
                    continue;
                };
                let mut tiled = TiledImage::new(img.width, img.height);
                tiled.blit_rgba8(0, 0, img.width, img.height, &img.data);
                data.picture = Some(Arc::new(tiled));
                data.zoom = 1.0;
                data.offset = (0.0, 0.0);
                data.sanitize();
                let pixels = nvp_raster::render_image_frame(&data);
                out.push(Box::new(nvp_core::SetImageFrame::edit(
                    id,
                    "Template picture",
                    data,
                    pixels,
                    layer_t,
                )));
            }
            (TargetWhat::Prop(prop), ParamValue::Number(x)) => {
                let x = x.clamp(p.min, p.max);
                let a = anim.get_or_insert_with(|| doc.anim().clone());
                if let Some(tr) = a.track_mut(id, prop).filter(|tr| !tr.keys.is_empty()) {
                    // The motion keeps its shape: every key moves by the same amount.
                    let rest = tr.keys.last().map_or(0.0, |k| k.v[0]);
                    for k in &mut tr.keys {
                        k.v = prop.clamp([k.v[0] + x - rest, 0.0, 0.0, 0.0]);
                    }
                } else {
                    let c: Option<Box<dyn Command>> = match prop {
                        Prop::Opacity => Some(Box::new(nvp_core::SetOpacity::new(
                            id,
                            x.clamp(0.0, 1.0) as f32,
                        ))),
                        Prop::FillOpacity => Some(Box::new(nvp_core::SetFillOpacity::new(
                            id,
                            x.clamp(0.0, 1.0) as f32,
                        ))),
                        Prop::Filter(n) => doc.filter(id).and_then(|f| {
                            let mut ps = f.params();
                            *ps.get_mut(n as usize)? = x as f32;
                            nvp_core::Filter::from_params(f.kind(), &ps).map(|nf| {
                                Box::new(nvp_core::SetFilter::new(id, nf)) as Box<dyn Command>
                            })
                        }),
                        Prop::Adjust(n) => doc.adjustment(id).and_then(|ad| {
                            let mut ps = ad.params();
                            *ps.get_mut(n as usize)? = x as f32;
                            nvp_core::Adjustment::from_params(ad.kind(), &ps).map(|na| {
                                Box::new(nvp_core::SetAdjustment::new(id, na)) as Box<dyn Command>
                            })
                        }),
                        _ => None,
                    };
                    match c {
                        Some(c) => out.push(c),
                        None => {
                            return Err(format!(
                                "'{}' cannot be set without keys on {}",
                                p.label,
                                prop.label()
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(a) = anim {
        out.push(Box::new(SetAnim::new("Template setting", a)));
    }
    Ok(out)
}

/// Gives setting `id` of `doc` the value `v` straight (no undo; for a document not open yet).
pub fn set_param_in(
    doc: &mut Document,
    lib: Option<&nvp_text::FontLibrary>,
    id: &str,
    v: &ParamValue,
) -> Result<(), String> {
    let p = doc
        .template()
        .and_then(|m| m.param(id))
        .cloned()
        .ok_or_else(|| format!("the template has no setting '{id}'"))?;
    for mut c in param_commands(doc, lib, &p, v)? {
        c.apply(doc).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A manifest for a document that has none: its texts (top to bottom), picture frames and the
/// length become settings.
pub fn manifest_for(doc: &Document, name: &str) -> TemplateManifest {
    if let Some(m) = doc.template() {
        let mut m = m.clone();
        if !name.trim().is_empty() {
            m.name = name.trim().into();
            m.id = nvp_core::template::clean_id(name);
        }
        m.sanitize();
        return m;
    }
    let mut ids = doc.walk();
    ids.sort_by(|a, b| {
        let y = |id: &LayerId| doc.canvas_bounds(*id).map_or(0.0, |r| r.y0);
        y(a).total_cmp(&y(b))
    });
    let mut params = Vec::new();
    let (mut texts, mut pics) = (0, 0);
    for id in ids {
        let Some(layer) = doc.layer(id) else { continue };
        if let Some(t) = doc.text(id) {
            texts += 1;
            params.push(
                TemplateParam::new(
                    &format!("text-{texts}"),
                    &layer.name,
                    ParamKind::Text,
                    vec![target(id, TargetWhat::Text)],
                )
                .with_default(ParamDefault::Text(t.text.chars().take(200).collect())),
            );
        } else if doc.imageframe(id).is_some() {
            pics += 1;
            params.push(TemplateParam::new(
                &format!("picture-{pics}"),
                &layer.name,
                ParamKind::Picture,
                vec![target(id, TargetWhat::Picture)],
            ));
        }
    }
    let secs = doc.anim().setup.duration.0 as f64 / nvp_core::anim::FLICKS as f64;
    if !doc.anim().is_empty() {
        params.push(
            TemplateParam::new(
                "length",
                "Length (seconds)",
                ParamKind::Duration,
                Vec::new(),
            )
            .with_range(1.0, 60.0)
            .with_default(ParamDefault::Number(secs)),
        );
    }
    let mut m = TemplateManifest {
        id: nvp_core::template::clean_id(name),
        name: name.trim().into(),
        description: String::new(),
        category: Category::Other,
        tags: Vec::new(),
        size: doc.canvas_size(),
        poster: secs / 2.0,
        params,
    };
    m.sanitize();
    m
}

// ---------------------------------------------------------------------------------------------
// Ui.

impl Ui {
    /// Every template: the built-in ones, then the person's own (a later one with the same id
    /// is left out).
    pub fn template_list(&self) -> Vec<TemplateInfo> {
        let mut out: Vec<TemplateInfo> = builtin_infos().to_vec();
        if let Some(dir) = user_dir(&self.anim_templates) {
            for (path, manifest) in nvp_io::animtemplate::list_templates(&dir) {
                out.push(TemplateInfo {
                    manifest,
                    source: Source::File(path),
                    seconds: 0.0,
                });
            }
        }
        let mut seen: HashSet<String> = HashSet::new();
        out.retain(|t| seen.insert(t.manifest.id.clone()));
        out
    }

    /// The template with id (or name) `id`.
    pub fn template_find(&self, id: &str) -> Option<TemplateInfo> {
        self.template_list()
            .into_iter()
            .find(|t| t.manifest.id == id || t.manifest.name.eq_ignore_ascii_case(id))
    }

    /// The document of a template at its own size, with the program's fonts.
    pub fn template_document(&self, info: &TemplateInfo) -> Result<Document, String> {
        match &info.source {
            Source::Builtin(i) => build_builtin(*i, 1.0, Some(&self.fonts))
                .ok_or_else(|| "the template could not be made".into()),
            Source::File(p) => nvp_io::animtemplate::load_template(p)
                .map(|t| t.doc)
                .map_err(|e| e.to_string()),
        }
    }

    /// Makes a new document (a new tab) from template `id`, with `values` set first.
    pub fn template_apply(
        &mut self,
        id: &str,
        values: &[(String, ParamValue)],
    ) -> Result<(), String> {
        let info = self
            .template_find(id)
            .ok_or_else(|| format!("there is no template '{id}'"))?;
        let mut doc = self.template_document(&info)?;
        for (pid, v) in values {
            set_param_in(&mut doc, self.fonts.get(), pid, v)?;
        }
        nvp_core::anim::pose(&mut doc, Time::ZERO);
        self.create_document(doc);
        self.ensure_sharp_painter();
        self.anim.time = Time::ZERO;
        self.message = Some(format!(
            "Made a document from the template '{}'",
            info.manifest.name
        ));
        Ok(())
    }

    /// Gives a setting of the open template a new value (one undo step).
    pub fn template_set_param(&mut self, id: &str, v: &ParamValue) -> Result<(), String> {
        let p = self
            .doc
            .template()
            .and_then(|m| m.param(id))
            .cloned()
            .ok_or_else(|| format!("the open document has no template setting '{id}'"))?;
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let cmds = param_commands(&self.doc, self.fonts.get(), &p, v)?;
        if cmds.is_empty() {
            return Ok(());
        }
        let before = self.history.len();
        for c in cmds {
            self.exec_box(c);
        }
        self.fold_steps(before, &format!("Template: {}", p.label));
        self.ensure_sharp_painter();
        let t = self.anim.time;
        nvp_core::anim::pose(&mut self.doc, t);
        Ok(())
    }

    /// Saves the open document as a template into the person's folder (or `path`), with the
    /// manifest it has or one made from its texts and picture frames.
    pub fn template_save(&mut self, name: &str, path: Option<&Path>) -> Result<PathBuf, String> {
        if !self.has_document {
            return Err("There is no document to save as a template".into());
        }
        let name = if name.trim().is_empty() {
            self.doc
                .template()
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "My template".into())
        } else {
            name.trim().to_string()
        };
        let m = manifest_for(&self.doc, &name);
        if m.id.is_empty() {
            return Err("The name needs letters or digits".into());
        }
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => {
                let dir =
                    user_dir(&self.anim_templates).ok_or("There is no folder for templates")?;
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                dir.join(format!("{}.nvp", m.id))
            }
        };
        let mut doc = self.doc.clone();
        doc.set_template(Some(m.clone()));
        nvp_core::anim::pose(&mut doc, Time::ZERO);
        nvp_io::animtemplate::save_template(&path, &doc, &m).map_err(|e| e.to_string())?;
        self.doc.set_template(Some(m));
        Ok(path)
    }

    /// Copies a template file into the person's folder (checked first).
    pub fn template_import(&mut self, path: &Path) -> Result<String, String> {
        let t = nvp_io::animtemplate::load_template(path).map_err(|e| e.to_string())?;
        let dir = user_dir(&self.anim_templates).ok_or("There is no folder for templates")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let to = dir.join(format!("{}.nvp", t.manifest.id));
        nvp_io::animtemplate::save_template(&to, &t.doc, &t.manifest).map_err(|e| e.to_string())?;
        Ok(format!("Added the template '{}'", t.manifest.name))
    }

    /// Asks the worker for previews of `infos` that are not made yet; uploads finished ones.
    pub fn template_previews_tick(&mut self, ctx: Option<&egui::Context>, infos: &[TemplateInfo]) {
        let st = &mut self.anim_templates;
        if st.worker.is_none() {
            st.worker = Some(start_worker(self.fonts.clone(), ctx.cloned()));
        }
        let Some(w) = &st.worker else { return };
        while let Ok((key, p)) = w.done.try_recv() {
            st.waiting.remove(&key);
            if let Some(p) = p {
                let tex = match ctx {
                    Some(c) => p
                        .frames
                        .iter()
                        .enumerate()
                        .map(|(i, f)| {
                            let img = egui::ColorImage::from_rgba_unmultiplied(
                                [p.w as usize, p.h as usize],
                                f,
                            );
                            c.load_texture(
                                format!("template-{key}-{i}"),
                                img,
                                egui::TextureOptions::LINEAR,
                            )
                        })
                        .collect(),
                    None => Vec::new(),
                };
                st.order.push(key.clone());
                st.previews.insert(key, (p, tex));
                while st.order.len() > MAX_PREVIEWS {
                    let old = st.order.remove(0);
                    st.previews.remove(&old);
                }
            }
        }
        for info in infos {
            let key = info.key();
            if st.previews.contains_key(&key) || st.waiting.contains(&key) {
                continue;
            }
            if w.jobs
                .send(Job {
                    key: key.clone(),
                    info: info.clone(),
                })
                .is_ok()
            {
                st.waiting.insert(key);
            }
        }
    }

    /// Waits (tests) until no preview is being made, at most `limit`.
    pub fn template_previews_wait(
        &mut self,
        infos: &[TemplateInfo],
        limit: std::time::Duration,
    ) -> bool {
        let start = std::time::Instant::now();
        loop {
            self.template_previews_tick(None, infos);
            if self.anim_templates.waiting.is_empty() {
                return true;
            }
            if start.elapsed() > limit {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// A Lottie file read by `nvp_io::lottie` made ready to show: shapes and text drawn with the
/// program's fonts, the masks moved into the pixel grid the shapes got and drawn, the painter
/// installed and the document posed at its start.
pub fn finish_lottie(imp: nvp_io::lottie::Imported, fonts: &Fonts) -> Document {
    let mut doc = imp.doc;
    let painter = Arc::new(crate::sharpui::FontPainter::new(fonts.clone()));
    nvp_core::anim::AnimPainter::repaint(painter.as_ref(), &mut doc, &imp.repaint);
    // Masks were read in content space; the pixel grid of a drawn shape starts at its origin.
    let mut anim = doc.anim().clone();
    let mut moved = false;
    for &id in &imp.remask {
        let o = nvp_core::anim::xform::content_origin(&doc, id);
        if o == [0.0; 2] {
            continue;
        }
        let t = Transform::translate(-o[0] as f32, -o[1] as f32);
        let shift = |paths: &[SubPath]| -> Vec<SubPath> {
            VectorData {
                paths: paths.to_vec(),
                ..VectorData::default()
            }
            .transformed(t)
            .paths
        };
        if let Some(m) = doc.layer_mut(id).and_then(|l| l.mask_shape.as_mut()) {
            m.paths = shift(&m.paths);
        }
        if let Some(tr) = anim.shape_track_mut(id, nvp_core::anim::ShapeTarget::Mask) {
            for k in &mut tr.keys {
                k.paths = Arc::new(shift(&k.paths));
            }
            moved = true;
        }
    }
    if moved {
        doc.load_anim(anim);
    }
    nvp_core::anim::AnimPainter::repaint_masks(painter.as_ref(), &mut doc, &imp.remask);
    nvp_core::anim::install_painter(&mut doc, painter);
    nvp_core::anim::pose(&mut doc, Time::ZERO);
    doc
}

impl Ui {
    /// File > Import Lottie: the animation as a new document.
    pub fn lottie_import(&mut self, path: &Path) -> Result<String, String> {
        let imp = nvp_io::lottie::import_file(path).map_err(|e| e.to_string())?;
        let notes = imp.notes.clone();
        let doc = finish_lottie(imp, &self.fonts);
        self.create_document(doc);
        self.ensure_sharp_painter();
        self.anim.time = Time::ZERO;
        let mut msg = format!("Imported {}", path.display());
        if !notes.is_empty() {
            msg.push_str(&format!(" ({} note(s): {})", notes.len(), notes.join(" ")));
        }
        Ok(msg)
    }

    /// File > Export Lottie: the document's animation as Lottie JSON.
    pub fn lottie_export(&mut self, path: &Path) -> Result<String, String> {
        if !self.has_document {
            return Err("There is no document to export".into());
        }
        let notes =
            nvp_io::lottie::write(path, &self.doc, self.fonts.get()).map_err(|e| e.to_string())?;
        let mut msg = format!("Exported {}", path.display());
        if !notes.is_empty() {
            msg.push_str(&format!(" ({} note(s): {})", notes.len(), notes.join(" ")));
        }
        Ok(msg)
    }

    /// The picture chosen for the template setting the dialog was opened for.
    pub fn template_picture_chosen(&mut self, path: &Path) -> Result<String, String> {
        let id = self
            .anim_templates
            .picture_for
            .take()
            .ok_or("No template setting is waiting for a picture")?;
        let img = read_picture_file(path, self.gpu_max_side.max(8192))?;
        self.template_set_param(&id, &ParamValue::Picture(img))?;
        Ok(format!("Put {} into the template", path.display()))
    }
}

/// A picture file for a template setting (at most 256 MB, fitted to `max_side`).
pub fn read_picture_file(path: &Path, max_side: u32) -> Result<nvp_io::Rgba8Image, String> {
    let len = std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| e.to_string())?;
    if len > 256 << 20 {
        return Err(format!("{} is too large", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = nvp_io::decode_image_bytes(&bytes, 100_000_000)
        .map_err(|e| format!("{} cannot be read as a picture: {e}", path.display()))?;
    Ok(img.fit_within(max_side).0)
}

// ---------------------------------------------------------------------------------------------
// Gallery and form.

fn matches(info: &TemplateInfo, st: &State) -> bool {
    if st.category.is_some_and(|c| c != info.manifest.category) {
        return false;
    }
    let q = st.search.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let m = &info.manifest;
    m.name.to_lowercase().contains(&q)
        || m.description.to_lowercase().contains(&q)
        || m.category.label().to_lowercase().contains(&q)
        || m.tags.iter().any(|t| t.contains(&q))
}

/// The Templates tab of the Library: the open template's settings form, then the gallery
/// (scrolls when it is taller than the room it has).
pub fn gallery(ui: &mut egui::Ui, app: &mut Ui) {
    egui::ScrollArea::vertical()
        .id_salt("template-gallery")
        .auto_shrink([false, false])
        .show(ui, |ui| gallery_body(ui, app));
}

fn gallery_body(ui: &mut egui::Ui, app: &mut Ui) {
    let tok = crate::theme::tokens();
    if app.has_document && app.doc.template().is_some() {
        form(ui, app);
        ui.separator();
    }
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut app.anim_templates.search)
                .hint_text("Search templates")
                .desired_width(150.0),
        );
        crate::theme::label_as(r, "Search templates");
        let r = ui.button("Import...");
        if crate::theme::named(r, "Import a template")
            .on_hover_text("Add a template file to your templates")
            .clicked()
        {
            app.ask_for_path(crate::app::FileAction::ImportTemplate);
        }
    });
    ui.horizontal_wrapped(|ui| {
        let r = ui.selectable_label(app.anim_templates.category.is_none(), "All");
        if crate::theme::named(r, "Category: All").clicked() {
            app.anim_templates.category = None;
        }
        for c in Category::ALL {
            let r = ui.selectable_label(app.anim_templates.category == Some(c), c.label());
            if crate::theme::named(r, &format!("Category: {}", c.label())).clicked() {
                app.anim_templates.category = Some(c);
            }
        }
    });
    let all = app.template_list();
    let shown: Vec<TemplateInfo> = all
        .into_iter()
        .filter(|t| matches(t, &app.anim_templates))
        .collect();
    app.template_previews_tick(Some(&ui.ctx().clone()), &shown);
    if shown.is_empty() {
        ui.label(
            egui::RichText::new("No template matches.")
                .color(tok.text_dim)
                .small(),
        );
        return;
    }
    let tile_w = 132.0;
    let mut pick: Option<String> = None;
    let now = ui.input(|i| i.time);
    ui.horizontal_wrapped(|ui| {
        for info in &shown {
            let key = info.key();
            ui.allocate_ui(egui::vec2(tile_w, tile_w * 0.75 + 34.0), |ui| {
                ui.vertical(|ui| {
                    let (rect, r) = ui.allocate_exact_size(
                        egui::vec2(tile_w, tile_w * 0.5625),
                        egui::Sense::click(),
                    );
                    ui.painter()
                        .rect_filled(rect, crate::theme::RADIUS, tok.well);
                    let hovered = r.hovered();
                    if let Some((p, tex)) = app.anim_templates.previews.get(&key)
                        && !tex.is_empty()
                    {
                        // Still: the poster; under the pointer it plays.
                        let n = tex.len();
                        let i = if hovered {
                            ui.ctx().request_repaint();
                            ((now * n as f64 / info.seconds.max(1.0)) as usize) % n
                        } else {
                            n / 2
                        };
                        let a = p.w as f32 / p.h.max(1) as f32;
                        let (mut w, mut h) = (rect.width(), rect.width() / a);
                        if h > rect.height() {
                            h = rect.height();
                            w = h * a;
                        }
                        let img = egui::Rect::from_center_size(rect.center(), egui::vec2(w, h));
                        ui.painter().image(
                            tex[i].id(),
                            img,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    } else {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "...",
                            egui::FontId::proportional(14.0),
                            tok.text_dim,
                        );
                    }
                    if hovered {
                        ui.painter().rect_stroke(
                            rect,
                            crate::theme::RADIUS,
                            egui::Stroke::new(1.5, tok.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let r = crate::theme::named(r, &format!("Template {}", info.manifest.name))
                        .on_hover_text(format!(
                            "{}\n{}\nClick to make a document from it",
                            info.manifest.name, info.manifest.description
                        ));
                    if r.clicked() {
                        pick = Some(info.manifest.id.clone());
                    }
                    ui.label(egui::RichText::new(&info.manifest.name).small());
                    ui.label(
                        egui::RichText::new(info.manifest.category.label())
                            .small()
                            .color(tok.text_dim),
                    );
                });
            });
        }
    });
    if let Some(id) = pick
        && let Err(e) = app.template_apply(&id, &[])
    {
        app.message = Some(e);
    }
}

/// The settings of the open template: one control per setting, Export and Save as template.
pub fn form(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(m) = app.doc.template().cloned() else {
        return;
    };
    crate::dialogshell::group_caption(ui, &format!("Template: {}", m.name));
    let mut change: Option<(String, ParamValue)> = None;
    for p in &m.params {
        let now = current_value(&app.doc, p);
        ui.horizontal(|ui| {
            ui.label(&p.label);
            match (p.kind, now) {
                (ParamKind::Text, Some(ParamValue::Text(t))) => {
                    let draft = app
                        .anim_templates
                        .drafts
                        .entry(p.id.clone())
                        .or_insert(t.clone());
                    let r = ui.add(egui::TextEdit::singleline(draft).desired_width(160.0));
                    let r = crate::theme::label_as(r, &p.label);
                    if r.lost_focus() {
                        let d = app.anim_templates.drafts.remove(&p.id).unwrap_or_default();
                        if d != t {
                            change = Some((p.id.clone(), ParamValue::Text(d)));
                        }
                    } else if !r.has_focus() && *draft != t {
                        *draft = t;
                    }
                }
                (ParamKind::Colour, Some(ParamValue::Colour(c))) => {
                    let mut c2 = c;
                    let picked = crate::colorui::colour_row(ui, &p.label, &mut c2);
                    if (picked.finished || picked.changed) && c2 != c {
                        change = Some((p.id.clone(), ParamValue::Colour(c2)));
                    }
                }
                (ParamKind::Number | ParamKind::Duration, Some(ParamValue::Number(x))) => {
                    let mut v = x;
                    let r = ui.add(crate::slider::Slider::new(&mut v, p.min..=p.max).text(""));
                    let r = crate::theme::label_as(r, &p.label);
                    if (r.drag_stopped() || (r.changed() && !r.dragged())) && (v - x).abs() > 1e-9 {
                        change = Some((p.id.clone(), ParamValue::Number(v)));
                    }
                }
                (ParamKind::Toggle, Some(ParamValue::Bool(b))) => {
                    let mut v = b;
                    let r = ui.checkbox(&mut v, "");
                    if crate::theme::label_as(r, &p.label).changed() {
                        change = Some((p.id.clone(), ParamValue::Bool(v)));
                    }
                }
                (ParamKind::Picture, _) => {
                    let r = ui.button("Choose picture...");
                    if crate::theme::named(r, &format!("Choose picture: {}", p.label)).clicked() {
                        app.anim_templates.picture_for = Some(p.id.clone());
                        app.ask_for_path(crate::app::FileAction::TemplatePicture);
                    }
                }
                _ => {
                    ui.label(egui::RichText::new("(not set)").small());
                }
            }
        });
    }
    ui.horizontal(|ui| {
        let r = ui.button("Export...");
        if crate::theme::named(r, "Export the animation")
            .on_hover_text("Render the animation to a video or pictures")
            .clicked()
        {
            app.render_queue.open = true;
        }
        let r = ui.button("Save as template...");
        if crate::theme::named(r, "Save as template")
            .on_hover_text("Keep this document with its settings in your templates")
            .clicked()
        {
            app.ask_for_path(crate::app::FileAction::SaveTemplate);
        }
    });
    if let Some((id, v)) = change
        && let Err(e) = app.template_set_param(&id, &v)
    {
        app.message = Some(e);
    }
}

#[cfg(test)]
#[path = "animtemplates_tests.rs"]
mod tests;
