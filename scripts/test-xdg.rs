//! Exercise fixed-size clients and clients that coalesce delayed configures.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
#[path = "test-cursor.rs"]
mod cursor;
#[path = "test-gesture.rs"]
mod gesture;
#[path = "test-idle.rs"]
mod idle;
#[path = "test-menu.rs"]
mod menu;
use rustix::event::{PollFd, PollFlags, poll};
use std::{error::Error, io};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_callback,
        wl_compositor::WlCompositor,
        wl_display::WlDisplay,
        wl_registry,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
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

enum Resize {
    Fixed,
    Holding(Option<u32>),
    Follow,
}

struct Pane {
    surface: WlSurface,
    xdg: XdgSurface,
    top: XdgToplevel,
    color: u32,
    normal: (u32, u32),
    resize: Resize,
    fullscreen: Option<(u32, u32)>,
    maximized: bool,
    letterbox: bool,
    offered: Option<(u32, u32)>,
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
                (0xe08723, (764, 428))
            }
        };
        surface.commit();
        Self {
            surface,
            xdg,
            top,
            color,
            normal,
            resize: Resize::Fixed,
            fullscreen: None,
            maximized: false,
            letterbox: false,
            offered: None,
            painted: None,
        }
    }

    fn paint(&mut self, shm: &WlShm, qh: &QueueHandle<Client>) {
        let size = match self.fullscreen {
            Some(_) if self.letterbox => (200, 100),
            full => full.unwrap_or(self.normal),
        };
        if self.painted != Some(size) {
            if std::env::args().nth(1).as_deref() == Some("--frame") {
                self.surface.frame(qh, ());
            }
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

/// The host answers this after everything that it sent before.
struct Synced;

struct Client {
    display: WlDisplay,
    input: menu::Input,
    compositor: WlCompositor,
    base: XdgWmBase,
    shm: WlShm,
    parent: Option<Pane>,
    dialog: Option<Pane>,
    frames: u32,
    titles: u32,
    idle: Option<idle::Idle>,
}

/// Enough frames to measure a host whose CPU clock counts 10 ms ticks.
const FRAMES: u32 = 600;

impl Client {
    /// Repaint the whole window once per frame callback.
    fn animate(&mut self, qh: &QueueHandle<Self>) {
        self.frames -= 1;
        if self.frames == 0 {
            println!("animated");
        } else if let Some(parent) = &mut self.parent {
            // Tells a slow animation from one that stands still.
            if self.frames.is_multiple_of(50) {
                println!("animation {}", self.frames);
            }
            parent.surface.frame(qh, ());
            parent.color ^= 0x10;
            parent.painted = None;
            parent.paint(&self.shm, qh);
        }
    }

    fn pane(&mut self, role: Role) -> &mut Option<Pane> {
        match role {
            Role::Parent => &mut self.parent,
            Role::Dialog => &mut self.dialog,
        }
    }

    fn command(&mut self, command: &str, qh: &QueueHandle<Self>) -> Result<(), Box<dyn Error>> {
        match command {
            "menu" | "submenu" | "bad-grab" | "tooltip" | "reposition" | "apply-position"
            | "pop" => self.menu(command, qh),
            "cursor-red" | "cursor-green" | "cursor-empty" | "cursor-dense" | "cursor-hide"
            | "cursor-text" | "cursor-shift" => self.cursor(command, qh)?,
            "unmap" => {
                let p = self.parent.as_mut().unwrap();
                p.surface.attach(None, 0, 0);
                p.surface.commit();
                p.painted = None;
            }
            "inhibit" => {
                let surface = &self.parent.as_ref().ok_or("missing parent")?.surface;
                self.idle.as_mut().ok_or("not idle")?.inhibit(surface, qh);
            }
            "release" => self.idle.as_mut().ok_or("not idle")?.release(),
            "sync" => {
                self.display.sync(qh, Synced);
            }
            "animate" => {
                self.frames = FRAMES;
                self.animate(qh);
            }
            "map" => self.parent.as_ref().unwrap().surface.commit(),
            "repaint" | "repaint-frame" => {
                let parent = self.parent.as_mut().ok_or("missing parent")?;
                if command == "repaint-frame" {
                    parent.surface.frame(qh, ());
                }
                parent.color = 0x8844dd;
                parent.painted = None;
                parent.paint(&self.shm, qh);
            }
            "blink" => {
                let parent = self.parent.as_mut().ok_or("missing parent")?;
                parent.color = if parent.color == 0x2266aa {
                    0x8844dd
                } else {
                    0x2266aa
                };
                parent.painted = None;
                parent.paint(&self.shm, qh);
            }
            "hold" => {
                let parent = self.parent.as_mut().ok_or("missing parent")?;
                parent.resize = Resize::Holding(None);
                println!("armed");
            }
            "resume" => {
                let parent = self.parent.as_mut().ok_or("missing parent")?;
                let Resize::Holding(Some(serial)) = parent.resize else {
                    return Err("no delayed configure to acknowledge".into());
                };
                parent.resize = Resize::Follow;
                parent.xdg.ack_configure(serial);
                parent.paint(&self.shm, qh);
            }
            "dialog" if self.dialog.is_none() => {
                self.dialog = Some(Pane::new(self, Role::Dialog, qh))
            }
            "shrink" => {
                let dialog = self.dialog.as_mut().ok_or("missing dialog")?;
                dialog.normal = (380, 180);
                dialog.paint(&self.shm, qh);
            }
            "limits" | "clear-limits" => {
                let dialog = self.dialog.as_mut().ok_or("missing dialog")?;
                dialog.resize = Resize::Follow;
                if command == "limits" {
                    dialog.top.set_min_size(460, 470);
                    dialog.top.set_max_size(520, 560);
                } else {
                    dialog.top.set_min_size(0, 0);
                    dialog.top.set_max_size(0, 0);
                }
                dialog.surface.commit();
            }
            "close-parent" => self.parent.take().ok_or("missing parent")?.destroy(),
            "orphan" | "adopt" => {
                let parent = self.parent.as_ref().filter(|_| command == "adopt");
                let dialog = self.dialog.as_ref().ok_or("missing dialog")?;
                dialog.top.set_parent(parent.map(|parent| &parent.top));
            }
            "retitle" => self
                .parent
                .as_ref()
                .ok_or("missing parent")?
                .top
                .set_title("Updated".into()),
            "rename" => self
                .parent
                .as_ref()
                .ok_or("missing parent")?
                .top
                .set_app_id("renamed".into()),
            // A title that is no text, which a String could not hold.
            "garbage" => {
                use wayland_client::{
                    Proxy,
                    backend::{protocol, smallvec::smallvec},
                };
                let top = &self.parent.as_ref().ok_or("missing parent")?.top;
                let title = std::ffi::CString::new(vec![0xff; 3000])?;
                let message = protocol::Message {
                    sender_id: top.id(),
                    opcode: 2, // set_title
                    args: smallvec![protocol::Argument::Str(Some(Box::new(title)))],
                };
                let backend = top.backend().upgrade().ok_or("no connection")?;
                backend.send_request(message, None, None)?;
            }
            // Many titles at once, or one that fills most of a message.
            "flood" | "long" => {
                let top = &self.parent.as_ref().ok_or("missing parent")?.top;
                if command == "long" {
                    self.titles += 1;
                    top.set_title(format!("{} {}", self.titles, "x".repeat(3000)));
                } else {
                    (0..1000).for_each(|i| top.set_title(format!("Flood {i}")));
                }
            }
            "fullscreen" => self
                .parent
                .as_ref()
                .ok_or("missing parent")?
                .top
                .set_fullscreen(None),
            "maximize" | "unmaximize" | "minimize" => {
                let top = &self.parent.as_ref().ok_or("missing parent")?.top;
                match command {
                    "maximize" => top.set_maximized(),
                    "unmaximize" => top.unset_maximized(),
                    _ => top.set_minimized(),
                }
            }
            "fixed" | "free" => {
                let p = self.parent.as_ref().ok_or("missing parent")?;
                let most = if command == "fixed" {
                    (400, 300)
                } else {
                    (0, 0)
                };
                p.top.set_max_size(most.0, most.1);
                p.surface.commit();
            }
            "early" | "early-maximize" => {
                // Unmap, then ask before the next first frame.
                let p = self.parent.as_mut().ok_or("missing parent")?;
                p.surface.attach(None, 0, 0);
                p.surface.commit();
                p.painted = None;
                if command == "early" {
                    p.top.set_fullscreen(None);
                } else {
                    // The size has to stay, although the second changes nothing.
                    p.top.set_maximized();
                    p.top.unset_fullscreen();
                }
                p.surface.commit();
            }
            "move" | "stale-move" | "resize-top-left" | "resize-right" => {
                let serial = self.input.serial - u32::from(command == "stale-move");
                let top = &self.parent.as_ref().ok_or("missing parent")?.top;
                let seat = self.input.seat.as_ref().ok_or("missing seat")?;
                match command {
                    "resize-top-left" => {
                        top.resize(seat, serial, xdg_toplevel::ResizeEdge::TopLeft)
                    }
                    "resize-right" => top.resize(seat, serial, xdg_toplevel::ResizeEdge::Right),
                    _ => top._move(seat, serial),
                }
            }
            "letterbox" => {
                let p = self.parent.as_mut().ok_or("missing parent")?;
                p.letterbox = !p.letterbox;
                p.painted = None;
                p.paint(&self.shm, qh);
            }
            "follow" => {
                let p = self.parent.as_mut().ok_or("missing parent")?;
                p.resize = Resize::Follow;
                // The size may have arrived already.
                if let Some(size) = p.offered {
                    p.normal = size;
                    p.paint(&self.shm, qh);
                }
            }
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
            let shm = state.shm.clone();
            if let Some(pane) = state.pane(*role) {
                if let Resize::Holding(pending) = &mut pane.resize {
                    // xdg_surface permits acknowledging only the newest serial.
                    // Keep dispatching so another configure can supersede it.
                    *pending = Some(serial);
                    println!("holding {}x{}", pane.normal.0, pane.normal.1);
                    return;
                }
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
        let probe = state.input.probe;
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
                    if probe {
                        let resizing = (xdg_toplevel::State::Resizing as u32).to_ne_bytes();
                        let name = match role {
                            Role::Parent => "size",
                            Role::Dialog => "dialog-size",
                        };
                        println!("{name} {width} {height} {}", states.contains(&resizing));
                    }
                    let maximized = (xdg_toplevel::State::Maximized as u32).to_ne_bytes();
                    let maximized = states.contains(&maximized);
                    if probe && std::mem::replace(&mut pane.maximized, maximized) != maximized {
                        println!("maximized {maximized}");
                    }
                    pane.fullscreen = states
                        .contains(&full)
                        .then_some((width as u32, height as u32));
                    if pane.fullscreen.is_none() && width > 0 && height > 0 {
                        pane.offered = Some((width as u32, height as u32));
                    }
                    if !matches!(pane.resize, Resize::Fixed)
                        && pane.fullscreen.is_none()
                        && width > 0
                        && height > 0
                    {
                        pane.normal = (width as u32, height as u32);
                    }
                }
            }
            xdg_toplevel::Event::Close => {
                if let Some(pane) = pane.take() {
                    pane.destroy();
                }
            }
            xdg_toplevel::Event::WmCapabilities { capabilities } if probe => {
                println!("capabilities {capabilities:?}");
            }
            _ => {}
        }
    }
}

// Each test paint creates a new pool and never reuses the old buffer.
impl Dispatch<WlBuffer, ()> for Client {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}

impl Dispatch<wl_callback::WlCallback, Synced> for Client {
    fn event(
        _: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &Synced,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        println!("synced");
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if state.frames == 0 {
            println!("frame");
        } else {
            state.animate(qh);
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let mut client = Client {
        display: conn.display(),
        input: Default::default(),
        compositor: globals.bind(&qh, 1..=4, ())?,
        base: globals.bind(&qh, 1..=5, ())?,
        shm: globals.bind(&qh, 1..=1, ())?,
        parent: None,
        dialog: None,
        frames: 0,
        titles: 0,
        idle: None,
    };
    client.input.probe = std::env::args().nth(1).as_deref() == Some("--seat");
    if client.input.probe || std::env::args().nth(1).as_deref() == Some("--menu") {
        let seat: wayland_client::protocol::wl_seat::WlSeat = globals.bind(&qh, 1..=9, ())?;
        seat.get_keyboard(&qh, ());
        let pointer = seat.get_pointer(&qh, ());
        if client.input.probe {
            gesture::listen(&globals, &pointer, &qh);
        }
        client.input.cursor = cursor::Cursor::new(&globals, pointer, &qh);
        client.input.seat = Some(seat);
    }
    // --idle MILLISECONDS
    if std::env::args().nth(1).as_deref() == Some("--idle") {
        let timeout = std::env::args().nth(2).ok_or("missing timeout")?.parse()?;
        let seat = globals.bind(&qh, 1..=9, ())?;
        let timeout = std::time::Duration::from_millis(timeout);
        client.idle = Some(idle::Idle::new(&globals, &seat, timeout, &qh)?);
    }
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
            // A wake can contain only backend events such as wl_display.delete_id.
            match guard.read() {
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == io::ErrorKind::WouldBlock => {}
                result => {
                    result?;
                }
            }
        } else {
            drop(guard);
        }
        if input {
            // A buffered reader could keep a second line that poll cannot see.
            let mut bytes = [0; 4096];
            let count = rustix::io::read(&stdin, &mut bytes)?;
            if count == 0 {
                break;
            }
            for line in std::str::from_utf8(&bytes[..count])?.lines() {
                client.command(line.trim(), &qh)?;
            }
        }
    }
    Ok(())
}
