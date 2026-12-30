//! Session lock, offered on direct displays and to the private nested
//! observer. Losing either the locker or its surface never
//! authorizes a transition back to normal presentation.
use super::Host;
use smithay::{
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::{
            ext_session_lock_manager_v1::ExtSessionLockManagerV1 as Manager,
            ext_session_lock_surface_v1::{self as role, ExtSessionLockSurfaceV1 as Surface},
            ext_session_lock_v1::{self as protocol, ExtSessionLockV1 as Lock},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, Resource, delegate_dispatch,
            delegate_global_dispatch,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::SERIAL_COUNTER,
    wayland::compositor::{self, BufferAssignment, SurfaceAttributes},
    wayland::session_lock::{
        LockSurface, SessionLockHandler, SessionLockManagerGlobalData, SessionLockManagerState,
        SessionLockState, SessionLocker,
    },
};
use wadi::desktop::OutputId;

pub(super) struct Screen {
    owner: Lock,
    pending: Option<SessionLocker>,
    #[cfg(feature = "nested-fixture")]
    blank: Option<u32>,
    surfaces: Vec<Cover>,
}
struct Cover {
    head: OutputId,
    role: Surface,
    root: WlSurface,
    desired: (i32, i32),
    sent: Option<(u32, (i32, i32))>,
    acked: Option<(i32, i32)>,
    mapped: bool,
}
impl Cover {
    // Coalesce resizes while one configure is outstanding. Never expose
    // a previous-size buffer on a newly sized head.
    fn configure(&mut self) {
        if self.sent.is_none() && self.acked != Some(self.desired) {
            let serial = SERIAL_COUNTER.next_serial().into();
            let (w, h) = self.desired;
            self.role.configure(serial, w as u32, h as u32);
            self.sent = Some((serial, self.desired));
        }
    }

    fn ack(&mut self, serial: u32) {
        if let Some((expected, size)) = self.sent
            && expected == serial
        {
            self.acked = Some(size);
            self.sent = None;
            self.configure();
        } else {
            self.role
                .post_error(role::Error::InvalidSerial, "unknown lock configure");
        }
    }
}
impl Screen {
    pub fn root(&self, id: OutputId) -> Option<&WlSurface> {
        // Keep pending frames unconditionally black, even if a client
        // supplies cover buffers before it receives locked.
        if self.pending.is_some() {
            return None;
        }
        self.surfaces
            .iter()
            .find(|c| {
                c.head == id
                    && c.mapped
                    && c.root.is_alive()
                    && c.role.is_alive()
                    && self.owner.is_alive()
            })
            .map(|c| &c.root)
    }
    pub fn head_of(&self, root: &WlSurface) -> Option<OutputId> {
        self.surfaces
            .iter()
            .find(|c| c.root == *root)
            .map(|c| c.head)
    }
    pub fn roots(&self) -> impl Iterator<Item = &WlSurface> {
        self.surfaces
            .iter()
            .map(|c| &c.root)
            .filter(|root| root.is_alive())
    }
    /// Whether the program that locked still runs. Only it can unlock.
    pub fn owned(&self) -> bool {
        self.owner.is_alive()
    }

    pub fn unconfirmed(&self) -> bool {
        self.pending.is_some()
    }

    /// The lock that still waits for proof that every head went dark.
    #[cfg(feature = "direct-input")]
    pub fn waiting(&self) -> Option<&Lock> {
        self.pending
            .is_some()
            .then_some(&self.owner)
            .filter(|owner| owner.is_alive())
    }

    /// Tell the lock program that nothing else is visible any more.
    #[cfg(any(feature = "direct-input", feature = "nested-fixture"))]
    pub fn confirm(&mut self) {
        if let Some(locker) = self.pending.take() {
            locker.lock();
        }
    }

    pub fn remove(&mut self, id: OutputId) {
        self.surfaces.retain(|c| c.head != id);
    }
    pub fn resize(&mut self, id: OutputId, w: i32, h: i32) {
        if let Some(c) = self
            .surfaces
            .iter_mut()
            .find(|c| c.head == id && c.desired != (w, h) && c.root.is_alive() && c.role.is_alive())
        {
            c.desired = (w, h);
            c.mapped = false;
            c.configure();
        }
    }
    #[cfg(feature = "nested-fixture")]
    pub fn submitted(&mut self, submission: u64) {
        // The counter spans lock lifetimes. Exhaustion disables confirmation
        // instead of recycling a ticket from an earlier frame.
        if self.pending.is_some() {
            self.blank = u32::try_from(submission).ok();
        }
    }

    #[cfg(feature = "nested-fixture")]
    pub fn invalidate(&mut self) {
        self.blank = None;
    }

    #[cfg(feature = "nested-fixture")]
    pub fn ticket(&self) -> u32 {
        self.blank.filter(|_| self.owner.is_alive()).unwrap_or(0)
    }

    #[cfg(feature = "nested-fixture")]
    pub fn observe(&mut self, ticket: u32, presented: bool) -> bool {
        if ticket == 0 || self.ticket() != ticket {
            return false;
        }
        self.invalidate();
        if presented {
            self.confirm();
        }
        // Retry an explicitly discarded blank, or show pre-grant covers.
        !presented || self.surfaces.iter().any(|c| c.mapped)
    }
}
impl Host {
    fn retire_cover(&mut self, matches: impl Fn(&Cover) -> bool) -> bool {
        let Some(screen) = &mut self.screen else {
            return false;
        };
        let Some(index) = screen.surfaces.iter().position(matches) else {
            return false;
        };
        let cover = screen.surfaces.remove(index);
        self.forget_surface_pointer(&cover.root);
        trace_frame!(self, "lock-state");
        self.dirty = true;
        self.lock_focus();
        true
    }

    pub fn retire_lock_root(&mut self, root: &WlSurface) -> bool {
        self.retire_cover(|c| c.root == *root)
    }

    pub fn lock_commit(&mut self, root: &WlSurface) -> bool {
        let Some(c) = self
            .screen
            .as_mut()
            .and_then(|s| s.surfaces.iter_mut().find(|c| c.root == *root))
        else {
            return false;
        };
        let size = smithay::backend::renderer::utils::with_renderer_surface_state(root, |s| {
            s.surface_size().map(Into::into)
        })
        .flatten();
        c.mapped = false;
        if c.acked.is_none() {
            c.role.post_error(
                role::Error::CommitBeforeFirstAck,
                "lock configure not acknowledged",
            );
        } else if size.is_none() {
            c.role
                .post_error(role::Error::NullBuffer, "missing lock buffer");
        } else if size != c.acked {
            c.role.post_error(
                role::Error::DimensionsMismatch,
                "incorrect lock buffer size",
            );
        } else {
            c.mapped = size == Some(c.desired);
        }
        trace_frame!(self, "lock");
        self.dirty = true;
        self.sync_focus();
        true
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
        // Dropping the request tells its client that it failed. A dead owner
        // can never unlock, so another program may take over. The screen stays
        // locked and black, and the new owner has to be confirmed again.
        if self.screen.as_ref().is_some_and(|s| s.owner.is_alive()) {
            return;
        }
        // Nobody learns which window will have the focus again.
        self.windows.changed = true;
        self.screen = Some(Screen {
            owner: confirmation.ext_session_lock().clone(),
            pending: Some(confirmation),
            #[cfg(feature = "nested-fixture")]
            blank: None,
            surfaces: Vec::new(),
        });
        self.away.lock_started();
        self.clipboard.focus(None, SERIAL_COUNTER.next_serial());
        self.clipboard.lock(true);
        let active = self.active;
        self.activate(false);
        self.popup_focus(None);
        self.active = active;
        self.restore_pointer();
        self.panels.selected = None;
        self.presented.clear();
        self.shadows.clear();
        self.panels.presented.clear();
        self.frames.full = true;
        trace_frame!(self, "lock");
        self.dirty = true;
        #[cfg(feature = "direct-input")]
        if self.seated {
            println!("lock requested");
        }
    }
    fn unlock(&mut self) {
        let active = self.active;
        self.activate(false);
        self.windows.changed = true;
        self.screen = None;
        self.unlocked();
        self.clipboard.lock(false);
        self.frames.full = true;
        self.dirty = true;
        self.activate(active);
    }
    // Only manager creation and confirmation use Smithay's handler.
    // Its surface helper hides the role ID and reserves the output binding
    // until unlock, preventing independent retirement and replacement.
    fn new_surface(&mut self, _: LockSurface, _: WlOutput) {}
}

delegate_global_dispatch!(Host:[Manager:SessionLockManagerGlobalData]=>SessionLockManagerState);
delegate_dispatch!(Host:[Manager:()]=>SessionLockManagerState);
impl Dispatch<Surface, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        surface: &Surface,
        req: role::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let role::Request::AckConfigure { serial } = req
            && let Some(c) = host
                .screen
                .as_mut()
                .and_then(|s| s.surfaces.iter_mut().find(|c| c.role == *surface))
        {
            c.ack(serial);
        }
    }
    fn destroyed(
        host: &mut Self,
        _: smithay::reexports::wayland_server::backend::ClientId,
        surface: &Surface,
        _: &(),
    ) {
        host.retire_cover(|c| c.role == *surface);
    }
}

impl Dispatch<Lock, SessionLockState> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        lock: &Lock,
        req: protocol::Request,
        _: &SessionLockState,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let owner = host.screen.as_mut().filter(|s| s.owner == *lock);
        match req {
            protocol::Request::UnlockAndDestroy => {
                if owner.is_some_and(|s| s.pending.is_none()) {
                    host.unlock();
                } else {
                    lock.post_error(protocol::Error::InvalidUnlock, "lock has not been granted");
                }
            }
            protocol::Request::Destroy => {
                if owner.is_some_and(|s| s.pending.is_none()) {
                    lock.post_error(protocol::Error::InvalidDestroy, "lock already granted");
                }
            }
            protocol::Request::GetLockSurface {
                id,
                surface,
                output,
            } => {
                let role = init.init(id, ());
                let Some(screen) = owner else {
                    lock.post_error(protocol::Error::AlreadyConstructed, "inactive lock");
                    return;
                };
                let Some(head) = host.outputs.heads.iter().find(|h| h.output.owns(&output)) else {
                    return;
                };
                if screen.surfaces.iter().any(|c| c.head == head.id) {
                    lock.post_error(protocol::Error::DuplicateOutput, "head already covered");
                    return;
                }
                if compositor::give_role(&surface, "ext_session_lock_surface_v1").is_err() {
                    lock.post_error(protocol::Error::Role, "surface already has a role");
                    return;
                }
                let pending = compositor::with_states(&surface, |s| {
                    matches!(
                        s.cached_state.get::<SurfaceAttributes>().pending().buffer,
                        Some(BufferAssignment::NewBuffer(_))
                    )
                });
                if pending
                    || smithay::backend::renderer::utils::with_renderer_surface_state(
                        &surface,
                        |s| s.buffer().is_some(),
                    )
                    .unwrap_or(false)
                {
                    lock.post_error(protocol::Error::AlreadyConstructed, "existing buffer");
                    return;
                }
                let a = head.projection.area;
                let mut cover = Cover {
                    head: head.id,
                    root: surface,
                    role,
                    desired: (a.width, a.height),
                    sent: None,
                    acked: None,
                    mapped: false,
                };
                super::scale::announce(&cover.root, head.projection.scale);
                cover.configure();
                screen.surfaces.push(cover);
            }
            _ => {}
        }
    }
}
