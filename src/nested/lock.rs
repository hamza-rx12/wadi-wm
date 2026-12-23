//! Private nested lock. Losing either the locker or its surface never
//! authorizes a transition back to normal presentation.
use super::Host;
use smithay::{
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::{
            ext_session_lock_manager_v1::ExtSessionLockManagerV1 as Manager,
            ext_session_lock_surface_v1::ExtSessionLockSurfaceV1 as Surface,
            ext_session_lock_v1::{self as protocol, ExtSessionLockV1 as Lock},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, Resource, delegate_dispatch,
            delegate_global_dispatch,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::SERIAL_COUNTER,
    wayland::session_lock::{
        ExtLockSurfaceUserData, LockSurface, SessionLockHandler, SessionLockManagerGlobalData,
        SessionLockManagerState, SessionLockState, SessionLocker,
    },
};
use wadi::desktop::OutputId;

pub(super) struct Screen {
    owner: Lock,
    pending: Option<SessionLocker>,
    blank_submitted: bool,
    surfaces: Vec<Cover>,
}
struct Cover {
    head: OutputId,
    surface: LockSurface,
    mapped: bool,
}
impl Screen {
    pub fn root(&self, id: OutputId) -> Option<&WlSurface> {
        self.surfaces
            .iter()
            .find(|c| c.head == id && c.mapped && c.surface.alive() && self.owner.is_alive())
            .map(|c| c.surface.wl_surface())
    }
    pub fn remove(&mut self, id: OutputId) {
        self.surfaces.retain(|c| c.head != id);
    }
    pub fn resize(&mut self, id: OutputId, w: i32, h: i32) {
        if let Some(c) = self
            .surfaces
            .iter()
            .find(|c| c.head == id && c.surface.alive())
        {
            c.surface
                .with_pending_state(|state| state.size = Some((w as u32, h as u32).into()));
            c.surface.send_configure();
        }
    }
    pub fn submitted(&mut self) -> bool {
        if self.pending.is_none() {
            return false;
        }
        if self.blank_submitted {
            // Wait for a second parent redraw opportunity after the opaque
            // swap. This boundary belongs to the nested output only.
            if let Some(locker) = self.pending.take()
                && self.owner.is_alive()
            {
                locker.lock();
            }
            false
        } else {
            self.blank_submitted = true;
            true
        }
    }
}
impl Host {
    pub fn lock_commit(&mut self, root: &WlSurface, buffer: bool) -> bool {
        if let Some(screen) = &mut self.screen
            && let Some(c) = screen
                .surfaces
                .iter_mut()
                .find(|c| c.surface.wl_surface() == root)
        {
            c.mapped = buffer;
            trace_frame!(self, "lock");
            self.dirty = true;
            self.sync_focus();
            return true;
        }
        false
    }
    pub fn lock_focus(&mut self) {
        let root = self
            .screen
            .as_ref()
            .and_then(|screen| self.outputs.heads.iter().find_map(|h| screen.root(h.id)))
            .filter(|_| self.active)
            .cloned();
        if self.keyboard.current_focus() != root {
            self.keyboard
                .clone()
                .set_focus(self, root, SERIAL_COUNTER.next_serial());
        }
    }
}
impl SessionLockHandler for Host {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock_manager
    }
    fn lock(&mut self, confirmation: SessionLocker) {
        if self.screen.is_some() {
            return;
        }
        self.screen = Some(Screen {
            owner: confirmation.ext_session_lock().clone(),
            pending: Some(confirmation),
            blank_submitted: false,
            surfaces: Vec::new(),
        });
        self.clipboard.focus(None, SERIAL_COUNTER.next_serial());
        let active = self.active;
        self.activate(false);
        self.popup_focus(None);
        self.active = active;
        self.panels.selected = None;
        self.presented.clear();
        self.frames.full = true;
        trace_frame!(self, "lock");
        self.dirty = true;
    }
    fn unlock(&mut self) {
        let active = self.active;
        self.activate(false);
        self.screen = None;
        self.frames.full = true;
        self.activate(active);
    }
    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        if let Some(screen) = &mut self.screen
            && let Some(head) = self.outputs.heads.iter().find(|h| h.output.owns(&output))
        {
            let a = head.projection.area;
            surface.with_pending_state(|s| s.size = Some((a.width as u32, a.height as u32).into()));
            screen.surfaces.push(Cover {
                head: head.id,
                surface,
                mapped: false,
            });
        }
    }
}

// Bind requests to the accepted lock object before entering Smithay. The
// generic unlock callback itself carries neither a client nor a lock ID.
delegate_global_dispatch!(Host:[Manager:SessionLockManagerGlobalData]=>SessionLockManagerState);
delegate_dispatch!(Host:[Manager:()]=>SessionLockManagerState);
impl Dispatch<Surface, ExtLockSurfaceUserData> for Host {
    fn request(
        host: &mut Self,
        client: &Client,
        surface: &Surface,
        req: <Surface as Resource>::Request,
        data: &ExtLockSurfaceUserData,
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        <SessionLockManagerState as Dispatch<Surface, ExtLockSurfaceUserData, Host>>::request(
            host, client, surface, req, data, dh, init,
        );
    }
    fn destroyed(
        host: &mut Self,
        _: smithay::reexports::wayland_server::backend::ClientId,
        surface: &Surface,
        _: &ExtLockSurfaceUserData,
    ) {
        if let Some(screen) = &mut host.screen
            && screen.owner.id().same_client_as(&surface.id())
        {
            screen.surfaces.clear();
            trace_frame!(host, "lock-state");
            host.dirty = true;
            host.lock_focus();
        }
    }
}
impl Dispatch<Lock, SessionLockState> for Host {
    fn request(
        host: &mut Self,
        client: &Client,
        lock: &Lock,
        req: protocol::Request,
        data: &SessionLockState,
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let owner = host.screen.as_ref().filter(|s| s.owner == *lock);
        match req {
            protocol::Request::UnlockAndDestroy if owner.is_none_or(|s| s.pending.is_some()) => {
                lock.post_error(protocol::Error::InvalidUnlock, "lock has not been granted");
                return;
            }
            protocol::Request::GetLockSurface { .. } if owner.is_none() => {
                lock.post_error(protocol::Error::AlreadyConstructed, "inactive lock");
                return;
            }
            _ => {}
        }
        <SessionLockManagerState as Dispatch<Lock, SessionLockState, Host>>::request(
            host, client, lock, req, data, dh, init,
        );
    }
}
