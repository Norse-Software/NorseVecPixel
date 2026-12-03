//! The right-click menu of every text field: Cut, Copy, Paste and Select All.
//!
//! egui's text fields have no menu of their own, so this one is added for all of them at once:
//! `end_frame` runs after every widget of a frame and looks at the field that has the keyboard.
//! A right press on a field gives it the keyboard (egui does that) and puts the caret where it
//! was pressed; the selection of the frame before is put back, so Copy and Cut act on what was
//! selected. The menu's actions are carried out by the field itself: Cut, Copy and Paste ask
//! the window for the matching clipboard event (`ViewportCommand::RequestCut/Copy/Paste`, which
//! eframe turns into `Event::Cut/Copy/Paste(text)` for the next frame, read from the same system
//! clipboard as Ctrl+V), and the field gets the keyboard back so the event reaches it.

use egui::text::{CCursor, CCursorRange};
use egui::{Context, Id, Pos2};

/// One item of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Action {
    pub(crate) const ALL: [Action; 4] =
        [Action::Cut, Action::Copy, Action::Paste, Action::SelectAll];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Action::Cut => "Cut",
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::SelectAll => "Select All",
        }
    }

    fn keys(self) -> &'static str {
        match self {
            Action::Cut => "Ctrl+X",
            Action::Copy => "Ctrl+C",
            Action::Paste => "Ctrl+V",
            Action::SelectAll => "Ctrl+A",
        }
    }

    /// Whether the action changes the text (so it has no place in a read-only field).
    fn edits(self) -> bool {
        matches!(self, Action::Cut | Action::Paste)
    }
}

/// The open menu: for which field, where, and from which pass on.
#[derive(Clone, Copy, Debug)]
struct Open {
    field: Id,
    at: Pos2,
    pass: u64,
}

/// The field with the keyboard at the end of the last frame and its selection then.
#[derive(Clone, Copy, Debug)]
struct Seen {
    field: Id,
    range: Option<CCursorRange>,
}

fn open_id() -> Id {
    Id::new("nvp_edit_menu")
}

fn seen_id() -> Id {
    Id::new("nvp_edit_menu_seen")
}

fn read_only_id() -> Id {
    Id::new("nvp_edit_menu_read_only")
}

/// Marks a text field that shows text to read and copy but not to change (a `TextEdit` over a
/// `&str`): its menu offers Cut and Paste greyed out. Call it every frame the field is drawn.
pub(crate) fn read_only(response: &egui::Response) {
    let id = response.id;
    response.ctx.data_mut(|d| {
        let set = d.get_temp_mut_or_default::<egui::IdSet>(read_only_id());
        set.insert(id);
    });
}

/// Whether `field` was marked with `read_only`.
fn is_read_only(ctx: &Context, field: Id) -> bool {
    ctx.data(|d| {
        d.get_temp::<egui::IdSet>(read_only_id())
            .is_some_and(|s| s.contains(&field))
    })
}

/// Whether the menu is showing. Popups that close on a click outside them (the colour picker,
/// the font list) stay open while it shows, because a click on the menu is outside them.
pub(crate) fn is_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Open>(open_id()).is_some())
}

/// The close behaviour for a popup that holds text fields: `normal`, but never closing on a
/// click while the edit menu is open (its items lie outside the popup).
pub(crate) fn popup_close(
    ctx: &Context,
    normal: egui::PopupCloseBehavior,
) -> egui::PopupCloseBehavior {
    if is_open(ctx) {
        egui::PopupCloseBehavior::IgnoreClicks
    } else {
        normal
    }
}

/// The field the menu was opened for, while it shows.
#[cfg(test)]
pub(crate) fn open_for(ctx: &Context) -> Option<Id> {
    ctx.data(|d| d.get_temp::<Open>(open_id()).map(|o| o.field))
}

/// Carries out `action` on the text field `field`: it gets the keyboard back, and the clipboard
/// event (or the selection) is waiting for it in the next frame.
pub(crate) fn run(ctx: &Context, field: Id, action: Action) {
    ctx.memory_mut(|m| m.request_focus(field));
    if action.edits() && is_read_only(ctx, field) {
        return;
    }
    match action {
        Action::Cut => ctx.send_viewport_cmd(egui::ViewportCommand::RequestCut),
        Action::Copy => ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy),
        Action::Paste => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
        Action::SelectAll => {
            if let Some(mut state) = egui::TextEdit::load_state(ctx, field) {
                // The end is put inside the text by the field when it reads it.
                state.cursor.set_char_range(Some(CCursorRange::two(
                    CCursor::new(0),
                    CCursor::new(usize::MAX),
                )));
                let range = state.cursor.char_range();
                state.store(ctx, field);
                ctx.data_mut(|d| d.insert_temp(seen_id(), Seen { field, range }));
            }
        }
    }
    ctx.request_repaint();
}

/// Whether the pointer is over the field `id` (as it was laid out this frame or the last).
fn pointer_on(ctx: &Context, id: Id, pos: Option<Pos2>) -> bool {
    let Some(pos) = pos else { return false };
    ctx.read_response(id)
        .is_some_and(|r| r.interact_rect.contains(pos) && ctx.layer_id_at(pos) == Some(r.layer_id))
}

/// Runs after every widget of a frame: opens the menu on a right click on a text field, keeps
/// the selection a right press would take away, and draws the menu.
pub fn end_frame(ctx: &Context) {
    let focused = ctx.memory(|m| m.focused());
    let field = focused.and_then(|id| egui::TextEdit::load_state(ctx, id).map(|s| (id, s)));
    let (pressed, clicked, pos) = ctx.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Secondary),
            i.pointer.button_clicked(egui::PointerButton::Secondary),
            i.pointer.interact_pos(),
        )
    });
    if let Some((id, mut state)) = field {
        let seen: Option<Seen> = ctx.data(|d| d.get_temp(seen_id()));
        // Asked only on a right press or click: `read_response` works the response out again,
        // and in a frame with a left click outside a field that was made this very frame
        // (a rename field opened by a double-click or a menu item) egui then takes the keyboard
        // away from it, so the field closed again at once.
        let on = (pressed || clicked) && pointer_on(ctx, id, pos);
        let kept = seen
            .filter(|s| s.field == id)
            .and_then(|s| s.range)
            .filter(|r| r.primary != r.secondary);
        if pressed
            && on
            && let Some(range) = kept
        {
            // A right press moves the caret to the pointer; Copy and Cut are for what was
            // selected.
            state.cursor.set_char_range(Some(range));
            state.store(ctx, id);
        } else {
            let range = state.cursor.char_range();
            ctx.data_mut(|d| d.insert_temp(seen_id(), Seen { field: id, range }));
        }
        if clicked
            && on
            && let Some(at) = pos
        {
            let pass = ctx.cumulative_pass_nr();
            ctx.data_mut(|d| {
                d.insert_temp(
                    open_id(),
                    Open {
                        field: id,
                        at,
                        pass,
                    },
                )
            });
        }
    }
    show(ctx);
}

/// Draws the open menu and closes it after a choice, on Esc or on a press elsewhere.
fn show(ctx: &Context) {
    let Some(open) = ctx.data(|d| d.get_temp::<Open>(open_id())) else {
        return;
    };
    let mut chosen = None;
    let read_only = is_read_only(ctx, open.field);
    let area = egui::Area::new(open_id().with("area"))
        .order(egui::Order::Tooltip)
        .fixed_pos(open.at)
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_min_width(150.0);
                for a in Action::ALL {
                    let b = egui::Button::new(a.label())
                        .shortcut_text(a.keys())
                        .frame(false);
                    let r = crate::theme::named(
                        ui.add_enabled(!(read_only && a.edits()), b),
                        a.label(),
                    );
                    #[cfg(test)]
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(open_id().with(a.label()), r.rect);
                        d.insert_temp(open_id().with((a.label(), "enabled")), r.enabled());
                    });
                    if r.clicked() {
                        chosen = Some(a);
                    }
                }
            });
        });
    let press_elsewhere = open.pass < ctx.cumulative_pass_nr()
        && ctx.input(|i| i.pointer.any_pressed())
        && !area.response.contains_pointer();
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some(a) = chosen {
        run(ctx, open.field, a);
    }
    if chosen.is_some() || press_elsewhere || escape {
        ctx.data_mut(|d| d.remove::<Open>(open_id()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with one single-line field (through `add_field`) and the menu, at a fixed clock.
    struct Rig {
        ctx: egui::Context,
        time: f64,
        text: String,
        field: Option<egui::Response>,
        read_only: bool,
    }

    impl Rig {
        fn new(text: &str) -> Self {
            Self {
                ctx: egui::Context::default(),
                time: 1.0,
                text: text.into(),
                field: None,
                read_only: false,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            use crate::theme::FieldExt;
            self.time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let text = &mut self.text;
            let field = &mut self.field;
            let read_only = self.read_only;
            let mut out = self.ctx.run_ui(raw, |u| {
                egui::CentralPanel::default().show(u, |u| {
                    let r = if read_only {
                        let r = u.add_field(
                            egui::TextEdit::singleline(&mut text.as_str()).desired_width(200.0),
                        );
                        super::read_only(&r);
                        r
                    } else {
                        u.add_field(egui::TextEdit::singleline(text).desired_width(200.0))
                    };
                    *field = Some(r);
                });
                end_frame(u.ctx());
            });
            out.textures_delta.clear();
            out
        }

        fn rect(&self) -> egui::Rect {
            self.field.as_ref().expect("drawn").rect
        }

        fn id(&self) -> Id {
            self.field.as_ref().expect("drawn").id
        }

        fn button(&mut self, p: Pos2, button: egui::PointerButton) {
            self.frame(vec![egui::Event::PointerMoved(p)]);
            self.frame(vec![egui::Event::PointerButton {
                pos: p,
                button,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.frame(vec![egui::Event::PointerButton {
                pos: p,
                button,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        /// The middle of the menu item `label` as last drawn.
        fn item(&self, label: &str) -> Pos2 {
            self.ctx
                .data(|d| d.get_temp::<egui::Rect>(open_id().with(label)))
                .expect("menu item drawn")
                .center()
        }

        fn selection(&self) -> Option<(usize, usize)> {
            let s = egui::TextEdit::load_state(&self.ctx, self.id())?;
            let r = s.cursor.char_range()?;
            let n = self.text.chars().count();
            let a: usize = r.primary.index.into();
            let b: usize = r.secondary.index.into();
            let (a, b) = (a.min(n), b.min(n));
            Some((a.min(b), a.max(b)))
        }
    }

    fn commands(out: &egui::FullOutput) -> Vec<egui::ViewportCommand> {
        out.viewport_output
            .values()
            .flat_map(|v| v.commands.clone())
            .collect()
    }

    fn copied(out: &egui::FullOutput) -> Option<String> {
        out.platform_output.commands.iter().find_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
    }

    #[test]
    fn a_right_click_on_a_text_field_opens_the_edit_menu_and_paste_reaches_the_field() {
        let mut rig = Rig::new("old");
        rig.frame(vec![]);
        let p = rig.rect().center();
        rig.button(p, egui::PointerButton::Secondary);
        assert_eq!(
            open_for(&rig.ctx),
            Some(rig.id()),
            "the menu is open for the field"
        );
        assert!(
            rig.ctx.memory(|m| m.has_focus(rig.id())),
            "the field has the keyboard"
        );
        // Every item is there.
        let out = rig.frame(vec![]);
        let shapes = format!("{:?}", out.shapes);
        for a in Action::ALL {
            assert!(shapes.contains(a.label()), "{} is in the menu", a.label());
        }
        // Select All, then Paste: the window is asked for the clipboard, and the text it sends
        // replaces the selection.
        let at = rig.item("Select All");
        rig.button(at, egui::PointerButton::Primary);
        assert!(open_for(&rig.ctx).is_none(), "the menu closed");
        rig.frame(vec![]);
        assert_eq!(rig.selection(), Some((0, 3)), "all of the text is selected");
        rig.button(p, egui::PointerButton::Secondary);
        assert!(open_for(&rig.ctx).is_some());
        assert_eq!(
            rig.selection(),
            Some((0, 3)),
            "a right click keeps the selection"
        );
        let at = rig.item("Paste");
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        rig.frame(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        let out = rig.frame(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            commands(&out).contains(&egui::ViewportCommand::RequestPaste),
            "Paste asks the window for the clipboard text"
        );
        // What the window sends back in the next frame (the clipboard itself is never read in
        // tests).
        rig.frame(vec![egui::Event::Paste("new".into())]);
        assert_eq!(rig.text, "new");
    }

    /// A field that only shows text (the MCP snippet in Preferences) offers Copy and Select
    /// All; Cut and Paste are greyed out and do nothing.
    #[test]
    fn a_read_only_field_greys_out_cut_and_paste() {
        let mut rig = Rig::new("keep me");
        rig.read_only = true;
        rig.frame(vec![]);
        let p = rig.rect().center();
        rig.button(p, egui::PointerButton::Secondary);
        assert_eq!(open_for(&rig.ctx), Some(rig.id()), "the menu opens");
        for (label, asked) in [
            ("Paste", egui::ViewportCommand::RequestPaste),
            ("Cut", egui::ViewportCommand::RequestCut),
        ] {
            if open_for(&rig.ctx).is_none() {
                rig.button(p, egui::PointerButton::Secondary);
            }
            let at = rig.item(label);
            rig.frame(vec![egui::Event::PointerMoved(at)]);
            rig.frame(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            let out = rig.frame(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            assert!(
                !commands(&out).contains(&asked),
                "{label} is greyed out in a read-only field"
            );
            let enabled: Option<bool> = rig
                .ctx
                .data(|d| d.get_temp(open_id().with((label, "enabled"))));
            assert_eq!(enabled, Some(false), "{label} is drawn greyed out");
        }
        let copy: Option<bool> = rig
            .ctx
            .data(|d| d.get_temp(open_id().with(("Copy", "enabled"))));
        assert_eq!(copy, Some(true), "Copy is offered");
        run(&rig.ctx, rig.id(), Action::Paste);
        let out = rig.frame(vec![]);
        assert!(!commands(&out).contains(&egui::ViewportCommand::RequestPaste));
        run(&rig.ctx, rig.id(), Action::Copy);
        let out = rig.frame(vec![]);
        assert!(
            commands(&out).contains(&egui::ViewportCommand::RequestCopy),
            "Copy still works"
        );
        assert_eq!(rig.text, "keep me");
    }

    #[test]
    fn copy_and_cut_act_on_the_selection_the_right_click_kept() {
        let mut rig = Rig::new("hello world");
        rig.frame(vec![]);
        let id = rig.id();
        rig.ctx.memory_mut(|m| m.request_focus(id));
        rig.frame(vec![]);
        // Select "hello".
        let mut s = egui::TextEdit::load_state(&rig.ctx, id).expect("state");
        s.cursor
            .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(5))));
        s.store(&rig.ctx, id);
        rig.frame(vec![]);
        // A right click on the end of the field (away from the selection) keeps it.
        let p = rig.rect().right_center() - egui::vec2(10.0, 0.0);
        rig.button(p, egui::PointerButton::Secondary);
        assert_eq!(rig.selection(), Some((0, 5)));
        run(&rig.ctx, id, Action::Copy);
        let out = rig.frame(vec![]);
        assert!(commands(&out).contains(&egui::ViewportCommand::RequestCopy));
        let out = rig.frame(vec![egui::Event::Copy]);
        assert_eq!(copied(&out).as_deref(), Some("hello"));
        run(&rig.ctx, id, Action::Cut);
        let out = rig.frame(vec![]);
        assert!(commands(&out).contains(&egui::ViewportCommand::RequestCut));
        let out = rig.frame(vec![egui::Event::Cut]);
        assert_eq!(copied(&out).as_deref(), Some("hello"));
        assert_eq!(rig.text, " world");
    }

    #[test]
    fn the_menu_closes_on_escape_and_on_a_click_elsewhere_and_not_for_other_widgets() {
        let mut rig = Rig::new("abc");
        rig.frame(vec![]);
        let p = rig.rect().center();
        rig.button(p, egui::PointerButton::Secondary);
        assert!(is_open(&rig.ctx));
        rig.frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(!is_open(&rig.ctx), "Esc closes it");
        rig.button(p, egui::PointerButton::Secondary);
        assert!(is_open(&rig.ctx));
        rig.button(egui::pos2(500.0, 350.0), egui::PointerButton::Primary);
        assert!(!is_open(&rig.ctx), "a click elsewhere closes it");
        // A right click on empty space opens nothing.
        rig.button(egui::pos2(500.0, 350.0), egui::PointerButton::Secondary);
        assert!(!is_open(&rig.ctx));
    }
}
