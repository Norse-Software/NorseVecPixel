//! Memes: templates (built-in layouts and the person's own `.nvp` templates), making a meme
//! from one, captions that fit their boxes (`nvp_core::TextFit`), caption styles, Tab from one
//! caption box to the next, and the Meme window. A meme is an ordinary document: a picture
//! frame per picture and a fixed text frame per caption, plus the manifest
//! (`Document::meme`) that names them. Format: docs/MEMES.md.

use nvp_core::meme::{BoxRole, CaptionStyle, MemeBox, MemeManifest, MemeSlot, clean_id};
use nvp_core::{
    AddImageFrame, AddTextLayer, Command, Document, FrameData, ImageFrameData, LayerId, LayerKind,
    TextData, TextFit, TiledImage, Transform, VAlign,
};
use std::path::PathBuf;

use crate::app::Ui;

/// A built-in layout: rectangles as fractions of the canvas (x, y, width, height).
pub struct Layout {
    pub id: &'static str,
    pub name: &'static str,
    pub tags: &'static [&'static str],
    pub size: (u32, u32),
    pub style: &'static str,
    /// Colour of the page behind everything (bars, frames, gaps).
    pub background: [u8; 4],
    pub pictures: &'static [(&'static str, [f32; 4])],
    /// Caption boxes in Tab order: id, rectangle, placeholder.
    pub captions: &'static [(&'static str, [f32; 4], &'static str)],
}

/// Layouts that are always there (own layouts, no pictures; the template files of
/// `assets/memes` and the person's folder come on top of these).
pub const LAYOUTS: &[Layout] = &[
    Layout {
        id: "top-and-bottom",
        name: "Top and bottom",
        tags: &["classic"],
        size: (1200, 1200),
        style: "classic",
        background: [40, 40, 40, 255],
        pictures: &[("picture", [0.0, 0.0, 1.0, 1.0])],
        captions: &[
            ("top", [0.04, 0.02, 0.92, 0.2], "TOP TEXT"),
            ("bottom", [0.04, 0.78, 0.92, 0.2], "BOTTOM TEXT"),
        ],
    },
    Layout {
        id: "caption-bar",
        name: "Caption bar above",
        tags: &["bar"],
        size: (1200, 1500),
        style: "bar",
        background: [255, 255, 255, 255],
        pictures: &[("picture", [0.0, 0.2, 1.0, 0.8])],
        captions: &[("caption", [0.04, 0.02, 0.92, 0.16], "Write the setup here")],
    },
    Layout {
        id: "two-rows",
        name: "Two rows: picture and text",
        tags: &["panels", "bar"],
        size: (1200, 1200),
        style: "bar",
        background: [255, 255, 255, 255],
        pictures: &[
            ("upper-picture", [0.0, 0.0, 0.5, 0.5]),
            ("lower-picture", [0.0, 0.5, 0.5, 0.5]),
        ],
        captions: &[
            ("upper", [0.54, 0.04, 0.42, 0.42], "Not this"),
            ("lower", [0.54, 0.54, 0.42, 0.42], "This"),
        ],
    },
    Layout {
        id: "four-panels",
        name: "Four panels",
        tags: &["panels", "classic"],
        size: (1200, 1200),
        style: "classic",
        background: [255, 255, 255, 255],
        pictures: &[
            ("picture-1", [0.0, 0.0, 0.497, 0.497]),
            ("picture-2", [0.503, 0.0, 0.497, 0.497]),
            ("picture-3", [0.0, 0.503, 0.497, 0.497]),
            ("picture-4", [0.503, 0.503, 0.497, 0.497]),
        ],
        captions: &[
            ("panel-1", [0.02, 0.34, 0.457, 0.14], "ONE"),
            ("panel-2", [0.523, 0.34, 0.457, 0.14], "TWO"),
            ("panel-3", [0.02, 0.843, 0.457, 0.14], "THREE"),
            ("panel-4", [0.523, 0.843, 0.457, 0.14], "FOUR"),
        ],
    },
    Layout {
        id: "side-by-side",
        name: "Side by side",
        tags: &["panels", "classic"],
        size: (1600, 900),
        style: "classic",
        background: [255, 255, 255, 255],
        pictures: &[
            ("left-picture", [0.0, 0.0, 0.497, 1.0]),
            ("right-picture", [0.503, 0.0, 0.497, 1.0]),
        ],
        captions: &[
            ("left", [0.02, 0.78, 0.457, 0.2], "BEFORE"),
            ("right", [0.523, 0.78, 0.457, 0.2], "AFTER"),
        ],
    },
];

/// Templates shipped as files (generated into `assets/memes`, see `memetemplates`).
pub use crate::memetemplates::TEMPLATE_FILES;

/// Where a template comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Layout(usize),
    Shipped(usize),
    /// A shipped animated template (`memetemplates::ANIMATED_FILES`).
    Animated(usize),
    File(PathBuf),
}

/// One template in the gallery.
#[derive(Clone, Debug)]
pub struct TemplateInfo {
    pub manifest: MemeManifest,
    pub source: Source,
}

/// The Meme window's state (not saved).
#[derive(Default)]
pub struct State {
    pub open: bool,
    /// Text of the "Save as template" name field.
    pub template_name: String,
    /// Another folder for the person's templates (tests); under `cfg(test)` there is none
    /// unless this is set, so tests never touch the real one.
    pub dir_override: Option<PathBuf>,
    /// A caption being typed in the window: its box and the length of the history before the
    /// first letter (the letters typed until the field is left are one undo step).
    pub typing: Option<(String, usize)>,
    /// The animation part of the window (`memeanimui`).
    pub anim: crate::memeanimui::AnimUi,
    /// The "More" section starts open (set by tests to look inside it).
    pub more_open: bool,
}

/// The person's template folder.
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
    Some(base.join("norsevecpixel").join("meme-templates"))
}

/// The first family of `families` the library knows (generic names always count).
pub fn pick_family(lib: Option<&nvp_text::FontLibrary>, families: &[&str]) -> String {
    for f in families {
        if matches!(*f, "sans-serif" | "serif" | "monospace")
            || lib.is_some_and(|l| l.has_family(f))
        {
            return (*f).to_string();
        }
    }
    "sans-serif".into()
}

/// The picture of a caption frame (1 x 1 when there are no fonts yet; it is drawn again when
/// the caption is set).
pub fn caption_picture(
    lib: Option<&nvp_text::FontLibrary>,
    doc: Option<&Document>,
    id: Option<LayerId>,
    data: &TextData,
    frame: &FrameData,
) -> TiledImage {
    let shown = match (doc, id) {
        (Some(d), Some(id)) => d.rendered_text(id, data),
        _ => data.resolved(&Default::default()),
    };
    let Some(r) = lib.and_then(|l| nvp_text::render_in(l, &shown, Some(frame)).ok()) else {
        return TiledImage::new(1, 1);
    };
    let mut img = TiledImage::new(r.width.max(1), r.height.max(1));
    img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
    img
}

/// A caption's text and frame in `style`.
pub(crate) fn styled_caption(
    lib: Option<&nvp_text::FontLibrary>,
    style: &CaptionStyle,
    w: f32,
    h: f32,
) -> (TextData, FrameData) {
    let mut data = TextData {
        text: String::new(),
        ..TextData::default()
    };
    style.apply(&mut data, &pick_family(lib, style.families));
    let mut frame = FrameData::fixed(w, h);
    frame.v_align = VAlign::Centre;
    frame.fit = Some(style.fit());
    (data, frame)
}

/// Makes the document of a built-in layout, with its manifest.
pub fn build_layout(l: &Layout, lib: Option<&nvp_text::FontLibrary>) -> Document {
    let (w, h) = l.size;
    let mut doc = Document::new(w, h, 72.0);
    let rect = |r: [f32; 4]| {
        (
            (r[0] * w as f32).round(),
            (r[1] * h as f32).round(),
            (r[2] * w as f32).round().max(8.0),
            (r[3] * h as f32).round().max(8.0),
        )
    };
    if let Ok(bg) = doc.add_layer(None, "Background", LayerKind::Pixel)
        && let Some(p) = doc.pixels_mut(bg)
    {
        p.fill_rect(0, 0, w, h, l.background);
    }
    let mut slots = Vec::new();
    for (id, r) in l.pictures {
        let (x, y, fw, fh) = rect(*r);
        let data = ImageFrameData::empty(fw, fh);
        let pixels = nvp_raster::render_image_frame(&data);
        let mut c = AddImageFrame::new("Picture", None, data, pixels, Transform::translate(x, y));
        if c.apply(&mut doc).is_ok()
            && let Some(layer) = c.id()
        {
            slots.push(MemeSlot {
                id: (*id).into(),
                layer,
            });
        }
    }
    let style = CaptionStyle::by_id(l.style).unwrap_or(&CaptionStyle::ALL[0]);
    let mut boxes = Vec::new();
    for (order, (id, r, placeholder)) in l.captions.iter().enumerate() {
        let (x, y, fw, fh) = rect(*r);
        let (data, frame) = styled_caption(lib, style, fw, fh);
        let pad = nvp_text::padding(&data) as f32;
        let img = caption_picture(lib, None, None, &data, &frame);
        let mut c = AddTextLayer::new(format!("Caption {}", order + 1), None, data, img)
            .frame(frame)
            .at(Transform::translate(x - pad, y - pad));
        if c.apply(&mut doc).is_ok()
            && let Some(layer) = c.id()
        {
            boxes.push(MemeBox {
                id: (*id).into(),
                layer,
                role: BoxRole::Caption,
                order: order as u32,
                placeholder: (*placeholder).into(),
            });
        }
    }
    let mut m = MemeManifest {
        id: l.id.into(),
        name: l.name.into(),
        tags: l.tags.iter().map(|t| (*t).to_string()).collect(),
        size: l.size,
        style: l.style.into(),
        boxes,
        slots,
    };
    m.sanitize();
    doc.set_meme(Some(m));
    doc
}

/// The manifest a document would get as a template: its fixed text frames become caption boxes
/// in reading order (top to bottom, then left to right), its picture frames slots.
pub fn manifest_of(doc: &Document, name: &str) -> Option<MemeManifest> {
    let centre = |id: LayerId| {
        doc.canvas_bounds(id)
            .map_or((0.0, 0.0), |b| ((b.x0 + b.x1) * 0.5, (b.y0 + b.y1) * 0.5))
    };
    let old = doc.meme();
    let mut texts: Vec<LayerId> = doc
        .walk()
        .into_iter()
        .filter(|&id| doc.text(id).is_some() && doc.frame(id).is_some_and(|f| !f.auto_size))
        .collect();
    texts.sort_by(|a, b| {
        let (pa, pb) = (centre(*a), centre(*b));
        (pa.1.round() as i64, pa.0.round() as i64).cmp(&(pb.1.round() as i64, pb.0.round() as i64))
    });
    let mut pics: Vec<LayerId> = doc
        .walk()
        .into_iter()
        .filter(|&id| doc.imageframe(id).is_some())
        .collect();
    pics.sort_by(|a, b| {
        let (pa, pb) = (centre(*a), centre(*b));
        (pa.1.round() as i64, pa.0.round() as i64).cmp(&(pb.1.round() as i64, pb.0.round() as i64))
    });
    let boxes = texts
        .iter()
        .enumerate()
        .map(|(i, &layer)| {
            let known = old.and_then(|m| m.boxes.iter().find(|b| b.layer == layer));
            MemeBox {
                id: known.map_or_else(|| format!("caption-{}", i + 1), |b| b.id.clone()),
                layer,
                role: known.map_or(BoxRole::Caption, |b| b.role),
                order: i as u32,
                placeholder: known.map_or_else(
                    || {
                        let t = doc.text(layer).map(|t| t.text.clone()).unwrap_or_default();
                        if t.trim().is_empty() {
                            format!("Caption {}", i + 1)
                        } else {
                            t
                        }
                    },
                    |b| b.placeholder.clone(),
                ),
            }
        })
        .collect();
    let slots = pics
        .iter()
        .enumerate()
        .map(|(i, &layer)| MemeSlot {
            id: old
                .and_then(|m| m.slots.iter().find(|s| s.layer == layer))
                .map_or_else(|| format!("picture-{}", i + 1), |s| s.id.clone()),
            layer,
        })
        .collect();
    let mut m = MemeManifest {
        id: clean_id(name),
        name: name.to_string(),
        tags: old.map(|m| m.tags.clone()).unwrap_or_default(),
        size: doc.canvas_size(),
        style: old.map_or_else(|| "classic".into(), |m| m.style.clone()),
        boxes,
        slots,
    };
    m.sanitize().then_some(m)
}

impl Ui {
    /// Every template: the built-in layouts, the shipped template files, then the person's.
    pub fn meme_templates(&self) -> Vec<TemplateInfo> {
        let mut out: Vec<TemplateInfo> = Vec::new();
        for (i, l) in LAYOUTS.iter().enumerate() {
            let doc = build_layout(l, None);
            if let Some(m) = doc.meme() {
                out.push(TemplateInfo {
                    manifest: m.clone(),
                    source: Source::Layout(i),
                });
            }
        }
        for (i, (_, bytes)) in TEMPLATE_FILES.iter().enumerate() {
            if let Ok(t) = nvp_io::memetemplate::load_template_bytes(bytes) {
                out.push(TemplateInfo {
                    manifest: t.manifest,
                    source: Source::Shipped(i),
                });
            }
        }
        for (i, (_, bytes)) in crate::memetemplates::ANIMATED_FILES.iter().enumerate() {
            if let Ok(t) = nvp_io::memetemplate::load_template_bytes(bytes) {
                out.push(TemplateInfo {
                    manifest: t.manifest,
                    source: Source::Animated(i),
                });
            }
        }
        if let Some(dir) = user_dir(&self.meme) {
            for (path, manifest) in nvp_io::memetemplate::list_templates(&dir) {
                out.push(TemplateInfo {
                    manifest,
                    source: Source::File(path),
                });
            }
        }
        // A later template with the same id is not shown twice.
        let mut seen: Vec<String> = Vec::new();
        out.retain(|t| {
            if seen.contains(&t.manifest.id) {
                false
            } else {
                seen.push(t.manifest.id.clone());
                true
            }
        });
        // Two different templates must not read the same in the gallery: a later one with a
        // name already shown gets its size (and a number when even that is taken).
        let mut names: Vec<String> = Vec::new();
        for t in &mut out {
            let mut name = t.manifest.name.clone();
            if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                let (w, h) = t.manifest.size;
                name = format!("{} ({w} x {h})", t.manifest.name);
                let mut n = 2;
                while names.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                    name = format!("{} ({w} x {h}, {n})", t.manifest.name);
                    n += 1;
                }
                t.manifest.name = name.clone();
            }
            names.push(name);
        }
        out
    }

    /// The document of a template (its captions drawn with the fonts there are).
    pub fn meme_template_document(&self, id: &str) -> Result<Document, String> {
        let t = self
            .meme_templates()
            .into_iter()
            .find(|t| t.manifest.id == id || t.manifest.name.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("there is no meme template '{id}'"))?;
        let lib = self.fonts.get();
        match t.source {
            Source::Layout(i) => Ok(build_layout(&LAYOUTS[i], lib)),
            Source::Shipped(i) => nvp_io::memetemplate::load_template_bytes(TEMPLATE_FILES[i].1)
                .map(|t| t.doc)
                .map_err(|e| e.to_string()),
            Source::Animated(i) => {
                nvp_io::memetemplate::load_template_bytes(crate::memetemplates::ANIMATED_FILES[i].1)
                    .map(|t| t.doc)
                    .map_err(|e| e.to_string())
            }
            Source::File(p) => nvp_io::memetemplate::load_template(&p)
                .map(|t| t.doc)
                .map_err(|e| e.to_string()),
        }
    }

    /// Makes a new meme from template `id` in a new tab and starts typing in its first caption
    /// box. Returns the document's caption box ids.
    pub fn meme_new(&mut self, id: &str) -> Result<Vec<String>, String> {
        let doc = self.meme_template_document(id)?;
        self.finish_text(true);
        self.create_document(doc);
        self.redraw_captions();
        let boxes = self.doc.meme_boxes();
        self.meme.open = true;
        self.message = Some(
            "New meme: type the captions (Tab goes to the next box); drop a picture to fill it"
                .into(),
        );
        if let Some(first) = boxes.first() {
            self.meme_edit_box(first.layer);
        }
        Ok(boxes.into_iter().map(|b| b.id).collect())
    }

    /// Draws every caption box again (its picture may have been made without fonts); not an
    /// undo step (the document is new).
    fn redraw_captions(&mut self) {
        let Some(lib) = self.fonts.get() else {
            return;
        };
        for b in self.doc.meme_boxes() {
            let (Some((frame, data)), Some(t)) = (
                self.doc.text_part(b.layer),
                self.doc.layer(b.layer).map(|l| l.transform),
            ) else {
                continue;
            };
            let img = caption_picture(Some(lib), Some(&self.doc), Some(b.layer), &data, &frame);
            let mut c = nvp_core::SetText::edit(b.layer, data, img, t);
            let _ = c.apply(&mut self.doc);
        }
        self.saved_revision = self.doc.revision();
    }

    /// Starts editing the caption box on layer `id` with all of its text selected.
    pub(crate) fn meme_edit_box(&mut self, id: LayerId) {
        self.begin_text(Some(id), (0.0, 0.0));
        if self.text_session.as_ref().is_some_and(|s| s.layer == id) {
            self.text_edit(crate::textui::EditOp::SelectAll);
            self.selected = Some(id);
        }
    }

    /// Tab (or Shift+Tab with `back`) while a caption box of a meme is edited: goes to the
    /// next (previous) box. Returns false when the text being edited is no caption box.
    pub(crate) fn meme_tab(&mut self, back: bool) -> bool {
        let Some(cur) = self.text_session.as_ref().map(|s| s.layer) else {
            return false;
        };
        let boxes = self.doc.meme_boxes();
        let Some(i) = boxes.iter().position(|b| b.layer == cur) else {
            return false;
        };
        let n = boxes.len();
        let next = if back { (i + n - 1) % n } else { (i + 1) % n };
        self.finish_text(true);
        self.meme_edit_box(boxes[next].layer);
        true
    }

    /// The caption box `id` of the open meme (its id in the manifest, or a layer id).
    pub(crate) fn meme_box(&self, id: &str) -> Result<MemeBox, String> {
        let boxes = self.doc.meme_boxes();
        if boxes.is_empty() {
            return Err("the open document is no meme (it has no caption boxes)".into());
        }
        boxes
            .iter()
            .find(|b| b.id == id)
            .or_else(|| {
                id.parse::<u32>()
                    .ok()
                    .and_then(|n| boxes.iter().find(|b| b.layer.0 == n))
            })
            .cloned()
            .ok_or_else(|| {
                let ids: Vec<&str> = boxes.iter().map(|b| b.id.as_str()).collect();
                format!("no caption box '{id}': the boxes are {}", ids.join(", "))
            })
    }

    /// Sets the words of caption box `id` (one undo step). The look is kept.
    pub fn meme_set_caption(&mut self, id: &str, text: &str) -> Result<LayerId, String> {
        let b = self.meme_box(id)?;
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let (_, mut data) = self
            .doc
            .text_part(b.layer)
            .ok_or("the caption box is gone")?;
        let text: String = text
            .replace("\r\n", "\n")
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .take(nvp_core::MAX_TEXT_CHARS)
            .collect();
        data.replace_range(0..data.text.len(), &text);
        data.sanitize();
        self.apply_text_data(b.layer, data, "Edit caption");
        Ok(b.layer)
    }

    /// Puts caption style `style` on caption boxes `boxes` (all when empty) as one undo step.
    /// Returns how many boxes changed.
    pub fn meme_set_style(&mut self, style: &str, boxes: &[String]) -> Result<usize, String> {
        let st = CaptionStyle::by_id(style).ok_or_else(|| {
            let ids: Vec<&str> = CaptionStyle::ALL.iter().map(|s| s.id).collect();
            format!(
                "no caption style '{style}': the styles are {}",
                ids.join(", ")
            )
        })?;
        let mut chosen = Vec::new();
        if boxes.is_empty() {
            chosen = self.doc.meme_boxes();
            if chosen.is_empty() {
                return Err("the open document is no meme (it has no caption boxes)".into());
            }
        } else {
            for id in boxes {
                chosen.push(self.meme_box(id)?);
            }
        }
        self.finish_text(true);
        let family = pick_family(self.fonts.get(), st.families);
        let before = self.history.len();
        let mut changed = 0;
        for b in &chosen {
            let Some((mut frame, mut data)) = self.doc.text_part(b.layer) else {
                continue;
            };
            st.apply(&mut data, &family);
            frame.fit = Some(st.fit());
            frame.v_align = VAlign::Centre;
            frame.auto_size = false;
            if self.reframe_text(b.layer, frame, data).is_ok() {
                changed += 1;
            }
        }
        self.fold_steps(before, "Caption style");
        if let Some(m) = self.doc.meme().cloned() {
            let mut m = m;
            if boxes.is_empty() {
                m.style = st.id.into();
            }
            self.doc.set_meme(Some(m));
        }
        Ok(changed)
    }

    /// Sets (or with `None` removes) the fit of text layer `id`, which must have a fixed frame;
    /// with a fit whose outline follows the size, the stored outline is made as wide as at the
    /// largest size so the picture always has room for it. One undo step.
    pub fn meme_fit(&mut self, id: LayerId, fit: Option<TextFit>) -> Result<(), String> {
        let (mut frame, mut data) = self.doc.text_part(id).ok_or("that is no text layer")?;
        if frame.auto_size {
            return Err(
                "the text grows with its words (no fixed frame): give it a fixed frame first \
                 (text_frame_set with width and height)"
                    .into(),
            );
        }
        if self.doc.chain_of(id).len() > 1 {
            return Err("linked frames cannot fit their text: unlink them first".into());
        }
        let fit = fit.map(TextFit::tamed);
        if let (Some(f), Some(o)) = (fit, data.outline.as_mut())
            && let Some(r) = f.outline_ratio
        {
            o.width = (r * f.max_size).max(o.width.min(r * f.max_size)).max(0.5);
        }
        frame.fit = fit;
        self.reframe_text(id, frame, data)
    }

    /// Puts a picture into slot `slot` (the first empty one, else the first, with `None`).
    pub fn meme_fill_slot(
        &mut self,
        slot: Option<&str>,
        img: nvp_io::Rgba8Image,
    ) -> Result<LayerId, String> {
        let slots = self.doc.meme_slots();
        let s = match slot {
            Some(id) => slots
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| format!("no picture slot '{id}'"))?,
            None => slots
                .iter()
                .find(|s| {
                    self.doc
                        .imageframe(s.layer)
                        .is_some_and(|f| f.picture.is_none())
                })
                .or(slots.first())
                .cloned()
                .ok_or("the open document has no picture slot")?,
        };
        self.fill_image_frame(s.layer, img);
        Ok(s.layer)
    }

    /// An empty picture slot of the open meme, for a picture that is dropped or placed.
    pub(crate) fn meme_empty_slot(&self) -> Option<LayerId> {
        self.doc
            .meme_slots()
            .into_iter()
            .find(|s| {
                self.doc
                    .imageframe(s.layer)
                    .is_some_and(|f| f.picture.is_none())
            })
            .map(|s| s.layer)
    }

    /// Saves the open document as a template named `name` in the person's template folder.
    pub fn meme_save_template(&mut self, name: &str) -> Result<PathBuf, String> {
        let name = nvp_core::meme::clean_text(name, nvp_core::meme::MAX_MEME_NAME);
        if clean_id(&name).is_empty() {
            return Err("give the template a name with letters or digits".into());
        }
        self.finish_text(true);
        let m = manifest_of(&self.doc, &name)
            .ok_or("the document has no fixed text frame and no picture frame to make boxes of")?;
        let dir = user_dir(&self.meme).ok_or("there is no folder for templates")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.{}", m.id, nvp_io::memetemplate::EXTENSION));
        nvp_io::memetemplate::save_template(&path, &self.doc, &m).map_err(|e| e.to_string())?;
        self.doc.set_meme(Some(m));
        Ok(path)
    }
}

/// Greyed placeholders over empty caption boxes.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: crate::canvas::Xf) {
    let Some(m) = app.doc.meme() else {
        return;
    };
    let editing = app.text_session.as_ref().map(|s| s.layer);
    for b in &m.boxes {
        if editing == Some(b.layer) || b.placeholder.is_empty() {
            continue;
        }
        let (Some(data), Some(bounds)) = (app.doc.text(b.layer), app.doc.frame(b.layer)) else {
            continue;
        };
        if !data.text.trim().is_empty() {
            continue;
        }
        let Some(layer) = app.doc.layer(b.layer) else {
            continue;
        };
        let pad = nvp_text::padding(data) as f32;
        let t = layer.transform;
        let (cx, cy) = t.apply((pad + bounds.width * 0.5, pad + bounds.height * 0.5));
        let size = (bounds.height * 0.3).min(48.0) * xf.zoom;
        if size < 4.0 {
            continue;
        }
        painter.text(
            xf.to_screen(cx, cy),
            egui::Align2::CENTER_CENTER,
            &b.placeholder,
            egui::FontId::proportional(size),
            egui::Color32::from_rgba_unmultiplied(160, 160, 160, 170),
        );
    }
}

/// Height the Meme window keeps for its title row, margins and the window edge around its
/// scrolling body.
const BODY_RESERVE: f32 = 150.0;

/// The Meme window: templates, captions, styles, picture and template saving.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.meme.open {
        return;
    }
    let mut open = true;
    let mut pick: Option<String> = None;
    let mut captions: Vec<(String, String)> = Vec::new();
    let mut style: Option<&'static str> = None;
    let mut choose_picture = false;
    let mut save = false;
    let mut edit: Option<LayerId> = None;
    let mut typing_done = false;
    let mut use_clip = false;
    let mut add_captions = false;
    let mut export = false;
    let mut copy = false;
    let window = egui::Window::new("Meme").default_width(320.0);
    crate::dialogshell::tool(ctx, egui::Id::new("meme-window"), window).show(ctx, |ui| {
        if crate::dialogshell::title_row(ui, "Meme", Some("Captions fit their boxes"), true) {
            open = false;
        }
        // The body scrolls when it is taller than the window has room for (an animated meme
        // with More open is taller than a 720 pt high window).
        let room = (ctx.content_rect().height() - BODY_RESERVE).max(160.0);
        egui::ScrollArea::vertical()
            .id_salt("meme-body")
            .max_height(room)
            .show(ui, |ui| {
                let boxes = app.doc.meme_boxes();
                let waiting = app.meme_frames_waiting();
                if waiting {
                    crate::dialogshell::group_caption(ui, "Animated picture");
                    let n = crate::memegif::frame_layers(&app.doc).len();
                    ui.label(format!(
                        "This picture has {n} frames, one layer each. Use it as an animation so \
                 the captions stay on every frame."
                    ));
                    let r = ui
                        .button("Use as animation")
                        .on_hover_text("Play the frame layers on the timeline at their own delays");
                    let r = crate::theme::named(r, "Use the frame layers as an animation");
                    use_clip = r.clicked();
                }
                // The layouts are the start of the flow: open until a meme is under way.
                egui::CollapsingHeader::new("Layouts")
                    .id_salt("meme-layouts")
                    .default_open(boxes.is_empty())
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for t in app.meme_templates() {
                                let r = ui
                                    .button(&t.manifest.name)
                                    .on_hover_text("Make a new meme with this layout");
                                let r = crate::theme::named(
                                    r,
                                    &format!("New meme: {}", t.manifest.name),
                                );
                                if r.clicked() {
                                    pick = Some(t.manifest.id.clone());
                                }
                            }
                        });
                    });
                if boxes.is_empty() {
                    ui.label("Pick a layout to start. Tab moves from one caption to the next.");
                    if app.has_document {
                        let r = ui
                            .button("Add captions to this picture")
                            .on_hover_text("A top and a bottom caption above all layers");
                        let r = crate::theme::named(r, "Add captions to the open document");
                        add_captions = r.clicked();
                    }
                } else {
                    crate::dialogshell::group_caption(ui, "Captions");
                    let mut field_ids: Vec<egui::Id> = Vec::new();
                    let mut tab_from: Option<(usize, bool)> = None;
                    for (index, b) in boxes.iter().enumerate() {
                        let mut text = app
                            .doc
                            .text(b.layer)
                            .map(|t| t.text.clone())
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut text)
                                    .hint_text(&b.placeholder)
                                    .desired_width(220.0),
                            );
                            let r = crate::theme::label_as(r, &format!("Caption {}", b.id));
                            field_ids.push(r.id);
                            if r.has_focus() {
                                // Tab goes to the next caption, not to the Edit button between them.
                                ui.memory_mut(|m| {
                                    m.set_focus_lock_filter(
                                        r.id,
                                        egui::EventFilter {
                                            tab: true,
                                            horizontal_arrows: false,
                                            vertical_arrows: false,
                                            escape: false,
                                        },
                                    );
                                });
                                let (tab, back) = ui
                                    .input(|i| (i.key_pressed(egui::Key::Tab), i.modifiers.shift));
                                if tab {
                                    tab_from = Some((index, back));
                                }
                            }
                            if r.changed() {
                                captions.push((b.id.clone(), text.clone()));
                            }
                            if r.lost_focus() {
                                typing_done = true;
                            }
                            let e = ui.button("Edit").on_hover_text("Type on the canvas");
                            let e = crate::theme::named(
                                e,
                                &format!("Edit caption {} on the canvas", b.id),
                            );
                            if e.clicked() {
                                edit = Some(b.layer);
                            }
                        });
                    }
                    if let Some((from, back)) = tab_from
                        && !field_ids.is_empty()
                    {
                        let n = field_ids.len();
                        let to = if back {
                            (from + n - 1) % n
                        } else {
                            (from + 1) % n
                        };
                        ui.memory_mut(|m| m.request_focus(field_ids[to]));
                    }
                }
                if !app.doc.meme_slots().is_empty() {
                    crate::dialogshell::group_caption(ui, "Picture");
                    let r = ui
                        .button("Choose picture...")
                        .on_hover_text("Or drop a picture on the window");
                    let r = crate::theme::named(r, "Choose picture for the meme");
                    choose_picture = r.clicked();
                }
                let has_boxes = !app.doc.meme_boxes().is_empty();
                if has_boxes || !app.doc.anim().is_empty() {
                    crate::dialogshell::group_caption(ui, "Export");
                    if app.doc.anim().is_empty() {
                        ui.horizontal(|ui| {
                            let r = ui.button("Export...").on_hover_text(
                                "Save the meme as a picture (share targets are in the window)",
                            );
                            let r = crate::theme::named(r, "Export the meme");
                            export = r.clicked();
                            let c = ui
                                .button("Copy meme")
                                .on_hover_text("Put the whole picture on the clipboard");
                            let c = crate::theme::named(c, "Copy the meme to the clipboard");
                            copy = c.clicked();
                        });
                    } else {
                        crate::memeanimui::section(ui, app, crate::memeanimui::Part::Export);
                    }
                }
                egui::CollapsingHeader::new("More")
                    .id_salt("meme-more")
                    .default_open(app.meme.more_open)
                    .show(ui, |ui| {
                        if has_boxes {
                            crate::dialogshell::group_caption(ui, "Style");
                            ui.horizontal_wrapped(|ui| {
                                for s in &CaptionStyle::ALL {
                                    let r =
                                        ui.button(s.name).on_hover_text("Restyle every caption");
                                    let r = crate::theme::named(
                                        r,
                                        &format!("Caption style {}", s.name),
                                    );
                                    if r.clicked() {
                                        style = Some(s.id);
                                    }
                                }
                            });
                        }
                        if has_boxes || !app.doc.anim().is_empty() {
                            crate::memeanimui::section(ui, app, crate::memeanimui::Part::Animate);
                        }
                        crate::dialogshell::group_caption(ui, "Template");
                        ui.horizontal(|ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut app.meme.template_name)
                                    .hint_text("Template name")
                                    .desired_width(180.0),
                            );
                            let _ = crate::theme::label_as(r, "Template name");
                            let s = ui
                                .add_enabled(
                                    !app.meme.template_name.trim().is_empty(),
                                    egui::Button::new("Save as template"),
                                )
                                .on_hover_text(
                                    "Text frames become caption boxes, picture frames slots",
                                );
                            let s = crate::theme::named(s, "Save as template");
                            save = s.clicked();
                        });
                    });
            });
    });
    if let Some(id) = pick
        && let Err(e) = app.meme_new(&id)
    {
        app.message = Some(e);
    }
    if use_clip {
        app.message = Some(match app.meme_use_as_animation() {
            Ok(c) => format!(
                "{} frames on the timeline, {:.1} s at {:.0} frames per second. Add captions below.",
                c.frames, c.seconds, c.fps
            ),
            Err(e) => e,
        });
    }
    if add_captions {
        app.message = Some(match app.meme_add_captions(&[], "classic") {
            Ok(_) => "Captions added: type the words below".to_string(),
            Err(e) => e,
        });
    }
    if export {
        app.ask_for_path(crate::app::FileAction::Export);
    }
    if copy {
        app.copy_meme_notice();
    }
    // A caption typed in the window: changes while typing are put together into one step.
    for (id, text) in captions {
        let start = match &app.meme.typing {
            Some((b, start)) if *b == id && app.history.len() >= *start => *start,
            _ => app.history.len(),
        };
        let _ = app.meme_set_caption(&id, &text);
        app.fold_steps(start, "Edit caption");
        app.meme.typing = Some((id, start));
    }
    if typing_done {
        app.meme.typing = None;
    }
    if let Some(s) = style {
        match app.meme_set_style(s, &[]) {
            Ok(n) => app.message = Some(format!("Caption style set on {n} box(es)")),
            Err(e) => app.message = Some(e),
        }
    }
    if choose_picture {
        let slot = app
            .meme_empty_slot()
            .or_else(|| app.doc.meme_slots().first().map(|s| s.layer));
        app.selected = slot;
        app.ask_for_path(crate::app::FileAction::Place);
    }
    if save {
        let name = app.meme.template_name.clone();
        match app.meme_save_template(&name) {
            Ok(p) => app.message = Some(format!("Saved the template to {}", p.display())),
            Err(e) => app.message = Some(e),
        }
    }
    if let Some(id) = edit {
        app.meme_edit_box(id);
    }
    if !open {
        app.meme.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui() -> Ui {
        let ui = Ui::new();
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        let _ = ui.fonts.set(lib);
        ui
    }

    #[test]
    fn every_layout_builds_a_usable_template() {
        for l in LAYOUTS {
            let doc = build_layout(l, None);
            let m = doc.meme().unwrap();
            assert_eq!(m.id, l.id);
            assert_eq!(doc.meme_boxes().len(), l.captions.len(), "{}", l.id);
            assert_eq!(doc.meme_slots().len(), l.pictures.len(), "{}", l.id);
            for b in doc.meme_boxes() {
                let f = doc.frame(b.layer).unwrap();
                assert!(!f.auto_size && f.fit.is_some());
            }
            // The manifest survives a save as a template.
            let bytes = nvp_io::memetemplate::template_bytes(&doc, m).unwrap();
            let t = nvp_io::memetemplate::load_template_bytes(&bytes).unwrap();
            assert_eq!(&t.manifest, m);
        }
        // New Document's Meme tiles name real layouts.
        let cat = crate::newdoc::CATEGORIES
            .iter()
            .find(|c| c.name == crate::newdoc::MEME_CATEGORY)
            .unwrap();
        for p in cat.presets {
            let l = LAYOUTS.iter().find(|l| l.name == p.name).unwrap();
            assert_eq!((p.width as u32, p.height as u32), l.size);
        }
    }

    #[test]
    fn tab_walks_the_caption_boxes_and_typing_fits_the_text() {
        let mut ui = ui();
        let ids = ui.meme_new("four-panels").unwrap();
        assert_eq!(ids.len(), 4);
        let boxes = ui.doc.meme_boxes();
        // The first box is being typed in.
        assert_eq!(
            ui.text_session.as_ref().map(|s| s.layer),
            Some(boxes[0].layer)
        );
        ui.text_edit(crate::textui::EditOp::Insert("FIRST".into()));
        assert!(ui.meme_tab(false));
        assert_eq!(
            ui.text_session.as_ref().map(|s| s.layer),
            Some(boxes[1].layer)
        );
        ui.text_edit(crate::textui::EditOp::Insert("SECOND".into()));
        assert!(ui.meme_tab(true));
        assert_eq!(
            ui.text_session.as_ref().map(|s| s.layer),
            Some(boxes[0].layer)
        );
        // Shift+Tab from the first goes round to the last.
        assert!(ui.meme_tab(true));
        assert_eq!(
            ui.text_session.as_ref().map(|s| s.layer),
            Some(boxes[3].layer)
        );
        ui.finish_text(true);
        assert_eq!(ui.doc.text(boxes[0].layer).unwrap().text, "FIRST");
        assert_eq!(ui.doc.text(boxes[1].layer).unwrap().text, "SECOND");
        // Text that is no caption box keeps Tab for itself.
        assert!(!ui.meme_tab(false));
    }

    #[test]
    fn a_placed_picture_fills_the_empty_slots_in_order() {
        let mut ui = ui();
        ui.meme_new("two-rows").unwrap();
        ui.finish_text(true);
        let slots = ui.doc.meme_slots();
        let img = || nvp_io::Rgba8Image {
            width: 4,
            height: 4,
            data: vec![200; 64],
            source_profile: None,
        };
        ui.selected = None;
        ui.place_image("a".into(), img());
        assert!(ui.doc.imageframe(slots[0].layer).unwrap().picture.is_some());
        assert!(ui.doc.imageframe(slots[1].layer).unwrap().picture.is_none());
        ui.selected = None;
        ui.place_image("b".into(), img());
        assert!(ui.doc.imageframe(slots[1].layer).unwrap().picture.is_some());
        // Both filled: the next picture is an ordinary layer.
        let layers = ui.doc.walk().len();
        ui.selected = None;
        ui.place_image("c".into(), img());
        assert_eq!(ui.doc.walk().len(), layers + 1);
    }

    #[test]
    fn styles_are_one_undo_step() {
        let mut ui = ui();
        ui.meme_new("top-and-bottom").unwrap();
        ui.finish_text(true);
        let steps = ui.history.len();
        assert_eq!(ui.meme_set_style("subtitle", &[]).unwrap(), 2);
        assert_eq!(ui.history.len(), steps + 1);
        let top = ui.doc.meme_boxes()[0].layer;
        assert!(ui.doc.text(top).unwrap().bold);
        assert_eq!(ui.doc.meme().unwrap().style, "subtitle");
        ui.undo();
        assert!(!ui.doc.text(top).unwrap().bold);
        assert!(ui.meme_set_style("nope", &[]).is_err());
    }

    #[test]
    fn a_document_saved_as_a_template_comes_back_in_the_list() {
        let mut ui = ui();
        let dir = std::env::temp_dir().join(format!("nvp-meme-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ui.meme.dir_override = Some(dir.clone());
        ui.meme_new("side-by-side").unwrap();
        ui.finish_text(true);
        let p = ui.meme_save_template("Left and right").unwrap();
        assert!(p.ends_with("left-and-right.nvp"));
        let all = ui.meme_templates();
        assert!(all.iter().any(|t| t.manifest.id == "left-and-right"));
        let doc = ui.meme_template_document("left-and-right").unwrap();
        assert_eq!(doc.meme_boxes().len(), 2);
        assert!(ui.meme_save_template("!!!").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_two_templates_in_the_gallery_read_the_same() {
        let ui = ui();
        let all = ui.meme_templates();
        let mut names: Vec<String> = all.iter().map(|t| t.manifest.name.to_lowercase()).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n, "duplicate names in the gallery");
        // Every template can still be opened by its name.
        for t in &all {
            assert!(
                ui.meme_template_document(&t.manifest.name).is_ok(),
                "{}",
                t.manifest.name
            );
        }
    }
}
