//! Fullscreen is a property the host gives to a window. The WM is not told
//! and keeps its own target, so leaving fullscreen needs no new decision.
use super::{Host, layer::Panel};
use smithay::{
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    wayland::shell::xdg::ToplevelSurface,
};
use wadi::{
    desktop::OutputId,
    layout::{Slot, WindowId},
};

impl Host {
    /// The window that covers this output.
    pub(super) fn cover(&self, head: OutputId) -> Option<WindowId> {
        self.covers
            .iter()
            .find_map(|&(output, id)| (output == head).then_some(id))
    }

    /// Dialogs of a fullscreen window stay with it.
    pub(super) fn belongs(&self, id: WindowId, ancestor: WindowId) -> bool {
        let live = self.engine.live();
        let mut next = Some(id);
        // Smithay rejects cycles. Bound the walk independently of that check.
        for _ in 0..=live.windows().len() {
            match next {
                Some(id) if id == ancestor => return true,
                Some(id) => next = live.window(id).and_then(|w| w.parent),
                None => break,
            }
        }
        false
    }

    /// Bars hide below a fullscreen window. Overlays stay, and so does a
    /// launcher that is receiving the keyboard.
    pub(super) fn panel_shown(&self, panel: &Panel) -> bool {
        panel.visible()
            && (self.cover(panel.head).is_none()
                || panel.overlay()
                || self.panels.focus().as_ref() == Some(panel.surface.wl_surface()))
    }

    pub(super) fn set_fullscreen(&mut self, id: WindowId, on: bool) {
        if let Some(view) = self.mapped.get_mut(&id)
            && view.fullscreen != on
        {
            view.fullscreen = on;
            self.windows.changed = true;
            if on && self.pointer.dragging(id) {
                self.end_drag();
            }
            self.dirty = true;
        }
    }

    pub(super) fn toggle_fullscreen(&mut self) {
        for id in std::mem::take(&mut self.engine.fullscreen) {
            if let Some(view) = self.mapped.get(&id) {
                self.set_fullscreen(id, !view.fullscreen);
            }
        }
    }

    /// Work on another window of the same output ends fullscreen there. Wait
    /// for the last decision, since a click may still be on its way to the WM.
    pub(super) fn settle_fullscreen(&mut self) {
        if self.engine.busy() {
            return;
        }
        let Some(focus) = self.engine.decisions().focus() else {
            return;
        };
        let Some(head) = self.mapped.get(&focus).and_then(|v| v.head) else {
            return;
        };
        let ended: Vec<_> = self
            .mapped
            .iter()
            .filter(|(id, v)| v.fullscreen && v.head == Some(head) && !self.belongs(focus, **id))
            .map(|(&id, _)| id)
            .collect();
        for id in ended {
            self.set_fullscreen(id, false);
        }
    }

    /// Follow the decision, the outputs and the windows that exist now.
    pub(super) fn update_covers(&mut self) {
        let covers: Vec<_> = self
            .outputs
            .heads
            .iter()
            .filter_map(|head| {
                let shown = |id: &&WindowId| {
                    self.mapped.get(id).is_some_and(|v| {
                        v.fullscreen && v.slot.is_some() && v.head == Some(head.id)
                    })
                };
                self.stack.iter().rev().find(shown).map(|&id| (head.id, id))
            })
            .collect();
        if covers != self.covers {
            self.covers = covers;
            self.frames.full = true;
            self.dirty = true;
        }
        for view in self.mapped.values() {
            // A window on a hidden workspace keeps the size it will return to.
            let area = view
                .head
                .and_then(|head| self.outputs.get(head))
                .map(|head| head.projection.area);
            view.top.with_pending_state(|s| {
                if view.fullscreen {
                    s.states.set(State::Fullscreen);
                    if let Some(area) = area {
                        s.size = Some((area.width, area.height).into());
                    }
                } else if s.states.unset(State::Fullscreen) {
                    s.size = view.size.map(Into::into);
                }
            });
        }
    }

    /// Reply even if nothing changes, as the protocol requires.
    pub(super) fn request_fullscreen(&mut self, top: &ToplevelSurface, on: bool) {
        if let Some(id) = self.id(top.wl_surface()) {
            if !on {
                self.activation.not_fullscreen(id);
            }
            self.set_fullscreen(id, on);
            self.settle_fullscreen();
            self.update_covers();
            let answered = top.has_pending_changes() && self.screen.is_none();
            self.sync_focus();
            if answered {
                return;
            }
        } else {
            // Not mapped yet. The first frame can already have the right size.
            let area = self
                .engine
                .decisions()
                .active()
                .and_then(|id| self.outputs.get(id))
                .or(self.outputs.heads.first())
                .map(|head| head.projection.area);
            let full_size = self.full_size();
            top.with_pending_state(|s| {
                if on {
                    s.states.set(State::Fullscreen);
                    s.size = area.map(|a| (a.width, a.height).into());
                } else {
                    s.states.unset(State::Fullscreen);
                    let maximized = s.states.contains(State::Maximized);
                    s.size = full_size.filter(|_| maximized).map(Into::into);
                }
            });
            if !top.is_initial_configure_sent() {
                return;
            }
        }
        top.send_configure();
    }
}

/// The whole output, or the middle of it for a smaller window.
pub(super) fn covering(id: WindowId, area: wadi::layout::Rect, size: (i32, i32)) -> Option<Slot> {
    let mut rect = area;
    if size.0 > 0 && size.1 > 0 {
        rect.width = size.0.min(area.width);
        rect.height = size.1.min(area.height);
        rect.x += (area.width - rect.width) / 2;
        rect.y += (area.height - rect.height) / 2;
    }
    Slot::new(id, area, rect, 0, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wadi::layout::Rect;

    #[test]
    fn a_smaller_window_is_centered_and_a_larger_one_clipped() {
        let area = Rect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        let at = |size| {
            let r = covering(WindowId(1), area, size)
                .unwrap()
                .outer_rect()
                .unwrap();
            (r.x, r.y, r.width, r.height)
        };
        assert_eq!(at((800, 600)), (100, 50, 800, 600));
        assert_eq!(at((400, 301)), (300, 199, 400, 301));
        assert_eq!(at((900, 10)), (100, 345, 800, 10));
        assert_eq!(at((0, 0)), (100, 50, 800, 600));
    }
}
