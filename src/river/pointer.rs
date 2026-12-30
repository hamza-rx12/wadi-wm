//! One operation at a time, matching the shared desktop selection.
use super::{State, protocol::river_seat_v1::RiverSeatV1};
use std::time::Instant;
pub(super) use wadi::desktop::DragKind as Kind;
use wadi::{desktop::Edges, layout::WindowId, wm::Event};
use wayland_client::Proxy;

pub(super) fn resize(edges: super::protocol::river_window_v1::Edges) -> Kind {
    use super::protocol::river_window_v1::Edges as Wire;
    Kind::Resize(Edges {
        left: edges.contains(Wire::Left),
        right: edges.contains(Wire::Right),
        top: edges.contains(Wire::Top),
        bottom: edges.contains(Wire::Bottom),
    })
}

pub(super) struct Request {
    pub seat: RiverSeatV1,
    pub id: WindowId,
    pub kind: Kind,
}

pub(super) struct Drag {
    pub request: Request,
    pub delta: Option<(i32, i32)>,
    pub released: bool,
}

impl State {
    fn end_pointer(&self, request: &Request, cancelled: bool) {
        if request.seat.is_alive() {
            request.seat.op_end();
        }
        if let Kind::Resize(_) = request.kind
            && let Some(w) = self.windows.get(&request.id)
        {
            w.proxy.inform_resize_end();
        }
        if self.trace {
            diagnostic!("pointer end {:?} cancelled={cancelled}", request.id);
        }
    }

    pub(super) fn cancel_pointer(&mut self) {
        self.drag_request = None;
        if let Some(drag) = self.drag.take() {
            self.end_pointer(&drag.request, true);
        }
    }

    pub(super) fn pointer_input(&mut self, motion_frame: Option<Instant>) {
        if let Some(mut drag) = self.drag.take() {
            let cancelled = self.locked
                || self.stopping
                || !drag.request.seat.is_alive()
                || !self.engine.dragging(drag.request.id)
                || self.fullscreen.is_some()
                || self.replacement.is_some();
            if !cancelled && let Some(delta) = drag.delta.take() {
                self.input(Event::Drag {
                    id: drag.request.id,
                    delta,
                });
            }
            if cancelled || drag.released {
                self.input(Event::EndDrag(drag.request.id));
                self.end_pointer(&drag.request, cancelled);
            } else {
                self.drag = Some(drag);
            }
        }
        let Some(request) = self.drag_request.take() else {
            return;
        };
        if self.locked
            || self.stopping
            || self.fullscreen.is_some()
            || self.drag.is_some()
            || !request.seat.is_alive()
        {
            return;
        }
        let Some(window) = self.windows.get(&request.id) else {
            return;
        };
        let Some(slot) = window.slot else {
            return;
        };
        // Reproduce the last frame sent to River. Sampling at button
        // dispatch would advance the animation under a stationary pointer.
        let slot = match (window.motion, motion_frame) {
            (Some(motion), Some(at)) => motion.sample(slot, at).0,
            _ => slot,
        };
        self.input(Event::BeginDrag {
            sample: slot,
            moving: window.motion.is_some(),
            kind: request.kind,
            // River does not tell where the pointer is.
            grip: (slot.width / 2, slot.height / 2),
        });
        if self.engine.failed() || !self.engine.dragging(request.id) {
            return;
        }
        let Some(window) = self.windows.get(&request.id) else {
            return;
        };
        if let Kind::Resize(_) = request.kind {
            window.proxy.inform_resize_start();
        }
        if self.trace {
            diagnostic!("pointer start {:?} {:?}", request.id, request.kind);
        }
        request.seat.op_start_pointer();
        self.drag = Some(Drag {
            request,
            delta: None,
            released: false,
        });
    }
}
