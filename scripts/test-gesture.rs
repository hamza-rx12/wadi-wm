//! Report the touchpad gestures and finger scrolling that an app receives.
use super::Client;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop, globals::GlobalList,
    protocol::wl_pointer,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_hold_v1::{self as hold, ZwpPointerGestureHoldV1},
    zwp_pointer_gesture_pinch_v1::{self as pinch, ZwpPointerGesturePinchV1},
    zwp_pointer_gesture_swipe_v1::{self as swipe, ZwpPointerGestureSwipeV1},
    zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};

delegate_noop!(Client: ZwpPointerGesturesV1);

#[derive(Default)]
pub(super) struct Gestures {
    travel: (f64, f64),
    scale: f64,
    scroll: (f64, f64),
    finger: bool,
    inverted: bool,
}

pub(super) fn listen(
    globals: &GlobalList,
    pointer: &wl_pointer::WlPointer,
    qh: &QueueHandle<Client>,
) {
    if let Ok(manager) = globals.bind::<ZwpPointerGesturesV1, _, _>(qh, 3..=3, ()) {
        manager.get_swipe_gesture(pointer, qh, ());
        manager.get_pinch_gesture(pointer, qh, ());
        manager.get_hold_gesture(pointer, qh, ());
    }
}

impl Gestures {
    pub fn pointer(&mut self, event: &wl_pointer::Event) {
        use wl_pointer::{Axis, AxisRelativeDirection, AxisSource, Event};
        match event {
            Event::AxisSource { axis_source } => {
                self.finger = *axis_source == WEnum::Value(AxisSource::Finger)
            }
            Event::AxisRelativeDirection { direction, .. } => {
                self.inverted = *direction == WEnum::Value(AxisRelativeDirection::Inverted)
            }
            Event::Axis { axis, value, .. } if self.finger => {
                if *axis == WEnum::Value(Axis::VerticalScroll) {
                    self.scroll.1 += value;
                } else {
                    self.scroll.0 += value;
                }
            }
            Event::AxisStop { .. } if self.scroll != (0., 0.) => {
                let (x, y) = std::mem::take(&mut self.scroll);
                println!("scroll {x:.0} {y:.0} {}", self.inverted);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGestureSwipeV1,
        event: swipe::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let gestures = &mut state.input.gestures;
        match event {
            swipe::Event::Begin { fingers, .. } => {
                gestures.travel = (0., 0.);
                println!("swipe begin {fingers}");
            }
            swipe::Event::Update { dx, dy, .. } => {
                gestures.travel.0 += dx;
                gestures.travel.1 += dy;
            }
            swipe::Event::End { cancelled, .. } => {
                let (x, y) = gestures.travel;
                println!("swipe end {} {x:.0} {y:.0}", cancelled != 0);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: pinch::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            pinch::Event::Begin { fingers, .. } => println!("pinch begin {fingers}"),
            pinch::Event::Update { scale, .. } => state.input.gestures.scale = scale,
            pinch::Event::End { cancelled, .. } => {
                println!(
                    "pinch end {} {:.2}",
                    cancelled != 0,
                    state.input.gestures.scale
                )
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureHoldV1, ()> for Client {
    fn event(
        _: &mut Self,
        _: &ZwpPointerGestureHoldV1,
        event: hold::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            hold::Event::Begin { fingers, .. } => println!("hold begin {fingers}"),
            hold::Event::End { cancelled, .. } => println!("hold end {}", cancelled != 0),
            _ => {}
        }
    }
}
