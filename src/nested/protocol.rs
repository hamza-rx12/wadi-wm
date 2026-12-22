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
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};

#[derive(Default)]
pub(super) struct ClientState(CompositorClientState);
impl ClientData for ClientState {}

impl Host {
    fn unmap(&mut self, root: &WlSurface) -> bool {
        if let Some(index) = self.mapped.iter().position(|top| top.wl_surface() == root) {
            self.mapped.remove(index);
            self.output.leave(root);
            self.dirty = true;
            return true;
        }
        false
    }
}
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
    fn commit(&mut self, root: &WlSurface) {
        on_commit_buffer_handler::<Self>(root);
        self.dirty = true;
        let Some(top) = self
            .shell
            .toplevel_surfaces()
            .iter()
            .find(|t| t.wl_surface() == root)
            .cloned()
        else {
            return;
        };
        if with_renderer_surface_state(root, |state| state.buffer().is_some()) == Some(true) {
            if top.ensure_configured() && !self.mapped.contains(&top) {
                self.output.enter(root);
                self.mapped.push(top);
            }
        } else if self.unmap(root) {
            top.reset_initial_configure_sent();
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
    fn new_popup(&mut self, popup: PopupSurface, _: PositionerState) {
        popup.send_popup_done();
    }
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
    fn reposition_request(&mut self, _: PopupSurface, _: PositionerState, _: u32) {}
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
