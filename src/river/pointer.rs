//! One operation at a time, matching the shared desktop selection.
use super::{
    State,
    protocol::{river_seat_v1::RiverSeatV1, river_window_v1::Edges},
};
use std::time::Instant;
use wadi::{
    desktop::OutputId,
    layout::{Rect, Size, SizeHints, WindowId},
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
    original: Option<Rect>,
    output: Option<OutputId>,
    number: u32,
    pub delta: Option<(i32, i32)>,
    pub released: bool,
}

fn resize_rect(
    original: Rect,
    edges: Edges,
    dx: i32,
    dy: i32,
    floating: Option<(Rect, SizeHints, i32)>,
) -> Rect {
    let mut rect = original;
    if edges.contains(Edges::Left) {
        rect.width = original.width.saturating_sub(dx).max(32);
    } else if edges.contains(Edges::Right) {
        rect.width = original.width.saturating_add(dx).max(32);
    }
    if edges.contains(Edges::Top) {
        rect.height = original.height.saturating_sub(dy).max(32);
    } else if edges.contains(Edges::Bottom) {
        rect.height = original.height.saturating_add(dy).max(32);
    }
    if let Some((mut area, hints, border)) = floating {
        // Keep the opposite edge anchored even when the pointer goes past
        // a size limit or the work area boundary. Origins are output-local.
        area.width = if edges.contains(Edges::Left) {
            original.x.saturating_add(original.width).min(area.width)
        } else {
            area.width.saturating_sub(original.x)
        };
        area.height = if edges.contains(Edges::Top) {
            original.y.saturating_add(original.height).min(area.height)
        } else {
            area.height.saturating_sub(original.y)
        };
        (rect.width, rect.height) = hints.fit(rect.width, rect.height, area, border);
    }
    if edges.contains(Edges::Left) {
        rect.x = original.x.saturating_add(original.width - rect.width);
    }
    if edges.contains(Edges::Top) {
        rect.y = original.y.saturating_add(original.height - rect.height);
    }
    rect
}

impl State {
    pub(super) fn pointer_input(&mut self, motion_frame: Option<Instant>) {
        if let Some(mut drag) = self.drag.take() {
            let cancelled = self.locked
                || self.stopping
                || !drag.request.seat.is_alive()
                || self.desktop.focused() != Some(drag.request.id)
                || self.desktop.active_output() != drag.output
                || self.desktop.number() != drag.number
                || self.fullscreen.is_some()
                || self.replacement.is_some();
            if !cancelled && let Some((dx, dy)) = drag.delta.take() {
                self.drag_motion(&mut drag, dx, dy);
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
        let Some(original) = slot.local_rect() else {
            return;
        };
        self.dirty |= self.desktop.focus(request.id);
        if self.desktop.focused() != Some(request.id) {
            return;
        }
        if window.motion.is_some() {
            if slot.floating {
                self.desktop.set_position(original.x, original.y);
            }
            self.dirty = true;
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
            original: None,
            output: self.desktop.active_output(),
            number: self.desktop.number(),
            delta: None,
            released: false,
        });
    }

    fn drag_motion(&mut self, drag: &mut Drag, dx: i32, dy: i32) {
        let id = drag.request.id;
        let Some(slot) = self.windows.get(&id).and_then(|w| w.slot) else {
            return;
        };
        // Detaching a clipped tile can constrain it to the work area.
        // Anchor River's cumulative deltas to the resulting rectangle.
        let Some(r) = drag.original.or_else(|| slot.local_rect()) else {
            return;
        };
        drag.original = Some(r);
        match drag.request.kind {
            Kind::Move => {
                self.dirty |= self
                    .desktop
                    .set_position(r.x.saturating_add(dx), r.y.saturating_add(dy))
            }
            Kind::Resize(edges) => {
                let bounds = if slot.floating {
                    let Some(area) = self
                        .outputs
                        .iter()
                        .find(|o| Some(o.key) == drag.output)
                        .and_then(super::Output::work_area)
                    else {
                        return;
                    };
                    let hints = self.hints.get(&id).copied().unwrap_or_default();
                    Some((area, hints, self.config.layout.border))
                } else {
                    None
                };
                let rect = resize_rect(r, edges, dx, dy, bounds);
                if slot.floating && slot.local_rect() == Some(rect) {
                    return;
                }
                if edges.intersects(Edges::Left | Edges::Right) {
                    self.dirty |= self.desktop.set_width(Some(Size::Pixels(rect.width)));
                }
                if edges.intersects(Edges::Top | Edges::Bottom) {
                    self.dirty |= self.desktop.set_height(Some(Size::Pixels(rect.height)));
                }
                self.dirty |= self.desktop.set_position(rect.x, rect.y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leading_edge_keeps_opposite_side_fixed_even_at_minimum() {
        let original = Rect {
            x: 100,
            y: 80,
            width: 200,
            height: 180,
        };
        let horizontal = |edges, dx| {
            let r = resize_rect(original, edges, dx, 0, None);
            (r.x, r.width)
        };
        assert_eq!(horizontal(Edges::Left, 40), (140, 160));
        assert_eq!(horizontal(Edges::Left, i32::MAX), (268, 32));
        assert_eq!(horizontal(Edges::Right, -20), (100, 180));

        let area = Rect {
            x: -400,
            y: 0,
            width: 400,
            height: 300,
        };
        let hints = SizeHints {
            min_width: 160,
            min_height: 100,
            max_width: 220,
            max_height: 0,
        };
        let drag =
            |edges, delta| resize_rect(original, edges, delta, delta, Some((area, hints, 2)));
        let edges = Edges::Left | Edges::Top;
        assert_eq!(
            drag(edges, i32::MAX),
            Rect {
                x: 136,
                y: 156,
                width: 164,
                height: 104
            }
        );
        assert_eq!(
            drag(edges, i32::MIN),
            Rect {
                x: 76,
                y: 0,
                width: 224,
                height: 260
            }
        );
        assert_eq!(
            drag(Edges::Right | Edges::Bottom, i32::MAX),
            Rect {
                width: 224,
                height: 220,
                ..original
            }
        );
    }
}
