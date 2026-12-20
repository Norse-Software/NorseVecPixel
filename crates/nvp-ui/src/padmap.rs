//! What the buttons, rings, strips and dials on a tablet's pad do (`tablet::PadEvent`). Every
//! one does nothing until the person gives it a job in Preferences > Pen and tablet: a pad
//! button runs any action that can have a shortcut (`keymap::Action`), a ring, strip or dial
//! changes the brush size, zooms or turns the view.
//!
//! `PadMapper` is pure: it turns pad events into `PadCommand`s (rings and strips report where
//! the finger is, so it keeps the last place and works out how far it moved); `Ui::run_pad`
//! carries them out.

use crate::keymap::Action;
use crate::tablet::PadEvent;

/// Pad buttons that can be given a job (tablets have up to 18; the rest stay unused).
pub const MAX_PAD_BUTTONS: usize = 18;

/// The job of a ring, strip or dial.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TurnUse {
    #[default]
    Off,
    BrushSize,
    Zoom,
    RotateView,
}

impl TurnUse {
    pub const ALL: [TurnUse; 4] = [
        TurnUse::Off,
        TurnUse::BrushSize,
        TurnUse::Zoom,
        TurnUse::RotateView,
    ];

    pub fn key(self) -> &'static str {
        match self {
            TurnUse::Off => "off",
            TurnUse::BrushSize => "size",
            TurnUse::Zoom => "zoom",
            TurnUse::RotateView => "rotate",
        }
    }

    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|u| u.key() == k)
    }

    pub fn label(self) -> &'static str {
        match self {
            TurnUse::Off => "Nothing",
            TurnUse::BrushSize => "Brush size",
            TurnUse::Zoom => "Zoom",
            TurnUse::RotateView => "Turn the view",
        }
    }
}

/// The person's pad settings (`settings.txt`: `pad_button_N=<action id>`, `pad_ring=`,
/// `pad_strip=`, `pad_dial=`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PadMap {
    pub buttons: [Option<Action>; MAX_PAD_BUTTONS],
    pub ring: TurnUse,
    pub strip: TurnUse,
    pub dial: TurnUse,
}

impl PadMap {
    pub fn is_empty(&self) -> bool {
        self.buttons.iter().all(Option::is_none)
            && [self.ring, self.strip, self.dial]
                .iter()
                .all(|u| *u == TurnUse::Off)
    }

    /// The settings.txt lines (only those that are set).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (i, a) in self.buttons.iter().enumerate() {
            if let Some(a) = a {
                out.push_str(&format!("pad_button_{i}={}\n", a.id()));
            }
        }
        for (key, u) in [
            ("pad_ring", self.ring),
            ("pad_strip", self.strip),
            ("pad_dial", self.dial),
        ] {
            if u != TurnUse::Off {
                out.push_str(&format!("{key}={}\n", u.key()));
            }
        }
        out
    }

    /// Reads one settings line; false when the key is not a pad key.
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        if let Some(n) = key.strip_prefix("pad_button_") {
            if let Ok(i) = n.parse::<usize>()
                && i < MAX_PAD_BUTTONS
            {
                self.buttons[i] = Action::from_id(value);
            }
            return true;
        }
        let slot = match key {
            "pad_ring" => &mut self.ring,
            "pad_strip" => &mut self.strip,
            "pad_dial" => &mut self.dial,
            _ => return false,
        };
        *slot = TurnUse::from_key(value).unwrap_or_default();
        true
    }
}

/// What a pad event asks the program to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadCommand {
    Run(Action),
    /// Multiply the brush size by this.
    BrushSize(f32),
    /// Multiply the zoom by this.
    Zoom(f32),
    /// Turn the view by this many radians (clockwise).
    Rotate(f32),
}

/// Degrees of ring travel that double the brush size or the zoom (a half turn).
const DOUBLE_PER_DEGREES: f32 = 180.0;
/// Degrees one dial notch counts as.
const DEGREES_PER_NOTCH: f32 = 15.0;

/// Turns pad events into commands (keeps where each ring and strip finger was).
#[derive(Clone, Debug, Default)]
pub struct PadMapper {
    rings: Vec<Option<f32>>,
    strips: Vec<Option<f32>>,
}

fn slot(list: &mut Vec<Option<f32>>, index: usize) -> &mut Option<f32> {
    let i = index.min(63);
    if list.len() <= i {
        list.resize(i + 1, None);
    }
    &mut list[i]
}

/// The shortest way from angle `a` to angle `b`, in degrees (-180..=180).
pub fn angle_step(a: f32, b: f32) -> f32 {
    let d = (b - a).rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

impl PadMapper {
    pub fn step(&mut self, e: PadEvent, map: &PadMap) -> Option<PadCommand> {
        match e {
            PadEvent::Button { button, pressed } => {
                let action = map.buttons.get(button as usize).copied().flatten()?;
                pressed.then_some(PadCommand::Run(action))
            }
            PadEvent::Ring { index, angle } => {
                let last = slot(&mut self.rings, index);
                let Some(now) = angle.filter(|a| a.is_finite()) else {
                    *last = None;
                    return None;
                };
                let before = last.replace(now)?;
                turn(map.ring, angle_step(before, now))
            }
            PadEvent::Strip { index, position } => {
                let last = slot(&mut self.strips, index);
                let Some(now) = position.filter(|p| p.is_finite()) else {
                    *last = None;
                    return None;
                };
                let before = last.replace(now)?;
                // A whole strip counts as a whole turn of a ring.
                turn(map.strip, (now - before) * 360.0)
            }
            PadEvent::Dial { steps, .. } if steps.is_finite() => {
                turn(map.dial, steps * DEGREES_PER_NOTCH)
            }
            PadEvent::Dial { .. } => None,
        }
    }
}

/// The command for `degrees` of travel of a ring, strip or dial with job `u`.
fn turn(u: TurnUse, degrees: f32) -> Option<PadCommand> {
    if degrees == 0.0 || !degrees.is_finite() {
        return None;
    }
    let factor = 2f32.powf(degrees.clamp(-720.0, 720.0) / DOUBLE_PER_DEGREES);
    match u {
        TurnUse::Off => None,
        TurnUse::BrushSize => Some(PadCommand::BrushSize(factor)),
        TurnUse::Zoom => Some(PadCommand::Zoom(factor)),
        TurnUse::RotateView => Some(PadCommand::Rotate(degrees.to_radians())),
    }
}

impl crate::app::Ui {
    /// Carries out what a pad event asks for, and notes it for the Input Monitor.
    pub fn take_pad_event(&mut self, e: PadEvent) {
        self.input_log.pad(&e);
        let map = self.settings.pad.clone();
        if let Some(cmd) = self.pad_mapper.step(e, &map) {
            self.run_pad(cmd);
        }
    }

    pub fn run_pad(&mut self, cmd: PadCommand) {
        match cmd {
            PadCommand::Run(a) => self.run_action(a),
            PadCommand::BrushSize(f) => {
                self.brush.radius = (self.brush.radius * f).clamp(0.5, 2500.0);
            }
            PadCommand::Zoom(f) => {
                let v = &mut self.view;
                let new = (v.zoom * f).clamp(crate::canvas::MIN_ZOOM, crate::canvas::MAX_ZOOM);
                v.pan *= new / v.zoom;
                v.zoom = new;
                v.fitted = None;
            }
            PadCommand::Rotate(r) => {
                let v = &mut self.view;
                let (s, c) = r.sin_cos();
                // The page turns about the middle of the canvas, like the view's turn keys.
                v.pan = egui::vec2(v.pan.x * c - v.pan.y * s, v.pan.x * s + v.pan.y * c);
                v.rotation = (v.rotation + r).rem_euclid(std::f32::consts::TAU);
                v.fitted = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persona::Tool;

    fn ring(angle: Option<f32>) -> PadEvent {
        PadEvent::Ring { index: 0, angle }
    }

    #[test]
    fn everything_is_off_until_given_a_job() {
        let map = PadMap::default();
        assert!(map.is_empty());
        let mut m = PadMapper::default();
        for e in [
            PadEvent::Button {
                button: 0,
                pressed: true,
            },
            ring(Some(10.0)),
            ring(Some(40.0)),
            PadEvent::Dial {
                index: 0,
                steps: 2.0,
            },
        ] {
            assert_eq!(m.step(e, &map), None);
        }
    }

    #[test]
    fn a_button_runs_its_action_once_on_the_press() {
        let mut map = PadMap::default();
        map.buttons[2] = Some(Action::Undo);
        let mut m = PadMapper::default();
        let press = |b, p| PadEvent::Button {
            button: b,
            pressed: p,
        };
        assert_eq!(
            m.step(press(2, true), &map),
            Some(PadCommand::Run(Action::Undo))
        );
        assert_eq!(m.step(press(2, false), &map), None);
        assert_eq!(m.step(press(3, true), &map), None);
        assert_eq!(m.step(press(999, true), &map), None, "an unknown button");
    }

    #[test]
    fn a_ring_turn_scales_by_how_far_the_finger_moved_and_wraps_round() {
        let mut map = PadMap {
            ring: TurnUse::BrushSize,
            ..Default::default()
        };
        let mut m = PadMapper::default();
        assert_eq!(
            m.step(ring(Some(350.0)), &map),
            None,
            "the first place only"
        );
        // 350 -> 20 is 30 degrees clockwise, across the top.
        let Some(PadCommand::BrushSize(f)) = m.step(ring(Some(20.0)), &map) else {
            panic!("a size change");
        };
        assert!((f - 2f32.powf(30.0 / 180.0)).abs() < 1e-5);
        // Back the other way shrinks.
        let Some(PadCommand::BrushSize(f)) = m.step(ring(Some(350.0)), &map) else {
            panic!();
        };
        assert!(f < 1.0);
        // A lift forgets the place: the next touch starts fresh, with no jump.
        assert_eq!(m.step(ring(None), &map), None);
        assert_eq!(m.step(ring(Some(180.0)), &map), None);
        map.ring = TurnUse::RotateView;
        let Some(PadCommand::Rotate(r)) = m.step(ring(Some(270.0)), &map) else {
            panic!();
        };
        assert!((r - 90f32.to_radians()).abs() < 1e-5);
        assert_eq!(m.step(ring(Some(f32::NAN)), &map), None);
    }

    #[test]
    fn strips_and_dials_zoom() {
        let map = PadMap {
            strip: TurnUse::Zoom,
            dial: TurnUse::Zoom,
            ..Default::default()
        };
        let mut m = PadMapper::default();
        let strip = |p| PadEvent::Strip {
            index: 1,
            position: Some(p),
        };
        assert_eq!(m.step(strip(0.25), &map), None);
        let Some(PadCommand::Zoom(f)) = m.step(strip(0.75), &map) else {
            panic!();
        };
        assert!((f - 2.0).abs() < 1e-4, "half a strip = half a turn = twice");
        let Some(PadCommand::Zoom(f)) = m.step(
            PadEvent::Dial {
                index: 0,
                steps: -1.0,
            },
            &map,
        ) else {
            panic!();
        };
        assert!(f < 1.0);
    }

    #[test]
    fn the_pad_settings_survive_their_text_form() {
        let mut map = PadMap::default();
        map.buttons[0] = Some(Action::Undo);
        map.buttons[5] = Some(Action::Tool(Tool::Eraser));
        map.ring = TurnUse::BrushSize;
        map.dial = TurnUse::RotateView;
        let text = map.to_text();
        let mut back = PadMap::default();
        for line in text.lines() {
            let (k, v) = line.split_once('=').unwrap();
            assert!(back.read(k, v));
        }
        assert_eq!(back, map);
        let mut junk = PadMap::default();
        assert!(junk.read("pad_button_99", "Undo"));
        assert!(junk.read("pad_button_1", "NoSuchThing"));
        assert!(junk.read("pad_ring", "spin"));
        assert!(!junk.read("pen_size", "1"));
        assert!(junk.is_empty());
    }

    #[test]
    fn angle_steps_take_the_short_way() {
        assert_eq!(angle_step(10.0, 20.0), 10.0);
        assert_eq!(angle_step(350.0, 10.0), 20.0);
        assert_eq!(angle_step(10.0, 350.0), -20.0);
        assert_eq!(angle_step(0.0, 180.0), 180.0);
    }
}
