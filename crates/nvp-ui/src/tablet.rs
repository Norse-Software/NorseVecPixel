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

use wayland_client::backend::protocol::{Argument, Message};
use wayland_client::backend::{Backend, ObjectData, ObjectId};
use wayland_client::protocol::{wl_output, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_pad_dial_v2::{self, ZwpTabletPadDialV2},
    zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2},
    zwp_tablet_pad_ring_v2::{self, ZwpTabletPadRingV2},
    zwp_tablet_pad_strip_v2::{self, ZwpTabletPadStripV2},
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

/// What a tablet's pad (the buttons, rings, strips and dials on the tablet itself) did. Rings
/// and strips report where the finger is; `None` means the finger was lifted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadEvent {
    /// Pad button `button` (counted from 0 by the compositor) went down or up.
    Button { button: u32, pressed: bool },
    /// The finger on ring `index` is at `angle` degrees (0..360, clockwise from the top).
    Ring { index: usize, angle: Option<f32> },
    /// The finger on strip `index` is at `position` (0..=1 along the strip).
    Strip { index: usize, position: Option<f32> },
    /// Dial `index` turned by `steps` notches (positive = clockwise).
    Dial { index: usize, steps: f32 },
}

/// The pen channel and a line saying what the connection found (for the Input Monitor).
pub struct Tablet {
    pub rx: Receiver<PenSample>,
    /// What the tablet's pad does (buttons, rings, strips, dials).
    pub pad_rx: Receiver<PadEvent>,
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
    // SAFETY: `display` is the live `wl_display` of the window's own connection, which stays
    // open for as long as the window (and so the program) lives; wayland-client creates its
    // own queue on it and does not take ownership of the display.
    let backend = unsafe { wayland_backend::client::Backend::from_foreign_display(display.cast()) };
    listen(backend, wake).0
}

/// Opens the event queue on `backend` and starts the `pen-input` thread. The thread can never
/// take the program down: a panic in it ends only the thread, the status line says so and the
/// pen keeps working as a plain mouse. (A panic inside libwayland's C callback cannot be caught
/// anywhere and aborts the process; the only code of ours that runs there is
/// `event_created_child`, which never panics: see `created_children!`.)
fn listen(
    backend: wayland_backend::client::Backend,
    wake: impl Fn() + Send + 'static,
) -> (Tablet, Option<std::thread::JoinHandle<()>>) {
    let (tx, rx) = channel();
    let (pad_tx, pad_rx) = channel();
    let status = Arc::new(Mutex::new("starting".to_string()));
    let st = status.clone();
    let set = move |s: &str| {
        if let Ok(mut g) = st.lock() {
            *g = s.to_string();
        }
    };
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
        pads: HashMap::new(),
        tx,
        pad_tx,
        wake: Box::new(wake),
    };
    let handle = std::thread::Builder::new()
        .name("pen-input".into())
        .spawn(move || {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listen_loop(&mut queue, &mut state, &qh, &set)
            }));
            if let Err(payload) = run {
                let text = stopped_text(payload.as_ref());
                eprintln!("norsevecpixel: {text}");
                set(&text);
                // Ask the compositor to stop sending tablet events nobody reads any more.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    for ts in state.tablet_seats.drain(..) {
                        ts.destroy();
                    }
                    if let Some(m) = state.manager.take() {
                        m.destroy();
                    }
                    let _ = conn.flush();
                }));
            }
        })
        .ok();
    let tablet = Tablet {
        rx,
        pad_rx,
        status,
        outputs,
    };
    (tablet, handle)
}

/// The status line for a pen thread stopped by a panic.
fn stopped_text(payload: &(dyn std::any::Any + Send)) -> String {
    let why = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown error".into());
    let why: String = why.chars().take(200).collect();
    format!("pen input stopped after an error ({why}); the pen works as a mouse")
}

/// The body of the `pen-input` thread: binds the tablet seats and dispatches until the
/// connection ends.
fn listen_loop(
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    qh: &QueueHandle<State>,
    set: &dyn Fn(&str),
) {
    if queue.roundtrip(state).is_err() {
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
        let ts = manager.get_tablet_seat(seat, qh, ());
        state.tablet_seats.push(ts);
    }
    set("listening (no pen seen yet)");
    if queue.roundtrip(state).is_err() {
        set("the Wayland connection failed");
        return;
    }
    loop {
        if queue.blocking_dispatch(state).is_err() {
            set("the Wayland connection closed");
            return;
        }
        if !state.tools.is_empty() {
            set("pen protocol active (a pen has been seen)");
        }
    }
}

/// Object data for an object some event created that this module has no entry for (a newer
/// protocol version, a compositor bug). wayland-client's default for that case panics INSIDE
/// libwayland's C callback, which cannot unwind, so the whole program aborts; this one ignores
/// the object and everything it sends, including objects its own events create.
struct Sink;

impl ObjectData for Sink {
    fn event(
        self: Arc<Self>,
        _: &Backend,
        msg: Message<ObjectId, std::os::fd::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        msg.args
            .iter()
            .any(|a| matches!(a, Argument::NewId(_)))
            .then(|| Arc::new(Sink) as Arc<dyn ObjectData>)
    }

    fn destroyed(&self, _: ObjectId) {}
}

/// The object data for a child made by an event this module has no entry for.
fn unknown_child(opcode: u16, interface: &str) -> Arc<dyn ObjectData> {
    static TOLD: std::sync::Once = std::sync::Once::new();
    TOLD.call_once(|| {
        eprintln!(
            "norsevecpixel: pen input ignores an object made by event {opcode} of {interface}"
        );
    });
    Arc::new(Sink)
}

/// `Dispatch::event_created_child` for `$iface`: the listed opcodes get their child type, every
/// other opcode a `Sink`, never wayland-client's panicking default. Use it in EVERY `Dispatch`
/// impl of this module, also for interfaces whose events make no objects today.
macro_rules! created_children {
    ($iface:ty, [$($opcode:pat => $child:ty),* $(,)?]) => {
        fn event_created_child(opcode: u16, _qh: &QueueHandle<State>) -> Arc<dyn ObjectData> {
            match opcode {
                $($opcode => _qh.make_data::<$child, _>(()),)*
                _ => unknown_child(opcode, <$iface as Proxy>::interface().name),
            }
        }
    };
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
    /// Rings, strips and dials by their protocol id: their number (in order of appearance per
    /// kind) and what they said since their last frame.
    pads: HashMap<u32, PadPart>,
    tx: Sender<PenSample>,
    pad_tx: Sender<PadEvent>,
    wake: Box<dyn Fn() + Send>,
}

/// One ring, strip or dial of a pad, between its frames.
struct PadPart {
    kind: PartKind,
    index: usize,
    /// The last angle (ring, degrees) or position (strip, 0..=1) since the frame.
    value: Option<f32>,
    /// The finger was lifted (`stop`).
    stopped: bool,
    /// Dial notches since the frame.
    steps: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum PartKind {
    Ring,
    Strip,
    Dial,
}

impl State {
    /// The state of pad part `id`, numbered within its kind in order of first appearance (at
    /// most 64 parts are tracked; more are a broken compositor and share the last slot).
    fn part(&mut self, id: u32, kind: PartKind) -> &mut PadPart {
        if !self.pads.contains_key(&id) && self.pads.len() < 64 {
            let index = self.pads.values().filter(|p| p.kind == kind).count();
            self.pads.insert(
                id,
                PadPart {
                    kind,
                    index,
                    value: None,
                    stopped: false,
                    steps: 0.0,
                },
            );
        }
        self.pads.entry(id).or_insert(PadPart {
            kind,
            index: 63,
            value: None,
            stopped: false,
            steps: 0.0,
        })
    }

    fn send_pad(&self, events: impl IntoIterator<Item = PadEvent>) {
        let mut sent = false;
        for e in events {
            sent |= self.pad_tx.send(e).is_ok();
        }
        if sent {
            (self.wake)();
        }
    }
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

    created_children!(wl_registry::WlRegistry, []);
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

    created_children!(wl_output::WlOutput, []);
}

/// Interfaces whose events are not used. Their events make no objects at the versions bound
/// here; `created_children!` still gives an unknown one a `Sink` instead of a panic.
macro_rules! ignore_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}

            created_children!($t, []);
        }
    )*};
}

ignore_events!(wl_seat::WlSeat, ZwpTabletManagerV2, ZwpTabletV2);

/// Interfaces whose events make objects (the only ones in tablet-v2): the seat makes tablets,
/// tools and pads, a pad makes its groups, a group its rings, strips and (version 2) dials.
/// Every one of those events needs its child here, else wayland-client panics inside the C
/// callback and the process aborts (seen in a sibling program with a pad connected).
macro_rules! parent_ignoring_events {
    ($t:ty, [$($opcode:pat => $child:ty),* $(,)?]) => {
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}

            created_children!($t, [$($opcode => $child),*]);
        }
    };
}

parent_ignoring_events!(ZwpTabletSeatV2, [
    zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => ZwpTabletV2,
    zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => ZwpTabletToolV2,
    zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => ZwpTabletPadV2,
]);

impl Dispatch<ZwpTabletPadV2, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwpTabletPadV2,
        event: zwp_tablet_pad_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_pad_v2::Event::Button {
            button, state: s, ..
        } = event
        {
            let pressed = matches!(s, WEnum::Value(zwp_tablet_pad_v2::ButtonState::Pressed));
            state.send_pad([PadEvent::Button { button, pressed }]);
        }
    }

    created_children!(ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => ZwpTabletPadGroupV2,
    ]);
}

impl Dispatch<ZwpTabletPadRingV2, ()> for State {
    fn event(
        state: &mut Self,
        ring: &ZwpTabletPadRingV2,
        event: zwp_tablet_pad_ring_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_pad_ring_v2::Event as E;
        let p = state.part(ring.id().protocol_id(), PartKind::Ring);
        let out = match event {
            E::Angle { degrees } => {
                let a = (degrees as f32).rem_euclid(360.0);
                p.value = a.is_finite().then_some(a);
                Vec::new()
            }
            E::Stop => {
                p.stopped = true;
                Vec::new()
            }
            E::Frame { .. } => frame_of(p, |index, angle| PadEvent::Ring { index, angle }),
            _ => Vec::new(),
        };
        state.send_pad(out);
    }

    created_children!(ZwpTabletPadRingV2, []);
}

impl Dispatch<ZwpTabletPadStripV2, ()> for State {
    fn event(
        state: &mut Self,
        strip: &ZwpTabletPadStripV2,
        event: zwp_tablet_pad_strip_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_pad_strip_v2::Event as E;
        let p = state.part(strip.id().protocol_id(), PartKind::Strip);
        let out = match event {
            E::Position { position } => {
                p.value = Some((position as f32 / 65535.0).clamp(0.0, 1.0));
                Vec::new()
            }
            E::Stop => {
                p.stopped = true;
                Vec::new()
            }
            E::Frame { .. } => frame_of(p, |index, position| PadEvent::Strip { index, position }),
            _ => Vec::new(),
        };
        state.send_pad(out);
    }

    created_children!(ZwpTabletPadStripV2, []);
}

impl Dispatch<ZwpTabletPadDialV2, ()> for State {
    fn event(
        state: &mut Self,
        dial: &ZwpTabletPadDialV2,
        event: zwp_tablet_pad_dial_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_pad_dial_v2::Event as E;
        let p = state.part(dial.id().protocol_id(), PartKind::Dial);
        let out = match event {
            E::Delta { value120 } => {
                p.steps += value120 as f32 / 120.0;
                None
            }
            E::Frame { .. } => {
                let steps = std::mem::take(&mut p.steps);
                (steps != 0.0).then_some(PadEvent::Dial {
                    index: p.index,
                    steps,
                })
            }
            _ => None,
        };
        state.send_pad(out);
    }

    created_children!(ZwpTabletPadDialV2, []);
}

/// The events of a ring's or strip's frame: the new place, then a lift when the finger left.
fn frame_of(p: &mut PadPart, make: impl Fn(usize, Option<f32>) -> PadEvent) -> Vec<PadEvent> {
    let mut out = Vec::new();
    if let Some(v) = p.value.take() {
        out.push(make(p.index, Some(v)));
    }
    if std::mem::take(&mut p.stopped) {
        out.push(make(p.index, None));
    }
    out
}

parent_ignoring_events!(ZwpTabletPadGroupV2, [
    zwp_tablet_pad_group_v2::EVT_RING_OPCODE => ZwpTabletPadRingV2,
    zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => ZwpTabletPadStripV2,
    zwp_tablet_pad_group_v2::EVT_DIAL_OPCODE => ZwpTabletPadDialV2,
]);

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

    created_children!(ZwpTabletToolV2, []);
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

/// The brush for a dab laid down with `pressure` (0..=1): size and flow follow it through their
/// pressure curves (`pencurve`) when given, and stay as set when `None`.
pub fn pressure_brush(
    brush: &nvp_raster::Brush,
    pressure: f32,
    size: Option<&crate::pencurve::PressureCurve>,
    flow: Option<&crate::pencurve::PressureCurve>,
) -> nvp_raster::Brush {
    let mut b = *brush;
    if let Some(c) = size {
        b.radius = (brush.radius * crate::pencurve::size_share(c, pressure)).max(0.5);
    }
    if let Some(c) = flow {
        b.flow = (brush.flow * crate::pencurve::flow_share(c, pressure)).clamp(0.0, 1.0);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};
    use wayland_client::QueueProxyData;
    use wayland_client::backend::protocol::Interface;

    /// The object data `State` gives the child made by event `opcode` of `parent`.
    fn child_data(parent: &str, opcode: u16, qh: &QueueHandle<State>) -> Arc<dyn ObjectData> {
        macro_rules! of {
            ($t:ty, $u:ty) => {
                <State as Dispatch<$t, $u>>::event_created_child(opcode, qh)
            };
        }
        match parent {
            "wl_registry" => of!(wl_registry::WlRegistry, ()),
            "wl_seat" => of!(wl_seat::WlSeat, ()),
            "wl_output" => of!(wl_output::WlOutput, u32),
            "zwp_tablet_manager_v2" => of!(ZwpTabletManagerV2, ()),
            "zwp_tablet_seat_v2" => of!(ZwpTabletSeatV2, ()),
            "zwp_tablet_v2" => of!(ZwpTabletV2, ()),
            "zwp_tablet_tool_v2" => of!(ZwpTabletToolV2, ()),
            "zwp_tablet_pad_v2" => of!(ZwpTabletPadV2, ()),
            "zwp_tablet_pad_group_v2" => of!(ZwpTabletPadGroupV2, ()),
            "zwp_tablet_pad_ring_v2" => of!(ZwpTabletPadRingV2, ()),
            "zwp_tablet_pad_strip_v2" => of!(ZwpTabletPadStripV2, ()),
            "zwp_tablet_pad_dial_v2" => of!(ZwpTabletPadDialV2, ()),
            other => panic!("tablet.rs has no Dispatch impl for {other}"),
        }
    }

    /// The data is wayland-client's queue data for an object of interface `name`.
    fn is_data_of(name: &str, data: &Arc<dyn ObjectData>) -> bool {
        macro_rules! is {
            ($t:ty) => {
                data.is::<QueueProxyData<$t, (), State>>()
            };
        }
        match name {
            "zwp_tablet_v2" => is!(ZwpTabletV2),
            "zwp_tablet_tool_v2" => is!(ZwpTabletToolV2),
            "zwp_tablet_pad_v2" => is!(ZwpTabletPadV2),
            "zwp_tablet_pad_group_v2" => is!(ZwpTabletPadGroupV2),
            "zwp_tablet_pad_ring_v2" => is!(ZwpTabletPadRingV2),
            "zwp_tablet_pad_strip_v2" => is!(ZwpTabletPadStripV2),
            "zwp_tablet_pad_dial_v2" => is!(ZwpTabletPadDialV2),
            _ => false,
        }
    }

    /// A queue handle on a connection whose other end nobody answers (making object data needs
    /// no traffic).
    fn idle_queue() -> (UnixStream, wayland_client::EventQueue<State>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let backend = Backend::connect(theirs).expect("libwayland-client is installed");
        let conn = Connection::from_backend(backend);
        (ours, conn.new_event_queue::<State>())
    }

    #[test]
    fn every_event_that_makes_an_object_has_its_child_and_unknown_ones_cannot_panic() {
        let (_server, queue) = idle_queue();
        let qh = queue.handle();
        // Every interface a tablet manager can lead to, read from the generated protocol
        // (wayland-protocols' tablet-v2.xml), not from a list written here.
        let mut seen: Vec<&'static Interface> = Vec::new();
        let mut todo: Vec<&'static Interface> = vec![
            ZwpTabletManagerV2::interface(),
            wl_registry::WlRegistry::interface(),
            wl_seat::WlSeat::interface(),
            wl_output::WlOutput::interface(),
        ];
        while let Some(i) = todo.pop() {
            if seen.iter().any(|s| s.name == i.name) {
                continue;
            }
            seen.push(i);
            for m in i.requests.iter().chain(i.events.iter()) {
                if let Some(c) = m.child_interface
                    && c.name.starts_with("zwp_tablet")
                {
                    todo.push(c);
                }
            }
        }
        let mut made = 0;
        for i in &seen {
            for (opcode, ev) in i.events.iter().enumerate() {
                if let Some(child) = ev.child_interface {
                    let data = child_data(i.name, opcode as u16, &qh);
                    assert!(
                        is_data_of(child.name, &data),
                        "event {} of {} makes a {} but gets no data for it",
                        ev.name,
                        i.name,
                        child.name
                    );
                    made += 1;
                }
            }
            // An event this module does not know gets a sink, never a panic.
            let data = child_data(i.name, 999, &qh);
            assert!(data.is::<Sink>(), "{} falls back to the sink", i.name);
        }
        assert!(
            seen.iter().any(|i| i.name == "zwp_tablet_pad_dial_v2"),
            "the walk reaches the pad's dial"
        );
        assert_eq!(made, 7, "tablet, tool, pad, group, ring, strip, dial");
    }

    #[test]
    fn the_sink_takes_the_children_of_objects_it_ignores() {
        let (_s, theirs) = UnixStream::pair().unwrap();
        let backend = Backend::connect(theirs).unwrap();
        let with_child = Message {
            sender_id: ObjectId::null(),
            opcode: 0,
            args: wayland_client::backend::smallvec::smallvec![
                Argument::Uint(3),
                Argument::NewId(ObjectId::null())
            ],
        };
        let child = Arc::new(Sink).event(&backend, with_child);
        assert!(child.is_some_and(|c| c.is::<Sink>()));
        let plain = Message {
            sender_id: ObjectId::null(),
            opcode: 1,
            args: wayland_client::backend::smallvec::smallvec![Argument::Uint(3)],
        };
        assert!(Arc::new(Sink).event(&backend, plain).is_none());
    }

    #[test]
    fn a_panic_payload_becomes_a_status_line() {
        let text = stopped_text(&"boom");
        assert!(text.contains("boom") && text.contains("works as a mouse"));
        let text = stopped_text(&"x".repeat(1000));
        assert!(text.len() < 300, "long messages are cut");
        assert!(stopped_text(&42u8).contains("unknown error"));
    }

    /// One argument of a message the fake compositor sends.
    enum A<'a> {
        U(u32),
        I(i32),
        S(&'a str),
    }

    fn send(s: &mut UnixStream, obj: u32, op: u16, args: &[A]) {
        let mut body = Vec::new();
        for a in args {
            match a {
                A::U(v) => body.extend(v.to_ne_bytes()),
                A::I(v) => body.extend(v.to_ne_bytes()),
                A::S(t) => {
                    body.extend((t.len() as u32 + 1).to_ne_bytes());
                    body.extend(t.as_bytes());
                    body.push(0);
                    while body.len() % 4 != 0 {
                        body.push(0);
                    }
                }
            }
        }
        let size = 8 + body.len() as u32;
        let mut m = obj.to_ne_bytes().to_vec();
        m.extend(((size << 16) | op as u32).to_ne_bytes());
        m.extend(body);
        s.write_all(&m).unwrap();
    }

    fn read(s: &mut UnixStream) -> Option<(u32, u16, Vec<u8>)> {
        let mut head = [0u8; 8];
        s.read_exact(&mut head).ok()?;
        let obj = u32::from_ne_bytes(head[..4].try_into().ok()?);
        let word = u32::from_ne_bytes(head[4..].try_into().ok()?);
        let mut body = vec![0u8; (word >> 16) as usize - 8];
        s.read_exact(&mut body).ok()?;
        Some((obj, (word & 0xffff) as u16, body))
    }

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// A compositor with one seat and a tablet manager that, when asked for the tablet seat,
    /// announces a tablet, a pen and a PAD with a group holding a ring, a strip and a dial,
    /// sends pad, ring and dial events, then one pen frame. It hangs up after answering the
    /// client's second round trip.
    fn fake_compositor(mut s: UnixStream) {
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let (mut registry, mut manager, mut syncs) = (0, 0, 0);
        while let Some((obj, op, body)) = read(&mut s) {
            match (obj, op) {
                (1, 1) => {
                    registry = word(&body, 0);
                    send(&mut s, registry, 0, &[A::U(1), A::S("wl_seat"), A::U(7)]);
                    let name = "zwp_tablet_manager_v2";
                    send(&mut s, registry, 0, &[A::U(2), A::S(name), A::U(2)]);
                }
                (1, 0) => {
                    let callback = word(&body, 0);
                    send(&mut s, callback, 0, &[A::U(0)]);
                    send(&mut s, 1, 1, &[A::U(callback)]);
                    syncs += 1;
                    if syncs == 2 {
                        return;
                    }
                }
                (o, 0) if o == registry => {
                    let len = word(&body, 4) as usize;
                    let id = word(&body, 4 + 4 + len.div_ceil(4) * 4 + 4);
                    if word(&body, 0) == 2 {
                        manager = id;
                    }
                }
                (o, 0) if o == manager => {
                    let ts = word(&body, 0);
                    let id = |n: u32| 0xff00_0000 + n;
                    let (tablet, tool, pad, group) = (id(0), id(1), id(2), id(3));
                    let (ring, strip, dial) = (id(4), id(5), id(6));
                    send(&mut s, ts, 0, &[A::U(tablet)]);
                    send(&mut s, tablet, 3, &[]);
                    send(&mut s, ts, 1, &[A::U(tool)]);
                    send(&mut s, tool, 0, &[A::U(0x140102)]);
                    send(&mut s, tool, 4, &[]);
                    // The pen frame first: the panic test panics at its wake.
                    send(&mut s, tool, 10, &[A::I(12 * 256), A::I(34 * 256)]);
                    send(&mut s, tool, 11, &[A::U(32768)]);
                    send(&mut s, tool, 8, &[A::U(10)]);
                    send(&mut s, tool, 18, &[A::U(1000)]);
                    send(&mut s, ts, 2, &[A::U(pad)]);
                    send(&mut s, pad, 0, &[A::U(group)]);
                    send(&mut s, group, 1, &[A::U(ring)]);
                    send(&mut s, group, 2, &[A::U(strip)]);
                    send(&mut s, group, 6, &[A::U(dial)]);
                    send(&mut s, group, 3, &[A::U(1)]);
                    send(&mut s, group, 4, &[]);
                    send(&mut s, pad, 1, &[A::S("/dev/input/event99")]);
                    send(&mut s, pad, 2, &[A::U(4)]);
                    send(&mut s, pad, 3, &[]);
                    send(&mut s, pad, 4, &[A::U(7), A::U(0), A::U(1)]);
                    send(&mut s, ring, 1, &[A::I(90 * 256)]);
                    send(&mut s, ring, 3, &[A::U(8)]);
                    send(&mut s, strip, 1, &[A::U(100)]);
                    send(&mut s, strip, 3, &[A::U(8)]);
                    send(&mut s, dial, 0, &[A::I(120)]);
                    send(&mut s, dial, 1, &[A::U(9)]);
                }
                _ => {}
            }
        }
    }

    /// Runs the pen thread against the fake compositor; returns the samples and the last status.
    fn run_against_fake(wake: impl Fn() + Send + 'static) -> (Vec<PenSample>, String) {
        let (s, status, _) = run_against_fake_with_pad(wake);
        (s, status)
    }

    /// `run_against_fake`, also returning the pad events.
    fn run_against_fake_with_pad(
        wake: impl Fn() + Send + 'static,
    ) -> (Vec<PenSample>, String, Vec<PadEvent>) {
        let (server, client) = UnixStream::pair().unwrap();
        let compositor = std::thread::spawn(move || fake_compositor(server));
        let backend = Backend::connect(client).expect("libwayland-client is installed");
        let (tablet, handle) = listen(backend, wake);
        let handle = handle.expect("the pen thread starts");
        let start = Instant::now();
        while !handle.is_finished() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            handle.is_finished(),
            "the pen thread ends with the connection"
        );
        handle
            .join()
            .expect("the pen thread never unwinds out of its body");
        compositor.join().unwrap();
        (
            tablet.rx.try_iter().collect(),
            tablet.status(),
            tablet.pad_rx.try_iter().collect(),
        )
    }

    #[test]
    fn a_tablet_with_a_pad_ring_strip_and_dial_is_listened_to_without_a_crash() {
        let (samples, status) = run_against_fake(|| {});
        let s = samples.first().expect("the pen frame arrives");
        assert_eq!((s.x, s.y, s.down, s.time), (12.0, 34.0, true, 1000));
        assert!((s.pressure - 0.5).abs() < 0.01);
        assert_eq!(status, "the Wayland connection closed");
    }

    #[test]
    fn a_panic_in_the_pen_thread_stops_only_the_thread() {
        let (samples, status) = run_against_fake(|| panic!("test panic in the pen thread"));
        assert_eq!(samples.len(), 1, "the sample was sent before the panic");
        assert!(
            status.starts_with("pen input stopped after an error (test panic in the pen thread)"),
            "{status}"
        );
    }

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
    fn pressure_scales_size_and_flow_through_their_curves_and_can_be_switched_off() {
        use crate::pencurve::PressureCurve;
        let b = nvp_raster::Brush::default();
        let straight = PressureCurve::linear();
        let on = Some(&straight);
        let light = pressure_brush(&b, 0.1, on, on);
        let hard = pressure_brush(&b, 1.0, on, on);
        assert!(light.radius < hard.radius && light.flow < hard.flow);
        assert_eq!(hard.radius, b.radius, "full pressure is the brush as set");
        let off = pressure_brush(&b, 0.1, None, None);
        assert_eq!((off.radius, off.flow), (b.radius, b.flow));
        let (soft, firm) = (
            PressureCurve::from_power(0.5),
            PressureCurve::from_power(2.0),
        );
        let soft = pressure_brush(&b, 0.5, Some(&soft), None);
        let firm = pressure_brush(&b, 0.5, Some(&firm), None);
        assert!(
            soft.radius > firm.radius,
            "a soft curve gives more at light touch"
        );
        // Size and flow follow their own curves.
        let full = PressureCurve::new(&[(0.0, 1.0), (1.0, 1.0)]);
        let mixed = pressure_brush(&b, 0.0, Some(&full), Some(&straight));
        assert_eq!(mixed.radius, b.radius);
        assert!(mixed.flow < b.flow);
    }

    #[test]
    fn pad_buttons_rings_strips_and_dials_arrive_as_pad_events() {
        let (_samples, _status, pad) = run_against_fake_with_pad(|| {});
        assert!(
            pad.contains(&PadEvent::Button {
                button: 0,
                pressed: true
            }),
            "{pad:?}"
        );
        assert!(pad.contains(&PadEvent::Ring {
            index: 0,
            angle: Some(90.0)
        }));
        assert!(pad.iter().any(|e| matches!(
            e,
            PadEvent::Strip { index: 0, position: Some(p) } if (*p - 100.0 / 65535.0).abs() < 1e-6
        )));
        // The fake's manager is bound at version 1, so the dial (a version 2 part) may stay
        // silent; when it speaks, it is one notch.
        assert!(pad.iter().all(|e| !matches!(e, PadEvent::Dial { .. })
            || *e
                == PadEvent::Dial {
                    index: 0,
                    steps: 1.0
                }));
    }
}
