//! The Resources window: what the document is made of and what it costs. Pictures (with their
//! size and memory), fonts, colour profiles, styles, symbols and snapshots. Everything is
//! inside the document (there are no linked files), so the list is about finding the heavy parts
//! and jumping to them.

use nvp_core::{Document, LayerId, LayerKind};

use crate::app::{FileAction, Ui};

/// What a picture is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureKind {
    /// A layer of pixels (placed, opened or painted).
    Layer,
    /// The picture inside a picture frame.
    Frame,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PictureInfo {
    pub id: LayerId,
    pub name: String,
    pub kind: PictureKind,
    pub width: u32,
    pub height: u32,
    /// Memory the tiles that hold data take, in bytes.
    pub bytes: usize,
}

fn tile_bytes(img: &nvp_core::TiledImage) -> usize {
    img.tiles().map(|(_, t)| t.data().len()).sum()
}

/// Every picture the document holds, the heaviest first. Text, shapes and tables are not listed:
/// their pixels are drawn from their settings.
pub fn pictures(doc: &Document) -> Vec<PictureInfo> {
    let mut out = Vec::new();
    for id in doc.walk() {
        let Some(layer) = doc.layer(id) else { continue };
        if let Some(frame) = doc.imageframe(id) {
            if let Some(pic) = &frame.picture {
                out.push(PictureInfo {
                    id,
                    name: layer.name.clone(),
                    kind: PictureKind::Frame,
                    width: pic.width(),
                    height: pic.height(),
                    bytes: tile_bytes(pic),
                });
            }
            continue;
        }
        if !matches!(layer.kind, LayerKind::Pixel | LayerKind::Embedded)
            || doc.text(id).is_some()
            || doc.table(id).is_some()
            || doc.vector(id).is_some()
        {
            continue;
        }
        if let Some(img) = doc.picture(id) {
            let bytes = tile_bytes(img);
            if bytes > 0 {
                out.push(PictureInfo {
                    id,
                    name: layer.name.clone(),
                    kind: PictureKind::Layer,
                    width: img.width(),
                    height: img.height(),
                    bytes,
                });
            }
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.bytes));
    out
}

/// "12.4 MB", "340 KB".
pub fn size_text(bytes: usize) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KB", (b / 1024.0).max(1.0))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Pictures,
    Fonts,
    Profiles,
    Parts,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub page: Page,
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.resources.open {
        return;
    }
    let mut open = true;
    let mut goto: Option<(LayerId, bool)> = None;
    let mut fonts = false;
    crate::dialogshell::floating(ctx, "Resources", "Resources")
        .default_width(460.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Resources", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                for (page, name) in [
                    (Page::Pictures, "Pictures"),
                    (Page::Fonts, "Fonts"),
                    (Page::Profiles, "Colour profiles"),
                    (Page::Parts, "Styles and more"),
                ] {
                    ui.selectable_value(&mut app.resources.page, page, name);
                }
            });
            ui.separator();
            match app.resources.page {
                Page::Pictures => {
                    let list = pictures(&app.doc);
                    let total: usize = list.iter().map(|p| p.bytes).sum();
                    ui.label(format!(
                        "{} picture(s), {} in memory. All pictures are kept inside the document.",
                        list.len(),
                        size_text(total)
                    ));
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for p in &list {
                            ui.horizontal(|ui| {
                                let kind = match p.kind {
                                    PictureKind::Layer => "layer",
                                    PictureKind::Frame => "frame",
                                };
                                if ui.link(&p.name).on_hover_text("Select this layer").clicked() {
                                    goto = Some((p.id, false));
                                }
                                ui.weak(format!(
                                    "{kind}, {} x {} px, {}",
                                    p.width,
                                    p.height,
                                    size_text(p.bytes)
                                ));
                                if p.kind == PictureKind::Frame
                                    && ui.small_button("Replace...").clicked()
                                {
                                    goto = Some((p.id, true));
                                }
                            });
                        }
                    });
                }
                Page::Fonts => {
                    let used = app.fonts_used();
                    let missing = app.fonts_missing();
                    if used.is_empty() {
                        ui.weak("No text in this document.");
                    }
                    for (name, count) in &used {
                        ui.horizontal(|ui| {
                            ui.label(name);
                            ui.weak(format!("{count} use(s)"));
                            if missing.contains(name) {
                                ui.colored_label(
                                    egui::Color32::from_rgb(0xE0, 0x80, 0x40),
                                    "not installed",
                                );
                            }
                        });
                    }
                    if ui.button("Font Manager...").clicked() {
                        fonts = true;
                    }
                }
                Page::Profiles => {
                    ui.label("Document: sRGB (every document is sRGB; pictures with another profile are converted when they are opened).");
                    let export = match &app.export_options.custom {
                        Some(c) => format!("Export: {} (from a file)", c.name),
                        None => format!("Export: {}", app.export_options.profile.label()),
                    };
                    ui.label(export);
                    ui.weak("Change the export profile in the Export options window.");
                }
                Page::Parts => {
                    let sheet = app.doc.styles();
                    ui.label(format!("Paragraph styles: {}", sheet.paras.len()));
                    ui.label(format!("Character styles: {}", sheet.chars.len()));
                    ui.label(format!("Symbols: {}", app.doc.symbols().len()));
                    ui.label(format!("Snapshots: {}", app.doc.snapshots().len()));
                    ui.label(format!("Pages: {}", app.pages().len()));
                    ui.label(format!("Layers: {}", app.doc.walk().len()));
                }
            }
        });
    if let Some((id, replace)) = goto {
        app.select_only(id);
        if replace {
            app.ask_for_path(FileAction::Place);
        }
    }
    if fonts {
        app.fontmgr_open = true;
    }
    app.resources.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_listed_heaviest_first_and_generated_layers_left_out() {
        let mut doc = Document::new(600, 400, 72.0);
        let small = doc.add_layer(None, "Small", LayerKind::Pixel).unwrap();
        doc.pixels_mut(small)
            .unwrap()
            .fill_rect(0, 0, 10, 10, [1, 2, 3, 255]);
        let big = doc.add_layer(None, "Big", LayerKind::Pixel).unwrap();
        doc.pixels_mut(big)
            .unwrap()
            .fill_rect(0, 0, 600, 400, [9, 9, 9, 255]);
        doc.add_layer(None, "Empty", LayerKind::Pixel).unwrap();
        let list = pictures(&doc);
        assert_eq!(
            list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Big", "Small"]
        );
        assert!(list[0].bytes > list[1].bytes);
        assert_eq!(size_text(2 * 1024 * 1024), "2.0 MB");
        assert_eq!(size_text(10), "1 KB");
    }
}
