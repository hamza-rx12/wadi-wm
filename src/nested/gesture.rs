//! Touchpad settings, and swipes that act like shortcuts. A bound swipe never
//! reaches an app. Every other gesture does.
use super::Host;
use crate::{config, input::Key};
use smithay::{
    backend::input::{
        GestureBeginEvent as _, GestureEndEvent as _, GesturePinchUpdateEvent as _,
        GestureSwipeUpdateEvent as _, InputBackend, InputEvent,
    },
    input::pointer::{
        GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
        GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent,
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};
use wadi::layout::Direction;

/// Distances in the pixels that the same movement would move the pointer.
const DECIDE: f64 = 16.;
const FIRST: f64 = 80.;
const AGAIN: f64 = 160.;

/// A swipe that some binding wants. It keeps the axis it started on.
pub(super) struct Swipe {
    fingers: u32,
    travel: Point<f64, Logical>,
    horizontal: Option<bool>,
    /// Where on its axis the last action happened.
    mark: Option<f64>,
}

impl Swipe {
    fn new(fingers: u32) -> Self {
        Self {
            fingers,
            travel: Point::default(),
            horizontal: None,
            mark: None,
        }
    }

    /// The direction of the next action, and whether it is the first.
    fn advance(&mut self, delta: Point<f64, Logical>) -> Option<(Direction, bool)> {
        self.travel += delta;
        let Point { x, y, .. } = self.travel;
        if self.horizontal.is_none() && x.abs().max(y.abs()) >= DECIDE {
            self.horizontal = Some(x.abs() > y.abs());
        }
        let horizontal = self.horizontal?;
        let at = if horizontal { x } else { y };
        let first = self.mark.is_none();
        let distance = at - self.mark.unwrap_or(0.);
        if distance.abs() < if first { FIRST } else { AGAIN } {
            return None;
        }
        self.mark = Some(at);
        let direction = match (horizontal, distance > 0.) {
            (true, true) => Direction::Right,
            (true, false) => Direction::Left,
            (false, true) => Direction::Down,
            (false, false) => Direction::Up,
        };
        Some((direction, first))
    }
}

#[derive(Default)]
pub(super) struct Touchpads {
    settings: config::Touchpad,
    #[cfg(feature = "direct-input")]
    devices: Vec<smithay::reexports::input::Device>,
}

impl Touchpads {
    /// Factor for scrolling with fingers. In a window the parent decides.
    pub fn scroll_speed(&self) -> f64 {
        #[cfg(feature = "direct-input")]
        if !self.devices.is_empty() {
            return f64::from(self.settings.scroll_speed.unwrap_or(1000)) / 1000.;
        }
        1.
    }

    #[cfg(feature = "direct-input")]
    pub fn added(&mut self, mut device: smithay::reexports::input::Device) {
        // Only touchpads can tap. Mice keep their own settings.
        if device.config_tap_finger_count() > 0 {
            configure(&mut device, &self.settings);
            self.devices.push(device);
        }
    }

    #[cfg(feature = "direct-input")]
    pub fn removed(&mut self, device: &smithay::reexports::input::Device) {
        self.devices.retain(|d| d != device);
    }

    #[cfg(feature = "direct-input")]
    pub fn disconnect(&mut self) {
        self.devices.clear();
    }
}

/// An absent setting returns to the default of the device, except tapping. A touchpad that
/// lacks a feature refuses it, which leaves that feature as it is.
#[cfg(feature = "direct-input")]
fn configure(device: &mut smithay::reexports::input::Device, new: &config::Touchpad) {
    use smithay::reexports::input::ClickMethod;
    let natural = new
        .natural_scroll
        .unwrap_or_else(|| device.config_scroll_default_natural_scroll_enabled());
    // Libinput leaves this off, but people expect it on a touchpad.
    let tap = new.tap.unwrap_or(true);
    let typing = new
        .disable_while_typing
        .unwrap_or_else(|| device.config_dwt_default_enabled());
    let speed = new.speed.map_or_else(
        || device.config_accel_default_speed(),
        |speed| f64::from(speed) / 1000.,
    );
    let click = match new.clickfinger {
        Some(true) => Some(ClickMethod::Clickfinger),
        Some(false) => Some(ClickMethod::ButtonAreas),
        None => device.config_click_default_method(),
    };
    let _ = device.config_scroll_set_natural_scroll_enabled(natural);
    let _ = device.config_tap_set_enabled(tap);
    let _ = device.config_dwt_set_enabled(typing);
    let _ = device.config_accel_set_speed(speed);
    if let Some(click) = click {
        let _ = device.config_click_set_method(click);
    }
}

impl Host {
    pub(super) fn apply_touchpad(&mut self) {
        let Some(new) = self.engine.touchpad.take() else {
            return;
        };
        // This arrives with every new configuration, which may bind swipes
        // differently. The fingers must lift before the next one counts.
        self.swipe = None;
        #[cfg(feature = "direct-input")]
        if new != self.touchpad.settings {
            for device in &mut self.touchpad.devices {
                configure(device, &new);
            }
        }
        self.touchpad.settings = new;
    }

    pub(super) fn swipe_begin(&mut self, fingers: u32, time: u32) {
        self.swipe = None;
        if !self.gestures_allowed() {
            return;
        }
        use Direction::*;
        if self.screen.is_none()
            && [Left, Right, Up, Down]
                .iter()
                .any(|&d| self.engine.keys.contains_key(&Key::swipe(fingers, d)))
        {
            self.swipe = Some(Swipe::new(fingers));
            return;
        }
        let event = GestureSwipeBeginEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time,
            fingers,
        };
        let pointer = self.pointer.handle.clone();
        pointer.gesture_swipe_begin(self, &event);
        pointer.frame(self);
    }

    pub(super) fn swipe_update(&mut self, delta: Point<f64, Logical>, time: u32) {
        let Some(swipe) = &mut self.swipe else {
            // Nothing is sent unless the app also saw this gesture begin.
            let pointer = self.pointer.handle.clone();
            pointer.gesture_swipe_update(self, &GestureSwipeUpdateEvent { time, delta });
            pointer.frame(self);
            return;
        };
        let Some((direction, first)) = swipe.advance(delta) else {
            return;
        };
        let key = Key::swipe(swipe.fingers, direction);
        let binding = self.engine.keys.get(&key);
        if let Some(binding) = binding.filter(|b| first || b.repeating).cloned() {
            self.run_shortcut(&binding.shortcut);
        }
    }

    pub(super) fn swipe_end(&mut self, cancelled: bool, time: u32) {
        if self.swipe.take().is_none() {
            let event = GestureSwipeEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time,
                cancelled,
            };
            let pointer = self.pointer.handle.clone();
            pointer.gesture_swipe_end(self, &event);
            pointer.frame(self);
        }
    }

    fn gestures_allowed(&self) -> bool {
        self.active && self.managed() && self.pointer.idle()
    }

    /// Pinches and resting fingers have no bindings. Apps get all of them.
    pub(super) fn gesture<B: InputBackend>(&mut self, input: InputEvent<B>) {
        use smithay::backend::input::Event as _;
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.pointer.handle.clone();
        match input {
            InputEvent::GestureSwipeBegin { event } => {
                return self.swipe_begin(event.fingers(), event.time_msec());
            }
            InputEvent::GestureSwipeUpdate { event } => {
                return self.swipe_update(event.delta(), event.time_msec());
            }
            InputEvent::GestureSwipeEnd { event } => {
                return self.swipe_end(event.cancelled(), event.time_msec());
            }
            InputEvent::GesturePinchBegin { event } if self.gestures_allowed() => {
                let (time, fingers) = (event.time_msec(), event.fingers());
                pointer.gesture_pinch_begin(
                    self,
                    &GesturePinchBeginEvent {
                        serial,
                        time,
                        fingers,
                    },
                );
            }
            InputEvent::GesturePinchUpdate { event } => pointer.gesture_pinch_update(
                self,
                &GesturePinchUpdateEvent {
                    time: event.time_msec(),
                    delta: event.delta(),
                    scale: event.scale(),
                    rotation: event.rotation(),
                },
            ),
            InputEvent::GesturePinchEnd { event } => pointer.gesture_pinch_end(
                self,
                &GesturePinchEndEvent {
                    serial,
                    time: event.time_msec(),
                    cancelled: event.cancelled(),
                },
            ),
            InputEvent::GestureHoldBegin { event } if self.gestures_allowed() => {
                let (time, fingers) = (event.time_msec(), event.fingers());
                pointer.gesture_hold_begin(
                    self,
                    &GestureHoldBeginEvent {
                        serial,
                        time,
                        fingers,
                    },
                );
            }
            InputEvent::GestureHoldEnd { event } => pointer.gesture_hold_end(
                self,
                &GestureHoldEndEvent {
                    serial,
                    time: event.time_msec(),
                    cancelled: event.cancelled(),
                },
            ),
            _ => return,
        }
        pointer.frame(self);
    }
}

smithay::delegate_pointer_gestures!(Host);

#[cfg(test)]
mod tests {
    use super::*;

    fn run(steps: &[(f64, f64)]) -> Vec<(Direction, bool)> {
        let mut swipe = Swipe::new(3);
        steps
            .iter()
            .filter_map(|&d| swipe.advance(d.into()))
            .collect()
    }

    #[test]
    fn a_swipe_keeps_its_axis_and_counts_distance_both_ways() {
        use Direction::*;
        assert_eq!(run(&[(10., 9.); 1]), []);
        assert_eq!(run(&[(-10., 1.); 7]), []);
        assert_eq!(run(&[(-10., 1.); 8]), [(Left, true)]);
        assert_eq!(
            run(&[(-10., 1.); 40]),
            [(Left, true), (Left, false), (Left, false)]
        );
        // Sideways first, then far down. Only the first axis counts.
        let mut path = vec![(10., 0.); 3];
        path.extend([(0., 50.); 40]);
        assert_eq!(run(&path), []);
        let mut path = vec![(0., 10.); 8];
        path.extend([(0., -10.); 16]);
        assert_eq!(run(&path), [(Down, true), (Up, false)]);
        // One event causes one action at most, however long it is.
        assert_eq!(run(&[(0., -5000.)]), [(Up, true)]);
    }
}
