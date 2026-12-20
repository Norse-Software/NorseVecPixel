//! Touch gestures on the canvas: two or more fingers move, pinch and turn the view together
//! (egui's `MultiTouchInfo`), a quick tap with two fingers undoes and one with three redoes.
//! One finger stays the mouse (egui turns it into pointer events), so it paints and picks as
//! before; when a second finger lands, a stroke the first one started is taken back without a
//! trace and the gesture owns the canvas until every finger is lifted.
//!
//! Off while a pen is near the tablet (a resting palm must not move the view), and off as a
//! whole by `Settings::touch_gestures` (Preferences > Pen and tablet).

use std::collections::HashMap;

use egui::{Pos2, TouchPhase, Vec2};

use crate::app::Ui;

/// A tap is shorter than this (seconds)...
pub const TAP_TIME: f64 = 0.35;
/// ...and no finger moves further than this (points).
pub const TAP_SLOP: f32 = 12.0;

/// Follows the fingers on the canvas to recognise taps.
#[derive(Clone, Debug, Default)]
pub struct TouchTracker {
    /// Each finger down now: where it started and where it is.
    fingers: HashMap<u64, (Pos2, Pos2)>,
    /// The most fingers down at once since the first one landed.
    most: usize,
    /// When the first finger landed.
    start: Option<f64>,
    /// A finger moved too far, or the touch was cancelled: no tap.
    spoilt: bool,
}

impl TouchTracker {
    /// Takes one touch event. When the last finger is lifted after a tap of two or more
    /// fingers, returns how many fingers tapped.
    pub fn feed(&mut self, id: u64, phase: TouchPhase, pos: Pos2, time: f64) -> Option<usize> {
        match phase {
            TouchPhase::Start => {
                if self.fingers.is_empty() {
                    *self = Self {
                        start: Some(time),
                        ..Default::default()
                    };
                }
                if self.fingers.len() < 10 {
                    self.fingers.insert(id, (pos, pos));
                }
                self.most = self.most.max(self.fingers.len());
                None
            }
            TouchPhase::Move => {
                if let Some(f) = self.fingers.get_mut(&id) {
                    f.1 = pos;
                    if f.0.distance(pos) > TAP_SLOP {
                        self.spoilt = true;
                    }
                }
                None
            }
            TouchPhase::End | TouchPhase::Cancel => {
                let known = self.fingers.remove(&id).is_some();
                if phase == TouchPhase::Cancel {
                    self.spoilt = true;
                }
                if !known || !self.fingers.is_empty() {
                    return None;
                }
                let quick = self
                    .start
                    .is_some_and(|s| time - s >= 0.0 && time - s <= TAP_TIME);
                let (n, spoilt) = (self.most, self.spoilt);
                *self = Self::default();
                (quick && !spoilt && n >= 2).then_some(n)
            }
        }
    }

    /// Fingers down now.
    pub fn fingers(&self) -> usize {
        self.fingers.len()
    }

    /// A gesture of two or more fingers is going on (it lasts until every finger is lifted).
    pub fn several(&self) -> bool {
        self.most >= 2 && !self.fingers.is_empty()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// What the fingers did this frame (from `egui::MultiTouchInfo`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gesture {
    /// The middle of the fingers now.
    pub center: Pos2,
    /// How far that middle moved.
    pub translation: Vec2,
    /// Spread (> 1) or pinch (< 1).
    pub zoom: f32,
    /// Turn of the fingers about each other, radians, clockwise on screen.
    pub rotation: f32,
}

/// The view after a gesture: the page follows the fingers, grows and turns about their middle.
/// `canvas_center` is the middle of the canvas (the view's pan is the page centre relative to
/// it). Returns (zoom, pan, rotation).
pub fn moved_view(
    zoom: f32,
    pan: Vec2,
    rotation: f32,
    canvas_center: Pos2,
    g: Gesture,
    zoom_range: (f32, f32),
) -> (f32, Vec2, f32) {
    let finite = |v: f32, or: f32| if v.is_finite() { v } else { or };
    let mut page = canvas_center + pan;
    let t = Vec2::new(finite(g.translation.x, 0.0), finite(g.translation.y, 0.0));
    page += t;
    let c = Pos2::new(
        finite(g.center.x, canvas_center.x),
        finite(g.center.y, canvas_center.y),
    );
    let new_zoom = (zoom * finite(g.zoom, 1.0).clamp(0.2, 5.0)).clamp(zoom_range.0, zoom_range.1);
    let k = if zoom > 0.0 { new_zoom / zoom } else { 1.0 };
    page = c + (page - c) * k;
    let r = finite(g.rotation, 0.0).clamp(-std::f32::consts::PI, std::f32::consts::PI);
    let (s, co) = r.sin_cos();
    let d = page - c;
    page = c + Vec2::new(d.x * co - d.y * s, d.x * s + d.y * co);
    (
        new_zoom,
        page - canvas_center,
        (rotation + r).rem_euclid(std::f32::consts::TAU),
    )
}

/// The key a touch is followed by (several touch screens can be connected).
fn touch_key(device: egui::TouchDeviceId, id: egui::TouchId) -> u64 {
    device.0.rotate_left(32) ^ id.0
}

/// Takes back a stroke a finger started just before a second finger landed (nothing of it stays
/// in the document or the history).
pub(crate) fn cancel_stroke(app: &mut Ui) {
    if app.stroke.is_some() {
        let base = app.paint_room.unwrap_or(app.history.len());
        let made = app.paint_made_layer;
        crate::canvas::finish_stroke(app);
        undo_after(app, base);
        if let Some(previous) = made {
            app.selected = previous.filter(|&id| app.doc.layer(id).is_some());
        }
    }
    if app.mask_stroke.is_some() {
        let base = app.history.len();
        crate::canvas::finish_mask_stroke(app);
        undo_after(app, base);
    }
}

/// Reverts and drops every history step after the first `base`.
fn undo_after(app: &mut Ui, base: usize) {
    let extra = app.history.len().saturating_sub(base);
    for mut step in app.history.take_last(extra).into_iter().rev() {
        if let Err(e) = step.revert(&mut app.doc) {
            eprintln!("could not take back a stroke under a touch gesture: {e}");
        }
    }
}

/// The canvas's touch handling: taps undo and redo, two or more fingers move the view. Returns
/// true while a gesture of several fingers owns the canvas (no tool gets the pointer then).
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, free: egui::Rect) -> bool {
    if !app.settings.touch_gestures || app.stylus.near {
        app.touch.reset();
        app.touch_gesture = false;
        return false;
    }
    let (events, multi, time) = ui.input(|i| {
        let touches: Vec<_> = i
            .events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Touch {
                    device_id,
                    id,
                    phase,
                    pos,
                    ..
                } => Some((touch_key(*device_id, *id), *phase, *pos)),
                _ => None,
            })
            .collect();
        (touches, i.multi_touch(), i.time)
    });
    let mut tap = None;
    for (key, phase, pos) in events {
        // Only fingers that land on the canvas count.
        if phase == TouchPhase::Start && !response.rect.contains(pos) {
            continue;
        }
        if let Some(n) = app.touch.feed(key, phase, pos, time) {
            tap = Some(n);
        }
    }
    match tap {
        Some(2) => {
            app.undo();
            app.message = Some("Undo (two-finger tap)".into());
        }
        Some(3) => {
            app.redo();
            app.message = Some("Redo (three-finger tap)".into());
        }
        _ => {}
    }
    if !app.touch.several() {
        app.touch_gesture = false;
        return false;
    }
    if !app.touch_gesture {
        app.touch_gesture = true;
        cancel_stroke(app);
    }
    if let Some(m) = multi {
        let g = Gesture {
            center: m.center_pos,
            translation: m.translation_delta,
            zoom: m.zoom_delta,
            rotation: m.rotation_delta,
        };
        let v = &mut app.view;
        let (zoom, pan, rotation) = moved_view(
            v.zoom,
            v.pan,
            v.rotation,
            free.center(),
            g,
            (crate::canvas::MIN_ZOOM, crate::canvas::MAX_ZOOM),
        );
        if (zoom, pan, rotation) != (v.zoom, v.pan, v.rotation) {
            v.zoom = zoom;
            v.pan = pan;
            v.rotation = rotation;
            v.fitted = None;
        }
    }
    ui.ctx().request_repaint();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANGE: (f32, f32) = (0.02, 1000.0);

    fn p(x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y)
    }

    #[test]
    fn a_quick_tap_of_two_or_three_fingers_is_recognised() {
        let mut t = TouchTracker::default();
        assert_eq!(t.feed(1, TouchPhase::Start, p(10.0, 10.0), 1.0), None);
        assert_eq!(t.feed(2, TouchPhase::Start, p(60.0, 10.0), 1.02), None);
        assert!(t.several());
        assert_eq!(t.feed(1, TouchPhase::End, p(10.0, 10.0), 1.1), None);
        assert!(t.several(), "the gesture lasts until the last finger is up");
        assert_eq!(t.feed(2, TouchPhase::End, p(61.0, 11.0), 1.15), Some(2));
        assert!(!t.several());
        for id in 1..=3 {
            t.feed(id, TouchPhase::Start, p(id as f32 * 30.0, 0.0), 5.0);
        }
        for id in 1..=2 {
            assert_eq!(t.feed(id, TouchPhase::End, p(0.0, 0.0), 5.2), None);
        }
        assert_eq!(t.feed(3, TouchPhase::End, p(90.0, 0.0), 5.2), Some(3));
    }

    #[test]
    fn slow_moving_single_or_cancelled_touches_are_no_taps() {
        let mut t = TouchTracker::default();
        // One finger: the mouse, never a tap.
        t.feed(1, TouchPhase::Start, p(0.0, 0.0), 0.0);
        assert_eq!(t.feed(1, TouchPhase::End, p(0.0, 0.0), 0.1), None);
        // Too slow.
        t.feed(1, TouchPhase::Start, p(0.0, 0.0), 1.0);
        t.feed(2, TouchPhase::Start, p(50.0, 0.0), 1.0);
        t.feed(1, TouchPhase::End, p(0.0, 0.0), 1.5);
        assert_eq!(t.feed(2, TouchPhase::End, p(50.0, 0.0), 1.5), None);
        // A pinch (fingers moved).
        t.feed(1, TouchPhase::Start, p(0.0, 0.0), 2.0);
        t.feed(2, TouchPhase::Start, p(50.0, 0.0), 2.0);
        t.feed(2, TouchPhase::Move, p(90.0, 0.0), 2.1);
        t.feed(1, TouchPhase::End, p(0.0, 0.0), 2.2);
        assert_eq!(t.feed(2, TouchPhase::End, p(90.0, 0.0), 2.2), None);
        // Cancelled by the system.
        t.feed(1, TouchPhase::Start, p(0.0, 0.0), 3.0);
        t.feed(2, TouchPhase::Start, p(50.0, 0.0), 3.0);
        t.feed(1, TouchPhase::Cancel, p(0.0, 0.0), 3.1);
        assert_eq!(t.feed(2, TouchPhase::End, p(50.0, 0.0), 3.1), None);
        // An end of a finger never seen, a time going backwards.
        assert_eq!(t.feed(9, TouchPhase::End, p(0.0, 0.0), 4.0), None);
        t.feed(1, TouchPhase::Start, p(0.0, 0.0), 5.0);
        t.feed(2, TouchPhase::Start, p(50.0, 0.0), 5.0);
        t.feed(1, TouchPhase::End, p(0.0, 0.0), 4.0);
        assert_eq!(t.feed(2, TouchPhase::End, p(50.0, 0.0), 4.0), None);
    }

    #[test]
    fn the_page_follows_grows_and_turns_about_the_fingers() {
        let c = p(500.0, 400.0);
        let still = Gesture {
            center: p(300.0, 300.0),
            translation: Vec2::ZERO,
            zoom: 1.0,
            rotation: 0.0,
        };
        assert_eq!(
            moved_view(1.0, Vec2::ZERO, 0.0, c, still, RANGE),
            (1.0, Vec2::ZERO, 0.0)
        );
        // A move moves the page by the same amount.
        let moved = Gesture {
            translation: Vec2::new(30.0, -10.0),
            ..still
        };
        let (_, pan, _) = moved_view(1.0, Vec2::ZERO, 0.0, c, moved, RANGE);
        assert_eq!(pan, Vec2::new(30.0, -10.0));
        // A spread doubles the zoom and keeps the point between the fingers in place: the page
        // centre (at the canvas centre) moves away from the fingers' middle.
        let spread = Gesture { zoom: 2.0, ..still };
        let (z, pan, _) = moved_view(1.0, Vec2::ZERO, 0.0, c, spread, RANGE);
        assert_eq!(z, 2.0);
        assert!((c + pan - p(700.0, 500.0)).length() < 1e-3, "{pan:?}");
        // A quarter turn clockwise about the fingers.
        let turn = Gesture {
            rotation: std::f32::consts::FRAC_PI_2,
            ..still
        };
        let (_, pan, r) = moved_view(1.0, Vec2::ZERO, 0.0, c, turn, RANGE);
        assert!((r - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        // (200, 100) from the fingers turned a quarter clockwise on screen is (-100, 200).
        assert!((c + pan - p(200.0, 500.0)).length() < 1e-3, "{pan:?}");
        // The zoom stays in its range; hostile numbers change nothing.
        let (z, _, _) = moved_view(900.0, Vec2::ZERO, 0.0, c, spread, RANGE);
        assert_eq!(z, 1000.0);
        let wild = Gesture {
            center: p(f32::NAN, 0.0),
            translation: Vec2::new(f32::INFINITY, 1.0),
            zoom: f32::NAN,
            rotation: f32::NAN,
        };
        let (z, pan, r) = moved_view(1.0, Vec2::ZERO, 0.0, c, wild, RANGE);
        assert!(
            z == 1.0 && pan.x.is_finite() && pan.y.is_finite() && r == 0.0,
            "{pan:?}"
        );
    }
}
