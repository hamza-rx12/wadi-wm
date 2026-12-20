//! A small xdg-shell client that deliberately disagrees with non-fullscreen size proposals.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use rustix::event::{PollFd, PollFlags, poll};
use std::{error::Error, io};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_registry, wl_shm::WlShm,
        wl_shm_pool::WlShmPool, wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

#[derive(Clone, Copy)]
enum Role {
    Parent,
    Dialog,
}

struct Pane {
    surface: WlSurface,
    xdg: XdgSurface,
    top: XdgToplevel,
    color: u32,
    normal: (u32, u32),
    fullscreen: Option<(u32, u32)>,
    painted: Option<(u32, u32)>,
}

impl Pane {
    fn new(client: &Client, role: Role, qh: &QueueHandle<Client>) -> Self {
        let surface = client.compositor.create_surface(qh, ());
        let xdg = client.base.get_xdg_surface(&surface, qh, role);
        let top = xdg.get_toplevel(qh, role);
        top.set_app_id("wadi-negotiation".into());
        let (color, normal) = match role {
            Role::Parent => {
                if std::env::args().nth(1).as_deref() == Some("--fullscreen") {
                    top.set_fullscreen(None);
                }
                (0x2266aa, (320, 240))
            }
            Role::Dialog => {
                top.set_parent(Some(&client.parent.as_ref().unwrap().top));
                (0xe08723, (1000, 600))
            }
        };
        surface.commit();
        Self {
            surface,
            xdg,
            top,
            color,
            normal,
            fullscreen: None,
            painted: None,
        }
    }

    fn paint(&mut self, shm: &WlShm, qh: &QueueHandle<Client>) {
        let size = self.fullscreen.unwrap_or(self.normal);
        if self.painted != Some(size) {
            buffer::paint(shm, &self.surface, size.0, size.1, self.color, qh);
            self.painted = Some(size);
        } else {
            self.surface.commit();
        }
    }

    fn destroy(self) {
        self.top.destroy();
        self.xdg.destroy();
        self.surface.destroy();
    }
}

struct Client {
    compositor: WlCompositor,
    base: XdgWmBase,
    shm: WlShm,
    parent: Option<Pane>,
    dialog: Option<Pane>,
    hold_next: bool,
}

impl Client {
    fn pane(&mut self, role: Role) -> &mut Option<Pane> {
        match role {
            Role::Parent => &mut self.parent,
            Role::Dialog => &mut self.dialog,
        }
    }

    fn command(&mut self, command: &str, qh: &QueueHandle<Self>) -> Result<(), Box<dyn Error>> {
        match command {
            "hold" => {
                self.hold_next = true;
                println!("armed");
            }
            "dialog" if self.dialog.is_none() => {
                self.dialog = Some(Pane::new(self, Role::Dialog, qh))
            }
            "shrink" => {
                let dialog = self.dialog.as_mut().ok_or("missing dialog")?;
                dialog.normal = (380, 180);
                dialog.paint(&self.shm, qh);
            }
            "close-parent" => self.parent.take().ok_or("missing parent")?.destroy(),
            "retitle" => self
                .parent
                .as_ref()
                .ok_or("missing parent")?
                .top
                .set_title("Updated".into()),
            "fullscreen" => self
                .parent
                .as_ref()
                .ok_or("missing parent")?
                .top
                .set_fullscreen(None),
            "restore" => self
                .parent
                .as_ref()
                .ok_or("missing parent")?
                .top
                .unset_fullscreen(),
            _ => return Err(format!("unexpected command {command:?}").into()),
        }
        Ok(())
    }
}

delegate_noop!(Client:ignore WlSurface);
delegate_noop!(Client:ignore WlBuffer);
delegate_noop!(Client:ignore WlShm);
delegate_noop!(Client:WlShmPool);
delegate_noop!(Client:WlCompositor);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, Role> for Client {
    fn event(
        state: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        role: &Role,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            // Simulate a slow client only on an explicit harness command.
            // The harness checks the fallback frame before allowing this ack.
            if std::mem::take(&mut state.hold_next) {
                println!("holding");
                let mut line = String::new();
                io::stdin().read_line(&mut line).unwrap();
                assert_eq!(line.trim(), "resume");
            }
            let shm = state.shm.clone();
            if let Some(pane) = state.pane(*role) {
                let first = pane.painted.is_none();
                surface.ack_configure(serial);
                pane.paint(&shm, qh);
                if first {
                    println!("configured");
                }
            }
        }
    }
}

impl Dispatch<XdgToplevel, Role> for Client {
    fn event(
        state: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        role: &Role,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let pane = state.pane(*role);
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                let full = (xdg_toplevel::State::Fullscreen as u32).to_ne_bytes();
                if let Some(pane) = pane {
                    let (states, _) = states.as_chunks::<4>();
                    pane.fullscreen = states
                        .contains(&full)
                        .then_some((width as u32, height as u32));
                }
            }
            xdg_toplevel::Event::Close => {
                if let Some(pane) = pane.take() {
                    pane.destroy();
                }
            }
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let mut client = Client {
        compositor: globals.bind(&qh, 1..=4, ())?,
        base: globals.bind(&qh, 1..=5, ())?,
        shm: globals.bind(&qh, 1..=1, ())?,
        parent: None,
        dialog: None,
        hold_next: false,
    };
    client.parent = Some(Pane::new(&client, Role::Parent, &qh));
    let stdin = io::stdin();
    loop {
        queue.dispatch_pending(&mut client)?;
        queue.flush()?;
        if client.parent.is_none() && client.dialog.is_none() {
            break;
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = [
            PollFd::from_borrowed_fd(guard.connection_fd(), PollFlags::IN),
            PollFd::new(&stdin, PollFlags::IN),
        ];
        poll(&mut fds, None)?;
        let input = !fds[1].revents().is_empty();
        if !fds[0].revents().is_empty() {
            guard.read()?;
        } else {
            drop(guard);
        }
        if input {
            let mut line = String::new();
            if stdin.read_line(&mut line)? == 0 {
                break;
            }
            client.command(line.trim(), &qh)?;
        }
    }
    Ok(())
}
