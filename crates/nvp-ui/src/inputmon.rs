//! Input Monitor (Help menu): shows what the mouse, pen and touch devices send to the program,
//! so a drawing tablet that does not draw can be looked into (does the pen move the pointer,
//! does the tip press arrive as a button or as a touch, is there pressure).

use std::collections::VecDeque;

use crate::app::Ui;

const KEEP: usize = 14;

/// The last events and some counts.
#[derive(Default)]
pub struct InputLog {
    lines: VecDeque<String>,
    moves: u64,
    buttons: u64,
    touches: u64,
    /// The largest force seen in a touch event (pens report their pressure this way).
    max_force: Option<f32>,
    last_pos: Option<egui::Pos2>,
    /// Events of the tablet's pad (buttons, rings, strips, dials), and the last one in words.
    pads: u64,
    pub last_pad: Option<String>,
}

impl InputLog {
    fn push(&mut self, line: String) {
        if self.lines.len() == KEEP {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Notes an event of the tablet's pad.
    pub fn pad(&mut self, e: &crate::tablet::PadEvent) {
        self.pads += 1;
        let line = pad_words(e);
        self.last_pad = Some(line.clone());
        self.push(line);
    }

    /// Takes the events of this frame into the log.
    pub fn feed(&mut self, events: &[egui::Event]) {
        for e in events {
            match e {
                egui::Event::PointerMoved(p) => {
                    self.moves += 1;
                    self.last_pos = Some(*p);
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    self.buttons += 1;
                    self.push(format!(
                        "button {button:?} {} at {:.0},{:.0}",
                        if *pressed { "down" } else { "up" },
                        pos.x,
                        pos.y
                    ));
                }
                egui::Event::Touch {
                    phase, pos, force, ..
                } => {
                    self.touches += 1;
                    if let Some(f) = force {
                        self.max_force = Some(self.max_force.map_or(*f, |m| m.max(*f)));
                    }
                    self.push(format!(
                        "touch {phase:?} at {:.0},{:.0}{}",
                        pos.x,
                        pos.y,
                        force.map_or(String::new(), |f| format!(" force {f:.2}"))
                    ));
                }
                egui::Event::PointerGone => self.push("pointer left the window".into()),
                _ => {}
            }
        }
    }
}

/// A pad event in words; buttons are counted from 1 as printed on most tablets.
pub fn pad_words(e: &crate::tablet::PadEvent) -> String {
    use crate::tablet::PadEvent as P;
    match *e {
        P::Button { button, pressed } => format!(
            "pad button {} {}",
            button.saturating_add(1),
            if pressed { "down" } else { "up" }
        ),
        P::Ring { index, angle } => match angle {
            Some(a) => format!("pad ring {} at {a:.0} degrees", index + 1),
            None => format!("pad ring {} let go", index + 1),
        },
        P::Strip { index, position } => match position {
            Some(p) => format!("pad strip {} at {:.0} %", index + 1, p * 100.0),
            None => format!("pad strip {} let go", index + 1),
        },
        P::Dial { index, steps } => format!("pad dial {} turned {steps:+.1}", index + 1),
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.input_monitor_open {
        return;
    }
    let events = ctx.input(|i| i.raw.events.clone());
    app.input_log.feed(&events);
    let mut open = true;
    let win_id = egui::Id::new("Input Monitor");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Input Monitor"))
        .default_width(380.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Input Monitor", None, true) {
                open = false;
            }
            ui.label("Move and press with the pen or the mouse over this window:");
            let l = &app.input_log;
            ui.label(format!(
                "pointer moves: {}   button events: {}   touch events: {}",
                l.moves, l.buttons, l.touches
            ));
            if let Some(p) = l.last_pos {
                ui.label(format!("last pointer position: {:.0}, {:.0}", p.x, p.y));
            }
            ui.label(match l.max_force {
                Some(f) => format!("pressure reported (largest so far): {f:.2}"),
                None => "no pressure reported yet".to_string(),
            });
            ui.separator();
            ui.label(format!("Pen protocol: {}", app.pen_status));
            ui.label(format!("Pen samples received: {}", app.stylus.samples));
            ui.label(match &app.input_log.last_pad {
                Some(last) => format!("Pad events received: {}   last: {last}", app.input_log.pads),
                None => "No pad events yet (buttons, rings and strips on the tablet)".into(),
            });
            if !app.pen_outputs.is_empty() {
                let names: Vec<String> = app
                    .pen_outputs
                    .iter()
                    .map(|o| {
                        let n = if o.name.is_empty() { "screen" } else { &o.name };
                        format!("{n} {}x{} at {},{}", o.width, o.height, o.x, o.y)
                    })
                    .collect();
                ui.label(format!("Screens: {}", names.join("; ")));
            }
            if app.pen_map_hint_applies() {
                ui.separator();
                crate::penmap::advice(ui, app.pen_desktop, &app.pen_outputs);
            }
            if let Some(p) = app.stylus.last {
                ui.label(format!(
                    "last pen sample: {:.0}, {:.0}  pressure {:.2}  tilt {:.0}, {:.0}{}{}",
                    p.x,
                    p.y,
                    p.pressure,
                    p.tilt.0,
                    p.tilt.1,
                    if p.eraser { "  eraser end" } else { "" },
                    if p.down { "  touching" } else { "" },
                ));
            }
            ui.separator();
            for line in &l.lines {
                ui.monospace(line);
            }
            if l.lines.is_empty() {
                ui.weak("No button or touch events yet.");
            }
            let clear = crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    ui.add(crate::dialogshell::secondary_button("Clear"))
                        .clicked()
                },
            )
            .1;
            if clear {
                app.input_log = InputLog::default();
            }
        });
    app.input_monitor_open = open;
    // Keep drawing while it is open, so moves are counted.
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_counts_moves_and_remembers_buttons_touches_and_pressure() {
        let mut log = InputLog::default();
        let p = egui::pos2(10.0, 20.0);
        log.feed(&[
            egui::Event::PointerMoved(p),
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(0),
                phase: egui::TouchPhase::Start,
                pos: p,
                force: Some(0.6),
            },
        ]);
        assert_eq!((log.moves, log.buttons, log.touches), (2, 1, 1));
        assert_eq!(log.max_force, Some(0.6));
        assert_eq!(log.lines.len(), 2);
        for _ in 0..40 {
            log.feed(&[egui::Event::PointerGone]);
        }
        assert_eq!(log.lines.len(), KEEP);
    }

    #[test]
    fn pad_events_are_counted_and_said_in_words() {
        use crate::tablet::PadEvent as P;
        let mut log = InputLog::default();
        log.pad(&P::Button {
            button: 0,
            pressed: true,
        });
        assert_eq!(log.last_pad.as_deref(), Some("pad button 1 down"));
        log.pad(&P::Ring {
            index: 0,
            angle: Some(90.0),
        });
        log.pad(&P::Strip {
            index: 1,
            position: None,
        });
        log.pad(&P::Dial {
            index: 0,
            steps: -1.0,
        });
        assert_eq!(log.pads, 4);
        assert_eq!(log.last_pad.as_deref(), Some("pad dial 1 turned -1.0"));
        assert!(log.lines.iter().any(|l| l == "pad ring 1 at 90 degrees"));
        assert!(log.lines.iter().any(|l| l == "pad strip 2 let go"));
        assert_eq!(
            pad_words(&P::Button {
                button: u32::MAX,
                pressed: false
            }),
            format!("pad button {} up", u32::MAX)
        );
    }
}
