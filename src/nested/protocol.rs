use super::Host;
use smithay::{
    backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state},
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat, delegate_shm,
    delegate_xdg_shell,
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
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler,
            XdgShellState, XdgToplevelSurfaceData,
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
        // Disconnect can destroy wl_surface before its role resource.
        if let Some(i) = self
            .popups
            .items
            .iter()
            .position(|p| p.surface.wl_surface() == root)
        {
            self.remove_popup(i, false);
            self.sync_focus();
        } else {
            self.unmap(root);
        }
    }
    fn commit(&mut self, root: &WlSurface) {
        on_commit_buffer_handler::<Self>(root);
        let buffer =
            with_renderer_surface_state(root, |state| state.buffer().is_some()) == Some(true);
        if self.popup_commit(root, buffer) {
            return;
        }
        let Some(top) = self
            .shell
            .toplevel_surfaces()
            .iter()
            .find(|t| t.wl_surface() == root)
            .cloned()
        else {
            // Cursor images are supplied by the outer window. Redrawing our
            // entire scene on their commits would turn hover into frame work.
            let mut ancestor = root.clone();
            while let Some(parent) = smithay::wayland::compositor::get_parent(&ancestor) {
                ancestor = parent;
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
            // Unmap discards the role state, including outstanding configures.
            smithay::wayland::compositor::with_states(root, |states| {
                if let Some(role) = states.data_map.get::<XdgToplevelSurfaceData>()
                    && let Ok(mut role) = role.lock()
                {
                    *role = Default::default();
                }
                let mut cache = states.cached_state.get::<SurfaceCachedState>();
                *cache.current() = Default::default();
                *cache.pending() = Default::default();
            });
        } else if !top.is_initial_configure_sent() {
            top.send_configure();
        }
    }
}

impl XdgShellHandler for Host {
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
    fn cursor_image(&mut self, _: &Seat<Self>, _: CursorImageStatus) {}
}
impl SelectionHandler for Host {
    type SelectionUserData = ();
}
impl DataDeviceHandler for Host {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device
    }
}
impl ClientDndGrabHandler for Host {}
impl ServerDndGrabHandler for Host {
    fn send(&mut self, _: String, _: std::os::fd::OwnedFd, _: Seat<Self>) {}
}
delegate_data_device!(Host);
delegate_compositor!(Host);
delegate_shm!(Host);
delegate_output!(Host);
delegate_seat!(Host);
delegate_xdg_shell!(Host);
