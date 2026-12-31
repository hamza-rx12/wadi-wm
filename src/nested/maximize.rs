//! Maximized and minimized windows. The window manager decides about both. The
//! host passes on what apps and bars ask, and offers no button that would do
//! nothing.
use super::Host;
use smithay::{
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::{State, WmCapabilities},
    wayland::shell::xdg::ToplevelSurface,
};
use wadi::{layout::WindowId, wm::Abilities};

pub(super) fn capabilities(can: Abilities) -> impl Iterator<Item = WmCapabilities> {
    let optional = [
        (can.maximize, WmCapabilities::Maximize),
        (can.minimize, WmCapabilities::Minimize),
    ];
    let optional = optional.into_iter().filter(|(able, _)| *able);
    std::iter::once(WmCapabilities::Fullscreen).chain(optional.map(|(_, one)| one))
}

impl Host {
    /// Another window manager can do more or less.
    pub(super) fn apply_abilities(&mut self) {
        let can = self.engine.abilities;
        if can == std::mem::replace(&mut self.abilities, can) {
            return;
        }
        self.shell.replace_capabilities(capabilities(can));
        for top in self.shell.toplevel_surfaces() {
            top.with_pending_state(|s| s.capabilities.replace(capabilities(can)));
            if top.is_initial_configure_sent() {
                top.send_pending_configure();
            }
        }
    }

    pub(super) fn request_maximized(&mut self, top: &ToplevelSurface, on: bool) {
        if let Some(id) = self.id(top.wl_surface()) {
            self.activation.maximize(id, on);
            self.activation.owe(id);
            return;
        }
        // Not mapped yet. The first frame can already have the right size.
        let area = self.full_size();
        let on = on && self.abilities.maximize;
        top.with_pending_state(|s| {
            if on {
                s.states.set(State::Maximized);
            } else {
                s.states.unset(State::Maximized);
            }
            if !s.states.contains(State::Fullscreen) {
                s.size = area.filter(|_| on).map(Into::into);
            }
        });
        if top.is_initial_configure_sent() {
            top.send_configure();
        }
    }

    /// The size of a maximized window that has no place yet.
    pub(super) fn full_size(&self) -> Option<(i32, i32)> {
        let live = self.engine.live();
        let active = self.engine.decisions().active();
        let output = active.and_then(|id| live.output(id));
        let area = output.or(live.outputs().first())?.usable?;
        Some((area.width, area.height))
    }

    pub(super) fn request_minimized(&mut self, id: WindowId) {
        // It would replace a request to see the window.
        if self.abilities.minimize {
            self.activation.minimize(id);
        }
    }

    /// An app that asked gets an answer even if nothing changed, as the
    /// protocol requires.
    pub(super) fn answer_apps(&mut self) {
        if self.engine.busy() {
            return;
        }
        for id in self.activation.unanswered() {
            if let Some(view) = self.mapped.get(&id) {
                view.top.send_configure();
            }
        }
    }
}
