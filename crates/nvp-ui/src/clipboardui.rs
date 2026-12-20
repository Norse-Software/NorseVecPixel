//! Copy, cut and paste of layers, between layers, documents (tabs) and even other windows of
//! the program. The layers travel in memory (`Ui::layer_clip`) and, for another running copy of
//! the program, in a file (`~/.cache/norsevecpixel/clipboard.nvp`). The system clipboard gets a
//! marker text so that Ctrl+V reaches the program (egui only reports a paste when the clipboard
//! holds text). Pictures to and from other programs: see `sysclip.rs`, which replaces the marker
//! text by the picture when a clipboard tool exists.

use std::path::PathBuf;

use nvp_core::{Clip, Document, LayerId, PasteLayers, TiledImage};

use crate::app::Ui;

/// What the system clipboard holds after a layer copy; followed by a number that tells copies
/// apart.
pub const MARKER: &str = "Norse Vecpixel layers #";

pub(crate) fn clip_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("norsevecpixel").join("clipboard.nvp"))
}

impl Ui {
    /// The layers a copy would take: the selected ones.
    fn layers_to_copy(&mut self) -> Vec<LayerId> {
        self.selection()
    }

    /// Copies the selected layers (or, with a selection on a pixel layer, the pixels inside it).
    pub fn copy_layers(&mut self, cut: bool) {
        if !self.has_document {
            return;
        }
        let mut svg = None;
        let (clip, picture) = match self.selection_clip() {
            Some(c) => c,
            None => {
                let ids = self.layers_to_copy();
                if ids.is_empty() {
                    self.message = Some("Select a layer to copy".into());
                    return;
                }
                // Vector layers go out as SVG (one type per copy), everything else as a picture.
                if self.clip_backend.available() && self.settings.clipboard_vector {
                    svg = crate::sysclip::svg_of_layers(&self.doc, &ids, self.fonts.get());
                }
                let picture = if self.clip_backend.available() && svg.is_none() {
                    crate::sysclip::picture_of_layers(&self.doc, &ids)
                } else {
                    None
                };
                (self.doc.clip_layers(&ids), picture)
            }
        };
        if clip.is_empty() {
            return;
        }
        let n = clip.top_level();
        self.clip_serial += 1;
        let token = format!("{}{}-{}", MARKER, std::process::id(), self.clip_serial);
        self.layer_clip = Some((token.clone(), clip.clone()));
        self.clip_epoch = self.epoch;
        self.clip_pastes = 0;
        // A clipboard holds one kind of data: the picture for other programs when it can be
        // offered, else the marker text that lets another window of this program paste.
        self.clip_image_hash = None;
        let offered_svg = self.offer_svg(svg.clone());
        let offered = offered_svg || {
            // SVG refused by the tool: fall back to the picture of the layers.
            let ids = self.selection();
            let picture = match (picture, svg.is_some()) {
                (None, true) => crate::sysclip::picture_of_layers(&self.doc, &ids),
                (p, _) => p,
            };
            self.offer_picture(picture)
        };
        if !offered && let Some(ctx) = &self.egui_ctx {
            ctx.copy_text(token);
        }
        self.write_clip_file(&clip);
        if cut {
            if self.selection_clip_made {
                // The pixels inside the selection go.
                self.selection_clip_made = false;
                if let Some(sel) = self.doc.selection().cloned() {
                    self.fill_region(Some(sel), true, "Cut");
                }
            } else {
                self.delete_selected_layer();
            }
        }
        self.selection_clip_made = false;
        self.message = Some(format!(
            "{} {n} layer{}{}",
            if cut { "Cut" } else { "Copied" },
            if n == 1 { "" } else { "s" },
            if offered_svg {
                " (as SVG for other programs)"
            } else {
                ""
            }
        ));
    }

    /// Copies `ids` into the program's own layer clipboard only: no system clipboard and no
    /// file for other windows (the agent API uses this). Returns how many top-level layers
    /// were taken.
    pub fn copy_layers_in_memory(&mut self, ids: &[LayerId]) -> usize {
        let clip = self.doc.clip_layers(ids);
        if clip.is_empty() {
            return 0;
        }
        let n = clip.top_level();
        self.clip_serial += 1;
        let token = format!("{}{}-{}", MARKER, std::process::id(), self.clip_serial);
        self.layer_clip = Some((token, clip));
        self.clip_epoch = self.epoch;
        self.clip_pastes = 0;
        n
    }

    /// Pastes what `copy_layers_in_memory` (or a copy in this window) took, never reading the
    /// shared file. Returns false when nothing was copied.
    pub fn paste_layers_from_memory(&mut self) -> bool {
        let Some((_, clip)) = &self.layer_clip else {
            return false;
        };
        let clip = clip.clone();
        self.paste_clip(clip);
        true
    }

    /// With a pixel selection on a pixel layer: that layer's pixels inside the selection.
    fn selection_clip(&mut self) -> Option<(Clip, Option<nvp_io::Rgba8Image>)> {
        let id = self.selected?;
        let layer = self.doc.layer(id)?;
        if layer.kind != nvp_core::LayerKind::Pixel || self.doc.text(id).is_some() {
            return None;
        }
        self.doc.selection()?;
        let name = format!("{} selection", layer.name);
        self.ensure_canvas_aligned(id);
        let sel = self.doc.selection()?.clone();
        let img = self.doc.pixels(id)?;
        let mut out = TiledImage::new(img.width(), img.height());
        for ((tx, ty), tile) in img.tiles() {
            let data = tile.data();
            for ly in 0..nvp_core::TILE_SIZE {
                for lx in 0..nvp_core::TILE_SIZE {
                    let (x, y) = (tx * nvp_core::TILE_SIZE + lx, ty * nvp_core::TILE_SIZE + ly);
                    if x >= img.width() || y >= img.height() {
                        continue;
                    }
                    let w = u32::from(sel.get(x, y));
                    let i = ((ly * nvp_core::TILE_SIZE + lx) * 4) as usize;
                    let a = u32::from(data[i + 3]) * w / 255;
                    if a > 0 {
                        out.set_pixel(x, y, [data[i], data[i + 1], data[i + 2], a as u8]);
                    }
                }
            }
        }
        self.selection_clip_made = true;
        let picture = crate::sysclip::picture_of_selection(&out, &sel);
        Some((Clip::from_pixels(&name, out), picture))
    }

    /// Pastes what was copied: on top of the selected group, or at the top level.
    pub fn paste_layers(&mut self) {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        let clip = match &self.layer_clip {
            Some((_, c)) => c.clone(),
            None => match self.read_clip_file() {
                Some(c) => c,
                None => {
                    self.message = Some("Nothing has been copied".into());
                    return;
                }
            },
        };
        self.paste_clip(clip);
    }

    /// Pastes a clip made by another running copy of the program (its marker text arrived).
    fn paste_from_marker(&mut self, token: &str) {
        if let Some((mine, clip)) = &self.layer_clip
            && mine == token
        {
            let clip = clip.clone();
            self.paste_clip(clip);
            return;
        }
        match self.read_clip_file() {
            Some(clip) => self.paste_clip(clip),
            None => self.message = Some("The copied layers are not available".into()),
        }
    }

    fn paste_clip(&mut self, clip: Clip) {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let parent = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .filter(|l| l.kind.is_container())
            .map(|l| l.id);
        let before = self.doc.walk();
        let n = clip.top_level();
        // Pasting into the document the layers were copied from would hide the copy exactly
        // behind the original: each such paste moves a little further down and right.
        let shift = if self.epoch == self.clip_epoch {
            self.clip_pastes += 1;
            24.0 * self.clip_pastes as f32
        } else {
            0.0
        };
        let cmd = PasteLayers::new(clip, parent).offset(shift, shift);
        self.exec(cmd);
        let new: Vec<LayerId> = self
            .doc
            .walk()
            .into_iter()
            .filter(|id| !before.contains(id))
            .filter(|id| self.doc.layer(*id).is_some_and(|l| l.parent == parent))
            .collect();
        if !new.is_empty() {
            self.select_layers(&new, false);
        }
        self.message = Some(format!("Pasted {n} layer{}", if n == 1 { "" } else { "s" }));
    }

    fn write_clip_file(&self, clip: &Clip) {
        // Only the real program shares with other windows (tests have no settings file).
        if self.settings_file.is_none() {
            return;
        }
        let Some(file) = clip_file() else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let (w, h) = self.doc.canvas_size();
        let mut doc = Document::new(w, h, self.doc.dpi);
        // The new document's starting layer is not part of the clip.
        let first = doc.roots().first().copied();
        doc.paste_clip(clip, None);
        if let Some(f) = first {
            let _ = doc.remove_layer(f);
        }
        let _ = nvp_io::nvp::save(&file, &doc);
    }

    fn read_clip_file(&self) -> Option<Clip> {
        self.settings_file.as_ref()?;
        let doc = nvp_io::nvp::load(&clip_file()?).ok()?;
        let ids: Vec<LayerId> = doc.roots().to_vec();
        let clip = doc.clip_layers(&ids);
        (!clip.is_empty()).then_some(clip)
    }
}

/// Takes the copy, cut and paste events of this frame (when no text is being typed or edited in
/// a field) and does them to layers. A paste of other text is left for whoever wants it.
pub fn events(ctx: &egui::Context, app: &mut Ui) {
    app.clip_tick();
    if ctx.text_edit_focused() || app.text_session.is_some() {
        return;
    }
    let mut actions: Vec<Action> = Vec::new();
    let picture_tool = app.clip_backend.available();
    ctx.input_mut(|i| {
        // egui reports a paste only when the clipboard holds TEXT. A Ctrl+V with no paste event
        // may be a picture: look at the clipboard (other text pastes are left to their owners).
        let pasted_text = i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
        let key_v = i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: egui::Key::V, pressed: true, modifiers, .. }
                if modifiers.command && !modifiers.shift && !modifiers.alt)
        });
        if key_v && !pasted_text {
            actions.push(Action::PasteKey);
        }
        i.events.retain(|e| match e {
            egui::Event::Copy => {
                actions.push(Action::Copy);
                false
            }
            egui::Event::Cut => {
                actions.push(Action::Cut);
                false
            }
            egui::Event::Paste(t) if t.starts_with(MARKER) => {
                actions.push(Action::Paste(t.clone()));
                false
            }
            // Files copied in a file manager also come as text (the `file://` list), so egui
            // reports a text paste and no Ctrl+V; picture files are placed like a picture.
            egui::Event::Paste(t)
                if picture_tool && !crate::sysclip::picture_files_of(t).is_empty() =>
            {
                actions.push(Action::PasteKey);
                false
            }
            _ => true,
        });
    });
    for a in actions {
        match a {
            Action::Copy => app.copy_layers(false),
            Action::Cut => app.copy_layers(true),
            Action::Paste(t) => app.paste_from_marker(t.trim()),
            Action::PasteKey => {
                if app.clip_backend.available() {
                    app.paste_from_clipboard();
                }
            }
        }
    }
}

enum Action {
    Copy,
    Cut,
    Paste(String),
    /// Ctrl+V with no text on the clipboard: maybe a picture.
    PasteKey,
}
