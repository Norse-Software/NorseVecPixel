//! The arrangement of the panels on the right: the default, saving and restoring it, and the
//! Window menu's show/hide/reset requests. Panels are dragged around by `egui_dock` itself
//! (drag a tab onto another group, or to a group's edge to split it).

use std::path::{Path, PathBuf};

use egui_dock::{DockState, NodeIndex};

use crate::panels::Tab;

/// A change to the panel arrangement asked for by the Window menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelRequest {
    /// Show the panel if it is hidden, hide it if it is showing.
    Toggle(Tab),
    /// Back to the default arrangement with every panel.
    Reset,
    /// Bring the panel to the front, opening it if it is hidden.
    Show(Tab),
    /// Close every panel of the group the panel is in.
    CloseGroupOf(Tab),
    /// The Export persona was chosen (true) or left (false): the Export panel gets a group of
    /// its own at the top and the Color group folds, and back.
    ExportPersona(bool),
}

/// Largest layout file read; anything bigger is not ours.
const MAX_FILE: u64 = 256 * 1024;

/// The panels of the default arrangement, group by group from the top. A group holds no more
/// tabs than its strip shows at the default width, so no title is cut; the panels that are not
/// listed (`HIDDEN_BY_DEFAULT`) open from the Window menu (Export also with its persona).
pub const DEFAULT_GROUPS: [&[Tab]; 4] = [
    &[Tab::Color, Tab::Swatches, Tab::Palette],
    &[Tab::Layers, Tab::Channels, Tab::Brushes],
    &[Tab::Transform, Tab::Shape, Tab::Stroke],
    &[Tab::Appearance, Tab::Artboards, Tab::History],
];

/// Panels that start closed in the default arrangement.
#[cfg(test)]
pub const HIDDEN_BY_DEFAULT: [Tab; 5] = [
    Tab::Navigator,
    Tab::Histogram,
    Tab::Symbols,
    Tab::Styles,
    Tab::Export,
];

/// Most tabs a default group holds.
#[cfg(test)]
pub const MAX_DEFAULT_TABS: usize = 3;

pub fn default_dock() -> DockState<Tab> {
    let [colour, layers, transform, rest] = DEFAULT_GROUPS;
    let mut dock = DockState::new(colour.to_vec());
    let tree = dock.main_surface_mut();
    let [_, layers] = tree.split_below(NodeIndex::root(), 0.32, layers.to_vec());
    let [_, transform] = tree.split_below(layers, 0.52, transform.to_vec());
    let [_, rest] = tree.split_below(transform, 0.55, rest.to_vec());
    // The last group (Appearance, Pages, History) starts folded to its tab strip: four open
    // groups do not fit an ordinary window without cutting into the panels and leaving Layers
    // only a couple of rows. Its strip still shows the three titles; a click on its fold
    // arrow or a title opens it.
    fold_leaf(tree, rest);
    dock
}

/// The default groups that start folded (by their first tab).
#[cfg(test)]
pub const FOLDED_BY_DEFAULT: [Tab; 1] = [Tab::Appearance];

/// Folds the leaf at `index` to its tab strip, as egui_dock's fold button does (the counts of
/// folded leaves in every split above it are kept in step).
fn fold_leaf(tree: &mut egui_dock::Tree<Tab>, index: NodeIndex) {
    set_folded(tree, index, true);
}

/// Folds or opens the leaf at `index` and keeps the splits above it in step.
fn set_folded(tree: &mut egui_dock::Tree<Tab>, index: NodeIndex, folded: bool) {
    if let egui_dock::Node::Leaf(leaf) = &mut tree[index] {
        leaf.collapsed = folded;
    } else {
        return;
    }
    let mut at = index;
    while let Some(parent) = at.parent() {
        let (l, r) = (&tree[parent.left()], &tree[parent.right()]);
        let (lc, rc) = (l.collapsed_leaf_count(), r.collapsed_leaf_count());
        let both = l.is_collapsed() && r.is_collapsed();
        let horizontal = tree[parent].is_horizontal();
        let node = &mut tree[parent];
        node.set_collapsed_leaf_count(if horizontal { lc.max(rc) } else { lc + rc });
        node.set_collapsed(both);
        at = parent;
    }
}

const CLICKED_TABS: &str = "dock_clicked_tabs";

/// Notes that a tab's title was clicked this frame (from `TabViewer::on_tab_button`).
pub fn note_tab_click(ctx: &egui::Context, tab: Tab) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Tab>>(egui::Id::new(CLICKED_TABS))
            .push(tab)
    });
}

/// What a tab's title did this frame (from `TabViewer::on_tab_button`): its place is noted for
/// the underline, and a click on it (or Enter or Space while it has the keyboard, which egui_dock
/// also takes as choosing it) is noted for `unfold_clicked`, so the first click on any title of
/// a folded group, the open one included, opens the group.
pub fn note_tab_response(response: &egui::Response, tab: Tab) {
    let ctx = &response.ctx;
    note_tab_rect(ctx, tab, response.rect);
    #[cfg(test)]
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(Tab, egui::Id)>>(egui::Id::new("test_dock_tab_ids"))
            .push((tab, response.id))
    });
    let keyed = response.has_focus()
        && ctx.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
    if response.clicked() || keyed {
        note_tab_click(ctx, tab);
    }
}

const FOLDED_ACTIVE: &str = "dock_folded_active";

/// A folded group as `unfold_clicked` saw it: node index, its tabs (sorted) and the open tab.
type FoldedActive = (usize, Vec<Tab>, Tab);

fn folded_active(dock: &DockState<Tab>) -> Vec<FoldedActive> {
    dock.main_surface()
        .iter()
        .enumerate()
        .filter_map(|(i, n)| match n {
            egui_dock::Node::Leaf(l) if l.collapsed => {
                let mut tabs = l.tabs.clone();
                tabs.sort_by_key(|t| t.name());
                l.tabs.get(l.active.0).map(|a| (i, tabs, *a))
            }
            _ => None,
        })
        .collect()
}

/// A click on a title of a folded group opens the group (egui_dock only opens it from its fold
/// arrow, and a folded group's titles look like ones that can be opened). A folded group whose
/// open tab changed since the last frame opens too: egui_dock also makes a tab the open one
/// when a press on it moved a few points and was let go on its own strip (a "drag" that is no
/// click, so the group used to show the chosen title and stay folded).
pub fn unfold_clicked(ctx: &egui::Context, dock: &mut DockState<Tab>) {
    let clicked: Vec<Tab> = ctx
        .data_mut(|d| d.remove_temp(egui::Id::new(CLICKED_TABS)))
        .unwrap_or_default();
    for tab in clicked {
        unfold_group_of(dock, tab);
    }
    let id = egui::Id::new(FOLDED_ACTIVE);
    let before: Option<Vec<FoldedActive>> = ctx.data(|d| d.get_temp(id));
    if let Some(before) = before {
        for (i, tabs, active) in folded_active(dock) {
            if before
                .iter()
                .any(|(j, t, a)| *j == i && *t == tabs && *a != active)
            {
                unfold_group_of(dock, active);
            }
        }
    }
    let now = folded_active(dock);
    ctx.data_mut(|d| d.insert_temp(id, now));
}

/// Opens the folded group that holds `tab` in the main area, if it is folded.
pub fn unfold_group_of(dock: &mut DockState<Tab>, tab: Tab) {
    let tree = dock.main_surface_mut();
    let found = tree.iter().position(|n| match n {
        egui_dock::Node::Leaf(leaf) => leaf.collapsed && leaf.tabs.contains(&tab),
        _ => false,
    });
    if let Some(i) = found {
        set_folded(tree, NodeIndex(i), false);
    }
}

/// Folds the group that holds `tab` in the main area, as its fold arrow does (tests).
#[cfg(test)]
pub fn fold_group_of(dock: &mut DockState<Tab>, tab: Tab) {
    let tree = dock.main_surface_mut();
    let found = tree.iter().position(|n| match n {
        egui_dock::Node::Leaf(leaf) => !leaf.collapsed && leaf.tabs.contains(&tab),
        _ => false,
    });
    if let Some(i) = found {
        set_folded(tree, NodeIndex(i), true);
    }
}

pub fn default_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel").join("layout.cbor"))
}

/// The saved arrangement, or `None` if there is none or it cannot be used (then the default
/// is used). A layout that lost panels is fine: they come back through the Window menu.
pub fn load(path: Option<&Path>) -> Option<DockState<Tab>> {
    let path = path?;
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    from_bytes(&bytes)
}

/// A layout from its CBOR bytes (the layout file or a workspace), or `None` if they are not one
/// or it has no panel at all.
pub fn from_bytes(bytes: &[u8]) -> Option<DockState<Tab>> {
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    let dock: DockState<Tab> = ciborium::from_reader(bytes).ok()?;
    // A layout without a single panel would leave an empty strip; start fresh instead.
    let any = dock.iter_all_tabs().next().is_some();
    any.then_some(dock)
}

/// The arrangement as the bytes that are saved (CBOR: the panel sizes are not known until the
/// first frame has been drawn, and JSON cannot hold those "not a number" values).
pub fn serialize(dock: &DockState<Tab>) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    ciborium::into_writer(dock, &mut out).ok()?;
    Some(out)
}

/// Writes `bytes` to the layout file (atomically), creating its folder. Failure is silent: the
/// layout is a convenience.
pub fn save(path: Option<&Path>, bytes: &[u8]) {
    let Some(path) = path else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("cbor.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

pub fn is_open(dock: &DockState<Tab>, tab: Tab) -> bool {
    dock.find_tab(&tab).is_some()
}

/// Carries out a Window menu request.
pub fn apply(dock: &mut DockState<Tab>, request: PanelRequest) {
    match request {
        PanelRequest::Reset => *dock = default_dock(),
        PanelRequest::CloseGroupOf(tab) => {
            if let Some(path) = dock.find_tab(&tab) {
                let group: Vec<Tab> = dock[path.surface][path.node]
                    .tabs()
                    .map(<[Tab]>::to_vec)
                    .unwrap_or_default();
                // Never close everything: the Window menu would be the only way back.
                if group.len() < dock.iter_all_tabs().count() {
                    for t in group {
                        if let Some(location) = dock.find_tab(&t) {
                            dock.remove_tab(location);
                        }
                    }
                }
            }
        }
        PanelRequest::ExportPersona(on) => export_persona(dock, on),
        PanelRequest::Show(tab) => {
            if let Some(location) = dock.find_tab(&tab) {
                let _ = dock.set_active_tab(location);
                unfold_group_of(dock, tab);
            } else {
                push_to_roomy_leaf(dock, tab, false);
                unfold_group_of(dock, tab);
            }
        }
        PanelRequest::Toggle(tab) => {
            // A panel in a folded group or behind another tab of its group is not in view: the
            // menu brings it forward (closing it was a surprise: Window > Appearance removed
            // the folded Appearance tab instead of showing it).
            let hidden = dock
                .find_tab(&tab)
                .is_some_and(|p| match &dock[p.surface][p.node] {
                    egui_dock::Node::Leaf(leaf) => leaf.collapsed || leaf.active != p.tab,
                    _ => false,
                });
            if hidden {
                apply(dock, PanelRequest::Show(tab));
            } else if let Some(location) = dock.find_tab(&tab) {
                // Never close the last panel: the menu would be the only way back.
                if dock.iter_all_tabs().count() > 1 {
                    dock.remove_tab(location);
                }
            } else {
                // The panel goes into the group last used, which may be folded (the fourth
                // group): it opens, so the panel asked for shows (`fold_least_used` then folds
                // the group used least when the column cannot hold them all).
                push_to_roomy_leaf(dock, tab, true);
                unfold_group_of(dock, tab);
            }
        }
    }
}

/// The most tabs a group gets from the Window menu: a fifth title in a group of a narrow dock
/// leaves every title only a letter or two (`fit_tab_titles`).
pub const ROOMY_GROUP_TABS: usize = 4;

/// Puts a panel that is not in the dock into the group last used (`focused`) or the first
/// group, unless that group already holds `ROOMY_GROUP_TABS` tabs: then it goes into the group
/// of the main area with the fewest tabs (the first of them), so no strip gets crowded. A group
/// in a separate window keeps egui_dock's own rule.
fn push_to_roomy_leaf(dock: &mut DockState<Tab>, tab: Tab, focused: bool) {
    let main = egui_dock::SurfaceIndex::main();
    let leaves: Vec<(NodeIndex, usize)> = dock
        .main_surface()
        .iter()
        .enumerate()
        .filter_map(|(i, n)| match n {
            egui_dock::Node::Leaf(l) => Some((NodeIndex(i), l.tabs.len())),
            _ => None,
        })
        .collect();
    let preferred = if focused {
        match dock.focused_leaf() {
            Some(path) if path.surface == main => leaves.iter().find(|(n, _)| *n == path.node),
            Some(_) => None,
            None => leaves.first(),
        }
    } else {
        leaves.first()
    };
    let roomiest = leaves.iter().min_by_key(|(_, count)| *count);
    match (preferred, roomiest) {
        (Some(&(_, count)), Some(&(node, fewest)))
            if count >= ROOMY_GROUP_TABS && fewest < count =>
        {
            if let egui_dock::Node::Leaf(leaf) = &mut dock.main_surface_mut()[node] {
                leaf.append_tab(tab);
            }
            dock.set_focused_node_and_surface(egui_dock::NodePath {
                surface: main,
                node,
            });
        }
        _ if focused => dock.push_to_focused_leaf(tab),
        _ => dock.push_to_first_leaf(tab),
    }
}

/// The Export persona's panels: entering it puts the Export panel in a group of its own above
/// the others (a group of the default arrangement has no room for a fourth title) and folds the
/// Color group, which that persona hardly needs; leaving it closes that group again and opens
/// the Color group. An Export panel the person put somewhere else is only brought to the front.
fn export_persona(dock: &mut DockState<Tab>, on: bool) {
    let alone = |dock: &DockState<Tab>| {
        dock.main_surface().iter().any(|n| match n {
            egui_dock::Node::Leaf(l) => l.tabs.as_slice() == [Tab::Export],
            _ => false,
        })
    };
    if on {
        if let Some(location) = dock.find_tab(&Tab::Export) {
            let _ = dock.set_active_tab(location);
            unfold_group_of(dock, Tab::Export);
            return;
        }
        let tree = dock.main_surface_mut();
        if tree.is_empty() {
            dock.push_to_first_leaf(Tab::Export);
            return;
        }
        tree.split_above(NodeIndex::root(), 0.4, vec![Tab::Export]);
        if let Some((index, false)) = leaf_of(dock, Tab::Color) {
            set_folded(dock.main_surface_mut(), index, true);
        }
    } else if alone(dock) {
        if let Some(location) = dock.find_tab(&Tab::Export) {
            dock.remove_tab(location);
        }
        unfold_group_of(dock, Tab::Color);
    }
}

/// Moves item `from` of `items` so that it ends up at slot `to` (0..=len, the slot BEFORE the
/// item that stands there now).
pub fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from >= items.len() {
        return;
    }
    let item = items.remove(from);
    let at = if from < to { to - 1 } else { to };
    items.insert(at.min(items.len()), item);
}

/// The slot (0..=n) a pointer at `y` falls in among stacked boxes with these centres.
pub fn slot_at(centres: &[f32], y: f32) -> usize {
    centres.iter().filter(|c| **c < y).count()
}

/// Remembers how high the content of `tab` was when it was last drawn (points, without the
/// group's tab strip and body margins). `fit_groups` gives each group the height it needs.
pub fn note_need(ctx: &egui::Context, tab: Tab, height: f32) {
    if height.is_finite() && height >= 0.0 {
        ctx.data_mut(|d| d.insert_temp(need_id(tab), height));
    }
}

fn need_id(tab: Tab) -> egui::Id {
    egui::Id::new(("panel_content_height", tab))
}

/// How many layer rows the dock keeps showing when a group is opened in a dock high enough for
/// its usual groups (`fold_least_used`).
pub const KEEP_LAYER_ROWS: usize = 6;

const KEEP_NEED: &str = "layers_keep_need";

/// Notes the content height the Layers panel needs to show `KEEP_LAYER_ROWS` rows (or all of
/// them when it has fewer).
pub fn note_keep_need(ctx: &egui::Context, height: f32) {
    if height.is_finite() && height >= 0.0 {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(KEEP_NEED), height));
    }
}

fn keep_need(ctx: &egui::Context) -> Option<f32> {
    ctx.data(|d| d.get_temp(egui::Id::new(KEEP_NEED)))
}

/// The content height of `tab` from the last frame it was drawn in.
pub fn content_need(ctx: &egui::Context, tab: Tab) -> Option<f32> {
    ctx.data(|d| d.get_temp(need_id(tab)))
}

const STABLE_NEEDS: &str = "dock_stable_needs";

/// The heights the fitting keeps for the open panels of the groups that do not stretch: the
/// tallest each was measured at since it became the open tab of its group (after its first
/// frames), with the dock height they were kept for.
#[derive(Clone, Debug, Default)]
struct StableNeeds {
    dock_height: f32,
    /// Open tab, height kept, frames it has been open.
    tabs: Vec<(Tab, f32, u32)>,
}

/// Frames after a panel became the open tab of its group in which its height still follows
/// what it measures (the first frames of a panel are not always its real height).
const SETTLE_FRAMES: u32 = 3;

/// Lets the fitting forget the height it kept for `tab` (a panel that changed what it shows
/// for a reason of its own, such as Free Transform starting in the Transform panel).
pub fn reset_need(ctx: &egui::Context, tab: Tab) {
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<StableNeeds>(egui::Id::new(STABLE_NEEDS));
        for e in s.tabs.iter_mut().filter(|e| e.0 == tab) {
            e.2 = 0;
        }
    });
}

/// The heights the fitting uses for the open tabs `open`: a panel whose height changes with the
/// selection (Transform with and without a layer, Shape for a shape or not) would otherwise make
/// its group grow and shrink at every click, and Layers (which takes what is left) with it, so
/// the Layers toolbar moved under the pointer. A group therefore keeps the tallest height its
/// open panel had; it gives the room back when another tab is opened in it, when it is folded,
/// when the dock changes height, or when the panels are reset.
fn stable_needs(ctx: &egui::Context, open: &[Tab], dock_height: f32) -> Vec<(Tab, f32)> {
    let id = egui::Id::new(STABLE_NEEDS);
    let old: StableNeeds = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let same_height = (old.dock_height - dock_height).abs() < 1.0;
    let mut new = StableNeeds {
        dock_height,
        tabs: Vec::new(),
    };
    for &tab in open {
        let Some(raw) = content_need(ctx, tab) else {
            continue;
        };
        let entry = match old.tabs.iter().find(|e| e.0 == tab) {
            Some(&(_, kept, frames)) if same_height && frames >= SETTLE_FRAMES => {
                (tab, kept.max(raw), frames.saturating_add(1))
            }
            Some(&(_, _, frames)) if same_height => (tab, raw, frames + 1),
            _ => (tab, raw, 1),
        };
        new.tabs.push(entry);
    }
    let out = new.tabs.iter().map(|e| (e.0, e.1)).collect();
    ctx.data_mut(|d| d.insert_temp(id, new));
    out
}

/// The smallest share a group is squeezed to in a low window: its tab strip and a few rows.
pub const MIN_GROUP: f32 = 104.0;
/// What the stretching group (the one with Layers) keeps at least, when there is room for it:
/// its toolbar, look and find rows and about five layer rows at the 28 pt controls.
pub const MIN_STRETCH: f32 = 280.0;
/// A group that does not stretch never takes more than this share of the dock's height.
pub const MAX_FIXED_SHARE: f32 = 0.5;

/// What a group (or a stack of groups) asks for: a height it needs, and whether it takes what
/// is left over (and scrolls) instead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub need: f32,
    pub stretch: bool,
    /// How many groups the stack holds.
    pub groups: u32,
}

/// How the dock fits its groups to the height it has.
#[derive(Clone, Copy, Debug)]
pub struct FitStyle {
    /// Height of a group's tab strip.
    pub strip: f32,
    /// The margins above and below a group's body.
    pub body_margin: f32,
    /// The separator between two groups.
    pub separator: f32,
    /// How far egui_dock keeps a separator it shows from the ends of its split (it clamps the
    /// split's fraction to that every frame).
    pub separator_keep: f32,
}

impl FitStyle {
    pub fn of(style: &egui_dock::Style) -> FitStyle {
        let m = style.tab.tab_body.inner_margin;
        FitStyle {
            strip: style.tab_bar.height,
            body_margin: f32::from(m.top) + f32::from(m.bottom),
            separator: style.separator.width,
            separator_keep: style.separator.extra,
        }
    }
}

/// The height each split of the main column gets: the groups that do not hold Layers get the
/// height their open panel needs (as long as there is room), the group with Layers takes the
/// rest and scrolls. `need(leaf)` gives a leaf's want (`None` = not known yet: nothing changes
/// this frame). Returns the fractions it set, by node index.
///
/// Why this exists: the default arrangement used fixed shares of the column (32 %, 52 % of the
/// rest, 55 % of the rest), so in an ordinary window the Transform group got less than its four
/// rows and the bottom group was cut by the status bar; the bodies scroll, but their floating
/// scroll bars are invisible at rest, so the content looked cut off.
pub fn fit_column(
    tree: &mut egui_dock::Tree<Tab>,
    height: f32,
    sep: f32,
    keep: f32,
    need: &dyn Fn(&egui_dock::LeafNode<Tab>) -> Option<Want>,
) -> Option<Vec<(usize, f32)>> {
    use egui_dock::NodeIndex;
    if tree.is_empty() || !(height.is_finite() && height > 0.0) {
        return None;
    }
    let n = tree.len();
    // The groups' own wants. A group that does not stretch never takes more than its share of
    // the dock; when the groups together want more than there is (a low window), every one
    // that does not stretch is shortened by the same factor, so all are squeezed alike.
    // A folded group is exactly its strip high (egui_dock draws it so whatever the split
    // says): it is never squeezed and counts as no group for the floors.
    let mut leaves: Vec<Option<Want>> = vec![None; n];
    let mut folded = vec![false; n];
    // Groups whose panel is taller than their share: they scroll whatever happens.
    let mut capped = vec![false; n];
    let (mut fixed, mut strips, mut count) = (0.0f32, 0.0f32, 0u32);
    // The need of the stretching group (the one with Layers), if there is one.
    let mut stretching: Option<f32> = None;
    for (i, slot) in leaves.iter_mut().enumerate() {
        if let egui_dock::Node::Leaf(leaf) = &tree[NodeIndex(i)] {
            let mut w = need(leaf)?;
            w.groups = 1;
            count += 1;
            if leaf.collapsed {
                folded[i] = true;
                w.groups = 0;
                w.stretch = false;
                strips += w.need;
            } else if w.stretch {
                stretching = Some(w.need);
            } else {
                let cap = height * MAX_FIXED_SHARE;
                capped[i] = w.need > cap;
                w.need = w.need.min(cap);
                fixed += w.need;
            }
            *slot = Some(w);
        }
    }
    let mut budget = height - sep * count.saturating_sub(1) as f32 - strips;
    // Layers keeps its minimum, but never more than its rows need: room it cannot use goes to
    // the groups that would otherwise be cut.
    if let Some(stretch_need) = stretching {
        budget -= MIN_STRETCH.min(height * 0.4).min(stretch_need);
    }
    // A group that scrolls anyway (the long Export panel) gives up room first, down to a fair
    // share, so the panels that would fit whole are not cut for it.
    if fixed > budget {
        let floor = (MIN_GROUP * 2.0).min(height * 0.25);
        let give: f32 = leaves
            .iter()
            .zip(&capped)
            .filter_map(|(w, c)| w.filter(|_| *c).map(|w| (w.need - floor).max(0.0)))
            .sum();
        if give > 0.0 {
            let take = (fixed - budget).min(give);
            for (w, c) in leaves.iter_mut().zip(&capped) {
                if let Some(w) = w
                    && *c
                {
                    w.need -= (w.need - floor).max(0.0) * take / give;
                }
            }
            fixed -= take;
        }
    }
    if fixed > budget && fixed > 0.0 {
        let k = (budget / fixed).max(0.0);
        for (i, w) in leaves.iter_mut().enumerate() {
            if let Some(w) = w
                && !w.stretch
                && !folded[i]
            {
                w.need = (w.need * k).max(MIN_GROUP.min(height * 0.15));
            }
        }
    }
    // Then the wants of every node, children before parents.
    let mut wants: Vec<Option<Want>> = vec![None; n];
    for i in (0..n).rev() {
        wants[i] = match &tree[NodeIndex(i)] {
            egui_dock::Node::Leaf(_) => leaves[i],
            egui_dock::Node::Vertical(_) => {
                let (l, r) = (
                    wants.get(2 * i + 1)?.as_ref()?,
                    wants.get(2 * i + 2)?.as_ref()?,
                );
                Some(Want {
                    need: l.need + r.need + sep,
                    stretch: l.stretch || r.stretch,
                    groups: l.groups + r.groups,
                })
            }
            egui_dock::Node::Horizontal(_) => {
                let (l, r) = (
                    wants.get(2 * i + 1)?.as_ref()?,
                    wants.get(2 * i + 2)?.as_ref()?,
                );
                Some(Want {
                    need: l.need.max(r.need),
                    stretch: l.stretch || r.stretch,
                    groups: l.groups.max(r.groups),
                })
            }
            egui_dock::Node::Empty => Some(Want {
                need: 0.0,
                stretch: false,
                groups: 0,
            }),
        };
    }
    let mut set = Vec::new();
    // Then the heights, parents before children.
    let mut heights = vec![0.0f32; n];
    heights[0] = height;
    for i in 0..n {
        let h = heights[i];
        let (l, r) = (2 * i + 1, 2 * i + 2);
        match &tree[NodeIndex(i)] {
            egui_dock::Node::Vertical(split) => {
                let (Some(wl), Some(wr)) = (wants[l], wants[r]) else {
                    continue;
                };
                let room = (h - sep).max(0.0);
                let top = split_room(room, wl, wr);
                let mut fraction = if h > 0.0 {
                    ((top + sep / 2.0) / h).clamp(0.02, 0.98)
                } else {
                    split.fraction
                };
                // egui_dock clamps the fraction of a split whose separator it shows (neither
                // side folded) every frame; a fraction it would change would look like a drag.
                let shown =
                    !tree[NodeIndex(l)].is_collapsed() && !tree[NodeIndex(r)].is_collapsed();
                if shown {
                    fraction = dock_clamp(fraction, h, keep);
                }
                let top = (fraction * h - sep / 2.0).clamp(0.0, room);
                if let egui_dock::Node::Vertical(split) = &mut tree[NodeIndex(i)] {
                    split.fraction = fraction;
                }
                set.push((i, fraction));
                heights[l] = top;
                heights[r] = room - top;
            }
            egui_dock::Node::Horizontal(_) => {
                if l < n {
                    heights[l] = h;
                }
                if r < n {
                    heights[r] = h;
                }
            }
            _ => {}
        }
    }
    Some(set)
}

/// The fraction egui_dock leaves of `fraction` for a shown separator of a split `range` high
/// that keeps `keep` from both ends (`show_separator` in egui_dock).
fn dock_clamp(fraction: f32, range: f32, keep: f32) -> f32 {
    if range > 0.0 {
        let min = (keep / range).min(1.0);
        let max = 1.0 - min;
        fraction.clamp(min.min(max), max.max(min))
    } else {
        fraction
    }
}

/// The height of the upper part when `room` is shared between two stacks that want `a` (above)
/// and `b` (below).
fn split_room(room: f32, a: Want, b: Want) -> f32 {
    // The least a stack is squeezed to: MIN_GROUP per group in it, or a fair part of a very
    // low room.
    let floor = |want: Want, share: f32| (MIN_GROUP * want.groups as f32).min(room * share);
    // A stack that does not stretch gets what it needs, unless that leaves the stretching one
    // less than its minimum; then it is squeezed, never below its floor.
    // The stretching stack keeps its minimum, but never more than it needs.
    let fixed_share = |want: Want, stretching: Want| {
        let keep = MIN_STRETCH.min(room * 0.4).min(stretching.need);
        want.need.min(room - keep).max(floor(want, 0.6)).min(room)
    };
    match (a.stretch, b.stretch) {
        (true, false) => room - fixed_share(b, a),
        (false, true) => fixed_share(a, b),
        _ => {
            let sum = a.need + b.need;
            let top = if !a.stretch && sum <= room {
                // Neither stretches and both fit: the upper one gets what it needs, the lower
                // one the rest (the empty end of the column is at the bottom).
                a.need
            } else if sum > 0.0 {
                room * (a.need / sum)
            } else {
                room / 2.0
            };
            let (fa, fb) = (floor(a, 0.45), floor(b, 0.45));
            top.max(fa).min(room - fb).max(0.0)
        }
    }
}

/// A dock lower than this (points) folds its Transform group to its strip while the panels are
/// fitted: four open groups do not fit, and squeezing all of them left Layers two rows and the
/// other panels scrolling. Folded, Color shows whole and Layers keeps about five rows at
/// 1280 x 720. The group opens again by itself once the dock is `LOW_DOCK + LOW_DOCK_SLACK` high.
pub const LOW_DOCK: f32 = 640.0;
/// How much higher than `LOW_DOCK` the dock must grow before a group folded for a low window
/// opens again (so a window near the limit does not flip back and forth).
pub const LOW_DOCK_SLACK: f32 = 40.0;
/// The first tab of the group that is folded in a low window.
pub const LOW_FOLD: Tab = Tab::Transform;

const AUTO_FOLD: &str = "dock_low_window_fold";
/// Whether the `LOW_FOLD` group was folded when `fold_for_low_window` last looked.
const LOW_FOLD_SEEN: &str = "dock_low_fold_seen";
/// The dock height at which the person opened the `LOW_FOLD` group in a low or crowded dock.
const LOW_FOLD_OPENED_AT: &str = "dock_low_fold_opened_at";

/// The margin above and below a group's body in a low dock (12 otherwise): with it Layers keeps
/// five rows at 1280 x 720 while Color shows whole.
pub const LOW_BODY_MARGIN: i8 = 6;

/// The dock style for a dock `height` high: a low dock (`LOW_DOCK`) gets thinner body margins
/// above and below the panels.
pub fn style_for_height(ctx: &egui::Context, style: &mut egui_dock::Style, height: f32) {
    let low = height < LOW_DOCK;
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(LOW_FLAG), low));
    if low {
        let m = &mut style.tab.tab_body.inner_margin;
        m.top = LOW_BODY_MARGIN;
        m.bottom = LOW_BODY_MARGIN;
    }
    #[cfg(test)]
    BODY_MARGIN.with(|c| c.set(style.tab.tab_body.inner_margin));
}

const LOW_FLAG: &str = "dock_is_low";

/// Whether the dock was drawn low in the last frame (`LOW_DOCK`): panels that can, close their
/// rows up a little.
pub fn is_low(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::new(LOW_FLAG)))
        .unwrap_or(false)
}

#[cfg(test)]
thread_local! {
    /// The body margins the dock was last drawn with (tests: the panel's own area).
    pub static BODY_MARGIN: std::cell::Cell<egui::Margin> =
        const { std::cell::Cell::new(egui::Margin::same(12)) };
}

/// What `fold_for_low_window` did last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum AutoFold {
    /// Nothing: the window is high enough, or no decision was made yet.
    #[default]
    None,
    /// The group was folded for the low window (and opens again when the window grows).
    Folded,
    /// The person opened it again in the low window: it is left as it is.
    Opened,
}

/// The leaf of the main area that holds `tab`, and whether it is folded.
fn leaf_of(dock: &DockState<Tab>, tab: Tab) -> Option<(NodeIndex, bool)> {
    dock.main_surface()
        .iter()
        .enumerate()
        .find_map(|(i, n)| match n {
            egui_dock::Node::Leaf(leaf) if leaf.tabs.contains(&tab) => {
                Some((NodeIndex(i), leaf.collapsed))
            }
            _ => None,
        })
}

/// How much more height than `height` the open groups of the main column need, with the
/// low-window group (`LOW_FOLD`) counted open: every open group its whole panel (at most its
/// share of the dock), Layers the least `fit_column` keeps for it before it squeezes the other
/// groups, a folded group its strip.
/// `None` while a panel was not measured yet, or for a column with groups side by side.
fn shortfall(
    ctx: &egui::Context,
    dock: &DockState<Tab>,
    height: f32,
    style: FitStyle,
) -> Option<f32> {
    let mut total = 0.0;
    let mut count = 0usize;
    for node in dock.main_surface().iter() {
        match node {
            egui_dock::Node::Horizontal(_) => return None,
            egui_dock::Node::Leaf(leaf) => {
                count += 1;
                let open = !leaf.collapsed || leaf.tabs.contains(&LOW_FOLD);
                if !open {
                    total += style.strip;
                    continue;
                }
                let tab = *leaf.tabs.get(leaf.active.0)?;
                let body = style.strip + style.body_margin;
                total += if leaf.tabs.contains(&Tab::Layers) {
                    // What `fit_column` keeps for Layers before it squeezes the others.
                    let keep = MIN_STRETCH.min(height * 0.4);
                    keep.min(content_need(ctx, tab).map_or(keep, |c| body + c))
                } else {
                    (body + content_need(ctx, tab)?).min(height * MAX_FIXED_SHARE)
                };
            }
            _ => {}
        }
    }
    total += style.separator * count.saturating_sub(1) as f32;
    Some(total - height)
}

/// Folds the Transform group while the dock is lower than `LOW_DOCK`, or too low to show the
/// open groups whole with it open and leave Layers its rows (`shortfall`: the floating card of
/// 1280 x 800 is higher than `LOW_DOCK` but cut Color and left Layers three rows), and opens it
/// again once the dock is high enough (only a group this folded itself; one the person opened
/// in a low window stays open). Called before `fit_groups`. Returns true when it folded or
/// opened the group.
pub fn fold_for_low_window(
    ctx: &egui::Context,
    dock: &mut DockState<Tab>,
    height: f32,
    style: FitStyle,
) -> bool {
    let id = egui::Id::new(AUTO_FOLD);
    let seen_id = egui::Id::new(LOW_FOLD_SEEN);
    let state: AutoFold = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    // Whether the group was folded when this was last called (after what it did then).
    let seen: Option<bool> = ctx.data(|d| d.get_temp(seen_id));
    let Some((index, folded)) = leaf_of(dock, LOW_FOLD) else {
        ctx.data_mut(|d| {
            d.remove_temp::<AutoFold>(id);
            d.remove_temp::<bool>(seen_id);
        });
        return false;
    };
    ctx.data_mut(|d| d.insert_temp(seen_id, folded));
    // Only when the dock also holds Layers (the group that gets the room).
    if leaf_of(dock, Tab::Layers).is_none_or(|(l, _)| l == index) || !height.is_finite() {
        return false;
    }
    // Folded last time and open now, and not by this function: the person opened it (a title,
    // the fold arrow, the Window menu) or it was given back its room. It is never folded again
    // for that: the real program folded the Transform group again in the frame after a click on
    // its title in a crowded column, so it could only be opened by its arrow.
    let opened_by_someone = seen == Some(true) && !folded;
    let state = if opened_by_someone {
        AutoFold::Opened
    } else {
        state
    };
    let short = shortfall(ctx, dock, height, style);
    let crowded = short.is_some_and(|s| s > 0.5);
    let roomy = short.is_none_or(|s| s <= -LOW_DOCK_SLACK);
    // The dock height at which the person opened the group in a crowded column.
    let opened_at_id = egui::Id::new(LOW_FOLD_OPENED_AT);
    let opened_at: f32 = ctx
        .data(|d| d.get_temp(opened_at_id))
        .unwrap_or(f32::INFINITY);
    let (next, change) = if height < LOW_DOCK || crowded {
        match (state, folded) {
            (AutoFold::None, false) => (AutoFold::Folded, Some(true)),
            (AutoFold::Folded, false) => (AutoFold::Opened, None),
            (s, _) => (s, None),
        }
    } else if height >= LOW_DOCK + LOW_DOCK_SLACK && roomy {
        match (state, folded) {
            (AutoFold::Folded, true) => (AutoFold::None, Some(false)),
            // Room because another group was folded (to make room for this one, or by the
            // person) is no larger window: the group the person opened stays theirs, else the
            // next group they open would fold it again. Only a grown window forgets it.
            (AutoFold::Opened, false) if height < opened_at + LOW_DOCK_SLACK => {
                (AutoFold::Opened, None)
            }
            _ => (AutoFold::None, None),
        }
    } else {
        (state, None)
    };
    ctx.data_mut(|d| {
        d.insert_temp(id, next);
        if next == AutoFold::Opened && (opened_by_someone || state != AutoFold::Opened) {
            d.insert_temp(opened_at_id, height);
        }
    });
    if let Some(fold) = change {
        set_folded(dock.main_surface_mut(), index, fold);
        ctx.data_mut(|d| d.insert_temp(seen_id, fold));
        true
    } else {
        false
    }
}

/// Forgets what `fold_for_low_window` did, so the reset panels (whose Transform group is open)
/// are folded again in a low window instead of being taken for a group the person opened.
pub fn forget_low_fold(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove_temp::<AutoFold>(egui::Id::new(AUTO_FOLD));
        d.remove_temp::<bool>(egui::Id::new(LOW_FOLD_SEEN));
    });
}

/// The arrangement to save: a group folded only for a low window is saved open, so the next
/// start in a larger window does not keep it folded.
pub fn for_saving(ctx: &egui::Context, dock: &DockState<Tab>) -> Option<Vec<u8>> {
    let state: AutoFold = ctx
        .data(|d| d.get_temp(egui::Id::new(AUTO_FOLD)))
        .unwrap_or_default();
    if state == AutoFold::Folded
        && let Some((index, true)) = leaf_of(dock, LOW_FOLD)
    {
        let mut copy = dock.clone();
        set_folded(copy.main_surface_mut(), index, false);
        return serialize(&copy);
    }
    serialize(dock)
}

const GROUP_USE: &str = "dock_group_use";

/// What `fold_least_used` remembers between frames.
#[derive(Clone, Debug, Default)]
struct GroupUse {
    /// The first tab of every open group in the last frame (`None` before the first frame).
    open: Option<Vec<Tab>>,
    /// When each group (by its first tab) was last pressed in or opened (pass number).
    used: Vec<(Tab, u64)>,
    /// The group just opened, and for how many more frames to wait for its panel to be measured.
    opened: Option<(Tab, u32)>,
    /// Every group opened in the same frame as `opened` (a title clicked while another group
    /// opened by itself): none of them is folded to make room for the others.
    fresh: Vec<Tab>,
    /// The groups folded to make room for a group that was opened: they open again when that
    /// group is folded again.
    made_room: Vec<(Tab, Vec<Tab>)>,
}

/// When the person opens a folded group in a dock too low to show every open group whole and
/// still leave Layers its rows, the open group used least recently (pressed in or opened last
/// longest ago; at a tie the lowest) is folded instead of squeezing them all. Layers and the
/// group just opened are never folded; when that group is folded again, the groups folded for
/// it open again. Called before `fit_groups` (with `fold` false while the person sized the
/// groups by hand: then it only follows which groups are used). Returns true when it folded or
/// opened a group.
pub fn fold_least_used(
    ctx: &egui::Context,
    dock: &mut DockState<Tab>,
    height: f32,
    style: FitStyle,
    fold: bool,
) -> bool {
    let id = egui::Id::new(GROUP_USE);
    let mut state: GroupUse = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let now = ctx.cumulative_pass_nr();
    let press = ctx.input(|i| {
        i.pointer
            .any_pressed()
            .then(|| i.pointer.press_origin())
            .flatten()
    });
    let tree = dock.main_surface_mut();
    let leaves = |tree: &egui_dock::Tree<Tab>| -> Vec<(NodeIndex, Tab, bool, egui::Rect)> {
        tree.iter()
            .enumerate()
            .filter_map(|(i, n)| match n {
                egui_dock::Node::Leaf(l) => l
                    .tabs
                    .first()
                    .map(|t| (NodeIndex(i), *t, l.collapsed, l.rect)),
                _ => None,
            })
            .collect()
    };
    let stamp = |tab: Tab, used: &mut Vec<(Tab, u64)>| match used.iter_mut().find(|u| u.0 == tab) {
        Some(u) => u.1 = now,
        None => used.push((tab, now)),
    };
    let list = leaves(tree);
    if let Some(p) = press {
        for (_, tab, _, rect) in &list {
            if rect.contains(p) {
                stamp(*tab, &mut state.used);
            }
        }
    }
    let open_now: Vec<Tab> = list.iter().filter(|l| !l.2).map(|l| l.1).collect();
    if let Some(was) = &state.open {
        let new: Vec<Tab> = open_now
            .iter()
            .copied()
            .filter(|t| !was.contains(t))
            .collect();
        if !new.is_empty() {
            // The one pressed last is the one the person opened (the others opened by
            // themselves in the same frame); at a tie the first.
            let last = |t: Tab| state.used.iter().find(|u| u.0 == t).map_or(0, |u| u.1);
            let mut pick = new[0];
            for t in &new[1..] {
                if last(*t) > last(pick) {
                    pick = *t;
                }
            }
            for t in &new {
                stamp(*t, &mut state.used);
            }
            state.opened = Some((pick, GIVE_BACK_FRAMES));
            state.fresh = new;
        }
    }
    if !fold {
        state.opened = None;
    }
    if state.opened.is_none() {
        state.fresh.clear();
    }
    let mut folded_any = false;
    // A group that was given room is folded (or gone): the groups folded for it open again,
    // unless the person opened something else in the meantime that took their room.
    if fold && state.opened.is_none() {
        let mut give_back = Vec::new();
        state.made_room.retain(|(opener, folded)| {
            if open_now.contains(opener) {
                true
            } else {
                give_back.extend(folded.iter().copied());
                false
            }
        });
        for tab in give_back {
            if let Some(l) = list.iter().find(|l| l.1 == tab && l.2) {
                set_folded(tree, l.0, false);
                folded_any = true;
            }
        }
    }
    let layers_leaf = |tree: &egui_dock::Tree<Tab>, i: NodeIndex| match &tree[i] {
        egui_dock::Node::Leaf(l) => l.tabs.contains(&Tab::Layers),
        _ => false,
    };
    if let Some((opened, left)) = state.opened
        && height.is_finite()
        && height > 0.0
        && list.iter().any(|l| layers_leaf(tree, l.0))
    {
        // What every open group needs; wait while one was not measured yet.
        let need = |tree: &egui_dock::Tree<Tab>, i: NodeIndex| match &tree[i] {
            egui_dock::Node::Leaf(l) => l
                .tabs
                .get(l.active.0)
                .and_then(|t| content_need(ctx, *t))
                .map(|c| style.strip + style.body_margin + c),
            _ => None,
        };
        let known = list
            .iter()
            .filter(|l| !l.2)
            .all(|l| need(tree, l.0).is_some());
        if !known {
            state.opened = (left > 1).then_some((opened, left - 1));
        } else {
            state.opened = None;
            let fresh = std::mem::take(&mut state.fresh);
            loop {
                let list = leaves(tree);
                let count = list.len() as f32;
                let strips = list.iter().filter(|l| l.2).count() as f32 * style.strip;
                let mut fixed = 0.0;
                let mut keep = 0.0;
                for l in list.iter().filter(|l| !l.2) {
                    let n = need(tree, l.0).unwrap_or(0.0);
                    if layers_leaf(tree, l.0) {
                        // Six rows in a dock of ordinary height; in a low one what the fitting
                        // keeps for Layers anyway.
                        let rows = keep_need(ctx)
                            .filter(|_| height >= LOW_DOCK + LOW_DOCK_SLACK)
                            .map(|c| style.strip + style.body_margin + c);
                        keep = rows.unwrap_or(MIN_STRETCH.min(height * 0.4)).min(n);
                    } else {
                        fixed += n.min(height * MAX_FIXED_SHARE);
                    }
                }
                let budget = height - style.separator * (count - 1.0).max(0.0) - strips - keep;
                if fixed <= budget + 0.5 {
                    break;
                }
                let used = |t: Tab| state.used.iter().find(|u| u.0 == t).map_or(0, |u| u.1);
                let victim = list
                    .iter()
                    .filter(|l| {
                        !l.2 && l.1 != opened && !fresh.contains(&l.1) && !layers_leaf(tree, l.0)
                    })
                    .min_by(|a, b| used(a.1).cmp(&used(b.1)).then(b.0.0.cmp(&a.0.0)));
                let Some(v) = victim else { break };
                set_folded(tree, v.0, true);
                folded_any = true;
                match state.made_room.iter_mut().find(|m| m.0 == opened) {
                    Some(m) => m.1.push(v.1),
                    None => state.made_room.push((opened, vec![v.1])),
                }
            }
        }
    }
    state.open = Some(
        leaves(tree)
            .into_iter()
            .filter(|l| !l.2)
            .map(|l| l.1)
            .collect(),
    );
    ctx.data_mut(|d| d.insert_temp(id, state));
    folded_any
}

const FITTED: &str = "dock_fitted_fractions";

/// The shape of the tree and the fractions `fit_groups` set, by node index.
type Fitted = (Vec<u8>, Vec<(usize, f32)>);

/// Forgets what `fit_groups` set last, so a dock that was replaced (a workspace loaded, the
/// panels reset) is not taken for groups the person sized by hand.
pub fn forget_fit(ctx: &egui::Context) {
    forget_sizes(ctx);
    ctx.data_mut(|d| {
        d.remove_temp::<GroupUse>(egui::Id::new(GROUP_USE));
        d.remove_temp::<Vec<FoldedActive>>(egui::Id::new(FOLDED_ACTIVE));
        // A replaced dock (a workspace, the reset panels) opening its Transform group is no
        // group the person opened.
        d.remove_temp::<bool>(egui::Id::new(LOW_FOLD_SEEN));
    });
}

const REVEAL: &str = "layers_reveal_selected";
/// For how many frames the Layers list scrolls its selected layer into view after the dock was
/// laid out anew (the fitting settles the groups' heights over a few frames).
const REVEAL_FRAMES: u32 = 8;

/// Asks the Layers list to scroll the selected layer into view in the next frames: after a
/// layout switch or Reset Panel Layout the list has a new scroll position (or another height),
/// and the selected row could be left out of view although the selection did not change.
pub fn reveal_selected_layer(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(REVEAL), REVEAL_FRAMES));
}

/// Whether the Layers list should scroll its selected layer into view in this frame (one frame
/// of `reveal_selected_layer` is used up).
pub fn take_reveal(ctx: &egui::Context) -> bool {
    let id = egui::Id::new(REVEAL);
    let left: u32 = ctx.data(|d| d.get_temp(id)).unwrap_or(0);
    if left == 0 {
        return false;
    }
    ctx.data_mut(|d| {
        if left > 1 {
            d.insert_temp(id, left - 1);
        } else {
            d.remove_temp::<u32>(id);
        }
    });
    true
}

/// Forgets the fitted sizes only, not which groups were open and used: after a Window-menu
/// request in the same dock (a panel shown or hidden), `fold_least_used` must still see the
/// group the request opened as newly opened.
pub fn forget_sizes(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove_temp::<Fitted>(egui::Id::new(FITTED));
        d.remove_temp::<StableNeeds>(egui::Id::new(STABLE_NEEDS));
    });
}

/// Fits the groups of the main column to `height` (see `fit_column`), unless the person sized
/// them by dragging a separator: then it returns false and leaves the dock alone (the caller
/// stops fitting until the panels are reset).
pub fn fit_groups(
    ctx: &egui::Context,
    dock: &mut DockState<Tab>,
    height: f32,
    style: FitStyle,
) -> bool {
    let id = egui::Id::new(FITTED);
    let tree = dock.main_surface_mut();
    // The shape of the tree: a tab dropped into a new split changes it, and that is no sign
    // that the person sized the groups.
    let shape: Vec<u8> = tree
        .iter()
        .map(|n| match n {
            egui_dock::Node::Empty => 0,
            egui_dock::Node::Leaf(_) => 1,
            egui_dock::Node::Vertical(_) => 2,
            egui_dock::Node::Horizontal(_) => 3,
        })
        .collect();
    let last: Option<Fitted> = ctx.data(|d| d.get_temp(id));
    if let Some((last_shape, last)) = &last
        && *last_shape == shape
    {
        // egui_dock clamps the fraction of every separator it shows, also one that only
        // appeared because a folded group was opened: that is no drag either.
        let moved = last.iter().any(|(i, f)| match &tree[NodeIndex(*i)] {
            egui_dock::Node::Vertical(s) => {
                let clamped = dock_clamp(*f, s.rect.height(), style.separator_keep);
                (s.fraction - f).abs() > 1e-4 && (s.fraction - clamped).abs() > 1e-4
            }
            _ => false,
        });
        if moved {
            ctx.data_mut(|d| d.remove_temp::<Fitted>(id));
            return false;
        }
    }
    let has_layers = tree
        .iter()
        .any(|n| n.iter_tabs().any(|t| *t == Tab::Layers));
    // The open panels of the groups that do not stretch keep their tallest height.
    let open: Vec<Tab> = tree
        .iter()
        .filter_map(|n| match n {
            egui_dock::Node::Leaf(leaf)
                if !leaf.collapsed && !(has_layers && leaf.tabs.contains(&Tab::Layers)) =>
            {
                leaf.tabs.get(leaf.active.0).copied()
            }
            _ => None,
        })
        .collect();
    let stable = stable_needs(ctx, &open, height);
    let want_of = |leaf: &egui_dock::LeafNode<Tab>| -> Option<Want> {
        let stretch = if has_layers {
            leaf.tabs.contains(&Tab::Layers)
        } else {
            false
        };
        if leaf.collapsed {
            return Some(Want {
                need: style.strip,
                stretch: false,
                groups: 1,
            });
        }
        let Some(tab) = leaf.tabs.get(leaf.active.0).copied() else {
            // A group without a panel is its strip.
            return Some(Want {
                need: style.strip,
                stretch: false,
                groups: 1,
            });
        };
        let content = stable
            .iter()
            .find(|e| e.0 == tab)
            .map(|e| e.1)
            .or_else(|| content_need(ctx, tab))?;
        Some(Want {
            need: style.strip + style.body_margin + content,
            stretch,
            groups: 1,
        })
    };
    if let Some(set) = fit_column(
        tree,
        height,
        style.separator,
        style.separator_keep,
        &want_of,
    ) {
        ctx.data_mut(|d| d.insert_temp(id, (shape, set)));
    } else {
        // A panel that was not drawn yet (a group just opened): it is drawn and measured in
        // this frame, so fit again in the next one instead of waiting for the pointer to move.
        ctx.request_repaint();
    }
    true
}

/// The least height a group of the main column keeps once the person sized the groups by hand
/// (`protect_groups`): the group with Layers keeps `MIN_STRETCH` or half the dock (its
/// toolbar and a few rows), every other open group its strip and a few rows, or less when its
/// panel needs less.
fn floor_of(ctx: &egui::Context, leaf: &egui_dock::LeafNode<Tab>, height: f32, s: FitStyle) -> f32 {
    if leaf.collapsed {
        return s.strip;
    }
    let need = leaf
        .tabs
        .get(leaf.active.0)
        .and_then(|t| content_need(ctx, *t))
        .map(|c| s.strip + s.body_margin + c);
    let floor = if leaf.tabs.contains(&Tab::Layers) {
        MIN_STRETCH.min(height * 0.5)
    } else {
        MIN_GROUP.min(height * 0.15)
    };
    need.map_or(floor, |n| floor.min(n))
}

/// The height a group of the main column needs to show its whole open panel (its strip when
/// folded, its floor while the panel was not measured yet).
fn need_of(ctx: &egui::Context, leaf: &egui_dock::LeafNode<Tab>, height: f32, s: FitStyle) -> f32 {
    if leaf.collapsed {
        return s.strip;
    }
    leaf.tabs
        .get(leaf.active.0)
        .and_then(|t| content_need(ctx, *t))
        .map_or_else(
            || floor_of(ctx, leaf, height, s),
            |c| s.strip + s.body_margin + c,
        )
}

/// For how many frames after a group was opened `protect_groups` gives it the room Layers does
/// not need.
const GIVE_BACK_FRAMES: u32 = 4;

/// Keeps every group of a dock the person sized by hand at least its floor (`floor_of`), so a
/// window made lower never crushes Layers (or any group) to nothing: a split whose side has
/// less than its floor is moved just enough, and when the column cannot hold every floor the
/// room is shared by the floors. Splits that leave every group its floor are not touched, so
/// the sizes the person chose stay. When a group was just opened (or shows another tab) and
/// cannot show its whole panel, it also gets the room Layers does not need under its last row.
/// Returns true when it moved a split.
pub fn protect_groups(
    ctx: &egui::Context,
    dock: &mut DockState<Tab>,
    height: f32,
    style: FitStyle,
) -> bool {
    use egui_dock::Node;
    let tree = dock.main_surface_mut();
    if tree.is_empty() || !(height.is_finite() && height > 0.0) {
        return false;
    }
    let n = tree.len();
    let sep = style.separator;
    // The floors of every node, children before parents; with them what each node needs to
    // show its panels whole, and whether Layers is in it.
    let mut floors = vec![0.0f32; n];
    let mut needs = vec![0.0f32; n];
    let mut layers = vec![false; n];
    for i in (0..n).rev() {
        let (l, r) = (2 * i + 1, 2 * i + 2);
        (floors[i], needs[i], layers[i]) = match &tree[NodeIndex(i)] {
            Node::Leaf(leaf) => (
                floor_of(ctx, leaf, height, style),
                need_of(ctx, leaf, height, style),
                leaf.tabs.contains(&Tab::Layers),
            ),
            Node::Vertical(_) if r < n => (
                floors[l] + floors[r] + sep,
                needs[l] + needs[r] + sep,
                layers[l] || layers[r],
            ),
            Node::Horizontal(_) if r < n => (
                floors[l].max(floors[r]),
                needs[l].max(needs[r]),
                layers[l] || layers[r],
            ),
            _ => (0.0, 0.0, false),
        };
    }
    // Whether a group was opened or showed another tab in the last few frames (a panel that
    // was not drawn yet is measured one frame later).
    let shape: Vec<(bool, usize)> = tree
        .iter()
        .filter_map(|node| match node {
            Node::Leaf(leaf) => Some((leaf.collapsed, leaf.active.0)),
            _ => None,
        })
        .collect();
    let key = egui::Id::new("protect_groups_shape");
    let (last, left): (Vec<(bool, usize)>, u32) = ctx
        .data(|d| d.get_temp(key))
        .unwrap_or_else(|| (shape.clone(), 0));
    let opened = last.len() == shape.len()
        && last
            .iter()
            .zip(&shape)
            .any(|(was, now)| (was.0 && !now.0) || (!now.0 && was.1 != now.1));
    let left = if opened {
        GIVE_BACK_FRAMES
    } else {
        left.saturating_sub(1)
    };
    let give_back = left > 0;
    ctx.data_mut(|d| d.insert_temp(key, (shape, left)));
    // Then the heights the splits give, parents before children, as egui_dock lays them out.
    let mut heights = vec![0.0f32; n];
    heights[0] = height;
    let mut moved = false;
    for i in 0..n {
        let h = heights[i];
        let (l, r) = (2 * i + 1, 2 * i + 2);
        if r >= n {
            continue;
        }
        let (lc, rc) = (
            tree[NodeIndex(l)].is_collapsed(),
            tree[NodeIndex(r)].is_collapsed(),
        );
        let folded_l = tree[NodeIndex(l)].collapsed_leaf_count() as f32 * style.strip;
        let folded_r = tree[NodeIndex(r)].collapsed_leaf_count() as f32 * style.strip;
        match &mut tree[NodeIndex(i)] {
            Node::Vertical(split) => {
                let room = (h - sep).max(0.0);
                if lc {
                    // A folded side is its strips high, whatever the fraction says.
                    heights[l] = folded_l;
                    heights[r] = (room - folded_l).max(0.0);
                    continue;
                }
                if rc {
                    heights[r] = folded_r;
                    heights[l] = (room - folded_r).max(0.0);
                    continue;
                }
                let mut top = (split.fraction * h - sep / 2.0).clamp(0.0, room);
                let (fl, fr) = (floors[l], floors[r]);
                if fl + fr > room {
                    // Not every floor fits: the room is shared by them.
                    if fl + fr > 0.0 {
                        top = room * fl / (fl + fr);
                    }
                } else if top < fl {
                    top = fl;
                } else if room - top < fr {
                    top = room - fr;
                }
                // Just after a group was opened (or its tab changed), the room under the last
                // layer row that Layers does not need goes to the other side when that side
                // cannot show its whole panel. Sizes the person dragged stay as they are.
                let (nl, nr) = (needs[l], needs[r]);
                if give_back && layers[l] && !layers[r] && room - top < nr && top > nl {
                    top = (top - (nr - (room - top)).min(top - nl)).max(fl);
                } else if give_back && layers[r] && !layers[l] && top < nl && room - top > nr {
                    top = (top + (nl - top).min(room - top - nr)).min(room - fr);
                }
                let fraction = dock_clamp(
                    ((top + sep / 2.0) / h).clamp(0.02, 0.98),
                    h,
                    style.separator_keep,
                );
                if h > 0.0 && (fraction - split.fraction).abs() > 1e-4 {
                    split.fraction = fraction;
                    moved = true;
                }
                let top = (split.fraction * h - sep / 2.0).clamp(0.0, room);
                heights[l] = top;
                heights[r] = room - top;
            }
            Node::Horizontal(_) => {
                heights[l] = h;
                heights[r] = h;
            }
            _ => {}
        }
    }
    moved
}

/// The least height of a separator's grab zone (points).
pub const SEPARATOR_GRAB: f32 = 6.0;

/// How far a separator's grab zone reaches above its line: what a thin line needs to make
/// `SEPARATOR_GRAB` (the floating cards' 8 pt gap needs nothing more).
pub fn grab_above(style: &egui_dock::Style) -> f32 {
    (SEPARATOR_GRAB - style.separator.width - style.separator.extra_interact_width).max(0.0)
}

/// The grab zones above the separators of the main column (`grab_above` high, from the line
/// up): the press there is taken here (allocated after the dock, so above its bodies) and the
/// drag itself is done by `follow_separator_drag`. The line lights up as egui_dock's own does.
/// Called right after the `DockArea` was shown, in the same `Ui`.
pub fn separator_grab_zones(ui: &mut egui::Ui, dock: &DockState<Tab>, style: &egui_dock::Style) {
    let above = grab_above(style);
    if above <= 0.0 {
        return;
    }
    let tree = dock.main_surface();
    let dragging: Option<SeparatorDrag> =
        ui.ctx().data(|d| d.get_temp(egui::Id::new(SEPARATOR_DRAG)));
    for i in 0..tree.len() {
        let egui_dock::Node::Vertical(split) = &tree[NodeIndex(i)] else {
            continue;
        };
        let (l, r) = (NodeIndex(2 * i + 1), NodeIndex(2 * i + 2));
        if r.0 >= tree.len() || tree[l].is_collapsed() || tree[r].is_collapsed() {
            continue;
        }
        let rect = split.rect;
        if !(rect.is_finite() && rect.height() > 0.0) {
            continue;
        }
        let mid = rect.top() + rect.height() * split.fraction;
        let half = (style.separator.width + style.separator.extra_interact_width) / 2.0;
        let zone = egui::Rect::from_min_max(
            egui::pos2(rect.left(), mid - half - above),
            egui::pos2(rect.right(), mid - half),
        );
        let response = ui
            .interact(
                zone,
                egui::Id::new(("dock_separator_grab", i)),
                egui::Sense::drag(),
            )
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
        let held = dragging.is_some_and(|d| d.node == i) && response.is_pointer_button_down_on();
        if response.hovered() || held {
            let line = egui::Rect::from_min_max(
                egui::pos2(rect.left(), mid - style.separator.width / 2.0),
                egui::pos2(rect.right(), mid + style.separator.width / 2.0),
            );
            let colour = if held {
                style.separator.color_dragged
            } else {
                style.separator.color_hovered
            };
            ui.painter().rect_filled(line, 0.0, colour);
        }
    }
}

const SEPARATOR_DRAG: &str = "dock_separator_drag";

/// A separator of the main column being dragged: the split, its fraction and the pointer when
/// the button went down, and the height of the split.
#[derive(Clone, Copy, Debug, Default)]
struct SeparatorDrag {
    node: usize,
    fraction: f32,
    origin: f32,
    range: f32,
}

/// Makes a dragged separator of the main column follow the pointer exactly. Called right after
/// the `DockArea` was shown.
///
/// Why: egui_dock moves a separator by the pointer's movement of every frame and clamps the
/// result to the ends of its split each time. Movement the clamp swallowed is lost, but the
/// movement back is not, so a pointer that jumps out of the split for a frame and back (a jump
/// to the window corner, as absolute moves of input-automation tools and some tablets do, or a pointer
/// that leaves the window and comes back) moved the separator far beyond the pointer: Color
/// took nearly the whole column. Here the fraction is worked out from where the pointer is
/// against where it was pressed, so whatever path it took, the separator ends under it.
/// Returns true when it changed a fraction.
pub fn follow_separator_drag(
    ctx: &egui::Context,
    dock: &mut DockState<Tab>,
    style: &egui_dock::Style,
) -> bool {
    let id = egui::Id::new(SEPARATOR_DRAG);
    let (down, pressed, origin, pos, dragging) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_pressed(),
            i.pointer.press_origin(),
            i.pointer.latest_pos(),
            i.pointer.is_decidedly_dragging(),
        )
    });
    let tree = dock.main_surface_mut();
    if !down || tree.is_empty() {
        ctx.data_mut(|d| d.remove_temp::<SeparatorDrag>(id));
        return false;
    }
    let mut state: Option<SeparatorDrag> = ctx.data(|d| d.get_temp(id));
    if pressed {
        // The press: is it on the separator of a split whose two sides are open? (On this
        // frame egui_dock has not moved anything yet.)
        state = origin.and_then(|o| {
            // The grab zone: the line (egui_dock's own zone) and `grab_above` above it, never
            // below it, where the tab strip of the lower group starts.
            let half = (style.separator.width + style.separator.extra_interact_width) / 2.0;
            let above = half + grab_above(style);
            (0..tree.len()).find_map(|i| {
                let egui_dock::Node::Vertical(split) = &tree[NodeIndex(i)] else {
                    return None;
                };
                let (l, r) = (NodeIndex(2 * i + 1), NodeIndex(2 * i + 2));
                if r.0 >= tree.len() || tree[l].is_collapsed() || tree[r].is_collapsed() {
                    return None;
                }
                let rect = split.rect;
                let mid = rect.top() + rect.height() * split.fraction;
                let hit = o.y >= mid - above - 0.5
                    && o.y <= mid + half + 0.5
                    && o.x >= rect.left()
                    && o.x <= rect.right()
                    && rect.height() > 0.0;
                hit.then_some(SeparatorDrag {
                    node: i,
                    fraction: split.fraction,
                    origin: o.y,
                    range: rect.height(),
                })
            })
        });
        match state {
            Some(s) => {
                ctx.data_mut(|d| d.insert_temp(id, s));
            }
            None => {
                ctx.data_mut(|d| d.remove_temp::<SeparatorDrag>(id));
            }
        }
        return false;
    }
    let (Some(s), Some(pos)) = (state, pos) else {
        return false;
    };
    // egui_dock only starts moving the separator once egui counts the press as a drag.
    if !dragging || s.node >= tree.len() {
        return false;
    }
    let (l, r) = (NodeIndex(2 * s.node + 1), NodeIndex(2 * s.node + 2));
    if tree[l].is_collapsed() || tree[r].is_collapsed() {
        return false;
    }
    let egui_dock::Node::Vertical(split) = &mut tree[NodeIndex(s.node)] else {
        return false;
    };
    let want = dock_clamp(
        s.fraction + (pos.y - s.origin) / s.range,
        s.range,
        style.separator.extra,
    );
    if (split.fraction - want).abs() > 1e-6 {
        split.fraction = want;
        true
    } else {
        false
    }
}

/// One group of panels: its tabs, the open one and whether it is folded.
type GroupState = (Vec<Tab>, egui_dock::TabIndex, bool);

const TAB_RECTS: &str = "dock_tab_rects";

/// Notes where a tab's title was drawn this frame (from `TabViewer::on_tab_button`).
pub fn note_tab_rect(ctx: &egui::Context, tab: Tab, rect: egui::Rect) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(Tab, egui::Rect)>>(egui::Id::new(TAB_RECTS))
            .push((tab, rect))
    });
}

/// The width of the line under the chosen tab of a group.
pub const TAB_UNDERLINE: f32 = 2.0;

/// Width of egui_dock's fold button at the start of every tab strip.
const FOLD_BUTTON: f32 = 24.0;

/// The left and right ends of the part of a group's strip that shows tabs (after the fold
/// button, before the room kept for the group grip).
pub(crate) fn strip_x_range(leaf: egui::Rect, style: &egui_dock::Style) -> (f32, f32) {
    let m = style.tab_bar.inner_margin;
    (
        leaf.left() + f32::from(m.left) + FOLD_BUTTON,
        leaf.right() - f32::from(m.right),
    )
}

thread_local! {
    /// The titles the tabs are drawn with this frame (`fit_tab_titles`); a tab not listed shows
    /// its full name.
    static TAB_TITLES: std::cell::RefCell<Vec<(Tab, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The title a tab is drawn with: its name, or a shortened one in a strip too short for every
/// title of its group (`fit_tab_titles`).
pub fn tab_title(tab: Tab) -> String {
    TAB_TITLES
        .with(|t| {
            t.borrow()
                .iter()
                .find(|(x, _)| *x == tab)
                .map(|(_, s)| s.clone())
        })
        .unwrap_or_else(|| tab.name().to_string())
}

/// Shortens the titles of the groups whose strip is too short for all of them (four tabs in a
/// narrow dock): the open tab keeps its whole name while the others can give way, the others
/// are cut to the same number of letters with "…" (the whole name shows on hover). Without it
/// the strip cut the last title under the group grip ("Chan", "Ch"). Uses the groups' places
/// from the last frame. Called before the `DockArea` is shown.
pub fn fit_tab_titles(ui: &egui::Ui, dock: &DockState<Tab>, style: &egui_dock::Style) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    // egui_dock puts `tab.spacing` between two tabs (and nothing else: it lays the strip out with
    // no item spacing).
    let gap = style.tab.spacing;
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
            + 16.0
    };
    let mut titles = Vec::new();
    for node in dock.main_surface().iter() {
        let egui_dock::Node::Leaf(leaf) = node else {
            continue;
        };
        if !(leaf.rect.is_finite() && leaf.rect.width() > 0.0) || leaf.tabs.len() < 2 {
            continue;
        }
        let (lo, hi) = strip_x_range(leaf.rect, style);
        let room = hi - lo;
        let names: Vec<&str> = leaf.tabs.iter().map(|t| t.name()).collect();
        let picked = fit_titles(&names, leaf.active.0, room, gap, &width);
        for (t, s) in leaf.tabs.iter().zip(picked) {
            if s != t.name() {
                titles.push((*t, s));
            }
        }
    }
    TAB_TITLES.with(|t| *t.borrow_mut() = titles);
}

/// The titles of one tab strip that fit `room` points (`width` = the width of one tab with that
/// title, `gap` = the space between two tabs), the most readable first: the whole names; the
/// others cut to as many letters as fit while the open tab keeps its name; the others in their
/// compact form (`compact_titles`: two letters, then one, a clash told apart by one more
/// letter) while the open tab keeps its name; the others as bare initials (`initials`: "A",
/// "Hr", "Hg", no "…") while the open tab keeps its name; then the open tab cut to as many
/// letters as still fit beside those initials; at last every tab as its initials. Every title
/// stays different from the others (the whole name shows on hover). When even the initials do
/// not fit, they are returned.
pub(crate) fn fit_titles(
    names: &[&str],
    open: usize,
    room: f32,
    gap: f32,
    width: &dyn Fn(&str) -> f32,
) -> Vec<String> {
    let total = |titles: &[String]| -> f32 {
        titles.iter().map(|s| width(s)).sum::<f32>() + gap * names.len().saturating_sub(1) as f32
    };
    let whole: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    if names.len() < 2 || total(&whole) <= room {
        return whole;
    }
    let open = open.min(names.len() - 1);
    let longest = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    let mut tries: Vec<Vec<String>> = Vec::new();
    for n in (2..longest).rev() {
        tries.push(short_titles(names, n, Some(open)));
    }
    for n in [2, 1] {
        tries.push(compact_titles(names, n, Some(open)));
    }
    let bare = initials(names);
    let distinct = |t: &[String]| (0..t.len()).all(|i| (0..i).all(|j| t[i] != t[j]));
    let open_chars: Vec<char> = names[open].chars().collect();
    let mut with_open = |title: String| {
        let mut t = bare.clone();
        t[open] = title;
        if distinct(&t) {
            tries.push(t);
        }
    };
    with_open(names[open].to_string());
    for n in (1..open_chars.len()).rev() {
        let mut s: String = open_chars[..n].iter().collect();
        s.push('…');
        with_open(s);
    }
    tries.push(bare.clone());
    tries.into_iter().find(|t| total(t) <= room).unwrap_or(bare)
}

/// The shortest titles of one tab strip: every name as its first letter, without "…", where
/// names that start alike are told apart by the first letter in which they differ ("History"
/// and "Histogram": "Hr" and "Hg"). For the narrowest strips; the whole name shows on hover.
pub(crate) fn initials(names: &[&str]) -> Vec<String> {
    compact_with(names, 1, None, false)
}

/// The titles of one tab strip cut to `n` letters and "…" (`keep` = the tab that keeps its
/// whole name), where two names that would be cut alike are told apart by ONE more letter: the
/// first letter in which the name differs from the ones it clashes with ("History" and
/// "Histogram" at two letters: "Hir…" and "Hig…"), so a crowded strip stays short. A clash
/// left after that is solved by `short_titles`' longer cuts.
pub(crate) fn compact_titles(names: &[&str], n: usize, keep: Option<usize>) -> Vec<String> {
    compact_with(names, n, keep, true)
}

/// `compact_titles`, with the "…" after a cut name or (`mark` false) without it.
fn compact_with(names: &[&str], n: usize, keep: Option<usize>, mark: bool) -> Vec<String> {
    let chars: Vec<Vec<char>> = names.iter().map(|s| s.chars().collect()).collect();
    let cut = |i: usize| -> String {
        if Some(i) == keep || chars[i].len() <= n {
            names[i].to_string()
        } else {
            let mut s: String = chars[i][..n].iter().collect();
            if mark {
                s.push('…');
            }
            s
        }
    };
    let plain: Vec<String> = (0..names.len()).map(cut).collect();
    let titles: Vec<String> = (0..names.len())
        .map(|i| {
            let clashes: Vec<usize> = (0..names.len())
                .filter(|&j| j != i && plain[j] == plain[i])
                .collect();
            if clashes.is_empty() || Some(i) == keep {
                return plain[i].clone();
            }
            // The longest start this name shares with a name it clashes with.
            let shared = clashes
                .iter()
                .map(|&j| {
                    chars[i]
                        .iter()
                        .zip(&chars[j])
                        .take_while(|(a, b)| a == b)
                        .count()
                })
                .max()
                .unwrap_or(0);
            match chars[i].get(shared) {
                Some(c) if shared + 1 < chars[i].len() => {
                    let mut s: String = chars[i][..n].iter().collect();
                    s.push(*c);
                    if mark {
                        s.push('…');
                    }
                    s
                }
                _ => names[i].to_string(),
            }
        })
        .collect();
    let unique =
        (0..titles.len()).all(|i| (0..titles.len()).all(|j| i == j || titles[i] != titles[j]));
    if unique {
        titles
    } else {
        short_titles(names, n, keep)
    }
}

/// The titles of one tab strip with every name cut to `n` letters and "…" (`keep` = the tab
/// that keeps its whole name). Two names that would be cut to the same title ("History" and
/// "Histogram" both "His…") are given more letters until they differ, so every tab can be
/// told apart.
pub(crate) fn short_titles(names: &[&str], n: usize, keep: Option<usize>) -> Vec<String> {
    let cut = |name: &str, n: usize| -> String {
        if name.chars().count() <= n {
            name.to_string()
        } else {
            let mut s: String = name.chars().take(n).collect();
            s.push('…');
            s
        }
    };
    let mut lens: Vec<usize> = names.iter().map(|_| n).collect();
    loop {
        let titles: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                if Some(i) == keep {
                    name.to_string()
                } else {
                    cut(name, lens[i])
                }
            })
            .collect();
        let mut grew = false;
        for i in 0..names.len() {
            let same = (0..names.len()).any(|j| j != i && titles[j] == titles[i]);
            if same && Some(i) != keep && lens[i] < names[i].chars().count() {
                lens[i] += 1;
                grew = true;
            }
        }
        if !grew {
            return titles;
        }
    }
}

#[cfg(test)]
mod short_title_tests {
    use super::{compact_titles, fit_titles, short_titles};

    #[test]
    fn titles_cut_to_the_same_letters_get_more_until_they_differ() {
        let t = short_titles(&["History", "Histogram", "Pages"], 3, None);
        assert_eq!(t, ["Histor…", "Histog…", "Pag…"]);
        assert_ne!(t[0], t[1]);
        // The kept tab shows its name; the other one only needs to differ from the others.
        let t = short_titles(&["History", "Histogram"], 3, Some(0));
        assert_eq!(t, ["History", "His…"]);
        // A name shorter than the cut stays whole.
        assert_eq!(short_titles(&["Fx", "Layers"], 3, None), ["Fx", "Lay…"]);
    }

    #[test]
    fn compact_titles_tell_clashing_names_apart_by_one_letter() {
        let t = compact_titles(&["History", "Histogram", "Pages"], 2, None);
        assert_eq!(t, ["Hir…", "Hig…", "Pa…"]);
        let t = compact_titles(&["History", "Histogram"], 1, None);
        assert_eq!(t, ["Hr…", "Hg…"]);
        // The kept tab shows its name, so nothing clashes with it.
        assert_eq!(
            compact_titles(&["History", "Histogram"], 2, Some(1)),
            ["Hi…", "Histogram"]
        );
    }

    /// Five tabs in a strip that cannot hold their names: the most readable titles that fit,
    /// all different, the open one whole while that is possible.
    #[test]
    fn five_titles_fit_a_narrow_strip_and_stay_different() {
        let names = ["Appearance", "Pages", "History", "Text Styles", "Histogram"];
        // About 7 points a letter plus 10 for the tab's padding.
        let width = |s: &str| s.chars().count() as f32 * 7.0 + 10.0;
        for room in [160.0, 200.0, 260.0, 400.0] {
            for open in 0..names.len() {
                let t = fit_titles(&names, open, room, 4.0, &width);
                let total: f32 = t.iter().map(|s| width(s)).sum::<f32>() + 16.0;
                assert!(total <= room, "{room} {open}: {t:?} is {total}");
                for i in 0..t.len() {
                    for j in 0..i {
                        assert_ne!(t[i], t[j], "{room} {open}: {t:?}");
                    }
                }
            }
        }
        let t = fit_titles(&names, 3, 260.0, 4.0, &width);
        assert_eq!(t[3], "Text Styles");
    }
}

/// Draws the 2 pt accent line under the open tab of every group (egui_dock has no underline
/// tab style: its tabs are filled boxes with an outline) and forgets this frame's tab places.
/// Returns the lines drawn.
pub fn tab_underlines(
    ctx: &egui::Context,
    painter: &egui::Painter,
    dock: &DockState<Tab>,
    style: &egui_dock::Style,
) -> Vec<egui::Rect> {
    let rects: Vec<(Tab, egui::Rect)> = ctx
        .data_mut(|d| d.remove_temp(egui::Id::new(TAB_RECTS)))
        .unwrap_or_default();
    #[cfg(test)]
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("test_dock_tab_rects"), rects.clone()));
    let t = crate::theme::tokens();
    let mut lines = Vec::new();
    for node in dock.main_surface().iter() {
        let egui_dock::Node::Leaf(leaf) = node else {
            continue;
        };
        let Some(open) = leaf.tabs.get(leaf.active.0) else {
            continue;
        };
        // The last place noted for that tab (a tab is drawn once per frame).
        let Some((_, r)) = rects.iter().rev().find(|(tab, _)| tab == open) else {
            continue;
        };
        // Only the part of the tab the strip shows (a strip too short for its tabs scrolls
        // them, and the part past its end is hidden under the group grip).
        let (lo, hi) = strip_x_range(leaf.rect, style);
        let line = egui::Rect::from_min_max(
            egui::pos2((r.left() + 6.0).max(lo), r.bottom() - TAB_UNDERLINE - 3.0),
            egui::pos2((r.right() - 6.0).min(hi), r.bottom() - 3.0),
        );
        if line.width() >= 8.0 {
            painter.rect_filled(line, TAB_UNDERLINE / 2.0, t.accent);
            lines.push(line);
        }
    }
    #[cfg(test)]
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("dock_tab_underlines"), lines.clone()));
    lines
}

/// The underlines `tab_underlines` drew in the last frame (tests only).
#[cfg(test)]
pub fn drawn_underlines(ctx: &egui::Context) -> Vec<egui::Rect> {
    ctx.data(|d| d.get_temp(egui::Id::new("dock_tab_underlines")))
        .unwrap_or_default()
}

/// Puts a grip on the tab bar of every group of panels in the main area; dragging a grip up or
/// down moves the whole group (its tabs and the open tab) to another place in the same column.
/// The sizes of the slots stay where they were.
pub fn group_grips(ctx: &egui::Context, dock: &mut DockState<Tab>) {
    use egui::{Id, Rect, Sense, Stroke};
    let id = Id::new("panel_group_drag");
    // The leaves with a known place, top to bottom.
    let mut leaves: Vec<(egui_dock::NodeIndex, Rect)> = Vec::new();
    for (index, node) in dock.main_surface().iter().enumerate() {
        if let egui_dock::Node::Leaf(leaf) = node
            && leaf.rect.is_positive()
            && leaf.rect.is_finite()
        {
            leaves.push((egui_dock::NodeIndex(index), leaf.rect));
        }
    }
    leaves.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    let mut dragging: Option<usize> = ctx.data(|d| d.get_temp(id));
    for (n, (_, rect)) in leaves.iter().enumerate() {
        let grip = Rect::from_min_size(
            egui::pos2(rect.right() - 30.0, rect.top() + 4.0),
            egui::vec2(24.0, 20.0),
        );
        let response = egui::Area::new(Id::new(("panel_group_grip", n)))
            .order(egui::Order::Foreground)
            .fixed_pos(grip.min)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(grip.size(), Sense::drag());
                let t = crate::theme::tokens();
                let active = resp.hovered() || dragging == Some(n);
                if active {
                    ui.painter()
                        .rect_filled(r, crate::theme::RADIUS as f32, t.hover);
                }
                // Six dots, the usual sign for "drag me".
                let colour = if active { t.text } else { t.text_dim };
                for (dx, dy) in [
                    (-2.5, -4.0),
                    (2.5, -4.0),
                    (-2.5, 0.0),
                    (2.5, 0.0),
                    (-2.5, 4.0),
                    (2.5, 4.0),
                ] {
                    ui.painter()
                        .circle_filled(r.center() + egui::vec2(dx, dy), 1.2, colour);
                }
                resp.on_hover_text("Drag to move this group of panels up or down")
                    .on_hover_cursor(egui::CursorIcon::Grab)
            })
            .inner;
        if response.drag_started() {
            dragging = Some(n);
        }
    }
    let Some(from) = dragging else {
        ctx.data_mut(|d| d.remove_temp::<usize>(id));
        return;
    };
    ctx.data_mut(|d| d.insert_temp(id, from));
    let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) else {
        ctx.data_mut(|d| d.remove_temp::<usize>(id));
        return;
    };
    let Some((_, source)) = leaves.get(from).copied() else {
        ctx.data_mut(|d| d.remove_temp::<usize>(id));
        return;
    };
    // Only groups in the same column take part.
    let column: Vec<usize> = (0..leaves.len())
        .filter(|i| {
            let r = leaves[*i].1;
            (r.left() - source.left()).abs() < 4.0 && (r.width() - source.width()).abs() < 4.0
        })
        .collect();
    let centres: Vec<f32> = column.iter().map(|i| leaves[*i].1.center().y).collect();
    let slot = slot_at(&centres, pos.y);
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        Id::new("panel_group_line"),
    ));
    if let (Some(first), Some(last)) = (column.first(), column.last()) {
        let y = if slot == 0 {
            leaves[*first].1.top()
        } else if slot >= column.len() {
            leaves[*last].1.bottom()
        } else {
            leaves[column[slot]].1.top()
        };
        painter.line_segment(
            [egui::pos2(source.left(), y), egui::pos2(source.right(), y)],
            Stroke::new(2.0, crate::theme::tokens().accent),
        );
    }
    if ctx.input(|i| i.pointer.primary_down()) {
        return;
    }
    ctx.data_mut(|d| d.remove_temp::<usize>(id));
    let Some(from_in_column) = column.iter().position(|i| *i == from) else {
        return;
    };
    let mut order: Vec<usize> = (0..column.len()).collect();
    move_item(&mut order, from_in_column, slot);
    if order.iter().copied().eq(0..column.len()) {
        return;
    }
    // Take every group of the column out and put them back in the new order.
    let nodes: Vec<egui_dock::NodeIndex> = column.iter().map(|i| leaves[*i].0).collect();
    let mut states: Vec<Option<GroupState>> = Vec::new();
    for node in &nodes {
        let tree = dock.main_surface_mut();
        let state = match &mut tree[*node] {
            egui_dock::Node::Leaf(leaf) => {
                Some((std::mem::take(&mut leaf.tabs), leaf.active, leaf.collapsed))
            }
            _ => None,
        };
        states.push(state);
    }
    for (node, source_index) in nodes.iter().zip(&order) {
        if let (Some(state), egui_dock::Node::Leaf(leaf)) = (
            states[*source_index].take(),
            &mut dock.main_surface_mut()[*node],
        ) {
            leaf.tabs = state.0;
            leaf.active = state.1;
            leaf.collapsed = state.2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("nvp-layout-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn the_default_layout_has_every_panel_once_or_in_the_window_menu() {
        let dock = default_dock();
        for tab in Tab::ALL {
            let n = dock.iter_all_tabs().filter(|(_, t)| **t == tab).count();
            let want = usize::from(!HIDDEN_BY_DEFAULT.contains(&tab));
            assert_eq!(n, want, "{tab:?}");
        }
        for group in DEFAULT_GROUPS {
            assert!(group.len() <= MAX_DEFAULT_TABS, "{group:?}");
        }
    }

    /// The titles of every default group fit its tab strip at the default panel width, so no
    /// title is cut and no scroll band is needed.
    #[test]
    fn the_titles_of_a_default_group_fit_its_strip() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, crate::theme::Mode::Dark);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let mut widths = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for group in DEFAULT_GROUPS {
                // egui_dock: the title plus 8 pt on each side, 2 pt between tabs.
                let w: f32 = group
                    .iter()
                    .map(|t| {
                        let g = egui::WidgetText::from(t.name()).into_galley(
                            ui,
                            None,
                            f32::INFINITY,
                            egui::TextStyle::Button,
                        );
                        g.size().x + 16.0 + 2.0
                    })
                    .sum();
                widths.push(w);
            }
        });
        out.textures_delta.clear();
        // Default panel width 300, minus the strip's own margins (4 + 32 for the group grip)
        // and egui_dock's fold button (24).
        let room = 300.0 - 4.0 - 32.0 - 24.0;
        for (group, w) in DEFAULT_GROUPS.iter().zip(widths) {
            assert!(w <= room, "{group:?} needs {w} of {room}");
        }
    }

    #[test]
    fn panels_can_be_hidden_shown_and_reset() {
        let mut dock = default_dock();
        apply(&mut dock, PanelRequest::Toggle(Tab::Layers));
        assert!(!is_open(&dock, Tab::Layers));
        apply(&mut dock, PanelRequest::Toggle(Tab::Layers));
        assert!(is_open(&dock, Tab::Layers));
        apply(&mut dock, PanelRequest::Toggle(Tab::History));
        apply(&mut dock, PanelRequest::Reset);
        assert!(is_open(&dock, Tab::History));
        assert_eq!(
            dock.iter_all_tabs().count(),
            Tab::ALL.len() - HIDDEN_BY_DEFAULT.len()
        );
        // A panel left out of the default opens from the Window menu.
        apply(&mut dock, PanelRequest::Toggle(Tab::Navigator));
        assert!(is_open(&dock, Tab::Navigator));
    }

    #[test]
    fn the_window_menu_shows_a_folded_or_covered_panel_instead_of_closing_it() {
        let active = |dock: &DockState<Tab>, tab: Tab| {
            let p = dock.find_tab(&tab).expect("open");
            match &dock[p.surface][p.node] {
                egui_dock::Node::Leaf(leaf) => leaf.active == p.tab && !leaf.collapsed,
                _ => false,
            }
        };
        let mut dock = default_dock();
        // Appearance's group starts folded, History lies behind it.
        assert_eq!(leaf_of(&dock, Tab::Appearance).map(|l| l.1), Some(true));
        apply(&mut dock, PanelRequest::Toggle(Tab::Appearance));
        assert!(active(&dock, Tab::Appearance));
        apply(&mut dock, PanelRequest::Toggle(Tab::History));
        assert!(active(&dock, Tab::History));
        // Once in view, the same item closes it.
        apply(&mut dock, PanelRequest::Toggle(Tab::History));
        assert!(!is_open(&dock, Tab::History));
    }

    #[test]
    fn the_last_panel_cannot_be_hidden() {
        let mut dock = DockState::new(vec![Tab::Color]);
        apply(&mut dock, PanelRequest::Toggle(Tab::Color));
        assert!(is_open(&dock, Tab::Color));
    }

    #[test]
    fn a_layout_survives_a_restart_and_bad_files_are_ignored() {
        let path = temp("layout.cbor");
        let mut dock = default_dock();
        // The user moved Layers into the top group.
        apply(&mut dock, PanelRequest::Toggle(Tab::Layers));
        dock.main_surface_mut().set_focused_node(NodeIndex::root());
        dock.push_to_focused_leaf(Tab::Layers);
        save(Some(&path), &serialize(&dock).expect("serialize"));
        let back = load(Some(&path)).expect("load");
        assert_eq!(serialize(&back), serialize(&dock));
        assert!(is_open(&back, Tab::Layers));

        std::fs::write(&path, b"{ not cbor").expect("write");
        assert!(load(Some(&path)).is_none());
        std::fs::write(&path, b"").expect("write");
        assert!(load(Some(&path)).is_none());
        std::fs::write(&path, vec![b' '; 300_000]).expect("write");
        assert!(load(Some(&path)).is_none(), "too large");
        std::fs::remove_file(&path).ok();
        assert!(load(Some(&path)).is_none(), "missing");
        assert!(load(None).is_none());
    }

    #[test]
    fn groups_move_to_the_slot_they_are_dropped_in() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        move_item(&mut v, 3, 0);
        assert_eq!(v, ['d', 'a', 'b', 'c']);
        move_item(&mut v, 0, 4);
        assert_eq!(v, ['a', 'b', 'c', 'd']);
        move_item(&mut v, 1, 2);
        assert_eq!(v, ['a', 'b', 'c', 'd'], "dropped where it already was");
        move_item(&mut v, 9, 0);
        assert_eq!(v.len(), 4);
        assert_eq!(slot_at(&[10.0, 30.0, 50.0], 35.0), 2);
        assert_eq!(slot_at(&[10.0, 30.0, 50.0], 0.0), 0);
    }
}
