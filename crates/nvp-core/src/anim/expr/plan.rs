//! Tying expressions to a document: names to layers, dependency order (Kahn's algorithm, no
//! recursion), cycles refused, and the evaluation stage of a pose.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::compile::{Code, LayerSel};
use super::eval::{self, Env, V};
use super::{ExprError, MAX_EXPRESSIONS, Shared};
use crate::anim::curve::Value;
use crate::anim::time::Time;
use crate::anim::{AnimData, Prop, Track, prop, xform};
use crate::document::Document;
use crate::layer::LayerId;

/// Most compiled texts kept.
const MAX_CODES: usize = 8192;

/// The compiled expressions (shared by every version of a document's animation, so an edit of
/// one expression does not compile the others again) and the plan of this version.
#[derive(Default)]
pub struct Cache {
    codes: Arc<Mutex<HashMap<(Prop, String), Shared>>>,
    plan: Mutex<Option<Arc<Plan>>>,
    /// (generation, whether any track has an active expression).
    any: Mutex<Option<(u64, bool)>>,
    /// Sampled curves for the editors (`AnimData::expr_curve`).
    curves: Mutex<Vec<(CurveKey, Curve)>>,
}

impl Clone for Cache {
    fn clone(&self) -> Self {
        Cache {
            codes: self.codes.clone(),
            plan: Mutex::new(None),
            any: Mutex::new(None),
            curves: Mutex::new(Vec::new()),
        }
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("expr::Cache")
    }
}

impl Cache {
    fn code(&self, text: &str, own: Prop) -> Shared {
        let mut codes = self.codes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = codes.get(&(own, text.to_string())) {
            return c.clone();
        }
        if codes.len() >= MAX_CODES {
            codes.clear();
        }
        let c: Shared = Arc::new(super::compile_text(text, own));
        codes.insert((own, text.to_string()), c.clone());
        c
    }
}

/// Why an expression does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    /// The text has a mistake.
    Syntax,
    /// A layer or property it names is not there.
    Link,
    /// It reads itself through other expressions.
    Cycle,
    /// It failed while running at this time.
    Run,
}

/// An expression that is switched off by a mistake; the property then shows its keyed value.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub layer: LayerId,
    pub prop: Prop,
    pub kind: ProblemKind,
    pub error: ExprError,
}

/// A property the code reads, tied to a document.
#[derive(Clone, Debug)]
pub struct Link {
    pub layer: LayerId,
    pub prop: Prop,
    /// The expression item that makes its value (it comes earlier in the plan).
    pub dep: Option<u32>,
    pub track: Option<Arc<Track>>,
}

/// One expression ready to run.
#[derive(Clone, Debug)]
pub struct Item {
    pub layer: LayerId,
    pub prop: Prop,
    pub code: Shared,
    pub track: Arc<Track>,
    pub links: Vec<Link>,
    /// Place and list length of `code.layers`.
    pub places: Vec<(f64, f64)>,
    pub seed: u64,
    memo_at: usize,
}

impl Item {
    fn code(&self) -> &Code {
        match self.code.as_ref() {
            Ok(c) => c,
            Err(_) => unreachable_code(),
        }
    }
}

fn unreachable_code() -> &'static Code {
    static EMPTY: std::sync::OnceLock<Code> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Code::default)
}

/// A document's expressions in the order they are evaluated.
#[derive(Debug, Default)]
pub struct Plan {
    key: (u64, u64),
    pub items: Vec<Item>,
    /// (layer, property, item), sorted.
    lookup: Vec<(LayerId, Prop, u32)>,
    pub problems: Vec<Problem>,
    memo_len: usize,
    /// For every symbol master that holds expressions: the items of the layers inside it, in
    /// plan order (they are worked out again in each instance, `stage_clip`). Sorted by master.
    clips: Vec<(LayerId, Vec<u32>)>,
}

impl Plan {
    pub fn find(&self, layer: LayerId, prop: Prop) -> Option<usize> {
        self.lookup
            .binary_search_by(|e| (e.0, e.1).cmp(&(layer, prop)))
            .ok()
            .map(|i| self.lookup[i].2 as usize)
    }

    /// What the plan was made for: (generation of the animation, fingerprint of the layers).
    pub fn key(&self) -> (u64, u64) {
        self.key
    }

    /// The items of the layers inside symbol master `master`, in plan order.
    pub fn clip_items(&self, master: LayerId) -> &[u32] {
        match self.clips.binary_search_by(|e| e.0.cmp(&master)) {
            Ok(i) => &self.clips[i].1,
            Err(_) => &[],
        }
    }
}

/// A fingerprint of everything names and places depend on: layer ids, names and lists, and the
/// canvas size.
fn structure_hash(doc: &Document) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |x: u64| {
        h ^= x;
        h = h.wrapping_mul(0x100_0000_01b3);
    };
    let (w, hh) = doc.canvas_size();
    eat(w as u64);
    eat(hh as u64);
    for l in doc.layer_slots().iter().flatten() {
        eat(l.id.0 as u64);
        for b in l.name.bytes() {
            eat(b as u64);
        }
        eat(l.parent.map_or(u64::MAX, |p| p.0 as u64));
        for c in &l.children {
            eat(c.0 as u64);
        }
    }
    for r in doc.roots() {
        eat(r.0 as u64 ^ 0xa5a5);
    }
    h
}

impl AnimData {
    /// Whether any track has an expression that is switched on.
    pub fn has_expressions(&self) -> bool {
        let mut any = self.expr.any.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((g, v)) = *any
            && g == self.generation()
        {
            return v;
        }
        let v = self.tracks().any(|t| t.has_active_expression());
        *any = Some((self.generation(), v));
        v
    }

    /// The plan of this animation's expressions for `doc` (made when the animation or the
    /// layer tree changed).
    pub fn expr_plan(&self, doc: &Document) -> Arc<Plan> {
        let key = (self.generation(), structure_hash(doc));
        let mut slot = self.expr.plan.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = slot.as_ref()
            && p.key == key
        {
            return p.clone();
        }
        let p = Arc::new(build(self, doc, key));
        *slot = Some(p.clone());
        p
    }
}

/// The list a layer is in (bottom first) and its place from the top (1 = top).
fn place(doc: &Document, id: LayerId) -> Option<(f64, f64)> {
    let l = doc.layer(id)?;
    let list = match l.parent {
        Some(p) => &doc.layer(p)?.children,
        None => doc.roots(),
    };
    let pos = list.iter().position(|&x| x == id)?;
    Some(((list.len() - pos) as f64, list.len() as f64))
}

/// The layer `n` places from the top (1 = top) of layer `id`'s list.
fn nth(doc: &Document, id: LayerId, n: i64) -> Option<LayerId> {
    let l = doc.layer(id)?;
    let list = match l.parent {
        Some(p) => &doc.layer(p)?.children,
        None => doc.roots(),
    };
    if n < 1 || n as usize > list.len() {
        return None;
    }
    list.get(list.len() - n as usize).copied()
}

/// The layers of the tree below `roots` in the order names are looked up in: top first, depth
/// first (no recursion).
fn tree_order(doc: &Document, roots: &[LayerId], out: &mut Vec<LayerId>) {
    out.clear();
    let mut stack: Vec<LayerId> = roots.to_vec();
    while let Some(id) = stack.pop() {
        if out.len() > 1_000_000 {
            break;
        }
        out.push(id);
        if let Some(l) = doc.layer(id) {
            stack.extend(l.children.iter().copied());
        }
    }
}

/// The symbol master that holds `id` (the nearest group above it that is one), if any.
fn master_of(doc: &Document, masters: &[LayerId], id: LayerId) -> Option<LayerId> {
    let mut cur = doc.layer(id).and_then(|l| l.parent);
    let mut depth = 0;
    while let Some(c) = cur {
        depth += 1;
        if depth > crate::anim::clip::MAX_TREE_DEPTH {
            return None;
        }
        if masters.binary_search(&c).is_ok() {
            return Some(c);
        }
        cur = doc.layer(c).and_then(|l| l.parent);
    }
    None
}

fn resolve(
    doc: &Document,
    me: LayerId,
    sel: &LayerSel,
    local: Option<&HashMap<&str, LayerId>>,
    names: &HashMap<&str, LayerId>,
) -> Result<LayerId, String> {
    match sel {
        LayerSel::This => Ok(me),
        LayerSel::Parent => doc
            .layer(me)
            .and_then(|l| l.parent)
            .ok_or_else(|| "this layer is not in a group".to_string()),
        // Inside a symbol master the master's own layers come first, then the comp's.
        LayerSel::Name(n) => local
            .and_then(|m| m.get(n.as_str()))
            .or_else(|| names.get(n.as_str()))
            .copied()
            .ok_or_else(|| format!("there is no layer called \"{n}\"")),
        LayerSel::Abs(n) => nth(doc, me, *n).ok_or_else(|| format!("there is no layer number {n}")),
        LayerSel::Rel(k) => {
            let (i, _) = place(doc, me).unwrap_or((1.0, 1.0));
            let n = i as i64 + k;
            nth(doc, me, n).ok_or_else(|| format!("there is no layer number {n} (index {k:+})"))
        }
    }
}

fn seed_of(layer: LayerId, p: Prop) -> u64 {
    let mut h = super::noise::mix(layer.0 as u64 + 0x1234);
    for b in p.id().bytes() {
        h = super::noise::mix(h ^ b as u64);
    }
    h
}

fn build(anim: &AnimData, doc: &Document, key: (u64, u64)) -> Plan {
    let mut plan = Plan {
        key,
        ..Default::default()
    };
    // Names: the first layer of a name in the tree, top first.
    let mut names: HashMap<&str, LayerId> = HashMap::new();
    let mut order = Vec::new();
    tree_order(doc, doc.roots(), &mut order);
    for &id in &order {
        if let Some(l) = doc.layer(id) {
            names.entry(l.name.as_str()).or_insert(id);
        }
    }
    // Symbol masters, and the names inside each one that holds an expression.
    let mut masters: Vec<LayerId> = doc
        .symbols()
        .iter()
        .filter_map(|s| doc.symbol_master(s.id))
        .collect();
    masters.sort_unstable();
    masters.dedup();
    let mut local_names: HashMap<LayerId, HashMap<&str, LayerId>> = HashMap::new();
    let mut master_of_layer: HashMap<LayerId, Option<LayerId>> = HashMap::new();
    if !masters.is_empty() {
        for tr in anim.tracks().filter(|t| t.has_active_expression()) {
            let m = *master_of_layer
                .entry(tr.layer)
                .or_insert_with(|| master_of(doc, &masters, tr.layer));
            if let Some(m) = m
                && !local_names.contains_key(&m)
            {
                let kids = doc.layer(m).map_or(&[][..], |l| &l.children[..]);
                tree_order(doc, kids, &mut order);
                let mut map = HashMap::new();
                for &id in &order {
                    if let Some(l) = doc.layer(id) {
                        map.entry(l.name.as_str()).or_insert(id);
                    }
                }
                local_names.insert(m, map);
            }
        }
    }
    // Compile and tie every active expression.
    let mut items: Vec<Item> = Vec::new();
    for tr in anim
        .tracks()
        .filter(|t| t.has_active_expression() && t.enabled)
    {
        if items.len() >= MAX_EXPRESSIONS {
            break;
        }
        let text = tr.expression.as_deref().unwrap_or("");
        let shared = anim.expr.code(text, tr.prop);
        let code = match shared.as_ref() {
            Ok(c) => c,
            Err(e) => {
                plan.problems.push(Problem {
                    layer: tr.layer,
                    prop: tr.prop,
                    kind: ProblemKind::Syntax,
                    error: e.clone(),
                });
                continue;
            }
        };
        let mut layers = Vec::with_capacity(code.layers.len());
        let mut bad = None;
        let local = master_of_layer
            .get(&tr.layer)
            .copied()
            .flatten()
            .and_then(|m| local_names.get(&m));
        for sel in &code.layers {
            match resolve(doc, tr.layer, sel, local, &names) {
                Ok(id) => layers.push(id),
                Err(m) => {
                    bad = Some(m);
                    break;
                }
            }
        }
        let mut links = Vec::with_capacity(code.refs.len());
        if bad.is_none() {
            for r in &code.refs {
                let id = layers[r.layer as usize];
                if !prop::applies(doc, id, r.prop) {
                    let name = doc.layer(id).map_or("?", |l| l.name.as_str());
                    bad = Some(format!(
                        "the layer \"{name}\" has no property {}",
                        r.prop.id()
                    ));
                    break;
                }
                links.push(Link {
                    layer: id,
                    prop: r.prop,
                    dep: None,
                    track: anim.track_arc(id, r.prop),
                });
            }
        }
        if let Some(m) = bad {
            plan.problems.push(Problem {
                layer: tr.layer,
                prop: tr.prop,
                kind: ProblemKind::Link,
                error: ExprError {
                    line: 0,
                    col: 0,
                    msg: m,
                },
            });
            continue;
        }
        let places = layers
            .iter()
            .map(|&id| place(doc, id).unwrap_or((1.0, 1.0)))
            .collect();
        let Some(track) = anim.track_arc(tr.layer, tr.prop) else {
            continue;
        };
        items.push(Item {
            layer: tr.layer,
            prop: tr.prop,
            code: shared.clone(),
            track,
            links,
            places,
            seed: seed_of(tr.layer, tr.prop),
            memo_at: 0,
        });
    }
    // Dependencies: a link to a property with an expression must be worked out first.
    let mut by: Vec<(LayerId, Prop, u32)> = items
        .iter()
        .enumerate()
        .map(|(i, it)| (it.layer, it.prop, i as u32))
        .collect();
    by.sort_unstable();
    let find = |l: LayerId, p: Prop| {
        by.binary_search_by(|e| (e.0, e.1).cmp(&(l, p)))
            .ok()
            .map(|i| by[i].2)
    };
    let n = items.len();
    let mut indeg = vec![0usize; n];
    let mut users: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (i, it) in items.iter_mut().enumerate() {
        for l in &mut it.links {
            l.dep = find(l.layer, l.prop);
            if let Some(d) = l.dep {
                indeg[i] += 1;
                users[d as usize].push(i as u32);
            }
        }
    }
    // Kahn's algorithm, smallest index first so the order never depends on hashing.
    let mut ready: std::collections::BTreeSet<u32> =
        (0..n as u32).filter(|&i| indeg[i as usize] == 0).collect();
    let mut sorted: Vec<u32> = Vec::with_capacity(n);
    while let Some(i) = ready.pop_first() {
        sorted.push(i);
        for &u in &users[i as usize] {
            indeg[u as usize] -= 1;
            if indeg[u as usize] == 0 {
                ready.insert(u);
            }
        }
    }
    // What is left reads itself through others.
    let name = |id: LayerId| doc.layer(id).map_or("?".to_string(), |l| l.name.clone());
    let in_cycle: Vec<bool> = (0..n).map(|i| indeg[i] > 0).collect();
    for i in (0..n).filter(|&i| in_cycle[i]) {
        let it = &items[i];
        let others: Vec<String> = it
            .links
            .iter()
            .filter(|l| l.dep.is_some_and(|d| in_cycle[d as usize]))
            .map(|l| format!("\"{}\" {}", name(l.layer), l.prop.id()))
            .collect();
        plan.problems.push(Problem {
            layer: it.layer,
            prop: it.prop,
            kind: ProblemKind::Cycle,
            error: ExprError {
                line: 0,
                col: 0,
                msg: format!(
                    "a cycle: it reads {}, which in turn reads this property; the expression is off",
                    others.join(", ")
                ),
            },
        });
    }
    // Items in order, links pointing at their new places.
    let mut new_at = vec![u32::MAX; n];
    for (k, &i) in sorted.iter().enumerate() {
        new_at[i as usize] = k as u32;
    }
    let mut taken: Vec<Option<Item>> = items.into_iter().map(Some).collect();
    let mut memo = 0;
    for &i in &sorted {
        let Some(mut it) = taken[i as usize].take() else {
            continue;
        };
        for l in &mut it.links {
            l.dep = l.dep.map(|d| new_at[d as usize]);
        }
        it.memo_at = memo;
        memo += 2 + it.links.len();
        plan.items.push(it);
    }
    plan.memo_len = memo;
    plan.lookup = plan
        .items
        .iter()
        .enumerate()
        .map(|(i, it)| (it.layer, it.prop, i as u32))
        .collect();
    plan.lookup.sort_unstable();
    // The items inside each symbol master, in plan order.
    let mut clips: Vec<(LayerId, Vec<u32>)> = Vec::new();
    for (k, it) in plan.items.iter().enumerate() {
        let Some(m) = master_of_layer.get(&it.layer).copied().flatten() else {
            continue;
        };
        match clips.iter_mut().find(|c| c.0 == m) {
            Some(c) => c.1.push(k as u32),
            None => clips.push((m, vec![k as u32])),
        }
    }
    clips.sort_unstable_by_key(|c| c.0);
    plan.clips = clips;
    plan
}

/// The evaluation state of a pose, kept between poses (nothing is allocated once it has room).
#[derive(Clone, Debug, Default)]
pub struct Scratch {
    plan: Option<Arc<Plan>>,
    vals: Vec<Value>,
    done: Vec<bool>,
    memo: Vec<V>,
    memo_ok: Vec<bool>,
    inbuf: Vec<V>,
    /// Mistakes while running at the last pose: item, message.
    errors: Vec<(u32, &'static str)>,
    /// How many expressions were evaluated (not taken from the memo) at the last pose.
    pub evaluated: usize,
}

impl Scratch {
    pub fn clear(&mut self) {
        self.plan = None;
        self.errors.clear();
        self.evaluated = 0;
    }

    /// The value an expression gave a property at the last pose.
    pub fn value_of(&self, layer: LayerId, prop: Prop) -> Option<Value> {
        let plan = self.plan.as_ref()?;
        let i = plan.find(layer, prop)?;
        self.done
            .get(i)
            .copied()
            .unwrap_or(false)
            .then(|| self.vals[i])
    }

    /// The plan of the last pose (`None` when the document has no expressions).
    pub fn plan(&self) -> Option<&Arc<Plan>> {
        self.plan.as_ref()
    }

    /// Whether any expression gave a value at the last pose.
    pub fn active(&self) -> bool {
        self.plan.as_ref().is_some_and(|p| !p.items.is_empty())
    }

    /// The plan's problems and the mistakes while running at the last pose.
    pub fn problems(&self) -> Vec<Problem> {
        let Some(plan) = self.plan.as_ref() else {
            return Vec::new();
        };
        let mut out = plan.problems.clone();
        for &(i, m) in &self.errors {
            let it = &plan.items[i as usize];
            out.push(Problem {
                layer: it.layer,
                prop: it.prop,
                kind: ProblemKind::Run,
                error: ExprError {
                    line: 0,
                    col: 0,
                    msg: m.to_string(),
                },
            });
        }
        out
    }
}

/// A property's value when nothing animates it: the still transform channel, or the field.
fn still(doc: &Document, anim: &AnimData, layer: LayerId, p: Prop) -> Value {
    if p.is_transform() {
        let parts = anim
            .xf_base(layer)
            .or_else(|| xform::current_parts(doc, layer, xform::default_anchor(doc, layer)));
        let Some(x) = parts else {
            return [0.0; 4];
        };
        return match p {
            Prop::Anchor => [x.anchor[0], x.anchor[1], 0.0, 0.0],
            Prop::Position => [x.position[0], x.position[1], 0.0, 0.0],
            Prop::Scale => [x.scale[0], x.scale[1], 0.0, 0.0],
            Prop::Rotation => [x.rotation, 0.0, 0.0, 0.0],
            _ => [x.skew, 0.0, 0.0, 0.0],
        };
    }
    prop::read(doc, layer, p).unwrap_or([0.0; 4])
}

/// A result shaped for property `p`: a number fills every channel (a grey for a colour, which
/// keeps its alpha), a short list is completed from `keyed`.
fn shape(v: V, keyed: Value, p: Prop) -> Value {
    let dims = p.dims();
    let mut out = keyed;
    if v.n == 1 {
        let colour = dims == 4;
        for (d, o) in out.iter_mut().enumerate().take(dims) {
            if !(colour && d == 3) {
                *o = v.v[0];
            }
        }
    } else {
        let n = (v.n as usize).min(dims);
        out[..n].copy_from_slice(&v.v[..n]);
    }
    p.clamp(out)
}

/// Works out every expression of `doc` at `t` (in dependency order) into `scratch`.
pub fn stage(doc: &Document, anim: &AnimData, t: Time, scratch: &mut Scratch) {
    scratch.errors.clear();
    scratch.evaluated = 0;
    if !anim.has_expressions() {
        scratch.plan = None;
        return;
    }
    let plan = anim.expr_plan(doc);
    let fresh = !scratch.plan.as_ref().is_some_and(|p| Arc::ptr_eq(p, &plan));
    if fresh {
        let n = plan.items.len();
        scratch.vals.clear();
        scratch.vals.resize(n, [0.0; 4]);
        scratch.done.clear();
        scratch.done.resize(n, false);
        scratch.memo.clear();
        scratch.memo.resize(plan.memo_len, V::ZERO);
        scratch.memo_ok.clear();
        scratch.memo_ok.resize(n, false);
        scratch.plan = Some(plan.clone());
    }
    let budget = Cell::new(0);
    let world = World::new(doc, anim, &plan, &budget);
    for (i, it) in plan.items.iter().enumerate() {
        scratch.done[i] = false;
        let lt = local_at(doc, anim, it.layer, t);
        let dims = it.prop.dims();
        let keyed = it
            .track
            .value_at(lt)
            .unwrap_or_else(|| still(doc, anim, it.layer, it.prop));
        // Inputs: the values of what it reads.
        scratch.inbuf.clear();
        for l in &it.links {
            let v = match l.dep {
                Some(d) if scratch.done[d as usize] => scratch.vals[d as usize],
                _ => keyed_link(doc, anim, l, local_at(doc, anim, l.layer, t)),
            };
            scratch.inbuf.push(V::of(v, l.prop.dims()));
        }
        let code = it.code();
        let value = V::of(keyed, dims);
        let tv = V::num(if code.uses_time { lt.seconds() } else { 0.0 });
        // The same inputs give the same value: skip it.
        let m = it.memo_at;
        let same = !fresh
            && scratch.memo_ok[i]
            && scratch.memo[m].same(&tv)
            && scratch.memo[m + 1].same(&value)
            && scratch
                .inbuf
                .iter()
                .zip(&scratch.memo[m + 2..])
                .all(|(a, b)| a.same(b));
        if same {
            scratch.done[i] = true;
            continue;
        }
        scratch.evaluated += 1;
        let out = match run_item(it, lt.seconds(), keyed, &scratch.inbuf, &world) {
            Ok(v) => v,
            Err(e) => {
                scratch.errors.push((i as u32, e));
                keyed
            }
        };
        scratch.vals[i] = out;
        scratch.done[i] = true;
        scratch.memo[m] = tv;
        scratch.memo[m + 1] = value;
        for (k, v) in scratch.inbuf.iter().enumerate() {
            scratch.memo[m + 2 + k] = *v;
        }
        scratch.memo_ok[i] = true;
    }
}

/// How deep `valueAtTime` and `key` follow expressions that read other expressions at other
/// times; deeper ones read keys.
pub const MAX_NEST: u8 = 4;

/// Everything an evaluation reads besides its own inputs: the document, the animation, the plan
/// (for `valueAtTime` and `key` on properties that have expressions of their own) and a step
/// budget the nested evaluations share. Lives on the stack.
#[derive(Clone, Copy)]
pub struct World<'a> {
    doc: &'a Document,
    anim: &'a AnimData,
    plan: &'a Plan,
    fps: f64,
    duration: f64,
    comp: (f64, f64),
    num_layers: f64,
    depth: u8,
    budget: &'a Cell<usize>,
}

impl<'a> World<'a> {
    pub fn new(
        doc: &'a Document,
        anim: &'a AnimData,
        plan: &'a Plan,
        budget: &'a Cell<usize>,
    ) -> World<'a> {
        let (cw, ch) = doc.canvas_size();
        World {
            doc,
            anim,
            plan,
            fps: anim.setup.fps.as_f64(),
            duration: anim.setup.duration.seconds(),
            comp: (cw as f64, ch as f64),
            num_layers: doc.roots().len() as f64,
            depth: 0,
            budget,
        }
    }

    /// Takes one step of the shared budget; false when it is used up.
    pub(super) fn spend(&self) -> bool {
        let b = self.budget.get();
        if b == 0 {
            return false;
        }
        self.budget.set(b - 1);
        true
    }

    /// The value item `d` gives at `secs` seconds (the item's own time), what it reads taken
    /// at that time too. `None` when the nesting is too deep or the budget is used up.
    pub(super) fn value_at(&self, d: u32, secs: f64) -> Option<Value> {
        if self.depth >= MAX_NEST || !self.spend() {
            return None;
        }
        let it = self.plan.items.get(d as usize)?;
        let t = Time::from_seconds(secs);
        let keyed = it
            .track
            .value_at(t)
            .unwrap_or_else(|| still(self.doc, self.anim, it.layer, it.prop));
        let inner = World {
            depth: self.depth + 1,
            ..*self
        };
        let mut refs = [V::ZERO; super::MAX_REFS];
        let n = it.links.len().min(super::MAX_REFS);
        for (k, l) in it.links[..n].iter().enumerate() {
            // Items depend only on earlier ones, so this always ends.
            let v = l
                .dep
                .and_then(|dd| inner.value_at(dd, secs))
                .unwrap_or_else(|| keyed_link(self.doc, self.anim, l, t));
            refs[k] = V::of(v, l.prop.dims());
        }
        Some(run_item(it, secs, keyed, &refs[..n], &inner).unwrap_or(keyed))
    }
}

/// Runs item `it` at `secs` seconds of its own time with keyed value `keyed` and the values
/// `refs` of what it reads; the result shaped for its property.
fn run_item(
    it: &Item,
    secs: f64,
    keyed: Value,
    refs: &[V],
    w: &World,
) -> Result<Value, &'static str> {
    let dims = it.prop.dims();
    w.budget.set(if w.depth == 0 {
        super::MAX_STEPS
    } else {
        w.budget.get()
    });
    let env = Env {
        t: secs,
        fps: w.fps,
        duration: w.duration,
        comp: w.comp,
        num_layers: w.num_layers,
        value: V::of(keyed, dims),
        dims,
        keys: &it.track.keys,
        spatial: it.prop.spatial(),
        refs,
        links: &it.links,
        places: &it.places,
        seed: it.seed,
        world: Some(w),
    };
    eval::run(it.code(), &env).map(|v| shape(v, keyed, it.prop))
}

/// The value of a linked property from its keys at `t`, else its still value.
fn keyed_link(doc: &Document, anim: &AnimData, l: &Link, t: Time) -> Value {
    match &l.track {
        Some(tr) if tr.enabled => tr
            .value_at(t)
            .unwrap_or_else(|| still(doc, anim, l.layer, l.prop)),
        _ => still(doc, anim, l.layer, l.prop),
    }
}

/// The time `layer`'s tracks are read at when the document is at `t`.
fn local_at(doc: &Document, anim: &AnimData, layer: LayerId, t: Time) -> Time {
    crate::anim::clip::local_time(doc, anim, layer, t)
}

/// Pairs the items `want` picks, and every item they read through others, for evaluation:
/// `need[i]` (items only depend on earlier ones, so one pass from the end is enough).
fn close_needs(plan: &Plan, need: &mut Vec<bool>, want: impl Fn(&Item) -> bool) -> bool {
    need.clear();
    need.extend(plan.items.iter().map(&want));
    let mut any = false;
    for i in (0..plan.items.len()).rev() {
        if !need[i] {
            continue;
        }
        any = true;
        for l in &plan.items[i].links {
            if let Some(d) = l.dep {
                need[d as usize] = true;
            }
        }
    }
    any
}

/// Expression values of a chosen part of the plan at several times (sub-frames of motion blur,
/// samples of a curve). Nothing is allocated once it has room.
#[derive(Clone, Debug, Default)]
pub struct Frames {
    plan: Option<Arc<Plan>>,
    need: Vec<bool>,
    n: usize,
    vals: Vec<Value>,
    done: Vec<bool>,
    inbuf: Vec<V>,
}

impl Frames {
    /// Chooses the items `want` picks (and what they read) for `slots` times; false when there
    /// is nothing to work out.
    pub fn prepare(
        &mut self,
        plan: &Arc<Plan>,
        slots: usize,
        want: impl Fn(&Item) -> bool,
    ) -> bool {
        if !close_needs(plan, &mut self.need, want) {
            self.plan = None;
            return false;
        }
        let n = plan.items.len();
        self.n = n;
        self.vals.resize(n * slots, [0.0; 4]);
        self.done.clear();
        self.done.resize(n * slots, false);
        self.plan = Some(plan.clone());
        true
    }

    /// Works out the chosen items at document time `t` into slot `k`.
    pub fn stage_slot(&mut self, doc: &Document, anim: &AnimData, k: usize, t: Time) {
        let Some(plan) = self.plan.clone() else {
            return;
        };
        let base = k * self.n;
        if base + self.n > self.vals.len() {
            return;
        }
        let budget = Cell::new(0);
        let world = World::new(doc, anim, &plan, &budget);
        for (i, it) in plan.items.iter().enumerate() {
            if !self.need[i] {
                continue;
            }
            self.done[base + i] = false;
            let lt = local_at(doc, anim, it.layer, t);
            let keyed = it
                .track
                .value_at(lt)
                .unwrap_or_else(|| still(doc, anim, it.layer, it.prop));
            self.inbuf.clear();
            for l in &it.links {
                let v = match l.dep {
                    Some(d) if self.done[base + d as usize] => self.vals[base + d as usize],
                    _ => keyed_link(doc, anim, l, local_at(doc, anim, l.layer, t)),
                };
                self.inbuf.push(V::of(v, l.prop.dims()));
            }
            self.vals[base + i] =
                run_item(it, lt.seconds(), keyed, &self.inbuf, &world).unwrap_or(keyed);
            self.done[base + i] = true;
        }
    }

    /// The value an expression gave a property in slot `k`.
    pub fn value_of(&self, k: usize, layer: LayerId, prop: Prop) -> Option<Value> {
        let plan = self.plan.as_ref()?;
        let i = k * self.n + plan.find(layer, prop)?;
        self.done
            .get(i)
            .copied()
            .unwrap_or(false)
            .then(|| self.vals[i])
    }
}

/// Expression values inside one symbol instance (a precomp clip): the master's expressions
/// worked out at the instance's own clock, the layers they name inside the master read from
/// the instance's copies. Nothing is allocated once it has room.
#[derive(Clone, Debug, Default)]
pub struct ClipScratch {
    active: bool,
    plan: Option<Arc<Plan>>,
    master: Option<LayerId>,
    /// (master layer, its copy in the instance, the copy's local time), sorted by master layer.
    pairs: Vec<(LayerId, LayerId, Time)>,
    vals: Vec<Value>,
    done: Vec<bool>,
    inbuf: Vec<V>,
}

impl ClipScratch {
    /// Whether the instance staged last has expressions.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// The value an expression of master layer `layer` gives inside the instance.
    pub fn value_of(&self, layer: LayerId, prop: Prop) -> Option<Value> {
        if !self.active {
            return None;
        }
        let i = self.plan.as_ref()?.find(layer, prop)?;
        self.done
            .get(i)
            .copied()
            .unwrap_or(false)
            .then(|| self.vals[i])
    }

    fn pair(&self, layer: LayerId) -> Option<(LayerId, Time)> {
        let i = self.pairs.binary_search_by(|p| p.0.cmp(&layer)).ok()?;
        Some((self.pairs[i].1, self.pairs[i].2))
    }
}

/// The master layers below `src` and their copies below `copy` (matched by position), with
/// the local times `pose_copies` gives them. Nested instances are not walked into: they are
/// clips of their own.
fn walk_pairs(
    doc: &Document,
    anim: &AnimData,
    copy: LayerId,
    src: LayerId,
    t: Time,
    depth: usize,
    out: &mut Vec<(LayerId, LayerId, Time)>,
) {
    if depth > crate::anim::clip::MAX_TREE_DEPTH {
        return;
    }
    let n = match (doc.layer(copy), doc.layer(src)) {
        (Some(a), Some(b)) => a.children.len().min(b.children.len()),
        _ => return,
    };
    let len = anim.setup.duration;
    for k in 0..n {
        let (Some(c), Some(m)) = (
            doc.layer(copy).and_then(|l| l.children.get(k).copied()),
            doc.layer(src).and_then(|l| l.children.get(k).copied()),
        ) else {
            break;
        };
        let map = anim.time_map(c).or_else(|| anim.time_map(m));
        let tc = map.map_or(t, |mp| mp.local(t, len));
        out.push((m, c, tc));
        let group = doc
            .layer(c)
            .is_some_and(|l| l.kind == crate::layer::LayerKind::Group);
        if group && doc.instance_symbol(m).is_none() {
            walk_pairs(doc, anim, c, m, tc, depth + 1, out);
        }
    }
}

/// A property's value in the comp at document time `t`: its expression's value from the pose
/// (`main`), else its keys at its own time, else its still value.
fn comp_value(
    doc: &Document,
    anim: &AnimData,
    main: &Scratch,
    layer: LayerId,
    prop: Prop,
    t: Time,
) -> Value {
    if let Some(v) = main.value_of(layer, prop) {
        return v;
    }
    match anim.track(layer, prop) {
        Some(tr) if tr.enabled => tr
            .value_at(local_at(doc, anim, layer, t))
            .unwrap_or_else(|| still(doc, anim, layer, prop)),
        _ => still(doc, anim, layer, prop),
    }
}

/// Works out the expressions of symbol master `master` inside instance `inst`, whose clock
/// shows `t_inst` while the document is at `t`, into `out` (`out.is_active()` false when the
/// master has none). Inside the clip `time` is the copy's own time and the layers the
/// expressions name inside the master are the instance's copies; layers outside the master
/// give their values in the comp (`main`, the pose's expressions).
#[allow(clippy::too_many_arguments)]
pub fn stage_clip(
    doc: &Document,
    anim: &AnimData,
    inst: LayerId,
    master: LayerId,
    t_inst: Time,
    t: Time,
    main: &Scratch,
    out: &mut ClipScratch,
) {
    // Forget the values of the instance staged before.
    if let (Some(p), Some(m)) = (out.plan.as_ref(), out.master) {
        for &i in p.clip_items(m) {
            if let Some(d) = out.done.get_mut(i as usize) {
                *d = false;
            }
        }
    }
    out.active = false;
    out.master = None;
    let Some(plan) = main.plan.clone() else {
        return;
    };
    if plan.clip_items(master).is_empty() {
        return;
    }
    if !out.plan.as_ref().is_some_and(|p| Arc::ptr_eq(p, &plan)) {
        let n = plan.items.len();
        out.vals.clear();
        out.vals.resize(n, [0.0; 4]);
        out.done.clear();
        out.done.resize(n, false);
        out.plan = Some(plan.clone());
    }
    out.master = Some(master);
    out.pairs.clear();
    walk_pairs(doc, anim, inst, master, t_inst, 1, &mut out.pairs);
    out.pairs.sort_unstable_by_key(|p| p.0);
    let budget = Cell::new(0);
    let world = World::new(doc, anim, &plan, &budget);
    for &i in plan.clip_items(master) {
        let i = i as usize;
        let it = &plan.items[i];
        let Some((_, tc)) = out.pair(it.layer) else {
            continue;
        };
        let keyed = it
            .track
            .value_at(tc)
            .unwrap_or_else(|| still(doc, anim, it.layer, it.prop));
        out.inbuf.clear();
        for l in &it.links {
            let v = if l.layer == master {
                // The master group stands for the instance.
                comp_value(doc, anim, main, inst, l.prop, t)
            } else if let Some((_, tl)) = out.pair(l.layer) {
                match l.dep {
                    Some(d) if out.done[d as usize] => out.vals[d as usize],
                    _ => keyed_link(doc, anim, l, tl),
                }
            } else {
                comp_value(doc, anim, main, l.layer, l.prop, t)
            };
            out.inbuf.push(V::of(v, l.prop.dims()));
        }
        out.vals[i] = run_item(it, tc.seconds(), keyed, &out.inbuf, &world).unwrap_or(keyed);
        out.done[i] = true;
    }
    out.active = true;
}

/// Most curves kept per version of an animation (`AnimData::expr_curve`).
const MAX_CURVES: usize = 24;

/// A sampled expression curve: (seconds, value) per sample.
pub type Curve = Arc<Vec<(f64, Value)>>;

/// What a kept curve was sampled for: plan key, layer, property, start and end (bits), count.
type CurveKey = ((u64, u64), LayerId, Prop, u64, u64, usize);

impl AnimData {
    /// The values the expression of `layer`'s `prop` gives at `n` document times evenly spread
    /// over `t0..t1` seconds (what the pose shows there), for drawing its curve. `None` when it
    /// has no expression that works. Kept for this version of the animation and layer tree, so
    /// drawing it every frame costs nothing; at most 4096 samples.
    pub fn expr_curve(
        &self,
        doc: &Document,
        layer: LayerId,
        prop: Prop,
        t0: f64,
        t1: f64,
        n: usize,
    ) -> Option<Curve> {
        if !self.has_expressions() || !(t0.is_finite() && t1.is_finite()) {
            return None;
        }
        let plan = self.expr_plan(doc);
        let at = plan.find(layer, prop)?;
        let n = n.clamp(2, 4096);
        let key: CurveKey = (plan.key, layer, prop, t0.to_bits(), t1.to_bits(), n);
        {
            let kept = self.expr.curves.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, c)) = kept.iter().find(|(k, _)| *k == key) {
                return Some(c.clone());
            }
        }
        let mut frames = Frames::default();
        if !frames.prepare(&plan, 1, |it| it.layer == layer && it.prop == prop) {
            return None;
        }
        let mut out = Vec::with_capacity(n);
        for k in 0..n {
            let s = t0 + (t1 - t0) * k as f64 / (n - 1) as f64;
            frames.stage_slot(doc, self, 0, Time::from_seconds(s));
            let i = at;
            let v = if frames.done[i] {
                frames.vals[i]
            } else {
                continue;
            };
            out.push((s, v));
        }
        let c: Curve = Arc::new(out);
        let mut kept = self.expr.curves.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= MAX_CURVES {
            kept.remove(0);
        }
        kept.push((key, c.clone()));
        Some(c)
    }
}

/// Every problem of `doc`'s expressions at `t` (mistakes, missing layers, cycles, and
/// mistakes while running at that time).
pub fn diagnose(doc: &Document, t: Time) -> Vec<Problem> {
    let anim = doc.anim_arc();
    let mut s = Scratch::default();
    stage(doc, &anim, t, &mut s);
    if s.plan.is_none() && anim.has_expressions() {
        return anim.expr_plan(doc).problems.clone();
    }
    s.problems()
}
