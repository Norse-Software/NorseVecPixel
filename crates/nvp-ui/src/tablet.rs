//! Graphics tablet (pen) input on Wayland.
//!
//! winit 0.30 does not know the Wayland tablet protocol, so a pen arrives as a plain mouse (or
//! not at all) and without pressure. This module opens its own event queue on the SAME Wayland
//! connection the window uses, binds `zwp_tablet_manager_v2` and turns the pen's events into
//! `PenSample`s: position, pressure, tilt, eraser end and barrel buttons. The app feeds them
//! to egui as pointer events and keeps the pressure for the brush (see `Ui::pen`).
//!
//! The thread only exists while a Wayland window is used; on X11 or without a tablet protocol
//! `start` returns a handle whose status says why nothing is reported.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use wayland_client::protocol::{wl_output, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2},
    zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
    zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
    zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
    zwp_tablet_v2::ZwpTabletV2,
};

/// What the pen did, once per hardware frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenSample {
    /// Position in the window's logical points (the window surface's own coordinates).
    pub x: f32,
    pub y: f32,
    /// 0..=1; 0 while the pen is only hovering.
    pub pressure: f32,
    /// The tip touches the tablet.
    pub down: bool,
    /// The pen is near enough to be tracked (hovering or touching).
    pub near: bool,
    /// The eraser end of the pen.
    pub eraser: bool,
    /// Tilt in degrees (x, y), 0 when the pen does not report it.
    pub tilt: (f32, f32),
    /// Barrel buttons currently held: bit 0 = the lower one, bit 1 = the upper one.
    pub barrel: u8,
    /// The tablet's own clock at this frame, in milliseconds (0 when unknown).
    pub time: u32,
}

/// The pen channel and a line saying what the connection found (for the Input Monitor).
pub struct Tablet {
    pub rx: Receiver<PenSample>,
    pub status: Arc<Mutex<String>>,
    /// The screens the compositor announces (`wl_output`), for the pen mapping hint.
    pub outputs: Arc<Mutex<Vec<crate::penmap::Output>>>,
}

impl Tablet {
    pub fn outputs(&self) -> Vec<crate::penmap::Output> {
        self.outputs.lock().map(|o| o.clone()).unwrap_or_default()
    }

    pub fn status(&self) -> String {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "unknown".into())
    }
}

/// Starts listening on the Wayland display behind the window. `display` is the `wl_display*`
/// the window uses. `wake` is called when samples are waiting (to repaint).
#[allow(unsafe_code)]
pub fn start(display: *mut std::ffi::c_void, wake: impl Fn() + Send + 'static) -> Tablet {
    let (tx, rx) = channel();
    let status = Arc::new(Mutex::new("starting".to_string()));
    let st = status.clone();
    let set = move |s: &str| {
        if let Ok(mut g) = st.lock() {
            *g = s.to_string();
        }
    };
    // SAFETY: `display` is the live `wl_display` of the window's own connection, which stays
    // open for as long as the window (and so the program) lives; wayland-client creates its
    // own queue on it and does not take ownership of the display.
    let backend = unsafe { wayland_backend::client::Backend::from_foreign_display(display.cast()) };
    let conn = Connection::from_backend(backend);
    let mut queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let outputs = Arc::new(Mutex::new(Vec::new()));
    let mut state = State {
        outputs: HashMap::new(),
        shared_outputs: outputs.clone(),
        seats: Vec::new(),
        manager: None,
        tablet_seats: Vec::new(),
        tools: HashMap::new(),
        tx,
        wake: Box::new(wake),
    };
    std::thread::Builder::new()
        .name("pen-input".into())
        .spawn(move || {
            if queue.roundtrip(&mut state).is_err() {
                set("the Wayland connection failed");
                return;
            }
            let Some(manager) = state.manager.clone() else {
                set("the compositor has no tablet protocol (zwp_tablet_manager_v2)");
                return;
            };
            if state.seats.is_empty() {
                set("no seat found");
                return;
            }
            for seat in &state.seats {
                let ts = manager.get_tablet_seat(seat, &qh, ());
                state.tablet_seats.push(ts);
            }
            set("listening (no pen seen yet)");
            if queue.roundtrip(&mut state).is_err() {
                set("the Wayland connection failed");
                return;
            }
            loop {
                if queue.blocking_dispatch(&mut state).is_err() {
                    set("the Wayland connection closed");
                    return;
                }
                if !state.tools.is_empty() {
                    set("pen protocol active (a pen has been seen)");
                }
            }
        })
        .ok();
    Tablet {
        rx,
        status,
        outputs,
    }
}

struct ToolState {
    eraser: bool,
    near: bool,
    down: bool,
    x: f32,
    y: f32,
    pressure: f32,
    tilt: (f32, f32),
    barrel: u8,
    changed: bool,
}

/// What a `wl_output` said so far (logical size worked out on `done`).
#[derive(Default)]
struct OutState {
    name: String,
    x: i32,
    y: i32,
    mode: (i32, i32),
    scale: i32,
    turned: bool,
}

struct State {
    /// The screens by their registry name, and the list the UI reads.
    outputs: HashMap<u32, (wl_output::WlOutput, OutState)>,
    shared_outputs: Arc<Mutex<Vec<crate::penmap::Output>>>,
    seats: Vec<wl_seat::WlSeat>,
    manager: Option<ZwpTabletManagerV2>,
    tablet_seats: Vec<ZwpTabletSeatV2>,
    tools: HashMap<u32, ToolState>,
    tx: Sender<PenSample>,
    wake: Box<dyn Fn() + Send>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" => state.seats.push(registry.bind::<wl_seat::WlSeat, _, _>(
                    name,
                    version.min(5),
                    qh,
                    (),
                )),
                "wl_output" => {
                    let o =
                        registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, name);
                    state.outputs.insert(name, (o, OutState::default()));
                }
                "zwp_tablet_manager_v2" => {
                    state.manager =
                        Some(registry.bind::<ZwpTabletManagerV2, _, _>(name, 1, qh, ()));
                }
                _ => {}
            }
        } else if let wl_registry::Event::GlobalRemove { name } = event
            && let Some((o, _)) = state.outputs.remove(&name)
        {
            if o.version() >= 3 {
                o.release();
            }
            state.publish_outputs();
        }
    }
}

impl State {
    fn publish_outputs(&self) {
        let mut list: Vec<crate::penmap::Output> = self
            .outputs
            .values()
            .map(|(_, s)| {
                let scale = s.scale.max(1);
                let (w, h) = if s.turned {
                    (s.mode.1, s.mode.0)
                } else {
                    s.mode
                };
                crate::penmap::Output {
                    name: s.name.clone(),
                    x: s.x,
                    y: s.y,
                    width: w / scale,
                    height: h / scale,
                }
            })
            .collect();
        list.sort_by_key(|o| (o.x, o.y));
        if let Ok(mut g) = self.shared_outputs.lock() {
            *g = list;
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        key: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, s)) = state.outputs.get_mut(key) else {
            return;
        };
        use wl_output::Event as E;
        match event {
            E::Geometry {
                x, y, transform, ..
            } => {
                s.x = x;
                s.y = y;
                s.turned = matches!(
                    transform,
                    WEnum::Value(
                        wl_output::Transform::_90
                            | wl_output::Transform::_270
                            | wl_output::Transform::Flipped90
                            | wl_output::Transform::Flipped270
                    )
                );
            }
            E::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let current = match flags {
                    WEnum::Value(f) => f.contains(wl_output::Mode::Current),
                    WEnum::Unknown(_) => true,
                };
                if current {
                    s.mode = (width, height);
                }
            }
            E::Scale { factor } => s.scale = factor,
            E::Name { name } => s.name = name.chars().take(64).collect(),
            E::Done => state.publish_outputs(),
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore_events!(
    wl_seat::WlSeat,
    ZwpTabletManagerV2,
    ZwpTabletV2,
    ZwpTabletPadRingV2,
    ZwpTabletPadStripV2
);

impl Dispatch<ZwpTabletSeatV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletSeatV2,
        _: zwp_tablet_seat_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadV2,
        _: zwp_tablet_pad_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadGroupV2,
        _: zwp_tablet_pad_group_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}

/// BTN_STYLUS and BTN_STYLUS2 of the Linux input event codes.
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;

impl Dispatch<ZwpTabletToolV2, ()> for State {
    fn event(
        state: &mut Self,
        tool: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_tool_v2::Event as E;
        let key = tool.id().protocol_id();
        let t = state.tools.entry(key).or_insert(ToolState {
            eraser: false,
            near: false,
            down: false,
            x: 0.0,
            y: 0.0,
            pressure: 0.0,
            tilt: (0.0, 0.0),
            barrel: 0,
            changed: false,
        });
        match event {
            E::Type { tool_type } => {
                t.eraser = matches!(tool_type, WEnum::Value(zwp_tablet_tool_v2::Type::Eraser));
            }
            E::ProximityIn { .. } => {
                t.near = true;
                t.changed = true;
            }
            E::ProximityOut => {
                t.near = false;
                t.down = false;
                t.pressure = 0.0;
                t.changed = true;
            }
            E::Down { .. } => {
                t.down = true;
                t.changed = true;
            }
            E::Up => {
                t.down = false;
                t.pressure = 0.0;
                t.changed = true;
            }
            E::Motion { x, y } => {
                t.x = x as f32;
                t.y = y as f32;
                t.changed = true;
            }
            E::Pressure { pressure } => {
                t.pressure = (pressure as f32 / 65535.0).clamp(0.0, 1.0);
                t.changed = true;
            }
            E::Tilt { tilt_x, tilt_y } => {
                t.tilt = (tilt_x as f32, tilt_y as f32);
                t.changed = true;
            }
            E::Button {
                button, state: s, ..
            } => {
                let bit = match button {
                    BTN_STYLUS => 1,
                    BTN_STYLUS2 => 2,
                    _ => 0,
                };
                if matches!(s, WEnum::Value(zwp_tablet_tool_v2::ButtonState::Pressed)) {
                    t.barrel |= bit;
                } else {
                    t.barrel &= !bit;
                }
                t.changed = true;
            }
            E::Removed => {
                t.near = false;
                t.down = false;
                t.changed = true;
            }
            E::Frame { time } if t.changed => {
                t.changed = false;
                let sample = PenSample {
                    x: t.x,
                    y: t.y,
                    pressure: t.pressure,
                    down: t.down,
                    near: t.near,
                    eraser: t.eraser,
                    tilt: t.tilt,
                    barrel: t.barrel,
                    time,
                };
                if state.tx.send(sample).is_ok() {
                    (state.wake)();
                }
            }
            _ => {}
        }
    }
}

/// One pen position as the canvas wants it: egui points and pressure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenPoint {
    pub pos: egui::Pos2,
    pub pressure: f32,
    pub down: bool,
    /// Tilt in degrees (x, y); (0, 0) for a mouse or a pen that does not report it.
    pub tilt: (f32, f32),
}

/// What the pen is doing now, kept in `Ui` for the tools.
#[derive(Clone, Debug, Default)]
pub struct PenState {
    /// The pen is near the tablet (hovering or touching), so the system pointer is ignored.
    pub near: bool,
    pub down: bool,
    pub eraser: bool,
    pub pressure: f32,
    pub tilt: (f32, f32),
    pub barrel: u8,
    /// Every position reported since the last frame (a pen reports far more than one per frame).
    pub trail: Vec<PenPoint>,
    /// How many samples have arrived in all, and the last one (for the Input Monitor).
    pub samples: u64,
    pub last: Option<PenSample>,
}

/// Takes the pen samples that arrived since the last frame into `pen` and returns the pointer
/// events egui gets for them (positions in egui points: logical points / `zoom`). The trail the
/// tools paint from holds every position, smoothed by `filter` while the tip is down; the
/// pointer events stay unsmoothed (clicks and drags of other tools land where the pen is).
pub fn apply_samples(
    pen: &mut PenState,
    filter: &mut crate::pensmooth::PenFilter,
    samples: &[PenSample],
    zoom: f32,
    mods: egui::Modifiers,
) -> Vec<egui::Event> {
    pen.trail.clear();
    let zoom = if zoom.is_finite() && zoom > 0.01 {
        zoom
    } else {
        1.0
    };
    let mut events = Vec::new();
    for s in samples {
        let pos = egui::pos2(s.x / zoom, s.y / zoom);
        let (was_down, was_near, was_barrel) = (pen.down, pen.near, pen.barrel);
        pen.samples += 1;
        pen.last = Some(*s);
        pen.near = s.near;
        pen.down = s.down;
        pen.eraser = s.eraser;
        pen.pressure = s.pressure;
        pen.tilt = s.tilt;
        pen.barrel = s.barrel;
        if s.near {
            events.push(egui::Event::PointerMoved(pos));
            let point = PenPoint {
                pos,
                pressure: s.pressure,
                down: s.down,
                tilt: s.tilt,
            };
            pen.trail.extend(filter.sample(point, s.time));
        } else {
            // Gone without a lift first: the stroke ends where the pen was.
            pen.trail.extend(filter.finish());
            if was_near {
                events.push(egui::Event::PointerGone);
            }
        }
        let button = |button, pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: mods,
        };
        if s.down != was_down {
            events.push(button(egui::PointerButton::Primary, s.down));
        }
        // The barrel buttons: lower = right click, upper = middle (drags the canvas).
        for (bit, b) in [
            (1u8, egui::PointerButton::Secondary),
            (2, egui::PointerButton::Middle),
        ] {
            let (now, before) = (s.barrel & bit != 0, was_barrel & bit != 0);
            if now != before {
                events.push(button(b, now));
            }
        }
    }
    events
}

/// Turns a dab to follow the way the pen leans: the long side of the dab points the way the pen
/// tilts and the dab gets flatter the more it leans (like the side of a pencil lead). No tilt
/// leaves the brush as it is.
pub fn tilt_brush(brush: &nvp_raster::Brush, tilt: (f32, f32), on: bool) -> nvp_raster::Brush {
    let lean = tilt.0.hypot(tilt.1).clamp(0.0, 60.0);
    if !on || lean < 3.0 {
        return *brush;
    }
    let mut b = *brush;
    b.angle = tilt.1.atan2(tilt.0).to_degrees();
    b.roundness = (brush.roundness * (1.0 - 0.65 * lean / 60.0)).clamp(0.05, 1.0);
    b
}

/// The brush for a dab laid down with `pressure` (0..=1): size and flow follow it as asked.
pub fn pressure_brush(
    brush: &nvp_raster::Brush,
    pressure: f32,
    size: bool,
    flow: bool,
    curve: f32,
) -> nvp_raster::Brush {
    let p = pressure.clamp(0.0, 1.0).powf(curve.clamp(0.3, 3.0));
    let mut b = *brush;
    if size {
        b.radius = (brush.radius * (0.1 + 0.9 * p)).max(0.5);
    }
    if flow {
        b.flow = (brush.flow * (0.15 + 0.85 * p)).clamp(0.0, 1.0);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilt_flattens_and_turns_the_dab_and_can_be_off() {
        let b = nvp_raster::Brush::default();
        assert_eq!(tilt_brush(&b, (0.0, 0.0), true).roundness, b.roundness);
        assert_eq!(tilt_brush(&b, (40.0, 0.0), false).roundness, b.roundness);
        let t = tilt_brush(&b, (0.0, 45.0), true);
        assert!(
            (t.angle - 90.0).abs() < 1e-3,
            "leaning towards the user turns it 90 degrees"
        );
        assert!(t.roundness < 0.7 && t.roundness >= 0.05);
        let more = tilt_brush(&b, (0.0, 60.0), true);
        assert!(more.roundness < t.roundness);
    }

    #[test]
    fn pressure_scales_size_and_flow_and_can_be_switched_off() {
        let b = nvp_raster::Brush::default();
        let light = pressure_brush(&b, 0.1, true, true, 1.0);
        let hard = pressure_brush(&b, 1.0, true, true, 1.0);
        assert!(light.radius < hard.radius && light.flow < hard.flow);
        assert_eq!(hard.radius, b.radius, "full pressure is the brush as set");
        let off = pressure_brush(&b, 0.1, false, false, 1.0);
        assert_eq!((off.radius, off.flow), (b.radius, b.flow));
        let soft = pressure_brush(&b, 0.5, true, false, 0.5);
        let firm = pressure_brush(&b, 0.5, true, false, 2.0);
        assert!(
            soft.radius > firm.radius,
            "a curve below 1 gives more at light touch"
        );
    }
}
