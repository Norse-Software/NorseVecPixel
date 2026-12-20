//! The floating layout at four window sizes: no card outside the window or over another card,
//! the panels' groups inside their card and whole, Layers with rows, tools reachable, the canvas
//! view working in the free part and the pointer over a card never reaching the canvas.
//! Switching between the layouts at run time and loading a workspace keep all of that.

use egui_dock::DockState;

use crate::app::Ui;
use crate::floating::{self, Cards, UiLayout};
use crate::layout;
use crate::panels::Tab;
use crate::persona::{Persona, Tool};

const SIZES: [(f32, f32); 4] = [
    (1920.0, 1200.0),
    (1600.0, 1000.0),
    (1280.0, 720.0),
    (1024.0, 700.0),
];

/// A demo document in the Pixel persona (its tool column is the longest), floating, Navy.
fn floating_demo() -> Ui {
    let mut app = Ui::demo();
    app.persona = Persona::Pixel;
    app.tool = Tool::Brush;
    app.settings.layout = UiLayout::Floating;
    app.settings.look = crate::theme::Look::Navy;
    app.settings.theme = crate::theme::ThemeChoice::Dark;
    app
}

/// Draws whole frames of the window: the chrome, then the canvas (or the docked tab strip and
/// the canvas) in the central panel, as the program does.
struct Window {
    ctx: egui::Context,
    size: (f32, f32),
    time: f64,
    applied: bool,
    canvas: bool,
}

impl Window {
    fn new(size: (f32, f32), canvas: bool) -> Window {
        Window {
            ctx: egui::Context::default(),
            size,
            time: 0.0,
            applied: false,
            canvas,
        }
    }

    fn frames(
        &mut self,
        app: &mut Ui,
        dock: &mut DockState<Tab>,
        n: usize,
        events: Vec<egui::Event>,
    ) {
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.size.0, self.size.1));
        for i in 0..n {
            self.time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(self.time),
                events: if i == 0 { events.clone() } else { vec![] },
                ..Default::default()
            };
            let applied = &mut self.applied;
            let canvas = self.canvas;
            let mut out = self.ctx.run_ui(raw, |ui| {
                if !*applied {
                    *applied = crate::theme::apply_look(
                        ui.ctx(),
                        app.settings.look,
                        crate::theme::Mode::Dark,
                    );
                }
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
    }

    fn cards(&self) -> Cards {
        floating::placed(&self.ctx).expect("the cards were placed")
    }

    /// The area between the top bar and the status bar.
    fn middle(&self) -> egui::Rect {
        egui::Rect::from_min_max(
            egui::pos2(0.0, floating::TOP_BAR_HEIGHT),
            egui::pos2(self.size.0, self.size.1 - crate::theme::STATUS_BAR_HEIGHT),
        )
    }
}

/// The dock's groups: rectangle, open tab, body, folded.
fn groups(dock: &DockState<Tab>) -> Vec<(egui::Rect, Tab, egui::Rect, bool)> {
    dock.main_surface()
        .iter()
        .filter_map(|n| match n {
            egui_dock::Node::Leaf(l) => Some((l.rect, l.tabs[l.active.0], l.viewport, l.collapsed)),
            _ => None,
        })
        .collect()
}

fn content_area(body: egui::Rect) -> egui::Rect {
    let m = layout::BODY_MARGIN.with(|c| c.get());
    egui::Rect::from_min_max(
        body.min + egui::vec2(f32::from(m.left), f32::from(m.top)),
        body.max - egui::vec2(f32::from(m.right), f32::from(m.bottom)),
    )
}

fn layer_rows(ctx: &egui::Context, body: egui::Rect) -> usize {
    let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
        .unwrap_or_default();
    let area = content_area(body);
    rows.iter()
        .filter(|(_, _, r)| r.top() >= area.top() - 0.5 && r.bottom() <= area.bottom() + 0.5)
        .count()
}

/// Every card lies inside the area between the bars, no two cards overlap, the free part is
/// most of the canvas (so cards never hide the picture at 1280 x 720), every group of panels
/// lies inside the panels card with its whole panel (Layers excepted, which scrolls) and Layers
/// shows rows, and the tools either all show or their column scrolls.
#[test]
fn the_cards_fit_every_window_size_without_overlapping() {
    for size in SIZES {
        let mut app = floating_demo();
        let mut dock = layout::default_dock();
        let mut w = Window::new(size, false);
        w.frames(&mut app, &mut dock, 6, vec![]);
        let cards = w.cards();
        let middle = w.middle();
        let all = cards.all();
        assert_eq!(all.len(), 4, "{size:?}: tools, options, panels and tabs");
        for (i, a) in all.iter().enumerate() {
            assert!(
                middle.contains_rect(*a),
                "{size:?}: card {a:?} outside {middle:?}"
            );
            for b in &all[i + 1..] {
                assert!(
                    !a.shrink(0.5).intersects(b.shrink(0.5)),
                    "{size:?}: cards {a:?} and {b:?} overlap"
                );
            }
        }
        let free = cards.free;
        assert_eq!(app.canvas_free, Some(free), "{size:?}: the canvas knows");
        for a in &all {
            assert!(
                !a.shrink(0.5).intersects(free.shrink(0.5)) || cards.tools == Some(*a),
                "{size:?}: card {a:?} over the free part {free:?}"
            );
        }
        assert!(
            free.width() >= 0.6 * size.0,
            "{size:?}: free part only {} wide",
            free.width()
        );
        assert!(
            free.height() >= 0.75 * middle.height(),
            "{size:?}: free part only {} high",
            free.height()
        );
        // The panels' groups lie inside their card; open groups other than Layers show their
        // whole panel; Layers shows rows.
        let dock_card = cards.dock.expect("panels card");
        let gs = groups(&dock);
        assert_eq!(gs.len(), 4, "{size:?}: four default groups");
        assert!(app.settings.dock_fit, "{size:?}: fitting still on");
        let mut bottom = 0.0f32;
        for (rect, tab, body, folded) in &gs {
            assert!(
                dock_card.expand(0.5).contains_rect(*rect),
                "{size:?} {tab:?}: {rect:?} outside the card {dock_card:?}"
            );
            bottom = bottom.max(rect.bottom());
            if *folded || *tab == Tab::Layers {
                continue;
            }
            let need = layout::content_need(&w.ctx, *tab).expect("measured");
            assert!(
                content_area(*body).height() + 0.5 >= need,
                "{size:?} {tab:?}: room {} for {need}",
                content_area(*body).height()
            );
        }
        assert!(
            (bottom - dock_card.bottom()).abs() < 1.5,
            "{size:?}: the groups end at {bottom}, the card at {}",
            dock_card.bottom()
        );
        let layers = gs.iter().find(|g| g.1 == Tab::Layers).expect("Layers");
        let rows = layer_rows(&w.ctx, layers.2);
        // As many as the docked layout shows at these sizes, or more.
        let want = if size.1 >= 1000.0 {
            6
        } else if size.1 >= 720.0 {
            5
        } else {
            4
        };
        assert!(rows >= want, "{size:?}: {rows} layer rows, want {want}");
        // The tool column: all tiles inside its card, or the column scrolls.
        let tools = crate::menus::tool_column_rects(&w.ctx).expect("tool column");
        let tool_card = cards.tools.expect("tool card");
        assert!(tool_card.expand(0.5).contains_rect(tools.view), "{size:?}");
        let all_in = tools.tiles.iter().all(|r| tools.view.contains_rect(*r));
        assert!(
            all_in || tools.content_height > tools.view.height(),
            "{size:?}: tools cut without scrolling"
        );
        if size.1 >= 1000.0 {
            assert!(all_in, "{size:?}: every tool shows");
        }
        // The tab strip of the docked layout is not drawn; the tabs card shows the tabs.
        let tabs = cards.tabs.expect("tabs card");
        assert!(
            tabs.width() >= 80.0 && tabs.center().x > free.left() && tabs.center().x < free.right()
        );
    }
}

/// The page is fitted and centred in the free part of the canvas, the rulers sit at its edges,
/// and a scroll over a card (the panels) never pans the canvas while one over the free part
/// does.
#[test]
fn the_view_uses_the_free_part_and_cards_keep_the_pointer() {
    let size = (1280.0, 720.0);
    let mut app = floating_demo();
    let mut dock = layout::default_dock();
    let mut w = Window::new(size, true);
    w.frames(&mut app, &mut dock, 4, vec![]);
    app.view.pending = Some(crate::canvas::ViewCmd::FitToWindow);
    w.frames(&mut app, &mut dock, 2, vec![]);
    let free = w.cards().free;
    assert_eq!(app.view.pan, egui::Vec2::ZERO);
    assert!((app.view.canvas_size - free.size()).length() < 0.5);
    let (pw, ph) = app.doc.canvas_size();
    let page = egui::Rect::from_center_size(
        free.center(),
        egui::vec2(pw as f32, ph as f32) * app.view.zoom,
    );
    assert!(
        free.contains_rect(page),
        "the fitted page {page:?} lies under a card ({free:?})"
    );
    // Scroll over the panels card: the canvas keeps its place.
    let over_card = w.cards().dock.expect("dock").center();
    let scroll = |at: egui::Pos2| {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -40.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ]
    };
    let pan = app.view.pan;
    w.frames(&mut app, &mut dock, 3, scroll(over_card));
    assert_eq!(
        app.view.pan, pan,
        "a scroll over the panels moved the canvas"
    );
    let over_tools = w.cards().tools.expect("tools").center();
    w.frames(&mut app, &mut dock, 3, scroll(over_tools));
    assert_eq!(
        app.view.pan, pan,
        "a scroll over the tools moved the canvas"
    );
    // Over the free part it pans.
    w.frames(&mut app, &mut dock, 3, scroll(free.center()));
    assert_ne!(
        app.view.pan, pan,
        "a scroll over the free canvas did nothing"
    );
}

/// A view fitted to the window is fitted again when the window changes size (and when Tab hides
/// the cards); a view the person zoomed keeps its zoom.
#[test]
fn a_fitted_view_is_fitted_again_when_the_window_changes_size() {
    let mut app = floating_demo();
    let mut dock = layout::default_dock();
    let mut w = Window::new((1600.0, 1000.0), true);
    w.frames(&mut app, &mut dock, 4, vec![]);
    app.view.pending = Some(crate::canvas::ViewCmd::FitToWindow);
    w.frames(&mut app, &mut dock, 2, vec![]);
    let (pw, ph) = app.doc.canvas_size();
    let fits = |app: &Ui, free: egui::Rect| {
        let page = egui::vec2(pw as f32, ph as f32) * app.view.zoom;
        let k = (free.width() / page.x).min(free.height() / page.y);
        (k - 1.0 / 0.92).abs() < 0.01
    };
    assert!(fits(&app, w.cards().free), "fitted at first");
    let big = app.view.zoom;
    for size in [(1024.0, 700.0), (1920.0, 1200.0)] {
        w.size = size;
        w.frames(&mut app, &mut dock, 3, vec![]);
        assert!(fits(&app, w.cards().free), "{size:?}: fitted again");
        assert_eq!(app.view.pan, egui::Vec2::ZERO);
    }
    assert_ne!(app.view.zoom, big);
    // Tab hides the cards: the free part grows and the page is fitted to it.
    app.show_ui = false;
    w.frames(&mut app, &mut dock, 3, vec![]);
    assert!(fits(&app, w.cards().free), "fitted to the whole canvas");
    app.show_ui = true;
    w.frames(&mut app, &mut dock, 3, vec![]);
    // Zoomed by the person: a resize keeps the zoom.
    app.view.pending = Some(crate::canvas::ViewCmd::ZoomIn);
    w.frames(&mut app, &mut dock, 2, vec![]);
    let zoom = app.view.zoom;
    w.size = (1280.0, 720.0);
    w.frames(&mut app, &mut dock, 3, vec![]);
    assert_eq!(app.view.zoom, zoom, "a zoom the person chose stays");
}

/// Switching the layout while the program runs places the cards at once, and switching back
/// gives the docked layout as it was: the canvas has no free part, the groups lie between the
/// docked bars and the fitting is still on.
#[test]
fn the_layout_switches_at_run_time_and_back() {
    let size = (1600.0, 1000.0);
    let mut app = floating_demo();
    app.settings.layout = UiLayout::Docked;
    let mut dock = layout::default_dock();
    let mut w = Window::new(size, false);
    w.frames(&mut app, &mut dock, 4, vec![]);
    assert_eq!(app.canvas_free, None);
    let docked_groups: Vec<_> = groups(&dock).iter().map(|g| g.0).collect();
    let mut s = app.settings.clone();
    s.layout = UiLayout::Floating;
    app.set_preferences(s);
    w.frames(&mut app, &mut dock, 5, vec![]);
    let cards = w.cards();
    assert!(app.canvas_free.is_some());
    let card = cards.dock.expect("panels card");
    for g in groups(&dock) {
        assert!(
            card.expand(0.5).contains_rect(g.0),
            "{g:?} outside {card:?}"
        );
    }
    let mut s = app.settings.clone();
    s.layout = UiLayout::Docked;
    app.set_preferences(s);
    w.frames(&mut app, &mut dock, 5, vec![]);
    assert_eq!(app.canvas_free, None);
    assert!(app.settings.dock_fit);
    let back: Vec<_> = groups(&dock).iter().map(|g| g.0).collect();
    assert_eq!(back.len(), docked_groups.len());
    for (a, b) in back.iter().zip(&docked_groups) {
        assert!(
            (a.min - b.min).length() < 1.5 && (a.max - b.max).length() < 1.5,
            "docked again: {a:?} was {b:?}"
        );
    }
    // High contrast keeps the docked layout even with the floating setting.
    let mut s = app.settings.clone();
    s.layout = UiLayout::Floating;
    s.theme = crate::theme::ThemeChoice::HighContrast;
    app.set_preferences(s);
    w.frames(&mut app, &mut dock, 3, vec![]);
    assert_eq!(app.canvas_free, None, "high contrast floats");
}

/// A workspace (panels on the left, tools on the right, a dock of its own) loads in the floating
/// layout: the cards stand on the sides it names and the groups fit in theirs.
#[test]
fn a_workspace_loads_in_the_floating_layout() {
    let size = (1600.0, 1000.0);
    let dir = std::env::temp_dir().join(format!("nvp-float-ws-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut app = floating_demo();
    app.workspaces.dir = Some(dir.clone());
    let mut dock = layout::default_dock();
    let mut w = Window::new(size, false);
    w.frames(&mut app, &mut dock, 4, vec![]);
    app.dock_bytes = layout::for_saving(&w.ctx, &dock);
    let mut s = app.settings.clone();
    s.tools_right = true;
    s.panels_left = true;
    app.set_preferences(s);
    app.workspace_save("Mirrored").expect("saved");
    let mut s = app.settings.clone();
    s.tools_right = false;
    s.panels_left = false;
    app.set_preferences(s);
    w.frames(&mut app, &mut dock, 2, vec![]);
    app.workspace_load("Mirrored").expect("loaded");
    if let Some(bytes) = app.dock_restore.take() {
        dock = layout::from_bytes(&bytes).expect("the saved dock reads back");
        layout::forget_fit(&w.ctx);
    }
    w.frames(&mut app, &mut dock, 5, vec![]);
    let cards = w.cards();
    let (tools, panels) = (cards.tools.unwrap(), cards.dock.unwrap());
    assert!(
        tools.left() > panels.right(),
        "tools right, panels left: {tools:?} {panels:?}"
    );
    assert!(panels.left() < 20.0, "{panels:?}");
    assert!(cards.free.left() >= panels.right() - 0.5);
    for g in groups(&dock) {
        assert!(
            panels.expand(0.5).contains_rect(g.0),
            "{g:?} outside {panels:?}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The document's name at the end of the top bar is shown whole where the command search can
/// give it room (it gets narrower for it); a name never folds the menus, so they still show at
/// 1600 pt and fold at 1280 pt as before.
#[test]
fn the_top_bar_shows_the_whole_document_name() {
    let long = Some("A rather long document name.nvp");
    // Window, file name, the menus show, the name shows whole.
    for (size, name, menus, whole) in [
        ((1600.0, 1000.0), None, true, true),
        ((1600.0, 1000.0), long, true, false),
        ((1920.0, 1200.0), long, true, true),
        ((1280.0, 720.0), long, false, false),
    ] {
        let mut app = floating_demo();
        if let Some(n) = name {
            app.current_path = Some(std::path::PathBuf::from("/nowhere").join(n));
        }
        let mut dock = layout::default_dock();
        let mut w = Window::new(size, false);
        w.ctx.enable_accesskit();
        w.frames(&mut app, &mut dock, 4, vec![]);
        let (full, shown): (f32, f32) = w
            .ctx
            .data(|d| d.get_temp(egui::Id::new("test_doc_name")))
            .expect("drawn");
        if whole {
            assert!(
                shown + 0.5 >= full,
                "{size:?}: the name is cut ({shown} of {full})"
            );
        }
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size.0, size.1),
            )),
            time: Some(20.0),
            ..Default::default()
        };
        let mut out = w.ctx.run_ui(raw, |ui| {
            crate::app::chrome_regions(ui, &mut app, &mut dock);
            egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, &mut app));
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("accesskit");
        let file = update.nodes.iter().any(|(_, n)| n.label() == Some("File"));
        assert_eq!(file, menus, "{size:?}: the menus show");
        assert!(
            update
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Search commands")),
            "{size:?}: search"
        );
    }
}

/// Every button the floating chrome shows has a name for screen readers (the cards and the top
/// bar together), and the top bar's parts are there by name.
#[test]
fn the_floating_chrome_names_its_controls() {
    let mut app = floating_demo();
    let mut dock = layout::default_dock();
    let mut w = Window::new((1600.0, 1000.0), false);
    w.ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
    w.frames(&mut app, &mut dock, 4, vec![]);
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        time: Some(10.0),
        ..Default::default()
    };
    let out = w.ctx.run_ui(raw, |ui| {
        crate::app::chrome_regions(ui, &mut app, &mut dock);
        egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, &mut app));
    });
    let update = out.platform_output.accesskit_update.expect("accesskit");
    let mut unnamed = Vec::new();
    let mut labels = Vec::new();
    for (id, n) in &update.nodes {
        if let Some(l) = n.label() {
            labels.push(l.to_string());
        }
        if n.role() == egui::accesskit::Role::Button
            && n.label().is_none_or(|l| l.trim().is_empty())
            && n.value().is_none()
        {
            unnamed.push(format!("{id:?} {:?}", n.bounds()));
        }
    }
    assert!(unnamed.is_empty(), "buttons without a name: {unnamed:?}");
    for want in [
        "About Norse Vecpixel",
        "Search commands",
        "Autosave",
        "New document",
        "Brush",
        "File",
    ] {
        assert!(labels.iter().any(|l| l == want), "{want}: not found");
    }
}

/// Tab hides and shows the cards without moving the keyboard focus: egui moves the focus on
/// Tab by itself (to the logo, then the File or Menu button, where Enter would open it), so the
/// shortcut cancels that move. The same holds docked.
#[test]
fn tab_hides_the_cards_without_moving_the_keyboard_focus() {
    for kind in [UiLayout::Floating, UiLayout::Docked] {
        let mut app = floating_demo();
        app.settings.layout = kind;
        let mut dock = layout::default_dock();
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let mut applied = false;
        let mut frame = |app: &mut Ui, dock: &mut DockState<Tab>, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                if !applied {
                    applied = crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                }
                crate::focusring::begin_frame(ui.ctx());
                crate::app::shortcuts(ui.ctx(), app);
                crate::app::chrome_regions(ui, app, dock);
                egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, app));
            });
            out.textures_delta.clear();
        };
        for _ in 0..3 {
            frame(&mut app, &mut dock, vec![]);
        }
        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for shown in [false, true, false] {
            frame(&mut app, &mut dock, vec![tab.clone()]);
            frame(&mut app, &mut dock, vec![]);
            assert_eq!(app.show_ui, shown, "{kind:?}: Tab toggles the cards");
            assert_eq!(
                ctx.memory(|m| m.focused()),
                None,
                "{kind:?}: Tab moved the keyboard focus"
            );
            assert!(!crate::focusring::visible(&ctx), "{kind:?}: a focus ring");
        }
    }
}

/// The panels card is wide enough for four tabs, follows the width the person gave it and is
/// narrowed so the free canvas keeps its share; dragging its inner edge changes the width,
/// which goes into the settings.
#[test]
fn the_panels_card_takes_its_width_from_the_settings_and_its_edge() {
    const { assert!(floating::DOCK_CARD_WIDTH >= 340.0 && floating::DOCK_CARD_WIDTH <= 360.0) };
    for (size, asked, want) in [
        (
            (1600.0, 1000.0),
            floating::DOCK_CARD_WIDTH,
            floating::DOCK_CARD_WIDTH,
        ),
        (
            (1280.0, 720.0),
            floating::DOCK_CARD_WIDTH,
            floating::DOCK_CARD_WIDTH,
        ),
        (
            (1024.0, 700.0),
            floating::DOCK_CARD_WIDTH,
            floating::DOCK_CARD_WIDTH,
        ),
        ((1600.0, 1000.0), 420.0, 420.0),
        ((1600.0, 1000.0), 10_000.0, floating::DOCK_CARD_MAX),
        ((1600.0, 1000.0), 10.0, floating::DOCK_CARD_MIN),
    ] {
        let mut app = floating_demo();
        app.settings.panels_card_width = asked;
        let mut dock = layout::default_dock();
        let mut w = Window::new(size, false);
        w.frames(&mut app, &mut dock, 4, vec![]);
        let c = w.cards();
        let d = c.dock.expect("panels card");
        assert!(
            (d.width() - want).abs() < 0.5,
            "{size:?} {asked}: {}",
            d.width()
        );
        assert!(c.free.width() >= floating::MIN_FREE_SHARE * size.0 - 1.0);
    }
    // A wide setting is narrowed in small windows, never below the least width.
    for size in [(1280.0, 720.0), (1024.0, 700.0)] {
        let mut app = floating_demo();
        app.settings.panels_card_width = floating::DOCK_CARD_MAX;
        let mut dock = layout::default_dock();
        let mut w = Window::new(size, false);
        w.frames(&mut app, &mut dock, 4, vec![]);
        let c = w.cards();
        let d = c.dock.expect("panels card").width();
        assert!(
            (floating::DOCK_CARD_MIN..floating::DOCK_CARD_MAX).contains(&d),
            "{size:?}: {d}"
        );
        assert!(
            c.free.width() >= floating::MIN_FREE_SHARE * size.0 - 1.0,
            "{size:?}"
        );
    }
    // Drag the inner edge 40 pt towards the canvas.
    let mut app = floating_demo();
    let mut dock = layout::default_dock();
    let mut w = Window::new((1600.0, 1000.0), false);
    w.frames(&mut app, &mut dock, 4, vec![]);
    let card = w.cards().dock.expect("panels card");
    let at = egui::pos2(card.left() - 4.0, card.center().y);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    w.frames(&mut app, &mut dock, 2, vec![egui::Event::PointerMoved(at)]);
    w.frames(&mut app, &mut dock, 2, vec![press(at, true)]);
    for k in 1..=4 {
        let p = at - egui::vec2(10.0 * k as f32, 0.0);
        w.frames(&mut app, &mut dock, 1, vec![egui::Event::PointerMoved(p)]);
    }
    let end = at - egui::vec2(40.0, 0.0);
    w.frames(&mut app, &mut dock, 3, vec![press(end, false)]);
    let now = app.settings.panels_card_width;
    assert!(
        (now - (card.width() + 40.0)).abs() < 2.0,
        "dragged to {now}, was {}",
        card.width()
    );
    assert!((w.cards().dock.expect("card").width() - now).abs() < 0.5);
}

/// Rows of the layer list wholly inside the list's own view (the part that scrolls).
fn list_rows(ctx: &egui::Context, body: egui::Rect) -> usize {
    let rows: Vec<(nvp_core::LayerId, &'static str, egui::Rect)> = ctx
        .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
        .unwrap_or_default();
    let mut area = content_area(body);
    if let Some(v) = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("test_layer_list_view"))) {
        area = area.intersect(v);
    }
    rows.iter()
        .filter(|(_, _, r)| r.top() >= area.top() - 0.5 && r.bottom() <= area.bottom() + 0.5)
        .count()
}

/// The floating card of a 1280 x 800 window is higher than the docked low-window limit but
/// too low for Color, Transform and Layers with its rows: it folds Transform like a low docked
/// window, so Color shows whole (its Opacity row was cut) and Layers keeps six rows (it showed
/// three and a half). The same holds docked at 1280 x 800, and at 1024 x 700 both layouts keep
/// every open panel whole and the rows of a low window.
#[test]
fn a_card_too_low_for_three_groups_folds_transform_like_a_low_window() {
    for (kind, size, rows_wanted) in [
        (UiLayout::Floating, (1280.0, 800.0), 6),
        (UiLayout::Docked, (1280.0, 800.0), 6),
        (UiLayout::Docked, (1280.0, 760.0), 6),
        (UiLayout::Floating, (1024.0, 700.0), 4),
        (UiLayout::Docked, (1024.0, 700.0), 4),
        (UiLayout::Floating, (1600.0, 1000.0), 6),
    ] {
        let mut app = floating_demo();
        app.settings.layout = kind;
        let mut dock = layout::default_dock();
        let mut w = Window::new(size, false);
        w.frames(&mut app, &mut dock, 8, vec![]);
        let case = format!("{kind:?} {size:?}");
        let gs = groups(&dock);
        let report: Vec<_> = gs
            .iter()
            .map(|g| {
                (
                    g.1,
                    g.3,
                    content_area(g.2).height(),
                    layout::content_need(&w.ctx, g.1),
                )
            })
            .collect();
        assert!(app.settings.dock_fit, "{case}");
        for (_, tab, body, folded) in &gs {
            if *folded || *tab == Tab::Layers {
                continue;
            }
            let need = layout::content_need(&w.ctx, *tab).expect("measured");
            assert!(
                content_area(*body).height() + 0.5 >= need,
                "{case} {tab:?} is cut; {report:?}"
            );
        }
        let layers = gs.iter().find(|g| g.1 == Tab::Layers).expect("Layers");
        let rows = list_rows(&w.ctx, layers.2);
        assert!(
            rows >= rows_wanted,
            "{case}: {rows} layer rows, want {rows_wanted}; {report:?}"
        );
    }
}

/// Window > Histogram puts the panel into the group last used; when that is the folded fourth
/// group, the group opens and shows it (it stayed folded), and the group used least folds
/// instead so every open panel shows whole and Layers keeps the rows of a low window. Floating
/// and docked, in a low window and an ordinary one.
#[test]
fn a_panel_shown_from_the_window_menu_opens_its_folded_group() {
    for (kind, size, rows_wanted) in [
        (UiLayout::Floating, (1024.0, 700.0), 4),
        (UiLayout::Docked, (1024.0, 700.0), 4),
        (UiLayout::Floating, (1600.0, 1000.0), 6),
        (UiLayout::Docked, (1600.0, 1000.0), 6),
    ] {
        let mut app = floating_demo();
        app.settings.layout = kind;
        let mut dock = layout::default_dock();
        let mut w = Window::new(size, false);
        w.frames(&mut app, &mut dock, 6, vec![]);
        // The fourth (folded) group was the last one used.
        let fourth = dock
            .main_surface()
            .iter()
            .position(
                |n| matches!(n, egui_dock::Node::Leaf(l) if l.tabs.contains(&Tab::Appearance)),
            )
            .expect("the fourth group");
        dock.set_focused_node_and_surface(egui_dock::NodePath {
            surface: egui_dock::SurfaceIndex::main(),
            node: egui_dock::NodeIndex(fourth),
        });
        app.panel_request = Some(layout::PanelRequest::Toggle(Tab::Histogram));
        crate::app::apply_panel_request(&w.ctx, &mut app, &mut dock);
        w.frames(&mut app, &mut dock, 10, vec![]);
        let case = format!("{kind:?} {size:?}");
        let gs = groups(&dock);
        let report: Vec<_> = gs
            .iter()
            .map(|g| {
                (
                    g.1,
                    g.3,
                    content_area(g.2).height(),
                    layout::content_need(&w.ctx, g.1),
                )
            })
            .collect();
        let hist = gs
            .iter()
            .find(|g| g.1 == Tab::Histogram)
            .unwrap_or_else(|| panic!("{case}: Histogram is not the open tab; {report:?}"));
        assert!(!hist.3, "{case}: its group stays folded; {report:?}");
        assert!(app.settings.dock_fit, "{case}");
        for (_, tab, body, folded) in &gs {
            if *folded || *tab == Tab::Layers {
                continue;
            }
            let need = layout::content_need(&w.ctx, *tab).expect("measured");
            assert!(
                content_area(*body).height() + 0.5 >= need,
                "{case} {tab:?} is cut; {report:?}"
            );
        }
        let layers = gs.iter().find(|g| g.1 == Tab::Layers).expect("Layers");
        let rows = list_rows(&w.ctx, layers.2);
        assert!(
            rows >= rows_wanted,
            "{case}: {rows} layer rows, want {rows_wanted}; {report:?}"
        );
    }
}

/// The bounds of the AccessKit node named `name` in the last frame (`None` when not drawn).
fn node_at(update: &egui::accesskit::TreeUpdate, name: &str) -> Option<egui::Rect> {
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
        .next_back()
}

/// The Window menu (a submenu of the one "Menu" button of a narrow floating top bar, or the menu
/// of the docked menu bar) never reaches past the bottom of a 700 pt window: it scrolls, so
/// Reset Panel Layout and the panels after Shape can be reached. The submenu ran off the screen.
#[test]
fn the_window_menu_fits_a_low_window() {
    for (kind, size) in [
        (UiLayout::Floating, (1024.0, 700.0)),
        (UiLayout::Floating, (1280.0, 600.0)),
        (UiLayout::Docked, (1024.0, 700.0)),
        (UiLayout::Docked, (1024.0, 560.0)),
    ] {
        let mut app = floating_demo();
        app.settings.layout = kind;
        let mut dock = layout::default_dock();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
        let mut applied = false;
        let mut time = 0.0;
        let mut frame = |app: &mut Ui, dock: &mut DockState<Tab>, events: Vec<egui::Event>| {
            time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                if !applied {
                    applied = crate::theme::apply_look(
                        ui.ctx(),
                        app.settings.look,
                        crate::theme::Mode::Dark,
                    );
                }
                crate::app::chrome_regions(ui, app, dock);
                egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, app));
            });
            out.textures_delta.clear();
            out.platform_output.accesskit_update.expect("accesskit")
        };
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut update = frame(&mut app, &mut dock, vec![]);
        for _ in 0..3 {
            update = frame(&mut app, &mut dock, vec![]);
        }
        let case = format!("{kind:?} {size:?}");
        let opener = if kind == UiLayout::Floating {
            "Menu"
        } else {
            "Window"
        };
        let at = node_at(&update, opener)
            .unwrap_or_else(|| panic!("{case}: no {opener} button"))
            .center();
        frame(&mut app, &mut dock, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, &mut dock, vec![press(at, true)]);
        update = frame(&mut app, &mut dock, vec![press(at, false)]);
        for _ in 0..2 {
            update = frame(&mut app, &mut dock, vec![]);
        }
        if kind == UiLayout::Floating {
            // Over the Window row of the Menu popup: its submenu opens.
            let row = node_at(&update, "Window \u{23f5}")
                .unwrap_or_else(|| panic!("{case}: no Window row"))
                .center();
            frame(&mut app, &mut dock, vec![egui::Event::PointerMoved(row)]);
            for _ in 0..4 {
                update = frame(&mut app, &mut dock, vec![]);
            }
        }
        assert!(
            node_at(&update, "Reset Panel Layout").is_some(),
            "{case}: the Window menu did not open"
        );
        let layers = ctx.memory(|m| m.areas().visible_layer_ids());
        let popups: Vec<egui::Rect> = layers
            .iter()
            .filter(|l| l.order == egui::Order::Foreground)
            .filter_map(|l| ctx.memory(|m| m.area_rect(l.id)))
            .collect();
        assert!(!popups.is_empty(), "{case}: no popup");
        // In a 700 pt window the panels after Shape and Reset Panel Layout show without
        // scrolling, inside the menu and the window.
        if size.1 >= 700.0 {
            for name in ["Text Styles", "Palette", "Reset Panel Layout"] {
                let at = node_at(&update, name).unwrap_or_else(|| panic!("{case}: no {name}"));
                assert!(
                    at.bottom() <= screen.bottom() + 0.5
                        && popups.iter().any(|p| p.expand(0.5).contains_rect(at)),
                    "{case}: {name} at {at:?} is not shown in {popups:?}"
                );
            }
        }
        for r in popups {
            assert!(
                r.bottom() <= screen.bottom() + 0.5 && r.top() >= screen.top() - 0.5,
                "{case}: a menu at {r:?} runs out of the window"
            );
        }
    }
}

/// A pointer that jumps for one frame while the card's edge is dragged (to the window's left
/// edge and back, as absolute moves of automation tools do, or out of the window and back) leaves the card
/// as wide as the pointer's place against the press says, not at its least or most width; the
/// width is saved only when the button is let go.
#[test]
fn the_panels_card_edge_follows_the_pointer_when_it_jumps() {
    for jump in [
        vec![egui::Event::PointerMoved(egui::pos2(0.0, 500.0))],
        vec![egui::Event::PointerMoved(egui::pos2(1590.0, 500.0))],
    ] {
        let mut app = floating_demo();
        let mut dock = layout::default_dock();
        let mut w = Window::new((1600.0, 1000.0), false);
        w.frames(&mut app, &mut dock, 4, vec![]);
        let card = w.cards().dock.expect("panels card");
        let at = egui::pos2(card.left() - 4.0, card.center().y);
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        w.frames(&mut app, &mut dock, 2, vec![egui::Event::PointerMoved(at)]);
        w.frames(&mut app, &mut dock, 1, vec![press(at, true)]);
        for k in 1..=2 {
            let p = at - egui::vec2(10.0 * k as f32, 0.0);
            w.frames(&mut app, &mut dock, 1, vec![egui::Event::PointerMoved(p)]);
        }
        w.frames(&mut app, &mut dock, 1, jump.clone());
        let end = at - egui::vec2(30.0, 0.0);
        w.frames(&mut app, &mut dock, 1, vec![egui::Event::PointerMoved(end)]);
        w.frames(&mut app, &mut dock, 3, vec![press(end, false)]);
        let now = app.settings.panels_card_width;
        assert!(
            (now - (card.width() + 30.0)).abs() < 1.0,
            "{jump:?}: the card is {now} wide, was {}",
            card.width()
        );
    }
}

/// The Layers toolbar keeps every button inside the panel at any width: its buttons shrink in
/// a narrower panel and the row splits in two below that.
#[test]
fn the_layers_toolbar_never_loses_a_button_off_the_edge() {
    for width in [320.0, 260.0, 236.0, 200.0, 170.0] {
        let mut app = floating_demo();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 500.0));
        let mut update = None;
        let mut panel = egui::Rect::NOTHING;
        for i in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(i as f64),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                if i == 0 {
                    crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                }
                egui::CentralPanel::default().show(ui, |ui| {
                    panel = ui.max_rect();
                    crate::panels::layers_body(ui, &mut app);
                });
            });
            out.textures_delta.clear();
            update = out.platform_output.accesskit_update;
        }
        let update = update.expect("accesskit");
        for name in [
            "New pixel layer (right-click for more)",
            "Duplicate layer",
            "Move layer up",
            "Move layer down",
            "New adjustment layer",
            "New live filter layer",
            "Layer mask",
            "Delete layer (Del)",
            "Find layers by name or colour tag",
        ] {
            let b = update
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(name))
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("{width}: no {name}"));
            assert!(
                b.x0 as f32 >= panel.left() - 0.5 && b.x1 as f32 <= panel.right() + 0.5,
                "{width}: {name} at {b:?} outside {panel:?}"
            );
            assert!(
                b.y1 as f32 <= panel.bottom() + 0.5,
                "{width}: {name} below the panel"
            );
        }
    }
}

/// In narrow docks (the floating card at its least width, the docked panel at its default)
/// nothing sticks out: every open panel fits the width of its group (the Layers toolbar keeps
/// its find button, Channels its buttons, Color its opacity row), a group of four tabs shows
/// every title inside its strip (shortened when needed) and the chosen tab's underline stays
/// in the strip. Every tab of every group is opened in turn.
#[test]
fn narrow_docks_cut_no_panel_title_or_underline() {
    let cases = [
        (UiLayout::Floating, floating::DOCK_CARD_MIN, (1024.0, 700.0)),
        (
            UiLayout::Floating,
            floating::DOCK_CARD_WIDTH,
            (1024.0, 700.0),
        ),
        (UiLayout::Floating, floating::DOCK_CARD_MIN, (1280.0, 720.0)),
        (UiLayout::Docked, 0.0, (1024.0, 700.0)),
    ];
    for (kind, width, size) in cases {
        let mut app = floating_demo();
        app.settings.layout = kind;
        if width > 0.0 {
            app.settings.panels_card_width = width;
        }
        let mut dock = layout::default_dock();
        // A fourth tab in the Layers group.
        if let Some(path) = dock.find_tab(&Tab::Layers)
            && let egui_dock::Node::Leaf(leaf) = &mut dock[path.surface][path.node]
        {
            leaf.tabs.push(Tab::History);
        }
        if let Some(path) = dock.find_tab(&Tab::History)
            && dock
                .iter_all_tabs()
                .filter(|(_, t)| **t == Tab::History)
                .count()
                > 1
        {
            dock.remove_tab(path);
        }
        let mut w = Window::new(size, false);
        w.frames(&mut app, &mut dock, 4, vec![]);
        let style = if kind == UiLayout::Floating {
            floating::card_dock_style(&egui::Style::default())
        } else {
            crate::theme::dock_style(&egui::Style::default())
        };
        let leaves: Vec<Vec<Tab>> = dock
            .main_surface()
            .iter()
            .filter_map(|n| match n {
                egui_dock::Node::Leaf(l) if !l.collapsed => Some(l.tabs.clone()),
                _ => None,
            })
            .collect();
        for tabs in leaves {
            for tab in tabs {
                let path = dock.find_tab(&tab).expect("open");
                let _ = dock.set_active_tab(path);
                w.frames(&mut app, &mut dock, 4, vec![]);
                let case = format!("{kind:?} {width} {size:?} {tab:?}");
                let (leaf_rect, body) = groups(&dock)
                    .into_iter()
                    .find(|g| g.1 == tab)
                    .map(|g| (g.0, g.2))
                    .expect("the group");
                let area = content_area(body);
                let wide: f32 = w
                    .ctx
                    .data(|d| d.get_temp(egui::Id::new(("panel_content_width", tab))))
                    .unwrap_or(0.0);
                assert!(
                    wide <= area.width() + 0.5,
                    "{case}: {wide} wide in {}",
                    area.width()
                );
                if tab == Tab::Layers {
                    let strip: egui::Rect = w
                        .ctx
                        .data(|d| d.get_temp(egui::Id::new("test_layers_toolbar")))
                        .expect("toolbar");
                    assert!(
                        strip.right() <= area.right() + 0.5,
                        "{case}: toolbar {strip:?} past {area:?}"
                    );
                }
                let (lo, hi) = layout::strip_x_range(leaf_rect, &style);
                let rects: Vec<(Tab, egui::Rect)> = w
                    .ctx
                    .data(|d| d.get_temp(egui::Id::new("test_dock_tab_rects")))
                    .unwrap_or_default();
                let path = dock.find_tab(&tab).expect("open");
                if let egui_dock::Node::Leaf(leaf) = &dock[path.surface][path.node] {
                    for t in &leaf.tabs {
                        let r = rects
                            .iter()
                            .rev()
                            .find(|(x, _)| x == t)
                            .map(|(_, r)| *r)
                            .unwrap_or_else(|| panic!("{case}: {t:?} not drawn"));
                        assert!(
                            r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
                            "{case}: title {t:?} at {r:?} outside {lo}..{hi}"
                        );
                    }
                }
                for line in layout::drawn_underlines(&w.ctx) {
                    if leaf_rect.contains(line.center()) {
                        assert!(
                            line.left() >= lo - 0.5 && line.right() <= hi + 0.5,
                            "{case}: underline {line:?} outside {lo}..{hi}"
                        );
                    }
                }
            }
        }
    }
}

/// Five tabs in one group (Appearance, Pages, History, Text Styles, Histogram) at the floating
/// card's least, default and widest width and in the docked panel: every title lies inside its
/// strip, left of the group grip, no two titles overlap and no two read the same, whichever tab
/// is open. (Before, "Histor…" and "Histog…" pushed the last title under the grip at 280 pt.)
#[test]
fn five_tabs_in_a_narrow_group_stay_inside_the_strip_and_apart() {
    let five = [
        Tab::Appearance,
        Tab::Artboards,
        Tab::History,
        Tab::Styles,
        Tab::Histogram,
    ];
    let cases = [
        (UiLayout::Floating, floating::DOCK_CARD_MIN, (1280.0, 900.0)),
        (
            UiLayout::Floating,
            floating::DOCK_CARD_WIDTH,
            (1280.0, 900.0),
        ),
        (
            UiLayout::Floating,
            floating::DOCK_CARD_MAX,
            (1600.0, 1000.0),
        ),
        (UiLayout::Docked, 0.0, (1280.0, 900.0)),
        // The docked panel at its least width (the side panel's `min_size`) and its default.
        (UiLayout::Docked, 220.0, (1280.0, 900.0)),
        (UiLayout::Docked, 240.0, (1280.0, 900.0)),
        (UiLayout::Docked, 260.0, (1280.0, 900.0)),
        (UiLayout::Docked, 300.0, (1280.0, 900.0)),
    ];
    for (kind, width, size) in cases {
        let mut app = floating_demo();
        app.settings.layout = kind;
        if kind == UiLayout::Floating && width > 0.0 {
            app.settings.panels_card_width = width;
        }
        let mut dock = layout::default_dock();
        let path = dock.find_tab(&Tab::Appearance).expect("Appearance");
        if let egui_dock::Node::Leaf(leaf) = &mut dock[path.surface][path.node] {
            leaf.tabs = five.to_vec();
            leaf.collapsed = false;
        }
        layout::apply(&mut dock, layout::PanelRequest::Show(Tab::Appearance));
        let mut w = Window::new(size, false);
        if kind == UiLayout::Docked && width > 0.0 {
            // The width the person dragged the side panel to (egui keeps it by the panel's id).
            let rect = egui::Rect::from_min_size(
                egui::pos2(size.0 - width, 0.0),
                egui::vec2(width, size.1),
            );
            w.ctx.data_mut(|d| {
                d.insert_persisted(
                    egui::Id::new("panels"),
                    egui::containers::panel::PanelState { outer_rect: rect },
                )
            });
        }
        w.frames(&mut app, &mut dock, 4, vec![]);
        let style = if kind == UiLayout::Floating {
            floating::card_dock_style(&egui::Style::default())
        } else {
            crate::theme::dock_style(&egui::Style::default())
        };
        for open in five {
            let path = dock.find_tab(&open).expect("open");
            let _ = dock.set_active_tab(path);
            w.frames(&mut app, &mut dock, 4, vec![]);
            let case = format!("{kind:?} {width} {open:?}");
            let leaf_rect = match &dock[path.surface][path.node] {
                egui_dock::Node::Leaf(l) => l.rect,
                _ => panic!("{case}: no group"),
            };
            let (lo, hi) = layout::strip_x_range(leaf_rect, &style);
            // The grip of `layout::group_grips`.
            let grip_left = leaf_rect.right() - 30.0;
            let rects: Vec<(Tab, egui::Rect)> = w
                .ctx
                .data(|d| d.get_temp(egui::Id::new("test_dock_tab_rects")))
                .unwrap_or_default();
            let mut drawn = Vec::new();
            for t in five {
                let r = rects
                    .iter()
                    .rev()
                    .find(|(x, _)| *x == t)
                    .map(|(_, r)| *r)
                    .unwrap_or_else(|| panic!("{case}: {t:?} not drawn"));
                assert!(
                    r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
                    "{case}: title {t:?} at {r:?} outside {lo}..{hi}"
                );
                assert!(
                    r.right() <= grip_left + 0.5,
                    "{case}: title {t:?} at {r:?} under the grip at {grip_left}"
                );
                assert!(r.width() >= 16.0, "{case}: title {t:?} too small: {r:?}");
                drawn.push((t, r, layout::tab_title(t)));
            }
            if kind == UiLayout::Docked && width > 0.0 {
                // The panel really has the width asked for (the group plus the gutter).
                assert!(
                    (leaf_rect.width() + 4.0 - width).abs() < 1.5,
                    "{case}: the group is {} wide",
                    leaf_rect.width()
                );
            }
            // The open tab keeps its whole name wherever the strip allows it (the floating card
            // and the docked panel's default width); in the docked panel's least width the
            // others are initials and the open tab gets what is left, starting like its name.
            let title = layout::tab_title(open);
            if kind == UiLayout::Floating || width >= 300.0 || width == 0.0 {
                assert_eq!(title, open.name(), "{case}: the open tab reads {title:?}");
            } else {
                assert_eq!(
                    title.chars().next(),
                    open.name().chars().next(),
                    "{case}: the open tab reads {title:?}"
                );
            }
            for i in 0..drawn.len() {
                for j in 0..i {
                    let (a, b) = (&drawn[i], &drawn[j]);
                    assert!(
                        a.1.intersect(b.1).width() <= 0.5,
                        "{case}: {:?} and {:?} overlap",
                        a.0,
                        b.0
                    );
                    assert_ne!(a.2, b.2, "{case}: {:?} and {:?} read alike", a.0, b.0);
                }
            }
        }
    }
}

/// Panels opened from the Window menu never make a group of more than four tabs while another
/// group has fewer: Text Styles joins the fourth group, Histogram then goes elsewhere.
#[test]
fn panels_from_the_window_menu_go_to_a_group_with_room() {
    let mut dock = layout::default_dock();
    let path = dock.find_tab(&Tab::History).expect("History");
    dock.set_focused_node_and_surface(egui_dock::NodePath {
        surface: path.surface,
        node: path.node,
    });
    layout::apply(&mut dock, layout::PanelRequest::Toggle(Tab::Styles));
    layout::apply(&mut dock, layout::PanelRequest::Toggle(Tab::Histogram));
    layout::apply(&mut dock, layout::PanelRequest::Show(Tab::Symbols));
    layout::apply(&mut dock, layout::PanelRequest::Show(Tab::Navigator));
    for node in dock.main_surface().iter() {
        if let egui_dock::Node::Leaf(l) = node {
            assert!(
                l.tabs.len() <= layout::ROOMY_GROUP_TABS,
                "a crowded group: {:?}",
                l.tabs
            );
        }
    }
    let history = dock.find_tab(&Tab::History).expect("History");
    let styles = dock.find_tab(&Tab::Styles).expect("Text Styles");
    let histogram = dock.find_tab(&Tab::Histogram).expect("Histogram");
    assert_eq!(styles.node, history.node);
    assert_ne!(histogram.node, history.node);
}

/// In quick mask mode the Brush options bar shows "Fill closed loops" without sideways
/// scrolling in a 1600 pt window (a real-window test found it cut off after "Symmetr..." in
/// the floating layout), floating and docked. Narrower bars still scroll as before.
#[test]
fn the_quick_mask_loop_option_is_in_view_without_scrolling() {
    for kind in [UiLayout::Floating, UiLayout::Docked] {
        let mut app = floating_demo();
        app.settings.layout = kind;
        app.begin_quick_mask().expect("quick mask starts");
        let mut dock = layout::default_dock();
        let size = (1600.0, 1000.0);
        let mut w = Window::new(size, false);
        w.ctx.enable_accesskit();
        w.frames(&mut app, &mut dock, 4, vec![]);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size.0, size.1),
            )),
            time: Some(10.0),
            ..Default::default()
        };
        let out = w.ctx.run_ui(raw, |ui| {
            crate::app::chrome_regions(ui, &mut app, &mut dock);
            egui::CentralPanel::default().show(ui, |ui| crate::tabs::bar(ui, &mut app));
        });
        let update = out.platform_output.accesskit_update.expect("accesskit");
        let check = node_at(&update, "Fill closed loops").expect("the option is drawn");
        let bar_right = if kind == UiLayout::Floating {
            w.cards().options.expect("the options card").right()
        } else {
            size.0
        };
        // Inside the bar and clear of the fade at a cut end (about 24 pt).
        assert!(
            check.right() <= bar_right - 24.0 && check.left() >= 0.0,
            "{kind:?}: the option is cut off: {check:?}, the bar ends at {bar_right}"
        );
    }
}
