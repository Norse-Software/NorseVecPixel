//! The floating layout: one top bar (logo, menus, personas, command search, document state) and
//! a canvas that fills the window under it, with the tool column, the options bar, the panels and
//! the document tabs as rounded cards floating over the canvas.
//!
//! It is a choice of its own (`layout=` in settings.txt, Preferences > Interface), next to the
//! colour pack: the docked layout stays the standard and is never changed by this module. The
//! floating layout works with every colour pack; high contrast always uses the docked layout,
//! because translucent cards over the picture lower the contrast it is there for.

/// How the window is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiLayout {
    /// Bars across the window, the tool column and the panels beside the canvas (the standard).
    #[default]
    Docked,
    /// The canvas fills the window; tools, options, panels and tabs float over it as cards.
    Floating,
}

impl UiLayout {
    pub const ALL: [UiLayout; 2] = [UiLayout::Docked, UiLayout::Floating];

    /// The name shown in Preferences.
    pub fn label(self) -> &'static str {
        match self {
            UiLayout::Docked => "Docked",
            UiLayout::Floating => "Floating",
        }
    }

    /// The word in `settings.txt`.
    pub fn key(self) -> &'static str {
        match self {
            UiLayout::Docked => "docked",
            UiLayout::Floating => "floating",
        }
    }

    pub fn parse(word: &str) -> Option<UiLayout> {
        UiLayout::ALL.into_iter().find(|l| l.key() == word)
    }

    /// One line for the tooltip in Preferences.
    pub fn description(self) -> &'static str {
        match self {
            UiLayout::Docked => "Bars and panels beside the canvas (the standard layout)",
            UiLayout::Floating => {
                "The canvas fills the window; tools, options, panels and tabs float over it as \
                 cards, with one top bar for menus, personas and the command search"
            }
        }
    }
}

impl crate::app::Ui {
    /// Whether the window is laid out floating this frame: the setting, except in high contrast
    /// (which keeps the docked layout).
    pub fn floating(&self) -> bool {
        self.settings.layout == UiLayout::Floating
            && self.settings.theme != crate::theme::ThemeChoice::HighContrast
    }
}

/// Height of the one top bar of the floating layout.
pub const TOP_BAR_HEIGHT: f32 = 44.0;
/// The least room the document state at the end of the top bar keeps (file buttons, the
/// Autosave switch and a short name).
const DOC_STATE_MIN: f32 = 300.0;
/// Room between the parts of the top bar.
const TOP_GAP: f32 = 12.0;

/// What the top bar folds to fit its row: first the menus into one "Menu" button, then the
/// command search into a magnifier; the search field gets narrower (down to `SEARCH_MIN`) to
/// show more of the document's name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TopFold {
    pub menus: bool,
    pub search: bool,
    /// The width of the command search field (when it is not folded).
    pub search_width: f32,
}

impl Default for TopFold {
    fn default() -> Self {
        TopFold {
            menus: false,
            search: false,
            search_width: crate::topbar::SEARCH_WIDTH,
        }
    }
}

/// The narrowest the command search field gets to make room for the document's name.
pub const SEARCH_MIN: f32 = 150.0;

/// The widths (points) the parts of the top bar need, measured with the fonts in use.
#[derive(Clone, Copy, Debug)]
pub struct TopWidths {
    pub logo: f32,
    pub menus: f32,
    pub menu_button: f32,
    pub personas: f32,
    pub search: f32,
    pub doc_state: f32,
}

impl TopWidths {
    pub fn measure(ui: &egui::Ui) -> TopWidths {
        let sp = ui.spacing();
        let pad = 2.0 * sp.button_padding.x;
        let gap = sp.item_spacing.x;
        let body = egui::FontId::proportional(crate::theme::TEXT_BODY);
        let text = |s: &str, font: &egui::FontId| {
            ui.painter()
                .layout_no_wrap(s.to_string(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        };
        let menus = crate::menus::MENU_TITLES
            .iter()
            .map(|t| text(crate::lang::menu_title(t), &body) + pad + gap)
            .sum::<f32>();
        let medium = crate::uifont::medium(ui.ctx(), crate::theme::TEXT_LABEL);
        let personas = crate::persona::Persona::ALL
            .iter()
            .map(|p| (text(p.display_label(), &medium) + pad).max(64.0) + 2.0)
            .sum::<f32>()
            + 2.0 * crate::menus::SEGMENT_INSET
            + gap;
        TopWidths {
            logo: 6.0 + 20.0 + 6.0 + 15.0 * crate::icons::WORDMARK_ASPECT + 6.0 + 6.0 + gap,
            menus,
            menu_button: text(nvp_i18n::tr("menu-folded"), &body) + pad + gap,
            personas: personas + TOP_GAP,
            search: crate::topbar::SEARCH_WIDTH + TOP_GAP + gap,
            // The whole name and state of the document as the last frame had them.
            doc_state: crate::topbar::doc_state_need(ui.ctx())
                .map_or(DOC_STATE_MIN, |n| (n + TOP_GAP).max(DOC_STATE_MIN)),
        }
    }

    /// What must fold for the row to fit `width`.
    /// A long document name never folds the menus or the search: it only takes the room the
    /// search field gives up (down to `SEARCH_MIN`), and is cut beyond that.
    pub fn fold(&self, width: f32) -> TopFold {
        let fixed = self.logo + self.personas + DOC_STATE_MIN;
        let field = crate::topbar::SEARCH_WIDTH;
        let extra = self.search - field;
        let more = (self.doc_state - DOC_STATE_MIN).max(0.0);
        for (menus, folded) in [(self.menus, false), (self.menu_button, true)] {
            let room = width - fixed - menus - extra;
            if room >= field {
                return TopFold {
                    menus: folded,
                    search: false,
                    search_width: (room - more).clamp(SEARCH_MIN, field).floor(),
                };
            }
        }
        TopFold {
            menus: true,
            search: true,
            search_width: field,
        }
    }
}

/// The one top bar of the floating layout: logo, the menus (or one "Menu" button), the persona
/// switch, the command search and, at the end, the document state with the Autosave switch.
pub fn top_bar(ui: &mut egui::Ui, app: &mut crate::app::Ui) {
    egui::MenuBar::new().ui(ui, |ui| {
        // Measured inside the bar, which has its own button style.
        let fold = TopWidths::measure(ui).fold(ui.available_width());
        // Mirrored when the interface runs right to left: the logo and the menus start at the
        // right edge.
        crate::lang::mirrored_row(ui, |ui| {
            crate::topbar::logo(ui, app);
            ui.add_space(6.0);
            if fold.menus {
                ui.menu_button(nvp_i18n::tr("menu-folded"), |ui| {
                    crate::menus::menu_items(ui, app)
                })
                .response
                .on_hover_text("File, Edit, Document and the other menus");
            } else {
                crate::menus::menu_items(ui, app);
            }
            ui.add_space(TOP_GAP);
            crate::menus::persona_bar(ui, app);
            ui.add_space(TOP_GAP);
            crate::topbar::command_search(ui, app, fold.search, fold.search_width);
            crate::topbar::document_state(ui, app);
        });
    });
}

/// Room between the cards, and between a card and the edge of the canvas.
pub const CARD_GAP: f32 = 8.0;
/// Corner radius of a card.
pub const CARD_RADIUS: u8 = crate::theme::RADIUS_POPUP;
/// How opaque a card is over the canvas.
pub const CARD_OPACITY: f32 = 0.94;
/// Width of the card of panels unless the person dragged its inner edge (wide enough for a
/// group of four tabs), the least it is dragged or squeezed to, and the most it is dragged to.
pub const DOCK_CARD_WIDTH: f32 = 344.0;
pub const DOCK_CARD_MIN: f32 = 280.0;
pub const DOCK_CARD_MAX: f32 = 560.0;
/// The share of the window's width the free part of the canvas keeps at least: a card of
/// panels dragged wide (or a narrow window) is narrowed to leave it.
pub const MIN_FREE_SHARE: f32 = 0.6;
/// Width of the grab zone on the inner edge of the card of panels (in the gap beside it).
pub const CARD_EDGE_GRAB: f32 = 6.0;

/// A card width from the settings or a drag, inside the card's limits.
pub fn clamp_card_width(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(DOCK_CARD_MIN, DOCK_CARD_MAX)
    } else {
        DOCK_CARD_WIDTH
    }
}
/// Room round the tabs inside the card of document tabs.
const TABS_PAD: f32 = 4.0;
/// Height of the card of document tabs.
pub const TABS_CARD_HEIGHT: f32 = crate::tabs::TAB_ROW_HEIGHT + 2.0 * TABS_PAD;

/// What the cards are placed from.
#[derive(Clone, Copy, Debug)]
pub struct CardInput {
    /// The area between the top bar and the status bar (the whole canvas).
    pub middle: egui::Rect,
    /// The tools, options and panels show (Tab hides them; the tabs card stays).
    pub show_ui: bool,
    pub tools_right: bool,
    pub panels_left: bool,
    /// The width the person gave the card of panels (`Settings::panels_card_width`).
    pub dock_width: f32,
    /// The height the tool column's content needs (`None` before it was first drawn).
    pub tools_height: Option<f32>,
    /// The width the document tabs need (`None` = no document open: no tabs card).
    pub tabs_width: Option<f32>,
}

/// Where each card goes, and the part of the canvas none of them covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cards {
    pub tools: Option<egui::Rect>,
    pub options: Option<egui::Rect>,
    pub dock: Option<egui::Rect>,
    pub tabs: Option<egui::Rect>,
    /// The free part of the canvas: the page is fitted and centred in it, the rulers sit at its
    /// top and left edges.
    pub free: egui::Rect,
}

impl Cards {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn all(&self) -> Vec<egui::Rect> {
        [self.tools, self.options, self.dock, self.tabs]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// Places the cards. The tool column stands outermost on its side (left unless the person put
/// it on the right), the panels beside it or on the other side, both from the top; the options
/// bar spans the room between them at the top, the tabs sit at the bottom in the middle of the
/// free part. Gaps of `CARD_GAP` everywhere. The panels card is as wide as the person made it,
/// narrowed (not below `DOCK_CARD_MIN`) where the free part would keep less than
/// `MIN_FREE_SHARE` of the width; the tool card is as high as its tools (it scrolls when the
/// window is lower).
pub fn plan(input: &CardInput) -> Cards {
    let g = CARD_GAP;
    let m = input.middle;
    let top = m.top() + g;
    let bottom = (m.bottom() - g).max(top);
    let mut left = m.left() + g;
    let mut right = (m.right() - g).max(left);
    let (mut tools, mut dock) = (None, None);
    if input.show_ui {
        let tools_w = crate::menus::TOOL_COLUMN_WIDTH;
        let tools_h = input
            .tools_height
            .map_or(bottom - top, |h| h.min(bottom - top));
        let tools_x = if input.tools_right {
            right -= tools_w + g;
            right + g
        } else {
            left += tools_w + g;
            left - g - tools_w
        };
        tools = Some(egui::Rect::from_min_size(
            egui::pos2(tools_x, top),
            egui::vec2(tools_w, tools_h),
        ));
        // The free part is the width less the tool card, the panels card and two gaps.
        let room = m.width() * (1.0 - MIN_FREE_SHARE) - tools_w - 2.0 * g;
        let dock_w = clamp_card_width(input.dock_width).min(room.max(DOCK_CARD_MIN));
        let dock_x = if input.panels_left {
            left += dock_w + g;
            left - g - dock_w
        } else {
            right -= dock_w + g;
            right + g
        };
        dock = Some(egui::Rect::from_min_max(
            egui::pos2(dock_x, top),
            egui::pos2(dock_x + dock_w, bottom),
        ));
    }
    let right = right.max(left);
    let options = input.show_ui.then(|| {
        egui::Rect::from_min_max(
            egui::pos2(left, top),
            egui::pos2(right, top + crate::theme::OPTIONS_BAR_HEIGHT),
        )
    });
    // The free part reaches to the cards' edges (the gaps belong to it).
    let mut free = egui::Rect::from_min_max(
        egui::pos2(
            if input.show_ui { left - g } else { m.left() },
            options.map_or(m.top(), |o| o.bottom()),
        ),
        egui::pos2(
            if input.show_ui { right + g } else { m.right() },
            m.bottom(),
        ),
    );
    let tabs = input.tabs_width.map(|w| {
        let w = (w + 2.0 * TABS_PAD).min(free.width() - 2.0 * g).max(80.0);
        egui::Rect::from_min_size(
            egui::pos2(free.center().x - w / 2.0, bottom - TABS_CARD_HEIGHT),
            egui::vec2(w, TABS_CARD_HEIGHT),
        )
    });
    if let Some(t) = tabs {
        free.max.y = t.top().max(free.min.y);
    }
    Cards {
        tools,
        options,
        dock,
        tabs,
        free,
    }
}

/// The look of a card: the panel colour slightly see-through, the card edge and shadow of the
/// look (`card_edge`, `card_shadow`) in the popup shadow's shape, round corners.
pub fn card_frame(style: &egui::Style) -> egui::Frame {
    let t = crate::theme::tokens();
    egui::Frame::new()
        .fill(t.panel.gamma_multiply(CARD_OPACITY))
        .stroke(egui::Stroke::new(1.0, t.card_edge))
        .corner_radius(CARD_RADIUS)
        .shadow(egui::epaint::Shadow {
            color: t.card_shadow,
            ..style.visuals.popup_shadow
        })
}

/// One card: an area at `rect` over the canvas (painted above it, below every window, popup and
/// menu), framed like a card, `add` drawn inside with `margin`.
fn card(
    ctx: &egui::Context,
    id: &str,
    rect: egui::Rect,
    margin: egui::Margin,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Background)
        .fixed_pos(rect.min)
        .default_size(rect.size())
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            ui.painter()
                .add(card_frame(ui.style()).paint(rect.shrink(1.0)));
            let inner = egui::Rect::from_min_max(
                rect.min + egui::vec2(f32::from(margin.left), f32::from(margin.top)),
                rect.max - egui::vec2(f32::from(margin.right), f32::from(margin.bottom)),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(rect);
            add(&mut child);
        });
}

/// The style of the dock inside the floating card: the groups stand apart as cards of their own
/// (`CARD_GAP` between them); the strip and the body are clear, the card behind them is painted
/// by `dock_card`.
pub fn card_dock_style(style: &egui::Style) -> egui_dock::Style {
    let t = crate::theme::tokens();
    let clear = egui::Color32::TRANSPARENT;
    let mut d = crate::theme::dock_style(style);
    d.tab_bar.bg_fill = clear;
    d.tab_bar.hline_color = clear;
    d.tab.tab_body.bg_fill = clear;
    d.tab.tab_body.stroke = egui::Stroke::NONE;
    for s in [
        &mut d.tab.active,
        &mut d.tab.focused,
        &mut d.tab.inactive,
        &mut d.tab.active_with_kb_focus,
        &mut d.tab.focused_with_kb_focus,
        &mut d.tab.inactive_with_kb_focus,
    ] {
        s.bg_fill = clear;
        s.corner_radius = egui::CornerRadius::same(crate::theme::RADIUS);
    }
    d.tab.hovered.bg_fill = t.hover;
    d.tab.hovered.corner_radius = egui::CornerRadius::same(crate::theme::RADIUS);
    d.separator.width = CARD_GAP;
    d.separator.color_idle = clear;
    // The separator is the whole gap between two cards: a faint accent band on hover, a
    // stronger one while dragged (a full grey band looked like a third card).
    d.separator.color_hovered = t.accent.gamma_multiply(0.25);
    d.separator.color_dragged = t.accent.gamma_multiply(0.45);
    d
}

/// The panels in their card: the one dock of panels (the same groups, fitting and helpers as
/// the docked layout) with each group painted as a card of its own.
fn dock_card(
    ctx: &egui::Context,
    rect: egui::Rect,
    app: &mut crate::app::Ui,
    dock: &mut egui_dock::DockState<crate::panels::Tab>,
) {
    egui::Area::new(egui::Id::new("dock_card"))
        .order(egui::Order::Background)
        .fixed_pos(rect.min)
        .default_size(rect.size())
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            // The cards behind the groups are painted after the dock knows where its groups
            // are, but under it.
            let behind = ui.painter().add(egui::Shape::Noop);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            let style = card_dock_style(child.style());
            crate::app::dock_inside(&mut child, app, dock, style);
            let frame = card_frame(ui.style());
            let shapes: Vec<egui::Shape> = dock
                .main_surface()
                .iter()
                .filter_map(|n| match n {
                    egui_dock::Node::Leaf(leaf) if leaf.rect.is_positive() => {
                        Some(frame.paint(leaf.rect.shrink(1.0)))
                    }
                    _ => None,
                })
                .collect();
            ui.painter().set(behind, egui::Shape::Vec(shapes));
        });
}

/// The inner edge of the card of panels (towards the canvas): dragging it makes the card wider
/// or narrower, and the width is remembered (`Settings::panels_card_width`) when the button is
/// let go. The zone lies in the gap beside the card, so it takes nothing from the panels.
fn card_edge(ctx: &egui::Context, card: egui::Rect, app: &mut crate::app::Ui) {
    let left = !app.settings.panels_on_left();
    let x = if left {
        card.left() - CARD_EDGE_GRAB - 1.0
    } else {
        card.right() + 1.0
    };
    let zone = egui::Rect::from_min_size(
        egui::pos2(x, card.top() + CARD_RADIUS as f32),
        egui::vec2(
            CARD_EDGE_GRAB,
            (card.height() - 2.0 * CARD_RADIUS as f32).max(0.0),
        ),
    );
    egui::Area::new(egui::Id::new("dock_card_edge"))
        .order(egui::Order::Background)
        .fixed_pos(zone.min)
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            let (_, r) = ui.allocate_exact_size(zone.size(), egui::Sense::drag());
            let r = crate::theme::label_as(r, "Panels width")
                .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
            if r.hovered() || r.dragged() {
                let t = crate::theme::tokens();
                let edge = if left { card.left() } else { card.right() };
                ui.painter().vline(
                    edge,
                    card.y_range().shrink(CARD_RADIUS as f32),
                    egui::Stroke::new(2.0, t.accent.gamma_multiply(0.6)),
                );
            }
            // The width follows the pointer against where it was pressed, never the sum of
            // every frame's movement: a one-frame jump of the pointer (absolute moves through
            // an automation tool, a pointer that leaves the window and comes back) was clamped on the
            // way out but not on the way back, so the card ended at its least or most width.
            let press_id = egui::Id::new("dock_card_edge_press");
            if r.is_pointer_button_down_on() {
                let start: Option<(f32, f32)> = ctx.data(|d| d.get_temp(press_id));
                let start = start.or_else(|| {
                    let origin = ctx.input(|i| i.pointer.press_origin())?;
                    let s = (card.width(), origin.x);
                    ctx.data_mut(|d| d.insert_temp(press_id, s));
                    Some(s)
                });
                let pos = ctx.input(|i| i.pointer.latest_pos());
                if r.dragged()
                    && let (Some((width, x)), Some(pos)) = (start, pos)
                {
                    let dx = pos.x - x;
                    let w = width + if left { -dx } else { dx };
                    app.settings.panels_card_width = clamp_card_width(w);
                }
            } else {
                ctx.data_mut(|d| d.remove_temp::<(f32, f32)>(press_id));
            }
            if r.drag_stopped() {
                let s = app.settings.clone();
                app.set_preferences(s);
            }
        });
}

/// Remembers which layout the last frame had; on a switch the dock fits its groups to the new
/// height again.
pub fn note_layout(ctx: &egui::Context, floating: bool) {
    let id = egui::Id::new("floating_layout_was");
    let was: Option<bool> = ctx.data(|d| d.get_temp(id));
    if was.is_some_and(|w| w != floating) {
        crate::layout::forget_fit(ctx);
        crate::layout::reveal_selected_layer(ctx);
    }
    ctx.data_mut(|d| d.insert_temp(id, floating));
}

/// The cards the last frame placed (tests and the layout check).
#[cfg_attr(not(test), allow(dead_code))]
pub fn placed(ctx: &egui::Context) -> Option<Cards> {
    ctx.data(|d| d.get_temp(egui::Id::new("floating_cards")))
}

/// The floating layout below the top bar: the cards over the canvas. What is left of `ui` is
/// the canvas (all of it); `Ui::canvas_free` says which part of it no card covers.
pub fn cards(
    ui: &mut egui::Ui,
    app: &mut crate::app::Ui,
    dock: &mut egui_dock::DockState<crate::panels::Tab>,
) {
    let ctx = ui.ctx().clone();
    let mut middle = ui.available_rect_before_wrap();
    // The Effects persona: the timeline is a card along the bottom; the rest is planned above.
    let effects = app.persona == crate::persona::Persona::Effects && app.show_ui;
    let timeline = effects.then(|| {
        let h = crate::animui::timeline_height(middle.height());
        let r = egui::Rect::from_min_max(
            egui::pos2(middle.left() + CARD_GAP, middle.bottom() - CARD_GAP - h),
            egui::pos2(middle.right() - CARD_GAP, middle.bottom() - CARD_GAP),
        );
        middle.max.y = r.top();
        r
    });
    let input = CardInput {
        middle,
        show_ui: app.show_ui,
        tools_right: app.settings.tools_on_right(),
        panels_left: app.settings.panels_on_left(),
        dock_width: app.settings.panels_card_width,
        tools_height: crate::menus::tool_column_rects(&ctx)
            .map(|r| r.content_height + crate::theme::SPACE_SM),
        tabs_width: app
            .has_document
            .then(|| crate::tabs::card_row_width(ui, app)),
    };
    let placed = plan(&input);
    app.canvas_free = Some(placed.free);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("floating_cards"), placed));
    if let Some(r) = placed.tools {
        card(&ctx, "tools_card", r, egui::Margin::ZERO, |ui| {
            crate::menus::tool_column(ui, app);
        });
    }
    if let Some(r) = placed.options {
        let y = ((crate::theme::OPTIONS_BAR_HEIGHT - crate::theme::CONTROL) / 2.0).floor() as i8;
        card(
            &ctx,
            "options_card",
            r,
            egui::Margin::symmetric(10, y),
            |ui| {
                crate::menus::options_bar(ui, app);
            },
        );
    }
    if let Some(r) = timeline {
        card(&ctx, "timeline_card", r, egui::Margin::same(8), |ui| {
            crate::animui::timeline(ui, app);
        });
    }
    if let Some(r) = placed.dock {
        if effects {
            card(&ctx, "effects_card", r, egui::Margin::same(10), |ui| {
                crate::animui::side_panels(ui, app);
            });
        } else {
            dock_card(&ctx, r, app, dock);
        }
        card_edge(&ctx, r, app);
    }
    if let Some(r) = placed.tabs {
        card(
            &ctx,
            "tabs_card",
            r,
            egui::Margin::same(TABS_PAD as i8),
            |ui| crate::tabs::card_row(ui, app),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_words_round_trip_and_high_contrast_stays_docked() {
        for l in UiLayout::ALL {
            assert_eq!(UiLayout::parse(l.key()), Some(l));
        }
        assert_eq!(UiLayout::parse("tiled"), None);
        assert_eq!(UiLayout::default(), UiLayout::Docked);
        let mut app = crate::app::Ui::new();
        assert!(!app.floating(), "docked is the standard");
        app.settings.layout = UiLayout::Floating;
        app.settings.theme = crate::theme::ThemeChoice::Dark;
        assert!(app.floating());
        app.settings.look = crate::theme::Look::Navy;
        app.settings.theme = crate::theme::ThemeChoice::Light;
        assert!(app.floating(), "Navy light floats too");
        app.settings.theme = crate::theme::ThemeChoice::HighContrast;
        assert!(!app.floating(), "high contrast keeps the docked layout");
    }

    /// Draws the top bar `width` points wide and returns the AccessKit bounds by name.
    fn top_bar_at(width: f32) -> Vec<(String, egui::Rect)> {
        let mut app = crate::app::Ui::new();
        app.create_document(nvp_core::Document::new(20, 20, 72.0));
        app.current_path = Some(std::path::PathBuf::from(
            "/tmp/a-very-long-file-name-that-would-push-everything-out-of-the-way.nvp",
        ));
        app.settings.layout = UiLayout::Floating;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 720.0),
            )),
            ..Default::default()
        };
        let mut found = None;
        let mut applied = false;
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                if !applied {
                    applied = crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                }
                egui::Panel::top("menubar")
                    .exact_size(TOP_BAR_HEIGHT)
                    .show(ui, |ui| top_bar(ui, &mut app));
            });
            out.textures_delta.clear();
            found = out.platform_output.accesskit_update;
        }
        found
            .expect("accesskit")
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                let label = n
                    .label()
                    .map(str::to_string)
                    .or(n.value().map(str::to_string))?;
                let b = n.bounds()?;
                Some((
                    label,
                    egui::Rect::from_min_max(
                        egui::pos2(b.x0 as f32, b.y0 as f32),
                        egui::pos2(b.x1 as f32, b.y1 as f32),
                    ),
                ))
            })
            .collect()
    }

    /// At every window width the logo, the menus (or the Menu button), the persona switch, the
    /// command search and the Autosave switch sit on the one row in that order, inside the
    /// window, without overlapping; wide windows show every menu title.
    #[test]
    fn the_floating_top_bar_fits_every_window_width() {
        for width in [1920.0, 1600.0, 1280.0, 1024.0] {
            let nodes = top_bar_at(width);
            let get = |name: &str| {
                nodes
                    .iter()
                    .find(|(l, _)| l == name)
                    .map(|(_, r)| *r)
                    .unwrap_or_else(|| panic!("{width}: no {name}: {nodes:?}"))
            };
            let logo = get("About Norse Vecpixel");
            let first_menu = nodes
                .iter()
                .find(|(l, _)| l == "File" || l == "Menu")
                .map(|(_, r)| *r)
                .expect("File or Menu");
            // The persona switch is the right-most "Vector" (the menu of that name comes first).
            let last = |name: &str| {
                nodes
                    .iter()
                    .filter(|(l, _)| l == name)
                    .map(|(_, r)| *r)
                    .max_by(|a, b| a.left().total_cmp(&b.left()))
                    .unwrap_or_else(|| panic!("{width}: no {name}"))
            };
            let vector = last("Vector");
            let layout = last("Layout");
            let search = get("Search commands");
            let switch = get("Autosave");
            let menus_end = if nodes.iter().any(|(l, _)| l == "Help") {
                get("Help").right()
            } else {
                first_menu.right()
            };
            assert!(logo.right() <= first_menu.left() + 0.5, "{width}: logo");
            assert!(
                menus_end <= vector.left(),
                "{width}: menus {menus_end} personas {vector:?}"
            );
            assert!(
                layout.right() <= search.left(),
                "{width}: personas {layout:?} search {search:?}"
            );
            assert!(
                search.right() <= switch.left(),
                "{width}: search {search:?} switch {switch:?}"
            );
            assert!(switch.right() <= width + 0.5, "{width}: switch {switch:?}");
            for (_, r) in &nodes {
                assert!(
                    r.bottom() <= TOP_BAR_HEIGHT + 0.5,
                    "{width}: {r:?} below the bar"
                );
            }
            if width >= 1600.0 {
                assert!(
                    nodes.iter().any(|(l, _)| l == "Help"),
                    "{width}: the menus should not fold"
                );
            }
        }
    }
}
