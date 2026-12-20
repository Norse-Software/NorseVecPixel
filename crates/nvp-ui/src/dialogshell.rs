//! The shell every dialog shares (Frost): one frame (the panel colour, a pearl edge, the window
//! radius, 24 pt of room inside), a title row (an 18 pt Medium title, an optional dim line under
//! it, an optional close cross), the body, and a footer under a hairline with the quiet
//! secondary buttons and the one primary button at the right.
//!
//! Use it for new dialogs:
//!
//! ```ignore
//! dialogshell::window("Export", "export_window").show(ctx, |ui| {
//!     if dialogshell::title_row(ui, "Export", None, true) { cancel = true; }
//!     /* body */
//!     dialogshell::footer(ui, |ui| { /* left: a note */ }, |ui| {
//!         ok = ui.add(theme::primary_button("Export")).clicked();
//!         cancel |= ui.add(dialogshell::secondary_button("Cancel")).clicked();
//!     });
//! });
//! ```
//!
//! The right part of the footer is laid out from the right, so the primary button is added
//! first.

use egui::{CornerRadius, Stroke};

use crate::theme::{self, Mode};

/// Room between the dialog's edge and its contents.
pub const MARGIN: f32 = theme::SPACE_2XL;
/// The height of the footer row (its buttons are `CONTROL_LG` high).
pub const FOOTER_HEIGHT: f32 = theme::CONTROL_LG;
/// The height the title row takes without a subtitle (with its gap below).
pub const TITLE_HEIGHT: f32 = 26.0 + theme::SPACE_LG;
/// What the shell itself takes of the height: margins, title row and footer (with its line and
/// gaps). A body that scrolls can be `window height - CHROME - subtitle` high.
pub const CHROME: f32 = 2.0 * MARGIN + TITLE_HEIGHT + FOOTER_HEIGHT + 2.0 * theme::SPACE_LG + 1.0;

fn line() -> f32 {
    if theme::mode() == Mode::HighContrast {
        2.0
    } else {
        1.0
    }
}

/// The frame of a dialog: the panel colour, a pearl edge, the window radius and the window
/// shadow of the style.
pub fn frame(style: &egui::Style) -> egui::Frame {
    let t = theme::tokens();
    egui::Frame::window(style)
        .fill(t.panel)
        .stroke(Stroke::new(line(), t.pearl))
        .corner_radius(CornerRadius::same(theme::RADIUS_WINDOW))
        .inner_margin(egui::Margin::same(MARGIN as i8))
}

/// A dialog window in the shell's frame: no egui title bar (the title row is drawn inside),
/// fixed in size, in the middle of the screen. `id` keeps the window's place in egui's memory.
///
/// While it is open it holds the keyboard and the pointer the way a dialog should: Tab moves
/// between its own controls (not through the menu bar and the panels behind it), the program's
/// shortcuts wait (`blocks_shortcuts`), clicks on the work behind it do nothing, and Esc closes
/// it through `title_row` (when it has a close cross). Popups opened from it still work: they lie
/// above it. It lies in the foreground layer, above tool windows and the dock's own little
/// areas (group grips), which would otherwise still take Tab and clicks.
pub fn window<'a>(ctx: &egui::Context, title: &'a str, id: &str) -> egui::Window<'a> {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new(id));
    ctx.memory_mut(|m| m.set_modal_layer(layer));
    backdrop(ctx, id);
    window_beside(ctx, title, id).order(egui::Order::Foreground)
}

/// An invisible sheet over the whole window, above everything but the foreground (the dialog
/// itself, its popups, tooltips): egui's modal layer stops clicks behind a dialog but not hover,
/// so buttons behind it still lit up and showed their tooltips. The sheet takes the pointer
/// (and does nothing with it). It senses clicks without being focusable, so it is no control a
/// screen reader or Tab would find.
fn backdrop(ctx: &egui::Context, id: &str) {
    let rect = ctx.content_rect();
    let area = egui::Area::new(egui::Id::new(id).with("dialog_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.interact(rect, ui.id().with("sheet"), egui::Sense::CLICK);
        });
    // Above the tool windows of the middle layer, whatever was touched last.
    ctx.move_to_top(area.response.layer_id);
}

/// `window` without holding the keyboard and the pointer: for a panel-like dialog that works
/// together with the canvas (Select and Mask paints on it).
pub fn window_beside<'a>(ctx: &egui::Context, title: &'a str, id: &str) -> egui::Window<'a> {
    note_popups(ctx);
    egui::Window::new(title)
        .id(egui::Id::new(id))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .frame(frame(&ctx.global_style()))
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
}

/// A tool window in the shell's frame that stays open beside the work: no egui title bar (the
/// title row is drawn inside), centred when it first opens, then movable by its background and
/// resizable like an ordinary egui window. Use `window` for dialogs that sit in the middle.
pub fn floating<'a>(ctx: &egui::Context, title: &'a str, id: &str) -> egui::Window<'a> {
    egui::Window::new(title)
        .id(egui::Id::new(id))
        .title_bar(false)
        .collapsible(false)
        .frame(frame(&ctx.global_style()))
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
}

/// A tool window in the shell's frame: `w` (made with `egui::Window::new`; `id` becomes its id)
/// without egui's title bar, in the shell's frame, but NOT anchored: the person moves it by its
/// title row and it keeps the size rules `w` has (default size, resizable). For windows that
/// stay open while the person works on the canvas (Layer Effects, Help Topics); draw
/// `title_row` first inside.
///
/// egui lets a window without a title bar be dragged from anywhere, and that drag took the press
/// of some controls inside (colour buttons), so the window itself is not movable: its title row
/// moves it instead (`drag_handle`).
pub fn tool<'a>(ctx: &egui::Context, id: egui::Id, w: egui::Window<'a>) -> egui::Window<'a> {
    tool_placed(
        ctx,
        id,
        w,
        egui::Align2::CENTER_CENTER,
        ctx.content_rect().center(),
    )
}

/// `tool` with its own first place: `pivot` of the window at `at` until the person moves it
/// (the Text window starts at the right, beside the text being typed, not over it).
pub fn tool_placed<'a>(
    ctx: &egui::Context,
    id: egui::Id,
    w: egui::Window<'a>,
    pivot: egui::Align2,
    at: egui::Pos2,
) -> egui::Window<'a> {
    ctx.data_mut(|d| d.insert_temp(tool_key(id), true));
    let w = w
        .id(id)
        .title_bar(false)
        .collapsible(false)
        .movable(false)
        .frame(frame(&ctx.global_style()));
    // Once the window has settled at its first place (a few passes: the first one only
    // measures it), that place is kept: a window whose contents grow (a section opened, an
    // animation chosen) grows downwards instead of moving its buttons away from the pointer.
    if ctx
        .data(|d| d.get_temp::<egui::Pos2>(pos_key(id)))
        .is_none()
    {
        let shown = ctx.data_mut(|d| {
            let n = d.get_temp_mut_or_default::<u32>(settle_key(id));
            *n += 1;
            *n
        });
        if shown > SETTLE_PASSES
            && let Some(at) = ctx.memory(|m| m.area_rect(id))
        {
            ctx.data_mut(|d| d.insert_temp(pos_key(id), at.min));
        }
    }
    match ctx.data(|d| d.get_temp::<egui::Pos2>(pos_key(id))) {
        Some(p) => w.current_pos(p),
        // Until the person moves it: where the caller asked (egui's own first place is the top
        // left corner, over the menu bar).
        None => w.pivot(pivot).default_pos(at),
    }
}

/// Marks a window made by `tool` (its title row moves it).
fn tool_key(id: egui::Id) -> egui::Id {
    egui::Id::new("dialogshell_tool").with(id)
}

/// Passes a tool window is shown at its first place before that place is kept.
const SETTLE_PASSES: u32 = 3;

/// How many passes a tool window has been shown before its place is kept.
fn settle_key(id: egui::Id) -> egui::Id {
    egui::Id::new("dialogshell_tool_settle").with(id)
}

/// Where the person put a tool window.
fn pos_key(id: egui::Id) -> egui::Id {
    egui::Id::new("dialogshell_tool_pos").with(id)
}

/// In a tool window: the title row (`height` high from the cursor) moves the window.
fn drag_handle(ui: &mut egui::Ui, height: f32) {
    let window = ui.layer_id().id;
    let ctx = ui.ctx().clone();
    if !ctx.data(|d| d.get_temp::<bool>(tool_key(window)).unwrap_or(false)) {
        return;
    }
    let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
    // Made before the row's own controls, so the close cross stays on top of it.
    let r = ui.interact(rect, window.with("title_drag"), egui::Sense::drag());
    if r.hovered() || r.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }
    if r.dragged() {
        let delta = r.drag_delta();
        if let Some(at) = ctx.memory(|m| m.area_rect(window)) {
            let p = ctx
                .data(|d| d.get_temp::<egui::Pos2>(pos_key(window)))
                .unwrap_or(at.min);
            ctx.data_mut(|d| d.insert_temp(pos_key(window), p + delta));
            ctx.request_repaint();
        }
    }
}

/// A modal dialog in the shell's frame (the program behind it is dimmed).
pub fn modal(ctx: &egui::Context, id: &str) -> egui::Modal {
    note_popups(ctx);
    egui::Modal::new(egui::Id::new(id)).frame(frame(&ctx.global_style()))
}

/// Whether a dialog (`window` or `modal`) holds the keyboard: the program's shortcuts wait
/// while one is open (a Tab, a tool key or Delete pressed in a dialog is meant for the dialog).
pub fn blocks_shortcuts(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer()).is_some()
}

fn popups_key() -> egui::Id {
    egui::Id::new("dialogshell_popups_open")
}

/// Notes, once per pass and before the dialog is drawn, whether a popup (a drop-down, a colour
/// popup) was open: Esc then closes that popup and not the dialog.
fn note_popups(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    if ctx
        .data(|d| d.get_temp::<(u64, bool)>(popups_key()))
        .is_some_and(|(p, _)| p == pass)
    {
        return;
    }
    let open = egui::Popup::is_any_open(ctx);
    ctx.data_mut(|d| d.insert_temp(popups_key(), (pass, open)));
}

/// Esc was pressed to close a dialog: the key was pressed this pass and no popup was open when
/// the dialog began to draw (that Esc only closes the popup). Use it instead of asking egui for
/// the key in dialogs.
pub fn escape_pressed(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let popup = match ctx.data(|d| d.get_temp::<(u64, bool)>(popups_key())) {
        Some((p, open)) if p == pass => open,
        _ => egui::Popup::is_any_open(ctx),
    };
    !popup && ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

/// The title row: the title in the heading size, a dim line under it when `subtitle` is given,
/// and a close cross at the right when `close` is true. Returns whether the cross was clicked.
pub fn title_row(ui: &mut egui::Ui, title: &str, subtitle: Option<&str>, close: bool) -> bool {
    title_row_with(ui, title, subtitle, close, |_| {})
}

/// `title_row` with something of the dialog's own at the right (a logo), left of the cross.
pub fn title_row_with(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: Option<&str>,
    close: bool,
    right: impl FnOnce(&mut egui::Ui),
) -> bool {
    let t = theme::tokens();
    let mut closed = false;
    // A dialog on top (not a tool window beside the work) also closes with Esc.
    let on_top = ui.ctx().memory(|m| m.top_modal_layer()) == Some(ui.layer_id());
    let lines = if subtitle.is_some() { 2.0 } else { 1.0 };
    drag_handle(ui, 26.0 * lines);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = theme::SPACE_XS;
            // Not selectable: a selectable label takes the drag that moves a tool window.
            ui.add(
                egui::Label::new(
                    egui::RichText::new(title)
                        .font(crate::uifont::medium(ui.ctx(), theme::TEXT_HEADING))
                        .color(t.text),
                )
                .selectable(false),
            );
            if let Some(s) = subtitle {
                ui.add(
                    egui::Label::new(egui::RichText::new(s).color(t.text_dim)).selectable(false),
                );
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if close {
                closed = close_button(ui, on_top).clicked();
            }
            right(ui);
        });
    });
    ui.add_space(theme::SPACE_LG - ui.spacing().item_spacing.y.min(theme::SPACE_LG));
    // Esc closes the dialog on top, as the cross's tooltip says (tool windows beside the work
    // keep Esc for the canvas).
    if close && on_top && escape_pressed(ui.ctx()) {
        closed = true;
    }
    closed
}

/// The close cross of a title row (painted: the interface font has no good cross). `esc` says
/// whether Esc closes it too (dialogs on top; tool windows leave Esc to the canvas).
pub fn close_button(ui: &mut egui::Ui, esc: bool) -> egui::Response {
    let t = theme::tokens();
    let (rect, r) = ui.allocate_exact_size(
        egui::vec2(theme::CONTROL, theme::CONTROL),
        egui::Sense::click(),
    );
    if r.hovered() {
        ui.painter().rect_filled(rect, theme::RADIUS, t.hover);
    }
    let c = rect.center();
    let d = 4.5;
    let stroke = Stroke::new(1.5, if r.hovered() { t.text } else { t.text_dim });
    let p = ui.painter();
    p.line_segment([c + egui::vec2(-d, -d), c + egui::vec2(d, d)], stroke);
    p.line_segment([c + egui::vec2(-d, d), c + egui::vec2(d, -d)], stroke);
    crate::focusring::set_shape(ui.ctx(), r.id, rect, f32::from(theme::RADIUS));
    let tip = if esc { "Close (Esc)" } else { "Close" };
    theme::named(r, "Close").on_hover_text(tip)
}

/// The footer: a hairline across the dialog, then one row with `left` (a note, a field) at the
/// left and `right` laid out from the right edge (add the primary button first).
pub fn footer<L, R>(
    ui: &mut egui::Ui,
    left: impl FnOnce(&mut egui::Ui) -> L,
    right: impl FnOnce(&mut egui::Ui) -> R,
) -> (L, R) {
    ui.add_space(theme::SPACE_LG - ui.spacing().item_spacing.y.min(theme::SPACE_LG));
    let (rule, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rule, 0.0, theme::tokens().hairline);
    ui.add_space(theme::SPACE_LG - ui.spacing().item_spacing.y.min(theme::SPACE_LG));
    ui.horizontal(|ui| {
        ui.set_min_height(FOOTER_HEIGHT);
        ui.spacing_mut().interact_size.y = FOOTER_HEIGHT;
        ui.spacing_mut().item_spacing.x = theme::SPACE_MD;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = right(ui);
            ui.add_space(theme::SPACE_LG);
            // What is left of the row, laid out from its left edge.
            let l = ui
                .with_layout(egui::Layout::left_to_right(egui::Align::Center), left)
                .inner;
            (l, r)
        })
        .inner
    })
    .inner
}

/// A quiet button of the footer (Cancel, Save to My Presets): raised with a pearl edge, as high
/// as the primary button.
pub fn secondary_button(text: &str) -> egui::Button<'static> {
    let t = theme::tokens();
    egui::Button::new(text.to_string())
        .fill(t.raised)
        .stroke(Stroke::new(line(), t.pearl))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .min_size(egui::vec2(88.0, FOOTER_HEIGHT))
}

/// The primary button sized for the footer.
pub fn primary_button(text: &str) -> theme::PrimaryButton {
    theme::primary_button(text)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .min_size(egui::vec2(104.0, FOOTER_HEIGHT))
}

/// A preset chip: a pill one control high, raised with a pearl edge; the chosen one has an
/// accent edge.
pub fn chip(text: &str, selected: bool) -> egui::Button<'static> {
    let t = theme::tokens();
    let edge = if selected {
        Stroke::new(1.5_f32.max(line()), t.accent)
    } else {
        Stroke::new(line(), t.pearl)
    };
    egui::Button::new(egui::RichText::new(text.to_string()).color(t.text))
        .fill(t.raised)
        .stroke(edge)
        .selected(selected)
        .corner_radius(CornerRadius::same((theme::CONTROL / 2.0) as u8))
        .min_size(egui::vec2(0.0, theme::CONTROL))
}

/// A small dim caption above a group of controls ("Quick presets").
pub fn group_caption(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(theme::TEXT_SMALL)
            .color(theme::tokens().text_dim),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shell in a context of `size`: title, a body and the footer.
    fn run(size: egui::Vec2) -> (bool, egui::Rect, Vec<String>) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut labels = Vec::new();
        let mut closed = false;
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |e| {
                let ctx = e.ctx().clone();
                window(&ctx, "Test", "shell_test").show(&ctx, |ui| {
                    ui.set_width(400.0);
                    closed |= title_row(ui, "Test", Some("A line under it"), true);
                    ui.label("Body");
                    footer(
                        ui,
                        |ui| ui.label("Left"),
                        |ui| {
                            ui.add(primary_button("OK"));
                            ui.add(secondary_button("Cancel"));
                        },
                    );
                });
            });
            out.textures_delta.clear();
            if let Some(u) = out.platform_output.accesskit_update {
                labels = u
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().map(str::to_string))
                    .collect();
            }
        }
        let r = ctx
            .memory(|m| m.area_rect(egui::Id::new("shell_test")))
            .expect("shown");
        (closed, r, labels)
    }

    /// A tool window moves by its title row, and a click-only control inside still gets its
    /// clicks (egui's drag-anywhere for windows without a title bar took them).
    #[test]
    fn a_tool_window_moves_by_its_title_row_and_its_controls_keep_their_clicks() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("tool_test");
        let mut clicks = 0;
        let mut spot = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        let run = |events: Vec<egui::Event>,
                   clicks: &mut i32,
                   spot: &mut (egui::Rect, egui::Rect)| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |e| {
                let ctx = e.ctx().clone();
                tool(&ctx, id, egui::containers::Window::new("Tool"))
                    .default_pos([100.0, 100.0])
                    .show(&ctx, |ui| {
                        title_row(ui, "Tool", None, true);
                        let (r, resp) =
                            ui.allocate_exact_size(egui::vec2(40.0, 20.0), egui::Sense::click());
                        spot.0 = r;
                        if resp.clicked() {
                            *clicks += 1;
                        }
                        // A colour button opens its popup from a click too.
                        let mut c = [10, 20, 30, 255];
                        spot.1 =
                            egui::Rect::from_min_size(ui.cursor().min, ui.spacing().interact_size);
                        crate::colorui::colour_popup(ui, "Colour", &mut c, false);
                    });
            });
            out.textures_delta.clear();
        };
        for _ in 0..3 {
            run(vec![], &mut clicks, &mut spot);
        }
        let press = |p: egui::Pos2, down: bool| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: down,
            modifiers: egui::Modifiers::NONE,
        };
        let c = spot.0.center();
        run(vec![egui::Event::PointerMoved(c)], &mut clicks, &mut spot);
        run(vec![press(c, true)], &mut clicks, &mut spot);
        run(vec![press(c, false)], &mut clicks, &mut spot);
        assert_eq!(clicks, 1, "the control inside got its click");
        let c = spot.1.center();
        run(vec![egui::Event::PointerMoved(c)], &mut clicks, &mut spot);
        run(vec![press(c, true)], &mut clicks, &mut spot);
        run(vec![press(c, false)], &mut clicks, &mut spot);
        run(vec![], &mut clicks, &mut spot);
        assert!(egui::Popup::is_any_open(&ctx), "the colour popup opened");
        // Drag the title row 50 to the right.
        let start = ctx.memory(|m| m.area_rect(id)).expect("shown");
        let grab = start.min + egui::vec2(MARGIN + 20.0, MARGIN + 8.0);
        run(
            vec![egui::Event::PointerMoved(grab)],
            &mut clicks,
            &mut spot,
        );
        run(vec![press(grab, true)], &mut clicks, &mut spot);
        for i in 1..=5 {
            let p = grab + egui::vec2(10.0 * i as f32, 0.0);
            run(vec![egui::Event::PointerMoved(p)], &mut clicks, &mut spot);
        }
        run(
            vec![press(grab + egui::vec2(50.0, 0.0), false)],
            &mut clicks,
            &mut spot,
        );
        run(vec![], &mut clicks, &mut spot);
        let end = ctx.memory(|m| m.area_rect(id)).expect("shown");
        assert!(
            (end.min.x - start.min.x - 50.0).abs() < 12.0 && (end.min.y - start.min.y).abs() < 1.0,
            "{start:?} -> {end:?}"
        );
    }

    /// The painted resize mark of a tool window grabs: a press in the middle of the mark (egui
    /// draws it about 12 pt in from the corner, because of the round corner) resizes the window.
    #[test]
    fn the_resize_mark_of_a_tool_window_is_where_it_grabs() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("grip_test");
        let run = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |e| {
                let ctx = e.ctx().clone();
                theme::apply(&ctx, Mode::Dark);
                tool(&ctx, id, egui::containers::Window::new("Grip"))
                    .default_size([300.0, 200.0])
                    .show(&ctx, |ui| {
                        title_row(ui, "Grip", None, true);
                        ui.label("Body");
                    });
            });
            out.textures_delta.clear();
        };
        for _ in 0..3 {
            run(vec![]);
        }
        let start = ctx.memory(|m| m.area_rect(id)).expect("shown");
        // The middle of egui's mark: `resize_corner_size` 12 moved in by the radius offset.
        let reach = theme::resize_mark_reach(theme::RADIUS_WINDOW, 12.0);
        let mark = start.max - egui::Vec2::splat(reach - 1.0 - 6.0);
        let press = |p: egui::Pos2, down: bool| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: down,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![egui::Event::PointerMoved(mark)]);
        run(vec![press(mark, true)]);
        for i in 1..=4 {
            run(vec![egui::Event::PointerMoved(
                mark + egui::vec2(10.0, 8.0) * i as f32,
            )]);
        }
        run(vec![press(mark + egui::vec2(40.0, 32.0), false)]);
        run(vec![]);
        let end = ctx.memory(|m| m.area_rect(id)).expect("shown");
        // The window follows the drag (its height follows its contents, which do not fill it).
        assert!(
            (end.width() - start.width() - 40.0).abs() < 6.0,
            "{start:?} -> {end:?}"
        );
    }

    #[test]
    fn the_shell_has_a_named_close_cross_and_a_footer_inside_the_frame() {
        let (closed, r, labels) = run(egui::vec2(900.0, 600.0));
        assert!(!closed);
        assert!(labels.iter().any(|l| l == "Close"), "{labels:?}");
        assert!(labels.iter().any(|l| l == "OK"), "{labels:?}");
        assert!(labels.iter().any(|l| l == "Cancel"), "{labels:?}");
        // 400 of content and the margins on both sides.
        assert!(
            (r.width() - (400.0 + 2.0 * MARGIN + 2.0)).abs() < 3.0,
            "{r:?}"
        );
        // The shell's own height stays close to what CHROME says.
        assert!(r.height() < CHROME + 60.0, "{r:?}");
    }

    /// Buttons behind an open dialog no longer light up or show their tooltips; the dialog's
    /// own buttons still do, and closing the dialog gives the hover back.
    #[test]
    fn controls_behind_a_dialog_get_no_hover() {
        use std::cell::Cell;
        let ctx = egui::Context::default();
        let behind = Cell::new(egui::Rect::NOTHING);
        let inside = Cell::new(egui::Rect::NOTHING);
        let hovered = Cell::new((false, false));
        let frame = |pos: egui::Pos2, open: bool| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                events: vec![egui::Event::PointerMoved(pos)],
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |e| {
                let ctx = e.ctx().clone();
                egui::CentralPanel::default().show(e, |ui| {
                    let r = ui.button("Behind");
                    behind.set(r.rect);
                    hovered.set((r.hovered(), hovered.get().1));
                });
                if open {
                    window(&ctx, "Test", "hover_test").show(&ctx, |ui| {
                        let r = ui.button("Inside");
                        inside.set(r.rect);
                        hovered.set((hovered.get().0, r.hovered()));
                    });
                }
            });
            out.textures_delta.clear();
        };
        for _ in 0..3 {
            frame(egui::Pos2::ZERO, true);
        }
        for _ in 0..2 {
            frame(behind.get().center(), true);
        }
        assert!(
            !hovered.get().0,
            "the button behind the dialog is not hovered"
        );
        for _ in 0..2 {
            frame(inside.get().center(), true);
        }
        assert!(hovered.get().1, "the dialog's own button is hovered");
        for _ in 0..3 {
            frame(behind.get().center(), false);
        }
        assert!(
            hovered.get().0,
            "without the dialog the button is hovered again"
        );
    }
}
