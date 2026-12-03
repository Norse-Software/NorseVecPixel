//! The program's slider: a clear horizontal track whose left part (up to the value) is filled
//! in the accent, a round thumb that grows and gets a soft ring on hover and while dragged, and
//! an editable number field right beside it (drag it, or click and type a value).
//!
//! `Slider` takes the same builder calls the program used on `egui::Slider` (`new`, `text`,
//! `suffix`, `prefix`, `logarithmic`, `show_value`, decimals, `step_by`), so a call site only
//! changes the type. Every colour comes from `theme::tokens()`.
//!
//! Keyboard: with the slider focused, Left/Right move 1 % of the track (Shift: 10 %), Home/End
//! go to the ends. Screen readers see a slider with its range and value; the number field next
//! to it is a spin button.

use std::ops::RangeInclusive;

use egui::accesskit;
use egui::emath::Numeric;
use egui::{Color32, Key, Response, Sense, Stroke, Ui, Widget, WidgetInfo, WidgetText, vec2};

use crate::theme::tokens;

/// Height of the slider and its number field: the ordinary control height.
pub const HEIGHT: f32 = crate::theme::CONTROL;
/// Diameter of the thumb (the bead).
pub const THUMB: f32 = 16.0;
/// The bead's colour: white in every look (Frost).
const BEAD: Color32 = Color32::WHITE;
/// Radius of the dot in the middle of the bead (in the track's fill colour).
const BEAD_DOT: f32 = 2.5;
/// Width of the number field next to a slider (always this wide, so a row can be laid out to
/// the dock's width: "100.0 %" fits).
pub const FIELD_WIDTH: f32 = 56.0;

type GetSet<'a> = Box<dyn 'a + FnMut(Option<f64>) -> f64>;

/// A themed slider. Add it with `ui.add(Slider::new(&mut v, 0.0..=1.0))`.
#[must_use = "add it with `ui.add(slider)`"]
pub struct Slider<'a> {
    get_set: GetSet<'a>,
    range: RangeInclusive<f64>,
    /// What the number field accepts (defaults to `range`; may be wider, then the track shows
    /// values past its end at the end).
    field_range: Option<RangeInclusive<f64>>,
    logarithmic: bool,
    smallest_positive: Option<f64>,
    /// A power curve (exponent above 1 gives the low end of the range more of the track).
    power: Option<f64>,
    /// Width of the number field (the default is `FIELD_WIDTH`).
    field_width: Option<f32>,
    integer: bool,
    step: Option<f64>,
    min_decimals: usize,
    max_decimals: Option<usize>,
    prefix: String,
    suffix: String,
    text: WidgetText,
    show_value: bool,
    height: Option<f32>,
    width: Option<f32>,
    /// The field shows the value times 100 with " %" (for values from 0 to 1).
    percent: bool,
    neutral: bool,
    label_first: Option<f32>,
    /// The field shows only the decimals the value has (up to `max_decimals`).
    trim: bool,
}

impl<'a> Slider<'a> {
    /// A slider over `range` for `value` (clamped into the range when shown, like egui's).
    pub fn new<Num: Numeric>(value: &'a mut Num, range: RangeInclusive<Num>) -> Self {
        let range = range.start().to_f64()..=range.end().to_f64();
        let integer = Num::INTEGRAL;
        Self {
            get_set: Box::new(move |v: Option<f64>| {
                if let Some(v) = v {
                    *value = Num::from_f64(v);
                }
                value.to_f64()
            }),
            range,
            field_range: None,
            logarithmic: false,
            smallest_positive: None,
            power: None,
            field_width: None,
            integer,
            step: integer.then_some(1.0),
            min_decimals: 0,
            max_decimals: integer.then_some(0),
            prefix: String::new(),
            suffix: String::new(),
            text: WidgetText::default(),
            show_value: true,
            height: None,
            width: None,
            percent: false,
            neutral: false,
            label_first: None,
            trim: false,
        }
    }

    /// Text shown after the slider (and its name for screen readers).
    pub fn text(mut self, text: impl Into<WidgetText>) -> Self {
        self.text = text.into();
        self
    }

    /// Text after the number in the field (" px", " %").
    pub fn suffix(mut self, suffix: impl ToString) -> Self {
        self.suffix = suffix.to_string();
        self
    }

    /// Shows a value from 0 to 1 as a percentage in the field ("45 %" instead of "0.450");
    /// the value itself stays 0..1.
    pub fn percent(mut self) -> Self {
        self.percent = true;
        self.suffix = " %".to_string();
        self
    }

    /// A neutral track instead of the accent, for a control that moves the view rather than
    /// changing a value (the zoom in the status bar).
    pub fn neutral(mut self) -> Self {
        self.neutral = true;
        self
    }

    /// Puts the text in front of the track, in a column `width` points wide, and lets the
    /// track take what the row leaves next to the number field (unless `width` is set).
    pub fn label_first(mut self, width: f32) -> Self {
        self.label_first = Some(width);
        self
    }

    /// Text before the number in the field.
    pub fn prefix(mut self, prefix: impl ToString) -> Self {
        self.prefix = prefix.to_string();
        self
    }

    /// A track where equal distances are equal factors (for sizes and zoom).
    pub fn logarithmic(mut self, on: bool) -> Self {
        self.logarithmic = on;
        self
    }

    /// For a logarithmic slider that starts at zero or below: the smallest positive value the
    /// track can reach before its left end (the left end itself is the range start).
    pub fn smallest_positive(mut self, v: f64) -> Self {
        self.smallest_positive = Some(v);
        self
    }

    /// A track where the value grows with the place raised to `exponent` (from the range
    /// start): an exponent of 2 puts a quarter of the range in the left half of the track, so
    /// small values get fine control and large ones stay reachable. Ignored for a logarithmic
    /// track and for exponents that are not finite and above zero.
    pub fn power(mut self, exponent: f64) -> Self {
        self.power = (exponent.is_finite() && exponent > 0.0).then_some(exponent);
        self
    }

    /// Width of the number field (for values that need more room than "100.0 %").
    pub fn field_width(mut self, w: f32) -> Self {
        self.field_width = (w.is_finite() && w > 0.0).then_some(w);
        self
    }

    /// Whether the number field is shown (it is by default).
    pub fn show_value(mut self, on: bool) -> Self {
        self.show_value = on;
        self
    }

    /// Values snap to multiples of `step` from the range start.
    pub fn step_by(mut self, step: f64) -> Self {
        self.step = (step > 0.0 && step.is_finite()).then_some(step);
        self
    }

    pub fn min_decimals(mut self, n: usize) -> Self {
        self.min_decimals = n;
        self
    }

    pub fn max_decimals(mut self, n: usize) -> Self {
        self.max_decimals = Some(n);
        self
    }

    pub fn fixed_decimals(mut self, n: usize) -> Self {
        self.min_decimals = n;
        self.max_decimals = Some(n);
        self
    }

    /// The number field shows only the decimals the value has, up to `max_decimals` ("100 %",
    /// "37.5 %"), not as many as one point of the track is worth: those change with the
    /// track's width, so the same value read differently in a wider panel.
    pub fn trim_decimals(mut self) -> Self {
        self.trim = true;
        self
    }

    /// Whole numbers only.
    pub fn integer(mut self) -> Self {
        self.integer = true;
        self.max_decimals = Some(0);
        self.step = Some(self.step.unwrap_or(1.0).max(1.0).round());
        self
    }

    /// Lets the number field take values in `range` although the track only covers the
    /// slider's own range (a font size typed as 900 px on a track that ends at 400).
    pub fn field_range(mut self, range: RangeInclusive<f64>) -> Self {
        self.field_range = Some(range);
        self
    }

    /// Height of the slider row (the default is `HEIGHT`; the status bar uses less).
    pub fn height(mut self, h: f32) -> Self {
        self.height = Some(h);
        self
    }

    /// Width of the track (the default is `ui.spacing().slider_width`).
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }

    fn get(&mut self) -> f64 {
        (self.get_set)(None)
    }

    fn set(&mut self, v: f64) {
        let v = self.clean(v);
        (self.get_set)(Some(v));
    }

    /// The range the value is kept in.
    fn keep_range(&self) -> RangeInclusive<f64> {
        let r = self.field_range.clone().unwrap_or(self.range.clone());
        let (a, b) = (*r.start(), *r.end());
        a.min(b)..=a.max(b)
    }

    /// Clamps, snaps to the step and rounds to the decimals.
    fn clean(&self, v: f64) -> f64 {
        if !v.is_finite() {
            return *self.keep_range().start();
        }
        let r = self.keep_range();
        let mut v = v.clamp(*r.start(), *r.end());
        if let Some(step) = self.step {
            let start = self.range.start().min(*self.range.end());
            v = start + ((v - start) / step).round() * step;
        }
        if self.integer {
            v = v.round();
        } else if let Some(d) = self.max_decimals {
            let k = 10f64.powi(d.min(15) as i32);
            v = (v * k).round() / k;
        }
        v.clamp(*r.start(), *r.end())
    }

    fn mapping(&self) -> Mapping {
        let map = Mapping::new(
            *self.range.start(),
            *self.range.end(),
            self.logarithmic,
            self.smallest_positive,
        );
        match self.power {
            Some(p) => map.with_power(p),
            None => map,
        }
    }

    fn field_w(&self) -> f32 {
        self.field_width.unwrap_or(FIELD_WIDTH)
    }
}

/// How the track maps a value to a place (0 = left end, 1 = right end) and back.
#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    lo: f64,
    hi: f64,
    /// Logarithmic between `low` and `hi` (`low` is `lo`, or the smallest positive value when
    /// the range starts at zero or below; the left end itself is `lo`).
    log: Option<f64>,
    /// Exponent of a power curve over a linear range (1 = straight).
    power: f64,
}

impl Mapping {
    pub fn new(lo: f64, hi: f64, logarithmic: bool, smallest_positive: Option<f64>) -> Self {
        let log = (logarithmic && hi > 0.0 && lo < hi).then(|| {
            if lo > 0.0 {
                lo
            } else {
                smallest_positive
                    .filter(|s| *s > 0.0 && *s < hi)
                    .unwrap_or((hi * 1e-4).max(f64::MIN_POSITIVE))
            }
        });
        Self {
            lo,
            hi,
            log,
            power: 1.0,
        }
    }

    /// The same range with a power curve: the value at place `t` is
    /// `lo + (hi - lo) * t^exponent`. Has no effect on a logarithmic mapping.
    pub fn with_power(mut self, exponent: f64) -> Self {
        if exponent.is_finite() && exponent > 0.0 {
            self.power = exponent;
        }
        self
    }

    /// Whether the range has room (false for an empty, reversed or NaN range).
    fn usable(&self) -> bool {
        self.hi.partial_cmp(&self.lo) == Some(std::cmp::Ordering::Greater)
    }

    /// Where `v` sits on the track, 0..=1.
    pub fn place(&self, v: f64) -> f64 {
        if !self.usable() || !v.is_finite() {
            return 0.0;
        }
        let t = match self.log {
            Some(low) => {
                if v <= low {
                    0.0
                } else {
                    (v / low).ln() / (self.hi / low).ln()
                }
            }
            None => ((v - self.lo) / (self.hi - self.lo))
                .clamp(0.0, 1.0)
                .powf(1.0 / self.power),
        };
        t.clamp(0.0, 1.0)
    }

    /// The value at place `t`, 0..=1.
    pub fn value(&self, t: f64) -> f64 {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if !self.usable() {
            return self.lo;
        }
        match self.log {
            Some(low) => {
                if t <= 0.0 {
                    self.lo
                } else {
                    (low * (self.hi / low).powf(t)).min(self.hi)
                }
            }
            None => self.lo + (self.hi - self.lo) * t.powf(self.power),
        }
    }
}

/// `c` with its strength scaled (for the soft ring round the thumb).
fn faded(c: Color32, k: f32) -> Color32 {
    c.gamma_multiply(k)
}

impl Widget for Slider<'_> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        ui.horizontal(|ui| self.contents(ui)).inner
    }
}

impl Slider<'_> {
    fn contents(&mut self, ui: &mut Ui) -> Response {
        let t = tokens();
        let enabled = ui.is_enabled();
        let height = self.height.unwrap_or(HEIGHT).max(THUMB);
        let lead = match self.label_first {
            Some(w) if !self.text.is_empty() => {
                let text = self.text.clone();
                let cell = ui.allocate_ui_with_layout(
                    vec2(w, height),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(w);
                        ui.add(egui::Label::new(text).truncate())
                    },
                );
                Some(cell.inner.id)
            }
            _ => None,
        };
        let room = || {
            let field = if self.show_value {
                self.field_w() + ui.spacing().item_spacing.x
            } else {
                0.0
            };
            (ui.available_width() - field - ui.spacing().item_spacing.x).clamp(THUMB * 4.0, 320.0)
        };
        let width = self
            .width
            .unwrap_or_else(|| {
                if lead.is_some() {
                    room()
                } else {
                    ui.spacing().slider_width
                }
            })
            .max(THUMB * 2.0);
        let map = self.mapping();
        // Keep the value inside its range from the start, as egui's slider did.
        let start = self.get();
        let cleaned = self.clean(start);
        if cleaned != start {
            (self.get_set)(Some(cleaned));
        }
        let old = self.get();

        let (rect, mut response) =
            ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
        let r = THUMB / 2.0;
        let left = rect.left() + r;
        let span = (rect.width() - 2.0 * r).max(1.0);
        let to_value = |x: f32| map.value(f64::from((x - left) / span));

        // Pointer: the value follows the pointer while the button is held on the track.
        if let Some(p) = response.interact_pointer_pos()
            && (response.is_pointer_button_down_on() || response.clicked())
        {
            let aim = 0.49;
            let v = if self.integer || self.step.is_some() {
                to_value(p.x)
            } else {
                egui::emath::smart_aim::best_in_range_f64(to_value(p.x - aim), to_value(p.x + aim))
            };
            self.set(v);
        }

        // Keyboard and screen reader steps.
        let mut steps = 0.0f64;
        let mut to_end: Option<bool> = None;
        if response.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                );
            });
            ui.input(|i| {
                for e in &i.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = e
                    {
                        let k = if modifiers.shift { 10.0 } else { 1.0 };
                        match key {
                            Key::ArrowRight | Key::ArrowUp => steps += k,
                            Key::ArrowLeft | Key::ArrowDown => steps -= k,
                            Key::Home => to_end = Some(false),
                            Key::End => to_end = Some(true),
                            _ => {}
                        }
                    }
                }
            });
        }
        ui.input(|i| {
            use accesskit::Action;
            steps += i.num_accesskit_action_requests(response.id, Action::Increment) as f64;
            steps -= i.num_accesskit_action_requests(response.id, Action::Decrement) as f64;
        });
        if let Some(end) = to_end {
            self.set(if end { map.value(1.0) } else { map.value(0.0) });
        }
        if steps != 0.0 {
            let prev = self.get();
            let mut v = map.value(map.place(prev) + steps * 0.01);
            if let Some(step) = self.step {
                // At least one step per press.
                let want = prev + steps.signum() * step;
                v = if steps > 0.0 {
                    v.max(want)
                } else {
                    v.min(want)
                };
            }
            self.set(v);
        }
        ui.input(|i| {
            use accesskit::{Action, ActionData};
            for req in i.accesskit_action_requests(response.id, Action::SetValue) {
                if let Some(ActionData::NumericValue(v)) = req.data {
                    self.set(v);
                }
            }
        });

        let value = self.get();
        if value != old {
            response.mark_changed();
        }

        // Paint.
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let rail_h = ui.spacing().slider_rail_height.clamp(2.0, 8.0);
            let cy = rect.center().y;
            let rail = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 1.0, cy - rail_h / 2.0),
                egui::pos2(rect.right() - 1.0, cy + rail_h / 2.0),
            );
            let x = left + span * map.place(value) as f32;
            // The empty part of the rail: a step above the panel (the pearl grey in the light
            // look, where the hover grey hardly differs from the panel).
            let empty = if crate::theme::mode() == crate::theme::Mode::Light {
                t.pearl
            } else {
                t.hover
            };
            let (rail_fill, fill, edge) = if enabled && self.neutral {
                (empty, t.text_dim, t.hairline)
            } else if enabled {
                (empty, t.accent, t.hairline)
            } else {
                (t.raised, t.text_disabled, t.hairline)
            };
            painter.rect_filled(rail, rail_h / 2.0, rail_fill);
            // Frost: the rail has no edge; high contrast keeps one so the track shows on black.
            if crate::theme::mode() == crate::theme::Mode::HighContrast {
                painter.rect_stroke(
                    rail,
                    rail_h / 2.0,
                    Stroke::new(1.0, edge),
                    egui::StrokeKind::Outside,
                );
            }
            let filled =
                egui::Rect::from_min_max(rail.min, egui::pos2(x.max(rail.left()), rail.max.y));
            painter.rect_filled(filled, rail_h / 2.0, fill);

            let dragged = response.is_pointer_button_down_on();
            let hovered = response.hovered() || response.contains_pointer();
            let grow = ui.ctx().animate_value_with_time(
                response.id.with("grow"),
                if dragged {
                    2.0
                } else if hovered {
                    1.0
                } else {
                    0.0
                },
                0.08,
            );
            let centre = egui::pos2(x, cy);
            // The Frost bead: a white knob with a dot in the track colour. A soft halo under
            // the pointer, and an accent ring round it while dragged.
            if enabled && (hovered || dragged) {
                let halo = if self.neutral {
                    faded(t.text, 0.14)
                } else {
                    faded(t.accent, 0.22)
                };
                painter.circle_filled(centre, r + 2.0 + grow * 1.5, halo);
            }
            // The keyboard's focus ring goes round the thumb (focusring.rs paints it).
            crate::focusring::set_shape(
                ui.ctx(),
                response.id,
                egui::Rect::from_center_size(centre, vec2(THUMB, THUMB)),
                r,
            );
            let bead = if enabled { BEAD } else { t.text_disabled };
            // A thin edge keeps the white bead apart from a light panel (and the track).
            let edge = if crate::theme::mode() == crate::theme::Mode::Light {
                t.pearl
            } else {
                Color32::from_black_alpha(90)
            };
            painter.circle(centre, r, bead, Stroke::new(1.0, edge));
            if enabled {
                painter.circle_filled(centre, BEAD_DOT, fill);
            }
            if enabled && dragged && !self.neutral {
                painter.circle_stroke(centre, r + 1.5, Stroke::new(2.0, t.accent));
            }
        }
        if enabled {
            response = response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        }

        let label = self.text.text().to_string();
        response.widget_info(|| WidgetInfo::slider(enabled, value, &label));
        let keep = self.keep_range();
        let step = self.step;
        let percent = self.percent;
        ui.ctx().accesskit_node_builder(response.id, |node| {
            use accesskit::Action;
            node.set_min_numeric_value(*map_range(&self.range).start());
            node.set_max_numeric_value(*map_range(&self.range).end());
            // A percentage is read out as the field shows it ("45 %", not "0.45").
            if percent {
                node.set_value(format!("{:.0} %", value * 100.0));
            }
            if let Some(step) = step {
                node.set_numeric_value_step(step);
            }
            node.add_action(Action::SetValue);
            if value < *keep.end() {
                node.add_action(Action::Increment);
            }
            if value > *keep.start() {
                node.add_action(Action::Decrement);
            }
        });
        let slider = response.clone();

        let field = if self.show_value {
            let field = self.field_ui(ui, &map, span, height);
            if field.gained_focus() || field.has_focus() || field.lost_focus() {
                response = field.union(response);
            } else {
                response = response.union(field.clone());
            }
            Some(field)
        } else {
            None
        };

        if let Some(l) = lead {
            slider.labelled_by(l);
            if let Some(f) = field {
                f.labelled_by(l);
            }
        } else if !self.text.is_empty() {
            let l =
                ui.add(egui::Label::new(self.text.clone()).wrap_mode(egui::TextWrapMode::Extend));
            slider.labelled_by(l.id);
            if let Some(f) = field {
                f.labelled_by(l.id);
            }
        }
        response
    }

    /// The number field: a framed number that can be dragged or clicked to type a value.
    fn field_ui(&mut self, ui: &mut Ui, map: &Mapping, span: f32, height: f32) -> Response {
        let value = self.get();
        // Change per point of dragging: what one point of the track is worth here.
        let place = map.place(value);
        let speed = (map.value(place + 0.5 / f64::from(span))
            - map.value(place - 0.5 / f64::from(span)))
        .abs()
        .max(self.step.unwrap_or(0.0))
        .max(1e-6);
        // A percentage field edits the value times 100 in whole per cent.
        let k = if self.percent { 100.0 } else { 1.0 };
        let keep = self.keep_range();
        let keep = (*keep.start() * k)..=(*keep.end() * k);
        let speed = speed * k;
        let mut v = value * k;
        let (min_d, max_d) = if self.percent {
            (0, Some(0))
        } else {
            (self.min_decimals, self.max_decimals)
        };
        let (prefix, suffix) = (self.prefix.clone(), self.suffix.clone());
        let trim = self.trim;
        let fw = self.field_w();
        let response = ui
            .scope(|ui| {
                ui.style_mut().spacing.interact_size = vec2(fw, height);
                ui.add_sized(vec2(fw, height), |ui: &mut Ui| {
                    crate::theme::field(
                        ui,
                        // A typed value counts once, at Enter or when the field lets go of the
                        // keyboard: callers that record an undo step per change would otherwise
                        // record one per keystroke ("5" before "50").
                        {
                            let drag = egui::DragValue::new(&mut v)
                                .update_while_editing(false)
                                .speed(speed)
                                .range(keep)
                                .min_decimals(min_d)
                                .max_decimals_opt(max_d)
                                .prefix(prefix)
                                .suffix(suffix);
                            if trim {
                                drag.custom_formatter(move |n, shown| {
                                    egui::emath::format_with_decimals_in_range(
                                        n,
                                        min_d.min(*shown.end())..=*shown.end(),
                                    )
                                })
                            } else {
                                drag
                            }
                        },
                    )
                })
            })
            .inner;
        if v != value * k {
            self.set(v / k);
        }
        response
    }
}

fn map_range(r: &RangeInclusive<f64>) -> RangeInclusive<f64> {
    let (a, b) = (*r.start(), *r.end());
    a.min(b)..=a.max(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    struct Run {
        ctx: Context,
    }

    impl Run {
        fn new() -> Self {
            let ctx = Context::default();
            crate::theme::apply(&ctx, crate::theme::Mode::Dark);
            Self { ctx }
        }

        /// One frame with `events`; returns the slider's response rect and changed flag.
        fn frame(
            &self,
            events: Vec<Event>,
            body: &mut dyn FnMut(&mut Ui) -> Response,
        ) -> (Rect, bool, Vec<egui::Shape>) {
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 200.0))),
                events,
                ..Default::default()
            };
            let mut rect = Rect::NOTHING;
            let mut changed = false;
            let mut out = self.ctx.run_ui(raw, |ui| {
                let r = body(ui);
                rect = r.rect;
                changed = r.changed();
            });
            out.textures_delta.clear();
            let shapes = out.shapes.into_iter().map(|c| c.shape).collect();
            (rect, changed, shapes)
        }
    }

    fn press(at: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn a_power_curve_gives_the_low_end_more_track_and_goes_both_ways() {
        let m = Mapping::new(0.0, 100.0, false, None).with_power(2.0);
        assert!(
            (m.place(25.0) - 0.5).abs() < 1e-9,
            "a quarter of the range in half the track"
        );
        assert!((m.value(0.5) - 25.0).abs() < 1e-9);
        assert_eq!(m.place(0.0), 0.0);
        assert_eq!(m.place(100.0), 1.0);
        for t in [0.0, 0.1, 0.37, 0.9, 1.0] {
            assert!((m.place(m.value(t)) - t).abs() < 1e-9);
        }
        // Over a range that starts below zero the curve starts at the range start.
        let s = Mapping::new(-20.0, 200.0, false, None).with_power(2.0);
        assert!((s.value(0.0) + 20.0).abs() < 1e-9);
        assert!((s.value(1.0) - 200.0).abs() < 1e-9);
        // A log track ignores the curve; hostile exponents change nothing.
        let l = Mapping::new(1.0, 1000.0, true, None).with_power(3.0);
        assert!((l.place(10.0) - 1.0 / 3.0).abs() < 1e-9);
        let h = Mapping::new(0.0, 10.0, false, None).with_power(f64::NAN);
        assert_eq!(h.place(5.0), 0.5);
        for v in [f64::NAN, f64::INFINITY, -1e300, 1e300] {
            let p = s.place(v);
            assert!((0.0..=1.0).contains(&p));
        }
    }

    #[test]
    fn linear_and_logarithmic_mapping_go_both_ways() {
        let m = Mapping::new(0.0, 200.0, false, None);
        assert_eq!(m.place(50.0), 0.25);
        assert_eq!(m.value(0.25), 50.0);
        let l = Mapping::new(1.0, 1000.0, true, None);
        assert!((l.place(10.0) - 1.0 / 3.0).abs() < 1e-9);
        assert!((l.value(2.0 / 3.0) - 100.0).abs() < 1e-6);
        // A logarithmic range that starts at zero: the left end is zero, the rest is a log.
        let z = Mapping::new(0.0, 100.0, true, None);
        assert_eq!(z.value(0.0), 0.0);
        assert_eq!(z.place(0.0), 0.0);
        assert!((z.value(0.5) - 1.0).abs() < 1e-9);
        assert!((z.place(z.value(0.7)) - 0.7).abs() < 1e-9);
        // Hostile numbers never leave the track.
        for m in [
            m,
            l,
            z,
            Mapping::new(5.0, 5.0, true, None),
            Mapping::new(3.0, 1.0, false, None),
        ] {
            for v in [f64::NAN, f64::INFINITY, -1e300, 1e300] {
                let p = m.place(v);
                assert!((0.0..=1.0).contains(&p), "{m:?} {v}");
            }
            assert!(m.value(f64::NAN).is_finite());
        }
    }

    #[test]
    fn a_slider_draws_a_track_a_fill_a_thumb_and_a_number_field() {
        let run = Run::new();
        let mut v = 0.5f32;
        let (rect, _, shapes) = run.frame(vec![], &mut |ui| {
            ui.add(Slider::new(&mut v, 0.0..=1.0).suffix(" px"))
        });
        assert!(rect.height() >= HEIGHT - 0.5, "{rect:?}");
        let t = tokens();
        let mut rects = Vec::new();
        let mut circles = 0;
        let mut texts = Vec::new();
        fn walk(
            s: &egui::Shape,
            rects: &mut Vec<egui::epaint::RectShape>,
            circles: &mut usize,
            texts: &mut Vec<String>,
        ) {
            match s {
                egui::Shape::Rect(r) => rects.push(r.clone()),
                egui::Shape::Circle(_) => *circles += 1,
                egui::Shape::Text(tx) => texts.push(tx.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, rects, circles, texts)),
                _ => {}
            }
        }
        for s in &shapes {
            walk(s, &mut rects, &mut circles, &mut texts);
        }
        let fill = rects
            .iter()
            .find(|r| r.fill == t.accent)
            .expect("an accent fill on the left");
        let rail = rects
            .iter()
            .find(|r| r.fill == t.hover || r.fill == t.pearl)
            .expect("a track");
        assert!(fill.rect.left() <= rail.rect.left() + 0.5);
        let half = rail.rect.left() + rail.rect.width() / 2.0;
        assert!(
            (fill.rect.right() - half).abs() < THUMB / 2.0 + 1.0,
            "fill ends at the value"
        );
        assert!(circles >= 1, "a thumb");
        assert!(
            texts.iter().any(|s| s.contains("0.5")) && texts.iter().any(|s| s.contains("px")),
            "{texts:?}"
        );
        assert!(
            rects.iter().any(|r| r.fill == t.input),
            "a framed number field"
        );
    }

    #[test]
    fn dragging_the_track_sets_the_value_and_reports_a_change() {
        let run = Run::new();
        let mut v = 0.0f64;
        let mut body = |ui: &mut Ui| ui.add(Slider::new(&mut v, 0.0..=100.0).width(200.0));
        let (rect, _, _) = run.frame(vec![], &mut body);
        let track_right = rect.left() + 200.0;
        let at = egui::pos2(track_right - THUMB / 2.0, rect.center().y);
        run.frame(vec![Event::PointerMoved(at)], &mut body);
        let (_, changed, _) = run.frame(vec![press(at, true)], &mut body);
        run.frame(vec![press(at, false)], &mut body);
        drop(body);
        assert_eq!(v, 100.0);
        assert!(changed);
    }

    #[test]
    fn values_are_clamped_to_the_range_and_integers_stay_whole() {
        let run = Run::new();
        let mut v = 500.0f32;
        run.frame(vec![], &mut |ui| ui.add(Slider::new(&mut v, 0.0..=100.0)));
        assert_eq!(v, 100.0);
        let mut n = -3i32;
        run.frame(vec![], &mut |ui| ui.add(Slider::new(&mut n, 0..=10)));
        assert_eq!(n, 0);
        let mut nan = f32::NAN;
        run.frame(vec![], &mut |ui| ui.add(Slider::new(&mut nan, 1.0..=2.0)));
        assert_eq!(nan, 1.0);
        // A wider field range keeps a typed value past the track's end.
        let mut size = 900.0f32;
        run.frame(vec![], &mut |ui| {
            ui.add(Slider::new(&mut size, 4.0..=400.0).field_range(4.0..=2000.0))
        });
        assert_eq!(size, 900.0);
    }

    #[test]
    fn typing_in_the_number_field_sets_the_value_and_clamps_it() {
        let run = Run::new();
        let mut v = 10.0f32;
        let mut body = |ui: &mut Ui| ui.add(Slider::new(&mut v, 0.0..=50.0).width(120.0));
        let (rect, _, _) = run.frame(vec![], &mut body);
        // The field sits right of the 120 point track.
        let at = egui::pos2(
            rect.left() + 120.0 + 6.0 + FIELD_WIDTH / 2.0,
            rect.center().y,
        );
        run.frame(vec![Event::PointerMoved(at)], &mut body);
        run.frame(vec![press(at, true)], &mut body);
        run.frame(vec![press(at, false)], &mut body);
        run.frame(vec![], &mut body);
        let key = |key: Key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        run.frame(vec![Event::Text("75".into()), key(Key::Enter)], &mut body);
        run.frame(vec![], &mut body);
        drop(body);
        assert_eq!(v, 50.0, "75 typed into a 0..50 slider is clamped");
    }

    #[test]
    fn arrow_keys_step_one_percent_and_shift_ten() {
        let run = Run::new();
        let mut v = 50.0f64;
        let mut body = |ui: &mut Ui| {
            let r = ui.add(Slider::new(&mut v, 0.0..=100.0).show_value(false));
            r.request_focus();
            r
        };
        run.frame(vec![], &mut body);
        run.frame(vec![], &mut body);
        let key = |key: Key, shift: bool| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            },
        };
        run.frame(vec![key(Key::ArrowRight, false)], &mut body);
        run.frame(vec![key(Key::ArrowLeft, true)], &mut body);
        drop(body);
        assert!((v - 41.0).abs() < 1e-6, "{v}");
    }
}
