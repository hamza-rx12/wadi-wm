//! Games and 3D tools capture the mouse: a lock keeps the pointer in place and
//! a confinement keeps it inside a window, while the app gets raw movement.
//! Both hold only while their window has the keyboard and the pointer, so any
//! shortcut that moves the focus also frees the mouse.
use super::{Focus, Host, Position};
use smithay::{
    input::pointer::{PointerHandle, RelativeMotionEvent},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::{
        compositor::{RegionAttributes, get_parent},
        pointer_constraints::{
            PointerConstraint, PointerConstraintsHandler, PointerConstraintsState,
            with_pointer_constraint,
        },
        relative_pointer::RelativePointerManagerState,
    },
};

/// An active constraint on the surface below the pointer.
enum Held {
    Locked,
    Confined(Option<RegionAttributes>),
}

pub(in super::super) fn offer(display: &smithay::reexports::wayland_server::DisplayHandle) {
    RelativePointerManagerState::new::<Host>(display);
    PointerConstraintsState::new::<Host>(display);
}

fn root(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

fn inside(region: Option<&RegionAttributes>, local: Position) -> bool {
    region.is_none_or(|region| region.contains(local.to_i32_floor::<i32>()))
}

/// Go as far as allowed. Stopping early would keep the pointer from reaching
/// an edge, where some games scroll.
fn reach(from: Position, to: Position, allowed: impl Fn(Position) -> bool) -> Position {
    if allowed(to) {
        return to;
    }
    let (mut good, mut step) = (from, to - from);
    for _ in 0..12 {
        step = step.downscale(2.);
        if allowed(good + step) {
            good += step;
        }
    }
    good
}

impl Host {
    fn held(&self) -> Option<(WlSurface, Held)> {
        if !self.pointer.constraints {
            return None;
        }
        let surface = self.pointer.handle.current_focus()?;
        let held = with_pointer_constraint(&surface, &self.pointer.handle, |constraint| {
            let constraint = constraint.filter(|c| c.is_active())?;
            Some(match &*constraint {
                PointerConstraint::Locked(_) => Held::Locked,
                PointerConstraint::Confined(c) => Held::Confined(c.region().cloned()),
            })
        })?;
        Some((surface, held))
    }

    /// The app keeps the pointer where it is, on this surface.
    pub(super) fn locks(&self, surface: &WlSurface) -> bool {
        matches!(self.held(), Some((held, Held::Locked)) if held == *surface)
    }

    /// Where a movement may end. None if the pointer has to stay.
    pub(super) fn constrain(&self, to: Position) -> Option<Position> {
        let Some((surface, held)) = self.held() else {
            return Some(to);
        };
        let Held::Confined(region) = held else {
            return None;
        };
        let Some(from) = self.pointer.position else {
            return Some(to);
        };
        let allowed = |at: Position| {
            self.hit(at)
                .and_then(|hit| hit.focus)
                .is_some_and(|(s, origin)| s == surface && inside(region.as_ref(), at - origin))
        };
        if !allowed(from) {
            // The window moved away. The update after this ends the capture.
            return Some(to);
        }
        // Slide along an edge.
        let across = reach(from, (to.x, from.y).into(), allowed);
        Some(reach(across, (across.x, to.y).into(), allowed))
    }

    /// Raw movement, also when the pointer itself cannot move.
    pub(super) fn send_relative(&mut self, event: &RelativeMotionEvent) {
        if !self.active || !self.managed() || self.pointer.drag.is_some() {
            return;
        }
        // It goes to the surface that has the pointer, whatever the focus here.
        let pointer = self.pointer.handle.clone();
        pointer.relative_motion(self, None, event);
    }

    fn origin(&self, surface: &WlSurface) -> Option<Position> {
        let on = |focus: &Focus| (focus.0 == *surface).then_some(focus.1);
        if let Some(origin) = self.pointer.hover.as_ref().and_then(on) {
            return Some(origin);
        }
        self.hit(self.pointer.position?)?
            .focus
            .as_ref()
            .and_then(on)
    }

    /// Call after anything that decides who may hold the pointer.
    pub(in super::super) fn update_constraint(&mut self) {
        if !self.pointer.constraints {
            return;
        }
        let Some(surface) = self.pointer.handle.current_focus() else {
            return;
        };
        let allowed = self.active
            && self.managed()
            && self.screen.is_none()
            && self.pointer.drag.is_none()
            && !self.clipboard.dragging()
            && (self.keyboard.current_focus()).is_some_and(|focus| root(&focus) == root(&surface));
        let local = self
            .pointer
            .position
            .zip(self.origin(&surface))
            .map(|(at, origin)| at - origin);
        with_pointer_constraint(&surface, &self.pointer.handle, |constraint| {
            let Some(constraint) = constraint else {
                return;
            };
            let here = local.is_some_and(|at| inside(constraint.region(), at));
            if constraint.is_active() {
                // A new region can leave a confined pointer outside, where it
                // could not move. A lock only asks for the region at first.
                let stuck = !here && matches!(*constraint, PointerConstraint::Confined(_));
                if !allowed || stuck {
                    constraint.deactivate();
                }
            } else if allowed && here {
                constraint.activate();
            }
        });
    }
}

impl PointerConstraintsHandler for Host {
    fn new_constraint(&mut self, _: &WlSurface, _: &PointerHandle<Self>) {
        self.pointer.constraints = true;
        self.update_constraint();
    }

    /// Where the app drew its own cursor. The pointer continues from there.
    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        _: &PointerHandle<Self>,
        hint: Point<f64, Logical>,
    ) {
        if !self.locks(surface) {
            return;
        }
        let Some(at) = self.origin(surface).map(|origin| origin + hint) else {
            return;
        };
        let focus = self.hit(at).and_then(|hit| hit.focus);
        if focus.is_some_and(|(s, _)| s == *surface) && self.pointer.position != Some(at) {
            self.pointer.position = Some(at);
            self.pointer.handle.set_location(at);
            self.cursor.changed |= self.cursor.drawn();
        }
    }
}
smithay::delegate_pointer_constraints!(Host);
smithay::delegate_relative_pointer!(Host);
