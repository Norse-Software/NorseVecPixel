//! The commands that make, place, update and remove symbols (see `symbols.rs`).

use crate::document::{DocError, Document, Removed};
use crate::history::{Command, DuplicateLayer, GroupLayers};
use crate::layer::LayerId;
use crate::symbols::{Symbol, clean_name};
use crate::transform::Transform;

/// Takes the layers (all in one place of the tree, bottom first) and makes them a symbol: they
/// go into a hidden master group, and a visible instance (a copy) takes their place. One undo
/// step; redo brings back the same ids.
pub struct MakeSymbol {
    layers: Vec<LayerId>,
    name: String,
    group: Option<GroupLayers>,
    copy: Option<DuplicateLayer>,
    symbol: Option<Symbol>,
    instance: Option<LayerId>,
    done: Option<(u32, LayerId, LayerId)>,
    page: Option<(i32, i32)>,
}

impl MakeSymbol {
    pub fn new(layers: Vec<LayerId>, name: &str) -> Self {
        Self {
            layers,
            name: clean_name(name),
            group: None,
            copy: None,
            symbol: None,
            instance: None,
            done: None,
            page: None,
        }
    }

    /// Makes the symbol a page master, made on the page at this place on the canvas.
    pub fn page_master(mut self, origin: (i32, i32)) -> Self {
        self.page = Some(origin);
        self
    }

    /// The symbol id and the instance once the command has run.
    pub fn result(&self) -> Option<(u32, LayerId)> {
        self.done.map(|(s, _, i)| (s, i))
    }
}

impl Command for MakeSymbol {
    fn label(&self) -> &str {
        "Create symbol"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let mut group = self.group.take().unwrap_or_else(|| {
            GroupLayers::new(self.layers.clone(), format!("{} (symbol)", self.name))
        });
        group.apply(doc)?;
        let master = group
            .group()
            .ok_or_else(|| DocError::Invalid("no master group".into()))?;
        let mut copy = self
            .copy
            .take()
            .unwrap_or_else(|| DuplicateLayer::new(master));
        let step = (|| {
            if let Some(l) = doc.layer_mut(master) {
                l.visible = false;
            }
            copy.apply(doc)?;
            let instance = copy
                .copy()
                .ok_or_else(|| DocError::Invalid("no instance".into()))?;
            if let Some(l) = doc.layer_mut(instance) {
                l.visible = true;
                l.name = self.name.clone();
            }
            let symbol = match self.symbol.take() {
                Some(s) => {
                    let id = s.id;
                    doc.restore_symbol(s);
                    id
                }
                None => {
                    let id = doc.add_symbol(&self.name, master)?;
                    doc.set_symbol_page(id, self.page);
                    id
                }
            };
            doc.set_instance(instance, Some(symbol));
            Ok::<_, DocError>((symbol, instance))
        })();
        match step {
            Ok((symbol, instance)) => {
                self.group = Some(group);
                self.copy = Some(copy);
                self.instance = Some(instance);
                self.done = Some((symbol, master, instance));
                Ok(())
            }
            Err(e) => {
                let _ = group.revert(doc);
                Err(e)
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (symbol, master, instance) = self.done.take().expect("revert without apply");
        doc.set_instance(instance, None);
        self.symbol = doc.remove_symbol(symbol);
        if let Some(mut c) = self.copy.take() {
            c.revert(doc)?;
            self.copy = Some(c);
        }
        if let Some(l) = doc.layer_mut(master) {
            l.visible = true;
        }
        if let Some(mut g) = self.group.take() {
            g.revert(doc)?;
            self.group = Some(g);
        }
        Ok(())
    }
}

/// Adds another instance of a symbol, with the given placement.
pub struct PlaceInstance {
    symbol: u32,
    transform: Transform,
    parent: Option<LayerId>,
    index: Option<usize>,
    copy: Option<DuplicateLayer>,
    instance: Option<LayerId>,
}

impl PlaceInstance {
    pub fn new(symbol: u32, transform: Transform) -> Self {
        Self {
            symbol,
            transform,
            parent: None,
            index: None,
            copy: None,
            instance: None,
        }
    }

    /// Puts the instance into this group (on top of its layers, or at `at_index`) instead of
    /// the top level.
    pub fn in_parent(mut self, parent: Option<LayerId>) -> Self {
        self.parent = parent;
        self
    }

    /// Puts the instance at this place among the top layers instead of on top of all of them.
    pub fn at_index(mut self, index: usize) -> Self {
        self.index = Some(index);
        self
    }

    pub fn instance(&self) -> Option<LayerId> {
        self.instance
    }
}

impl Command for PlaceInstance {
    fn label(&self) -> &str {
        "Place symbol"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let master = doc
            .symbol_master(self.symbol)
            .ok_or_else(|| DocError::Invalid("the symbol has no master".into()))?;
        let name = doc
            .symbol(self.symbol)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let mut copy = self
            .copy
            .take()
            .unwrap_or_else(|| DuplicateLayer::new(master));
        copy.apply(doc)?;
        let instance = copy
            .copy()
            .ok_or_else(|| DocError::Invalid("no instance".into()))?;
        // On top of everything else, where a newly placed object is expected.
        doc.move_layer(instance, self.parent, self.index.unwrap_or(usize::MAX))?;
        if let Some(l) = doc.layer_mut(instance) {
            l.visible = true;
            l.name = name;
            l.transform = self.transform;
        }
        doc.set_instance(instance, Some(self.symbol));
        self.instance = Some(instance);
        self.copy = Some(copy);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(i) = self.instance {
            doc.set_instance(i, None);
        }
        if let Some(mut c) = self.copy.take() {
            c.revert(doc)?;
            self.copy = Some(c);
        }
        Ok(())
    }
}

/// Makes an existing group the hidden master of a new symbol (used when a drawing that already
/// holds the master's layers is read in, such as an SVG `<symbol>`). Instances are added with
/// `PlaceInstance`. One undo step; redo brings back the same symbol id.
pub struct AdoptSymbol {
    master: LayerId,
    name: String,
    was_visible: bool,
    symbol: Option<Symbol>,
    id: Option<u32>,
}

impl AdoptSymbol {
    pub fn new(master: LayerId, name: &str) -> Self {
        Self {
            master,
            name: clean_name(name),
            was_visible: true,
            symbol: None,
            id: None,
        }
    }

    /// The symbol id once the command has run.
    pub fn result(&self) -> Option<u32> {
        self.id
    }
}

impl Command for AdoptSymbol {
    fn label(&self) -> &str {
        "Create symbol"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = match self.symbol.take() {
            Some(s) => {
                let id = s.id;
                doc.restore_symbol(s);
                id
            }
            None => doc.add_symbol(&self.name, self.master)?,
        };
        if let Some(l) = doc.layer_mut(self.master) {
            self.was_visible = l.visible;
            l.visible = false;
        }
        self.id = Some(id);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.take().expect("revert without apply");
        self.symbol = doc.remove_symbol(id);
        if let Some(l) = doc.layer_mut(self.master) {
            l.visible = self.was_visible;
        }
        Ok(())
    }
}

struct Synced {
    instance: LayerId,
    /// What the instance held before.
    old: Vec<Removed>,
    /// The fresh copies, once they have been taken out again (for redo, so they keep their ids).
    fresh: Option<Vec<Removed>>,
}

/// Replaces the contents of every instance of a symbol with fresh copies of the master's layers.
/// An instance keeps its own place, size, opacity, blend mode, name and mask.
pub struct SyncSymbol {
    symbol: u32,
    done: Vec<Synced>,
    /// Fresh copies kept from an undo, per instance, so redo brings back the same layers.
    kept: Vec<(LayerId, Vec<Removed>)>,
}

impl SyncSymbol {
    pub fn new(symbol: u32) -> Self {
        Self {
            symbol,
            done: Vec::new(),
            kept: Vec::new(),
        }
    }
}

/// Takes all children out of `group`, last one first.
fn take_children(doc: &mut Document, group: LayerId) -> Result<Vec<Removed>, DocError> {
    let kids = doc
        .layer(group)
        .ok_or(DocError::NoSuchLayer(group))?
        .children
        .clone();
    kids.iter().rev().map(|&c| doc.remove_layer(c)).collect()
}

/// Puts back what `take_children` took, bottom first.
fn put_back(doc: &mut Document, removed: Vec<Removed>) -> Result<(), DocError> {
    for r in removed.into_iter().rev() {
        doc.restore(r)?;
    }
    Ok(())
}

impl Command for SyncSymbol {
    fn label(&self) -> &str {
        "Update symbol instances"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let master = doc
            .symbol_master(self.symbol)
            .ok_or_else(|| DocError::Invalid("the symbol has no master".into()))?;
        let originals = doc
            .layer(master)
            .ok_or(DocError::NoSuchLayer(master))?
            .children
            .clone();
        self.done.clear();
        for instance in doc.instances_of(self.symbol) {
            let old = take_children(doc, instance)?;
            let kept = self
                .kept
                .iter()
                .position(|(i, _)| *i == instance)
                .map(|p| self.kept.remove(p).1);
            match kept {
                Some(fresh) => put_back(doc, fresh)?,
                None => {
                    for &m in &originals {
                        let name = doc.layer(m).map(|l| l.name.clone()).unwrap_or_default();
                        let copy = doc.duplicate_layer(m)?;
                        doc.move_layer(copy, Some(instance), usize::MAX)?;
                        if let Some(l) = doc.layer_mut(copy) {
                            l.name = name;
                        }
                    }
                }
            }
            self.done.push(Synced {
                instance,
                old,
                fresh: None,
            });
        }
        self.kept.clear();
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        for mut s in std::mem::take(&mut self.done) {
            let fresh = take_children(doc, s.instance)?;
            put_back(doc, std::mem::take(&mut s.old))?;
            s.fresh = Some(fresh);
            self.kept
                .push((s.instance, s.fresh.take().unwrap_or_default()));
        }
        Ok(())
    }
}

/// Makes an instance an ordinary group again (it keeps its contents).
pub struct DetachInstance {
    layer: LayerId,
    was: Option<u32>,
}

impl DetachInstance {
    pub fn new(layer: LayerId) -> Self {
        Self { layer, was: None }
    }
}

impl Command for DetachInstance {
    fn label(&self) -> &str {
        "Detach from symbol"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let was = doc.set_instance(self.layer, None);
        if was.is_none() {
            return Err(DocError::Invalid(
                "the layer is not a symbol instance".into(),
            ));
        }
        self.was = was;
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_instance(self.layer, self.was);
        Ok(())
    }
}

/// Deletes a symbol and its master; the instances stay as ordinary groups.
pub struct DeleteSymbol {
    id: u32,
    state: Option<(Symbol, Vec<LayerId>, Option<Removed>)>,
}

impl DeleteSymbol {
    pub fn new(id: u32) -> Self {
        Self { id, state: None }
    }
}

impl Command for DeleteSymbol {
    fn label(&self) -> &str {
        "Delete symbol"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let instances = doc.instances_of(self.id);
        let symbol = doc
            .remove_symbol(self.id)
            .ok_or_else(|| DocError::Invalid("no such symbol".into()))?;
        let master = if doc.layer(symbol.master).is_some() {
            Some(doc.remove_layer(symbol.master)?)
        } else {
            None
        };
        self.state = Some((symbol, instances, master));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (symbol, instances, master) = self.state.take().expect("revert without apply");
        if let Some(m) = master {
            doc.restore(m)?;
        }
        let id = symbol.id;
        doc.restore_symbol(symbol);
        for i in instances {
            doc.set_instance(i, Some(id));
        }
        Ok(())
    }
}

/// Renames a symbol (and its master group, which carries the name in the layer list).
pub struct RenameSymbol {
    id: u32,
    name: String,
    old: Option<(String, Option<String>)>,
}

impl RenameSymbol {
    pub fn new(id: u32, name: &str) -> Self {
        Self {
            id,
            name: clean_name(name),
            old: None,
        }
    }
}

impl Command for RenameSymbol {
    fn label(&self) -> &str {
        "Rename symbol"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let master = doc.symbol(self.id).map(|s| s.master);
        let old = doc
            .rename_symbol(self.id, &self.name)
            .ok_or_else(|| DocError::Invalid("no such symbol".into()))?;
        let old_master = master.and_then(|m| {
            let l = doc.layer_mut(m)?;
            Some(std::mem::replace(
                &mut l.name,
                format!("{} (symbol)", self.name),
            ))
        });
        self.old = Some((old, old_master));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (old, old_master) = self.old.take().expect("revert without apply");
        let master = doc.symbol(self.id).map(|s| s.master);
        doc.rename_symbol(self.id, &old);
        if let (Some(m), Some(name)) = (master, old_master)
            && let Some(l) = doc.layer_mut(m)
        {
            l.name = name;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::layer::LayerKind;

    /// A document with two pixel layers: a red dot (a) and a blue one (b).
    fn doc_with_two_layers() -> (Document, History, LayerId, LayerId) {
        let mut doc = Document::new(100, 80, 72.0);
        let a = doc.add_layer(None, "dot a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "dot b", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel(10, 10, [255, 0, 0, 255]);
        doc.pixels_mut(b)
            .unwrap()
            .set_pixel(20, 20, [0, 0, 255, 255]);
        (doc, History::new(), a, b)
    }

    fn kids(doc: &Document, g: LayerId) -> Vec<LayerId> {
        doc.layer(g).unwrap().children.clone()
    }

    #[test]
    fn making_a_symbol_hides_the_master_and_puts_a_copy_in_its_place() {
        let (mut doc, mut h, a, b) = doc_with_two_layers();
        let mut cmd = MakeSymbol::new(vec![a, b], "  Logo ");
        cmd.apply(&mut doc).unwrap();
        let (sid, instance) = cmd.result().unwrap();
        let symbol = doc.symbol(sid).unwrap().clone();
        assert_eq!(symbol.name, "Logo");
        let master = symbol.master;
        assert_eq!(doc.symbol_master(sid), Some(master));
        assert!(!doc.layer(master).unwrap().visible, "the master is hidden");
        assert_eq!(
            kids(&doc, master),
            vec![a, b],
            "the original layers are in the master"
        );
        assert_eq!(doc.layer(master).unwrap().name, "Logo (symbol)");
        // The instance is a visible group with its own copies of both layers.
        assert!(doc.layer(instance).unwrap().visible);
        assert_eq!(doc.layer(instance).unwrap().name, "Logo");
        assert_eq!(doc.instance_symbol(instance), Some(sid));
        assert_eq!(doc.instance_symbol(master), None);
        let copies = kids(&doc, instance);
        assert_eq!(copies.len(), 2);
        assert_eq!(
            doc.pixels(copies[0]).unwrap().pixel(10, 10),
            [255, 0, 0, 255]
        );
        assert_ne!(copies[0], a);
        assert_eq!(doc.instances_of(sid), vec![instance]);

        // Undo takes it all back; redo gives the same ids again.
        cmd.revert(&mut doc).unwrap();
        assert!(doc.symbols().is_empty());
        assert!(doc.layer(instance).is_none());
        assert_eq!(doc.roots(), &[a, b], "the layers are loose again, visible");
        assert!(doc.layer(a).unwrap().visible);
        cmd.apply(&mut doc).unwrap();
        assert_eq!(cmd.result(), Some((sid, instance)));
        assert_eq!(doc.symbol(sid).unwrap().master, master);
        let _ = &mut h;
    }

    #[test]
    fn updating_a_symbol_changes_all_instances_but_keeps_their_own_place_and_look() {
        let (mut doc, _h, a, b) = doc_with_two_layers();
        let mut make = MakeSymbol::new(vec![a, b], "Logo");
        make.apply(&mut doc).unwrap();
        let (sid, first) = make.result().unwrap();
        let mut place = PlaceInstance::new(sid, Transform::translate(40.0, 30.0));
        place.apply(&mut doc).unwrap();
        let second = place.instance().unwrap();
        doc.layer_mut(second).unwrap().opacity = 0.5;
        doc.layer_mut(first).unwrap().name = "My logo".into();
        assert_eq!(doc.instances_of(sid), vec![first, second]);
        assert_eq!(
            doc.layer(second).unwrap().transform,
            Transform::translate(40.0, 30.0)
        );
        assert_eq!(doc.layer(second).unwrap().name, "Logo");
        assert_eq!(
            doc.roots().last(),
            Some(&second),
            "a new instance goes on top"
        );

        // Change the master: the red dot becomes green.
        let master = doc.symbol_master(sid).unwrap();
        let master_a = kids(&doc, master)[0];
        doc.pixels_mut(master_a)
            .unwrap()
            .set_pixel(10, 10, [0, 255, 0, 255]);
        let old_kids = kids(&doc, second);
        assert_eq!(
            doc.pixels(old_kids[0]).unwrap().pixel(10, 10),
            [255, 0, 0, 255],
            "instances do not change by themselves"
        );

        let mut sync = SyncSymbol::new(sid);
        sync.apply(&mut doc).unwrap();
        for inst in [first, second] {
            let k = kids(&doc, inst);
            assert_eq!(k.len(), 2);
            assert_eq!(doc.pixels(k[0]).unwrap().pixel(10, 10), [0, 255, 0, 255]);
            assert_eq!(doc.pixels(k[1]).unwrap().pixel(20, 20), [0, 0, 255, 255]);
            assert_eq!(
                doc.layer(k[0]).unwrap().name,
                "dot a",
                "names follow the master"
            );
        }
        assert_eq!(doc.layer(second).unwrap().opacity, 0.5, "own opacity kept");
        assert_eq!(
            doc.layer(second).unwrap().transform,
            Transform::translate(40.0, 30.0)
        );
        assert_eq!(doc.layer(first).unwrap().name, "My logo", "own name kept");
        let after = kids(&doc, second);

        // Undo brings the old copies back, redo the same new ones.
        sync.revert(&mut doc).unwrap();
        assert_eq!(kids(&doc, second), old_kids);
        assert_eq!(
            doc.pixels(old_kids[0]).unwrap().pixel(10, 10),
            [255, 0, 0, 255]
        );
        sync.apply(&mut doc).unwrap();
        assert_eq!(kids(&doc, second), after, "redo keeps the ids");
        assert_eq!(
            doc.pixels(after[0]).unwrap().pixel(10, 10),
            [0, 255, 0, 255]
        );
        // The master itself is untouched by all this.
        assert_eq!(kids(&doc, master).len(), 2);
    }

    #[test]
    fn detaching_deleting_and_renaming_a_symbol() {
        let (mut doc, _h, a, b) = doc_with_two_layers();
        let mut make = MakeSymbol::new(vec![a, b], "Logo");
        make.apply(&mut doc).unwrap();
        let (sid, inst) = make.result().unwrap();
        let master = doc.symbol_master(sid).unwrap();

        let mut rename = RenameSymbol::new(sid, "Brand mark");
        rename.apply(&mut doc).unwrap();
        assert_eq!(doc.symbol(sid).unwrap().name, "Brand mark");
        assert_eq!(doc.layer(master).unwrap().name, "Brand mark (symbol)");
        rename.revert(&mut doc).unwrap();
        assert_eq!(doc.symbol(sid).unwrap().name, "Logo");
        assert_eq!(doc.layer(master).unwrap().name, "Logo (symbol)");

        let mut detach = DetachInstance::new(inst);
        detach.apply(&mut doc).unwrap();
        assert_eq!(doc.instance_symbol(inst), None);
        assert!(doc.layer(inst).is_some(), "it stays as a plain group");
        assert!(detach.apply(&mut doc).is_err(), "no longer an instance");
        detach.revert(&mut doc).unwrap();
        assert_eq!(doc.instance_symbol(inst), Some(sid));

        let mut del = DeleteSymbol::new(sid);
        del.apply(&mut doc).unwrap();
        assert!(doc.symbols().is_empty());
        assert!(doc.layer(master).is_none(), "the master goes");
        assert!(doc.layer(inst).is_some(), "instances stay as groups");
        assert_eq!(doc.instance_symbol(inst), None);
        del.revert(&mut doc).unwrap();
        assert_eq!(doc.symbol_master(sid), Some(master));
        assert_eq!(doc.instance_symbol(inst), Some(sid));
        assert_eq!(kids(&doc, master), vec![a, b]);
    }

    #[test]
    fn a_symbol_whose_master_is_deleted_stops_working_until_it_is_back() {
        let (mut doc, _h, a, b) = doc_with_two_layers();
        let mut make = MakeSymbol::new(vec![a, b], "Logo");
        make.apply(&mut doc).unwrap();
        let (sid, inst) = make.result().unwrap();
        let master = doc.symbol_master(sid).unwrap();
        let mut gone = crate::history::RemoveLayer::new(master);
        gone.apply(&mut doc).unwrap();
        assert_eq!(doc.symbol_master(sid), None);
        assert!(SyncSymbol::new(sid).apply(&mut doc).is_err());
        assert!(
            PlaceInstance::new(sid, Transform::IDENTITY)
                .apply(&mut doc)
                .is_err()
        );
        gone.revert(&mut doc).unwrap();
        assert_eq!(doc.symbol_master(sid), Some(master));
        assert_eq!(doc.instances_of(sid), vec![inst]);
    }

    #[test]
    fn loading_keeps_only_symbols_and_instances_that_make_sense() {
        let (mut doc, _h, a, b) = doc_with_two_layers();
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let g2 = doc.add_layer(None, "g2", LayerKind::Group).unwrap();
        let sym = |id, master| Symbol {
            id,
            name: "  x  ".into(),
            master,
            page_origin: None,
        };
        doc.load_symbols(
            vec![
                sym(1, g),
                sym(1, g2),
                sym(2, a),
                sym(3, LayerId(999)),
                sym(7, g2),
            ],
            vec![(g2, 1), (b, 1), (g2, 5), (LayerId(500), 1), (g, 1)],
        );
        let ids: Vec<u32> = doc.symbols().iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            vec![1, 7],
            "duplicate ids, non-groups and missing layers are dropped"
        );
        assert_eq!(doc.symbols()[0].name, "x");
        // g2 is the master of symbol 7, so it cannot also be an instance of 1; b is no group;
        // 5 does not exist; the master of 1 cannot be its own instance.
        assert!(doc.instance_list().is_empty());
        let id = doc.add_symbol("new", g).unwrap();
        assert!(id > 7, "ids are not reused");
    }
}
