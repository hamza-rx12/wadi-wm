use super::Host;
use smithay::{
    backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state},
    delegate_compositor, delegate_output, delegate_seat, delegate_shm, delegate_xdg_shell,
    input::{Seat, SeatHandler, SeatState, pointer::CursorImageStatus},
    reexports::wayland_server::{
        Client,
        backend::ClientData,
        protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
    },
    utils::Serial,
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        output::OutputHandler,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};

#[derive(Default)]
pub(super) struct ClientState(CompositorClientState);
impl ClientData for ClientState {}

impl CompositorHandler for Host {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("all connections use ClientState")
            .0
    }
    fn destroyed(&mut self, root: &WlSurface) {
        let cursor = smithay::wayland::compositor::get_role(root) == Some("cursor_image");
        self.retire_cursor(root);
        if self.retire_lock_root(root) {
            return;
        }
        // Disconnect can destroy wl_surface before its role resource.
        if let Some(i) = self
            .popups
            .items
            .iter()
            .position(|p| p.surface.wl_surface() == root)
        {
            self.remove_popup(i, false);
            self.sync_focus();
        } else if !self.unmap(root) && !cursor {
            // A subsurface disappears without a commit from its window.
            self.frames.full = true;
            self.dirty = true;
        }
    }
    fn commit(&mut self, root: &WlSurface) {
        #[cfg(feature = "nested-fixture")]
        if self.counts.trace.is_some() {
            use smithay::wayland::compositor::{SurfaceAttributes, with_states};
            let id = self.id(root).map_or(0, |id| id.0);
            with_states(root, |states| {
                let mut cache = states.cached_state.get::<SurfaceAttributes>();
                let attrs = cache.current();
                trace_frame!(self, "callbacks {id} {}", attrs.frame_callbacks.len());
                use smithay::wayland::compositor::Damage;
                for damage in &attrs.damage {
                    match damage {
                        Damage::Surface(r) => {
                            trace_frame!(self, "surface {id} {} {}", r.size.w, r.size.h);
                        }
                        Damage::Buffer(r) => {
                            trace_frame!(self, "buffer {id} {} {}", r.size.w, r.size.h);
                        }
                    }
                }
                trace_frame!(
                    self,
                    "commit {id} {} {}",
                    attrs.buffer.is_some(),
                    attrs.damage.len()
                );
            });
        }
        on_commit_buffer_handler::<Self>(root);
        let buffer =
            with_renderer_surface_state(root, |state| state.buffer().is_some()) == Some(true);
        if self.cursor_commit(root) {
            return;
        }
        if self.lock_commit(root)
            || self.panel_commit(root, buffer)
            || self.popup_commit(root, buffer)
        {
            return;
        }
        let Some(top) = self
            .shell
            .toplevel_surfaces()
            .iter()
            .find(|t| t.wl_surface() == root)
            .cloned()
        else {
            let mut ancestor = root.clone();
            while let Some(parent) = smithay::wayland::compositor::get_parent(&ancestor) {
                ancestor = parent;
            }
            if &ancestor != root {
                self.announce_scale(root);
            }
            if self
                .panels
                .items
                .iter()
                .any(|p| p.surface.wl_surface() == &ancestor)
            {
                self.dirty = true;
                self.frames.full = true;
            }
            if let Some(popup) = self
                .popups
                .items
                .iter_mut()
                .find(|p| p.surface.wl_surface() == &ancestor)
            {
                popup.damaged = true;
                self.dirty = true;
            }
            if let Some(view) = self
                .mapped
                .values_mut()
                .find(|v| v.top.wl_surface() == &ancestor)
            {
                view.damaged = true;
                self.dirty = true;
            }
            return;
        };
        self.dirty = true;
        if buffer {
            if top.ensure_configured() && top.is_initial_configure_sent() {
                self.committed(top);
            }
        } else if self.unmap(root) {
            crate::xdg::reset_unmapped(root);
        } else if !top.is_initial_configure_sent() {
            top.send_configure();
        }
    }
}

impl XdgShellHandler for Host {
    #[cfg(feature = "direct-input")]
    fn fullscreen_request(
        &mut self,
        top: ToplevelSurface,
        _: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        // The guest may expand a focused client on its existing output.
        // This overrides presentation only, never the policy's target.
        // A repeated request still needs a configure even with unchanged state.
        if self.fullscreen.is_none()
            && self.outputs.kms_refresh.iter().any(Option::is_some)
            && self.keyboard.current_focus().as_ref() == Some(top.wl_surface())
            && let Some(id) = self.id(top.wl_surface())
            && let Some(head) = self.mapped[&id].head.and_then(|h| self.outputs.get(h))
            && !self.panels.items.iter().any(|p| p.head == head.id)
            && let Some(slot) =
                wadi::layout::Slot::new(id, head.projection.area, head.projection.area, 0, false)
        {
            self.fullscreen = Some((head.id, slot));
            self.cancel_pointer();
            self.sync_focus();
            self.dirty = true;
        } else {
            top.send_configure();
        }
    }

    #[cfg(feature = "direct-input")]
    fn unfullscreen_request(&mut self, top: ToplevelSurface) {
        if self
            .fullscreen
            .is_some_and(|(_, slot)| self.id(top.wl_surface()) == Some(slot.id))
        {
            self.fullscreen = None;
            self.sync_focus();
            self.dirty = true;
        } else {
            top.send_configure();
        }
    }

    #[cfg(feature = "nested-fixture")]
    fn ack_configure(&mut self, _: WlSurface, configure: smithay::wayland::shell::xdg::Configure) {
        use smithay::wayland::shell::xdg::Configure;
        let serial = match configure {
            Configure::Toplevel(c) => c.serial,
            Configure::Popup(c) => c.serial,
        };
        trace_frame!(self, "ack {}", u32::from(serial));
    }

    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.shell
    }
    fn new_toplevel(&mut self, _: ToplevelSurface) {}
    fn toplevel_destroyed(&mut self, top: ToplevelSurface) {
        self.unmap(top.wl_surface());
    }
    fn parent_changed(&mut self, top: ToplevelSurface) {
        self.update_parent(&top);
    }
    fn new_popup(&mut self, popup: PopupSurface, positioner: PositionerState) {
        self.add_popup(popup, positioner);
    }
    fn popup_destroyed(&mut self, popup: PopupSurface) {
        if let Some(i) = self.popups.items.iter().position(|p| p.surface == popup) {
            self.remove_popup(i, false);
            self.sync_focus();
        }
    }
    fn grab(&mut self, popup: PopupSurface, seat: WlSeat, serial: Serial) {
        self.grab_popup(popup, seat, serial);
    }
    fn reposition_request(&mut self, popup: PopupSurface, positioner: PositionerState, token: u32) {
        self.reposition(popup, positioner, token);
    }
}
impl BufferHandler for Host {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}
impl ShmHandler for Host {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
impl OutputHandler for Host {}
impl SeatHandler for Host {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn focus_changed(&mut self, _: &Seat<Self>, _: Option<&WlSurface>) {}
    fn cursor_image(&mut self, _: &Seat<Self>, image: CursorImageStatus) {
        self.set_cursor(image);
    }
}
delegate_compositor!(Host);
delegate_shm!(Host);
delegate_output!(Host);
delegate_seat!(Host);
delegate_xdg_shell!(Host);
