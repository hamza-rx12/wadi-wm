//! One operation at a time, matching the shared desktop selection.
use super::{
    State,
    protocol::{river_seat_v1::RiverSeatV1, river_window_v1::Edges},
};
use wadi::{
    desktop::OutputId,
    layout::{Rect, Size, WindowId},
};
use wayland_client::Proxy;

#[derive(Debug, Copy, Clone)]
pub(super) enum Kind {
    Move,
    Resize(Edges),
}

pub(super) struct Request {
    pub seat: RiverSeatV1,
    pub id: WindowId,
    pub kind: Kind,
}

pub(super) struct Drag {
    pub request: Request,
    original: Rect,
    output: Option<OutputId>,
    number: u32,
    pub delta: Option<(i32, i32)>,
    pub released: bool,
}

fn resize_axis(start: i32, length: i32, delta: i32, leading: bool) -> (i32, i32) {
    let target = if leading {
        length.saturating_sub(delta)
    } else {
        length.saturating_add(delta)
    }
    .max(32);
    let origin = if leading {
        start.saturating_add(length - target)
    } else {
        start
    };
    (origin, target)
}

impl State {
    pub(super) fn pointer_input(&mut self) {
        if let Some(mut drag) = self.drag.take() {
            let request = &drag.request;
            let cancelled = self.locked
                || self.stopping
                || !request.seat.is_alive()
                || self.desktop.focused() != Some(request.id)
                || self.desktop.active_output() != drag.output
                || self.desktop.number() != drag.number
                || self.fullscreen.is_some()
                || self.replacement.is_some();
            if !cancelled && let Some((dx, dy)) = drag.delta.take() {
                self.drag_motion(&drag, dx, dy);
            }
            if cancelled || drag.released {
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
        let Some(original) = slot.local_rect() else {
            return;
        };
        self.dirty |= self.desktop.focus(request.id);
        if self.desktop.focused() != Some(request.id) {
            return;
        }
        match request.kind {
            Kind::Move if !slot.floating => {
                self.desktop.toggle_floating();
                self.desktop.set_width(Some(Size::Pixels(original.width)));
                self.desktop.set_height(Some(Size::Pixels(original.height)));
                self.desktop.set_position(original.x, original.y);
                self.dirty = true;
            }
            Kind::Resize(_) => window.proxy.inform_resize_start(),
            _ => {}
        }
        if self.trace {
            diagnostic!("pointer start {:?} {:?}", request.id, request.kind);
        }
        request.seat.op_start_pointer();
        self.drag = Some(Drag {
            request,
            original,
            output: self.desktop.active_output(),
            number: self.desktop.number(),
            delta: None,
            released: false,
        });
    }

    fn drag_motion(&mut self, drag: &Drag, dx: i32, dy: i32) {
        let r = drag.original;
        match drag.request.kind {
            Kind::Move => {
                self.dirty |= self
                    .desktop
                    .set_position(r.x.saturating_add(dx), r.y.saturating_add(dy))
            }
            Kind::Resize(edges) => {
                let mut x = r.x;
                let mut y = r.y;
                if edges.intersects(Edges::Left | Edges::Right) {
                    let (left, width) = resize_axis(r.x, r.width, dx, edges.contains(Edges::Left));
                    x = left;
                    self.dirty |= self.desktop.set_width(Some(Size::Pixels(width)));
                }
                if edges.intersects(Edges::Top | Edges::Bottom) {
                    let (top, height) = resize_axis(r.y, r.height, dy, edges.contains(Edges::Top));
                    y = top;
                    self.dirty |= self.desktop.set_height(Some(Size::Pixels(height)));
                }
                self.dirty |= self.desktop.set_position(x, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leading_edge_keeps_opposite_side_fixed_even_at_minimum() {
        assert_eq!(resize_axis(100, 200, 40, true), (140, 160));
        assert_eq!(resize_axis(100, 200, i32::MAX, true), (268, 32));
        assert_eq!(resize_axis(100, 200, -20, false), (100, 180));
    }
}
