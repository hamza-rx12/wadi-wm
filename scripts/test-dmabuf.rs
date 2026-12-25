//! A client that allocates its window on the GPU, as toolkits do. It can also
//! offer memory that is no GPU buffer, to check that only it pays for that.
#[path = "test-connection.rs"]
mod connection;
use rustix::event::{PollFd, PollFlags, poll};
use smithay::reexports::gbm::{BufferObject, Device, Format, Modifier};
use std::{
    error::Error,
    fs::File,
    io,
    os::fd::{AsFd, OwnedFd},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_registry,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1::{self as params, Flags, ZwpLinuxBufferParamsV1 as Params},
        zwp_linux_dmabuf_feedback_v1::{self as feedback, ZwpLinuxDmabufFeedbackV1 as Feedback},
        zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1 as Dmabuf,
    },
    xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};

const COLORS: [u32; 2] = [0x33aa55, 0xcc5533];

struct Client {
    gbm: Device<File>,
    dmabuf: Dmabuf,
    surface: WlSurface,
    modifiers: Vec<Modifier>,
    size: (u32, u32),
    color: usize,
    closed: bool,
    top: XdgToplevel,
    /// Two buffers that an animation shows in turn, as a real program does.
    chain: Vec<WlBuffer>,
    frames: u32,
}

/// Enough frames to measure a host whose CPU clock counts 10 ms ticks.
const FRAMES: u32 = 600;

impl Client {
    /// Drivers describe a compressed layout with more than one plane.
    fn add(params: &Params, fd: &OwnedFd, plane: u32, (offset, stride): (u32, u32), of: Modifier) {
        let modifier = u64::from(of);
        let (high, low) = ((modifier >> 32) as u32, modifier as u32);
        params.add(fd.as_fd(), plane, offset, stride, high, low);
    }

    fn buffer(&self, keep: bool, qh: &QueueHandle<Self>) -> Result<WlBuffer, Box<dyn Error>> {
        let (w, h) = self.size;
        let mut object: BufferObject<()> = self.gbm.create_buffer_object_with_modifiers(
            w,
            h,
            Format::Xrgb8888,
            self.modifiers.iter().copied(),
        )?;
        object.map_mut(0, 0, w, h, |map| {
            let pixels = map.buffer_mut().as_chunks_mut::<4>().0;
            pixels.fill(COLORS[self.color].to_ne_bytes());
        })?;
        let (modifier, planes) = (object.modifier(), object.plane_count());
        let params = self.dmabuf.create_params(qh, ());
        for plane in 0..planes {
            let index = plane as i32;
            let layout = (object.offset(index), object.stride_for_plane(index));
            let fd = object.fd_for_plane(index)?;
            Self::add(&params, &fd, plane, layout, modifier);
        }
        let (code, flags) = (Format::Xrgb8888 as u32, Flags::empty());
        let buffer = params.create_immed(w as i32, h as i32, code, flags, qh, keep);
        params.destroy();
        println!("painted {w}x{h} planes={planes} {:#x}", u64::from(modifier));
        Ok(buffer)
    }

    fn paint(&self, qh: &QueueHandle<Self>) -> Result<(), Box<dyn Error>> {
        let buffer = self.buffer(false, qh)?;
        self.show(&buffer);
        Ok(())
    }

    fn show(&self, buffer: &WlBuffer) {
        let (w, h) = self.size;
        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage(0, 0, w as i32, h as i32);
        self.surface.commit();
    }

    fn animate(&mut self, qh: &QueueHandle<Self>) {
        self.frames -= 1;
        if self.frames > 0 {
            self.surface.frame(qh, ());
            self.show(&self.chain[self.frames as usize % 2]);
        } else {
            println!("animated");
        }
    }

    fn command(&mut self, command: &str, qh: &QueueHandle<Self>) -> Result<(), Box<dyn Error>> {
        match command {
            "repaint" => {
                self.color ^= 1;
                self.paint(qh)?;
            }
            "fake" | "fake-now" => {
                let fd = rustix::fs::memfd_create("fake", rustix::fs::MemfdFlags::CLOEXEC)?;
                rustix::fs::ftruncate(&fd, 64 * 64 * 4)?;
                let params = self.dmabuf.create_params(qh, ());
                Self::add(&params, &fd, 0, (0, 64 * 4), Modifier::Linear);
                let (code, flags) = (Format::Xrgb8888 as u32, Flags::empty());
                if command == "fake" {
                    params.create(64, 64, code, flags);
                } else {
                    params.create_immed(64, 64, code, flags, qh, false);
                }
            }
            "fullscreen" => self.top.set_fullscreen(None),
            "animate" => {
                self.chain = vec![self.buffer(true, qh)?, self.buffer(true, qh)?];
                self.frames = FRAMES;
                self.animate(qh);
            }
            "close" | "close-parent" => self.closed = true,
            _ => return Err(format!("unexpected command {command:?}").into()),
        }
        Ok(())
    }
}

/// The compositor's formats, read from its table for one device.
#[derive(Default)]
struct Offer {
    table: Vec<u8>,
    modifiers: Vec<Modifier>,
    done: bool,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Offer {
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
delegate_noop!(Offer: ignore Dmabuf);
impl Dispatch<Feedback, ()> for Offer {
    fn event(
        offer: &mut Self,
        _: &Feedback,
        event: feedback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            feedback::Event::FormatTable { fd, size } => {
                offer.table = vec![0; size as usize];
                let read = rustix::io::pread(&fd, &mut offer.table[..], 0).unwrap();
                assert_eq!(read, size as usize);
            }
            feedback::Event::TrancheFormats { indices } => {
                for index in indices.as_chunks::<2>().0 {
                    let at = usize::from(u16::from_ne_bytes(*index)) * 16;
                    let entry = &offer.table[at..at + 16];
                    let code = u32::from_ne_bytes(entry[..4].try_into().unwrap());
                    let modifier = u64::from_ne_bytes(entry[8..].try_into().unwrap());
                    if code == Format::Xrgb8888 as u32 {
                        offer.modifiers.push(modifier.into());
                    }
                }
            }
            feedback::Event::Done => offer.done = true,
            _ => {}
        }
    }
}

delegate_noop!(Client: ignore WlSurface);
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: ignore Dmabuf);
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
impl Dispatch<Params, ()> for Client {
    fn event(
        _: &mut Self,
        params: &Params,
        event: params::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            params::Event::Created { .. } => println!("created"),
            params::Event::Failed => println!("refused"),
            _ => {}
        }
        params.destroy();
    }
    event_created_child!(Client, Params, [
        params::EVT_CREATED_OPCODE => (WlBuffer, false),
    ]);
}
impl Dispatch<WlBuffer, bool> for Client {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        keep: &bool,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event
            && !keep
        {
            buffer.destroy();
        }
    }
}
impl Dispatch<WlCallback, ()> for Client {
    fn event(
        client: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        client.animate(qh);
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
impl Dispatch<XdgSurface, ()> for Client {
    fn event(
        client: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
            client.paint(qh).unwrap();
        }
    }
}
impl Dispatch<XdgToplevel, ()> for Client {
    fn event(
        client: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
                client.size = (width as u32, height as u32)
            }
            xdg_toplevel::Event::Close => client.closed = true,
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let node = std::env::args().nth(1).ok_or("missing render node")?;
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Offer>(&conn)?;
    let dmabuf: Dmabuf = globals.bind(&queue.handle(), 4..=4, ())?;
    let request = dmabuf.get_default_feedback(&queue.handle(), ());
    let mut offer = Offer::default();
    while !offer.done {
        queue.blocking_dispatch(&mut offer)?;
    }
    request.destroy();

    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=4, ())?;
    let base: XdgWmBase = globals.bind(&qh, 1..=5, ())?;
    let surface = compositor.create_surface(&qh, ());
    let xdg = base.get_xdg_surface(&surface, &qh, ());
    let top = xdg.get_toplevel(&qh, ());
    top.set_app_id("wadi-dmabuf".into());
    surface.commit();
    let mut client = Client {
        gbm: Device::new(File::options().read(true).write(true).open(node)?)?,
        dmabuf: globals.bind(&qh, 4..=4, ())?,
        surface,
        modifiers: offer.modifiers,
        size: (320, 240),
        color: 0,
        closed: false,
        top,
        chain: Vec::new(),
        frames: 0,
    };
    println!("formats {}", client.modifiers.len());
    let stdin = io::stdin();
    while !client.closed {
        queue.dispatch_pending(&mut client)?;
        queue.flush()?;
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
            // Buffered input could hold a second line that poll never reports.
            let mut lines = [0; 4096];
            let count = rustix::io::read(&stdin, &mut lines)?;
            if count == 0 {
                break;
            }
            for line in std::str::from_utf8(&lines[..count])?.lines() {
                client.command(line, &qh)?;
            }
        }
    }
    Ok(())
}
