//! The window's regions at five window sizes: no group of panels and no tool may be cut by the
//! bars or the window edge. Each test lays out the real bars, tool column and dock
//! (`app::chrome_regions`) in whole egui frames, with the demo document.

use egui_dock::DockState;

use crate::app::Ui;
use crate::layout;
use crate::panels::Tab;
use crate::persona::{Persona, Tool};

/// The sizes the checks run at (points): an ordinary desktop window, a small laptop window and
/// a low one.
const SIZES: [(f32, f32); 5] = [
    (1920.0, 1200.0),
    (1920.0, 1080.0),
    (1600.0, 1000.0),
    (1280.0, 720.0),
    (1024.0, 700.0),
];

struct Laid {
    /// The dock's groups: rectangle, the open tab, the body rectangle.
    groups: Vec<(egui::Rect, Tab, egui::Rect)>,
    /// The open tabs of the folded groups.
    folded: Vec<Tab>,
    tools: crate::menus::ToolColumnRects,
    /// The area between the bars (below the options bar, above the status bar).
    middle: egui::Rect,
    ctx: egui::Context,
}

fn lay_out(app: &mut Ui, dock: &mut DockState<Tab>, size: (f32, f32), frames: usize) -> Laid {
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    let mut applied = false;
    for i in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(i as f64 * 0.05),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            if !applied {
                applied = crate::theme::apply(ui.ctx(), crate::theme::mode());
            }
            crate::app::chrome_regions(ui, app, dock);
            egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, app));
        });
        out.textures_delta.clear();
    }
    let mut groups = Vec::new();
    let mut folded = Vec::new();
    for node in dock.main_surface().iter() {
        if let egui_dock::Node::Leaf(leaf) = node {
            let tab = leaf.tabs[leaf.active.0];
            groups.push((leaf.rect, tab, leaf.viewport));
            if leaf.collapsed {
                folded.push(tab);
            }
        }
    }
    let top = crate::theme::MENU_BAR_HEIGHT
        + crate::theme::PERSONA_BAR_HEIGHT
        + crate::theme::OPTIONS_BAR_HEIGHT;
    let middle = egui::Rect::from_min_max(
        egui::pos2(0.0, top),
        egui::pos2(size.0, size.1 - crate::theme::STATUS_BAR_HEIGHT),
    );
    let tools = crate::menus::tool_column_rects(&ctx).expect("the tool column was drawn");
    Laid {
        groups,
        folded,
        tools,
        middle,
        ctx,
    }
}

fn pixel_demo() -> Ui {
    let mut app = Ui::demo();
    app.persona = Persona::Pixel;
    app.tool = Tool::Brush;
    app
}

/// The part of a group's body the panel is drawn in (the body without its margins).
fn content_area(_ctx: &egui::Context, body: egui::Rect) -> egui::Rect {
    let m = layout::BODY_MARGIN.with(|c| c.get());
    egui::Rect::from_min_max(
        body.min + egui::vec2(f32::from(m.left), f32::from(m.top)),
        body.max - egui::vec2(f32::from(m.right), f32::from(m.bottom)),
    )
}

/// Every group of the default arrangement lies between the bars and the column is used to its
/// end. Every open group other than Layers shows the WHOLE of its panel (no scrolling needed),
/// a folded group is just its strip. In windows of 1000 pt and more only the default group is
/// folded and Layers shows at least six rows; in low windows (a dock under `LOW_DOCK`) the
/// Transform group is folded too, so Color shows whole and Layers keeps five rows at 1280 x 720
/// (four at 1024 x 700).
#[test]
fn no_group_of_panels_is_cut_at_any_window_size() {
    for size in SIZES {
        let mut app = pixel_demo();
        let mut dock = layout::default_dock();
        let laid = lay_out(&mut app, &mut dock, size, 6);
        let low = laid.middle.height() < layout::LOW_DOCK;
        let mut want_folded: Vec<Tab> = layout::FOLDED_BY_DEFAULT.to_vec();
        if low {
            want_folded.push(layout::LOW_FOLD);
        }
        let mut folded = laid.folded.clone();
        folded.sort_by_key(|t| *t as usize);
        want_folded.sort_by_key(|t| *t as usize);
        assert_eq!(folded, want_folded, "{size:?}: folded groups");
        assert_eq!(laid.groups.len(), 4, "{size:?}: four default groups");
        assert!(app.settings.dock_fit, "{size:?}: the fitting is still on");
        let report = || {
            laid.groups
                .iter()
                .map(|g| (g.1, g.0.height(), layout::content_need(&laid.ctx, g.1)))
                .collect::<Vec<_>>()
        };
        let mut bottom = 0.0f32;
        for (rect, tab, body) in &laid.groups {
            assert!(
                rect.top() >= laid.middle.top() - 0.5
                    && rect.bottom() <= laid.middle.bottom() + 1.5,
                "{size:?} {tab:?}: {rect:?} outside {:?}",
                laid.middle
            );
            bottom = bottom.max(rect.bottom());
            if laid.folded.contains(tab) {
                assert!(
                    (rect.height() - crate::theme::DOCK_STRIP_HEIGHT).abs() < 2.5,
                    "{size:?} {tab:?}: a folded group is its strip, {}",
                    rect.height()
                );
                continue;
            }
            assert!(
                rect.height() >= layout::MIN_GROUP.min(laid.middle.height() * 0.15) - 6.0,
                "{size:?} {tab:?}: only {} high; {:?}",
                rect.height(),
                report()
            );
            let need = layout::content_need(&laid.ctx, *tab).expect("measured");
            let area = content_area(&laid.ctx, *body);
            if *tab != Tab::Layers {
                assert!(
                    area.height() + 0.5 >= need,
                    "{size:?} {tab:?}: room {} for content {need}; {:?}",
                    area.height(),
                    report()
                );
            }
            // A body too short for its panel scrolls, and its scroll bar shows at rest.
            if area.height() + 0.5 < need {
                assert!(crate::theme::dock_scroll_style().dormant_handle_opacity > 0.3);
            }
        }
        // The column is used to the end: nothing is left empty below the last group.
        assert!(
            (bottom - laid.middle.bottom()).abs() < 1.5,
            "{size:?}: last group ends at {bottom}, the status bar at {}",
            laid.middle.bottom()
        );
        let layers = laid.groups.iter().find(|g| g.1 == Tab::Layers).unwrap();
        assert!(
            layers.0.height() >= layout::MIN_STRETCH.min(laid.middle.height() * 0.4) - 6.0,
            "{size:?}: Layers gets {}",
            layers.0.height()
        );
        let rows = visible_layer_rows(&laid);
        let want = if size.1 >= 1000.0 {
            6
        } else if size.1 >= 720.0 {
            5
        } else {
            4
        };
        assert!(
            rows >= want,
            "{size:?}: {rows} layer rows show, want {want}; {:?}",
            report()
        );
    }
}

/// The folded group opens when one of its titles is clicked (egui_dock only opens it from its
/// fold arrow), and Window > Show of one of its panels opens it too; the fitting then gives it
/// its panel's height and Layers keeps its minimum.
#[test]
fn a_folded_group_opens_from_a_title_or_the_window_menu() {
    let folded = |dock: &DockState<Tab>| {
        dock.main_surface().iter().any(|n| match n {
            egui_dock::Node::Leaf(l) => l.collapsed,
            _ => false,
        })
    };
    let mut app = pixel_demo();
    let mut dock = layout::default_dock();
    lay_out(&mut app, &mut dock, (1600.0, 1000.0), 3);
    assert!(folded(&dock));
    // A click on a title of the folded group (as `on_tab_button` notes it).
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        layout::note_tab_click(ui.ctx(), Tab::History);
        layout::unfold_clicked(ui.ctx(), &mut dock);
    });
    out.textures_delta.clear();
    assert!(!folded(&dock), "a title click opens the group");
    let laid = lay_out(&mut app, &mut dock, (1600.0, 1000.0), 6);
    let rest = laid
        .groups
        .iter()
        .find(|g| g.1 == Tab::Appearance)
        .expect("the group is there");
    assert!(
        rest.0.height() > crate::theme::DOCK_STRIP_HEIGHT + 60.0,
        "{rest:?}"
    );
    let layers = laid.groups.iter().find(|g| g.1 == Tab::Layers).unwrap();
    assert!(layers.0.height() >= layout::MIN_STRETCH - 6.0, "{layers:?}");
    // The Window menu's Show opens a folded group too.
    let mut dock = layout::default_dock();
    layout::apply(&mut dock, layout::PanelRequest::Show(Tab::Artboards));
    assert!(!folded(&dock), "Show opens the group");
}

/// The Pixel persona's 28 tools all show in the one column of a 1000 pt high window. In lower
/// windows the column scrolls: the last tool is reached with the wheel, and a tool chosen by
/// key is scrolled into view.
#[test]
fn every_tool_fits_or_the_column_scrolls_to_it() {
    for size in SIZES {
        let mut app = pixel_demo();
        let mut dock = layout::default_dock();
        let laid = lay_out(&mut app, &mut dock, size, 4);
        let t = &laid.tools;
        assert_eq!(t.tiles.len(), app.persona_tools(Persona::Pixel).len());
        let view = t.view;
        assert!(view.top() >= laid.middle.top() - 0.5, "{size:?}");
        assert!(view.bottom() <= laid.middle.bottom() + 1.5, "{size:?}");
        let all_in = t.tiles.iter().all(|r| view.contains_rect(*r));
        if size.1 >= 1000.0 {
            assert!(
                all_in,
                "{size:?}: tools cut: {:?} in {view:?} (content {})",
                t.tiles.last(),
                t.content_height
            );
        } else {
            assert!(t.content_height > view.height(), "{size:?}: scrolls");
            // The last tool, chosen by key, is scrolled into view.
            app.tool = Tool::Hand;
            let laid = lay_out(&mut app, &mut dock, size, 3);
            let last = *laid.tools.tiles.last().unwrap();
            assert!(
                laid.tools.view.contains_rect(last.shrink(0.5)),
                "{size:?}: Hand at {last:?}, view {:?}",
                laid.tools.view
            );
        }
        for r in &t.tiles {
            assert!(r.width() >= crate::menus::TOOL_TILE.x - 0.5);
            assert!(r.height() >= crate::menus::TOOL_TILE.y - 0.5);
            assert!(
                r.left() >= view.left() && r.right() <= view.right(),
                "{size:?}"
            );
        }
    }
}

/// The groups are only fitted until the person drags a separator; after that their sizes
/// stay as dragged.
#[test]
fn groups_sized_by_hand_stay_as_they_are() {
    let mut app = pixel_demo();
    assert!(app.settings.dock_fit);
    let mut dock = layout::default_dock();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
    let run = |app: &mut Ui, dock: &mut DockState<Tab>| {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            crate::app::chrome_regions(ui, app, dock);
        });
        out.textures_delta.clear();
    };
    for _ in 0..3 {
        run(&mut app, &mut dock);
    }
    // A loaded workspace (another dock with other sizes) is no drag: fitting goes on.
    if let egui_dock::Node::Vertical(split) = &mut dock.main_surface_mut()[egui_dock::NodeIndex(0)]
    {
        split.fraction = 0.5;
    }
    layout::forget_fit(&ctx);
    run(&mut app, &mut dock);
    assert!(
        app.settings.dock_fit,
        "a replaced dock keeps the fitting on"
    );
    run(&mut app, &mut dock);
    if let egui_dock::Node::Vertical(split) = &mut dock.main_surface_mut()[egui_dock::NodeIndex(0)]
    {
        split.fraction = 0.45;
    }
    run(&mut app, &mut dock);
    assert!(
        !app.settings.dock_fit,
        "a dragged separator stops the fitting"
    );
    run(&mut app, &mut dock);
    let f = match &dock.main_surface()[egui_dock::NodeIndex(0)] {
        egui_dock::Node::Vertical(split) => split.fraction,
        _ => unreachable!(),
    };
    assert!((f - 0.45).abs() < 1e-4, "{f}");
}

/// The sharing rule itself, without egui.
#[test]
fn the_room_goes_to_the_groups_that_need_it_and_the_rest_to_layers() {
    let fixed = |need| layout::Want {
        need,
        stretch: false,
        groups: 1,
    };
    let layers = layout::Want {
        need: 300.0,
        stretch: true,
        groups: 1,
    };
    let mut dock = layout::default_dock();
    let need = |leaf: &egui_dock::LeafNode<Tab>| {
        Some(if leaf.tabs.contains(&Tab::Layers) {
            layers
        } else if leaf.tabs.contains(&Tab::Color) {
            fixed(220.0)
        } else {
            fixed(150.0)
        })
    };
    // Plenty of room: Color 220, Transform 150, the last group 150, Layers the rest.
    layout::fit_column(dock.main_surface_mut(), 900.0, 1.0, 56.0, &need).unwrap();
    let fraction =
        |dock: &DockState<Tab>, i: usize| match &dock.main_surface()[egui_dock::NodeIndex(i)] {
            egui_dock::Node::Vertical(s) => s.fraction,
            _ => f32::NAN,
        };
    assert!((900.0 * fraction(&dock, 0) - 0.5 - 220.0).abs() < 1.0);
    // A very low dock: nobody is squeezed below the minimum, Layers keeps its share.
    layout::fit_column(dock.main_surface_mut(), 400.0, 1.0, 56.0, &need).unwrap();
    let top = 400.0 * fraction(&dock, 0);
    assert!(
        top >= layout::MIN_GROUP.min(400.0 * 0.2) - 1.0 && top < 220.0,
        "{top}"
    );
    // Unknown needs change nothing.
    let before = fraction(&dock, 0);
    assert!(layout::fit_column(dock.main_surface_mut(), 900.0, 1.0, 56.0, &|_| None).is_none());
    assert_eq!(fraction(&dock, 0), before);
}

/// Every group shows its open tab with one accent line under the title, inside the group's tab
/// strip (egui_dock draws no underline itself).
#[test]
fn the_open_tab_of_every_group_is_underlined_in_its_strip() {
    let mut app = pixel_demo();
    let mut dock = layout::default_dock();
    let laid = lay_out(&mut app, &mut dock, (1600.0, 1000.0), 3);
    let lines = layout::drawn_underlines(&laid.ctx);
    assert_eq!(lines.len(), laid.groups.len(), "{lines:?}");
    for (rect, tab, _) in &laid.groups {
        let strip = egui::Rect::from_min_size(
            rect.min,
            egui::vec2(rect.width(), crate::theme::DOCK_STRIP_HEIGHT),
        );
        let n = lines.iter().filter(|l| strip.contains_rect(**l)).count();
        assert_eq!(n, 1, "{tab:?}: {strip:?} {lines:?}");
    }
    for l in &lines {
        assert!((l.height() - layout::TAB_UNDERLINE).abs() < 0.01);
        assert!(l.width() >= 16.0, "{l:?}");
    }
}

/// Prints the groups' heights and needs (for measuring; run with --nocapture --ignored).
#[test]
#[ignore]
fn dock_report() {
    for size in SIZES {
        let mut app = pixel_demo();
        let mut dock = layout::default_dock();
        let laid = lay_out(&mut app, &mut dock, size, 20);
        println!("== {size:?} middle {}", laid.middle.height());
        for (rect, tab, body) in &laid.groups {
            println!(
                "  {tab:?}: group {:.0} body {:.0} need {:?}",
                rect.height(),
                body.height(),
                layout::content_need(&laid.ctx, *tab)
            );
        }
        let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = laid
            .ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
            .unwrap_or_default();
        let body = laid.groups.iter().find(|g| g.1 == Tab::Layers).unwrap().2;
        println!(
            "  layer rows visible: {} of {}; first row {:?} body top {}",
            visible_layer_rows(&laid),
            rows.len(),
            rows.first().map(|r| r.2),
            body.top()
        );
    }
}

/// How many rows of the layer list lie wholly inside the Layers group's body.
fn visible_layer_rows(laid: &Laid) -> usize {
    let Some((_, _, body)) = laid.groups.iter().find(|g| g.1 == Tab::Layers) else {
        return 0;
    };
    let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = laid
        .ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
        .unwrap_or_default();
    // The list scrolls above the panel's toolbar strip: only what its view shows counts.
    let view: Option<egui::Rect> = laid
        .ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")));
    rows.iter()
        .filter(|(_, _, r)| {
            let mut area = content_area(&laid.ctx, *body);
            if let Some(v) = view {
                area = area.intersect(v);
            }
            r.top() >= area.top() - 0.5 && r.bottom() <= area.bottom() + 0.5
        })
        .count()
}

/// Runs `frames` whole egui frames of the window in the SAME context (what the fitter
/// remembers between frames is kept, as in the real program).
fn run_frames(
    ctx: &egui::Context,
    app: &mut Ui,
    dock: &mut DockState<Tab>,
    size: (f32, f32),
    frames: usize,
    applied: &mut bool,
) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    for _ in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            if !*applied {
                *applied = crate::theme::apply(ui.ctx(), crate::theme::mode());
            }
            crate::app::chrome_regions(ui, app, dock);
            egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, app));
        });
        out.textures_delta.clear();
    }
}

/// The groups of the main column: rectangle, open tab, content area, folded.
fn groups_of(
    ctx: &egui::Context,
    dock: &DockState<Tab>,
) -> Vec<(egui::Rect, Tab, egui::Rect, bool)> {
    dock.main_surface()
        .iter()
        .filter_map(|n| match n {
            egui_dock::Node::Leaf(l) => Some((
                l.rect,
                l.tabs[l.active.0],
                content_area(ctx, l.viewport),
                l.collapsed,
            )),
            _ => None,
        })
        .collect()
}

/// Opening the folded group in a running window (the fitter's memory kept between frames)
/// re-fits the column: the fitting stays on, the opened group gets the height its panel needs
/// or a fair share, and Layers never keeps empty room below its rows while another group is
/// cut. Folding it again gives the room back.
#[test]
fn opening_the_folded_group_refits_the_column() {
    for size in [(1600.0, 1000.0), (1920.0, 1080.0), (1690.0, 862.0)] {
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        let mut dock = layout::default_dock();
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        assert!(app.settings.dock_fit, "{size:?}");
        // A title click on the folded group, in the same window.
        layout::unfold_group_of(&mut dock, Tab::Appearance);
        run_frames(&ctx, &mut app, &mut dock, size, 8, &mut applied);
        let groups = groups_of(&ctx, &dock);
        let report = || {
            groups
                .iter()
                .map(|g| {
                    (
                        g.1,
                        g.0.height(),
                        g.2.height(),
                        layout::content_need(&ctx, g.1),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert!(
            app.settings.dock_fit,
            "{size:?}: opening a group is no drag; {:?}",
            report()
        );
        let rest = groups.iter().find(|g| g.1 == Tab::Appearance).unwrap();
        assert!(!rest.3, "{size:?}: open");
        let need = layout::content_need(&ctx, Tab::Appearance).expect("measured");
        // Its whole panel when four open groups fit (1080 pt), else a fair squeezed share.
        let enough = if size.1 >= 1080.0 {
            rest.2.height() + 0.5 >= need
        } else {
            rest.0.height() >= layout::MIN_GROUP - 6.0
        };
        assert!(
            enough,
            "{size:?}: the opened group is a sliver; {:?}",
            report()
        );
        // Layers keeps no unused room while another group is cut.
        let layers = groups.iter().find(|g| g.1 == Tab::Layers).unwrap();
        let layers_need = layout::content_need(&ctx, Tab::Layers).expect("measured");
        let spare = layers.2.height() - layers_need;
        let cut: Vec<_> = groups
            .iter()
            .filter(|g| g.1 != Tab::Layers && !g.3)
            .filter(|g| g.2.height() + 0.5 < layout::content_need(&ctx, g.1).unwrap_or(0.0))
            .map(|g| g.1)
            .collect();
        assert!(
            spare <= 2.0 || cut.is_empty(),
            "{size:?}: Layers keeps {spare} spare while {cut:?} are cut; {:?}",
            report()
        );
        // The column is still used to its end.
        let bottom = groups.iter().map(|g| g.0.bottom()).fold(0.0, f32::max);
        assert!(
            (bottom - (size.1 - crate::theme::STATUS_BAR_HEIGHT)).abs() < 1.5,
            "{size:?}: ends at {bottom}"
        );
        // Folding it again gives the room back: it is its strip again (within the 2 pt egui_dock
        // leaves the last of two folded groups, as `no_group_of_panels_is_cut_at_any_window_size`
        // allows; at 862 pt Transform is folded too, the column being too low for it).
        layout::fold_group_of(&mut dock, Tab::Appearance);
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        assert!(app.settings.dock_fit, "{size:?}: folding is no drag");
        let groups = groups_of(&ctx, &dock);
        let rest = groups.iter().find(|g| g.1 == Tab::Appearance).unwrap();
        assert!(
            (rest.0.height() - crate::theme::DOCK_STRIP_HEIGHT).abs() < 2.5,
            "{size:?}: folded again {}; {:?}",
            rest.0.height(),
            groups
                .iter()
                .map(|g| (g.1, g.3, g.0.height()))
                .collect::<Vec<_>>()
        );
    }
}

/// The same after the person sized the column by hand (fitting off): opening the folded group
/// takes the room Layers does not need under its rows before it squeezes anyone.
#[test]
fn opening_a_group_after_a_hand_sized_column_takes_the_room_layers_does_not_need() {
    for size in [(1600.0, 1000.0), (1690.0, 862.0)] {
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        // Two layers: Layers needs much less than the room it gets.
        app.doc = nvp_core::Document::new(800, 600, 72.0);
        let a = app
            .doc
            .add_layer(None, "a", nvp_core::LayerKind::Pixel)
            .unwrap();
        app.doc
            .add_layer(None, "b", nvp_core::LayerKind::Pixel)
            .unwrap();
        app.select_only(a);
        let mut dock = layout::default_dock();
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        // As after a separator drag: the sizes stay the person's.
        let mut s = app.settings.clone();
        s.dock_fit = false;
        app.set_preferences(s);
        // Some frames with the sizes as they are, as after the drag.
        run_frames(&ctx, &mut app, &mut dock, size, 3, &mut applied);
        // History with a long list, so the opened group needs more than its floor.
        let id = app.doc.roots().last().copied().expect("a layer");
        for i in 0..30 {
            app.exec(nvp_core::SetOpacity::new(id, 0.5 + i as f32 / 100.0));
        }
        layout::unfold_group_of(&mut dock, Tab::Appearance);
        for node in dock.main_surface_mut().iter_mut() {
            if let egui_dock::Node::Leaf(l) = node
                && let Some(i) = l.tabs.iter().position(|t| *t == Tab::History)
            {
                l.active = egui_dock::TabIndex(i);
            }
        }
        run_frames(&ctx, &mut app, &mut dock, size, 8, &mut applied);
        assert!(!app.settings.dock_fit, "{size:?}");
        let groups = groups_of(&ctx, &dock);
        let layers = groups.iter().find(|g| g.1 == Tab::Layers).unwrap();
        let layers_need = layout::content_need(&ctx, Tab::Layers).expect("measured");
        let spare = layers.2.height() - layers_need;
        let cut: Vec<_> = groups
            .iter()
            .filter(|g| g.1 != Tab::Layers && !g.3)
            .filter(|g| g.2.height() + 0.5 < layout::content_need(&ctx, g.1).unwrap_or(0.0))
            .map(|g| (g.1, g.2.height()))
            .collect();
        assert!(
            spare <= 2.0 || cut.is_empty(),
            "{size:?}: Layers keeps {spare} spare while {cut:?} are cut"
        );
        let bottom = groups.iter().map(|g| g.0.bottom()).fold(0.0, f32::max);
        assert!(
            (bottom - (size.1 - crate::theme::STATUS_BAR_HEIGHT)).abs() < 1.5,
            "{size:?}: ends at {bottom}"
        );
    }
}

/// Opening the folded History group by hand (fitting on) in a window too low for four open
/// groups folds the groups used least recently (the never-used Transform before the Colour
/// group the person pressed in) instead of squeezing every group: Layers keeps six rows and
/// every open group shows its whole panel. Where four fit, nothing else folds.
#[test]
fn opening_a_fourth_group_folds_the_one_used_least_instead_of_squeezing() {
    // Window, steps of history, Transform folded, Colour folded.
    for (size, steps, transform, colour_folds) in [
        ((1600.0, 1000.0), 4, true, false),
        ((1600.0, 1000.0), 12, true, true),
        ((1600.0, 1294.0), 4, false, false),
    ] {
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        // A few steps of history, so the opened group needs some room.
        let id = app.doc.roots().last().copied().expect("a layer");
        for i in 0..steps {
            app.exec(nvp_core::SetOpacity::new(id, 0.5 + i as f32 / 100.0));
        }
        let mut dock = layout::default_dock();
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        // The person used the Colour panel: it folds only after the never-used Transform.
        let colour = groups_of(&ctx, &dock)
            .iter()
            .find(|g| g.1 == Tab::Color)
            .map(|g| g.0)
            .expect("colour group");
        let at = colour.center();
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![press(true)],
            vec![press(false)],
            vec![egui::Event::PointerGone],
        ] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                crate::app::chrome_regions(ui, &mut app, &mut dock);
                egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, &mut app));
            });
            out.textures_delta.clear();
        }
        // A click on the folded group's History title.
        layout::unfold_group_of(&mut dock, Tab::History);
        for node in dock.main_surface_mut().iter_mut() {
            if let egui_dock::Node::Leaf(l) = node
                && let Some(i) = l.tabs.iter().position(|t| *t == Tab::History)
            {
                l.active = egui_dock::TabIndex(i);
            }
        }
        run_frames(&ctx, &mut app, &mut dock, size, 10, &mut applied);
        assert!(app.settings.dock_fit, "{size:?}: opening is no drag");
        let groups = groups_of(&ctx, &dock);
        let report = || {
            groups
                .iter()
                .map(|g| (g.1, g.3, g.2.height(), layout::content_need(&ctx, g.1)))
                .collect::<Vec<_>>()
        };
        assert!(!is_folded(&dock, Tab::History), "{size:?}: History open");
        assert_eq!(
            (
                is_folded(&dock, Tab::Transform),
                is_folded(&dock, Tab::Color)
            ),
            (transform, colour_folds),
            "{size:?} {steps}: {:?}",
            report()
        );
        for g in groups.iter().filter(|g| g.1 != Tab::Layers && !g.3) {
            let need = layout::content_need(&ctx, g.1).expect("measured");
            assert!(
                g.2.height() + 0.5 >= need,
                "{size:?}: {:?} cut; {:?}",
                g.1,
                report()
            );
        }
        let laid = Laid {
            groups: dock
                .main_surface()
                .iter()
                .filter_map(|n| match n {
                    egui_dock::Node::Leaf(l) => Some((l.rect, l.tabs[l.active.0], l.viewport)),
                    _ => None,
                })
                .collect(),
            folded: vec![],
            tools: crate::menus::tool_column_rects(&ctx).expect("tools"),
            middle: egui::Rect::NOTHING,
            ctx: ctx.clone(),
        };
        let rows = visible_layer_rows(&laid);
        assert!(
            rows >= 6,
            "{size:?}: Layers shows {rows} rows; {:?}",
            report()
        );
        // Folding History again opens what was folded for it.
        layout::fold_group_of(&mut dock, Tab::History);
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        assert!(
            !is_folded(&dock, Tab::Transform) && !is_folded(&dock, Tab::Color),
            "{size:?} {steps}: the room is given back"
        );
        assert!(app.settings.dock_fit, "{size:?}: still fitted");
    }
}

/// Whether the group holding `tab` is folded.
fn is_folded(dock: &DockState<Tab>, tab: Tab) -> bool {
    dock.main_surface().iter().any(|n| match n {
        egui_dock::Node::Leaf(l) => l.collapsed && l.tabs.contains(&tab),
        _ => false,
    })
}

/// In a low window the Transform group folds itself; when the window grows it opens again, and
/// when the person opens it in the low window it stays open (the fitting stays on). A group
/// folded only for the low window is saved open.
#[test]
fn a_low_window_folds_the_transform_group_until_it_grows() {
    let ctx = egui::Context::default();
    let mut applied = false;
    let mut app = pixel_demo();
    let mut dock = layout::default_dock();
    run_frames(&ctx, &mut app, &mut dock, (1280.0, 720.0), 6, &mut applied);
    assert!(is_folded(&dock, Tab::Transform), "folded in a low window");
    assert!(app.settings.dock_fit);
    // Saved open, so the next start in a larger window does not keep it folded.
    let saved = layout::from_bytes(&layout::for_saving(&ctx, &dock).unwrap()).unwrap();
    assert!(!is_folded(&saved, Tab::Transform), "saved open");
    assert!(
        is_folded(&saved, Tab::Appearance),
        "the default fold is kept"
    );
    // The window grows: the group opens again.
    run_frames(&ctx, &mut app, &mut dock, (1600.0, 1000.0), 6, &mut applied);
    assert!(
        !is_folded(&dock, Tab::Transform),
        "open again in a large window"
    );
    assert!(app.settings.dock_fit, "no drag");
    // Low again: folded again; the person opens it: it stays open, and fitting stays on.
    run_frames(&ctx, &mut app, &mut dock, (1280.0, 720.0), 6, &mut applied);
    assert!(is_folded(&dock, Tab::Transform));
    layout::unfold_group_of(&mut dock, Tab::Transform);
    run_frames(&ctx, &mut app, &mut dock, (1280.0, 720.0), 8, &mut applied);
    assert!(
        !is_folded(&dock, Tab::Transform),
        "opened by the person, left open"
    );
    assert!(app.settings.dock_fit, "opening is no drag");
    let groups = groups_of(&ctx, &dock);
    let bottom = groups.iter().map(|g| g.0.bottom()).fold(0.0, f32::max);
    assert!(
        (bottom - (720.0 - crate::theme::STATUS_BAR_HEIGHT)).abs() < 1.5,
        "ends at {bottom}"
    );
    let layers = groups.iter().find(|g| g.1 == Tab::Layers).unwrap();
    assert!(layers.0.height() >= layout::MIN_GROUP - 6.0, "{layers:?}");
}

/// A dock of one persona at one size, laid out in a running window.
fn persona_dock(persona: Persona, size: (f32, f32)) -> (egui::Context, DockState<Tab>) {
    let ctx = egui::Context::default();
    let mut applied = false;
    let mut app = Ui::demo();
    app.persona = persona;
    app.tool = app
        .persona_tools(persona)
        .first()
        .copied()
        .unwrap_or_default();
    let mut dock = layout::default_dock();
    if persona == Persona::Export {
        layout::apply(&mut dock, layout::PanelRequest::ExportPersona(true));
    }
    run_frames(&ctx, &mut app, &mut dock, size, 10, &mut applied);
    (ctx, dock)
}

fn content_width(ctx: &egui::Context, tab: Tab) -> Option<f32> {
    ctx.data(|d| d.get_temp(egui::Id::new(("panel_content_width", tab))))
}

/// The other personas and their open panels fit the dock as the Pixel one does: no group is
/// cut by the bars, the column is used to its end, every open group other than Layers (and the
/// long Export panel) shows the whole of its panel, nothing is wider than the dock, and no
/// group holds more tabs than its strip shows (the Export persona opens the Export panel).
#[test]
fn every_persona_fits_the_dock_at_every_window_size() {
    for persona in Persona::ALL {
        for size in SIZES {
            let (ctx, dock) = persona_dock(persona, size);
            let groups = groups_of(&ctx, &dock);
            let middle_bottom = size.1 - crate::theme::STATUS_BAR_HEIGHT;
            let report = || {
                groups
                    .iter()
                    .map(|g| (g.1, g.0.height(), layout::content_need(&ctx, g.1)))
                    .collect::<Vec<_>>()
            };
            let bottom = groups.iter().map(|g| g.0.bottom()).fold(0.0, f32::max);
            assert!(
                (bottom - middle_bottom).abs() < 1.5,
                "{persona:?} {size:?}: ends at {bottom}; {:?}",
                report()
            );
            for (rect, tab, area, folded) in &groups {
                assert!(
                    rect.bottom() <= middle_bottom + 1.5,
                    "{persona:?} {size:?} {tab:?}"
                );
                if *folded {
                    continue;
                }
                let wide = content_width(&ctx, *tab).unwrap_or(0.0);
                assert!(
                    wide <= area.width() + 0.5,
                    "{persona:?} {size:?} {tab:?}: {wide} wide in {}",
                    area.width()
                );
                if *tab == Tab::Layers || *tab == Tab::Export {
                    continue;
                }
                let need = layout::content_need(&ctx, *tab).expect("measured");
                assert!(
                    area.height() + 0.5 >= need,
                    "{persona:?} {size:?} {tab:?}: room {} for {need}; {:?}",
                    area.height(),
                    report()
                );
            }
            for node in dock.main_surface().iter() {
                if let egui_dock::Node::Leaf(l) = node {
                    assert!(
                        l.tabs.len() <= layout::MAX_DEFAULT_TABS,
                        "{persona:?}: {:?}",
                        l.tabs
                    );
                }
            }
        }
    }
}

/// Prints every persona's groups (for measuring; run with --nocapture --ignored).
#[test]
#[ignore]
fn persona_report() {
    for persona in Persona::ALL {
        for size in SIZES {
            let (ctx, dock) = persona_dock(persona, size);
            println!("== {persona:?} {size:?}");
            for (rect, tab, area, folded) in groups_of(&ctx, &dock) {
                println!(
                    "  {tab:?}{}: group {:.0} area {:.0}x{:.0} need {:?} wide {:?}",
                    if folded { " (folded)" } else { "" },
                    rect.height(),
                    area.width(),
                    area.height(),
                    layout::content_need(&ctx, tab),
                    content_width(&ctx, tab)
                );
            }
        }
    }
}

/// While Free Transform runs, the Transform panel shows its numbers laid out like the Transform
/// panel: in every mode the panel fits the dock's width, and in a 1000 pt window the group
/// shows it whole (it is about as tall as the plain Transform panel was).
#[test]
fn the_free_transform_panel_fits_its_group() {
    use crate::xfdeform::XfMode;
    for size in [(1600.0, 1000.0), (1920.0, 1080.0)] {
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        let mut dock = layout::default_dock();
        run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
        let plain = layout::content_need(&ctx, Tab::Transform).expect("measured");
        app.begin_free_transform(None).expect("starts");
        for mode in XfMode::ALL {
            if app.set_free_mode(mode).is_err() {
                continue;
            }
            run_frames(&ctx, &mut app, &mut dock, size, 8, &mut applied);
            let groups = groups_of(&ctx, &dock);
            let (_, _, area, _) = groups.iter().find(|g| g.1 == Tab::Transform).unwrap();
            let need = layout::content_need(&ctx, Tab::Transform).expect("measured");
            let wide = content_width(&ctx, Tab::Transform).unwrap_or(0.0);
            println!("{size:?} {mode:?}: need {need} (plain {plain}) wide {wide}");
            assert!(
                wide <= area.width() + 0.5,
                "{mode:?}: {wide} in {}",
                area.width()
            );
            assert!(
                area.height() + 0.5 >= need,
                "{size:?} {mode:?}: room {} for {need}",
                area.height()
            );
            if mode == XfMode::Free {
                assert!(need <= plain + 140.0, "{need} against {plain}");
            }
        }
        app.cancel_free_transform();
    }
}

/// The groups of the main area from the top: tabs and whether folded.
fn leaves(dock: &DockState<Tab>) -> Vec<(Vec<Tab>, bool)> {
    dock.main_surface()
        .iter()
        .filter_map(|n| match n {
            egui_dock::Node::Leaf(l) => Some((l.tabs.clone(), l.collapsed)),
            _ => None,
        })
        .collect()
}

/// The Export persona puts the Export panel in a group of its own at the top (no default group
/// has room for a fourth title) and folds Color; leaving it gives the arrangement back. An
/// Export panel the person placed elsewhere only comes to the front.
#[test]
fn the_export_persona_gets_its_own_group_and_gives_it_back() {
    let mut dock = layout::default_dock();
    let before = leaves(&dock);
    layout::apply(&mut dock, layout::PanelRequest::ExportPersona(true));
    let now = leaves(&dock);
    assert_eq!(now[0], (vec![Tab::Export], false), "{now:?}");
    assert!(is_folded(&dock, Tab::Color));
    assert_eq!(now.len(), before.len() + 1);
    layout::apply(&mut dock, layout::PanelRequest::ExportPersona(false));
    assert_eq!(leaves(&dock), before);
    // Placed by the person in another group: it stays there.
    let mut dock = layout::default_dock();
    layout::apply(&mut dock, layout::PanelRequest::Toggle(Tab::Channels));
    layout::apply(&mut dock, layout::PanelRequest::Toggle(Tab::Export));
    let placed = leaves(&dock);
    layout::apply(&mut dock, layout::PanelRequest::ExportPersona(true));
    assert_eq!(leaves(&dock).len(), placed.len());
    layout::apply(&mut dock, layout::PanelRequest::ExportPersona(false));
    assert!(layout::is_open(&dock, Tab::Export), "not taken away");
}

/// A separator dragged with the pointer moves the groups by as much as the pointer moved, and
/// the drag stops the automatic fitting.
#[test]
fn a_separator_follows_the_pointer() {
    let mut app = pixel_demo();
    let mut dock = layout::default_dock();
    let ctx = egui::Context::default();
    let size = (1600.0, 1000.0);
    let mut applied = false;
    run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
    let groups = groups_of(&ctx, &dock);
    let (first, second) = (groups[0].0, groups[1].0);
    let start = egui::pos2(first.center().x, (first.bottom() + second.top()) / 2.0);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    let frame = |app: &mut Ui, dock: &mut DockState<Tab>, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            crate::app::chrome_regions(ui, app, dock);
            egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, app));
        });
        out.textures_delta.clear();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut app, &mut dock, vec![egui::Event::PointerMoved(start)]);
    frame(&mut app, &mut dock, vec![button(start, true)]);
    let mut p = start;
    for _ in 0..10 {
        p.y += 3.0;
        frame(&mut app, &mut dock, vec![egui::Event::PointerMoved(p)]);
    }
    frame(&mut app, &mut dock, vec![button(p, false)]);
    for _ in 0..4 {
        frame(&mut app, &mut dock, Vec::new());
    }
    let after = groups_of(&ctx, &dock);
    let moved = after[1].0.top() - second.top();
    assert!(!app.settings.dock_fit, "the drag stops the fitting");
    assert!((moved - 30.0).abs() < 4.0, "the second group moved {moved}");
}

/// One frame of the window with these input events (same context, as in the real program).
fn input_frame(
    ctx: &egui::Context,
    app: &mut Ui,
    dock: &mut DockState<Tab>,
    size: (f32, f32),
    events: Vec<egui::Event>,
) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        crate::app::apply_panel_request(ui.ctx(), app, dock);
        crate::app::chrome_regions(ui, app, dock);
        egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, app));
    });
    out.textures_delta.clear();
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Presses on the separator under the first group, moves the pointer by `rise` in `steps`
/// moves (each followed by two frames without input) and lets go. The first `jumps` moves are
/// preceded by one frame with the pointer at the window's corner.
fn drag_first_separator(
    ctx: &egui::Context,
    app: &mut Ui,
    dock: &mut DockState<Tab>,
    size: (f32, f32),
    rise: f32,
    steps: usize,
    jumps: usize,
) {
    let groups = groups_of(ctx, dock);
    let (first, second) = (groups[0].0, groups[1].0);
    let start = egui::pos2(first.center().x, (first.bottom() + second.top()) / 2.0);
    input_frame(ctx, app, dock, size, vec![egui::Event::PointerMoved(start)]);
    input_frame(ctx, app, dock, size, vec![primary(start, true)]);
    let mut p = start;
    for i in 0..steps {
        p.y += rise / steps as f32;
        if i < jumps {
            let corner = egui::pos2(-20.0, -40.0);
            input_frame(
                ctx,
                app,
                dock,
                size,
                vec![egui::Event::PointerMoved(corner)],
            );
        }
        input_frame(ctx, app, dock, size, vec![egui::Event::PointerMoved(p)]);
        for _ in 0..2 {
            input_frame(ctx, app, dock, size, Vec::new());
        }
    }
    input_frame(ctx, app, dock, size, vec![primary(p, false)]);
    for _ in 0..4 {
        input_frame(ctx, app, dock, size, Vec::new());
    }
}

/// The pattern a real drag produced (absolute pointer moves of an automation tool): several frames
/// for every move, and on some moves the pointer is reported at the window's corner for one
/// frame and then where it really is. egui_dock clamped the separator at the end of its split
/// while the pointer was at the corner and then added the whole way back, so a 30 pt drag moved
/// the groups about 390 pt. The separator must end where the pointer is.
#[test]
fn a_separator_follows_the_pointer_when_it_jumps_out_of_the_window_and_back() {
    for (rise, jumps) in [(30.0f32, 1usize), (96.0, 2), (-60.0, 3), (24.0, 0)] {
        let mut app = pixel_demo();
        let mut dock = layout::default_dock();
        let ctx = egui::Context::default();
        let size = (1600.0, 1000.0);
        let mut applied = false;
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        let second = groups_of(&ctx, &dock)[1].0;
        drag_first_separator(&ctx, &mut app, &mut dock, size, rise, 6, jumps);
        let moved = groups_of(&ctx, &dock)[1].0.top() - second.top();
        assert!(!app.settings.dock_fit, "the drag stops the fitting");
        assert!(
            (moved - rise).abs() < 2.0,
            "a {rise} pt drag with {jumps} jumps moved the second group {moved}"
        );
    }
}

/// Groups sized by hand stay as they are, but a window made low never crushes them: Layers
/// keeps at least three rows, Transform folds itself, and every open group keeps its strip and
/// a few rows. Resetting the panels gives the fitted, folded arrangement of a low window back.
#[test]
fn a_low_window_never_crushes_groups_sized_by_hand() {
    let mut app = pixel_demo();
    let mut dock = layout::default_dock();
    let ctx = egui::Context::default();
    let big = (1920.0, 1200.0);
    let mut applied = false;
    run_frames(&ctx, &mut app, &mut dock, big, 6, &mut applied);
    // Color dragged far down: only as far as the floors below it allow.
    drag_first_separator(&ctx, &mut app, &mut dock, big, 700.0, 20, 0);
    assert!(!app.settings.dock_fit);
    let check = |ctx: &egui::Context, dock: &DockState<Tab>, size: (f32, f32)| {
        let groups = groups_of(ctx, dock);
        let middle = size.1
            - crate::theme::MENU_BAR_HEIGHT
            - crate::theme::PERSONA_BAR_HEIGHT
            - crate::theme::OPTIONS_BAR_HEIGHT
            - crate::theme::STATUS_BAR_HEIGHT;
        for (rect, tab, _, folded) in &groups {
            if *folded {
                continue;
            }
            let floor = if *tab == Tab::Layers {
                layout::MIN_STRETCH.min(middle * 0.4)
            } else {
                layout::MIN_GROUP.min(middle * 0.15)
            };
            assert!(
                rect.height() >= floor - 6.0,
                "{size:?} {tab:?}: {} high, floor {floor}",
                rect.height()
            );
        }
        let laid = Laid {
            groups: dock
                .main_surface()
                .iter()
                .filter_map(|n| match n {
                    egui_dock::Node::Leaf(l) => Some((l.rect, l.tabs[l.active.0], l.viewport)),
                    _ => None,
                })
                .collect(),
            folded: groups.iter().filter(|g| g.3).map(|g| g.1).collect(),
            tools: crate::menus::tool_column_rects(ctx).expect("drawn"),
            middle: egui::Rect::NOTHING,
            ctx: ctx.clone(),
        };
        (visible_layer_rows(&laid), laid.folded)
    };
    let (rows, _) = check(&ctx, &dock, big);
    assert!(rows >= 3, "{rows} rows in the big window");
    for size in [(1280.0, 720.0), (1024.0, 700.0)] {
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        assert!(!app.settings.dock_fit, "{size:?}: the hand sizes stay");
        let (rows, folded) = check(&ctx, &dock, size);
        assert!(rows >= 3, "{size:?}: {rows} layer rows show");
        assert!(folded.contains(&layout::LOW_FOLD), "{size:?}: {folded:?}");
    }
    // Window > Reset Panel Layout in the low window: fitted again, Transform folded.
    let low = (1024.0, 700.0);
    app.panel_request = Some(layout::PanelRequest::Reset);
    for _ in 0..6 {
        input_frame(&ctx, &mut app, &mut dock, low, Vec::new());
    }
    assert!(app.settings.dock_fit, "Reset turns the fitting on");
    let groups = groups_of(&ctx, &dock);
    assert!(
        groups.iter().any(|g| g.1 == layout::LOW_FOLD && g.3),
        "Reset folds Transform in a low window: {groups:?}"
    );
}

/// Where the Layers panel's toolbar was drawn in the last frame.
fn layers_toolbar(ctx: &egui::Context) -> egui::Rect {
    ctx.data(|d| d.get_temp(egui::Id::new("test_layers_toolbar")))
        .expect("the Layers toolbar was drawn")
}

/// The Layers toolbar (a strip at the bottom of the Layers group) stays where it is when the
/// selection changes: the Transform group under it used to grow when a layer with content was
/// chosen (its rows) and shrink without one (a line of text), so the toolbar jumped about 85 pt
/// and the next click on it landed in Transform's X field. Docked and floating.
#[test]
fn the_layers_toolbar_stays_put_when_the_selection_changes() {
    for floating in [false, true] {
        for size in [(1600.0, 1000.0), (1920.0, 1200.0)] {
            let ctx = egui::Context::default();
            let mut applied = false;
            let mut app = pixel_demo();
            if floating {
                app.settings.layout = crate::floating::UiLayout::Floating;
            }
            let pixel = app
                .doc
                .add_layer(None, "painted", nvp_core::LayerKind::Pixel)
                .unwrap();
            if let Some(img) = app.doc.pixels_mut(pixel) {
                img.fill_rect(10, 10, 40, 40, [200, 40, 40, 255]);
            }
            let group = app
                .doc
                .add_layer(None, "empty group", nvp_core::LayerKind::Group)
                .unwrap();
            let mut dock = layout::default_dock();
            app.selected = None;
            run_frames(&ctx, &mut app, &mut dock, size, 8, &mut applied);
            let start = layers_toolbar(&ctx);
            for pick in [Some(pixel), None, Some(group), Some(pixel), None] {
                match pick {
                    Some(id) => app.select_only(id),
                    None => app.selected = None,
                }
                for _ in 0..4 {
                    run_frames(&ctx, &mut app, &mut dock, size, 1, &mut applied);
                    let now = layers_toolbar(&ctx);
                    assert!(
                        (now.top() - start.top()).abs() < 0.5,
                        "floating {floating} {size:?} {pick:?}: toolbar at {now:?}, was {start:?}"
                    );
                }
            }
            assert!(app.settings.dock_fit, "the fitting stays on");
        }
    }
}

/// Whether the row of `id` lies wholly inside the Layers list's view.
fn row_in_view(ctx: &egui::Context, id: nvp_core::LayerId) -> bool {
    let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
        .unwrap_or_default();
    let view: egui::Rect = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
        .expect("the list was drawn");
    rows.iter()
        .find(|r| r.0 == id)
        .is_some_and(|r| view.contains_rect(r.2.shrink(0.5)))
}

/// A layer made (or chosen) while the Layers list is scrolled away from it is scrolled into
/// view, and the selected layer's blend mode and opacity stay above the list when it scrolls.
#[test]
fn a_new_or_chosen_layer_is_scrolled_into_the_list() {
    let size = (1280.0, 720.0);
    let ctx = egui::Context::default();
    let mut applied = false;
    let mut app = pixel_demo();
    let mut first = None;
    for i in 0..40 {
        let id = app
            .doc
            .add_layer(None, format!("Layer {i}"), nvp_core::LayerKind::Pixel)
            .unwrap();
        first.get_or_insert(id);
    }
    let mut dock = layout::default_dock();
    run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
    let view: egui::Rect = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
        .unwrap();
    // The wheel over the list scrolls it far down; then the pointer goes to the canvas.
    let over = view.center();
    input_frame(
        &ctx,
        &mut app,
        &mut dock,
        size,
        vec![egui::Event::PointerMoved(over)],
    );
    for _ in 0..6 {
        input_frame(
            &ctx,
            &mut app,
            &mut dock,
            size,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -2000.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }],
        );
    }
    let away = egui::pos2(500.0, 400.0);
    input_frame(
        &ctx,
        &mut app,
        &mut dock,
        size,
        vec![egui::Event::PointerMoved(away)],
    );
    run_frames(&ctx, &mut app, &mut dock, size, 2, &mut applied);
    // The head with the opacity stays above the scrolled list.
    let scrolled: egui::Rect = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
        .unwrap();
    assert!(
        (scrolled.top() - view.top()).abs() < 0.5,
        "the list view moved"
    );
    app.add_layer(nvp_core::LayerKind::Pixel);
    let new = app.selected.expect("the new layer is selected");
    assert!(
        !row_in_view(&ctx, new),
        "the test needs the new row out of view first"
    );
    run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
    let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
        .unwrap_or_default();
    assert!(
        row_in_view(&ctx, new),
        "the new layer's row is scrolled into view: {:?} view {scrolled:?}",
        rows.iter().find(|r| r.0 == new)
    );
    // A layer chosen elsewhere (here: the lowest one) is scrolled to as well.
    let low = first.unwrap();
    app.select_only(low);
    run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
    assert!(
        row_in_view(&ctx, low),
        "the chosen layer's row is scrolled into view"
    );
}

/// The separator's grab zone lies on and above its line, never over the tab strip of the group
/// below: a press 3 pt under the line on a title chooses that tab and a drag from there does not
/// move the separator; a press 3 pt above the line drags it. Docked and floating.
#[test]
fn a_press_on_a_title_under_a_separator_does_not_drag_it() {
    for floating in [false, true] {
        let size = (1600.0, 1000.0);
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        if floating {
            app.settings.layout = crate::floating::UiLayout::Floating;
        }
        let mut dock = layout::default_dock();
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        let groups = groups_of(&ctx, &dock);
        let (first, second) = (groups[0].0, groups[1].0);
        let line = (first.bottom() + second.top()) / 2.0;
        let drag = |app: &mut Ui, dock: &mut DockState<Tab>, from: egui::Pos2| {
            input_frame(&ctx, app, dock, size, vec![egui::Event::PointerMoved(from)]);
            input_frame(&ctx, app, dock, size, vec![primary(from, true)]);
            let mut p = from;
            for _ in 0..10 {
                p.y += 4.0;
                input_frame(&ctx, app, dock, size, vec![egui::Event::PointerMoved(p)]);
            }
            input_frame(&ctx, app, dock, size, vec![primary(p, false)]);
            for _ in 0..4 {
                input_frame(&ctx, app, dock, size, Vec::new());
            }
        };
        // Over the first title of the lower group, just under the line.
        let below = egui::pos2(second.left() + 30.0, second.top() + 3.0);
        drag(&mut app, &mut dock, below);
        let after = groups_of(&ctx, &dock);
        assert!(
            (after[1].0.top() - second.top()).abs() < 1.0,
            "floating {floating}: a press on the title moved the separator: {} -> {}",
            second.top(),
            after[1].0.top()
        );
        assert!(app.settings.dock_fit, "floating {floating}: no drag");
        assert_eq!(
            after.len(),
            groups.len(),
            "floating {floating}: the tab stays"
        );
        // Just above the line it is the separator's.
        let above = egui::pos2(first.center().x, line - 3.0);
        drag(&mut app, &mut dock, above);
        let after = groups_of(&ctx, &dock);
        assert!(
            (after[1].0.top() - second.top() - 40.0).abs() < 4.0,
            "floating {floating}: the drag above the line moved it {}",
            after[1].0.top() - second.top()
        );
    }
}

/// The selected layer's row is scrolled into the Layers list again after a layout switch and
/// after Reset Panel Layout, although the selection did not change: the list is laid out anew
/// there (a new scroll position, another height) and used to leave the row out of view. The
/// row starts at the bottom edge of a taller list each time (floating, or with Color folded),
/// so the shorter list after the switch or the reset would cut it.
#[test]
fn the_selected_layer_stays_in_view_after_a_layout_switch_or_a_panel_reset() {
    let size = (1280.0, 720.0);
    let ctx = egui::Context::default();
    let mut applied = false;
    let mut app = pixel_demo();
    app.settings.layout = crate::floating::UiLayout::Floating;
    let mut ids = Vec::new();
    for i in 0..40 {
        let id = app
            .doc
            .add_layer(None, format!("Layer {i}"), nvp_core::LayerKind::Pixel)
            .unwrap();
        ids.push(id);
    }
    let mut dock = layout::default_dock();
    let away = egui::pos2(600.0, 300.0);
    input_frame(
        &ctx,
        &mut app,
        &mut dock,
        size,
        vec![egui::Event::PointerMoved(away)],
    );
    run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
    let check = |app: &mut Ui, dock: &mut DockState<Tab>, id, step: &str| {
        for _ in 0..8 {
            input_frame(&ctx, app, dock, size, vec![]);
        }
        assert_eq!(app.selected, Some(id));
        assert!(
            row_in_view(&ctx, id),
            "{step}: the selected row is out of view"
        );
    };
    // Floating, the lowest of the forty chosen: scrolled to the bottom edge of the list.
    app.select_only(ids[0]);
    check(&mut app, &mut dock, ids[0], "chosen while floating");
    // Docked: the list is shorter.
    let mut s = app.settings.clone();
    s.layout = crate::floating::UiLayout::Docked;
    app.set_preferences(s);
    check(&mut app, &mut dock, ids[0], "switched to docked");
    // Color folded by hand (Layers gets taller), the last row of the list chosen, then the
    // reset opens Color again.
    layout::fold_group_of(&mut dock, Tab::Color);
    run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
    let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
        .unwrap_or_default();
    let last = rows.last().expect("rows").0;
    app.select_only(last);
    check(&mut app, &mut dock, last, "chosen with Color folded");
    app.panel_request = Some(layout::PanelRequest::Reset);
    check(&mut app, &mut dock, last, "Reset Panel Layout");
    let mut s = app.settings.clone();
    s.layout = crate::floating::UiLayout::Floating;
    app.set_preferences(s);
    check(&mut app, &mut dock, last, "switched to floating");
}

/// A new Curves adjustment opens with its settings in view: the heading, the channel buttons
/// and the curve box sit above the list in the same scroll area, and scrolling the new row
/// into view used to push them out of the top (floating cards at 1280 pt are 280 pt wide; the
/// docked column with four open groups left only the Reset button in view). Later the heading
/// showed but the bottom of the curve box was cut by the toolbar (27 pt docked at 1920 x 1200,
/// a quarter floating at 1280 x 800, about 30 % docked at 1280 x 1000 and 1280 x 800): the
/// WHOLE curve box must be in view now, the box shrinking to the room there is.
#[test]
fn a_new_curves_adjustment_opens_with_its_settings_in_view() {
    for (floating, size) in [
        (true, (1280.0, 720.0)),
        (true, (1280.0, 800.0)),
        (false, (1920.0, 1200.0)),
        (false, (1280.0, 1000.0)),
        (false, (1280.0, 800.0)),
    ] {
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        if floating {
            app.settings.layout = crate::floating::UiLayout::Floating;
        }
        let mut ids = Vec::new();
        for i in 0..40 {
            let id = app
                .doc
                .add_layer(None, format!("Layer {i}"), nvp_core::LayerKind::Pixel)
                .unwrap();
            ids.push(id);
        }
        let mut dock = layout::default_dock();
        let away = egui::pos2(600.0, 300.0);
        input_frame(
            &ctx,
            &mut app,
            &mut dock,
            size,
            vec![egui::Event::PointerMoved(away)],
        );
        run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
        if !floating {
            // The folded fourth group opened, as a title click does.
            layout::unfold_group_of(&mut dock, Tab::Appearance);
            run_frames(&ctx, &mut app, &mut dock, size, 8, &mut applied);
            // Lower windows fold a group again by themselves (the low-window fold).
            if size.1 >= 1200.0 {
                let open = groups_of(&ctx, &dock).iter().filter(|g| !g.3).count();
                assert_eq!(open, 4, "four open groups");
            }
        }
        app.select_only(ids[0]);
        for _ in 0..8 {
            input_frame(&ctx, &mut app, &mut dock, size, vec![]);
        }
        app.add_adjustment("curves");
        for _ in 0..10 {
            input_frame(&ctx, &mut app, &mut dock, size, vec![]);
        }
        let kind = app
            .selected
            .and_then(|id| app.doc.layer(id))
            .map(|l| l.kind);
        assert_eq!(kind, Some(nvp_core::LayerKind::Adjustment));
        let view: egui::Rect = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
            .expect("the list was drawn");
        let settings: Option<egui::Rect> = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_settings")))
            .expect("the list was drawn");
        let settings = settings.expect("the Curves settings were drawn");
        let curve: egui::Rect = ctx
            .data(|d| d.get_temp(egui::Id::new("test_curve_box")))
            .expect("the curve box was drawn");
        let at = format!("floating {floating} {size:?}");
        assert!(
            settings.top() >= view.top() - 0.5 && settings.top() + 20.0 <= view.bottom(),
            "{at}: the Curves heading is out of view: settings {settings:?}, view {view:?}"
        );
        assert!(
            view.expand(0.5).contains_rect(curve),
            "{at}: the curve box is cut off: box {curve:?}, view {view:?}"
        );
        assert!(
            curve.height() >= 96.0,
            "{at}: the curve box is too small to use: {curve:?}"
        );
        // The toolbar stays under the box.
        let strip: egui::Rect = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layers_toolbar")))
            .expect("the toolbar was drawn");
        assert!(
            curve.bottom() <= strip.top(),
            "{at}: the toolbar covers the box: box {curve:?}, toolbar {strip:?}"
        );
    }
}

/// Adding an adjustment, a filter, a layer or a group to a layer low in a long, scrolled list
/// keeps the list where it is (a tester's report: it jumped to the top, and the layer and the
/// new adjustment were out of view): the new row and the settings under it are in view, and
/// the top of the list stays scrolled away.
#[test]
fn adding_to_a_layer_low_in_a_long_list_does_not_throw_the_list_to_its_top() {
    let size = (1600.0, 1000.0);
    for add in [
        "curves",
        "brightness_contrast",
        "gaussian_blur",
        "pixel",
        "group",
    ] {
        let ctx = egui::Context::default();
        let mut applied = false;
        let mut app = pixel_demo();
        for i in 0..40 {
            app.doc
                .add_layer(None, format!("Layer {i}"), nvp_core::LayerKind::Pixel)
                .unwrap();
        }
        let mut dock = layout::default_dock();
        run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
        let view: egui::Rect = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
            .unwrap();
        // Scroll down some way with the wheel over the list, then go to the canvas.
        input_frame(
            &ctx,
            &mut app,
            &mut dock,
            size,
            vec![egui::Event::PointerMoved(view.center())],
        );
        for _ in 0..3 {
            input_frame(
                &ctx,
                &mut app,
                &mut dock,
                size,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -200.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                }],
            );
        }
        input_frame(
            &ctx,
            &mut app,
            &mut dock,
            size,
            vec![egui::Event::PointerMoved(egui::pos2(500.0, 400.0))],
        );
        run_frames(&ctx, &mut app, &mut dock, size, 3, &mut applied);
        let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
            .unwrap_or_default();
        let top = rows[0].0;
        assert!(!row_in_view(&ctx, top), "{add}: the list is scrolled down");
        // A layer in the middle of the view is picked (no scroll: it is in view).
        let pick = rows
            .iter()
            .filter(|r| view.contains_rect(r.2))
            .min_by(|a, b| {
                (a.2.center().y - view.center().y)
                    .abs()
                    .total_cmp(&(b.2.center().y - view.center().y).abs())
            })
            .map(|r| r.0)
            .expect("a row in view");
        app.select_only(pick);
        run_frames(&ctx, &mut app, &mut dock, size, 4, &mut applied);
        assert!(row_in_view(&ctx, pick));
        match add {
            "pixel" => app.add_layer(nvp_core::LayerKind::Pixel),
            "group" => app.add_layer(nvp_core::LayerKind::Group),
            "gaussian_blur" => app.add_filter(add),
            _ => app.add_adjustment(add),
        }
        let new = app.selected.expect("the new layer is selected");
        assert_ne!(new, pick);
        if matches!(add, "pixel" | "group") {
            // Right above the picked layer, one undo step.
            let roots = app.doc.roots().to_vec();
            let at = |id| roots.iter().position(|&r| r == id);
            assert_eq!(at(new), at(pick).map(|i| i + 1), "{add}: above the layer");
            let n = app.doc.walk().len();
            app.undo();
            assert_eq!(app.doc.walk().len(), n - 1, "{add}: one undo step");
            app.redo();
            assert_eq!(app.doc.walk().len(), n);
            app.selected = Some(new);
        }
        for _ in 0..10 {
            input_frame(&ctx, &mut app, &mut dock, size, vec![]);
        }
        assert!(
            !row_in_view(&ctx, top),
            "{add}: the list jumped back to its top"
        );
        assert!(row_in_view(&ctx, new), "{add}: the new row is out of view");
        let settings: Option<egui::Rect> = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_settings")))
            .flatten();
        let view: egui::Rect = ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_list_view")))
            .unwrap();
        if let Some(s) = settings {
            assert!(
                s.top() >= view.top() - 0.5 && s.top() + 20.0 <= view.bottom(),
                "{add}: the settings heading is out of view: {s:?} {view:?}"
            );
        }
    }
}

/// The first click on a title of the folded group (real pointer events through the whole
/// chrome) opens the group. A folded group whose open tab changes without a click (egui_dock
/// also picks a tab on Enter or Space while its title has the keyboard, and when a tab drag is
/// dropped on its own strip) opens too; a folded group whose open tab did not change stays
/// folded.
#[test]
fn a_folded_group_opens_on_the_first_click_or_when_its_open_tab_changes() {
    let size = (1600.0, 1000.0);
    let ctx = egui::Context::default();
    let mut applied = false;
    let mut app = pixel_demo();
    let mut dock = layout::default_dock();
    run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
    assert!(is_folded(&dock, Tab::History), "starts folded");
    run_frames(&ctx, &mut app, &mut dock, size, 3, &mut applied);
    assert!(
        is_folded(&dock, Tab::History),
        "nothing changed, still folded"
    );
    let rects: Vec<(Tab, egui::Rect)> = ctx
        .data(|d| d.get_temp(egui::Id::new("test_dock_tab_rects")))
        .unwrap_or_default();
    let title = rects
        .iter()
        .find(|(t, _)| *t == Tab::History)
        .map(|(_, r)| *r)
        .expect("the History title is drawn");
    let at = title.center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    for events in [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
        vec![egui::Event::PointerGone],
        vec![],
    ] {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            crate::app::chrome_regions(ui, &mut app, &mut dock);
            egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, &mut app));
        });
        out.textures_delta.clear();
    }
    let active = |dock: &DockState<Tab>| {
        dock.main_surface()
            .iter()
            .find_map(|n| match n {
                egui_dock::Node::Leaf(l) if l.tabs.contains(&Tab::History) => {
                    Some(l.tabs[l.active.0])
                }
                _ => None,
            })
            .expect("the group")
    };
    assert_eq!(
        active(&dock),
        Tab::History,
        "the clicked tab is the open one"
    );
    assert!(
        !is_folded(&dock, Tab::History),
        "one click opened the group"
    );
    // Folded again; then its open tab changes without a click.
    layout::fold_group_of(&mut dock, Tab::History);
    run_frames(&ctx, &mut app, &mut dock, size, 3, &mut applied);
    assert!(is_folded(&dock, Tab::History), "folded again");
    for node in dock.main_surface_mut().iter_mut() {
        if let egui_dock::Node::Leaf(l) = node
            && let Some(i) = l.tabs.iter().position(|t| *t == Tab::Artboards)
        {
            l.active = egui_dock::TabIndex(i);
        }
    }
    run_frames(&ctx, &mut app, &mut dock, size, 2, &mut applied);
    assert!(
        !is_folded(&dock, Tab::History),
        "a new open tab opened the group"
    );
}

/// Two folded groups that open in the same frame (a title clicked while the other opens by
/// itself) are never folded to make room for each other: the one with the title clicked stays
/// open even when the dock is too low for both.
#[test]
fn a_group_opened_while_another_opens_is_not_folded_for_it() {
    let size = (1600.0, 1000.0);
    let ctx = egui::Context::default();
    let mut applied = false;
    let mut app = pixel_demo();
    let id = app.doc.roots().last().copied().expect("a layer");
    for i in 0..12 {
        app.exec(nvp_core::SetOpacity::new(id, 0.5 + i as f32 / 100.0));
    }
    let mut dock = layout::default_dock();
    run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
    layout::fold_group_of(&mut dock, Tab::Color);
    run_frames(&ctx, &mut app, &mut dock, size, 6, &mut applied);
    assert!(is_folded(&dock, Tab::History) && is_folded(&dock, Tab::Color));
    // Both open in the same frame; History was chosen. (Transform may fold for the low
    // window: that is `fold_for_low_window`, not a fold for a group just opened.)
    layout::unfold_group_of(&mut dock, Tab::Color);
    layout::unfold_group_of(&mut dock, Tab::History);
    for node in dock.main_surface_mut().iter_mut() {
        if let egui_dock::Node::Leaf(l) = node
            && let Some(i) = l.tabs.iter().position(|t| *t == Tab::History)
        {
            l.active = egui_dock::TabIndex(i);
        }
    }
    run_frames(&ctx, &mut app, &mut dock, size, 10, &mut applied);
    assert!(!is_folded(&dock, Tab::History), "History stays open");
    assert!(!is_folded(&dock, Tab::Color), "Colour stays open");
}

/// The bounds of every AccessKit node with this name (points: the context runs at 1x).
fn named_bounds(update: &egui::accesskit::TreeUpdate, name: &str) -> Vec<egui::Rect> {
    update
        .nodes
        .iter()
        .filter(|(_, n)| n.label() == Some(name))
        .filter_map(|(_, n)| n.bounds())
        .map(|b| {
            egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            )
        })
        .collect()
}

/// The docked panel at its least width (220 pt, the side panel's `min_size`) and a little
/// wider: the Transform panel's number fields and buttons (also while Free Transform runs) and
/// the Colour panel's colour code lie inside their groups, nothing cut at the right edge, and the
/// colour code field is wide enough for the whole `#RRGGBB` (it showed `#0000`).
#[test]
fn transform_and_colour_panels_fit_the_narrowest_docked_panel() {
    // High enough that no group folds for want of room.
    let size = (1280.0, 1400.0);
    for width in [220.0f32, 240.0, 300.0] {
        for free in [false, true] {
            let case = format!("{width} pt, free transform {free}");
            let mut app = pixel_demo();
            let id = app
                .doc
                .roots()
                .to_vec()
                .into_iter()
                .rev()
                .find(|&id| {
                    app.doc
                        .layer(id)
                        .is_some_and(|l| l.kind == nvp_core::LayerKind::Pixel && !l.locked)
                        && app.content_rect_cached(id).is_some()
                })
                .expect("a pixel layer with content");
            app.select_only(id);
            if free {
                app.begin_free_transform(None)
                    .unwrap_or_else(|e| panic!("{case}: {e}"));
                assert!(app.free_xf.is_some(), "{case}: the session runs");
            }
            let mut dock = layout::default_dock();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let rect = egui::Rect::from_min_size(
                egui::pos2(size.0 - width, 0.0),
                egui::vec2(width, size.1),
            );
            ctx.data_mut(|d| {
                d.insert_persisted(
                    egui::Id::new("panels"),
                    egui::containers::panel::PanelState { outer_rect: rect },
                )
            });
            let mut applied = false;
            run_frames(&ctx, &mut app, &mut dock, size, 8, &mut applied);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size.0, size.1),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                crate::app::chrome_regions(ui, &mut app, &mut dock);
                egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, &mut app));
            });
            out.textures_delta.clear();
            let update = out.platform_output.accesskit_update.expect("accesskit");
            let group_of = |tab: Tab| {
                groups_of(&ctx, &dock)
                    .into_iter()
                    .find(|g| g.1 == tab)
                    .unwrap_or_else(|| panic!("{case}: the {tab:?} group is open"))
            };
            let (transform, _, transform_body, _) = group_of(Tab::Transform);
            assert!(
                (transform.width() + 4.0 - width).abs() < 1.5,
                "{case}: the group is {} wide",
                transform.width()
            );
            let mut names = vec!["X", "Y", "Width", "Height", "Rotation"];
            if free {
                names.push("Skew");
            } else {
                names.extend([
                    "Flip horizontally",
                    "Flip vertically",
                    "Rotate 90 degrees",
                    "Reset the transform",
                ]);
            }
            for name in names {
                let found = named_bounds(&update, name)
                    .into_iter()
                    .filter(|r| transform.contains_rect(r.shrink(0.5)) || r.intersects(transform))
                    .collect::<Vec<_>>();
                assert!(
                    !found.is_empty(),
                    "{case}: {name} is in the Transform panel"
                );
                for r in found {
                    assert!(
                        r.right() <= transform_body.right() + 0.5
                            && r.left() >= transform_body.left() - 0.5,
                        "{case}: {name} at {r:?} is cut by the panel edge {transform_body:?}"
                    );
                }
            }
            let (colour, _, colour_body, _) = group_of(Tab::Color);
            let hex: Vec<egui::Rect> = named_bounds(&update, "Hex colour")
                .into_iter()
                .filter(|r| r.intersects(colour))
                .collect();
            assert_eq!(hex.len(), 1, "{case}: one colour code field in Color");
            let hex = hex[0];
            assert!(
                hex.right() <= colour_body.right() + 0.5,
                "{case}: the colour code at {hex:?} is cut by {colour_body:?}"
            );
            // The whole `#RRGGBB` (seven digits of the body font) fits inside the field.
            let body = egui::TextStyle::Body.resolve(&ctx.global_style());
            let text = ctx.fonts_mut(|f| {
                f.layout_no_wrap("#BBBBBB".to_string(), body, egui::Color32::WHITE)
                    .size()
                    .x
            });
            assert!(
                hex.width() >= text + 8.0,
                "{case}: the colour code field is {} wide for text {text} wide",
                hex.width()
            );
        }
    }
}

// ---- exploration (temporary) ----
struct Rig {
    ctx: egui::Context,
    size: (f32, f32),
    time: f64,
    ppp: f32,
    applied: bool,
    canvas: bool,
}

impl Rig {
    fn frame(&mut self, app: &mut Ui, dock: &mut DockState<Tab>, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.size.0, self.size.1));
        let mut raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.ppp);
        let applied = &mut self.applied;
        let canvas = self.canvas;
        let mut out = self.ctx.run_ui(raw, |ui| {
            if !*applied {
                *applied =
                    crate::theme::apply_look(ui.ctx(), app.settings.look, crate::theme::Mode::Dark);
            }
            crate::app::apply_panel_request(ui.ctx(), app, dock);
            crate::app::chrome_regions(ui, app, dock);
            egui::CentralPanel::default().show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                crate::tabs::bar(ui, app);
                if canvas {
                    crate::canvas::show(ui, app);
                }
            });
        });
        out.textures_delta.clear();
    }
    fn idle(&mut self, app: &mut Ui, dock: &mut DockState<Tab>, n: usize) {
        for _ in 0..n {
            self.frame(app, dock, vec![]);
        }
    }
    fn title(&self, tab: Tab) -> Option<egui::Rect> {
        let rects: Vec<(Tab, egui::Rect)> = self
            .ctx
            .data(|d| d.get_temp(egui::Id::new("test_dock_tab_rects")))
            .unwrap_or_default();
        rects.iter().rev().find(|(t, _)| *t == tab).map(|(_, r)| *r)
    }
    fn click(&mut self, app: &mut Ui, dock: &mut DockState<Tab>, at: egui::Pos2, real: u8) {
        if real == 2 {
            self.frame(app, dock, vec![egui::Event::PointerMoved(at)]);
            self.idle(app, dock, 2);
            self.frame(
                app,
                dock,
                vec![
                    egui::Event::PointerMoved(at),
                    primary(at, true),
                    primary(at, false),
                ],
            );
        } else if real == 1 {
            for k in 0..4 {
                let p = at + egui::vec2(-40.0 + 10.0 * k as f32, 8.0 - 2.0 * k as f32);
                self.frame(app, dock, vec![egui::Event::PointerMoved(p)]);
            }
            self.frame(app, dock, vec![egui::Event::PointerMoved(at)]);
            self.idle(app, dock, 2);
            self.frame(
                app,
                dock,
                vec![egui::Event::PointerMoved(at), primary(at, true)],
            );
            self.frame(
                app,
                dock,
                vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))],
            );
            self.idle(app, dock, 3);
            self.frame(app, dock, vec![primary(at + egui::vec2(1.0, 0.0), false)]);
        } else {
            self.frame(app, dock, vec![egui::Event::PointerMoved(at)]);
            self.frame(app, dock, vec![primary(at, true)]);
            self.frame(app, dock, vec![primary(at, false)]);
        }
        self.idle(app, dock, 12);
    }
}

/// The default dock with the bottom group holding five panels.
fn five_tab_dock() -> DockState<Tab> {
    let mut dock = layout::default_dock();
    let path = dock.find_tab(&Tab::Appearance).expect("Appearance");
    if let egui_dock::Node::Leaf(leaf) = &mut dock[path.surface][path.node] {
        leaf.tabs = vec![
            Tab::Appearance,
            Tab::Artboards,
            Tab::History,
            Tab::Histogram,
            Tab::Styles,
        ];
    }
    dock
}

/// How a folded group is asked to open.
#[derive(Clone, Copy, Debug)]
enum OpenBy {
    /// A click on the title of a tab that is not the open one.
    OtherTitle,
    /// A click on the title of the open tab.
    OpenTitle,
    /// Window > (the open tab's panel).
    WindowMenu,
    /// The keyboard on the open tab's title (Tab moves it there), then Enter.
    Keyboard,
}

/// Asks the folded group holding `group` to open, `by` one of the ways a person does it.
fn ask_to_open(rig: &mut Rig, app: &mut Ui, dock: &mut DockState<Tab>, group: Tab, by: OpenBy) {
    let leaf = dock
        .main_surface()
        .iter()
        .find_map(|n| match n {
            egui_dock::Node::Leaf(l) if l.tabs.contains(&group) => Some(l.clone()),
            _ => None,
        })
        .expect("the group");
    let open = leaf.tabs[leaf.active.0];
    let other = leaf
        .tabs
        .iter()
        .copied()
        .find(|t| *t != open)
        .unwrap_or(open);
    match by {
        OpenBy::OtherTitle | OpenBy::OpenTitle => {
            let tab = if matches!(by, OpenBy::OtherTitle) {
                other
            } else {
                open
            };
            let at = rig.title(tab).expect("the title is drawn").center();
            rig.click(app, dock, at, 1);
        }
        OpenBy::WindowMenu => {
            app.panel_request = Some(layout::PanelRequest::Toggle(open));
            rig.idle(app, dock, 12);
        }
        OpenBy::Keyboard => {
            let title_id = rig
                .ctx
                .data(|d| d.get_temp::<Vec<(Tab, egui::Id)>>(egui::Id::new("test_dock_tab_ids")))
                .unwrap_or_default()
                .into_iter()
                .rev()
                .find(|(t, _)| *t == open)
                .map(|(_, id)| id)
                .expect("the title's id");
            rig.ctx.memory_mut(|m| m.request_focus(title_id));
            rig.idle(app, dock, 2);
            let key = |pressed| egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            rig.frame(app, dock, vec![key(true)]);
            rig.frame(app, dock, vec![key(false)]);
            rig.idle(app, dock, 12);
        }
    }
}

/// A group the person folded with its arrow (or one folded to make room for another) opens on
/// the first try, also when the column is crowded: the real program left the folded Transform
/// group folded after a click on any of its titles or Window > Transform while the bottom group
/// was open (the low-window fold took the group the person had just opened for one it had to
/// fold and folded it again in the next frame). Every way to ask works: another title, the open
/// title, the Window menu and the keyboard.
#[test]
fn a_folded_group_opens_on_the_first_try_in_a_crowded_column() {
    for (size, five) in [
        ((1600.0f32, 1000.0f32), false),
        ((1706.0, 920.0), false),
        ((1280.0, 900.0), false),
        ((1600.0, 1000.0), true),
        ((1706.0, 920.0), true),
    ] {
        for fit in [true, false] {
            for by in [
                OpenBy::OtherTitle,
                OpenBy::OpenTitle,
                OpenBy::WindowMenu,
                OpenBy::Keyboard,
            ] {
                let case = format!("{size:?} five tabs {five} fitted {fit} {by:?}");
                let mut app = pixel_demo();
                app.settings.dock_fit = fit;
                let mut dock = if five {
                    five_tab_dock()
                } else {
                    layout::default_dock()
                };
                let mut rig = Rig {
                    ctx: egui::Context::default(),
                    size,
                    time: 0.0,
                    ppp: 1.0,
                    applied: false,
                    canvas: true,
                };
                rig.idle(&mut app, &mut dock, 8);
                // The person folds Transform with its arrow, then opens the bottom group.
                layout::fold_group_of(&mut dock, Tab::Transform);
                rig.idle(&mut app, &mut dock, 8);
                assert!(is_folded(&dock, Tab::Transform), "{case}: Transform folded");
                ask_to_open(
                    &mut rig,
                    &mut app,
                    &mut dock,
                    Tab::History,
                    OpenBy::OtherTitle,
                );
                assert!(
                    !is_folded(&dock, Tab::History),
                    "{case}: the bottom group opened"
                );
                // Now Transform, in every way.
                ask_to_open(&mut rig, &mut app, &mut dock, Tab::Transform, by);
                assert!(
                    !is_folded(&dock, Tab::Transform),
                    "{case}: Transform opened on the first try"
                );
                rig.idle(&mut app, &mut dock, 20);
                assert!(!is_folded(&dock, Tab::Transform), "{case}: and stays open");
                // And the bottom group again (folded to make room, or by the person).
                if !is_folded(&dock, Tab::History) {
                    layout::fold_group_of(&mut dock, Tab::History);
                    rig.idle(&mut app, &mut dock, 8);
                }
                ask_to_open(&mut rig, &mut app, &mut dock, Tab::History, by);
                assert!(
                    !is_folded(&dock, Tab::History),
                    "{case}: the bottom group opened on the first try"
                );
                rig.idle(&mut app, &mut dock, 20);
                assert!(!is_folded(&dock, Tab::History), "{case}: and stays open");
            }
        }
    }
}
