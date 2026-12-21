//! One operation at a time, matching the shared desktop selection.
use super::{State, protocol::river_seat_v1::RiverSeatV1};
use std::time::Instant;
pub(super) use wadi::desktop::DragKind as Kind;
use wadi::{
    desktop::{self, Edges},
    layout::WindowId,
};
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
    operation: desktop::Drag,
    pub delta: Option<(i32, i32)>,
    pub released: bool,
}

impl State {
    pub(super) fn pointer_input(&mut self, motion_frame: Option<Instant>) {
        if let Some(mut drag) = self.drag.take() {
            let cancelled = self.locked
                || self.stopping
                || !drag.request.seat.is_alive()
                || !self.desktop.drag_valid(&drag.operation)
                || self.fullscreen.is_some()
                || self.replacement.is_some();
            if !cancelled
                && let Some(delta) = drag.delta.take()
                && let Some(slot) = self.windows.get(&drag.request.id).and_then(|w| w.slot)
            {
                let area = self
                    .outputs
                    .iter()
                    .find(|o| Some(o.key) == self.desktop.active_output())
                    .and_then(super::Output::work_area);
                self.dirty |= self.desktop.drag_motion(
                    &mut drag.operation,
                    slot,
                    delta,
                    area,
                    self.hints.get(&slot.id).copied().unwrap_or_default(),
                    self.config.layout.border,
                );
            }
            if cancelled || drag.released {
                let request = &drag.request;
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
        let Some((operation, changed)) =
            self.desktop
                .begin_drag(slot, window.motion.is_some(), request.kind)
        else {
            return;
        };
        self.dirty |= changed;
        if let Kind::Resize(_) = request.kind {
            window.proxy.inform_resize_start();
        }
        if self.trace {
            diagnostic!("pointer start {:?} {:?}", request.id, request.kind);
        }
        request.seat.op_start_pointer();
        self.drag = Some(Drag {
            request,
            operation,
            delta: None,
            released: false,
        });
    }
}
