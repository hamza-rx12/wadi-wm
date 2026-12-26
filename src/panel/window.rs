//! One layer surface at the top of the screen, for as long as there is an error.
use super::{Layout, Message, Result, SIZE, canvas::Canvas, text::Fonts};
use rustix::event::{PollFd, PollFlags, poll};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_compositor::WlCompositor,
        wl_pointer::{self, WlPointer},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

const MARGIN: i32 = 16;
/// Far above what Wadi writes.
const MAX_MESSAGE: usize = 256 * 1024;
/// The unit of fractional scales.
const WHOLE: u32 = 120;

struct State {
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    viewport: WpViewport,
    shm: WlShm,
    scale: u32,
    /// The width of the screen, once the first configure told it.
    room: Option<u32>,
    /// What this program asked for last.
    asked: (u32, u32),
    dirty: bool,
    closed: bool,
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore WpFractionalScaleManagerV1);
delegate_noop!(State: ignore WpViewporter);
delegate_noop!(State: ignore WpViewport);
delegate_noop!(State: ignore ZwlrLayerShellV1);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event
            && capabilities
                .into_result()
                .is_ok_and(|c| c.contains(wl_seat::Capability::Pointer))
        {
            seat.get_pointer(queue, ());
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button { .. } = event {
            state.closed = true;
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.dirty |= state.scale != scale;
            state.scale = scale.clamp(WHOLE, 8 * WHOLE);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, .. } => {
                layer.ack_configure(serial);
                if state.room.is_none() {
                    state.room = Some(width);
                }
                state.dirty = true;
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl State {
    fn attach(&self, canvas: &Canvas, size: (u32, u32), queue: &QueueHandle<Self>) -> Result<()> {
        let memory = rustix::fs::memfd_create("wadi-panel", rustix::fs::MemfdFlags::CLOEXEC)?;
        let mut file = File::from(memory);
        file.write_all(&canvas.pixels)?;
        let (width, height) = (i32::try_from(size.0)?, i32::try_from(size.1)?);
        let length = i32::try_from(canvas.pixels.len())?;
        let pool = self.shm.create_pool(file.as_fd(), length, queue, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, Format::Xrgb8888, queue, ());
        pool.destroy();
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage_buffer(0, 0, width, height);
        Ok(())
    }

    /// Ask for the size of this message, or draw it once that is agreed on.
    fn update(
        &mut self,
        message: &Message,
        fonts: &mut Fonts,
        queue: &QueueHandle<Self>,
    ) -> Result<()> {
        let Some(room) = self.room else {
            return Ok(());
        };
        let columns = |pixels: f32| (pixels / fonts.cell(SIZE).width) as usize;
        let sides = 2. * (MARGIN as f32 + super::PADDING) + super::ACCENT;
        let layout = Layout::new(message, columns(room as f32 - sides));
        let size = layout.size(fonts);
        if size != self.asked {
            self.asked = size;
            self.layer.set_anchor(Anchor::Top);
            self.layer.set_size(size.0, size.1);
            // The answer has a configure, and that draws.
            self.surface.commit();
            return Ok(());
        }
        let physical = |v: u32| (v * self.scale + WHOLE / 2) / WHOLE;
        let pixels = (physical(size.0), physical(size.1));
        let canvas = layout.draw(fonts, pixels, self.scale as f32 / WHOLE as f32);
        self.attach(&canvas, pixels, queue)?;
        self.viewport.set_destination(size.0 as i32, size.1 as i32);
        self.surface.commit();
        Ok(())
    }
}

/// The newest complete message, and whether more can come.
fn listen(input: &mut impl Read, pending: &mut Vec<u8>) -> io::Result<(Option<Message>, bool)> {
    let mut bytes = [0; 4096];
    let count = match input.read(&mut bytes) {
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok((None, true)),
        other => other?,
    };
    pending.extend_from_slice(&bytes[..count]);
    if pending.len() > MAX_MESSAGE {
        return Err(io::Error::other("the message has no end"));
    }
    let mut newest = None;
    while let Some(end) = pending.iter().position(|&b| b == 0) {
        let text: Vec<u8> = pending.drain(..=end).collect();
        newest = Some(Message::parse(&String::from_utf8_lossy(&text[..end])));
    }
    Ok((newest, count > 0))
}

pub fn run() -> Result<()> {
    let mut fonts = Fonts::new()?;
    let connection = Connection::connect_to_env()?;
    let (globals, mut events): (_, EventQueue<State>) = registry_queue_init(&connection)?;
    let queue = events.handle();
    let compositor: WlCompositor = globals.bind(&queue, 4..=6, ())?;
    let shell: ZwlrLayerShellV1 = globals.bind(&queue, 1..=4, ())?;
    let viewporter: WpViewporter = globals.bind(&queue, 1..=1, ())?;
    let scales: WpFractionalScaleManagerV1 = globals.bind(&queue, 1..=1, ())?;
    let _seat: Option<WlSeat> = globals.bind(&queue, 1..=5, ()).ok();
    let surface = compositor.create_surface(&queue, ());
    let layer = shell.get_layer_surface(
        &surface,
        None,
        Layer::Overlay,
        "wadi-panel".into(),
        &queue,
        (),
    );
    // Asking for the whole width first tells how much there is.
    layer.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
    layer.set_size(0, 1);
    layer.set_margin(MARGIN, MARGIN, MARGIN, MARGIN);
    scales.get_fractional_scale(&surface, &queue, ());
    let mut state = State {
        viewport: viewporter.get_viewport(&surface, &queue, ()),
        shm: globals.bind(&queue, 1..=1, ())?,
        surface,
        layer,
        scale: WHOLE,
        room: None,
        asked: (0, 0),
        dirty: false,
        closed: false,
    };
    state.surface.commit();
    let mut input = io::stdin().lock();
    let mut pending = Vec::new();
    let mut message = Message::default();
    loop {
        events.dispatch_pending(&mut state)?;
        if state.closed {
            return Ok(());
        }
        if state.dirty && !message.0.is_empty() {
            state.dirty = false;
            state.update(&message, &mut fonts, &queue)?;
        }
        events.flush()?;
        let Some(reading) = events.prepare_read() else {
            continue;
        };
        let (socket, stdin) = (reading.connection_fd(), io::stdin());
        let mut ready = [
            PollFd::new(&socket, PollFlags::IN),
            PollFd::new(&stdin, PollFlags::IN),
        ];
        match poll(&mut ready, None) {
            Err(rustix::io::Errno::INTR) => continue,
            other => other?,
        };
        let [display, said] = ready.map(|fd| !fd.revents().is_empty());
        if display {
            reading.read()?;
        } else {
            drop(reading);
        }
        if said {
            let (newest, more) = listen(&mut input, &mut pending)?;
            if !more {
                return Ok(());
            }
            if let Some(newest) = newest {
                state.dirty |= newest != message;
                message = newest;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_complete_message_counts() {
        let mut pending = Vec::new();
        let mut input = &b"mone\0mtwo\0mth"[..];
        let (newest, more) = listen(&mut input, &mut pending).unwrap();
        assert_eq!(newest, Some(Message::parse("mtwo")));
        assert!(more);
        let mut input = &b"ree\0"[..];
        let (newest, _) = listen(&mut input, &mut pending).unwrap();
        assert_eq!(newest, Some(Message::parse("mthree")));
        assert!(!listen(&mut &b""[..], &mut pending).unwrap().1);
        assert!(listen(&mut io::repeat(1).take(4096), &mut vec![0xff; MAX_MESSAGE]).is_err());
    }
}
