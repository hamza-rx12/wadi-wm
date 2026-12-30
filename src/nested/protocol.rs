use super::Host;
use smithay::{
    backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state},
    delegate_compositor, delegate_output, delegate_seat, delegate_shm, delegate_xdg_shell,
    input::{Seat, SeatHandler, SeatState, pointer::CursorImageStatus},
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Client,
            backend::ClientData,
            protocol::{
                wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface,
            },
        },
    },
    utils::Serial,
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        output::OutputHandler,
        shell::{
            wlr_layer::LAYER_SURFACE_ROLE,
            xdg::{
                PopupSurface, PositionerState, ToplevelSurface, XDG_POPUP_ROLE, XdgShellHandler,
                XdgShellState,
            },
        },
        shm::{ShmHandler, ShmState},
    },
};

use wadi::desktop::{DragKind, Edges};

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
        let role = smithay::wayland::compositor::get_role(root);
        let cursor = role == Some("cursor_image") || role == Some(super::clipboard::ICON_ROLE);
        self.retire_cursor(root);
        self.forget_drag_target(root);
        if self.retire_lock_root(root) {
            return;
        }
        self.popups.forget_orphan(root);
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
            // A subsurface disappears without a commit from its window. The
            // next frame finds a missing panel or popup by itself.
            self.frames.full |= !matches!(role, Some(LAYER_SURFACE_ROLE | XDG_POPUP_ROLE));
            self.dirty = true;
            if role == Some(LAYER_SURFACE_ROLE) {
                // Its role can outlive it, but not its menu.
                self.sync_focus();
            }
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
        // It may have changed the region of a constraint.
        self.update_constraint();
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
            if self.panel_content(&ancestor) {
                return;
            }
            let screen = self.screen.as_ref();
            if screen.is_some_and(|s| s.head_of(&ancestor).is_some()) {
                self.dirty = true;
                return;
            }
            let mut popups = self.popups.items.iter();
            if let Some(i) = popups.position(|p| p.surface.wl_surface() == &ancestor) {
                self.popups.touch(i);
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
            self.decorate(&top);
            top.send_configure();
        }
    }
}

impl XdgShellHandler for Host {
    // Both ask for what Super+drag does. The WM decides what that means.
    fn move_request(&mut self, top: ToplevelSurface, _: WlSeat, serial: Serial) {
        self.client_drag(top.wl_surface(), serial, DragKind::Move);
    }
    fn resize_request(
        &mut self,
        top: ToplevelSurface,
        _: WlSeat,
        serial: Serial,
        edge: xdg_toplevel::ResizeEdge,
    ) {
        use xdg_toplevel::ResizeEdge as E;
        let edges = Edges {
            left: matches!(edge, E::Left | E::TopLeft | E::BottomLeft),
            right: matches!(edge, E::Right | E::TopRight | E::BottomRight),
            top: matches!(edge, E::Top | E::TopLeft | E::TopRight),
            bottom: matches!(edge, E::Bottom | E::BottomLeft | E::BottomRight),
        };
        if edges != Edges::default() {
            self.client_drag(top.wl_surface(), serial, DragKind::Resize(edges));
        }
    }

    // The output is a wish. Which output shows a window is up to the WM.
    fn fullscreen_request(&mut self, top: ToplevelSurface, _: Option<WlOutput>) {
        self.request_fullscreen(&top, true);
    }
    fn unfullscreen_request(&mut self, top: ToplevelSurface) {
        self.request_fullscreen(&top, false);
    }

    fn maximize_request(&mut self, top: ToplevelSurface) {
        self.request_maximized(&top, true);
    }
    fn unmaximize_request(&mut self, top: ToplevelSurface) {
        self.request_maximized(&top, false);
    }
    // There is nothing to answer, and no way for an app to come back.
    fn minimize_request(&mut self, top: ToplevelSurface) {
        if let Some(id) = self.id(top.wl_surface()) {
            self.activation.minimize(id);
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
    fn title_changed(&mut self, _: ToplevelSurface) {
        self.windows.changed = true;
    }
    fn app_id_changed(&mut self, _: ToplevelSurface) {
        self.windows.changed = true;
    }
    fn parent_changed(&mut self, top: ToplevelSurface) {
        self.update_parent(&top);
    }
    fn new_popup(&mut self, popup: PopupSurface, positioner: PositionerState) {
        if popup.get_parent_surface().is_some() {
            self.add_popup(popup, positioner);
        } else {
            self.await_parent(popup, positioner);
        }
    }
    fn popup_destroyed(&mut self, popup: PopupSurface) {
        self.popups.forget_orphan(popup.wl_surface());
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
impl OutputHandler for Host {
    fn output_bound(&mut self, output: Output, bound: WlOutput) {
        self.announce_output(&output, &bound);
        self.announce_group(&output, &bound);
    }
}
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
