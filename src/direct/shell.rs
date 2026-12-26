//! Minimal lab xdg-shell. Advertise just the services needed for one SHM surface.
//! Protocol plumbing adapted from Smithay’s minimal example (see LICENSE.smithay).
use super::kms::{Paint, Painter, Scanout};
use smithay::{
    backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state},
    delegate_compositor, delegate_output, delegate_shm, delegate_xdg_shell,
    input::{Seat, SeatHandler, SeatState, pointer::CursorImageStatus},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::{
        Client, DisplayHandle,
        backend::ClientData,
        protocol::{
            wl_buffer::WlBuffer, wl_callback::WlCallback, wl_seat::WlSeat, wl_surface::WlSurface,
        },
    },
    utils::Serial,
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            with_states,
        },
        output::OutputHandler,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};
use smithay::{
    backend::renderer::{
        Color32F, Frame, ImportAll, ImportMem, Renderer,
        element::{
            Kind,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
        },
        sync::SyncPoint,
        utils::draw_render_elements,
    },
    utils::{Physical, Rectangle, Size, Transform},
};

#[derive(Default)]
pub struct ClientState(CompositorClientState);
impl ClientData for ClientState {}

pub struct Host {
    compositor: CompositorState,
    seats: SeatState<Self>,
    shm: ShmState,
    shell: XdgShellState,
    output: Output,
    top: Option<ToplevelSurface>,
    mapped: bool,
    pub dirty: bool,
}

impl Host {
    pub fn new(dh: &DisplayHandle, mode: Mode) -> Self {
        let output = Output::new(
            "Virtual-1".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "QEMU".into(),
                model: "virtio".into(),
            },
        );
        output.change_current_state(Some(mode), None, None, None);
        output.set_preferred(mode);
        output.create_global::<Self>(dh);
        Self {
            compositor: CompositorState::new::<Self>(dh),
            seats: SeatState::new(),
            shm: ShmState::new::<Self>(dh, vec![]),
            shell: XdgShellState::new::<Self>(dh),
            output,
            top: None,
            mapped: false,
            dirty: true,
        }
    }
    pub fn root(&self) -> Option<&WlSurface> {
        self.top
            .as_ref()
            .filter(|_| self.mapped)
            .map(ToplevelSurface::wl_surface)
    }
    // Only retire requests already included in this submission.
    pub fn take_callbacks(&self) -> Vec<WlCallback> {
        self.root()
            .map(|root| {
                with_states(root, |states| {
                    std::mem::take(
                        &mut states
                            .cached_state
                            .get::<SurfaceAttributes>()
                            .current()
                            .frame_callbacks,
                    )
                })
            })
            .unwrap_or_default()
    }
}

impl CompositorHandler for Host {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("all lab connections use ClientState")
            .0
    }
    fn commit(&mut self, root: &WlSurface) {
        on_commit_buffer_handler::<Self>(root);
        let Some(top) = self.top.as_ref().filter(|t| t.wl_surface() == root) else {
            return;
        };
        let buffer =
            with_renderer_surface_state(root, |state| state.buffer().is_some()) == Some(true);
        if buffer && top.ensure_configured() {
            self.output.enter(root);
            self.mapped = true;
            self.dirty = true;
        } else if !buffer && self.mapped {
            self.output.leave(root);
            crate::xdg::reset_unmapped(root);
            self.mapped = false;
            self.dirty = true;
        } else if !buffer && !top.is_initial_configure_sent() {
            top.send_configure();
        }
    }
}

impl XdgShellHandler for Host {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.shell
    }
    fn new_toplevel(&mut self, top: ToplevelSurface) {
        if self.top.is_none() {
            self.top = Some(top);
        } else {
            top.send_close();
        }
    }
    fn toplevel_destroyed(&mut self, top: ToplevelSurface) {
        if self.top.as_ref() == Some(&top) {
            self.output.leave(top.wl_surface());
            self.top = None;
            self.mapped = false;
            self.dirty = true;
        }
    }
    fn new_popup(&mut self, popup: PopupSurface, _: PositionerState) {
        popup.send_popup_done();
    }
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
    fn reposition_request(&mut self, popup: PopupSurface, _: PositionerState, _: u32) {
        popup.send_popup_done();
    }
}
impl BufferHandler for Host {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}
impl OutputHandler for Host {}
impl ShmHandler for Host {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
delegate_compositor!(Host);
delegate_shm!(Host);
delegate_output!(Host);
delegate_xdg_shell!(Host);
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

struct Fullscreen<'a> {
    root: Option<&'a WlSurface>,
    size: Size<i32, Physical>,
}
impl Paint for Fullscreen<'_> {
    fn paint<R>(
        self,
        renderer: &mut R,
        fb: &mut R::Framebuffer<'_>,
        _: usize,
    ) -> super::Result<SyncPoint>
    where
        R: Renderer + crate::effects::Effects + ImportAll + ImportMem,
        R::TextureId: Send + Clone + 'static,
        R::Error: 'static,
    {
        let full = Rectangle::from_size(self.size);
        let elements: Vec<WaylandSurfaceRenderElement<R>> = match self.root {
            Some(root) => {
                render_elements_from_surface_tree(renderer, root, (0, 0), 1., 1., Kind::Unspecified)
            }
            None => Vec::new(),
        };
        let mut frame = renderer.render(fb, self.size, Transform::Normal)?;
        frame.clear(Color32F::new(0., 0., 0., 1.), &[full])?;
        draw_render_elements(&mut frame, 1., &elements, &[full])?;
        Ok(frame.finish()?)
    }
}

pub(super) fn submit(
    painter: &mut Painter,
    kms: &mut Scanout,
    root: Option<&WlSurface>,
) -> super::Result<()> {
    let size = kms.mode.size;
    kms.submit(painter, Fullscreen { root, size })
}
