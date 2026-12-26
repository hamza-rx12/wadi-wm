//! Popups belong to a mapped window, never to the WM inventory. Creation
//! order keeps a parent before every descendant, including during teardown.
use super::{Host, render::Placement};
use smithay::{
    reexports::wayland_server::{
        Resource,
        protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
    },
    utils::{Logical, Rectangle, Serial},
    wayland::{
        compositor::with_states,
        shell::xdg::{PopupSurface, PositionerState, XdgPopupSurfaceData},
    },
};
use wadi::layout::WindowId;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Created,
    WaitingForBuffer,
    Mapped,
}

pub(super) struct Popup {
    pub id: u64,
    pub owner: WindowId,
    pub parent: Option<u64>,
    pub surface: PopupSurface,
    phase: Phase,
    pub damaged: bool,
    pub revision: u64,
    grabbed: bool,
    positioner: PositionerState,
}

impl Popup {
    // Only the state acked and subsequently committed by the client moves
    // pixels. A reposition request may still be awaiting a response.
    pub fn geometry(&self) -> Option<Rectangle<i32, Logical>> {
        with_states(self.surface.wl_surface(), |s| {
            let role = s.data_map.get::<XdgPopupSurfaceData>()?.lock().ok()?;
            Some(role.current.geometry)
        })
    }

    pub fn configure(
        &self,
        parent: (i32, i32),
        mut target: Rectangle<i32, Logical>,
        token: Option<u32>,
    ) {
        target.loc.x -= parent.0;
        target.loc.y -= parent.1;
        let geometry = self.positioner.get_unconstrained_geometry(target);
        self.surface.with_pending_state(|state| {
            state.positioner = self.positioner;
            state.geometry = geometry;
        });
        if let Some(token) = token {
            self.surface.send_repositioned(token);
        } else if let Err(e) = self.surface.send_pending_configure() {
            diagnostic!("wadi-nested: popup configure failed: {e}");
        }
    }

    pub fn mapped(&self) -> bool {
        self.phase == Phase::Mapped
    }

    pub fn needs_configure(&self) -> bool {
        match self.phase {
            Phase::Created => false,
            Phase::WaitingForBuffer => !self.surface.is_initial_configure_sent(),
            Phase::Mapped => self.positioner.reactive,
        }
    }
}

#[derive(Default)]
pub(super) struct Popups {
    pub items: Vec<Popup>,
    next: u64,
    press: Option<(Serial, WindowId)>,
}

impl Popups {
    pub fn get(&self, id: u64) -> Option<&Popup> {
        self.items.iter().find(|p| p.id == id && p.surface.alive())
    }
    pub fn grabbed(&self) -> Option<&Popup> {
        self.items.iter().rev().find(|p| p.grabbed)
    }
    pub fn pressed(&mut self, serial: Serial, owner: WindowId) {
        self.press = Some((serial, owner));
    }
    pub fn allows(&self, surface: &WlSurface) -> bool {
        self.grabbed()
            .is_none_or(|p| p.surface.wl_surface().id().same_client_as(&surface.id()))
    }
}

impl Host {
    pub(super) fn layer_surface(&self, place: &Placement) -> Option<&WlSurface> {
        if let Some(id) = place.popup {
            return Some(self.popups.get(id)?.surface.wl_surface());
        }
        Some(self.mapped.get(&place.slot.id)?.top.wl_surface())
    }

    pub(super) fn add_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        if self.screen.is_some() {
            surface.send_popup_done();
            return;
        }
        let parent = surface.get_parent_surface();
        let Some((owner, parent)) = parent.and_then(|root| {
            self.id(&root).map(|id| (id, None)).or_else(|| {
                self.popups
                    .items
                    .iter()
                    .find(|p| p.surface.wl_surface() == &root && p.mapped())
                    .map(|p| (p.owner, Some(p.id)))
            })
        }) else {
            surface.send_popup_done();
            return;
        };
        let root = surface.wl_surface().clone();
        self.popups.next += 1;
        self.popups.items.push(Popup {
            id: self.popups.next,
            owner,
            parent,
            surface,
            positioner,
            phase: Phase::Created,
            damaged: false,
            revision: 0,
            grabbed: false,
        });
        self.announce_scale(&root);
    }

    pub(super) fn grab_popup(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        let Some(index) = self.popups.items.iter().position(|p| p.surface == surface) else {
            return;
        };
        let p = &self.popups.items[index];
        if p.mapped() {
            use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_popup;
            surface
                .xdg_popup()
                .post_error(xdg_popup::Error::InvalidGrab, "grab after mapping");
            return;
        }
        let current = self.popups.grabbed();
        let allowed = self.active
            && self.managed()
            && self.seat.owns(&seat)
            && !p.grabbed
            && p.parent == current.map(|g| g.id)
            && current.is_none_or(|g| g.owner == p.owner)
            && self.popups.press == Some((serial, p.owner));
        if allowed {
            self.popups.items[index].grabbed = true;
        } else {
            self.remove_popup(index, true);
        }
    }

    fn configure_popup(&mut self, index: usize, token: Option<u32>) {
        let popup = &self.popups.items[index];
        let parent = self
            .presented
            .iter()
            .find(|p| p.slot.id == popup.owner && p.popup == popup.parent);
        if let Some(parent) = parent
            && let Some(head) = self.outputs.get(parent.head)
        {
            popup.configure(parent.anchor, head.projection.bounds(), token);
        } else if token.is_some() {
            self.remove_popup(index, true);
            self.sync_focus();
        } else {
            // Its mapped parent may still be waiting for the first swap.
            self.dirty = true;
        }
    }

    pub(super) fn reposition(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        if let Some(i) = self.popups.items.iter().position(|p| p.surface == surface) {
            self.popups.items[i].positioner = positioner;
            self.configure_popup(i, Some(token));
        }
    }

    pub(super) fn popup_commit(&mut self, root: &WlSurface, buffer: bool) -> bool {
        let Some(i) = self
            .popups
            .items
            .iter()
            .position(|p| p.surface.wl_surface() == root)
        else {
            return false;
        };
        let p = &mut self.popups.items[i];
        if buffer {
            if p.surface.ensure_configured() {
                let first = !p.mapped();
                p.phase = Phase::Mapped;
                p.damaged = true;
                self.dirty = true;
                if first && p.grabbed {
                    self.sync_focus();
                }
            }
        } else if p.mapped() {
            self.remove_popup(i, false);
            self.sync_focus();
        } else if !p.surface.is_initial_configure_sent() {
            p.phase = Phase::WaitingForBuffer;
            self.configure_popup(i, None);
        }
        true
    }

    pub(super) fn remove_popup(&mut self, index: usize, notify: bool) {
        // Mark the subtree in creation order, then dismiss youngest first.
        let mut ids = vec![self.popups.items[index].id];
        for p in &self.popups.items[index + 1..] {
            if p.parent.is_some_and(|id| ids.contains(&id)) {
                ids.push(p.id);
            }
        }
        for i in (index..self.popups.items.len()).rev() {
            if !ids.contains(&self.popups.items[i].id) {
                continue;
            }
            let p = self.popups.items.remove(i);
            if p.grabbed && self.popups.grabbed().is_none() {
                self.popups.press = None;
            }
            self.forget_surface_pointer(p.surface.wl_surface());
            self.outputs.membership(p.surface.wl_surface(), None);
            if (notify || i != index) && p.surface.alive() {
                p.surface.send_popup_done();
            }
        }
        self.dirty = true;
    }

    pub(super) fn dismiss_owner(&mut self, owner: WindowId) {
        while let Some(i) = self.popups.items.iter().rposition(|p| p.owner == owner) {
            self.remove_popup(i, true);
        }
        if self.popups.press.is_some_and(|(_, id)| id == owner) {
            self.popups.press = None;
        }
    }

    pub(super) fn popup_focus(&mut self, focus: Option<WindowId>) -> Option<WlSurface> {
        if self.popups.press.is_some_and(|(_, id)| Some(id) != focus) && !self.engine.busy() {
            self.popups.press = None;
        }
        if !self.active || !self.managed() {
            self.popups.press = None;
            while let Some(i) = self.popups.items.len().checked_sub(1) {
                self.remove_popup(i, true);
            }
        } else if let Some(owner) = self.popups.grabbed().map(|g| g.owner)
            && Some(owner) != focus
            && !self.engine.busy()
        {
            self.dismiss_owner(owner);
        }
        self.popups
            .items
            .iter()
            .rev()
            .find(|p| p.grabbed && p.mapped() && Some(p.owner) == focus && p.surface.alive())
            .map(|p| p.surface.wl_surface().clone())
    }
}
