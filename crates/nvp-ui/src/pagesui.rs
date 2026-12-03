//! Page masters and page numbers. A master is a symbol (see `symbolsui`) made on one page: the
//! layers in it (a header, a page number, guides of text ...) are shown on every page that uses
//! it, as copies that are updated when the master is edited. A page remembers its master and the
//! instance group that holds the copies (`Artboard::master`), so the choice follows the page
//! when pages are reordered. Text can hold fields, `{page}` and `{pages}`; the copies on a page
//! show that page's number and the number of pages.

use nvp_core::{
    Command, DeleteSymbol, LayerId, MakeSymbol, PlaceInstance, RemoveLayer, SetArtboards, SetText,
    SyncSymbol, Transform,
};

use crate::app::Ui;

impl Ui {
    /// The page masters: symbol id and name.
    pub fn page_masters(&self) -> Vec<(u32, String)> {
        self.doc
            .symbols()
            .iter()
            .filter(|s| s.page_origin.is_some())
            .map(|s| (s.id, s.name.clone()))
            .collect()
    }

    /// The master and the instance group of page `index`, when both still exist.
    fn page_master_of(&self, index: usize) -> Option<(u32, LayerId)> {
        let (sym, group) = self.doc.artboards().get(index)?.master?;
        (self.doc.instance_symbol(group) == Some(sym)).then_some((sym, group))
    }

    /// `root` and everything below it.
    fn subtree(&self, root: LayerId) -> Vec<LayerId> {
        let mut out = vec![root];
        let mut i = 0;
        while i < out.len() {
            if let Some(l) = self.doc.layer(out[i]) {
                out.extend(l.children.iter().copied());
            }
            i += 1;
        }
        out
    }

    /// Whether some master in use holds text with page number fields.
    fn page_fields_in_play(&self) -> bool {
        (0..self.doc.artboards().len()).any(|i| {
            self.page_master_of(i).is_some_and(|(sym, _)| {
                self.doc.symbol_master(sym).is_some_and(|m| {
                    self.subtree(m)
                        .into_iter()
                        .any(|l| self.doc.text(l).is_some_and(|t| t.has_fields()))
                })
            })
        })
    }

    /// The text layers on pages (inside their master instances) that still hold fields, with
    /// the text they should show, drawn: one `SetText` each.
    fn field_fixes(&self) -> Vec<Box<dyn Command>> {
        let Some(lib) = self.fonts.get() else {
            return Vec::new();
        };
        let pages = self.doc.artboards().len().to_string();
        let mut out: Vec<Box<dyn Command>> = Vec::new();
        for i in 0..self.doc.artboards().len() {
            let Some((_, group)) = self.page_master_of(i) else {
                continue;
            };
            for id in self.subtree(group) {
                let Some(mut data) = self.doc.text(id).cloned() else {
                    continue;
                };
                if !data.has_fields() || !data.expand_fields(&self.doc.page_label(i), &pages) {
                    continue;
                }
                let (chain, which) = self.doc.chain_frames(id);
                let refs: Vec<&nvp_core::FrameData> = chain.iter().collect();
                let Ok(r) =
                    nvp_text::render_chain(lib, &self.doc.rendered_text(id, &data), &refs, which)
                else {
                    continue;
                };
                let mut img = nvp_core::TiledImage::new(r.width, r.height);
                img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
                let t = self
                    .doc
                    .layer(id)
                    .map_or(Transform::IDENTITY, |l| l.transform);
                out.push(Box::new(SetText::edit(id, data, img, t)));
            }
        }
        out
    }

    /// Runs `commands` as one undo step and, when pages show fields, makes the copies on the
    /// pages show the right numbers afterwards: the masters that hold fields are copied again
    /// (so every page starts from the `{page}` fields) and the fields are filled in. `synced`
    /// are symbols that `commands` already update.
    pub fn exec_with_fields(
        &mut self,
        label: &'static str,
        mut commands: Vec<Box<dyn Command>>,
        synced: &[u32],
    ) {
        // Try the commands out; if no page shows fields afterwards that is all there is to it.
        let mut applied = 0;
        for c in commands.iter_mut() {
            if c.apply(&mut self.doc).is_err() {
                break;
            }
            applied += 1;
        }
        let mut extra: Vec<Box<dyn Command>> = Vec::new();
        if applied == commands.len() && self.page_fields_in_play() {
            let mut seen: Vec<u32> = synced.to_vec();
            let mut trial: Vec<usize> = Vec::new();
            for i in 0..self.doc.artboards().len() {
                let Some((sym, _)) = self.page_master_of(i) else {
                    continue;
                };
                let holds_fields = self.doc.symbol_master(sym).is_some_and(|m| {
                    self.subtree(m)
                        .into_iter()
                        .any(|l| self.doc.text(l).is_some_and(|t| t.has_fields()))
                });
                if holds_fields && !seen.contains(&sym) {
                    seen.push(sym);
                    let mut c: Box<dyn Command> = Box::new(SyncSymbol::new(sym));
                    if c.apply(&mut self.doc).is_ok() {
                        trial.push(extra.len());
                        extra.push(c);
                    }
                }
            }
            let fixes = self.field_fixes();
            // Undo the trial copies in reverse order; the fixes were never run.
            for &k in trial.iter().rev() {
                let _ = extra[k].revert(&mut self.doc);
            }
            extra.extend(fixes);
        }
        for c in commands[..applied].iter_mut().rev() {
            let _ = c.revert(&mut self.doc);
        }
        commands.extend(extra);
        self.exec_batch(label, commands);
    }

    /// Makes the selected layers a page master, made on the page they are on: the layers go
    /// into a hidden master group and the page shows an instance of it where they were.
    pub fn make_master_from_selection(&mut self) {
        let ids = self.top_level_selection();
        if ids.is_empty() {
            self.message = Some("Select the layers for the master first".into());
            return;
        }
        let parent = self.doc.layer(ids[0]).map(|l| l.parent);
        if ids
            .iter()
            .any(|&id| self.doc.layer(id).map(|l| l.parent) != parent)
        {
            self.message = Some("The layers must be in the same group".into());
            return;
        }
        let Some(page) = self
            .artboard_of_layer(ids[0])
            .filter(|_| self.has_artboards())
        else {
            self.message = Some("Add pages first, and put the layers on a page".into());
            return;
        };
        if self.symbol_edit.is_some() {
            self.message = Some("Finish editing the open symbol first".into());
            return;
        }
        self.cancel_vector_edit();
        let a = self.doc.artboards()[page].clone();
        let name = format!("Master {}", self.page_masters().len() + 1);
        let mut make = MakeSymbol::new(ids, &name).page_master((a.x, a.y));
        // Run once to learn the new ids, then take it back: it is run for real below.
        if let Err(e) = make.apply(&mut self.doc) {
            self.message = Some(format!("Cannot make the master: {e}"));
            return;
        }
        let made = make.result();
        let _ = make.revert(&mut self.doc);
        let Some((symbol, instance)) = made else {
            return;
        };
        let mut list = self.doc.artboards().to_vec();
        list[page].master = Some((symbol, instance));
        let commands: Vec<Box<dyn Command>> = vec![
            Box::new(make),
            Box::new(SetArtboards::new("Make master", list)),
        ];
        self.exec_with_fields("Make master page", commands, &[]);
        self.select_only(instance);
        self.symbol_sel = Some(symbol);
    }

    /// Puts master `symbol` on page `index` (or, with `None`, takes the page's master away).
    pub fn assign_master(&mut self, index: usize, symbol: Option<u32>) {
        let Some(a) = self.doc.artboards().get(index).cloned() else {
            return;
        };
        if a.master.map(|m| m.0) == symbol {
            return;
        }
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        if let Some((_, group)) = self.page_master_of(index) {
            commands.push(Box::new(RemoveLayer::new(group)));
        }
        let mut list = self.doc.artboards().to_vec();
        list[index].master = None;
        if let Some(sym) = symbol {
            let Some(origin) = self.doc.symbol(sym).and_then(|s| s.page_origin) else {
                self.message = Some("That is not a page master".into());
                return;
            };
            // Behind the page's content, above the background layer if there is one.
            let at =
                self.doc
                    .roots()
                    .first()
                    .and_then(|&r| self.doc.layer(r))
                    .is_some_and(|l| l.kind == nvp_core::LayerKind::Pixel) as usize;
            let mut place = PlaceInstance::new(
                sym,
                Transform::translate((a.x - origin.0) as f32, (a.y - origin.1) as f32),
            )
            .at_index(at);
            if let Err(e) = place.apply(&mut self.doc) {
                self.message = Some(format!("Cannot place the master: {e}"));
                return;
            }
            let instance = place.instance();
            let _ = place.revert(&mut self.doc);
            let Some(instance) = instance else { return };
            list[index].master = Some((sym, instance));
            commands.push(Box::new(place));
        }
        commands.push(Box::new(SetArtboards::new("Page master", list)));
        self.exec_with_fields("Page master", commands, &[]);
    }

    /// Deletes a master and takes it off the pages that use it (one undo step).
    pub fn delete_master(&mut self, symbol: u32) {
        if self
            .symbol_edit
            .as_ref()
            .is_some_and(|e| e.symbol == symbol)
        {
            self.finish_symbol_edit();
        }
        let mut list = self.doc.artboards().to_vec();
        let mut groups: Vec<LayerId> = Vec::new();
        for (i, a) in list.iter_mut().enumerate() {
            if a.master.map(|m| m.0) == Some(symbol) {
                if let Some((_, group)) = self.page_master_of(i) {
                    groups.push(group);
                }
                a.master = None;
            }
        }
        // The symbol goes first, while its instances still count as instances, so that undo
        // brings them back as instances; then the copies on the pages go.
        let mut commands: Vec<Box<dyn Command>> = vec![
            Box::new(SetArtboards::new("Delete master", list)),
            Box::new(DeleteSymbol::new(symbol)),
        ];
        for g in groups {
            commands.push(Box::new(RemoveLayer::new(g)));
        }
        self.selected = None;
        self.exec_batch("Delete master page", commands);
        if self.symbol_sel == Some(symbol) {
            self.symbol_sel = None;
        }
    }
}
