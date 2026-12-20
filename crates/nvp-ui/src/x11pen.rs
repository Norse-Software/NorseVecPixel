//! Pen pressure and tilt on X11, through XInput 2 (x11rb, already built for winit's own X11
//! support; no other crate). Wayland is the first window system (`tablet.rs`); this is the
//! fallback when the window runs on X11 or XWayland.
//!
//! On X11 the pen moves the ordinary pointer, so winit already reports where it is and when
//! its tip presses. What is missing is the pressure and the tilt. A thread opens its OWN X
//! connection, finds the slave devices that have an "Abs Pressure" axis (tablet pens and
//! erasers) and listens for their RAW events on the root window: raw events reach every client
//! that asks for them, even while the window holds the pointer grab of a drag (normal device
//! events would go to the grabbing client, winit, only). `PenMerge` keeps the newest pressure,
//! tilt and buttons, and `PenMerge::samples` turns the frame's pointer events into the same
//! `PenSample`s the Wayland path makes, so everything after that is shared.
//!
//! Limits: a pointer position comes once per pointer event of the frame (winit's), not once per
//! pen report; the pressure is the newest one at that moment. A mouse moved within
//! `ACTIVE_FOR` of the pen counts as the pen. Proximity is guessed from the reports.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::tablet::PenSample;

/// After the last report of a pen it still counts as near this long (unless its tip is down).
pub const ACTIVE_FOR: Duration = Duration::from_millis(300);

/// One raw report of a tablet device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawPen {
    /// 0..=1, when the report carried it.
    pub pressure: Option<f32>,
    /// Degrees (x, y), when the report carried it.
    pub tilt_x: Option<f32>,
    pub tilt_y: Option<f32>,
    /// A button went down (true) or up (false): 1 = tip, 2 and 3 = barrel buttons.
    pub button: Option<(u32, bool)>,
    /// The device is an eraser (its name says so).
    pub eraser: bool,
    pub time: u32,
}

/// The axes of one tablet device that matter: (valuator number, min, max).
#[derive(Clone, Debug, PartialEq)]
pub struct PenDevice {
    pub id: u16,
    pub pressure: (u16, f64, f64),
    pub tilt_x: Option<(u16, f64, f64)>,
    pub tilt_y: Option<(u16, f64, f64)>,
    pub eraser: bool,
}

/// What a device announces, as far as this module cares.
#[derive(Clone, Debug)]
pub struct DeviceAxes {
    pub id: u16,
    pub name: String,
    /// (valuator number, label atom, min, max).
    pub valuators: Vec<(u16, u32, f64, f64)>,
}

/// The atoms of the axis labels ("Abs Pressure", "Abs Tilt X", "Abs Tilt Y"); 0 = unknown.
#[derive(Clone, Copy, Debug, Default)]
pub struct Labels {
    pub pressure: u32,
    pub tilt_x: u32,
    pub tilt_y: u32,
}

/// The tablet devices among `devices`: those with a pressure axis of a real range.
pub fn tablet_devices(devices: &[DeviceAxes], labels: Labels) -> Vec<PenDevice> {
    let axis = |d: &DeviceAxes, label: u32| {
        (label != 0)
            .then(|| {
                d.valuators
                    .iter()
                    .find(|v| v.1 == label && v.3 > v.2 && v.2.is_finite() && v.3.is_finite())
                    .map(|v| (v.0, v.2, v.3))
            })
            .flatten()
    };
    devices
        .iter()
        .filter_map(|d| {
            Some(PenDevice {
                id: d.id,
                pressure: axis(d, labels.pressure)?,
                tilt_x: axis(d, labels.tilt_x),
                tilt_y: axis(d, labels.tilt_y),
                eraser: d.name.to_lowercase().contains("eraser"),
            })
        })
        .collect()
}

/// The value of valuator `number` in a raw event: `mask` has a bit per valuator, `values` one
/// entry per set bit, in order.
pub fn valuator(mask: &[u32], values: &[f64], number: u16) -> Option<f64> {
    let n = number as usize;
    let word = *mask.get(n / 32)?;
    if word & (1 << (n % 32)) == 0 {
        return None;
    }
    let before: usize = mask
        .iter()
        .take(n / 32)
        .map(|w| w.count_ones() as usize)
        .sum::<usize>()
        + (word & ((1u32 << (n % 32)) - 1)).count_ones() as usize;
    values.get(before).copied().filter(|v| v.is_finite())
}

/// A tilt axis in degrees: axes of a small range already are degrees (or nearly: the wacom
/// driver says -64..63), larger ranges are scaled to +-60 degrees.
fn tilt_degrees(v: f64, min: f64, max: f64) -> f32 {
    let reach = min.abs().max(max.abs()).max(1e-9);
    let deg = if reach <= 90.0 { v } else { v / reach * 60.0 };
    deg.clamp(-90.0, 90.0) as f32
}

/// One raw report of `dev` read from its valuators.
pub fn read_raw(dev: &PenDevice, mask: &[u32], values: &[f64], time: u32) -> RawPen {
    let (n, lo, hi) = dev.pressure;
    RawPen {
        pressure: valuator(mask, values, n).map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32),
        tilt_x: dev
            .tilt_x
            .and_then(|(n, lo, hi)| valuator(mask, values, n).map(|v| tilt_degrees(v, lo, hi))),
        tilt_y: dev
            .tilt_y
            .and_then(|(n, lo, hi)| valuator(mask, values, n).map(|v| tilt_degrees(v, lo, hi))),
        button: None,
        eraser: dev.eraser,
        time,
    }
}

/// The pen as the raw reports say, between frames.
#[derive(Clone, Debug, Default)]
pub struct PenMerge {
    pub pressure: f32,
    pub tilt: (f32, f32),
    pub tip: bool,
    /// Barrel buttons, the bits of `PenSample::barrel`.
    pub barrel: u8,
    pub eraser: bool,
    pub time: u32,
    pub last: Option<Instant>,
    /// The pen was near at the last frame (to send one "gone" when it stops).
    pub was_near: bool,
}

impl PenMerge {
    pub fn take(&mut self, r: &RawPen, now: Instant) {
        if let Some(p) = r.pressure {
            self.pressure = p;
        }
        if let Some(x) = r.tilt_x {
            self.tilt.0 = x;
        }
        if let Some(y) = r.tilt_y {
            self.tilt.1 = y;
        }
        match r.button {
            Some((1, down)) => self.tip = down,
            // X11 pens: button 2 = the upper barrel button (middle), 3 = the lower one (right).
            Some((3, down)) => set_bit(&mut self.barrel, 1, down),
            Some((2, down)) => set_bit(&mut self.barrel, 2, down),
            _ => {}
        }
        self.eraser = r.eraser;
        self.time = r.time;
        self.last = Some(now);
    }

    /// The pen counts as near: a report came lately, or its tip is still down.
    pub fn near(&self, now: Instant) -> bool {
        self.tip
            || self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < ACTIVE_FOR)
    }

    /// The pen samples of this frame, made from the frame's pointer events (positions in egui
    /// points; `zoom` turns them into the window's logical points, as `tablet::apply_samples`
    /// expects). Returns `None` when the pen is not near: the pointer events then stay as they
    /// are. `last_pos` is where the pointer was (for a press without a move).
    pub fn samples(
        &mut self,
        events: &[egui::Event],
        zoom: f32,
        last_pos: Option<egui::Pos2>,
        now: Instant,
    ) -> Option<Vec<PenSample>> {
        let near = self.near(now);
        if !near && !self.was_near {
            return None;
        }
        let make = |p: egui::Pos2, near: bool| PenSample {
            x: p.x * zoom,
            y: p.y * zoom,
            pressure: if self.tip { self.pressure } else { 0.0 },
            down: near && self.tip,
            near,
            eraser: self.eraser,
            tilt: self.tilt,
            barrel: if near { self.barrel } else { 0 },
            time: self.time,
        };
        let mut out: Vec<PenSample> = events
            .iter()
            .filter_map(|e| match e {
                egui::Event::PointerMoved(p) => Some(make(*p, near)),
                _ => None,
            })
            .collect();
        if out.is_empty()
            && let Some(p) = last_pos
        {
            // No move this frame: one sample where the pen is, for a press, a lift or a pressure
            // change.
            out.push(make(p, near));
        }
        self.was_near = near;
        Some(out)
    }
}

fn set_bit(bits: &mut u8, bit: u8, on: bool) {
    if on {
        *bits |= bit;
    } else {
        *bits &= !bit;
    }
}

/// The X11 pen channel and a status line (for the Input Monitor).
pub struct X11Pen {
    pub rx: Receiver<RawPen>,
    pub status: Arc<Mutex<String>>,
}

impl X11Pen {
    pub fn status(&self) -> String {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "unknown".into())
    }
}

/// Starts listening on the X display `display` (`None` = `$DISPLAY`). Never fails: a status
/// line says what was found. `wake` is called when reports arrive.
pub fn start(display: Option<String>, wake: impl Fn() + Send + 'static) -> X11Pen {
    let (tx, rx) = channel();
    let status = Arc::new(Mutex::new("starting".to_string()));
    let st = status.clone();
    let set = move |s: &str| {
        if let Ok(mut g) = st.lock() {
            *g = s.to_string();
        }
    };
    let spawned = std::thread::Builder::new()
        .name("pen-input-x11".into())
        .spawn(move || {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listen(display.as_deref(), &tx, &wake, &set)
            }));
            match run {
                Ok(Err(e)) => set(&e),
                Err(_) => set("pen input stopped after an error; the pen works as a mouse"),
                Ok(Ok(())) => {}
            }
        });
    if spawned.is_err()
        && let Ok(mut g) = status.lock()
    {
        *g = "could not start the pen thread".into();
    }
    X11Pen { rx, status }
}

fn fp(v: x11rb::protocol::xinput::Fp3232) -> f64 {
    v.integral as f64 + v.frac as f64 / 4_294_967_296.0
}

/// The body of the X11 pen thread.
fn listen(
    display: Option<&str>,
    tx: &Sender<RawPen>,
    wake: &dyn Fn(),
    set: &dyn Fn(&str),
) -> Result<(), String> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xinput::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::ConnectionExt as _;

    let (conn, screen) = x11rb::rust_connection::RustConnection::connect(display)
        .map_err(|e| format!("could not reach the X server ({e})"))?;
    let failed = |e: &dyn std::fmt::Display| format!("the X server refused ({e})");
    let version = conn
        .xinput_xi_query_version(2, 2)
        .map_err(|e| failed(&e))?
        .reply()
        .map_err(|_| "the X server has no XInput 2".to_string())?;
    if (version.major_version, version.minor_version) < (2, 1) {
        return Err("the X server's XInput is older than 2.1 (no raw events)".into());
    }
    let atom = |name: &[u8]| -> u32 {
        conn.intern_atom(true, name)
            .ok()
            .and_then(|c| c.reply().ok())
            .map_or(0, |r| r.atom)
    };
    let labels = Labels {
        pressure: atom(b"Abs Pressure"),
        tilt_x: atom(b"Abs Tilt X"),
        tilt_y: atom(b"Abs Tilt Y"),
    };
    let query = |conn: &x11rb::rust_connection::RustConnection| -> Vec<PenDevice> {
        let Ok(reply) = conn
            .xinput_xi_query_device(xinput::Device::ALL)
            .map_err(|_| ())
            .and_then(|c| c.reply().map_err(|_| ()))
        else {
            return Vec::new();
        };
        let devices: Vec<DeviceAxes> = reply
            .infos
            .iter()
            .map(|d| DeviceAxes {
                id: d.deviceid,
                name: String::from_utf8_lossy(&d.name).chars().take(200).collect(),
                valuators: d
                    .classes
                    .iter()
                    .filter_map(|c| match &c.data {
                        xinput::DeviceClassData::Valuator(v) => {
                            Some((v.number, v.label, fp(v.min), fp(v.max)))
                        }
                        _ => None,
                    })
                    .collect(),
            })
            .collect();
        tablet_devices(&devices, labels)
    };
    let mut pens = query(&conn);
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|s| s.root)
        .ok_or("the X server has no screen")?;
    let mask = xinput::XIEventMask::RAW_MOTION
        | xinput::XIEventMask::RAW_BUTTON_PRESS
        | xinput::XIEventMask::RAW_BUTTON_RELEASE
        | xinput::XIEventMask::HIERARCHY;
    conn.xinput_xi_select_events(
        root,
        &[xinput::EventMask {
            deviceid: 0,
            mask: vec![mask],
        }],
    )
    .map_err(|e| failed(&e))?;
    conn.flush().map_err(|e| failed(&e))?;
    let say = |pens: &[PenDevice]| {
        set(&if pens.is_empty() {
            "X11: no tablet pen found (no device has a pressure axis)".to_string()
        } else {
            format!("X11 XInput 2: {} pen device(s) found", pens.len())
        })
    };
    say(&pens);
    loop {
        let event = conn
            .wait_for_event()
            .map_err(|e| format!("the X connection closed ({e})"))?;
        let (raw, button) = match &event {
            Event::XinputRawMotion(e) => (e, None),
            Event::XinputRawButtonPress(e) => (e, Some(true)),
            Event::XinputRawButtonRelease(e) => (e, Some(false)),
            Event::XinputHierarchy(_) => {
                pens = query(&conn);
                say(&pens);
                continue;
            }
            _ => continue,
        };
        let Some(dev) = pens.iter().find(|p| p.id == raw.deviceid) else {
            continue;
        };
        let values: Vec<f64> = raw.axisvalues.iter().map(|v| fp(*v)).collect();
        let mut r = read_raw(dev, &raw.valuator_mask, &values, raw.time);
        r.button = button.map(|down| (raw.detail, down));
        if tx.send(r).is_err() {
            return Ok(());
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABELS: Labels = Labels {
        pressure: 100,
        tilt_x: 101,
        tilt_y: 102,
    };

    fn wacom() -> DeviceAxes {
        DeviceAxes {
            id: 11,
            name: "Wacom Intuos Pro M Pen stylus".into(),
            valuators: vec![
                (0, 7, 0.0, 44800.0),
                (1, 8, 0.0, 29600.0),
                (2, 100, 0.0, 65535.0),
                (3, 101, -64.0, 63.0),
                (4, 102, -64.0, 63.0),
            ],
        }
    }

    #[test]
    fn only_devices_with_a_pressure_axis_are_pens() {
        let mouse = DeviceAxes {
            id: 9,
            name: "Logitech mouse".into(),
            valuators: vec![(0, 7, 0.0, 1.0), (1, 8, 0.0, 1.0)],
        };
        let eraser = DeviceAxes {
            id: 12,
            name: "Wacom Intuos Pro M Pen eraser".into(),
            valuators: vec![(2, 100, 0.0, 2047.0)],
        };
        let broken = DeviceAxes {
            id: 13,
            name: "odd".into(),
            valuators: vec![(2, 100, 5.0, 5.0), (3, 100, f64::NAN, 9.0)],
        };
        let pens = tablet_devices(&[mouse, wacom(), eraser, broken], LABELS);
        assert_eq!(pens.len(), 2, "{pens:?}");
        assert_eq!(pens[0].pressure, (2, 0.0, 65535.0));
        assert_eq!(pens[0].tilt_x, Some((3, -64.0, 63.0)));
        assert!(!pens[0].eraser && pens[1].eraser && pens[1].tilt_x.is_none());
        assert!(tablet_devices(&[wacom()], Labels::default()).is_empty());
    }

    #[test]
    fn valuators_are_found_by_their_bit_in_the_mask() {
        // Valuators 0, 2 and 33 are in the event.
        let mask = [0b101, 0b10];
        let values = [10.0, 20.0, 30.0];
        assert_eq!(valuator(&mask, &values, 0), Some(10.0));
        assert_eq!(valuator(&mask, &values, 1), None);
        assert_eq!(valuator(&mask, &values, 2), Some(20.0));
        assert_eq!(valuator(&mask, &values, 33), Some(30.0));
        assert_eq!(valuator(&mask, &values, 64), None, "beyond the mask");
        assert_eq!(valuator(&[0b1], &[], 0), None, "a short value list");
        assert_eq!(valuator(&[0b1], &[f64::NAN], 0), None);
    }

    #[test]
    fn raw_reports_give_pressure_and_tilt() {
        let dev = &tablet_devices(&[wacom()], LABELS)[0];
        // Pressure and tilt x only.
        let r = read_raw(dev, &[0b1100], &[32767.5, 32.0], 5);
        assert!((r.pressure.unwrap() - 0.5).abs() < 1e-4);
        assert_eq!(r.tilt_x, Some(32.0));
        assert_eq!(r.tilt_y, None);
        let wide = PenDevice {
            tilt_x: Some((3, -9000.0, 9000.0)),
            ..dev.clone()
        };
        let r = read_raw(&wide, &[0b1000], &[4500.0], 0);
        assert_eq!(
            r.tilt_x,
            Some(30.0),
            "wide ranges are scaled to +-60 degrees"
        );
        assert_eq!(r.pressure, None);
    }

    #[test]
    fn a_merged_pen_turns_the_frames_pointer_moves_into_samples() {
        let t0 = Instant::now();
        let mut m = PenMerge::default();
        let moved = [egui::Event::PointerMoved(egui::pos2(10.0, 20.0))];
        assert!(m.samples(&moved, 1.5, None, t0).is_none(), "no pen yet");
        let report = |pressure, button| RawPen {
            pressure: Some(pressure),
            tilt_x: Some(10.0),
            tilt_y: None,
            button,
            eraser: false,
            time: 7,
        };
        m.take(&report(0.0, None), t0);
        let s = m.samples(&moved, 1.5, None, t0).expect("hovering");
        assert_eq!(s.len(), 1);
        assert_eq!(
            (s[0].x, s[0].y, s[0].near, s[0].down),
            (15.0, 30.0, true, false)
        );
        m.take(&report(0.7, Some((1, true))), t0);
        let s = m.samples(&[], 1.5, Some(egui::pos2(1.0, 1.0)), t0).unwrap();
        assert!(s[0].down && (s[0].pressure - 0.7).abs() < 1e-6 && s[0].tilt.0 == 10.0);
        // A held tip stays near however long nothing comes.
        let later = t0 + Duration::from_secs(5);
        assert!(m.near(later));
        m.take(&report(0.0, Some((1, false))), later);
        m.take(&report(0.0, Some((3, true))), later);
        assert_eq!(m.barrel, 1, "the lower barrel button is the right one");
        // Gone: one last sample says so, then the pointer events are left alone.
        let gone = later + ACTIVE_FOR * 2;
        let s = m.samples(&moved, 1.0, None, gone).unwrap();
        assert!(!s[0].near && !s[0].down && s[0].barrel == 0);
        assert!(m.samples(&moved, 1.0, None, gone).is_none());
    }

    #[test]
    fn no_x_server_is_a_status_line_not_a_crash() {
        let pen = start(Some("unix:/nonexistent-nvp-test-display".into()), || {});
        let deadline = Instant::now() + Duration::from_secs(10);
        while pen.status() == "starting" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            pen.status().starts_with("could not reach the X server"),
            "{}",
            pen.status()
        );
    }
}
